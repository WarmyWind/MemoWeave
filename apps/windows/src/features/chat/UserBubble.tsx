import { useState } from 'react';
import { Check, Copy, Pencil, Trash2 } from 'lucide-react';

export function UserBubble({
  text,
  disabled = false,
  onEditResend,
  onDelete,
}: {
  text: string;
  disabled?: boolean;
  onEditResend?: (nextText: string) => void;
  onDelete?: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(text);
  const [confirmDelete, setConfirmDelete] = useState(false);

  async function copyPrompt() {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      // clipboard unavailable
    }
  }

  if (editing) {
    return (
      <div className="chat-user-turn is-editing">
        <form
          className="chat-user-edit-box"
          onSubmit={e => {
            e.preventDefault();
            const cleaned = draft.trim();
            if (!cleaned) return;
            setEditing(false);
            onEditResend?.(cleaned);
          }}
        >
          <textarea
            autoFocus
            rows={Math.min(6, Math.max(2, draft.split('\n').length))}
            value={draft}
            onChange={e => setDraft(e.target.value)}
            aria-label="编辑问题内容"
            onKeyDown={e => {
              if (e.key === 'Escape') {
                e.preventDefault();
                setEditing(false);
              }
            }}
          />
          <div className="chat-user-edit-actions">
            <button type="button" className="btn-ghost" onClick={() => setEditing(false)}>取消</button>
            <button type="submit" className="btn-primary" disabled={!draft.trim()}>保存并重发</button>
          </div>
        </form>
      </div>
    );
  }

  return (
    <div className="chat-user-turn">
      <div className="chat-question">
        <p>{text}</p>
      </div>
      <div className="chat-user-actions" role="toolbar" aria-label="问题操作">
        <button type="button" className="chat-user-action-btn" onClick={() => void copyPrompt()} title="复制问题" aria-label="复制问题">
          {copied ? <Check size={12} strokeWidth={2} aria-hidden="true" /> : <Copy size={12} strokeWidth={1.8} aria-hidden="true" />}
          <span>{copied ? '已复制' : '复制'}</span>
        </button>
        {onEditResend && (
          <button
            type="button"
            className="chat-user-action-btn"
            disabled={disabled}
            onClick={() => {
              setDraft(text);
              setConfirmDelete(false);
              setEditing(true);
            }}
            title="编辑并重发"
            aria-label="编辑并重发"
          >
            <Pencil size={12} strokeWidth={1.8} aria-hidden="true" />
            <span>编辑</span>
          </button>
        )}
        {onDelete && (
          confirmDelete ? (
            <span className="chat-user-confirm-delete">
              <button
                type="button"
                className="chat-user-action-btn is-danger"
                onClick={() => {
                  setConfirmDelete(false);
                  onDelete();
                }}
              >
                确认删除
              </button>
              <button type="button" className="chat-user-action-btn" onClick={() => setConfirmDelete(false)}>取消</button>
            </span>
          ) : (
            <button
              type="button"
              className="chat-user-action-btn is-delete-trigger"
              disabled={disabled}
              onClick={() => setConfirmDelete(true)}
              title="删除此轮对话"
              aria-label="删除此轮对话"
            >
              <Trash2 size={12} strokeWidth={1.8} aria-hidden="true" />
              <span>删除</span>
            </button>
          )
        )}
      </div>
    </div>
  );
}
