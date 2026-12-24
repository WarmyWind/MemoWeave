//! Saved outputs are real files. Root registers provenance/work/task effects via this explicit port.
//! EXE cannot update ING/UND/TSK private storage or turn SavedCopy into Delivered.
use crate::*;
use memoweave_domain::*;
use memoweave_retrieval::ContextPackage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub struct ArtifactRegistrationInput<'a> {
    pub proof: &'a VerifiedArtifact,
    pub bytes: &'a [u8],
    /// Every input is a deletion dependency, including facts omitted from the rendered source index.
    pub context: &'a ContextPackage,
    pub citation_bindings: &'a BTreeMap<String, usize>,
    pub task: PreparationTask,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PreparationTask {
    Unlinked,
    Linked {
        task_id: EntityId,
        expected_revision: RevisionRef,
        requires_external_delivery: bool,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisteredPreparation {
    pub artifact: EntityId,
    pub source: SourceRef,
    pub source_revision: RevisionRef,
    pub saved_work_event: EntityId,
    pub task: PreparationTaskResult,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreparationTaskResult {
    Unlinked,
    DraftAvailable,
    AwaitingAcceptance,
    UpdatePending,
}
pub trait ArtifactRegistrar: Send + Sync {
    /// Root must bind SourceRef to artifact UUID, register actual bytes, attach exact ContextPackage
    /// evidence dependencies, then record only SavedCopy/AgentAssisted and the actual task stage.
    /// Repeating the artifact ID must return the same source/work action, never duplicate progress.
    fn register(
        &self,
        input: ArtifactRegistrationInput<'_>,
        live: &dyn Fn() -> bool,
    ) -> Result<RegisteredPreparation, ExecutionError>;
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparationDelivery {
    pub verified_files: Vec<ArtifactReceipt>,
    pub registered: Vec<RegisteredPreparation>,
    pub registration_pending: Vec<EntityId>,
    /// Always false: this port creates new files, and never transmits them to another party.
    pub externally_delivered: bool,
}
pub struct HandoffPlan<'a> {
    pub run: RunId,
    pub actions: &'a [(OutputFormat, RunId)],
    pub citation_bindings: &'a BTreeMap<String, usize>,
    pub task: PreparationTask,
}
pub fn deliver_preparation(
    runtime: &ExecutionRuntime,
    artifacts: &ArtifactStore,
    root: &BoundOutputRoot,
    registrar: &dyn ArtifactRegistrar,
    plan: HandoffPlan<'_>,
    live: &dyn Fn() -> bool,
) -> Result<PreparationDelivery, ExecutionError> {
    let request = runtime.handoff_request(plan.run)?;
    if let PreparationTask::Linked {
        task_id,
        expected_revision,
        ..
    } = &plan.task
        && *task_id != expected_revision.entity_id
    {
        return Err(ExecutionError::Invalid);
    }
    if !live()
        || plan.actions.len() != request.scope.formats.len()
        || plan.actions.iter().enumerate().any(|(i, (f, _))| {
            !request.scope.formats.contains(f) || plan.actions[..i].iter().any(|(old, _)| old == f)
        })
        || plan.citation_bindings.len() > 64
        || plan
            .citation_bindings
            .values()
            .any(|index| *index >= request.context.evidence.len())
    {
        return Err(ExecutionError::Invalid);
    }
    let inspection = runtime.inspect(plan.run)?;
    if inspection.context_package != request.context.package_id
        || inspection.scope_revision != request.scope.revision
    {
        return Err(ExecutionError::Stale);
    }
    let draft = runtime.collect(plan.run)?;
    if draft
        .ast
        .source_index
        .iter()
        .any(|source| !plan.citation_bindings.contains_key(&source.id))
    {
        return Err(ExecutionError::Invalid);
    }
    let mut delivery = PreparationDelivery {
        verified_files: vec![],
        registered: vec![],
        registration_pending: vec![],
        externally_delivered: false,
    };
    for (index, (format, action)) in plan.actions.iter().enumerate() {
        if !live() {
            return Err(ExecutionError::Stale);
        }
        let proof = runtime.save_artifact(plan.run, *action, *format, artifacts, root)?;
        let bytes = artifacts
            .read_verified(&proof, root, live)
            .map_err(|_| ExecutionError::Unknown)?;
        match registrar.register(
            ArtifactRegistrationInput {
                proof: &proof,
                bytes: &bytes,
                context: &request.context,
                citation_bindings: plan.citation_bindings,
                // Task preparation advances once, after all requested formats were independently verified.
                task: if index + 1 == plan.actions.len() {
                    plan.task.clone()
                } else {
                    PreparationTask::Unlinked
                },
            },
            live,
        ) {
            Ok(registered) if registered.artifact == proof.receipt().artifact => {
                delivery.registered.push(registered)
            }
            _ => delivery.registration_pending.push(proof.receipt().artifact),
        }
        if !live() {
            return Err(ExecutionError::Stale);
        }
        delivery.verified_files.push(proof.receipt().clone());
    }
    Ok(delivery)
}
