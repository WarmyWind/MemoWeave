//! WASAPI capture start, proactive Silero VAD framing, quiet-trough splitting, and graceful tail flush.
use super::*;

impl DesktopAudio {
    pub fn start(&self, id: RunId, expected_policy: u64, match_voice: bool) -> Result<DesktopView, UiError> {
        let mut choice = self
            .choices
            .lock()
            .map_err(|_| failed())?
            .get(&id)
            .filter(|c| c.until > Instant::now())
            .cloned()
            .ok_or_else(failed)?;
        if match_voice && !choice.option.isolated_voice_available {
            return Err(error("voice_capture_requires_application", "请选择一个只播放单人发言的应用音源。"));
        }
        if match_voice {
            self.speaker_voice.get().ok_or_else(failed)?.verify_capture_models()?;
        }
        choice.match_voice = match_voice;
        self.start_choice(choice, expected_policy, None)
    }
    pub(super) fn start_choice(
        &self,
        choice: Choice,
        expected_policy: u64,
        retained: Option<RetainedAudio>,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.serial.try_lock().map_err(|_| failed())?;
        if !self.admission.capture_allowed() {
            return Err(failed());
        }
        if self.speech.state()? != "ready"
            || !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(failed());
        }
        let session = self.session.as_ref().ok_or_else(failed)?;
        if !session.signals.allowed() {
            return Err(failed());
        }
        let mut running = self.running.lock().map_err(|_| failed())?;
        if let Some(old) = running.get_mut(&key(choice.option.input)) {
            let observation = old.control.poll();
            if !observation.input_stopped
                || !old.capture_stop.load(Ordering::Acquire)
                || old.sink.as_ref().is_some_and(|s| !s.is_finished())
            {
                return Err(error(
                    "audio_input_busy",
                    "请先停止当前这一路音频，并等待处理退出。",
                ));
            }
            if retained.is_some() && observation.health != CaptureHealth::NativeOff {
                return Err(failed());
            }
            if let Some(worker) = old.sink.take() {
                let _ = worker.join();
            }
        }
        drop(self.profile.reserve_capture_storage(0)?);
        let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
        if snapshot.epochs.policy != expected_policy {
            return Err(failed());
        }
        let (resource, perception, epochs, native_version, retained_progress) = if let Some(kept) = retained {
            if !snapshot.grants.iter().any(|g| {
                g.id == kept.perception
                    && !g.revoked
                    && g.permission == Permission::Perception
                    && g.use_scope == UseScope::LongTerm
                    && g.resources.contains(&kept.resource)
            }) {
                return Err(failed());
            }
            let old = running.get(&key(choice.option.input)).ok_or_else(failed)?;
            if old.desired != DesiredState::Paused
                || old.resource != kept.resource
                || old.version != kept.version
            {
                return Err(failed());
            }
            kept.progress.busy.store(false, Ordering::Release);
            kept.progress.storage_blocked.store(false, Ordering::Release);
            (
                kept.resource,
                kept.perception,
                snapshot.epochs,
                kept.version
                    .checked_add(1)
                    .filter(|v| *v <= MAX_WIRE_INTEGER)
                    .ok_or_else(failed)?,
                Some(kept.progress),
            )
        } else {
            let resource = Resource {
                channel: if choice.option.input == AudioInputKind::Microphone {
                    Channel::Microphone
                } else {
                    Channel::SystemAudio
                },
                id: format!("root-audio:{}", RunId::new()),
            };
            let perception = GrantId::new();
            let now = chrono::Utc::now();
            let mut grants = snapshot.grants;
            if let Some(old) = running.get(&key(choice.option.input)) {
                memoweave_policy::revoke_grant(&mut grants, old.perception, now);
            }
            memoweave_policy::compact_grants(&mut grants, now);
            for (permission, id) in [
                (Permission::Perception, perception),
                (Permission::Memory, GrantId::new()),
            ] {
                grants.push(Grant {
                    id,
                    permission,
                    resources: BTreeSet::from([resource.clone()]),
                    purposes: BTreeSet::from(["work_memory".into()]),
                    use_scope: UseScope::LongTerm,
                    external_providers: BTreeSet::new(),
                    expires_at: if permission == Permission::Memory {
                        None
                    } else {
                        Some(now + chrono::Duration::days(180))
                    },
                    revoked: false,
                });
            }
            crate::agent_background::extend(&mut grants, &resource);
            let epochs = self
                .profile
                .policy()
                .replace_grants(expected_policy, grants, "explicit-native-audio-start")
                .map_err(|_| failed())?;
            (resource, perception, epochs, 1, None)
        };
        let capture_stop = Arc::new(AtomicBool::new(false));
        let cancel_processing = Arc::new(AtomicBool::new(false));
        let denied = capture_stop.clone();
        let profile = self.profile.clone();
        let exact = choice.route.clone();
        let signals = session.signals.clone();
        let generation = signals.generation();
        let owned_generation = self.generation.clone();
        let root_generation = owned_generation.load(Ordering::Acquire);
        let permitted = resource.clone();
        let global_admission = self.admission.clone();
        let sched_gate = self.schedule_allowed.clone();
        let is_proactive_gate = choice.proactive;
        let gate: CaptureGate = Arc::new(move |route| {
            let controls = || {
                global_admission.capture_allowed()
                    && (!is_proactive_gate || sched_gate.load(Ordering::Acquire))
                    && !denied.load(Ordering::Acquire)
                    && owned_generation.load(Ordering::Acquire) == root_generation
                    && *route == exact
                    && signals.allowed()
                    && signals.generation() == generation
            };
            if !controls() {
                return false;
            }
            let queries = [
                (Stage::Persist, crate::profile::memory_resource()),
                (Stage::QueryDisplay, crate::profile::memory_resource()),
                (Stage::Capture, permitted.clone()),
                (Stage::Persist, permitted.clone()),
            ]
            .into_iter()
            .map(|(stage, resource)| ScopeQuery {
                stage,
                resource,
                purpose: "work_memory".into(),
                use_scope: UseScope::LongTerm,
                route: DataRoute::LocalProcess,
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            })
            .collect::<Vec<_>>();
            // A short inconsistent publication may be retried before copying
            // any packet. A stable denial or real control restriction stops.
            let until = Instant::now() + Duration::from_millis(5);
            loop {
                if !controls() {
                    return false;
                }
                match profile
                    .policy()
                    .revalidate_all(&queries, chrono::Utc::now())
                {
                    Ok(results) => return results.iter().all(|d| d.allowed) && controls(),
                    Err(_) => {
                        if Instant::now() >= until {
                            return false;
                        }
                        std::thread::yield_now();
                    }
                }
            }
        });
        let clock = clock_anchor(
            self.profile.identity().device,
            self.boot,
            "Asia/Shanghai".into(),
        )
        .map_err(|_| failed())?;
        // A graceful user stop/pause ends capture while already-captured and flushed tail
        // blocks finish persisting & transcribing under memory permission. Emergency stop
        // or policy revocation immediately cancels processing via `cancel_processing`,
        // root generation bump, and `processing_admission`.
        let processing_profile = self.profile.clone();
        let processing_admission = self.admission.clone();
        let processing_cancel = cancel_processing.clone();
        let processing_generation = self.generation.clone();
        let processing_resource = resource.clone();
        let live: WorkGate = Arc::new(move || {
            let current = || {
                processing_admission.processing_allowed()
                    && !processing_cancel.load(Ordering::Acquire)
                    && processing_generation.load(Ordering::Acquire) == root_generation
            };
            if !current() {
                return false;
            }
            let queries = [
                (Stage::Persist, crate::profile::memory_resource()),
                (Stage::QueryDisplay, crate::profile::memory_resource()),
                (Stage::Persist, processing_resource.clone()),
            ]
            .into_iter()
            .map(|(stage, resource)| ScopeQuery {
                stage,
                resource,
                purpose: "work_memory".into(),
                use_scope: UseScope::LongTerm,
                route: DataRoute::LocalProcess,
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            })
            .collect::<Vec<_>>();
            let until = Instant::now() + Duration::from_millis(5);
            loop {
                if !current() {
                    return false;
                }
                match processing_profile
                    .policy()
                    .revalidate_all(&queries, chrono::Utc::now())
                {
                    Ok(decisions) => return decisions.iter().all(|d| d.allowed) && current(),
                    Err(_) if Instant::now() < until => std::thread::yield_now(),
                    Err(_) => return false,
                }
            }
        });
        let proactive_mode = choice.proactive;
        let progress = retained_progress.unwrap_or_else(|| Arc::new(AudioProgress::default()));
        self.register_stop_signal(&capture_stop, &cancel_processing, Some(&progress));
        progress.proactive_phase.store(
            if proactive_mode {
                PROACTIVE_PHASE_STANDBY
            } else {
                PROACTIVE_PHASE_OFF
            },
            Ordering::Release,
        );
        let level_cb: memoweave_capture_audio_windows::pump::LevelCallback = {
            let live_slot = self.live_level.clone();
            let floor_slot = self.live_noise_floor_db.clone();
            let emit_slot = self.level_callback.clone();
            let dev_label = choice.option.label.clone();
            let prog = progress.clone();
            let perc = self.perception.get().cloned();
            let is_proactive_stream = proactive_mode;
            Arc::new(move |rms: f32, clipping: bool| {
                let db_fs = crate::perception_coalescer::rms_to_dbfs(rms);
                let noise_floor_db = f32::from_bits(floor_slot.load(Ordering::Acquire));
                let sensitivity = perc
                    .as_ref()
                    .map(|p| p.policy().audio_sensitivity)
                    .unwrap_or_else(default_audio_sensitivity);
                let vad_active = if is_proactive_stream {
                    prog.proactive_phase.load(Ordering::Acquire) == PROACTIVE_PHASE_RECORDING
                } else {
                    rms >= crate::perception_coalescer::SensitivityThresholds::for_preset(
                        &sensitivity,
                    )
                    .abs_min_rms
                };
                let snapshot = AudioLiveLevel {
                    active: true,
                    device_name: Some(dev_label.clone()),
                    rms,
                    db_fs,
                    noise_floor_db,
                    vad_active,
                    clipping,
                    sensitivity,
                    updated_ms: chrono::Utc::now().timestamp_millis(),
                };
                if let Ok(mut slot) = live_slot.lock() {
                    *slot = snapshot.clone();
                }
                if let Ok(guard) = emit_slot.lock()
                    && let Some(cb) = guard.as_ref()
                    && let Ok(val) = serde_json::to_value(&snapshot)
                {
                    cb(val);
                }
            })
        };
        let mut control =
            CaptureLifecycle::new(resource.id.clone(), self.boot).map_err(|_| failed())?;
        let (tx, rx) = sync_channel(if proactive_mode { 8 } else { 4 });
        let intent = intent(
            self.boot,
            resource.id.clone(),
            native_version,
            DesiredState::Active,
        );
        let stream = control
            .start_with_mode_and_level(
                &intent,
                choice.route.clone(),
                gate.clone(),
                tx,
                proactive_mode,
                Some(level_cb),
            )
            .map_err(|_| failed())?;
        let identity = CaptureIdentity {
            stream_id: stream,
            route: choice.route.clone(),
            resource_id: resource.id.clone(),
            scope: UseScope::LongTerm,
            epochs,
            clock,
        };
        let sink = self.capture_sink(
            choice.match_voice || choice.option.input == AudioInputKind::Microphone,
            progress.clone(),
        );
        let label = choice.option.label.clone();
        let worker_capture_stop = capture_stop.clone();
        let worker_cancel = cancel_processing.clone();
        let worker_sched = self.schedule_allowed.clone();
        let worker_floor_db = self.live_noise_floor_db.clone();
        let stream_started_at = Instant::now();
        let speech_episode_origin_ms = Arc::new(AtomicU64::new(EPISODE_ORIGIN_UNSET));
        let last_speech_offset_ms = Arc::new(AtomicU64::new(EPISODE_ORIGIN_UNSET));
        let worker_ep_origin = speech_episode_origin_ms.clone();
        let worker_last_speech = last_speech_offset_ms.clone();
        let worker = std::thread::Builder::new()
            .name(if proactive_mode {
                "audio-proactive-vad-sink".into()
            } else {
                "audio-storage-model-sink".into()
            })
            .spawn(move || {
                if proactive_mode {
                    use crate::perception_coalescer::{
                        AUDIO_COALESCE_GAP_MS, AdaptiveNoiseFloor, DEFAULT_HANGOVER_MS,
                        DEFAULT_MAX_UTTERANCE_MS, DEFAULT_PRE_ROLL_MS, ProactiveVadFramer,
                        SensitivityThresholds, VadEvent,
                    };
                    let init_preset = sink
                        .perception
                        .as_ref()
                        .map(|p| p.policy().audio_sensitivity)
                        .unwrap_or_else(default_audio_sensitivity);
                    let init_thresh = SensitivityThresholds::for_preset(&init_preset);
                    let mut framer: ProactiveVadFramer<RawAudioBlock> = ProactiveVadFramer::new(
                        DEFAULT_PRE_ROLL_MS,
                        init_thresh.min_voiced_ms,
                        DEFAULT_HANGOVER_MS,
                        DEFAULT_MAX_UTTERANCE_MS,
                    );
                    let mut noise_floor = AdaptiveNoiseFloor::default();
                    let mut overlap_tail: Vec<f32> = Vec::new();
                    let mut carryover_tail: Option<RawAudioBlock> = None;
                    let mut utterance_seq: u64 = 0;
                    let mut probe_seq: u64 = 0;
                    let mut resampler: Option<(u32, BlockResampler)> = None;
                    let mut last_active_preset = init_preset;
                    loop {
                        if worker_cancel.load(Ordering::Acquire) {
                            break;
                        }
                        let poll_wait = if worker_capture_stop.load(Ordering::Acquire) {
                            Duration::from_millis(20)
                        } else {
                            Duration::from_millis(100)
                        };
                        match rx.recv_timeout(poll_wait) {
                            Ok(block) => {
                                if !live() {
                                    break;
                                }
                                if !worker_sched.load(Ordering::Acquire) {
                                    overlap_tail.clear();
                                    carryover_tail = None;
                                    let _ = framer.flush_if_voiced();
                                    sink.progress
                                        .proactive_phase
                                        .store(PROACTIVE_PHASE_PAUSED, Ordering::Release);
                                    continue;
                                }
                                let active_preset = sink
                                    .perception
                                    .as_ref()
                                    .map(|p| p.policy().audio_sensitivity)
                                    .unwrap_or_else(default_audio_sensitivity);
                                last_active_preset = active_preset.clone();
                                let preset_thresh =
                                    SensitivityThresholds::for_preset(&active_preset);
                                framer.set_min_speech_ms(preset_thresh.min_voiced_ms);
                                probe_seq += 1;
                                let rate = block.format.sample_rate;
                                let block_ms = ((block.frames() * 1000) / u64::from(rate.max(1)))
                                    .clamp(1, u64::from(u32::MAX)) as u32;
                                let block_rms =
                                    crate::meeting_echo_suppress::pcm_rms(&block.samples);
                                let resampler_ref = match resampler.as_mut() {
                                    Some((r, engine)) if *r == rate => Some(engine),
                                    _ => {
                                        resampler = BlockResampler::new(rate).ok().map(|e| (rate, e));
                                        resampler.as_mut().map(|(_, e)| e)
                                    }
                                };
                                let voiced_ms = resampler_ref
                                    .and_then(|engine| engine.process(&block).ok())
                                    .map_or(0, |model| {
                                        let mut probe_pcm = Vec::with_capacity(
                                            overlap_tail.len() + model.mono.len(),
                                        );
                                        probe_pcm.extend_from_slice(&overlap_tail);
                                        probe_pcm.extend_from_slice(&model.mono);
                                        let tail_keep = model.mono.len().min(4000);
                                        overlap_tail.clear();
                                        overlap_tail.extend_from_slice(
                                            &model.mono[model.mono.len() - tail_keep..],
                                        );
                                        let epochs = sink
                                            .profile
                                            .policy()
                                            .cache_stamp()
                                            .map(|s| s.epochs)
                                            .unwrap_or_else(|_| identity.epochs.clone());
                                        sink.speech
                                            .probe_speech_vad_ms(
                                                &probe_pcm,
                                                identity.clock.device_id,
                                                identity.stream_id,
                                                probe_seq,
                                                &epochs,
                                                &worker_cancel,
                                                &|| live(),
                                            )
                                            .min(block_ms)
                                    });
                                if voiced_ms == 0 {
                                    noise_floor.push_background_rms(block_rms);
                                    worker_floor_db.store(
                                        noise_floor.noise_floor_db().to_bits(),
                                        Ordering::Release,
                                    );
                                } else {
                                    let elapsed_now = stream_started_at
                                        .elapsed()
                                        .as_millis()
                                        .min(u64::MAX as u128) as u64;
                                    let prev_speech =
                                        worker_last_speech.swap(elapsed_now, Ordering::AcqRel);
                                    let gap_exceeded = prev_speech == EPISODE_ORIGIN_UNSET
                                        || elapsed_now.saturating_sub(prev_speech)
                                            > AUDIO_COALESCE_GAP_MS as u64;
                                    if gap_exceeded
                                        || worker_ep_origin.load(Ordering::Acquire)
                                            == EPISODE_ORIGIN_UNSET
                                    {
                                        worker_ep_origin.store(
                                            elapsed_now.saturating_sub(u64::from(DEFAULT_PRE_ROLL_MS)),
                                            Ordering::Release,
                                        );
                                    }
                                }
                                match framer.push(block, block_ms, voiced_ms) {
                                    VadEvent::Idle => {
                                        sink.progress
                                            .proactive_phase
                                            .store(PROACTIVE_PHASE_STANDBY, Ordering::Release);
                                    }
                                    VadEvent::Recording => {
                                        sink.progress
                                            .proactive_phase
                                            .store(PROACTIVE_PHASE_RECORDING, Ordering::Release);
                                    }
                                    VadEvent::Flush { mut blocks, ended } => {
                                        if ended {
                                            sink.progress
                                                .proactive_phase
                                                .store(PROACTIVE_PHASE_STANDBY, Ordering::Release);
                                        }
                                        if let Some(prev_tail) = carryover_tail.take() {
                                            blocks.insert(0, prev_tail);
                                        }
                                        utterance_seq += 1;
                                        if let Some(merged) =
                                            RawAudioBlock::merge_detached(blocks, utterance_seq)
                                        {
                                            // On continuous monologue hitting max utterance length,
                                            // split at the quietest acoustic trough in the final 1s
                                            // and carry the remainder seamlessly into the next segment.
                                            let emit_block = if !ended {
                                                let (head, next_tail) =
                                                    merged.split_at_quiet_trough(1_000, 40);
                                                carryover_tail = next_tail;
                                                head
                                            } else {
                                                merged
                                            };
                                            let merged_ms = (emit_block.frames() * 1000)
                                                / u64::from(emit_block.format.sample_rate.max(1));
                                            let merged_rms = crate::meeting_echo_suppress::pcm_rms(
                                                &emit_block.samples,
                                            );
                                            if noise_floor.should_reject_clip(
                                                &active_preset,
                                                merged_ms,
                                                merged_rms,
                                            ) {
                                                continue;
                                            }
                                            sink.progress.busy.store(true, Ordering::Release);
                                            let result = sink.process(
                                                &identity,
                                                &emit_block,
                                                &label,
                                                live.clone(),
                                            );
                                            sink.progress.busy.store(false, Ordering::Release);
                                            if let Err(error) = result {
                                                if CapacityError::blocked_capture(&error) {
                                                    sink.progress
                                                        .storage_blocked
                                                        .store(true, Ordering::Release);
                                                    sink.progress
                                                        .failures
                                                        .fetch_add(1, Ordering::Relaxed);
                                                    break;
                                                }
                                                if live() {
                                                    sink.progress
                                                        .failures
                                                        .fetch_add(1, Ordering::Relaxed);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => {
                                // Flush any in-progress voiced utterance (and any carried-over
                                // trough tail) on graceful stop/pause, lowering the voiced floor
                                // slightly so brief intentional stop-ended memos are not dropped.
                                if !worker_cancel.load(Ordering::Acquire) && live() {
                                    framer.set_min_speech_ms(350);
                                    let mut final_blocks = Vec::new();
                                    if let Some(prev_tail) = carryover_tail.take() {
                                        final_blocks.push(prev_tail);
                                    }
                                    if let Some(flush) = framer.flush_if_voiced() {
                                        final_blocks.extend(flush);
                                    }
                                    if !final_blocks.is_empty() {
                                        utterance_seq += 1;
                                        if let Some(merged) = RawAudioBlock::merge_detached(
                                            final_blocks,
                                            utterance_seq,
                                        ) {
                                            let merged_ms = (merged.frames() * 1000)
                                                / u64::from(merged.format.sample_rate.max(1));
                                            let merged_rms = crate::meeting_echo_suppress::pcm_rms(
                                                &merged.samples,
                                            );
                                            let threshold_rms = noise_floor
                                                .effective_rms_threshold(&last_active_preset);
                                            let accept_graceful_tail = merged_ms >= 450
                                                && merged_rms.is_finite()
                                                && merged_rms >= threshold_rms;
                                            if accept_graceful_tail {
                                                sink.progress.busy.store(true, Ordering::Release);
                                                let result = sink.process(
                                                    &identity,
                                                    &merged,
                                                    &label,
                                                    live.clone(),
                                                );
                                                sink.progress.busy.store(false, Ordering::Release);
                                                if let Err(error) = result {
                                                    if CapacityError::blocked_capture(&error) {
                                                        sink.progress
                                                            .storage_blocked
                                                            .store(true, Ordering::Release);
                                                        sink.progress
                                                            .failures
                                                            .fetch_add(1, Ordering::Relaxed);
                                                    } else if live() {
                                                        sink.progress
                                                            .failures
                                                            .fetch_add(1, Ordering::Relaxed);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                break;
                            }
                        }
                    }
                    drop(framer);
                    drop(overlap_tail);
                    drop(carryover_tail);
                    worker_capture_stop.store(true, Ordering::Release);
                    worker_cancel.store(true, Ordering::Release);
                    return;
                }
                loop {
                    if worker_cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let poll_wait = if worker_capture_stop.load(Ordering::Acquire) {
                        Duration::from_millis(20)
                    } else {
                        Duration::from_millis(100)
                    };
                    match rx.recv_timeout(poll_wait) {
                        Ok(block) => {
                            if !live() {
                                break;
                            }
                            sink.progress.busy.store(true, Ordering::Release);
                            let result = sink.process(&identity, &block, &label, live.clone());
                            sink.progress.busy.store(false, Ordering::Release);
                            if let Err(error) = result {
                                if CapacityError::blocked_capture(&error) {
                                    sink.progress.storage_blocked.store(true, Ordering::Release);
                                    sink.progress.failures.fetch_add(1, Ordering::Relaxed);
                                    break;
                                }
                                if live() {
                                    sink.progress.failures.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                worker_capture_stop.store(true, Ordering::Release);
                worker_cancel.store(true, Ordering::Release);
            })
            .map_err(|_| failed())?;
        running.insert(
            key(choice.option.input),
            Running {
                kind: choice.option.input,
                label: choice.option.label.clone(),
                resource,
                perception,
                version: native_version,
                choice: choice.clone(),
                desired: DesiredState::Active,
                user_or_policy_stopped: false,
                control,
                capture_stop,
                cancel_processing,
                sink: Some(worker),
                progress,
                started_at: stream_started_at,
                speech_episode_origin_ms,
                last_speech_offset_ms,
            },
        );
        drop(running);
        self.status()
    }

    pub(crate) fn capture_sink(&self, match_voice: bool, progress: Arc<AudioProgress>) -> AudioSink {
        AudioSink {
            profile: self.profile.clone(),
            sources: self.sources.clone(),
            speech: self.speech.clone(),
            index: self.index.clone(),
            works: self.works.clone(),
            admission: self.admission.clone(),
            observations: self.observations.clone(),
            speaker_voice: self.speaker_voice.get().cloned(),
            match_enrolled_voice: match_voice,
            track_override: None,
            meeting_status: Some(self.dual_track_status.clone()),
            echo_suppressor: Some(self.echo_suppressor.clone()),
            meeting_recorder: Some(self.meeting_recorder.clone()),
            perception: self.perception.get().cloned(),
            coalescer: self.coalescer.get().cloned(),
            jobs: self.jobs.clone(),
            progress,
            activity: self.activity.clone(),
        }
    }
}
