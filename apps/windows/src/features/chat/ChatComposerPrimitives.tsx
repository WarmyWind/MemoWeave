import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode, type RefObject } from 'react';
import { ArrowUp, Square } from 'lucide-react';
import { AppControlCard } from './AppControlCard';
import type { AppControlCardData, AppControlHost } from './appControlTypes';
import { shouldRecallLastQuestionKey, shouldSubmitComposerKey } from './chatComposerHelpers';
import type { LocalCardTurn } from './chatStorage';
import {
  applyComposerCompletion,
  detectComposerTrigger,
  formatMentionInsertion,
  type ComposerMentionCandidate,
  type ComposerSlashWorkflow,
} from './composerAssistHelpers';
import { ComposerAssistPopover } from './ComposerAssistPopover';
import { UserBubble } from './UserBubble';
import { WeaveLogo } from './WeaveLogo';
import type { WorkspaceResult } from './workspaceContracts';
import { WorkspaceResultCard, type WorkspaceHandlers } from './WorkspaceResultCard';

export * from './chatComposerHelpers';

export function ChatQuoteStrip({
  label,
  onRemove,
  removeVariant = 'icon',
}: {
  label?: string | null;
  onRemove: () => void;
  removeVariant?: 'icon' | 'text';
}) {
  if (!label) return null;
  if (removeVariant === 'text') {
    return (
      <p className="chat-quote">
        <span>引用：{label}</span>
        <button type="button" onClick={onRemove}>移除此引用</button>
      </p>
    );
  }
  return (
    <div className="chat-quote">
      <span>引用：{label}</span>
      <button type="button" aria-label="移除此引用" onClick={onRemove}>×</button>
    </div>
  );
}

export function ChatAttachmentStrip({
  label,
  onRemove,
  removeVariant = 'icon',
  extra,
}: {
  label?: string | null;
  onRemove?: () => void;
  removeVariant?: 'icon' | 'text';
  extra?: ReactNode;
}) {
  if (!label && !extra) return null;
  return (
    <>
      {label && onRemove && (
        <ChatQuoteStrip label={label} onRemove={onRemove} removeVariant={removeVariant} />
      )}
      {extra}
    </>
  );
}

