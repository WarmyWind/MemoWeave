import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Copy, Minus, Square, X } from 'lucide-react';
import { useEffect, useState } from 'react';

export function WindowControls() {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!isTauri()) return;
    const win = getCurrentWindow();
    let mounted = true;
    void win.isMaximized().then(v => { if (mounted) setMaximized(v); }).catch(() => {});
    const onResize = () => {
      void win.isMaximized().then(v => { if (mounted) setMaximized(v); }).catch(() => {});
    };
    window.addEventListener('resize', onResize);
    return () => {
      mounted = false;
      window.removeEventListener('resize', onResize);
    };
  }, []);

  const act = (fn: () => Promise<void>) => {
    if (!isTauri()) return;
    void fn().catch(() => {});
  };

  return (
    <div className="window-controls" role="group" aria-label="窗口控制">
      <span className="window-ctrl-divider" aria-hidden="true" />
      <button
        type="button"
        className="window-ctrl-btn"
        aria-label="最小化窗口"
        title="最小化"
        onClick={() => act(() => getCurrentWindow().minimize())}
      >
        <Minus size={14} strokeWidth={1.6} aria-hidden="true" />
      </button>
      <button
        type="button"
        className="window-ctrl-btn"
        aria-label="最大化或还原窗口"
        title={maximized ? '向下还原' : '最大化'}
        onClick={() => act(async () => {
          const win = getCurrentWindow();
          await win.toggleMaximize();
          setMaximized(await win.isMaximized());
        })}
      >
        {maximized
          ? <Copy size={12} strokeWidth={1.6} aria-hidden="true" />
          : <Square size={12} strokeWidth={1.6} aria-hidden="true" />}
      </button>
      <button
        type="button"
        className="window-ctrl-btn is-close"
        aria-label="关闭窗口"
        title="关闭"
        onClick={() => act(() => getCurrentWindow().close())}
      >
        <X size={14} strokeWidth={1.6} aria-hidden="true" />
      </button>
    </div>
  );
}
