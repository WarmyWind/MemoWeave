import { useEffect, useMemo, useRef, useState } from 'react';
import { Archive, ArchiveRestore, Edit3, Link2, Plus, Target, Trash2, Users, X } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbArchiveItems,
  kbCreateEdge,
  kbDeleteEdge,
  kbDeleteNode,
  kbRestoreNode,
  kbUnarchiveItems,
  kbUpdateNode,
  type KbGraphEdge,
  type KbGraphNode,
} from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import { GraphEdgeReader } from './GraphEdgeReader';
import { GraphNodeReader } from './GraphNodeReader';
import { NodeBacklinksSection } from './NodeBacklinksSection';
import { CREATABLE_NODE_KINDS, kbEdgeToGraphEdge, kbNodeToGraphNode, kindVisual, parseCsvTags, RELATION_PRESETS } from './kbTaxonomy';
import { graphRelation } from './presentation';

interface Props {
  node: KbGraphNode;
  allNodes: KbGraphNode[];
  allEdges: KbGraphEdge[];
  epochKey: string;
  isActiveEgoRoot?: boolean;
  externalEditNonce?: number;
  onClose: () => void;
  onFocusNode: (node: KbGraphNode) => void;
  onSelectPeer: (nodeId: string) => void;
  onOpenPeople: (nodeId: string, label?: string) => void;
  onEvent: (id: string) => void;
  onObservation: (id: string) => void;
  onMutated: () => void;
}

