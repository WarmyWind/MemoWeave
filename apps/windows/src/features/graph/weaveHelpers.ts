import type {
  KbWeaveCostEstimate,
  KbWeaveInsightItem,
  KbWeaveRunStatusView,
  KbWeaveScope,
  KbWorkstreamItem,
} from '../../bridge';
import { humanizeUiError } from '../../lib/humanizeUiError';

export const WEAVE_SCOPE_OPTIONS: ReadonlyArray<{
  value: KbWeaveScope;
  label: string;
  desc: string;
}> = [
  {
    value: 'recent_7d',
    label: '近 7 天增量',
    desc: '聚焦本周新沉淀的会议、文档与手记，消耗较低、反馈最快',
  },
  {
    value: 'recent_30d',
    label: '近 30 天工作',
    desc: '串联月度周期项目、决策演进与跨团队协作依赖',
  },
  {
    value: 'all',
    label: '全量知识库',
    desc: '通读全部活跃资料并重构完整工作脉络与战略洞察（首次推荐）',
  },
];

export const WEAVE_BUDGET_PRESETS: ReadonlyArray<{
  tokens: number;
  label: string;
}> = [
  { tokens: 50_000, label: '5 万 Token' },
  { tokens: 150_000, label: '15 万 Token' },
  { tokens: 300_000, label: '30 万 Token' },
  { tokens: 0, label: '不设上限' },
];

export const WEAVE_STAGE_STEPS: ReadonlyArray<{
  id: string;
  label: string;
  shortLabel: string;
}> = [
  { id: 'distill', label: '语义提炼', shortLabel: '1. 提炼' },
  { id: 'link', label: '跨文档关联', shortLabel: '2. 关联' },
  { id: 'workstream', label: '脉络重构', shortLabel: '3. 脉络' },
  { id: 'insight', label: '战略洞察', shortLabel: '4. 洞察' },
];

export function formatTokenCount(tokens?: number | null): string {
  const n = Math.max(0, Math.round(Number(tokens) || 0));
  if (n >= 100_000) return `${(n / 10_000).toFixed(1).replace(/\.0$/, '')} 万`;
  if (n >= 10_000) return `${(n / 10_000).toFixed(2).replace(/\.?0+$/, '')} 万`;
  return n.toLocaleString('en-US');
}

export function formatDurationEstimate(secs?: number | null): string {
  const s = Math.max(0, Math.round(Number(secs) || 0));
  if (s <= 0) return '数秒';
  if (s < 60) return `约 ${s} 秒`;
  const mins = Math.max(1, Math.round(s / 60));
  return `约 ${mins} 分钟`;
}

export function pickSuggestedTokenBudget(estimate?: KbWeaveCostEstimate | null): number {
  const est = Math.max(0, estimate?.estimated_total_tokens ?? 0);
  if (est <= 40_000) return 50_000;
  if (est <= 125_000) return 150_000;
  if (est <= 260_000) return 300_000;
  return 0;
}

/**
 * When async cost estimation finishes after a scope switch, preserve any budget
 * preset explicitly chosen by the user (e.g. `0` = 不设上限) instead of overwriting it.
 */
export function resolveNextEstimateBudget(
  currentBudget: number,
  estimate: KbWeaveCostEstimate | null | undefined,
  userTouched: boolean,
): number {
  if (userTouched) return normalizeWeaveTokenBudget(currentBudget);
  return pickSuggestedTokenBudget(estimate);
}

/**
 * Normalize a weave token budget into a non-negative integer where `0` explicitly
 * represents "unlimited" (不设上限). Never collapses `0` to `null` or `undefined`.
 */
export function normalizeWeaveTokenBudget(tokens?: number | null): number {
  if (typeof tokens !== 'number' || !Number.isFinite(tokens) || tokens <= 0) return 0;
  return Math.round(tokens);
}

export function buildStartWeaveRunPayload(params: {
  scope: KbWeaveScope;
  estimatedTotalTokens: number;
  budgetTokens: number;
}): {
  scope: KbWeaveScope;
  confirmed_token_estimate: number;
  max_token_budget: number;
} {
  return {
    scope: params.scope,
    confirmed_token_estimate: Math.max(0, Math.round(params.estimatedTotalTokens || 0)),
    max_token_budget: normalizeWeaveTokenBudget(params.budgetTokens),
  };
}

export function buildResumeWeaveRunPayload(
  runId: string,
  budgetTokens: number,
): {
  run_id: string;
  max_token_budget: number;
} {
  return {
    run_id: runId,
    max_token_budget: normalizeWeaveTokenBudget(budgetTokens),
  };
}

