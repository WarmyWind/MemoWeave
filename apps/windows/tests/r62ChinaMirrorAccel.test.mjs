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
  const out = path.join(cacheDir, `mw-r62-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const settingsMetaMod = await loadTs('src/features/settings/settingsMeta.tsx');

test('R62-T1: packaging/mirrors.json has verified HTTPS China acceleration nodes + direct fallback and embedded Ed25519 pubkey', () => {
  const mirrorsPath = path.resolve(repoRoot, 'packaging/mirrors.json');
  assert.ok(fs.existsSync(mirrorsPath), 'packaging/mirrors.json must exist');
  const mirrors = JSON.parse(fs.readFileSync(mirrorsPath, 'utf8'));
  assert.equal(mirrors.schema_version, 1);
  assert.ok(Array.isArray(mirrors.nodes) && mirrors.nodes.length >= 4, 'mirrors.json must ship multiple nodes');
  assert.ok(mirrors.nodes.some(n => n.kind === 'direct'), 'mirrors.json must include direct GitHub fallback');
  assert.ok(mirrors.nodes.some(n => n.region === 'cn' && n.prefix.startsWith('https://')), 'mirrors.json must include HTTPS China nodes');

  const updaterCfg = JSON.parse(fs.readFileSync(path.resolve(repoRoot, 'packaging/windows-updater.json'), 'utf8'));
  const pubkey = updaterCfg?.plugins?.updater?.pubkey || '';
  assert.ok(pubkey.length >= 40 && !pubkey.includes('REPLACE_IN_CI'), 'windows-updater.json must carry real Ed25519 public key');
});

test('R62-T2: Download mirror controls are wired in AppUpdaterCard, RuntimeOnlineHydrationForm, and searchable in Settings', () => {
  const hits1 = settingsMetaMod.searchSettingsItems('加速节点');
  assert.ok(hits1.some(h => h.target === 'reminders' || h.target === 'system_maintenance'), 'Searching 加速节点 must locate updater settings');
  const hits2 = settingsMetaMod.searchSettingsItems('中国大陆');
  assert.ok(hits2.length > 0, 'Searching 中国大陆 must locate acceleration settings');

  const updaterSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/AppUpdaterCard.tsx'), 'utf8');
  assert.ok(updaterSrc.includes('download-mirror-panel'), 'AppUpdaterCard must render download mirror selector panel');
  assert.ok(updaterSrc.includes('getDownloadMirrorStatus'), 'AppUpdaterCard must load download mirror status');
  assert.ok(updaterSrc.includes('saveDownloadMirrorConfig'), 'AppUpdaterCard must save download mirror config');

  const hydrationSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/RuntimeOnlineHydrationForm.tsx'), 'utf8');
  assert.ok(hydrationSrc.includes('中国大陆加速节点'), 'Slim online hydration form must explain China acceleration support');

  assert.ok(fs.existsSync(path.resolve(repoRoot, 'tools/release/package_runtime_components.py')), 'Slim component packager script must exist');
});
