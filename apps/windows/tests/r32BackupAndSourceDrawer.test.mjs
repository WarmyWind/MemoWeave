import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import path from 'node:path';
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

const sel = await loadTs('src/features/evidence/sourceSelectionHelpers.ts');
const hw = await loadTs('src/features/settings/hotwordHelpers.ts');
const bkp = await loadTs('src/features/settings/backupHelpers.ts');

test('R31-01 resolveActiveSourceAfterRefresh keeps SourceDrawer open when source_revision changes after speaker claim', () => {
  const before = { id: 'src-audio-1', source_key: 'audio:stream-7:12', source_revision: 'rev-before-claim' };
  const after = { id: 'src-audio-1', source_key: 'audio:stream-7:12', source_revision: 'rev-after-claim' };
  const other = { id: 'src-doc-2', source_key: 'doc:2', source_revision: 'rev-doc-2' };

  const prev = sel.selectionFromSource(before);
  const resolved = sel.resolveActiveSourceAfterRefresh([other, after], prev.id, prev.sourceKey, prev.revision);
  assert.ok(resolved);
  assert.equal(resolved.id, 'src-audio-1');
  assert.equal(resolved.source_revision, 'rev-after-claim');

  // Falls back to source_key even if both revision and id rotate
  const rotated = { id: 'src-audio-1-v2', source_key: 'audio:stream-7:12', source_revision: 'rev-v3' };
  const byKey = sel.resolveActiveSourceAfterRefresh([other, rotated], prev.id, prev.sourceKey, prev.revision);
  assert.ok(byKey);
  assert.equal(byKey.source_revision, 'rev-v3');

  // Returns null if source no longer exists or no prior selection
  assert.equal(sel.resolveActiveSourceAfterRefresh([other], prev.id, prev.sourceKey, prev.revision), null);
  assert.equal(sel.resolveActiveSourceAfterRefresh([after], null, null, null), null);
});

test('R31-01 EventReader refreshRevision preserves activeSource while restrictionRevision reset clears it', () => {
  const before = { id: 'run-uuid-1', source_key: 'audio:stream-7:12', source_revision: 'rev-1' };
  const after = { id: 'run-uuid-2', source_key: 'audio:stream-7:12', source_revision: 'rev-2' };
  const prev = sel.selectionFromSource(before);

  // Stable key stays identical even when backend mints a new RunId on refresh
  assert.equal(sel.stableSourceKey(before), 'audio:stream-7:12');
  assert.equal(sel.stableSourceKey(after), 'audio:stream-7:12');
  assert.equal(sel.stableSourceKey({ id: 'fallback-only', source_key: null }), 'fallback-only');

  // Non-restriction refresh (refreshRevision increment / background sync) preserves activeSource
  const kept = sel.nextActiveSourceAfterRefresh([after], prev);
  assert.deepEqual(kept, { id: 'run-uuid-2', sourceKey: 'audio:stream-7:12', revision: 'rev-2' });

  // Pinned selection during speaker claim keeps drawer open even if state was null or racing
  const pinned = sel.nextActiveSourceAfterRefresh([after], null, { preserveSource: prev });
  assert.deepEqual(pinned, { id: 'run-uuid-2', sourceKey: 'audio:stream-7:12', revision: 'rev-2' });

  // True restrictionRevision / eventId change (resetSource: true) explicitly closes drawer
  assert.equal(sel.nextActiveSourceAfterRefresh([after], prev, { resetSource: true }), null);

  // Structural guard: TimelineWorkspace never remounts EventReader on localRev
  const tw = fs.readFileSync(path.resolve(root, 'src/features/timeline/TimelineWorkspace.tsx'), 'utf8');
  assert.match(tw, /<EventReader[\s\S]*?key=\{selectedItem\.id\}/);
  assert.doesNotMatch(tw, /<EventReader[\s\S]*?key=\{`\$\{selectedItem\.id\}:\$\{localRev\}`\}/);
  assert.match(tw, /<EventReader[\s\S]*?restrictionRevision=\{restrictionRevision\}/);
  assert.match(tw, /<EventReader[\s\S]*?refreshRevision=\{refreshRevision \+ localRev\}/);
});

test('R31-03 hotwordHelpers parse single, alias, bulk paste, dedup and cap at 512', () => {
  assert.deepEqual(
    hw.parseHotwordInput('林知微, 灯塔计划\nPU4=>Q4；Q4、林知微'),
    ['林知微', '灯塔计划', 'PU4 => Q4', 'Q4'],
  );

  const merged = hw.mergeHotwordEntries(['林知微', 'Q4'], 'q4, 何志远\n智纪 => 织记', 512);
  assert.deepEqual(merged.next, ['林知微', 'Q4', '何志远', '智纪 => 织记']);
  assert.equal(merged.added, 2);
  assert.equal(merged.skippedDuplicates, 1);
  assert.equal(merged.truncated, 0);

  const capped = hw.mergeHotwordEntries(['A', 'B'], 'C, D, E', 3);
  assert.deepEqual(capped.next, ['A', 'B', 'C']);
  assert.equal(capped.added, 1);
  assert.equal(capped.truncated, 2);

  assert.deepEqual(hw.splitHotwordDisplay('PU4 => Q4'), { isAlias: true, from: 'PU4', to: 'Q4' });
  assert.deepEqual(hw.splitHotwordDisplay('灯塔计划'), { isAlias: false, to: '灯塔计划' });
});

