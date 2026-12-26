//! Phone sync, saved chat, and built-in agent session/method/preparation DTOs.
use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhoneSyncSettings {
    pub listener: Option<String>,
    #[serde(default)]
    pub suggested_listener: Option<String>,
    pub certificate_sha256: Option<String>,
    pub can_pair: bool,
    pub can_grant_capture: bool,
    pub policy_revision: Option<u64>,
    pub pending_approval: Option<PhonePairApproval>,
    pub devices: Vec<PhoneSyncDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatHistoryTurn {
    pub question: String,
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedChatTurn {
    pub id: String,
    pub question: String,
    pub answer: String,
    #[serde(default)]
    pub citations: Vec<ChatCitation>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub tool_steps: Vec<CodexToolStep>,
    #[serde(default)]
    pub workspace_view: Option<serde_json::Value>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_modal_evidence: Vec<CrossModalEvidenceItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_modal_links: Vec<CrossModalLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decision_evolutions: Vec<DecisionEvolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_commitments: Vec<OpenCommitment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followups: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedChatSession {
    pub id: String,
    pub title: String,
    pub backend: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default)]
    pub turns: Vec<SavedChatTurn>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub custom_title: bool,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhonePairApproval {
    pub request: RunId,
    pub device: DeviceId,
    pub public_key_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sas_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhoneSyncDevice {
    pub device: DeviceId,
    pub generation: u64,
    pub public_key_sha256: String,
    pub latest_control: Option<PhoneControlObservation>,
    pub capture_until: Option<TimeMark>,
    #[serde(default)]
    pub persistent_sync: bool,
    pub stored_sources: u64,
    pub processed_sources: u64,
    pub confirmed_purge_batches: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PhoneControlObservation {
    pub version: u64,
    pub observed: String,
    pub received_at: TimeMark,
    pub matches_current: bool,
    pub last_sequence: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PhonePairCode {
    pub code: String,
    #[serde(default)]
    pub short_code: String,
    pub expires_in_seconds: u32,
}
impl std::fmt::Debug for PhonePairCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhonePairCode")
            .field("expires_in_seconds", &self.expires_in_seconds)
            .finish_non_exhaustive()
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinTurn {
    pub id: RunId,
    pub question: String,
    pub answer: String,
    pub state: String,
    pub citations: Vec<ChatCitation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_modal_evidence: Vec<CrossModalEvidenceItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_modal_links: Vec<CrossModalLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decision_evolutions: Vec<DecisionEvolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_commitments: Vec<OpenCommitment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub followups: Vec<String>,
    pub tool_calls: u32,
    #[serde(default)]
    pub model_requests: u32,
    #[serde(default)]
    pub steps: Vec<BuiltinToolStep>,
    #[serde(default)]
    pub failure: Option<BuiltinRunFailure>,
    #[serde(default)]
    pub failure_detail: Option<BuiltinFailureDetail>,
    #[serde(default)]
    pub query_scope: Option<BuiltinQueryScope>,
    #[serde(default)]
    pub can_record_preparation_exception: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum BuiltinScopeChoice { Automatic, General, Project { project: EntityId } }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinQueryScope { pub revision:u64, pub choice:BuiltinScopeChoice, pub label:String, pub events:Vec<BuiltinEventReference>, pub read_only:bool, pub can_adjust:bool }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinTurnTarget {
    pub turn: RunId,
    pub scope_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinEventReference {pub id:EntityId,pub label:String}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum BuiltinToolKind { MemorySearch, FindConfirmedMethods, SelectPreparationTask, ReadMemorySource, ListSessionDocuments, ReadSessionDocument, ReadSelectedWindow, ObserveWindowControls, ActOnWindowControl, WriteMarkdown, WriteDocx, ListAgentSkills, ReadAgentSkill, Unknown }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum BuiltinStepState { Running, WaitingApproval, Completed, Failed, Cancelled }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum BuiltinStepFailure { Denied, Invalid, Unavailable, Stale, NotApproved, Interrupted }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinToolStep { pub id:RunId, pub tool:BuiltinToolKind, pub state:BuiltinStepState, pub failure:Option<BuiltinStepFailure>, #[serde(default)] pub method:Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub query:Option<String>, #[serde(default, skip_serializing_if = "Option::is_none")] pub hit_count:Option<u32>, #[serde(default, skip_serializing_if = "Option::is_none")] pub summary:Option<String> }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum BuiltinRunFailure { Unavailable, RejectedResponse, TimedOut, BudgetExhausted, AgentFailed }
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinFailureDetail { pub code:String, pub http_status:Option<u16> }
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinSession {
    #[serde(default)]
    pub preparation: Option<Box<BuiltinPreparation>>,
    pub id: RunId,
    pub snapshot_revision: u64,
    pub mode: String,
    pub mode_revision: u64,
    pub busy: bool,
    pub turns: Vec<BuiltinTurn>,
    pub context_cleared: bool,
    pub approval: Option<BuiltinApproval>,
    pub artifacts: Vec<BuiltinArtifact>,
    pub version_choice: Option<BuiltinVersionChoice>,
    #[serde(default)]
    pub window: Option<BuiltinWindowScope>,
    #[serde(default)]
    pub documents: Vec<BuiltinDocument>,
    #[serde(default)]
    pub related_processing: Option<Box<BuiltinRelatedProcessing>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub method_options: Vec<BuiltinMethodOption>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinMethodOption {
    pub id: RunId,
    pub revision: RevisionRef,
    pub title: String,
    pub purpose: String,
    pub project: Option<EntityId>,
    pub audience: Option<String>,
    pub parameters: Vec<BuiltinMethodParameter>,
    pub prerequisites: Vec<BuiltinMethodCondition>,
    pub exceptions: Vec<BuiltinMethodCondition>,
    pub components: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinMethodParameter {
    pub key: String,
    pub label: String,
    pub value_type: String,
    pub required: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinMethodCondition {
    pub key: String,
    pub label: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodInput {
    pub option: RunId,
    pub project: Option<EntityId>,
    pub audience: Option<String>,
    pub parameters: Vec<BuiltinMethodValue>,
    pub prerequisites: Vec<BuiltinMethodCheck>,
    pub exceptions: Vec<BuiltinMethodCheck>,
    pub component_versions: std::collections::BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodValue {
    pub key: String,
    pub value: BuiltinMethodValueKind,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BuiltinMethodValueKind {
    Text { value: String },
    Entity { value: EntityId },
    Period { value: TimeRange },
    Document { value: RunId },
    Boolean { value: bool },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodCheck {
    pub key: String,
    pub confirmed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodDefinition {
    pub title: String,
    pub purpose: String,
    pub project: Option<EntityId>,
    pub audience: Option<String>,
    pub parameters: Vec<BuiltinMethodParameter>,
    pub steps: Vec<BuiltinMethodStep>,
    pub prerequisites: Vec<String>,
    pub exceptions: Vec<BuiltinMethodException>,
    pub versions: Vec<BuiltinMethodVersion>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodStep {
    pub instruction: String,
    pub verification: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodException {
    pub condition: String,
    pub response: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodVersion {
    pub component: String,
    pub version: String,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinMethodReview {
    Confirm,
    Disable,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinMethodEntry {
    pub revision: RevisionRef,
    pub state: String,
    pub project_label: Option<String>,
    pub definition: BuiltinMethodDefinition,
    #[serde(default)]
    pub provenance: Option<BuiltinMethodProvenance>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinMethodProvenance {
    pub model: String,
    pub steps: Vec<Vec<BuiltinPreparationExample>>,
    pub exceptions: Vec<Vec<BuiltinPreparationExample>>,
    pub unknowns: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinPreparationExample {
    pub id: EntityId,
    pub kind: String,
    pub label: String,
    pub occurred: OccurrenceTime,
    pub project_label: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinMethodModel {
    pub provider: memoweave_model_gateway::llm_settings::LlmProvider,
    pub name: String,
    pub external: bool,
    pub agent_revision: u64,
    pub model_revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinMethodExtraction {
    pub operation: JobId,
    pub examples: Vec<EntityId>,
    pub purpose: String,
    pub expected_policy: u64,
    pub expected_agent: u64,
    pub expected_model: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinPreparation {
    pub task: EntityId,
    pub task_revision: RevisionRef,
    pub title: String,
    pub formats: Vec<String>,
    pub verified_formats: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_format: Option<String>,
    pub state: String,
    pub task_state: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinRelatedProcessing {
    pub ticket:RunId,
    pub phase:String,
    pub items:Vec<BuiltinProcessingItem>,
    pub incomplete:bool,
    pub relation_uncertain:bool,
    #[serde(default)]
    pub gaps:Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinProcessingItem {
    pub id:RunId,pub label:String,pub state:String,pub phase:String,pub pending:bool,pub ready:bool,pub can_wait:bool,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub enum ProcessingDecision {Wait,ContinueCurrent,CancelRequest}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinDocument {
    pub id: RunId,
    pub name: String,
    pub purpose: ImportUse,
    pub units: u32,
    pub gaps: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinWindowScope {
    pub revision: u64,
    pub ready: bool,
    pub selected_label: Option<String>,
    pub observations: u32,
    #[serde(default)]
    pub control_ready: bool,
    #[serde(default)]
    pub control_allowed: bool,
    #[serde(default)]
    pub control_blocked: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinVersionChoice {
    pub ticket: RunId,
    pub snapshot_sha256: String,
    pub groups: Vec<Vec<BuiltinVersionMember>>,
    pub complete: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinVersionMember {
    pub member: memoweave_ingestion::document_version_rules::VersionMember,
    pub preview: String,
    pub preview_truncated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinApproval {
    pub ticket: RunId,
    pub tool: String,
    pub name: String,
    pub preview: String,
    pub parameters_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinArtifact {
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub publication:Option<BuiltinCopyPublication>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub input_binding_sha256:Option<String>,
    pub id: RunId,
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct BuiltinCopyPublication {#[serde(default)] pub registration_timing:Option<BuiltinCopyTiming>,pub state:String,pub work_event:Option<EntityId>,pub source:Option<SourceRef>,pub temporary:bool,pub code:Option<String>}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuiltinCopyTiming {pub elapsed_ms:u64,pub input_checks:u64,pub input_check_ms:u64,pub max_input_check_ms:u64}
