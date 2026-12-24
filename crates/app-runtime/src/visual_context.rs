//! Track 23A: Opt-in ephemeral per-turn multimodal image/keyframe materialization with RAII Drop cleanup.
use memoweave_domain::{RunId, SourceKind, SourceRef};
use memoweave_ingestion::SourceStore;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_VISUAL_ATTACHMENTS: usize = 3;
pub const MAX_VISUAL_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_OCR_EXCERPT_CHARS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualAttachment {
    pub source_id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
    pub mime_type: String,
    pub path: String,
    pub ocr_excerpt: String,
}

pub fn is_visual_source_kind(kind: &SourceKind) -> bool {
    matches!(kind, SourceKind::Screen | SourceKind::ImportedImage)
}

/// Validates PNG, JPEG, or WebP magic headers and enforces `1..=4 MiB` byte cap.
pub fn detect_image_mime_and_ext(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.is_empty() || bytes.len() > MAX_VISUAL_IMAGE_BYTES {
        return None;
    }
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(("image/png", "png"));
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("image/jpeg", "jpg"));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    None
}

pub struct TurnVisualsDir {
    dir: PathBuf,
    created: bool,
    attachments: Vec<VisualAttachment>,
}

impl TurnVisualsDir {
    pub fn new(profile_dir: &Path, run_id: RunId) -> Self {
        Self {
            dir: profile_dir.join(".turn-visuals").join(run_id.to_string()),
            created: false,
            attachments: Vec::new(),
        }
    }

    pub fn dir_path(&self) -> &Path {
        &self.dir
    }

    pub fn attachments(&self) -> &[VisualAttachment] {
        &self.attachments
    }

    pub fn remaining_slots(&self) -> usize {
        MAX_VISUAL_ATTACHMENTS.saturating_sub(self.attachments.len())
    }

    pub fn materialize_image(
        &mut self,
        source_id: &str,
        label: &str,
        recorded_at: Option<String>,
        ocr_excerpt: &str,
        bytes: &[u8],
    ) -> Option<VisualAttachment> {
        if let Some(existing) = self.attachments.iter().find(|a| a.source_id == source_id) {
            return Some(existing.clone());
        }
        if self.attachments.len() >= MAX_VISUAL_ATTACHMENTS {
            return None;
        }
        let (mime, ext) = detect_image_mime_and_ext(bytes)?;
        if !self.created {
            std::fs::create_dir_all(&self.dir).ok()?;
            self.created = true;
        }
        let idx = self.attachments.len() + 1;
        let file_path = self.dir.join(format!("img-{idx:02}.{ext}"));
        std::fs::write(&file_path, bytes).ok()?;
        let abs_path = file_path.canonicalize().unwrap_or(file_path);
        let att = VisualAttachment {
            source_id: source_id.to_owned(),
            label: label.trim().chars().take(160).collect(),
            recorded_at,
            mime_type: mime.to_owned(),
            path: abs_path.to_string_lossy().into_owned(),
            ocr_excerpt: ocr_excerpt.trim().chars().take(MAX_OCR_EXCERPT_CHARS).collect(),
        };
        self.attachments.push(att.clone());
        Some(att)
    }
}

impl Drop for TurnVisualsDir {
    fn drop(&mut self) {
        if self.created || self.dir.exists() {
            let _ = std::fs::remove_dir_all(&self.dir);
            if let Some(parent) = self.dir.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        }
    }
}

pub fn read_visual_source_bytes(
    sources: &SourceStore,
    source: &SourceRef,
    scope: &UseScope,
) -> Option<Vec<u8>> {
    let bytes = sources
        .display_image_bytes(source, scope)
        .ok()
        .or_else(|| sources.display_raw_bytes(source, scope).ok())?;
    detect_image_mime_and_ext(&bytes)?;
    Some(bytes)
}

pub fn extract_visual_ocr_excerpt(
    sources: &SourceStore,
    source: &SourceRef,
    scope: &UseScope,
    fallback: Option<&str>,
) -> String {
    if let Some(txt) = fallback.map(str::trim).filter(|s| !s.is_empty()) {
        return txt.chars().take(MAX_OCR_EXCERPT_CHARS).collect();
    }
    if let Ok(view) = sources.view(source, scope) {
        let joined: String = view
            .units
            .iter()
            .map(|u| u.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if !joined.is_empty() {
            return joined.chars().take(MAX_OCR_EXCERPT_CHARS).collect();
        }
    }
    String::new()
}
