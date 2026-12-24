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
    `mw-r49-${path.basename(relPath)}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 6)}.mjs`,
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

const pathFinderMod = await loadTs('src/features/graph/graphPathFinder.ts');
const clusterCollapseMod = await loadTs('src/features/graph/graphClusterCollapse.ts');
const edgeGeometryMod = await loadTs('src/features/graph/edgeGeometry.ts');
const visualExportMod = await loadTs('src/features/graph/graphVisualExport.ts');
const quickSearchMod = await loadTs('src/features/search/quickSearchHelpers.ts');
const backlinksMod = await loadTs('src/features/graph/NodeBacklinksSection.tsx');
const kbHealthMod = await loadTs('src/features/graph/KbHealthPanel.tsx');
const watchedFoldersMod = await loadTs('src/features/settings/WatchedFoldersCard.tsx');
const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');
const audioHelpersMod = await loadTs('src/features/audio/audioHelpers.ts');
const liveMeterMod = await loadTs('src/features/audio/LiveAudioMeterBar.tsx');
const audioEnhancementsMod = await loadTs('src/features/events/AudioRecordEnhancements.tsx');

// ---------------------------------------------------------------------------
// Pillar 1.1: Shortest Path Finder (2-hop, disconnected null, cycle resilience)
// ---------------------------------------------------------------------------
test('Pillar 1: graphPathFinder solves 2-hop shortest paths, handles cycles, and returns null when disconnected', () => {
  const nodes = [
    { id: 'person:he', label: '何志远' },
    { id: 'proj:star', label: '星桥迁移方案' },
    { id: 'topic:xuanwu', label: '玄武冷备集群' },
    { id: 'doc:long1', label: '长路径节点1' },
    { id: 'doc:long2', label: '长路径节点2' },
    { id: 'island:1', label: '孤立文档' },
  ];
  const edges = [
    { id: 'e1', from: 'person:he', to: 'proj:star', relation_label: '负责' },
    { id: 'e2', from: 'proj:star', to: 'topic:xuanwu', relation_label: '关联' },
    // Longer cyclic detour between person:he and topic:xuanwu
    { id: 'e3', from: 'person:he', to: 'doc:long1', relation_label: '撰写' },
    { id: 'e4', from: 'doc:long1', to: 'doc:long2', relation_label: '引用' },
    { id: 'e5', from: 'doc:long2', to: 'topic:xuanwu', relation_label: '涉及' },
    { id: 'e6', from: 'doc:long2', to: 'person:he', relation_label: '闭环' },
  ];

  const shortest = pathFinderMod.findShortestGraphPath(nodes, edges, 'person:he', 'topic:xuanwu');
  assert.ok(shortest, 'Shortest path must be found');
  assert.equal(shortest.hops, 2);
  assert.deepEqual(shortest.nodeIds, ['person:he', 'proj:star', 'topic:xuanwu']);
  assert.equal(shortest.steps.length, 2);
  assert.equal(shortest.steps[0].fromLabel, '何志远');
  assert.equal(shortest.steps[0].relationLabel, '负责');
  assert.equal(shortest.steps[0].toLabel, '星桥迁移方案');
  assert.equal(shortest.steps[1].relationLabel, '关联');
  assert.equal(shortest.steps[1].toLabel, '玄武冷备集群');
  assert.ok(shortest.edgeKeys.has('e1'));
  assert.ok(shortest.edgeKeys.has(pathFinderMod.canonicalEdgeKey('proj:star', 'topic:xuanwu')));

  // Disconnected node returns null cleanly
  const disconnected = pathFinderMod.findShortestGraphPath(nodes, edges, 'person:he', 'island:1');
  assert.equal(disconnected, null);

  // Self path returns 0 hops
  const selfPath = pathFinderMod.findShortestGraphPath(nodes, edges, 'person:he', 'person:he');
  assert.equal(selfPath?.hops, 0);
  assert.deepEqual(selfPath?.nodeIds, ['person:he']);
});

