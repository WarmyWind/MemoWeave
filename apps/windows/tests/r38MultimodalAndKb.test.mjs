import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');

async function loadTs(relPath) {
  const bundled = await build({
    entryPoints: [path.resolve(root, relPath)],
    bundle: true,
    format: 'esm',
    platform: 'neutral',
    write: false,
  });
  const url = `data:text/javascript;base64,${Buffer.from(bundled.outputFiles[0].text, 'utf8').toString('base64')}`;
  return import(url);
}

const toolStep = await loadTs('src/features/chat/toolStepFormat.ts');
const prof = await loadTs('src/features/settings/r38ProfileBriefingHelpers.ts');
const vaultUndo = await loadTs('src/features/graph/kbVaultUndoHelpers.ts');

test('R37-02 & Track 23A: Sonner z-index clears SourceDrawer and visual tool step formats cleanly', () => {
  const dsCss = fs.readFileSync(path.resolve(root, 'src/styles/design-system.css'), 'utf8');
  assert.match(dsCss, /\[data-sonner-toaster\]\[data-x-position="center"\][\s\S]*?z-index:\s*1200\s*!important/);

  assert.equal(toolStep.MEMOWEAVE_TOOL_LABELS.memoweave_list_visual_sources, '检索视觉截图');
  const mcpStep = toolStep.formatToolStepSummary({
    kind: 'tool',
    summary: 'mcp__memoweave_kb__memoweave_list_visual_sources: Q3 架构图',
    status: 'done',
  });
  assert.equal(mcpStep.headline, '检索视觉截图 · Q3 架构图');

  const cliStep = toolStep.formatToolStepSummary({
    kind: 'command',
    summary: 'python memoweave_kb_cli.py list-visual-sources --query "PPT 图表"',
    status: 'done',
  });
  assert.equal(cliStep.headline, '检索视觉截图 · PPT 图表');

  const pcpSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/PerceptionPolicyPane.tsx'), 'utf8');
  assert.match(pcpSrc, /allow_visual_chat_context/);
  assert.match(pcpSrc, /允许对话读取相关截图与图片原件（视觉问答）/);
});

test('Track 23B: UserMemoryProfile chip, glossary, and validation helpers', () => {
  const added = prof.addProfileChips(['灯塔计划'], 'PU4, 灯塔计划， 织记桌面；Alpha');
  assert.deepEqual(added, ['灯塔计划', 'PU4', '织记桌面', 'Alpha']);
  assert.deepEqual(prof.removeProfileChip(added, 'pu4'), ['灯塔计划', '织记桌面', 'Alpha']);

  const glossary = prof.parseGlossaryLines('LH-2026 = 灯塔计划\n  \nLH-2026 = 灯塔计划\nPU4 = 第四代引擎');
  assert.deepEqual(glossary, ['LH-2026 = 灯塔计划', 'PU4 = 第四代引擎']);
  assert.equal(prof.formatGlossaryLines(glossary), 'LH-2026 = 灯塔计划\nPU4 = 第四代引擎');

  assert.equal(
    prof.validateUserMemoryProfileDraft({
      enabled: true,
      display_role: '架构师',
      reporting_style: '结论先行',
      focus_projects: ['灯塔计划'],
      domain_glossary: glossary,
      custom_preferences: '简洁准确',
    }),
    null,
  );
  assert.ok(
    prof.validateUserMemoryProfileDraft({
      enabled: true,
      display_role: '甲'.repeat(257),
      reporting_style: '',
      focus_projects: [],
      domain_glossary: [],
      custom_preferences: '',
    }),
  );
});

