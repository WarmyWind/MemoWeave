import type { BuiltinToolStep, BuiltinTurn } from '../../bridge';
import { EGRESS_BUDGET_ACTION_LABEL, EGRESS_BUDGET_GUIDANCE } from './chatBudgetGuidance';
import { ToolStepsAccordion } from './ToolStepsAccordion';
import { TurnFeedback } from './TurnFeedback';

const names: Record<BuiltinToolStep['tool'], string> = {
  select_preparation_task: '关联准备任务',
  memory_search: '查询工作记忆',
  find_confirmed_methods: '查找已确认方法',
  read_memory_source: '读取来源原文',
  list_session_documents: '查看会话资料',
  read_session_document: '读取会话资料',
  read_selected_window: '读取已选窗口',
  observe_window_controls: '查看窗口操作项',
  act_on_window_control: '操作已选窗口',
  write_markdown: '保存 Markdown 副本',
  write_docx: '保存 Word 副本',
  list_agent_skills: '查找处理方法',
  read_agent_skill: '核对处理方法',
  unknown: '工具请求',
};

const reasons: Record<NonNullable<BuiltinToolStep['failure']>, string> = {
  denied: '当前无权使用，或资料范围已变化',
  invalid: '请求内容不符合要求',
  unavailable: '所需组件暂不可用',
  stale: '这次批准或资料版本已失效',
  not_approved: '未获批准',
  interrupted: '处理已经中断',
};

const phases: Record<string, string> = {
  preparing_model: '正在连接模型…',
  thinking: '正在思考…',
  responding: '正在生成回答…',
  checking_intent: '正在理解你的意图…',
  checking_processing: '正在核对相关资料…',
  waiting_related_choice: '等待选择资料处理方式',
  waiting_processing: '等待相关资料处理完成',
  approval_required: '等待你的操作批准',
  failed: '本次回答未完成',
  cancelled: '本次回答已停止',
};

export function failureText(turn: BuiltinTurn) {
  if (turn.failure_detail?.code === 'egress_budget') return EGRESS_BUDGET_GUIDANCE;
  if (turn.failure === 'timed_out') return '请求等待超时，请检查模型服务响应速度或网络后重试。';
  if (turn.failure === 'budget_exhausted') return '本次处理已达到运行预算上限，可分步继续。';
  const detail = turn.failure_detail;
  if (detail?.http_status === 401 || detail?.http_status === 403) return 'API 密钥验证或权限未通过（HTTP 401/403），请在「设置 → 模型与对话 → 内置模型」中核对密钥。';
  if (detail?.http_status === 429) return '模型服务暂时触发限流（HTTP 429），请稍后重试。';
  if (detail?.code === 'model_admission_timeout') return '本次模型调用授权检查超时，请点击重试。';
  if (detail?.code === 'model_admission_denied') return '本次模型调用未获授权，请核对资料与模型配置。';
  if (detail?.code === 'missing_tool_output' || detail?.code === 'duplicate_item') return '模型服务未接受本次工具记录，请点击重试或开始新会话。';
  if (detail?.code === 'empty_response') {
    return '模型未返回有效回答内容（可能因推理耗尽输出长度或上游返回空响应），请点击重试。';
  }
  if (detail?.code === 'incomplete_stream') {
    return '模型响应中途中断或未生成完整回答，请点击重试。';
  }
  if (detail?.code === 'network') {
    return '无法连接到模型端点或响应中途断开（请核对本地模型服务是否启动、端口及 API 地址，也可发「测试当前模型连接」自动诊断）。';
  }
  if (detail?.http_status === 400 || detail?.http_status === 422) return '模型服务拒绝了请求参数（HTTP 400/422），请核对模型 ID 与协议类型。';
  if (detail?.http_status && detail.http_status >= 500) return `模型服务内部错误（HTTP ${detail.http_status}），请稍后重试。`;
  return turn.failure === 'rejected_response'
    ? '模型返回内容未通过校验，请重试。'
    : turn.failure === 'unavailable'
      ? '无法连接所配置的模型端点，请核对服务是否运行或发「测试当前模型连接」排查。'
      : '本次回答未能完成，请点击重试或测试模型连接。';
}

export function formatBuiltinStepSummary(s: BuiltinToolStep): string {
  const custom = s.summary?.trim();
  const failSuffix = s.failure ? `（${reasons[s.failure]}）` : '';
  if (custom) {
    return failSuffix && !custom.includes(reasons[s.failure!]) ? `${custom}${failSuffix}` : custom;
  }
  if (s.method) return `使用 ${s.method} 方法${failSuffix}`;
  const base = names[s.tool] || '工具请求';
  const queryPart = s.query?.trim() ? `：“${s.query.trim()}”` : '';
  const hitPart = typeof s.hit_count === 'number' ? ` · 命中 ${s.hit_count} 条` : '';
  return `${base}${queryPart}${hitPart}${failSuffix}`;
}

export function BuiltinProgress({
  turn,
  onRetry,
  onModelSettings,
}: {
  turn: BuiltinTurn;
  onRetry?: () => void;
  onModelSettings?: () => void;
}) {
  const steps = turn.steps || [];
  const done = ['completed', 'failed', 'cancelled'].includes(turn.state);
  const running = steps.find(s => s.state === 'running');
  const waiting = ['approval_required', 'waiting_related_choice', 'waiting_processing'].includes(turn.state);
  const phase = running && !waiting ? `正在${names[running.tool]}…` : phases[turn.state] || '正在思考…';
  const mappedSteps = steps.map(s => ({
    id: s.id,
    kind: s.tool,
    summary: formatBuiltinStepSummary(s),
    status: s.state,
  }));

  return (
    <>
      {!done && !(turn.state === 'responding' && turn.answer) && (
        <TurnFeedback
          label={phase}
          detail={waiting ? '可继续操作或停止本次回答' : undefined}
          active={!waiting}
        />
      )}
      {turn.state === 'failed' && (
        <TurnFeedback
          label="回答未完成"
          detail={failureText(turn) + (turn.answer ? '（已保留上方部分内容）' : '')}
          failure
          actionLabel={turn.failure_detail?.code === 'egress_budget' && onModelSettings ? EGRESS_BUDGET_ACTION_LABEL : undefined}
          onAction={turn.failure_detail?.code === 'egress_budget' ? onModelSettings : undefined}
          onRetry={onRetry}
          retryLabel="重试"
        />
      )}
      {turn.state === 'cancelled' && (
        <TurnFeedback label="本次回答已停止" onRetry={onRetry} retryLabel="重新生成" />
      )}
      {mappedSteps.length > 0 && <ToolStepsAccordion steps={mappedSteps} />}
    </>
  );
}
