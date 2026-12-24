export const VIRTUAL_LIST_THRESHOLD = 40;

export interface VirtualWindowInput {
  itemCount: number;
  scrollTop: number;
  viewportHeight: number;
  estimatedItemHeight: number;
  gap?: number;
  overscan?: number;
  threshold?: number;
}

export interface VirtualWindowRange {
  virtualized: boolean;
  startIndex: number;
  endIndex: number;
  topSpacer: number;
  bottomSpacer: number;
  totalHeight: number;
  renderedCount: number;
}

export function computeVirtualWindow(input: VirtualWindowInput): VirtualWindowRange {
  const count = Math.max(0, Math.floor(input.itemCount));
  const rowHeight = Math.max(1, input.estimatedItemHeight);
  const gap = Math.max(0, input.gap ?? 0);
  const overscan = Math.max(0, Math.floor(input.overscan ?? 4));
  const threshold = Math.max(0, Math.floor(input.threshold ?? VIRTUAL_LIST_THRESHOLD));
  const stride = rowHeight + gap;
  const totalHeight = count === 0 ? 0 : count * stride - gap;

  if (count <= threshold) {
    return {
      virtualized: false,
      startIndex: 0,
      endIndex: count,
      topSpacer: 0,
      bottomSpacer: 0,
      totalHeight,
      renderedCount: count,
    };
  }

  const clampedScroll = Math.max(0, Math.min(input.scrollTop, Math.max(0, totalHeight - 1)));
  const safeViewport = Math.max(stride, input.viewportHeight);
  const rawStart = Math.floor(clampedScroll / stride);
  const visibleRows = Math.ceil(safeViewport / stride) + 1;
  const startIndex = Math.max(0, Math.min(count, rawStart - overscan));
  const endIndex = Math.max(startIndex, Math.min(count, rawStart + visibleRows + overscan));
  const topSpacer = startIndex * stride;
  const bottomSpacer = Math.max(0, (count - endIndex) * stride);

  return {
    virtualized: true,
    startIndex,
    endIndex,
    topSpacer,
    bottomSpacer,
    totalHeight,
    renderedCount: endIndex - startIndex,
  };
}
