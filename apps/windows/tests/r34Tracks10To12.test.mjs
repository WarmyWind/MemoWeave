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

const upd = await loadTs('src/features/settings/updaterHelpers.ts');
const ergo = await loadTs('src/features/settings/ergonomicsHelpers.ts');

test('Track 10: updaterHelpers URL guard, hydration progress formatting, and update summary', () => {
  assert.equal(upd.isSafeHttpDownloadUrl('https://releases.example.com/local-runtime.zip'), true);
  assert.equal(upd.isSafeHttpDownloadUrl('http://127.0.0.1:8787/local-runtime.zip'), true);
  assert.equal(upd.isSafeHttpDownloadUrl('http://localhost:9000/latest.json'), true);
  assert.equal(upd.isSafeHttpDownloadUrl('http://evil.example.com/payload.zip'), false);
  assert.equal(upd.isSafeHttpDownloadUrl('file:///C:/Windows/win.ini'), false);
  assert.equal(upd.isSafeHttpDownloadUrl(''), false);

  assert.equal(upd.formatHydrationStage('downloading').tone, 'active');
  assert.equal(upd.formatHydrationStage('verifying').tone, 'active');
  assert.equal(upd.formatHydrationStage('extracting').tone, 'active');
  assert.equal(upd.formatHydrationStage('done').tone, 'positive');
  assert.equal(upd.formatHydrationStage('error').tone, 'warning');
  assert.equal(upd.clampProgressPercent(-5), 0);
  assert.equal(upd.clampProgressPercent(145), 100);
  assert.equal(upd.clampProgressPercent(42.6), 43);

  assert.equal(upd.formatHydrationBytes(1024 * 1024, 4 * 1024 * 1024), '1.00 MB / 4.00 MB');
  assert.equal(upd.formatHydrationBytes(2048, 0), '2.0 KB');

  const sha = 'a'.repeat(64);
  const avail = upd.describeAppUpdateStatus({
    current_version: '0.1.43',
    latest_version: '0.1.44',
    update_available: true,
    signature_verified: true,
    updater_configured: true,
    download_url: 'https://updates.example.com/setup.exe',
    sha256: sha,
    message: '发现更新',
  });
  assert.equal(avail.headline, '发现新版本 v0.1.44');
  assert.equal(avail.signatureLabel, 'Ed25519 签名已校验');
  assert.equal(avail.signatureVerified, true);
  assert.equal(avail.canInstall, true);

  const upToDate = upd.describeAppUpdateStatus({
    current_version: '0.1.43',
    latest_version: '0.1.43',
    update_available: false,
    signature_verified: false,
    updater_configured: false,
    message: '已是最新',
  });
  assert.equal(upToDate.headline, '当前已是最新版本');
  assert.equal(upToDate.signatureLabel, '未签名 / 未配置公钥');
  assert.equal(upToDate.canInstall, false);
});

test('Track 11 & 12A: ergonomicsHelpers shortcut validation, meeting duration, and echo badge', () => {
  assert.equal(ergo.validateShortcutCombo('Alt+Space'), null);
  assert.equal(ergo.validateShortcutCombo('Ctrl+Shift+M'), null);
  assert.equal(ergo.validateShortcutCombo('Win+F9'), null);
  assert.ok(ergo.validateShortcutCombo(''));
  assert.ok(ergo.validateShortcutCombo('Space'));
  assert.ok(ergo.validateShortcutCombo('Ctrl+Alt'));
  assert.ok(ergo.validateShortcutCombo('Ctrl+A+B'));
  assert.ok(ergo.validateShortcutCombo('Ctrl+F13'));

  assert.equal(ergo.formatMeetingDurationZh(0), '不足 1 分钟');
  assert.equal(ergo.formatMeetingDurationZh(42), '42 秒');
  assert.equal(ergo.formatMeetingDurationZh(180), '3 分钟');
  assert.equal(ergo.formatMeetingDurationZh(3600), '1 小时');
  assert.equal(ergo.formatMeetingDurationZh(4500), '1 小时 15 分钟');

  assert.deepEqual(ergo.formatEchoSuppressionBadge(0), {
    text: '回声串音抑制已启用',
    hasSuppressed: false,
  });
  assert.deepEqual(ergo.formatEchoSuppressionBadge(undefined), {
    text: '回声串音抑制已启用',
    hasSuppressed: false,
  });
  assert.deepEqual(ergo.formatEchoSuppressionBadge(5), {
    text: '已抑制回声重复 5 条',
    hasSuppressed: true,
  });
});

test('Track 10-12B structural wiring & bridge modularization guards', () => {
  for (const mod of ['invoke.ts', 'kb.ts', 'perception.ts', 'chat.ts', 'backupDist.ts', 'ergonomics.ts']) {
    assert.equal(fs.existsSync(path.resolve(root, 'src/bridge', mod)), true, `missing bridge/${mod}`);
  }
  const barrel = fs.readFileSync(path.resolve(root, 'src/bridge.ts'), 'utf8');
  assert.match(barrel, /export \* from '\.\/bridge\/backupDist'/);
  assert.match(barrel, /export \* from '\.\/bridge\/ergonomics'/);

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.match(mainSrc, /memoweave:\/\/shortcut-quick-search/);
  assert.match(mainSrc, /memoweave:\/\/shortcut-toggle-perception/);
  assert.match(mainSrc, /const SettingsWorkspace=lazy/);
  assert.match(mainSrc, /const TimelineWorkspace=lazy/);
  assert.match(mainSrc, /visibleToasts=\{1\}/);
  assert.match(mainSrc, /recordsRefreshRevision/);

  const chatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  const builtinSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.match(chatSrc, /ChatStreamPrimitives/);
  assert.match(builtinSrc, /ChatStreamPrimitives/);
});
