import type { GraphEdge, GraphNode, KbGraphEdge, KbGraphNode } from '../../bridge';

export interface KindVisual {
  label: string;
  accentLight: string;
  accentDark: string;
  tintLight: string;
  tintDark: string;
  order: number;
}

export const KB_KIND_VISUALS: Record<string, KindVisual> = {
  project: { label: '项目', accentLight: '#0F766E', accentDark: '#34D399', tintLight: 'rgba(15,118,110,0.11)', tintDark: 'rgba(16,185,129,0.18)', order: 1 },
  person: { label: '人物', accentLight: '#3B82F6', accentDark: '#60A5FA', tintLight: 'rgba(59,130,246,0.11)', tintDark: 'rgba(96,165,250,0.18)', order: 2 },
  topic: { label: '主题', accentLight: '#7C3AED', accentDark: '#A78BFA', tintLight: 'rgba(124,58,237,0.11)', tintDark: 'rgba(167,139,250,0.18)', order: 3 },
  decision: { label: '决策', accentLight: '#D97706', accentDark: '#FBBF24', tintLight: 'rgba(217,119,6,0.12)', tintDark: 'rgba(251,191,36,0.18)', order: 4 },
  note: { label: '笔记', accentLight: '#0D9488', accentDark: '#2DD4BF', tintLight: 'rgba(13,148,136,0.11)', tintDark: 'rgba(45,212,191,0.18)', order: 5 },
  event: { label: '事件', accentLight: '#EA580C', accentDark: '#FB923C', tintLight: 'rgba(234,88,12,0.11)', tintDark: 'rgba(251,146,60,0.18)', order: 6 },
  task: { label: '任务', accentLight: '#CA8A04', accentDark: '#FACC15', tintLight: 'rgba(202,138,4,0.12)', tintDark: 'rgba(250,204,21,0.18)', order: 7 },
  fact: { label: '记忆', accentLight: '#9333EA', accentDark: '#C084FC', tintLight: 'rgba(147,51,234,0.11)', tintDark: 'rgba(192,132,252,0.18)', order: 8 },
  document: { label: '文档', accentLight: '#64748B', accentDark: '#94A3B8', tintLight: 'rgba(100,116,139,0.11)', tintDark: 'rgba(148,163,184,0.18)', order: 9 },
  audio: { label: '录音', accentLight: '#64748B', accentDark: '#94A3B8', tintLight: 'rgba(100,116,139,0.11)', tintDark: 'rgba(148,163,184,0.18)', order: 10 },
  transcript: { label: '转录', accentLight: '#64748B', accentDark: '#94A3B8', tintLight: 'rgba(100,116,139,0.11)', tintDark: 'rgba(148,163,184,0.18)', order: 11 },
  image: { label: '图片', accentLight: '#64748B', accentDark: '#94A3B8', tintLight: 'rgba(100,116,139,0.11)', tintDark: 'rgba(148,163,184,0.18)', order: 12 },
  observation: { label: '观察', accentLight: '#EA580C', accentDark: '#FB923C', tintLight: 'rgba(234,88,12,0.11)', tintDark: 'rgba(251,146,60,0.18)', order: 13 },
  source: { label: '资料', accentLight: '#64748B', accentDark: '#94A3B8', tintLight: 'rgba(100,116,139,0.11)', tintDark: 'rgba(148,163,184,0.18)', order: 14 },
};

export const LEGEND_KINDS = ['project', 'person', 'topic', 'decision', 'note', 'event', 'document'] as const;

export const CREATABLE_NODE_KINDS = [
  { value: 'project', label: '项目' },
  { value: 'person', label: '人物' },
  { value: 'topic', label: '主题' },
  { value: 'decision', label: '决策' },
  { value: 'note', label: '笔记' },
] as const;

export const RELATION_PRESETS = [
  { relation: 'project', label: '属于项目' },
  { relation: 'owner', label: '负责' },
  { relation: 'participant', label: '参与' },
  { relation: 'depends_on', label: '依赖' },
  { relation: 'decision', label: '决策' },
  { relation: 'related_work', label: '关联' },
] as const;

export function kindVisual(kind: string): KindVisual {
  return KB_KIND_VISUALS[kind] ?? KB_KIND_VISUALS.source;
}

export function stripDatePrefix(rawName: string): { displayName: string; datePrefix: string } {
  const m = rawName.match(/^(\d{4}-\d{2}-\d{2})[_\-\s]+(.+)$/);
  if (m && m[2].trim().length >= 2) {
    return { displayName: m[2].trim(), datePrefix: m[1] };
  }
  const m2 = rawName.match(/^(\d{2})_(.+)$/);
  if (m2 && m2[2].trim().length >= 3) {
    return { displayName: m2[2].trim(), datePrefix: '' };
  }
  return { displayName: rawName, datePrefix: '' };
}

export function parseCsvTags(input: string): string[] {
  return input
    .split(/[,，、;\s]+/)
    .map(s => s.trim())
    .filter((s, idx, arr) => s.length > 0 && arr.indexOf(s) === idx);
}

export function kbNodeToGraphNode(node: KbGraphNode): GraphNode {
  const availability = node.kind === 'person'
    ? (node.entity || node.id.startsWith('entity:')
      ? 'user_confirmed'
      : node.id.startsWith('person-mention:')
        ? 'unconfirmed'
        : (node.availability || (node.verified ? 'available' : 'unconfirmed')))
    : (node.availability || (node.verified ? 'available' : 'unconfirmed'));
  return {
    id: node.id,
    kind: node.kind,
    label: node.label,
    entity: node.entity ?? null,
    source: node.source ?? null,
    revision: null,
    time_label: node.time_label ?? null,
    availability,
  };
}

export function kbEdgeToGraphEdge(edge: KbGraphEdge): GraphEdge {
  const rawLabel = (edge.relation_label || '').trim();
  const relation = rawLabel && /[\u4e00-\u9fff]/.test(rawLabel) ? rawLabel : (edge.relation || rawLabel);
  return {
    from: edge.from,
    to: edge.to,
    relation,
    evidence_key: edge.evidence_key,
    status: edge.status,
  };
}
