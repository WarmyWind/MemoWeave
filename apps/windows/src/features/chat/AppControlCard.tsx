import { useRef, useState, type FormEvent } from 'react';
import {
  Bell,
  Check,
  CheckCircle2,
  Cpu,
  Database,
  FolderUp,
  Mic,
  Monitor,
  Palette,
  Radio,
  Search,
  Settings,
  Share2,
  ShieldAlert,
  Smartphone,
  UserCheck,
} from 'lucide-react';
import { toast } from 'sonner';
import { request } from '../../bridge';
import type { AppControlCardData, AppControlHost, StatusRowItem } from './appControlTypes';
import { harnessLabel, normalizeReasoning, reasoningLabel, SUPPORTED_EXTERNAL_BACKENDS } from '../settings/harnesses';
import { AppControlCardPhone } from './AppControlCardPhone';

function domainIcon(domain: string) {
  switch (domain) {
    case 'appearance': return <Palette size={15} strokeWidth={1.85} aria-hidden="true" />;
    case 'profile': return <UserCheck size={15} strokeWidth={1.85} aria-hidden="true" />;
    case 'memory': return <Database size={15} strokeWidth={1.85} aria-hidden="true" />;
    case 'capture': return <Radio size={15} strokeWidth={1.85} aria-hidden="true" />;
    case 'phone': return <Smartphone size={15} strokeWidth={1.85} aria-hidden="true" />;
    case 'model': return <Cpu size={15} strokeWidth={1.85} aria-hidden="true" />;
    case 'safety': return <ShieldAlert size={15} strokeWidth={1.85} aria-hidden="true" />;
    default: return <Settings size={15} strokeWidth={1.85} aria-hidden="true" />;
  }
}

function offlineKindLabel(kind: string): string {
  switch ((kind || '').toLowerCase()) {
    case 'project': return '项目';
    case 'person': return '人物';
    case 'org': return '组织';
    case 'decision': return '决策';
    case 'milestone': return '里程碑';
    case 'document': return '文档';
    case 'source': return '资料';
    case 'collection': return '资料集';
    case 'watched_folder':
    case 'folder': return '监控目录';
    case 'workstream': return '工作脉络';
    case 'event': return '事件';
    case 'task': return '待办';
    case 'note': return '笔记';
    case 'topic': return '主题';
    default: return '知识节点';
  }
}

export function sanitizeCaptureRowLabel(label: string): string {
  return label.replace(/\s*[（(](?:VAD|OCR)[）)]/gi, '').trim();
}

export function classifyCaptureAudioSources<T extends { input?: string; label: string; default?: boolean }>(
  devices: readonly T[],
): {
  micDevices: T[];
  systemAudioDevices: T[];
  appLoopbackDevices: T[];
  defaultMic: T | null;
} {
  const isProcessLoopback = (m: T) =>
    /\.exe\s*\((?:PID\s*)?\d+\)|应用及子进程/i.test(m.label);
  const isSpeakerLoopbackLabel = (m: T) =>
    /全部电脑声音|扬声器|loopback|系统音频|输出设备/i.test(m.label);

  const micDevices: T[] = [];
  const systemAudioDevices: T[] = [];
  const appLoopbackDevices: T[] = [];

  for (const m of devices) {
    if (isProcessLoopback(m)) {
      appLoopbackDevices.push(m);
    } else if (isSpeakerLoopbackLabel(m) || (m.input && m.input !== 'microphone')) {
      systemAudioDevices.push(m);
    } else if (m.input === 'microphone' || /麦克风|mic/i.test(m.label)) {
      micDevices.push(m);
    } else {
      systemAudioDevices.push(m);
    }
  }

  const defaultMic =
    micDevices.find(m => m.default) ??
    micDevices[0] ??
    devices.find(m => m.default) ??
    devices[0] ??
    null;

  return { micDevices, systemAudioDevices, appLoopbackDevices, defaultMic };
}