// ---------------------------------------------------------------------------
// Pillar 1.2: Collapsible Project Clusters (folding, +N counts, edge redirection)
// ---------------------------------------------------------------------------
test('Pillar 1: graphClusterCollapse folds affiliated children, tracks +N counts, and redirects cross-project edges', () => {
  const nodes = [
    { id: 'pA', kind: 'project', label: '项目A' },
    { id: 'dA1', kind: 'document', label: 'A方案', project_id: 'pA' },
    { id: 'dA2', kind: 'decision', label: 'A决策' }, // affiliated via belongs_to edge
    { id: 'pB', kind: 'project', label: '项目B' },
    { id: 'dB1', kind: 'document', label: 'B架构', project_id: 'pB' },
    { id: 'person:lin', kind: 'person', label: '林青' },
  ];
  const edges = [
    { from: 'dA1', to: 'pA', relation: 'part_of' },
    { from: 'dA2', to: 'pA', relation: 'belongs_to' },
    { from: 'dA1', to: 'dA2', relation: 'related_to' }, // internal to pA -> dropped on collapse
    { from: 'dA1', to: 'person:lin', relation: 'owner' }, // external -> redirected to pA <-> person:lin
    { from: 'dA2', to: 'dB1', relation: 'depends_on' }, // cross-project -> redirected to pA <-> dB1
    { from: 'dB1', to: 'pB', relation: 'part_of' },
  ];

  const expanded = clusterCollapseMod.applyCollapsedClusters(nodes, edges, new Set());
  assert.equal(expanded.nodes.length, 6);
  assert.equal(expanded.collapsibleCounts.get('pA'), 2);
  assert.equal(expanded.collapsedCounts.size, 0);

  const collapsedA = clusterCollapseMod.applyCollapsedClusters(nodes, edges, new Set(['pA']));
  assert.equal(collapsedA.collapsedCounts.get('pA'), 2);
  assert.deepEqual(
    collapsedA.nodes.map(n => n.id).sort(),
    ['dB1', 'pA', 'pB', 'person:lin'],
  );
  // Internal edges inside pA are gone; cross-project edges redirected cleanly onto pA
  assert.ok(
    collapsedA.edges.some(e => e.from === 'pA' && e.to === 'person:lin'),
    'Child->Person edge must redirect to collapsed Project pA',
  );
  assert.ok(
    collapsedA.edges.some(e => e.from === 'pA' && e.to === 'dB1'),
    'Cross-project Child->Child edge must redirect to pA -> dB1',
  );
  assert.ok(
    !collapsedA.edges.some(e => e.from === 'dA1' || e.to === 'dA1' || e.from === 'dA2' || e.to === 'dA2'),
    'Hidden child IDs must not linger in redirected edges',
  );
});

// ---------------------------------------------------------------------------
// R49-01 Regression: Seeded 星桥迁移方案 Cluster (participant + depends_on)
// ---------------------------------------------------------------------------
test('R49-01: 星桥迁移方案 + 何志远 (participant) + 玄武冷备集群 (depends_on) computes collapsibleCounts === 2 and folds cleanly', () => {
  const projectId = 'entity:project:星桥迁移方案';
  const topicId = 'entity:topic:玄武冷备集群';
  const personId = 'entity:person:何志远';
  const otherProjId = 'entity:project:其他项目';
  const sharedPersonId = 'entity:person:跨项目顾问';

  const nodes = [
    { id: projectId, kind: 'project', label: '星桥迁移方案' },
    { id: topicId, kind: 'topic', label: '玄武冷备集群', project_id: projectId },
    { id: personId, kind: 'person', label: '何志远', project_id: null },
    { id: otherProjId, kind: 'project', label: '其他项目' },
    { id: sharedPersonId, kind: 'person', label: '跨项目顾问', project_id: null },
  ];
  const edges = [
    { from: personId, to: projectId, relation: 'participant' },
    { from: projectId, to: topicId, relation: 'depends_on' },
    // Project-to-project link must NEVER collapse another project node
    { from: projectId, to: otherProjId, relation: 'depends_on' },
    // Person participating in two visible projects stays visible as cross-project bridge
    { from: sharedPersonId, to: projectId, relation: 'participant' },
    { from: sharedPersonId, to: otherProjId, relation: 'participant' },
  ];

  // Even without explicit project_id on topic, depends_on + participant alone yields 2
  const nodesWithoutExplicitProjectId = nodes.map(n => ({ ...n, project_id: null }));
  const expandedByEdgesOnly = clusterCollapseMod.applyCollapsedClusters(
    nodesWithoutExplicitProjectId,
    edges,
    new Set(),
  );
  assert.equal(expandedByEdgesOnly.collapsibleCounts.get(projectId), 2);

  // Full seeded case (explicit project_id on 玄武冷备集群 + participant edge on 何志远)
  const expanded = clusterCollapseMod.applyCollapsedClusters(nodes, edges, new Set());
  assert.equal(expanded.collapsibleCounts.get(projectId), 2);
  assert.equal(expanded.collapsedCounts.size, 0);

  const folded = clusterCollapseMod.applyCollapsedClusters(nodes, edges, new Set([projectId]));
  assert.equal(folded.collapsedCounts.get(projectId), 2);
  assert.ok(folded.hiddenNodeIds.has(topicId), '玄武冷备集群 must be hidden when folded');
  assert.ok(folded.hiddenNodeIds.has(personId), '何志远 must be hidden when folded');
  assert.ok(!folded.hiddenNodeIds.has(projectId), '星桥迁移方案 project card must stay visible');
  assert.ok(!folded.hiddenNodeIds.has(otherProjId), 'Other project node must never be collapsed');
  assert.ok(!folded.hiddenNodeIds.has(sharedPersonId), 'Cross-project bridge node must stay visible');
  assert.deepEqual(
    folded.nodes.map(n => n.id).sort(),
    [sharedPersonId, otherProjId, projectId].sort(),
  );
});

