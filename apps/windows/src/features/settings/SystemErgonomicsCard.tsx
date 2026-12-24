import { AlertTriangle, Keyboard, Power, Save, Sparkles } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  getSystemErgonomics,
  saveSystemErgonomics,
  type SystemErgonomicsSettings,
  type WindowCloseBehavior,
} from '../../bridge';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import { useSlidingIndicator } from '../../lib/useSlidingIndicator';
import {
  DEFAULT_QUICK_SEARCH_SHORTCUT,
  DEFAULT_TOGGLE_PERCEPTION_SHORTCUT,
  validateShortcutCombo,
} from './ergonomicsHelpers';
import { ShortcutRecorderInput } from './ShortcutRecorderInput';
import './backup.css';

const CLOSE_BEHAVIOR_OPTIONS: ReadonlyArray<{
  value: WindowCloseBehavior;
  label: string;
}> = [
  { value: 'ask', label: '每次询问' },
  { value: 'minimize_to_tray', label: '最小化到托盘' },
  { value: 'exit', label: '直接退出' },
];

const DEFAULT_SETTINGS: SystemErgonomicsSettings = {
  launch_at_login: false,
  shortcuts_enabled: true,
  quick_search_shortcut: DEFAULT_QUICK_SEARCH_SHORTCUT,
  toggle_perception_shortcut: DEFAULT_TOGGLE_PERCEPTION_SHORTCUT,
  post_meeting_summary_enabled: true,
  close_behavior: 'ask',
};

