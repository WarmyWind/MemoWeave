//! Native provider, never a model-facing HWND/RuntimeId API.
use memoweave_capture_screen_windows::{PixelRect, WindowSession};
use memoweave_domain::Epochs;
use serde::{Deserialize, Serialize};
#[path = "window_control_client.rs"]
mod client;
pub use client::WindowControlClient;
#[path = "window_control_native.rs"]
mod native;
pub use native::execute_in_helper;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ControlError {
    #[error("window_control_invalid")]
    Invalid,
    #[error("window_control_denied")]
    Denied,
    #[error("window_control_cancelled")]
    Cancelled,
    #[error("window_control_timeout")]
    Timeout,
    #[error("window_control_unavailable")]
    Unavailable,
    #[error("window_action_outcome_unknown_do_not_retry")]
    OutcomeUnknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeControl {
    pub runtime_id: Vec<i32>,
    pub role: i32,
    pub accessible_label: String,
    pub bounds: PixelRect,
    pub actions: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlAction {
    Invoke,
    SetValue { text: String },
    Toggle,
    Select,
    ScrollUp,
    ScrollDown,
}
impl ControlAction {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Invoke => "invoke",
            Self::SetValue { .. } => "set_value",
            Self::Toggle => "toggle",
            Self::Select => "select",
            Self::ScrollUp => "scroll_up",
            Self::ScrollDown => "scroll_down",
        }
    }
    pub fn validate(&self) -> Result<(), ControlError> {
        if let Self::SetValue { text } = self
            && (text.chars().count() > 4096 || text.contains('\0'))
        {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlOperation {
    Inspect,
    Act {
        target: NativeControl,
        action: ControlAction,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlRequest {
    pub schema_version: u32,
    pub window: WindowSession,
    pub epochs: Epochs,
    pub operation: ControlOperation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlResult {
    Controls {
        controls: Vec<NativeControl>,
        gaps: Vec<String>,
        elements_visited: usize,
    },
    Dispatched {
        action: String,
        independently_verified: bool,
        next_observation_required: bool,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlReply {
    pub schema_version: u32,
    pub window: WindowSession,
    pub epochs: Epochs,
    pub viewport: PixelRect,
    pub result: ControlResult,
}
impl NativeControl {
    fn validate(&self, viewport: PixelRect) -> bool {
        !self.runtime_id.is_empty()
            && self.runtime_id.len() <= 32
            && self.accessible_label.chars().count() <= 128
            && self.actions.len() <= 6
            && !self.actions.is_empty()
            && viewport.contains(&self.bounds)
            && self.actions.iter().all(|a| {
                matches!(
                    a.as_str(),
                    "invoke" | "set_value" | "toggle" | "select" | "scroll_up" | "scroll_down"
                )
            })
    }
}
