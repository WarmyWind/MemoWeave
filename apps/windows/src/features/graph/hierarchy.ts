import type { GraphNode, MemoryGraph } from '../../bridge';
import { isPendingGraphEdge, isPendingGraphNode, isWorkGraphRelation } from './presentation';

type Edge = MemoryGraph['edges'][number];
export const unassignedGroup = 'overview:unassigned';

export type GroupStats = {
  events: number;
  people: number;
  sources: number;
  tasks: number;
  facts: number;
};

export type GraphGroup = {
  node: GraphNode;
  members: Map<string, boolean>;
  stats: GroupStats;
};

type ProjectLink = {
  from: string;
  to: string;
  relation: 'related_work' | 'shared_evidence';
  evidence: string;
  pending: boolean;
};

const expandable = new Set(['event', 'observation', 'fact', 'task', 'decision', 'topic', 'note']);
const sharedEvidence = new Set(['observation', 'document', 'audio', 'transcript', 'image', 'source']);
const sourceKinds = new Set(['document', 'audio', 'transcript', 'image', 'source']);

function computeStats(memberIds: Iterable<string>, byId: Map<string, GraphNode>): GroupStats {
  const stats: GroupStats = { events: 0, people: 0, sources: 0, tasks: 0, facts: 0 };
  for (const id of memberIds) {
    const node = byId.get(id);
    if (!node) continue;
    if (node.kind === 'event' || node.kind === 'decision' || node.kind === 'topic' || node.kind === 'note') stats.events += 1;
    else if (node.kind === 'person') stats.people += 1;
    else if (node.kind === 'task') stats.tasks += 1;
    else if (node.kind === 'fact') stats.facts += 1;
    else if (sourceKinds.has(node.kind)) stats.sources += 1;
  }
  return stats;
}

export function graphHierarchy(nodes: GraphNode[], edges: Edge[]) {
  const byId = new Map(nodes.map(node => [node.id, node]));
  const neighbors = new Map<string, { node: GraphNode; edge: Edge }[]>();
  for (const edge of edges) {
    const from = byId.get(edge.from);
    const to = byId.get(edge.to);
    if (!from || !to) continue;
    if (!neighbors.has(from.id)) neighbors.set(from.id, []);
    if (!neighbors.has(to.id)) neighbors.set(to.id, []);
    neighbors.get(from.id)!.push({ node: to, edge });
    neighbors.get(to.id)!.push({ node: from, edge });
  }

  const groups = new Map<string, GraphGroup>();
  const memberships = new Map<string, { group: string; pending: boolean }[]>();
  for (const project of nodes.filter(node => node.kind === 'project')) {
    const members = new Map<string, boolean>();
    const queue = (neighbors.get(project.id) ?? [])
      .filter(({ node, edge }) => node.kind !== 'project' && (edge.relation === 'project' || edge.relation === 'participant' || edge.relation === 'decision' || edge.relation === 'related_work'))
      .map(({ node, edge }) => ({ node, pending: isPendingGraphEdge(edge) || isPendingGraphNode(node), depth: 0 }));
    for (const { node, pending, depth } of queue) {
      const known = members.get(node.id);
      if (known === false || known === pending) continue;
      members.set(node.id, pending);
      if (depth === 2 || !expandable.has(node.kind)) continue;
      for (const { node: peer, edge } of neighbors.get(node.id) ?? []) {
        if (peer.kind === 'project' || peer.kind === 'event' || edge.relation === 'co_participant') continue;
        queue.push({ node: peer, pending: pending || isPendingGraphEdge(edge) || isPendingGraphNode(peer), depth: depth + 1 });
      }
    }
    groups.set(project.id, { node: project, members, stats: computeStats(members.keys(), byId) });
    for (const [id, pending] of members) {
      if (!memberships.has(id)) memberships.set(id, []);
      memberships.get(id)!.push({ group: project.id, pending });
    }
  }

  const unassigned = nodes.filter(node => node.kind !== 'project' && !memberships.has(node.id));
  if (unassigned.length) {
    const members = new Map(unassigned.map(node => [node.id, isPendingGraphNode(node)]));
    groups.set(unassignedGroup, {
      node: {
        id: unassignedGroup, kind: 'event', label: '未归项目的记录', entity: null,
        source: null, revision: null, time_label: null, availability: 'available',
      },
      members,
      stats: computeStats(members.keys(), byId),
    });
    for (const node of unassigned) memberships.set(node.id, [{ group: unassignedGroup, pending: isPendingGraphNode(node) }]);
  }

  const links = new Map<string, ProjectLink>();
  function connect(left: string, right: string, relation: ProjectLink['relation'], evidence: string, pending: boolean) {
    if (left === right) return;
    const [from, to] = [left, right].sort();
    const key = JSON.stringify([from, to]);
    const previous = links.get(key);
    if (!previous || (previous.pending && !pending) ||
      (previous.pending === pending && relation === 'related_work')) {
      links.set(key, { from, to, relation, evidence, pending });
    }
  }

  for (const edge of edges) {
    if (!isWorkGraphRelation(edge.relation)) continue;
    for (const left of memberships.get(edge.from) ?? []) {
      for (const right of memberships.get(edge.to) ?? []) {
        const content = `${byId.get(edge.from)?.label} 与 ${byId.get(edge.to)?.label}`;
        connect(left.group, right.group, 'related_work', content, left.pending || right.pending || isPendingGraphEdge(edge));
      }
    }
  }
  for (const node of nodes) {
    if (!sharedEvidence.has(node.kind)) continue;
    const owners = memberships.get(node.id) ?? [];
    for (let first = 0; first < owners.length; first += 1) {
      for (const second of owners.slice(first + 1)) {
        connect(owners[first].group, second.group, 'shared_evidence', node.label, owners[first].pending || second.pending);
      }
    }
  }

  return { groups, links: [...links.values()] };
}

export function overviewEdges(links: ReturnType<typeof graphHierarchy>['links']): Edge[] {
  return links.slice(0, 600).map(link => ({
    from: link.from,
    to: link.to,
    relation: link.relation,
    evidence_key: link.evidence,
    status: link.pending ? 'candidate_scope' : 'available',
  }));
}
