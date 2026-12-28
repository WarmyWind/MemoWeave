import {
  kbListGraph,
  request,
  type KbGraphNode,
  type KbGraphSnapshot,
  type QuickSearchResults,
} from '../../bridge';
import type { AppControlCardData } from './appControlTypes';

export type OfflineMemoryFallbackCardData = Extract<
  AppControlCardData,
  { card: 'offline_memory_fallback' }
>;

export type OfflineMemoryFallbackPayload = OfflineMemoryFallbackCardData;

const PURE_GREETING_EXACT = new Set([
  '你好',
  '您好',
  '嗨',
  '哈喽',
  '哈啰',
  '早',
  '早安',
  '早上好',
  '上午好',
  '中午好',
  '下午好',
  '晚上好',
  '晚安',
  '在吗',
  '在不在',
  '有人吗',
  '谢谢',
  '多谢',
  '感谢',
  '谢谢你',
  '好的',
  '好',
  '好呀',
  '好滴',
  '收到',
  '明白',
  '知道了',
  '嗯',
  '嗯嗯',
  '哦',
  '再见',
  '拜拜',
  'hi',
  'hello',
  'hey',
  'yo',
  'ok',
  'okay',
  'thanks',
  'thankyou',
  'bye',
  'goodbye',
  'ping',
  'test',
  '测试',
]);

const FILLER_PHRASES = [
  '在负责什么',
  '负责什么',
  '在做什么',
  '在干什么',
  '是什么',
  '有哪些',
  '有什么',
  '怎么样',
  '为什么',
  '我想知道',
  '告诉我',
  '帮我查一下',
  '帮我查下',
  '帮我看看',
  '查一下',
  '找一下',
  '请问',
  '帮忙',
  '帮我',
  '查看',
  '看看',
  '一下',
  '是谁',
  '怎么',
  '如何',
  '哪些',
  '哪里',
  '什么',
  '关于',
  '知道',
];

const LEADING_PARTICLE_RE = /^(?:请|谁)+/;
const TRAILING_PARTICLE_RE = /(?:吗|呢|啊|吧|呀|嘛|哦)+$/;

