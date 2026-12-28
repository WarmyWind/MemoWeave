import type { GraphNode, MemoryGraph } from '../../bridge';

export const GRAPH_NODE_WIDTH = 166;
export const GRAPH_NODE_HEIGHT = 76;
export const MAX_GRAPH_LAYOUT_NODES = 2000;

export type GraphLayoutMode = 'overview' | 'ego' | 'focus' | 'flow' | 'hierarchy' | 'cluster' | 'grid';

export interface NodeBox {
  width: number;
  height: number;
}

export interface GraphLane {
  id: string;
  label: string;
  y: number;
}

export interface GraphLayout {
  positions: Map<string, { x: number; y: number }>;
  sizes: Map<string, NodeBox>;
  width: number;
  height: number;
  lanes?: GraphLane[];
}

const SOURCE_KINDS = new Set(['document', 'audio', 'transcript', 'image', 'source', 'observation']);

export function nodeBoxSize(
  node: GraphNode,
  mode: GraphLayoutMode,
  isFocal: boolean,
): NodeBox {
  if (mode === 'grid') return { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
  if (mode === 'overview') return { width: 224, height: 100 };
  if (isFocal && (mode === 'ego' || mode === 'focus')) return { width: 190, height: 84 };
  if (node.kind === 'person') return { width: 152, height: 58 };
  if (node.kind === 'project') return { width: 178, height: 78 };
  if (node.kind === 'event' || node.kind === 'observation' || node.kind === 'decision') return { width: 174, height: 76 };
  return { width: 174, height: 84 };
}

function relaxOverlaps(
  ids: readonly string[],
  positions: Map<string, { x: number; y: number }>,
  sizes: ReadonlyMap<string, NodeBox>,
  fixedId?: string,
  minGapX = 26,
  minGapY = 22,
  iterations = 56,
  aspectRatio = 1.6,
) {
  // Bias overlap resolution horizontally according to container aspect ratio so wide
  // rectangular cards spread out into a balanced landscape constellation instead of a vertical pillar!
  const aspectBias = Math.max(1.2, Math.min(2.2, aspectRatio));
  for (let step = 0; step < iterations; step += 1) {
    let moved = false;
    for (let i = 0; i < ids.length; i += 1) {
      for (let j = i + 1; j < ids.length; j += 1) {
        const aId = ids[i];
        const bId = ids[j];
        const aPos = positions.get(aId)!;
        const bPos = positions.get(bId)!;
        const aBox = sizes.get(aId)!;
        const bBox = sizes.get(bId)!;
        const needX = (aBox.width + bBox.width) / 2 + minGapX;
        const needY = (aBox.height + bBox.height) / 2 + minGapY;
        const dx = bPos.x - aPos.x;
        const dy = bPos.y - aPos.y;
        const overlapX = needX - Math.abs(dx);
        const overlapY = needY - Math.abs(dy);
        if (overlapX > 0 && overlapY > 0) {
          moved = true;
          const normX = overlapX / (needX * aspectBias);
          const normY = overlapY / needY;
          const pushX = normX <= normY;
          const vx = dx === 0 && dy === 0 ? ((i + j) % 2 === 0 ? 1 : -1) : dx;
          const vy = dy === 0 ? ((i + j) % 2 === 0 ? 1 : -1) : dy;
          if (pushX) {
            const sign = vx >= 0 ? 1 : -1;
            const shift = overlapX * 0.54;
            if (aId === fixedId) bPos.x += sign * shift * 2;
            else if (bId === fixedId) aPos.x -= sign * shift * 2;
            else {
              aPos.x -= sign * shift;
              bPos.x += sign * shift;
            }
          } else {
            const sign = vy >= 0 ? 1 : -1;
            const shift = overlapY * 0.54;
            if (aId === fixedId) bPos.y += sign * shift * 2;
            else if (bId === fixedId) aPos.y -= sign * shift * 2;
            else {
              aPos.y -= sign * shift;
              bPos.y += sign * shift;
            }
          }
        }
      }
    }
    if (!moved) break;
  }
}

function finalizeLayout(
  positions: Map<string, { x: number; y: number }>,
  sizes: Map<string, NodeBox>,
  lanes?: GraphLane[],
): GraphLayout {
  let minX = 0;
  let maxX = 0;
  let minY = 0;
  let maxY = 0;
  for (const [id, p] of positions.entries()) {
    const box = sizes.get(id)!;
    const hw = box.width / 2;
    const hh = box.height / 2;
    if (p.x - hw < minX) minX = p.x - hw;
    if (p.x + hw > maxX) maxX = p.x + hw;
    if (p.y - hh < minY) minY = p.y - hh;
    if (p.y + hh > maxY) maxY = p.y + hh;
  }
  const width = Math.max(1100, maxX - minX + 180);
  const height = Math.max(720, maxY - minY + 180);
  const offsetX = (width - minX - maxX) / 2;
  const offsetY = (height - minY - maxY) / 2;
  for (const point of positions.values()) {
    point.x += offsetX;
    point.y += offsetY;
  }
  const shiftedLanes = lanes?.map(lane => ({ ...lane, y: lane.y + offsetY }));
  return { positions, sizes, width, height, lanes: shiftedLanes };
}

function compareNodes(left: GraphNode, right: GraphNode): number {
  return (left.time_label ?? '').localeCompare(right.time_label ?? '')
    || left.kind.localeCompare(right.kind)
    || left.label.localeCompare(right.label, 'zh-CN')
    || left.id.localeCompare(right.id);
}

function layoutGridSpiral(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  center: string | undefined,
  sizes: Map<string, NodeBox>,
): GraphLayout {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const neighbors = new Map(nodes.map(n => [n.id, new Set<string>()]));
  for (const edge of edges) {
    if (edge.from !== edge.to && byId.has(edge.from) && byId.has(edge.to)) {
      neighbors.get(edge.from)!.add(edge.to);
      neighbors.get(edge.to)!.add(edge.from);
    }
  }
  const compare = (a: string, b: string) => {
    const left = byId.get(a)!;
    const right = byId.get(b)!;
    return left.kind.localeCompare(right.kind)
      || left.label.localeCompare(right.label, 'zh-CN')
      || a.localeCompare(b);
  };
  const first = center && byId.has(center) ? center : [...byId.keys()].sort(compare)[0];
  const order: string[] = [];
  const seen = new Set<string>();
  for (const seed of [first, ...[...byId.keys()].sort(compare)]) {
    if (!seed || seen.has(seed)) continue;
    const queue = [seed];
    seen.add(seed);
    for (let i = 0; i < queue.length; i += 1) {
      const id = queue[i];
      order.push(id);
      for (const next of [...neighbors.get(id)!].sort(compare)) {
        if (!seen.has(next)) {
          seen.add(next);
          queue.push(next);
        }
      }
    }
  }
  const cells = [{ x: 0, y: 0 }];
  for (let ring = 1; cells.length < order.length; ring += 1) {
    const border: { x: number; y: number }[] = [];
    for (let x = -ring; x <= ring; x += 1) {
      border.push({ x, y: -ring }, { x, y: ring });
    }
    for (let y = -ring + 1; y <= ring - 1; y += 1) {
      border.push({ x: -ring, y }, { x: ring, y });
    }
    border.sort((a, b) => Math.atan2(a.x, -a.y) - Math.atan2(b.x, -b.y));
    cells.push(...border);
  }
  const positions = new Map(order.map((id, i) => [id, { x: cells[i].x * 224, y: cells[i].y * 132 }]));
  return finalizeLayout(positions, sizes);
}

function layoutOverview(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  sizes: Map<string, NodeBox>,
): GraphLayout {
  const degree = new Map<string, number>();
  for (const edge of edges) {
    if (edge.from === edge.to) continue;
    degree.set(edge.from, (degree.get(edge.from) ?? 0) + 1);
    degree.set(edge.to, (degree.get(edge.to) ?? 0) + 1);
  }
  const ordered = [...nodes].sort((a, b) => {
    const aUnassigned = a.id === 'overview:unassigned' ? 1 : 0;
    const bUnassigned = b.id === 'overview:unassigned' ? 1 : 0;
    if (aUnassigned !== bUnassigned) return aUnassigned - bUnassigned;
    return (degree.get(b.id) ?? 0) - (degree.get(a.id) ?? 0)
      || a.label.localeCompare(b.label, 'zh-CN');
  });
  const cols = ordered.length <= 2 ? ordered.length : ordered.length <= 6 ? 3 : 4;
  const stepX = 340;
  const stepY = 176;
  const positions = new Map<string, { x: number; y: number }>();
  ordered.forEach((node, index) => {
    const row = Math.floor(index / cols);
    const col = index % cols;
    const rowCount = Math.min(cols, ordered.length - row * cols);
    const rowOffset = ((rowCount - 1) * stepX) / 2;
    positions.set(node.id, { x: col * stepX - rowOffset, y: row * stepY });
  });
  return finalizeLayout(positions, sizes);
}

function distributeAngles(
  items: readonly GraphNode[],
  startDeg: number,
  endDeg: number,
): { node: GraphNode; angle: number }[] {
  if (!items.length) return [];
  const start = (startDeg * Math.PI) / 180;
  const end = (endDeg * Math.PI) / 180;
  if (items.length === 1) return [{ node: items[0], angle: (start + end) / 2 }];
  return items.map((node, index) => ({
    node,
    angle: start + ((end - start) * index) / (items.length - 1),
  }));
}

function layoutEgo(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  center: string | undefined,
  sizes: Map<string, NodeBox>,
  aspectRatio = 1.6,
): GraphLayout {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const neighbors = new Map<string, Set<string>>();
  for (const node of nodes) neighbors.set(node.id, new Set());
  for (const edge of edges) {
    if (edge.from !== edge.to && byId.has(edge.from) && byId.has(edge.to)) {
      neighbors.get(edge.from)!.add(edge.to);
      neighbors.get(edge.to)!.add(edge.from);
    }
  }
  const focalId = center && byId.has(center)
    ? center
    : [...nodes].sort((a, b) => {
      const score = (n: GraphNode) => (n.kind === 'project' ? 1000 : n.kind === 'event' ? 200 : 0)
        + (neighbors.get(n.id)?.size ?? 0) * 10;
      return score(b) - score(a) || compareNodes(a, b);
    })[0]?.id;

  const positions = new Map<string, { x: number; y: number }>();
  if (!focalId) return finalizeLayout(positions, sizes);
  positions.set(focalId, { x: 0, y: 0 });

  // Landscape elliptical ratio matching actual viewport aspect ratio (GTUI-R17-01)
  const clampedAspect = Math.max(1.25, Math.min(2.15, aspectRatio));
  const rxScale = Math.max(1.36, Math.min(2.05, clampedAspect * 0.98));
  const ryScale = 0.74;

  const ring1Ids = [...(neighbors.get(focalId) ?? [])].filter(id => id !== focalId);
  const ring1Set = new Set([focalId, ...ring1Ids]);
  const ring2Nodes = nodes.filter(n => !ring1Set.has(n.id));

  const ring1Nodes = ring1Ids.map(id => byId.get(id)!).sort(compareNodes);
  const people = ring1Nodes.filter(n => n.kind === 'person');
  const events = ring1Nodes.filter(n => n.kind === 'event');
  const goals = ring1Nodes.filter(n => ['task', 'fact', 'project', 'topic', 'decision', 'note'].includes(n.kind));
  const sources = ring1Nodes.filter(n => SOURCE_KINDS.has(n.kind));

  const placeRing = (items: readonly GraphNode[], rx: number, ry: number, startAngle = -Math.PI / 2) => {
    items.forEach((node, idx) => {
      const angle = startAngle + (2 * Math.PI * idx) / Math.max(1, items.length);
      positions.set(node.id, {
        x: Math.cos(angle) * rx,
        y: Math.sin(angle) * ry,
      });
    });
  };

  // Place concentric landscape ellipses so 15–60 nodes spread cleanly across 16:10 / 2560x1440 canvases!
  const nonFocalTotal = nodes.length - 1;
  if (nonFocalTotal >= 14) {
    // Group non-focal nodes semantically by ring distance & kind so related types sit in balanced landscape shells
    const orderedAll = [
      ...people,
      ...goals.filter(n => n.kind === 'project'),
      ...events,
      ...goals.filter(n => n.kind !== 'project'),
      ...sources,
      ...[...ring2Nodes].sort(compareNodes),
    ];
    const shellCaps = [10, 18, 26, 36];
    let cursor = 0;
    let shellIdx = 0;
    while (cursor < orderedAll.length) {
      const cap = shellCaps[Math.min(shellIdx, shellCaps.length - 1)];
      const remaining = orderedAll.length - cursor;
      const take = remaining <= cap + 3 ? remaining : cap;
      const chunk = orderedAll.slice(cursor, cursor + take);
      const baseR = 235 + shellIdx * 172;
      const rx = baseR * rxScale;
      const ry = baseR * ryScale;
      const stagger = shellIdx % 2 === 1 ? Math.PI / Math.max(6, chunk.length) : 0;
      placeRing(chunk, rx, ry, -Math.PI / 2 + stagger);
      cursor += take;
      shellIdx += 1;
    }
  } else {
    const populatedSectors = [people, events, goals, sources].filter(s => s.length > 0).length;
    const angleById = new Map<string, number>();
    let placedRing1: { node: GraphNode; angle: number }[] = [];
    if (populatedSectors <= 1 || ring1Nodes.length >= 10) {
      const ordered = [...people, ...events, ...goals, ...sources];
      placedRing1 = ordered.map((node, i) => ({
        node,
        angle: -Math.PI / 2 + (2 * Math.PI * i) / Math.max(1, ordered.length),
      }));
    } else {
      placedRing1 = [
        ...distributeAngles(people, -155, -70),
        ...distributeAngles(events, -48, 48),
        ...distributeAngles(goals, 70, 155),
        ...distributeAngles(sources, 165, 195),
      ];
    }

    const r1 = Math.max(210, Math.min(340, Math.ceil((placedRing1.length * 155) / (2 * Math.PI))));
    for (const { node, angle } of placedRing1) {
      angleById.set(node.id, angle);
      positions.set(node.id, {
        x: Math.cos(angle) * r1 * rxScale,
        y: Math.sin(angle) * r1 * ryScale,
      });
    }

    if (ring2Nodes.length > 0) {
      const r2 = r1 + 165;
      const sortedRing2 = [...ring2Nodes].sort(compareNodes);
      placeRing(sortedRing2, r2 * rxScale, r2 * ryScale, -Math.PI / 2 + Math.PI / Math.max(6, sortedRing2.length));
    }
  }

  const allIds = nodes.map(n => n.id);
  relaxOverlaps(allIds, positions, sizes, focalId, 24, 20, 72, clampedAspect);
  return finalizeLayout(positions, sizes);
}

function layoutFlow(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  center: string | undefined,
  sizes: Map<string, NodeBox>,
  aspectRatio = 1.6,
): GraphLayout {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const middleKinds = new Set(['event', 'observation', 'decision', 'task', 'note', 'fact']);
  const topKinds = new Set(['project', 'person', 'topic']);
  const middleNodes = nodes.filter(n => middleKinds.has(n.kind)).sort(compareNodes);
  const topNodes = nodes.filter(n => topKinds.has(n.kind)).sort(compareNodes);
  const bottomNodes = nodes.filter(n => !middleKinds.has(n.kind) && !topKinds.has(n.kind)).sort(compareNodes);

  if (!middleNodes.length && !bottomNodes.length) {
    return layoutEgo(nodes, edges, center, sizes, aspectRatio);
  }

  const neighbors = new Map<string, string[]>();
  for (const node of nodes) neighbors.set(node.id, []);
  for (const edge of edges) {
    if (edge.from !== edge.to && byId.has(edge.from) && byId.has(edge.to)) {
      neighbors.get(edge.from)!.push(edge.to);
      neighbors.get(edge.to)!.push(edge.from);
    }
  }

  const positions = new Map<string, { x: number; y: number }>();
  const gapX = 28;
  const rowGapY = 104;

  // Place a horizontal swimlane symmetrically centered around x=0 in clean balanced rows
  const placeCenteredBand = (bandNodes: GraphNode[], startY: number, dirY: 1 | -1, maxCols: number): number => {
    if (!bandNodes.length) return startY;
    const cols = Math.min(maxCols, Math.max(1, bandNodes.length));
    const rows = Math.ceil(bandNodes.length / cols);
    let furthestY = startY;
    for (let r = 0; r < rows; r += 1) {
      const chunk = bandNodes.slice(r * cols, (r + 1) * cols);
      const totalWidth = chunk.reduce((acc, n) => acc + (sizes.get(n.id)?.width ?? GRAPH_NODE_WIDTH), 0)
        + Math.max(0, chunk.length - 1) * gapX;
      let cursorX = -totalWidth / 2;
      const y = startY + dirY * r * rowGapY;
      furthestY = y;
      for (const n of chunk) {
        const w = sizes.get(n.id)?.width ?? GRAPH_NODE_WIDTH;
        positions.set(n.id, { x: cursorX + w / 2, y });
        cursorX += w + gapX;
      }
    }
    return furthestY;
  };

  // Aspect-ratio-aware column count so flow mode fills 960 / 1360 / 2560 canvases cleanly
  const aspectCols = aspectRatio >= 1.75 ? 8 : aspectRatio >= 1.38 ? 6 : 5;
  const maxCols = nodes.length <= 8 ? 4 : Math.min(aspectCols, Math.max(5, Math.ceil(Math.sqrt(nodes.length * aspectRatio))));
  const midBottomY = placeCenteredBand(middleNodes, 0, 1, Math.min(6, maxCols));

  // Sort top & bottom nodes by average X of their connected middle neighbors to minimize edge crossings
  const sortByNeighborX = (list: GraphNode[]) =>
    [...list].sort((a, b) => {
      const avg = (n: GraphNode) => {
        const xs = (neighbors.get(n.id) ?? []).map(id => positions.get(id)?.x).filter((v): v is number => v !== undefined);
        return xs.length ? xs.reduce((s, v) => s + v, 0) / xs.length : 0;
      };
      return avg(a) - avg(b) || compareNodes(a, b);
    });

  const topStartY = -144;
  const bottomStartY = middleNodes.length ? midBottomY + 144 : 0;
  const topFurthestY = topNodes.length ? placeCenteredBand(sortByNeighborX(topNodes), topStartY, -1, maxCols) : topStartY;
  if (bottomNodes.length) placeCenteredBand(sortByNeighborX(bottomNodes), bottomStartY, 1, maxCols);

  const lanes: GraphLane[] = [];
  if (topNodes.length) lanes.push({ id: 'anchors', label: '项目 · 主题 · 人物', y: topFurthestY - 56 });
  if (middleNodes.length) lanes.push({ id: 'events', label: '工作推进 · 决策 · 任务', y: -56 });
  if (bottomNodes.length) lanes.push({ id: 'outcomes', label: '底层文档 · 资料依据', y: bottomStartY - 56 });

  relaxOverlaps(nodes.map(n => n.id), positions, sizes, undefined, 24, 22, 36, aspectRatio);
  return finalizeLayout(positions, sizes, lanes);
}

function hierarchyBaseTier(kind: string): number {
  if (kind === 'project') return 0;
  if (kind === 'topic' || kind === 'person') return 1;
  if (['event', 'decision', 'task', 'note', 'fact'].includes(kind)) return 2;
  return 3;
}

function layoutHierarchy(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  sizes: Map<string, NodeBox>,
  aspectRatio = 1.6,
): GraphLayout {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const parents = new Map<string, Set<string>>();
  const children = new Map<string, Set<string>>();
  for (const n of nodes) {
    parents.set(n.id, new Set());
    children.set(n.id, new Set());
  }

  for (const edge of edges) {
    if (edge.from === edge.to || !byId.has(edge.from) || !byId.has(edge.to)) continue;
    const fromNode = byId.get(edge.from)!;
    const toNode = byId.get(edge.to)!;
    const rel = (edge.relation || '').toLowerCase();
    let parentId: string | null = null;
    let childId: string | null = null;
    if (rel === 'belongs_to' || rel === 'part_of' || rel === 'child_of' || rel === 'project') {
      parentId = edge.to;
      childId = edge.from;
    } else if (rel === 'contains' || rel === 'has_child' || rel === 'has_topic' || rel === 'has_document' || rel === 'parent_of') {
      parentId = edge.from;
      childId = edge.to;
    } else {
      const fromTier = hierarchyBaseTier(fromNode.kind);
      const toTier = hierarchyBaseTier(toNode.kind);
      if (fromTier < toTier) {
        parentId = edge.from;
        childId = edge.to;
      } else if (toTier < fromTier) {
        parentId = edge.to;
        childId = edge.from;
      }
    }
    if (parentId && childId) {
      parents.get(childId)!.add(parentId);
      children.get(parentId)!.add(childId);
    }
  }

  // Assign level per node: semantic tier refined by parent-child edges (preventing cycles)
  const levelById = new Map<string, number>();
  for (const n of nodes) {
    levelById.set(n.id, hierarchyBaseTier(n.kind));
  }
  for (let pass = 0; pass < 4; pass += 1) {
    let changed = false;
    for (const n of nodes) {
      const pIds = parents.get(n.id);
      if (!pIds || pIds.size === 0) continue;
      let maxParentLvl = -1;
      for (const pid of pIds) {
        const pl = levelById.get(pid) ?? 0;
        if (pl > maxParentLvl) maxParentLvl = pl;
      }
      const nextLvl = Math.min(4, Math.max(levelById.get(n.id) ?? 0, maxParentLvl + 1));
      if (nextLvl !== levelById.get(n.id)) {
        levelById.set(n.id, nextLvl);
        changed = true;
      }
    }
    if (!changed) break;
  }

  // Compact occupied levels to 0..K-1
  const occupiedLevels = [...new Set(levelById.values())].sort((a, b) => a - b);
  const compactMap = new Map(occupiedLevels.map((lvl, idx) => [lvl, idx]));
  const buckets: GraphNode[][] = occupiedLevels.map(() => []);
  for (const n of nodes) {
    const idx = compactMap.get(levelById.get(n.id) ?? 0) ?? 0;
    buckets[idx].push(n);
  }

  const positions = new Map<string, { x: number; y: number }>();
  const gapX = 28;
  const subRowGapY = 98;
  const levelGapY = 148;
  const maxPerRow = Math.max(5, Math.min(9, Math.round(aspectRatio * 4.5)));

  let currentY = 0;
  const lanes: GraphLane[] = [];
  const laneLabels = ['根项目 · 顶层结构', '子项目 · 主题 · 人物', '工作进展 · 决策 · 待办', '底层文档 · 资料依据', '延伸依据'];

  buckets.forEach((levelNodes, lvlIdx) => {
    if (!levelNodes.length) return;
    // Barycenter sort by already-placed parent X coordinates so children align directly underneath parents
    const ordered = [...levelNodes].sort((a, b) => {
      const avgParentX = (n: GraphNode) => {
        const xs: number[] = [];
        for (const pid of parents.get(n.id) ?? []) {
          const p = positions.get(pid);
          if (p) xs.push(p.x);
        }
        return xs.length ? xs.reduce((s, v) => s + v, 0) / xs.length : Number.POSITIVE_INFINITY;
      };
      const ax = avgParentX(a);
      const bx = avgParentX(b);
      if (Number.isFinite(ax) && Number.isFinite(bx) && Math.abs(ax - bx) > 1) return ax - bx;
      if (Number.isFinite(ax) !== Number.isFinite(bx)) return Number.isFinite(ax) ? -1 : 1;
      const degA = (children.get(a.id)?.size ?? 0) + (parents.get(a.id)?.size ?? 0);
      const degB = (children.get(b.id)?.size ?? 0) + (parents.get(b.id)?.size ?? 0);
      return degB - degA || compareNodes(a, b);
    });

    lanes.push({ id: `lvl-${lvlIdx}`, label: laneLabels[Math.min(lvlIdx, laneLabels.length - 1)], y: currentY - 56 });
    const rows = Math.ceil(ordered.length / maxPerRow);
    const cols = Math.ceil(ordered.length / rows);
    for (let r = 0; r < rows; r += 1) {
      const chunk = ordered.slice(r * cols, (r + 1) * cols);
      const totalWidth = chunk.reduce((acc, n) => acc + (sizes.get(n.id)?.width ?? GRAPH_NODE_WIDTH), 0)
        + Math.max(0, chunk.length - 1) * gapX;
      let cursorX = -totalWidth / 2;
      const rowY = currentY + r * subRowGapY;
      for (const n of chunk) {
        const w = sizes.get(n.id)?.width ?? GRAPH_NODE_WIDTH;
        positions.set(n.id, { x: cursorX + w / 2, y: rowY });
        cursorX += w + gapX;
      }
    }
    currentY += (rows - 1) * subRowGapY + levelGapY;
  });

  relaxOverlaps(nodes.map(n => n.id), positions, sizes, undefined, 24, 22, 42, aspectRatio);
  return finalizeLayout(positions, sizes, lanes);
}

function layoutCluster(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  sizes: Map<string, NodeBox>,
  aspectRatio = 1.6,
): GraphLayout {
  const byId = new Map(nodes.map(n => [n.id, n]));
  const neighbors = new Map<string, Set<string>>();
  for (const n of nodes) neighbors.set(n.id, new Set());
  for (const edge of edges) {
    if (edge.from !== edge.to && byId.has(edge.from) && byId.has(edge.to)) {
      neighbors.get(edge.from)!.add(edge.to);
      neighbors.get(edge.to)!.add(edge.from);
    }
  }

  // Seed project communities first so each project & its connected members form a clear territory
  const assigned = new Map<string, string>();
  const projectNodes = nodes.filter(n => n.kind === 'project').sort((a, b) => {
    const degA = neighbors.get(a.id)?.size ?? 0;
    const degB = neighbors.get(b.id)?.size ?? 0;
    return degB - degA || compareNodes(a, b);
  });

  for (const proj of projectNodes) {
    assigned.set(proj.id, proj.id);
  }
  // 1-hop members directly linked to a project join their strongest project anchor
  for (const proj of projectNodes) {
    for (const nbId of neighbors.get(proj.id) ?? []) {
      if (!assigned.has(nbId)) assigned.set(nbId, proj.id);
    }
  }
  // 2-hop members linked only to a 1-hop member join that project's community
  for (const n of nodes) {
    if (assigned.has(n.id)) continue;
    for (const nbId of neighbors.get(n.id) ?? []) {
      const owner = assigned.get(nbId);
      if (owner) {
        assigned.set(n.id, owner);
        break;
      }
    }
  }

  // Remaining unassigned nodes group by connected component (or topic hub / single unassigned island)
  const isolated: GraphNode[] = [];
  for (const n of [...nodes].sort(compareNodes)) {
    if (assigned.has(n.id)) continue;
    const comp: GraphNode[] = [];
    const queue = [n.id];
    const visited = new Set<string>([n.id]);
    for (let i = 0; i < queue.length; i += 1) {
      const cur = queue[i];
      const nodeObj = byId.get(cur);
      if (nodeObj) comp.push(nodeObj);
      for (const nb of neighbors.get(cur) ?? []) {
        if (!assigned.has(nb) && !visited.has(nb)) {
          visited.add(nb);
          queue.push(nb);
        }
      }
    }
    if (comp.length === 1) {
      isolated.push(comp[0]);
      assigned.set(comp[0].id, '__unassigned__');
    } else {
      const hub = [...comp].sort((a, b) => {
        const score = (x: GraphNode) => (x.kind === 'topic' ? 500 : x.kind === 'event' ? 100 : 0)
          + (neighbors.get(x.id)?.size ?? 0) * 10;
        return score(b) - score(a) || compareNodes(a, b);
      })[0];
      for (const m of comp) assigned.set(m.id, `comp:${hub.id}`);
    }
  }

  // Group into community lists
  const clusterMap = new Map<string, GraphNode[]>();
  for (const n of nodes) {
    const cid = assigned.get(n.id) ?? '__unassigned__';
    const arr = clusterMap.get(cid) ?? [];
    arr.push(n);
    clusterMap.set(cid, arr);
  }
  if (isolated.length > 0 && !clusterMap.has('__unassigned__')) {
    clusterMap.set('__unassigned__', isolated);
  }

  // Layout each community island locally around (0, 0) and record its bounding box
  interface IslandBox {
    id: string;
    members: GraphNode[];
    localPos: Map<string, { x: number; y: number }>;
    minX: number;
    maxX: number;
    minY: number;
    maxY: number;
    width: number;
    height: number;
  }

  const islands: IslandBox[] = [];
  const sortedClusters = [...clusterMap.entries()].sort(([idA, a], [idB, b]) => {
    if (idA === '__unassigned__') return 1;
    if (idB === '__unassigned__') return -1;
    return b.length - a.length || idA.localeCompare(idB);
  });

  const cellGapX = 24;
  const cellGapY = 22;

  for (const [cid, members] of sortedClusters) {
    const localPos = new Map<string, { x: number; y: number }>();
    const hub = members.find(m => m.id === cid)
      ?? [...members].sort((a, b) => (neighbors.get(b.id)?.size ?? 0) - (neighbors.get(a.id)?.size ?? 0) || compareNodes(a, b))[0];
    const others = members.filter(m => m.id !== hub.id).sort((a, b) => {
      const rank = (k: string) => (k === 'topic' ? 0 : k === 'person' ? 1 : k === 'decision' || k === 'event' ? 2 : 3);
      return rank(a.kind) - rank(b.kind) || compareNodes(a, b);
    });

    const cols = others.length <= 2 ? Math.max(1, others.length)
      : others.length <= 6 ? 3
        : Math.min(4, Math.ceil(Math.sqrt(others.length * 1.25)));

    localPos.set(hub.id, { x: 0, y: 0 });
    const hubH = sizes.get(hub.id)?.height ?? GRAPH_NODE_HEIGHT;
    const rows = Math.ceil(others.length / Math.max(1, cols));
    for (let r = 0; r < rows; r += 1) {
      const chunk = others.slice(r * cols, (r + 1) * cols);
      const totalW = chunk.reduce((acc, m) => acc + (sizes.get(m.id)?.width ?? GRAPH_NODE_WIDTH), 0)
        + Math.max(0, chunk.length - 1) * cellGapX;
      let cx = -totalW / 2;
      const y = hubH / 2 + 54 + r * (GRAPH_NODE_HEIGHT + cellGapY);
      for (const m of chunk) {
        const w = sizes.get(m.id)?.width ?? GRAPH_NODE_WIDTH;
        localPos.set(m.id, { x: cx + w / 2, y });
        cx += w + cellGapX;
      }
    }

    relaxOverlaps(members.map(m => m.id), localPos, sizes, hub.id, 20, 18, 28, 1.3);

    let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
    for (const m of members) {
      const p = localPos.get(m.id)!;
      const b = sizes.get(m.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
      minX = Math.min(minX, p.x - b.width / 2);
      maxX = Math.max(maxX, p.x + b.width / 2);
      minY = Math.min(minY, p.y - b.height / 2);
      maxY = Math.max(maxY, p.y + b.height / 2);
    }
    islands.push({
      id: cid,
      members,
      localPos,
      minX,
      maxX,
      minY,
      maxY,
      width: Math.max(GRAPH_NODE_WIDTH, maxX - minX) + 64,
      height: Math.max(GRAPH_NODE_HEIGHT, maxY - minY) + 72,
    });
  }

  // Pack islands cleanly in balanced landscape rows so territories NEVER overlap
  const positions = new Map<string, { x: number; y: number }>();
  const islandCols = islands.length <= 1 ? 1
    : islands.length <= 4 ? 2
      : aspectRatio >= 1.55 ? 3 : 2;
  const islandGapX = 96;
  const islandGapY = 92;

  let curY = 0;
  for (let i = 0; i < islands.length; i += islandCols) {
    const row = islands.slice(i, i + islandCols);
    const rowWidth = row.reduce((acc, isl) => acc + isl.width, 0) + Math.max(0, row.length - 1) * islandGapX;
    const rowHeight = Math.max(...row.map(isl => isl.height));
    let curX = -rowWidth / 2;
    for (const isl of row) {
      const originX = curX + isl.width / 2 - (isl.minX + isl.maxX) / 2;
      const originY = curY + rowHeight / 2 - (isl.minY + isl.maxY) / 2;
      for (const m of isl.members) {
        const lp = isl.localPos.get(m.id)!;
        positions.set(m.id, { x: lp.x + originX, y: lp.y + originY });
      }
      curX += isl.width + islandGapX;
    }
    curY += rowHeight + islandGapY;
  }

  return finalizeLayout(positions, sizes);
}

export function layoutGraph(
  nodes: readonly GraphNode[],
  edges: MemoryGraph['edges'],
  center?: string,
  requestedMode: GraphLayoutMode = 'ego',
  aspectRatio = 1.6,
): GraphLayout {
  if (nodes.length > MAX_GRAPH_LAYOUT_NODES) throw Error('图谱节点超过可显示范围，请刷新后分批查看。');
  const byId = new Map(nodes.map(n => [n.id, n]));
  if (byId.size !== nodes.length) throw Error('图谱节点重复，请刷新后重试。');

  const largeThreshold = requestedMode === 'hierarchy' || requestedMode === 'cluster' ? 300 : 80;
  const mode: GraphLayoutMode = nodes.length > largeThreshold && requestedMode !== 'overview'
    ? 'grid'
    : requestedMode;

  const sizes = new Map<string, NodeBox>(
    nodes.map(node => [node.id, nodeBoxSize(node, mode, node.id === center)]),
  );
  if (!nodes.length) return { positions: new Map(), sizes, width: 1100, height: 720 };

  if (mode === 'grid') return layoutGridSpiral(nodes, edges, center, sizes);
  if (mode === 'overview') return layoutOverview(nodes, edges, sizes);
  if (mode === 'flow') return layoutFlow(nodes, edges, center, sizes, aspectRatio);
  if (mode === 'hierarchy') return layoutHierarchy(nodes, edges, sizes, aspectRatio);
  if (mode === 'cluster') return layoutCluster(nodes, edges, sizes, aspectRatio);
  return layoutEgo(nodes, edges, center, sizes, aspectRatio);
}