export function formatWeaveBudgetCap(maxTokenBudget?: number | null): string {
  const budget = normalizeWeaveTokenBudget(maxTokenBudget);
  return budget > 0 ? `上限 ${formatTokenCount(budget)}` : '不限额度';
}

export function formatWeavePauseReason(
  reason?: string | null,
  errorMessage?: string | null,
): string {
  const trimmed = (reason || '').trim();
  const detail = (errorMessage || '').trim();
  if (!trimmed) {
    if (detail) return humanizeUiError(detail);
    return '任务已在当前断点安全暂停（已完成结果已保留），可调整预算上限后继续梳理。';
  }
  switch (trimmed.toLowerCase()) {
    case 'llm_error_auto_paused':
      return '模型调用遇到异常，深度梳理已在当前断点安全暂停（已完成结果已保留）。请核对模型连接、登录状态或记忆读取授权后点击「重试继续」。';
    case 'token_budget_reached':
      return '已达到本次 Token 预算上限，任务已在当前断点安全暂停。可在下方切换为「不设上限」或调高预算上限后继续梳理。';
    case 'auth_or_quota':
    case 'missing_authentication':
    case 'unauthorized':
      return '模型登录已过期、未开启记忆读取授权或额度不足，任务已在当前断点安全暂停（已产出结果已保留）。请前往「设置 → 模型与对话」核对后点击「重试继续」。';
    case 'rate_limited':
    case 'quota_exceeded':
      return '当前模型触发频率限制或额度已满，任务已在当前断点安全暂停（已完成结果已保留）。请稍候片刻重试或切换模型。';
    case 'network_timeout':
    case 'timeout':
    case 'timed_out':
      return '连接模型服务超时，任务已在当前断点安全暂停（已完成结果已保留）。请检查网络或代理设置后点击「重试继续」。';
    case 'model_unavailable':
    case 'not_configured':
      return '当前 AI 模型暂不可用，任务已在当前断点安全暂停。请前往「设置 → 模型与对话」检查连接后再重试。';
    case 'user_paused':
      return '已手动暂停本次深度梳理，已完成进度与产出已安全保留，可随时继续。';
    case 'interrupted_restart':
      return '上次深度梳理因应用重启中断，断点已自动保存，可从断点继续。';
    case 'emergency_stop':
      return '已响应紧急停止指令暂停本次深度梳理，解除后可从断点继续。';
    case 'failed':
      return '深度梳理执行中断，已完成进度与产出已保留。请检查模型连接后点击「重试继续」。';
    default:
      return humanizeUiError(
        { code: trimmed, message: detail || trimmed },
        '深度梳理已在当前断点安全暂停（已完成结果已保留），请核对配置后重试。',
      );
  }
}

export interface WeavePausePresentation {
  headline: string;
  detail: string | null;
  dockTag: string;
  isBudgetPause: boolean;
  showModelSettingsAction: boolean;
  resumeLabel: string;
}

const MODEL_RELATED_PAUSE_CODES = new Set([
  'llm_error_auto_paused',
  'auth_or_quota',
  'missing_authentication',
  'unauthorized',
  'rate_limited',
  'quota_exceeded',
  'network_timeout',
  'timeout',
  'timed_out',
  'model_unavailable',
  'not_configured',
  'failed',
]);

export function describeWeavePauseState(
  run?: Pick<KbWeaveRunStatusView, 'status' | 'pause_reason' | 'error_message'> | null,
): WeavePausePresentation {
  const code = (run?.pause_reason || '').trim().toLowerCase();
  const isFailed = run?.status === 'failed';
  const isBudgetPause = code === 'token_budget_reached';
  const rawErr = (run?.error_message || '').trim();
  const humanizedErr = rawErr ? humanizeUiError(rawErr) : '';
  const headline = formatWeavePauseReason(
    run?.pause_reason || (isFailed ? 'failed' : null),
    rawErr || null,
  );
  // Avoid repeating identical text if headline already equals humanizedErr
  const detail = humanizedErr && humanizedErr !== headline ? humanizedErr : null;
  const showModelSettingsAction =
    isFailed ||
    MODEL_RELATED_PAUSE_CODES.has(code) ||
    /模型|授权|登录|额度|代理|连接/.test(detail || '');
  const dockTag = isBudgetPause
    ? '已达预算上限（可调整额度）'
    : showModelSettingsAction
      ? '模型调用异常（断点已保留）'
      : code === 'emergency_stop'
        ? '已响应急停暂停'
        : code === 'interrupted_restart'
          ? '重启断点待继续'
          : '断点已安全保存';
  const resumeLabel = isBudgetPause
    ? '继续梳理'
    : showModelSettingsAction
      ? '重试继续'
      : '继续梳理';
  return {
    headline,
    detail,
    dockTag,
    isBudgetPause,
    showModelSettingsAction,
    resumeLabel,
  };
}

