import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Loader2, X } from 'lucide-react';
import { request, type ImportAdoption } from '../../bridge';
import { subscribeStateChange } from '../../lib/useEventSync';
import { AttachmentGlyph } from './AttachmentGlyph';

export function fileExtBadge(name: string): { ext: string; tone: string } {
  const dot = name.lastIndexOf('.');
  const raw = (dot >= 0 ? name.slice(dot + 1) : '').toLowerCase();
  if (raw === 'md' || raw === 'markdown') return { ext: 'MD', tone: 'md' };
  if (raw === 'docx' || raw === 'doc') return { ext: 'DOCX', tone: 'doc' };
  if (raw === 'xlsx' || raw === 'xls' || raw === 'csv') return { ext: raw.toUpperCase(), tone: 'sheet' };
  if (raw === 'json' || raw === 'yaml' || raw === 'yml') return { ext: raw.toUpperCase(), tone: 'md' };
  if (raw === 'pdf') return { ext: 'PDF', tone: 'pdf' };
  if (raw) return { ext: raw.slice(0, 4).toUpperCase(), tone: 'txt' };
  return { ext: 'FILE', tone: 'txt' };
}

export async function fileToBase64(file: File): Promise<string> {
  const buf = await file.arrayBuffer();
  const bytes = new Uint8Array(buf);
  let binary = '';
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    binary += String.fromCharCode(...bytes.subarray(i, i + step));
  }
  return btoa(binary);
}

export function isDuplicateAttachment(existing: ImportAdoption[], candidate: ImportAdoption): boolean {
  return existing.some(
    f =>
      f.id === candidate.id ||
      (f.name.toLowerCase() === candidate.name.toLowerCase() && f.units === candidate.units),
  );
}

