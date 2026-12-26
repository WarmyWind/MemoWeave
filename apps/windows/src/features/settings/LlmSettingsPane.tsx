import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ExternalLink, Eye } from 'lucide-react';
import { toast } from 'sonner';
import {
  request,
  type CredentialChange,
  type LlmChoice,
  type LlmProbeResult,
  type LlmSettings,
  type PiLocalAuthInfo,
  type PiProviderEntry,
  type ProviderSecretChanges,
  type SecretChange,
  type View,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { UiSelect } from '../../components/ui/Select';
import { humanizeUiError } from '../../lib/humanizeUiError';
import { ModelMemorySettings } from './ModelMemorySettings';
import { PiLocalAuthBar } from './PiLocalAuthBar';
import { openSafeExternalUrl, PiOAuthCard } from './PiOAuthCard';
import { EMPTY_SECRETS, PiProviderAuthFields, type SecretDraft } from './PiProviderAuthFields';
import { PiModelPicker, PiProviderPicker } from './PiProviderPicker';
import {
  canonicalProviderId,
  FALLBACK_PROVIDERS,
  GOOGLE_AI_ULTRA_DOCS_URL,
  GOOGLE_CLOUD_CREDENTIALS_URL,
  isLegacyProvider,
  mergeNeutralProviders,
} from './piContracts';
import './settings.css';

const INITIAL: LlmChoice = {
  provider: 'openai_compatible',
  endpoint: 'http://127.0.0.1:8080/v1',
  model: '',
  route: 'loopback',
};

const QUICK_PROVIDERS = [
  { id: 'google-ai-ultra', label: 'Google AI Ultra' },
  { id: 'google-vertex', label: 'Google Vertex' },
  { id: 'google', label: 'Gemini API' },
  { id: 'anthropic', label: 'Anthropic' },
  { id: 'openai', label: 'OpenAI' },
  { id: 'deepseek', label: 'DeepSeek' },
  { id: 'openai_compatible', label: '自定义 / 本机' },
];

const ERRORS: Record<string, string> = {
  invalid_configuration: '配置格式无法使用，请核对地址、模型 ID 或认证参数。',
  credential_required: '当前提供方需要有效凭据（API Key、OAuth 登录或本机云认证）。',
  client_credentials_required: 'Google AI Ultra 需要用户自备且经 Google 批准的 Desktop OAuth Client ID 与 Client Secret。',
  timeout: '连接检测超时（推理模型或代理可能较慢），请检查网络与代理设置。',
  unauthorized: '凭据验证未通过，请重新填写密钥或重新登录。',
  forbidden: '提供方拒绝了此配置，请核对账号权限、项目或区域。',
  model_not_found: '服务未找到此模型，请核对模型 ID。',
  request_rejected: '模型服务拒绝了请求，请核对服务地址、协议及模型 ID。',
  rate_limited: '服务限制了请求频率，请稍后重试。',
  connection_failed: '未能完成连接检测，请核对服务地址、代理和模型状态。',
  empty_response: '服务返回空结果，请核对模型。',
  cancelled: '连接检测已停止。',
  configuration_changed: '配置已经变化，请检测当前保存的配置。',
  runtime_unavailable: '本机 Pi 连接组件尚未验证，请核对安装。',
};

function toSecretChange(value: string, clear: boolean): SecretChange {
  if (clear) return { kind: 'clear' };
  if (value.trim()) return { kind: 'replace', secret: value.trim() };
  return { kind: 'keep' };
}

function defaultAuthModeFor(p: PiProviderEntry | null): string {
  const id = p?.id || '';
  if (id === 'google-vertex') return 'gcloud';
  if (id === 'amazon-bedrock') return 'default';
  if (id === 'google-ai-ultra' || id === 'openai-codex' || id === 'openai-chatgpt') return 'oauth';
  if (p?.authMethods?.includes('api-key')) return 'api-key';
  if (p?.oauth || p?.authMethods?.includes('oauth')) return 'oauth';
  return 'api-key';
}

function preferredModelFor(p: PiProviderEntry | null): string {
  if (!p?.models?.length) return '';
  if (p.id === 'google-ai-ultra' || p.id === 'google-vertex' || p.id === 'google') {
    const neon = p.models.find(m => m.id === 'gemini-4-neon');
    if (neon) return neon.id;
  }
  return p.models[0].id;
}

function normalizeChoiceForSave(c: LlmChoice): LlmChoice {
  const legacy = isLegacyProvider(c.provider);
  const opt = (s?: string | null) => {
    const t = s?.trim();
    return t ? t : undefined;
  };
  if (legacy) {
    return {
      provider: c.provider,
      endpoint: c.endpoint.trim(),
      model: c.model.trim(),
      route: c.route,
      proxy_mode: opt(c.proxy_mode),
      proxy_url: opt(c.proxy_url),
      supports_image: c.supports_image ?? undefined,
    };
  }
  const baseUrl = opt(c.base_url);
  const isLocal = !!(baseUrl && /^http:\/\/(127\.0\.0\.1|\[::1\]|localhost)(:|\/|$)/.test(baseUrl));
  return {
    provider: c.provider,
    endpoint: '',
    base_url: baseUrl,
    model: c.model.trim(),
    route: isLocal ? 'loopback' : 'external_https',
    auth_mode: opt(c.auth_mode),
    project: opt(c.project),
    location: opt(c.location),
    service_account_path: opt(c.service_account_path),
    aws_region: opt(c.aws_region),
    aws_profile: opt(c.aws_profile),
    proxy_mode: opt(c.proxy_mode),
    proxy_url: opt(c.proxy_url),
    client_id: opt(c.client_id),
    supports_image: c.supports_image ?? undefined,
  };
}

type MemoryPermissionProps = { memoryEnabled: boolean; refreshRevision: number; onOpenMemory: () => void };

export function LlmSettingsPane({
  connected,
  onChanged,
  memoryPermissions,
}: {
  connected: boolean;
  onChanged: () => void;
  memoryPermissions?: MemoryPermissionProps;
}) {
  const [settings, setSettings] = useState<LlmSettings | null>(null);
  const [choice, setChoice] = useState<LlmChoice>(INITIAL);
  const [secrets, setSecrets] = useState<SecretDraft>(EMPTY_SECRETS);
  const [providers, setProviders] = useState<PiProviderEntry[]>(FALLBACK_PROVIDERS);
  const [catalogLoading, setCatalogLoading] = useState(false);
  const [localAuth, setLocalAuth] = useState<PiLocalAuthInfo | null>(null);
  const [detecting, setDetecting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [ready, setReady] = useState(false);
  const [saving, setSaving] = useState(false);
  const [probing, setProbing] = useState(false);
  const [error, setError] = useState('');
  const [result, setResult] = useState<{ result: LlmProbeResult; elapsed: number } | null>(null);
  const alive = useRef(true);
  const running = useRef(false);

  const applySettings = useCallback((view: Extract<View, { kind: 'llm_settings' }>, keepDraft = false) => {
    setSettings(view.settings);
    setReady(view.runtime_ready);
    if (!keepDraft) {
      setChoice(view.settings.choice || INITIAL);
    }
  }, []);

  const refreshSettingsOnly = useCallback(async () => {
    try {
      const v = await request({ kind: 'get_llm_settings' });
      if (alive.current && v.kind === 'llm_settings') {
        applySettings(v, true);
        onChanged();
      }
    } catch {
      // ignore
    }
  }, [applySettings, onChanged]);

  const runDetectAuth = useCallback(async (prefillProject = false) => {
    setDetecting(true);
    try {
      const v = await request({ kind: 'detect_pi_local_auth' });
      if (!alive.current || v.kind !== 'pi_local_auth') return;
      setLocalAuth(v.auth);
      if (prefillProject && v.auth.gcloud.project) {
        setChoice(c => (c.provider === 'google-vertex' && !c.project?.trim() ? { ...c, project: v.auth.gcloud.project } : c));
        toast.success(`已检测到 gcloud 项目：${v.auth.gcloud.project}`);
      } else if (prefillProject) {
        toast('已刷新本机认证状态');
      }
    } catch (e) {
      if (prefillProject && alive.current) toast.error((e as Error).message);
    } finally {
      if (alive.current) setDetecting(false);
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    if (!connected) return () => { alive.current = false; };
    void Promise.all([
      request({ kind: 'get_llm_settings' }),
      request({ kind: 'get_llm_probe_status' }).catch(() => null),
    ]).then(([v, probeView]) => {
      if (!alive.current) return;
      if (v.kind === 'llm_settings') {
        applySettings(v, false);
        setProbing(v.probing);
        if (probeView?.kind === 'llm_probe_status' && probeView.result && probeView.configuration_revision === v.settings.revision) {
          setResult({ result: probeView.result, elapsed: probeView.elapsed_ms ?? 0 });
        }
        if (v.runtime_ready) {
          setCatalogLoading(true);
          void request({ kind: 'list_pi_providers' })
            .then(cv => {
              if (alive.current && cv.kind === 'pi_providers' && cv.catalog.providers?.length) {
                setProviders(mergeNeutralProviders(cv.catalog.providers));
              }
            })
            .catch(() => {})
            .finally(() => alive.current && setCatalogLoading(false));
          void runDetectAuth(false);
        }
      }
    }).catch(e => alive.current && setError((e as Error).message));
    const pickerProviderValue =
    choice.provider === 'openai_compatible' &&
    choice.endpoint.trim().startsWith('https://qianfan.baidubce.com')
      ? 'qianfan'
      : choice.provider;

  return () => {
      alive.current = false;
      if (running.current) void request({ kind: 'cancel_llm_probe' }).catch(() => {});
    };
  }, [connected, applySettings, runDetectAuth]);

  const canonical = canonicalProviderId(choice.provider);
  const providerMeta = useMemo(
    () => providers.find(p => p.id === choice.provider || p.id === canonical) ?? null,
    [providers, choice.provider, canonical]
  );
  const credStatus = settings?.provider_credentials?.[canonical] ?? null;
  const legacy = isLegacyProvider(choice.provider);
  const hasOAuth = !!(providerMeta?.oauth || providerMeta?.authMethods?.includes('oauth'));
  const hasApiKey = !!providerMeta?.authMethods?.includes('api-key');
  const dualAuth = !legacy && choice.provider !== 'google-vertex' && choice.provider !== 'amazon-bedrock' && hasOAuth && hasApiKey;
  const authMode = legacy
    ? 'api-key'
    : (choice.auth_mode || defaultAuthModeFor(providerMeta));

  const edit = useCallback((next: Partial<LlmChoice>) => {
    setChoice(c => ({ ...c, ...next }));
    setResult(null);
  }, []);

  const editSecrets = useCallback((next: Partial<SecretDraft>) => {
    setSecrets(s => ({ ...s, ...next }));
    setResult(null);
  }, []);

  const selectProvider = useCallback((p: PiProviderEntry) => {
    setError('');
    setResult(null);
    setSecrets(EMPTY_SECRETS);
    if (p.id === 'qianfan') {
      setChoice({
        provider: 'openai_compatible',
        endpoint: p.baseUrl || 'https://qianfan.baidubce.com/v2',
        model: p.models[0]?.id || '',
        route: 'external_https',
        proxy_mode: choice.proxy_mode ?? 'auto',
        proxy_url: choice.proxy_url,
      });
      return;
    }
    if (isLegacyProvider(p.id)) {
      if (settings?.choice && settings.choice.provider === p.id) {
        setChoice(settings.choice);
      } else {
        setChoice({
          provider: p.id,
          endpoint: p.id === 'openai_compatible' ? 'http://127.0.0.1:8080/v1' : 'https://api.anthropic.com',
          model: '',
          route: p.id === 'openai_compatible' ? 'loopback' : 'external_https',
          proxy_mode: choice.proxy_mode ?? 'auto',
          proxy_url: choice.proxy_url,
        });
      }
      return;
    }
    const savedCred = settings?.provider_credentials?.[canonicalProviderId(p.id)];
    const defaultMode = savedCred?.has_oauth_credentials && (p.oauth || p.authMethods?.includes('oauth'))
      ? 'oauth'
      : defaultAuthModeFor(p);
    setChoice({
      provider: p.id,
      endpoint: '',
      base_url: '',
      model: preferredModelFor(p),
      route: 'external_https',
      auth_mode: defaultMode,
      project: p.id === 'google-vertex' ? (localAuth?.gcloud.project || '') : '',
      location: p.id === 'google-vertex' ? 'global' : '',
      service_account_path: '',
      aws_region: p.id === 'amazon-bedrock' ? 'us-east-1' : '',
      aws_profile: '',
      proxy_mode: choice.proxy_mode ?? 'auto',
      proxy_url: choice.proxy_url,
      client_id: p.id === 'google-ai-ultra' ? (savedCred?.client_id || '') : '',
      supports_image: null,
    });
  }, [settings, localAuth, choice.proxy_mode, choice.proxy_url]);

  const hasSecretChange = useMemo(() => (
    !!secrets.apiKey.trim() || secrets.clearApiKey ||
    !!secrets.clientSecret.trim() || secrets.clearClientSecret ||
    !!secrets.awsAccessKeyId.trim() || !!secrets.awsSecretAccessKey.trim() || secrets.clearAwsAccess ||
    !!secrets.awsSessionToken.trim() || secrets.clearAwsSession ||
    !!secrets.awsBearerToken.trim() || secrets.clearAwsBearer
  ), [secrets]);

  const dirty = useMemo(() => {
    if (!settings) return false;
    if (hasSecretChange) return true;
    const canon = (c: LlmChoice) => {
      const n = normalizeChoiceForSave(c);
      const pm = n.proxy_mode === 'explicit' ? 'custom' : n.proxy_mode;
      return { ...n, proxy_mode: pm === 'auto' ? undefined : pm };
    };
    const baseline = settings.choice ?? INITIAL;
    return JSON.stringify(canon(choice)) !== JSON.stringify(canon(baseline));
  }, [settings, choice, hasSecretChange]);

  async function importPiCli() {
    setImporting(true);
    setError('');
    try {
      const v = await request({ kind: 'import_pi_cli_auth' });
      if (v.kind === 'pi_cli_auth_imported') {
        const count = v.result.imported_providers.length;
        if (count > 0) {
          toast.success(`已导入 ${count} 个提供方的认证：${v.result.imported_providers.join('、')}`);
          await refreshSettingsOnly();
        } else {
          toast(v.result.exists ? '未找到可导入的新认证项' : '未发现 ~/.pi/agent/auth.json');
        }
      }
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setImporting(false);
    }
  }

  async function save() {
    if (!settings || saving || probing) return;
    setSaving(true);
    setError('');
    setResult(null);
    const normalized = normalizeChoiceForSave(choice);
    const credential: CredentialChange = secrets.clearApiKey
      ? { kind: 'clear' }
      : secrets.apiKey.trim()
      ? { kind: 'replace', secret: secrets.apiKey.trim() }
      : { kind: 'keep' };
    const secretChanges: ProviderSecretChanges = {
      api_key: credential,
      client_secret: toSecretChange(secrets.clientSecret, secrets.clearClientSecret),
      aws_access_key_id: toSecretChange(secrets.awsAccessKeyId, secrets.clearAwsAccess),
      aws_secret_access_key: toSecretChange(secrets.awsSecretAccessKey, secrets.clearAwsAccess),
      aws_session_token: toSecretChange(secrets.awsSessionToken, secrets.clearAwsSession),
      aws_bearer_token: toSecretChange(secrets.awsBearerToken, secrets.clearAwsBearer),
    };
    try {
      const v = await request({
        kind: 'save_llm_settings',
        expected_revision: settings.revision,
        choice: normalized,
        credential,
        secrets: legacy ? undefined : secretChanges,
      });
      if (v.kind !== 'llm_settings') throw Error('LLM配置保存回执无法核对。');
      if (alive.current) {
        applySettings(v, false);
        setSecrets(EMPTY_SECRETS);
        toast.success('模型配置已保存');
      }
      onChanged();
    } catch (e) {
      if (alive.current) setError((e as Error).message);
    } finally {
      if (alive.current) setSaving(false);
    }
  }

  async function probe() {
    if (!settings || probing) return;
    setProbing(true);
    running.current = true;
    setError('');
    setResult(null);
    try {
      const v = await request({ kind: 'probe_llm_connection', expected_revision: settings.revision });
      if (v.kind !== 'llm_connection_probe') throw Error('连接检测回执无法核对。');
      if (alive.current) setResult({ result: v.result, elapsed: v.elapsed_ms });
    } catch (e) {
      if (alive.current) setError((e as Error).message);
    } finally {
      running.current = false;
      if (alive.current) setProbing(false);
    }
  }

  const locked = !settings || saving || probing;
  const canSave = !!(
    connected && !locked && choice.model.trim() &&
    (!legacy || choice.endpoint.trim())
  );
  const proxyMode = choice.proxy_mode === 'explicit' ? 'custom' : (choice.proxy_mode || 'auto');
  const visionValue = choice.supports_image === true ? 'true' : choice.supports_image === false ? 'false' : 'auto';
  const failureCode = result?.result.code || '';
  const rawFailureMsg = result?.result.message || '';
  const failureMessage = ERRORS[failureCode]
    || (/client_credentials_required|Google AI Ultra requires|app-registered/i.test(rawFailureMsg)
      ? ERRORS.client_credentials_required
      : humanizeUiError(
          { code: failureCode, message: rawFailureMsg },
          '连接尚未通过（本机数据安全），请核对模型配置或网络后重试。',
        ));
  const hasLegacySecret = !!(settings?.has_api_key ?? settings?.has_credential) &&
    settings?.choice?.provider === choice.provider &&
    settings?.choice?.endpoint === choice.endpoint;
  const showOAuthCard = !legacy && (
    choice.provider === 'google-ai-ultra' ||
    choice.provider === 'openai-codex' ||
    choice.provider === 'openai-chatgpt' ||
    (hasOAuth && authMode === 'oauth')
  );

  const pickerProviderValue =
    choice.provider === 'openai_compatible' &&
    choice.endpoint.trim().startsWith('https://qianfan.baidubce.com')
      ? 'qianfan'
      : choice.provider;

  return (
    <section className="memory-settings llm-settings" aria-labelledby="llm-settings-title">
      <div className="settings-card-head">
        <div>
          <h3 id="llm-settings-title">内置对话助手的模型连接</h3>
          <p>支持 44 个官方 Pi 模型提供方（含 OAuth、Vertex AI、Bedrock）与自定义/本机服务。</p>
        </div>
        {settings?.choice && (
          <span
            className="settings-pill"
            data-tone={result?.result.state === 'failed' ? 'warning' : result?.result.state === 'connected' ? 'positive' : undefined}
          >
            {result?.result.state === 'failed' ? '连接未通过 · ' : result?.result.state === 'connected' ? '已验证 · ' : '已保存 · '}
            {settings.choice.model}
            {result?.result.state === 'connected' && result.result.supportsImage ? ' · 识图' : ''}
          </span>
        )}
      </div>

      {ready && (
        <PiLocalAuthBar
          auth={localAuth}
          detecting={detecting}
          importing={importing}
          disabled={locked}
          onDetect={() => void runDetectAuth(choice.provider === 'google-vertex')}
          onImportPiCli={() => void importPiCli()}
        />
      )}

      <div className="llm-presets" role="group" aria-label="快捷切换提供方">
        <span>快捷选择</span>
        {QUICK_PROVIDERS.map(q => {
          const entry = providers.find(p => p.id === q.id);
          if (!entry && !isLegacyProvider(q.id)) return null;
          return (
            <button
              key={q.id}
              type="button"
              disabled={locked}
              aria-pressed={choice.provider === q.id || (q.id === 'openai_compatible' && choice.provider === 'anthropic_messages')}
              onClick={() => selectProvider(entry || FALLBACK_PROVIDERS[0])}
            >
              {q.label}
            </button>
          );
        })}
      </div>

      <div className="llm-row">
        <span>模型提供方</span>
        <PiProviderPicker
          providers={providers}
          value={pickerProviderValue}
          disabled={locked}
          loading={catalogLoading}
          credentials={settings?.provider_credentials}
          onSelect={selectProvider}
        />
      </div>

      {dualAuth && (
        <div className="llm-row">
          <span>认证方式</span>
          <div className="llm-presets" style={{ margin: 0 }} role="radiogroup" aria-label="认证方式">
            <button
              type="button"
              disabled={locked}
              aria-pressed={authMode === 'api-key'}
              onClick={() => edit({ auth_mode: 'api-key' })}
            >
              API Key
            </button>
            <button
              type="button"
              disabled={locked}
              aria-pressed={authMode === 'oauth'}
              onClick={() => edit({ auth_mode: 'oauth' })}
            >
              OAuth 一键登录
            </button>
          </div>
        </div>
      )}

      {showOAuthCard && (
        <div className="llm-oauth-wrap">
          <PiOAuthCard
            providerId={choice.provider}
            meta={providerMeta?.oauth}
            credStatus={credStatus}
            clientId={choice.client_id || ''}
            clientSecret={secrets.clientSecret}
            clearClientSecret={secrets.clearClientSecret}
            envClientConfigured={!!localAuth?.googleAiUltraClientConfigured}
            proxyMode={proxyMode}
            proxyUrl={choice.proxy_url}
            disabled={locked}
            runtimeReady={ready}
            onClientIdChange={v => edit({ client_id: v })}
            onClientSecretChange={v => editSecrets({ clientSecret: v })}
            onClearClientSecretChange={c => editSecrets({ clearClientSecret: c })}
            onRefreshSettings={refreshSettingsOnly}
          />
        </div>
      )}

      <PiProviderAuthFields
        choice={choice}
        providerMeta={providerMeta}
        authMode={authMode}
        credStatus={credStatus}
        hasLegacySecret={hasLegacySecret}
        localAuth={localAuth}
        secrets={secrets}
        locked={locked}
        detecting={detecting}
        onEdit={edit}
        onSecretEdit={editSecrets}
        onDetectAuth={prefill => void runDetectAuth(prefill)}
      />

      <div className="llm-row llm-row-top">
        <span>模型 ID</span>
        <PiModelPicker
          models={providerMeta?.models || []}
          value={choice.model}
          disabled={locked}
          onChange={v => edit({ model: v })}
        />
      </div>

      <div className="llm-row">
        <span>代理设置</span>
        <div className="llm-proxy-row">
          <UiSelect
            ariaLabel="代理模式"
            value={proxyMode}
            disabled={locked}
            onValueChange={v => edit({ proxy_mode: v, proxy_url: v === 'custom' ? (choice.proxy_url || 'http://127.0.0.1:7890') : '' })}
            options={[
              { value: 'auto', label: '自动（环境 / 系统代理）' },
              { value: 'custom', label: '自定义代理' },
              { value: 'off', label: '关闭代理（直连）' },
            ]}
          />
          {proxyMode === 'custom' && (
            <input
              aria-label="代理地址"
              value={choice.proxy_url || ''}
              disabled={locked}
              placeholder="http://127.0.0.1:7890"
              spellCheck={false}
              autoComplete="off"
              onChange={e => edit({ proxy_url: e.target.value })}
            />
          )}
        </div>
      </div>

      <div className="llm-row">
        <span>识图能力</span>
        <UiSelect
          ariaLabel="识图能力覆盖"
          value={visionValue}
          disabled={locked}
          onValueChange={v => edit({ supports_image: v === 'true' ? true : v === 'false' ? false : null })}
          options={[
            { value: 'auto', label: '自动（跟随模型目录）' },
            { value: 'true', label: '支持识图（覆盖）' },
            { value: 'false', label: '仅纯文本（覆盖）' },
          ]}
        />
      </div>

      <div className="llm-actions-row">
        <button type="button" className="btn-primary" aria-label="保存LLM配置" disabled={!canSave} onClick={() => void save()}>
          {saving ? '保存中…' : '保存配置'}
        </button>
        <button type="button" className="btn-secondary" aria-label="检测已保存的连接" disabled={!ready || !settings?.choice || dirty || saving || probing} onClick={() => void probe()}>
          测试连接
        </button>
        {probing && (
          <button type="button" className="btn-ghost" onClick={() => void request({ kind: 'cancel_llm_probe' }).catch(e => setError((e as Error).message))}>
            停止测试
          </button>
        )}
        {dirty && <span className="muted" style={{ fontSize: 12 }}>有未保存的更改</span>}
      </div>

      {connected && !ready && (
        <div style={{ marginTop: 10 }}>
          <InlineAlert tone="warning" role="status" message="本机助理连接组件尚未就绪。" />
        </div>
      )}
      {probing && (
        <p className="muted" role="status" style={{ marginTop: 8 }}>正在检测连接（发送固定短句，最长约 30 秒）…</p>
      )}
      {result && result.result.state === 'connected' && (
        <div role="status" className="llm-probe-result is-ok">
          <div className="llm-probe-head">
            <strong>连接检测通过 · {result.result.latencyMs ?? result.elapsed} ms</strong>
            {result.result.resolvedApi && <span className="llm-badge" data-kind="ctx">{result.result.resolvedApi}</span>}
            {result.result.supportsImage === true && (
              <span className="llm-badge" data-kind="vision"><Eye size={11} aria-hidden="true" />支持识图</span>
            )}
            {result.result.supportsImage === false && <span className="llm-badge" data-kind="ctx">纯文本</span>}
          </div>
          {result.result.replyPreview && (
            <p className="llm-probe-preview">回复预览：{result.result.replyPreview}</p>
          )}
        </div>
      )}
      {result && result.result.state === 'failed' && (
        <div role="status" className={`llm-probe-result ${failureCode === 'client_credentials_required' ? 'is-warn' : 'is-failed'}`}>
          <p style={{ margin: 0 }}>{failureMessage}</p>
          {(failureCode === 'client_credentials_required' || result.result.requiresClientCredentials) && (
            <div className="llm-probe-links">
              <button type="button" className="llm-link-btn" onClick={() => void openSafeExternalUrl(GOOGLE_CLOUD_CREDENTIALS_URL)}>
                Google Cloud Credentials <ExternalLink size={11} aria-hidden="true" />
              </button>
              <button type="button" className="llm-link-btn" onClick={() => void openSafeExternalUrl(GOOGLE_AI_ULTRA_DOCS_URL)}>
                Google AI Ultra 接入文档 <ExternalLink size={11} aria-hidden="true" />
              </button>
            </div>
          )}
        </div>
      )}

      {memoryPermissions && (
        <ModelMemorySettings
          {...memoryPermissions}
          connected={connected}
          scope="builtin"
          expectedModelRevision={settings?.revision}
          disabled={locked || dirty}
          onChanged={onChanged}
        />
      )}
      {error && <div style={{ marginTop: 10 }}><InlineAlert message={error} onDismiss={() => setError('')} /></div>}
    </section>
  );
}
