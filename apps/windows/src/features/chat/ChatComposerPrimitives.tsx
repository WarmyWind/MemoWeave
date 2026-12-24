import { useEffect, useRef, type FormEvent, type ReactNode, type RefObject } from 'react';
import { ArrowUp, Square } from 'lucide-react';
import { AppControlCard } from './AppControlCard';
import type { AppControlCardData, AppControlHost } from './appControlTypes';
import { shouldRecallLastQuestionKey, shouldSubmitComposerKey } from './chatComposerHelpers';
import type { LocalCardTurn } from './chatStorage';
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
  onChange: (next: string) => void;
  onSubmit: () => void;
  getLastQuestion: () => string | undefined;
  composingRef?: RefObject<boolean>;
}) {
  const internalComposing = useRef(false);
  const compRef = composingRef ?? internalComposing;

  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
  }, [value, active, textareaRef]);

  return (
    <>
      {id && !ariaLabel && <label htmlFor={id} className="sr-only">你的问题或目标</label>}
      <textarea
        ref={textareaRef}
        id={id}
        rows={1}
        aria-label={ariaLabel}
        aria-describedby={ariaDescribedBy}
        maxLength={maxLength}
        value={value}
        disabled={disabled}
        placeholder={placeholder}
        onChange={e => onChange(e.target.value)}
        onCompositionStart={() => { compRef.current = true; }}
        onCompositionEnd={() => { compRef.current = false; }}
        onKeyDown={e => {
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
    </>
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
