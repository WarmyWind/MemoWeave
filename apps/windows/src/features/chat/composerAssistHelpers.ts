import type { KbGraphNode } from '../../kbContracts';

export interface ComposerSlashWorkflow {
  id: string;
  command: string;
  label: string;
  description: string;
  badge: string;
  template: string;
  aliases: string[];
}

export interface ComposerTriggerMatch {
  kind: 'slash' | 'mention';
  start: number;
  end: number;
  query: string;
}

export interface ComposerMentionCandidate {
  id: string;
  label: string;
  kind: string;
  kindLabel: string;
  summary: string;
  aliases: string[];
  tags: string[];
  evidenceCount: number;
}

export const COMPOSER_SLASH_WORKFLOWS: readonly ComposerSlashWorkflow[] = [
  {
    id: 'daily_review',
    command: '/今日复盘',
    label: '今日复盘',
    description: '汇总今天的关键进展、会议结论与明日优先待办',
    badge: '日常复盘',
    template: '请帮我做今日工作复盘：汇总今天的关键进展、会议结论、已完成事项，以及明天最需要优先推进的待办。',
    aliases: ['today', 'daily', 'review', 'fupan', '复盘', '日报', '今日'],
  },
  {
    id: 'recent_progress',
    command: '/近期推进',
    label: '近期推进',
    description: '梳理近期活跃项目的进展、关键节点与当前阻塞',
    badge: '项目脉络',
    template: '请梳理我近期正在推进的核心项目进展、关键里程碑节点，以及当前最值得关注的阻塞与风险。',
    aliases: ['recent', 'progress', 'project', 'tuijin', '推进', '进展', '近期'],
  },
  {
    id: 'commitments_todos',
    command: '/承诺与待办梳理',
    label: '承诺与待办梳理',
    description: '从文档、会议与语音记录中提取未完成承诺与交办项',
    badge: '行动清单',
    template: '请从近期的文档、会议和语音记录中，梳理所有未完成的承诺、交办事项与待办清单，并标明负责人与时间线索。',
    aliases: ['todo', 'task', 'commitment', 'action', 'daiban', 'chengnuo', '承诺', '待办', '交办'],
  },
  {
    id: 'decision_evolution',
    command: '/决策变化回顾',
    label: '决策变化回顾',
    description: '对比方案原定结论与最新决议的演进与分歧点',
    badge: '决策演进',
    template: '请回顾并对比近期各项目的关键决策演进：哪些方案从原定结论更新为了最新决议，是否存在尚未消除的分歧。',
    aliases: ['decision', 'evolution', 'change', 'juece', 'bianhua', '决策', '变更', '演进', '对比'],
  },
  {
    id: 'cross_modal_compare',
    command: '/跨源资料对比',
    label: '跨源资料对比',
    description: '结合文档、会议语音与屏幕记录做跨模态佐证对比',
    badge: '跨源佐证',
    template: '请结合本地文档、会议语音与工作窗口记录进行跨源佐证对比，列出不同来源的共同结论与细节差异。',
    aliases: ['compare', 'cross', 'modal', 'duibi', 'kuayuan', '跨源', '资料', '佐证'],
  },
  {
    id: 'meeting_minutes',
    command: '/会议纪要提炼',
    label: '会议纪要提炼',
    description: '提炼近期会议的核心议题、决议结论与分工行动项',
    badge: '会议沉淀',
    template: '请提炼最近一次相关会议的核心议题、明确决议、分工行动项及后续跟进时间节点。',
    aliases: ['meeting', 'minutes', 'summary', 'huiyi', 'jiyao', '会议', '纪要'],
  },
];

const ENTITY_KIND_LABELS: Record<string, string> = {
  project: '项目',
  person: '人物',
  org: '组织',
  topic: '主题',
  decision: '决策',
  milestone: '里程碑',
  note: '笔记',
  document: '文档',
};

