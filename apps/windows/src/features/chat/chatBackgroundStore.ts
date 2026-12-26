import { useSyncExternalStore } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  request,
  type BuiltinSession,
  type ChatMessage,
  type CodexExecutionMode,
  type SavedChatSession,
  type SavedChatTurn,
} from '../../bridge';
import { humanizeUiError } from '../../lib/humanizeUiError';
import { readAnswerAst } from './ChatAnswerView';
import {
  buildBuiltinSavedTurns,
  mergeBuiltinSessionTurns,
  mergeBuiltinTurnsPreservingStream,
  type InterruptedBuiltinTurn,
} from './builtinChatHelpers';
import {
  CHAT_PENDING_STATES,
  serializeTimelineItems,
  type ChatEntry,
  type ChatTimelineItem,
} from './chatPaneHelpers';
import { preserveSessionMeta, type LocalCardTurn } from './chatStorage';
import { appendThinkingChunk } from './thinkingHelpers';
import { formatToolStepSummary } from './toolStepFormat';
import type { ChatStreamEvent } from './useChatStream';

export interface LiveSidebarSessionSummary {
  id: string;
  title: string;
  backend: string;
  model: string | null;
  updated_at_ms: number;
  pinned?: boolean;
  custom_title?: boolean;
  source?: string | null;
  turns: SavedChatTurn[];
  streaming: boolean;
}

export interface ExternalBgSession {
  kind: 'external';
  sessionId: string;
  title: string;
  backendId: string;
  model: string | null;
  harnessName: string;
  existingMeta?: SavedChatSession | null;
  items: ChatTimelineItem[];
  thinkingByTurn: Record<string, string>;
  activeTurnIds: Set<string>;
  streamedTurnIds: Set<string>;
  updatedAtMs: number;
  lastSavedSig: string;
}

export interface BuiltinBgSession {
  kind: 'builtin';
  sessionId: string;
  backendSessionId: string | null;
  title: string;
  model: string | null;
  existingMeta?: SavedChatSession | null;
  adoptedPrefixTurns: SavedChatTurn[];
  localTurns: LocalCardTurn[];
  turnTimes: Record<string, number>;
  session: BuiltinSession | null;
  interruptedTurn: InterruptedBuiltinTurn | null;
  optimisticQuestion: string | null;
  optimisticPending: boolean;
  streamedTurnIds: Set<string>;
  updatedAtMs: number;
  lastSavedSig: string;
}

export type AnyBgSession = ExternalBgSession | BuiltinBgSession;

export interface ChatBackgroundSnapshot {
  version: number;
  liveSessions: readonly LiveSidebarSessionSummary[];
  streamingSessionIds: ReadonlySet<string>;
  unreadReadySessionIds: ReadonlySet<string>;
}

export interface ChatBackgroundStoreDeps {
  requestFn?: typeof request;
  listenFn?: typeof listen;
  isTauriFn?: () => boolean;
  pollIntervalMs?: number;
}

const MAX_RETAINED_IDLE_SESSIONS = 12;

export function deriveSessionTitle(
  question: string,
  existingTitle?: string | null,
  customTitle?: boolean,
): string {
  if (customTitle && existingTitle?.trim()) return existingTitle.trim();
  const existingClean = existingTitle?.trim();
  if (existingClean && existingClean !== '新会话' && existingClean !== '未命名对话') {
    return existingClean;
  }
  const normalized = (question || '').replace(/\s+/g, ' ').trim();
  return normalized ? normalized.slice(0, 36) : '新会话';
}

/**
 * Merges persisted SQLite sessions with live/in-flight background sessions so:
 * - A brand-new session immediately appears at the top of `历史对话` the instant the user hits Send.
 * - Existing sessions retain their pinned/custom_title/source metadata while reflecting live timestamps.
 * - Zero duplicate session rows are ever emitted.
 */
export function mergeLiveSessionsIntoSidebar(
  savedSessions: readonly SavedChatSession[],
  liveSessions: readonly LiveSidebarSessionSummary[],
): SavedChatSession[] {
  if (!liveSessions.length) return savedSessions as SavedChatSession[];
  const byId = new Map<string, SavedChatSession>();
  for (const s of savedSessions) {
    byId.set(s.id, s);
  }
  for (const live of liveSessions) {
    const existing = byId.get(live.id);
    if (existing) {
      byId.set(live.id, {
        ...existing,
        title: existing.custom_title && existing.title ? existing.title : (existing.title || live.title),
        updated_at_ms: Math.max(existing.updated_at_ms || 0, live.updated_at_ms || 0),
        turns: existing.turns.length >= live.turns.length ? existing.turns : live.turns,
      });
    } else {
      byId.set(live.id, {
        id: live.id,
        title: live.title || '新会话',
        backend: live.backend,
        model: live.model,
        updated_at_ms: live.updated_at_ms,
        pinned: live.pinned,
        custom_title: live.custom_title,
        source: live.source ?? null,
        turns: live.turns,
      });
    }
  }
  return Array.from(byId.values()).sort((a, b) => (b.updated_at_ms || 0) - (a.updated_at_ms || 0));
}

function isSessionStreaming(s: AnyBgSession): boolean {
  if (s.kind === 'external') {
    return s.activeTurnIds.size > 0;
  }
  return Boolean(s.optimisticPending || s.session?.busy);
}

export function computeSavedSig(sessionId: string, turns: readonly SavedChatTurn[]): string {
  return JSON.stringify([
    sessionId,
    turns.map(t => [
      t.id,
      t.state,
      t.answer.length,
      t.tool_steps?.length ?? 0,
      t.thinking_summary?.length ?? 0,
      t.followups?.length ?? 0,
      t.decision_evolutions?.length ?? 0,
      t.open_commitments?.length ?? 0,
      t.cross_modal_evidence?.length ?? 0,
      t.workspace_view ?? null,
    ]),
  ]);
}

export class ChatBackgroundStore {
  private readonly requestFn: typeof request;
  private readonly listenFn: typeof listen;
  private readonly isTauriFn: () => boolean;
  private readonly pollIntervalMs: number;

