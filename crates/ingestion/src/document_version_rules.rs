//! Candidate evidence, never an adoption decision or a business-event merger.
use memoweave_domain::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const RULE: &str = "document_versions_unicode_fivegrams_bottom512_v1";
const MAX_CHARACTERS: usize = 32768;
const MAX_GRAMS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilenameVersion {
    pub literal: String,
    pub ordinal: Option<Vec<u32>>,
    /// A filename assertion, not proof of actual adoption.
    pub stated_stage: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameIdentity {
    pub parent: String,
    pub stem: String,
    pub marker: Option<FilenameVersion>,
}
fn separator(c: char) -> bool {
    c.is_whitespace() || "_.-()[]（）【】".contains(c)
}
fn trim_label(value: &str) -> &str {
    value.trim_matches(separator)
}

/// Strip explicit version suffixes only. Years/business IDs remain identity.
pub fn filename_identity(name: &str) -> Option<NameIdentity> {
    if name.is_empty() || name.len() > 4096 || name.chars().any(char::is_control) {
        return None;
    }
    let normalized = name.replace('\\', "/");
    let (parent, file) = normalized
        .rsplit_once('/')
        .unwrap_or(("", normalized.as_str()));
    let mut stem = file;
    if let Some((left, extension)) = file.rsplit_once('.')
        && ["txt", "md", "markdown", "docx", "pdf"]
            .contains(&extension.to_ascii_lowercase().as_str())
    {
        stem = left;
    }
    let original = trim_label(stem);
    let mut remaining = original;
    let mut ordinal = None;
    let mut stage = None;
    for _ in 0..3 {
        let lower = remaining.to_ascii_lowercase();
        let mut removed = false;
        for suffix in [
            "最终版",
            "最终稿",
            "终稿",
            "草稿",
            "修订稿",
            "final",
            "draft",
        ] {
            if lower.ends_with(suffix) && remaining.len() > suffix.len() {
                let prefix = &remaining[..remaining.len() - suffix.len()];
                // English words embedded in a business name are not suffixes.
                if suffix.is_ascii()
                    && prefix
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric())
                {
                    continue;
                }
                stage = Some(remaining[remaining.len() - suffix.len()..].into());
                remaining = trim_label(prefix);
                removed = true;
                break;
            }
        }
        if removed {
            continue;
        }
        let numeric = remaining.strip_suffix('版').unwrap_or(remaining);
        let lower = numeric.to_ascii_lowercase();
        let mut matched = None;
        for prefix in ["修订", "第", "rev", "ver", "v"] {
            if let Some(at) = lower.rfind(prefix) {
                let before = &numeric[..at];
                let after = &numeric[at + prefix.len()..];
                if before.is_empty()
                    || after.is_empty()
                    || after.len() > 32
                    || before
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric())
                {
                    continue;
                }
                let numbers = after
                    .split('.')
                    .map(str::parse::<u32>)
                    .collect::<Result<Vec<_>, _>>();
                if let Ok(numbers) = numbers
                    && numbers.len() <= 4
                    && numbers.iter().all(|n| *n <= 1_000_000)
                    && after.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                {
                    matched = Some((before, numbers));
                    break;
                }
            }
        }
        if let Some((before, numbers)) = matched {
            ordinal = Some(numbers);
            remaining = trim_label(before);
        } else {
            break;
        }
    }
    if remaining.is_empty() {
        return None;
    }
    let marker = if ordinal.is_some() || stage.is_some() {
        Some(FilenameVersion {
            literal: original[remaining.len()..].to_owned(),
            ordinal,
            stated_stage: stage,
        })
    } else {
        None
    };
    Some(NameIdentity {
        parent: parent.to_lowercase(),
        stem: remaining.to_lowercase(),
        marker,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextFingerprint {
    pub algorithm: String,
    pub characters: u32,
    pub complete: bool,
    pub text_sha256: String,
    /// Private index data; u64 values are never sent through JavaScript JSON.
    pub bottom_grams: Vec<u64>,
}
pub fn fingerprint(text_source: &str, complete: bool) -> TextFingerprint {
    let mut normalized: Vec<char> = text_source
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .take(MAX_CHARACTERS + 1)
        .collect();
    let complete = complete && normalized.len() <= MAX_CHARACTERS;
    normalized.truncate(MAX_CHARACTERS);
    let mut grams = BTreeSet::new();
    for window in normalized.windows(5) {
        let digest = Sha256::digest(window.iter().collect::<String>().as_bytes());
        grams.insert(u64::from_be_bytes(
            digest[..8].try_into().expect("sha prefix"),
        ));
        if grams.len() > MAX_GRAMS {
            grams.pop_last();
        }
    }
    TextFingerprint {
        algorithm: RULE.into(),
        characters: normalized.len() as u32,
        complete,
        // Equality keeps punctuation/case/spacing: 1.00 and 100 are not equal.
        text_sha256: format!("{:x}", Sha256::digest(text_source.as_bytes())),
        bottom_grams: grams.into_iter().collect(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionMember {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub name: String,
    pub byte_sha256: String,
    pub modified_at: Option<TimeMark>,
    pub filename_version: Option<FilenameVersion>,
    /// No verified embedded history is inferred from mtime or a save counter.
    pub embedded_history: HistoryAvailability,
    pub text_complete: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HistoryAvailability {
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    IdenticalBytes,
    SameReadableText,
    PossibleVersion,
    PossiblyRelated,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStrength {
    DirectEquality,
    StrongCandidate,
    Tentative,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VersionReason {
    ByteHashEqual,
    ReadableTextEqual,
    MatchingName,
    ExplicitFilenameVersion,
    SampledContentOverlap,
    DifferentDirectories,
    PartialText,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionRelation {
    pub left: SourceRef,
    pub right: SourceRef,
    pub kind: RelationKind,
    pub strength: EvidenceStrength,
    pub shared_grams: u32,
    pub compared_grams: u32,
    pub reasons: Vec<VersionReason>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionInput {
    pub member: VersionMember,
    pub identity: NameIdentity,
    pub fingerprint: TextFingerprint,
}
pub fn assess(left: &VersionInput, right: &VersionInput) -> Option<VersionRelation> {
    if left.member.source == right.member.source
        || left.fingerprint.algorithm != RULE
        || right.fingerprint.algorithm != RULE
    {
        return None;
    }
    let compared = left
        .fingerprint
        .bottom_grams
        .len()
        .min(right.fingerprint.bottom_grams.len());
    let shared = left
        .fingerprint
        .bottom_grams
        .iter()
        .filter(|v| right.fingerprint.bottom_grams.binary_search(v).is_ok())
        .count();
    let mut reasons = vec![];
    let (kind, strength) = if left.member.byte_sha256 == right.member.byte_sha256 {
        reasons.push(VersionReason::ByteHashEqual);
        (
            RelationKind::IdenticalBytes,
            EvidenceStrength::DirectEquality,
        )
    } else if left.fingerprint.complete
        && right.fingerprint.complete
        && left.fingerprint.characters > 0
        && left.fingerprint.text_sha256 == right.fingerprint.text_sha256
    {
        reasons.push(VersionReason::ReadableTextEqual);
        (
            RelationKind::SameReadableText,
            EvidenceStrength::DirectEquality,
        )
    } else {
        if left.identity.stem != right.identity.stem
            || left.fingerprint.characters < 64
            || right.fingerprint.characters < 64
            || compared < 8
            || shared * 100 < compared * 70
        {
            return None;
        }
        reasons.extend([
            VersionReason::MatchingName,
            VersionReason::SampledContentOverlap,
        ]);
        let explicit = left.identity.marker.is_some() || right.identity.marker.is_some();
        if explicit {
            reasons.push(VersionReason::ExplicitFilenameVersion);
        }
        let same_parent = left.identity.parent == right.identity.parent;
        if !same_parent {
            reasons.push(VersionReason::DifferentDirectories);
        }
        let kind = if explicit || same_parent {
            RelationKind::PossibleVersion
        } else {
            RelationKind::PossiblyRelated
        };
        let strength = if explicit
            && same_parent
            && shared * 100 >= compared * 85
            && left.fingerprint.complete
            && right.fingerprint.complete
        {
            EvidenceStrength::StrongCandidate
        } else {
            EvidenceStrength::Tentative
        };
        (kind, strength)
    };
    if !left.fingerprint.complete || !right.fingerprint.complete {
        reasons.push(VersionReason::PartialText);
    }
    Some(VersionRelation {
        left: left.member.source.clone(),
        right: right.member.source.clone(),
        kind,
        strength,
        shared_grams: shared as u32,
        compared_grams: compared as u32,
        reasons,
    })
}
