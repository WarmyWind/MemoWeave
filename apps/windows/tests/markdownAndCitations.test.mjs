import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import Markdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
  await build({
    entryPoints: [path.resolve(root, relPath)],
    bundle: true,
    format: 'esm',
    platform: 'node',
    jsx: 'automatic',
    packages: 'external',
    outfile: out,
  });
  try {
    return await import(pathToFileURL(out).href);
  } finally {
    fs.rmSync(out, { force: true });
  }
}

const utils = await loadTs('src/features/chat/markdownUtils.ts');
const answerMod = await loadTs('src/features/chat/BuiltinAnswer.tsx');

function renderMd(raw) {
  return renderToStaticMarkup(
    createElement(Markdown, { remarkPlugins: [remarkGfm], skipHtml: true }, utils.normalizeCjkBold(raw)),
  );
}

test('R28-PI-04: normalizeCjkBold makes CJK-punctuated bold render as <strong> in react-markdown', () => {
  const h1 = renderMd('请找**王主任（财务部，工号 FIN-102）**核实。');
  assert.match(h1, /<strong>王主任（财务部，工号 FIN-102）\u200B?<\/strong>核实。/);
  assert.ok(!h1.includes('**'), `Unexpected literal ** in: ${h1}`);

  const h2 = renderMd('**“灯塔计划”**已上线');
  assert.match(h2, /<strong>“灯塔计划”\u200B?<\/strong>已上线/);
  assert.ok(!h2.includes('**'), `Unexpected literal ** in: ${h2}`);

  const h3 = renderMd('目前**“灯塔计划”**已上线，完成**50%**以上。');
  assert.match(h3, /<strong>\u200B?“灯塔计划”\u200B?<\/strong>已上线/);
  assert.match(h3, /<strong>50%\u200B?<\/strong>以上/);
  assert.ok(!h3.includes('**'), `Unexpected literal ** in: ${h3}`);
});

test('R28-PI-04: normal bold, inline code, and fenced code stay untouched', () => {
  assert.equal(utils.normalizeCjkBold('normal **bold** text'), 'normal **bold** text');
  assert.equal(utils.normalizeCjkBold('use `**not bold**` here'), 'use `**not bold**` here');
  assert.equal(utils.normalizeCjkBold('use `**王主任（财务部）**核实` here'), 'use `**王主任（财务部）**核实` here');

  const fenced = '```md\n**王主任（财务部）**核实\n**“灯塔计划”**已上线\n```';
  assert.equal(utils.normalizeCjkBold(fenced), fenced);

  const inlineHtml = renderMd('保留 `**not bold**` 原样');
  assert.ok(inlineHtml.includes('<code>**not bold**</code>'), inlineHtml);
  assert.ok(!inlineHtml.includes('<strong>'), inlineHtml);
});

test('R28-04: resolveCitationToken & citationsWithTarget handle [C1] cleanly without hijacking bare C1', () => {
  const s1 = { id: 'S1', label: 'notes.md', text: 'hello', truncated: false };
  const c1 = { id: 'C1', label: '已核验工作背景', text: '图谱摘要', truncated: false, source_kind: 'context' };
  const mapOnlyS = new Map([['S1', s1]]);
  const mapWithC = new Map([['S1', s1], ['C1', c1]]);

  assert.equal(utils.resolveCitationToken('[S1]', mapOnlyS)?.id, 'S1');
  assert.equal(utils.resolveCitationToken('S1', mapOnlyS)?.id, 'S1');
  assert.equal(utils.resolveCitationToken('C1', mapWithC), null);
  assert.equal(utils.resolveCitationToken('[C1]', mapWithC)?.text, '图谱摘要');
  const fallback = utils.resolveCitationToken('[C1]', mapOnlyS);
  assert.equal(fallback?.id, 'C1');
  assert.equal(fallback?.source_kind, 'context');

  const withBackendC = utils.citationsWithTarget([s1], [s1, c1], 'C1');
  assert.deepEqual(withBackendC.map(x => x.id), ['S1', 'C1']);
  const withFallbackC = utils.citationsWithTarget([s1], [s1], 'C1');
  assert.deepEqual(withFallbackC.map(x => x.id), ['S1', 'C1']);
  const unchanged = utils.citationsWithTarget([s1], [s1, c1], 'S1');
  assert.deepEqual(unchanged.map(x => x.id), ['S1']);
});

