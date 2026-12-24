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
  const out = path.join(
    cacheDir,
    `mw-r56-${path.basename(relPath)}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 6)}.mjs`,
  );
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

const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');
const settingsWorkspaceMod = await loadTs('src/features/settings/SettingsWorkspace.tsx');
const sidebarMod = await loadTs('src/app/AppSidebar.tsx');
const audioSettingsMod = await loadTs('src/features/settings/AudioSettingsPane.tsx');
const audioActivityMod = await loadTs('src/features/audio/audioActivityHelpers.ts');
const phoneSyncMod = await loadTs('src/features/settings/PhoneSyncPane.tsx');
const composerPrimMod = await loadTs('src/features/chat/ChatComposerPrimitives.tsx');
const extAuthMod = await loadTs('src/features/settings/externalAuthHelpers.ts');
const appearanceSettingsMod = await loadTs('src/features/appearance/AppearanceSettings.tsx');
const routerMod = await loadTs('src/features/chat/appControlRouter.ts');
const builtinHelpersMod = await loadTs('src/features/chat/builtinChatHelpers.ts');
const chatHelpersMod = await loadTs('src/features/chat/chatPaneHelpers.ts');
const chatTurnMod = await loadTs('src/features/chat/ChatLlmTurnArticle.tsx');
const appControlCardMod = await loadTs('src/features/chat/AppControlCard.tsx');
const captureHubMod = await loadTs('src/app/CaptureHubPopover.tsx');
const streamPrimitivesMod = await loadTs('src/features/chat/ChatStreamPrimitives.tsx');
const graphPresMod = await loadTs('src/features/graph/presentation.ts');
const kbTaxMod = await loadTs('src/features/graph/kbTaxonomy.ts');
const graphCoreHubMod = await loadTs('src/features/graph/graphCoreHubHelpers.ts');
const undoHelpersMod = await loadTs('src/features/graph/kbVaultUndoHelpers.ts');
const backlinksMod = await loadTs('src/features/graph/NodeBacklinksSection.tsx');
const inspectorMod = await loadTs('src/features/graph/GraphInspectorDrawer.tsx');
const selBarMod = await loadTs('src/features/graph/GraphSelectionBar.tsx');
const quickSearchMod = await loadTs('src/features/search/quickSearchHelpers.ts');

const baseStatus = {
  mode: 'local',
  today: '2026-12-23',
  timezone: 'Asia/Shanghai',
  core_ready: true,
  memory_ready: true,
  chat_ready: true,
  detail: '',
  sources: [
    { id: 'microphone', state: 'stopped', detail: '音频输入已停止' },
    { id: 'screen', state: 'stopped', detail: '窗口感知未开启' },
    { id: 'phone', state: 'stopped', detail: '尚未配对手机' },
  ],
  initial_event: null,
};

// ---------------------------------------------------------------------------
// 1. Settings Radical Simplification (25 -> 12 Lean Pages + Advanced Group + Aliases + Search)
// ---------------------------------------------------------------------------
test('R56-1: Settings IA consolidated to 5 groups & 12 lean pages with collapsed 进阶与开发者选项 and 100% legacy alias compatibility', () => {
  const groups = Object.keys(settingsMetaMod.settingsGroups);
  assert.deepEqual(groups, ['capture', 'memory', 'model', 'personal', 'advanced']);
  assert.equal(settingsMetaMod.settingsGroups.advanced, '进阶与开发者选项');

  // Exactly 12 canonical sub-pages, max 3 per group (single non-wrapping segmented row)
  assert.equal(settingsMetaMod.settingsSubItems.length, 12);
  for (const g of groups) {
    const subs = settingsMetaMod.settingsSubItemsForGroup(g);
    assert.ok(subs.length >= 2 && subs.length <= 3, `Group ${g} must have 2-3 sub-pages, got ${subs.length}`);
  }

  // Legacy aliases resolve cleanly without breaking deep links or AI navigation
  const aliasExpectations = {
    capture: 'audio',
    microphone: 'audio',
    meeting_dual_track: 'audio',
    voice: 'audio',
    screen: 'screen',
    perception: 'screen',
    watchlist: 'screen',
    phone: 'phone',
    memory: 'retention',
    memory_switch: 'retention',
    backup: 'retention',
    retention: 'retention',
    import: 'import',
    watched_folders: 'import',
    model: 'external_agents',
    external_agents: 'external_agents',
    builtin_llm: 'builtin_llm',
    personal: 'owner',
    owner: 'owner',
    briefings: 'reminders',
    ergonomics: 'reminders',
    reminders: 'reminders',
    appearance: 'theme',
    font_size: 'theme',
    theme: 'theme',
    onboarding: 'theme',
    advanced: 'dev_integrations',
    local_mcp: 'dev_integrations',
    telemetry: 'dev_integrations',
    methods: 'dev_integrations',
    runtime: 'system_maintenance',
    semantic: 'system_maintenance',
    migration: 'system_maintenance',
  };
  for (const [alias, expected] of Object.entries(aliasExpectations)) {
    assert.equal(
      settingsMetaMod.resolveSettingsSubTarget(alias),
      expected,
      `Legacy SettingsTarget "${alias}" must resolve to "${expected}"`,
    );
    assert.ok(
      settingsMetaMod.settingsTargets[alias],
      `Legacy SettingsTarget "${alias}" must exist in settingsTargets`,
    );
  }

  // Rich Settings search coverage (UX P2-4)
  assert.equal(settingsMetaMod.searchSettingsItems('音频')[0]?.target, 'audio');
  assert.equal(settingsMetaMod.searchSettingsItems('声纹')[0]?.target, 'audio');
  assert.equal(settingsMetaMod.searchSettingsItems('MCP')[0]?.target, 'dev_integrations');
  assert.equal(settingsMetaMod.searchSettingsItems('字号')[0]?.target, 'theme');
  assert.ok(settingsMetaMod.searchSettingsItems('备份').some(i => i.target === 'retention'));
  assert.equal(settingsMetaMod.searchSettingsItems('迁移')[0]?.target, 'system_maintenance');

  // AppSidebar collapses 进阶与开发者选项 by default when another group is active & renders divider above it
  const sidebarHtml = renderToStaticMarkup(
    createElement(sidebarMod.AppSidebar, {
      settings: true,
      onboardingOpen: false,
      page: 'chat',
      settingsTarget: 'audio',
      status: baseStatus,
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
    }),
  );
  assert.ok(sidebarHtml.includes('rail-settings-advanced-divider'), 'Sidebar must show subtle divider above 进阶与开发者选项');
  assert.ok(sidebarHtml.includes('进阶与开发者选项'));
  assert.ok(!sidebarHtml.includes('开发者与外接集成'), 'Advanced sub-pages must remain collapsed by default when viewing capture');
});

