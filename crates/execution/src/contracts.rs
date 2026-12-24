use memoweave_domain::*;
use memoweave_policy::{Channel, DataRoute, Resource, UseScope};
use memoweave_reporting::ReportAst;
use memoweave_retrieval::{ContextPackage, TokenMeasure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const CODEX_BACKEND_ID: &str = "installed-codex-app-server-v1";
pub const AGY_BACKEND_ID: &str = "installed-agy-acp-v1";
pub const PI_BACKEND_ID: &str = "installed-pi-rpc-v1";
pub const HERMES_BACKEND_ID: &str = "installed-hermes-cli-v1";
pub fn is_supported_backend_id(id: &str) -> bool {
    matches!(
        id,
        CODEX_BACKEND_ID | AGY_BACKEND_ID | PI_BACKEND_ID | HERMES_BACKEND_ID
    )
}
pub fn is_valid_reasoning_level(value: &str) -> bool {
    matches!(
        value,
        "off" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    )
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProbeStatus {
    Ready,
    MissingExecutable,
    MissingAuthentication,
    IncompatibleProtocol,
    UnsupportedCapabilities,
    Unavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackendCapabilities {
    pub structured_drafts: bool,
    pub ephemeral_threads: bool,
    pub interruption: bool,
    pub native_tools: bool,
    pub original_file_edits: bool,
    pub external_delivery: bool,
    pub provider_hard_output_token_limit: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackendDescriptor {
    pub backend_id: String,
    pub harness_version: String,
    pub protocol_sha256: String,
    pub model_provider: String,
    pub model: String,
    pub data_route: DataRoute,
    pub capabilities: BackendCapabilities,
}
impl BackendDescriptor {
    pub fn validate(&self) -> Result<(), ExecutionError> {
        if !is_supported_backend_id(&self.backend_id)
            || self.harness_version.is_empty()
            || self.harness_version.len() > 128
            || self.protocol_sha256.len() != 64
            || !self.protocol_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || self.model.is_empty()
            || self.model.len() > 256
            || self.model_provider.is_empty()
            || self.model_provider.len() > 128
            || !self.capabilities.structured_drafts
            || !self.capabilities.ephemeral_threads
            || self.capabilities.native_tools
            || self.capabilities.original_file_edits
            || self.capabilities.external_delivery
        {
            return Err(ExecutionError::Unsupported);
        }
        // A local harness does not establish offline inference. P0 only registers
        // the existing remote-backed Codex route; no guessed local fallback.
        if !matches!(&self.data_route,DataRoute::External {provider_id} if provider_id==&self.model_provider)
        {
            return Err(ExecutionError::RouteMismatch);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackendProbe {
    pub schema_version: u32,
    pub status: ProbeStatus,
    pub backend: Option<BackendDescriptor>,
    pub gap_codes: Vec<String>,
    pub fixture_artifact_sha256: Option<String>,
}
impl BackendProbe {
    pub fn validate(&self) -> Result<(), ExecutionError> {
        if self.schema_version != 1
            || self.gap_codes.len() > 32
            || self.gap_codes.iter().any(|s| s.is_empty() || s.len() > 128)
        {
            return Err(ExecutionError::Invalid);
        }
        if self.status == ProbeStatus::Ready {
            self.backend
                .as_ref()
                .ok_or(ExecutionError::Invalid)?
                .validate()?;
            if !self.gap_codes.is_empty()
                || self
                    .fixture_artifact_sha256
                    .as_ref()
                    .is_none_or(|h| h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(ExecutionError::Invalid);
            }
        } else if self.gap_codes.is_empty() {
            return Err(ExecutionError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputFormat {
    Markdown,
    Docx,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutionScope {
    pub grant: GrantId,
    pub revision: RevisionRef,
    pub output_root: Resource,
    pub formats: Vec<OutputFormat>,
    pub use_scope: UseScope,
    pub route: DataRoute,
    pub expires_at: TimeMark,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutionRequest {
    pub schema_version: u32,
    pub run: RunId,
    pub backend_id: String,
    pub context: ContextPackage,
    pub scope: ExecutionScope,
    /// Core-generated display stem, never an arbitrary path from the model.
    pub output_stem: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}
impl ExecutionRequest {
    /// Structural validation only. Core must additionally verify actual scope,
    /// POL boot/generation/epochs, every source and context dependencies at use.
    pub fn validate(
        &self,
        backend: &BackendDescriptor,
        now: &TimeMark,
    ) -> Result<(), ExecutionError> {
        backend.validate()?;
        if self.schema_version != 1
            || now.validate().is_err()
            || self.context.created_at.validate().is_err()
            || self.context.expires_at.validate().is_err()
            || self.scope.expires_at.validate().is_err()
            || self.context.schema_version != 1
            || self.backend_id != backend.backend_id
            || self.context.query_revision == 0
            || self.context.goal.trim().is_empty()
            || self.context.goal.len() > 16384
            || self.context.created_at.utc > now.utc
            || now.utc >= self.context.expires_at.utc
            || now.utc >= self.scope.expires_at.utc
            || self.scope.epochs != self.context.epochs
            || self.scope.epochs.validate().is_err()
            || self.scope.use_scope != self.context.use_scope
            || self.scope.revision.number == 0
            || self.scope.revision.number > MAX_WIRE_INTEGER
            || self.scope.output_root.channel != Channel::OutputDirectory
            || self.scope.output_root.id.is_empty()
            || self.scope.output_root.id.len() > 4096
            || self.scope.formats.is_empty()
            || self.scope.formats.len() > 2
            || self.scope.formats.len() == 2 && self.scope.formats[0] == self.scope.formats[1]
            || self.output_stem.trim().is_empty()
            || self.output_stem.chars().count() > 100
            || self.output_stem.contains(['/', '\\', ':', '\0'])
            || self.output_stem.chars().any(|c| c < ' ')
            || self.output_stem == "."
            || self.output_stem == ".."
            || self.context.evidence.len() > 64
            || self.context.memory_seq > MAX_WIRE_INTEGER
            || self
                .reasoning
                .as_deref()
                .is_some_and(|r| !is_valid_reasoning_level(r))
            || [&self.provider, &self.model]
                .into_iter()
                .flatten()
                .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_control))
            || matches!(&self.scope.use_scope,UseScope::RunOnly {run_id} if *run_id!=self.run)
        {
            return Err(ExecutionError::Invalid);
        }
        if self.scope.route != backend.data_route {
            return Err(ExecutionError::RouteMismatch);
        }
        let budget = match self.context.token_measure {
            TokenMeasure::Exact { tokens, .. } => tokens,
            TokenMeasure::ConservativeByteBound { maximum_tokens } => maximum_tokens,
            TokenMeasure::Unknown => return Err(ExecutionError::Invalid),
        };
        if budget == 0 || budget > 12_000 {
            return Err(ExecutionError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Prepared,
    Running,
    AwaitingClarification,
    AwaitingApproval,
    Stopping,
    Stopped,
    Completed,
    Partial,
    Failed,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionBinding {
    pub request_id: RunId,
    pub run: RunId,
    pub scope_revision: RevisionRef,
    pub context_package: RunId,
    pub query_revision: u32,
    pub action_sha256: String,
    pub expires_at: TimeMark,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BackendResponse {
    Clarification {
        binding: DecisionBinding,
        answer_source: SourceRef,
    },
    Decision {
        binding: DecisionBinding,
        approved: bool,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BackendDraft {
    pub ast: ReportAst,
    pub input_package: RunId,
    pub uncertainty: Vec<String>,
}
impl Drop for BackendDraft {
    fn drop(&mut self) {
        use memoweave_reporting::ReportBlock;
        use zeroize::Zeroize;
        self.ast.title.zeroize();
        for block in &mut self.ast.blocks {
            match block {
                ReportBlock::Heading { text, .. } | ReportBlock::Paragraph { text, .. } => {
                    text.zeroize()
                }
                ReportBlock::List { items, .. } => items.iter_mut().for_each(|s| s.zeroize()),
                ReportBlock::Table { headers, rows, .. } => {
                    headers.iter_mut().for_each(|s| s.zeroize());
                    for row in rows {
                        row.iter_mut().for_each(|s| s.zeroize());
                    }
                }
            }
        }
        for source in &mut self.ast.source_index {
            source.label.zeroize();
        }
        self.uncertainty.iter_mut().for_each(|s| s.zeroize());
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackendEvent {
    Started {
        run: RunId,
    },
    ClarificationNeeded {
        binding: DecisionBinding,
        question: String,
        options: Vec<String>,
    },
    ApprovalNeeded {
        binding: DecisionBinding,
        description: String,
    },
    Usage {
        run: RunId,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        estimated: bool,
    },
    StopRequested {
        run: RunId,
    },
    StopAcknowledged {
        run: RunId,
    },
    DraftReady {
        run: RunId,
    },
    Failed {
        run: RunId,
        code: String,
        outcome_unknown: bool,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RunInspection {
    pub run: RunId,
    pub backend_id: String,
    pub status: RunStatus,
    pub context_package: RunId,
    pub scope_revision: RevisionRef,
    pub stop_acknowledged: bool,
    pub artifact_ids: Vec<EntityId>,
    pub gaps: Vec<String>,
}
/// These ports cannot grant authorization. The Root supplies scoped gates and
/// wraps the fixed external transport in MDL's sole egress/budget gateway.
pub trait ExecutionBackend: Send + Sync {
    fn probe(&self) -> Result<BackendProbe, ExecutionError>;
    fn prepare(&self, request: ExecutionRequest) -> Result<RunInspection, ExecutionError>;
    fn start(&self, run: RunId) -> Result<RunInspection, ExecutionError>;
    fn respond(&self, response: BackendResponse) -> Result<RunInspection, ExecutionError>;
    fn cancel(&self, run: RunId) -> Result<RunInspection, ExecutionError>;
    fn inspect(&self, run: RunId) -> Result<RunInspection, ExecutionError>;
    fn collect(&self, run: RunId) -> Result<BackendDraft, ExecutionError>;
}
#[derive(Debug, thiserror::Error)]
pub enum ExecutionError {
    #[error("execution request invalid")]
    Invalid,
    #[error("execution backend unsupported")]
    Unsupported,
    #[error("execution data route mismatch")]
    RouteMismatch,
    #[error("execution permission or revision changed")]
    Stale,
    #[error("execution backend unavailable")]
    Unavailable,
    #[error("execution result is unknown")]
    Unknown,
    #[error("execution storage unavailable")]
    Persistence,
}
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct BackendContract {
    pub probe: BackendProbe,
    pub request: ExecutionRequest,
    pub response: BackendResponse,
    pub event: BackendEvent,
    pub inspection: RunInspection,
    pub draft: BackendDraft,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backend_descriptor_accepts_codex_and_agy_only() {
        let mut desc = BackendDescriptor {
            backend_id: AGY_BACKEND_ID.into(),
            harness_version: "1.5.29".into(),
            protocol_sha256: "a".repeat(64),
            model_provider: "antigravity".into(),
            model: "gemini-4-neon-high".into(),
            data_route: DataRoute::External {
                provider_id: "antigravity".into(),
            },
            capabilities: BackendCapabilities {
                structured_drafts: true,
                ephemeral_threads: true,
                interruption: true,
                native_tools: false,
                original_file_edits: false,
                external_delivery: false,
                provider_hard_output_token_limit: false,
            },
        };
        desc.validate().unwrap();
        desc.backend_id = CODEX_BACKEND_ID.into();
        desc.validate().unwrap();
        desc.backend_id = PI_BACKEND_ID.into();
        desc.validate().unwrap();
        desc.backend_id = HERMES_BACKEND_ID.into();
        desc.validate().unwrap();
        desc.backend_id = "unknown-harness-v1".into();
        assert!(desc.validate().is_err());
    }
}
