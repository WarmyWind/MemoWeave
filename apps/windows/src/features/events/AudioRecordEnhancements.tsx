import { useCallback, useEffect, useRef, useState } from 'react';
import { FolderKanban, Play, Plus, Star } from 'lucide-react';
import { toast } from 'sonner';
import {
  addVoiceBookmark,
  deleteVoiceBookmark,
  kbListGraph,
  listVoiceBookmarks,
  reassignAudioProject,
  type KbGraphNode,
  type VoiceBookmarkCategory,
  type VoiceBookmarkItem,
} from '../../bridge';
import {
  bookmarkCategoryLabel,
  formatOffsetMmSs,
  VOICE_BOOKMARK_CATEGORIES,
} from '../audio/audioHelpers';
import '../audio/audio-perception.css';

export interface AudioRecordEnhancementsProps {
  timelineEntryId?: string;
  sourceId?: string;
  currentProjectId?: string | null;
  currentProjectName?: string | null;
  onMutated?: () => void;
  initialBookmarks?: VoiceBookmarkItem[];
  onSeekBookmark?: (offsetMs: number) => void;
  currentPlaybackMs?: number | null;
  externalAddNonce?: number;
  onInlinePanelOpenChange?: (open: boolean) => void;
}

export function snapshotPlaybackOffsetMs(ms: number | null | undefined): number | null {
  return typeof ms === 'number' && Number.isFinite(ms) && ms > 0 ? Math.round(ms) : null;
}

