import assert from 'node:assert/strict';
import path from 'node:path';
import fs from 'node:fs';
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
  const out = path.join(cacheDir, `mw-r79-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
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

const humanizeMod = await loadTs('src/lib/humanizeUiError.ts');
const invokeMod = await loadTs('src/bridge/invoke.ts');
const inlineAlertMod = await loadTs('src/components/ui/InlineAlert.tsx');
const weaveHelpersMod = await loadTs('src/features/graph/weaveHelpers.ts');
const deepWeaveModalMod = await loadTs('src/features/graph/KbDeepWeaveModal.tsx');
const progressDockMod = await loadTs('src/features/graph/KbWeaveProgressDock.tsx');
const modelMemoryMod = await loadTs('src/features/settings/ModelMemorySettings.tsx');
const updateBannerMod = await loadTs('src/components/AppUpdatePushBanner.tsx');

// ---------------------------------------------------------------------------
// R79-T1: Centralized humanizeUiError covers 18+ raw patterns & preserves clean Chinese
// ---------------------------------------------------------------------------
test('R79-T1: humanizeUiError translates 18+ raw technical/HTTP/OS/snake_case errors while preserving clean Chinese', () => {
  const { humanizeUiError, isRawTechnicalErrorText } = humanizeMod;

  // Preserves already-clear Chinese copy verbatim
  const cleanZh = '外部代理未开启记忆读取授权，请在设置中启用后重试。';
  assert.equal(humanizeUiError(cleanZh), cleanZh);
  assert.equal(isRawTechnicalErrorText(cleanZh), false);

  const cases = [
    ['llm_error_auto_paused', '安全暂停'],
    ['token_budget_reached', '预算上限'],
    ['weave_budget_already_reached', '不设上限'],
    ['auth_or_quota', '模型与对话'],
    ['missing_authentication', '重新登录'],
    ['emergency_stop', '紧急停止'],
    ['interrupted_restart', '应用重启'],
    ['user_paused', '手动暂停'],
    ['background_not_ready', '记忆读取授权'],
    ['core_unavailable', '工作服务'],
    ['HTTP 401 Unauthorized: invalid_api_key', '模型与对话'],
    ['status code 403 Forbidden', '模型与对话'],
    ['HTTP 429 Too Many Requests: rate limit exceeded', '限流'],
    ['502 Bad Gateway from upstream provider', '暂时繁忙'],
    ['503 Service Unavailable: overloaded_error', '暂时繁忙'],
    ['connect ECONNREFUSED 127.0.0.1:7890', '代理'],
    ['request timed out after 120s (ETIMEDOUT)', '超时'],
    ['SQLITE_BUSY: database is locked', '后台写入'],
    ['SyntaxError: Unexpected token < in JSON at position 0', '格式异常'],
    ['serde_json error: EOF while parsing a value', '格式异常'],
    ['ENOENT: no such file or directory (os error 2)', '未找到'],
    ['EACCES: permission denied (os error 5)', '权限'],
    ['The process cannot access the file because it is being used by another process (os error 32)', '占用'],
    ['Traceback (most recent call last):\n  File "worker.py", line 10', '意外中断'],
    ['{"error":{"code":"invalid_api_key","message":"Incorrect API key provided"}}', '模型与对话'],
    ['totally_unknown_snake_code', '本机数据安全'],
  ];

  for (const [raw, expectedSnippet] of cases) {
    const out = humanizeUiError(raw);
    assert.ok(
      out.includes(expectedSnippet),
      `Expected humanizeUiError(${JSON.stringify(raw)}) to contain ${JSON.stringify(expectedSnippet)}, got: ${out}`,
    );
    assert.ok(!out.includes('llm_error_auto_paused'), `Must not leak snake_case: ${out}`);
    assert.ok(!out.includes('ECONNREFUSED'), `Must not leak ECONNREFUSED: ${out}`);
    assert.ok(!out.includes('SQLITE_'), `Must not leak SQLITE_: ${out}`);
    assert.ok(!out.includes('Traceback'), `Must not leak Traceback: ${out}`);
    assert.ok(!out.includes('totally_unknown_snake_code'), `Must not leak unknown snake_case: ${out}`);
  }
});

// ---------------------------------------------------------------------------
// R79-T2: BridgeError and InlineAlert auto-humanize raw dumps while preserving codes
// ---------------------------------------------------------------------------
test('R79-T2: BridgeError preserves code while humanizing raw errors and InlineAlert guards non-thrown messages', () => {
  const err = new invokeMod.BridgeError('auth_or_quota', 'HTTP 401 Unauthorized');
  assert.equal(err.code, 'auth_or_quota');
  assert.ok(err.message.includes('模型与对话'), err.message);
  assert.ok(!err.message.includes('401'), err.message);

  const cleanErr = new invokeMod.BridgeError('unexpected_view', '无法读取知识图谱。');
  assert.equal(cleanErr.code, 'unexpected_view');
  assert.equal(cleanErr.message, '无法读取知识图谱。');

  const alertHtml = renderToStaticMarkup(
    createElement(inlineAlertMod.InlineAlert, {
      tone: 'warning',
      message: 'connect ECONNREFUSED 127.0.0.1:8080',
    }),
  );
  assert.ok(!alertHtml.includes('ECONNREFUSED'), alertHtml);
  assert.ok(alertHtml.includes('代理'), alertHtml);

  // AppUpdatePushBanner humanizes non-thrown raw updater.error dumps
  const bannerHtml = renderToStaticMarkup(
    createElement(updateBannerMod.AppUpdatePushBanner, {
      updater: {
        bannerVisible: true,
        error: 'HTTP 502 Bad Gateway',
        installing: false,
        result: {
          current_version: '0.1.70',
          latest_version: '0.1.71',
          update_available: true,
          download_url: 'https://example.com/setup.exe',
          release_notes: 'Phase 6',
        },
        installNow: async () => {},
        openReleasePage: async () => {},
        dismissBanner: () => {},
      },
      onOpenSettings: () => {},
    }),
  );
  assert.ok(!bannerHtml.includes('502'), bannerHtml);
  assert.ok(bannerHtml.includes('暂时繁忙'), bannerHtml);
});

// ---------------------------------------------------------------------------
// R79-T3: Onboarding Step 2 ModelMemorySettings recognizes Pi CLI / External Agents
// ---------------------------------------------------------------------------
test('R79-T3: ModelMemorySettings recognizes Step 1 Pi CLI without saved API key and unlocks memory switches', () => {
  const piConnectedState = {
    llm: { revision: 1, choice: null, has_credential: false },
    related: { kind: 'builtin_memory_consent', enabled: false, requires_external: false },
    imports: { kind: 'import_memory_settings', enabled: false, requires_external: false, model_revision: 1 },
    agentSelection: {
      kind: 'agent_selection',
      ready: true,
      switching: false,
      configuration_state: 'ready',
      selection: {
        schema_version: 1,
        revision: 3,
        choice: {
          backend: 'pi',
          binding: {
            provider: 'google-ai-ultra',
            model: 'gemini-4-neon',
            executable_sha256: 'abc123',
            harness_version: '0.1.0',
          },
        },
      },
    },
    agentSettings: {
      harness_id: 'pi',
      configured: true,
      enabled: true,
      background_enabled: false,
      background_provider: null,
      memory_enabled: true,
      provider: 'google-ai-ultra',
      model: 'gemini-4-neon',
      policy_revision: 7,
      configuration_state: 'ready',
      cleanup_pending: false,
      token_limit: 0,
      spent: 0,
      reserved: 0,
    },
  };

  const resolved = modelMemoryMod.resolveConnectedModelMemoryEngine(piConnectedState);
  assert.equal(resolved.mode, 'external');
  assert.equal(resolved.agentName, 'Pi CLI');
  assert.equal(resolved.label, 'Pi CLI · gemini-4-neon');
  assert.equal(resolved.hasExternalAgent, true);
  assert.equal(resolved.hasBuiltinModel, false);

  const piHtml = renderToStaticMarkup(
    createElement(modelMemoryMod.ModelMemorySettings, {
      connected: true,
      memoryEnabled: true,
      refreshRevision: 0,
      context: 'onboarding',
      initialState: piConnectedState,
      onChanged: () => {},
      onOpenModel: () => {},
    }),
  );
  assert.ok(piHtml.includes('data-testid="model-memory-authorized-card"'));
  assert.ok(piHtml.includes('已连接 Pi CLI · gemini-4-neon'));
  assert.ok(piHtml.includes('已复用第 1 步连接的本机 Pi CLI'));
  assert.ok(piHtml.includes('启用 Pi CLI 对话'));
  assert.ok(piHtml.includes('允许 Pi CLI 读取本机记忆与导入资料'));
  assert.ok(!piHtml.includes('尚未保存模型'), 'Must NEVER show 尚未保存模型 when Pi CLI is connected');
  assert.ok(!piHtml.includes('先保存上方模型连接配置'), 'Must NEVER block Step 2 when Pi CLI is connected');

  // Dual-configured case: builtin_pi is active AND a prior external agent is configured -> MUST render ONLY built-in switches (never mislabel external switches as 内置模型!)
  const dualBuiltinActiveState = {
    ...piConnectedState,
    llm: {
      revision: 2,
      choice: { provider: 'openai', endpoint: 'https://api.openai.com/v1', model: 'gpt-5', route: 'external_https' },
      has_credential: true,
    },
    related: { kind: 'builtin_memory_consent', enabled: true, requires_external: true },
    imports: { kind: 'import_memory_settings', enabled: false, requires_external: true, model_revision: 2 },
    agentSelection: {
      ...piConnectedState.agentSelection,
      selection: { schema_version: 1, revision: 5, choice: { backend: 'builtin_pi' } },
    },
  };
  const dualHtml = renderToStaticMarkup(
    createElement(modelMemoryMod.ModelMemorySettings, {
      connected: true,
      memoryEnabled: true,
      refreshRevision: 0,
      initialState: dualBuiltinActiveState,
      onChanged: () => {},
    }),
  );
  assert.ok(dualHtml.includes('已连接 内置模型 · gpt-5'));
  assert.ok(dualHtml.includes('允许此模型使用相关长期记忆'));
  assert.ok(dualHtml.includes('自动整理导入资料'));
  assert.ok(!dualHtml.includes('启用 内置模型 对话'), 'Must NEVER render mislabeled external switch for builtin mode');
  assert.ok(!dualHtml.includes('data-testid="model-memory-external-dialog-row"'));

  // scope="builtin" inside Settings -> 内置模型 tab must stay focused on built-in model (no Step 1 / Pi CLI leak)
  const scopedBuiltinHtml = renderToStaticMarkup(
    createElement(modelMemoryMod.ModelMemorySettings, {
      connected: true,
      memoryEnabled: true,
      refreshRevision: 0,
      scope: 'builtin',
      initialState: piConnectedState,
      onChanged: () => {},
    }),
  );
  assert.ok(scopedBuiltinHtml.includes('data-testid="model-memory-unconfigured"'));
  assert.ok(scopedBuiltinHtml.includes('尚未保存内置模型'));
  assert.ok(!scopedBuiltinHtml.includes('第 1 步'), 'Built-in settings tab must never leak Step 1 onboarding copy');

  // Unconfigured state (neither external agent nor built-in model)
  const noneHtml = renderToStaticMarkup(
    createElement(modelMemoryMod.ModelMemorySettings, {
      connected: true,
      memoryEnabled: true,
      refreshRevision: 0,
      initialState: {
        llm: { revision: 1, choice: null, has_credential: false },
        related: null,
        imports: null,
        agentSelection: {
          kind: 'agent_selection',
          ready: false,
          switching: false,
          configuration_state: 'unconfigured',
          selection: { schema_version: 1, revision: 1, choice: { backend: 'builtin_pi' } },
        },
        agentSettings: null,
      },
      onChanged: () => {},
      onOpenModel: () => {},
    }),
  );
  assert.ok(noneHtml.includes('data-testid="model-memory-unconfigured"'));
  assert.ok(noneHtml.includes('配置模型'));
});

// ---------------------------------------------------------------------------
// R79-T4: Deep Weave llm_error_auto_paused & failed state display + recovery actions
// ---------------------------------------------------------------------------
test('R79-T4: Deep Weave modal and progress dock humanize llm_error_auto_paused/failed and show error_message + recovery CTAs', () => {
  const pausedRun = {
    run_id: 'run-err-1',
    mode: 'deep',
    status: 'paused',
    stage: 'distill',
    pause_reason: 'llm_error_auto_paused',
    error_message: '外部代理 Pi CLI 尚未开启记忆读取授权，请在设置中允许访问工作记忆后重试。',
    backend_label: 'Pi CLI · gemini-4-neon',
    estimated_tokens: 95_000,
    max_token_budget: 0,
    tokens_in: 12_000,
    tokens_out: 3_000,
    llm_calls: 2,
    total_items: 24,
    completed_items: 5,
    nodes_upserted: 2,
    edges_upserted: 4,
    workstreams_upserted: 1,
    insights_created: 0,
    started_ms: 1,
    updated_ms: 2,
  };

  const presentation = weaveHelpersMod.describeWeavePauseState(pausedRun);
  assert.equal(presentation.showModelSettingsAction, true);
  assert.equal(presentation.resumeLabel, '重试继续');
  assert.ok(!presentation.headline.includes('llm_error_auto_paused'));
  assert.ok(presentation.detail?.includes('外部代理 Pi CLI'));

  const modalHtml = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: pausedRun,
      onClose: () => {},
      onRunUpdated: () => {},
      onOpenModelSettings: () => {},
    }),
  );
  assert.ok(modalHtml.includes('data-testid="weave-pause-reason"'));
  assert.ok(modalHtml.includes('data-testid="weave-error-detail"'));
  assert.ok(modalHtml.includes('外部代理 Pi CLI 尚未开启记忆读取授权'));
  assert.ok(modalHtml.includes('data-testid="weave-check-model-btn"'));
  assert.ok(modalHtml.includes('前往检查模型连接'));
  assert.ok(modalHtml.includes('重试继续'));
  assert.ok(modalHtml.includes('不限额度'));
  assert.ok(!modalHtml.includes('llm_error_auto_paused'), 'Modal must never show raw llm_error_auto_paused');

  // Failed run status is also resumable and rendered cleanly with calm amber UI
  const failedRun = { ...pausedRun, status: 'failed', pause_reason: null, error_message: 'HTTP 429 Too Many Requests' };
  const failedModalHtml = renderToStaticMarkup(
    createElement(deepWeaveModalMod.KbDeepWeaveModal, {
      open: true,
      activeRun: failedRun,
      onClose: () => {},
      onRunUpdated: () => {},
      onOpenModelSettings: () => {},
    }),
  );
  assert.ok(failedModalHtml.includes('data-testid="weave-live-progress-panel"'));
  assert.ok(failedModalHtml.includes('限流'));
  assert.ok(!failedModalHtml.includes('429'));
  assert.ok(failedModalHtml.includes('重试继续'));

  const dockHtml = renderToStaticMarkup(
    createElement(progressDockMod.KbWeaveProgressDock, {
      run: pausedRun,
      onRunUpdated: () => {},
      onOpenModal: () => {},
      onOpenCockpit: () => {},
      onOpenModelSettings: () => {},
    }),
  );
  assert.ok(dockHtml.includes('data-testid="weave-progress-dock"'));
  assert.ok(dockHtml.includes('模型调用异常（断点已保留）'));
  assert.ok(dockHtml.includes('data-testid="weave-dock-error-note"'));
  assert.ok(dockHtml.includes('data-testid="weave-dock-check-model-btn"'));
  assert.ok(dockHtml.includes('检查模型'));
  assert.ok(dockHtml.includes('重试继续'));
  assert.ok(!dockHtml.includes('llm_error_auto_paused'));
});
