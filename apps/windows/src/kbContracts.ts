import type { SourceReference } from './bridge';

export type KbArchiveMode = 'active' | 'archived' | 'all';

export interface KbGraphNode {
  id: string;
  kind: string;
  label: string;
  summary: string;
  tags: string[];
  aliases: string[];
  project_id?: string | null;
  role?: string | null;
  identity?: string | null;
  verified: boolean;
  archived: boolean;
  archived_at?: string | null;
  archive_bucket?: string | null;
  archive_reason?: string | null;
  origin: 'system' | 'manual' | 'curated' | string;
  source?: SourceReference | null;
  entity?: string | null;
  time_label?: string | null;
  availability: string;
  evidence_count: number;
  matched: boolean;
}

export interface KbGraphEdge {
  id: string;
  from: string;
  to: string;
  relation: string;
  relation_label: string;
  note?: string | null;
  status: string;
  evidence_key: string;
  count: number;
  origin: 'system' | 'manual' | 'curated' | string;
}

export interface KbGraphSnapshot {
  nodes: KbGraphNode[];
  edges: KbGraphEdge[];
  matched_ids: string[];
  total_active_nodes: number;
  total_archived_nodes: number;
  duplicate_groups_count: number;
}

export interface KbGraphQuery {
  query?: string | null;
  kinds?: string[];
  archive_mode?: KbArchiveMode;
  project_id?: string | null;
  person_id?: string | null;
  tag?: string | null;
  include_unverified?: boolean;
}

export interface KbCreateNodeInput {
  kind: 'project' | 'person' | 'topic' | 'decision' | 'note' | string;
  title: string;
  summary?: string;
  tags?: string[];
  aliases?: string[];
  project_id?: string | null;
  role?: string | null;
  identity?: string | null;
  evidence_ids?: string[];
}

export interface KbUpdateNodeInput {
  node_id: string;
  kind?: string;
  title?: string;
  summary?: string;
  tags?: string[];
  aliases?: string[];
  project_id?: string | null;
  role?: string | null;
  identity?: string | null;
  verified?: boolean;
}

export interface KbCreateEdgeInput {
  source_id: string;
  target_id: string;
  relation?: string;
  relation_label: string;
  note?: string | null;
}

export interface KbUpdateEdgeInput {
  edge_id: string;
  relation?: string;
  relation_label?: string;
  note?: string | null;
}

export interface KbDeleteResult {
  deleted_id: string;
  restore_token: string;
  cascaded_edges: number;
}

export interface KbTimelineEntry {
  id: string;
  entry_type: string;
  source_type: string;
  title: string;
  body: string;
  occurred_date: string;
  occurred_time: string;
  tags: string[];
  project_id?: string | null;
  project_label?: string | null;
  person_ids: string[];
  person_labels: string[];
  todo_status?: string | null;
  archived: boolean;
  archived_at?: string | null;
  archive_bucket?: string | null;
  archive_reason?: string | null;
  source_ref?: SourceReference | null;
  source_label?: string | null;
  editable: boolean;
  deletable: boolean;
  keyframe_path?: string | null;
  visual_summary?: string | null;
  visual_status?: string | null;
  visual_model?: string | null;
}

export interface KbTimelineQuery {
  date?: string | null;
  date_start?: string | null;
  date_end?: string | null;
  month?: string | null;
  source_types?: string[];
  entry_types?: string[];
  project_id?: string | null;
  person_id?: string | null;
  tag?: string | null;
  query?: string | null;
  archive_mode?: KbArchiveMode;
}

export interface KbFacetOption {
  id: string;
  label: string;
  count: number;
}

export interface KbTimelineSnapshot {
  items: KbTimelineEntry[];
  active_dates: string[];
  projects: KbFacetOption[];
  people: KbFacetOption[];
  tags: KbFacetOption[];
  total_active: number;
  total_archived: number;
  scoped_active?: number;
  scoped_archived?: number;
}

export interface KbCreateTimelineEntryInput {
  entry_type: 'note' | 'decision' | 'milestone' | 'meeting' | 'todo' | string;
  title: string;
  body?: string;
  occurred_date: string;
  occurred_time?: string;
  tags?: string[];
  project_id?: string | null;
  person_ids?: string[];
  todo_status?: 'open' | 'done' | null;
}

