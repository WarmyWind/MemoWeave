//! Exact native copy publication authority. A model/IPC payload cannot install
//! a slot: it requires EXE's non-serializable independently read file proof.
use crate::work_registry::WorkGate;
use memoweave_domain::*;
use memoweave_execution::{OutputFormat, VerifiedArtifact, verification::ArtifactError};
use memoweave_ingestion::{ImportPurpose, SourceRecord};
use memoweave_policy::{Channel, Stage, UseScope};
use memoweave_retrieval::ContextPackage;
use memoweave_understanding::{ObservationOrigin, episodes::ObservationInput};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
struct Slot {
    artifact: EntityId,
    device: DeviceId,
    scope: UseScope,
    epochs: Epochs,
    name: String,
    sha256: String,
    bytes: u64,
    format: OutputFormat,
    created_at: TimeMark,
    input_binding: String,
    live: WorkGate,
}
pub(crate) struct ArtifactAdmission {
    active: Mutex<BTreeMap<EntityId, Slot>>,
}
pub(crate) struct ArtifactPermit {
    owner: Arc<ArtifactAdmission>,
    artifact: EntityId,
}
impl Drop for ArtifactPermit {
    fn drop(&mut self) {
        if let Ok(mut rows) = self.owner.active.lock() {
            rows.remove(&self.artifact);
        }
    }
}
impl ArtifactAdmission {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active: Mutex::new(BTreeMap::new()),
        })
    }
    pub fn enter(
        self: &Arc<Self>,
        proof: &VerifiedArtifact,
        context: &ContextPackage,
        device: DeviceId,
        live: WorkGate,
    ) -> Result<ArtifactPermit, ArtifactError> {
        let r = proof.receipt();
        let seal = memoweave_execution::copy_proof::seal_inputs(context, &*live)?;
        if !live()
            || context.evidence.is_empty()
            || context
                .evidence
                .iter()
                .any(|e| e.reference.source.stream_id.as_uuid() == r.artifact.as_uuid())
            || r.input_package != context.package_id
            || r.input_binding_sha256.as_deref() != Some(seal.sha256())
        {
            return Err(ArtifactError::Stale);
        }
        let mut rows = self.active.lock().map_err(|_| ArtifactError::Persistence)?;
        if rows.len() >= 32 || rows.contains_key(&r.artifact) {
            return Err(ArtifactError::Stale);
        }
        rows.insert(
            r.artifact,
            Slot {
                artifact: r.artifact,
                device,
                scope: context.use_scope.clone(),
                epochs: context.epochs.clone(),
                name: r.leaf_name.clone(),
                sha256: r.sha256.clone(),
                bytes: r.bytes,
                format: r.format,
                created_at: r.created_at.clone().ok_or(ArtifactError::Stale)?,
                input_binding: seal.sha256().to_owned(),
                live,
            },
        );
        Ok(ArtifactPermit {
            owner: self.clone(),
            artifact: r.artifact,
        })
    }
    fn slot(&self, id: EntityId) -> Option<Slot> {
        self.active.lock().ok()?.get(&id).cloned()
    }
    pub fn registration(&self, proof: &VerifiedArtifact, context: &ContextPackage) -> bool {
        let r = proof.receipt();
        let Some(s) = self.slot(r.artifact) else {
            return false;
        };
        s.sha256 == r.sha256
            && s.scope == context.use_scope
            && s.epochs == context.epochs
            && memoweave_execution::copy_proof::seal_inputs(context, &|| true)
                .is_ok_and(|v| v.sha256() == s.input_binding)
            && (s.live)()
    }
    pub fn source(&self, r: &SourceRecord, stage: Stage) -> bool {
        if !matches!(stage, Stage::Persist | Stage::Parse | Stage::QueryDisplay) {
            return false;
        }
        let Some(s) = self.slot(r.revision.entity_id) else {
            return false;
        };
        let expected_mime = match s.format {
            OutputFormat::Markdown => "text/markdown",
            OutputFormat::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
        };
        r.kind == SourceKind::AgentArtifact
            && r.source.device_id == s.device
            && r.source.stream_id.as_uuid() == s.artifact.as_uuid()
            && r.source.sequence == 1
            && r.resource.channel == Channel::File
            && r.resource.id == format!("managed-artifact:{}", s.artifact)
            && r.display_name == s.name
            && r.mime_type == expected_mime
            && r.content_sha256 == s.sha256
            && r.content_bytes == s.bytes
            && r.use_scope == s.scope
            && r.epochs == s.epochs
            && r.time.captured_at == s.created_at
            && r.purpose
                == if matches!(s.scope, UseScope::RunOnly { .. }) {
                    ImportPurpose::ThisRun
                } else {
                    ImportPurpose::Background
                }
            && (s.live)()
    }
    pub fn observation(&self, input: &ObservationInput) -> bool {
        let Some(s) = self.slot(input.evidence.source_revision.entity_id) else {
            return false;
        };
        input.operation_id.as_uuid() == s.artifact.as_uuid()
            && input.producer_item == format!("artifact:{}", s.artifact)
            && input.evidence.source.device_id == s.device
            && input.evidence.source.stream_id.as_uuid() == s.artifact.as_uuid()
            && input.origin == ObservationOrigin::ToolReceipt
            && input.lane == "agent-output"
            && input.topic.is_none()
            && input.possible_thread_ids.is_empty()
            && input.use_scope == s.scope
            && input.processing_epochs == s.epochs
            && (s.live)()
    }
}
