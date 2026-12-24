import { graphRelation } from './presentation';

export interface PathNodeLike {
  id: string;
  label: string;
}

export interface PathEdgeLike {
  id?: string;
  from: string;
  to: string;
  label?: string;
  relation_label?: string;
  relation?: string;
  primaryRelation?: string;
}

export interface GraphPathStep {
  fromId: string;
  fromLabel: string;
  relationLabel: string;
  toId: string;
  toLabel: string;
}

export interface ShortestGraphPath {
  fromId: string;
  toId: string;
  nodeIds: string[];
  edgeKeys: Set<string>;
  steps: GraphPathStep[];
  hops: number;
}

export function canonicalEdgeKey(a: string, b: string): string {
  return a < b ? `${a}\0${b}` : `${b}\0${a}`;
}

function resolveEdgeRelationLabel(edge: PathEdgeLike): string {
  if (edge.relation_label && edge.relation_label.trim()) return edge.relation_label.trim();
  if (edge.label && edge.label.trim()) return edge.label.trim();
  if (edge.primaryRelation) return graphRelation(edge.primaryRelation);
  if (edge.relation) return graphRelation(edge.relation);
  return '关联';
}

/**
 * Pure undirected BFS shortest-path solver between two nodes in the visible graph.
 * Resilient to cycles, multi-edges, and disconnected subgraphs (returns `null` when unreachable).
 */
export function findShortestGraphPath(
  nodes: readonly PathNodeLike[],
  edges: readonly PathEdgeLike[],
  fromId: string,
  toId: string,
): ShortestGraphPath | null {
  const nodeMap = new Map<string, PathNodeLike>();
  for (const n of nodes) nodeMap.set(n.id, n);
  if (!nodeMap.has(fromId) || !nodeMap.has(toId)) return null;

  if (fromId === toId) {
    return {
      fromId,
      toId,
      nodeIds: [fromId],
      edgeKeys: new Set<string>(),
      steps: [],
      hops: 0,
    };
  }

  const adj = new Map<string, Array<{ peerId: string; edge: PathEdgeLike }>>();
  for (const edge of edges) {
    if (edge.from === edge.to) continue;
    if (!nodeMap.has(edge.from) || !nodeMap.has(edge.to)) continue;
    let fromList = adj.get(edge.from);
    if (!fromList) {
      fromList = [];
      adj.set(edge.from, fromList);
    }
    fromList.push({ peerId: edge.to, edge });

    let toList = adj.get(edge.to);
    if (!toList) {
      toList = [];
      adj.set(edge.to, toList);
    }
    toList.push({ peerId: edge.from, edge });
  }

  const visited = new Set<string>([fromId]);
  const parent = new Map<string, { prevId: string; edge: PathEdgeLike }>();
  const queue: string[] = [fromId];
  let head = 0;
  let found = false;

  while (head < queue.length) {
    const cur = queue[head++];
    const neighbors = adj.get(cur);
    if (!neighbors) continue;
    for (const { peerId, edge } of neighbors) {
      if (visited.has(peerId)) continue;
      visited.add(peerId);
      parent.set(peerId, { prevId: cur, edge });
      if (peerId === toId) {
        found = true;
        break;
      }
      queue.push(peerId);
    }
    if (found) break;
  }

  if (!found) return null;

  const nodeIds: string[] = [];
  const stepEdges: PathEdgeLike[] = [];
  let cursor = toId;
  while (cursor !== fromId) {
    nodeIds.push(cursor);
    const link = parent.get(cursor);
    if (!link) return null;
    stepEdges.push(link.edge);
    cursor = link.prevId;
  }
  nodeIds.push(fromId);
  nodeIds.reverse();
  stepEdges.reverse();

  const edgeKeys = new Set<string>();
  const steps: GraphPathStep[] = [];
  for (let i = 0; i < stepEdges.length; i += 1) {
    const u = nodeIds[i];
    const v = nodeIds[i + 1];
    const edge = stepEdges[i];
    edgeKeys.add(canonicalEdgeKey(u, v));
    if (edge.id) edgeKeys.add(edge.id);
    steps.push({
      fromId: u,
      fromLabel: nodeMap.get(u)?.label ?? u,
      relationLabel: resolveEdgeRelationLabel(edge),
      toId: v,
      toLabel: nodeMap.get(v)?.label ?? v,
    });
  }

  return {
    fromId,
    toId,
    nodeIds,
    edgeKeys,
    steps,
    hops: steps.length,
  };
}
