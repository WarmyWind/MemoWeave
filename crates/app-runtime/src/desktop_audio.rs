//! Explicit native audio choices, actual WASAPI controls and bounded sink owners.
use crate::{
    desktop_audio_processing::*,
    desktop_capture_admission::CaptureAdmission,
    desktop_import_index::ImportIndexPort,
    desktop_import_speech::ImportSpeech,
    profile::LocalProfile,
    profile_capacity::CapacityError,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_capture_audio_windows::{
    buffer::RawAudioBlock, ingest::CaptureIdentity, lifecycle::*, native::*, pump::clock_anchor,
    resample::BlockResampler, session::SessionGuard, *,
};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::SourceStore;
use memoweave_job_runtime::JobRuntime;
use memoweave_policy::*;
use memoweave_storage::ProtectedDocument;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{RecvTimeoutError, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
#[path = "desktop_audio_meeting.rs"]
mod meeting;
use meeting::MeetingRemoteStream;
fn failed() -> UiError {
    error(
        "audio_input_unavailable",
        "音频输入尚未就绪或授权已变化，请刷新后重新选择。",
    )
}
/// Content-free producer snapshot for the owned notification monitor.
pub(super) struct AudioNoticeState {
    pub task: RunId,
    pub active: bool,
    pub stopping: bool,
    pub stored: u64,
    pub failures: u64,
    pub capture_fault: bool,
    pub user_or_policy_stopped: bool,
}
fn intent(boot: BootId, source_id: String, version: u64, desired: DesiredState) -> ControlIntent {
    ControlIntent {
        controller_boot: boot,
        operation_id: RunId::new(),
        source_id,
        version,
        desired,
        issued_at_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
    }
}
fn key(input: AudioInputKind) -> u8 {
    match input {
        AudioInputKind::Microphone => 0,
        AudioInputKind::Computer => 1,
    }
}
fn audio_stop_receipt(receipt: CaptureStopReceipt) -> Option<AudioStopReceipt> {
    let outcome = match receipt.native_stop {
        NativeStop::Stopped => AudioStopOutcome::Stopped,
        NativeStop::StreamInvalidated => AudioStopOutcome::StreamInvalidated,
        NativeStop::Unconfirmed => return None,
    };
    Some(AudioStopReceipt {
        stream_id: receipt.stream_id,
        stopped_at: receipt.stopped_at,
        last_captured_sequence: receipt.last_captured_sequence,
        last_submitted_sequence: receipt.last_submitted_sequence,
        outcome,
    })
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProactiveAudioConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub preferred_label: Option<String>,
}
#[derive(Clone)]
struct Choice {
    option: AudioInputOption,
    route: AudioRoute,
    match_voice: bool,
    proactive: bool,
    until: Instant,
}
const EPISODE_ORIGIN_UNSET: u64 = u64::MAX;

struct Running {
    kind: AudioInputKind,
    label: String,
    resource: Resource,
    perception: GrantId,
    version: u64,
    control: CaptureLifecycle,
    capture_stop: Arc<AtomicBool>,
    cancel_processing: Arc<AtomicBool>,
    sink: Option<JoinHandle<()>>,
    progress: Arc<AudioProgress>,
    choice: Choice,
    desired: DesiredState,
    user_or_policy_stopped: bool,
    started_at: Instant,
    /// For proactive standby streams, tracks the offset (ms since `started_at`) where
    /// the current active speech episode began so bookmarks record episode-relative time
    /// instead of multi-hour standby uptime.
    speech_episode_origin_ms: Arc<AtomicU64>,
    last_speech_offset_ms: Arc<AtomicU64>,
}
#[derive(Clone)]
struct RetainedAudio {
    resource: Resource,
    perception: GrantId,
    version: u64,
    progress: Arc<AudioProgress>,
}
struct AudioStopSignal {
    capture_stop: Arc<AtomicBool>,
    cancel_processing: Arc<AtomicBool>,
    progress: Option<Arc<AudioProgress>>,
}
pub(crate) struct DesktopAudio {
    profile: Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    speech: Arc<ImportSpeech>,
    index: ImportIndexPort,
    works: Arc<RootWorkRegistry>,
    admission: Arc<CaptureAdmission>,
    observations: Arc<crate::desktop_observations::NativeObservations>,
    speaker_voice: OnceLock<Arc<crate::speaker_voice::SpeakerVoice>>,
    perception: OnceLock<Arc<crate::perception_policy::PerceptionStore>>,
    coalescer: OnceLock<Arc<crate::perception_coalescer::PerceptionCoalescer>>,
    schedule_allowed: Arc<AtomicBool>,
    jobs: Arc<JobRuntime>,
    session: Option<SessionGuard>,
    boot: BootId,
    generation: Arc<AtomicU64>,
    choices: Mutex<BTreeMap<RunId, Choice>>,
    running: Mutex<BTreeMap<u8, Running>>,
    /// Lightweight leaf-locked registry of active audio stop/cancel atomic flags;
    /// never held across I/O, SQLite, or WASAPI calls so `restrict()` is always non-blocking.
    stop_signals: Mutex<Vec<AudioStopSignal>>,
    serial: Mutex<()>,
    proactive_doc: Option<ProtectedDocument>,
    proactive_config: Mutex<ProactiveAudioConfig>,
    proactive_disarmed_session: AtomicBool,
    dual_track_tracker: Mutex<crate::meeting_dual_track::DualTrackTracker>,
    dual_track_status: Arc<Mutex<MeetingDualTrackStatus>>,
    echo_suppressor: Arc<crate::meeting_echo_suppress::MeetingEchoSuppressor>,
    meeting_recorder: Arc<crate::system_ergonomics::MeetingSessionRecorder>,
    meeting_remote: Mutex<Option<MeetingRemoteStream>>,
    live_level: Arc<Mutex<AudioLiveLevel>>,
    live_noise_floor_db: Arc<AtomicU32>,
    level_callback: Arc<Mutex<Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>>>,
    activity: Arc<AudioActivityTracker>,
}
impl DesktopAudio {
    #[cfg(test)]
    pub(crate) fn observation_owner(&self) -> &crate::desktop_observations::NativeObservations {
        &self.observations
    }

    pub fn new(
        profile: Arc<LocalProfile>,
        sources: Arc<SourceStore>,
        speech: Arc<ImportSpeech>,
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
        let proactive_doc = profile
            .protected_document("proactive-audio.aead", "WAC-proactive-audio-v1")
            .ok();
        let initial_proactive = proactive_doc
            .as_ref()
            .and_then(|doc| doc.read().ok().flatten())
            .and_then(|raw| serde_json::from_slice::<ProactiveAudioConfig>(&raw).ok())
            .unwrap_or_default();
        Ok(Arc::new(Self {
            profile,
            sources,
            speech,
            index,
            works,
            admission,
            observations,
            speaker_voice: OnceLock::new(),
            perception: OnceLock::new(),
            coalescer: OnceLock::new(),
            schedule_allowed: Arc::new(AtomicBool::new(true)),
            jobs,
            session: SessionGuard::start().ok(),
            boot: BootId::new(),
            generation: Arc::new(AtomicU64::new(1)),
            choices: Mutex::new(BTreeMap::new()),
            running: Mutex::new(BTreeMap::new()),
            stop_signals: Mutex::new(Vec::new()),
            serial: Mutex::new(()),
            proactive_doc,
            proactive_config: Mutex::new(initial_proactive),
            proactive_disarmed_session: AtomicBool::new(false),
            dual_track_tracker: Mutex::new(crate::meeting_dual_track::DualTrackTracker::default()),
            dual_track_status: Arc::new(Mutex::new(MeetingDualTrackStatus::default())),
            echo_suppressor: Arc::new(crate::meeting_echo_suppress::MeetingEchoSuppressor::new()),
            meeting_recorder: Arc::new(crate::system_ergonomics::MeetingSessionRecorder::default()),
            meeting_remote: Mutex::new(None),
            live_level: Arc::new(Mutex::new(AudioLiveLevel::default())),
            live_noise_floor_db: Arc::new(AtomicU32::new((-96.0_f32).to_bits())),
            level_callback: Arc::new(Mutex::new(None)),
            activity: AudioActivityTracker::new(),
        }))
    }
    pub(crate) fn activity_tracker(&self) -> Arc<AudioActivityTracker> {
        self.activity.clone()
    }
    pub(crate) fn set_activity_callback(
        &self,
        callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>,
    ) {
        self.activity.set_activity_callback(callback);
    }
    pub(crate) fn set_topics_callback(
        &self,
        callback: Arc<dyn Fn(&'static [&'static str]) + Send + Sync>,
    ) {
        self.activity.set_topics_callback(callback);
    }
    fn save_proactive_config(&self, config: &ProactiveAudioConfig) {
        if let Ok(mut guard) = self.proactive_config.lock() {
            *guard = config.clone();
        }
        if let Some(doc) = &self.proactive_doc
            && let Ok(bytes) = serde_json::to_vec(config)
        {
            let _ = doc.write(&bytes);
        }
    }
    pub(crate) fn proactive_config(&self) -> ProactiveAudioConfig {
        self.proactive_config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }
    pub(crate) fn disarm_proactive(&self) {
        self.proactive_disarmed_session.store(true, Ordering::Release);
        let mut cfg = self.proactive_config();
        if cfg.enabled {
            cfg.enabled = false;
            self.save_proactive_config(&cfg);
        }
    }
    fn resolve_proactive_choice(&self, preferred: Option<&str>) -> Result<Option<Choice>, UiError> {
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
    /// Automatically arms Proactive Audio Perception on cold start / readiness when enabled.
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
        let already_active_or_paused = self.running.lock().ok().is_some_and(|mut rows| {
            rows.get_mut(&key(AudioInputKind::Microphone)).is_some_and(|r| {
                let obs = r.control.poll();
                !obs.input_stopped || r.desired == DesiredState::Paused
            })
        });
        if already_active_or_paused {
            return;
        }
        let Ok(Some(choice)) = self.resolve_proactive_choice(cfg.preferred_label.as_deref()) else {
            return;
        };
        if cfg.preferred_label.is_none() {
            cfg.preferred_label = Some(choice.option.label.clone());
            self.save_proactive_config(&cfg);
        }
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return;
        };
        let _ = self.start_choice(choice, stamp.epochs.policy, None);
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
    fn current_sensitivity(&self) -> String {
        self.perception
            .get()
            .map(|p| p.policy().audio_sensitivity)
            .unwrap_or_else(default_audio_sensitivity)
    }
    fn emit_idle_level_if_inactive(&self) {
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
    fn option(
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
    fn start_choice(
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
    fn emit_idle_level_nonblocking(&self) {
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
    fn stop_internal(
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
    pub(super) fn notice_states(&self) -> Result<Vec<AudioNoticeState>, UiError> {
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
impl Drop for DesktopAudio {
    fn drop(&mut self) {
        self.restrict();
        self.detach_meeting_remote(true);
        if let Ok(mut running) = self.running.lock() {
            for r in running.values_mut() {
                if let Some(worker) = r.sink.take() {
                    let _ = worker.join();
                }
            }
        }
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

#[cfg(test)]
mod audio_telemetry_tests {
    use super::*;
    use crate::perception_coalescer::{
        AdaptiveNoiseFloor, SensitivityThresholds, rms_to_dbfs,
    };

    #[test]
    fn adaptive_noise_floor_and_three_sensitivity_presets_behave_deterministically() {
        let quiet = SensitivityThresholds::for_preset("quiet_study");
        let balanced = SensitivityThresholds::for_preset("balanced");
        let noisy = SensitivityThresholds::for_preset("noisy_office");
        assert_eq!(quiet.min_voiced_ms, 650);
        assert_eq!(quiet.min_clip_ms, 1_100);
        assert!((quiet.abs_min_rms - 0.007).abs() < 1e-6);
        assert!((quiet.snr_multiplier - 2.2).abs() < 1e-6);

        assert_eq!(balanced.min_voiced_ms, 900);
        assert_eq!(balanced.min_clip_ms, 1_400);
        assert!((balanced.abs_min_rms - 0.012).abs() < 1e-6);
        assert!((balanced.snr_multiplier - 2.8).abs() < 1e-6);

        assert_eq!(noisy.min_voiced_ms, 1_100);
        assert_eq!(noisy.min_clip_ms, 1_600);
        assert!((noisy.abs_min_rms - 0.020).abs() < 1e-6);
        assert!((noisy.snr_multiplier - 3.5).abs() < 1e-6);

        // Unknown preset falls back cleanly to balanced.
        assert_eq!(SensitivityThresholds::for_preset("unknown"), balanced);

        // dBFS conversion helper bounds
        assert!((rms_to_dbfs(0.0) - (-96.0)).abs() < 1e-3);
        assert!((rms_to_dbfs(1.0) - 0.0).abs() < 1e-3);
        assert!((rms_to_dbfs(0.1) - (-20.0)).abs() < 0.05);

        // Rolling 64-block window & 10th percentile floor estimation
        let mut floor = AdaptiveNoiseFloor::default();
        for i in 0..80 {
            let sample = if i % 8 == 0 { 0.010 } else { 0.018 };
            floor.push_background_rms(sample);
        }
        assert_eq!(floor.sample_count(), 64);
        // 10th percentile of 8 quiet blocks (0.010) + 56 louder blocks (0.018) = 0.010
        assert!((floor.floor_rms() - 0.010).abs() < 1e-4);
        assert!(floor.noise_floor_db() > -41.0 && floor.noise_floor_db() < -39.0);

        // Adaptive threshold rises with floor and caps at 0.08
        assert!((floor.effective_rms_threshold("quiet_study") - 0.022).abs() < 1e-4);
        assert!((floor.effective_rms_threshold("balanced") - 0.028).abs() < 1e-4);
        assert!((floor.effective_rms_threshold("noisy_office") - 0.035).abs() < 1e-4);

        let mut loud_floor = AdaptiveNoiseFloor::default();
        for _ in 0..20 {
            loud_floor.push_background_rms(0.05);
        }
        assert!((loud_floor.effective_rms_threshold("noisy_office") - 0.08).abs() < 1e-5);

        // Clip gating respects both preset duration and adaptive RMS
        assert!(floor.should_reject_clip("balanced", 1_200, 0.05));
        assert!(!floor.should_reject_clip("quiet_study", 1_200, 0.05));
        assert!(floor.should_reject_clip("noisy_office", 2_000, 0.025));
        assert!(!floor.should_reject_clip("noisy_office", 2_000, 0.05));
    }

    #[test]
    fn mic_self_check_verdict_classification_covers_all_conditions() {
        let healthy = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.25,
            0.05,
            0.004,
            0,
            96000,
        );
        assert_eq!(healthy.verdict, "healthy");
        assert!(healthy.signal_detected);
        assert!(!healthy.clipping);

        let quiet = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.012,
            0.004,
            0.001,
            0,
            96000,
        );
        assert_eq!(quiet.verdict, "too_quiet");
        assert!(quiet.signal_detected);

        let muted = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.0002,
            0.0001,
            0.0001,
            0,
            96000,
        );
        assert_eq!(muted.verdict, "muted_or_silent");
        assert!(!muted.signal_detected);

        let clip = classify_mic_self_check(
            Some("USB Mic".into()),
            48000,
            0.995,
            0.40,
            0.01,
            32,
            96000,
        );
        assert_eq!(clip.verdict, "clipping");
        assert!(clip.clipping);
    }

    #[test]
    fn audio_restrict_flips_atomic_stop_flags_while_running_locked_and_never_blocks_on_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let audio = root.audio_for_test().clone();

        // Seed an active meeting remote perception grant & synthetic MeetingRemoteStream.
        let meeting_grant_id = GrantId::new();
        let meeting_res = Resource {
            channel: Channel::SystemAudio,
            id: format!("meeting-remote:{}", RunId::new()),
        };
        {
            let snap = root.profile().policy().snapshot().unwrap();
            let mut grants = snap.grants;
            grants.push(Grant {
                id: meeting_grant_id,
                permission: Permission::Perception,
                resources: BTreeSet::from([meeting_res.clone()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            root.profile()
                .policy()
                .replace_grants(snap.epochs.policy, grants, "test-meeting-remote-grant")
                .unwrap();
        }
        let remote_stop = Arc::new(AtomicBool::new(false));
        let remote_cancel = Arc::new(AtomicBool::new(false));
        audio.register_stop_signal(&remote_stop, &remote_cancel, None);

        // Also register an active primary capture/processing stop signal pair.
        let capture_stop = Arc::new(AtomicBool::new(false));
        let cancel_processing = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AudioProgress::default());
        progress
            .proactive_phase
            .store(PROACTIVE_PHASE_RECORDING, Ordering::Release);
        audio.register_stop_signal(&capture_stop, &cancel_processing, Some(&progress));
        assert!(audio.has_active_stop_targets());

        // Hold BOTH the SQLite writer lock AND `audio.running` lock BEFORE installing
        // `meeting_remote` so background `perception_watcher` cannot race and revoke
        // `meeting_grant_id` in SQLite before `restrict()` runs!
        let writer = root.profile().storage().module_writer("STO").unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
        let db_holder = std::thread::spawn(move || {
            writer
                .command(
                    &memoweave_storage::CommandSpec {
                        idempotency_key: "test-hold-sto-during-restrict".into(),
                        input_hash: "a".repeat(64),
                        epochs,
                        compare_and_swap: vec![],
                    },
                    || Ok(()),
                    |_| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        Ok(serde_json::json!(true))
                    },
                )
                .unwrap();
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let _running_guard = audio.running.lock().unwrap();
        {
            let control = CaptureLifecycle::new(meeting_res.id.clone(), audio.boot).unwrap();
            *audio.meeting_remote.lock().unwrap() = Some(MeetingRemoteStream {
                process_id: 9999,
                resource: meeting_res,
                perception: meeting_grant_id,
                version: 1,
                control,
                stop: remote_stop.clone(),
                cancel_processing: remote_cancel.clone(),
                grant_revoked: Arc::new(AtomicBool::new(false)),
                sink: None,
            });
        }

        let started = Instant::now();
        let audio_bg = audio.clone();
        let restrict_handle = std::thread::spawn(move || {
            audio_bg.restrict();
        });
        restrict_handle.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "audio.restrict() must never block on self.running or SQLite writer!"
        );

        assert!(capture_stop.load(Ordering::Acquire));
        assert!(cancel_processing.load(Ordering::Acquire));
        assert!(remote_stop.load(Ordering::Acquire));
        assert!(remote_cancel.load(Ordering::Acquire));
        assert_eq!(
            progress.proactive_phase.load(Ordering::Acquire),
            PROACTIVE_PHASE_OFF
        );

        // Snapshot via WAL ReadView BEFORE releasing `db_holder` so the background
        // `perception_watcher` cannot race and detach the synthetic stream before we assert!
        // `meeting_grant_id` must NOT have been revoked during non-blocking restrict().
        let snap_after_restrict = root.profile().policy().snapshot().unwrap();
        let meeting_grant_after_restrict = snap_after_restrict
            .grants
            .iter()
            .find(|g| g.id == meeting_grant_id)
            .expect("meeting grant must still exist after non-blocking restrict()");
        assert!(
            !meeting_grant_after_restrict.revoked,
            "non-blocking restrict() must not perform synchronous SQLite revocation on meeting_grant_id"
        );

        drop(_running_guard);
        release_tx.send(()).unwrap();
        db_holder.join().unwrap();

        // Deferred cleanup in detach_meeting_remote() still revokes the grant cleanly afterward!
        let epoch_before_detach = snap_after_restrict.epochs.policy;
        audio.detach_meeting_remote(false);
        let snap_after_detach = root.profile().policy().snapshot().unwrap();
        assert!(snap_after_detach.epochs.policy > epoch_before_detach);
        assert!(
            snap_after_detach
                .grants
                .iter()
                .find(|g| g.id == meeting_grant_id)
                .map_or(true, |g| g.revoked),
            "detach_meeting_remote() must revoke or prune meeting_grant_id"
        );
    }

    #[test]
    fn graceful_meeting_remote_detach_preserves_grant_during_tail_flush_and_clears_stop_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let audio = root.audio_for_test().clone();

        let meeting_grant_id = GrantId::new();
        let meeting_res = Resource {
            channel: Channel::SystemAudio,
            id: format!("meeting-remote-flush:{}", RunId::new()),
        };
        let epochs_before = {
            let snap = root.profile().policy().snapshot().unwrap();
            let mut grants = snap.grants;
            grants.push(Grant {
                id: meeting_grant_id,
                permission: Permission::Perception,
                resources: BTreeSet::from([meeting_res.clone()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            root.profile()
                .policy()
                .replace_grants(snap.epochs.policy, grants, "test-meeting-remote-flush-grant")
                .unwrap()
        };

        let remote_stop = Arc::new(AtomicBool::new(false));
        let remote_cancel = Arc::new(AtomicBool::new(false));
        let grant_revoked = Arc::new(AtomicBool::new(false));
        audio.register_stop_signal(&remote_stop, &remote_cancel, None);

        let (flushing_tx, flushing_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();

        let worker_profile = root.profile().clone();
        let worker_stop = remote_stop.clone();
        let worker_cancel = remote_cancel.clone();
        let worker_revoked = grant_revoked.clone();
        let worker = std::thread::spawn(move || {
            // Wait until graceful detach flips `worker_stop`, then enter simulated tail ASR flush.
            while !worker_stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                !worker_cancel.load(Ordering::Acquire),
                "graceful detach_meeting_remote(false) must NOT set cancel_processing"
            );
            flushing_tx.send(()).unwrap();
            finish_rx.recv().unwrap();
            // Worker exit mirrors `spawn_meeting_remote_stream`: mark stop + cancel and revoke grant.
            worker_stop.store(true, Ordering::Release);
            worker_cancel.store(true, Ordering::Release);
            super::meeting::revoke_meeting_perception_grant(
                &worker_profile,
                meeting_grant_id,
                &worker_revoked,
            );
            done_tx.send(()).unwrap();
        });

        {
            let control = CaptureLifecycle::new(meeting_res.id.clone(), audio.boot).unwrap();
            *audio.meeting_remote.lock().unwrap() = Some(MeetingRemoteStream {
                process_id: 9998,
                resource: meeting_res,
                perception: meeting_grant_id,
                version: 1,
                control,
                stop: remote_stop.clone(),
                cancel_processing: remote_cancel.clone(),
                grant_revoked: grant_revoked.clone(),
                sink: Some(worker),
            });
        }

        // Trigger graceful detach while worker flushes its tail.
        let stamp_before = root.profile().policy().cache_stamp().unwrap();
        audio.detach_meeting_remote(false);
        flushing_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker must enter graceful tail flush");

        // 1. During in-flight tail flush, policy epoch & grant MUST stay intact (no premature revocation)
        //    and `has_active_stop_targets()` MUST remain true so Emergency Stop still sees the worker.
        assert!(
            root.profile()
                .policy()
                .cache_is_current(&stamp_before),
            "detach_meeting_remote(false) must NOT bump policy_epoch while remote tail flush is active"
        );
        assert!(
            audio.has_active_stop_targets(),
            "active graceful tail flush worker must remain visible to has_active_stop_targets()"
        );

        // 2. Allow graceful flush to finish and worker to exit cleanly.
        finish_tx.send(()).unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker must finish flush and revoke grant");
        // Drop local test clones so only `stop_signals` holds references, matching real runtime.
        drop(remote_stop);
        drop(remote_cancel);

        // 3. After graceful exit, grant is revoked AND `has_active_stop_targets()` cleanly returns false.
        let snap_after = root.profile().policy().snapshot().unwrap();
        assert!(snap_after.epochs.policy > epochs_before.policy);
        assert!(
            snap_after
                .grants
                .iter()
                .find(|g| g.id == meeting_grant_id)
                .map_or(true, |g| g.revoked),
            "remote worker exit must revoke meeting_grant_id once tail flush completes"
        );
        assert!(
            !audio.has_active_stop_targets(),
            "has_active_stop_targets() must return false after graceful worker exit"
        );
    }
}