export interface KbUpdateTimelineEntryInput {
  entry_id: string;
  entry_type?: string;
  title?: string;
  body?: string;
  occurred_date?: string;
  occurred_time?: string;
  tags?: string[];
  project_id?: string | null;
  person_ids?: string[];
  todo_status?: 'open' | 'done' | null;
}

export interface KbDuplicateGroup {
  suggested_keep_id: string;
  suggested_keep_label: string;
  member_ids: string[];
  member_labels: string[];
  reason: string;
}

export interface KbCurateGraphResult {
  created_nodes: KbGraphNode[];
  created_edges: number;
  linked_islands: number;
  duplicate_groups: KbDuplicateGroup[];
  summary: string;
}

export interface KbMergeNodesResult {
  kept_node: KbGraphNode;
  merged_ids: string[];
  rewired_edges: number;
}

export interface KbCurateTimelineResult {
  digest_entry: KbTimelineEntry;
  clustered_count: number;
  extracted_decisions: number;
  extracted_todos: number;
  summary: string;
}

export interface KbArchiveTarget {
  target_kind: 'node' | 'timeline';
  target_id: string;
}

export interface KbArchiveSuggestion {
  target_kind: 'node' | 'timeline';
  target_id: string;
  title: string;
  occurred_date?: string | null;
  reason: string;
  archive_bucket: string;
}

export interface KbArchiveMutationResult {
  archived: boolean;
  affected: number;
  archive_bucket?: string | null;
}

export interface KbExportResult {
  format: 'markdown' | 'json' | string;
  filename: string;
  content: string;
  saved_path?: string | null;
  node_count: number;
  timeline_count: number;
}

export interface QuickSearchEntity {
  id: string;
  node_id: string;
  kind: string;
  label: string;
  summary: string;
  aliases: string[];
  tags: string[];
  archived: boolean;
  target_view: 'graph' | string;
}

export type KbGroomResolveAction = 'accept' | 'dismiss' | 'merge' | 'supersede';

export interface KbGroomProposal {
  id: string;
  kind: 'value_conflict' | 'entity_duplicate' | 'outdated_decision';
  status: 'pending' | 'accepted' | 'merged' | 'superseded' | 'dismissed';
  title: string;
  summary: string;
  payload: Record<string, unknown>;
  created_ms: number;
  updated_ms: number;
  resolved_ms?: number;
}

export interface KbGroomSnapshot {
  pending_count: number;
  total_count: number;
  last_run_ms?: number;
  deep_model_hint?: string;
  proposals: KbGroomProposal[];
}

export interface KbGroomRunResult {
  created_count: number;
  pending_count: number;
  skipped_by_watermark: boolean;
  used_deep_model: boolean;
  deep_note?: string;
  summary: string;
  proposals: KbGroomProposal[];
}

export interface KbVaultExportResult {
  output_dir: string;
  exported_nodes: number;
  exported_edges: number;
  written_files: number;
  skipped_unchanged: number;
  summary: string;
}

export interface KbVaultImportResult {
  input_dir: string;
  scanned_files: number;
  created_nodes: number;
  updated_nodes: number;
  created_edges: number;
  skipped_unchanged: number;
  summary: string;
}

export interface KbUndoState {
  can_undo: boolean;
  can_redo: boolean;
  undo_label?: string;
  redo_label?: string;
  undo_depth: number;
  redo_depth: number;
}

export interface KbUndoAppliedResult {
  direction: 'undo' | 'redo' | string;
  label: string;
  state: KbUndoState;
}

export interface ShortNoiseAudioCleanedResult {
  removed_count: number;
  scanned_count: number;
}

export interface AudioAttributionOption {
  id: string;
  label: string;
  decision: 'link_project' | 'standalone' | 'create_project' | string;
  project_id?: string | null;
  confidence?: number | null;
  recommended: boolean;
}

export interface PendingAudioAttribution {
  id: string;
  source_id: string;
  timeline_entry_id?: string | null;
  transcript_excerpt: string;
  recorded_at: string;
  status: 'auto_linked' | 'standalone_archived' | 'pending_confirm' | 'user_confirmed' | string;
  matched_project_id?: string | null;
  matched_project_title?: string | null;
  confidence: number;
  options: AudioAttributionOption[];
  updated_at: number;
}

