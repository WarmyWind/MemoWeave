import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r44-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const chatPrimitivesMod = await loadTs('src/features/chat/ChatStreamPrimitives.tsx');
const convPaneMod = await loadTs('src/features/chat/ConversationPane.tsx');
const graphContextCardMod = await loadTs('src/features/chat/GraphContextCard.tsx');
const batchImportsMod = await loadTs('src/features/import/BatchImports.tsx');
const importGapMod = await loadTs('src/features/import/importGapHelpers.ts');
const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');
const sidebarMod = await loadTs('src/app/AppSidebar.tsx');
const curateModalMod = await loadTs('src/features/graph/KbCurateModal.tsx');
const layoutMod = await loadTs('src/features/graph/layout.ts');
const hullsMod = await loadTs('src/features/graph/graphClusterHulls.ts');
const selectionMod = await loadTs('src/features/graph/graphSelectionHelpers.ts');
const minimapMod = await loadTs('src/features/graph/GraphMinimap.tsx');
const selBarMod = await loadTs('src/features/graph/GraphSelectionBar.tsx');
const ctxMenuMod = await loadTs('src/features/graph/GraphContextMenu.tsx');

// ---------------------------------------------------------------------------
// Deliverable 1 — P0 Fix: Top-Right `+ 新会话` & Graph Knowledge Context Card
// ---------------------------------------------------------------------------
test('D1: ChatToolbarHeader isolates data-tauri-drag-region into dedicated spacer & stable selectionKey', () => {
  const html = renderToStaticMarkup(
    createElement(chatPrimitivesMod.ChatToolbarHeader, {
      historyOpen: false,
      savedCount: 3,
      onToggleHistory: () => {},
      connectionSlot: createElement('span', null, 'Codex'),
      newDisabled: false,
      onNewSession: () => {},
    }),
  );

  // Toolbar root must NOT have data-tauri-drag-region (prevents Tauri v2 swallowing clicks)
  assert.match(html, /<div class="conversation-toolbar">/);
  assert.doesNotMatch(html, /<div class="conversation-toolbar"[^>]*data-tauri-drag-region/);
  // Explicit drag spacer sits between left and right action containers
  assert.match(html, /<div class="conversation-toolbar-drag"[^>]*data-tauri-drag-region/);
  assert.ok(html.includes('data-testid="chat-new-session-btn"'));
  assert.ok(html.includes('新会话'));

  // ConversationPane selectionKey must ignore revision bumps so ChatPane never remounts
  const key1 = convPaneMod.selectionKey({
    revision: 1,
    choice: { backend: 'codex', binding: { model: 'gpt-5', provider: 'openai', executable: '', executable_sha256: '', harness_version: '' } },
  });
  const key2 = convPaneMod.selectionKey({
    revision: 42,
    choice: { backend: 'codex', binding: { model: 'gpt-5', provider: 'openai', executable: '', executable_sha256: '', harness_version: '' } },
  });
  assert.equal(key1, 'codex');
  assert.equal(key1, key2);

  // Verify ChatPane & BuiltinChatPane never auto-restore old sessions on mount, reset all states + toast + never disable + 新会话
  const chatSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  const builtinSrc = fs.readFileSync(path.join(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.ok(!chatSrc.includes('restoreInitial'), 'ChatPane must NOT auto-restore savedSessions[0] on mount');
  assert.ok(chatSrc.includes('setFolderImportActive(false)'));
  assert.ok(chatSrc.includes('setAudioAttrExpanded(false)'));
  assert.ok(chatSrc.includes('已开启新会话'));
  assert.ok(chatSrc.includes('newDisabled={false}'));
  assert.ok(builtinSrc.includes('setFolderImportActive(false)'));
  assert.ok(builtinSrc.includes('setAudioAttrExpanded(false)'));
  assert.ok(builtinSrc.includes('已开启新会话'));
  assert.ok(builtinSrc.includes('newDisabled={false}'));

  // GraphContextCard + UTF-8 byte budget enforcement
  const payload = {
    title: '图谱专题：权限梳理 等 3 项',
    node_count: 3,
    edge_count: 2,
    items: [
      { id: 'n1', title: '权限梳理项目', kind: 'project', summary: 'Q2 穿测专项' },
      { id: 'n2', title: '账号越权清单', kind: 'document', summary: '待整改' },
    ],
    context_markdown: '# 权限梳理\n' + '中文背景内容。'.repeat(2000),
  };
  const cardHtml = renderToStaticMarkup(
    createElement(graphContextCardMod.GraphContextCard, { context: payload, onClear: () => {} }),
  );
  assert.ok(cardHtml.includes('已导入 3 个图谱节点作为本次会话背景'));
  assert.ok(cardHtml.includes('权限梳理项目'));

  const composed = graphContextCardMod.prependGraphContextToPrompt('帮我总结关键风险', payload, 4096);
  const bytes = new TextEncoder().encode(composed).length;
  assert.ok(bytes <= 4096, `Expected UTF-8 bytes <= 4096, got ${bytes}`);
  assert.ok(composed.includes('帮我总结关键风险'));
});

// ---------------------------------------------------------------------------
// Deliverable 2 — P1 Import Failed-First Sorting + Individual Retry Button
// ---------------------------------------------------------------------------
test('D2: sortBatchItems puts failed first (failed->partial->running->pending->parsed) & BatchItemRow renders per-item 重试', () => {
  const input = [
    { id: 'p1', state: 'parsed' },
    { id: 'q1', state: 'queued' },
    { id: 'r1', state: 'running' },
    { id: 'pa1', state: 'partial' },
    { id: 'f1', state: 'failed' },
    { id: 'p2', state: 'parsed' },
    { id: 'f2', state: 'failed' },
    { id: 'pa2', state: 'partial' },
    { id: 'q2', state: 'pending' },
  ];
  const sorted = importGapMod.sortBatchItems(input);
  assert.deepEqual(
    sorted.map(i => i.id),
    ['f1', 'f2', 'pa1', 'pa2', 'r1', 'q1', 'q2', 'p1', 'p2'],
  );
  // Original array not mutated
  assert.equal(input[0].id, 'p1');

  const mkItem = (id, state, name) => ({
    id,
    state,
    attempt: 1,
    source: { device_id: 'dev-1', stream_id: 'import', sequence: 1 },
    metadata: { id, name, bytes: 2048, format: 'pdf', sha256: 'abc', modified_at: null, aliases: [] },
    result: state === 'parsed' ? { revision: { entity_id: id, revision_id: 'r1', number: 1 }, units: 4, gaps: 0, processing_ms: 12 } : null,
  });

  const failedHtml = renderToStaticMarkup(
    createElement(batchImportsMod.BatchItemRow, {
      item: mkItem('f1', 'failed', '损坏报告.pdf'),
      onRetryItem: () => {},
    }),
  );
  assert.ok(failedHtml.includes('data-testid="batch-item-retry-btn"'));
  assert.ok(failedHtml.includes('is-failed'));
  assert.ok(failedHtml.includes('重试'));

  const retryingHtml = renderToStaticMarkup(
    createElement(batchImportsMod.BatchItemRow, {
      item: mkItem('f1', 'failed', '损坏报告.pdf'),
      retrying: true,
      onRetryItem: () => {},
    }),
  );
  assert.ok(retryingHtml.includes('重试中…'));
  assert.ok(retryingHtml.includes('disabled'));

  const parsedHtml = renderToStaticMarkup(
    createElement(batchImportsMod.BatchItemRow, {
      item: mkItem('p1', 'parsed', '正常周报.pdf'),
      onRetryItem: () => {},
    }),
  );
  assert.ok(!parsedHtml.includes('data-testid="batch-item-retry-btn"'));

  const batchSrc = fs.readFileSync(path.join(root, 'src/features/import/BatchImports.tsx'), 'utf8');
  assert.ok(batchSrc.includes('retryImportItem'));
  assert.ok(batchSrc.includes('sortBatchItems'));
});

// ---------------------------------------------------------------------------
// Deliverable 3 & 4 — Settings Bottom-Left Notifications, Sub-Menus & Search
// ---------------------------------------------------------------------------
test('D3 & D4: AppSidebar preserves CaptureHub + NotificationCenter in Settings, renders sub-menus & instant keyword search', () => {
  const baseProps = {
    settings: true,
    onboardingOpen: false,
    page: 'timeline',
    settingsTarget: 'phone',
    status: { mode: 'local', today: '2026-12-21', timezone: 'Asia/Shanghai', core_ready: true, memory_ready: true, chat_ready: true, detail: '', sources: [], initial_event: null },
    audioStatus: null,
    perceptionStatus: null,
    memoryReady: true,
    settingsRevision: 1,
    captureHubOpen: false,
    proactiveBusy: false,
    proactiveError: '',
    onExitSettings: () => {},
    onSelectSettingsGroup: () => {},
    onOpenSearch: () => {},
    onSelectPage: () => {},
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
  };

  // Deliverable 3: Bottom-left controls preserved inside Settings
  const settingsHtml = renderToStaticMarkup(createElement(sidebarMod.AppSidebar, baseProps));
  assert.ok(settingsHtml.includes('data-testid="rail-bottom-controls"'));
  assert.ok(settingsHtml.includes('class="gear selected"'), 'Settings gear must stay visible and highlighted');
  // CaptureHub & NotificationCenter controls present inside rail-bottom
  assert.ok(settingsHtml.includes('rail-actions'));

  // Deliverable 4: Search box + active group's 2nd-level sub-menus (R56 25->12 lean IA)
  assert.ok(settingsHtml.includes('data-testid="settings-search-box"'));
  assert.ok(settingsHtml.includes('rail-settings-sublist'));
  assert.ok(settingsHtml.includes('手机配对与同步'));
  assert.ok(settingsHtml.includes('语音与会议采集'));
  assert.ok(settingsHtml.includes('工作窗口与规则'));

  // Deliverable 4: Instant search mode shows category breadcrumb
  const searchHtml = renderToStaticMarkup(
    createElement(sidebarMod.AppSidebar, { ...baseProps, initialSettingsQuery: '6位同步码' }),
  );
  assert.ok(searchHtml.includes('rail-settings-search-results'));
  assert.ok(searchHtml.includes('手机配对与同步'));
  assert.ok(searchHtml.includes('采集与设备'));

  // Pure searchSettingsItems coverage across Chinese + English synonyms
  assert.equal(settingsMetaMod.searchSettingsItems('6位同步码')[0]?.target, 'phone');
  assert.equal(settingsMetaMod.searchSettingsItems('千帆')[0]?.target, 'builtin_llm');
  assert.equal(settingsMetaMod.searchSettingsItems('短噪音')[0]?.target, 'audio');
  assert.equal(settingsMetaMod.searchSettingsItems('Codex')[0]?.target, 'external_agents');
  assert.equal(settingsMetaMod.searchSettingsItems('深色')[0]?.target, 'theme');
  assert.ok(settingsMetaMod.searchSettingsItems('数据库 备份').some(i => i.target === 'retention' || i.target === 'system_maintenance'));
  assert.equal(settingsMetaMod.searchSettingsItems('不存在的随机词xyz999').length, 0);

  // Every settingsSubItem target must have a data-settings-target anchor in Settings UI
  const settingsCombinedSrc = [
    fs.readFileSync(path.join(root, 'src/features/settings/SettingsWorkspace.tsx'), 'utf8'),
    fs.readFileSync(path.join(root, 'src/features/settings/AudioSettingsPane.tsx'), 'utf8'),
    fs.readFileSync(path.join(root, 'src/features/settings/ExternalAgentsPane.tsx'), 'utf8'),
  ].join('\n');
  for (const sub of settingsMetaMod.settingsSubItems) {
    assert.ok(
      settingsCombinedSrc.includes(`data-settings-target="${sub.target}"`),
      `Missing data-settings-target="${sub.target}" in Settings components`,
    );
  }
});

// ---------------------------------------------------------------------------
// Deliverable 5 — #6 Consolidate Standalone `智能归档` Buttons into KbCurateModal
// ---------------------------------------------------------------------------
test('D5: Standalone 智能归档 toolbar buttons removed from Timeline & Graph and unified inside KbCurateModal', () => {
  const tlSrc = fs.readFileSync(path.join(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  const graphSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');

  assert.ok(!tlSrc.includes('<span>智能归档</span>'), 'Timeline toolbar must not have standalone 智能归档 button');
  assert.ok(!graphSrc.includes('<span>智能归档</span>'), 'Graph toolbar must not have standalone 智能归档 button');
  assert.ok(graphSrc.includes('AI 深度梳理</span>'), 'Graph toolbar must expose unified AI 深度梳理 entry');
  assert.ok(graphSrc.includes('重复节点与本地去重</span>'), 'Graph overflow menu must preserve 重复节点与本地去重 utility');
  assert.ok(!graphSrc.includes('data-testid="graph-curate-btn"'), 'Redundant 智能梳理 toolbar button must be removed');
  assert.ok(tlSrc.includes('已归档'), 'Timeline must preserve 已归档 filter tab');
  assert.ok(graphSrc.includes('已归档'), 'Graph must preserve 已归档 filter tab');

  const curateHtml = renderToStaticMarkup(
    createElement(curateModalMod.KbCurateModal, {
      open: true,
      initialTab: 'archive',
      onClose: () => {},
      onApplied: () => {},
    }),
  );
  assert.ok(curateHtml.includes('梳理与去重'));
  assert.ok(curateHtml.includes('历史归档建议'));
  assert.ok(curateHtml.includes('data-testid="kb-curate-archive-tab"'));
  assert.ok(curateHtml.includes('data-testid="kb-curate-archive-panel"'));
});

// ---------------------------------------------------------------------------
// Deliverable 6 & 7 — SOTA Graph Layouts, Cluster Hulls, Minimap, Multi-Select & Context Menu
// ---------------------------------------------------------------------------
test('D6 & D7: 4 layouts (focus/flow/hierarchy/cluster), cluster hulls, minimap, marquee/Ctrl+Click/Ctrl+A, selection bar & context menu', () => {
  const nodes = [
    { id: 'p1', kind: 'project', label: '权限穿测项目', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 't1', kind: 'topic', label: '越权核查', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'd1', kind: 'decision', label: '回收高危权限', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'doc1', kind: 'document', label: '穿测报告.docx', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'p2', kind: 'project', label: '经营分析项目', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'doc2', kind: 'document', label: 'Q4经营数据.xlsx', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'solo', kind: 'note', label: '零散随记', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
  ];
  const edges = [
    { from: 't1', to: 'p1', relation: 'belongs_to', evidence_key: 'e1', status: 'confirmed' },
    { from: 'd1', to: 'p1', relation: 'belongs_to', evidence_key: 'e2', status: 'confirmed' },
    { from: 'doc1', to: 't1', relation: 'belongs_to', evidence_key: 'e3', status: 'confirmed' },
    { from: 'doc2', to: 'p2', relation: 'belongs_to', evidence_key: 'e4', status: 'confirmed' },
  ];

  // Test all 4 switchable modes
  for (const mode of ['focus', 'flow', 'hierarchy', 'cluster']) {
    const res = layoutMod.layoutGraph(nodes, edges, 'p1', mode, 1.6);
    assert.equal(res.positions.size, nodes.length, `Mode ${mode} must position all nodes`);
    for (const n of nodes) {
      const p = res.positions.get(n.id);
      assert.ok(p && Number.isFinite(p.x) && Number.isFinite(p.y), `Finite coords for ${n.id} in ${mode}`);
    }
  }

  // Hierarchy layout places parent project above child topic and leaf document
  const hier = layoutMod.layoutGraph(nodes, edges, 'p1', 'hierarchy', 1.6);
  assert.ok(hier.positions.get('p1').y < hier.positions.get('t1').y, 'Project must be above Topic in hierarchy');
  assert.ok(hier.positions.get('t1').y < hier.positions.get('doc1').y, 'Topic must be above Document in hierarchy');

  // Cluster layout + Cluster Hulls compute 2 hulls (p1 cluster & p2 cluster), skipping solo singleton
  const clus = layoutMod.layoutGraph(nodes, edges, 'p1', 'cluster', 1.6);
  const projectLabels = new Map([
    ['t1', '权限穿测项目'],
    ['d1', '权限穿测项目'],
    ['doc1', '权限穿测项目'],
    ['doc2', '经营分析项目'],
  ]);
  const hulls = hullsMod.computeClusterHulls(nodes, edges, clus.positions, clus.sizes, { projectLabels });
  assert.equal(hulls.length, 2, 'Should produce 2 project cluster hulls for >=2 member clusters');
  assert.ok(hulls.some(h => h.title === '权限穿测项目' && h.count === 4));
  assert.ok(hulls.some(h => h.title === '经营分析项目' && h.count === 2));

  // Minimap SVG renders with class="graph-minimap-svg"
  const minimapHtml = renderToStaticMarkup(
    createElement(minimapMod.GraphMinimap, {
      nodes,
      positions: clus.positions,
      sizes: clus.sizes,
      hulls,
      selectedIds: new Set(['p1', 't1']),
      cam: { scale: 1, tx: 0, ty: 0 },
      viewportW: 1200,
      viewportH: 760,
      onPanToWorld: () => {},
    }),
  );
  assert.ok(minimapHtml.includes('class="graph-minimap-svg"'));
  assert.ok(minimapHtml.includes('graph-minimap-viewport'));

  // Marquee intersection, Ctrl+Click, Ctrl+A, multi-node drag & context menu clamping
  const p1Pos = clus.positions.get('p1');
  const norm = selectionMod.normalizeRect({ x: p1Pos.x + 20, y: p1Pos.y + 20 }, { x: p1Pos.x - 20, y: p1Pos.y - 20 });
  const worldRect = selectionMod.screenRectToWorldRect(norm, { scale: 1, tx: 0, ty: 0 });
  const hits = selectionMod.findNodesInWorldRect(nodes, clus.positions, clus.sizes, worldRect);
  assert.ok(hits.includes('p1'));

  const toggled = selectionMod.toggleNodeSelection(new Set(['p1']), 't1');
  assert.deepEqual([...toggled].sort(), ['p1', 't1']);
  const untoggled = selectionMod.toggleNodeSelection(toggled, 'p1');
  assert.deepEqual([...untoggled], ['t1']);

  const merged = selectionMod.mergeMarqueeSelection(new Set(['p2']), ['p1', 't1'], true);
  assert.equal(merged.size, 3);

  const allSel = selectionMod.selectAllVisibleNodes(nodes);
  assert.equal(allSel.size, nodes.length);

  const pins = selectionMod.translateSelectedOffsets({}, ['p1', 't1'], 45, -30);
  const movedPositions = selectionMod.applyPinnedOffsets(clus.positions, pins);
  assert.equal(movedPositions.get('p1').x, clus.positions.get('p1').x + 45);
  assert.equal(movedPositions.get('t1').y, clus.positions.get('t1').y - 30);
  assert.equal(movedPositions.get('p2').x, clus.positions.get('p2').x);

  const clamped = selectionMod.clampContextMenuPosition(1270, 790, 236, 316, 1280, 800);
  assert.ok(clamped.left <= 1280 - 236 - 10);
  assert.ok(clamped.top <= 800 - 316 - 10);

  // GraphSelectionBar hides for < 2, renders all actions for >= 2
  const hiddenBar = renderToStaticMarkup(
    createElement(selBarMod.GraphSelectionBar, {
      count: 1,
      onStartChat: () => {},
      onReorganize: () => {},
      onGroupProject: () => {},
      onFocusSubgraph: () => {},
      onDelete: () => {},
      onClear: () => {},
    }),
  );
  assert.equal(hiddenBar, '');

  const visibleBar = renderToStaticMarkup(
    createElement(selBarMod.GraphSelectionBar, {
      count: 4,
      onStartChat: () => {},
      onReorganize: () => {},
      onGroupProject: () => {},
      onFocusSubgraph: () => {},
      onDelete: () => {},
      onClear: () => {},
    }),
  );
  for (const label of ['已选 4 项', '新开会话', '更多']) {
    assert.ok(visibleBar.includes(label), `GraphSelectionBar missing "${label}"`);
  }
  const selBarSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphSelectionBar.tsx'), 'utf8');
  for (const overflowLabel of ['重新整理', '归入项目', '以此为核心展开', '删除']) {
    assert.ok(selBarSrc.includes(overflowLabel), `GraphSelectionBar overflow menu missing "${overflowLabel}"`);
  }

  // GraphContextMenu renders all 7 node actions & all 5 canvas actions
  const nodeMenuHtml = renderToStaticMarkup(
    createElement(ctxMenuMod.GraphContextMenu, {
      menu: { target: 'nodes', x: 200, y: 200, nodeIds: ['p1', 't1'], primaryLabel: '权限穿测项目' },
      onClose: () => {},
      onStartChat: () => {},
      onReorganize: () => {},
      onGroupProject: () => {},
      onFocusSubgraph: () => {},
      onExportMarkdown: () => {},
      onArchive: () => {},
      onDelete: () => {},
      onCreateNode: () => {},
      onSelectAll: () => {},
      onFitCanvas: () => {},
      onResetPositions: () => {},
    }),
  );
  for (const label of [
    '基于所选内容新开会话',
    '重新整理所选内容',
    '归入同一项目',
    '以此为核心展开图谱',
    '导出所选为 Markdown',
    '归档所选内容',
    '删除所选内容',
  ]) {
    assert.ok(nodeMenuHtml.includes(label), `Node context menu missing "${label}"`);
  }

  const canvasMenuHtml = renderToStaticMarkup(
    createElement(ctxMenuMod.GraphContextMenu, {
      menu: { target: 'canvas', x: 100, y: 100, nodeIds: [] },
      hasPinnedOffsets: true,
      canImportFolder: true,
      onClose: () => {},
      onStartChat: () => {},
      onReorganize: () => {},
      onGroupProject: () => {},
      onFocusSubgraph: () => {},
      onExportMarkdown: () => {},
      onArchive: () => {},
      onDelete: () => {},
      onCreateNode: () => {},
      onSelectAll: () => {},
      onFitCanvas: () => {},
      onResetPositions: () => {},
      onStartFolderImport: () => {},
    }),
  );
  for (const label of ['新建节点', '全选节点', '适配画布', '重置节点位置', '智能导入文件夹']) {
    assert.ok(canvasMenuHtml.includes(label), `Canvas context menu missing "${label}"`);
  }
});

// ---------------------------------------------------------------------------
// Standing CSS / UX Regression Guards
// ---------------------------------------------------------------------------
test('Standing UI/UX Regression Guards remain intact', () => {
  const styleCss = fs.readFileSync(path.join(root, 'src/style.css'), 'utf8');
  const dsCss = fs.readFileSync(path.join(root, 'src/styles/design-system.css'), 'utf8');
  const mainTsx = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  const chatCss = fs.readFileSync(path.join(root, 'src/features/chat/chat.css'), 'utf8');

  assert.match(
    styleCss,
    /svg:not\(\.qr-code-svg\):not\(\.graph-edges-svg\):not\(\.graph-minimap-svg\)/,
    'style.css must preserve svg:not(.qr-code-svg):not(.graph-edges-svg):not(.graph-minimap-svg)',
  );
  assert.match(dsCss, /z-index:\s*1200\s*!important/, 'Sonner toaster z-index: 1200 must remain intact');
  assert.ok(mainTsx.includes('visibleToasts={1}'), 'Sonner Toaster must keep visibleToasts={1}');
  assert.ok(chatCss.includes('list-style-type: disc'), 'Markdown ul markers must remain intact');
  assert.ok(chatCss.includes('list-style-type: decimal'), 'Markdown ol markers must remain intact');
});
