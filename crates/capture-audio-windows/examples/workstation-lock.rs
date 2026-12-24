//! Observe operator-initiated Windows locks with this process's silent WASAPI
//! stream. The probe neither changes the desktop nor saves captured samples.
#[cfg(windows)]
mod windows_probe {
    use memoweave_capture_audio_windows::{
        AudioRoute, CaptureGate,
        buffer::{GapReason, RawAudioBlock},
        lifecycle::{CaptureLifecycle, CaptureStopReceipt, SessionObservation},
        native::select_process,
        pump::PumpStop,
        session::{SessionGuard, input_desktop_is_default},
    };
    use memoweave_domain::{BootId, RunId};
    use memoweave_policy::{ControlIntent, DesiredState};
    use serde_json::json;
    use std::{
        error::Error,
        io,
        sync::{Arc, mpsc::sync_channel},
        thread,
        time::{Duration, Instant},
    };
    use windows::{Win32::System::RemoteDesktop::*, core::PWSTR};

    // Obtain independent platform evidence of an actual session lock. A private
    // input desktop and a WTS message sent to the guard cannot set these flags.
    fn session_locked(session_id: u32) -> Option<bool> {
        let mut buffer = PWSTR::null();
        let mut bytes = 0;
        unsafe {
            WTSQuerySessionInformationW(
                None,
                session_id,
                WTSSessionInfoEx,
                &mut buffer,
                &mut bytes,
            )
            .ok()?;
            if buffer.is_null() {
                return None;
            }
            let state = (bytes as usize >= size_of::<WTSINFOEXW>())
                .then(|| buffer.0.cast::<WTSINFOEXW>().read_unaligned())
                .filter(|record| record.Level == 1)
                .map(|record| record.Data.WTSInfoExLevel1)
                .filter(|session| {
                    session.SessionId == session_id && session.SessionState == WTSActive
                })
                .and_then(|session| match session.SessionFlags as u32 {
                    WTS_SESSIONSTATE_LOCK => Some(true),
                    WTS_SESSIONSTATE_UNLOCK => Some(false),
                    _ => None,
                });
            WTSFreeMemory(buffer.0.cast());
            state
        }
    }

