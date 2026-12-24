import { useEffect, useMemo, useRef, useState } from 'react';
import type { GraphNode, MemoryGraph } from '../../bridge';
import { buildGraphLayoutSignature } from './graphPerf';
import type {
  GraphLayoutWorkerRequest,
  GraphLayoutWorkerResponse,
} from './graphLayout.worker';
import { layoutGraph, type GraphLayout, type GraphLayoutMode } from './layout';

export const ASYNC_LAYOUT_NODE_THRESHOLD = 60;
export const MAX_GRAPH_LAYOUT_NODES = 2000;

export const EMPTY_LAYOUT: GraphLayout = {
  positions: new Map(),
  sizes: new Map(),
  width: 1100,
  height: 720,
};

export interface CappedGraphResult<
  TNode extends { id: string },
  TEdge extends { from: string; to: string },
> {
  nodes: TNode[];
  edges: TEdge[];
  truncated: boolean;
  totalCount: number;
}

/**
 * Caps canvas graph nodes to `<= MAX_GRAPH_LAYOUT_NODES` (default 2,000),
 * prioritizing pinned/focus nodes, highest degree, and most recent `updated_ms`,
 * then filters edges so only edges connecting retained nodes remain.
 */
export function capGraphNodesForLayout<
  TNode extends { id: string },
  TEdge extends { from: string; to: string },
>(
  nodes: readonly TNode[],
  edges: readonly TEdge[],
  options?: {
    maxNodes?: number;
    degreeById?: ReadonlyMap<string, number>;
    updatedMsById?: ReadonlyMap<string, number>;
    pinnedIds?: ReadonlySet<string>;
  },
): CappedGraphResult<TNode, TEdge> {
  const maxNodes = options?.maxNodes ?? MAX_GRAPH_LAYOUT_NODES;
  if (nodes.length <= maxNodes) {
    return {
      nodes: [...nodes],
      edges: [...edges],
      truncated: false,
      totalCount: nodes.length,
    };
  }

  let degreeById = options?.degreeById;
  if (!degreeById) {
    const computed = new Map<string, number>();
    for (const e of edges) {
      computed.set(e.from, (computed.get(e.from) ?? 0) + 1);
      if (e.to !== e.from) {
        computed.set(e.to, (computed.get(e.to) ?? 0) + 1);
      }
    }
    degreeById = computed;
  }

  const updatedMsById = options?.updatedMsById;
  const pinnedIds = options?.pinnedIds;

  const getUpdatedMs = (node: TNode): number => {
    const mapped = updatedMsById?.get(node.id);
    if (typeof mapped === 'number' && Number.isFinite(mapped)) return mapped;
    const raw = (node as { updated_ms?: unknown }).updated_ms;
    return typeof raw === 'number' && Number.isFinite(raw) ? raw : 0;
  };

  const ranked = [...nodes].sort((a, b) => {
    const aPinned = pinnedIds?.has(a.id) ? 1 : 0;
    const bPinned = pinnedIds?.has(b.id) ? 1 : 0;
    if (aPinned !== bPinned) return bPinned - aPinned;
    const aDeg = degreeById!.get(a.id) ?? 0;
    const bDeg = degreeById!.get(b.id) ?? 0;
    if (aDeg !== bDeg) return bDeg - aDeg;
    const aUpd = getUpdatedMs(a);
    const bUpd = getUpdatedMs(b);
    if (aUpd !== bUpd) return bUpd - aUpd;
    return a.id.localeCompare(b.id);
  });

  const keptNodes = ranked.slice(0, maxNodes);
  const keptIds = new Set(keptNodes.map(n => n.id));
  const keptEdges = edges.filter(e => keptIds.has(e.from) && keptIds.has(e.to));
  return {
    nodes: keptNodes,
    edges: keptEdges,
    truncated: true,
    totalCount: nodes.length,
  };
}

/**
 * Safely executes `layoutGraph` inside a try/catch so malformed inputs or
 * worker-fallback failures NEVER throw an uncaught main-thread exception.
 */
