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
  const out = path.join(cacheDir, `mw-r83-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const offlineFallbackMod = await loadTs('src/features/chat/offlineMemoryFallback.ts');
const appControlCardMod = await loadTs('src/features/chat/AppControlCard.tsx');
const appControlExecMod = await loadTs('src/features/chat/appControlExec.ts');
const dynamicStartersMod = await loadTs('src/features/chat/chatDynamicStarters.ts');
const welcomeHeroMod = await loadTs('src/features/chat/ChatWelcomeHero.tsx');
const streamPrimitivesMod = await loadTs('src/features/chat/ChatStreamPrimitives.tsx');
const dailyPulseHelpersMod = await loadTs('src/features/timeline/dailyPulseHelpers.ts');
const dailyPulseStripMod = await loadTs('src/features/timeline/DailyPulseStrip.tsx');
const graphEdgeCaseMod = await loadTs('src/features/graph/graphEdgeCaseHelpers.ts');
const appearanceMod = await loadTs('src/features/appearance/appearance.ts');

function makeHost() {
  return {
    appearance: appearanceMod.defaultAppearance,
    onAppearance: () => {},
    onNavigate: () => {},
    onSettings: () => {},
    onReplayOnboarding: () => {},
    onRefreshStatus: async () => {},
    onAgentSwitched: () => {},
    onOpenTask: () => {},
    onOpenReport: () => {},
    onOpenObservation: () => {},
    onOpenObservations: () => {},
    onOpenEvent: () => {},
    onOpenGraphNode: () => {},
  };
}

// ---------------------------------------------------------------------------
// G2-C1: Zero-LLM Offline Memory Retrieval Fallback
// ---------------------------------------------------------------------------
test('G2-C1: offlineMemoryFallback classifies greetings, extracts search terms, retries on 0 hits, and caps results', async () => {
  const {
    isPureGreeting,
    shouldAttemptOfflineMemoryFallback,
    extractOfflineSearchTerms,
    runOfflineMemoryFallback,
  } = offlineFallbackMod;

  assert.equal(isPureGreeting('你好'), true);
  assert.equal(isPureGreeting('Hello!'), true);
  assert.equal(isPureGreeting('谢谢啊'), true);
  assert.equal(isPureGreeting('ok'), true);
  assert.equal(isPureGreeting(''), true);
  assert.equal(isPureGreeting('陈星河负责什么'), false);
  assert.equal(isPureGreeting('Q4进展有哪些'), false);

  assert.equal(shouldAttemptOfflineMemoryFallback('陈星河负责什么', false), false);
  assert.equal(shouldAttemptOfflineMemoryFallback('问', true), false);
  assert.equal(shouldAttemptOfflineMemoryFallback('你好！', true), false);
  assert.equal(shouldAttemptOfflineMemoryFallback('陈星河负责什么', true), true);

  const terms = extractOfflineSearchTerms('请问陈星河关于 MemoWeave Q4 负责什么？');
  assert.ok(terms.includes('陈星河'), terms.join(','));
  assert.ok(terms.includes('MemoWeave'), terms.join(','));
  assert.ok(terms.includes('Q4'), terms.join(','));
  assert.ok(!terms.some(t => t.includes('负责什么') || t.includes('请问')), terms.join(','));

  // [M3]: preserve words containing 了/的/在 (了解/目的/在线) and extract keyword from 林知微在负责什么？
  assert.deepEqual(extractOfflineSearchTerms('林知微在负责什么？'), ['林知微']);
  const preservedTerms = extractOfflineSearchTerms('了解项目目的与在线状态');
  assert.ok(
    preservedTerms.some(t => t.includes('了解项目目的与在线状态') || (t.includes('了解') && t.includes('目的') && t.includes('在线'))),
    `Expected 了解/目的/在线 to be preserved without single-char particle corruption: ${preservedTerms.join(',')}`,
  );

  // Direct hit case: verifies caps, archived/synthetic node exclusion, and alias matching
  const manyEvidence = Array.from({ length: 7 }, (_, i) => ({
    source: { stream_id: 's', sequence: i + 1 },
    source_label: `文档-${i + 1}`,
    exact_text: `证据文本 ${i + 1}`,
    event_id: i % 2 === 0 ? `ev-${i + 1}` : null,
    occurred_at: null,
  }));
  const manyEvents = Array.from({ length: 6 }, (_, i) => ({
    id: `ev-${i + 1}`,
    title: `事件-${i + 1}`,
    detail: '详情',
    occurred_at: { utc: '2026-12-27T09:00:00Z' },
    source_label: '手记',
  }));
  const manyTasks = Array.from({ length: 5 }, (_, i) => ({
    id: `task-${i + 1}`,
    title: `待办-${i + 1}`,
    due_original: '2026-12-28',
    state: 'open',
  }));

  const payload = await runOfflineMemoryFallback('请问织记项目进展如何？', {
    unconfiguredReason: '尚未配置内置对话模型',
    requestFn: async () => ({
      kind: 'quick_search_results',
      results: {
        query: '请问织记项目进展如何？',
        semantic_used: false,
        semantic_available: false,
        elapsed_ms: 12,
        evidence: manyEvidence,
        events: manyEvents,
        tasks: manyTasks,
        facts: [],
        entities: [],
      },
    }),
    listGraphFn: async () => ({
      nodes: [
        { id: 'proj-1', kind: 'project', label: '织记', summary: '', aliases: ['MemoWeave'], tags: [], archived: false, verified: true, evidence_count: 5, matched: false },
        { id: 'proj-arch', kind: 'project', label: '织记旧版', summary: '', aliases: [], tags: [], archived: true, verified: true, evidence_count: 9, matched: false },
        { id: 'syn-1', kind: 'person', label: 'entity:织记', summary: '', aliases: [], tags: [], archived: false, verified: false, evidence_count: 9, matched: false },
        { id: 'doc-1', kind: 'document', label: '项目周报', summary: '', aliases: ['织记项目进展'], tags: [], archived: false, verified: true, evidence_count: 2, matched: false },
      ],
      edges: [],
      matched_ids: [],
      total_active_nodes: 3,
      total_archived_nodes: 1,
      duplicate_groups_count: 0,
    }),
  });
  assert.ok(payload, 'Expected non-null offline fallback payload');
  assert.equal(payload.card, 'offline_memory_fallback');
  assert.equal(payload.results.evidence.length, 5);
  assert.equal(payload.results.events.length, 4);
  assert.equal(payload.results.tasks.length, 3);
  assert.ok(payload.graphNodes.some(n => n.id === 'proj-1'));
  assert.ok(payload.graphNodes.some(n => n.id === 'doc-1'));
  assert.ok(!payload.graphNodes.some(n => n.id === 'proj-arch' || n.id === 'syn-1'));

  // Retry on 0 initial quick_search hits using matched graph node label
  const queriesSeen = [];
  const retryPayload = await runOfflineMemoryFallback('星河近期做了什么项目？', {
    requestFn: async req => {
      queriesSeen.push(req.query);
      if (queriesSeen.length === 1) {
        return {
          kind: 'quick_search_results',
          results: { query: req.query, semantic_used: false, semantic_available: false, elapsed_ms: 5, evidence: [], events: [], tasks: [], facts: [], entities: [] },
        };
      }
      return {
        kind: 'quick_search_results',
        results: {
          query: req.query,
          semantic_used: false,
          semantic_available: false,
          elapsed_ms: 7,
          evidence: [{ source: { stream_id: 's', sequence: 1 }, source_label: '会议纪要', exact_text: '陈星河负责客户端优化', event_id: 'ev-9', occurred_at: null }],
          events: [],
          tasks: [],
          facts: [],
          entities: [],
        },
      };
    },
    listGraphFn: async () => ({
      nodes: [
        { id: 'person-1', kind: 'person', label: '陈星河', summary: '', aliases: ['星河'], tags: [], archived: false, verified: true, evidence_count: 4, matched: false },
      ],
      edges: [],
      matched_ids: [],
      total_active_nodes: 1,
      total_archived_nodes: 0,
      duplicate_groups_count: 0,
    }),
  });
  assert.equal(queriesSeen.length, 2);
  assert.equal(queriesSeen[1], '陈星河');
  assert.equal(retryPayload?.results.evidence.length, 1);

  // Zero hits across everything returns null
  const emptyPayload = await runOfflineMemoryFallback('完全不存在的话题XYZ', {
    requestFn: async req => ({
      kind: 'quick_search_results',
      results: { query: req.query, semantic_used: false, semantic_available: false, elapsed_ms: 3, evidence: [], events: [], tasks: [], facts: [], entities: [] },
    }),
    listGraphFn: async () => ({
      nodes: [],
      edges: [],
      matched_ids: [],
      total_active_nodes: 0,
      total_archived_nodes: 0,
      duplicate_groups_count: 0,
    }),
  });
  assert.equal(emptyPayload, null);
});

test('G2-C1: AppControlCard renders offline_memory_fallback cleanly with safe null event_id evidence & jump CTAs', () => {
  const { AppControlCard } = appControlCardMod;
  const { cardSummaryText } = appControlExecMod;

  const cardData = {
    card: 'offline_memory_fallback',
    title: '本机记忆检索线索',
    query: '陈星河',
    unconfiguredReason: '尚未配置内置对话模型',
    graphNodes: [
      { id: 'p-1', label: '陈星河', kind: 'person', time_label: '2026-12-27' },
      { id: 'f-1', label: 'corpus', kind: 'watched_folder', time_label: null },
    ],
    results: {
      query: '陈星河',
      semantic_used: false,
      semantic_available: false,
      elapsed_ms: 9,
      evidence: [
        { source: { stream_id: 's1', sequence: 1 }, source_label: '周会录音', exact_text: '与时间线关联的证据', event_id: 'ev-1', occurred_at: null },
        { source: { stream_id: 's2', sequence: 2 }, source_label: '导入文档.md', exact_text: '无时间线关联的文档片段', event_id: null, occurred_at: null },
      ],
      events: [{ id: 'ev-2', title: '产品对齐会', detail: '确认 R2 排期', occurred_at: { utc: '2026-12-27T10:00:00Z' }, source_label: '手记' }],
      tasks: [{ id: 'tk-1', title: '补充测试报告', due_original: '2026-12-28', state: 'open' }],
      facts: [],
      entities: [],
    },
  };

  assert.equal(cardSummaryText(cardData), '本机记忆检索线索「陈星河」：命中 6 条记忆线索');

  const html = renderToStaticMarkup(
    createElement(AppControlCard, {
      card: cardData,
      host: makeHost(),
    }),
  );
  assert.ok(html.includes('data-testid="offline-memory-fallback-card"'), html);
  assert.ok(html.includes('data-tone="warn"'), html);
  assert.ok(html.includes('监控目录'), html);
  assert.ok(html.includes('当前未连接大模型，以下为本机工作记忆的零幻觉关键词检索线索'), html);
  assert.ok(html.includes('在图谱中查看'), html);
  assert.ok(html.includes('前往配置模型'), html);
  assert.ok(html.includes('与时间线关联的证据'), html);
  assert.ok(html.includes('无时间线关联的文档片段'), html);
  // 1 event + 1 task + 1 non-null evidence = exactly 3 '在时间线中查看' buttons (null event_id evidence must NOT emit a broken jump button)
  const timelineJumpCount = html.match(/在时间线中查看/g)?.length ?? 0;
  assert.equal(timelineJumpCount, 3, `Expected 3 timeline jump buttons, got ${timelineJumpCount}`);

  const appCardSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/AppControlCard.tsx'), 'utf8');
  assert.ok(appCardSrc.includes('Boolean(ev.event_id)'), '[M2]: AppControlCard must guard evidence jump CTA with Boolean(ev.event_id)');

  const convSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ConversationPane.tsx'), 'utf8');
  assert.ok(convSrc.includes('onOpenEvent: props.onOpenEvent'));
  assert.ok(convSrc.includes('onOpenGraphNode: props.onOpenGraphNode'));

  const builtinSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.ok(builtinSrc.includes('shouldAttemptOfflineMemoryFallback(question, memoryReady)'));
  assert.ok(builtinSrc.includes('runOfflineMemoryFallback(question'));
  assert.ok(builtinSrc.includes('offlineFallbackInFlightRef'), '[M1]: BuiltinChatPane must guard concurrent fallback via offlineFallbackInFlightRef');

  const chatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  assert.ok(chatSrc.includes('shouldAttemptOfflineMemoryFallback(question, memoryReady)'));
  assert.ok(chatSrc.includes('runOfflineMemoryFallback(question'));
  assert.ok(chatSrc.includes('offlineFallbackInFlightRef'), '[M1]: ChatPane must guard concurrent fallback via offlineFallbackInFlightRef');
});

// ---------------------------------------------------------------------------
// G2-C2: Dynamic Context-Aware Starters
// ---------------------------------------------------------------------------
test('G2-C2: buildDynamicChatStarters builds contextual starters, filters sentinel ungrouped labels, falls back to [], and ChatStarterGrid caps cards <= 4', () => {
  const { buildDynamicChatStarters, isMeaningfulProjectLabel } = dynamicStartersMod;
  const { ChatStarterGrid } = welcomeHeroMod;
  const { ChatEmptyStage } = streamPrimitivesMod;

  assert.equal(isMeaningfulProjectLabel('未归属项目'), false);
  assert.equal(isMeaningfulProjectLabel('未分类'), false);
  assert.equal(isMeaningfulProjectLabel('entity:abc'), false);
  assert.equal(isMeaningfulProjectLabel('织记桌面端'), true);

  assert.deepEqual(
    buildDynamicChatStarters({ digest: null, openCommitments: null, topProjectLabel: null }),
    [],
  );

  // Sentinel '未归属项目' alone must not emit an awkward '回顾「未归属项目」脉络' card
  const ungroupedOnly = buildDynamicChatStarters({
    digest: {
      date_from: '2026-12-21',
      date_to: '2026-12-27',
      stats: { timeline_count: 5, open_commitment_count: 2, voice_bookmark_count: 0, by_entry_type: {} },
      timeline_entries: [],
      open_commitments: [],
      voice_bookmarks: [],
      active_nodes: [],
      project_rollups: [
        { project_id: null, project_title: '未归属项目', timeline_count: 5, open_commitment_count: 2, overdue_commitment_count: 1, voice_bookmark_count: 0, recent_titles: [] },
      ],
    },
    openCommitments: { total_matched: 2, overdue_count: 1, commitments: [] },
    topProjectLabel: '未归属项目',
  });
  assert.ok(!ungroupedOnly.some(s => s.kind === 'project'), JSON.stringify(ungroupedOnly));
  assert.equal(ungroupedOnly.length, 2);

  // When '未归属项目' precedes a genuine project rollup, pick the genuine project
  const skipsSentinelToReal = buildDynamicChatStarters({
    digest: {
      date_from: '2026-12-21',
      date_to: '2026-12-27',
      stats: { timeline_count: 7, open_commitment_count: 1, voice_bookmark_count: 0, by_entry_type: {} },
      timeline_entries: [],
      open_commitments: [],
      voice_bookmarks: [],
      active_nodes: [],
      project_rollups: [
        { project_id: null, project_title: '未归属项目', timeline_count: 4, open_commitment_count: 1, overdue_commitment_count: 0, voice_bookmark_count: 0, recent_titles: [] },
        { project_id: 'p2', project_title: '冬季安全审计', timeline_count: 3, open_commitment_count: 0, overdue_commitment_count: 0, voice_bookmark_count: 0, recent_titles: [] },
      ],
    },
    openCommitments: null,
    topProjectLabel: null,
  });
  assert.equal(skipsSentinelToReal.find(s => s.kind === 'project')?.title, '回顾「冬季安全审计」脉络');

  const starters = buildDynamicChatStarters({
    digest: {
      date_from: '2026-12-21',
      date_to: '2026-12-27',
      stats: { timeline_count: 14, open_commitment_count: 3, voice_bookmark_count: 1, by_entry_type: {} },
      timeline_entries: [],
      open_commitments: [],
      voice_bookmarks: [],
      active_nodes: [],
      project_rollups: [{ project_id: 'p1', project_title: '织记桌面端', timeline_count: 8, open_commitment_count: 2, overdue_commitment_count: 1, voice_bookmark_count: 0, recent_titles: [] }],
    },
    openCommitments: {
      total_matched: 3,
      overdue_count: 1,
      commitments: [],
    },
    topProjectLabel: '织记桌面端',
  });
  assert.equal(starters.length, 3);
  assert.equal(starters[0].id, 'dynamic-todos');
  assert.ok(starters[0].title.includes('3 项待跟进'));
  assert.ok(starters[0].desc.includes('1 项已过原定节点'));
  assert.equal(starters[1].id, 'dynamic-project');
  assert.ok(starters[1].title.includes('织记桌面端'));
  assert.equal(starters[2].id, 'dynamic-digest');

  const html = renderToStaticMarkup(
    createElement(ChatEmptyStage, {
      title: '织记工作台',
      subtitle: '本地隐私优先',
      disabled: false,
      dynamicStarters: starters,
      onPickPrompt: () => {},
      onStartFolderImport: () => {},
      composer: createElement('div', null, 'composer'),
    }),
  );
  assert.ok(html.includes('data-testid="welcome-import-folder-btn"'), html);
  assert.ok(html.includes('data-testid="welcome-dynamic-starter-dynamic-todos"'), html);
  assert.ok(html.includes('data-testid="welcome-dynamic-starter-dynamic-project"'), html);
  const buttonCount = html.match(/<button\b/g)?.length ?? 0;
  assert.ok(buttonCount <= 4, `Expected <= 4 starter cards in ChatStarterGrid, got ${buttonCount}`);

  // Empty dynamicStarters gracefully shows static starters + import button (<= 4)
  const fallbackHtml = renderToStaticMarkup(
    createElement(ChatStarterGrid, {
      disabled: false,
      dynamicStarters: [],
      onPickPrompt: () => {},
      onStartFolderImport: () => {},
    }),
  );
  assert.ok(fallbackHtml.includes('data-testid="welcome-import-folder-btn"'), fallbackHtml);
  assert.ok(fallbackHtml.includes('今天有哪些待办'), fallbackHtml);
  assert.equal(fallbackHtml.match(/<button\b/g)?.length ?? 0, 4);
});

// ---------------------------------------------------------------------------
// G2-T1 & G2-T2: Cross-Day Interactive Commitments + One-Click Chat Summary Loop
// ---------------------------------------------------------------------------
test('G2-T1 & G2-T2: DailyPulseStrip renders cross-day popover, fallback when omitted, and 1d/7d Chat summary CTA', () => {
  const { buildTimelineChatSummaryPrompt } = dailyPulseHelpersMod;
  const { DailyPulseStrip } = dailyPulseStripMod;

  const basePulse = {
    shouldShow: true,
    heading: '今日脉络与待办',
    totalMoments: 5,
    modalities: [{ kind: 'note', label: '手记', count: 3, sourceFilter: 'manual' }],
    openTodos: [
      {
        id: 't-1',
        entry_type: 'todo',
        source_type: 'manual',
        title: '整理上线清单',
        body: '',
        occurred_date: '2026-12-27',
        occurred_time: '10:00',
        tags: [],
        project_id: null,
        project_label: null,
        person_ids: [],
        person_labels: [],
        todo_status: 'open',
        archived: false,
        archived_at: null,
        archive_bucket: null,
        archive_reason: null,
        source_ref: null,
        source_label: '手记',
        editable: true,
        deletable: true,
      },
    ],
    openTodoCount: 1,
    doneTodoCount: 0,
    allTodosCleared: false,
    entityChips: [{ id: 'proj-1', label: '织记', kind: 'project', count: 4 }],
    globalOpenCommitmentCount: 3,
    overdueCommitmentCount: 1,
    voiceBookmarkCount: 1,
    pulseWindow: '1d',
  };

  const dailyPrompt = buildTimelineChatSummaryPrompt(basePulse, { date: '2026-12-27' });
  assert.ok(dailyPrompt.includes('2026-12-27'), dailyPrompt);
  assert.ok(dailyPrompt.includes('整理上线清单'), dailyPrompt);
  assert.ok(dailyPrompt.includes('跨日待跟进：共 3 项（含 1 项已过原定节点）'), dailyPrompt);

  const weeklyPulse = {
    ...basePulse,
    heading: '近7天脉络与周报',
    pulseWindow: '7d',
    dateRangeLabel: '2026-12-21 ~ 2026-12-27',
    projectRollups: [
      {
        projectId: null,
        projectTitle: '未归属项目',
        timelineCount: 3,
        openCommitmentCount: 1,
        overdueCommitmentCount: 0,
        voiceBookmarkCount: 0,
        recentTitles: [],
      },
      {
        projectId: 'proj-1',
        projectTitle: '织记',
        timelineCount: 8,
        openCommitmentCount: 2,
        overdueCommitmentCount: 1,
        voiceBookmarkCount: 1,
        recentTitles: ['完成 R1 修复'],
      },
    ],
  };
  const weeklyPrompt = buildTimelineChatSummaryPrompt(weeklyPulse, {
    date: '2026-12-27',
    weeklyDigest: {
      date_from: '2026-12-21',
      date_to: '2026-12-27',
      stats: { timeline_count: 8, open_commitment_count: 2, voice_bookmark_count: 1, by_entry_type: {} },
      timeline_entries: [],
      open_commitments: [
        { id: 'c-1', title: '跨日承诺A', source: 'timeline_todo', occurred_date: '2026-12-25', work_date: '2026-12-25', overdue: true, read_only: false },
      ],
      voice_bookmarks: [],
      active_nodes: [],
      project_rollups: [],
    },
  });
  assert.ok(weeklyPrompt.includes('近 7 天（2026-12-21 ~ 2026-12-27）'), weeklyPrompt);
  assert.ok(weeklyPrompt.includes('重点项目：织记（8 条记录，2 项待跟进）'), weeklyPrompt);
  assert.ok(!weeklyPrompt.includes('未归属项目'), weeklyPrompt);
  assert.ok(weeklyPrompt.includes('跨日承诺A（已过原定节点）'), weeklyPrompt);

  // SSR with globalCommitments uses UiPopover trigger + 1d summary CTA
  const withCommitmentsHtml = renderToStaticMarkup(
    createElement(DailyPulseStrip, {
      pulse: basePulse,
      date: '2026-12-27',
      collapsed: false,
      todoFocusOnly: false,
      modalityFocus: null,
      busy: false,
      globalCommitments: {
        total_matched: 3,
        overdue_count: 1,
        commitments: [
          { id: 'c-1', title: '时间线待办', source: 'timeline_todo', occurred_date: null, work_date: null, todo_status: 'open', overdue: true, read_only: false },
          { id: 'c-2', title: '任务队列事项', source: 'work_task', occurred_date: '2026-12-26', work_date: '2026-12-26', todo_status: 'open', overdue: false, read_only: true },
        ],
      },
      onToggleCollapse: () => {},
      onToggleTodoFocus: () => {},
      onOpenAllDateTodos: () => {},
      onJumpToCommitment: () => {},
      onToggleCommitmentItem: () => {},
      onAskInChat: () => {},
      onSelectModalityFocus: () => {},
      onToggleTodo: () => {},
      onSelectEntry: () => {},
      onOpenGraphNode: () => {},
    }),
  );
  assert.ok(withCommitmentsHtml.includes('data-testid="daily-pulse-global-commitments-btn"'), withCommitmentsHtml);
  assert.ok(withCommitmentsHtml.includes('aria-expanded="false"'), withCommitmentsHtml);
  assert.ok(withCommitmentsHtml.includes('data-testid="daily-pulse-summarize-chat-btn"'), withCommitmentsHtml);
  assert.ok(withCommitmentsHtml.includes('在对话中总结今日'), withCommitmentsHtml);

  // SSR in 7d mode without globalCommitments falls back to plain button & shows 在对话中总结本周
  const weeklyOmittedHtml = renderToStaticMarkup(
    createElement(DailyPulseStrip, {
      pulse: weeklyPulse,
      date: '2026-12-27',
      pulseWindow: '7d',
      collapsed: false,
      todoFocusOnly: false,
      modalityFocus: null,
      busy: false,
      onToggleCollapse: () => {},
      onToggleTodoFocus: () => {},
      onOpenAllDateTodos: () => {},
      onAskInChat: () => {},
      onSelectModalityFocus: () => {},
      onToggleTodo: () => {},
      onSelectEntry: () => {},
      onOpenGraphNode: () => {},
    }),
  );
  assert.ok(weeklyOmittedHtml.includes('data-testid="daily-pulse-global-commitments-btn"'), weeklyOmittedHtml);
  assert.ok(!weeklyOmittedHtml.includes('aria-expanded="false"'), 'Omitted globalCommitments should fall back to direct button without popover');
  assert.ok(weeklyOmittedHtml.includes('在对话中总结本周'), weeklyOmittedHtml);

  // Source guards for timeline_todo vs work_task/read_only and nullable occurred_date + main.tsx wiring
  const stripSrc = fs.readFileSync(path.resolve(root, 'src/features/timeline/DailyPulseStrip.tsx'), 'utf8');
  assert.ok(stripSrc.includes("const isEditableTodo = item.source === 'timeline_todo' && !item.read_only;"));
  assert.ok(stripSrc.includes("const dateLabel = jumpDate ?? '未定日期';"));
  assert.ok(stripSrc.includes("item.source === 'work_task' ? '任务队列' : '只读'"));
  assert.ok(stripSrc.includes('data-testid="crossday-expand-all-btn"'));

  const tlSrc = fs.readFileSync(path.resolve(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.ok(tlSrc.includes("item.source !== 'timeline_todo' || item.read_only"));
  assert.ok(tlSrc.includes("if (source === 'work_task')"));
  assert.ok(tlSrc.includes('const targetAllDates = normalizedDate === null;'));
  // [B1]: cross-day handleJumpToCommitment waits for reload cycle settlement before resolving pendingJumpRef
  assert.ok(tlSrc.includes('const needsReload ='));
  assert.ok(tlSrc.includes('fromSnapshot: snapshot'));
  assert.ok(tlSrc.includes('pending.sawLoading = true'));
  assert.ok(tlSrc.includes('!pending.needsReload || pending.sawLoading || snapshot !== pending.fromSnapshot'));

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('onAskInChat={prompt=>{rememberTimeline();pushCurrentToTrail();setChatDraftPrompt({nonce:Date.now(),text:prompt});setPage(\'chat\');setSettings(false)}}'));
});

// ---------------------------------------------------------------------------
// G2-G1, G2-G2 & G1-G2 Specificity: Graph Ego New Node, Resize Refit & Narrow Header
// ---------------------------------------------------------------------------
test('G2-G1, G2-G2 & G1-G2: shouldRefitOnViewportResize, Ego pinned new-node wiring, and font-scaled 1120px header specificity', () => {
  const { shouldRefitOnViewportResize } = graphEdgeCaseMod;

  // 1360x920 -> 1024x720 triggers refit when unlocked
  assert.equal(shouldRefitOnViewportResize({ w: 1360, h: 920 }, { w: 1024, h: 720 }, false), true);
  // Boundary: exactly 48px delta triggers, 47px does not
  assert.equal(shouldRefitOnViewportResize({ w: 1000, h: 700 }, { w: 952, h: 700 }, false), true);
  assert.equal(shouldRefitOnViewportResize({ w: 1000, h: 700 }, { w: 1000, h: 652 }, false), true);
  assert.equal(shouldRefitOnViewportResize({ w: 1000, h: 700 }, { w: 953, h: 747 }, false), false);
  // User zoom/pan lock suppresses auto-refit
  assert.equal(shouldRefitOnViewportResize({ w: 1360, h: 920 }, { w: 1024, h: 720 }, true), false);
  // Invalid zero dimensions return false
  assert.equal(shouldRefitOnViewportResize({ w: 0, h: 700 }, { w: 1024, h: 720 }, false), false);
  assert.equal(shouldRefitOnViewportResize({ w: 1000, h: 700 }, { w: 0, h: 720 }, false), false);

  const surfaceSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');
  assert.ok(surfaceSrc.includes('lastFittedViewportRef'));
  assert.ok(surfaceSrc.includes('userZoomPanLockedRef'));
  assert.ok(surfaceSrc.includes('shouldRefitOnViewportResize(lastFittedViewportRef.current'));
  assert.ok(surfaceSrc.includes('}, 140);'));

  const paneSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(paneSrc.includes('sessionPinnedNodeIds'));
  assert.ok(paneSrc.includes('pendingFocusNodeIdRef.current = created.id;'));
  assert.ok(paneSrc.includes("label: '返回核心枢纽'"));
  assert.ok(paneSrc.includes('sessionPinnedNodeIds.has(n.id)'));
  // [M4]: accessible aria-label on icon-only compact return pill & clearing sessionPinnedNodeIds on Ego focus jump
  assert.ok(paneSrc.includes('aria-label={returnTrailLabel}'));
  assert.match(
    paneSrc,
    /const handleExpandFromNode = useCallback[\s\S]*?setSessionPinnedNodeIds\(prev => \(prev\.size === 0 \? prev : new Set\(\)\)\);/,
    '[M4]: handleExpandFromNode must clear sessionPinnedNodeIds when switching Ego center',
  );

  const graphCss = fs.readFileSync(path.resolve(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  const idxSpec1120 = graphCss.indexOf(':root[data-font-size-px] .memory-graph .graph-heading');
  assert.ok(idxSpec1120 !== -1, 'graph-flagship.css must include :root[data-font-size-px] .memory-graph .graph-heading override at <= 1120px');
  const specBlock = graphCss.slice(idxSpec1120, idxSpec1120 + 2400);
  assert.match(specBlock, /flex-wrap:\s*nowrap;\s*height:\s*48px;/s);
  assert.match(specBlock, /\.memory-graph \.graph-heading \.nav-return-pill\s*\{[^}]*width:\s*28px;[^}]*max-width:\s*28px;/s);
  assert.match(specBlock, /:root\[data-font-size-px\] \.memory-graph \.graph-heading \.graph-seg-pill button[^{]*\{[^}]*flex-shrink:\s*0;\s*white-space:\s*nowrap;/s);
  assert.match(specBlock, /\.memory-graph \.graph-heading \.graph-search\s*\{[^}]*min-width:\s*96px;/s);
  assert.match(specBlock, /\.graph-floating-legend\s*\{[^}]*max-width:\s*calc\(100%\s*-\s*268px\);/s);
});

// ---------------------------------------------------------------------------
// R3 Polish: Default Fixed Window Size & Agent Enable Banner Non-Wrap Layout
// ---------------------------------------------------------------------------
test('R3: default window geometry is fixed (1200x760, centered, unmaximized) and agent enable banner prevents awkward text/button wrap', () => {
  const tauriConf = JSON.parse(fs.readFileSync(path.resolve(root, 'src-tauri/tauri.conf.json'), 'utf8'));
  const win = tauriConf.app?.windows?.[0];
  assert.ok(win, 'tauri.conf.json must define main window');
  assert.equal(win.width, 1200);
  assert.equal(win.height, 760);
  assert.equal(win.center, true);
  assert.equal(win.maximized, false);

  const turnSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/TurnFeedback.tsx'), 'utf8');
  assert.ok(turnSrc.includes('className="model-switcher-enable-copy"'));
  assert.ok(turnSrc.includes('className="btn-primary model-switcher-enable-btn"'));

  const chatCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  assert.match(chatCss, /\.model-switcher-popover\s*\{\s*width:\s*min\(352px,\s*calc\(100vw\s*-\s*24px\)\)\s*!important;\s*\}/);
  assert.match(chatCss, /\.model-switcher-enable-btn\s*\{[^}]*flex:\s*0 0 auto;[^}]*white-space:\s*nowrap;[^}]*word-break:\s*keep-all;/s);
});
