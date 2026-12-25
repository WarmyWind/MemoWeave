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
  const out = path.join(cacheDir, `mw-r71-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const assistMod = await loadTs('src/features/chat/composerAssistHelpers.ts');
const insightsMod = await loadTs('src/features/chat/chatEvidenceInsights.ts');
const insightsViewMod = await loadTs('src/features/chat/AnswerInsightsStrip.tsx');
const sourcesMod = await loadTs('src/features/chat/SourcesDrawer.tsx');
const toolFmtMod = await loadTs('src/features/chat/toolStepFormat.ts');
const shortcutsDataMod = await loadTs('src/components/keyboardShortcutsData.ts');
const shortcutsModalMod = await loadTs('src/components/KeyboardShortcutsModal.tsx');
const paletteMod = await loadTs('src/features/search/commandPaletteHelpers.ts');
const localMcpMod = await loadTs('src/features/settings/LocalMcpCard.tsx');

// ---------------------------------------------------------------------------
// R71-T1: Composer Smart Slash `/` & Entity `@` Mention Assist Helpers
// ---------------------------------------------------------------------------
test('R71-T1: Slash workflow & @ entity mention detection, filtering, email safety, and caret math', () => {
  assert.equal(assistMod.COMPOSER_SLASH_WORKFLOWS.length, 6);
  const labels = assistMod.COMPOSER_SLASH_WORKFLOWS.map(w => w.label);
  for (const required of ['今日复盘', '近期推进', '承诺与待办梳理', '决策变化回顾', '跨源资料对比', '会议纪要提炼']) {
    assert.ok(labels.includes(required), `Missing required slash workflow: ${required}`);
  }

  // Slash triggers at start of input or start of new line only
  assert.deepEqual(assistMod.detectComposerTrigger('/', 1), { kind: 'slash', start: 0, end: 1, query: '' });
  assert.deepEqual(assistMod.detectComposerTrigger('/复盘', 3), { kind: 'slash', start: 0, end: 3, query: '复盘' });
  assert.deepEqual(assistMod.detectComposerTrigger('第一行\n/todo', 9), { kind: 'slash', start: 4, end: 9, query: 'todo' });
  // Non-triggers: mid-sentence paths, URLs, double-slash, or with spaces
  assert.equal(assistMod.detectComposerTrigger('对比 A/B 方案', 6), null);
  assert.equal(assistMod.detectComposerTrigger('https://example.com', 19), null);
  assert.equal(assistMod.detectComposerTrigger('//comment', 9), null);
  assert.equal(assistMod.detectComposerTrigger('/今日复盘 补充', 8), null);

  // @ mention triggers at start or after whitespace / CJK punctuation
  assert.deepEqual(assistMod.detectComposerTrigger('@', 1), { kind: 'mention', start: 0, end: 1, query: '' });
  assert.deepEqual(assistMod.detectComposerTrigger('帮我总结 @灯塔', 8), { kind: 'mention', start: 5, end: 8, query: '灯塔' });
  assert.deepEqual(assistMod.detectComposerTrigger('关于，@张三', 6), { kind: 'mention', start: 3, end: 6, query: '张三' });
  // Email addresses MUST NOT falsely trigger @ mention
  assert.equal(assistMod.detectComposerTrigger('联系 alice@example.com', 20), null);
  assert.equal(assistMod.detectComposerTrigger('bob@corp', 8), null);

  // Workflow fuzzy search (Chinese & English aliases)
  const decisionHits = assistMod.filterSlashWorkflows('decision');
  assert.equal(decisionHits[0]?.id, 'decision_evolution');
  const todoHits = assistMod.filterSlashWorkflows('承诺');
  assert.equal(todoHits[0]?.id, 'commitments_todos');

  // Entity mention filtering excludes archived & internal placeholders, prioritizes projects/people
  const nodes = [
    { id: 'n1', kind: 'project', label: '灯塔计划', summary: 'Q4 桌面架构升级', aliases: ['LH-2026'], tags: ['核心'], verified: true, archived: false, origin: 'system', availability: 'ready', evidence_count: 8, matched: false },
    { id: 'n2', kind: 'person', label: '林峰', summary: '客户端负责人', aliases: ['Lin'], tags: ['研发'], verified: true, archived: false, origin: 'system', availability: 'ready', evidence_count: 4, matched: false },
    { id: 'n3', kind: 'project', label: '旧版归档项目', summary: '', aliases: [], tags: [], verified: true, archived: true, origin: 'system', availability: 'ready', evidence_count: 9, matched: false },
    { id: 'n4', kind: 'person', label: 'entity:raw-placeholder', summary: '', aliases: [], tags: [], verified: false, archived: false, origin: 'system', availability: 'ready', evidence_count: 1, matched: false },
  ];
  const allActive = assistMod.filterMentionEntities(nodes, '', 8);
  assert.deepEqual(allActive.map(n => n.id), ['n1', 'n2']);
  const byAlias = assistMod.filterMentionEntities(nodes, 'lh-2026', 8);
  assert.equal(byAlias.length, 1);
  assert.equal(byAlias[0].label, '灯塔计划');

  // Completion splice preserves trailing text and adds clean space after @mention
  const mentionTrig = assistMod.detectComposerTrigger('总结 @灯 的进展', 5);
  assert.ok(mentionTrig);
  const completed = assistMod.applyComposerCompletion('总结 @灯 的进展', mentionTrig, assistMod.formatMentionInsertion('灯塔计划'));
  assert.equal(completed.nextText, '总结 @灯塔计划 的进展');
  assert.equal(completed.nextCaret, '总结 @灯塔计划'.length);

  const slashTrig = assistMod.detectComposerTrigger('/today', 6);
  const slashDone = assistMod.applyComposerCompletion('/today', slashTrig, assistMod.COMPOSER_SLASH_WORKFLOWS[0].template);
  assert.equal(slashDone.nextText, assistMod.COMPOSER_SLASH_WORKFLOWS[0].template);
  assert.equal(slashDone.nextCaret, slashDone.nextText.length);
});

// ---------------------------------------------------------------------------
// R71-T2: Cross-Modal Evidence Metadata, SourcesDrawer, and AnswerInsightsStrip
// ---------------------------------------------------------------------------
test('R71-T2: Cross-modal badges, timestamps, decision evolutions, commitments, and follow-up chips', () => {
  const docCit = {
    id: 'S1',
    label: 'D:\\Work\\灯塔计划\\2026-04-01_架构评审.md',
    text: '初版决定使用方案 A。',
    truncated: false,
    source_kind: 'imported_file',
    occurred_date: '2026-04-01',
    occurred_time: '10:30',
  };
  const voiceCit = {
    id: 'S2',
    label: '[语音 · 2026-04-08 15:20] 架构同步会',
    text: '讨论后改为方案 B，林峰周五前交付压测报告。',
    truncated: false,
    source_kind: 'audio_recording',
    correlation_reasons: ['共同项目：灯塔计划'],
  };
  const screenCit = {
    id: 'S3',
    label: '性能监控面板',
    text: '[屏幕 · 2026-04-08 15:35] P99 延迟 18ms',
    truncated: false,
    source_kind: 'screen_capture',
  };

  const voiceMeta = insightsMod.resolveCitationEvidenceMeta(voiceCit);
  assert.equal(voiceMeta.modality, 'voice');
  assert.equal(voiceMeta.modalityLabel, '语音');
  assert.equal(voiceMeta.timestampLabel, '2026-04-08 15:20');
  assert.deepEqual(voiceMeta.correlationReasons, ['共同项目：灯塔计划']);

  const screenMeta = insightsMod.resolveCitationEvidenceMeta(screenCit);
  assert.equal(screenMeta.modality, 'screen');
  assert.equal(screenMeta.timestampLabel, '2026-04-08 15:35');

  const cross = insightsMod.summarizeCrossModalCitations([docCit, voiceCit, screenCit]);
  assert.equal(cross.isCrossModal, true);
  assert.equal(cross.summaryLabel, '跨源佐证 · 文档 + 语音 + 屏幕');

  // SourcesDrawer renders cross-modal bar, modality filters, timestamps, and preserves subtitle
  const drawerHtml = renderToStaticMarkup(
    createElement(sourcesMod.SourcesDrawer, {
      citations: [docCit, voiceCit, screenCit],
      onClose: () => {},
    }),
  );
  assert.ok(drawerHtml.includes('data-testid="sources-cross-modal-bar"'));
  assert.ok(drawerHtml.includes('跨源佐证 · 文档 + 语音 + 屏幕'));
  assert.ok(drawerHtml.includes('2026-04-08 15:20'));
  assert.ok(drawerHtml.includes('共同项目：灯塔计划'));

  // AnswerInsightsStrip renders optional DecisionEvolution, OpenCommitment & contextual follow-ups
  const evo = {
    subject: '灯塔计划存储方案',
    dimension: '架构选型',
    status: 'superseded',
    previous: { id: 'S1', title: '架构评审', date: '2026-04-01', modality: 'document', value: '方案 A', excerpt: '初版用 A' },
    latest: { id: 'S2', title: '架构同步会', date: '2026-04-08', modality: 'voice', value: '方案 B', excerpt: '改为 B' },
    summary: '4月8日语音会议已将架构选型更新为方案 B。',
  };
  const commitment = {
    id: 'cm1',
    text: '交付性能压测报告',
    owner: '林峰',
    due_hint: '本周五前',
    subject: '灯塔计划',
    source_id: 'S2',
    source_label: '架构同步会',
    modality: 'voice',
    occurred_date: '2026-04-08',
    evidence_quote: '林峰周五前把压测报告发出来',
    confidence: 0.92,
  };
  const stripHtml = renderToStaticMarkup(
    createElement(insightsViewMod.AnswerInsightsStrip, {
      question: '灯塔计划最近进展如何？',
      answer: '灯塔计划已将存储方案从方案 A 更新为方案 B，林峰将于本周五前交付压测报告。',
      citations: [docCit, voiceCit],
      decisionEvolutions: [evo],
      openCommitments: [commitment],
      showFollowups: true,
      onSelectFollowup: () => {},
    }),
  );
  assert.ok(stripHtml.includes('决策演进脉络'));
  assert.ok(stripHtml.includes('决议已更新'));
  assert.ok(stripHtml.includes('方案 A'));
  assert.ok(stripHtml.includes('方案 B'));
  assert.ok(stripHtml.includes('待跟进承诺与行动项'));
  assert.ok(stripHtml.includes('林峰'));
  assert.ok(stripHtml.includes('本周五前'));
  assert.ok(stripHtml.includes('data-testid="chat-followup-chips"'));

  // Gracefully renders nothing when optional intelligence is absent and showFollowups is false
  const emptyHtml = renderToStaticMarkup(
    createElement(insightsViewMod.AnswerInsightsStrip, {
      question: '你好',
      answer: '你好！',
      citations: [],
      showFollowups: false,
    }),
  );
  assert.equal(emptyHtml, '');
});

// ---------------------------------------------------------------------------
// R71-T3: Scheme 2A Tool Step Formatting Covers All 10 AppControlRegistry Tools
// ---------------------------------------------------------------------------
test('R71-T3: formatToolStepSummary formats all 10 canonical AppControlRegistry tools into calm Chinese', () => {
  const expectedTools = [
    ['memoweave_ui_preferences', '调整界面偏好'],
    ['memoweave_export_knowledge', '导出知识文档'],
    ['memoweave_kb_query', '查询知识图谱与记忆'],
    ['memoweave_kb_manage', '整理知识图谱与记录'],
    ['memoweave_tasks_and_notices', '查看待办与通知'],
    ['memoweave_capture_and_perception', '管理感知与采集'],
    ['memoweave_app_settings', '查看与调整应用设置'],
    ['memoweave_agent_and_models', '检查模型与对话助手'],
    ['memoweave_phone_sync', '管理手机端同步'],
    ['memoweave_workspace_navigate', '切换工作区视图'],
  ];
  for (const [toolName, expectedLabel] of expectedTools) {
    assert.equal(toolFmtMod.MEMOWEAVE_TOOL_LABELS[toolName], expectedLabel);
    const formatted = toolFmtMod.formatToolStepSummary({
      id: toolName,
      kind: 'mcpToolCall',
      summary: `调用工具: ${toolName}`,
      status: 'completed',
    });
    assert.equal(formatted.actionLabel, expectedLabel);
    assert.ok(!formatted.headline.includes('memoweave_'), `Leaked raw tool name: ${formatted.headline}`);
  }

  const withVerb = toolFmtMod.formatToolStepSummary({
    id: 'verb-1',
    kind: 'mcpToolCall',
    summary: 'memoweave_kb_query: action=search_timeline, 2026-04',
    status: 'completed',
  });
  assert.equal(withVerb.actionLabel, '查询知识图谱与记忆');
  assert.ok(withVerb.inputDetail?.includes('筛选时间线'));
});

// ---------------------------------------------------------------------------
// R71-T4: Keyboard Shortcuts Overlay (`Ctrl+/` & `?`), Focus Trap, and Command Palette
// ---------------------------------------------------------------------------
test('R71-T4: KeyboardShortcutsModal trigger logic, SSR rendering, and Ctrl+K command entry', () => {
  // Ctrl+/ toggles anywhere (even inside an input) unless IME composing
  assert.equal(
    shortcutsDataMod.resolveShortcutsOverlayAction(
      { key: '/', ctrlKey: true },
      { tagName: 'TEXTAREA' },
      false,
    ),
    'toggle',
  );
  assert.equal(
    shortcutsDataMod.resolveShortcutsOverlayAction(
      { key: '/', ctrlKey: true, isComposing: true },
      { tagName: 'DIV' },
      false,
    ),
    null,
  );

  // `?` opens ONLY outside editable inputs and when no modal is open
  assert.equal(
    shortcutsDataMod.resolveShortcutsOverlayAction(
      { key: '?', shiftKey: true },
      { tagName: 'DIV' },
      false,
    ),
    'open',
  );
  assert.equal(
    shortcutsDataMod.resolveShortcutsOverlayAction(
      { key: '?', shiftKey: true },
      { tagName: 'INPUT' },
      false,
    ),
    null,
  );
  assert.equal(
    shortcutsDataMod.resolveShortcutsOverlayAction(
      { key: '?', shiftKey: true },
      { tagName: 'DIV', isContentEditable: true },
      false,
    ),
    null,
  );
  assert.equal(
    shortcutsDataMod.resolveShortcutsOverlayAction(
      { key: '?', shiftKey: true },
      { tagName: 'DIV' },
      true,
    ),
    null,
  );

  // SSR render covers all 4 workbench shortcut categories
  const html = renderToStaticMarkup(
    createElement(shortcutsModalMod.KeyboardShortcutsModal, { open: true, onClose: () => {} }),
  );
  assert.ok(html.includes('data-testid="keyboard-shortcuts-modal"'));
  assert.ok(html.includes('aria-modal="true"'));
  assert.ok(html.includes('全局工作台'));
  assert.ok(html.includes('对话与快捷输入'));
  assert.ok(html.includes('记忆知识图谱'));
  assert.ok(html.includes('时间线与速记'));

  // Closed renders empty
  assert.equal(
    renderToStaticMarkup(
      createElement(shortcutsModalMod.KeyboardShortcutsModal, { open: false, onClose: () => {} }),
    ),
    '',
  );

  // Discoverable in Command Palette via query "快捷键"
  const actions = paletteMod.buildInstantActions({
    effectiveTheme: 'light',
    appearanceMode: 'light',
  });
  const filtered = paletteMod.filterInstantActions(actions, '快捷键');
  assert.equal(filtered[0]?.id, 'open_shortcuts');
  assert.equal(filtered[0]?.shortcut, 'Ctrl+/');
});

// ---------------------------------------------------------------------------
// R71-T5: Settings, Sources, Phone Sync, Backup & Escape/Calm-Copy Contracts
// ---------------------------------------------------------------------------
test('R71-T5: Wave 2 detail perfection contracts across Settings, MCP, Watched Folders, Phone & Backup', () => {
  // 1. LocalMcpCard exposes one-click discovery path copy button while preserving security invariants
  const mcpHtml = renderToStaticMarkup(
    createElement(localMcpMod.LocalMcpCard, {
      connected: true,
      refreshRevision: 1,
      initialStatus: {
        enabled: true,
        running: true,
        bind_url: 'http://127.0.0.1:41234',
        discovery_path: 'C:\\Users\\Test\\AppData\\Local\\MemoWeave\\profiles\\default\\local-mcp-bridge.json',
        token_hint: 'a1b2••••c3d4',
      },
    }),
  );
  assert.ok(mcpHtml.includes('aria-label="复制发现文件路径"'));

  // 2. WatchedFoldersCard hover uses calm amber (--warning) rather than aggressive crimson (--danger)
  const watchedCss = fs.readFileSync(path.join(root, 'src/features/settings/watched-folders.css'), 'utf8');
  assert.match(watchedCss, /\.watched-folder-remove-btn:hover:not\(:disabled\)[\s\S]*?var\(--warning\)/);
  assert.doesNotMatch(watchedCss, /\.watched-folder-remove-btn:hover:not\(:disabled\)[\s\S]*?var\(--danger\)/);

  // 3. IME + capture-phase Escape guards in ChatComposerPrimitives, SettingsWorkspace, PhoneSyncPane, BackupRestoreWizard & main.tsx
  const composerSrc = fs.readFileSync(path.join(root, 'src/features/chat/ChatComposerPrimitives.tsx'), 'utf8');
  assert.ok(composerSrc.includes("window.addEventListener('keydown', onWindowKey, true)"));
  assert.ok(composerSrc.includes('e.isComposing || e.keyCode === 229'));
  assert.ok(
    composerSrc.includes("document.querySelector('dialog[open], [aria-modal=\"true\"]')"),
    'ComposerAssist capture Escape must yield to topmost open modals/dialogs',
  );
  assert.ok(
    composerSrc.includes('onBlur={() => {') && composerSrc.includes('setDismissedKey(triggerKey)'),
    'ComposerAssist must dismiss cleanly on textarea blur / click-outside',
  );
  const assistPopoverSrc = fs.readFileSync(path.join(root, 'src/features/chat/ComposerAssistPopover.tsx'), 'utf8');
  assert.ok(
    assistPopoverSrc.includes('onMouseDown={e => e.preventDefault()}'),
    'ComposerAssistPopover root must preserve textarea focus during mouse click/scroll inside popover',
  );

  const settingsSrc = fs.readFileSync(path.join(root, 'src/features/settings/SettingsWorkspace.tsx'), 'utf8');
  assert.ok(settingsSrc.includes('e.isComposing'));

  const phoneSrc = fs.readFileSync(path.join(root, 'src/features/settings/PhoneSyncPane.tsx'), 'utf8');
  assert.ok(phoneSrc.includes("window.addEventListener('keydown', onKey, true)"));
  assert.ok(phoneSrc.includes('phone-empty-state'));

  const restoreSrc = fs.readFileSync(path.join(root, 'src/features/settings/BackupRestoreWizard.tsx'), 'utf8');
  assert.ok(restoreSrc.includes("window.addEventListener('keydown', onKey, true)"));

  const mainSrc = fs.readFileSync(path.join(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('shortcutsOpen'));
  assert.ok(mainSrc.includes('KeyboardShortcutsModal'));

  // 4. Precision Aero reduced-motion guard covers new animated Wave 2 surfaces
  const aeroCss = fs.readFileSync(path.join(root, 'src/styles/precision-aero.css'), 'utf8');
  assert.ok(aeroCss.includes('.shortcuts-modal'));
  assert.ok(aeroCss.includes('.composer-assist-popover'));
});
