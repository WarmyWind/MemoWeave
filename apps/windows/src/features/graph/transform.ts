import type { GraphNode, MemoryGraph } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import { graphRelation, isPendingGraphEdge, isWorkGraphRelation } from './presentation';

type Edge = MemoryGraph['edges'][number];

const SOURCE_KINDS = new Set(['document', 'audio', 'transcript', 'image', 'source']);

const RELATION_PRIORITY: Record<string, number> = {
  work_requirement: 100,
  work_action: 98,
  work_product: 96,
  work_feedback: 94,
  work_change: 92,
  related_work: 90,
  assigned_by: 82,
  assigned_to: 80,
  speaker: 76,
  participant: 74,
  co_participant: 72,
  task: 66,
  project: 64,
  confirmed_fact: 60,
  subject: 56,
  candidate_fact: 48,
  version_candidate: 44,
  historical_fact: 40,
  mentioned_in: 36,
  evidence: 24,
  observed_in: 20,
  shared_evidence: 18,
};

export interface AggregatedEdge {
  id: string;
  from: string;
  to: string;
  primaryRelation: string;
  count: number;
  pending: boolean;
  isWorkLink: boolean;
  label: string;
  rawEdges: Edge[];
}

export interface SimplifiedGraph {
  nodes: GraphNode[];
  edges: Edge[];
  aggregatedEdges: AggregatedEdge[];
  sourceCounts: Map<string, number>;
  collapsedCount: number;
  hiddenSourceCount: number;
  autoRevealedSources: boolean;
  totalAttachedSources: number;
}

export function aggregateGraphEdges(
  visibleIds: ReadonlySet<string>,
  edges: readonly Edge[],
): AggregatedEdge[] {
  const buckets = new Map<string, Edge[]>();
  for (const edge of edges) {
    if (edge.from === edge.to || !visibleIds.has(edge.from) || !visibleIds.has(edge.to)) continue;
    const [a, b] = edge.from < edge.to ? [edge.from, edge.to] : [edge.to, edge.from];
    const key = `${a}\0${b}`;
    let list = buckets.get(key);
    if (!list) {
      list = [];
      buckets.set(key, list);
    }
    list.push(edge);
  }

  const aggregated: AggregatedEdge[] = [];
  for (const [key, rawEdges] of buckets) {
    const sorted = [...rawEdges].sort((left, right) => {
      const lp = RELATION_PRIORITY[left.relation] ?? 10;
      const rp = RELATION_PRIORITY[right.relation] ?? 10;
      if (rp !== lp) return rp - lp;
      const lPend = isPendingGraphEdge(left) ? 1 : 0;
      const rPend = isPendingGraphEdge(right) ? 1 : 0;
      return lPend - rPend;
    });
    const lead = sorted[0];
    const uniqueRelations = new Set(rawEdges.map(e => graphRelation(e.relation)));
    const baseLabel = graphRelation(lead.relation);
    const label = uniqueRelations.size > 1
      ? `${baseLabel}等 ${rawEdges.length} 项`
      : rawEdges.length > 1
        ? `${baseLabel} ×${rawEdges.length}`
        : baseLabel;
    aggregated.push({
      id: `agg-${key}`,
      from: lead.from,
      to: lead.to,
      primaryRelation: lead.relation,
      count: rawEdges.length,
      pending: rawEdges.every(isPendingGraphEdge),
      isWorkLink: rawEdges.some(e => isWorkGraphRelation(e.relation)),
      label,
      rawEdges: sorted,
    });
  }
  return aggregated;
}

