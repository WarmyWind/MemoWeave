import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Loader2, X } from 'lucide-react';
import { request, type BuiltinSession, type BuiltinDocumentSelection } from '../../bridge';
import { subscribeStateChange } from '../../lib/useEventSync';
import './BuiltinDocuments.css';
import { AttachmentGlyph } from './AttachmentGlyph';
import { fileExtBadge } from './QuestionAttachments';

export function BuiltinDocumentPicker({
  session,
  disabled,
  active,
  contextRevision,
  externalSelection,
  onExternalSelectionHandled,
  ensureSession,
  onUpdated,
  onError,
  children,
  toolbar,
}: {
  session: BuiltinSession | null;
  disabled: boolean;
  active: boolean;
  contextRevision: number;
  externalSelection?: BuiltinDocumentSelection | null;
  onExternalSelectionHandled?: () => void;
  ensureSession: () => Promise<BuiltinSession | undefined>;
  onUpdated: (session: BuiltinSession) => void;
  onError: (message: string) => void;
  children?: ReactNode;
  toolbar?: ReactNode;
}) {
  const [selection, setSelection] = useState<BuiltinDocumentSelection | null>(null);
  const [allow, setAllow] = useState(false);
  const [busy, setBusy] = useState(false);
  const alive = useRef(true);
  const generation = useRef(0);
  const pending = useRef<BuiltinDocumentSelection | null>(null);
  const visible = useRef(active);
  const dropPolling = useRef(false);
  const dropError = useRef(-1);
  const pollDrop = useRef(async () => {});
  visible.current = active;

  const close = (v: BuiltinDocumentSelection | null) => {
    if (v?.selection) void request({ kind: 'remove_builtin_document', session: v.session, id: v.selection.id }).catch(() => {});
  };

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      generation.current++;
      close(pending.current);
    };
  }, []);

  useEffect(() => {
    generation.current++;
    close(pending.current);
    pending.current = null;
    setSelection(null);
    setAllow(false);
    setBusy(false);
  }, [contextRevision]);

  useEffect(() => {
    if (pending.current && pending.current.session !== session?.id) {
      generation.current++;
      close(pending.current);
      pending.current = null;
      setSelection(null);
      setAllow(false);
      setBusy(false);
    }
  }, [session?.id]);

  useEffect(() => {
    if (externalSelection?.selection) {
      pending.current = externalSelection;
      setSelection(externalSelection);
      setAllow(false);
      onExternalSelectionHandled?.();
    }
  }, [externalSelection, onExternalSelectionHandled]);

  const valid = (token: number) => alive.current && generation.current === token;

  pollDrop.current = async () => {
    if (!active || disabled || busy || session?.busy || pending.current || dropPolling.current) return;
    dropPolling.current = true;
    const token = generation.current;
    try {
      const inbox = await request({ kind: 'get_native_drops' });
      if (inbox.kind !== 'native_drops' || !valid(token) || !visible.current) return;
      if (inbox.snapshot.error && dropError.current !== inbox.snapshot.revision) {
        dropError.current = inbox.snapshot.revision;
        onError(inbox.snapshot.error);
      }
      const file = inbox.snapshot.selections[0];
      if (!file) return;
      setBusy(true);
      const target = session || (await ensureSession());
      if (!target || !valid(token) || !visible.current) return;
      const v = await request({ kind: 'claim_builtin_drop', session: target.id, id: file.id });
      if (v.kind !== 'builtin_document_selected') throw Error('拖入资料回执无法核对。');
      if (!valid(token) || !visible.current) {
        close(v);
        return;
      }
      pending.current = v;
      setSelection(v.selection ? v : null);
      setAllow(false);
      onError('');
    } catch (e) {
      if (valid(token) && visible.current) onError((e as Error).message);
    } finally {
      dropPolling.current = false;
      if (valid(token)) setBusy(false);
    }
  };

  useEffect(() => {
    if (!active || disabled) return;
    void pollDrop.current();
    const unsub = subscribeStateChange(['drops'], () => void pollDrop.current());
    const timer = setInterval(() => {
      if (!document.hidden) void pollDrop.current();
    }, 10000);
    return () => {
      clearInterval(timer);
      unsub();
    };
  }, [active, disabled]);

  async function choose() {
    if (busy || disabled) return;
    setBusy(true);
    onError('');
    const token = ++generation.current;
    try {
      const target = session || (await ensureSession());
      if (!target || !valid(token)) return;
      const v = await request({ kind: 'choose_builtin_document', session: target.id });
      if (v.kind !== 'builtin_document_selected') throw Error('资料选择回执无法核对。');
      if (!valid(token)) {
        close(v);
        return;
      }
      pending.current = v;
      setSelection(v.selection ? v : null);
      setAllow(false);
    } catch (e) {
      if (valid(token)) onError((e as Error).message);
    } finally {
      if (valid(token)) setBusy(false);
    }
  }

  async function adopt() {
    const v = selection;
    if (!v?.selection || busy) return;
    setBusy(true);
    onError('');
    const token = generation.current;
    try {
      const next = await request({
        kind: 'adopt_builtin_document',
        session: v.session,
        id: v.selection.id,
        expected_policy: v.policy_revision,
        expected_model_revision: v.model_revision,
        allow_external: allow,
      });
      if (next.kind !== 'builtin_session') throw Error('资料读取回执无法核对。');
      if (!valid(token)) {
        close(v);
        return;
      }
      pending.current = null;
      setSelection(null);
      setAllow(false);
      onUpdated(next.session);
    } catch (e) {
      if (valid(token)) {
        onError((e as Error).message);
        if ((e as { code?: string }).code !== 'import_busy') {
          close(v);
          pending.current = null;
          setSelection(null);
        }
      }
    } finally {
      if (valid(token)) setBusy(false);
    }
  }

  async function removeDoc(id: string) {
    if (!session || busy) return;
    setBusy(true);
    try {
      const v = await request({ kind: 'remove_builtin_document', session: session.id, id });
      if (v.kind === 'builtin_session') onUpdated(v.session);
    } catch (e) {
      onError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  function cancel() {
    generation.current++;
    close(pending.current);
    pending.current = null;
    setSelection(null);
    setAllow(false);
    setBusy(false);
  }

  return (
    <div className="builtin-doc-picker">
      {!!session?.documents?.length && (
        <div className="question-attachments-tray">
          <div className="attachment-chips-wrap" role="list" aria-label="已关联资料">
            {session.documents.map(doc => {
              const badge = fileExtBadge(doc.name);
              return (
                <div key={doc.id} className="attachment-chip" role="listitem" title={`${doc.name} · ${doc.units} 段`}>
                  <span className="source-ext-badge" data-tone={badge.tone}>{badge.ext}</span>
                  <span className="attachment-chip-name">{doc.name}</span>
                  <span className="attachment-chip-meta">{doc.units}段</span>
                  <button
                    type="button"
                    className="attachment-chip-remove"
                    aria-label={`移除资料 ${doc.name}`}
                    disabled={disabled || busy}
                    onClick={() => void removeDoc(doc.id)}
                  >
                    <X size={12} strokeWidth={2} aria-hidden="true" />
                  </button>
                </div>
              );
            })}
          </div>
        </div>
      )}
      {selection?.selection && (
        <div className="builtin-doc-confirm" role="group" aria-label="确认添加会话资料">
          <strong>{selection.selection.name}</strong>
          <p>{selection.purpose === 'background' ? '记忆已开启：读取后加入长期资料，也会关联到本次会话。' : '记忆已关闭：仅供本次会话使用，移除或关闭会话后清理。'}</p>
          {selection.requires_external_consent && (
            <label>
              <input type="checkbox" checked={allow} disabled={busy} onChange={e => setAllow(e.target.checked)} />
              允许将本份资料内容发送给 {selection.model}
            </label>
          )}
          <div>
            <button type="button" className="btn-primary" disabled={busy || (selection.requires_external_consent && !allow)} onClick={() => void adopt()}>
              读取并关联资料
            </button>
            <button type="button" className="btn-secondary" onClick={cancel}>取消添加</button>
          </div>
        </div>
      )}
      {busy && (
        <div className="attachment-busy-pill" role="status">
          <Loader2 size={12} className="spin" aria-hidden="true" />
          <span>{selection ? '正在本地读取资料…' : '正在选择资料…'}</span>
        </div>
      )}
      {children}
      <div className="builtin-compose-actions">
        <button
          className="attachment-icon"
          type="button"
          disabled={disabled || busy || !!session?.busy || !!selection}
          onClick={() => void choose()}
          aria-label="添加会话资料"
          title="添加资料，也可直接拖入文件"
        >
          <AttachmentGlyph />
        </button>
        {toolbar}
      </div>
    </div>
  );
}

export function BuiltinDocumentList({
  session,
  onUpdated,
  onError,
}: {
  session: BuiltinSession;
  onUpdated: (session: BuiltinSession) => void;
  onError: (message: string) => void;
}) {
  const [removing, setRemoving] = useState<string | null>(null);
  async function remove(id: string) {
    setRemoving(id);
    try {
      const v = await request({ kind: 'remove_builtin_document', session: session.id, id });
      if (v.kind === 'builtin_session') onUpdated(v.session);
    } catch (e) {
      onError((e as Error).message);
    } finally {
      setRemoving(null);
    }
  }
  return (
    <div className="builtin-doc-list">
      {session.documents?.map(d => (
        <article key={d.id} data-document={d.id}>
          <strong>{d.name}</strong>
          <p>{d.purpose === 'background' ? '已加入长期资料' : '本次会话临时资料'} · 已解析 {d.units} 段{d.gaps ? ` · ${d.gaps} 处缺失需核对` : ''}</p>
          <button type="button" disabled={!!removing} onClick={() => void remove(d.id)}>移除关联</button>
          {d.purpose === 'background' && <small>长期资料可在资料管理中单独删除。</small>}
        </article>
      ))}
    </div>
  );
}
