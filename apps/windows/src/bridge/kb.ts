import type {
  AudioAttributionResolution,
  FolderGroupOverride,
  FolderImportExecutionResult,
  FolderImportPlan,
  KbArchiveMode,
  KbArchiveTarget,
  KbBacklinkItem,
  KbBatchMutationResult,
  KbCommitmentCompletedView,
  KbCreateEdgeInput,
  KbCreateNodeInput,
  KbCreateTimelineEntryInput,
  KbDailyDigestView,
  KbGraphQuery,
  KbGroomResolveAction,
  KbHealthReport,
  KbNodesChatContextPayload,
  KbOpenCommitmentsView,
  KbReorganizeMode,
  KbReorganizeResult,
  KbTimelineQuery,
  KbUndoAppliedResult,
  KbUndoState,
  KbUnlinkedMentionItem,
  KbUpdateEdgeInput,
  KbUpdateNodeInput,
  KbUpdateTimelineEntryInput,
  KbVaultExportResult,
  KbVaultImportResult,
  KbView,
  KbWeaveCostEstimate,
  KbWeaveInsightItem,
  KbWeaveInsightsView,
  KbWeaveRunStatusView,
  KbWeaveScope,
  KbWorkstreamsView,
  PendingAudioAttribution,
  ShortNoiseAudioCleanedResult,
  VoiceBookmarkCategory,
  VoiceBookmarkItem,
  WatchedFolderItem,
  WatchedFolderScanSummary,
} from '../kbContracts';
import type { ReportView } from '../features/reports/contracts';
import type { CoreDesktopView, ImportAdoption, ImportBatch, SourceMediaChunk } from './coreTypes';
import { BridgeError, rawInvokeRequest } from './invoke';

export * from '../kbContracts';

export async function kbListGraph(query?: KbGraphQuery) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_list_graph', query });
  if (v.kind !== 'kb_graph') throw new BridgeError('unexpected_view', '无法读取知识图谱。');
  return v.snapshot;
}
export async function kbCreateNode(input: KbCreateNodeInput) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_create_node', input });
  if (v.kind !== 'kb_node_saved') throw new BridgeError('unexpected_view', '创建知识节点失败。');
  return v.node;
}
export async function kbUpdateNode(input: KbUpdateNodeInput) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_update_node', input });
  if (v.kind !== 'kb_node_saved') throw new BridgeError('unexpected_view', '更新知识节点失败。');
  return v.node;
}
export async function kbDeleteNode(node_id: string) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_delete_node', node_id });
  if (v.kind !== 'kb_node_deleted') throw new BridgeError('unexpected_view', '删除知识节点失败。');
  return v.result;
}
export async function kbRestoreNode(restore_token: string) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_restore_node', restore_token });
  if (v.kind !== 'kb_node_saved') throw new BridgeError('unexpected_view', '恢复知识节点失败。');
  return v.node;
}
export async function kbCreateEdge(input: KbCreateEdgeInput) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_create_edge', input });
  if (v.kind !== 'kb_edge_saved') throw new BridgeError('unexpected_view', '创建知识关系失败。');
  return v.edge;
}
export async function kbUpdateEdge(input: KbUpdateEdgeInput) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_update_edge', input });
  if (v.kind !== 'kb_edge_saved') throw new BridgeError('unexpected_view', '更新知识关系失败。');
  return v.edge;
}
export async function kbDeleteEdge(edge_id: string) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_delete_edge', edge_id });
  if (v.kind !== 'kb_edge_deleted') throw new BridgeError('unexpected_view', '删除知识关系失败。');
  return v.edge_id;
}
export async function kbMergeNodes(keep_id: string, merge_ids: string[]) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_merge_nodes', keep_id, merge_ids });
  if (v.kind !== 'kb_nodes_merged') throw new BridgeError('unexpected_view', '合并重复节点失败。');
  return v.result;
}
export async function kbQueryTimeline(query?: KbTimelineQuery) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_query_timeline', query });
  if (v.kind !== 'kb_timeline') throw new BridgeError('unexpected_view', '读取知识时间线失败。');
  return v.snapshot;
}
export async function kbCreateTimelineEntry(input: KbCreateTimelineEntryInput) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_create_timeline_entry', input });
  if (v.kind !== 'kb_timeline_entry_saved') throw new BridgeError('unexpected_view', '新建时间线记录失败。');
  return v.entry;
}
export async function kbUpdateTimelineEntry(input: KbUpdateTimelineEntryInput) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_update_timeline_entry', input });
  if (v.kind !== 'kb_timeline_entry_saved') throw new BridgeError('unexpected_view', '编辑时间线记录失败。');
  return v.entry;
}

