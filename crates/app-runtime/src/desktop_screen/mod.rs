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
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const ORDINARY_FRAME_COLD_START_DELAY: Duration = Duration::from_secs(15);
const ORDINARY_FRAME_ACTIVE_SWEEP_INTERVAL: Duration = Duration::from_secs(5);
const ORDINARY_FRAME_IDLE_SWEEP_INTERVAL: Duration = Duration::from_secs(30);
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
    cleanup_signal: Arc<(Mutex<bool>, Condvar)>,
    active_capture_hint: Arc<AtomicBool>,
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
        let cleanup_signal = Arc::new((Mutex::new(false), Condvar::new()));
        let active_capture_hint = Arc::new(AtomicBool::new(false));
        let signal_worker = cleanup_signal.clone();
        let active_hint_worker = active_capture_hint.clone();
        let weak = Arc::downgrade(&sources);
        let cleanup = std::thread::Builder::new()
            .name("ordinary-frame-expiry".into())
            .spawn(move || {
                let (lock, cv) = &*signal_worker;
                let mut wait_dur = ORDINARY_FRAME_COLD_START_DELAY;
                loop {
                    let guard = match lock.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    if *guard {
                        break;
                    }
                    let (guard, _) = match cv.wait_timeout(guard, wait_dur) {
                        Ok(v) => v,
                        Err(e) => e.into_inner(),
                    };
                    if *guard {
                        break;
                    }
                    drop(guard);
                    let Some(sources) = weak.upgrade() else { break };
                    let swept = sources
                        .sweep_binary_expiry(chrono::Utc::now().timestamp_millis())
                        .unwrap_or(0);
                    wait_dur = if swept > 0 || active_hint_worker.load(Ordering::Acquire) {
                        ORDINARY_FRAME_ACTIVE_SWEEP_INTERVAL
                    } else {
                        ORDINARY_FRAME_IDLE_SWEEP_INTERVAL
                    };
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
            cleanup_signal,
            active_capture_hint,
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
        {
            let (lock, cv) = &*self.cleanup_signal;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cv.notify_all();
            }
        }
        if let Ok(mut cleanup) = self.cleanup_thread.lock()
            && let Some(t) = cleanup.take()
        {
            let _ = t.join();
        }
    }
}

mod control;
mod worker;
#[allow(unused_imports)]
use control::{prepare_screen_start_grants, screen_source_status};
#[allow(unused_imports)]
use worker::{ScreenGates, run, should_refresh_screen_clock, verify_file_sha256_streaming};

#[cfg(test)]
mod tests;