function pickDiverseSources(
  sourceIds: ReadonlySet<string>,
  byId: ReadonlyMap<string, GraphNode>,
  cap: number,
): string[] {
  const candidates = [...sourceIds]
    .map(id => byId.get(id))
    .filter((node): node is GraphNode => !!node);
  if (!Number.isFinite(cap) || candidates.length <= cap) {
    return candidates.map(n => n.id);
  }
  const buckets = new Map<string, GraphNode[]>();
  for (const node of candidates) {
    const { folder } = splitSourcePath(node.label);
    const key = folder || '根目录';
    let list = buckets.get(key);
    if (!list) {
      list = [];
      buckets.set(key, list);
    }
    list.push(node);
  }
  for (const list of buckets.values()) {
    list.sort((a, b) =>
      (b.time_label ?? '').localeCompare(a.time_label ?? '')
      || a.label.localeCompare(b.label, 'zh-CN'));
  }
  const orderedBuckets = [...buckets.entries()]
    .sort(([a], [b]) => a.localeCompare(b, 'zh-CN'))
    .map(([, list]) => list);
  const picked: string[] = [];
  let round = 0;
  while (picked.length < cap) {
    let pushed = false;
    for (const list of orderedBuckets) {
      if (round < list.length) {
        picked.push(list[round].id);
        pushed = true;
        if (picked.length >= cap) break;
      }
    }
    if (!pushed) break;
    round += 1;
  }
  return picked;
}