export function ChatSendControls({
  isPending,
  stopDisabled,
  onStop,
  sendDisabled,
  sendTitle,
  shortcutId,
}: {
  isPending: boolean;
  stopDisabled?: boolean;
  onStop: () => void;
  sendDisabled: boolean;
  sendTitle?: string;
  shortcutId?: string;
}) {
  return (
    <div className="composer-send-controls">
      {shortcutId && <span className="sr-only" id={shortcutId}>按 Enter 发送，Shift+Enter 换行</span>}
      {isPending ? (
        <button
          type="button"
          className="composer-stop-circle"
          aria-label="停止回答"
          title="停止回答 (Esc)"
          disabled={stopDisabled}
          onClick={onStop}
        >
          <Square size={12} fill="currentColor" strokeWidth={0} aria-hidden="true" />
        </button>
      ) : (
        <button
          type="submit"
          className="composer-send"
          aria-label="发送"
          title={sendTitle || '发送 (Enter)'}
          disabled={sendDisabled}
        >
          <ArrowUp size={15} strokeWidth={2} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

export function ChatComposerTextarea({
  textareaRef,
  id,
  ariaLabel,
  ariaDescribedBy,
  value,
  active,
  disabled,
  placeholder,
  maxLength = 5400,
  memoryReady = false,
  enableAssist = true,
  onChange,
  onSubmit,
  getLastQuestion,
  composingRef,
}: {
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  id?: string;
  ariaLabel?: string;
  ariaDescribedBy?: string;
  value: string;
  active: boolean;
  disabled?: boolean;
  placeholder: string;
  maxLength?: number;
  memoryReady?: boolean;
  enableAssist?: boolean;
  onChange: (next: string) => void;
  onSubmit: () => void;
  getLastQuestion: () => string | undefined;
  composingRef?: RefObject<boolean>;
}) {
  const internalComposing = useRef(false);
  const compRef = composingRef ?? internalComposing;
  const [caretPos, setCaretPos] = useState(0);
  const [assistIdx, setAssistIdx] = useState(0);
  const [dismissedKey, setDismissedKey] = useState<string | null>(null);
  const assistItemsRef = useRef<
    Array<
      | { kind: 'slash'; workflow: ComposerSlashWorkflow }
      | { kind: 'mention'; entity: ComposerMentionCandidate }
    >
  >([]);

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
  }, [value, active, textareaRef]);

  const effectiveCaret = Math.min(caretPos, value.length);
  const rawTrigger = useMemo(
    () => (enableAssist && active && !disabled ? detectComposerTrigger(value, effectiveCaret) : null),
    [enableAssist, active, disabled, value, effectiveCaret],
  );
  const triggerKey = rawTrigger ? `${rawTrigger.kind}:${rawTrigger.start}:${rawTrigger.query}` : null;
  const trigger = rawTrigger && triggerKey !== dismissedKey ? rawTrigger : null;

  useEffect(() => {
    setAssistIdx(0);
  }, [triggerKey]);

  useEffect(() => {
    if (!rawTrigger && dismissedKey !== null) {
      setDismissedKey(null);
    }
  }, [rawTrigger, dismissedKey]);

  // Capture-phase Escape closes ONLY the composer assist popover without aborting a live stream,
  // while yielding to any topmost dialog / modal (e.g. Ctrl+K, Ctrl+/, Feedback).
  useEffect(() => {
    if (!trigger || !triggerKey) return;
    const onWindowKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229 || compRef.current) return;
      if (e.key === 'Escape') {
        if (document.querySelector('dialog[open], [aria-modal="true"]')) return;
        e.preventDefault();
        e.stopPropagation();
        setDismissedKey(triggerKey);
      }
    };
    window.addEventListener('keydown', onWindowKey, true);
    return () => window.removeEventListener('keydown', onWindowKey, true);
  }, [trigger, triggerKey, compRef]);

  const applySelection = useCallback(
    (replacement: string) => {
      if (!trigger) return;
      const { nextText, nextCaret } = applyComposerCompletion(value, trigger, replacement);
      setDismissedKey(null);
      onChange(nextText);
      setCaretPos(nextCaret);
      requestAnimationFrame(() => {
        const el = textareaRef.current;
        if (!el) return;
        el.focus({ preventScroll: true });
        el.setSelectionRange(nextCaret, nextCaret);
      });
    },
    [trigger, value, onChange, textareaRef],
  );

  const handlePickSlash = useCallback(
    (wf: ComposerSlashWorkflow) => applySelection(wf.template),
    [applySelection],
  );

  const handlePickMention = useCallback(
    (ent: ComposerMentionCandidate) => applySelection(formatMentionInsertion(ent.label)),
    [applySelection],
  );

  const handleItemsSync = useCallback(
    (
      items: Array<
        | { kind: 'slash'; workflow: ComposerSlashWorkflow }
        | { kind: 'mention'; entity: ComposerMentionCandidate }
      >,
    ) => {
      assistItemsRef.current = items;
      setAssistIdx(prev => (items.length === 0 ? 0 : Math.min(prev, items.length - 1)));
    },
    [],
  );

  const syncCaretFromTarget = (el: HTMLTextAreaElement) => {
    setCaretPos(el.selectionStart ?? el.value.length);
  };

  return (
    <div className="composer-input-wrap">
      {trigger && triggerKey && (
        <ComposerAssistPopover
          trigger={trigger}
          memoryReady={memoryReady}
          activeIndex={assistIdx}
          onActiveIndexChange={setAssistIdx}
          onPickSlash={handlePickSlash}
          onPickMention={handlePickMention}
          onDismiss={() => setDismissedKey(triggerKey)}
          onItemsSync={handleItemsSync}
        />
      )}
      {id && !ariaLabel && <label htmlFor={id} className="sr-only">你的问题或目标</label>}
      <textarea
        ref={textareaRef}
        id={id}
        rows={1}
        aria-label={ariaLabel}
        aria-describedby={ariaDescribedBy}
        aria-autocomplete={enableAssist ? 'list' : undefined}
        aria-expanded={trigger ? true : undefined}
        maxLength={maxLength}
        value={value}
        disabled={disabled}
        placeholder={placeholder}
        onChange={e => {
          setDismissedKey(null);
          setCaretPos(e.target.selectionStart ?? e.target.value.length);
          onChange(e.target.value);
        }}
        onClick={e => syncCaretFromTarget(e.currentTarget)}
        onKeyUp={e => syncCaretFromTarget(e.currentTarget)}
        onSelect={e => syncCaretFromTarget(e.currentTarget)}
        onBlur={() => {
          if (triggerKey) setDismissedKey(triggerKey);
        }}
        onCompositionStart={() => { compRef.current = true; }}
        onCompositionEnd={e => {
          compRef.current = false;
          syncCaretFromTarget(e.currentTarget);
        }}
        onKeyDown={e => {
          const isIme = Boolean(compRef.current || e.nativeEvent.isComposing || e.keyCode === 229);
          if (trigger && !isIme) {
            const items = assistItemsRef.current;
            if (e.key === 'ArrowDown' && items.length > 0) {
              e.preventDefault();
              setAssistIdx(idx => (idx + 1) % items.length);
              return;
            }
            if (e.key === 'ArrowUp' && items.length > 0) {
              e.preventDefault();
              setAssistIdx(idx => (idx - 1 + items.length) % items.length);
              return;
            }
            if ((e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey)) && items.length > 0) {
              e.preventDefault();
              const chosen = items[Math.min(assistIdx, items.length - 1)];
              if (chosen.kind === 'slash') handlePickSlash(chosen.workflow);
              else handlePickMention(chosen.entity);
              return;
            }
            if (e.key === 'Escape' && triggerKey) {
              e.preventDefault();
              e.stopPropagation();
              setDismissedKey(triggerKey);
              return;
            }
          }
          if (shouldRecallLastQuestionKey(e, value)) {
            const lastQ = getLastQuestion();
            if (lastQ) {
              e.preventDefault();
              onChange(lastQ);
              return;
            }
          }
          if (shouldSubmitComposerKey({
            key: e.key,
            shiftKey: e.shiftKey,
            isComposing: e.nativeEvent.isComposing,
            keyCode: e.keyCode,
          }, compRef.current)) {
            e.preventDefault();
            onSubmit();
          }
        }}
      />
    </div>
  );
}

