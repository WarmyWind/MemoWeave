import { useState } from 'react';
import { ChevronDown, Focus, FolderInput, Link2, MessageSquarePlus, Route, Sparkles, Trash2, X } from 'lucide-react';
import { UiPopover } from '../../components/ui/Popover';

export const QUICK_CONNECT_RELATIONS = [
  { relation: 'belongs_to', label: '隶属于' },
  { relation: 'owner', label: '负责' },
  { relation: 'related_to', label: '相关' },
  { relation: 'depends_on', label: '依赖' },
  { relation: 'produces', label: '产出' },
] as const;

export function GraphSelectionBar({
  count,
  busy = false,
  quickConnectOpen = false,
  pairLabels,
  onStartChat,
  onFindPath,
  onToggleQuickConnect,
  onQuickConnect,
  onReorganize,
  onGroupProject,
  onFocusSubgraph,
  onDelete,
  onClear,
}: {
  count: number;
  busy?: boolean;
  quickConnectOpen?: boolean;
  pairLabels?: [string, string] | null;
  onStartChat: () => void;
  onFindPath?: () => void;
  onToggleQuickConnect?: () => void;
  onQuickConnect?: (relation: string, relationLabel: string) => void;
  onReorganize: () => void;
  onGroupProject: () => void;
  onFocusSubgraph: () => void;
  onDelete: () => void;
  onClear: () => void;
}) {
  const [moreOpen, setMoreOpen] = useState(false);

  if (count < 2) return null;

  const isPair = count === 2;

  return (
    <>
      {isPair && quickConnectOpen && onQuickConnect && (
        <div
          className="graph-quick-connect-popover"
          data-testid="graph-quick-connect-popover"
          role="dialog"
          aria-label="建立 2 个节点之间的关联"
          onMouseDown={e => e.stopPropagation()}
        >
          <span className="graph-quick-connect-title">
            {pairLabels ? `${pairLabels[0]} → ${pairLabels[1]}` : '选择关联类型'}
          </span>
          <div className="graph-quick-connect-chips">
            {QUICK_CONNECT_RELATIONS.map(item => (
              <button
                key={item.relation}
                type="button"
                className="graph-quick-connect-chip"
                disabled={busy}
                onClick={() => onQuickConnect(item.relation, item.label)}
              >
                {item.label}
              </button>
            ))}
          </div>
          {onToggleQuickConnect && (
            <button
              type="button"
              className="graph-quick-connect-close"
              aria-label="关闭快连选择"
              onClick={onToggleQuickConnect}
            >
              ×
            </button>
          )}
        </div>
      )}

      <div
        className="graph-selection-bar"
        data-testid="graph-selection-bar"
        role="toolbar"
        aria-label="多选节点批量操作"
        onMouseDown={e => e.stopPropagation()}
      >
        <span className="graph-selection-count">已选 {count} 项</span>
        <span className="graph-selection-sep" aria-hidden="true" />
        {isPair && onFindPath && (
          <button
            type="button"
            className="graph-sel-btn is-accent"
            data-testid="graph-sel-find-path"
            disabled={busy}
            title="查找这 2 个节点之间的最短关联路径"
            onClick={onFindPath}
          >
            <Route size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>查找路径</span>
          </button>
        )}
        {isPair && onToggleQuickConnect && (
          <button
            type="button"
            className={`graph-sel-btn${quickConnectOpen ? ' is-accent' : ''}`}
            data-testid="graph-sel-quick-connect"
            disabled={busy}
            aria-expanded={quickConnectOpen}
            title="一键建立这 2 个节点之间的关系（支持 Ctrl+Z 撤销）"
            onClick={onToggleQuickConnect}
          >
            <Link2 size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>建立关联</span>
          </button>
        )}
        <button
          type="button"
          className="graph-sel-btn is-primary"
          disabled={busy}
          title="携带所选图谱节点新开对话"
          onClick={onStartChat}
        >
          <MessageSquarePlus size={13} strokeWidth={1.9} aria-hidden="true" />
          <span>新开会话</span>
        </button>

        <UiPopover
          open={moreOpen}
          onOpenChange={setMoreOpen}
          side="top"
          align="end"
          sideOffset={8}
          ariaLabel="更多批量操作"
          className="graph-overflow-popover"
          trigger={
            <button
              type="button"
              className="graph-sel-btn"
              data-testid="graph-sel-more-btn"
              disabled={busy}
              aria-expanded={moreOpen}
            >
              <span>更多</span>
              <ChevronDown size={12} strokeWidth={2} aria-hidden="true" />
            </button>
          }
        >
          <button
            type="button"
            className="graph-overflow-item"
            disabled={busy}
            onClick={() => { setMoreOpen(false); onReorganize(); }}
          >
            <Sparkles size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>重新整理</span>
          </button>
          <button
            type="button"
            className="graph-overflow-item"
            disabled={busy}
            onClick={() => { setMoreOpen(false); onGroupProject(); }}
          >
            <FolderInput size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>归入项目</span>
          </button>
          <button
            type="button"
            className="graph-overflow-item"
            disabled={busy}
            onClick={() => { setMoreOpen(false); onFocusSubgraph(); }}
          >
            <Focus size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>以此为核心展开</span>
          </button>
          <div className="graph-overflow-sep" role="separator" />
          <button
            type="button"
            className="graph-overflow-item is-danger"
            disabled={busy}
            onClick={() => { setMoreOpen(false); onDelete(); }}
          >
            <Trash2 size={13} strokeWidth={1.9} aria-hidden="true" />
            <span>删除所选节点</span>
          </button>
        </UiPopover>

        <button
          type="button"
          className="graph-sel-btn is-ghost"
          aria-label="取消选择"
          title="取消选择 (Esc)"
          onClick={onClear}
        >
          <X size={13} strokeWidth={2} aria-hidden="true" />
        </button>
      </div>
    </>
  );
}
