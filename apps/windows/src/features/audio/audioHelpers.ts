import type {
  AudioLiveLevel,
  AudioSensitivityPreset,
  MicSelfCheckVerdict,
  VoiceBookmarkCategory,
} from '../../bridge';

export const AUDIO_SENSITIVITY_PRESETS: ReadonlyArray<{
  id: AudioSensitivityPreset;
  label: string;
  description: string;
}> = [
  {
    id: 'quiet_study',
    label: '安静书房',
    description: '高灵敏度人声触发，轻声细语与低音量讨论也能清晰收录。',
  },
  {
    id: 'balanced',
    label: '日常办公（默认）',
    description: '自适应环境底噪与人声门控平衡，适合大多数会议室与办公桌。',
  },
  {
    id: 'noisy_office',
    label: '嘈杂环境',
    description: '提高信噪比门控与持续时长阈值，有效过滤键盘敲击与开放区背景杂音。',
  },
] as const;

export const VOICE_BOOKMARK_CATEGORIES: ReadonlyArray<{
  id: VoiceBookmarkCategory;
  label: string;
  chipLabel: string;
}> = [
  { id: 'highlight', label: '重点', chipLabel: '★ 重点' },
  { id: 'decision', label: '决策', chipLabel: '决策' },
  { id: 'action', label: '待办', chipLabel: '待办' },
  { id: 'question', label: '疑问', chipLabel: '疑问' },
] as const;

export const MIC_SELF_CHECK_VERDICT_META: Record<
  MicSelfCheckVerdict,
  { label: string; tone: 'positive' | 'warning' }
> = {
  healthy: { label: '收音正常', tone: 'positive' },
  too_quiet: { label: '音量偏小', tone: 'warning' },
  muted_or_silent: { label: '未检测到声音', tone: 'warning' },
  clipping: { label: '音量偏高', tone: 'warning' },
  no_device: { label: '未检测到声音', tone: 'warning' },
};

export function formatDbValue(db: number): string {
  if (!Number.isFinite(db) || db <= -90) return '-96 dB';
  return `${Math.round(db)} dB`;
}

export function formatOffsetMmSs(offsetMs: number): string {
  const totalSec = Math.max(0, Math.floor((offsetMs || 0) / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

export function resolveAudioMeterStatus(level: AudioLiveLevel | null, active: boolean): {
  label: string;
  tone: 'idle' | 'listening' | 'speech' | 'clipping';
} {
  if (!active || !level?.active) {
    return { label: '未监听', tone: 'idle' };
  }
  if (level.clipping) {
    return { label: '音量偏高', tone: 'clipping' };
  }
  if (level.vad_active) {
    return { label: '检测到人声', tone: 'speech' };
  }
  return { label: '静默监听', tone: 'listening' };
}

/**
 * Generates 12 balanced bar heights (percentage 12..100) for the live audio waveform meter.
 */
export function computeWaveformBarHeights(
  level: AudioLiveLevel | null,
  active: boolean,
  phase = 0,
): number[] {
  const count = 12;
  if (!active || !level?.active) {
    return Array.from({ length: count }, () => 14);
  }
  // Map dBFS (-68 .. -4) into normalized energy 0..1
  const dbNorm = Math.max(0, Math.min(1, (level.db_fs + 66) / 60));
  const rmsBoost = Math.max(0, Math.min(1, level.rms * 6.5));
  const energy = Math.max(dbNorm, rmsBoost);
  const center = (count - 1) / 2;

  return Array.from({ length: count }, (_, idx) => {
    const dist = Math.abs(idx - center) / center;
    const envelope = 1 - dist * 0.45;
    const wave = 0.72 + 0.28 * Math.sin(phase * 0.9 + idx * 0.85);
    const baseline = level.vad_active ? 22 : 14;
    const dynamic = energy * envelope * wave * (level.clipping ? 92 : 84);
    return Math.round(Math.max(12, Math.min(100, baseline + dynamic)));
  });
}

export function bookmarkCategoryLabel(category: VoiceBookmarkCategory | string): string {
  return VOICE_BOOKMARK_CATEGORIES.find(c => c.id === category)?.label ?? '重点';
}
