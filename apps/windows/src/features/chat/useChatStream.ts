import { useCallback, useEffect, useRef, useState, type DragEvent } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  CodexToolStep,
  CrossModalEvidenceItem,
  CrossModalLink,
  DecisionEvolution,
  OpenCommitment,
} from '../../bridge';

export type ChatStreamEvent =
  | { kind: 'delta'; id: string; session_id?: string; text: string }
  | { kind: 'thinking_delta'; id: string; session_id?: string; delta?: string; text?: string }
  | { kind: 'step'; id: string; session_id?: string; step: CodexToolStep }
  | { kind: 'status'; id: string; session_id?: string; state: string; detail?: string }
  | {
      kind: 'done';
      id: string;
      session_id?: string;
      state: string;
      followups?: string[];
      cross_modal_evidence?: CrossModalEvidenceItem[];
      cross_modal_links?: CrossModalLink[];
      decision_evolutions?: DecisionEvolution[];
      open_commitments?: OpenCommitment[];
    }
  | {
      kind: 'error';
      id: string;
      session_id?: string;
      state?: string;
      detail?: string;
      error_code?: string;
      error_detail?: string;
    }
  | { kind: 'builtin_delta'; session: string; turn: string; text: string }
  | { kind: 'builtin_done'; session: string; turn: string; state: string; followups?: string[] };

export function useExternalChatStream(handlers: {
  onDelta: (id: string, chunk: string) => void;
  onDeltaSignal?: (id: string) => void;
  onThinkingDelta?: (id: string, chunk: string) => void;
  onStep?: (id: string, step: CodexToolStep) => void;
  onStatus?: (id: string, state: string, detail?: string) => void;
  onDone?: (id: string, state: string) => void;
}) {
  const ref = useRef(handlers);
  ref.current = handlers;

  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    const buffers = new Map<string, string>();
    const thinkingBuffers = new Map<string, string>();
    let rafId: number | null = null;

    const flush = () => {
      rafId = null;
      if (!alive) return;
      if (thinkingBuffers.size > 0) {
        for (const [id, chunk] of thinkingBuffers.entries()) {
          if (chunk) ref.current.onThinkingDelta?.(id, chunk);
        }
        thinkingBuffers.clear();
      }
      if (buffers.size > 0) {
        for (const [id, chunk] of buffers.entries()) {
          if (chunk) ref.current.onDelta(id, chunk);
        }
        buffers.clear();
      }
    };

    let unlisten: (() => void) | null = null;
    void listen<ChatStreamEvent>('memoweave-chat-stream', event => {
      if (!alive) return;
      const p = event.payload;
      if (!p) return;
      if (p.kind === 'delta' && p.id && p.text) {
        ref.current.onDeltaSignal?.(p.id);
        buffers.set(p.id, (buffers.get(p.id) ?? '') + p.text);
        if (rafId === null) rafId = window.requestAnimationFrame(flush);
      } else if (p.kind === 'thinking_delta' && p.id) {
        const chunk = p.delta ?? p.text ?? '';
        if (chunk) {
          thinkingBuffers.set(p.id, (thinkingBuffers.get(p.id) ?? '') + chunk);
          if (rafId === null) rafId = window.requestAnimationFrame(flush);
        }
      } else if (p.kind === 'step' && p.id && p.step) {
        ref.current.onStep?.(p.id, p.step);
      } else if (p.kind === 'status' && p.id) {
        ref.current.onStatus?.(p.id, p.state, p.detail);
      } else if (p.kind === 'done' && p.id) {
        if (rafId !== null) {
          window.cancelAnimationFrame(rafId);
          flush();
        }
        ref.current.onDone?.(p.id, p.state);
      }
    }).then(fn => {
      if (alive) unlisten = fn;
      else fn();
    }).catch(() => {});

    return () => {
      alive = false;
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      unlisten?.();
    };
  }, []);
}

export function useBuiltinChatStream(
  onDelta: (sessionId: string, turnId: string, chunk: string) => void,
  onDeltaSignal?: (sessionId: string, turnId: string) => void,
) {
  const ref = useRef({ onDelta, onDeltaSignal });
  ref.current = { onDelta, onDeltaSignal };

  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    const buffers = new Map<string, { session: string; turn: string; text: string }>();
    let rafId: number | null = null;

    const flush = () => {
      rafId = null;
      if (!alive || buffers.size === 0) return;
      for (const item of buffers.values()) {
        if (item.text) ref.current.onDelta(item.session, item.turn, item.text);
      }
      buffers.clear();
    };

    let unlisten: (() => void) | null = null;
    void listen<ChatStreamEvent>('memoweave-chat-stream', event => {
      if (!alive) return;
      const p = event.payload;
      if (p?.kind === 'builtin_delta' && p.session && p.turn && p.text) {
        ref.current.onDeltaSignal?.(p.session, p.turn);
        const key = `${p.session}:${p.turn}`;
        const prev = buffers.get(key);
        if (prev) prev.text += p.text;
        else buffers.set(key, { session: p.session, turn: p.turn, text: p.text });
        if (rafId === null) rafId = window.requestAnimationFrame(flush);
      }
    }).then(fn => {
      if (alive) unlisten = fn;
      else fn();
    }).catch(() => {});

    return () => {
      alive = false;
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      unlisten?.();
    };
  }, []);
}

