export interface GraphCameraPose {
  scale: number;
  tx: number;
  ty: number;
}

/** Smooth critically-damped cubic ease-out curve (no overshoot jitter on text/SVG). */
export function easeOutCubic(t: number): number {
  const clamped = Math.max(0, Math.min(1, t));
  const inv = 1 - clamped;
  return 1 - inv * inv * inv;
}

/** Interpolates between two Graph camera poses at progress `t` in [0, 1]. */
export function interpolateCameraPose(
  from: GraphCameraPose,
  to: GraphCameraPose,
  t: number,
): GraphCameraPose {
  const k = easeOutCubic(t);
  return {
    scale: from.scale + (to.scale - from.scale) * k,
    tx: from.tx + (to.tx - from.tx) * k,
    ty: from.ty + (to.ty - from.ty) * k,
  };
}

/** Returns true when two camera poses are visually indistinguishable. */
export function cameraNearlyEqual(a: GraphCameraPose, b: GraphCameraPose): boolean {
  return (
    Math.abs(a.scale - b.scale) < 0.002 &&
    Math.abs(a.tx - b.tx) < 0.5 &&
    Math.abs(a.ty - b.ty) < 0.5
  );
}

/**
 * Returns true when a world coordinate already sits comfortably inside the viewport
 * with at least `marginPx` breathing room from every edge.
 */
export function isWorldPointComfortablyVisible(
  pos: { x: number; y: number },
  cam: GraphCameraPose,
  viewportW: number,
  viewportH: number,
  marginPx = 96,
): boolean {
  if (viewportW <= 0 || viewportH <= 0) return true;
  const sx = pos.x * cam.scale + cam.tx;
  const sy = pos.y * cam.scale + cam.ty;
  const mx = Math.min(marginPx, viewportW * 0.25);
  const my = Math.min(marginPx, viewportH * 0.25);
  return sx >= mx && sx <= viewportW - mx && sy >= my && sy <= viewportH - my;
}

/**
 * Computes a smooth fly-to camera pose centering `pos` in the viewport.
 * Preserves the user's current zoom when already comfortable, gently zooms in
 * if zoomed far out, and clamps within [minScale, maxScale] to avoid jarring jumps.
 */
export function computeFocusNodePose(
  pos: { x: number; y: number },
  currentCam: GraphCameraPose,
  viewportW: number,
  viewportH: number,
  opts?: { minScale?: number; maxScale?: number },
): GraphCameraPose {
  const minScale = opts?.minScale ?? 0.92;
  const maxScale = opts?.maxScale ?? 1.45;
  const targetScale = Math.max(minScale, Math.min(maxScale, currentCam.scale));
  return {
    scale: targetScale,
    tx: viewportW / 2 - pos.x * targetScale,
    ty: viewportH / 2 - pos.y * targetScale,
  };
}