// ---------------------------------------------------------------------------
// Pillar 1.3: Visual Graph Export (valid SVG output with hulls, edges, nodes, watermark)
// ---------------------------------------------------------------------------
test('Pillar 1: graphVisualExport builds valid vector SVG containing hulls, curved edges, nodes, and watermark', () => {
  const nodes = [
    { id: 'p1', kind: 'project', label: '星桥 <Q4> & 迁移', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
    { id: 'u1', kind: 'person', label: '何志远', entity: null, source: null, revision: null, time_label: null, availability: 'available' },
  ];
  const edges = [
    { id: 'e1', from: 'u1', to: 'p1', primaryRelation: 'owner', count: 1, pending: false, isWorkLink: true, label: '负责', rawEdges: [] },
  ];
  const positions = new Map([
    ['p1', { x: 0, y: 0 }],
    ['u1', { x: 240, y: 80 }],
  ]);
  const sizes = new Map([
    ['p1', { width: 168, height: 56 }],
    ['u1', { width: 140, height: 48 }],
  ]);
  const hulls = [
    { id: 'p1', title: '星桥集群', x: -110, y: -60, width: 420, height: 220, nodeIds: ['p1', 'u1'], count: 2, tintIndex: 0, color: '#0F766E' },
  ];

  const built = visualExportMod.buildGraphExportSvg({
    nodes,
    edges,
    positions,
    sizes,
    hulls,
    title: '季度汇报图谱',
    dark: false,
  });

  assert.ok(built.width > 400);
  assert.ok(built.height > 200);
  assert.ok(built.svg.startsWith('<svg xmlns="http://www.w3.org/2000/svg"'));
  assert.ok(built.svg.endsWith('</svg>'));
  assert.ok(built.svg.includes('季度汇报图谱'));
  assert.ok(built.svg.includes('星桥 &lt;Q4&gt; &amp; 迁移'), 'XML entities must be escaped');
  assert.ok(built.svg.includes('何志远'));
  assert.ok(built.svg.includes('星桥集群 (2)'));
  assert.ok(built.svg.includes('<path d="M '));
  assert.ok(built.svg.includes('Generated locally by 织记 MemoWeave'));
});

// ---------------------------------------------------------------------------
// Pillar 2.1: QuickSearch Source-Type Filter Logic & Shift+Enter Prompts
// ---------------------------------------------------------------------------
test('Pillar 2: QuickSearch source-type filters partition results accurately and support Shift+Enter on every item kind', () => {
  const sampleResults = {
    query: '星桥',
    semantic_used: true,
    elapsed_ms: 8,
    entities: [
      { id: 'n1', node_id: 'n1', kind: 'project', label: '星桥项目', summary: '核心迁移计划', aliases: [], tags: [], archived: false, target_view: 'graph' },
      { id: 'n2', node_id: 'n2', kind: 'document', label: '星桥方案.docx', summary: '导入文档', aliases: [], tags: [], archived: false, target_view: 'graph' },
    ],
    tasks: [
      { id: 't1', title: '确认星桥上线窗口', state: 'pending', due_original: '周五' },
    ],
    events: [
      { id: 'ev1', title: '星桥语音会议录音', detail: '麦克风语音转写纪要', occurred_at: '2026-12-20T10:00:00Z' },
      { id: 'ev2', title: '导入文档：星桥排期.pdf', detail: '文档解析完成', occurred_at: '2026-12-20T11:00:00Z' },
    ],
    facts: [
      { id: 'f1', predicate: '负责人', summary: '何志远负责星桥', state: 'user_confirmed' },
    ],
    evidence: [
      {
        source: { device_id: 'd', stream_id: 's1', sequence: 1 },
        source_label: '麦克风录音转写',
        exact_text: '星桥下周二灰度发布',
        retrievers: ['fulltext'],
        score: 0.92,
        event_id: 'ev1',
        occurred_at: '2026-12-20T10:00:00Z',
      },
      {
        source: { device_id: 'd', stream_id: 's2', sequence: 2 },
        source_label: '星桥架构设计.pdf',
        exact_text: '冷备切换 RTO 小于 3 分钟',
        retrievers: ['semantic'],
        score: 0.88,
        event_id: 'ev2',
        occurred_at: '2026-12-20T11:00:00Z',
      },
    ],
  };

  assert.equal(quickSearchMod.filterQuickSearchResults(sampleResults, 'all').total, 8);
  const graphOnly = quickSearchMod.filterQuickSearchResults(sampleResults, 'graph');
  assert.equal(graphOnly.entities.length, 2);
  assert.equal(graphOnly.facts.length, 1);
  assert.equal(graphOnly.tasks.length, 0);

  const voiceOnly = quickSearchMod.filterQuickSearchResults(sampleResults, 'voice');
  assert.equal(voiceOnly.events.length, 1);
  assert.equal(voiceOnly.evidence.length, 1);
  assert.equal(voiceOnly.events[0].id, 'ev1');

  const docOnly = quickSearchMod.filterQuickSearchResults(sampleResults, 'document');
  assert.equal(docOnly.entities.length, 1);
  assert.equal(docOnly.events.length, 1);
  assert.equal(docOnly.evidence.length, 1);

  assert.equal(quickSearchMod.filterQuickSearchResults(sampleResults, 'task').tasks.length, 1);
  assert.equal(quickSearchMod.filterQuickSearchResults(sampleResults, 'evidence').evidence.length, 2);

  // Shift+Enter prompt builders work for all 5 item kinds
  assert.ok(quickSearchMod.buildAskPromptForEntity(sampleResults.entities[0]).includes('星桥项目'));
  assert.ok(quickSearchMod.buildAskPromptForTask(sampleResults.tasks[0]).includes('确认星桥上线窗口'));
  assert.ok(quickSearchMod.buildAskPromptForEvent(sampleResults.events[0]).includes('星桥语音会议录音'));
  assert.ok(quickSearchMod.buildAskPromptForFact(sampleResults.facts[0]).includes('负责人'));
  assert.ok(quickSearchMod.buildAskPromptForEvidence(sampleResults.evidence[0]).includes('星桥下周二灰度发布'));

  const modalSrc = fs.readFileSync(path.join(root, 'src/features/search/QuickSearchModal.tsx'), 'utf8');
  assert.ok(modalSrc.includes('↵ 打开'));
  assert.ok(modalSrc.includes('Shift+↵ 带入对话'));
  assert.ok(modalSrc.includes('Esc 关闭'));
});

// ---------------------------------------------------------------------------
// Pillar 2.2: NodeBacklinksSection & KbHealthPanel SSR
// ---------------------------------------------------------------------------
test('Pillar 2: NodeBacklinksSection renders backlinks & unlinked mentions with 1-click link CTA', () => {
  const html = renderToStaticMarkup(
    createElement(backlinksMod.NodeBacklinksSection, {
      nodeId: 'proj:star',
      epochKey: '1:1',
      onSelectPeer: () => {},
      onEvent: () => {},
      onMutated: () => {},
      initialData: {
        backlinks: [
          {
            source_kind: 'timeline',
            id: 'tl-1',
            title: '周一架构评审会',
            relation_label: '关联项目',
            excerpt: '确认星桥迁移方案在月底前冻结接口。',
            date_hint: '2026-12-20',
          },
        ],
        unlinked_mentions: [
          {
            target_kind: 'timeline',
            target_id: 'tl-2',
            title: '走廊语音备忘',
            matched_term: '星桥',
            excerpt: '刚才提到星桥需要提前准备玄武压测脚本。',
            date_hint: '2026-12-21',
          },
        ],
      },
    }),
  );

  assert.ok(html.includes('反向引用 (1)'));
  assert.ok(html.includes('周一架构评审会'));
  assert.ok(html.includes('潜在未链接提及 (1)'));
  assert.ok(html.includes('提及：星桥'));
  assert.ok(html.includes('一键关联'));
  assert.ok(html.includes('data-testid="kb-link-mention-btn"'));
});

test('Pillar 2: KbHealthPanel renders health score, totals, orphans CTA, top hubs, duplicates CTA, and watched folders', () => {
  const html = renderToStaticMarkup(
    createElement(kbHealthMod.KbHealthPanel, {
      connected: true,
      epochKey: '1:1',
      onLocateOrphans: () => {},
      onFocusNode: () => {},
      onOpenCurate: () => {},
      onOpenWatchedFolders: () => {},
      initialReport: {
        total_nodes: 42,
        total_edges: 68,
        total_projects: 5,
        total_documents: 18,
        total_people: 8,
        total_audio_records: 6,
        orphan_count: 3,
        orphan_rate: 0.07,
        orphan_nodes: [{ id: 'o1', title: '草稿备忘', kind: 'note' }],
        top_hubs: [
          { id: 'p1', title: '星桥迁移项目', kind: 'project', degree: 14 },
          { id: 'u1', title: '何志远', kind: 'person', degree: 9 },
        ],
        unlinked_mention_opportunities: 4,
        duplicate_title_groups: [
          { normalized_title: '星桥', node_ids: ['p1', 'p2'], titles: ['星桥', '星桥项目'] },
        ],
        pending_audio_attributions: 1,
        watched_folder_count: 2,
        health_score: 88,
      },
    }),
  );

  assert.ok(html.includes('知识库体检'));
  assert.ok(html.includes('健康分 88 / 100'));
  assert.ok(html.includes('项目 5'));
  assert.ok(html.includes('文档 18'));
  assert.ok(html.includes('人物 8'));
  assert.ok(html.includes('语音 6'));
  assert.ok(html.includes('关系 68'));
  assert.ok(html.includes('孤立节点 (3)'));
  assert.ok(html.includes('定位孤立节点'));
  assert.ok(html.includes('星桥迁移项目'));
  assert.ok(html.includes('未链接提及机会 (4)'));
  assert.ok(html.includes('同名重复组 (1)'));
  assert.ok(html.includes('去重梳理'));
  assert.ok(html.includes('监控目录 (2)'));
});

// ---------------------------------------------------------------------------
// Pillar 2.3: WatchedFoldersCard SSR & Settings Search Registration
// ---------------------------------------------------------------------------
test('Pillar 2: WatchedFoldersCard renders empty & populated states and registers in Settings search', () => {
  const emptyHtml = renderToStaticMarkup(
    createElement(watchedFoldersMod.WatchedFoldersCard, {
      connected: true,
      refreshRevision: 1,
      initialFolders: [],
    }),
  );
  assert.ok(emptyHtml.includes('监控工作目录'));
  assert.ok(emptyHtml.includes('尚未注册任何监控目录'));
  assert.ok(emptyHtml.includes('添加监控目录'));

  const populatedHtml = renderToStaticMarkup(
    createElement(watchedFoldersMod.WatchedFoldersCard, {
      connected: true,
      refreshRevision: 1,
      initialFolders: [
        {
          id: 'wf-1',
          path: 'D:\\Work\\ProjectAlpha',
          name: 'ProjectAlpha',
          auto_parse_new: true,
          large_file_threshold_mb: 100,
          last_scan_ms: 1735000000000,
          last_added: 3,
          last_modified: 1,
          last_removed: 0,
          total_tracked_files: 28,
          created_at: 1734000000000,
        },
      ],
    }),
  );
  assert.ok(populatedHtml.includes('ProjectAlpha'));
  assert.ok(populatedHtml.includes('+3 新增 · ~1 更新 · -0 移除 · 共 28 份追踪'));
  assert.ok(populatedHtml.includes('立即增量扫描'));
  assert.ok(populatedHtml.includes('移除监控'));

  // Settings search discovers watched folders on consolidated import page
  assert.equal(settingsMetaMod.searchSettingsItems('监控目录')[0]?.target, 'import');
  assert.equal(settingsMetaMod.searchSettingsItems('增量同步')[0]?.target, 'import');
  assert.equal(settingsMetaMod.searchSettingsItems('文件夹监控')[0]?.target, 'import');
});

// ---------------------------------------------------------------------------
// Pillar 3: LiveAudioMeterBar, Voice Bookmarks, Sensitivity & Mic Self-Check
// ---------------------------------------------------------------------------
test('Pillar 3: LiveAudioMeterBar renders 12 waveform bars, dBFS/noise floor, VAD/clipping states, and voice bookmarks', () => {
  const speechLevel = {
    active: true,
    device_name: 'USB Podcast Mic',
    rms: 0.14,
    db_fs: -17.2,
    noise_floor_db: -54.8,
    vad_active: true,
    clipping: false,
    sensitivity: 'balanced',
    updated_ms: Date.now(),
  };

  const bars = audioHelpersMod.computeWaveformBarHeights(speechLevel, true, 1);
  assert.equal(bars.length, 12);
  assert.ok(bars.every(h => h >= 12 && h <= 100));

  const speechHtml = renderToStaticMarkup(
    createElement(liveMeterMod.LiveAudioMeterBar, {
      active: true,
      initialLevel: speechLevel,
    }),
  );
  assert.ok(speechHtml.includes('检测到人声'));
  assert.ok(speechHtml.includes('-17 dB'));
  assert.ok(speechHtml.includes('-55 dB'));
  assert.equal((speechHtml.match(/class="audio-meter-bar"/g) || []).length, 12);

  const clippingHtml = renderToStaticMarkup(
    createElement(liveMeterMod.LiveAudioMeterBar, {
      active: true,
      initialLevel: { ...speechLevel, clipping: true, db_fs: -0.4 },
    }),
  );
  assert.ok(clippingHtml.includes('音量偏高'));
  assert.ok(clippingHtml.includes('data-tone="clipping"'));

  const listeningHtml = renderToStaticMarkup(
    createElement(liveMeterMod.LiveAudioMeterBar, {
      active: true,
      initialLevel: { ...speechLevel, vad_active: false, rms: 0.004, db_fs: -48 },
    }),
  );
  assert.ok(listeningHtml.includes('静默监听'));

  const quickBookmarkHtml = renderToStaticMarkup(
    createElement(liveMeterMod.QuickVoiceBookmarkBar, { compact: true }),
  );
  assert.ok(quickBookmarkHtml.includes('标记重点'));
  assert.ok(!quickBookmarkHtml.includes('★ 标记重点'), 'R49-02: must not render duplicate Unicode star next to <Star />');
  for (const label of ['重点', '决策', '待办', '疑问']) {
    assert.ok(quickBookmarkHtml.includes(label), `QuickVoiceBookmarkBar missing category "${label}"`);
  }

  // AudioRecordEnhancements SSR: saved voice bookmarks + inline project reassign badge
  const enhHtml = renderToStaticMarkup(
    createElement(audioEnhancementsMod.AudioRecordEnhancements, {
      timelineEntryId: 'tl-voice-1',
      sourceId: 'src-voice-1',
      currentProjectId: 'proj:star',
      currentProjectName: '星桥迁移项目',
      initialBookmarks: [
        {
          id: 'bm-1',
          timeline_entry_id: 'tl-voice-1',
          offset_ms: 83000,
          label: '确认灰度回滚方案',
          category: 'decision',
          note: '确认灰度回滚方案',
          created_at: Date.now(),
        },
      ],
    }),
  );
  assert.ok(enhHtml.includes('重点标记 (1)'));
  assert.ok(enhHtml.includes('01:23'));
  assert.ok(enhHtml.includes('确认灰度回滚方案'));
  assert.ok(enhHtml.includes('项目归属'));
  assert.ok(enhHtml.includes('星桥迁移项目'));
  assert.ok(!enhHtml.includes('+ 标记重点'), 'R49-02: must not render duplicate "+" next to <Plus />');

  // R49-02 CSS guards: settings.css exempts custom audio pills/chips, and audio-perception.css styles active pill & inset
  const settingsCss = fs.readFileSync(path.join(root, 'src/features/settings/settings.css'), 'utf8');
  const audioCss = fs.readFileSync(path.join(root, 'src/features/audio/audio-perception.css'), 'utf8');
  assert.ok(settingsCss.includes(':not(.audio-sensitivity-pill):not(.quick-voice-bookmark-trigger):not(.quick-voice-cat-chip)'));
  assert.ok(audioCss.includes('.audio-settings .audio-sensitivity-card .audio-sensitivity-pill[aria-pressed="true"]'));
  assert.ok(audioCss.includes('.memory-settings .audio-sensitivity-card .audio-sensitivity-pill[aria-pressed="true"]'));
  assert.ok(audioCss.includes('.audio-settings .quick-voice-bookmark-trigger'));
  assert.ok(audioCss.includes('.audio-settings .quick-voice-cat-chip.is-selected'));
  assert.match(audioCss, /\.audio-sensitivity-desc[\s\S]*?padding:\s*9px\s+16px\s+12px/);

  // AudioSettingsPane & CaptureHubPopover wiring checks
  const audioPaneSrc = fs.readFileSync(path.join(root, 'src/features/settings/AudioSettingsPane.tsx'), 'utf8');
  const captureHubSrc = fs.readFileSync(path.join(root, 'src/app/CaptureHubPopover.tsx'), 'utf8');
  const meterSrc = fs.readFileSync(path.join(root, 'src/features/audio/LiveAudioMeterBar.tsx'), 'utf8');
  assert.ok(meterSrc.includes("'memoweave-audio-level'"));
  assert.ok(audioPaneSrc.includes('收音环境'));
  assert.ok(audioPaneSrc.includes('测试麦克风'));
  assert.ok(audioPaneSrc.includes('runMicSelfCheck'));
  assert.ok(audioPaneSrc.includes('LiveAudioMeterBar'));
  assert.ok(audioPaneSrc.includes('QuickVoiceBookmarkBar'));
  assert.ok(captureHubSrc.includes('LiveAudioMeterBar'));
  assert.ok(captureHubSrc.includes('QuickVoiceBookmarkBar'));
});

// ---------------------------------------------------------------------------
// Standing CSS / UX Regression Guards (NEVER break!)
// ---------------------------------------------------------------------------
test('Standing CSS/UX regression guards remain 100% intact', () => {
  const styleCss = fs.readFileSync(path.join(root, 'src/style.css'), 'utf8');
  const graphCss = fs.readFileSync(path.join(root, 'src/features/graph/graph-flagship.css'), 'utf8');
  const graphSurfaceSrc = fs.readFileSync(path.join(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');

  assert.ok(styleCss.includes('svg:not(.qr-code-svg):not(.graph-edges-svg):not(.graph-minimap-svg)'));
  const selBarMatch = graphCss.match(/\.graph-selection-bar\s*\{([^}]+)\}/);
  assert.ok(selBarMatch);
  assert.match(selBarMatch[1], /width:\s*max-content/);
  assert.match(selBarMatch[1], /flex-wrap:\s*nowrap/);
  assert.match(selBarMatch[1], /bottom:\s*52px/);
  assert.ok(graphSurfaceSrc.includes('draggable={false}'));
  assert.match(graphSurfaceSrc, /onDragStart=\{[a-zA-Z0-9_]+\s*=>\s*[a-zA-Z0-9_]+\.preventDefault\(\)\}/);

  // P3-01: Shortest-path edge-label layer sits above path nodes (z-index > 10) and clears tight cluster cards
  const edgeLayerMatch = graphCss.match(/\.graph-edge-labels-layer\s*\{([^}]+)\}/);
  assert.ok(edgeLayerMatch);
  const edgeLayerZ = Number(edgeLayerMatch[1].match(/z-index:\s*(\d+)/)?.[1] ?? 0);
  assert.ok(edgeLayerZ > 10, `Expected .graph-edge-labels-layer z-index > 10, got ${edgeLayerZ}`);

  const projBox = { width: 178, height: 78 };
  const topicBox = { width: 166, height: 74 };
  const projPos = { x: 0, y: 0 };
  const topicPos = { x: -95, y: 100 };
  const obstacles = [
    { id: 'proj', x: projPos.x, y: projPos.y, w: projBox.width, h: projBox.height },
    { id: 'topic', x: topicPos.x, y: topicPos.y, w: topicBox.width, h: topicBox.height },
  ];
  const routed = edgeGeometryMod.routeCurvedEdge('proj', 'topic', projPos, projBox, topicPos, topicBox, obstacles, false);
  // Label center must stay outside the upper project card bounding box
  const insideProj =
    Math.abs(routed.labelX - projPos.x) < projBox.width / 2 &&
    Math.abs(routed.labelY - projPos.y) < projBox.height / 2;
  assert.ok(!insideProj, `Shortest-path edge label (${routed.labelX}, ${routed.labelY}) must not sit inside upper project card`);
});
