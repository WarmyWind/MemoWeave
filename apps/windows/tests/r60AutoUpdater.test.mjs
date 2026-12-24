import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r60-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const autoUpdateMod = await loadTs('src/features/updates/useAppAutoUpdate.ts');
const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');

test('R60-T1: Auto-update helpers target WarmyWind/MemoWeave, throttle checks, and honor dismissed versions', () => {
  assert.equal(autoUpdateMod.OFFICIAL_GITHUB_REPO, 'WarmyWind/MemoWeave');
  assert.equal(
    autoUpdateMod.OFFICIAL_GITHUB_RELEASES_URL,
    'https://github.com/WarmyWind/MemoWeave/releases/latest',
  );
  assert.equal(autoUpdateMod.normalizeVersionTag('v0.1.65'), '0.1.65');
  assert.equal(autoUpdateMod.isAutoCheckDue(0, 1_000_000), true);
  assert.equal(autoUpdateMod.isAutoCheckDue(1_000_000, 1_000_000 + 60_000), false);
  assert.equal(autoUpdateMod.isAutoCheckDue(1_000_000, 1_000_000 + 7 * 60 * 60 * 1000), true);

  const avail = {
    current_version: '0.1.65',
    latest_version: 'v0.1.66',
    update_available: true,
    signature_verified: false,
    updater_configured: false,
    message: '发现新版本',
  };
  assert.equal(autoUpdateMod.shouldAutoPushUpdate(avail, null), true);
  assert.equal(autoUpdateMod.shouldAutoPushUpdate(avail, '0.1.66'), false);
  assert.equal(autoUpdateMod.shouldAutoPushUpdate(avail, '0.1.65'), true);
  assert.equal(autoUpdateMod.shouldAutoPushUpdate({ ...avail, update_available: false }, null), false);
});

test('R60-T2: Software update & auto-push settings are searchable and wired in main, sidebar, and SettingsWorkspace', () => {
  const hits = settingsMetaMod.searchSettingsItems('自动推送');
  assert.ok(hits.some(h => h.target === 'reminders'), 'Searching 自动推送 must surface reminders/app_update page');
  const hits2 = settingsMetaMod.searchSettingsItems('检查更新');
  assert.ok(hits2.some(h => h.target === 'reminders'), 'Searching 检查更新 must surface reminders/app_update page');
  assert.equal(settingsMetaMod.resolveSettingsSubTarget('app_update'), 'reminders');

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('useAppAutoUpdate'), 'main.tsx must wire useAppAutoUpdate');
  assert.ok(mainSrc.includes('AppUpdatePushBanner'), 'main.tsx must render AppUpdatePushBanner');

  const sidebarSrc = fs.readFileSync(path.resolve(root, 'src/app/AppSidebar.tsx'), 'utf8');
  assert.ok(sidebarSrc.includes('rail-gear-update-dot'), 'AppSidebar must show update dot on gear button');

  const updaterCardSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/AppUpdaterCard.tsx'), 'utf8');
  assert.ok(updaterCardSrc.includes('自动检查并推送新版本'), 'AppUpdaterCard must render auto-push switch');
  assert.ok(updaterCardSrc.includes('OFFICIAL_GITHUB_REPO'), 'AppUpdaterCard must display official GitHub repo');
});
