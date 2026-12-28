import type {
  KbArchiveMode,
  KbDailyDigestTimelineItem,
  KbDailyDigestView,
  KbOpenCommitmentsView,
  KbTimelineEntry,
} from '../../bridge';
import { shiftDay } from '../calendar/dates';

export type DailyPulseWindow = '1d' | '7d';
export type DailyPulseModalityKind = 'voice' | 'screen' | 'document' | 'note';

export interface DailyPulseProjectRollupHighlight {
  projectId: string | null;
  projectTitle: string;
  timelineCount: number;
  openCommitmentCount: number;
  overdueCommitmentCount: number;
  voiceBookmarkCount: number;
  recentTitles: string[];
}

export interface DailyPulseModalityCount {
  kind: DailyPulseModalityKind;
  label: string;
  count: number;
  sourceFilter: 'audio' | 'screen' | 'import' | 'manual';
}

export interface DailyPulseEntityChip {
  id: string;
  label: string;
  kind: 'project' | 'person';
  count: number;
}

export interface DailyPulseSummary {
  shouldShow: boolean;
  heading: string;
  totalMoments: number;
  modalities: DailyPulseModalityCount[];
  openTodos: KbTimelineEntry[];
  openTodoCount: number;
  doneTodoCount: number;
  allTodosCleared: boolean;
  entityChips: DailyPulseEntityChip[];
  globalOpenCommitmentCount: number;
  overdueCommitmentCount: number;
  voiceBookmarkCount: number;
  pulseWindow?: DailyPulseWindow;
  dateRangeLabel?: string;
  projectRollups?: DailyPulseProjectRollupHighlight[];
}

export function isLegacyCommitmentIpcFallbackError(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false;
  const code = (err as { code?: unknown }).code;
  return code === 'unexpected_view' || code === 'unknown_action';
}

export const MODALITY_LABEL_BY_KIND: Record<DailyPulseModalityKind, string> = {
  voice: '语音',
  screen: '屏幕',
  document: '文档',
  note: '手记',
};

const MODALITY_META: Record<
  DailyPulseModalityKind,
  { label: string; sourceFilter: 'audio' | 'screen' | 'import' | 'manual' }
> = {
  voice: { label: MODALITY_LABEL_BY_KIND.voice, sourceFilter: 'audio' },
  screen: { label: MODALITY_LABEL_BY_KIND.screen, sourceFilter: 'screen' },
  document: { label: MODALITY_LABEL_BY_KIND.document, sourceFilter: 'import' },
  note: { label: MODALITY_LABEL_BY_KIND.note, sourceFilter: 'manual' },
};

const MODALITY_ORDER: readonly DailyPulseModalityKind[] = ['voice', 'screen', 'document', 'note'];

export function isCleanEntityLabel(raw?: string | null): boolean {
  const s = (raw ?? '').trim();
  if (!s) return false;
  return !s.startsWith('entity:') && !s.startsWith('person-mention:');
}

export function classifyEntryModality(entry: KbTimelineEntry): DailyPulseModalityKind {
  if (
    entry.source_type === 'audio' ||
    entry.entry_type === 'voice' ||
    (entry.source_type === 'mobile' && entry.entry_type === 'voice')
  ) {
    return 'voice';
  }
  if (entry.source_type === 'screen') {
    return 'screen';
  }
  if (
    entry.source_type === 'import' ||
    entry.entry_type === 'import_doc' ||
    entry.entry_type === 'import_batch'
  ) {
    return 'document';
  }
  return 'note';
}

export interface PulseFocusFilter {
  todoFocusOnly: boolean;
  modalityFocus: DailyPulseModalityKind | null;
}

export function filterEntriesByTodoFocus(
  entries: readonly KbTimelineEntry[],
  todoFocusOnly: boolean,
): KbTimelineEntry[] {
  if (!todoFocusOnly) return entries as KbTimelineEntry[];
  return entries.filter(e => e.entry_type === 'todo' && e.todo_status !== 'done');
}

export function filterEntriesByPulseFocus(
  entries: readonly KbTimelineEntry[],
  focus: PulseFocusFilter,
): KbTimelineEntry[] {
  if (focus.todoFocusOnly) {
    return entries.filter(e => e.entry_type === 'todo' && e.todo_status !== 'done');
  }
  if (focus.modalityFocus) {
    return entries.filter(e => classifyEntryModality(e) === focus.modalityFocus);
  }
  return entries as KbTimelineEntry[];
}

