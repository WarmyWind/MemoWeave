import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const repoRoot = path.resolve(root, '..', '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r61-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const feedbackMod = await loadTs('src/features/feedback/feedbackHelpers.ts');
const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');

test('R61-T1: Feedback diagnostics are sanitized and build valid WarmyWind/MemoWeave GitHub Issues URLs', () => {
  const diag = feedbackMod.buildSanitizedDesktopDiagnostics({
    appVersion: '0.1.66',
    distributionMode: 'full',
    appearanceMode: 'dark',
    fontSizePx: 15,
    memoryReady: true,
    proactiveAudioEnabled: true,
    viewportWidth: 1360,
    viewportHeight: 920,
  });
  assert.ok(diag.includes('v0.1.66 (full)'));
  assert.ok(diag.includes('dark'));
  assert.ok(diag.includes('1360x920'));
  assert.ok(!diag.includes('C:\\'), 'Sanitized diagnostics must never contain local filesystem paths');

  const url = feedbackMod.buildGitHubIssueUrl({
    category: 'ux',
    title: '图谱交互很丝滑',
    description: '希望能记住上次缩放比例',
    includeDiagnostics: true,
    diagnosticsText: diag,
  });
  assert.ok(url.startsWith('https://github.com/WarmyWind/MemoWeave/issues/new?'));
  const parsed = new URL(url);
  assert.equal(parsed.searchParams.get('labels'), 'user-feedback,ux');
  assert.ok((parsed.searchParams.get('title') || '').includes('[体验优化]'));
  assert.ok((parsed.searchParams.get('body') || '').includes('v0.1.66'));

  assert.equal(feedbackMod.isValidFeedbackEndpoint('https://relay.example.workers.dev'), true);
  assert.equal(feedbackMod.isValidFeedbackEndpoint('http://evil.example.com'), false);
});

test('R61-T2: Feedback entry points, Cloudflare Worker relay & Release workflow are wired cleanly', () => {
  const hits = settingsMetaMod.searchSettingsItems('用户体验');
  assert.ok(hits.some(h => h.target === 'reminders'), 'Searching 用户体验 must surface feedback settings');
  const hits2 = settingsMetaMod.searchSettingsItems('反馈');
  assert.ok(hits2.some(h => h.target === 'reminders'), 'Searching 反馈 must surface feedback settings');

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('FeedbackModal'), 'main.tsx must mount FeedbackModal');
  const sidebarSrc = fs.readFileSync(path.resolve(root, 'src/app/AppSidebar.tsx'), 'utf8');
  assert.ok(!sidebarSrc.includes('sidebar-feedback-btn'), 'AppSidebar bottom rail must NOT be crowded by feedback button (moved to Settings)');
  const settingsSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/SettingsWorkspace.tsx'), 'utf8');
  assert.ok(settingsSrc.includes('settings-feedback-card'), 'SettingsWorkspace must expose feedback card inside Settings');

  assert.ok(fs.existsSync(path.resolve(repoRoot, 'tools/feedback-worker/worker.js')), 'Cloudflare Worker relay must exist');
  assert.ok(fs.existsSync(path.resolve(repoRoot, '.github/workflows/release.yml')), 'Release CI workflow must exist');
  assert.ok(fs.existsSync(path.resolve(repoRoot, '.github/ISSUE_TEMPLATE/ux_feedback.yml')), 'GitHub UX issue template must exist');
});