export function simplifyGraphView(
  inputNodes: readonly GraphNode[],
  inputEdges: readonly Edge[],
  options: {
    collapseObservations: boolean;
    foldLeafSources: boolean;
    focusCenter?: string;
    sourceCap?: number;
    expandSourcesFor?: string | null;
    expandAllSources?: boolean;
    autoRevealWhenSparse?: boolean;
  },
): SimplifiedGraph {
  let nodes = [...inputNodes];
  let edges = [...inputEdges];
  const byId = new Map(nodes.map(n => [n.id, n]));
  let collapsedCount = 0;

  if (options.collapseObservations) {
    const adj = new Map<string, { peer: string; edge: Edge }[]>();
    for (const edge of edges) {
      if (!byId.has(edge.from) || !byId.has(edge.to)) continue;
      if (!adj.has(edge.from)) adj.set(edge.from, []);
      if (!adj.has(edge.to)) adj.set(edge.to, []);
      adj.get(edge.from)!.push({ peer: edge.to, edge });
      adj.get(edge.to)!.push({ peer: edge.from, edge });
    }

    const collapsedIds = new Set<string>();
    const bridgedEdges: Edge[] = [];
    const seenBridges = new Set<string>();

    for (const node of nodes) {
      if (node.kind !== 'observation' || node.id === options.focusCenter) continue;
      const links = adj.get(node.id) ?? [];
      const eventIds = [...new Set(
        links
          .map(item => item.peer)
          .filter(id => byId.get(id)?.kind === 'event'),
      )];
      if (!eventIds.length) continue;

      collapsedIds.add(node.id);
      collapsedCount += 1;
      for (const { peer, edge } of links) {
        if (byId.get(peer)?.kind === 'event' || collapsedIds.has(peer)) continue;
        for (const eventId of eventIds) {
          if (peer === eventId) continue;
          const from = edge.from === node.id ? eventId : edge.from;
          const to = edge.to === node.id ? eventId : edge.to;
          if (from === to) continue;
          const dedup = `${from}\0${to}\0${edge.relation}\0${edge.evidence_key}`;
          if (!seenBridges.has(dedup)) {
            seenBridges.add(dedup);
            bridgedEdges.push({ ...edge, from, to });
          }
        }
      }
    }

    if (collapsedIds.size > 0) {
      nodes = nodes.filter(n => !collapsedIds.has(n.id));
      const kept = new Set(nodes.map(n => n.id));
      edges = [
        ...edges.filter(e => kept.has(e.from) && kept.has(e.to)),
        ...bridgedEdges.filter(e => kept.has(e.from) && kept.has(e.to)),
      ];
    }
  }

  const sourceCounts = new Map<string, number>();
  let hiddenSourceCount = 0;
  let autoRevealedSources = false;
  let totalAttachedSources = 0;

  if (options.foldLeafSources) {
    const remainingIds = new Set(nodes.map(n => n.id));
    const hasNonSource = nodes.some(n => !SOURCE_KINDS.has(n.kind));
    if (hasNonSource) {
      const hiddenSources = new Set<string>();
      const attachments = new Map<string, Set<string>>();
      for (const node of nodes) {
        if (SOURCE_KINDS.has(node.kind) && node.id !== options.focusCenter) {
          hiddenSources.add(node.id);
        }
      }
      totalAttachedSources = hiddenSources.size;
      if (hiddenSources.size > 0) {
        for (const edge of edges) {
          if (!remainingIds.has(edge.from) || !remainingIds.has(edge.to)) continue;
          const fromHidden = hiddenSources.has(edge.from);
          const toHidden = hiddenSources.has(edge.to);
          if (fromHidden === toHidden) continue;
          const ownerId = fromHidden ? edge.to : edge.from;
          const sourceId = fromHidden ? edge.from : edge.to;
          let attached = attachments.get(ownerId);
          if (!attached) {
            attached = new Set();
            attachments.set(ownerId, attached);
          }
          attached.add(sourceId);
        }

        const coreEdges = edges.filter(
          e => remainingIds.has(e.from) && remainingIds.has(e.to)
            && !hiddenSources.has(e.from) && !hiddenSources.has(e.to) && e.from !== e.to,
        );
        const focalHasCoreEdges = options.focusCenter
          ? coreEdges.some(e => e.from === options.focusCenter || e.to === options.focusCenter)
          : coreEdges.length > 0;

        let revealedOwnerId: string | null = null;
        if (options.expandSourcesFor && attachments.has(options.expandSourcesFor)) {
          revealedOwnerId = options.expandSourcesFor;
        } else if (options.autoRevealWhenSparse && !focalHasCoreEdges) {
          if (options.focusCenter && (attachments.get(options.focusCenter)?.size ?? 0) > 0) {
            revealedOwnerId = options.focusCenter;
          } else {
            let bestOwner: string | null = null;
            let bestSize = 0;
            for (const [ownerId, attached] of attachments) {
              if (attached.size > bestSize) {
                bestSize = attached.size;
                bestOwner = ownerId;
              }
            }
            revealedOwnerId = bestOwner;
          }
          if (revealedOwnerId) autoRevealedSources = true;
        }

        if (options.expandAllSources) {
          hiddenSources.clear();
          autoRevealedSources = true;
        } else if (revealedOwnerId) {
          const cap = options.sourceCap ?? 12;
          const nodeById = new Map(nodes.map(n => [n.id, n]));
          const ownerSources = attachments.get(revealedOwnerId);
          if (ownerSources) {
            const toReveal = pickDiverseSources(ownerSources, nodeById, cap);
            for (const sourceId of toReveal) hiddenSources.delete(sourceId);
          }
          // If user raised sourceCap beyond this single owner's sources, reveal remaining owners' sources too
          if (cap > (ownerSources?.size ?? 0) && hiddenSources.size > 0) {
            const remainingBudget = Number.isFinite(cap) ? Math.max(0, cap - (ownerSources?.size ?? 0)) : Infinity;
            const more = pickDiverseSources(hiddenSources, nodeById, remainingBudget);
            for (const sourceId of more) hiddenSources.delete(sourceId);
          }
        }

        for (const [ownerId, attached] of attachments) {
          let stillHidden = 0;
          for (const sourceId of attached) {
            if (hiddenSources.has(sourceId)) stillHidden += 1;
          }
          if (stillHidden > 0) sourceCounts.set(ownerId, stillHidden);
        }
        hiddenSourceCount = hiddenSources.size;
        nodes = nodes.filter(n => !hiddenSources.has(n.id));
        const visibleIds = new Set(nodes.map(n => n.id));
        edges = edges.filter(e => visibleIds.has(e.from) && visibleIds.has(e.to));
      }
    }
  } else {
    totalAttachedSources = nodes.filter(n => SOURCE_KINDS.has(n.kind) && n.id !== options.focusCenter).length;
  }

  const visibleIds = new Set(nodes.map(n => n.id));
  const aggregatedEdges = aggregateGraphEdges(visibleIds, edges);
  return {
    nodes,
    edges,
    aggregatedEdges,
    sourceCounts,
    collapsedCount,
    hiddenSourceCount,
    autoRevealedSources,
    totalAttachedSources,
  };
}
