import {
  CheckCircle2,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Clock,
  FileText,
  FolderKanban,
  Mic,
  Monitor,
  Sparkles,
  Square,
  Star,
  StickyNote,
  User,
} from 'lucide-react';
import type { ReactNode } from 'react';
import type { KbTimelineEntry } from '../../bridge';
import type { DailyPulseModalityKind, DailyPulseSummary } from './dailyPulseHelpers';

function modalityIcon(kind: DailyPulseModalityKind): ReactNode {
  const p = { size: 12, strokeWidth: 1.9, 'aria-hidden': true as const };
  switch (kind) {
    case 'voice':
      return <Mic {...p} />;
    case 'screen':
      return <Monitor {...p} />;
    case 'document':
      return <FileText {...p} />;
    case 'note':
      return <StickyNote {...p} />;
  }
}

export function DailyPulseStrip({
  pulse,
  collapsed,
  todoFocusOnly,
  modalityFocus,
  busy,
  onToggleCollapse,
  onToggleTodoFocus,
  onOpenAllDateTodos,
  onSelectModalityFocus,
  onToggleTodo,
  onSelectEntry,
  onOpenGraphNode,
}: {
  pulse: DailyPulseSummary;
  collapsed: boolean;
  todoFocusOnly: boolean;
  modalityFocus: DailyPulseModalityKind | null;
  busy: boolean;
  onToggleCollapse: () => void;
  onToggleTodoFocus: () => void;
  onOpenAllDateTodos?: () => void;
  onSelectModalityFocus: (next: DailyPulseModalityKind | null) => void;
  onToggleTodo: (entry: KbTimelineEntry) => void;
  onSelectEntry: (entryId: string) => void;
  onOpenGraphNode: (nodeId: string) => void;
}) {
  if (!pulse.shouldShow) return null;

  const hasDetailRows =
    pulse.openTodos.length > 0 || pulse.allTodosCleared || pulse.entityChips.length > 0;
  const previewTodos = pulse.openTodos.slice(0, 3);
  const extraTodoCount = Math.max(0, pulse.openTodoCount - previewTodos.length);

  return (
    <section
      className={`tl-daily-pulse${collapsed ? ' is-collapsed' : ''}`}
      data-testid="tl-daily-pulse"
      aria-label={pulse.heading}
    >
      <div className="tl-daily-pulse-head">
        <div className="tl-daily-pulse-left">
          <span className="tl-daily-pulse-title">
            <Sparkles size={13} strokeWidth={2} aria-hidden="true" />
            <strong>{pulse.heading}</strong>
            <span className="tl-daily-pulse-total">{pulse.totalMoments} 条沉淀</span>
          </span>

          <div className="tl-daily-pulse-modalities" role="group" aria-label="按记录来源快速筛选">
            {pulse.modalities.map(m => {
              const active = !todoFocusOnly && modalityFocus === m.kind;
              return (
                <button
                  key={m.kind}
                  type="button"
                  className="tl-pulse-mod-pill"
                  data-kind={m.kind}
                  aria-pressed={active}
                  title={active ? `点击取消仅看${m.label}` : `点击仅看${m.label}记录`}
                  onClick={() => onSelectModalityFocus(active ? null : m.kind)}
                >
                  {modalityIcon(m.kind)}
                  <span>{m.label}</span>
                  <strong>{m.count}</strong>
                </button>
              );
            })}
            {pulse.voiceBookmarkCount > 0 && (
              <span className="tl-pulse-meta-pill" data-testid="daily-pulse-bookmarks-pill" title="今日及近期语音重点标记数">
                <Star size={11.5} strokeWidth={2} aria-hidden="true" />
                <span>语音重点</span>
                <strong>{pulse.voiceBookmarkCount}</strong>
              </span>
            )}
          </div>
        </div>

        <div className="tl-daily-pulse-actions">
          {pulse.globalOpenCommitmentCount > pulse.openTodoCount && onOpenAllDateTodos && (
            <button
              type="button"
              className="tl-pulse-global-pill"
              data-testid="daily-pulse-global-commitments-btn"
              title="查看全部日期中尚未收口的待办与承诺"
              onClick={onOpenAllDateTodos}
            >
              <Clock size={12} strokeWidth={2} aria-hidden="true" />
              <span>
                跨日待跟进 {pulse.globalOpenCommitmentCount}
                {pulse.overdueCommitmentCount > 0 ? ` · 含 ${pulse.overdueCommitmentCount} 项已过原定节点` : ''}
              </span>
            </button>
          )}
          {(pulse.openTodoCount > 0 || todoFocusOnly) ? (
            <button
              type="button"
              className={`tl-pulse-todo-toggle${todoFocusOnly ? ' is-active' : ''}`}
              data-testid="daily-pulse-todo-focus-btn"
              aria-pressed={todoFocusOnly}
              onClick={onToggleTodoFocus}
            >
              <CheckSquare size={12.5} strokeWidth={2} aria-hidden="true" />
              <span>{todoFocusOnly ? '正在仅看待办' : '仅看待办'}</span>
              <span className="tl-pulse-todo-count">{pulse.openTodoCount}</span>
            </button>
          ) : pulse.allTodosCleared ? (
            <span className="tl-pulse-cleared-pill" data-testid="daily-pulse-all-cleared">
              <CheckCircle2 size={12.5} strokeWidth={2} aria-hidden="true" />
              <span>待办已清空 ({pulse.doneTodoCount})</span>
            </span>
          ) : null}

          {hasDetailRows && (
            <button
              type="button"
              className="tl-pulse-collapse-btn"
              data-testid="daily-pulse-collapse-btn"
              aria-expanded={!collapsed}
              aria-label={collapsed ? '展开每日脉络与待办详情' : '收起每日脉络与待办详情'}
              onClick={onToggleCollapse}
            >
              <span>{collapsed ? '展开' : '收起'}</span>
              {collapsed ? (
                <ChevronDown size={13} strokeWidth={2} aria-hidden="true" />
              ) : (
                <ChevronUp size={13} strokeWidth={2} aria-hidden="true" />
              )}
            </button>
          )}
        </div>
      </div>

      {!collapsed && hasDetailRows && (
        <div className="tl-daily-pulse-body">
          {previewTodos.length > 0 && (
            <div className="tl-pulse-row">
              <span className="tl-pulse-row-label">待跟进</span>
              <div className="tl-pulse-todos">
                {previewTodos.map(todo => (
                  <div key={todo.id} className="tl-pulse-todo-item">
                    <button
                      type="button"
                      className="tl-pulse-todo-check"
                      disabled={busy || todo.id.startsWith('optimistic:')}
                      aria-label={`标记待办「${todo.title}」为已完成`}
                      title="点击标记完成"
                      onClick={() => onToggleTodo(todo)}
                    >
                      <Square size={13} strokeWidth={2} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      className="tl-pulse-todo-link"
                      title={todo.title}
                      onClick={() => onSelectEntry(todo.id)}
                    >
                      <span>{todo.title}</span>
                      {todo.occurred_time && <small>{todo.occurred_time}</small>}
                    </button>
                  </div>
                ))}
                {extraTodoCount > 0 && (
                  <button
                    type="button"
                    className="tl-pulse-more-btn"
                    onClick={onToggleTodoFocus}
                  >
                    +{extraTodoCount} 项待办
                  </button>
                )}
              </div>
            </div>
          )}

          {pulse.allTodosCleared && previewTodos.length === 0 && (
            <div className="tl-pulse-row">
              <span className="tl-pulse-row-label">待办进度</span>
              <span className="tl-pulse-cleared-note">
                <CheckCircle2 size={13} strokeWidth={2} aria-hidden="true" />
                <span>{pulse.doneTodoCount} 项待办已全部完成，节奏井然有序。</span>
              </span>
            </div>
          )}

          {pulse.entityChips.length > 0 && (
            <div className="tl-pulse-row">
              <span className="tl-pulse-row-label">活跃图谱</span>
              <div className="tl-pulse-entities" role="group" aria-label="今日活跃项目与人物">
                {pulse.entityChips.map(chip => (
                  <button
                    key={chip.id}
                    type="button"
                    className={`tl-pulse-entity-chip is-${chip.kind}`}
                    data-testid={`daily-pulse-entity-${chip.id}`}
                    title={`在记忆图谱中聚焦查看「${chip.label}」`}
                    onClick={() => onOpenGraphNode(chip.id)}
                  >
                    {chip.kind === 'project' ? (
                      <FolderKanban size={11.5} strokeWidth={1.9} aria-hidden="true" />
                    ) : (
                      <User size={11.5} strokeWidth={1.9} aria-hidden="true" />
                    )}
                    <span>{chip.label}</span>
                    {chip.count > 1 && <small>{chip.count}</small>}
                    <ChevronRight size={11} strokeWidth={2} className="tl-pulse-chip-arrow" aria-hidden="true" />
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