export function computeDesktopDailyPulse(input: {
  entries: readonly KbTimelineEntry[];
  date: string;
  today: string;
  allDatesMode: boolean;
  archiveMode: KbArchiveMode;
  personLabelById?: ReadonlyMap<string, string>;
  digest?: KbDailyDigestView | null;
  globalCommitments?: KbOpenCommitmentsView | null;
}): DailyPulseSummary {
  const { entries, date, today, allDatesMode, archiveMode, personLabelById, digest, globalCommitments } = input;
  const heading = allDatesMode
    ? '活跃脉络与待办'
    : !today || !date || date === today
      ? '今日脉络与待办'
      : `${date} 脉络与待办`;

  const globalOpenCommitmentCount = Math.max(
    0,
    globalCommitments?.total_matched ?? digest?.stats.open_commitment_count ?? 0,
  );
  const overdueCommitmentCount = Math.max(0, globalCommitments?.overdue_count ?? 0);
  const voiceBookmarkCount = Math.max(0, digest?.stats.voice_bookmark_count ?? 0);

  if (
    archiveMode === 'archived' ||
    (entries.length === 0 && globalOpenCommitmentCount === 0 && voiceBookmarkCount === 0)
  ) {
    return {
      shouldShow: false,
      heading,
      totalMoments: 0,
      modalities: [],
      openTodos: [],
      openTodoCount: 0,
      doneTodoCount: 0,
      allTodosCleared: false,
      entityChips: [],
      globalOpenCommitmentCount: 0,
      overdueCommitmentCount: 0,
      voiceBookmarkCount: 0,
    };
  }

  const modalityCounts: Record<DailyPulseModalityKind, number> = {
    voice: 0,
    screen: 0,
    document: 0,
    note: 0,
  };
  const openTodos: KbTimelineEntry[] = [];
  let doneTodoCount = 0;

  const entityMap = new Map<string, DailyPulseEntityChip>();

  const bumpEntity = (id: string, label: string, kind: 'project' | 'person') => {
    const existing = entityMap.get(id);
    if (existing) {
      existing.count += 1;
      return;
    }
    entityMap.set(id, { id, label, kind, count: 1 });
  };

  for (const entry of entries) {
    if (entry.archived) continue;
    modalityCounts[classifyEntryModality(entry)] += 1;

    if (entry.entry_type === 'todo') {
      if (entry.todo_status === 'done') {
        doneTodoCount += 1;
      } else {
        openTodos.push(entry);
      }
    }

    if (entry.project_id && isCleanEntityLabel(entry.project_label)) {
      bumpEntity(entry.project_id, entry.project_label!.trim(), 'project');
    }

    if (Array.isArray(entry.person_ids)) {
      entry.person_ids.forEach((pid, idx) => {
        if (!pid) return;
        const candidate = entry.person_labels?.[idx] || personLabelById?.get(pid) || '';
        if (isCleanEntityLabel(candidate)) {
          bumpEntity(pid, candidate.trim(), 'person');
        }
      });
    }
  }

  const totalMoments =
    modalityCounts.voice + modalityCounts.screen + modalityCounts.document + modalityCounts.note;

  if (
    totalMoments === 0 &&
    openTodos.length === 0 &&
    globalOpenCommitmentCount === 0 &&
    voiceBookmarkCount === 0
  ) {
    return {
      shouldShow: false,
      heading,
      totalMoments: 0,
      modalities: [],
      openTodos: [],
      openTodoCount: 0,
      doneTodoCount: 0,
      allTodosCleared: false,
      entityChips: [],
      globalOpenCommitmentCount: 0,
      overdueCommitmentCount: 0,
      voiceBookmarkCount: 0,
    };
  }

  const modalities: DailyPulseModalityCount[] = [];
  for (const kind of MODALITY_ORDER) {
    if (modalityCounts[kind] > 0) {
      modalities.push({
        kind,
        label: MODALITY_META[kind].label,
        count: modalityCounts[kind],
        sourceFilter: MODALITY_META[kind].sourceFilter,
      });
    }
  }

  openTodos.sort(
    (a, b) =>
      b.occurred_date.localeCompare(a.occurred_date) ||
      b.occurred_time.localeCompare(a.occurred_time),
  );

  const entityChips = Array.from(entityMap.values())
    .sort((a, b) => {
      if (b.count !== a.count) return b.count - a.count;
      if (a.kind !== b.kind) return a.kind === 'project' ? -1 : 1;
      return a.label.localeCompare(b.label, 'zh-CN');
    })
    .slice(0, 6);

  return {
    shouldShow: true,
    heading,
    totalMoments,
    modalities,
    openTodos,
    openTodoCount: openTodos.length,
    doneTodoCount,
    allTodosCleared: doneTodoCount > 0 && openTodos.length === 0,
    entityChips,
    globalOpenCommitmentCount,
    overdueCommitmentCount,
    voiceBookmarkCount,
  };
}

