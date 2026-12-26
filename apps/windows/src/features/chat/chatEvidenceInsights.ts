import type {
  ChatCitation,
  CrossModalLink,
  DecisionEvolution,
  OpenCommitment,
} from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import { isGraphContextCitation, isQuestionCitation } from './markdownUtils';

export type EvidenceModality = 'voice' | 'screen' | 'bookmark' | 'document' | 'context';

export interface CitationEvidenceMeta {
  modality: EvidenceModality;
  modalityLabel: string;
  timestampLabel: string | null;
  correlationReasons: string[];
}

export interface CrossModalCitationSummary {
  isCrossModal: boolean;
  modalities: EvidenceModality[];
  counts: Partial<Record<EvidenceModality, number>>;
  summaryLabel: string | null;
}

export interface ContextualFollowupChip {
  id: string;
  label: string;
  prompt: string;
  kind: 'llm' | 'decision' | 'commitment' | 'cross_modal' | 'content' | 'entity';
}

const MODALITY_LABELS: Record<EvidenceModality, string> = {
  voice: '语音',
  screen: '屏幕',
  bookmark: '语音书签',
  document: '文档',
  context: '图谱',
};

const INLINE_TAG_RE = /\[(语音书签|语音|屏幕|文档)\s*[·•]\s*(\d{4}-\d{2}-\d{2})(?:\s+(\d{2}:\d{2}))?\]/;
const ISO_DATETIME_RE = /\b(\d{4}-\d{2}-\d{2})(?:[T\s](\d{2}:\d{2}))?/;

export function formatModalityLabel(modality: string | null | undefined): string {
  const norm = (modality || '').trim().toLowerCase();
  if (norm === 'voice' || norm === 'audio' || norm === 'microphone' || norm === 'system_audio' || norm === 'audio_recording' || norm === 'imported_audio') {
    return '语音';
  }
  if (norm === 'bookmark' || norm === 'voice_bookmark') return '语音书签';
  if (norm === 'screen' || norm === 'screen_capture' || norm === 'visual' || norm === 'imported_image') return '屏幕';
  if (norm === 'context' || norm === 'graph') return '图谱';
  return '文档';
}

function normalizeModality(citation: ChatCitation): EvidenceModality {
  const explicit = (citation.modality || '').trim().toLowerCase();
  if (explicit === 'voice' || explicit === 'audio') return 'voice';
  if (explicit === 'bookmark' || explicit === 'voice_bookmark') return 'bookmark';
  if (explicit === 'screen' || explicit === 'visual' || explicit === 'screen_capture') return 'screen';
  if (explicit === 'context' || explicit === 'graph') return 'context';
  if (explicit === 'document' || explicit === 'file') return 'document';

  if (isGraphContextCitation(citation)) return 'context';
  const kind = (citation.source_kind || '').trim().toLowerCase();
  if (kind === 'bookmark' || kind === 'voice_bookmark') return 'bookmark';
  if (
    kind === 'microphone' ||
    kind === 'system_audio' ||
    kind === 'imported_audio' ||
    kind === 'audio_recording' ||
    kind === 'audio' ||
    kind === 'voice' ||
    kind.includes('audio')
  ) {
    return 'voice';
  }
  if (kind === 'screen' || kind === 'screen_capture' || kind === 'imported_image' || kind === 'visual') {
    return 'screen';
  }

  const tagHit = INLINE_TAG_RE.exec(citation.citation_tag || '') ||
    INLINE_TAG_RE.exec(citation.label || '') ||
    INLINE_TAG_RE.exec(citation.text || '');
  if (tagHit) {
    if (tagHit[1] === '语音书签') return 'bookmark';
    if (tagHit[1] === '语音') return 'voice';
    if (tagHit[1] === '屏幕') return 'screen';
    if (tagHit[1] === '文档') return 'document';
  }

  const name = splitSourcePath(citation.label || '').name.toLowerCase();
  const dot = name.lastIndexOf('.');
  const ext = dot >= 0 ? name.slice(dot + 1) : '';
  if (['wav', 'mp3', 'm4a', 'aac', 'flac', 'ogg', 'opus'].includes(ext)) return 'voice';
  if (['png', 'jpg', 'jpeg', 'webp'].includes(ext)) return 'screen';
  return 'document';
}

