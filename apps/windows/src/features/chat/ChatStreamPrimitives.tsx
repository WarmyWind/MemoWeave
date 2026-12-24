import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type UIEvent,
} from 'react';
import { ArrowDown, Plus, Upload } from 'lucide-react';
import { ChatStarterGrid, ChatWelcomeHero } from './ChatWelcomeHero';

export function useStickyAutoScroll(
  active: boolean,
  session: string | undefined,
  turn: string | undefined,
  change: unknown,
) {
  const ref = useRef<HTMLDivElement>(null);
  const following = useRef(true);
  const activeRef = useRef(active);
  activeRef.current = active;
  const previous = useRef(`${session}:${turn}`);
  const [atLatest, setAtLatest] = useState(true);

  const hasSelection = () => window.getSelection()?.isCollapsed === false;

  function jump() {
    const el = ref.current;
    if (!el) return;
    const sel = window.getSelection();
    if (sel?.anchorNode && el.contains(sel.anchorNode)) sel.removeAllRanges();
    following.current = true;
    setAtLatest(true);
    el.scrollTop = el.scrollHeight;
  }

  function onScroll(event: UIEvent<HTMLDivElement>) {
    const el = event.currentTarget;
    const at = el.scrollHeight - el.scrollTop - el.clientHeight <= 48;
    following.current = at;
    setAtLatest(at);
  }

  useLayoutEffect(() => {
    const identity = `${session}:${turn}`;
    if (previous.current !== identity) {
      previous.current = identity;
      following.current = true;
      setAtLatest(true);
    }
    if (active && following.current && !hasSelection()) {
      const el = ref.current;
      if (el) el.scrollTop = el.scrollHeight;
    }
  }, [active, session, turn, change]);

  // Keep viewport smoothly pinned at bottom as progressive typewriter reveal wraps new lines
  useEffect(() => {
    const el = ref.current;
    const inner = el?.firstElementChild;
    if (!el || !inner || typeof ResizeObserver === 'undefined') return undefined;
    const ro = new ResizeObserver(() => {
      if (activeRef.current && following.current && !hasSelection()) {
        el.scrollTop = el.scrollHeight;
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
  onJump,
}: {
  visible: boolean;
  onJump: () => void;
}) {
  if (!visible) return null;
  return (
    <div className="scroll-latest-wrap">
      <button type="button" className="builtin-latest" onClick={onJump} aria-label="回到底部最新消息">
        <ArrowDown size={13} strokeWidth={2} aria-hidden="true" />
        <span>回到最新</span>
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
  newDisabled: boolean;
  hideNewSession?: boolean;
  onNewSession: () => void;
}) {
  return (
    <div className="conversation-toolbar">
      <div className="conversation-toolbar-left">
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
  onPickPrompt,
  onStartFolderImport,
  composer,
}: {
  title: string;
  subtitle: string;
  disabled: boolean;
  banner?: ReactNode;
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
        <ChatStarterGrid disabled={disabled} onPickPrompt={onPickPrompt} onStartFolderImport={onStartFolderImport} />
      </div>
    </div>
  );
}
