export const EGRESS_BUDGET_ACTION_LABEL = '前往调整额度';

export const EGRESS_BUDGET_GUIDANCE =
  '本次回答已触达本机调用额度上限，请前往「设置 → 模型与对话 → 外部代理」中的「本机调用额度」提高上限、切换为「不限额度（订阅制推荐）」或点击「清零计数」后重试。';

export function isEgressBudgetError(
  errorCode?: string | null,
  detail?: string | null,
): boolean {
  if ((errorCode ?? '').trim() === 'egress_budget') return true;
  return (detail ?? '').includes('egress_budget');
}

export function resolveEgressBudgetMessage(detail?: string | null): string {
  const trimmed = (detail ?? '').trim();
  if (trimmed && (trimmed.includes('设置') || trimmed.includes('本机调用额度'))) {
    return trimmed;
  }
  return EGRESS_BUDGET_GUIDANCE;
}
