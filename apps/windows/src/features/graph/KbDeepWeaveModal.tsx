import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  AlertTriangle,
  CheckCircle2,
  Cpu,
  Layers,
  Loader2,
  Pause,
  Play,
  Settings,
  Sparkles,
  Square,
  X,
} from 'lucide-react';
import { toast } from 'sonner';
import {
  kbEstimateWeaveCost,
  kbPauseOrCancelWeaveRun,
  kbResumeWeaveRun,
  kbStartWeaveRun,
  type KbWeaveCostEstimate,
  type KbWeaveRunStatusView,
  type KbWeaveScope,
} from '../../bridge';
import {
  buildResumeWeaveRunPayload,
  buildStartWeaveRunPayload,
  computeWeaveProgressPercent,
  describeWeavePauseState,
  formatDurationEstimate,
  formatTokenCount,
  formatWeaveBudgetCap,
  formatWeaveStageLabel,
  isWeaveIpcUnavailableError,
  pickPausedResumeBudget,
  pickSuggestedTokenBudget,
  resolveModelSettingsTarget,
  resolveNextEstimateBudget,
  resolveWeaveStageIndex,
  type ModelSettingsTarget,
  WEAVE_BUDGET_PRESETS,
  WEAVE_SCOPE_OPTIONS,
  WEAVE_STAGE_STEPS,
} from './weaveHelpers';
import { humanizeUiError } from '../../lib/humanizeUiError';
import './kb-modals.css';
import './weave-cockpit.css';

interface Props {
  open: boolean;
  activeRun: KbWeaveRunStatusView | null;
  initialEstimate?: KbWeaveCostEstimate | null;
  onClose: () => void;
  onRunUpdated: (run: KbWeaveRunStatusView | null) => void;
  onOpenLocalCurate?: () => void;
  onOpenModelSettings?: (target?: ModelSettingsTarget) => void;
  onOpenInsights?: () => void;
}

