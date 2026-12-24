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
  const out = path.join(cacheDir, `mw-r39-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const helpers = await loadTs('src/features/settings/r38ProfileBriefingHelpers.ts');
const bannerMod = await loadTs('src/features/timeline/WorkBriefingsBanner.tsx');

function makeBriefing(overrides = {}) {
  return {
    id: 'wb-test-1',
    kind: 'daily',
    period_label: '2026-12-20',
    title: '工作日报 · 2026-12-20',
    summary_md: [
      '# 工作日报 · 2026-12-20',
      '',
      '## 近期工作进展',
      '- 本周期暂无新增进展记录。',
      '',
      '## 未完成待办',
      '- 当前无未完成待办。',
      '',
      '## 待核对冲突与治理建议',
      '- 暂无待处理的知识冲突。',
      '',
      '## 未来 30 天重要节点 / 截止日期',
      '- 未来 30 天内暂无显式日期节点。',
    ].join('\n'),
    progress_items: [],
    open_todos: [],
    conflicts: [],
    deadlines: [],
    refined_by_ai: false,
    dismissed: false,
    created_at_ms: 1700000000000,
    ...overrides,
  };
}

function renderCard(briefing) {
  return renderToStaticMarkup(
    createElement(bannerMod.WorkBriefingCard, {
      briefing,
      onRefine: () => {},
      onDismiss: () => {},
    }),
  );
}

test('R38-01: stripLeadingBriefingH1 removes duplicate ATX/Setext H1 without touching H2+', () => {
  assert.equal(
    helpers.stripLeadingBriefingH1('# 工作周报 · 2026-W51\n\n## 核心进展\n- 完成联调', '工作周报 · 2026-W51'),
    '## 核心进展\n- 完成联调',
  );
  assert.equal(
    helpers.stripLeadingBriefingH1('\uFEFF工作日报\r\n====\r\n\r\n今日完成压测。', '工作日报'),
    '今日完成压测。',
  );
  assert.equal(
    helpers.stripLeadingBriefingH1('## 核心进展\n- 保持二级标题', '工作周报 · 2026-W51'),
    '## 核心进展\n- 保持二级标题',
  );
  assert.equal(
    helpers.stripLeadingBriefingH1('# 工作日报 · 2026-12-20', '工作日报 · 2026-12-20'),
    '',
  );
  assert.equal(
    helpers.stripLeadingBriefingH1('# 简短总结', '工作日报 · 2026-12-20'),
    '简短总结',
  );
});

test('R38-01: empty unrefined briefing renders clean empty-state copy with zero raw Markdown', () => {
  const emptyBriefing = makeBriefing();
  const view = helpers.resolveBriefingBodyView(emptyBriefing);
  assert.equal(view.mode, 'empty');
  assert.equal(view.message, helpers.EMPTY_BRIEFING_COPY);

  const html = renderCard(emptyBriefing);
  assert.ok(html.includes('data-testid="briefing-empty-state"'), html);
  assert.ok(html.includes(helpers.EMPTY_BRIEFING_COPY), html);
  assert.ok(!html.includes('data-testid="briefing-structured-grid"'), html);
  assert.ok(!html.includes('data-testid="briefing-refined-markdown"'), html);
  assert.ok(!html.includes('# 工作日报'), html);
  assert.ok(!html.includes('## 近期工作进展'), html);
  assert.ok(!html.includes('- 本周期暂无新增进展记录'), html);
  assert.ok(!html.includes('tl-briefing-fallback'), html);
});

test('R38-01: AI-refined briefing with totalItems > 0 renders clean Markdown without duplicate H1', () => {
  const refined = makeBriefing({
    kind: 'weekly',
    period_label: '2026-W51',
    title: '工作周报 · 2026-W51',
    refined_by_ai: true,
    progress_items: ['[2026-12-19] 完成星桥迁移方案联调', '[2026-12-19] 更新预算文档'],
    open_todos: ['林知微周五前确认 Q4 预算（2026-12-19）'],
    summary_md: [
      '# 工作周报 · 2026-W51',
      '',
      '## 核心进展',
      '- 完成**“星桥迁移方案”**全链路联调，验证通过。',
      '- 同步导入 `doc_project_alpha.md` 与 `doc_updates_nov.md`。',
      '',
      '## 下一步行动',
      '1. 请林知微于 **2026-12-25** 前确认 120 万元 Q4 预算上限。',
      '2. <script>alert(1)</script>保持安全渲染。',
    ].join('\n'),
  });

  const view = helpers.resolveBriefingBodyView(refined);
  assert.equal(view.mode, 'refined_markdown');
  assert.ok(!view.markdown.startsWith('# '), view.markdown);

  const html = renderCard(refined);
  assert.ok(html.includes('data-testid="briefing-refined-markdown"'), html);
  assert.ok(html.includes('AI 已润色'), html);
  assert.ok(!html.includes('data-testid="briefing-structured-grid"'), html);
  assert.ok(!html.includes('<h1'), `Should not duplicate leading H1 in body: ${html}`);
  assert.ok(html.includes('<h2>核心进展</h2>'), html);
  assert.ok(html.includes('<ul>'), html);
  assert.ok(html.includes('<ol>'), html);
  assert.match(html, /<strong>\u200B?“星桥迁移方案”\u200B?<\/strong>/, html);
  assert.ok(html.includes('<code>doc_project_alpha.md</code>'), html);
  assert.ok(!html.includes('## 核心进展'), html);
  assert.ok(!html.includes('- 完成'), html);
  assert.ok(!html.includes('**'), html);
  assert.ok(!html.includes('<script>'), html);
});

test('R38-01: AI-refined briefing with totalItems === 0 and title-only fallback both behave cleanly', () => {
  const refinedEmptyItems = makeBriefing({
    refined_by_ai: true,
    summary_md: '# 工作日报 · 2026-12-20\n\n今日无新增记录，建议重点准备明日架构评审。',
  });
  const htmlRefined = renderCard(refinedEmptyItems);
  assert.ok(htmlRefined.includes('data-testid="briefing-refined-markdown"'), htmlRefined);
  assert.ok(htmlRefined.includes('<p>今日无新增记录，建议重点准备明日架构评审。</p>'), htmlRefined);
  assert.ok(!htmlRefined.includes('<h1'), htmlRefined);

  // Edge case: refined_by_ai true but summary_md only duplicates card title -> safe fallback
  const titleOnlyWithItems = makeBriefing({
    refined_by_ai: true,
    summary_md: '# 工作日报 · 2026-12-20',
    progress_items: ['完成回归验证'],
  });
  assert.equal(helpers.resolveBriefingBodyView(titleOnlyWithItems).mode, 'structured');
  const titleOnlyEmpty = makeBriefing({
    refined_by_ai: true,
    summary_md: '# 工作日报 · 2026-12-20',
  });
  assert.equal(helpers.resolveBriefingBodyView(titleOnlyEmpty).mode, 'empty');
});

test('R38-01: non-empty unrefined briefing keeps crisp structured sections and CSS list markers', () => {
  const structured = makeBriefing({
    kind: 'weekly',
    period_label: '2026-W51',
    title: '工作周报 · 2026-W51',
    refined_by_ai: false,
    progress_items: ['[2026-12-19] 语音记录 · Q4 预算控制在 120 万元以内'],
    open_todos: ['林知微周五前确认（2026-12-19）'],
    conflicts: ['预算口径：120万 vs 130万'],
    deadlines: ['2026-12-25 · Q4 封板'],
  });

  const view = helpers.resolveBriefingBodyView(structured);
  assert.equal(view.mode, 'structured');

  const html = renderCard(structured);
  assert.ok(html.includes('data-testid="briefing-structured-grid"'), html);
  assert.ok(html.includes('关键进展'), html);
  assert.ok(html.includes('待办事项'), html);
  assert.ok(html.includes('待确认冲突'), html);
  assert.ok(html.includes('近期截止日期'), html);
  assert.ok(!html.includes('data-testid="briefing-refined-markdown"'), html);
  assert.ok(!html.includes('data-testid="briefing-empty-state"'), html);

  const tlCss = fs.readFileSync(path.resolve(root, 'src/features/timeline/timeline-kb.css'), 'utf8');
  assert.match(tlCss, /\.tl-briefing-sec ul[\s\S]*?list-style-type:\s*disc/);
  assert.match(tlCss, /\.tl-briefing-markdown ul\s*\{\s*list-style-type:\s*disc;/);
  assert.match(tlCss, /\.tl-briefing-markdown ol\s*\{[^}]*list-style-type:\s*decimal;/);
  assert.match(tlCss, /\.tl-briefing-empty\s*\{/);
  assert.ok(!tlCss.includes('.tl-briefing-fallback'));
});
