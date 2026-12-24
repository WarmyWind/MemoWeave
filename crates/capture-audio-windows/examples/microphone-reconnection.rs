//! Exercise a single operator-selected microphone across a physical unplug.
//! Audio blocks are dropped in memory. The probe publishes only native metadata.
#[cfg(windows)]
mod probe {
    use memoweave_capture_audio_windows::{
        AudioError, AudioRoute, CaptureGate,
        buffer::{GapReason, RawAudioBlock},
        lifecycle::{CaptureHealth, CaptureLifecycle, CaptureStopReceipt, SessionObservation},
        native::{AudioEndpoint, endpoints, select_process},
        pump::PumpStop,
        session::SessionGuard,
    };
    use memoweave_domain::{BootId, RunId, StreamId};
    use memoweave_policy::{ControlIntent, DesiredState, ObservedState};
    use serde_json::json;
    use std::{
        error::Error,
        io,
        sync::{Arc, mpsc::sync_channel},
        thread,
        time::{Duration, Instant},
    };

    type Result<T> = std::result::Result<T, Box<dyn Error>>;

    fn microphone(label: &str) -> std::result::Result<Option<AudioEndpoint>, AudioError> {
        let mut matched = endpoints()?
            .into_iter()
            .filter(|endpoint| endpoint.capture && endpoint.name.contains(label));
        let first = matched.next();
        if matched.next().is_some() {
            return Err(AudioError::Invalid);
        }
        Ok(first)
    }

