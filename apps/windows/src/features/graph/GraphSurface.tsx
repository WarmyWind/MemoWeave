import {
  BoxSelect, CheckSquare, Circle, Clock, FileText, FolderKanban, Hand, Hash,
  HelpCircle, Image as ImageIcon, Mic, Scale, Sparkles, StickyNote, User,
} from 'lucide-react';
import {
  useCallback, useEffect, useMemo, useRef, useState,
  type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject,
} from 'react';
import type { GraphNode, KbGraphNode } from '../../bridge';
import { UiPopover } from '../../components/ui/Popover';
import { VIRTUAL_LIST_THRESHOLD, VirtualList } from '../../components/VirtualList';
import { splitSourcePath } from '../../lib/formatPath';
import type { AppearanceTokens } from '../appearance/appearance';
import { routeCurvedEdge, type Rect } from './edgeGeometry';
import { computeClusterHulls } from './graphClusterHulls';
import { computeDrawerResizeCameraShift, shouldRefitOnViewportResize } from './graphEdgeCaseHelpers';
import {
  cameraNearlyEqual,
  computeFocusNodePose,
  interpolateCameraPose,
  isWorldPointComfortablyVisible,
  type GraphCameraPose,
} from './graphCameraSpring';
import { GRAPH_DRAWER_DBLCLICK_DEFER_MS, isClickInsideDrawerOverlapZone } from './graphCoreHubHelpers';
import type { GraphContextMenuState } from './GraphContextMenu';
import { GraphMinimap } from './GraphMinimap';
import { canonicalEdgeKey, type ShortestGraphPath } from './graphPathFinder';
import {
  computeGraphLod,
  cullGraphViewport,
  routeFastEdgePath,
  screenToWorldViewport,
  shouldShowAutoFocusBadge,
} from './graphPerf';
import {
  applyPinnedOffsets,
  findNodesInWorldRect,
  mergeMarqueeSelection,
  normalizeRect,
  screenRectToWorldRect,
  toggleNodeSelection,
  type PinnedOffsetsMap,
  type ScreenRect,
} from './graphSelectionHelpers';
import { kindVisual, LEGEND_KINDS, stripDatePrefix } from './kbTaxonomy';
import { isEditableShortcutTarget } from './kbVaultUndoHelpers';
import { GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, type GraphLayout, type GraphLayoutMode } from './layout';
import { nextGraphNode } from './navigation';
import { graphAvailability, graphKinds, isPendingGraphNode } from './presentation';
import type { AggregatedEdge } from './transform';

export const minGraphZoom = 0.32;
export const maxGraphZoom = 2.2;

export function computeGraphCardFontScale(fontSizePx = 14): number {
  const safePx = Number.isFinite(fontSizePx) ? fontSizePx : 14;
  return Math.max(0.95, Math.min(1.24, 1 + ((safePx - 14) / 14) * 0.55));
}

export type GraphToolMode = 'select' | 'pan';

export interface GraphCamera {
  zoomBy: (amount: number) => void;
  reset: () => void;
  fit: () => void;
  focusNode: (nodeId: string, opts?: { minScale?: number; onlyIfOffscreen?: boolean }) => void;
}

export type GroupCardMeta = {
  kind: string;
  count: number;
  events: number;
  people: number;
  sources: number;
};

type Props = {
  nodes: GraphNode[];
  edges: AggregatedEdge[];
  layout: GraphLayout;
  layoutMode: GraphLayoutMode;
  layoutComputing?: boolean;
  scopeKey?: string;
  center: string | undefined;
  selected: string | null;
  selectedIds?: ReadonlySet<string>;
  toolMode?: GraphToolMode;
  onToolModeChange?: (mode: GraphToolMode) => void;
  statusSummary?: string;
  showClusterHulls?: boolean;
  pinnedOffsets?: PinnedOffsetsMap;
  kbNodesById?: ReadonlyMap<string, KbGraphNode>;
  matchedIds?: ReadonlySet<string>;
  archivedIds?: ReadonlySet<string>;
  totalRelationCounts?: ReadonlyMap<string, number>;
  list: boolean;
  colors: AppearanceTokens;
  fontSizePx?: number;
  camera: RefObject<GraphCamera | null>;
  zoom: number;
  onZoom: (zoom: number) => void;
  onSelect: (node: GraphNode) => void;
  onSelectionChange?: (nextIds: Set<string>, primaryId?: string | null) => void;
  onCommitNodeDrag?: (movingIds: string[], deltaWorldX: number, deltaWorldY: number) => void;
  onOpenContextMenu?: (menu: GraphContextMenuState) => void;
  onFocusCenter?: (node: GraphNode) => void;
  onNodeCanvasClick?: (info: { node: GraphNode; clientX: number; clientY: number; at: number }) => void;
  onCanvasError: () => void;
  groups?: ReadonlyMap<string, GroupCardMeta>;
  sourceCounts?: ReadonlyMap<string, number>;
  projectLabels?: ReadonlyMap<string, string>;
  collapsedProjectIds?: ReadonlySet<string>;
  collapsedCounts?: ReadonlyMap<string, number>;
  collapsibleCounts?: ReadonlyMap<string, number>;
  onToggleClusterCollapse?: (projectId: string) => void;
  activePath?: ShortestGraphPath | null;
  onClearPath?: () => void;
  drawerOpen?: boolean;
  onAspectChange?: (aspect: number) => void;
  onExpandSources?: (nodeId: string) => void;
  onMarqueeActiveChange?: (active: boolean) => void;
};

export function kindGlyph(kind: string, size = 12): ReactNode {
  const p = { size, strokeWidth: 1.9, 'aria-hidden': true as const, style: { display: 'inline-block', verticalAlign: '-1.5px' } };
  switch (kind) {
    case 'project': return <FolderKanban {...p} />;
    case 'person': return <User {...p} />;
    case 'topic': return <Hash {...p} />;
    case 'decision': return <Scale {...p} />;
    case 'note': return <StickyNote {...p} />;
    case 'task': return <CheckSquare {...p} />;
    case 'fact': return <Sparkles {...p} />;
    case 'event':
    case 'observation': return <Clock {...p} />;
    case 'audio':
    case 'transcript': return <Mic {...p} />;
    case 'image': return <ImageIcon {...p} />;
    case 'document':
    case 'source': return <FileText {...p} />;
    default: return <Circle {...p} />;
  }
}

const EMPTY_SET: ReadonlySet<string> = new Set();
const EMPTY_PINS: PinnedOffsetsMap = {};

/**
 * Builds a stable structural camera-fit digest decoupled from raw `nodes` array identity.
 * Periodic 15s polling returning the exact same node set produces the identical key so the
 * user's zoomed/panned camera is NEVER yanked back to fit-all, while layout-mode switches,
 * Ego-center switches, scope changes, and real node-set changes trigger auto-fit cleanly.
 */
export function buildGraphStructuralFitKey(
  layoutMode: GraphLayoutMode,
  center: string | undefined,
  nodes: readonly { id: string }[],
  scopeKey = '',
): string {
  const sortedIds = nodes.map(n => n.id).sort();
  let h = 2166136261;
  for (const id of sortedIds) {
    for (let i = 0; i < id.length; i += 1) {
      h ^= id.charCodeAt(i);
      h = Math.imul(h, 16777619);
    }
    h ^= 0x1f;
    h = Math.imul(h, 16777619);
  }
  return `${layoutMode}:${center ?? ''}:${scopeKey}:${sortedIds.length}:${h >>> 0}`;
}

