//! Explicit keyframe retention is independent from OCR and text retention.
use crate::ScreenError;
use memoweave_domain::{RevisionRef, SourceKind};
use memoweave_ingestion::{SourceRecord, SourceStore};
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};

pub const ORDINARY_FRAME_MAX_MS: i64 = 300_000;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FrameRetention {
    Ordinary,
    /// A reference to an explicit Core-owned policy, never model salience.
    Keyframe {
        policy_id: String,
        keep_ms: u64,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionPlan {
    pub source_revision: RevisionRef,
    pub policy: FrameRetention,
    pub expires_ms: i64,
}

pub fn schedule_frame_retention(
    sources: &SourceStore,
    source: &SourceRecord,
    capture_clock_ms: i64,
    policy: FrameRetention,
    authorized: impl Fn(&SourceRecord, &RetentionPlan) -> bool,
) -> Result<RetentionPlan, ScreenError> {
    if source.kind != SourceKind::Screen
        || !sources.binary_retention_enabled()
        || capture_clock_ms < 0
        || capture_clock_ms != source.time.captured_at.utc.timestamp_millis()
    {
        return Err(ScreenError::Invalid);
    }
    let keep = match &policy {
        FrameRetention::Ordinary => ORDINARY_FRAME_MAX_MS,
        FrameRetention::Keyframe { policy_id, keep_ms } => {
            if policy_id.is_empty()
                || policy_id.len() > 128
                || *keep_ms == 0
                || *keep_ms > 30 * 24 * 60 * 60 * 1000
                || !matches!(source.use_scope, UseScope::LongTerm)
            {
                return Err(ScreenError::Invalid);
            }
            *keep_ms as i64
        }
    };
    let plan = RetentionPlan {
        source_revision: source.revision.clone(),
        policy,
        expires_ms: capture_clock_ms
            .checked_add(keep)
            .ok_or(ScreenError::Invalid)?,
    };
    // capture_clock_ms must be the Core's original frame acceptance clock.
    // Retrying parse does not reset it. The authorization predicate enforces
    // that binding and the exact current window/policy/retention grant.
    if !authorized(source, &plan) {
        return Err(ScreenError::Revoked);
    }
    sources
        .schedule_binary_expiry(&source.source, &source.revision, plan.expires_ms, |r| {
            authorized(r, &plan)
        })
        .map_err(|_| ScreenError::Revoked)?;
    Ok(plan)
}

/// Successful/partial ordinary parsing releases pixels immediately. Pending
/// or crashed parsing is still covered by the atomic five-minute deadline.
pub fn finish_frame_parse(
    sources: &SourceStore,
    source: &SourceRecord,
    plan: &RetentionPlan,
    now_ms: i64,
    authorized: impl Fn(&SourceRecord, &RetentionPlan) -> bool,
) -> Result<(), ScreenError> {
    if !matches!(plan.policy, FrameRetention::Ordinary) {
        return Ok(());
    }
    if source.kind != SourceKind::Screen
        || source.revision.entity_id != plan.source_revision.entity_id
        || source.revision.number < plan.source_revision.number
        || now_ms < source.time.captured_at.utc.timestamp_millis()
        || !authorized(source, plan)
    {
        return Err(ScreenError::Revoked);
    }
    let current = sources
        .current(&source.source, &source.use_scope)
        .map_err(|_| ScreenError::Revoked)?;
    if matches!(
        current.availability.raw,
        memoweave_ingestion::Availability::Unavailable {
            reason: memoweave_ingestion::UnavailableReason::Expired
        }
    ) {
        sources
            .expire_binary_if_due(&source.source, now_ms)
            .map_err(|_| ScreenError::Revoked)?;
        return Ok(());
    }
    if !matches!(
        current.processing,
        memoweave_ingestion::ProcessingState::MemoryPending
            | memoweave_ingestion::ProcessingState::PartiallyParsed
            | memoweave_ingestion::ProcessingState::Parsed
            | memoweave_ingestion::ProcessingState::Understood
    ) {
        return Err(ScreenError::Invalid);
    }
    sources
        .schedule_binary_expiry(&source.source, &current.revision, now_ms, |r| {
            authorized(r, plan)
        })
        .map_err(|_| ScreenError::Revoked)?;
    sources
        .expire_binary_if_due(&source.source, now_ms)
        .map_err(|_| ScreenError::Revoked)?;
    Ok(())
}
