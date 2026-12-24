import type { KbGraphNode } from '../../bridge';

export interface CollapsibleNodeLike {
  id: string;
  kind: string;
  label?: string;
  project_id?: string | null;
}

export interface CollapsibleEdgeLike {
  id?: string;
  from: string;
  to: string;
  relation?: string;
  relation_label?: string;
  evidence_key?: string;
  status?: string;
}

export interface CollapsedClustersResult<
  TNode extends CollapsibleNodeLike,
  TEdge extends CollapsibleEdgeLike,
> {
  nodes: TNode[];
  edges: TEdge[];
  collapsedCounts: Map<string, number>;
  collapsibleCounts: Map<string, number>;
  childrenByProject: Map<string, Set<string>>;
  hiddenNodeIds: Set<string>;
}

const STRONG_AFFILIATION_RELATIONS = new Set([
  'belongs_to',
  'part_of',
  'project',
  'meeting_of',
  'reference_for',
]);

const AFFILIATION_RELATIONS = new Set([
  ...STRONG_AFFILIATION_RELATIONS,
  'participant',
  'owner',
  'depends_on',
  'decision',
  'related_work',
  'produces',
  'involves',
  'mentions',
  'related',
  'related_to',
  'member_of',
  'about',
]);

/**
 * Computes which non-project nodes belong to each visible Project node, aligned with `layoutCluster`:
 * 1. Explicit `project_id === pId` (either on the node itself or via `kbNodesById`), OR
 * 2. Unique 1-hop structural affiliation (`belongs_to` / `part_of` / `project` / `meeting_of` / `reference_for`)
 *    to visible Project `pId`, OR
 * 3. Unique 1-hop project-member edge (`participant`, `owner`, `depends_on`, `decision`, `related_work`,
 *    `produces`, `involves`, `mentions`, etc.) to a single visible Project `pId`.
 * Other `project` nodes are never collapsed into a project cluster.
 */
export function computeProjectCollapsibleChildren<
  TNode extends CollapsibleNodeLike,
  TEdge extends CollapsibleEdgeLike,
>(
  nodes: readonly TNode[],
  edges: readonly TEdge[],
  kbNodesById?: ReadonlyMap<string, Pick<KbGraphNode, 'id' | 'project_id' | 'kind'>>,
): Map<string, Set<string>> {
  const projectIds = new Set<string>();
  const nodeById = new Map<string, TNode>();
  for (const n of nodes) {
    nodeById.set(n.id, n);
    if (n.kind === 'project') projectIds.add(n.id);
  }

  const childrenByProject = new Map<string, Set<string>>();
  for (const pId of projectIds) {
    childrenByProject.set(pId, new Set<string>());
  }
  if (projectIds.size === 0) return childrenByProject;

  // Collect direct 1-hop Project parents per non-project node
  const strongEdgeParents = new Map<string, Set<string>>();
  const memberEdgeParents = new Map<string, Set<string>>();
  for (const edge of edges) {
    if (edge.from === edge.to) continue;
    const rel = (edge.relation ?? '').trim().toLowerCase();
    if (rel && !AFFILIATION_RELATIONS.has(rel)) continue;
    const fromIsProj = projectIds.has(edge.from);
    const toIsProj = projectIds.has(edge.to);
    if (fromIsProj === toIsProj) continue;
    const childId = fromIsProj ? edge.to : edge.from;
    const parentId = fromIsProj ? edge.from : edge.to;
    if (!nodeById.has(childId)) continue;

    let memberSet = memberEdgeParents.get(childId);
    if (!memberSet) {
      memberSet = new Set<string>();
      memberEdgeParents.set(childId, memberSet);
    }
    memberSet.add(parentId);

    if (!rel || STRONG_AFFILIATION_RELATIONS.has(rel)) {
      let strongSet = strongEdgeParents.get(childId);
      if (!strongSet) {
        strongSet = new Set<string>();
        strongEdgeParents.set(childId, strongSet);
      }
      strongSet.add(parentId);
    }
  }

  for (const n of nodes) {
    if (projectIds.has(n.id)) continue;
    const explicitProjectId = n.project_id ?? kbNodesById?.get(n.id)?.project_id ?? null;
    if (explicitProjectId && projectIds.has(explicitProjectId)) {
      childrenByProject.get(explicitProjectId)!.add(n.id);
      continue;
    }
    const strongCandidates = strongEdgeParents.get(n.id);
    if (strongCandidates && strongCandidates.size === 1) {
      const [onlyStrongParent] = strongCandidates;
      childrenByProject.get(onlyStrongParent)!.add(n.id);
      continue;
    }
    const memberCandidates = memberEdgeParents.get(n.id);
    if (memberCandidates && memberCandidates.size === 1) {
      const [onlyMemberParent] = memberCandidates;
      childrenByProject.get(onlyMemberParent)!.add(n.id);
    }
  }

  return childrenByProject;
}