const MENTION_BOUNDARY_RE = /[\s,，。、；;：:（(「『【\[<—\-/]/;

/**
 * Detects whether the composer caret is currently inside a Slash (`/`) command
 * or an Entity Mention (`@`) token without false positives on URLs, paths, or emails.
 */
export function detectComposerTrigger(text: string, caretPos: number): ComposerTriggerMatch | null {
  if (!text || caretPos <= 0) return null;
  const pos = Math.min(Math.max(0, caretPos), text.length);
  const before = text.slice(0, pos);

  // 1. Slash command: must start at position 0 or immediately after a newline, with no whitespace inside
  const lastNewline = before.lastIndexOf('\n');
  const lineStart = lastNewline + 1;
  const linePrefix = before.slice(lineStart);
  if (linePrefix.startsWith('/') && !/\s/.test(linePrefix) && !linePrefix.startsWith('//') && linePrefix.length <= 24) {
    return {
      kind: 'slash',
      start: lineStart,
      end: pos,
      query: linePrefix.slice(1),
    };
  }

  // 2. Entity @ mention: find nearest `@` on the current line without intervening whitespace
  const atIdx = before.lastIndexOf('@');
  if (atIdx < lineStart) return null;
  const query = before.slice(atIdx + 1);
  if (/\s/.test(query) || query.length > 24) return null;
  if (atIdx > lineStart) {
    const prevChar = before[atIdx - 1];
    // Reject email addresses (`name@domain`) or identifiers (`foo@bar`)
    if (!MENTION_BOUNDARY_RE.test(prevChar)) return null;
  }
  return {
    kind: 'mention',
    start: atIdx,
    end: pos,
    query,
  };
}

export function filterSlashWorkflows(query: string): ComposerSlashWorkflow[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return [...COMPOSER_SLASH_WORKFLOWS];
  const scored: Array<{ item: ComposerSlashWorkflow; score: number; index: number }> = [];
  COMPOSER_SLASH_WORKFLOWS.forEach((item, index) => {
    const cmd = item.command.slice(1).toLowerCase();
    const label = item.label.toLowerCase();
    const desc = item.description.toLowerCase();
    const badge = item.badge.toLowerCase();
    const aliases = item.aliases.map(a => a.toLowerCase());
    let score = 0;
    if (cmd === trimmed || label === trimmed) score = 120;
    else if (cmd.startsWith(trimmed) || label.startsWith(trimmed)) score = 95;
    else if (aliases.some(a => a === trimmed)) score = 85;
    else if (aliases.some(a => a.startsWith(trimmed))) score = 70;
    else if (label.includes(trimmed) || cmd.includes(trimmed)) score = 55;
    else if (aliases.some(a => a.includes(trimmed))) score = 40;
    else if (desc.includes(trimmed) || badge.includes(trimmed)) score = 25;
    if (score > 0) scored.push({ item, score, index });
  });
  return scored
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .map(entry => entry.item);
}

function entityKindPriority(kind: string): number {
  switch (kind) {
    case 'project': return 18;
    case 'person': return 15;
    case 'decision': return 12;
    case 'org': return 10;
    case 'topic': return 8;
    default: return 4;
  }
}

export function filterMentionEntities(
  nodes: readonly KbGraphNode[],
  query: string,
  limit = 8,
): ComposerMentionCandidate[] {
  const trimmed = query.trim().toLowerCase();
  const scored: Array<{ item: ComposerMentionCandidate; score: number }> = [];

  for (const node of nodes) {
    if (node.archived) continue;
    const label = (node.label || '').trim();
    if (!label || label.startsWith('entity:') || label.startsWith('person-mention:')) continue;

    const kind = (node.kind || 'topic').toLowerCase();
    const kindLabel = ENTITY_KIND_LABELS[kind] || '知识节点';
    const labelLower = label.toLowerCase();
    const aliases = (node.aliases || []).filter(Boolean);
    const tags = (node.tags || []).filter(Boolean);
    const summary = (node.summary || '').trim();
    const evidenceCount = Math.max(0, Number(node.evidence_count) || 0);

    let score = 0;
    if (!trimmed) {
      score = entityKindPriority(kind) + Math.min(20, evidenceCount * 2) + (node.verified ? 6 : 0);
    } else {
      const aliasLowers = aliases.map(a => a.toLowerCase());
      const tagLowers = tags.map(t => t.toLowerCase());
      const summaryLower = summary.toLowerCase();
      if (labelLower === trimmed) score = 140;
      else if (labelLower.startsWith(trimmed)) score = 110;
      else if (aliasLowers.some(a => a === trimmed)) score = 96;
      else if (aliasLowers.some(a => a.startsWith(trimmed))) score = 82;
      else if (labelLower.includes(trimmed)) score = 70;
      else if (aliasLowers.some(a => a.includes(trimmed))) score = 58;
      else if (tagLowers.some(t => t.includes(trimmed))) score = 42;
      else if (kindLabel.includes(trimmed) || kind === trimmed) score = 34;
      else if (summaryLower.includes(trimmed)) score = 24;
      if (score <= 0) continue;
      score += Math.floor(entityKindPriority(kind) / 3) + Math.min(12, evidenceCount);
    }

    scored.push({
      item: {
        id: node.id,
        label,
        kind,
        kindLabel,
        summary,
        aliases,
        tags,
        evidenceCount,
      },
      score,
    });
  }

  return scored
    .sort((a, b) => b.score - a.score || b.item.evidenceCount - a.item.evidenceCount || a.item.label.localeCompare(b.item.label, 'zh-CN'))
    .slice(0, limit)
    .map(entry => entry.item);
}

export function applyComposerCompletion(
  text: string,
  trigger: ComposerTriggerMatch,
  replacement: string,
): { nextText: string; nextCaret: number } {
  const before = text.slice(0, trigger.start);
  const after = text.slice(trigger.end);
  const suffix = trigger.kind === 'mention'
    ? (after.startsWith(' ') ? '' : ' ')
    : '';
  const inserted = `${replacement}${suffix}`;
  return {
    nextText: `${before}${inserted}${after}`,
    nextCaret: before.length + inserted.length,
  };
}

export function formatMentionInsertion(label: string): string {
  const clean = label.trim().replace(/\s+/g, ' ');
  return `@${clean}`;
}
