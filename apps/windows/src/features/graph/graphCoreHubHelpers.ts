import type { GraphEdge, GraphNode, KbGraphEdge, KbGraphNode } from '../../bridge';

export const GRAPH_DRAWER_MAX_WIDTH = 384;
export const GRAPH_DRAWER_DBLCLICK_DEFER_MS = 260;
export const GRAPH_DRAWER_CAPTURE_FALLBACK_MS = 480;

export interface CoreHubSelectionOptions {
  smallGraphThreshold?: number;
  maxProjects?: number;
  maxTotal?: number;
  minHubDegree?: number;
}

const DEFAULT_SMALL_GRAPH_THRESHOLD = 12;
const DEFAULT_MAX_PROJECTS = 12;
const DEFAULT_MAX_TOTAL = 14;
const DEFAULT_MIN_HUB_DEGREE = 2;

const KIND_TIEBREAK: Record<string, number> = {
  project: 0,
  person: 1,
  topic: 2,
  decision: 3,
  event: 4,
  task: 5,
  fact: 6,
  note: 7,
  document: 8,
  source: 9,
};

/**
 * Selects the clean default Core Hub subset for the Knowledge Graph canvas:
 * - Small graphs (<= 12 nodes): keeps ALL nodes so fresh workspaces never hide anything.
 * - Larger graphs (> 12 nodes): selects active project hubs (up to 12) + top highest-degree
 *   hub nodes (degree >= 2) capped cleanly at 14 total core hubs.
 * - Sparse fallback: if no projects or degree >= 2 hubs exist, falls back to top `maxTotal`
 *   nodes by degree/evidence so the canvas is never blank.
 */
export function selectCoreHubNodeIds(
  kbNodes: readonly Pick<KbGraphNode, 'id' | 'kind' | 'label' | 'archived' | 'evidence_count'>[],
  totalRelationCounts: ReadonlyMap<string, number>,
  options: CoreHubSelectionOptions = {},
): Set<string> {
  const smallGraphThreshold = options.smallGraphThreshold ?? DEFAULT_SMALL_GRAPH_THRESHOLD;
  const maxProjects = options.maxProjects ?? DEFAULT_MAX_PROJECTS;
  const maxTotal = options.maxTotal ?? DEFAULT_MAX_TOTAL;
  const minHubDegree = options.minHubDegree ?? DEFAULT_MIN_HUB_DEGREE;

  if (kbNodes.length <= smallGraphThreshold) {
    return new Set(kbNodes.map(n => n.id));
  }

  const degOf = (id: string) => totalRelationCounts.get(id) ?? 0;
  const compareByImportance = (
    a: Pick<KbGraphNode, 'id' | 'kind' | 'label' | 'evidence_count'>,
    b: Pick<KbGraphNode, 'id' | 'kind' | 'label' | 'evidence_count'>,
  ) => {
    const degDiff = degOf(b.id) - degOf(a.id);
    if (degDiff !== 0) return degDiff;
    const evDiff = (b.evidence_count ?? 0) - (a.evidence_count ?? 0);
    if (evDiff !== 0) return evDiff;
    const kindDiff = (KIND_TIEBREAK[a.kind] ?? 99) - (KIND_TIEBREAK[b.kind] ?? 99);
    if (kindDiff !== 0) return kindDiff;
    return a.label.localeCompare(b.label, 'zh-CN');
  };

  const selected = new Set<string>();

  // 1. Active projects first (falling back to archived projects only when viewing archive-only)
  const activeProjects = kbNodes.filter(n => n.kind === 'project' && !n.archived);
  const projectPool = activeProjects.length > 0
    ? activeProjects
    : kbNodes.filter(n => n.kind === 'project');
  for (const proj of [...projectPool].sort(compareByImportance).slice(0, maxProjects)) {
    if (selected.size >= maxTotal) break;
    selected.add(proj.id);
  }

  // 2. Fill remaining slots with top highest-degree hub nodes (degree >= 2)
  if (selected.size < maxTotal) {
    const hubCandidates = kbNodes
      .filter(n => !selected.has(n.id) && degOf(n.id) >= minHubDegree)
      .sort(compareByImportance);
    for (const hub of hubCandidates) {
      if (selected.size >= maxTotal) break;
      selected.add(hub.id);
    }
  }

  // 3. Sparse fallback: never return an empty set when nodes exist
  if (selected.size === 0) {
    for (const node of [...kbNodes].sort(compareByImportance).slice(0, maxTotal)) {
      selected.add(node.id);
    }
  }

  return selected;
}

