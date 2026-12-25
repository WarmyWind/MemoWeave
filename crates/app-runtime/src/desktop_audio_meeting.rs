//! Auto Dual-Track Meeting remote WASAPI process-loopback coordinator for DesktopAudio.
use super::*;
use crate::meeting_dual_track::{
    AudioTrackContext, DualTrackAction, FALLBACK_LOOPBACK_UNAVAILABLE, detect_active_meeting_process,
};

pub(super) struct MeetingRemoteStream {
    pub(super) process_id: u32,
    pub(super) resource: Resource,
    pub(super) perception: GrantId,
    pub(super) version: u64,
    pub(super) control: CaptureLifecycle,
    /// Ends WASAPI remote capture while allowing queued blocks & voiced tail to flush cleanly.
    pub(super) stop: Arc<AtomicBool>,
    /// Immediate abort signal flipped by Emergency Stop / `restrict()` / Drop.
    pub(super) cancel_processing: Arc<AtomicBool>,
    /// Ensures `perception` grant revocation runs exactly once across graceful worker exit & hard detach.
    pub(super) grant_revoked: Arc<AtomicBool>,
    pub(super) sink: Option<JoinHandle<()>>,
}

pub(super) fn revoke_meeting_perception_grant(
    profile: &Arc<LocalProfile>,
    perception: GrantId,
    grant_revoked: &AtomicBool,
) {
    if grant_revoked
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    if let Ok(snapshot) = profile.policy().snapshot() {
        let mut grants = snapshot.grants;
        if memoweave_policy::revoke_grant(&mut grants, perception, chrono::Utc::now()) {
            let _ = profile.policy().replace_grants(
                snapshot.epochs.policy,
                grants,
                "meeting-dual-track-detach",
            );
        }
    }
}

impl DesktopAudio {
    pub(crate) fn meeting_dual_track_status(&self) -> MeetingDualTrackStatus {
        let mut st = self
            .dual_track_status
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        if let Some(p) = self.perception.get() {
            st.enabled = p.policy().auto_meeting_dual_track;
        }
        st.echo_suppressed_count = self.echo_suppressor.suppressed_count();
        st
    }

    pub(super) fn restrict_meeting_remote(&self) {
        if let Ok(mut slot) = self.meeting_remote.try_lock()
            && let Some(remote) = slot.as_mut()
        {
            remote.stop.store(true, Ordering::Release);
            remote.cancel_processing.store(true, Ordering::Release);
            remote.version = remote.version.saturating_add(1);
            let _ = remote.control.control(&intent(
                self.boot,
                remote.resource.id.clone(),
                remote.version,
                DesiredState::Stopped,
            ));
        }
    }

    pub(crate) fn detach_meeting_remote(&self, join_worker: bool) {
        let detached = self
            .meeting_remote
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let Some(mut remote) = detached else {
            return;
        };
        remote.stop.store(true, Ordering::Release);
        if join_worker {
            remote.cancel_processing.store(true, Ordering::Release);
        }
        remote.version = remote.version.saturating_add(1);
        let _ = remote.control.control(&intent(
            self.boot,
            remote.resource.id.clone(),
            remote.version,
            DesiredState::Stopped,
        ));
        if join_worker {
            if let Some(worker) = remote.sink.take() {
                let _ = worker.join();
            }
            revoke_meeting_perception_grant(&self.profile, remote.perception, &remote.grant_revoked);
        } else if remote.sink.as_ref().is_none_or(|w| w.is_finished()) {
            // Worker already exited (or synthetic test stream without a worker thread): revoke now.
            // Otherwise, the still-running worker owns revoking `remote.perception` right AFTER its
            // graceful tail flush completes so `policy_epoch` does not abort in-flight remote ASR.
            revoke_meeting_perception_grant(&self.profile, remote.perception, &remote.grant_revoked);
        }
    }