function extractTimestampLabel(citation: ChatCitation): string | null {
  const date = (citation.occurred_date || '').trim();
  const time = (citation.occurred_time || '').trim();
  if (date) {
    return time ? `${date} ${time.slice(0, 5)}` : date;
  }
  if (citation.occurred_at) {
    const m = ISO_DATETIME_RE.exec(citation.occurred_at);
    if (m) return m[2] ? `${m[1]} ${m[2]}` : m[1];
  }
  for (const field of [citation.citation_tag, citation.label, citation.text]) {
    if (!field) continue;
    const tagHit = INLINE_TAG_RE.exec(field);
    if (tagHit) {
      return tagHit[3] ? `${tagHit[2]} ${tagHit[3]}` : tagHit[2];
    }
  }
  return null;
}

export function resolveCitationEvidenceMeta(citation: ChatCitation): CitationEvidenceMeta {
  const modality = normalizeModality(citation);
  return {
    modality,
    modalityLabel: MODALITY_LABELS[modality],
    timestampLabel: extractTimestampLabel(citation),
    correlationReasons: (citation.correlation_reasons || []).filter(Boolean).slice(0, 3),
  };
}

const MODALITY_ORDER: EvidenceModality[] = ['document', 'voice', 'bookmark', 'screen', 'context'];

export function summarizeCrossModalCitations(
  citations: readonly ChatCitation[],
  crossModalLinks?: readonly CrossModalLink[],
): CrossModalCitationSummary {
  const counts: Partial<Record<EvidenceModality, number>> = {};
  for (const c of citations) {
    if (isQuestionCitation(c) || c.label === '本轮对话上下文') continue;
    const meta = resolveCitationEvidenceMeta(c);
    counts[meta.modality] = (counts[meta.modality] || 0) + 1;
  }
  const modalities = MODALITY_ORDER.filter(m => (counts[m] || 0) > 0);
  const nonContextModalities = modalities.filter(m => m !== 'context');
  const isCrossModal = nonContextModalities.length >= 2 || Boolean(crossModalLinks && crossModalLinks.length > 0);

  let summaryLabel: string | null = null;
  if (isCrossModal && nonContextModalities.length >= 2) {
    const joined = nonContextModalities.map(m => MODALITY_LABELS[m]).join(' + ');
    summaryLabel = `跨源佐证 · ${joined}`;
  } else if (isCrossModal) {
    summaryLabel = '跨源佐证';
  }
  return { isCrossModal, modalities, counts, summaryLabel };
}

export function formatDecisionEvolutionStatus(status: string): { label: string; tone: 'accent' | 'warning' } {
  const s = (status || '').trim().toLowerCase();
  if (s === 'retracted') return { label: '已撤回', tone: 'warning' };
  if (s === 'contradiction') return { label: '存在分歧', tone: 'warning' };
  return { label: '决议已更新', tone: 'accent' };
}

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export type InsightSourceRefKind = 'timeline' | 'bookmark' | 'screen' | 'uuid' | 'graph_node' | 'other';

export interface ParsedInsightSourceRef {
  kind: InsightSourceRefKind;
  raw: string;
  id: string;
  isUuid: boolean;
}

export function parseInsightSourceRef(rawId: string | null | undefined): ParsedInsightSourceRef | null {
  const raw = (rawId || '').trim();
  if (!raw) return null;
  const lower = raw.toLowerCase();
  if (lower.startsWith('timeline:')) {
    const id = raw.slice('timeline:'.length).trim();
    if (!id) return null;
    return { kind: 'timeline', raw, id, isUuid: UUID_RE.test(id) };
  }
  if (lower.startsWith('bookmark:') || lower.startsWith('bm:')) {
    const id = raw.slice(raw.indexOf(':') + 1).trim();
    return { kind: 'bookmark', raw, id, isUuid: UUID_RE.test(id) };
  }
  if (lower.startsWith('screen:') || lower.startsWith('pcp:') || lower.startsWith('window:')) {
    const id = raw.slice(raw.indexOf(':') + 1).trim();
    return { kind: 'screen', raw, id, isUuid: UUID_RE.test(id) };
  }
  if (lower.startsWith('node:') || lower.startsWith('entity:')) {
    const id = raw.slice(raw.indexOf(':') + 1).trim();
    if (!id) return null;
    return { kind: 'graph_node', raw, id, isUuid: UUID_RE.test(id) };
  }
  if (lower.startsWith('commit:')) {
    const id = raw.slice('commit:'.length).trim();
    return { kind: 'other', raw, id, isUuid: UUID_RE.test(id) };
  }
  if (UUID_RE.test(raw)) {
    return { kind: 'uuid', raw, id: raw, isUuid: true };
  }
  return { kind: 'other', raw, id: raw, isUuid: false };
}

