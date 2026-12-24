import type { AgentBudgetView, AgentSettings, BudgetResetPeriod, ExternalBackend } from '../../bridge';

export const AGENT_BUDGET_MIN_TOKENS = 1_000;
export const AGENT_BUDGET_MAX_TOKENS = 9_007_199_254_740_991;
export const AGENT_BUDGET_DEFAULT_LIMIT = 1_000_000;

export const AGENT_BUDGET_PRESETS = [
  { tokens: 1_000_000, label: '100 万' },
  { tokens: 5_000_000, label: '500 万' },
  { tokens: 20_000_000, label: '2000 万' },
] as const;

export const AGENT_BUDGET_RESET_PERIODS: ReadonlyArray<{
  value: BudgetResetPeriod;
  label: string;
  toastLabel: string;
}> = [
  { value: 'manual', label: '手动', toastLabel: '手动清零计数' },
  { value: 'daily', label: '每日', toastLabel: '每日自动重置' },
  { value: 'monthly', label: '每月', toastLabel: '每月自动重置' },
];

export function resolveActiveBudget(settings: AgentSettings): AgentBudgetView {
  if (settings.budget) return settings.budget;
  const harnessId: ExternalBackend = settings.harness_id ?? 'codex';
  const used = (settings.spent ?? 0) + (settings.reserved ?? 0);
  const limit = settings.token_limit ?? AGENT_BUDGET_DEFAULT_LIMIT;
  return {
    account: harnessId === 'codex' ? 'root-codex-question-v1' : `root-harness-${harnessId}-v1`,
    harness_id: harnessId,
    spent: settings.spent ?? 0,
    reserved: settings.reserved ?? 0,
    limit,
    remaining: Math.max(0, limit - used),
    unlimited: false,
    reset_period: 'manual',
  };
}

export function parseBudgetLimitInput(
  raw: string,
): { ok: true; value: number } | { ok: false; error: string } {
  const cleaned = raw.trim().replace(/[,\s_]/g, '');
  if (!/^\d+$/.test(cleaned)) {
    return { ok: false, error: '上限需为不少于 1,000 的整数' };
  }
  const value = Number(cleaned);
  if (!Number.isSafeInteger(value) || value < AGENT_BUDGET_MIN_TOKENS) {
    return { ok: false, error: '上限需为不少于 1,000 的整数' };
  }
  if (value > AGENT_BUDGET_MAX_TOKENS) {
    return { ok: false, error: '上限数值超出支持范围' };
  }
  return { ok: true, value };
}

export function formatBudgetUsageHeadline(budget: AgentBudgetView): string {
  const spent = budget.spent.toLocaleString();
  const reserved = budget.reserved > 0 ? `（预留 ${budget.reserved.toLocaleString()}）` : '';
  if (budget.unlimited) {
    return `已计 ${spent} tokens · 不限上限${reserved}`;
  }
  return `已计 ${spent} tokens / 上限 ${budget.limit.toLocaleString()}${reserved}`;
}

export function computeBudgetProgress(budget: AgentBudgetView): {
  used: number;
  remaining: number;
  percent: number;
  tone: 'normal' | 'warning' | 'danger';
} {
  const used = budget.spent + budget.reserved;
  const remaining =
    typeof budget.remaining === 'number'
      ? Math.max(0, budget.remaining)
      : Math.max(0, budget.limit - used);
  const percent =
    budget.limit > 0 ? Math.min(100, Math.round((used / budget.limit) * 100)) : 0;
  const tone = percent >= 95 ? 'danger' : percent >= 80 ? 'warning' : 'normal';
  return { used, remaining, percent, tone };
}

export function formatCompactTokenCap(tokens: number): string {
  if (tokens >= 10_000 && tokens % 10_000 === 0) {
    return `${(tokens / 10_000).toLocaleString()} 万`;
  }
  return tokens.toLocaleString();
}

export function resetPeriodShortLabel(period: BudgetResetPeriod): string {
  if (period === 'daily') return '每日';
  if (period === 'monthly') return '每月';
  return '手动';
}

export function formatResetTimestamp(iso?: string): string | null {
  if (!iso) return null;
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return null;
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function selectSummaryHarnessBudgets(
  settings: AgentSettings,
  activeHarnessId: ExternalBackend,
): AgentBudgetView[] {
  const list = settings.harness_budgets ?? [];
  if (list.length < 2) return [];
  const noteworthy = list.filter(
    b =>
      b.harness_id === activeHarnessId ||
      b.spent > 0 ||
      b.reserved > 0 ||
      b.unlimited ||
      b.limit !== AGENT_BUDGET_DEFAULT_LIMIT ||
      b.reset_period !== 'manual' ||
      Boolean(b.last_reset_at),
  );
  return noteworthy.length >= 2 ? noteworthy : [];
}
