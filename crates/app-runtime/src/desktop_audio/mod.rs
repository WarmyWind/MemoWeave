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
#[path = "../desktop_audio_meeting.rs"]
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

mod capture_loop;
mod control;
mod proactive;
#[allow(unused_imports)]
pub(crate) use proactive::classify_mic_self_check;

#[cfg(test)]
#[path = "tests.rs"]
mod audio_telemetry_tests;
