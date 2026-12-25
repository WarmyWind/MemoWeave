import type { KbTimelineEntry } from '../../bridge';

export type QuickCaptureKind = 'note' | 'todo' | 'decision';

export const QUICK_CAPTURE_KINDS: ReadonlyArray<{ value: QuickCaptureKind; label: string; placeholder: string }> = [
  { value: 'note', label: '手记', placeholder: '速记工作进展，支持 #标签，Enter 保存' },
  { value: 'todo', label: '待办', placeholder: '速记待办事项，支持 #标签，Enter 保存' },
  { value: 'decision', label: '决策', placeholder: '速记关键决策，支持 #标签，Enter 保存' },
];

export interface ParsedQuickCaptureDraft {
  entryType: QuickCaptureKind;
  title: string;
  tags: string[];
}

/**
 * Extracts inline `#标签` tokens from a single-line quick-capture string
 * while keeping the clean title intact.
 */
export function parseQuickCaptureDraft(
  rawInput: string,
  entryType: QuickCaptureKind,
): ParsedQuickCaptureDraft | null {
  const tags: string[] = [];
  const seen = new Set<string>();
  const stripped = rawInput
    .replace(/(?:^|\s)#([^\s#，,。.;；!！?？]{1,24})/g, (_m, tag: string) => {
      const clean = tag.trim();
      const key = clean.toLowerCase();
      if (clean && !seen.has(key)) {
        seen.add(key);
        tags.push(clean);
      }
      return ' ';
    })
    .replace(/\s+/g, ' ')
    .trim();

  const title = stripped || rawInput.trim();
  if (!title) return null;
  return {
    entryType,
    title: title.slice(0, 160),
    tags: tags.slice(0, 6),
  };
}

export function buildOptimisticTimelineEntry(
  draft: ParsedQuickCaptureDraft,
  occurredDate: string,
  occurredTime: string,
  tempId = `optimistic:${Date.now()}:${Math.random().toString(36).slice(2, 7)}`,
): KbTimelineEntry {
  return {
    id: tempId,
    entry_type: draft.entryType,
    source_type: 'manual',
    title: draft.title,
    body: '',
    occurred_date: occurredDate,
    occurred_time: occurredTime,
    tags: draft.tags,
    project_id: null,
    project_label: null,
    person_ids: [],
    person_labels: [],
    todo_status: draft.entryType === 'todo' ? 'open' : null,
    archived: false,
    archived_at: null,
    archive_bucket: null,
    archive_reason: null,
    source_ref: null,
    source_label: '手动记录',
    editable: true,
    deletable: true,
    keyframe_path: null,
    visual_summary: null,
    visual_status: null,
    visual_model: null,
  };
}

export function reconcileOptimisticEntry(
  entries: readonly KbTimelineEntry[],
  tempId: string,
  saved: KbTimelineEntry | null,
): KbTimelineEntry[] {
  if (!saved) return entries.filter(e => e.id !== tempId);
  const replaced = entries.map(e => (e.id === tempId ? saved : e));
  if (replaced.some(e => e.id === saved.id)) return replaced;
  return [saved, ...replaced];
}

export function toggleEntryTodoOptimistically(
  entries: readonly KbTimelineEntry[],
  entryId: string,
): { next: KbTimelineEntry[]; nextStatus: 'open' | 'done' | null } {
  let nextStatus: 'open' | 'done' | null = null;
  const next = entries.map(e => {
    if (e.id !== entryId) return e;
    nextStatus = e.todo_status === 'done' ? 'open' : 'done';
    return { ...e, todo_status: nextStatus };
  });
  return { next, nextStatus };
}

export function stepTimelineSelection(
  entries: readonly { id: string }[],
  currentId: string | null,
  direction: 'prev' | 'next',
): string | null {
  if (!entries.length) return null;
  if (!currentId) return direction === 'next' ? entries[0].id : entries[entries.length - 1].id;
  const idx = entries.findIndex(e => e.id === currentId);
  if (idx < 0) return entries[0].id;
  if (direction === 'next') {
    return entries[Math.min(entries.length - 1, idx + 1)].id;
  }
  return entries[Math.max(0, idx - 1)].id;
}