test('Track 23C: WorkBriefing schedule badge, HM validation, and section summaries', () => {
  assert.equal(prof.isValidHm('18:30'), true);
  assert.equal(prof.isValidHm('09:00'), true);
  assert.equal(prof.isValidHm('24:00'), false);
  assert.equal(prof.isValidHm('9:00'), false);

  assert.equal(
    prof.formatBriefingScheduleBadge({
      daily_enabled: true,
      daily_hm: '18:30',
      weekly_enabled: true,
      weekly_weekday: 1,
      weekly_hm: '09:00',
      updated_at_ms: 0,
    }),
    '每日 18:30 · 每周一 09:00',
  );
  assert.equal(prof.formatBriefingKindLabel('daily'), '每日简报');
  assert.equal(prof.formatBriefingKindLabel('weekly'), '每周周报');

  const sum = prof.summarizeBriefingSections({
    id: 'b1',
    kind: 'daily',
    period_label: '2026-12-20',
    title: '今日工作简报',
    summary_md: '',
    progress_items: ['完成多模态检索', '通过回归门禁'],
    open_todos: ['跟进压测'],
    conflicts: ['预算口径待确认'],
    deadlines: ['12-25 封板'],
    refined_by_ai: false,
    dismissed: false,
    created_at_ms: 1,
  });
  assert.equal(sum.totalItems, 5);
  assert.equal(sum.badgeText, '2 项进展 · 1 项待办 · 1 项冲突 · 1 项截止');

  const ergoBridge = fs.readFileSync(path.resolve(root, 'src/bridge/ergonomics.ts'), 'utf8');
  assert.match(ergoBridge, /briefing_kind:\s*briefingKind/);
  const tlSrc = fs.readFileSync(path.resolve(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.match(tlSrc, /WorkBriefingsBanner/);
  const setSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/SettingsWorkspace.tsx'), 'utf8');
  assert.match(setSrc, /UserMemoryProfileCard/);
  assert.match(setSrc, /WorkBriefingsCard/);
});

test('Track 24A & 24B: Obsidian Vault receipt stats, KbUndoState tooltips, and keyboard guards', () => {
  assert.equal(vaultUndo.deriveDefaultVaultDir('C:\\Users\\A\\AppData\\Local\\MemoWeave\\runtimes'), 'C:\\Users\\A\\AppData\\Local\\MemoWeave\\obsidian-vault');
  assert.equal(vaultUndo.validateVaultDirPath('D:\\Obsidian\\MemoWeave'), null);
  assert.ok(vaultUndo.validateVaultDirPath(''));
  assert.ok(vaultUndo.validateVaultDirPath('D:\\Obsidian\\..\\secret'));

  const expStats = vaultUndo.formatVaultExportStats({
    output_dir: 'D:\\Vault',
    exported_nodes: 12,
    exported_edges: 18,
    written_files: 13,
    skipped_unchanged: 0,
    summary: 'ok',
  });
  assert.deepEqual(expStats.map(s => s.value), [12, 18, 13, 0]);

  const impStats = vaultUndo.formatVaultImportStats({
    input_dir: 'D:\\Vault',
    scanned_files: 14,
    created_nodes: 3,
    updated_nodes: 2,
    created_edges: 5,
    skipped_unchanged: 9,
    summary: 'ok',
  });
  assert.deepEqual(impStats.map(s => s.value), [3, 2, 5, 9]);

  assert.equal(vaultUndo.formatUndoTooltip({ can_undo: true, can_redo: false, undo_label: '新建节点「灯塔」', undo_depth: 1, redo_depth: 0 }), '撤销：新建节点「灯塔」 (Ctrl+Z)');
  assert.equal(vaultUndo.formatUndoTooltip({ can_undo: false, can_redo: false, undo_depth: 0, redo_depth: 0 }), '暂无可撤销的图谱编辑 (Ctrl+Z)');
  assert.equal(vaultUndo.formatRedoTooltip({ can_undo: false, can_redo: true, redo_label: '删除关系', undo_depth: 0, redo_depth: 1 }), '重做：删除关系 (Ctrl+Y)');

  assert.equal(vaultUndo.isEditableShortcutTarget({ tagName: 'INPUT' }), true);
  assert.equal(vaultUndo.isEditableShortcutTarget({ tagName: 'TEXTAREA' }), true);
  assert.equal(vaultUndo.isEditableShortcutTarget({ tagName: 'DIV', isContentEditable: true }), true);
  assert.equal(vaultUndo.isEditableShortcutTarget({ tagName: 'BUTTON', isContentEditable: false }), false);

  assert.equal(vaultUndo.resolveUndoRedoShortcut({ key: 'z', ctrlKey: true }), 'undo');
  assert.equal(vaultUndo.resolveUndoRedoShortcut({ key: 'y', ctrlKey: true }), 'redo');
  assert.equal(vaultUndo.resolveUndoRedoShortcut({ key: 'Z', ctrlKey: true, shiftKey: true }), 'redo');
  assert.equal(vaultUndo.resolveUndoRedoShortcut({ key: 'z', ctrlKey: true, altKey: true }), null);

  const exportSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/KbExportModal.tsx'), 'utf8');
  assert.match(exportSrc, /KbVaultPanel/);
  const graphSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/MemoryGraphPane.tsx'), 'utf8');
  assert.match(graphSrc, /getKbUndoState/);
  assert.match(graphSrc, /undoKbAction/);
  assert.match(graphSrc, /redoKbAction/);
});
