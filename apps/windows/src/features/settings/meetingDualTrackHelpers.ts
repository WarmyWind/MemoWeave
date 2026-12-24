import type { MeetingDualTrackStatus } from '../../bridge';

export const DEFAULT_MEETING_APPS: readonly string[] = [
  'wemeetapp.exe',
  'feishu.exe',
  'lark.exe',
  'ms-teams.exe',
  'teams.exe',
  'zoom.exe',
  'dingtalk.exe',
];

export const MEETING_APP_FRIENDLY_NAMES: Readonly<Record<string, string>> = {
  'wemeetapp.exe': '腾讯会议',
  'feishu.exe': '飞书',
  'lark.exe': 'Lark',
  'ms-teams.exe': 'Teams',
  'teams.exe': 'Teams',
  'zoom.exe': 'Zoom',
  'dingtalk.exe': '钉钉',
  'wxwork.exe': '企业微信',
  'webex.exe': 'Webex',
  'ciscowebexstart.exe': 'Webex',
  'skype.exe': 'Skype',
  'discord.exe': 'Discord',
  'slack.exe': 'Slack',
};

export interface MeetingAppChip {
  exe: string;
  label: string;
  friendlyName: string | null;
}

export function normalizeMeetingAppInput(raw: string): string | null {
  const leaf = raw.trim().replace(/\\/g, '/').split('/').pop()?.trim().toLowerCase() ?? '';
  if (!leaf || leaf.length > 64 || /\s/.test(leaf) || /[\u0000-\u001f]/.test(leaf)) return null;
  if (!/^[a-z0-9._-]+$/.test(leaf)) return null;
  const normalized = leaf.endsWith('.exe') ? leaf : `${leaf}.exe`;
  if (normalized === '.exe' || normalized.startsWith('.') || normalized.length > 64) return null;
  return normalized;
}

export function formatMeetingAppChip(exe: string): MeetingAppChip {
  const norm = exe.trim().replace(/\\/g, '/').split('/').pop()?.trim().toLowerCase() ?? exe.trim().toLowerCase();
  const friendlyName = MEETING_APP_FRIENDLY_NAMES[norm] ?? null;
  return {
    exe: norm,
    friendlyName,
    label: friendlyName ? `${friendlyName} (${norm})` : norm,
  };
}

export interface MeetingDualTrackDisplay {
  tone: 'positive' | 'warning' | 'muted';
  headline: string;
  showLocalPill: boolean;
  showRemotePill: boolean;
  fallbackReason: string | null;
}

export function describeMeetingDualTrackStatus(
  status: MeetingDualTrackStatus | null | undefined,
  enabledFallback: boolean,
): MeetingDualTrackDisplay {
  const enabled = status ? status.enabled : enabledFallback;
  if (!enabled) {
    return { tone: 'muted', headline: '已关闭', showLocalPill: false, showRemotePill: false, fallbackReason: null };
  }
  if (status?.active) {
    const app = status.meeting_app?.trim() || '会议应用';
    if (status.local_track_active && status.remote_track_active) {
      return {
        tone: 'positive',
        headline: `会议双轨采集中 · ${app}`,
        showLocalPill: true,
        showRemotePill: true,
        fallbackReason: null,
      };
    }
    return {
      tone: 'warning',
      headline: `会议单轨降级 · ${app}`,
      showLocalPill: status.local_track_active,
      showRemotePill: status.remote_track_active,
      fallbackReason: status.fallback_reason?.trim() || '当前无可用外放回环音轨，已降级为单轨麦克风',
    };
  }
  return {
    tone: 'muted',
    headline: '待机 · 等待会议窗口触发',
    showLocalPill: false,
    showRemotePill: false,
    fallbackReason: null,
  };
}