export interface AudioAttributionResolution {
  id: string;
  status: string;
  matched_project_id?: string | null;
  matched_project_title?: string | null;
  pending_count: number;
}

export type FolderClusterCategory = 'project' | 'knowledge' | 'unrelated' | 'ambiguous' | 'noise';
export type FolderClusterImportance = 'high' | 'medium' | 'low';

export interface FolderImportOption {
  id: string;
  label: string;
  description: string;
  recommended: boolean;
}

export interface ImportClarificationQuestion {
  id: string;
  kind: string;
  title: string;
  detail: string;
  examples: string[];
  options: FolderImportOption[];
}

export interface FolderLargeFileItem {
  rel_path: string;
  file_name: string;
  size_bytes: number;
  ext: string;
  parent_group: string;
  is_data_dump: boolean;
}

export interface FolderClusterGroup {
  id: string;
  canonical_name: string;
  category: FolderClusterCategory | string;
  importance: FolderClusterImportance | string;
  file_count: number;
  parseable_count: number;
  total_bytes: number;
  large_file_count: number;
  merged_from: string[];
  sub_topics: string[];
  sample_files: string[];
  rationale: string;
  default_include: boolean;
  earliest_modified_ms?: number | null;
  latest_modified_ms?: number | null;
  dominant_period?: string | null;
  is_historical?: boolean;
}

export type FolderClusterProposal = FolderClusterGroup;

export interface FolderImportPlan {
  plan_id: string;
  root_path: string;
  root_name: string;
  large_file_threshold_mb: number;
  scan_elapsed_ms: number;
  total_dirs: number;
  total_files: number;
  total_bytes: number;
  parseable_files: number;
  noise_files: number;
  noise_bytes: number;
  large_files: FolderLargeFileItem[];
  groups: FolderClusterGroup[];
  merged_group_count: number;
  questions: ImportClarificationQuestion[];
  summary: string;
}

export interface FolderGroupOverride {
  group_id: string;
  category?: FolderClusterCategory | string | null;
  include?: boolean | null;
}

export interface FolderHierarchyNodePreview {
  id: string;
  title: string;
  kind: string;
  importance: string;
  file_count: number;
  merged_from: string[];
  children: string[];
}

export interface FolderImportExecutionResult {
  plan_id: string;
  root_node_id: string;
  batch_id?: string | null;
  projects_created: number;
  knowledge_created: number;
  documents_linked: number;
  edges_created: number;
  indexed_large_files: number;
  skipped_files: number;
  queued_for_parse: number;
  queue_capped: boolean;
  hierarchy_preview: FolderHierarchyNodePreview[];
  summary: string;
}

export type KbReorganizeMode = 'auto_organize' | 'reclassify' | 'group_project';

export interface KbBatchMutationResult {
  affected_nodes: number;
  affected_edges: number;
  message: string;
  project_id?: string;
  project_title?: string;
}

export interface KbReorganizeResult {
  mode: KbReorganizeMode;
  merged_nodes: number;
  updated_nodes: number;
  created_edges: number;
  project_id?: string;
  project_title?: string;
  summary: string;
}

export interface KbChatContextNodeSummary {
  id: string;
  title: string;
  kind: string;
  summary: string;
}

export interface KbNodesChatContextPayload {
  title: string;
  node_count: number;
  edge_count: number;
  items: KbChatContextNodeSummary[];
  context_markdown: string;
}

export interface KbBacklinkItem {
  source_kind: 'node' | 'timeline';
  id: string;
  title: string;
  relation_label: string;
  excerpt: string;
  date_hint?: string;
}

export interface KbUnlinkedMentionItem {
  target_kind: 'node' | 'timeline';
  target_id: string;
  title: string;
  matched_term: string;
  excerpt: string;
  date_hint?: string;
}

export interface KbHealthNodeBrief {
  id: string;
  title: string;
  kind: string;
}

export interface KbHealthHubBrief {
  id: string;
  title: string;
  kind: string;
  degree: number;
}

export interface KbHealthDuplicateGroup {
  normalized_title: string;
  node_ids: string[];
  titles: string[];
}

