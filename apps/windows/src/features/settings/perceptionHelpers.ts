import type {
  PerceptionAudioState,
  PerceptionScheduleRule,
  PerceptionScreenState,
  PerceptionStatus,
  WindowWatchPreset,
  WindowWatchRule,
} from '../../bridge';

export const WEEKDAYS = [
  { day: 1, short: '一', label: '周一' },
  { day: 2, short: '二', label: '周二' },
  { day: 3, short: '三', label: '周三' },
  { day: 4, short: '四', label: '周四' },
  { day: 5, short: '五', label: '周五' },
  { day: 6, short: '六', label: '周六' },
  { day: 7, short: '日', label: '周日' },
] as const;

export const SCHEDULE_PRESETS: Array<{
  key: string;
  title: string;
  rule: Omit<PerceptionScheduleRule, 'id'>;
}> = [
  {
    key: 'workday',
    title: '工作日 09:00–18:00',
    rule: {
      label: '工作日',
      enabled: true,
      days_of_week: [1, 2, 3, 4, 5],
      start_hm: '09:00',
      end_hm: '18:00',
      scope: 'both',
    },
  },
  {
    key: 'allday',
    title: '全天 08:00–22:00',
    rule: {
      label: '全天工作',
      enabled: true,
      days_of_week: [1, 2, 3, 4, 5, 6, 7],
      start_hm: '08:00',
      end_hm: '22:00',
      scope: 'both',
    },
  },
  {
    key: 'night',
    title: '夜间 22:00–02:00（跨午夜）',
    rule: {
      label: '夜间专注',
      enabled: true,
      days_of_week: [1, 2, 3, 4, 5, 6, 7],
      start_hm: '22:00',
      end_hm: '02:00',
      scope: 'both',
    },
  },
];

export const BUILTIN_DENY_NOTE = '织记自身、密码管理器、无痕/InPrivate、网银/支付、锁屏';

let seq = 0;
export function makeLocalId(prefix: string): string {
  seq += 1;
  return `${prefix}-${Date.now().toString(36)}-${seq}`;
}

export function isOvernight(startHm: string, endHm: string): boolean {
  if (!/^\d{2}:\d{2}$/.test(startHm) || !/^\d{2}:\d{2}$/.test(endHm)) return false;
  return endHm <= startHm;
}

export function formatHm(ms?: number | null): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return '';
  const d = new Date(ms);
  if (Number.isNaN(d.valueOf())) return '';
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

const JS_WEEKDAYS = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'] as const;

export function formatNextOpenTime(ms?: number | null): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return '';
  const d = new Date(ms);
  if (Number.isNaN(d.valueOf())) return '';
  const hm = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  const now = new Date();
  const startNow = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startTarget = new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const diffDays = Math.round((startTarget - startNow) / 86_400_000);
  if (diffDays === 0) return hm;
  if (diffDays === 1) return `明天 ${hm}`;
  return `${JS_WEEKDAYS[d.getDay()]} ${hm}`;
}

export function formatDaysSummary(days: number[]): string {
  const sorted = Array.from(new Set(days)).filter(d => d >= 1 && d <= 7).sort((a, b) => a - b);
  if (sorted.length === 7) return '每天';
  if (sorted.join(',') === '1,2,3,4,5') return '工作日';
  if (sorted.join(',') === '6,7') return '周末';
  return sorted.map(d => WEEKDAYS[d - 1]?.label ?? `周${d}`).join('、');
}

export function normalizeExe(raw: string): string {
  const cleaned = raw.trim().replace(/\\/g, '/').split('/').pop() ?? '';
  return cleaned.trim().toLowerCase();
}

export function splitCsv(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[,，、;\n]+/)) {
    const t = part.trim();
    if (!t) continue;
    const key = t.toLowerCase();
    if (!seen.has(key)) {
      seen.add(key);
      out.push(t);
    }
  }
  return out;
}