test('R28-04 & R28-07: BuiltinAnswer renders [C1] pill outside code, preserves [C1] inside code, and marks short tokens', () => {
  const s1 = { id: 'S1', label: 'contract.md', text: 'QS-904 details', truncated: false };
  const md = [
    '根据图谱记录 [C1] 与合同 `QS-904` [S1]，路径为 `D:\\Projects\\MemoWeave\\very\\long\\file.md`。',
    '',
    '行内代码 `[C1]` 和 `[S1]` 不应渲染成标签。',
    '',
    '```txt',
    'code block [C1] and [S1]',
    '```',
  ].join('\n');
  const html = renderToStaticMarkup(
    createElement(answerMod.BuiltinAnswer, { text: md, citations: [s1] }),
  );
  assert.match(html, /data-citation-id="C1"[^>]*data-kind="context"/, html);
  assert.match(html, /data-citation-id="S1"/, html);
  assert.ok(html.includes('<code>[C1]</code>') || html.includes('class="inline-code-short">[C1]</code>'), html);
  assert.ok(html.includes('class="inline-code-short">QS-904</code>'), html);
  assert.ok(!html.includes('class="inline-code-short">D:\\Projects'), html);
  assert.ok(html.includes('code block [C1]'), html);
  assert.ok(html.includes(']</span></code>'), html);
  const c1Pills = html.match(/data-citation-id="C1"/g) || [];
  assert.equal(c1Pills.length, 1, `Expected exactly 1 C1 pill outside code, got ${c1Pills.length}`);
  const s1Pills = html.match(/data-citation-id="S1"/g) || [];
  assert.equal(s1Pills.length, 1, `Expected exactly 1 S1 pill outside code, got ${s1Pills.length}`);
});

const sourcesMod = await loadTs('src/features/chat/SourcesDrawer.tsx');
const toolFmt = await loadTs('src/features/chat/toolStepFormat.ts');
const modelOpts = await loadTs('src/features/settings/modelOptionUtils.ts');

test('Track 2C: summarizeCitationCounts aligns footer and SourcesDrawer across all citation mixes', () => {
  const f1 = { id: 'S1', label: 'docs/plan.md', text: 'p1', truncated: false, source_kind: 'imported_file' };
  const f2 = { id: 'S2', label: 'docs/budget.xlsx', text: 'p2', truncated: false, source_kind: 'imported_file' };
  const f3 = { id: 'S3', label: 'meeting.wav', text: 'p3', truncated: false, source_kind: 'audio_recording' };
  const c1 = { id: 'C1', label: '已核验工作背景', text: '图谱摘要', truncated: false, source_kind: 'context' };
  const q1 = { id: 'Q1', label: '本次提问', text: 'question', truncated: false, source_kind: 'question' };
  const hist = { id: 'S9', label: '本轮对话上下文', text: 'history', truncated: false, source_kind: 'context' };

  // 1) 3 real files + C1 (plus Q1 & chat history noise)
  const vis3PlusC1 = sourcesMod.filterVisibleCitations([q1, c1, f1, f2, f3, hist]);
  const s3PlusC1 = utils.summarizeCitationCounts(vis3PlusC1);
  assert.equal(s3PlusC1.uniqueFiles, 3);
  assert.equal(s3PlusC1.evidenceCount, 3);
  assert.equal(s3PlusC1.contextCount, 1);
  assert.equal(s3PlusC1.footerLabel, '来源 · 3 份文件 + 图谱');
  assert.equal(s3PlusC1.drawerSubtitle, '共 3 份来源 · 另含 1 项图谱背景');

  // Verify rendered MessageActionBar & SourcesDrawer agree 100% and never count C1 as a 4th file
  const barHtml = renderToStaticMarkup(createElement(sourcesMod.MessageActionBar, {
    citations: vis3PlusC1, onOpenSources: () => {},
  }));
  const drawerHtml = renderToStaticMarkup(createElement(sourcesMod.SourcesDrawer, {
    citations: vis3PlusC1, onClose: () => {},
  }));
  assert.ok(barHtml.includes('来源 · 3 份文件 + 图谱'), barHtml);
  assert.ok(drawerHtml.includes('共 3 份来源 · 另含 1 项图谱背景'), drawerHtml);
  assert.ok(!drawerHtml.includes('4 份'), drawerHtml);

  // 2) 3 real files only (no C1)
  const s3Only = utils.summarizeCitationCounts([f1, f2, f3]);
  assert.equal(s3Only.footerLabel, '来源 · 3 份文件');
  assert.equal(s3Only.drawerSubtitle, '共 3 条引用 · 3 份来源');

  // 3) 0 real files + C1
  const visOnlyC1 = sourcesMod.filterVisibleCitations([q1, c1, hist]);
  const sOnlyC1 = utils.summarizeCitationCounts(visOnlyC1);
  assert.equal(sOnlyC1.uniqueFiles, 0);
  assert.equal(sOnlyC1.contextCount, 1);
  assert.equal(sOnlyC1.footerLabel, '来源 · 图谱背景');
  assert.equal(sOnlyC1.drawerSubtitle, '共 1 项图谱背景');

  // 4) Deduped chunks from the same file (with & without C1)
  const dup2 = { id: 'S2', label: 'docs/plan.md', text: 'chunk 2', truncated: false, source_kind: 'imported_file' };
  const sDedup = utils.summarizeCitationCounts([f1, dup2, f3]);
  assert.equal(sDedup.evidenceCount, 3);
  assert.equal(sDedup.uniqueFiles, 2);
  assert.equal(sDedup.footerLabel, '来源 · 2 份文件 (3 处)');
  assert.equal(sDedup.drawerSubtitle, '共 3 条引用 · 2 份来源');

  const sDedupC1 = utils.summarizeCitationCounts([f1, dup2, f3, c1]);
  assert.equal(sDedupC1.footerLabel, '来源 · 2 份文件 (3 处) + 图谱');
  assert.equal(sDedupC1.drawerSubtitle, '共 3 条引用 · 2 份来源 · 另含 1 项图谱背景');
});

