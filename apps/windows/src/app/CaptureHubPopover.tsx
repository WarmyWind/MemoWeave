import { useCallback, useEffect, useRef } from 'react';
import { ArrowUpRight, Radio, Sparkles } from 'lucide-react';
import { toast } from 'sonner';
import {
  clearPerceptionSnooze,
  getPerceptionStatus,
  type AudioKnowledgeActivity,
  type AudioStatus,
  type PerceptionStatus,
  type Status,
} from '../bridge';
import { UiPopover } from '../components/ui/Popover';
import { UiSwitch } from '../components/ui/Switch';
import {
  formatAudioActivityExcerpt,
  formatAudioActivityStage,
  formatAudioDurationShort,
  formatRelativeAudioTime,
  mergeAudioActivities,
} from '../features/audio/audioActivityHelpers';
import { LiveAudioMeterBar, QuickVoiceBookmarkBar } from '../features/audio/LiveAudioMeterBar';
import { CaptureControl } from '../features/controls/CaptureControl';
import { GlobalControl } from '../features/controls/GlobalControl';
import type { SettingsTarget } from '../features/settings/settingsMeta';
import { AppIcon } from './AppIcon';
import { deriveCaptureHubSummary, formatCaptureSourceDetail, sourceTitles } from './captureHubHelpers';