export function QuestionAttachments({
  files,
  active = true,
  disabled,
  onChange,
  onBusy,
  onError,
  children,
  toolbar,
}: {
  files: ImportAdoption[];
  active?: boolean;
  disabled: boolean;
  onChange: (files: ImportAdoption[]) => void;
  onBusy: (busy: boolean) => void;
  onError: (text: string) => void;
  children?: ReactNode;
  toolbar?: ReactNode;
}) {
  const [busy, setBusy] = useState(false);
  const [name, setName] = useState('');
  const alive = useRef(true);
  const pending = useRef<string | null>(null);
  const filesRef = useRef(files);
  filesRef.current = files;

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      const id = pending.current;
      if (id) {
        void request({ kind: 'cancel_import_file', id }).catch(() => {});
        void request({ kind: 'close_temporary_import', id }).catch(() => {});
        void request({ kind: 'discard_import_file', id }).catch(() => {});
      }
    };
  }, []);

  // Claim Tauri native file drops automatically for external harness chat
  useEffect(() => {
    if (!active || disabled) return;
    let claiming = false;
    async function claimDrops() {
      if (claiming || !alive.current || filesRef.current.length >= 8) return;
      claiming = true;
      try {
        const inbox = await request({ kind: 'get_native_drops' });
        if (inbox.kind !== 'native_drops' || !inbox.snapshot.selections.length || !alive.current) return;
        const policy = await request({ kind: 'get_memory_settings' });
        if (policy.kind !== 'memory_settings') return;
        const nextList = [...filesRef.current];
        let changed = false;
        for (const item of inbox.snapshot.selections) {
          if (nextList.length >= 8) break;
          if (nextList.some(f => f.name.toLowerCase() === item.name.toLowerCase())) {
            void request({ kind: 'discard_native_drop', id: item.id }).catch(() => {});
            continue;
          }
          setBusy(true);
          setName(item.name);
          onBusy(true);
          try {
            const adopted = await request({
              kind: 'claim_chat_drop',
              id: item.id,
              expected_policy: policy.settings.policy_revision,
            });
            if (adopted.kind === 'import_adopted' && !isDuplicateAttachment(nextList, adopted.adoption)) {
              nextList.push(adopted.adoption);
              changed = true;
            }
          } catch (e) {
            if (alive.current) onError((e as Error).message);
          }
        }
        if (changed && alive.current) onChange(nextList);
      } catch {
        // ignore transient drop checks
      } finally {
        claiming = false;
        if (alive.current) {
          setBusy(false);
          setName('');
          onBusy(false);
        }
      }
    }
    const unsub = subscribeStateChange(['drops'], () => void claimDrops());
    void claimDrops();
    return () => unsub();
  }, [active, disabled]);

  async function choose() {
    if (busy || disabled || files.length >= 8) return;
    setBusy(true);
    onBusy(true);
    onError('');
    try {
      const chosen = await request({ kind: 'choose_import_file' });
      if (chosen.kind !== 'import_file_selected') throw Error('文件选择回执无法核对。');
      if (!chosen.selection) return;
      const selection = chosen.selection;
      if (filesRef.current.some(f => f.name.toLowerCase() === selection.name.toLowerCase())) {
        void request({ kind: 'discard_import_file', id: selection.id }).catch(() => {});
        return;
      }
      pending.current = selection.id;
      if (alive.current) setName(selection.name);
      if (!alive.current) {
        void request({ kind: 'discard_import_file', id: selection.id }).catch(() => {});
        return;
      }
      const policy = await request({ kind: 'get_memory_settings' });
      if (policy.kind !== 'memory_settings') throw Error('未能核对本次资料范围。');
      const parsed = await request({
        kind: 'adopt_import_file',
        id: selection.id,
        purpose: 'this_question',
        expected_policy: policy.settings.policy_revision,
      });
      if (parsed.kind !== 'import_adopted' || parsed.adoption.id !== selection.id || !parsed.adoption.temporary_run) {
        throw Error('临时资料回执无法核对。');
      }
      if (alive.current) {
        if (isDuplicateAttachment(filesRef.current, parsed.adoption)) {
          void request({ kind: 'close_temporary_import', id: selection.id }).catch(() => {});
        } else {
          onChange([...filesRef.current, parsed.adoption]);
        }
      } else {
        void request({ kind: 'close_temporary_import', id: selection.id }).catch(() => {});
      }
    } catch (e) {
      if (alive.current) onError((e as Error).message);
      const id = pending.current;
      if (id) {
        void request({ kind: 'close_temporary_import', id }).catch(() => {});
        void request({ kind: 'discard_import_file', id }).catch(() => {});
      }
    } finally {
      pending.current = null;
      if (alive.current) {
        setBusy(false);
        setName('');
        onBusy(false);
      }
    }
  }

  async function remove(id: string) {
    if (busy) return;
    setBusy(true);
    onBusy(true);
    try {
      const v = await request({ kind: 'close_temporary_import', id });
      if (v.kind !== 'temporary_import_closed' || v.id !== id) throw Error('资料移除回执无法核对。');
      if (alive.current) {
        onChange(files.filter(f => f.id !== id));
        if (v.cleanup_pending) onError('已停止使用此资料，仍在等待后台清理。');
      }
    } catch (e) {
      if (alive.current) onError((e as Error).message);
    } finally {
      if (alive.current) {
        setBusy(false);
        onBusy(false);
      }
    }
  }

  async function stop() {
    const id = pending.current;
    if (id) await request({ kind: 'cancel_import_file', id }).catch(e => onError((e as Error).message));
  }

  return (
    <>
      {(files.length > 0 || busy) && (
        <div className="question-attachments-tray">
          {busy && (
            <div className="attachment-busy-pill" role="status">
              <Loader2 size={12} className="spin" aria-hidden="true" />
              <span>{name ? `正在读取 ${name}` : '正在选择资料…'}</span>
              {name && <button type="button" onClick={() => void stop()}>取消</button>}
            </div>
          )}
          {files.length > 0 && (
            <div className="attachment-chips-wrap" role="list" aria-label="本次问题附件">
              {files.map(f => {
                const badge = fileExtBadge(f.name);
                return (
                  <div key={f.id} className="attachment-chip" role="listitem" title={`${f.name} · ${f.units ? `${f.units} 段已解析` : '待识别'}`}>
                    <span className="source-ext-badge" data-tone={badge.tone}>{badge.ext}</span>
                    <span className="attachment-chip-name">{f.name}</span>
                    <span className="attachment-chip-meta">{f.units ? `${f.units}段` : '无文字'}</span>
                    <button
                      type="button"
                      className="attachment-chip-remove"
                      aria-label={`移除附件 ${f.name}`}
                      disabled={disabled || busy}
                      onClick={() => void remove(f.id)}
                    >
                      <X size={12} strokeWidth={2} aria-hidden="true" />
                    </button>
                  </div>
                );
              })}
              <span className="attachment-count-tag" title="最多可附加 8 份临时资料">{files.length}/8</span>
            </div>
          )}
        </div>
      )}
      {children}
      <div className="composer-footer">
        <button
          className="attachment-icon"
          type="button"
          disabled={disabled || busy || files.length >= 8}
          onClick={() => void choose()}
          aria-label="添加本次资料"
          title="添加资料，也可直接拖入文件"
        >
          <AttachmentGlyph />
        </button>
        {toolbar}
      </div>
    </>
  );
}
