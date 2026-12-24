import { useEffect, useState, type FormEvent } from 'react';
import { CheckCircle2, FileSpreadsheet, Mic, Monitor, Radio, Settings, Smartphone, UserCheck } from 'lucide-react';
import { toast } from 'sonner';
import { request, type CaptureControlStatus, type Status } from '../../bridge';
import { SpeakerReview } from '../events/SpeakerReview';
import type { SettingsTarget } from '../settings/SettingsWorkspace';
import type { ReportReader } from '../reports/contracts';
import type { SpeakerReviewTarget, WorkspaceResult, WorkspaceScope } from './workspaceContracts';
import './workspace-results.css';

export type WorkspaceHandlers = {
  onSettings: (target: SettingsTarget) => void;
  onOpenReport: (id: string) => void;
  onOpenObservation: (id: string) => void;
  onOpenObservations: () => void;
};

type Props = WorkspaceHandlers & {
  view: WorkspaceResult;
  active: boolean;
  onTask: (id: string) => void;
  onUpdateView?: (next: WorkspaceResult) => void;
};

const settingsLabels: Record<SettingsTarget, string> = {
  model: '模型与对话',
  external_agents: '外部代理',
  builtin_llm: '内置模型',
  local_mcp: '开发者与外接集成',
  telemetry: '开发者与外接集成',
  memory: '记忆与资料',
  memory_switch: '工作记忆与备份清理',
  import: '资料导入与工作目录',
  watched_folders: '资料导入与工作目录',
  backup: '工作记忆与备份清理',
  runtime: '系统维护与迁移',
  retention: '工作记忆与备份清理',
  semantic: '系统维护与迁移',
  migration: '系统维护与迁移',
  capture: '采集与设备',
  audio: '语音与会议采集',
  microphone: '语音与会议采集',
  meeting_dual_track: '语音与会议采集',
  screen: '工作窗口与规则',
  perception: '工作窗口与规则',
  watchlist: '工作窗口与规则',
  phone: '手机配对与同步',
  owner: '个人称呼与画像',
  briefings: '简报、提醒与快捷键',
  voice: '语音与会议采集',
  ergonomics: '简报、提醒与快捷键',
  app_update: '软件更新与自动推送',
  reminders: '简报、提醒与快捷键',
  methods: '开发者与外接集成',
  onboarding: '外观与字号',
  personal: '个人与偏好',
  appearance: '外观与字号',
  theme: '外观与字号',
  font_size: '外观与字号',
  advanced: '进阶与开发者选项',
  dev_integrations: '开发者与外接集成',
  system_maintenance: '系统维护与迁移',
};
const captureLabels: Record<string, string> = {
  'pc-microphone': '麦克风',
  'pc-computer-audio': '电脑音频',
  'pc-screen': '窗口',
  'phone-capture': '手机',
};

function dateLabel(value: string, timezone: string, exclusive = false) {
  return new Intl.DateTimeFormat('zh-CN', { timeZone: timezone, year: 'numeric', month: 'long', day: 'numeric' }).format(
    new Date(Date.parse(value) - (exclusive ? 1 : 0)),
  );
}

function sourceIcon(id: string) {
  if (id === 'microphone') return <Mic size={13} strokeWidth={1.8} aria-hidden="true" />;
  if (id === 'screen') return <Monitor size={13} strokeWidth={1.8} aria-hidden="true" />;
  return <Smartphone size={13} strokeWidth={1.8} aria-hidden="true" />;
}

function ReportReceipt({ report, onOpenReport }: { report: ReportReader; onOpenReport: (id: string) => void }) {
  const { coverage } = report;
  return (
    <section className="chat-interactive-card workspace-result" data-tone="ok" aria-label="汇报结果">
      <header className="cic-header">
        <div className="cic-title-wrap">
          <span className="cic-icon" data-tone="ok"><FileSpreadsheet size={15} strokeWidth={1.85} aria-hidden="true" /></span>
          <h3>{report.title}</h3>
        </div>
        <span className="cic-pill" data-tone="ok">草稿已生成</span>
      </header>
      {coverage && (
        <div className="cic-rows">
          <div className="cic-row">
            <span className="cic-row-label">汇报周期</span>
            <span className="cic-row-val">{coverage.project ? `${coverage.project} · ` : ''}{dateLabel(coverage.period.start.utc, coverage.timezone)} 至 {dateLabel(coverage.period.end.utc, coverage.timezone, true)}</span>
          </div>
          <div className="cic-row">
            <span className="cic-row-label">事实依据</span>
            <span className="cic-row-val">已读 {coverage.candidate_count} 条候选记录 · {coverage.unknown_occurrence_count} 条时间未知</span>
          </div>
        </div>
      )}
      <div className="cic-actions">
        <button type="button" className="btn-primary" onClick={() => onOpenReport(report.body.entity_id)}>打开汇报草稿与来源</button>
      </div>
    </section>
  );
}

