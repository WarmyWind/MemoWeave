import { Clock, Moon, Plus, Trash2 } from 'lucide-react';
import type { PerceptionScheduleRule, PerceptionScheduleScope } from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { isOvernight, makeLocalId, SCHEDULE_PRESETS, WEEKDAYS } from './perceptionHelpers';

const SCOPE_OPTIONS: Array<{ value: PerceptionScheduleScope; label: string }> = [
  { value: 'both', label: '音频 + 窗口' },
  { value: 'audio', label: '仅音频' },
  { value: 'screen', label: '仅窗口' },
];

export function PerceptionScheduleCard({
  enabled,
  rules,
  disabled,
  onToggleEnabled,
  onChangeRules,
}: {
  enabled: boolean;
  rules: PerceptionScheduleRule[];
  disabled: boolean;
  onToggleEnabled: (next: boolean) => void;
  onChangeRules: (next: PerceptionScheduleRule[]) => void;
}) {
  function updateRule(id: string, patch: Partial<PerceptionScheduleRule>) {
    onChangeRules(rules.map(r => (r.id === id ? { ...r, ...patch } : r)));
  }

  function toggleDay(rule: PerceptionScheduleRule, day: number) {
    const has = rule.days_of_week.includes(day);
    if (has && rule.days_of_week.length <= 1) return;
    const nextDays = has
      ? rule.days_of_week.filter(d => d !== day)
      : [...rule.days_of_week, day].sort((a, b) => a - b);
    updateRule(rule.id, { days_of_week: nextDays });
  }

  function applyPreset(presetKey: string) {
    const found = SCHEDULE_PRESETS.find(p => p.key === presetKey);
    if (!found) return;
    if (!enabled) onToggleEnabled(true);
    const exists = rules.some(
      r =>
        r.label === found.rule.label &&
        r.start_hm === found.rule.start_hm &&
        r.end_hm === found.rule.end_hm &&
        r.days_of_week.join(',') === found.rule.days_of_week.join(','),
    );
    if (exists) return;
    onChangeRules([...rules, { id: makeLocalId('sched'), ...found.rule }]);
  }

  function addBlankRule() {
    if (!enabled) onToggleEnabled(true);
    onChangeRules([
      ...rules,
      {
        id: makeLocalId('sched'),
        label: `时段 ${rules.length + 1}`,
        enabled: true,
        days_of_week: [1, 2, 3, 4, 5],
        start_hm: '09:00',
        end_hm: '18:00',
        scope: 'both',
      },
    ]);
  }

  return (
    <div id="perception-schedule-card" className="settings-group-card pcp-card">
      <div className="setting-row-block">
        <div>
          <strong className="pcp-card-title">
            <Clock size={14} aria-hidden="true" />
            按时间段主动感知
          </strong>
          <small>仅在启用的时间段内自动运行音频或窗口感知；支持跨午夜规则（如 22:00–02:00）。</small>
        </div>
        <UiSwitch
          checked={enabled}
          disabled={disabled}
          ariaLabel="按时间段主动感知"
          onCheckedChange={onToggleEnabled}
        />
      </div>

      <div className={`pcp-card-body${enabled ? '' : ' is-parent-off'}`}>
        <div className="pcp-preset-bar" role="group" aria-label="快捷时段预设">
          <span className="pcp-inline-label">快捷预设</span>
          {SCHEDULE_PRESETS.map(p => (
            <button
              key={p.key}
              type="button"
              className="pcp-chip"
              disabled={disabled}
              onClick={() => applyPreset(p.key)}
            >
              + {p.title}
            </button>
          ))}
        </div>

        {rules.length === 0 ? (
          <p className="pcp-empty">
            {enabled ? '尚未添加时段规则，请点击上方快捷预设或下方按钮添加。' : '尚未设置时段规则。开启后可按工作日或自定义时段自动启停。'}
          </p>
        ) : (
          <div className="pcp-rule-list">
            {rules.map(rule => {
              const overnight = isOvernight(rule.start_hm, rule.end_hm);
              return (
                <div key={rule.id} className={`pcp-rule-row${rule.enabled ? '' : ' is-off'}`}>
                  <div className="pcp-rule-top">
                    <UiSwitch
                      checked={rule.enabled}
                      disabled={disabled}
                      ariaLabel={`启用时段 ${rule.label || '未命名'}`}
                      onCheckedChange={v => updateRule(rule.id, { enabled: v })}
                    />
                    <input
                      type="text"
                      className="pcp-label-input"
                      aria-label="时段名称"
                      value={rule.label}
                      placeholder="时段名称（如：工作日）"
                      disabled={disabled}
                      onChange={e => updateRule(rule.id, { label: e.target.value })}
                    />
                    <UiSelect
                      ariaLabel="时段作用域"
                      className="pcp-scope-select"
                      disabled={disabled}
                      value={rule.scope}
                      onValueChange={v => updateRule(rule.id, { scope: v as PerceptionScheduleScope })}
                      options={SCOPE_OPTIONS}
                    />
                    <button
                      type="button"
                      className="btn-ghost pcp-icon-btn"
                      aria-label={`删除时段 ${rule.label || ''}`}
                      title="删除时段"
                      disabled={disabled}
                      onClick={() => onChangeRules(rules.filter(r => r.id !== rule.id))}
                    >
                      <Trash2 size={14} aria-hidden="true" />
                    </button>
                  </div>

                  <div className="pcp-rule-bottom">
                    <div className="pcp-weekdays" role="group" aria-label="适用星期">
                      {WEEKDAYS.map(w => {
                        const active = rule.days_of_week.includes(w.day);
                        return (
                          <button
                            key={w.day}
                            type="button"
                            className="pcp-day-pill"
                            disabled={disabled}
                            aria-label={w.label}
                            aria-pressed={active}
                            title={w.label}
                            onClick={() => toggleDay(rule, w.day)}
                          >
                            {w.short}
                          </button>
                        );
                      })}
                    </div>

                    <div className="pcp-time-range">
                      <input
                        type="time"
                        className="pcp-time-input"
                        aria-label="开始时间"
                        disabled={disabled}
                        value={rule.start_hm}
                        onChange={e => updateRule(rule.id, { start_hm: e.target.value })}
                      />
                      <span className="pcp-time-sep" aria-hidden="true">–</span>
                      <input
                        type="time"
                        className="pcp-time-input"
                        aria-label="结束时间"
                        disabled={disabled}
                        value={rule.end_hm}
                        onChange={e => updateRule(rule.id, { end_hm: e.target.value })}
                      />
                      {overnight && (
                        <span className="pcp-overnight-badge" title="结束时间早于或等于开始时间，将跨越午夜至次日">
                          <Moon size={10} aria-hidden="true" />跨午夜
                        </span>
                      )}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        )}

        <div className="pcp-footer-actions">
          <button
            type="button"
            className="btn-secondary pcp-add-btn"
            disabled={disabled || rules.length >= 64}
            onClick={addBlankRule}
          >
            <Plus size={13} aria-hidden="true" />添加时段
          </button>
        </div>
      </div>
    </div>
  );
}
