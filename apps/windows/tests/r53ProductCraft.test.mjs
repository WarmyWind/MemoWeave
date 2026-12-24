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
    `mw-r53-${path.basename(relPath)}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 6)}.mjs`,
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

const audioActMod = await loadTs('src/features/audio/audioActivityHelpers.ts');
const audioSettingsMod = await loadTs('src/features/settings/AudioSettingsPane.tsx');
const toolStepsMod = await loadTs('src/features/chat/ToolStepsAccordion.tsx');
const builtinProgressMod = await loadTs('src/features/chat/BuiltinProgress.tsx');
const smoothRevealMod = await loadTs('src/features/chat/smoothStreamReveal.ts');
const chatPaneHelpersMod = await loadTs('src/features/chat/chatPaneHelpers.ts');
const builtinChatHelpersMod = await loadTs('src/features/chat/builtinChatHelpers.ts');
const builtinTurnViewsMod = await loadTs('src/features/chat/BuiltinTurnViews.tsx');
const folderCardMod = await loadTs('src/features/import/ConversationalFolderImportCard.tsx');
const graphCoreHubMod = await loadTs('src/features/graph/graphCoreHubHelpers.ts');
const graphSurfaceMod = await loadTs('src/features/graph/GraphSurface.tsx');
const chatStorageMod = await loadTs('src/features/chat/chatStorage.ts');
const appearanceMod = await loadTs('src/features/appearance/appearance.ts');
const inspectorMod = await loadTs('src/features/graph/GraphInspectorDrawer.tsx');
const ctxMenuMod = await loadTs('src/features/graph/GraphContextMenu.tsx');
const selBarMod = await loadTs('src/features/graph/GraphSelectionBar.tsx');

// ---------------------------------------------------------------------------
// ITEM-1: Calm "待整理" instead of anxiety-inducing "整理未完成" + Auto-Organize Conditions
// ---------------------------------------------------------------------------
test('ITEM-1: Audio & Screen statuses use calm 待整理 (never 整理未完成 / danger) with clear auto-organize conditions', () => {
  const failedStage = audioActMod.formatAudioActivityStage({ stage: 'failed' });
  assert.equal(failedStage.label, '待整理');
  assert.equal(failedStage.tone, 'muted');
  assert.notEqual(failedStage.tone, 'danger');
  assert.ok(!failedStage.label.includes('整理未完成'));

  const savedOnlyStage = audioActMod.formatAudioActivityStage({ stage: 'saved_audio_only' });
  assert.equal(savedOnlyStage.label, '原音已保存 · 待整理');
  assert.equal(savedOnlyStage.tone, 'muted');

  const failedExcerpt = audioActMod.formatAudioActivityExcerpt({
    stage: 'failed',
    transcript_excerpt: '',
    detail: '',
  });
  assert.ok(failedExcerpt.includes('原音已保存'), failedExcerpt);
  assert.ok(failedExcerpt.includes('自动整理'), failedExcerpt);
  assert.ok(failedExcerpt.includes('智能梳理'), failedExcerpt);

  // Even if legacy backend detail contains alarming copy, fallback stays calm
  const sanitizedFailedExcerpt = audioActMod.formatAudioActivityExcerpt({
    stage: 'failed',
    transcript_excerpt: '',
    detail: '整理未完成',
  });
  assert.ok(!sanitizedFailedExcerpt.includes('整理未完成'));
  assert.ok(sanitizedFailedExcerpt.includes('自动整理'));

  const savedOnlyExcerpt = audioActMod.formatAudioActivityExcerpt({
    stage: 'saved_audio_only',
    transcript_excerpt: '',
    detail: '',
  });
  assert.ok(savedOnlyExcerpt.includes('空闲时自动整理'));
  assert.ok(savedOnlyExcerpt.includes('智能梳理'));

  // AudioSettingsPane renders calm 待整理 for processing_failures and explains auto-organize conditions
  const audioPaneHtml = renderToStaticMarkup(
    createElement(audioSettingsMod.AudioSettingsPane, {
      connected: true,
      memoryReady: true,
      initialAudioStatus: {
        kind: 'audio_capture_status',
        model_state: 'ready',
        proactive_enabled: false,
        inputs: [
          {
            input: 'microphone',
            label: 'USB 麦克风',
            state: 'stopped',
            input_stopped: true,
            cleanup_pending: false,
            stored_chunks: 12,
            recognized_units: 9,
            processing_failures: 3,
            voice_matching: false,
            gap_intervals: 0,
            stop_receipt: null,
          },
        ],
      },
      recentActivities: [
        {
          id: 'act-pending-1',
          recorded_at_ms: Date.now() - 30_000,
          duration_ms: 5400,
          source_label: '麦克风',
          stage: 'failed',
          transcript_excerpt: '',
          entities_extracted: 0,
          detail: '',
        },
      ],
      onChanged: async () => {},
    }),
  );
  assert.ok(!audioPaneHtml.includes('整理未完成'), 'AudioSettingsPane must NEVER show 整理未完成');
  assert.ok(!audioPaneHtml.includes('处理未完成'), 'AudioSettingsPane must NEVER show 处理未完成');
  assert.ok(!audioPaneHtml.includes('data-tone="danger"'), 'Pending audio activity must NOT render crimson danger pill');
  assert.ok(audioPaneHtml.includes('另有 3 段待整理'));
  assert.ok(audioPaneHtml.includes('停顿/空闲时自动完成转写'));

  // ScreenSettingsPane replaces 处理未完成 with calm 待整理
  const screenSrc = fs.readFileSync(path.join(root, 'src/features/settings/ScreenSettingsPane.tsx'), 'utf8');
  assert.ok(!screenSrc.includes('处理未完成'), 'ScreenSettingsPane must not contain 处理未完成');
  assert.ok(screenSrc.includes('项待整理（空闲且模型就绪时自动补齐）'));
});