/**
 * Picks the optimal focal center node for `焦点星图` radial layout:
 * Always prefers the highest-degree connected hub (preferring a connected project
 * over a non-project hub, and NEVER picking a 0-edge isolated project when connected
 * hubs exist on the canvas).
 */
export function selectFocusCenterNodeId(
  visibleNodes: readonly Pick<GraphNode, 'id' | 'kind' | 'label'>[],
  visibleEdges: readonly Pick<GraphEdge, 'from' | 'to'>[],
  primaryFocusId?: string | null,
): string | undefined {
  if (!visibleNodes.length) return undefined;
  const visibleIds = new Set(visibleNodes.map(n => n.id));
  if (primaryFocusId && visibleIds.has(primaryFocusId)) {
    return primaryFocusId;
  }
  const degree = new Map<string, number>();
  for (const e of visibleEdges) {
    if (e.from === e.to || !visibleIds.has(e.from) || !visibleIds.has(e.to)) continue;
    degree.set(e.from, (degree.get(e.from) ?? 0) + 1);
    degree.set(e.to, (degree.get(e.to) ?? 0) + 1);
  }
  const connected = visibleNodes.filter(n => (degree.get(n.id) ?? 0) > 0);
  if (connected.length > 0) {
    const connectedProjects = connected.filter(n => n.kind === 'project');
    const pool = connectedProjects.length > 0 ? connectedProjects : connected;
    return [...pool].sort((a, b) => {
      const degDiff = (degree.get(b.id) ?? 0) - (degree.get(a.id) ?? 0);
      if (degDiff !== 0) return degDiff;
      const kindDiff = (KIND_TIEBREAK[a.kind] ?? 99) - (KIND_TIEBREAK[b.kind] ?? 99);
      if (kindDiff !== 0) return kindDiff;
      return a.label.localeCompare(b.label, 'zh-CN');
    })[0]?.id;
  }
  return visibleNodes.find(n => n.kind === 'project')?.id
    ?? visibleNodes.find(n => n.kind === 'event')?.id
    ?? visibleNodes[0]?.id;
}

/**
 * Expands the ego-centered 1-hop or 2-hop neighborhood around `seedIds`
 * against the FULL graph (`allNodes` & `allEdges`), bypassing core hub trimming.
 */
export function expandEgoNeighborhood<
  TNode extends Pick<GraphNode, 'id'>,
  TEdge extends Pick<GraphEdge, 'from' | 'to'>,
>(
  allNodes: readonly TNode[],
  allEdges: readonly TEdge[],
  seedIds: readonly string[],
  hops: 1 | 2 = 1,
): { nodes: TNode[]; edges: TEdge[]; nodeIds: Set<string>; neighborCount: number } {
  const existingIds = new Set(allNodes.map(n => n.id));
  const validSeeds = seedIds.filter(id => existingIds.has(id));
  if (validSeeds.length === 0) {
    return { nodes: [], edges: [], nodeIds: new Set(), neighborCount: 0 };
  }
  const keep = new Set<string>(validSeeds);
  let frontier = new Set<string>(validSeeds);
  for (let hop = 0; hop < hops; hop += 1) {
    const nextFrontier = new Set<string>();
    for (const e of allEdges) {
      if (!existingIds.has(e.from) || !existingIds.has(e.to)) continue;
      if (frontier.has(e.from) && !keep.has(e.to)) {
        keep.add(e.to);
        nextFrontier.add(e.to);
      }
      if (frontier.has(e.to) && !keep.has(e.from)) {
        keep.add(e.from);
        nextFrontier.add(e.from);
      }
    }
    frontier = nextFrontier;
    if (frontier.size === 0) break;
  }
  const nodes = allNodes.filter(n => keep.has(n.id));
  const edges = allEdges.filter(e => keep.has(e.from) && keep.has(e.to));
  return {
    nodes,
    edges,
    nodeIds: keep,
    neighborCount: Math.max(0, keep.size - validSeeds.length),
  };
}

