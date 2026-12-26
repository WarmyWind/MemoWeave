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

const thinking = await loadTs('src/features/chat/thinkingHelpers.ts');
const auth = await loadTs('src/features/settings/externalAuthHelpers.ts');
const usage = await loadTs('src/features/settings/usageTelemetryHelpers.ts');
const media = await loadTs('src/features/evidence/sourceMediaHelpers.ts');

test('Track 21B: thinking char-count, chunk cap, and accordion header formatting', () => {
  assert.equal(thinking.countThinkingChars(''), 0);
  assert.equal(thinking.countThinkingChars('   \n  '), 0);
  assert.equal(thinking.countThinkingChars('先检索会议记录'), 7);
  assert.equal(thinking.formatThinkingHeader('先检索会议记录', true), '思考中…');
  assert.equal(thinking.formatThinkingHeader('先检索会议记录', false), '思考过程（7 字）');

  const combined = thinking.appendThinkingChunk('第一段', '第二段', 100);
  assert.equal(combined, '第一段第二段');
  const capped = thinking.appendThinkingChunk('甲'.repeat(7998), '乙丙丁戊', 8000);
  assert.equal(Array.from(capped).length, 8000);
  assert.ok(capped.endsWith('乙丙'));
});

test('Track 21C: OAuth status pill helper resolves expired, missing, and fallback states', () => {
  const expired = auth.resolveExternalAuthPill('pi', {
    auth_status: 'expired',
    auth_hint: 'OAuth 令牌已过期',
    reauth_command: 'pi auth login google-ai-ultra',
  });
  assert.equal(expired?.label, '登录已过期');
  assert.equal(expired?.tone, 'warning');
  assert.equal(expired?.hint, 'OAuth 令牌已过期');
  assert.equal(expired?.reauthCommand, 'pi auth login google-ai-ultra');

  const missing = auth.resolveExternalAuthPill('codex', { code: 'missing_authentication' });
  assert.equal(missing?.label, '待登录');
  assert.equal(missing?.tone, 'neutral');
  assert.equal(missing?.reauthCommand, 'codex login');

  const fromSettings = auth.resolveExternalAuthPill('hermes', { auth_status: undefined }, {
    auth_status: 'expired',
    auth_hint: 'Hermes 授权失效',
    reauth_command: 'hermes login',
  });
  assert.equal(fromSettings?.label, '登录已过期');
  assert.equal(fromSettings?.hint, 'Hermes 授权失效');

  assert.equal(auth.resolveExternalAuthPill('pi', { auth_status: 'ready' }), null);
  assert.equal(auth.resolveExternalAuthPill('pi', { auth_status: 'unknown' }), null);
});

test('Track 21D: usage telemetry formatters for tokens, latency, warm hit rate, and harness labels', () => {
  assert.equal(usage.formatTokenCount(0), '0');
  assert.equal(usage.formatTokenCount(850), '850');
  assert.equal(usage.formatTokenCount(12_400), '12.4K');
  assert.equal(usage.formatTokenCount(125_000), '125K');
  assert.equal(usage.formatTokenCount(2_350_000), '2.35M');

  assert.equal(usage.formatLatencyMs(0), '—');
  assert.equal(usage.formatLatencyMs(420), '420 ms');
  assert.equal(usage.formatLatencyMs(1850), '1.9 s');
  assert.equal(usage.formatLatencyMs(65_000), '1m 5s');

  assert.equal(usage.formatWarmHitRate(0, 0), '—');
  assert.equal(usage.formatWarmHitRate(3, 4), '75%');
  assert.equal(usage.formatWarmHitRate(5, 4), '100%');

  assert.equal(usage.usageHarnessLabel('pi'), 'Pi CLI');
  assert.equal(usage.usageHarnessLabel('hermes'), 'Hermes');
  assert.equal(usage.usageHarnessLabel('codex'), 'Codex');
  assert.equal(usage.usageHarnessLabel('agy'), 'AGY');
  assert.equal(usage.usageHarnessLabel('builtin_pi'), '内置 Pi');
});