export function KbDeepWeaveModal({
  open,
  activeRun,
  initialEstimate = null,
  onClose,
  onRunUpdated,
  onOpenLocalCurate,
  onOpenModelSettings,
  onOpenInsights,
}: Props) {
  const [scope, setScope] = useState<KbWeaveScope>('recent_7d');
  const [estimate, setEstimate] = useState<KbWeaveCostEstimate | null>(initialEstimate);
  const [estimating, setEstimating] = useState(false);
  const [estimateError, setEstimateError] = useState('');
  const [unsupportedBackend, setUnsupportedBackend] = useState(false);
  const isPausedOrFailed =
    activeRun?.status === 'paused' || activeRun?.status === 'failed';
  const [budgetTokens, setBudgetTokens] = useState<number>(() =>
    isPausedOrFailed
      ? pickPausedResumeBudget(activeRun)
      : pickSuggestedTokenBudget(initialEstimate),
  );
  const [actionBusy, setActionBusy] = useState(false);
  const budgetTouchedByUserRef = useRef(false);
  const estGenRef = useRef(0);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  function selectBudgetTokens(nextTokens: number) {
    budgetTouchedByUserRef.current = true;
    setBudgetTokens(nextTokens);
  }

  const isRunningOrPaused =
    activeRun?.status === 'running' || isPausedOrFailed;

  useEffect(() => {
    if (!open) {
      budgetTouchedByUserRef.current = false;
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open]);

  useEffect(() => {
    if (!open || !isPausedOrFailed) return;
    budgetTouchedByUserRef.current = false;
    setBudgetTokens(pickPausedResumeBudget(activeRun));
  }, [open, isPausedOrFailed, activeRun?.run_id, activeRun?.status, activeRun?.max_token_budget, activeRun?.pause_reason]);

  useEffect(() => {
    if (!open || isRunningOrPaused) return;
    if (initialEstimate && initialEstimate.scope === scope) {
      setEstimate(initialEstimate);
      setBudgetTokens(cur => resolveNextEstimateBudget(cur, initialEstimate, budgetTouchedByUserRef.current));
      return;
    }
    const ticket = ++estGenRef.current;
    setEstimating(true);
    setEstimateError('');
    setUnsupportedBackend(false);
    void kbEstimateWeaveCost(scope)
      .then(est => {
        if (ticket !== estGenRef.current) return;
        setEstimate(est);
        setBudgetTokens(cur => resolveNextEstimateBudget(cur, est, budgetTouchedByUserRef.current));
      })
      .catch(err => {
        if (ticket !== estGenRef.current) return;
        if (isWeaveIpcUnavailableError(err)) {
          setUnsupportedBackend(true);
          setEstimate(null);
        } else {
          setEstimateError(humanizeUiError(err, '预估深度梳理额度失败（本机数据安全），请稍后重试。'));
        }
      })
      .finally(() => {
        if (ticket === estGenRef.current) setEstimating(false);
      });
  }, [open, scope, isRunningOrPaused, initialEstimate]);

  if (!open) return null;

  async function handleStart() {
    if (actionBusy || !estimate) return;
    setActionBusy(true);
    setEstimateError('');
    try {
      const next = await kbStartWeaveRun(
        buildStartWeaveRunPayload({
          scope,
          estimatedTotalTokens: estimate.estimated_total_tokens,
          budgetTokens,
        }),
      );
      onRunUpdated(next);
      toast.success('已启动 AI 深度梳理，可随时关闭窗口转入后台运行');
    } catch (err) {
      setEstimateError(humanizeUiError(err, '启动深度梳理失败（本机数据安全），请稍后重试。'));
    } finally {
      setActionBusy(false);
    }
  }

  async function handlePauseOrCancel(cancel: boolean) {
    if (!activeRun || actionBusy) return;
    setActionBusy(true);
    try {
      const next = await kbPauseOrCancelWeaveRun(activeRun.run_id, cancel);
      onRunUpdated(next);
      toast.success(cancel ? '已停止本次深度梳理（已完成结果已保留）' : '已暂停深度梳理，可随时从断点继续');
    } catch (err) {
      toast.warning(humanizeUiError(err, '操作深度梳理任务失败，请稍后重试。'));
    } finally {
      setActionBusy(false);
    }
  }

  async function handleResume() {
    if (!activeRun || actionBusy) return;
    setActionBusy(true);
    try {
      const next = await kbResumeWeaveRun(
        buildResumeWeaveRunPayload(activeRun.run_id, budgetTokens),
      );
      onRunUpdated(next);
      toast.success('已从上次断点继续深度梳理');
    } catch (err) {
      toast.warning(humanizeUiError(err, '恢复深度梳理失败（已完成进度已保留），请核对设置后重试。'));
    } finally {
      setActionBusy(false);
    }
  }

  const stageIdx = resolveWeaveStageIndex(activeRun?.stage);
  const progressPct = computeWeaveProgressPercent(activeRun);
  const liveTokens = (activeRun?.tokens_in ?? 0) + (activeRun?.tokens_out ?? 0);
  const pausePresentation = isPausedOrFailed ? describeWeavePauseState(activeRun) : null;

  const modalContent = (
    <div
      className="kb-modal-backdrop"
      role="presentation"
      onMouseDown={e => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className="kb-modal weave-modal"
        role="dialog"
        aria-modal="true"
        aria-label="AI 深度梳理与脉络重构"
        data-testid="kb-deep-weave-modal"
      >
        <div className="kb-modal-head">
          <h2>
            <Sparkles size={16} strokeWidth={2} aria-hidden="true" />
            <span>AI 深度梳理与脉络重构</span>
          </h2>
          <button
            type="button"
            className="kb-modal-close"
            aria-label="关闭深度梳理窗口"
            onClick={onClose}
          >
            <X size={16} strokeWidth={1.9} aria-hidden="true" />
          </button>
        </div>

        <div className="kb-modal-body weave-modal-body">
          {isRunningOrPaused && activeRun ? (
            <>
              <div className="weave-estimate-card" data-testid="weave-live-progress-panel">
                <div className="weave-estimate-head">
                  <strong style={{ fontSize: 'var(--type-sm)' }}>
                    {isPausedOrFailed
                      ? activeRun.status === 'failed'
                        ? '深度梳理已中断（已完成进度已安全保留）'
                        : '深度梳理已暂停（断点已安全保存）'
                      : formatWeaveStageLabel(activeRun.stage)}
                  </strong>
                  <span className="weave-engine-pill">
                    <Cpu size={12} strokeWidth={1.9} aria-hidden="true" />
                    <span>{activeRun.backend_label || '当前大模型'}</span>
                  </span>
                </div>

                <div className="weave-stepper" role="list" aria-label="梳理阶段进度">
                  {WEAVE_STAGE_STEPS.map((step, idx) => {
                    const cls =
                      idx < stageIdx
                        ? 'weave-step is-done'
                        : idx === stageIdx
                          ? 'weave-step is-active'
                          : 'weave-step';
                    return (
                      <div key={step.id} className={cls} role="listitem">
                        {idx < stageIdx ? (
                          <CheckCircle2 size={12} strokeWidth={2.2} aria-hidden="true" />
                        ) : idx === stageIdx && activeRun.status === 'running' ? (
                          <Loader2 size={12} className="spin" aria-hidden="true" />
                        ) : (
                          <Layers size={11.5} strokeWidth={1.8} aria-hidden="true" />
                        )}
                        <span>{step.shortLabel}</span>
                      </div>
                    );
                  })}
                </div>

                <div className="weave-progress-track" role="progressbar" aria-valuenow={progressPct} aria-valuemin={0} aria-valuemax={100}>
                  <div
                    className={`weave-progress-fill${isPausedOrFailed ? ' is-paused' : ''}`}
                    style={{ width: `${progressPct}%` }}
                  />
                </div>

                <div className="weave-live-stats">
                  <span>
                    条目进度 <strong>{activeRun.completed_items}/{Math.max(activeRun.total_items, activeRun.completed_items)}</strong>（{progressPct}%）
                  </span>
                  <span data-testid="weave-live-token-readout">
                    已消耗 <strong>{formatTokenCount(liveTokens)}</strong> Token · {formatWeaveBudgetCap(activeRun.max_token_budget)}
                  </span>
                  <span>
                    新发现 <strong>{activeRun.workstreams_upserted}</strong> 脉络 · <strong>{activeRun.edges_upserted}</strong> 关联 · <strong>{activeRun.insights_created}</strong> 洞察
                  </span>
                </div>

                {(pausePresentation || activeRun.pause_reason || activeRun.error_message) && (
                  <div className="weave-token-warning" role="status" data-testid="weave-pause-reason">
                    <AlertTriangle size={14} strokeWidth={2} aria-hidden="true" />
                    <div className="weave-warning-body">
                      <p>{pausePresentation?.headline ?? humanizeUiError(activeRun.error_message || activeRun.pause_reason)}</p>
                      {pausePresentation?.detail && (
                        <p className="weave-error-detail" data-testid="weave-error-detail">
                          <strong>详细说明：</strong>
                          {pausePresentation.detail}
                        </p>
                      )}
                      {pausePresentation?.showModelSettingsAction && onOpenModelSettings && (
                        <div className="weave-warning-actions">
                          <button
                            type="button"
                            className="btn-secondary"
                            data-testid="weave-check-model-btn"
                            onClick={() => {
                              onClose();
                              onOpenModelSettings(resolveModelSettingsTarget(activeRun.backend_label));
                            }}
                          >
                            <Settings size={12.5} strokeWidth={1.9} aria-hidden="true" />
                            <span>前往检查模型连接</span>
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                )}

                {isPausedOrFailed && (
                  <div className="weave-budget-row" data-testid="weave-paused-budget-selector">
                    <span className="weave-section-label" style={{ marginBottom: 0 }}>
                      继续梳理的 Token 预算上限
                    </span>
                    <div className="weave-budget-pills" role="group" aria-label="继续梳理的 Token 预算上限">
                      {WEAVE_BUDGET_PRESETS.map(preset => (
                        <button
                          key={preset.tokens}
                          type="button"
                          className="weave-budget-pill"
                          data-testid={`weave-paused-budget-${preset.tokens}`}
                          aria-pressed={budgetTokens === preset.tokens}
                          disabled={actionBusy}
                          onClick={() => selectBudgetTokens(preset.tokens)}
                        >
                          {preset.label}
                        </button>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            </>
          ) : (
            <>
              <div>
                <span className="weave-section-label">1. 选择梳理范围</span>
                <div className="weave-scope-grid" role="group" aria-label="选择 AI 深度梳理范围">
                  {WEAVE_SCOPE_OPTIONS.map(opt => (
                    <button
                      key={opt.value}
                      type="button"
                      className="weave-scope-card"
                      data-testid={`weave-scope-${opt.value}`}
                      aria-pressed={scope === opt.value}
                      disabled={actionBusy}
                      onClick={() => setScope(opt.value)}
                    >
                      <strong>{opt.label}</strong>
                      <small>{opt.desc}</small>
                    </button>
                  ))}
                </div>
              </div>

              {unsupportedBackend ? (
                <div className="weave-token-warning" role="status">
                  <AlertTriangle size={15} strokeWidth={2} aria-hidden="true" />
                  <p>
                    <strong>当前后台版本暂未启用深度织网引擎</strong>：您可先使用「0 Token 本地去重」整理重复节点与归档建议。
                  </p>
                </div>
              ) : estimating ? (
                <div className="weave-estimate-card" aria-busy="true">
                  <div className="weave-estimate-head">
                    <span className="weave-engine-pill">
                      <Loader2 size={12} className="spin" aria-hidden="true" />
                      <span>正在精确估算待精读条目与 Token 消耗…</span>
                    </span>
                  </div>
                </div>
              ) : estimate ? (
                <>
                  <div className="weave-estimate-card" data-testid="weave-estimate-card">
                    <div className="weave-estimate-head">
                      <span className="weave-section-label" style={{ marginBottom: 0 }}>
                        2. 额度预估与模型引擎
                      </span>
                      <span
                        className={`weave-engine-pill${estimate.is_local_model ? ' is-local' : ''}`}
                        data-testid="weave-engine-pill"
                      >
                        <Cpu size={12} strokeWidth={1.9} aria-hidden="true" />
                        <span>
                          {estimate.backend_label || '当前助手模型'}
                          {estimate.is_local_model ? ' · 本机零云端外发' : ''}
                        </span>
                      </span>
                    </div>

                    <div className="weave-metrics-grid">
                      <div className="weave-metric-box">
                        <span>待深度精读</span>
                        <strong>{estimate.pending_items} 项</strong>
                        <small>已跳过 {estimate.cached_items} 项未变更</small>
                      </div>
                      <div className="weave-metric-box">
                        <span>预估消耗额度</span>
                        <strong data-testid="weave-estimated-tokens">
                          {formatTokenCount(estimate.estimated_total_tokens)} Token
                        </strong>
                        <small>
                          入 ~{formatTokenCount(estimate.estimated_input_tokens)} · 出 ~{formatTokenCount(estimate.estimated_output_tokens)}
                        </small>
                      </div>
                      <div className="weave-metric-box">
                        <span>预计调用与耗时</span>
                        <strong>约 {estimate.estimated_llm_calls} 次</strong>
                        <small>{formatDurationEstimate(estimate.estimated_duration_secs)}</small>
                      </div>
                    </div>

                    <div className="weave-budget-row">
                      <span className="weave-section-label" style={{ marginBottom: 0 }}>
                        Token 预算保护上限
                      </span>
                      <div className="weave-budget-pills" role="group" aria-label="Token 预算保护上限">
                        {WEAVE_BUDGET_PRESETS.map(preset => (
                          <button
                            key={preset.tokens}
                            type="button"
                            className="weave-budget-pill"
                            data-testid={`weave-budget-${preset.tokens}`}
                            aria-pressed={budgetTokens === preset.tokens}
                            onClick={() => selectBudgetTokens(preset.tokens)}
                          >
                            {preset.label}
                          </button>
                        ))}
                      </div>
                    </div>
                  </div>

                  {!estimate.llm_ready ? (
                    <div className="weave-token-warning" role="status" data-testid="weave-no-llm-notice">
                      <AlertTriangle size={15} strokeWidth={2} aria-hidden="true" />
                      {estimate.warning_message?.trim() ? (
                        <p>
                          <strong>当前模型暂未就绪</strong>：
                          {humanizeUiError(
                            estimate.warning_message,
                            '请先前往「设置 → 模型与对话」核对连接与授权，或先使用零消耗「0 Token 本地去重」进行基础整理。',
                          )}
                        </p>
                      ) : (
                        <p>
                          <strong>当前尚未配置可用的大模型</strong>：请先前往「设置 → 模型与对话」完成连接，或先使用零消耗「0 Token 本地去重」进行基础整理。
                        </p>
                      )}
                    </div>
                  ) : (
                    <div className="weave-token-warning" role="status" data-testid="weave-high-token-warning">
                      <AlertTriangle size={15} strokeWidth={2} aria-hidden="true" />
                      <p>
                        <strong>
                          {estimate.is_local_model
                            ? '本机模型算力提示：'
                            : '高 Token 消耗提醒：'}
                        </strong>
                        {estimate.warning_message?.trim() ||
                          (estimate.is_local_model
                            ? '深度梳理将由本机模型逐批跨文档精读并重构工作脉络与行动洞察，不会向云端发送数据；支持随时暂停并从断点续跑。'
                            : 'AI 深度梳理将由大模型跨文档精读并重构工作脉络、语义关联与行动洞察，预计消耗较多 Token 额度。支持随时暂停与断点续跑，已产出的脉络与洞察会自动保留且不重复计费。')}
                      </p>
                    </div>
                  )}
                </>
              ) : null}

              {estimateError && (
                <div className="weave-token-warning" role="alert">
                  <AlertTriangle size={15} strokeWidth={2} aria-hidden="true" />
                  <p>{estimateError}</p>
                </div>
              )}
            </>
          )}
        </div>

        <div className="kb-modal-footer">
          {isRunningOrPaused && activeRun ? (
            <>
              <button
                type="button"
                className="btn-secondary"
                disabled={actionBusy}
                onClick={() => void handlePauseOrCancel(true)}
              >
                <Square size={12.5} strokeWidth={2} aria-hidden="true" />
                <span>停止梳理</span>
              </button>
              {isPausedOrFailed ? (
                <>
                  <button type="button" className="btn-secondary" onClick={onClose}>
                    稍后处理
                  </button>
                  <button
                    type="button"
                    className="btn-primary"
                    data-testid="weave-resume-btn"
                    disabled={actionBusy}
                    onClick={() => void handleResume()}
                  >
                    <Play size={13} strokeWidth={2} aria-hidden="true" />
                    <span>{pausePresentation?.resumeLabel ?? '继续梳理'}</span>
                  </button>
                </>
              ) : (
                <>
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={actionBusy}
                    onClick={() => void handlePauseOrCancel(false)}
                  >
                    <Pause size={13} strokeWidth={2} aria-hidden="true" />
                    <span>暂停</span>
                  </button>
                  <button type="button" className="btn-primary" onClick={onClose}>
                    转入后台运行
                  </button>
                </>
              )}
            </>
          ) : (
            <>
              {onOpenLocalCurate && (
                <button
                  type="button"
                  className="btn-ghost"
                  data-testid="weave-local-dedup-fallback-btn"
                  onClick={() => {
                    onClose();
                    onOpenLocalCurate();
                  }}
                >
                  0 Token 本地去重
                </button>
              )}
              {onOpenInsights && activeRun?.status === 'completed' && (
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => {
                    onClose();
                    onOpenInsights();
                  }}
                >
                  查看上次洞察
                </button>
              )}
              <button type="button" className="btn-secondary" onClick={onClose}>
                取消
              </button>
              {estimate && !estimate.llm_ready && onOpenModelSettings ? (
                <button
                  type="button"
                  className="btn-primary"
                  onClick={() => {
                    onClose();
                    onOpenModelSettings(resolveModelSettingsTarget(estimate?.backend_label));
                  }}
                >
                  <Settings size={13} strokeWidth={1.9} aria-hidden="true" />
                  <span>前往配置模型</span>
                </button>
              ) : (
                <button
                  type="button"
                  className="btn-primary"
                  data-testid="weave-confirm-start-btn"
                  disabled={
                    actionBusy ||
                    estimating ||
                    unsupportedBackend ||
                    !estimate ||
                    !estimate.llm_ready ||
                    estimate.pending_items === 0
                  }
                  onClick={() => void handleStart()}
                >
                  {actionBusy ? (
                    <Loader2 size={13} className="spin" aria-hidden="true" />
                  ) : (
                    <Sparkles size={13} strokeWidth={2} aria-hidden="true" />
                  )}
                  <span>
                    {estimate && estimate.pending_items === 0
                      ? '当前范围已是最新'
                      : '确认额度并开始梳理'}
                  </span>
                </button>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );

  return typeof document !== 'undefined' ? createPortal(modalContent, document.body) : modalContent;
}
