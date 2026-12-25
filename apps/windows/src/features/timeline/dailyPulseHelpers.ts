import type {
  KbArchiveMode,
  KbDailyDigestView,
  KbOpenCommitmentsView,
  KbTimelineEntry,
} from '../../bridge';

export type DailyPulseModalityKind = 'voice' | 'screen' | 'document' | 'note';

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