/**
 * Pick a sensible default budget preset when resuming a paused weave run.
 * - For `token_budget_reached`, steps up to the next higher preset above both
 *   consumed tokens and the previous cap (or `0` = 不设上限 if >= 30 万).
 * - Otherwise preserves the run's existing budget (`0` stays `0` = 不设上限).
 */
export function pickPausedResumeBudget(run?: KbWeaveRunStatusView | null): number {
  if (!run) return 0;
  const currentCap = normalizeWeaveTokenBudget(run.max_token_budget);
  const used = Math.max(0, (run.tokens_in ?? 0) + (run.tokens_out ?? 0));
  const isBudgetPause = (run.pause_reason || '').trim().toLowerCase() === 'token_budget_reached';
  if (!isBudgetPause) return currentCap;
  const floor = Math.max(currentCap, used);
  for (const preset of WEAVE_BUDGET_PRESETS) {
    if (preset.tokens > 0 && preset.tokens > floor) {
      return preset.tokens;
    }
  }
  return 0;
}

export function formatWeaveStageLabel(stage?: string | null): string {
  switch ((stage || '').toLowerCase()) {
    case 'distill':
    case 'extract':
      return '正在语义提炼文档与会议事实';
    case 'link':
    case 'linking':
      return '正在发现跨文档语义关联与依赖';
    case 'workstream':
    case 'workstreams':
      return '正在重构双时态工作脉络与演进节点';
    case 'insight':
    case 'insights':
      return '正在提炼跨脉络冲突、卡点与行动建议';
    case 'done':
    case 'completed':
      return '深度梳理已完成';
    default:
      return '正在准备深度梳理任务';
  }
}

export function resolveWeaveStageIndex(stage?: string | null): number {
  switch ((stage || '').toLowerCase()) {
    case 'distill':
    case 'extract':
      return 0;
    case 'link':
    case 'linking':
      return 1;
    case 'workstream':
    case 'workstreams':
      return 2;
    case 'insight':
    case 'insights':
      return 3;
    case 'done':
    case 'completed':
      return 4;
    default:
      return 0;
  }
}

export function computeWeaveProgressPercent(run?: KbWeaveRunStatusView | null): number {
  if (!run) return 0;
  if (run.status === 'completed') return 100;
  const total = Math.max(0, run.total_items || 0);
  const done = Math.max(0, run.completed_items || 0);
  if (total > 0) {
    return Math.max(4, Math.min(99, Math.round((done / total) * 100)));
  }
  const idx = resolveWeaveStageIndex(run.stage);
  return Math.min(95, (idx + 1) * 22);
}

export function formatInsightKindLabel(kind?: string | null): string {
  switch ((kind || '').toLowerCase()) {
    case 'hidden_dependency':
      return '隐性跨脉络依赖';
    case 'contradiction_or_supersession':
      return '决策冲突或更替';
    case 'recurring_bottleneck':
      return '反复出现的卡点';
    case 'orphan_commitment_or_drift':
      return '待跟进承诺偏离';
    case 'prioritized_next_action':
      return '建议优先推进';
    default:
      return '工作洞察';
  }
}

export function formatInsightSeverity(severity?: string | null): {
  label: string;
  tone: 'warning' | 'accent' | 'positive';
} {
  switch ((severity || '').toLowerCase()) {
    case 'high':
    case 'critical':
      return { label: '优先关注', tone: 'warning' };
    case 'medium':
      return { label: '值得留意', tone: 'accent' };
    default:
      return { label: '趋势观察', tone: 'positive' };
  }
}

export function formatWorkstreamKindLabel(kind?: string | null): string {
  switch ((kind || '').toLowerCase()) {
    case 'project':
      return '专项推进';
    case 'recurring_cycle':
      return '周期运营';
    case 'governance_policy':
      return '制度治理';
    case 'incident_resolution':
      return '问题闭环';
    case 'strategic_initiative':
      return '战略方向';
    default:
      return '工作脉络';
  }
}

export function formatWorkstreamCadenceLabel(cadence?: string | null): string {
  switch ((cadence || '').toLowerCase()) {
    case 'daily':
      return '日度节奏';
    case 'weekly':
      return '周度循环';
    case 'monthly':
      return '月度循环';
    case 'quarterly':
      return '季度周期';
    case 'milestone':
    case 'ad_hoc':
      return '阶段推进';
    default:
      return cadence?.trim() || '';
  }
}

