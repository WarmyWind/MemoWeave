import { Crosshair, Edit3, Focus, MessageSquarePlus, X } from 'lucide-react';
import type { KbGraphNode } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import { kindVisual } from './kbTaxonomy';

export function GraphSingleNodeBar({
  node,
  busy = false,
  isActiveEgoRoot = false,
  onFlyTo,
  onExpandEgo,
  onStartChat,
  onQuickEdit,
  onClear,
}: {
  node: KbGraphNode | null;
  busy?: boolean;
  isActiveEgoRoot?: boolean;
  onFlyTo: () => void;
  onExpandEgo: () => void;
  onStartChat: () => void;
  onQuickEdit: () => void;
  onClear: () => void;
}) {
  if (!node) return null;
  const visual = kindVisual(node.kind);
  const { name } = splitSourcePath(node.label);

  return (
    <div
      className="graph-single-node-bar"
      data-testid="graph-single-node-bar"
      role="toolbar"
      aria-label="当前节点快捷操作"
      onMouseDown={e => e.stopPropagation()}
    >
      <span className="graph-single-node-pill" title={node.label}>
        <span className="graph-kind-badge" data-kind={node.kind}>{visual.label}</span>
        <strong className="graph-single-node-name">{name}</strong>
      </span>
      <span className="graph-selection-sep" aria-hidden="true" />
      <button
        type="button"
        className="graph-sel-btn"
        data-testid="graph-single-flyto"
        disabled={busy}
        title="平滑居中聚焦该节点 (F)"
        onClick={onFlyTo}
      >
        <Crosshair size={13} strokeWidth={1.9} aria-hidden="true" />
        <span>聚焦</span>
      </button>
      {!isActiveEgoRoot && (
        <button
          type="button"
          className="graph-sel-btn is-accent"
          data-testid="graph-single-expand"
          disabled={busy}
          title="以该节点为核心展开关联网络 (Enter)"
          onClick={onExpandEgo}
        >
          <Focus size={13} strokeWidth={1.9} aria-hidden="true" />
          <span>核心展开</span>
        </button>
      )}
      <button
        type="button"
        className="graph-sel-btn is-primary"
        data-testid="graph-single-chat"
        disabled={busy}
        title="携带该节点上下文开启新对话"
        onClick={onStartChat}
      >
        <MessageSquarePlus size={13} strokeWidth={1.9} aria-hidden="true" />
        <span>带入对话</span>
      </button>
      <button
        type="button"
        className="graph-sel-btn"
        data-testid="graph-single-edit"
        disabled={busy}
        title="快速编辑节点名称、摘要与标签"
        onClick={onQuickEdit}
      >
        <Edit3 size={13} strokeWidth={1.9} aria-hidden="true" />
        <span>编辑</span>
      </button>
      <button
        type="button"
        className="graph-sel-btn is-ghost"
        aria-label="取消节点选中"
        title="取消选中 (Esc)"
        onClick={onClear}
      >
        <X size={13} strokeWidth={2} aria-hidden="true" />
      </button>
    </div>
  );
}
