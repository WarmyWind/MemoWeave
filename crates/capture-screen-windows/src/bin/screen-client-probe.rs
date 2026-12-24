//! Explicit public-fixture test driver for the production helper client.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_capture_screen_windows::{
        native::NativeWindowSession, triggers::LatestFrameSlot, visibility::FrameAdmission,
        worker_client::CaptureWorkerClient, *,
    };
    use memoweave_domain::Epochs;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};
    use windows::Win32::{
        Foundation::HWND,
        UI::{
            HiDpi::*,
            WindowsAndMessaging::{
                GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
            },
        },
    };
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        return Err(
            "screen-client-probe <once|cancel|focus> <hwnd> <fixture-pid> [other-fixture-hwnd]"
                .into(),
        );
    }
    let handle: u64 = args[2].parse()?;
    let expected: u32 = args[3].parse()?;
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(HWND(handle as usize as *mut _), Some(&mut pid)) };
    if pid != expected {
        return Err("fixture PID mismatch".into());
    }
    let window = Arc::new(NativeWindowSession::selected(handle)?);
    let admission = FrameAdmission::default();
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let permit = admission.activate(window.identity().clone(), epochs.clone())?;
    let live = admission.clone();
    let ticket = permit.clone();
    let gate: ScreenGate = Arc::new(move |_, _| live.eligible(&ticket));
    let cancel = Arc::new(AtomicBool::new(false));
    let cut_at = Arc::new(Mutex::new(None::<Instant>));
    let seen = Arc::new(AtomicBool::new(false));
    let action = args[1].clone();
    let other = if args.len() > 4 {
        args[4].parse::<u64>()?
    } else {
        0
    };
    if action == "watch" {
        use memoweave_capture_screen_windows::native_events::{NativeWindowWatch, WindowSignal};
        use std::io::Write;
        use windows::{Win32::UI::WindowsAndMessaging::SetWindowTextW, core::w};
        let mut watch =
            NativeWindowWatch::start(window.clone(), admission.clone(), permit.clone())?;
        unsafe {
            SetWindowTextW(
                HWND(handle as usize as *mut _),
                w!("Public fixture title changed for event probe"),
            )
        }?;
        println!("{}", serde_json::json!({"kind":"watch_ready"}));
        std::io::stdout().flush()?;
        let until = Instant::now() + Duration::from_secs(2);
        let mut content = false;
        while Instant::now() < until {
            if watch.events.recv_timeout(Duration::from_millis(50)) == Ok(WindowSignal::Content) {
                content = true;
                break;
            }
        }
        assert!(content, "real content/name WinEvent missing");
        let at = Instant::now();
        let other = HWND(other as usize as *mut _);
        assert!(unsafe { SetForegroundWindow(other) }.as_bool());
        let mut lost = false;
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if watch.events.recv_timeout(Duration::from_millis(50)) == Ok(WindowSignal::ScopeLost) {
                lost = true;
                break;
            }
        }
        assert!(lost && !admission.eligible(&permit));
        let delay = at.elapsed().as_secs_f64() * 1000.;
        watch.stop();
        // Foreground loss cuts capture admission; it does not silently revoke
        // the user's persistent window grant. Resume needs a new live permit.
        assert!(window.check_identity().is_ok());
        println!(
            "{}",
            serde_json::json!({"result":"native_events_passed","content_event":content,"content_trigger":"explicit fixture NotifyWinEvent through actual OS event delivery; automatic STATIC title notification unavailable","scope_lost_event":lost,"old_permit_rejected":true,"stop_to_return_ms":delay})
        );
        return Ok(());
    }
    if action == "endurance" {
        use std::io::Write;
        let seconds = other.clamp(30, 7200);
        let interval = Duration::from_secs(30);
        let start = Instant::now();
        let mut next = Instant::now();
        let mut captures = 0u64;
        let mut candidates = 0u64;
        let mut unavailable = 0u64;
        let mut slot = LatestFrameSlot::default();
        let client = CaptureWorkerClient::new(
            std::env::current_exe()?.with_file_name("screen-worker.exe"),
            Duration::from_secs(5),
        )?;
        while start.elapsed() < Duration::from_secs(seconds) {
            if Instant::now() < next {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            next += interval;
            match client.capture(window.identity(), &epochs, gate.clone(), &cancel) {
                Ok(image) => {
                    captures += 1;
                    if slot.offer(&admission, permit.clone(), &image.png)? {
                        let frame = slot.take(&admission).ok_or("missing frame")?;
                        slot.parsed(&admission, &frame)?;
                        candidates += 1;
                    }
                }
                Err(_) => unavailable += 1,
            }
            println!(
                "{}",
                serde_json::json!({"kind":"health","elapsed_seconds":start.elapsed().as_secs_f64(),"captures":captures,"parse_candidates":candidates,"unavailable":unavailable,"pending_bytes":slot.pending_bytes()})
            );
            std::io::stdout().flush()?;
        }
        admission.stop()?;
        slot.stop();
        window.revoke()?;
        let success = seconds >= 1800 && captures >= 59 && unavailable == 0 && candidates == 1;
        println!(
            "{}",
            serde_json::json!({"kind":"summary","duration_seconds":start.elapsed().as_secs_f64(),"captures":captures,"parse_candidates":candidates,"unavailable":unavailable,"pending_bytes":slot.pending_bytes(),"thirty_minute_stable_capture_passed":success,"limit":"Actual WGC helper and frame-candidate coalescing; not full OCR/MEM pipeline endurance."})
        );
        return Ok(());
    }
    let ready: Option<Box<dyn FnOnce()>> = if action == "once" {
        None
    } else {
        let window = window.clone();
        let admission = admission.clone();
        let cancel = cancel.clone();
        let at = cut_at.clone();
        let seen = seen.clone();
        Some(Box::new(move || {
            seen.store(true, Ordering::SeqCst);
            *at.lock().unwrap() = Some(Instant::now());
            if action == "focus" {
                let other = HWND(other as usize as *mut _);
                assert!(unsafe { SetForegroundWindow(other) }.as_bool());
                // Activation is completed by the fixture's GUI thread, so wait for
                // its message pump before testing the actual foreground handle.
                let until = Instant::now() + Duration::from_millis(500);
                while unsafe { GetForegroundWindow() } != other && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(unsafe { GetForegroundWindow() }, other);
            } else {
                admission.stop().unwrap();
                window.revoke().unwrap();
                cancel.store(true, Ordering::Release);
            }
        }))
    };
    let binary = std::env::current_exe()?.with_file_name("screen-worker.exe");
    let client = CaptureWorkerClient::new(binary, Duration::from_secs(5))?;
    let result = client.capture_with_ready(window.identity(), &epochs, gate, &cancel, ready);
    let after_ms = cut_at
        .lock()
        .unwrap()
        .map(|at| at.elapsed().as_secs_f64() * 1000.0);
    if args[1] == "once" {
        let image = result?;
        let mut slot = LatestFrameSlot::default();
        assert!(slot.offer(&admission, permit.clone(), &image.png)?);
        let frame = slot.take(&admission).ok_or("missing frame")?;
        slot.parsed(&admission, &frame)?;
        println!(
            "{}",
            serde_json::json!({"result":"frame","png_bytes":image.png.len(),"health_samples":slot.health_samples})
        );
    } else {
        assert!(seen.load(Ordering::SeqCst));
        assert!(result.is_err());
        println!(
            "{}",
            serde_json::json!({"result":"rejected_before_copy_permit","frame_ready_seen":true,"copy_permit_sent":false,"stop_to_return_ms":after_ms,"error":result.err().map(|e|e.to_string())})
        );
    }
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    std::process::exit(2)
}
