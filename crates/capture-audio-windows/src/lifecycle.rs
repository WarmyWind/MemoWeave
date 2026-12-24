//! C0 controls return Pending until the native input thread actually stopped. They never join the sink.
#[cfg(windows)]
mod windows_lifecycle {
    use crate::{buffer::RawAudioBlock, native::NativeStop, pump::*, *};
    use memoweave_domain::{BootId, StreamId};
    use memoweave_policy::{ControlAck, ControlIntent, DesiredState, ObservedState};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc::SyncSender,
        },
        thread::JoinHandle,
        time::Duration,
    };
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CaptureHealth {
        Starting,
        Live,
        Silent,
        Stalled,
        NativeOff,
        Unavailable,
    }
    pub struct SessionObservation {
        pub stream_id: Option<StreamId>,
        pub health: CaptureHealth,
        pub ack: Option<ControlAck>,
        pub frames: u64,
        pub native_input_open: bool,
        /// Joined input worker with native closure, or no completed native open.
        pub input_stopped: bool,
        pub last_captured_sequence: Option<u64>,
        pub stop_receipt: Option<CaptureStopReceipt>,
    }
    pub struct CaptureStopReceipt {
        pub stream_id: StreamId,
        pub stopped_at: chrono::DateTime<chrono::Utc>,
        pub last_captured_sequence: u64,
        pub last_submitted_sequence: u64,
        pub native_stop: NativeStop,
    }
    struct Running {
        stream: StreamId,
        stop: Arc<AtomicBool>,
        permit: Arc<AtomicBool>,
        monitor: Arc<PumpMonitor>,
        worker: JoinHandle<Result<PumpReport, AudioError>>,
    }
    pub struct CaptureLifecycle {
        source_id: String,
        controller_boot: BootId,
        version: u64,
        desired: DesiredState,
        running: Option<Running>,
        last_report: Option<PumpReport>,
        last_stream: Option<StreamId>,
        last_opened: bool,
        failed: bool,
    }
    impl CaptureLifecycle {
        pub fn new(source_id: String, controller_boot: BootId) -> Result<Self, AudioError> {
            if source_id.is_empty() || source_id.len() > 256 {
                return Err(AudioError::Invalid);
            }
            Ok(Self {
                source_id,
                controller_boot,
                version: 0,
                desired: DesiredState::Stopped,
                running: None,
                last_report: None,
                last_stream: None,
                last_opened: false,
                failed: false,
            })
        }
        fn check(&self, intent: &ControlIntent) -> Result<(), AudioError> {
            if intent.source_id != self.source_id
                || intent.controller_boot != self.controller_boot
                || intent.version <= self.version
                || intent.version > memoweave_domain::MAX_WIRE_INTEGER
            {
                return Err(AudioError::Denied);
            }
            Ok(())
        }
        pub fn start(
            &mut self,
            intent: &ControlIntent,
            route: AudioRoute,
            root_gate: CaptureGate,
            output: SyncSender<RawAudioBlock>,
        ) -> Result<StreamId, AudioError> {
            self.start_with_mode(intent, route, root_gate, output, false)
        }
        pub fn start_with_mode(
            &mut self,
            intent: &ControlIntent,
            route: AudioRoute,
            root_gate: CaptureGate,
            output: SyncSender<RawAudioBlock>,
            proactive_vad: bool,
        ) -> Result<StreamId, AudioError> {
            self.start_with_mode_and_level(intent, route, root_gate, output, proactive_vad, None)
        }
        pub fn start_with_mode_and_level(
            &mut self,
            intent: &ControlIntent,
            route: AudioRoute,
            root_gate: CaptureGate,
            output: SyncSender<RawAudioBlock>,
            proactive_vad: bool,
            level_callback: Option<LevelCallback>,
        ) -> Result<StreamId, AudioError> {
            let previous = self.poll();
            self.check(intent)?;
            if intent.desired != DesiredState::Active
                || !previous.input_stopped
                || !root_gate(&route)
            {
                return Err(AudioError::Denied);
            }
            route.validate()?;
            let stream = StreamId::new();
            let permit = Arc::new(AtomicBool::new(true));
            let live = permit.clone();
            let gate: CaptureGate = Arc::new(move |r| live.load(Ordering::Acquire) && root_gate(r));
            let monitor = Arc::new(PumpMonitor::default());
            let worker_monitor = monitor.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let worker = std::thread::spawn(move || {
                run_monitored_capture_with_level(
                    route,
                    gate,
                    &worker_stop,
                    Duration::from_secs(24 * 3600),
                    output,
                    &worker_monitor,
                    proactive_vad,
                    level_callback,
                )
            });
            self.version = intent.version;
            self.desired = DesiredState::Active;
            self.failed = false;
            self.last_report = None;
            self.last_stream = Some(stream);
            self.running = Some(Running {
                stream,
                stop,
                permit,
                monitor,
                worker,
            });
            Ok(stream)
        }
        /// The stop receipt is available after the native owner has released its input and joined.
        pub fn control(&mut self, intent: &ControlIntent) -> Result<(), AudioError> {
            self.check(intent)?;
            if intent.desired == DesiredState::Active {
                return Err(AudioError::Invalid);
            }
            self.version = intent.version;
            self.desired = intent.desired;
            if let Some(running) = &self.running {
                running.permit.store(false, Ordering::Release);
                running.stop.store(true, Ordering::Release)
            }
            Ok(())
        }
        pub fn poll(&mut self) -> SessionObservation {
            if self
                .running
                .as_ref()
                .is_some_and(|r| r.worker.is_finished())
            {
                let completed = self.running.take().unwrap();
                self.last_opened = completed.monitor.opened.load(Ordering::Acquire);
                match completed.worker.join() {
                    Ok(Ok(report)) => {
                        self.failed = report.native_stop != NativeStop::Stopped
                            || matches!(
                                report.stop_reason,
                                PumpStop::DeviceFailed
                                    | PumpStop::StreamInvalidated
                                    | PumpStop::SinkClosed
                                    | PumpStop::SourceEnded
                            );
                        self.last_report = Some(report)
                    }
                    Ok(Err(AudioError::Denied))
                        if !self.last_opened && self.desired != DesiredState::Active => {}
                    _ => self.failed = true,
                }
            }
            let (health, frames, open) = if let Some(r) = &self.running {
                let opened = r.monitor.opened.load(Ordering::Acquire);
                let frames = r.monitor.frames.load(Ordering::Acquire);
                let open = r.monitor.native_active.load(Ordering::Acquire);
                let health = if !opened {
                    CaptureHealth::Starting
                } else if r
                    .monitor
                    .packet_age()
                    .is_some_and(|age| age >= Duration::from_secs(15))
                {
                    CaptureHealth::Stalled
                } else if frames > 0 && r.monitor.last_packet_silent.load(Ordering::Acquire) {
                    CaptureHealth::Silent
                } else {
                    CaptureHealth::Live
                };
                (health, frames, open)
            } else {
                (
                    if self.failed {
                        CaptureHealth::Unavailable
                    } else {
                        CaptureHealth::NativeOff
                    },
                    self.last_report.as_ref().map_or(0, |r| r.frames),
                    false,
                )
            };
            let observed = if self.failed {
                Some(ObservedState::Unavailable)
            } else if self.running.is_none() {
                Some(match self.desired {
                    DesiredState::Stopped => ObservedState::Stopped,
                    _ => ObservedState::Paused,
                })
            } else if self.desired == DesiredState::Active
                && open
                && !matches!(health, CaptureHealth::Starting | CaptureHealth::Stalled)
            {
                Some(ObservedState::Active)
            } else {
                None
            };
            let ack = observed.map(|observed| ControlAck {
                controller_boot: self.controller_boot,
                source_id: self.source_id.clone(),
                version: self.version,
                observed,
                error_key: self.failed.then(|| "audio_native_unavailable".into()),
            });
            let stop_receipt = self.last_report.as_ref().and_then(|report| {
                if !report.native_stop.confirmed() {
                    return None;
                }
                Some(CaptureStopReceipt {
                    stream_id: self.last_stream?,
                    stopped_at: report.capture_stopped_at,
                    last_captured_sequence: report.last_captured_sequence,
                    last_submitted_sequence: report.last_submitted_sequence,
                    native_stop: report.native_stop,
                })
            });
            SessionObservation {
                stream_id: self.running.as_ref().map(|r| r.stream).or(self.last_stream),
                health,
                ack,
                frames,
                native_input_open: open,
                input_stopped: self.running.is_none()
                    && (!self.last_opened || stop_receipt.is_some()),
                last_captured_sequence: self.last_report.as_ref().map(|r| r.last_captured_sequence),
                stop_receipt,
            }
        }
        pub fn last_report(&self) -> Option<&PumpReport> {
            self.last_report.as_ref()
        }
    }
    impl Drop for CaptureLifecycle {
        fn drop(&mut self) {
            if let Some(running) = &self.running {
                running.permit.store(false, Ordering::Release);
                running.stop.store(true, Ordering::Release)
            }
            // The native input is owned by this controller. Dropping a thread
            // handle is not a physical-stop observation or a completed join.
            if let Some(running) = self.running.take() {
                let _ = running.worker.join();
            }
        }
    }
}
#[cfg(windows)]
pub use windows_lifecycle::*;
