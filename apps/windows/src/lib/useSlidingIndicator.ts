import { useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from 'react';

export interface SlidingIndicatorRect {
  x: number;
  y: number;
  width: number;
  height: number;
  ready: boolean;
  animate: boolean;
}

/**
 * Computes GPU-accelerated sliding pill coordinates (`translate3d` + exact size)
 * for any segmented control, tab bar, or vertical nav rail.
 * Skips animation on first mount so there is zero initial layout flash.
 */
export function useSlidingIndicator(
  containerRef: RefObject<HTMLElement | null>,
  activeSelector: string,
  deps: ReadonlyArray<unknown>,
  axis: 'x' | 'y' = 'x',
): CSSProperties {
  const [rect, setRect] = useState<SlidingIndicatorRect>({
    x: 0,
    y: 0,
    width: 0,
    height: 0,
    ready: false,
    animate: false,
  });
  const mountedOnceRef = useRef(false);

  useLayoutEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const measure = (allowAnimate: boolean) => {
      const target = container.querySelector<HTMLElement>(activeSelector);
      if (!target || target.offsetWidth === 0 || target.offsetHeight === 0) {
        setRect(prev => (prev.ready ? { ...prev, ready: false } : prev));
        return;
      }
      const nextX = target.offsetLeft;
      const nextY = target.offsetTop;
      const nextW = target.offsetWidth;
      const nextH = target.offsetHeight;
      setRect(prev => {
        if (
          prev.ready &&
          prev.x === nextX &&
          prev.y === nextY &&
          prev.width === nextW &&
          prev.height === nextH
        ) {
          return prev;
        }
        return {
          x: nextX,
          y: nextY,
          width: nextW,
          height: nextH,
          ready: true,
          animate: allowAnimate && prev.ready,
        };
      });
    };

    measure(mountedOnceRef.current);
    mountedOnceRef.current = true;

    const ro = typeof ResizeObserver !== 'undefined'
      ? new ResizeObserver(() => measure(false))
      : null;
    ro?.observe(container);
    const onResize = () => measure(false);
    window.addEventListener('resize', onResize);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', onResize);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  if (!rect.ready) {
    return { opacity: 0, pointerEvents: 'none' };
  }

  const transform =
    axis === 'y'
      ? `translate3d(0, ${rect.y}px, 0)`
      : `translate3d(${rect.x}px, 0, 0)`;

  return {
    opacity: 1,
    transform,
    width: axis === 'x' ? `${rect.width}px` : undefined,
    height: axis === 'y' ? `${rect.height}px` : undefined,
    transition: rect.animate
      ? 'transform 240ms cubic-bezier(0.22, 1, 0.36, 1), width 240ms cubic-bezier(0.22, 1, 0.36, 1), height 240ms cubic-bezier(0.22, 1, 0.36, 1), opacity 160ms ease'
      : 'none',
  };
}
