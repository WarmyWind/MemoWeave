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

export interface SearchableTranscriptUnit extends TimedTranscriptUnit {
  text: string;
}

export interface TranscriptSearchMatch {
  unitId: string;
  unitIndex: number;
  start_ms: number | null;
  matchCount: number;
}

export function findMatchingTranscriptUnits(
  units: readonly SearchableTranscriptUnit[],
  query: string,
): TranscriptSearchMatch[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  const matches: TranscriptSearchMatch[] = [];
  for (let i = 0; i < units.length; i += 1) {
    const unit = units[i];
    const haystack = (unit.text || '').toLowerCase();
    if (!haystack) continue;
    let count = 0;
    let pos = 0;
    while (pos < haystack.length) {
      const idx = haystack.indexOf(needle, pos);
      if (idx === -1) break;
      count += 1;
      pos = idx + needle.length;
    }
    if (count > 0) {
      matches.push({
        unitId: unit.id,
        unitIndex: i,
        start_ms: unit.start_ms,
        matchCount: count,
      });
    }
  }
  return matches;
}

export function stepSearchMatchIndex(
  currentIndex: number,
  totalMatches: number,
  direction: 'next' | 'prev',
): number {
  if (totalMatches <= 0) return 0;
  const safeCur = Number.isInteger(currentIndex) && currentIndex >= 0 && currentIndex < totalMatches ? currentIndex : 0;
  if (direction === 'prev') {
    return (safeCur - 1 + totalMatches) % totalMatches;
  }
  return (safeCur + 1) % totalMatches;
}

export function splitTextForHighlight(
  text: string,
  query: string,
): Array<{ text: string; hit: boolean }> {
  const needle = query.trim().toLowerCase();
  if (!needle || !text) return [{ text, hit: false }];
  const lower = text.toLowerCase();
  const out: Array<{ text: string; hit: boolean }> = [];
  let cursor = 0;
  while (cursor < text.length) {
    const idx = lower.indexOf(needle, cursor);
    if (idx === -1) {
      out.push({ text: text.slice(cursor), hit: false });
      break;
    }
    if (idx > cursor) {
      out.push({ text: text.slice(cursor, idx), hit: false });
    }
    out.push({ text: text.slice(idx, idx + needle.length), hit: true });
    cursor = idx + needle.length;
  }
  return out.length ? out : [{ text, hit: false }];
}