export function resolveCommitmentTimelineEntryId(commitment: OpenCommitment): string | null {
  const sourceRef = parseInsightSourceRef(commitment.source_id);
  if (sourceRef) {
    if ((sourceRef.kind === 'timeline' || sourceRef.kind === 'uuid') && sourceRef.isUuid) {
      return sourceRef.id;
    }
    return null;
  }
  const fallbackRef = parseInsightSourceRef(commitment.id);
  if (fallbackRef && (fallbackRef.kind === 'timeline' || fallbackRef.kind === 'uuid') && fallbackRef.isUuid) {
    return fallbackRef.id;
  }
  return null;
}

export type InsightSourceAction =
  | { kind: 'citation'; citationId: string }
  | { kind: 'timeline'; eventId: string }
  | { kind: 'graph_node'; nodeId: string }
  | { kind: 'sources_drawer' }
  | { kind: 'none' };

export function resolveInsightSourceAction(
  sourceId: string,
  label: string | undefined,
  citations: readonly ChatCitation[],
  opts: { hasOpenEvent: boolean; hasOpenGraphNode: boolean },
): InsightSourceAction {
  const parsed = parseInsightSourceRef(sourceId);
  const rawTrimmed = (sourceId || '').trim();
  const cleanLabel = (label || '').trim();
  const matched = citations.find(
    c =>
      c.id === rawTrimmed ||
      (parsed && parsed.id && c.id === parsed.id) ||
      (cleanLabel.length > 0 && c.label.includes(cleanLabel)),
  );
  if (matched) {
    return { kind: 'citation', citationId: matched.id };
  }
  if (parsed) {
    if (opts.hasOpenEvent && (parsed.kind === 'timeline' || parsed.kind === 'uuid') && parsed.isUuid) {
      return { kind: 'timeline', eventId: parsed.id };
    }
    if (opts.hasOpenGraphNode && parsed.kind === 'graph_node' && parsed.id) {
      return { kind: 'graph_node', nodeId: parsed.id };
    }
  }
  if (citations.length > 0) {
    return { kind: 'sources_drawer' };
  }
  return { kind: 'none' };
}

const GENERIC_HEADING_STOPWORDS = new Set([
  '总结',
  '小结',
  '结论',
  '核心结论',
  '总体结论',
  '概述',
  '简介',
  '背景',
  '说明',
  '备注',
  '补充',
  '补充说明',
  '提示',
  '注意事项',
  '参考',
  '参考来源',
  '来源',
  '依据',
  '目录',
  '其他',
  '下一步',
  '建议',
  '行动建议',
  '总结建议',
  '回答',
  '回复',
]);

