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
  const out = path.join(cacheDir, `mw-r46-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const appearanceMod = await loadTs('src/features/appearance/appearance.ts');
const appearanceSettingsMod = await loadTs('src/features/appearance/AppearanceSettings.tsx');
const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');
const localMcpCardMod = await loadTs('src/features/settings/LocalMcpCard.tsx');
const hullsMod = await loadTs('src/features/graph/graphClusterHulls.ts');
const routerMod = await loadTs('src/features/chat/appControlRouter.ts');

// ---------------------------------------------------------------------------
// R44-01: Graph Node Drag WebView2 HTML5 dragstart blocker & cleanup
// ---------------------------------------------------------------------------
test('R44-01: GraphSurface blocks WebView2 HTML5 dragstart on node drag and cleans up on blur/dragstart', () => {
  const src = fs.readFileSync(path.join(root, 'src/features/graph/GraphSurface.tsx'), 'utf8').replace(/\r\n/g, '\n');
  const css = fs.readFileSync(path.join(root, 'src/features/graph/graph-flagship.css'), 'utf8').replace(/\r\n/g, '\n');

  // startNodePointerDown calls e.preventDefault() and e.stopPropagation()
  const downIdx = src.indexOf('const startNodePointerDown');
  assert.ok(downIdx > 0, 'startNodePointerDown must exist');
  const downBlock = src.slice(downIdx, downIdx + 4000);
  assert.ok(downBlock.includes('e.preventDefault()'), 'startNodePointerDown must call e.preventDefault()');
  assert.ok(downBlock.includes('e.stopPropagation()'), 'startNodePointerDown must call e.stopPropagation()');
  assert.ok(downBlock.includes("window.addEventListener('blur', finishDrag)"), 'must attach window blur finishDrag');
  assert.ok(downBlock.includes("window.addEventListener('dragstart', preventDrag)"), 'must attach window dragstart preventDrag');
  assert.ok(downBlock.includes("window.removeEventListener('blur', finishDrag)"), 'must remove window blur listener');
  assert.ok(downBlock.includes("window.removeEventListener('dragstart', preventDrag)"), 'must remove window dragstart listener');

  // Node button sets draggable={false} and onDragStart preventDefault
  assert.ok(src.includes('draggable={false}'), 'graph-node button must set draggable={false}');
  assert.match(src, /onDragStart=\{[a-zA-Z0-9_]+\s*=>\s*[a-zA-Z0-9_]+\.preventDefault\(\)\}/, 'graph-node button must preventDefault on onDragStart');
  assert.ok(css.includes('-webkit-user-drag: none'), 'graph-node CSS should reinforce -webkit-user-drag: none');
});

// ---------------------------------------------------------------------------
// R44-03: Floating GraphSelectionBar stays on ONE single crisp row above legend
// ---------------------------------------------------------------------------
test('R44-03: .graph-selection-bar uses width: max-content, flex-wrap: nowrap and bottom: 52px', () => {
  const css = fs.readFileSync(path.join(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  const match = css.match(/\.graph-selection-bar\s*\{([^}]+)\}/);
  assert.ok(match, '.graph-selection-bar rule must exist');
  const body = match[1];
  assert.match(body, /width:\s*max-content/);
  assert.match(body, /max-width:\s*calc\(100%\s*-\s*32px\)/);
  assert.match(body, /flex-wrap:\s*nowrap/);
  assert.match(body, /bottom:\s*52px/);
});

// ---------------------------------------------------------------------------
// R44-04: Ctrl+Click no auto-drawer, Hierarchy hull cleanliness, Settings spotlight padding
// ---------------------------------------------------------------------------
test('R44-04: Ctrl+Click omits primary drawer trigger, hierarchy excludes contaminated hulls, spotlight has breathing room', () => {
  const surfaceSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');
  const paneSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  const workspaceCss = fs.readFileSync(path.join(root, 'src/features/settings/workspace.css'), 'utf8');

  // Ctrl+Click toggles multi-select with primaryId = null (no auto-drawer)
  assert.match(surfaceSrc, /if\s*\(ev\.ctrlKey\s*\|\|\s*ev\.metaKey\)\s*\{[\s\S]*?onSelectionChange\(nextSet,\s*null\)/);
  assert.match(paneSrc, /if\s*\(nextIds\.size\s*===\s*1\s*&&\s*primaryId\)\s*\{/);

  // showClusterHulls defaults ON only for 'cluster', not 'hierarchy'
  assert.match(paneSrc, /setShowClusterHulls\(next\s*===\s*'cluster'\)/);

  // excludeContaminatedHulls drops hulls whose bounding box traps an unrelated non-member node
  const nodes = [
    { id: 'p1', kind: 'project', label: '项目甲', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'd1', kind: 'document', label: '文档甲', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'stranger', kind: 'person', label: '无关人物', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'p2', kind: 'project', label: '项目乙', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'd2', kind: 'document', label: '文档乙', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
  ];
  const edges = [
    { from: 'd1', to: 'p1', relation: 'belongs_to' },
    { from: 'd2', to: 'p2', relation: 'belongs_to' },
  ];
  const positions = new Map([
    ['p1', { x: 0, y: 0 }],
    ['d1', { x: 400, y: 0 }],
    ['stranger', { x: 200, y: 0 }], // right between p1 and d1!
    ['p2', { x: 0, y: 400 }],
    ['d2', { x: 240, y: 400 }],
  ]);
  const sizes = new Map(nodes.map(n => [n.id, { width: 120, height: 48 }]));

  const allHulls = hullsMod.computeClusterHulls(nodes, edges, positions, sizes, { excludeContaminatedHulls: false });
  assert.equal(allHulls.length, 2);

  const cleanHulls = hullsMod.computeClusterHulls(nodes, edges, positions, sizes, { excludeContaminatedHulls: true });
  assert.equal(cleanHulls.length, 1, 'Contaminated hull trapping unrelated person must be suppressed in hierarchy mode');
  assert.equal(cleanHulls[0].id, 'p2');

  // Settings spotlight breathing room
  const spotMatch = workspaceCss.match(/\.settings-landing\.is-settings-spotlight\s*\{([^}]+)\}/);
  assert.ok(spotMatch, '.settings-landing.is-settings-spotlight rule must exist');
  assert.match(spotMatch[1], /padding:\s*10px\s+14px/);
  assert.match(spotMatch[1], /border-radius:\s*12px/);
  assert.match(spotMatch[1], /margin:\s*-6px\s+-14px/);
});

// ---------------------------------------------------------------------------
// Phase XII: UiPreferences Font-Size Clamping, CSS Vars, Presets, Settings Search & Live Sync
// ---------------------------------------------------------------------------
test('Phase XII: UiPreferences font_size_px clamping, CSS root application, presets & Settings search', () => {
  // Clamping 12..=22
  assert.equal(appearanceMod.clampFontSizePx(8), 12);
  assert.equal(appearanceMod.clampFontSizePx(12), 12);
  assert.equal(appearanceMod.clampFontSizePx(14), 14);
  assert.equal(appearanceMod.clampFontSizePx(17.6), 18);
  assert.equal(appearanceMod.clampFontSizePx(22), 22);
  assert.equal(appearanceMod.clampFontSizePx(36), 22);
  assert.equal(appearanceMod.clampFontSizePx(Number.NaN), 14);
  assert.equal(appearanceMod.clampFontSizePx(undefined), 14);

  // Exact 5 presets: 13 / 14 / 16 / 18 / 20
  assert.deepEqual(
    appearanceMod.fontSizePresets.map(p => p.px),
    [13, 14, 16, 18, 20],
  );

  // applyAppearance writes --mw-font-size, --mw-font-scale and root fontSize
  const props = new Map();
  const mockRoot = {
    dataset: {},
    style: {
      fontSize: '',
      setProperty: (k, v) => props.set(k, v),
    },
  };
  const custom = { ...appearanceMod.defaultAppearance, mode: 'dark', font_size_px: 18 };
  const tokens = appearanceMod.appearanceTokens(custom);
  appearanceMod.applyAppearance(custom, tokens, mockRoot);
  assert.equal(props.get('--mw-font-size'), '18px');
  assert.equal(props.get('--mw-font-scale'), String(18 / 14));
  assert.equal(mockRoot.style.fontSize, '18px');
  assert.equal(mockRoot.dataset.fontSizePx, '18');
  assert.equal(mockRoot.dataset.appearanceMode, 'dark');

  // AppearanceSettings SSR renders font-size section, 5 presets, slider, badge & live preview
  const html = renderToStaticMarkup(
    createElement(appearanceSettingsMod.AppearanceSettings, {
      value: custom,
      onPreview: () => {},
    }),
  );
  assert.ok(html.includes('界面文字大小'));
  assert.ok(html.includes('data-testid="appearance-font-size-badge"'));
  assert.ok(html.includes('18 px'));
  for (const label of ['紧凑 (13px)', '标准 (14px)', '舒适 (16px)', '大号 (18px)', '超大 (20px)']) {
    assert.ok(html.includes(label), `AppearanceSettings missing preset "${label}"`);
  }
  assert.ok(html.includes('type="range"'));
  assert.ok(html.includes('min="12"'));
  assert.ok(html.includes('max="22"'));
  assert.ok(html.includes('织记将按当前字号渲染对话、时间线、图谱与设置界面。'));

  // Settings search discovers both 字号/文字大小 -> personal/theme AND MCP/Claude Desktop -> advanced/dev_integrations
  assert.equal(settingsMetaMod.searchSettingsItems('字号')[0]?.target, 'theme');
  assert.equal(settingsMetaMod.searchSettingsItems('文字大小')[0]?.target, 'theme');
  assert.equal(settingsMetaMod.searchSettingsItems('font')[0]?.target, 'theme');
  assert.equal(settingsMetaMod.searchSettingsItems('MCP')[0]?.target, 'dev_integrations');
  assert.equal(settingsMetaMod.searchSettingsItems('本地 MCP')[0]?.target, 'dev_integrations');
  assert.equal(settingsMetaMod.searchSettingsItems('Claude Desktop')[0]?.target, 'dev_integrations');

  // main.tsx wires Rust UiPreferences, live ['appearance'] subscription & memoweave-workspace-navigate
  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('getUiPreferences'), 'main.tsx must fetch getUiPreferences');
  assert.ok(mainSrc.includes('saveUiPreferences'), 'main.tsx must persist via saveUiPreferences');
  assert.ok(mainSrc.includes("subscribeStateChange(['appearance']"), 'main.tsx must subscribe to appearance topic');
  assert.ok(mainSrc.includes("'memoweave-workspace-navigate'"), 'main.tsx must listen to memoweave-workspace-navigate');

  // Zero-latency safety fast paths remain 100% intact
  assert.equal(routerMod.parseAppControlIntent('紧急停止全部采集')?.kind, 'emergency_stop');
  assert.equal(routerMod.parseAppControlIntent('暂停全部采集')?.kind, 'pause_capture');
});

// ---------------------------------------------------------------------------
// Phase XII: LocalMcpCard SSR (OFF + ON) & JSON Config Snippet
// ---------------------------------------------------------------------------
test('Phase XII: LocalMcpCard renders OFF and ON states cleanly with bind URL, masked token & copyable JSON snippet', () => {
  const offHtml = renderToStaticMarkup(
    createElement(localMcpCardMod.LocalMcpCard, {
      connected: true,
      refreshRevision: 1,
      initialStatus: {
        enabled: false,
        running: false,
        discovery_path: 'C:\\Users\\Administrator\\AppData\\Local\\MemoWeave\\profiles\\default\\local-mcp-bridge.json',
      },
    }),
  );
  assert.ok(offHtml.includes('本地 MCP 控制服务（外部 AI 客户端接入）'));
  assert.ok(offHtml.includes('仅监听本机回环地址 127.0.0.1，由独立随机 Bearer Token 保护，应用退出即自动关闭。'));
  assert.ok(offHtml.includes('未开启'));
  assert.ok(!offHtml.includes('data-testid="local-mcp-details"'), 'OFF state must hide running metadata details');
  assert.ok(!offHtml.includes('data-testid="local-mcp-copy-btn"'), 'OFF state must hide copy button');

  const discoveryPath = 'C:\\Users\\Administrator\\AppData\\Local\\MemoWeave\\profiles\\default\\local-mcp-bridge.json';
  const onHtml = renderToStaticMarkup(
    createElement(localMcpCardMod.LocalMcpCard, {
      connected: true,
      refreshRevision: 1,
      initialStatus: {
        enabled: true,
        running: true,
        bind_url: 'http://127.0.0.1:54321',
        discovery_path: discoveryPath,
        token_hint: 'ab12••••ef89',
      },
    }),
  );
  assert.ok(onHtml.includes('运行中'));
  assert.ok(onHtml.includes('127.0.0.1:54321'));
  assert.ok(onHtml.includes('ab12••••ef89'));
  assert.ok(onHtml.includes('data-testid="local-mcp-copy-btn"'));
  assert.ok(onHtml.includes('复制 MCP 接入配置'));
  assert.ok(onHtml.includes('memoweave_mcp.py'));
  assert.ok(onHtml.includes('--local-instance'));
  assert.ok(onHtml.includes('--discovery-file'));

  const parsed = JSON.parse(localMcpCardMod.buildLocalMcpConfigSnippet(discoveryPath));
  assert.ok(parsed.mcpServers?.memoweave?.command.endsWith('python.exe'));
  assert.deepEqual(parsed.mcpServers.memoweave.args.slice(-3), [
    '--local-instance',
    '--discovery-file',
    discoveryPath,
  ]);
});
