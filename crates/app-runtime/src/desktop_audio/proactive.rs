//! Proactive VAD arming, live audio level telemetry, mic self-check, and source enumeration.
use super::*;

impl DesktopAudio {
    pub(super) fn resolve_proactive_choice(&self, preferred: Option<&str>) -> Result<Option<Choice>, UiError> {
        if self.session.is_none() {
            return Ok(None);
        }
        let all = endpoints().map_err(|_| failed())?;
        let mics: Vec<_> = all.into_iter().filter(|e| e.capture).collect();
        if mics.is_empty() {
            return Ok(None);
        }
        let selected = preferred
            .and_then(|want| {
                let want_trim = want.trim();
                let stripped = want_trim.strip_prefix("麦克风 · ").unwrap_or(want_trim);
                mics.iter().find(|e| {
                    let full = format!("麦克风 · {}", e.name);
                    full == want_trim || e.name == stripped
                })
            })
            .or_else(|| mics.iter().find(|e| e.default))
            .or_else(|| mics.first())
            .map(|e| (e.id.clone(), e.name.clone(), e.default));
        let Some((endpoint_id, endpoint_name, endpoint_default)) = selected else {
            return Ok(None);
        };
        let label = format!("麦克风 · {endpoint_name}");
        let route = AudioRoute::Microphone { endpoint_id };
        route.validate().map_err(|_| failed())?;
        let option = AudioInputOption {
            id: RunId::new(),
            label,
            input: AudioInputKind::Microphone,
            default: endpoint_default,
            isolated_voice_available: false,
        };
        Ok(Some(Choice {
            option,
            route,
            match_voice: false,
            proactive: true,
            until: Instant::now() + Duration::from_secs(600),
        }))
    }
    pub fn set_proactive_audio(
        &self,
        enabled: bool,
        preferred_label: Option<String>,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
        if snapshot.epochs.policy != expected_policy {
            return Err(error("settings_changed", "授权版本已变化，请刷新后重试。"));
        }
        let clean_preferred = preferred_label
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s.len() <= 256);
        let mut cfg = self.proactive_config();
        if !enabled {
            cfg.enabled = false;
            if clean_preferred.is_some() {
                cfg.preferred_label = clean_preferred;
            }
            self.save_proactive_config(&cfg);
            self.proactive_disarmed_session.store(true, Ordering::Release);
            let should_stop = self
                .running
                .lock()
                .ok()
                .and_then(|rows| rows.get(&key(AudioInputKind::Microphone)).map(|r| r.choice.proactive))
                .unwrap_or(false);
            if should_stop {
                return self.stop(AudioInputKind::Microphone);
            }
            return self.status();
        }
        if !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(error(
                "memory_disabled",
                "需先开启本机工作记忆，才能启用主动感知收音。",
            ));
        }
        if !self.admission.capture_allowed() {
            return if self.admission.capture_paused() {
                Err(error(
                    "capture_paused",
                    "统一采集已暂停，请先核对并恢复采集。",
                ))
            } else {
                Err(error(
                    "global_work_stopped",
                    "新工作已暂停。请先核对停止状态并恢复工作。",
                ))
            };
        }
        cfg.enabled = true;
        if clean_preferred.is_some() {
            cfg.preferred_label = clean_preferred;
        }
        self.save_proactive_config(&cfg);
        self.proactive_disarmed_session.store(false, Ordering::Release);
        if let Ok(mut backoff) = self.proactive_backoff.lock() {
            backoff.reset();
        }
        let sched_allowed = self.schedule_allowed.load(Ordering::Acquire)
            && self.perception.get().is_none_or(|p| {
                crate::perception_policy::evaluate_schedule(
                    &p.policy(),
                    chrono::Local::now(),
                    crate::perception_policy::PerceptionChannel::Audio,
                )
                .active
            });
        if !sched_allowed {
            let _ = self.pause_proactive_for_policy();
            return self.status();
        }
        if self.speech.state()? != "ready" {
            return self.status();
        }
        // If microphone is currently running (manual, or different mic, or paused), handle cleanly.
        let need_restart = {
            let mut rows = self.running.lock().map_err(|_| failed())?;
            if let Some(r) = rows.get_mut(&key(AudioInputKind::Microphone)) {
                let obs = r.control.poll();
                let same_label = cfg
                    .preferred_label
                    .as_deref()
                    .is_none_or(|want| r.label == want || r.label.strip_prefix("麦克风 · ") == Some(want));
                if r.choice.proactive && r.desired == DesiredState::Active && !obs.input_stopped && same_label {
                    return {
                        drop(rows);
                        self.status()
                    };
                }
                !obs.input_stopped || r.sink.as_ref().is_some_and(|s| !s.is_finished()) || r.desired == DesiredState::Paused
            } else {
                false
            }
        };
        if need_restart {
            let _ = self.stop_internal(AudioInputKind::Microphone, false);
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                let done = self.running.lock().ok().is_none_or(|mut rows| {
                    rows.get_mut(&key(AudioInputKind::Microphone)).is_none_or(|r| {
                        let obs = r.control.poll();
                        if r.sink.as_ref().is_some_and(|s| s.is_finished())
                            && let Some(w) = r.sink.take()
                        {
                            let _ = w.join();
                        }
                        obs.input_stopped && r.sink.is_none()
                    })
                });
                if done {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let Some(choice) = self.resolve_proactive_choice(cfg.preferred_label.as_deref())? else {
            return self.status();
        };
        if cfg.preferred_label.is_none() {
            cfg.preferred_label = Some(choice.option.label.clone());
            self.save_proactive_config(&cfg);
        }
        let fresh_policy = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs
            .policy;
        match self.start_choice(choice, fresh_policy, None) {
            Ok(view) => Ok(view),
            Err(err) => {
                cfg.enabled = false;
                self.save_proactive_config(&cfg);
                Err(err)
            }
        }
    }
    /// 24x7 office resilience supervisor invoked on every `PerceptionWatcher` tick:
    /// 1. Detects Windows S3/S4 sleep/hibernate wake jumps (`>= 30s` wall vs monotonic drift),
    ///    flushing stale `PerceptionCoalescer` sessions, resetting reconnect backoff, trimming
    ///    idle SQLite resources, and recycling active proactive mic streams for a fresh `ClockAnchor`.
    /// 2. Recycles `CaptureHealth::Stalled` proactive mic streams (e.g. frozen USB/BT driver
    ///    after Modern Standby) and rotates 12h-old proactive streams during idle standby.
    /// 3. Runs non-blocking 5-minute periodic `Storage::trim_idle_resources()`.
    pub(crate) fn supervise_resilience(&self) {
        let wake_jump = self
            .wake_drift
            .lock()
            .ok()
            .is_some_and(|mut d| d.observe_now());
        if wake_jump {
            self.handle_wake_jump();
        }

        let session_ready = self
            .session
            .as_ref()
            .is_some_and(|s| s.signals.allowed());
        let should_recycle = self.running.lock().ok().is_some_and(|mut rows| {
            rows.get_mut(&key(AudioInputKind::Microphone)).is_some_and(|r| {
                if !r.choice.proactive || r.desired != DesiredState::Active {
                    return false;
                }
                let obs = r.control.poll();
                if obs.input_stopped {
                    return false;
                }
                let stalled = session_ready && obs.health == CaptureHealth::Stalled;
                let anchor_aged_idle = r.started_at.elapsed()
                    >= Duration::from_secs(MAX_CLOCK_ANCHOR_AGE_SECS)
                    && r.progress.proactive_phase.load(Ordering::Acquire)
                        == PROACTIVE_PHASE_STANDBY;
                wake_jump || stalled || anchor_aged_idle
            })
        });
        if should_recycle {
            let _ = self.stop_internal(AudioInputKind::Microphone, false);
        }

        let due_trim = self.last_idle_trim_at.lock().ok().is_some_and(|mut last| {
            if last.elapsed() >= IDLE_RESOURCE_TRIM_INTERVAL {
                *last = Instant::now();
                true
            } else {
                false
            }
        });
        if due_trim {
            let _ = self.profile.storage().trim_idle_resources();
        }
    }

    pub(crate) fn handle_wake_jump(&self) {
        if let Some(c) = self.coalescer.get() {
            c.flush_audio();
            c.flush_screen();
        }
        if let Ok(mut backoff) = self.proactive_backoff.lock() {
            backoff.reset();
        }
        if let Ok(mut last) = self.last_idle_trim_at.lock() {
            *last = Instant::now();
        }
        let _ = self.profile.storage().trim_idle_resources();
    }

    /// Automatically arms Proactive Audio Perception on cold start / readiness when enabled,
    /// using bounded exponential backoff (`2s -> 4s -> 8s -> 15s -> 30s`) on device/wake failures.
    pub fn try_auto_arm_proactive(&self) {
        if self.proactive_disarmed_session.load(Ordering::Acquire)
            || !self.schedule_allowed.load(Ordering::Acquire)
        {
            return;
        }
        let mut cfg = self.proactive_config();
        if !cfg.enabled {
            return;
        }
        if !self.admission.capture_allowed()
            || !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
            || self.speech.state().ok().as_deref() != Some("ready")
        {
            return;
        }
        let can_try = self
            .proactive_backoff
            .lock()
            .ok()
            .is_none_or(|b| b.can_attempt(Instant::now()));
        if !can_try {
            return;
        }
        let already_active_or_busy = self.running.lock().ok().is_some_and(|mut rows| {
            rows.get_mut(&key(AudioInputKind::Microphone)).is_some_and(|r| {
                let obs = r.control.poll();
                if r.sink.as_ref().is_some_and(|s| s.is_finished())
                    && let Some(w) = r.sink.take()
                {
                    let _ = w.join();
                }
                !obs.input_stopped
                    || r.desired == DesiredState::Paused
                    || r.sink.is_some()
                    || !r.capture_stop.load(Ordering::Acquire)
            })
        });
        if already_active_or_busy {
            return;
        }
        let choice = match self.resolve_proactive_choice(cfg.preferred_label.as_deref()) {
            Ok(Some(c)) => c,
            Ok(None) | Err(_) => {
                if let Ok(mut b) = self.proactive_backoff.lock() {
                    b.record_failure(Instant::now());
                }
                return;
            }
        };
        if cfg.preferred_label.is_none() {
            cfg.preferred_label = Some(choice.option.label.clone());
            self.save_proactive_config(&cfg);
        }
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return;
        };
        match self.start_choice(choice, stamp.epochs.policy, None) {
            Ok(_) => {
                if let Ok(mut b) = self.proactive_backoff.lock() {
                    b.record_success();
                }
            }
            Err(_) => {
                if let Ok(mut b) = self.proactive_backoff.lock() {
                    b.record_failure(Instant::now());
                }
            }
        }
    }
    pub fn set_speaker_voice(&self, service: Arc<crate::speaker_voice::SpeakerVoice>) -> Result<(), UiError> {
        self.speaker_voice.set(service).map_err(|_| failed())
    }
    pub(crate) fn set_perception(
        &self,
        perception: Arc<crate::perception_policy::PerceptionStore>,
        coalescer: Arc<crate::perception_coalescer::PerceptionCoalescer>,
    ) {
        let _ = self.perception.set(perception);
        let _ = self.coalescer.set(coalescer);
    }
    pub(crate) fn set_level_callback(
        &self,
        callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>,
    ) {
        if let Ok(mut slot) = self.level_callback.lock() {
            *slot = Some(callback);
        }
    }
    pub(super) fn current_sensitivity(&self) -> String {
        self.perception
            .get()
            .map(|p| p.policy().audio_sensitivity)
            .unwrap_or_else(default_audio_sensitivity)
    }
    pub(super) fn emit_idle_level_if_inactive(&self) {
        if self.is_any_active() {
            return;
        }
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
        if let Ok(mut slot) = self.live_level.lock() {
            *slot = snapshot.clone();
        }
        if let Ok(guard) = self.level_callback.lock()
            && let Some(cb) = guard.as_ref()
            && let Ok(val) = serde_json::to_value(&snapshot)
        {
            cb(val);
        }
    }
    pub(crate) fn get_audio_live_level(&self) -> AudioLiveLevel {
        let active_now = self.is_any_active();
        let sensitivity = self.current_sensitivity();
        let noise_floor_db = f32::from_bits(self.live_noise_floor_db.load(Ordering::Acquire));
        let mut level = self
            .live_level
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        level.sensitivity = sensitivity;
        level.noise_floor_db = noise_floor_db;
        if !active_now {
            level.active = false;
            level.rms = 0.0;
            level.db_fs = -96.0;
            level.vad_active = false;
            level.clipping = false;
        }
        level
    }
    pub(crate) fn active_capture_bookmark_context(&self) -> Option<(String, u64)> {
        let mut rows = self.running.lock().ok()?;
        let resolve_offset = |r: &Running| -> u64 {
            let stream_elapsed = r.started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
            if !r.choice.proactive {
                return stream_elapsed;
            }
            let origin = r.speech_episode_origin_ms.load(Ordering::Acquire);
            let last_speech = r.last_speech_offset_ms.load(Ordering::Acquire);
            let max_stale = (crate::perception_coalescer::AUDIO_COALESCE_GAP_MS * 4) as u64;
            if origin != EPISODE_ORIGIN_UNSET
                && last_speech != EPISODE_ORIGIN_UNSET
                && stream_elapsed.saturating_sub(last_speech) <= max_stale
            {
                stream_elapsed.saturating_sub(origin)
            } else {
                0
            }
        };
        if let Some(r) = rows.get_mut(&key(AudioInputKind::Microphone))
            && r.desired == DesiredState::Active
            && !r.control.poll().input_stopped
        {
            return Some((r.resource.id.clone(), resolve_offset(r)));
        }
        for r in rows.values_mut() {
            if r.desired == DesiredState::Active && !r.control.poll().input_stopped {
                return Some((r.resource.id.clone(), resolve_offset(r)));
            }
        }
        None
    }
    /// Non-destructive 0.5–5s microphone self-check: samples real Windows input device
    /// in shared mode WITHOUT writing any audio or record to DB or disk.
    pub(crate) fn run_mic_self_check(&self, duration_ms: Option<u64>) -> MicSelfCheckResult {
        let dur_ms = duration_ms.unwrap_or(2_000).clamp(500, 5_000);
        let preferred = self.proactive_config().preferred_label;
        let Ok(all_endpoints) = endpoints() else {
            return MicSelfCheckResult {
                device_name: None,
                sample_rate: 0,
                peak_db: -96.0,
                avg_rms: 0.0,
                noise_floor_db: -96.0,
                signal_detected: false,
                clipping: false,
                verdict: "no_device".into(),
                guidance: "无法枚举系统音频设备，请检查 Windows 音频服务与麦克风隐私权限。".into(),
            };
        };
        let mics: Vec<_> = all_endpoints.into_iter().filter(|e| e.capture).collect();
        let chosen = preferred
            .as_deref()
            .and_then(|want| {
                let wt = want.trim();
                let stripped = wt.strip_prefix("麦克风 · ").unwrap_or(wt);
                mics.iter().find(|e| {
                    let full = format!("麦克风 · {}", e.name);
                    full == wt || e.name == stripped
                })
            })
            .or_else(|| mics.iter().find(|e| e.default))
            .or_else(|| mics.first());
        let Some(mic) = chosen else {
            return MicSelfCheckResult {
                device_name: None,
                sample_rate: 0,
                peak_db: -96.0,
                avg_rms: 0.0,
                noise_floor_db: -96.0,
                signal_detected: false,
                clipping: false,
                verdict: "no_device".into(),
                guidance: "未检测到可用的麦克风设备，请确认麦克风已连接并在系统中启用。".into(),
            };
        };
        let dev_name = mic.name.clone();
        let route = AudioRoute::Microphone {
            endpoint_id: mic.id.clone(),
        };
        let gate: CaptureGate = Arc::new(|_| true);
        let stream = match NativeAudioStream::open(route, gate) {
            Ok(s) => s,
            Err(AudioError::PermissionDenied) => {
                return MicSelfCheckResult {
                    device_name: Some(dev_name),
                    sample_rate: 0,
                    peak_db: -96.0,
                    avg_rms: 0.0,
                    noise_floor_db: -96.0,
                    signal_detected: false,
                    clipping: false,
                    verdict: "no_device".into(),
                    guidance: "系统拒绝访问麦克风，请在 Windows「设置 → 隐私和安全性 → 麦克风」允许桌面应用访问。".into(),
                };
            }
            Err(_) => {
                return MicSelfCheckResult {
                    device_name: Some(dev_name),
                    sample_rate: 0,
                    peak_db: -96.0,
                    avg_rms: 0.0,
                    noise_floor_db: -96.0,
                    signal_detected: false,
                    clipping: false,
                    verdict: "no_device".into(),
                    guidance: "无法打开麦克风设备（可能被其他程序独占或已断开），请检查设备后重试。".into(),
                };
            }
        };
        let sample_rate = stream.format().sample_rate;
        let started = Instant::now();
        let budget = Duration::from_millis(dur_ms);
        let mut sum_sq = 0.0f64;
        let mut total_samples = 0usize;
        let mut peak_abs = 0.0f32;
        let mut clipped_samples = 0u64;
        let mut floor = crate::perception_coalescer::AdaptiveNoiseFloor::default();
        while started.elapsed() < budget {
            match stream.read_packet() {
                Ok(Some(packet)) => {
                    clipped_samples = clipped_samples.saturating_add(packet.clipped_samples);
                    if packet.silent || packet.samples.is_empty() {
                        floor.push_background_rms(0.0);
                        total_samples = total_samples.saturating_add(packet.samples.len());
                    } else {
                        let mut pkt_sq = 0.0f64;
                        for &s in packet.samples.iter() {
                            let a = s.abs();
                            if a > peak_abs {
                                peak_abs = a;
                            }
                            pkt_sq += f64::from(s) * f64::from(s);
                        }
                        let pkt_rms = (pkt_sq / packet.samples.len() as f64).sqrt() as f32;
                        floor.push_background_rms(pkt_rms);
                        sum_sq += pkt_sq;
                        total_samples = total_samples.saturating_add(packet.samples.len());
                    }
                }
                Ok(None) => stream.wait(20),
                Err(_) => break,
            }
        }
        drop(stream);
        let avg_rms = if total_samples > 0 {
            (sum_sq / total_samples as f64).sqrt() as f32
        } else {
            0.0
        };
        classify_mic_self_check(
            Some(dev_name),
            sample_rate,
            peak_abs,
            avg_rms,
            floor.floor_rms(),
            clipped_samples,
            total_samples,
        )
    }
    pub(crate) fn set_schedule_allowed(&self, allowed: bool) {
        self.schedule_allowed.store(allowed, Ordering::Release);
    }
    pub(crate) fn is_proactive_enabled(&self) -> bool {
        self.proactive_config().enabled
    }
    pub(crate) fn is_proactive_disarmed(&self) -> bool {
        self.proactive_disarmed_session.load(Ordering::Acquire)
    }
    pub(crate) fn is_proactive_active(&self) -> bool {
        self.running.lock().ok().is_some_and(|mut rows| {
            rows.get_mut(&key(AudioInputKind::Microphone)).is_some_and(|r| {
                r.choice.proactive
                    && r.desired == DesiredState::Active
                    && !r.control.poll().input_stopped
            })
        })
    }
    pub(crate) fn is_any_active(&self) -> bool {
        self.running.lock().ok().is_some_and(|mut rows| {
            rows.values_mut()
                .any(|r| r.desired == DesiredState::Active && !r.control.poll().input_stopped)
        })
    }
    pub(crate) fn is_manually_paused(&self) -> bool {
        self.running.lock().ok().is_some_and(|rows| {
            rows.get(&key(AudioInputKind::Microphone))
                .is_some_and(|r| r.choice.proactive && r.desired == DesiredState::Paused)
        })
    }
    pub(crate) fn pause_proactive_for_policy(&self) -> bool {
        let is_active = self.is_proactive_active();
        if is_active {
            let _ = self.pause(AudioInputKind::Microphone);
            if let Some(c) = self.coalescer.get() {
                c.flush_audio();
            }
        }
        is_active
    }
    pub(crate) fn resume_proactive_for_policy(&self) {
        if !self.schedule_allowed.load(Ordering::Acquire) {
            return;
        }
        let is_paused_proactive = self.is_manually_paused();
        if is_paused_proactive {
            if let Ok(stamp) = self.profile.policy().cache_stamp() {
                let _ = self.resume(AudioInputKind::Microphone, stamp.epochs.policy);
            }
        } else {
            self.try_auto_arm_proactive();
        }
    }
    pub(super) fn option(
        &self,
        route: AudioRoute,
        label: String,
        default: bool,
    ) -> Result<AudioInputOption, UiError> {
        route.validate().map_err(|_| failed())?;
        let input = if matches!(route, AudioRoute::Microphone { .. }) {
            AudioInputKind::Microphone
        } else {
            AudioInputKind::Computer
        };
        let option = AudioInputOption {
            id: RunId::new(),
            label,
            input,
            default,
            isolated_voice_available: matches!(route, AudioRoute::ProcessTree { .. }),
        };
        let mut choices = self.choices.lock().map_err(|_| failed())?;
        choices.retain(|_, c| c.until > Instant::now());
        if choices.len() >= 256 {
            choices.clear();
        }
        choices.insert(
            option.id,
            Choice {
                option: option.clone(),
                route,
                match_voice: false,
                proactive: false,
                until: Instant::now() + Duration::from_secs(600),
            },
        );
        Ok(option)
    }
    pub fn list(&self) -> Result<DesktopView, UiError> {
        if self.session.is_none() {
            return Err(failed());
        }
        let mut options = vec![];
        for endpoint in endpoints().map_err(|_| failed())? {
            let label = if endpoint.capture {
                format!("麦克风 · {}", endpoint.name)
            } else {
                format!("全部电脑声音 · {}", endpoint.name)
            };
            let route = if endpoint.capture {
                AudioRoute::Microphone {
                    endpoint_id: endpoint.id,
                }
            } else {
                AudioRoute::SystemMix {
                    endpoint_id: endpoint.id,
                }
            };
            options.push(self.option(route, label, endpoint.default)?);
        }
        for process in audio_processes().map_err(|_| failed())? {
            let pid = match &process.route {
                AudioRoute::ProcessTree { process_id, .. } => *process_id,
                _ => continue,
            };
            options.push(self.option(
                process.route,
                format!("应用及子进程 · {}（{pid}）", process.label),
                false,
            )?);
        }
        Ok(DesktopView::AudioInputs {
            options,
            policy_revision: self
                .profile
                .policy()
                .cache_stamp()
                .map_err(|_| failed())?
                .epochs
                .policy,
        })
    }
    pub fn select_process(&self, pid: u32) -> Result<AudioInputOption, UiError> {
        self.option(
            select_process(pid).map_err(|_| failed())?,
            format!("明确选择的应用音频 · {pid}"),
            false,
        )
    }
}

