import {invoke, isTauri} from '@tauri-apps/api/core';
import {listen} from '@tauri-apps/api/event';
import {useEffect, useRef, useState} from 'react';
import {humanizeUiError} from '../../lib/humanizeUiError';
import './desktop-close-dialog.css';

export function formatDesktopCloseError(error: unknown): string {
  return humanizeUiError(
    error,
    '关闭确认暂未完成（本机数据安全），请稍后重试或点击「再次核对并退出」。',
  );
}

type ClosePrompt = {
  token: string;
  tray_available: boolean;
  stop_started: boolean;
  work_active?: boolean;
};
type CloseChoice = 'keep_open' | 'background' | 'stop_and_exit';

export function DesktopCloseDialog() {
  const [prompt, setPrompt] = useState<ClosePrompt | null>(null);
  const [remember, setRemember] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState('');
  const dialog = useRef<HTMLDialogElement>(null);
  const token = prompt?.token;

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void listen<ClosePrompt>('memoweave-desktop-close', event => {
      if (active) setPrompt(event.payload);
    }).then(clear => {
      if (!active) {clear(); return;}
      unlisten = clear;
      return invoke<ClosePrompt | null>('get_desktop_close_prompt').then(value => {
        if (active && value) setPrompt(value);
      });
    }).catch(() => {});
    return () => {active = false; unlisten?.();};
  }, []);

  useEffect(() => {
    if (!token) return;
    setRemember(false);
    setFailure('');
    const element = dialog.current;
    const previous = document.activeElement;
    element?.showModal();
    return () => {
      element?.close();
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus();
    };
  }, [token]);

  if (!prompt) return null;

  async function select(choice: CloseChoice) {
    if (busy || !prompt) return;
    const shouldRemember = choice !== 'keep_open' && remember;
    if (choice === 'stop_and_exit') setPrompt({...prompt, stop_started: true});
    setBusy(true);
    setFailure('');
    try {
      await invoke('respond_desktop_close', {
        token: prompt.token,
        choice,
        remember: shouldRemember,
      });
      setPrompt(null);
    } catch (error) {
      setFailure(formatDesktopCloseError(error));
    } finally {
      setBusy(false);
    }
  }

  const exitLabel = busy && prompt.stop_started
    ? '正在停止…'
    : prompt.stop_started
      ? '再次核对并退出'
      : prompt.work_active
        ? '停止本机工作并退出'
        : '退出织记';

  return <dialog ref={dialog} role="dialog" className="project-correction speaker-review desktop-close-dialog" aria-labelledby="desktop-close-title"
    onCancel={event => {event.preventDefault(); if (!busy && !prompt.stop_started) void select('keep_open');}}>
    <header><h3 id="desktop-close-title">关闭织记</h3></header>
    <p className="desktop-close-desc">
      {prompt.stop_started
        ? '正在等待本机采集与后台任务安全收尾，请稍候…'
        : prompt.work_active
          ? '当前有本机采集、手机同步或后台任务正在运行。最小化到系统托盘可保持后台感知与同步不中断。'
          : '关闭主窗口时，可以选择最小化到系统托盘以便随时唤醒，或直接退出织记。'}
    </p>
    {!prompt.stop_started && (
      <label className="desktop-close-remember">
        <input
          type="checkbox"
          checked={remember}
          disabled={busy}
          onChange={e => setRemember(e.target.checked)}
        />
        <span>后续不再提示 <small>（可在「设置 → 个人与偏好」修改）</small></span>
      </label>
    )}
    {failure && <p className="detail-error" role="alert" style={{marginTop: 12}}>{failure}</p>}
    <footer>
      {!prompt.stop_started && <button type="button" className="btn-ghost" disabled={busy} onClick={() => void select('keep_open')}>取消</button>}
      <button type="button" className={prompt.tray_available && !prompt.stop_started ? 'btn-secondary' : 'btn-primary'} disabled={busy} onClick={() => void select('stop_and_exit')}>
        {exitLabel}
      </button>
      {prompt.tray_available && !prompt.stop_started && (
        <button type="button" className="btn-primary" disabled={busy} onClick={() => void select('background')}>
          最小化到托盘
        </button>
      )}
    </footer>
  </dialog>;
}
