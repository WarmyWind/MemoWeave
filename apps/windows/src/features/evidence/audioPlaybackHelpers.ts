export const AUDIO_PLAYBACK_RATES = [1, 1.25, 1.5, 2] as const;
export type AudioPlaybackRate = (typeof AUDIO_PLAYBACK_RATES)[number];

export interface TimedTranscriptUnit {
  id: string;
  start_ms: number | null;
  end_ms: number | null;
}

export function nextPlaybackRate(current: number): AudioPlaybackRate {
  const idx = AUDIO_PLAYBACK_RATES.indexOf(current as AudioPlaybackRate);
  if (idx < 0 || idx === AUDIO_PLAYBACK_RATES.length - 1) {
    return AUDIO_PLAYBACK_RATES[0];
  }
  return AUDIO_PLAYBACK_RATES[idx + 1];
}

export function clampAudioSeekSeconds(
  targetSeconds: number,
  durationSeconds?: number | null,
): number {
  const safeTarget = Number.isFinite(targetSeconds) ? targetSeconds : 0;
  const floored = Math.max(0, safeTarget);
  if (
    typeof durationSeconds === 'number' &&
    Number.isFinite(durationSeconds) &&
    durationSeconds > 0
  ) {
    return Math.min(floored, durationSeconds);
  }
  return floored;
}

export function formatAudioTimeMmSs(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '00:00';
  const total = Math.floor(seconds);
  const mins = Math.floor(total / 60);
  const secs = total % 60;
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

export function findActiveUnitForTimeMs(
  units: readonly TimedTranscriptUnit[],
  timeMs: number,
): string | null {
  if (!Number.isFinite(timeMs) || timeMs < 0) return null;
  // 1. Direct interval containment
  for (const u of units) {
    if (u.start_ms === null) continue;
    const end = u.end_ms !== null && u.end_ms >= u.start_ms ? u.end_ms : u.start_ms + 8000;
    if (timeMs >= u.start_ms && timeMs <= end) {
      return u.id;
    }
  }
  // 2. Most recent preceding unit within 6s gap (handles slight inter-segment pauses)
  let bestId: string | null = null;
  let bestDelta = Infinity;
  for (const u of units) {
    if (u.start_ms === null) continue;
    const anchor = u.end_ms !== null && u.end_ms >= u.start_ms ? u.end_ms : u.start_ms;
    const delta = timeMs - anchor;
    if (delta >= 0 && delta <= 6000 && delta < bestDelta) {
      bestDelta = delta;
      bestId = u.id;
    }
  }
  return bestId;
}

export function findCorrelatedUnitForBookmark(
  units: readonly TimedTranscriptUnit[],
  offsetMs: number,
): string | null {
  if (!Number.isFinite(offsetMs) || offsetMs < 0) return null;
  const exact = findActiveUnitForTimeMs(units, offsetMs);
  if (exact) return exact;
  let nearestId: string | null = null;
  let nearestDiff = Infinity;
  for (const u of units) {
    if (u.start_ms === null) continue;
    const diff = Math.abs(u.start_ms - offsetMs);
    if (diff <= 15_000 && diff < nearestDiff) {
      nearestDiff = diff;
      nearestId = u.id;
    }
  }
  return nearestId;
}