    pub(crate) fn sync_meeting_dual_track(
        &self,
        policy: &PerceptionPolicy,
        audio_allowed: bool,
    ) -> Option<crate::system_ergonomics::FinishedMeetingSession> {
        self.supervise_resilience();
        let was_active = self
            .dual_track_status
            .lock()
            .map(|g| g.active)
            .unwrap_or(false);
        let (local_active, manual_computer_active) = self
            .running
            .lock()
            .ok()
            .map(|mut rows| {
                let mic = rows.get_mut(&key(AudioInputKind::Microphone)).is_some_and(|r| {
                    r.desired == DesiredState::Active && !r.control.poll().input_stopped
                });
                let comp = rows.get_mut(&key(AudioInputKind::Computer)).is_some_and(|r| {
                    r.desired == DesiredState::Active && !r.control.poll().input_stopped
                });
                (mic, comp)
            })
            .unwrap_or((false, false));

        let (remote_running_pid, remote_failed) = self
            .meeting_remote
            .lock()
            .ok()
            .map(|mut slot| {
                let Some(r) = slot.as_mut() else {
                    return (None, false);
                };
                let obs = r.control.poll();
                if r.sink.as_ref().is_some_and(|s| s.is_finished())
                    && let Some(w) = r.sink.take()
                {
                    let _ = w.join();
                }
                let failed = obs.input_stopped || obs.health == CaptureHealth::Unavailable;
                (Some(r.process_id), failed)
            })
            .unwrap_or((None, false));

        let enabled = policy.auto_meeting_dual_track;
        let detected = if enabled && audio_allowed && local_active {
            detect_active_meeting_process(policy)
        } else {
            None
        };
        let render_ok = if detected.is_some() && !manual_computer_active && remote_running_pid.is_none() {
            has_active_render_endpoint()
        } else {
            true
        };

        let (action, mut status) = match self.dual_track_tracker.lock() {
            Ok(mut tracker) => tracker.reconcile(
                enabled && audio_allowed,
                local_active,
                detected,
                manual_computer_active,
                render_ok,
                remote_running_pid,
                remote_failed,
            ),
            Err(_) => return None,
        };
        match action {
            DualTrackAction::Noop => {}
            DualTrackAction::DetachRemote => self.detach_meeting_remote(false),
            DualTrackAction::AttachRemote {
                process_id,
                display_name,
            } => {
                self.detach_meeting_remote(false);
                if self.attach_meeting_remote(process_id, &display_name).is_err()
                    && let Ok(mut tracker) = self.dual_track_tracker.lock()
                {
                    tracker.mark_attach_failed(process_id, FALLBACK_LOOPBACK_UNAVAILABLE);
                    status = tracker.status();
                }
            }
        }
        status.enabled = enabled;
        let now_ts = chrono::Utc::now().timestamp_millis();
        let finished = if !was_active && status.active {
            self.echo_suppressor.reset_for_new_meeting();
            self.meeting_recorder
                .on_meeting_active(status.meeting_app.as_deref().unwrap_or("会议应用"), now_ts);
            None
        } else if was_active && !status.active {
            self.echo_suppressor.clear_window();
            self.meeting_recorder.on_meeting_ended(now_ts)
        } else {
            None
        };
        status.echo_suppressed_count = self.echo_suppressor.suppressed_count();
        if let Ok(mut slot) = self.dual_track_status.lock() {
            *slot = status;
        }
        finished
    }
}

impl DesktopAudio {
    fn attach_meeting_remote(&self, process_id: u32, display_name: &str) -> Result<(), UiError> {
        if !self.admission.capture_allowed()
            || self.speech.state()? != "ready"
            || !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(failed());
        }
        let session = self.session.as_ref().ok_or_else(failed)?;
        if !session.signals.allowed() {
            return Err(failed());
        }
        let route = select_process(process_id).map_err(|_| failed())?;
        route.validate().map_err(|_| failed())?;
        drop(self.profile.reserve_capture_storage(0)?);

        let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
        let resource = Resource {
            channel: Channel::SystemAudio,
            id: format!("meeting-remote:{}", RunId::new()),
        };
        let perception = GrantId::new();
        let now = chrono::Utc::now();
        let mut grants = snapshot.grants;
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
            .replace_grants(snapshot.epochs.policy, grants, "meeting-dual-track-attach")
            .map_err(|_| failed())?;