export async function kbDeleteTimelineEntry(entry_id: string) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_delete_timeline_entry', entry_id });
  if (v.kind !== 'kb_timeline_entry_deleted') throw new BridgeError('unexpected_view', '删除时间线记录失败。');
  return v.result;
}
export async function kbRestoreTimelineEntry(restore_token: string) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_restore_timeline_entry', restore_token });
  if (v.kind !== 'kb_timeline_entry_saved') throw new BridgeError('unexpected_view', '恢复时间线记录失败。');
  return v.entry;
}
export async function kbSmartCurateGraph() {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_smart_curate_graph' });
  if (v.kind !== 'kb_graph_curated') throw new BridgeError('unexpected_view', '图谱智能梳理失败。');
  return v.result;
}
export async function kbSmartCurateTimeline(date?: string | null) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_smart_curate_timeline', date });
  if (v.kind !== 'kb_timeline_curated') throw new BridgeError('unexpected_view', '时间线智能梳理失败。');
  return v.result;
}
export async function kbArchiveItems(
  targets: KbArchiveTarget[],
  archive_bucket?: string | null,
  archive_reason?: string | null,
) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_archive_items', targets, archive_bucket, archive_reason });
  if (v.kind !== 'kb_archive_updated') throw new BridgeError('unexpected_view', '归档操作失败。');
  return v.result;
}
export async function kbUnarchiveItems(targets: KbArchiveTarget[]) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_unarchive_items', targets });
  if (v.kind !== 'kb_archive_updated') throw new BridgeError('unexpected_view', '取消归档失败。');
  return v.result;
}
export async function kbSuggestSmartArchive() {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_suggest_smart_archive' });
  if (v.kind !== 'kb_archive_suggestions') throw new BridgeError('unexpected_view', '生成智能归档建议失败。');
  return v.suggestions;
}
export async function kbApplySmartArchive(
  targets: KbArchiveTarget[],
  archive_bucket?: string | null,
  archive_reason?: string | null,
) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_apply_smart_archive', targets, archive_bucket, archive_reason });
  if (v.kind !== 'kb_archive_updated') throw new BridgeError('unexpected_view', '应用智能归档失败。');
  return v.result;
}
export async function kbExportKnowledge(params: {
  scope: 'all' | 'graph' | 'timeline' | 'project';
  format: 'markdown' | 'json';
  archive_mode?: KbArchiveMode;
  project_id?: string | null;
  target_path?: string | null;
}) {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_export_knowledge', ...params });
  if (v.kind !== 'kb_exported') throw new BridgeError('unexpected_view', '导出知识库失败。');
  return v.result;
}
export async function listKbGroomProposals(includeResolved = false) {
  const v = await rawInvokeRequest<KbView>({ kind: 'list_kb_groom_proposals', include_resolved: includeResolved });
  if (v.kind !== 'kb_groom_proposals') throw new BridgeError('unexpected_view', '无法读取知识治理候选。');
  return v.snapshot;
}
export async function runKbGrooming(options?: { deep?: boolean; force?: boolean }) {
  const v = await rawInvokeRequest<KbView>({
    kind: 'run_kb_grooming',
    deep: options?.deep ?? false,
    force: options?.force ?? false,
  });
  if (v.kind !== 'kb_groom_run_result') throw new BridgeError('unexpected_view', '执行知识库梳理失败。');
  return v.result;
}
export async function resolveKbGroomProposal(proposalId: string, action: KbGroomResolveAction) {
  const v = await rawInvokeRequest<KbView>({
    kind: 'resolve_kb_groom_proposal',
    proposal_id: proposalId,
    action,
  });
  if (v.kind !== 'kb_groom_proposal_resolved') throw new BridgeError('unexpected_view', '处理知识治理候选失败。');
  return { proposal: v.proposal, pending_count: v.pending_count };
}
export async function deleteWorkReport(report: string) {
  const v = await rawInvokeRequest<ReportView>({ kind: 'delete_work_report', report });
  if (v.kind !== 'work_report_mutated') throw new BridgeError('unexpected_view', '删除汇报失败。');
  return v;
}
export async function archiveWorkReport(report: string, archived: boolean) {
  const v = await rawInvokeRequest<ReportView>({ kind: 'archive_work_report', report, archived });
  if (v.kind !== 'work_report_mutated') throw new BridgeError('unexpected_view', '归档汇报失败。');
  return v;
}
export async function readSourceMediaChunk(
  handle: string,
  offsetBytes: number,
  maxBytes?: number,
): Promise<SourceMediaChunk> {
  const v = await rawInvokeRequest<CoreDesktopView>({
    kind: 'read_source_media_chunk',
    handle,
    offset_bytes: offsetBytes,
    max_bytes: maxBytes,
  });
  if (v.kind !== 'source_media_chunk') throw new BridgeError('unexpected_view', '无法分段读取来源媒体。');
  return {
    handle: v.handle,
    source_revision: v.source_revision,
    mime_type: v.mime_type,
    total_bytes: v.total_bytes,
    offset_bytes: v.offset_bytes,
    next_offset: v.next_offset,
    done: v.done,
    base64: v.base64,
  };
}
export async function exportKbMarkdownVault(
  outputDir: string,
  includeArchived = false,
): Promise<KbVaultExportResult> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'export_kb_markdown_vault',
    output_dir: outputDir,
    include_archived: includeArchived,
  });
  if (v.kind !== 'kb_vault_exported') throw new BridgeError('unexpected_view', '导出 Obsidian Vault 失败。');
  return {
    output_dir: v.output_dir,
    exported_nodes: v.exported_nodes,
    exported_edges: v.exported_edges,
    written_files: v.written_files,
    skipped_unchanged: v.skipped_unchanged,
    summary: v.summary,
  };
}
export async function importKbMarkdownVault(inputDir: string): Promise<KbVaultImportResult> {
  const v = await rawInvokeRequest<KbView>({ kind: 'import_kb_markdown_vault', input_dir: inputDir });
  if (v.kind !== 'kb_vault_imported') throw new BridgeError('unexpected_view', '从 Markdown 文件夹增量导入失败。');
  return {
    input_dir: v.input_dir,
    scanned_files: v.scanned_files,
    created_nodes: v.created_nodes,
    updated_nodes: v.updated_nodes,
    created_edges: v.created_edges,
    skipped_unchanged: v.skipped_unchanged,
    summary: v.summary,
  };
}
export async function getKbUndoState(): Promise<KbUndoState> {
  const v = await rawInvokeRequest<KbView>({ kind: 'get_kb_undo_state' });
  if (v.kind !== 'kb_undo_state') throw new BridgeError('unexpected_view', '无法读取图谱撤销状态。');
  return v.state;
}
export async function undoKbAction(): Promise<KbUndoAppliedResult> {
  const v = await rawInvokeRequest<KbView>({ kind: 'undo_kb_action' });
  if (v.kind !== 'kb_undo_applied') throw new BridgeError('unexpected_view', '撤销图谱编辑失败。');
  return { direction: v.direction, label: v.label, state: v.state };
}
export async function redoKbAction(): Promise<KbUndoAppliedResult> {
  const v = await rawInvokeRequest<KbView>({ kind: 'redo_kb_action' });
  if (v.kind !== 'kb_undo_applied') throw new BridgeError('unexpected_view', '重做图谱编辑失败。');
  return { direction: v.direction, label: v.label, state: v.state };
}

