use memoweave_domain::*;
use memoweave_ingestion::{EvidenceRef, EvidenceResolver, IngestionError};
use memoweave_memory::VerificationScope;
use memoweave_model_gateway::ProviderFailure;
use memoweave_policy::{Resource, UseScope};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ObservationOrigin {
    Utterance,
    VisibleState,
    UserConfirmation,
    ToolReceipt,
    ModelInference,
    SelfReplay,
    ImportedMaterial,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceLevel {
    Reported,
    Observed,
    UserConfirmed,
    ToolVerified,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkStage {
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
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Contribution {
    SelfAuthored,
    AgentAssisted,
    Collaborative,
    ReviewedOthers,
    TeamOutcome,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Episode {
    pub id: EntityId,
    pub observations: Vec<EvidenceRef>,
    pub occurred: OccurrenceTime,
    pub thread_ids: Vec<EntityId>,
    pub summary_dependency: Option<RevisionRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WorkThread {
    pub id: EntityId,
    pub project: Option<EntityId>,
    pub objective: String,
    pub episodes: Vec<EntityId>,
    pub object_ids: Vec<EntityId>,
    pub possible_links: Vec<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ObjectBinding {
    Visible {
        label: String,
        window_resource: Resource,
        evidence: EvidenceRef,
    },
    Bound {
        object_id: EntityId,
        file_resource: Resource,
        version: RevisionRef,
        evidence: EvidenceRef,
    },
    Unknown {
        reason: String,
        candidates: Vec<EntityId>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FieldEvidence {
    pub field: String,
    pub reference: EvidenceRef,
    pub exact_quote: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkEventProposal {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub proposal_id: RunId,
    pub episode_id: EntityId,
    pub thread_id: Option<EntityId>,
    pub project: Option<EntityId>,
    pub actor: Option<EntityId>,
    pub stage: WorkStage,
    pub level: EvidenceLevel,
    pub origin: ObservationOrigin,
    pub model_generated: bool,
    pub contribution: Contribution,
    pub evidence: Vec<FieldEvidence>,
    pub claimed_receipt: Option<RunId>,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextSnapshot {
    pub revision: RevisionRef,
    pub current_project: Option<EntityId>,
    pub current_task: Option<EntityId>,
    pub current_object: Option<ObjectBinding>,
    pub goal: Option<String>,
    pub source_watermarks: Vec<RevisionRef>,
    pub unknowns: Vec<String>,
    pub observed_at: TimeMark,
    pub expires_at: TimeMark,
    pub epochs: Epochs,
}
#[derive(Debug, Clone)]
pub struct RegisteredReceipt {
    pub id: RunId,
    pub scope: VerificationScope,
    pub evidence: EvidenceRef,
}
#[derive(Debug, thiserror::Error)]
pub enum UnderstandingError {
    #[error("understanding contract rejected")]
    Invalid,
    #[error("unsupported verification claim")]
    UnsupportedVerification,
    #[error("understanding source unavailable")]
    Unavailable,
    #[error("configured inference failed")]
    InferenceFailed,
    #[error("configured inference provider failed: {0:?}")]
    ProviderFailed(ProviderFailure),
    #[error("understanding persistence failed")]
    Persistence,
}
impl WorkEventProposal {
    pub fn validate_from_model(
        &self,
        resolver: &dyn EvidenceResolver,
    ) -> Result<(), UnderstandingError> {
        if !self.model_generated {
            return Err(UnderstandingError::UnsupportedVerification);
        }
        self.validate(resolver, &[])
    }
    pub fn validate(
        &self,
        resolver: &dyn EvidenceResolver,
        receipts: &[RegisteredReceipt],
    ) -> Result<(), UnderstandingError> {
        if self.schema_version != 1 || self.evidence.is_empty() {
            return Err(UnderstandingError::Invalid);
        }
        if self.model_generated
            && (matches!(
                self.level,
                EvidenceLevel::ToolVerified | EvidenceLevel::UserConfirmed
            ) || self.claimed_receipt.is_some()
                || matches!(
                    self.origin,
                    ObservationOrigin::ToolReceipt | ObservationOrigin::UserConfirmation
                ))
        {
            return Err(UnderstandingError::UnsupportedVerification);
        }
        if self.origin == ObservationOrigin::SelfReplay && self.stage == WorkStage::Assigned {
            return Err(UnderstandingError::Invalid);
        }
        for field in &self.evidence {
            field
                .reference
                .validate()
                .map_err(|_| UnderstandingError::Invalid)?;
            let resolved = resolver
                .resolve(&field.reference, &self.use_scope)
                .map_err(|_: IngestionError| UnderstandingError::Unavailable)?;
            if resolved.current_revision != field.reference.source_revision
                || field
                    .exact_quote
                    .as_ref()
                    .is_some_and(|quote| resolved.exact_text.as_ref() != Some(quote))
            {
                return Err(UnderstandingError::Invalid);
            }
        }
        if self.level == EvidenceLevel::ToolVerified {
            let receipt = self
                .claimed_receipt
                .and_then(|id| receipts.iter().find(|r| r.id == id))
                .ok_or(UnderstandingError::UnsupportedVerification)?;
            if !self
                .evidence
                .iter()
                .any(|e| e.reference == receipt.evidence)
            {
                return Err(UnderstandingError::UnsupportedVerification);
            }
            let valid = match self.stage {
                WorkStage::Delivered => receipt.scope == VerificationScope::DeliveryReceipt,
                WorkStage::Accepted => receipt.scope == VerificationScope::AcceptanceReceipt,
                WorkStage::DraftCreated | WorkStage::SavedCopy => matches!(
                    receipt.scope,
                    VerificationScope::FileBytesMatch | VerificationScope::DocumentReadBack
                ),
                WorkStage::ArtifactAvailable => matches!(
                    receipt.scope,
                    VerificationScope::FileExists
                        | VerificationScope::FileBytesMatch
                        | VerificationScope::DocumentReadBack
                ),
                _ => false,
            };
            if !valid {
                return Err(UnderstandingError::UnsupportedVerification);
            }
        }
        if self.origin == ObservationOrigin::VisibleState
            && matches!(self.stage, WorkStage::Delivered | WorkStage::Accepted)
            && self.level != EvidenceLevel::Reported
        {
            return Err(UnderstandingError::UnsupportedVerification);
        }
        Ok(())
    }
}
impl ContextSnapshot {
    pub fn is_fresh(&self, now: &TimeMark, epochs: &Epochs) -> bool {
        self.epochs == *epochs && self.observed_at.utc <= now.utc && now.utc < self.expires_at.utc
    }
}