export function buildDailyPulseBriefMarkdown(
  pulse: DailyPulseSummary,
  opts?: { date?: string; entries?: readonly KbTimelineEntry[] },
): string {
  const dateLabel = opts?.date?.trim();
  const title =
    dateLabel && !pulse.heading.includes(dateLabel)
      ? `# ${pulse.heading}（${dateLabel}）`
      : `# ${pulse.heading}`;
  const lines: string[] = [title, ''];

  const summaryBits: string[] = [];
  if (pulse.totalMoments > 0) {
    const modBreakdown = pulse.modalities.map(m => `${m.label} ${m.count}`).join(' · ');
    summaryBits.push(`共 ${pulse.totalMoments} 条工作沉淀${modBreakdown ? `（${modBreakdown}）` : ''}`);
  }
  if (pulse.voiceBookmarkCount > 0) {
    summaryBits.push(`语音重点 ${pulse.voiceBookmarkCount} 处`);
  }
  if (summaryBits.length > 0) {
    lines.push(`> ${summaryBits.join(' · ')}`, '');
  }

  if (pulse.openTodos.length > 0 || pulse.allTodosCleared || pulse.globalOpenCommitmentCount > pulse.openTodoCount) {
    lines.push('## 待跟进事项');
    if (pulse.openTodos.length > 0) {
      for (const todo of pulse.openTodos.slice(0, 12)) {
        const timePart = todo.occurred_time ? `（${todo.occurred_time}）` : '';
        const projectPart = isCleanEntityLabel(todo.project_label) ? ` [${todo.project_label!.trim()}]` : '';
        lines.push(`- [ ] ${todo.title.trim()}${projectPart}${timePart}`);
      }
      if (pulse.openTodos.length > 12) {
        lines.push(`- …其余 ${pulse.openTodos.length - 12} 项待办请回工作台查看`);
      }
    } else if (pulse.allTodosCleared) {
      lines.push(`- 当前范围 ${pulse.doneTodoCount} 项待办已全部完成`);
    }
    if (pulse.globalOpenCommitmentCount > pulse.openTodoCount) {
      const overdueText =
        pulse.overdueCommitmentCount > 0
          ? `（含 ${pulse.overdueCommitmentCount} 项已过原定节点）`
          : '';
      lines.push(`- 跨日待跟进共 ${pulse.globalOpenCommitmentCount} 项${overdueText}`);
    }
    lines.push('');
  }

  const keyRecords = (opts?.entries ?? [])
    .filter(e => !e.archived && e.entry_type !== 'todo' && Boolean(e.title?.trim()))
    .slice(0, 8);
  if (keyRecords.length > 0) {
    lines.push('## 关键工作记录');
    for (const rec of keyRecords) {
      const modLabel = MODALITY_LABEL_BY_KIND[classifyEntryModality(rec)];
      const timePart = rec.occurred_time ? `${rec.occurred_time} ` : '';
      lines.push(`- ${timePart}[${modLabel}] ${rec.title.trim()}`);
    }
    lines.push('');
  }

  const projects = pulse.entityChips.filter(c => c.kind === 'project');
  const people = pulse.entityChips.filter(c => c.kind === 'person');
  if (projects.length > 0 || people.length > 0) {
    lines.push('## 活跃项目与协作人');
    if (projects.length > 0) {
      lines.push(`- 涉及项目：${projects.map(p => p.label).join('、')}`);
    }
    if (people.length > 0) {
      lines.push(`- 相关人物：${people.map(p => p.label).join('、')}`);
    }
    lines.push('');
  }

  return lines.join('\n').trim();
}

const VOICE_BOOKMARK_CATEGORY_LABELS: Record<string, string> = {
  decision: '关键决策',
  action: '待办行动',
  question: '待确认',
  risk: '风险提醒',
  highlight: '重点标记',
};