test('R30-01: C1 stays visible in footer & footer-opened SourcesDrawer with empty OR populated text', () => {
  const f1 = { id: 'S1', label: 'doc_updates_nov.md', text: 'u1', truncated: false, source_kind: 'imported_file' };
  const f2 = { id: 'S2', label: 'doc_project_alpha.md', text: 'u2', truncated: false, source_kind: 'imported_file' };
  const f3 = { id: 'S3', label: 'speech.wav', text: 'u3', truncated: false, source_kind: 'audio_recording' };
  const q1 = { id: 'Q1', label: '本次提问', text: 'q', truncated: false, source_kind: 'question' };
  const hist = { id: 'S9', label: '本轮对话上下文', text: 'chat hist', truncated: false, source_kind: 'context' };

  for (const c1Text of ['', '已核验工作背景（含 3 个知识图谱节点与 2 条关联）']) {
    const c1 = { id: 'C1', label: '已核验工作背景', text: c1Text, truncated: false, source_kind: 'context' };
    const raw = [q1, c1, f1, f2, f3, hist];
    const vis = sourcesMod.filterVisibleCitations(raw);
    const viaInline = utils.citationsWithTarget(vis, raw, 'C1');
    assert.deepEqual(vis.map(x => x.id), ['S1', 'S2', 'S3', 'C1']);
    assert.deepEqual(viaInline.map(x => x.id), vis.map(x => x.id));

    const barHtml = renderToStaticMarkup(createElement(sourcesMod.MessageActionBar, {
      citations: vis, onOpenSources: () => {},
    }));
    const drawerHtml = renderToStaticMarkup(createElement(sourcesMod.SourcesDrawer, {
      citations: vis, onClose: () => {},
    }));
    assert.ok(barHtml.includes('来源 · 3 份文件 + 图谱'), barHtml);
    assert.ok(drawerHtml.includes('共 3 份来源 · 另含 1 项图谱背景'), drawerHtml);
    assert.ok(drawerHtml.includes('data-citation="C1"'), drawerHtml);
    assert.ok(drawerHtml.includes(c1Text || '已由本地工作服务核验背景摘要。'), drawerHtml);
    assert.ok(!drawerHtml.includes('4 份'), drawerHtml);
    assert.ok(!drawerHtml.includes('本轮对话上下文'), drawerHtml);

    const onlyC1 = sourcesMod.filterVisibleCitations([q1, c1, hist]);
    assert.deepEqual(onlyC1.map(x => x.id), ['C1']);
    const barOnly = renderToStaticMarkup(createElement(sourcesMod.MessageActionBar, {
      citations: onlyC1, onOpenSources: () => {},
    }));
    assert.ok(barOnly.includes('来源 · 图谱背景'), barOnly);
  }
});

