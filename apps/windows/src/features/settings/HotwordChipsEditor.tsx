import { Plus, X } from 'lucide-react';
import { useState, type ClipboardEvent } from 'react';
import { MAX_HOTWORDS, mergeHotwordEntries, splitHotwordDisplay } from './hotwordHelpers';

export function HotwordChipsEditor({
  hotwords,
  disabled,
  onChange,
}: {
  hotwords: string[];
  disabled: boolean;
  onChange: (next: string[]) => void;
}) {
  const [draft, setDraft] = useState('');
  const [hint, setHint] = useState('');

  function commit(raw: string) {
    if (disabled) return;
    const res = mergeHotwordEntries(hotwords, raw, MAX_HOTWORDS);
    if (res.added > 0) {
      onChange(res.next);
      setDraft('');
      const notes: string[] = [];
      if (res.skippedDuplicates > 0) notes.push(`跳过 ${res.skippedDuplicates} 项重复`);
      if (res.truncated > 0) notes.push(`超出 ${MAX_HOTWORDS} 上限已忽略 ${res.truncated} 项`);
      setHint(notes.join(' · '));
      return;
    }
    if (res.truncated > 0) {
      setHint(`最多支持 ${MAX_HOTWORDS} 个热词词条`);
    } else if (res.skippedDuplicates > 0) {
      setHint('该热词已在列表中');
    } else {
      setHint('请输入有效热词或「误词 => 正确词」映射');
    }
  }

  function handlePaste(e: ClipboardEvent<HTMLInputElement>) {
    const text = e.clipboardData.getData('text');
    if (!/[\r\n]/.test(text)) return;
    e.preventDefault();
    const flattened = text
      .split(/[\r\n]+/)
      .map(s => s.trim())
      .filter(Boolean)
      .join(', ');
    setDraft(prev => (prev.trim() ? `${prev.trim()}, ${flattened}` : flattened));
    setHint('');
  }

  function removeAt(index: number) {
    if (disabled) return;
    onChange(hotwords.filter((_, i) => i !== index));
    setHint('');
  }

  return (
    <div className="pcp-hw-editor">
      <div className="pcp-hw-editor-head">
        <span className="pcp-hw-editor-label">当前活跃热词与显式映射</span>
        <span className={`settings-pill pcp-hw-count${hotwords.length >= MAX_HOTWORDS ? ' is-full' : ''}`}>
          {hotwords.length} / {MAX_HOTWORDS}
        </span>
      </div>
      <div className="pcp-hw-chip-box" role="list" aria-label="语音识别热词与专有名词">
        {hotwords.map((entry, idx) => {
          const parsed = splitHotwordDisplay(entry);
          return (
            <span key={`${entry}-${idx}`} className="pcp-hw-term-chip" role="listitem" title={entry}>
              {parsed.isAlias ? (
                <span className="pcp-hw-term-alias">
                  <span className="pcp-hw-term-from">{parsed.from}</span>
                  <span className="pcp-hw-term-arrow" aria-hidden="true">→</span>
                  <span>{parsed.to}</span>
                </span>
              ) : (
                <span>{parsed.to}</span>
              )}
              <button
                type="button"
                className="pcp-hw-term-remove"
                disabled={disabled}
                aria-label={`移除热词 ${entry}`}
                title={`移除 ${entry}`}
                onClick={() => removeAt(idx)}
              >
                <X size={11} strokeWidth={2.2} aria-hidden="true" />
              </button>
            </span>
          );
        })}
        {hotwords.length === 0 && (
          <span className="pcp-hw-empty">尚未配置热词；可在下方输入专有名词或「误词 =&gt; 正确词」映射</span>
        )}
      </div>
      <div className="pcp-hw-add-row">
        <input
          type="text"
          className="pcp-full-input"
          aria-label="添加语音识别热词"
          placeholder="如：林知微、灯塔计划、PU4 => Q4（支持逗号/换行批量粘贴）"
          disabled={disabled || hotwords.length >= MAX_HOTWORDS}
          spellCheck={false}
          value={draft}
          onPaste={handlePaste}
          onChange={e => { setDraft(e.target.value); setHint(''); }}
          onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); commit(draft); } }}
        />
        <button
          type="button"
          className="btn-secondary pcp-add-btn"
          disabled={disabled || !draft.trim() || hotwords.length >= MAX_HOTWORDS}
          onClick={() => commit(draft)}
        >
          <Plus size={13} aria-hidden="true" />
          添加
        </button>
      </div>
      {hint && <p className="pcp-hw-hint" role="status">{hint}</p>}
    </div>
  );
}
