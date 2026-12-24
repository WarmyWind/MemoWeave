import { Headphones, Mic, Radio, ShieldCheck } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  getPerceptionPolicy,
  savePerceptionPolicy,
  type MeetingDualTrackStatus,
  type PerceptionPolicy,
} from '../../bridge';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import { MeetingAppsChips } from './MeetingAppsChips';
import { formatEchoSuppressionBadge } from './ergonomicsHelpers';
import {
  DEFAULT_MEETING_APPS,
  describeMeetingDualTrackStatus,
  formatMeetingAppChip,
} from './meetingDualTrackHelpers';
import { isRevisionConflict } from './perceptionHelpers';
import './perception.css';

export function MeetingDualTrackCard({
  connected,
  meetingStatus,
  refreshRevision = 0,
  onChanged,
}: {
  connected: boolean;
  meetingStatus?: MeetingDualTrackStatus | null;
  refreshRevision?: number;
  onChanged: () => Promise<void>;
}) {
  const [policy, setPolicy] = useState<PerceptionPolicy | null>(null);
  const [saving, setSaving] = useState(false);
  const alive = useRef(true);

  const load = useCallback(async () => {
    if (!connected) return;
    try {
      const p = await getPerceptionPolicy();
      if (alive.current) setPolicy(p);
    } catch {
      // non-fatal
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    void load();
    if (!connected) return () => { alive.current = false; };
    const unsub = subscribeStateChange(['control', 'agent'], () => void load());
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, load]);

  async function persist(mutate: (cur: PerceptionPolicy) => PerceptionPolicy, okMsg: string) {
    if (!connected || saving) return;
    setSaving(true);
    try {
      const base = policy ?? await getPerceptionPolicy();
      let updated: PerceptionPolicy;
      try {
        updated = await savePerceptionPolicy(mutate(base), base.revision);
      } catch (e) {
        if (!isRevisionConflict(e)) throw e;
        const fresh = await getPerceptionPolicy();
        updated = await savePerceptionPolicy(mutate(fresh), fresh.revision);
      }
      if (!alive.current) return;
      setPolicy(updated);
      toast.success(okMsg);
      await onChanged();
    } catch (e) {
      if (alive.current) toast.error((e as Error).message || '更新会议双轨设置失败。');
    } finally {
      if (alive.current) setSaving(false);
    }
  }

  const enabled = policy?.auto_meeting_dual_track ?? meetingStatus?.enabled ?? true;
  const apps = policy?.meeting_apps ?? [...DEFAULT_MEETING_APPS];
  const display = describeMeetingDualTrackStatus(meetingStatus, enabled);
  const echoBadge = formatEchoSuppressionBadge(meetingStatus?.echo_suppressed_count);
  const locked = !connected || saving;

  return (
    <div className="meeting-dual-track-card" data-dual-track-tone={display.tone}>
      <div className="mdt-head-eyebrow">
        <Headphones size={13} aria-hidden="true" />
        <span>会议双轨自动感知</span>
      </div>
      <div className="setting-row-block mdt-toggle-row">
        <div>
          <strong>自动开启会议双轨收音</strong>
          <small>
            检测到腾讯会议、飞书、Teams、Zoom 等会议应用时，自动并行采集本地麦克风（我方）与会议回环音轨（远端），无外放设备时自动降级为单轨麦克风
          </small>
        </div>
        <UiSwitch
          checked={enabled}
          disabled={locked}
          ariaLabel="自动开启会议双轨收音"
          onCheckedChange={v => void persist(
            cur => ({ ...cur, auto_meeting_dual_track: v }),
            v ? '已开启会议双轨自动收音' : '已关闭会议双轨自动收音',
          )}
        />
      </div>
      <div className="mdt-status-strip" role="status">
        <span className="settings-pill mdt-status-pill" data-tone={display.tone === 'muted' ? undefined : display.tone}>
          <span className="mdt-status-dot" aria-hidden="true" />
          {display.headline}
        </span>
        {display.showLocalPill && (
          <span className="mdt-track-pill" data-track="local"><Mic size={11} aria-hidden="true" />我方麦克风</span>
        )}
        {display.showRemotePill && (
          <span className="mdt-track-pill" data-track="remote"><Radio size={11} aria-hidden="true" />远端回环</span>
        )}
        {enabled && (
          <span className="mdt-echo-pill" data-active={echoBadge.hasSuppressed ? 'true' : undefined}>
            <ShieldCheck size={11} aria-hidden="true" />
            {echoBadge.text}
          </span>
        )}
        {display.fallbackReason && <span className="mdt-fallback-reason">{display.fallbackReason}</span>}
      </div>
      <MeetingAppsChips
        apps={apps}
        disabled={locked}
        onAdd={exe => void persist(
          cur => ({ ...cur, meeting_apps: [...(cur.meeting_apps ?? DEFAULT_MEETING_APPS), exe] }),
          `已添加会议应用：${formatMeetingAppChip(exe).label}`,
        )}
        onRemove={exe => void persist(
          cur => ({
            ...cur,
            meeting_apps: (cur.meeting_apps ?? DEFAULT_MEETING_APPS).filter(a => a.toLowerCase() !== exe),
          }),
          `已移除会议应用：${formatMeetingAppChip(exe).label}`,
        )}
      />
    </div>
  );
}
