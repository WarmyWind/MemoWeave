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
  const out = path.join(cacheDir, `mw-r40-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const gapHelpers = await loadTs('src/features/import/importGapHelpers.ts');
const batchImportsMod = await loadTs('src/features/import/BatchImports.tsx');
const budgetHelpers = await loadTs('src/features/settings/agentBudgetHelpers.ts');
const agentSettingsMod = await loadTs('src/features/settings/AgentSettingsPane.tsx');
const chatGuidanceMod = await loadTs('src/features/chat/chatBudgetGuidance.ts');
const chatTurnMod = await loadTs('src/features/chat/ChatLlmTurnArticle.tsx');

const baseSource = { device_id: 'dev-1', stream_id: 'str-1', sequence: 1 };
const baseRev = { entity_id: 'ent-1', revision_id: 'rev-1', number: 1 };

function makeBatchItem(overrides = {}) {
  return {
    id: 'item-1',
    source: baseSource,
    metadata: {
      id: 'file-1',
      name: 'Q4评审纪要.pdf',
      bytes: 4096,
      format: 'pdf',
      sha256: 'abc',
      modified_at: null,
      aliases: [],
    },
    state: 'partial',
    attempt: 1,
    result: {
      revision: baseRev,
      units: 12,
      gaps: 2,
      processing_ms: 85,
    },
    ...overrides,
  };
}

function makeAgentSettings(overrides = {}) {
  const budget = {
    account: 'root-harness-pi-v1',
    harness_id: 'pi',
    spent: 125_000,
    reserved: 0,
    limit: 1_000_000,
    remaining: 875_000,
    unlimited: false,
    reset_period: 'manual',
    last_reset_at: '2026-12-20T08:30:00Z',
    ...(overrides.budget || {}),
  };
  return {
    background_enabled: true,
    background_provider: 'pi',
    memory_enabled: true,
    execution_mode: 'request_approval',
    workspace_label: '默认工作区 (exports)',
    workspace_custom: false,
    configuration_state: 'ready',
    configured: true,
    enabled: true,
    provider: 'google-ai-ultra',
    model: 'gemini-4-neon',
    policy_revision: 3,
    cleanup_pending: false,
    token_limit: budget.limit,
    spent: budget.spent,
    reserved: budget.reserved,
    harness_id: budget.harness_id,
    ...overrides,
    budget,
  };
}

test('R40-T1: BatchOverviewList renders 部分提取 with tooltip and zero opaque 有缺口', () => {
  const html = renderToStaticMarkup(
    createElement(batchImportsMod.BatchOverviewList, {
      overviews: [
        {
          id: 'batch-1',
          revision: 1,
          purpose: 'background',
          expected: 5,
          created_ms: 1766200000000,
          cancelled: false,
          counts: { parsed: 3, partial: 2, failed: 0, queued: 0 },
        },
      ],
      activeId: 'batch-1',
      onSelect: () => {},
    }),
  );

  assert.ok(html.includes('已读取 3'), html);
  assert.ok(html.includes('部分提取 2'), html);
  assert.ok(html.includes(`title="${gapHelpers.PARTIAL_IMPORT_TOOLTIP}"`), html);
  assert.ok(!html.includes('有缺口'), html);
});

test('R40-T1: BatchItemRow renders plain-Chinese warning pills for Partial items without bare gap counts', () => {
  const partialPdf = makeBatchItem({
    state: 'partial',
    gap_reasons: [
      {
        code: 'scanned_or_blank_pdf_page',
        label: '部分 PDF 页面为纯图或空白页',
        detail: '第 3 页为纯图/空白页',
        count: 1,
        severity: 'warning',
      },
      {
        code: 'truncated_size_limit',
        label: '超出单文件长度上限已截断',
        detail: '第 4 个工作表起超出单文件长度上限',
        count: 1,
        severity: 'warning',
      },
    ],
  });

  const html = renderToStaticMarkup(
    createElement(batchImportsMod.BatchItemRow, { item: partialPdf }),
  );

  assert.ok(html.includes('部分提取'), html);
  assert.ok(html.includes(`title="${gapHelpers.PARTIAL_IMPORT_TOOLTIP}"`), html);
  assert.ok(html.includes('已提取 12 个片段'), html);
  assert.ok(html.includes('data-severity="warning"'), html);
  assert.ok(html.includes('data-gap-code="scanned_or_blank_pdf_page"'), html);
  assert.ok(html.includes('第 3 页为纯图/空白页'), html);
  assert.ok(html.includes('data-gap-code="truncated_size_limit"'), html);
  assert.ok(html.includes('超出单文件长度上限已截断（第 4 个工作表起超出单文件长度上限）'), html);
  assert.ok(!html.includes('有缺口'), html);
  assert.ok(!html.includes('项缺口'), html);
});

test('R40-T1: BatchItemRow renders calm collapsible 提取说明 for info-only Parsed .docx items', () => {
  const parsedDocx = makeBatchItem({
    state: 'parsed',
    metadata: {
      id: 'file-2',
      name: '2026项目规划.docx',
      bytes: 18432,
      format: 'docx',
      sha256: 'def',
      modified_at: null,
      aliases: [],
    },
    result: {
      revision: baseRev,
      units: 24,
      gaps: 3,
      processing_ms: 42,
    },
    gap_reasons: [
      {
        code: 'docx_header_footer',
        label: '跳过页眉/页脚/脚注，正文已提取',
        detail: '页眉、页脚',
        count: 2,
        severity: 'info',
      },
      {
        code: 'docx_complex_table',
        label: '含合并单元格/复杂表格，已按纯文本提取',
        detail: '第 1 个表格',
        count: 1,
        severity: 'info',
      },
      {
        code: 'docx_external_link',
        label: '含外部超链接（已保留文字）',
        detail: '含 2 处外部超链接',
        count: 2,
        severity: 'info',
      },
    ],
  });

  const html = renderToStaticMarkup(
    createElement(batchImportsMod.BatchItemRow, { item: parsedDocx }),
  );

  assert.ok(html.includes('data-tone="positive"'), html);
  assert.ok(html.includes('已读取，待工作整理'), html);
  assert.ok(!html.includes('部分提取'), html);
  assert.ok(!html.includes('data-severity="warning"'), html);
  assert.ok(html.includes('class="batch-gap-notes"'), html);
  assert.ok(html.includes('提取说明（3）'), html);
  assert.ok(html.includes('跳过页眉/页脚/脚注，正文已提取（页眉、页脚）'), html);
  assert.ok(html.includes('含合并单元格/复杂表格，已按纯文本提取（第 1 个表格）'), html);
  assert.ok(html.includes('含外部超链接（已保留文字） · 2 处'), html);
  assert.ok(!html.includes('有缺口'), html);
});

test('R40-T1: Historical item with gaps > 0 and no gap_reasons falls back cleanly and BatchImports has zero 有缺口', () => {
  const legacyItem = makeBatchItem({
    state: 'partial',
    result: { revision: baseRev, units: 8, gaps: 3, processing_ms: 60 },
  });
  const html = renderToStaticMarkup(
    createElement(batchImportsMod.BatchItemRow, { item: legacyItem }),
  );
  assert.ok(html.includes('部分提取'), html);
  assert.ok(html.includes('含未完全解析的局部内容，其余正文已提取（共 3 处局部内容未完整识别）'), html);
  assert.ok(!html.includes('有缺口'), html);

  const batchSrc = fs.readFileSync(path.resolve(root, 'src/features/import/BatchImports.tsx'), 'utf8');
  const helperSrc = fs.readFileSync(path.resolve(root, 'src/features/import/importGapHelpers.ts'), 'utf8');
  assert.ok(!batchSrc.includes('有缺口'), 'BatchImports.tsx must not contain opaque 有缺口');
  assert.ok(!helperSrc.includes('有缺口'), 'importGapHelpers.ts must not contain opaque 有缺口');
});

test('R40-T2: AgentBudgetControl renders capped controls, presets, auto-reset cycles, reset button, and per-harness summary', () => {
  const settings = makeAgentSettings({
    harness_budgets: [
      {
        account: 'root-codex-question-v1',
        harness_id: 'codex',
        spent: 42_000,
        reserved: 0,
        limit: 1_000_000,
        remaining: 958_000,
        unlimited: false,
        reset_period: 'manual',
      },
      {
        account: 'root-harness-pi-v1',
        harness_id: 'pi',
        spent: 125_000,
        reserved: 0,
        limit: 1_000_000,
        remaining: 875_000,
        unlimited: false,
        reset_period: 'daily',
        last_reset_at: '2026-12-20T08:30:00Z',
      },
      {
        account: 'root-harness-hermes-v1',
        harness_id: 'hermes',
        spent: 310_000,
        reserved: 0,
        limit: 5_000_000,
        unlimited: true,
        reset_period: 'monthly',
      },
    ],
    budget: {
      account: 'root-harness-pi-v1',
      harness_id: 'pi',
      spent: 125_000,
      reserved: 0,
      limit: 1_000_000,
      remaining: 875_000,
      unlimited: false,
      reset_period: 'daily',
      last_reset_at: '2026-12-20T08:30:00Z',
    },
  });

  const html = renderToStaticMarkup(
    createElement(agentSettingsMod.AgentBudgetControl, {
      settings,
      agentName: 'Pi CLI',
      disabled: false,
      customLimitInput: '1000000',
      onCustomLimitChange: () => {},
      onSaveCustomLimit: () => {},
      onSelectPreset: () => {},
      onToggleUnlimited: () => {},
      onChangeResetPeriod: () => {},
      onReset: () => {},
    }),
  );

  assert.ok(html.includes('本机调用额度'), html);
  assert.ok(html.includes('Pi CLI'), html);
  assert.ok(html.includes('已计 125,000 tokens / 上限 1,000,000'), html);
  assert.ok(html.includes('剩余 875,000 tokens'), html);
  assert.ok(html.includes('不限额度（订阅制推荐）'), html);
  assert.ok(html.includes('data-testid="agent-budget-capped-controls"'), html);
  assert.ok(html.includes('>100 万<'), html);
  assert.ok(html.includes('>500 万<'), html);
  assert.ok(html.includes('>2000 万<'), html);
  assert.ok(html.includes('保存上限'), html);
  assert.ok(html.includes('>手动<'), html);
  assert.ok(html.includes('>每日<'), html);
  assert.ok(html.includes('>每月<'), html);
  assert.ok(html.includes('清零计数'), html);
  assert.ok(html.includes('上次重置：'), html);
  assert.ok(html.includes('data-testid="agent-budget-harnesses"'), html);
  assert.ok(html.includes('各代理独立计数'), html);
  assert.ok(html.includes('Codex'), html);
  assert.ok(html.includes('Hermes Agent'), html);
  assert.ok(html.includes('data-harness="pi" data-active="true"'), html);
});

test('R40-T2: AgentBudgetControl unlimited mode hides cap progress while preserving usage count & reset controls', () => {
  const unlimitedSettings = makeAgentSettings({
    budget: {
      account: 'root-harness-hermes-v1',
      harness_id: 'hermes',
      spent: 1_540_000,
      reserved: 0,
      limit: 1_000_000,
      unlimited: true,
      reset_period: 'monthly',
    },
  });

  const html = renderToStaticMarkup(
    createElement(agentSettingsMod.AgentBudgetControl, {
      settings: unlimitedSettings,
      agentName: 'Hermes Agent',
      disabled: false,
      customLimitInput: '1000000',
      onCustomLimitChange: () => {},
      onSaveCustomLimit: () => {},
      onSelectPreset: () => {},
      onToggleUnlimited: () => {},
      onChangeResetPeriod: () => {},
      onReset: () => {},
    }),
  );

  assert.ok(html.includes('已计 1,540,000 tokens · 不限上限'), html);
  assert.ok(html.includes('不限额度（订阅制推荐）'), html);
  assert.ok(!html.includes('data-testid="agent-budget-capped-controls"'), html);
  assert.ok(html.includes('清零计数'), html);
  assert.ok(html.includes('>每月<'), html);

  // Input validation helper boundaries
  assert.equal(budgetHelpers.parseBudgetLimitInput('999').ok, false);
  assert.equal(budgetHelpers.parseBudgetLimitInput('0').ok, false);
  assert.equal(budgetHelpers.parseBudgetLimitInput('-1000').ok, false);
  assert.equal(budgetHelpers.parseBudgetLimitInput('abc').ok, false);
  assert.deepEqual(budgetHelpers.parseBudgetLimitInput('1000'), { ok: true, value: 1000 });
  assert.deepEqual(budgetHelpers.parseBudgetLimitInput('5,000,000'), { ok: true, value: 5_000_000 });
});

test('R40-T2: Chat egress_budget failure renders clear Chinese guidance and 1-click 前往调整额度 action', () => {
  assert.equal(chatGuidanceMod.isEgressBudgetError('egress_budget', ''), true);
  assert.equal(chatGuidanceMod.isEgressBudgetError(undefined, 'failed (egress_budget)'), true);
  assert.equal(chatGuidanceMod.isEgressBudgetError('rate_limited', '429'), false);

  const html = renderToStaticMarkup(
    createElement(chatTurnMod.ChatLlmTurnArticle, {
      entry: {
        id: 'turn-budget-1',
        question: '帮我整理本周项目进展',
        pending: false,
        createdAtMs: 1766200000000,
        modelLabel: 'Pi CLI',
        message: {
          id: 'turn-budget-1',
          state: 'failed',
          detail:
            '本次回答已触达本机调用额度上限，请前往「设置 → 模型与对话 → 本机调用额度」提高上限、切换为「不限额度（订阅制推荐）」或点击「清零计数」后重试。（egress_budget）',
          error_code: 'egress_budget',
          answer: null,
          markdown: null,
          citations: [],
          query_revision: 1,
          can_adjust: false,
          scope_label: '',
        },
      },
      harnessName: 'Pi CLI',
      phases: { failed: '本次回答未完成' },
      submitting: false,
      hasPending: false,
      approvingId: null,
      drawerMessageId: null,
      onRegenerate: () => {},
      onDelete: () => {},
      onDecideApproval: () => {},
      onToggleSources: () => {},
      onAdjust: () => {},
      onModelSettings: () => {},
    }),
  );

  assert.ok(html.includes('设置 → 模型与对话 → 本机调用额度'), html);
  assert.ok(html.includes('不限额度（订阅制推荐）'), html);
  assert.ok(html.includes('清零计数'), html);
  assert.ok(html.includes('class="turn-feedback-action"'), html);
  assert.ok(html.includes('前往调整额度'), html);
  assert.ok(html.includes('重试'), html);
});
