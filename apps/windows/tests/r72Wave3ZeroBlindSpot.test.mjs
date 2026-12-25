import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { build } from 'esbuild';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r72-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
  await build({
    entryPoints: [path.resolve(root, relPath)],
    bundle: true,
    format: 'esm',
    platform: 'node',
    jsx: 'automatic',
    packages: 'external',
    loader: { '.css': 'empty' },
    outfile: out,
  });
  try {
    return await import(pathToFileURL(out).href);
  } finally {
    fs.rmSync(out, { force: true });
  }
}

const chatStreamMod = await loadTs('src/features/chat/ChatStreamPrimitives.tsx');
const graphEdgeMod = await loadTs('src/features/graph/graphEdgeCaseHelpers.ts');
const visualExportMod = await loadTs('src/features/graph/graphVisualExport.ts');

// ---------------------------------------------------------------------------
// R72-T1: CaptureHubPopover & NotificationCenter Ergonomics (Escape + Focus + Copy)
// ---------------------------------------------------------------------------
test('R72-T1: CaptureHubPopover & NotificationCenter isolate capture-phase Escape, restore focus, and stay calm', () => {
  const hubSrc = fs.readFileSync(path.join(root, 'src/app/CaptureHubPopover.tsx'), 'utf8');
  assert.ok(hubSrc.includes("window.addEventListener('keydown', onKey, true)"), 'CaptureHubPopover must listen on capture phase for Escape');
  assert.ok(hubSrc.includes('e.isComposing || e.keyCode === 229'), 'CaptureHubPopover must respect IME composition');
  assert.ok(hubSrc.includes("document.querySelector('dialog[open], [aria-modal=\"true\"]')"), 'CaptureHubPopover must yield Escape to topmost modals');
  assert.ok(hubSrc.includes('triggerRef.current?.focus'), 'CaptureHubPopover must restore focus to trigger on close');
  assert.ok(hubSrc.includes('aria-haspopup="dialog"'));

  const notifSrc = fs.readFileSync(path.join(root, 'src/features/notifications/NotificationCenter.tsx'), 'utf8');
  assert.ok(notifSrc.includes("window.addEventListener('keydown',key,true)"), 'NotificationCenter must isolate Escape in capture phase');
  assert.ok(notifSrc.includes('e.isComposing||e.keyCode===229'), 'NotificationCenter must respect IME composition');
  assert.ok(notifSrc.includes("document.querySelector('dialog[open], [aria-modal=\"true\"]')"), 'NotificationCenter must yield Escape to topmost modals');
  assert.ok(notifSrc.includes('type="button" className="notification-bell"'));
  assert.ok(notifSrc.includes('createPortal(panel,document.body)'), 'NotificationCenter panel must portal to document.body to escape .rail backdrop-filter clip');

  const globalCtrlSrc = fs.readFileSync(path.join(root, 'src/features/controls/GlobalControl.tsx'), 'utf8');
  assert.ok(!globalCtrlSrc.includes('Agent执行'), 'GlobalControl must use natural Chinese copy instead of Agent执行');
  assert.ok(globalCtrlSrc.includes('type="button" className="global-stop"'));

  const captureCtrlSrc = fs.readFileSync(path.join(root, 'src/features/controls/CaptureControl.tsx'), 'utf8');
  assert.ok(captureCtrlSrc.includes('type="button" className="capture-command"'));
});

