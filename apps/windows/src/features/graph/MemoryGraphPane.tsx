import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowLeft,
  Check,
  ChevronDown,
  Compass,
  Copy,
  Download,
  FolderPlus,
  Layers,
  LayoutGrid,
  MoreHorizontal,
  Plus,
  Redo2,
  RotateCcw,
  Search,
  Share2,
  SlidersHorizontal,
  Sparkles,
  Undo2,
} from 'lucide-react';
import { toast } from 'sonner';
import {
  getKbUndoState,
  kbArchiveItems,
  kbBuildNodesChatContext,
  kbCreateEdge,
  kbGetWeaveStatus,
  kbListGraph,
  kbListWeaveInsights,
  kbListWorkstreams,
  kbResolveWeaveInsight,
  kbUnarchiveItems,
  listKbGroomProposals,
  redoKbAction,
  undoKbAction,
  type GraphNode,
  type KbArchiveMode,
  type KbGraphNode,
  type KbGraphSnapshot,
  type KbGroomSnapshot,
  type KbNodesChatContextPayload,
  type KbReorganizeMode,
  type KbUndoState,
  type KbWeaveInsightItem,
  type KbWeaveRunStatusView,
  type KbWorkstreamItem,
  type MemoryGraph,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { UiPopover } from '../../components/ui/Popover';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import { useSlidingIndicator } from '../../lib/useSlidingIndicator';
import type { AppearanceTokens } from '../appearance/appearance';
import { GraphBatchDeleteDialog, GraphReorganizeModal } from './GraphBatchModals';
import {
  buildSubgraphBriefMarkdown,
  countNodesByQuickKind,
  GRAPH_QUICK_KIND_PILLS,
} from './graphBriefExportHelpers';
import { applyCollapsedClusters } from './graphClusterCollapse';
import { computeClusterHulls } from './graphClusterHulls';
import { formatUndoRedoToast, resolveGraphFloatingBarMode } from './graphEdgeCaseHelpers';
import { GraphContextMenu, type GraphContextMenuState } from './GraphContextMenu';
import {
  buildProjectLabelByNode,
  expandEgoNeighborhood,
  isSecondClickOfDoubleClick,
  pushFocusTrail,
  selectCoreHubNodeIds,
  selectFocusCenterNodeId,
} from './graphCoreHubHelpers';
import { GraphInspectorDrawer } from './GraphInspectorDrawer';
import { findShortestGraphPath, type ShortestGraphPath } from './graphPathFinder';
import { GraphSelectionBar } from './GraphSelectionBar';
import { GraphSingleNodeBar } from './GraphSingleNodeBar';
import {
  applyPinnedOffsets,
  clearPinnedOffsets,
  loadPinnedOffsets,
  savePinnedOffsets,
  selectAllVisibleNodes,
  translateSelectedOffsets,
  type PinnedOffsetsMap,
} from './graphSelectionHelpers';
import { GraphSurface, type GraphCamera, type GraphToolMode } from './GraphSurface';
import { buildGraphExportSvg, exportGraphPng, type GraphVisualExportInput } from './graphVisualExport';
import { KbCurateModal } from './KbCurateModal';
import { KbDeepWeaveModal } from './KbDeepWeaveModal';
import { KbExportModal } from './KbExportModal';
import { KbNodeModal } from './KbNodeModal';
import { KbWeaveProgressDock } from './KbWeaveProgressDock';
import { WorkstreamInsightsCockpit } from './WorkstreamInsightsCockpit';
import {
  isWeaveIpcUnavailableError,
  shouldMutuallyExcludeGraphDrawers,
  type ModelSettingsTarget,
} from './weaveHelpers';
import {
  formatRedoTooltip,
  formatUndoTooltip,
  humanizeUndoRedoLabel,
  isEditableShortcutTarget,
  resolveUndoRedoShortcut,
} from './kbVaultUndoHelpers';
import { kbEdgeToGraphEdge, kbNodeToGraphNode } from './kbTaxonomy';
import type { GraphLayoutMode } from './layout';
import { PersonDirectory } from './PersonDirectory';
import { graphKinds as kinds } from './presentation';
import { aggregateGraphEdges, simplifyGraphView } from './transform';
import {
  capGraphNodesForLayout,
  MAX_GRAPH_LAYOUT_NODES,
  useAsyncGraphLayout,
} from './useAsyncGraphLayout';
import './graph.css';
import './graph-flagship.css';
import './weave-cockpit.css';

const EMPTY_GRAPH_NODES: readonly GraphNode[] = [];
const EMPTY_GRAPH_EDGES: MemoryGraph['edges'] = [];

export function buildGraphSnapshotDigest(snap: KbGraphSnapshot): string {
  let h = 2166136261;
  const mix = (text: string) => {
    for (let i = 0; i < text.length; i += 1) {
      h ^= text.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    h ^= 0x1e;
    h = Math.imul(h, 16777619);
  };
  for (const n of snap.nodes) {
    const upd = (n as { updated_ms?: number }).updated_ms ?? 0;
    mix(
      `${n.id}\x1f${n.kind}\x1f${n.label}\x1f${n.summary}\x1f${upd}\x1f${n.archived ? 1 : 0}\x1f${n.verified ? 1 : 0}\x1f${n.evidence_count}\x1f${n.matched ? 1 : 0}\x1f${n.project_id ?? ''}\x1f${n.time_label ?? ''}`,
    );
  }
  for (const e of snap.edges) {
    mix(`${e.id}\x1f${e.from}\x1f${e.to}\x1f${e.relation}\x1f${e.relation_label}\x1f${e.status}\x1f${e.count}`);
  }
  for (const mid of snap.matched_ids) {
    mix(mid);
  }
  return `${snap.nodes.length}:${snap.edges.length}:${snap.total_active_nodes}:${snap.total_archived_nodes}:${snap.duplicate_groups_count}:${snap.matched_ids.length}:${h >>> 0}`;
}

type TopTab = 'canvas' | 'list' | 'people';
type CanvasLayoutChoice = 'focus' | 'flow' | 'hierarchy' | 'cluster';

interface Props {
  connected: boolean;
  eventId: string | null;
  initialNodeId?: string | null;
  personId?: string | null;
  initialPeople?: boolean;
  peopleNonce?: number;
  refreshRevision: number;
  colors: AppearanceTokens;
  fontSizePx?: number;
  openDeepWeaveNonce?: number;
  returnTrailLabel?: string | null;
  onReturnTrail?: () => void;
  onEvent: (id: string) => void;
  onObservation: (id: string) => void;
  onClear: () => void;
  onOpenMemorySettings?: () => void;
  onOpenModelSettings?: (target?: ModelSettingsTarget) => void;
  onOpenWatchedFolders?: () => void;
  onStartFolderImport?: () => void;
  onStartChatWithGraphContext?: (context: KbNodesChatContextPayload) => void;
  onAskChatPrompt?: (prompt: string) => void;
}

export function MemoryGraphPane({
  connected,
  eventId,
  initialNodeId = null,
  personId = null,
  initialPeople = false,
  peopleNonce = 0,
  refreshRevision,
  colors,
  fontSizePx = 14,
  openDeepWeaveNonce = 0,
  returnTrailLabel = null,
  onReturnTrail,
  onEvent,
  onObservation,
  onClear,
  onOpenMemorySettings,
  onOpenModelSettings,
  onStartFolderImport,
  onStartChatWithGraphContext,
  onAskChatPrompt,
}: Props) {
  const [snapshot, setSnapshot] = useState<KbGraphSnapshot | null>(null);
  const [groomSnapshot, setGroomSnapshot] = useState<KbGroomSnapshot | null>(null);
  const [error, setError] = useState('');
  const [topTab, setTopTab] = useState<TopTab>(() =>
    personId || initialPeople ? 'people' : 'canvas',
  );
  const [selected, setSelected] = useState<string | null>(() => initialNodeId || (eventId ? `event:${eventId}` : null));
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => {
    const init = initialNodeId || (eventId ? `event:${eventId}` : null);
    return init ? new Set([init]) : new Set();
  });
  const [focusNodeIds, setFocusNodeIds] = useState<string[] | null>(() => {
    const init = initialNodeId || (eventId ? `event:${eventId}` : null);
    return init ? [init] : null;
  });
  const [focusTrail, setFocusTrail] = useState<string[]>(() => {
    const init = initialNodeId || (eventId ? `event:${eventId}` : null);
    return init ? [init] : [];
  });
  const [viewMode, setViewMode] = useState<CanvasLayoutChoice>('focus');
  const [toolMode, setToolMode] = useState<GraphToolMode>('select');
  const [showClusterHulls, setShowClusterHulls] = useState(false);
  const [archiveMode, setArchiveMode] = useState<KbArchiveMode>('active');
  const [filterKind, setFilterKind] = useState('all');
  const [radarFilter, setRadarFilter] = useState<'none' | 'orphans'>('none');
  const [focusHops, setFocusHops] = useState<1 | 2>(1);
  const [collapsedProjectIds, setCollapsedProjectIds] = useState<Set<string>>(() => new Set());
  const [activePath, setActivePath] = useState<ShortestGraphPath | null>(null);
  const [quickConnectOpen, setQuickConnectOpen] = useState(false);
  const [marqueeActive, setMarqueeActive] = useState(false);
  const [showPending, setShowPending] = useState(true);
  const [showSources, setShowSources] = useState(true);
  const [expandAllSources, setExpandAllSources] = useState(false);
  const [nodeQuery, setNodeQuery] = useState('');
  const [debouncedQuery, setDebouncedQuery] = useState('');
  const [layoutMenuOpen, setLayoutMenuOpen] = useState(false);
  const [filterMenuOpen, setFilterMenuOpen] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [copiedBrief, setCopiedBrief] = useState(false);
  const copiedBriefTimerRef = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(copiedBriefTimerRef.current), []);
  const [zoom, setZoom] = useState(1);
  const [canvasAspect, setCanvasAspect] = useState(1.6);
  const [personNode, setPersonNode] = useState<string | null>(null);
  const [personName, setPersonName] = useState<string | null>(null);
  const [localRev, setLocalRev] = useState(0);

  // Knowledge Base Modals & Context Menu
  const [createOpen, setCreateOpen] = useState(false);
  const [curateOpen, setCurateOpen] = useState(false);
  const [deepWeaveOpen, setDeepWeaveOpen] = useState(false);
  const [cockpitOpen, setCockpitOpen] = useState(false);
  const [weaveRun, setWeaveRun] = useState<KbWeaveRunStatusView | null>(null);
  const [dismissedWeaveRunId, setDismissedWeaveRunId] = useState<string | null>(null);
  const [weaveInsights, setWeaveInsights] = useState<KbWeaveInsightItem[]>([]);
  const [workstreams, setWorkstreams] = useState<KbWorkstreamItem[]>([]);
  const [cockpitLoading, setCockpitLoading] = useState(false);
  const [resolvingInsightId, setResolvingInsightId] = useState<string | null>(null);
  const [exportOpen, setExportOpen] = useState(false);
  const lastDeepWeaveNonceRef = useRef(0);
  const lastWeaveStatusRef = useRef<string | null>(null);
  const [contextMenu, setContextMenu] = useState<GraphContextMenuState | null>(null);
  const [reorgModal, setReorgModal] = useState<{ open: boolean; mode: KbReorganizeMode; ids: string[] }>({
    open: false,
    mode: 'auto_organize',
    ids: [],
  });
  const [deleteDialogIds, setDeleteDialogIds] = useState<string[] | null>(null);
  const [batchActionBusy, setBatchActionBusy] = useState(false);
  const [undoState, setUndoState] = useState<KbUndoState | null>(null);
  const [undoBusy, setUndoBusy] = useState(false);
  const [inspectorEditNonce, setInspectorEditNonce] = useState(0);
  const [pinnedOffsets, setPinnedOffsets] = useState<PinnedOffsetsMap>(() => loadPinnedOffsets('focus'));
  const [sessionPinnedNodeIds, setSessionPinnedNodeIds] = useState<Set<string>>(() => new Set());

  const generation = useRef(0);
  const lastSnapshotDigestRef = useRef('');
  const camera = useRef<GraphCamera | null>(null);
  const undoLockRef = useRef(false);
  const knownNodeLabelsRef = useRef<Map<string, string>>(new Map());
  const lastCanvasNodeClickRef = useRef<{ nodeId: string; clientX: number; clientY: number; at: number } | null>(null);
  const pendingFocusNodeIdRef = useRef<string | null>(null);
  const pendingCreatedToastRef = useRef<{ id: string; label: string; projectId: string | null } | null>(null);

  const triggerReload = useCallback(() => setLocalRev(n => n + 1), []);

  const refreshWeaveCockpit = useCallback(async () => {
    if (!connected) return;
    setCockpitLoading(true);
    try {
      const [runRes, insightsRes, wsRes] = await Promise.all([
        kbGetWeaveStatus().catch(err => (isWeaveIpcUnavailableError(err) ? null : undefined)),
        kbListWeaveInsights({ limit: 40 }).catch(err => (isWeaveIpcUnavailableError(err) ? null : undefined)),
        kbListWorkstreams({ include_archived: false, limit: 24 }).catch(err =>
          isWeaveIpcUnavailableError(err) ? null : undefined,
        ),
      ]);
      if (runRes !== undefined) {
        setWeaveRun(runRes);
        lastWeaveStatusRef.current = runRes?.status ?? null;
      }
      if (insightsRes !== undefined) setWeaveInsights(insightsRes?.insights ?? []);
      if (wsRes !== undefined) setWorkstreams(wsRes?.workstreams ?? []);
    } finally {
      setCockpitLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    if (!connected) {
      setWeaveRun(null);
      lastWeaveStatusRef.current = null;
      setWeaveInsights([]);
      setWorkstreams([]);
      return;
    }
    void refreshWeaveCockpit();
  }, [connected, refreshRevision, localRev, refreshWeaveCockpit]);

  useEffect(() => {
    if (openDeepWeaveNonce > 0 && openDeepWeaveNonce !== lastDeepWeaveNonceRef.current) {
      lastDeepWeaveNonceRef.current = openDeepWeaveNonce;
      setTopTab('canvas');
      setDeepWeaveOpen(true);
    }
  }, [openDeepWeaveNonce]);

  useEffect(() => {
    if (!connected || !isTauri()) return;
    let alive = true;
    let unlisten: (() => void) | undefined;
    void listen<KbWeaveRunStatusView>('memoweave-kb-weave-progress', ev => {
      if (!alive || !ev.payload) return;
      const next = ev.payload;
      setWeaveRun(next);
      if (next.status === 'completed' && lastWeaveStatusRef.current !== 'completed') {
        void refreshWeaveCockpit();
        triggerReload();
      }
      lastWeaveStatusRef.current = next.status;
    })
      .then(fn => {
        if (alive) unlisten = fn;
        else fn();
      })
      .catch(() => {});
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [connected, refreshWeaveCockpit, triggerReload]);

  useEffect(() => {
    if (!connected || weaveRun?.status !== 'running') return;
    const timer = window.setInterval(() => {
      void kbGetWeaveStatus(weaveRun.run_id)
        .then(next => {
          if (!next) return;
          setWeaveRun(next);
          if (next.status === 'completed' && lastWeaveStatusRef.current !== 'completed') {
            lastWeaveStatusRef.current = 'completed';
            void refreshWeaveCockpit();
            triggerReload();
          } else {
            lastWeaveStatusRef.current = next.status;
          }
        })
        .catch(() => {});
    }, 3000);
    return () => window.clearInterval(timer);
  }, [connected, weaveRun?.status, weaveRun?.run_id, refreshWeaveCockpit, triggerReload]);

  const activeInsightCount = useMemo(
    () => weaveInsights.filter(i => i.status === 'active').length,
    [weaveInsights],
  );

  const openCockpitPanel = useCallback(() => {
    if (typeof window !== 'undefined' && shouldMutuallyExcludeGraphDrawers(window.innerWidth)) {
      setSelected(null);
      setSelectedIds(new Set());
    }
    setCockpitOpen(true);
  }, []);

  const handleToggleCockpit = useCallback(() => {
    setCockpitOpen(prev => {
      const next = !prev;
      if (next && typeof window !== 'undefined' && shouldMutuallyExcludeGraphDrawers(window.innerWidth)) {
        setSelected(null);
        setSelectedIds(new Set());
      }
      return next;
    });
  }, []);

  useEffect(() => {
    if (!selected || !cockpitOpen || typeof window === 'undefined') return;
    if (shouldMutuallyExcludeGraphDrawers(window.innerWidth)) {
      setCockpitOpen(false);
      return;
    }
    const onResize = () => {
      if (shouldMutuallyExcludeGraphDrawers(window.innerWidth)) {
        setCockpitOpen(false);
      }
    };
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, [selected, cockpitOpen]);

  const handleResolveWeaveInsight = useCallback(
    async (insight: KbWeaveInsightItem, status: 'accepted' | 'dismissed' | 'active') => {
      if (resolvingInsightId) return;
      setResolvingInsightId(insight.id);
      const prevStatus = insight.status;
      setWeaveInsights(prev =>
        prev.map(i => (i.id === insight.id ? { ...i, status } : i)),
      );
      try {
        await kbResolveWeaveInsight({ insight_id: insight.id, status });
        toast.success(status === 'accepted' ? '已采纳该条工作洞察' : '已标记暂不关注', {
          duration: 4200,
          action: {
            label: '撤销',
            onClick: () => {
              const undoStatus: 'active' | 'accepted' | 'dismissed' | 'resolved' =
                prevStatus === 'accepted' || prevStatus === 'dismissed' || prevStatus === 'resolved'
                  ? prevStatus
                  : 'active';
              void kbResolveWeaveInsight({
                insight_id: insight.id,
                status: undoStatus,
              })
                .then(() => {
                  setWeaveInsights(prev =>
                    prev.map(i => (i.id === insight.id ? { ...i, status: undoStatus } : i)),
                  );
                })
                .catch(() => {});
            },
          },
        });
      } catch (err) {
        setWeaveInsights(prev =>
          prev.map(i => (i.id === insight.id ? { ...i, status: prevStatus } : i)),
        );
        toast.warning(err instanceof Error ? err.message : '更新洞察状态失败');
      } finally {
        setResolvingInsightId(null);
      }
    },
    [resolvingInsightId],
  );

  const handleLayoutChoice = useCallback((next: CanvasLayoutChoice) => {
    setViewMode(next);
    setShowClusterHulls(next === 'cluster');
  }, []);

  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedQuery(nodeQuery.trim()), 180);
    return () => window.clearTimeout(t);
  }, [nodeQuery]);

  const handleExpandFromNode = useCallback((nodeId: string, options?: { resetTrail?: boolean }) => {
    lastCanvasNodeClickRef.current = null;
    setTopTab('canvas');
    setRadarFilter('none');
    setFilterKind('all');
    setShowPending(true);
    setShowSources(true);
    setExpandAllSources(true);
    setViewMode('focus');
    setShowClusterHulls(false);
    setFocusNodeIds([nodeId]);
    setFocusTrail(prev => (options?.resetTrail ? [nodeId] : pushFocusTrail(prev, nodeId)));
    setSelected(nodeId);
    setSelectedIds(new Set([nodeId]));
    setActivePath(null);
    setSessionPinnedNodeIds(prev => (prev.size === 0 ? prev : new Set()));
    setCollapsedProjectIds(prev => {
      if (!prev.has(nodeId)) return prev;
      const next = new Set(prev);
      next.delete(nodeId);
      return next;
    });
  }, []);

  const handleExitEgoExpansion = useCallback(() => {
    setFocusNodeIds(null);
    setFocusTrail([]);
    setFocusHops(1);
    setSelected(null);
    setSelectedIds(new Set());
    setActivePath(null);
    setSessionPinnedNodeIds(new Set());
    onClear();
  }, [onClear]);

  useEffect(() => {
    if (eventId) {
      handleExpandFromNode(`event:${eventId}`, { resetTrail: true });
    }
  }, [eventId, handleExpandFromNode]);

  useEffect(() => {
    if (initialNodeId) {
      handleExpandFromNode(initialNodeId, { resetTrail: true });
    }
  }, [initialNodeId, handleExpandFromNode]);

  useEffect(() => {
    if (personId || initialPeople) {
      setTopTab('people');
      setPersonNode(null);
      setPersonName(null);
    }
  }, [personId, initialPeople, peopleNonce]);

  useEffect(() => {
    const ticket = ++generation.current;
    if (!connected || topTab === 'people') {
      if (!connected) {
        lastSnapshotDigestRef.current = '';
        setSnapshot(null);
        setSelected(null);
        setSelectedIds(new Set());
      }
      return;
    }
    let alive = true;
    let inFlight = false;
    let rerunPending = false;
    let fetchSeq = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const scheduleNext = () => {
      if (!alive || ticket !== generation.current || inFlight) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        if (!alive || ticket !== generation.current) return;
        if (document.hidden) {
          scheduleNext();
          return;
        }
        void load();
      }, 15000);
    };
    async function load() {
      if (!alive || ticket !== generation.current) return;
      if (inFlight) {
        rerunPending = true;
        return;
      }
      clearTimeout(timer);
      timer = undefined;
      inFlight = true;
      const seq = ++fetchSeq;
      try {
        const snap = await kbListGraph({
          query: debouncedQuery || null,
          archive_mode: archiveMode,
          include_unverified: showPending,
        });
        if (!alive || ticket !== generation.current || seq !== fetchSeq) return;
        const digest = buildGraphSnapshotDigest(snap);
        if (digest !== lastSnapshotDigestRef.current) {
          lastSnapshotDigestRef.current = digest;
          setSnapshot(snap);
          for (const n of snap.nodes) {
            if (n.id && n.label) knownNodeLabelsRef.current.set(n.id, n.label);
          }
          const existing = new Set(snap.nodes.map(n => n.id));
          setSelected(cur => (cur && existing.has(cur) ? cur : null));
          setSelectedIds(cur => {
            let changed = false;
            const next = new Set<string>();
            for (const id of cur) {
              if (existing.has(id)) next.add(id);
              else changed = true;
            }
            return changed ? next : cur;
          });
        }
        setError('');
      } catch (e) {
        if (alive && ticket === generation.current && seq === fetchSeq) {
          setError(e instanceof Error ? e.message : '图谱暂时不可读取。');
        }
      } finally {
        inFlight = false;
        if (alive && ticket === generation.current) {
          if (rerunPending) {
            rerunPending = false;
            void load();
          } else {
            scheduleNext();
          }
        }
      }
    }
    const triggerRefresh = () => {
      clearTimeout(timer);
      timer = undefined;
      void load();
    };
    const onVisibility = () => {
      if (!document.hidden) triggerRefresh();
    };
    const unsub = subscribeStateChange(['data', 'notifications'], triggerRefresh);
    document.addEventListener('visibilitychange', onVisibility);
    void load();
    return () => {
      alive = false;
      generation.current++;
      clearTimeout(timer);
      timer = undefined;
      unsub();
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [connected, topTab, debouncedQuery, archiveMode, showPending, refreshRevision, localRev]);

  useEffect(() => {
    if (!connected) {
      setGroomSnapshot(null);
      return;
    }
    let alive = true;
    const loadGroom = () => {
      listKbGroomProposals(false)
        .then(snap => { if (alive) setGroomSnapshot(snap); })
        .catch(() => {});
    };
    const unsub = subscribeStateChange(['data'], loadGroom);
    loadGroom();
    return () => {
      alive = false;
      unsub();
    };
  }, [connected, refreshRevision, localRev]);

  useEffect(() => {
    if (!connected) {
      setUndoState(null);
      return;
    }
    let alive = true;
    const loadUndo = () => {
      getKbUndoState()
        .then(st => { if (alive) setUndoState(st); })
        .catch(() => {});
    };
    const unsub = subscribeStateChange(['data'], loadUndo);
    loadUndo();
    return () => {
      alive = false;
      unsub();
    };
  }, [connected, refreshRevision, localRev]);

  const handleUndo = useCallback(async () => {
    if (!connected || undoLockRef.current || !undoState?.can_undo) return;
    undoLockRef.current = true;
    setUndoBusy(true);
    try {
      const res = await undoKbAction();
      setUndoState(res.state);
      toast.success(
        formatUndoRedoToast('undo', humanizeUndoRedoLabel(res.label, knownNodeLabelsRef.current), res.state.undo_depth),
      );
      triggerReload();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '撤销图谱编辑失败');
    } finally {
      undoLockRef.current = false;
      setUndoBusy(false);
    }
  }, [connected, undoState?.can_undo, triggerReload]);

  const handleRedo = useCallback(async () => {
    if (!connected || undoLockRef.current || !undoState?.can_redo) return;
    undoLockRef.current = true;
    setUndoBusy(true);
    try {
      const res = await redoKbAction();
      setUndoState(res.state);
      toast.success(
        formatUndoRedoToast('redo', humanizeUndoRedoLabel(res.label, knownNodeLabelsRef.current), res.state.redo_depth),
      );
      triggerReload();
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '重做图谱编辑失败');
    } finally {
      undoLockRef.current = false;
      setUndoBusy(false);
    }
  }, [connected, undoState?.can_redo, triggerReload]);

  // Strictly enforce archiveMode client-side too
  const kbNodes = useMemo(() => {
    const raw = snapshot?.nodes ?? [];
    if (archiveMode === 'archived') return raw.filter(n => n.archived);
    if (archiveMode === 'active') return raw.filter(n => !n.archived);
    return raw;
  }, [snapshot?.nodes, archiveMode]);
  const kbNodeIdSet = useMemo(() => new Set(kbNodes.map(n => n.id)), [kbNodes]);
  const kbEdges = useMemo(
    () => (snapshot?.edges ?? []).filter(e => kbNodeIdSet.has(e.from) && kbNodeIdSet.has(e.to)),
    [snapshot?.edges, kbNodeIdSet],
  );
  const kbNodeMap = useMemo(() => new Map(kbNodes.map(n => [n.id, n])), [kbNodes]);
  const legacyNodes = useMemo(() => kbNodes.map(kbNodeToGraphNode), [kbNodes]);
  const legacyEdges = useMemo(() => kbEdges.map(kbEdgeToGraphEdge), [kbEdges]);

  const matchedIds = useMemo(() => new Set(snapshot?.matched_ids ?? []), [snapshot?.matched_ids]);
  const archivedIds = useMemo(() => new Set(kbNodes.filter(n => n.archived).map(n => n.id)), [kbNodes]);
  const projects = useMemo(() => kbNodes.filter(n => n.kind === 'project' && !n.archived), [kbNodes]);
  const projectLabelByNode = useMemo(
    () => buildProjectLabelByNode(kbNodes, kbEdges),
    [kbNodes, kbEdges],
  );

  const totalRelationCounts = useMemo(() => {
    const perNode = new Map<string, Set<string>>();
    for (const e of kbEdges) {
      if (e.from === e.to) continue;
      if (!perNode.has(e.from)) perNode.set(e.from, new Set());
      if (!perNode.has(e.to)) perNode.set(e.to, new Set());
      perNode.get(e.from)!.add(`${e.to}\0${e.relation_label}`);
      perNode.get(e.to)!.add(`${e.from}\0${e.relation_label}`);
    }
    const counts = new Map<string, number>();
    for (const [id, set] of perNode) counts.set(id, set.size);
    return counts;
  }, [kbEdges]);

  const orphanNodeIds = useMemo(() => {
    const set = new Set<string>();
    for (const n of kbNodes) {
      if ((totalRelationCounts.get(n.id) ?? 0) === 0) set.add(n.id);
    }
    return set;
  }, [kbNodes, totalRelationCounts]);

  const coreHubNodeIds = useMemo(
    () => selectCoreHubNodeIds(kbNodes, totalRelationCounts),
    [kbNodes, totalRelationCounts],
  );

  const activeFocusSeeds = useMemo(() => {
    if (!focusNodeIds?.length) return null;
    const valid = focusNodeIds.filter(id => kbNodeMap.has(id));
    return valid.length > 0 ? valid : null;
  }, [focusNodeIds, kbNodeMap]);

  const validFocusTrail = useMemo(
    () => focusTrail.filter(id => kbNodeMap.has(id)),
    [focusTrail, kbNodeMap],
  );

  const primaryFocusId = activeFocusSeeds?.length === 1 ? activeFocusSeeds[0] : null;
  const isList = topTab === 'list';
  const isPeople = topTab === 'people';
  const isDefaultCoreHubView =
    topTab === 'canvas' &&
    !activeFocusSeeds &&
    !debouncedQuery &&
    filterKind === 'all' &&
    radarFilter !== 'orphans';
  const isCoreHubTrimmed = isDefaultCoreHubView && kbNodes.length > coreHubNodeIds.size;

  const scopedBase = useMemo(() => {
    if (activeFocusSeeds && activeFocusSeeds.length > 0) {
      // Ego-Centered Expansion: ALWAYS expand against FULL legacyNodes & legacyEdges (bypass core hub filter!)
      const expanded = expandEgoNeighborhood(legacyNodes, legacyEdges, activeFocusSeeds, focusHops);
      let baseNodes = expanded.nodes;
      if (filterKind !== 'all') {
        const seedSet = new Set(activeFocusSeeds);
        baseNodes = baseNodes.filter(n => seedSet.has(n.id) || n.kind === filterKind || sessionPinnedNodeIds.has(n.id));
      }
      if (sessionPinnedNodeIds.size > 0) {
        const existingIds = new Set(baseNodes.map(n => n.id));
        const extraPinned = legacyNodes.filter(n => sessionPinnedNodeIds.has(n.id) && !existingIds.has(n.id));
        if (extraPinned.length > 0) {
          baseNodes = [...baseNodes, ...extraPinned];
        }
      }
      const ids = new Set(baseNodes.map(n => n.id));
      const baseEdges = legacyEdges.filter(e => ids.has(e.from) && ids.has(e.to));
      return { baseNodes, baseEdges };
    }
    let baseNodes = isDefaultCoreHubView
      ? legacyNodes.filter(n => coreHubNodeIds.has(n.id) || sessionPinnedNodeIds.has(n.id))
      : legacyNodes;
    if (filterKind !== 'all') {
      baseNodes = baseNodes.filter(n => n.kind === filterKind || sessionPinnedNodeIds.has(n.id));
    }
    if (radarFilter === 'orphans') {
      baseNodes = baseNodes.filter(n => orphanNodeIds.has(n.id) || sessionPinnedNodeIds.has(n.id));
    }
    const ids = new Set(baseNodes.map(n => n.id));
    const baseEdges = legacyEdges.filter(e => ids.has(e.from) && ids.has(e.to));
    return { baseNodes, baseEdges };
  }, [activeFocusSeeds, legacyNodes, legacyEdges, focusHops, isDefaultCoreHubView, coreHubNodeIds, filterKind, radarFilter, orphanNodeIds, sessionPinnedNodeIds]);

  const simplified = useMemo(() => {
    if (isDefaultCoreHubView || Boolean(activeFocusSeeds) || isList || debouncedQuery.length > 0 || showSources || expandAllSources || radarFilter !== 'none') {
      return simplifyGraphView(scopedBase.baseNodes, scopedBase.baseEdges, {
        collapseObservations: false,
        foldLeafSources: false,
      });
    }
    return simplifyGraphView(scopedBase.baseNodes, scopedBase.baseEdges, {
      collapseObservations: true,
      foldLeafSources: true,
      focusCenter: primaryFocusId ?? undefined,
      sourceCap: 12,
      expandAllSources,
      autoRevealWhenSparse: true,
    });
  }, [scopedBase, isDefaultCoreHubView, activeFocusSeeds, isList, debouncedQuery, showSources, expandAllSources, radarFilter, primaryFocusId]);

  const collapsed = useMemo(() => {
    if (isList) {
      return {
        nodes: simplified.nodes,
        edges: simplified.edges,
        collapsedCounts: new Map<string, number>(),
        collapsibleCounts: new Map<string, number>(),
      };
    }
    return applyCollapsedClusters(simplified.nodes, simplified.edges, collapsedProjectIds, {
      kbNodesById: kbNodeMap,
    });
  }, [isList, simplified.nodes, simplified.edges, collapsedProjectIds, kbNodeMap]);

  const updatedMsById = useMemo(() => {
    const map = new Map<string, number>();
    for (const n of kbNodes) {
      const rawUpd = (n as { updated_ms?: unknown }).updated_ms;
      if (typeof rawUpd === 'number' && Number.isFinite(rawUpd)) {
        map.set(n.id, rawUpd);
      } else if (n.time_label) {
        const parsed = Date.parse(n.time_label);
        if (Number.isFinite(parsed)) map.set(n.id, parsed);
      }
    }
    return map;
  }, [kbNodes]);

  const canvasCapped = useMemo(() => {
    if (isList) {
      return {
        nodes: collapsed.nodes,
        edges: collapsed.edges,
        truncated: false,
        totalCount: collapsed.nodes.length,
      };
    }
    const pinnedSet = new Set<string>(activeFocusSeeds ?? []);
    for (const id of sessionPinnedNodeIds) pinnedSet.add(id);
    return capGraphNodesForLayout(collapsed.nodes, collapsed.edges, {
      maxNodes: MAX_GRAPH_LAYOUT_NODES,
      degreeById: totalRelationCounts,
      updatedMsById,
      pinnedIds: pinnedSet.size > 0 ? pinnedSet : undefined,
    });
  }, [isList, collapsed.nodes, collapsed.edges, totalRelationCounts, updatedMsById, activeFocusSeeds, sessionPinnedNodeIds]);

  const nodes = canvasCapped.nodes;
  const visibleIds = useMemo(() => new Set(nodes.map(n => n.id)), [nodes]);
  const edges = useMemo(() => canvasCapped.edges.filter(e => visibleIds.has(e.from) && visibleIds.has(e.to)), [canvasCapped.edges, visibleIds]);
  const aggregatedEdges = useMemo(
    () =>
      (collapsedProjectIds.size > 0 || canvasCapped.truncated) && !isList
        ? aggregateGraphEdges(visibleIds, edges)
        : simplified.aggregatedEdges.filter(e => visibleIds.has(e.from) && visibleIds.has(e.to)),
    [collapsedProjectIds.size, canvasCapped.truncated, isList, visibleIds, edges, simplified.aggregatedEdges],
  );

  const center = useMemo(
    () => (isList ? undefined : selectFocusCenterNodeId(nodes, edges, primaryFocusId)),
    [isList, nodes, edges, primaryFocusId],
  );

  const layoutMode: GraphLayoutMode = viewMode;
  const { layout, computing: layoutComputing, error: layoutError } = useAsyncGraphLayout(
    isList ? EMPTY_GRAPH_NODES : nodes,
    isList ? EMPTY_GRAPH_EDGES : edges,
    center,
    layoutMode,
    canvasAspect,
    !isList,
  );

  // Post-reload Ego connectivity check for newly created nodes
  useEffect(() => {
    const pendingToast = pendingCreatedToastRef.current;
    if (!pendingToast || !kbNodeMap.has(pendingToast.id)) return;
    pendingCreatedToastRef.current = null;
    if (!activeFocusSeeds?.length) return;
    const naturalEgo = expandEgoNeighborhood(legacyNodes, legacyEdges, activeFocusSeeds, focusHops);
    const inEgoNeighborhood = naturalEgo.nodes.some(n => n.id === pendingToast.id);
    const linkedViaProject = Boolean(pendingToast.projectId && activeFocusSeeds.includes(pendingToast.projectId));
    if (!inEgoNeighborhood && !linkedViaProject) {
      toast.success(`已创建「${pendingToast.label}」并同步展示在当前视图`, {
        action: {
          label: '返回核心枢纽',
          onClick: handleExitEgoExpansion,
        },
      });
    }
  }, [kbNodeMap, legacyNodes, legacyEdges, activeFocusSeeds, focusHops, handleExitEgoExpansion]);

  // Focus camera on newly created node ONLY after nodes & layout positions settle past structuralFitKey auto-fit
  useEffect(() => {
    const targetId = pendingFocusNodeIdRef.current;
    if (!targetId) return;
    if (isList) {
      if (visibleIds.has(targetId)) {
        pendingFocusNodeIdRef.current = null;
      }
      return;
    }
    if (layoutComputing || !visibleIds.has(targetId) || !layout.positions.has(targetId)) return;
    let rafId = 0;
    const timer = window.setTimeout(() => {
      if (pendingFocusNodeIdRef.current !== targetId) return;
      pendingFocusNodeIdRef.current = null;
      rafId = window.requestAnimationFrame(() => {
        rafId = 0;
        camera.current?.focusNode(targetId, { onlyIfOffscreen: true });
      });
    }, 280);
    return () => {
      window.clearTimeout(timer);
      if (rafId) window.cancelAnimationFrame(rafId);
    };
  }, [isList, layoutComputing, layout.positions, visibleIds]);

  const graphScopeKey = useMemo(
    () => `${archiveMode}:${filterKind}:${radarFilter}:${focusHops}:${activeFocusSeeds?.join(',') ?? 'core'}`,
    [archiveMode, filterKind, radarFilter, focusHops, activeFocusSeeds],
  );

  // Load persisted pinned offsets whenever layoutMode changes
  useEffect(() => {
    setPinnedOffsets(loadPinnedOffsets(layoutMode));
  }, [layoutMode]);

  const hasPinnedOffsets = useMemo(
    () => Object.keys(pinnedOffsets).some(id => visibleIds.has(id)),
    [pinnedOffsets, visibleIds],
  );

  const handleCommitNodeDrag = useCallback((movingIds: string[], dx: number, dy: number) => {
    setPinnedOffsets(prev => {
      const next = translateSelectedOffsets(prev, movingIds, dx, dy);
      savePinnedOffsets(layoutMode, next);
      return next;
    });
  }, [layoutMode]);

  const handleResetPositions = useCallback(() => {
    clearPinnedOffsets(layoutMode);
    setPinnedOffsets({});
    toast.success('已重置手动拖拽节点位置');
  }, [layoutMode]);

  const handleSelectionChange = useCallback((nextIds: Set<string>, primaryId?: string | null) => {
    setSelectedIds(nextIds);
    if (nextIds.size === 1 && primaryId) {
      setSelected(primaryId);
    } else {
      setSelected(null);
    }
  }, []);

  const handleSelectAll = useCallback(() => {
    if (!nodes.length) return;
    const all = selectAllVisibleNodes(nodes);
    setSelectedIds(all);
    setSelected(all.size === 1 ? [...all][0] : null);
    toast.success(`已全选当前画布 ${all.size} 个节点`);
  }, [nodes]);

  // Global keyboard shortcuts inside Graph: Ctrl+Z/Y undo/redo, Ctrl+A select all, V/H tool mode, Escape clear
  useEffect(() => {
    const modalOpen =
      createOpen || curateOpen || deepWeaveOpen || exportOpen || reorgModal.open || Boolean(deleteDialogIds);
    if (!connected || topTab === 'people' || modalOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (isEditableShortcutTarget(e.target) || isEditableShortcutTarget(document.activeElement)) return;
      if (document.querySelector('dialog[open], [aria-modal="true"]')) return;

      const undoAction = resolveUndoRedoShortcut(e);
      if (undoAction === 'undo' && undoState?.can_undo) {
        e.preventDefault();
        void handleUndo();
        return;
      }
      if (undoAction === 'redo' && undoState?.can_redo) {
        e.preventDefault();
        void handleRedo();
        return;
      }
      if (!isList && (e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === 'a') {
        e.preventDefault();
        handleSelectAll();
        return;
      }
      if (e.key === 'Escape') {
        if (contextMenu) {
          e.preventDefault();
          setContextMenu(null);
          return;
        }
        if (activePath) {
          e.preventDefault();
          setActivePath(null);
          return;
        }
        if (quickConnectOpen) {
          e.preventDefault();
          setQuickConnectOpen(false);
          return;
        }
        if (selectedIds.size > 0 || selected) {
          e.preventDefault();
          setSelectedIds(new Set());
          setSelected(null);
          return;
        }
        if (activeFocusSeeds) {
          e.preventDefault();
          handleExitEgoExpansion();
        }
        return;
      }
      if (!e.ctrlKey && !e.metaKey && !e.altKey && !isList) {
        const lower = e.key.toLowerCase();
        if (lower === 'v') {
          setToolMode('select');
        } else if (lower === 'h') {
          setToolMode('pan');
        } else if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          camera.current?.zoomBy(0.15);
        } else if (e.key === '-' || e.key === '_') {
          e.preventDefault();
          camera.current?.zoomBy(-0.15);
        } else if (e.key === '0') {
          e.preventDefault();
          if (e.shiftKey) camera.current?.reset();
          else camera.current?.fit();
        } else if (lower === 'f' && selected) {
          e.preventDefault();
          camera.current?.focusNode(selected);
        } else if (e.key === 'Enter' && selected && selectedIds.size <= 1) {
          const activeEl = document.activeElement;
          if (!(activeEl instanceof HTMLButtonElement) && kbNodeMap.has(selected)) {
            e.preventDefault();
            handleExpandFromNode(selected);
          }
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    connected,
    topTab,
    isList,
    createOpen,
    curateOpen,
    deepWeaveOpen,
    exportOpen,
    reorgModal.open,
    deleteDialogIds,
    contextMenu,
    activePath,
    quickConnectOpen,
    selectedIds.size,
    selected,
    activeFocusSeeds,
    undoState?.can_undo,
    undoState?.can_redo,
    handleUndo,
    handleRedo,
    handleSelectAll,
    handleExitEgoExpansion,
    handleExpandFromNode,
    kbNodeMap,
  ]);

  // Close quick-connect popover whenever selection is no longer exactly 2 nodes
  useEffect(() => {
    if (selectedIds.size !== 2) setQuickConnectOpen(false);
  }, [selectedIds.size]);

  const handleToggleClusterCollapse = useCallback((projectId: string) => {
    setCollapsedProjectIds(prev => {
      const next = new Set(prev);
      if (next.has(projectId)) next.delete(projectId);
      else next.add(projectId);
      return next;
    });
    setActivePath(null);
  }, []);

  const handleFindShortestPath = useCallback((pair: [string, string]) => {
    const [fromId, toId] = pair;
    const found = findShortestGraphPath(nodes, aggregatedEdges, fromId, toId);
    if (!found) {
      setActivePath(null);
      toast.info('这两个节点当前暂无关联路径，可点击「建立关联」直接连接');
      return;
    }
    setActivePath(found);
  }, [nodes, aggregatedEdges]);

  const handleQuickConnect = useCallback(async (relation: string, relationLabel: string) => {
    const pair = [...selectedIds];
    if (pair.length !== 2 || batchActionBusy) return;
    const [fromId, toId] = pair;
    setBatchActionBusy(true);
    try {
      await kbCreateEdge({
        source_id: fromId,
        target_id: toId,
        relation,
        relation_label: relationLabel,
      });
      setQuickConnectOpen(false);
      triggerReload();
      toast.success(`已建立「${relationLabel}」关联，可按 Ctrl+Z 撤销`);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '建立节点关联失败');
    } finally {
      setBatchActionBusy(false);
    }
  }, [selectedIds, batchActionBusy, triggerReload]);

  const computedClusterHulls = useMemo(() => {
    if (isList || !nodes.length || (!showClusterHulls && !layoutMenuOpen && !exportOpen)) {
      return null;
    }
    const effectivePos = applyPinnedOffsets(layout.positions, pinnedOffsets, null);
    return computeClusterHulls(nodes, aggregatedEdges, effectivePos, layout.sizes, {
      kbNodesById: kbNodeMap,
      projectLabels: projectLabelByNode,
      excludeContaminatedHulls: layoutMode === 'hierarchy',
    });
  }, [isList, nodes, aggregatedEdges, showClusterHulls, layoutMenuOpen, exportOpen, layout.positions, layout.sizes, pinnedOffsets, kbNodeMap, projectLabelByNode, layoutMode]);
  const hasClusterHullsAvailable = (computedClusterHulls?.length ?? 0) >= 2;
  const effectiveClusterHulls = showClusterHulls && hasClusterHullsAvailable;

  const buildCurrentVisualExportData = useCallback((): GraphVisualExportInput | null => {
    if (!nodes.length) return null;
    const effectivePos = applyPinnedOffsets(layout.positions, pinnedOffsets, null);
    const exportHulls = effectiveClusterHulls && !isList
      ? (computedClusterHulls ?? computeClusterHulls(nodes, aggregatedEdges, effectivePos, layout.sizes, {
          kbNodesById: kbNodeMap,
          projectLabels: projectLabelByNode,
          excludeContaminatedHulls: layoutMode === 'hierarchy',
        }))
      : [];
    const isDarkTheme =
      typeof document !== 'undefined' && document.documentElement.dataset.appearanceMode === 'dark';
    return {
      nodes,
      edges: aggregatedEdges,
      positions: effectivePos,
      sizes: layout.sizes,
      hulls: exportHulls,
      activePath,
      title: '织记 MemoWeave · 知识图谱',
      dark: isDarkTheme,
    };
  }, [nodes, aggregatedEdges, layout.positions, layout.sizes, pinnedOffsets, effectiveClusterHulls, isList, computedClusterHulls, kbNodeMap, projectLabelByNode, layoutMode, activePath]);

  const visualExportData = useMemo<GraphVisualExportInput | null>(
    () => (exportOpen ? buildCurrentVisualExportData() : null),
    [exportOpen, buildCurrentVisualExportData],
  );

  const handleExportCanvasPng = useCallback(async () => {
    const data = buildCurrentVisualExportData();
    if (!data) {
      toast.info('当前画布暂无可导出的节点');
      return;
    }
    try {
      const dark = typeof document !== 'undefined' && document.documentElement.dataset.appearanceMode === 'dark';
      const built = buildGraphExportSvg({ ...data, dark });
      await exportGraphPng(built.svg, built.width, built.height, 2);
      toast.success('已导出当前画布 2× 高清 PNG');
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '导出画布 PNG 失败');
    }
  }, [buildCurrentVisualExportData]);

  // Batch & Context Menu Actions
  const handleStartChatFromNodes = useCallback(async (ids: string[]) => {
    if (!ids.length || batchActionBusy) return;
    setBatchActionBusy(true);
    try {
      const ctx = await kbBuildNodesChatContext(ids);
      if (onStartChatWithGraphContext) {
        onStartChatWithGraphContext(ctx);
        toast.success(`已携带 ${ctx.node_count} 个图谱节点开启新会话`);
      } else {
        toast.info(`已汇总 ${ctx.node_count} 个节点背景`);
      }
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '构建图谱对话背景失败');
    } finally {
      setBatchActionBusy(false);
    }
  }, [batchActionBusy, onStartChatWithGraphContext]);

  const handleExportMarkdownSelection = useCallback(async (ids: string[]) => {
    if (!ids.length || batchActionBusy) return;
    setBatchActionBusy(true);
    try {
      const ctx = await kbBuildNodesChatContext(ids);
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(ctx.context_markdown);
        toast.success(`已复制 ${ctx.node_count} 个节点的 Markdown 资料到剪贴板`);
      } else {
        toast.success(`已生成 ${ctx.node_count} 个节点的 Markdown 资料`);
      }
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '导出所选 Markdown 失败');
    } finally {
      setBatchActionBusy(false);
    }
  }, [batchActionBusy]);

  const handleArchiveSelection = useCallback(async (ids: string[]) => {
    if (!ids.length || batchActionBusy) return;
    setBatchActionBusy(true);
    try {
      const targets = ids.map(id => ({ target_kind: 'node' as const, target_id: id }));
      const res = await kbArchiveItems(targets, '手动归档', '用户在图谱批量归档');
      setSelectedIds(new Set());
      setSelected(null);
      triggerReload();
      toast.success(`已归档 ${res.affected} 个图谱节点`, {
        duration: 5000,
        action: {
          label: '撤销',
          onClick: () => {
            void kbUnarchiveItems(targets).then(() => {
              toast.success('已撤销归档');
              triggerReload();
            });
          },
        },
      });
    } catch (e) {
      toast.error(e instanceof Error ? e.message : '归档所选节点失败');
    } finally {
      setBatchActionBusy(false);
    }
  }, [batchActionBusy, triggerReload]);

  const handleFocusSubgraph = useCallback((ids: string[]) => {
    if (!ids.length) return;
    if (ids.length === 1) {
      handleExpandFromNode(ids[0]);
      return;
    }
    setTopTab('canvas');
    setRadarFilter('none');
    setFilterKind('all');
    setShowPending(true);
    setShowSources(true);
    setExpandAllSources(true);
    setViewMode('focus');
    setShowClusterHulls(false);
    setFocusNodeIds(ids);
    setFocusTrail([]);
    setSelected(null);
    setSelectedIds(new Set(ids));
    setActivePath(null);
  }, [handleExpandFromNode]);

  const openReorganizeModal = useCallback((ids: string[], mode: KbReorganizeMode) => {
    if (!ids.length) return;
    setReorgModal({ open: true, mode, ids });
  }, []);

  const chosenKbNode = selectedIds.size <= 1 && selected ? kbNodeMap.get(selected) ?? null : null;
  const totalVisibleOrAvailable = (snapshot?.total_active_nodes ?? 0) + (snapshot?.total_archived_nodes ?? 0);
  const canToggleViews = connected && totalVisibleOrAvailable > 0;
  const hasActiveFilters = archiveMode !== 'active' || filterKind !== 'all' || radarFilter !== 'none' || !showPending || !showSources;
  const layoutLabels: Record<CanvasLayoutChoice, string> = {
    focus: '焦点星图',
    flow: '工作脉络',
    hierarchy: '层级树图',
    cluster: '聚簇领地',
  };
  const groomPending = groomSnapshot?.pending_count ?? 0;
  const groomDupCount = (groomSnapshot?.proposals ?? []).filter(
    p => p.status === 'pending' && p.kind === 'entity_duplicate',
  ).length;
  const extraDupCount = Math.max(0, (snapshot?.duplicate_groups_count ?? 0) - groomDupCount);
  const curateBadgeCount = groomPending + extraDupCount;
  const curateBadgeTitle = groomPending > 0 && extraDupCount > 0
    ? `待确认知识治理 ${groomPending} 项，另发现 ${extraDupCount} 组重复实体待合并`
    : groomPending > 0
      ? `待确认知识治理 ${groomPending} 项`
      : `发现 ${extraDupCount} 组重复实体待合并`;
  const compactCountSummary = isCoreHubTrimmed
    ? `${nodes.length} 核心 · 共 ${kbNodes.length} 节点`
    : activeFocusSeeds
      ? `${nodes.length} 节点 · ${aggregatedEdges.length} 关系`
      : `${nodes.length} 节点 · ${aggregatedEdges.length} 关系`;

  const selectedIdList = useMemo(() => [...selectedIds], [selectedIds]);
  const selectedPairLabels = useMemo<[string, string] | null>(() => {
    if (selectedIdList.length !== 2) return null;
    const a = kbNodeMap.get(selectedIdList[0])?.label ?? selectedIdList[0];
    const b = kbNodeMap.get(selectedIdList[1])?.label ?? selectedIdList[1];
    return [a, b];
  }, [selectedIdList, kbNodeMap]);
  const reorgNodes = useMemo(
    () => reorgModal.ids.map(id => kbNodeMap.get(id)).filter((n): n is KbGraphNode => Boolean(n)),
    [reorgModal.ids, kbNodeMap],
  );
  const deleteNodes = useMemo(
    () => (deleteDialogIds ?? []).map(id => kbNodeMap.get(id)).filter((n): n is KbGraphNode => Boolean(n)),
    [deleteDialogIds, kbNodeMap],
  );

  function switchTab(next: TopTab) {
    setTopTab(next);
    setContextMenu(null);
    if (next === 'canvas' || next === 'list') {
      setExpandAllSources(false);
    }
  }

  const handleNodeCanvasClick = useCallback(
    (info: { node: GraphNode; clientX: number; clientY: number; at: number }) => {
      lastCanvasNodeClickRef.current = {
        nodeId: info.node.id,
        clientX: info.clientX,
        clientY: info.clientY,
        at: info.at,
      };
    },
    [],
  );

  function handleSelectNode(node: GraphNode) {
    setSelected(node.id);
    setSelectedIds(new Set([node.id]));
    requestAnimationFrame(() => {
      camera.current?.focusNode(node.id, { onlyIfOffscreen: true });
    });
  }

  function handleFocusNode(node: GraphNode | KbGraphNode) {
    handleExpandFromNode(node.id);
  }

  function openPeopleFor(nodeId: string | null, label?: string) {
    setPersonNode(nodeId);
    setPersonName(label ?? null);
    setTopTab('people');
  }

  function handlePeopleLocateNode(nodeId: string) {
    handleExpandFromNode(nodeId, { resetTrail: true });
  }

  const quickKindCounts = useMemo(() => {
    if (activeFocusSeeds && activeFocusSeeds.length > 0) {
      const expanded = expandEgoNeighborhood(legacyNodes, legacyEdges, activeFocusSeeds, focusHops);
      return countNodesByQuickKind(expanded.nodes);
    }
    return countNodesByQuickKind(kbNodes);
  }, [activeFocusSeeds, legacyNodes, legacyEdges, focusHops, kbNodes]);

  const handleCopySubgraphBrief = useCallback(async () => {
    if (!nodes.length) {
      toast.info('当前画布暂无可复制的知识节点');
      return;
    }
    const focusLabel =
      validFocusTrail.length > 0
        ? `以「${kbNodeMap.get(validFocusTrail[validFocusTrail.length - 1])?.label || '核心节点'}」为中心展开`
        : activeFocusSeeds?.length
          ? `局部展开（${activeFocusSeeds.length} 个核心节点）`
          : filterKind !== 'all'
            ? `${kinds[filterKind] || filterKind}视图`
            : isCoreHubTrimmed
              ? '核心枢纽视图'
              : '全量工作脉络';
    const dateStr = new Date().toLocaleDateString('sv-SE');
    const md = buildSubgraphBriefMarkdown({
      nodes,
      edges,
      kbNodeMap,
      scopeLabel: focusLabel,
      dateStr,
    });
    try {
      await navigator.clipboard.writeText(md);
      setCopiedBrief(true);
      window.clearTimeout(copiedBriefTimerRef.current);
      copiedBriefTimerRef.current = window.setTimeout(() => setCopiedBrief(false), 2200);
      toast.success(`已复制脉络简报（${nodes.length} 个节点 · ${edges.length} 条关联）`);
    } catch {
      toast.warning('未能访问系统剪贴板，请使用右上角「导出知识」保存');
    }
  }, [nodes, edges, kbNodeMap, validFocusTrail, activeFocusSeeds, filterKind, isCoreHubTrimmed]);

  const graphTabsRef = useRef<HTMLDivElement>(null);
  const graphTabsPillStyle = useSlidingIndicator(
    graphTabsRef,
    'button[aria-pressed="true"]',
    [topTab, canToggleViews, connected],
    'x',
  );

  return (
    <section className="memory-graph" aria-labelledby="graph-title">
      <div className="graph-heading">
        <div className="graph-heading-left">
          {returnTrailLabel && onReturnTrail && (
            <button
              type="button"
              className="nav-return-pill"
              data-testid="nav-return-pill"
              aria-label={returnTrailLabel}
              title={`${returnTrailLabel} (Alt+←)`}
              onClick={onReturnTrail}
            >
              <ArrowLeft size={13} strokeWidth={2.1} aria-hidden="true" />
              <span>{returnTrailLabel}</span>
            </button>
          )}
          <h1 id="graph-title" className="sr-only">记忆知识图谱</h1>
          <div ref={graphTabsRef} className="graph-seg-pill mw-sliding-host" role="tablist" aria-label="图谱主视图">
            <span className="mw-sliding-pill" style={graphTabsPillStyle} aria-hidden="true" />
            <button type="button" role="tab" aria-selected={topTab === 'canvas'} aria-pressed={topTab === 'canvas'} disabled={!canToggleViews} onClick={() => { setFocusNodeIds(null); setFocusTrail([]); setFocusHops(1); setSessionPinnedNodeIds(new Set()); switchTab('canvas'); }}>图谱画布</button>
            <button type="button" role="tab" aria-selected={topTab === 'list'} aria-pressed={topTab === 'list'} disabled={!canToggleViews} onClick={() => switchTab('list')}>节点列表</button>
            <button type="button" role="tab" aria-selected={topTab === 'people'} aria-pressed={topTab === 'people'} disabled={!connected} onClick={() => openPeopleFor(null)}>人物档案</button>
          </div>
        </div>
        <div className="graph-heading-drag" data-tauri-drag-region aria-hidden="true" />

        {connected && !isPeople && (
          <div className="graph-heading-center">
            {totalVisibleOrAvailable > 0 && (
              <div className={`graph-search${nodeQuery ? ' is-open' : ''}`}>
                <Search size={13} strokeWidth={1.8} style={{ color: 'var(--muted)', flexShrink: 0 }} aria-hidden="true" />
                <input
                  type="search"
                  aria-label="搜索图谱节点、别名或正文"
                  placeholder="搜索节点…"
                  value={nodeQuery}
                  onChange={e => setNodeQuery(e.target.value)}
                />
                {nodeQuery && <button type="button" aria-label="清空节点筛选" onClick={() => setNodeQuery('')}>×</button>}
              </div>
            )}

            {topTab === 'canvas' && (
              <UiPopover
                open={layoutMenuOpen}
                onOpenChange={setLayoutMenuOpen}
                align="start"
                side="bottom"
                sideOffset={6}
                ariaLabel="图谱布局模式"
                className="graph-layout-popover"
                trigger={
                  <button
                    type="button"
                    className={`graph-kb-btn${effectiveClusterHulls ? ' is-toggled' : ''}`}
                    data-testid="graph-layout-trigger"
                    aria-expanded={layoutMenuOpen}
                    title={`当前布局：${layoutLabels[viewMode]}`}
                  >
                    <LayoutGrid size={13} strokeWidth={1.85} aria-hidden="true" />
                    <span>布局</span>
                    <ChevronDown size={11} strokeWidth={2} aria-hidden="true" />
                  </button>
                }
              >
                <div className="graph-popover-section-label">布局方式</div>
                <div className="graph-layout-options" role="radiogroup" aria-label="选择图谱布局">
                  {(['focus', 'flow', 'hierarchy', 'cluster'] as const).map(mode => (
                    <button
                      key={mode}
                      type="button"
                      className={`graph-overflow-item${viewMode === mode ? ' is-selected' : ''}`}
                      role="radio"
                      aria-checked={viewMode === mode}
                      onClick={() => { handleLayoutChoice(mode); setLayoutMenuOpen(false); }}
                    >
                      <span>{layoutLabels[mode]}</span>
                      {viewMode === mode && <Check size={13} strokeWidth={2.2} aria-hidden="true" />}
                    </button>
                  ))}
                </div>
                <div className="graph-overflow-sep" role="separator" />
                <div
                  className={`graph-pending-row${!hasClusterHullsAvailable ? ' is-disabled' : ''}`}
                  title={!hasClusterHullsAvailable ? '当前画布不足 2 个项目分组，暂无法绘制分区包络' : undefined}
                >
                  <div className="graph-pending-label">
                    <span>分区包络</span>
                    {!hasClusterHullsAvailable && <small className="graph-pending-hint">需至少 2 个项目分组</small>}
                  </div>
                  <UiSwitch
                    ariaLabel="显示项目分区包络"
                    checked={effectiveClusterHulls}
                    disabled={!hasClusterHullsAvailable}
                    onCheckedChange={setShowClusterHulls}
                  />
                </div>
              </UiPopover>
            )}

            <UiPopover
              open={filterMenuOpen}
              onOpenChange={setFilterMenuOpen}
              align="start"
              side="bottom"
              sideOffset={6}
              ariaLabel="图谱筛选设置"
              className="graph-filter-popover"
              trigger={
                <button
                  type="button"
                  className={`graph-kb-btn${hasActiveFilters ? ' is-toggled' : ''}`}
                  data-testid="graph-filter-trigger"
                  aria-expanded={filterMenuOpen}
                >
                  <SlidersHorizontal size={12.5} strokeWidth={1.85} aria-hidden="true" />
                  <span>筛选</span>
                  <ChevronDown size={11} strokeWidth={2} aria-hidden="true" />
                </button>
              }
            >
              <div className="graph-filter-field">
                <span>归档状态</span>
                <div className="graph-seg-pill" role="group" aria-label="归档状态筛选">
                  <button type="button" aria-pressed={archiveMode === 'active'} onClick={() => { setSessionPinnedNodeIds(new Set()); setArchiveMode('active'); }}>
                    活跃{snapshot ? ` (${snapshot.total_active_nodes})` : ''}
                  </button>
                  <button type="button" aria-pressed={archiveMode === 'archived'} onClick={() => { setSessionPinnedNodeIds(new Set()); setArchiveMode('archived'); }}>
                    已归档{snapshot ? ` (${snapshot.total_archived_nodes})` : ''}
                  </button>
                  <button type="button" aria-pressed={archiveMode === 'all'} onClick={() => { setSessionPinnedNodeIds(new Set()); setArchiveMode('all'); }}>
                    全部
                  </button>
                </div>
              </div>
              <div className="graph-filter-field">
                <span>快速筛选</span>
                <div className="graph-radar-pills">
                  <button type="button" aria-pressed={radarFilter === 'none'} onClick={() => setRadarFilter('none')}>全部节点</button>
                  <button
                    type="button"
                    data-testid="graph-filter-orphans"
                    aria-pressed={radarFilter === 'orphans'}
                    onClick={() => {
                      setTopTab('canvas');
                      setFocusNodeIds(null);
                      setFocusTrail([]);
                      setRadarFilter(prev => (prev === 'orphans' ? 'none' : 'orphans'));
                    }}
                  >
                    孤立节点 ({orphanNodeIds.size})
                  </button>
                </div>
              </div>
              <div className="graph-filter-field">
                <span>节点类型</span>
                <UiSelect
                  ariaLabel="图谱内容类型"
                  value={filterKind}
                  onValueChange={val => { setFilterKind(val); setSelected(null); setSelectedIds(new Set()); }}
                  options={[
                    { value: 'all', label: '全部类型' },
                    ...Object.entries(kinds).map(([k, v]) => ({ value: k, label: v })),
                  ]}
                />
              </div>
              <div className="graph-pending-row"><span>显示底层文档/资料</span><UiSwitch ariaLabel="显示底层文档" checked={showSources} onCheckedChange={setShowSources} /></div>
              <div className="graph-pending-row"><span>显示待核对关系 (虚线)</span><UiSwitch ariaLabel="显示待核对关系" checked={showPending} onCheckedChange={setShowPending} /></div>
            </UiPopover>
          </div>
        )}

        <div className="graph-heading-drag" data-tauri-drag-region aria-hidden="true" />
        <div className="graph-tools">
          {connected && !isPeople && (
            <>
              <button
                type="button"
                className="graph-kb-btn is-accent"
                data-testid="graph-deep-weave-btn"
                aria-label="AI 深度梳理"
                title="启动大模型跨文档深度梳理，发现隐性依赖、工作脉络与优先行动建议"
                onClick={() => setDeepWeaveOpen(true)}
              >
                <Sparkles size={13} strokeWidth={2} aria-hidden="true" />
                <span className="graph-btn-label-full">AI 深度梳理</span>
              </button>
              <button type="button" className="graph-kb-btn is-primary" onClick={() => setCreateOpen(true)}>
                <Plus size={13} strokeWidth={2.2} aria-hidden="true" /><span>新建</span>
              </button>
              <UiPopover
                open={moreMenuOpen}
                onOpenChange={setMoreMenuOpen}
                align="end"
                side="bottom"
                sideOffset={6}
                ariaLabel="更多图谱操作"
                className="graph-overflow-popover"
                trigger={
                  <button
                    type="button"
                    className="graph-kb-btn graph-icon-btn"
                    data-testid="graph-overflow-btn"
                    aria-label="更多操作"
                    title="重复节点与本地去重、导出、撤销与重置"
                    aria-expanded={moreMenuOpen}
                  >
                    <MoreHorizontal size={15} strokeWidth={1.9} aria-hidden="true" />
                  </button>
                }
              >
                <button
                  type="button"
                  className="graph-overflow-item"
                  data-testid="graph-local-dedup-btn"
                  onClick={() => { setMoreMenuOpen(false); setCurateOpen(true); }}
                >
                  <Layers size={13} strokeWidth={1.9} aria-hidden="true" />
                  <span>重复节点与本地去重</span>
                  {curateBadgeCount > 0 && (
                    <span className="graph-kb-badge-dot" title={curateBadgeTitle}>
                      {curateBadgeCount}
                    </span>
                  )}
                </button>
                <div className="graph-overflow-sep" role="separator" />
                <button
                  type="button"
                  className="graph-overflow-item"
                  onClick={() => { setMoreMenuOpen(false); setExportOpen(true); }}
                >
                  <Download size={13} strokeWidth={1.9} aria-hidden="true" />
                  <span>导出知识</span>
                </button>
                <div className="graph-overflow-sep" role="separator" />
                <button
                  type="button"
                  className="graph-overflow-item"
                  title={formatUndoTooltip(undoState)}
                  disabled={undoBusy || !undoState?.can_undo}
                  onClick={() => { setMoreMenuOpen(false); void handleUndo(); }}
                >
                  <Undo2 size={13} strokeWidth={1.9} aria-hidden="true" />
                  <span>撤销</span>
                  <kbd>Ctrl+Z</kbd>
                </button>
                <button
                  type="button"
                  className="graph-overflow-item"
                  title={formatRedoTooltip(undoState)}
                  disabled={undoBusy || !undoState?.can_redo}
                  onClick={() => { setMoreMenuOpen(false); void handleRedo(); }}
                >
                  <Redo2 size={13} strokeWidth={1.9} aria-hidden="true" />
                  <span>重做</span>
                  <kbd>Ctrl+Y</kbd>
                </button>
                {hasPinnedOffsets && (
                  <>
                    <div className="graph-overflow-sep" role="separator" />
                    <button
                      type="button"
                      className="graph-overflow-item"
                      onClick={() => { setMoreMenuOpen(false); handleResetPositions(); }}
                    >
                      <RotateCcw size={13} strokeWidth={1.9} aria-hidden="true" />
                      <span>重置位置</span>
                    </button>
                  </>
                )}
              </UiPopover>
            </>
          )}
        </div>
      </div>

      {connected && !isPeople && !error && snapshot && totalVisibleOrAvailable > 0 && (
        <div className="graph-quick-bar" data-testid="graph-quick-bar">
          <div className="graph-kind-pills" role="group" aria-label="按节点类型快速筛选" data-testid="graph-kind-pills">
            {GRAPH_QUICK_KIND_PILLS.map(pill => {
              const count = quickKindCounts[pill.kind];
              const active = filterKind === pill.kind;
              return (
                <button
                  key={pill.kind}
                  type="button"
                  className={`graph-kind-pill${active ? ' is-active' : ''}`}
                  data-kind={pill.kind}
                  data-testid={`graph-kind-pill-${pill.kind}`}
                  aria-pressed={active}
                  onClick={() => {
                    setFilterKind(pill.kind);
                    setSelected(null);
                    setSelectedIds(new Set());
                  }}
                >
                  {pill.kind !== 'all' && <span className="graph-kind-pill-dot" aria-hidden="true" />}
                  <span>{pill.label}</span>
                  <small>{count}</small>
                </button>
              );
            })}
          </div>
          <div className="graph-quick-bar-right">
            <button
              type="button"
              className="graph-cockpit-toggle-btn"
              data-testid="graph-cockpit-toggle-btn"
              aria-pressed={cockpitOpen}
              title="展开或收起工作脉络与行动洞察面板"
              onClick={handleToggleCockpit}
            >
              <Compass size={12.5} strokeWidth={2} aria-hidden="true" />
              <span>脉络洞察</span>
              {activeInsightCount > 0 && (
                <span className="graph-cockpit-count">{activeInsightCount}</span>
              )}
            </button>
            <button
              type="button"
              className={`graph-copy-brief-btn${copiedBrief ? ' is-copied' : ''}`}
              data-testid="graph-copy-brief-btn"
              disabled={!nodes.length}
              title="将当前核心枢纽或展开子图导出为结构化中文 Markdown 简报"
              onClick={() => void handleCopySubgraphBrief()}
            >
              {copiedBrief ? <Check size={12.5} strokeWidth={2.2} aria-hidden="true" /> : <Copy size={12.5} strokeWidth={1.9} aria-hidden="true" />}
              <span>{copiedBrief ? '已复制简报' : '复制脉络简报'}</span>
            </button>
          </div>
        </div>
      )}

      {connected && !isPeople && !error && (
        <KbWeaveProgressDock
          run={weaveRun}
          cockpitOpen={cockpitOpen}
          dismissedCompletedRunId={dismissedWeaveRunId}
          onRunUpdated={next => {
            setWeaveRun(next);
            lastWeaveStatusRef.current = next?.status ?? null;
            if (next?.status === 'completed') {
              void refreshWeaveCockpit();
              triggerReload();
            }
          }}
          onDismissCompleted={runId => setDismissedWeaveRunId(runId)}
          onOpenModal={() => setDeepWeaveOpen(true)}
          onOpenModelSettings={onOpenModelSettings}
          onOpenCockpit={() => {
            openCockpitPanel();
            if (weaveRun?.run_id) setDismissedWeaveRunId(weaveRun.run_id);
          }}
        />
      )}

      {connected && !isPeople && !error && snapshot && totalVisibleOrAvailable > 0 && activeFocusSeeds && (
        <nav className="graph-trail graph-ego-trail" aria-label="核心展开探索路径" data-testid="graph-ego-trail">
          <div className="graph-ego-trail-crumbs">
            <button type="button" className="graph-trail-root" onClick={handleExitEgoExpansion}>
              核心枢纽
            </button>
            {validFocusTrail.length > 0 ? (
              validFocusTrail.map((trailId, idx) => {
                const label = kbNodeMap.get(trailId)?.label || '核心节点';
                const isLast = idx === validFocusTrail.length - 1;
                return (
                  <span key={trailId} className="graph-ego-trail-seg">
                    <span className="graph-ego-trail-sep" aria-hidden="true">›</span>
                    {isLast ? (
                      <span className="graph-trail-current" aria-current="location" title={label}>
                        {label}
                      </span>
                    ) : (
                      <button type="button" className="graph-trail-step" title={label} onClick={() => handleExpandFromNode(trailId)}>
                        {label}
                      </button>
                    )}
                  </span>
                );
              })
            ) : (
              <span className="graph-ego-trail-seg">
                <span className="graph-ego-trail-sep" aria-hidden="true">›</span>
                <span className="graph-trail-current" aria-current="location">
                  已展开 {activeFocusSeeds.length} 个核心节点的关联子图
                </span>
              </span>
            )}
          </div>
          <div className="graph-ego-trail-actions">
            <span className="graph-hop-toggle" role="group" aria-label="邻域跳数深度">
              <button
                type="button"
                className="graph-ego-hop-btn"
                aria-pressed={focusHops === 1}
                data-testid="graph-hop-1"
                onClick={() => setFocusHops(1)}
              >
                1 跳
              </button>
              <button
                type="button"
                className="graph-ego-hop-btn"
                aria-pressed={focusHops === 2}
                data-testid="graph-hop-2"
                onClick={() => setFocusHops(2)}
              >
                2 跳
              </button>
            </span>
            <button
              type="button"
              className="graph-ego-back-btn"
              data-testid="graph-back-core-hubs"
              onClick={handleExitEgoExpansion}
            >
              返回核心枢纽
            </button>
          </div>
        </nav>
      )}

      {!connected ? (
        <div className="graph-empty">
          <div className="graph-empty-card">
            <div className="graph-empty-icon" aria-hidden="true"><Share2 size={24} strokeWidth={1.6} /></div>
            <h2>开启工作记忆后，构建个人与项目知识图谱</h2>
            <p className="muted">自动串联项目、人物、关键决策与文档依据，并支持 AI 深度梳理、手动整理与归档导出。</p>
            {onOpenMemorySettings && (
              <div className="reading-empty-actions">
                <button type="button" className="btn-primary empty-cta" onClick={onOpenMemorySettings}>前往开启工作记忆</button>
              </div>
            )}
          </div>
        </div>
      ) : isPeople ? (
        <PersonDirectory eventId={eventId} initialPerson={personNode ? null : personId} initialNode={personNode} initialName={personName} initialAfter={null} revision={refreshRevision + localRev} onNode={handlePeopleLocateNode} onAskPerson={onStartChatWithGraphContext ? nodeId => void handleStartChatFromNodes([nodeId]) : undefined} />
      ) : error ? (
        <p className="graph-error" role="alert">{error}</p>
      ) : !snapshot ? (
        <div className="graph-empty" data-testid="graph-loading-skeleton" role="status" aria-busy="true" aria-label="正在整理知识图谱">
          <div className="graph-skeleton-stage" aria-hidden="true">
            <span className="graph-sk-edge is-e1" />
            <span className="graph-sk-edge is-e2" />
            <span className="graph-sk-edge is-e3" />
            <span className="graph-sk-node is-hub" />
            <span className="graph-sk-node is-sat-1" />
            <span className="graph-sk-node is-sat-2" />
            <span className="graph-sk-node is-sat-3" />
          </div>
          <p className="graph-loading-label">正在整理你的知识网络…</p>
        </div>
      ) : totalVisibleOrAvailable === 0 ? (
        <div className="graph-empty">
          <div className="graph-empty-card" data-testid="graph-empty-hero">
            <div className="graph-empty-icon" aria-hidden="true"><Share2 size={24} strokeWidth={1.6} /></div>
            <h2>暂无知识图谱记录</h2>
            <p className="muted">直接导入项目文件夹、开启日常语音/窗口沉淀，或先手动建立第一个项目与人物节点。</p>
            <div className="graph-empty-steps" aria-label="快速上手方式">
              <span>1. 只读导入本地资料夹</span>
              <span>2. 语音与窗口自动串联脉络</span>
              <span>3. 手动补充核心项目与人物</span>
            </div>
            <div className="reading-empty-actions">
              <button type="button" className="btn-primary empty-cta" onClick={() => setCreateOpen(true)}>
                <Plus size={14} strokeWidth={2} aria-hidden="true" /><span>新建第一个节点</span>
              </button>
              {(onStartFolderImport || onOpenMemorySettings) && (
                <button type="button" className="btn-secondary" onClick={onStartFolderImport ?? onOpenMemorySettings}>
                  <FolderPlus size={14} strokeWidth={1.8} aria-hidden="true" /><span>导入本地资料</span>
                </button>
              )}
            </div>
          </div>
        </div>
      ) : !nodes.length ? (
        <div className="graph-empty">
          <div className="graph-empty-card">
            <div className="graph-empty-icon" aria-hidden="true"><Search size={22} strokeWidth={1.6} /></div>
            <h2>{archiveMode === 'archived' ? '暂无已归档节点' : '当前筛选下暂无匹配节点'}</h2>
            <p className="muted">{archiveMode === 'archived' ? '已归档的历史项目与节点将集中保存在这里，可随时恢复。' : '可切换为「活跃 / 全部」或清空关键词与类型筛选。'}</p>
            <div className="reading-empty-actions">
              <button type="button" className="btn-secondary" onClick={() => { setFilterKind('all'); setRadarFilter('none'); setShowPending(true); setShowSources(true); setNodeQuery(''); setArchiveMode('active'); setFocusNodeIds(null); setFocusTrail([]); setFocusHops(1); setCollapsedProjectIds(new Set()); setActivePath(null); setSessionPinnedNodeIds(new Set()); }}>
                重置筛选
              </button>
            </div>
          </div>
        </div>
      ) : (
        <div
          className="graph-workspace"
          data-dual-drawers={cockpitOpen && Boolean(chosenKbNode) ? 'true' : undefined}
          onClickCapture={ev => {
            const target = ev.target as HTMLElement | null;
            if (!target?.closest('.graph-detail-drawer')) return;
            const prev = lastCanvasNodeClickRef.current;
            if (isSecondClickOfDoubleClick(prev, { clientX: ev.clientX, clientY: ev.clientY, at: Date.now() })) {
              ev.preventDefault();
              ev.stopPropagation();
              lastCanvasNodeClickRef.current = null;
              handleExpandFromNode(prev!.nodeId);
            }
          }}
        >
          <WorkstreamInsightsCockpit
            open={cockpitOpen}
            loading={cockpitLoading}
            insights={weaveInsights}
            workstreams={workstreams}
            resolvingId={resolvingInsightId}
            onClose={() => setCockpitOpen(false)}
            onRefresh={() => void refreshWeaveCockpit()}
            onOpenDeepWeave={() => setDeepWeaveOpen(true)}
            onFocusNodeIds={(nodeIds, label) => {
              const valid = nodeIds.filter(id => kbNodeMap.has(id));
              if (!valid.length) {
                toast.info(`「${label}」暂无可定位的活跃图谱节点`);
                return;
              }
              setTopTab('canvas');
              setFilterKind('all');
              setRadarFilter('none');
              setFocusNodeIds(valid);
              setFocusTrail(valid.slice(0, 1));
              setSelectedIds(new Set(valid));
              setSelected(valid.length === 1 ? valid[0] : null);
              requestAnimationFrame(() => camera.current?.focusNode(valid[0]));
            }}
            onOpenEvent={onEvent}
            onAskInChat={(prompt, relatedIds) => {
              if (onAskChatPrompt) {
                onAskChatPrompt(prompt);
              } else if (relatedIds.length > 0 && onStartChatWithGraphContext) {
                void handleStartChatFromNodes(relatedIds);
              }
            }}
            onResolveInsight={(insight, status) => void handleResolveWeaveInsight(insight, status)}
          />
          <div className="graph-main-column">
            {!isList && canvasCapped.truncated && (
              <div
                className="graph-truncation-banner"
                data-testid="graph-truncation-banner"
                style={{ padding: '6px 14px 0', flexShrink: 0 }}
              >
                <InlineAlert
                  tone="info"
                  role="status"
                  message="已优先展示前 2,000 个核心节点，请通过筛选或搜索查看其余内容"
                />
              </div>
            )}
            {!isList && layoutError && (
              <div
                className="graph-layout-error-banner"
                data-testid="graph-layout-error-banner"
                style={{ padding: '6px 14px 0', flexShrink: 0 }}
              >
                <InlineAlert
                  tone="warning"
                  role="status"
                  message="当前图谱布局计算遇到异常，已自动切换为安全状态，可切换节点列表查看全部内容。"
                  actionLabel="切换节点列表"
                  onAction={() => switchTab('list')}
                />
              </div>
            )}
            <GraphSurface
              nodes={nodes}
              edges={aggregatedEdges}
              layout={layout}
              layoutMode={layoutMode}
              layoutComputing={layoutComputing}
              scopeKey={graphScopeKey}
              fontSizePx={fontSizePx}
              zoom={zoom}
              center={center}
              selected={selected}
              selectedIds={selectedIds}
              toolMode={toolMode}
              onToolModeChange={setToolMode}
              statusSummary={compactCountSummary}
              showClusterHulls={effectiveClusterHulls}
              pinnedOffsets={pinnedOffsets}
              kbNodesById={kbNodeMap}
              matchedIds={matchedIds}
              archivedIds={archivedIds}
              totalRelationCounts={totalRelationCounts}
              onSelect={handleSelectNode}
              onSelectionChange={handleSelectionChange}
              onCommitNodeDrag={handleCommitNodeDrag}
              onOpenContextMenu={setContextMenu}
              onFocusCenter={handleFocusNode}
              onNodeCanvasClick={handleNodeCanvasClick}
              list={isList}
              colors={colors}
              camera={camera}
              onZoom={setZoom}
              onCanvasError={() => setTopTab('list')}
              sourceCounts={simplified.sourceCounts}
              projectLabels={projectLabelByNode}
              collapsedProjectIds={collapsedProjectIds}
              collapsedCounts={collapsed.collapsedCounts}
              collapsibleCounts={collapsed.collapsibleCounts}
              onToggleClusterCollapse={handleToggleClusterCollapse}
              activePath={activePath}
              onClearPath={() => setActivePath(null)}
              drawerOpen={Boolean(chosenKbNode)}
              onAspectChange={setCanvasAspect}
              onExpandSources={() => { setExpandAllSources(true); setShowSources(true); }}
              onMarqueeActiveChange={setMarqueeActive}
            />

            {(() => {
              const barMode = resolveGraphFloatingBarMode({
                isList,
                selectedCount: selectedIds.size,
                hasChosenNode: Boolean(chosenKbNode),
                marqueeActive,
              });
              const hasFloatingBar = barMode !== 'none';
              return (
                <>
                  {barMode === 'single' && chosenKbNode && (
                    <GraphSingleNodeBar
                      node={chosenKbNode}
                      busy={batchActionBusy}
                      isActiveEgoRoot={Boolean(primaryFocusId && primaryFocusId === chosenKbNode.id)}
                      onFlyTo={() => camera.current?.focusNode(chosenKbNode.id)}
                      onExpandEgo={() => handleFocusNode(chosenKbNode)}
                      onStartChat={() => void handleStartChatFromNodes([chosenKbNode.id])}
                      onQuickEdit={() => setInspectorEditNonce(n => n + 1)}
                      onClear={() => { setSelectedIds(new Set()); setSelected(null); }}
                    />
                  )}

                  {barMode === 'multi' && (
                    <GraphSelectionBar
                      count={selectedIds.size}
                      busy={batchActionBusy}
                      quickConnectOpen={quickConnectOpen}
                      pairLabels={selectedPairLabels}
                      onStartChat={() => void handleStartChatFromNodes(selectedIdList)}
                      onFindPath={() => {
                        if (selectedIdList.length === 2) handleFindShortestPath([selectedIdList[0], selectedIdList[1]]);
                      }}
                      onToggleQuickConnect={() => setQuickConnectOpen(v => !v)}
                      onQuickConnect={(rel, label) => void handleQuickConnect(rel, label)}
                      onReorganize={() => openReorganizeModal(selectedIdList, 'auto_organize')}
                      onGroupProject={() => openReorganizeModal(selectedIdList, 'group_project')}
                      onFocusSubgraph={() => handleFocusSubgraph(selectedIdList)}
                      onDelete={() => setDeleteDialogIds(selectedIdList)}
                      onClear={() => { setSelectedIds(new Set()); setSelected(null); setQuickConnectOpen(false); }}
                    />
                  )}

                  {(collapsedProjectIds.size > 0 || simplified.hiddenSourceCount > 0 || (expandAllSources && !showSources && !activeFocusSeeds)) && (
                    <div
                      className={`graph-focus-controls${isList ? ' is-inline' : ''}${hasFloatingBar ? ' has-selection-bar' : ''}`}
                      role="group"
                      aria-label="邻域与资料展开"
                    >
                      {collapsedProjectIds.size > 0 && (
                        <button type="button" onClick={() => setCollapsedProjectIds(new Set())}>
                          展开已折叠项目 ({collapsedProjectIds.size})
                        </button>
                      )}
                      {simplified.hiddenSourceCount > 0 && (
                        <button type="button" onClick={() => { setExpandAllSources(true); setShowSources(true); }}>
                          展开更多资料 (+{simplified.hiddenSourceCount})
                        </button>
                      )}
                      {expandAllSources && !showSources && !activeFocusSeeds && (
                        <button type="button" onClick={() => setExpandAllSources(false)}>收起底层资料</button>
                      )}
                    </div>
                  )}
                </>
              );
            })()}
          </div>

          {chosenKbNode && (
            <GraphInspectorDrawer
              node={chosenKbNode}
              allNodes={kbNodes}
              allEdges={kbEdges}
              epochKey={`${refreshRevision}:${localRev}`}
              isActiveEgoRoot={Boolean(primaryFocusId && primaryFocusId === chosenKbNode.id)}
              externalEditNonce={inspectorEditNonce}
              onClose={() => { setSelected(null); setSelectedIds(new Set()); }}
              onFocusNode={handleFocusNode}
              onSelectPeer={peerId => {
                setSelected(peerId);
                setSelectedIds(new Set([peerId]));
                requestAnimationFrame(() => camera.current?.focusNode(peerId));
              }}
              onOpenPeople={openPeopleFor}
              onEvent={onEvent}
              onObservation={onObservation}
              onMutated={triggerReload}
            />
          )}
        </div>
      )}

      <GraphContextMenu
        menu={contextMenu}
        hasPinnedOffsets={hasPinnedOffsets}
        canImportFolder={Boolean(onStartFolderImport)}
        onClose={() => setContextMenu(null)}
        onStartChat={ids => void handleStartChatFromNodes(ids)}
        onFindPath={pair => handleFindShortestPath(pair)}
        onQuickConnectPair={pair => {
          setSelectedIds(new Set(pair));
          setSelected(null);
          setQuickConnectOpen(true);
        }}
        onReorganize={ids => openReorganizeModal(ids, 'auto_organize')}
        onGroupProject={ids => openReorganizeModal(ids, 'group_project')}
        onFocusSubgraph={handleFocusSubgraph}
        onExportMarkdown={ids => void handleExportMarkdownSelection(ids)}
        onArchive={ids => void handleArchiveSelection(ids)}
        onDelete={ids => setDeleteDialogIds(ids)}
        onCreateNode={() => setCreateOpen(true)}
        onSelectAll={handleSelectAll}
        onFitCanvas={() => camera.current?.fit()}
        onResetPositions={handleResetPositions}
        onExportPng={() => void handleExportCanvasPng()}
        onStartFolderImport={onStartFolderImport}
      />

      <KbNodeModal
        open={createOpen}
        projects={projects}
        onClose={() => setCreateOpen(false)}
        onCreated={created => {
          setSessionPinnedNodeIds(prev => {
            const next = new Set(prev);
            next.add(created.id);
            return next;
          });
          pendingFocusNodeIdRef.current = created.id;
          pendingCreatedToastRef.current = activeFocusSeeds?.length
            ? { id: created.id, label: created.label, projectId: created.project_id ?? null }
            : null;
          triggerReload();
          setTopTab(prev => (prev === 'people' ? 'canvas' : prev));
          setSelected(created.id);
          setSelectedIds(new Set([created.id]));
        }}
      />
      <KbCurateModal
        open={curateOpen}
        groomSnapshot={groomSnapshot}
        onGroomSnapshotChange={setGroomSnapshot}
        onClose={() => setCurateOpen(false)}
        onApplied={triggerReload}
      />
      <KbDeepWeaveModal
        open={deepWeaveOpen}
        activeRun={weaveRun}
        onClose={() => setDeepWeaveOpen(false)}
        onRunUpdated={next => {
          setWeaveRun(next);
          lastWeaveStatusRef.current = next?.status ?? null;
          if (next?.status === 'completed') {
            void refreshWeaveCockpit();
            triggerReload();
          }
        }}
        onOpenLocalCurate={() => setCurateOpen(true)}
        onOpenModelSettings={onOpenModelSettings}
        onOpenInsights={openCockpitPanel}
      />
      <KbExportModal
        open={exportOpen}
        projects={projects}
        visualExportData={visualExportData}
        onClose={() => setExportOpen(false)}
        onImported={triggerReload}
      />

      <GraphReorganizeModal
        open={reorgModal.open}
        initialMode={reorgModal.mode}
        selectedNodes={reorgNodes}
        projects={projects}
        onClose={() => setReorgModal(prev => ({ ...prev, open: false }))}
        onCompleted={triggerReload}
      />

      <GraphBatchDeleteDialog
        open={Boolean(deleteDialogIds?.length)}
        nodes={deleteNodes}
        onClose={() => setDeleteDialogIds(null)}
        onDeleted={() => {
          setSelectedIds(new Set());
          setSelected(null);
          triggerReload();
        }}
      />
    </section>
  );
}
