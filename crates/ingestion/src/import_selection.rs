//! Metadata-only native selection contract. Deserializing it grants no access.
use memoweave_domain::{RunId, TimeMark, Validate, ValidationError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchFileSelection {
    pub id: RunId,
    pub name: String,
    pub bytes: u64,
    pub format: String,
    pub sha256: String,
    /// Filesystem metadata, never silently promoted to business occurrence time.
    pub modified_at: Option<TimeMark>,
    pub aliases: Vec<BatchFileAlias>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchFileAlias {
    pub name: String,
    pub modified_at: Option<TimeMark>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchSelectionIssue {
    pub name: String,
    pub code: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchSelection {
    pub id: RunId,
    pub files: Vec<BatchFileSelection>,
    pub candidate_files: u32,
    pub duplicate_files: u32,
    pub issues: Vec<BatchSelectionIssue>,
    pub truncated: bool,
    pub total_bytes: u64,
    pub expires_in_seconds: u64,
}
fn relative_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 4096
        && !name.starts_with(['\\', '/'])
        && !name.contains(':')
        && !name.chars().any(char::is_control)
        && !name.split(['\\', '/']).any(|s| s == ".." || s == ".")
}
impl Validate for BatchSelection {
    fn validate(&self) -> Result<(), ValidationError> {
        let invalid = || ValidationError::new("batch_selection", "invalid_selection");
        if self.files.len() > 1000
            || self.candidate_files > 1000
            || self.files.len() as u32 > self.candidate_files
            || self.duplicate_files > self.candidate_files - self.files.len() as u32
            || self.issues.len() > 4096
            || self.expires_in_seconds > 600
            || self.total_bytes > 128 << 20
        {
            return Err(invalid());
        }
        let mut ids = BTreeSet::new();
        let mut hashes = BTreeSet::new();
        let mut bytes = 0u64;
        for file in &self.files {
            if !ids.insert(file.id)
                || !relative_name(&file.name)
                || file.bytes == 0
                || file.bytes > 128 << 20
                || file.sha256.len() != 64
                || !file
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || !hashes.insert(&file.sha256)
                || file.aliases.len() > 1000
                || !matches!(
                    file.format.as_str(),
                    "txt"
                        | "markdown"
                        | "docx"
                        | "xlsx"
                        | "pptx"
                        | "pdf"
                        | "wav"
                        | "mp3"
                        | "flac"
                        | "ogg_opus"
                        | "png"
                        | "jpeg"
                )
            {
                return Err(invalid());
            }
            bytes = bytes.checked_add(file.bytes).ok_or_else(invalid)?;
            if let Some(time) = &file.modified_at {
                time.validate()?;
            }
            for alias in &file.aliases {
                if !relative_name(&alias.name) {
                    return Err(invalid());
                }
                if let Some(time) = &alias.modified_at {
                    time.validate()?;
                }
            }
        }
        if bytes != self.total_bytes
            || self
                .issues
                .iter()
                .any(|i| i.name.len() > 4096 || i.code.is_empty() || i.code.len() > 128)
        {
            return Err(invalid());
        }
        Ok(())
    }
}