export interface KbHealthReport {
  total_nodes: number;
  total_edges: number;
  total_projects: number;
  total_documents: number;
  total_people: number;
  total_audio_records: number;
  orphan_count: number;
  orphan_rate: number;
  orphan_nodes: KbHealthNodeBrief[];
  top_hubs: KbHealthHubBrief[];
  unlinked_mention_opportunities: number;
  duplicate_title_groups: KbHealthDuplicateGroup[];
  pending_audio_attributions: number;
  watched_folder_count: number;
  health_score: number;
}

export interface WatchedFolderItem {
  id: string;
  path: string;
  name: string;
  auto_parse_new: boolean;
  large_file_threshold_mb: number;
  last_scan_ms: number;
  last_added: number;
  last_modified: number;
  last_removed: number;
  total_tracked_files: number;
  created_at: number;
}

export interface WatchedFolderScanSummary {
  folder_id: string;
  name: string;
  path: string;
  added: number;
  modified: number;
  removed: number;
  unchanged: number;
  total_tracked_files: number;
  kg_nodes_updated: number;
  kg_edges_updated: number;
  queued_for_parse: number;
  scanned_at_ms: number;
  added_paths: string[];
  modified_paths: string[];
  removed_paths: string[];
  summary: string;
}

export type VoiceBookmarkCategory = 'highlight' | 'decision' | 'action' | 'question';

export interface VoiceBookmarkItem {
  id: string;
  source_id?: string;
  timeline_entry_id?: string;
  offset_ms: number;
  label: string;
  category: VoiceBookmarkCategory;
  note: string;
  created_at: number;
}

export interface KbDailyDigestStats {
  timeline_count: number;
  active_node_count: number;
  open_commitment_count: number;
  voice_bookmark_count: number;
  by_entry_type: Record<string, number>;
}

export interface KbDailyDigestTimelineItem {
  id: string;
  entry_type: string;
  title: string;
  body_preview: string;
  occurred_date: string;
  occurred_time: string;
  project_id?: string | null;
  todo_status?: string | null;
  tags: string[];
  source_label?: string | null;
  work_date: string;
  recency_status: string;
}

export interface KbDailyDigestNodeItem {
  id: string;
  kind: string;
  title: string;
  summary: string;
  tags: string[];
  work_date: string;
  recency_status: string;
}

export interface KbDailyDigestCommitmentItem {
  id: string;
  title: string;
  occurred_date: string;
  project_id?: string | null;
  todo_status: string;
  overdue: boolean;
}

export interface KbDailyDigestProjectRollup {
  project_id?: string | null;
  project_title: string;
  timeline_count: number;
  open_commitment_count: number;
  overdue_commitment_count: number;
  voice_bookmark_count: number;
  recent_titles?: string[];
}

export interface KbDailyDigestView {
  current_date: string;
  date_from: string;
  date_to: string;
  days: number;
  stats: KbDailyDigestStats;
  timeline_entries: KbDailyDigestTimelineItem[];
  active_nodes: KbDailyDigestNodeItem[];
  open_commitments: KbDailyDigestCommitmentItem[];
  voice_bookmarks: VoiceBookmarkItem[];
  project_rollups?: KbDailyDigestProjectRollup[];
  voice_bookmark_rollup?: Record<string, number>;
}

export interface KbCommitmentItem {
  id: string;
  source: 'timeline_todo' | 'work_task' | string;
  title: string;
  body_preview: string;
  occurred_date?: string | null;
  occurred_time?: string | null;
  project_id?: string | null;
  person_ids?: string[];
  tags?: string[];
  due_display?: string | null;
  due_original?: string | null;
  todo_status: string;
  overdue: boolean;
  work_date?: string | null;
  recency_status?: string | null;
  read_only?: boolean | null;
}

export interface KbOpenCommitmentsView {
  current_date: string;
  status_filter: string;
  total_matched: number;
  overdue_count: number;
  commitments: KbCommitmentItem[];
}

export interface KbCommitmentCompletedView {
  entry: KbTimelineEntry;
  previous_status?: string | null;
  current_status: string;
  undo_available: boolean;
}

export type KbWeaveScope = 'recent_7d' | 'recent_30d' | 'all';

export type KbWeaveRunStatus =
  | 'idle'
  | 'running'
  | 'paused'
  | 'completed'
  | 'cancelled'
  | 'failed';