// ---------------------------------------------------------------------------
// 2. Settings Hero Audio Card, Phone Auto-Collapse, Non-Red External Agents & Dark Slider
// ---------------------------------------------------------------------------
test('R56-2: Audio hero card above the fold, phone pairing auto-collapse, calm non-red optional agents & Dark Mode slider #383838', () => {
  // Audio hero card places proactive toggle + mic picker + inline 测试麦克风 in one top card and tucks 4-step flowchart inside <details>
  const audioHtml = renderToStaticMarkup(
    createElement(audioSettingsMod.AudioSettingsPane, {
      connected: true,
      memoryReady: true,
      onChanged: async () => {},
    }),
  );
  assert.ok(audioHtml.includes('data-testid="audio-hero-card"'));
  assert.ok(audioHtml.includes('主动感知（人声自动收音）'));
  assert.ok(audioHtml.includes('测试麦克风'));
  assert.ok(audioHtml.includes('class="settings-disclosure"'));
  assert.ok(audioHtml.includes('了解自动整理流程与触发条件'));
  assert.ok(!audioHtml.includes('自动落盘'), 'Primary audio settings must ban 落盘 jargon');
  assert.ok(!audioHtml.includes('削波'), 'Primary audio settings must ban 削波 jargon');
  assert.ok(!audioHtml.includes('VAD'), 'Primary audio settings must ban VAD jargon');
  assert.ok(!audioHtml.includes('ASR'), 'Primary audio settings must ban ASR jargon');

  // Phone pairing auto-collapse helper (FN P3-2)
  const baselineKeys = new Set(['dev-old:1']);
  const before = [{ device: 'dev-old', generation: 1, label: '旧手机' }];
  const after = [
    { device: 'dev-old', generation: 1, label: '旧手机' },
    { device: 'dev-new', generation: 1, label: 'Pixel 9 Pro' },
  ];
  assert.equal(phoneSyncMod.detectNewlyPairedDevice(baselineKeys, after)?.device, 'dev-new');
  assert.equal(phoneSyncMod.detectNewlyPairedDevice(baselineKeys, before), null);
  assert.equal(phoneSyncMod.detectNewlyPairedDevice(null, after), null);

  // Calm non-red optional unconfigured external agents (UX P1-4)
  const missingPill = extAuthMod.resolveExternalAuthPill('pi', { code: 'missing_authentication' });
  assert.equal(missingPill?.label, '待登录');
  assert.equal(missingPill?.tone, 'neutral');
  assert.notEqual(missingPill?.tone, 'danger');

  // Dark Mode slider unfilled track is #383838 (UX P3-4) and AppearanceSettings includes 重新查看使用引导
  const appearanceCss = fs.readFileSync(path.join(root, 'src/features/appearance/appearance-settings.css'), 'utf8');
  assert.ok(appearanceCss.includes('#383838'), 'Dark mode slider unfilled track must be toned down to #383838');
  const appearanceHtml = renderToStaticMarkup(
    createElement(appearanceSettingsMod.AppearanceSettings, {
      value: { primary: '#0f766e', secondary: '#2563eb', shape: 'round', mode: 'dark', font_size_px: 16 },
      onPreview: () => {},
      onGuide: () => {},
    }),
  );
  assert.ok(appearanceHtml.includes('重新查看使用引导'));

  // SettingsWorkspace retention page removes duplicate legacy backup controls & DB health moves to system_maintenance
  const mkWsProps = target => ({
    status: baseStatus,
    memoryReady: true,
    revision: 1,
    target,
    onTarget: () => {},
    refresh: async () => {},
    modelChanged: () => {},
    guide: { progress: null, open: false, busy: false, error: '', start: async () => {}, visit: async () => {}, advance: async () => {}, skipAll: async () => {}, navigate: () => {} },
    appearance: { mode: 'light', theme: 'paper', font_size_px: 14 },
    onAppearance: () => {},
    onGuide: () => {},
    onClose: () => {},
    onStartFolderImport: () => {},
  });
  const retentionHtml = renderToStaticMarkup(createElement(settingsWorkspaceMod.SettingsWorkspace, mkWsProps('retention')));
  assert.ok(retentionHtml.includes('data-settings-target="backup"'));
  assert.ok(!retentionHtml.includes('数据库健康与 WAL'), 'Low-level SQLite maintenance must not sit on retention page');
  const maintHtml = renderToStaticMarkup(createElement(settingsWorkspaceMod.SettingsWorkspace, mkWsProps('system_maintenance')));
  assert.ok(maintHtml.includes('data-settings-target="runtime"'));
  assert.ok(maintHtml.includes('data-settings-target="migration"'));
});

