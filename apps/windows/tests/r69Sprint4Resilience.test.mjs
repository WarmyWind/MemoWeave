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
  const out = path.join(cacheDir, `mw-r69-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

function readSrc(relPath) {
  return fs.readFileSync(path.resolve(root, relPath), 'utf8').replace(/\r\n/g, '\n');
}

const visualExportMod = await loadTs('src/features/graph/graphVisualExport.ts');
const smoothRevealMod = await loadTs('src/features/chat/smoothStreamReveal.ts');
const asyncLayoutMod = await loadTs('src/features/graph/useAsyncGraphLayout.ts');
const graphSurfaceMod = await loadTs('src/features/graph/GraphSurface.tsx');
const memoryGraphMod = await loadTs('src/features/graph/MemoryGraphPane.tsx');
const feedbackModalMod = await loadTs('src/features/feedback/FeedbackModal.tsx');
const errorBoundaryMod = await loadTs('src/components/AppErrorBoundary.tsx');
const builtinAnswerMod = await loadTs('src/features/chat/BuiltinAnswer.tsx');

// ---------------------------------------------------------------------------
// 1. P2-10: SVG/PNG XML 1.0 control-char & unpaired surrogate sanitization
// ---------------------------------------------------------------------------
test('R69-1: escapeXml & buildGraphExportSvg strip XML illegal control chars and unpaired surrogates cleanly', () => {
  const dirty = '项目\u0000报告\u000B分页\u000C尾注\u001F\u0008\uFFFE\uFFFF <A&B> "C" \'D\' \uD83D孤立高位 \uDE00孤立低位 🚀';
  const escaped = visualExportMod.escapeXml(dirty);

  // Illegal XML 1.0 control chars & unpaired surrogates MUST be stripped
  assert.ok(!/[\u0000-\u0008\u000B\u000C\u000E-\u001F\uFFFE\uFFFF]/.test(escaped));
  assert.ok(!escaped.includes('\uD83D孤'));
  assert.ok(!escaped.includes('\uDE00孤'));

  // Valid surrogate pair emoji & XML entities MUST be preserved cleanly
  assert.ok(escaped.includes('🚀'));
  assert.ok(escaped.includes('&lt;A&amp;B&gt;'));
  assert.ok(escaped.includes('&quot;C&quot;'));
  assert.ok(escaped.includes('&apos;D&apos;'));
  assert.ok(escaped.includes('项目报告分页尾注'));

  // Full SVG build must contain zero illegal XML 1.0 control bytes
  const nodes = [
    {
      id: 'n1',
      kind: 'document',
      label: 'OCR\x00扫描\x0B文档\x0C\x1F<第一期> & 摘要',
      entity: null,
      source: null,
      revision: null,
      time_label: '2026-04-01',
      availability: 'available',
    },
    {
      id: 'n2',
      kind: 'project',
      label: '织记\uD83D项目🚀',
      entity: null,
      source: null,
      revision: null,
      time_label: null,
      availability: 'available',
    },
  ];
  const edges = [
    {
      id: 'e1',
      from: 'n1',
      to: 'n2',
      relation: 'belongs_to',
      label: '归属\x00\x0B\x0C\x1F关系',
      pending: false,
      count: 1,
    },
  ];
  const positions = new Map([
    ['n1', { x: 0, y: 0 }],
    ['n2', { x: 240, y: 0 }],
  ]);
  const sizes = new Map([
    ['n1', { width: 160, height: 52 }],
    ['n2', { width: 160, height: 52 }],
  ]);

  const built = visualExportMod.buildGraphExportSvg({
    nodes,
    edges,
    positions,
    sizes,
    title: '导出\x00标题\x0B\x0C\x1F <测试>',
    activePath: {
      nodeIds: ['n1', 'n2'],
      edgeKeys: new Set(['e1']),
      steps: [],
      hops: 1,
    },
  });

  assert.ok(built.svg.startsWith('<svg '));
  assert.ok(built.svg.endsWith('</svg>'));
  assert.ok(
    !/[\u0000-\u0008\u000B\u000C\u000E-\u001F\uFFFE\uFFFF]/.test(built.svg),
    'Exported SVG must never contain XML 1.0 illegal control characters',
  );
  assert.ok(built.svg.includes('OCR扫描文档&lt;第一期&gt;'));
  assert.ok(built.svg.includes('织记项目🚀'));
  assert.ok(built.svg.includes('归属关系'));
});

// ---------------------------------------------------------------------------
// 2. P2-10: SmoothStreamRevealer incremental suffix append & rAF stability
// ---------------------------------------------------------------------------
test('R69-2: SmoothStreamRevealer incremental append matches full splitGraphemes across CJK + Emoji ZWJ sequences', () => {
  const full = '织记思考中：你好世界👨‍👩‍👧‍👦，前端工程师👩‍💻正在处理🇨🇳旗帜与café\u0301组合字符！🚀✨';
  const expectedGraphemes = smoothRevealMod.splitGraphemes(full);

  // Stream in adversarial chunks that split CJK, ZWJ sequences, surrogate pairs, combining marks, and flags
  const chunks = [
    '织记',
    '思考中：你好',
    '世界',
    '👨',
    '\u200D',
    '\uD83D',
    '\uDC69',
    '\u200D👧',
    '\u200D👦，前端工程师👩',
    '\u200D💻正在处理🇨',
    '🇳旗帜与cafe',
    '\u0301组合字符！',
    '\uD83D',
    '\uDE80✨',
  ];
  const fullWithCombined = chunks.join('');
  const expectedCombined = smoothRevealMod.splitGraphemes(fullWithCombined);

  const revealer = new smoothRevealMod.SmoothStreamRevealer('', true, true);
  let acc = '';
  for (const chunk of chunks) {
    acc += chunk;
    revealer.update(acc, true, false, true);
    revealer.step(16.67, false);
  }

  // Drain remaining frames step-by-step and confirm grapheme total matches full splitGraphemes
  const finalBeforeDrain = revealer.state;
  assert.equal(
    finalBeforeDrain.totalCount,
    expectedCombined.length,
    'Incremental grapheme count must match full-string splitGraphemes count across CJK + ZWJ + surrogates',
  );

  let guard = 0;
  let frame = revealer.state;
  while (!frame.done && guard < 200) {
    frame = revealer.step(16.67, false);
    guard += 1;
  }
  assert.equal(frame.done, true);
  assert.equal(frame.text, fullWithCombined);
  assert.equal(frame.shownCount, expectedCombined.length);

  // Also test pure CJK/ASCII fast-path continuation matches full splitGraphemes
  const fastRevealer = new smoothRevealMod.SmoothStreamRevealer('', true, true);
  const fastChunks = ['第一段中文', '继续追加内容', ' plus ASCII 123', '，完成。'];
  let fastAcc = '';
  for (const c of fastChunks) {
    fastAcc += c;
    fastRevealer.update(fastAcc, true, false, true);
  }
  assert.equal(fastRevealer.state.totalCount, smoothRevealMod.splitGraphemes(fastAcc).length);
  assert.equal(fastRevealer.snap().text, fastAcc);

  // Sanity check full reference sequence too
  assert.ok(expectedGraphemes.includes('👨‍👩‍👧‍👦'));
  assert.ok(expectedGraphemes.includes('👩‍💻'));

  // Verify useSmoothStreamText does NOT reset lastFrameTsRef on every text prop update
  const smoothSrc = readSrc('src/features/chat/smoothStreamReveal.ts');
  assert.ok(
    smoothSrc.includes('nextText.slice(prevText.length)'),
    'SmoothStreamRevealer.update must slice incremental suffix instead of re-segmenting entire string',
  );
  const effectIdx = smoothSrc.indexOf('const frame = revealer.update(text');
  assert.ok(effectIdx > 0);
  const effectSlice = smoothSrc.slice(effectIdx, effectIdx + 950);
  assert.ok(
    !effectSlice.includes('return cancelRaf;'),
    'useSmoothStreamText effect on [text] must NOT cancel rAF & reset lastFrameTsRef on every token update',
  );
  assert.ok(
    !effectSlice.includes('if (rafRef.current === null) {\n      lastFrameTsRef.current = null;'),
    'useSmoothStreamText must not reset lastFrameTsRef when scheduling continuation rAF',
  );
});

// ---------------------------------------------------------------------------
// 3. P1-25b: >2,000-node cap, safe layout error recovery, list-view layout skip
// ---------------------------------------------------------------------------
test('R69-3: capGraphNodesForLayout caps >2,000 nodes by degree & updated_ms, filters edges, and safeLayoutGraph never throws', () => {
  assert.equal(asyncLayoutMod.MAX_GRAPH_LAYOUT_NODES, 2000);

  // Generate 2,400 nodes with varying degrees and updated_ms
  const total = 2400;
  const nodes = [];
  const edges = [];
  const degreeById = new Map();
  const updatedMsById = new Map();
  for (let i = 0; i < total; i += 1) {
    const id = `n-${String(i).padStart(4, '0')}`;
    nodes.push({ id, kind: 'note', label: `节点 ${i}` });
    // Highest degree on indices 2200..2399; tie-broken by updated_ms on 100..2199
    const deg = i >= 2200 ? 50 + (i - 2200) : i % 5;
    degreeById.set(id, deg);
    updatedMsById.set(id, i * 1000);
    if (i > 0) {
      edges.push({ from: `n-${String(i - 1).padStart(4, '0')}`, to: id, relation: 'related' });
    }
  }

  const capped = asyncLayoutMod.capGraphNodesForLayout(nodes, edges, {
    maxNodes: asyncLayoutMod.MAX_GRAPH_LAYOUT_NODES,
    degreeById,
    updatedMsById,
  });

  assert.equal(capped.truncated, true);
  assert.equal(capped.totalCount, total);
  assert.equal(capped.nodes.length, 2000);

  const keptIds = new Set(capped.nodes.map(n => n.id));
  // Top highest-degree nodes MUST be included
  assert.ok(keptIds.has('n-2399'), 'Highest degree node must be prioritized');
  assert.ok(keptIds.has('n-2200'), 'High degree node must be prioritized');
  // Low-degree oldest node must be trimmed out
  assert.ok(!keptIds.has('n-0000'), 'Lowest degree oldest node should be truncated when >2,000');

  // Every retained edge MUST have both endpoints inside keptIds
  for (const e of capped.edges) {
    assert.ok(keptIds.has(e.from) && keptIds.has(e.to), `Edge ${e.from}->${e.to} must connect retained nodes only`);
  }

  // safeLayoutGraph must catch any layoutGraph exception cleanly without throwing
  const safeFail = asyncLayoutMod.safeLayoutGraph(
    nodes.slice(0, 5),
    edges.slice(0, 4),
    undefined,
    'focus',
    1.6,
    () => {
      throw new Error('simulated layout overflow');
    },
  );
  assert.equal(safeFail.layout, asyncLayoutMod.EMPTY_LAYOUT);
  assert.equal(safeFail.error, 'simulated layout overflow');

  // Verify useAsyncGraphLayout wraps all fallback paths with safeLayoutGraph & skips when disabled
  const asyncLayoutSrc = readSrc('src/features/graph/useAsyncGraphLayout.ts');
  assert.ok(!asyncLayoutSrc.includes('= layoutGraph('), 'useAsyncGraphLayout must route all direct layoutGraph calls through safeLayoutGraph');
  assert.match(asyncLayoutSrc, /enabled\s*=\s*true/);
  assert.match(asyncLayoutSrc, /return\s*\{\s*layout:\s*EMPTY_LAYOUT,\s*computing:\s*false,\s*error:\s*null\s*\}/);

  // Verify MemoryGraphPane skips layout on list view, caps canvas nodes, and shows Precision Aero truncation notice
  const graphPaneSrc = readSrc('src/features/graph/MemoryGraphPane.tsx');
  assert.ok(graphPaneSrc.includes('capGraphNodesForLayout('), 'MemoryGraphPane must cap canvas nodes before layout');
  assert.ok(graphPaneSrc.includes('MAX_GRAPH_LAYOUT_NODES'), 'MemoryGraphPane must use MAX_GRAPH_LAYOUT_NODES');
  assert.ok(graphPaneSrc.includes('isList ? EMPTY_GRAPH_NODES : nodes'), 'MemoryGraphPane must pass empty nodes to useAsyncGraphLayout when topTab === list');
  assert.ok(
    graphPaneSrc.includes('已优先展示前 2,000 个核心节点，请通过筛选或搜索查看其余内容'),
    'MemoryGraphPane must render calm Precision Aero truncation notice banner',
  );
  // Lazy cluster hull / visual export optimization
  assert.ok(
    graphPaneSrc.includes('(!showClusterHulls && !layoutMenuOpen && !exportOpen)'),
    'MemoryGraphPane must skip computeClusterHulls when hulls/layout-menu/export-modal are all closed',
  );
  assert.ok(
    graphPaneSrc.includes('exportOpen ? buildCurrentVisualExportData() : null'),
    'MemoryGraphPane must compute visualExportData lazily only when export modal is open or handler runs',
  );
});

// ---------------------------------------------------------------------------
// 4. P1-25a & P2-10: ChatPane sessionEpochRef guards & Chat memoization
// ---------------------------------------------------------------------------
test('R69-4: ChatPane guards every submitPrompt await & deleteTurnById undo with sessionEpochRef and stabilizes memo callbacks', () => {
  const chatSrc = readSrc('src/features/chat/ChatPane.tsx');

  // sessionEpochRef lifecycle
  assert.ok(chatSrc.includes('const sessionEpochRef = useRef(0);'), 'ChatPane must declare sessionEpochRef');
  const startNewIdx = chatSrc.indexOf('function startNewSession(');
  const openSavedIdx = chatSrc.indexOf('function openSavedSession(');
  assert.ok(startNewIdx > 0 && openSavedIdx > 0);
  assert.ok(
    chatSrc.slice(startNewIdx, startNewIdx + 240).includes('sessionEpochRef.current += 1;'),
    'startNewSession must increment sessionEpochRef',
  );
  const openSavedBlock = chatSrc.slice(openSavedIdx, openSavedIdx + 1200);
  assert.ok(openSavedBlock.includes('sessionEpochRef.current += 1;'), 'openSavedSession must increment sessionEpochRef');
  assert.ok(openSavedBlock.includes('setSubmitting(false);'), 'openSavedSession must reset setSubmitting(false)');

  // submitPrompt epoch guards across every await, orphaned chat_close, catch, and finally
  const submitIdx = chatSrc.indexOf('async function submitPrompt(');
  assert.ok(submitIdx > 0);
  const submitEndIdx = chatSrc.indexOf('const submitPromptRef =', submitIdx);
  const submitBlock = chatSrc.slice(submitIdx, submitEndIdx > submitIdx ? submitEndIdx : submitIdx + 8000);
  assert.ok(submitBlock.includes('const originEpoch = sessionEpochRef.current;'));
  const epochChecks = submitBlock.match(/sessionEpochRef\.current\s*!==\s*originEpoch/g) ?? [];
  assert.ok(
    epochChecks.length >= 5,
    `submitPrompt must guard after every await & catch (found ${epochChecks.length} checks)`,
  );
  assert.ok(
    submitBlock.includes('chatBackgroundStore.markExternalTurnAccepted(originSessionId, id)'),
    'submitPrompt must hand off accepted turns to chatBackgroundStore without aborting on session/view switch',
  );
  assert.ok(
    !submitBlock.includes("kind: 'chat_close'"),
    'submitPrompt must never abort an accepted turn with chat_close when user switches views/sessions',
  );
  assert.ok(
    submitBlock.includes('if (mounted.current && sessionEpochRef.current === originEpoch) setSubmitting(false);'),
    'submitPrompt finally must only reset submitting when epoch still matches',
  );

  // deleteTurnById undo toast epoch guard
  const deleteIdx = chatSrc.indexOf('const deleteTurnById = useCallback(');
  assert.ok(deleteIdx > 0, 'deleteTurnById must be stabilized with useCallback');
  const deleteBlock = chatSrc.slice(deleteIdx, deleteIdx + 900);
  assert.ok(deleteBlock.includes('const originEpoch = sessionEpochRef.current;'));
  assert.ok(
    deleteBlock.includes('if (!mounted.current || sessionEpochRef.current !== originEpoch) return;'),
    'deleteTurnById undo callback must abort restore if session switched',
  );

  // ChatPane memoization
  assert.ok(chatSrc.includes('const phases = useMemo(() => phaseLabels(harnessName), [harnessName]);'));
  assert.ok(chatSrc.includes('const regenerateTurn = useCallback('));
  assert.ok(chatSrc.includes('const toggleSources = useCallback('));
  assert.ok(chatSrc.includes('const handleDecideApproval = useCallback('));
  assert.ok(chatSrc.includes('onDecideApproval={handleDecideApproval}'));

  // BuiltinChatPane & BuiltinAnswer memoization
  const builtinChatSrc = readSrc('src/features/chat/BuiltinChatPane.tsx');
  assert.ok(builtinChatSrc.includes('const toggleSources = useCallback('));
  assert.ok(builtinChatSrc.includes('const handleLiveSendPrompt = useCallback('));
  assert.ok(builtinChatSrc.includes('const handleLiveRetryTurn = useCallback('));
  assert.ok(builtinChatSrc.includes('onSendPrompt={handleLiveSendPrompt}'));
  assert.ok(builtinChatSrc.includes('onRetryTurn={handleLiveRetryTurn}'));

  const builtinAnswerSrc = readSrc('src/features/chat/BuiltinAnswer.tsx');
  assert.ok(builtinAnswerSrc.includes('const REMARK_PLUGINS = [remarkGfm];'));
  assert.ok(builtinAnswerSrc.includes('const onOpenCitationRef = useRef(onOpenCitation);'));
  assert.ok(builtinAnswerSrc.includes('const stableOpenCitation = useCallback('));
  assert.ok(builtinAnswerSrc.includes('const MarkdownBody = memo('));

  // BuiltinAnswer SSR sanity check (zero regressions)
  const answerHtml = renderToStaticMarkup(
    createElement(builtinAnswerMod.BuiltinAnswer, {
      text: '已核验结论 [S1]',
      citations: [{ id: 'S1', label: '周报.md', text: '测试摘要', source_kind: 'document' }],
      onOpenCitation: () => {},
    }),
  );
  assert.ok(answerHtml.includes('已核验结论'));
  assert.ok(answerHtml.includes('data-citation-id="S1"'));
});

// ---------------------------------------------------------------------------
// 5. P1-25c & P2-10: Structural Graph Fit Key, Polling Guards, Modal Escape, ErrorBoundary
// ---------------------------------------------------------------------------
test('R69-5: Structural Graph fit key, single-flight polling, Modal Escape, ConversationPane rerunPending & AppErrorBoundary', () => {
  // GraphSurface structural fit key decoupled from raw nodes array identity & order
  const nodesA = [{ id: 'b' }, { id: 'a' }, { id: 'c' }];
  const nodesACloneReordered = [{ id: 'c' }, { id: 'a' }, { id: 'b' }];
  const nodesB = [{ id: 'a' }, { id: 'b' }, { id: 'c' }, { id: 'd' }];

  const key1 = graphSurfaceMod.buildGraphStructuralFitKey('focus', 'a', nodesA, 'active:all:none:1:core');
  const key2 = graphSurfaceMod.buildGraphStructuralFitKey('focus', 'a', nodesACloneReordered, 'active:all:none:1:core');
  assert.equal(key1, key2, 'Same node IDs in a fresh array must produce the identical structural fit key');

  const keyModeSwitch = graphSurfaceMod.buildGraphStructuralFitKey('flow', 'a', nodesA, 'active:all:none:1:core');
  const keyCenterSwitch = graphSurfaceMod.buildGraphStructuralFitKey('focus', 'b', nodesA, 'active:all:none:1:core');
  const keyScopeSwitch = graphSurfaceMod.buildGraphStructuralFitKey('focus', 'a', nodesA, 'active:all:none:2:a');
  const keyNodeAdded = graphSurfaceMod.buildGraphStructuralFitKey('focus', 'a', nodesB, 'active:all:none:1:core');
  assert.notEqual(key1, keyModeSwitch, 'Layout mode switch must change fit key');
  assert.notEqual(key1, keyCenterSwitch, 'Center switch must change fit key');
  assert.notEqual(key1, keyScopeSwitch, 'Scope switch must change fit key');
  assert.notEqual(key1, keyNodeAdded, 'Real node-set change must change fit key');

  // GraphSurface decouples auto-fit from raw nodes array AND decouples routedEdges from cam
  const graphSurfaceSrc = readSrc('src/features/graph/GraphSurface.tsx');
  assert.ok(graphSurfaceSrc.includes('const structuralFitKey = useMemo('));
  assert.ok(graphSurfaceSrc.includes('if (lastFittedKeyRef.current === structuralFitKey) return;'));
  assert.ok(graphSurfaceSrc.includes('const routedEdgeById = useMemo('));
  const routedMapIdx = graphSurfaceSrc.indexOf('const routedEdgeById = useMemo(');
  const routedEdgesIdx = graphSurfaceSrc.indexOf('const routedEdges = useMemo(');
  assert.ok(routedMapIdx > 0 && routedEdgesIdx > routedMapIdx);
  const routedMapBlock = graphSurfaceSrc.slice(routedMapIdx, routedEdgesIdx);
  assert.ok(!routedMapBlock.includes('culled.visibleEdges'), 'routedEdgeById must NOT depend on culled.visibleEdges / cam');
  assert.ok(
    graphSurfaceSrc.slice(routedEdgesIdx, routedEdgesIdx + 500).includes('routedEdgeById.get(edge.id)'),
    'routedEdges must slice/lookup from routedEdgeById over culled.visibleEdges',
  );

  // MemoryGraphPane snapshot digest deduplication & polling guards
  const baseSnap = {
    nodes: [
      { id: 'n1', kind: 'project', label: 'A', summary: 's', tags: [], aliases: [], verified: true, archived: false, origin: 'system', availability: 'available', evidence_count: 2, matched: false, updated_ms: 100 },
    ],
    edges: [
      { id: 'e1', from: 'n1', to: 'n1', relation: 'r', relation_label: '关联', status: 'verified', evidence_key: 'k', count: 1, origin: 'system' },
    ],
    matched_ids: [],
    total_active_nodes: 1,
    total_archived_nodes: 0,
    duplicate_groups_count: 0,
  };
  const identicalCopy = structuredClone(baseSnap);
  const modifiedVerified = structuredClone(baseSnap);
  modifiedVerified.nodes[0].verified = false;
  const modifiedUpdated = structuredClone(baseSnap);
  modifiedUpdated.nodes[0].updated_ms = 200;

  assert.equal(
    memoryGraphMod.buildGraphSnapshotDigest(baseSnap),
    memoryGraphMod.buildGraphSnapshotDigest(identicalCopy),
    'Identical graph snapshot copies must produce the exact same digest',
  );
  assert.notEqual(
    memoryGraphMod.buildGraphSnapshotDigest(baseSnap),
    memoryGraphMod.buildGraphSnapshotDigest(modifiedVerified),
    'Changing verified state must invalidate snapshot digest',
  );
  assert.notEqual(
    memoryGraphMod.buildGraphSnapshotDigest(baseSnap),
    memoryGraphMod.buildGraphSnapshotDigest(modifiedUpdated),
    'Changing updated_ms must invalidate snapshot digest',
  );

  // Polling single-flight + rerunPending + fetchSeq guards in MemoryGraphPane & ExternalAgentsPane
  const graphPaneSrc = readSrc('src/features/graph/MemoryGraphPane.tsx');
  assert.ok(graphPaneSrc.includes('let inFlight = false;'));
  assert.ok(graphPaneSrc.includes('let rerunPending = false;'));
  assert.ok(graphPaneSrc.includes('let fetchSeq = 0;'));
  assert.ok(graphPaneSrc.includes('const seq = ++fetchSeq;'));
  assert.ok(graphPaneSrc.includes('seq !== fetchSeq'));

  const extAgentsSrc = readSrc('src/features/settings/ExternalAgentsPane.tsx');
  assert.ok(extAgentsSrc.includes('let inFlight = false;'));
  assert.ok(extAgentsSrc.includes('let rerunPending = false;'));
  assert.ok(extAgentsSrc.includes('let fetchSeq = 0;'));
  assert.ok(extAgentsSrc.includes('const seq = ++fetchSeq;'));
  assert.ok(extAgentsSrc.includes('seq !== fetchSeq'));

  // ConversationPane rerunPending guard
  const convSrc = readSrc('src/features/chat/ConversationPane.tsx');
  assert.ok(convSrc.includes('let rerunPending = false;'));
  assert.ok(convSrc.includes('if (inFlight) {\n        rerunPending = true;\n        return;\n      }'));
  assert.ok(convSrc.includes('if (rerunPending) {\n            rerunPending = false;\n            void read();'));

  // FeedbackModal carries aria-modal="true" (and renders empty when closed so it never traps Escape)
  const feedbackSrc = readSrc('src/features/feedback/FeedbackModal.tsx');
  assert.ok(feedbackSrc.includes('aria-modal="true"'));
  const closedFeedbackHtml = renderToStaticMarkup(
    createElement(feedbackModalMod.FeedbackModal, {
      open: false,
      onClose: () => {},
      diagnosticsInput: {},
    }),
  );
  assert.equal(closedFeedbackHtml, '', 'Closed FeedbackModal must not leave hidden aria-modal dialog in DOM');
  const openFeedbackHtml = renderToStaticMarkup(
    createElement(feedbackModalMod.FeedbackModal, {
      open: true,
      onClose: () => {},
      diagnosticsInput: { appVersion: '0.1.70' },
    }),
  );
  assert.ok(openFeedbackHtml.includes('aria-modal="true"'), 'Open FeedbackModal must include aria-modal="true"');

  // SettingsWorkspace checks dialog[open] before closing on Escape
  const settingsSrc = readSrc('src/features/settings/SettingsWorkspace.tsx');
  assert.ok(
    settingsSrc.includes("document.querySelector('dialog[open], [aria-modal=\"true\"]')"),
    'SettingsWorkspace Escape handler must check dialog[open] as well as [aria-modal="true"]',
  );

  // AppErrorBoundary wired in main.tsx & renders Precision Aero recovery card with 重新加载界面
  const mainSrc = readSrc('src/main.tsx');
  assert.ok(mainSrc.includes('AppErrorBoundary'), 'main.tsx must import and wire AppErrorBoundary');
  assert.ok(mainSrc.includes('<AppErrorBoundary><App/></AppErrorBoundary>'), 'main.tsx must wrap <App/> inside <AppErrorBoundary>');

  const boundary = new errorBoundaryMod.AppErrorBoundary({ children: null });
  const derived = errorBoundaryMod.AppErrorBoundary.getDerivedStateFromError(new Error('boom'));
  assert.equal(derived.hasError, true);
  boundary.state = derived;
  const fallbackHtml = renderToStaticMarkup(boundary.render());
  assert.ok(fallbackHtml.includes('data-testid="app-error-boundary"'));
  assert.ok(fallbackHtml.includes('重新加载界面'));
  assert.ok(fallbackHtml.includes('你的本地记忆与工作数据均已安全保存'));
});