/**
 * Pure helper that collapses selected Project clusters:
 * - Hides affiliated children of every collapsed Project,
 * - Records `collapsedCounts` (`Map<projectId, hiddenChildCount>`),
 * - Redirects cross-project edges cleanly onto the collapsed Project node and removes internal self-loops.
 */
export function applyCollapsedClusters<
  TNode extends CollapsibleNodeLike,
  TEdge extends CollapsibleEdgeLike,
>(
  nodes: readonly TNode[],
  edges: readonly TEdge[],
  collapsedProjectIds: ReadonlySet<string>,
  options?: {
    kbNodesById?: ReadonlyMap<string, Pick<KbGraphNode, 'id' | 'project_id' | 'kind'>>;
  },
): CollapsedClustersResult<TNode, TEdge> {
  const childrenByProject = computeProjectCollapsibleChildren(nodes, edges, options?.kbNodesById);
  const collapsibleCounts = new Map<string, number>();
  for (const [pId, kids] of childrenByProject) {
    if (kids.size > 0) collapsibleCounts.set(pId, kids.size);
  }

  if (collapsedProjectIds.size === 0) {
    return {
      nodes: [...nodes],
      edges: [...edges],
      collapsedCounts: new Map<string, number>(),
      collapsibleCounts,
      childrenByProject,
      hiddenNodeIds: new Set<string>(),
    };
  }

  const hiddenNodeIds = new Set<string>();
  const redirectMap = new Map<string, string>();
  const collapsedCounts = new Map<string, number>();

  for (const pId of collapsedProjectIds) {
    const kids = childrenByProject.get(pId);
    if (!kids || kids.size === 0) continue;
    collapsedCounts.set(pId, kids.size);
    for (const childId of kids) {
      hiddenNodeIds.add(childId);
      redirectMap.set(childId, pId);
    }
  }

  const visibleNodes = nodes.filter(n => !hiddenNodeIds.has(n.id));
  const visibleIdSet = new Set(visibleNodes.map(n => n.id));
  const redirectedEdges: TEdge[] = [];
  const seenRedirectKeys = new Set<string>();

  for (const edge of edges) {
    const nextFrom = redirectMap.get(edge.from) ?? edge.from;
    const nextTo = redirectMap.get(edge.to) ?? edge.to;
    if (nextFrom === nextTo) continue;
    if (!visibleIdSet.has(nextFrom) || !visibleIdSet.has(nextTo)) continue;

    const wasRedirected = nextFrom !== edge.from || nextTo !== edge.to;
    if (wasRedirected) {
      const [a, b] = nextFrom < nextTo ? [nextFrom, nextTo] : [nextTo, nextFrom];
      const rel = edge.relation ?? edge.relation_label ?? 'related';
      const dedupeKey = `${a}\0${b}\0${rel}`;
      if (seenRedirectKeys.has(dedupeKey)) continue;
      seenRedirectKeys.add(dedupeKey);
      redirectedEdges.push({
        ...edge,
        from: nextFrom,
        to: nextTo,
      });
    } else {
      redirectedEdges.push(edge);
    }
  }

  return {
    nodes: visibleNodes,
    edges: redirectedEdges,
    collapsedCounts,
    collapsibleCounts,
    childrenByProject,
    hiddenNodeIds,
  };
}
