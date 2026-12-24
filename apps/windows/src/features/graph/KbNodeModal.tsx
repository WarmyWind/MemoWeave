import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { PlusCircle } from 'lucide-react';
import { toast } from 'sonner';
import { kbCreateNode, type KbGraphNode } from '../../bridge';
import { CREATABLE_NODE_KINDS, parseCsvTags } from './kbTaxonomy';
import './kb-modals.css';

interface Props {
  open: boolean;
  projects: KbGraphNode[];
  onClose: () => void;
  onCreated: (node: KbGraphNode) => void;
}

export function KbNodeModal({ open, projects, onClose, onCreated }: Props) {
  const [kind, setKind] = useState<string>('project');
  const [title, setTitle] = useState('');
  const [summary, setSummary] = useState('');
  const [tagsText, setTagsText] = useState('');
  const [aliasesText, setAliasesText] = useState('');
  const [projectId, setProjectId] = useState('');
  const [role, setRole] = useState('');
  const [identity, setIdentity] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    setError('');
    setTitle('');
    setSummary('');
    setTagsText('');
    setAliasesText('');
    setProjectId('');
    setRole('');
    setIdentity('');
  }, [open]);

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

  if (!open) return null;

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const cleanTitle = title.trim();
    if (!cleanTitle || busy) return;
    setBusy(true);
    setError('');
    try {
      const node = await kbCreateNode({
        kind,
        title: cleanTitle,
        summary: summary.trim() || undefined,
        tags: parseCsvTags(tagsText),
        aliases: parseCsvTags(aliasesText),
        project_id: kind !== 'project' && projectId ? projectId : null,
        role: kind === 'person' && role.trim() ? role.trim() : null,
        identity: kind === 'person' && identity.trim() ? identity.trim() : null,
      });
      toast.success(`已创建节点「${node.label}」`);
      onCreated(node);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : '创建节点失败。');
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="kb-modal-backdrop" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
      <form className="kb-modal" role="dialog" aria-modal="true" aria-label="新建知识图谱节点" onSubmit={e => void submit(e)}>
        <div className="kb-modal-head">
          <h2><PlusCircle size={16} strokeWidth={1.9} aria-hidden="true" />新建知识节点</h2>
          <button type="button" className="kb-modal-close" aria-label="关闭弹窗" onClick={onClose}>×</button>
        </div>
        <div className="kb-modal-body">
          <div className="kb-field">
            <label>节点类型</label>
            <div className="kb-kind-pills" role="group" aria-label="选择节点类型">
              {CREATABLE_NODE_KINDS.map(item => (
                <button key={item.value} type="button" aria-pressed={kind === item.value} onClick={() => setKind(item.value)}>
                  {item.label}
                </button>
              ))}
            </div>
          </div>
          <div className="kb-field">
            <label htmlFor="kb-new-node-title">节点标题 / 名称 *</label>
            <input
              id="kb-new-node-title"
              autoFocus
              required
              maxLength={120}
              placeholder={kind === 'project' ? '例如：阿波罗重构' : kind === 'person' ? '例如：林知微' : kind === 'decision' ? '例如：采用 SQLite 混合检索方案' : '输入节点名称…'}
              value={title}
              onChange={e => setTitle(e.target.value)}
            />
          </div>
          <div className="kb-field">
            <label htmlFor="kb-new-node-summary">摘要 / 备注</label>
            <textarea
              id="kb-new-node-summary"
              rows={3}
              placeholder="记录背景、核心结论或说明…"
              value={summary}
              onChange={e => setSummary(e.target.value)}
            />
          </div>
          <div className="kb-field-row">
            <div className="kb-field">
              <label htmlFor="kb-new-node-tags">标签（逗号分隔）</label>
              <input id="kb-new-node-tags" placeholder="例如：核心, Q4, 架构" value={tagsText} onChange={e => setTagsText(e.target.value)} />
            </div>
            <div className="kb-field">
              <label htmlFor="kb-new-node-aliases">别名 / 称呼（逗号分隔）</label>
              <input id="kb-new-node-aliases" placeholder="例如：知微, Apollo" value={aliasesText} onChange={e => setAliasesText(e.target.value)} />
            </div>
          </div>
          {kind === 'person' && (
            <div className="kb-field-row">
              <div className="kb-field">
                <label htmlFor="kb-new-node-identity">身份 / 部门</label>
                <input id="kb-new-node-identity" placeholder="例如：产品负责人" value={identity} onChange={e => setIdentity(e.target.value)} />
              </div>
              <div className="kb-field">
                <label htmlFor="kb-new-node-role">项目角色</label>
                <input id="kb-new-node-role" placeholder="例如：评审主持人" value={role} onChange={e => setRole(e.target.value)} />
              </div>
            </div>
          )}
          {kind !== 'project' && projects.length > 0 && (
            <div className="kb-field">
              <label htmlFor="kb-new-node-project">归属项目（可选）</label>
              <select id="kb-new-node-project" value={projectId} onChange={e => setProjectId(e.target.value)}>
                <option value="">暂不归属特定项目</option>
                {projects.map(p => (
                  <option key={p.id} value={p.id}>{p.label}</option>
                ))}
              </select>
            </div>
          )}
          {error && <p className="detail-error" role="alert">{error}</p>}
        </div>
        <div className="kb-modal-footer">
          <button type="button" className="btn-secondary" disabled={busy} onClick={onClose}>取消</button>
          <button type="submit" className="btn-primary" disabled={busy || !title.trim()}>{busy ? '正在创建…' : '创建节点'}</button>
        </div>
      </form>
    </div>,
    document.body,
  );
}
