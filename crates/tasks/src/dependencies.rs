//! Missing evidence does not prove a dependency false or a task unfinished.
use crate::{Task, TaskDependency, TaskState};
use memoweave_ingestion::EvidenceRef;

pub fn waiting_dependency(description: String, evidence: EvidenceRef) -> TaskDependency {
    TaskDependency {
        description,
        resolved: None,
        evidence: vec![evidence],
    }
}
pub fn unresolved_dependencies(task: &Task) -> bool {
    task.dependencies.iter().any(|d| d.resolved != Some(true))
}
pub fn resumed_state(task: &Task) -> TaskState {
    if unresolved_dependencies(task) {
        TaskState::WaitingOthers
    } else {
        TaskState::Pending
    }
}
