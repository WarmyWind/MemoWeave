use memoweave_domain::*;
use memoweave_ingestion::EvidenceRef;
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Person,
    Project,
    Organization,
    Artifact,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Entity {
    pub id: EntityId,
    pub kind: EntityKind,
    pub name: String,
    pub scope_project: Option<EntityId>,
    pub aliases: Vec<String>,
    pub redirected_to: Option<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EntityRevision {
    pub revision: RevisionRef,
    pub entity: Entity,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FieldState {
    pub origin: AssertionOrigin,
    pub confirmed_by_user: bool,
    pub verifications: Vec<Verification>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BusinessValidity {
    Known {
        from: TimeMark,
        until: Option<TimeMark>,
    },
    Unknown {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssertionOrigin {
    ModelSuggestion,
    UserStatement,
    ToolObservation,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerificationScope {
    FileExists,
    FileBytesMatch,
    DocumentReadBack,
    DeliveryReceipt,
    AcceptanceReceipt,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Verification {
    pub scope: VerificationScope,
    pub evidence: EvidenceRef,
    pub verified_at: TimeMark,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClaimBody {
    pub subject: Option<EntityId>,
    pub project: Option<EntityId>,
    pub predicate: String,
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
    pub valid: BusinessValidity,
    pub origin: AssertionOrigin,
    pub confirmed_by_user: bool,
    pub confidence: Option<f32>,
    pub verifications: Vec<Verification>,
    pub evidence: Vec<EvidenceRef>,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClaimRevision {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub revision: RevisionRef,
    pub body: ClaimBody,
    pub known_from: TimeMark,
    pub known_until: Option<TimeMark>,
    pub change: ProposalKind,
    pub supersedes: Option<RevisionRef>,
    pub epochs: Epochs,
    #[serde(default)]
    pub field_states: std::collections::BTreeMap<String, FieldState>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalKind {
    Add,
    Supplement,
    CorrectObservation,
    BusinessChange,
    Conflict,
    WithdrawCandidate,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FieldWitness {
    pub field: String,
    pub evidence: EvidenceRef,
    /// Exact supporting text must resolve inside this evidence. A related file
    /// title or an existing span alone cannot support an arbitrary amount/status.
    pub exact_quote: String,
    pub literal_value: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemoryProposal {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub proposal_id: RunId,
    pub kind: ProposalKind,
    pub expected_revision: Option<RevisionRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrects: Option<RevisionRef>,
    pub candidate: ClaimBody,
    pub witnesses: Vec<FieldWitness>,
    pub input_revisions: Vec<RevisionRef>,
    pub epochs: Epochs,
    pub producer_identity: String,
}
#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error("memory contract rejected")]
    Invalid,
    #[error("unsupported field: {0}")]
    Unsupported(String),
    #[error("memory revision conflict")]
    Conflict,
    #[error("human-confirmed value requires an explicit review")]
    ReviewRequired,
    #[error("memory unavailable or permission revoked")]
    Unavailable,
    #[error("memory persistence failed: {0}")]
    Persistence(String),
}
impl ClaimBody {
    pub fn validate(&self) -> Result<(), MemoryError> {
        if self.predicate.is_empty()
            || self.predicate.len() > 128
            || self.fields.is_empty()
            || self.fields.len() > 64
            || self
                .fields
                .iter()
                .any(|(k, v)| k.is_empty() || k.len() > 128 || v.to_string().len() > 65536)
            || self
                .confidence
                .is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v))
        {
            return Err(MemoryError::Invalid);
        }
        if self.origin == AssertionOrigin::ModelSuggestion
            && (self.confirmed_by_user || !self.verifications.is_empty())
        {
            return Err(MemoryError::Invalid);
        }
        if let BusinessValidity::Known { from, until } = &self.valid {
            from.validate().map_err(|_| MemoryError::Invalid)?;
            if let Some(until) = until {
                until.validate().map_err(|_| MemoryError::Invalid)?;
                if until.utc <= from.utc {
                    return Err(MemoryError::Invalid);
                }
            }
        }
        for evidence in &self.evidence {
            evidence.validate().map_err(|_| MemoryError::Invalid)?;
        }
        Ok(())
    }
}
