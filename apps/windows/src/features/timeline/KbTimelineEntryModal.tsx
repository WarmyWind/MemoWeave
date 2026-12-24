import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { CalendarPlus, Edit3 } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbCreateTimelineEntry,
  kbListGraph,
  kbUpdateTimelineEntry,
  type KbGraphNode,
  type KbTimelineEntry,
} from '../../bridge';
import { parseCsvTags } from '../graph/kbTaxonomy';
import '../graph/kb-modals.css';

export const TIMELINE_ENTRY_TYPES = [
  { value: 'note', label: '工作手记' },
  { value: 'decision', label: '关键决策' },
  { value: 'milestone', label: '里程碑' },
  { value: 'meeting', label: '会议纪要' },
  { value: 'todo', label: '待办事项' },
] as const;

interface Props {
  open: boolean;
  defaultDate: string;
  initialEntry?: KbTimelineEntry | null;
  onClose: () => void;
  onSaved: (entry: KbTimelineEntry) => void;
}

export function KbTimelineEntryModal({ open, defaultDate, initialEntry, onClose, onSaved }: Props) {
  const isEdit = Boolean(initialEntry);
  const [entryType, setEntryType] = useState('note');
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');
  const [occurredDate, setOccurredDate] = useState(defaultDate);
  const [occurredTime, setOccurredTime] = useState('10:00');
  const [tagsText, setTagsText] = useState('');
  const [projectId, setProjectId] = useState('');
  const [personIds, setPersonIds] = useState<string[]>([]);
  const [todoStatus, setTodoStatus] = useState<'open' | 'done'>('open');
  const [projects, setProjects] = useState<KbGraphNode[]>([]);
  const [people, setPeople] = useState<KbGraphNode[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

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
    setError('');
    if (initialEntry) {
      setEntryType(TIMELINE_ENTRY_TYPES.some(t => t.value === initialEntry.entry_type) ? initialEntry.entry_type : 'note');
      setTitle(initialEntry.title);
      setBody(initialEntry.body);
      setOccurredDate(initialEntry.occurred_date || defaultDate);
      setOccurredTime(initialEntry.occurred_time || '10:00');
      setTagsText(initialEntry.tags.join(', '));
      setProjectId(initialEntry.project_id ?? '');
      setPersonIds(initialEntry.person_ids ?? []);
      setTodoStatus(initialEntry.todo_status === 'done' ? 'done' : 'open');
    } else {
      const now = new Date();
      const hh = String(now.getHours()).padStart(2, '0');
      const mm = String(now.getMinutes()).padStart(2, '0');
      setEntryType('note');
      setTitle('');
      setBody('');
      setOccurredDate(defaultDate);
      setOccurredTime(`${hh}:${mm}`);
      setTagsText('');
      setProjectId('');
      setPersonIds([]);
      setTodoStatus('open');
    }

    let alive = true;
    kbListGraph({ archive_mode: 'active' })
      .then(snap => {
        if (!alive) return;
        setProjects(snap.nodes.filter(n => n.kind === 'project'));
        // Deduplicate people by normalized display name (preferring verified entity-backed profiles)
        const byName = new Map<string, KbGraphNode>();
        for (const n of snap.nodes) {
          if (n.kind !== 'person') continue;
          const cleanName = n.label.trim();
          if (!cleanName || cleanName.startsWith('entity:') || cleanName.startsWith('person-mention:')) continue;
          const key = cleanName.toLowerCase();
          const prev = byName.get(key);
          if (!prev || (!prev.verified && n.verified) || (!prev.entity && n.entity)) {
            byName.set(key, n);
          }
        }
        setPeople([...byName.values()]);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [open, initialEntry?.id, defaultDate]);

  if (!open) return null;

  function togglePerson(id: string) {
    setPersonIds(prev => (prev.includes(id) ? prev.filter(p => p !== id) : [...prev, id]));
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const cleanTitle = title.trim();
    if (!cleanTitle || busy) return;
    setBusy(true);
    setError('');
    try {
      const saved = initialEntry
        ? await kbUpdateTimelineEntry({
            entry_id: initialEntry.id,
            entry_type: entryType,
            title: cleanTitle,
            body: body.trim(),
            occurred_date: occurredDate,
            occurred_time: occurredTime,
            tags: parseCsvTags(tagsText),
            project_id: projectId || null,
            person_ids: personIds,
            todo_status: entryType === 'todo' ? todoStatus : null,
          })
        : await kbCreateTimelineEntry({
            entry_type: entryType,
            title: cleanTitle,
            body: body.trim(),
            occurred_date: occurredDate,
            occurred_time: occurredTime,
            tags: parseCsvTags(tagsText),
            project_id: projectId || null,
            person_ids: personIds,
            todo_status: entryType === 'todo' ? todoStatus : null,
          });
      toast.success(isEdit ? `已更新记录「${saved.title}」` : `已新建工作记录「${saved.title}」`);
      onSaved(saved);
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : '保存时间线记录失败。');
    } finally {
      setBusy(false);
    }
  }

  return createPortal(
    <div className="kb-modal-backdrop" onMouseDown={e => { if (e.target === e.currentTarget) onClose(); }}>
      <form className="kb-modal" role="dialog" aria-modal="true" aria-label={isEdit ? '编辑工作记录' : '新建工作记录'} onSubmit={e => void submit(e)}>
        <div className="kb-modal-head">
          <h2>
            {isEdit ? <Edit3 size={16} strokeWidth={1.9} aria-hidden="true" /> : <CalendarPlus size={16} strokeWidth={1.9} aria-hidden="true" />}
            {isEdit ? '编辑工作记录' : '新建工作记录'}
          </h2>
          <button type="button" className="kb-modal-close" aria-label="关闭弹窗" onClick={onClose}>×</button>
        </div>
        <div className="kb-modal-body">
          <div className="kb-field">
            <label>记录类型</label>
            <div className="kb-kind-pills" role="group" aria-label="记录类型">
              {TIMELINE_ENTRY_TYPES.map(t => (
                <button key={t.value} type="button" aria-pressed={entryType === t.value} onClick={() => setEntryType(t.value)}>
                  {t.label}
                </button>
              ))}
            </div>
          </div>
          <div className="kb-field">
            <label htmlFor="kb-tl-title">标题 *</label>
            <input
              id="kb-tl-title"
              autoFocus
              required
              maxLength={160}
              placeholder="例如：15:00 完成织记知识库评审会"
              value={title}
              onChange={e => setTitle(e.target.value)}
            />
          </div>
          <div className="kb-field">
            <label htmlFor="kb-tl-body">内容 / 摘要</label>
            <textarea
              id="kb-tl-body"
              rows={4}
              placeholder="记录关键背景、决策结论或后续行动项…"
              value={body}
              onChange={e => setBody(e.target.value)}
            />
          </div>
          <div className="kb-field-row">
            <div className="kb-field">
              <label htmlFor="kb-tl-date">发生日期</label>
              <input id="kb-tl-date" type="date" value={occurredDate} onChange={e => setOccurredDate(e.target.value)} required />
            </div>
            <div className="kb-field">
              <label htmlFor="kb-tl-time">发生时间</label>
              <input id="kb-tl-time" type="time" value={occurredTime} onChange={e => setOccurredTime(e.target.value)} />
            </div>
          </div>
          <div className="kb-field-row">
            <div className="kb-field">
              <label htmlFor="kb-tl-tags">标签（逗号分隔）</label>
              <input id="kb-tl-tags" placeholder="评审, 架构, 待跟进" value={tagsText} onChange={e => setTagsText(e.target.value)} />
            </div>
            <div className="kb-field">
              <label htmlFor="kb-tl-project">关联项目</label>
              <select id="kb-tl-project" value={projectId} onChange={e => setProjectId(e.target.value)}>
                <option value="">暂不关联项目</option>
                {projects.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}
              </select>
            </div>
          </div>
          {entryType === 'todo' && (
            <div className="kb-field">
              <label>待办状态</label>
              <div className="kb-kind-pills">
                <button type="button" aria-pressed={todoStatus === 'open'} onClick={() => setTodoStatus('open')}>进行中 / 待办</button>
                <button type="button" aria-pressed={todoStatus === 'done'} onClick={() => setTodoStatus('done')}>已完成</button>
              </div>
            </div>
          )}
          {people.length > 0 && (
            <div className="kb-field">
              <label>关联人物（点击多选）</label>
              <div className="kb-kind-pills">
                {people.slice(0, 14).map(p => (
                  <button key={p.id} type="button" aria-pressed={personIds.includes(p.id)} onClick={() => togglePerson(p.id)}>
                    {p.label}
                  </button>
                ))}
              </div>
            </div>
          )}
          {error && <p className="detail-error" role="alert">{error}</p>}
        </div>
        <div className="kb-modal-footer">
          <button type="button" className="btn-secondary" disabled={busy} onClick={onClose}>取消</button>
          <button type="submit" className="btn-primary" disabled={busy || !title.trim()}>{busy ? '保存中…' : isEdit ? '保存修改' : '保存记录'}</button>
        </div>
      </form>
    </div>,
    document.body,
  );
}
