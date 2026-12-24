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
const comp = await loadTs('src/features/chat/chatComposerHelpers.ts');

const shaLocal = 'a'.repeat(64);
const shaPi = 'b'.repeat(64);

const slimStatus = {
  app_version: '0.1.45',
  distribution_mode: 'slim',
  needs_hydration: true,
  updater_configured: false,
  update_channel: 'stable',
  runtimes_dir: 'C:\\Users\\Admin\\AppData\\Local\\MemoWeave\\runtimes',
  components: [
    {
      id: 'local-runtime',
      label: '本地识别与执行组件',
      version: 'py3.11.11-models5',
      installed: false,
      verified: false,
      bytes: 901_715_779,
      sha256: shaLocal,
      url_template: 'https://releases.memoweave.local/components/v0.1.45/local-runtime.zip',
      detail: '未安装',
    },
    {
      id: 'pi-runtime',
      label: '内置代理运行环境',
      version: 'node22-pi1',
      installed: false,
      verified: false,
      bytes: 166_803_128,
      sha256: shaPi,
      url_template: 'https://releases.memoweave.local/components/v0.1.45/pi-runtime.zip',
      detail: '未安装',
    },
  ],
};

test('Track 18: needs_hydration banner helper & missing component summary', () => {
  assert.equal(upd.shouldShowSlimOnboardingBanner(slimStatus, false), true);
  assert.equal(upd.shouldShowSlimOnboardingBanner(slimStatus, true), false);
  assert.equal(upd.shouldShowSlimOnboardingBanner({ ...slimStatus, needs_hydration: false }, false), false);
  assert.equal(upd.shouldShowSlimOnboardingBanner(null, false), false);

  const summary = upd.summarizeMissingRuntimeComponents(slimStatus);
  assert.equal(summary.missingCount, 2);
  assert.equal(summary.totalMissingBytes, 901_715_779 + 166_803_128);
  assert.equal(summary.primaryMissing?.id, 'local-runtime');
  assert.match(summary.sizeLabel, /MB|GB/);
});

test('Track 18: auto-fill manifest url_template & sha256 selector across components', () => {
  const localDef = upd.resolveComponentManifestDefaults(slimStatus, 'local-runtime');
  assert.equal(localDef.downloadUrl, 'https://releases.memoweave.local/components/v0.1.45/local-runtime.zip');
  assert.equal(localDef.expectedSha256, shaLocal);
  assert.equal(localDef.readyForAutoDownload, true);

  const piDef = upd.resolveComponentManifestDefaults(slimStatus, 'pi-runtime');
  assert.equal(piDef.downloadUrl, 'https://releases.memoweave.local/components/v0.1.45/pi-runtime.zip');
  assert.equal(piDef.expectedSha256, shaPi);
  assert.equal(piDef.readyForAutoDownload, true);

  const emptyDef = upd.resolveComponentManifestDefaults(null, 'local-runtime');
  assert.equal(emptyDef.downloadUrl, '');
  assert.equal(emptyDef.expectedSha256, '');
  assert.equal(emptyDef.readyForAutoDownload, false);
});

test('Track 18: cancelled hydration stage formatting & cancel error detection', () => {
  const stage = upd.formatHydrationStage('cancelled');
  assert.equal(stage.tone, 'warning');
  assert.equal(stage.label, '已取消下载（已保留断点续传缓存 .part，再次点击可继续）');
  assert.equal(upd.isHydrationCancelledError(new Error('download cancelled by user')), true);
  assert.equal(upd.isHydrationCancelledError({ code: 'hydration_cancelled' }), true);
  assert.equal(upd.isHydrationCancelledError(new Error('network reset')), false);
});

test('Track 20: shared chat composer & approval helpers behave identically across both panes', () => {
  assert.equal(comp.shouldSubmitComposerKey({ key: 'Enter', shiftKey: false }, false), true);
  assert.equal(comp.shouldSubmitComposerKey({ key: 'Enter', shiftKey: true }, false), false);
  assert.equal(comp.shouldSubmitComposerKey({ key: 'Enter', isComposing: true }, false), false);
  assert.equal(comp.shouldSubmitComposerKey({ key: 'Enter', keyCode: 229 }, false), false);
  assert.equal(comp.shouldSubmitComposerKey({ key: 'Enter' }, true), false);

  assert.equal(comp.shouldRecallLastQuestionKey({ key: 'ArrowUp' }, ''), true);
  assert.equal(comp.shouldRecallLastQuestionKey({ key: 'ArrowUp' }, 'hello'), false);
  assert.equal(comp.shouldRecallLastQuestionKey({ key: 'ArrowUp', ctrlKey: true }, ''), false);

  assert.equal(comp.isMemoryDisabledError({ code: 'memory_disabled' }), true);
  assert.equal(comp.isMemoryDisabledError(new Error('请先开启本机工作记忆')), true);
  assert.equal(comp.buildMemoryDisabledCard('帮我生成本周汇报').title, '生成工作汇报需先开启本机工作记忆');
  assert.equal(comp.buildMemoryDisabledCard('查看待办').title, '使用此功能需先开启本机工作记忆');

  assert.deepEqual(comp.summarizeAttachmentStrip(2, false, 0), { ready: true, label: '已附加 2 份资料' });
  assert.equal(comp.summarizeAttachmentStrip(2, false, 1).ready, false);
  assert.equal(comp.describeApprovalPrompt('codex').approveLabel, '允许执行');
  assert.equal(comp.describeApprovalPrompt('window_control').heading, '确认窗口操作');
  assert.match(comp.describeApprovalPrompt('new_file', 'write_docx').hint, /DOCX副本/);
});

test('Track 18 & 20: structural wiring, monolith size caps, and UI guards', () => {
  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.match(mainSrc, /SlimOnboardingBanner/);
  assert.match(mainSrc, /visibleToasts=\{1\}/);
  assert.match(mainSrc, /recordsRefreshRevision/);

  const chatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  const builtinSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.match(chatSrc, /ChatComposerPrimitives/);
  assert.match(builtinSrc, /ChatComposerPrimitives/);

  const extraSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/appControlExecExtra.ts'), 'utf8');
  assert.match(extraSrc, /export async function executeAppControlExtra/);
  assert.ok(Buffer.byteLength(extraSrc, 'utf8') < 20_480, 'appControlExecExtra.ts must be < 20 KB');

  const formSrc = fs.readFileSync(path.resolve(root, 'src/features/settings/RuntimeOnlineHydrationForm.tsx'), 'utf8');
  assert.match(formSrc, /cancelRuntimeHydration/);
  assert.match(formSrc, /取消下载/);
});
