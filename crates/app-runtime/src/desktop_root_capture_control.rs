//! Capture-only control never cancels model work or creates a source/grant.
use super::*;

pub(super) struct CapturePause {
    version: u64,
    snapshot_revision: u64,
    global_version: Option<u64>,
    paused: bool,
    included: [bool; 3],
    pending: [bool; 3],
    errors: [Option<UiError>; 3],
}
impl Default for CapturePause {
    fn default() -> Self {
        Self {
            version: 1,
            snapshot_revision: 0,
            global_version: None,
            paused: false,
            included: [false; 3],
            pending: [false; 3],
            errors: std::array::from_fn(|_| None),
        }
    }
}
fn busy() -> UiError {
    error("capture_control_busy", "来源控制正在处理，请稍后核对。")
}
impl DesktopRoot {
    pub(super) fn clear_capture_pause_for_emergency(&self, control_version: u64) {
        self.capture_admission.set_capture_paused(false);
        if let Ok(mut state) = self.capture_control.try_lock() {
            let changed = state.paused
                || state
                    .global_version
                    .is_some_and(|version| version != control_version);
            if changed {
                if let Some(next) = state
                    .version
                    .checked_add(1)
                    .filter(|v| *v <= MAX_WIRE_INTEGER)
                {
                    state.version = next;
                }
                state.paused = false;
                state.included = [false; 3];
                state.pending = [false; 3];
                state.errors = std::array::from_fn(|_| None);
            }
            state.global_version = Some(control_version);
        }
    }
    pub(super) fn clear_capture_pause_for_memory_disable(&self) {
        self.capture_admission.set_capture_paused(false);
        if let Ok(mut state) = self.capture_control.lock() {
            let changed = state.paused
                || state.included.iter().any(|v| *v)
                || state.pending.iter().any(|v| *v)
                || state.errors.iter().any(Option::is_some);
            if changed {
                if let Some(next) = state
                    .version
                    .checked_add(1)
                    .filter(|v| *v <= MAX_WIRE_INTEGER)
                {
                    state.version = next;
                }
                state.paused = false;
                state.included = [false; 3];
                state.pending = [false; 3];
                state.errors = std::array::from_fn(|_| None);
            }
        }
        self.phone_sync.restrict_capture();
    }
    fn synchronize_capture_emergency(&self, state: &mut CapturePause) -> Result<(), UiError> {
        let (control, _, _) = self.controls.snapshot()?;
        if state
            .global_version
            .is_some_and(|version| version != control.version)
            || (control.blocked && state.paused)
        {
            state.version = state
                .version
                .checked_add(1)
                .filter(|v| *v <= MAX_WIRE_INTEGER)
                .ok_or_else(busy)?;
            // Emergency stop supersedes unified capture pause and invalidates the
            // previous resume set so recovering global work never leaves capture deadlocked.
            state.paused = false;
            self.capture_admission.set_capture_paused(false);
            state.included = [false; 3];
            state.pending = [false; 3];
            state.errors = std::array::from_fn(|_| None);
        }
        state.global_version = Some(control.version);
        Ok(())
    }
    fn capture_observations(
        &self,
    ) -> [Option<crate::desktop_global_control::CaptureStopObservation>; 3] {
        [
            self.audio.control_observation(AudioInputKind::Microphone),
            self.audio.control_observation(AudioInputKind::Computer),
            self.screen.control_observation().map(|sequence| {
                crate::desktop_global_control::CaptureStopObservation {
                    input_stopped: true,
                    cleanup_finished: true,
                    last_sequence: sequence,
                    audio_stop_receipt: None,
                }
            }),
        ]
    }
    fn dispatch_capture_pause(&self, state: &mut CapturePause) {
        if self.controls.blocked() {
            return;
        }
        for i in 0..3 {
            if !state.included[i] || !state.pending[i] {
                continue;
            }
            let result = match i {
                0 => self.audio.pause(AudioInputKind::Microphone),
                1 => self.audio.pause(AudioInputKind::Computer),
                _ => self.screen.pause(),
            };
            state.errors[i] = result.err();
            state.pending[i] = state.errors[i].is_some();
        }
    }
    fn capture_control_view(&self, state: &mut CapturePause) -> Result<DesktopView, UiError> {
        let observations = self.capture_observations();
        let local_confirmed = observations
            .iter()
            .zip(state.included)
            .all(|(o, included)| {
                !included
                    || o.as_ref()
                        .is_some_and(|o| o.input_stopped && o.cleanup_finished)
            });
        state.snapshot_revision = state
            .snapshot_revision
            .checked_add(1)
            .filter(|v| *v <= MAX_WIRE_INTEGER)
            .ok_or_else(busy)?;
        let mut endpoints = Vec::new();
        for (i, id) in ["pc-microphone", "pc-computer-audio", "pc-screen"]
            .into_iter()
            .enumerate()
        {
            let o = observations[i].as_ref();
            endpoints.push(CaptureControlEndpoint {
                id: id.into(),
                included: state.included[i],
                input_stopped: o.map(|v| v.input_stopped),
                cleanup_finished: o.map(|v| v.cleanup_finished),
                last_sequence: o.and_then(|v| v.last_sequence),
                audio_stop_receipt: o.and_then(|v| v.audio_stop_receipt.clone()),
                error: state.errors[i].as_ref().map(|e| e.message.clone()),
            });
        }
        let (phone_included, phone_stop) = self.phone_sync.capture_pause_status()?;
        endpoints.push(CaptureControlEndpoint {
            id: "phone-capture".into(),
            included: phone_included,
            input_stopped: phone_stop.map(|_| true),
            cleanup_finished: phone_stop.map(|_| true),
            last_sequence: phone_stop.flatten(),
            audio_stop_receipt: None,
            error: None,
        });
        Ok(DesktopView::CaptureControl {
            control: CaptureControlStatus {
                snapshot_revision: state.snapshot_revision,
                version: state.version,
                paused: state.paused,
                local_confirmed,
                blocked_by_emergency: self.controls.blocked(),
                phone_paired: self.phone_sync.has_paired_devices(),
                endpoints,
            },
        })
    }
    pub(super) fn capture_control_status(&self) -> Result<DesktopView, UiError> {
        let mut state = self.capture_control.try_lock().map_err(|_| busy())?;
        self.synchronize_capture_emergency(&mut state)?;
        if state.paused {
            self.dispatch_capture_pause(&mut state);
        }
        self.capture_control_view(&mut state)
    }
    pub(super) fn pause_all_capture(&self) -> Result<DesktopView, UiError> {
        let _command = self.capture_commands.try_lock().map_err(|_| busy())?;
        let mut state = self.capture_control.try_lock().map_err(|_| busy())?;
        self.synchronize_capture_emergency(&mut state)?;
        if !state.paused {
            // Snapshot only currently running sources. An individually paused,
            // stopped or unavailable source is never added by global resume.
            let DesktopView::AudioCaptureStatus { inputs, .. } = self.audio.status()? else {
                return Err(busy());
            };
            let DesktopView::ScreenCaptureStatus { input, .. } = self.screen.status()? else {
                return Err(busy());
            };
            let audio = [AudioInputKind::Microphone, AudioInputKind::Computer].map(|kind| {
                inputs.iter().any(|i| {
                    i.input == kind
                        && !i.input_stopped
                        && !i.cleanup_pending
                        && !matches!(
                            i.state.as_str(),
                            "paused" | "pausing" | "unavailable" | "stalled"
                        )
                })
            });
            state.included = [
                audio[0],
                audio[1],
                input.as_ref().is_some_and(|i| {
                    !i.input_stopped
                        && !i.cleanup_pending
                        && !matches!(i.state.as_str(), "paused" | "pausing" | "unavailable")
                }),
            ];
            state.pending = state.included;
            state.version = state
                .version
                .checked_add(1)
                .filter(|v| *v <= MAX_WIRE_INTEGER)
                .ok_or_else(busy)?;
            state.errors = std::array::from_fn(|_| None);
            state.paused = true;
            self.capture_admission.set_capture_paused(true);
            self.phone_sync.expect_capture_pause();
        }
        self.dispatch_capture_pause(&mut state);
        let view = self.capture_control_view(&mut state)?;
        drop(state);
        self.notify_control_state_changed();
        Ok(view)
    }
    pub(super) fn resume_paused_capture(&self, expected: u64) -> Result<DesktopView, UiError> {
        let _command = self.capture_commands.try_lock().map_err(|_| busy())?;
        let mut state = self.capture_control.try_lock().map_err(|_| busy())?;
        self.synchronize_capture_emergency(&mut state)?;
        if state.version != expected || self.controls.blocked() {
            return Err(error(
                "capture_state_changed",
                "控制状态已变化，请核对停止状态后重试。",
            ));
        }
        if !state.paused {
            return self.capture_control_view(&mut state);
        }
        let observations = self.capture_observations();
        if !observations
            .iter()
            .zip(state.included)
            .all(|(o, included)| {
                !included
                    || o.as_ref()
                        .is_some_and(|o| o.input_stopped && o.cleanup_finished)
            })
        {
            return Err(error(
                "capture_pause_unconfirmed",
                "仍有来源停采或收尾尚未确认。",
            ));
        }
        state.version = state
            .version
            .checked_add(1)
            .filter(|v| *v <= MAX_WIRE_INTEGER)
            .ok_or_else(busy)?;
        // Source commands share capture_commands. No unrelated source can be
        // opened during this transition; the emergency latch stays independent.
        self.phone_sync.finish_capture_pause()?;
        self.capture_admission.set_capture_paused(false);
        for i in 0..3 {
            if !state.included[i] {
                continue;
            }
            let result = (|| {
                let expected_policy = self
                    .profile
                    .policy()
                    .cache_stamp()
                    .map_err(|_| busy())?
                    .epochs
                    .policy;
                match i {
                    0 => self
                        .audio
                        .resume(AudioInputKind::Microphone, expected_policy),
                    1 => self.audio.resume(AudioInputKind::Computer, expected_policy),
                    _ => self.screen.resume(expected_policy),
                }
            })();
            state.errors[i] = result.err();
        }
        state.paused = false;
        let view = self.capture_control_view(&mut state)?;
        drop(state);
        self.notify_control_state_changed();
        Ok(view)
    }
}
