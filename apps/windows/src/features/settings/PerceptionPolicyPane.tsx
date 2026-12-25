import { Archive, Eye, EyeOff, Images, Pause, Play, RefreshCw, Save, Sparkles } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  clearPerceptionSnooze,
  getPerceptionPolicy,
  getPerceptionStatus,
  getWindowWatchPresets,
  kbListGraph,
  runAutoArchiveNow,
  savePerceptionPolicy,
  snoozePerceptionToday,
  type PerceptionPolicy,
  type PerceptionStatus,
  type WindowWatchPreset,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import { HotwordSettingsSection } from './HotwordSettingsSection';
import { PerceptionScheduleCard } from './PerceptionScheduleCard';
import { WindowWatchlistCard, type ProjectOption } from './WindowWatchlistCard';
import { channelNextTransitionMs, formatHm, isRevisionConflict, stateLabel, stateTone } from './perceptionHelpers';
import './perception.css';

function policyDigest(p: PerceptionPolicy | null): string {
  if (!p) return '';
  const { revision: _r, updated_at_ms: _u, hotwords_revision: _hr, hotwords_updated_at_ms: _hu, ...rest } = p;
  return JSON.stringify({ ...rest, allow_visual_chat_context: Boolean(rest.allow_visual_chat_context) });
}

