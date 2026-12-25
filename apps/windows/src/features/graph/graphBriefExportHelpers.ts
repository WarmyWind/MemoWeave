import type { GraphNode, KbGraphNode } from '../../bridge';

export type GraphQuickKind = 'all' | 'project' | 'person' | 'decision' | 'task';

export const GRAPH_QUICK_KIND_PILLS: readonly { kind: GraphQuickKind; label: string }[] = [
  { kind: 'all', label: '全部' },
  { kind: 'project', label: '项目' },
  { kind: 'person', label: '人物' },
  { kind: 'decision', label: '决策' },
  { kind: 'task', label: '任务' },
];

export type QuickKindCounts = Record<GraphQuickKind, number>;

export function countNodesByQuickKind(nodes: readonly { kind: string }[]): QuickKindCounts {
  const counts: QuickKindCounts = {
    all: nodes.length,
    project: 0,
    person: 0,
    decision: 0,
    task: 0,
  };
  for (const n of nodes) {
    if (n.kind === 'project') counts.project += 1;
    else if (n.kind === 'person') counts.person += 1;
    else if (n.kind === 'decision') counts.decision += 1;
    else if (n.kind === 'task') counts.task += 1;
  }
  return counts;
}

const SECTION_DEFS: readonly { key: string; title: string; kinds: readonly string[] }[] = [
  { key: 'project', title: '核心项目', kinds: ['project'] },
  { key: 'person', title: '关键人物', kinds: ['person'] },
  { key: 'decision', title: '关键决策', kinds: ['decision'] },
  { key: 'task', title: '待办与任务', kinds: ['task'] },
  { key: 'other', title: '专题与资料', kinds: ['topic', 'note', 'document', 'event', 'observation', 'fact'] },
];

function clipText(raw: string, maxChars = 96): string {
  const clean = raw.replace(/\s+/g, ' ').trim();
  if (!clean) return '';
  const chars = Array.from(clean);
  return chars.length > maxChars ? `${chars.slice(0, maxChars).join('')}…` : clean;
}

export interface SubgraphBriefEdge {
  from: string;
  to: string;
  relation?: string;
  relation_label?: string;
  label?: string;
  status?: string;
}

export interface SubgraphBriefInput {
  nodes: readonly Pick<GraphNode, 'id' | 'kind' | 'label'>[];
  edges: readonly SubgraphBriefEdge[];
  kbNodeMap?: ReadonlyMap<string, Pick<KbGraphNode, 'id' | 'label' | 'summary' | 'tags' | 'kind'>>;
  scopeLabel?: string;
  dateStr?: string;
}

export function buildSubgraphBriefMarkdown(input: SubgraphBriefInput): string {
  const { nodes, edges, kbNodeMap, dateStr } = input;
  const scopeLabel = input.scopeLabel?.trim() || '核心脉络视图';
  const lines: string[] = [
    `# 知识脉络简报 · ${scopeLabel}`,
    '',
    `> 共 ${nodes.length} 个节点 · ${edges.length} 条关联${dateStr ? ` · ${dateStr}` : ''}`,
    '',
  ];

  const labelById = new Map<string, string>();
  for (const n of nodes) {
    const label = (kbNodeMap?.get(n.id)?.label || n.label || '').trim();
    if (label) labelById.set(n.id, label);
  }

  const assigned = new Set<string>();
  for (const sec of SECTION_DEFS) {
    const group = nodes.filter(n => !assigned.has(n.id) && sec.kinds.includes(n.kind));
    if (!group.length) continue;
    lines.push(`## ${sec.title}（${group.length}）`);
    for (const n of group.slice(0, 16)) {
      assigned.add(n.id);
      const kb = kbNodeMap?.get(n.id);
      const label = (kb?.label || n.label || '').trim() || '未命名节点';
      const summary = kb?.summary ? clipText(kb.summary, 88) : '';
      const cleanTags = (kb?.tags ?? []).filter(t => t && !t.startsWith('__')).slice(0, 3);
      const tagSuffix = cleanTags.length ? ` [${cleanTags.join(' / ')}]` : '';
      lines.push(summary ? `- **${label}**${tagSuffix}：${summary}` : `- **${label}**${tagSuffix}`);
    }
    if (group.length > 16) {
      lines.push(`- …其余 ${group.length - 16} 项请回知识图谱查看`);
    }
    lines.push('');
  }

  const remaining = nodes.filter(n => !assigned.has(n.id));
  if (remaining.length > 0) {
    lines.push(`## 其他关联节点（${remaining.length}）`);
    for (const n of remaining.slice(0, 12)) {
      const kb = kbNodeMap?.get(n.id);
      const label = (kb?.label || n.label || '').trim() || '未命名节点';
      const summary = kb?.summary ? clipText(kb.summary, 80) : '';
      lines.push(summary ? `- **${label}**：${summary}` : `- **${label}**`);
    }
    lines.push('');
  }

  const seenEdge = new Set<string>();
  const edgeLines: string[] = [];
  for (const e of edges) {
    if (e.from === e.to) continue;
    const fromLabel = labelById.get(e.from);
    const toLabel = labelById.get(e.to);
    if (!fromLabel || !toLabel) continue;
    const rel = (e.relation_label || e.label || e.relation || '关联').trim();
    const dedupeKey = `${fromLabel}\0${rel}\0${toLabel}`;
    if (seenEdge.has(dedupeKey)) continue;
    seenEdge.add(dedupeKey);
    const pendingTag = e.status === 'pending' ? '（待核对）' : '';
    edgeLines.push(`- ${fromLabel} —[${rel}]→ ${toLabel}${pendingTag}`);
  }

  if (edgeLines.length > 0) {
    lines.push(`## 关键关联脉络（${edgeLines.length}）`);
    for (const line of edgeLines.slice(0, 24)) {
      lines.push(line);
    }
    if (edgeLines.length > 24) {
      lines.push(`- …其余 ${edgeLines.length - 24} 条关联请回知识图谱查看`);
    }
    lines.push('');
  }

  return lines.join('\n').trim();
}
