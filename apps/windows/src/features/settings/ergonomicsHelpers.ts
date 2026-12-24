export const DEFAULT_QUICK_SEARCH_SHORTCUT = 'Ctrl+Shift+Space';
export const DEFAULT_TOGGLE_PERCEPTION_SHORTCUT = 'Ctrl+Shift+M';

const MODIFIER_KEYS = new Set(['alt', 'ctrl', 'control', 'shift', 'win', 'super', 'meta']);
const NAMED_MAIN_KEYS = new Set([
  'space',
  'tab',
  'enter',
  'return',
  'esc',
  'escape',
  'backspace',
  'insert',
  'delete',
  'del',
  'home',
  'end',
  'pageup',
  'pagedown',
  'left',
  'up',
  'right',
  'down',
]);

export function validateShortcutCombo(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return '快捷键不能为空';
  const parts = trimmed.split('+').map(s => s.trim()).filter(Boolean);
  let hasMod = false;
  let mainKey: string | null = null;
  for (const part of parts) {
    const low = part.toLowerCase();
    if (MODIFIER_KEYS.has(low)) {
      hasMod = true;
      continue;
    }
    if (mainKey !== null) {
      return `快捷键格式无效：${trimmed}`;
    }
    const isSingleAlnum = low.length === 1 && /^[a-z0-9]$/.test(low);
    const isFnKey = /^f([1-9]|1[0-2])$/.test(low);
    if (!isSingleAlnum && !isFnKey && !NAMED_MAIN_KEYS.has(low)) {
      return `不支持的按键：${part}`;
    }
    mainKey = part;
  }
  if (!hasMod) return `快捷键 ${trimmed} 缺少修饰键（如 Alt / Ctrl / Shift）`;
  if (!mainKey) return `快捷键 ${trimmed} 缺少主键`;
  return null;
}

export function formatMeetingDurationZh(durationSec: number): string {
  if (!Number.isFinite(durationSec) || durationSec <= 0) return '不足 1 分钟';
  const total = Math.round(durationSec);
  if (total < 60) return `${total} 秒`;
  const mins = Math.floor(total / 60);
  if (mins < 60) return `${mins} 分钟`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  return remMins > 0 ? `${hours} 小时 ${remMins} 分钟` : `${hours} 小时`;
}

export function formatEchoSuppressionBadge(count?: number | null): {
  text: string;
  hasSuppressed: boolean;
} {
  const n = typeof count === 'number' && Number.isFinite(count) && count > 0 ? Math.floor(count) : 0;
  if (n > 0) {
    return { text: `已抑制回声重复 ${n} 条`, hasSuppressed: true };
  }
  return { text: '回声串音抑制已启用', hasSuppressed: false };
}

export interface ShortcutKeyEventLike {
  key: string;
  code?: string;
  ctrlKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  metaKey?: boolean;
}

export type ShortcutCaptureResult =
  | { kind: 'cancel' }
  | { kind: 'ignore' }
  | { kind: 'captured'; shortcut: string }
  | { kind: 'invalid'; message: string };

const PURE_MODIFIER_KEYS = new Set(['control', 'ctrl', 'shift', 'alt', 'meta', 'os', 'altgraph']);

function normalizeRecordedMainKey(key: string, code?: string): string | null {
  if (code === 'Space' || key === ' ' || key === 'Spacebar') return 'Space';
  if (code && /^Key([A-Z])$/.test(code)) return code.slice(3);
  if (code && /^Digit([0-9])$/.test(code)) return code.slice(5);
  const fnSource = code || key;
  const fnMatch = /^F([1-9]|1[0-2])$/i.exec(fnSource);
  if (fnMatch) return `F${fnMatch[1]}`;
  if (key.length === 1 && /^[a-zA-Z0-9]$/.test(key)) return key.toUpperCase();
  const keyFn = /^F([1-9]|1[0-2])$/i.exec(key);
  if (keyFn) return `F${keyFn[1]}`;
  const lower = key.toLowerCase();
  if (lower === 'space') return 'Space';
  return null;
}

export function formatKeyEventToShortcut(ev: ShortcutKeyEventLike): ShortcutCaptureResult {
  const key = (ev.key ?? '').trim();
  const hasCoreMod = Boolean(ev.ctrlKey || ev.altKey || ev.shiftKey);
  const hasAnyMod = hasCoreMod || Boolean(ev.metaKey);
  if ((key === 'Escape' || key === 'Esc') && !hasAnyMod) {
    return { kind: 'cancel' };
  }
  if (PURE_MODIFIER_KEYS.has(key.toLowerCase())) {
    return { kind: 'ignore' };
  }
  if (!hasCoreMod) {
    return {
      kind: 'invalid',
      message: '请同时按住 Ctrl / Alt / Shift 之一并搭配目标键（不支持单独按键）',
    };
  }
  const mainKey = normalizeRecordedMainKey(ev.key ?? '', ev.code);
  if (!mainKey) {
    return {
      kind: 'invalid',
      message: '请搭配字母（A-Z）、数字（0-9）、Space 或 F1-F12',
    };
  }
  const parts: string[] = [];
  if (ev.ctrlKey) parts.push('Ctrl');
  if (ev.altKey) parts.push('Alt');
  if (ev.shiftKey) parts.push('Shift');
  if (ev.metaKey) parts.push('Win');
  parts.push(mainKey);
  const shortcut = parts.join('+');
  const err = validateShortcutCombo(shortcut);
  if (err) return { kind: 'invalid', message: err };
  return { kind: 'captured', shortcut };
}

export function validateShortcutDisplay(raw: string): {
  valid: boolean;
  tokens: string[];
  error: string | null;
} {
  const tokens = raw.split('+').map(s => s.trim()).filter(Boolean);
  const error = validateShortcutCombo(raw);
  return { valid: error === null, tokens, error };
}

export function summarizePostMeetingClosure(summary: {
  action_items?: string[];
  refined_by_ai?: boolean;
  materialized_entry_id?: string;
  materialized_node_id?: string;
}): {
  actionCount: number;
  refinedByAi: boolean;
  materialized: boolean;
  statusBadge: string | null;
} {
  const actionCount = Array.isArray(summary.action_items) ? summary.action_items.filter(Boolean).length : 0;
  const materialized = Boolean(summary.materialized_entry_id);
  return {
    actionCount,
    refinedByAi: Boolean(summary.refined_by_ai),
    materialized,
    statusBadge: materialized
      ? (summary.materialized_node_id ? '已写入时间线与图谱' : '已写入时间线')
      : null,
  };
}
