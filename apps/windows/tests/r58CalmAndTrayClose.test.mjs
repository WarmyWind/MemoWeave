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
  const out = path.join(cacheDir, `mw-r58-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const inlineAlertMod = await loadTs('src/components/ui/InlineAlert.tsx');
const gapHelpers = await loadTs('src/features/import/importGapHelpers.ts');
const audioHelpers = await loadTs('src/features/audio/audioHelpers.ts');
const updaterHelpers = await loadTs('src/features/settings/updaterHelpers.ts');
const kbHealthMod = await loadTs('src/features/graph/KbHealthPanel.tsx');
const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');
const ergonomicsCardMod = await loadTs('src/features/settings/SystemErgonomicsCard.tsx');

test('R58-T1: NotificationCenter partial_failure/failed and Chat non-fatal alerts never use red danger styling', () => {
  const notifCss = fs.readFileSync(path.resolve(root, 'src/features/notifications/notifications.css'), 'utf8');
  assert.ok(!notifCss.includes('var(--danger)'), 'notifications.css must not style partial_failure/failed in red');
  assert.ok(notifCss.includes('.notice-state.failed,.notice-state.partial_failure{color:var(--warning)}'), notifCss);

  // Default InlineAlert tone must be calm warning (not red danger)
  const alertHtml = renderToStaticMarkup(
    createElement(inlineAlertMod.InlineAlert, { message: '网络连接超时，请重试。' }),
  );
  assert.ok(alertHtml.includes('data-tone="warning"'), alertHtml);
  assert.ok(!alertHtml.includes('data-tone="danger"'), alertHtml);

  // Chat composer alerts, model pill warning tags, folder import error, and card errors must not use red
  const builtinChatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  const chatPaneSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  const folderCardSrc = fs.readFileSync(path.resolve(root, 'src/features/import/ConversationalFolderImportCard.tsx'), 'utf8');
  const chatCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat.css'), 'utf8');
  const flagshipCss = fs.readFileSync(path.resolve(root, 'src/features/chat/chat-flagship.css'), 'utf8');
  const execSettingsSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/appControlExecSettings.ts'), 'utf8');

  assert.ok(!builtinChatSrc.includes("'danger'"), 'BuiltinChatPane must not pass danger tone');
  assert.ok(!chatPaneSrc.includes("'danger'"), 'ChatPane must not pass danger tone');
  assert.ok(!folderCardSrc.includes("'danger'") && !folderCardSrc.includes('"danger"'), 'Folder import card must not use red danger tone');
  assert.ok(!execSettingsSrc.includes("'danger'"), 'Chat probe/diagnostic cards must use calm warn tone');
  assert.match(chatCss, /\.chat-model-warn-tag\s*\{[^}]*var\(--warning-surface\)/);
  assert.match(chatCss, /\.chat-model-pill\[data-state="failed"\]\s+\.status-dot\s*\{\s*background:\s*var\(--warning\)/);
  assert.match(flagshipCss, /\.cic-error\s*\{[^}]*var\(--warning\)/);

  // Non-fatal helper tones softened to warning
  assert.equal(gapHelpers.itemStateTone('failed'), 'warning');
  assert.equal(gapHelpers.itemStateTone('missing_input'), 'warning');
  assert.equal(audioHelpers.MIC_SELF_CHECK_VERDICT_META.muted_or_silent.tone, 'warning');
  assert.equal(audioHelpers.MIC_SELF_CHECK_VERDICT_META.no_device.tone, 'warning');
  assert.equal(updaterHelpers.formatHydrationStage('error').tone, 'warning');
  assert.equal(kbHealthMod.healthScoreTone(25), 'warning');
});

test('R58-T2: Close-to-tray preference renders in Settings ergonomics card and is searchable', () => {
  const html = renderToStaticMarkup(
    createElement(ergonomicsCardMod.SystemErgonomicsCard, { connected: true, refreshRevision: 0 }),
  );
  assert.ok(html.includes('关闭主窗口时'), html);
  assert.ok(html.includes('每次询问'), html);
  assert.ok(html.includes('最小化到托盘'), html);
  assert.ok(html.includes('直接退出'), html);
  assert.ok(html.includes('data-close-behavior="ask"'), html);
  assert.ok(html.includes('data-close-behavior="minimize_to_tray"'), html);
  assert.ok(html.includes('data-close-behavior="exit"'), html);

  // Search keywords find personal -> reminders (SystemErgonomicsCard)
  for (const q of ['最小化到托盘', '关闭窗口', '不再提示', '直接退出']) {
    const hits = settingsMetaMod.searchSettingsItems(q);
    assert.ok(hits.some(item => item.target === 'reminders'), `Expected "${q}" to match reminders/ergonomics settings`);
  }

  // Close dialog exposes remember-choice checkbox & minimize-to-tray action
  const closeDialogSrc = fs.readFileSync(path.resolve(root, 'src/features/source-controls/DesktopCloseDialog.tsx'), 'utf8');
  assert.ok(closeDialogSrc.includes('后续不再提示'), 'DesktopCloseDialog must include remember checkbox');
  assert.ok(closeDialogSrc.includes('最小化到托盘'), 'DesktopCloseDialog must include minimize to tray button');
  assert.ok(closeDialogSrc.includes('remember: shouldRemember'), 'DesktopCloseDialog must forward remember flag to host');
});