export function ChatComposerShell({
  isEmpty,
  alerts,
  quoteLabel,
  quoteRemoveVariant = 'icon',
  onRemoveQuote,
  onSubmit,
  children,
}: {
  isEmpty: boolean;
  alerts?: ReactNode;
  quoteLabel?: string | null;
  quoteRemoveVariant?: 'icon' | 'text';
  onRemoveQuote: () => void;
  onSubmit: () => void;
  children: ReactNode;
}) {
  return (
    <div className={`composer-dock${isEmpty ? ' is-centered' : ''}`}>
      {alerts}
      <form
        className="composer-form"
        onSubmit={(e: FormEvent) => {
          e.preventDefault();
          onSubmit();
        }}
      >
        <ChatAttachmentStrip
          label={quoteLabel}
          onRemove={onRemoveQuote}
          removeVariant={quoteRemoveVariant}
        />
        {children}
      </form>
    </div>
  );
}

export function ChatApprovalCard({
  ariaLabel,
  heading,
  subtitle,
  hint,
  details,
  busy,
  approveLabel,
  rejectLabel,
  actionsClassName = 'codex-approval-actions',
  buttonClasses = true,
  onApprove,
  onReject,
}: {
  ariaLabel: string;
  heading: string;
  subtitle?: string | null;
  hint?: string | null;
  details?: string | null;
  busy: boolean;
  approveLabel: string;
  rejectLabel: string;
  actionsClassName?: string;
  buttonClasses?: boolean;
  onApprove: () => void;
  onReject: () => void;
}) {
  return (
    <section className="builtin-approval" role="region" aria-label={ariaLabel}>
      <h2>{heading}</h2>
      {subtitle && <p>{subtitle}</p>}
      {hint && <p className="muted">{hint}</p>}
      {details && <pre>{details}</pre>}
      <div className={actionsClassName}>
        <button
          type="button"
          className={buttonClasses ? 'btn-primary' : undefined}
          disabled={busy}
          onClick={onApprove}
        >
          {approveLabel}
        </button>
        <button
          type="button"
          className={buttonClasses ? 'btn-secondary' : undefined}
          disabled={busy}
          onClick={onReject}
        >
          {rejectLabel}
        </button>
      </div>
    </section>
  );
}

export function ChatLocalTurnItem({
  turn,
  active,
  disabled,
  appControlHost,
  workspace,
  onPreparationTask,
  onEditResend,
  onDelete,
  onUpdateCard,
  onUpdateView,
}: {
  turn: LocalCardTurn;
  active: boolean;
  disabled: boolean;
  appControlHost: AppControlHost;
  workspace: WorkspaceHandlers;
  onPreparationTask: (id: string) => void;
  onEditResend: (nextText: string) => void;
  onDelete: () => void;
  onUpdateCard: (nextCard: AppControlCardData) => void;
  onUpdateView: (nextView: WorkspaceResult) => void;
}) {
  return (
    <article className="chat-message" data-workspace-turn={turn.id}>
      <UserBubble
        text={turn.question}
        disabled={disabled}
        onEditResend={onEditResend}
        onDelete={onDelete}
      />
      <div className="chat-ai-row">
        <span className="chat-ai-avatar" aria-hidden="true"><WeaveLogo size={14} /></span>
        <div className="chat-ai-body">
          {turn.kind === 'app_control' ? (
            <AppControlCard card={turn.card} host={appControlHost} onUpdateCard={onUpdateCard} />
          ) : (
            <WorkspaceResultCard
              view={turn.view}
              active={active}
              onTask={onPreparationTask}
              onUpdateView={onUpdateView}
              {...workspace}
            />
          )}
        </div>
      </div>
    </article>
  );
}
