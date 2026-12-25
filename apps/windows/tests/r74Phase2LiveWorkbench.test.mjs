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
  const out = path.join(cacheDir, `mw-r74-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const audioPlaybackMod = await loadTs('src/features/evidence/audioPlaybackHelpers.ts');
const audioEnhMod = await loadTs('src/features/events/AudioRecordEnhancements.tsx');
const taskQueueMod = await loadTs('src/features/tasks/TaskQueuePane.tsx');
const insightsMod = await loadTs('src/features/chat/AnswerInsightsStrip.tsx');
const evidenceInsightsMod = await loadTs('src/features/chat/chatEvidenceInsights.ts');
const chatPaneHelpersMod = await loadTs('src/features/chat/chatPaneHelpers.ts');
const builtinHelpersMod = await loadTs('src/features/chat/builtinChatHelpers.ts');
const dailyPulseHelpersMod = await loadTs('src/features/timeline/dailyPulseHelpers.ts');
const dailyPulseStripMod = await loadTs('src/features/timeline/DailyPulseStrip.tsx');

// ---------------------------------------------------------------------------
// R74-T1: Interactive Audio Playback & Voice-Bookmark Jump-to-Moment
// ---------------------------------------------------------------------------
test('R74-T1: Audio playback rate cycling, seek clamping, active unit sync, and clickable bookmark jump work cleanly', () => {
  assert.equal(audioPlaybackMod.nextPlaybackRate(1), 1.25);
  assert.equal(audioPlaybackMod.nextPlaybackRate(1.25), 1.5);
  assert.equal(audioPlaybackMod.nextPlaybackRate(1.5), 2);
  assert.equal(audioPlaybackMod.nextPlaybackRate(2), 1);
  assert.equal(audioPlaybackMod.nextPlaybackRate(99), 1);

  assert.equal(audioPlaybackMod.clampAudioSeekSeconds(-10, 120), 0);
  assert.equal(audioPlaybackMod.clampAudioSeekSeconds(145, 120), 120);
  assert.equal(audioPlaybackMod.clampAudioSeekSeconds(42.5, 120), 42.5);
  assert.equal(audioPlaybackMod.clampAudioSeekSeconds(Number.NaN, 120), 0);

  assert.equal(audioPlaybackMod.formatAudioTimeMmSs(0), '00:00');
  assert.equal(audioPlaybackMod.formatAudioTimeMmSs(83), '01:23');
  assert.equal(audioPlaybackMod.formatAudioTimeMmSs(605), '10:05');
  assert.equal(audioPlaybackMod.formatAudioTimeMmSs(-3), '00:00');

  const units = [
    { id: 'u1', start_ms: 0, end_ms: 12_000 },
    { id: 'u2', start_ms: 15_000, end_ms: 32_000 },
    { id: 'u3', start_ms: 80_000, end_ms: 95_000 },
  ];
  assert.equal(audioPlaybackMod.findActiveUnitForTimeMs(units, 20_000), 'u2');
  assert.equal(audioPlaybackMod.findActiveUnitForTimeMs(units, 13_500), 'u1', 'Short inter-segment gap stays anchored on preceding unit');
  assert.equal(audioPlaybackMod.findCorrelatedUnitForBookmark(units, 83_000), 'u3');
  assert.equal(audioPlaybackMod.findCorrelatedUnitForBookmark(units, 70_000), 'u3', 'Nearest unit within 15s correlates cleanly');
  assert.equal(audioPlaybackMod.findCorrelatedUnitForBookmark(units, 200_000), null);

  const enhHtml = renderToStaticMarkup(
    createElement(audioEnhMod.AudioRecordEnhancements, {
      timelineEntryId: 'tl-voice-1',
      sourceId: 'src-voice-1',
      onSeekBookmark: () => {},
      currentPlaybackMs: 42_000,
      initialBookmarks: [
        {
          id: 'bm-1',
          timeline_entry_id: 'tl-voice-1',
          offset_ms: 83_000,
          label: '确认灰度回滚方案',
          category: 'decision',
          note: '确认灰度回滚方案',
          created_at: Date.now(),
        },
      ],
    }),
  );
  assert.ok(enhHtml.includes('data-testid="audio-bookmark-jump-bm-1"'));
  assert.ok(enhHtml.includes('01:23'));
  assert.ok(enhHtml.includes('确认灰度回滚方案'));
  assert.equal(audioEnhMod.snapshotPlaybackOffsetMs(42_123.6), 42_124);
  assert.equal(audioEnhMod.snapshotPlaybackOffsetMs(0), null);
  assert.equal(audioEnhMod.snapshotPlaybackOffsetMs(-10), null);
  assert.equal(audioEnhMod.snapshotPlaybackOffsetMs(Number.NaN), null);

  const enhSrc = fs.readFileSync(path.join(root, 'src/features/events/AudioRecordEnhancements.tsx'), 'utf8');
  assert.ok(enhSrc.includes('setCapturedOffsetMs(snapshotPlaybackOffsetMs(latestPlaybackMsRef.current))'), 'External mark-here must freeze playback offset before user types');
  assert.ok(enhSrc.includes('capturedOffsetMs ?? snapshotPlaybackOffsetMs(currentPlaybackMs)'), 'Save must prefer frozen capturedOffsetMs over live drifting playback position');

  const drawerSrc = fs.readFileSync(path.join(root, 'src/features/evidence/SourceDrawer.tsx'), 'utf8');
  assert.ok(drawerSrc.includes("document.addEventListener('keydown',key,true)"), 'SourceDrawer Escape must run in capture phase');
  assert.ok(drawerSrc.includes('e.isComposing||e.keyCode===229'), 'SourceDrawer Escape must respect IME composition');
  assert.ok(drawerSrc.includes('data-testid="source-audio-controls"'));
  assert.ok(drawerSrc.includes('data-testid="source-audio-speed-btn"'));
  assert.ok(drawerSrc.includes('data-testid="source-audio-mark-here-btn"'));
  assert.ok(drawerSrc.includes('pendingSeekMsRef'), 'Clicking bookmark before audio load must queue seek on loadedmetadata');
  assert.ok(drawerSrc.includes('!audioInlineOpen'), 'SourceDrawer capture Escape must defer while AudioRecordEnhancements inline form is open');

  const readerSrc = fs.readFileSync(path.join(root, 'src/features/events/EventReader.tsx'), 'utf8');
  assert.ok(readerSrc.includes('initialSeekMs={pendingSeekMs}'), 'EventReader bookmark jump must open SourceDrawer with initialSeekMs');
  const rawReaderButtons = readerSrc.match(/<button(?![^>]*\btype=)/g) || [];
  assert.equal(rawReaderButtons.length, 0, 'Every button in EventReader must declare explicit type="button"');
});

// ---------------------------------------------------------------------------
// R74-T2: Precision Aero Tasks, People & Observation Upgrades
// ---------------------------------------------------------------------------
test('R74-T2: TaskQueuePane, PersonDirectory, and ObservationPane uphold Precision Aero ergonomics & button safety', () => {
  const sampleTasks = [
    { id: 't1', state: 'in_progress' },
    { id: 't2', state: 'pending' },
    { id: 't3', state: 'completed' },
    { id: 't4', state: 'cancelled' },
  ];
  assert.deepEqual(taskQueueMod.filterWorkTasksByTab(sampleTasks, 'active').map(t => t.id), ['t1', 't2']);
  assert.deepEqual(taskQueueMod.filterWorkTasksByTab(sampleTasks, 'done').map(t => t.id), ['t3', 't4']);
  assert.equal(taskQueueMod.filterWorkTasksByTab(sampleTasks, 'all').length, 4);
  assert.equal(taskQueueMod.taskStateTone('completed'), 'positive');
  assert.equal(taskQueueMod.taskStateTone('in_progress'), 'accent');
  assert.equal(taskQueueMod.taskStateTone('blocked'), 'warning');

  const taskSrc = fs.readFileSync(path.join(root, 'src/features/tasks/TaskQueuePane.tsx'), 'utf8');
  const rawButtonsWithoutType = taskSrc.match(/<button(?![^>]*\btype=)/g) || [];
  assert.equal(rawButtonsWithoutType.length, 0, 'Every button in TaskQueuePane must declare explicit type="button"');
  assert.ok(taskSrc.includes('data-testid="task-queue-skeleton"'));
  assert.ok(taskSrc.includes("window.addEventListener('keydown', onKey, true)"));
  assert.ok(taskSrc.includes('role="tablist"'));

  const personSrc = fs.readFileSync(path.join(root, 'src/features/graph/PersonDirectory.tsx'), 'utf8');
  assert.ok(personSrc.includes('data-testid="person-list-skeleton"'));
  assert.ok(personSrc.includes('onAskPerson'));
  assert.ok(personSrc.includes('在对话中问 TA'));
  assert.ok(personSrc.includes('isComposing'));

  const obsSrc = fs.readFileSync(path.join(root, 'src/features/timeline/ObservationPane.tsx'), 'utf8');
  assert.ok(obsSrc.includes('data-testid="obs-loading-skeleton"'));
  assert.ok(obsSrc.includes('aria-label="筛选原话或窗口片段"'));
  assert.ok(obsSrc.includes('isComposing'));
});

// ---------------------------------------------------------------------------
// R74-T3: Interactive AnswerInsightsStrip & SavedChatSession Round-Trip Persistence
// ---------------------------------------------------------------------------
test('R74-T3: AnswerInsightsStrip supports 1-tap commitment completion, cross-modal jumps, and session persistence', () => {
  const sampleUuid = '0195a3f1-1234-7000-8000-000000000001';
  const sampleUuid2 = '0195a3f1-1234-7000-8000-000000000002';

  // Live Rust emits "timeline:<uuid>", "bookmark:<id>", "screen:<id>", and KG node slugs
  assert.equal(
    evidenceInsightsMod.resolveCommitmentTimelineEntryId({
      id: 'c1',
      text: '周五前发压测报告',
      source_id: `timeline:${sampleUuid}`,
      source_label: '会议纪要',
      modality: 'voice',
      evidence_quote: '周五前发压测报告',
    }),
    sampleUuid,
    'Live Rust timeline:<uuid> prefix must be stripped to raw UUID for DesktopAction::KbCompleteCommitment',
  );
  assert.equal(
    evidenceInsightsMod.resolveCommitmentTimelineEntryId({
      id: 'c1-raw',
      text: '周五前发压测报告',
      source_id: sampleUuid,
      source_label: '会议纪要',
      modality: 'voice',
      evidence_quote: '周五前发压测报告',
    }),
    sampleUuid,
  );
  for (const nonTimelineId of [
    `bookmark:${sampleUuid2}`,
    'bm:42',
    `screen:${sampleUuid2}`,
    'pcp:frame-42',
    'window:99',
    'proj-star',
    'node:proj-star',
    'timeline:not-a-uuid',
  ]) {
    assert.equal(
      evidenceInsightsMod.resolveCommitmentTimelineEntryId({
        id: 'commit-row-1',
        text: '非时间线线索',
        source_id: nonTimelineId,
        source_label: '窗口观察',
        modality: 'screen',
        evidence_quote: '...',
      }),
      null,
      `Non-timeline or non-UUID source_id "${nonTimelineId}" must return null`,
    );
  }

  // resolveInsightSourceAction: stripped timeline UUID -> timeline, bookmark/screen -> never timeline, node: -> graph_node, citation raw/stripped match
  assert.deepEqual(
    evidenceInsightsMod.resolveInsightSourceAction(`timeline:${sampleUuid}`, '评审录音', [], {
      hasOpenEvent: true,
      hasOpenGraphNode: true,
    }),
    { kind: 'timeline', eventId: sampleUuid },
  );
  assert.deepEqual(
    evidenceInsightsMod.resolveInsightSourceAction(`timeline:${sampleUuid}`, '评审录音', [{ id: sampleUuid, label: '星桥评审.wav', text: '', truncated: false }], {
      hasOpenEvent: true,
      hasOpenGraphNode: true,
    }),
    { kind: 'citation', citationId: sampleUuid },
  );
  assert.deepEqual(
    evidenceInsightsMod.resolveInsightSourceAction(`bookmark:${sampleUuid2}`, '语音书签', [{ id: 'S1', label: '其他来源', text: '', truncated: false }], {
      hasOpenEvent: true,
      hasOpenGraphNode: true,
    }),
    { kind: 'sources_drawer' },
    'bookmark:<id> must never be forwarded to onOpenEvent',
  );
  assert.deepEqual(
    evidenceInsightsMod.resolveInsightSourceAction(`screen:${sampleUuid2}`, '屏幕画面', [], {
      hasOpenEvent: true,
      hasOpenGraphNode: true,
    }),
    { kind: 'none' },
    'screen:<id> must never be forwarded to onOpenEvent',
  );
  assert.deepEqual(
    evidenceInsightsMod.resolveInsightSourceAction('node:proj-star', '星桥项目', [], {
      hasOpenEvent: true,
      hasOpenGraphNode: true,
    }),
    { kind: 'graph_node', nodeId: 'proj-star' },
  );

  const crossModalEvidence = [
    {
      id: `timeline:${sampleUuid}`,
      modality: 'voice',
      title: '星桥架构评审录音',
      excerpt: '切换 PostgreSQL 并在周五前发压测报告',
      occurred_date: '2026-12-25',
      occurred_time: '11:20',
      source_label: '会议录音',
      citation_tag: '[语音 · 2026-12-25 11:20]',
    },
  ];
  const decisionEvolutions = [
    {
      subject: '星桥数据库',
      dimension: '方案选型',
      status: 'superseded',
      previous: { id: `timeline:${sampleUuid2}`, title: '初版方案', date: '2026-11-10', modality: 'document', value: 'MySQL', excerpt: '原定 MySQL' },
      latest: { id: `timeline:${sampleUuid}`, title: '评审决议', date: '2026-12-25', modality: 'voice', value: 'PostgreSQL', excerpt: '改为 PostgreSQL' },
      summary: '由 MySQL 调整为 PostgreSQL',
    },
  ];
  const openCommitments = [
    {
      id: 'c1',
      text: '周五前提交压测报告',
      owner: '林知微',
      due_hint: '周五前',
      source_id: `timeline:${sampleUuid}`,
      source_label: '会议录音',
      modality: 'voice',
      occurred_date: '2026-12-25',
      evidence_quote: '林知微周五前提交压测报告',
    },
  ];

  const html = renderToStaticMarkup(
    createElement(insightsMod.AnswerInsightsStrip, {
      question: '星桥项目有什么决议变更和待办？',
      answer: '数据库已切换为 PostgreSQL，林知微承诺在周五前提交压测报告。',
      crossModalEvidence,
      crossModalLinks: [{ modality_a: 'voice', item_a_id: `timeline:${sampleUuid}`, modality_b: 'document', item_b_id: `timeline:${sampleUuid2}`, reason: '同项目印证' }],
      decisionEvolutions,
      openCommitments,
      onCompleteCommitment: () => {},
      onInspectSource: () => {},
    }),
  );
  assert.ok(html.includes('跨源佐证脉络'));
  assert.ok(html.includes(`data-testid="cross-modal-chip-timeline:${sampleUuid}"`));
  assert.ok(html.includes('data-testid="complete-commitment-c1"'));
  assert.ok(html.includes('标为完成'));

  // Controlled completedCommitmentIds reflects completed state cleanly & hides completion button on non-timeline sources
  const doneHtml = renderToStaticMarkup(
    createElement(insightsMod.AnswerInsightsStrip, {
      question: '星桥项目待办',
      answer: '待办列表',
      openCommitments: [
        ...openCommitments,
        {
          id: 'c-screen',
          text: '屏幕捕获线索',
          source_id: 'screen:frame-7',
          source_label: '窗口观察',
          modality: 'screen',
          evidence_quote: '屏幕中出现的线索',
        },
        {
          id: 'c-bookmark',
          text: '语音书签线索',
          source_id: `bookmark:${sampleUuid2}`,
          source_label: '语音书签',
          modality: 'bookmark',
          evidence_quote: '书签重点',
        },
        {
          id: 'c-kg',
          text: '图谱实体线索',
          source_id: 'proj-star',
          source_label: '项目节点',
          modality: 'document',
          evidence_quote: '图谱节点',
        },
      ],
      completedCommitmentIds: new Set(['c1']),
      onCompleteCommitment: () => {},
      onInspectSource: () => {},
    }),
  );
  assert.ok(doneHtml.includes('已完成'), 'Controlled completedCommitmentIds should mark c1 as 已完成');
  assert.ok(!doneHtml.includes('data-testid="complete-commitment-c-screen"'), 'screen: commitments must not render complete button');
  assert.ok(!doneHtml.includes('data-testid="complete-commitment-c-bookmark"'), 'bookmark: commitments must not render complete button');
  assert.ok(!doneHtml.includes('data-testid="complete-commitment-c-kg"'), 'non-UUID KG node commitments must not render complete button');

  // ChatPane serializeTimelineItems <-> hydrateSessionItems round-trip preserves all 4 insight arrays
  const serialized = chatPaneHelpersMod.serializeTimelineItems(
    [
      {
        kind: 'llm',
        id: 'm1',
        createdAtMs: 1766620000000,
        entry: {
          id: 'm1',
          question: 'Q',
          pending: false,
          createdAtMs: 1766620000000,
          message: {
            id: 'm1',
            state: 'answered',
            detail: '',
            answer: null,
            markdown: '星桥项目已更新方案并登记压测待办。',
            citations: [],
            cross_modal_evidence: crossModalEvidence,
            decision_evolutions: decisionEvolutions,
            open_commitments: openCommitments,
            query_revision: 1,
            can_adjust: false,
            scope_label: '',
          },
        },
      },
    ],
    'claude-sonnet-4',
  );
  assert.equal(serialized[0].decision_evolutions?.length, 1);
  assert.equal(serialized[0].open_commitments?.length, 1);
  assert.equal(serialized[0].cross_modal_evidence?.length, 1);

  const hydrated = chatPaneHelpersMod.hydrateSessionItems({
    id: 's1',
    title: '星桥',
    backend: 'codex',
    model: 'claude-sonnet-4',
    updated_at_ms: 1766620000000,
    turns: serialized,
  });
  assert.equal(hydrated[0].kind, 'llm');
  assert.equal(hydrated[0].entry.message.decision_evolutions?.[0].latest.value, 'PostgreSQL');
  assert.equal(hydrated[0].entry.message.open_commitments?.[0].owner, '林知微');

  // BuiltinChatPane buildBuiltinSavedTurns preserves all 4 insight arrays
  const builtinSaved = builtinHelpersMod.buildBuiltinSavedTurns(
    [
      {
        id: 'bt1',
        question: 'Q',
        answer: '已完成整理并汇总待办。',
        state: 'completed',
        citations: [],
        cross_modal_evidence: crossModalEvidence,
        decision_evolutions: decisionEvolutions,
        open_commitments: openCommitments,
        tool_calls: 1,
      },
    ],
    { bt1: 1766620000000 },
    'claude-sonnet-4',
    null,
  );
  assert.equal(builtinSaved[0].decision_evolutions?.length, 1);
  assert.equal(builtinSaved[0].open_commitments?.length, 1);
  assert.equal(builtinSaved[0].cross_modal_evidence?.length, 1);
});

// ---------------------------------------------------------------------------
// R74-T4: Live DailyPulseStrip Backend Digest, Cross-Date Commitments & IPC Parity
// ---------------------------------------------------------------------------
test('R74-T4: DailyPulseStrip surfaces cross-date open/overdue commitments & voice bookmarks cleanly via typed IPC', () => {
  const pulse = dailyPulseHelpersMod.computeDesktopDailyPulse({
    entries: [],
    date: '2026-12-25',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'active',
    digest: {
      current_date: '2026-12-25',
      date_from: '2026-12-25',
      date_to: '2026-12-25',
      days: 1,
      stats: {
        timeline_count: 0,
        active_node_count: 4,
        open_commitment_count: 5,
        voice_bookmark_count: 3,
        by_entry_type: {},
      },
      timeline_entries: [],
      active_nodes: [],
      open_commitments: [],
      voice_bookmarks: [],
    },
    globalCommitments: {
      current_date: '2026-12-25',
      status_filter: 'open',
      total_matched: 5,
      overdue_count: 2,
      commitments: [],
    },
  });
  assert.equal(pulse.shouldShow, true, 'Morning empty day with open cross-date commitments should still surface calm Daily Pulse');
  assert.equal(pulse.globalOpenCommitmentCount, 5);
  assert.equal(pulse.overdueCommitmentCount, 2);
  assert.equal(pulse.voiceBookmarkCount, 3);

  const html = renderToStaticMarkup(
    createElement(dailyPulseStripMod.DailyPulseStrip, {
      pulse,
      collapsed: false,
      todoFocusOnly: false,
      modalityFocus: null,
      busy: false,
      onToggleCollapse: () => {},
      onToggleTodoFocus: () => {},
      onOpenAllDateTodos: () => {},
      onSelectModalityFocus: () => {},
      onToggleTodo: () => {},
      onSelectEntry: () => {},
      onOpenGraphNode: () => {},
    }),
  );
  assert.ok(html.includes('data-testid="daily-pulse-bookmarks-pill"'));
  assert.ok(html.includes('语音重点'));
  assert.ok(html.includes('data-testid="daily-pulse-global-commitments-btn"'));
  assert.ok(html.includes('跨日待跟进 5 · 含 2 项已过原定节点'));

  const kbBridgeSrc = fs.readFileSync(path.join(root, 'src/bridge/kb.ts'), 'utf8');
  assert.ok(kbBridgeSrc.includes("kind: 'kb_get_daily_digest'"));
  assert.ok(kbBridgeSrc.includes("kind: 'kb_list_open_commitments'"));
  assert.ok(kbBridgeSrc.includes("kind: 'kb_complete_commitment'"));

  // Emergency Stop (global_work_stopped) MUST NEVER fall back to kbUpdateTimelineEntry!
  assert.equal(dailyPulseHelpersMod.isLegacyCommitmentIpcFallbackError({ code: 'global_work_stopped' }), false);
  assert.equal(dailyPulseHelpersMod.isLegacyCommitmentIpcFallbackError({ code: 'invalid_request' }), false);
  assert.equal(dailyPulseHelpersMod.isLegacyCommitmentIpcFallbackError(new Error('network')), false);
  assert.equal(dailyPulseHelpersMod.isLegacyCommitmentIpcFallbackError({ code: 'unexpected_view' }), true);
  assert.equal(dailyPulseHelpersMod.isLegacyCommitmentIpcFallbackError({ code: 'unknown_action' }), true);

  const tlSrc = fs.readFileSync(path.join(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.ok(tlSrc.includes('if (!isLegacyCommitmentIpcFallbackError(completeErr)) throw completeErr;'));
  assert.ok(tlSrc.includes('if (!isLegacyCommitmentIpcFallbackError(undoErr)) throw undoErr;'));
});

// ---------------------------------------------------------------------------
// R74-T5: Reduced-Motion & Button Type Hygiene Guards
// ---------------------------------------------------------------------------
test('R74-T5: Phase 2 updated views enforce explicit button types and prefers-reduced-motion safety', () => {
  const drawerSrc = fs.readFileSync(path.join(root, 'src/features/evidence/SourceDrawer.tsx'), 'utf8');
  const rawDrawerButtons = drawerSrc.match(/<button(?![^>]*\btype=)/g) || [];
  assert.equal(rawDrawerButtons.length, 0, 'Every button in SourceDrawer must declare explicit type="button"');

  for (const cssRel of [
    'src/features/tasks/tasks.css',
    'src/features/events/events.css',
    'src/features/graph/graph.css',
    'src/features/chat/chat-flagship.css',
    'src/features/timeline/timeline-kb.css',
  ]) {
    const css = fs.readFileSync(path.join(root, cssRel), 'utf8');
    assert.ok(css.includes('prefers-reduced-motion'), `${cssRel} must include prefers-reduced-motion guard`);
  }
});