function ReportScopeCard({
  scope,
  onOpenReport,
  onGenerated,
}: {
  scope: WorkspaceScope;
  onOpenReport: (id: string) => void;
  onGenerated?: (report: ReportReader) => void;
}) {
  const [start, setStart] = useState(scope.start ?? '');
  const [end, setEnd] = useState(scope.end ?? '');
  const [query, setQuery] = useState(scope.project_query);
  const [options, setOptions] = useState(scope.projects);
  const [selected, setSelected] = useState(scope.projects.length === 1 ? scope.projects[0].id : scope.all_projects ? 'all' : 'all');
  const [expectedPolicy, setExpectedPolicy] = useState(scope.expected_policy);
  const [stale, setStale] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [report, setReport] = useState<ReportReader | null>(null);

  if (report) return <ReportReceipt report={report} onOpenReport={onOpenReport} />;

  async function search() {
    if (busy || !query.trim()) return;
    setBusy(true);
    setError('');
    setSelected('');
    try {
      const value = await request({ kind: 'search_projects', name: query.trim() });
      if (value.kind !== 'project_options') throw Error('项目范围暂不可读取。');
      setOptions(value.options);
      if (value.options.length === 1) setSelected(value.options[0].id);
      else if (!value.options.length) setError('没有找到同名项目，可修改名称或直接选择「全部已授权项目」。');
    } catch (cause) {
      setError((cause as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function refreshScope() {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      const mem = await request({ kind: 'get_memory_settings' });
      if (mem.kind !== 'memory_settings') throw Error('无法读取最新记忆策略，请稍后重试。');
      setExpectedPolicy(mem.settings.policy_revision);
      setStale(false);
    } catch (cause) {
      setError((cause as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function generate() {
    if (busy || !start || !end || start > end || !selected) return;
    setBusy(true);
    setError('');
    try {
      const value = await request({
        kind: 'create_scoped_work_report',
        start,
        end,
        project: selected === 'all' ? null : selected,
        expected_policy: expectedPolicy,
      });
      if (value.kind !== 'work_report') throw Error('汇报草稿回执暂不可核对。');
      setStale(false);
      setReport(value.report);
      onGenerated?.(value.report);
    } catch (cause) {
      const code = (cause as { code?: string }).code ?? '';
      const message = (cause as Error).message;
      setError(message);
      if (code === 'report_changed' || message.includes('已变化') || message.includes('刷新')) setStale(true);
    } finally {
      setBusy(false);
    }
  }

  const disabledReason = !start || !end ? '请先选择起止日期' : start > end ? '开始日期不能晚于结束日期' : !selected ? '请先在「纳入项目」中选择项目范围' : '';

  return (
    <section className="chat-interactive-card workspace-result" data-tone="info" aria-label="汇报范围">
      <header className="cic-header">
        <div className="cic-title-wrap">
          <span className="cic-icon" data-tone="info"><FileSpreadsheet size={15} strokeWidth={1.85} aria-hidden="true" /></span>
          <h3>核对汇报范围</h3>
        </div>
        <span className="cic-pill" data-tone="info">可溯源事实底稿</span>
      </header>
      <p className="cic-desc">按起止日期与所选项目汇总本机工作记忆，生成可导出 Markdown 的事实底稿。</p>
      <div className="cic-form-grid">
        <label>
          <span>开始日期</span>
          <input type="date" value={start} disabled={busy} onChange={e => setStart(e.target.value)} />
        </label>
        <label>
          <span>结束日期</span>
          <input type="date" value={end} disabled={busy} onChange={e => setEnd(e.target.value)} />
        </label>
        <label>
          <span>项目名称</span>
          <div className="cic-input-with-btn">
            <input
              value={query}
              placeholder="输入项目名搜索，或留空选全部"
              maxLength={120}
              disabled={busy}
              onChange={e => setQuery(e.target.value)}
            />
            <button type="button" className="btn-secondary" onClick={() => void search()} disabled={busy || !query.trim()}>查找</button>
          </div>
        </label>
        <label>
          <span>纳入项目</span>
          <select value={selected} disabled={busy} onChange={e => setSelected(e.target.value)}>
            <option value="">请选择项目范围</option>
            <option value="all">全部已授权项目</option>
            {options.map(option => (
              <option key={option.id} value={option.id}>{option.name}</option>
            ))}
          </select>
        </label>
      </div>
      {error && <p className="cic-error" role="alert">{error}</p>}
      <div className="cic-actions">
        <button
          type="button"
          className="btn-primary workspace-primary-btn"
          title={disabledReason || undefined}
          disabled={busy || Boolean(disabledReason)}
          onClick={() => void generate()}
        >
          {busy ? '正在生成事实草稿…' : '生成汇报草稿'}
        </button>
        {stale && <button type="button" className="btn-secondary" disabled={busy} onClick={() => void refreshScope()}>刷新范围</button>}
        {disabledReason && <span className="cic-hint">{disabledReason}</span>}
      </div>
    </section>
  );
}

function CaptureReceipt({
  snapshot,
  active,
  onSettings,
}: {
  snapshot: CaptureControlStatus;
  active: boolean;
  onSettings: (target: SettingsTarget) => void;
}) {
  const [control, setControl] = useState(snapshot);
  const [sources, setSources] = useState<Status['sources']>([]);
  const [changed, setChanged] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    if (!active) return;
    let live = true;
    let inFlight = false;
    async function update() {
      if (inFlight) return;
      inFlight = true;
      try {
        const [next, status] = await Promise.all([request({ kind: 'get_capture_control' }), request({ kind: 'get_status' })]);
        if (!live) return;
        if (next.kind === 'capture_control') {
          if (next.control.version === snapshot.version) setControl(next.control);
          else setChanged(true);
        }
        if (status.kind === 'status') setSources(status.status.sources);
      } catch (cause) {
        if (live) setError((cause as Error).message);
      } finally {
        inFlight = false;
      }
    }
    void update();
    const timer = window.setInterval(() => void update(), 1500);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [active, snapshot.version]);

  return (
    <section className="chat-interactive-card workspace-result" data-tone={control.paused ? 'warn' : 'info'} aria-label="采集回执">
      <header className="cic-header">
        <div className="cic-title-wrap">
          <span className="cic-icon" data-tone={control.paused ? 'warn' : 'ok'}><Radio size={15} strokeWidth={1.85} aria-hidden="true" /></span>
          <h3>{control.paused ? (control.local_confirmed ? '电脑已暂停采集' : '正在核对电脑停采') : '采集状态'}</h3>
        </div>
        <span className="cic-pill" data-tone={control.paused ? 'warn' : 'ok'}>{control.paused ? '已暂停' : '实时状态'}</span>
      </header>
      {changed && <p className="cic-desc">当前控制已更新，下面保留本次请求的回执。</p>}
      <div className="cic-rows">
        {control.paused
          ? control.endpoints.filter(ep => ep.included).map(ep => (
              <div key={ep.id} className="cic-row">
                <span className="cic-row-label">{captureLabels[ep.id] ?? '来源'}</span>
                <span className="cic-row-val" data-tone={ep.error ? 'warn' : ep.input_stopped ? 'ok' : 'warn'}>
                  {ep.error ?? (ep.input_stopped ? '已确认停采' : ep.id === 'phone-capture' ? '等待手机回执' : '等待本机回执')}
                </span>
              </div>
            ))
          : sources.map(src => {
              const target: SettingsTarget = src.id === 'microphone' ? 'microphone' : src.id === 'screen' ? 'screen' : 'phone';
              const tone = src.state === 'ready' ? 'ok' : src.state === 'failed' ? 'warn' : src.state === 'paused' ? 'warn' : 'neutral';
              return (
                <div key={src.id} className="cic-row">
                  <span className="cic-row-label">
                    <span className="cic-dot" data-tone={tone} aria-hidden="true" />
                    {sourceIcon(src.id)}
                    <span>{src.label}</span>
                  </span>
                  <span className="cic-row-val" data-tone={tone}>{src.detail}</span>
                  <button type="button" className="cic-row-link" onClick={() => onSettings(target)}>
                    {src.id === 'microphone' ? '配置音频' : src.id === 'screen' ? '配置窗口' : '连接手机'}
                  </button>
                </div>
              );
            })}
      </div>
      {error && <p className="cic-error" role="status">{error}</p>}
    </section>
  );
}

function InlineOwnerSettingsCard({ onSettings }: { onSettings: (target: SettingsTarget) => void }) {
  const [name, setName] = useState('');
  const [saved, setSaved] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  async function submit(e: FormEvent) {
    e.preventDefault();
    const cleaned = name.trim();
    if (!cleaned || busy) return;
    setBusy(true);
    setError('');
    try {
      const cur = await request({ kind: 'get_owner_profile' });
      if (cur.kind !== 'owner_profile') throw Error('未能读取称呼配置。');
      await request({
        kind: 'set_owner_profile',
        display_name: cleaned,
        expected_revision: cur.profile.revision,
        expected_policy: cur.profile.policy_revision,
      });
      setSaved(cleaned);
      toast.success(`已保存称呼「${cleaned}」`);
    } catch (err) {
      setError((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="chat-interactive-card workspace-result" data-tone={saved ? 'ok' : 'info'} aria-label="设置你的称呼">
      <header className="cic-header">
        <div className="cic-title-wrap">
          <span className="cic-icon" data-tone={saved ? 'ok' : 'info'}><UserCheck size={15} strokeWidth={1.85} aria-hidden="true" /></span>
          <h3>设置你的称呼以筛选待办</h3>
        </div>
        <span className="cic-pill" data-tone={saved ? 'ok' : 'warn'}>{saved ? `已设为 ${saved}` : '未设置'}</span>
      </header>
      <p className="cic-desc">设置你在会议与工作资料中的称呼后，织记即可准确识别交办给你的待办事项。</p>
      {!saved ? (
        <form className="cic-inline-form" onSubmit={e => void submit(e)}>
          <input value={name} onChange={e => setName(e.target.value)} placeholder="输入你的称呼，例如：陈星河" maxLength={32} disabled={busy} />
          <button type="submit" className="btn-primary" disabled={busy || !name.trim()}>{busy ? '保存中…' : '保存称呼'}</button>
          <button type="button" className="btn-ghost" onClick={() => onSettings('personal')}>前往个人设置</button>
        </form>
      ) : (
        <p className="cic-desc">称呼已生效，现在可以直接重新提问「今天有哪些待办」。</p>
      )}
      {error && <p className="cic-error" role="alert">{error}</p>}
    </section>
  );
}

function CorrectionCard({
  name,
  targets,
  onOpenObservation,
  onOpenObservations,
}: {
  name: string;
  targets: SpeakerReviewTarget[];
  onOpenObservation: (id: string) => void;
  onOpenObservations: () => void;
}) {
  const [target, setTarget] = useState<SpeakerReviewTarget | null>(null);
  const [applied, setApplied] = useState(false);
  return (
    <section className="chat-interactive-card workspace-result" aria-label="核对发言归属">
      <header className="cic-header">
        <div className="cic-title-wrap">
          <span className="cic-icon" data-tone={applied ? 'ok' : 'info'}><UserCheck size={15} strokeWidth={1.85} aria-hidden="true" /></span>
          <h3>核对发言归属</h3>
        </div>
        <span className="cic-pill" data-tone={applied ? 'ok' : 'info'}>{applied ? '已确认' : name}</span>
      </header>
      <p className="cic-desc">{applied ? '已确认本段发言人。' : `拟改为 ${name}。请先核对原话和片段。`}</p>
      {!targets.length && (
        <div className="cic-actions">
          <button type="button" className="btn-secondary" onClick={onOpenObservations}>查看原话记录</button>
        </div>
      )}
      {targets.map(item => (
        <div className="workspace-correction" key={item.segment}>
          <p>{item.label}</p>
          <div className="cic-actions">
            <button type="button" className="btn-secondary" onClick={() => onOpenObservation(item.episode)}>打开原话</button>
            <button type="button" className="btn-primary" disabled={applied} onClick={() => setTarget(item)}>核对此片段</button>
          </div>
        </div>
      ))}
      {target && (
        <SpeakerReview
          context="observation"
          recordId={target.episode}
          version={target.version}
          segmentKey={target.segment}
          label={target.label}
          initialName={name}
          onClose={() => setTarget(null)}
          onApplied={() => {
            setTarget(null);
            setApplied(true);
          }}
        />
      )}
    </section>
  );
}

export function WorkspaceResultCard({
  view,
  active,
  onTask,
  onSettings,
  onOpenReport,
  onOpenObservation,
  onOpenObservations,
  onUpdateView,
}: Props) {
  switch (view.kind) {
    case 'work_report':
      return <ReportReceipt report={view.report} onOpenReport={onOpenReport} />;
    case 'capture_control':
      return <CaptureReceipt snapshot={view.control} active={active} onSettings={onSettings} />;
    case 'work_queue': {
      const tasks = view.tasks.filter(task => task.state !== 'completed' && task.state !== 'cancelled');
      const candidates = view.candidates ?? [];
      return (
        <section className="chat-interactive-card workspace-result" data-tone="ok" aria-label="当前待办">
          <header className="cic-header">
            <div className="cic-title-wrap">
              <span className="cic-icon" data-tone="ok"><CheckCircle2 size={15} strokeWidth={1.85} aria-hidden="true" /></span>
              <h3>当前待办</h3>
            </div>
            <span className="cic-pill" data-tone="ok">{tasks.length + candidates.length} 项</span>
          </header>
          {tasks.length > 0 && (
            <div className="cic-rows">
              {tasks.map(task => (
                <div key={task.id} className="cic-row">
                  <button type="button" className="cic-item-link" onClick={() => onTask(task.id)}>{task.title}</button>
                  <span className="cic-row-val">{task.due_display}</span>
                </div>
              ))}
            </div>
          )}
          {candidates.length > 0 && (
            <div className="cic-rows">
              {candidates.map(cand => (
                <div key={cand.id} className="cic-row">
                  <button type="button" className="cic-item-link" onClick={() => onTask(cand.id)}>【待核对】{cand.title}</button>
                  <span className="cic-row-val">{cand.due_original || cand.source_label}</span>
                </div>
              ))}
            </div>
          )}
          {!tasks.length && !candidates.length && (
            <p className="cic-desc">{view.next_task || view.next_candidate ? '当前批次没有未完成待办。' : '目前没有可读取的未完成待办。'}</p>
          )}
        </section>
      );
    }
    case 'workspace_route':
      switch (view.route.kind) {
        case 'audio_capture_settings':
          return (
            <section className="chat-interactive-card workspace-result">
              <header className="cic-header">
                <div className="cic-title-wrap">
                  <span className="cic-icon" data-tone="info"><Mic size={15} strokeWidth={1.85} aria-hidden="true" /></span>
                  <h3>核对要暂停的音频来源</h3>
                </div>
              </header>
              <p className="cic-desc">选择需要暂停的音频输入设置页面。</p>
              <div className="cic-actions">
                <button type="button" className="btn-secondary" onClick={() => onSettings('microphone')}>打开电脑音频设置</button>
                <button type="button" className="btn-secondary" onClick={() => onSettings('phone')}>打开手机采集设置</button>
              </div>
            </section>
          );
        case 'report_scope':
          return (
            <ReportScopeCard
              scope={view.route}
              onOpenReport={onOpenReport}
              onGenerated={report => onUpdateView?.({ kind: 'work_report', report })}
            />
          );
        case 'speaker_review':
          return (
            <CorrectionCard
              name={view.route.name}
              targets={view.route.episodes}
              onOpenObservation={onOpenObservation}
              onOpenObservations={onOpenObservations}
            />
          );
        case 'settings': {
          const target = view.route.target;
          if (target === 'owner') return <InlineOwnerSettingsCard onSettings={onSettings} />;
          return (
            <section className="chat-interactive-card workspace-result">
              <header className="cic-header">
                <div className="cic-title-wrap">
                  <span className="cic-icon" data-tone="info"><Settings size={15} strokeWidth={1.85} aria-hidden="true" /></span>
                  <h3>{settingsLabels[target]}</h3>
                </div>
                <span className="cic-pill" data-tone="info">快捷设置</span>
              </header>
              <p className="cic-desc">打开对应设置页核对当前状态与应用范围。</p>
              <div className="cic-actions">
                <button type="button" className="btn-primary" onClick={() => onSettings(target)}>打开{settingsLabels[target]}设置</button>
              </div>
            </section>
          );
        }
        default:
          return null;
      }
  }
}