    fn wait<T>(
        limit: Duration,
        expected: &str,
        mut observe: impl FnMut() -> Option<T>,
    ) -> io::Result<T> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(value) = observe() {
                return Ok(value);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, expected.to_owned()));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stopped(
        controller: &mut CaptureLifecycle,
    ) -> io::Result<(SessionObservation, CaptureStopReceipt)> {
        wait(
            Duration::from_secs(2),
            "waiting for physical WASAPI release",
            || {
                let mut current = controller.poll();
                if !current.input_stopped || current.native_input_open {
                    return None;
                }
                let receipt = current.stop_receipt.take()?;
                Some((current, receipt))
            },
        )
    }

    fn unchanged(
        controller: &mut CaptureLifecycle,
        frozen: &SessionObservation,
        receipt: &CaptureStopReceipt,
    ) {
        let current = controller.poll();
        assert!(current.input_stopped && !current.native_input_open);
        assert_eq!(current.frames, frozen.frames);
        assert_eq!(current.stream_id, frozen.stream_id);
        assert_eq!(
            current.last_captured_sequence,
            frozen.last_captured_sequence
        );
        let current_receipt = current.stop_receipt.expect("persistent stop receipt");
        assert_eq!(current_receipt.stopped_at, receipt.stopped_at);
        assert_eq!(
            current_receipt.last_submitted_sequence,
            receipt.last_submitted_sequence
        );
    }

    pub fn run() -> Result<(), Box<dyn Error>> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let rounds = match args.as_slice() {
            [mode] if mode == "--self-check" => 0,
            [mode, number] if mode == "--rounds" => {
                let count: u64 = number.parse()?;
                if !(1..=10).contains(&count) {
                    return Err("specify between one and ten operator rounds".into());
                }
                count
            }
            _ => return Err("usage: workstation-lock --self-check | --rounds <1..10>".into()),
        };
        let mut session_id = 0;
        let process = std::process::id();
        unsafe { ProcessIdToSessionId(process, &mut session_id)? };
        if session_locked(session_id) != Some(false) || !input_desktop_is_default() {
            return Err("start in an active, unlocked Windows desktop".into());
        }

        let route = select_process(process)?;
        let guard = SessionGuard::start()?;
        let boot = BootId::new();
        let source_id = "workstation-lock-self-process";
        let intent = |version, desired| ControlIntent {
            controller_boot: boot,
            operation_id: RunId::new(),
            source_id: source_id.into(),
            version,
            desired,
            issued_at_ms: version,
        };
        let (output, drained) = sync_channel::<RawAudioBlock>(2);
        let drain = thread::spawn(move || while drained.recv().is_ok() {});
        let mut lifecycle = CaptureLifecycle::new(source_id.into(), boot)?;
        let mut previous_stream = None;

        for version in 1..=rounds + 1 {
            let generation = guard.signals.generation();
            let signals = guard.signals.clone();
            let exact = route.clone();
            let gate: CaptureGate = Arc::new(move |candidate: &AudioRoute| {
                candidate == &exact && signals.allowed() && signals.generation() == generation
            });
            let stream = lifecycle.start(
                &intent(version, DesiredState::Active),
                route.clone(),
                gate,
                output.clone(),
            )?;
            assert_ne!(Some(stream), previous_stream);
            let opened = wait(
                Duration::from_secs(5),
                "waiting for this process's WASAPI frames",
                || {
                    let current = lifecycle.poll();
                    (current.native_input_open && current.frames > 0).then_some(current)
                },
            )?;
            previous_stream = Some(stream);

            if version > rounds {
                lifecycle.control(&intent(version + 1, DesiredState::Stopped))?;
                let (final_state, receipt) = stopped(&mut lifecycle)?;
                assert_eq!(receipt.stream_id, stream);
                assert!(final_state.frames >= opened.frames);
                println!(
                    "{}",
                    json!({
                        "event": "complete",
                        "actual_workstation_lock_rounds": rounds,
                        "explicit_final_stream_received_frames": true,
                        "final_stream": stream,
                        "final_stop_at": receipt.stopped_at,
                        "final_stop": receipt.native_stop,
                    })
                );
                break;
            }

            let armed_at = chrono::Utc::now();
            println!(
                "{}",
                json!({
                    "event": "ready_for_operator_lock", "round": version, "rounds": rounds,
                    "stream": stream, "frames_before_lock": opened.frames, "armed_at": armed_at,
                })
            );
            let lock_observed = wait(
                Duration::from_secs(45),
                "waiting for Win+L in this session",
                || {
                    (session_locked(session_id) == Some(true)
                        && !input_desktop_is_default()
                        && !guard.signals.allowed()
                        && guard.signals.generation() > generation)
                        .then(chrono::Utc::now)
                },
            )?;
            let (frozen, receipt) = stopped(&mut lifecycle)?;
            assert_eq!(receipt.stream_id, stream);
            assert!(receipt.stopped_at >= armed_at && frozen.frames >= opened.frames);
            assert!(receipt.last_captured_sequence > 0);
            assert!(receipt.last_submitted_sequence <= receipt.last_captured_sequence);
            let report = lifecycle.last_report().expect("native report");
            assert!(matches!(
                report.stop_reason,
                PumpStop::SourceDenied | PumpStop::StreamInvalidated
            ));
            assert!(!report.gap_metadata_overflow);
            assert!(
                report
                    .gaps
                    .iter()
                    .filter(|gap| gap.reason == GapReason::StopBoundary)
                    .all(|gap| gap.end_frame == report.captured_end_frame
                        && gap.end_frame.is_some_and(|end| end > gap.first_frame))
            );
            let gaps = report.gaps.clone();
            let reason = format!("{:?}", report.stop_reason);

            thread::sleep(Duration::from_millis(200));
            if session_locked(session_id) != Some(true) {
                return Err("keep the session locked until the native stop is checked".into());
            }
            unchanged(&mut lifecycle, &frozen, &receipt);
            let unlock_observed = wait(
                Duration::from_secs(45),
                "waiting for the operator to unlock",
                || {
                    (session_locked(session_id) == Some(false) && guard.signals.allowed())
                        .then(chrono::Utc::now)
                },
            )?;
            unchanged(&mut lifecycle, &frozen, &receipt);
            println!(
                "{}",
                json!({
                    "event": "lock_round_complete", "round": version,
                    "stream": stream, "lock_observed_at": lock_observed, "unlocked_observed_at": unlock_observed,
                    "stopped_at": receipt.stopped_at, "native_stop": receipt.native_stop, "stop_reason": reason,
                    "last_captured_sequence": receipt.last_captured_sequence,
                    "last_submitted_sequence": receipt.last_submitted_sequence,
                    "frames_when_stopped": frozen.frames, "gaps": gaps,
                    "stable_while_locked_and_after_unlock": true,
                })
            );
        }
        drop(lifecycle);
        drop(output);
        drain.join().expect("discard-only audio sink");
        Ok(())
    }
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    windows_probe::run()
}

#[cfg(not(windows))]
fn main() {
    panic!("Windows required");
}
