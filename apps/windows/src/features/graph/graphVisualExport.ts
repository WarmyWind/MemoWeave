import type { GraphNode } from '../../bridge';
import { formatLocalIsoDate } from '../search/commandPaletteHelpers';
import type { GraphClusterHull } from './graphClusterHulls';
import { canonicalEdgeKey, type ShortestGraphPath } from './graphPathFinder';
import { kindVisual } from './kbTaxonomy';
import { GRAPH_NODE_HEIGHT, GRAPH_NODE_WIDTH, type NodeBox } from './layout';
import type { AggregatedEdge } from './transform';

export interface GraphVisualExportInput {
  nodes: readonly GraphNode[];
  edges: readonly AggregatedEdge[];
  positions: ReadonlyMap<string, { x: number; y: number }>;
  sizes: ReadonlyMap<string, NodeBox>;
  hulls?: readonly GraphClusterHull[];
  activePath?: ShortestGraphPath | null;
  title?: string;
  dark?: boolean;
}

export interface BuiltGraphSvg {
  svg: string;
  width: number;
  height: number;
}

const XML_ILLEGAL_CONTROL_RE = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\uFFFE\uFFFF]/g;

function stripUnpairedSurrogates(value: string): string {
  let out = '';
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      if (i + 1 < value.length) {
        const next = value.charCodeAt(i + 1);
        if (next >= 0xdc00 && next <= 0xdfff) {
          out += value[i] + value[i + 1];
          i += 1;
          continue;
        }
      }
      continue;
    }
    if (code >= 0xdc00 && code <= 0xdfff) {
      continue;
    }
    out += value[i];
  }
  return out;
}

function sanitizeXmlText(value: string): string {
  return stripUnpairedSurrogates(value.replace(XML_ILLEGAL_CONTROL_RE, ''));
}

