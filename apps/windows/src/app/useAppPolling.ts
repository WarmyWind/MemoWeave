import { useCallback, useEffect, useState, type Dispatch, type SetStateAction } from 'react';
import {
  getPerceptionStatus,
  getRuntimeDistributionStatus,
  request,
  type AudioKnowledgeActivity,
  type AudioStatus,
  type PerceptionStatus,
  type RuntimeDistributionStatus,
  type Status,
} from '../bridge';
import { mergeAudioActivities } from '../features/audio/audioActivityHelpers';
import { subscribeStateChange } from '../lib/useEventSync';

export function useAppPolling({
  status,
  setStatus,
  memoryReady,
  captureHubOpen,
  settingsRevision,
  bumpSettingsRevision,
}: {
  status: Status | null;
  setStatus: Dispatch<SetStateAction<Status | null>>;
  memoryReady: boolean;
  captureHubOpen: boolean;
  settingsRevision: number;
  bumpSettingsRevision: () => void;
}) {
  const [audioStatus, setAudioStatus] = useState<AudioStatus | null>(null);
  const [recentAudioActivities, setRecentAudioActivities] = useState<AudioKnowledgeActivity[]>([]);
  const [perceptionStatus, setPerceptionStatus] = useState<PerceptionStatus | null>(null);
  const [runtimeStatus, setRuntimeStatus] = useState<RuntimeDistributionStatus | null>(null);
  const [slimBannerDismissed, setSlimBannerDismissed] = useState(false);
  const [proactiveBusy, setProactiveBusy] = useState(false);
  const [proactiveError, setProactiveError] = useState('');

  const applyAudioStatus = useCallback((next: AudioStatus) => {
    setAudioStatus(next);
    if (next.recent_activities?.length) {
      setRecentAudioActivities(prev => mergeAudioActivities(prev, next.recent_activities!, 12));
    }
  }, []);

  const recordAudioActivity = useCallback((act: AudioKnowledgeActivity) => {
    setRecentAudioActivities(prev => mergeAudioActivities(prev, [act], 12));
  }, []);

  const refreshAudioStatus = useCallback(() => {
    if (status?.mode !== 'local' || !status?.core_ready) return;
    void request({ kind: 'get_audio_capture_status' })
      .then(v => { if (v.kind === 'audio_capture_status') applyAudioStatus(v); })
      .catch(() => {});
  }, [status?.mode, status?.core_ready, applyAudioStatus]);

  const refreshRuntimeStatus = useCallback(async () => {
    if (status?.mode !== 'local' || !status?.core_ready) return;
    try {
      const next = await getRuntimeDistributionStatus();
      setRuntimeStatus(next);
    } catch {
      // non-fatal
    }
  }, [status?.mode, status?.core_ready]);

  const refreshStatus = useCallback(async () => {
    const v = await request({ kind: 'get_status' });
    if (v.kind === 'status') {
      setStatus(v.status);
      bumpSettingsRevision();
    }
    refreshAudioStatus();
    void refreshRuntimeStatus();
  }, [setStatus, bumpSettingsRevision, refreshAudioStatus, refreshRuntimeStatus]);

  const refreshCaptureStatus = useCallback(() => {
    setProactiveError('');
    void request({ kind: 'get_status' })
      .then(v => { if (v.kind === 'status') setStatus(v.status); })
      .catch(() => {});
    refreshAudioStatus();
  }, [setStatus, refreshAudioStatus]);

  useEffect(() => {
    if (status?.mode !== 'local' || !status?.core_ready) { setRuntimeStatus(null); return; }
    let active = true;
    const load = () => { void getRuntimeDistributionStatus().then(st => { if (active) setRuntimeStatus(st); }).catch(() => {}); };
    load();
    const unsub = subscribeStateChange(['data'], load);
    return () => { active = false; unsub(); };
  }, [status?.mode, status?.core_ready, settingsRevision]);

  useEffect(() => {
    if (status?.mode !== 'local' || !status?.core_ready) return;
    let active = true;
    const poll = () => { if (!document.hidden) void request({ kind: 'get_audio_capture_status' }).then(v => { if (active && v.kind === 'audio_capture_status') applyAudioStatus(v); }).catch(() => {}); };
    poll();
    const unsub = subscribeStateChange(['control', 'agent', 'data'], poll);
    const fastPoll = Boolean(
      audioStatus?.proactive_enabled ||
      audioStatus?.processing_stage === 'transcribing' ||
      audioStatus?.processing_stage === 'filing' ||
      audioStatus?.meeting_dual_track?.active ||
      captureHubOpen ||
      status.global_stopped ||
      status.sources.some(s => s.id === 'microphone' && s.state === 'ready'),
    );
    const timer = setInterval(poll, fastPoll ? 1500 : 8000);
    return () => { active = false; clearInterval(timer); unsub(); };
  }, [status?.mode, status?.core_ready, status?.global_stopped, audioStatus?.proactive_enabled, audioStatus?.processing_stage, captureHubOpen, settingsRevision, applyAudioStatus]);

  useEffect(() => {
    if (status?.mode !== 'local' || !status?.core_ready) { setPerceptionStatus(null); return; }
    let active = true;
    const poll = () => { if (!document.hidden) void getPerceptionStatus().then(st => { if (active) setPerceptionStatus(st); }).catch(() => {}); };
    poll();
    const unsub = subscribeStateChange(['control', 'agent'], poll);
    const timer = setInterval(poll, captureHubOpen ? 4000 : 15000);
    return () => { active = false; clearInterval(timer); unsub(); };
  }, [status?.mode, status?.core_ready, captureHubOpen, settingsRevision]);

  useEffect(() => {
    if (captureHubOpen) { setProactiveError(''); refreshCaptureStatus(); }
  }, [captureHubOpen, refreshCaptureStatus]);

  useEffect(() => {
    if (status?.mode !== 'local') return;
    const needsFastStatus = Boolean(captureHubOpen || status.global_stopped || status.sources.some(s => s.state === 'waiting_ack'));
    const needsNormalStatus = Boolean(status.sources.some(s => ['ready', 'failed', 'paused'].includes(s.state)));
    let active = true;
    const poll = () => { if (!document.hidden) void request({ kind: 'get_status' }).then(v => { if (active && v.kind === 'status') setStatus(v.status); }).catch(() => {}); };
    const unsub = subscribeStateChange(['control', 'agent', 'data'], poll);
    const timer = needsFastStatus || needsNormalStatus ? setInterval(poll, needsFastStatus ? 1500 : 4000) : undefined;
    return () => { active = false; if (timer) clearInterval(timer); unsub(); };
  }, [status?.mode, status?.global_stopped, captureHubOpen, status?.sources.map(s => s.state).join(','), setStatus]);

  async function toggleProactiveFromHub(enabled: boolean) {
    if (proactiveBusy || !status?.core_ready || status.mode !== 'local') return;
    if (enabled && !memoryReady) { setProactiveError('需先开启本机工作记忆，才能启用主动感知收音。'); return; }
    setProactiveBusy(true); setProactiveError('');
    try {
      const memory = await request({ kind: 'get_memory_settings' });
      if (memory.kind !== 'memory_settings') throw Error('当前音频权限尚未核对。');
      let v;
      try {
        v = await request({ kind: 'set_proactive_audio', enabled, preferred_label: audioStatus?.preferred_microphone ?? null, expected_policy: memory.settings.policy_revision });
      } catch (firstError) {
        const code = (firstError as { code?: string }).code ?? '';
        const msg = (firstError as Error).message ?? '';
        if (code !== 'settings_changed' && code !== 'policy_changed' && code !== 'stale_policy' && !msg.includes('授权版本已变化')) throw firstError;
        const freshMemory = await request({ kind: 'get_memory_settings' });
        if (freshMemory.kind !== 'memory_settings') throw firstError;
        v = await request({ kind: 'set_proactive_audio', enabled, preferred_label: audioStatus?.preferred_microphone ?? null, expected_policy: freshMemory.settings.policy_revision });
      }
      if (v.kind !== 'audio_capture_status') throw Error('主动感知回执无法核对。');
      applyAudioStatus(v);
      void refreshStatus();
    } catch (e) {
      setProactiveError((e as Error).message);
    } finally {
      setProactiveBusy(false);
    }
  }

  return {
    audioStatus, recentAudioActivities, recordAudioActivity, perceptionStatus, setPerceptionStatus, runtimeStatus, slimBannerDismissed,
    dismissSlimBanner: () => setSlimBannerDismissed(true),
    proactiveBusy, proactiveError, refreshStatus, refreshCaptureStatus, refreshRuntimeStatus, toggleProactiveFromHub,
  };
}