        let stop = Arc::new(AtomicBool::new(false));
        let cancel_processing = Arc::new(AtomicBool::new(false));
        self.register_stop_signal(&stop, &cancel_processing, None);
        let denied = stop.clone();
        let exact = route.clone();
        let signals = session.signals.clone();
        let generation = signals.generation();
        let owned_gen = self.generation.clone();
        let root_gen = owned_gen.load(Ordering::Acquire);
        let adm = self.admission.clone();
        let sched = self.schedule_allowed.clone();
        let gate: CaptureGate = Arc::new(move |r| {
            adm.capture_allowed()
                && sched.load(Ordering::Acquire)
                && !denied.load(Ordering::Acquire)
                && owned_gen.load(Ordering::Acquire) == root_gen
                && *r == exact
                && signals.allowed()
                && signals.generation() == generation
        });
        let proc_adm = self.admission.clone();
        let proc_cancel = cancel_processing.clone();
        let proc_gen = self.generation.clone();
        let live: WorkGate = Arc::new(move || {
            proc_adm.processing_allowed()
                && !proc_cancel.load(Ordering::Acquire)
                && proc_gen.load(Ordering::Acquire) == root_gen
        });
        self.spawn_meeting_remote_stream(
            process_id,
            display_name,
            route,
            resource,
            perception,
            epochs,
            stop,
            cancel_processing,
            gate,
            live,
        )
    }
}

