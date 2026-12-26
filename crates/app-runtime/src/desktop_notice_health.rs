//! Owned background status producer. Reading the notification center is passive.
//! No source titles, transcripts, file paths, credentials or model output enter it.
use crate::{
    desktop_audio::DesktopAudio, desktop_imports::DesktopImports, desktop_screen::DesktopScreen,
    desktop_semantic::DesktopSemantic, desktop_work::DesktopWork, profile::LocalProfile,
};
use memoweave_desktop::DesktopView;
use memoweave_domain::RunId;
use memoweave_notifications::{Action, Category, Producer, SharedCenter, State, Title};
use memoweave_policy::Stage;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

pub(crate) struct HealthServices {
    pub audio: Weak<DesktopAudio>,
    pub screen: Weak<DesktopScreen>,
    pub imports: Weak<DesktopImports>,
    pub work: Weak<DesktopWork>,
    pub semantic: Weak<DesktopSemantic>,
    pub profile: Weak<LocalProfile>,
}
fn stable_fault_id(key: u8) -> RunId {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("ops:component-health:{key}"));
    let mut bytes: [u8; 16] = digest[..16].try_into().expect("sha256 prefix");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    RunId::try_from(uuid::Uuid::from_bytes(bytes)).expect("versioned uuid")
}

fn fault_detail(key: u8) -> &'static str {
    match key {
        0 => "语音识别组件（SenseVoice / VAD）初始化失败，请在「设置 → 采集与设备」核对。",
        1 => "图片文字识别组件（OCR）初始化失败，请在「设置 → 采集与设备」核对。",
        2 => "麦克风采集异常中断，请检查麦克风设备连接与系统录音权限。",
        3 => "音频转写处理出现失败，请在「设置 → 采集与设备」核对语音组件。",
        4 => "工作理解 / 内置模型运行时暂未就绪，请在「设置 → 模型与对话」核对。",
        5 => "语义索引组件（Embedding）初始化失败，请在「设置 → 进阶与开发者选项 → 系统维护与迁移」核对。",
        6 => "工作窗口采集异常（窗口失效或本机空间不足），请检查窗口采集设置。",
        7 => "工作窗口文字识别处理出现失败，请在「设置 → 采集与设备」核对 OCR 组件。",
        _ => "相关组件状态异常，请在设置中核对。",
    }
}

pub(crate) struct NoticeHealth {
    stop: AtomicBool,
    startup_complete: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}
