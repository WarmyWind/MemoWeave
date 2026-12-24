import type { GraphNode, KbGraphNode } from '../../bridge';
import { GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, type NodeBox } from './layout';

export interface GraphClusterHull {
  id: string;
  title: string;
  x: number;
  y: number;
  width: number;
  height: number;
  nodeIds: string[];
  count: number;
  tintIndex: number;
  color: string;
}

const HULL_PALETTE = [
  '#0F766E', // emerald
  '#2563EB', // blue
  '#7C3AED', // violet
  '#D97706', // amber
  '#0D9488', // teal
  '#E11D48', // rose
  '#4F46E5', // indigo
  '#059669', // jade
];

function stableHash(input: string): number {
  let h = 2166136261;
  for (let i = 0; i < input.length; i += 1) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

export function computeClusterHulls(
  nodes: readonly GraphNode[],
  edges: readonly { from: string; to: string; relation?: string }[],
  positions: ReadonlyMap<string, { x: number; y: number }>,
  sizes: ReadonlyMap<string, NodeBox>,
  options?: {
    kbNodesById?: ReadonlyMap<string, KbGraphNode>;
    projectLabels?: ReadonlyMap<string, string>;
    excludeContaminatedHulls?: boolean;
  },
): GraphClusterHull[] {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const kbNodesById = options?.kbNodesById;
  const projectLabels = options?.projectLabels;
  const excludeContaminatedHulls = Boolean(options?.excludeContaminatedHulls);

  // Map project title -> project id if present among visible nodes
  const projectTitleById = new Map<string, string>();
  const projectIdByTitle = new Map<string, string>();
  for (const n of nodes) {
    if (n.kind === 'project') {
      projectTitleById.set(n.id, n.label);
      projectIdByTitle.set(n.label, n.id);
    }
  }
  if (kbNodesById) {
    for (const [id, kn] of kbNodesById.entries()) {
      if (kn.kind === 'project') {
        projectTitleById.set(id, kn.label);
        if (!projectIdByTitle.has(kn.label)) projectIdByTitle.set(kn.label, id);
      }
    }
  }

  // Build adjacency for fallback 1-hop project association
  const directProjectNeighbor = new Map<string, string>();
  for (const edge of edges) {
    if (edge.from === edge.to) continue;
    const fromNode = byId.get(edge.from);
    const toNode = byId.get(edge.to);
    if (!fromNode || !toNode) continue;
    if (toNode.kind === 'project' && fromNode.kind !== 'project' && !directProjectNeighbor.has(fromNode.id)) {
      directProjectNeighbor.set(fromNode.id, toNode.id);
    } else if (fromNode.kind === 'project' && toNode.kind !== 'project' && !directProjectNeighbor.has(toNode.id)) {
      directProjectNeighbor.set(toNode.id, fromNode.id);
    }
  }

  // Group nodes by parent project / root cluster
  const groups = new Map<string, { title: string; ids: string[] }>();

  for (const n of nodes) {
    if (!positions.has(n.id)) continue;
    let clusterKey: string | null = null;
    let clusterTitle = '';

    if (n.kind === 'project') {
      clusterKey = n.id;
      clusterTitle = n.label;
    } else {
      const kbNode = kbNodesById?.get(n.id);
      if (kbNode?.project_id) {
        clusterKey = kbNode.project_id;
        clusterTitle = projectTitleById.get(kbNode.project_id) || projectLabels?.get(n.id) || '项目分组';
      } else if (directProjectNeighbor.has(n.id)) {
        const pid = directProjectNeighbor.get(n.id)!;
        clusterKey = pid;
        clusterTitle = projectTitleById.get(pid) || byId.get(pid)?.label || '项目分组';
      } else if (projectLabels?.has(n.id)) {
        const pTitle = projectLabels.get(n.id)!;
        clusterKey = projectIdByTitle.get(pTitle) || `proj-label:${pTitle}`;
        clusterTitle = pTitle;
      }
    }

    if (!clusterKey) continue;
    const entry = groups.get(clusterKey) ?? { title: clusterTitle, ids: [] };
    if (!entry.title && clusterTitle) entry.title = clusterTitle;
    entry.ids.push(n.id);
    groups.set(clusterKey, entry);
  }

  // Compute padded smooth bounding box for every cluster with >= 2 sibling nodes
  const hulls: GraphClusterHull[] = [];
  const padX = 28;
  const padTop = 38;
  const padBottom = 22;

  for (const [cid, group] of groups.entries()) {
    if (group.ids.length < 2) continue;
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    for (const nid of group.ids) {
      const p = positions.get(nid);
      if (!p) continue;
      const b = sizes.get(nid) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
      minX = Math.min(minX, p.x - b.width / 2);
      maxX = Math.max(maxX, p.x + b.width / 2);
      minY = Math.min(minY, p.y - b.height / 2);
      maxY = Math.max(maxY, p.y + b.height / 2);
    }
    if (!Number.isFinite(minX)) continue;
    const hullX = minX - padX;
    const hullY = minY - padTop;
    const hullW = maxX - minX + padX * 2;
    const hullH = maxY - minY + padTop + padBottom;
    if (excludeContaminatedHulls) {
      const memberSet = new Set(group.ids);
      let enclosesUnrelated = false;
      for (const other of nodes) {
        if (memberSet.has(other.id)) continue;
        const op = positions.get(other.id);
        if (!op) continue;
        const ob = sizes.get(other.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
        const oLeft = op.x - ob.width / 2;
        const oRight = op.x + ob.width / 2;
        const oTop = op.y - ob.height / 2;
        const oBottom = op.y + ob.height / 2;
        if (oRight > hullX && oLeft < hullX + hullW && oBottom > hullY && oTop < hullY + hullH) {
          enclosesUnrelated = true;
          break;
        }
      }
      if (enclosesUnrelated) continue;
    }
    const tintIndex = stableHash(cid) % HULL_PALETTE.length;
    hulls.push({
      id: cid,
      title: group.title || '项目领地',
      x: hullX,
      y: hullY,
      width: hullW,
      height: hullH,
      nodeIds: group.ids,
      count: group.ids.length,
      tintIndex,
      color: HULL_PALETTE[tintIndex],
    });
  }

  // Largest hulls render first (underneath smaller hulls if nested)
  return hulls.sort((a, b) => b.width * b.height - a.width * a.height);
}
