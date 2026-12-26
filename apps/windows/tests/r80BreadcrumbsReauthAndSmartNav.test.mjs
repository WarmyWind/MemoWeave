import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { build } from 'esbuild';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r80-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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
const externalAuthMod = await loadTs('src/features/settings/externalAuthHelpers.ts');
const externalAgentsMod = await loadTs('src/features/settings/ExternalAgentsPane.tsx');
const harnessesMod = await loadTs('src/features/settings/harnesses.ts');
const weaveHelpersMod = await loadTs('src/features/graph/weaveHelpers.ts');
const humanizeMod = await loadTs('src/lib/humanizeUiError.ts');
const closeDialogMod = await loadTs('src/features/source-controls/DesktopCloseDialog.tsx');
const providerPickerMod = await loadTs('src/features/settings/PiProviderPicker.tsx');
const piContractsMod = await loadTs('src/features/settings/piContracts.ts');
const deepWeaveModalMod = await loadTs('src/features/graph/KbDeepWeaveModal.tsx');

function walkFiles(dir, exts) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walkFiles(full, exts));
    } else if (exts.some(ext => entry.name.endsWith(ext))) {
      out.push(full);
    }
  }
  return out;
}

// ---------------------------------------------------------------------------
// R80-T1: Full Frontend Breadcrumb Alignment Guardrail against settingsMeta.tsx
// ---------------------------------------------------------------------------
test('R80-T1: every Settings breadcrumb across apps/windows/src/** matches canonical settingsMeta.tsx groups & sub-pages', () => {
  const srcRoot = path.resolve(root, 'src');
  const files = walkFiles(srcRoot, ['.ts', '.tsx']);
  assert.ok(files.length > 50, 'Expected full frontend src tree scan');

  const validGroups = new Set(Object.values(settingsMetaMod.settingsGroups));
  const validSubsByGroup = new Map();
  for (const item of settingsMetaMod.settingsSubItems) {
    const groupLabel = settingsMetaMod.settingsGroups[item.group];
    if (!validSubsByGroup.has(groupLabel)) validSubsByGroup.set(groupLabel, new Set());
    validSubsByGroup.get(groupLabel).add(item.label);
  }

  const bannedPatterns = [
    /AI\s*模型与代理/,
    /记忆与数据/,
    /个人与提醒/,
    /LLM\s*设置/,
    /采集与设备\s*(?:→|->)\s*(?:主动)?感知时段/,
    /设置\s*(?:→|->)\s*模型与对话\s*(?:→|->)\s*本机调用额度/,
  ];

  const violations = [];
  for (const file of files) {
    const rel = path.relative(srcRoot, file).replace(/\\/g, '/');
    const content = fs.readFileSync(file, 'utf8');
    const lines = content.split(/\r?\n/);

    for (let idx = 0; idx < lines.length; idx++) {
      const line = lines[idx];
      // Skip the defensive sanitizer regex lines inside humanizeUiError.ts itself
      if (rel === 'lib/humanizeUiError.ts' && line.includes('.replace(/')) {
        continue;
      }

      for (const re of bannedPatterns) {
        if (re.test(line)) {
          violations.push(`${rel}:${idx + 1} banned stale Settings reference (${re}): ${line.trim()}`);
        }
      }

      // Validate every literal "设置 → <Group>" and "设置 → <Group> → <Sub>"
      const crumbRe = /设置\s*(?:→|->)\s*([^「」『』“”"'，。；：、（）()\s→-]+)(?:\s*(?:→|->)\s*([^「」『』“”"'，。；：、（）()\s→-]+))?/g;
      for (const m of line.matchAll(crumbRe)) {
        const groupName = m[1];
        const subName = m[2];
        if (groupName.includes('${')) continue;
        if (!validGroups.has(groupName)) {
          violations.push(`${rel}:${idx + 1} unknown Settings group "${groupName}": ${line.trim()}`);
          continue;
        }
        if (subName && !subName.includes('${')) {
          const validSubs = validSubsByGroup.get(groupName);
          if (!validSubs?.has(subName)) {
            violations.push(`${rel}:${idx + 1} unknown sub-page "${subName}" under "${groupName}": ${line.trim()}`);
          }
        }
      }
    }
  }

  assert.deepEqual(violations, [], `Found stale or hallucinated Settings breadcrumbs:\n${violations.join('\n')}`);

  // Defensive normalizer in humanizeUiError rewrites legacy cached backend breadcrumbs
  const normalized = humanizeMod.humanizeUiError(
    '当前外部代理授权已过期，请前往「设置 → AI 模型与代理」重新登录。',
  );
  assert.ok(normalized.includes('设置 → 模型与对话'), normalized);
  assert.ok(!normalized.includes('AI 模型与代理'), normalized);
});

// ---------------------------------------------------------------------------
// R80-T2: Always-accessible 重新登录 button on every detected external CLI agent
// ---------------------------------------------------------------------------
test('R80-T2: ExternalAgentsPane HarnessRow always surfaces 重新登录 for installed/connected Pi CLI, Codex, AGY, and Hermes', () => {
  const { resolveExternalReauthAction, resolveExternalAuthPill } = externalAuthMod;
  const { HarnessRow } = externalAgentsMod;

  // All 4 supported external agents surface subtle 重新登录 even when auth_status === 'ready' (authPill === null)
  for (const id of ['pi', 'codex', 'agy', 'hermes']) {
    const agent = {
      id,
      installed: true,
      readonly_query: true,
      code: 'ready',
      auth_status: 'ready',
      executable_sha256: `sha-${id}`,
      version: '1.2.3',
    };
    const pill = resolveExternalAuthPill(id, agent, null);
    assert.equal(pill, null, `${id} ready agent should have null authPill`);
    const action = resolveExternalReauthAction(id, agent, null, pill);
    assert.ok(action?.visible, `${id} connected agent MUST still show reauth button`);
    assert.equal(action.label, '重新登录');
    assert.equal(action.emphasis, 'subtle');
    assert.ok(action.reauthCommand.length > 0, `${id} should include default reauth command`);
  }

  // Expired auth upgrades emphasis to calm warning
  const expiredPill = resolveExternalAuthPill('pi', { auth_status: 'expired' }, null);
  const expiredAction = resolveExternalReauthAction('pi', { installed: true, code: 'ready' }, null, expiredPill);
  assert.equal(expiredAction?.emphasis, 'warning');
  assert.equal(expiredAction?.label, '重新登录');

  // Probe-failed installed agent also highlights 重新登录 in warning emphasis
  const probeFailedAction = resolveExternalReauthAction(
    'pi',
    { installed: true, code: 'metadata_probe_failed', readonly_query: false },
    null,
    null,
  );
  assert.equal(probeFailedAction?.visible, true);
  assert.equal(probeFailedAction?.emphasis, 'warning');
  assert.equal(probeFailedAction?.label, '重新登录');

  // Missing auth shows 去登录 in secondary emphasis
  const missingPill = resolveExternalAuthPill('codex', { code: 'missing_authentication' }, null);
  const missingAction = resolveExternalReauthAction('codex', { installed: true, code: 'missing_authentication' }, null, missingPill);
  assert.equal(missingAction?.emphasis, 'secondary');
  assert.equal(missingAction?.label, '去登录');

  // Not-installed and unsupported harnesses do NOT render reauth
  assert.equal(
    resolveExternalReauthAction('pi', { installed: false, code: 'not_installed', readonly_query: false }, null, null),
    null,
  );
  assert.equal(resolveExternalReauthAction('pi', undefined, null, null), null);
  assert.equal(resolveExternalReauthAction('claude', { installed: true, code: 'adapter_not_verified' }, null, null), null);

  // SSR render check: connected & selected Pi CLI MUST render 重新登录 button with subtle styling
  const piHarness = harnessesMod.supportedHarnesses.find(h => h.id === 'pi');
  const connectedPiHtml = renderToStaticMarkup(
    createElement(HarnessRow, {
      harness: piHarness,
      agent: {
        id: 'pi',
        installed: true,
        readonly_query: true,
        code: 'ready',
        configuration: 'configured',
        auth_status: 'ready',
        executable: 'C:/Program Files/nodejs/pi.cmd',
        executable_sha256: 'sha-pi-1',
        version: '0.1.0',
        provider: 'google-ai-ultra',
        model: 'gemini-4-neon',
      },
      activeBinding: {
        provider: 'google-ai-ultra',
        model: 'gemini-4-neon',
        executable: 'C:/Program Files/nodejs/pi.cmd',
        executable_sha256: 'sha-pi-1',
        harness_version: '0.1.0',
      },
      authPill: null,
      reauthing: false,
      selected: true,
      disabled: false,
      reasoning: 'medium',
      modelValue: 'google-ai-ultra::gemini-4-neon',
      modelOptions: [{ value: 'google-ai-ultra::gemini-4-neon', label: 'gemini-4-neon' }],
      displayProvider: 'google-ai-ultra',
      displayModel: 'gemini-4-neon',
      onModelChange: () => {},
      onReasoningChange: () => {},
      onChoose: () => {},
      onReauth: () => {},
    }),
  );
  assert.ok(connectedPiHtml.includes('data-testid="external-reauth-btn-pi"'), connectedPiHtml);
  assert.ok(connectedPiHtml.includes('data-reauth-emphasis="subtle"'), connectedPiHtml);
  assert.ok(connectedPiHtml.includes('external-reauth-btn is-subtle'), connectedPiHtml);
  assert.ok(connectedPiHtml.includes('aria-label="重新登录 Pi CLI"'), connectedPiHtml);
  assert.ok(connectedPiHtml.includes('重新登录'), connectedPiHtml);
  assert.ok(connectedPiHtml.includes('type="button"'), connectedPiHtml);

  // SSR render check: expired Pi CLI renders warning-styled 重新登录 button
  const expiredPiHtml = renderToStaticMarkup(
    createElement(HarnessRow, {
      harness: piHarness,
      agent: {
        id: 'pi',
        installed: true,
        readonly_query: true,
        code: 'ready',
        auth_status: 'expired',
        executable_sha256: 'sha-pi-1',
        version: '0.1.0',
      },
      activeBinding: null,
      authPill: expiredPill,
      reauthing: false,
      selected: false,
      disabled: false,
      reasoning: '',
      modelValue: '',
      modelOptions: [],
      displayProvider: '',
      displayModel: '',
      onModelChange: () => {},
      onReasoningChange: () => {},
      onChoose: () => {},
      onReauth: () => {},
    }),
  );
  assert.ok(expiredPiHtml.includes('data-testid="external-reauth-btn-pi"'), expiredPiHtml);
  assert.ok(expiredPiHtml.includes('data-reauth-emphasis="warning"'), expiredPiHtml);
  assert.ok(expiredPiHtml.includes('external-reauth-btn is-warning'), expiredPiHtml);
  assert.ok(
    expiredPiHtml.includes('class="settings-pill" data-tone="warning">已安装 · 0.1.0 · 登录已过期</span>'),
    `Expired auth status pill must render warning amber, never positive green: ${expiredPiHtml}`,
  );
  assert.ok(!expiredPiHtml.includes('data-tone="positive">已安装 · 0.1.0 · 登录已过期'), expiredPiHtml);
});

// ---------------------------------------------------------------------------
// R80-T3: Smart direct-navigation CTA routing (external_agents vs builtin_llm)
// ---------------------------------------------------------------------------
test('R80-T3: resolveModelSettingsTarget and UI CTAs jump straight to external_agents vs builtin_llm', () => {
  const { resolveModelSettingsTarget } = weaveHelpersMod;

  assert.equal(resolveModelSettingsTarget('Pi CLI · gemini-4-neon'), 'external_agents');
  assert.equal(resolveModelSettingsTarget('Codex · gpt-5'), 'external_agents');
  assert.equal(resolveModelSettingsTarget('Antigravity CLI · gemini'), 'external_agents');
  assert.equal(resolveModelSettingsTarget('Hermes Agent · claude'), 'external_agents');
  assert.equal(resolveModelSettingsTarget('外部代理'), 'external_agents');

  assert.equal(resolveModelSettingsTarget('内置对话助手 · gpt-5'), 'builtin_llm');
  assert.equal(resolveModelSettingsTarget('内置模型 · deepseek-chat'), 'builtin_llm');
  assert.equal(resolveModelSettingsTarget('Ollama · qwen3:14b'), 'builtin_llm');
  assert.equal(resolveModelSettingsTarget('OpenAI · gpt-5'), 'builtin_llm');

  assert.equal(resolveModelSettingsTarget(''), 'model');
  assert.equal(resolveModelSettingsTarget(null), 'model');
  assert.equal(resolveModelSettingsTarget(undefined), 'model');

  // Verify end-to-end wiring in modal, dock, conversation pane, main.tsx, and settings workspace
  const modalSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/KbDeepWeaveModal.tsx'), 'utf8');
  assert.ok(modalSrc.includes('onOpenModelSettings(resolveModelSettingsTarget(activeRun.backend_label))'));
  assert.ok(modalSrc.includes('onOpenModelSettings(resolveModelSettingsTarget(estimate?.backend_label))'));

  const dockSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/KbWeaveProgressDock.tsx'), 'utf8');
  assert.ok(dockSrc.includes('onOpenModelSettings(resolveModelSettingsTarget(run.backend_label))'));

  const convSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ConversationPane.tsx'), 'utf8');
  assert.ok(convSrc.includes("onModelSettings={() => props.onModelSettings('builtin_llm')}"));
  assert.ok(convSrc.includes("onModelSettings={() => props.onModelSettings('external_agents')}"));

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes('function openModelSettings('));
  assert.ok(mainSrc.includes("choice.backend==='builtin_pi'?'builtin_llm':'external_agents'"));
  assert.ok(mainSrc.includes('onOpenModelSettings={openModelSettings}'));
  assert.ok(mainSrc.includes('onModelSettings={openModelSettings}'));
});

// ---------------------------------------------------------------------------
// R80-T4: DesktopCloseDialog routes close failures through humanizeUiError
// ---------------------------------------------------------------------------
test('R80-T4: DesktopCloseDialog humanizes raw Tauri invoke/Rust close failures without jargon leaks', () => {
  const { formatDesktopCloseError } = closeDialogMod;

  const timeoutOut = formatDesktopCloseError('request timed out waiting for worker (ETIMEDOUT)');
  assert.ok(timeoutOut.includes('超时'), timeoutOut);
  assert.ok(!timeoutOut.includes('ETIMEDOUT'), timeoutOut);

  const sqliteOut = formatDesktopCloseError(new Error('SQLITE_BUSY: database is locked'));
  assert.ok(sqliteOut.includes('后台写入'), sqliteOut);
  assert.ok(!sqliteOut.includes('SQLITE_BUSY'), sqliteOut);

  const panicOut = formatDesktopCloseError('panicked at desktop_root.rs:42');
  assert.ok(panicOut.includes('本机数据'), panicOut);
  assert.ok(!panicOut.includes('panicked'), panicOut);

  const cleanZh = '正在等待手机同步写入完成，请稍候片刻再点击退出。';
  assert.equal(formatDesktopCloseError(cleanZh), cleanZh);

  const src = fs.readFileSync(path.resolve(root, 'src/features/source-controls/DesktopCloseDialog.tsx'), 'utf8');
  assert.ok(src.includes('humanizeUiError'));
  assert.ok(src.includes('formatDesktopCloseError(error)'));
});

// ---------------------------------------------------------------------------
// R80-T5 (#445/#446 P1): Top agent banner never contradicts expired auth + Deep Weave budget race guard
// ---------------------------------------------------------------------------
test('R80-T5: ExternalAgentsPane top banner reflects expired/missing auth (never 已就绪) and KbDeepWeaveModal preserves user budget on async re-estimate', () => {
  const { resolveActiveAgentBannerState, resolveExternalAuthPill } = externalAuthMod;
  const expiredPill = resolveExternalAuthPill('pi', { auth_status: 'expired' }, null);
  const expiredBanner = resolveActiveAgentBannerState({
    waiting: false,
    connected: true,
    hasAgent: true,
    active: 'external',
    current: 'Pi CLI · gemini-4-neon',
    agentReady: true,
    configurationState: 'ready',
    builtinProbeFailed: false,
    activeAuthPill: expiredPill,
  });
  assert.equal(expiredBanner.isWarning, true);
  assert.ok(expiredBanner.summary.includes('登录已过期'), expiredBanner.summary);
  assert.ok(expiredBanner.summary.includes('重新登录'), expiredBanner.summary);
  assert.ok(!expiredBanner.summary.includes('已就绪'), `Must never contradict expired card with 已就绪: ${expiredBanner.summary}`);

  const missingPill = resolveExternalAuthPill('codex', { code: 'missing_authentication' }, null);
  const missingBanner = resolveActiveAgentBannerState({
    waiting: false,
    connected: true,
    hasAgent: true,
    active: 'external',
    current: 'Codex · gpt-5',
    agentReady: false,
    configurationState: 'ready',
    builtinProbeFailed: false,
    activeAuthPill: missingPill,
  });
  assert.equal(missingBanner.isWarning, true);
  assert.ok(missingBanner.summary.includes('去登录'), missingBanner.summary);

  const healthyBanner = resolveActiveAgentBannerState({
    waiting: false,
    connected: true,
    hasAgent: true,
    active: 'external',
    current: 'Pi CLI · gemini-4-neon',
    agentReady: true,
    configurationState: 'ready',
    builtinProbeFailed: false,
    activeAuthPill: null,
  });
  assert.equal(healthyBanner.isWarning, false);
  assert.ok(healthyBanner.summary.includes('已就绪'), healthyBanner.summary);

  // Budget overwrite race guard: user picked 不设上限 (0) -> async estimate for 18k tokens must NOT overwrite to 50_000
  const { resolveNextEstimateBudget } = weaveHelpersMod;
  const smallEstimate = { estimated_total_tokens: 18_000 };
  assert.equal(resolveNextEstimateBudget(0, smallEstimate, true), 0);
  assert.equal(resolveNextEstimateBudget(300_000, smallEstimate, true), 300_000);
  assert.equal(resolveNextEstimateBudget(150_000, smallEstimate, false), 50_000);

  const modalSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/KbDeepWeaveModal.tsx'), 'utf8');
  assert.ok(modalSrc.includes('budgetTouchedByUserRef'));
  assert.ok(modalSrc.includes('selectBudgetTokens'));
  assert.ok(modalSrc.includes('resolveNextEstimateBudget'));
});

// ---------------------------------------------------------------------------
// R80-T6 (#445/#446 P2): Onboarding heading focus-visible, PiProviderPicker slug hiding, Chat fresh folder-import reset
// ---------------------------------------------------------------------------
test('R80-T6: Onboarding heading hides non-keyboard focus box, PiProviderPicker hides openai_compatible slug, and Chat clears stale error/draft on fresh folder import', () => {
  const onboardingCss = fs.readFileSync(path.resolve(root, 'src/features/onboarding/onboarding.css'), 'utf8');
  assert.ok(onboardingCss.includes('.onboarding-body > h2:focus:not(:focus-visible)'));
  assert.ok(onboardingCss.includes('.onboarding-body > h2:focus-visible'));

  const { PiProviderPicker, formatProviderPickerSubId } = providerPickerMod;
  const compat = piContractsMod.FALLBACK_PROVIDERS.find(p => p.id === 'openai_compatible');
  assert.equal(formatProviderPickerSubId(compat), '');
  assert.equal(
    formatProviderPickerSubId(piContractsMod.FALLBACK_PROVIDERS.find(p => p.id === 'anthropic_messages')),
    '',
  );
  assert.equal(
    formatProviderPickerSubId({ id: 'openai', name: 'OpenAI', official: true, models: [] }),
    '',
  );
  assert.equal(
    formatProviderPickerSubId({ id: 'google-ai-ultra', name: 'Google AI Ultra', official: true, models: [] }),
    'google-ai-ultra',
  );

  const pickerHtml = renderToStaticMarkup(
    createElement(PiProviderPicker, {
      providers: piContractsMod.FALLBACK_PROVIDERS,
      value: 'openai_compatible',
      onSelect: () => {},
    }),
  );
  assert.ok(pickerHtml.includes('OpenAI 兼容服务（自定义 / 本机）'), pickerHtml);
  assert.ok(!pickerHtml.includes('openai_compatible'), `Trigger button must not leak raw snake_case slug: ${pickerHtml}`);

  const builtinSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/BuiltinChatPane.tsx'), 'utf8');
  assert.ok(builtinSrc.includes('!folderImportActive && probeFailed'));
  assert.ok(builtinSrc.includes('!folderImportActive && !ready && connectionError'));
  assert.ok(builtinSrc.includes("setError('');\n      setErrorCode('');\n      setText('');"));

  const chatSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ChatPane.tsx'), 'utf8');
  assert.ok(chatSrc.includes('!folderImportActive && !ready && !checking'));
  assert.ok(chatSrc.includes("setError('');\n      setErrorCode('');\n      setInput('');"));

  const convSrc = fs.readFileSync(path.resolve(root, 'src/features/chat/ConversationPane.tsx'), 'utf8');
  assert.ok(convSrc.includes('props.newChatNonce'));
  assert.ok(convSrc.includes('props.folderImportTrigger?.nonce'));
});

// ---------------------------------------------------------------------------
// R80-T7 (#465/#466 P3 #1 + sandbox_not_confirmed defense-in-depth)
// ---------------------------------------------------------------------------
test('R80-T7: KbDeepWeaveModal surfaces backend warning_message when !llm_ready and humanizeUiError maps sandbox_not_confirmed', () => {
  const { humanizeUiError } = humanizeMod;

  const bareSandbox = humanizeUiError('sandbox_not_confirmed');
  assert.ok(bareSandbox.includes('设置 → 模型与对话 → 外部代理'), bareSandbox);
  assert.ok(!bareSandbox.includes('sandbox_not_confirmed'), bareSandbox);

  const wrappedSandbox = humanizeUiError(
    '本次回答未完成，请核对连接、授权或预算。（sandbox_not_confirmed）',
  );
  assert.ok(wrappedSandbox.includes('设置 → 模型与对话 → 外部代理'), wrappedSandbox);
  assert.ok(!wrappedSandbox.includes('sandbox_not_confirmed'), wrappedSandbox);

  const codexNoConsentHtml = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: null,
      initialEstimate: {
        scope: 'recent_7d',
        pending_items: 10,
        cached_items: 0,
        estimated_input_tokens: 12000,
        estimated_output_tokens: 3000,
        estimated_total_tokens: 15000,
        estimated_llm_calls: 3,
        estimated_duration_secs: 20,
        llm_ready: false,
        is_local_model: false,
        backend_label: 'Codex · gpt-6.3-astra',
        warning_message:
          '当前外部代理（Codex · gpt-6.3-astra）尚未开启本机记忆读取授权，请在「设置 → 模型与对话 → 外部代理」开启后再启动深度梳理。',
      },
      onClose: () => {},
      onRunUpdated: () => {},
      onOpenModelSettings: () => {},
    }),
  );
  assert.ok(codexNoConsentHtml.includes('data-testid="weave-no-llm-notice"'), codexNoConsentHtml);
  assert.ok(codexNoConsentHtml.includes('当前模型暂未就绪'), codexNoConsentHtml);
  assert.ok(codexNoConsentHtml.includes('尚未开启本机记忆读取授权'), codexNoConsentHtml);
  assert.ok(
    !codexNoConsentHtml.includes('当前尚未配置可用的大模型'),
    `Must not show unconfigured headline when backend warning_message explains missing memory consent: ${codexNoConsentHtml}`,
  );

  // When warning_message is empty/absent, falls back to clean unconfigured headline
  const emptyWarningHtml = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: null,
      initialEstimate: {
        scope: 'recent_7d',
        pending_items: 10,
        cached_items: 0,
        estimated_input_tokens: 12000,
        estimated_output_tokens: 3000,
        estimated_total_tokens: 15000,
        estimated_llm_calls: 3,
        estimated_duration_secs: 20,
        llm_ready: false,
        is_local_model: false,
        backend_label: '',
        warning_message: '',
      },
      onClose: () => {},
      onRunUpdated: () => {},
      onOpenModelSettings: () => {},
    }),
  );
  assert.ok(emptyWarningHtml.includes('当前尚未配置可用的大模型'), emptyWarningHtml);
  assert.ok(emptyWarningHtml.includes('设置 → 模型与对话'), emptyWarningHtml);
});
