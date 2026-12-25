import { useEffect, useMemo, useRef, useState } from 'react';
import { CheckCircle2, ClipboardList, Clock, RefreshCw } from 'lucide-react';
import {
  request,
  type CandidatePreview,
  type QueueView,
  type TaskControl,
  type WorkTask,
} from '../../bridge';
import './tasks.css';
import { TaskDeadlineEditor } from './TaskDeadlineEditor';

export type TaskFilterTab = 'active' | 'done' | 'all';

const states: Record<string, string> = {
  awaiting_clarification: '待澄清',
  pending: '待处理',
  in_progress: '进行中',
  waiting_others: '等待他人',
  blocked: '受阻',
  awaiting_acceptance: '待验收',
  completed: '已完成',
  cancelled: '已取消',
};

const accepted: Record<string, string> = {
  unknown: '是否接受尚未确认',
  accepted: '已明确接受',
  declined: '已明确拒绝',
};

export function taskStateTone(state: string): 'positive' | 'warning' | 'accent' | undefined {
  if (state === 'completed') return 'positive';
  if (state === 'in_progress' || state === 'awaiting_acceptance') return 'accent';
  if (state === 'awaiting_clarification' || state === 'blocked' || state === 'waiting_others') return 'warning';
  return undefined;
}

export function filterWorkTasksByTab(tasks: readonly WorkTask[], tab: TaskFilterTab): WorkTask[] {
  if (tab === 'all') return tasks as WorkTask[];
  const isClosed = (s: string) => s === 'completed' || s === 'cancelled';
  return tab === 'done'
    ? tasks.filter(t => isClosed(t.state))
    : tasks.filter(t => !isClosed(t.state));
}

