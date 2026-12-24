//! Perception policy, schedule, window watchlist, status, and visual keyframe DTOs.
use memoweave_domain::EntityId;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}
fn default_scope() -> String {
    "both".into()
}
fn default_watchlist_mode() -> String {
    "watchlist_only".into()
}
fn default_auto_archive_days() -> u32 {
    30
}
pub fn default_audio_sensitivity() -> String {
    "balanced".into()
}
pub fn default_meeting_apps() -> Vec<String> {
    vec![
        "wemeetapp.exe".into(),
        "feishu.exe".into(),
        "lark.exe".into(),
        "ms-teams.exe".into(),
        "teams.exe".into(),
        "zoom.exe".into(),
        "dingtalk.exe".into(),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerceptionScheduleRule {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// `1 = Monday .. 7 = Sunday` (ISO weekday).
    pub days_of_week: Vec<u8>,
    /// Local wall-clock `"HH:mm"`.
    pub start_hm: String,
    /// Local wall-clock `"HH:mm"`; when `start_hm > end_hm`, wraps past midnight.
    pub end_hm: String,
    /// `"both" | "audio" | "screen"`.
    #[serde(default = "default_scope")]
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowWatchRule {
    pub id: String,
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub process_names: Vec<String>,
    #[serde(default)]
    pub title_include: Vec<String>,
    #[serde(default)]
    pub title_exclude: Vec<String>,
    #[serde(default = "default_true")]
    pub capture_text: bool,
    #[serde(default)]
    pub capture_images: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_project_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerceptionPolicy {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub schedule_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze_until_ms: Option<i64>,
    #[serde(default)]
    pub schedules: Vec<PerceptionScheduleRule>,
    #[serde(default)]
    pub watchlist_enabled: bool,
    /// `"watchlist_only" | "all_except_denied"`.
    #[serde(default = "default_watchlist_mode")]
    pub watchlist_mode: String,
    #[serde(default)]
    pub watchlist: Vec<WindowWatchRule>,
    #[serde(default)]
    pub denied_process_names: Vec<String>,
    #[serde(default)]
    pub denied_title_keywords: Vec<String>,
    #[serde(default = "default_true")]
    pub image_vision_enabled: bool,
    #[serde(default)]
    pub allow_visual_chat_context: bool,
    #[serde(default)]
    pub auto_archive_enabled: bool,
    #[serde(default = "default_auto_archive_days")]
    pub auto_archive_after_days: u32,
    #[serde(default)]
    pub hotwords: Vec<String>,
    #[serde(default = "default_true")]
    pub hotword_correction_enabled: bool,
    #[serde(default = "default_true")]
    pub hotword_use_kb_names: bool,
    #[serde(default = "default_true")]
    pub hotword_fuzzy_pinyin: bool,
    #[serde(default = "default_true")]
    pub auto_meeting_dual_track: bool,
    #[serde(default = "default_meeting_apps")]
    pub meeting_apps: Vec<String>,
    /// `"quiet_study" | "balanced" | "noisy_office"`.
    #[serde(default = "default_audio_sensitivity")]
    pub audio_sensitivity: String,
    #[serde(default)]
    pub hotwords_revision: u64,
    #[serde(default)]
    pub hotwords_updated_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl Default for PerceptionPolicy {
    fn default() -> Self {
        Self {
            revision: 0,
            schedule_enabled: false,
            snooze_until_ms: None,
            schedules: Vec::new(),
            watchlist_enabled: false,
            watchlist_mode: default_watchlist_mode(),
            watchlist: Vec::new(),
            denied_process_names: Vec::new(),
            denied_title_keywords: Vec::new(),
            image_vision_enabled: true,
            allow_visual_chat_context: false,
            auto_archive_enabled: false,
            auto_archive_after_days: default_auto_archive_days(),
            hotwords: Vec::new(),
            hotword_correction_enabled: true,
            hotword_use_kb_names: true,
            hotword_fuzzy_pinyin: true,
            auto_meeting_dual_track: true,
            meeting_apps: default_meeting_apps(),
            audio_sensitivity: default_audio_sensitivity(),
            hotwords_revision: 0,
            hotwords_updated_at_ms: 0,
            updated_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeetingDualTrackStatus {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting_app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_id: Option<u32>,
    #[serde(default)]
    pub local_track_active: bool,
    #[serde(default)]
    pub remote_track_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    #[serde(default)]
    pub echo_suppressed_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerceptionStatus {
    /// `"active" | "sleeping_schedule" | "snoozed" | "paused" | "off"`.
    pub audio_state: String,
    /// `"active" | "waiting_window" | "sleeping_schedule" | "snoozed" | "paused" | "off"`.
    pub screen_state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_schedule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_transition_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_next_transition_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_next_transition_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_active_schedule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_active_schedule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_window_rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_window_rule_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snooze_until_ms: Option<i64>,
    pub vision_ready: bool,
    #[serde(default)]
    pub meeting_dual_track: MeetingDualTrackStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunningWindowInfo {
    pub process_name: String,
    pub title: String,
    pub pid: u32,
    pub is_denied: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowWatchPreset {
    pub id: String,
    pub label: String,
    pub category: String,
    pub process_names: Vec<String>,
    pub capture_text: bool,
    pub capture_images: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoArchiveResult {
    pub archived_count: u32,
    pub archive_bucket: String,
    pub cutoff_days: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventKeyframeData {
    pub event_id: EntityId,
    pub mime_type: String,
    pub data_url: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventImageAnalysisResult {
    pub event_id: EntityId,
    /// `"none" | "pending" | "done" | "skipped_no_vision" | "failed"`.
    pub visual_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordReplacement {
    pub from: String,
    pub to: String,
    pub start_char: usize,
    pub end_char: usize,
    /// `"alias" | "exact_pinyin" | "fuzzy_pinyin" | "ascii_case"`.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordCorrectionPreview {
    pub text: String,
    pub replacements: Vec<HotwordReplacement>,
    pub changed: bool,
    pub kb_term_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordSuggestion {
    pub id: String,
    pub entry: String,
    pub term: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrong_form: Option<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    pub status: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioLiveLevel {
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    pub rms: f32,
    pub db_fs: f32,
    pub noise_floor_db: f32,
    pub vad_active: bool,
    pub clipping: bool,
    pub sensitivity: String,
    pub updated_ms: i64,
}

impl Default for AudioLiveLevel {
    fn default() -> Self {
        Self {
            active: false,
            device_name: None,
            rms: 0.0,
            db_fs: -96.0,
            noise_floor_db: -96.0,
            vad_active: false,
            clipping: false,
            sensitivity: default_audio_sensitivity(),
            updated_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicSelfCheckResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    pub sample_rate: u32,
    pub peak_db: f32,
    pub avg_rms: f32,
    pub noise_floor_db: f32,
    pub signal_detected: bool,
    pub clipping: bool,
    /// `"healthy" | "too_quiet" | "muted_or_silent" | "clipping" | "no_device"`.
    pub verdict: String,
    pub guidance: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioKnowledgeActivity {
    pub id: String,
    pub recorded_at_ms: i64,
    pub duration_ms: u64,
    pub source_label: String,
    /// `"persisted_transcribing" | "filed_project" | "filed_timeline" | "pending_attribution" | "filtered_noise" | "saved_audio_only" | "failed"`.
    pub stage: String,
    pub transcript_excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_entry_id: Option<String>,
    #[serde(default)]
    pub entities_extracted: u32,
    pub detail: String,
}
