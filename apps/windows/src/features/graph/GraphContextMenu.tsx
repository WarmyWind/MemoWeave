import { useEffect } from 'react';
import { createPortal } from 'react-dom';
import {
  Archive,
  CheckSquare,
  FileDown,
  Focus,
  FolderInput,
  FolderKanban,
  ImageDown,
  Link2,
  Maximize2,
  MessageSquarePlus,
  Plus,
  RotateCcw,
  Route,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { clampContextMenuPosition } from './graphSelectionHelpers';

export interface GraphContextMenuState {
  target: 'nodes' | 'canvas';
  x: number;
  y: number;
  nodeIds: string[];
  primaryLabel?: string;
}

export function GraphContextMenu({
  menu,
  hasPinnedOffsets = false,
  canImportFolder = true,
  onClose,
  onStartChat,
  onFindPath,
  onQuickConnectPair,
  onReorganize,
  onGroupProject,
  onFocusSubgraph,
  onExportMarkdown,
  onArchive,
  onDelete,
  onCreateNode,
  onSelectAll,
  onFitCanvas,
  onResetPositions,
  onExportPng,
  onStartFolderImport,
}: {
  menu: GraphContextMenuState | null;
  hasPinnedOffsets?: boolean;
  canImportFolder?: boolean;
  onClose: () => void;
  onStartChat: (ids: string[]) => void;
  onFindPath?: (ids: [string, string]) => void;
  onQuickConnectPair?: (ids: [string, string]) => void;
  onReorganize: (ids: string[]) => void;
  onGroupProject: (ids: string[]) => void;
  onFocusSubgraph: (ids: string[]) => void;
  onExportMarkdown: (ids: string[]) => void;
  onArchive: (ids: string[]) => void;
  onDelete: (ids: string[]) => void;
  onCreateNode: () => void;
  onSelectAll: () => void;
  onFitCanvas: () => void;
  onResetPositions: () => void;
  onExportPng?: () => void;
  onStartFolderImport?: () => void;
}) {
  useEffect(() => {
    if (!menu) return;
    const onPointerDown = (e: MouseEvent) => {
      if ((e.target as HTMLElement | null)?.closest('.graph-context-menu')) return;
      onClose();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    const onScroll = () => onClose();
    window.addEventListener('mousedown', onPointerDown, true);
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('wheel', onScroll, { passive: true });
    window.addEventListener('resize', onClose);
    return () => {
      window.removeEventListener('mousedown', onPointerDown, true);
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('wheel', onScroll);
      window.removeEventListener('resize', onClose);
    };
  }, [menu, onClose]);

  if (!menu) return null;

  const vw = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 800;
  const estWidth = 236;
  const estHeight = menu.target === 'nodes' ? (menu.nodeIds.length === 2 ? 386 : 316) : 254;
  const pos = clampContextMenuPosition(menu.x, menu.y, estWidth, estHeight, vw, vh);

  const count = menu.nodeIds.length;
  const headerText =
    menu.target === 'nodes'
      ? count > 1
        ? `已选 ${count} 个图谱节点`
        : menu.primaryLabel || '当前节点'
      : '图谱画布操作';

  const run = (fn: () => void) => {
    onClose();
    fn();
  };

  const content = (
    <div
      className="graph-context-menu"
      data-testid="graph-context-menu"
      data-menu-target={menu.target}
      role="menu"
      aria-label={headerText}
      style={{ left: `${pos.left}px`, top: `${pos.top}px` }}
      onContextMenu={e => e.preventDefault()}
    >
      <div className="graph-context-menu-head">{headerText}</div>
      {menu.target === 'nodes' ? (
        <>
          {count === 2 && onFindPath && (
            <button type="button" role="menuitem" onClick={() => run(() => onFindPath([menu.nodeIds[0], menu.nodeIds[1]]))}>
              <Route size={14} strokeWidth={1.85} aria-hidden="true" />
              <span>查找路径</span>
            </button>
          )}
          {count === 2 && onQuickConnectPair && (
            <button type="button" role="menuitem" onClick={() => run(() => onQuickConnectPair([menu.nodeIds[0], menu.nodeIds[1]]))}>
              <Link2 size={14} strokeWidth={1.85} aria-hidden="true" />
              <span>建立关联（连接 2 个节点）</span>
            </button>
          )}
          {count === 2 && (onFindPath || onQuickConnectPair) && <div className="graph-context-menu-sep" role="separator" />}
          <button type="button" role="menuitem" onClick={() => run(() => onStartChat(menu.nodeIds))}>
            <MessageSquarePlus size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>基于所选内容新开会话</span>
          </button>
          <button type="button" role="menuitem" onClick={() => run(() => onReorganize(menu.nodeIds))}>
            <Sparkles size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>重新整理所选内容</span>
          </button>
          <button type="button" role="menuitem" onClick={() => run(() => onGroupProject(menu.nodeIds))}>
            <FolderInput size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>归入同一项目</span>
          </button>
          <button type="button" role="menuitem" onClick={() => run(() => onFocusSubgraph(menu.nodeIds))}>
            <Focus size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>以此为核心展开图谱</span>
          </button>
          <div className="graph-context-menu-sep" role="separator" />
          <button type="button" role="menuitem" onClick={() => run(() => onExportMarkdown(menu.nodeIds))}>
            <FileDown size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>导出所选为 Markdown</span>
          </button>
          <button type="button" role="menuitem" onClick={() => run(() => onArchive(menu.nodeIds))}>
            <Archive size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>归档所选内容</span>
          </button>
          <div className="graph-context-menu-sep" role="separator" />
          <button
            type="button"
            role="menuitem"
            className="is-danger"
            onClick={() => run(() => onDelete(menu.nodeIds))}
          >
            <Trash2 size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>删除所选内容{count > 1 ? ` (${count})` : ''}</span>
          </button>
        </>
      ) : (
        <>
          <button type="button" role="menuitem" onClick={() => run(onCreateNode)}>
            <Plus size={14} strokeWidth={1.9} aria-hidden="true" />
            <span>新建节点</span>
          </button>
          <button type="button" role="menuitem" onClick={() => run(onSelectAll)}>
            <CheckSquare size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>全选节点</span>
            <kbd>Ctrl+A</kbd>
          </button>
          <button type="button" role="menuitem" onClick={() => run(onFitCanvas)}>
            <Maximize2 size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>适配画布</span>
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={!hasPinnedOffsets}
            onClick={() => run(onResetPositions)}
          >
            <RotateCcw size={14} strokeWidth={1.85} aria-hidden="true" />
            <span>重置节点位置</span>
          </button>
          {onExportPng && (
            <button type="button" role="menuitem" onClick={() => run(onExportPng)}>
              <ImageDown size={14} strokeWidth={1.85} aria-hidden="true" />
              <span>导出当前画布为 PNG</span>
            </button>
          )}
          {canImportFolder && onStartFolderImport && (
            <>
              <div className="graph-context-menu-sep" role="separator" />
              <button type="button" role="menuitem" onClick={() => run(onStartFolderImport)}>
                <FolderKanban size={14} strokeWidth={1.85} aria-hidden="true" />
                <span>智能导入文件夹</span>
              </button>
            </>
          )}
        </>
      )}
    </div>
  );

  if (typeof document === 'undefined') return content;
  return createPortal(content, document.body);
}
