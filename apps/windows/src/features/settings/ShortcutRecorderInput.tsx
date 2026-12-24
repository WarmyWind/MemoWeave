import { Keyboard, RotateCcw } from 'lucide-react';
import { Fragment, useEffect, useState } from 'react';
import {
  formatKeyEventToShortcut,
  validateShortcutDisplay,
} from './ergonomicsHelpers';

export function ShortcutRecorderInput({
  label,
  ariaLabel,
  value,
  defaultValue,
  disabled = false,
  onChange,
}: {
  label: string;
  ariaLabel: string;
  value: string;
  defaultValue: string;
  disabled?: boolean;
  onChange: (next: string) => void;
}) {
  const [recording, setRecording] = useState(false);
  const [hint, setHint] = useState('');

  useEffect(() => {
    if (disabled && recording) setRecording(false);
  }, [disabled, recording]);

  useEffect(() => {
    if (!recording) return;
    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const res = formatKeyEventToShortcut(e);
      if (res.kind === 'cancel') {
        setRecording(false);
        setHint('');
        return;
      }
      if (res.kind === 'ignore') return;
      if (res.kind === 'invalid') {
        setHint(res.message);
        return;
      }
      onChange(res.shortcut);
      setHint('');
      setRecording(false);
    };
    const onBlur = () => setRecording(false);
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('blur', onBlur);
    };
  }, [recording, onChange]);

  const display = validateShortcutDisplay(value || defaultValue);
  const isDefault = (value || '').trim().toLowerCase() === defaultValue.toLowerCase();

  return (
    <div className="bkp-field ergo-shortcut-field">
      <span>{label}</span>
      <div className={`ergo-shortcut-box${recording ? ' is-recording' : ''}${disabled ? ' is-disabled' : ''}`}>
        <div className="ergo-kbd-group" aria-label={`${ariaLabel}：${value || defaultValue}`}>
          {display.tokens.length > 0 ? display.tokens.map((tok, idx) => (
            <Fragment key={`${tok}-${idx}`}>
              {idx > 0 && <span className="ergo-kbd-plus" aria-hidden="true">+</span>}
              <kbd className="ergo-kbd-chip">{tok}</kbd>
            </Fragment>
          )) : <span className="ergo-kbd-empty">未设置</span>}
        </div>
        <div className="ergo-shortcut-btns">
          <button
            type="button"
            className={`btn-secondary ergo-record-btn${recording ? ' is-active' : ''}`}
            disabled={disabled}
            aria-label={ariaLabel}
            aria-pressed={recording}
            onClick={() => { setHint(''); setRecording(prev => !prev); }}
          >
            <Keyboard size={12} aria-hidden="true" />
            <span>{recording ? '请按下组合键…（Esc 取消）' : '点击录入快捷键'}</span>
          </button>
          <button
            type="button"
            className="btn-secondary ergo-reset-btn"
            disabled={disabled || isDefault}
            title={`恢复默认（${defaultValue}）`}
            onClick={() => { setRecording(false); setHint(''); onChange(defaultValue); }}
          >
            <RotateCcw size={12} aria-hidden="true" />
            <span>恢复默认</span>
          </button>
        </div>
      </div>
      {hint && <small className="ergo-shortcut-hint" role="alert">{hint}</small>}
    </div>
  );
}