impl DesktopAudio {
    #[allow(clippy::too_many_arguments)]
    fn spawn_meeting_remote_stream(
        &self,
        process_id: u32,
        display_name: &str,
        route: AudioRoute,
        resource: Resource,
        perception: GrantId,
        epochs: Epochs,
        stop: Arc<AtomicBool>,
        cancel_processing: Arc<AtomicBool>,
        gate: CaptureGate,
        live: WorkGate,
    ) -> Result<(), UiError> {
        let clock = clock_anchor(self.profile.identity().device, self.boot, "Asia/Shanghai".into())
            .map_err(|_| failed())?;
        let mut control =
            CaptureLifecycle::new(resource.id.clone(), self.boot).map_err(|_| failed())?;
        let (tx, rx) = sync_channel(8);
        let start_intent = intent(self.boot, resource.id.clone(), 1, DesiredState::Active);
        let stream = control
            .start_with_mode(&start_intent, route.clone(), gate, tx, true)
            .map_err(|_| failed())?;
        let identity = CaptureIdentity {
            stream_id: stream,
            route,
            resource_id: resource.id.clone(),
            scope: UseScope::LongTerm,
            epochs,
            clock,
        };
        let progress = Arc::new(AudioProgress::default());
        let mut sink = self.capture_sink(true, progress);
        sink.track_override = Some(AudioTrackContext {
            track_role: Some("remote".into()),
            meeting_app: Some(display_name.to_owned()),
        });
        let label = format!("会议远端 · {display_name}");
        let grant_revoked = Arc::new(AtomicBool::new(false));
        let worker_profile = self.profile.clone();
        let worker_grant_revoked = grant_revoked.clone();
        let worker_stop = stop.clone();
        let worker_cancel = cancel_processing.clone();
        let worker_sched = self.schedule_allowed.clone();
        let worker = std::thread::Builder::new()
            .name("audio-meeting-remote-sink".into())
            .spawn(move || {
                use crate::perception_coalescer::{
                    DEFAULT_HANGOVER_MS, DEFAULT_MAX_UTTERANCE_MS, DEFAULT_MIN_SPEECH_MS,
                    DEFAULT_PRE_ROLL_MS, ProactiveVadFramer, VadEvent,
                };
                let mut framer: ProactiveVadFramer<RawAudioBlock> = ProactiveVadFramer::new(
                    DEFAULT_PRE_ROLL_MS,
                    DEFAULT_MIN_SPEECH_MS,
                    DEFAULT_HANGOVER_MS,
                    DEFAULT_MAX_UTTERANCE_MS,
                );
                let mut tail: Vec<f32> = Vec::new();
                let mut carryover_tail: Option<RawAudioBlock> = None;
                let mut seq: u64 = 0;
                let mut probe: u64 = 0;
                let mut resampler: Option<(u32, BlockResampler)> = None;
                loop {
                    if worker_cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let poll_wait = if worker_stop.load(Ordering::Acquire) {
                        Duration::from_millis(20)
                    } else {
                        Duration::from_millis(100)
                    };
                    match rx.recv_timeout(poll_wait) {
                        Ok(block) if live() && worker_sched.load(Ordering::Acquire) => {
                            probe += 1;
                            let rate = block.format.sample_rate;
                            let block_ms = ((block.frames() * 1000) / u64::from(rate.max(1)))
                                .clamp(1, u64::from(u32::MAX)) as u32;
                            let eng = match resampler.as_mut() {
                                Some((r, e)) if *r == rate => Some(e),
                                _ => {
                                    resampler = BlockResampler::new(rate).ok().map(|e| (rate, e));
                                    resampler.as_mut().map(|(_, e)| e)
                                }
                            };
                            let voiced_ms = eng
                                .and_then(|e| e.process(&block).ok())
                                .map_or(0, |m| {
                                    let mut pcm = Vec::with_capacity(tail.len() + m.mono.len());
                                    pcm.extend_from_slice(&tail);
                                    pcm.extend_from_slice(&m.mono);
                                    let keep = m.mono.len().min(4000);
                                    tail.clear();
                                    tail.extend_from_slice(&m.mono[m.mono.len() - keep..]);
                                    sink.speech
                                        .probe_speech_vad_ms(
                                            &pcm,
                                            identity.clock.device_id,
                                            identity.stream_id,
                                            probe,
                                            &identity.epochs,
                                            &worker_cancel,
                                            &|| live(),
                                        )
                                        .min(block_ms)
                                });
                            if let VadEvent::Flush { mut blocks, ended } =
                                framer.push(block, block_ms, voiced_ms)
                            {
                                if let Some(prev) = carryover_tail.take() {
                                    blocks.insert(0, prev);
                                }
                                seq += 1;
                                if let Some(merged) = RawAudioBlock::merge_detached(blocks, seq) {
                                    let emit_block = if !ended {
                                        let (head, next_tail) =
                                            merged.split_at_quiet_trough(1_000, 40);
                                        carryover_tail = next_tail;
                                        head
                                    } else {
                                        merged
                                    };
                                    let _ =
                                        sink.process(&identity, &emit_block, &label, live.clone());
                                }
                            }
                        }
                        Ok(_) => break,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => {
                            // Flush final voiced remote utterance on graceful meeting end so the
                            // last words spoken before hangup are never silently dropped.
                            if !worker_cancel.load(Ordering::Acquire) && live() {
                                framer.set_min_speech_ms(350);
                                let mut final_blocks = Vec::new();
                                if let Some(prev) = carryover_tail.take() {
                                    final_blocks.push(prev);
                                }
                                if let Some(flush) = framer.flush_if_voiced() {
                                    final_blocks.extend(flush);
                                }
                                if !final_blocks.is_empty() {
                                    seq += 1;
                                    if let Some(merged) =
                                        RawAudioBlock::merge_detached(final_blocks, seq)
                                    {
                                        let _ =
                                            sink.process(&identity, &merged, &label, live.clone());
                                    }
                                }
                            }
                            break;
                        }
                    }
                }
                drop(carryover_tail);
                worker_stop.store(true, Ordering::Release);
                worker_cancel.store(true, Ordering::Release);
                revoke_meeting_perception_grant(
                    &worker_profile,
                    perception,
                    &worker_grant_revoked,
                );
            })
            .map_err(|_| failed())?;
        if let Ok(mut slot) = self.meeting_remote.lock() {
            *slot = Some(MeetingRemoteStream {
                process_id,
                resource,
                perception,
                version: 1,
                control,
                stop,
                cancel_processing,
                grant_revoked,
                sink: Some(worker),
            });
        }
        Ok(())
    }
}
