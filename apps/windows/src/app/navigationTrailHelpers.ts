export type WorkspacePageId = 'chat' | 'timeline' | 'graph';
export type TimelineTabId = 'records' | 'observations' | 'reports';

export interface NavigationTrailEntry {
  page: WorkspacePageId;
  timelineTab?: TimelineTabId;
  date?: string;
  graphPeopleOpen?: boolean;
  graphNodeId?: string | null;
  label?: string;
}

export interface TimelineViewSnapshot {
  date: string;
  scrollTop: number;
  selectedId: string | null;
  sourceFilter: string;
  archiveMode: 'active' | 'archived' | 'all';
  projectFilter: string;
  personFilter: string;
  queryText: string;
  allDatesMode: boolean;
  todoFocusOnly: boolean;
  modalityFocus: string | null;
}

export interface EventJumpTarget {
  id: string;
  nonce: number;
  archived?: boolean;
}

function sameTrailEntry(a: NavigationTrailEntry, b: NavigationTrailEntry): boolean {
  return (
    a.page === b.page &&
    (a.timelineTab ?? 'records') === (b.timelineTab ?? 'records') &&
    (a.date ?? '') === (b.date ?? '') &&
    Boolean(a.graphPeopleOpen) === Boolean(b.graphPeopleOpen) &&
    (a.graphNodeId ?? null) === (b.graphNodeId ?? null)
  );
}

export function formatReturnTrailLabel(entry: NavigationTrailEntry): string {
  if (entry.label?.trim()) return entry.label.trim();
  if (entry.page === 'chat') return '返回原对话';
  if (entry.page === 'graph') {
    return entry.graphPeopleOpen ? '返回人物档案' : '返回知识图谱';
  }
  if (entry.timelineTab === 'observations') return '返回原话观察';
  if (entry.timelineTab === 'reports') return '返回汇报产物';
  return '返回时间线';
}

export function pushNavigationTrail(
  stack: readonly NavigationTrailEntry[],
  entry: NavigationTrailEntry,
  maxDepth = 6,
): NavigationTrailEntry[] {
  const normalized: NavigationTrailEntry = {
    ...entry,
    label: formatReturnTrailLabel(entry),
  };
  const top = stack[stack.length - 1];
  if (top && sameTrailEntry(top, normalized)) {
    return [...stack];
  }
  const next = [...stack, normalized];
  return next.length > maxDepth ? next.slice(next.length - maxDepth) : next;
}

export function popNavigationTrail(
  stack: readonly NavigationTrailEntry[],
): { entry: NavigationTrailEntry | null; nextStack: NavigationTrailEntry[] } {
  if (!stack.length) return { entry: null, nextStack: [] };
  return {
    entry: stack[stack.length - 1],
    nextStack: stack.slice(0, -1),
  };
}

export interface AltBackKeyLike {
  key: string;
  altKey?: boolean;
  ctrlKey?: boolean;
  metaKey?: boolean;
  shiftKey?: boolean;
  isComposing?: boolean;
  keyCode?: number;
  defaultPrevented?: boolean;
}

export interface EditableLike {
  tagName?: string;
  isContentEditable?: boolean;
}

export function isAltBackShortcut(
  e: AltBackKeyLike,
  activeTarget: EditableLike | null | undefined,
  hasOpenModal: boolean,
): boolean {
  if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return false;
  if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return false;
  if (e.key !== 'ArrowLeft') return false;
  if (hasOpenModal) return false;
  if (activeTarget) {
    if (activeTarget.isContentEditable) return false;
    const tag = (activeTarget.tagName || '').toUpperCase();
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return false;
  }
  return true;
}

export function shouldRestoreTimelineScroll(
  snapshot: TimelineViewSnapshot | null | undefined,
  currentDate: string,
  hasFreshTargetJump: boolean,
): boolean {
  if (!snapshot || hasFreshTargetJump) return false;
  if (snapshot.allDatesMode) return true;
  return Boolean(snapshot.date && snapshot.date === currentDate);
}

export function computeCardScrollTopForIndex(params: {
  index: number;
  estimatedItemHeight: number;
  gap: number;
  listOffsetTop: number;
  currentScrollTop: number;
  viewportHeight: number;
}): number | null {
  if (params.index < 0 || params.viewportHeight <= 0) return null;
  const stride = Math.max(24, params.estimatedItemHeight + params.gap);
  const itemTop = params.listOffsetTop + params.index * stride;
  const itemBottom = itemTop + params.estimatedItemHeight;
  const visibleTop = params.currentScrollTop + 8;
  const visibleBottom = params.currentScrollTop + params.viewportHeight - 12;
  if (itemTop >= visibleTop && itemBottom <= visibleBottom) return null;
  if (itemTop < visibleTop) return Math.max(0, Math.round(itemTop - 10));
  return Math.max(0, Math.round(itemBottom - params.viewportHeight + 16));
}
