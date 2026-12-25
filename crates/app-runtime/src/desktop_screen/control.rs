//! Screen capture lifecycle control, auto-window episode switching, pause/resume/restrict, and grant pruning.
use super::*;

impl DesktopScreen {
    pub(crate) fn stop_auto(&self) -> bool {
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        let policy_blocked = !self.schedule_allowed.load(Ordering::Acquire)
            || !self.admission.capture_allowed();
        let keep_warm = !policy_blocked
            && self
                .episode_tracker
                .lock()
                .ok()
                .is_some_and(|t| t.has_warm_episode(now_ms));
        self.stop_auto_inner(!keep_warm, !keep_warm)
    }
    pub(super) fn stop_auto_inner(&self, flush_coalescer: bool, flush_tracker: bool) -> bool {
        let was_auto = self
            .running
            .lock()
            .ok()
            .is_some_and(|r| r.as_ref().is_some_and(|x| x.is_auto));
        if !was_auto {
            // Only flush `coalescer` when an expired warm auto-episode was just closed (or on
            // an explicit auto-window transition flush while manual capture is inactive).
            // Idle background `stop_auto()` ticks must NEVER wipe manual or live screen sessions.
            let closed_warm = if flush_tracker
                && let Ok(mut tracker) = self.episode_tracker.lock()
            {
                tracker.flush().is_some()
            } else {
                false
            };
            if flush_coalescer
                && (closed_warm || !flush_tracker)
                && !self.is_manual_running()
                && let Some(c) = self.coalescer.get()
            {
                c.flush_screen();
            }
            return false;
        }
        let _ = self.stop();
        let thread = self.running.lock().ok().and_then(|mut running| {
            running
                .as_mut()
                .filter(|r| r.is_auto)
                .and_then(|r| r.thread.take())
        });
        if let Some(t) = thread {
            let _ = t.join();
        }
        let mut empty_resource = None;
        if let Ok(mut running) = self.running.lock()
            && running.as_ref().is_some_and(|r| r.is_auto)
        {
            if let Some(prev) = running.take()
                && prev.progress.stored.load(Ordering::Acquire) == 0
            {
                empty_resource = Some(prev.resource);
            }
        }
        if let Some(res) = empty_resource
            && let Ok(mut stale) = self.stale_empty_resources.lock()
        {
            if stale.len() < 256 {
                stale.push(res);
            }
        }
        if flush_tracker
            && let Ok(mut tracker) = self.episode_tracker.lock()
        {
            let _ = tracker.flush();
        }
        if flush_coalescer
            && let Some(c) = self.coalescer.get()
        {
            c.flush_screen();
        }
        true
    }
    pub(crate) fn start_auto_window(
        &self,
        hwnd: u64,
        ctx: crate::perception_coalescer::AutoCaptureContext,
    ) -> Result<(), UiError> {
        if !self.schedule_allowed.load(Ordering::Acquire) || self.is_manual_running() {
            return Err(failed());
        }
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        if self.is_auto_running_hwnd(hwnd) {
            if let Ok(mut tracker) = self.episode_tracker.lock() {
                let _ = tracker.on_window_focus(&ctx.process_name, &ctx.window_title, now_ms);
            }
            return Ok(());
        }
        if self.worker.lock().map_err(|_| failed())?.is_none()
            || self.imports.ocr_provider()?.is_none()
        {
            return Err(failed());
        }
        let flush_prev = self.episode_tracker.lock().ok().is_none_or(|mut tracker| {
            matches!(
                tracker.on_window_focus(&ctx.process_name, &ctx.window_title, now_ms),
                memoweave_capture_screen_windows::episode::EpisodeDecision::Transition {
                    closed: Some(_),
                    ..
                }
            )
        });
        // Flush only the coalescer for the closed previous episode; NEVER wipe the freshly
        // created episode in `episode_tracker` for the newly focused window!
        let _ = self.stop_auto_inner(flush_prev, false);
        let window = WindowChoice::snapshot(hwnd).map_err(|_| failed())?;
        let label = format!("{}（{}）", ctx.window_title, window.process_id);
        let choice = Choice {
            option: ScreenWindowOption {
                id: RunId::new(),
                label,
            },
            window,
            until: Instant::now() + Duration::from_secs(600),
        };
        let expected_policy = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs
            .policy;
        self.start_choice_inner(choice, expected_policy, None, true, Some(hwnd), Some(ctx))
            .map(|_| ())
    }
    pub(crate) fn pause_for_policy(&self) -> bool {
        let was_active = self.is_manual_running();
        if was_active {
            let _ = self.pause();
            if let Ok(mut tracker) = self.episode_tracker.lock() {
                let _ = tracker.flush();
            }
            if let Some(c) = self.coalescer.get() {
                c.flush_screen();
            }
        }
        was_active
    }
    pub(crate) fn resume_for_policy(&self) {
        if !self.schedule_allowed.load(Ordering::Acquire) {
            return;
        }
        if self.is_paused()
            && let Ok(stamp) = self.profile.policy().cache_stamp()
        {
            let _ = self.resume(stamp.epochs.policy);
        }
    }
    pub(super) fn start_choice(
        &self,
        choice: Choice,
        expected_policy: u64,
        retained: Option<RetainedScreen>,
    ) -> Result<DesktopView, UiError> {
        self.start_choice_inner(choice, expected_policy, retained, false, None, None)
    }
    pub(super) fn start_choice_inner(
        &self,
        choice: Choice,
        expected_policy: u64,
        retained: Option<RetainedScreen>,
        is_auto: bool,
        auto_hwnd: Option<u64>,
        auto_context: Option<crate::perception_coalescer::AutoCaptureContext>,
    ) -> Result<DesktopView, UiError> {
        let _serial = self.serial.try_lock().map_err(|_| failed())?;
        if !self.admission.capture_allowed() {
            return Err(failed());
        }
        let ocr = self.imports.ocr_provider()?.ok_or_else(failed)?;
        let (binary, binary_sha) = self
            .worker
            .lock()
            .map_err(|_| failed())?
            .clone()
            .ok_or_else(failed)?;
        if !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(failed());
        }
        let session = self.session.as_ref().ok_or_else(failed)?;
        if !session.signals.allowed() {
            return Err(failed());
        }
        let mut running = self.running.lock().map_err(|_| failed())?;
        if let Some(old) = running.as_mut() {
            if old.thread.as_ref().is_some_and(|t| !t.is_finished()) {
                return Err(error(
                    "screen_input_busy",
                    "请先停止当前窗口并等待处理退出。",
                ));
            }
            if let Some(t) = old.thread.take() {
                let _ = t.join();
            }
        }
        drop(self.profile.reserve_capture_storage(0)?);
        let window = Arc::new(choice.window.bind().map_err(|_| failed())?);
        let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
        if snapshot.epochs.policy != expected_policy {
            return Err(failed());
        }
        let (resource, perception, epochs, version) = if let Some(kept) = retained {
            let old = running.as_ref().ok_or_else(failed)?;
            if !old.paused.load(Ordering::Acquire)
                || old.resource != kept.resource
                || old.version != kept.version
                || !snapshot.grants.iter().any(|g| {
                    g.id == kept.perception
                        && !g.revoked
                        && g.permission == Permission::Perception
                        && g.use_scope == UseScope::LongTerm
                        && g.resources.contains(&kept.resource)
                })
            {
                return Err(failed());
            }
            (
                kept.resource,
                kept.perception,
                snapshot.epochs,
                kept.version
                    .checked_add(1)
                    .filter(|v| *v <= MAX_WIRE_INTEGER)
                    .ok_or_else(failed)?,
            )
        } else {
            let resource = Resource {
                channel: Channel::Window,
                id: format!("root-screen:{}", window.identity().session_id),
            };
            let perception = GrantId::new();
            let mut grants = snapshot.grants;
            let mut unused_resources = self
                .stale_empty_resources
                .lock()
                .map(|mut s| std::mem::take(&mut *s))
                .unwrap_or_default();
            let prev_perception = running.as_ref().map(|old| {
                if old.progress.stored.load(Ordering::Acquire) == 0 {
                    unused_resources.push(old.resource.clone());
                }
                old.perception
            });
            prepare_screen_start_grants(
                &mut grants,
                &unused_resources,
                prev_perception,
                resource.clone(),
                perception,
                chrono::Utc::now(),
            );
            let epochs = self
                .profile
                .policy()
                .replace_grants(expected_policy, grants, "explicit-native-screen-start")
                .map_err(|_| failed())?;
            (resource, perception, epochs, 1)
        };
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        self.register_stop_signal(&paused, &stop);
        let capture_paused = paused.clone();
        let denied = stop.clone();
        let signals = session.signals.clone();
        let session_generation = signals.generation();
        let generation = self.generation.clone();
        let root_generation = generation.load(Ordering::Acquire);
        let profile = self.profile.clone();
        let global_admission = self.admission.clone();
        let queries = [
            (crate::profile::memory_resource(), Stage::Persist),
            (crate::profile::memory_resource(), Stage::QueryDisplay),
            (resource.clone(), Stage::Capture),
            (resource.clone(), Stage::Persist),
        ]
        .into_iter()
        .map(|(resource, stage)| ScopeQuery {
            resource,
            stage,
            purpose: "work_memory".into(),
            use_scope: UseScope::LongTerm,
            route: DataRoute::LocalProcess,
            epochs: epochs.clone(),
        })
        .collect::<Vec<_>>();
        let processing_queries = queries
            .iter()
            .filter(|q| q.stage != Stage::Capture)
            .cloned()
            .collect::<Vec<_>>();
        let processing_profile = self.profile.clone();
        let processing_admission = self.admission.clone();
        let processing_cancel = stop.clone();
        let processing_generation = self.generation.clone();
        let processing: WorkGate = Arc::new(move || {
            let current = || {
                processing_admission.processing_allowed()
                    && !processing_cancel.load(Ordering::Acquire)
                    && processing_generation.load(Ordering::Acquire) == root_generation
            };
            let until = Instant::now() + Duration::from_millis(5);
            loop {
                if !current() {
                    return false;
                }
                match processing_profile
                    .policy()
                    .revalidate_all(&processing_queries, chrono::Utc::now())
                {
                    Ok(v) => return v.iter().all(|d| d.allowed) && current(),
                    Err(_) if Instant::now() < until => std::thread::yield_now(),
                    Err(_) => return false,
                }
            }
        });
        let sched_gate = self.schedule_allowed.clone();
        let authority: WorkGate = Arc::new(move || {
            let controls = || {
                global_admission.capture_allowed()
                    && sched_gate.load(Ordering::Acquire)
                    && !denied.load(Ordering::Acquire)
                    && !capture_paused.load(Ordering::Acquire)
                    && generation.load(Ordering::Acquire) == root_generation
                    && signals.allowed()
                    && signals.generation() == session_generation
            };
            let until = Instant::now() + Duration::from_millis(5);
            loop {
                if !controls() {
                    return false;
                }
                match profile
                    .policy()
                    .revalidate_all(&queries, chrono::Utc::now())
                {
                    Ok(v) => return v.iter().all(|d| d.allowed) && controls(),
                    Err(_) => {
                        if Instant::now() >= until {
                            return false;
                        }
                        std::thread::yield_now()
                    }
                }
            }
        });
        if !authority() || !processing() {
            return Err(failed());
        }
        let identity = ScreenIdentity {
            stream: StreamId::new(),
            clock: clock_anchor(
                self.profile.identity().device,
                self.boot,
                "Asia/Shanghai".into(),
            )
            .map_err(|_| failed())?,
            resource: resource.clone(),
            epochs,
            label: choice.option.label.clone(),
            auto_context,
        };
        let progress = Arc::new(ScreenProgress::default());
        *progress.state.lock().map_err(|_| failed())? = "waiting_window";
        let sink = ScreenSink {
            profile: self.profile.clone(),
            sources: self.sources.clone(),
            works: self.works.clone(),
            admission: self.admission.clone(),
            observations: self.observations.clone(),
            index: self.index.clone(),
            jobs: self.jobs.clone(),
            ocr,
            progress: progress.clone(),
            perception: self.perception.get().cloned(),
            llm: self.llm.get().cloned(),
            coalescer: self.coalescer.get().cloned(),
            last_text: Arc::new(Mutex::new(String::new())),
            last_vlm_at: Arc::new(Mutex::new(None)),
            vlm_cancel: stop.clone(),
        };
        let worker_stop = stop.clone();
        let worker_tracker = self.episode_tracker.clone();
        let worker_active_hint = self.active_capture_hint.clone();
        let worker_cleanup_signal = self.cleanup_signal.clone();
        let thread = std::thread::Builder::new()
            .name("visible-window-capture-ocr".into())
            .spawn(move || {
                struct ActiveHintGuard(Arc<AtomicBool>);
                impl Drop for ActiveHintGuard {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                worker_active_hint.store(true, Ordering::Release);
                let _active_guard = ActiveHintGuard(worker_active_hint);
                {
                    let (_, cv) = &*worker_cleanup_signal;
                    cv.notify_all();
                }
                let result = run(
                    window,
                    &binary,
                    &binary_sha,
                    identity,
                    &sink,
                    &worker_stop,
                    ScreenGates {
                        capture: authority,
                        processing,
                    },
                    &worker_tracker,
                );
                if let Ok(mut state) = sink.progress.state.lock() {
                    *state = match result {
                        Ok(()) => "stopped",
                        Err(error) if CapacityError::blocked_capture(&error) => "storage_blocked",
                        Err(_) if is_auto || worker_stop.load(Ordering::Acquire) => "stopped",
                        Err(_) => "unavailable",
                    }
                }
                worker_stop.store(true, Ordering::Release);
            })
            .map_err(|_| failed())?;
        *running = Some(Running {
            label: choice.option.label.clone(),
            choice: Some(choice),
            resource,
            perception,
            version,
            paused,
            stop,
            thread: Some(thread),
            progress,
            is_auto,
            auto_hwnd,
        });
        drop(running);
        self.status()
    }
    pub(super) fn register_stop_signal(&self, paused: &Arc<AtomicBool>, stop: &Arc<AtomicBool>) {
        if let Ok(mut signals) = self.stop_signals.lock() {
            signals.retain(|(_, s)| Arc::strong_count(s) > 1);
            signals.push((paused.clone(), stop.clone()));
        }
    }
    pub(crate) fn has_active_stop_targets(&self) -> bool {
        if self.stop_signals.lock().is_ok_and(|signals| {
            signals.iter().any(|(paused, stop)| {
                !stop.load(Ordering::Acquire) || paused.load(Ordering::Acquire)
            })
        }) {
            return true;
        }
        match self.running.try_lock() {
            Ok(running) => running.as_ref().is_some_and(|r| {
                !r.stop.load(Ordering::Acquire)
                    || r.paused.load(Ordering::Acquire)
                    || r.thread.as_ref().is_some_and(|t| !t.is_finished())
            }),
            Err(_) => true,
        }
    }
    pub fn restrict(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut signals) = self.stop_signals.lock() {
            for (paused, stop) in signals.iter() {
                paused.store(false, Ordering::Release);
                stop.store(true, Ordering::Release);
            }
            signals.retain(|(_, stop)| Arc::strong_count(stop) > 1);
        }
        if let Ok(mut running) = self.running.try_lock()
            && let Some(r) = running.as_mut()
        {
            r.paused.store(false, Ordering::Release);
            r.stop.store(true, Ordering::Release);
        }
    }
    pub fn pause(&self) -> Result<DesktopView, UiError> {
        let _serial = self.serial.try_lock().map_err(|_| failed())?;
        {
            let mut running = self.running.try_lock().map_err(|_| failed())?;
            if let Some(r) = running.as_mut()
                && !r.paused.load(Ordering::Acquire)
            {
                r.version = r
                    .version
                    .checked_add(1)
                    .filter(|v| *v <= MAX_WIRE_INTEGER)
                    .ok_or_else(failed)?;
                r.paused.store(true, Ordering::Release);
            }
        }
        self.status()
    }
    pub fn resume(&self, expected_policy: u64) -> Result<DesktopView, UiError> {
        let (choice, kept) = {
            let running = self.running.try_lock().map_err(|_| failed())?;
            let r = running
                .as_ref()
                .filter(|r| r.paused.load(Ordering::Acquire))
                .ok_or_else(failed)?;
            (
                r.choice.clone().ok_or_else(failed)?,
                RetainedScreen {
                    resource: r.resource.clone(),
                    perception: r.perception,
                    version: r.version,
                },
            )
        };
        self.start_choice(choice, expected_policy, Some(kept))
    }
    pub fn stop(&self) -> Result<DesktopView, UiError> {
        self.restrict();
        let grant = self
            .running
            .lock()
            .map_err(|_| failed())?
            .as_ref()
            .map(|r| r.perception);
        if let Some(id) = grant {
            let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
            let mut grants = snapshot.grants;
            let changed = memoweave_policy::revoke_grant(&mut grants, id, chrono::Utc::now());
            if changed {
                self.profile
                    .policy()
                    .replace_grants(
                        snapshot.epochs.policy,
                        grants,
                        "explicit-native-screen-stop",
                    )
                    .map_err(|_| failed())?;
            }
        }
        self.status()
    }
    pub fn status(&self) -> Result<DesktopView, UiError> {
        let mut running = self.running.lock().map_err(|_| failed())?;
        let input = if let Some(r) = running.as_mut() {
            if r.thread.as_ref().is_some_and(|t| t.is_finished())
                && let Some(t) = r.thread.take()
            {
                let _ = t.join();
            }
            let state = *r.progress.state.lock().map_err(|_| failed())?;
            Some(ScreenCaptureState {
                label: r.label.clone(),
                state: if r.paused.load(Ordering::Acquire) && state != "storage_blocked" {
                    if r.thread.is_none() {
                        "paused"
                    } else {
                        "pausing"
                    }
                } else {
                    state
                }
                .into(),
                frames: r.progress.frames.load(Ordering::Acquire),
                stored_frames: r.progress.stored.load(Ordering::Acquire),
                parsed_frames: r.progress.parsed.load(Ordering::Acquire),
                processing_failures: r.progress.failures.load(Ordering::Acquire),
                input_stopped: r.thread.is_none(),
                cleanup_pending: (r.stop.load(Ordering::Acquire)
                    || r.paused.load(Ordering::Acquire))
                    && r.thread.is_some(),
                last_source: r.progress.last_source.lock().map_err(|_| failed())?.clone(),
            })
        } else {
            None
        };
        Ok(DesktopView::ScreenCaptureStatus {
            model_state: self.imports.image_text_state()?,
            worker_ready: self.worker.lock().map_err(|_| failed())?.is_some(),
            input,
        })
    }
    pub fn quiescent(&self) -> bool {
        self.status().is_ok_and(|v|matches!(v,DesktopView::ScreenCaptureStatus{input,..} if input.as_ref().is_none_or(|i|i.input_stopped&&!i.cleanup_pending)))
    }
    pub(crate) fn control_observation(&self) -> Option<Option<u64>> {
        let mut running = self.running.try_lock().ok()?;
        let Some(r) = running.as_mut() else {
            return Some(None);
        };
        if r.thread.as_ref().is_some_and(|t| t.is_finished())
            && let Some(t) = r.thread.take()
        {
            let _ = t.join();
        }
        r.thread.is_none().then_some(None)
    }
    pub fn source_status(&self) -> Result<SourceStatus, UiError> {
        let DesktopView::ScreenCaptureStatus { input, .. } = self.status()? else {
            return Err(failed());
        };
        Ok(screen_source_status(input.as_ref()))
    }

    #[cfg(test)]
    pub(crate) fn arm_waiting_window_for_test(&self, label: &str) {
        self.restrict();
        if let Ok(mut running) = self.running.lock()
            && let Some(prev) = running.as_mut()
            && let Some(thread) = prev.thread.take()
        {
            let _ = thread.join();
        }
        let paused = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        self.register_stop_signal(&paused, &stop);
        let progress = Arc::new(ScreenProgress::default());
        *progress.state.lock().unwrap() = "waiting_window";
        let worker_paused = paused.clone();
        let worker_stop = stop.clone();
        let worker_progress = progress.clone();
        let thread = std::thread::Builder::new()
            .name("test-waiting-window-ocr".into())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) && !worker_paused.load(Ordering::Acquire)
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if let Ok(mut state) = worker_progress.state.lock() {
                    *state = "stopped";
                }
                worker_stop.store(true, Ordering::Release);
            })
            .unwrap();
        *self.running.lock().unwrap() = Some(Running {
            label: label.into(),
            choice: None,
            resource: Resource {
                channel: Channel::Window,
                id: "test-window".into(),
            },
            perception: GrantId::new(),
            version: 1,
            paused,
            stop,
            thread: Some(thread),
            progress,
            is_auto: false,
            auto_hwnd: None,
        });
    }
    #[cfg(test)]
    pub(crate) fn arm_auto_window_for_test(&self, label: &str, perception: GrantId) {
        self.arm_waiting_window_for_test(label);
        if let Ok(mut running) = self.running.lock()
            && let Some(r) = running.as_mut()
        {
            r.perception = perception;
            r.is_auto = true;
            r.auto_hwnd = Some(42);
        }
    }
    pub(crate) fn is_auto_stopped_or_idle(&self) -> bool {
        self.running
            .lock()
            .ok()
            .is_none_or(|r| r.as_ref().is_none_or(|x| x.is_auto && x.stop.load(Ordering::Acquire)))
    }
}

