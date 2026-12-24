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
