import { ArrowDownToLine, ExternalLink, RotateCcw, Sparkles, X } from 'lucide-react';
import type { AppAutoUpdateController } from '../features/updates/useAppAutoUpdate';
import { describeAppUpdateStatus } from '../features/settings/updaterHelpers';
import { humanizeUiError } from '../lib/humanizeUiError';

export function AppUpdatePushBanner({
  updater,
  onOpenSettings,
}: {
  updater: AppAutoUpdateController;
  onOpenSettings: () => void;
}) {
  if (!updater.bannerVisible || !updater.result) return null;
  const summary = describeAppUpdateStatus(updater.result);
  const firstNoteLine = (updater.result.release_notes || '')
    .split(/\r?\n/)
    .map(l => l.replace(/^#+\s*/, '').replace(/^[-*]\s*/, '').trim())
    .find(Boolean);
  const hasError = Boolean(updater.error);
  const safeError = hasError
    ? humanizeUiError(updater.error, '升级暂未完成（本机数据安全），请检查网络后重试。')
    : '';

  return (
    <div
      className="app-update-push-banner"
      data-tone={hasError ? 'warning' : 'accent'}
      role="status"
      aria-live="polite"
      data-testid="app-update-push-banner"
    >
      <div className="app-update-push-main">
        <span className="app-update-push-badge">
          <Sparkles size={12} aria-hidden="true" />
          发现新版本
        </span>
        <strong>{summary.headline}</strong>
        {hasError ? (
          <span className="app-update-push-warn" title={safeError}>
            升级暂未完成：{safeError}
          </span>
        ) : firstNoteLine ? (
          <span className="app-update-push-note" title={firstNoteLine}>
            {firstNoteLine}
          </span>
        ) : null}
      </div>
      <div className="app-update-push-actions">
        {summary.canInstall ? (
          <button
            type="button"
            className="btn-primary app-update-push-cta"
            disabled={updater.installing}
            onClick={() => void updater.installNow()}
          >
            {hasError ? <RotateCcw size={13} aria-hidden="true" /> : <ArrowDownToLine size={13} aria-hidden="true" />}
            <span>{updater.installing ? '正在下载升级…' : hasError ? '重试升级' : '一键升级'}</span>
          </button>
        ) : (
          <button
            type="button"
            className="btn-primary app-update-push-cta"
            onClick={() => void updater.openReleasePage()}
          >
            <ExternalLink size={13} aria-hidden="true" />
            <span>前往下载</span>
          </button>
        )}
        <button type="button" className="btn-secondary app-update-push-secondary" onClick={onOpenSettings}>
          更新详情
        </button>
        <button
          type="button"
          className="btn-ghost app-update-push-dismiss"
          aria-label="忽略此版本更新提醒"
          title="暂不提醒此版本"
          onClick={updater.dismissUpdateBanner}
        >
          <X size={14} aria-hidden="true" />
        </button>
      </div>
    </div>
  );
}
