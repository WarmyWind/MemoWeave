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
  const out = path.join(cacheDir, `mw-r81-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const insightsMod = await loadTs('src/features/chat/chatEvidenceInsights.ts');
const stripMod = await loadTs('src/features/chat/AnswerInsightsStrip.tsx');
const chatHelpersMod = await loadTs('src/features/chat/chatPaneHelpers.ts');
const builtinHelpersMod = await loadTs('src/features/chat/builtinChatHelpers.ts');
const bgStoreMod = await loadTs('src/features/chat/chatBackgroundStore.ts');
const sidebarMod = await loadTs('src/app/AppSidebar.tsx');

// ---------------------------------------------------------------------------
// R81-T1: Truly Contextual "继续深挖" Follow-Ups (LLM-native priority + content-anchored fallback)
// ---------------------------------------------------------------------------
test('R81-T1: buildContextualFollowups prioritizes LLM followups, anchors fallback to actual answer content, and eliminates generic filename templates', () => {
  const { buildContextualFollowups } = insightsMod;

  const unrelatedCitation = {
    id: 'cit-1',
    label: '2026-12-01_季度财务台账.xlsx',
    text: '台账数据',
    truncated: false,
  };

  // 1. LLM-native followups take top priority (sanitized, deduped, capped at 3, rejects question duplicate)
  const llmChips = buildContextualFollowups({
    question: '为什么灰度回滚耗时变长了？',
    answer: '根据日志分析，主要原因是连接池排空等待时间过长。',
    llmFollowups: [
      '1. 如何缩短连接池优雅排空超时？',
      '「为什么灰度回滚耗时变长了？」',
      '- 对比蓝绿发布与金丝雀回滚的恢复耗时',
      '• 如何缩短连接池优雅排空超时？',
      '压测环境如何复现连接池排空阻塞？',
      '第四条应被截断忽略的追问内容',
    ],
    citations: [unrelatedCitation],
  });
  assert.equal(llmChips.length, 3);
  assert.equal(llmChips[0].kind, 'llm');
  assert.equal(llmChips[0].prompt, '如何缩短连接池优雅排空超时？');
  assert.equal(llmChips[1].prompt, '对比蓝绿发布与金丝雀回滚的恢复耗时');
  assert.equal(llmChips[2].prompt, '压测环境如何复现连接池排空阻塞？');
  assert.ok(!llmChips.some(c => c.label.includes('季度财务台账')), 'Must never stamp filename boilerplate over LLM followups');

  // 2. Fallback without llmFollowups extracts concrete headings/points from answer — NEVER stamps cookie-cutter filename templates
  const fallbackChips = buildContextualFollowups({
    question: '帮我分析本次灰度发布的核心风险',
    answer: [
      '本次灰度发布主要存在两类核心风险：',
      '### 灰度流量回滚耗时过长',
      '由于长连接未设置优雅断开上限，回滚切换可能需要 3 分钟。',
      '- **数据库连接池耗尽风险**：高峰期慢查询会迅速占满连接池。',
    ].join('\n'),
    citations: [unrelatedCitation],
  });
  assert.ok(fallbackChips.length >= 2, `Expected content-grounded fallback chips, got: ${JSON.stringify(fallbackChips)}`);
  assert.ok(
    fallbackChips.some(c => c.label.includes('灰度流量回滚耗时过长') || c.prompt.includes('灰度流量回滚耗时过长')),
    `Expected chip anchored to answer heading: ${JSON.stringify(fallbackChips)}`,
  );
  assert.ok(
    !fallbackChips.some(c => c.label.includes('季度财务台账') || c.label.includes('梳理「') || c.label.includes('前后决策变化')),
    `Fallback must NEVER stamp unrelated filename boilerplate: ${JSON.stringify(fallbackChips)}`,
  );

  // 3. Quality floor: brief chitchat with random citations returns [] instead of off-topic chips
  const chitchatChips = buildContextualFollowups({
    question: '你好',
    answer: '你好！请问有什么我可以帮你的吗？',
    citations: [unrelatedCitation],
  });
  assert.deepEqual(chitchatChips, []);

  // 4. AnswerInsightsStrip SSR renders LLM followups verbatim
  const stripHtml = renderToStaticMarkup(
    createElement(stripMod.AnswerInsightsStrip, {
      question: '为什么灰度回滚耗时变长了？',
      answer: '因为连接池排空等待时间过长。',
      followups: ['如何缩短连接池优雅排空超时？', '压测环境如何复现连接池排空阻塞？'],
      showFollowups: true,
      onSelectFollowup: () => {},
    }),
  );
  assert.ok(stripHtml.includes('data-testid="chat-followup-chips"'), stripHtml);
  assert.ok(stripHtml.includes('如何缩短连接池优雅排空超时？'), stripHtml);

  // 5. Saved session serialization & hydration preserve followups for both External & Built-in turns
  const serializedExt = chatHelpersMod.serializeTimelineItems(
    [
      {
        kind: 'llm',
        id: 't1',
        createdAtMs: 1000,
        entry: {
          id: 't1',
          question: '分析风险',
          pending: false,
          createdAtMs: 1000,
          modelLabel: 'Codex',
          message: {
            id: 't1',
            state: 'answered',
            detail: '',
            answer: null,
            markdown: '核心风险是连接池耗尽。',
            citations: [],
            followups: ['如何设置连接池上限？', '怎么监控慢查询？'],
            query_revision: 1,
            can_adjust: false,
            scope_label: '',
          },
        },
      },
    ],
    'Codex',
  );
  assert.deepEqual(serializedExt[0].followups, ['如何设置连接池上限？', '怎么监控慢查询？']);
  const hydratedExt = chatHelpersMod.hydrateSessionItems({
    id: 's1',
    title: '分析风险',
    backend: 'codex',
    model: 'gpt-5',
    updated_at_ms: 2000,
    turns: serializedExt,
  });
  assert.deepEqual(hydratedExt[0].entry.message.followups, ['如何设置连接池上限？', '怎么监控慢查询？']);

  const serializedBuiltin = builtinHelpersMod.buildBuiltinSavedTurns(
    [
      {
        id: 'bt1',
        question: '整理方案',
        answer: '建议采用双活架构。',
        state: 'completed',
        citations: [],
        followups: ['双活切换演练怎么做？'],
        tool_calls: 0,
      },
    ],
    { bt1: 1000 },
    'gpt-5',
    null,
  );
  assert.deepEqual(serializedBuiltin[0].followups, ['双活切换演练怎么做？']);
});

// ---------------------------------------------------------------------------
// R81-T2: ChatBackgroundStore External Streaming, View-Switch Survival, Session Isolation & Auto-Save
// ---------------------------------------------------------------------------
test('R81-T2: ChatBackgroundStore isolates concurrent sessions, survives view switches, auto-saves with followups, and tracks unread-ready state', async () => {
  const { ChatBackgroundStore, mergeLiveSessionsIntoSidebar } = bgStoreMod;

  const savedHistory = [];
  const syncedSnapshots = [];
  const requestCalls = [];

  const mockRequest = async action => {
    requestCalls.push(action);
    if (action.kind === 'chat_read' && action.id === 'turn-a') {
      return {
        kind: 'chat_message',
        message: {
          id: 'turn-a',
          state: 'answered',
          detail: '',
          answer: null,
          markdown: '完整回答A：连接池排空优化建议。',
          citations: [],
          followups: ['如何调优连接池超时？', '压测指标怎么看？'],
          query_revision: 2,
          can_adjust: false,
          scope_label: '',
        },
      };
    }
    if (action.kind === 'save_chat_session') {
      const idx = savedHistory.findIndex(s => s.id === action.session.id);
      if (idx >= 0) savedHistory[idx] = action.session;
      else savedHistory.unshift(action.session);
      return { kind: 'chat_sessions', sessions: [...savedHistory] };
    }
    return { kind: 'chat_closed', id: action.id || '', cleanup_pending: false };
  };

  const store = new ChatBackgroundStore({
    requestFn: mockRequest,
    isTauriFn: () => true,
    pollIntervalMs: 60_000,
  });
  store.setOnSessionsSynced(list => syncedSnapshots.push(list));
  store.setViewState(true, 'session-a');

  // Start Session A & Session B concurrently
  store.startExternalTurn({
    sessionId: 'session-a',
    turnId: 'turn-a',
    question: '如何优化灰度回滚速度？',
    createdAtMs: 1000,
    backendId: 'codex',
    model: 'gpt-5',
    harnessName: 'Codex',
    codexMode: 'request_approval',
    baseItems: [],
  });
  store.startExternalTurn({
    sessionId: 'session-b',
    turnId: 'turn-b',
    question: '帮我起草周报提纲',
    createdAtMs: 2000,
    backendId: 'codex',
    model: 'gpt-5',
    harnessName: 'Codex',
    codexMode: 'request_approval',
    baseItems: [],
  });

  // Both immediately materialize in sidebar & streamingSessionIds
  const snapStart = store.getSnapshot();
  assert.equal(snapStart.streamingSessionIds.has('session-a'), true);
  assert.equal(snapStart.streamingSessionIds.has('session-b'), true);
  const mergedStart = mergeLiveSessionsIntoSidebar([], snapStart.liveSessions);
  assert.equal(mergedStart.length, 2);
  assert.equal(mergedStart[0].id, 'session-b');
  assert.equal(mergedStart[1].id, 'session-a');

  // Switch away to Graph (Chat view inactive)
  store.setViewState(false, null);

  // Stream deltas for A & B + attempt a mismatched cross-session delta leak
  store.ingestStreamEvent({ kind: 'delta', id: 'turn-a', session_id: 'session-a', text: '连接池' });
  store.ingestStreamEvent({ kind: 'delta', id: 'turn-a', session_id: 'session-b', text: 'CROSS_SESSION_LEAK' });
  store.ingestStreamEvent({ kind: 'delta', id: 'turn-b', session_id: 'session-b', text: '周报第一部分' });
  store.ingestStreamEvent({ kind: 'thinking_delta', id: 'turn-a', session_id: 'session-a', delta: '检索日志中' });
  store.flushBufferedDeltas();

  const liveA = store.getExternalSession('session-a');
  const liveB = store.getExternalSession('session-b');
  assert.equal(liveA.items[0].entry.message.markdown, '连接池');
  assert.equal(liveA.thinkingByTurn['turn-a'], '检索日志中');
  assert.equal(liveB.items[0].entry.message.markdown, '周报第一部分');

  // Session A completes while user is still on Graph -> auto-saves with followups + marks unreadReady
  store.ingestStreamEvent({
    kind: 'done',
    id: 'turn-a',
    session_id: 'session-a',
    state: 'answered',
    followups: ['如何调优连接池超时？', '压测指标怎么看？'],
  });
  await new Promise(r => setTimeout(r, 30));

  const snapAfterA = store.getSnapshot();
  assert.equal(snapAfterA.streamingSessionIds.has('session-a'), false, 'Completed session A must clear spinner');
  assert.equal(snapAfterA.streamingSessionIds.has('session-b'), true, 'Session B must keep streaming undisturbed');
  assert.equal(snapAfterA.unreadReadySessionIds.has('session-a'), true, 'Background completion must mark unreadReady');
  assert.equal(savedHistory.length, 1);
  assert.equal(savedHistory[0].id, 'session-a');
  assert.deepEqual(savedHistory[0].turns[0].followups, ['如何调优连接池超时？', '压测指标怎么看？']);
  assert.ok(syncedSnapshots.length >= 1, 'onSessionsSynced must notify sidebar');

  // Re-opening Session A clears unreadReady dot while keeping full answer + followups
  store.setViewState(true, 'session-a');
  assert.equal(store.getSnapshot().unreadReadySessionIds.has('session-a'), false);
  assert.equal(store.getExternalSession('session-a').items[0].entry.message.markdown, '完整回答A：连接池排空优化建议。');

  store.disconnect();
});

// ---------------------------------------------------------------------------
// R81-T3: Explicit Stop, Error Stream Event & Explicit Delete Behavior
// ---------------------------------------------------------------------------
test('R81-T3: ChatBackgroundStore handles explicit stop, error stream event humanization, and explicit delete cleanly', async () => {
  const { ChatBackgroundStore } = bgStoreMod;
  const closedIds = [];
  const saved = [];
  const store = new ChatBackgroundStore({
    requestFn: async action => {
      if (action.kind === 'chat_close') {
        closedIds.push(action.id);
        return { kind: 'chat_closed', id: action.id, cleanup_pending: false };
      }
      if (action.kind === 'save_chat_session') {
        saved.push(action.session);
        return { kind: 'chat_sessions', sessions: saved };
      }
      return { kind: 'ok' };
    },
    isTauriFn: () => true,
    pollIntervalMs: 60_000,
  });

  store.startExternalTurn({
    sessionId: 's-stop',
    turnId: 't-stop',
    question: '写一份架构方案',
    createdAtMs: 1000,
    backendId: 'pi',
    model: 'gemini-4-neon',
    harnessName: 'Pi CLI',
    codexMode: 'request_approval',
    baseItems: [],
  });
  store.ingestStreamEvent({ kind: 'delta', id: 't-stop', session_id: 's-stop', text: '部分已生成内容' });
  store.flushBufferedDeltas();

  // Explicit Stop sends chat_close, clears spinner, and keeps partial text
  store.stopExternalTurn('s-stop', 't-stop');
  await new Promise(r => setTimeout(r, 20));
  assert.equal(store.isStreaming('s-stop'), false);
  assert.deepEqual(closedIds, ['t-stop']);
  assert.equal(store.getExternalSession('s-stop').items[0].entry.message.markdown, '部分已生成内容');
  assert.equal(store.getExternalSession('s-stop').items[0].entry.message.state, 'stopped');

  // Immediate error stream event humanizes raw HTTP 429 and clears spinner
  store.startExternalTurn({
    sessionId: 's-err',
    turnId: 't-err',
    question: '测试限流',
    createdAtMs: 2000,
    backendId: 'pi',
    model: 'gemini-4-neon',
    harnessName: 'Pi CLI',
    codexMode: 'request_approval',
    baseItems: [],
  });
  store.ingestStreamEvent({
    kind: 'error',
    id: 't-err',
    session_id: 's-err',
    state: 'failed',
    detail: 'HTTP 429 Too Many Requests',
    error_code: 'rate_limited',
  });
  await new Promise(r => setTimeout(r, 20));
  assert.equal(store.isStreaming('s-err'), false);
  const errDetail = store.getExternalSession('s-err').items[0].entry.message.detail;
  assert.ok(errDetail.includes('限流'), errDetail);
  assert.ok(!errDetail.includes('429'), errDetail);

  // Explicit delete of a streaming session cancels & removes it
  store.startExternalTurn({
    sessionId: 's-del',
    turnId: 't-del',
    question: '待删除会话',
    createdAtMs: 3000,
    backendId: 'codex',
    model: 'gpt-5',
    harnessName: 'Codex',
    codexMode: 'request_approval',
    baseItems: [],
  });
  assert.equal(store.isStreaming('s-del'), true);
  store.deleteSession('s-del');
  assert.equal(store.isStreaming('s-del'), false);
  assert.equal(store.getExternalSession('s-del'), null);
  assert.ok(closedIds.includes('t-del'));

  store.disconnect();
});

// ---------------------------------------------------------------------------
// R81-T4: Built-in Pi Background Streaming (`builtin_delta` + `builtin_done` + Auto-Save)
// ---------------------------------------------------------------------------
test('R81-T4: ChatBackgroundStore runs Built-in Pi sessions in background and auto-saves on builtin_done', async () => {
  const { ChatBackgroundStore } = bgStoreMod;
  const saved = [];
  const store = new ChatBackgroundStore({
    requestFn: async action => {
      if (action.kind === 'get_builtin_session' && action.session === 'pi-backend-1') {
        return {
          kind: 'builtin_session',
          session: {
            id: 'pi-backend-1',
            snapshot_revision: 3,
            mode: 'request_approval',
            mode_revision: 1,
            busy: false,
            context_cleared: false,
            approval: null,
            artifacts: [],
            version_choice: null,
            turns: [
              {
                id: 'bt-1',
                question: '总结项目风险',
                answer: '主要风险集中在数据迁移与回滚窗口。',
                state: 'completed',
                citations: [],
                followups: ['如何设计零停机迁移方案？'],
                tool_calls: 1,
              },
            ],
          },
        };
      }
      if (action.kind === 'save_chat_session') {
        saved.push(action.session);
        return { kind: 'chat_sessions', sessions: saved };
      }
      return { kind: 'ok' };
    },
    isTauriFn: () => true,
    pollIntervalMs: 60_000,
  });

  store.setViewState(true, 'pi-backend-1');
  store.syncBuiltinSession({
    sessionId: 'pi-backend-1',
    model: 'gpt-5',
    session: {
      id: 'pi-backend-1',
      snapshot_revision: 1,
      mode: 'request_approval',
      mode_revision: 1,
      busy: true,
      context_cleared: false,
      approval: null,
      artifacts: [],
      version_choice: null,
      turns: [
        {
          id: 'bt-1',
          question: '总结项目风险',
          answer: '',
          state: 'responding',
          citations: [],
          tool_calls: 0,
        },
      ],
    },
  });
  assert.equal(store.isStreaming('pi-backend-1'), true);

  // Switch away to Timeline while Built-in Pi streams
  store.setViewState(false, null);
  store.ingestStreamEvent({ kind: 'builtin_delta', session: 'pi-backend-1', turn: 'bt-1', text: '主要风险' });
  store.flushBufferedDeltas();
  assert.equal(store.getBuiltinSession('pi-backend-1').session.turns[0].answer, '主要风险');

  // Completion event triggers final sync & auto-save
  store.ingestStreamEvent({
    kind: 'builtin_done',
    session: 'pi-backend-1',
    turn: 'bt-1',
    state: 'completed',
    followups: ['如何设计零停机迁移方案？'],
  });
  await new Promise(r => setTimeout(r, 30));

  assert.equal(store.isStreaming('pi-backend-1'), false);
  assert.equal(store.getSnapshot().unreadReadySessionIds.has('pi-backend-1'), true);
  assert.equal(saved.length, 1);
  assert.deepEqual(saved[0].turns[0].followups, ['如何设计零停机迁移方案？']);

  store.disconnect();
});

// ---------------------------------------------------------------------------
// R81-T5: Left-Sidebar Active-Session Spinner & Unread-Ready Dot + CSS Invariants
// ---------------------------------------------------------------------------
test('R81-T5: AppSidebar renders crisp Loader2 spinner for streaming sessions, unread-ready dot, and reduced-motion CSS', () => {
  const html = renderToStaticMarkup(
    createElement(sidebarMod.AppSidebar, {
      settings: false,
      onboardingOpen: false,
      page: 'graph',
      settingsTarget: 'capture',
      status: null,
      audioStatus: null,
      perceptionStatus: null,
      memoryReady: true,
      settingsRevision: 1,
      captureHubOpen: false,
      proactiveBusy: false,
      proactiveError: '',
      chatSessions: [
        {
          id: 's-stream',
          title: '正在后台思考的架构分析会话',
          backend: 'codex',
          model: 'gpt-5',
          updated_at_ms: Date.now(),
          turns: [],
        },
        {
          id: 's-ready',
          title: '后台已完成的新回答会话',
          backend: 'pi',
          model: 'gemini-4-neon',
          updated_at_ms: Date.now() - 1000,
          turns: [],
        },
      ],
      activeChatSessionId: '',
      streamingSessionIds: new Set(['s-stream']),
      unreadReadySessionIds: new Set(['s-ready']),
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

  assert.ok(html.includes('data-streaming="true"'), html);
  assert.ok(html.includes('data-testid="rail-history-spinner-s-stream"'), html);
  assert.ok(html.includes('aria-label="正在生成回答"'), html);
  assert.ok(html.includes('class="lucide lucide-loader-circle spin"') || html.includes('spin'), html);
  assert.ok(html.includes('data-testid="rail-history-ready-s-ready"'), html);
  assert.ok(html.includes('aria-label="后台回答已生成"'), html);

  const css = fs.readFileSync(path.resolve(root, 'src/features/settings/workspace.css'), 'utf8');
  assert.ok(css.includes('.rail-history-status.is-streaming'), 'Missing streaming spinner CSS');
  assert.ok(css.includes('.rail-history-item:hover .rail-history-status'), 'Missing hover fade guard against row action collision');
  assert.ok(css.includes('.rail-history-status.is-streaming .spin'), 'Missing reduced-motion guard for sidebar spinner');
});

// ---------------------------------------------------------------------------
// R81-T6: Source Guardrails (Zero Unintended Abort on View/Session Switch & App-Level Wiring)
// ---------------------------------------------------------------------------
test('R81-T6: ChatPane, BuiltinChatPane, and main.tsx preserve background streams across view/session switches', () => {
  const chatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  assert.ok(chatSrc.includes('session_id: originSessionId'), 'ChatPane must pass session_id on chat_send_with_history');
  assert.ok(chatSrc.includes('chatBackgroundStore.startExternalTurn('), 'ChatPane must materialize turns in chatBackgroundStore');
  assert.ok(chatSrc.includes('chatBackgroundStore.stopExternalTurn('), 'Explicit stop must route through chatBackgroundStore');
  assert.ok(!chatSrc.includes("kind: 'chat_close'"), 'ChatPane must never directly call chat_close on switch/unmount');

  const builtinSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.ok(builtinSrc.includes('chatBackgroundStore.startBuiltinPendingTurn('), 'BuiltinChatPane must materialize pending turns in chatBackgroundStore');
  assert.ok(builtinSrc.includes('chatBackgroundStore.syncBuiltinSession('), 'BuiltinChatPane must sync live sessions to chatBackgroundStore');
  assert.ok(builtinSrc.includes('!current.current.busy && !chatBackgroundStore.isStreaming('), 'BuiltinChatPane unmount must never close a busy session');

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('mergeLiveSessionsIntoSidebar('), 'main.tsx must merge live background sessions into sidebar');
  assert.ok(mainSrc.includes('streamingSessionIds={bgChat.streamingSessionIds}'), 'main.tsx must pass streamingSessionIds to AppSidebar');
  assert.ok(mainSrc.includes('chatBackgroundStore.setViewState('), 'main.tsx must sync view state to chatBackgroundStore');
  assert.ok(mainSrc.includes('chatBackgroundStore.notifyGlobalStopped('), 'main.tsx must forward emergency stop to chatBackgroundStore');
  assert.ok(mainSrc.includes('chatBackgroundStore.syncSavedSessionsMetadata('), 'main.tsx must sync rename/pin metadata into chatBackgroundStore');
});

// ---------------------------------------------------------------------------
// R81-T7 (#486 Audit Fixes): Shared computeSavedSig, Mid-Stream Rename/Pin,
// Late-Reject-After-Stop Guard, and Built-in Pi Optimistic Poll & Stream Safety
// ---------------------------------------------------------------------------
test('R81-T7: shared computeSavedSig prevents history bump, mid-stream rename/pin survives auto-save, late reject never overwrites stop, and Built-in optimistic pending polls', async () => {
  const { ChatBackgroundStore, computeSavedSig } = bgStoreMod;

  // 1. Shared computeSavedSig used across ChatPane, BuiltinChatPane, and chatBackgroundStore
  const chatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  assert.equal((chatSrc.match(/computeSavedSig\(/g) || []).length, 2, 'ChatPane must use computeSavedSig in BOTH auto-save and openSavedSession');
  const builtinSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.ok(builtinSrc.includes('computeSavedSig(activeId, turns)'), 'BuiltinChatPane must share computeSavedSig');
  assert.ok(builtinSrc.includes('liveBg?.streamedTurnIds ?? streamedTurnsRef.current'), 'BuiltinChatPane accept() must preserve chatBackgroundStore streamedTurnIds');
  assert.ok(builtinSrc.includes('if (valid(sendToken)) setSending(false);'), 'BuiltinChatPane sendPrompt finally must guard with valid(sendToken)');
  assert.ok(builtinSrc.includes('if (valid(sendToken)) {\n        const msg = (e as Error).message'), 'BuiltinChatPane sendPrompt catch must guard with valid(sendToken)');

  const sampleTurns = [
    {
      id: 't1',
      question: '旧会话',
      answer: '回答',
      citations: [],
      state: 'answered',
      decision_evolutions: [{ subject: 'A', dimension: 'D', status: 'updated', previous: { id: '1', title: '1', modality: 'doc', value: 'x', excerpt: '' }, latest: { id: '2', title: '2', modality: 'doc', value: 'y', excerpt: '' }, summary: '' }],
      open_commitments: [{ id: 'c1', text: 'do', source_id: '1', source_label: 'doc', modality: 'doc', evidence_quote: '' }],
      cross_modal_evidence: [{ id: 'e1', modality: 'doc', title: 'doc', excerpt: '', source_label: 'doc', citation_tag: '' }],
      followups: ['追问1'],
      created_at_ms: 1000,
    },
  ];
  assert.equal(computeSavedSig('s-old', sampleTurns), computeSavedSig('s-old', sampleTurns));

  // 2. Mid-stream pin + custom rename must survive background auto-save on completion
  const persisted = [];
  const polledBuiltinSessions = [];
  const store = new ChatBackgroundStore({
    requestFn: async action => {
      if (action.kind === 'chat_read' && action.id === 't-pin') {
        return {
          kind: 'chat_message',
          message: {
            id: 't-pin',
            state: 'answered',
            detail: '',
            answer: null,
            markdown: '后台生成完成的内容。',
            citations: [],
            followups: ['后续追问一'],
            query_revision: 2,
            can_adjust: false,
            scope_label: '',
          },
        };
      }
      if (action.kind === 'get_builtin_session') {
        polledBuiltinSessions.push(action.session);
        return {
          kind: 'builtin_session',
          session: {
            id: action.session,
            snapshot_revision: 2,
            mode: 'request_approval',
            mode_revision: 1,
            busy: true,
            context_cleared: false,
            approval: null,
            artifacts: [],
            version_choice: null,
            turns: [{ id: 'bt-opt', question: '乐观轮询测试', answer: '流式中…', state: 'responding', citations: [], tool_calls: 0 }],
          },
        };
      }
      if (action.kind === 'save_chat_session') {
        persisted.push(action.session);
        return { kind: 'chat_sessions', sessions: persisted };
      }
      return { kind: 'chat_closed', id: action.id || '', cleanup_pending: false };
    },
    isTauriFn: () => true,
    pollIntervalMs: 60_000,
  });

  store.startExternalTurn({
    sessionId: 's-pin',
    turnId: 't-pin',
    question: '原始问题标题',
    createdAtMs: 1000,
    backendId: 'codex',
    model: 'gpt-5',
    harnessName: 'Codex',
    codexMode: 'request_approval',
    baseItems: [],
  });

  // User renames & pins the session in the sidebar mid-stream!
  store.syncSavedSessionsMetadata([
    {
      id: 's-pin',
      title: '自定义置顶标题',
      custom_title: true,
      pinned: true,
      backend: 'codex',
      model: 'gpt-5',
      updated_at_ms: 1500,
      turns: [],
    },
  ]);

  store.ingestStreamEvent({ kind: 'done', id: 't-pin', session_id: 's-pin', state: 'answered', followups: ['后续追问一'] });
  await new Promise(r => setTimeout(r, 30));

  const savedPin = persisted.find(s => s.id === 's-pin');
  assert.ok(savedPin, 's-pin must auto-save on completion');
  assert.equal(savedPin.title, '自定义置顶标题', 'Auto-save must preserve mid-stream custom title');
  assert.equal(savedPin.custom_title, true, 'Auto-save must preserve custom_title=true');
  assert.equal(savedPin.pinned, true, 'Auto-save must preserve mid-stream pin');

  // 3. Late reject after explicit 停止生成 MUST NOT overwrite 'stopped' -> 'failed'
  store.startExternalTurn({
    sessionId: 's-late',
    turnId: 't-late',
    question: '会被手动停止的问题',
    createdAtMs: 2000,
    backendId: 'pi',
    model: 'gemini-4-neon',
    harnessName: 'Pi CLI',
    codexMode: 'request_approval',
    baseItems: [],
  });
  store.ingestStreamEvent({ kind: 'delta', id: 't-late', session_id: 's-late', text: '已生成片段' });
  store.flushBufferedDeltas();
  store.stopExternalTurn('s-late', 't-late');
  store.failExternalTurn('s-late', 't-late', '晚到的请求失败错误', 'timeout');
  const stoppedEntry = store.getExternalSession('s-late').items[0].entry;
  assert.equal(stoppedEntry.message.state, 'stopped', 'Late failExternalTurn must never clobber explicit stopped state');
  assert.equal(stoppedEntry.message.markdown, '已生成片段');

  // 4. Built-in optimisticPending polls even before session.busy becomes true
  store.startBuiltinPendingTurn({
    sessionId: 'b-opt-1',
    backendSessionId: 'b-opt-1',
    question: '乐观轮询测试',
    model: 'gpt-5',
    adoptedPrefixTurns: [],
    localTurns: [],
    turnTimes: {},
    session: {
      id: 'b-opt-1',
      snapshot_revision: 1,
      mode: 'request_approval',
      mode_revision: 1,
      busy: false,
      context_cleared: false,
      approval: null,
      artifacts: [],
      version_choice: null,
      turns: [],
    },
  });
  await store.pollAllActiveSessions();
  assert.deepEqual(polledBuiltinSessions, ['b-opt-1'], 'pollAllActiveSessions must poll optimisticPending Built-in sessions');

  store.disconnect();
});
