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
  const out = path.join(cacheDir, `mw-r70-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const paletteHelpersMod = await loadTs('src/features/search/commandPaletteHelpers.ts');
const quickSearchModalMod = await loadTs('src/features/search/QuickSearchModal.tsx');
const cameraSpringMod = await loadTs('src/features/graph/graphCameraSpring.ts');
const singleNodeBarMod = await loadTs('src/features/graph/GraphSingleNodeBar.tsx');
const inlineCitationMod = await loadTs('src/features/chat/InlineCitationPopover.tsx');
const timelineQuickMod = await loadTs('src/features/timeline/timelineQuickCaptureHelpers.ts');
const appSidebarMod = await loadTs('src/app/AppSidebar.tsx');
const timelineTopBarMod = await loadTs('src/app/TimelineTopBar.tsx');

// ---------------------------------------------------------------------------
// 1. Global Command Palette (Ctrl+K) Helpers & Search Ranking
// ---------------------------------------------------------------------------
test('R70-T1: Command Palette instant actions, chat search, smart date jumps & recent jump persistence', () => {
  const actionsLight = paletteHelpersMod.buildInstantActions({
    effectiveTheme: 'light',
    appearanceMode: 'light',
    capturePaused: false,
    captureBlocked: false,
    proactiveEnabled: true,
    today: '2026-12-25',
  });
  assert.ok(actionsLight.some(a => a.id === 'toggle_theme' && a.label.includes('深色曜石')));
  assert.ok(actionsLight.some(a => a.id === 'toggle_capture' && a.label.includes('暂停')));

  const actionsDarkBlocked = paletteHelpersMod.buildInstantActions({
    effectiveTheme: 'dark',
    appearanceMode: 'dark',
    capturePaused: true,
    captureBlocked: true,
    today: '2026-12-25',
  });
  assert.ok(actionsDarkBlocked.some(a => a.id === 'toggle_theme' && a.label.includes('浅色珍珠')));
  assert.ok(actionsDarkBlocked.some(a => a.id === 'toggle_capture' && a.label.includes('急停')));

  // Empty query returns pinned instant actions; keyword queries rank relevant matches
  const emptyFiltered = paletteHelpersMod.filterInstantActions(actionsLight, '');
  assert.ok(emptyFiltered.length >= 4 && emptyFiltered.every(a => a.pinnedOnEmpty));
  const darkSearch = paletteHelpersMod.filterInstantActions(actionsLight, 'dark 主题');
  assert.ok(darkSearch.length >= 1);
  assert.ok(darkSearch.some(a => a.id === 'theme_dark' || a.id === 'toggle_theme'));
  assert.equal(paletteHelpersMod.filterInstantActions(actionsLight, '完全不存在xyz999').length, 0);

  // Historical Chat search across title & turn bodies, pinned priority
  const sampleSessions = [
    {
      id: 's1',
      title: '星桥灰度发布方案',
      backend: 'builtin_pi',
      model: 'gpt',
      updated_at_ms: 1_766_600_000_000,
      pinned: false,
      turns: [{ id: 't1', question: '确认灰度节点', answer: '下周二上午先切 10% 流量', citations: [], state: 'completed', created_at_ms: 1_766_600_000_000 }],
    },
    {
      id: 's2',
      title: 'Q4 预算复盘',
      backend: 'codex',
      model: 'o3',
      updated_at_ms: 1_766_500_000_000,
      pinned: true,
      turns: [{ id: 't2', question: '服务器扩容成本', answer: '预计节省 18% 算力开支', citations: [], state: 'completed', created_at_ms: 1_766_500_000_000 }],
    },
  ];
  const recentChats = paletteHelpersMod.searchSavedChatSessions(sampleSessions, '');
  assert.equal(recentChats.length, 2);
  assert.equal(recentChats[0].session.id, 's2', 'Pinned chat must surface first on empty query');

  const bodyHit = paletteHelpersMod.searchSavedChatSessions(sampleSessions, '算力开支');
  assert.equal(bodyHit.length, 1);
  assert.equal(bodyHit[0].session.id, 's2');
  assert.equal(bodyHit[0].matchedIn, 'turn');
  assert.ok(bodyHit[0].snippet.includes('算力开支'));

  const titleHit = paletteHelpersMod.searchSavedChatSessions(sampleSessions, '星桥');
  assert.equal(titleHit.length, 1);
  assert.equal(titleHit[0].matchedIn, 'title');

  // Smart date jumps & local-timezone ISO date formatting (never UTC-drifted)
  assert.equal(paletteHelpersMod.formatLocalIsoDate(new Date(2026, 11, 25, 0, 15, 0)), '2026-12-25');
  assert.equal(paletteHelpersMod.parseTimelineDateJump('今天', '2026-12-25')?.date, '2026-12-25');
  assert.equal(paletteHelpersMod.parseTimelineDateJump('昨天', '2026-12-25')?.date, '2026-12-24');
  assert.equal(paletteHelpersMod.parseTimelineDateJump('前天', '2026-12-25')?.date, '2026-12-23');
  assert.equal(paletteHelpersMod.parseTimelineDateJump('2026-11-09', '2026-12-25')?.date, '2026-11-09');
  assert.equal(paletteHelpersMod.parseTimelineDateJump('12月8日', '2026-12-25')?.date, '2026-12-08');
  assert.equal(paletteHelpersMod.parseTimelineDateJump('2026-02-30', '2026-12-25'), null, 'Invalid Feb 30 must be rejected');
  assert.equal(paletteHelpersMod.parseTimelineDateJump('13-40', '2026-12-25'), null, 'Invalid month/day must be rejected');

  // Calm Chinese copy: zero graph jargon (Ego) in user-facing action descriptions
  assert.ok(actionsLight.every(a => !/\bEgo\b/i.test(`${a.label} ${a.description}`)), 'Command Palette actions must not leak Ego jargon');

  // Recent jump persistence with mock Storage (dedupe + MRU cap at 5 + corrupt resilience)
  const storeMap = new Map();
  const mockStorage = {
    getItem: k => storeMap.get(k) ?? null,
    setItem: (k, v) => storeMap.set(k, v),
    removeItem: k => storeMap.delete(k),
  };
  for (let i = 1; i <= 7; i += 1) {
    paletteHelpersMod.recordRecentPaletteJump(
      { id: `node-${i}`, kind: 'graph_node', label: `节点 ${i}`, targetId: `n${i}` },
      mockStorage,
    );
  }
  const saved = paletteHelpersMod.readRecentPaletteJumps(mockStorage);
  assert.equal(saved.length, 5, 'Recent jumps must cap cleanly at 5');
  assert.equal(saved[0].targetId, 'n7', 'Newest jump must be first');

  // Re-visiting an older target promotes it to top without duplicating
  paletteHelpersMod.recordRecentPaletteJump(
    { id: 'node-5', kind: 'graph_node', label: '节点 5', targetId: 'n5' },
    mockStorage,
  );
  const promoted = paletteHelpersMod.readRecentPaletteJumps(mockStorage);
  assert.equal(promoted.length, 5);
  assert.equal(promoted[0].targetId, 'n5');
  assert.equal(promoted.filter(x => x.targetId === 'n5').length, 1);

  mockStorage.setItem('memoweave.command_palette.recent.v1', '{broken-json');
  assert.deepEqual(paletteHelpersMod.readRecentPaletteJumps(mockStorage), []);
  paletteHelpersMod.clearRecentPaletteJumps(mockStorage);
});

// ---------------------------------------------------------------------------
// 2. Global Command Palette SSR, Preview Pane & Escape Isolation
// ---------------------------------------------------------------------------
test('R70-T2: QuickSearchModal renders Command Palette actions & preview even when memoryReady=false and isolates Escape', () => {
  const html = renderToStaticMarkup(
    createElement(quickSearchModalMod.QuickSearchModal, {
      open: true,
      memoryReady: false,
      today: '2026-12-25',
      appearance: { shape: 'stacked', mode: 'light', primary: '#3B66F5', secondary: '#0D9488', font_size_px: 14 },
      chatSessions: [
        {
          id: 'c1',
          title: '产品路线图对齐',
          backend: 'builtin_pi',
          model: 'gpt',
          updated_at_ms: Date.now(),
          turns: [{ id: 't1', question: '下月目标', answer: '聚焦桌面端打磨', citations: [], state: 'completed', created_at_ms: Date.now() }],
        },
      ],
      onClose: () => {},
      onOpenMemorySettings: () => {},
      onOpenTask: () => {},
      onOpenEvent: () => {},
      onOpenGraph: () => {},
      onAskChat: () => {},
      onNewChat: () => {},
      onSelectChatSession: () => {},
    }),
  );

  assert.ok(html.includes('data-testid="command-palette-modal"'));
  assert.ok(html.includes('data-testid="command-palette-preview"'), 'Instant Preview Pane must render for active item');
  assert.ok(html.includes('新建对话'), 'Instant actions must render on empty query');
  assert.ok(html.includes('产品路线图对齐'), 'Recent chats must render on empty query');
  assert.ok(!html.includes('disabled=""'), 'Command Palette input must stay usable even when memoryReady=false');
  assert.ok(html.includes('开启工作记忆'), 'Must still offer calm CTA to enable memory');

  const modalSrc = fs.readFileSync(path.join(root, 'src/features/search/QuickSearchModal.tsx'), 'utf8');
  assert.ok(modalSrc.includes("window.addEventListener('keydown', onKey, true)"), 'Command Palette must capture Escape before Chat abort handler');
  assert.ok(modalSrc.includes('event.isComposing || event.keyCode === 229'), 'Command Palette keydown must respect IME composition on Escape/Arrows');
  assert.ok(modalSrc.includes('event.stopPropagation()'), 'Escape must stopPropagation so live Chat streams are never aborted');
  assert.ok(modalSrc.includes('formatLocalIsoDate()'), 'open_timeline_today must fall back cleanly to local date when today is unset');
  assert.ok(modalSrc.includes('previousFocusRef'), 'Command Palette must restore focus cleanly on dismiss');
  assert.ok(!modalSrc.includes("'有冲突'"), 'Calm copy: avoid harsh 有冲突 label');
});

// ---------------------------------------------------------------------------
// 3. Knowledge Graph Fluid Ergonomics: Fly-To Math, Single-Node Bar & Keyboard/Escape
// ---------------------------------------------------------------------------
test('R70-T3: Graph camera fly-to math, Single-Node Floating Action Bar, keyboard shortcuts & Drawer Escape safety', () => {
  const cam = { scale: 0.45, tx: 100, ty: 80 };
  const pose = cameraSpringMod.computeFocusNodePose({ x: 300, y: 200 }, cam, 1000, 600);
  assert.equal(pose.scale, 0.92, 'Zoomed-out camera should smoothly zoom up to readable minScale');
  assert.ok(Math.abs(300 * pose.scale + pose.tx - 500) < 0.01, 'Focused node X must land at viewport center');
  assert.ok(Math.abs(200 * pose.scale + pose.ty - 300) < 0.01, 'Focused node Y must land at viewport center');

  const alreadyZoomed = cameraSpringMod.computeFocusNodePose({ x: 50, y: -40 }, { scale: 1.25, tx: 0, ty: 0 }, 800, 600);
  assert.equal(alreadyZoomed.scale, 1.25, 'Comfortable existing zoom must be preserved without jarring bounce');

  assert.equal(
    cameraSpringMod.isWorldPointComfortablyVisible({ x: 200, y: 200 }, { scale: 1, tx: 100, ty: 100 }, 800, 600, 96),
    true,
  );
  assert.equal(
    cameraSpringMod.isWorldPointComfortablyVisible({ x: 900, y: 200 }, { scale: 1, tx: 0, ty: 0 }, 800, 600, 96),
    false,
  );

  // GraphSingleNodeBar SSR
  assert.equal(
    renderToStaticMarkup(
      createElement(singleNodeBarMod.GraphSingleNodeBar, {
        node: null,
        onFlyTo: () => {},
        onExpandEgo: () => {},
        onStartChat: () => {},
        onQuickEdit: () => {},
        onClear: () => {},
      }),
    ),
    '',
  );

  const sampleNode = {
    id: 'proj:aero',
    kind: 'project',
    label: '织记 Precision Aero',
    summary: '',
    tags: [],
    aliases: [],
    archived: false,
    verified: true,
    evidence_count: 3,
    matched: false,
    origin: 'system',
  };
  const barHtml = renderToStaticMarkup(
    createElement(singleNodeBarMod.GraphSingleNodeBar, {
      node: sampleNode,
      isActiveEgoRoot: false,
      onFlyTo: () => {},
      onExpandEgo: () => {},
      onStartChat: () => {},
      onQuickEdit: () => {},
      onClear: () => {},
    }),
  );
  assert.ok(barHtml.includes('data-testid="graph-single-node-bar"'));
  assert.ok(barHtml.includes('聚焦') && barHtml.includes('核心展开') && barHtml.includes('带入对话') && barHtml.includes('编辑'));

  const egoRootBarHtml = renderToStaticMarkup(
    createElement(singleNodeBarMod.GraphSingleNodeBar, {
      node: sampleNode,
      isActiveEgoRoot: true,
      onFlyTo: () => {},
      onExpandEgo: () => {},
      onStartChat: () => {},
      onQuickEdit: () => {},
      onClear: () => {},
    }),
  );
  assert.ok(!egoRootBarHtml.includes('核心展开'), 'Already-active Ego root must hide duplicate 核心展开 button');

  // Verify keyboard shortcuts (+/-/0/F/Enter), drag-region isolation, and Drawer Escape isolation
  const graphPaneSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(!graphPaneSrc.includes('<div className="graph-heading" data-tauri-drag-region>'), 'graph-heading must isolate drag region onto spacers');
  assert.ok(graphPaneSrc.includes('className="graph-heading-drag" data-tauri-drag-region'));
  assert.ok(graphPaneSrc.includes("e.key === '+' || e.key === '='"));
  assert.ok(graphPaneSrc.includes("e.key === '-' || e.key === '_'"));
  assert.ok(graphPaneSrc.includes("e.key === '0'"));
  assert.ok(graphPaneSrc.includes('camera.current?.focusNode(peerId)'));

  const inspectorSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphInspectorDrawer.tsx'), 'utf8');
  assert.ok(inspectorSrc.includes("window.addEventListener('keydown', onKey, true)"), 'Inspector Escape must run in capture phase');
  assert.ok(inspectorSrc.includes('e.stopPropagation()'), 'Inspector Escape must not double-close drawer when exiting edit mode');
  assert.ok(inspectorSrc.includes('relTargetFilter'), 'Inline relation form must provide target node search filter');
  assert.ok(inspectorSrc.includes('tagsKey') && inspectorSrc.includes('aliasesKey'), 'Edit form must resync tags and aliases on node update');
});

// ---------------------------------------------------------------------------
// 4. Rich Evidence: Interactive Citation Hover-Preview Cards & SourcesDrawer Escape
// ---------------------------------------------------------------------------
test('R70-T4: InlineCitationPopover placement math, badges, interactive jump-to-source actions & SourcesDrawer Escape', () => {
  const bounds = { left: 260, right: 1000, top: 48, bottom: 720 };
  assert.deepEqual(
    inlineCitationMod.computeCitationPopoverPlacement({ left: 600, right: 628, top: 320, bottom: 338 }, bounds),
    { align: 'center', placement: 'top' },
  );
  assert.deepEqual(
    inlineCitationMod.computeCitationPopoverPlacement({ left: 270, right: 298, top: 320, bottom: 338 }, bounds),
    { align: 'left', placement: 'top' },
  );
  assert.deepEqual(
    inlineCitationMod.computeCitationPopoverPlacement({ left: 960, right: 988, top: 320, bottom: 338 }, bounds),
    { align: 'right', placement: 'top' },
  );
  assert.deepEqual(
    inlineCitationMod.computeCitationPopoverPlacement({ left: 600, right: 628, top: 80, bottom: 98 }, bounds),
    { align: 'center', placement: 'bottom' },
  );

  assert.deepEqual(inlineCitationMod.resolveCitationFileBadge('D:/Docs/季度规划.pdf'), { ext: 'PDF', tone: 'pdf' });
  assert.deepEqual(inlineCitationMod.resolveCitationFileBadge('会议录音', 'microphone'), { ext: '音频', tone: 'audio' });
  assert.deepEqual(inlineCitationMod.resolveCitationFileBadge('知识背景', 'context', 'C1'), { ext: '图谱', tone: 'context' });

  const localDocHtml = renderToStaticMarkup(
    createElement(inlineCitationMod.InlineCitationBadge, {
      hit: {
        id: 'S1',
        label: 'D:/Projects/Plan/2026架构设计.docx',
        text: '确认桌面端统一采用 Precision Aero 2.0 视觉规范。',
        truncated: false,
        source_kind: 'document',
      },
      onOpen: () => {},
    }),
  );
  assert.ok(localDocHtml.includes('data-citation-id="S1"'));
  assert.ok(localDocHtml.includes('DOCX'));
  assert.ok(localDocHtml.includes('查看依据'));
  assert.ok(localDocHtml.includes('打开文件'));
  assert.ok(localDocHtml.includes('在资源管理器中定位文件'));

  const contextHtml = renderToStaticMarkup(
    createElement(inlineCitationMod.InlineCitationBadge, {
      hit: {
        id: 'C1',
        label: '项目上下文',
        text: '图谱摘要信息',
        truncated: false,
        source_kind: 'context',
      },
      onOpen: () => {},
    }),
  );
  assert.ok(contextHtml.includes('data-kind="context"'));
  assert.ok(contextHtml.includes('查看依据'));
  assert.ok(!contextHtml.includes('打开文件'), 'Graph context citations must not show local file open action');

  const sourcesDrawerSrc = fs.readFileSync(path.join(root, 'src/features/chat/SourcesDrawer.tsx'), 'utf8');
  assert.ok(sourcesDrawerSrc.includes("window.addEventListener('keydown', onKey, true)"));
  assert.ok(sourcesDrawerSrc.includes('e.stopPropagation()'));

  // Inline citation popover visibility must be driven solely by data-open="true" so Escape & click dismiss immediately
  const chatFlagshipCss = fs.readFileSync(path.join(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.ok(chatFlagshipCss.includes('.inline-citation-tooltip[data-open="true"]'));
  assert.ok(!chatFlagshipCss.includes('.inline-citation-wrap:hover .inline-citation-tooltip'), 'CSS :hover must not override Escape/click dismiss');
  assert.ok(!chatFlagshipCss.includes('.inline-citation-wrap:focus-within .inline-citation-tooltip'), 'CSS :focus-within must not override Escape/click dismiss');
});

// ---------------------------------------------------------------------------
// 5. Timeline Quick-Capture, Optimistic Reconciliation & Keyboard Stepping
// ---------------------------------------------------------------------------
test('R70-T5: Timeline quick-capture tag parsing, optimistic entry reconciliation, todo toggle & keyboard stepping', () => {
  assert.equal(timelineQuickMod.parseQuickCaptureDraft('   ', 'note'), null);
  const parsed = timelineQuickMod.parseQuickCaptureDraft('完成接口评审 #架构 #Q4 #架构', 'decision');
  assert.deepEqual(parsed, {
    entryType: 'decision',
    title: '完成接口评审',
    tags: ['架构', 'Q4'],
  });

  const opt = timelineQuickMod.buildOptimisticTimelineEntry(
    { entryType: 'todo', title: '核对发版说明', tags: ['发版'] },
    '2026-12-25',
    '10:15',
    'optimistic:1',
  );
  assert.equal(opt.todo_status, 'open');
  assert.equal(opt.source_type, 'manual');

  const toggled = timelineQuickMod.toggleEntryTodoOptimistically([opt], 'optimistic:1');
  assert.equal(toggled.nextStatus, 'done');
  assert.equal(toggled.next[0].todo_status, 'done');
  assert.equal(opt.todo_status, 'open', 'Optimistic toggle must be immutable');

  const persisted = { ...opt, id: 'kb-tl-99' };
  const reconciled = timelineQuickMod.reconcileOptimisticEntry([opt], 'optimistic:1', persisted);
  assert.equal(reconciled.length, 1);
  assert.equal(reconciled[0].id, 'kb-tl-99');

  const rolledBack = timelineQuickMod.reconcileOptimisticEntry([opt], 'optimistic:1', null);
  assert.equal(rolledBack.length, 0);

  const list = [{ id: 'a' }, { id: 'b' }, { id: 'c' }];
  assert.equal(timelineQuickMod.stepTimelineSelection(list, null, 'next'), 'a');
  assert.equal(timelineQuickMod.stepTimelineSelection(list, 'a', 'next'), 'b');
  assert.equal(timelineQuickMod.stepTimelineSelection(list, 'c', 'next'), 'c');
  assert.equal(timelineQuickMod.stepTimelineSelection(list, 'b', 'prev'), 'a');
  assert.equal(timelineQuickMod.stepTimelineSelection(list, 'a', 'prev'), 'a');
  assert.equal(timelineQuickMod.stepTimelineSelection([], null, 'next'), null);

  const tlSrc = fs.readFileSync(path.join(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.ok(tlSrc.includes('data-testid="tl-quick-capture"'));
  assert.ok(tlSrc.includes('data-testid="tl-loading-skeleton"'));
  assert.ok(tlSrc.includes('stepTimelineSelection'));
  assert.ok(tlSrc.includes("if (sourceFilter !== 'all' && sourceFilter !== 'manual')"), 'Quick-Capture must reset incompatible source filter to prevent flash');
  assert.ok(!tlSrc.includes('toISOString().slice(0, 10)'), 'Timeline must use local ISO date instead of UTC toISOString');
});

// ---------------------------------------------------------------------------
// 6. Detail Perfection Sweep: Drag-Region Isolation, Global Ctrl+N, Calm Copy & Aero CSS
// ---------------------------------------------------------------------------
test('R70-T6: Drag-region isolation on Sidebar & TimelineTopBar, zero 有缺口 jargon, Aero CSS selectors & global Ctrl+N', () => {
  const sidebarHtml = renderToStaticMarkup(
    createElement(appSidebarMod.AppSidebar, {
      settings: false,
      onboardingOpen: false,
      page: 'chat',
      settingsTarget: 'capture',
      status: null,
      audioStatus: null,
      perceptionStatus: null,
      memoryReady: true,
      settingsRevision: 0,
      captureHubOpen: false,
      proactiveBusy: false,
      proactiveError: '',
      onExitSettings: () => {},
      onSelectSettingsGroup: () => {},
      onOpenSearch: () => {},
      onSelectPage: () => {},
      onNewChat: () => {},
      onCaptureHubOpenChange: () => {},
      onToggleProactive: async () => {},
      onOpenSettings: () => {},
      onPerceptionStatus: () => {},
      onRefreshStatus: async () => {},
      onRefreshCaptureStatus: () => {},
      onOpenTask: () => {},
      onNotificationsOpenChange: () => {},
      onNotificationAction: () => {},
      onToggleSettingsGear: () => {},
    }),
  );
  assert.doesNotMatch(sidebarHtml, /<div class="brand"[^>]*data-tauri-drag-region/, 'Sidebar .brand must NOT wrap rail-new-chat-btn in data-tauri-drag-region');
  assert.match(sidebarHtml, /<div class="brand-drag-spacer"[^>]*data-tauri-drag-region/);

  const topBarHtml = renderToStaticMarkup(
    createElement(timelineTopBarMod.TimelineTopBar, {
      onboardingOpen: false,
      page: 'timeline',
      timelineTab: 'records',
      date: '2026-12-25',
      today: '2026-12-25',
      memoryReady: true,
      calendar: false,
      canGoNextDate: false,
      pending: false,
      notice: 0,
      dateButtonRef: { current: null },
      onCommitDate: () => {},
      onToggleCalendar: () => {},
      onSelectTab: () => {},
      onRefresh: () => {},
    }),
  );
  assert.doesNotMatch(topBarHtml, /<header class="top"[^>]*data-tauri-drag-region/, 'TimelineTopBar header must NOT wrap interactive controls in data-tauri-drag-region');
  assert.match(topBarHtml, /<div class="top-drag-spacer"[^>]*data-tauri-drag-region/);

  // Zero engineering jargon 有缺口 across desktop UI
  for (const rel of [
    'src/features/notifications/NotificationCenter.tsx',
    'src/features/chat/BuiltinPreparation.tsx',
    'src/features/chat/BuiltinProcessing.tsx',
    'src/features/import/BatchImports.tsx',
  ]) {
    const src = fs.readFileSync(path.join(root, rel), 'utf8');
    assert.ok(!src.includes('有缺口'), `${rel} must not contain jargon 有缺口`);
  }

  // Precision Aero CSS fixed dead selectors and idle aura opacity invariant
  const aeroCss = fs.readFileSync(path.join(root, 'src/styles/precision-aero.css'), 'utf8');
  assert.ok(aeroCss.includes('.quick-search-modal'), 'precision-aero.css must animate real .quick-search-modal class');
  assert.ok(!aeroCss.includes('.quick-search-dialog'), 'Dead .quick-search-dialog selector must be removed');
  assert.ok(aeroCss.includes('.tl-card.is-chosen'), 'precision-aero.css must polish real .tl-card.is-chosen class');
  assert.ok(!aeroCss.includes('.tl-card.is-selected'), 'Dead .tl-card.is-selected selector must be removed');
  assert.match(aeroCss, /\.living-perception-rim\s*\{[^}]*opacity:\s*0;/, 'Living perception rim MUST remain opacity: 0 when idle');

  // Global Ctrl+N wired in main.tsx and deduplicated in useChatCommon.ts; main Escape yields to active modals/Command Palette
  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  const chatCommonSrc = fs.readFileSync(path.join(root, 'src/features/chat/useChatCommon.ts'), 'utf8');
  assert.ok(mainSrc.includes("e.key.toLowerCase()==='n'"), 'Global Ctrl+N must work from any page');
  assert.match(mainSrc, /searchOpen\|\|(?:shortcutsOpen\|\|)?document\.querySelector\('dialog\[open\], \[aria-modal="true"\]:not\(\.task-drawer\)'\)/, 'main.tsx capture Escape must yield to Command Palette, Shortcuts Overlay & active modals');
  assert.ok(chatCommonSrc.includes('if (e.defaultPrevented) return;'), 'useChatCommon Ctrl+N must respect defaultPrevented to prevent double-fire');
});
