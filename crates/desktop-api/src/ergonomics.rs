//! DTOs for Track 12 (Windows Autostart, Global Shortcuts & Post-Meeting Summary Cards).
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

pub fn default_quick_search_shortcut() -> String {
    "Ctrl+Shift+Space".into()
}

pub fn default_toggle_perception_shortcut() -> String {
    "Ctrl+Shift+M".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WindowCloseBehavior {
    #[default]
    Ask,
    MinimizeToTray,
    Exit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemErgonomicsSettings {
    #[serde(default)]
    pub launch_at_login: bool,
    #[serde(default = "default_true")]
    pub shortcuts_enabled: bool,
    #[serde(default = "default_quick_search_shortcut")]
    pub quick_search_shortcut: String,
    #[serde(default = "default_toggle_perception_shortcut")]
    pub toggle_perception_shortcut: String,
    #[serde(default = "default_true")]
    pub post_meeting_summary_enabled: bool,
    #[serde(default)]
    pub close_behavior: WindowCloseBehavior,
}

impl Default for SystemErgonomicsSettings {
    fn default() -> Self {
        Self {
            launch_at_login: false,
            shortcuts_enabled: true,
            quick_search_shortcut: default_quick_search_shortcut(),
            toggle_perception_shortcut: default_toggle_perception_shortcut(),
            post_meeting_summary_enabled: true,
            close_behavior: WindowCloseBehavior::Ask,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostMeetingSummary {
    pub id: String,
    pub meeting_app: String,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub duration_sec: u64,
    pub segment_count: u32,
    #[serde(default)]
    pub speakers: Vec<String>,
    #[serde(default)]
    pub key_points: Vec<String>,
    #[serde(default)]
    pub action_items: Vec<String>,
    #[serde(default)]
    pub refined_by_ai: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialized_entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialized_node_id: Option<String>,
    pub created_at_ms: i64,
    #[serde(default)]
    pub dismissed: bool,
}
