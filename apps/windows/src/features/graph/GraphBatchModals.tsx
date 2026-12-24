import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { FolderInput, Sparkles, Tag, Trash2 } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbBatchDeleteNodes,
  kbBatchGroupProject,
  kbReorganizeSelection,
  undoKbAction,
  type KbGraphNode,
  type KbReorganizeMode,
} from '../../bridge';
import './kb-modals.css';

const RECLASSIFY_KINDS: Array<{ id: string; label: string }> = [
  { id: 'project', label: '项目' },
  { id: 'topic', label: '主题' },
  { id: 'document', label: '文档资料' },
  { id: 'person', label: '人物' },
  { id: 'decision', label: '关键决策' },
  { id: 'task', label: '任务待办' },
  { id: 'note', label: '手记' },
  { id: 'event', label: '工作事件' },
  { id: 'fact', label: '事实结论' },
];

export function GraphReorganizeModal({
  open,
  initialMode = 'auto_organize',
  selectedNodes,
  projects,
  onClose,
  onCompleted,
}: {
  open: boolean;
  initialMode?: KbReorganizeMode;
  selectedNodes: KbGraphNode[];
  projects: KbGraphNode[];
  onClose: () => void;
  onCompleted: () => void;
}) {
  const [mode, setMode] = useState<KbReorganizeMode>(initialMode);
  const [targetKind, setTargetKind] = useState<string>('topic');
  const [projectChoice, setProjectChoice] = useState<string>('__new__');
  const [newProjectTitle, setNewProjectTitle] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    if (!open) return;
    setMode(initialMode);
    setError('');
    setNewProjectTitle('');
    setProjectChoice(projects.length > 0 ? projects[0].id : '__new__');
  }, [open, initialMode, projects]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, onClose]);

  if (!open) return null;

  const nodeIds = selectedNodes.map(n => n.id);
  const preview = selectedNodes.slice(0, 6);
  const extra = Math.max(0, selectedNodes.length - preview.length);

  async function handleApply() {
    if (!nodeIds.length || busy) return;
    setBusy(true);
    setError('');
    try {
      if (mode === 'group_project') {
        const useNew = projectChoice === '__new__';
        const title = newProjectTitle.trim();
        if (useNew && !title) {
          setError('请输入新项目名称，或选择已有项目。');
          setBusy(false);
          return;
        }
        const res = await kbBatchGroupProject({
          node_ids: nodeIds,
          project_id: useNew ? null : projectChoice,
          new_project_title: useNew ? title : null,
        });
        toast.success(`${res.message}（可按 Ctrl+Z 撤销）`);
      } else if (mode === 'reclassify') {
        const res = await kbReorganizeSelection({
          node_ids: nodeIds,
          mode: 'reclassify',
          target_kind: targetKind,
        });
        toast.success(`${res.summary}（可按 Ctrl+Z 撤销）`);
      } else {
        const res = await kbReorganizeSelection({
          node_ids: nodeIds,
          mode: 'auto_organize',
        });
        toast.success(`${res.summary}（可按 Ctrl+Z 撤销）`);
      }
      onCompleted();
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : '重新整理所选节点失败。');
    } finally {
      setBusy(false);
    }
  }

  const content = (
    <div className="kb-modal-backdrop" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="kb-modal" role="dialog" aria-modal="true" aria-label="重新整理所选图谱节点">
        <div className="kb-modal-head">
          <h2>
            {mode === 'group_project' ? (
              <FolderInput size={16} strokeWidth={1.9} aria-hidden="true" />
            ) : (
              <Sparkles size={16} strokeWidth={1.9} aria-hidden="true" />
            )}
            {mode === 'group_project' ? '将所选节点归入同一项目' : '重新整理所选内容'}
          </h2>
          <button type="button" className="kb-modal-close" aria-label="关闭弹窗" onClick={onClose}>×</button>
        </div>

        <div className="kb-modal-body">
          <div className="kb-field">
            <label>已选范围（共 {nodeIds.length} 个节点，仅操作此范围，操作支持 Ctrl+Z 一键撤销）</label>
            <div className="kb-pill-row">
              {preview.map(n => (
                <span key={n.id} className="kb-chip is-accent">{n.label}</span>
              ))}
              {extra > 0 && <span className="kb-chip">+{extra} 项</span>}
            </div>
          </div>

          <div className="kb-field">
            <label>整理方式</label>
            <div className="kb-reorg-options" role="radiogroup" aria-label="整理方式">
              <button
                type="button"
                role="radio"
                aria-checked={mode === 'auto_organize'}
                className={`kb-reorg-option${mode === 'auto_organize' ? ' is-selected' : ''}`}
                onClick={() => setMode('auto_organize')}
              >
                <Sparkles size={14} strokeWidth={1.9} aria-hidden="true" />
                <div>
                  <strong>自动去重并建立关联</strong>
                  <small>合并所选范围内的重复节点，为孤立节点补齐项目归属与主题关联。</small>
                </div>
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={mode === 'group_project'}
                className={`kb-reorg-option${mode === 'group_project' ? ' is-selected' : ''}`}
                onClick={() => setMode('group_project')}
              >
                <FolderInput size={14} strokeWidth={1.9} aria-hidden="true" />
                <div>
                  <strong>归入同一项目</strong>
                  <small>将所选节点统一关联到已有项目，或直接新建一个项目节点聚合管理。</small>
                </div>
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={mode === 'reclassify'}
                className={`kb-reorg-option${mode === 'reclassify' ? ' is-selected' : ''}`}
                onClick={() => setMode('reclassify')}
              >
                <Tag size={14} strokeWidth={1.9} aria-hidden="true" />
                <div>
                  <strong>统一修改节点类型</strong>
                  <small>批量修正所选节点的知识分类（如统一设为「主题」「文档资料」「决策」）。</small>
                </div>
              </button>
            </div>
          </div>

          {mode === 'group_project' && (
            <div className="kb-field">
              <label htmlFor="kb-batch-project-select">目标项目</label>
              <select
                id="kb-batch-project-select"
                value={projectChoice}
                onChange={e => setProjectChoice(e.target.value)}
              >
                {projects.map(p => (
                  <option key={p.id} value={p.id}>已有项目：{p.label}</option>
                ))}
                <option value="__new__">+ 新建独立项目…</option>
              </select>
              {projectChoice === '__new__' && (
                <input
                  type="text"
                  maxLength={160}
                  placeholder="输入新项目名称（例如：2026 Q2 权限穿测专项）"
                  value={newProjectTitle}
                  onChange={e => setNewProjectTitle(e.target.value)}
                />
              )}
            </div>
          )}

          {mode === 'reclassify' && (
            <div className="kb-field">
              <label>目标节点类型</label>
              <div className="kb-kind-pills">
                {RECLASSIFY_KINDS.map(k => (
                  <button
                    key={k.id}
                    type="button"
                    aria-pressed={targetKind === k.id}
                    onClick={() => setTargetKind(k.id)}
                  >
                    {k.label}
                  </button>
                ))}
              </div>
            </div>
          )}

          {error && <p className="detail-error" role="alert">{error}</p>}
        </div>

        <div className="kb-modal-footer">
          <button type="button" className="btn-secondary" disabled={busy} onClick={onClose}>取消</button>
          <button type="button" className="btn-primary" disabled={busy || !nodeIds.length} onClick={() => void handleApply()}>
            <span>{busy ? '正在整理…' : '应用整理'}</span>
          </button>
        </div>
      </div>
    </div>
  );

  if (typeof document === 'undefined') return content;
  return createPortal(content, document.body);
}