export async function cleanupShortNoiseAudio(): Promise<ShortNoiseAudioCleanedResult> {
  const v = await rawInvokeRequest<KbView>({ kind: 'cleanup_short_noise_audio' });
  if (v.kind !== 'short_noise_audio_cleaned') throw new BridgeError('unexpected_view', '清理历史短噪音录音失败。');
  return { removed_count: v.removed_count, scanned_count: v.scanned_count };
}

export async function getPendingAudioAttributions(): Promise<{
  items: PendingAudioAttribution[];
  pending_count: number;
}> {
  const v = await rawInvokeRequest<KbView>({ kind: 'get_pending_audio_attributions' });
  if (v.kind !== 'pending_audio_attributions') throw new BridgeError('unexpected_view', '无法读取待确认语音归属列表。');
  return { items: v.items, pending_count: v.pending_count };
}

export async function resolveAudioAttribution(params: {
  attribution_id: string;
  decision: 'link_project' | 'standalone' | 'create_project' | 'dismiss' | string;
  project_id?: string | null;
  new_project_title?: string | null;
}): Promise<AudioAttributionResolution> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'resolve_audio_attribution',
    attribution_id: params.attribution_id,
    decision: params.decision,
    project_id: params.project_id ?? null,
    new_project_title: params.new_project_title ?? null,
  });
  if (v.kind !== 'audio_attribution_resolved') throw new BridgeError('unexpected_view', '提交语音项目归属决策失败。');
  return v.result;
}

