import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import {
  Archive, ArchiveRestore, Calendar, CheckCircle2, CheckSquare, ChevronDown, Clock, Edit3, FileText, Flag,
  FolderKanban, FolderPlus, Image as ImageIcon, MessageSquareQuote, Mic, Monitor, Plus, Scale,
  Search, Share2, SlidersHorizontal, Smartphone, Sparkles, Square, StickyNote, Trash2, Users, X,
} from 'lucide-react';
import { toast } from 'sonner';
import {
  kbArchiveItems,
  kbCompleteCommitment,
  kbCreateTimelineEntry,
  kbDeleteTimelineEntry,
  kbGetDailyDigest,
  kbListOpenCommitments,
  kbQueryTimeline,
  kbRestoreTimelineEntry,
  kbSmartCurateTimeline,
  kbUnarchiveItems,
  kbUpdateTimelineEntry,
  type Item,
  type KbArchiveMode,
  type KbCommitmentItem,
  type KbDailyDigestView,
  type KbOpenCommitmentsView,
  type KbTimelineEntry,
  type KbTimelineSnapshot,
} from '../../bridge';
import {
  computeCardScrollTopForIndex,
  shouldRestoreTimelineScroll,
  type TimelineViewSnapshot,
} from '../../app/navigationTrailHelpers';
import { UiPopover } from '../../components/ui/Popover';
import { VirtualList } from '../../components/VirtualList';
import { subscribeStateChange } from '../../lib/useEventSync';
import { AudioAttributionBanner } from '../chat/AudioAttributionCard';
import { EventDataControl } from '../events/EventDataControl';
import { EventReader } from '../events/EventReader';
import { stripLegacyVisualSummary, stripMarkdownToPlain } from '../events/visualText';
import { formatLocalIsoDate } from '../search/commandPaletteHelpers';
import { KbTimelineEntryModal } from './KbTimelineEntryModal';
import { DailyPulseStrip } from './DailyPulseStrip';
import {
  computeDesktopDailyPulse,
  computeWeeklyPulseSummary,
  filterEntriesByPulseFocus,
  isLegacyCommitmentIpcFallbackError,
  MODALITY_LABEL_BY_KIND,
  type DailyPulseModalityKind,
  type DailyPulseWindow,
} from './dailyPulseHelpers';
import { PostMeetingSummariesBanner } from './PostMeetingSummariesBanner';
import {
  buildOptimisticTimelineEntry,
  parseQuickCaptureDraft,
  QUICK_CAPTURE_KINDS,
  reconcileOptimisticEntry,
  stepTimelineSelection,
  toggleEntryTodoOptimistically,
  type QuickCaptureKind,
} from './timelineQuickCaptureHelpers';
import { WorkBriefingsBanner } from './WorkBriefingsBanner';
import './timeline-kb.css';

const SOURCE_FILTERS = [
  { id: 'all', label: '全部' },
  { id: 'manual', label: '手记' },
  { id: 'import', label: '导入资料' },
  { id: 'audio', label: '语音' },
  { id: 'screen', label: '屏幕' },
  { id: 'mobile', label: '手机同步' },
  { id: 'curated', label: '智能摘要' },
] as const;

const COMPACT_QUICK_PLACEHOLDERS: Record<QuickCaptureKind, string> = {
  note: '输入进展或 #标签，回车保存',
  todo: '输入待办或 #标签，回车保存',
  decision: '输入决策或 #标签，回车保存',
};

function entryBadgeInfo(entry: KbTimelineEntry): { kind: string; label: string; icon: ReactNode } {
  const p = { size: 12, strokeWidth: 1.9, 'aria-hidden': true as const };
  if (entry.source_type === 'mobile' && entry.entry_type === 'voice') {
    return { kind: 'mobile', label: '手机语音', icon: <Smartphone {...p} /> };
  }
  if (entry.source_type === 'mobile' || entry.entry_type === 'mobile_memo') {
    return { kind: 'mobile', label: '手机同步', icon: <Smartphone {...p} /> };
  }
  if (entry.source_type === 'curated' || entry.entry_type === 'curated_digest') {
    return { kind: 'curated', label: '智能摘要', icon: <Sparkles {...p} /> };
  }
  if (entry.source_type === 'audio' || entry.entry_type === 'voice') {
    return { kind: 'audio', label: '语音', icon: <Mic {...p} /> };
  }
  if (entry.source_type === 'screen') {
    return { kind: 'screen', label: '屏幕', icon: <Monitor {...p} /> };
  }
  switch (entry.entry_type) {
    case 'decision': return { kind: 'decision', label: '关键决策', icon: <Scale {...p} /> };
    case 'milestone': return { kind: 'milestone', label: '里程碑', icon: <Flag {...p} /> };
    case 'meeting':
    case 'meeting_summary': return { kind: 'meeting', label: '会议纪要', icon: <Users {...p} /> };
    case 'todo': return { kind: 'todo', label: entry.todo_status === 'done' ? '已办' : '待办', icon: <CheckSquare {...p} /> };
    case 'note': return { kind: 'note', label: '工作手记', icon: <StickyNote {...p} /> };
    case 'import_doc': return { kind: 'import', label: '文档记录', icon: <FileText {...p} /> };
    case 'import_batch': return { kind: 'import', label: '导入资料', icon: <FolderPlus {...p} /> };
    default:
      if (entry.source_type === 'manual') {
        return { kind: 'note', label: '工作手记', icon: <StickyNote {...p} /> };
      }
      return { kind: 'import', label: entry.source_label || '工作记录', icon: <Clock {...p} /> };
  }
}

function isKbManagedNativeSource(sourceLabel: string): boolean {
  const s = sourceLabel.trim();
  return s === '知识库记录' || s === '手动记录' || s === '智能梳理' || s === '导入资料' || s === '资料导入';
}

function toSyntheticItem(entry: KbTimelineEntry): Item {
  const safeDate = /^\d{4}-\d{2}-\d{2}$/.test(entry.occurred_date) ? entry.occurred_date : formatLocalIsoDate();
  const safeTime = /^\d{2}:\d{2}/.test(entry.occurred_time) ? entry.occurred_time.slice(0, 5) : '09:00';
  return {
    id: entry.id,
    occurred_at: { utc: `${safeDate}T${safeTime}:00+08:00` },
    title: entry.title,
    detail: entry.body,
    source_label: entry.source_label || entry.source_type,
    keyframe_path: entry.keyframe_path ?? null,
    visual_summary: entry.visual_summary ?? null,
    visual_status: entry.visual_status ?? null,
    visual_model: entry.visual_model ?? null,
  };
}

function nativeToEntry(item: Item, date: string): KbTimelineEntry {
  const dt = new Date(item.occurred_at.utc);
  const timeStr = Number.isNaN(dt.valueOf())
    ? '00:00'
    : `${String(dt.getHours()).padStart(2, '0')}:${String(dt.getMinutes()).padStart(2, '0')}`;
  const src = item.source_label || '';
  const isMobile = item.title.startsWith('[手机]') || src.includes('手机');
  const isCurated = src.includes('智能梳理') || src.includes('摘要');
  const isImport = item.title.includes('导入') || src.includes('导入') || src.includes('接收回执');
  const isAudio = src.includes('语音') || src.includes('录音') || src.includes('麦克风');
  const isScreen = src.includes('窗口') || src.includes('屏幕');
  const isManual = src.includes('知识库') || src.includes('手动') || src.includes('手记');
  const cleanBody = item.detail.replace(/处理中\s+\d+\s*份(?=.*完整读取)/g, '').trim();
  const entryType = isMobile
    ? (isAudio ? 'voice' : 'mobile_memo')
    : isCurated
      ? 'curated_digest'
      : isImport
        ? 'import_batch'
        : isManual
          ? 'note'
          : isAudio
            ? 'voice'
            : isScreen
              ? 'work_event'
              : 'note';
  const sourceType = isMobile
    ? 'mobile'
    : isCurated
      ? 'curated'
      : isImport
        ? 'import'
        : isAudio
          ? 'audio'
          : isScreen
            ? 'screen'
            : 'manual';
  return {
    id: item.id,
    entry_type: entryType,
    source_type: sourceType,
    title: item.title,
    body: cleanBody || item.detail,
    occurred_date: date,
    occurred_time: timeStr,
    tags: [],
    project_id: null,
    project_label: null,
    person_ids: [],
    person_labels: [],
    todo_status: null,
    archived: false,
    archived_at: null,
    archive_bucket: null,
    archive_reason: null,
    source_ref: null,
    source_label: item.source_label,
    editable: true,
    deletable: true,
    keyframe_path: item.keyframe_path ?? null,
    visual_summary: item.visual_summary ?? null,
    visual_status: item.visual_status ?? null,
    visual_model: item.visual_model ?? null,
  };
}

export interface TimelineFocusRequest {
  nonce: number;
  mode: 'commitments' | 'weekly';
}

