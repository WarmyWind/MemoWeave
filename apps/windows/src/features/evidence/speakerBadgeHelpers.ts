import type { DetailSource, DetailUnit } from '../../bridge';

const AUDIO_SOURCE_KINDS = new Set([
  'microphone',
  'system_audio',
  'imported_audio',
  'audio',
  'voice',
  'phone_audio',
  'audio_recording',
]);

export function isAudioSourceKind(kind: string): boolean {
  return AUDIO_SOURCE_KINDS.has(kind);
}

export interface SourceTrackPill {
  text: string;
  tone: 'local' | 'remote';
}

export function formatSourceTrackPill(
  source: Pick<DetailSource, 'track_role' | 'meeting_app'>,
): SourceTrackPill | null {
  const role = source.track_role;
  const app = source.meeting_app?.trim() || '';
  if (!role && !app) return null;
  if (role === 'local') {
    return {
      tone: 'local',
      text: app ? `会议双轨 · 我方 · ${app}` : '会议双轨 · 我方',
    };
  }
  if (role === 'remote') {
    return {
      tone: 'remote',
      text: app ? `会议双轨 · 远端 · ${app}` : '会议双轨 · 远端',
    };
  }
  return { tone: 'remote', text: `会议 · ${app}` };
}

export interface UnitSpeakerBadge {
  text: string;
  tone: 'claimed' | 'track' | 'cluster' | 'unknown';
  claimed: boolean;
  label: string;
}

export function resolveUnitSpeakerBadge(
  unit: Pick<
    DetailUnit,
    'speaker' | 'speaker_label' | 'speaker_cluster_id' | 'speaker_claimed' | 'identity_status' | 'track_role'
  >,
  sourceTrackRole?: 'local' | 'remote',
): UnitSpeakerBadge {
  const rawLabel = (unit.speaker_label?.trim() || unit.speaker?.name?.trim() || '').trim();
  const isClaimed = Boolean(unit.speaker_claimed || unit.identity_status === 'user_confirmed');
  const isAutoMatched = !isClaimed && unit.identity_status === 'auto_matched';
  const role = unit.track_role ?? sourceTrackRole;

  if (isClaimed && rawLabel) {
    return { text: `${rawLabel} · 已认领`, tone: 'claimed', claimed: true, label: rawLabel };
  }
  if (isAutoMatched && rawLabel) {
    return { text: `${rawLabel} · 声纹匹配`, tone: 'track', claimed: false, label: rawLabel };
  }
  if (rawLabel === '我方' || rawLabel.startsWith('远端')) {
    return { text: rawLabel, tone: 'track', claimed: false, label: rawLabel };
  }
  if (rawLabel) {
    return { text: rawLabel, tone: 'cluster', claimed: false, label: rawLabel };
  }
  if (role === 'local') {
    return { text: '我方', tone: 'track', claimed: false, label: '我方' };
  }
  if (role === 'remote') {
    return { text: '远端', tone: 'track', claimed: false, label: '远端' };
  }
  return {
    text: unit.identity_status === 'needs_review' ? '说话人待核对' : '说话人未知',
    tone: 'unknown',
    claimed: false,
    label: '',
  };
}
