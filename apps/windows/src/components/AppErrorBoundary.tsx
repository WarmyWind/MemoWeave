import { Component, type ErrorInfo, type ReactNode } from 'react';
import { RefreshCw, ShieldAlert } from 'lucide-react';

interface AppErrorBoundaryProps {
  children: ReactNode;
  onReload?: () => void;
}

interface AppErrorBoundaryState {
  hasError: boolean;
  errorMessage: string;
}

/**
 * Top-level Precision Aero React ErrorBoundary.
 * Prevents unexpected rendering or layout errors from leaving a blank white window
 * and provides a calm, anxiety-free recovery card with one-click reload.
 */
export class AppErrorBoundary extends Component<AppErrorBoundaryProps, AppErrorBoundaryState> {
  override state: AppErrorBoundaryState = {
    hasError: false,
    errorMessage: '',
  };

  static getDerivedStateFromError(error: Error): AppErrorBoundaryState {
    const raw = typeof error?.message === 'string' ? error.message.trim() : '';
    return {
      hasError: true,
      errorMessage: raw.slice(0, 240),
    };
  }

  override componentDidCatch(error: Error, info: ErrorInfo) {
    if (typeof console !== 'undefined' && typeof console.error === 'function') {
      console.error('[MemoWeave AppErrorBoundary]', error, info.componentStack);
    }
  }

  private handleReload = () => {
    if (this.props.onReload) {
      this.props.onReload();
      return;
    }
    if (typeof window !== 'undefined' && window.location) {
      window.location.reload();
    }
  };

  private handleRecover = () => {
    this.setState({ hasError: false, errorMessage: '' });
  };

  override render() {
    if (!this.state.hasError) {
      return this.props.children;
    }

    return (
      <div
        role="alert"
        data-testid="app-error-boundary"
        style={{
          minHeight: '100vh',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          padding: '28px',
          background: 'var(--background, #FAF9F6)',
          color: 'var(--ink, #18181B)',
          fontFamily: "var(--font-sans, system-ui, -apple-system, 'Segoe UI', 'Microsoft YaHei UI', sans-serif)",
        }}
      >
        <div
          style={{
            width: '100%',
            maxWidth: '440px',
            padding: '28px 26px',
            borderRadius: '18px',
            background: 'var(--surface, #FFFFFF)',
            border: '1px solid var(--border-default, rgba(15, 23, 42, 0.12))',
            boxShadow: 'var(--shadow-popover, 0 8px 32px rgba(15, 23, 42, 0.10))',
            display: 'flex',
            flexDirection: 'column',
            gap: '14px',
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: '12px' }}>
            <span
              aria-hidden="true"
              style={{
                width: '38px',
                height: '38px',
                borderRadius: '12px',
                display: 'inline-flex',
                alignItems: 'center',
                justifyContent: 'center',
                background: 'color-mix(in srgb, var(--warning, #D97706) 14%, transparent)',
                color: 'var(--warning, #D97706)',
                flexShrink: 0,
              }}
            >
              <ShieldAlert size={20} strokeWidth={1.85} />
            </span>
            <div>
              <h1 style={{ margin: 0, fontSize: '17px', fontWeight: 650, lineHeight: 1.35 }}>
                界面遇到了一点小状况
              </h1>
              <p style={{ margin: '4px 0 0', fontSize: '13px', color: 'var(--muted, #6B7280)', lineHeight: 1.5 }}>
                你的本地记忆与工作数据均已安全保存，重新加载界面即可继续使用。
              </p>
            </div>
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: '10px', marginTop: '4px' }}>
            <button
              type="button"
              onClick={this.handleReload}
              data-testid="app-error-reload-btn"
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                justifyContent: 'center',
                gap: '7px',
                padding: '9px 16px',
                borderRadius: '10px',
                border: 'none',
                background: 'var(--accent, #3B66F5)',
                color: 'var(--on-accent, #FFFFFF)',
                fontSize: '13.5px',
                fontWeight: 600,
                cursor: 'pointer',
              }}
            >
              <RefreshCw size={14} strokeWidth={2} aria-hidden="true" />
              <span>重新加载界面</span>
            </button>
            <button
              type="button"
              onClick={this.handleRecover}
              style={{
                display: 'inline-flex',
                alignItems: 'center',
                justifyContent: 'center',
                padding: '9px 14px',
                borderRadius: '10px',
                border: '1px solid var(--border-default, rgba(15, 23, 42, 0.14))',
                background: 'transparent',
                color: 'var(--ink, #18181B)',
                fontSize: '13px',
                fontWeight: 500,
                cursor: 'pointer',
              }}
            >
              尝试继续
            </button>
          </div>
        </div>
      </div>
    );
  }
}