export interface TimelineWorkspaceProps {
  date: string;
  today: string;
  memoryReady: boolean;
  coreReady: boolean;
  statusDetail: string;
  nativeItems: Item[];
  nativePending: boolean;
  nativeNext: string | null;
  nativeCoverage: string;
  targetEventId: string | null;
  targetEventNonce?: number;
  targetEventArchived?: boolean;
  timelineFocusRequest?: TimelineFocusRequest | null;
  onConsumeFocusRequest?: () => void;
  initialViewState?: TimelineViewSnapshot | null;
  onViewStateChange?: (snapshot: TimelineViewSnapshot) => void;
  restrictionRevision: number;
  refreshRevision: number;
  onLoadMoreNative: () => void;
  onCommitDate: (date: string) => void;
  onOpenSettings: (target: 'memory') => void;
  onOpenSearch: () => void;
  onOpenGraph: (eventId: string) => void;
  onOpenGraphNode: (nodeId: string) => void;
  onOpenPerson: (personId: string, eventId: string) => void;
  onQuoteInChat: (item: Item) => void;
  onReviewSaved: () => void;
  onStartFolderImport?: () => void;
  onOpenAudioAttribution?: () => void;
  onOpenChat?: () => void;
  onAskInChat?: (prompt: string) => void;
  onOpenTask?: (taskId: string) => void;
}

