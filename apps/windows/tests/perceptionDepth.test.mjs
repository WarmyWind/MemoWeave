import assert from 'node:assert/strict';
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

const mdt = await loadTs('src/features/settings/meetingDualTrackHelpers.ts');
const spk = await loadTs('src/features/evidence/speakerBadgeHelpers.ts');

test('R31B meeting app friendly labels and exe normalization', () => {
  assert.equal(mdt.formatMeetingAppChip('wemeetapp.exe').label, '腾讯会议 (wemeetapp.exe)');
  assert.equal(mdt.formatMeetingAppChip('FEISHU.EXE').label, '飞书 (feishu.exe)');
  assert.equal(mdt.formatMeetingAppChip('ms-teams.exe').label, 'Teams (ms-teams.exe)');
  assert.equal(mdt.formatMeetingAppChip('zoom.exe').label, 'Zoom (zoom.exe)');
  assert.equal(mdt.formatMeetingAppChip('dingtalk.exe').label, '钉钉 (dingtalk.exe)');
  assert.equal(mdt.formatMeetingAppChip('custom-meet.exe').label, 'custom-meet.exe');

  assert.equal(mdt.normalizeMeetingAppInput('  WebEx  '), 'webex.exe');
  assert.equal(mdt.normalizeMeetingAppInput('C:\\Apps\\WeMeetApp.EXE'), 'wemeetapp.exe');
  assert.equal(mdt.normalizeMeetingAppInput(''), null);
  assert.equal(mdt.normalizeMeetingAppInput('bad name.exe'), null);
  assert.equal(mdt.normalizeMeetingAppInput('中文.exe'), null);
});

test('R31B meeting dual-track status pills cover active, fallback, idle, and disabled', () => {
  const activeBoth = mdt.describeMeetingDualTrackStatus(
    { enabled: true, active: true, meeting_app: '腾讯会议', local_track_active: true, remote_track_active: true },
    true,
  );
  assert.equal(activeBoth.tone, 'positive');
  assert.equal(activeBoth.headline, '会议双轨采集中 · 腾讯会议');
  assert.equal(activeBoth.showLocalPill, true);
  assert.equal(activeBoth.showRemotePill, true);
  assert.equal(activeBoth.fallbackReason, null);

  const fallback = mdt.describeMeetingDualTrackStatus(
    {
      enabled: true,
      active: true,
      meeting_app: '飞书',
      local_track_active: true,
      remote_track_active: false,
      fallback_reason: '无外放回环设备',
    },
    true,
  );
  assert.equal(fallback.tone, 'warning');
  assert.equal(fallback.headline, '会议单轨降级 · 飞书');
  assert.equal(fallback.fallbackReason, '无外放回环设备');

  const idle = mdt.describeMeetingDualTrackStatus(
    { enabled: true, active: false, local_track_active: false, remote_track_active: false },
    true,
  );
  assert.equal(idle.tone, 'muted');
  assert.equal(idle.headline, '待机 · 等待会议窗口触发');

  const off = mdt.describeMeetingDualTrackStatus(
    { enabled: false, active: false, local_track_active: false, remote_track_active: false },
    false,
  );
  assert.equal(off.tone, 'muted');
  assert.equal(off.headline, '已关闭');
});

test('R31B speaker badges and source track pills format cleanly', () => {
  assert.deepEqual(spk.formatSourceTrackPill({ track_role: 'local' }), { tone: 'local', text: '会议双轨 · 我方' });
  assert.deepEqual(
    spk.formatSourceTrackPill({ track_role: 'remote', meeting_app: '腾讯会议' }),
    { tone: 'remote', text: '会议双轨 · 远端 · 腾讯会议' },
  );
  assert.equal(spk.formatSourceTrackPill({}), null);

  const claimed = spk.resolveUnitSpeakerBadge({
    speaker: null,
    speaker_label: '林知微',
    speaker_claimed: true,
    identity_status: null,
  });
  assert.deepEqual(claimed, { text: '林知微 · 已认领', tone: 'claimed', claimed: true, label: '林知微' });

  const localTrack = spk.resolveUnitSpeakerBadge({
    speaker: null,
    speaker_label: '我方',
    speaker_claimed: false,
    identity_status: null,
    track_role: 'local',
  });
  assert.equal(localTrack.tone, 'track');
  assert.equal(localTrack.text, '我方');

  const remoteTrack = spk.resolveUnitSpeakerBadge({
    speaker: null,
    speaker_label: '远端 · 腾讯会议',
    speaker_claimed: false,
    identity_status: null,
    track_role: 'remote',
  });
  assert.equal(remoteTrack.tone, 'track');
  assert.equal(remoteTrack.text, '远端 · 腾讯会议');

  const cluster = spk.resolveUnitSpeakerBadge({
    speaker: null,
    speaker_label: '说话人 A',
    speaker_cluster_id: 'spk-20261219-1',
    speaker_claimed: false,
    identity_status: null,
  });
  assert.equal(cluster.tone, 'cluster');
  assert.equal(cluster.text, '说话人 A');

  const unknown = spk.resolveUnitSpeakerBadge({ speaker: null, identity_status: null });
  assert.equal(unknown.tone, 'unknown');
  assert.equal(unknown.text, '说话人未知');
});
