//! Dates keep their original phrase and occurrence clock; no import-day fallback.
use crate::TaskError;
use memoweave_domain::{calendar::*, *};
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DueAssessment {
    pub original: String,
    pub resolution: CalendarResolution,
    pub used_timezone: String,
    pub explicit_timezone: bool,
    pub needs_clarification: bool,
}
pub fn assess_due(
    expression: &str,
    occurred: &OccurrenceTime,
    source_timezone: &str,
    stated_timezone: Option<&str>,
) -> DueAssessment {
    let timezone = stated_timezone.unwrap_or(source_timezone);
    let mut anchor = occurred.clone();
    if stated_timezone.is_some() {
        match &mut anchor {
            OccurrenceTime::Known { at } => at.original_timezone = timezone.into(),
            OccurrenceTime::Interval { range } => {
                range.start.original_timezone = timezone.into();
                range.end.original_timezone = timezone.into();
            }
            _ => (),
        }
    }
    let resolution = resolve_calendar(expression, &anchor, timezone);
    let needs_clarification = matches!(resolution, CalendarResolution::Unknown { .. });
    DueAssessment {
        original: expression.into(),
        resolution,
        used_timezone: timezone.into(),
        explicit_timezone: stated_timezone.is_some(),
        needs_clarification,
    }
}
pub fn assess_due_evidence(
    sources: &SourceStore,
    evidence: &EvidenceRef,
    scope: &UseScope,
    stated_timezone: Option<&str>,
) -> Result<DueAssessment, TaskError> {
    let resolved = sources
        .resolve(evidence, scope)
        .map_err(|_| TaskError::Unavailable)?;
    if resolved.current_revision != evidence.source_revision {
        return Err(TaskError::Unavailable);
    }
    let expression = resolved.exact_text.ok_or(TaskError::Invalid)?;
    if expression.is_empty() || expression.len() > 512 {
        return Err(TaskError::Invalid);
    }
    let source = sources
        .current(&evidence.source, scope)
        .map_err(|_| TaskError::Unavailable)?;
    let zone = match &source.time.occurred {
        OccurrenceTime::Known { at } => &at.original_timezone,
        OccurrenceTime::Interval { range } => &range.start.original_timezone,
        _ => &source.time.captured_at.original_timezone,
    };
    Ok(assess_due(
        &expression,
        &source.time.occurred,
        zone,
        stated_timezone,
    ))
}
