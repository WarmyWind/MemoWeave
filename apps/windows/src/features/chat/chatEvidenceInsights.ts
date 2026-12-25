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
  kind: 'decision' | 'commitment' | 'cross_modal' | 'entity';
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

function cleanTopicLabel(rawLabel: string): string | null {
  const name = splitSourcePath(rawLabel || '').name || rawLabel || '';
  const stripped = name
    .replace(/\.[a-z0-9]{2,5}$/i, '')
    .replace(/^\d{4}[-_.]?\d{2}[-_.]?\d{2}[\s\-_·]*/, '')
    .replace(/^\[(语音书签|语音|屏幕|文档)[^\]]*\]\s*/, '')
    .replace(/\s*·\s*(本次窗口观察|可见窗口|记忆图谱|已核验工作背景).*$/, '')
    .trim();
  if (!stripped || stripped.length < 2) return null;
  if (['关联来源', '已核验工作背景', '本轮对话上下文', '本次提问'].includes(stripped)) return null;
  return stripped.length > 16 ? `${stripped.slice(0, 16)}…` : stripped;
}

/**
 * Generates up to 3 concise, contextually grounded follow-up chips for the latest
 * completed answer when idle. Strictly anchored to real citations, evolutions, or commitments.
 */
export function buildContextualFollowups(input: {
  question: string;
  answer: string;
  citations?: readonly ChatCitation[];
  decisionEvolutions?: readonly DecisionEvolution[];
  openCommitments?: readonly OpenCommitment[];
}): ContextualFollowupChip[] {
  const answer = (input.answer || '').trim();
  if (answer.length < 24) return [];

  const questionLower = (input.question || '').toLowerCase();
  const chips: ContextualFollowupChip[] = [];
  const seenLabels = new Set<string>();
  const pushChip = (chip: ContextualFollowupChip) => {
    if (chips.length >= 3 || seenLabels.has(chip.label)) return;
    seenLabels.add(chip.label);
    chips.push(chip);
  };

  // 1. Grounded in explicit decision evolutions
  const firstEvo = input.decisionEvolutions?.[0];
  if (firstEvo?.subject) {
    const subj = firstEvo.subject.slice(0, 14);
    pushChip({
      id: `evo-${subj}`,
      label: `深挖「${subj}」变更原因`,
      prompt: `请基于已有记录，详细说明「${firstEvo.subject}」为什么从「${firstEvo.previous.value}」调整为「${firstEvo.latest.value}」，以及影响范围。`,
      kind: 'decision',
    });
  }

  // 2. Grounded in explicit open commitments
  if ((input.openCommitments?.length ?? 0) > 0) {
    pushChip({
      id: 'commit-plan',
      label: '按优先级整理跟进清单',
      prompt: '请将上述未完成的承诺与待办按紧急程度排序，并列出每项对应的负责人、时间节点与下一步建议。',
      kind: 'commitment',
    });
  }

  // 3. Grounded in cited sources / entities
  const citations = (input.citations || []).filter(c => !isQuestionCitation(c) && c.label !== '本轮对话上下文');
  const uniqueTopics: string[] = [];
  for (const c of citations) {
    const topic = cleanTopicLabel(c.label);
    if (topic && !uniqueTopics.includes(topic)) {
      uniqueTopics.push(topic);
    }
    if (uniqueTopics.length >= 2) break;
  }

  const crossSummary = summarizeCrossModalCitations(citations);
  const primaryTopic = uniqueTopics[0];

  if (primaryTopic && !questionLower.includes('待办') && !questionLower.includes('承诺')) {
    pushChip({
      id: `todo-${primaryTopic}`,
      label: `梳理「${primaryTopic}」待办与承诺`,
      prompt: `请结合与「${primaryTopic}」相关的本地记忆，梳理目前尚未完成的承诺、交办事项与下一步行动项。`,
      kind: 'commitment',
    });
  }

  if (primaryTopic && !questionLower.includes('变化') && !questionLower.includes('演进') && !questionLower.includes('对比')) {
    pushChip({
      id: `evo-topic-${primaryTopic}`,
      label: `对比「${primaryTopic}」前后决策变化`,
      prompt: `请回顾与「${primaryTopic}」相关的历史记录与最新进展，对比前后决策方案有哪些变化或需要注意的分歧点。`,
      kind: 'decision',
    });
  }

  if (crossSummary.isCrossModal && !questionLower.includes('跨源') && !questionLower.includes('差异')) {
    pushChip({
      id: 'cross-modal-diff',
      label: '对比各来源的关键差异',
      prompt: '请对比本次引用到的不同来源（文档、语音或屏幕记录），指出各方记录的补充细节或潜在差异。',
      kind: 'cross_modal',
    });
  } else if (uniqueTopics[1]) {
    pushChip({
      id: `compare-${uniqueTopics[1]}`,
      label: `结合「${uniqueTopics[1]}」补充细节`,
      prompt: `请结合「${uniqueTopics[1]}」中的具体记录，进一步补充时间线细节和关键数据依据。`,
      kind: 'entity',
    });
  } else if (primaryTopic) {
    pushChip({
      id: `timeline-${primaryTopic}`,
      label: `按时间线梳理「${primaryTopic}」脉络`,
      prompt: `请按时间先后顺序梳理与「${primaryTopic}」相关的关键节点、会议结论和文档变更。`,
      kind: 'entity',
    });
  }

  return chips;
}
