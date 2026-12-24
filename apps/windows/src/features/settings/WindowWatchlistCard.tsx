import { Check, ChevronDown, ChevronRight, Monitor, Plus, RefreshCw, Shield, Trash2, X } from 'lucide-react';
import { useEffect, useState } from 'react';
import {
  listRunningWindows,
  type PerceptionWatchlistMode,
  type RunningWindowInfo,
  type WindowWatchPreset,
  type WindowWatchRule,
} from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { CsvInput } from './CsvInput';
import { BUILTIN_DENY_NOTE, makeLocalId, normalizeExe, presetMatchesRule } from './perceptionHelpers';

export interface ProjectOption {
  id: string;
  label: string;
}

const MODE_OPTIONS: Array<{ value: PerceptionWatchlistMode; label: string }> = [
  { value: 'watchlist_only', label: '仅白名单应用' },
  { value: 'all_except_denied', label: '除屏蔽外全部窗口' },
];

export function WindowWatchlistCard({
  enabled,
  mode,
  rules,
  presets,
  projects,
  deniedProcesses,
  deniedTitles,
  disabled,
  onToggleEnabled,
  onChangeMode,
  onChangeRules,
  onChangeDeniedProcesses,
  onChangeDeniedTitles,
}: {
  enabled: boolean;
  mode: PerceptionWatchlistMode;
  rules: WindowWatchRule[];
  presets: WindowWatchPreset[];
  projects: ProjectOption[];
  deniedProcesses: string[];
  deniedTitles: string[];
  disabled: boolean;
  onToggleEnabled: (next: boolean) => void;
  onChangeMode: (next: PerceptionWatchlistMode) => void;
  onChangeRules: (next: WindowWatchRule[]) => void;
  onChangeDeniedProcesses: (next: string[]) => void;
  onChangeDeniedTitles: (next: string[]) => void;
}) {
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [pickerOpen, setPickerOpen] = useState(false);
  const [pickerLoading, setPickerLoading] = useState(false);
  const [pickerError, setPickerError] = useState('');
  const [running, setRunning] = useState<RunningWindowInfo[]>([]);

  useEffect(() => {
    if (!pickerOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setPickerOpen(false);
      }
    };
    window.addEventListener('keydown', onKey, { capture: true });
    return () => window.removeEventListener('keydown', onKey, { capture: true });
  }, [pickerOpen]);

  function updateRule(id: string, patch: Partial<WindowWatchRule>) {
    onChangeRules(rules.map(r => (r.id === id ? { ...r, ...patch } : r)));
  }

  function removeRule(id: string) {
    onChangeRules(rules.filter(r => r.id !== id));
  }

  function togglePreset(preset: WindowWatchPreset) {
    const existing = rules.find(r => presetMatchesRule(preset, r));
    if (existing) {
      if (existing.enabled) {
        onChangeRules(rules.filter(r => r.id !== existing.id));
      } else {
        updateRule(existing.id, { enabled: true });
      }
      return;
    }
    if (!enabled) onToggleEnabled(true);
    const baseId = `preset-${preset.id}`;
    const id = rules.some(r => r.id === baseId) ? makeLocalId(baseId) : baseId;
    onChangeRules([
      ...rules,
      {
        id,
        label: preset.label,
        enabled: true,
        process_names: [...preset.process_names],
        title_include: [],
        title_exclude: [],
        capture_text: preset.capture_text,
        capture_images: preset.capture_images,
        auto_project_id: null,
      },
    ]);
  }

  async function openPicker() {
    setPickerOpen(true);
    setPickerLoading(true);
    setPickerError('');
    try {
      const list = await listRunningWindows();
      setRunning(list);
    } catch (e) {
      setPickerError((e as Error).message || '无法读取当前可见窗口。');
    } finally {
      setPickerLoading(false);
    }
  }

  function addRunningWindow(win: RunningWindowInfo) {
    if (win.is_denied) return;
    const exe = normalizeExe(win.process_name);
    if (!exe) return;
    if (!enabled) onToggleEnabled(true);
    const existing = rules.find(r => r.process_names.some(p => normalizeExe(p) === exe));
    if (existing) {
      updateRule(existing.id, { enabled: true });
      setExpanded(prev => ({ ...prev, [existing.id]: true }));
      return;
    }
    const baseLabel = win.process_name.replace(/\.exe$/i, '') || win.title.slice(0, 24) || '自定义应用';
    const id = makeLocalId('watch');
    onChangeRules([
      ...rules,
      {
        id,
        label: baseLabel,
        enabled: true,
        process_names: [win.process_name],
        title_include: [],
        title_exclude: [],
        capture_text: true,
        capture_images: true,
        auto_project_id: null,
      },
    ]);
    setExpanded(prev => ({ ...prev, [id]: true }));
  }

  function addCustomRule() {
    if (!enabled) onToggleEnabled(true);
    const id = makeLocalId('watch');
    onChangeRules([
      ...rules,
      {
        id,
        label: `窗口规则 ${rules.length + 1}`,
        enabled: true,
        process_names: [],
        title_include: [],
        title_exclude: [],
        capture_text: true,
        capture_images: false,
        auto_project_id: null,
      },
    ]);
    setExpanded(prev => ({ ...prev, [id]: true }));
  }

  const projectOptions = [
    { value: '', label: '不自动归入项目' },
    ...projects.map(p => ({ value: p.id, label: p.label })),
  ];

  return (
    <div id="perception-watchlist-card" data-settings-target="watchlist" tabIndex={-1} className="settings-group-card pcp-card">
      <div className="setting-row-block">
        <div>
          <strong className="pcp-card-title">
            <Monitor size={14} aria-hidden="true" />
            打开指定应用窗口时自动感知
          </strong>
          <small>前台切换到匹配的应用窗口时自动开始记录，离开后自动停止并归并。</small>
        </div>
        <UiSwitch
          checked={enabled}
          disabled={disabled}
          ariaLabel="打开指定应用窗口时自动感知"
          onCheckedChange={onToggleEnabled}
        />
      </div>

      <div className={`pcp-card-body${enabled ? '' : ' is-parent-off'}`}>
        <div className="pcp-mode-row">
          <span className="pcp-inline-label">匹配模式</span>
          <UiSelect
            ariaLabel="窗口白名单模式"
            className="pcp-mode-select"
            disabled={disabled}
            value={mode}
            onValueChange={v => onChangeMode(v as PerceptionWatchlistMode)}
            options={MODE_OPTIONS}
          />
          <button
            type="button"
            className="btn-secondary pcp-add-btn"
            disabled={disabled}
            onClick={() => void openPicker()}
          >
            <Monitor size={13} aria-hidden="true" />从当前打开的窗口选择
          </button>
          <button
            type="button"
            className="btn-secondary pcp-add-btn"
            disabled={disabled || rules.length >= 128}
            onClick={addCustomRule}
          >
            <Plus size={13} aria-hidden="true" />添加自定义规则
          </button>
        </div>

        {pickerOpen && (
          <div className="pcp-picker-panel" role="region" aria-label="从当前打开的窗口选择">
            <div className="pcp-picker-head">
              <strong>当前可见窗口</strong>
              <div className="pcp-picker-head-actions">
                <button
                  type="button"
                  className="btn-ghost pcp-icon-btn"
                  aria-label="刷新可见窗口"
                  disabled={pickerLoading}
                  onClick={() => void openPicker()}
                >
                  <RefreshCw size={13} className={pickerLoading ? 'llm-spin' : undefined} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  className="btn-ghost pcp-icon-btn"
                  aria-label="关闭窗口选择器"
                  onClick={() => setPickerOpen(false)}
                >
                  <X size={14} aria-hidden="true" />
                </button>
              </div>
            </div>
            {pickerError && <p className="pcp-picker-err" role="alert">{pickerError}</p>}
            {pickerLoading && !running.length ? (
              <p className="pcp-empty">正在读取当前可见窗口…</p>
            ) : running.length === 0 ? (
              <p className="pcp-empty">未检测到可选的可见应用窗口。</p>
            ) : (
              <div className="pcp-picker-list">
                {running.map((w, idx) => {
                  const exe = normalizeExe(w.process_name);
                  const added = !w.is_denied && rules.some(r => r.process_names.some(p => normalizeExe(p) === exe));
                  return (
                    <button
                      key={`${w.pid}-${w.process_name}-${idx}`}
                      type="button"
                      className={`pcp-picker-item${w.is_denied ? ' is-denied' : ''}`}
                      disabled={disabled || w.is_denied}
                      onClick={() => addRunningWindow(w)}
                    >
                      <span className="pcp-picker-item-main">
                        <strong>{w.process_name || '未知进程'}</strong>
                        <small>{w.title || '（无标题）'}</small>
                      </span>
                      {w.is_denied ? (
                        <span className="settings-pill" data-tone="warning">已屏蔽隐私窗口</span>
                      ) : added ? (
                        <span className="settings-pill" data-tone="positive">已添加</span>
                      ) : (
                        <span className="pcp-picker-add">+ 添加</span>
                      )}
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {presets.length > 0 && (
          <div className="pcp-preset-section">
            <span className="pcp-inline-label">常用应用一键添加</span>
            <div className="pcp-preset-chips" role="group" aria-label="内置应用预设">
              {presets.map(preset => {
                const active = rules.some(r => r.enabled && presetMatchesRule(preset, r));
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className="pcp-chip"
                    disabled={disabled}
                    aria-pressed={active}
                    title={`${preset.category} · ${preset.process_names.join(', ')}`}
                    onClick={() => togglePreset(preset)}
                  >
                    {active && <Check size={11} strokeWidth={2.4} aria-hidden="true" />}
                    {preset.label}
                  </button>
                );
              })}
            </div>
          </div>
        )}

        {rules.length === 0 ? (
          <p className="pcp-empty">
            {mode === 'all_except_denied'
              ? '当前为「除屏蔽外全部窗口」模式，所有非敏感应用窗口均会自动感知；也可添加规则单独配置识图或归入项目。'
              : '尚未添加任何窗口规则。点击上方应用预设或「从当前打开的窗口选择」快速添加。'}
          </p>
        ) : (
          <div className="pcp-rule-list">
            {rules.map(rule => {
              const isOpen = !!expanded[rule.id];
              const procSummary = rule.process_names.length ? rule.process_names.join(', ') : '任意进程';
              return (
                <div key={rule.id} className={`pcp-rule-row${rule.enabled ? '' : ' is-off'}`}>
                  <div className="pcp-rule-top">
                    <UiSwitch
                      checked={rule.enabled}
                      disabled={disabled}
                      ariaLabel={`启用窗口规则 ${rule.label || '未命名'}`}
                      onCheckedChange={v => updateRule(rule.id, { enabled: v })}
                    />
                    <input
                      type="text"
                      className="pcp-label-input"
                      aria-label="窗口规则名称"
                      value={rule.label}
                      placeholder="规则名称"
                      disabled={disabled}
                      onChange={e => updateRule(rule.id, { label: e.target.value })}
                    />
                    <span className="pcp-rule-meta" title={procSummary}>
                      {procSummary}
                      {rule.capture_text ? ' · OCR' : ''}
                      {rule.capture_images ? ' · 识图' : ''}
                    </span>
                    <button
                      type="button"
                      className="btn-ghost pcp-icon-btn"
                      aria-label={isOpen ? '收起规则详情' : '展开规则详情'}
                      aria-expanded={isOpen}
                      onClick={() => setExpanded(prev => ({ ...prev, [rule.id]: !prev[rule.id] }))}
                    >
                      {isOpen ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
                    </button>
                    <button
                      type="button"
                      className="btn-ghost pcp-icon-btn"
                      aria-label={`删除窗口规则 ${rule.label || ''}`}
                      title="删除规则"
                      disabled={disabled}
                      onClick={() => removeRule(rule.id)}
                    >
                      <Trash2 size={14} aria-hidden="true" />
                    </button>
                  </div>

                  {isOpen && (
                    <div className="pcp-rule-details">
                      <label className="pcp-field">
                        <span>进程名（逗号分隔）</span>
                        <CsvInput
                          ariaLabel="进程名列表"
                          value={rule.process_names}
                          disabled={disabled}
                          placeholder="例如：WINWORD.EXE, wps.exe"
                          onChange={list => updateRule(rule.id, { process_names: list })}
                        />
                      </label>
                      <div className="pcp-field-grid">
                        <label className="pcp-field">
                          <span>标题包含关键词</span>
                          <CsvInput
                            ariaLabel="标题包含关键词"
                            value={rule.title_include}
                            disabled={disabled}
                            placeholder="留空表示匹配全部标题"
                            onChange={list => updateRule(rule.id, { title_include: list })}
                          />
                        </label>
                        <label className="pcp-field">
                          <span>标题排除关键词</span>
                          <CsvInput
                            ariaLabel="标题排除关键词"
                            value={rule.title_exclude}
                            disabled={disabled}
                            placeholder="例如：薪资, 个人账单"
                            onChange={list => updateRule(rule.id, { title_exclude: list })}
                          />
                        </label>
                      </div>
                      <div className="pcp-rule-flags">
                        <label className="pcp-flag-toggle">
                          <UiSwitch
                            checked={rule.capture_text}
                            disabled={disabled}
                            ariaLabel="识别文字 OCR"
                            onCheckedChange={v => updateRule(rule.id, { capture_text: v })}
                          />
                          <span>识别文字 (OCR)</span>
                        </label>
                        <label className="pcp-flag-toggle">
                          <UiSwitch
                            checked={rule.capture_images}
                            disabled={disabled}
                            ariaLabel="识别图片与图表"
                            onCheckedChange={v => updateRule(rule.id, { capture_images: v })}
                          />
                          <span>识别图片/图表 (识图)</span>
                        </label>
                        <div className="pcp-project-pick">
                          <span>自动归入项目</span>
                          <UiSelect
                            ariaLabel="自动归入项目"
                            className="pcp-project-select"
                            disabled={disabled}
                            value={rule.auto_project_id || ''}
                            onValueChange={v => updateRule(rule.id, { auto_project_id: v || null })}
                            options={projectOptions}
                          />
                        </div>
                      </div>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        <div className="pcp-denylist">
          <div className="pcp-denylist-head">
            <span className="pcp-deny-badge">
              <Shield size={12} aria-hidden="true" />
              全局敏感窗口屏蔽
            </span>
            <small>已内置保护：{BUILTIN_DENY_NOTE}（始终生效，不可绕过）。</small>
          </div>
          <div className="pcp-field-grid">
            <label className="pcp-field">
              <span>额外屏蔽进程名</span>
              <CsvInput
                ariaLabel="额外屏蔽进程名"
                value={deniedProcesses}
                disabled={disabled}
                placeholder="例如：WeChat.exe, Telegram.exe"
                onChange={onChangeDeniedProcesses}
              />
            </label>
            <label className="pcp-field">
              <span>额外屏蔽标题关键词</span>
              <CsvInput
                ariaLabel="额外屏蔽标题关键词"
                value={deniedTitles}
                disabled={disabled}
                placeholder="例如：机密, 银行, 密码"
                onChange={onChangeDeniedTitles}
              />
            </label>
          </div>
        </div>
      </div>
    </div>
  );
}