export interface KbWeaveCostEstimate {
  scope: KbWeaveScope | string;
  total_items: number;
  cached_items: number;
  pending_items: number;
  estimated_input_tokens: number;
  estimated_output_tokens: number;
  estimated_total_tokens: number;
  estimated_llm_calls: number;
  estimated_duration_secs: number;
  backend_label: string;
  is_local_model: boolean;
  llm_ready: boolean;
  high_cost_warning: boolean;
  warning_message?: string | null;
}

export interface KbWeaveRunStatusView {
  run_id: string;
  mode: string;
  status: KbWeaveRunStatus | string;
  stage: string;
  backend_label: string;
  estimated_tokens: number;
  max_token_budget: number;
  tokens_in: number;
  tokens_out: number;
  llm_calls: number;
  total_items: number;
  completed_items: number;
  nodes_upserted: number;
  edges_upserted: number;
  workstreams_upserted: number;
  insights_created: number;
  pause_reason?: string | null;
  error_message?: string | null;
  started_ms: number;
  updated_ms: number;
  finished_ms?: number | null;
}

export interface KbWorkstreamMilestone {
  date?: string | null;
  title: string;
  status?: string | null;
  evidence_ref?: string | null;
}

export interface KbWorkstreamItem {
  id: string;
  title: string;
  workstream_kind: string;
  cadence?: string | null;
  health_status: string;
  summary_md: string;
  current_state: string;
  milestones: KbWorkstreamMilestone[];
  member_node_ids: string[];
  key_people_ids: string[];
  evidence_refs: string[];
  valid_from_ms?: number | null;
  valid_until_ms?: number | null;
  last_activity_ms: number;
  origin: string;
  user_pinned: boolean;
  archived: boolean;
  updated_ms: number;
}

export interface KbWeaveInsightItem {
  id: string;
  kind: string;
  severity: string;
  confidence: number;
  title: string;
  summary: string;
  action_suggestion: string;
  workstream_ids: string[];
  related_node_ids: string[];
  evidence_refs: string[];
  status: string;
  valid_from_ms?: number | null;
  valid_until_ms?: number | null;
  created_ms: number;
  updated_ms: number;
  resolved_ms?: number | null;
}

export interface KbWorkstreamsView {
  workstreams: KbWorkstreamItem[];
  total: number;
}

export interface KbWeaveInsightsView {
  insights: KbWeaveInsightItem[];
  total: number;
  active_count: number;
  high_severity_count: number;
}

