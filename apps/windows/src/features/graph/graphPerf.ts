import { GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, type GraphLayout, type GraphLayoutMode } from './layout';

export const GRAPH_CULL_PADDING = 220;
export const GRAPH_AUTO_FOCUS_NODE_THRESHOLD = 200;

export interface ViewportWorldRect {
  minX: number;
  maxX: number;
  minY: number;
  maxY: number;
}

export interface GraphLodState {
  tier: 'full' | 'medium' | 'compact';
  showEdgeLabels: boolean;
  showSecondaryMeta: boolean;
  showKindTag: boolean;
  simplifyEdgeRouting: boolean;
}

export function screenToWorldViewport(
  cam: { scale: number; tx: number; ty: number },
  width: number,
  height: number,
): ViewportWorldRect {
  const inv = 1 / Math.max(0.05, cam.scale);
  return {
    minX: -cam.tx * inv,
    maxX: (width - cam.tx) * inv,
    minY: -cam.ty * inv,
    maxY: (height - cam.ty) * inv,
  };
}

function segmentIntersectsRect(
  x0: number, y0: number, x1: number, y1: number,
  minX: number, maxX: number, minY: number, maxY: number,
): boolean {
  let t0 = 0;
  let t1 = 1;
  const dx = x1 - x0;
  const dy = y1 - y0;
  const checks: [number, number][] = [
    [-dx, x0 - minX], [dx, maxX - x0], [-dy, y0 - minY], [dy, maxY - y0],
  ];
  for (const [p, q] of checks) {
    if (p === 0) {
      if (q < 0) return false;
    } else {
      const r = q / p;
      if (p < 0) { if (r > t1) return false; if (r > t0) t0 = r; }
      else { if (r < t0) return false; if (r < t1) t1 = r; }
    }
  }
  return t0 <= t1;
}

export function cullGraphViewport<
  TNode extends { id: string },
  TEdge extends { from: string; to: string },
>(
  nodes: readonly TNode[],
  edges: readonly TEdge[],
  layout: Pick<GraphLayout, 'positions' | 'sizes'>,
  viewportRect: ViewportWorldRect,
  padding = GRAPH_CULL_PADDING,
) {
  const minX = viewportRect.minX - padding;
  const maxX = viewportRect.maxX + padding;
  const minY = viewportRect.minY - padding;
  const maxY = viewportRect.maxY + padding;

  const visibleNodes: TNode[] = [];
  const visibleNodeIds = new Set<string>();
  for (const node of nodes) {
    const pos = layout.positions.get(node.id);
    if (!pos) continue;
    const box = layout.sizes.get(node.id);
    const hw = (box?.width ?? GRAPH_NODE_WIDTH) / 2;
    const hh = (box?.height ?? GRAPH_NODE_HEIGHT) / 2;
    if (pos.x + hw >= minX && pos.x - hw <= maxX && pos.y + hh >= minY && pos.y - hh <= maxY) {
      visibleNodes.push(node);
      visibleNodeIds.add(node.id);
    }
  }

  const visibleEdges: TEdge[] = [];
  for (const edge of edges) {
    if (visibleNodeIds.has(edge.from) || visibleNodeIds.has(edge.to)) {
      visibleEdges.push(edge);
      continue;
    }
    const a = layout.positions.get(edge.from);
    const b = layout.positions.get(edge.to);
    if (a && b && segmentIntersectsRect(a.x, a.y, b.x, b.y, minX, maxX, minY, maxY)) {
      visibleEdges.push(edge);
    }
  }

  return {
    visibleNodes,
    visibleEdges,
    visibleNodeIds,
    culledNodeCount: Math.max(0, nodes.length - visibleNodes.length),
    culledEdgeCount: Math.max(0, edges.length - visibleEdges.length),
  };
}

export function computeGraphLod(zoom: number, nodeCount: number): GraphLodState {
  const dense = nodeCount > 150;
  const veryDense = nodeCount > GRAPH_AUTO_FOCUS_NODE_THRESHOLD;
  const showEdgeLabels = zoom >= 0.65 && !(dense && zoom < 0.78);
  const showSecondaryMeta = zoom >= 0.74 && !(dense && zoom < 0.85);
  const showKindTag = zoom >= 0.58 && !(veryDense && zoom < 0.72);
  const tier = !showKindTag ? 'compact' : !showSecondaryMeta ? 'medium' : 'full';
  return {
    tier,
    showEdgeLabels,
    showSecondaryMeta,
    showKindTag,
    simplifyEdgeRouting: dense,
  };
}

function fnv1aStep(hash: number, text: string): number {
  let h = hash;
  for (let i = 0; i < text.length; i += 1) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h;
}

export function buildGraphLayoutSignature(
  mode: GraphLayoutMode,
  aspectRatio: number,
  center: string | undefined,
  nodes: readonly { id: string; kind: string; time_label?: string | null }[],
  edges: readonly { from: string; to: string }[],
): string {
  let h = 2166136261;
  for (const n of nodes) {
    h = fnv1aStep(h, n.id);
    h = fnv1aStep(h, n.kind);
    if (n.time_label) h = fnv1aStep(h, n.time_label);
  }
  h ^= edges.length;
  for (const e of edges) {
    h = fnv1aStep(h, e.from);
    h = fnv1aStep(h, e.to);
  }
  return `${mode}:${aspectRatio.toFixed(3)}:${center ?? ''}:${nodes.length}:${edges.length}:${h >>> 0}`;
}

export function shouldShowAutoFocusBadge(nodeCount: number): boolean {
  return nodeCount > GRAPH_AUTO_FOCUS_NODE_THRESHOLD;
}

export function routeFastEdgePath(
  pFrom: { x: number; y: number },
  pTo: { x: number; y: number },
): { d: string; labelX: number; labelY: number; labelClear: boolean } {
  const dx = pTo.x - pFrom.x;
  const dy = pTo.y - pFrom.y;
  const dist = Math.hypot(dx, dy) || 1;
  const bend = Math.min(28, dist * 0.08);
  const cx = (pFrom.x + pTo.x) / 2 - (dy / dist) * bend;
  const cy = (pFrom.y + pTo.y) / 2 + (dx / dist) * bend;
  return {
    d: `M ${pFrom.x.toFixed(1)} ${pFrom.y.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${pTo.x.toFixed(1)} ${pTo.y.toFixed(1)}`,
    labelX: (pFrom.x + 2 * cx + pTo.x) / 4,
    labelY: (pFrom.y + 2 * cy + pTo.y) / 4,
    labelClear: true,
  };
}