export function useNativeDragState(active: boolean, onDragging: (dragging: boolean) => void) {
  const ref = useRef(onDragging);
  ref.current = onDragging;

  useEffect(() => {
    if (!active || !isTauri()) return;
    let alive = true;
    let unlisten: (() => void) | null = null;
    void listen<{ dragging?: boolean }>('memoweave-drag-state', event => {
      if (alive) ref.current(Boolean(event.payload?.dragging));
    }).then(fn => {
      if (alive) unlisten = fn;
      else fn();
    }).catch(() => {});
    return () => {
      alive = false;
      ref.current(false);
      unlisten?.();
    };
  }, [active]);
}

function hasFileDragPayload(e: DragEvent<HTMLElement>): boolean {
  const dt = e.dataTransfer;
  if (!dt) return true;
  if (dt.files && dt.files.length > 0) return true;
  if (dt.types && Array.from(dt.types).some(t => t === 'Files' || t === 'application/x-moz-file')) return true;
  if (dt.items && Array.from(dt.items).some(i => i.kind === 'file')) return true;
  // Some synthetic drag events omit types; treat empty types as file drag so overlay previews still work
  return !dt.types || dt.types.length === 0;
}

/**
 * Bulletproof drag-and-drop overlay state across both HTML5 DataTransfer drags
 * and Tauri native OS file drags. Always resets cleanly on drop, dragend, blur,
 * Escape, pointerdown, visibility change, session/theme switch, or idle timeout.
 */
export function useDropOverlay(active: boolean, resetKey: string) {
  const [htmlDragging, setHtmlDragging] = useState(false);
  const [nativeDragging, setNativeDragging] = useState(false);
  const dragDepth = useRef(0);
  const idleTimer = useRef<number | null>(null);

  const clearIdleTimer = useCallback(() => {
    if (idleTimer.current !== null) {
      window.clearTimeout(idleTimer.current);
      idleTimer.current = null;
    }
  }, []);

  const reset = useCallback(() => {
    dragDepth.current = 0;
    clearIdleTimer();
    setHtmlDragging(false);
    setNativeDragging(false);
  }, [clearIdleTimer]);

  const armIdleFailsafe = useCallback(() => {
    clearIdleTimer();
    idleTimer.current = window.setTimeout(() => {
      idleTimer.current = null;
      dragDepth.current = 0;
      setHtmlDragging(false);
    }, 1200);
  }, [clearIdleTimer]);

  useNativeDragState(active, dragging => {
    if (dragging) {
      setNativeDragging(true);
    } else {
      reset();
    }
  });

  // Always tear down when pane deactivates or session/theme changes
  useEffect(() => {
    reset();
  }, [active, resetKey, reset]);

  const draggingOver = active && (htmlDragging || nativeDragging);

  // Global bulletproof teardown whenever overlay is visible
  useEffect(() => {
    if (!draggingOver) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') reset();
    };
    const onVisibility = () => {
      if (document.hidden) reset();
    };
    const onWindowDrop = () => reset();
    const onDragEnd = () => reset();
    const onBlur = () => reset();
    const onPointerDown = () => reset();

    window.addEventListener('drop', onWindowDrop);
    window.addEventListener('dragend', onDragEnd);
    window.addEventListener('blur', onBlur);
    window.addEventListener('pointerdown', onPointerDown, true);
    window.addEventListener('mousedown', onPointerDown, true);
    window.addEventListener('keydown', onKey, true);
    document.addEventListener('visibilitychange', onVisibility);

    return () => {
      window.removeEventListener('drop', onWindowDrop);
      window.removeEventListener('dragend', onDragEnd);
      window.removeEventListener('blur', onBlur);
      window.removeEventListener('pointerdown', onPointerDown, true);
      window.removeEventListener('mousedown', onPointerDown, true);
      window.removeEventListener('keydown', onKey, true);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [draggingOver, reset]);

  useEffect(() => clearIdleTimer, [clearIdleTimer]);

  const onDragEnter = useCallback(
    (e: DragEvent<HTMLElement>) => {
      if (!hasFileDragPayload(e)) return;
      e.preventDefault();
      dragDepth.current += 1;
      setHtmlDragging(true);
      armIdleFailsafe();
    },
    [armIdleFailsafe],
  );

  const onDragOver = useCallback(
    (e: DragEvent<HTMLElement>) => {
      if (!hasFileDragPayload(e)) return;
      e.preventDefault();
      setHtmlDragging(true);
      armIdleFailsafe();
    },
    [armIdleFailsafe],
  );

  const onDragLeave = useCallback(
    (e: DragEvent<HTMLElement>) => {
      e.preventDefault();
      dragDepth.current = Math.max(0, dragDepth.current - 1);
      const related = e.relatedTarget as Node | null;
      const leftContainer = !related || !e.currentTarget.contains(related);
      const outOfBounds =
        e.clientX <= 0 ||
        e.clientY <= 0 ||
        e.clientX >= window.innerWidth ||
        e.clientY >= window.innerHeight;
      if (dragDepth.current === 0 || leftContainer || outOfBounds) {
        reset();
      }
    },
    [reset],
  );

  return {
    draggingOver,
    reset,
    dragHandlers: {
      onDragEnter,
      onDragOver,
      onDragLeave,
    },
  };
}
