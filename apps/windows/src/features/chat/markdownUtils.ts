import type { ChatCitation } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';

export const STREAM_CARET = '\uE000';
export const ANSWER_TOKEN_PATTERN = /(\uE000|\b[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\b|\[[SC]\d{1,2}\]|\bS\d{1,2}\b)/ig;
export const ANSWER_UUID_PATTERN = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;

export function makeFallbackContextCitation(id: string): ChatCitation {
  return {
    id,
    label: '已核验工作背景 · 记忆图谱',
    text: '来自本地已核验的工作记忆与知识图谱上下文。',
    truncated: false,
    source_kind: 'context',
  };
}

export function resolveCitationToken(
  token: string,
  citationMap: Map<string, ChatCitation>,
): ChatCitation | null {
  const bracketed = token.startsWith('[') && token.endsWith(']');
  const normalized = (bracketed ? token.slice(1, -1) : token).toUpperCase();
  if (!bracketed && /^C\d{1,2}$/.test(normalized)) return null;
  const hit = citationMap.get(normalized);
  if (hit) return hit;
  if (bracketed && /^C\d{1,2}$/.test(normalized)) {
    return makeFallbackContextCitation(normalized);
  }
  return null;
}

export function citationsWithTarget(
  visible: ChatCitation[],
  all: ChatCitation[] | undefined,
  targetId?: string | null,
): ChatCitation[] {
  if (!targetId) return visible;
  const upper = targetId.toUpperCase();
  if (visible.some(c => c.id.toUpperCase() === upper)) return visible;
  const fromAll = (all || []).find(c => c.id.toUpperCase() === upper);
  if (fromAll) return [...visible, fromAll];
  if (/^C\d{1,2}$/.test(upper)) return [...visible, makeFallbackContextCitation(upper)];
  return visible;
}

export function isQuestionCitation(c: ChatCitation): boolean {
  return c.source_kind === 'question' || /^Q\d{1,2}$/i.test(c.id);
}

export function isGraphContextCitation(c: ChatCitation): boolean {
  if (c.label === '本轮对话上下文') return false;
  return c.source_kind === 'context' || /^C\d{1,2}$/i.test(c.id);
}

export function isEvidenceCitation(c: ChatCitation): boolean {
  if (c.label === '本轮对话上下文') return false;
  if (isQuestionCitation(c)) return false;
  if (isGraphContextCitation(c)) return false;
  return true;
}

export interface CitationCountSummary {
  evidenceCount: number;
  uniqueFiles: number;
  contextCount: number;
  footerLabel: string;
  drawerSubtitle: string;
}

export function summarizeCitationCounts(citations: ChatCitation[]): CitationCountSummary {
  const evidence: ChatCitation[] = [];
  let contextCount = 0;
  for (const c of citations) {
    if (isQuestionCitation(c) || c.label === '本轮对话上下文') continue;
    if (isGraphContextCitation(c)) {
      contextCount++;
    } else {
      evidence.push(c);
    }
  }
  const evidenceCount = evidence.length;
  const uniqueFiles = new Set(evidence.map(c => splitSourcePath(c.label).name || c.label)).size;

  let footerLabel = '';
  if (uniqueFiles > 0) {
    const chunksSuffix = evidenceCount > uniqueFiles ? ` (${evidenceCount} 处)` : '';
    const ctxSuffix = contextCount > 0 ? ' + 图谱' : '';
    footerLabel = `来源 · ${uniqueFiles} 份文件${chunksSuffix}${ctxSuffix}`;
  } else if (contextCount > 0) {
    footerLabel = '来源 · 图谱背景';
  }

  let drawerSubtitle = '暂无引用来源';
  if (evidenceCount > 0 && contextCount > 0) {
    drawerSubtitle = evidenceCount > uniqueFiles
      ? `共 ${evidenceCount} 条引用 · ${uniqueFiles} 份来源 · 另含 ${contextCount} 项图谱背景`
      : `共 ${uniqueFiles} 份来源 · 另含 ${contextCount} 项图谱背景`;
  } else if (evidenceCount > 0) {
    drawerSubtitle = `共 ${evidenceCount} 条引用 · ${uniqueFiles} 份来源`;
  } else if (contextCount > 0) {
    drawerSubtitle = `共 ${contextCount} 项图谱背景`;
  }

  return { evidenceCount, uniqueFiles, contextCount, footerLabel, drawerSubtitle };
}

const STRONG_RE = /(?<!\*)\*\*(?!\*)(?!\s)([^\n*]*?(?:\*(?!\*)[^\n*]*?)*)(?<!\s)(?<!\*)\*\*(?!\*)/g;
const WORD_CHAR_RE = /[\p{L}\p{N}]/u;
const PUNCT_CHAR_RE = /[\p{P}\p{S}]/u;
const SKIP_INLINE_RE = /(`+)([\s\S]*?)\1|\$\$[\s\S]*?\$\$|\$[^$\n]+\$|<[A-Za-z][^>\n]*>/g;
const FENCE_OPEN_RE = /^[ \t]{0,3}(`{3,}|~{3,})/;

function fixBoldInPlain(text: string): string {
  return text.replace(STRONG_RE, (full, inner: string, offset: number, src: string) => {
    if (!inner) return full;
    const before = offset > 0 ? src[offset - 1] : '';
    const after = offset + full.length < src.length ? src[offset + full.length] : '';
    const first = inner[0];
    const last = inner[inner.length - 1];
    const needLeft = Boolean(before && WORD_CHAR_RE.test(before) && PUNCT_CHAR_RE.test(first));
    const needRight = Boolean(after && WORD_CHAR_RE.test(after) && PUNCT_CHAR_RE.test(last));
    if (!needLeft && !needRight) return full;
    return `**${needLeft ? '\u200B' : ''}${inner}${needRight ? '\u200B' : ''}**`;
  });
}

function fixBoldInLine(line: string): string {
  if (!line.includes('**')) return line;
  let out = '';
  let last = 0;
  for (const m of line.matchAll(SKIP_INLINE_RE)) {
    const idx = m.index ?? 0;
    if (idx > last) out += fixBoldInPlain(line.slice(last, idx));
    out += m[0];
    last = idx + m[0].length;
  }
  if (last < line.length) out += fixBoldInPlain(line.slice(last));
  return out;
}

/** Fix CommonMark flanking delimiter edge cases for CJK punctuation inside **...**. */
export function normalizeCjkBold(markdown: string): string {
  if (!markdown || !markdown.includes('**')) return markdown;
  const lines = markdown.split('\n');
  let fenceChar = '';
  let fenceLen = 0;
  let inMathBlock = false;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (fenceChar) {
      const closeRe = new RegExp(`^[ \\t]{0,3}${fenceChar}{${fenceLen},}[ \\t]*\\r?$`);
      if (closeRe.test(line)) {
        fenceChar = '';
        fenceLen = 0;
      }
      continue;
    }
    const open = FENCE_OPEN_RE.exec(line);
    if (open) {
      const marker = open[1];
      if (!(marker[0] === '`' && line.slice(open[0].length).includes('`'))) {
        fenceChar = marker[0];
        fenceLen = marker.length;
        continue;
      }
    }
    if (/^[ \t]{0,3}\$\$[ \t]*\r?$/.test(line)) {
      inMathBlock = !inMathBlock;
      continue;
    }
    if (inMathBlock) continue;
    lines[i] = fixBoldInLine(line);
  }
  return lines.join('\n');
}
