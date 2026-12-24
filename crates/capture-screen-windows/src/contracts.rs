use memoweave_domain::{Epochs, MAX_WIRE_INTEGER, RevisionRef, RunId, SourceRef, TemporalContext};
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WindowSession {
    pub session_id: RunId,
    pub hwnd: u64,
    pub process_id: u32,
    /// FILETIME exceeds JSON's safe-integer range; decimal string on the wire.
    pub process_created_100ns: String,
    /// Opaque per-HWND property; destroyed with the original window instance.
    pub instance_nonce: String,
}
impl WindowSession {
    pub fn validate(&self) -> Result<(), ScreenError> {
        if self.hwnd == 0
            || self.hwnd > MAX_WIRE_INTEGER
            || self.process_id == 0
            || self.process_created_100ns.is_empty()
            || self.process_created_100ns.len() > 20
            || !self
                .process_created_100ns
                .bytes()
                .all(|b| b.is_ascii_digit())
            || self
                .process_created_100ns
                .parse::<u64>()
                .ok()
                .is_none_or(|x| x == 0)
            || self.instance_nonce.len() != 32
            || !self.instance_nonce.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ScreenError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}
impl PixelRect {
    pub fn valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && i64::from(self.left) + i64::from(self.width) <= i64::from(i32::MAX)
            && i64::from(self.top) + i64::from(self.height) <= i64::from(i32::MAX)
    }
    pub fn contains(&self, other: &Self) -> bool {
        self.valid()
            && other.valid()
            && other.left >= self.left
            && other.top >= self.top
            && i64::from(other.left) + i64::from(other.width)
                <= i64::from(self.left) + i64::from(self.width)
            && i64::from(other.top) + i64::from(other.height)
                <= i64::from(self.top) + i64::from(self.height)
    }
    pub fn intersects(&self, other: &Self) -> bool {
        self.valid()
            && other.valid()
            && i64::from(self.left) < i64::from(other.left) + i64::from(other.width)
            && i64::from(other.left) < i64::from(self.left) + i64::from(self.width)
            && i64::from(self.top) < i64::from(other.top) + i64::from(other.height)
            && i64::from(other.top) < i64::from(self.top) + i64::from(self.height)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Foreground,
    Background,
    Minimized,
    Occluded,
    Closed,
    Protected,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VisibleTextOrigin {
    UiaVisibleRange,
    LocalOcr,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VisibleText {
    pub text: String,
    pub bounds: PixelRect,
    pub origin: VisibleTextOrigin,
    pub confidence: Option<f32>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct UiaCandidate {
    pub text: String,
    pub bounds: PixelRect,
    pub provider_says_offscreen: bool,
    pub password: bool,
    pub hidden_attribute: bool,
    pub from_visible_range: bool,
}
/// The native adapter reads text only after these metadata checks. This second
/// filter also protects port consumers from accidentally returning full documents.
pub fn visible_text_only(viewport: PixelRect, values: Vec<UiaCandidate>) -> Vec<VisibleText> {
    values
        .into_iter()
        .filter(|x| {
            !x.provider_says_offscreen
                && !x.password
                && !x.hidden_attribute
                && x.from_visible_range
                && viewport.contains(&x.bounds)
                && !x.text.trim().is_empty()
                && x.text.len() <= 65536
        })
        .map(|x| VisibleText {
            text: x.text,
            bounds: x.bounds,
            origin: VisibleTextOrigin::UiaVisibleRange,
            confidence: None,
        })
        .take(2000)
        .collect()
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScreenObservation {
    pub schema_version: u32,
    pub source: SourceRef,
    pub source_revision: RevisionRef,
    pub window: WindowSession,
    pub time: TemporalContext,
    pub epochs: Epochs,
    pub use_scope: UseScope,
    pub visibility: Visibility,
    pub viewport: Option<PixelRect>,
    pub image_width: u32,
    pub image_height: u32,
    pub visible_text: Vec<VisibleText>,
    /// An observed title/object hint never grants access to an underlying file.
    pub observed_object_title: Option<String>,
    pub gaps: Vec<String>,
}
pub type ScreenGate = Arc<dyn Fn(&WindowSession, &Epochs) -> bool + Send + Sync>;
#[derive(Debug, thiserror::Error)]
pub enum ScreenError {
    #[error("screen contract rejected")]
    Invalid,
    #[error("window session no longer eligible")]
    Revoked,
    #[error("window unavailable: {0:?}")]
    Unavailable(Visibility),
    #[error("native capture failed")]
    Platform,
    #[error("native capture timed out")]
    Timeout,
}