export function TaskQueuePane({
  connected,
  refreshRevision = 0,
  onChanged,
  focusTask = null,
}: {
  connected: boolean;
  refreshRevision?: number;
  onChanged: () => Promise<void>;
  focusTask?: string | null;
}) {
  const [queue, setQueue] = useState<QueueView | null>(null);
  const [preview, setPreview] = useState<CandidatePreview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [tab, setTab] = useState<TaskFilterTab>('active');
  const [confirmation, setConfirmation] = useState<{ task: WorkTask; control: TaskControl } | null>(null);
  const generation = useRef(0);
  const focusedRow = useRef<HTMLLIElement>(null);
  const focused = queue?.tasks.find(task => task.id === focusTask)?.id;

  useEffect(() => {
    if (focused) focusedRow.current?.focus();
  }, [focused]);

  // Capture-phase Escape cancels inline preview/confirmation without closing outer drawer
  useEffect(() => {
    if (!preview && !confirmation) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape' && !busy) {
        e.preventDefault();
        e.stopPropagation();
        setPreview(null);
        setConfirmation(null);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [preview, confirmation, busy]);

  async function read(current: number, more = false) {
    const v = await request({
      kind: 'get_work_queue',
      task_after: more ? queue?.next_task ?? null : null,
      candidate_after: more ? queue?.next_candidate ?? null : null,
    });
    if (current !== generation.current) return;
    if (v.kind !== 'work_queue') throw Error('待办读取回执无法核对。');
    if (focusTask) {
      const focusedRes = await request({ kind: 'get_work_task', id: focusTask });
      if (current !== generation.current) return;
      if (focusedRes.kind === 'work_task') {
        v.tasks = [focusedRes.task, ...v.tasks.filter(t => t.id !== focusedRes.task.id)];
        if (focusedRes.task.state === 'completed' || focusedRes.task.state === 'cancelled') {
          setTab('all');
        }
      }
    }
    setQueue(old =>
      more && old
        ? {
            ...v,
            tasks: old.next_task
              ? [...new Map([...old.tasks, ...v.tasks].map(t => [t.id, t])).values()]
              : old.tasks,
            candidates: old.next_candidate
              ? [...new Map([...old.candidates, ...v.candidates].map(c => [c.id, c])).values()]
              : old.candidates,
            next_task: old.next_task ? v.next_task : null,
            next_candidate: old.next_candidate ? v.next_candidate : null,
          }
        : v,
    );
  }

  useEffect(() => {
    const current = ++generation.current;
    setQueue(null);
    setPreview(null);
    setConfirmation(null);
    setError('');
    setBusy(false);
    if (connected) {
      void read(current).catch(e => current === generation.current && setError((e as Error).message));
    }
    return () => {
      generation.current++;
    };
  }, [connected, refreshRevision, focusTask]);

  async function run(work: (current: number) => Promise<void>) {
    if (busy) return;
    const current = generation.current;
    setBusy(true);
    setError('');
    try {
      await work(current);
    } catch (e) {
      if (current === generation.current) setError((e as Error).message);
    } finally {
      if (current === generation.current) setBusy(false);
    }
  }

  function candidate(id: string, decision: 'confirm' | 'dismiss') {
    void run(async current => {
      const v = await request({ kind: 'preview_task_candidate', candidate: id, decision });
      if (current !== generation.current) return;
      if (v.kind !== 'task_candidate_preview') throw Error('交办核对预览无法核对。');
      setConfirmation(null);
      setPreview(v);
    });
  }

  function apply() {
    if (!preview) return;
    void run(async current => {
      const v = await request({ kind: 'apply_task_candidate', token: preview.token });
      if (current !== generation.current) return;
      if (v.kind !== 'task_candidate_applied') throw Error('交办核对保存回执无法核对。');
      setPreview(null);
      await read(current);
      await onChanged();
    });
  }

  function control() {
    if (!confirmation || !queue) return;
    void run(async current => {
      const v = await request({
        kind: 'control_work_task',
        task: confirmation.task.revision,
        control: confirmation.control,
        expected_policy: queue.policy_revision,
      });
      if (current !== generation.current) return;
      if (v.kind !== 'work_task_changed') throw Error('待办状态保存回执无法核对。');
      setConfirmation(null);
      await read(current);
      await onChanged();
    });
  }

  function choose(task: WorkTask, ctrl: TaskControl) {
    setPreview(null);
    setConfirmation({ task, control: ctrl });
  }

  const labels: Record<TaskControl, string> = {
    snooze15_minutes: '15分钟后再提醒',
    start: '开始处理',
    complete: '我确认已完成',
    cancel: '取消这项任务',
    reopen: '重新打开',
    accept: '确认已接受',
    decline: '确认已拒绝',
  };

  const activeCount = useMemo(
    () => (queue ? filterWorkTasksByTab(queue.tasks, 'active').length : 0),
    [queue],
  );
  const doneCount = useMemo(
    () => (queue ? filterWorkTasksByTab(queue.tasks, 'done').length : 0),
    [queue],
  );
  const shownTasks = useMemo(
    () => (queue ? filterWorkTasksByTab(queue.tasks, tab) : []),
    [queue, tab],
  );

  return (
    <section className="task-queue" aria-labelledby="task-queue-title">
      <div className="task-heading">
        <div>
          <h2 id="task-queue-title">待办与交办核对</h2>
          <p className="task-subtitle">任务状态与是否接受分别记录。资料中的交办线索先核对，再决定是否加入当前待办。</p>
        </div>
        <button
          type="button"
          className="btn-secondary task-refresh-btn"
          disabled={!connected || busy}
          onClick={() => void run(current => read(current))}
        >
          <RefreshCw size={13} className={busy ? 'spin' : undefined} aria-hidden="true" />
          <span>刷新待办</span>
        </button>
      </div>

      {error && (
        <p role="alert" className="task-error-banner">
          {error}
        </p>
      )}

      {!connected && (
        <div className="task-empty-card" role="status">
          <ClipboardList size={20} strokeWidth={1.7} aria-hidden="true" />
          <strong>请先开启本机工作记忆并设置你的称呼</strong>
          <p className="muted">开启后即可自动汇聚文档、会议与聊天中的交办线索并核对期限。</p>
        </div>
      )}

      {connected && !queue && !error && (
        <div className="task-skeleton-list" data-testid="task-queue-skeleton" role="status" aria-busy="true" aria-label="正在读取本机待办">
          <div className="task-skeleton-card" />
          <div className="task-skeleton-card is-short" />
          <div className="task-skeleton-card" />
        </div>
      )}

      {preview && (
        <div className="task-review-preview" role="region" aria-label="交办核对预览">
          <h3>{preview.decision === 'confirm' ? '确认当前工作' : '忽略这条候选'}</h3>
          <p className="task-preview-title">{preview.title}</p>
          <blockquote>{preview.quote}</blockquote>
          <p className="muted">依据：{preview.source_label}</p>
          <ul>
            {preview.impacts.map((s, i) => (
              <li key={i}>{s}</li>
            ))}
          </ul>
          <div className="task-preview-actions">
            <button type="button" className="btn-primary" disabled={busy} onClick={apply}>
              {preview.decision === 'confirm' ? '确认加入我的待办' : '确认忽略'}
            </button>
            <button type="button" className="btn-secondary" disabled={busy} onClick={() => setPreview(null)}>
              返回核对
            </button>
          </div>
        </div>
      )}

      {confirmation && (
        <div className="task-control-preview" role="region" aria-label="待办状态核对">
          <h3>{labels[confirmation.control]}</h3>
          <p className="task-preview-title">{confirmation.task.title}</p>
          <p className="muted">
            {confirmation.control === 'complete'
              ? '这会记录你明确确认完成；不代表系统取得了交付或验收回执。'
              : '这会保存你的明确状态选择，原话依据继续保留。'}
          </p>
          <div className="task-preview-actions">
            <button type="button" className="btn-primary" disabled={busy} onClick={control}>
              确认保存状态
            </button>
            <button type="button" className="btn-secondary" disabled={busy} onClick={() => setConfirmation(null)}>
              返回待办
            </button>
          </div>
        </div>
      )}

      {queue && (
        <>
          <div className="task-section-head">
            <h3>
              待核对交办
              {queue.candidates.length > 0 && (
                <span className="settings-pill" data-tone="warning">{queue.candidates.length}</span>
              )}
            </h3>
          </div>
          {!queue.candidates.length ? (
            <p className="task-empty-inline">当前已读取范围内没有待核对的交办线索。</p>
          ) : (
            <ul className="candidate-list">
              {queue.candidates.map(c => (
                <li key={c.id} className="task-card is-candidate">
                  <div className="task-card-top">
                    <h4>{c.title}</h4>
                    <span className="settings-pill" data-tone="warning">待核对</span>
                  </div>
                  <p className="task-card-meta">
                    {c.source_label}
                    {c.due_original ? ` · 原话时间：${c.due_original}（日期含义待核对）` : ''}
                  </p>
                  <div className="task-actions">
                    <button type="button" className="btn-primary" disabled={busy || !c.can_confirm} onClick={() => candidate(c.id, 'confirm')}>
                      核对为当前工作
                    </button>
                    <button type="button" className="btn-secondary" disabled={busy} onClick={() => candidate(c.id, 'dismiss')}>
                      忽略这条候选
                    </button>
                  </div>
                  {!c.can_confirm && (
                    <p className="task-card-note">涉及已有任务、人物或项目歧义，暂不能直接新建。</p>
                  )}
                </li>
              ))}
            </ul>
          )}

          <div className="task-section-head">
            <h3>我的待办</h3>
            <div className="task-filter-tabs" role="tablist" aria-label="按待办状态筛选">
              <button type="button" role="tab" aria-selected={tab === 'active'} onClick={() => setTab('active')}>
                待跟进 ({activeCount})
              </button>
              <button type="button" role="tab" aria-selected={tab === 'done'} onClick={() => setTab('done')}>
                已收口 ({doneCount})
              </button>
              <button type="button" role="tab" aria-selected={tab === 'all'} onClick={() => setTab('all')}>
                全部 ({queue.tasks.length})
              </button>
            </div>
          </div>

          {!shownTasks.length ? (
            <div className="task-empty-card" data-testid="task-list-empty">
              <CheckCircle2 size={20} strokeWidth={1.7} aria-hidden="true" />
              <strong>
                {tab === 'active' && doneCount > 0
                  ? '当前待办已全部收口'
                  : tab === 'done'
                    ? '暂无已完成待办'
                    : '当前已读取范围内没有待办'}
              </strong>
              <p className="muted">
                {tab === 'active' && doneCount > 0
                  ? `已完成 ${doneCount} 项任务，可切换至「已收口」回看记录。`
                  : '在对话、会议记录或时间线中记录待办后，将在此集中管理。'}
              </p>
            </div>
          ) : (
            <ul className="work-task-list">
              {shownTasks.map(task => {
                const tone = taskStateTone(task.state);
                return (
                  <li
                    key={task.id}
                    ref={task.id === focused ? focusedRow : undefined}
                    tabIndex={task.id === focused ? -1 : undefined}
                    data-task-id={task.id}
                    className={`task-card${task.state === 'completed' ? ' is-done' : ''}`}
                  >
                    <div className="task-card-top">
                      <h4>{task.title}</h4>
                      <span className="settings-pill" data-tone={tone}>
                        {states[task.state] ?? '状态待核对'}
                      </span>
                    </div>
                    <p className="task-card-meta">
                      {accepted[task.acceptance] ?? '接受情况待核对'}
                      {task.read_only ? ' · 迁移待办（原归属待核对）' : ''}
                    </p>
                    {task.due_original && (
                      <p className="task-card-due">
                        <Clock size={12} strokeWidth={1.9} aria-hidden="true" />
                        <span>
                          {task.due_confirmed ? '已核对期限' : '来源中的期限'}：{task.due_original} · {task.due_display}
                        </span>
                      </p>
                    )}
                    {task.snoozed_until && (
                      <p className="task-card-note">
                        稍后提醒：{new Date(task.snoozed_until.utc).toLocaleString('zh-CN')}，原截止日期不变。
                      </p>
                    )}
                    {!task.read_only && (
                      <TaskDeadlineEditor task={task} disabled={!connected || busy} onSaved={onChanged} />
                    )}
                    {task.requirements.length > 0 && (
                      <details className="task-req-details">
                        <summary>原始要求 ({task.requirements.length})</summary>
                        {task.requirements.map((requirement, index) => (
                          <p key={index}>{requirement}</p>
                        ))}
                      </details>
                    )}
                    {!task.read_only && (
                      <div className="task-actions">
                        {task.acceptance === 'unknown' && (
                          <>
                            <button type="button" className="btn-secondary" disabled={busy} onClick={() => choose(task, 'accept')}>
                              确认已接受
                            </button>
                            <button type="button" className="btn-ghost" disabled={busy} onClick={() => choose(task, 'decline')}>
                              确认已拒绝
                            </button>
                          </>
                        )}
                        {['pending', 'awaiting_clarification'].includes(task.state) && (
                          <button type="button" className="btn-secondary" disabled={busy} onClick={() => choose(task, 'start')}>
                            开始处理
                          </button>
                        )}
                        {!['completed', 'cancelled'].includes(task.state) && (
                          <>
                            <button type="button" className="btn-primary" disabled={busy} onClick={() => choose(task, 'complete')}>
                              我确认已完成
                            </button>
                            <button type="button" className="btn-secondary" disabled={busy} onClick={() => choose(task, 'snooze15_minutes')}>
                              15分钟后再提醒
                            </button>
                            <button type="button" className="btn-ghost" disabled={busy} onClick={() => choose(task, 'cancel')}>
                              取消这项任务
                            </button>
                          </>
                        )}
                        {['completed', 'cancelled'].includes(task.state) && (
                          <button type="button" className="btn-secondary" disabled={busy} onClick={() => choose(task, 'reopen')}>
                            重新打开
                          </button>
                        )}
                      </div>
                    )}
                  </li>
                );
              })}
            </ul>
          )}

          {(queue.next_task || queue.next_candidate) && (
            <button
              type="button"
              className="btn-secondary task-load-more"
              disabled={busy}
              onClick={() => void run(current => read(current, true))}
            >
              读取更多待办与候选
            </button>
          )}
        </>
      )}
    </section>
  );
}
