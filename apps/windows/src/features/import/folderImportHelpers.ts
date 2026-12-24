import type {
  FolderClusterGroup,
  FolderImportExecutionResult,
  FolderImportPlan,
  ImportBatch,
} from '../../bridge';

export type FolderImportStage = 'input' | 'scanning' | 'preview' | 'executing' | 'completed' | 'error';

export interface FolderImportTriggerSpec {
  nonce: number;
  mode: 'pick' | 'path' | 'input' | 'plan';
  path?: string;
  plan?: FolderImportPlan;
  startFreshSession?: boolean;
}

export function resolveInitialFolderImportStage(trigger: FolderImportTriggerSpec | null | undefined): FolderImportStage {
  if (!trigger) return 'input';
  if (trigger.mode === 'plan' && trigger.plan) return 'preview';
  if (trigger.mode === 'path' && trigger.path?.trim()) return 'scanning';
  if (trigger.mode === 'pick') return 'scanning';
  return 'input';
}

export function shouldStartFreshSessionForFolderImport(hasExistingMessagesOrArchive: boolean, requestedFresh?: boolean): boolean {
  return Boolean(hasExistingMessagesOrArchive && requestedFresh !== false);
}

export type ClusterSectionKey = 'project' | 'knowledge' | 'unrelated' | 'ambiguous';

export interface ClusterSection {
  key: ClusterSectionKey;
  label: string;
  groups: FolderClusterGroup[];
}

export const IMPORTANCE_LABEL: Record<string, string> = {
  high: '高',
  medium: '中',
  low: '低',
};

export const CATEGORY_LABEL: Record<string, string> = {
  project: '推进项目',
  knowledge: '知识资料',
  unrelated: '低相关杂项',
  noise: '低相关杂项',
  ambiguous: '待确认',
};

export function formatFolderBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function buildInitialFolderAnswers(plan: FolderImportPlan): Record<string, string> {
  const answers: Record<string, string> = {};
  for (const q of plan.questions) {
    const rec = q.options.find(o => o.recommended) ?? q.options[0];
    if (rec) answers[q.id] = rec.id;
  }
  return answers;
}

export interface FolderPlanMetrics {
  dirs: number;
  files: number;
  projects: number;
  knowledge: number;
  merged: number;
  largeFiles: number;
  noiseFiles: number;
  largeThresholdMb: number;
}

export function computeFolderPlanMetrics(plan: FolderImportPlan): FolderPlanMetrics {
  let projects = 0;
  let knowledge = 0;
  for (const g of plan.groups) {
    if (g.category === 'project') projects += 1;
    else if (g.category === 'knowledge') knowledge += 1;
  }
  return {
    dirs: plan.total_dirs,
    files: plan.total_files,
    projects,
    knowledge,
    merged: plan.merged_group_count,
    largeFiles: plan.large_files.length,
    noiseFiles: plan.noise_files,
    largeThresholdMb: plan.large_file_threshold_mb || 100,
  };
}

const IMPORTANCE_ORDER: Record<string, number> = { high: 0, medium: 1, low: 2 };

export function partitionClusterSections(groups: FolderClusterGroup[]): ClusterSection[] {
  const buckets: Record<ClusterSectionKey, FolderClusterGroup[]> = {
    project: [],
    knowledge: [],
    unrelated: [],
    ambiguous: [],
  };

  for (const g of groups) {
    if (g.category === 'project') buckets.project.push(g);
    else if (g.category === 'knowledge') buckets.knowledge.push(g);
    else if (g.category === 'ambiguous') buckets.ambiguous.push(g);
    else buckets.unrelated.push(g);
  }

  const sortBucket = (list: FolderClusterGroup[]) =>
    list.sort(
      (a, b) =>
        (IMPORTANCE_ORDER[a.importance] ?? 2) - (IMPORTANCE_ORDER[b.importance] ?? 2) ||
        b.parseable_count - a.parseable_count ||
        b.file_count - a.file_count,
    );

  const sections: ClusterSection[] = [
    { key: 'project', label: '推进项目', groups: sortBucket(buckets.project) },
    { key: 'knowledge', label: '知识资料', groups: sortBucket(buckets.knowledge) },
    { key: 'ambiguous', label: '待确认', groups: sortBucket(buckets.ambiguous) },
    { key: 'unrelated', label: '低相关杂项', groups: sortBucket(buckets.unrelated) },
  ];

  return sections.filter(s => s.groups.length > 0);
}

export function isFolderClusterAutoIsolated(
  group: Pick<FolderClusterGroup, 'category' | 'parseable_count' | 'default_include'> & {
    large_file_count?: number;
    role?: string;
  },
  answers: Readonly<Record<string, string>> = {},
): boolean {
  const noisePolicy = answers.q_noise_unrelated ?? answers.misc_policy ?? 'exclude_all_noise';
  const ambigPolicy = answers.q_ambiguous_items ?? 'route_to_knowledge';
  const role = group.role ?? group.category;
  if (role === 'noise') {
    return noisePolicy !== 'import_all' || group.parseable_count === 0;
  }
  if (role === 'unrelated') {
    return (
      (noisePolicy !== 'keep_unrelated_as_archive' && noisePolicy !== 'import_all') ||
      (group.parseable_count === 0 && (group.large_file_count ?? 0) === 0)
    );
  }
  if (role === 'ambiguous') {
    return ambigPolicy === 'skip_ambiguous';
  }
  if (group.parseable_count === 0 && (group.large_file_count ?? 0) === 0) {
    return true;
  }
  return !group.default_include && noisePolicy !== 'import_all';
}

export function formatExecutionSummaryLine(result: FolderImportExecutionResult): string {
  return `新建项目节点 ${result.projects_created} 个 · 知识资料 ${result.knowledge_created} 类 · 关联文档 ${result.documents_linked} 份 · 层级关系 ${result.edges_created} 条 · 索引大文件 ${result.indexed_large_files} 个 · 过滤杂项 ${result.skipped_files} 个`;
}

export interface LiveBatchParseProgress {
  total: number;
  parsed: number;
  partial: number;
  failed: number;
  pending: number;
  done: number;
  percent: number;
  finished: boolean;
}

export function summarizeLiveBatchProgress(batch: ImportBatch | null): LiveBatchParseProgress | null {
  if (!batch) return null;
  const total = Math.max(batch.expected, batch.items.length);
  if (total === 0) {
    return { total: 0, parsed: 0, partial: 0, failed: 0, pending: 0, done: 0, percent: 100, finished: true };
  }
  let parsed = 0;
  let partial = 0;
  let failed = 0;
  let pending = 0;
  for (const item of batch.items) {
    if (item.state === 'parsed') parsed += 1;
    else if (item.state === 'partial') partial += 1;
    else if (item.state === 'failed' || item.state === 'cancelled') failed += 1;
    else pending += 1;
  }
  const accounted = parsed + partial + failed + pending;
  if (accounted < total) pending += total - accounted;
  const done = parsed + partial + failed;
  const percent = Math.min(100, Math.round((done / total) * 100));
  return {
    total,
    parsed,
    partial,
    failed,
    pending,
    done,
    percent,
    finished: batch.cancelled || pending === 0,
  };
}