impl NoticeHealth {
    pub fn mark_startup_complete(&self) {
        self.startup_complete.store(true, Ordering::Release);
    }
    pub fn start(
        services: HealthServices,
        center: SharedCenter,
    ) -> Result<Arc<Self>, memoweave_desktop::UiError> {
        let owner = Arc::new(Self {
            stop: AtomicBool::new(false),
            startup_complete: AtomicBool::new(false),
            thread: Mutex::new(None),
        });
        let weak = Arc::downgrade(&owner);
        let started_at = std::time::Instant::now();
        let handle = std::thread::Builder::new().name("component-health-notices".into()).spawn(move || {
            let mut faults = BTreeMap::new();
            let mut streams = BTreeMap::<RunId, Arc<Producer>>::new();
            loop {
                let Some(owner) = weak.upgrade() else { break };
                if owner.stop.load(Ordering::Acquire) { break }
                let Some(profile) = services.profile.upgrade() else { break };
                let memory = profile.memory_allowed(Stage::QueryDisplay);
                let mut current_faults = BTreeMap::new();
                let mut live = BTreeSet::new();
                if let Some(imports) = services.imports.upgrade() {
                    if imports.speech.state().is_ok_and(|s| s == "failed") { current_faults.insert(0, Title::ModelUnavailable); }
                    if imports.image_text_state().is_ok_and(|s| s == "failed") { current_faults.insert(1, Title::ModelUnavailable); }
                    let speech_ready = imports.speech.state().is_ok_and(|s| s == "ready");
                    if let Some(audio) = services.audio.upgrade() && let Ok(rows) = audio.notice_states() {
                        for row in rows {
                            if row.capture_fault { current_faults.insert(2, Title::CaptureFailed); }
                            if row.failures > 0 && row.active && !row.user_or_policy_stopped && !row.stopping { current_faults.insert(3, Title::ModelUnavailable); }
                            if row.active && row.stored > 0 {
                                live.insert(row.task);
                                if let std::collections::btree_map::Entry::Vacant(slot) = streams.entry(row.task)
                                    && let Ok(notice) = Producer::begin(center.clone(), row.task, Category::Transcription, Title::Transcribing, Some(Action::OpenSettings))
                                { slot.insert(notice); }
                                let state = if row.stopping || !memory { State::Cancelling } else if speech_ready { State::Running } else { State::WaitingInput };
                                if let Some(notice) = streams.get(&row.task) { let _ = notice.report(state, Some(Action::OpenSettings)); }
                            } else if let Some(notice) = streams.remove(&row.task) {
                                if row.user_or_policy_stopped || !memory {
                                    let _ = notice.report(State::Cancelled, None);
                                    if let Ok(mut c) = center.lock() { let _ = c.acknowledge(row.task, true); }
                                } else {
                                    let state = if row.stopping { State::Cancelled } else if row.failures > 0 || !speech_ready { State::PartialFailure } else { State::Completed };
                                    let _ = notice.report(state, Some(Action::OpenSettings));
                                }
                            }
                        }
                    }
                }
                streams.retain(|task, notice| {
                    if live.contains(task) {
                        true
                    } else {
                        let _ = notice.report(State::Cancelled, None);
                        if let Ok(mut c) = center.lock() { let _ = c.acknowledge(*task, true); }
                        false
                    }
                });
                let startup_ready = owner.startup_complete.load(Ordering::Acquire)
                    || started_at.elapsed() >= Duration::from_secs(5);
                if startup_ready
                    && let Some(work) = services.work.upgrade()
                    && matches!(work.status(), Ok(DesktopView::WorkUnderstandingStatus { model_state, .. }) if model_state == "failed")
                { current_faults.insert(4, Title::ModelUnavailable); }
                if let Some(semantic) = services.semantic.upgrade()
                    && matches!(semantic.status(), Ok(DesktopView::SemanticStatus { model_state, .. }) if model_state == "failed")
                { current_faults.insert(5, Title::ModelUnavailable); }
                if let Some(screen) = services.screen.upgrade()
                    && !screen.is_auto_stopped_or_idle()
                    && let Ok(DesktopView::ScreenCaptureStatus { input: Some(input), .. }) = screen.status()
                {
                    if input.state == "storage_blocked" || input.state == "unavailable" { current_faults.insert(6, Title::CaptureFailed); }
                    if input.processing_failures > 0 && !input.input_stopped { current_faults.insert(7, Title::ModelUnavailable); }
                }
                if let Ok(mut c) = center.lock() {
                    for key in 0u8..=7 {
                        if !current_faults.contains_key(&key) {
                            let _ = c.dismiss_resolved(stable_fault_id(key));
                        }
                    }
                }
                for (key, title) in &current_faults {
                    if !faults.contains_key(key) && let Ok(notice) = Producer::begin_with_detail(center.clone(), stable_fault_id(*key), Category::System, *title, Some(Action::OpenSettings), Some(fault_detail(*key))) {
                        let _ = notice.report(State::Failed, Some(Action::OpenSettings));
                    }
                }
                faults = current_faults;
                drop(profile);
                drop(owner);
                // Short slices allow shutdown to join promptly, without keeping
                // a source/profile owner alive during the sampling interval.
                for _ in 0..10 {
                    if weak.upgrade().is_none_or(|o| o.stop.load(Ordering::Acquire)) { return }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }).map_err(|_| memoweave_desktop::error("notice_monitor_unavailable", "组件状态暂不可用。"))?;
        *owner.thread.lock().map_err(|_| {
            memoweave_desktop::error("notice_monitor_unavailable", "组件状态暂不可用。")
        })? = Some(handle);
        Ok(owner)
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut thread) = self.thread.lock()
            && let Some(thread) = thread.take()
        {
            let _ = thread.join();
        }
    }
}
