import { CalendarClock, Loader2, Save, Sparkles } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  generateWorkBriefing,
  getBriefingSettings,
  saveBriefingSettings,
  type BriefingSettings,
  type WorkBriefing,
  type WorkBriefingKind,
} from '../../bridge';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import {
  formatBriefingScheduleBadge,
  isValidHm,
  summarizeBriefingSections,
  WEEKDAY_OPTIONS,
} from './r38ProfileBriefingHelpers';
import './backup.css';
import './r38-personal.css';

type BriefingForm = Omit<BriefingSettings, 'updated_at_ms'>;

const DEFAULT_BRIEFING: BriefingForm = {
  daily_enabled: false,
  daily_hm: '18:30',
  weekly_enabled: false,
  weekly_weekday: 1,
  weekly_hm: '09:00',
};

export function WorkBriefingsCard({
  connected,
  refreshRevision = 0,
}: {
  connected: boolean;
  refreshRevision?: number;
}) {
  const [form, setForm] = useState<BriefingForm>(DEFAULT_BRIEFING);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [generating, setGenerating] = useState<WorkBriefingKind | null>(null);
  const [latestGenerated, setLatestGenerated] = useState<WorkBriefing | null>(null);
  const [dirty, setDirty] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const dirtyRef = useRef(false);
  const opLockRef = useRef(false);
  dirtyRef.current = dirty;

  const load = useCallback(async (force = false) => {
    if (!connected) return;
    setLoading(true);
    try {
      const s = await getBriefingSettings();
      if (!alive.current) return;
      if (force || !dirtyRef.current) {
        setForm({
          daily_enabled: s.daily_enabled,
          daily_hm: s.daily_hm || '18:30',
          weekly_enabled: s.weekly_enabled,
          weekly_weekday: s.weekly_weekday || 1,
          weekly_hm: s.weekly_hm || '09:00',
        });
        setDirty(false);
      }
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
    void load(true);
    const unsub = subscribeStateChange(['data'], () => {
      if (!opLockRef.current && !dirtyRef.current) void load(false);
    });
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, load]);

  function patch(next: Partial<BriefingForm>) {
    setForm(prev => ({ ...prev, ...next }));
    setDirty(true);
    setError('');
  }

  async function handleSave() {
    if (!connected || saving || opLockRef.current) return;
    if (!isValidHm(form.daily_hm)) { setError('每日晚间简报时间格式应为 HH:MM（如 18:30）。'); return; }
    if (!isValidHm(form.weekly_hm)) { setError('每周早间周报时间格式应为 HH:MM（如 09:00）。'); return; }
    if (form.weekly_weekday < 1 || form.weekly_weekday > 7) { setError('请选择有效的周报星期。'); return; }
    opLockRef.current = true;
    setSaving(true);
    setError('');
    try {
      const saved = await saveBriefingSettings(form);
      if (!alive.current) return;
      setForm({
        daily_enabled: saved.daily_enabled,
        daily_hm: saved.daily_hm,
        weekly_enabled: saved.weekly_enabled,
        weekly_weekday: saved.weekly_weekday,
        weekly_hm: saved.weekly_hm,
      });
      setDirty(false);
      toast.success('定时工作简报计划已保存');
    } catch (e) {
      if (alive.current) {
        const msg = (e as Error).message || '保存定时工作简报设置失败。';
        setError(msg);
        toast.error(msg);
      }
    } finally {
      opLockRef.current = false;
      if (alive.current) setSaving(false);
    }
  }

  async function handleGenerate(kind: WorkBriefingKind) {
    if (!connected || generating || opLockRef.current) return;
    opLockRef.current = true;
    setGenerating(kind);
    setError('');
    try {
      const res = await generateWorkBriefing(kind);
      if (!alive.current) return;
      setLatestGenerated(res.briefing);
      const label = kind === 'weekly' ? '本周简报' : '今日简报';
      toast.success(res.created ? `已生成${label}，可在时间线顶部查看` : `${label}已存在，已刷新至时间线顶部`);
    } catch (e) {
      if (alive.current) {
        const msg = (e as Error).message || '生成工作简报失败。';
        setError(msg);
        toast.error(msg);
      }
    } finally {
      opLockRef.current = false;
      if (alive.current) setGenerating(null);
    }
  }

  const disabled = !connected || saving || loading || Boolean(generating);
  const badgeText = formatBriefingScheduleBadge({ ...form, updated_at_ms: 0 });
  return (
    <section className="memory-settings ergo-section" aria-labelledby="work-briefings-title">
      <div className="settings-card-head">
        <div>
          <h2 id="work-briefings-title" className="bkp-section-heading">
            <CalendarClock size={15} aria-hidden="true" />
            定时工作简报
          </h2>
          <p>按时汇总本机记录中的关键进展、待办事项、待确认冲突与近期截止日期，并在时间线顶部卡片呈现。</p>
        </div>
        <span className="settings-pill" data-tone={form.daily_enabled || form.weekly_enabled ? 'positive' : undefined} role="status">
          {badgeText}
        </span>
      </div>

      <div className="bkp-card">
        <div className="r38-briefing-row">
          <div>
            <strong>每日晚间简报</strong>
            <small style={{ display: 'block', color: 'var(--muted)', fontSize: 12 }}>每天在指定时间自动生成当日工作回顾</small>
          </div>
          <div className="r38-briefing-controls">
            <input
              type="time"
              className="r38-briefing-time"
              aria-label="每日晚间简报时间"
              disabled={disabled || !form.daily_enabled}
              value={form.daily_hm}
              onChange={e => patch({ daily_hm: e.target.value })}
            />
            <UiSwitch
              checked={form.daily_enabled}
              disabled={disabled}
              ariaLabel="启用每日晚间简报"
              onCheckedChange={v => patch({ daily_enabled: v })}
            />
          </div>
        </div>

        <div className="r38-briefing-row ergo-divider">
          <div>
            <strong>每周早间周报</strong>
            <small style={{ display: 'block', color: 'var(--muted)', fontSize: 12 }}>每周按计划汇总近 7 天重点进展与待办</small>
          </div>
          <div className="r38-briefing-controls">
            <select
              className="r38-briefing-select"
              aria-label="每周早间周报星期"
              disabled={disabled || !form.weekly_enabled}
              value={form.weekly_weekday}
              onChange={e => patch({ weekly_weekday: Number(e.target.value) })}
            >
              {WEEKDAY_OPTIONS.map(opt => <option key={opt.value} value={opt.value}>每{opt.label}</option>)}
            </select>
            <input
              type="time"
              className="r38-briefing-time"
              aria-label="每周早间周报时间"
              disabled={disabled || !form.weekly_enabled}
              value={form.weekly_hm}
              onChange={e => patch({ weekly_hm: e.target.value })}
            />
            <UiSwitch
              checked={form.weekly_enabled}
              disabled={disabled}
              ariaLabel="启用每周早间周报"
              onCheckedChange={v => patch({ weekly_enabled: v })}
            />
          </div>
        </div>

        {latestGenerated && (
          <div className="r38-briefing-preview" role="status">
            <strong>已就绪：{latestGenerated.title}</strong>
            <small>{latestGenerated.period_label} · {summarizeBriefingSections(latestGenerated).badgeText}</small>
          </div>
        )}

        {error && <p className="bkp-inline-err" role="alert">{error}</p>}

        <div className="r38-briefing-actions">
          <div className="r38-briefing-gen-group">
            <button type="button" className="btn-secondary bkp-action-btn" disabled={disabled} onClick={() => void handleGenerate('daily')}>
              {generating === 'daily' ? <Loader2 size={13} className="spin" aria-hidden="true" /> : <Sparkles size={13} aria-hidden="true" />}
              <span>{generating === 'daily' ? '生成中…' : '立即生成今日简报'}</span>
            </button>
            <button type="button" className="btn-secondary bkp-action-btn" disabled={disabled} onClick={() => void handleGenerate('weekly')}>
              {generating === 'weekly' ? <Loader2 size={13} className="spin" aria-hidden="true" /> : <Sparkles size={13} aria-hidden="true" />}
              <span>{generating === 'weekly' ? '生成中…' : '立即生成本周简报'}</span>
            </button>
          </div>
          <button type="button" className="btn-primary bkp-action-btn" disabled={!connected || saving || Boolean(generating)} onClick={() => void handleSave()}>
            <Save size={13} aria-hidden="true" />
            <span>{saving ? '保存中…' : dirty ? '保存简报计划' : '保存计划'}</span>
          </button>
        </div>
      </div>
    </section>
  );
}
