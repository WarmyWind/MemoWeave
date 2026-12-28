import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type UIEvent,
} from 'react';
import { ArrowDown, ArrowLeft, Plus, Upload } from 'lucide-react';
import type { DynamicChatStarter } from './chatDynamicStarters';
import { ChatStarterGrid, ChatWelcomeHero } from './ChatWelcomeHero';

export function computeStickyScrollAtBottom(
  scrollHeight: number,
  scrollTop: number,
  clientHeight: number,
  threshold = 48,
): boolean {
  return scrollHeight - scrollTop - clientHeight <= threshold;
}

export interface StickyScrollTransition {
  following: boolean;
  atLatest: boolean;
  smoothJumping: boolean;
  ignoredDuringSmoothJump: boolean;
}

export function resolveStickyScrollState(input: {
  scrollHeight: number;
  scrollTop: number;
  clientHeight: number;
  lastScrollTop: number;
  smoothJumping: boolean;
  threshold?: number;
}): StickyScrollTransition {
  const threshold = input.threshold ?? 48;
  const remaining = Math.max(0, input.scrollHeight - input.scrollTop - input.clientHeight);
  const at = remaining <= threshold;
  const scrolledUp = input.scrollTop < input.lastScrollTop - 2;
  // Only detach on an upward scrollTop delta when genuinely away from the bottom (> 4px).
  // When content shrinks while pinned at the bottom (e.g., Scheme 2A trace auto-collapse or
  // switching to a shorter thread), Chromium clamps scrollTop downward while remaining <= 2px.
  if (scrolledUp && remaining > 4) {
    return {
      following: false,
      atLatest: false,
      smoothJumping: false,
      ignoredDuringSmoothJump: false,
    };
  }
  if (input.smoothJumping && !at) {
    return {
      following: true,
      atLatest: true,
      smoothJumping: true,
      ignoredDuringSmoothJump: true,
    };
  }
  return {
    following: at,
    atLatest: at,
    smoothJumping: at ? false : input.smoothJumping,
    ignoredDuringSmoothJump: false,
  };
}

export function useStickyAutoScroll(
  active: boolean,
  session: string | undefined,
  turn: string | undefined,
  change: unknown,
) {
  const ref = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const smoothJumpingRef = useRef(false);
  const smoothTimerRef = useRef<number | null>(null);
  const lastScrollTopRef = useRef(0);
  const activeRef = useRef(active);
  activeRef.current = active;
  const previous = useRef(`${session}:${turn}`);
  const [atLatest, setAtLatest] = useState(true);

  const hasSelection = () => window.getSelection()?.isCollapsed === false;

  const pinToBottom = (smooth = false) => {
    const el = ref.current;
    if (!el) return;
    if (smoothTimerRef.current !== null) {
      window.clearTimeout(smoothTimerRef.current);
      smoothTimerRef.current = null;
    }
    const reduced =
      typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (smooth && !reduced && typeof el.scrollTo === 'function') {
      smoothJumpingRef.current = true;
      el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
      smoothTimerRef.current = window.setTimeout(() => {
        smoothJumpingRef.current = false;
        smoothTimerRef.current = null;
      }, 650);
    } else {
      smoothJumpingRef.current = false;
      el.scrollTop = el.scrollHeight;
      lastScrollTopRef.current = el.scrollTop;
    }
  };

  useEffect(
    () => () => {
      if (smoothTimerRef.current !== null) window.clearTimeout(smoothTimerRef.current);
    },
    [],
  );

  function jump() {
    const el = ref.current;
    if (!el) return;
    const sel = window.getSelection();
    if (sel?.anchorNode && el.contains(sel.anchorNode)) sel.removeAllRanges();
    following.current = true;
    setAtLatest(true);
    pinToBottom(true);
  }

  function onScroll(event: UIEvent<HTMLDivElement>) {
    const el = event.currentTarget;
    const prevTop = lastScrollTopRef.current;
    lastScrollTopRef.current = el.scrollTop;
    const next = resolveStickyScrollState({
      scrollHeight: el.scrollHeight,
      scrollTop: el.scrollTop,
      clientHeight: el.clientHeight,
      lastScrollTop: prevTop,
      smoothJumping: smoothJumpingRef.current,
    });
    if (!next.smoothJumping && smoothTimerRef.current !== null) {
      window.clearTimeout(smoothTimerRef.current);
      smoothTimerRef.current = null;
    }
    smoothJumpingRef.current = next.smoothJumping;
    if (next.ignoredDuringSmoothJump) return;
    following.current = next.following;
    setAtLatest(next.atLatest);
  }

  useLayoutEffect(() => {
    const identity = `${session}:${turn}`;
    if (previous.current !== identity) {
      previous.current = identity;
      following.current = true;
      setAtLatest(true);
    }
    if (active && following.current && !hasSelection()) {
      pinToBottom(false);
    }
  }, [active, session, turn, change]);

  // Keep viewport smoothly pinned at bottom as progressive typewriter reveal wraps new lines
  useEffect(() => {
    const el = ref.current;
    const inner = el?.firstElementChild;
    if (!el || !inner || typeof ResizeObserver === 'undefined') return undefined;
    const ro = new ResizeObserver(() => {
      if (activeRef.current && following.current && !hasSelection()) {
        pinToBottom(false);
      }
    });
    ro.observe(inner);
    return () => ro.disconnect();
  }, [session]);

  useEffect(() => {
    const onSelection = () => {
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed && sel.anchorNode && ref.current?.contains(sel.anchorNode)) {
        following.current = false;
        setAtLatest(false);
      }
    };
    document.addEventListener('selectionchange', onSelection);
    return () => document.removeEventListener('selectionchange', onSelection);
  }, []);

  return { ref, atLatest, onScroll, jump };
}