// ---------------------------------------------------------------------------
// R72-T2: Floating Zero-Shift "回到底部" Scroll-Anchor Pill & Streaming State
// ---------------------------------------------------------------------------
test('R72-T2: ScrollToBottomPill renders idle/streaming variants and sticky scroll distinguishes shrinkage vs scroll-up', () => {
  assert.equal(chatStreamMod.computeStickyScrollAtBottom(1000, 500, 500), true);
  assert.equal(chatStreamMod.computeStickyScrollAtBottom(1000, 460, 500), true);
  assert.equal(chatStreamMod.computeStickyScrollAtBottom(1000, 451, 500), false);

  // Content shrinkage while pinned at bottom (e.g. Scheme 2A trace auto-collapse) clamps scrollTop
  // downward with remaining <= 2px — MUST stay pinned with zero phantom "回到底部" pill.
  assert.deepEqual(
    chatStreamMod.resolveStickyScrollState({
      scrollHeight: 1100,
      scrollTop: 500,
      clientHeight: 600,
      lastScrollTop: 1000,
      smoothJumping: false,
    }),
    { following: true, atLatest: true, smoothJumping: false, ignoredDuringSmoothJump: false },
  );

  // Genuine user upward scroll (> 4px from bottom) MUST immediately detach even within threshold.
  assert.deepEqual(
    chatStreamMod.resolveStickyScrollState({
      scrollHeight: 1600,
      scrollTop: 988,
      clientHeight: 600,
      lastScrollTop: 1000,
      smoothJumping: false,
    }),
    { following: false, atLatest: false, smoothJumping: false, ignoredDuringSmoothJump: false },
  );

  // Smooth jump travelling downward keeps pill hidden without flickering; user scroll-up cancels it.
  assert.deepEqual(
    chatStreamMod.resolveStickyScrollState({
      scrollHeight: 2400,
      scrollTop: 650,
      clientHeight: 600,
      lastScrollTop: 200,
      smoothJumping: true,
    }),
    { following: true, atLatest: true, smoothJumping: true, ignoredDuringSmoothJump: true },
  );
  assert.deepEqual(
    chatStreamMod.resolveStickyScrollState({
      scrollHeight: 2400,
      scrollTop: 1780,
      clientHeight: 600,
      lastScrollTop: 1700,
      smoothJumping: true,
    }),
    { following: true, atLatest: true, smoothJumping: false, ignoredDuringSmoothJump: false },
  );
  assert.deepEqual(
    chatStreamMod.resolveStickyScrollState({
      scrollHeight: 2400,
      scrollTop: 840,
      clientHeight: 600,
      lastScrollTop: 900,
      smoothJumping: true,
    }),
    { following: false, atLatest: false, smoothJumping: false, ignoredDuringSmoothJump: false },
  );

  const hiddenHtml = renderToStaticMarkup(
    createElement(chatStreamMod.ScrollToBottomPill, { visible: false, onJump: () => {} }),
  );
  assert.equal(hiddenHtml, '');

  const idleHtml = renderToStaticMarkup(
    createElement(chatStreamMod.ScrollToBottomPill, { visible: true, streaming: false, onJump: () => {} }),
  );
  assert.ok(idleHtml.includes('data-testid="scroll-to-bottom-pill"'));
  assert.ok(idleHtml.includes('回到底部'));
  assert.ok(!idleHtml.includes('scroll-latest-live-dot'));

  const streamingHtml = renderToStaticMarkup(
    createElement(chatStreamMod.ScrollToBottomPill, { visible: true, streaming: true, onJump: () => {} }),
  );
  assert.ok(streamingHtml.includes('正在生成 · 回到底部'));
  assert.ok(streamingHtml.includes('scroll-latest-live-dot'));
  assert.ok(streamingHtml.includes('data-streaming="true"'));

  const flagshipCss = fs.readFileSync(path.join(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.match(flagshipCss, /\.scroll-latest-wrap\s*\{[^}]*height:\s*0;[^}]*overflow:\s*visible;/);
});

// ---------------------------------------------------------------------------
// R72-T3: Sidebar 历史对话 IME Escape Safety, Delete Cancel & Active Accent
// ---------------------------------------------------------------------------
test('R72-T3: AppSidebar history rename/search/delete respect IME Escape and active item has crisp brand bar', () => {
  const sidebarSrc = fs.readFileSync(path.join(root, 'src/app/AppSidebar.tsx'), 'utf8');
  assert.ok(sidebarSrc.includes('renameCancelledRef'), 'Inline rename Escape must guard against blur-commit race');
  const imeMatches = sidebarSrc.match(/isComposing/g) || [];
  assert.ok(imeMatches.length >= 4, 'All sidebar search inputs (settings + history), inline rename, and delete confirmation must guard IME composition');

  const workspaceCss = fs.readFileSync(path.join(root, 'src/features/settings/workspace.css'), 'utf8');
  assert.ok(workspaceCss.includes('.rail-history-item.is-active::before'), 'Active history session must display crisp brand accent indicator');
});

// ---------------------------------------------------------------------------
// R72-T4: Knowledge Graph Mutual Exclusion, Drawer Resize Shift & Undo/Redo Toasts
// ---------------------------------------------------------------------------
test('R72-T4: Graph floating bars are strictly mutually exclusive, hide on marquee, and canvas resize keeps center anchored', () => {
  // Single-node vs multi-node vs marquee mutual exclusion
  assert.equal(
    graphEdgeMod.resolveGraphFloatingBarMode({ isList: false, selectedCount: 1, hasChosenNode: true, marqueeActive: false }),
    'single',
  );
  assert.equal(
    graphEdgeMod.resolveGraphFloatingBarMode({ isList: false, selectedCount: 2, hasChosenNode: true, marqueeActive: false }),
    'multi',
  );
  assert.equal(
    graphEdgeMod.resolveGraphFloatingBarMode({ isList: false, selectedCount: 1, hasChosenNode: true, marqueeActive: true }),
    'none',
    'Active marquee box drag must suppress floating bars to prevent overlap',
  );
  assert.equal(
    graphEdgeMod.resolveGraphFloatingBarMode({ isList: true, selectedCount: 2, hasChosenNode: true, marqueeActive: false }),
    'none',
  );

  // Drawer open/close camera center compensation
  assert.deepEqual(graphEdgeMod.computeDrawerResizeCameraShift(1000, 644, 700, 700), { dx: -178, dy: 0 });
  assert.deepEqual(graphEdgeMod.computeDrawerResizeCameraShift(644, 1000, 700, 700), { dx: 178, dy: 0 });
  assert.deepEqual(graphEdgeMod.computeDrawerResizeCameraShift(0, 1000, 0, 700), { dx: 0, dy: 0 });

  // Undo/Redo toast helper
  assert.equal(graphEdgeMod.formatUndoRedoToast('undo', '更新节点', 2), '已撤销：更新节点（还可撤销 2 步）');
  assert.equal(graphEdgeMod.formatUndoRedoToast('redo', '建立关联', 0), '已重做：建立关联');

  // Verify MemoryGraphPane & GraphSurface wiring
  const paneSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(paneSrc.includes('resolveGraphFloatingBarMode'));
  assert.ok(paneSrc.includes('has-selection-bar'), 'Collapsed cluster controls must shift up when floating bar is visible');
  const surfaceSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');
  assert.ok(surfaceSrc.includes('computeDrawerResizeCameraShift'));
  assert.ok(surfaceSrc.includes('!activePath && (layoutMode === \'flow\' || layoutMode === \'hierarchy\')'));
});

// ---------------------------------------------------------------------------
// R72-T5: Dark Obsidian SVG / 2x PNG Export High Contrast & Shortest-Path Pill Backdrop
// ---------------------------------------------------------------------------
test('R72-T5: buildGraphExportSvg renders Precision Aero Dark Obsidian high-contrast palette and pill-backed path labels', () => {
  const nodes = [
    { id: 'p1', kind: 'project', label: '星桥混合检索引擎', availability: 'ready', entity: null, time_label: null, source: null },
    { id: 'n1', kind: 'person', label: '林知微', availability: 'ready', entity: null, time_label: null, source: null },
  ];
  const edges = [
    { id: 'e1', from: 'n1', to: 'p1', label: '架构负责', count: 2, pending: false },
  ];
  const positions = new Map([
    ['p1', { x: 240, y: 80 }],
    ['n1', { x: -120, y: 80 }],
  ]);
  const sizes = new Map([
    ['p1', { width: 176, height: 52 }],
    ['n1', { width: 132, height: 48 }],
  ]);
  const activePath = {
    nodeIds: ['n1', 'p1'],
    edgeKeys: new Set(['e1']),
    hops: 1,
    steps: [{ fromId: 'n1', fromLabel: '林知微', toId: 'p1', toLabel: '星桥混合检索引擎', relationLabel: '架构负责' }],
  };

  const darkBuilt = visualExportMod.buildGraphExportSvg({
    nodes,
    edges,
    positions,
    sizes,
    activePath,
    dark: true,
  });
  assert.ok(darkBuilt.svg.includes('fill="#0F1422"'), 'Dark Obsidian export must use deep Precision Aero canvas');
  assert.ok(darkBuilt.svg.includes('fill="#182034"'), 'Dark Obsidian export must use crisp elevated node cards');
  assert.ok(darkBuilt.svg.includes('fill="#F8FAFC"'), 'Dark Obsidian export must use high-contrast title ink');
  assert.ok(darkBuilt.svg.includes('fill="#132A27"'), 'Dark shortest-path edge label must have readable pill backdrop');
  assert.ok(darkBuilt.svg.includes('架构负责'));

  const lightBuilt = visualExportMod.buildGraphExportSvg({
    nodes,
    edges,
    positions,
    sizes,
    activePath,
    dark: false,
  });
  assert.ok(lightBuilt.svg.includes('fill="#ECFDF5"'), 'Light shortest-path edge label must have readable pill backdrop');

  const exportModalSrc = fs.readFileSync(path.join(root, 'src/features/graph/KbExportModal.tsx'), 'utf8');
  assert.ok(exportModalSrc.includes("dataset.appearanceMode === 'dark'"), 'KbExportModal must sync default visual export theme with active Dark/Light mode');
  assert.ok(exportModalSrc.includes('e.isComposing || e.keyCode === 229'));
});