pub(crate) fn classify_mic_self_check(
    device_name: Option<String>,
    sample_rate: u32,
    peak_abs: f32,
    avg_rms: f32,
    floor_rms: f32,
    clipped_samples: u64,
    total_samples: usize,
) -> MicSelfCheckResult {
    let peak_db = crate::perception_coalescer::rms_to_dbfs(peak_abs);
    let noise_floor_db = crate::perception_coalescer::rms_to_dbfs(floor_rms);
    let clipping = peak_abs >= 0.98 || (total_samples > 0 && clipped_samples >= 16);
    let signal_detected = total_samples > 0 && (peak_abs >= 0.004 || avg_rms >= 0.002);

    let (verdict, guidance) = if clipping {
        (
            "clipping",
            "输入音量过大已出现削波失真，建议调低系统麦克风增益或稍微远离麦克风。",
        )
    } else if !signal_detected || peak_db <= -60.0 {
        (
            "muted_or_silent",
            "未检测到有效声音输入，请检查麦克风是否静音、选错输入设备或未授予系统权限。",
        )
    } else if peak_db < -34.0 && avg_rms < 0.008 {
        (
            "too_quiet",
            "麦克风信号偏轻，建议提高系统输入音量或在设置中切换为「安静书房」灵敏度。",
        )
    } else {
        (
            "healthy",
            "麦克风信号清晰正常，可直接开启主动感知或会议录音。",
        )
    };

    MicSelfCheckResult {
        device_name,
        sample_rate,
        peak_db,
        avg_rms,
        noise_floor_db,
        signal_detected,
        clipping,
        verdict: verdict.into(),
        guidance: guidance.into(),
    }
}