export function formatWorkstreamHealth(health?: string | null): {
  label: string;
  tone: 'positive' | 'warning' | 'accent';
} {
  switch ((health || '').toLowerCase()) {
    case 'at_risk':
    case 'blocked':
      return { label: '存在卡点', tone: 'warning' };
    case 'stalled':
    case 'needs_review':
      return { label: '待复核', tone: 'warning' };
    case 'completed':
      return { label: '已收口', tone: 'accent' };
    default:
      return { label: '推进顺畅', tone: 'positive' };
  }
}

export function parseEvidenceRefTarget(
  rawRef?: string | null,
): { kind: 'event' | 'node'; id: string } | null {
  const s = (rawRef || '').trim();
  if (!s) return null;
  if (s.startsWith('timeline:')) {
    const id = s.slice('timeline:'.length).trim();
    return id ? { kind: 'event', id } : null;
  }
  if (s.startsWith('event:')) {
    const id = s.slice('event:'.length).trim();
    return id ? { kind: 'event', id } : null;
  }
  if (s.startsWith('node:')) {
    const id = s.slice('node:'.length).trim();
    return id ? { kind: 'node', id } : null;
  }
  if (/^[0-9a-f]{8}-[0-9a-f]{4}-/i.test(s)) {
    return { kind: 'event', id: s };
  }
  return { kind: 'node', id: s };
}

export function buildInsightAskPrompt(insight: KbWeaveInsightItem): string {
  const kindLabel = formatInsightKindLabel(insight.kind);
  const parts = [
    `请结合本地工作记忆，帮我深入分析这条「${kindLabel}」洞察：『${insight.title.trim()}』`,
  ];
  if (insight.summary?.trim()) {
    parts.push(`当前脉络背景：${insight.summary.trim()}`);
  }
  if (insight.action_suggestion?.trim()) {
    parts.push(`请评估建议动作「${insight.action_suggestion.trim()}」的可行性，并给出按优先级排序的具体推进步骤与关键沟通要点。`);
  } else {
    parts.push('请列出背后的关键证据时间线、核心风险点以及建议优先推进的下一步动作。');
  }
  return parts.join('\n');
}

export function buildWorkstreamAskPrompt(ws: KbWorkstreamItem): string {
  const parts = [
    `请基于本地知识图谱与工作记忆，为工作脉络「${ws.title.trim()}」生成一份最新状态复盘：`,
    '1. 梳理近期关键进展与决策更替；',
    '2. 标出当前阻塞卡点、隐性跨团队依赖及未收口承诺；',
    '3. 给出接下来最值得优先推进的 3 项具体行动建议。',
  ];
  return parts.join('\n');
}

export function isWeaveIpcUnavailableError(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false;
  const code = (err as { code?: unknown }).code;
  return code === 'unknown_action' || code === 'unexpected_view';
}

/**
 * Minimum viewport width (px) at which both left WorkstreamInsightsCockpit
 * and right GraphInspectorDrawer can remain simultaneously docked without
 * squeezing the center canvas strip below a comfortable interactive width.
 */
export const GRAPH_DUAL_DRAWER_MIN_WIDTH = 1520;

export function shouldMutuallyExcludeGraphDrawers(viewportWidth: number): boolean {
  if (!Number.isFinite(viewportWidth) || viewportWidth <= 0) return true;
  return viewportWidth < GRAPH_DUAL_DRAWER_MIN_WIDTH;
}

export type ModelSettingsTarget = 'external_agents' | 'builtin_llm' | 'model';

const EXTERNAL_BACKEND_LABEL_RE =
  /(?:\b(?:pi\s*cli|codex|antigravity|agy|hermes|claude\s*code)\b|外部代理)/i;
const BUILTIN_BACKEND_LABEL_RE =
  /(?:内置|builtin|ollama|lm\s*studio|openai|anthropic|deepseek|qianfan|千帆|moonshot|kimi|qwen|zhipu|glm|vertex|本机模型|自定义\s*api|gemini\s*api)/i;

/**
 * Resolve the exact Settings sub-tab (`external_agents` vs `builtin_llm`) from a weave
 * run/estimate backend label so "前往检查模型连接" lands directly on the active engine.
 */
export function resolveModelSettingsTarget(
  backendLabel?: string | null,
): ModelSettingsTarget {
  const s = (backendLabel || '').trim();
  if (!s) return 'model';
  if (EXTERNAL_BACKEND_LABEL_RE.test(s)) return 'external_agents';
  if (BUILTIN_BACKEND_LABEL_RE.test(s)) return 'builtin_llm';
  return 'model';
}
