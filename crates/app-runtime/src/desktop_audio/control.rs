//! Non-blocking emergency stop (`restrict`), pause/resume/stop lifecycle, status, and notice reporting.
use super::*;

impl DesktopAudio {
    pub(super) fn register_stop_signal(
        &self,
        capture_stop: &Arc<AtomicBool>,
        cancel_processing: &Arc<AtomicBool>,
        progress: Option<&Arc<AudioProgress>>,
    ) {
        if let Ok(mut signals) = self.stop_signals.lock() {
            signals.retain(|s| {
                Arc::strong_count(&s.capture_stop) > 1
                    || Arc::strong_count(&s.cancel_processing) > 1
            });
            signals.push(AudioStopSignal {
                capture_stop: capture_stop.clone(),
                cancel_processing: cancel_processing.clone(),
                progress: progress.cloned(),
            });
        }
    }
    pub(crate) fn has_active_stop_targets(&self) -> bool {
        if self.stop_signals.lock().is_ok_and(|signals| {
            signals.iter().any(|s| {
                (Arc::strong_count(&s.capture_stop) > 1
                    || Arc::strong_count(&s.cancel_processing) > 1)
                    && (!s.capture_stop.load(Ordering::Acquire)
                        || !s.cancel_processing.load(Ordering::Acquire))
            })
        }) {
            return true;
        }
        let remote_active = match self.meeting_remote.try_lock() {
            Ok(mut slot) => slot.as_mut().is_some_and(|r| !r.control.poll().input_stopped),
            Err(_) => true,
        };
        if remote_active {
            return true;
        }
        match self.running.try_lock() {
            Ok(mut rows) => rows.values_mut().any(|r| {
                r.desired != DesiredState::Stopped || !r.control.poll().input_stopped
            }),
            Err(_) => true,
        }
    }
    pub(super) fn emit_idle_level_nonblocking(&self) {
        let sensitivity = self.current_sensitivity();
        let noise_floor_db = f32::from_bits(self.live_noise_floor_db.load(Ordering::Acquire));
        let updated_ms = chrono::Utc::now().timestamp_millis();
        let snapshot = AudioLiveLevel {
            active: false,
            device_name: None,
            rms: 0.0,
            db_fs: -96.0,
            noise_floor_db,
            vad_active: false,
            clipping: false,
            sensitivity,
            updated_ms,
        };
        if let Ok(mut slot) = self.live_level.try_lock() {
            *slot = snapshot.clone();
        }
        if let Ok(guard) = self.level_callback.try_lock()
            && let Some(cb) = guard.as_ref()
            && let Ok(val) = serde_json::to_value(&snapshot)
        {
            cb(val);
        }
    }
    pub fn restrict(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut signals) = self.stop_signals.lock() {
            for signal in signals.iter() {
                signal.capture_stop.store(true, Ordering::Release);
                signal.cancel_processing.store(true, Ordering::Release);
                if let Some(progress) = &signal.progress {
                    progress
                        .proactive_phase
                        .store(PROACTIVE_PHASE_OFF, Ordering::Release);
                }
            }
            signals.retain(|s| {
                Arc::strong_count(&s.capture_stop) > 1
                    || Arc::strong_count(&s.cancel_processing) > 1
            });
        }
        // Non-blocking stop only: NEVER call blocking SQLite `policy().replace_grants(...)`
        // inside `restrict()`, honoring `DeletionCoordinator`'s non-blocking invalidator contract.
        self.restrict_meeting_remote();
        let mut emit_idle = false;
        if let Ok(mut running) = self.running.try_lock() {
            for r in running.values_mut() {
                r.desired = DesiredState::Stopped;
                r.user_or_policy_stopped = true;
                r.capture_stop.store(true, Ordering::Release);
                r.cancel_processing.store(true, Ordering::Release);
                r.progress
                    .proactive_phase
                    .store(PROACTIVE_PHASE_OFF, Ordering::Release);
                r.version = r.version.saturating_add(1);
                let _ = r.control.control(&intent(
                    self.boot,
                    r.resource.id.clone(),
                    r.version,
                    DesiredState::Stopped,
                ));
            }
            emit_idle = !running.values_mut().any(|r| {
                r.desired == DesiredState::Active && !r.control.poll().input_stopped
            });
        }
        if emit_idle {
            self.emit_idle_level_nonblocking();
        }
    }
    pub fn pause(&self, input: AudioInputKind) -> Result<DesktopView, UiError> {
        let _serial = self.serial.try_lock().map_err(|_| failed())?;
        let mut rows = self.running.try_lock().map_err(|_| failed())?;
        if let Some(r) = rows.get_mut(&key(input))
            && r.desired == DesiredState::Active
        {
            r.version = r
                .version
                .checked_add(1)
                .filter(|v| *v <= MAX_WIRE_INTEGER)
                .ok_or_else(failed)?;
            r.control
                .control(&intent(
                    self.boot,
                    r.resource.id.clone(),
                    r.version,
                    DesiredState::Paused,
                ))
                .map_err(|_| failed())?;
            r.desired = DesiredState::Paused;
            r.user_or_policy_stopped = true;
            if r.choice.proactive {
                r.progress
                    .proactive_phase
                    .store(PROACTIVE_PHASE_PAUSED, Ordering::Release);
            }
        }
        drop(rows);
        if input == AudioInputKind::Microphone {
            self.detach_meeting_remote(false);
        }
        self.emit_idle_level_if_inactive();
        self.status()
    }
    pub fn resume(
        &self,
        input: AudioInputKind,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let (choice, kept) = {
            let rows = self.running.try_lock().map_err(|_| failed())?;
            let r = rows
                .get(&key(input))
                .filter(|r| r.desired == DesiredState::Paused)
                .ok_or_else(failed)?;
            (
                r.choice.clone(),
                RetainedAudio {
                    resource: r.resource.clone(),
                    perception: r.perception,
                    version: r.version,
                    progress: r.progress.clone(),
                },
            )
        };
        self.start_choice(choice, expected_policy, Some(kept))
    }
    pub fn stop(&self, input: AudioInputKind) -> Result<DesktopView, UiError> {
        self.stop_internal(input, true)
    }
    pub(super) fn stop_internal(
        &self,
        input: AudioInputKind,
        disarm_if_proactive: bool,
    ) -> Result<DesktopView, UiError> {
        let (perception, was_proactive) = {
            let mut running = self.running.lock().map_err(|_| failed())?;
            if let Some(r) = running.get_mut(&key(input)) {
                r.desired = DesiredState::Stopped;
                r.user_or_policy_stopped = true;
                r.capture_stop.store(true, Ordering::Release);
                r.progress
                    .proactive_phase
                    .store(PROACTIVE_PHASE_OFF, Ordering::Release);
                r.version = r.version.saturating_add(1);
                r.control
                    .control(&intent(
                        self.boot,
                        r.resource.id.clone(),
                        r.version,
                        DesiredState::Stopped,
                    ))
                    .map_err(|_| failed())?;
                (Some(r.perception), r.choice.proactive)
            } else {
                (None, false)
            }
        };
        if disarm_if_proactive && input == AudioInputKind::Microphone && was_proactive {
            self.disarm_proactive();
        }
        if input == AudioInputKind::Microphone {
            self.detach_meeting_remote(false);
        }
        if let Some(id) = perception {
            let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
            let mut grants = snapshot.grants;
            if memoweave_policy::revoke_grant(&mut grants, id, chrono::Utc::now()) {
                self.profile
                    .policy()
                    .replace_grants(snapshot.epochs.policy, grants, "explicit-native-audio-stop")
                    .map_err(|_| failed())?;
            }
        }
        self.emit_idle_level_if_inactive();
        self.status()
    }
    pub fn status(&self) -> Result<DesktopView, UiError> {
        let mut running = self.running.lock().map_err(|_| failed())?;
        let mut inputs = vec![];
        for r in running.values_mut() {
            let observation = r.control.poll();
            if r.sink.as_ref().is_some_and(|s| s.is_finished())
                && let Some(worker) = r.sink.take()
            {
                let _ = worker.join();
            }
            let vad_phase = r.progress.proactive_phase.load(Ordering::Acquire);
            let vad_speech_active = r.choice.proactive
                && r.desired == DesiredState::Active
                && !observation.input_stopped
                && vad_phase == PROACTIVE_PHASE_RECORDING;
            let state = match observation.health {
                _ if observation.input_stopped
                    && r.progress.storage_blocked.load(Ordering::Acquire) =>
                {
                    "storage_blocked"
                }
                CaptureHealth::Unavailable => "unavailable",
                CaptureHealth::NativeOff if r.desired == DesiredState::Paused => "paused",
                _ if r.desired == DesiredState::Paused => "pausing",
                CaptureHealth::Starting => "starting",
                CaptureHealth::Live | CaptureHealth::Silent if r.choice.proactive => {
                    if vad_speech_active {
                        "auto_recording"
                    } else {
                        "listening_standby"
                    }
                }
                CaptureHealth::Live => "recording",
                CaptureHealth::Silent => "silent",
                CaptureHealth::Stalled => "stalled",
                CaptureHealth::NativeOff => "stopped",
            };
            inputs.push(AudioCaptureState {
                input: r.kind,
                label: r.label.clone(),
                state: state.into(),
                frames: observation.frames,
                stored_chunks: r.progress.stored.load(Ordering::Acquire),
                recognized_units: r.progress.recognized.load(Ordering::Acquire),
                processing_failures: r.progress.failures.load(Ordering::Acquire),
                voice_matching: r.choice.match_voice,
                proactive: r.choice.proactive,
                vad_speech_active,
                input_stopped: observation.input_stopped,
                cleanup_pending: (r.desired != DesiredState::Active
                    || observation.input_stopped
                    || r.capture_stop.load(Ordering::Acquire))
                    && (observation.native_input_open || r.sink.is_some()),
                last_captured_sequence: observation.last_captured_sequence,
                gap_intervals: r.control.last_report().map(|report| {
                    report
                        .gaps
                        .iter()
                        .filter(|gap| {
                            gap.reason
                                != memoweave_capture_audio_windows::buffer::GapReason::StopBoundary
                        })
                        .count() as u64
                }),
                stop_receipt: observation.stop_receipt.and_then(audio_stop_receipt),
            });
        }
        drop(running);
        let model_state = self.speech.state()?;
        let cfg = self.proactive_config();
        let memory_allowed = self.profile.memory_allowed(Stage::Persist)
            && self.profile.memory_allowed(Stage::QueryDisplay);
        let sched_inactive = self.perception.get().and_then(|p| {
            let ev = crate::perception_policy::evaluate_schedule(
                &p.policy(),
                chrono::Local::now(),
                crate::perception_policy::PerceptionChannel::Audio,
            );
            (!ev.active).then_some(ev.reason)
        });
        let proactive_enabled = cfg.enabled && memory_allowed;
        let proactive_phase = if !cfg.enabled {
            "off"
        } else if !memory_allowed {
            "waiting_memory"
        } else if !self.admission.processing_allowed() {
            "off"
        } else if let Some(reason) = sched_inactive {
            if reason == "snoozed" {
                "snoozed"
            } else {
                "sleeping_schedule"
            }
        } else if let Some(mic) = inputs
            .iter()
            .find(|i| i.input == AudioInputKind::Microphone && i.proactive)
        {
            match mic.state.as_str() {
                "auto_recording" => "recording",
                "listening_standby" | "starting" => "standby",
                "paused" | "pausing" => "paused",
                "unavailable" | "stalled" | "storage_blocked" => "unavailable",
                _ if self.admission.capture_paused() => "paused",
                _ => "stopped",
            }
        } else if self.admission.capture_paused() {
            "paused"
        } else if model_state != "ready" {
            "waiting_model"
        } else {
            "no_microphone"
        };
        let has_recording = inputs
            .iter()
            .any(|i| matches!(i.state.as_str(), "recording" | "silent" | "auto_recording"));
        let has_listening = inputs
            .iter()
            .any(|i| matches!(i.state.as_str(), "listening_standby" | "starting"));
        let processing_stage = self
            .activity
            .processing_stage(has_recording, has_listening)
            .to_owned();
        let kb_ref = self.coalescer.get().map(|c| c.kb().as_ref());
        let (recent_activities, last_activity_at_ms) =
            self.activity.snapshot_with_kb_hydration(kb_ref);
        Ok(DesktopView::AudioCaptureStatus {
            model_state,
            inputs,
            proactive_enabled,
            proactive_phase: proactive_phase.into(),
            preferred_microphone: cfg.preferred_label,
            meeting_dual_track: self.meeting_dual_track_status(),
            processing_stage,
            recent_activities,
            last_activity_at_ms,
        })
    }
    pub(crate) fn notice_states(&self) -> Result<Vec<AudioNoticeState>, UiError> {
        let mut running = self.running.lock().map_err(|_| failed())?;
        running
            .values_mut()
            .map(|r| {
                let observation = r.control.poll();
                let intended_stop =
                    r.user_or_policy_stopped || r.desired != DesiredState::Active;
                Ok(AudioNoticeState {
                    task: RunId::try_from(uuid::Uuid::from(r.perception)).map_err(|_| failed())?,
                    active: !observation.input_stopped
                        || r.sink.as_ref().is_some_and(|s| !s.is_finished()),
                    stopping: r.capture_stop.load(Ordering::Acquire) || observation.input_stopped,
                    stored: r.progress.stored.load(Ordering::Acquire),
                    failures: r.progress.failures.load(Ordering::Acquire),
                    capture_fault: r.progress.storage_blocked.load(Ordering::Acquire)
                        || (!intended_stop
                            && matches!(
                                observation.health,
                                CaptureHealth::Stalled | CaptureHealth::Unavailable
                            )),
                    user_or_policy_stopped: intended_stop,
                })
            })
            .collect()
    }
    pub fn quiescent(&self) -> bool {
        self.status().is_ok_and(|v|matches!(v,DesktopView::AudioCaptureStatus{inputs,..} if inputs.iter().all(|i|i.input_stopped&&!i.cleanup_pending)))
    }
    pub(crate) fn control_observation(
        &self,
        kind: AudioInputKind,
    ) -> Option<crate::desktop_global_control::CaptureStopObservation> {
        let mut rows = self.running.try_lock().ok()?;
        let Some(r) = rows.get_mut(&key(kind)) else {
            return Some(crate::desktop_global_control::CaptureStopObservation {
                input_stopped: true,
                cleanup_finished: true,
                last_sequence: None,
                audio_stop_receipt: None,
            });
        };
        let observation = r.control.poll();
        if r.sink.as_ref().is_some_and(|s| s.is_finished())
            && let Some(worker) = r.sink.take()
        {
            let _ = worker.join();
        }
        Some(crate::desktop_global_control::CaptureStopObservation {
            input_stopped: observation.input_stopped,
            cleanup_finished: observation.input_stopped && r.sink.is_none(),
            last_sequence: observation.last_captured_sequence,
            audio_stop_receipt: observation.stop_receipt.and_then(audio_stop_receipt),
        })
    }
    pub fn source_status(&self) -> Result<SourceStatus, UiError> {
        let DesktopView::AudioCaptureStatus {
            inputs,
            proactive_enabled,
            proactive_phase,
            ..
        } = self.status()?
        else {
            return Err(failed());
        };
        let live = inputs
            .iter()
            .filter(|i| {
                matches!(
                    i.state.as_str(),
                    "recording" | "silent" | "listening_standby" | "auto_recording"
                )
            })
            .count();
        let proactive_recording = proactive_enabled && proactive_phase == "recording";
        let proactive_standby = proactive_enabled && proactive_phase == "standby";
        let proactive_paused = proactive_enabled && proactive_phase == "paused";
        let proactive_snoozed = proactive_enabled && proactive_phase == "snoozed";
        let proactive_sleeping = proactive_enabled && proactive_phase == "sleeping_schedule";
        Ok(SourceStatus {
            id: "microphone".into(),
            label: "音频".into(),
            state: if inputs
                .iter()
                .any(|i| i.cleanup_pending || i.state == "starting")
            {
                Readiness::WaitingAck
            } else if live > 0 {
                Readiness::Ready
            } else if proactive_snoozed || proactive_sleeping {
                Readiness::Paused
            } else if inputs.is_empty() {
                Readiness::NotReady
            } else if inputs
                .iter()
                .any(|i| matches!(i.state.as_str(), "unavailable" | "stalled"))
            {
                Readiness::Failed
            } else if inputs.iter().any(|i| i.state == "paused") {
                Readiness::Paused
            } else {
                Readiness::NotReady
            },
            detail: if inputs.iter().any(|i| i.cleanup_pending) {
                if inputs.iter().all(|i| i.input_stopped) {
                    "音频已停采，正在处理已缓存片段".into()
                } else {
                    "正在等待音频输入停采回执".into()
                }
            } else if proactive_recording {
                "主动感知 · 检测到人声 · 正在自动录制".into()
            } else if proactive_standby
                && inputs.iter().any(|i| i.state == "listening_standby")
            {
                "主动感知 · 监听待机，检测到人声自动录制".into()
            } else if inputs.iter().any(|i| i.state == "starting") {
                "正在打开所选音频输入".into()
            } else if proactive_standby {
                "主动感知 · 监听待机，检测到人声自动录制".into()
            } else if live > 0 {
                format!("正在记录 {live} 路获准音频，文字由本机识别")
            } else if proactive_snoozed {
                "今日已暂停，次日 00:00 自动恢复".into()
            } else if proactive_sleeping {
                "主动感知已就绪 · 非感知时段休眠中".into()
            } else if inputs.is_empty() {
                if proactive_enabled && proactive_phase == "waiting_model" {
                    "主动感知已开启，等待语音组件就绪".into()
                } else if proactive_enabled && proactive_phase == "waiting_memory" {
                    "主动感知已开启，请先开启工作记忆".into()
                } else if proactive_enabled && proactive_phase == "no_microphone" {
                    "未检测到可用麦克风输入".into()
                } else {
                    "尚未选择音频输入".into()
                }
            } else if inputs.iter().any(|i| i.state == "storage_blocked") {
                "本机资料库空间核对未通过，音频采集已停止".into()
            } else if inputs
                .iter()
                .any(|i| matches!(i.state.as_str(), "unavailable" | "stalled"))
            {
                "音频输入不可用或已断流，请核对设备后重新选择".into()
            } else if proactive_paused {
                "主动感知已暂停，恢复后继续监听待机".into()
            } else if inputs.iter().any(|i| i.state == "paused") {
                "音频采集已暂停；可在核对当前权限后恢复原音源".into()
            } else {
                "音频输入已停止".into()
            },
        })
    }
}
