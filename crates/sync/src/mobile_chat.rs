//! Authenticated companion chat relay, mobile draft handoff sync, and desktop work task view.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MOBILE_CHAT_FEATURE: &str = "mobile-chat-v1";
pub const MAX_MOBILE_DRAFTS: usize = 64;
pub const MAX_MOBILE_TASKS: usize = 64;
pub const MAX_MOBILE_SESSIONS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileDraftItem {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_date: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileChatSessionSummary {
    pub id: String,
    pub title: String,
    pub backend: String,
    pub turn_count: u32,
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileTaskItem {
    pub id: String,
    pub title: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_display: Option<String>,
    #[serde(default)]
    pub is_candidate: bool,
}

pub fn valid_mobile_drafts(drafts: &[MobileDraftItem]) -> bool {
    drafts.len() <= MAX_MOBILE_DRAFTS
        && drafts.iter().all(|d| {
            !d.id.trim().is_empty()
                && d.id.len() <= 128
                && !d.text.trim().is_empty()
                && d.text.len() <= 16_384
                && d.reference_date.as_ref().is_none_or(|s| s.len() <= 32)
                && !d.updated_at.trim().is_empty()
                && d.updated_at.len() <= 64
        })
}

pub fn valid_mobile_sessions(sessions: &[MobileChatSessionSummary]) -> bool {
    sessions.len() <= MAX_MOBILE_SESSIONS
        && sessions.iter().all(|s| {
            !s.id.trim().is_empty()
                && s.id.len() <= 128
                && s.title.len() <= 256
                && s.backend.len() <= 64
                && s.preview.as_ref().is_none_or(|p| p.len() <= 512)
        })
}

pub fn valid_mobile_tasks(tasks: &[MobileTaskItem]) -> bool {
    tasks.len() <= MAX_MOBILE_TASKS
        && tasks.iter().all(|t| {
            !t.id.trim().is_empty()
                && t.id.len() <= 128
                && !t.title.trim().is_empty()
                && t.title.len() <= 512
                && !t.state.trim().is_empty()
                && t.state.len() <= 64
                && t.due_display.as_ref().is_none_or(|d| d.len() <= 128)
        })
}
