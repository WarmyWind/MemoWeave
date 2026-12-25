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
  const out = path.join(cacheDir, `mw-r77-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const dailyPulseHelpersMod = await loadTs('src/features/timeline/dailyPulseHelpers.ts');
const dailyPulseStripMod = await loadTs('src/features/timeline/DailyPulseStrip.tsx');
const paletteHelpersMod = await loadTs('src/features/search/commandPaletteHelpers.ts');
const appearanceMod = await loadTs('src/features/appearance/appearance.ts');

function sampleFallbackPulse() {
  return dailyPulseHelpersMod.computeDesktopDailyPulse({
    entries: [
      {
        id: 'e-today-1',
        entry_type: 'todo',
        source_type: 'manual',
        title: '复核 Q4 客户交付清单',
        body: '',
        occurred_date: '2026-12-25',
        occurred_time: '10:30',
        tags: [],
        project_id: 'proj-alpha',
        project_label: '智能质检中台',
        person_ids: ['p-lin'],
        person_labels: ['林知微'],
        todo_status: 'open',
        archived: false,
      },
    ],
    date: '2026-12-25',
    today: '2026-12-25',
    allDatesMode: false,
    archiveMode: 'active',
  });
}

function sampleWeeklyDigest() {
  return {
    current_date: '2026-12-25',
    date_from: '2026-12-19',
    date_to: '2026-12-25',
    days: 7,
    stats: {
      timeline_count: 9,
      active_node_count: 5,
      open_commitment_count: 3,
      voice_bookmark_count: 2,
      by_entry_type: { voice: 4, work_event: 2, import_doc: 2, note: 1 },
    },
    timeline_entries: [
      {
        id: 'w-1',
        entry_type: 'voice',
        source_label: '语音转录',
        title: '核心架构评审：确认主库升级至 PG 16',
        body_preview: '确认 PG 16 主库升级与回滚脚本',
        occurred_date: '2026-12-24',
        occurred_time: '15:00',
        project_id: 'proj-alpha',
        todo_status: null,
        tags: ['架构'],
        work_date: '2026-12-24',
        recency_status: 'current',
      },
      {
        id: 'w-2',
        entry_type: 'work_event',
        source_label: '工作窗口',
        title: '压测监控看板巡检与延迟排查',
        body_preview: '核查 p95 延迟曲线',
        occurred_date: '2026-12-23',
        occurred_time: '11:20',
        project_id: 'proj-alpha',
        todo_status: null,
        tags: [],
        work_date: '2026-12-23',
        recency_status: 'current',
      },
      {
        id: 'w-3',
        entry_type: 'import_doc',
        source_label: '导入资料',
        title: 'Q4 华东客户验收方案终版.docx',
        body_preview: '华东验收标准与交付排期',
        occurred_date: '2026-12-22',
        occurred_time: '16:40',
        project_id: 'proj-beta',
        todo_status: null,
        tags: [],
        work_date: '2026-12-22',
        recency_status: 'current',
      },
    ],
    active_nodes: [
      {
        id: 'proj-alpha',
        kind: 'project',
        title: '智能质检中台',
        summary: '核心算法与数据底座',
        tags: [],
        work_date: '2026-12-24',
        recency_status: 'current',
      },
      {
        id: 'p-lin',
        kind: 'person',
        title: '林知微',
        summary: '服务端负责人',
        tags: [],
        work_date: '2026-12-24',
        recency_status: 'current',
      },
      {
        id: 'p-raw',
        kind: 'person',
        title: 'person-mention:raw_internal',
        summary: '',
        tags: [],
        work_date: '2026-12-24',
        recency_status: 'current',
      },
    ],
    open_commitments: [
      {
        id: 'c-1',
        title: '提交 PG 16 灰度压测报告给运维评审',
        occurred_date: '2026-12-20',
        project_id: '550e8400-e29b-41d4-a716-446655440000',
        todo_status: 'open',
        overdue: true,
      },
      {
        id: 'c-2',
        title: '确认华东区客户签收排期',
        occurred_date: '2026-12-25',
        project_id: 'proj-beta',
        todo_status: 'open',
        overdue: false,
      },
    ],
    voice_bookmarks: [
      {
        id: 'bm-1',
        source_id: 'src-1',
        offset_ms: 195_000,
        category: 'decision',
        label: '主数据库统一升级至 PG 16 并保留双写回滚方案',
        note: '',
        created_at: 1798095780000,
      },
      {
        id: 'bm-2',
        source_id: 'src-1',
        offset_ms: 420_000,
        category: 'action',
        label: '周四前完成华东区客户现场演示环境预热',
        note: '',
        created_at: 1798096020000,
      },
    ],
    project_rollups: [
      {
        project_id: 'proj-alpha',
        project_title: '智能质检中台',
        timeline_count: 6,
        open_commitment_count: 2,
        overdue_commitment_count: 1,
        voice_bookmark_count: 2,
        recent_titles: ['核心架构评审：确认主库升级至 PG 16', '压测监控看板巡检与延迟排查'],
      },
      {
        project_id: 'proj-beta',
        project_title: '华东客户交付',
        timeline_count: 3,
        open_commitment_count: 1,
        overdue_commitment_count: 0,
        voice_bookmark_count: 0,
        recent_titles: ['Q4 华东客户验收方案终版.docx'],
      },
      {
        project_id: 'proj-raw',
        project_title: 'entity:raw-should-hide',
        timeline_count: 1,
        open_commitment_count: 0,
        overdue_commitment_count: 0,
        voice_bookmark_count: 0,
        recent_titles: [],
      },
    ],
    voice_bookmark_rollup: { decision: 1, action: 1 },
  };
}

// ---------------------------------------------------------------------------
// R77-T1: computeWeeklyPulseSummary & buildWeeklyPulseBriefMarkdown
// ---------------------------------------------------------------------------
test('R77-T1: Weekly pulse summary and Markdown report aggregate 7d rollups cleanly with fallback and zero jargon/UUIDs', () => {
  const fallback = sampleFallbackPulse();
  const digest = sampleWeeklyDigest();

  const weekly = dailyPulseHelpersMod.computeWeeklyPulseSummary({
    weeklyDigest: digest,
    fallbackPulse: fallback,
    archiveMode: 'active',
    date: '2026-12-25',
    today: '2026-12-25',
  });

  assert.equal(weekly.shouldShow, true);
  assert.equal(weekly.pulseWindow, '7d');
  assert.equal(weekly.heading, '近7天脉络与周报');
  assert.equal(weekly.dateRangeLabel, '2026-12-19 ~ 2026-12-25');
  assert.equal(weekly.totalMoments, 9);
  assert.equal(
    weekly.modalities.reduce((sum, m) => sum + m.count, 0),
    9,
    '7d modality pills must reconcile with full stats.by_entry_type when timeline_entries is limit-truncated',
  );
  assert.equal(weekly.overdueCommitmentCount, 1);
  assert.equal(weekly.voiceBookmarkCount, 2);
  assert.equal(weekly.projectRollups.length, 2, 'raw entity: prefix rollup must be filtered out');
  assert.equal(weekly.projectRollups[0].projectTitle, '智能质检中台');
  assert.equal(weekly.projectRollups[0].openCommitmentCount, 2);
  assert.ok(weekly.entityChips.some(c => c.label === '林知微' && c.kind === 'person'));
  assert.ok(!weekly.entityChips.some(c => c.label.includes('person-mention:')));

  const md = dailyPulseHelpersMod.buildWeeklyPulseBriefMarkdown(weekly, digest);
  assert.ok(md.startsWith('# 近7天工作周报 · 2026-12-19 ~ 2026-12-25'));
  assert.ok(md.includes('## 重点项目进展'));
  assert.ok(md.includes('**智能质检中台**：沉淀 6 条，待跟进 2 项（含 1 项已过原定节点），语音重点 2 处'));
  assert.ok(md.includes('核心架构评审：确认主库升级至 PG 16'));
  assert.ok(md.includes('## 待跟进承诺与待办'));
  assert.ok(md.includes('- [ ] 提交 PG 16 灰度压测报告给运维评审（已过原定节点 · 2026-12-20）'));
  assert.ok(md.includes('## 语音重点标记'));
  assert.ok(md.includes('[关键决策 03:15] 主数据库统一升级至 PG 16 并保留双写回滚方案'));
  assert.ok(md.includes('## 活跃协作人'));
  assert.ok(md.includes('林知微'));
  // Zero raw UUIDs, internal prefixes, or engineering jargon
  assert.ok(!/[0-9a-f]{8}-[0-9a-f]{4}-/i.test(md), 'Weekly report must never leak raw UUIDs');
  assert.ok(!md.includes('entity:') && !md.includes('person-mention:'));
  assert.ok(!/(?:落盘|削波|VAD|ASR|SQLite|有缺口)/i.test(md));

  // Graceful fallback when weeklyDigest is null (e.g. older backend or transient failure)
  const degraded = dailyPulseHelpersMod.computeWeeklyPulseSummary({
    weeklyDigest: null,
    fallbackPulse: fallback,
    archiveMode: 'active',
    date: '2026-12-25',
    today: '2026-12-25',
  });
  assert.equal(degraded.shouldShow, true);
  assert.equal(degraded.dateRangeLabel, '2026-12-19 ~ 2026-12-25');
  const degradedMd = dailyPulseHelpersMod.buildWeeklyPulseBriefMarkdown(degraded, null);
  assert.ok(degradedMd.includes('# 近7天工作周报 · 2026-12-19 ~ 2026-12-25'));
  assert.ok(degradedMd.includes('复核 Q4 客户交付清单'));

  // Hidden in archived mode
  const archived = dailyPulseHelpersMod.computeWeeklyPulseSummary({
    weeklyDigest: digest,
    fallbackPulse: fallback,
    archiveMode: 'archived',
    date: '2026-12-25',
  });
  assert.equal(archived.shouldShow, false);
});

// ---------------------------------------------------------------------------
// R77-T2: DailyPulseStrip SSR in 1d vs 7d Weekly Briefing Mode
// ---------------------------------------------------------------------------
test('R77-T2: DailyPulseStrip renders 今日/近7天 toggle, project rollups, 复制周报 label, and explicit type=button', () => {
  const fallback = sampleFallbackPulse();
  const digest = sampleWeeklyDigest();
  const weekly = dailyPulseHelpersMod.computeWeeklyPulseSummary({
    weeklyDigest: digest,
    fallbackPulse: fallback,
    archiveMode: 'active',
    date: '2026-12-25',
    today: '2026-12-25',
  });

  const baseProps = {
    date: '2026-12-25',
    collapsed: false,
    todoFocusOnly: false,
    modalityFocus: null,
    busy: false,
    onChangePulseWindow: () => {},
    onToggleCollapse: () => {},
    onToggleTodoFocus: () => {},
    onOpenAllDateTodos: () => {},
    onSelectModalityFocus: () => {},
    onToggleTodo: () => {},
    onSelectEntry: () => {},
    onOpenGraphNode: () => {},
  };

  const html1d = renderToStaticMarkup(
    createElement(dailyPulseStripMod.DailyPulseStrip, {
      ...baseProps,
      pulse: fallback,
      pulseWindow: '1d',
    }),
  );
  assert.ok(html1d.includes('data-testid="daily-pulse-window-1d"'));
  assert.ok(html1d.includes('data-testid="daily-pulse-window-7d"'));
  assert.ok(html1d.includes('复制简报'));
  assert.ok(!html1d.includes('复制周报'));

  const html7d = renderToStaticMarkup(
    createElement(dailyPulseStripMod.DailyPulseStrip, {
      ...baseProps,
      pulse: weekly,
      pulseWindow: '7d',
      weeklyDigest: digest,
    }),
  );
  assert.ok(html7d.includes('data-pulse-window="7d"'));
  assert.ok(html7d.includes('data-testid="daily-pulse-range-pill"'));
  assert.ok(html7d.includes('2026-12-19 ~ 2026-12-25'));
  assert.ok(html7d.includes('复制周报'));
  assert.ok(html7d.includes('智能质检中台'));
  assert.ok(html7d.includes('2 待办'));
  assert.ok(html7d.includes('已过节点'));
  assert.ok(html7d.includes('林知微'));

  // Every rendered <button> carries explicit type="button"
  const buttons = html7d.match(/<button\b[^>]*>/g) ?? [];
  assert.ok(buttons.length >= 6);
  for (const tag of buttons) {
    assert.ok(tag.includes('type="button"'), `Button missing type="button": ${tag}`);
  }

  // Loading state while 7d digest is fetching
  const htmlLoading = renderToStaticMarkup(
    createElement(dailyPulseStripMod.DailyPulseStrip, {
      ...baseProps,
      pulse: dailyPulseHelpersMod.computeWeeklyPulseSummary({
        weeklyDigest: null,
        fallbackPulse: fallback,
        archiveMode: 'active',
        date: '2026-12-25',
      }),
      pulseWindow: '7d',
      weeklyLoading: true,
      weeklyDigest: null,
    }),
  );
  assert.ok(htmlLoading.includes('正在汇总近 7 天工作脉络'));
});

// ---------------------------------------------------------------------------
// R77-T3: Command Palette (Ctrl+K) 3 Second Brain Power Actions
// ---------------------------------------------------------------------------
test('R77-T3: Command Palette registers and ranks 待跟进承诺, 近7天工作周报, and 外部代理 MCP 接入 actions and wires modal/main', () => {
  const actions = paletteHelpersMod.buildInstantActions({
    effectiveTheme: 'light',
    appearanceMode: 'light',
    today: '2026-12-25',
  });

  const ids = new Set(actions.map(a => a.id));
  assert.ok(ids.has('open_commitments'));
  assert.ok(ids.has('open_weekly_briefing'));
  assert.ok(ids.has('open_local_mcp'));

  // Chinese & English queries surface each action at #1
  assert.equal(paletteHelpersMod.filterInstantActions(actions, '承诺')[0]?.id, 'open_commitments');
  assert.equal(paletteHelpersMod.filterInstantActions(actions, '待跟进')[0]?.id, 'open_commitments');
  assert.equal(paletteHelpersMod.filterInstantActions(actions, 'commitments')[0]?.id, 'open_commitments');

  assert.equal(paletteHelpersMod.filterInstantActions(actions, '周报')[0]?.id, 'open_weekly_briefing');
  assert.equal(paletteHelpersMod.filterInstantActions(actions, '近7天')[0]?.id, 'open_weekly_briefing');
  assert.equal(paletteHelpersMod.filterInstantActions(actions, 'weekly')[0]?.id, 'open_weekly_briefing');

  assert.equal(paletteHelpersMod.filterInstantActions(actions, 'MCP')[0]?.id, 'open_local_mcp');
  assert.equal(paletteHelpersMod.filterInstantActions(actions, '外部代理')[0]?.id, 'open_local_mcp');
  assert.equal(paletteHelpersMod.filterInstantActions(actions, 'claude')[0]?.id, 'open_local_mcp');

  // Verify QuickSearchModal and main.tsx wiring
  const modalSrc = fs.readFileSync(path.resolve(root, 'src/features/search/QuickSearchModal.tsx'), 'utf8');
  assert.ok(modalSrc.includes("case 'open_commitments':"));
  assert.ok(modalSrc.includes("case 'open_weekly_briefing':"));
  assert.ok(modalSrc.includes("case 'open_local_mcp':"));
  assert.ok(modalSrc.includes("onOpenSettingsTarget('local_mcp')"));

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('timelineFocusRequest'));
  assert.ok(mainSrc.includes('onOpenCommitments'));
  assert.ok(mainSrc.includes('onOpenWeeklyBriefing'));
  assert.ok(mainSrc.includes("mode:'commitments'"));
  assert.ok(mainSrc.includes("mode:'weekly'"));
});

// ---------------------------------------------------------------------------
// R77-T4: TimelineWorkspace 7-Day Digest & Focus Request Integration + Contract
// ---------------------------------------------------------------------------
test('R77-T4: TimelineWorkspace fetches 7-day digest safely, handles one-shot focus requests, and kbContracts declares Phase 4 rollup fields', () => {
  const tlSrc = fs.readFileSync(path.resolve(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.ok(tlSrc.includes('kbGetDailyDigest({ date: date || null, days: 7, limit: 50 })'));
  assert.ok(!tlSrc.includes('days: 7, limit: 60'), 'Rust dispatch strictly validates KbGetDailyDigest.limit in 1..=50');
  assert.ok(tlSrc.includes('computeWeeklyPulseSummary'));
  assert.ok(tlSrc.includes("timelineFocusRequest.mode === 'commitments'"));
  assert.ok(tlSrc.includes("timelineFocusRequest.mode === 'weekly'"));
  assert.ok(tlSrc.includes('onConsumeFocusRequest?.()'));
  assert.ok(tlSrc.includes('onChangePulseWindow={next =>'));

  const contractsSrc = fs.readFileSync(path.resolve(root, 'src/kbContracts.ts'), 'utf8');
  assert.ok(contractsSrc.includes('export interface KbDailyDigestProjectRollup'));
  assert.ok(contractsSrc.includes('project_rollups?: KbDailyDigestProjectRollup[]'));
  assert.ok(contractsSrc.includes('voice_bookmark_rollup?: Record<string, number>'));
});

// ---------------------------------------------------------------------------
// R77-T5: Phase 3-5 :focus-visible & prefers-reduced-motion Accessibility Sweep
// ---------------------------------------------------------------------------
test('R77-T5: All Phase 3-5 interactive pills and controls define crisp :focus-visible outlines and reduced-motion rules', () => {
  const checks = [
    {
      file: 'src/styles/precision-aero.css',
      needles: ['.nav-return-pill:focus-visible', 'outline: 2px solid var(--accent-fill)'],
    },
    {
      file: 'src/features/timeline/timeline-kb.css',
      needles: [
        '.tl-pulse-window-btn:focus-visible',
        '.tl-pulse-copy-btn:focus-visible',
        '.tl-pulse-project-chip:focus-visible',
        'prefers-reduced-motion: reduce',
      ],
    },
    {
      file: 'src/features/graph/graph-flagship.css',
      needles: ['.graph-kind-pill:focus-visible', '.graph-copy-brief-btn:focus-visible'],
    },
    {
      file: 'src/features/events/events.css',
      needles: ['.source-transcript-nav-btn:focus-visible', '.source-transcript-jump-btn:focus-visible'],
    },
    {
      file: 'src/features/settings/local-mcp-card.css',
      needles: ['.local-mcp-client-tab:focus-visible', '.local-mcp-copy-btn:focus-visible'],
    },
  ];

  for (const { file, needles } of checks) {
    const css = fs.readFileSync(path.resolve(root, file), 'utf8');
    for (const needle of needles) {
      assert.ok(css.includes(needle), `${file} missing "${needle}"`);
    }
  }
});

// ---------------------------------------------------------------------------
// R77-T6: WCAG AA (>= 4.5:1) Light Pearl & Dark Obsidian Contrast + 1024x720 Sweep
// ---------------------------------------------------------------------------
test('R77-T6: Light Pearl & Dark Obsidian semantic tokens pass WCAG AA >= 4.5:1 and compact 1024x720 rules stay clean', () => {
  const hexToRgb = hex => {
    const h = hex.replace('#', '');
    return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)];
  };
  const relLum = ([r, g, b]) => {
    const f = c => {
      const s = c / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  };
  const contrast = (fg, bg) => {
    const l1 = relLum(hexToRgb(fg));
    const l2 = relLum(hexToRgb(bg));
    return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
  };

  for (const mode of ['light', 'dark']) {
    const tokens = appearanceMod.appearanceTokens({
      ...appearanceMod.defaultAppearance,
      mode,
    });
    const pairs = [
      ['ink/paper', tokens.ink, tokens.paper],
      ['muted/paper', tokens.muted, tokens.paper],
      ['muted/surface', tokens.muted, tokens.surface],
      ['muted/surface-alt', tokens.muted, tokens['surface-alt']],
      ['warning/warning-surface', tokens.warning, tokens['warning-surface']],
      ['positive/positive-surface', tokens.positive, tokens['positive-surface']],
      ['nav-ink/nav-bg', tokens['nav-ink'], tokens['nav-bg']],
    ];
    for (const [label, fg, bg] of pairs) {
      const ratio = contrast(fg, bg);
      assert.ok(
        ratio >= 4.5,
        `${mode} ${label} (${fg} on ${bg}) contrast ${ratio.toFixed(2)}:1 is below WCAG AA 4.5:1`,
      );
    }
  }

  // Calm warm amber (zero crimson) for PDF extension badge in chat.css
  const chatCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat.css'), 'utf8');
  assert.ok(!chatCss.includes('#B91C1C') && !chatCss.includes('#FEF2F2'), 'chat.css must not use crimson red for non-fatal PDF badge');

  // Compact 1024x720 single-row weekly pulse & fade-mask rules in timeline-kb.css
  const tlCss = fs.readFileSync(path.resolve(root, 'src/features/timeline/timeline-kb.css'), 'utf8');
  assert.ok(tlCss.includes('.tl-pulse-project-rollups,\n  .tl-pulse-commitments,\n  .tl-pulse-entities'));
  assert.ok(tlCss.includes('mask-image: linear-gradient(90deg'));
});