export async function pickLocalFolder(title?: string | null): Promise<string | null> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'pick_local_folder',
    title: title ?? null,
  });
  if (v.kind !== 'local_folder_picked') throw new BridgeError('unexpected_view', '打开本地文件夹选择器失败。');
  return v.path;
}

export async function chooseFolderForImport(largeFileThresholdMb?: number): Promise<FolderImportPlan | null> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'choose_folder_for_import',
    large_file_threshold_mb: largeFileThresholdMb,
  });
  if (v.kind !== 'folder_import_picked') throw new BridgeError('unexpected_view', '选择整理文件夹失败。');
  return v.plan;
}

export async function analyzeFolderForImport(
  path: string,
  largeFileThresholdMb?: number,
): Promise<FolderImportPlan> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'analyze_folder_for_import',
    path,
    large_file_threshold_mb: largeFileThresholdMb,
  });
  if (v.kind !== 'folder_import_plan') throw new BridgeError('unexpected_view', '目录体检失败。');
  return v.plan;
}

export async function executeFolderImportPlan(params: {
  plan_id: string;
  answers: Record<string, string>;
  group_overrides?: FolderGroupOverride[];
  session_id?: string | null;
}): Promise<FolderImportExecutionResult> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'execute_folder_import_plan',
    plan_id: params.plan_id,
    answers: params.answers,
    group_overrides: params.group_overrides,
    session_id: params.session_id ?? null,
  });
  if (v.kind !== 'folder_import_executed') throw new BridgeError('unexpected_view', '执行分层整理方案失败。');
  return v.result;
}

export async function retryImportItem(
  batch: string,
  source: ImportAdoption['source'],
): Promise<ImportBatch> {
  const v = await rawInvokeRequest<CoreDesktopView>({
    kind: 'retry_import_item',
    batch,
    source,
  });
  if (v.kind !== 'import_batch_progress') {
    throw new BridgeError('unexpected_view', '单项资料重试回执无法核对。');
  }
  return v.batch;
}

export async function kbBatchDeleteNodes(ids: string[]): Promise<KbBatchMutationResult> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_batch_delete_nodes',
    ids,
  });
  if (v.kind !== 'kb_batch_mutation') {
    throw new BridgeError('unexpected_view', '批量删除图谱节点失败。');
  }
  return {
    affected_nodes: v.affected_nodes,
    affected_edges: v.affected_edges,
    message: v.message,
    project_id: v.project_id,
    project_title: v.project_title,
  };
}

export async function kbBatchGroupProject(params: {
  node_ids: string[];
  project_id?: string | null;
  new_project_title?: string | null;
}): Promise<KbBatchMutationResult> {
  const action: {
    kind: 'kb_batch_group_project';
    node_ids: string[];
    project_id?: string | null;
    new_project_title?: string | null;
  } = {
    kind: 'kb_batch_group_project',
    node_ids: params.node_ids,
  };
  if (params.project_id) action.project_id = params.project_id;
  if (params.new_project_title) action.new_project_title = params.new_project_title;
  const v = await rawInvokeRequest<KbView>(action);
  if (v.kind !== 'kb_batch_mutation') {
    throw new BridgeError('unexpected_view', '批量归入项目失败。');
  }
  return {
    affected_nodes: v.affected_nodes,
    affected_edges: v.affected_edges,
    message: v.message,
    project_id: v.project_id,
    project_title: v.project_title,
  };
}

