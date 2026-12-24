import { useEffect, useRef, useState } from 'react';
import { RotateCcw } from 'lucide-react';
import { toast } from 'sonner';
import {
  request,
  resetAgentBudget,
  updateAgentBudget,
  type AgentSettings,
  type BudgetResetPeriod,
  type CodexExecutionMode,
  type ExternalBackend,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import {
  AGENT_BUDGET_PRESETS,
  AGENT_BUDGET_RESET_PERIODS,
  computeBudgetProgress,
  formatBudgetUsageHeadline,
  formatCompactTokenCap,
  formatResetTimestamp,
  parseBudgetLimitInput,
  resetPeriodShortLabel,
  resolveActiveBudget,
  selectSummaryHarnessBudgets,
} from './agentBudgetHelpers';
import { harnessLabel } from './harnesses';

export function AgentBudgetControl({
  settings,
  agentName,
  disabled,
  customLimitInput,
  customLimitError,
  onCustomLimitChange,
  onSaveCustomLimit,
  onSelectPreset,
  onToggleUnlimited,
  onChangeResetPeriod,
  onReset,
}: {
  settings: AgentSettings;
  agentName?: string;
  disabled: boolean;
  customLimitInput: string;
  customLimitError?: string;
  onCustomLimitChange: (next: string) => void;
  onSaveCustomLimit: () => void;
  onSelectPreset: (tokens: number, label: string) => void;
  onToggleUnlimited: (unlimited: boolean) => void;
  onChangeResetPeriod: (period: BudgetResetPeriod) => void;
  onReset: () => void;
}) {
  const budget = resolveActiveBudget(settings);
  const harnessName =
    settings.budget || settings.harness_id
      ? harnessLabel(budget.harness_id)
      : (agentName || harnessLabel(budget.harness_id));
  const usageHeadline = formatBudgetUsageHeadline(budget);
  const progress = computeBudgetProgress(budget);
  const lastResetLabel = formatResetTimestamp(budget.last_reset_at);
  const summaryHarnesses = selectSummaryHarnessBudgets(settings, budget.harness_id);

  return (
    <div className="agent-budget-panel" data-testid="agent-budget-panel" data-harness={budget.harness_id}>
      <div className="agent-budget-head">
        <div className="agent-budget-head-main">
          <div className="agent-budget-title-row">
            <strong>本机调用额度</strong>
            <span className="agent-budget-harness-tag">{harnessName}</span>
            {budget.unlimited && (
              <span className="settings-pill" data-tone="positive">不限上限</span>
            )}
          </div>
          <span className="agent-budget-usage" data-testid="agent-budget-usage">
            {usageHeadline}
          </span>
        </div>
        <div className="agent-budget-head-actions">
          {lastResetLabel && (
            <span className="agent-budget-reset-time" data-testid="agent-budget-last-reset">
              上次重置：{lastResetLabel}
            </span>
          )}
          <button
            type="button"
            className="btn-secondary agent-budget-reset-btn"
            data-testid="agent-budget-reset-btn"
            disabled={disabled}
            onClick={onReset}
          >
            <RotateCcw size={12} strokeWidth={1.85} aria-hidden="true" />
            <span>清零计数</span>
          </button>
        </div>
      </div>

      <div className="agent-budget-toggle-row">
        <div>
          <span className="agent-budget-toggle-label">不限额度（订阅制推荐）</span>
          <small>开启后不再因本机额度上限拦截对话，仍持续精确统计已用 tokens。</small>
        </div>
        <UiSwitch
          checked={budget.unlimited}
          onCheckedChange={onToggleUnlimited}
          disabled={disabled}
          ariaLabel="不限额度（订阅制推荐）"
        />
      </div>

      {!budget.unlimited && (
        <div className="agent-budget-capped" data-testid="agent-budget-capped-controls">
          <div className="agent-budget-progress-row">
            <div className="agent-budget-progress-track" aria-hidden="true">
              <div
                className="agent-budget-progress-fill"
                data-tone={progress.tone}
                style={{ width: `${progress.percent}%` }}
              />
            </div>
            <span className="agent-budget-remaining">
              剩余 {progress.remaining.toLocaleString()} tokens（{progress.percent}%）
            </span>
          </div>

          <div className="agent-budget-cap-row">
            <div className="agent-budget-presets" role="group" aria-label="快捷额度上限">
              {AGENT_BUDGET_PRESETS.map(preset => (
                <button
                  key={preset.tokens}
                  type="button"
                  className="agent-budget-chip"
                  aria-pressed={budget.limit === preset.tokens}
                  disabled={disabled}
                  onClick={() => onSelectPreset(preset.tokens, preset.label)}
                >
                  {preset.label}
                </button>
              ))}
            </div>
            <div className="agent-budget-custom">
              <input
                type="text"
                inputMode="numeric"
                aria-label="自定义额度上限（tokens）"
                placeholder="输入整数，至少 1000"
                value={customLimitInput}
                disabled={disabled}
                onChange={e => onCustomLimitChange(e.target.value)}
                onKeyDown={e => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    onSaveCustomLimit();
                  }
                }}
              />
              <button
                type="button"
                className="btn-secondary agent-budget-save-btn"
                disabled={disabled}
                onClick={onSaveCustomLimit}
              >
                保存上限
              </button>
            </div>
          </div>
          {customLimitError && (
            <p role="alert" className="agent-budget-inline-error">
              {customLimitError}
            </p>
          )}
        </div>
      )}

      <div className="agent-budget-cycle-row">
        <span className="agent-budget-sub-label">自动重置周期</span>
        <div className="agent-budget-segmented" role="group" aria-label="自动重置周期">
          {AGENT_BUDGET_RESET_PERIODS.map(period => (
            <button
              key={period.value}
              type="button"
              className="agent-budget-chip"
              aria-pressed={budget.reset_period === period.value}
              disabled={disabled}
              onClick={() => onChangeResetPeriod(period.value)}
            >
              {period.label}
            </button>
          ))}
        </div>
      </div>

      {summaryHarnesses.length > 0 && (
        <div className="agent-budget-harnesses" data-testid="agent-budget-harnesses">
          <span className="agent-budget-sub-label">各代理独立计数</span>
          <div className="agent-budget-harness-list">
            {summaryHarnesses.map(item => (
              <span
                key={item.harness_id}
                className="agent-budget-harness-chip"
                data-harness={item.harness_id}
                data-active={item.harness_id === budget.harness_id ? 'true' : undefined}
              >
                <strong>{harnessLabel(item.harness_id)}</strong>
                <span>
                  {item.spent.toLocaleString()}
                  {item.unlimited ? ' · 不限' : ` / ${formatCompactTokenCap(item.limit)}`}
                  {item.reset_period !== 'manual' ? ` · ${resetPeriodShortLabel(item.reset_period)}` : ''}
                </span>
              </span>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}

export function AgentSettingsPane({
  connected,
  refreshRevision,
  onChanged,
  agentName = '外部代理',
  selectionKey = '',
}: {
  connected: boolean;
  refreshRevision: number;
  onChanged: () => Promise<void>;
  agentName?: string;
  selectionKey?: string;
}) {
  const [value, setValue] = useState<AgentSettings | null>(null);
  const [busy, setBusy] = useState(false);
  const [budgetBusy, setBudgetBusy] = useState(false);
  const [error, setError] = useState('');
  const [customLimitInput, setCustomLimitInput] = useState('');
  const [customLimitError, setCustomLimitError] = useState('');
  const pickingWorkspaceRef = useRef(false);

  const activeBudget = value ? resolveActiveBudget(value) : null;

  useEffect(() => {
    if (!activeBudget) return;
    setCustomLimitInput(String(activeBudget.limit));
    setCustomLimitError('');
  }, [activeBudget?.harness_id, activeBudget?.limit]);

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    async function read() {
      if (!connected) return;
      try {
        const v = await request({ kind: 'get_agent_settings' });
        if (alive && v.kind === 'agent_settings') {
          setValue(v.settings);
          if (v.settings.configuration_state === 'checking') {
            timer = setTimeout(() => void read(), 500);
          }
        }
      } catch (e) {
        if (alive) setError((e as Error).message);
      }
    }
    const unsub = subscribeStateChange(['agent'], () => {
      clearTimeout(timer);
      void read();
    });
    void read();
    return () => {
      alive = false;
      clearTimeout(timer);
      unsub();
    };
  }, [connected, refreshRevision, selectionKey]);

  async function change(enabling: boolean) {
    if (!value || busy) return;
    setBusy(true);
    setError('');
    try {
      const v = await request({
        kind: 'set_agent_settings',
        enabled: enabling,
        expected_policy: value.policy_revision,
      });
      if (v.kind !== 'agent_settings') throw Error('Agent 设置回执无法核对。');
      setValue(v.settings);
      await onChanged();
      toast.success(enabling ? `已开启 ${agentName} 对话` : `已关闭 ${agentName} 对话`);
    } catch (e) {
      setError((e as Error).message);
      const v = await request({ kind: 'get_agent_settings' }).catch(() => null);
      if (v?.kind === 'agent_settings') setValue(v.settings);
      await onChanged().catch(() => {});
    } finally {
      setBusy(false);
    }
  }

  async function background(enabling: boolean) {
    if (!value || busy) return;
    setBusy(true);
    setError('');
    try {
      let latest = value;
      if (enabling && !latest.memory_enabled) {
        const mem = await request({ kind: 'get_memory_settings' });
        if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
          await request({
            kind: 'set_memory_settings',
            enabled: true,
            expected_policy: mem.settings.policy_revision,
          });
          const refreshed = await request({ kind: 'get_agent_settings' });
          if (refreshed.kind === 'agent_settings') latest = refreshed.settings;
        }
      }
      const v = await request({
        kind: 'set_agent_background',
        enabled: enabling,
        expected_policy: latest.policy_revision,
      });
      if (v.kind !== 'agent_settings') throw Error('背景授权回执无法核对。');
      setValue(v.settings);
      await onChanged();
      toast.success(enabling ? '已允许读取本机记忆与导入资料' : '已关闭长期背景访问');
    } catch (e) {
      setError((e as Error).message);
      const v = await request({ kind: 'get_agent_settings' }).catch(() => null);
      if (v?.kind === 'agent_settings') setValue(v.settings);
      await onChanged().catch(() => {});
    } finally {
      setBusy(false);
    }
  }

  async function changeMode(mode: CodexExecutionMode) {
    if (!value || busy) return;
    setBusy(true);
    setError('');
    try {
      const v = await request({ kind: 'set_codex_execution_mode', mode });
      if (v.kind === 'agent_settings') setValue(v.settings);
      await onChanged();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function chooseWorkspace() {
    if (!value || busy || pickingWorkspaceRef.current) return;
    pickingWorkspaceRef.current = true;
    setBusy(true);
    setError('');
    try {
      const v = await request({ kind: 'choose_codex_workspace' });
      if (v.kind === 'agent_settings') {
        setValue(v.settings);
        if (v.settings.workspace_custom) toast.success(`已切换工作目录：${v.settings.workspace_label}`);
      }
      await onChanged();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      pickingWorkspaceRef.current = false;
      setBusy(false);
    }
  }

  async function clearWorkspace() {
    if (!value || busy) return;
    setBusy(true);
    setError('');
    try {
      const v = await request({ kind: 'clear_codex_workspace' });
      if (v.kind === 'agent_settings') {
        setValue(v.settings);
        toast.success('已恢复默认工作区 (exports)');
      }
      await onChanged();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  function currentHarnessId(): ExternalBackend {
    return activeBudget?.harness_id ?? value?.harness_id ?? 'codex';
  }

  async function handleToggleUnlimited(unlimited: boolean) {
    if (!value || budgetBusy) return;
    const harnessId = currentHarnessId();
    setBudgetBusy(true);
    setError('');
    setCustomLimitError('');
    try {
      const next = await updateAgentBudget({ harness_id: harnessId, unlimited });
      setValue(next);
      await onChanged().catch(() => {});
      const name = harnessLabel(harnessId);
      toast.success(
        unlimited
          ? `已开启 ${name} 不限额度（仍统计用量）`
          : `已恢复 ${name} 额度上限控制`,
      );
    } catch (e) {
      const msg = (e as Error).message || '更新额度模式失败。';
      setError(msg);
      toast.error(msg);
    } finally {
      setBudgetBusy(false);
    }
  }

  async function handleSelectPreset(tokens: number, label: string) {
    if (!value || budgetBusy) return;
    const harnessId = currentHarnessId();
    setBudgetBusy(true);
    setError('');
    setCustomLimitError('');
    try {
      const next = await updateAgentBudget({
        harness_id: harnessId,
        limit_tokens: tokens,
        unlimited: false,
      });
      setValue(next);
      setCustomLimitInput(String(tokens));
      await onChanged().catch(() => {});
      toast.success(`已将 ${harnessLabel(harnessId)} 调用上限设为 ${label} tokens`);
    } catch (e) {
      const msg = (e as Error).message || '保存调用上限失败。';
      setError(msg);
      toast.error(msg);
    } finally {
      setBudgetBusy(false);
    }
  }

  async function handleSaveCustomLimit() {
    if (!value || budgetBusy) return;
    const parsed = parseBudgetLimitInput(customLimitInput);
    if (!parsed.ok) {
      setCustomLimitError(parsed.error);
      return;
    }
    const harnessId = currentHarnessId();
    setBudgetBusy(true);
    setError('');
    setCustomLimitError('');
    try {
      const next = await updateAgentBudget({
        harness_id: harnessId,
        limit_tokens: parsed.value,
        unlimited: false,
      });
      setValue(next);
      setCustomLimitInput(String(parsed.value));
      await onChanged().catch(() => {});
      toast.success(`已保存 ${harnessLabel(harnessId)} 调用上限：${parsed.value.toLocaleString()} tokens`);
    } catch (e) {
      const msg = (e as Error).message || '保存调用上限失败。';
      setCustomLimitError(msg);
      toast.error(msg);
    } finally {
      setBudgetBusy(false);
    }
  }

  async function handleChangeResetPeriod(period: BudgetResetPeriod) {
    if (!value || budgetBusy) return;
    const harnessId = currentHarnessId();
    setBudgetBusy(true);
    setError('');
    try {
      const next = await updateAgentBudget({
        harness_id: harnessId,
        reset_period: period,
      });
      setValue(next);
      await onChanged().catch(() => {});
      const meta = AGENT_BUDGET_RESET_PERIODS.find(p => p.value === period);
      toast.success(`已将 ${harnessLabel(harnessId)} 切换为${meta?.toastLabel ?? period}`);
    } catch (e) {
      const msg = (e as Error).message || '更新自动重置周期失败。';
      setError(msg);
      toast.error(msg);
    } finally {
      setBudgetBusy(false);
    }
  }

  async function handleResetBudget() {
    if (!value || budgetBusy) return;
    const harnessId = currentHarnessId();
    setBudgetBusy(true);
    setError('');
    try {
      const next = await resetAgentBudget({ harness_id: harnessId });
      setValue(next);
      await onChanged().catch(() => {});
      toast.success(`已清零 ${harnessLabel(harnessId)} 调用计数`);
    } catch (e) {
      const msg = (e as Error).message || '清零调用计数失败。';
      setError(msg);
      toast.error(msg);
    } finally {
      setBudgetBusy(false);
    }
  }

  const otherProviderBound = !!value?.background_provider && !value.background_enabled;
  const subtitle = !value
    ? `正在读取本机 ${agentName} 代理设置…`
    : value.configured
      ? `${value.provider} · ${value.model}`
      : value.configuration_state === 'checking'
        ? `正在核对 ${agentName} 与本地词表…`
        : value.configuration_state === 'failed'
          ? `${agentName} 代理校验失败，可点击上方「重新检测」恢复，或点击「用于对话」重新确认。`
          : `请在上方完成检测并选择 ${agentName}，即可管理对话权限与工作目录。`;
  const pillTone = value?.enabled
    ? 'positive'
    : value?.configuration_state === 'failed'
      ? 'warning'
      : value?.configuration_state === 'checking'
        ? undefined
        : 'warning';
  const pillLabel = !value
    ? '读取中'
    : value.enabled
      ? '已开启'
      : value.configuration_state === 'checking'
        ? '核对中'
        : value.configuration_state === 'failed'
          ? '校验失败'
          : '未开启';
  const showMainControls = Boolean(value?.configured || value?.enabled || value?.background_enabled);

  const budgetControlEl = value ? (
    <AgentBudgetControl
      settings={value}
      agentName={agentName}
      disabled={!connected || budgetBusy}
      customLimitInput={customLimitInput}
      customLimitError={customLimitError}
      onCustomLimitChange={next => {
        setCustomLimitInput(next);
        if (customLimitError) setCustomLimitError('');
      }}
      onSaveCustomLimit={() => void handleSaveCustomLimit()}
      onSelectPreset={(tokens, label) => void handleSelectPreset(tokens, label)}
      onToggleUnlimited={unlimited => void handleToggleUnlimited(unlimited)}
      onChangeResetPeriod={period => void handleChangeResetPeriod(period)}
      onReset={() => void handleResetBudget()}
    />
  ) : null;

  return (
    <section className="memory-settings" aria-labelledby="agent-settings-title">
      <div className="settings-card-head">
        <div>
          <h3 id="agent-settings-title">{agentName} 代理与工作记忆权限</h3>
          <p>{subtitle}</p>
        </div>
        <span className="settings-pill" data-tone={pillTone} role="status">
          {pillLabel}
        </span>
      </div>

      {showMainControls && value && (
        <div className="settings-group-card">
          <div className="setting-row-block">
            <div>
              <strong>启用 {agentName} 对话</strong>
              <small>将问题与关联背景交由本机 {agentName} 代理处理并执行工作任务。</small>
            </div>
            <UiSwitch
              checked={!!value.enabled}
              onCheckedChange={checked => void change(checked)}
              disabled={!connected || !value || (!value.configured && !value.enabled) || busy}
              ariaLabel={value.enabled ? `关闭 ${agentName} 对话` : `开启 ${agentName} 对话`}
            />
          </div>
          <div className="setting-row-block">
            <div>
              <strong>允许读取本机记忆与导入资料</strong>
              <small>
                {value.background_enabled
                  ? `已允许检索长期记忆并发送至 ${value.background_provider}`
                  : otherProviderBound
                    ? `当前授权绑定在 ${value.background_provider}，开启后切换为当前 ${agentName}`
                    : '关闭时仅发送问题本身；开启后自动检索已导入文件夹与长期记忆。'}
              </small>
            </div>
            <UiSwitch
              checked={!!value.background_enabled}
              onCheckedChange={checked => void background(checked)}
              disabled={!connected || !value || busy || (!value.background_enabled && (!value.configured || !value.enabled))}
              ariaLabel={value.background_enabled ? '停止使用长期背景' : '允许使用长期背景'}
            />
          </div>
          <div className="setting-row-block">
            <div>
              <strong>默认执行权限</strong>
              <small>控制 {agentName} 在工作目录读写文件或执行命令的确认方式，可在对话底栏切换。</small>
            </div>
            <UiSelect
              ariaLabel="默认执行权限"
              value={value.execution_mode ?? 'request_approval'}
              disabled={!connected || !value || busy}
              onValueChange={val => void changeMode(val as CodexExecutionMode)}
              options={[
                { value: 'request_approval', label: '逐次确认' },
                { value: 'full_access', label: '完全访问' },
                { value: 'read_only', label: '仅只读问答' },
              ]}
            />
          </div>
          <div className="setting-row-block">
            <div>
              <strong>工作目录</strong>
              <small className="setting-row-value" title={value.workspace_label}>
                {value.workspace_label}
              </small>
            </div>
            <div className="setting-row-right">
              {value.workspace_custom && (
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={!connected || busy}
                  onClick={() => void clearWorkspace()}
                >
                  恢复默认
                </button>
              )}
              <button
                type="button"
                className="btn-secondary"
                disabled={!connected || busy}
                onClick={() => void chooseWorkspace()}
              >
                更换目录
              </button>
            </div>
          </div>
          {budgetControlEl}
        </div>
      )}

      {!showMainControls && value?.budget && (
        <div className="settings-group-card">{budgetControlEl}</div>
      )}

      {value?.cleanup_pending && (
        <div style={{ marginTop: 10 }}>
          <InlineAlert tone="warning" role="status" message="旧问题处理仍在退出，正在等待清理。" />
        </div>
      )}
      {error && (
        <div style={{ marginTop: 10 }}>
          <InlineAlert message={error} onDismiss={() => setError('')} />
        </div>
      )}
    </section>
  );
}