export function ScrollToBottomPill({
  visible,
  streaming = false,
  onJump,
}: {
  visible: boolean;
  streaming?: boolean;
  onJump: () => void;
}) {
  if (!visible) return null;
  return (
    <div className="scroll-latest-wrap" data-streaming={streaming ? 'true' : undefined}>
      <button
        type="button"
        className="builtin-latest"
        data-testid="scroll-to-bottom-pill"
        data-streaming={streaming ? 'true' : undefined}
        onClick={onJump}
        aria-label={streaming ? '正在生成回答，点击回到底部查看最新内容' : '回到底部最新消息'}
      >
        {streaming && <span className="scroll-latest-live-dot" aria-hidden="true" />}
        <ArrowDown size={13} strokeWidth={2} aria-hidden="true" />
        <span>{streaming ? '正在生成 · 回到底部' : '回到底部'}</span>
      </button>
    </div>
  );
}

export function ChatDropOverlay({ visible }: { visible: boolean }) {
  if (!visible) return null;
  return (
    <div className="chat-drop-overlay" aria-live="polite">
      <div className="chat-drop-card">
        <Upload size={22} strokeWidth={1.8} aria-hidden="true" />
        <strong>松开以添加资料到本次对话</strong>
        <span>支持 Markdown、TXT、CSV、JSON、DOCX、PDF 等文件</span>
      </div>
    </div>
  );
}

export function ChatToolbarHeader({
  connectionSlot,
  returnTrailLabel,
  onReturnTrail,
  newDisabled,
  hideNewSession = false,
  onNewSession,
}: {
  /** @deprecated History lives in the unified left sidebar (UI-2) */
  historyOpen?: boolean;
  /** @deprecated History lives in the unified left sidebar (UI-2) */
  savedCount?: number;
  /** @deprecated History lives in the unified left sidebar (UI-2) */
  onToggleHistory?: () => void;
  connectionSlot: ReactNode;
  returnTrailLabel?: string | null;
  onReturnTrail?: () => void;
  newDisabled: boolean;
  hideNewSession?: boolean;
  onNewSession: () => void;
}) {
  return (
    <div className="conversation-toolbar">
      <div className="conversation-toolbar-left">
        {returnTrailLabel && onReturnTrail && (
          <button
            type="button"
            className="nav-return-pill"
            data-testid="nav-return-pill"
            title={`${returnTrailLabel} (Alt+←)`}
            onClick={onReturnTrail}
          >
            <ArrowLeft size={13} strokeWidth={2.1} aria-hidden="true" />
            <span>{returnTrailLabel}</span>
          </button>
        )}
        {connectionSlot}
      </div>
      <div className="conversation-toolbar-drag" data-tauri-drag-region aria-hidden="true" />
      <div className="conversation-toolbar-actions">
        {!hideNewSession && (
          <button
            type="button"
            className="builtin-new"
            data-testid="chat-new-session-btn"
            aria-label="开始新会话"
            title="开始新会话 (Ctrl+N)"
            disabled={newDisabled}
            onClick={onNewSession}
          >
            <Plus size={14} strokeWidth={1.75} aria-hidden="true" />
            <span>新会话</span>
          </button>
        )}
      </div>
    </div>
  );
}

export function ChatEmptyStage({
  title,
  subtitle,
  disabled,
  banner,
  dynamicStarters,
  onPickPrompt,
  onStartFolderImport,
  composer,
}: {
  title: string;
  subtitle: string;
  disabled: boolean;
  banner?: ReactNode;
  dynamicStarters?: readonly DynamicChatStarter[];
  onPickPrompt: (prompt: string) => void;
  onStartFolderImport?: () => void;
  composer: ReactNode;
}) {
  return (
    <div className="chat-empty-stage">
      <div className="chat-empty-unit">
        <ChatWelcomeHero title={title} subtitle={subtitle} onPickPrompt={onPickPrompt} />
        {banner}
        {composer}
        <ChatStarterGrid
          disabled={disabled}
          dynamicStarters={dynamicStarters}
          onPickPrompt={onPickPrompt}
          onStartFolderImport={onStartFolderImport}
        />
      </div>
    </div>
  );
}
