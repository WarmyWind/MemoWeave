import { Check, Sparkles, X } from 'lucide-react';
import type { HotwordSuggestion } from '../../bridge';

export function HotwordSuggestionsCard({
  suggestions,
  busyIds,
  disabled,
  onAccept,
  onDismiss,
}: {
  suggestions: HotwordSuggestion[];
  busyIds: Record<string, boolean>;
  disabled: boolean;
  onAccept: (item: HotwordSuggestion) => void;
  onDismiss: (item: HotwordSuggestion) => void;
}) {
  if (!suggestions.length) return null;

  return (
    <div className="pcp-hw-suggest-card" aria-label="编辑纠偏热词推荐">
      <div className="pcp-hw-suggest-head">
        <strong className="pcp-hw-suggest-title">
          <Sparkles size={13} aria-hidden="true" />
          编辑纠偏热词推荐
        </strong>
        <span className="settings-pill" data-tone="proactive">待确认 {suggestions.length}</span>
      </div>
      <ul className="pcp-hw-suggest-list">
        {suggestions.map(item => {
          const itemBusy = Boolean(busyIds[item.id]);
          const metaParts = [item.reason, item.source_title ? `来源：${item.source_title}` : ''].filter(Boolean);
          return (
            <li key={item.id} className="pcp-hw-suggest-item">
              <div className="pcp-hw-suggest-main">
                <code className="pcp-hw-suggest-entry">{item.entry}</code>
                {metaParts.length > 0 && (
                  <span className="pcp-hw-suggest-meta" title={metaParts.join(' · ')}>
                    {metaParts.join(' · ')}
                  </span>
                )}
              </div>
              <div className="pcp-hw-suggest-actions">
                <button
                  type="button"
                  className="btn-primary pcp-hw-accept-btn"
                  disabled={disabled || itemBusy}
                  onClick={() => onAccept(item)}
                >
                  <Check size={12} aria-hidden="true" />
                  {itemBusy ? '处理中…' : '加入热词库'}
                </button>
                <button
                  type="button"
                  className="btn-ghost pcp-hw-dismiss-btn"
                  disabled={disabled || itemBusy}
                  onClick={() => onDismiss(item)}
                >
                  <X size={12} aria-hidden="true" />
                  忽略
                </button>
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
