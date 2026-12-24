#![cfg(windows)]
use memoweave_capture_audio_windows::{native::*, *};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[test]
fn window_only_gate_rejects_endpoint_mix_before_any_device_open() {
    let route = AudioRoute::SystemMix {
        endpoint_id: "intentionally-nonexistent".into(),
    };
    assert!(matches!(
        NativeAudioStream::open(
            route,
            Arc::new(|r| matches!(r, AudioRoute::ProcessTree { .. }))
        ),
        Err(AudioError::Denied)
    ));
    assert!(matches!(
        NativeAudioStream::open(
            AudioRoute::Microphone {
                endpoint_id: "intentionally-nonexistent".into()
            },
            Arc::new(|_| true)
        ),
        Err(AudioError::MissingDevice)
    ));
}

#[test]
#[ignore = "Explicitly authorized Windows USB microphone availability test; no samples are read"]
fn actual_microphone_reports_busy_while_the_test_holds_the_endpoint() {
    use memoweave_capture_audio_windows::lifecycle::{CaptureHealth, CaptureLifecycle};
    use memoweave_domain::{BootId, RunId};
    use memoweave_policy::{ControlIntent, DesiredState, ObservedState};
    use std::{
        sync::{atomic::AtomicUsize, mpsc::TryRecvError},
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Media::{Audio::*, KernelStreaming::KSDATAFORMAT_SUBTYPE_PCM},
            System::Com::*,
        },
        core::PCWSTR,
    };

    let name = std::env::var("MEMOWEAVE_PHYSICAL_MIC_LABEL").expect("approved microphone label");
    assert!(!name.trim().is_empty());
    let endpoint = endpoints()
        .unwrap()
        .into_iter()
        .find(|endpoint| endpoint.capture && endpoint.name.contains(&name))
        .expect("approved connected microphone");
    let wide = endpoint
        .id
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let _com = ComApartment::enter().unwrap();
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.unwrap();
    let device = unsafe { enumerator.GetDevice(PCWSTR(wide.as_ptr())) }.unwrap();
    let exclusive: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }.unwrap();
    let format = unsafe { exclusive.GetMixFormat() }.unwrap();
    let supports = |format| unsafe {
        exclusive
            .IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, format, None)
            .0
            == 0
    };
    let initialize = |format| unsafe {
        exclusive.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, 1_000_000, 0, format, None)
    };
    let result = supports(format).then(|| initialize(format));
    unsafe { CoTaskMemFree(Some(format.cast())) };
    if let Some(result) = result {
        result.expect("exclusive endpoint rejected its supported mix format");
    } else {
        let candidates = [
            (48000, 1, 16),
            (48000, 2, 16),
            (44100, 1, 16),
            (44100, 2, 16),
            (48000, 1, 24),
            (48000, 2, 24),
            (44100, 1, 24),
            (44100, 2, 24),
            (48000, 1, 32),
            (48000, 2, 32),
            (96000, 1, 24),
            (96000, 2, 24),
        ];
        let format = candidates
            .into_iter()
            .map(|(rate, channels, bits)| {
                let block_align = channels * bits / 8;
                WAVEFORMATEXTENSIBLE {
                    Format: WAVEFORMATEX {
                        wFormatTag: 65534,
                        nChannels: channels,
                        nSamplesPerSec: rate,
                        nAvgBytesPerSec: rate * u32::from(block_align),
                        nBlockAlign: block_align,
                        wBitsPerSample: bits,
                        cbSize: 22,
                    },
                    Samples: WAVEFORMATEXTENSIBLE_0 {
                        wValidBitsPerSample: bits,
                    },
                    dwChannelMask: if channels == 1 { 4 } else { 3 },
                    SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
                }
            })
            .find(|format| supports(std::ptr::addr_of!(format.Format)))
            .expect("test microphone needs an exclusive format from the declared probe matrix");
        initialize(std::ptr::addr_of!(format.Format))
            .expect("could not temporarily hold the approved device");
    }
    let route = AudioRoute::Microphone {
        endpoint_id: endpoint.id,
    };
    // Permit probing initialization once. A second authorization check always
    // denies starting the capture engine, even after the exclusive client drops.
    let try_initialization = || {
        let first = AtomicBool::new(true);
        NativeAudioStream::open(
            route.clone(),
            Arc::new(move |_| first.swap(false, Ordering::AcqRel)),
        )
    };
    assert!(matches!(try_initialization(), Err(AudioError::DeviceBusy)));
    let boot = BootId::new();
    let source_id = "test-microphone-during-native-exclusion";
    let mut capture = CaptureLifecycle::new(source_id.into(), boot).unwrap();
    let (output, received) = std::sync::mpsc::sync_channel(1);
    let checks = Arc::new(AtomicUsize::new(0));
    let count = checks.clone();
    let intended = route.clone();
    let started = Instant::now();
    capture
        .start(
            &ControlIntent {
                controller_boot: boot,
                operation_id: RunId::new(),
                source_id: source_id.into(),
                version: 1,
                desired: DesiredState::Active,
                issued_at_ms: 1,
            },
            route.clone(),
            Arc::new(move |actual| *actual == intended && count.fetch_add(1, Ordering::AcqRel) < 2),
            output,
        )
        .unwrap();
    loop {
        let state = capture.poll();
        if state.health == CaptureHealth::Unavailable {
            let ack = state.ack.unwrap();
            assert_eq!(ack.observed, ObservedState::Unavailable);
            assert_eq!(ack.error_key.as_deref(), Some("audio_native_unavailable"));
            assert!(state.input_stopped && !state.native_input_open);
            assert_eq!(state.frames, 0);
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(checks.load(Ordering::Acquire), 2);
    assert!(matches!(
        received.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
    let unavailable_ms = started.elapsed().as_millis();
    drop(exclusive);
    assert!(matches!(try_initialization(), Err(AudioError::Denied)));
    println!(
        "WAC_PHYSICAL_BUSY actual_usb_wasapi=true device_busy=true unavailable_ack_ms={unavailable_ms} shared_initialization_after_release=true capture_started=false samples_read=0"
    );
}

#[test]
#[ignore = "Explicit actual Windows process-loopback probe; captures only this silent test process, no microphone"]
fn actual_process_loopback_revocation_ten_rounds_and_process_creation_pin() {
    let route = select_process(std::process::id()).unwrap();
    let mut latencies = Vec::new();
    for _ in 0..10 {
        let allowed = Arc::new(AtomicBool::new(true));
        let flag = allowed.clone();
        let selected = route.clone();
        let mut stream = NativeAudioStream::open(
            route.clone(),
            Arc::new(move |route| flag.load(Ordering::Acquire) && *route == selected),
        )
        .unwrap();
        // This process never renders audio: silence must remain distinct from missing permission/device.
        stream.wait(30);
        if let Some(packet) = stream.read_packet().unwrap() {
            assert!(packet.samples.iter().all(|s| s.abs() <= 0.0001))
        }
        let started = std::time::Instant::now();
        allowed.store(false, Ordering::Release);
        assert!(matches!(stream.read_packet(), Err(AudioError::Denied)));
        stream.stop().unwrap();
        latencies.push(started.elapsed().as_micros());
    }
    let AudioRoute::ProcessTree { process_id, .. } = route else {
        unreachable!()
    };
    assert!(matches!(
        NativeAudioStream::open(
            AudioRoute::ProcessTree {
                process_id,
                process_created_100ns: "1".into()
            },
            Arc::new(|_| true)
        ),
        Err(AudioError::ProcessEnded)
    ));
    println!(
        "WAC_NATIVE_CONTROL actual_process_loopback=true microphone_opened=false rounds=10 denied_before_copy=10 physical_stop_success=10 idle_process_silent=true creation_pin_rejected=true stop_max_us={}",
        latencies.into_iter().max().unwrap()
    );
}