    fn wait<T>(
        duration: Duration,
        description: &str,
        mut observe: impl FnMut() -> std::result::Result<Option<T>, AudioError>,
    ) -> Result<T> {
        let until = Instant::now() + duration;
        loop {
            if let Some(value) = observe()? {
                return Ok(value);
            }
            if Instant::now() >= until {
                return Err(io::Error::new(io::ErrorKind::TimedOut, description).into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn active(lifecycle: &mut CaptureLifecycle) -> Result<SessionObservation> {
        wait(
            Duration::from_secs(5),
            "waiting for native input frames",
            || {
                let state = lifecycle.poll();
                Ok((state.native_input_open && state.frames >= 4096).then_some(state))
            },
        )
    }

    fn stopped(
        lifecycle: &mut CaptureLifecycle,
    ) -> Result<(SessionObservation, CaptureStopReceipt)> {
        wait(
            Duration::from_secs(15),
            "waiting for native release",
            || {
                let mut state = lifecycle.poll();
                Ok(if state.input_stopped && !state.native_input_open {
                    state.stop_receipt.take().map(|receipt| (state, receipt))
                } else {
                    None
                })
            },
        )
    }

    pub fn run() -> Result<()> {
        let mut args = std::env::args().skip(1);
        let label = args
            .next()
            .ok_or("specify the approved USB microphone label")?;
        if label.trim().is_empty() || args.next().is_some() {
            return Err("usage: microphone-reconnection <approved microphone label>".into());
        }
        let endpoint = microphone(&label)?.ok_or("approved microphone is not active")?;
        let guard = SessionGuard::start()?;
        let gate = |route: &AudioRoute| -> CaptureGate {
            let route = route.clone();
            let signals = guard.signals.clone();
            let generation = signals.generation();
            Arc::new(move |candidate| {
                candidate == &route && signals.allowed() && signals.generation() == generation
            })
        };
        let source = "physical-microphone-reconnection";
        let boot = BootId::new();
        let intent = |version, desired| ControlIntent {
            controller_boot: boot,
            operation_id: RunId::new(),
            source_id: source.into(),
            version,
            desired,
            issued_at_ms: version,
        };
        let (output, blocks) = sync_channel::<RawAudioBlock>(2);
        let drain = thread::spawn(move || while blocks.recv().is_ok() {});
        let mut capture = CaptureLifecycle::new(source.into(), boot)?;
        let route = AudioRoute::Microphone {
            endpoint_id: endpoint.id.clone(),
        };
        let original = capture.start(
            &intent(1, DesiredState::Active),
            route.clone(),
            gate(&route),
            output.clone(),
        )?;
        let opened = active(&mut capture)?;
        println!(
            "{}",
            json!({"event": "ready_for_operator_unplug", "endpoint_label": endpoint.name,
            "stream": original, "frames": opened.frames})
        );

        let unplugged = wait(
            Duration::from_secs(90),
            "waiting for operator to unplug the microphone",
            || {
                Ok((!endpoints()?
                    .iter()
                    .any(|value| value.capture && value.id == endpoint.id))
                .then(chrono::Utc::now))
            },
        )?;
        let (frozen, receipt) = stopped(&mut capture)?;
        assert_eq!(frozen.health, CaptureHealth::Unavailable);
        assert_eq!(
            frozen.ack.as_ref().map(|ack| ack.observed),
            Some(ObservedState::Unavailable)
        );
        assert_eq!(receipt.stream_id, original);
        assert!(
            receipt.last_captured_sequence > 0
                && receipt.last_submitted_sequence <= receipt.last_captured_sequence
        );
        let report = capture
            .last_report()
            .expect("native capture report after unplug");
        assert!(matches!(
            report.stop_reason,
            PumpStop::StreamInvalidated | PumpStop::DeviceFailed
        ));
        assert!(!report.gap_metadata_overflow);
        assert!(
            report
                .gaps
                .iter()
                .any(|gap| gap.reason == GapReason::InputLost && gap.end_frame.is_none())
        );
        println!(
            "{}",
            json!({"event": "physical_loss_confirmed", "endpoint_absent_at": unplugged,
            "native_stop_at": receipt.stopped_at, "native_stop": receipt.native_stop,
            "stop_reason": format!("{:?}", report.stop_reason), "frames": frozen.frames,
            "last_captured_sequence": receipt.last_captured_sequence,
            "last_submitted_sequence": receipt.last_submitted_sequence, "gaps": report.gaps})
        );

        let mut alternate = CaptureLifecycle::new(source.into(), boot)?;
        let loopback = select_process(std::process::id())?;
        let independent = alternate.start(
            &intent(1, DesiredState::Active),
            loopback.clone(),
            gate(&loopback),
            output.clone(),
        )?;
        let alternate_frames = active(&mut alternate)?.frames;
        alternate.control(&intent(2, DesiredState::Stopped))?;
        assert_eq!(stopped(&mut alternate)?.1.stream_id, independent);
        assert_ne!(original, independent);
        println!(
            "{}",
            json!({"event": "ready_for_operator_replug", "distinct_process_route": independent,
            "distinct_process_route_frames": alternate_frames})
        );

        let replacement = wait(
            Duration::from_secs(90),
            "waiting for operator to reconnect the microphone",
            || microphone(&label),
        )?;
        let still_stopped = capture.poll();
        assert!(still_stopped.input_stopped && !still_stopped.native_input_open);
        assert_eq!(still_stopped.frames, frozen.frames);
        assert_eq!(
            still_stopped.last_captured_sequence,
            frozen.last_captured_sequence
        );
        assert_eq!(
            still_stopped
                .stop_receipt
                .expect("old stop receipt")
                .stopped_at,
            receipt.stopped_at
        );
        assert_eq!(still_stopped.stream_id, Some(original));

        let different_endpoint = replacement.id != endpoint.id;
        let next_route = AudioRoute::Microphone {
            endpoint_id: replacement.id,
        };
        let next: StreamId = capture.start(
            &intent(2, DesiredState::Active),
            next_route.clone(),
            gate(&next_route),
            output.clone(),
        )?;
        assert_ne!(next, original);
        assert_ne!(next, independent);
        let new_frames = active(&mut capture)?.frames;
        capture.control(&intent(3, DesiredState::Stopped))?;
        let (_, final_receipt) = stopped(&mut capture)?;
        assert_eq!(final_receipt.stream_id, next);
        println!(
            "{}",
            json!({"event": "complete", "old_stream_stayed_stopped": true,
            "reconnected_endpoint_changed": different_endpoint, "explicit_new_stream": next,
            "explicit_new_stream_frames": new_frames, "final_native_stop": final_receipt.native_stop,
            "audio_retained_bytes": 0})
        );
        drop(output);
        drain.join().expect("discard-only audio sink");
        Ok(())
    }
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    probe::run()
}

#[cfg(not(windows))]
fn main() {
    panic!("Windows required");
}