export async function kbReorganizeSelection(params: {
  node_ids: string[];
  mode?: KbReorganizeMode;
  target_kind?: string | null;
  target_project_id?: string | null;
  new_project_title?: string | null;
}): Promise<KbReorganizeResult> {
  const action: {
    kind: 'kb_reorganize_selection';
    node_ids: string[];
    mode?: KbReorganizeMode;
    target_kind?: string | null;
    target_project_id?: string | null;
    new_project_title?: string | null;
  } = {
    kind: 'kb_reorganize_selection',
    node_ids: params.node_ids,
  };
  if (params.mode) action.mode = params.mode;
  if (params.target_kind) action.target_kind = params.target_kind;
  if (params.target_project_id) action.target_project_id = params.target_project_id;
  if (params.new_project_title) action.new_project_title = params.new_project_title;
  const v = await rawInvokeRequest<KbView>(action);
  if (v.kind !== 'kb_reorganize_result') {
    throw new BridgeError('unexpected_view', '重新整理所选图谱节点失败。');
  }
  return {
    mode: v.mode,
    merged_nodes: v.merged_nodes,
    updated_nodes: v.updated_nodes,
    created_edges: v.created_edges,
    project_id: v.project_id,
    project_title: v.project_title,
    summary: v.summary,
  };
}

export async function kbBuildNodesChatContext(
  node_ids: string[],
): Promise<KbNodesChatContextPayload> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_build_nodes_chat_context',
    node_ids,
  });
  if (v.kind !== 'kb_nodes_chat_context') {
    throw new BridgeError('unexpected_view', '构建图谱会话背景失败。');
  }
  return v.context;
}

export async function kbGetNodeBacklinks(node_id: string): Promise<{
  node_id: string;
  backlinks: KbBacklinkItem[];
  unlinked_mentions: KbUnlinkedMentionItem[];
}> {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_get_node_backlinks', node_id });
  if (v.kind !== 'kb_node_backlinks') {
    throw new BridgeError('unexpected_view', '无法读取节点反向引用与未链接提及。');
  }
  return {
    node_id: v.node_id,
    backlinks: v.backlinks,
    unlinked_mentions: v.unlinked_mentions,
  };
}

export async function kbLinkMention(params: {
  node_id: string;
  target_kind: 'node' | 'timeline';
  target_id: string;
  relation?: string;
}): Promise<KbBatchMutationResult> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_link_mention',
    node_id: params.node_id,
    target_kind: params.target_kind,
    target_id: params.target_id,
    relation: params.relation,
  });
  if (v.kind !== 'kb_batch_mutation') {
    throw new BridgeError('unexpected_view', '建立未链接提及关联失败。');
  }
  return {
    affected_nodes: v.affected_nodes,
    affected_edges: v.affected_edges,
    message: v.message,
    project_id: v.project_id,
    project_title: v.project_title,
  };
}

export async function kbGetHealthReport(): Promise<KbHealthReport> {
  const v = await rawInvokeRequest<KbView>({ kind: 'kb_get_health_report' });
  if (v.kind !== 'kb_health_report') {
    throw new BridgeError('unexpected_view', '无法读取知识库体检报告。');
  }
  return v.report;
}

export async function listWatchedFolders(): Promise<WatchedFolderItem[]> {
  const v = await rawInvokeRequest<KbView>({ kind: 'list_watched_folders' });
  if (v.kind !== 'watched_folders') {
    throw new BridgeError('unexpected_view', '无法读取监控目录列表。');
  }
  return v.folders;
}

export async function addWatchedFolder(params: {
  path: string;
  auto_parse_new?: boolean;
  large_file_threshold_mb?: number;
}): Promise<WatchedFolderItem[]> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'add_watched_folder',
    path: params.path,
    auto_parse_new: params.auto_parse_new,
    large_file_threshold_mb: params.large_file_threshold_mb,
  });
  if (v.kind !== 'watched_folders') {
    throw new BridgeError('unexpected_view', '添加监控目录失败。');
  }
  return v.folders;
}

export async function removeWatchedFolder(id: string): Promise<WatchedFolderItem[]> {
  const v = await rawInvokeRequest<KbView>({ kind: 'remove_watched_folder', id });
  if (v.kind !== 'watched_folders') {
    throw new BridgeError('unexpected_view', '移除监控目录失败。');
  }
  return v.folders;
}

