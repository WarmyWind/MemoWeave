//! Adoption inputs are validated proposals, never model-owned task state.
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_policy::UseScope;
use memoweave_understanding::extraction::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use zeroize::Zeroize;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignmentBatch {
    pub operation: RunId,
    pub current_user: EntityId,
    pub extraction: ExtractionResult,
    /// Core-selected existing task, with a live context/explicit-reference
    /// witness. A model-generated candidate UUID alone cannot authorize changes.
    #[serde(default)]
    pub change_binding: Option<TaskChangeBinding>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskChangeBinding {
    pub task: RevisionRef,
    pub evidence: Vec<EvidenceRef>,
    pub context_revision: Option<RevisionRef>,
}
/// Core validates the completed UND job/result digest, current lease/POL stamp,
/// bound roles and change references. Caller-supplied Create is not authority.
pub type TaskCommitGate = Arc<dyn Fn(&AssignmentBatch) -> bool + Send + Sync>;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentEffect {
    Created,
    Updated,
    Duplicate,
    Candidate,
    Skipped,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignmentReceiptItem {
    pub ordinal: u32,
    pub effect: AssignmentEffect,
    pub task_id: Option<EntityId>,
    pub candidate_id: Option<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignmentReceipt {
    pub operation: RunId,
    pub items: Vec<AssignmentReceiptItem>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCandidate {
    pub candidate_id: EntityId,
    pub proposal: TaskExtractionProposal,
    pub existing_tasks: Vec<EntityId>,
    pub reasons: Vec<String>,
    pub source: EvidenceRef,
    pub use_scope: UseScope,
    /// A real user decision is retained across model replays of this semantic
    /// position. New model output cannot erase it or reopen the candidate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<crate::CandidateResolution>,
}
impl Drop for TaskCandidate {
    fn drop(&mut self) {
        self.proposal.goal.text.zeroize();
        self.proposal.quote.text.zeroize();
        for f in self
            .proposal
            .due_original
            .iter_mut()
            .chain(self.proposal.condition.iter_mut())
            .chain(self.proposal.requirements.iter_mut())
        {
            f.text.zeroize();
        }
        for e in [
            &mut self.proposal.assignee,
            &mut self.proposal.requester,
            &mut self.proposal.project,
            &mut self.proposal.recipient,
        ] {
            e.literal.zeroize();
        }
    }
}
#[derive(Debug, thiserror::Error)]
pub enum TaskError {
    #[error("task proposal rejected")]
    Invalid,
    #[error("task input unavailable or stale")]
    Unavailable,
    #[error("task revision conflict")]
    Conflict,
    #[error("task persistence failed")]
    Persistence,
}
pub(crate) fn normalized_goal(text: &str) -> String {
    // Preserve punctuation and digits in object names (A-B != AB, I1O0 != 1100).
    text.trim_matches(['“', '”', '"', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
pub(crate) fn digest<T: Serialize>(value: &T) -> Result<String, TaskError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| TaskError::Invalid)?)
    ))
}
pub(crate) fn proposal_evidence(p: &TaskExtractionProposal) -> Vec<&EvidenceRef> {
    std::iter::once(&p.quote.evidence)
        .chain(std::iter::once(&p.goal.evidence))
        .chain(p.due_original.iter().map(|f| &f.evidence))
        .chain(p.condition.iter().map(|f| &f.evidence))
        .chain(p.requirements.iter().map(|f| &f.evidence))
        .chain(&p.context_dependencies)
        .collect()
}
pub(crate) fn batch_live(
    batch: &AssignmentBatch,
    sources: &SourceStore,
    memory: &MemoryRepository,
    gate: &TaskCommitGate,
) -> bool {
    if !(gate)(batch)
        || batch.extraction.processing_epochs.validate().is_err()
        || batch.extraction.proposals.len() > 8
        || batch.extraction.model_identity.is_empty()
    {
        return false;
    }
    if memory.resolve_entity(batch.current_user).is_err() {
        return false;
    }
    if !batch.extraction.catalog_revisions.iter().all(|r| {
        memory
            .resolve_entity(r.entity_id)
            .is_ok_and(|e| e.revision == *r)
    }) {
        return false;
    }
    std::iter::once(&batch.extraction.input)
        .chain(batch.change_binding.iter().flat_map(|b| &b.evidence))
        .chain(
            batch
                .extraction
                .proposals
                .iter()
                .flat_map(proposal_evidence),
        )
        .all(|e| {
            sources
                .resolve(e, &batch.extraction.use_scope)
                .is_ok_and(|r| r.current_revision == e.source_revision)
        })
}
pub(crate) fn validate_proposal(
    batch: &AssignmentBatch,
    p: &TaskExtractionProposal,
    sources: &SourceStore,
    memory: &MemoryRepository,
) -> Result<(), TaskError> {
    if p.auto_complete
        || p.goal.text.trim().is_empty()
        || p.goal.text.len() > 12000
        || p.quote.text.len() > 12000
    {
        return Err(TaskError::Invalid);
    }
    let scope = &batch.extraction.use_scope;
    for field in [&p.goal, &p.quote]
        .into_iter()
        .chain(p.due_original.iter())
        .chain(p.condition.iter())
        .chain(p.requirements.iter())
    {
        if field.evidence.source != batch.extraction.input.source
            || field.evidence.source_revision != batch.extraction.input.source_revision
            || sources
                .resolve(&field.evidence, scope)
                .map_err(|_| TaskError::Unavailable)?
                .exact_text
                .as_deref()
                != Some(field.text.as_str())
        {
            return Err(TaskError::Invalid);
        }
    }
    for (resolution, kind) in [
        (&p.assignee, EntityKind::Person),
        (&p.requester, EntityKind::Person),
        (&p.recipient, EntityKind::Person),
        (&p.project, EntityKind::Project),
    ] {
        if resolution.selected.is_some_and(|id| {
            !resolution.candidates.contains(&id)
                || !memory
                    .resolve_entity(id)
                    .is_ok_and(|e| e.entity.kind == kind)
        }) {
            return Err(TaskError::Invalid);
        }
    }
    if p.disposition == TaskDisposition::Create
        && (p.intent != ExtractionIntent::Assignment
            || p.assignee.selected != Some(batch.current_user)
            || p.condition.is_some()
            || p.project.candidates.len() > 1)
    {
        return Err(TaskError::Invalid);
    }
    Ok(())
}