test('Track 22B: chunked audio media progress, base64 decode, and header validation', () => {
  assert.equal(media.computeChunkProgressPercent(0, 0), 0);
  assert.equal(media.computeChunkProgressPercent(524_288, 1_048_576), 50);
  assert.equal(media.computeChunkProgressPercent(6_000_000, 5_767_168), 100);
  assert.equal(media.formatAudioLoadLabel(null), '正在核验来源');
  assert.equal(media.formatAudioLoadLabel(42), '正在分段加载原音 42%…');

  const decoded = media.decodeBase64Bytes(Buffer.from('RIFFWAVE').toString('base64'));
  assert.equal(Buffer.from(decoded).toString('utf8'), 'RIFFWAVE');

  const goodChunk = {
    handle: 'h1',
    source_revision: 'rev1',
    mime_type: 'audio/wav',
    total_bytes: 5_767_168,
    offset_bytes: 0,
    next_offset: 524_288,
    done: false,
    base64: '',
  };
  assert.doesNotThrow(() => media.validateAudioChunkHeader(goodChunk, 'h1', 'rev1', null, 0));
  assert.throws(() => media.validateAudioChunkHeader({ ...goodChunk, source_revision: 'rev2' }, 'h1', 'rev1', 'audio/wav', 0));
  assert.throws(() => media.validateAudioChunkHeader({ ...goodChunk, mime_type: 'audio/ogg' }, 'h1', 'rev1', 'audio/wav', 0));
  assert.throws(() => media.validateAudioChunkHeader({ ...goodChunk, total_bytes: 65 * 1024 * 1024 }, 'h1', 'rev1', null, 0));
});

test('Track 22C: inline transcript edit validation, toast copy, and structural wiring', () => {
  assert.equal(media.validateTranscriptUnitEdit('   ', '原句').ok, false);
  assert.equal(media.validateTranscriptUnitEdit('字'.repeat(4001), '原句').ok, false);
  const same = media.validateTranscriptUnitEdit('  原句 ', '原句');
  assert.equal(same.ok && same.unchanged, true);
  const edited = media.validateTranscriptUnitEdit('  确认 PU4 交付计划 ', '确认旧计划');
  assert.equal(edited.ok && edited.trimmed, '确认 PU4 交付计划');
  assert.equal(media.formatTranscriptEditToast(0), '已保存转录修改并更新索引');
  assert.equal(media.formatTranscriptEditToast(2), '已保存转录修改并更新索引 · 已自动推荐 2 条热词候选');

  const chatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  assert.match(chatSrc, /chatBackgroundStore/);
  assert.match(chatSrc, /thinkingByTurn/);
  const bgStoreSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/chatBackgroundStore.ts'), 'utf8');
  assert.match(bgStoreSrc, /thinking_delta/);
  const streamSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/useChatStream.ts'), 'utf8');
  assert.match(streamSrc, /thinking_delta/);
  const extSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/ExternalAgentsPane.tsx'), 'utf8');
  assert.match(extSrc, /launchExternalAgentReauth/);
  assert.match(extSrc, /重新登录|去登录/);
  const settingsSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/SettingsWorkspace.tsx'), 'utf8');
  assert.match(settingsSrc, /UsageTelemetryCard/);
  const drawerSrc = fs.readFileSync(path.resolve(root, 'src/features/evidence/SourceDrawer.tsx'), 'utf8');
  assert.match(drawerSrc, /readSourceMediaChunk/);
  assert.match(drawerSrc, /TranscriptEditInline/);
  const hotwordSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/HotwordSettingsSection.tsx'), 'utf8');
  assert.match(hotwordSrc, /reapplyHotwordsRecent/);
  assert.match(hotwordSrc, /立即重跑/);
});