export function AppControlCard({
  card,
  host,
  onUpdateCard,
}: {
  card: AppControlCardData;
  host: AppControlHost;
  onUpdateCard?: (next: AppControlCardData) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [nickname, setNickname] = useState('');
  const pickingImportRef = useRef(false);

  if (card.card === 'phone_qr') {
    return <AppControlCardPhone card={card} host={host} onUpdateCard={onUpdateCard} />;
  }

  if (card.card === 'receipt') {
    return (
      <section className="chat-interactive-card" data-domain={card.domain} data-tone={card.tone} aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone={card.tone}>{domainIcon(card.domain)}</span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.tone}>{card.statusLabel}</span>
        </header>
        <p className="cic-desc">{card.summary}</p>
        {!!card.rows?.length && (
          <div className="cic-rows">
            {card.rows.map((r, i) => (
              <div key={i} className="cic-row">
                <span className="cic-row-label">
                  <span className="cic-dot" data-tone={r.tone || 'neutral'} aria-hidden="true" />
                  {r.label}
                </span>
                <span className="cic-row-val" data-tone={r.tone || 'neutral'}>{r.value}</span>
                {r.actionLabel && r.settingsTarget && (
                  <button type="button" className="cic-row-link" onClick={() => host.onSettings(r.settingsTarget!)}>{r.actionLabel}</button>
                )}
              </div>
            ))}
          </div>
        )}
        {!!card.steps?.length && (
          <ol className="cic-steps">
            {card.steps.map((s, i) => <li key={i}>{s}</li>)}
          </ol>
        )}
        {(card.ctaLabel && (card.ctaSettingsTarget || card.ctaNavigate)) && (
          <div className="cic-actions">
            <button
              type="button"
              className="btn-secondary"
              onClick={() => {
                if (card.ctaSettingsTarget) host.onSettings(card.ctaSettingsTarget);
                else if (card.ctaNavigate) host.onNavigate(card.ctaNavigate);
              }}
            >
              {card.ctaLabel}
            </button>
          </div>
        )}
      </section>
    );
  }

  if (card.card === 'confirm_toggle') {
    async function confirmAction() {
      if (busy || card.card !== 'confirm_toggle' || card.applied) return;
      setBusy(true);
      setError('');
      try {
        let appliedText = '已生效';
        if (card.actionKind === 'memory_enable' || card.actionKind === 'memory_disable') {
          const enabled = card.actionKind === 'memory_enable';
          const mem = await request({ kind: 'get_memory_settings' });
          if (mem.kind !== 'memory_settings') throw Error('未能读取当前记忆策略。');
          await request({ kind: 'set_memory_settings', enabled, expected_policy: mem.settings.policy_revision });
          appliedText = enabled ? '本机工作记忆已开启并生效' : '本机工作记忆已关闭';
        } else if (card.actionKind === 'vad_enable' || card.actionKind === 'vad_disable') {
          const enabled = card.actionKind === 'vad_enable';
          const mem = await request({ kind: 'get_memory_settings' });
          let policy = mem.kind === 'memory_settings' ? mem.settings.policy_revision : 1;
          if (enabled && mem.kind === 'memory_settings' && !mem.settings.enabled) {
            const turnedOn = await request({ kind: 'set_memory_settings', enabled: true, expected_policy: policy });
            if (turnedOn.kind === 'memory_settings') policy = turnedOn.settings.policy_revision;
          }
          await request({ kind: 'set_proactive_audio', enabled, preferred_label: null, expected_policy: policy });
          appliedText = enabled ? '主动感知（智能人声收音）已开启并进入监听' : '主动感知（智能人声收音）已关闭';
        } else if (card.actionKind === 'external_memory_enable' || card.actionKind === 'external_memory_disable') {
          const enabled = card.actionKind === 'external_memory_enable';
          if (enabled) {
            const mem = await request({ kind: 'get_memory_settings' });
            if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
              await request({ kind: 'set_memory_settings', enabled: true, expected_policy: mem.settings.policy_revision });
            }
          }
          const ag = await request({ kind: 'get_agent_settings' });
          if (ag.kind !== 'agent_settings') throw Error('未能读取外部代理设置。');
          await request({ kind: 'set_agent_background', enabled, expected_policy: ag.settings.policy_revision });
          host.onAgentSwitched();
          appliedText = enabled ? '已允许外部代理读取本机记忆与导入资料' : '已关闭外部代理读取本机记忆';
        } else if (card.actionKind === 'reminders_enable' || card.actionKind === 'reminders_disable') {
          const enabled = card.actionKind === 'reminders_enable';
          const cur = await request({ kind: 'get_system_reminders', list: false });
          const rev = cur.kind === 'system_reminders' ? cur.status.revision : 0;
          await request({ kind: 'set_system_reminders', enabled, expected_revision: rev });
          appliedText = enabled ? '到期与系统提醒已开启' : '到期与系统提醒已关闭';
        }
        await host.onRefreshStatus();
        toast.success(appliedText);
        onUpdateCard?.({ ...card, applied: true, appliedText });
      } catch (e) {
        setError((e as Error).message);
      } finally {
        setBusy(false);
      }
    }

    return (
      <section className="chat-interactive-card" data-tone={card.applied ? 'ok' : 'info'} aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone={card.applied ? 'ok' : 'info'}>
              {card.applied ? <CheckCircle2 size={15} strokeWidth={1.85} aria-hidden="true" /> : <Settings size={15} strokeWidth={1.85} aria-hidden="true" />}
            </span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.applied ? 'ok' : 'warn'}>{card.applied ? '已生效' : card.currentState}</span>
        </header>
        <p className="cic-desc">{card.applied ? card.appliedText : card.description}</p>
        {!card.applied && (
          <div className="cic-actions">
            <button type="button" className="btn-primary" disabled={busy} onClick={() => void confirmAction()}>
              <Check size={13} strokeWidth={2} aria-hidden="true" />
              <span>{busy ? '正在应用…' : card.confirmLabel}</span>
            </button>
          </div>
        )}
        {error && <p className="cic-error" role="alert">{error}</p>}
      </section>
    );
  }

  if (card.card === 'owner_for_todos') {
    async function saveAndLoadTodos(e: FormEvent) {
      e.preventDefault();
      const cleaned = nickname.trim();
      if (!cleaned || busy || card.card !== 'owner_for_todos') return;
      setBusy(true);
      setError('');
      try {
        const cur = await request({ kind: 'get_owner_profile' });
        if (cur.kind !== 'owner_profile') throw Error('未能读取当前称呼配置。');
        await request({
          kind: 'set_owner_profile',
          display_name: cleaned,
          expected_revision: cur.profile.revision,
          expected_policy: cur.profile.policy_revision,
        });
        await host.onRefreshStatus();
        const q = await request({ kind: 'get_work_queue', task_after: null, candidate_after: null });
        toast.success(`已保存称呼「${cleaned}」`);
        if (q.kind === 'work_queue') {
          onUpdateCard?.({
            card: 'todos_list',
            title: '今日待办与交办线索',
            ownerName: cleaned,
            tasks: q.tasks
              .filter(t => t.state !== 'completed' && t.state !== 'cancelled')
              .map(t => ({ id: t.id, title: t.title, due: t.due_display, state: t.state })),
            candidates: (q.candidates ?? []).map(c => ({
              id: c.id,
              title: c.title,
              due: c.due_original,
              source: c.source_label,
            })),
          });
        } else {
          onUpdateCard?.({ ...card, savedName: cleaned });
        }
      } catch (err) {
        setError((err as Error).message);
      } finally {
        setBusy(false);
      }
    }

    return (
      <section className="chat-interactive-card" data-tone="info" aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone="info"><UserCheck size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.savedName ? 'ok' : 'warn'}>{card.savedName ? `已设为 ${card.savedName}` : '待设置称呼'}</span>
        </header>
        <p className="cic-desc">{card.description}</p>
        {!card.savedName && (
          <form className="cic-inline-form" onSubmit={e => void saveAndLoadTodos(e)}>
            <input
              type="text"
              value={nickname}
              onChange={e => setNickname(e.target.value)}
              placeholder="输入你的称呼，例如：陈星河"
              maxLength={32}
              disabled={busy}
              aria-label="你的称呼"
            />
            <button type="submit" className="btn-primary" disabled={busy || !nickname.trim()}>
              {busy ? '保存并加载待办…' : '保存称呼并查看待办'}
            </button>
          </form>
        )}
        {error && <p className="cic-error" role="alert">{error}</p>}
      </section>
    );
  }

  if (card.card === 'todos_list') {
    const total = card.tasks.length + card.candidates.length;
    return (
      <section className="chat-interactive-card" data-tone="ok" aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone="ok"><CheckCircle2 size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone="ok">{card.ownerName ? `${card.ownerName} · ` : ''}{total} 项</span>
        </header>
        {total === 0 ? (
          <p className="cic-desc">当前暂无未完成待办或待确认的交办线索。开启主动感知或导入会议纪要后，织记会自动提取交办给你的事项。</p>
        ) : (
          <div className="cic-rows">
            {card.tasks.map(t => (
              <div key={t.id} className="cic-row">
                <button type="button" className="cic-item-link" onClick={() => host.onOpenTask(t.id)}>{t.title}</button>
                <span className="cic-row-val">{t.due || '待定'}</span>
              </div>
            ))}
            {card.candidates.map(c => (
              <div key={c.id} className="cic-row">
                <button type="button" className="cic-item-link" onClick={() => host.onOpenTask(c.id)}>【待核对】{c.title}</button>
                <span className="cic-row-val">{c.due || c.source || '候选交办'}</span>
              </div>
            ))}
          </div>
        )}
      </section>
    );
  }

  if (card.card === 'notifications') {
    async function markReadAll() {
      if (busy || card.card !== 'notifications') return;
      setBusy(true);
      try {
        const [nRes, rRes] = await Promise.all([
          request({ kind: 'get_notifications' }).catch(() => null),
          request({ kind: 'get_system_reminders', list: true }).catch(() => null),
        ]);
        if (nRes?.kind === 'notifications') {
          for (const item of nRes.snapshot.items.filter(i => !i.read)) {
            await request({ kind: 'acknowledge_notification', id: item.id, dismiss: false }).catch(() => {});
          }
        }
        if (rRes?.kind === 'system_reminders') {
          for (const item of rRes.items.filter(i => !i.read)) {
            await request({ kind: 'dismiss_system_reminder', token: item.token }).catch(() => {});
          }
        }
        await host.onRefreshStatus();
        toast.success('未读通知已全部标为已读');
        onUpdateCard?.({ ...card, unreadCount: 0, items: [], markedRead: true });
      } finally {
        setBusy(false);
      }
    }

    return (
      <section className="chat-interactive-card" data-tone={card.unreadCount > 0 ? 'warn' : 'ok'} aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone={card.unreadCount > 0 ? 'warn' : 'ok'}><Bell size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.unreadCount > 0 ? 'warn' : 'ok'}>
            {card.markedRead ? '已全部已读' : `${card.unreadCount} 条未读`}
          </span>
        </header>
        <p className="cic-desc">到期与系统提醒：{card.remindersEnabled ? '已开启' : '未开启'}。{card.unreadCount === 0 ? '当前没有未读通知。' : `共有 ${card.unreadCount} 条未读通知或提醒。`}</p>
        {card.unreadCount > 0 && !card.markedRead && (
          <div className="cic-actions">
            <button type="button" className="btn-primary" disabled={busy} onClick={() => void markReadAll()}>
              {busy ? '处理中…' : '全部标为已读'}
            </button>
          </div>
        )}
      </section>
    );
  }

  if (card.card === 'capture_overview') {
    const { micDevices, systemAudioDevices, appLoopbackDevices, defaultMic } =
      classifyCaptureAudioSources(card.microphones);

    return (
      <section className="chat-interactive-card" data-tone={card.globalStopped ? 'warn' : card.proactiveEnabled ? 'ok' : 'info'} aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone={card.globalStopped ? 'warn' : card.proactiveEnabled ? 'ok' : 'info'}><Mic size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.globalStopped ? 'warn' : card.proactiveEnabled ? 'ok' : 'neutral'}>
            {card.globalStopped ? '已急停' : card.proactiveEnabled ? '主动感知监听中' : '待机'}
          </span>
        </header>
        <div className="cic-rows">
          {card.rows.map((r, i) => (
            <div key={i} className="cic-row">
              <span className="cic-row-label">
                <span className="cic-dot" data-tone={r.tone || 'neutral'} aria-hidden="true" />
                {sanitizeCaptureRowLabel(r.label)}
              </span>
              <span className="cic-row-val" data-tone={r.tone || 'neutral'}>{r.value}</span>
              {r.actionLabel && r.settingsTarget && (
                <button type="button" className="cic-row-link" onClick={() => host.onSettings(r.settingsTarget!)}>{r.actionLabel}</button>
              )}
            </div>
          ))}
          {defaultMic && (
            <div className="cic-row">
              <span className="cic-row-label">
                <span className="cic-dot" data-tone="ok" aria-hidden="true" />
                默认麦克风
              </span>
              <span className="cic-row-val" data-tone="neutral">{defaultMic.label}</span>
            </div>
          )}
        </div>
        {card.microphones.length > 1 && (
          <details className="cic-audio-disclosure" data-testid="capture-audio-sources-disclosure">
            <summary>查看全部 {card.microphones.length} 个可用音频源</summary>
            <div className="cic-audio-groups">
              {micDevices.length > 0 && (
                <div className="cic-sub-block">
                  <span className="cic-sub-label">麦克风 ({micDevices.length})</span>
                  <div className="cic-chip-list">
                    {micDevices.map(m => (
                      <span key={m.id} className="cic-tag">{m.label}{m.default ? '（默认）' : ''}</span>
                    ))}
                  </div>
                </div>
              )}
              {systemAudioDevices.length > 0 && (
                <div className="cic-sub-block">
                  <span className="cic-sub-label">系统音频 ({systemAudioDevices.length})</span>
                  <div className="cic-chip-list">
                    {systemAudioDevices.map(m => (
                      <span key={m.id} className="cic-tag">{m.label}{m.default ? '（默认）' : ''}</span>
                    ))}
                  </div>
                </div>
              )}
              {appLoopbackDevices.length > 0 && (
                <details className="cic-audio-sub-disclosure">
                  <summary>应用音频进程 ({appLoopbackDevices.length})</summary>
                  <div className="cic-chip-list" style={{ marginTop: 6 }}>
                    {appLoopbackDevices.map(m => (
                      <span key={m.id} className="cic-tag">{m.label}</span>
                    ))}
                  </div>
                </details>
              )}
            </div>
          </details>
        )}
      </section>
    );
  }

  if (card.card === 'window_picker') {
    async function startWin(id: string, label: string) {
      if (busy || card.card !== 'window_picker') return;
      setBusy(true);
      setError('');
      try {
        const mem = await request({ kind: 'get_memory_settings' });
        let policy = mem.kind === 'memory_settings' ? mem.settings.policy_revision : 1;
        if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
          const on = await request({ kind: 'set_memory_settings', enabled: true, expected_policy: policy });
          if (on.kind === 'memory_settings') policy = on.settings.policy_revision;
        }
        await request({ kind: 'start_screen_window', selection: id, expected_policy: policy });
        await host.onRefreshStatus();
        toast.success(`已开启窗口感知：${label}`);
        onUpdateCard?.({ ...card, activeLabel: label, startedLabel: label });
      } catch (e) {
        setError((e as Error).message);
      } finally {
        setBusy(false);
      }
    }

    return (
      <section className="chat-interactive-card" data-tone={card.startedLabel ? 'ok' : 'info'} aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone={card.startedLabel ? 'ok' : 'info'}><Monitor size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.activeLabel ? 'ok' : 'neutral'}>{card.activeLabel ? `感知中 · ${card.activeLabel}` : `${card.windows.length} 个窗口`}</span>
        </header>
        {card.windows.length === 0 ? (
          <p className="cic-desc">当前未检测到其他可采集的桌面窗口，请先打开目标应用窗口后再试。</p>
        ) : (
          <div className="cic-rows">
            {card.windows.slice(0, 8).map(w => (
              <div key={w.id} className="cic-row">
                <span className="cic-row-label">{w.label}</span>
                <button type="button" className="cic-row-link" disabled={busy || card.activeLabel === w.label} onClick={() => void startWin(w.id, w.label)}>
                  {card.activeLabel === w.label ? '正在感知' : '开启感知'}
                </button>
              </div>
            ))}
          </div>
        )}
        {error && <p className="cic-error" role="alert">{error}</p>}
      </section>
    );
  }

  if (card.card === 'import_picker') {
    async function triggerImport(folder: boolean) {
      if (pickingImportRef.current || busy || card.card !== 'import_picker') return;
      pickingImportRef.current = true;
      setBusy(true);
      setError('');
      try {
        const mem = await request({ kind: 'get_memory_settings' });
        let policy = mem.kind === 'memory_settings' ? mem.settings.policy_revision : 1;
        if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
          const on = await request({ kind: 'set_memory_settings', enabled: true, expected_policy: policy });
          if (on.kind === 'memory_settings') policy = on.settings.policy_revision;
        }
        if (!folder) {
          const sel = await request({ kind: 'choose_import_file' });
          if (sel.kind === 'import_file_selected' && sel.selection) {
            await request({ kind: 'adopt_import_file', id: sel.selection.id, purpose: 'background', expected_policy: policy });
            await host.onRefreshStatus();
            toast.success(`已导入 ${sel.selection.name}`);
            onUpdateCard?.({ ...card, memoryEnabled: true, importedNames: [...(card.importedNames ?? []), sel.selection.name] });
          }
        } else {
          const batch = await request({ kind: 'choose_import_batch', folder: true });
          if (batch.kind === 'import_batch_selected' && batch.selection) {
            await request({ kind: 'adopt_import_batch', batch: batch.selection.id, purpose: 'background', expected_policy: policy });
            await host.onRefreshStatus();
            const label = `${batch.selection.files.length} 份文件`;
            toast.success(`已导入文件夹（${label}）`);
            onUpdateCard?.({ ...card, memoryEnabled: true, importedNames: [...(card.importedNames ?? []), label] });
          }
        }
      } catch (e) {
        setError((e as Error).message);
      } finally {
        pickingImportRef.current = false;
        setBusy(false);
      }
    }

    return (
      <section className="chat-interactive-card" data-tone="info" aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone="info"><FolderUp size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.importedNames?.length ? 'ok' : 'info'}>
            {card.importedNames?.length ? `已导入 ${card.importedNames.length} 批` : '支持 MD/DOCX/PDF/CSV/TXT'}
          </span>
        </header>
        <p className="cic-desc">选择本机文档或整个项目文件夹导入工作记忆，导入后即可在对话、时间线与知识图谱中离线检索并引用。</p>
        <div className="cic-actions">
          <button type="button" className="btn-primary" disabled={busy} onClick={() => void triggerImport(false)}>选择单个文件导入</button>
          <button type="button" className="btn-secondary" disabled={busy} onClick={() => void triggerImport(true)}>选择文件夹批量导入</button>
          <button type="button" className="btn-ghost" onClick={() => host.onSettings('import')}>前往记忆与资料</button>
        </div>
        {error && <p className="cic-error" role="alert">{error}</p>}
      </section>
    );
  }

  if (card.card === 'model_overview') {
    async function rescanFromCard() {
      if (busy || card.card !== 'model_overview') return;
      setBusy(true);
      setError('');
      try {
        const scanned = await request({ kind: 'scan_external_agents' });
        const [sel, llm, bi] = await Promise.all([
          request({ kind: 'get_agent_selection' }).catch(() => null),
          request({ kind: 'get_llm_settings' }).catch(() => null),
          request({ kind: 'get_builtin_agent_status' }).catch(() => null),
        ]);
        const nextAgents = scanned.kind === 'external_agents' ? (scanned.snapshot?.agents ?? []) : card.agents;
        const llmChoice = llm?.kind === 'llm_settings' ? llm.settings.choice : null;
        const biReady = bi?.kind === 'builtin_agent_status' ? bi.ready : false;
        const nextReady = sel?.kind === 'agent_selection' ? sel.ready : card.ready;
        const activeChoice = sel?.kind === 'agent_selection' ? sel.selection.choice : null;
        const activeBackend = activeChoice?.backend ?? 'builtin_pi';
        const activeReasoning = activeChoice && activeChoice.backend !== 'builtin_pi'
          ? normalizeReasoning(activeChoice.binding.reasoning)
          : '';
        const nextActiveLabel = activeChoice && activeChoice.backend !== 'builtin_pi'
          ? `${harnessLabel(activeChoice.backend)} · ${activeChoice.binding.model}${activeReasoning ? ` · ${activeReasoning}` : ''}`
          : card.activeLabel;
        const nextRows: StatusRowItem[] = [
          {
            label: '当前会话代理',
            value: nextReady ? `${nextActiveLabel}（已就绪）` : `${nextActiveLabel}（待配置或启用）`,
            tone: nextReady ? 'ok' : 'warn',
          },
          ...(activeReasoning ? [{ label: '思考深度', value: reasoningLabel(activeReasoning), tone: 'ok' as const }] : []),
          {
            label: '内置对话模型',
            value: llmChoice ? `${llmChoice.endpoint} · ${llmChoice.model}` : '未配置（可连接本机或外部 API）',
            tone: llmChoice && biReady ? 'ok' : 'warn',
            actionLabel: llmChoice ? '管理' : '去配置',
            settingsTarget: 'model',
          },
          ...SUPPORTED_EXTERNAL_BACKENDS.map(hid => {
            const hit = nextAgents.find(a => a.id === hid);
            const name = harnessLabel(hid);
            return {
              label: `${name}${hit?.version ? ` v${hit.version}` : ''}`,
              value: hit
                ? hit.readonly_query
                  ? `${hit.provider || ''} / ${hit.model || '可用'}${activeBackend === hid ? '（当前生效）' : '（已检测到）'}`.replace(/^\s*\/\s*/, '')
                  : hit.installed
                    ? `已安装 · 需核对 (${hit.code})`
                    : '未检测到安装'
                : '未检测到安装',
              tone: (hit?.readonly_query ? 'ok' : hit?.installed ? 'warn' : 'neutral') as 'ok' | 'warn' | 'neutral',
            };
          }),
        ];
        toast.success('本机外部代理扫描完成');
        onUpdateCard?.({
          ...card,
          activeLabel: nextActiveLabel,
          ready: nextReady,
          agents: nextAgents,
          rows: nextRows,
        });
      } catch (e) {
        setError((e as Error).message || '扫描外部代理失败');
      } finally {
        setBusy(false);
      }
    }

    const displayRows: StatusRowItem[] = card.rows?.length
      ? card.rows
      : [
          {
            label: '当前会话代理',
            value: card.ready ? `${card.activeLabel}（已就绪）` : `${card.activeLabel}（待配置或启用）`,
            tone: (card.ready ? 'ok' : 'warn') as 'ok' | 'warn',
          },
          ...SUPPORTED_EXTERNAL_BACKENDS.map(hid => {
            const a = card.agents.find(x => x.id === hid);
            const name = harnessLabel(hid);
            return {
              label: `${name}${a?.version ? ` v${a.version}` : ''}`,
              value: a
                ? a.readonly_query
                  ? `${a.provider || ''} / ${a.model || '可用'}`
                  : a.installed
                    ? `需核对 (${a.code})`
                    : '未安装'
                : '尚未扫描（点击下方一键检测）',
              tone: (a?.readonly_query ? 'ok' : a?.installed ? 'warn' : 'neutral') as 'ok' | 'warn' | 'neutral',
            };
          }),
        ];

    return (
      <section className="chat-interactive-card" data-tone={card.ready ? 'ok' : 'warn'} aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone={card.ready ? 'ok' : 'warn'}><Cpu size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={card.ready ? 'ok' : 'warn'}>{card.activeLabel}</span>
        </header>
        {card.summary && <p className="cic-desc">{card.summary}</p>}
        <div className="cic-rows">
          {displayRows.map((r, i) => (
            <div key={i} className="cic-row">
              <span className="cic-row-label">
                <span className="cic-dot" data-tone={r.tone || 'neutral'} aria-hidden="true" />
                {r.label}
              </span>
              <span className="cic-row-val" data-tone={r.tone || 'neutral'}>{r.value}</span>
              {r.actionLabel && r.settingsTarget && (
                <button type="button" className="cic-row-link" onClick={() => host.onSettings(r.settingsTarget!)}>{r.actionLabel}</button>
              )}
            </div>
          ))}
        </div>
        <div className="cic-actions">
          <button type="button" className="btn-primary" disabled={busy} onClick={() => void rescanFromCard()}>
            {busy ? '正在扫描…' : '重新扫描外部代理'}
          </button>
          <button type="button" className="btn-secondary" onClick={() => host.onSettings('model')}>前往模型与对话设置</button>
        </div>
        {error && <p className="cic-error" role="alert">{error}</p>}
      </section>
    );
  }

  if (card.card === 'memory_search') {
    const r = card.results;
    const hitCount = r.evidence.length + r.events.length + r.tasks.length;
    return (
      <section className="chat-interactive-card" data-tone={hitCount > 0 ? 'ok' : 'neutral'} aria-label={card.title}>
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone={hitCount > 0 ? 'ok' : 'info'}><Search size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone={hitCount > 0 ? 'ok' : 'neutral'}>{hitCount} 条命中 · {r.elapsed_ms}ms</span>
        </header>
        {hitCount === 0 ? (
          <p className="cic-desc">在本机工作记忆中未检索到与「{card.query}」直接匹配的片段，可尝试换个关键词或先导入相关文档。</p>
        ) : (
          <div className="cic-search-hits">
            {r.evidence.slice(0, 6).map((ev, idx) => (
              <div key={idx} className="cic-search-hit">
                <div className="cic-search-hit-head">
                  <span className="cic-tag">S{idx + 1}</span>
                  <strong>{ev.source_label}</strong>
                </div>
                <p>{ev.exact_text}</p>
              </div>
            ))}
            {r.events.slice(0, 4).map((ev, idx) => (
              <div key={`ev-${idx}`} className="cic-search-hit">
                <div className="cic-search-hit-head">
                  <span className="cic-tag">记录</span>
                  <strong>{ev.title}</strong>
                </div>
                {ev.detail && <p>{ev.detail}</p>}
              </div>
            ))}
          </div>
        )}
      </section>
    );
  }

  if (card.card === 'offline_memory_fallback') {
    const r = card.results;
    const totalHits =
      r.evidence.length +
      r.events.length +
      r.tasks.length +
      card.graphNodes.length;
    return (
      <section
        className="chat-interactive-card"
        data-domain="memory"
        data-tone="warn"
        data-testid="offline-memory-fallback-card"
        aria-label={card.title}
      >
        <header className="cic-header">
          <div className="cic-title-wrap">
            <span className="cic-icon" data-tone="warn"><Search size={15} strokeWidth={1.85} aria-hidden="true" /></span>
            <h3>{card.title}</h3>
          </div>
          <span className="cic-pill" data-tone="warn">{totalHits} 条线索</span>
        </header>
        <div className="cic-offline-notice" role="status">
          <span>当前未连接大模型，以下为本机工作记忆的零幻觉关键词检索线索</span>
          {card.unconfiguredReason && <small>{card.unconfiguredReason}</small>}
        </div>

        {card.graphNodes.length > 0 && (
          <div className="cic-offline-group">
            <span className="cic-offline-group-title">
              <Share2 size={12} strokeWidth={1.9} aria-hidden="true" />
              <span>知识图谱节点</span>
            </span>
            <div className="cic-search-hits">
              {card.graphNodes.map(n => (
                <div key={n.id} className="cic-offline-item">
                  <div className="cic-offline-item-head">
                    <span className="cic-tag">{offlineKindLabel(n.kind)}</span>
                    <strong>{n.label}</strong>
                    {n.time_label && <span className="cic-offline-time">{n.time_label}</span>}
                    <button
                      type="button"
                      className="cic-row-link cic-offline-jump"
                      onClick={() => {
                        if (host.onOpenGraphNode) host.onOpenGraphNode(n.id);
                        else host.onNavigate('graph');
                      }}
                    >
                      在图谱中查看
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}

        {r.events.length > 0 && (
          <div className="cic-offline-group">
            <span className="cic-offline-group-title">时间线记录</span>
            <div className="cic-search-hits">
              {r.events.map(ev => (
                <div key={ev.id} className="cic-offline-item">
                  <div className="cic-offline-item-head">
                    <span className="cic-tag">记录</span>
                    <strong>{ev.title}</strong>
                    <button
                      type="button"
                      className="cic-row-link cic-offline-jump"
                      onClick={() => {
                        if (host.onOpenEvent) host.onOpenEvent(ev.id);
                        else host.onNavigate('timeline');
                      }}
                    >
                      在时间线中查看
                    </button>
                  </div>
                  {ev.detail && <p className="cic-offline-item-snippet">{ev.detail}</p>}
                </div>
              ))}
            </div>
          </div>
        )}

        {r.tasks.length > 0 && (
          <div className="cic-offline-group">
            <span className="cic-offline-group-title">待办与交办线索</span>
            <div className="cic-search-hits">
              {r.tasks.map(t => (
                <div key={t.id} className="cic-offline-item">
                  <div className="cic-offline-item-head">
                    <span className="cic-tag">待办</span>
                    <strong>{t.title}</strong>
                    {t.due_original && <span className="cic-offline-time">{t.due_original}</span>}
                    <button
                      type="button"
                      className="cic-row-link cic-offline-jump"
                      onClick={() => host.onOpenTask(t.id)}
                    >
                      在时间线中查看
                    </button>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}

        {r.evidence.length > 0 && (
          <div className="cic-offline-group">
            <span className="cic-offline-group-title">原文证据片段</span>
            <div className="cic-search-hits">
              {r.evidence.map((ev, idx) => (
                <div key={`${ev.source.stream_id}-${ev.source.sequence}-${idx}`} className="cic-offline-item">
                  <div className="cic-offline-item-head">
                    <span className="cic-tag">S{idx + 1}</span>
                    <strong>{ev.source_label}</strong>
                    {Boolean(ev.event_id) && (
                      <button
                        type="button"
                        className="cic-row-link cic-offline-jump"
                        onClick={() => {
                          if (host.onOpenEvent) host.onOpenEvent(ev.event_id!);
                          else host.onNavigate('timeline');
                        }}
                      >
                        在时间线中查看
                      </button>
                    )}
                  </div>
                  <p className="cic-offline-item-snippet">{ev.exact_text}</p>
                </div>
              ))}
            </div>
          </div>
        )}

        <div className="cic-actions">
          <button
            type="button"
            className="btn-secondary"
            onClick={() => host.onSettings('model')}
          >
            前往配置模型
          </button>
        </div>
      </section>
    );
  }

  // person_verify
  async function confirmPerson(name: string) {
    if (busy || card.card !== 'person_verify') return;
    setBusy(true);
    setError('');
    try {
      await request({ kind: 'confirm_person_candidate', name, identity: null, project_role: null });
      await host.onRefreshStatus();
      toast.success(`已确认人物「${name}」`);
      onUpdateCard?.({ ...card, confirmedName: name });
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="chat-interactive-card" data-tone={card.confirmedName ? 'ok' : 'info'} aria-label={card.title}>
      <header className="cic-header">
        <div className="cic-title-wrap">
          <span className="cic-icon" data-tone="info"><UserCheck size={15} strokeWidth={1.85} aria-hidden="true" /></span>
          <h3>{card.title}</h3>
        </div>
        <span className="cic-pill" data-tone={card.confirmedName ? 'ok' : 'info'}>{card.confirmedName ? '已确认' : `${card.matches.length} 条记录`}</span>
      </header>
      {card.matches.length === 0 ? (
        <p className="cic-desc">记忆库中暂未收录「{card.queryName}」，你可以直接在此登记确认该人物档案。</p>
      ) : (
        <div className="cic-rows">
          {card.matches.map((m, idx) => (
            <div key={idx} className="cic-row">
              <span className="cic-row-label">{m.name}{m.role ? ` · ${m.role}` : ''}</span>
              <span className="cic-row-val">{m.confirmed ? '已确认档案' : '待核对候选'}</span>
            </div>
          ))}
        </div>
      )}
      {!card.confirmedName && (
        <div className="cic-actions">
          <button type="button" className="btn-primary" disabled={busy} onClick={() => void confirmPerson(card.queryName)}>
            {busy ? '正在确认…' : `确认人物「${card.queryName}」`}
          </button>
          <button type="button" className="btn-secondary" onClick={() => host.onNavigate('graph')}>在知识图谱中查看</button>
        </div>
      )}
      {error && <p className="cic-error" role="alert">{error}</p>}
    </section>
  );
}
