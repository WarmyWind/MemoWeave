//! The saved copy and its actual native turn determine whether an instance ran.
use crate::artifact_registration::SavedProofRegistry;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::VerificationScope;
use memoweave_policy::{Channel, UseScope};
use memoweave_procedures::*;
use memoweave_understanding::{
    EvidenceLevel, ObservationOrigin, WorkStage, outcomes::OutcomeStore,
};
use serde_json::json;
use std::sync::Arc;

#[cfg(test)]
#[path = "preparation_example_tests.rs"]
mod tests;

const NAMESPACE: &str = "OPS.procedure_example";
const BLOCK_NAMESPACE: &str = "OPS.procedure_block";
pub(crate) const SAVED_COPY_TRACE: &str = "新建草稿副本\n独立回读核对";
pub(crate) const MISSING_FILE_TRACE: &str = "缺少本次指定文件";

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PreparationBlock {
    pub turn: RunId,
    pub method: RevisionRef,
    pub checked_at: TimeMark,
    pub project: Option<EntityId>,
}

impl PreparationBlock {
    pub fn logical_instance(&self) -> String {
        format!("native-preparation:{}", self.turn)
    }
    pub fn extension(&self, dependencies: Vec<EvidenceRef>) -> RepresentationExtension {
        RepresentationExtension {
            namespace: BLOCK_NAMESPACE.into(),
            schema_version: 1,
            artifact: TextArtifact::Excerpt,
            payload: json!(self),
            dependencies,
        }
    }
    pub fn parameters(&self) -> Vec<BoundParameter> {
        project_parameters(self.project)
    }
}

pub(crate) struct PreparationExample {
    pub event: EntityId,
    pub turn: RunId,
    pub copy: EvidenceRef,
    pub occurred: OccurrenceTime,
    pub project: Option<EntityId>,
}

impl PreparationExample {
    pub fn read(
        event_id: EntityId,
        epochs: &Epochs,
        outcomes: &OutcomeStore,
        sources: &SourceStore,
        proofs: &SavedProofRegistry,
    ) -> Result<Self, ProcedureError> {
        let event = outcomes
            .event(event_id, &UseScope::LongTerm, epochs)
            .map_err(|_| ProcedureError::Unavailable)?;
        let action = event.command.logical_action;
        if event.event.stage != WorkStage::SavedCopy
            || event.event.level != EvidenceLevel::ToolVerified
            || event.event.origin != ObservationOrigin::ToolReceipt
            || event.event.model_generated
            || event.event.claimed_receipt != Some(action)
            || event.verification_scope != Some(VerificationScope::DocumentReadBack)
        {
            return Err(ProcedureError::Unavailable);
        }
        let (turn, copy) = proofs
            .preparation_copy(action, sources)
            .map_err(|_| ProcedureError::Unavailable)?;
        if !event.event.evidence.iter().any(|e| e.reference == copy) {
            return Err(ProcedureError::Stale);
        }
        Ok(Self {
            event: event.id,
            turn,
            copy,
            occurred: event.occurred.clone(),
            project: event.event.project,
        })
    }

    pub fn logical_instance(&self) -> String {
        format!("native-preparation:{}", self.turn)
    }

    pub fn extension(&self) -> RepresentationExtension {
        RepresentationExtension {
            namespace: NAMESPACE.into(),
            schema_version: 1,
            artifact: TextArtifact::Excerpt,
            payload: json!({"turn":self.turn,"event":self.event,"project":self.project}),
            dependencies: vec![self.copy.clone()],
        }
    }

    pub fn parameters(&self) -> Vec<BoundParameter> {
        project_parameters(self.project)
    }
}

fn project_parameters(project: Option<EntityId>) -> Vec<BoundParameter> {
    project
        .into_iter()
        .map(|project| BoundParameter {
            key: "project".into(),
            value: ParameterValue::Entity { value: project },
        })
        .collect()
}
fn same_parameters(
    input: &ExampleInput,
    parameters: Vec<BoundParameter>,
) -> Result<(), ProcedureError> {
    if serde_json::to_value(&input.parameters).map_err(|_| ProcedureError::Invalid)?
        == serde_json::to_value(parameters).map_err(|_| ProcedureError::Invalid)?
    {
        Ok(())
    } else {
        Err(ProcedureError::Stale)
    }
}

pub(crate) fn authority(
    sources: Arc<SourceStore>,
    outcomes: Arc<OutcomeStore>,
    proofs: Arc<SavedProofRegistry>,
) -> ExampleAuthority {
    Arc::new(move |input| {
        let [trace] = input.evidence.as_slice() else {
            return Err(ProcedureError::Unavailable);
        };
        if input.use_scope != UseScope::LongTerm {
            return Err(ProcedureError::Unavailable);
        }
        let record = sources
            .current(&trace.source, &input.use_scope)
            .map_err(|_| ProcedureError::Unavailable)?;
        if record.kind != SourceKind::UserCorrection
            || record.resource.channel != Channel::TextInput
            || record.revision != trace.source_revision
        {
            return Err(ProcedureError::Unavailable);
        }
        let evidence = sources
            .resolve(trace, &input.use_scope)
            .map_err(|_| ProcedureError::Unavailable)?;
        let view = sources
            .view(&trace.source, &input.use_scope)
            .map_err(|_| ProcedureError::Unavailable)?;
        if view.revision != trace.source_revision {
            return Err(ProcedureError::Stale);
        }
        if input.event_ids.is_empty() && evidence.exact_text.as_deref() == Some(MISSING_FILE_TRACE)
        {
            let extension = view
                .extensions
                .iter()
                .find(|extension| {
                    extension.namespace == BLOCK_NAMESPACE
                        && extension.schema_version == 1
                        && extension.artifact == TextArtifact::Excerpt
                        && !extension.dependencies.is_empty()
                })
                .ok_or(ProcedureError::Unavailable)?;
            let block: PreparationBlock = serde_json::from_value(extension.payload.clone())
                .map_err(|_| ProcedureError::Invalid)?;
            if block.method.number == 0 || block.method.number > MAX_WIRE_INTEGER {
                return Err(ProcedureError::Invalid);
            }
            same_parameters(input, block.parameters())?;
            return Ok(ExampleWitness {
                logical_instance: block.logical_instance(),
                kind: ExampleKind::ExecutedException,
                occurred: OccurrenceTime::Known {
                    at: block.checked_at,
                },
                native_attempt: Some(block.turn),
            });
        }
        let [event_id] = input.event_ids.as_slice() else {
            return Err(ProcedureError::Unavailable);
        };
        let proof =
            PreparationExample::read(*event_id, &input.epochs, &outcomes, &sources, &proofs)?;
        let expected = proof.extension();
        if evidence.exact_text.as_deref() != Some(SAVED_COPY_TRACE)
            || !view.extensions.iter().any(|ext| {
                ext.namespace == expected.namespace
                    && ext.schema_version == expected.schema_version
                    && ext.artifact == expected.artifact
                    && ext.payload == expected.payload
                    && ext.dependencies == expected.dependencies
            })
        {
            return Err(ProcedureError::Stale);
        }
        same_parameters(input, proof.parameters())?;
        Ok(ExampleWitness {
            logical_instance: proof.logical_instance(),
            kind: ExampleKind::ExecutedNormal,
            occurred: proof.occurred,
            native_attempt: None,
        })
    })
}
