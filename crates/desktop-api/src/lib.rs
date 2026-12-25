//! UI owns view state only. OPS supplies the actual Core adapter.
use memoweave_domain::*;
use serde::{Deserialize, Serialize};
mod actions;
mod backup_dist;
mod builtin_types;
mod capabilities;
mod dispatch;
mod ergonomics;
mod kb;
mod perception;
mod primary_migration;
mod reports;
mod view_types;
mod views;
mod workspace;
pub use actions::*;
pub use backup_dist::*;
pub use builtin_types::*;
pub use capabilities::*;
pub use dispatch::*;
pub use ergonomics::*;
pub use kb::*;
pub use perception::*;
pub use memoweave_model_gateway;
pub use primary_migration::*;
pub use reports::*;
pub use view_types::*;
pub use views::*;
pub use workspace::*;

pub fn valid_owner_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 80 && !name.chars().any(char::is_control)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopVoiceProfile {
    pub revision: RevisionRef,
    pub person: String,
}
#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[error("{code}")]
pub struct UiError {
    pub code: String,
    pub message: String,
}
pub fn error(code: &str, message: &str) -> UiError {
    UiError {
        code: code.into(),
        message: message.into(),
    }
}
pub trait DesktopCore: Send + Sync {
    /// Native host callback only; cannot be supplied through WebView/model IPC.
    fn native_notification_foreground(&self,_callback:std::sync::Arc<dyn Fn()+Send+Sync>){}
    /// Native host callback for background agent state changes (e.g. cold-start restore).
    fn native_agent_state_changed(&self,_callback:std::sync::Arc<dyn Fn()+Send+Sync>){}
    /// Native host callback for background capture/control state changes (e.g. phone receipts).
    fn native_control_state_changed(&self,_callback:std::sync::Arc<dyn Fn()+Send+Sync>){}
    /// Native host callback for real-time chat token streaming events.
    fn native_chat_stream_event(&self,_callback:std::sync::Arc<dyn Fn(serde_json::Value)+Send+Sync>){}
    /// Native host callback for mobile-originated UI control commands (e.g. theme sync).
    fn native_mobile_command(&self,_callback:std::sync::Arc<dyn Fn(serde_json::Value)+Send+Sync>){}
    /// Native host callback for emitting specific UI state topics (e.g. `["data", "notifications"]`).
    fn native_topics_changed(&self,_callback:std::sync::Arc<dyn Fn(&'static [&'static str])+Send+Sync>){}
    /// Native host callback for AI-initiated workspace navigation events (`memoweave-workspace-navigate`).
    fn native_workspace_navigate(&self,_callback:std::sync::Arc<dyn Fn(serde_json::Value)+Send+Sync>){}
    /// Native host callback for throttled live audio level meter telemetry (`memoweave-audio-level`).
    fn native_audio_level(&self,_callback:std::sync::Arc<dyn Fn(serde_json::Value)+Send+Sync>){}
    /// Native host callback for real-time audio persistence & knowledge filing activity (`memoweave-audio-activity`).
    fn native_audio_activity(&self,_callback:std::sync::Arc<dyn Fn(serde_json::Value)+Send+Sync>){}
    /// Native host callback for real-time Deep Knowledge Weaving progress updates (`memoweave-kb-weave-progress`).
    fn native_kb_weave_progress(&self,_callback:std::sync::Arc<dyn Fn(serde_json::Value)+Send+Sync>){}
    /// Native host callback invoked when global shortcut ergonomics settings are updated.
    fn native_shortcuts_changed(&self,_callback:std::sync::Arc<dyn Fn(SystemErgonomicsSettings)->Vec<String>+Send+Sync>){}
    fn native_perception_paused(&self) -> bool { false }
    fn native_window_work_active(&self) -> bool { false }
    fn native_window_close_behavior(&self) -> WindowCloseBehavior { WindowCloseBehavior::Ask }
    fn native_set_window_close_behavior(&self, _behavior: WindowCloseBehavior) -> Result<(), UiError> { Ok(()) }
    fn native_stop_before_exit(&self) -> Result<(), UiError> { Ok(()) }
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError>;
    /// Trusted native host only. This method has no IPC/path deserializer.
    fn native_file_drop(&self,_paths:&[std::path::PathBuf])->Result<(),UiError>{Err(error("native_drop_unavailable","文件拖入暂不可用，请使用添加资料。"))}
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct NativeDropSnapshot {pub revision:u64,pub selections:Vec<ImportSelection>,pub error:Option<String>}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskReviewChoice {
    Confirm,
    Dismiss,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskControl {
    Snooze15Minutes,
    Start,
    Complete,
    Cancel,
    Reopen,
    Accept,
    Decline,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkTaskView {
    pub id: EntityId,
    pub revision: RevisionRef,
    pub title: String,
    pub state: String,
    pub acceptance: String,
    pub due_original: Option<String>,
    pub due_display: String,
    pub due_confirmed: bool,
    pub requirements: Vec<String>,
    #[serde(default)]
    pub snoozed_until:Option<TimeMark>,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemReminderStatus {
    pub revision:u64,
    pub enabled:bool,
    pub permission:String,
    pub registration_ready:bool,
    pub unread:u32,
    pub omitted:u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemReminderItem {
    pub token:RunId,
    pub state:String,
    pub scheduled_at:Option<TimeMark>,
    pub date_only:bool,
    pub outcome_unknown:bool,
    pub task_id:Option<EntityId>,
    pub title:Option<String>,
    pub read:bool,
    pub action:String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewCandidateView {
    pub id: EntityId,
    pub title: String,
    pub source_label: String,
    pub due_original: Option<String>,
    pub can_confirm: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkObservationItem {
    pub id: EntityId,
    pub label: String,
    pub time_label: String,
    pub units: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkObservationUnit {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub label: String,
    pub text: String,
    pub time_label: String,
    pub original_available: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenWindowOption {
    pub id: RunId,
    pub label: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenCaptureState {
    pub label: String,
    pub state: String,
    pub frames: u64,
    pub stored_frames: u64,
    pub parsed_frames: u64,
    pub processing_failures: u64,
    pub input_stopped: bool,
    pub cleanup_pending: bool,
    pub last_source: Option<SourceRef>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AudioInputKind {
    Microphone,
    Computer,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioInputOption {
    pub id: RunId,
    pub label: String,
    pub input: AudioInputKind,
    pub default: bool,
    #[serde(default)]
    pub isolated_voice_available: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioStopOutcome {
    Stopped,
    StreamInvalidated,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioStopReceipt {
    pub stream_id: StreamId,
    pub stopped_at: chrono::DateTime<chrono::Utc>,
    pub last_captured_sequence: u64,
    pub last_submitted_sequence: u64,
    pub outcome: AudioStopOutcome,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioCaptureState {
    pub input: AudioInputKind,
    pub label: String,
    pub state: String,
    pub frames: u64,
    pub stored_chunks: u64,
    pub recognized_units: u64,
    pub processing_failures: u64,
    #[serde(default)]
    pub voice_matching: bool,
    #[serde(default)]
    pub proactive: bool,
    #[serde(default)]
    pub vad_speech_active: bool,
    pub input_stopped: bool,
    pub cleanup_pending: bool,
    pub last_captured_sequence: Option<u64>,
    pub gap_intervals: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_receipt: Option<AudioStopReceipt>,
}
