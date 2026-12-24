import { GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, type NodeBox } from './layout';

export interface Point2D {
  x: number;
  y: number;
}

export interface ScreenRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
  width: number;
  height: number;
}

export interface WorldRect {
  minX: number;
  maxX: number;
  minY: number;
  maxY: number;
}

export type PinnedOffsetsMap = Record<string, Point2D>;

const STORAGE_PREFIX = 'mw.graph.pinned.v1.';

export function normalizeRect(start: Point2D, end: Point2D): ScreenRect {
  const left = Math.min(start.x, end.x);
  const right = Math.max(start.x, end.x);
  const top = Math.min(start.y, end.y);
  const bottom = Math.max(start.y, end.y);
  return {
    left,
    top,
    right,
    bottom,
    width: right - left,
    height: bottom - top,
  };
}

export function screenRectToWorldRect(
  rect: ScreenRect,
  cam: { scale: number; tx: number; ty: number },
): WorldRect {
  const inv = 1 / Math.max(0.05, cam.scale);
  return {
    minX: (rect.left - cam.tx) * inv,
    maxX: (rect.right - cam.tx) * inv,
    minY: (rect.top - cam.ty) * inv,
    maxY: (rect.bottom - cam.ty) * inv,
  };
}

export function findNodesInWorldRect(
  nodes: readonly { id: string }[],
  positions: ReadonlyMap<string, Point2D>,
  sizes: ReadonlyMap<string, NodeBox>,
  worldRect: WorldRect,
): string[] {
  const hits: string[] = [];
  for (const node of nodes) {
    const pos = positions.get(node.id);
    if (!pos) continue;
    const box = sizes.get(node.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
    const hw = box.width / 2;
    const hh = box.height / 2;
    if (
      pos.x + hw >= worldRect.minX &&
      pos.x - hw <= worldRect.maxX &&
      pos.y + hh >= worldRect.minY &&
      pos.y - hh <= worldRect.maxY
    ) {
      hits.push(node.id);
    }
  }
  return hits;
}

export function toggleNodeSelection(
  current: ReadonlySet<string>,
  nodeId: string,
): Set<string> {
  const next = new Set(current);
  if (next.has(nodeId)) next.delete(nodeId);
  else next.add(nodeId);
  return next;
}

export function mergeMarqueeSelection(
  current: ReadonlySet<string>,
  hitIds: readonly string[],
  additive: boolean,
): Set<string> {
  if (!additive) return new Set(hitIds);
  const next = new Set(current);
  for (const id of hitIds) next.add(id);
  return next;
}

export function selectAllVisibleNodes(nodes: readonly { id: string }[]): Set<string> {
  return new Set(nodes.map(n => n.id));
}

export function applyPinnedOffsets(
  basePositions: ReadonlyMap<string, Point2D>,
  pinnedOffsets: PinnedOffsetsMap,
  liveDrag?: { ids: ReadonlySet<string>; dx: number; dy: number } | null,
): Map<string, Point2D> {
  const hasPins = Object.keys(pinnedOffsets).length > 0;
  const hasDrag = Boolean(liveDrag && liveDrag.ids.size > 0 && (liveDrag.dx !== 0 || liveDrag.dy !== 0));
  if (!hasPins && !hasDrag) return new Map(basePositions);

  const merged = new Map<string, Point2D>();
  for (const [id, pos] of basePositions.entries()) {
    const pin = pinnedOffsets[id];
    const drag = liveDrag && liveDrag.ids.has(id) ? liveDrag : null;
    const x = pos.x + (pin?.x ?? 0) + (drag?.dx ?? 0);
    const y = pos.y + (pin?.y ?? 0) + (drag?.dy ?? 0);
    merged.set(id, { x, y });
  }
  return merged;
}

export function translateSelectedOffsets(
  current: PinnedOffsetsMap,
  movingIds: Iterable<string>,
  deltaWorldX: number,
  deltaWorldY: number,
): PinnedOffsetsMap {
  if (deltaWorldX === 0 && deltaWorldY === 0) return current;
  const next: PinnedOffsetsMap = { ...current };
  for (const id of movingIds) {
    const prev = next[id] ?? { x: 0, y: 0 };
    next[id] = {
      x: Math.round((prev.x + deltaWorldX) * 10) / 10,
      y: Math.round((prev.y + deltaWorldY) * 10) / 10,
    };
  }
  return next;
}

export function clampContextMenuPosition(
  clientX: number,
  clientY: number,
  menuW: number,
  menuH: number,
  viewportW: number,
  viewportH: number,
  margin = 10,
): { left: number; top: number } {
  const maxLeft = Math.max(margin, viewportW - menuW - margin);
  const maxTop = Math.max(margin, viewportH - menuH - margin);
  return {
    left: Math.max(margin, Math.min(clientX, maxLeft)),
    top: Math.max(margin, Math.min(clientY, maxTop)),
  };
}

export function loadPinnedOffsets(layoutMode: string): PinnedOffsetsMap {
  try {
    if (typeof localStorage === 'undefined') return {};
    const raw = localStorage.getItem(`${STORAGE_PREFIX}${layoutMode}`);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object') return {};
    const clean: PinnedOffsetsMap = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (
        v &&
        typeof v === 'object' &&
        typeof (v as Point2D).x === 'number' &&
        typeof (v as Point2D).y === 'number' &&
        Number.isFinite((v as Point2D).x) &&
        Number.isFinite((v as Point2D).y)
      ) {
        clean[k] = { x: (v as Point2D).x, y: (v as Point2D).y };
      }
    }
    return clean;
  } catch {
    return {};
  }
}

export function savePinnedOffsets(layoutMode: string, offsets: PinnedOffsetsMap): void {
  try {
    if (typeof localStorage === 'undefined') return;
    if (Object.keys(offsets).length === 0) {
      localStorage.removeItem(`${STORAGE_PREFIX}${layoutMode}`);
    } else {
      localStorage.setItem(`${STORAGE_PREFIX}${layoutMode}`, JSON.stringify(offsets));
    }
  } catch {
    // ignore quota / privacy mode errors
  }
}

export function clearPinnedOffsets(layoutMode: string): void {
  try {
    if (typeof localStorage === 'undefined') return;
    localStorage.removeItem(`${STORAGE_PREFIX}${layoutMode}`);
  } catch {
    // ignore
  }
}