export type KbAction =
  | { kind: 'kb_list_graph'; query?: KbGraphQuery }
  | { kind: 'kb_create_node'; input: KbCreateNodeInput }
  | { kind: 'kb_update_node'; input: KbUpdateNodeInput }
  | { kind: 'kb_delete_node'; node_id: string }
  | { kind: 'kb_restore_node'; restore_token: string }
  | { kind: 'kb_create_edge'; input: KbCreateEdgeInput }
  | { kind: 'kb_update_edge'; input: KbUpdateEdgeInput }
  | { kind: 'kb_delete_edge'; edge_id: string }
  | { kind: 'kb_merge_nodes'; keep_id: string; merge_ids: string[] }
  | { kind: 'kb_query_timeline'; query?: KbTimelineQuery }
  | { kind: 'kb_create_timeline_entry'; input: KbCreateTimelineEntryInput }
  | { kind: 'kb_update_timeline_entry'; input: KbUpdateTimelineEntryInput }
  | { kind: 'kb_delete_timeline_entry'; entry_id: string }
  | { kind: 'kb_restore_timeline_entry'; restore_token: string }
  | { kind: 'kb_smart_curate_graph' }
  | { kind: 'kb_smart_curate_timeline'; date?: string | null }
  | { kind: 'kb_archive_items'; targets: KbArchiveTarget[]; archive_bucket?: string | null; archive_reason?: string | null }
  | { kind: 'kb_unarchive_items'; targets: KbArchiveTarget[] }
  | { kind: 'kb_suggest_smart_archive' }
  | { kind: 'kb_apply_smart_archive'; targets: KbArchiveTarget[]; archive_bucket?: string | null; archive_reason?: string | null }
  | { kind: 'kb_export_knowledge'; scope: 'all' | 'graph' | 'timeline' | 'project'; format: 'markdown' | 'json'; archive_mode?: KbArchiveMode; project_id?: string | null; target_path?: string | null }
  | { kind: 'list_kb_groom_proposals'; include_resolved?: boolean }
  | { kind: 'run_kb_grooming'; deep?: boolean; force?: boolean }
  | { kind: 'resolve_kb_groom_proposal'; proposal_id: string; action: KbGroomResolveAction }
  | { kind: 'export_kb_markdown_vault'; output_dir: string; include_archived?: boolean }
  | { kind: 'import_kb_markdown_vault'; input_dir: string }
  | { kind: 'get_kb_undo_state' }
  | { kind: 'undo_kb_action' }
  | { kind: 'redo_kb_action' }
  | { kind: 'cleanup_short_noise_audio' }
  | { kind: 'get_pending_audio_attributions' }
  | {
      kind: 'resolve_audio_attribution';
      attribution_id: string;
      decision: 'link_project' | 'standalone' | 'create_project' | 'dismiss' | string;
      project_id?: string | null;
      new_project_title?: string | null;
    }
  | { kind: 'pick_local_folder'; title?: string | null }
  | { kind: 'choose_folder_for_import'; large_file_threshold_mb?: number }
  | { kind: 'analyze_folder_for_import'; path: string; large_file_threshold_mb?: number }
  | {
      kind: 'execute_folder_import_plan';
      plan_id: string;
      answers: Record<string, string>;
      group_overrides?: FolderGroupOverride[];
      session_id?: string | null;
    }
  | { kind: 'kb_batch_delete_nodes'; ids: string[] }
  | {
      kind: 'kb_batch_group_project';
      node_ids: string[];
      project_id?: string | null;
      new_project_title?: string | null;
    }
  | {
      kind: 'kb_reorganize_selection';
      node_ids: string[];
      mode?: KbReorganizeMode;
      target_kind?: string | null;
      target_project_id?: string | null;
      new_project_title?: string | null;
    }
  | { kind: 'kb_build_nodes_chat_context'; node_ids: string[] }
  | { kind: 'kb_get_node_backlinks'; node_id: string }
  | {
      kind: 'kb_link_mention';
      node_id: string;
      target_kind: 'node' | 'timeline';
      target_id: string;
      relation?: string;
    }
  | { kind: 'kb_get_health_report' }
  | { kind: 'list_watched_folders' }
  | {
      kind: 'add_watched_folder';
      path: string;
      auto_parse_new?: boolean;
      large_file_threshold_mb?: number;
    }
  | { kind: 'remove_watched_folder'; id: string }
  | { kind: 'scan_watched_folder'; id?: string }
  | {
      kind: 'add_voice_bookmark';
      source_id?: string;
      timeline_entry_id?: string;
      offset_ms?: number;
      label?: string;
      category?: VoiceBookmarkCategory;
      note?: string;
    }
  | { kind: 'list_voice_bookmarks'; source_id?: string; timeline_entry_id?: string }
  | { kind: 'delete_voice_bookmark'; id: string }
  | {
      kind: 'reassign_audio_project';
      timeline_entry_id: string;
      project_id?: string | null;
      new_project_title?: string | null;
    }
  | {
      kind: 'kb_get_daily_digest';
      date?: string | null;
      days?: number | null;
      limit?: number | null;
    }
  | {
      kind: 'kb_list_open_commitments';
      status?: 'open' | 'done' | 'all' | null;
      query?: string | null;
      project_id?: string | null;
      date_from?: string | null;
      date_to?: string | null;
      limit?: number | null;
    }
  | {
      kind: 'kb_complete_commitment';
      entry_id: string;
      todo_status: 'done' | 'open' | 'cancelled';
      note?: string | null;
    }
  | {
      kind: 'kb_estimate_weave_cost';
      scope?: KbWeaveScope | string | null;
    }
  | {
      kind: 'kb_get_weave_status';
      run_id?: string | null;
    }
  | {
      kind: 'kb_start_weave_run';
      scope?: KbWeaveScope | string | null;
      confirmed_token_estimate?: number | null;
      max_token_budget?: number | null;
      engine_override?: string | null;
    }
  | {
      kind: 'kb_resume_weave_run';
      run_id: string;
      max_token_budget?: number | null;
    }
  | {
      kind: 'kb_pause_or_cancel_weave_run';
      run_id: string;
      cancel: boolean;
    }
  | {
      kind: 'kb_list_workstreams';
      include_archived?: boolean | null;
      limit?: number | null;
    }
  | {
      kind: 'kb_list_weave_insights';
      status?: string | null;
      kind_filter?: string | null;
      workstream_id?: string | null;
      limit?: number | null;
    }
  | {
      kind: 'kb_resolve_weave_insight';
      insight_id: string;
      status: 'active' | 'accepted' | 'dismissed' | 'resolved';
      note?: string | null;
    };

