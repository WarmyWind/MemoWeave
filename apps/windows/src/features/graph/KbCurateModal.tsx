import { useCallback, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { Archive, GitMerge, Sparkles } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbApplySmartArchive,
  kbMergeNodes,
  kbSmartCurateGraph,
  kbSuggestSmartArchive,
  type KbArchiveSuggestion,
  type KbCurateGraphResult,
  type KbGroomSnapshot,
} from '../../bridge';
import { KbGroomSection } from './KbGroomSection';
import { kindVisual } from './kbTaxonomy';
import './kb-modals.css';

export type KbCurateTab = 'curate' | 'archive';

interface Props {
  open: boolean;
  initialTab?: KbCurateTab;
  groomSnapshot?: KbGroomSnapshot | null;
  onGroomSnapshotChange?: (snapshot: KbGroomSnapshot) => void;
  onClose: () => void;
  onApplied: () => void;
}

export function KbCurateModal({
  open,
  initialTab = 'curate',
  groomSnapshot,
  onGroomSnapshotChange,
  onClose,
  onApplied,
}: Props) {
  const [activeTab, setActiveTab] = useState<KbCurateTab>(initialTab);
  const [loading, setLoading] = useState(false);
  const [merging, setMerging] = useState(false);
  const [result, setResult] = useState<KbCurateGraphResult | null>(null);
  const [selectedGroups, setSelectedGroups] = useState<Record<string, boolean>>({});
  const [error, setError] = useState('');
  const [runNonce, setRunNonce] = useState(0);

  // Unified Smart Archive Suggestions tab state
  const [archiveLoading, setArchiveLoading] = useState(false);
  const [archiveApplying, setArchiveApplying] = useState(false);
  const [archiveItems, setArchiveItems] = useState<KbArchiveSuggestion[] | null>(null);
  const [archiveChecked, setArchiveChecked] = useState<Record<string, boolean>>({});
  const [archiveError, setArchiveError] = useState('');
  const [archiveRunNonce, setArchiveRunNonce] = useState(0);

  const onCloseRef = useRef(onClose);
  const onAppliedRef = useRef(onApplied);
  onCloseRef.current = onClose;
  onAppliedRef.current = onApplied;

  const closeModal = useCallback(() => {
    onCloseRef.current();
  }, []);

  useEffect(() => {
    if (open) {
      setActiveTab(initialTab);
      setArchiveItems(null);
      setArchiveError('');
    }
  }, [open, initialTab]);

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
    setResult(null);
    kbSmartCurateGraph()
      .then(res => {
        if (!alive) return;
        setResult(res);
        const init: Record<string, boolean> = {};
        for (const g of res.duplicate_groups) init[g.suggested_keep_id] = true;
        setSelectedGroups(init);
        onAppliedRef.current();
      })
      .catch(err => {
        if (alive) setError(err instanceof Error ? err.message : '图谱智能梳理失败。');
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [open, runNonce]);

  useEffect(() => {
    if (!open || activeTab !== 'archive') return;
    let alive = true;
    setArchiveLoading(true);
    setArchiveError('');
    kbSuggestSmartArchive()
      .then(list => {
        if (!alive) return;
        setArchiveItems(list);
        const init: Record<string, boolean> = {};
        for (const item of list) init[`${item.target_kind}:${item.target_id}`] = true;
        setArchiveChecked(init);
      })
      .catch(err => {
        if (alive) setArchiveError(err instanceof Error ? err.message : '加载历史归档建议失败。');
      })
      .finally(() => {
        if (alive) setArchiveLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [open, activeTab, archiveRunNonce]);

  if (!open) return null;

  const chosenGroups = (result?.duplicate_groups ?? []).filter(g => selectedGroups[g.suggested_keep_id]);
  const chosenArchives = (archiveItems ?? []).filter(
    item => archiveChecked[`${item.target_kind}:${item.target_id}`],
  );

  async function mergeSelected() {
    if (!chosenGroups.length || merging) return;
    setMerging(true);
    setError('');
    try {
      let mergedCount = 0;
      for (const group of chosenGroups) {
        const mergeIds = group.member_ids.filter(id => id !== group.suggested_keep_id);
        if (!mergeIds.length) continue;
        await kbMergeNodes(group.suggested_keep_id, mergeIds);
        mergedCount += mergeIds.length;
      }
      toast.success(`已合并 ${mergedCount} 个重复节点并保留全部关联与依据`);
      onApplied();
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : '合并重复节点失败。');
    } finally {
      setMerging(false);
    }
  }

  async function applySelectedArchive() {
    if (!chosenArchives.length || archiveApplying) return;
    setArchiveApplying(true);
    setArchiveError('');
    try {
      const res = await kbApplySmartArchive(
        chosenArchives.map(item => ({ target_kind: item.target_kind, target_id: item.target_id })),
        chosenArchives[0]?.archive_bucket || '智能归档',
        '智能归档（已完成/历史项目）',
      );
      toast.success(`已归档 ${res.affected} 项知识条目（可随时在「已归档」视图恢复）`);
      onApplied();
      setArchiveRunNonce(n => n + 1);
    } catch (err) {
      setArchiveError(err instanceof Error ? err.message : '应用历史归档失败。');
    } finally {
      setArchiveApplying(false);
    }
  }

  const modalContent = (
    <div className="kb-modal-backdrop" onMouseDown={e => { if (e.target === e.currentTarget) closeModal(); }}>
      <div className="kb-modal is-wide" role="dialog" aria-modal="true" aria-label="重复节点与本地去重">
        <div className="kb-modal-head">
          <h2><Sparkles size={16} strokeWidth={1.9} aria-hidden="true" />重复节点与本地去重</h2>
          <button type="button" className="kb-modal-close" aria-label="关闭弹窗" onClick={closeModal}>×</button>
        </div>

        <div className="kb-modal-tabs-bar">
          <div className="graph-seg-pill kb-export-tabs" role="tablist" aria-label="知识梳理维护视图">
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === 'curate'}
              aria-pressed={activeTab === 'curate'}
              onClick={() => setActiveTab('curate')}
            >
              <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />
              <span>梳理与去重</span>
            </button>
            <button
              type="button"
              role="tab"
              data-testid="kb-curate-archive-tab"
              aria-selected={activeTab === 'archive'}
              aria-pressed={activeTab === 'archive'}
              onClick={() => setActiveTab('archive')}
            >
              <Archive size={12} strokeWidth={1.9} aria-hidden="true" />
              <span>历史归档建议{archiveItems && archiveItems.length > 0 ? ` (${archiveItems.length})` : ''}</span>
            </button>
          </div>
        </div>

        <div className="kb-modal-body">
          {activeTab === 'curate' ? (
            <>
              <KbGroomSection
                initialSnapshot={groomSnapshot}
                onResolved={onApplied}
                onSnapshotChange={onGroomSnapshotChange}
              />
              <div className="kb-section-divider" />
              {loading && <p className="muted" role="status">正在从本机资料与记忆中提炼项目、决策、主题，并检测重复实体…</p>}
              {error && (
                <div className="detail-error" role="alert" style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
                  <span>{error}</span>
                  <button type="button" className="btn-secondary" onClick={() => setRunNonce(n => n + 1)}>重试</button>
                </div>
              )}
              {result && (
                <>
                  <div className="kb-summary-banner">{result.summary}</div>
                  <div className="kb-stat-grid">
                    <div className="kb-stat-card">
                      <strong>{result.created_nodes.length}</strong>
                      <span>新提炼核心节点</span>
                    </div>
                    <div className="kb-stat-card">
                      <strong>{result.created_edges}</strong>
                      <span>新建知识关系</span>
                    </div>
                    <div className="kb-stat-card">
                      <strong>{result.linked_islands}</strong>
                      <span>已关联孤岛人物/资料</span>
                    </div>
                  </div>
                  {result.created_nodes.length > 0 && (
                    <div className="kb-field">
                      <label>本次提炼的节点（项目 / 决策 / 主题）</label>
                      <div className="kb-pill-row">
                        {result.created_nodes.slice(0, 18).map(n => (
                          <span key={n.id} className="kb-chip is-accent">
                            {kindVisual(n.kind).label} · {n.label}
                          </span>
                        ))}
                      </div>
                    </div>
                  )}
                  {result.duplicate_groups.length > 0 && (
                    <div className="kb-field">
                      <label>
                        <GitMerge size={13} strokeWidth={1.8} style={{ flexShrink: 0 }} aria-hidden="true" />
                        <span>检测到可合并去重的重复实体 ({result.duplicate_groups.length} 组)</span>
                      </label>
                      <ul className="kb-check-list">
                        {result.duplicate_groups.map(group => {
                          const others = group.member_labels.filter(l => l !== group.suggested_keep_label);
                          return (
                            <li key={group.suggested_keep_id}>
                              <label className="kb-check-row">
                                <input
                                  type="checkbox"
                                  checked={Boolean(selectedGroups[group.suggested_keep_id])}
                                  onChange={e => setSelectedGroups(prev => ({ ...prev, [group.suggested_keep_id]: e.target.checked }))}
                                />
                                <span className="kb-check-meta">
                                  <strong>保留「{group.suggested_keep_label}」</strong>
                                  <small>合并入：{others.join('、') || group.member_labels.join('、')}</small>
                                  <small>{group.reason}（将自动合并别名、标签与全部关系和来源依据）</small>
                                </span>
                              </label>
                            </li>
                          );
                        })}
                      </ul>
                    </div>
                  )}
                </>
              )}
            </>
          ) : (
            <div data-testid="kb-curate-archive-panel">
              {archiveLoading && <p className="muted" role="status">正在扫描历史年份、已结项项目与已完成事项…</p>}
              {archiveError && (
                <div className="detail-error" role="alert" style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
                  <span>{archiveError}</span>
                  <button type="button" className="btn-secondary" onClick={() => setArchiveRunNonce(n => n + 1)}>重试</button>
                </div>
              )}
              {!archiveLoading && !archiveError && (archiveItems?.length ?? 0) === 0 && (
                <div className="kb-summary-banner">
                  当前活跃知识库已十分整洁，暂未发现待归档的过往年度、已结项项目或已完成事项。
                </div>
              )}
              {!archiveLoading && (archiveItems?.length ?? 0) > 0 && (
                <>
                  <div className="kb-summary-banner" style={{ marginBottom: 12 }}>
                    共识别出 <strong>{archiveItems!.length}</strong> 项建议归档条目。归档后默认在活跃视图隐藏，完整保留所有关联边与原文依据，可随时在「已归档」中恢复。
                  </div>
                  <ul className="kb-check-list">
                    {archiveItems!.map(item => {
                      const key = `${item.target_kind}:${item.target_id}`;
                      return (
                        <li key={key}>
                          <label className="kb-check-row">
                            <input
                              type="checkbox"
                              checked={Boolean(archiveChecked[key])}
                              onChange={e => setArchiveChecked(prev => ({ ...prev, [key]: e.target.checked }))}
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
          )}
        </div>

        <div className="kb-modal-footer">
          <button type="button" className="btn-secondary" disabled={merging || archiveApplying} onClick={onClose}>完成</button>
          {activeTab === 'curate' && chosenGroups.length > 0 && (
            <button type="button" className="btn-primary" disabled={merging} onClick={() => void mergeSelected()}>
              <GitMerge size={14} strokeWidth={1.8} aria-hidden="true" />
              <span>{merging ? '正在合并…' : `合并选中重复项 (${chosenGroups.length})`}</span>
            </button>
          )}
          {activeTab === 'archive' && chosenArchives.length > 0 && (
            <button type="button" className="btn-primary" disabled={archiveApplying} onClick={() => void applySelectedArchive()}>
              <Archive size={14} strokeWidth={1.8} aria-hidden="true" />
              <span>{archiveApplying ? '正在归档…' : `应用历史归档 (${chosenArchives.length})`}</span>
            </button>
          )}
        </div>
      </div>
    </div>
  );

  if (typeof document === 'undefined') return modalContent;
  return createPortal(modalContent, document.body);
}
