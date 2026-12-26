import { isTauri } from '@tauri-apps/api/core';
import {
  request,
  type BuiltinDocumentSelection,
  type BuiltinSession,
  type BuiltinTurn,
  type SavedChatSession,
  type SavedChatTurn,
} from '../../bridge';
import { failureText, formatBuiltinStepSummary } from './BuiltinProgress';
import { mergeChronologicalTurns, type LocalCardTurn } from './chatStorage';
import { fileToBase64 } from './QuestionAttachments';
import { filterVisibleCitations } from './SourcesDrawer';

export function mergeBuiltinTurnsPreservingStream(
  prior: BuiltinSession,
  next: BuiltinSession,
  streamedTurns: Set<string>,
): BuiltinTurn[] {
  return next.turns.map(t => {
    const key = `${next.id}:${t.id}`;
    const old = prior.turns.find(p => p.id === t.id);
    if (t.state === 'responding') {
      if (old && (isTauri() || streamedTurns.has(key) || old.answer.length > t.answer.length)) {
        return { ...t, answer: old.answer };
      }
    } else {
      streamedTurns.delete(key);
    }
    return t;
  });
}

export interface InterruptedBuiltinTurn {
  id: string;
  question: string;
  reason: string;
  createdAtMs: number;
}

export interface BuiltinArchiveAdoptionPlan {
  adoptedSessionId: string;
  preservedArchive: SavedChatSession;
  prefixTurns: SavedChatTurn[];
}

/**
 * Resolves the canonical persisted session ID for BuiltinChatPane auto-save.
 * When retrying or continuing a restored historical session, `adoptedSessionId`
 * ALWAYS wins over the fresh backend `builtinSessionId` so auto-save updates
 * the exact original session in-place instead of creating a duplicate history row.
 */
export function resolveBuiltinPersistedSessionId(
  adoptedSessionId: string | null | undefined,
  builtinSessionId: string | null | undefined,
  localSessionId: string,
): string {
  if (adoptedSessionId) return adoptedSessionId;
  if (builtinSessionId) return builtinSessionId;
  return localSessionId;
}

/**
 * Prepares in-place retry state from a restored historical Built-in session:
 * adopts `archive.id` and preserves all turns preceding the retried turn so
 * the failed/stopped turn is replaced cleanly without duplicating the session.
 */
export function prepareBuiltinArchiveRetry(
  archive: SavedChatSession,
  targetTurnId?: string | null,
): BuiltinArchiveAdoptionPlan {
  let prefixTurns: SavedChatTurn[] = [];
  if (targetTurnId) {
    const idx = archive.turns.findIndex(t => t.id === targetTurnId);
    prefixTurns = idx >= 0 ? archive.turns.slice(0, idx) : [];
  } else {
    prefixTurns = archive.turns.slice(0, Math.max(0, archive.turns.length - 1));
  }
  return {
    adoptedSessionId: archive.id,
    preservedArchive: archive,
    prefixTurns,
  };
}

/**
 * Prepares in-place continuation when sending a new message directly while
 * viewing a restored historical Built-in session.
 */
export function prepareBuiltinArchiveContinuation(archive: SavedChatSession): BuiltinArchiveAdoptionPlan {
  return {
    adoptedSessionId: archive.id,
    preservedArchive: archive,
    prefixTurns: [...archive.turns],
  };
}

/**
 * Prepares in-place retry state when clicking Retry / Regenerate on a LIVE Built-in turn
 * (including a failed session reopened while still live in memory).
 * Preserves ONLY turns strictly preceding `targetTurnId`, drops the retried failed turn,
 * and keeps the exact `activeSessionId` so retrying never duplicates the user prompt or error card.
 */
export function prepareBuiltinLiveTurnRetry(params: {
  activeSessionId: string;
  existingSession?: SavedChatSession | null;
  adoptedPrefixTurns: readonly SavedChatTurn[];
  liveBuiltinTurns: BuiltinTurn[];
  turnTimes: Record<string, number>;
  localTurns: LocalCardTurn[];
  model: string | null;
  targetTurnId: string;
}): BuiltinArchiveAdoptionPlan {
  const builtinSaved = buildBuiltinSavedTurns(params.liveBuiltinTurns, params.turnTimes, params.model, null);
  const combined = mergeBuiltinSessionTurns(params.adoptedPrefixTurns, builtinSaved, params.localTurns);
  const idx = combined.findIndex(t => t.id === params.targetTurnId);
  const prefixTurns = idx >= 0
    ? combined.slice(0, idx)
    : combined.filter(t => t.id !== params.targetTurnId);
  const fallbackArchive: SavedChatSession = params.existingSession ?? {
    id: params.activeSessionId,
    title: (combined[0]?.question?.trim() || '新会话').slice(0, 36),
    backend: 'builtin_pi',
    model: params.model,
    updated_at_ms: Date.now(),
    turns: combined,
  };
  return {
    adoptedSessionId: params.activeSessionId,
    preservedArchive: fallbackArchive,
    prefixTurns,
  };
}