export function TimelineWorkspace(props: TimelineWorkspaceProps) {
  const {
    date,
    today,
    memoryReady,
    coreReady,
    statusDetail,
    nativeItems,
    nativePending,
    nativeNext,
    nativeCoverage,
    targetEventId,
    targetEventNonce = 0,
    targetEventArchived = false,
    timelineFocusRequest = null,
    onConsumeFocusRequest,
    initialViewState = null,
    onViewStateChange,
    restrictionRevision,
    refreshRevision,
    onLoadMoreNative,
    onCommitDate,
    onOpenSettings,
    onOpenSearch,
    onOpenGraph,
    onOpenGraphNode,
    onOpenPerson,
    onQuoteInChat,
    onReviewSaved,
    onStartFolderImport,
    onOpenAudioAttribution,
    onOpenChat,
    onAskInChat,
    onOpenTask,
  } = props;

  const hasFreshTargetOnMount = Boolean(targetEventId && targetEventNonce > 0);
  const canInitFromSnapshot = Boolean(
    initialViewState &&
    !hasFreshTargetOnMount &&
    !timelineFocusRequest &&
    (initialViewState.allDatesMode || !date || initialViewState.date === date),
  );
  const [snapshot, setSnapshot] = useState<KbTimelineSnapshot | null>(null);
  const [digestView, setDigestView] = useState<KbDailyDigestView | null>(null);
  const [weeklyDigest, setWeeklyDigest] = useState<KbDailyDigestView | null>(null);
  const [weeklyLoading, setWeeklyLoading] = useState(false);
  const [pulseWindow, setPulseWindow] = useState<DailyPulseWindow>(() =>
    timelineFocusRequest?.mode === 'weekly' ? '7d' : '1d',
  );
  const [globalCommitments, setGlobalCommitments] = useState<KbOpenCommitmentsView | null>(null);
  const [loading, setLoading] = useState(false);
  const [sourceFilter, setSourceFilter] = useState<string>(() => (canInitFromSnapshot && initialViewState ? initialViewState.sourceFilter : 'all'));
  const [archiveMode, setArchiveMode] = useState<KbArchiveMode>(() =>
    hasFreshTargetOnMount
      ? (targetEventArchived ? 'archived' : 'active')
      : (canInitFromSnapshot && initialViewState ? initialViewState.archiveMode : 'active'),
  );
  const [projectFilter, setProjectFilter] = useState(() => (canInitFromSnapshot && initialViewState ? initialViewState.projectFilter : ''));
  const [personFilter, setPersonFilter] = useState(() => (canInitFromSnapshot && initialViewState ? initialViewState.personFilter : ''));
  const [queryText, setQueryText] = useState(() => (canInitFromSnapshot && initialViewState ? initialViewState.queryText : ''));
  const [debouncedQuery, setDebouncedQuery] = useState(() => (canInitFromSnapshot && initialViewState ? initialViewState.queryText.trim() : ''));
  const [allDatesMode, setAllDatesMode] = useState(() =>
    timelineFocusRequest?.mode === 'commitments'
      ? true
      : (canInitFromSnapshot && initialViewState ? initialViewState.allDatesMode : false),
  );
  const [todoFocusOnly, setTodoFocusOnly] = useState(() =>
    timelineFocusRequest?.mode === 'commitments'
      ? true
      : (canInitFromSnapshot && initialViewState ? initialViewState.todoFocusOnly : false),
  );
  const [modalityFocus, setModalityFocus] = useState<DailyPulseModalityKind | null>(() =>
    canInitFromSnapshot && initialViewState
      ? (initialViewState.modalityFocus as DailyPulseModalityKind | null)
      : null,
  );
  const [pulseCollapsed, setPulseCollapsed] = useState(() => {
    if (timelineFocusRequest?.mode === 'weekly') return false;
    try {
      return window.sessionStorage.getItem('mw.dailyPulseCollapsed') === '1';
    } catch {
      return false;
    }
  });
  const [selectedId, setSelectedId] = useState<string | null>(() =>
    targetEventId ?? (canInitFromSnapshot && initialViewState ? initialViewState.selectedId : null),
  );
  const [localRev, setLocalRev] = useState(0);

  const [entryModalOpen, setEntryModalOpen] = useState(false);
  const [editingEntry, setEditingEntry] = useState<KbTimelineEntry | null>(null);
  const [curating, setCurating] = useState(false);
  const [deleteDialogEntry, setDeleteDialogEntry] = useState<KbTimelineEntry | null>(null);
  const [filterPopoverOpen, setFilterPopoverOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [suppressedNativeIds, setSuppressedNativeIds] = useState<Set<string>>(() => new Set());
  const [optimisticEntries, setOptimisticEntries] = useState<KbTimelineEntry[]>([]);
  const [quickKind, setQuickKind] = useState<QuickCaptureKind>('note');
  const [quickText, setQuickText] = useState('');
  const [quickBusy, setQuickBusy] = useState(false);

  const gen = useRef(0);
  const weeklyGenRef = useRef(0);
  const lastFocusNonceRef = useRef(0);
  const eventListRef = useRef<HTMLDivElement>(null);
  const quickInputRef = useRef<HTMLInputElement>(null);
  const scrollRestoredRef = useRef(false);
  const initialJumpKey = hasFreshTargetOnMount && targetEventId ? `${targetEventId}:${targetEventNonce}:${targetEventArchived ? 1 : 0}` : null;
  const lastScrolledTargetKeyRef = useRef<string | null>(null);
  const lastHandledJumpKeyRef = useRef<string | null>(initialJumpKey);
  const appliedTargetKeyRef = useRef<string | null>(null);
  const pendingJumpRef = useRef<{
    id: string;
    targetDate: string | null;
    targetAllDates: boolean;
    needsReload: boolean;
    fromSnapshot: KbTimelineSnapshot | null;
    sawLoading: boolean;
  } | null>(null);
  const latestScrollTopRef = useRef(canInitFromSnapshot && initialViewState ? initialViewState.scrollTop : 0);
  const onViewStateChangeRef = useRef(onViewStateChange);
  onViewStateChangeRef.current = onViewStateChange;
  const triggerReload = useCallback(() => setLocalRev(n => n + 1), []);

  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedQuery(queryText.trim()), 180);
    return () => window.clearTimeout(t);
  }, [queryText]);

  useEffect(() => {
    if (!timelineFocusRequest || timelineFocusRequest.nonce === lastFocusNonceRef.current) return;
    lastFocusNonceRef.current = timelineFocusRequest.nonce;
    if (timelineFocusRequest.mode === 'commitments') {
      setArchiveMode('active');
      setSourceFilter('all');
      setProjectFilter('');
      setPersonFilter('');
      setQueryText('');
      setDebouncedQuery('');
      setModalityFocus(null);
      setAllDatesMode(true);
      setTodoFocusOnly(true);
      setPulseWindow('1d');
    } else if (timelineFocusRequest.mode === 'weekly') {
      setArchiveMode('active');
      setTodoFocusOnly(false);
      setModalityFocus(null);
      setPulseWindow('7d');
      setPulseCollapsed(false);
      try {
        window.sessionStorage.setItem('mw.dailyPulseCollapsed', '0');
      } catch {
        // non-fatal
      }
    }
    onConsumeFocusRequest?.();
  }, [timelineFocusRequest, onConsumeFocusRequest]);

  useEffect(() => {
    if (!memoryReady || pulseWindow !== '7d' || archiveMode === 'archived') {
      setWeeklyLoading(false);
      return;
    }
    const ticket = ++weeklyGenRef.current;
    setWeeklyLoading(true);
    let active = true;
    void kbGetDailyDigest({ date: date || null, days: 7, limit: 50 })
      .then(dig => {
        if (active && ticket === weeklyGenRef.current) {
          setWeeklyDigest(dig);
        }
      })
      .catch(() => {
        // Non-fatal fallback: computeWeeklyPulseSummary gracefully degrades using dailyPulse
        if (active && ticket === weeklyGenRef.current) {
          setWeeklyDigest(null);
        }
      })
      .finally(() => {
        if (active && ticket === weeklyGenRef.current) {
          setWeeklyLoading(false);
        }
      });
    return () => {
      active = false;
    };
  }, [memoryReady, pulseWindow, archiveMode, date, refreshRevision, localRev]);

  useEffect(() => {
    if (!targetEventId) return;
    setSelectedId(targetEventId);
    const jumpKey = `${targetEventId}:${targetEventNonce}:${targetEventArchived ? 1 : 0}`;
    if (targetEventNonce > 0 && jumpKey !== lastHandledJumpKeyRef.current) {
      lastHandledJumpKeyRef.current = jumpKey;
      setSourceFilter('all');
      setProjectFilter('');
      setPersonFilter('');
      setQueryText('');
      setDebouncedQuery('');
      setAllDatesMode(false);
      setTodoFocusOnly(false);
      setModalityFocus(null);
      setArchiveMode(targetEventArchived ? 'archived' : 'active');
    }
  }, [targetEventId, targetEventNonce, targetEventArchived]);

  useEffect(() => {
    setDeleteDialogEntry(null);
  }, [selectedId, date]);

  useEffect(() => {
    setModalityFocus(null);
  }, [date]);

  useEffect(() => {
    if (!deleteDialogEntry) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape' && !busy) {
        e.preventDefault();
        e.stopPropagation();
        setDeleteDialogEntry(null);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [deleteDialogEntry, busy]);

  const effectiveAllDates =
    allDatesMode || archiveMode !== 'active' || debouncedQuery.length > 0 || Boolean(projectFilter) || Boolean(personFilter);

  useEffect(() => {
    const ticket = ++gen.current;
    if (!memoryReady) {
      setSnapshot(null);
      setDigestView(null);
      setGlobalCommitments(null);
      return;
    }
    setLoading(true);
    let latestCall = 0;
    async function load() {
      const call = ++latestCall;
      try {
        const [snap, dig, commits] = await Promise.all([
          kbQueryTimeline({
            date: effectiveAllDates ? null : (date || null),
            source_types: sourceFilter === 'all' ? [] : [sourceFilter],
            project_id: projectFilter || null,
            person_id: personFilter || null,
            query: debouncedQuery || null,
            archive_mode: archiveMode,
          }),
          archiveMode === 'archived'
            ? Promise.resolve(null)
            : kbGetDailyDigest({ date: effectiveAllDates ? null : (date || null), days: 1, limit: 20 }).catch(() => null),
          archiveMode === 'archived'
            ? Promise.resolve(null)
            : kbListOpenCommitments({ status: 'open', limit: 25 }).catch(() => null),
        ]);
        if (ticket === gen.current && call === latestCall) {
          setSnapshot(snap);
          setDigestView(dig);
          setGlobalCommitments(commits);
        }
      } catch {
        // Native items still render if KB query transiently fails
      } finally {
        if (ticket === gen.current && call === latestCall) setLoading(false);
      }
    }
    let signalTimer: number | undefined;
    const scheduleLoad = () => {
      if (document.hidden) return;
      window.clearTimeout(signalTimer);
      signalTimer = window.setTimeout(() => {
        if (!document.hidden) void load();
      }, 350);
    };
    const unsub = subscribeStateChange(['data', 'control', 'notifications'], scheduleLoad);
    void load();
    return () => {
      gen.current++;
      window.clearTimeout(signalTimer);
      unsub();
    };
  }, [memoryReady, date, effectiveAllDates, sourceFilter, projectFilter, personFilter, debouncedQuery, archiveMode, refreshRevision, localRev]);

  const entries = useMemo(() => {
    const rawKb = snapshot?.items ?? [];
    // Strictly enforce archiveMode client-side too so switching pills never flashes stale entries
    const kbList = archiveMode === 'archived'
      ? rawKb.filter(i => i.archived)
      : archiveMode === 'active'
        ? rawKb.filter(i => !i.archived)
        : rawKb;
    const seen = new Set(kbList.map(i => i.id));
    const merged = [...kbList];
    // Include pending optimistic quick-capture entries for instant 0ms feedback
    if (archiveMode !== 'archived' && !projectFilter && !personFilter) {
      for (const opt of optimisticEntries) {
        if (seen.has(opt.id)) continue;
        if (!effectiveAllDates && date && opt.occurred_date !== date) continue;
        if (sourceFilter !== 'all' && sourceFilter !== 'manual') continue;
        merged.push(opt);
        seen.add(opt.id);
      }
    }
    // Include live native items for the selected date when in active & unfiltered/matching mode
    if (!effectiveAllDates && archiveMode === 'active' && !projectFilter && !personFilter && !debouncedQuery) {
      for (const item of nativeItems) {
        if (seen.has(item.id) || suppressedNativeIds.has(item.id)) continue;
        // Once KB snapshot is loaded, KB-managed entries absent from kbList are archived/deleted — never resurrect them!
        if (snapshot !== null && isKbManagedNativeSource(item.source_label)) continue;
        const converted = nativeToEntry(item, date);
        if (sourceFilter !== 'all' && converted.source_type !== sourceFilter && !(sourceFilter === 'audio' && converted.entry_type === 'voice')) continue;
        // Never duplicate a mobile memo already present in kbList
        if (converted.source_type === 'mobile' && merged.some(e => e.source_type === 'mobile' && e.occurred_time === converted.occurred_time)) {
          continue;
        }
        merged.push(converted);
        seen.add(item.id);
      }
    }
    return merged.sort((a, b) =>
      b.occurred_date.localeCompare(a.occurred_date) || b.occurred_time.localeCompare(a.occurred_time),
    );
  }, [snapshot, optimisticEntries, nativeItems, suppressedNativeIds, effectiveAllDates, archiveMode, projectFilter, personFilter, debouncedQuery, sourceFilter, date]);

  const personLabelById = useMemo(() => {
    const map = new Map<string, string>();
    for (const p of snapshot?.people ?? []) {
      if (p.label && !p.label.startsWith('entity:') && !p.label.startsWith('person-mention:')) {
        map.set(p.id, p.label);
      }
    }
    return map;
  }, [snapshot?.people]);

  const dailyPulse = useMemo(
    () =>
      computeDesktopDailyPulse({
        entries,
        date,
        today,
        allDatesMode: effectiveAllDates,
        archiveMode,
        personLabelById,
        digest: digestView,
        globalCommitments,
      }),
    [entries, date, today, effectiveAllDates, archiveMode, personLabelById, digestView, globalCommitments],
  );

  const activePulse = useMemo(
    () =>
      pulseWindow === '7d'
        ? computeWeeklyPulseSummary({
            weeklyDigest,
            fallbackPulse: dailyPulse,
            globalCommitments,
            archiveMode,
            date,
            today,
          })
        : dailyPulse,
    [pulseWindow, weeklyDigest, dailyPulse, globalCommitments, archiveMode, date, today],
  );

  useEffect(() => {
    if (!loading && modalityFocus && entries.length > 0 && !dailyPulse.modalities.some(m => m.kind === modalityFocus)) {
      setModalityFocus(null);
    }
  }, [loading, modalityFocus, entries.length, dailyPulse.modalities]);

  const visibleEntries = useMemo(
    () => filterEntriesByPulseFocus(entries, { todoFocusOnly, modalityFocus }),
    [entries, todoFocusOnly, modalityFocus],
  );

  const handleTogglePulseCollapse = useCallback(() => {
    setPulseCollapsed(prev => {
      const next = !prev;
      try {
        window.sessionStorage.setItem('mw.dailyPulseCollapsed', next ? '1' : '0');
      } catch {
        // non-fatal
      }
      return next;
    });
  }, []);

  const scrollEntryIntoView = useCallback((entryId: string, smooth: boolean) => {
    const container = eventListRef.current;
    if (!container) return;
    const reduced = typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    const domRow = container.querySelector<HTMLElement>(`[data-event="${CSS.escape(entryId)}"]`);
    if (domRow) {
      domRow.scrollIntoView({ behavior: smooth && !reduced ? 'smooth' : 'auto', block: 'nearest' });
      return;
    }
    const idx = visibleEntries.findIndex(e => e.id === entryId);
    if (idx < 0) return;
    const track = container.querySelector<HTMLElement>('.tl-stream-track');
    const listOffsetTop = track
      ? Math.max(0, track.getBoundingClientRect().top - container.getBoundingClientRect().top + container.scrollTop)
      : 0;
    const nextTop = computeCardScrollTopForIndex({
      index: idx,
      estimatedItemHeight: 108,
      gap: 6,
      listOffsetTop,
      currentScrollTop: container.scrollTop,
      viewportHeight: container.clientHeight || 600,
    });
    if (nextTop !== null) {
      if (typeof container.scrollTo === 'function') {
        container.scrollTo({ top: nextTop, behavior: smooth && !reduced ? 'smooth' : 'auto' });
      } else {
        container.scrollTop = nextTop;
      }
    }
  }, [visibleEntries]);

  // Smooth keyboard browsing in Timeline: ArrowUp/Down (or J/K) steps records, N focuses quick-capture
  useEffect(() => {
    if (!memoryReady || entryModalOpen || deleteDialogEntry) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.isComposing) return;
      const target = e.target as HTMLElement | null;
      if (target && (['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName) || target.isContentEditable)) return;
      if (document.querySelector('dialog[open], [aria-modal="true"]')) return;
      const lower = e.key.toLowerCase();
      if (lower === 'n') {
        e.preventDefault();
        quickInputRef.current?.focus();
        return;
      }
      if (!visibleEntries.length) return;
      if (e.key === 'ArrowDown' || lower === 'j') {
        e.preventDefault();
        const nextId = stepTimelineSelection(visibleEntries, selectedId, 'next');
        setSelectedId(nextId);
        if (nextId) scrollEntryIntoView(nextId, true);
      } else if (e.key === 'ArrowUp' || lower === 'k') {
        e.preventDefault();
        const nextId = stepTimelineSelection(visibleEntries, selectedId, 'prev');
        setSelectedId(nextId);
        if (nextId) scrollEntryIntoView(nextId, true);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [memoryReady, entryModalOpen, deleteDialogEntry, visibleEntries, selectedId, scrollEntryIntoView]);

  useEffect(() => {
    const pending = pendingJumpRef.current;
    if (pending) {
      if (loading) {
        pending.sawLoading = true;
      }
      const dateMatches = pending.targetAllDates
        ? effectiveAllDates
        : (!pending.targetDate || date === pending.targetDate);
      const reloadSettled =
        !pending.needsReload || pending.sawLoading || snapshot !== pending.fromSnapshot;
      if (dateMatches && reloadSettled && !loading && visibleEntries.some(e => e.id === pending.id)) {
        pendingJumpRef.current = null;
        setSelectedId(pending.id);
        scrollEntryIntoView(pending.id, true);
        return;
      }
      if (dateMatches && !loading && reloadSettled) {
        pendingJumpRef.current = null;
      } else {
        setSelectedId(pending.id);
        return;
      }
    }
    if (!visibleEntries.length) {
      setSelectedId(null);
      return;
    }
    const targetKey = targetEventId ? `${targetEventId}:${targetEventNonce}:${targetEventArchived ? 1 : 0}` : null;
    const hasPendingTarget = Boolean(targetEventId && targetKey && appliedTargetKeyRef.current !== targetKey);
    if (hasPendingTarget && targetEventId && visibleEntries.some(e => e.id === targetEventId)) {
      appliedTargetKeyRef.current = targetKey;
      setSelectedId(targetEventId);
      return;
    }
    setSelectedId(prev => {
      if (prev && visibleEntries.some(e => e.id === prev)) return prev;
      return visibleEntries[0].id;
    });
  }, [visibleEntries, snapshot, targetEventId, targetEventNonce, targetEventArchived, effectiveAllDates, date, loading, scrollEntryIntoView]);

  useLayoutEffect(() => {
    if (!visibleEntries.length) return;
    const targetKey = targetEventId && targetEventNonce > 0 ? `${targetEventId}:${targetEventNonce}:${targetEventArchived ? 1 : 0}` : null;
    if (targetEventId && targetKey && targetKey !== lastScrolledTargetKeyRef.current && visibleEntries.some(e => e.id === targetEventId)) {
      lastScrolledTargetKeyRef.current = targetKey;
      scrollRestoredRef.current = true;
      scrollEntryIntoView(targetEventId, false);
      return;
    }
    if (!scrollRestoredRef.current && shouldRestoreTimelineScroll(initialViewState, date, hasFreshTargetOnMount)) {
      const container = eventListRef.current;
      if (container && initialViewState) {
        container.scrollTop = initialViewState.scrollTop;
        latestScrollTopRef.current = initialViewState.scrollTop;
        scrollRestoredRef.current = true;
      }
    }
  }, [visibleEntries, targetEventId, targetEventNonce, targetEventArchived, scrollEntryIntoView, initialViewState, date, hasFreshTargetOnMount]);

  useEffect(() => {
    const syncState = () => {
      onViewStateChangeRef.current?.({
        date,
        scrollTop: eventListRef.current?.scrollTop ?? latestScrollTopRef.current,
        selectedId,
        sourceFilter,
        archiveMode,
        projectFilter,
        personFilter,
        queryText,
        allDatesMode,
        todoFocusOnly,
        modalityFocus,
      });
    };
    syncState();
    const container = eventListRef.current;
    const onScroll = () => {
      if (!container) return;
      latestScrollTopRef.current = container.scrollTop;
      syncState();
    };
    container?.addEventListener('scroll', onScroll, { passive: true });
    return () => {
      container?.removeEventListener('scroll', onScroll);
      syncState();
    };
  }, [date, selectedId, sourceFilter, archiveMode, projectFilter, personFilter, queryText, allDatesMode, todoFocusOnly, modalityFocus, visibleEntries.length]);

  const selectedEntry = useMemo(
    () => visibleEntries.find(e => e.id === selectedId) ?? null,
    [visibleEntries, selectedId],
  );
  // Always keep clean selectedEntry.title & selectedEntry.body (never letting truncated nativeItems overwrite title!)
  const selectedItem = useMemo(() => {
    if (!selectedEntry) return null;
    const native = nativeItems.find(i => i.id === selectedEntry.id);
    const synth = toSyntheticItem(selectedEntry);
    return native ? {
      ...native,
      title: selectedEntry.title,
      detail: selectedEntry.body || native.detail,
      keyframe_path: selectedEntry.keyframe_path ?? native.keyframe_path ?? null,
      visual_summary: selectedEntry.visual_summary ?? native.visual_summary ?? null,
      visual_status: selectedEntry.visual_status ?? native.visual_status ?? null,
      visual_model: selectedEntry.visual_model ?? native.visual_model ?? null,
    } : synth;
  }, [selectedEntry, nativeItems]);

  const recentActiveDate = useMemo(() => {
    const dates = (snapshot?.active_dates ?? []).filter(d => d !== date && (!today || d <= today)).sort((a, b) => b.localeCompare(a));
    return dates[0] ?? null;
  }, [snapshot?.active_dates, date, today]);

  async function handleSmartCurate() {
    if (curating || !memoryReady) return;
    setCurating(true);
    try {
      const res = await kbSmartCurateTimeline(effectiveAllDates ? null : (date || null));
      toast.success(res.summary || `已智能梳理生成摘要「${res.digest_entry.title}」`);
      setArchiveMode('active');
      setSourceFilter('all');
      setTodoFocusOnly(false);
      setModalityFocus(null);
      triggerReload();
      setSelectedId(res.digest_entry.id);
      if (res.digest_entry.occurred_date && res.digest_entry.occurred_date !== date && !effectiveAllDates) {
        onCommitDate(res.digest_entry.occurred_date);
      }
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '时间线智能梳理失败');
    } finally {
      setCurating(false);
    }
  }

  async function handleQuickCaptureSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!memoryReady || quickBusy) return;
    const draft = parseQuickCaptureDraft(quickText, quickKind);
    if (!draft) return;
    const now = new Date();
    const occurredDate = date || today || formatLocalIsoDate(now);
    const occurredTime = `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
    const optimistic = buildOptimisticTimelineEntry(draft, occurredDate, occurredTime);
    if (sourceFilter !== 'all' && sourceFilter !== 'manual') {
      setSourceFilter('all');
    }
    if (modalityFocus && modalityFocus !== 'note') {
      setModalityFocus(null);
    }
    if (todoFocusOnly && draft.entryType !== 'todo') {
      setTodoFocusOnly(false);
    }
    setQuickBusy(true);
    setQuickText('');
    setOptimisticEntries(prev => [optimistic, ...prev]);
    setSelectedId(optimistic.id);
    try {
      const saved = await kbCreateTimelineEntry({
        entry_type: draft.entryType,
        title: draft.title,
        body: '',
        occurred_date: occurredDate,
        occurred_time: occurredTime,
        tags: draft.tags,
        project_id: null,
        person_ids: [],
        todo_status: draft.entryType === 'todo' ? 'open' : null,
      });
      setOptimisticEntries(prev => reconcileOptimisticEntry(prev, optimistic.id, null));
      setSnapshot(prev => (prev ? { ...prev, items: [saved, ...prev.items.filter(i => i.id !== saved.id)] } : prev));
      setSelectedId(saved.id);
      toast.success(`已记录「${saved.title}」`);
      triggerReload();
    } catch (err) {
      setOptimisticEntries(prev => reconcileOptimisticEntry(prev, optimistic.id, null));
      setQuickText(quickText);
      toast.error(err instanceof Error ? err.message : '快速记录保存失败');
    } finally {
      setQuickBusy(false);
    }
  }

  async function handleToggleTodo(entry: KbTimelineEntry) {
    if (busy || entry.id.startsWith('optimistic:')) return;
    const previousStatus = entry.todo_status;
    const nextStatus = previousStatus === 'done' ? 'open' : 'done';
    setBusy(true);
    setSnapshot(prev => {
      if (!prev) return prev;
      return { ...prev, items: toggleEntryTodoOptimistically(prev.items, entry.id).next };
    });
    try {
      try {
        await kbCompleteCommitment({ entry_id: entry.id, todo_status: nextStatus });
      } catch (completeErr) {
        if (!isLegacyCommitmentIpcFallbackError(completeErr)) throw completeErr;
        await kbUpdateTimelineEntry({ entry_id: entry.id, todo_status: nextStatus });
      }
      toast.success(nextStatus === 'done' ? '待办已标记完成' : '待办已重新打开', {
        duration: 4200,
        action: {
          label: '撤销',
          onClick: () => {
            const revertStatus = (
              previousStatus === 'done'
                ? 'done'
                : previousStatus === 'cancelled'
                  ? 'cancelled'
                  : 'open'
            ) as 'done' | 'open' | 'cancelled';
            void kbCompleteCommitment({ entry_id: entry.id, todo_status: revertStatus })
              .catch(undoErr => {
                if (!isLegacyCommitmentIpcFallbackError(undoErr)) throw undoErr;
                return kbUpdateTimelineEntry({ entry_id: entry.id, todo_status: revertStatus === 'done' ? 'done' : 'open' });
              })
              .then(() => {
                toast.success('已撤销待办状态变更');
                triggerReload();
              })
              .catch(err => {
                toast.error(err instanceof Error ? err.message : '撤销待办状态失败');
              });
          },
        },
      });
      triggerReload();
    } catch (err) {
      setSnapshot(prev => {
        if (!prev) return prev;
        return {
          ...prev,
          items: prev.items.map(i => (i.id === entry.id ? { ...i, todo_status: previousStatus } : i)),
        };
      });
      toast.error(err instanceof Error ? err.message : '更新待办状态失败');
    } finally {
      setBusy(false);
    }
  }

  async function handleToggleCommitmentItem(item: KbCommitmentItem) {
    if (busy || item.id.startsWith('optimistic:') || item.source !== 'timeline_todo' || item.read_only) return;
    const previousStatus = item.todo_status;
    const nextStatus = previousStatus === 'done' ? 'open' : 'done';
    setBusy(true);
    setSnapshot(prev => {
      if (!prev) return prev;
      return { ...prev, items: toggleEntryTodoOptimistically(prev.items, item.id).next };
    });
    setGlobalCommitments(prev => {
      if (!prev) return prev;
      return {
        ...prev,
        commitments: prev.commitments.map(c => (c.id === item.id ? { ...c, todo_status: nextStatus } : c)),
      };
    });
    try {
      try {
        await kbCompleteCommitment({ entry_id: item.id, todo_status: nextStatus });
      } catch (completeErr) {
        if (!isLegacyCommitmentIpcFallbackError(completeErr)) throw completeErr;
        await kbUpdateTimelineEntry({ entry_id: item.id, todo_status: nextStatus });
      }
      toast.success(nextStatus === 'done' ? '跨日待办已标记完成' : '跨日待办已重新打开', {
        duration: 4200,
        action: {
          label: '撤销',
          onClick: () => {
            const revertStatus = (
              previousStatus === 'done'
                ? 'done'
                : previousStatus === 'cancelled'
                  ? 'cancelled'
                  : 'open'
            ) as 'done' | 'open' | 'cancelled';
            void kbCompleteCommitment({ entry_id: item.id, todo_status: revertStatus })
              .catch(undoErr => {
                if (!isLegacyCommitmentIpcFallbackError(undoErr)) throw undoErr;
                return kbUpdateTimelineEntry({
                  entry_id: item.id,
                  todo_status: revertStatus === 'done' ? 'done' : 'open',
                });
              })
              .then(() => {
                toast.success('已撤销待办状态变更');
                triggerReload();
              })
              .catch(err => {
                toast.error(err instanceof Error ? err.message : '撤销待办状态失败');
              });
          },
        },
      });
      triggerReload();
    } catch (err) {
      setSnapshot(prev => {
        if (!prev) return prev;
        return {
          ...prev,
          items: prev.items.map(i => (i.id === item.id ? { ...i, todo_status: previousStatus } : i)),
        };
      });
      setGlobalCommitments(prev => {
        if (!prev) return prev;
        return {
          ...prev,
          commitments: prev.commitments.map(c => (c.id === item.id ? { ...c, todo_status: previousStatus } : c)),
        };
      });
      toast.error(err instanceof Error ? err.message : '更新待办状态失败');
    } finally {
      setBusy(false);
    }
  }

  function handleJumpToCommitment(jumpDate: string | null, entryId: string, source: string) {
    if (source === 'work_task') {
      if (onOpenTask) {
        onOpenTask(entryId);
        return;
      }
      if (jumpDate && /^\d{4}-\d{2}-\d{2}$/.test(jumpDate)) {
        setArchiveMode('active');
        setSourceFilter('all');
        setProjectFilter('');
        setPersonFilter('');
        setQueryText('');
        setDebouncedQuery('');
        setTodoFocusOnly(false);
        setModalityFocus(null);
        setAllDatesMode(false);
        if (jumpDate !== date) onCommitDate(jumpDate);
        toast.info('该事项来自待办与交办核对队列，已为您切换至对应日期。');
      } else {
        toast.info('该事项来自左上角「待办与交办核对」队列，可在队列中直接查看与核对。');
      }
      return;
    }

    const normalizedDate = jumpDate && /^\d{4}-\d{2}-\d{2}$/.test(jumpDate) ? jumpDate : null;
    const targetAllDates = normalizedDate === null;
    const needsReload =
      archiveMode !== 'active' ||
      sourceFilter !== 'all' ||
      Boolean(projectFilter) ||
      Boolean(personFilter) ||
      debouncedQuery.length > 0 ||
      effectiveAllDates !== targetAllDates ||
      (!targetAllDates && normalizedDate !== date);
    setArchiveMode('active');
    setSourceFilter('all');
    setProjectFilter('');
    setPersonFilter('');
    setQueryText('');
    setDebouncedQuery('');
    setTodoFocusOnly(false);
    setModalityFocus(null);
    pendingJumpRef.current = {
      id: entryId,
      targetDate: normalizedDate,
      targetAllDates,
      needsReload,
      fromSnapshot: snapshot,
      sawLoading: false,
    };
    setSelectedId(entryId);
    if (targetAllDates) {
      setAllDatesMode(true);
    } else {
      setAllDatesMode(false);
      if (normalizedDate !== date) {
        onCommitDate(normalizedDate);
      }
    }
    const alreadyInView =
      !needsReload &&
      ((targetAllDates && effectiveAllDates) || (!targetAllDates && normalizedDate === date)) &&
      visibleEntries.some(e => e.id === entryId);
    if (alreadyInView) {
      pendingJumpRef.current = null;
      scrollEntryIntoView(entryId, true);
    }
  }

  async function handleToggleArchive(entry: KbTimelineEntry) {
    if (busy) return;
    setBusy(true);
    try {
      if (entry.archived) {
        await kbUnarchiveItems([{ target_kind: 'timeline', target_id: entry.id }]);
        setSuppressedNativeIds(prev => {
          if (!prev.has(entry.id)) return prev;
          const next = new Set(prev);
          next.delete(entry.id);
          return next;
        });
        setSnapshot(prev => prev ? {
          ...prev,
          total_active: prev.total_active + 1,
          total_archived: Math.max(0, prev.total_archived - 1),
          scoped_active: prev.scoped_active !== undefined ? prev.scoped_active + 1 : undefined,
          scoped_archived: prev.scoped_archived !== undefined ? Math.max(0, prev.scoped_archived - 1) : undefined,
          items: prev.items.map(i => i.id === entry.id ? { ...i, archived: false } : i),
        } : prev);
        toast.success(`已取消归档「${entry.title}」`);
      } else {
        await kbArchiveItems([{ target_kind: 'timeline', target_id: entry.id }], '手动归档', '用户在时间线归档');
        setSuppressedNativeIds(prev => new Set(prev).add(entry.id));
        setSnapshot(prev => prev ? {
          ...prev,
          total_active: Math.max(0, prev.total_active - 1),
          total_archived: prev.total_archived + 1,
          scoped_active: prev.scoped_active !== undefined ? Math.max(0, prev.scoped_active - 1) : undefined,
          scoped_archived: prev.scoped_archived !== undefined ? prev.scoped_archived + 1 : undefined,
          items: prev.items.map(i => i.id === entry.id ? { ...i, archived: true } : i),
        } : prev);
        toast.success(`已归档「${entry.title}」`, {
          duration: 5000,
          action: {
            label: '撤销',
            onClick: () => {
              void kbUnarchiveItems([{ target_kind: 'timeline', target_id: entry.id }]).then(() => {
                setSuppressedNativeIds(prev => {
                  if (!prev.has(entry.id)) return prev;
                  const next = new Set(prev);
                  next.delete(entry.id);
                  return next;
                });
                toast.success('已撤销归档');
                triggerReload();
              });
            },
          },
        });
      }
      triggerReload();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '更新归档状态失败');
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(entry: KbTimelineEntry) {
    if (busy) return;
    setBusy(true);
    try {
      const res = await kbDeleteTimelineEntry(entry.id);
      setSuppressedNativeIds(prev => new Set(prev).add(entry.id));
      setSnapshot(prev => prev ? {
        ...prev,
        items: prev.items.filter(i => i.id !== entry.id),
      } : prev);
      setDeleteDialogEntry(null);
      triggerReload();
      toast.success(`已删除记录「${entry.title}」`, {
        duration: 5500,
        action: {
          label: '撤销删除',
          onClick: () => {
            void kbRestoreTimelineEntry(res.restore_token).then(() => {
              setSuppressedNativeIds(prev => {
                if (!prev.has(entry.id)) return prev;
                const next = new Set(prev);
                next.delete(entry.id);
                return next;
              });
              toast.success(`已恢复记录「${entry.title}」`);
              triggerReload();
            });
          },
        },
      });
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '删除时间线记录失败');
    } finally {
      setBusy(false);
    }
  }

  const hasFilters =
    todoFocusOnly || Boolean(modalityFocus) || sourceFilter !== 'all' || archiveMode !== 'active' || Boolean(projectFilter) || Boolean(personFilter) || debouncedQuery.length > 0;

  if (!memoryReady) {
    return (
      <div className="tl-empty-hero">
        <div className="tl-empty-hero-card">
          <div className="tl-empty-hero-icon" aria-hidden="true"><Clock size={24} strokeWidth={1.65} /></div>
          <h2>{coreReady ? '开启本机工作记忆，沉淀每一天的工作脉络' : '工作记录服务正在连接'}</h2>
          <p>{coreReady ? '开启后可随时手动记手记、导入工作文档、同步手机备忘，并通过智能梳理自动提炼项目决策与待办。' : (statusDetail || '正在连接本机工作服务，请稍候。')}</p>
          {coreReady && (
            <div className="tl-empty-hero-actions">
              <button type="button" className="btn-primary" onClick={() => onOpenSettings('memory')}>前往开启工作记忆</button>
            </div>
          )}
        </div>
      </div>
    );
  }

  const isScoped =
    !effectiveAllDates || sourceFilter !== 'all' || Boolean(projectFilter) || Boolean(personFilter) || debouncedQuery.length > 0;
  const activeTabCount = snapshot ? (isScoped && snapshot.scoped_active !== undefined ? snapshot.scoped_active : snapshot.total_active) : null;
  const archivedTabCount = snapshot ? (isScoped && snapshot.scoped_archived !== undefined ? snapshot.scoped_archived : snapshot.total_archived) : null;
  const activePopoverFilterCount =
    (archiveMode !== 'active' ? 1 : 0) +
    (allDatesMode ? 1 : 0) +
    (projectFilter ? 1 : 0) +
    (personFilter ? 1 : 0);

  return (
    <>
      <div className="tl-subbar" role="toolbar" aria-label="时间线筛选与知识库操作">
        <div className="tl-subbar-row">
          <div className="tl-source-chips" role="group" aria-label="来源筛选">
            {SOURCE_FILTERS.map(sf => (
              <button key={sf.id} type="button" className="tl-chip-btn" aria-pressed={sourceFilter === sf.id} onClick={() => { setSourceFilter(sf.id); setModalityFocus(null); }}>
                {sf.label}
              </button>
            ))}
          </div>

          <div className="tl-subbar-right">
            <div className="tl-inline-search">
              <Search size={13} strokeWidth={1.8} style={{ color: 'var(--muted)', flexShrink: 0 }} aria-hidden="true" />
              <input
                type="search"
                aria-label="筛选时间线记录"
                placeholder="筛选标题或标签…"
                value={queryText}
                onChange={e => setQueryText(e.target.value)}
                onKeyDown={e => {
                  if (e.key === 'Escape' && queryText && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                    e.preventDefault();
                    e.stopPropagation();
                    setQueryText('');
                  }
                }}
              />
              {queryText && <button type="button" aria-label="清空筛选" onClick={() => setQueryText('')}>×</button>}
            </div>

            <UiPopover
              open={filterPopoverOpen}
              onOpenChange={setFilterPopoverOpen}
              side="bottom"
              align="end"
              sideOffset={6}
              ariaLabel="时间线高级筛选"
              className="tl-filter-popover"
              trigger={
                <button
                  type="button"
                  className={`tl-filter-trigger${activePopoverFilterCount > 0 ? ' is-active' : ''}`}
                  aria-expanded={filterPopoverOpen}
                >
                  <SlidersHorizontal size={13} strokeWidth={1.85} aria-hidden="true" />
                  <span>筛选{activePopoverFilterCount > 0 ? ` (${activePopoverFilterCount})` : ''}</span>
                  <ChevronDown size={12} strokeWidth={1.9} aria-hidden="true" />
                </button>
              }
            >
              <div className="tl-filter-popover-body">
                <div className="tl-filter-field">
                  <span className="tl-filter-label">归档状态</span>
                  <div className="graph-seg-pill" role="group" aria-label="归档状态">
                    <button
                      type="button"
                      aria-pressed={archiveMode === 'active'}
                      title={snapshot && isScoped && snapshot.total_active !== activeTabCount ? `当前筛选 ${activeTabCount} 条（全部日期共 ${snapshot.total_active} 条）` : undefined}
                      onClick={() => setArchiveMode('active')}
                    >
                      {allDatesMode && !isScoped ? '全部活跃' : '活跃'}{activeTabCount !== null ? ` (${activeTabCount})` : ''}
                    </button>
                    <button
                      type="button"
                      aria-pressed={archiveMode === 'archived'}
                      title={snapshot && isScoped && snapshot.total_archived !== archivedTabCount ? `当前筛选 ${archivedTabCount} 条（全部日期共 ${snapshot.total_archived} 条）` : undefined}
                      onClick={() => { setArchiveMode('archived'); setTodoFocusOnly(false); setModalityFocus(null); }}
                    >
                      已归档{archivedTabCount !== null ? ` (${archivedTabCount})` : ''}
                    </button>
                    <button type="button" aria-pressed={archiveMode === 'all'} onClick={() => setArchiveMode('all')}>全部</button>
                  </div>
                </div>

                <div className="tl-filter-field">
                  <span className="tl-filter-label">日期范围</span>
                  <div className="graph-seg-pill" role="group" aria-label="日期范围">
                    <button type="button" aria-pressed={!allDatesMode} onClick={() => setAllDatesMode(false)}>仅看当日</button>
                    <button type="button" aria-pressed={allDatesMode} onClick={() => setAllDatesMode(true)}>全部日期</button>
                  </div>
                </div>

                {(snapshot?.projects.length ?? 0) > 0 && (
                  <label className="tl-filter-field">
                    <span className="tl-filter-label">所属项目</span>
                    <select className="tl-facet-select" aria-label="按项目筛选" value={projectFilter} onChange={e => setProjectFilter(e.target.value)}>
                      <option value="">全部项目</option>
                      {snapshot!.projects.map(p => <option key={p.id} value={p.id}>{p.label} ({p.count})</option>)}
                    </select>
                  </label>
                )}

                {(snapshot?.people.length ?? 0) > 0 && (
                  <label className="tl-filter-field">
                    <span className="tl-filter-label">关联人物</span>
                    <select className="tl-facet-select" aria-label="按人物筛选" value={personFilter} onChange={e => setPersonFilter(e.target.value)}>
                      <option value="">全部人物</option>
                      {snapshot!.people
                        .filter(p => p.label && !p.label.startsWith('entity:') && !p.label.startsWith('person-mention:'))
                        .map(p => <option key={p.id} value={p.id}>{p.label} ({p.count})</option>)}
                    </select>
                  </label>
                )}

                {activePopoverFilterCount > 0 && (
                  <button
                    type="button"
                    className="tl-filter-reset-btn"
                    onClick={() => {
                      setArchiveMode('active');
                      setAllDatesMode(false);
                      setProjectFilter('');
                      setPersonFilter('');
                    }}
                  >
                    恢复默认筛选
                  </button>
                )}
              </div>
            </UiPopover>

            <div className="tl-subbar-actions">
              <button type="button" className="graph-kb-btn is-primary" onClick={() => { setEditingEntry(null); setEntryModalOpen(true); }}>
                <Plus size={13} strokeWidth={2.2} aria-hidden="true" /><span>新建记录</span>
              </button>
              <button
                type="button"
                className="graph-kb-btn"
                data-testid="tl-import-folder-btn"
                onClick={() => (onStartFolderImport ? onStartFolderImport() : onOpenSettings('memory'))}
              >
                <FolderPlus size={13} strokeWidth={1.9} aria-hidden="true" /><span>导入本地资料</span>
              </button>
              <button type="button" className="graph-kb-btn" disabled={curating} onClick={() => void handleSmartCurate()}>
                <Sparkles size={13} strokeWidth={1.9} aria-hidden="true" /><span>{curating ? '梳理中…' : '智能梳理'}</span>
              </button>
            </div>
          </div>
        </div>
      </div>

      {onOpenAudioAttribution && (
        <AudioAttributionBanner
          memoryReady={memoryReady}
          refreshRevision={refreshRevision + localRev}
          onOpenInChat={onOpenAudioAttribution}
        />
      )}

      <WorkBriefingsBanner
        memoryReady={memoryReady}
        refreshRevision={refreshRevision + localRev}
      />

      <PostMeetingSummariesBanner
        memoryReady={memoryReady}
        refreshRevision={refreshRevision + localRev}
        onMaterialized={triggerReload}
      />

      <DailyPulseStrip
        pulse={activePulse}
        date={date}
        entries={entries}
        collapsed={pulseCollapsed}
        todoFocusOnly={todoFocusOnly}
        modalityFocus={modalityFocus}
        busy={busy}
        pulseWindow={pulseWindow}
        weeklyLoading={weeklyLoading}
        weeklyDigest={weeklyDigest}
        globalCommitments={globalCommitments}
        onChangePulseWindow={next => {
          setPulseWindow(next);
          if (next === '7d') {
            setPulseCollapsed(false);
          }
        }}
        onToggleCollapse={handleTogglePulseCollapse}
        onToggleTodoFocus={() => {
          setModalityFocus(null);
          setTodoFocusOnly(prev => !prev);
        }}
        onOpenAllDateTodos={() => {
          setArchiveMode('active');
          setSourceFilter('all');
          setModalityFocus(null);
          setPulseWindow('1d');
          setAllDatesMode(true);
          setTodoFocusOnly(true);
        }}
        onJumpToCommitment={handleJumpToCommitment}
        onToggleCommitmentItem={item => void handleToggleCommitmentItem(item)}
        onAskInChat={onAskInChat}
        onSelectModalityFocus={nextModality => {
          setTodoFocusOnly(false);
          setModalityFocus(nextModality);
        }}
        onToggleTodo={entry => void handleToggleTodo(entry)}
        onSelectEntry={entryId => {
          setSelectedId(entryId);
        }}
        onOpenGraphNode={onOpenGraphNode}
      />

      {visibleEntries.length === 0 ? (
        loading || nativePending ? (
          <div className="timeline-body" data-testid="tl-loading-skeleton" aria-busy="true" aria-label="正在加载工作记录">
            <div className="event-list">
              <div className="tl-skeleton-list">
                <div className="tl-skeleton-card" />
                <div className="tl-skeleton-card is-mid" />
                <div className="tl-skeleton-card" />
                <div className="tl-skeleton-card is-short" />
              </div>
            </div>
            <article className="reading">
              <div className="reading-inner">
                <div className="tl-skeleton-detail">
                  <div className="tl-skeleton-line is-title" />
                  <div className="tl-skeleton-line" />
                  <div className="tl-skeleton-line is-med" />
                  <div className="tl-skeleton-line is-short" />
                </div>
              </div>
            </article>
          </div>
        ) : todoFocusOnly ? (
        <div className="tl-empty-hero">
          <div className="tl-empty-hero-card is-celebrate" data-testid="tl-todo-cleared-hero">
            <div className="tl-empty-hero-icon is-positive" aria-hidden="true"><CheckCircle2 size={24} strokeWidth={1.75} /></div>
            <h2>{dailyPulse.doneTodoCount > 0 ? '今日待办已全部清空' : '当前范围暂无未完成待办'}</h2>
            <p>
              {dailyPulse.doneTodoCount > 0
                ? `已完成 ${dailyPulse.doneTodoCount} 项待办事项，可以返回查看完整时间线，或随时补录新的跟进任务。`
                : '可以返回查看全部工作脉络，或使用下方快速记录新增一条待办。'}
            </p>
            <div className="tl-empty-hero-actions">
              <button
                type="button"
                className="btn-primary"
                onClick={() => setTodoFocusOnly(false)}
              >
                返回全部记录
              </button>
              <button
                type="button"
                className="btn-secondary"
                onClick={() => {
                  setTodoFocusOnly(false);
                  setQuickKind('todo');
                  requestAnimationFrame(() => quickInputRef.current?.focus());
                }}
              >
                <Plus size={14} strokeWidth={2} aria-hidden="true" /><span>记一条新待办</span>
              </button>
            </div>
          </div>
        </div>
        ) : (
        <div className="tl-empty-hero">
          <div className="tl-empty-hero-card">
            <div className="tl-empty-hero-icon" aria-hidden="true"><Calendar size={24} strokeWidth={1.65} /></div>
            <h2>{hasFilters ? '当前筛选下暂无记录' : `${date} 暂无工作记录`}</h2>
            <p>
              {hasFilters
                ? '可清空筛选条件或切换至「全部日期 / 全部归档状态」查找历史工作沉淀。'
                : '可以随时补录今天的工作手记、会议结论与待办，或导入本地资料自动按业务日期归档。'}
            </p>
            {!hasFilters && (
              <form className="tl-quick-capture is-hero" data-testid="tl-quick-capture" onSubmit={e => void handleQuickCaptureSubmit(e)}>
                <div className="tl-quick-capture-kinds" role="group" aria-label="快速记录类型">
                  {QUICK_CAPTURE_KINDS.map(k => (
                    <button key={k.value} type="button" aria-pressed={quickKind === k.value} onClick={() => setQuickKind(k.value)}>
                      {k.label}
                    </button>
                  ))}
                </div>
                <div className="tl-quick-capture-row">
                  <input
                    ref={quickInputRef}
                    type="text"
                    maxLength={160}
                    aria-label="快速记录工作进展"
                    placeholder={QUICK_CAPTURE_KINDS.find(k => k.value === quickKind)?.placeholder}
                    value={quickText}
                    disabled={quickBusy}
                    onChange={e => setQuickText(e.target.value)}
                  />
                  <button type="submit" className="btn-primary tl-quick-capture-submit" disabled={quickBusy || !quickText.trim()}>
                    {quickBusy ? '保存中' : '速记'}
                  </button>
                </div>
              </form>
            )}
            <div className="tl-empty-hero-actions">
              {hasFilters ? (
                <button
                  type="button"
                  className="btn-primary"
                  onClick={() => { setTodoFocusOnly(false); setModalityFocus(null); setSourceFilter('all'); setArchiveMode('active'); setProjectFilter(''); setPersonFilter(''); setQueryText(''); setAllDatesMode(false); }}
                >
                  清空筛选
                </button>
              ) : (
                <>
                  <button type="button" className="btn-primary" onClick={() => { setEditingEntry(null); setEntryModalOpen(true); }}>
                    <Plus size={14} strokeWidth={2.1} aria-hidden="true" /><span>完整新建</span>
                  </button>
                  {recentActiveDate && (
                    <button type="button" className="btn-secondary" onClick={() => onCommitDate(recentActiveDate)}>
                      前往最近记录 ({recentActiveDate})
                    </button>
                  )}
                  <button type="button" className="btn-secondary" onClick={() => (onStartFolderImport ? onStartFolderImport() : onOpenSettings('memory'))}>导入本地资料</button>
                  <button type="button" className="btn-secondary" onClick={onOpenSearch}>Ctrl+K 搜索记忆</button>
                  {onOpenChat && (
                    <button type="button" className="btn-secondary" data-testid="tl-empty-open-chat-btn" onClick={onOpenChat}>
                      前往对话工作台
                    </button>
                  )}
                </>
              )}
            </div>
          </div>
        </div>
        )
      ) : (
        <div className="timeline-body">
          <div className="event-list" ref={eventListRef}>
            {archiveMode !== 'archived' && (
              <form className="tl-quick-capture" data-testid="tl-quick-capture" onSubmit={e => void handleQuickCaptureSubmit(e)}>
                <div className="tl-quick-capture-kinds" role="group" aria-label="快速记录类型">
                  {QUICK_CAPTURE_KINDS.map(k => (
                    <button key={k.value} type="button" aria-pressed={quickKind === k.value} onClick={() => setQuickKind(k.value)}>
                      {k.label}
                    </button>
                  ))}
                  <span className="tl-quick-capture-hint" aria-hidden="true" title="按 N 聚焦速记，↑ / ↓ 或 J / K 浏览记录">N 速记 · ↑↓</span>
                </div>
                <div className="tl-quick-capture-row">
                  <input
                    ref={quickInputRef}
                    type="text"
                    maxLength={160}
                    aria-label="快速记录工作进展"
                    placeholder={COMPACT_QUICK_PLACEHOLDERS[quickKind] ?? QUICK_CAPTURE_KINDS.find(k => k.value === quickKind)?.placeholder}
                    value={quickText}
                    disabled={quickBusy}
                    onChange={e => setQuickText(e.target.value)}
                  />
                  <button type="submit" className="tl-quick-capture-submit" disabled={quickBusy || !quickText.trim()}>
                    {quickBusy ? '…' : '保存'}
                  </button>
                </div>
              </form>
            )}
            <div className="event-list-meta">
              <span>
                {todoFocusOnly
                  ? '仅看待办'
                  : modalityFocus
                    ? `仅看${MODALITY_LABEL_BY_KIND[modalityFocus]}`
                    : effectiveAllDates
                      ? '全部日期记录'
                      : `${date} 工作记录`} · {visibleEntries.length} 条
              </span>
              {hasFilters && (
                <button type="button" className="tl-chip-btn" onClick={() => { setTodoFocusOnly(false); setModalityFocus(null); setSourceFilter('all'); setArchiveMode('active'); setProjectFilter(''); setPersonFilter(''); setQueryText(''); setAllDatesMode(false); }}>
                  重置筛选
                </button>
              )}
            </div>
            <VirtualList
              className="tl-stream-track"
              items={visibleEntries}
              scrollContainerRef={eventListRef}
              estimatedItemHeight={108}
              gap={6}
              overscan={4}
              getItemKey={entry => entry.id}
              renderItem={entry => {
                const badge = entryBadgeInfo(entry);
                const chosen = selectedEntry?.id === entry.id;
                const isTodo = entry.entry_type === 'todo';
                const isDone = entry.todo_status === 'done';
                const plainVisual = entry.visual_summary ? stripMarkdownToPlain(entry.visual_summary) : '';
                const bodySnippet = entry.body
                  ? (plainVisual ? stripLegacyVisualSummary(entry.body) : entry.body).trim()
                  : '';
                return (
                  <div key={entry.id} className={`tl-card-slot${chosen ? ' is-chosen' : ''}`}>
                  <div
                    data-event={entry.id}
                    role="button"
                    tabIndex={0}
                    aria-pressed={chosen}
                    className={`tl-card${chosen ? ' is-chosen' : ''}${entry.archived ? ' is-archived' : ''}`}
                    onClick={() => setSelectedId(entry.id)}
                    onKeyDown={e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); setSelectedId(entry.id); } }}
                  >
                    <div className="tl-card-head">
                      <span className="tl-card-type" data-kind={badge.kind}>{badge.icon}{badge.label}</span>
                      <span className="tl-card-time">
                        {effectiveAllDates ? `${entry.occurred_date} ` : ''}{entry.occurred_time}
                      </span>
                    </div>
                    <div style={{ display: 'flex', alignItems: 'flex-start', gap: 7, minWidth: 0, maxWidth: '100%' }}>
                      {isTodo && (
                        <button
                          type="button"
                          aria-label={isDone ? '标为未完成' : '标为已完成'}
                          style={{ padding: 0, marginTop: 2, color: isDone ? 'var(--positive)' : 'var(--muted)' }}
                          onClick={e => { e.stopPropagation(); void handleToggleTodo(entry); }}
                        >
                          {isDone ? <CheckSquare size={15} /> : <Square size={15} />}
                        </button>
                      )}
                      <div className={`tl-card-title${isDone ? ' is-done' : ''}`}>{entry.title}</div>
                    </div>
                    {bodySnippet && bodySnippet !== entry.title && <div className="tl-card-body">{bodySnippet}</div>}
                    {plainVisual ? (
                      <div className="tl-card-visual" title={plainVisual}>
                        <ImageIcon size={11} aria-hidden="true" />
                        <span>画面摘要：{plainVisual}</span>
                      </div>
                    ) : entry.visual_status === 'pending' || entry.visual_status === 'skipped_no_vision' || entry.visual_status === 'failed' ? (
                      <div className="tl-card-visual-status" data-status={entry.visual_status}>
                        <ImageIcon size={11} aria-hidden="true" />
                        <span>{entry.visual_status === 'pending' ? '待识图' : entry.visual_status === 'skipped_no_vision' ? '未启用识图' : '识图失败'}</span>
                      </div>
                    ) : null}
                    {(entry.project_label || entry.person_labels.length > 0 || entry.tags.length > 0 || entry.archived) && (
                      <div className="tl-card-pills">
                        {entry.project_label && (
                          <span className="tl-entity-pill is-project">
                            <FolderKanban size={10} aria-hidden="true" />{entry.project_label}
                          </span>
                        )}
                        {entry.person_labels.slice(0, 2).map((p, idx) => (
                          <span key={`${entry.id}-p-${idx}`} className="tl-entity-pill is-person">{p}</span>
                        ))}
                        {entry.tags.slice(0, 2).map(t => (
                          <span key={`${entry.id}-t-${t}`} className="tl-entity-pill">#{t}</span>
                        ))}
                        {entry.archived && <span className="kb-chip is-warn">已归档</span>}
                      </div>
                    )}
                  </div>
                  </div>
                );
              }}
            />
            {nativeNext && !effectiveAllDates && (
              <button type="button" className="load-more" disabled={nativePending} onClick={onLoadMoreNative}>
                {nativePending ? '正在读取…' : '读取更早的记录'}
              </button>
            )}
            {!effectiveAllDates && nativeCoverage && !/^覆盖未知/.test(nativeCoverage) && <p className="coverage">{nativeCoverage}</p>}
          </div>

          <article className="reading">
            <div className="reading-inner">
              {selectedEntry && selectedItem && (
                <>
                  <div className="tl-reading-actions">
                    <div className="tl-reading-actions-group">
                      <button type="button" className="tl-reading-pill-btn" onClick={() => { setEditingEntry(selectedEntry); setEntryModalOpen(true); }}>
                        <Edit3 size={13} strokeWidth={1.8} aria-hidden="true" /><span>编辑</span>
                      </button>
                      <button type="button" className="tl-reading-pill-btn" disabled={busy} onClick={() => void handleToggleArchive(selectedEntry)}>
                        {selectedEntry.archived ? <ArchiveRestore size={13} strokeWidth={1.8} aria-hidden="true" /> : <Archive size={13} strokeWidth={1.8} aria-hidden="true" />}
                        <span>{selectedEntry.archived ? '取消归档' : '归档'}</span>
                      </button>
                      <button type="button" className="tl-reading-pill-btn is-danger" disabled={busy} onClick={() => setDeleteDialogEntry(selectedEntry)}>
                        <Trash2 size={13} strokeWidth={1.8} aria-hidden="true" /><span>删除</span>
                      </button>
                    </div>
                    <div className="tl-reading-actions-group">
                      <button type="button" className="tl-reading-pill-btn" onClick={() => onOpenGraph(selectedItem.id)}>
                        <Share2 size={13} strokeWidth={1.8} aria-hidden="true" /><span>在图谱中查看</span>
                      </button>
                      <button type="button" className="tl-reading-pill-btn" onClick={() => onQuoteInChat(selectedItem)}>
                        <MessageSquareQuote size={13} strokeWidth={1.8} aria-hidden="true" /><span>在对话中引用</span>
                      </button>
                    </div>
                  </div>

                  {(() => {
                    const selBadge = entryBadgeInfo(selectedEntry);
                    const isTodo = selectedEntry.entry_type === 'todo';
                    const isDone = selectedEntry.todo_status === 'done';
                    const isDecision = selectedEntry.entry_type === 'decision';
                    return (
                      <div className="tl-reading-evidence-strip" data-testid="tl-reading-evidence-strip">
                        <span className="tl-card-type" data-kind={selBadge.kind}>{selBadge.icon}{selBadge.label}</span>
                        <span className="tl-reading-time-pill">
                          <Clock size={11} strokeWidth={1.9} aria-hidden="true" />
                          <span>{[selectedEntry.occurred_date, selectedEntry.occurred_time].filter(Boolean).join(' ')}</span>
                        </span>
                        {isDecision && (
                          <span className="tl-reading-status-pill is-decision">决策脉络节点</span>
                        )}
                        {isTodo && (
                          <button
                            type="button"
                            className={`tl-reading-status-pill${isDone ? ' is-done' : ' is-open-todo'}`}
                            disabled={busy || selectedEntry.id.startsWith('optimistic:')}
                            onClick={() => void handleToggleTodo(selectedEntry)}
                          >
                            {isDone ? <CheckSquare size={11.5} aria-hidden="true" /> : <Square size={11.5} aria-hidden="true" />}
                            <span>{isDone ? '已完成 · 点击重开' : '待跟进 · 点击完成'}</span>
                          </button>
                        )}
                      </div>
                    );
                  })()}

                  {(selectedEntry.project_id || selectedEntry.person_ids.length > 0 || selectedEntry.tags.length > 0 || selectedEntry.archived) && (
                    <div className="tl-kb-meta-bar">
                      {selectedEntry.project_id && selectedEntry.project_label && (
                        <button type="button" className="tl-entity-pill is-project" onClick={() => onOpenGraphNode(selectedEntry.project_id!)}>
                          <FolderKanban size={11} aria-hidden="true" />项目：{selectedEntry.project_label} ›
                        </button>
                      )}
                      {selectedEntry.person_ids.map((pid, idx) => {
                        const rawLbl = selectedEntry.person_labels[idx] || personLabelById.get(pid) || '';
                        const cleanLbl = rawLbl && !rawLbl.startsWith('entity:') && !rawLbl.startsWith('person-mention:') ? rawLbl : '';
                        if (!cleanLbl) return null;
                        return (
                          <button key={pid} type="button" className="tl-entity-pill is-person" onClick={() => onOpenGraphNode(pid)}>
                            {cleanLbl} ›
                          </button>
                        );
                      })}
                      {selectedEntry.tags.map(t => <span key={t} className="tl-entity-pill">#{t}</span>)}
                      {selectedEntry.archived && <span className="kb-chip is-warn">已归档{selectedEntry.archive_bucket ? ` · ${selectedEntry.archive_bucket}` : ''}</span>}
                    </div>
                  )}

                  <EventReader
                    key={selectedItem.id}
                    item={selectedItem}
                    restrictionRevision={restrictionRevision}
                    refreshRevision={refreshRevision + localRev}
                    hideDataControl
                    onReviewSaved={() => { onReviewSaved(); triggerReload(); }}
                    onPerson={id => onOpenPerson(id, selectedItem.id)}
                  />
                </>
              )}
            </div>
          </article>
        </div>
      )}

      {deleteDialogEntry && (
        <div
          className="correction-backdrop"
          role="presentation"
          onMouseDown={e => {
            if (e.target === e.currentTarget && !busy) setDeleteDialogEntry(null);
          }}
        >
          <div className="project-correction tl-delete-dialog" role="dialog" aria-modal="true" aria-labelledby="tl-delete-title">
            <header>
              <h3 id="tl-delete-title">删除时间线记录</h3>
              <button type="button" aria-label="关闭确认框" disabled={busy} onClick={() => setDeleteDialogEntry(null)}>
                <X size={16} strokeWidth={1.8} aria-hidden="true" />
              </button>
            </header>
            <p className="tl-delete-desc">
              确认删除「<strong>{deleteDialogEntry.title}</strong>」？删除后可在提示栏短暂撤销。
            </p>
            <EventDataControl
              key={deleteDialogEntry.id}
              selection={{ kind: 'event', event: deleteDialogEntry.id }}
              available={!['note', 'decision', 'milestone', 'meeting', 'todo', 'curated_digest', 'import_doc', 'import_batch', 'mobile_memo'].includes(deleteDialogEntry.entry_type)}
              onApplied={() => {
                setDeleteDialogEntry(null);
                triggerReload();
              }}
            />
            <footer>
              <button type="button" className="btn-secondary" disabled={busy} onClick={() => setDeleteDialogEntry(null)}>取消</button>
              <button type="button" className="tl-reading-pill-btn btn-danger-sm" disabled={busy} onClick={() => void handleDelete(deleteDialogEntry)}>
                {busy ? '删除中…' : '确认删除'}
              </button>
            </footer>
          </div>
        </div>
      )}

      <KbTimelineEntryModal
        open={entryModalOpen}
        defaultDate={date || today}
        initialEntry={editingEntry}
        onClose={() => { setEntryModalOpen(false); setEditingEntry(null); }}
        onSaved={saved => {
          triggerReload();
          setSelectedId(saved.id);
          if (saved.occurred_date && saved.occurred_date !== date && !effectiveAllDates) {
            onCommitDate(saved.occurred_date);
          }
        }}
      />
    </>
  );
}
