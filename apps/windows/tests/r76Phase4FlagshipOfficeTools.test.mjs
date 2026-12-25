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
  const out = path.join(cacheDir, `mw-r76-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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
const graphBriefMod = await loadTs('src/features/graph/graphBriefExportHelpers.ts');
const dailyPulseHelpersMod = await loadTs('src/features/timeline/dailyPulseHelpers.ts');
const dailyPulseStripMod = await loadTs('src/features/timeline/DailyPulseStrip.tsx');

// ---------------------------------------------------------------------------
// R76-T1: Inline Audio/Document Transcript Search & Jump Helpers + SourceDrawer
// ---------------------------------------------------------------------------
test('R76-T1: Inline transcript search matches CJK/ASCII, steps wrap-around, highlights safely, and isolates Escape in SourceDrawer', () => {
  const units = [
    { id: 'u1', start_ms: 0, end_ms: 15_000, text: '今天评审确认主数据库切换为 PostgreSQL 16。' },
    { id: 'u2', start_ms: 18_000, end_ms: 36_000, text: '林知微负责周五前完成压测基线，PostgreSQL 并发测试通过。' },
    { id: 'u3', start_ms: 40_000, end_ms: 52_000, text: '灰度回滚脚本同步保留。' },
  ];

  assert.deepEqual(audioPlaybackMod.findMatchingTranscriptUnits(units, '   '), []);
  const hits = audioPlaybackMod.findMatchingTranscriptUnits(units, 'postgresql');
  assert.equal(hits.length, 2);
  assert.equal(hits[0].unitId, 'u1');
  assert.equal(hits[0].start_ms, 0);
  assert.equal(hits[1].unitId, 'u2');
  assert.equal(hits[1].start_ms, 18_000);

  // Wrap-around stepping (Enter / Shift+Enter)
  assert.equal(audioPlaybackMod.stepSearchMatchIndex(0, 2, 'next'), 1);
  assert.equal(audioPlaybackMod.stepSearchMatchIndex(1, 2, 'next'), 0);
  assert.equal(audioPlaybackMod.stepSearchMatchIndex(0, 2, 'prev'), 1);
  assert.equal(audioPlaybackMod.stepSearchMatchIndex(0, 0, 'next'), 0);

  // Regex-special characters do not crash highlight splitting
  const segs = audioPlaybackMod.splitTextForHighlight('预算 (100万) 与 (100万)+ 复核', '(100万)');
  assert.equal(segs.filter(s => s.hit).length, 2);
  assert.equal(segs.map(s => s.text).join(''), '预算 (100万) 与 (100万)+ 复核');

  const drawerSrc = fs.readFileSync(path.join(root, 'src/features/evidence/SourceDrawer.tsx'), 'utf8');
  assert.ok(drawerSrc.includes('data-testid="source-transcript-search-input"'));
  assert.ok(drawerSrc.includes('data-testid="source-transcript-match-count"'));
  assert.ok(drawerSrc.includes('data-testid="source-transcript-jump-audio-btn"'));
  assert.ok(drawerSrc.includes('audioSource&&(media||source.media_handle)&&activeSearchMatch'), 'Audio jump button must guard on media/media_handle availability');
  assert.ok(drawerSrc.includes("if(transcriptQuery){setTranscriptQuery('');setActiveMatchIdx(0);return}"), 'Escape with any non-empty transcript query (including whitespace) clears search before closing SourceDrawer');
  const rawDrawerBtns = drawerSrc.match(/<button(?![^>]*\btype=)/g) || [];
  assert.equal(rawDrawerBtns.length, 0, 'Every button in SourceDrawer must declare explicit type="button"');
});

// ---------------------------------------------------------------------------
// R76-T2: Knowledge Graph Quick Kind Filter Pills & 1-Click Subgraph Brief Export
// ---------------------------------------------------------------------------
test('R76-T2: Graph quick kind counts & structured Chinese Markdown subgraph brief export cleanly', () => {
  const nodes = [
    { id: 'proj-1', kind: 'project', label: '星桥混合检索引擎' },
    { id: 'person-1', kind: 'person', label: '林知微' },
    { id: 'dec-1', kind: 'decision', label: '主库切换至 PostgreSQL 16' },
    { id: 'task-1', kind: 'task', label: '提交 1200 节点压测报告' },
    { id: 'doc-1', kind: 'document', label: '架构评审纪要.md' },
  ];
  const edges = [
    { from: 'person-1', to: 'proj-1', label: '架构负责', status: 'confirmed' },
    { from: 'dec-1', to: 'proj-1', label: '核心决议', status: 'confirmed' },
    { from: 'task-1', to: 'person-1', label: '负责人', status: 'pending' },
  ];
  const kbMap = new Map([
    ['proj-1', { id: 'proj-1', kind: 'project', label: '星桥混合检索引擎', summary: '跨模态混合检索与 2 跳图谱扩散', tags: ['Q4'] }],
    ['person-1', { id: 'person-1', kind: 'person', label: '林知微', summary: '技术架构负责人', tags: ['架构'] }],
    ['dec-1', { id: 'dec-1', kind: 'decision', label: '主库切换至 PostgreSQL 16', summary: '评审会一致确认升级主存储', tags: [] }],
  ]);

  const counts = graphBriefMod.countNodesByQuickKind(nodes);
  assert.deepEqual(counts, { all: 5, project: 1, person: 1, decision: 1, task: 1 });

  const md = graphBriefMod.buildSubgraphBriefMarkdown({
    nodes,
    edges,
    kbNodeMap: kbMap,
    scopeLabel: '以「星桥混合检索引擎」为中心展开',
    dateStr: '2026-12-25',
  });
  assert.ok(md.includes('# 知识脉络简报 · 以「星桥混合检索引擎」为中心展开'));
  assert.ok(md.includes('共 5 个节点 · 3 条关联 · 2026-12-25'));
  assert.ok(md.includes('## 核心项目（1）'));
  assert.ok(md.includes('## 关键人物（1）'));
  assert.ok(md.includes('## 关键决策（1）'));
  assert.ok(md.includes('## 待办与任务（1）'));
  assert.ok(md.includes('林知微 —[架构负责]→ 星桥混合检索引擎'));
  assert.ok(md.includes('（待核对）'));
  assert.ok(!md.includes('proj-1'), 'Brief Markdown must never leak internal node IDs');

  const graphSrc = fs.readFileSync(path.join(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.ok(graphSrc.includes('data-testid="graph-kind-pills"'));
  assert.ok(graphSrc.includes('data-testid="graph-copy-brief-btn"'));
  assert.ok(graphSrc.includes('复制脉络简报'));
});

// ---------------------------------------------------------------------------
// R76-T3: 1-Click Shareable Daily Briefing Copy in DailyPulseStrip
// ---------------------------------------------------------------------------
test('R76-T3: DailyPulseStrip renders 1-click copy briefing button and generates crisp Chinese Markdown briefing', () => {
  const entries = [
    {
      id: 'tl-voice-1',
      entry_type: 'voice',
      source_type: 'audio',
      title: '星桥架构评审录音：确认 PostgreSQL 16 选型',
      body: '评审结论',
      occurred_date: '2026-12-25',
      occurred_time: '11:20',
      tags: [],
      project_id: 'proj-1',
      project_label: '星桥混合检索引擎',
      person_ids: ['p-lin'],
      person_labels: ['林知微'],
      todo_status: null,
      archived: false,
      archived_at: null,
      archive_bucket: null,
      archive_reason: null,
      source_ref: null,
      source_label: '语音转录',
      editable: true,
      deletable: true,
    },
    {
      id: 'tl-todo-1',
      entry_type: 'todo',
      source_type: 'manual',
      title: '周五 18:00 前提交压测基线报告',
      body: '',
      occurred_date: '2026-12-25',
      occurred_time: '14:00',
      tags: [],
      project_id: 'proj-1',
      project_label: '星桥混合检索引擎',
      person_ids: ['p-lin'],
      person_labels: ['林知微'],
      todo_status: 'open',
      archived: false,
      archived_at: null,
      archive_bucket: null,
      archive_reason: null,
      source_ref: null,
      source_label: '工作手记',
      editable: true,
      deletable: true,
    },
  ];

  const pulse = dailyPulseHelpersMod.computeDesktopDailyPulse({
    entries,
    date: '2026-12-25',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'active',
    digest: {
      current_date: '2026-12-25',
      date_from: '2026-12-25',
      date_to: '2026-12-25',
      days: 1,
      stats: { timeline_count: 2, active_node_count: 2, open_commitment_count: 3, voice_bookmark_count: 2, by_entry_type: {} },
      timeline_entries: [],
      active_nodes: [],
      open_commitments: [],
      voice_bookmarks: [],
    },
    globalCommitments: {
      current_date: '2026-12-25',
      status_filter: 'open',
      total_matched: 3,
      overdue_count: 1,
      commitments: [],
    },
  });

  const md = dailyPulseHelpersMod.buildDailyPulseBriefMarkdown(pulse, { date: '2026-12-25', entries });
  assert.ok(md.includes('# 今日脉络与待办（2026-12-25）'));
  assert.ok(md.includes('语音重点 2 处'));
  assert.ok(md.includes('- [ ] 周五 18:00 前提交压测基线报告 [星桥混合检索引擎]（14:00）'));
  assert.ok(md.includes('跨日待跟进共 3 项（含 1 项已过原定节点）'));
  assert.ok(md.includes('11:20 [语音] 星桥架构评审录音：确认 PostgreSQL 16 选型'));
  assert.ok(md.includes('涉及项目：星桥混合检索引擎'));
  assert.ok(md.includes('相关人物：林知微'));

  const html = renderToStaticMarkup(
    createElement(dailyPulseStripMod.DailyPulseStrip, {
      pulse,
      date: '2026-12-25',
      entries,
      collapsed: false,
      todoFocusOnly: false,
      modalityFocus: null,
      busy: false,
      onToggleCollapse: () => {},
      onToggleTodoFocus: () => {},
      onSelectModalityFocus: () => {},
      onToggleTodo: () => {},
      onSelectEntry: () => {},
      onOpenGraphNode: () => {},
    }),
  );
  assert.ok(html.includes('data-testid="daily-pulse-copy-brief-btn"'));
  assert.ok(html.includes('复制简报'));
});

// ---------------------------------------------------------------------------
// R76-T4: Zero Engineering Jargon & Button Type Sweep (ui-auditor #211)
// ---------------------------------------------------------------------------
test('R76-T4: HotwordSettingsSection, appControlExec*, and AppSidebar uphold zero jargon & explicit button types', () => {
  const hwSrc = fs.readFileSync(path.join(root, 'src/features/settings/HotwordSettingsSection.tsx'), 'utf8');
  assert.ok(!hwSrc.includes('原始 ASR 文本'), 'HotwordSettingsSection must use calm Chinese 原始识别文本');

  const pcpExecSrc = fs.readFileSync(path.join(root, 'src/features/chat/appControlExecPerception.ts'), 'utf8');
  assert.ok(!pcpExecSrc.includes('原始 ASR 文本'), 'appControlExecPerception must use calm Chinese 原始识别文本');

  const kbExecSrc = fs.readFileSync(path.join(root, 'src/features/chat/appControlExecKb.ts'), 'utf8');
  assert.ok(!kbExecSrc.includes('SQLite'), 'appControlExecKb must not leak SQLite jargon to user UI');

  const sidebarSrc = fs.readFileSync(path.join(root, 'src/app/AppSidebar.tsx'), 'utf8');
  const rawSidebarBtns = sidebarSrc.match(/<button(?![^>]*\btype=)/g) || [];
  assert.equal(rawSidebarBtns.length, 0, 'Every button in AppSidebar must declare explicit type="button"');
});

// ---------------------------------------------------------------------------
// R76-T5: Reduced-Motion Safety Across Phase 4 Styles
// ---------------------------------------------------------------------------
test('R76-T5: Phase 4 CSS additions include prefers-reduced-motion guards', () => {
  for (const rel of [
    'src/features/events/events.css',
    'src/features/graph/graph-flagship.css',
    'src/features/timeline/timeline-kb.css',
  ]) {
    const css = fs.readFileSync(path.join(root, rel), 'utf8');
    assert.ok(css.includes('prefers-reduced-motion'), `${rel} must guard animations/transitions with prefers-reduced-motion`);
  }
});
