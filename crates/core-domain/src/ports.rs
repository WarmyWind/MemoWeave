//! Data-only ports keep lifecycle/context orchestration out of business module dependencies.
use crate::types::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AccessScope {
    pub grant_id: GrantId,
    pub epochs: Epochs,
    pub allowed_sources: Vec<SourceRef>,
    pub purpose: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextRequest {
    pub query: String,
    pub scope: AccessScope,
    pub period: Option<TimeRange>,
    pub token_budget: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ContextItem {
    pub revision: RevisionRef,
    pub text: String,
    pub sources: Vec<SourceRef>,
    pub uncertainty: Option<String>,
}

pub trait ContextContributor: Send + Sync {
    fn module_id(&self) -> &'static str;
    fn contribute(&self, request: &ContextRequest) -> Result<Vec<ContextItem>, DomainError>;
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleAction {
    Exclude,
    Delete,
    Reindex,
    Export,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LifecycleCommand {
    pub operation_id: RunId,
    pub action: LifecycleAction,
    pub scope: AccessScope,
    pub targets: Vec<SourceRef>,
    #[serde(default)]
    pub artifacts: LifecycleArtifacts,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleArtifacts {
    BinaryOnly,
    #[default]
    AllArtifacts,
}

/// Legacy apply-only participants claim no new capabilities by default.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct LifecycleCapabilities {
    pub contract_version: u32,
    pub dependencies: bool,
    pub invalidate: bool,
    pub cleanup: bool,
    pub export: bool,
    pub reassess: bool,
    pub binary_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LifecycleDependency {
    pub object_id: EntityId,
    pub revision: Option<RevisionRef>,
    pub sources: Vec<SourceRef>,
    pub canonical_groups: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LifecycleReceipt {
    pub module_id: String,
    pub operation_id: RunId,
    pub applied_epochs: Epochs,
    pub remaining: u64,
    pub complete: bool,
}

/// Data migration only. These closed kinds never include policy grants,
/// credentials, profile keys, execution capabilities or biometric vectors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PortableKind {
    Source,
    Representation,
    Entity,
    Claim,
    Episode,
    Outcome,
    Task,
    Report,
    Procedure,
    ProcedureExample,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PortableObject {
    pub module_id: String,
    pub kind: PortableKind,
    pub revision: RevisionRef,
    pub sources: Vec<SourceRef>,
    pub related_entities: Vec<EntityId>,
    /// A module-owned serializer emits only the corresponding business DTO.
    /// Never serialize a repository, configuration, grant or key container.
    pub body: serde_json::Value,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PortablePage {
    pub objects: Vec<PortableObject>,
    pub next: Option<String>,
}

pub trait LifecycleParticipant: Send + Sync {
    fn module_id(&self) -> &'static str;
    fn capabilities(&self) -> LifecycleCapabilities {
        LifecycleCapabilities::default()
    }
    fn inspect(&self, command: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        Err(DomainError {
            code: ErrorCode::Unsupported,
            message_key: "lifecycle.dependencies.unsupported".into(),
            retryable: false,
            trace_id: command.operation_id,
            field: None,
        })
    }
    fn export(
        &self,
        command: &LifecycleCommand,
        _after: Option<&str>,
        _limit: u32,
    ) -> Result<PortablePage, DomainError> {
        Err(DomainError {
            code: ErrorCode::Unsupported,
            message_key: "lifecycle.export.unsupported".into(),
            retryable: false,
            trace_id: command.operation_id,
            field: None,
        })
    }
    /// Repeating an operation ID must not repeat external effects.
    fn apply(&self, command: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError>;
}