function classifyDigestTimelineItemModality(item: KbDailyDigestTimelineItem): DailyPulseModalityKind {
  const src = (item.source_label ?? '').toLowerCase();
  if (
    item.entry_type === 'voice' ||
    src.includes('语音') ||
    src.includes('录音') ||
    src.includes('麦克风') ||
    src.includes('audio')
  ) {
    return 'voice';
  }
  if (
    item.entry_type === 'work_event' ||
    src.includes('屏幕') ||
    src.includes('窗口') ||
    src.includes('screen')
  ) {
    return 'screen';
  }
  if (
    item.entry_type === 'import_doc' ||
    item.entry_type === 'import_batch' ||
    src.includes('导入') ||
    src.includes('文档') ||
    src.includes('import')
  ) {
    return 'document';
  }
  return 'note';
}

function formatOffsetMmSs(offsetMs?: number | null): string {
  if (typeof offsetMs !== 'number' || !Number.isFinite(offsetMs) || offsetMs < 0) return '';
  const totalSec = Math.floor(offsetMs / 1000);
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

function resolveWeeklyRangeLabel(weeklyDigest?: KbDailyDigestView | null, date?: string, today?: string): string {
  if (weeklyDigest?.date_from && weeklyDigest?.date_to) {
    return `${weeklyDigest.date_from} ~ ${weeklyDigest.date_to}`;
  }
  const anchor = (date || today || '').trim();
  if (/^\d{4}-\d{2}-\d{2}$/.test(anchor)) {
    return `${shiftDay(anchor, -6)} ~ ${anchor}`;
  }
  return '近7天';
}

export function computeWeeklyPulseSummary(input: {
  weeklyDigest: KbDailyDigestView | null;
  fallbackPulse: DailyPulseSummary;
  globalCommitments?: KbOpenCommitmentsView | null;
  archiveMode?: KbArchiveMode;
  date?: string;
  today?: string;
}): DailyPulseSummary {
  const { weeklyDigest, fallbackPulse, globalCommitments, archiveMode, date, today } = input;
  const heading = '近7天脉络与周报';
  const dateRangeLabel = resolveWeeklyRangeLabel(weeklyDigest, date, today);

  if (archiveMode === 'archived') {
    return {
      ...fallbackPulse,
      shouldShow: false,
      heading,
      pulseWindow: '7d',
      dateRangeLabel,
      projectRollups: [],
    };
  }

  if (!weeklyDigest) {
    return {
      ...fallbackPulse,
      shouldShow: true,
      heading,
      pulseWindow: '7d',
      dateRangeLabel,
      projectRollups: [],
    };
  }

  const modalityCounts: Record<DailyPulseModalityKind, number> = {
    voice: 0,
    screen: 0,
    document: 0,
    note: 0,
  };

  const byTypeSum = Object.values(weeklyDigest.stats?.by_entry_type ?? {}).reduce(
    (sum, raw) => sum + Math.max(0, Number(raw) || 0),
    0,
  );

  if (byTypeSum > weeklyDigest.timeline_entries.length && weeklyDigest.stats?.by_entry_type) {
    for (const [entryType, rawCount] of Object.entries(weeklyDigest.stats.by_entry_type)) {
      const count = Math.max(0, Number(rawCount) || 0);
      if (!count) continue;
      if (entryType === 'voice') modalityCounts.voice += count;
      else if (entryType === 'work_event') modalityCounts.screen += count;
      else if (entryType === 'import_doc' || entryType === 'import_batch') modalityCounts.document += count;
      else modalityCounts.note += count;
    }
  } else if (weeklyDigest.timeline_entries.length > 0) {
    for (const item of weeklyDigest.timeline_entries) {
      modalityCounts[classifyDigestTimelineItemModality(item)] += 1;
    }
  } else if (weeklyDigest.stats?.by_entry_type) {
    for (const [entryType, rawCount] of Object.entries(weeklyDigest.stats.by_entry_type)) {
      const count = Math.max(0, Number(rawCount) || 0);
      if (!count) continue;
      if (entryType === 'voice') modalityCounts.voice += count;
      else if (entryType === 'work_event') modalityCounts.screen += count;
      else if (entryType === 'import_doc' || entryType === 'import_batch') modalityCounts.document += count;
      else modalityCounts.note += count;
    }
  }

  const modalitySum =
    modalityCounts.voice + modalityCounts.screen + modalityCounts.document + modalityCounts.note;
  const totalMoments = Math.max(weeklyDigest.stats?.timeline_count ?? 0, modalitySum);

  const modalities: DailyPulseModalityCount[] = [];
  for (const kind of MODALITY_ORDER) {
    if (modalityCounts[kind] > 0) {
      modalities.push({
        kind,
        label: MODALITY_META[kind].label,
        count: modalityCounts[kind],
        sourceFilter: MODALITY_META[kind].sourceFilter,
      });
    }
  }

  const projectRollups: DailyPulseProjectRollupHighlight[] = (weeklyDigest.project_rollups ?? [])
    .filter(r => isCleanEntityLabel(r.project_title))
    .map(r => ({
      projectId: r.project_id ? r.project_id.trim() : null,
      projectTitle: r.project_title.trim(),
      timelineCount: Math.max(0, r.timeline_count ?? 0),
      openCommitmentCount: Math.max(0, r.open_commitment_count ?? 0),
      overdueCommitmentCount: Math.max(0, r.overdue_commitment_count ?? 0),
      voiceBookmarkCount: Math.max(0, r.voice_bookmark_count ?? 0),
      recentTitles: (r.recent_titles ?? [])
        .map(t => t.trim())
        .filter(t => t.length > 0 && isCleanEntityLabel(t))
        .slice(0, 3),
    }))
    .sort((a, b) => {
      const scoreB = b.timelineCount + b.openCommitmentCount * 2 + b.voiceBookmarkCount;
      const scoreA = a.timelineCount + a.openCommitmentCount * 2 + a.voiceBookmarkCount;
      if (scoreB !== scoreA) return scoreB - scoreA;
      return a.projectTitle.localeCompare(b.projectTitle, 'zh-CN');
    })
    .slice(0, 6);

  const chipMap = new Map<string, DailyPulseEntityChip>();
  for (const r of projectRollups) {
    if (!r.projectId) continue;
    chipMap.set(r.projectId, {
      id: r.projectId,
      label: r.projectTitle,
      kind: 'project',
      count: Math.max(1, r.timelineCount || r.openCommitmentCount),
    });
  }
  for (const node of weeklyDigest.active_nodes ?? []) {
    if (node.kind !== 'project' && node.kind !== 'person') continue;
    if (!node.id || !isCleanEntityLabel(node.title)) continue;
    if (chipMap.has(node.id)) continue;
    chipMap.set(node.id, {
      id: node.id,
      label: node.title.trim(),
      kind: node.kind,
      count: 1,
    });
  }

  const entityChips = Array.from(chipMap.values())
    .sort((a, b) => {
      if (b.count !== a.count) return b.count - a.count;
      if (a.kind !== b.kind) return a.kind === 'project' ? -1 : 1;
      return a.label.localeCompare(b.label, 'zh-CN');
    })
    .slice(0, 6);

  const digestCommitments = weeklyDigest.open_commitments ?? [];
  const overdueFromDigest = digestCommitments.filter(c => c.overdue).length;
  const globalOpenCommitmentCount = Math.max(
    globalCommitments?.total_matched ?? 0,
    weeklyDigest.stats?.open_commitment_count ?? 0,
    digestCommitments.length,
  );
  const overdueCommitmentCount = Math.max(
    globalCommitments?.overdue_count ?? 0,
    overdueFromDigest,
  );
  const rollupBookmarkTotal = Object.values(weeklyDigest.voice_bookmark_rollup ?? {}).reduce(
    (sum, v) => sum + Math.max(0, Number(v) || 0),
    0,
  );
  const voiceBookmarkCount = Math.max(
    weeklyDigest.stats?.voice_bookmark_count ?? 0,
    weeklyDigest.voice_bookmarks?.length ?? 0,
    rollupBookmarkTotal,
  );

  return {
    shouldShow: true,
    heading,
    totalMoments,
    modalities,
    openTodos: fallbackPulse.openTodos,
    openTodoCount: Math.max(digestCommitments.length, weeklyDigest.stats?.open_commitment_count ?? 0),
    doneTodoCount: fallbackPulse.doneTodoCount,
    allTodosCleared: false,
    entityChips,
    globalOpenCommitmentCount,
    overdueCommitmentCount,
    voiceBookmarkCount,
    pulseWindow: '7d',
    dateRangeLabel,
    projectRollups,
  };
}

export function buildWeeklyPulseBriefMarkdown(
  pulse: DailyPulseSummary,
  weeklyDigest?: KbDailyDigestView | null,
  opts?: { entries?: readonly KbTimelineEntry[] },
): string {
  const rangeLabel = resolveWeeklyRangeLabel(weeklyDigest);
  const displayRange =
    weeklyDigest?.date_from && weeklyDigest?.date_to
      ? `${weeklyDigest.date_from} ~ ${weeklyDigest.date_to}`
      : (pulse.dateRangeLabel || rangeLabel);
  const lines: string[] = [`# 近7天工作周报 · ${displayRange}`, ''];

  const summaryBits: string[] = [];
  if (pulse.totalMoments > 0) {
    const modBreakdown = pulse.modalities.map(m => `${m.label} ${m.count}`).join(' · ');
    summaryBits.push(`共 ${pulse.totalMoments} 条工作沉淀${modBreakdown ? `（${modBreakdown}）` : ''}`);
  }
  const openCount = Math.max(pulse.openTodoCount, pulse.globalOpenCommitmentCount);
  if (openCount > 0) {
    const overduePart =
      pulse.overdueCommitmentCount > 0
        ? `（含 ${pulse.overdueCommitmentCount} 项已过原定节点）`
        : '';
    summaryBits.push(`待跟进承诺 ${openCount} 项${overduePart}`);
  }
  if (pulse.voiceBookmarkCount > 0) {
    const catEntries = Object.entries(weeklyDigest?.voice_bookmark_rollup ?? {})
      .filter(([, cnt]) => Number(cnt) > 0)
      .map(([cat, cnt]) => `${VOICE_BOOKMARK_CATEGORY_LABELS[cat] ?? '重点'} ${cnt}`);
    const catDetail = catEntries.length > 0 ? `（${catEntries.join(' · ')}）` : '';
    summaryBits.push(`语音重点 ${pulse.voiceBookmarkCount} 处${catDetail}`);
  }
  if (summaryBits.length > 0) {
    lines.push(`> ${summaryBits.join(' · ')}`, '');
  }

  const rollups = pulse.projectRollups ?? [];
  const projectChips = pulse.entityChips.filter(c => c.kind === 'project');
  if (rollups.length > 0 || projectChips.length > 0) {
    lines.push('## 重点项目进展');
    if (rollups.length > 0) {
      for (const r of rollups.slice(0, 8)) {
        const parts: string[] = [];
        if (r.timelineCount > 0) parts.push(`沉淀 ${r.timelineCount} 条`);
        if (r.openCommitmentCount > 0) {
          const overdueTxt =
            r.overdueCommitmentCount > 0 ? `（含 ${r.overdueCommitmentCount} 项已过原定节点）` : '';
          parts.push(`待跟进 ${r.openCommitmentCount} 项${overdueTxt}`);
        }
        if (r.voiceBookmarkCount > 0) parts.push(`语音重点 ${r.voiceBookmarkCount} 处`);
        lines.push(`- **${r.projectTitle}**${parts.length > 0 ? `：${parts.join('，')}` : ''}`);
        for (const t of r.recentTitles.slice(0, 2)) {
          lines.push(`  - ${t}`);
        }
      }
    } else {
      for (const chip of projectChips) {
        lines.push(`- **${chip.label}**${chip.count > 1 ? `（活跃 ${chip.count} 次）` : ''}`);
      }
    }
    lines.push('');
  }

  const digestCommitments = weeklyDigest?.open_commitments ?? [];
  if (digestCommitments.length > 0 || pulse.openTodos.length > 0 || pulse.globalOpenCommitmentCount > 0) {
    lines.push('## 待跟进承诺与待办');
    if (digestCommitments.length > 0) {
      for (const item of digestCommitments.slice(0, 12)) {
        const title = item.title.trim();
        if (!title) continue;
        const suffix = item.overdue
          ? `（已过原定节点${item.occurred_date ? ` · ${item.occurred_date}` : ''}）`
          : item.occurred_date
            ? `（${item.occurred_date}）`
            : '';
        lines.push(`- [ ] ${title}${suffix}`);
      }
      if (digestCommitments.length > 12) {
        lines.push(`- …其余 ${digestCommitments.length - 12} 项待跟进请回工作台查看`);
      }
    } else if (pulse.openTodos.length > 0) {
      for (const todo of pulse.openTodos.slice(0, 12)) {
        const projectPart = isCleanEntityLabel(todo.project_label) ? ` [${todo.project_label!.trim()}]` : '';
        const datePart = todo.occurred_date ? `（${todo.occurred_date}）` : '';
        lines.push(`- [ ] ${todo.title.trim()}${projectPart}${datePart}`);
      }
    } else {
      const overdueText =
        pulse.overdueCommitmentCount > 0
          ? `（含 ${pulse.overdueCommitmentCount} 项已过原定节点）`
          : '';
      lines.push(`- 当前共有 ${pulse.globalOpenCommitmentCount} 项跨日待跟进承诺${overdueText}`);
    }
    lines.push('');
  }

  const bookmarks = weeklyDigest?.voice_bookmarks ?? [];
  if (bookmarks.length > 0) {
    lines.push('## 语音重点标记');
    for (const bm of bookmarks.slice(0, 6)) {
      const label = VOICE_BOOKMARK_CATEGORY_LABELS[bm.category] ?? '重点标记';
      const ts = formatOffsetMmSs(bm.offset_ms);
      const rawLabel = (bm.label || '').replace(/\s+/g, ' ').trim();
      const rawNote = (bm.note || '').replace(/\s+/g, ' ').trim();
      const rawText = rawLabel && rawNote && rawNote !== rawLabel ? `${rawLabel} — ${rawNote}` : (rawLabel || rawNote);
      const snippet = rawText.length > 84 ? `${rawText.slice(0, 84)}…` : rawText;
      const prefix = ts ? `[${label} ${ts}]` : `[${label}]`;
      lines.push(`- ${prefix} ${snippet || '已记录语音标记'}`);
    }
    lines.push('');
  }

  const digestRecords = (weeklyDigest?.timeline_entries ?? [])
    .filter(e => e.entry_type !== 'todo' && Boolean(e.title?.trim()))
    .slice(0, 6);
  if (digestRecords.length > 0) {
    lines.push('## 近期关键记录');
    for (const rec of digestRecords) {
      const modLabel = MODALITY_LABEL_BY_KIND[classifyDigestTimelineItemModality(rec)];
      const datePart = rec.occurred_date ? `${rec.occurred_date} ` : '';
      lines.push(`- ${datePart}[${modLabel}] ${rec.title.trim()}`);
    }
    lines.push('');
  } else if ((opts?.entries ?? []).length > 0) {
    const fallbackRecs = (opts?.entries ?? [])
      .filter(e => !e.archived && e.entry_type !== 'todo' && Boolean(e.title?.trim()))
      .slice(0, 6);
    if (fallbackRecs.length > 0) {
      lines.push('## 近期关键记录');
      for (const rec of fallbackRecs) {
        const modLabel = MODALITY_LABEL_BY_KIND[classifyEntryModality(rec)];
        const datePart = rec.occurred_date ? `${rec.occurred_date} ` : '';
        lines.push(`- ${datePart}[${modLabel}] ${rec.title.trim()}`);
      }
      lines.push('');
    }
  }

  const people = pulse.entityChips.filter(c => c.kind === 'person');
  if (people.length > 0) {
    lines.push('## 活跃协作人');
    lines.push(`- 相关人物：${people.map(p => p.label).join('、')}`);
    lines.push('');
  }

  return lines.join('\n').trim();
}

export function buildTimelineChatSummaryPrompt(
  pulse: DailyPulseSummary,
  opts?: {
    date?: string;
    entries?: readonly KbTimelineEntry[];
    weeklyDigest?: KbDailyDigestView | null;
  },
): string {
  const isWeekly = pulse.pulseWindow === '7d';
  const weeklyDigest = opts?.weeklyDigest ?? null;
  const dateLabel = opts?.date?.trim() || '';
  const rangeLabel = isWeekly
    ? (pulse.dateRangeLabel || resolveWeeklyRangeLabel(weeklyDigest, dateLabel))
    : dateLabel;

  const lines: string[] = [
    isWeekly
      ? `请帮我梳理并总结近 7 天（${rangeLabel}）的工作脉络与重点事项：`
      : `请帮我梳理并总结${dateLabel ? ` ${dateLabel} ` : '今日'}的工作脉络与重点事项：`,
  ];

  const statBits: string[] = [];
  if (pulse.totalMoments > 0) {
    const modBreakdown = pulse.modalities.map(m => `${m.label} ${m.count}`).join('、');
    statBits.push(`共记录 ${pulse.totalMoments} 条工作沉淀${modBreakdown ? `（${modBreakdown}）` : ''}`);
  }
  if (pulse.voiceBookmarkCount > 0) {
    statBits.push(`语音重点标记 ${pulse.voiceBookmarkCount} 处`);
  }
  if (statBits.length > 0) {
    lines.push(`- 沉淀概览：${statBits.join('；')}`);
  }

  if (isWeekly) {
    const rollups = (pulse.projectRollups ?? [])
      .filter(r => {
        const title = r.projectTitle.trim();
        return Boolean(title) && title !== '未归属项目' && title !== '未分类' && title !== '未分类项目';
      })
      .slice(0, 5);
    if (rollups.length > 0) {
      const rollupSummary = rollups
        .map(r => {
          const bits: string[] = [];
          if (r.timelineCount > 0) bits.push(`${r.timelineCount} 条记录`);
          if (r.openCommitmentCount > 0) bits.push(`${r.openCommitmentCount} 项待跟进`);
          return bits.length > 0 ? `${r.projectTitle}（${bits.join('，')}）` : r.projectTitle;
        })
        .join('；');
      lines.push(`- 重点项目：${rollupSummary}`);
    }
  }

  const projects = pulse.entityChips.filter(c => c.kind === 'project' && isCleanEntityLabel(c.label));
  const people = pulse.entityChips.filter(c => c.kind === 'person' && isCleanEntityLabel(c.label));
  if (!isWeekly && projects.length > 0) {
    lines.push(`- 涉及项目：${projects.map(p => p.label).join('、')}`);
  }
  if (people.length > 0) {
    lines.push(`- 活跃协作人：${people.map(p => p.label).join('、')}`);
  }

  const weeklyTodos = isWeekly ? (weeklyDigest?.open_commitments ?? []) : [];
  if (weeklyTodos.length > 0) {
    const todoTitles = weeklyTodos
      .slice(0, 6)
      .map(item => `${item.title.trim()}${item.overdue ? '（已过原定节点）' : ''}`)
      .filter(Boolean);
    if (todoTitles.length > 0) {
      lines.push(`- 待跟进事项（共 ${Math.max(weeklyTodos.length, pulse.globalOpenCommitmentCount)} 项）：${todoTitles.join('；')}`);
    }
  } else if (pulse.openTodos.length > 0) {
    const todoTitles = pulse.openTodos
      .slice(0, 6)
      .map(t => t.title.trim())
      .filter(Boolean);
    if (todoTitles.length > 0) {
      lines.push(`- 未完成待办（共 ${pulse.openTodoCount} 项）：${todoTitles.join('；')}`);
    }
  } else if (pulse.allTodosCleared) {
    lines.push(`- 待办进度：当前 ${pulse.doneTodoCount} 项待办已全部完成`);
  }

  if (pulse.globalOpenCommitmentCount > pulse.openTodoCount && !isWeekly) {
    const overdueHint =
      pulse.overdueCommitmentCount > 0 ? `（含 ${pulse.overdueCommitmentCount} 项已过原定节点）` : '';
    lines.push(`- 跨日待跟进：共 ${pulse.globalOpenCommitmentCount} 项${overdueHint}`);
  }

  const keyEntries = isWeekly && (weeklyDigest?.timeline_entries?.length ?? 0) > 0
    ? weeklyDigest!.timeline_entries
        .filter(e => e.entry_type !== 'todo' && Boolean(e.title?.trim()))
        .slice(0, 6)
        .map(e => e.title.trim())
    : (opts?.entries ?? [])
        .filter(e => !e.archived && e.entry_type !== 'todo' && Boolean(e.title?.trim()))
        .slice(0, 6)
        .map(e => e.title.trim());

  if (keyEntries.length > 0) {
    lines.push(`- 关键工作记录：${keyEntries.join('；')}`);
  }

  lines.push(
    isWeekly
      ? '请提炼本周核心进展、关键决策、未收口待办的优先顺序，以及下阶段行动建议。'
      : '请提炼关键进展、未完成待办的优先顺序，以及接下来的行动建议。',
  );

  return lines.join('\n');
}