export function GraphSurface({
  nodes,
  edges,
  layout,
  layoutMode,
  layoutComputing = false,
  scopeKey = '',
  center,
  selected,
  selectedIds: externalSelectedIds,
  toolMode = 'select',
  onToolModeChange,
  statusSummary,
  showClusterHulls = false,
  pinnedOffsets = EMPTY_PINS,
  kbNodesById,
  matchedIds,
  archivedIds,
  totalRelationCounts,
  list,
  colors,
  fontSizePx = 14,
  camera,
  zoom,
  onZoom,
  onSelect,
  onSelectionChange,
  onCommitNodeDrag,
  onOpenContextMenu,
  onFocusCenter,
  onNodeCanvasClick,
  groups,
  sourceCounts,
  projectLabels,
  collapsedProjectIds,
  collapsedCounts,
  collapsibleCounts,
  onToggleClusterCollapse,
  activePath = null,
  onClearPath,
  drawerOpen = false,
  onAspectChange,
  onExpandSources,
  onMarqueeActiveChange,
}: Props) {
  const selectedIds = externalSelectedIds ?? (selected ? new Set([selected]) : EMPTY_SET);
  const [active, setActive] = useState<string | null>(null);
  const [hovered, setHovered] = useState<string | null>(null);
  const [hoveredEdgeId, setHoveredEdgeId] = useState<string | null>(null);
  const [cam, setCam] = useState<{ scale: number; tx: number; ty: number }>({ scale: 1, tx: 0, ty: 0 });
  const [viewportSize, setViewportSize] = useState<{ w: number; h: number }>({ w: 960, h: 640 });
  const [panning, setPanning] = useState(false);
  const [spacePressed, setSpacePressed] = useState(false);
  const [marqueeRect, setMarqueeRect] = useState<ScreenRect | null>(null);
  const [marqueePreviewIds, setMarqueePreviewIds] = useState<Set<string>>(() => new Set());
  const [liveDrag, setLiveDrag] = useState<{ ids: Set<string>; dx: number; dy: number } | null>(null);
  const [helpOpen, setHelpOpen] = useState(false);
  const [layoutGliding, setLayoutGliding] = useState(false);
  const camAnimFrameRef = useRef<number | null>(null);
  const hasFittedOnceRef = useRef(false);

  const elements = useRef(new Map<string, HTMLButtonElement>());
  const viewport = useRef<HTMLDivElement>(null);
  const panStart = useRef<{ x: number; y: number; tx: number; ty: number } | null>(null);
  const marqueeStart = useRef<{ x: number; y: number; additive: boolean; moved: boolean } | null>(null);
  const nodeDragRef = useRef<{
    nodeId: string;
    movingIds: string[];
    startX: number;
    startY: number;
    moved: boolean;
    dxWorld: number;
    dyWorld: number;
  } | null>(null);
  const suppressClickUntilRef = useRef(0);
  const pendingDrawerOpenRef = useRef<{ nodeId: string; timer: number } | null>(null);
  const cancelPendingDrawerOpen = useCallback(() => {
    if (pendingDrawerOpenRef.current) {
      window.clearTimeout(pendingDrawerOpenRef.current.timer);
      pendingDrawerOpenRef.current = null;
    }
  }, []);
  useEffect(() => () => cancelPendingDrawerOpen(), [cancelPendingDrawerOpen]);
  useEffect(() => {
    if (list || drawerOpen) cancelPendingDrawerOpen();
  }, [list, drawerOpen, cancelPendingDrawerOpen]);
  const camRef = useRef(cam);
  camRef.current = cam;
  const onAspectChangeRef = useRef(onAspectChange);
  onAspectChangeRef.current = onAspectChange;
  const onMarqueeActiveChangeRef = useRef(onMarqueeActiveChange);
  onMarqueeActiveChangeRef.current = onMarqueeActiveChange;
  const prevViewportRef = useRef<{ w: number; h: number }>({ w: 0, h: 0 });
  const lastFittedViewportRef = useRef<{ w: number; h: number }>({ w: 0, h: 0 });
  const userZoomPanLockedRef = useRef(false);
  const resizeRefitTimerRef = useRef<number | null>(null);
  const selectedIdsRef = useRef(selectedIds);
  selectedIdsRef.current = selectedIds;

  const clearResizeRefitTimer = useCallback(() => {
    if (resizeRefitTimerRef.current !== null) {
      window.clearTimeout(resizeRefitTimerRef.current);
      resizeRefitTimerRef.current = null;
    }
  }, []);

  const effectivePositions = useMemo(
    () => applyPinnedOffsets(layout.positions, pinnedOffsets, liveDrag),
    [layout.positions, pinnedOffsets, liveDrag],
  );
  const effectivePositionsRef = useRef(effectivePositions);
  effectivePositionsRef.current = effectivePositions;

  const effectiveLayout = useMemo(
    () => ({ ...layout, positions: effectivePositions }),
    [layout, effectivePositions],
  );

  const cancelCameraAnimation = useCallback(() => {
    if (camAnimFrameRef.current !== null) {
      window.cancelAnimationFrame(camAnimFrameRef.current);
      camAnimFrameRef.current = null;
    }
  }, []);

  useEffect(() => () => cancelCameraAnimation(), [cancelCameraAnimation]);

  const setCameraState = useCallback((next: GraphCameraPose) => {
    cancelCameraAnimation();
    camRef.current = next;
    setCam(next);
    onZoom(next.scale);
  }, [onZoom, cancelCameraAnimation]);

  const animateCameraTo = useCallback((target: GraphCameraPose, durationMs = 260) => {
    cancelCameraAnimation();
    const start = camRef.current;
    const reduced = typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (reduced || durationMs <= 0 || cameraNearlyEqual(start, target)) {
      camRef.current = target;
      setCam(target);
      onZoom(target.scale);
      return;
    }
    const t0 = performance.now();
    const step = (now: number) => {
      const progress = Math.min(1, (now - t0) / durationMs);
      const pose = interpolateCameraPose(start, target, progress);
      camRef.current = pose;
      setCam(pose);
      if (progress < 1) {
        camAnimFrameRef.current = window.requestAnimationFrame(step);
      } else {
        camAnimFrameRef.current = null;
        onZoom(target.scale);
      }
    };
    camAnimFrameRef.current = window.requestAnimationFrame(step);
  }, [onZoom, cancelCameraAnimation]);

  const computeFit = useCallback((w: number, h: number, maxCap = 1.05) => {
    if (!nodes.length || w <= 0 || h <= 0) return { scale: 1, tx: w / 2, ty: h / 2 };
    let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
    for (const n of nodes) {
      const p = effectivePositionsRef.current.get(n.id) ?? layout.positions.get(n.id);
      const b = layout.sizes.get(n.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
      if (!p) continue;
      minX = Math.min(minX, p.x - b.width / 2);
      maxX = Math.max(maxX, p.x + b.width / 2);
      minY = Math.min(minY, p.y - b.height / 2);
      maxY = Math.max(maxY, p.y + b.height / 2);
    }
    if (!Number.isFinite(minX)) return { scale: 1, tx: w / 2, ty: h / 2 };
    const padX = 56;
    const padTop = layoutMode === 'flow' || layoutMode === 'hierarchy' ? 58 : 42;
    const padBottom = 72;
    const availW = Math.max(120, w - padX * 2);
    const availH = Math.max(120, h - padTop - padBottom);
    const spanW = Math.max(1, maxX - minX);
    const spanH = Math.max(1, maxY - minY);
    const rawScale = Math.min(availW / spanW, availH / spanH);
    const scale = Math.max(minGraphZoom, Math.min(maxCap, rawScale));
    const cx = (minX + maxX) / 2;
    const cy = (minY + maxY) / 2;
    const tx = w / 2 - cx * scale;
    const ty = padTop + availH / 2 - cy * scale;
    return { scale, tx, ty };
  }, [nodes, layout, layoutMode]);

  // Track Spacebar for temporary hand-panning even in Select mode
  useEffect(() => {
    if (list) return;
    const onKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.code === 'Space' && !e.repeat && !isEditableShortcutTarget(e.target)) {
        setSpacePressed(true);
      }
    };
    const onKeyUp = (e: globalThis.KeyboardEvent) => {
      if (e.code === 'Space') setSpacePressed(false);
    };
    const onBlur = () => setSpacePressed(false);
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
      window.removeEventListener('blur', onBlur);
    };
  }, [list]);

  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const measure = () => {
      const w = el.clientWidth;
      const h = el.clientHeight;
      if (w > 0 && h > 0) {
        const prev = prevViewportRef.current;
        if (hasFittedOnceRef.current && prev.w > 0 && (prev.w !== w || prev.h !== h)) {
          const { dx, dy } = computeDrawerResizeCameraShift(prev.w, w, prev.h, h);
          if (dx !== 0 || dy !== 0) {
            const shifted = {
              scale: camRef.current.scale,
              tx: camRef.current.tx + dx,
              ty: camRef.current.ty + dy,
            };
            camRef.current = shifted;
            setCam(shifted);
          }
        }
        prevViewportRef.current = { w, h };
        setViewportSize(cur => (cur.w === w && cur.h === h ? cur : { w, h }));
        if (!list) {
          const bucketed = Math.round((w / h) * 8) / 8;
          onAspectChangeRef.current?.(Math.max(1.1, Math.min(2.2, bucketed)));
          if (
            hasFittedOnceRef.current &&
            nodeCountRef.current > 0 &&
            shouldRefitOnViewportResize(lastFittedViewportRef.current, { w, h }, userZoomPanLockedRef.current)
          ) {
            clearResizeRefitTimer();
            resizeRefitTimerRef.current = window.setTimeout(() => {
              resizeRefitTimerRef.current = null;
              const curW = viewport.current?.clientWidth || w;
              const curH = viewport.current?.clientHeight || h;
              if (
                curW <= 0 ||
                curH <= 0 ||
                !nodeCountRef.current ||
                !shouldRefitOnViewportResize(
                  lastFittedViewportRef.current,
                  { w: curW, h: curH },
                  userZoomPanLockedRef.current,
                )
              ) {
                return;
              }
              lastFittedViewportRef.current = { w: curW, h: curH };
              animateCameraToRef.current(computeFitRef.current(curW, curH, 1.05), 220);
            }, 140);
          }
        }
      }
    };
    measure();
    const obs = new ResizeObserver(measure);
    obs.observe(el);
    return () => {
      obs.disconnect();
      clearResizeRefitTimer();
    };
  }, [list, clearResizeRefitTimer]);

  const computeFitRef = useRef(computeFit);
  computeFitRef.current = computeFit;
  const setCameraStateRef = useRef(setCameraState);
  setCameraStateRef.current = setCameraState;
  const animateCameraToRef = useRef(animateCameraTo);
  animateCameraToRef.current = animateCameraTo;
  const viewportSizeRef = useRef(viewportSize);
  viewportSizeRef.current = viewportSize;
  const nodeCountRef = useRef(nodes.length);
  nodeCountRef.current = nodes.length;

  const structuralFitKey = useMemo(
    () => buildGraphStructuralFitKey(layoutMode, center, nodes, scopeKey),
    [layoutMode, center, nodes, scopeKey],
  );
  const hasPositions = layout.positions.size > 0;
  const viewportMeasured = viewportSize.w > 0 && viewportSize.h > 0;
  const lastFittedKeyRef = useRef<string>('');

  useEffect(() => {
    userZoomPanLockedRef.current = false;
    clearResizeRefitTimer();
  }, [structuralFitKey, clearResizeRefitTimer]);

  useEffect(() => {
    if (list) {
      lastFittedKeyRef.current = '';
      clearResizeRefitTimer();
      return;
    }
    if (!nodeCountRef.current || layoutComputing || !hasPositions) return;
    const w = viewport.current?.clientWidth || viewportSizeRef.current.w;
    const h = viewport.current?.clientHeight || viewportSizeRef.current.h;
    if (w <= 0 || h <= 0) return;
    if (lastFittedKeyRef.current === structuralFitKey) return;
    lastFittedKeyRef.current = structuralFitKey;
    lastFittedViewportRef.current = { w, h };
    userZoomPanLockedRef.current = false;
    clearResizeRefitTimer();
    const fitted = computeFitRef.current(w, h, 1.05);
    if (!hasFittedOnceRef.current) {
      hasFittedOnceRef.current = true;
      setCameraStateRef.current(fitted);
      return;
    }
    animateCameraToRef.current(fitted, 260);
    if (nodeCountRef.current <= 200) {
      setLayoutGliding(true);
      const timer = window.setTimeout(() => setLayoutGliding(false), 300);
      return () => window.clearTimeout(timer);
    }
  }, [list, layoutComputing, hasPositions, structuralFitKey, viewportMeasured, clearResizeRefitTimer]);

  useEffect(() => {
    camera.current = {
      zoomBy: amount => {
        userZoomPanLockedRef.current = true;
        clearResizeRefitTimer();
        const cur = camRef.current;
        const nextScale = Math.max(minGraphZoom, Math.min(maxGraphZoom, cur.scale + amount));
        const cx = viewportSize.w / 2;
        const cy = viewportSize.h / 2;
        const ratio = nextScale / cur.scale;
        animateCameraTo({
          scale: nextScale,
          tx: cx - (cx - cur.tx) * ratio,
          ty: cy - (cy - cur.ty) * ratio,
        }, 200);
      },
      reset: () => {
        userZoomPanLockedRef.current = false;
        clearResizeRefitTimer();
        const w = viewport.current?.clientWidth || viewportSize.w;
        const h = viewport.current?.clientHeight || viewportSize.h;
        if (w > 0 && h > 0) lastFittedViewportRef.current = { w, h };
        const anchor = center ? (effectivePositionsRef.current.get(center) ?? layout.positions.get(center)) : undefined;
        if (anchor) {
          animateCameraTo({ scale: 1, tx: w / 2 - anchor.x, ty: h / 2 - anchor.y }, 260);
        } else {
          animateCameraTo(computeFit(w, h, 1.0), 260);
        }
      },
      fit: () => {
        userZoomPanLockedRef.current = false;
        clearResizeRefitTimer();
        const w = viewport.current?.clientWidth || viewportSize.w;
        const h = viewport.current?.clientHeight || viewportSize.h;
        if (w > 0 && h > 0) lastFittedViewportRef.current = { w, h };
        animateCameraTo(computeFit(w, h, 1.05), 260);
      },
      focusNode: (nodeId, opts) => {
        const pos = effectivePositionsRef.current.get(nodeId) ?? layout.positions.get(nodeId);
        if (!pos) return;
        const w = viewport.current?.clientWidth || viewportSize.w;
        const h = viewport.current?.clientHeight || viewportSize.h;
        if (w <= 0 || h <= 0) return;
        if (opts?.onlyIfOffscreen && isWorldPointComfortablyVisible(pos, camRef.current, w, h, 96)) {
          return;
        }
        const target = computeFocusNodePose(pos, camRef.current, w, h, {
          minScale: opts?.minScale ?? 0.92,
          maxScale: maxGraphZoom,
        });
        animateCameraTo(target, 250);
      },
    };
    return () => { camera.current = null; };
  }, [camera, center, layout, viewportSize.w, viewportSize.h, computeFit, animateCameraTo]);

  useEffect(() => {
    const el = viewport.current;
    if (!el || list) return;
    const handleWheel = (e: WheelEvent) => {
      e.preventDefault();
      userZoomPanLockedRef.current = true;
      clearResizeRefitTimer();
      const rect = el.getBoundingClientRect();
      const cur = camRef.current;
      const factor = e.deltaY < 0 ? 1.12 : 0.89;
      const nextScale = Math.max(minGraphZoom, Math.min(maxGraphZoom, cur.scale * factor));
      const px = e.clientX - rect.left;
      const py = e.clientY - rect.top;
      const ratio = nextScale / cur.scale;
      setCameraState({
        scale: nextScale,
        tx: px - (px - cur.tx) * ratio,
        ty: py - (py - cur.ty) * ratio,
      });
    };
    el.addEventListener('wheel', handleWheel, { passive: false });
    return () => el.removeEventListener('wheel', handleWheel);
  }, [list, setCameraState, clearResizeRefitTimer]);

  const handlePanToWorld = useCallback(
    (worldX: number, worldY: number) => {
      const cur = camRef.current;
      animateCameraTo({
        scale: cur.scale,
        tx: viewportSize.w / 2 - worldX * cur.scale,
        ty: viewportSize.h / 2 - worldY * cur.scale,
      }, 240);
    },
    [viewportSize.w, viewportSize.h, animateCameraTo],
  );

  // Canvas pointer down: Middle-mouse OR Pan mode OR Space+drag => Pan; Select mode (or Shift+drag) => Marquee Box!
  const onCanvasMouseDown = useCallback((e: React.MouseEvent<HTMLDivElement>) => {
    if (list) return;
    const target = e.target as HTMLElement;
    if (target.closest('button, .graph-minimap, .graph-selection-bar, .graph-floating-zoom, .graph-floating-legend')) {
      return;
    }
    cancelPendingDrawerOpen();
    // Middle mouse always pans
    if (e.button === 1) {
      e.preventDefault();
      panStart.current = { x: e.clientX, y: e.clientY, tx: camRef.current.tx, ty: camRef.current.ty };
      setPanning(true);
      return;
    }
    if (e.button !== 0) return;

    const shouldPan = Boolean(groups) || spacePressed || (toolMode === 'pan' && !e.shiftKey);
    if (shouldPan) {
      panStart.current = { x: e.clientX, y: e.clientY, tx: camRef.current.tx, ty: camRef.current.ty };
      setPanning(true);
      return;
    }

    const rect = viewport.current?.getBoundingClientRect();
    if (!rect) return;
    const sx = e.clientX - rect.left;
    const sy = e.clientY - rect.top;
    marqueeStart.current = {
      x: sx,
      y: sy,
      additive: e.ctrlKey || e.metaKey || e.shiftKey,
      moved: false,
    };
    setMarqueeRect({ left: sx, top: sy, right: sx, bottom: sy, width: 0, height: 0 });
    setMarqueePreviewIds(new Set());
  }, [list, groups, spacePressed, toolMode, cancelPendingDrawerOpen]);

  // Pan mousemove/mouseup
  useEffect(() => {
    if (!panning) return;
    const onMove = (e: MouseEvent) => {
      const start = panStart.current;
      if (!start) return;
      if (e.clientX !== start.x || e.clientY !== start.y) {
        userZoomPanLockedRef.current = true;
        clearResizeRefitTimer();
      }
      setCameraState({
        scale: camRef.current.scale,
        tx: start.tx + (e.clientX - start.x),
        ty: start.ty + (e.clientY - start.y),
      });
    };
    const onUp = () => {
      panStart.current = null;
      setPanning(false);
    };
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      onMarqueeActiveChangeRef.current?.(false);
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, [panning, setCameraState, clearResizeRefitTimer]);

  // Marquee selection mousemove/mouseup
  useEffect(() => {
    if (!marqueeRect) return;
    const onMove = (e: MouseEvent) => {
      const start = marqueeStart.current;
      const rect = viewport.current?.getBoundingClientRect();
      if (!start || !rect) return;
      const cx = e.clientX - rect.left;
      const cy = e.clientY - rect.top;
      const norm = normalizeRect({ x: start.x, y: start.y }, { x: cx, y: cy });
      if ((norm.width >= 4 || norm.height >= 4) && !start.moved) {
        start.moved = true;
        onMarqueeActiveChangeRef.current?.(true);
      }
      setMarqueeRect(norm);
      if (start.moved) {
        const worldRect = screenRectToWorldRect(norm, camRef.current);
        const hits = findNodesInWorldRect(nodes, effectivePositionsRef.current, layout.sizes, worldRect);
        setMarqueePreviewIds(new Set(hits));
      }
    };
    const onUp = (e: MouseEvent) => {
      const start = marqueeStart.current;
      const rect = viewport.current?.getBoundingClientRect();
      marqueeStart.current = null;
      onMarqueeActiveChangeRef.current?.(false);
      setMarqueeRect(null);
      setMarqueePreviewIds(new Set());
      if (!start || !rect || !onSelectionChange) return;
      if (start.moved) {
        const cx = e.clientX - rect.left;
        const cy = e.clientY - rect.top;
        const norm = normalizeRect({ x: start.x, y: start.y }, { x: cx, y: cy });
        const worldRect = screenRectToWorldRect(norm, camRef.current);
        const hits = findNodesInWorldRect(nodes, effectivePositionsRef.current, layout.sizes, worldRect);
        const nextSet = mergeMarqueeSelection(selectedIdsRef.current, hits, start.additive);
        const primary = nextSet.size === 1 ? [...nextSet][0] : null;
        onSelectionChange(nextSet, primary);
      } else if (!start.additive) {
        onSelectionChange(new Set(), null);
      }
    };
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      onMarqueeActiveChangeRef.current?.(false);
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, [Boolean(marqueeRect), nodes, layout.sizes, onSelectionChange]);

  const nodeDragCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => () => {
    nodeDragCleanupRef.current?.();
    nodeDragCleanupRef.current = null;
  }, []);

  // 60fps Single & Multi-Node Dragging (blocks native WebView2 HTML5 dragstart)
  const startNodePointerDown = useCallback((e: React.MouseEvent, node: GraphNode) => {
    if (list || groups || e.button !== 0 || spacePressed) return;
    e.preventDefault();
    e.stopPropagation();
    if (pendingDrawerOpenRef.current && pendingDrawerOpenRef.current.nodeId !== node.id) {
      cancelPendingDrawerOpen();
    }
    nodeDragCleanupRef.current?.();
    const curSel = selectedIdsRef.current;
    const movingIds = curSel.has(node.id) && curSel.size > 1 ? [...curSel] : [node.id];
    nodeDragRef.current = {
      nodeId: node.id,
      movingIds,
      startX: e.clientX,
      startY: e.clientY,
      moved: false,
      dxWorld: 0,
      dyWorld: 0,
    };

    const preventDrag = (ev: DragEvent) => {
      ev.preventDefault();
    };

    const cleanup = () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', finishDrag);
      window.removeEventListener('blur', finishDrag);
      window.removeEventListener('dragstart', preventDrag);
      if (nodeDragCleanupRef.current === cleanup) nodeDragCleanupRef.current = null;
    };

    const finishDrag = () => {
      cleanup();
      const drag = nodeDragRef.current;
      nodeDragRef.current = null;
      setLiveDrag(null);
      if (drag?.moved) {
        suppressClickUntilRef.current = Date.now() + 90;
        onCommitNodeDrag?.(drag.movingIds, drag.dxWorld, drag.dyWorld);
      }
    };

    const onMove = (ev: MouseEvent) => {
      const drag = nodeDragRef.current;
      if (!drag) return;
      if ((ev.buttons & 1) === 0 && drag.moved) {
        finishDrag();
        return;
      }
      const dxScreen = ev.clientX - drag.startX;
      const dyScreen = ev.clientY - drag.startY;
      if (!drag.moved && Math.hypot(dxScreen, dyScreen) < 4) return;
      cancelPendingDrawerOpen();
      drag.moved = true;
      const invScale = 1 / Math.max(0.05, camRef.current.scale);
      drag.dxWorld = dxScreen * invScale;
      drag.dyWorld = dyScreen * invScale;
      setLiveDrag({ ids: new Set(drag.movingIds), dx: drag.dxWorld, dy: drag.dyWorld });
    };

    nodeDragCleanupRef.current = cleanup;
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', finishDrag);
    window.addEventListener('blur', finishDrag);
    window.addEventListener('dragstart', preventDrag);
  }, [list, groups, spacePressed, onCommitNodeDrag, cancelPendingDrawerOpen]);

  const pathNodeIds = useMemo(
    () => (activePath ? new Set(activePath.nodeIds) : null),
    [activePath],
  );

  // Neighborhood focus seeds: keep ALL multi-selected nodes bright even while hovering another node,
  // and illuminate both endpoints cleanly when hovering a relationship edge!
  const focusSeeds = useMemo(() => {
    if (groups || list) return new Set<string>();
    const set = new Set<string>();
    if (hoveredEdgeId) {
      const hitEdge = edges.find(e => e.id === hoveredEdgeId);
      if (hitEdge) {
        if (effectivePositions.has(hitEdge.from)) set.add(hitEdge.from);
        if (effectivePositions.has(hitEdge.to)) set.add(hitEdge.to);
      }
    }
    if (selectedIds.size > 1) {
      for (const id of selectedIds) {
        if (effectivePositions.has(id)) set.add(id);
      }
      if (hovered && effectivePositions.has(hovered)) set.add(hovered);
      return set;
    }
    if (hovered && effectivePositions.has(hovered)) {
      set.add(hovered);
      return set;
    }
    if (set.size > 0) return set;
    if (selectedIds.size > 0) {
      for (const id of selectedIds) {
        if (effectivePositions.has(id)) set.add(id);
      }
      return set;
    }
    return set;
  }, [groups, list, hovered, hoveredEdgeId, edges, selectedIds, effectivePositions]);

  const connections = useMemo(() => {
    const linked = new Set<string>();
    const counts = new Map<string, number>();
    for (const edge of edges) {
      counts.set(edge.from, (counts.get(edge.from) ?? 0) + edge.count);
      if (edge.to !== edge.from) counts.set(edge.to, (counts.get(edge.to) ?? 0) + edge.count);
      if (focusSeeds.size > 0) {
        if (focusSeeds.has(edge.from)) linked.add(edge.to);
        if (focusSeeds.has(edge.to)) linked.add(edge.from);
      }
    }
    return { linked, counts };
  }, [edges, focusSeeds]);

  const lod = useMemo(() => computeGraphLod(cam.scale, nodes.length), [cam.scale, nodes.length]);
  const isMacroZoom = !list && !groups && cam.scale < 0.55;
  const isMicroZoom = !list && !groups && cam.scale >= 1.15;

  const culled = useMemo(() => {
    if (list) {
      return {
        visibleNodes: nodes,
        visibleEdges: edges,
        visibleNodeIds: new Set<string>(),
        culledNodeCount: 0,
        culledEdgeCount: 0,
      };
    }
    const worldRect = screenToWorldViewport(cam, viewportSize.w, viewportSize.h);
    return cullGraphViewport(nodes, edges, effectiveLayout, worldRect);
  }, [list, nodes, edges, effectiveLayout, cam, viewportSize.w, viewportSize.h]);

  const clusterHulls = useMemo(() => {
    if (list || groups || !showClusterHulls) return [];
    return computeClusterHulls(nodes, edges, effectivePositions, layout.sizes, {
      kbNodesById,
      projectLabels,
      excludeContaminatedHulls: layoutMode === 'hierarchy',
    });
  }, [list, groups, showClusterHulls, nodes, edges, effectivePositions, layout.sizes, kbNodesById, projectLabels, layoutMode]);

  const obstacles = useMemo<Rect[]>(() => {
    if (list || lod.simplifyEdgeRouting || liveDrag) return [];
    const rects: Rect[] = [];
    for (const n of nodes) {
      const p = effectivePositions.get(n.id);
      const b = layout.sizes.get(n.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
      if (p) rects.push({ id: n.id, x: p.x, y: p.y, w: b.width, h: b.height });
    }
    return rects;
  }, [list, nodes, effectivePositions, layout.sizes, lod.simplifyEdgeRouting, liveDrag]);

  const routedEdgeById = useMemo(() => {
    const map = new Map<string, { edge: AggregatedEdge; d: string; labelX: number; labelY: number; labelClear: boolean }>();
    if (list) return map;
    const directional = layoutMode === 'flow' || layoutMode === 'hierarchy';
    for (const edge of edges) {
      const pFrom = effectivePositions.get(edge.from);
      const pTo = effectivePositions.get(edge.to);
      if (!pFrom || !pTo) continue;
      if (lod.simplifyEdgeRouting || liveDrag) {
        map.set(edge.id, { edge, ...routeFastEdgePath(pFrom, pTo) });
      } else {
        const bFrom = layout.sizes.get(edge.from) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
        const bTo = layout.sizes.get(edge.to) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
        const routed = routeCurvedEdge(
          edge.from,
          edge.to,
          pFrom,
          bFrom,
          pTo,
          bTo,
          obstacles,
          directional,
        );
        map.set(edge.id, { edge, ...routed });
      }
    }
    return map;
  }, [list, edges, effectivePositions, layout.sizes, lod.simplifyEdgeRouting, liveDrag, obstacles, layoutMode]);

  const routedEdges = useMemo(() => {
    if (list) return [];
    const result: Array<{ edge: AggregatedEdge; d: string; labelX: number; labelY: number; labelClear: boolean }> = [];
    for (const edge of culled.visibleEdges) {
      const hit = routedEdgeById.get(edge.id);
      if (hit) result.push(hit);
    }
    return result;
  }, [list, culled.visibleEdges, routedEdgeById]);

  const visibleEdgeLabels = useMemo(() => {
    if (!lod.showEdgeLabels || liveDrag) return [];
    const placed: Array<{ x: number; y: number }> = [];
    const out: Array<{ edge: AggregatedEdge; sx: number; sy: number; isPath?: boolean }> = [];
    if (activePath) {
      for (const r of routedEdges) {
        if (
          activePath.edgeKeys.has(r.edge.id) ||
          activePath.edgeKeys.has(canonicalEdgeKey(r.edge.from, r.edge.to))
        ) {
          const sx = Math.round(r.labelX * cam.scale + cam.tx);
          const sy = Math.round(r.labelY * cam.scale + cam.ty);
          placed.push({ x: sx, y: sy });
          out.push({ edge: r.edge, sx, sy, isPath: true });
        }
      }
    }
    if (hoveredEdgeId) {
      const hit = routedEdges.find(r => r.edge.id === hoveredEdgeId);
      if (hit && !out.some(o => o.edge.id === hit.edge.id)) {
        const sx = Math.round(hit.labelX * cam.scale + cam.tx);
        const sy = Math.round(hit.labelY * cam.scale + cam.ty);
        out.push({ edge: hit.edge, sx, sy });
        placed.push({ x: sx, y: sy });
      }
    }
    if (focusSeeds.size > 0 && focusSeeds.size <= 3) {
      for (const r of routedEdges) {
        if (out.length >= 8) break;
        if (r.edge.id === hoveredEdgeId || out.some(o => o.edge.id === r.edge.id)) continue;
        if (!focusSeeds.has(r.edge.from) && !focusSeeds.has(r.edge.to)) continue;
        if (!r.labelClear) continue;
        const sx = Math.round(r.labelX * cam.scale + cam.tx);
        const sy = Math.round(r.labelY * cam.scale + cam.ty);
        if (placed.some(p => Math.abs(p.x - sx) < 62 && Math.abs(p.y - sy) < 26)) continue;
        placed.push({ x: sx, y: sy });
        out.push({ edge: r.edge, sx, sy });
      }
    }
    return out;
  }, [lod.showEdgeLabels, liveDrag, activePath, routedEdges, hoveredEdgeId, focusSeeds, cam.scale, cam.tx, cam.ty]);

  const ids = nodes.map(n => n.id);
  const current = active && effectivePositions.has(active)
    ? active : selected && effectivePositions.has(selected)
      ? selected : center && effectivePositions.has(center) ? center : ids[0];

  function key(event: KeyboardEvent, from?: string) {
    if (event.altKey && event.key.startsWith('Arrow')) {
      event.preventDefault();
      event.stopPropagation();
      const dx = event.key === 'ArrowLeft' ? 100 : event.key === 'ArrowRight' ? -100 : 0;
      const dy = event.key === 'ArrowUp' ? 80 : event.key === 'ArrowDown' ? -80 : 0;
      setCameraState({ ...camRef.current, tx: camRef.current.tx + dx, ty: camRef.current.ty + dy });
      return;
    }
    if (!list && !groups && event.key === 'Enter' && from && onFocusCenter) {
      const targetNode = nodes.find(n => n.id === from);
      if (targetNode) {
        event.preventDefault();
        event.stopPropagation();
        onFocusCenter(targetNode);
        return;
      }
    }
    const anchorId = from ?? current;
    if (!anchorId || !['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    event.stopPropagation();
    const next = nextGraphNode(ids, effectivePositions, anchorId, event.key, list);
    setActive(next);
    elements.current.get(next)?.focus({ preventScroll: !list });
    if (!list) {
      camera.current?.focusNode(next, { onlyIfOffscreen: true });
    }
  }

  function renderNodeCard(node: GraphNode) {
    const isMultiChosen = selectedIds.has(node.id);
    const isMarqueeHit = marqueePreviewIds.has(node.id);
    const chosen = node.id === selected || isMultiChosen;
    const pending = isPendingGraphNode(node);
    const group = groups?.get(node.id);
    const label = group?.kind ?? (graphKinds[node.kind] || '资料');
    const isFocal = !list && (layoutMode === 'ego' || layoutMode === 'focus') && node.id === center && !group;
    const isMatched = Boolean(matchedIds && matchedIds.size > 0 && matchedIds.has(node.id));
    const isArchived = Boolean(archivedIds?.has(node.id));
    const isOnActivePath = Boolean(pathNodeIds?.has(node.id));
    const isPathDimmed = !list && Boolean(pathNodeIds) && !isOnActivePath;
    const isDimmed = !list && !pathNodeIds && focusSeeds.size > 0 && !selectedIds.has(node.id) && !focusSeeds.has(node.id) && !connections.linked.has(node.id) && !isMarqueeHit;
    const isBeingDragged = Boolean(liveDrag && liveDrag.ids.has(node.id));
    const isProjectCollapsed = Boolean(collapsedProjectIds?.has(node.id));
    const collapsedChildCount = collapsedCounts?.get(node.id) ?? 0;
    const collapsibleChildCount = collapsibleCounts?.get(node.id) ?? 0;
    const showClusterToggle =
      !list &&
      !group &&
      node.kind === 'project' &&
      Boolean(onToggleClusterCollapse) &&
      (isProjectCollapsed ? collapsedChildCount > 0 : collapsibleChildCount >= 2);
    const box = layout.sizes.get(node.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
    const pos = effectivePositions.get(node.id);
    const foldedSources = sourceCounts?.get(node.id) ?? 0;
    const { folder, name: rawName } = group ? { folder: '', name: node.label } : splitSourcePath(node.label);
    const { displayName, datePrefix } = group ? { displayName: rawName, datePrefix: '' } : stripDatePrefix(rawName);
    const cleanTime = node.time_label && node.time_label !== '原始发生时间见来源' ? node.time_label : datePrefix;
    const rawParentProject = node.kind === 'project' ? '' : (projectLabels?.get(node.id) ?? '');
    const parentProject =
      rawParentProject.trim() === node.label.trim() || rawParentProject.trim() === displayName.trim()
        ? ''
        : rawParentProject;
    const rawAvail = graphAvailability(node.availability);
    const usefulAvail = rawAvail && rawAvail !== '可读取' ? rawAvail : '';
    const rawMetaSub = node.kind === 'topic'
      ? (parentProject ? `${parentProject} · 主题` : folder)
      : (cleanTime || parentProject || folder || (node.kind !== 'person' && node.kind !== 'project' && node.kind !== 'decision' && node.kind !== 'note' ? usefulAvail : ''));
    const trimmedSub = (rawMetaSub ?? '').trim();
    const metaSub =
      trimmedSub && trimmedSub !== node.label.trim() && trimmedSub !== displayName.trim()
        ? rawMetaSub
        : '';
    const relCount = totalRelationCounts?.get(node.id) ?? connections.counts.get(node.id) ?? 0;
    const isHub = !list && !group && relCount >= 5;
    const kbNode = kbNodesById?.get(node.id);
    const microSummary = isMicroZoom && kbNode?.summary ? kbNode.summary.trim() : '';

    // Semantic zoom LOD: hide noisy labels at macro zoom (< 0.55), reveal summary at micro zoom (>= 1.15)
    const hideMeta = !list && !group && (!lod.showSecondaryMeta || isMacroZoom);
    const compactLod = !list && !group && (!lod.showKindTag || isMacroZoom);
    const fontBoxScale = computeGraphCardFontScale(fontSizePx);
    const hubWBonus = isHub ? 14 : 0;
    const hubHBonus = isHub ? 6 : 0;
    const twoLineHBonus = !compactLod && node.kind !== 'person' && !group && displayName.length >= 9
      ? (metaSub ? 18 : 10)
      : 0;
    const clusterHBonus = showClusterToggle ? 8 : 0;
    const microHBonus = microSummary ? 26 : 0;
    const scaledW = Math.round((box.width + hubWBonus) * fontBoxScale * cam.scale);
    const scaledH = Math.round((box.height + hubHBonus + twoLineHBonus + clusterHBonus + microHBonus) * fontBoxScale * cam.scale);
    const cardW = !list && !group ? Math.max(compactLod ? 92 : 118, scaledW) : scaledW;
    const twoLineMetaFloor = !compactLod && !hideMeta && node.kind !== 'person' && Boolean(metaSub) && displayName.length >= 9
      ? Math.round(82 * fontBoxScale)
      : 0;
    const minCardH = compactLod ? 30 : Math.max(showClusterToggle ? 68 : 48, twoLineMetaFloor);
    const cardH = !list && !group ? Math.max(minCardH, scaledH) : scaledH;

    const className = list
      ? `graph-list-card graph-kind-${node.kind}${chosen ? ' is-chosen' : ''}${isMatched ? ' is-matched' : ''}`
      : [
          'graph-node', `graph-kind-${node.kind}`,
          chosen && 'chosen',
          isMultiChosen && selectedIds.size > 1 && 'is-multi-selected',
          isMarqueeHit && 'is-marquee-preview',
          isBeingDragged && 'is-dragging-node',
          isHub && 'graph-node-hub',
          group && 'graph-group-node',
          isFocal && 'graph-node-focal',
          node.kind === 'person' && !group && 'graph-person-pill',
          compactLod && 'is-lod-compact',
          hideMeta && !compactLod && 'is-lod-medium',
          isMacroZoom && 'is-macro-zoom',
          isMicroZoom && 'is-micro-zoom',
          pending && 'candidate-node',
          isMatched && 'graph-search-hit',
          isArchived && 'graph-node-archived',
          isOnActivePath && 'graph-path-node',
          isPathDimmed && 'graph-path-dimmed',
          isProjectCollapsed && 'graph-cluster-collapsed',
          connections.linked.has(node.id) && 'graph-related-node',
          isDimmed && 'graph-dimmed',
        ].filter(Boolean).join(' ');

    const style: CSSProperties | undefined = !list && pos
      ? ({
          position: 'absolute',
          left: `${Math.round(pos.x * cam.scale + cam.tx - cardW / 2)}px`,
          top: `${Math.round(pos.y * cam.scale + cam.ty - cardH / 2)}px`,
          width: `${cardW}px`,
          height: `${cardH}px`,
          '--g-scale': String(Math.max(0.76, Math.min(1.35, cam.scale))),
        } as CSSProperties)
      : undefined;

    const breakdown = group
      ? [
          group.events > 0 ? `${group.events} 进展` : '',
          group.people > 0 ? `${group.people} 人物` : '',
          group.sources > 0 ? `${group.sources} 资料` : '',
        ].filter(Boolean).join(' · ') || `${group.count} 项关联`
      : '';

    return (
      <button
        type="button"
        key={node.id}
        className={className}
        style={style}
        draggable={false}
        onDragStart={ev => ev.preventDefault()}
        data-node-id={node.id}
        data-kind={node.kind}
        data-selected={chosen ? 'true' : undefined}
        ref={el => { if (el) elements.current.set(node.id, el); else elements.current.delete(node.id); }}
        tabIndex={node.id === current ? 0 : -1}
        aria-pressed={group ? undefined : chosen}
        aria-label={`${label}：${node.label}`}
        onFocus={() => setActive(node.id)}
        onMouseEnter={() => { if (!list && !liveDrag) setHovered(node.id); }}
        onMouseLeave={() => { if (!list) setHovered(prev => (prev === node.id ? null : prev)); }}
        onMouseDown={ev => startNodePointerDown(ev, node)}
        onContextMenu={ev => {
          if (list || groups || !onOpenContextMenu) return;
          cancelPendingDrawerOpen();
          ev.preventDefault();
          ev.stopPropagation();
          let targetIds: string[];
          if (selectedIdsRef.current.has(node.id)) {
            targetIds = [...selectedIdsRef.current];
          } else {
            targetIds = [node.id];
            onSelectionChange?.(new Set([node.id]), null);
          }
          onOpenContextMenu({
            target: 'nodes',
            x: ev.clientX,
            y: ev.clientY,
            nodeIds: targetIds,
            primaryLabel: node.label,
          });
        }}
        onKeyDown={event => key(event, node.id)}
        onClick={ev => {
          if (Date.now() < suppressClickUntilRef.current) return;
          ev.currentTarget.focus({ preventScroll: true });
          setActive(node.id);
          if (!list && !groups) {
            if (ev.ctrlKey || ev.metaKey) {
              cancelPendingDrawerOpen();
              if (onSelectionChange) {
                const nextSet = toggleNodeSelection(selectedIdsRef.current, node.id);
                onSelectionChange(nextSet, null);
              }
              return;
            }
            if (ev.detail >= 2 && !group && onFocusCenter) {
              cancelPendingDrawerOpen();
              return;
            }
            onNodeCanvasClick?.({ node, clientX: ev.clientX, clientY: ev.clientY, at: Date.now() });
            const vpRect = viewport.current?.getBoundingClientRect();
            const nodeRect = ev.currentTarget.getBoundingClientRect();
            if (
              !group &&
              onFocusCenter &&
              vpRect &&
              isClickInsideDrawerOverlapZone({
                clientX: ev.clientX,
                nodeRight: nodeRect.right,
                viewportRight: vpRect.right,
                windowWidth: window.innerWidth,
                drawerOpen,
              })
            ) {
              cancelPendingDrawerOpen();
              onSelectionChange?.(new Set([node.id]), null);
              const timer = window.setTimeout(() => {
                pendingDrawerOpenRef.current = null;
                onSelectionChange?.(new Set([node.id]), node.id);
                onSelect(node);
              }, GRAPH_DRAWER_DBLCLICK_DEFER_MS);
              pendingDrawerOpenRef.current = { nodeId: node.id, timer };
              return;
            }
            cancelPendingDrawerOpen();
            onSelectionChange?.(new Set([node.id]), node.id);
          }
          onSelect(node);
        }}
        onDoubleClick={() => {
          cancelPendingDrawerOpen();
          if (!list && !group && onFocusCenter) onFocusCenter(node);
        }}
      >
        {!list && node.kind === 'person' && !group ? (
          <div className="graph-person-row">
            <span className="graph-avatar" aria-hidden="true">{node.label.trim().slice(0, 1) || '人'}</span>
            <div className="graph-person-text">
              {!hideMeta && <small>{label}{isArchived ? ' · 归档' : ''}</small>}
              <strong title={node.label}>{displayName}</strong>
            </div>
            {isHub && !compactLod && <span className="graph-hub-badge">{relCount} 关联</span>}
          </div>
        ) : (
          <>
            {list ? (
              <div className="graph-list-head">
                <span className="graph-kind-badge" data-kind={node.kind}>{kindGlyph(node.kind, 12)} {label}</span>
                {isArchived && <span className="kb-chip is-warn">已归档</span>}
                {isMatched && <span className="kb-chip is-accent">命中</span>}
              </div>
            ) : !compactLod ? (
              <small className="graph-card-top-row">
                <span className="graph-card-kind-left">
                  <span className="graph-glyph" aria-hidden="true">{kindGlyph(node.kind, Math.round(11 * Math.max(0.85, Math.min(1.2, cam.scale))))}</span>
                  <span className="graph-kind-tag">{label}</span>
                  {pending ? ' · 待核对' : isArchived ? ' · 归档' : ''}
                </span>
                {isHub && <span className="graph-hub-badge">{relCount} 关联</span>}
              </small>
            ) : null}
            <strong title={node.label}>{displayName}</strong>
            {microSummary && <span className="graph-micro-summary">{microSummary}</span>}
            {group ? (
              <span className="graph-group-meta"><span>{breakdown}</span><span className="graph-group-arrow" aria-hidden="true">›</span></span>
            ) : list ? (
              <span className="graph-list-meta">
                {cleanTime ? `${cleanTime} · ` : ''}
                {parentProject ? `${parentProject} · ` : ''}
                {usefulAvail ? `${usefulAvail} · ` : ''}{relCount} 条关系{foldedSources > 0 ? ` · +${foldedSources} 份依据` : ''}{folder ? ` · ${folder}` : ''}
              </span>
            ) : !hideMeta && (metaSub || foldedSources > 0 || showClusterToggle) ? (
              <div className="graph-card-meta">
                {metaSub && <time title={metaSub}>{metaSub}</time>}
                {isMicroZoom && kbNode?.verified && <span className="graph-micro-verified">已核验</span>}
                {showClusterToggle && (
                  <span
                    className={`graph-cluster-toggle-chip${isProjectCollapsed ? ' is-collapsed' : ''}`}
                    role="button"
                    tabIndex={-1}
                    data-testid={`cluster-toggle-${node.id}`}
                    title={isProjectCollapsed ? `展开 ${collapsedChildCount} 份项目子项` : `折叠该项目下 ${collapsibleChildCount} 份子项`}
                    onMouseDown={ev => {
                      ev.stopPropagation();
                      ev.preventDefault();
                    }}
                    onClick={ev => {
                      ev.stopPropagation();
                      onToggleClusterCollapse?.(node.id);
                    }}
                  >
                    {isProjectCollapsed ? `▸ +${collapsedChildCount} 份子项` : '▾ 折叠'}
                  </span>
                )}
                {foldedSources > 0 && (
                  <span
                    className="graph-source-badge"
                    role={onExpandSources ? 'button' : undefined}
                    title={`点击展开关联资料 (+${foldedSources})`}
                    onClick={onExpandSources ? ev => { ev.stopPropagation(); onExpandSources(node.id); } : undefined}
                  >
                    +{foldedSources}
                  </span>
                )}
              </div>
            ) : showClusterToggle ? (
              <div className="graph-card-meta">
                <span
                  className={`graph-cluster-toggle-chip${isProjectCollapsed ? ' is-collapsed' : ''}`}
                  role="button"
                  tabIndex={-1}
                  data-testid={`cluster-toggle-${node.id}`}
                  onMouseDown={ev => {
                    ev.stopPropagation();
                    ev.preventDefault();
                  }}
                  onClick={ev => {
                    ev.stopPropagation();
                    onToggleClusterCollapse?.(node.id);
                  }}
                >
                  {isProjectCollapsed ? `▸ +${collapsedChildCount} 份子项` : '▾ 折叠'}
                </span>
              </div>
            ) : null}
          </>
        )}
      </button>
    );
  }

  const groupedListSections = useMemo(() => {
    if (!list) return [];
    const buckets = new Map<string, GraphNode[]>();
    for (const n of nodes) {
      const keyKind = ['document', 'audio', 'transcript', 'image', 'source'].includes(n.kind) ? 'document' : n.kind;
      const arr = buckets.get(keyKind) ?? [];
      arr.push(n);
      buckets.set(keyKind, arr);
    }
    return [...buckets.entries()]
      .sort(([a], [b]) => kindVisual(a).order - kindVisual(b).order)
      .map(([kind, items]) => ({ kind, title: kindVisual(kind).label, items }));
  }, [list, nodes]);

  const listCols = useMemo(() => {
    const innerW = Math.min(1080, Math.max(290, viewportSize.w - (drawerOpen ? 422 : 36)));
    return Math.max(1, Math.floor((innerW + 10) / 300));
  }, [viewportSize.w, drawerOpen]);

  type VirtualListEntry =
    | { kind: 'header'; id: string; sectionKind: string; title: string; count: number }
    | { kind: 'row'; id: string; items: GraphNode[] };

  const virtualListRows = useMemo<VirtualListEntry[]>(() => {
    if (!list || nodes.length <= VIRTUAL_LIST_THRESHOLD) return [];
    const rows: VirtualListEntry[] = [];
    for (const sec of groupedListSections) {
      rows.push({ kind: 'header', id: `hdr:${sec.kind}`, sectionKind: sec.kind, title: sec.title, count: sec.items.length });
      for (let i = 0; i < sec.items.length; i += listCols) {
        const chunk = sec.items.slice(i, i + listCols);
        rows.push({ kind: 'row', id: `row:${sec.kind}:${i}`, items: chunk });
      }
    }
    return rows;
  }, [list, nodes.length, groupedListSections, listCols]);

  const showAutoFocusBadge = !list && !groups && shouldShowAutoFocusBadge(nodes.length);
  const centerNode = useMemo(() => (center ? nodes.find(n => n.id === center) ?? null : null), [center, nodes]);
  const zoomDisabled = list || !nodes.length;
  const activeKinds = useMemo(() => new Set(nodes.map(n => n.kind)), [nodes]);
  const visibleLegendKinds = LEGEND_KINDS.filter(k => activeKinds.has(k) || ['project', 'person', 'decision', 'document'].includes(k));

  const effectivePanCursor = !list && (Boolean(groups) || spacePressed || toolMode === 'pan');

  return (
    <div
      className={
        list
          ? `graph-node-list${drawerOpen ? ' has-drawer' : ''}`
          : [
              'graph-viewport',
              panning && 'is-dragging',
              effectivePanCursor && !panning && 'is-pan-mode',
              !effectivePanCursor && 'is-select-mode',
            ].filter(Boolean).join(' ')
      }
      ref={viewport}
      role="region"
      aria-label={list ? '图谱节点列表' : '记忆关系画布'}
      aria-describedby="graph-keyboard-help"
      onKeyDown={event => key(event)}
      onMouseDown={onCanvasMouseDown}
      onContextMenu={ev => {
        if (list || groups || !onOpenContextMenu) return;
        const target = ev.target as HTMLElement;
        if (target.closest('button, .graph-minimap, .graph-selection-bar')) return;
        ev.preventDefault();
        onOpenContextMenu({
          target: 'canvas',
          x: ev.clientX,
          y: ev.clientY,
          nodeIds: [],
        });
      }}
    >
      {list ? (
        nodes.length > VIRTUAL_LIST_THRESHOLD ? (
          <VirtualList
            className="graph-list-sections graph-vlist-sections"
            ariaLabel="当前图谱节点"
            items={virtualListRows}
            scrollContainerRef={viewport}
            estimatedItemHeight={98}
            gap={10}
            overscan={4}
            threshold={0}
            getItemKey={row => row.id}
            renderItem={row => row.kind === 'header' ? (
              <header className="graph-list-section-head graph-vlist-head">
                <span className="graph-kind-badge" data-kind={row.sectionKind}>{kindGlyph(row.sectionKind, 12)} {row.title}</span>
                <span className="muted">{row.count} 项</span>
              </header>
            ) : (
              <div
                className="graph-vlist-row"
                style={{ gridTemplateColumns: `repeat(${listCols}, minmax(0, 1fr))` }}
              >
                {row.items.map(node => renderNodeCard(node))}
              </div>
            )}
          />
        ) : (
          <div className="graph-list-sections" aria-label="当前图谱节点">
            {groupedListSections.map(sec => (
              <section key={sec.kind} className="graph-list-section">
                <header className="graph-list-section-head">
                  <span className="graph-kind-badge" data-kind={sec.kind}>{kindGlyph(sec.kind, 12)} {sec.title}</span>
                  <span className="muted">{sec.items.length} 项</span>
                </header>
                <ul>{sec.items.map(node => <li key={node.id}>{renderNodeCard(node)}</li>)}</ul>
              </section>
            ))}
          </div>
        )
      ) : (
        <>
          <div className="graph-engine" data-graph-engine="svg-canvas">
            <svg className="graph-edges-svg" width={viewportSize.w} height={viewportSize.h} aria-hidden="true">
              <defs>
                <marker id="mw-arrow-active" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                  <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill={colors['graph-active-thread']} />
                </marker>
                <marker id="mw-arrow-muted" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse">
                  <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill={colors['graph-thread']} fillOpacity="0.45" />
                </marker>
                <marker id="mw-arrow-pending" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse">
                  <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill={colors.warning} fillOpacity="0.72" />
                </marker>
                <marker id="mw-arrow-path" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
                  <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="#10B981" />
                </marker>
              </defs>
              <g transform={`translate(${cam.tx}, ${cam.ty}) scale(${cam.scale})`}>
                {clusterHulls.length > 0 && (
                  <g className="graph-cluster-hulls">
                    {clusterHulls.map(hull => {
                      const canFoldHull = Boolean(onToggleClusterCollapse && (collapsibleCounts?.get(hull.id) ?? 0) >= 2);
                      return (
                        <g key={`hull-${hull.id}`}>
                          <rect
                            x={hull.x}
                            y={hull.y}
                            width={hull.width}
                            height={hull.height}
                            rx={18}
                            fill={hull.color}
                            fillOpacity={0.075}
                            stroke={hull.color}
                            strokeOpacity={0.28}
                            strokeWidth={1.5 / Math.max(0.6, cam.scale)}
                            strokeDasharray="6 4"
                          />
                          <text
                            x={hull.x + 14}
                            y={hull.y + 20}
                            fill={hull.color}
                            fillOpacity={0.86}
                            fontSize={Math.max(11, Math.min(16, 12 / Math.max(0.65, cam.scale * 0.9)))}
                            fontWeight={600}
                            data-testid={canFoldHull ? `hull-toggle-${hull.id}` : undefined}
                            style={canFoldHull ? { pointerEvents: 'all', cursor: 'pointer' } : undefined}
                            onMouseDown={canFoldHull ? ev => { ev.stopPropagation(); ev.preventDefault(); } : undefined}
                            onClick={canFoldHull ? ev => { ev.stopPropagation(); onToggleClusterCollapse?.(hull.id); } : undefined}
                          >
                            {hull.title} ({hull.count}){canFoldHull ? ' · ▾ 折叠' : ''}
                          </text>
                        </g>
                      );
                    })}
                  </g>
                )}

                {routedEdges.map(({ edge, d }) => {
                  const isEdgeHovered = hoveredEdgeId === edge.id;
                  const isPathEdge = Boolean(
                    activePath &&
                      (activePath.edgeKeys.has(edge.id) ||
                        activePath.edgeKeys.has(canonicalEdgeKey(edge.from, edge.to))),
                  );
                  const highlighted = isPathEdge || isEdgeHovered || (!activePath && focusSeeds.size > 0 && (focusSeeds.has(edge.from) || focusSeeds.has(edge.to)));
                  const dimOthers = (Boolean(activePath) && !isPathEdge) || (!activePath && (focusSeeds.size > 0 || !!hoveredEdgeId) && !highlighted);
                  const stroke = isPathEdge ? '#10B981' : edge.pending ? colors.warning : (highlighted ? colors['graph-active-thread'] : colors['graph-thread']);
                  const baseOpacity = layoutMode === 'flow' || layoutMode === 'hierarchy'
                    ? (edge.pending ? 0.36 : (edges.length > 40 ? 0.18 : 0.28))
                    : (edge.pending ? 0.50 : (edges.length > 40 ? 0.26 : 0.38));
                  const opacity = isPathEdge ? 1 : highlighted ? 0.96 : dimOthers ? 0.08 : baseOpacity;
                  const strokeWidth = (isPathEdge ? 2.8 : highlighted ? 2.2 : dimOthers ? 1.0 : 1.35) / Math.max(0.75, cam.scale * 0.9);
                  const marker = isPathEdge ? 'url(#mw-arrow-path)' : highlighted ? 'url(#mw-arrow-active)' : (edge.pending ? 'url(#mw-arrow-pending)' : 'url(#mw-arrow-muted)');
                  return (
                    <g key={edge.id}>
                      <path
                        d={d}
                        fill="none"
                        stroke={stroke}
                        strokeWidth={strokeWidth}
                        strokeOpacity={opacity}
                        strokeDasharray={edge.pending && !isPathEdge ? '5 4' : undefined}
                        markerEnd={isPathEdge || highlighted || ((layoutMode === 'flow' || layoutMode === 'hierarchy') && edges.length <= 40) ? marker : undefined}
                      />
                      {(isPathEdge || (highlighted && (Boolean(hovered) || isEdgeHovered))) && !edge.pending && (
                        <path
                          d={d}
                          fill="none"
                          stroke={isPathEdge ? '#2DD4BF' : colors['graph-active-thread']}
                          strokeWidth={strokeWidth * 1.15}
                          strokeOpacity={0.92}
                          className="graph-edge-flow"
                        />
                      )}
                      <path
                        d={d}
                        fill="none"
                        stroke="transparent"
                        strokeWidth={12 / Math.max(0.5, cam.scale)}
                        style={{ pointerEvents: 'stroke', cursor: 'pointer' }}
                        onMouseEnter={() => setHoveredEdgeId(edge.id)}
                        onMouseLeave={() => setHoveredEdgeId(prev => (prev === edge.id ? null : prev))}
                      />
                    </g>
                  );
                })}
              </g>
            </svg>

            <div className={`graph-nodes-layer${layoutGliding && !liveDrag && !panning ? ' is-layout-gliding' : ''}`}>
              {culled.visibleNodes.map(node => renderNodeCard(node))}
            </div>

            {marqueeRect && (marqueeRect.width >= 4 || marqueeRect.height >= 4) && (
              <div
                className="graph-marquee-box"
                data-testid="graph-marquee-box"
                style={{
                  left: `${marqueeRect.left}px`,
                  top: `${marqueeRect.top}px`,
                  width: `${marqueeRect.width}px`,
                  height: `${marqueeRect.height}px`,
                }}
              />
            )}

            {visibleEdgeLabels.length > 0 && (
              <div className="graph-edge-labels-layer" aria-hidden="true">
                {visibleEdgeLabels.map(({ edge, sx, sy, isPath }) => (
                  <span
                    key={`lbl-${edge.id}`}
                    className={`graph-edge-label-pill${edge.pending ? ' is-pending' : ''}${isPath ? ' is-path' : ''}`}
                    style={{ left: `${sx}px`, top: `${sy}px` }}
                  >
                    {edge.label}
                  </span>
                ))}
              </div>
            )}
          </div>

          {activePath && activePath.steps.length > 0 && (
            <div
              className="graph-path-pill"
              data-testid="graph-path-pill"
              role="status"
              onMouseDown={e => e.stopPropagation()}
            >
              <span className="graph-path-chain">
                <strong>{activePath.steps[0].fromLabel}</strong>
                {activePath.steps.map((step, idx) => (
                  <span key={`${step.fromId}-${step.toId}-${idx}`} className="graph-path-step">
                    <span className="graph-path-rel">—[{step.relationLabel}]→</span>
                    <strong>{step.toLabel}</strong>
                  </span>
                ))}
              </span>
              <span className="graph-path-hops">· {activePath.hops} 跳</span>
              {onClearPath && (
                <button
                  type="button"
                  className="graph-path-clear-btn"
                  data-testid="graph-path-clear-btn"
                  onClick={onClearPath}
                >
                  × 清除路径
                </button>
              )}
            </div>
          )}

          {!activePath && (layoutMode === 'flow' || layoutMode === 'hierarchy') && nodes.length > 0 && (
            <div className="graph-flow-guide" aria-hidden="true">
              {layoutMode === 'hierarchy' ? (
                <>
                  <span>层级树图：顶层项目</span>
                  <span>→</span>
                  <span>子主题 · 人物</span>
                  <span>→</span>
                  <span>决策 · 进展</span>
                  <span>→</span>
                  <span>底层文档</span>
                </>
              ) : (
                <>
                  <span>上：项目 · 主题 · 人物</span>
                  <span>·</span>
                  <span>中：工作推进 · 决策 · 任务</span>
                  <span>·</span>
                  <span>下：底层文档 · 资料依据</span>
                </>
              )}
            </div>
          )}

          {(showAutoFocusBadge || layoutComputing) && (
            <div className="graph-scale-badge" role="status">
              {layoutComputing ? (
                <span>后台计算大型图谱布局中…</span>
              ) : (
                <>
                  <span>大型图谱 · 视口渲染 {culled.visibleNodes.length}/{nodes.length} 节点</span>
                  {centerNode && onFocusCenter && (
                    <button
                      type="button"
                      className="graph-scale-focus-btn"
                      onClick={() => onFocusCenter(centerNode)}
                    >
                      以此为核心展开
                    </button>
                  )}
                </>
              )}
            </div>
          )}

          {nodes.length > 0 && !groups && (
            <div className="graph-floating-legend" aria-label="图谱图例">
              {visibleLegendKinds.map(k => (
                <span key={k} className="graph-legend-chip" data-kind={k}>
                  <i className="graph-legend-dot" aria-hidden="true" />
                  {kindVisual(k).label}
                </span>
              ))}
              <span className="graph-legend-chip is-dashed">
                <i className="graph-legend-dash" aria-hidden="true" />待核对
              </span>
              {statusSummary && (
                <span className="graph-legend-count" data-testid="graph-count-pill">
                  {statusSummary}
                </span>
              )}
            </div>
          )}

          {nodes.length > 0 && !groups && viewportSize.w >= 860 && (typeof window === 'undefined' || window.innerWidth >= 1120) && (
            <GraphMinimap
              nodes={nodes}
              positions={effectivePositions}
              sizes={layout.sizes}
              hulls={clusterHulls}
              selectedIds={selectedIds}
              cam={cam}
              viewportW={viewportSize.w}
              viewportH={viewportSize.h}
              onPanToWorld={handlePanToWorld}
            />
          )}

          {nodes.length > 0 && (
            <div className="graph-zoom graph-floating-zoom" role="group" aria-label="画布工具与缩放">
              {onToolModeChange && !groups && (
                <>
                  <button
                    type="button"
                    className={`graph-zoom-tool-btn${toolMode === 'select' ? ' is-active' : ''}`}
                    aria-label="框选模式 (V)"
                    aria-pressed={toolMode === 'select'}
                    title="框选多个节点，按住 Space 临时平移 (快捷键 V)"
                    onClick={() => onToolModeChange('select')}
                  >
                    <BoxSelect size={14} strokeWidth={1.9} aria-hidden="true" />
                  </button>
                  <button
                    type="button"
                    className={`graph-zoom-tool-btn${toolMode === 'pan' ? ' is-active' : ''}`}
                    aria-label="抓手平移模式 (H)"
                    aria-pressed={toolMode === 'pan'}
                    title="左键抓手平移画布，按住 Shift 仍可框选 (快捷键 H)"
                    onClick={() => onToolModeChange('pan')}
                  >
                    <Hand size={14} strokeWidth={1.9} aria-hidden="true" />
                  </button>
                  <span className="graph-zoom-sep" aria-hidden="true" />
                </>
              )}
              <button type="button" aria-label="缩小图谱" disabled={zoomDisabled || zoom <= minGraphZoom} onClick={() => camera.current?.zoomBy(-0.15)}>−</button>
              <button type="button" aria-label="重置图谱缩放" disabled={zoomDisabled} onClick={() => camera.current?.reset()}>{Math.round(zoom * 100)}%</button>
              <button type="button" aria-label="放大图谱" disabled={zoomDisabled || zoom >= maxGraphZoom} onClick={() => camera.current?.zoomBy(0.15)}>+</button>
              <button type="button" disabled={zoomDisabled} onClick={() => camera.current?.fit()}>适应画布</button>
              <span className="graph-zoom-sep" aria-hidden="true" />
              <UiPopover
                open={helpOpen}
                onOpenChange={setHelpOpen}
                side="top"
                align="end"
                sideOffset={8}
                ariaLabel="图谱快捷键说明"
                className="graph-help-popover"
                trigger={
                  <button
                    type="button"
                    className="graph-zoom-tool-btn"
                    data-testid="graph-help-btn"
                    aria-label="快捷键与交互说明"
                    title="快捷键与交互说明"
                  >
                    <HelpCircle size={14} strokeWidth={1.85} aria-hidden="true" />
                  </button>
                }
              >
                <div className="graph-help-content" id="graph-keyboard-help">
                  <strong>画布交互与快捷键</strong>
                  <ul>
                    <li><span>双击任意节点</span><kbd>展开关联图谱</kbd></li>
                    <li><span>方向键 / Enter 导航</span><kbd>↑ ↓ ← → / ↵</kbd></li>
                    <li><span>缩放 / 适应画布</span><kbd>+ / − / 0</kbd></li>
                    <li><span>平滑聚焦选中节点</span><kbd>F</kbd></li>
                    <li><span>框选 / 多选节点</span><kbd>拖拽 / Ctrl+点击</kbd></li>
                    <li><span>切换框选 / 抓手</span><kbd>V / H</kbd></li>
                    <li><span>撤销 / 重做编辑</span><kbd>Ctrl+Z / Y</kbd></li>
                    <li><span>取消选择 / 返回枢纽</span><kbd>Esc</kbd></li>
                  </ul>
                </div>
              </UiPopover>
            </div>
          )}
        </>
      )}
    </div>
  );
}