  private sessions = new Map<string, AnyBgSession>();
  private turnToSession = new Map<string, string>();
  private backendToUiSession = new Map<string, string>();
  private unreadReady = new Set<string>();
  private inFlightReads = new Set<string>();
  private listeners = new Set<() => void>();

  private chatPageActive = false;
  private viewedSessionId: string | null = null;
  private onSessionsSyncedCb: ((sessions: SavedChatSession[]) => void) | null = null;

  private connected = false;
  private unlistenStream: (() => void) | null = null;
  private pollTimer: ReturnType<typeof setInterval> | null = null;
  private deltaFlushHandle: number | ReturnType<typeof setTimeout> | null = null;
  private deltaFlushIsRaf = false;
  private pendingExtDeltas = new Map<string, string>();
  private pendingExtThinking = new Map<string, string>();
  private pendingBuiltinDeltas = new Map<string, { session: string; turn: string; text: string }>();

  private version = 0;
  private snapshot: ChatBackgroundSnapshot = {
    version: 0,
    liveSessions: [],
    streamingSessionIds: new Set(),
    unreadReadySessionIds: new Set(),
  };

  constructor(deps: ChatBackgroundStoreDeps = {}) {
    this.requestFn = deps.requestFn ?? request;
    this.listenFn = deps.listenFn ?? listen;
    this.isTauriFn = deps.isTauriFn ?? isTauri;
    this.pollIntervalMs = deps.pollIntervalMs ?? 450;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getSnapshot = (): ChatBackgroundSnapshot => this.snapshot;

  getSession(sessionId: string): AnyBgSession | null {
    return this.sessions.get(sessionId) ?? null;
  }

  getExternalSession(sessionId: string): ExternalBgSession | null {
    const hit = this.sessions.get(sessionId);
    return hit?.kind === 'external' ? hit : null;
  }

  getBuiltinSession(sessionId: string): BuiltinBgSession | null {
    const hit = this.sessions.get(sessionId);
    return hit?.kind === 'builtin' ? hit : null;
  }

  isStreaming(sessionId: string): boolean {
    const hit = this.sessions.get(sessionId);
    return hit ? isSessionStreaming(hit) : false;
  }

  getLastSavedSig(sessionId: string): string {
    return this.sessions.get(sessionId)?.lastSavedSig ?? '';
  }

  setOnSessionsSynced(cb: ((sessions: SavedChatSession[]) => void) | null) {
    this.onSessionsSyncedCb = cb;
  }

  setViewState(chatPageActive: boolean, viewedSessionId: string | null) {
    this.chatPageActive = chatPageActive;
    this.viewedSessionId = viewedSessionId;
    if (chatPageActive && viewedSessionId && this.unreadReady.delete(viewedSessionId)) {
      this.emit();
    }
  }

  /**
   * Synchronizes latest sidebar metadata (pin, custom rename, source) into any tracked
   * live/streaming sessions so background auto-save never clobbers a mid-stream pin or rename.
   */
  syncSavedSessionsMetadata(sessions: readonly SavedChatSession[]) {
    if (!sessions.length || this.sessions.size === 0) return;
    let changed = false;
    for (const saved of sessions) {
      const live = this.sessions.get(saved.id);
      if (!live) continue;
      const prevMeta = live.existingMeta;
      const nextTitle = saved.custom_title && saved.title ? saved.title : live.title;
      if (
        prevMeta?.title !== saved.title ||
        Boolean(prevMeta?.custom_title) !== Boolean(saved.custom_title) ||
        Boolean(prevMeta?.pinned) !== Boolean(saved.pinned) ||
        prevMeta?.source !== saved.source ||
        live.title !== nextTitle
      ) {
        live.existingMeta = {
          ...(prevMeta ?? saved),
          title: saved.title,
          custom_title: saved.custom_title,
          pinned: saved.pinned,
          source: saved.source ?? prevMeta?.source ?? null,
        };
        live.title = nextTitle;
        changed = true;
      }
    }
    if (changed) {
      this.emit();
    }
  }

  markSessionRead(sessionId: string) {
    if (this.unreadReady.delete(sessionId)) {
      this.emit();
    }
  }

  private isCurrentlyViewing(sessionId: string): boolean {
    return Boolean(this.chatPageActive && this.viewedSessionId === sessionId);
  }

  connect(opts?: { onSessionsSynced?: (sessions: SavedChatSession[]) => void }) {
    if (opts?.onSessionsSynced) {
      this.onSessionsSyncedCb = opts.onSessionsSynced;
    }
    if (this.connected) return;
    this.connected = true;

    if (this.isTauriFn()) {
      void this.listenFn<ChatStreamEvent>('memoweave-chat-stream', event => {
        if (!this.connected || !event.payload) return;
        this.ingestStreamEvent(event.payload);
      })
        .then(fn => {
          if (this.connected) this.unlistenStream = fn;
          else fn();
        })
        .catch(() => {});
    }
    this.syncPollerState();
  }

  disconnect() {
    this.connected = false;
    if (this.unlistenStream) {
      this.unlistenStream();
      this.unlistenStream = null;
    }
    this.stopPoller();
    this.cancelScheduledDeltaFlush();
  }

  private cancelScheduledDeltaFlush() {
    if (this.deltaFlushHandle === null) return;
    if (this.deltaFlushIsRaf && typeof window !== 'undefined' && typeof window.cancelAnimationFrame === 'function') {
      window.cancelAnimationFrame(this.deltaFlushHandle as number);
    } else {
      clearTimeout(this.deltaFlushHandle as ReturnType<typeof setTimeout>);
    }
    this.deltaFlushHandle = null;
    this.deltaFlushIsRaf = false;
  }

  private scheduleDeltaFlush() {
    if (this.deltaFlushHandle !== null) return;
    const canRaf =
      typeof window !== 'undefined' &&
      typeof window.requestAnimationFrame === 'function' &&
      (typeof document === 'undefined' || !document.hidden);
    if (canRaf) {
      this.deltaFlushIsRaf = true;
      this.deltaFlushHandle = window.requestAnimationFrame(() => {
        this.deltaFlushHandle = null;
        this.deltaFlushIsRaf = false;
        this.flushBufferedDeltas();
      });
    } else {
      this.deltaFlushIsRaf = false;
      this.deltaFlushHandle = setTimeout(() => {
        this.deltaFlushHandle = null;
        this.deltaFlushIsRaf = false;
        this.flushBufferedDeltas();
      }, 16);
    }
  }

  flushBufferedDeltas() {
    this.cancelScheduledDeltaFlush();
    let changed = false;

    if (this.pendingExtThinking.size > 0) {
      for (const [turnId, chunk] of this.pendingExtThinking.entries()) {
        if (!chunk) continue;
        const sid = this.turnToSession.get(turnId);
        const sess = sid ? this.getExternalSession(sid) : null;
        if (!sess) continue;
        const target = sess.items.find(it => it.kind === 'llm' && it.id === turnId);
        if (!target || target.kind !== 'llm' || target.entry.closed || target.entry.stopping) continue;
        const nextThink = appendThinkingChunk(sess.thinkingByTurn[turnId], chunk);
        if (nextThink !== sess.thinkingByTurn[turnId]) {
          sess.thinkingByTurn = { ...sess.thinkingByTurn, [turnId]: nextThink };
          sess.updatedAtMs = Date.now();
          changed = true;
        }
      }
      this.pendingExtThinking.clear();
    }

    if (this.pendingExtDeltas.size > 0) {
      for (const [turnId, chunk] of this.pendingExtDeltas.entries()) {
        if (!chunk) continue;
        const sid = this.turnToSession.get(turnId);
        const sess = sid ? this.getExternalSession(sid) : null;
        if (!sess) continue;
        let hit = false;
        const nextItems = sess.items.map(it => {
          if (it.kind !== 'llm' || it.id !== turnId || it.entry.closed || it.entry.stopping) return it;
          hit = true;
          const prevMd = it.entry.message.markdown ?? '';
          return {
            ...it,
            entry: {
              ...it.entry,
              message: {
                ...it.entry.message,
                state: 'answering',
                markdown: prevMd + chunk,
              },
            },
          };
        });
        if (hit) {
          sess.items = nextItems;
          sess.streamedTurnIds.add(turnId);
          sess.updatedAtMs = Date.now();
          changed = true;
        }
      }
      this.pendingExtDeltas.clear();
    }

    if (this.pendingBuiltinDeltas.size > 0) {
      for (const delta of this.pendingBuiltinDeltas.values()) {
        if (!delta.text) continue;
        const uiSid = this.backendToUiSession.get(delta.session);
        const sess = uiSid ? this.getBuiltinSession(uiSid) : null;
        if (!sess || !sess.session || sess.session.id !== delta.session) continue;
        let hit = false;
        const nextTurns = sess.session.turns.map(t => {
          if (t.id !== delta.turn) return t;
          hit = true;
          return { ...t, state: 'responding', answer: (t.answer || '') + delta.text };
        });
        if (hit) {
          sess.session = { ...sess.session, busy: true, turns: nextTurns };
          sess.streamedTurnIds.add(`${delta.session}:${delta.turn}`);
          sess.updatedAtMs = Date.now();
          changed = true;
        }
      }
      this.pendingBuiltinDeltas.clear();
    }

    if (changed) {
      this.emit();
    }
  }

  /**
   * Public ingestion entrypoint for both live Tauri `memoweave-chat-stream` events and deterministic unit tests.
   */
  ingestStreamEvent(p: ChatStreamEvent) {
    if (!p) return;

    if (p.kind === 'delta' && p.id && p.text) {
      const sid = this.resolveExternalSessionIdForEvent(p.id, p.session_id);
      if (!sid) return;
      const sess = this.getExternalSession(sid);
      if (sess) sess.streamedTurnIds.add(p.id);
      this.pendingExtDeltas.set(p.id, (this.pendingExtDeltas.get(p.id) ?? '') + p.text);
      this.scheduleDeltaFlush();
      return;
    }

    if (p.kind === 'thinking_delta' && p.id) {
      const sid = this.resolveExternalSessionIdForEvent(p.id, p.session_id);
      if (!sid) return;
      const chunk = p.delta ?? p.text ?? '';
      if (!chunk) return;
      this.pendingExtThinking.set(p.id, (this.pendingExtThinking.get(p.id) ?? '') + chunk);
      this.scheduleDeltaFlush();
      return;
    }

    if (p.kind === 'step' && p.id && p.step) {
      const sid = this.resolveExternalSessionIdForEvent(p.id, p.session_id);
      const sess = sid ? this.getExternalSession(sid) : null;
      if (!sess) return;
      let hit = false;
      sess.items = sess.items.map(it => {
        if (it.kind !== 'llm' || it.id !== p.id || it.entry.closed) return it;
        hit = true;
        const steps = [...(it.entry.message.tool_steps ?? [])];
        const idx = p.step.id ? steps.findIndex(s => s.id === p.step.id) : -1;
        const mergedStep =
          idx >= 0 &&
          p.step.summary === `调用工具: ${p.step.kind}` &&
          steps[idx].summary &&
          steps[idx].summary !== p.step.summary
            ? { ...p.step, summary: steps[idx].summary }
            : p.step;
        if (idx >= 0) steps[idx] = mergedStep;
        else if (steps.length < 64) steps.push(mergedStep);
        return {
          ...it,
          entry: {
            ...it.entry,
            message: {
              ...it.entry.message,
              tool_steps: steps,
              detail: formatToolStepSummary(mergedStep).headline,
            },
          },
        };
      });
      if (hit) {
        sess.updatedAtMs = Date.now();
        this.emit();
      }
      return;
    }

    if (p.kind === 'status' && p.id) {
      const sid = this.resolveExternalSessionIdForEvent(p.id, p.session_id);
      const sess = sid ? this.getExternalSession(sid) : null;
      if (!sess) return;
      let hit = false;
      sess.items = sess.items.map(it => {
        if (it.kind !== 'llm' || it.id !== p.id || it.entry.closed || it.entry.stopping) return it;
        hit = true;
        return {
          ...it,
          entry: {
            ...it.entry,
            message: {
              ...it.entry.message,
              state: p.state,
              detail: p.detail ?? it.entry.message.detail,
            },
          },
        };
      });
      if (hit) {
        sess.updatedAtMs = Date.now();
        this.emit();
      }
      return;
    }

    if (p.kind === 'done' && p.id) {
      this.flushBufferedDeltas();
      const sid = this.resolveExternalSessionIdForEvent(p.id, p.session_id);
      const sess = sid ? this.getExternalSession(sid) : null;
      if (!sess) return;
      // Apply immediate metadata (followups / intelligence) from done payload, then do one final chat_read to lock full citations & answer
      sess.items = sess.items.map(it => {
        if (it.kind !== 'llm' || it.id !== p.id || it.entry.closed) return it;
        const liveThink = sess.thinkingByTurn[p.id];
        return {
          ...it,
          entry: {
            ...it.entry,
            message: {
              ...it.entry.message,
              state: p.state || it.entry.message.state,
              followups: p.followups?.length ? p.followups : it.entry.message.followups,
              cross_modal_evidence: p.cross_modal_evidence?.length ? p.cross_modal_evidence : it.entry.message.cross_modal_evidence,
              cross_modal_links: p.cross_modal_links?.length ? p.cross_modal_links : it.entry.message.cross_modal_links,
              decision_evolutions: p.decision_evolutions?.length ? p.decision_evolutions : it.entry.message.decision_evolutions,
              open_commitments: p.open_commitments?.length ? p.open_commitments : it.entry.message.open_commitments,
              thinking_summary: it.entry.message.thinking_summary || (liveThink?.trim() ? liveThink : undefined),
            },
          },
        };
      });
      sess.updatedAtMs = Date.now();
      this.emit();
      void this.pollExternalTurn(sess.sessionId, p.id, true);
      return;
    }

    if (p.kind === 'error' && p.id) {
      this.flushBufferedDeltas();
      const sid = this.resolveExternalSessionIdForEvent(p.id, p.session_id);
      const sess = sid ? this.getExternalSession(sid) : null;
      if (!sess) return;
      const msg = humanizeUiError(
        { code: p.error_code, message: p.detail || p.error_detail || '本轮回答未能完成，请重试。' },
        '本轮回答未能完成（本机数据安全），请重试。',
      );
      this.failExternalTurn(sess.sessionId, p.id, msg, p.error_code || '', p.error_detail);
      return;
    }

    if (p.kind === 'builtin_delta' && p.session && p.turn && p.text) {
      const uiSid = this.backendToUiSession.get(p.session);
      if (!uiSid) return;
      const key = `${p.session}:${p.turn}`;
      const prev = this.pendingBuiltinDeltas.get(key);
      if (prev) prev.text += p.text;
      else this.pendingBuiltinDeltas.set(key, { session: p.session, turn: p.turn, text: p.text });
      this.scheduleDeltaFlush();
      return;
    }

    if (p.kind === 'builtin_done' && p.session && p.turn) {
      this.flushBufferedDeltas();
      const uiSid = this.backendToUiSession.get(p.session);
      const sess = uiSid ? this.getBuiltinSession(uiSid) : null;
      if (!sess) return;
      if (sess.session && sess.session.id === p.session) {
        sess.session = {
          ...sess.session,
          turns: sess.session.turns.map(t =>
            t.id === p.turn
              ? {
                  ...t,
                  state: p.state || t.state,
                  followups: p.followups?.length ? p.followups : t.followups,
                }
              : t,
          ),
        };
        sess.updatedAtMs = Date.now();
        this.emit();
      }
      void this.pollBuiltinSession(sess.sessionId);
    }
  }

  private resolveExternalSessionIdForEvent(turnId: string, eventSessionId?: string): string | null {
    const mapped = this.turnToSession.get(turnId);
    if (!mapped) return null;
    if (eventSessionId && eventSessionId !== mapped) {
      return null;
    }
    return mapped;
  }

  // -------------------------------------------------------------------------
  // External Agent Session Operations
  // -------------------------------------------------------------------------

  startExternalTurn(params: {
    sessionId: string;
    turnId: string;
    question: string;
    createdAtMs: number;
    backendId: string;
    model: string | null;
    harnessName: string;
    codexMode: CodexExecutionMode;
    existingMeta?: SavedChatSession | null;
    baseItems: ChatTimelineItem[];
  }): ChatEntry {
    const existing = this.getExternalSession(params.sessionId);
    const newEntry: ChatEntry = {
      id: params.turnId,
      question: params.question,
      pending: true,
      createdAtMs: params.createdAtMs,
      modelLabel: params.model || params.harnessName,
      message: {
        id: params.turnId,
        state: 'retrieving',
        detail: '',
        answer: null,
        markdown: null,
        execution_mode: params.codexMode,
        tool_steps: [],
        pending_approval: null,
        citations: [],
        query_revision: 1,
        can_adjust: false,
        scope_label: '',
      },
    };
    const nextItems: ChatTimelineItem[] = [
      ...params.baseItems.filter(it => it.id !== params.turnId),
      { kind: 'llm', id: params.turnId, createdAtMs: params.createdAtMs, entry: newEntry },
    ];
    const meta = params.existingMeta ?? existing?.existingMeta ?? null;
    const title = deriveSessionTitle(
      params.baseItems[0]?.kind === 'llm'
        ? params.baseItems[0].entry.question
        : params.baseItems[0]?.kind === 'local'
          ? params.baseItems[0].turn.question
          : params.question,
      meta?.title ?? existing?.title,
      meta?.custom_title,
    );

    const activeTurnIds = new Set(existing?.activeTurnIds ?? []);
    activeTurnIds.add(params.turnId);
    const streamedTurnIds = new Set(existing?.streamedTurnIds ?? []);
    streamedTurnIds.delete(params.turnId);
    const thinkingByTurn = { ...(existing?.thinkingByTurn ?? {}) };
    delete thinkingByTurn[params.turnId];

    const record: ExternalBgSession = {
      kind: 'external',
      sessionId: params.sessionId,
      title,
      backendId: params.backendId,
      model: params.model,
      harnessName: params.harnessName,
      existingMeta: meta,
      items: nextItems,
      thinkingByTurn,
      activeTurnIds,
      streamedTurnIds,
      updatedAtMs: params.createdAtMs,
      lastSavedSig: existing?.lastSavedSig ?? '',
    };

    this.sessions.set(params.sessionId, record);
    this.turnToSession.set(params.turnId, params.sessionId);
    this.unreadReady.delete(params.sessionId);
    this.syncPollerState();
    this.emit();
    return newEntry;
  }

  markExternalTurnAccepted(sessionId: string, turnId: string) {
    const sess = this.getExternalSession(sessionId);
    if (!sess) return;
    if (!sess.activeTurnIds.has(turnId)) return;
    this.turnToSession.set(turnId, sessionId);
    this.syncPollerState();
  }

  failExternalTurn(
    sessionId: string,
    turnId: string,
    message: string,
    errorCode?: string,
    errorDetail?: string,
  ) {
    const sess = this.getExternalSession(sessionId);
    if (!sess) return;
    const existingItem = sess.items.find(it => it.kind === 'llm' && it.id === turnId);
    if (
      existingItem?.kind === 'llm' &&
      (existingItem.entry.message.state === 'stopped' ||
        existingItem.entry.message.state === 'cancelled' ||
        existingItem.entry.closed ||
        (!sess.activeTurnIds.has(turnId) && !existingItem.entry.pending))
    ) {
      // Never overwrite an explicit user 停止生成 or already-terminal turn with a late rejection
      return;
    }
    const wasStreaming = sess.activeTurnIds.has(turnId);
    sess.activeTurnIds.delete(turnId);
    sess.streamedTurnIds.delete(turnId);
    const liveThink = sess.thinkingByTurn[turnId];
    if (turnId in sess.thinkingByTurn) {
      const nextThink = { ...sess.thinkingByTurn };
      delete nextThink[turnId];
      sess.thinkingByTurn = nextThink;
    }
    sess.items = sess.items.map(it =>
      it.kind === 'llm' && it.id === turnId
        ? {
            ...it,
            entry: {
              ...it.entry,
              pending: false,
              stopping: false,
              closed: true,
              message: {
                ...it.entry.message,
                state: 'failed',
                detail: message,
                error_code: errorCode || it.entry.message.error_code,
                error_detail: errorDetail || it.entry.message.error_detail,
                thinking_summary: it.entry.message.thinking_summary || (liveThink?.trim() ? liveThink : undefined),
                pending_approval: null,
                can_adjust: false,
              },
            },
          }
        : it,
    );
    sess.updatedAtMs = Date.now();
    if (wasStreaming && !this.isCurrentlyViewing(sessionId)) {
      this.unreadReady.add(sessionId);
    }
    this.syncPollerState();
    this.emit();
    void this.persistExternalSession(sess);
    this.pruneIdleSessions();
  }

  stopExternalTurn(sessionId: string, turnId: string) {
    const sess = this.getExternalSession(sessionId);
    if (sess) {
      sess.activeTurnIds.delete(turnId);
      sess.streamedTurnIds.delete(turnId);
      const liveThink = sess.thinkingByTurn[turnId];
      if (turnId in sess.thinkingByTurn) {
        const nextThink = { ...sess.thinkingByTurn };
        delete nextThink[turnId];
        sess.thinkingByTurn = nextThink;
      }
      sess.items = sess.items.map(it =>
        it.kind === 'llm' && it.id === turnId
          ? {
              ...it,
              entry: {
                ...it.entry,
                pending: false,
                stopping: false,
                closed: true,
                message: {
                  ...it.entry.message,
                  state: 'stopped',
                  detail: it.entry.message.markdown ? '已保留已生成的部分内容。' : '已停止本次生成。',
                  thinking_summary: it.entry.message.thinking_summary || (liveThink?.trim() ? liveThink : undefined),
                  pending_approval: null,
                  can_adjust: false,
                },
              },
            }
          : it,
      );
      sess.updatedAtMs = Date.now();
      this.syncPollerState();
      this.emit();
      void this.persistExternalSession(sess);
    }
    void this.requestFn({ kind: 'chat_close', id: turnId }).catch(() => {});
  }

  updateExternalTurnMessage(sessionId: string, turnId: string, message: ChatMessage) {
    const sess = this.getExternalSession(sessionId);
    if (!sess) return;
    const stillPending = CHAT_PENDING_STATES.includes(message.state);
    if (!stillPending) {
      sess.activeTurnIds.delete(turnId);
      sess.streamedTurnIds.delete(turnId);
    }
    sess.items = sess.items.map(it =>
      it.kind === 'llm' && it.id === turnId
        ? {
            ...it,
            entry: {
              ...it.entry,
              message,
              pending: stillPending,
            },
          }
        : it,
    );
    sess.updatedAtMs = Date.now();
    this.syncPollerState();
    this.emit();
    if (!stillPending) {
      void this.persistExternalSession(sess);
    }
  }

  syncExternalItemsFromPane(
    sessionId: string,
    items: ChatTimelineItem[],
    meta?: {
      backendId: string;
      model: string | null;
      harnessName: string;
      existingMeta?: SavedChatSession | null;
    },
  ) {
    const existing = this.getExternalSession(sessionId);
    if (!existing) {
      if (!items.length || !meta) return;
      const firstQ =
        items[0].kind === 'llm' ? items[0].entry.question : items[0].turn.question;
      this.sessions.set(sessionId, {
        kind: 'external',
        sessionId,
        title: deriveSessionTitle(firstQ, meta.existingMeta?.title, meta.existingMeta?.custom_title),
        backendId: meta.backendId,
        model: meta.model,
        harnessName: meta.harnessName,
        existingMeta: meta.existingMeta ?? null,
        items,
        thinkingByTurn: {},
        activeTurnIds: new Set(),
        streamedTurnIds: new Set(),
        updatedAtMs: Date.now(),
        lastSavedSig: '',
      });
      this.emit();
      return;
    }
    existing.items = items;
    if (meta?.existingMeta) existing.existingMeta = meta.existingMeta;
    existing.updatedAtMs = Date.now();
    this.emit();
  }

  // -------------------------------------------------------------------------
  // Built-in Pi Session Operations
  // -------------------------------------------------------------------------

  startBuiltinPendingTurn(params: {
    sessionId: string;
    backendSessionId: string | null;
    question: string;
    model: string | null;
    existingMeta?: SavedChatSession | null;
    adoptedPrefixTurns: SavedChatTurn[];
    localTurns: LocalCardTurn[];
    turnTimes: Record<string, number>;
    session: BuiltinSession | null;
  }) {
    const existing = this.getBuiltinSession(params.sessionId);
    const meta = params.existingMeta ?? existing?.existingMeta ?? null;
    const firstQ =
      params.adoptedPrefixTurns[0]?.question ||
      params.session?.turns[0]?.question ||
      params.localTurns[0]?.question ||
      params.question;
    const record: BuiltinBgSession = {
      kind: 'builtin',
      sessionId: params.sessionId,
      backendSessionId: params.backendSessionId ?? existing?.backendSessionId ?? null,
      title: deriveSessionTitle(firstQ, meta?.title ?? existing?.title, meta?.custom_title),
      model: params.model,
      existingMeta: meta,
      adoptedPrefixTurns: [...params.adoptedPrefixTurns],
      localTurns: [...params.localTurns],
      turnTimes: { ...(existing?.turnTimes ?? {}), ...params.turnTimes },
      session: params.session ?? existing?.session ?? null,
      interruptedTurn: null,
      optimisticQuestion: params.question,
      optimisticPending: true,
      streamedTurnIds: new Set(existing?.streamedTurnIds ?? []),
      updatedAtMs: Date.now(),
      lastSavedSig: existing?.lastSavedSig ?? '',
    };
    this.sessions.set(params.sessionId, record);
    if (record.backendSessionId) {
      this.backendToUiSession.set(record.backendSessionId, params.sessionId);
    }
    this.unreadReady.delete(params.sessionId);
    this.syncPollerState();
    this.emit();
  }

  syncBuiltinSession(params: {
    sessionId: string;
    session: BuiltinSession;
    model: string | null;
    existingMeta?: SavedChatSession | null;
    adoptedPrefixTurns?: SavedChatTurn[];
    localTurns?: LocalCardTurn[];
    turnTimes?: Record<string, number>;
    interruptedTurn?: InterruptedBuiltinTurn | null;
  }) {
    const existing = this.getBuiltinSession(params.sessionId);
    const wasStreaming = existing ? isSessionStreaming(existing) : false;
    const streamed = existing?.streamedTurnIds ?? new Set<string>();
    const mergedTurns = existing?.session && existing.session.id === params.session.id
      ? mergeBuiltinTurnsPreservingStream(existing.session, params.session, streamed)
      : params.session.turns;
    const mergedSession: BuiltinSession = { ...params.session, turns: mergedTurns };
    const turnTimes: Record<string, number> = {
      ...(existing?.turnTimes ?? {}),
      ...(params.turnTimes ?? {}),
    };
    const now = Date.now();
    for (const t of mergedSession.turns) {
      if (!turnTimes[t.id]) turnTimes[t.id] = now;
    }

    const meta = params.existingMeta ?? existing?.existingMeta ?? null;
    const prefixTurns = params.adoptedPrefixTurns ?? existing?.adoptedPrefixTurns ?? [];
    const localTurns = params.localTurns ?? existing?.localTurns ?? [];
    const firstQ =
      prefixTurns[0]?.question ||
      mergedSession.turns[0]?.question ||
      localTurns[0]?.question ||
      existing?.optimisticQuestion ||
      '新会话';

    const record: BuiltinBgSession = {
      kind: 'builtin',
      sessionId: params.sessionId,
      backendSessionId: mergedSession.id,
      title: deriveSessionTitle(firstQ, meta?.title ?? existing?.title, meta?.custom_title),
      model: params.model,
      existingMeta: meta,
      adoptedPrefixTurns: [...prefixTurns],
      localTurns: [...localTurns],
      turnTimes,
      session: mergedSession,
      interruptedTurn: params.interruptedTurn !== undefined ? params.interruptedTurn : (existing?.interruptedTurn ?? null),
      optimisticQuestion: null,
      optimisticPending: false,
      streamedTurnIds: streamed,
      updatedAtMs: now,
      lastSavedSig: existing?.lastSavedSig ?? '',
    };

    this.sessions.set(params.sessionId, record);
    this.backendToUiSession.set(mergedSession.id, params.sessionId);

    const nowStreaming = isSessionStreaming(record);
    if (wasStreaming && !nowStreaming && !this.isCurrentlyViewing(params.sessionId)) {
      this.unreadReady.add(params.sessionId);
    }

    this.syncPollerState();
    this.emit();

    if (!nowStreaming) {
      void this.persistBuiltinSession(record);
      this.pruneIdleSessions();
    }
  }

  failBuiltinPending(sessionId: string, interruptedTurn: InterruptedBuiltinTurn | null) {
    const sess = this.getBuiltinSession(sessionId);
    if (!sess) return;
    const wasStreaming = isSessionStreaming(sess);
    sess.optimisticPending = false;
    sess.optimisticQuestion = null;
    if (interruptedTurn) sess.interruptedTurn = interruptedTurn;
    sess.updatedAtMs = Date.now();
    if (wasStreaming && !isSessionStreaming(sess) && !this.isCurrentlyViewing(sessionId)) {
      this.unreadReady.add(sessionId);
    }
    this.syncPollerState();
    this.emit();
    if (!isSessionStreaming(sess)) {
      void this.persistBuiltinSession(sess);
      this.pruneIdleSessions();
    }
  }

  deleteSession(sessionId: string) {
    const sess = this.sessions.get(sessionId);
    if (sess) {
      if (sess.kind === 'external') {
        for (const turnId of sess.activeTurnIds) {
          this.turnToSession.delete(turnId);
          void this.requestFn({ kind: 'chat_close', id: turnId }).catch(() => {});
        }
        for (const it of sess.items) {
          this.turnToSession.delete(it.id);
        }
      } else if (sess.backendSessionId) {
        const backendId = sess.backendSessionId;
        this.backendToUiSession.delete(backendId);
        const lastTurn = sess.session?.turns.at(-1);
        if (sess.session?.busy && lastTurn?.query_scope) {
          void this.requestFn({
            kind: 'cancel_builtin_session',
            session: backendId,
            expected: { turn: lastTurn.id, scope_revision: lastTurn.query_scope.revision },
          }).catch(() => {});
        }
        void this.requestFn({ kind: 'close_builtin_session', session: backendId }).catch(() => {});
      }
      this.sessions.delete(sessionId);
    }
    this.unreadReady.delete(sessionId);
    this.syncPollerState();
    this.emit();
  }

  notifyGlobalStopped(stopped: boolean) {
    if (!stopped) return;
    void this.pollAllActiveSessions();
  }

  // -------------------------------------------------------------------------
  // Background Poller & Auto-Persistence
  // -------------------------------------------------------------------------

  private syncPollerState() {
    let anyStreaming = false;
    for (const s of this.sessions.values()) {
      if (isSessionStreaming(s)) {
        anyStreaming = true;
        break;
      }
    }
    if (anyStreaming && !this.pollTimer) {
      this.pollTimer = setInterval(() => {
        void this.pollAllActiveSessions();
      }, this.pollIntervalMs);
    } else if (!anyStreaming && this.pollTimer) {
      this.stopPoller();
    }
  }

  private stopPoller() {
    if (this.pollTimer) {
      clearInterval(this.pollTimer);
      this.pollTimer = null;
    }
  }

  async pollAllActiveSessions() {
    const jobs: Promise<void>[] = [];
    for (const sess of this.sessions.values()) {
      if (sess.kind === 'external') {
        for (const turnId of Array.from(sess.activeTurnIds)) {
          jobs.push(this.pollExternalTurn(sess.sessionId, turnId, false));
        }
      } else if (sess.backendSessionId && (sess.session?.busy || sess.optimisticPending)) {
        jobs.push(this.pollBuiltinSession(sess.sessionId));
      }
    }
    if (jobs.length) {
      await Promise.allSettled(jobs);
    }
  }

  private async pollExternalTurn(sessionId: string, turnId: string, forceFinal: boolean) {
    const readKey = `ext:${turnId}`;
    if (this.inFlightReads.has(readKey)) return;
    const sess = this.getExternalSession(sessionId);
    if (!sess) return;
    if (!forceFinal && !sess.activeTurnIds.has(turnId)) return;

    this.inFlightReads.add(readKey);
    try {
      const v = await this.requestFn({ kind: 'chat_read', id: turnId });
      if (v.kind !== 'chat_message' || v.message.id !== turnId) {
        throw Error('回答标记不匹配。');
      }
      readAnswerAst(v.message.answer, v.message.citations);
      const currentSess = this.getExternalSession(sessionId);
      if (!currentSess) return;

      const isTerminal = !CHAT_PENDING_STATES.includes(v.message.state);
      const wasActive = currentSess.activeTurnIds.has(turnId);
      let changed = false;

      currentSess.items = currentSess.items.map(it => {
        if (it.kind !== 'llm' || it.id !== turnId || it.entry.closed || it.entry.stopping) return it;
        if (it.entry.message.query_revision > v.message.query_revision) return it;
        changed = true;
        const isStillPending = !isTerminal;
        const localMd = it.entry.message.markdown;
        const keepLiveStream =
          isStillPending && (this.isTauriFn() || currentSess.streamedTurnIds.has(turnId));
        const nextMd = keepLiveStream ? localMd : v.message.markdown;
        const liveThink = currentSess.thinkingByTurn[turnId];
        const nextThinking = v.message.thinking_summary?.trim()
          ? v.message.thinking_summary
          : liveThink?.trim()
            ? liveThink
            : it.entry.message.thinking_summary;
        const nextFollowups =
          v.message.followups?.length
            ? v.message.followups
            : it.entry.message.followups;
        return {
          ...it,
          entry: {
            ...it.entry,
            pending: isStillPending,
            message: {
              ...v.message,
              markdown: nextMd,
              thinking_summary: nextThinking,
              followups: nextFollowups,
            },
          },
        };
      });

      if (isTerminal) {
        currentSess.activeTurnIds.delete(turnId);
        currentSess.streamedTurnIds.delete(turnId);
        if (turnId in currentSess.thinkingByTurn) {
          const copy = { ...currentSess.thinkingByTurn };
          delete copy[turnId];
          currentSess.thinkingByTurn = copy;
        }
        if (wasActive && !this.isCurrentlyViewing(sessionId)) {
          this.unreadReady.add(sessionId);
        }
      }

      if (changed || isTerminal) {
        currentSess.updatedAtMs = Date.now();
        this.syncPollerState();
        this.emit();
      }
      if (isTerminal) {
        await this.persistExternalSession(currentSess);
        this.pruneIdleSessions();
      }
    } catch (e) {
      const currentSess = this.getExternalSession(sessionId);
      if (!currentSess || !currentSess.activeTurnIds.has(turnId)) return;
      const msg = humanizeUiError(e, '对话读取暂时中断，请重试。');
      currentSess.activeTurnIds.delete(turnId);
      currentSess.streamedTurnIds.delete(turnId);
      currentSess.items = currentSess.items.map(it =>
        it.kind === 'llm' && it.id === turnId && !it.entry.closed && !it.entry.stopping
          ? {
              ...it,
              entry: {
                ...it.entry,
                pending: false,
                message: {
                  ...it.entry.message,
                  state: 'unavailable',
                  detail: msg,
                  pending_approval: null,
                  can_adjust: false,
                },
              },
            }
          : it,
      );
      currentSess.updatedAtMs = Date.now();
      if (!this.isCurrentlyViewing(sessionId)) {
        this.unreadReady.add(sessionId);
      }
      this.syncPollerState();
      this.emit();
      await this.persistExternalSession(currentSess);
      this.pruneIdleSessions();
    } finally {
      this.inFlightReads.delete(readKey);
    }
  }

  private async pollBuiltinSession(sessionId: string) {
    const sess = this.getBuiltinSession(sessionId);
    if (!sess?.backendSessionId) return;
    const backendId = sess.backendSessionId;
    const readKey = `builtin:${backendId}`;
    if (this.inFlightReads.has(readKey)) return;

    this.inFlightReads.add(readKey);
    try {
      const v = await this.requestFn({ kind: 'get_builtin_session', session: backendId });
      if (v.kind !== 'builtin_session') return;
      const latest = this.getBuiltinSession(sessionId);
      if (!latest || latest.backendSessionId !== backendId) return;
      if (latest.session && v.session.snapshot_revision < latest.session.snapshot_revision) return;
      this.syncBuiltinSession({
        sessionId,
        session: v.session,
        model: latest.model,
      });
    } catch {
      // keep polling on transient read errors; user can always retry/cancel
    } finally {
      this.inFlightReads.delete(readKey);
    }
  }

  private async persistExternalSession(sess: ExternalBgSession) {
    const turns = serializeTimelineItems(sess.items, sess.model || sess.harnessName);
    if (!turns.length) return;
    const sig = computeSavedSig(sess.sessionId, turns);
    if (sig === sess.lastSavedSig) return;
    sess.lastSavedSig = sig;
    const defaultTitle = deriveSessionTitle(
      turns[0]?.question || sess.title,
      sess.existingMeta?.title,
      sess.existingMeta?.custom_title,
    );
    const saved = preserveSessionMeta(
      sess.existingMeta ?? undefined,
      sess.sessionId,
      defaultTitle,
      sess.backendId,
      sess.model,
      turns,
    );
    try {
      const v = await this.requestFn({ kind: 'save_chat_session', session: saved });
      if (v.kind === 'chat_sessions') {
        sess.existingMeta = v.sessions.find(s => s.id === sess.sessionId) ?? saved;
        this.onSessionsSyncedCb?.(v.sessions);
      }
    } catch {
      sess.lastSavedSig = '';
    }
  }

  private async persistBuiltinSession(sess: BuiltinBgSession) {
    const builtinSaved = buildBuiltinSavedTurns(
      sess.session?.turns ?? [],
      sess.turnTimes,
      sess.model,
      sess.interruptedTurn,
    );
    const liveTurns = [...builtinSaved, ...sess.localTurns];
    if (!liveTurns.length && !sess.adoptedPrefixTurns.length) return;
    const turns = mergeBuiltinSessionTurns(sess.adoptedPrefixTurns, builtinSaved, sess.localTurns);
    if (!turns.length) return;
    const sig = computeSavedSig(sess.sessionId, turns);
    if (sig === sess.lastSavedSig) return;
    sess.lastSavedSig = sig;
    const defaultTitle = deriveSessionTitle(
      turns[0]?.question || sess.title,
      sess.existingMeta?.title,
      sess.existingMeta?.custom_title,
    );
    const saved = preserveSessionMeta(
      sess.existingMeta ?? undefined,
      sess.sessionId,
      defaultTitle,
      'builtin_pi',
      sess.model,
      turns,
    );
    try {
      const v = await this.requestFn({ kind: 'save_chat_session', session: saved });
      if (v.kind === 'chat_sessions') {
        sess.existingMeta = v.sessions.find(s => s.id === sess.sessionId) ?? saved;
        this.onSessionsSyncedCb?.(v.sessions);
      }
    } catch {
      sess.lastSavedSig = '';
    }
  }

  private pruneIdleSessions() {
    const idle: AnyBgSession[] = [];
    for (const s of this.sessions.values()) {
      if (!isSessionStreaming(s) && s.sessionId !== this.viewedSessionId) {
        idle.push(s);
      }
    }
    if (idle.length <= MAX_RETAINED_IDLE_SESSIONS) return;
    idle.sort((a, b) => a.updatedAtMs - b.updatedAtMs);
    const toRemove = idle.slice(0, idle.length - MAX_RETAINED_IDLE_SESSIONS);
    for (const s of toRemove) {
      if (s.kind === 'external') {
        for (const it of s.items) {
          if (this.turnToSession.get(it.id) === s.sessionId) {
            this.turnToSession.delete(it.id);
          }
        }
      } else if (s.backendSessionId) {
        if (this.backendToUiSession.get(s.backendSessionId) === s.sessionId) {
          this.backendToUiSession.delete(s.backendSessionId);
        }
      }
      this.sessions.delete(s.sessionId);
    }
  }

  private emit() {
    const streamingIds = new Set<string>();
    const liveSessions: LiveSidebarSessionSummary[] = [];

    for (const s of this.sessions.values()) {
      const streaming = isSessionStreaming(s);
      if (streaming) streamingIds.add(s.sessionId);

      // Emit sidebar summary for every streaming session AND any newly completed session not yet synced out
      if (streaming || this.unreadReady.has(s.sessionId)) {
        if (s.kind === 'external') {
          liveSessions.push({
            id: s.sessionId,
            title: s.title,
            backend: s.backendId,
            model: s.model,
            updated_at_ms: s.updatedAtMs,
            pinned: s.existingMeta?.pinned,
            custom_title: s.existingMeta?.custom_title,
            source: s.existingMeta?.source ?? null,
            turns: serializeTimelineItems(s.items, s.model || s.harnessName),
            streaming,
          });
        } else {
          const builtinSaved = buildBuiltinSavedTurns(
            s.session?.turns ?? [],
            s.turnTimes,
            s.model,
            s.interruptedTurn,
          );
          liveSessions.push({
            id: s.sessionId,
            title: s.title,
            backend: 'builtin_pi',
            model: s.model,
            updated_at_ms: s.updatedAtMs,
            pinned: s.existingMeta?.pinned,
            custom_title: s.existingMeta?.custom_title,
            source: s.existingMeta?.source ?? null,
            turns: mergeBuiltinSessionTurns(s.adoptedPrefixTurns, builtinSaved, s.localTurns),
            streaming,
          });
        }
      }
    }

    this.version += 1;
    this.snapshot = {
      version: this.version,
      liveSessions,
      streamingSessionIds: streamingIds,
      unreadReadySessionIds: new Set(this.unreadReady),
    };
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export const chatBackgroundStore = new ChatBackgroundStore();

export function useChatBackgroundSnapshot(): ChatBackgroundSnapshot {
  return useSyncExternalStore(
    chatBackgroundStore.subscribe,
    chatBackgroundStore.getSnapshot,
    chatBackgroundStore.getSnapshot,
  );
}
