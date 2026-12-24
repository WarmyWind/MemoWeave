import { useEffect, useMemo, useState } from 'react';
import { Check, MessageSquare, Pencil, Pin, Search, Smartphone, Trash2, X } from 'lucide-react';
import type { SavedChatSession } from '../../bridge';

function formatShortTime(ms: number): string {
  if (!ms) return '';
  const diff = Date.now() - ms;
  if (diff < 60_000) return '刚刚';
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`;
  return new Date(ms).toLocaleDateString('zh-CN', { month: 'short', day: 'numeric' });
}

function backendLabel(session: SavedChatSession): string {
  if (session.source === 'mobile' || session.backend === 'mobile') return '手机同步';
  if (session.backend === 'codex') return 'Codex';
  if (session.backend === 'agy') return 'Antigravity CLI';
  if (session.backend === 'pi') return 'Pi CLI';
  if (session.backend === 'hermes') return 'Hermes Agent';
  return '内置助手';
}

function dayBucket(ms: number): 'today' | 'yesterday' | 'earlier' {
  const now = new Date();
  const startToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const startYesterday = startToday - 86_400_000;
  if (ms >= startToday) return 'today';
  if (ms >= startYesterday) return 'yesterday';
  return 'earlier';
}

type SessionGroup = { key: string; label: string; items: SavedChatSession[] };

export function SessionSidebar({
  sessions,
  activeSessionId,
  onSelect,
  onDelete,
  onRename,
  onTogglePin,
  onClose,
}: {
  sessions: SavedChatSession[];
  activeSessionId: string;
  onSelect: (session: SavedChatSession) => void;
  onNew?: () => void;
  onDelete: (sessionId: string) => void;
  onRename?: (session: SavedChatSession, nextTitle: string) => void;
  onTogglePin?: (session: SavedChatSession) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState('');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editText, setEditText] = useState('');
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.defaultPrevented) {
        if (editingId) {
          event.preventDefault();
          setEditingId(null);
          return;
        }
        if (confirmDeleteId) {
          event.preventDefault();
          setConfirmDeleteId(null);
          return;
        }
        event.preventDefault();
        onClose();
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose, editingId, confirmDeleteId]);

  const groups = useMemo<SessionGroup[]>(() => {
    const q = query.trim().toLowerCase();
    const filtered = q
      ? sessions.filter(s =>
          (s.title || '').toLowerCase().includes(q) ||
          s.turns.some(t => t.question.toLowerCase().includes(q) || t.answer.toLowerCase().includes(q)),
        )
      : sessions;

    const pinned = filtered.filter(s => s.pinned);
    const rest = filtered.filter(s => !s.pinned);
    const today = rest.filter(s => dayBucket(s.updated_at_ms) === 'today');
    const yesterday = rest.filter(s => dayBucket(s.updated_at_ms) === 'yesterday');
    const earlier = rest.filter(s => dayBucket(s.updated_at_ms) === 'earlier');

    const result: SessionGroup[] = [];
    if (pinned.length) result.push({ key: 'pinned', label: '置顶', items: pinned });
    if (today.length) result.push({ key: 'today', label: '今天', items: today });
    if (yesterday.length) result.push({ key: 'yesterday', label: '昨天', items: yesterday });
    if (earlier.length) result.push({ key: 'earlier', label: '更早', items: earlier });
    return result;
  }, [sessions, query]);

  function commitRename(session: SavedChatSession) {
    const trimmed = editText.trim();
    setEditingId(null);
    if (trimmed && trimmed !== session.title) {
      onRename?.(session, trimmed);
    }
  }

  return (
    <>
      <div className="session-sidebar-scrim" aria-hidden="true" onClick={onClose} />
      <aside className="session-sidebar" aria-label="历史会话">
        <header className="session-sidebar-header">
          <div>
            <h2>历史会话</h2>
            <p>共 {sessions.length} 条本地保存</p>
          </div>
          <div className="session-sidebar-head-actions">
            <button type="button" className="session-close-icon" title="收起历史会话" aria-label="收起历史会话" onClick={onClose}>
              <X size={15} strokeWidth={1.8} aria-hidden="true" />
            </button>
          </div>
        </header>
        <div className="session-search-box">
          <Search size={13} strokeWidth={1.8} className="session-search-icon" aria-hidden="true" />
          <input
            type="search"
            value={query}
            onChange={e => setQuery(e.target.value)}
            placeholder="搜索会话标题或内容…"
            aria-label="搜索历史会话"
          />
          {query && (
            <button type="button" className="session-search-clear" aria-label="清空搜索" onClick={() => setQuery('')}>
              <X size={12} strokeWidth={1.8} aria-hidden="true" />
            </button>
          )}
        </div>
        <div className="session-sidebar-list">
          {sessions.length === 0 ? (
            <div className="session-sidebar-empty">
              <MessageSquare size={20} strokeWidth={1.6} aria-hidden="true" />
              <p>完成一轮问答后，会话会自动保存在本机，随时可切换、重命名或置顶。</p>
            </div>
          ) : groups.length === 0 ? (
            <div className="session-sidebar-empty">
              <p>未找到包含「{query}」的历史会话。</p>
            </div>
          ) : (
            groups.map(group => (
              <div key={group.key} className="session-group">
                <div className="session-group-label">{group.label}</div>
                <ul>
                  {group.items.map(session => {
                    const active = session.id === activeSessionId;
                    const isEditing = editingId === session.id;
                    const confirming = confirmDeleteId === session.id;
                    const isMobile = session.source === 'mobile' || session.backend === 'mobile';
                    return (
                      <li key={session.id} className={active ? 'is-active' : undefined} data-pinned={session.pinned || undefined}>
                        {isEditing ? (
                          <form
                            className="session-rename-form"
                            onSubmit={e => {
                              e.preventDefault();
                              commitRename(session);
                            }}
                          >
                            <input
                              autoFocus
                              value={editText}
                              maxLength={60}
                              aria-label="编辑会话标题"
                              onChange={e => setEditText(e.target.value)}
                              onBlur={() => commitRename(session)}
                            />
                            <button type="submit" aria-label="保存标题" title="保存">
                              <Check size={13} strokeWidth={2} aria-hidden="true" />
                            </button>
                          </form>
                        ) : confirming ? (
                          <div className="session-confirm-delete" role="group" aria-label="确认删除会话">
                            <span>确认删除？</span>
                            <div className="session-confirm-actions">
                              <button
                                type="button"
                                className="is-danger"
                                onClick={() => {
                                  setConfirmDeleteId(null);
                                  onDelete(session.id);
                                }}
                              >
                                删除
                              </button>
                              <button type="button" onClick={() => setConfirmDeleteId(null)}>取消</button>
                            </div>
                          </div>
                        ) : (
                          <>
                            <button
                              type="button"
                              className="session-item-btn"
                              aria-current={active ? 'true' : undefined}
                              onClick={() => onSelect(session)}
                            >
                              <strong title={session.title}>
                                {session.pinned && <Pin size={11} strokeWidth={2} className="session-pin-mark" aria-hidden="true" />}
                                {isMobile && <Smartphone size={11} strokeWidth={1.9} className="session-mobile-mark" aria-hidden="true" />}
                                <span>{session.title || '未命名会话'}</span>
                              </strong>
                              <span className="session-item-meta">
                                <span>{backendLabel(session)} · {session.turns.length} 轮</span>
                                <span className="session-item-time">{formatShortTime(session.updated_at_ms)}</span>
                              </span>
                            </button>
                            <div className="session-row-actions">
                              {onTogglePin && (
                                <button
                                  type="button"
                                  className={`session-row-icon${session.pinned ? ' is-pinned' : ''}`}
                                  title={session.pinned ? '取消置顶' : '置顶会话'}
                                  aria-label={session.pinned ? `取消置顶 ${session.title}` : `置顶会话 ${session.title}`}
                                  onClick={e => {
                                    e.stopPropagation();
                                    onTogglePin(session);
                                  }}
                                >
                                  <Pin size={12} strokeWidth={1.8} aria-hidden="true" />
                                </button>
                              )}
                              {onRename && (
                                <button
                                  type="button"
                                  className="session-row-icon"
                                  title="重命名会话"
                                  aria-label={`重命名会话 ${session.title}`}
                                  onClick={e => {
                                    e.stopPropagation();
                                    setConfirmDeleteId(null);
                                    setEditText(session.title || '');
                                    setEditingId(session.id);
                                  }}
                                >
                                  <Pencil size={12} strokeWidth={1.8} aria-hidden="true" />
                                </button>
                              )}
                              <button
                                type="button"
                                className="session-row-icon is-delete"
                                title="删除此会话"
                                aria-label={`删除会话 ${session.title}`}
                                onClick={e => {
                                  e.stopPropagation();
                                  setEditingId(null);
                                  setConfirmDeleteId(session.id);
                                }}
                              >
                                <Trash2 size={12} strokeWidth={1.8} aria-hidden="true" />
                              </button>
                            </div>
                          </>
                        )}
                      </li>
                    );
                  })}
                </ul>
              </div>
            ))
          )}
        </div>
      </aside>
    </>
  );
}