export function GraphBatchDeleteDialog({
  open,
  nodes,
  onClose,
  onDeleted,
}: {
  open: boolean;
  nodes: KbGraphNode[];
  onClose: () => void;
  onDeleted: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    if (!open) return;
    setError('');
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, onClose]);

  if (!open) return null;

  const ids = nodes.map(n => n.id);
  const preview = nodes.slice(0, 8);
  const extra = Math.max(0, nodes.length - preview.length);

  async function confirmDelete() {
    if (!ids.length || busy) return;
    setBusy(true);
    setError('');
    try {
      const res = await kbBatchDeleteNodes(ids);
      onDeleted();
      onClose();
      toast.success(res.message || `已删除 ${res.affected_nodes} 个图谱节点`, {
        duration: 5500,
        action: {
          label: '撤销',
          onClick: () => {
            void undoKbAction()
              .then(u => {
                toast.success(`已撤销：${u.label}`);
                onDeleted();
              })
              .catch(() => {});
          },
        },
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : '批量删除节点失败。');
    } finally {
      setBusy(false);
    }
  }

  const content = (
    <div className="kb-modal-backdrop" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
      <div className="kb-modal" role="dialog" aria-modal="true" aria-label="确认批量删除图谱节点">
        <div className="kb-modal-head">
          <h2><Trash2 size={16} strokeWidth={1.9} aria-hidden="true" />确认删除所选节点</h2>
          <button type="button" className="kb-modal-close" aria-label="关闭弹窗" onClick={onClose}>×</button>
        </div>
        <div className="kb-modal-body">
          <p style={{ margin: 0, fontSize: 13.5, lineHeight: 1.6 }}>
            确认删除选中的 <strong>{ids.length}</strong> 个图谱节点？将同时移除相连的关系边；删除后可随时按 <strong>Ctrl+Z</strong> 一键撤销恢复。
          </p>
          <div className="kb-pill-row">
            {preview.map(n => (
              <span key={n.id} className="kb-chip">{n.label}</span>
            ))}
            {extra > 0 && <span className="kb-chip is-warn">+{extra} 项</span>}
          </div>
          {error && <p className="detail-error" role="alert">{error}</p>}
        </div>
        <div className="kb-modal-footer">
          <button type="button" className="btn-secondary" disabled={busy} onClick={onClose}>取消</button>
          <button type="button" className="btn-primary kb-btn-danger-solid" disabled={busy} onClick={() => void confirmDelete()}>
            <Trash2 size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>{busy ? '正在删除…' : `确认删除 (${ids.length})`}</span>
          </button>
        </div>
      </div>
    </div>
  );

  if (typeof document === 'undefined') return content;
  return createPortal(content, document.body);
}