export function CaptureHubPopover({
  status,
  audioStatus,
  recentAudioActivities = [],
  perceptionStatus,
  memoryReady,
  settingsRevision,
  open,
  proactiveBusy,
  proactiveError,
  onOpenChange,
  onToggleProactive,
  onOpenSettings,
  onOpenEvent,
  onOpenGraphNode,
  onOpenAudioAttribution,
  onPerceptionStatus,
  onRefreshStatus,
  onRefreshCaptureStatus,
}: {
  status: Status | null;
  audioStatus: AudioStatus | null;
  recentAudioActivities?: AudioKnowledgeActivity[];
  perceptionStatus: PerceptionStatus | null;
  memoryReady: boolean;
  settingsRevision: number;
  open: boolean;
  proactiveBusy: boolean;
  proactiveError: string;
  onOpenChange: (open: boolean) => void;
  onToggleProactive: (enabled: boolean) => Promise<void>;
  onOpenSettings: (target: SettingsTarget) => void;
  onOpenEvent?: (eventId: string) => void;
  onOpenGraphNode?: (nodeId: string) => void;
  onOpenAudioAttribution?: () => void;
  onPerceptionStatus: (st: PerceptionStatus) => void;
  onRefreshStatus: () => Promise<void>;
  onRefreshCaptureStatus: () => void;
}) {
  const triggerRef = useRef<HTMLButtonElement>(null);
  const closeWithRestore = useCallback(() => {
    onOpenChange(false);
    requestAnimationFrame(() => {
      triggerRef.current?.focus({ preventScroll: true });
    });
  }, [onOpenChange]);

  useEffect(() => {
    if (!open) return;
    function onKey(e: KeyboardEvent) {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        if (document.querySelector('dialog[open], [aria-modal="true"]')) return;
        e.preventDefault();
        e.stopPropagation();
        closeWithRestore();
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, closeWithRestore]);

  const summary = deriveCaptureHubSummary(status, audioStatus, perceptionStatus, memoryReady);
  const { emergencyStopped, hasActiveCapture, proactiveEnabled, proactiveCardPhase, proactiveSubtitle, hubVisualState, hubText, policyBadge } = summary;
  const audioLiveActive = Boolean(
    status?.core_ready &&
    status.mode === 'local' &&
    !emergencyStopped &&
    (
      proactiveCardPhase === 'standby' ||
      proactiveCardPhase === 'recording' ||
      proactiveCardPhase === 'processing' ||
      audioStatus?.inputs.some(i => !i.input_stopped && ['recording', 'auto_recording', 'listening_standby', 'silent'].includes(i.state))
    ),
  );
  const topActivities = mergeAudioActivities(audioStatus?.recent_activities ?? [], recentAudioActivities, 3);

  function handleActivityClick(act: AudioKnowledgeActivity) {
    if (act.stage === 'pending_attribution' && onOpenAudioAttribution) {
      onOpenChange(false);
      onOpenAudioAttribution();
      return;
    }
    if (act.timeline_entry_id && onOpenEvent) {
      onOpenChange(false);
      onOpenEvent(act.timeline_entry_id);
      return;
    }
    if (act.project_id && onOpenGraphNode) {
      onOpenChange(false);
      onOpenGraphNode(act.project_id);
    }
  }
  return (
    <div className="capture-hub">
      <UiPopover
        open={open}
        onOpenChange={onOpenChange}
        side="top"
        align="start"
        sideOffset={8}
        id="capture-hub-popover"
        ariaLabel="采集来源与统一暂停恢复"
        className={`capture-hub-popover${emergencyStopped ? ' is-emergency-stopped' : ''}`}
        trigger={
          <button ref={triggerRef} type="button" className="capture-hub-trigger" data-state={hubVisualState} aria-haspopup="dialog" aria-expanded={open} aria-controls="capture-hub-popover" title={hubText} aria-label={`本机采集状态：${hubText}`}>
            <span className="capture-hub-compact-icon" aria-hidden="true"><Radio size={16} strokeWidth={1.75} /><span className="capture-hub-compact-dot" /></span>
            <span className="capture-hub-label"><span className="capture-hub-pulse" aria-hidden="true" />{hubText}</span>
            {['active', 'vad-standby', 'vad-recording', 'vad-processing'].includes(hubVisualState) ? (
              <span className="mw-live-wave" data-state={hubVisualState} aria-hidden="true">
                <span /><span /><span /><span />
              </span>
            ) : (
              <span className="capture-hub-dots" aria-hidden="true">
                {(['microphone', 'screen', 'phone'] as const).map(id => {
                  const s = status?.sources.find(src => src.id === id);
                  return <span key={id} className={`capture-hub-dot ${s?.state || 'not_ready'}`} />;
                })}
              </span>
            )}
          </button>
        }
      >
        <div className="capture-hub-header"><strong>采集状态与控制</strong><button type="button" aria-label="关闭采集控制" onClick={closeWithRestore}>×</button></div>
        {status?.core_ready && status.mode === 'local' && (
          <>
            <div className="capture-hub-proactive" data-phase={proactiveCardPhase}>
              <div className="capture-hub-proactive-top">
                <div className="capture-hub-proactive-meta">
                  <strong>主动感知（人声自动收音）</strong>
                  <small><span className="capture-hub-proactive-dot" aria-hidden="true" />{proactiveSubtitle}</small>
                </div>
                <UiSwitch
                  checked={memoryReady && proactiveEnabled && !emergencyStopped}
                  disabled={!memoryReady || emergencyStopped || proactiveBusy || audioStatus?.model_state !== 'ready'}
                  ariaLabel="切换主动感知自动收音"
                  title={!memoryReady ? '需先开启本机工作记忆才能启用主动感知' : undefined}
                  onCheckedChange={v => void onToggleProactive(v)}
                />
              </div>
              {!memoryReady && !emergencyStopped && (
                <div className="capture-hub-proactive-gate">
                  <span>工作记忆未开启，暂不可收音</span>
                  <button type="button" className="capture-hub-gate-cta" onClick={() => onOpenSettings('memory')}>去开启 →</button>
                </div>
              )}
            </div>
            {open && audioLiveActive && (
              <>
                <LiveAudioMeterBar active={true} compact />
                <QuickVoiceBookmarkBar compact disabled={!memoryReady || emergencyStopped} />
              </>
            )}
            {(topActivities.length > 0 || audioLiveActive) && (
              <div className="capture-hub-activity-feed" data-testid="capture-hub-audio-activities">
                <div className="capture-hub-activity-head">
                  <strong>
                    <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />
                    <span>最近自动记录</span>
                  </strong>
                  <button
                    type="button"
                    className="capture-hub-policy-link"
                    onClick={() => onOpenSettings('microphone')}
                  >
                    全部 ›
                  </button>
                </div>
                {topActivities.length === 0 ? (
                  <p className="capture-hub-activity-empty">
                    人声停顿后将自动记录、本机转写并沉淀至时间线与知识图谱。
                  </p>
                ) : (
                  <ul className="capture-hub-activity-list">
                    {topActivities.map(act => {
                      const stageMeta = formatAudioActivityStage(act);
                      const timeText = formatRelativeAudioTime(act.recorded_at_ms);
                      const durText = formatAudioDurationShort(act.duration_ms);
                      const metaLine = [timeText, durText].filter(Boolean).join(' · ');
                      const excerpt = formatAudioActivityExcerpt(act, 48);
                      const clickable = Boolean(
                        (act.stage === 'pending_attribution' && onOpenAudioAttribution) ||
                        (act.timeline_entry_id && onOpenEvent) ||
                        (act.project_id && onOpenGraphNode),
                      );
                      return (
                        <li key={act.id} className="capture-hub-activity-item" data-stage={act.stage}>
                          <button
                            type="button"
                            className={`capture-hub-activity-btn${clickable ? ' is-clickable' : ''}`}
                            disabled={!clickable}
                            onClick={() => handleActivityClick(act)}
                          >
                            <div className="capture-hub-activity-top">
                              <span className="audio-activity-badge" data-tone={stageMeta.tone}>
                                <span className="audio-activity-dot" aria-hidden="true" />
                                {stageMeta.label}
                              </span>
                              <span className="capture-hub-activity-meta">
                                {act.entities_extracted > 0 && (
                                  <span className="audio-activity-k-pill">+{act.entities_extracted} 知识点</span>
                                )}
                                {metaLine && <span>{metaLine}</span>}
                                {clickable && <ArrowUpRight size={11} strokeWidth={2} aria-hidden="true" />}
                              </span>
                            </div>
                            <p className="capture-hub-activity-excerpt" title={act.transcript_excerpt || act.detail}>
                              {excerpt}
                            </p>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            )}
            {proactiveError && <p className="capture-hub-proactive-err" role="alert">{proactiveError}</p>}
            {policyBadge && (
              <div className="capture-hub-policy-row" data-tone={policyBadge.tone} title={policyBadge.title}>
                <span><span className="capture-hub-policy-dot" aria-hidden="true" />{policyBadge.text}</span>
                <div className="capture-hub-policy-actions">
                  {policyBadge.tone === 'snoozed' && (
                    <button type="button" className="capture-hub-gate-cta" onClick={() => void clearPerceptionSnooze().then(() => { void getPerceptionStatus().then(onPerceptionStatus).catch(() => {}); void onRefreshStatus(); toast.success('已恢复主动感知'); }).catch(e => toast.error((e as Error).message))}>恢复</button>
                  )}
                  <button type="button" className="capture-hub-policy-link" onClick={() => onOpenSettings('perception')}>规则 ›</button>
                </div>
              </div>
            )}
          </>
        )}
        <div className="capture-hub-sources">
          {(['microphone', 'screen', 'phone'] as const).map(id => {
            const s = status?.sources.find(src => src.id === id);
            const cleanDetail = formatCaptureSourceDetail(id, status, audioStatus, perceptionStatus, summary);
            return (
              <button type="button" key={id} className={`capture-hub-source ${s?.state || 'not_ready'}`} aria-label={`${sourceTitles[id]}：${cleanDetail}`} onClick={() => onOpenSettings(id)}>
                <AppIcon name={id} />
                <span className="capture-hub-source-meta"><strong>{sourceTitles[id]}</strong><small>{cleanDetail}</small></span>
                <span aria-hidden="true">›</span>
              </button>
            );
          })}
        </div>
        {(hasActiveCapture || emergencyStopped) && (
          <div className="capture-hub-controls">
            <CaptureControl connected={!!status?.core_ready && status.mode === 'local'} hasActiveCapture={hasActiveCapture} emergencyStopped={emergencyStopped} refreshRevision={settingsRevision} onChange={onRefreshCaptureStatus} />
            <GlobalControl connected={!!status?.core_ready && status.mode === 'local'} hasActiveCapture={hasActiveCapture} refreshRevision={settingsRevision} onChange={onRefreshCaptureStatus} />
          </div>
        )}
      </UiPopover>
      {policyBadge && (
        <button type="button" className="capture-hub-policy-pill" data-tone={policyBadge.tone} title={policyBadge.title} onClick={() => onOpenSettings('perception')}>
          <span className="capture-hub-policy-dot" aria-hidden="true" />
          <span>{policyBadge.text}</span>
        </button>
      )}
    </div>
  );
}
