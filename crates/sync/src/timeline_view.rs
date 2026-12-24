//! The minimum desktop timeline view available over an authenticated channel.
use chrono::{Datelike, NaiveDate};
use memoweave_domain::{EntityId, OccurrenceTime, TimeMark, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const TIMELINE_VIEW_FEATURE: &str = "timeline-view-v1";
pub const MAX_TIMELINE_EVENTS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TimelineDay {
    #[schemars(length(min = 10, max = 10))]
    pub date: String,
    #[schemars(length(min = 1, max = 64))]
    pub timezone: String,
}

impl TimelineDay {
    pub fn date(&self) -> Option<NaiveDate> {
        let date = NaiveDate::parse_from_str(&self.date, "%Y-%m-%d").ok()?;
        (date.year() >= 1900
            && self.date.len() == 10
            && date.format("%Y-%m-%d").to_string() == self.date)
            .then_some(date)
    }

    pub(crate) fn valid(&self) -> bool {
        self.date().is_some()
            && self.timezone.len() <= 64
            && TimeMark {
                utc: chrono::DateTime::UNIX_EPOCH,
                original_timezone: self.timezone.clone(),
                uncertainty_ms: 0,
            }
            .validate()
            .is_ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhoneEventStage {
    Mentioned,
    Assigned,
    Planned,
    Viewed,
    Editing,
    ContentsChanged,
    ArtifactAvailable,
    DraftCreated,
    SavedCopy,
    SubmissionAttempted,
    SubmissionFailed,
    Delivered,
    Accepted,
    UnknownResult,
    Cancelled,
    ImportStarted,
    ImportReceiptRecovered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PhoneTimelineEvent {
    pub id: EntityId,
    pub occurred: OccurrenceTime,
    pub stage: PhoneEventStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 160))]
    pub summary: Option<String>,
}

pub(crate) fn valid_events(events: &[PhoneTimelineEvent]) -> bool {
    events.len() <= MAX_TIMELINE_EVENTS
        && events.iter().all(|event| {
            !matches!(event.occurred, OccurrenceTime::Unknown { .. })
                && event.occurred.validate().is_ok()
                && event
                    .summary
                    .as_ref()
                    .is_none_or(|s| !s.trim().is_empty() && s.chars().count() <= 160)
        })
        && events.iter().map(|event| event.id).collect::<BTreeSet<_>>().len() == events.len()
}