// ---------------------------------------------------------------------------
// ITEM-2: Calm Session Execution Process (Zero Harsh Red Failure Badges, Zero "X 项未完成")
// ---------------------------------------------------------------------------
test('ITEM-2: ToolStepsAccordion & BuiltinProgress never render crimson fail badges or 项未完成 / 有步骤未完成 anxiety', () => {
  const mixedSteps = [
    { id: 's1', kind: 'search', summary: 'memoweave_search_memory("预算")', status: 'failed' },
    { id: 's2', kind: 'search', summary: 'memoweave_query_kg("星桥")', status: 'completed' },
    { id: 's3', kind: 'shell', summary: 'declined_cmd', status: 'declined' },
  ];

  // Pure status mapping
  assert.deepEqual(toolStepsMod.toolStepStatusMeta('completed'), { label: '已完成', tone: 'done' });
  assert.deepEqual(toolStepsMod.toolStepStatusMeta('failed'), { label: '已换用其他方式', tone: 'neutral' });
  assert.deepEqual(toolStepsMod.toolStepStatusMeta('error'), { label: '已换用其他方式', tone: 'neutral' });
  assert.deepEqual(toolStepsMod.toolStepStatusMeta('declined'), { label: '未执行', tone: 'neutral' });
  assert.deepEqual(toolStepsMod.toolStepStatusMeta('running'), { label: '执行中', tone: 'running' });

  // Header summary pill is ALWAYS calm 已完成 once nothing is running
  assert.deepEqual(toolStepsMod.summarizeToolStepsHeader(mixedSteps), { label: '已完成', tone: 'done' });
  assert.deepEqual(
    toolStepsMod.summarizeToolStepsHeader([...mixedSteps, { id: 's4', kind: 'file', summary: 'read', status: 'running' }]),
    { label: '执行中', tone: 'running' },
  );

  // Rendered accordion contains ZERO 项未完成 and ZERO data-tone="fail"
  const accordionHtml = renderToStaticMarkup(
    createElement(toolStepsMod.ToolStepsAccordion, { steps: mixedSteps, defaultOpen: true }),
  );
  assert.ok(accordionHtml.includes('已完成'));
  assert.ok(accordionHtml.includes('已换用其他方式'));
  assert.ok(accordionHtml.includes('未执行'));
  assert.ok(!accordionHtml.includes('项未完成'), 'ToolStepsAccordion must never display X 项未完成');
  assert.ok(!accordionHtml.includes('data-tone="fail"'), 'ToolStepsAccordion must never apply crimson fail tone');
  assert.ok(!accordionHtml.includes('>失败<'), 'Individual failed step must use calm muted label');

  // BuiltinProgress must NOT render 有步骤未完成 warning even when intermediate steps failed
  const progressHtml = renderToStaticMarkup(
    createElement(builtinProgressMod.BuiltinProgress, {
      turn: {
        id: 't1',
        question: '总结项目风险',
        state: 'completed',
        answer: '已完成总结。',
        citations: [],
        steps: [
          { id: 'st1', tool: 'memory_search', state: 'failed', failure: 'unavailable', summary: '初次尝试' },
          { id: 'st2', tool: 'read_memory_source', state: 'completed', summary: '已读取来源' },
        ],
      },
    }),
  );
  assert.ok(!progressHtml.includes('有步骤未完成'), 'BuiltinProgress must NOT render builtin-step-warning');
  assert.ok(!progressHtml.includes('builtin-step-warning'));
  assert.ok(!progressHtml.includes('项未完成'));

  // CSS guard: chat-flagship.css must not color tool-steps badges crimson red
  const flagshipCss = fs.readFileSync(path.join(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.ok(!flagshipCss.includes('.tool-steps-summary-pill[data-tone="fail"]'));
  assert.ok(!flagshipCss.includes('.tool-step-badge[data-tone="fail"]'));
});

// ---------------------------------------------------------------------------
// ITEM-3: Genuine Silky Typewriter / Streaming Reveal Animation
// ---------------------------------------------------------------------------
test('ITEM-3: SmoothStreamRevealer with animateReveal=true glides smoothly after active flips false, while history snaps instantly', () => {
  const fullReply = '星桥迁移方案的核心里程碑包括：第一阶段完成灰度压测与指标核验，第二阶段完成双活切换与回滚演练，第三阶段完成全量流量接管并沉淀复盘报告。';
  const total = smoothRevealMod.splitGraphemes(fullReply).length;

  // 1) Live streaming turn: active flips true -> false mid-reveal with animateReveal=true -> MUST NOT snap!
  const liveRevealer = new smoothRevealMod.SmoothStreamRevealer('', true, true);
  liveRevealer.update(fullReply, true, false, true);
  const frame1 = liveRevealer.step(16.67, false);
  assert.ok(frame1.shownCount > 0 && frame1.shownCount < 10, `First frame should be gentle, got ${frame1.shownCount}`);

  // Backend finishes streaming while revealer still has most text queued
  const afterDone = liveRevealer.update(fullReply, false, false, true);
  assert.equal(afterDone.shownCount, frame1.shownCount, 'Flipping active=false with animateReveal=true MUST NOT snap');
  assert.equal(afterDone.done, false);
  assert.equal(afterDone.revealing, true);

  let stepsAfterDone = 0;
  let cur = afterDone;
  while (!cur.done && stepsAfterDone < 120) {
    cur = liveRevealer.step(16.67, false);
    stepsAfterDone += 1;
  }
  assert.equal(cur.text, fullReply);
  assert.equal(cur.done, true);
  assert.equal(cur.revealing, false);
  assert.ok(stepsAfterDone >= 15, `Expected silky multi-frame drain after stream completion, got ${stepsAfterDone}`);

  // 2) Single-chunk non-streaming arrival on live turn (active=false, animateReveal=true) still types smoothly
  const burstLive = new smoothRevealMod.SmoothStreamRevealer(fullReply, false, true);
  assert.equal(burstLive.state.shownCount, 0);
  assert.equal(burstLive.state.revealing, true);
  const b1 = burstLive.step(16.67, false);
  assert.ok(b1.shownCount > 0 && b1.shownCount < total);
  // Still snaps immediately if tab becomes hidden!
  const bHidden = burstLive.step(16.67, true);
  assert.equal(bHidden.text, fullReply);
  assert.equal(bHidden.done, true);

  // 3) Restored historical turn (active=false, animateReveal=false) renders 100% instantaneously
  const restored = new smoothRevealMod.SmoothStreamRevealer(fullReply, false, false);
  assert.equal(restored.state.text, fullReply);
  assert.equal(restored.state.done, true);
  assert.equal(restored.state.revealing, false);

  // 4) Very long 1,500-char reply never dumps 80 chars in a single frame and finishes smoothly (~3s)
  assert.ok(smoothRevealMod.computeRevealStep(1500, 16.67) <= 10);
  assert.ok(smoothRevealMod.computeRevealStep(12, 16.67) <= 2);

  // 5) Wiring check in ChatLlmTurnArticle, BuiltinTurnViews, ChatStreamPrimitives
  const llmArticleSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatLlmTurnArticle.tsx'), 'utf8');
  const builtinViewsSrc = fs.readFileSync(path.join(root, 'src/features/chat/BuiltinTurnViews.tsx'), 'utf8');
  const primitivesSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatStreamPrimitives.tsx'), 'utf8');
  assert.ok(llmArticleSrc.includes('animateReveal={!e.restored}'));
  assert.ok(builtinViewsSrc.includes('animateReveal={true}'));
  assert.ok(builtinViewsSrc.includes('animateReveal={false}'));
  assert.ok(primitivesSrc.includes('ResizeObserver'), 'useStickyAutoScroll must track typewriter growth via ResizeObserver');
});

// ---------------------------------------------------------------------------
// ITEM-4: Persist Failed, Unavailable, Stopped, Cancelled & Interrupted Chat Turns Into History
// ---------------------------------------------------------------------------
test('ITEM-4: serializeTimelineItems, hydrateSessionItems & buildBuiltinSavedTurns persist and restore failed/stopped turns cleanly', () => {
  const now = 1_766_360_000_000;
  const items = [
    {
      kind: 'llm',
      id: 'turn-ok',
      createdAtMs: now - 3000,
      entry: {
        id: 'turn-ok',
        question: '今天有哪些重要进展？',
        pending: false,
        createdAtMs: now - 3000,
        modelLabel: 'Codex',
        message: {
          id: 'turn-ok',
          state: 'answered',
          detail: '',
          answer: null,
          markdown: '已完成两项压测验证。',
          tool_steps: [],
          pending_approval: null,
          citations: [],
          query_revision: 1,
          can_adjust: false,
          scope_label: '',
        },
      },
    },
    {
      kind: 'llm',
      id: 'turn-fail',
      createdAtMs: now - 2000,
      entry: {
        id: 'turn-fail',
        question: '帮我拉取本周外部接口报告',
        pending: false,
        createdAtMs: now - 2000,
        modelLabel: 'Codex',
        message: {
          id: 'turn-fail',
          state: 'failed',
          detail: '模型服务配额已用尽，请稍后重试。',
          answer: null,
          markdown: null,
          tool_steps: [{ id: 'ts1', kind: 'search', summary: '查询记忆', status: 'completed' }],
          pending_approval: null,
          citations: [],
          query_revision: 1,
          can_adjust: false,
          scope_label: '',
        },
      },
    },
    {
      kind: 'llm',
      id: 'turn-stopped',
      createdAtMs: now - 1000,
      entry: {
        id: 'turn-stopped',
        question: '帮我写一份 5000 字长文',
        pending: false,
        createdAtMs: now - 1000,
        modelLabel: 'Codex',
        message: {
          id: 'turn-stopped',
          state: 'stopped',
          detail: '',
          answer: null,
          markdown: null,
          tool_steps: [],
          pending_approval: null,
          citations: [],
          query_revision: 1,
          can_adjust: false,
          scope_label: '',
        },
      },
    },
  ];

  const serialized = chatPaneHelpersMod.serializeTimelineItems(items, 'Codex');
  assert.equal(serialized.length, 3, 'Must persist answered, failed, and stopped turns');
  assert.equal(serialized[1].state, 'failed');
  assert.equal(serialized[1].answer, '模型服务配额已用尽，请稍后重试。');
  assert.equal(serialized[1].tool_steps.length, 1);
  assert.equal(serialized[2].state, 'stopped');
  assert.ok(serialized[2].answer.includes('本次回答已停止'));

  // Hydrating puts error detail into message.detail and keeps markdown null so TurnFeedback + Retry renders cleanly
  const hydrated = chatPaneHelpersMod.hydrateSessionItems({
    id: 'sess-fail-1',
    title: '失败记录测试',
    backend: 'codex',
    model: 'gpt-5',
    updated_at_ms: now,
    turns: serialized,
  });
  assert.equal(hydrated.length, 3);
  assert.equal(hydrated[1].entry.message.state, 'failed');
  assert.equal(hydrated[1].entry.message.detail, '模型服务配额已用尽，请稍后重试。');
  assert.equal(hydrated[1].entry.message.markdown, null);
  assert.equal(hydrated[2].entry.message.state, 'stopped');
  assert.ok(hydrated[2].entry.message.detail.includes('本次回答已停止'));

  // Built-in chat persists completed, failed, cancelled, AND interruptedTurn!
  const builtinSaved = builtinChatHelpersMod.buildBuiltinSavedTurns(
    [
      {
        id: 'bt-fail',
        question: '连接本地 Ollama 总结周报',
        state: 'failed',
        failure: 'unavailable',
        answer: '',
        citations: [],
        steps: [],
      },
      {
        id: 'bt-cancel',
        question: '整理全年文档',
        state: 'cancelled',
        answer: '',
        citations: [],
        steps: [],
      },
    ],
    { 'bt-fail': now - 2000, 'bt-cancel': now - 1000 },
    'qwen3',
    { id: 'bt-int', question: '测试中断保存', reason: '无法建立内置对话会话', createdAtMs: now },
  );
  assert.equal(builtinSaved.length, 3);
  assert.equal(builtinSaved[0].state, 'failed');
  assert.ok(builtinSaved[0].answer.includes('无法连接'));
  assert.equal(builtinSaved[1].state, 'cancelled');
  assert.equal(builtinSaved[1].answer, '本次回答已停止');
  assert.equal(builtinSaved[2].state, 'failed');
  assert.equal(builtinSaved[2].answer, '无法建立内置对话会话');

  // BuiltinArchiveThread renders restored failed/cancelled turns with TurnFeedback + Retry button
  const archiveHtml = renderToStaticMarkup(
    createElement(builtinTurnViewsMod.BuiltinArchiveThread, {
      archive: {
        id: 'arch-1',
        title: '包含失败记录的历史',
        backend: 'builtin_pi',
        model: 'qwen3',
        updated_at_ms: now,
        turns: builtinSaved,
      },
      active: true,
      drawerTurnId: null,
      appControlHost: {
        appearance: { mode: 'light', theme: 'paper', font_size_px: 14 },
        onAppearance: () => {},
        onNavigate: () => {},
        onSettings: () => {},
        onReplayOnboarding: () => {},
        onRefreshStatus: async () => {},
        onOpenTask: () => {},
        onOpenReport: () => {},
        onOpenObservation: () => {},
        onOpenObservations: () => {},
      },
      workspace: {
        onSettings: () => {},
        onOpenReport: () => {},
        onOpenObservation: () => {},
        onOpenObservations: () => {},
      },
      onPreparationTask: () => {},
      onToggleSources: () => {},
      onRetryPrompt: () => {},
      onCloseArchive: () => {},
    }),
  );
  assert.ok(archiveHtml.includes('本次回答未完成'));
  assert.ok(archiveHtml.includes('本次回答已停止'));
  assert.ok(archiveHtml.includes('重试'));
  assert.ok(archiveHtml.includes('重新生成'));
});

// ---------------------------------------------------------------------------
// ITEM-5: Entering "对话" Page OR Switching Chat Engine Starts a Fresh New Session
// ---------------------------------------------------------------------------
test('ITEM-5: Entering 对话 or switching engine always starts a fresh new session without auto-restoring old threads', () => {
  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  const convSrc = fs.readFileSync(path.join(root, 'src/features/chat/ConversationPane.tsx'), 'utf8');
  const chatSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  const hookSrc = fs.readFileSync(path.join(root, 'src/app/useSavedChatSessions.ts'), 'utf8');

  assert.ok(mainSrc.includes("if(p==='chat'){savedChat.onNewChat({silent:true})}"), 'Clicking 对话 in sidebar must silently start a fresh session');
  assert.ok(mainSrc.includes('onClearSelectedSession={savedChat.onClearSelectedSession}'));
  assert.ok(convSrc.includes('onClearSelectedSessionRef.current?.()'), 'Switching chat engine must clear stale selectedSessionRequest');
  assert.ok(convSrc.includes('effectiveSelectedSessionRequest'));
  assert.ok(!chatSrc.includes('restoreInitial'), 'ChatPane must NEVER auto-restore savedSessions[0] on mount or engine switch');
  assert.ok(hookSrc.includes('onClearSelectedSession'));
  assert.ok(hookSrc.includes('newChatSilent'));
});

// ---------------------------------------------------------------------------
// ITEM-6 Frontend: Detected File Work Period Pill on Folder Import Preview Card
// ---------------------------------------------------------------------------
test('ITEM-6 Frontend: ConversationalFolderImportCard renders historical & recent dominant_period pills', () => {
  const previewHtml = renderToStaticMarkup(
    createElement(folderCardMod.ConversationalFolderImportCard, {
      stage: 'preview',
      defaultClustersOpen: true,
      plan: {
        plan_id: 'plan-period',
        root_path: 'D:\\Work',
        root_name: 'Work',
        large_file_threshold_mb: 100,
        scan_elapsed_ms: 15,
        total_dirs: 2,
        total_files: 8,
        total_bytes: 120_000,
        parseable_files: 8,
        noise_files: 0,
        noise_bytes: 0,
        large_files: [],
        groups: [
          {
            id: 'g-hist',
            canonical_name: '2024 年度复盘',
            category: 'project',
            importance: 'medium',
            file_count: 4,
            parseable_count: 4,
            total_bytes: 60_000,
            large_file_count: 0,
            merged_from: [],
            sub_topics: [],
            sample_files: ['复盘.md'],
            rationale: '历史工作目录',
            default_include: true,
            dominant_period: '2024 Q4',
            is_historical: true,
          },
          {
            id: 'g-recent',
            canonical_name: '星桥二期推进',
            category: 'project',
            importance: 'high',
            file_count: 4,
            parseable_count: 4,
            total_bytes: 60_000,
            large_file_count: 0,
            merged_from: [],
            sub_topics: [],
            sample_files: ['方案.md'],
            rationale: '近期活跃目录',
            default_include: true,
            dominant_period: '2026-12',
            is_historical: false,
          },
        ],
        merged_group_count: 0,
        questions: [],
        summary: 'ok',
      },
    }),
  );
  assert.ok(previewHtml.includes('class="fi-period-badge is-historical"'));
  assert.ok(previewHtml.includes('2024 Q4 · 历史阶段'));
  assert.ok(previewHtml.includes('class="fi-period-badge is-recent"'));
  assert.ok(previewHtml.includes('2026-12 · 近期'));
});

// ---------------------------------------------------------------------------
// ITEMS 7, 8, & 9: Flagship Knowledge Graph — No 项目概览, Always-On Core Hubs, Ego-Centered Expansion
// ---------------------------------------------------------------------------
test('ITEMS 7/8/9: selectCoreHubNodeIds, full-graph expandEgoNeighborhood, trail & removed 项目概览 / 核心枢纽 toggles', () => {
  // 1) Small graph (<= 12 nodes) keeps ALL nodes
  const smallNodes = Array.from({ length: 10 }, (_, i) => ({
    id: `n${i}`,
    kind: i < 2 ? 'project' : 'document',
    label: `节点 ${i}`,
    archived: false,
    evidence_count: 1,
  }));
  const smallHubs = graphCoreHubMod.selectCoreHubNodeIds(smallNodes, new Map());
  assert.equal(smallHubs.size, 10, 'Graphs <= 12 nodes must keep all nodes');

  // 2) Larger graph (> 12 nodes) selects projects + top highest-degree hubs (capped at 14)
  const bigNodes = [
    ...Array.from({ length: 4 }, (_, i) => ({ id: `proj-${i}`, kind: 'project', label: `项目 ${i}`, archived: false, evidence_count: 5 })),
    ...Array.from({ length: 12 }, (_, i) => ({ id: `hub-${i}`, kind: 'person', label: `核心人物 ${i}`, archived: false, evidence_count: 3 })),
    ...Array.from({ length: 24 }, (_, i) => ({ id: `leaf-${i}`, kind: 'document', label: `文档 ${i}`, archived: false, evidence_count: 1 })),
  ];
  const degreeMap = new Map();
  for (let i = 0; i < 4; i++) degreeMap.set(`proj-${i}`, 8 - i);
  for (let i = 0; i < 12; i++) degreeMap.set(`hub-${i}`, 12 - i); // degrees 12..1
  for (let i = 0; i < 24; i++) degreeMap.set(`leaf-${i}`, 1);

  const coreHubs = graphCoreHubMod.selectCoreHubNodeIds(bigNodes, degreeMap);
  assert.equal(coreHubs.size, 14, 'Default core hub view must cap cleanly at 14 nodes');
  for (let i = 0; i < 4; i++) assert.ok(coreHubs.has(`proj-${i}`), `Must include project proj-${i}`);
  for (let i = 0; i < 10; i++) assert.ok(coreHubs.has(`hub-${i}`), `Must include top hub-${i}`);
  assert.ok(!coreHubs.has('leaf-0'), 'Leaf documents should stay tucked away until node expansion');

  // 3) Ego-Centered Expansion expands ALL 1-hop / 2-hop neighbors from the FULL graph (bypassing hub trim!)
  const fullEdges = [
    { from: 'proj-0', to: 'leaf-0' },
    { from: 'proj-0', to: 'leaf-1' },
    { from: 'proj-0', to: 'hub-0' },
    { from: 'leaf-0', to: 'leaf-2' }, // 2-hop neighbor
    { from: 'proj-1', to: 'leaf-20' }, // unrelated cluster
  ];
  const hop1 = graphCoreHubMod.expandEgoNeighborhood(bigNodes, fullEdges, ['proj-0'], 1);
  assert.ok(hop1.nodeIds.has('proj-0'));
  assert.ok(hop1.nodeIds.has('leaf-0'), '1-hop expansion must reveal hidden leaf-0 from full graph');
  assert.ok(hop1.nodeIds.has('leaf-1'), '1-hop expansion must reveal hidden leaf-1 from full graph');
  assert.ok(hop1.nodeIds.has('hub-0'));
  assert.ok(!hop1.nodeIds.has('leaf-2'), '2-hop neighbor excluded at 1-hop');
  assert.ok(!hop1.nodeIds.has('leaf-20'), 'Unrelated cluster excluded');

  const hop2 = graphCoreHubMod.expandEgoNeighborhood(bigNodes, fullEdges, ['proj-0'], 2);
  assert.ok(hop2.nodeIds.has('leaf-2'), '2-hop expansion must reveal 2-hop neighbor leaf-2');

  // 4) Ego expansion trail steps forward and back cleanly without duplicate cycles
  let trail = graphCoreHubMod.pushFocusTrail([], 'proj-0');
  trail = graphCoreHubMod.pushFocusTrail(trail, 'hub-0');
  trail = graphCoreHubMod.pushFocusTrail(trail, 'leaf-0');
  assert.deepEqual(trail, ['proj-0', 'hub-0', 'leaf-0']);
  assert.deepEqual(graphCoreHubMod.pushFocusTrail(trail, 'proj-0'), ['proj-0']);

  // 5) Structural UI verification on MemoryGraphPane, GraphInspectorDrawer, GraphContextMenu, GraphSelectionBar
  const graphSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(!graphSrc.includes('项目概览'), 'ITEM-8: 项目概览 tab must be completely removed');
  assert.ok(!graphSrc.includes('KbHealthPanel'), 'ITEM-8: KbHealthPanel must be removed from Graph canvas');
  assert.ok(!graphSrc.includes('graph-filter-hubs'), 'ITEM-7: 核心枢纽 toggle button must be removed');
  assert.ok(!graphSrc.includes("radarFilter === 'hubs'"), 'ITEM-7: 核心枢纽 radar toggle must be removed');
  const graphSurfaceSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');
  assert.ok(graphSrc.includes('data-testid="graph-ego-trail"'), 'ITEM-9: Ego expansion breadcrumb bar must exist');
  assert.ok(graphSrc.includes('返回核心枢纽'), 'ITEM-9: Must provide 返回核心枢纽 exit CTA');
  assert.ok(graphSurfaceSrc.includes('双击任意节点') && graphSurfaceSrc.includes('展开关联图谱'), 'Shortcut help popover preserves double-click Ego tip');

  const inspectorHtml = renderToStaticMarkup(
    createElement(inspectorMod.GraphInspectorDrawer, {
      node: {
        id: 'proj-0',
        kind: 'project',
        label: '星桥迁移方案',
        summary: '核心项目',
        tags: [],
        aliases: [],
        verified: true,
        archived: false,
        origin: 'manual',
        availability: 'available',
        evidence_count: 0,
        matched: false,
      },
      allNodes: [],
      allEdges: [],
      epochKey: '1',
      onClose: () => {},
      onFocusNode: () => {},
      onSelectPeer: () => {},
      onOpenPeople: () => {},
      onEvent: () => {},
      onObservation: () => {},
      onMutated: () => {},
    }),
  );
  assert.ok(inspectorHtml.includes('以此为核心展开'), 'Inspector must label focus CTA as 以此为核心展开');

  const ctxHtml = renderToStaticMarkup(
    createElement(ctxMenuMod.GraphContextMenu, {
      menu: { target: 'nodes', x: 100, y: 100, nodeIds: ['proj-0'], primaryLabel: '星桥迁移方案' },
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
  assert.ok(ctxHtml.includes('以此为核心展开图谱'));

  const selBarHtml = renderToStaticMarkup(
    createElement(selBarMod.GraphSelectionBar, {
      count: 2,
      onStartChat: () => {},
      onReorganize: () => {},
      onGroupProject: () => {},
      onFocusSubgraph: () => {},
      onDelete: () => {},
      onClear: () => {},
    }),
  );
  const selBarSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphSelectionBar.tsx'), 'utf8');
  assert.ok(selBarHtml.includes('更多'));
  assert.ok(selBarSrc.includes('以此为核心展开'));
});

// ---------------------------------------------------------------------------
// R54B [P1-1] & [P1-2]: Ego Trail Above Workspace (Zero Drawer Occlusion) & High-Contrast Hover
// ---------------------------------------------------------------------------
test('R54B [P1-1/P1-2]: .graph-ego-trail sits ABOVE .graph-workspace and button hover contrast is never overridden by .graph-trail', () => {
  const graphPaneSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  const egoIdx = graphPaneSrc.indexOf('data-testid="graph-ego-trail"');
  const workspaceIdx = graphPaneSrc.indexOf('className="graph-workspace"');
  assert.ok(egoIdx > 0 && workspaceIdx > 0, 'Both graph-ego-trail and graph-workspace must exist');
  assert.ok(
    egoIdx < workspaceIdx,
    'P1-1: .graph-ego-trail MUST render BEFORE/ABOVE .graph-workspace so .graph-detail-drawer never occludes 1跳|2跳 or 返回核心枢纽',
  );
  assert.ok(graphPaneSrc.includes('className="graph-ego-hop-btn"'), 'Hop buttons must carry .graph-ego-hop-btn class');

  const graphCss = fs.readFileSync(path.join(root, 'src/features/graph/graph.css'), 'utf8');
  assert.ok(
    graphCss.includes('.graph-trail button:not(.graph-ego-back-btn):not(.graph-ego-hop-btn):hover'),
    'P1-2: .graph-trail button:hover must exclude .graph-ego-back-btn and .graph-ego-hop-btn',
  );
  assert.ok(
    !graphCss.includes('.graph-trail button:hover {'),
    'P1-2: unscoped .graph-trail button:hover must not exist',
  );

  const flagshipCss = fs.readFileSync(path.join(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  assert.ok(
    flagshipCss.includes('.graph-ego-trail .graph-ego-back-btn:hover'),
    'P1-2: .graph-ego-trail .graph-ego-back-btn:hover must explicitly style hover state',
  );
  const backHoverBlock = flagshipCss.slice(
    flagshipCss.indexOf('.graph-ego-trail .graph-ego-back-btn:hover'),
    flagshipCss.indexOf('}', flagshipCss.indexOf('.graph-ego-trail .graph-ego-back-btn:hover')) + 1,
  );
  assert.ok(backHoverBlock.includes('background: var(--accent-fill)'), backHoverBlock);
  assert.ok(backHoverBlock.includes('border-color: var(--accent-fill)'), backHoverBlock);
  assert.ok(backHoverBlock.includes('color: #ffffff'), backHoverBlock);
});

// ---------------------------------------------------------------------------
// R54B [P1-3]: Double-Clicking Document (source:...) Nodes Reliably Enters Ego Expansion Mode
// ---------------------------------------------------------------------------
test('R54B [P1-3]: Ego expansion works identically for source:... document nodes, and right-edge drawer overlap never swallows double-clicks', () => {
  const docId = 'source:2cbcb4d4-0757-4a61-a685-7be7b798484c:3fbe4cd2-160d-415f-b1b7-7a074c5d72b1:1';
  const projId = 'kb-folder-proj:35e678ba54764dae';
  const personId = 'person-mention:b410aee4-0135-5d02-9223-7cbba3992646';
  const topicId = 'topic:march-2026';
  const secondDocId = 'source:2cbcb4d4-0757-4a61-a685-7be7b798484c:f7593458-caa1-4729-b1fc-f7af3db974bf:1';

  const allNodes = [
    { id: docId, kind: 'document', label: '实施方案.md' },
    { id: projId, kind: 'project', label: '春季宽带扩容专项' },
    { id: personId, kind: 'person', label: '林知微' },
    { id: topicId, kind: 'topic', label: 'sample-march-2026' },
    { id: secondDocId, kind: 'document', label: '风险核对清单.md' },
  ];
  const allEdges = [
    { from: docId, to: projId },
    { from: projId, to: topicId },
    { from: projId, to: secondDocId },
    { from: projId, to: personId },
  ];

  // 1) Ego expansion works identically for source:... document nodes as for project/person nodes
  const docHop1 = graphCoreHubMod.expandEgoNeighborhood(allNodes, allEdges, [docId], 1);
  assert.ok(docHop1.nodeIds.has(docId), 'Document seed must stay focal');
  assert.ok(docHop1.nodeIds.has(projId), 'Document 1-hop must include linked project');
  assert.equal(docHop1.nodes.length, 2);

  const docHop2 = graphCoreHubMod.expandEgoNeighborhood(allNodes, allEdges, [docId], 2);
  assert.ok(docHop2.nodeIds.has(topicId), 'Document 2-hop must reach sibling topic');
  assert.ok(docHop2.nodeIds.has(secondDocId), 'Document 2-hop must reach sibling document');
  assert.ok(docHop2.nodeIds.has(personId), 'Document 2-hop must reach linked person');
  assert.equal(docHop2.nodes.length, 5);

  const projHop1 = graphCoreHubMod.expandEgoNeighborhood(allNodes, allEdges, [projId], 1);
  assert.equal(projHop1.nodes.length, 5);
  const personHop1 = graphCoreHubMod.expandEgoNeighborhood(allNodes, allEdges, [personId], 1);
  assert.ok(personHop1.nodeIds.has(personId) && personHop1.nodeIds.has(projId));

  // 2) Exact root-cause guard: clicking a right-edge document node (x=1093..1226 in 1360px window) when drawer is closed
  //    is detected inside drawer overlap zone so Click 1 defers drawer mounting and never swallows Click 2!
  assert.equal(
    graphCoreHubMod.isClickInsideDrawerOverlapZone({
      clientX: 1159,
      nodeRight: 1226,
      viewportRight: 1360,
      windowWidth: 1360,
      drawerOpen: false,
    }),
    true,
    'Document node at x=1093..1226 must defer drawer open so Click 2 reaches the node',
  );
  // Center/left node (e.g., 林知微 at x=370..500) opens drawer immediately without defer
  assert.equal(
    graphCoreHubMod.isClickInsideDrawerOverlapZone({
      clientX: 435,
      nodeRight: 500,
      viewportRight: 1360,
      windowWidth: 1360,
      drawerOpen: false,
    }),
    false,
    'Left/center node outside drawer zone should open drawer immediately',
  );
  // If drawer is already open, visible nodes are guaranteed uncovered
  assert.equal(
    graphCoreHubMod.isClickInsideDrawerOverlapZone({
      clientX: 1159,
      nodeRight: 1226,
      viewportRight: 1360,
      windowWidth: 1360,
      drawerOpen: true,
    }),
    false,
  );

  // 3) Slow human double-click fallback (e.g. 340ms at same coordinates) is still recognized as double-click
  assert.equal(
    graphCoreHubMod.isSecondClickOfDoubleClick(
      { nodeId: docId, clientX: 1159, clientY: 604, at: 1000 },
      { clientX: 1161, clientY: 603, at: 1340 },
    ),
    true,
  );
  // Distant click or slow click (> 480ms) is NOT misclassified as double-click
  assert.equal(
    graphCoreHubMod.isSecondClickOfDoubleClick(
      { nodeId: docId, clientX: 1159, clientY: 604, at: 1000 },
      { clientX: 1159, clientY: 604, at: 1600 },
    ),
    false,
  );
  assert.equal(
    graphCoreHubMod.isSecondClickOfDoubleClick(
      { nodeId: docId, clientX: 1159, clientY: 604, at: 1000 },
      { clientX: 1210, clientY: 604, at: 1150 },
    ),
    false,
  );

  // 4) GraphSurface & MemoryGraphPane wire the guard cleanly
  const surfaceSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');
  const paneSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(surfaceSrc.includes('isClickInsideDrawerOverlapZone'));
  assert.ok(surfaceSrc.includes('GRAPH_DRAWER_DBLCLICK_DEFER_MS'));
  assert.ok(paneSrc.includes('isSecondClickOfDoubleClick'));
});

// ---------------------------------------------------------------------------
// R54B [P2-1]: Calm Neutral/Warm-Amber .turn-feedback[data-failure="true"] (Zero Crimson Red)
// ---------------------------------------------------------------------------
test('R54B [P2-1]: .turn-feedback[data-failure="true"] uses calm neutral/warm-amber styling with zero danger red-on-pink', () => {
  const chatCss = fs.readFileSync(path.join(root, 'src/features/chat/chat.css'), 'utf8');
  const flagshipCss = fs.readFileSync(path.join(root, 'src/features/chat/chat-flagship.css'), 'utf8');

  const extractFailureRule = (css, marker) => {
    const start = css.indexOf(marker);
    assert.ok(start >= 0, `Expected ${marker}`);
    const end = css.indexOf('}', start);
    return css.slice(start, end + 1);
  };

  const baseRule = extractFailureRule(chatCss, '.turn-feedback[data-failure=true]');
  assert.ok(!baseRule.includes('var(--danger)'), 'chat.css must not use var(--danger) on .turn-feedback[data-failure]');
  assert.ok(!baseRule.includes('var(--danger-surface)'), 'chat.css must not use var(--danger-surface) on .turn-feedback[data-failure]');
  assert.ok(baseRule.includes('var(--warning)'), 'chat.css must use calm warm-amber border accent');
  assert.ok(baseRule.includes('color: var(--ink)'), 'chat.css must use calm var(--ink) text');

  const flagshipRule = extractFailureRule(flagshipCss, '.turn-feedback[data-failure="true"]');
  assert.ok(!flagshipRule.includes('var(--danger)'), 'chat-flagship.css must not use var(--danger)');
  assert.ok(!flagshipRule.includes('var(--danger-surface)'), 'chat-flagship.css must not use var(--danger-surface)');
  assert.ok(flagshipRule.includes('var(--warning)'), 'chat-flagship.css must use calm warm-amber border accent');
  assert.ok(flagshipRule.includes('color: var(--ink)'), 'chat-flagship.css must use calm var(--ink) text');
});

// ---------------------------------------------------------------------------
// R54B [P2-2]: Retrying Restored Failed Session Preserves Original session.id (Zero Duplicates)
// ---------------------------------------------------------------------------
test('R54B [P2-2]: Retrying a restored historical failed session adopts original session.id and preserves metadata/prior turns in-place', () => {
  const originalSession = {
    id: 'sess-risk-orig-001',
    title: '请帮我总结本季度风险点',
    backend: 'builtin_pi',
    model: 'local-offline-test',
    updated_at_ms: 1_766_360_000_000,
    pinned: true,
    custom_title: true,
    source: null,
    turns: [
      {
        id: 'turn-prev-ok',
        question: '先列出本季度重点项目',
        answer: '本季度重点项目包括星桥迁移方案与宽带扩容专项。',
        citations: [],
        state: 'completed',
        tool_steps: [],
        workspace_view: null,
        model: 'local-offline-test',
        created_at_ms: 1_766_359_900_000,
      },
      {
        id: 'turn-failed-risk',
        question: '请帮我总结本季度风险点',
        answer: '无法连接到模型端点或响应中途断开',
        citations: [],
        state: 'failed',
        tool_steps: [],
        workspace_view: null,
        model: 'local-offline-test',
        created_at_ms: 1_766_360_000_000,
      },
    ],
  };

  // 1) Preparing archive retry adopts exact original session ID and preserves prior turn(s) while dropping failed turn to replace in-place
  const plan = builtinChatHelpersMod.prepareBuiltinArchiveRetry(originalSession, 'turn-failed-risk');
  assert.equal(plan.adoptedSessionId, 'sess-risk-orig-001');
  assert.equal(plan.prefixTurns.length, 1);
  assert.equal(plan.prefixTurns[0].id, 'turn-prev-ok');

  // 2) Even when backend open_builtin_session assigns a brand-new live session ID, persisted ID stays originalSession.id!
  const persistedId = builtinChatHelpersMod.resolveBuiltinPersistedSessionId(
    plan.adoptedSessionId,
    'fresh-backend-builtin-uuid-999',
    'fresh-local-uuid-888',
  );
  assert.equal(persistedId, 'sess-risk-orig-001', 'Persisted session ID must NEVER switch to fresh backend UUID on archive retry');

  // 3) Merging preserved prefix turns + newly retried turn yields clean in-place replacement (no duplicate failed turn)
  const retriedBuiltinSaved = builtinChatHelpersMod.buildBuiltinSavedTurns(
    [
      {
        id: 'turn-retried-new',
        question: '请帮我总结本季度风险点',
        state: 'completed',
        answer: '本季度主要风险点为割接窗口紧张与跨部门依赖排期。',
        citations: [],
        steps: [],
      },
    ],
    { 'turn-retried-new': 1_766_360_100_000 },
    'local-offline-test',
  );
  const mergedTurns = builtinChatHelpersMod.mergeBuiltinSessionTurns(plan.prefixTurns, retriedBuiltinSaved, []);
  assert.equal(mergedTurns.length, 2);
  assert.equal(mergedTurns[0].id, 'turn-prev-ok');
  assert.equal(mergedTurns[1].id, 'turn-retried-new');
  assert.equal(mergedTurns[1].state, 'completed');

  // 4) Preserving session metadata keeps original id, pinned, and custom_title — updating in-place with ZERO duplicate entries
  const saved = chatStorageMod.preserveSessionMeta(
    plan.preservedArchive,
    persistedId,
    '请帮我总结本季度风险点',
    'builtin_pi',
    'local-offline-test',
    mergedTurns,
  );
  assert.equal(saved.id, originalSession.id);
  assert.equal(saved.pinned, true);
  assert.equal(saved.custom_title, true);
  assert.equal(saved.title, originalSession.title);

  // Simulate session list upsert by ID -> count remains 1 (ZERO duplicate rows in 历史对话!)
  const historyList = [originalSession];
  const upserted = [saved, ...historyList.filter(s => s.id !== saved.id)];
  assert.equal(upserted.length, 1, 'History list must contain exactly 1 session after archive retry');
  assert.equal(upserted[0].id, originalSession.id);

  // 5) Single-turn failed session retry also adopts exact ID and replaces turn cleanly
  const singleFailed = { ...originalSession, id: 'sess-single-fail', turns: [originalSession.turns[1]] };
  const singlePlan = builtinChatHelpersMod.prepareBuiltinArchiveRetry(singleFailed, 'turn-failed-risk');
  assert.equal(singlePlan.adoptedSessionId, 'sess-single-fail');
  assert.equal(singlePlan.prefixTurns.length, 0);

  // 6) Wiring verification in BuiltinChatPane & ChatPane
  const builtinSrc = fs.readFileSync(path.join(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  const chatSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  assert.ok(builtinSrc.includes('prepareBuiltinArchiveRetry'));
  assert.ok(builtinSrc.includes('resolveBuiltinPersistedSessionId'));
  assert.ok(builtinSrc.includes('adoptedSessionId'));
  assert.ok(chatSrc.includes('setSessionId(session.id)'));
  assert.ok(chatSrc.includes('restoredSessionMetaRef'));
});

// ---------------------------------------------------------------------------
// R54B [P3-1]: Remove Duplicate Project Name Subtitle on Folder-Imported Project Nodes
// ---------------------------------------------------------------------------
test('R54B [P3-1]: Project nodes never duplicate their own title as subtitle in projectLabelByNode or GraphSurface', () => {
  const projId = 'kb-folder-proj:35e678ba54764dae';
  const docId = 'source:doc-1';
  const topicId = 'topic:sample-march-2026';

  const kbNodes = [
    { id: projId, kind: 'project', label: '春季宽带扩容专项', project_id: projId },
    { id: docId, kind: 'document', label: '实施方案.md', project_id: projId },
    { id: topicId, kind: 'topic', label: 'sample-march-2026', project_id: projId },
  ];
  const kbEdges = [
    { from: docId, to: projId },
    { from: topicId, to: projId },
  ];

  const labelMap = graphCoreHubMod.buildProjectLabelByNode(kbNodes, kbEdges);
  assert.equal(labelMap.has(projId), false, 'Project node itself must NOT be mapped into projectLabelByNode');
  assert.equal(labelMap.get(docId), '春季宽带扩容专项', 'Child document keeps parent project subtitle');
  assert.equal(labelMap.get(topicId), '春季宽带扩容专项', 'Child topic keeps parent project subtitle');

  // Even if a caller defensively passes a projectLabels map containing the project's own title, GraphSurface suppresses duplicate subtitle!
  const dirtyProjectLabels = new Map([
    [projId, '春季宽带扩容专项'],
    [docId, '春季宽带扩容专项'],
  ]);
  const graphNodes = [
    { id: projId, kind: 'project', label: '春季宽带扩容专项', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: docId, kind: 'document', label: '实施方案.md', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
  ];
  const layout = {
    positions: new Map([
      [projId, { x: 200, y: 200 }],
      [docId, { x: 420, y: 200 }],
    ]),
    sizes: new Map([
      [projId, { width: 178, height: 78 }],
      [docId, { width: 166, height: 74 }],
    ]),
    width: 900,
    height: 600,
  };
  const colors = appearanceMod.appearanceTokens(appearanceMod.defaultAppearance);

  const canvasHtml = renderToStaticMarkup(
    createElement(graphSurfaceMod.GraphSurface, {
      nodes: graphNodes,
      edges: [],
      layout,
      layoutMode: 'focus',
      center: projId,
      selected: null,
      list: false,
      colors,
      camera: { current: null },
      zoom: 1,
      onZoom: () => {},
      onSelect: () => {},
      onCanvasError: () => {},
      projectLabels: dirtyProjectLabels,
    }),
  );

  // Extract the project button markup and verify its title appears ONLY ONCE in visible text (never duplicated in <time>)
  const projBtnMatch = canvasHtml.match(new RegExp(`<button[^>]*data-node-id="${projId}"[^>]*>[\\s\\S]*?<\\/button>`));
  assert.ok(projBtnMatch, 'Project node button must render');
  const projBtnHtml = projBtnMatch[0];
  assert.ok(!projBtnHtml.includes('<time'), `Project node must NOT render duplicate <time> subtitle: ${projBtnHtml}`);
  assert.ok(projBtnHtml.includes('>春季宽带扩容专项</strong>'));

  // Child document node still renders its parent project subtitle normally
  const docBtnMatch = canvasHtml.match(new RegExp(`<button[^>]*data-node-id="${docId}"[^>]*>[\\s\\S]*?<\\/button>`));
  assert.ok(docBtnMatch, 'Document node button must render');
  assert.ok(docBtnMatch[0].includes('<time title="春季宽带扩容专项">春季宽带扩容专项</time>'));
});
