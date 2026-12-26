import { AlertCircle, AlertTriangle, ArrowRight, Info, X } from 'lucide-react';
import { humanizeUiError } from '../../lib/humanizeUiError';

export function InlineAlert({
  tone = 'warning',
  message,
  actionLabel,
  onAction,
  onDismiss,
  role = 'alert',
}: {
  tone?: 'warning' | 'danger' | 'info';
  message: string;
  actionLabel?: string;
  onAction?: () => void;
  onDismiss?: () => void;
  role?: 'alert' | 'status';
}) {
  const Icon = tone === 'warning' ? AlertTriangle : tone === 'info' ? Info : AlertCircle;
  const safeMessage = humanizeUiError(message, message);
  return (
    <div className="ui-inline-alert" data-tone={tone} role={role}>
      <Icon className="ui-inline-alert-icon" strokeWidth={1.75} aria-hidden="true" />
      <span className="ui-inline-alert-msg">{safeMessage}</span>
      {actionLabel && onAction && (
        <button type="button" className="ui-inline-alert-action" onClick={onAction}>
          <span>{actionLabel}</span>
          <ArrowRight size={13} strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}
      {onDismiss && (
        <button type="button" className="ui-inline-alert-close" aria-label="关闭提示" onClick={onDismiss}>
          <X size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