/**
 * Appends a node to the ego exploration trail, or steps cleanly back
 * if the user clicks / double-clicks a node already earlier in the trail.
 */
export function pushFocusTrail(trail: readonly string[], nodeId: string, maxDepth = 6): string[] {
  const existingIdx = trail.indexOf(nodeId);
  if (existingIdx >= 0) {
    return trail.slice(0, existingIdx + 1);
  }
  const next = [...trail, nodeId];
  return next.length > maxDepth ? next.slice(next.length - maxDepth) : next;
}

/**
 * Builds the non-redundant parent project subtitle map for graph nodes.
 * Project nodes themselves are NEVER mapped to their own name (fixes duplicate subtitle on folder-imported projects).
 */
export function buildProjectLabelByNode(
  kbNodes: readonly Pick<KbGraphNode, 'id' | 'kind' | 'label' | 'project_id'>[],
  kbEdges: readonly Pick<KbGraphEdge, 'from' | 'to'>[],
): Map<string, string> {
  const projNameById = new Map<string, string>();
  for (const n of kbNodes) {
    if (n.kind === 'project') projNameById.set(n.id, n.label);
  }
  const map = new Map<string, string>();
  for (const n of kbNodes) {
    if (n.kind === 'project') continue;
    if (n.project_id && n.project_id !== n.id && projNameById.has(n.project_id)) {
      map.set(n.id, projNameById.get(n.project_id)!);
    }
  }
  for (const e of kbEdges) {
    if (projNameById.has(e.to) && !map.has(e.from) && !projNameById.has(e.from)) {
      map.set(e.from, projNameById.get(e.to)!);
    } else if (projNameById.has(e.from) && !map.has(e.to) && !projNameById.has(e.to)) {
      map.set(e.to, projNameById.get(e.from)!);
    }
  }
  return map;
}

/**
 * Returns true when clicking a canvas node while the floating right-hand Inspector Drawer is closed
 * would cause the newly mounted drawer to slide directly over the pointer/node before Click 2 arrives,
 * intercepting a double-click (e.g. document `source:...` nodes on the right side of the Core Hub radial layout).
 */
export function isClickInsideDrawerOverlapZone(params: {
  clientX: number;
  nodeRight: number;
  viewportRight: number;
  windowWidth: number;
  drawerOpen: boolean;
  marginPx?: number;
}): boolean {
  if (params.drawerOpen) return false;
  const drawerWidth = Math.min(GRAPH_DRAWER_MAX_WIDTH, params.windowWidth * 0.9);
  const drawerLeft = params.viewportRight - drawerWidth;
  const margin = params.marginPx ?? 12;
  return params.clientX >= drawerLeft - margin || params.nodeRight > drawerLeft - margin;
}

/**
 * Detects a slow second click (between defer delay and OS double-click threshold) landing at the
 * same screen coordinate right after the Inspector Drawer opened over a node.
 */
export function isSecondClickOfDoubleClick(
  prev: { nodeId: string; clientX: number; clientY: number; at: number } | null,
  next: { clientX: number; clientY: number; at: number },
  maxIntervalMs = GRAPH_DRAWER_CAPTURE_FALLBACK_MS,
  maxDistancePx = 10,
): boolean {
  if (!prev) return false;
  const dt = next.at - prev.at;
  if (dt < 0 || dt > maxIntervalMs) return false;
  return Math.hypot(next.clientX - prev.clientX, next.clientY - prev.clientY) <= maxDistancePx;
}