export function SystemErgonomicsCard({
  connected,
  refreshRevision = 0,
}: {
  connected: boolean;
  refreshRevision?: number;
}) {
  const [form, setForm] = useState<SystemErgonomicsSettings>(DEFAULT_SETTINGS);
  const [autostartReg, setAutostartReg] = useState(false);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const lockRef = useRef(false);
  const persistedRef = useRef<SystemErgonomicsSettings>(DEFAULT_SETTINGS);

  const load = useCallback(async () => {
    if (!connected) return;
    setLoading(true);
    try {
      const snap = await getSystemErgonomics();
      if (!alive.current) return;
      const normalized: SystemErgonomicsSettings = {
        ...DEFAULT_SETTINGS,
        ...snap.settings,
        close_behavior: snap.settings.close_behavior ?? 'ask',
      };
      persistedRef.current = normalized;
      setForm(normalized);
      setAutostartReg(snap.autostart_registered);
      setWarnings(snap.shortcut_warnings ?? []);
      setDirty(false);
      setError('');
    } catch {
      // non-fatal
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) return () => { alive.current = false; };
    void load();
    const unsub = subscribeStateChange(['data'], () => {
      if (!lockRef.current) void load();
    });
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, load]);

  function patch(next: Partial<SystemErgonomicsSettings>) {
    setForm(prev => ({ ...prev, ...next }));
    setDirty(true);
    setError('');
  }

  async function handleSelectCloseBehavior(nextBehavior: WindowCloseBehavior) {
    if (!connected || saving || lockRef.current) return;
    if ((form.close_behavior ?? 'ask') === nextBehavior) return;
    const prevBehavior = form.close_behavior ?? 'ask';
    setForm(prev => ({ ...prev, close_behavior: nextBehavior }));
    setError('');
    lockRef.current = true;
    setSaving(true);
    try {
      const base = persistedRef.current;
      const snap = await saveSystemErgonomics({
        ...base,
        close_behavior: nextBehavior,
      });
      if (!alive.current) return;
      const saved: SystemErgonomicsSettings = {
        ...DEFAULT_SETTINGS,
        ...snap.settings,
        close_behavior: snap.settings.close_behavior ?? nextBehavior,
      };
      persistedRef.current = saved;
      setForm(prev => ({ ...prev, close_behavior: saved.close_behavior }));
      setAutostartReg(snap.autostart_registered);
      const label = CLOSE_BEHAVIOR_OPTIONS.find(o => o.value === nextBehavior)?.label ?? nextBehavior;
      toast.success(`关闭主窗口时已设为「${label}」`);
    } catch (e) {
      if (alive.current) {
        setForm(prev => ({ ...prev, close_behavior: prevBehavior }));
        setError((e as Error).message || '保存关闭窗口设置失败。');
      }
    } finally {
      lockRef.current = false;
      if (alive.current) setSaving(false);
    }
  }

  async function handleSave() {
    if (!connected || saving || lockRef.current) return;
    const quick = form.quick_search_shortcut.trim() || DEFAULT_QUICK_SEARCH_SHORTCUT;
    const toggle = form.toggle_perception_shortcut.trim() || DEFAULT_TOGGLE_PERCEPTION_SHORTCUT;
    if (form.shortcuts_enabled) {
      const qErr = validateShortcutCombo(quick);
      if (qErr) { setError(`快速搜索记忆：${qErr}`); return; }
      const tErr = validateShortcutCombo(toggle);
      if (tErr) { setError(`静音 / 暂停感知：${tErr}`); return; }
      if (quick.toLowerCase() === toggle.toLowerCase()) {
        setError('两个全局快捷键不能完全相同。');
        return;
      }
    }
    lockRef.current = true;
    setSaving(true);
    setError('');
    try {
      const snap = await saveSystemErgonomics({
        ...form,
        quick_search_shortcut: quick,
        toggle_perception_shortcut: toggle,
        close_behavior: form.close_behavior ?? 'ask',
      });
      if (!alive.current) return;
      const saved: SystemErgonomicsSettings = {
        ...DEFAULT_SETTINGS,
        ...snap.settings,
        close_behavior: snap.settings.close_behavior ?? 'ask',
      };
      persistedRef.current = saved;
      setForm(saved);
      setAutostartReg(snap.autostart_registered);
      setWarnings(snap.shortcut_warnings ?? []);
      setDirty(false);
      toast.success('系统自启与快捷键设置已保存');
    } catch (e) {
      if (alive.current) setError((e as Error).message || '保存系统快捷设置失败。');
    } finally {
      lockRef.current = false;
      if (alive.current) setSaving(false);
    }
  }

  const disabled = !connected || saving || loading;
  const activeCloseBehavior: WindowCloseBehavior = form.close_behavior ?? 'ask';
  const closeSegRef = useRef<HTMLDivElement>(null);
  const closeSegPillStyle = useSlidingIndicator(
    closeSegRef,
    'button.is-active',
    [activeCloseBehavior, loading],
    'x',
  );

  return (
    <section className="memory-settings ergo-section" aria-labelledby="ergo-title">
      <div className="settings-card-head">
        <div>
          <h2 id="ergo-title" className="bkp-section-heading">
            <Keyboard size={15} aria-hidden="true" />
            系统自启、关闭窗口与全局快捷键
          </h2>
          <p>配置开机自启、关闭主窗口默认行为、全局唤醒热键，以及会议结束后的轻量摘要卡片提醒。</p>
        </div>
        <span className="settings-pill" data-tone={autostartReg ? 'positive' : undefined} role="status">
          <Power size={11} aria-hidden="true" />
          {autostartReg ? '系统已注册' : '未启用'}
        </span>
      </div>

      <div className="bkp-card ergo-card">
        <div className="bkp-toggle-row">
          <div>
            <strong>开机自动启动织记</strong>
            <small>登录 Windows 时以静默托盘模式启动织记（仅写入当前用户自启项）</small>
          </div>
          <UiSwitch
            checked={form.launch_at_login}
            disabled={disabled}
            ariaLabel="开机自动启动织记"
            onCheckedChange={v => patch({ launch_at_login: v })}
          />
        </div>

        <div className="bkp-toggle-row ergo-divider ergo-close-row" data-testid="close-behavior-setting">
          <div>
            <strong>关闭主窗口时</strong>
            <small>点击右上角关闭按钮时的默认行为，也可在关闭提示窗中勾选“后续不再提示”</small>
          </div>
          <div ref={closeSegRef} className="ergo-segmented mw-sliding-host" role="radiogroup" aria-label="关闭主窗口时">
            <span className="mw-sliding-pill" style={closeSegPillStyle} aria-hidden="true" />
            {CLOSE_BEHAVIOR_OPTIONS.map(opt => {
              const selected = activeCloseBehavior === opt.value;
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  data-close-behavior={opt.value}
                  className={`ergo-seg-btn${selected ? ' is-active' : ''}`}
                  disabled={disabled}
                  onClick={() => void handleSelectCloseBehavior(opt.value)}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="bkp-toggle-row ergo-divider">
          <div>
            <strong>启用全局快捷键</strong>
            <small>在任意窗口一键唤出记忆搜索或快速静音 / 暂停本机感知采集</small>
          </div>
          <UiSwitch
            checked={form.shortcuts_enabled}
            disabled={disabled}
            ariaLabel="启用全局快捷键"
            onCheckedChange={v => patch({ shortcuts_enabled: v })}
          />
        </div>

        <div className="bkp-two-col">
          <ShortcutRecorderInput
            label="快速搜索记忆"
            ariaLabel="快速搜索记忆快捷键"
            value={form.quick_search_shortcut}
            defaultValue={DEFAULT_QUICK_SEARCH_SHORTCUT}
            disabled={disabled || !form.shortcuts_enabled}
            onChange={v => patch({ quick_search_shortcut: v })}
          />
          <ShortcutRecorderInput
            label="静音 / 暂停感知"
            ariaLabel="静音或暂停感知快捷键"
            value={form.toggle_perception_shortcut}
            defaultValue={DEFAULT_TOGGLE_PERCEPTION_SHORTCUT}
            disabled={disabled || !form.shortcuts_enabled}
            onChange={v => patch({ toggle_perception_shortcut: v })}
          />
        </div>

        {warnings.length > 0 && (
          <div className="bkp-banner is-warn" role="status">
            <div className="bkp-banner-head">
              <AlertTriangle size={14} aria-hidden="true" />
              <strong>部分快捷键未能向系统注册</strong>
            </div>
            <ul className="ergo-warn-list">
              {warnings.map((w, idx) => <li key={idx}>{w}</li>)}
            </ul>
          </div>
        )}

        <div className="bkp-toggle-row ergo-divider">
          <div>
            <strong className="ergo-inline-title">
              <Sparkles size={13} aria-hidden="true" />
              会议结束后生成轻量摘要卡片
            </strong>
            <small>会议双轨收音结束后在时间线顶部生成本机零 API 会议要点卡片，方便一键复盘</small>
          </div>
          <UiSwitch
            checked={form.post_meeting_summary_enabled}
            disabled={disabled}
            ariaLabel="会议结束后生成轻量摘要卡片"
            onCheckedChange={v => patch({ post_meeting_summary_enabled: v })}
          />
        </div>

        {error && <p className="bkp-inline-err" role="alert">{error}</p>}

        <div className="ergo-actions">
          <small className="bkp-muted-line">
            {dirty ? '有未保存的更改' : '支持 Alt / Ctrl / Shift / Win + 字母、数字、F1-F12 或 Space'}
          </small>
          <button
            type="button"
            className="btn-primary bkp-action-btn"
            disabled={!connected || saving}
            onClick={() => void handleSave()}
          >
            <Save size={13} aria-hidden="true" />
            <span>{saving ? '保存中…' : '保存系统设置'}</span>
          </button>
        </div>
      </div>
    </section>
  );
}
