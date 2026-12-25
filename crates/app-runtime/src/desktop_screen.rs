//! One explicit window, native visibility gates and an owned bounded capture loop.
use crate::{
    desktop_capture_admission::CaptureAdmission,
    desktop_import_index::ImportIndexPort,
    desktop_imports::DesktopImports,
    desktop_screen_processing::*,
    profile::LocalProfile,
    profile_capacity::CapacityError,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_capture_audio_windows::{pump::clock_anchor, session::SessionGuard};
use memoweave_capture_screen_windows::{
    native::{NativeWindowSession, WindowChoice, window_choices},
    native_events::{NativeWindowWatch, WindowSignal},
    triggers::LatestFrameSlot,
    visibility::FrameAdmission,
    worker_client::CaptureWorkerClient,
    *,
};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::SourceStore;
use memoweave_job_runtime::JobRuntime;
use memoweave_policy::*;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
fn failed() -> UiError {
    error(
        "screen_input_unavailable",
        "窗口输入尚未就绪或授权已变化，请刷新后重新选择。",
    )
}
#[derive(Clone)]
struct Choice {
    option: ScreenWindowOption,
    window: WindowChoice,
    until: Instant,
}
struct Running {
    label: String,
    choice: Option<Choice>,
    resource: Resource,
    perception: GrantId,
    version: u64,
    paused: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    progress: Arc<ScreenProgress>,
    is_auto: bool,
    auto_hwnd: Option<u64>,
}
#[derive(Clone)]
struct RetainedScreen {
    resource: Resource,
    perception: GrantId,
    version: u64,
}
pub(crate) struct DesktopScreen {
    profile: Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    imports: Arc<DesktopImports>,
    index: ImportIndexPort,
    works: Arc<RootWorkRegistry>,
    admission: Arc<CaptureAdmission>,
    observations: Arc<crate::desktop_observations::NativeObservations>,
    jobs: Arc<JobRuntime>,
    session: Option<SessionGuard>,
    boot: BootId,
    generation: Arc<AtomicU64>,
    worker: Mutex<Option<(PathBuf, String)>>,
    choices: Mutex<BTreeMap<RunId, Choice>>,
    running: Mutex<Option<Running>>,
    /// Lightweight leaf-locked registry of active (paused, stop) atomic flag pairs;
    /// never held across I/O, SQLite, or Win32 calls so `restrict()` never misses a stop.
    stop_signals: Mutex<Vec<(Arc<AtomicBool>, Arc<AtomicBool>)>>,
    stale_empty_resources: Mutex<Vec<Resource>>,
    serial: Mutex<()>,
    cleanup_stop: Arc<AtomicBool>,
    cleanup_thread: Mutex<Option<JoinHandle<()>>>,
    schedule_allowed: Arc<AtomicBool>,
    perception: std::sync::OnceLock<Arc<crate::perception_policy::PerceptionStore>>,
    llm: std::sync::OnceLock<Arc<crate::desktop_llm::DesktopLlm>>,
    coalescer: std::sync::OnceLock<Arc<crate::perception_coalescer::PerceptionCoalescer>>,
    episode_tracker: Arc<Mutex<memoweave_capture_screen_windows::episode::ScreenEpisodeTracker>>,
}
impl DesktopScreen {
    pub fn new(
        profile: Arc<LocalProfile>,
        sources: Arc<SourceStore>,
        imports: Arc<DesktopImports>,
        index: ImportIndexPort,
        works: Arc<RootWorkRegistry>,
        admission: Arc<CaptureAdmission>,
        observations: Arc<crate::desktop_observations::NativeObservations>,
    ) -> Result<Arc<Self>, UiError> {
        let jobs = Arc::new(
            JobRuntime::new(
                profile
                    .storage()
                    .module_writer("STO")
                    .map_err(|_| failed())?,
                profile.storage().read_view(),
                2,
                120000,
            )
            .map_err(|_| failed())?,
        );
        let cleanup_stop = Arc::new(AtomicBool::new(false));
        let stopped = cleanup_stop.clone();
        let weak = Arc::downgrade(&sources);
        let cleanup = std::thread::Builder::new()
            .name("ordinary-frame-expiry".into())
            .spawn(move || {
                let mut due = Instant::now();
                while !stopped.load(Ordering::Acquire) {
                    if Instant::now() >= due {
                        let Some(sources) = weak.upgrade() else { break };
                        let _ = sources.sweep_binary_expiry(chrono::Utc::now().timestamp_millis());
                        due = Instant::now() + Duration::from_secs(1);
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            })
            .map_err(|_| failed())?;
        Ok(Arc::new(Self {
            profile,
            sources,
            imports,
            index,
            works,
            admission,
            observations,
            jobs,
            session: SessionGuard::start().ok(),
            boot: BootId::new(),
            generation: Arc::new(AtomicU64::new(1)),
            worker: Mutex::new(None),
            choices: Mutex::new(BTreeMap::new()),
            running: Mutex::new(None),
            stop_signals: Mutex::new(Vec::new()),
            stale_empty_resources: Mutex::new(Vec::new()),
            serial: Mutex::new(()),
            cleanup_stop,
            cleanup_thread: Mutex::new(Some(cleanup)),
            schedule_allowed: Arc::new(AtomicBool::new(true)),
            perception: std::sync::OnceLock::new(),
            llm: std::sync::OnceLock::new(),
            coalescer: std::sync::OnceLock::new(),
            episode_tracker: Arc::new(Mutex::new(
                memoweave_capture_screen_windows::episode::ScreenEpisodeTracker::default(),
            )),
        }))
    }
    pub fn configure(&self, path: &Path) -> Result<(), UiError> {
        if !path.is_absolute() {
            return Err(failed());
        }
        CaptureWorkerClient::new(path.to_path_buf(), Duration::from_secs(5))
            .map_err(|_| failed())?;
        let bytes = std::fs::read(path).map_err(|_| failed())?;
        if bytes.len() > 64 << 20 || bytes.get(..2) != Some(b"MZ") {
            return Err(failed());
        }
        let mut worker = self.worker.lock().map_err(|_| failed())?;
        if worker.is_some() {
            return Err(failed());
        }
        *worker = Some((path.to_path_buf(), format!("{:x}", Sha256::digest(bytes))));
        Ok(())
    }
    fn option(&self, window: WindowChoice) -> Result<ScreenWindowOption, UiError> {
        let option = ScreenWindowOption {
            id: RunId::new(),
            label: format!("{}（{}）", window.title, window.process_id),
        };
        let mut choices = self.choices.lock().map_err(|_| failed())?;
        choices.retain(|_, c| c.until > Instant::now());
        if choices.len() >= 256 {
            choices.clear()
        }
        choices.insert(
            option.id,
            Choice {
                option: option.clone(),
                window,
                until: Instant::now() + Duration::from_secs(600),
            },
        );
        Ok(option)
    }
    pub fn list(&self) -> Result<DesktopView, UiError> {
        let options = window_choices()
            .map_err(|_| failed())?
            .into_iter()
            .map(|w| self.option(w))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(DesktopView::ScreenWindows {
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
    pub fn select_window(&self, hwnd: u64) -> Result<ScreenWindowOption, UiError> {
        self.option(
            window_choices()
                .map_err(|_| failed())?
                .into_iter()
                .find(|w| w.hwnd == hwnd)
                .ok_or_else(failed)?,
        )
    }
    pub fn start(&self, id: RunId, expected_policy: u64) -> Result<DesktopView, UiError> {
        let choice = self
            .choices
            .lock()
            .map_err(|_| failed())?
            .get(&id)
            .filter(|c| c.until > Instant::now())
            .cloned()
            .ok_or_else(failed)?;
        self.start_choice(choice, expected_policy, None)
    }
    pub(crate) fn set_perception(
        &self,
        perception: Arc<crate::perception_policy::PerceptionStore>,
        llm: Arc<crate::desktop_llm::DesktopLlm>,
        coalescer: Arc<crate::perception_coalescer::PerceptionCoalescer>,
    ) {
        let _ = self.perception.set(perception);
        let _ = self.llm.set(llm);
        let _ = self.coalescer.set(coalescer);
    }
    pub(crate) fn set_schedule_allowed(&self, allowed: bool) {
        self.schedule_allowed.store(allowed, Ordering::Release);
    }
    pub(crate) fn is_manual_running(&self) -> bool {
        self.running.lock().ok().is_some_and(|r| {
            r.as_ref().is_some_and(|x| {
                !x.is_auto
                    && !x.stop.load(Ordering::Acquire)
                    && x.thread.as_ref().is_some_and(|t| !t.is_finished())
            })
        })
    }
    pub(crate) fn is_auto_running_hwnd(&self, hwnd: u64) -> bool {
        self.running.lock().ok().is_some_and(|r| {
            r.as_ref().is_some_and(|x| {
                x.is_auto
                    && x.auto_hwnd == Some(hwnd)
                    && !x.stop.load(Ordering::Acquire)
                    && !x.paused.load(Ordering::Acquire)
                    && x.thread.as_ref().is_some_and(|t| !t.is_finished())
            })
        })
    }
    pub(crate) fn is_any_running(&self) -> bool {
        self.running.lock().ok().is_some_and(|r| {
            r.as_ref().is_some_and(|x| {
                !x.stop.load(Ordering::Acquire)
                    && !x.paused.load(Ordering::Acquire)
                    && x.thread.as_ref().is_some_and(|t| !t.is_finished())
            })
        })
    }
    pub(crate) fn is_paused(&self) -> bool {
        self.running
            .lock()
            .ok()
            .is_some_and(|r| r.as_ref().is_some_and(|x| x.paused.load(Ordering::Acquire)))
    }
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
    fn stop_auto_inner(&self, flush_coalescer: bool, flush_tracker: bool) -> bool {
        let was_auto = self
            .running
            .lock()
            .ok()
            .is_some_and(|r| r.as_ref().is_some_and(|x| x.is_auto));
        if !was_auto {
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
    fn start_choice(
        &self,
        choice: Choice,
        expected_policy: u64,
        retained: Option<RetainedScreen>,
    ) -> Result<DesktopView, UiError> {
        self.start_choice_inner(choice, expected_policy, retained, false, None, None)
    }
    fn start_choice_inner(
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
        let thread = std::thread::Builder::new()
            .name("visible-window-capture-ocr".into())
            .spawn(move || {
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
    fn register_stop_signal(&self, paused: &Arc<AtomicBool>, stop: &Arc<AtomicBool>) {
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

fn prepare_screen_start_grants(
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

fn screen_source_status(input: Option<&ScreenCaptureState>) -> SourceStatus {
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
impl Drop for DesktopScreen {
    fn drop(&mut self) {
        self.restrict();
        if let Ok(mut running) = self.running.lock()
            && let Some(r) = running.as_mut()
            && let Some(t) = r.thread.take()
        {
            let _ = t.join();
        }
        self.cleanup_stop.store(true, Ordering::Release);
        if let Ok(mut cleanup) = self.cleanup_thread.lock()
            && let Some(t) = cleanup.take()
        {
            let _ = t.join();
        }
    }
}

struct ScreenGates {
    capture: WorkGate,
    processing: WorkGate,
}
fn run(
    window: Arc<NativeWindowSession>,
    binary: &Path,
    binary_sha: &str,
    identity: ScreenIdentity,
    sink: &ScreenSink,
    stop: &AtomicBool,
    gates: ScreenGates,
    episode_tracker: &Mutex<memoweave_capture_screen_windows::episode::ScreenEpisodeTracker>,
) -> Result<(), UiError> {
    let ScreenGates {
        capture: authority,
        processing,
    } = gates;
    let client = CaptureWorkerClient::new(binary.to_path_buf(), Duration::from_secs(5))
        .map_err(|_| failed())?;
    let admission = FrameAdmission::default();
    let mut slot = LatestFrameSlot::default();
    let mut coalescer = CaptureCoalescer::default();
    let start = Instant::now();
    let mut sequence = 0u64;
    let mut watch: Option<NativeWindowWatch> = None;
    let mut permit = None;
    let mut dedup = perceptual::PerceptualDeduplicator::default();
    while !stop.load(Ordering::Acquire) && authority() {
        if window.check_identity().is_err() {
            return if identity.auto_context.is_some() {
                Ok(())
            } else {
                Err(failed())
            };
        }
        let visible = window
            .visibility()
            .is_ok_and(|(v, _)| v == Visibility::Foreground);
        if !visible || permit.as_ref().is_some_and(|p| !admission.eligible(p)) {
            watch.take();
            let _ = admission.stop();
            permit = None;
            slot.stop();
            coalescer.pause();
            *sink.progress.state.lock().map_err(|_| failed())? = "waiting_window";
            if !visible {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        }
        let now = start.elapsed().as_millis() as u64;
        if permit.is_none() {
            let p = admission
                .activate(window.identity().clone(), identity.epochs.clone())
                .map_err(|_| failed())?;
            match NativeWindowWatch::start(window.clone(), admission.clone(), p.clone()) {
                Ok(w) => watch = Some(w),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            }
            permit = Some(p);
            coalescer.resume(now).map_err(|_| failed())?;
            coalescer
                .trigger(now, ChangeKind::WindowChanged)
                .map_err(|_| failed())?;
        }
        if let Some(w) = &watch {
            while let Ok(event) = w.events.try_recv() {
                match event {
                    WindowSignal::Content | WindowSignal::Geometry => coalescer
                        .trigger(now, ChangeKind::Content)
                        .map_err(|_| failed())?,
                    WindowSignal::ScopeLost => {
                        coalescer.pause();
                        slot.stop();
                    }
                }
            }
        }
        let Some(p) = permit.as_ref() else { continue };
        *sink.progress.state.lock().map_err(|_| failed())? = "observing";
        if coalescer.due(now).map_err(|_| failed())?.is_some() {
            if !std::fs::read(binary)
                .is_ok_and(|b| format!("{:x}", Sha256::digest(b)) == binary_sha)
            {
                return Err(failed());
            }
            let live = admission.clone();
            let ticket = p.clone();
            let parent = authority.clone();
            let exact = window.identity().clone();
            let captured = identity.epochs.clone();
            let gate: ScreenGate = Arc::new(move |w, e| {
                *w == exact && *e == captured && live.eligible(&ticket) && parent()
            });
            match client.capture(window.identity(), &identity.epochs, gate.clone(), stop) {
                Ok(image) => {
                    sink.progress.frames.fetch_add(1, Ordering::Relaxed);
                    // Foreground can change after the helper returns. Discard
                    // that frame and wait for a fresh permit on return.
                    let offered = match slot.offer(&admission, p.clone(), &image.png) {
                        Ok(value) => value,
                        Err(ScreenError::Revoked) => false,
                        Err(_) => return Err(failed()),
                    };
                    if offered && let Some(frame) = slot.take(&admission) {
                        let sig_opt = perceptual::FrameSignature::from_png(&image.png).ok();
                        let wall_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                        let transition = sig_opt.as_ref().map(|sig| dedup.evaluate(sig, now));
                        if let Some(tr) = transition {
                            if let Ok(mut tracker) = episode_tracker.try_lock() {
                                tracker.note_frame(tr, wall_ms);
                            }
                            if tr.should_skip() {
                                coalescer.note_static_frame();
                                let _ = slot.parsed(&admission, &frame);
                                continue;
                            }
                        }
                        let visual_delta = transition.is_none_or(|tr| tr.is_visual_delta());
                        sequence = sequence.checked_add(1).ok_or_else(failed)?;
                        *sink.progress.state.lock().map_err(|_| failed())? = "processing";
                        match sink.process(&identity, sequence, &image, processing.clone(), visual_delta) {
                            Ok(_) => {
                                if let Some(sig) = sig_opt {
                                    dedup.commit_accepted(sig, now);
                                }
                                coalescer.note_changed_frame();
                                let _ = slot.parsed(&admission, &frame);
                            }
                            Err(error) => {
                                if !stop.load(Ordering::Acquire) && authority() {
                                    sink.progress.failures.fetch_add(1, Ordering::Relaxed);
                                }
                                if CapacityError::blocked_capture(&error) {
                                    return Err(error);
                                }
                            }
                        }
                    }
                }
                Err(_) => {
                    if !stop.load(Ordering::Acquire) && authority() && admission.eligible(p) {
                        sink.progress.failures.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    watch.take();
    admission.stop().map_err(|_| failed())?;
    slot.stop();
    window.revoke().map_err(|_| failed())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(state: &str, input_stopped: bool, cleanup_pending: bool) -> ScreenCaptureState {
        ScreenCaptureState {
            label: "ocr-live-test-8842.txt - Notepad".into(),
            state: state.into(),
            frames: 0,
            stored_frames: 0,
            parsed_frames: 0,
            processing_failures: 0,
            input_stopped,
            cleanup_pending,
            last_source: None,
        }
    }

    #[test]
    fn screen_source_status_maps_armed_waiting_active_paused_stopped_and_failed() {
        assert_eq!(screen_source_status(None).state, Readiness::NotReady);
        let waiting = screen_source_status(Some(&sample("waiting_window", false, false)));
        assert_eq!(waiting.state, Readiness::WaitingAck);
        assert_eq!(waiting.detail, "等待获准窗口回到前台且完整可见");

        let observing = screen_source_status(Some(&sample("observing", false, false)));
        assert_eq!(observing.state, Readiness::Ready);

        let pausing = screen_source_status(Some(&sample("pausing", false, true)));
        assert_eq!(pausing.state, Readiness::WaitingAck);

        let paused = screen_source_status(Some(&sample("paused", true, false)));
        assert_eq!(paused.state, Readiness::Paused);

        let stopped = screen_source_status(Some(&sample("stopped", true, false)));
        assert_eq!(stopped.state, Readiness::NotReady);
        assert_eq!(stopped.detail, "工作窗口感知已停止");

        let unavailable = screen_source_status(Some(&sample("unavailable", true, false)));
        assert_eq!(unavailable.state, Readiness::Failed);

        let blocked = screen_source_status(Some(&sample("storage_blocked", true, false)));
        assert_eq!(blocked.state, Readiness::Failed);
    }

    #[test]
    fn repeated_screen_window_switches_keep_grants_bounded_and_memory_valid_past_180_days() {
        let now = chrono::Utc::now();
        let mut grants = Vec::new();
        let mut prev_perception: Option<GrantId> = None;
        let mut stored_resources = Vec::new();
        let mut empty_resources = Vec::new();
        let mut pending_unused = Vec::new();

        for i in 0..50usize {
            let res = Resource {
                channel: Channel::Window,
                id: format!("root-screen:session-{i}"),
            };
            let perc = GrantId::new();
            prepare_screen_start_grants(
                &mut grants,
                &pending_unused,
                prev_perception,
                res.clone(),
                perc,
                now,
            );
            pending_unused.clear();
            // Simulate stop before next window switch.
            assert!(memoweave_policy::revoke_grant(&mut grants, perc, now));
            prev_perception = Some(perc);
            if i % 5 == 0 {
                // Window stored frames: keep its memory authorization!
                stored_resources.push(res);
            } else {
                // Window stored 0 frames: mark for cleanup on next switch.
                empty_resources.push(res.clone());
                pending_unused.push(res);
            }
        }
        // Final switch flushes remaining pending_unused.
        let final_res = Resource {
            channel: Channel::Window,
            id: "root-screen:session-final".into(),
        };
        let final_perc = GrantId::new();
        prepare_screen_start_grants(
            &mut grants,
            &pending_unused,
            prev_perception,
            final_res.clone(),
            final_perc,
            now,
        );

        // Total Grant entries stay strictly bounded: 1 active Perception + <= MAX_RETAINED_REVOKED_GRANTS revoked + 1 consolidated Memory.
        assert!(
            grants.len() <= memoweave_policy::MAX_RETAINED_REVOKED_GRANTS + 2,
            "grants grew unboundedly after 50 window switches: len={}",
            grants.len()
        );
        let mem_grants: Vec<&Grant> = grants
            .iter()
            .filter(|g| g.permission == Permission::Memory && !g.revoked)
            .collect();
        assert_eq!(mem_grants.len(), 1);
        assert_eq!(mem_grants[0].expires_at, None);
        for res in &empty_resources {
            assert!(!mem_grants[0].resources.contains(res));
        }

        // Stored screen window resources remain valid past 180 days (365d & 3650d), while empty ones were pruned.
        let snap = PolicySnapshot {
            epochs: Epochs {
                policy: 51,
                deletion: 1,
            },
            grants,
        };
        for res in &stored_resources {
            let q = ScopeQuery {
                stage: Stage::QueryDisplay,
                resource: res.clone(),
                purpose: "work_memory".into(),
                use_scope: UseScope::LongTerm,
                route: DataRoute::LocalProcess,
                epochs: snap.epochs.clone(),
            };
            assert!(snap.decide(&q, now + chrono::Duration::days(365)).allowed);
            assert!(snap.decide(&q, now + chrono::Duration::days(3650)).allowed);
        }
    }

    #[test]
    fn screen_restrict_flips_atomic_stop_signal_even_while_running_mutex_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let screen = root.screen_for_test().clone();
        screen.arm_waiting_window_for_test("busy-lock-window");

        // Hold `self.running` lock so `try_lock()` inside `restrict()` fails.
        let guard = screen.running.lock().unwrap();
        let r = guard.as_ref().unwrap();
        r.paused.store(true, Ordering::Release);
        let stop_ref = r.stop.clone();
        let paused_ref = r.paused.clone();

        let screen_bg = screen.clone();
        let started = Instant::now();
        let t = std::thread::spawn(move || {
            screen_bg.restrict();
        });
        t.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "restrict() must never block on self.running"
        );
        assert!(
            stop_ref.load(Ordering::Acquire),
            "restrict() must set stop=true via atomic stop_signals even when self.running is busy"
        );
        assert!(
            !paused_ref.load(Ordering::Acquire),
            "restrict() must clear paused=false via atomic stop_signals"
        );
        drop(guard);
    }

    #[test]
    fn screen_episode_transition_preserves_new_window_episode_while_flushing_coalescer() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let screen = root.screen_for_test().clone();

        let t0 = 1_760_000_000_000u64;
        let t1 = t0 + 5_000;
        let t2 = t1 + 20_000;
        {
            let mut tracker = screen.episode_tracker.lock().unwrap();
            let _ = tracker.on_window_focus("Code.exe", "app.rs - MemoWeave", t0);
            tracker.note_frame(
                memoweave_capture_screen_windows::perceptual::FrameTransition::MajorVisualShift(
                    memoweave_capture_screen_windows::perceptual::FrameDiff {
                        resolution_changed: false,
                        full_dhash_dist: 32,
                        body_dhash_dist: 32,
                        changed_tiles: 24,
                        body_changed_tiles: 16,
                        max_body_delta: 80,
                    },
                ),
                t0 + 1_000,
            );
            // Initial switch enters brief-glance hold; staying >15s commits genuine transition.
            let hold = tracker.on_window_focus("WINWORD.EXE", "Q4汇报方案.docx", t1);
            assert!(matches!(
                hold,
                memoweave_capture_screen_windows::episode::EpisodeDecision::HoldDuringGlance { .. }
            ));
            let decision = tracker.on_window_focus("WINWORD.EXE", "Q4汇报方案.docx", t2);
            assert!(
                matches!(
                    decision,
                    memoweave_capture_screen_windows::episode::EpisodeDecision::Transition {
                        closed: Some(_),
                        ..
                    }
                ),
                "sustained switch after 20s must close Window A and open Window B"
            );
        }

        // Transition stop flushes coalescer (flush_prev=true) without clearing the newly opened episode.
        let _ = screen.stop_auto_inner(true, false);
        {
            let tracker = screen.episode_tracker.lock().unwrap();
            let active = tracker
                .active_episode()
                .expect("Window B episode must stay active immediately after transition stop");
            assert_eq!(active.context.process_norm, "winword");
            assert!(active.context.topic_stem.contains("Q4汇报方案"));
            assert!(tracker.has_warm_episode(t2 + 5_000));
        }

        // Explicit full stop (flush_tracker=true) cleanly closes the tracker episode.
        let _ = screen.stop_auto_inner(true, true);
        assert!(
            screen
                .episode_tracker
                .lock()
                .unwrap()
                .active_episode()
                .is_none()
        );
    }
}