export function PerceptionPolicyPane({
  connected,
  memoryReady,
  refreshRevision = 0,
  onChanged,
  onOpenModel,
}: {
  connected: boolean;
  memoryReady: boolean;
  refreshRevision?: number;
  onChanged: () => Promise<void>;
  onOpenModel?: () => void;
}) {
  const [saved, setSaved] = useState<PerceptionPolicy | null>(null);
  const [draft, setDraft] = useState<PerceptionPolicy | null>(null);
  const [status, setStatus] = useState<PerceptionStatus | null>(null);
  const [presets, setPresets] = useState<WindowWatchPreset[]>([]);
  const [projects, setProjects] = useState<ProjectOption[]>([]);
  const [saving, setSaving] = useState(false);
  const [snoozing, setSnoozing] = useState(false);
  const [archiving, setArchiving] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const dirtyRef = useRef(false);

  const dirty = useMemo(() => policyDigest(draft) !== policyDigest(saved), [draft, saved]);
  dirtyRef.current = dirty;

  const loadStatus = useCallback(async () => {
    if (!connected) return;
    try {
      const st = await getPerceptionStatus();
      if (alive.current) setStatus(st);
    } catch {
      // non-fatal poll failure
    }
  }, [connected]);

  const loadPolicy = useCallback(async (forceDraft = false) => {
    if (!connected) return;
    try {
      const p = await getPerceptionPolicy();
      if (!alive.current) return;
      setSaved(p);
      setDraft(prev => (forceDraft || !prev || !dirtyRef.current ? p : prev));
      setError('');
    } catch (e) {
      if (alive.current) setError((e as Error).message || '无法读取主动感知策略。');
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) return () => { alive.current = false; };
    void Promise.all([
      loadPolicy(true),
      loadStatus(),
      getWindowWatchPresets().then(list => alive.current && setPresets(list)).catch(() => {}),
    ]);
    const unsub = subscribeStateChange(['control', 'agent'], () => {
      void loadStatus();
      if (!dirtyRef.current) void loadPolicy(false);
    });
    const timer = setInterval(() => {
      if (!document.hidden) void loadStatus();
    }, 5000);
    return () => {
      alive.current = false;
      clearInterval(timer);
      unsub();
    };
  }, [connected, refreshRevision, loadPolicy, loadStatus]);

  useEffect(() => {
    if (!connected || !memoryReady) {
      setProjects([]);
      return;
    }
    let active = true;
    void kbListGraph({ kinds: ['project'], archive_mode: 'active' })
      .then(snap => {
        if (!active) return;
        const opts = snap.nodes
          .filter(n => n.kind === 'project' && !n.archived && n.label)
          .map(n => ({ id: n.id, label: n.label }));
        setProjects(opts);
      })
      .catch(() => {});
    return () => { active = false; };
  }, [connected, memoryReady, refreshRevision]);

  function patchDraft(patch: Partial<PerceptionPolicy>) {
    setDraft(prev => (prev ? { ...prev, ...patch } : prev));
    setError('');
  }

  const handlePolicySynced = useCallback((updated: PerceptionPolicy) => {
    setSaved(updated);
    setDraft(prev => {
      if (!prev || !dirtyRef.current) return updated;
      return {
        ...prev,
        revision: updated.revision,
        hotwords: updated.hotwords,
        hotwords_revision: updated.hotwords_revision,
        hotwords_updated_at_ms: updated.hotwords_updated_at_ms,
      };
    });
    void onChanged();
  }, [onChanged]);

  async function handleSave() {
    if (!draft || !saved || saving) return;
    for (const s of draft.schedules) {
      if (!s.label.trim()) {
        setError('请为所有时间段规则填写名称。');
        return;
      }
      if (!s.days_of_week.length) {
        setError(`时段「${s.label}」至少需要选择一个星期。`);
        return;
      }
    }
    for (const w of draft.watchlist) {
      if (!w.label.trim()) {
        setError('请为所有窗口监控规则填写名称。');
        return;
      }
    }
    const clampedDays = Math.max(1, Math.min(3650, Math.round(draft.auto_archive_after_days || 30)));
    const payload: PerceptionPolicy = {
      ...draft,
      allow_visual_chat_context: Boolean(draft.allow_visual_chat_context),
      auto_archive_after_days: clampedDays,
      schedules: draft.schedules.map(s => ({ ...s, label: s.label.trim() })),
      watchlist: draft.watchlist.map(w => ({ ...w, label: w.label.trim() })),
    };
    setSaving(true);
    setError('');
    try {
      const updated = await savePerceptionPolicy(payload, saved.revision);
      if (!alive.current) return;
      setSaved(updated);
      setDraft(updated);
      toast.success('主动感知策略已保存');
      await Promise.all([loadStatus(), onChanged()]);
    } catch (e) {
      if (!alive.current) return;
      if (isRevisionConflict(e)) {
        const msg = '感知策略已在别处更新，已自动刷新最新配置，请核对后再保存。';
        setError(msg);
        toast.warning(msg);
        await loadPolicy(true);
        await loadStatus();
      } else {
        const msg = (e as Error).message || '保存感知策略失败。';
        setError(msg);
        toast.error(msg);
      }
    } finally {
      if (alive.current) setSaving(false);
    }
  }

  async function handleSnoozeToggle(snooze: boolean) {
    if (!connected || snoozing) return;
    setSnoozing(true);
    setError('');
    try {
      const updated = snooze ? await snoozePerceptionToday() : await clearPerceptionSnooze();
      if (!alive.current) return;
      setSaved(updated);
      setDraft(prev => (prev && dirtyRef.current ? { ...prev, revision: updated.revision, snooze_until_ms: updated.snooze_until_ms } : updated));
      toast.success(snooze ? '今天的主动感知已暂停至明天' : '已恢复主动感知');
      await Promise.all([loadStatus(), onChanged()]);
    } catch (e) {
      if (alive.current) {
        const msg = (e as Error).message || (snooze ? '暂停今日感知失败。' : '恢复感知失败。');
        setError(msg);
        toast.error(msg);
      }
    } finally {
      if (alive.current) setSnoozing(false);
    }
  }

  async function handleRunArchive() {
    if (!connected || archiving) return;
    setArchiving(true);
    setError('');
    try {
      const res = await runAutoArchiveNow();
      if (!alive.current) return;
      if (res.archived_count > 0) {
        toast.success(`已自动归档 ${res.archived_count} 条超过 ${res.cutoff_days} 天的旧记录（归档桶：${res.archive_bucket}）`);
      } else {
        toast(`暂无超过 ${res.cutoff_days} 天需要归档的旧记录`);
      }
      await onChanged();
    } catch (e) {
      if (alive.current) {
        const msg = (e as Error).message || '执行自动归档失败。';
        setError(msg);
        toast.error(msg);
      }
    } finally {
      if (alive.current) setArchiving(false);
    }
  }

  const isSnoozed = Boolean(
    status?.audio_state === 'snoozed' ||
    status?.screen_state === 'snoozed' ||
    (saved?.snooze_until_ms && saved.snooze_until_ms > Date.now()),
  );
  const visionReady = Boolean(status?.vision_ready);
  const locked = !connected || !draft || saving;
  const fgLabel = status?.foreground_process
    ? `${status.foreground_process}${status.foreground_title ? ` · ${status.foreground_title}` : ''}`
    : '';

  return (
    <section className="perception-settings" aria-labelledby="perception-policy-title">
      <div className="settings-card-head">
        <div>
          <h2 id="perception-policy-title">主动感知时段与窗口规则</h2>
          <p>统一控制音频与工作窗口的自动启停时段、应用白名单、多模态识图、热词与自动归档。</p>
        </div>
        <div className="pcp-head-actions">
          <span className="settings-pill" data-tone={visionReady ? 'positive' : undefined}>
            {visionReady ? <Eye size={12} aria-hidden="true" /> : <EyeOff size={12} aria-hidden="true" />}
            {visionReady ? '多模态识图就绪' : '仅保留文字提取'}
          </span>
          <button
            type="button"
            className="btn-ghost btn-refresh-icon"
            aria-label="刷新感知策略状态"
            title="刷新感知策略状态"
            disabled={!connected || saving}
            onClick={() => void Promise.all([loadPolicy(false), loadStatus()])}
          >
            <RefreshCw size={14} aria-hidden="true" />
          </button>
        </div>
      </div>

      {status && (
        <div className={`pcp-live-banner${isSnoozed ? ' is-snoozed' : ''}`} role="status">
          <div className="pcp-live-grid">
            <div className="pcp-live-item" data-channel="audio" data-state={status.audio_state}>
              <span className="pcp-live-k">音频感知</span>
              <span className="settings-pill" data-tone={stateTone(status.audio_state)}>
                {stateLabel('audio', status.audio_state, channelNextTransitionMs(status, 'audio'))}
              </span>
            </div>
            <div className="pcp-live-item" data-channel="screen" data-state={status.screen_state}>
              <span className="pcp-live-k">窗口感知</span>
              <span className="settings-pill" data-tone={stateTone(status.screen_state)}>
                {stateLabel('screen', status.screen_state, channelNextTransitionMs(status, 'screen'))}
              </span>
            </div>
            {status.meeting_dual_track?.active && (
              <div className="pcp-live-item" data-channel="meeting_dual_track">
                <span className="pcp-live-k">会议双轨</span>
                <span
                  className="settings-pill"
                  data-tone={status.meeting_dual_track.local_track_active && status.meeting_dual_track.remote_track_active ? 'positive' : 'warning'}
                >
                  {status.meeting_dual_track.local_track_active && status.meeting_dual_track.remote_track_active
                    ? `双轨采集中 · ${status.meeting_dual_track.meeting_app || '会议应用'}`
                    : `单轨降级 · ${status.meeting_dual_track.meeting_app || '会议应用'}`}
                </span>
              </div>
            )}
          </div>
          <div className="pcp-live-meta">
            {(() => {
              const aLbl = status.audio_active_schedule_label;
              const sLbl = status.screen_active_schedule_label;
              if (aLbl && sLbl && aLbl !== sLbl) {
                return <><span>音频时段：{aLbl}</span><span>窗口时段：{sLbl}</span></>;
              }
              const single = aLbl || sLbl || status.active_schedule_label;
              return single ? <span>当前时段：{single}</span> : null;
            })()}
            {status.matched_window_rule_label && <span>命中规则：{status.matched_window_rule_label}</span>}
            {fgLabel && <span className="pcp-live-fg" title={fgLabel}>前台窗口：{fgLabel}</span>}
            {isSnoozed && status.snooze_until_ms && (
              <span>暂停至次日 {formatHm(status.snooze_until_ms)}</span>
            )}
          </div>
          <div className="pcp-live-actions">
            {isSnoozed ? (
              <button
                type="button"
                className="btn-primary pcp-snooze-btn"
                disabled={!connected || snoozing}
                onClick={() => void handleSnoozeToggle(false)}
              >
                <Play size={13} aria-hidden="true" />恢复感知
              </button>
            ) : (
              <button
                type="button"
                className="btn-secondary pcp-snooze-btn"
                disabled={!connected || snoozing}
                onClick={() => void handleSnoozeToggle(true)}
              >
                <Pause size={13} aria-hidden="true" />今天暂停至明天
              </button>
            )}
          </div>
        </div>
      )}

      {draft && (
        <>
          <PerceptionScheduleCard
            enabled={draft.schedule_enabled}
            rules={draft.schedules}
            disabled={locked}
            onToggleEnabled={v => patchDraft({ schedule_enabled: v })}
            onChangeRules={schedules => patchDraft({ schedules })}
          />

          <WindowWatchlistCard
            enabled={draft.watchlist_enabled}
            mode={draft.watchlist_mode}
            rules={draft.watchlist}
            presets={presets}
            projects={projects}
            deniedProcesses={draft.denied_process_names}
            deniedTitles={draft.denied_title_keywords}
            disabled={locked}
            onToggleEnabled={v => patchDraft({ watchlist_enabled: v })}
            onChangeMode={watchlist_mode => patchDraft({ watchlist_mode })}
            onChangeRules={watchlist => patchDraft({ watchlist })}
            onChangeDeniedProcesses={denied_process_names => patchDraft({ denied_process_names })}
            onChangeDeniedTitles={denied_title_keywords => patchDraft({ denied_title_keywords })}
          />

          <div className="settings-group-card pcp-card">
            <div className="setting-row-block">
              <div>
                <strong className="pcp-card-title">
                  <Sparkles size={14} aria-hidden="true" />
                  启用窗口图片多模态识别
                </strong>
                <small>
                  {visionReady
                    ? '窗口画面出现显著变化时，自动调用当前支持识图的模型生成简明画面摘要。'
                    : '需在模型设置选择支持识图的模型，如 glm-5.4 / gemini-4-neon。未就绪时仍会自动提取窗口中的可见文字。'}
                </small>
              </div>
              <div className="setting-row-right">
                {!visionReady && onOpenModel && (
                  <button type="button" className="proactive-gate-cta" onClick={onOpenModel}>
                    前往模型设置 →
                  </button>
                )}
                <UiSwitch
                  checked={draft.image_vision_enabled}
                  disabled={locked}
                  ariaLabel="启用窗口图片多模态识别"
                  onCheckedChange={v => patchDraft({ image_vision_enabled: v })}
                />
              </div>
            </div>

            <div className="setting-row-block">
              <div>
                <strong className="pcp-card-title">
                  <Images size={14} aria-hidden="true" />
                  允许对话读取相关截图与图片原件（视觉问答）
                </strong>
                <small>
                  默认仅发送文字摘要；开启后允许支持视觉的模型查看最多 3 张相关截图/图片以直接解答图表与幻灯片问题，回答结束后自动清理临时文件
                </small>
              </div>
              <div className="setting-row-right">
                <span className="settings-pill" data-tone={draft.allow_visual_chat_context ? 'positive' : undefined}>
                  {draft.allow_visual_chat_context ? '视觉原件已开启' : '仅发送文字摘要'}
                </span>
                <UiSwitch
                  checked={Boolean(draft.allow_visual_chat_context)}
                  disabled={locked}
                  ariaLabel="允许对话读取相关截图与图片原件（视觉问答）"
                  onCheckedChange={v => patchDraft({ allow_visual_chat_context: v })}
                />
              </div>
            </div>

            <HotwordSettingsSection
              draft={draft}
              connected={connected}
              memoryReady={memoryReady}
              refreshRevision={refreshRevision}
              disabled={locked}
              onPatch={patchDraft}
              onPolicySynced={handlePolicySynced}
            />

            <div className="setting-row-block">
              <div>
                <strong className="pcp-card-title">
                  <Archive size={14} aria-hidden="true" />
                  自动归档旧记录
                </strong>
                <small>按天自动将较早的时间线记录移入「自动归档」，原有内容与检索关系完整保留，随时可恢复。</small>
              </div>
              <UiSwitch
                checked={draft.auto_archive_enabled}
                disabled={locked}
                ariaLabel="自动归档旧记录"
                onCheckedChange={v => patchDraft({ auto_archive_enabled: v })}
              />
            </div>

            <div className="setting-row-block pcp-archive-row">
              <div className="settings-inline-input">
                <label className="pcp-days-label">
                  <span>超过</span>
                  <input
                    type="number"
                    min={1}
                    max={3650}
                    step={1}
                    aria-label="超过多少天自动归档"
                    disabled={locked}
                    value={draft.auto_archive_after_days}
                    onChange={e => {
                      const n = Number(e.target.value);
                      patchDraft({ auto_archive_after_days: Number.isFinite(n) ? Math.max(1, Math.min(3650, n)) : 30 });
                    }}
                  />
                  <span>天自动归档</span>
                </label>
              </div>
              <button
                type="button"
                className="btn-secondary pcp-add-btn"
                disabled={!connected || archiving || saving}
                onClick={() => void handleRunArchive()}
              >
                <Archive size={13} aria-hidden="true" />
                {archiving ? '正在归档…' : '立即执行自动归档'}
              </button>
            </div>
          </div>

          <div className={`pcp-save-bar${dirty ? ' is-dirty' : ''}`}>
            <span className="pcp-save-hint">
              {saving ? '正在保存感知策略…' : dirty ? '有未保存的策略更改' : `已保存（版本 #${saved?.revision ?? 0}）`}
            </span>
            <div className="pcp-save-actions">
              {dirty && (
                <button
                  type="button"
                  className="btn-ghost"
                  disabled={saving}
                  onClick={() => { setDraft(saved); setError(''); }}
                >
                  还原
                </button>
              )}
              <button
                type="button"
                className="btn-primary pcp-save-btn"
                disabled={!dirty || locked}
                onClick={() => void handleSave()}
              >
                <Save size={13} aria-hidden="true" />
                {saving ? '保存中…' : '保存感知策略'}
              </button>
            </div>
          </div>
        </>
      )}

      {error && (
        <div style={{ marginTop: 10 }}>
          <InlineAlert message={error} onDismiss={() => setError('')} />
        </div>
      )}
    </section>
  );
}
