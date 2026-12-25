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
  const out = path.join(cacheDir, `mw-r75-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const trailMod = await loadTs('src/app/navigationTrailHelpers.ts');
const shortcutsMod = await loadTs('src/components/keyboardShortcutsData.ts');
const localMcpMod = await loadTs('src/features/settings/LocalMcpCard.tsx');

// ---------------------------------------------------------------------------
// R75-T1: Cross-View Navigation Trail, Alt+Left Guard & VirtualList Scroll Math
// ---------------------------------------------------------------------------
test('R75-T1: navigationTrailHelpers manages LIFO trail dedupe, Alt+Left safety, and virtual card scroll math', () => {
  let stack = [];
  stack = trailMod.pushNavigationTrail(stack, { page: 'chat' });
  assert.equal(stack.length, 1);
  assert.equal(stack[0].label, '返回原对话');

  // Consecutive identical snapshot deduplicates cleanly
  stack = trailMod.pushNavigationTrail(stack, { page: 'chat' });
  assert.equal(stack.length, 1);

  stack = trailMod.pushNavigationTrail(stack, { page: 'timeline', timelineTab: 'records', date: '2026-12-20' });
  assert.equal(stack[1].label, '返回时间线');

  stack = trailMod.pushNavigationTrail(stack, { page: 'graph', graphPeopleOpen: true });
  assert.equal(stack[2].label, '返回人物档案');

  // Cap maxDepth cleanly
  for (let i = 0; i < 10; i += 1) {
    stack = trailMod.pushNavigationTrail(stack, { page: 'timeline', date: `2026-12-${String(10 + i).padStart(2, '0')}` }, 6);
  }
  assert.equal(stack.length, 6);

  const popped = trailMod.popNavigationTrail(stack);
  assert.equal(popped.entry?.date, '2026-12-19');
  assert.equal(popped.nextStack.length, 5);
  assert.deepEqual(trailMod.popNavigationTrail([]), { entry: null, nextStack: [] });

  assert.equal(trailMod.formatReturnTrailLabel({ page: 'timeline', timelineTab: 'observations' }), '返回原话观察');
  assert.equal(trailMod.formatReturnTrailLabel({ page: 'timeline', timelineTab: 'reports' }), '返回汇报产物');
  assert.equal(trailMod.formatReturnTrailLabel({ page: 'graph', graphPeopleOpen: false }), '返回知识图谱');

  // Alt+Left shortcut respects IME, editable inputs, and open modals
  assert.equal(trailMod.isAltBackShortcut({ key: 'ArrowLeft', altKey: true }, { tagName: 'DIV' }, false), true);
  assert.equal(trailMod.isAltBackShortcut({ key: 'ArrowLeft', altKey: true, isComposing: true }, { tagName: 'DIV' }, false), false);
  assert.equal(trailMod.isAltBackShortcut({ key: 'ArrowLeft', altKey: true }, { tagName: 'INPUT' }, false), false);
  assert.equal(trailMod.isAltBackShortcut({ key: 'ArrowLeft', altKey: true }, { tagName: 'TEXTAREA' }, false), false);
  assert.equal(trailMod.isAltBackShortcut({ key: 'ArrowLeft', altKey: true }, { tagName: 'DIV', isContentEditable: true }, false), false);
  assert.equal(trailMod.isAltBackShortcut({ key: 'ArrowLeft', altKey: true }, { tagName: 'DIV' }, true), false);
  assert.equal(trailMod.isAltBackShortcut({ key: 'ArrowLeft', altKey: true, ctrlKey: true }, { tagName: 'DIV' }, false), false);

  // Timeline scroll restoration gating
  const snap = {
    date: '2026-12-20',
    scrollTop: 320,
    selectedId: 'e-1',
    sourceFilter: 'all',
    archiveMode: 'active',
    projectFilter: '',
    personFilter: '',
    queryText: '',
    allDatesMode: false,
    todoFocusOnly: false,
    modalityFocus: null,
  };
  assert.equal(trailMod.shouldRestoreTimelineScroll(snap, '2026-12-20', false), true);
  assert.equal(trailMod.shouldRestoreTimelineScroll(snap, '2026-12-25', false), false);
  assert.equal(trailMod.shouldRestoreTimelineScroll(snap, '2026-12-20', true), false, 'Fresh target jump overrides saved scroll');
  assert.equal(trailMod.shouldRestoreTimelineScroll({ ...snap, allDatesMode: true }, '2026-12-25', false), true);

  // VirtualList card scroll math
  assert.equal(
    trailMod.computeCardScrollTopForIndex({
      index: 1,
      estimatedItemHeight: 108,
      gap: 6,
      listOffsetTop: 120,
      currentScrollTop: 0,
      viewportHeight: 600,
    }),
    null,
    'Already visible card should not jump scrollTop',
  );
  const scrollDown = trailMod.computeCardScrollTopForIndex({
    index: 12,
    estimatedItemHeight: 108,
    gap: 6,
    listOffsetTop: 120,
    currentScrollTop: 0,
    viewportHeight: 600,
  });
  assert.ok(scrollDown !== null && scrollDown > 900, 'Off-screen lower card computes exact scrollTop');
});

// ---------------------------------------------------------------------------
// R75-T2: Cross-Date KB Event Jump, Anti-Yank, Return Trail & New-Chat Invariant
// ---------------------------------------------------------------------------
test('R75-T2: main.tsx & TimelineWorkspace enforce cross-date KB fallback, return trail, and sidebar New Chat invariant', () => {
  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('kbQueryTimeline({date:null,archive_mode:\'all\'})'), 'main.tsx must fall back to KB timeline lookup when locate_event misses KB-only entries');
  assert.ok(!mainSrc.includes('通知目标暂不可读取'), 'KB-only event jump must never flash bogus legacy error banner');
  assert.ok(mainSrc.includes('setTarget({id:eventId,nonce:Date.now()})'), 'Repeat clicks on same event must bump nonce');
  assert.ok(mainSrc.includes('savedChat.onNewChat({silent:true})'), 'Sidebar Chat click must keep AGENTS.md clean New Chat invariant');
  assert.ok(mainSrc.includes('const handleReturnTrail=useCallback'), 'Return trail pops back to live Chat/Timeline/Graph without calling onNewChat');
  assert.ok(mainSrc.includes('timelineViewStateRef'), 'Timeline scroll/filter snapshot persists across cross-view drill-downs');

  const tlSrc = fs.readFileSync(path.join(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.ok(tlSrc.includes('appliedTargetKeyRef'), 'TimelineWorkspace must apply targetEventId once per nonce so subsequent clicks are never yanked back');
  assert.ok(tlSrc.includes("`${targetEventId}:${targetEventNonce}:${targetEventArchived ? 1 : 0}`"), 'TimelineWorkspace jump key must include targetEventArchived so async archived KB lookup switches archiveMode even on same nonce');
  assert.ok(tlSrc.includes('scrollEntryIntoView'), 'TimelineWorkspace keyboard & target jumps must auto-scroll virtualized cards into view');
});

// ---------------------------------------------------------------------------
// R75-T3: SourceDrawer Modal Isolation, Task Drawer Safety & type="button" Sweep
// ---------------------------------------------------------------------------
test('R75-T3: SourceDrawer isolates modal keyboard shortcuts, Task Drawer restores focus, and all buttons declare type', () => {
  const drawerSrc = fs.readFileSync(path.join(root, 'src/features/evidence/SourceDrawer.tsx'), 'utf8');
  assert.ok(drawerSrc.includes('role="dialog" aria-modal="true"'), 'SourceDrawer must expose dialog modal semantics so Timeline J/K/N never fires underneath');

  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('taskDrawerTriggerRef'), 'Task Drawer must restore focus on close');
  assert.ok(mainSrc.includes('className="task-drawer-backdrop" onMouseDown='), 'Task Drawer backdrop must dismiss on onMouseDown (not drag-release onClick)');
  const rawMainBtns = mainSrc.match(/<button(?![^>]*\btype=)/g) || [];
  assert.equal(rawMainBtns.length, 0, 'Every button in main.tsx must declare explicit type="button"');

  const topBarSrc = fs.readFileSync(path.join(root, 'src/app/TimelineTopBar.tsx'), 'utf8');
  const rawTopBtns = topBarSrc.match(/<button(?![^>]*\btype=)/g) || [];
  assert.equal(rawTopBtns.length, 0, 'Every button in TimelineTopBar.tsx must declare explicit type="button"');

  const globalGroup = shortcutsMod.WORKBENCH_SHORTCUT_GROUPS.find(g => g.id === 'global');
  assert.ok(globalGroup?.items.some(it => it.keys.includes('Alt') && it.keys.includes('←')), 'KeyboardShortcutsModal must document Alt+← return trail shortcut');
});

// ---------------------------------------------------------------------------
// R75-T4: Multi-Client LocalMcpCard (Live Runtime Paths + Zero-.pyc -B + Prompts)
// ---------------------------------------------------------------------------
test('R75-T4: LocalMcpCard uses live python_path/mcp_script_path, emits -B + PYTHONDONTWRITEBYTECODE=1 across all clients, and shows capabilities', () => {
  const slimStatus = {
    enabled: true,
    running: true,
    bind_url: 'http://127.0.0.1:54321',
    discovery_path: 'C:\\Users\\Alice\\AppData\\Local\\MemoWeave\\profiles\\default\\local-mcp-bridge.json',
    token_hint: 'ab12••••ef89',
    python_path: 'C:\\Users\\Alice\\AppData\\Local\\MemoWeave\\runtimes\\local-runtime\\python\\python.exe',
    mcp_script_path: 'C:\\Users\\Alice\\AppData\\Local\\MemoWeave\\runtimes\\local-runtime\\workers\\execution\\memoweave_mcp.py',
    capabilities: ['tools', 'resources', 'prompts', 'health'],
  };

  const jsonParsed = JSON.parse(localMcpMod.buildLocalMcpClientSnippet('json', slimStatus));
  assert.equal(jsonParsed.mcpServers.memoweave.command, slimStatus.python_path);
  assert.equal(jsonParsed.mcpServers.memoweave.args[0], '-B');
  assert.equal(jsonParsed.mcpServers.memoweave.args[1], slimStatus.mcp_script_path);
  assert.equal(jsonParsed.mcpServers.memoweave.env.PYTHONDONTWRITEBYTECODE, '1');

  const codexToml = localMcpMod.buildLocalMcpClientSnippet('codex', slimStatus);
  assert.ok(codexToml.includes('[mcp_servers.memoweave]'));
  assert.ok(codexToml.includes('"-B"'));
  assert.ok(codexToml.includes('PYTHONDONTWRITEBYTECODE = "1"'));
  assert.ok(codexToml.includes('runtimes\\\\local-runtime\\\\python\\\\python.exe'));

  const hermesYaml = localMcpMod.buildLocalMcpClientSnippet('hermes', slimStatus);
  assert.ok(hermesYaml.includes('mcp_servers:'));
  assert.ok(hermesYaml.includes('- "-B"'));
  assert.ok(hermesYaml.includes('PYTHONDONTWRITEBYTECODE: "1"'));

  const doctorCmd = localMcpMod.buildLocalMcpClientSnippet('doctor', slimStatus);
  assert.ok(doctorCmd.includes(' -B '));
  assert.ok(doctorCmd.includes('--doctor'));
  assert.ok(doctorCmd.includes('--discovery-file'));
  assert.ok(!doctorCmd.includes('\\\\'), 'PowerShell --doctor command must use single backslashes (never JSON-escaped \\\\)');
  assert.ok(doctorCmd.includes(`'${slimStatus.python_path}'`), 'PowerShell --doctor command must single-quote paths to prevent $ expansion');
  const quoteEdge = localMcpMod.buildLocalMcpClientSnippet('doctor', {
    discovery_path: "C:\\Users\\O'Neil$1\\local-mcp-bridge.json",
    python_path: "C:\\Users\\O'Neil$1\\python.exe",
    mcp_script_path: "C:\\Users\\O'Neil$1\\memoweave_mcp.py",
  });
  assert.ok(quoteEdge.includes("'C:\\Users\\O''Neil$1\\python.exe'"), 'PowerShell single-quote helper must escape apostrophes as doubled single quotes');

  const html = renderToStaticMarkup(
    createElement(localMcpMod.LocalMcpCard, {
      connected: true,
      refreshRevision: 0,
      initialStatus: slimStatus,
    }),
  );
  assert.ok(html.includes('data-testid="local-mcp-capabilities"'));
  assert.ok(html.includes('记忆资源 (6)'));
  assert.ok(html.includes('工作流提示词 (6)'));
  assert.ok(html.includes('meeting_prep'));
  assert.ok(html.includes('strategic_review'));
  assert.ok(html.includes('memoweave://kb/workstream-insights'));
  assert.ok(html.includes('data-testid="local-mcp-client-tabs"'));
  assert.ok(html.includes('Codex CLI'));
  assert.ok(html.includes('Hermes'));
  assert.ok(html.includes('连接自检'));

  // Dynamic capability count parsing from status.capabilities / explicit counts
  const dynamicHtml = renderToStaticMarkup(
    createElement(localMcpMod.LocalMcpCard, {
      connected: true,
      refreshRevision: 0,
      initialStatus: {
        ...slimStatus,
        capabilities: ['tools', 'resources:7', 'prompts:8', 'health'],
      },
    }),
  );
  assert.ok(dynamicHtml.includes('记忆资源 (7)'));
  assert.ok(dynamicHtml.includes('工作流提示词 (8)'));
});

// ---------------------------------------------------------------------------
// R75-T5: Compact 1024x720 & Reduced-Motion Safety Across Phase 3 Styles
// ---------------------------------------------------------------------------
test('R75-T5: Phase 3 stylesheets include 1024x720 compact breakpoints and prefers-reduced-motion guards', () => {
  const aeroCss = fs.readFileSync(path.join(root, 'src/styles/precision-aero.css'), 'utf8');
  assert.ok(aeroCss.includes('.nav-return-pill'), 'precision-aero.css must style .nav-return-pill');
  assert.ok(aeroCss.includes('@media (max-width: 1120px)'), 'precision-aero.css must include 1024x720 compact responsive rules');
  assert.ok(aeroCss.includes('.nav-return-pill,\n  .kb-modal'), 'prefers-reduced-motion must include .nav-return-pill');

  const mcpCss = fs.readFileSync(path.join(root, 'src/features/settings/local-mcp-card.css'), 'utf8');
  assert.ok(mcpCss.includes('grid-template-columns: minmax(0, 1fr)'), 'local-mcp-details must prevent CSS grid blowout from long Windows paths in <pre>');
  assert.ok(mcpCss.includes('prefers-reduced-motion'), 'local-mcp-card.css must guard .local-mcp-client-tab with prefers-reduced-motion');
});