export function GraphInspectorDrawer({
  node,
  allNodes,
  allEdges,
  epochKey,
  isActiveEgoRoot = false,
  externalEditNonce = 0,
  onClose,
  onFocusNode,
  onSelectPeer,
  onOpenPeople,
  onEvent,
  onObservation,
  onMutated,
}: Props) {
  const [editing, setEditing] = useState(false);
  const [addingRel, setAddingRel] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [activeEdgeId, setActiveEdgeId] = useState<string | null>(null);
  const [relationsExpanded, setRelationsExpanded] = useState(false);

  // Edit form fields
  const [editTitle, setEditTitle] = useState(node.label);
  const [editKind, setEditKind] = useState(node.kind);
  const [editSummary, setEditSummary] = useState(node.summary);
  const [editTags, setEditTags] = useState(node.tags.join(', '));
  const [editAliases, setEditAliases] = useState(node.aliases.join(', '));
  const [editProjectId, setEditProjectId] = useState(node.project_id ?? '');
  const [editRole, setEditRole] = useState(node.role ?? '');
  const [editIdentity, setEditIdentity] = useState(node.identity ?? '');

  // Add edge fields
  const [targetId, setTargetId] = useState('');
  const [relTargetFilter, setRelTargetFilter] = useState('');
  const [relPreset, setRelPreset] = useState<string>(RELATION_PRESETS[0].relation);
  const [customRelLabel, setCustomRelLabel] = useState('');
  const scrollRef = useRef<HTMLDivElement>(null);
  const editTitleInputRef = useRef<HTMLInputElement>(null);
  const lastEditNonceRef = useRef(externalEditNonce);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 0;
    }
  }, [node.id]);

  const tagsKey = node.tags.join('\0');
  const aliasesKey = node.aliases.join('\0');

  useEffect(() => {
    setEditing(false);
    setAddingRel(false);
    setRelTargetFilter('');
    setCustomRelLabel('');
    setConfirmDelete(false);
    setError('');
    setActiveEdgeId(null);
    setRelationsExpanded(false);
    setEditTitle(node.label);
    setEditKind(node.kind);
    setEditSummary(node.summary);
    setEditTags(node.tags.join(', '));
    setEditAliases(node.aliases.join(', '));
    setEditProjectId(node.project_id ?? '');
    setEditRole(node.role ?? '');
    setEditIdentity(node.identity ?? '');
  }, [node.id, node.label, node.summary, node.kind, node.project_id, node.role, node.identity, tagsKey, aliasesKey]);

  useEffect(() => {
    if (externalEditNonce > 0 && externalEditNonce !== lastEditNonceRef.current) {
      lastEditNonceRef.current = externalEditNonce;
      setEditing(true);
      requestAnimationFrame(() => editTitleInputRef.current?.focus());
    }
  }, [externalEditNonce]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.defaultPrevented) {
        if (document.querySelector('dialog[open], [aria-modal="true"]')) return;
        e.preventDefault();
        e.stopPropagation();
        if (editing) setEditing(false);
        else if (addingRel) setAddingRel(false);
        else if (confirmDelete) setConfirmDelete(false);
        else onClose();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [editing, addingRel, confirmDelete, onClose]);

  const nodeById = useMemo(() => new Map(allNodes.map(n => [n.id, n])), [allNodes]);
  const projects = useMemo(() => allNodes.filter(n => n.kind === 'project' && !n.archived && n.id !== node.id), [allNodes, node.id]);
  const otherNodes = useMemo(() => allNodes.filter(n => n.id !== node.id && !n.archived), [allNodes, node.id]);
  const filteredTargetNodes = useMemo(() => {
    const q = relTargetFilter.trim().toLowerCase();
    if (!q) return otherNodes;
    return otherNodes.filter(n =>
      n.label.toLowerCase().includes(q) ||
      kindVisual(n.kind).label.toLowerCase().includes(q) ||
      n.aliases.some(a => a.toLowerCase().includes(q)),
    );
  }, [otherNodes, relTargetFilter]);

  // Deduplicated direct relations grouped by (peerId, relationLabel)
  const directRelations = useMemo(() => {
    const map = new Map<string, { edge: KbGraphEdge; peer: KbGraphNode; totalCount: number }>();
    for (const edge of allEdges) {
      if (edge.from !== node.id && edge.to !== node.id) continue;
      const peerId = edge.from === node.id ? edge.to : edge.from;
      const peer = nodeById.get(peerId);
      if (!peer) continue;
      const relLabel = edge.relation_label || graphRelation(edge.relation);
      const bucketKey = `${peerId}\0${relLabel}`;
      const existing = map.get(bucketKey);
      if (!existing) {
        map.set(bucketKey, { edge, peer, totalCount: Math.max(1, edge.count || 1) });
      } else {
        existing.totalCount += Math.max(1, edge.count || 1);
      }
    }
    return [...map.values()].sort((a, b) => kindVisual(a.peer.kind).order - kindVisual(b.peer.kind).order);
  }, [allEdges, node.id, nodeById]);

  const directPeerIds = useMemo(
    () => new Set(directRelations.map(r => r.peer.id)),
    [directRelations],
  );
  const shownRelations = relationsExpanded ? directRelations.slice(0, 40) : directRelations.slice(0, 8);
  const visual = kindVisual(node.kind);
  const { folder, name } = splitSourcePath(node.label);

  async function saveEdit(e: React.FormEvent) {
    e.preventDefault();
    if (!editTitle.trim() || busy) return;
    setBusy(true);
    setError('');
    try {
      await kbUpdateNode({
        node_id: node.id,
        kind: editKind,
        title: editTitle.trim(),
        summary: editSummary.trim(),
        tags: parseCsvTags(editTags),
        aliases: parseCsvTags(editAliases),
        project_id: editKind !== 'project' ? (editProjectId || null) : null,
        role: editKind === 'person' ? (editRole.trim() || null) : undefined,
        identity: editKind === 'person' ? (editIdentity.trim() || null) : undefined,
      });
      toast.success('节点已更新');
      setEditing(false);
      onMutated();
    } catch (err) {
      setError(err instanceof Error ? err.message : '更新节点失败。');
    } finally {
      setBusy(false);
    }
  }

  async function addRelation(e: React.FormEvent) {
    e.preventDefault();
    const chosenTarget = filteredTargetNodes.some(n => n.id === targetId)
      ? targetId
      : filteredTargetNodes[0]?.id;
    if (!chosenTarget || busy) return;
    setBusy(true);
    setError('');
    try {
      const cleanedCustom = customRelLabel.replace(/[\u0000-\u001F\u007F]/g, '').trim();
      if (customRelLabel.length > 0 && !cleanedCustom) {
        setError('自定义关系名称不能为空。');
        setBusy(false);
        return;
      }
      const preset = RELATION_PRESETS.find(p => p.relation === relPreset) ?? RELATION_PRESETS[RELATION_PRESETS.length - 1];
      const useCustom = cleanedCustom.length > 0;
      const label = useCustom ? cleanedCustom.slice(0, 64) : preset.label;
      await kbCreateEdge({
        source_id: node.id,
        target_id: chosenTarget,
        relation: useCustom ? undefined : preset.relation,
        relation_label: label,
      });
      toast.success(`已添加关系「${label}」`);
      setAddingRel(false);
      setTargetId('');
      setRelTargetFilter('');
      setCustomRelLabel('');
      onMutated();
    } catch (err) {
      setError(err instanceof Error ? err.message : '添加关系失败。');
    } finally {
      setBusy(false);
    }
  }

  async function removeEdge(edge: KbGraphEdge) {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      await kbDeleteEdge(edge.id);
      toast.success('已删除该条关系');
      if (activeEdgeId === edge.id) setActiveEdgeId(null);
      onMutated();
    } catch (err) {
      setError(err instanceof Error ? err.message : '删除关系失败。');
    } finally {
      setBusy(false);
    }
  }

  async function toggleArchive() {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      if (node.archived) {
        await kbUnarchiveItems([{ target_kind: 'node', target_id: node.id }]);
        toast.success(`已取消归档「${name}」`);
      } else {
        await kbArchiveItems([{ target_kind: 'node', target_id: node.id }], '手动归档', '用户在图谱详情归档');
        toast.success(`已归档「${name}」`, {
          duration: 5000,
          action: {
            label: '撤销',
            onClick: () => {
              void kbUnarchiveItems([{ target_kind: 'node', target_id: node.id }]).then(() => {
                toast.success('已撤销归档');
                onMutated();
              });
            },
          },
        });
      }
      onMutated();
    } catch (err) {
      setError(err instanceof Error ? err.message : '归档状态更新失败。');
    } finally {
      setBusy(false);
    }
  }

  async function confirmDeleteNode() {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      const res = await kbDeleteNode(node.id);
      onClose();
      onMutated();
      toast.success(`已删除节点「${name}」`, {
        duration: 5500,
        action: {
          label: '撤销删除',
          onClick: () => {
            void kbRestoreNode(res.restore_token).then(() => {
              toast.success(`已恢复节点「${name}」`);
              onMutated();
            });
          },
        },
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : '删除节点失败。');
    } finally {
      setBusy(false);
    }
  }

  const isSystemNode = node.origin === 'system' && !node.id.startsWith('kb-') && !node.id.startsWith('kb:');
  const hasSystemRelation = directRelations.some(r => r.edge.origin === 'system');
  const showNodeReader = isSystemNode || node.evidence_count > 0 || (node.origin !== 'manual' && hasSystemRelation);
  const legacyNode = useMemo(() => kbNodeToGraphNode(node), [node]);

  return (
    <aside className="graph-detail graph-detail-drawer" aria-label="图谱节点详情">
      <div className="graph-detail-bar">
        <div className="graph-detail-bar-title">
          <span className="graph-kind-badge" data-kind={node.kind}>{visual.label}</span>
          {node.archived && <span className="kb-chip is-warn">已归档</span>}
          {node.origin === 'manual' && <span className="kb-chip">手动创建</span>}
          {node.origin === 'curated' && <span className="kb-chip is-accent">本地去重整理</span>}
          {node.origin === 'llm_woven' && <span className="kb-chip is-accent">AI 织网</span>}
        </div>
        <button type="button" aria-label="关闭节点详情" onClick={onClose}><X size={16} strokeWidth={1.8} /></button>
      </div>

      <div className="graph-detail-scroll" ref={scrollRef}>
        <div className="graph-detail-actions">
          <button type="button" className="btn-secondary" onClick={() => setEditing(v => !v)}>
            <Edit3 size={13} strokeWidth={1.8} aria-hidden="true" /><span>{editing ? '取消编辑' : '编辑'}</span>
          </button>
          {!isActiveEgoRoot && (
            <button type="button" className="btn-secondary" title="以该节点为核心展开全部关联图谱" onClick={() => onFocusNode(node)}>
              <Target size={13} strokeWidth={1.8} aria-hidden="true" /><span>以此为核心展开</span>
            </button>
          )}
          {node.kind === 'person' && (
            <button type="button" className="btn-secondary" onClick={() => onOpenPeople(node.entity ? `entity:${node.entity}` : node.id, node.label)}>
              <Users size={13} strokeWidth={1.8} aria-hidden="true" /><span>人物档案</span>
            </button>
          )}
          <button type="button" className="btn-secondary" disabled={busy} onClick={() => void toggleArchive()}>
            {node.archived ? <ArchiveRestore size={13} strokeWidth={1.8} aria-hidden="true" /> : <Archive size={13} strokeWidth={1.8} aria-hidden="true" />}
            <span>{node.archived ? '取消归档' : '归档'}</span>
          </button>
          {!confirmDelete ? (
            <button type="button" className="btn-secondary graph-btn-danger" disabled={busy} onClick={() => setConfirmDelete(true)}>
              <Trash2 size={13} strokeWidth={1.8} aria-hidden="true" /><span>删除</span>
            </button>
          ) : (
            <div className="graph-delete-confirm">
              <button type="button" className="btn-danger-sm" disabled={busy} onClick={() => void confirmDeleteNode()}>确认删除</button>
              <button type="button" className="btn-secondary" disabled={busy} onClick={() => setConfirmDelete(false)}>取消</button>
            </div>
          )}
        </div>

        {error && <p className="detail-error" role="alert">{error}</p>}

        {editing ? (
          <form
            className="graph-inline-form"
            onSubmit={e => void saveEdit(e)}
            onKeyDown={e => {
              if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && !busy && editTitle.trim()) {
                e.preventDefault();
                e.currentTarget.requestSubmit();
              }
            }}
          >
            <div className="kb-field">
              <label htmlFor="kb-edit-title">名称 / 标题</label>
              <input ref={editTitleInputRef} id="kb-edit-title" value={editTitle} onChange={e => setEditTitle(e.target.value)} required />
            </div>
            <div className="kb-field">
              <label htmlFor="kb-edit-kind">类型</label>
              <select id="kb-edit-kind" value={editKind} onChange={e => setEditKind(e.target.value)}>
                {CREATABLE_NODE_KINDS.map(k => <option key={k.value} value={k.value}>{k.label}</option>)}
                {!CREATABLE_NODE_KINDS.some(k => k.value === editKind) && <option value={editKind}>{visual.label}</option>}
              </select>
            </div>
            <div className="kb-field">
              <label htmlFor="kb-edit-summary">摘要 / 备注</label>
              <textarea id="kb-edit-summary" rows={3} value={editSummary} onChange={e => setEditSummary(e.target.value)} placeholder="补充背景与核心结论…" />
            </div>
            <div className="kb-field">
              <label htmlFor="kb-edit-tags">标签（逗号分隔）</label>
              <input id="kb-edit-tags" value={editTags} onChange={e => setEditTags(e.target.value)} placeholder="架构, Q4, 重要" />
            </div>
            <div className="kb-field">
              <label htmlFor="kb-edit-aliases">别名 / 称呼（逗号分隔）</label>
              <input id="kb-edit-aliases" value={editAliases} onChange={e => setEditAliases(e.target.value)} placeholder="知微, Apollo" />
            </div>
            {editKind === 'person' && (
              <div className="kb-field-row">
                <div className="kb-field">
                  <label htmlFor="kb-edit-identity">身份</label>
                  <input id="kb-edit-identity" value={editIdentity} onChange={e => setEditIdentity(e.target.value)} />
                </div>
                <div className="kb-field">
                  <label htmlFor="kb-edit-role">项目角色</label>
                  <input id="kb-edit-role" value={editRole} onChange={e => setEditRole(e.target.value)} />
                </div>
              </div>
            )}
            {editKind !== 'project' && projects.length > 0 && (
              <div className="kb-field">
                <label htmlFor="kb-edit-proj">归属项目</label>
                <select id="kb-edit-proj" value={editProjectId} onChange={e => setEditProjectId(e.target.value)}>
                  <option value="">无归属项目</option>
                  {projects.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}
                </select>
              </div>
            )}
            <div className="graph-inline-form-actions">
              <button type="button" className="btn-secondary" disabled={busy} onClick={() => setEditing(false)}>取消</button>
              <button type="submit" className="btn-primary" disabled={busy || !editTitle.trim()}>{busy ? '保存中…' : '保存修改'}</button>
            </div>
          </form>
        ) : (
          <>
            <h2 title={node.label}>{name}</h2>
            {folder && <p className="graph-node-folder" title={folder}>{folder}</p>}
            {node.summary && <p className="graph-kb-summary">{node.summary}</p>}
            {(node.identity || node.role) && (
              <p className="graph-node-note">{[node.identity, node.role].filter(Boolean).join(' · ')}</p>
            )}
            {(node.tags.length > 0 || node.aliases.length > 0) && (
              <div className="kb-pill-row" style={{ marginBottom: 10 }}>
                {node.tags.map(t => <span key={`tag-${t}`} className="kb-chip is-accent">#{t}</span>)}
                {node.aliases.map(a => <span key={`al-${a}`} className="kb-chip">别名：{a}</span>)}
              </div>
            )}
            {node.archived && (node.archive_bucket || node.archive_reason) && (
              <p className="graph-node-note">归档分类：{node.archive_bucket || '已归档'}{node.archive_reason ? ` · ${node.archive_reason}` : ''}</p>
            )}
            {showNodeReader ? (
              <GraphNodeReader
                node={legacyNode}
                eventId={null}
                after={null}
                focus={null}
                epochKey={epochKey}
                onEvent={onEvent}
                onObservation={onObservation}
                origin={node.origin}
                silentOnMissing
              />
            ) : (
              <p className="graph-node-note">
                {node.origin === 'manual'
                  ? '手动创建节点'
                  : node.origin === 'llm_woven'
                    ? 'AI 深度梳理自本机工作资料与跨文档脉络。'
                    : '整理自本机工作资料与历史记录。'}
              </p>
            )}
          </>
        )}

        <section className="graph-relations">
          <div className="graph-relations-head">
            <h3>直接关系 · {directRelations.length}</h3>
            <button type="button" className="graph-rel-add-btn" onClick={() => setAddingRel(v => !v)}>
              <Plus size={12} strokeWidth={2} aria-hidden="true" /><span>添加关系</span>
            </button>
          </div>

          {addingRel && (
            <form className="graph-inline-form is-compact" onSubmit={e => void addRelation(e)}>
              <div className="kb-field">
                <label htmlFor="kb-edge-target-search">目标节点</label>
                {otherNodes.length > 6 && (
                  <input
                    id="kb-edge-target-search"
                    type="search"
                    value={relTargetFilter}
                    onChange={e => setRelTargetFilter(e.target.value)}
                    placeholder="输入名称或别名快速筛选目标节点…"
                    style={{ marginBottom: 4 }}
                  />
                )}
                <select
                  id="kb-edge-target"
                  aria-label="选择目标节点"
                  value={filteredTargetNodes.some(n => n.id === targetId) ? targetId : (filteredTargetNodes[0]?.id || '')}
                  onChange={e => setTargetId(e.target.value)}
                >
                  {filteredTargetNodes.length === 0 ? (
                    <option value="">无匹配目标节点</option>
                  ) : (
                    filteredTargetNodes.map(n => <option key={n.id} value={n.id}>[{kindVisual(n.kind).label}] {n.label}</option>)
                  )}
                </select>
              </div>
              <div className="kb-field">
                <label htmlFor="kb-edge-rel">关系类型</label>
                <select id="kb-edge-rel" value={relPreset} onChange={e => setRelPreset(e.target.value)}>
                  {RELATION_PRESETS.map(p => <option key={p.relation} value={p.relation}>{p.label}</option>)}
                </select>
              </div>
              <div className="kb-field">
                <label htmlFor="kb-edge-custom-rel">自定义关系</label>
                <input
                  id="kb-edge-custom-rel"
                  value={customRelLabel}
                  maxLength={64}
                  onChange={e => setCustomRelLabel(e.target.value)}
                  placeholder="可选，留空使用上方类型（最多 64 字）"
                />
              </div>
              <div className="graph-inline-form-actions">
                <button type="button" className="btn-secondary" disabled={busy} onClick={() => { setAddingRel(false); setRelTargetFilter(''); setCustomRelLabel(''); }}>取消</button>
                <button type="submit" className="btn-primary" disabled={busy || !filteredTargetNodes.length || (customRelLabel.length > 0 && !customRelLabel.trim())}><Link2 size={13} /><span>创建关系</span></button>
              </div>
            </form>
          )}

          {directRelations.length === 0 ? (
            <p className="muted" style={{ fontSize: 12 }}>暂无直接关系，可点击上方「添加关系」手动建立关联。</p>
          ) : (
            <ul>
              {shownRelations.map(({ edge, peer, totalCount }, index) => {
                const active = activeEdgeId === edge.id;
                const detailsId = `graph-edge-detail-${index}`;
                const sp = splitSourcePath(peer.label);
                const relText = edge.relation_label || graphRelation(edge.relation);
                const sub = [
                  totalCount > 1 ? `${relText} ×${totalCount}` : relText,
                  edge.status === 'candidate_scope' ? '待核对' : '',
                  sp.folder,
                ].filter(Boolean).join(' · ');
                const isSysEdge = edge.origin === 'system' && edge.id.startsWith('sys:');
                const receipt = peer.kind === 'event' ? peer.entity : (node.kind === 'event' ? node.entity : null);
                return (
                  <li key={edge.id} className="graph-rel-item">
                    <div className="graph-rel-row">
                      <button type="button" className="graph-rel-main" title={peer.label} onClick={() => onSelectPeer(peer.id)}>
                        <span className="graph-rel-title">{sp.name}</span>
                        <span className="graph-rel-sub">{sub}</span>
                      </button>
                      <div className="graph-rel-ops">
                        <button
                          type="button"
                          className="graph-rel-btn"
                          aria-expanded={active}
                          aria-controls={active ? detailsId : undefined}
                          onClick={() => setActiveEdgeId(active ? null : edge.id)}
                        >
                          {active ? '收起' : '依据'}
                        </button>
                        <button
                          type="button"
                          className="graph-rel-btn graph-rel-del"
                          aria-label={`删除与${peer.label}的关系`}
                          title="删除此关系"
                          disabled={busy}
                          onClick={() => void removeEdge(edge)}
                        >
                          ×
                        </button>
                      </div>
                    </div>
                    {active && (
                      isSysEdge ? (
                        <GraphEdgeReader
                          id={detailsId}
                          edge={kbEdgeToGraphEdge(edge)}
                          eventId={null}
                          after={null}
                          focus={null}
                          onReceipt={receipt ? () => onEvent(receipt) : undefined}
                        />
                      ) : (
                        <section id={detailsId} className="graph-edge-evidence">
                          <p>{node.label} → {peer.label}</p>
                          <p>
                            {edge.origin === 'manual'
                              ? '用户手动建立的关系'
                              : edge.origin === 'llm_woven'
                                ? 'AI 深度梳理关联'
                                : '知识库自动提取关联'}{' '}
                            · {relText}
                          </p>
                          {edge.note && <p>{edge.note}</p>}
                        </section>
                      )
                    )}
                  </li>
                );
              })}
            </ul>
          )}
          {directRelations.length > 8 && (
            <button type="button" className="graph-rel-more" onClick={() => setRelationsExpanded(v => !v)}>
              {relationsExpanded ? '收起关联列表' : `展开其余 ${directRelations.length - 8} 条关联`}
            </button>
          )}
        </section>

        <NodeBacklinksSection
          nodeId={node.id}
          epochKey={epochKey}
          excludePeerIds={directPeerIds}
          onSelectPeer={onSelectPeer}
          onEvent={onEvent}
          onMutated={onMutated}
        />
      </div>
    </aside>
  );
}
