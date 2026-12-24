//! A paired phone can read a bounded view of tasks tied to its own sources.
use memoweave_domain::{MAX_WIRE_INTEGER, RevisionRef, SourceRef, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const WORK_VIEW_FEATURE: &str = "work-view-v1";
pub const MAX_WORK_SOURCES: usize = 64;
// Including all source anchors, a full snapshot must fit a 320 KiB TLS frame.
pub const MAX_WORK_TASKS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhoneTaskState {
    AwaitingClarification,
    Pending,
    InProgress,
    WaitingOthers,
    Blocked,
    AwaitingAcceptance,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PhoneTaskView {
    pub revision: RevisionRef,
    #[schemars(length(min = 1, max = 128))]
    pub title: String,
    pub state: PhoneTaskState,
    #[schemars(length(min = 1, max = 64))]
    pub sources: Vec<SourceRef>,
}

pub(crate) fn valid_work_sources(sources: &[SourceRef]) -> bool {
    sources.len() <= MAX_WORK_SOURCES
        && sources.iter().all(|source| source.validate().is_ok())
        && sources
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>()
            .len()
            == sources.len()
}

pub(crate) fn valid_work_tasks(tasks: &[PhoneTaskView]) -> bool {
    tasks.len() <= MAX_WORK_TASKS
        && tasks.iter().all(|task| {
            (1..=MAX_WIRE_INTEGER).contains(&task.revision.number)
                && !task.title.trim().is_empty()
                && task.title.chars().count() <= 128
                && !task.title.chars().any(char::is_control)
                && !task.sources.is_empty()
                && valid_work_sources(&task.sources)
        })
        && tasks
            .iter()
            .map(|task| task.revision.entity_id)
            .collect::<BTreeSet<_>>()
            .len()
            == tasks.len()
}
