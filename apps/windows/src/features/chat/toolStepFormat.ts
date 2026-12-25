import type { CodexToolStep } from '../../bridge';

export const MEMOWEAVE_TOOL_LABELS: Record<string, string> = {
  // Canonical 10 AppControlRegistry domain tools
  memoweave_kb_query: '查询知识图谱与记忆',
  memoweave_kb_manage: '整理知识图谱与记录',
  memoweave_ui_preferences: '调整界面偏好',
  memoweave_export_knowledge: '导出知识文档',
  memoweave_tasks_and_notices: '查看待办与通知',
  memoweave_capture_and_perception: '管理感知与采集',
  memoweave_app_settings: '查看与调整应用设置',
  memoweave_agent_and_models: '检查模型与对话助手',
  memoweave_phone_sync: '管理手机端同步',
  memoweave_workspace_navigate: '切换工作区视图',
  // Legacy / retrieval bridge aliases
  memoweave_search_memory: '检索记忆',
  memoweave_query_kg: '查询知识图谱',
  memoweave_kb_search: '检索记忆',
  memoweave_filter_timeline: '按时间筛选',
  memoweave_get_source_slice: '读取来源片段',
  memoweave_list_visual_sources: '检索视觉截图',
};

const ACTION_VERB_LABELS: Record<string, string> = {
  search: '关键词检索',
  search_memory: '检索记忆',
  search_timeline: '筛选时间线',
  query_context: '关联上下文检索',
  query_kg: '图谱关系查询',
  list_graph: '浏览知识图谱',
  list_nodes: '查看知识节点',
  list_timeline: '查看时间线',
  list_reports: '查看工作简报',
  create_node: '新增知识节点',
  update_node: '更新知识节点',
  create_edge: '建立图谱关系',
  create_timeline_entry: '新增时间线记录',
  update_timeline_entry: '更新时间线记录',
  archive: '归档条目',
  unarchive: '恢复归档条目',
  curate: '智能梳理',
  get_status: '查看状态',
  status: '查看状态',
  pause_all: '暂停采集',
  resume_all: '恢复采集',
  start_audio: '开启语音采集',
  stop_audio: '停止语音采集',
  start_screen: '开启窗口感知',
  stop_screen: '停止窗口感知',
  snooze_today: '切换今日免打扰',
  set_theme: '切换明暗主题',
  get_preferences: '读取外观偏好',
  export_markdown: '导出 Markdown',
  export_json: '导出 JSON',
  list_tasks: '查看待办列表',
  list_notifications: '查看通知提醒',
  navigate: '跳转视图',
};

const CLI_SUBCMD_LABELS: Record<string, string> = {
  'search-memory': '检索记忆',
  'query-kg': '查询知识图谱',
  'filter-timeline': '按时间筛选',
  'get-source-slice': '读取来源片段',
  'list-visual-sources': '检索视觉截图',
};

const MEMOWEAVE_TOOL_RE =
  /^(?:(?:调用工具|工具步骤)\s*[:：]\s*)?(?:MCP\s+Tool\s+)?(?:(?:mcp__)?memoweave(?:_kb|_app)?(?:__|[:/.]))?(memoweave_[a-z0-9_]+)(?:\s*[:：·\-]\s*(.+))?$/i;

const KB_CLI_RE =
  /memoweave_kb_cli\.py["']?\s+(search-memory|query-kg|filter-timeline|get-source-slice|list-visual-sources)\b([\s\S]*)$/i;

function extractCliArg(tail: string, flag: string): string {
  const re = new RegExp(`--${flag}(?:=|\\s+)(?:"([^"]+)"|'([^']+)'|(\\S+))`, 'i');
  const m = re.exec(tail);
  return (m?.[1] || m?.[2] || m?.[3] || '').trim();
}

function humanizeDetailText(detail: string): string {
  const trimmed = detail.trim();
  if (!trimmed) return '';
  const actionMatch = /^action\s*=\s*([a-z0-9_]+)(?:\s*[,，·;]\s*(.*))?$/i.exec(trimmed);
  if (actionMatch) {
    const verb = ACTION_VERB_LABELS[actionMatch[1].toLowerCase()];
    const rest = (actionMatch[2] || '').trim();
    if (verb) return rest ? `${verb} · ${rest}` : verb;
  }
  const directVerb = ACTION_VERB_LABELS[trimmed.toLowerCase()];
  if (directVerb) return directVerb;
  return trimmed;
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
  } else if (colonIdx > 0 && colonIdx <= 14) {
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
    const toolKey = toolMatch[1].toLowerCase();
    const label = MEMOWEAVE_TOOL_LABELS[toolKey] || '织记本地工具';
    const detail = humanizeDetailText(toolMatch[2] || '');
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
    const unescaped = humanizeDetailText(raw.replace(/\\\\/g, '\\'));
    const combined = unescaped.startsWith(kindLabel) ? unescaped : `${kindLabel} · ${unescaped}`;
    return splitActionAndDetails(combined, raw !== combined ? raw : null);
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