function stripGreetingPunctuation(raw: string): string {
  return raw
    .trim()
    .toLowerCase()
    .replace(/[\s~`!@#$%^&*()_+\-=[\]{};':"\\|,.<>/?！￥…（）—【】‘’“”；：，。？、]+/g, '');
}

export function isPureGreeting(question: string): boolean {
  const normalized = stripGreetingPunctuation(question);
  if (!normalized) return true;
  if (PURE_GREETING_EXACT.has(normalized)) return true;
  if (/^(你好|您好|hi|hello|hey|谢谢|thanks)[啊呀嘛呢吧哦]+$/i.test(normalized)) return true;
  return false;
}

export function shouldAttemptOfflineMemoryFallback(question: string, memoryReady: boolean): boolean {
  if (!memoryReady) return false;
  const trimmed = question.trim();
  if (trimmed.length < 2) return false;
  return !isPureGreeting(trimmed);
}

export function extractOfflineSearchTerms(question: string): string[] {
  let text = question.trim();
  if (!text) return [];

  // Normalize punctuation into spaces
  text = text.replace(/[?？!！。，,、；;：:"“”'‘’()（）[\]【】{}<>《》/\\|·~`@#$%^&*+=_-]+/g, ' ');

  // Remove multi-character filler phrases so meaningful entity chunks stay separated cleanly
  // without breaking single characters inside real words (e.g., 了解 / 目的 / 在线)
  for (const phrase of FILLER_PHRASES) {
    text = text.replace(new RegExp(phrase, 'g'), ' ');
  }

  const seen = new Set<string>();
  const terms: string[] = [];
  const pushTerm = (candidate: string) => {
    const clean = candidate
      .trim()
      .replace(LEADING_PARTICLE_RE, '')
      .replace(TRAILING_PARTICLE_RE, '')
      .trim();
    if (clean.length < 2) return;
    const key = clean.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    terms.push(clean);
  };

  // Extract ASCII words/codes and CJK segments separately for mixed tokens like "Q4进度" or "MemoWeave进展"
  const rawChunks = text.split(/\s+/).filter(Boolean);
  for (const chunk of rawChunks) {
    const parts = chunk.match(/[A-Za-z0-9][A-Za-z0-9._-]*|[\u4e00-\u9fff]+/g) ?? [chunk];
    for (const part of parts) {
      pushTerm(part);
    }
  }

  // Prefer longer, more specific terms first while preserving stable order on ties
  return terms
    .sort((a, b) => b.length - a.length)
    .slice(0, 6);
}

function emptyQuickSearchResults(query: string): QuickSearchResults {
  return {
    query,
    semantic_used: false,
    semantic_available: false,
    elapsed_ms: 0,
    evidence: [],
    tasks: [],
    facts: [],
    events: [],
    entities: [],
  };
}

function quickSearchHitCount(results: QuickSearchResults | null): number {
  if (!results) return 0;
  return (results.evidence?.length ?? 0) + (results.events?.length ?? 0) + (results.tasks?.length ?? 0);
}

function matchGraphNodes(
  nodes: readonly KbGraphNode[],
  question: string,
  terms: readonly string[],
): Array<{ id: string; label: string; kind: string; time_label?: string | null }> {
  const qLower = question.trim().toLowerCase();
  const termLowers = terms.map(t => t.toLowerCase()).filter(t => t.length >= 2);
  const scored: Array<{
    node: { id: string; label: string; kind: string; time_label?: string | null };
    score: number;
  }> = [];

  for (const node of nodes) {
    if (node.archived) continue;
    const label = (node.label || '').trim();
    if (label.length < 2) continue;
    if (label.startsWith('entity:') || label.startsWith('person-mention:')) continue;

    const labelLower = label.toLowerCase();
    let score = 0;

    if (qLower.includes(labelLower)) {
      score += 100 + Math.min(20, label.length * 2);
    } else {
      for (const term of termLowers) {
        if (labelLower === term) score += 95;
        else if (labelLower.includes(term)) score += 60;
        else if (term.includes(labelLower) && labelLower.length >= 2) score += 55;
      }
    }

    for (const rawAlias of node.aliases ?? []) {
      const alias = rawAlias.trim();
      if (alias.length < 2) continue;
      const aliasLower = alias.toLowerCase();
      if (qLower.includes(aliasLower)) {
        score += 45;
        break;
      }
      if (termLowers.some(t => aliasLower.includes(t) || (aliasLower.length >= 2 && t.includes(aliasLower)))) {
        score += 35;
        break;
      }
    }

    for (const rawTag of node.tags ?? []) {
      const tag = rawTag.trim();
      if (tag.length < 2) continue;
      const tagLower = tag.toLowerCase();
      if (qLower.includes(tagLower) || termLowers.some(t => tagLower === t || tagLower.includes(t))) {
        score += 25;
        break;
      }
    }

    if (score > 0) {
      scored.push({
        node: {
          id: node.id,
          label,
          kind: node.kind || 'topic',
          time_label: node.time_label ?? null,
        },
        score: score + Math.min(10, node.evidence_count || 0),
      });
    }
  }

  return scored
    .sort((a, b) => b.score - a.score || a.node.label.localeCompare(b.node.label, 'zh-CN'))
    .slice(0, 4)
    .map(item => item.node);
}

export interface OfflineMemoryFallbackOptions {
  unconfiguredReason?: string;
  requestFn?: typeof request;
  listGraphFn?: typeof kbListGraph;
}

export async function runOfflineMemoryFallback(
  question: string,
  options?: OfflineMemoryFallbackOptions,
): Promise<OfflineMemoryFallbackPayload | null> {
  const trimmed = question.trim();
  if (!trimmed) return null;

  const req = options?.requestFn ?? request;
  const listGraph = options?.listGraphFn ?? kbListGraph;
  const terms = extractOfflineSearchTerms(trimmed);

  const [qsSettled, graphSettled] = await Promise.allSettled([
    req({ kind: 'quick_search', query: trimmed, limit: 8 }),
    listGraph({ archive_mode: 'active' }),
  ]);

  let results: QuickSearchResults =
    qsSettled.status === 'fulfilled' && qsSettled.value.kind === 'quick_search_results'
      ? qsSettled.value.results
      : emptyQuickSearchResults(trimmed);

  const allNodes = graphSettled.status === 'fulfilled' ? graphSettled.value.nodes ?? [] : [];
  const graphNodes = matchGraphNodes(allNodes, trimmed, terms);

  // If initial quick_search yielded 0 hits, retry once using top matched node label or extracted keyword
  if (quickSearchHitCount(results) === 0 && (graphNodes.length > 0 || terms.length > 0)) {
    const candidates = [
      ...graphNodes.map(n => n.label),
      ...terms,
    ];
    const retryQuery = candidates.find(c => c.trim().length >= 2 && c.trim().toLowerCase() !== trimmed.toLowerCase());
    if (retryQuery) {
      try {
        const retryRes = await req({ kind: 'quick_search', query: retryQuery, limit: 8 });
        if (retryRes.kind === 'quick_search_results' && quickSearchHitCount(retryRes.results) > 0) {
          results = retryRes.results;
        }
      } catch {
        // fail silently and keep graphNodes if available
      }
    }
  }

  const cappedResults: QuickSearchResults = {
    ...results,
    query: results.query || trimmed,
    evidence: (results.evidence ?? []).slice(0, 5),
    events: (results.events ?? []).slice(0, 4),
    tasks: (results.tasks ?? []).slice(0, 3),
    facts: (results.facts ?? []).slice(0, 4),
    entities: (results.entities ?? []).slice(0, 4),
  };

  const totalHits =
    cappedResults.evidence.length +
    cappedResults.events.length +
    cappedResults.tasks.length +
    graphNodes.length;

  if (totalHits === 0) return null;

  return {
    card: 'offline_memory_fallback',
    title: '本机记忆检索线索',
    query: trimmed,
    results: cappedResults,
    graphNodes,
    unconfiguredReason: options?.unconfiguredReason,
  };
}
