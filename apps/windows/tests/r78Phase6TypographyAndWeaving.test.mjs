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
  const out = path.join(cacheDir, `mw-r78-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const weaveHelpersMod = await loadTs('src/features/graph/weaveHelpers.ts');
const deepWeaveModalMod = await loadTs('src/features/graph/KbDeepWeaveModal.tsx');
const progressDockMod = await loadTs('src/features/graph/KbWeaveProgressDock.tsx');
const cockpitMod = await loadTs('src/features/graph/WorkstreamInsightsCockpit.tsx');
const graphSurfaceMod = await loadTs('src/features/graph/GraphSurface.tsx');
const paletteMod = await loadTs('src/features/search/commandPaletteHelpers.ts');

function assertAllButtonsHaveType(html, context) {
  const tags = html.match(/<button\b[^>]*>/g) ?? [];
  assert.ok(tags.length > 0, `${context}: expected at least one <button>`);
  for (const tag of tags) {
    assert.ok(tag.includes('type="button"'), `${context}: button missing explicit type="button": ${tag}`);
  }
}

// ---------------------------------------------------------------------------
// R78-T1: Fluid Adaptive Typography System & Font-Scale-Aware Graph Cards
// ---------------------------------------------------------------------------
test('R78-T1: typography.css defines dual-track scale + CJK/EN wrapping, folder names avoid break-all, and Graph card scaling clamps safely', () => {
  const typoCss = fs.readFileSync(path.resolve(root, 'src/styles/typography.css'), 'utf8');
  assert.ok(typoCss.includes('--mw-chrome-scale:'));
  assert.ok(typoCss.includes('--mw-graph-font-scale:'));
  assert.ok(typoCss.includes('--type-base:'));
  assert.ok(typoCss.includes('text-wrap: balance;'));
  assert.ok(typoCss.includes('text-wrap: pretty;'));
  assert.ok(typoCss.includes('line-break: strict;'));
  assert.ok(typoCss.includes(':root[data-font-size-px]'));

  // Synced pre-hydration WCAG AA tokens in theme.css
  const themeCss = fs.readFileSync(path.resolve(root, 'src/features/appearance/theme.css'), 'utf8');
  assert.ok(themeCss.includes('--warning: #9a5b0b;'));
  assert.ok(themeCss.includes('--positive: #0f766e;'));
  assert.ok(themeCss.includes('--muted: #556377;'));

  // Folder display name no longer splits English words mid-word
  const fiCss = fs.readFileSync(path.resolve(root, 'src/features/import/folder-import.css'), 'utf8');
  const rootNameBlock = fiCss.match(/\.fi-root-name\s*\{[^}]+\}/)?.[0] ?? '';
  assert.ok(rootNameBlock.includes('word-break: normal'));
  assert.ok(!rootNameBlock.includes('word-break: break-all'));

  // Graph card font scale helper monotonically scales & clamps in [0.95, 1.24]
  assert.equal(graphSurfaceMod.computeGraphCardFontScale(14), 1);
  assert.ok(graphSurfaceMod.computeGraphCardFontScale(12) >= 0.95);
  assert.ok(graphSurfaceMod.computeGraphCardFontScale(18) > 1.12 && graphSurfaceMod.computeGraphCardFontScale(18) < 1.2);
  assert.ok(graphSurfaceMod.computeGraphCardFontScale(20) <= 1.24);
  assert.equal(graphSurfaceMod.computeGraphCardFontScale(28), 1.24);
});

// ---------------------------------------------------------------------------
// R78-T2: Deep Knowledge Weaving Pure Formatters & Evidence Parsing
// ---------------------------------------------------------------------------
test('R78-T2: weaveHelpers formats tokens, durations, calm severities, evidence refs, and clean Chat prompts without UUID leaks', () => {
  assert.equal(weaveHelpersMod.formatTokenCount(850), '850');
  assert.equal(weaveHelpersMod.formatTokenCount(12_500), '1.25 万');
  assert.equal(weaveHelpersMod.formatTokenCount(180_000), '18 万');
  assert.equal(weaveHelpersMod.formatDurationEstimate(45), '约 45 秒');
  assert.equal(weaveHelpersMod.formatDurationEstimate(125), '约 2 分钟');

  assert.equal(weaveHelpersMod.pickSuggestedTokenBudget({ estimated_total_tokens: 28_000 }), 50_000);
  assert.equal(weaveHelpersMod.pickSuggestedTokenBudget({ estimated_total_tokens: 110_000 }), 150_000);
  assert.equal(weaveHelpersMod.pickSuggestedTokenBudget({ estimated_total_tokens: 240_000 }), 300_000);
  assert.equal(weaveHelpersMod.pickSuggestedTokenBudget({ estimated_total_tokens: 400_000 }), 0);

  assert.equal(weaveHelpersMod.computeWeaveProgressPercent({ status: 'completed', total_items: 20, completed_items: 20 }), 100);
  assert.equal(weaveHelpersMod.computeWeaveProgressPercent({ status: 'running', stage: 'link', total_items: 40, completed_items: 18 }), 45);

  // Calm executive labels (zero crimson / zero danger tone)
  assert.deepEqual(weaveHelpersMod.formatInsightSeverity('high'), { label: '优先关注', tone: 'warning' });
  assert.deepEqual(weaveHelpersMod.formatWorkstreamHealth('at_risk'), { label: '存在卡点', tone: 'warning' });
  assert.equal(weaveHelpersMod.formatInsightKindLabel('hidden_dependency'), '隐性跨脉络依赖');
  assert.equal(weaveHelpersMod.formatWorkstreamKindLabel('recurring_cycle'), '周期运营');

  assert.deepEqual(weaveHelpersMod.parseEvidenceRefTarget('timeline:ev-123'), { kind: 'event', id: 'ev-123' });
  assert.deepEqual(weaveHelpersMod.parseEvidenceRefTarget('node:proj-1'), { kind: 'node', id: 'proj-1' });

  const prompt = weaveHelpersMod.buildInsightAskPrompt({
    id: 'ins-1',
    kind: 'recurring_bottleneck',
    severity: 'high',
    confidence: 0.91,
    title: '跨部门审批节点连续三周超 24h',
    summary: '多份周报与语音会议均指出异常工单流转停滞。',
    action_suggestion: '推动建立 24h 自动升级规则并由区域主管兜底。',
    workstream_ids: ['ws-1'],
    related_node_ids: ['proj-1'],
    evidence_refs: ['timeline:550e8400-e29b-41d4-a716-446655440000'],
    status: 'active',
    created_ms: 1,
    updated_ms: 1,
  });
  assert.ok(prompt.includes('反复出现的卡点'));
  assert.ok(prompt.includes('24h 自动升级规则'));
  assert.ok(!/[0-9a-f]{8}-[0-9a-f]{4}-/i.test(prompt), 'Prompt must never leak raw UUIDs');
});

// ---------------------------------------------------------------------------
// R78-T3: KbDeepWeaveModal SSR — High-Token Warning, No-LLM Fallback & Live Stepper
// ---------------------------------------------------------------------------
test('R78-T3: KbDeepWeaveModal renders transparent token estimate, calm high-token warning, no-LLM fallback, and live stepper', () => {
  const estimate = {
    scope: 'recent_7d',
    total_items: 42,
    cached_items: 14,
    pending_items: 28,
    estimated_input_tokens: 82_000,
    estimated_output_tokens: 18_000,
    estimated_total_tokens: 100_000,
    estimated_llm_calls: 12,
    estimated_duration_secs: 95,
    backend_label: '内置助手 · claude-sonnet-4',
    is_local_model: false,
    llm_ready: true,
    high_cost_warning: true,
  };

  const htmlEstimate = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: null,
      initialEstimate: estimate,
      onClose: () => {},
      onRunUpdated: () => {},
      onOpenLocalCurate: () => {},
    }),
  );
  assert.ok(htmlEstimate.includes('data-testid="kb-deep-weave-modal"'));
  assert.ok(htmlEstimate.includes('data-testid="weave-high-token-warning"'));
  assert.ok(htmlEstimate.includes('高 Token 消耗提醒'));
  assert.ok(htmlEstimate.includes('10 万 Token'));
  assert.ok(htmlEstimate.includes('28 项'));
  assert.ok(htmlEstimate.includes('确认额度并开始梳理'));
  assertAllButtonsHaveType(htmlEstimate, 'KbDeepWeaveModal estimate');

  // Unconfigured LLM graceful state
  const htmlNoLlm = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: null,
      initialEstimate: { ...estimate, llm_ready: false },
      onClose: () => {},
      onRunUpdated: () => {},
      onOpenModelSettings: () => {},
    }),
  );
  assert.ok(htmlNoLlm.includes('data-testid="weave-no-llm-notice"'));
  assert.ok(htmlNoLlm.includes('前往配置模型'));

  // Active running progress stepper
  const htmlRunning = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: {
        run_id: 'run-42',
        mode: 'deep',
        status: 'running',
        stage: 'workstream',
        backend_label: '内置助手 · claude-sonnet-4',
        estimated_tokens: 100_000,
        max_token_budget: 150_000,
        tokens_in: 41_000,
        tokens_out: 9_000,
        llm_calls: 6,
        total_items: 28,
        completed_items: 17,
        nodes_upserted: 9,
        edges_upserted: 21,
        workstreams_upserted: 4,
        insights_created: 3,
        started_ms: 1,
        updated_ms: 2,
      },
      onClose: () => {},
      onRunUpdated: () => {},
    }),
  );
  assert.ok(htmlRunning.includes('data-testid="weave-live-progress-panel"'));
  assert.ok(htmlRunning.includes('17/28'));
  assert.ok(htmlRunning.includes('5 万'));
  assert.ok(htmlRunning.includes('上限 15 万'));
  assert.ok(htmlRunning.includes('转入后台运行'));
  assertAllButtonsHaveType(htmlRunning, 'KbDeepWeaveModal running');

  // Unlimited budget (max_token_budget === 0) readout & paused budget selector + explicit 0 payloads
  assert.deepEqual(
    weaveHelpersMod.buildStartWeaveRunPayload({
      scope: 'all',
      estimatedTotalTokens: 210_000,
      budgetTokens: 0,
    }),
    { scope: 'all', confirmed_token_estimate: 210_000, max_token_budget: 0 },
    'Selecting 不设上限 on start MUST send max_token_budget: 0 (never null)',
  );
  assert.deepEqual(
    weaveHelpersMod.buildResumeWeaveRunPayload('run-42', 0),
    { run_id: 'run-42', max_token_budget: 0 },
    'Selecting 不设上限 on resume MUST send max_token_budget: 0 (never null)',
  );
  assert.equal(weaveHelpersMod.formatWeaveBudgetCap(0), '不限额度');
  assert.equal(weaveHelpersMod.formatWeaveBudgetCap(150_000), '上限 15 万');
  assert.equal(
    weaveHelpersMod.pickPausedResumeBudget({
      status: 'paused',
      pause_reason: 'token_budget_reached',
      max_token_budget: 150_000,
      tokens_in: 145_000,
      tokens_out: 10_000,
    }),
    300_000,
  );
  assert.equal(
    weaveHelpersMod.pickPausedResumeBudget({
      status: 'paused',
      pause_reason: 'token_budget_reached',
      max_token_budget: 300_000,
      tokens_in: 290_000,
      tokens_out: 20_000,
    }),
    0,
  );
  assert.equal(
    weaveHelpersMod.pickPausedResumeBudget({
      status: 'paused',
      pause_reason: 'user_paused',
      max_token_budget: 0,
      tokens_in: 40_000,
      tokens_out: 10_000,
    }),
    0,
  );

  const htmlUnlimitedRunning = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: {
        run_id: 'run-unlimited',
        mode: 'deep',
        status: 'running',
        stage: 'link',
        backend_label: '内置助手 · claude-sonnet-4',
        estimated_tokens: 240_000,
        max_token_budget: 0,
        tokens_in: 140_000,
        tokens_out: 25_000,
        llm_calls: 18,
        total_items: 40,
        completed_items: 24,
        nodes_upserted: 12,
        edges_upserted: 30,
        workstreams_upserted: 5,
        insights_created: 4,
        started_ms: 1,
        updated_ms: 2,
      },
      onClose: () => {},
      onRunUpdated: () => {},
    }),
  );
  assert.ok(htmlUnlimitedRunning.includes('不限额度'), 'Unlimited running modal must display 不限额度');

  const htmlPausedBudget = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: {
        run_id: 'run-paused',
        mode: 'deep',
        status: 'paused',
        stage: 'distill',
        pause_reason: 'token_budget_reached',
        backend_label: '内置助手 · claude-sonnet-4',
        estimated_tokens: 220_000,
        max_token_budget: 150_000,
        tokens_in: 142_000,
        tokens_out: 9_000,
        llm_calls: 14,
        total_items: 40,
        completed_items: 22,
        nodes_upserted: 8,
        edges_upserted: 14,
        workstreams_upserted: 2,
        insights_created: 1,
        started_ms: 1,
        updated_ms: 2,
      },
      onClose: () => {},
      onRunUpdated: () => {},
    }),
  );
  assert.ok(htmlPausedBudget.includes('data-testid="weave-paused-budget-selector"'));
  assert.ok(htmlPausedBudget.includes('data-testid="weave-paused-budget-0"'));
  assert.ok(htmlPausedBudget.includes('不设上限'));
  assert.ok(htmlPausedBudget.includes('继续梳理'));
  assert.ok(!htmlPausedBudget.includes('token_budget_reached'), 'Raw pause_reason code must be humanized in Chinese');
  assertAllButtonsHaveType(htmlPausedBudget, 'KbDeepWeaveModal paused');

  // Fallback button uses 0 Token 本地去重
  assert.ok(htmlEstimate.includes('0 Token 本地去重'));
  assert.ok(!htmlEstimate.includes('仅做本地快速体检'));
});

// ---------------------------------------------------------------------------
// R78-T4: KbWeaveProgressDock & WorkstreamInsightsCockpit SSR
// ---------------------------------------------------------------------------
test('R78-T4: KbWeaveProgressDock & WorkstreamInsightsCockpit render grounded actionable insights and clean empty states', () => {
  const dockHtml = renderToStaticMarkup(
    createElement(progressDockMod.KbWeaveProgressDock, {
      run: {
        run_id: 'run-99',
        mode: 'deep',
        status: 'completed',
        stage: 'done',
        backend_label: 'claude-sonnet-4',
        estimated_tokens: 60_000,
        max_token_budget: 150_000,
        tokens_in: 45_000,
        tokens_out: 11_000,
        llm_calls: 8,
        total_items: 20,
        completed_items: 20,
        nodes_upserted: 6,
        edges_upserted: 18,
        workstreams_upserted: 5,
        insights_created: 4,
        started_ms: 1,
        updated_ms: 2,
      },
      onRunUpdated: () => {},
      onDismissCompleted: () => {},
      onOpenModal: () => {},
      onOpenCockpit: () => {},
    }),
  );
  assert.ok(dockHtml.includes('data-testid="weave-progress-dock"'));
  assert.ok(dockHtml.includes('新增 5 条脉络、4 项行动洞察'));
  assertAllButtonsHaveType(dockHtml, 'KbWeaveProgressDock');

  const dockUnlimitedHtml = renderToStaticMarkup(
    createElement(progressDockMod.KbWeaveProgressDock, {
      run: {
        run_id: 'run-unlimited-dock',
        mode: 'deep',
        status: 'running',
        stage: 'workstream',
        backend_label: 'claude-sonnet-4',
        estimated_tokens: 260_000,
        max_token_budget: 0,
        tokens_in: 140_000,
        tokens_out: 25_000,
        llm_calls: 15,
        total_items: 40,
        completed_items: 25,
        nodes_upserted: 8,
        edges_upserted: 20,
        workstreams_upserted: 4,
        insights_created: 2,
        started_ms: 1,
        updated_ms: 2,
      },
      onRunUpdated: () => {},
      onOpenModal: () => {},
      onOpenCockpit: () => {},
    }),
  );
  assert.ok(dockUnlimitedHtml.includes('不限额度'), 'Unlimited running dock must display 不限额度');
  assertAllButtonsHaveType(dockUnlimitedHtml, 'KbWeaveProgressDock unlimited');

  const sampleInsight = {
    id: 'ins-1',
    kind: 'hidden_dependency',
    severity: 'high',
    confidence: 0.92,
    title: '月度报表口径变更直接影响华东履约考核看板',
    summary: '财务修订统计维度后，运营侧 KPI 看板尚未同步更新字段。',
    action_suggestion: '本周四前拉齐财务与数据平台团队确认统一口径。',
    workstream_ids: ['ws-1'],
    related_node_ids: ['proj-ops'],
    evidence_refs: ['node:proj-ops', 'timeline:ev-1'],
    status: 'active',
    created_ms: 1,
    updated_ms: 1,
  };
  const sampleWorkstream = {
    id: 'ws-1',
    title: '华东履约提效与跨部门协同专项',
    workstream_kind: 'recurring_cycle',
    cadence: 'weekly',
    health_status: 'at_risk',
    summary_md: '持续追踪华东区域 SLA 与跨部门异常处理效率。',
    current_state: '本周聚焦 24h 自动升级落地。',
    milestones: [{ date: '2026-12-25', title: '确认 24h 自动升级方案' }],
    member_node_ids: ['proj-ops', 'p-lin'],
    key_people_ids: ['p-lin'],
    evidence_refs: ['timeline:ev-1'],
    last_activity_ms: 1,
    origin: 'llm_woven',
    user_pinned: false,
    archived: false,
    updated_ms: 1,
  };

  const cockpitHtml = renderToStaticMarkup(
    createElement(cockpitMod.WorkstreamInsightsCockpit, {
      open: true,
      insights: [sampleInsight],
      workstreams: [sampleWorkstream],
      onClose: () => {},
      onRefresh: () => {},
      onOpenDeepWeave: () => {},
      onFocusNodeIds: () => {},
      onOpenEvent: () => {},
      onAskInChat: () => {},
      onResolveInsight: () => {},
    }),
  );
  assert.ok(cockpitHtml.includes('data-testid="workstream-insights-cockpit"'));
  assert.ok(cockpitHtml.includes('优先关注'));
  assert.ok(cockpitHtml.includes('隐性跨脉络依赖'));
  assert.ok(cockpitHtml.includes('建议下一步：'));
  assert.ok(cockpitHtml.includes('图谱高亮'));
  assert.ok(cockpitHtml.includes('查看依据'));
  assert.ok(cockpitHtml.includes('带入对话'));
  assert.ok(cockpitHtml.includes('已采纳'));
  assertAllButtonsHaveType(cockpitHtml, 'WorkstreamInsightsCockpit');

  const emptyHtml = renderToStaticMarkup(
    createElement(cockpitMod.WorkstreamInsightsCockpit, {
      open: true,
      insights: [],
      workstreams: [],
      onClose: () => {},
      onOpenDeepWeave: () => {},
      onFocusNodeIds: () => {},
    }),
  );
  assert.ok(emptyHtml.includes('data-testid="cockpit-insights-empty"'));
  assert.ok(emptyHtml.includes('启动 AI 深度梳理'));
});

// ---------------------------------------------------------------------------
// R78-T5: Command Palette, MemoryGraphPane & main.tsx Integration
// ---------------------------------------------------------------------------
test('R78-T5: Ctrl+K ranks AI 深度梳理 at #1 and MemoryGraphPane/main wire weaving progress, cockpit & fontSizePx cleanly', () => {
  const actions = paletteMod.buildInstantActions({
    effectiveTheme: 'light',
    appearanceMode: 'light',
    today: '2026-12-25',
  });
  assert.equal(paletteMod.filterInstantActions(actions, '深度梳理')[0]?.id, 'open_deep_weave');
  assert.equal(paletteMod.filterInstantActions(actions, 'weave')[0]?.id, 'open_deep_weave');
  assert.equal(paletteMod.filterInstantActions(actions, '洞察')[0]?.id, 'open_deep_weave');

  const graphSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(graphSrc.includes('memoweave-kb-weave-progress'));
  assert.ok(graphSrc.includes('<KbDeepWeaveModal'));
  assert.ok(graphSrc.includes('<KbWeaveProgressDock'));
  assert.ok(graphSrc.includes('<WorkstreamInsightsCockpit'));
  assert.ok(graphSrc.includes('isWeaveIpcUnavailableError'));
  // Unified single AI 深度梳理 entry in top toolbar; zero 智能梳理 toolbar confusion; secondary local dedup in overflow menu
  assert.equal(
    (graphSrc.match(/data-testid="graph-deep-weave-btn"/g) ?? []).length,
    1,
    'MemoryGraphPane must render exactly ONE unified graph-deep-weave-btn entry',
  );
  assert.ok(!graphSrc.includes('data-testid="graph-curate-btn"'), 'Redundant 智能梳理 toolbar button must be removed');
  assert.ok(!graphSrc.includes('智能梳理'), 'MemoryGraphPane must not contain ambiguous 智能梳理 copy');
  assert.ok(graphSrc.includes('data-testid="graph-local-dedup-btn"'), 'Overflow menu must provide 重复节点与本地去重');
  assert.ok(graphSrc.includes('重复节点与本地去重'));

  const modalSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/KbDeepWeaveModal.tsx'), 'utf8');
  assert.ok(modalSrc.includes('buildStartWeaveRunPayload'), 'KbDeepWeaveModal must send explicit 0 budget via buildStartWeaveRunPayload');
  assert.ok(modalSrc.includes('buildResumeWeaveRunPayload'), 'KbDeepWeaveModal must send explicit 0 budget via buildResumeWeaveRunPayload');
  assert.ok(!modalSrc.includes('budgetTokens > 0 ? budgetTokens : null'), 'KbDeepWeaveModal must never coerce budgetTokens 0 to null');

  const dockSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/KbWeaveProgressDock.tsx'), 'utf8');
  assert.ok(dockSrc.includes('buildResumeWeaveRunPayload'), 'KbWeaveProgressDock must send explicit 0 budget via buildResumeWeaveRunPayload');
  assert.ok(!dockSrc.includes('run.max_token_budget > 0 ? run.max_token_budget : null'), 'KbWeaveProgressDock must never coerce max_token_budget 0 to null');

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes("import './styles/typography.css'"));
  assert.ok(mainSrc.includes('fontSizePx={appearance.font_size_px}'));
  assert.ok(mainSrc.includes('openDeepWeaveNonce={graphDeepWeaveNonce}'));
  assert.ok(mainSrc.includes('onOpenDeepWeave'));
});

// ---------------------------------------------------------------------------
// R78-T6: Phase 6 CSS Accessibility, Collision-Free Graph Bar & Zero Crimson
// ---------------------------------------------------------------------------
test('R78-T6: weave-cockpit.css & graph-flagship.css enforce :focus-visible, reduced-motion, zero crimson, and collision-free 1024px layout', () => {
  const weaveCss = fs.readFileSync(path.resolve(root, 'src/features/graph/weave-cockpit.css'), 'utf8');
  assert.ok(weaveCss.includes(':focus-visible'));
  assert.ok(weaveCss.includes('prefers-reduced-motion: reduce'));
  assert.ok(!/#(?:dc2626|ef4444|b91c1c|991b1b)/i.test(weaveCss), 'weave-cockpit.css must never use crimson red');
  assert.ok(
    /\.weave-cockpit-filters\s*\{[^}]*flex-wrap:\s*wrap/s.test(weaveCss),
    'weave-cockpit-filters must wrap cleanly so the 5th filter pill never clips at 1024x720 @ 18px',
  );

  const graphCss = fs.readFileSync(path.resolve(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  assert.ok(graphCss.includes('.graph-single-node-bar .graph-kind-badge'));
  assert.ok(graphCss.includes('bottom: 62px;'));
  assert.ok(graphCss.includes('--mw-graph-font-scale'));
  assert.ok(graphCss.includes('container-name: graph-stage;'), 'graph-main-column must declare graph-stage container query');
  assert.ok(graphCss.includes('@container graph-stage (max-width: 820px)'), 'graph-flagship.css must compact legend on narrow canvas strips');
  assert.ok(graphCss.includes('.graph-workspace[data-dual-drawers="true"]'), 'graph-flagship.css must guard dual-drawer bottom bar spacing');

  // Dual-drawer mutual exclusion threshold protects 1360x920 and 1024x720 while allowing >= 1520px
  assert.equal(weaveHelpersMod.GRAPH_DUAL_DRAWER_MIN_WIDTH, 1520);
  assert.equal(weaveHelpersMod.shouldMutuallyExcludeGraphDrawers(1024), true);
  assert.equal(weaveHelpersMod.shouldMutuallyExcludeGraphDrawers(1360), true);
  assert.equal(weaveHelpersMod.shouldMutuallyExcludeGraphDrawers(1519), true);
  assert.equal(weaveHelpersMod.shouldMutuallyExcludeGraphDrawers(1520), false);
  assert.equal(weaveHelpersMod.shouldMutuallyExcludeGraphDrawers(1600), false);
});

// ---------------------------------------------------------------------------
// R78-T7: Folder Organize Card & Chat Embedded Cards Zero Horizontal Blowout
// ---------------------------------------------------------------------------
test('R78-T7: FolderOrganizeCard and Chat embedded cards enforce minmax(0, 1fr) grid containment and wrapping chips', () => {
  const folderCss = fs.readFileSync(path.resolve(root, 'src/features/import/folder-import.css'), 'utf8');
  for (const sel of [
    '.fi-card',
    '.fi-questions-section',
    '.fi-question-card',
    '.fi-option-btn',
    '.fi-clusters-body',
    '.fi-cluster-row',
    '.audio-attr-card',
    '.audio-attr-item',
  ]) {
    const escaped = sel.replace('.', '\\.');
    const re = new RegExp(`${escaped}\\s*\\{[^}]*grid-template-columns:\\s*minmax\\(0,\\s*1fr\\)`, 's');
    assert.ok(re.test(folderCss), `${sel} MUST declare grid-template-columns: minmax(0, 1fr) to prevent CSS Grid min-content horizontal blowout`);
  }

  // .fi-example-chip must wrap long Windows paths and parenthetical dir lists instead of nowrap blowout
  const exampleChipMatch = folderCss.match(/\.fi-example-chip\s*\{([^}]*)\}/s);
  assert.ok(exampleChipMatch, '.fi-example-chip rule must exist');
  const chipBody = exampleChipMatch[1];
  assert.ok(chipBody.includes('white-space: normal;'), '.fi-example-chip must wrap (white-space: normal)');
  assert.ok(chipBody.includes('overflow-wrap: anywhere;'), '.fi-example-chip must break long Windows paths cleanly');
  assert.ok(chipBody.includes('max-width: 100%;'), '.fi-example-chip must clamp max-width: 100%');
  assert.ok(!chipBody.includes('white-space: nowrap'), '.fi-example-chip must NOT use white-space: nowrap');

  // Strategy option grid must use min(..., 100%) so 3-option cards never clip at narrow viewports
  assert.ok(
    /\.fi-question-options\s*\{[^}]*minmax\(min\(\d+px,\s*100%\),\s*1fr\)/s.test(folderCss),
    '.fi-question-options must use minmax(min(..., 100%), 1fr) for responsive multi-column reflow',
  );

  // Chat embedded wrappers must preserve strict min-width: 0 / max-width: 100% containment
  const chatCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat.css'), 'utf8');
  assert.ok(/\.chat-message\s*\{[^}]*min-width:\s*0/s.test(chatCss), '.chat-message must enforce min-width: 0');
  assert.ok(/\.chat-ai-body\s*\{[^}]*max-width:\s*100%/s.test(chatCss), '.chat-ai-body must enforce max-width: 100%');

  const chatFlagshipCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.ok(
    /\.chat-graph-context-card\s*\{[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)/s.test(chatFlagshipCss),
    '.chat-graph-context-card must enforce minmax(0, 1fr)',
  );
  assert.ok(
    /\.chat-interactive-card\s*\{[^}]*max-width:\s*100%/s.test(chatFlagshipCss),
    '.chat-interactive-card must enforce max-width: 100%',
  );
});