export function escapeXml(value: string): string {
  return sanitizeXmlText(value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

function truncateChars(value: string, maxChars: number): string {
  const clean = sanitizeXmlText(value).trim();
  const chars = Array.from(clean);
  if (chars.length <= maxChars) return clean;
  return `${chars.slice(0, Math.max(1, maxChars - 1)).join('')}…`;
}

/**
 * Pure client-side vector SVG renderer for the currently visible knowledge graph.
 * Renders background, cluster hulls, curved bezier edges, colored node cards, labels, and watermark.
 */
export function buildGraphExportSvg(input: GraphVisualExportInput): BuiltGraphSvg {
  const dark = Boolean(input.dark);
  const title = (input.title || '织记 MemoWeave · 知识图谱').trim();
  const dateStamp = formatLocalIsoDate();

  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;

  for (const n of input.nodes) {
    const pos = input.positions.get(n.id);
    if (!pos) continue;
    const box = input.sizes.get(n.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
    minX = Math.min(minX, pos.x - box.width / 2);
    maxX = Math.max(maxX, pos.x + box.width / 2);
    minY = Math.min(minY, pos.y - box.height / 2);
    maxY = Math.max(maxY, pos.y + box.height / 2);
  }
  for (const hull of input.hulls ?? []) {
    minX = Math.min(minX, hull.x);
    maxX = Math.max(maxX, hull.x + hull.width);
    minY = Math.min(minY, hull.y);
    maxY = Math.max(maxY, hull.y + hull.height);
  }

  if (!Number.isFinite(minX)) {
    minX = -200;
    maxX = 200;
    minY = -120;
    maxY = 120;
  }

  const padX = 64;
  const headerH = 54;
  const footerH = 38;
  const padY = 44;

  const contentW = Math.max(480, maxX - minX);
  const contentH = Math.max(280, maxY - minY);
  const width = Math.round(contentW + padX * 2);
  const height = Math.round(contentH + headerH + footerH + padY * 2);
  const offsetX = padX - minX;
  const offsetY = headerH + padY - minY;

  const bg = dark ? '#0F1422' : '#FAF9F6';
  const gridDot = dark ? '#222B42' : '#E5E2DC';
  const cardBg = dark ? '#182034' : '#FFFFFF';
  const cardBorder = dark ? '#334155' : '#E2DDD5';
  const ink = dark ? '#F8FAFC' : '#18181B';
  const muted = dark ? '#CBD5E1' : '#6B7280';
  const edgeColor = dark ? '#94A3B8' : '#94A3B8';
  const pathAccent = dark ? '#34D399' : '#059669';
  const labelPillBg = dark ? '#132A27' : '#ECFDF5';
  const pathNodeIds = input.activePath ? new Set(input.activePath.nodeIds) : null;

  const parts: string[] = [];
  parts.push(
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" font-family="system-ui, -apple-system, 'Segoe UI', 'Microsoft YaHei UI', sans-serif">`,
  );
  parts.push(`<defs>
  <pattern id="mw-export-grid" width="24" height="24" patternUnits="userSpaceOnUse">
    <circle cx="2" cy="2" r="1" fill="${gridDot}" />
  </pattern>
  <marker id="mw-export-arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
    <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="${edgeColor}" />
  </marker>
  <marker id="mw-export-arrow-path" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
    <path d="M 0 1.5 L 9 5 L 0 8.5 z" fill="${pathAccent}" />
  </marker>
</defs>`);

  parts.push(`<rect width="${width}" height="${height}" fill="${bg}" />`);
  parts.push(`<rect width="${width}" height="${height}" fill="url(#mw-export-grid)" opacity="0.6" />`);

  // Header title bar
  parts.push(`<text x="28" y="34" fill="${ink}" font-size="16" font-weight="650">${escapeXml(title)}</text>`);
  parts.push(
    `<text x="${width - 28}" y="34" text-anchor="end" fill="${muted}" font-size="12">${input.nodes.length} 个节点 · ${input.edges.length} 条关系 · ${escapeXml(dateStamp)}</text>`,
  );
  parts.push(`<line x1="24" y1="${headerH - 4}" x2="${width - 24}" y2="${headerH - 4}" stroke="${cardBorder}" stroke-width="1" />`);

  // Graph world group
  parts.push(`<g transform="translate(${offsetX.toFixed(1)}, ${offsetY.toFixed(1)})">`);

  // 1. Cluster Hulls
  for (const hull of input.hulls ?? []) {
    parts.push(
      `<g class="export-hull">` +
        `<rect x="${hull.x.toFixed(1)}" y="${hull.y.toFixed(1)}" width="${hull.width.toFixed(1)}" height="${hull.height.toFixed(1)}" rx="16" fill="${hull.color}" fill-opacity="${dark ? '0.12' : '0.075'}" stroke="${hull.color}" stroke-opacity="0.38" stroke-width="1.5" stroke-dasharray="6 4" />` +
        `<text x="${(hull.x + 14).toFixed(1)}" y="${(hull.y + 20).toFixed(1)}" fill="${hull.color}" font-size="12" font-weight="600">${escapeXml(hull.title)} (${hull.count})</text>` +
        `</g>`,
    );
  }

  // 2. Curved Edges
  for (const edge of input.edges) {
    const p1 = input.positions.get(edge.from);
    const p2 = input.positions.get(edge.to);
    if (!p1 || !p2) continue;
    const isOnPath = Boolean(
      input.activePath &&
        (input.activePath.edgeKeys.has(edge.id) ||
          input.activePath.edgeKeys.has(canonicalEdgeKey(edge.from, edge.to))),
    );
    const mx = (p1.x + p2.x) / 2;
    const my = (p1.y + p2.y) / 2;
    const dx = p2.x - p1.x;
    const dy = p2.y - p1.y;
    const len = Math.max(1, Math.hypot(dx, dy));
    const bend = Math.min(34, len * 0.14);
    const cx = mx - (dy / len) * bend;
    const cy = my + (dx / len) * bend;

    const stroke = isOnPath ? pathAccent : edge.pending ? (dark ? '#FBBF24' : '#D97706') : edgeColor;
    const opacity = input.activePath
      ? (isOnPath ? '0.98' : dark ? '0.20' : '0.14')
      : edge.pending
        ? (dark ? '0.76' : '0.62')
        : (dark ? '0.74' : '0.56');
    const sw = isOnPath ? '2.8' : '1.5';
    const dash = edge.pending && !isOnPath ? ' stroke-dasharray="5 4"' : '';
    const marker = isOnPath ? ' marker-end="url(#mw-export-arrow-path)"' : ' marker-end="url(#mw-export-arrow)"';

    parts.push(
      `<path d="M ${p1.x.toFixed(1)} ${p1.y.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${p2.x.toFixed(1)} ${p2.y.toFixed(1)}" fill="none" stroke="${stroke}" stroke-width="${sw}" stroke-opacity="${opacity}"${dash}${marker} />`,
    );

    if (isOnPath && edge.label) {
      const lx = 0.25 * p1.x + 0.5 * cx + 0.25 * p2.x;
      const ly = 0.25 * p1.y + 0.5 * cy + 0.25 * p2.y;
      const cleanLabel = truncateChars(edge.label, 14);
      const pillW = Math.max(44, Array.from(cleanLabel).length * 12 + 16);
      parts.push(
        `<rect x="${(lx - pillW / 2).toFixed(1)}" y="${(ly - 13).toFixed(1)}" width="${pillW}" height="20" rx="10" fill="${labelPillBg}" stroke="${pathAccent}" stroke-opacity="0.65" stroke-width="1" />` +
          `<text x="${lx.toFixed(1)}" y="${(ly + 1).toFixed(1)}" text-anchor="middle" fill="${pathAccent}" font-size="11" font-weight="650">${escapeXml(cleanLabel)}</text>`,
      );
    }
  }

  // 3. Colored Node Cards
  for (const node of input.nodes) {
    const pos = input.positions.get(node.id);
    if (!pos) continue;
    const box = input.sizes.get(node.id) ?? { width: GRAPH_NODE_WIDTH, height: GRAPH_NODE_HEIGHT };
    const x = pos.x - box.width / 2;
    const y = pos.y - box.height / 2;
    const vis = kindVisual(node.kind);
    const accent = dark ? vis.accentDark : vis.accentLight;
    const isOnPath = Boolean(pathNodeIds?.has(node.id));
    const nodeOpacity = pathNodeIds && !isOnPath ? '0.24' : '1';
    const stroke = isOnPath ? pathAccent : cardBorder;
    const strokeWidth = isOnPath ? '2.2' : '1.1';
    const titleText = truncateChars(node.label, 16);

    parts.push(`<g class="export-node" opacity="${nodeOpacity}">`);
    parts.push(
      `<rect x="${x.toFixed(1)}" y="${y.toFixed(1)}" width="${box.width}" height="${box.height}" rx="10" fill="${cardBg}" stroke="${stroke}" stroke-width="${strokeWidth}" />`,
    );
    parts.push(
      `<rect x="${x.toFixed(1)}" y="${(y + 4).toFixed(1)}" width="4" height="${Math.max(10, box.height - 8)}" rx="2" fill="${accent}" />`,
    );
    parts.push(
      `<text x="${(x + 13).toFixed(1)}" y="${(y + 17).toFixed(1)}" fill="${accent}" font-size="10" font-weight="600">${escapeXml(vis.label)}</text>`,
    );
    parts.push(
      `<text x="${(x + 13).toFixed(1)}" y="${(y + 35).toFixed(1)}" fill="${ink}" font-size="12.5" font-weight="600">${escapeXml(titleText)}</text>`,
    );
    parts.push(`</g>`);
  }

  parts.push(`</g>`);

  // Footer watermark
  parts.push(
    `<text x="${width - 24}" y="${height - 14}" text-anchor="end" fill="${muted}" font-size="11" opacity="0.78">Generated locally by 织记 MemoWeave · ${escapeXml(dateStamp)}</text>`,
  );
  parts.push(`</svg>`);

  return { svg: parts.join('\n'), width, height };
}

export function downloadGraphSvg(svg: string, filename = `memoweave-graph-${formatLocalIsoDate()}.svg`): void {
  const blob = new Blob([svg], { type: 'image/svg+xml;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

export async function exportGraphPng(
  svg: string,
  width: number,
  height: number,
  scale = 2,
  filename = `memoweave-graph-${formatLocalIsoDate()}@${scale}x.png`,
): Promise<void> {
  const maxDim = 8192;
  const safeScale = Math.min(scale, maxDim / Math.max(1, width), maxDim / Math.max(1, height));
  const outW = Math.max(1, Math.round(width * safeScale));
  const outH = Math.max(1, Math.round(height * safeScale));

  const svgBlob = new Blob([svg], { type: 'image/svg+xml;charset=utf-8' });
  const svgUrl = URL.createObjectURL(svgBlob);
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const image = new Image();
      image.onload = () => resolve(image);
      image.onerror = () => reject(new Error('无法将图谱矢量渲染为高清 PNG。'));
      image.src = svgUrl;
    });
    const canvas = document.createElement('canvas');
    canvas.width = outW;
    canvas.height = outH;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('浏览器画布上下文不可用。');
    ctx.scale(safeScale, safeScale);
    ctx.drawImage(img, 0, 0, width, height);

    const pngBlob = await new Promise<Blob | null>(resolve => canvas.toBlob(resolve, 'image/png'));
    if (!pngBlob) throw new Error('生成 PNG 文件失败。');
    const pngUrl = URL.createObjectURL(pngBlob);
    try {
      const a = document.createElement('a');
      a.href = pngUrl;
      a.download = filename;
      document.body.appendChild(a);
      a.click();
      a.remove();
    } finally {
      URL.revokeObjectURL(pngUrl);
    }
  } finally {
    URL.revokeObjectURL(svgUrl);
  }
}
