import { useState } from 'react';
import { CheckCircle2, Loader2, Pause, Play, Settings, Sparkles, Square, X } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbPauseOrCancelWeaveRun,
  kbResumeWeaveRun,
  type KbWeaveRunStatusView,
} from '../../bridge';
import { humanizeUiError } from '../../lib/humanizeUiError';
import {
  buildResumeWeaveRunPayload,
  computeWeaveProgressPercent,
  describeWeavePauseState,
  formatTokenCount,
  formatWeaveBudgetCap,
  formatWeaveStageLabel,
  resolveModelSettingsTarget,
  type ModelSettingsTarget,
} from './weaveHelpers';

interface Props {
  run: KbWeaveRunStatusView | null;
  cockpitOpen?: boolean;
  dismissedCompletedRunId?: string | null;
  onRunUpdated: (next: KbWeaveRunStatusView | null) => void;
  onDismissCompleted?: (runId: string) => void;
  onOpenModal: () => void;
  onOpenCockpit: () => void;
  onOpenModelSettings?: (target?: ModelSettingsTarget) => void;
}

export function KbWeaveProgressDock({
  run,
  cockpitOpen = false,
  dismissedCompletedRunId = null,
  onRunUpdated,
  onDismissCompleted,
  onOpenModal,
  onOpenCockpit,
  onOpenModelSettings,
}: Props) {
  const [busy, setBusy] = useState(false);

  if (!run) return null;
  const isRunning = run.status === 'running';
  const isPaused = run.status === 'paused' || run.status === 'failed';
  const isCompleted =
    run.status === 'completed' && run.run_id !== dismissedCompletedRunId;

  if (!isRunning && !isPaused && !isCompleted) return null;

  const pct = computeWeaveProgressPercent(run);
  const usedTokens = (run.tokens_in ?? 0) + (run.tokens_out ?? 0);
  const pauseInfo = isPaused ? describeWeavePauseState(run) : null;
  const dockTooltip = pauseInfo
    ? [pauseInfo.headline, pauseInfo.detail].filter(Boolean).join('\n')
    : undefined;

  async function handlePauseOrStop(cancel: boolean) {
    if (!run || busy) return;
    setBusy(true);
    try {
      const next = await kbPauseOrCancelWeaveRun(run.run_id, cancel);
      onRunUpdated(next);
      toast.success(cancel ? '已停止深度梳理（已完成结果已保留）' : '已暂停深度梳理');
    } catch (err) {
      toast.warning(humanizeUiError(err, '操作失败，请稍后重试。'));
    } finally {
      setBusy(false);
    }
  }

  async function handleResume() {
    if (!run || busy) return;
    if (pauseInfo?.isBudgetPause) {
      onOpenModal();
      return;
    }
    setBusy(true);
    try {
      const next = await kbResumeWeaveRun(
        buildResumeWeaveRunPayload(run.run_id, run.max_token_budget),
      );
      onRunUpdated(next);
      toast.success('已从断点继续深度梳理');
    } catch (err) {
      toast.warning(humanizeUiError(err, '恢复失败（已完成进度已保留），请核对设置后重试。'));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div
      className={`weave-progress-dock${isPaused ? ' is-paused' : ''}${isCompleted ? ' is-completed' : ''}`}
      data-testid="weave-progress-dock"
      role="status"
      aria-live="polite"
    >
      <div className="weave-dock-left">
        {isRunning ? (
          <Loader2 size={14} className="spin" style={{ color: 'var(--accent)', flexShrink: 0 }} aria-hidden="true" />
        ) : isPaused ? (
          <Pause size={14} style={{ color: 'var(--warning)', flexShrink: 0 }} aria-hidden="true" />
        ) : (
          <CheckCircle2 size={14} style={{ color: 'var(--positive)', flexShrink: 0 }} aria-hidden="true" />
        )}

        <div className="weave-dock-copy" title={dockTooltip}>
          <strong>
            {isCompleted
              ? `AI 深度梳理已完成 · 新增 ${run.workstreams_upserted} 条脉络、${run.insights_created} 项行动洞察`
              : isPaused
                ? `AI 深度梳理已暂停 · ${pauseInfo?.dockTag ?? '断点已安全保存'}`
                : formatWeaveStageLabel(run.stage)}
          </strong>
          {!isCompleted && (
            <>
              <span className="weave-dock-mini-bar" aria-hidden="true">
                <span
                  className={`weave-progress-fill${isPaused ? ' is-paused' : ''}`}
                  style={{ display: 'block', width: `${pct}%` }}
                />
              </span>
              <small data-testid="weave-dock-token-readout">
                {pct}% · 已用 {formatTokenCount(usedTokens)} Token · {formatWeaveBudgetCap(run.max_token_budget)}
              </small>
              {pauseInfo?.detail && (
                <small className="weave-dock-subnote" data-testid="weave-dock-error-note" title={pauseInfo.detail}>
                  · {pauseInfo.detail}
                </small>
              )}
            </>
          )}
        </div>
      </div>

      <div className="weave-dock-actions">
        {isCompleted ? (
          <>
            {!cockpitOpen && (
              <button
                type="button"
                className="weave-dock-btn is-primary"
                data-testid="weave-dock-open-cockpit-btn"
                onClick={onOpenCockpit}
              >
                <Sparkles size={12} strokeWidth={2} aria-hidden="true" />
                <span>查看脉络洞察</span>
              </button>
            )}
            {onDismissCompleted && (
              <button
                type="button"
                className="weave-cockpit-icon-btn"
                aria-label="收起完成提示"
                onClick={() => onDismissCompleted(run.run_id)}
              >
                <X size={13} strokeWidth={2} aria-hidden="true" />
              </button>
            )}
          </>
        ) : (
          <>
            <button type="button" className="weave-dock-btn" onClick={onOpenModal}>
              {pauseInfo?.showModelSettingsAction ? '查看原因' : '查看详情'}
            </button>
            {isPaused && pauseInfo?.showModelSettingsAction && onOpenModelSettings && (
              <button
                type="button"
                className="weave-dock-btn"
                data-testid="weave-dock-check-model-btn"
                onClick={() => onOpenModelSettings(resolveModelSettingsTarget(run.backend_label))}
              >
                <Settings size={11.5} strokeWidth={2} aria-hidden="true" />
                <span>检查模型</span>
              </button>
            )}
            {isPaused ? (
              <button
                type="button"
                className="weave-dock-btn is-primary"
                disabled={busy}
                onClick={() => void handleResume()}
              >
                <Play size={11.5} strokeWidth={2} aria-hidden="true" />
                <span>
                  {pauseInfo?.isBudgetPause
                    ? '调整额度继续'
                    : pauseInfo?.resumeLabel ?? '继续'}
                </span>
              </button>
            ) : (
              <button
                type="button"
                className="weave-dock-btn"
                disabled={busy}
                onClick={() => void handlePauseOrStop(false)}
              >
                <Pause size={11.5} strokeWidth={2} aria-hidden="true" />
                <span>暂停</span>
              </button>
            )}
            <button
              type="button"
              className="weave-dock-btn"
              disabled={busy}
              onClick={() => void handlePauseOrStop(true)}
            >
              <Square size={11} strokeWidth={2} aria-hidden="true" />
              <span>停止</span>
            </button>
          </>
        )}
      </div>
    </div>
  );
}
