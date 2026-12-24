import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const repoRoot = path.resolve(root, '..', '..');

function readText(rel) {
  return fs.readFileSync(path.join(root, rel), 'utf8');
}

test('R63-1: sidebar feedback button removed while settings feedback remains intact', () => {
  const sidebar = readText('src/app/AppSidebar.tsx');
  const mainTsx = readText('src/main.tsx');
  const settings = readText('src/features/settings/SettingsWorkspace.tsx');
  assert.doesNotMatch(sidebar, /sidebar-feedback-btn/);
  assert.doesNotMatch(sidebar, /onOpenFeedback/);
  assert.match(settings, /settings-feedback-card/);
  assert.match(mainTsx, /<SettingsWorkspace[\s\S]*onOpenFeedback=/);
});

test('R63-2: Scheme 2A tool steps default collapsed, auto-collapse on finish, and format MCP queries cleanly', () => {
  const accordion = readText('src/features/chat/ToolStepsAccordion.tsx');
  const format = readText('src/features/chat/toolStepFormat.ts');
  const turnArticle = readText('src/features/chat/ChatLlmTurnArticle.tsx');
  const agyWorker = fs.readFileSync(path.join(repoRoot, 'workers/execution/agy_acp.py'), 'utf8');
  const codexWorker = fs.readFileSync(path.join(repoRoot, 'workers/execution/codex_appserver.py'), 'utf8');

  assert.match(accordion, /defaultOpen\s*=\s*false/);
  assert.match(accordion, /prevRunningRef\.current\s*&&\s*!isRunning\s*&&\s*!userToggledRef\.current/);
  assert.match(accordion, /已完成 \$\{steps\.length\} 轮记忆检索与执行/);
  assert.match(accordion, /tool-step-round/);
  assert.match(accordion, /tool-step-input/);
  assert.match(accordion, /tool-step-output/);
  assert.match(turnArticle, /<ToolStepsAccordion\s+steps=\{e\.message\.tool_steps\}\s+defaultOpen=\{false\}/);
  assert.doesNotMatch(turnArticle, /defaultOpen=\{e\.pending\}/);
  assert.match(format, /memoweave_kb_query/);
  assert.match(format, /MCP\\s\+Tool/i);
  assert.match(agyWorker, /_MEMOWEAVE_TOOL_CN/);
  assert.match(agyWorker, /memoweave_kb_query/);
  assert.match(codexWorker, /memoweave_kb_query/);
});

test('R63-3: citation SourcesDrawer exposes direct local file open & Explorer reveal with bridge contract', () => {
  const drawer = readText('src/features/chat/SourcesDrawer.tsx');
  const bridge = readText('src/bridge/backupDist.ts');
  const contracts = readText('src/backupDistContracts.ts');

  assert.match(drawer, /isOpenableLocalSource/);
  assert.match(drawer, /openLocalSourceFile/);
  assert.match(drawer, /打开原文件/);
  assert.match(drawer, /定位文件/);
  assert.match(drawer, /source-card-title is-link/);
  assert.match(bridge, /export async function openLocalSourceFile/);
  assert.match(contracts, /kind:\s*'open_local_source_file'/);
  assert.match(contracts, /kind:\s*'local_source_file_opened'/);
});

test('R63-4: Precision Aero aura lives on .app > main::before and inner shells stay transparent', () => {
  const aero = readText('src/styles/precision-aero.css');
  assert.match(aero, /\.app\s*>\s*main::before\s*\{[\s\S]*var\(--aero-hero-aura\)/);
  assert.match(aero, /--aero-outer-bg:\s*linear-gradient\(138deg,\s*#D9E5FA/);
  assert.match(aero, /\.settings-workspace\s*\{[\s\S]*background:\s*transparent\s*!important/);
  assert.match(aero, /\.brand-porcelain-emblem/);
});

test('R63-5: White Porcelain A icon preserves original V5 8-stroke #2F5278 weave on rounded porcelain tile', () => {
  const iconScript = fs.readFileSync(path.join(repoRoot, 'tools/build/prepare-desktop-icon.py'), 'utf8');
  const appIcon = readText('src/app/AppIcon.tsx');
  const androidFg = fs.readFileSync(
    path.join(repoRoot, 'apps/android/app/src/main/res/drawable/ic_launcher_foreground.xml'),
    'utf8',
  );
  const androidBg = fs.readFileSync(
    path.join(repoRoot, 'apps/android/app/src/main/res/drawable/ic_launcher_background.xml'),
    'utf8',
  );

  assert.match(iconScript, /#2F5278/i);
  assert.match(iconScript, /\(\(7,\s*2\),\s*\(29,\s*24\)\)/);
  assert.match(iconScript, /rounded_rectangle/);
  assert.match(appIcon, /brand-porcelain-emblem/);
  assert.match(appIcon, /#2F5278/);
  assert.match(androidFg, /#2F5278/);
  assert.match(androidBg, /#(?:FF)?F4F7FC/i);
  assert.ok(fs.existsSync(path.join(root, 'src-tauri/icons/icon.png')));
  assert.ok(fs.existsSync(path.join(root, 'src-tauri/icons/icon.ico')));
});