export async function scanWatchedFolder(id?: string): Promise<WatchedFolderScanSummary[]> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'scan_watched_folder',
    id: id || undefined,
  });
  if (v.kind !== 'watched_folder_scan_result') {
    throw new BridgeError('unexpected_view', '扫描监控目录失败。');
  }
  return v.results;
}

export async function addVoiceBookmark(params?: {
  source_id?: string;
  timeline_entry_id?: string;
  offset_ms?: number;
  label?: string;
  category?: VoiceBookmarkCategory;
  note?: string;
}): Promise<VoiceBookmarkItem> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'add_voice_bookmark',
    source_id: params?.source_id,
    timeline_entry_id: params?.timeline_entry_id,
    offset_ms: params?.offset_ms,
    label: params?.label,
    category: params?.category,
    note: params?.note,
  });
  if (v.kind !== 'voice_bookmark') {
    throw new BridgeError('unexpected_view', '创建语音重点标记失败。');
  }
  return v.bookmark;
}

export async function listVoiceBookmarks(params?: {
  source_id?: string;
  timeline_entry_id?: string;
}): Promise<VoiceBookmarkItem[]> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'list_voice_bookmarks',
    source_id: params?.source_id,
    timeline_entry_id: params?.timeline_entry_id,
  });
  if (v.kind !== 'voice_bookmarks') {
    throw new BridgeError('unexpected_view', '无法读取语音重点标记列表。');
  }
  return v.bookmarks;
}

export async function deleteVoiceBookmark(id: string): Promise<VoiceBookmarkItem[]> {
  const v = await rawInvokeRequest<KbView>({ kind: 'delete_voice_bookmark', id });
  if (v.kind !== 'voice_bookmarks') {
    throw new BridgeError('unexpected_view', '删除语音重点标记失败。');
  }
  return v.bookmarks;
}

export async function reassignAudioProject(params: {
  timeline_entry_id: string;
  project_id?: string | null;
  new_project_title?: string | null;
}): Promise<KbBatchMutationResult> {
  const action: {
    kind: 'reassign_audio_project';
    timeline_entry_id: string;
    project_id?: string | null;
    new_project_title?: string | null;
  } = {
    kind: 'reassign_audio_project',
    timeline_entry_id: params.timeline_entry_id,
  };
  if (params.project_id) action.project_id = params.project_id;
  if (params.new_project_title) action.new_project_title = params.new_project_title;
  const v = await rawInvokeRequest<KbView>(action);
  if (v.kind !== 'kb_batch_mutation') {
    throw new BridgeError('unexpected_view', '调整语音项目归属失败。');
  }
  return {
    affected_nodes: v.affected_nodes,
    affected_edges: v.affected_edges,
    message: v.message,
    project_id: v.project_id,
    project_title: v.project_title,
  };
}

export async function kbGetDailyDigest(params?: {
  date?: string | null;
  days?: number | null;
  limit?: number | null;
}): Promise<KbDailyDigestView> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_get_daily_digest',
    date: params?.date ?? undefined,
    days: params?.days ?? undefined,
    limit: params?.limit ?? undefined,
  });
  if (v.kind !== 'kb_daily_digest') {
    throw new BridgeError('unexpected_view', '无法读取每日工作脉络摘要。');
  }
  return v.digest;
}

export async function kbListOpenCommitments(params?: {
  status?: 'open' | 'done' | 'all' | null;
  query?: string | null;
  project_id?: string | null;
  date_from?: string | null;
  date_to?: string | null;
  limit?: number | null;
}): Promise<KbOpenCommitmentsView> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_list_open_commitments',
    status: params?.status ?? undefined,
    query: params?.query ?? undefined,
    project_id: params?.project_id ?? undefined,
    date_from: params?.date_from ?? undefined,
    date_to: params?.date_to ?? undefined,
    limit: params?.limit ?? undefined,
  });
  if (v.kind !== 'kb_open_commitments') {
    throw new BridgeError('unexpected_view', '无法读取待跟进承诺清单。');
  }
  return v.result;
}

