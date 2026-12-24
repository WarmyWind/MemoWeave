import type { NodeBox } from './layout';

export interface Rect {
  id: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface RoutedEdge {
  d: string;
  labelX: number;
  labelY: number;
  labelClear: boolean;
}

function rectAnchor(cx: number, cy: number, box: NodeBox, tx: number, ty: number): { x: number; y: number } {
  const dx = tx - cx;
  const dy = ty - cy;
  if (Math.abs(dx) < 0.001 && Math.abs(dy) < 0.001) return { x: cx, y: cy };
  const hw = box.width / 2 + 2;
  const hh = box.height / 2 + 2;
  const scaleX = Math.abs(dx) > 0.001 ? hw / Math.abs(dx) : Infinity;
  const scaleY = Math.abs(dy) > 0.001 ? hh / Math.abs(dy) : Infinity;
  const t = Math.min(scaleX, scaleY);
  return { x: cx + dx * t, y: cy + dy * t };
}

function pointInRect(px: number, py: number, r: Rect, padX = 10, padY = padX): boolean {
  return (
    px >= r.x - r.w / 2 - padX &&
    px <= r.x + r.w / 2 + padX &&
    py >= r.y - r.h / 2 - padY &&
    py <= r.y + r.h / 2 + padY
  );
}

function rectClearance(px: number, py: number, r: Rect, pillHW = 24, pillHH = 11): number {
  const dx = Math.abs(px - r.x) - (r.w / 2 + pillHW);
  const dy = Math.abs(py - r.y) - (r.h / 2 + pillHH);
  return Math.max(dx, dy);
}

function quadPoint(
  p0: { x: number; y: number },
  c: { x: number; y: number },
  p1: { x: number; y: number },
  t: number,
): { x: number; y: number } {
  const u = 1 - t;
  return {
    x: u * u * p0.x + 2 * u * t * c.x + t * t * p1.x,
    y: u * u * p0.y + 2 * u * t * c.y + t * t * p1.y,
  };
}

export function routeCurvedEdge(
  fromId: string,
  toId: string,
  pFrom: { x: number; y: number },
  bFrom: NodeBox,
  pTo: { x: number; y: number },
  bTo: NodeBox,
  obstacles: readonly Rect[],
  flowMode: boolean,
): RoutedEdge {
  const dx = pTo.x - pFrom.x;
  const dy = pTo.y - pFrom.y;
  const dist = Math.hypot(dx, dy) || 1;
  const nx = -dy / dist;
  const ny = dx / dist;

  const midX = (pFrom.x + pTo.x) / 2;
  const midY = (pFrom.y + pTo.y) / 2;

  const candidates = flowMode ? [0, 28, -28, 60, -60] : [22, -22, 54, -54, 92, -92, 0];
  let bestBend = candidates[0];
  let bestPenalty = Infinity;

  for (const bend of candidates) {
    const cx = midX + nx * bend;
    const cy = midY + ny * bend;
    const start = rectAnchor(pFrom.x, pFrom.y, bFrom, cx, cy);
    const end = rectAnchor(pTo.x, pTo.y, bTo, cx, cy);
    let penalty = Math.abs(bend) * 0.015;
    for (const r of obstacles) {
      if (r.id === fromId || r.id === toId) continue;
      for (const t of [0.25, 0.5, 0.75]) {
        const pt = quadPoint(start, { x: cx, y: cy }, end, t);
        if (pointInRect(pt.x, pt.y, r, 10)) penalty += 100;
      }
    }
    if (penalty < bestPenalty) {
      bestPenalty = penalty;
      bestBend = bend;
      if (penalty < 1) break;
    }
  }

  const cx = midX + nx * bestBend;
  const cy = midY + ny * bestBend;
  const start = rectAnchor(pFrom.x, pFrom.y, bFrom, cx, cy);
  const end = rectAnchor(pTo.x, pTo.y, bTo, cx, cy);
  const midCurve = quadPoint(start, { x: cx, y: cy }, end, 0.5);
  const straightMid = {
    x: (start.x + end.x) / 2,
    y: (start.y + end.y) / 2,
  };

  // Pick a strictly collision-free label anchor outside ALL node bounding boxes (including endpoints!)
  const labelCandidates = [
    midCurve,
    straightMid,
    quadPoint(start, { x: cx, y: cy }, end, 0.36),
    quadPoint(start, { x: cx, y: cy }, end, 0.64),
    quadPoint(start, { x: cx, y: cy }, end, 0.28),
    quadPoint(start, { x: cx, y: cy }, end, 0.72),
    { x: straightMid.x + nx * 24, y: straightMid.y + ny * 24 },
    { x: straightMid.x - nx * 24, y: straightMid.y - ny * 24 },
    { x: midCurve.x + nx * 28, y: midCurve.y + ny * 28 },
    { x: midCurve.x - nx * 28, y: midCurve.y - ny * 28 },
    { x: straightMid.x + nx * 40, y: straightMid.y + ny * 40 },
    { x: straightMid.x - nx * 40, y: straightMid.y - ny * 40 },
    { x: midCurve.x + nx * 44, y: midCurve.y + ny * 44 },
    { x: midCurve.x - nx * 44, y: midCurve.y - ny * 44 },
  ];
  let labelPt = straightMid;
  let labelClear = false;
  for (const cand of labelCandidates) {
    // Pill half-width ~28px + margin, half-height ~13px + margin -> padX=34, padY=17
    const hits = obstacles.some(r => pointInRect(cand.x, cand.y, r, 34, 17));
    if (!hits) {
      labelPt = cand;
      labelClear = true;
      break;
    }
  }
  if (!labelClear && obstacles.length > 0) {
    // Tight cluster fallback (e.g. shortest-path edge between nearby cards):
    // choose the candidate with maximum minimum clearance from every node card so
    // pills sit centered in the open gap instead of tucking under a card border.
    let bestClearance = -Infinity;
    for (const cand of labelCandidates) {
      let minClear = Infinity;
      for (const r of obstacles) {
        const c = rectClearance(cand.x, cand.y, r, 24, 11);
        if (c < minClear) minClear = c;
      }
      if (minClear > bestClearance) {
        bestClearance = minClear;
        labelPt = cand;
      }
    }
  }

  return {
    d: `M ${start.x.toFixed(1)} ${start.y.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${end.x.toFixed(1)} ${end.y.toFixed(1)}`,
    labelX: labelPt.x,
    labelY: labelPt.y,
    labelClear,
  };
}
