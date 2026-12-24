import {
  Fragment, useEffect, useMemo, useRef, useState,
  type Key, type ReactNode, type RefObject,
} from 'react';
import {
  computeVirtualWindow,
  VIRTUAL_LIST_THRESHOLD,
  type VirtualWindowRange,
} from './virtualWindowMath';

export {
  computeVirtualWindow,
  VIRTUAL_LIST_THRESHOLD,
  type VirtualWindowInput,
  type VirtualWindowRange,
} from './virtualWindowMath';

export function useVirtualWindow({
  itemCount,
  scrollContainerRef,
  listRef,
  estimatedItemHeight,
  gap = 0,
  overscan = 4,
  threshold = VIRTUAL_LIST_THRESHOLD,
}: {
  itemCount: number;
  scrollContainerRef: RefObject<HTMLElement | null>;
  listRef: RefObject<HTMLElement | null>;
  estimatedItemHeight: number;
  gap?: number;
  overscan?: number;
  threshold?: number;
}): VirtualWindowRange {
  const active = itemCount > threshold;
  const [metrics, setMetrics] = useState({ scrollTop: 0, viewportHeight: 640 });

  useEffect(() => {
    if (!active) return;
    const scroller = scrollContainerRef.current;
    if (!scroller) return;

    let rafId = 0;
    const sync = () => {
      rafId = 0;
      const listEl = listRef.current;
      let offsetTop = 0;
      if (listEl) {
        offsetTop = Math.max(
          0,
          listEl.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop,
        );
      }
      const nextScroll = Math.max(0, scroller.scrollTop - offsetTop);
      const nextHeight = scroller.clientHeight || 640;
      setMetrics(prev => (
        Math.abs(prev.scrollTop - nextScroll) < 4 && prev.viewportHeight === nextHeight
          ? prev
          : { scrollTop: nextScroll, viewportHeight: nextHeight }
      ));
    };

    const schedule = () => {
      if (!rafId) rafId = window.requestAnimationFrame(sync);
    };

    sync();
    scroller.addEventListener('scroll', schedule, { passive: true });
    const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(schedule) : null;
    ro?.observe(scroller);
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
      scroller.removeEventListener('scroll', schedule);
      ro?.disconnect();
    };
  }, [active, scrollContainerRef, listRef]);

  return useMemo(
    () => computeVirtualWindow({
      itemCount,
      scrollTop: metrics.scrollTop,
      viewportHeight: metrics.viewportHeight,
      estimatedItemHeight,
      gap,
      overscan,
      threshold,
    }),
    [itemCount, metrics.scrollTop, metrics.viewportHeight, estimatedItemHeight, gap, overscan, threshold],
  );
}

export function VirtualList<T>({
  items,
  scrollContainerRef,
  estimatedItemHeight,
  gap = 0,
  overscan = 4,
  threshold = VIRTUAL_LIST_THRESHOLD,
  className,
  ariaLabel,
  getItemKey,
  renderItem,
}: {
  items: readonly T[];
  scrollContainerRef: RefObject<HTMLElement | null>;
  estimatedItemHeight: number;
  gap?: number;
  overscan?: number;
  threshold?: number;
  className?: string;
  ariaLabel?: string;
  getItemKey: (item: T, index: number) => Key;
  renderItem: (item: T, index: number) => ReactNode;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  const win = useVirtualWindow({
    itemCount: items.length,
    scrollContainerRef,
    listRef,
    estimatedItemHeight,
    gap,
    overscan,
    threshold,
  });

  const visibleItems = win.virtualized ? items.slice(win.startIndex, win.endIndex) : items;
  const topH = Math.max(0, win.topSpacer - gap);
  const bottomH = Math.max(0, win.bottomSpacer - gap);

  return (
    <div
      ref={listRef}
      className={className}
      aria-label={ariaLabel}
      data-virtualized={win.virtualized ? 'true' : undefined}
    >
      {win.virtualized && topH > 0 && (
        <div className="mw-virtual-spacer" style={{ height: `${topH}px`, flexShrink: 0 }} aria-hidden="true" />
      )}
      {visibleItems.map((item, offset) => {
        const index = win.startIndex + offset;
        return (
          <Fragment key={getItemKey(item, index)}>
            {renderItem(item, index)}
          </Fragment>
        );
      })}
      {win.virtualized && bottomH > 0 && (
        <div className="mw-virtual-spacer" style={{ height: `${bottomH}px`, flexShrink: 0 }} aria-hidden="true" />
      )}
    </div>
  );
}
