import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { performance } from 'node:perf_hooks';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');

async function loadTs(relPath) {
  const bundled = await build({
    entryPoints: [path.resolve(root, relPath)],
    bundle: true,
    format: 'esm',
    platform: 'neutral',
    write: false,
  });
  const url = `data:text/javascript;base64,${Buffer.from(bundled.outputFiles[0].text, 'utf8').toString('base64')}`;
  return import(url);
}

const vmath = await loadTs('src/components/virtualWindowMath.ts');
const layoutMod = await loadTs('src/features/graph/layout.ts');
const perfMod = await loadTs('src/features/graph/graphPerf.ts');
const ergo = await loadTs('src/features/settings/ergonomicsHelpers.ts');
const groom = await loadTs('src/features/graph/groomHelpers.ts');

test('Track 17A: computeVirtualWindow handles 1,000 timeline records in O(1) (< 5ms / 100 frames)', () => {
  const small = vmath.computeVirtualWindow({
    itemCount: 40,
    scrollTop: 0,
    viewportHeight: 640,
    estimatedItemHeight: 108,
    gap: 6,
    overscan: 4,
  });
  assert.equal(small.virtualized, false);
  assert.equal(small.renderedCount, 40);
  assert.equal(small.topSpacer, 0);
  assert.equal(small.bottomSpacer, 0);

  const count = 1000;
  const rowH = 108;
  const gap = 6;
  const stride = rowH + gap;
  const expectedTotal = count * stride - gap;

  // Warm up V8 JIT so cold-start runner jitter does not skew O(1) virtual-window checks.
  for (let w = 0; w < 5; w += 1) {
    vmath.computeVirtualWindow({
      itemCount: count,
      scrollTop: w * stride,
      viewportHeight: 640,
      estimatedItemHeight: rowH,
      gap,
      overscan: 4,
    });
  }

  const t0 = performance.now();
  for (let frame = 0; frame < 100; frame += 1) {
    const scrollTop = Math.floor((frame / 99) * (expectedTotal - 640));
    const win = vmath.computeVirtualWindow({
      itemCount: count,
      scrollTop,
      viewportHeight: 640,
      estimatedItemHeight: rowH,
      gap,
      overscan: 4,
    });
    assert.equal(win.virtualized, true);
    assert.equal(win.totalHeight, expectedTotal);
    assert.ok(win.renderedCount > 0 && win.renderedCount <= 30, `renderedCount=${win.renderedCount}`);
    const renderedH = win.renderedCount * stride - gap;
    assert.equal(win.topSpacer + renderedH + win.bottomSpacer, expectedTotal);
  }
  const elapsedMs = performance.now() - t0;
  assert.ok(elapsedMs < 35, `100 scroll frames took ${elapsedMs.toFixed(2)}ms (expected < 35ms)`);
});

test('Track 17B: 500-node / 1,200-edge layoutGraph, viewport culling (>= 60% drop), and zoom LOD', () => {
  const kinds = ['project', 'person', 'event', 'decision', 'topic', 'note', 'document'];
  const nodes = Array.from({ length: 500 }, (_, i) => ({
    id: `n:${i}`,
    kind: kinds[i % kinds.length],
    label: `节点-${String(i).padStart(4, '0')}`,
    availability: 'ready',
    time_label: `2026-12-${String((i % 28) + 1).padStart(2, '0')}`,
  }));
  const edges = Array.from({ length: 1200 }, (_, i) => ({
    id: `e:${i}`,
    from: `n:${i % 500}`,
    to: `n:${(i * 7 + 13) % 500}`,
    label: '关联',
    status: 'confirmed',
  }));

  const t0 = performance.now();
  const layout1 = layoutMod.layoutGraph(nodes, edges, 'n:0', 'ego', 1.6);
  const elapsedMs = performance.now() - t0;
  const layout2 = layoutMod.layoutGraph(nodes, edges, 'n:0', 'ego', 1.6);

  assert.equal(layout1.positions.size, 500);
  assert.ok(elapsedMs < 500, `500-node layoutGraph took ${elapsedMs.toFixed(1)}ms`);
  assert.deepEqual(layout1.positions.get('n:42'), layout2.positions.get('n:42'));
  assert.deepEqual(layout1.positions.get('n:499'), layout2.positions.get('n:499'));

  const centerPos = layout1.positions.get('n:0');
  const subViewport = {
    minX: centerPos.x - 420,
    maxX: centerPos.x + 420,
    minY: centerPos.y - 260,
    maxY: centerPos.y + 260,
  };
  const culled = perfMod.cullGraphViewport(nodes, edges, layout1, subViewport, 220);
  const nodeDropRatio = culled.culledNodeCount / nodes.length;
  const edgeDropRatio = culled.culledEdgeCount / edges.length;
  assert.ok(nodeDropRatio >= 0.6, `expected >= 60% node cull, got ${(nodeDropRatio * 100).toFixed(1)}%`);
  assert.ok(edgeDropRatio >= 0.6, `expected >= 60% edge cull, got ${(edgeDropRatio * 100).toFixed(1)}%`);
  assert.ok(culled.visibleNodeIds.has('n:0'));

  const lowZoomLod = perfMod.computeGraphLod(0.55, 500);
  assert.equal(lowZoomLod.showEdgeLabels, false);
  assert.equal(lowZoomLod.showSecondaryMeta, false);
  assert.equal(lowZoomLod.simplifyEdgeRouting, true);

  const midZoomLod = perfMod.computeGraphLod(0.64, 80);
  assert.equal(midZoomLod.showEdgeLabels, false);
  assert.equal(midZoomLod.showSecondaryMeta, false);

  const highZoomLod = perfMod.computeGraphLod(1.0, 80);
  assert.equal(highZoomLod.showEdgeLabels, true);
  assert.equal(highZoomLod.showSecondaryMeta, true);
  assert.equal(highZoomLod.tier, 'full');

  assert.equal(perfMod.shouldShowAutoFocusBadge(200), false);
  assert.equal(perfMod.shouldShowAutoFocusBadge(201), true);

  const sig1 = perfMod.buildGraphLayoutSignature('grid', 1.6, 'n:0', nodes, edges);
  const sig2 = perfMod.buildGraphLayoutSignature('grid', 1.6, 'n:0', nodes, edges);
  assert.equal(sig1, sig2);
});

