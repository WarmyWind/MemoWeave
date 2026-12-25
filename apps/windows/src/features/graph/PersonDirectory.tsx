import { useEffect, useRef, useState } from 'react';
import { CheckCircle2, Edit3, FileText, GitMerge, MapPin, MessageSquare, Search, Users, X } from 'lucide-react';
import { toast } from 'sonner';
import { kbMergeNodes, kbUpdateNode, request } from '../../bridge';
import type { PersonDirectoryEntry, WorkspaceView } from '../chat/workspaceContracts';
import { parseCsvTags } from './kbTaxonomy';
import { graphRelation } from './presentation';

type Directory = Extract<WorkspaceView, { kind: 'person_directory' }>;
type Props = {
  eventId: string | null;
  initialPerson: string | null;
  initialNode: string | null;
  initialName?: string | null;
  initialAfter: string | null;
  revision: number;
  onNode: (node: string, after: string | null) => void;
  onAskPerson?: (nodeId: string) => void;
};

const voiceStates: Record<string, string> = {
  registered: '已登记',
  not_registered: '尚未登记',
  unavailable: '当前无法核对',
  needs_confirmation: '仅在核对人物后登记',
};

export function PersonDirectory({ eventId, initialPerson, initialNode, initialName = null, initialAfter, revision, onNode, onAskPerson }: Props) {
  const [directory, setDirectory] = useState<Directory | null>(null);
  const [error, setError] = useState('');
  const [draft, setDraft] = useState('');
  const [query, setQuery] = useState('');
  const [after, setAfter] = useState(initialAfter);
  const [selected, setSelected] = useState(initialNode);
  const preferredNameRef = useRef<string | null>(initialName);
  const [refresh, setRefresh] = useState(0);
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);

  // Inline edit & merge states
  const [editing, setEditing] = useState(false);
  const [editName, setEditName] = useState('');
  const [editAliases, setEditAliases] = useState('');
  const [editIdentity, setEditIdentity] = useState('');
  const [editRole, setEditRole] = useState('');
  const [merging, setMerging] = useState(false);
  const [mergeTarget, setMergeTarget] = useState('');

  useEffect(() => {
    if (initialNode || initialName) {
      preferredNameRef.current = initialName ?? null;
      if (initialNode) setSelected(initialNode);
    }
  }, [initialNode, initialName]);

  useEffect(() => {
    let live = true;
    let inFlight = false;
    setDirectory(null);
    setError('');
    setConfirm(false);
    async function read() {
      if (inFlight) return;
      inFlight = true;
      try {
        const value = await request({ kind: 'list_people', event: eventId, after, query });
        if (live) {
          if (value.kind !== 'person_directory') throw Error('人物档案暂不可读取。');
          setDirectory(value);
          setError('');
          setSelected(current => {
            const exact = current ? value.items.find(item => item.node === current) : undefined;
            if (exact) {
              preferredNameRef.current = exact.name;
              return exact.node;
            }
            const targetName = (preferredNameRef.current || '').trim().toLowerCase();
            if (targetName) {
              const matched =
                value.items.find(item => item.person && item.name.trim().toLowerCase() === targetName)
                ?? value.items.find(item => item.name.trim().toLowerCase() === targetName)
                ?? value.items.find(item => item.person && item.addresses.some(a => a.trim().toLowerCase() === targetName))
                ?? value.items.find(item => item.addresses.some(a => a.trim().toLowerCase() === targetName));
              if (matched) {
                preferredNameRef.current = matched.name;
                return matched.node;
              }
            }
            const byPerson = initialPerson ? value.items.find(item => item.person === initialPerson) : undefined;
            if (byPerson) {
              preferredNameRef.current = byPerson.name;
              return byPerson.node;
            }
            return value.items[0]?.node ?? null;
          });
        }
      } catch (cause) {
        if (live) {
          setDirectory(null);
          setError((cause as Error).message);
        }
      } finally {
        inFlight = false;
      }
    }
    void read();
    const timer = setInterval(() => void read(), 8000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [eventId, initialPerson, after, query, revision, refresh]);

  const current = directory?.items.find(entry => entry.node === selected);

  useEffect(() => {
    setEditing(false);
    setMerging(false);
    setMergeTarget('');
    if (current) {
      setEditName(current.name);
      setEditAliases(current.addresses.join(', '));
      setEditIdentity(current.identity || '');
      setEditRole(current.project_role || '');
    }
  }, [current?.node, current?.name]);

  async function revoke(entry: PersonDirectoryEntry) {
    if (!entry.voice_revision || busy) return;
    setBusy(true);
    setError('');
    try {
      const response = await request({ kind: 'revoke_voice_profile', expected_revision: entry.voice_revision });
      if (response.kind !== 'voice_profile_revoked') throw Error('撤销回执暂不可核对。');
      setConfirm(false);
      setRefresh(value => value + 1);
      toast.success('已撤销声纹登记');
    } catch (cause) {
      setError((cause as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function confirmPerson(entry: PersonDirectoryEntry) {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      const response = await request({
        kind: 'confirm_person_candidate',
        name: entry.name,
        identity: entry.identity || null,
        project_role: entry.project_role || null,
      });
      if (response.kind !== 'person_confirmed') throw Error('人物核对回执暂不可核对。');
      toast.success(`已核对并建档：${response.name}`);
      preferredNameRef.current = response.name;
      setSelected(`entity:${response.person}`);
      setRefresh(value => value + 1);
    } catch (cause) {
      setError((cause as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function savePersonEdit(e: React.FormEvent) {
    e.preventDefault();
    if (!current || !editName.trim() || busy) return;
    setBusy(true);
    setError('');
    try {
      const trimmedName = editName.trim();
      let nextNodeId = current.node;
      const saved = await kbUpdateNode({
        node_id: current.node,
        kind: 'person',
        title: trimmedName,
        aliases: parseCsvTags(editAliases),
        identity: editIdentity.trim() || null,
        role: editRole.trim() || null,
        verified: Boolean(current.person),
      });
      if (saved?.id) nextNodeId = saved.id;
      if (!current.person) {
        const res = await request({
          kind: 'confirm_person_candidate',
          name: trimmedName,
          identity: editIdentity.trim() || null,
          project_role: editRole.trim() || null,
        }).catch(() => null);
        if (res?.kind === 'person_confirmed') {
          nextNodeId = `entity:${res.person}`;
        }
      }
      preferredNameRef.current = trimmedName;
      setSelected(nextNodeId);
      toast.success(`已更新人物档案：${trimmedName}`);
      setEditing(false);
      setRefresh(value => value + 1);
    } catch (cause) {
      setError((cause as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function applyMerge(e: React.FormEvent) {
    e.preventDefault();
    if (!current || !mergeTarget || busy) return;
    setBusy(true);
    setError('');
    try {
      await kbMergeNodes(mergeTarget, [current.node]);
      const targetItem = directory?.items.find(i => i.node === mergeTarget);
      toast.success(`已将「${current.name}」合并至「${targetItem?.name ?? '目标人物'}」`);
      setMerging(false);
      preferredNameRef.current = targetItem?.name ?? null;
      setSelected(mergeTarget);
      setRefresh(value => value + 1);
    } catch (cause) {
      setError((cause as Error).message);
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    const timer = window.setTimeout(() => {
      const next = draft.trim();
      setQuery(prev => {
        if (prev === next) return prev;
        preferredNameRef.current = null;
        setAfter(null);
        return next;
      });
    }, 180);
    return () => window.clearTimeout(timer);
  }, [draft]);

  // Capture-phase Escape cancels inline edit / merge / revoke confirmation
  useEffect(() => {
    if (!editing && !merging && !confirm) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape' && !busy) {
        e.preventDefault();
        e.stopPropagation();
        setEditing(false);
        setMerging(false);
        setConfirm(false);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [editing, merging, confirm, busy]);

  const otherPeople = (directory?.items ?? []).filter(i => i.node !== current?.node);

  return (
    <div className="person-directory" aria-label="人物档案">
      <section className="person-list">
        <form
          className="person-search-form"
          onSubmit={event => {
            event.preventDefault();
            preferredNameRef.current = null;
            setQuery(draft.trim());
            setAfter(null);
            setSelected(null);
          }}
        >
          <label className="sr-only" htmlFor="person-search">查找姓名或称呼</label>
          <div className="person-search-box">
            <Search size={13} strokeWidth={1.85} className="person-search-icon" aria-hidden="true" />
            <input
              id="person-search"
              type="search"
              value={draft}
              onChange={event => setDraft(event.target.value)}
              onKeyDown={event => {
                if (event.key === 'Escape' && draft && !event.nativeEvent.isComposing && event.keyCode !== 229) {
                  event.preventDefault();
                  event.stopPropagation();
                  setDraft('');
                  setQuery('');
                }
              }}
              maxLength={120}
              placeholder="查找姓名或称呼…"
            />
            {draft && (
              <button
                type="button"
                className="person-search-clear"
                aria-label="清空人物搜索"
                onClick={() => {
                  setDraft('');
                  setQuery('');
                }}
              >
                <X size={12} strokeWidth={2} aria-hidden="true" />
              </button>
            )}
          </div>
        </form>
        {error && <p role="alert" className="settings-error">{error}</p>}
        {!directory && !error && (
          <div className="person-list-skeleton" data-testid="person-list-skeleton" role="status" aria-busy="true" aria-label="正在读取人物档案">
            <div className="person-sk-row" />
            <div className="person-sk-row" />
            <div className="person-sk-row" />
            <div className="person-sk-row" />
          </div>
        )}
        {directory?.items.length === 0 && <p className="muted">当前没有匹配的人物记录。</p>}
        <ul>
          {directory?.items.map(item => (
            <li key={item.node}>
              <button type="button" className="person-list-row" aria-pressed={selected === item.node} onClick={() => { preferredNameRef.current = item.name; setSelected(item.node); setConfirm(false); }}>
                <span className="person-list-avatar" aria-hidden="true">{item.name.trim().slice(0, 1) || '人'}</span>
                <span className="person-list-meta">
                  <strong>{item.name}</strong>
                  <small>{item.identity || item.project_role || item.addresses[0] || (item.person ? '已核对档案' : '待核对候选')}</small>
                </span>
              </button>
            </li>
          ))}
        </ul>
        {directory?.next && <button type="button" className="btn-secondary" onClick={() => { preferredNameRef.current = null; setAfter(directory.next); setSelected(null); }}>查找下一批</button>}
        {directory?.truncated && <p className="muted">当前视图显示部分已授权记录。</p>}
      </section>
      <article className="person-profile">
        <div className="person-profile-inner">
          {current ? (
            <>
              <header className="person-profile-head">
                <div className="person-profile-id">
                  <span className="person-profile-avatar" aria-hidden="true">{current.name.trim().slice(0, 1) || '人'}</span>
                  <div>
                    <div className="person-profile-name-row">
                      <h2>{current.name}</h2>
                      <span className="settings-pill" data-tone={current.person ? 'positive' : 'warning'}>{current.person ? '已核对' : '待核对'}</span>
                    </div>
                    {(current.identity || current.project_role) && (
                      <p className="muted" style={{ marginTop: 2 }}>{[current.identity, current.project_role].filter(Boolean).join(' · ')}</p>
                    )}
                  </div>
                </div>
                <div className="person-profile-actions">
                  {!current.person && (
                    <button type="button" className="btn-primary" disabled={busy} onClick={() => void confirmPerson(current)}>
                      <CheckCircle2 size={14} strokeWidth={1.8} aria-hidden="true" /><span>核对人物</span>
                    </button>
                  )}
                  <button type="button" className="btn-secondary" disabled={busy} onClick={() => { setEditing(v => !v); setMerging(false); }}>
                    <Edit3 size={14} strokeWidth={1.8} aria-hidden="true" /><span>{editing ? '取消编辑' : '编辑资料'}</span>
                  </button>
                  {otherPeople.length > 0 && (
                    <button type="button" className="btn-secondary" disabled={busy} onClick={() => { setMerging(v => !v); setEditing(false); setMergeTarget(otherPeople[0]?.node || ''); }}>
                      <GitMerge size={14} strokeWidth={1.8} aria-hidden="true" /><span>合并重复</span>
                    </button>
                  )}
                  <button type="button" className="btn-secondary" onClick={() => onNode(current.node, after)}>
                    <MapPin size={14} strokeWidth={1.8} aria-hidden="true" /><span>在图谱定位</span>
                  </button>
                  {onAskPerson && (
                    <button type="button" className="btn-secondary" onClick={() => onAskPerson(current.node)}>
                      <MessageSquare size={14} strokeWidth={1.8} aria-hidden="true" /><span>在对话中问 TA</span>
                    </button>
                  )}
                </div>
              </header>

              {editing && (
                <form className="person-edit-card" onSubmit={e => void savePersonEdit(e)}>
                  <div className="kb-field-row">
                    <div className="kb-field">
                      <label htmlFor="p-edit-name">姓名 *</label>
                      <input id="p-edit-name" value={editName} onChange={e => setEditName(e.target.value)} required />
                    </div>
                    <div className="kb-field">
                      <label htmlFor="p-edit-aliases">称呼 / 别名（逗号分隔）</label>
                      <input id="p-edit-aliases" value={editAliases} onChange={e => setEditAliases(e.target.value)} placeholder="如：知微, 小林" />
                    </div>
                  </div>
                  <div className="kb-field-row">
                    <div className="kb-field">
                      <label htmlFor="p-edit-identity">身份 / 部门</label>
                      <input id="p-edit-identity" value={editIdentity} onChange={e => setEditIdentity(e.target.value)} placeholder="如：产品负责人" />
                    </div>
                    <div className="kb-field">
                      <label htmlFor="p-edit-role">项目角色</label>
                      <input id="p-edit-role" value={editRole} onChange={e => setEditRole(e.target.value)} placeholder="如：架构评审主持人" />
                    </div>
                  </div>
                  <div className="graph-inline-form-actions">
                    <button type="button" className="btn-secondary" disabled={busy} onClick={() => setEditing(false)}>取消</button>
                    <button type="submit" className="btn-primary" disabled={busy || !editName.trim()}>{busy ? '保存中…' : '保存人物资料'}</button>
                  </div>
                </form>
              )}

              {merging && otherPeople.length > 0 && (
                <form className="person-edit-card" onSubmit={e => void applyMerge(e)}>
                  <div className="kb-field">
                    <label htmlFor="p-merge-target">将「{current.name}」合并入以下目标人物（保留全部别名、关系与来源依据）：</label>
                    <select id="p-merge-target" value={mergeTarget} onChange={e => setMergeTarget(e.target.value)}>
                      {otherPeople.map(p => (
                        <option key={p.node} value={p.node}>{p.name}{p.identity ? `（${p.identity}）` : ''}</option>
                      ))}
                    </select>
                  </div>
                  <div className="graph-inline-form-actions">
                    <button type="button" className="btn-secondary" disabled={busy} onClick={() => setMerging(false)}>取消</button>
                    <button type="submit" className="btn-primary" disabled={busy || !mergeTarget}><GitMerge size={13} /><span>确认合并</span></button>
                  </div>
                </form>
              )}

              <dl>
                <dt>称呼</dt><dd>{current.addresses.join('、') || '尚未记录'}</dd>
                <dt>身份</dt><dd>{current.identity || '尚未记录'}</dd>
                <dt>项目角色</dt><dd>{current.project_role || '尚未记录'}</dd>
                <dt>声纹</dt><dd>{voiceStates[current.voice] || '当前无法核对'}</dd>
              </dl>

              {current.voice_revision && (
                <div style={{ marginTop: 12 }}>
                  {confirm ? (
                    <>
                      <p className="muted">撤销会移除用于声音匹配的特征。人物和已有依据仍可核对。</p>
                      <div style={{ display: 'flex', gap: 8, marginTop: 8 }}>
                        <button type="button" className="btn-primary" disabled={busy} onClick={() => void revoke(current)}>确认撤销声纹</button>
                        <button type="button" className="btn-secondary" disabled={busy} onClick={() => setConfirm(false)}>返回</button>
                      </div>
                    </>
                  ) : (
                    <button type="button" className="btn-secondary" onClick={() => setConfirm(true)}>撤销声纹登记</button>
                  )}
                </div>
              )}

              {current.evidence && <><h3>原文候选依据</h3><blockquote className="person-evidence-quote">{current.evidence}</blockquote></>}
              <h3>关联记录与人物</h3>
              {current.links.length ? (
                <ul className="person-link-list">
                  {current.links.map((link, index) => (
                    <li key={`${link.node}-${link.relation}-${index}`} style={{ margin: 0 }}>
                      <button type="button" className="person-link-row" onClick={() => onNode(link.node, after)}>
                        <span className="person-link-main"><FileText size={15} strokeWidth={1.7} aria-hidden="true" /><span>{link.label}</span></span>
                        <span className="person-link-tag">{graphRelation(link.relation)}{link.status === 'candidate_scope' ? ' · 待核对' : ''} ›</span>
                      </button>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="muted">尚无当前可核对的关联记录。</p>
              )}
            </>
          ) : (
            <div className="reading-empty person-profile-empty">
              <div className="reading-empty-icon"><Users size={20} strokeWidth={1.65} aria-hidden="true" /></div>
              <h2>{directory?.items.length === 0 ? (query ? '未找到匹配的人物' : '暂无待核对人物') : '选择一位人物'}</h2>
              <p>{directory?.items.length === 0 ? (query ? '可尝试更换姓名、称呼或清空搜索条件。' : '导入会议纪要、工作文档或开启语音转写后，提及的人物线索将自动汇总于此。') : '在左侧列表中选择一位人物，查看其身份信息、原话依据与关联记录。'}</p>
            </div>
          )}
        </div>
      </article>
    </div>
  );
}
