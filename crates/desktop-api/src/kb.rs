//! SQLite-backed Knowledge Base CRUD, Smart Curation, Smart Archiving & Export contracts.
use memoweave_domain::{EntityId, SourceRef};
use serde::{Deserialize, Serialize};

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KbArchiveMode {
    #[default]
    Active,
    Archived,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbGraphNode {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_bucket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_reason: Option<String>,
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_label: Option<String>,
    #[serde(default)]
    pub availability: String,
    #[serde(default)]
    pub evidence_count: u32,
    #[serde(default)]
    pub matched: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbGraphEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub relation: String,
    pub relation_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub status: String,
    pub evidence_key: String,
    #[serde(default)]
    pub count: u32,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbGraphSnapshot {
    pub nodes: Vec<KbGraphNode>,
    pub edges: Vec<KbGraphEdge>,
    #[serde(default)]
    pub matched_ids: Vec<String>,
    pub total_active_nodes: u32,
    pub total_archived_nodes: u32,
    pub duplicate_groups_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbGraphQuery {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub archive_mode: KbArchiveMode,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub person_id: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub include_unverified: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbCreateNodeInput {
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub identity: Option<String>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbUpdateNodeInput {
    pub node_id: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub aliases: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub project_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub role: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub identity: Option<Option<String>>,
    #[serde(default)]
    pub verified: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbCreateEdgeInput {
    pub source_id: String,
    pub target_id: String,
    #[serde(default)]
    pub relation: Option<String>,
    pub relation_label: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbUpdateEdgeInput {
    pub edge_id: String,
    #[serde(default)]
    pub relation: Option<String>,
    #[serde(default)]
    pub relation_label: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub note: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbDeleteResult {
    pub deleted_id: String,
    pub restore_token: String,
    #[serde(default)]
    pub cascaded_edges: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbTimelineEntry {
    pub id: EntityId,
    pub entry_type: String,
    pub source_type: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub occurred_date: String,
    #[serde(default)]
    pub occurred_time: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_label: Option<String>,
    #[serde(default)]
    pub person_ids: Vec<String>,
    #[serde(default)]
    pub person_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_status: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_bucket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<SourceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    #[serde(default)]
    pub editable: bool,
    #[serde(default)]
    pub deletable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframe_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual_model: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbTimelineQuery {
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub date_start: Option<String>,
    #[serde(default)]
    pub date_end: Option<String>,
    #[serde(default)]
    pub month: Option<String>,
    #[serde(default)]
    pub source_types: Vec<String>,
    #[serde(default)]
    pub entry_types: Vec<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub person_id: Option<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub archive_mode: KbArchiveMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbFacetOption {
    pub id: String,
    pub label: String,
    pub count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbTimelineSnapshot {
    pub items: Vec<KbTimelineEntry>,
    pub active_dates: Vec<String>,
    pub projects: Vec<KbFacetOption>,
    pub people: Vec<KbFacetOption>,
    pub tags: Vec<KbFacetOption>,
    pub total_active: u32,
    pub total_archived: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped_active: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped_archived: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbCreateTimelineEntryInput {
    pub entry_type: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub occurred_date: String,
    #[serde(default)]
    pub occurred_time: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub person_ids: Vec<String>,
    #[serde(default)]
    pub todo_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbUpdateTimelineEntryInput {
    pub entry_id: EntityId,
    #[serde(default)]
    pub entry_type: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub occurred_date: Option<String>,
    #[serde(default)]
    pub occurred_time: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub project_id: Option<Option<String>>,
    #[serde(default)]
    pub person_ids: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub todo_status: Option<Option<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbDuplicateGroup {
    pub suggested_keep_id: String,
    pub suggested_keep_label: String,
    pub member_ids: Vec<String>,
    pub member_labels: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbCurateGraphResult {
    pub created_nodes: Vec<KbGraphNode>,
    pub created_edges: u32,
    pub linked_islands: u32,
    pub duplicate_groups: Vec<KbDuplicateGroup>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbMergeNodesResult {
    pub kept_node: KbGraphNode,
    pub merged_ids: Vec<String>,
    pub rewired_edges: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbCurateTimelineResult {
    pub digest_entry: KbTimelineEntry,
    pub clustered_count: u32,
    pub extracted_decisions: u32,
    pub extracted_todos: u32,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KbArchiveTarget {
    pub target_kind: String,
    pub target_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbArchiveSuggestion {
    pub target_kind: String,
    pub target_id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_date: Option<String>,
    pub reason: String,
    pub archive_bucket: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbArchiveMutationResult {
    pub archived: bool,
    pub affected: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_bucket: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbExportResult {
    pub format: String,
    pub filename: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
    pub node_count: u32,
    pub timeline_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuickSearchEntity {
    pub id: String,
    pub node_id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub archived: bool,
    pub target_view: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbGroomProposal {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub summary: String,
    pub payload: serde_json::Value,
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbGroomSnapshot {
    pub pending_count: u32,
    pub total_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_model_hint: Option<String>,
    pub proposals: Vec<KbGroomProposal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbGroomRunResult {
    pub created_count: u32,
    pub pending_count: u32,
    pub skipped_by_watermark: bool,
    pub used_deep_model: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_note: Option<String>,
    pub summary: String,
    pub proposals: Vec<KbGroomProposal>,
}

fn default_true_kb() -> bool {
    true
}
fn default_daily_hm() -> String {
    "18:30".into()
}
fn default_weekly_weekday() -> u8 {
    1
}
fn default_weekly_hm() -> String {
    "09:00".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserMemoryProfile {
    #[serde(default = "default_true_kb")]
    pub enabled: bool,
    #[serde(default)]
    pub display_role: String,
    #[serde(default)]
    pub reporting_style: String,
    #[serde(default)]
    pub focus_projects: Vec<String>,
    #[serde(default)]
    pub domain_glossary: Vec<String>,
    #[serde(default)]
    pub custom_preferences: String,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl Default for UserMemoryProfile {
    fn default() -> Self {
        Self {
            enabled: true,
            display_role: String::new(),
            reporting_style: String::new(),
            focus_projects: Vec::new(),
            domain_glossary: Vec::new(),
            custom_preferences: String::new(),
            updated_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefingSettings {
    #[serde(default)]
    pub daily_enabled: bool,
    #[serde(default = "default_daily_hm")]
    pub daily_hm: String,
    #[serde(default)]
    pub weekly_enabled: bool,
    #[serde(default = "default_weekly_weekday")]
    pub weekly_weekday: u8,
    #[serde(default = "default_weekly_hm")]
    pub weekly_hm: String,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl Default for BriefingSettings {
    fn default() -> Self {
        Self {
            daily_enabled: false,
            daily_hm: default_daily_hm(),
            weekly_enabled: false,
            weekly_weekday: default_weekly_weekday(),
            weekly_hm: default_weekly_hm(),
            updated_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkBriefing {
    pub id: String,
    pub kind: String,
    pub period_label: String,
    pub title: String,
    pub summary_md: String,
    #[serde(default)]
    pub progress_items: Vec<String>,
    #[serde(default)]
    pub open_todos: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub deadlines: Vec<String>,
    #[serde(default)]
    pub refined_by_ai: bool,
    #[serde(default)]
    pub dismissed: bool,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct KbUndoState {
    pub can_undo: bool,
    pub can_redo: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redo_label: Option<String>,
    pub undo_depth: u32,
    pub redo_depth: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioAttributionOption {
    pub id: String,
    pub label: String,
    /// `"link_project" | "standalone" | "create_project"`.
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingAudioAttribution {
    pub id: String,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_entry_id: Option<String>,
    pub transcript_excerpt: String,
    pub recorded_at: String,
    /// `"auto_linked" | "standalone_archived" | "pending_confirm" | "user_confirmed"`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_project_title: Option<String>,
    pub confidence: f32,
    pub options: Vec<AudioAttributionOption>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioAttributionResolution {
    pub id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_project_title: Option<String>,
    pub pending_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderImportOption {
    pub id: String,
    pub label: String,
    pub description: String,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportClarificationQuestion {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub examples: Vec<String>,
    pub options: Vec<FolderImportOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderLargeFileItem {
    pub rel_path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub ext: String,
    pub parent_group: String,
    #[serde(default)]
    pub is_data_dump: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderClusterGroup {
    pub id: String,
    pub canonical_name: String,
    /// `"project" | "knowledge" | "unrelated" | "ambiguous" | "noise"`.
    pub category: String,
    /// `"high" | "medium" | "low"`.
    pub importance: String,
    pub file_count: u32,
    pub parseable_count: u32,
    pub total_bytes: u64,
    pub large_file_count: u32,
    #[serde(default)]
    pub merged_from: Vec<String>,
    #[serde(default)]
    pub sub_topics: Vec<String>,
    #[serde(default)]
    pub sample_files: Vec<String>,
    pub rationale: String,
    #[serde(default)]
    pub default_include: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_modified_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_modified_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dominant_period: Option<String>,
    #[serde(default)]
    pub is_historical: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderImportPlan {
    pub plan_id: String,
    pub root_path: String,
    pub root_name: String,
    pub large_file_threshold_mb: u64,
    pub scan_elapsed_ms: u64,
    pub total_dirs: u32,
    pub total_files: u32,
    pub total_bytes: u64,
    pub parseable_files: u32,
    pub noise_files: u32,
    pub noise_bytes: u64,
    #[serde(default)]
    pub large_files: Vec<FolderLargeFileItem>,
    #[serde(default)]
    pub groups: Vec<FolderClusterGroup>,
    pub merged_group_count: u32,
    #[serde(default)]
    pub questions: Vec<ImportClarificationQuestion>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderGroupOverride {
    pub group_id: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub include: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderHierarchyNodePreview {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub importance: String,
    pub file_count: u32,
    #[serde(default)]
    pub merged_from: Vec<String>,
    #[serde(default)]
    pub children: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderImportExecutionResult {
    pub plan_id: String,
    pub root_node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<memoweave_domain::RunId>,
    pub projects_created: u32,
    pub knowledge_created: u32,
    pub documents_linked: u32,
    pub edges_created: u32,
    pub indexed_large_files: u32,
    pub skipped_files: u32,
    pub queued_for_parse: u32,
    #[serde(default)]
    pub queue_capped: bool,
    #[serde(default)]
    pub hierarchy_preview: Vec<FolderHierarchyNodePreview>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbChatContextNodeSummary {
    pub id: String,
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbNodesChatContextPayload {
    pub title: String,
    pub node_count: u32,
    pub edge_count: u32,
    pub items: Vec<KbChatContextNodeSummary>,
    pub context_markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbBacklinkItem {
    /// `"node" | "timeline"`.
    pub source_kind: String,
    pub id: String,
    pub title: String,
    pub relation_label: String,
    #[serde(default)]
    pub excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbUnlinkedMentionItem {
    /// `"node" | "timeline"`.
    pub target_kind: String,
    pub target_id: String,
    pub title: String,
    pub matched_term: String,
    #[serde(default)]
    pub excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbHealthNodeBrief {
    pub id: String,
    pub title: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbHealthHubBrief {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub degree: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbHealthDuplicateGroup {
    pub normalized_title: String,
    pub node_ids: Vec<String>,
    pub titles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KbHealthReport {
    pub total_nodes: usize,
    pub total_edges: usize,
    pub total_projects: usize,
    pub total_documents: usize,
    pub total_people: usize,
    pub total_audio_records: usize,
    pub orphan_count: usize,
    pub orphan_rate: f32,
    pub orphan_nodes: Vec<KbHealthNodeBrief>,
    pub top_hubs: Vec<KbHealthHubBrief>,
    pub unlinked_mention_opportunities: usize,
    pub duplicate_title_groups: Vec<KbHealthDuplicateGroup>,
    pub pending_audio_attributions: usize,
    pub watched_folder_count: usize,
    pub health_score: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedFolderItem {
    pub id: String,
    pub path: String,
    pub name: String,
    pub auto_parse_new: bool,
    pub large_file_threshold_mb: u64,
    pub last_scan_ms: i64,
    pub last_added: u32,
    pub last_modified: u32,
    pub last_removed: u32,
    pub total_tracked_files: u32,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedFolderScanSummary {
    pub folder_id: String,
    pub name: String,
    pub path: String,
    pub added: u32,
    pub modified: u32,
    pub removed: u32,
    pub unchanged: u32,
    pub total_tracked_files: u32,
    pub kg_nodes_updated: u32,
    pub kg_edges_updated: u32,
    pub queued_for_parse: u32,
    pub scanned_at_ms: i64,
    #[serde(default)]
    pub added_paths: Vec<String>,
    #[serde(default)]
    pub modified_paths: Vec<String>,
    #[serde(default)]
    pub removed_paths: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceBookmarkItem {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_entry_id: Option<String>,
    pub offset_ms: u64,
    pub label: String,
    /// `"highlight" | "decision" | "action" | "question"`.
    pub category: String,
    #[serde(default)]
    pub note: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbDailyDigestStats {
    pub timeline_count: usize,
    pub active_node_count: usize,
    pub open_commitment_count: usize,
    pub voice_bookmark_count: usize,
    #[serde(default)]
    pub by_entry_type: std::collections::BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbDailyDigestTimelineItem {
    pub id: EntityId,
    pub entry_type: String,
    pub title: String,
    pub body_preview: String,
    pub occurred_date: String,
    pub occurred_time: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_status: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    pub work_date: String,
    pub recency_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbDailyDigestNodeItem {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub work_date: String,
    pub recency_status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbDailyDigestCommitmentItem {
    pub id: EntityId,
    pub title: String,
    pub occurred_date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub todo_status: String,
    pub overdue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbDailyDigestProjectRollup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub project_title: String,
    pub timeline_count: usize,
    pub open_commitment_count: usize,
    pub overdue_commitment_count: usize,
    pub voice_bookmark_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_titles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbDailyDigestView {
    pub current_date: String,
    pub date_from: String,
    pub date_to: String,
    pub days: u8,
    pub stats: KbDailyDigestStats,
    #[serde(default)]
    pub timeline_entries: Vec<KbDailyDigestTimelineItem>,
    #[serde(default)]
    pub active_nodes: Vec<KbDailyDigestNodeItem>,
    #[serde(default)]
    pub open_commitments: Vec<KbDailyDigestCommitmentItem>,
    #[serde(default)]
    pub voice_bookmarks: Vec<VoiceBookmarkItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_rollups: Vec<KbDailyDigestProjectRollup>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub voice_bookmark_rollup: std::collections::BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbCommitmentItem {
    pub id: EntityId,
    /// `"timeline_todo" | "work_task"`
    pub source: String,
    pub title: String,
    pub body_preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub person_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_original: Option<String>,
    pub todo_status: String,
    pub overdue: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recency_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbOpenCommitmentsView {
    pub current_date: String,
    pub status_filter: String,
    pub total_matched: usize,
    pub overdue_count: usize,
    #[serde(default)]
    pub commitments: Vec<KbCommitmentItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbCommitmentCompletedView {
    pub entry: KbTimelineEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_status: Option<String>,
    pub current_status: String,
    pub undo_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbWeaveCostEstimate {
    pub scope: String,
    pub total_items: u32,
    pub cached_items: u32,
    pub pending_items: u32,
    pub estimated_input_tokens: u64,
    pub estimated_output_tokens: u64,
    pub estimated_total_tokens: u64,
    pub estimated_llm_calls: u32,
    pub estimated_duration_secs: u64,
    pub backend_label: String,
    pub is_local_model: bool,
    pub llm_ready: bool,
    pub high_cost_warning: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbWeaveRunStatusView {
    pub run_id: String,
    pub mode: String,
    pub status: String,
    pub stage: String,
    pub backend_label: String,
    pub estimated_tokens: u64,
    pub max_token_budget: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub llm_calls: u32,
    pub total_items: u32,
    pub completed_items: u32,
    pub nodes_upserted: u32,
    pub edges_upserted: u32,
    pub workstreams_upserted: u32,
    pub insights_created: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub started_ms: i64,
    pub updated_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbWorkstreamMilestone {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbWorkstreamItem {
    pub id: String,
    pub title: String,
    pub workstream_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cadence: Option<String>,
    pub health_status: String,
    pub summary_md: String,
    pub current_state: String,
    #[serde(default)]
    pub milestones: Vec<KbWorkstreamMilestone>,
    #[serde(default)]
    pub member_node_ids: Vec<String>,
    #[serde(default)]
    pub key_people_ids: Vec<String>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_ms: Option<i64>,
    pub last_activity_ms: i64,
    pub origin: String,
    pub user_pinned: bool,
    pub archived: bool,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KbWeaveInsightItem {
    pub id: String,
    pub kind: String,
    pub severity: String,
    pub confidence: f64,
    pub title: String,
    pub summary: String,
    pub action_suggestion: String,
    #[serde(default)]
    pub workstream_ids: Vec<String>,
    #[serde(default)]
    pub related_node_ids: Vec<String>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_from_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until_ms: Option<i64>,
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbWorkstreamsView {
    #[serde(default)]
    pub workstreams: Vec<KbWorkstreamItem>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KbWeaveInsightsView {
    #[serde(default)]
    pub insights: Vec<KbWeaveInsightItem>,
    pub total: usize,
    pub active_count: usize,
    pub high_severity_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[test]
    fn kb_update_node_input_distinguishes_missing_null_and_value_for_double_options() {
        let cleared: KbUpdateNodeInput = serde_json::from_str(
            r#"{"node_id":"n1","project_id":null,"role":null,"identity":null}"#,
        )
        .expect("deserialize explicit nulls");
        assert_eq!(cleared.node_id, "n1");
        assert_eq!(cleared.project_id, Some(None));
        assert_eq!(cleared.role, Some(None));
        assert_eq!(cleared.identity, Some(None));

        let unchanged: KbUpdateNodeInput =
            serde_json::from_str(r#"{"node_id":"n1"}"#).expect("deserialize omitted fields");
        assert_eq!(unchanged.project_id, None);
        assert_eq!(unchanged.role, None);
        assert_eq!(unchanged.identity, None);

        let updated: KbUpdateNodeInput =
            serde_json::from_str(r#"{"node_id":"n1","project_id":"p1"}"#)
                .expect("deserialize string value");
        assert_eq!(updated.project_id, Some(Some("p1".to_owned())));
        assert_eq!(updated.role, None);
        assert_eq!(updated.identity, None);

        // Round-trip serialization preserves None vs Some(None) vs Some(Some(_)).
        let rt_unchanged: KbUpdateNodeInput =
            serde_json::from_str(&serde_json::to_string(&unchanged).unwrap()).unwrap();
        assert_eq!(rt_unchanged.project_id, None);
        let rt_cleared: KbUpdateNodeInput =
            serde_json::from_str(&serde_json::to_string(&cleared).unwrap()).unwrap();
        assert_eq!(rt_cleared.project_id, Some(None));
        assert_eq!(rt_cleared.role, Some(None));
        assert_eq!(rt_cleared.identity, Some(None));
        let rt_updated: KbUpdateNodeInput =
            serde_json::from_str(&serde_json::to_string(&updated).unwrap()).unwrap();
        assert_eq!(rt_updated.project_id, Some(Some("p1".to_owned())));
    }

    #[test]
    fn kb_update_edge_and_timeline_inputs_distinguish_missing_null_and_value() {
        let edge_cleared: KbUpdateEdgeInput =
            serde_json::from_str(r#"{"edge_id":"e1","note":null}"#).unwrap();
        assert_eq!(edge_cleared.note, Some(None));
        let edge_omitted: KbUpdateEdgeInput =
            serde_json::from_str(r#"{"edge_id":"e1"}"#).unwrap();
        assert_eq!(edge_omitted.note, None);
        let edge_set: KbUpdateEdgeInput =
            serde_json::from_str(r#"{"edge_id":"e1","note":"updated"}"#).unwrap();
        assert_eq!(edge_set.note, Some(Some("updated".to_owned())));

        let eid = EntityId::new();
        let tl_cleared: KbUpdateTimelineEntryInput = serde_json::from_str(&format!(
            r#"{{"entry_id":"{eid}","project_id":null,"todo_status":null}}"#
        ))
        .unwrap();
        assert_eq!(tl_cleared.project_id, Some(None));
        assert_eq!(tl_cleared.todo_status, Some(None));

        let tl_omitted: KbUpdateTimelineEntryInput =
            serde_json::from_str(&format!(r#"{{"entry_id":"{eid}"}}"#)).unwrap();
        assert_eq!(tl_omitted.project_id, None);
        assert_eq!(tl_omitted.todo_status, None);

        let tl_set: KbUpdateTimelineEntryInput = serde_json::from_str(&format!(
            r#"{{"entry_id":"{eid}","project_id":"p2","todo_status":"done"}}"#
        ))
        .unwrap();
        assert_eq!(tl_set.project_id, Some(Some("p2".to_owned())));
        assert_eq!(tl_set.todo_status, Some(Some("done".to_owned())));
    }

    #[test]
    fn phase2_chat_insights_and_citation_fields_are_backward_compatible() {
        let legacy_turn: SavedChatTurn = serde_json::from_str(
            r#"{
                "id": "t-1",
                "question": "星桥进度如何？",
                "answer": "已按计划推进。",
                "citations": [{"id": "S1", "label": "纪要.md", "text": "摘要", "truncated": false}],
                "state": "answered",
                "created_at_ms": 1766620000000
            }"#,
        )
        .expect("legacy SavedChatTurn must deserialize");
        assert!(legacy_turn.cross_modal_evidence.is_empty());
        assert!(legacy_turn.cross_modal_links.is_empty());
        assert!(legacy_turn.decision_evolutions.is_empty());
        assert!(legacy_turn.open_commitments.is_empty());
        assert_eq!(legacy_turn.citations[0].modality, None);
        assert!(legacy_turn.citations[0].correlation_reasons.is_empty());

        let serialized = serde_json::to_value(&legacy_turn).unwrap();
        assert!(serialized.get("cross_modal_evidence").is_none());
        assert!(serialized.get("decision_evolutions").is_none());
        assert!(serialized.get("open_commitments").is_none());
        assert!(serialized.get("followups").is_none());

        let enriched = SavedChatTurn {
            cross_modal_evidence: vec![CrossModalEvidenceItem {
                id: "ev-1".into(),
                modality: "voice".into(),
                title: "项目评审录音".into(),
                excerpt: "改为 PostgreSQL".into(),
                occurred_date: Some("2026-12-24".into()),
                occurred_time: Some("14:30".into()),
                occurred_ms: Some(1798093800000),
                source_label: "会议录音".into(),
                citation_tag: "[语音 · 2026-12-24 14:30]".into(),
                linked_node_ids: vec!["proj-starbridge".into()],
                correlation_reasons: vec!["同项目关联".into()],
                relevance_score: 0.92,
            }],
            decision_evolutions: vec![DecisionEvolution {
                subject: "星桥数据库".into(),
                dimension: "方案选型".into(),
                status: "superseded".into(),
                previous: DecisionSnapshot {
                    id: "d1".into(),
                    title: "初版方案".into(),
                    date: Some("2026-11-10".into()),
                    modality: "document".into(),
                    value: "MySQL".into(),
                    excerpt: "原定 MySQL".into(),
                },
                latest: DecisionSnapshot {
                    id: "d2".into(),
                    title: "评审结论".into(),
                    date: Some("2026-12-24".into()),
                    modality: "voice".into(),
                    value: "PostgreSQL".into(),
                    excerpt: "改为 PostgreSQL".into(),
                },
                summary: "由 MySQL 调整为 PostgreSQL".into(),
            }],
            open_commitments: vec![OpenCommitment {
                id: "c1".into(),
                text: "周五前提交压测报告".into(),
                owner: Some("林彻".into()),
                due_hint: Some("周五前".into()),
                subject: Some("星桥".into()),
                source_id: "ev-1".into(),
                source_label: "会议录音".into(),
                modality: "voice".into(),
                occurred_date: Some("2026-12-24".into()),
                evidence_quote: "林彻周五前提交压测报告".into(),
                confidence: 0.91,
            }],
            followups: vec!["星桥压测报告具体包含哪些指标？".into()],
            ..legacy_turn
        };
        let roundtrip: SavedChatTurn =
            serde_json::from_value(serde_json::to_value(&enriched).unwrap()).unwrap();
        assert_eq!(roundtrip.cross_modal_evidence.len(), 1);
        assert_eq!(roundtrip.decision_evolutions[0].status, "superseded");
        assert_eq!(roundtrip.open_commitments[0].owner.as_deref(), Some("林彻"));
        assert_eq!(
            roundtrip.followups,
            vec!["星桥压测报告具体包含哪些指标？"]
        );

        // ChatSendWithHistory backward compatibility (without session_id) and validation (with session_id)
        let legacy_send: DesktopAction = serde_json::from_str(
            r#"{"kind":"chat_send_with_history","text":"星桥进展如何？","event_refs":[]}"#,
        )
        .expect("legacy ChatSendWithHistory without session_id must deserialize");
        let core = DisconnectedCore::new(None);
        let mk_req = |action: DesktopAction| IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        };
        // DisconnectedCore returns core_not_ready AFTER dispatch validation passes
        assert_eq!(
            dispatch(&core, "main", "http://tauri.localhost/", &mk_req(legacy_send))
                .unwrap_err()
                .code,
            "core_not_ready"
        );
        let valid_with_sid = DesktopAction::ChatSendWithHistory {
            text: "星桥进展如何？".into(),
            event_refs: vec![],
            input_ids: vec![],
            history: vec![],
            session_id: Some("sess-starbridge-01".into()),
        };
        assert_eq!(
            dispatch(
                &core,
                "main",
                "http://tauri.localhost/",
                &mk_req(valid_with_sid),
            )
            .unwrap_err()
            .code,
            "core_not_ready"
        );
        let bad_sid = DesktopAction::ChatSendWithHistory {
            text: "星桥进展如何？".into(),
            event_refs: vec![],
            input_ids: vec![],
            history: vec![],
            session_id: Some("bad\nsid".into()),
        };
        assert_eq!(
            dispatch(&core, "main", "http://tauri.localhost/", &mk_req(bad_sid))
                .unwrap_err()
                .code,
            "invalid_request"
        );
    }

    #[test]
    fn phase2_daily_digest_and_commitment_actions_validate_cleanly() {
        let core = DisconnectedCore::new(None);
        let mk_req = |action: DesktopAction| IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        };
        let err = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(DesktopAction::KbGetDailyDigest {
                date: None,
                days: Some(15),
                limit: None,
            }),
        )
        .unwrap_err();
        assert_eq!(err.code, "invalid_request");

        let err2 = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(DesktopAction::KbListOpenCommitments {
                status: Some("invalid_state".into()),
                query: None,
                project_id: None,
                date_from: None,
                date_to: None,
                limit: None,
            }),
        )
        .unwrap_err();
        assert_eq!(err2.code, "invalid_request");

        let err3 = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(DesktopAction::KbCompleteCommitment {
                entry_id: EntityId::new(),
                todo_status: "deleted".into(),
                note: None,
            }),
        )
        .unwrap_err();
        assert_eq!(err3.code, "invalid_request");

        let ok_pass = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(DesktopAction::KbGetDailyDigest {
                date: Some("2026-12-25".into()),
                days: Some(14),
                limit: Some(20),
            }),
        )
        .unwrap_err();
        assert_eq!(ok_pass.code, "core_not_ready");

        // Legacy KbDailyDigestView JSON without Phase 4 project_rollups / voice_bookmark_rollup deserializes cleanly
        let legacy_digest: KbDailyDigestView = serde_json::from_value(serde_json::json!({
            "current_date": "2026-12-25",
            "date_from": "2026-12-12",
            "date_to": "2026-12-25",
            "days": 14,
            "stats": {
                "timeline_count": 0,
                "active_node_count": 0,
                "open_commitment_count": 0,
                "voice_bookmark_count": 0
            }
        }))
        .unwrap();
        assert_eq!(legacy_digest.days, 14);
        assert!(legacy_digest.project_rollups.is_empty());
        assert!(legacy_digest.voice_bookmark_rollup.is_empty());

        // Legacy LocalMcpStatus JSON without Phase 3 runtime-path fields deserializes cleanly
        let legacy_mcp: DesktopView = serde_json::from_value(serde_json::json!({
            "kind": "local_mcp_status",
            "enabled": true,
            "running": true,
            "bind_url": "http://127.0.0.1:41234",
            "discovery_path": "C:\\Users\\demo\\local-mcp-bridge.json",
            "token_hint": "abcd••••efgh"
        }))
        .unwrap();
        let DesktopView::LocalMcpStatus {
            python_path,
            mcp_script_path,
            capabilities,
            ..
        } = legacy_mcp
        else {
            panic!("expected LocalMcpStatus");
        };
        assert!(python_path.is_none());
        assert!(mcp_script_path.is_none());
        assert!(capabilities.is_empty());

        // Phase 6 Deep Weaving IPC validation & JSON wire shape parity with apps/windows/src/kbContracts.ts
        let bad_scope = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(DesktopAction::KbEstimateWeaveCost {
                scope: Some("invalid_window".into()),
            }),
        )
        .unwrap_err();
        assert_eq!(bad_scope.code, "invalid_request");

        let bad_status = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(DesktopAction::KbResolveWeaveInsight {
                insight_id: "ins-1".into(),
                status: "deleted".into(),
                note: None,
            }),
        )
        .unwrap_err();
        assert_eq!(bad_status.code, "invalid_request");

        let ok_weave_act: DesktopAction = serde_json::from_value(serde_json::json!({
            "kind": "kb_start_weave_run",
            "scope": "recent_7d",
            "confirmed_token_estimate": 25000,
            "max_token_budget": 150000
        }))
        .unwrap();
        assert!(matches!(
            ok_weave_act,
            DesktopAction::KbStartWeaveRun {
                max_token_budget: Some(150000),
                ..
            }
        ));

        let unlimited_start: DesktopAction = serde_json::from_value(serde_json::json!({
            "kind": "kb_start_weave_run",
            "scope": "all",
            "confirmed_token_estimate": 250000,
            "max_token_budget": 0
        }))
        .unwrap();
        assert!(matches!(
            unlimited_start,
            DesktopAction::KbStartWeaveRun {
                max_token_budget: Some(0),
                ..
            }
        ));
        let start_pass = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(unlimited_start),
        )
        .unwrap_err();
        assert_eq!(start_pass.code, "core_not_ready");

        let unlimited_resume: DesktopAction = serde_json::from_value(serde_json::json!({
            "kind": "kb_resume_weave_run",
            "run_id": "weave-run-001",
            "max_token_budget": 0
        }))
        .unwrap();
        assert!(matches!(
            unlimited_resume,
            DesktopAction::KbResumeWeaveRun {
                max_token_budget: Some(0),
                ..
            }
        ));
        let resume_pass = dispatch(
            &core,
            "main",
            "http://tauri.localhost/",
            &mk_req(unlimited_resume),
        )
        .unwrap_err();
        assert_eq!(resume_pass.code, "core_not_ready");
    }
}
