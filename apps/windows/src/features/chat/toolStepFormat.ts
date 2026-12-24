import type { CodexToolStep } from '../../bridge';

export const MEMOWEAVE_TOOL_LABELS: Record<string, string> = {
  memoweave_search_memory: '检索记忆',
  memoweave_query_kg: '查询知识图谱',
  memoweave_kb_query: '查询知识图谱',
  memoweave_kb_search: '检索记忆',
  memoweave_filter_timeline: '按时间筛选',
  memoweave_get_source_slice: '读取来源片段',
  memoweave_list_visual_sources: '检索视觉截图',
};

const CLI_SUBCMD_LABELS: Record<string, string> = {
  'search-memory': '检索记忆',
  'query-kg': '查询知识图谱',
  'filter-timeline': '按时间筛选',
  'get-source-slice': '读取来源片段',
  'list-visual-sources': '检索视觉截图',
};

const MEMOWEAVE_TOOL_RE =
  /^(?:(?:调用工具|工具步骤)\s*[:：]\s*)?(?:MCP\s+Tool\s+)?(?:(?:mcp__)?memoweave_kb(?:__|[:/.]))?(memoweave_(?:search_memory|query_kg|kb_query|kb_search|filter_timeline|get_source_slice|list_visual_sources))(?:\s*[:：·\-]\s*(.+))?$/i;

const KB_CLI_RE =
  /memoweave_kb_cli\.py["']?\s+(search-memory|query-kg|filter-timeline|get-source-slice|list-visual-sources)\b([\s\S]*)$/i;

function extractCliArg(tail: string, flag: string): string {
  const re = new RegExp(`--${flag}(?:=|\\s+)(?:"([^"]+)"|'([^']+)'|(\\S+))`, 'i');
  const m = re.exec(tail);
  return (m?.[1] || m?.[2] || m?.[3] || '').trim();
}

export interface FormattedToolStep {
  headline: string;
  actionLabel: string;
  inputDetail: string | null;
  outputDetail: string | null;
  raw: string | null;
}

function splitActionAndDetails(combined: string, rawFallback: string | null = null): FormattedToolStep {
  const arrowIdx = combined.indexOf(' → ');
  const left = (arrowIdx >= 0 ? combined.slice(0, arrowIdx) : combined).trim();
  const outputDetail = arrowIdx >= 0 ? combined.slice(arrowIdx + 3).trim() || null : null;
  const dotIdx = left.indexOf(' · ');
  const colonIdx = left.indexOf('：');
  let actionLabel = left;
  let inputDetail: string | null = null;
  if (dotIdx > 0) {
    actionLabel = left.slice(0, dotIdx).trim();
    inputDetail = left.slice(dotIdx + 3).trim() || null;
  } else if (colonIdx > 0 && colonIdx <= 12) {
    actionLabel = left.slice(0, colonIdx).trim();
    inputDetail = left.slice(colonIdx + 1).trim() || null;
  }
  const headline = combined.length > 92 ? `${combined.slice(0, 92)}…` : combined;
  const raw = rawFallback ?? (combined.length > 92 ? combined : null);
  return { headline, actionLabel, inputDetail, outputDetail, raw };
}

export function formatToolStepSummary(step: CodexToolStep): FormattedToolStep {
  const kind = (step.kind || '').trim();
  const kindLabel = MEMOWEAVE_TOOL_LABELS[kind.toLowerCase()];
  const raw = (step.summary || '').trim();
  if (!raw) return splitActionAndDetails(kindLabel || kind || '工具调用', null);

  const toolMatch = MEMOWEAVE_TOOL_RE.exec(raw);
  if (toolMatch) {
    const label = MEMOWEAVE_TOOL_LABELS[toolMatch[1].toLowerCase()] || toolMatch[1];
    const detail = (toolMatch[2] || '').trim();
    const combined = detail ? `${label} · ${detail}` : label;
    return splitActionAndDetails(combined, raw !== combined ? raw : null);
  }

  const cliMatch = KB_CLI_RE.exec(raw);
  if (cliMatch) {
    const label = CLI_SUBCMD_LABELS[cliMatch[1].toLowerCase()];
    const tail = cliMatch[2] || '';
    const q = extractCliArg(tail, 'query') || extractCliArg(tail, 'source-id');
    const dFrom = extractCliArg(tail, 'date-from');
    const dTo = extractCliArg(tail, 'date-to');
    const range = dFrom || dTo ? `${dFrom || '…'}~${dTo || '…'}` : '';
    const detail = [q, range].filter(Boolean).join(' ');
    const combined = detail ? `${label} · ${detail}` : label;
    return splitActionAndDetails(combined, raw);
  }

  if (kindLabel) {
    const unescaped = raw.replace(/\\\\/g, '\\');
    const combined = unescaped.startsWith(kindLabel) ? unescaped : `${kindLabel} · ${unescaped}`;
    return splitActionAndDetails(combined);
  }

  const psMatch = /powershell(?:\.exe)?["']?\s+(?:-[a-zA-Z]+\s+)*-Command\s+["']?(.+?)["']?$/i.exec(raw);
  if (psMatch) {
    const inner = psMatch[1].replace(/\\"/g, '"').replace(/\\\\/g, '\\').trim();
    const short = inner.length > 76 ? `${inner.slice(0, 76)}…` : inner;
    return splitActionAndDetails(short, raw !== short ? raw : null);
  }

  const cmdMatch = /cmd(?:\.exe)?["']?\s+\/c\s+(.+)$/i.exec(raw);
  if (cmdMatch) {
    const inner = cmdMatch[1].trim();
    const short = inner.length > 76 ? `${inner.slice(0, 76)}…` : inner;
    return splitActionAndDetails(short, raw !== short ? raw : null);
  }

  return splitActionAndDetails(raw.replace(/\\\\/g, '\\'));
}