test('Track 4A/4B backupHelpers format bytes, resolve backup paths, and validate SHA-256', () => {
  assert.equal(bkp.formatByteSize(0), '0 B');
  assert.equal(bkp.formatByteSize(512), '512 B');
  assert.equal(bkp.formatByteSize(1536), '1.5 KB');
  assert.equal(bkp.formatByteSize(55_619_584), '53.04 MB');
  assert.equal(bkp.formatByteSize(2 * 1024 ** 3), '2.00 GB');

  const fixed = new Date(2026, 11, 19, 9, 5, 0);
  assert.equal(bkp.defaultBackupFileName(fixed), 'memoweave-backup-20261219-0905.mwbackup');
  assert.equal(
    bkp.deriveDefaultBackupDir('C:\\Users\\Administrator\\AppData\\Local\\MemoWeave\\runtimes'),
    'C:\\Users\\Administrator\\AppData\\Local\\MemoWeave\\backups',
  );
  assert.equal(
    bkp.resolveBackupOutputPath('D:\\Backups', fixed),
    'D:\\Backups\\memoweave-backup-20261219-0905.mwbackup',
  );
  assert.equal(
    bkp.resolveBackupOutputPath('D:\\Backups\\custom.mwbackup', fixed),
    'D:\\Backups\\custom.mwbackup',
  );
  assert.equal(bkp.isLocalWindowsAbsPath('D:\\Backups\\a.mwbackup'), true);
  assert.equal(bkp.isLocalWindowsAbsPath('relative\\a.mwbackup'), false);
  assert.equal(bkp.isLocalWindowsAbsPath('D:\\Backups\\..\\escape.mwbackup'), false);
  assert.equal(bkp.isValidSha256Hex('a'.repeat(64)), true);
  assert.equal(bkp.isValidSha256Hex('not-hex'), false);
  assert.equal(bkp.shortHash('0123456789abcdef0123', 12), '0123456789ab…');
});

test('Track 6B/6C remoteCredentialLabels, buildRemoteDownloadPath, and auto-backup passphrase validation', () => {
  const s3 = bkp.remoteCredentialLabels('s3_compatible');
  assert.equal(s3.usernameLabel, 'Access Key ID');
  assert.equal(s3.secretLabel, 'Secret Access Key');

  const dav = bkp.remoteCredentialLabels('webdav');
  assert.equal(dav.usernameLabel, '用户名');
  assert.equal(dav.secretLabel, '密码 / 令牌');

  const fixed = new Date(2026, 11, 19, 18, 30, 0);
  assert.equal(
    bkp.buildRemoteDownloadPath('D:\\Backups\\', 'memoweave-20261219.mwbackup', fixed),
    'D:\\Backups\\memoweave-20261219.mwbackup',
  );
  assert.equal(
    bkp.buildRemoteDownloadPath('D:\\Backups', '../../evil/snap:1', fixed),
    'D:\\Backups\\snap_1.mwbackup',
  );
  assert.equal(
    bkp.buildRemoteDownloadPath('D:\\Backups', '...', fixed),
    'D:\\Backups\\memoweave-backup-20261219-1830.mwbackup',
  );
  assert.equal(bkp.buildRemoteDownloadPath('', 'snap.mwbackup', fixed), '');

  assert.equal(bkp.validateAutoBackupPassphrase(''), null);
  assert.ok(bkp.validateAutoBackupPassphrase('short-11-ch'));
  assert.ok(bkp.validateAutoBackupPassphrase('valid-length-\n-ctrl'));
  assert.equal(bkp.validateAutoBackupPassphrase('correct-horse-battery-staple'), null);

  assert.equal(bkp.formatRemoteModifiedAt(null), '未知时间');
  assert.equal(bkp.formatRemoteModifiedAt('unparseable-raw'), 'unparseable-raw');
  assert.notEqual(bkp.formatRemoteModifiedAt('2026-12-19T18:00:00Z'), '未知时间');

  // Structural check for Track 6A/6B/6C UI wiring
  const sec = fs.readFileSync(path.resolve(root, 'src/features/settings/BackupRecoverySection.tsx'), 'utf8');
  assert.match(sec, /dismissRestoreNotice/);
  assert.match(sec, /last_restore_notice/);
  assert.match(sec, /知道了/);

  const rem = fs.readFileSync(path.resolve(root, 'src/features/settings/RemoteBackupDisclosure.tsx'), 'utf8');
  assert.match(rem, /listRemoteBackups/);
  assert.match(rem, /downloadRemoteBackup/);
  assert.match(rem, /has_backup_passphrase/);
  assert.match(rem, /区域（Region）/);
});
