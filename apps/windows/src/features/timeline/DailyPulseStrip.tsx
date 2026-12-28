import { useEffect, useRef, useState, type ReactNode } from 'react';
import {
  Check,
  CheckCircle2,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Clock,
  Copy,
  FileText,
  FolderKanban,
  MessageSquareQuote,
  Mic,
  Monitor,
  Sparkles,
  Square,
  Star,
  StickyNote,
  User,
  X,
} from 'lucide-react';
import { toast } from 'sonner';
import type {
  KbCommitmentItem,
  KbDailyDigestView,
  KbOpenCommitmentsView,
  KbTimelineEntry,
} from '../../bridge';
import { UiPopover } from '../../components/ui/Popover';
import {
  buildDailyPulseBriefMarkdown,
  buildTimelineChatSummaryPrompt,
  buildWeeklyPulseBriefMarkdown,
  type DailyPulseModalityKind,
  type DailyPulseSummary,
  type DailyPulseWindow,
} from './dailyPulseHelpers';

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
  date,
  entries,
  collapsed,
  todoFocusOnly,
  modalityFocus,
  busy,
  pulseWindow = '1d',
  weeklyLoading = false,
  weeklyDigest = null,
  globalCommitments = null,
  onChangePulseWindow,
  onToggleCollapse,
  onToggleTodoFocus,
  onOpenAllDateTodos,
  onJumpToCommitment,
  onToggleCommitmentItem,
  onAskInChat,
  onSelectModalityFocus,
  onToggleTodo,
  onSelectEntry,
  onOpenGraphNode,
}: {
  pulse: DailyPulseSummary;
  date?: string;
  entries?: readonly KbTimelineEntry[];
  collapsed: boolean;
  todoFocusOnly: boolean;
  modalityFocus: DailyPulseModalityKind | null;
  busy: boolean;
  pulseWindow?: DailyPulseWindow;
  weeklyLoading?: boolean;
  weeklyDigest?: KbDailyDigestView | null;
  globalCommitments?: KbOpenCommitmentsView | null;
  onChangePulseWindow?: (next: DailyPulseWindow) => void;
  onToggleCollapse: () => void;
  onToggleTodoFocus: () => void;
  onOpenAllDateTodos?: () => void;
  onJumpToCommitment?: (date: string | null, entryId: string, source: string) => void;
  onToggleCommitmentItem?: (item: KbCommitmentItem) => void;
  onAskInChat?: (prompt: string) => void;
  onSelectModalityFocus: (next: DailyPulseModalityKind | null) => void;
  onToggleTodo: (entry: KbTimelineEntry) => void;
  onSelectEntry: (entryId: string) => void;
  onOpenGraphNode: (nodeId: string) => void;
}) {
  const [copiedBrief, setCopiedBrief] = useState(false);
  const [crossDayOpen, setCrossDayOpen] = useState(false);
  const copyTimerRef = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(copyTimerRef.current), []);
  useEffect(() => {
    setCopiedBrief(false);
  }, [pulseWindow]);
  const crossDayItems = globalCommitments?.commitments ?? [];
  const hasCrossDayItems = crossDayItems.length > 0;
  useEffect(() => {
    if (!hasCrossDayItems && crossDayOpen) {
      setCrossDayOpen(false);
    }
  }, [hasCrossDayItems, crossDayOpen]);

  if (!pulse.shouldShow) return null;

  const isWeekly = pulseWindow === '7d';
  const showCrossDayAction =
    ((isWeekly && pulse.globalOpenCommitmentCount > 0) ||
      (!isWeekly && pulse.globalOpenCommitmentCount > pulse.openTodoCount)) &&
    (Boolean(onOpenAllDateTodos) || hasCrossDayItems);
  const overdueCrossDayCount = globalCommitments?.overdue_count ?? pulse.overdueCommitmentCount;

  async function handleCopyDailyBrief() {
    const md = isWeekly
      ? buildWeeklyPulseBriefMarkdown(pulse, weeklyDigest, { entries })
      : buildDailyPulseBriefMarkdown(pulse, { date, entries });
    try {
      await navigator.clipboard.writeText(md);
      setCopiedBrief(true);
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => setCopiedBrief(false), 2200);
      toast.success(
        isWeekly
          ? '已复制近7天工作周报（Markdown），可直接粘贴分享'
          : '已复制今日工作简报（Markdown），可直接粘贴分享',
      );
    } catch {
      toast.warning('未能访问系统剪贴板，请稍后重试');
    }
  }

  const projectRollups = pulse.projectRollups ?? [];
  const weeklyCommitments = weeklyDigest?.open_commitments ?? [];
  const weeklyExtraEntities = isWeekly
    ? pulse.entityChips.filter(
        chip =>
          chip.kind === 'person' ||
          projectRollups.length === 0 ||
          !projectRollups.some(r => r.projectId && r.projectId === chip.id),
      )
    : pulse.entityChips;

  const hasDetailRows = isWeekly
    ? weeklyLoading ||
      projectRollups.length > 0 ||
      weeklyCommitments.length > 0 ||
      weeklyExtraEntities.length > 0
    : pulse.openTodos.length > 0 || pulse.allTodosCleared || pulse.entityChips.length > 0;
  const previewTodos = pulse.openTodos.slice(0, 3);
  const extraTodoCount = Math.max(0, pulse.openTodoCount - previewTodos.length);

  return (
    <section
      className={`tl-daily-pulse${collapsed ? ' is-collapsed' : ''}${isWeekly ? ' is-weekly' : ''}`}
      data-testid="tl-daily-pulse"
      data-pulse-window={pulseWindow}
      aria-label={pulse.heading}
    >
      <div className="tl-daily-pulse-head">
        <div className="tl-daily-pulse-left">
          <span className="tl-daily-pulse-title">
            <Sparkles size={13} strokeWidth={2} aria-hidden="true" />
            <strong>{pulse.heading}</strong>
            {isWeekly && pulse.dateRangeLabel && (
              <span className="tl-pulse-range-pill" data-testid="daily-pulse-range-pill">
                {pulse.dateRangeLabel}
              </span>
            )}
            <span className="tl-daily-pulse-total">{pulse.totalMoments} 条沉淀</span>
          </span>

          {onChangePulseWindow && (
            <div className="tl-pulse-window-toggle" role="group" aria-label="切换统计周期">
              <button
                type="button"
                className="tl-pulse-window-btn"
                data-testid="daily-pulse-window-1d"
                aria-pressed={!isWeekly}
                onClick={() => onChangePulseWindow('1d')}
              >
                今日
              </button>
              <button
                type="button"
                className="tl-pulse-window-btn"
                data-testid="daily-pulse-window-7d"
                aria-pressed={isWeekly}
                onClick={() => onChangePulseWindow('7d')}
              >
                近7天
              </button>
            </div>
          )}

          <div className="tl-daily-pulse-modalities" role="group" aria-label={isWeekly ? '近7天记录构成' : '按记录来源快速筛选'}>
            {pulse.modalities.map(m => {
              if (isWeekly) {
                return (
                  <span key={m.kind} className="tl-pulse-mod-pill is-summary" data-kind={m.kind}>
                    {modalityIcon(m.kind)}
                    <span>{m.label}</span>
                    <strong>{m.count}</strong>
                  </span>
                );
              }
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
              <span className="tl-pulse-meta-pill" data-testid="daily-pulse-bookmarks-pill" title={isWeekly ? '近7天语音重点标记数' : '今日及近期语音重点标记数'}>
                <Star size={11.5} strokeWidth={2} aria-hidden="true" />
                <span>语音重点</span>
                <strong>{pulse.voiceBookmarkCount}</strong>
              </span>
            )}
          </div>
        </div>

        <div className="tl-daily-pulse-actions">
          {showCrossDayAction && (hasCrossDayItems ? (
            <UiPopover
              open={crossDayOpen}
              onOpenChange={setCrossDayOpen}
              side="bottom"
              align="end"
              sideOffset={6}
              ariaLabel="跨日待跟进承诺"
              className="tl-crossday-popover"
              trigger={
                <button
                  type="button"
                  className={`tl-pulse-global-pill${crossDayOpen ? ' is-open' : ''}`}
                  data-testid="daily-pulse-global-commitments-btn"
                  aria-expanded={crossDayOpen}
                  title="查看并处理跨日尚未收口的待办与承诺"
                >
                  <Clock size={12} strokeWidth={2} aria-hidden="true" />
                  <span>
                    {isWeekly ? '待跟进承诺' : '跨日待跟进'} {pulse.globalOpenCommitmentCount}
                    {pulse.overdueCommitmentCount > 0 ? ` · 含 ${pulse.overdueCommitmentCount} 项已过原定节点` : ''}
                  </span>
                  <ChevronDown size={11.5} strokeWidth={2} aria-hidden="true" />
                </button>
              }
            >
              <div className="tl-crossday-drawer" data-testid="daily-pulse-crossday-drawer">
                <div className="tl-crossday-head">
                  <div className="tl-crossday-head-title">
                    <strong>跨日待跟进承诺</strong>
                    <span className="tl-crossday-count">{crossDayItems.length} 项</span>
                    {overdueCrossDayCount > 0 && (
                      <span className="tl-crossday-overdue-summary">
                        含 {overdueCrossDayCount} 项已过原定节点
                      </span>
                    )}
                  </div>
                  <button
                    type="button"
                    className="tl-crossday-close-btn"
                    aria-label="关闭跨日待跟进面板"
                    onClick={() => setCrossDayOpen(false)}
                  >
                    <X size={13} strokeWidth={2} aria-hidden="true" />
                  </button>
                </div>

                <ul className="tl-crossday-list">
                  {crossDayItems.map(item => {
                    const isEditableTodo = item.source === 'timeline_todo' && !item.read_only;
                    const isDone = item.todo_status === 'done';
                    const jumpDate = item.occurred_date ?? item.work_date ?? null;
                    const dateLabel = jumpDate ?? '未定日期';
                    const sourceBadgeLabel = item.source === 'work_task' ? '任务队列' : '只读';
                    return (
                      <li
                        key={`${item.source}-${item.id}`}
                        className={`tl-crossday-row${item.overdue ? ' is-overdue' : ''}${isDone ? ' is-done' : ''}`}
                        data-testid={`crossday-item-${item.id}`}
                      >
                        {isEditableTodo ? (
                          <button
                            type="button"
                            className={`tl-crossday-check${isDone ? ' is-done' : ''}`}
                            data-testid={`crossday-toggle-${item.id}`}
                            disabled={busy || item.id.startsWith('optimistic:')}
                            aria-label={isDone ? `重新打开「${item.title}」` : `标记「${item.title}」为已完成`}
                            title={isDone ? '点击重新打开待办' : '点击标记为已完成'}
                            onClick={() => onToggleCommitmentItem?.(item)}
                          >
                            {isDone ? (
                              <CheckSquare size={14} strokeWidth={2} aria-hidden="true" />
                            ) : (
                              <Square size={14} strokeWidth={2} aria-hidden="true" />
                            )}
                          </button>
                        ) : (
                          <span className="tl-crossday-source-badge" data-source={item.source}>
                            {sourceBadgeLabel}
                          </span>
                        )}

                        <div className="tl-crossday-main">
                          <div className={`tl-crossday-title${isDone ? ' is-done' : ''}`} title={item.title}>
                            {item.title}
                          </div>
                          <div className="tl-crossday-meta">
                            <span className="tl-crossday-date" title={dateLabel}>
                              {dateLabel}
                            </span>
                            {item.due_display && (
                              <span className="tl-crossday-due">期限 {item.due_display}</span>
                            )}
                            {item.overdue && (
                              <span className="tl-crossday-overdue">已过原定节点</span>
                            )}
                          </div>
                        </div>

                        {onJumpToCommitment && (
                          <button
                            type="button"
                            className="tl-crossday-jump-btn"
                            data-testid={`crossday-jump-${item.id}`}
                            title={
                              item.source === 'work_task'
                                ? '打开待办与交办核对定位该事项'
                                : '定位到时间线对应日期与记录'
                            }
                            onClick={() => {
                              setCrossDayOpen(false);
                              onJumpToCommitment(jumpDate, item.id, item.source);
                            }}
                          >
                            定位
                          </button>
                        )}
                      </li>
                    );
                  })}
                </ul>

                {onOpenAllDateTodos && (
                  <div className="tl-crossday-footer">
                    <button
                      type="button"
                      className="tl-crossday-expand-btn"
                      data-testid="crossday-expand-all-btn"
                      onClick={() => {
                        setCrossDayOpen(false);
                        onOpenAllDateTodos();
                      }}
                    >
                      在时间线中展开全部
                    </button>
                  </div>
                )}
              </div>
            </UiPopover>
          ) : (
            <button
              type="button"
              className="tl-pulse-global-pill"
              data-testid="daily-pulse-global-commitments-btn"
              title="查看全部日期中尚未收口的待办与承诺"
              onClick={onOpenAllDateTodos}
            >
              <Clock size={12} strokeWidth={2} aria-hidden="true" />
              <span>
                {isWeekly ? '待跟进承诺' : '跨日待跟进'} {pulse.globalOpenCommitmentCount}
                {pulse.overdueCommitmentCount > 0 ? ` · 含 ${pulse.overdueCommitmentCount} 项已过原定节点` : ''}
              </span>
            </button>
          ))}
          {!isWeekly && ((pulse.openTodoCount > 0 || todoFocusOnly) ? (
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
          ) : null)}

          {onAskInChat && (
            <button
              type="button"
              className="tl-pulse-chat-btn"
              data-testid="daily-pulse-summarize-chat-btn"
              title={isWeekly ? '携带近7天工作脉络进入对话总结' : '携带今日工作脉络进入对话总结'}
              onClick={() =>
                onAskInChat(
                  buildTimelineChatSummaryPrompt(pulse, {
                    date,
                    entries,
                    weeklyDigest,
                  }),
                )
              }
            >
              <MessageSquareQuote size={12} strokeWidth={1.95} aria-hidden="true" />
              <span>{isWeekly ? '在对话中总结本周' : '在对话中总结今日'}</span>
            </button>
          )}

          <button
            type="button"
            className={`tl-pulse-copy-btn${copiedBrief ? ' is-copied' : ''}`}
            data-testid="daily-pulse-copy-brief-btn"
            data-mode={pulseWindow}
            title={
              isWeekly
                ? '复制近7天工作周报（Markdown），可直接粘贴到飞书、微信或邮件'
                : '复制今日工作简报（Markdown），可直接粘贴到飞书、微信或邮件'
            }
            onClick={() => void handleCopyDailyBrief()}
          >
            {copiedBrief ? (
              <Check size={12} strokeWidth={2.2} aria-hidden="true" />
            ) : (
              <Copy size={12} strokeWidth={1.9} aria-hidden="true" />
            )}
            <span>
              {isWeekly
                ? copiedBrief ? '已复制周报' : '复制周报'
                : copiedBrief ? '已复制简报' : '复制简报'}
            </span>
          </button>

          {hasDetailRows && (
            <button
              type="button"
              className="tl-pulse-collapse-btn"
              data-testid="daily-pulse-collapse-btn"
              aria-expanded={!collapsed}
              aria-label={collapsed ? '展开脉络与周报详情' : '收起脉络与周报详情'}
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
          {isWeekly ? (
            <>
              {weeklyLoading && !weeklyDigest && (
                <div className="tl-pulse-row">
                  <span className="tl-pulse-row-label">周报汇总</span>
                  <span className="tl-pulse-loading-note">正在汇总近 7 天工作脉络与项目进展…</span>
                </div>
              )}

              {projectRollups.length > 0 && (
                <div className="tl-pulse-row">
                  <span className="tl-pulse-row-label">重点项目</span>
                  <div className="tl-pulse-project-rollups" role="group" aria-label="近7天重点项目进展">
                    {projectRollups.map(rollup => {
                      const key = rollup.projectId || rollup.projectTitle;
                      const metaLabel = `${rollup.timelineCount} 条`;
                      const content = (
                        <>
                          <FolderKanban size={11.5} strokeWidth={1.9} aria-hidden="true" />
                          <span className="tl-pulse-project-chip-name">{rollup.projectTitle}</span>
                          {rollup.timelineCount > 0 && (
                            <span className="tl-pulse-project-chip-meta">{metaLabel}</span>
                          )}
                          {rollup.openCommitmentCount > 0 && (
                            <span className="tl-pulse-project-chip-badge">
                              {rollup.openCommitmentCount} 待办
                            </span>
                          )}
                        </>
                      );
                      return rollup.projectId ? (
                        <button
                          key={key}
                          type="button"
                          className="tl-pulse-project-chip"
                          data-testid={`daily-pulse-rollup-${rollup.projectId}`}
                          title={`在记忆图谱中查看项目「${rollup.projectTitle}」`}
                          onClick={() => onOpenGraphNode(rollup.projectId!)}
                        >
                          {content}
                          <ChevronRight size={11} strokeWidth={2} className="tl-pulse-chip-arrow" aria-hidden="true" />
                        </button>
                      ) : (
                        <span key={key} className="tl-pulse-project-chip">
                          {content}
                        </span>
                      );
                    })}
                  </div>
                </div>
              )}

              {weeklyCommitments.length > 0 && (
                <div className="tl-pulse-row">
                  <span className="tl-pulse-row-label">待跟进</span>
                  <div className="tl-pulse-commitments">
                    {weeklyCommitments.slice(0, 3).map(item => (
                      <span
                        key={item.id}
                        className={`tl-pulse-commitment-chip${item.overdue ? ' is-overdue' : ''}`}
                        title={item.title}
                      >
                        <span className="tl-pulse-commitment-title">{item.title}</span>
                        {item.occurred_date && (
                          <span className="tl-pulse-commitment-date" title={item.occurred_date}>
                            {/^\d{4}-\d{2}-\d{2}$/.test(item.occurred_date) ? item.occurred_date.slice(5) : item.occurred_date}
                          </span>
                        )}
                        {item.overdue && (
                          <span className="tl-pulse-commitment-overdue">已过节点</span>
                        )}
                      </span>
                    ))}
                    {weeklyCommitments.length > 3 && onOpenAllDateTodos && (
                      <button
                        type="button"
                        className="tl-pulse-more-btn"
                        onClick={onOpenAllDateTodos}
                      >
                        查看全部 {weeklyCommitments.length} 项
                      </button>
                    )}
                  </div>
                </div>
              )}

              {weeklyExtraEntities.length > 0 && (
                <div className="tl-pulse-row">
                  <span className="tl-pulse-row-label">活跃图谱</span>
                  <div className="tl-pulse-entities" role="group" aria-label="近7天活跃项目与人物">
                    {weeklyExtraEntities.map(chip => (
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
            </>
          ) : (
            <>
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
            </>
          )}
        </div>
      )}
    </section>
  );
}
