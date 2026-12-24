import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Archive } from 'lucide-react';
import { toast } from 'sonner';
import { kbApplySmartArchive, kbSuggestSmartArchive, type KbArchiveSuggestion } from '../../bridge';
import './kb-modals.css';

interface Props {
  open: boolean;
  onClose: () => void;
  onApplied: () => void;
}

export function KbArchiveModal({ open, onClose, onApplied }: Props) {
  const [loading, setLoading] = useState(false);
  const [applying, setApplying] = useState(false);
  const [items, setItems] = useState<KbArchiveSuggestion[]>([]);
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [error, setError] = useState('');

  const onCloseRef = useRef(onClose);
  const onAppliedRef = useRef(onApplied);
  onCloseRef.current = onClose;
  onAppliedRef.current = onApplied;

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    setLoading(true);
    setError('');
    setItems([]);
    kbSuggestSmartArchive()
      .then(list => {
        if (!alive) return;
        setItems(list);
        const init: Record<string, boolean> = {};
        for (const item of list) init[`${item.target_kind}:${item.target_id}`] = true;
        setChecked(init);
      })
      .catch(err => {
        if (alive) setError(err instanceof Error ? err.message : '加载智能归档建议失败。');
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [open]);

  if (!open) return null;

  const chosen = items.filter(item => checked[`${item.target_kind}:${item.target_id}`]);

  async function applySelected() {
    if (!chosen.length || applying) return;
    setApplying(true);
    setError('');
    try {
      const res = await kbApplySmartArchive(
        chosen.map(item => ({ target_kind: item.target_kind, target_id: item.target_id })),
        chosen[0]?.archive_bucket || '智能归档',
        '智能归档（已完成/历史项目）',
      );
      toast.success(`已归档 ${res.affected} 项知识条目（可随时在「已归档」视图取消归档）`);
      onApplied();
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : '应用智能归档失败。');
    } finally {
      setApplying(false);
    }
  }

  return createPortal(
    <div className="kb-modal-backdrop" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="kb-modal is-wide" role="dialog" aria-modal="true" aria-label="智能归档建议">
        <div className="kb-modal-head">
          <h2><Archive size={16} strokeWidth={1.9} aria-hidden="true" />智能归档建议</h2>
          <button type="button" className="kb-modal-close" aria-label="关闭弹窗" onClick={onClose}>×</button>
        </div>
        <div className="kb-modal-body">
          {loading && <p className="muted" role="status">正在扫描历史年份、已结项项目与已完成事项…</p>}
          {error && <p className="detail-error" role="alert">{error}</p>}
          {!loading && !error && items.length === 0 && (
            <div className="kb-summary-banner">当前活跃知识库已十分整洁，暂未发现待归档的过往年度、已结项项目或已完成事项。</div>
          )}
          {!loading && items.length > 0 && (
            <>
              <div className="kb-summary-banner">
                共识别出 <strong>{items.length}</strong> 项建议归档条目。归档后默认在活跃视图隐藏，但完整保留所有关联边与原文依据，可随时在「已归档」中恢复。
              </div>
              <ul className="kb-check-list">
                {items.map(item => {
                  const key = `${item.target_kind}:${item.target_id}`;
                  return (
                    <li key={key}>
                      <label className="kb-check-row">
                        <input
                          type="checkbox"
                          checked={Boolean(checked[key])}
                          onChange={e => setChecked(prev => ({ ...prev, [key]: e.target.checked }))}
                        />
                        <span className="kb-check-meta">
                          <strong>{item.title}</strong>
                          <small>{item.reason}</small>
                          <div className="kb-pill-row">
                            <span className="kb-chip is-accent">{item.target_kind === 'node' ? '图谱节点' : '时间线记录'}</span>
                            <span className="kb-chip">{item.archive_bucket}</span>
                            {item.occurred_date && <span className="kb-chip">{item.occurred_date}</span>}
                          </div>
                        </span>
                      </label>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </div>
        <div className="kb-modal-footer">
          <button type="button" className="btn-secondary" disabled={applying} onClick={onClose}>关闭</button>
          {chosen.length > 0 && (
            <button type="button" className="btn-primary" disabled={applying} onClick={() => void applySelected()}>
              <Archive size={14} strokeWidth={1.8} aria-hidden="true" />
              <span>{applying ? '正在归档…' : `应用智能归档 (${chosen.length})`}</span>
            </button>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
