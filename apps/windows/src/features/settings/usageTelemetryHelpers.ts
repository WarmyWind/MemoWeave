export const USAGE_PERIOD_OPTIONS = [
  { days: 7, label: '近 7 天' },
  { days: 14, label: '近 14 天' },
  { days: 30, label: '近 30 天' },
] as const;

export function formatTokenCount(count: number): string {
  if (!Number.isFinite(count) || count <= 0) return '0';
  if (count < 1000) return String(Math.round(count));
  if (count < 1_000_000) {
    const val = count / 1000;
    return `${val.toFixed(val >= 100 ? 0 : 1).replace(/\.0$/, '')}K`;
  }
  const val = count / 1_000_000;
  return `${val.toFixed(val >= 100 ? 0 : 2).replace(/\.?0+$/, '')}M`;
}

export function formatLatencyMs(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '—';
  if (ms < 1000) return `${Math.round(ms)} ms`;
  if (ms < 60_000) {
    return `${(ms / 1000).toFixed(1).replace(/\.0$/, '')} s`;
  }
  const mins = Math.floor(ms / 60_000);
  const secs = Math.round((ms % 60_000) / 1000);
  return secs > 0 ? `${mins}m ${secs}s` : `${mins}m`;
}

export function formatWarmHitRate(warmReused: number, totalTurns: number): string {
  if (!Number.isFinite(totalTurns) || totalTurns <= 0) return '—';
  const clamped = Math.max(0, Math.min(warmReused, totalTurns));
  return `${Math.round((clamped / totalTurns) * 100)}%`;
}

export function usageHarnessLabel(harness: string): string {
  const key = (harness || '').trim().toLowerCase();
  if (key === 'pi') return 'Pi CLI';
  if (key === 'hermes') return 'Hermes';
  if (key === 'codex') return 'Codex';
  if (key === 'agy') return 'AGY';
  if (key === 'builtin_pi') return '内置 Pi';
  return harness || '未知';
}
