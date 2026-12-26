//! Search, control, telemetry, import, timeline, detail, graph, and chat view DTOs.
use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickSearchEvidence {
    pub source: SourceRef,
    pub source_label: String,
    pub exact_text: String,
    pub retrievers: Vec<String>,
    pub score: f64,
    pub event_id: Option<EntityId>,
    pub occurred_at: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickSearchTask {
    pub id: EntityId,
    pub title: String,
    pub state: String,
    pub due_original: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickSearchFact {
    pub id: EntityId,
    pub predicate: String,
    pub summary: String,
    pub state: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickSearchEvent {
    pub id: EntityId,
    pub title: String,
    pub detail: String,
    pub occurred_at: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickSearchResults {
    pub query: String,
    pub semantic_used: bool,
    #[serde(default)]
    pub semantic_available: bool,
    pub elapsed_ms: u64,
    pub evidence: Vec<QuickSearchEvidence>,
    pub tasks: Vec<QuickSearchTask>,
    pub facts: Vec<QuickSearchFact>,
    pub events: Vec<QuickSearchEvent>,
    #[serde(default)]
    pub entities: Vec<QuickSearchEntity>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterMode {
    Local,
    Demo,
    /// Explicit standalone UI contract host. Never attests real work data.
    UiContract,
    Disconnected,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    NotReady,
    Ready,
    Paused,
    WaitingAck,
    Failed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceStatus {
    pub id: String,
    pub label: String,
    pub state: Readiness,
    pub detail: String,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct GlobalControlEndpoint {
    pub id:String,
    pub confirmed:bool,
    pub last_sequence:Option<u64>,
    pub capture_stopped:Option<bool>,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct GlobalControlStatus {
    pub snapshot_revision:u64,
    pub version:u64,
    pub requested:bool,
    pub blocked:bool,
    pub local_confirmed:bool,
    pub persistence:String,
    #[serde(default)]
    pub recovery_required: bool,
    #[serde(default)]
    pub phone_paired: bool,
    pub endpoints:Vec<GlobalControlEndpoint>,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct CaptureControlEndpoint {
    pub id:String,
    pub included:bool,
    pub input_stopped:Option<bool>,
    pub cleanup_finished:Option<bool>,
    pub last_sequence:Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_stop_receipt: Option<AudioStopReceipt>,
    pub error:Option<String>,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct CaptureControlStatus {
    pub snapshot_revision:u64,
    pub version:u64,
    pub paused:bool,
    pub local_confirmed:bool,
    pub blocked_by_emergency:bool,
    #[serde(default)]
    pub phone_paired: bool,
    pub endpoints:Vec<CaptureControlEndpoint>,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum DataDeletionSelection {
    Source { source:SourceRef, original_only:bool },
    Event { event:EntityId },
    Observation { episode: EntityId },
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct DataSourceRow {pub source:SourceRef,pub label:String,pub recorded_at:String}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct DataControlSettings {
    pub work_days:u32,pub audio_days:u32,pub execution_days:u32,pub diagnostic_days:u32,
    pub retention_revision:u64,pub sources:Vec<DataSourceRow>,pub next:Option<SourceRef>,pub source_count:u32,
    pub remote_inventory_available:bool,pub backup_inventory_available:bool,
    pub recent_deletions:Vec<DataChangeProgress>,
    #[serde(default)]
    pub recent_retentions:Vec<DataChangeProgress>,
    #[serde(default)]
    pub managed_backups:Vec<DataManagedBackup>,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct DataManagedBackup {
    pub backup_id:RunId,pub operation:RunId,pub created_at:String,pub source_count:u32,
    pub object_count:u32,pub original_count:u32,pub key_invalidated:bool,
    #[serde(default)]
    pub invalidation_pending:bool,
    #[serde(default)]
    pub read_until:Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupRecoveryStatus {
    AwaitingCurrentControl,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct DataBackupCopy {pub backup_id:RunId,pub key_invalidated:bool}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct DataImpactPreview {
    pub token:RunId,pub kind:String,pub label:String,pub source_count:u32,pub due_records:u32,
    pub current_work_days:u32,pub next_work_days:Option<u32>,pub independent_files:u32,
    pub samples:Vec<DataSourceRow>,pub more_sources:bool,pub remote_inventory_available:bool,pub backup_inventory_available:bool,
    #[serde(default)]
    pub device_copies:Vec<DataDeviceCopy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_devices: Option<Vec<DataRetentionDevice>>,
    #[serde(default)]
    pub backup_copies:Vec<DataBackupCopy>,
    #[serde(default)]
    pub original_count:u32,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct DataDeviceCopy {
    pub device:DeviceId,pub trust_generation:u64,pub unpaired:bool,
    pub target_count:u32,pub confirmed_targets:u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataRetentionDevice {
    pub device: DeviceId,
    pub trust_generation: u64,
    pub unpaired: bool,
    pub tasks_confirmed: bool,
    pub timeline_confirmed: bool,
}
#[derive(Debug,Clone,Serialize,Deserialize)]
pub struct DataChangeProgress {
    pub token:RunId,pub kind:String,pub read_restricted:bool,pub local_cleanup_complete:bool,
    pub pending:Vec<String>,pub independent_files:u32,pub work_days:u32,
    pub pending_devices:u32,pub pending_backups:u32,pub completed_local:Vec<String>,
    pub remote_inventory_available:bool,pub backup_inventory_available:bool,
    #[serde(default)]
    pub device_copies:Vec<DataDeviceCopy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention_devices: Option<Vec<DataRetentionDevice>>,
    #[serde(default)]
    pub backup_copies:Vec<DataBackupCopy>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopStatus {
    pub mode: AdapterMode,
    pub today: String,
    pub timezone: String,
    pub core_ready: bool,
    #[serde(default)]
    pub memory_ready: bool,
    #[serde(default)]
    pub global_stopped: bool,
    pub chat_ready: bool,
    pub detail: String,
    pub sources: Vec<SourceStatus>,
    pub initial_event: Option<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySettings {
    pub enabled: bool,
    pub policy_revision: u64,
    pub cleanup_pending: bool,
    pub work_days: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OwnerProfile {
    pub display_name: Option<String>,
    pub revision: Option<RevisionRef>,
    pub policy_revision: u64,
    pub editable: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkProcessingReceipt {
    pub job: JobId,
    pub source: SourceRef,
    pub source_revision: RevisionRef,
    pub processed_units: u32,
    pub skipped_units: u32,
    pub candidates: u32,
    #[serde(default)]
    pub processing_warnings: Vec<String>,
    pub complete: bool,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_identity: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkCandidatePreview {
    pub id: EntityId,
    pub goal: String,
    pub due_original: Option<String>,
    pub reasons: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticBuildReceipt {
    pub job: JobId,
    pub generation: RunId,
    pub sources: u32,
    pub documents: u64,
    pub vectors: u64,
    pub pending_sources: u32,
    pub partial_sources: u32,
    pub elapsed_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CodexExecutionMode {
    ReadOnly,
    #[default]
    RequestApproval,
    FullAccess,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexToolStep {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub status: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexApprovalRequest {
    pub request_id: String,
    pub method: String,
    pub summary: String,
    pub details: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBudgetView {
    pub account: String,
    pub harness_id: String,
    pub spent: u64,
    pub reserved: u64,
    pub limit: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u64>,
    pub unlimited: bool,
    pub reset_period: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reset_at: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSettings {
    pub background_enabled: bool,
    pub background_provider: Option<String>,
    #[serde(default)]
    pub memory_enabled: bool,
    #[serde(default)]
    pub execution_mode: CodexExecutionMode,
    #[serde(default)]
    pub workspace_label: String,
    #[serde(default)]
    pub workspace_custom: bool,
    pub configuration_state: String,
    pub configured: bool,
    pub enabled: bool,
    pub provider: Option<String>,
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_models: Vec<memoweave_model_gateway::agent_discovery::AgentModelOption>,
    pub policy_revision: u64,
    pub cleanup_pending: bool,
    pub token_limit: u64,
    pub spent: u64,
    pub reserved: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<AgentBudgetView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harness_budgets: Vec<AgentBudgetView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reauth_command: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageDailyBucket {
    pub date: String,
    pub turns: u64,
    pub succeeded_turns: u64,
    pub warm_reused_turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub median_latency_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageHarnessBucket {
    pub harness: String,
    pub model: String,
    pub turns: u64,
    pub succeeded_turns: u64,
    pub warm_reused_turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub median_latency_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageTelemetrySummary {
    pub days: u32,
    pub total_turns: u64,
    pub succeeded_turns: u64,
    pub warm_reused_turns: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub median_latency_ms: u64,
    pub daily: Vec<UsageDailyBucket>,
    pub by_harness: Vec<UsageHarnessBucket>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportSelection {
    pub id: RunId,
    pub name: String,
    pub bytes: u64,
    pub format: String,
    pub expires_in_seconds: u64,
}
pub use memoweave_ingestion::gap_reasons::ImportGapReason as ImportGapReasonView;
pub use memoweave_ingestion::import_selection::{
    BatchFileAlias, BatchFileSelection, BatchSelection, BatchSelectionIssue,
};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportUse {
    Background,
    Template,
    ThisQuestion,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportAdoption {
    pub id: RunId,
    pub name: String,
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub purpose: ImportUse,
    pub state: String,
    pub units: u32,
    pub gaps: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gap_reasons: Vec<ImportGapReasonView>,
    pub processing_ms: u64,
    #[serde(default)]
    pub temporary_run: Option<RunId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimelineItem {
    pub id: EntityId,
    pub occurred_at: TimeMark,
    pub title: String,
    pub detail: String,
    pub source_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframe_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_model: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarDay {
    pub date: String,
    pub records: u32,
    pub coverage_known: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailContext {
    Event,
    Observation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailAvailability {
    pub state: String,
    pub reason: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailPerson {
    pub id: EntityId,
    pub name: String,
    pub status: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailUnit {
    pub id: RunId,
    pub label: String,
    pub text: String,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub speaker: Option<DetailPerson>,
    pub identity_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_review_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_cluster_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_claimed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_role: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessTuningPref {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordReplacementProvenance {
    pub unit_index: usize,
    pub from: String,
    pub to: String,
    pub start_char: usize,
    pub end_char: usize,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailSource {
    pub id: RunId,
    pub label: String,
    pub source_kind: String,
    pub source_revision: String,
    pub original_time: String,
    pub availability: std::collections::BTreeMap<String, DetailAvailability>,
    pub units: Vec<DetailUnit>,
    pub truncated: bool,
    pub media_handle: Option<RunId>,
    pub media_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_asr_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hotword_replacements: Vec<HotwordReplacementProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting_app: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphFactDetail {
    pub state: String,
    pub predicate: String,
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
    pub confirmed_fields: Vec<String>,
    pub recorded_at: String,
    pub effective_time: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphNodeDetail {
    pub node: memoweave_memory_graph::GraphNode,
    pub version: String,
    pub fact: Option<GraphFactDetail>,
    pub sources: Vec<DetailSource>,
    pub sources_truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphFocus {
    pub node: String,
    pub hops: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphEvidenceOrigin {
    WorkRecord,
    ImportReceipt,
    Observation,
    TextRule,
    SharedObservation,
    SharedSource,
    UserReview,
    ModelSuggestion,
    UserStatement,
    ToolObservation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphEdgeDetail {
    pub edge: memoweave_memory_graph::EvidenceEdge,
    pub from_label: String,
    pub to_label: String,
    pub origin: GraphEvidenceOrigin,
    pub sources: Vec<DetailSource>,
    pub sources_truncated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetailTask {
    pub id: EntityId,
    pub title: String,
    pub state: String,
    pub requester: Option<DetailPerson>,
    pub assignee: Option<DetailPerson>,
    pub due_original: Option<String>,
    pub protected_fields: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventDetail {
    pub id: EntityId,
    pub version: String,
    pub stage: String,
    pub level: String,
    pub extent: String,
    pub project: Option<DetailPerson>,
    pub actor: Option<DetailPerson>,
    pub contribution: String,
    pub summary: Option<String>,
    pub sources: Vec<DetailSource>,
    pub tasks: Vec<DetailTask>,
    pub tasks_available: bool,
    pub missing_sources: u32,
    pub review_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframe_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_model: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossModalEvidenceItem {
    pub id: String,
    /// `"document" | "voice" | "screen" | "bookmark"`
    pub modality: String,
    pub title: String,
    pub excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_ms: Option<i64>,
    pub source_label: String,
    pub citation_tag: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_node_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub correlation_reasons: Vec<String>,
    #[serde(default)]
    pub relevance_score: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossModalLink {
    pub modality_a: String,
    pub item_a_id: String,
    pub modality_b: String,
    pub item_b_id: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_delta_minutes: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionSnapshot {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub modality: String,
    pub value: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionEvolution {
    pub subject: String,
    pub dimension: String,
    /// `"superseded" | "retracted" | "contradiction"`
    pub status: String,
    pub previous: DecisionSnapshot,
    pub latest: DecisionSnapshot,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenCommitment {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub source_id: String,
    pub source_label: String,
    pub modality: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_date: Option<String>,
    pub evidence_quote: String,
    #[serde(default)]
    pub confidence: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatCitation {
    pub id: String,
    pub label: String,
    pub text: String,
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub correlation_reasons: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: RunId,
    pub state: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_detail: Option<String>,
    pub answer: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_mode: Option<CodexExecutionMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_steps: Vec<CodexToolStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approval: Option<CodexApprovalRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_summary: Option<String>,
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
    pub query_revision: u32,
    pub can_adjust: bool,
    pub scope_label: String,
}

pub const UI_FONT_SIZE_MIN_PX: u8 = 12;
pub const UI_FONT_SIZE_MAX_PX: u8 = 22;
pub const UI_FONT_SIZE_DEFAULT_PX: u8 = 14;

fn default_ui_mode() -> String {
    "light".into()
}
fn default_ui_shape() -> String {
    "stacked".into()
}
fn default_ui_primary() -> String {
    "#1D6FD8".into()
}
fn default_ui_secondary() -> String {
    "#0F7B6C".into()
}
fn default_ui_font_size_px() -> u8 {
    UI_FONT_SIZE_DEFAULT_PX
}

pub fn normalize_ui_hex_color(value: &str) -> Option<String> {
    let raw = value.trim();
    let hex = raw.strip_prefix('#').unwrap_or(raw);
    if !matches!(hex.len(), 3 | 6) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let upper = hex.to_ascii_uppercase();
    if upper.len() == 3 {
        let mut out = String::with_capacity(7);
        out.push('#');
        for ch in upper.chars() {
            out.push(ch);
            out.push(ch);
        }
        Some(out)
    } else {
        Some(format!("#{upper}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPreferences {
    #[serde(default = "default_ui_mode")]
    pub mode: String,
    #[serde(default = "default_ui_shape")]
    pub shape: String,
    #[serde(default = "default_ui_primary")]
    pub primary: String,
    #[serde(default = "default_ui_secondary")]
    pub secondary: String,
    #[serde(default = "default_ui_font_size_px")]
    pub font_size_px: u8,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            mode: default_ui_mode(),
            shape: default_ui_shape(),
            primary: default_ui_primary(),
            secondary: default_ui_secondary(),
            font_size_px: UI_FONT_SIZE_DEFAULT_PX,
        }
    }
}

impl UiPreferences {
    pub fn normalized(&self) -> Result<Self, UiError> {
        let mode = self.mode.trim().to_ascii_lowercase();
        if !matches!(mode.as_str(), "light" | "dark" | "system") {
            return Err(error(
                "invalid_ui_preferences",
                "界面明暗模式仅支持 light、dark 或 system。",
            ));
        }
        let shape = self.shape.trim().to_ascii_lowercase();
        if !matches!(shape.as_str(), "stacked" | "cut" | "round") {
            return Err(error(
                "invalid_ui_preferences",
                "界面控件形态仅支持 stacked、cut 或 round。",
            ));
        }
        let primary = normalize_ui_hex_color(&self.primary).ok_or_else(|| {
            error("invalid_ui_preferences", "主色必须是有效的十六进制颜色（如 #1D6FD8）。")
        })?;
        let secondary = normalize_ui_hex_color(&self.secondary).ok_or_else(|| {
            error("invalid_ui_preferences", "辅色必须是有效的十六进制颜色（如 #0F7B6C）。")
        })?;
        let font_size_px = if self.font_size_px == 0 {
            UI_FONT_SIZE_DEFAULT_PX
        } else {
            self.font_size_px
                .clamp(UI_FONT_SIZE_MIN_PX, UI_FONT_SIZE_MAX_PX)
        };
        Ok(Self {
            mode,
            shape,
            primary,
            secondary,
            font_size_px,
        })
    }
}