test('Track 1C: formatToolStepSummary maps MemoWeave retrieval tools cleanly across all 4 harnesses', () => {
  assert.equal(
    toolFmt.formatToolStepSummary({ id: '1', kind: 'memoweave_query_kg', summary: 'memoweave_query_kg: 星桥迁移方案', status: 'completed' }).headline,
    '查询知识图谱 · 星桥迁移方案',
  );
  assert.equal(
    toolFmt.formatToolStepSummary({ id: '2', kind: 'mcpToolCall', summary: '调用工具: memoweave_search_memory', status: 'running' }).headline,
    '检索记忆',
  );
  assert.equal(
    toolFmt.formatToolStepSummary({ id: '3', kind: 'mcpToolCall', summary: '调用工具: mcp__memoweave_kb__memoweave_filter_timeline', status: 'completed' }).headline,
    '按时间筛选',
  );
  assert.equal(
    toolFmt.formatToolStepSummary({ id: '4', kind: 'tool', summary: 'memoweave_kb:memoweave_get_source_slice: S12', status: 'completed' }).headline,
    '读取来源片段 · S12',
  );
  assert.equal(
    toolFmt.formatToolStepSummary({ id: '5', kind: 'memoweave_filter_timeline', summary: '', status: 'completed' }).headline,
    '按时间筛选',
  );
  const hermesStep = toolFmt.formatToolStepSummary({
    id: '6',
    kind: 'terminal',
    summary: '执行命令: python -X utf8 C:\\app\\memoweave_kb_cli.py query-kg --query "星桥迁移方案"',
    status: 'completed',
  });
  assert.equal(hermesStep.headline, '查询知识图谱 · 星桥迁移方案');
  assert.ok(hermesStep.raw && hermesStep.raw.includes('memoweave_kb_cli.py'));
  // Non-MemoWeave tool summaries preserved untouched
  assert.equal(
    toolFmt.formatToolStepSummary({ id: '7', kind: 'ls', summary: 'ls: exports', status: 'completed' }).headline,
    'ls: exports',
  );
});

test('Track 2B: Hermes presets & custom model parsing/display work cleanly', () => {
  const presets = ['gemini-4-neon', 'gemini-4-hydrogen', 'gemini-4-carbon', 'gemini-4-helium']
    .map(id => ({ provider: 'google-ai-ultra', id, label: id }));
  const parsedPair = modelOpts.parseCustomModelInput('  openrouter/deepseek-r1  ', 'google-ai-ultra');
  assert.deepEqual(parsedPair, { provider: 'openrouter', model: 'deepseek-r1' });
  const parsedBare = modelOpts.parseCustomModelInput('gemini-4-experimental', 'google-ai-ultra');
  assert.deepEqual(parsedBare, { provider: 'google-ai-ultra', model: 'gemini-4-experimental' });
  assert.equal(modelOpts.parseCustomModelInput('   ', 'google-ai-ultra'), null);
  assert.equal(modelOpts.parseCustomModelInput('/bad', 'google-ai-ultra'), null);
  assert.equal(modelOpts.parseCustomModelInput('bad/', 'google-ai-ultra'), null);
  assert.equal(modelOpts.parseCustomModelInput(`a\nb`, 'google-ai-ultra'), null);
  assert.equal(modelOpts.parseCustomModelInput('x'.repeat(257), 'google-ai-ultra'), null);

  const built = modelOpts.buildHarnessModelOptions(presets, { provider: 'google-ai-ultra', model: 'gemini-4-custom' }, true);
  assert.equal(built.options.length, 6);
  assert.equal(built.options[0].label, 'gemini-4-custom');
  assert.equal(built.options[0].value, built.value);
  assert.deepEqual(built.options.slice(1, 5).map(o => o.label), ['gemini-4-neon', 'gemini-4-hydrogen', 'gemini-4-carbon', 'gemini-4-helium']);
  assert.equal(built.options[5].value, modelOpts.CUSTOM_MODEL_VALUE);
  assert.equal(built.options[5].label, '自定义模型…');
});
