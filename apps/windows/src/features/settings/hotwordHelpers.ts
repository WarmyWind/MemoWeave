export const MAX_HOTWORDS = 512;

export function normalizeHotwordEntry(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return '';
  const arrowIdx = trimmed.indexOf('=>');
  if (arrowIdx >= 0) {
    const left = trimmed.slice(0, arrowIdx).trim();
    const right = trimmed.slice(arrowIdx + 2).trim();
    if (!left || !right) return '';
    return `${left} => ${right}`;
  }
  return trimmed;
}

export function parseHotwordInput(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[,，、;；\r\n]+/)) {
    const norm = normalizeHotwordEntry(part);
    if (!norm) continue;
    const key = norm.toLowerCase();
    if (!seen.has(key)) {
      seen.add(key);
      out.push(norm);
    }
  }
  return out;
}

export function mergeHotwordEntries(
  existing: readonly string[],
  rawInput: string,
  max = MAX_HOTWORDS,
): { next: string[]; added: number; skippedDuplicates: number; truncated: number } {
  const parsed = parseHotwordInput(rawInput);
  const seen = new Set(existing.map(item => normalizeHotwordEntry(item).toLowerCase()).filter(Boolean));
  const next = [...existing];
  let added = 0;
  let skippedDuplicates = 0;
  let truncated = 0;
  for (const entry of parsed) {
    const key = entry.toLowerCase();
    if (seen.has(key)) {
      skippedDuplicates += 1;
      continue;
    }
    if (next.length >= max) {
      truncated += 1;
      continue;
    }
    seen.add(key);
    next.push(entry);
    added += 1;
  }
  return { next, added, skippedDuplicates, truncated };
}

export function splitHotwordDisplay(entry: string): { isAlias: boolean; from?: string; to: string } {
  const idx = entry.indexOf('=>');
  if (idx >= 0) {
    const from = entry.slice(0, idx).trim();
    const to = entry.slice(idx + 2).trim();
    if (from && to) return { isAlias: true, from, to };
  }
  return { isAlias: false, to: entry };
}
