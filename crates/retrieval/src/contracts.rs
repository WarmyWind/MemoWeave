use memoweave_domain::*;
use memoweave_ingestion::EvidenceRef;
pub use memoweave_ingestion::EvidenceLocator;
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QueryMode {
    Current,
    HistoryExplanation,
    PeriodEnumeration,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuerySpec {
    pub schema_version: u32,
    pub query_id: RunId,
    pub revision: u32,
    pub text: String,
    #[serde(default)]
    pub event_refs: Vec<EventId>,
    pub project_hint: Option<EntityId>,
    pub period: Option<TimeRange>,
    pub known_at: Option<TimeMark>,
    pub use_scope: UseScope,
}
impl QuerySpec {
    pub fn validate(&self) -> Result<(), RetrievalError> {
        if self.schema_version != 1
            || self.revision == 0
            || self.text.trim().is_empty()
            || self.text.len() > 16384
            || self.event_refs.len() > 50
        {
            return Err(RetrievalError::Invalid);
        }
        if self
            .period
            .as_ref()
            .is_some_and(|range| range.validate().is_err())
            || self
                .known_at
                .as_ref()
                .is_some_and(|at| at.validate().is_err())
        {
            return Err(RetrievalError::Invalid);
        }
        Ok(())
    }
    pub fn mode(&self) -> QueryMode {
        if self.period.is_some()
            || ["汇报", "月报", "周报", "总结本月", "总结上月", "期间工作"]
                .iter()
                .any(|word| self.text.contains(word))
        {
            QueryMode::PeriodEnumeration
        } else if self.known_at.is_some()
            || ["为什么", "当时", "那时", "变更原因", "历史", "之前"]
                .iter()
                .any(|word| self.text.contains(word))
        {
            QueryMode::HistoryExplanation
        } else {
            QueryMode::Current
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextGap {
    pub code: String,
    pub description: String,
    pub relevant_sources: Vec<SourceRef>,
    pub competing_objects: Vec<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SelectedEvidence {
    pub reference: EvidenceRef,
    pub exact_text: Option<String>,
    pub canonical_group: String,
    pub uncertainty: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TokenMeasure {
    Exact {
        tokens: u32,
        tokenizer_identity: String,
    },
    ConservativeByteBound {
        maximum_tokens: u32,
    },
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextPackage {
    #[serde(default)]
    pub temporal_basis: Option<ContextTimeBasis>,
    #[serde(default)]
    pub work_events: Vec<ContextWorkEvent>,
    pub schema_version: u32,
    pub package_id: RunId,
    pub query_id: RunId,
    pub query_revision: u32,
    pub mode: QueryMode,
    pub goal: String,
    pub project: Option<EntityId>,
    pub facts: Vec<ContextFact>,
    pub evidence: Vec<SelectedEvidence>,
    pub gaps: Vec<ContextGap>,
    pub conflicts: Vec<Vec<RevisionRef>>,
    pub token_measure: TokenMeasure,
    pub created_at: TimeMark,
    pub expires_at: TimeMark,
    pub epochs: Epochs,
    pub memory_seq: u64,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextTimeBasis {
    pub valid_at: TimeMark,
    pub known_at: TimeMark,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextWorkEvent {
    pub id: EntityId,
    pub actor: Option<EntityId>,
    pub object: Option<RevisionRef>,
    pub stage: String,
    pub evidence_level: String,
    pub contribution: String,
    pub contribution_extent: String,
    pub verification_scope: Option<String>,
    pub occurred: OccurrenceTime,
    pub known_at: TimeMark,
    pub sources: Vec<SourceRef>,
    pub related: Vec<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextFact {
    pub revision: RevisionRef,
    pub text: String,
    pub sources: Vec<SourceRef>,
    pub confirmed_by_user: bool,
    pub verification_scopes: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PeriodPage {
    pub snapshot_memory_seq: u64,
    pub items: Vec<RevisionRef>,
    pub next_cursor: Option<String>,
    pub complete: bool,
    pub gaps: Vec<ContextGap>,
}
#[derive(Debug, thiserror::Error)]
pub enum RetrievalError {
    #[error("retrieval contract rejected")]
    Invalid,
    #[error("retrieval source unavailable")]
    Unavailable,
    #[error("retrieval state changed")]
    Stale,
    #[error("retrieval persistence failed")]
    Persistence,
}