export function AudioRecordEnhancements({
  timelineEntryId,
  sourceId,
  currentProjectId = null,
  currentProjectName = null,
  onMutated,
  initialBookmarks,
  onSeekBookmark,
  currentPlaybackMs = null,
  externalAddNonce = 0,
  onInlinePanelOpenChange,
}: AudioRecordEnhancementsProps) {
  const [bookmarks, setBookmarks] = useState<VoiceBookmarkItem[]>(initialBookmarks ?? []);
  const [addingOpen, setAddingOpen] = useState(false);
  const [capturedOffsetMs, setCapturedOffsetMs] = useState<number | null>(null);
  const [category, setCategory] = useState<VoiceBookmarkCategory>('highlight');
  const [note, setNote] = useState('');
  const [busy, setBusy] = useState(false);
  const noteInputRef = useRef<HTMLInputElement>(null);
  const latestPlaybackMsRef = useRef<number | null>(currentPlaybackMs);
  latestPlaybackMsRef.current = currentPlaybackMs;

  useEffect(() => {
    setCapturedOffsetMs(null);
    setAddingOpen(false);
  }, [timelineEntryId, sourceId]);

  useEffect(() => {
    if (!externalAddNonce) return;
    setCapturedOffsetMs(snapshotPlaybackOffsetMs(latestPlaybackMsRef.current));
    setAddingOpen(true);
    requestAnimationFrame(() => noteInputRef.current?.focus());
  }, [externalAddNonce]);

  const [projectOpen, setProjectOpen] = useState(false);
  const [projects, setProjects] = useState<KbGraphNode[]>([]);
  const [newProjectTitle, setNewProjectTitle] = useState('');
  const [activeProjectName, setActiveProjectName] = useState<string | null>(currentProjectName);
  const [activeProjectId, setActiveProjectId] = useState<string | null>(currentProjectId);

  const inlinePanelOpen = addingOpen || projectOpen;
  useEffect(() => {
    onInlinePanelOpenChange?.(inlinePanelOpen);
    return () => onInlinePanelOpenChange?.(false);
  }, [inlinePanelOpen, onInlinePanelOpenChange]);

  useEffect(() => {
    if (!inlinePanelOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        if (addingOpen) {
          setAddingOpen(false);
          setCapturedOffsetMs(null);
        } else if (projectOpen) {
          setProjectOpen(false);
        }
      }
    };
    document.addEventListener('keydown', onKey, true);
    return () => document.removeEventListener('keydown', onKey, true);
  }, [inlinePanelOpen, addingOpen, projectOpen]);

  useEffect(() => {
    setActiveProjectName(currentProjectName);
    setActiveProjectId(currentProjectId);
  }, [currentProjectId, currentProjectName]);

  const loadBookmarks = useCallback(async () => {
    if (!timelineEntryId && !sourceId) return;
    try {
      const items = await listVoiceBookmarks({
        timeline_entry_id: timelineEntryId,
        source_id: sourceId,
      });
      setBookmarks(items);
    } catch {
      // Non-fatal
    }
  }, [timelineEntryId, sourceId]);

  useEffect(() => {
    if (initialBookmarks) {
      setBookmarks(initialBookmarks);
      return;
    }
    void loadBookmarks();
  }, [loadBookmarks, initialBookmarks]);

  useEffect(() => {
    if (!projectOpen || !timelineEntryId) return;
    let alive = true;
    kbListGraph({ kinds: ['project'], archive_mode: 'active' })
      .then(snap => {
        if (alive) setProjects(snap.nodes.filter(n => n.kind === 'project' && !n.archived));
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [projectOpen, timelineEntryId]);

  async function handleAddBookmark(e: React.FormEvent) {
    e.preventDefault();
    if (busy) return;
    setBusy(true);
    try {
      const catLabel = bookmarkCategoryLabel(category);
      const anchoredOffsetMs = capturedOffsetMs ?? snapshotPlaybackOffsetMs(currentPlaybackMs) ?? undefined;
      const created = await addVoiceBookmark({
        timeline_entry_id: timelineEntryId,
        source_id: sourceId,
        offset_ms: anchoredOffsetMs,
        category,
        label: note.trim() || `${catLabel}标记`,
        note: note.trim(),
      });
      setBookmarks(prev => [created, ...prev]);
      setNote('');
      setCapturedOffsetMs(null);
      setAddingOpen(false);
      toast.success(`已标记重点（${catLabel}）`);
      onMutated?.();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '添加重点标记失败');
    } finally {
      setBusy(false);
    }
  }

  async function handleDeleteBookmark(id: string) {
    if (busy) return;
    setBusy(true);
    try {
      const updated = await deleteVoiceBookmark(id);
      setBookmarks(updated.filter(b => {
        if (timelineEntryId && b.timeline_entry_id && b.timeline_entry_id !== timelineEntryId) return false;
        if (sourceId && !timelineEntryId && b.source_id && b.source_id !== sourceId) return false;
        return true;
      }));
      toast.success('已删除重点标记');
      onMutated?.();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '删除重点标记失败');
    } finally {
      setBusy(false);
    }
  }

  async function handleReassignProject(params: {
    project_id?: string | null;
    new_project_title?: string | null;
  }) {
    if (!timelineEntryId || busy) return;
    setBusy(true);
    try {
      const res = await reassignAudioProject({
        timeline_entry_id: timelineEntryId,
        project_id: params.project_id ?? null,
        new_project_title: params.new_project_title ?? null,
      });
      setActiveProjectId(res.project_id ?? null);
      setActiveProjectName(res.project_title ?? null);
      setNewProjectTitle('');
      setProjectOpen(false);
      toast.success(res.message || '已更新录音项目归属');
      onMutated?.();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : '更新项目归属失败');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="audio-enhancements-box" data-testid="audio-record-enhancements">
      <div>
        <div className="audio-enhancements-row">
          <span className="audio-enhancements-label">
            <Star size={12.5} strokeWidth={2} aria-hidden="true" />
            <span>重点标记 ({bookmarks.length})</span>
          </span>
          <button
            type="button"
            className="graph-rel-add-btn"
            data-testid="inline-add-voice-bookmark-btn"
            onClick={() => {
              setAddingOpen(v => {
                const next = !v;
                setCapturedOffsetMs(next ? snapshotPlaybackOffsetMs(currentPlaybackMs) : null);
                return next;
              });
            }}
          >
            <Plus size={12} strokeWidth={2} aria-hidden="true" />
            <span>{addingOpen ? '收起' : '标记重点'}</span>
          </button>
        </div>

        {addingOpen && (
          <form className="audio-bookmark-inline-form" style={{ marginTop: 7 }} onSubmit={e => void handleAddBookmark(e)}>
            <div className="quick-voice-bookmark-chips" role="group" aria-label="标记分类">
              {VOICE_BOOKMARK_CATEGORIES.map(cat => (
                <button
                  key={cat.id}
                  type="button"
                  className={`quick-voice-cat-chip${category === cat.id ? ' is-selected' : ''}`}
                  aria-pressed={category === cat.id}
                  onClick={() => setCategory(cat.id)}
                >
                  {cat.label}
                </button>
              ))}
            </div>
            <div className="audio-inline-input-row">
              <input
                ref={noteInputRef}
                type="text"
                value={note}
                onChange={e => setNote(e.target.value)}
                onKeyDown={e => {
                  if (e.key === 'Escape' && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                    e.preventDefault();
                    e.stopPropagation();
                    setAddingOpen(false);
                    setCapturedOffsetMs(null);
                  }
                }}
                placeholder={
                  (capturedOffsetMs ?? snapshotPlaybackOffsetMs(currentPlaybackMs)) !== null
                    ? `补充说明（将标记于 ${formatOffsetMmSs((capturedOffsetMs ?? snapshotPlaybackOffsetMs(currentPlaybackMs))!)}）…`
                    : '补充简短重点说明（可选）…'
                }
                aria-label="重点标记说明"
                disabled={busy}
              />
              <button type="submit" className="btn-primary" disabled={busy}>
                {busy ? '保存中…' : '保存'}
              </button>
            </div>
          </form>
        )}

        {bookmarks.length > 0 ? (
          <div className="audio-bookmarks-chips" style={{ marginTop: 7 }}>
            {bookmarks.map(bm => (
              <span key={bm.id} className="audio-bookmark-chip" data-cat={bm.category}>
                {onSeekBookmark ? (
                  <button
                    type="button"
                    className="audio-bookmark-jump"
                    data-testid={`audio-bookmark-jump-${bm.id}`}
                    title={bm.offset_ms > 0 ? `跳转到 ${formatOffsetMmSs(bm.offset_ms)} 回听并定位原文` : '定位并回听此段语音'}
                    onClick={() => onSeekBookmark(bm.offset_ms)}
                  >
                    <Play size={10} strokeWidth={2.2} className="audio-bookmark-play-icon" aria-hidden="true" />
                    <span className="audio-bookmark-cat">★ {bookmarkCategoryLabel(bm.category)}</span>
                    {bm.offset_ms > 0 && <span className="audio-bookmark-time">{formatOffsetMmSs(bm.offset_ms)}</span>}
                    <span className="audio-bookmark-text">{bm.label || bm.note}</span>
                  </button>
                ) : (
                  <>
                    <span className="audio-bookmark-cat">★ {bookmarkCategoryLabel(bm.category)}</span>
                    {bm.offset_ms > 0 && <span className="audio-bookmark-time">{formatOffsetMmSs(bm.offset_ms)}</span>}
                    <span>{bm.label || bm.note}</span>
                  </>
                )}
                <button
                  type="button"
                  className="audio-bookmark-del"
                  aria-label={`删除重点标记 ${bm.label}`}
                  disabled={busy}
                  onClick={() => void handleDeleteBookmark(bm.id)}
                >
                  ×
                </button>
              </span>
            ))}
          </div>
        ) : (
          !addingOpen && <p className="muted" style={{ fontSize: 11.5, marginTop: 4 }}>暂无重点标记，可点击「标记重点」记录关键结论、决策或待办。</p>
        )}
      </div>

      {timelineEntryId && (
        <div style={{ borderTop: '1px solid var(--line)', paddingTop: 8 }}>
          <div className="audio-enhancements-row">
            <span className="audio-enhancements-label">
              <FolderKanban size={12.5} strokeWidth={1.9} aria-hidden="true" />
              <span>项目归属</span>
              <span className="audio-project-badge" data-testid="audio-project-badge">
                {activeProjectName || '独立存档'}
              </span>
            </span>
            <button
              type="button"
              className="graph-rel-add-btn"
              data-testid="inline-audio-project-toggle"
              aria-expanded={projectOpen}
              onClick={() => setProjectOpen(v => !v)}
            >
              <span>{projectOpen ? '收起' : '调整归属'}</span>
            </button>
          </div>

          {projectOpen && (
            <div className="audio-project-reassign-panel" data-testid="inline-audio-project-reassign" style={{ marginTop: 7 }}>
              <div className="audio-project-options">
                <button
                  type="button"
                  className={`audio-project-opt-btn${!activeProjectId ? ' is-current' : ''}`}
                  disabled={busy}
                  onClick={() => void handleReassignProject({ project_id: null, new_project_title: null })}
                >
                  独立存档
                </button>
                {projects.map(p => (
                  <button
                    key={p.id}
                    type="button"
                    className={`audio-project-opt-btn${activeProjectId === p.id ? ' is-current' : ''}`}
                    disabled={busy}
                    onClick={() => void handleReassignProject({ project_id: p.id })}
                  >
                    {p.label}
                  </button>
                ))}
              </div>
              <form
                className="audio-inline-input-row"
                onSubmit={e => {
                  e.preventDefault();
                  if (newProjectTitle.trim()) {
                    void handleReassignProject({ new_project_title: newProjectTitle.trim() });
                  }
                }}
              >
                <input
                  type="text"
                  value={newProjectTitle}
                  onChange={e => setNewProjectTitle(e.target.value)}
                  onKeyDown={e => {
                    if (e.key === 'Escape' && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                      e.preventDefault();
                      e.stopPropagation();
                      setProjectOpen(false);
                    }
                  }}
                  placeholder="或输入新项目名称并立即归入…"
                  aria-label="新建项目并归入"
                  disabled={busy}
                />
                <button type="submit" className="btn-primary" disabled={busy || !newProjectTitle.trim()}>
                  新建并归入
                </button>
              </form>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