// ---------------------------------------------------------------------------
// 3. Local NL Font-Size Control Router (FN P1-5)
// ---------------------------------------------------------------------------
test('R56-3: Local NL font-size commands route deterministically BEFORE LLM without hijacking explanations', () => {
  assert.deepEqual(routerMod.parseAppControlIntent('把字号调到 16px'), {
    kind: 'appearance_set_font_size',
    fontSizePx: 16,
  });
  assert.deepEqual(routerMod.parseAppControlIntent('把字号恢复到 14px'), {
    kind: 'appearance_set_font_size',
    fontSizePx: 14,
  });
  assert.deepEqual(routerMod.parseAppControlIntent('字体大小改成 18'), {
    kind: 'appearance_set_font_size',
    fontSizePx: 18,
  });
  assert.deepEqual(routerMod.parseAppControlIntent('字号设为舒适'), {
    kind: 'appearance_set_font_size',
    fontSizePx: 16,
    presetLabel: '舒适',
  });
  assert.deepEqual(routerMod.parseAppControlIntent('把界面字号改大一点'), {
    kind: 'appearance_set_font_size',
    deltaPx: 2,
  });
  assert.deepEqual(routerMod.parseAppControlIntent('把字号调小'), {
    kind: 'appearance_set_font_size',
    deltaPx: -2,
  });
  assert.deepEqual(routerMod.parseAppControlIntent('恢复默认字号'), {
    kind: 'appearance_set_font_size',
    fontSizePx: 14,
    presetLabel: '标准',
    resetDefault: true,
  });
  // Negative tests: technical CSS/programming questions must NOT be hijacked
  assert.equal(routerMod.parseAppControlIntent('解释一下 CSS 的 font-size 继承原理是什么'), null);
  assert.equal(routerMod.parseAppControlIntent('为什么网页字体大小建议用 rem 而不是 px？'), null);
});

// ---------------------------------------------------------------------------
// 4. Reopened Failed Chat Session In-Place Retry Deduplication & Originating Engine Label (FN P1-4, FN P3-5)
// ---------------------------------------------------------------------------
test('R56-4: Builtin live/reopened retry replaces failed turn in-place (occurrences == 1) & preserves originating engine on failure cards', () => {
  const liveTurns = [
    { id: 't1', question: '第一问', state: 'completed', answer: '第一答', steps: [], citations: [], generated_files: [], error: null, can_retry: false },
    { id: 't2', question: '第二问失败', state: 'failed', answer: '', steps: [], citations: [], generated_files: [], error: '模型连接超时', can_retry: true },
  ];
  const retryPlan = builtinHelpersMod.prepareBuiltinLiveTurnRetry({
    activeSessionId: 'builtin-session-42',
    existingSession: null,
    adoptedPrefixTurns: [],
    liveBuiltinTurns: liveTurns,
    turnTimes: { t1: 1000, t2: 2000 },
    localTurns: [],
    model: 'model-x',
    targetTurnId: 't2',
  });
  assert.equal(retryPlan.adoptedSessionId, 'builtin-session-42', 'Must reuse original session id');
  assert.equal(retryPlan.prefixTurns.length, 1, 'Must keep ONLY turns strictly before retried failed turn');
  assert.equal(retryPlan.prefixTurns[0].id, 't1', 'Retried failed turn t2 must be dropped so occurrences == 1');

  // Single-turn failed session -> 0 prefix turns left after dropping retried failed turn
  const singlePlan = builtinHelpersMod.prepareBuiltinLiveTurnRetry({
    activeSessionId: 'builtin-single-1',
    existingSession: null,
    adoptedPrefixTurns: [],
    liveBuiltinTurns: [
      { id: 'only-t', question: '重试这一条', state: 'failed', answer: '', steps: [], citations: [], generated_files: [], error: '超时', can_retry: true },
    ],
    turnTimes: { 'only-t': 1000 },
    localTurns: [],
    model: 'model-x',
    targetTurnId: 'only-t',
  });
  assert.equal(singlePlan.prefixTurns.length, 0);

  // Originating engine label preserved on historical failure cards even when user later switched to Hermes Agent (FN P3-5)
  assert.equal(chatHelpersMod.resolveOriginEngineLabel('builtin_pi', 'kimi-k2'), '内置助手');
  assert.equal(chatHelpersMod.resolveOriginEngineLabel('hermes', 'gemini-4'), 'Hermes Agent');
  const hydrated = chatHelpersMod.hydrateSessionItems({
    id: 'saved-builtin-fail',
    title: '历史失败会话',
    backend: 'builtin_pi',
    model: 'kimi-k2',
    updated_at_ms: Date.now(),
    turns: [
      {
        id: 'turn-fail-1',
        question: '帮我查一下排期',
        answer: '连接超时',
        state: 'failed',
        citations: [],
      },
    ],
  });
  assert.equal(hydrated[0].kind, 'llm');
  assert.equal(hydrated[0].entry.originEngineLabel, '内置助手');

  const renderedFail = renderToStaticMarkup(
    createElement(chatTurnMod.ChatLlmTurnArticle, {
      entry: hydrated[0].entry,
      harnessName: 'Hermes Agent',
      memoryReady: true,
      isLast: true,
      busy: false,
      editDraft: '',
      isEditing: false,
      isConfirmingDelete: false,
      copiedId: null,
      citations: [],
      activeCitationKey: null,
      onStartEdit: () => {},
      onEditDraftChange: () => {},
      onCancelEdit: () => {},
      onSubmitEdit: () => {},
      onRequestDelete: () => {},
      onCancelDelete: () => {},
      onConfirmDelete: () => {},
      onCopyPrompt: () => {},
      onCopyAnswer: () => {},
      onRegenerate: () => {},
      onRetry: () => {},
      onStop: () => {},
      onSelectCitation: () => {},
      onOpenSources: () => {},
      onOpenSettings: () => {},
    }),
  );
  assert.ok(renderedFail.includes('内置助手 回答未完成'), renderedFail);
  assert.ok(!renderedFail.includes('Hermes Agent 回答未完成'), 'Must NOT misattribute builtin failure to Hermes Agent');
});