export function safeLayoutGraph(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  center: string | undefined,
  layoutMode: GraphLayoutMode,
  canvasAspect: number,
  layoutFn: typeof layoutGraph = layoutGraph,
): { layout: GraphLayout; error: string | null } {
  if (!nodes.length) {
    return { layout: EMPTY_LAYOUT, error: null };
  }
  try {
    return {
      layout: layoutFn(nodes, edges, center, layoutMode, canvasAspect),
      error: null,
    };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err || '图谱布局计算失败');
    return { layout: EMPTY_LAYOUT, error: message };
  }
}

export function useAsyncGraphLayout(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  center: string | undefined,
  layoutMode: GraphLayoutMode,
  canvasAspect: number,
  enabled = true,
): { layout: GraphLayout; computing: boolean; error: string | null } {
  const active = enabled && nodes.length > 0;
  const signature = useMemo(
    () => (active ? buildGraphLayoutSignature(layoutMode, canvasAspect, center, nodes, edges) : ''),
    [active, layoutMode, canvasAspect, center, nodes, edges],
  );
  const useWorker = active && nodes.length > ASYNC_LAYOUT_NODE_THRESHOLD && typeof Worker !== 'undefined';

  const syncResult = useMemo(() => {
    if (!active || useWorker) return { layout: EMPTY_LAYOUT, error: null };
    return safeLayoutGraph(nodes, edges, center, layoutMode, canvasAspect);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signature, useWorker, active]);

  const [asyncState, setAsyncState] = useState<{
    sig: string;
    layout: GraphLayout;
    error: string | null;
  }>(() => ({
    sig: '',
    layout: EMPTY_LAYOUT,
    error: null,
  }));
  const workerRef = useRef<Worker | null>(null);
  const seqRef = useRef(0);

  useEffect(() => () => {
    workerRef.current?.terminate();
    workerRef.current = null;
  }, []);

  useEffect(() => {
    if (!active || !useWorker) return;
    const reqId = ++seqRef.current;
    const targetSig = signature;
    try {
      if (!workerRef.current) {
        workerRef.current = new Worker(
          new URL('./graphLayout.worker.ts', import.meta.url),
          { type: 'module' },
        );
      }
      const worker = workerRef.current;
      const onMessage = (ev: MessageEvent<GraphLayoutWorkerResponse>) => {
        const msg = ev.data;
        if (!msg || msg.requestId !== seqRef.current) return;
        if (msg.error || !msg.positions || !msg.sizes) {
          const fallback = safeLayoutGraph(nodes, edges, center, layoutMode, canvasAspect);
          setAsyncState({
            sig: targetSig,
            layout: fallback.layout,
            error: fallback.error,
          });
          return;
        }
        setAsyncState({
          sig: targetSig,
          layout: {
            positions: new Map(msg.positions),
            sizes: new Map(msg.sizes),
            width: msg.width ?? 1100,
            height: msg.height ?? 720,
            lanes: msg.lanes,
          },
          error: null,
        });
      };
      const onError = () => {
        if (reqId !== seqRef.current) return;
        const fallback = safeLayoutGraph(nodes, edges, center, layoutMode, canvasAspect);
        setAsyncState({
          sig: targetSig,
          layout: fallback.layout,
          error: fallback.error,
        });
      };
      worker.addEventListener('message', onMessage);
      worker.addEventListener('error', onError);
      const payload: GraphLayoutWorkerRequest = {
        requestId: reqId,
        nodes: [...nodes],
        edges,
        center,
        mode: layoutMode,
        aspectRatio: canvasAspect,
      };
      worker.postMessage(payload);
      return () => {
        worker.removeEventListener('message', onMessage);
        worker.removeEventListener('error', onError);
      };
    } catch {
      const fallback = safeLayoutGraph(nodes, edges, center, layoutMode, canvasAspect);
      setAsyncState({
        sig: targetSig,
        layout: fallback.layout,
        error: fallback.error,
      });
      return undefined;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signature, useWorker, active]);

  if (!active) {
    return { layout: EMPTY_LAYOUT, computing: false, error: null };
  }
  if (!useWorker) {
    return { layout: syncResult.layout, computing: false, error: syncResult.error };
  }
  return {
    layout: asyncState.layout,
    computing: asyncState.sig !== signature,
    error: asyncState.sig === signature ? asyncState.error : null,
  };
}