export type KbView =
  | { kind: 'kb_graph'; snapshot: KbGraphSnapshot }
  | { kind: 'kb_node_saved'; node: KbGraphNode }
  | { kind: 'kb_node_deleted'; result: KbDeleteResult }
  | { kind: 'kb_edge_saved'; edge: KbGraphEdge }
  | { kind: 'kb_edge_deleted'; edge_id: string }
  | { kind: 'kb_nodes_merged'; result: KbMergeNodesResult }
  | { kind: 'kb_timeline'; snapshot: KbTimelineSnapshot }
  | { kind: 'kb_timeline_entry_saved'; entry: KbTimelineEntry }
  | { kind: 'kb_timeline_entry_deleted'; result: KbDeleteResult }
  | { kind: 'kb_graph_curated'; result: KbCurateGraphResult }
  | { kind: 'kb_timeline_curated'; result: KbCurateTimelineResult }
  | { kind: 'kb_archive_suggestions'; suggestions: KbArchiveSuggestion[] }
  | { kind: 'kb_archive_updated'; result: KbArchiveMutationResult }
  | { kind: 'kb_exported'; result: KbExportResult }
  | { kind: 'kb_groom_proposals'; snapshot: KbGroomSnapshot }
  | { kind: 'kb_groom_run_result'; result: KbGroomRunResult }
  | { kind: 'kb_groom_proposal_resolved'; proposal: KbGroomProposal; pending_count: number }
  | ({ kind: 'kb_vault_exported' } & KbVaultExportResult)
  | ({ kind: 'kb_vault_imported' } & KbVaultImportResult)
  | { kind: 'kb_undo_state'; state: KbUndoState }
  | ({ kind: 'kb_undo_applied' } & KbUndoAppliedResult)
  | ({ kind: 'short_noise_audio_cleaned' } & ShortNoiseAudioCleanedResult)
  | { kind: 'pending_audio_attributions'; items: PendingAudioAttribution[]; pending_count: number }
  | { kind: 'audio_attribution_resolved'; result: AudioAttributionResolution }
  | { kind: 'local_folder_picked'; path: string | null }
  | { kind: 'folder_import_picked'; plan: FolderImportPlan | null }
  | { kind: 'folder_import_plan'; plan: FolderImportPlan }
  | { kind: 'folder_import_executed'; result: FolderImportExecutionResult }
  | ({ kind: 'kb_batch_mutation' } & KbBatchMutationResult)
  | ({ kind: 'kb_reorganize_result' } & KbReorganizeResult)
  | { kind: 'kb_nodes_chat_context'; context: KbNodesChatContextPayload }
  | {
      kind: 'kb_node_backlinks';
      node_id: string;
      backlinks: KbBacklinkItem[];
      unlinked_mentions: KbUnlinkedMentionItem[];
    }
  | { kind: 'kb_health_report'; report: KbHealthReport }
  | { kind: 'watched_folders'; folders: WatchedFolderItem[] }
  | { kind: 'watched_folder_scan_result'; results: WatchedFolderScanSummary[] }
  | { kind: 'voice_bookmark'; bookmark: VoiceBookmarkItem }
  | { kind: 'voice_bookmarks'; bookmarks: VoiceBookmarkItem[] }
  | { kind: 'kb_daily_digest'; digest: KbDailyDigestView }
  | { kind: 'kb_open_commitments'; result: KbOpenCommitmentsView }
  | { kind: 'kb_commitment_completed'; result: KbCommitmentCompletedView }
  | { kind: 'kb_weave_cost_estimate'; estimate: KbWeaveCostEstimate }
  | { kind: 'kb_weave_status'; run: KbWeaveRunStatusView | null }
  | { kind: 'kb_workstreams'; result: KbWorkstreamsView }
  | { kind: 'kb_weave_insights'; result: KbWeaveInsightsView }
  | { kind: 'kb_weave_insight_resolved'; insight: KbWeaveInsightItem; active_count: number };
