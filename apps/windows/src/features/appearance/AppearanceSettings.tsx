import { useEffect, useId, useRef, useState, type CSSProperties } from 'react';
import { Minus, Plus } from 'lucide-react';
import { toast } from 'sonner';
import {
  appearancePalettes,
  clampFontSizePx,
  defaultAppearance,
  FONT_SIZE_MAX_PX,
  FONT_SIZE_MIN_PX,
  fontSizePresets,
  normalizeColor,
  saveAppearance,
  type Appearance,
} from './appearance';
import './appearance-settings.css';

const shapes = [
  { value: 'stacked', label: '叠层' },
  { value: 'cut', label: '切角' },
  { value: 'round', label: '圆弧' },
] as const;
const modes = [
  { value: 'light', label: '亮色' },
  { value: 'dark', label: '暗色' },
  { value: 'system', label: '跟随系统' },
] as const;
const colorFields = [
  { key: 'primary', label: '主色', usage: '全局底板、导航、主要操作与选中节点' },
  { key: 'secondary', label: '辅色', usage: '内容面板、次要操作、关联节点与连线' },
] as const;

type ColorKey = typeof colorFields[number]['key'];
type Colors = Pick<Appearance, ColorKey>;

export function AppearanceSettings({ value, onPreview, onGuide }: {
  value: Appearance;
  onPreview: (value: Appearance) => void;
  onGuide?: () => void;
}) {
  const id = useId();
  const codes = useRef<Partial<Record<ColorKey, HTMLInputElement>>>({});
  const [text, setText] = useState<Colors>({ primary: value.primary, secondary: value.secondary });
  const [invalid, setInvalid] = useState<Partial<Record<ColorKey, boolean>>>({});
  const [message, setMessage] = useState('更改外观会自动保存并立即生效。');
  const currentFontPx = clampFontSizePx(value.font_size_px);

  useEffect(() => {
    setText({ primary: value.primary, secondary: value.secondary });
    setInvalid({});
  }, [value.primary, value.secondary]);

  function applyAndSave(next: Appearance, notice = '外观已自动保存。') {
    const normalized: Appearance = { ...next, font_size_px: clampFontSizePx(next.font_size_px) };
    onPreview(normalized);
    try {
      saveAppearance(normalized);
      setMessage(notice);
    } catch {
      setMessage('外观已在此窗口应用，但保存失败。');
    }
  }

  function updateFontSize(nextPx: number, label?: string) {
    const clamped = clampFontSizePx(nextPx);
    if (clamped === currentFontPx) return;
    applyAndSave(
      { ...value, font_size_px: clamped },
      label ? `已将界面文字大小调整为「${label} (${clamped}px)」并保存。` : `已将界面文字大小调整为 ${clamped}px 并保存。`,
    );
  }

  function applyColors(next: Appearance, notice?: string) {
    setText({ primary: next.primary, secondary: next.secondary });
    setInvalid({});
    applyAndSave(next, notice);
  }

  function updateColor(key: ColorKey, input: string, commit: boolean) {
    const color = normalizeColor(input);
    setText(current => ({ ...current, [key]: commit && color ? color : input }));
    setInvalid(current => ({ ...current, [key]: commit && !color }));
    if (color && (commit || /^#?[0-9a-f]{6}$/i.test(input.trim())) && color !== value[key]) {
      applyAndSave({ ...value, [key]: color });
    }
  }

  function save() {
    const primary = normalizeColor(text.primary);
    const secondary = normalizeColor(text.secondary);
    setInvalid({ primary: !primary, secondary: !secondary });
    if (!primary || !secondary) {
      setMessage('请检查标出的色值。');
      codes.current[!primary ? 'primary' : 'secondary']?.focus();
      return;
    }
    const next = { ...value, primary, secondary };
    setText({ primary, secondary });
    applyAndSave(next, '自定义色值已保存。');
    toast.success('外观设置已保存');
  }

  return (
    <section className="appearance-settings" aria-label="外观设置">
      <div className="appearance-section">
        <span className="appearance-section-label">界面底色</span>
        <div className="appearance-choices" role="radiogroup" aria-label="界面底色">
          {modes.map(({ value: mode, label }) => (
            <label className="appearance-choice" key={mode}>
              <input className="sr-only" type="radio" name={id + '-mode'} checked={value.mode === mode}
                onChange={() => applyAndSave({ ...value, mode }, `已切换为「${label}」并自动保存。`)}/>
              <span className={`appearance-mode-dot mode-${mode}`} aria-hidden="true"/>
              {label}
            </label>
          ))}
        </div>
      </div>
      <div className="appearance-section appearance-font-section" data-settings-target="font_size" data-testid="appearance-font-size-section" tabIndex={-1}>
        <div className="appearance-font-head">
          <span className="appearance-section-label">界面文字大小</span>
          <span className="appearance-font-badge" data-testid="appearance-font-size-badge">
            {currentFontPx} px
          </span>
        </div>
        <div className="appearance-choices" role="group" aria-label="预设界面文字大小">
          {fontSizePresets.map(preset => (
            <button
              key={preset.id}
              type="button"
              className="appearance-choice appearance-font-preset"
              aria-pressed={currentFontPx === preset.px}
              onClick={() => updateFontSize(preset.px, preset.label)}
            >
              <span>{preset.label} ({preset.px}px)</span>
            </button>
          ))}
        </div>
        <div className="appearance-font-stepper-row">
          <button
            type="button"
            className="btn-secondary appearance-font-step-btn"
            aria-label="减小界面文字大小"
            disabled={currentFontPx <= FONT_SIZE_MIN_PX}
            onClick={() => updateFontSize(currentFontPx - 1)}
          >
            <Minus size={14} strokeWidth={2} aria-hidden="true" />
          </button>
          <span className="appearance-font-bound">{FONT_SIZE_MIN_PX}px</span>
          <input
            type="range"
            className="appearance-font-slider"
            min={FONT_SIZE_MIN_PX}
            max={FONT_SIZE_MAX_PX}
            step={1}
            value={currentFontPx}
            style={{
              '--slider-fill-pct': `${Math.round(((currentFontPx - FONT_SIZE_MIN_PX) / (FONT_SIZE_MAX_PX - FONT_SIZE_MIN_PX)) * 100)}%`,
            } as CSSProperties}
            aria-label="界面文字大小滑块"
            aria-valuetext={`${currentFontPx} 像素`}
            onChange={event => updateFontSize(Number(event.target.value))}
          />
          <span className="appearance-font-bound">{FONT_SIZE_MAX_PX}px</span>
          <button
            type="button"
            className="btn-secondary appearance-font-step-btn"
            aria-label="增大界面文字大小"
            disabled={currentFontPx >= FONT_SIZE_MAX_PX}
            onClick={() => updateFontSize(currentFontPx + 1)}
          >
            <Plus size={14} strokeWidth={2} aria-hidden="true" />
          </button>
        </div>
        <div className="appearance-font-preview" data-testid="appearance-font-preview">
          <p className="appearance-font-preview-text" style={{ fontSize: `${currentFontPx}px` }}>
            织记将按当前字号渲染对话、时间线、图谱与设置界面。
          </p>
          <span
            className="appearance-font-preview-sub"
            style={{ fontSize: `${Math.max(11, Math.round(currentFontPx * 0.86))}px` }}
          >
            当前比例 {Math.round((currentFontPx / 14) * 100)}% · 支持 12px–22px 实时同步，也可直接让 AI 帮你调整字号。
          </span>
        </div>
      </div>
      <div className="appearance-section">
        <span className="appearance-section-label">主题配色</span>
        <div className="appearance-choices">
          {appearancePalettes.map(({ label, primary, secondary }) => (
            <button className="appearance-choice" type="button" key={label}
              aria-pressed={value.primary === primary && value.secondary === secondary}
              onClick={() => applyColors({ ...value, primary, secondary })}>
              <span className="appearance-swatch-pair" aria-hidden="true">
                <span style={{ backgroundColor: primary }}/><span style={{ backgroundColor: secondary }}/>
              </span>
              {label}
            </button>
          ))}
        </div>
      </div>
      <details className="settings-disclosure">
        <summary>高级自定义（控件形态与十六进制色值）</summary>
        <div className="appearance-advanced">
          <div className="appearance-section">
            <span className="appearance-section-label">控件风格</span>
            <div className="appearance-choices">
              {shapes.map(({ value: shape, label }) => (
                <label className="appearance-choice" key={shape}>
                  <input className="sr-only" type="radio" name={id + '-shape'}
                    checked={value.shape === shape} onChange={() => applyAndSave({ ...value, shape }, `已切换为「${label}」风格并自动保存。`)}/>
                  <span className={'appearance-key-sample sample-' + shape} aria-hidden="true"/>
                  {label}
                </label>
              ))}
            </div>
          </div>
          <div className="appearance-options">
            {colorFields.map(({ key, label, usage }) => (
              <div className="appearance-color" key={key}>
                <label htmlFor={id + '-' + key}>{label}</label>
                <div className="appearance-color-entry">
                  <input type="color" aria-label={'选择' + label} value={value[key].toLowerCase()}
                    onChange={event => updateColor(key, event.target.value, true)}/>
                  <input id={id + '-' + key} type="text" autoComplete="off" spellCheck={false} value={text[key]}
                    aria-describedby={id + '-' + key + '-usage' + (invalid[key] ? ' ' + id + '-' + key + '-error' : '')}
                    aria-invalid={!!invalid[key]}
                    ref={element => { if (element) codes.current[key] = element; }}
                    onChange={event => updateColor(key, event.target.value, false)}
                    onBlur={event => {
                      if (!(event.relatedTarget instanceof HTMLButtonElement)) updateColor(key, event.target.value, true);
                    }}
                    onKeyDown={event => {
                      if (event.key === 'Enter' && !event.nativeEvent.isComposing) updateColor(key, event.currentTarget.value, true);
                    }}/>
                </div>
                <p id={id + '-' + key + '-usage'} className="muted">{usage}</p>
                {invalid[key] && (
                  <p id={id + '-' + key + '-error'} className="appearance-color-error" role="alert">
                    请输入 3 位或 6 位十六进制色值。
                  </p>
                )}
              </div>
            ))}
          </div>
          <div style={{ marginTop: 12, display: 'flex', justifyContent: 'flex-end' }}>
            <button type="button" className="appearance-save btn-secondary" onClick={save}>保存自定义色值</button>
          </div>
        </div>
      </details>
      <footer className="appearance-footer">
        <div className="appearance-footer-left">
          <p className="muted" role="status">{message}</p>
          {onGuide && (
            <button
              type="button"
              className="appearance-guide-link"
              data-settings-target="onboarding"
              onClick={onGuide}
            >
              重新查看使用引导
            </button>
          )}
        </div>
        <div className="appearance-choices">
          <button type="button" className="appearance-reset btn-secondary" onClick={() => {
            applyColors({ ...defaultAppearance }, '已恢复默认外观并保存。');
            toast.success('已恢复默认外观');
          }}>恢复默认</button>
        </div>
      </footer>
    </section>
  );
}
