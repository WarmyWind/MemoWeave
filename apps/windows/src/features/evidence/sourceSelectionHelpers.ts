import type { DetailSource } from '../../bridge';

export interface ActiveSourceSelection {
  id: string;
  sourceKey?: string | null;
  revision: string;
}

export type SourceIdentity = Pick<DetailSource, 'id' | 'source_key' | 'source_revision'>;

export function stableSourceKey(source: Pick<DetailSource, 'id' | 'source_key'>): string {
  return source.source_key || source.id;
}

export function selectionFromSource(source: SourceIdentity): ActiveSourceSelection {
  return {
    id: source.id,
    sourceKey: source.source_key ?? null,
    revision: source.source_revision,
  };
}

export interface SourceRefreshPolicy {
  /** True only when eventId or restrictionRevision changed (must close drawer). */
  resetSource?: boolean;
  /** Optional pinned selection (e.g. during speaker claim) taking precedence over current state. */
  preserveSource?: ActiveSourceSelection | null;
}

/**
 * Computes the next activeSource after an EventReader refresh.
 * Non-restriction refreshes (`refreshRevision`, background sync, speaker claim) preserve
 * the open SourceDrawer across `source_revision` / `id` rotations; only `resetSource: true`
 * explicitly clears it.
 */
export function nextActiveSourceAfterRefresh<T extends SourceIdentity>(
  sources: readonly T[],
  currentSelected: ActiveSourceSelection | null,
  policy: SourceRefreshPolicy = {},
): ActiveSourceSelection | null {
  if (policy.resetSource) return null;
  const target = policy.preserveSource !== undefined ? policy.preserveSource : currentSelected;
  if (!target) return null;
  const matched = resolveActiveSourceAfterRefresh(sources, target.id, target.sourceKey, target.revision);
  return matched ? selectionFromSource(matched) : null;
}

/**
 * Resolves the currently open SourceDrawer item after an event/observation/graph refresh.
 * When `claim_audio_speaker` updates speaker attribution, `source_revision` changes while
 * `id` and/or `source_key` remain stable — falling back to `id` then `source_key` keeps the
 * drawer open on the refreshed source instead of closing it.
 */
export function resolveActiveSourceAfterRefresh<T extends SourceIdentity>(
  sources: readonly T[],
  prevId?: string | null,
  prevKey?: string | null,
  prevRevision?: string | null,
): T | null {
  if (!sources.length) return null;
  if (!prevId && !prevKey && !prevRevision) return null;
  if (prevRevision) {
    const byRev = sources.find(s => s.source_revision === prevRevision);
    if (byRev) return byRev;
  }
  if (prevId) {
    const byId = sources.find(s => s.id === prevId);
    if (byId) return byId;
  }
  if (prevKey) {
    const byKey = sources.find(s => Boolean(s.source_key) && s.source_key === prevKey);
    if (byKey) return byKey;
  }
  return null;
}