/**
 * Combines preserved historical prefix turns with newly completed/failed/local live turns
 * in chronological order without duplicating turn IDs.
 */
export function mergeBuiltinSessionTurns(
  prefixTurns: readonly SavedChatTurn[],
  builtinSaved: SavedChatTurn[],
  localTurns: LocalCardTurn[],
): SavedChatTurn[] {
  const live = mergeChronologicalTurns(builtinSaved, localTurns);
  if (!prefixTurns.length) return live;
  const liveIds = new Set(live.map(t => t.id));
  const dedupedPrefix = prefixTurns.filter(t => !liveIds.has(t.id));
  return [...dedupedPrefix, ...live];
}

export function buildBuiltinSavedTurns(
  turns: BuiltinTurn[],
  turnTimes: Record<string, number>,
  model: string | null,
  interruptedTurn: InterruptedBuiltinTurn | null = null,
): SavedChatTurn[] {
  const saved: SavedChatTurn[] = [];
  const seenIds = new Set<string>();
  for (const t of turns) {
    const isCompleted = t.state === 'completed';
    const isFailed = t.state === 'failed';
    const isCancelled = t.state === 'cancelled';
    if (!isCompleted && !isFailed && !isCancelled) continue;
    const trimmedAnswer = (t.answer || '').trim();
    if (isCompleted && !trimmedAnswer) continue;
    const resolvedAnswer = trimmedAnswer
      || (isFailed ? failureText(t) : '本次回答已停止');
    seenIds.add(t.id);
    saved.push({
      id: t.id,
      question: t.question.slice(0, 2000),
      answer: resolvedAnswer.slice(0, 12000),
      citations: filterVisibleCitations(t.citations || []).slice(0, 8),
      cross_modal_evidence: t.cross_modal_evidence?.length ? t.cross_modal_evidence.slice(0, 8) : undefined,
      cross_modal_links: t.cross_modal_links?.length ? t.cross_modal_links.slice(0, 8) : undefined,
      decision_evolutions: t.decision_evolutions?.length ? t.decision_evolutions.slice(0, 6) : undefined,
      open_commitments: t.open_commitments?.length ? t.open_commitments.slice(0, 8) : undefined,
      followups: t.followups?.length ? t.followups.slice(0, 3) : undefined,
      state: t.state,
      tool_steps: (t.steps ?? []).map(s => ({
        id: s.id,
        kind: s.tool,
        summary: formatBuiltinStepSummary(s),
        status: s.state,
      })),
      workspace_view: null,
      model: model || '内置助手',
      created_at_ms: turnTimes[t.id] || Date.now(),
    });
  }
  if (interruptedTurn && interruptedTurn.question.trim() && !seenIds.has(interruptedTurn.id)) {
    saved.push({
      id: interruptedTurn.id,
      question: interruptedTurn.question.slice(0, 2000),
      answer: (interruptedTurn.reason || '本轮回答未能完成').slice(0, 12000),
      citations: [],
      state: 'failed',
      tool_steps: [],
      workspace_view: null,
      model: model || '内置助手',
      created_at_ms: interruptedTurn.createdAtMs || Date.now(),
    });
  }
  return saved;
}

export async function adoptDroppedBuiltinFiles(
  initialSession: BuiltinSession,
  droppedFiles: File[],
): Promise<{ session: BuiltinSession; added: number; consentNeeded: BuiltinDocumentSelection | null }> {
  let latestSession = initialSession;
  let added = 0;
  let consentNeeded: BuiltinDocumentSelection | null = null;
  for (const file of droppedFiles) {
    if (latestSession.documents?.some(d => d.name.toLowerCase() === file.name.toLowerCase())) continue;
    const b64 = await fileToBase64(file);
    const res = await request({
      kind: 'attach_builtin_dropped_file',
      session: latestSession.id,
      name: file.name,
      bytes_base64: b64,
    });
    if (res.kind === 'builtin_session') {
      latestSession = res.session;
      added++;
    } else if (res.kind === 'builtin_document_selected' && res.selection) {
      if (res.requires_external_consent) {
        consentNeeded = res;
        break;
      }
      const adopted = await request({
        kind: 'adopt_builtin_document',
        session: res.session,
        id: res.selection.id,
        expected_policy: res.policy_revision,
        expected_model_revision: res.model_revision,
        allow_external: false,
      });
      if (adopted.kind === 'builtin_session') {
        latestSession = adopted.session;
        added++;
      }
    }
  }
  return { session: latestSession, added, consentNeeded };
}