// ---------------------------------------------------------------------------
// 5. Knowledge Graph Flagship Polish (Localization, Person Blue, Hub Center, Backlinks, Docked Drawer)
// ---------------------------------------------------------------------------
test('R56-5: Graph localizes English edge labels, uses Blue Person border, picks connected hub center, prevents backlink overlap & docks drawer', () => {
  // English-to-Chinese edge localization (FN P3-3)
  const expectedLabels = {
    belongs_to: '归属项目',
    part_of: '隶属于',
    meeting_of: '项目会议',
    reference_for: '参考资料',
    archived_under: '归档于',
    participant: '参与',
    depends_on: '依赖',
    mentions: '提及',
    related: '关联',
    evidence: '来源于',
  };
  for (const [raw, zh] of Object.entries(expectedLabels)) {
    assert.equal(graphPresMod.graphRelation(raw), zh, `graphRelation(${raw}) must localize to ${zh}`);
    const edge = kbTaxMod.kbEdgeToGraphEdge({
      id: `e-${raw}`,
      from: 'a',
      to: 'b',
      relation: raw,
      relation_label: '',
      evidence_key: null,
      status: 'confirmed',
    });
    assert.equal(graphPresMod.graphRelation(edge.relation), zh, `kbEdgeToGraphEdge(${raw}) -> graphRelation must localize to ${zh}`);
    const zhEdge = kbTaxMod.kbEdgeToGraphEdge({
      id: `e-zh-${raw}`,
      from: 'a',
      to: 'b',
      relation: raw,
      relation_label: zh,
      evidence_key: null,
      status: 'confirmed',
    });
    assert.equal(zhEdge.relation, zh, `kbEdgeToGraphEdge(${raw}) must preserve Chinese relation_label`);
  }

  // Highest-degree connected hub center selection avoids 0-edge isolated project (UX P2-1)
  const nodes = [
    { id: 'proj-isolated', kind: 'project', label: '孤立空项目' },
    { id: 'proj-hub', kind: 'project', label: '核心连接项目' },
    { id: 'person-hub', kind: 'person', label: '核心人物' },
    { id: 'doc-1', kind: 'document', label: '架构文档' },
    { id: 'doc-2', kind: 'document', label: '会议纪要' },
  ];
  const edges1 = [
    { from: 'proj-hub', to: 'person-hub' },
    { from: 'proj-hub', to: 'doc-1' },
    { from: 'proj-hub', to: 'doc-2' },
    { from: 'person-hub', to: 'doc-1' },
  ];
  assert.equal(graphCoreHubMod.selectFocusCenterNodeId(nodes, edges1), 'proj-hub');

  // If ONLY projects are isolated (0 edges) while a person/topic has edges, pick the connected hub!
  const edges2 = [
    { from: 'person-hub', to: 'doc-1' },
    { from: 'person-hub', to: 'doc-2' },
  ];
  assert.equal(graphCoreHubMod.selectFocusCenterNodeId(nodes, edges2), 'person-hub');

  // Humanize undo/redo labels with raw kb-node:... IDs (FN P3-4)
  const labelMap = new Map([['kb-node:abc123', '星桥迁移方案']]);
  assert.equal(
    undoHelpersMod.humanizeUndoRedoLabel('已撤销「删除节点 kb-node:abc123」', labelMap),
    '已撤销「删除节点 星桥迁移方案」',
  );

  // NodeBacklinksSection renders non-overlapping kb-unlinked-footer & deduplicates reverse backlinks (UX P1-1, UX P3-3)
  const backlinksHtml = renderToStaticMarkup(
    createElement(backlinksMod.NodeBacklinksSection, {
      nodeId: 'n-target',
      epochKey: '1',
      excludePeerIds: new Set(['n-dup-peer']),
      initialData: {
        backlinks: [
          { id: 'n-dup-peer', source_kind: 'graph', title: '已直接展示的文档', relation_label: '提及', date_hint: '2026-12-23', excerpt: '' },
          { id: 'n-unique-peer', source_kind: 'graph', title: '独立反向引用', relation_label: '提及', date_hint: '2026-12-23', excerpt: '' },
        ],
        unlinked_mentions: [
          {
            target_id: 'n-unlinked-1',
            target_kind: 'graph',
            title: '一个非常长非常长的项目架构评审纪要标题用于验证绝不会与一键关联按钮碰撞',
            matched_term: '星桥',
            snippet: '在评审中明确星桥系统需要完成冷备演练与灰度发布检查。',
            date_hint: '2026-12-23',
          },
        ],
      },
      onSelectPeer: () => {},
      onEvent: () => {},
      onMutated: () => {},
    }),
  );
  assert.ok(!backlinksHtml.includes('已直接展示的文档'), 'Direct peer already shown above must be deduplicated from 反向引用');
  assert.ok(backlinksHtml.includes('独立反向引用'));
  assert.ok(backlinksHtml.includes('kb-unlinked-card'));
  assert.ok(backlinksHtml.includes('kb-unlinked-footer'));
  assert.ok(backlinksHtml.includes('一键关联'));

  // GraphInspectorDrawer hides 以此为核心展开 when node is ALREADY the active Ego focal root (UX P3-3)
  const egoRootInspector = renderToStaticMarkup(
    createElement(inspectorMod.GraphInspectorDrawer, {
      node: { id: 'proj-hub', kind: 'project', label: '核心连接项目', summary: '', tags: [], aliases: [], verified: true, archived: false, origin: 'manual', availability: 'available', evidence_count: 0, matched: false },
      allNodes: [],
      allEdges: [],
      epochKey: '1',
      isActiveEgoRoot: true,
      onClose: () => {},
      onFocusNode: () => {},
      onSelectPeer: () => {},
      onOpenPeople: () => {},
      onEvent: () => {},
      onObservation: () => {},
      onMutated: () => {},
    }),
  );
  assert.ok(!egoRootInspector.includes('以此为核心展开'), 'Active Ego root inspector must hide redundant 以此为核心展开');

  // Graph CSS guards: Blue Person border, docked flex drawer, scoped .graph-detail button, single-row header (no subbar/footer)
  const graphCss = fs.readFileSync(path.join(root, 'src/features/graph/graph.css'), 'utf8');
  const graphFlagshipCss = fs.readFileSync(path.join(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  const graphPaneSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(graphCss.includes('#3B82F6') && graphFlagshipCss.includes('#3B82F6'), 'Person border must match Legend Blue');
  assert.ok(graphFlagshipCss.includes('display: flex !important'), '.graph-workspace must dock drawer as flex sibling');
  assert.ok(graphCss.includes('.graph-detail button:not(.kb-unlinked-main)'), 'Backlink buttons must not inherit nowrap collision');
  assert.ok(!graphPaneSrc.includes('className="graph-subbar"'), 'Redundant second graph toolbar row must be removed');
  assert.ok(!graphPaneSrc.includes('className="graph-footer-bar"'), 'Redundant bottom graph instruction bar must be removed');

  // GraphSelectionBar trimmed to crisp primary controls + 更多 overflow
  const selBar2Html = renderToStaticMarkup(
    createElement(selBarMod.GraphSelectionBar, {
      count: 2,
      onFindPath: () => {},
      onToggleQuickConnect: () => {},
      onQuickConnect: () => {},
      onStartChat: () => {},
      onReorganize: () => {},
      onGroupProject: () => {},
      onFocusSubgraph: () => {},
      onDelete: () => {},
      onClear: () => {},
    }),
  );
  assert.ok(selBar2Html.includes('查找路径'));
  assert.ok(selBar2Html.includes('建立关联'));
  assert.ok(selBar2Html.includes('新开会话'));
  assert.ok(selBar2Html.includes('更多'));
});

// ---------------------------------------------------------------------------
// 6. Calm Prompts, Capture Overview Card, Chat Declutter, Timeline, Quick Search & Font Scaling
// ---------------------------------------------------------------------------
test('R56-6: Calm CaptureHub idle, clean capture status card, decluttered Chat/Timeline/QuickSearch, Close dialog & global font scaling', () => {
  // CaptureHub hides Pause & Stop controls when idle (UX P1-4)
  const idleHubHtml = renderToStaticMarkup(
    createElement(captureHubMod.CaptureHubPopover, {
      status: baseStatus,
      audioStatus: null,
      perceptionStatus: null,
      memoryReady: true,
      settingsRevision: 1,
      open: false,
      proactiveBusy: false,
      proactiveError: '',
      onOpenChange: () => {},
      onToggleProactive: async () => {},
      onOpenSettings: () => {},
      onPerceptionStatus: () => {},
      onRefreshStatus: async () => {},
      onRefreshCaptureStatus: () => {},
    }),
  );
  const captureHubSrc = fs.readFileSync(path.join(root, 'src/app/CaptureHubPopover.tsx'), 'utf8');
  assert.ok(captureHubSrc.includes('(hasActiveCapture || emergencyStopped)'), 'Idle CaptureHub must hide red Stop & Pause controls');
  assert.ok(captureHubSrc.includes('最近自动记录'));
  assert.ok(!captureHubSrc.includes('最近自动落盘'));
  assert.ok(idleHubHtml.includes('本机采集 · 待机'));

  // Capture overview card tucks full device inventory & .exe (PID) processes behind collapsible <details> (UX P1-7)
  const captureCardHtml = renderToStaticMarkup(
    createElement(appControlCardMod.AppControlCard, {
      card: {
        card: 'capture_overview',
        title: '当前采集状态',
        globalStopped: false,
        proactiveEnabled: false,
        memoryReady: true,
        rows: [
          { label: '麦克风', value: '待机', tone: 'neutral' },
          { label: '工作窗口', value: '待机', tone: 'neutral' },
          { label: '手机同步', value: '尚未配对', tone: 'neutral' },
        ],
        microphones: [
          { input: 'microphone', id: 'mic-1', label: '默认麦克风 (USB)', default: true },
          { input: 'microphone', id: 'mic-2', label: '会议室蓝牙麦', default: false },
          { input: 'system_audio', id: 'app-1', label: 'chrome.exe (PID 14020)', default: false },
        ],
      },
      host: {
        onSettings: () => {},
        onNavigate: () => {},
        onRefresh: async () => {},
      },
    }),
  );
  assert.ok(captureCardHtml.includes('默认麦克风 (USB)'));
  assert.ok(captureCardHtml.includes('查看全部 3 个可用音频源'));
  assert.ok(captureCardHtml.includes('应用音频进程 (1)'));

  // ChatToolbarHeader hides + 新会话 when empty (UX P2-2)
  const emptyToolbarHtml = renderToStaticMarkup(
    createElement(streamPrimitivesMod.ChatToolbarHeader, {
      left: createElement('span', null, 'Model'),
      hideNewSession: true,
      newSessionDisabled: false,
      onNewSession: () => {},
    }),
  );
  assert.ok(!emptyToolbarHtml.includes('新会话'), 'Empty chat must hide duplicate top-right 新会话 button');

  // NotificationCenter anchored bottom-left & aggregates duplicate progress counts (UX P2-2)
  const notifCss = fs.readFileSync(path.join(root, 'src/features/notifications/notifications.css'), 'utf8');
  const notifSrc = fs.readFileSync(path.join(root, 'src/features/notifications/NotificationCenter.tsx'), 'utf8');
  assert.ok(notifCss.includes('left:10px;bottom:54px'), 'NotificationCenter must anchor cleanly above bottom-left bell');
  assert.ok(notifSrc.includes('aggCompleted') && notifSrc.includes('aggTotal'), 'Grouped notices must reconcile aggregate counts');

  // Timeline: calm indigo voice chip, single-row subbar, content-first EventReader, Observation excerpt cards, Close dialog role
  const tlCss = fs.readFileSync(path.join(root, 'src/features/timeline/timeline-kb.css'), 'utf8');
  const eventReaderSrc = fs.readFileSync(path.join(root, 'src/features/events/EventReader.tsx'), 'utf8');
  const obsSrc = fs.readFileSync(path.join(root, 'src/features/timeline/ObservationPane.tsx'), 'utf8');
  const closeDialogSrc = fs.readFileSync(path.join(root, 'src/features/source-controls/DesktopCloseDialog.tsx'), 'utf8');
  assert.ok(tlCss.includes('#4F46E5') && tlCss.includes('#A5B4FC'), 'Timeline audio badge must use calm indigo, not crimson');
  assert.ok(!tlCss.includes('#BE123C'), 'Crimson audio badge must be removed');
  assert.ok(!eventReaderSrc.includes('原件和保留文字分别核验可用性。'), 'Robotic verification boilerplate must be removed');
  assert.ok(
    eventReaderSrc.indexOf('is-primary-content') < eventReaderSrc.indexOf('event-meta-chips'),
    'EventReader must render primary content/summary BEFORE metadata chips',
  );
  assert.ok(obsSrc.includes('obs-card-excerpt') && obsSrc.includes('formatExcerptPreview'), 'ObservationPane must preview text excerpts');
  assert.ok(closeDialogSrc.includes('role="dialog"') && closeDialogSrc.includes('btn-secondary'), 'DesktopCloseDialog needs role=dialog and btn-secondary');

  // Quick Search clean copy & reconciled mutually exclusive category counts (UX P3-1)
  const qsModalSrc = fs.readFileSync(path.join(root, 'src/features/search/QuickSearchModal.tsx'), 'utf8');
  assert.ok(!qsModalSrc.includes('零大模型消耗'));
  assert.ok(!qsModalSrc.includes('智能混合检索（全文 + 语义）'));
  assert.ok(!qsModalSrc.includes('retrieverLabels'));
  assert.ok(qsModalSrc.includes('quick-search-close-btn'));
  const sampleQs = {
    query: '星桥',
    semantic_used: true,
    semantic_available: true,
    elapsed_ms: 42,
    entities: [{ id: 'n1', node_id: 'n1', kind: 'project', label: '星桥', summary: '', aliases: [], tags: [], archived: false, target_view: 'graph' }],
    tasks: [{ id: 't1', title: '确认星桥', state: 'pending', due_original: null }],
    events: [{ id: 'ev1', title: '星桥语音记录', detail: '麦克风录音', occurred_at: '2026-12-23T10:00:00Z' }],
    facts: [{ id: 'f1', predicate: '负责人', summary: '林知微', state: 'user_confirmed' }],
    evidence: [{ source: { device_id: 'd', stream_id: 's1', sequence: 1 }, source_label: '麦克风录音', exact_text: '星桥', retrievers: ['fulltext'], score: 0.9, event_id: 'ev1', occurred_at: '2026-12-23T10:00:00Z' }],
  };
  const counts = quickSearchMod.countQuickSearchFilters(sampleQs);
  assert.equal(counts.graph + counts.event + counts.task + counts.evidence, counts.all, 'Primary Quick Search tab counts must sum exactly to 全部');

  // Global font scaling & Chat top scroll padding (UX P2-5, UX P3-5)
  const designCss = fs.readFileSync(path.join(root, 'src/styles/design-system.css'), 'utf8');
  const chatFlagshipCss = fs.readFileSync(path.join(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.ok(designCss.includes('.starter-card-head strong'));
  assert.ok(designCss.includes('.graph-seg-pill button'));
  assert.ok(designCss.includes('.tl-card-title'));
  assert.ok(chatFlagshipCss.includes('scroll-padding-top: 16px'));
});

// ---------------------------------------------------------------------------
// 7. Round 57B Desktop Visual & Layout Polish (56-UX P1/P2/P3 & 56-FN P3-1)
// ---------------------------------------------------------------------------
test('R57B: Composer send right-aligned, Graph path toast & compact 1024px pills, single-check paired banner, clean capture_overview & 已自动保存', () => {
  // 56-UX P1-1: ChatSendControls wraps send/stop button in .composer-send-controls pushed right via margin-left: auto
  const sendHtml = renderToStaticMarkup(
    createElement(composerPrimMod.ChatSendControls, {
      isPending: false,
      onStop: () => {},
      sendDisabled: false,
    }),
  );
  assert.ok(sendHtml.includes('class="composer-send-controls"'));
  assert.ok(sendHtml.includes('class="composer-send"'));
  const chatCss = fs.readFileSync(path.join(root, 'src/features/chat/chat.css'), 'utf8');
  const chatFlagshipCss = fs.readFileSync(path.join(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.ok(chatCss.includes('.composer-footer .composer-send-controls') && chatCss.includes('margin-left: auto;'));
  assert.ok(chatFlagshipCss.includes('.composer-footer .composer-send-controls') && chatFlagshipCss.includes('margin-left: auto;'));

  // 56-UX P1-2: Graph handleFindShortestPath suppresses redundant toast.success when found (keeps toast.info when !found)
  const graphPaneSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(!graphPaneSrc.includes('已找到最短关联路径'), 'Found path already shows .graph-path-pill and must not spawn overlapping toast');
  assert.ok(graphPaneSrc.includes('这两个节点当前暂无关联路径'));

  // 56-UX P2-1: Graph compact 1024px single-line header pills (white-space: nowrap; flex-shrink: 0; @media <= 1120px)
  const graphCss = fs.readFileSync(path.join(root, 'src/features/graph/graph.css'), 'utf8');
  const graphFlagshipCss = fs.readFileSync(path.join(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  assert.ok(graphCss.includes('.graph-heading button') && graphCss.includes('white-space: nowrap;'));
  assert.ok(graphFlagshipCss.includes('@media (max-width: 1120px)'));
  assert.ok(graphFlagshipCss.includes('flex-shrink: 0;'));

  // 56-FN P3-1: PhoneSyncPane auto-collapsed paired banner has single SVG checkmark (no literal ✓ prefix) & zero duplicate 添加新设备
  const pairedBannerHtml = renderToStaticMarkup(
    createElement(phoneSyncMod.PhonePairedSuccessBanner, { label: '手机 5e6fe998' }),
  );
  assert.ok(pairedBannerHtml.includes('已配对成功'));
  assert.ok(!pairedBannerHtml.includes('✓ 已配对成功'), 'Must not duplicate literal ✓ next to SVG check icon');
  assert.ok(!pairedBannerHtml.includes('添加新设备'), 'Must not stack a duplicate 添加新设备 button inside collapsed paired banner');
  const phonePaneSrc = fs.readFileSync(path.join(root, 'src/features/settings/PhoneSyncPane.tsx'), 'utf8');
  assert.ok(!phonePaneSrc.includes('✓ 已配对成功'));

  // 56-UX P3: Inspector scrollTop reset on node switch, node subtitle ellipsis, 分区包络 smart disable
  const inspectorSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphInspectorDrawer.tsx'), 'utf8');
  assert.ok(inspectorSrc.includes('scrollRef.current.scrollTop = 0') && inspectorSrc.includes('[node.id]'));
  assert.ok(graphCss.includes('.graph-node-sub') && graphCss.includes('text-overflow: ellipsis;'));
  assert.ok(graphFlagshipCss.includes('.graph-nodes-layer > .graph-node time') && graphFlagshipCss.includes('flex: 1 1 auto;'));
  assert.ok(graphPaneSrc.includes('hasClusterHullsAvailable') && graphPaneSrc.includes('需至少 2 个项目分组'));

  // 56-UX P3: Residual jargon cleanup — 已自动落盘 -> 已自动保存
  assert.equal(
    audioActivityMod.sanitizeAudioActivityText('已自动落盘、转写并沉淀至今日时间线'),
    '已自动保存、转写并沉淀至今日时间线',
  );
  const audioWithLegacyActHtml = renderToStaticMarkup(
    createElement(audioSettingsMod.AudioSettingsPane, {
      connected: true,
      memoryReady: true,
      recentActivities: [
        {
          id: 'act-legacy-1',
          recorded_at_ms: Date.now() - 10_000,
          duration_ms: 8_000,
          source_label: '麦克风 · ATR USB',
          stage: 'filed_timeline',
          transcript_excerpt: '请把Q4预算控制在120万元以内。',
          detail: '已自动落盘、转写并沉淀至今日时间线',
          entities_extracted: 1,
          timeline_entry_id: 'ev-1',
          project_id: null,
          project_title: null,
        },
      ],
      onChanged: async () => {},
    }),
  );
  assert.ok(audioWithLegacyActHtml.includes('已自动保存、转写并沉淀至今日时间线'));
  assert.ok(!audioWithLegacyActHtml.includes('落盘'));

  // 56-UX P3: capture_overview removes (VAD)/(OCR) suffixes & classifies loopback speakers under 系统音频
  const captureExecSrc = fs.readFileSync(path.join(root, 'src/features/chat/appControlExecCapture.ts'), 'utf8');
  assert.ok(!captureExecSrc.includes('麦克风与主动感知 (VAD)'));
  assert.ok(!captureExecSrc.includes('工作窗口感知 (OCR)'));

  const mixedDevices = [
    { input: 'microphone', id: 'm1', label: '麦克风 · Microphone (ATR USB microphone )', default: true },
    { input: 'microphone', id: 'm2', label: '麦克风 · 麦克风 (Steam Streaming Microphone)', default: false },
    { input: 'system_audio', id: 's1', label: '全部电脑声音 · 扬声器 (ATR USB microphone )', default: false },
    { input: 'system_audio', id: 's2', label: '全部电脑声音 · 扬声器 (Steam Streaming Microphone)', default: false },
    { input: 'system_audio', id: 's3', label: '全部电脑声音 · 扬声器 (Realtek(R) Audio)', default: true },
    { input: 'system_audio', id: 'p1', label: 'chrome.exe (PID 14020)', default: false },
  ];
  const grouped = appControlCardMod.classifyCaptureAudioSources(mixedDevices);
  assert.equal(grouped.micDevices.length, 2, 'Only real microphones belong under 麦克风');
  assert.equal(grouped.systemAudioDevices.length, 3, 'Speaker loopback devices containing "microphone" in name belong under 系统音频');
  assert.equal(grouped.appLoopbackDevices.length, 1);

  const cleanCaptureHtml = renderToStaticMarkup(
    createElement(appControlCardMod.AppControlCard, {
      card: {
        card: 'capture_overview',
        title: '采集状态与可用麦克风',
        globalStopped: false,
        proactiveEnabled: false,
        memoryEnabled: true,
        rows: [
          { label: '麦克风与主动感知 (VAD)', value: '尚未选择音频输入', tone: 'neutral' },
          { label: '工作窗口感知 (OCR)', value: '未选择采集窗口', tone: 'neutral' },
          { label: '手机局域网同步', value: '未开启局域网监听', tone: 'neutral' },
        ],
        microphones: mixedDevices,
      },
      host: {
        onSettings: () => {},
        onNavigate: () => {},
        onRefreshStatus: async () => {},
        onAgentSwitched: () => {},
        onOpenTask: () => {},
      },
    }),
  );
  assert.ok(cleanCaptureHtml.includes('麦克风与主动感知'));
  assert.ok(cleanCaptureHtml.includes('工作窗口感知'));
  assert.ok(!cleanCaptureHtml.includes('(VAD)'), 'capture_overview must strip (VAD) suffix');
  assert.ok(!cleanCaptureHtml.includes('(OCR)'), 'capture_overview must strip (OCR) suffix');
  assert.ok(cleanCaptureHtml.includes('麦克风 (2)'));
  assert.ok(cleanCaptureHtml.includes('系统音频 (3)'));
  assert.ok(cleanCaptureHtml.includes('应用音频进程 (1)'));
});