pub(super) fn prepare_screen_start_grants(
    grants: &mut Vec<Grant>,
    unused_resources: &[Resource],
    prev_perception: Option<GrantId>,
    resource: Resource,
    perception: GrantId,
    now: chrono::DateTime<chrono::Utc>,
) {
    if let Some(prev_id) = prev_perception {
        memoweave_policy::revoke_grant(grants, prev_id, now);
    }
    if !unused_resources.is_empty() {
        for grant in grants.iter_mut() {
            if grant.permission == Permission::Memory
                && grant.use_scope == UseScope::LongTerm
                && !grant.revoked
            {
                for unused in unused_resources {
                    grant.resources.remove(unused);
                }
            }
        }
        grants.retain(|g| !g.resources.is_empty());
    }
    memoweave_policy::compact_grants(grants, now);
    grants.push(Grant {
        id: perception,
        permission: Permission::Perception,
        resources: BTreeSet::from([resource.clone()]),
        purposes: BTreeSet::from(["work_memory".into()]),
        use_scope: UseScope::LongTerm,
        external_providers: BTreeSet::new(),
        expires_at: Some(now + chrono::Duration::days(180)),
        revoked: false,
    });
    if let Some(existing_mem) = grants.iter_mut().find(|g| {
        !g.revoked
            && g.permission == Permission::Memory
            && g.use_scope == UseScope::LongTerm
            && g.external_providers.is_empty()
            && g.expires_at.is_none()
            && g.purposes.len() == 1
            && g.purposes.contains("work_memory")
            && !g.resources.is_empty()
            && g.resources
                .iter()
                .all(|r| r.channel == Channel::Window && r.id.starts_with("root-screen:"))
    }) {
        existing_mem.resources.insert(resource.clone());
    } else {
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: BTreeSet::from([resource.clone()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        });
    }
    crate::agent_background::extend(grants, &resource);
}

