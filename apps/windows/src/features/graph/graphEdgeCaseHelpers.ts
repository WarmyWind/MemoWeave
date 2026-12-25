export type GraphFloatingBarMode = 'single' | 'multi' | 'none';

/**
 * Guarantees strict mutual exclusion between GraphSingleNodeBar, GraphSelectionBar,
 * and active marquee box-selection drags so floating toolbars never overlap.
 */
export function resolveGraphFloatingBarMode(input: {
  isList: boolean;
  selectedCount: number;
  hasChosenNode: boolean;
  marqueeActive: boolean;
}): GraphFloatingBarMode {
  if (input.isList || input.marqueeActive) return 'none';
  if (input.selectedCount >= 2) return 'multi';
  if (input.selectedCount === 1 && input.hasChosenNode) return 'single';
  return 'none';
}

/**
 * Computes camera translation delta when the graph canvas viewport resizes
 * (e.g., opening or closing GraphInspectorDrawer) so the world center stays visually anchored.
 */
export function computeDrawerResizeCameraShift(
  prevW: number,
  nextW: number,
  prevH: number,
  nextH: number,
): { dx: number; dy: number } {
  if (prevW <= 0 || nextW <= 0 || prevH <= 0 || nextH <= 0) {
    return { dx: 0, dy: 0 };
  }
  return {
    dx: (nextW - prevW) / 2,
    dy: (nextH - prevH) / 2,
  };
}

export function formatUndoRedoToast(
  direction: 'undo' | 'redo',
  humanLabel: string,
  remainingDepth?: number,
): string {
  const verb = direction === 'undo' ? '已撤销' : '已重做';
  const clean = humanLabel.trim() || '上一步图谱编辑';
  if (typeof remainingDepth === 'number' && remainingDepth > 0) {
    return `${verb}：${clean}（还可${direction === 'undo' ? '撤销' : '重做'} ${remainingDepth} 步）`;
  }
  return `${verb}：${clean}`;
}