function sanitizeFollowupText(raw: string): string {
  return (raw || '')
    .replace(/^\s*(?:[-*•·]|(?:\d{1,2}[.)、]))\s*/, '')
    .replace(/^[「『“"'`]+|[」』”"'`]+$/g, '')
    .replace(/\s+/g, ' ')
    .trim();
}

function normalizeForComparison(text: string): string {
  return text.toLowerCase().replace(/[\s，。！？、；：:,.!?\-—_()（）「」『』《》"']/g, '');
}

function clampChipLabel(text: string, maxChars = 24): string {
  const chars = Array.from(text);
  return chars.length > maxChars ? `${chars.slice(0, maxChars).join('')}…` : text;
}

function cleanExtractedPoint(raw: string): string | null {
  const cleaned = raw
    .replace(/^\s*(?:[一二三四五六七八九十]+[、.．]|\d{1,2}[.)、])\s*/, '')
    .replace(/[`*_~]/g, '')
    .replace(/\[[^\]]+\]\([^)]+\)/g, '')
    .replace(/\[S?\d+\]/g, '')
    .replace(/[：:；;，,。！？!?.]+$/g, '')
    .replace(/\s+/g, ' ')
    .trim();
  if (!cleaned) return null;
  const len = Array.from(cleaned).length;
  if (len < 3 || len > 28) return null;
  if (GENERIC_HEADING_STOPWORDS.has(cleaned)) return null;
  if (/^(?:https?:|www\.|\d{4}[-/.]\d{1,2})/i.test(cleaned)) return null;
  if (/^[0-9.%+\-/\s]+$/.test(cleaned)) return null;
  return cleaned;
}

function extractAnswerPoints(answer: string, questionNorm: string): string[] {
  const points: string[] = [];
  const seen = new Set<string>();
  const addPoint = (candidate: string | null) => {
    if (!candidate || points.length >= 6) return;
    const norm = normalizeForComparison(candidate);
    if (!norm || norm.length < 3 || seen.has(norm)) return;
    if (questionNorm && (norm === questionNorm || (norm.length >= 6 && questionNorm.includes(norm) && norm.length >= questionNorm.length * 0.85))) {
      return;
    }
    seen.add(norm);
    points.push(candidate);
  };

  // Strip fenced code blocks so code symbols aren't treated as conversation headings
  const prose = answer.replace(/```[\s\S]*?```/g, '\n');

  // 1. Markdown headings (## / ### / ####)
  for (const m of prose.matchAll(/^\s*#{1,4}\s+([^\n]+)/gm)) {
    addPoint(cleanExtractedPoint(m[1]));
  }

  // 2. Bold lead-ins on bullet/numbered lines or standalone paragraphs: - **Point**：...
  for (const m of prose.matchAll(/(?:^|\n)\s*(?:[-*•]|\d{1,2}[.)、])?\s*\*\*([^*\n]{3,28})\*\*/g)) {
    addPoint(cleanExtractedPoint(m[1]));
  }

  // 3. Explicit Chinese quoted concepts 「...」 / 《...》 actually discussed in answer
  for (const m of prose.matchAll(/[「《]([^」》\n]{3,24})[」》]/g)) {
    addPoint(cleanExtractedPoint(m[1]));
  }

  return points;
}

/**
 * Generates up to 3 truly contextual follow-up chips for the latest completed answer:
 * 1. Strongly prioritizes real LLM-generated `llmFollowups` produced for this exact turn.
 * 2. When `llmFollowups` is absent/empty, anchors strictly to explicit decision evolutions,
 *    open commitments, and concrete topics/headings actually discussed in `question + answer`
 *    (never stamping cookie-cutter filename templates onto unrelated conversations).
 * 3. Returns `[]` for brief chitchat or answers without concrete follow-up hooks.
 */
export function buildContextualFollowups(input: {
  question: string;
  answer: string;
  llmFollowups?: readonly string[];
  citations?: readonly ChatCitation[];
  decisionEvolutions?: readonly DecisionEvolution[];
  openCommitments?: readonly OpenCommitment[];
}): ContextualFollowupChip[] {
  const answer = (input.answer || '').trim();
  const questionNorm = normalizeForComparison(input.question || '');

  // Priority 1: Real LLM-native contextual follow-ups from backend
  if (Array.isArray(input.llmFollowups) && input.llmFollowups.length > 0) {
    const llmChips: ContextualFollowupChip[] = [];
    const seen = new Set<string>();
    for (let i = 0; i < input.llmFollowups.length; i++) {
      const clean = sanitizeFollowupText(input.llmFollowups[i]);
      const charLen = Array.from(clean).length;
      if (charLen < 4 || charLen > 48) continue;
      const norm = normalizeForComparison(clean);
      if (!norm || seen.has(norm)) continue;
      if (questionNorm && norm === questionNorm) continue;
      seen.add(norm);
      llmChips.push({
        id: `llm-followup-${llmChips.length}`,
        label: clampChipLabel(clean, 24),
        prompt: clean,
        kind: 'llm',
      });
      if (llmChips.length >= 3) break;
    }
    if (llmChips.length > 0) {
      return llmChips;
    }
  }

  const hasStructuredIntel =
    (input.decisionEvolutions?.length ?? 0) > 0 ||
    (input.openCommitments?.length ?? 0) > 0;
  if (answer.length < 36 && !hasStructuredIntel) return [];

  const questionLower = (input.question || '').toLowerCase();
  const combinedText = `${input.question || ''}\n${answer}`;
  const chips: ContextualFollowupChip[] = [];
  const seenLabels = new Set<string>();
  const pushChip = (chip: ContextualFollowupChip) => {
    if (chips.length >= 3 || seenLabels.has(chip.label)) return;
    seenLabels.add(chip.label);
    chips.push(chip);
  };

  // Priority 2a: Explicit decision evolutions grounded in this turn's conversation
  const firstEvo = input.decisionEvolutions?.[0];
  if (
    firstEvo?.subject &&
    (combinedText.includes(firstEvo.subject) || firstEvo.subject.length <= 16)
  ) {
    const subj = clampChipLabel(firstEvo.subject.trim(), 14);
    pushChip({
      id: `evo-${subj}`,
      label: `深挖「${subj}」变更原因`,
      prompt: `请基于已有记录，详细说明「${firstEvo.subject}」为什么从「${firstEvo.previous.value}」调整为「${firstEvo.latest.value}」，以及具体影响范围。`,
      kind: 'decision',
    });
  }

  // Priority 2b: Explicit open commitments extracted for this turn
  if (
    (input.openCommitments?.length ?? 0) > 0 &&
    !questionLower.includes('优先级') &&
    !questionLower.includes('排序')
  ) {
    pushChip({
      id: 'commit-plan',
      label: '按优先级整理跟进清单',
      prompt: '请将上述未完成的承诺与待办按紧急程度排序，并列出每项对应的负责人、时间节点与下一步建议。',
      kind: 'commitment',
    });
  }

  // Priority 2c: Concrete topics/headings/points extracted directly from the actual answer
  const points = extractAnswerPoints(answer, questionNorm);
  const mentionsRisk = /(风险|卡点|阻塞|隐患|分歧|问题|瓶颈|异常|失败|冲突)/.test(answer);
  const mentionsCompare = /(方案|对比|选型|架构|权衡|取舍|策略|优缺点|路线)/.test(answer);
  const mentionsPlan = /(步骤|计划|阶段|排期|推进|落地|里程碑|行动|清单)/.test(answer);

  if (points[0]) {
    const p1 = clampChipLabel(points[0], 14);
    if (mentionsRisk && !questionLower.includes('应对') && !questionLower.includes('解决方案')) {
      pushChip({
        id: `content-risk-${p1}`,
        label: `针对「${p1}」给出应对方案`,
        prompt: `针对刚才提到的「${points[0]}」，请深入分析根本原因并给出可落地的具体应对方案与规避建议。`,
        kind: 'content',
      });
    } else if (mentionsCompare && !questionLower.includes('取舍')) {
      pushChip({
        id: `content-compare-${p1}`,
        label: `细化「${p1}」的利弊与取舍`,
        prompt: `请围绕刚才提到的「${points[0]}」，进一步对比不同选择的成本、风险、适用前提与推荐结论。`,
        kind: 'content',
      });
    } else if (mentionsPlan && !questionLower.includes('执行步骤')) {
      pushChip({
        id: `content-plan-${p1}`,
        label: `拆解「${p1}」的执行步骤`,
        prompt: `请将刚才提到的「${points[0]}」拆解为具体的执行步骤、关键里程碑与验收标准。`,
        kind: 'content',
      });
    } else {
      pushChip({
        id: `content-detail-${p1}`,
        label: `展开「${p1}」的具体细节`,
        prompt: `请围绕刚才回答中提到的「${points[0]}」，进一步展开背景细节、关键依据与实际影响。`,
        kind: 'content',
      });
    }
  }

  if (points[1] && chips.length < 3) {
    const p2 = clampChipLabel(points[1], 14);
    pushChip({
      id: `content-second-${p2}`,
      label: `进一步分析「${p2}」`,
      prompt: `请结合本轮上下文，进一步深入分析「${points[1]}」并补充具体例证或下一步建议。`,
      kind: 'content',
    });
  }

  if (points[2] && chips.length < 3) {
    const p3 = clampChipLabel(points[2], 14);
    pushChip({
      id: `content-third-${p3}`,
      label: `补充「${p3}」的关键依据`,
      prompt: `请补充说明「${points[2]}」相关的关键事实、数据依据或需要注意的前提条件。`,
      kind: 'content',
    });
  }

  // Only add cross-modal diff when answer genuinely cites multiple modalities AND we still have room
  if (chips.length > 0 && chips.length < 3 && !questionLower.includes('差异') && !questionLower.includes('跨源')) {
    const citations = (input.citations || []).filter(c => !isQuestionCitation(c) && c.label !== '本轮对话上下文');
    const crossSummary = summarizeCrossModalCitations(citations);
    if (crossSummary.isCrossModal) {
      pushChip({
        id: 'cross-modal-diff',
        label: '核对多来源细节差异',
        prompt: '请对比本次引用到的不同来源（文档、语音或屏幕记录），指出各方记录的补充细节或潜在差异。',
        kind: 'cross_modal',
      });
    }
  }

  return chips;
}