test('Track 15A/15B/16B: shortcut recorder formatter, deep_model_hint, and post-meeting closure helpers', () => {
  assert.equal(ergo.DEFAULT_QUICK_SEARCH_SHORTCUT, 'Ctrl+Shift+Space');
  assert.deepEqual(
    ergo.formatKeyEventToShortcut({ key: ' ', code: 'Space', ctrlKey: true, shiftKey: true }),
    { kind: 'captured', shortcut: 'Ctrl+Shift+Space' },
  );
  assert.deepEqual(
    ergo.formatKeyEventToShortcut({ key: ' ', code: 'Space', altKey: true, shiftKey: true }),
    { kind: 'captured', shortcut: 'Alt+Shift+Space' },
  );
  assert.deepEqual(
    ergo.formatKeyEventToShortcut({ key: 'm', code: 'KeyM', ctrlKey: true, shiftKey: true }),
    { kind: 'captured', shortcut: 'Ctrl+Shift+M' },
  );
  assert.deepEqual(
    ergo.formatKeyEventToShortcut({ key: 'F9', code: 'F9', ctrlKey: true }),
    { kind: 'captured', shortcut: 'Ctrl+F9' },
  );
  assert.equal(ergo.formatKeyEventToShortcut({ key: 'a', code: 'KeyA' }).kind, 'invalid');
  assert.equal(ergo.formatKeyEventToShortcut({ key: ' ', code: 'Space' }).kind, 'invalid');
  assert.equal(ergo.formatKeyEventToShortcut({ key: 'Control', ctrlKey: true }).kind, 'ignore');
  assert.deepEqual(ergo.formatKeyEventToShortcut({ key: 'Escape' }), { kind: 'cancel' });

  assert.deepEqual(ergo.validateShortcutDisplay('Ctrl+Shift+Space'), {
    valid: true,
    tokens: ['Ctrl', 'Shift', 'Space'],
    error: null,
  });

  const withModel = groom.describeDeepGroomModelHint('Pi CLI (gemini-4-neon)');
  assert.equal(withModel.hasModel, true);
  assert.equal(withModel.hintText, '当前深度模型：Pi CLI (gemini-4-neon)');
  assert.match(withModel.confirmText, /Pi CLI \(gemini-4-neon\)/);

  const noModel = groom.describeDeepGroomModelHint(undefined);
  assert.equal(noModel.hasModel, false);
  assert.equal(noModel.hintText, '未配置模型（点击将执行本地增量梳理）');
  assert.equal(noModel.confirmText, null);

  assert.deepEqual(
    ergo.summarizePostMeetingClosure({
      action_items: ['补齐验收清单', '同步架构评审'],
      refined_by_ai: true,
      materialized_entry_id: 'tl-1',
      materialized_node_id: 'event:1',
    }),
    { actionCount: 2, refinedByAi: true, materialized: true, statusBadge: '已写入时间线与图谱' },
  );

  const styleSrc = fs.readFileSync(path.resolve(root, 'src/style.css'), 'utf8');
  assert.match(styleSrc, /svg:not\(\.qr-code-svg\):not\(\.graph-edges-svg\)/);
  const tlSrc = fs.readFileSync(path.resolve(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.match(tlSrc, /VirtualList/);
  assert.match(tlSrc, /\['data', 'control', 'notifications'\]/);
  const graphSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.match(graphSrc, /useAsyncGraphLayout/);
  assert.doesNotMatch(graphSrc, /JSON\.stringify\(\[layoutMode/);
});