export function presetMatchesRule(preset: WindowWatchPreset, rule: WindowWatchRule): boolean {
  if (rule.id === `preset-${preset.id}`) return true;
  if (rule.label.trim().toLowerCase() === preset.label.trim().toLowerCase()) return true;
  const pSet = preset.process_names.map(normalizeExe).filter(Boolean);
  const rSet = new Set(rule.process_names.map(normalizeExe).filter(Boolean));
  if (!pSet.length || pSet.length !== rSet.size) return false;
  return pSet.every(p => rSet.has(p));
}

export function channelNextTransitionMs(
  status: PerceptionStatus,
  kind: 'audio' | 'screen',
): number | null {
  const hasPerChannel = status.audio_next_transition_ms != null || status.screen_next_transition_ms != null;
  if (!hasPerChannel) return status.next_transition_ms ?? null;
  return (kind === 'audio' ? status.audio_next_transition_ms : status.screen_next_transition_ms) ?? null;
}

export function stateLabel(
  kind: 'audio' | 'screen',
  state: PerceptionAudioState | PerceptionScreenState,
  nextMs?: number | null,
): string {
  const next = formatNextOpenTime(nextMs);
  if (state === 'active') return '运行中';
  if (state === 'waiting_window') return '等待白名单窗口';
  if (state === 'sleeping_schedule') return next ? `非感知时段 · 下次 ${next} 开启` : '非感知时段';
  if (state === 'snoozed') return '今日已暂停';
  if (state === 'paused') return '已暂停';
  return kind === 'audio' ? '已关闭' : '未开启';
}

export function stateTone(
  state: PerceptionAudioState | PerceptionScreenState,
): 'positive' | 'warning' | 'proactive' | undefined {
  if (state === 'active') return 'positive';
  if (state === 'snoozed' || state === 'sleeping_schedule' || state === 'paused') return 'warning';
  if (state === 'waiting_window') return 'proactive';
  return undefined;
}

export function isRevisionConflict(err: unknown): boolean {
  const code = (err as { code?: string } | null)?.code ?? '';
  const msg = (err as Error | null)?.message ?? '';
  return code === 'settings_changed' || code === 'stale_policy' || code === 'policy_changed' || msg.includes('版本已变化');
}

export function summarizePerceptionHubBadge(
  status: PerceptionStatus | null,
): { tone: 'snoozed' | 'sleeping' | 'waiting'; text: string; title: string } | null {
  if (!status) return null;
  if (status.audio_state === 'snoozed' || status.screen_state === 'snoozed') {
    const until = formatHm(status.snooze_until_ms);
    return {
      tone: 'snoozed',
      text: '今日已暂停',
      title: until ? `主动感知已暂停至次日 ${until}，点击查看策略` : '主动感知今日已暂停，点击查看策略',
    };
  }
  if (status.audio_state === 'sleeping_schedule' || status.screen_state === 'sleeping_schedule') {
    const audioNext = status.audio_state === 'sleeping_schedule' ? channelNextTransitionMs(status, 'audio') : null;
    const screenNext = status.screen_state === 'sleeping_schedule' ? channelNextTransitionMs(status, 'screen') : null;
    const candidates = [audioNext, screenNext].filter((v): v is number => typeof v === 'number' && Number.isFinite(v));
    const earliest = candidates.length ? Math.min(...candidates) : null;
    const label = formatNextOpenTime(earliest);
    const detailParts: string[] = [];
    if (audioNext !== null) detailParts.push(`音频 ${formatNextOpenTime(audioNext)}`);
    if (screenNext !== null) detailParts.push(`窗口 ${formatNextOpenTime(screenNext)}`);
    const title = detailParts.length === 2 && audioNext !== screenNext
      ? `当前处于非感知时段（下次开启：${detailParts.join(' · ')}）`
      : label ? `当前处于非感知时段，下次 ${label} 自动开启` : '当前处于非感知时段';
    return {
      tone: 'sleeping',
      text: label ? `非感知时段 · ${label} 开启` : '非感知时段',
      title,
    };
  }
  if (status.screen_state === 'waiting_window') {
    return {
      tone: 'waiting',
      text: '等待指定窗口',
      title: '窗口自动感知已开启，等待白名单应用切换至前台',
    };
  }
  return null;
}
