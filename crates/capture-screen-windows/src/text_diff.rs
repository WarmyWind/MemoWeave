//! Differences describe observations, never authorship, edits or save receipts.
use crate::{PixelRect, VisibleTextOrigin, WindowSession};
use memoweave_domain::{JobId, RevisionRef, SourceRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const PARSER_VERSION: &str = "SCR.visible.v2";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockRole {
    Body,
    Chrome,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TextRegion {
    pub area: PixelRect,
    pub role: BlockRole,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TextBlock {
    pub block_hash: String,
    pub text: String,
    /// Coordinates relative to the exact captured image, without resizing.
    pub quadrilateral: [[f32; 2]; 4],
    pub bounds: PixelRect,
    pub physical_bounds: PixelRect,
    pub origin: VisibleTextOrigin,
    pub role: BlockRole,
    /// Backend score, not a calibrated probability of business correctness.
    pub score: Option<f32>,
}
impl TextBlock {
    pub(crate) fn seal(&mut self) {
        self.block_hash = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&self.text, self.bounds, &self.origin, &self.role))
                    .expect("finite validated block")
            )
        );
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScreenTextDocument {
    pub schema_version: u32,
    pub parser_version: String,
    pub operation_id: JobId,
    pub source: SourceRef,
    /// The input image revision, prior to publishing the new representation.
    pub input_revision: RevisionRef,
    pub image_sha256: String,
    pub window: WindowSession,
    pub viewport: PixelRect,
    pub image_width: u32,
    pub image_height: u32,
    pub parsed_region: PixelRect,
    pub display_scale: Option<f32>,
    pub document_zoom: Option<f32>,
    pub model_identity: Option<String>,
    pub blocks: Vec<TextBlock>,
    pub gaps: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ObservationDifference {
    pub comparable_viewport: bool,
    pub added_block_hashes: Vec<String>,
    pub removed_block_hashes: Vec<String>,
    pub body_changed: bool,
    pub chrome_changed: bool,
    /// A difference alone never establishes editing, authorship or save success.
    pub business_action_proven: bool,
}
pub fn compare_visible(
    before: &ScreenTextDocument,
    after: &ScreenTextDocument,
) -> ObservationDifference {
    let comparable = before.window == after.window
        && before.viewport == after.viewport
        && before.parsed_region == after.parsed_region
        && before.image_width == after.image_width
        && before.image_height == after.image_height
        && before.display_scale == after.display_scale
        && before.document_zoom == after.document_zoom
        && before.parser_version == after.parser_version;
    let a: BTreeSet<_> = before
        .blocks
        .iter()
        .map(|x| x.block_hash.as_str())
        .collect();
    let b: BTreeSet<_> = after.blocks.iter().map(|x| x.block_hash.as_str()).collect();
    let changed: Vec<_> = before
        .blocks
        .iter()
        .filter(|x| !b.contains(x.block_hash.as_str()))
        .chain(
            after
                .blocks
                .iter()
                .filter(|x| !a.contains(x.block_hash.as_str())),
        )
        .collect();
    ObservationDifference {
        comparable_viewport: comparable,
        added_block_hashes: b.difference(&a).map(|x| (*x).to_owned()).collect(),
        removed_block_hashes: a.difference(&b).map(|x| (*x).to_owned()).collect(),
        body_changed: !comparable || changed.iter().any(|x| x.role != BlockRole::Chrome),
        chrome_changed: changed.iter().any(|x| x.role == BlockRole::Chrome),
        business_action_proven: false,
    }
}