pub(super) fn screen_source_status(input: Option<&ScreenCaptureState>) -> SourceStatus {
    let (state, detail) = match input {
        None => (Readiness::NotReady, "尚未选择工作窗口"),
        Some(i) if i.cleanup_pending => (Readiness::WaitingAck, "正在等待窗口输入及处理退出"),
        Some(i) if i.input_stopped && i.state == "unavailable" => {
            (Readiness::Failed, "窗口已失效，请重新选择")
        }
        Some(i) if i.state == "storage_blocked" => {
            (Readiness::Failed, "本机资料库空间核对未通过，窗口采集已停止")
        }
        Some(i) if i.state == "paused" => (
            Readiness::Paused,
            "窗口采集已暂停；可在核对当前权限后恢复原窗口",
        ),
        Some(i) if i.input_stopped => (Readiness::NotReady, "工作窗口感知已停止"),
        Some(i) if i.state == "waiting_window" => {
            (Readiness::WaitingAck, "等待获准窗口回到前台且完整可见")
        }
        Some(_) => (
            Readiness::Ready,
            "正在观察获准的前台可见窗口，文字在本机识别",
        ),
    };
    SourceStatus {
        id: "screen".into(),
        label: "窗口".into(),
        state,
        detail: detail.into(),
    }
}