export async function kbCompleteCommitment(params: {
  entry_id: string;
  todo_status: 'done' | 'open' | 'cancelled';
  note?: string | null;
}): Promise<KbCommitmentCompletedView> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_complete_commitment',
    entry_id: params.entry_id,
    todo_status: params.todo_status,
    note: params.note ?? undefined,
  });
  if (v.kind !== 'kb_commitment_completed') {
    throw new BridgeError('unexpected_view', '更新待办完成状态失败。');
  }
  return v.result;
}

export async function kbEstimateWeaveCost(
  scope: KbWeaveScope = 'recent_7d',
): Promise<KbWeaveCostEstimate> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_estimate_weave_cost',
    scope,
  });
  if (v.kind !== 'kb_weave_cost_estimate') {
    throw new BridgeError('unexpected_view', '无法获取深度梳理预估信息。');
  }
  return v.estimate;
}

export async function kbGetWeaveStatus(
  runId?: string | null,
): Promise<KbWeaveRunStatusView | null> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_get_weave_status',
    run_id: runId ?? undefined,
  });
  if (v.kind !== 'kb_weave_status') {
    throw new BridgeError('unexpected_view', '无法读取深度梳理运行状态。');
  }
  return v.run;
}

export async function kbStartWeaveRun(params: {
  scope: KbWeaveScope;
  confirmed_token_estimate?: number | null;
  max_token_budget?: number | null;
  engine_override?: string | null;
}): Promise<KbWeaveRunStatusView | null> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_start_weave_run',
    scope: params.scope,
    confirmed_token_estimate: params.confirmed_token_estimate ?? undefined,
    max_token_budget: params.max_token_budget ?? undefined,
    engine_override: params.engine_override ?? undefined,
  });
  if (v.kind !== 'kb_weave_status') {
    throw new BridgeError('unexpected_view', '启动深度梳理任务失败。');
  }
  return v.run;
}

export async function kbResumeWeaveRun(params: {
  run_id: string;
  max_token_budget?: number | null;
}): Promise<KbWeaveRunStatusView | null> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_resume_weave_run',
    run_id: params.run_id,
    max_token_budget: params.max_token_budget ?? undefined,
  });
  if (v.kind !== 'kb_weave_status') {
    throw new BridgeError('unexpected_view', '恢复深度梳理任务失败。');
  }
  return v.run;
}

export async function kbPauseOrCancelWeaveRun(
  runId: string,
  cancel: boolean,
): Promise<KbWeaveRunStatusView | null> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_pause_or_cancel_weave_run',
    run_id: runId,
    cancel,
  });
  if (v.kind !== 'kb_weave_status') {
    throw new BridgeError('unexpected_view', '更新深度梳理任务状态失败。');
  }
  return v.run;
}

export async function kbListWorkstreams(params?: {
  include_archived?: boolean | null;
  limit?: number | null;
}): Promise<KbWorkstreamsView> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_list_workstreams',
    include_archived: params?.include_archived ?? undefined,
    limit: params?.limit ?? undefined,
  });
  if (v.kind !== 'kb_workstreams') {
    throw new BridgeError('unexpected_view', '无法读取工作脉络列表。');
  }
  return v.result;
}

export async function kbListWeaveInsights(params?: {
  status?: string | null;
  kind_filter?: string | null;
  workstream_id?: string | null;
  limit?: number | null;
}): Promise<KbWeaveInsightsView> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_list_weave_insights',
    status: params?.status ?? undefined,
    kind_filter: params?.kind_filter ?? undefined,
    workstream_id: params?.workstream_id ?? undefined,
    limit: params?.limit ?? undefined,
  });
  if (v.kind !== 'kb_weave_insights') {
    throw new BridgeError('unexpected_view', '无法读取工作脉络洞察列表。');
  }
  return v.result;
}

export async function kbResolveWeaveInsight(params: {
  insight_id: string;
  status: 'active' | 'accepted' | 'dismissed' | 'resolved';
  note?: string | null;
}): Promise<{ insight: KbWeaveInsightItem; active_count: number }> {
  const v = await rawInvokeRequest<KbView>({
    kind: 'kb_resolve_weave_insight',
    insight_id: params.insight_id,
    status: params.status,
    note: params.note ?? undefined,
  });
  if (v.kind !== 'kb_weave_insight_resolved') {
    throw new BridgeError('unexpected_view', '更新洞察状态失败。');
  }
  return { insight: v.insight, active_count: v.active_count };
}
