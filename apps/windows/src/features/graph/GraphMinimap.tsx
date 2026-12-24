import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Map as MapIcon, Minimize2 } from 'lucide-react';
import type { GraphNode } from '../../bridge';
import type { GraphClusterHull } from './graphClusterHulls';
import { screenToWorldViewport } from './graphPerf';
import { GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, type NodeBox } from './layout';

const MINIMAP_W = 188;
const MINIMAP_H = 118;

const KIND_COLOR: Record<string, string> = {
  project: '#0F766E',
  person: '#3B82F6',
  topic: '#7C3AED',
  decision: '#D97706',
  note: '#0D9488',
  event: '#EA580C',
  observation: '#EA580C',
  task: '#CA8A04',
  fact: '#9333EA',
};

export function GraphMinimap({
  nodes,
  positions,
  sizes,
  hulls,
  selectedIds,
  cam,
  viewportW,
  viewportH,
  onPanToWorld,
}: {
  nodes: readonly GraphNode[];
  positions: ReadonlyMap<string, { x: number; y: number }>;
  sizes: ReadonlyMap<string, NodeBox>;
  hulls?: readonly GraphClusterHull[];
  selectedIds: ReadonlySet<string>;
  cam: { scale: number; tx: number; ty: number };
  viewportW: number;
  viewportH: number;
  onPanToWorld: (worldX: number, worldY: number) => void;
}) {
  const [collapsed, setCollapsed] = useState(false);
  const [dragging, setDragging] = useState(false);
  const svgRef = useRef<SVGSVGElement>(null);

  const bounds = useMemo(() => {
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    for (const n of nodes) {
      const p = positions.get(n.id);
      if (!p) continue;
      const b = sizes.get(n.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
      minX = Math.min(minX, p.x - b.width / 2);
      maxX = Math.max(maxX, p.x + b.width / 2);
      minY = Math.min(minY, p.y - b.height / 2);
      maxY = Math.max(maxY, p.y + b.height / 2);
    }
    if (!Number.isFinite(minX)) {
      return { minX: 0, minY: 0, width: 1000, height: 600 };
    }
    const pad = 120;
    return {
      minX: minX - pad,
      minY: minY - pad,
      width: Math.max(240, maxX - minX + pad * 2),
      height: Math.max(160, maxY - minY + pad * 2),
    };
  }, [nodes, positions, sizes]);

  const viewWorld = useMemo(
    () => screenToWorldViewport(cam, viewportW, viewportH),
    [cam, viewportW, viewportH],
  );

  const clientToWorld = useCallback(
    (clientX: number, clientY: number) => {
      const rect = svgRef.current?.getBoundingClientRect();
      if (!rect || rect.width <= 0 || rect.height <= 0) return null;
      const scaleX = bounds.width / rect.width;
      const scaleY = bounds.height / rect.height;
      const scale = Math.max(scaleX, scaleY);
      const renderedW = bounds.width / scale;
      const renderedH = bounds.height / scale;
      const offsetX = (rect.width - renderedW) / 2;
      const offsetY = (rect.height - renderedH) / 2;
      const wx = bounds.minX + (clientX - rect.left - offsetX) * scale;
      const wy = bounds.minY + (clientY - rect.top - offsetY) * scale;
      return { x: wx, y: wy };
    },
    [bounds],
  );

  useEffect(() => {
    if (!dragging) return;
    const onMove = (e: MouseEvent) => {
      const w = clientToWorld(e.clientX, e.clientY);
      if (w) onPanToWorld(w.x, w.y);
    };
    const onUp = () => setDragging(false);
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, [dragging, clientToWorld, onPanToWorld]);

  if (!nodes.length) return null;

  if (collapsed) {
    return (
      <button
        type="button"
        className="graph-minimap-toggle-pill"
        data-testid="graph-minimap-expand"
        title="展开缩略小地图"
        onClick={() => setCollapsed(false)}
      >
        <MapIcon size={12} strokeWidth={1.9} aria-hidden="true" />
        <span>小地图</span>
      </button>
    );
  }

  const vpX = viewWorld.minX;
  const vpY = viewWorld.minY;
  const vpW = Math.max(40, viewWorld.maxX - viewWorld.minX);
  const vpH = Math.max(30, viewWorld.maxY - viewWorld.minY);

  return (
    <div
      className="graph-minimap"
      data-testid="graph-minimap"
      aria-label="图谱缩略小地图"
      onMouseDown={e => e.stopPropagation()}
    >
      <div className="graph-minimap-head">
        <span>缩略导航</span>
        <button
          type="button"
          className="graph-minimap-collapse-btn"
          title="收起小地图"
          aria-label="收起小地图"
          onClick={() => setCollapsed(true)}
        >
          <Minimize2 size={11} strokeWidth={2} aria-hidden="true" />
        </button>
      </div>
      <svg
        ref={svgRef}
        className="graph-minimap-svg"
        width={MINIMAP_W}
        height={MINIMAP_H}
        viewBox={`${bounds.minX} ${bounds.minY} ${bounds.width} ${bounds.height}`}
        preserveAspectRatio="xMidYMid meet"
        onMouseDown={e => {
          if (e.button !== 0) return;
          e.preventDefault();
          e.stopPropagation();
          const w = clientToWorld(e.clientX, e.clientY);
          if (w) onPanToWorld(w.x, w.y);
          setDragging(true);
        }}
      >
        {hulls && hulls.map(h => (
          <rect
            key={`mm-hull-${h.id}`}
            x={h.x}
            y={h.y}
            width={h.width}
            height={h.height}
            rx={28}
            fill={h.color}
            fillOpacity={0.12}
            stroke={h.color}
            strokeOpacity={0.32}
            strokeWidth={Math.max(4, bounds.width * 0.004)}
          />
        ))}
        {nodes.map(n => {
          const p = positions.get(n.id);
          if (!p) return null;
          const b = sizes.get(n.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
          const isSel = selectedIds.has(n.id);
          const color = KIND_COLOR[n.kind] ?? '#64748B';
          return (
            <rect
              key={`mm-${n.id}`}
              x={p.x - b.width / 2}
              y={p.y - b.height / 2}
              width={b.width}
              height={b.height}
              rx={16}
              fill={color}
              fillOpacity={isSel ? 0.96 : 0.65}
              stroke={isSel ? '#2563EB' : 'none'}
              strokeWidth={isSel ? Math.max(12, bounds.width * 0.012) : 0}
            />
          );
        })}
        <rect
          className="graph-minimap-viewport"
          x={vpX}
          y={vpY}
          width={vpW}
          height={vpH}
          rx={18}
          strokeWidth={Math.max(8, bounds.width * 0.008)}
        />
      </svg>
    </div>
  );
}
