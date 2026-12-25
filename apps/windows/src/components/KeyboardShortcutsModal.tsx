import { useCallback, useEffect, useRef } from 'react';
import { Keyboard, X } from 'lucide-react';
import { WORKBENCH_SHORTCUT_GROUPS } from './keyboardShortcutsData';
import './keyboard-shortcuts.css';

export interface KeyboardShortcutsModalProps {
  open: boolean;
  onClose: () => void;
}

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function KeyboardShortcutsModal({ open, onClose }: KeyboardShortcutsModalProps) {
  const modalRef = useRef<HTMLDivElement>(null);
  const closeBtnRef = useRef<HTMLButtonElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);

  const closeWithRestore = useCallback(() => {
    onClose();
    const prev = previousFocusRef.current;
    requestAnimationFrame(() => {
      if (prev && prev.isConnected) prev.focus({ preventScroll: true });
    });
  }, [onClose]);

  useEffect(() => {
    if (!open) return;
    previousFocusRef.current = document.activeElement as HTMLElement | null;
    const raf = requestAnimationFrame(() => {
      closeBtnRef.current?.focus({ preventScroll: true });
    });
    return () => cancelAnimationFrame(raf);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    function onKey(e: KeyboardEvent) {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        closeWithRestore();
        return;
      }
      if (e.key === 'Tab') {
        const container = modalRef.current;
        if (!container) return;
        const focusables = Array.from(container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR));
        if (!focusables.length) return;
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          last.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first.focus();
        }
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, closeWithRestore]);

  if (!open) return null;

  return (
    <div
      className="shortcuts-modal-backdrop"
      role="presentation"
      onMouseDown={e => {
        if (e.target === e.currentTarget) closeWithRestore();
      }}
    >
      <div
        ref={modalRef}
        className="shortcuts-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="shortcuts-modal-title"
        data-testid="keyboard-shortcuts-modal"
      >
        <header className="shortcuts-modal-head">
          <div className="shortcuts-modal-title-wrap">
            <span className="shortcuts-modal-icon" aria-hidden="true">
              <Keyboard size={16} strokeWidth={1.9} />
            </span>
            <div>
              <h2 id="shortcuts-modal-title">快捷键与高效操作指南</h2>
              <p>随时按 <kbd>Ctrl</kbd> <span className="shortcuts-key-sep" aria-hidden="true">+</span> <kbd>/</kbd> 或在非输入状态按 <kbd>?</kbd> 呼出此面板</p>
            </div>
          </div>
          <button
            ref={closeBtnRef}
            type="button"
            className="shortcuts-modal-close"
            aria-label="关闭快捷键指南"
            onClick={closeWithRestore}
          >
            <X size={16} strokeWidth={1.85} aria-hidden="true" />
          </button>
        </header>

        <div className="shortcuts-modal-grid">
          {WORKBENCH_SHORTCUT_GROUPS.map(group => (
            <section key={group.id} className="shortcuts-group-card" aria-labelledby={`sg-${group.id}`}>
              <div className="shortcuts-group-head">
                <h3 id={`sg-${group.id}`}>{group.title}</h3>
                <span>{group.subtitle}</span>
              </div>
              <ul className="shortcuts-group-list">
                {group.items.map(item => (
                  <li key={`${group.id}-${item.label}`} className="shortcuts-row">
                    <div className="shortcuts-row-copy">
                      <strong>{item.label}</strong>
                      {item.hint && <small>{item.hint}</small>}
                    </div>
                    <span className="shortcuts-keys" aria-label={item.keys.join(' + ')}>
                      {item.keys.map((k, idx) => (
                        <span key={`${k}-${idx}`} className="shortcuts-key-unit">
                          {idx > 0 && k !== '↓' && k !== '←' && k !== '→' && item.keys[idx - 1] !== '+' && (
                            <span className="shortcuts-key-sep" aria-hidden="true">+</span>
                          )}
                          <kbd>{k}</kbd>
                        </span>
                      ))}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </div>

        <footer className="shortcuts-modal-foot">
          <span>所有弹窗与浮层均支持 <kbd>Esc</kbd> 逐层安全关闭，不会误中断中文输入法或后台转写。</span>
          <button type="button" className="btn-secondary shortcuts-foot-btn" onClick={closeWithRestore}>
            知道了
          </button>
        </footer>
      </div>
    </div>
  );
}
