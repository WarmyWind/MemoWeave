import { ExternalLink, RefreshCw } from 'lucide-react';
import type { LlmChoice, PiLocalAuthInfo, PiProviderEntry, ProviderCredentialStatus } from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { openSafeExternalUrl } from './PiOAuthCard';
import { GOOGLE_AI_STUDIO_KEY_URL } from './piContracts';

type LegacyPreset = { label: string; provider: 'openai_compatible' | 'anthropic_messages'; endpoint: string; route: 'loopback' | 'external_https' };
const LOCAL_PRESETS: LegacyPreset[] = [
  { label: 'Ollama', provider: 'openai_compatible', endpoint: 'http://127.0.0.1:11434/v1', route: 'loopback' },
  { label: 'LM Studio', provider: 'openai_compatible', endpoint: 'http://127.0.0.1:1234/v1', route: 'loopback' },
  { label: 'llama.cpp / vLLM', provider: 'openai_compatible', endpoint: 'http://127.0.0.1:8080/v1', route: 'loopback' },
];
const EXTERNAL_PRESETS: LegacyPreset[] = [
  { label: 'OpenAI', provider: 'openai_compatible', endpoint: 'https://api.openai.com/v1', route: 'external_https' },
  { label: 'DeepSeek', provider: 'openai_compatible', endpoint: 'https://api.deepseek.com/v1', route: 'external_https' },
  { label: '百度千帆', provider: 'openai_compatible', endpoint: 'https://qianfan.baidubce.com/v2', route: 'external_https' },
  { label: '通义千问', provider: 'openai_compatible', endpoint: 'https://dashscope.aliyuncs.com/compatible-mode/v1', route: 'external_https' },
  { label: 'Anthropic', provider: 'anthropic_messages', endpoint: 'https://api.anthropic.com', route: 'external_https' },
];

export interface SecretDraft {
  apiKey: string;
  clearApiKey: boolean;
  clientSecret: string;
  clearClientSecret: boolean;
  awsAccessKeyId: string;
  awsSecretAccessKey: string;
  clearAwsAccess: boolean;
  awsSessionToken: string;
  clearAwsSession: boolean;
  awsBearerToken: string;
  clearAwsBearer: boolean;
}

export const EMPTY_SECRETS: SecretDraft = {
  apiKey: '', clearApiKey: false,
  clientSecret: '', clearClientSecret: false,
  awsAccessKeyId: '', awsSecretAccessKey: '', clearAwsAccess: false,
  awsSessionToken: '', clearAwsSession: false,
  awsBearerToken: '', clearAwsBearer: false,
};

function ApiKeyRow({
  value, clear, hasSaved, disabled, hint, onChange, onClear,
}: {
  value: string; clear: boolean; hasSaved: boolean; disabled: boolean; hint: string;
  onChange: (v: string) => void; onClear: (c: boolean) => void;
}) {
  return (
    <>
      <label className="llm-row">
        <span>API 密钥</span>
        <input
          aria-label="LLM API密钥"
          type="password"
          value={value}
          disabled={disabled || clear}
          placeholder={hasSaved ? '已保存，留空将保留现有密钥' : '输入 API Key'}
          autoComplete="new-password"
          spellCheck={false}
          onChange={e => onChange(e.target.value)}
        />
      </label>
      <p className="llm-field-hint">{hint}</p>
      {hasSaved && (
        <div className="llm-clear-row">
          <span>保存时清除已存储的 API 密钥</span>
          <UiSwitch
            checked={clear}
            disabled={disabled}
            ariaLabel="清除已保存密钥"
            onCheckedChange={next => { onClear(next); if (next) onChange(''); }}
          />
        </div>
      )}
    </>
  );
}

export function PiProviderAuthFields({
  choice,
  providerMeta,
  authMode,
  credStatus,
  hasLegacySecret,
  localAuth,
  secrets,
  locked,
  detecting,
  onEdit,
  onSecretEdit,
  onDetectAuth,
}: {
  choice: LlmChoice;
  providerMeta: PiProviderEntry | null;
  authMode: string;
  credStatus: ProviderCredentialStatus | null;
  hasLegacySecret: boolean;
  localAuth: PiLocalAuthInfo | null;
  secrets: SecretDraft;
  locked: boolean;
  detecting: boolean;
  onEdit: (next: Partial<LlmChoice>) => void;
  onSecretEdit: (next: Partial<SecretDraft>) => void;
  onDetectAuth: (prefillProject?: boolean) => void;
}) {
  const pid = choice.provider;
  if (pid === 'openai_compatible' || pid === 'anthropic_messages') {
    const isLocal = choice.route === 'loopback';
    const presets = isLocal ? LOCAL_PRESETS : EXTERNAL_PRESETS;
    return (
      <>
        <div className="model-connection-options" role="radiogroup" aria-label="选择连接方式">
          {([['local', '连接本机模型服务'], ['external', '连接外部模型服务 (API)']] as const).map(([val, label]) => (
            <label key={val}>
              <input
                className="sr-only"
                type="radio"
                name="model-connection"
                disabled={locked}
                checked={(val === 'local') === isLocal}
                onChange={() => {
                  onEdit({
                    route: val === 'local' ? 'loopback' : 'external_https',
                    endpoint: val === 'local' ? 'http://127.0.0.1:8080/v1' : '',
                  });
                  onSecretEdit({ apiKey: '', clearApiKey: false });
                }}
              />
              {label}
            </label>
          ))}
        </div>
        <div className="llm-presets" role="group" aria-label="常用模型预设">
          <span>常用预设</span>
          {presets.map(p => (
            <button
              key={p.label}
              type="button"
              disabled={locked}
              aria-pressed={choice.provider === p.provider && choice.endpoint === p.endpoint && choice.route === p.route}
              onClick={() => {
                if (p.provider !== choice.provider) onSecretEdit({ apiKey: '' });
                onSecretEdit({ clearApiKey: false });
                onEdit({ provider: p.provider, endpoint: p.endpoint, route: p.route });
              }}
            >
              {p.label}
            </button>
          ))}
        </div>
        <label className="llm-row">
          <span>服务地址</span>
          <input
            aria-label="LLM服务地址"
            value={choice.endpoint}
            disabled={locked}
            placeholder={isLocal ? 'http://127.0.0.1:8080/v1' : 'https://api.openai.com/v1'}
            spellCheck={false}
            autoComplete="off"
            onChange={e => onEdit({ endpoint: e.target.value })}
          />
        </label>
        <p className="llm-field-hint">OpenAI 兼容服务支持自定义路径前缀（如 /v1、/v2、/compatible-mode/v1）。本机服务请使用 127.0.0.1 或 [::1]。</p>
        <ApiKeyRow
          value={secrets.apiKey}
          clear={secrets.clearApiKey}
          hasSaved={hasLegacySecret}
          disabled={locked}
          hint={hasLegacySecret ? '已保存密钥。留空会保留当前站点的凭据。' : isLocal ? '本机服务可按需留空密钥。' : '使用外部服务提供的 API 密钥。'}
          onChange={v => onSecretEdit({ apiKey: v })}
          onClear={c => onSecretEdit({ clearApiKey: c })}
        />
      </>
    );
  }

  if (pid === 'google-vertex') {
    const mode = authMode || 'gcloud';
    return (
      <>
        <label className="llm-row">
          <span>认证方式</span>
          <UiSelect
            ariaLabel="Vertex认证方式"
            value={mode}
            disabled={locked}
            onValueChange={v => onEdit({ auth_mode: v })}
            options={[
              { value: 'gcloud', label: 'gcloud CLI（当前登录账号）' },
              { value: 'adc', label: 'ADC（Application Default Credentials）' },
              { value: 'service-account', label: 'Service Account JSON 文件' },
              { value: 'api-key', label: 'Google Cloud API Key' },
            ]}
          />
        </label>
        <div className="llm-row">
          <span>GCP Project</span>
          <div className="llm-secret-inline">
            <input
              aria-label="GCP Project"
              value={choice.project || ''}
              disabled={locked}
              placeholder={localAuth?.gcloud.project || '输入 Google Cloud 项目 ID'}
              spellCheck={false}
              onChange={e => onEdit({ project: e.target.value })}
            />
            <button
              type="button"
              className="btn-secondary"
              disabled={locked || detecting}
              onClick={() => onDetectAuth(true)}
            >
              <RefreshCw size={13} className={detecting ? 'llm-spin' : undefined} aria-hidden="true" />
              检测本机认证
            </button>
          </div>
        </div>
        <label className="llm-row">
          <span>区域 Location</span>
          <input
            aria-label="Vertex Location"
            value={choice.location ?? 'global'}
            disabled={locked}
            placeholder="global"
            spellCheck={false}
            onChange={e => onEdit({ location: e.target.value })}
          />
        </label>
        {mode === 'service-account' && (
          <label className="llm-row">
            <span>密钥文件路径</span>
            <input
              aria-label="Service Account Path"
              value={choice.service_account_path || ''}
              disabled={locked}
              placeholder="C:\path\to\service-account.json"
              spellCheck={false}
              onChange={e => onEdit({ service_account_path: e.target.value })}
            />
          </label>
        )}
        {mode === 'api-key' && (
          <ApiKeyRow
            value={secrets.apiKey}
            clear={secrets.clearApiKey}
            hasSaved={!!credStatus?.has_api_key}
            disabled={locked}
            hint={localAuth?.envVars?.GOOGLE_CLOUD_API_KEY ? '检测到环境变量 GOOGLE_CLOUD_API_KEY；也可在此单独加密保存。' : '输入 Google Cloud Vertex API Key。'}
            onChange={v => onSecretEdit({ apiKey: v })}
            onClear={c => onSecretEdit({ clearApiKey: c })}
          />
        )}
        <p className="llm-field-hint">
          {mode === 'gcloud'
            ? (localAuth?.gcloud.installed ? `将通过 gcloud CLI 获取短期令牌（当前账号：${localAuth.gcloud.account || '未登录'}）。` : '未检测到 gcloud CLI，请先安装并执行 gcloud auth login。')
            : mode === 'adc'
            ? (localAuth?.adc.exists ? '已检测到本机 ADC 凭据文件。' : '未检测到 ADC 文件，可运行 gcloud auth application-default login。')
            : '推荐使用 global 区域以访问最新 Gemini 4 系列模型。'}
        </p>
      </>
    );
  }

  if (pid === 'amazon-bedrock') {
    const mode = authMode || 'default';
    return (
      <>
        <label className="llm-row">
          <span>认证方式</span>
          <UiSelect
            ariaLabel="Bedrock认证方式"
            value={mode}
            disabled={locked}
            onValueChange={v => onEdit({ auth_mode: v })}
            options={[
              { value: 'default', label: '默认凭据链 (AWS SDK Default)' },
              { value: 'profile', label: 'AWS Profile (~/.aws)' },
              { value: 'access-key', label: 'Access Key ID / Secret' },
              { value: 'bearer', label: 'Bearer Token' },
            ]}
          />
        </label>
        <label className="llm-row">
          <span>AWS Region</span>
          <input
            aria-label="AWS Region"
            value={choice.aws_region || ''}
            disabled={locked}
            placeholder="us-east-1"
            spellCheck={false}
            onChange={e => onEdit({ aws_region: e.target.value })}
          />
        </label>
        {mode === 'profile' && (
          <label className="llm-row">
            <span>AWS Profile</span>
            <input
              aria-label="AWS Profile"
              value={choice.aws_profile || ''}
              disabled={locked}
              placeholder="default"
              spellCheck={false}
              onChange={e => onEdit({ aws_profile: e.target.value })}
            />
          </label>
        )}
        {mode === 'access-key' && (
          <>
            <label className="llm-row">
              <span>Access Key ID</span>
              <input
                type="password"
                value={secrets.awsAccessKeyId}
                disabled={locked || secrets.clearAwsAccess}
                placeholder={credStatus?.has_aws_access_key ? '已保存，留空保留' : 'AKIA...'}
                autoComplete="new-password"
                spellCheck={false}
                onChange={e => onSecretEdit({ awsAccessKeyId: e.target.value })}
              />
            </label>
            <label className="llm-row">
              <span>Secret Key</span>
              <input
                type="password"
                value={secrets.awsSecretAccessKey}
                disabled={locked || secrets.clearAwsAccess}
                placeholder={credStatus?.has_aws_access_key ? '已保存，留空保留' : '输入 AWS Secret Access Key'}
                autoComplete="new-password"
                spellCheck={false}
                onChange={e => onSecretEdit({ awsSecretAccessKey: e.target.value })}
              />
            </label>
            <label className="llm-row">
              <span>Session Token</span>
              <input
                type="password"
                value={secrets.awsSessionToken}
                disabled={locked || secrets.clearAwsSession}
                placeholder={credStatus?.has_aws_session_token ? '已保存（可选）' : '可选，临时 STS Token'}
                autoComplete="new-password"
                spellCheck={false}
                onChange={e => onSecretEdit({ awsSessionToken: e.target.value })}
              />
            </label>
          </>
        )}
        {mode === 'bearer' && (
          <label className="llm-row">
            <span>Bearer Token</span>
            <input
              type="password"
              value={secrets.awsBearerToken}
              disabled={locked || secrets.clearAwsBearer}
              placeholder={credStatus?.has_aws_bearer_token ? '已保存，留空保留' : 'AWS_BEARER_TOKEN_BEDROCK'}
              autoComplete="new-password"
              spellCheck={false}
              onChange={e => onSecretEdit({ awsBearerToken: e.target.value })}
            />
          </label>
        )}
      </>
    );
  }

  // Generic official API-key provider (also used when dual-auth provider selects api-key)
  if (authMode === 'oauth') return null;
  const envDetected = (providerMeta?.envVars || []).filter(v => localAuth?.envVars?.[v]);
  return (
    <>
      <ApiKeyRow
        value={secrets.apiKey}
        clear={secrets.clearApiKey}
        hasSaved={!!credStatus?.has_api_key}
        disabled={locked}
        hint={
          envDetected.length > 0
            ? `检测到环境变量 ${envDetected.join('、')}；也可在此单独加密保存覆盖。`
            : credStatus?.has_api_key
            ? '已保存密钥。切换提供方不会清除其他提供方的凭据。'
            : `请填写 ${providerMeta?.name || pid} 提供的 API 密钥${providerMeta?.envVars?.length ? `（或设置 ${providerMeta.envVars[0]}）` : ''}。`
        }
        onChange={v => onSecretEdit({ apiKey: v })}
        onClear={c => onSecretEdit({ clearApiKey: c })}
      />
      {pid === 'google' && (
        <p className="llm-field-hint">
          <button type="button" className="llm-link-btn" onClick={() => void openSafeExternalUrl(GOOGLE_AI_STUDIO_KEY_URL)}>
            前往 Google AI Studio 获取 Gemini API Key <ExternalLink size={11} aria-hidden="true" />
          </button>
        </p>
      )}
      <label className="llm-row">
        <span>自定义 Base URL</span>
        <input
          aria-label="可选自定义地址"
          value={choice.base_url || ''}
          disabled={locked}
          placeholder={providerMeta?.baseUrl || '留空使用官方默认地址'}
          spellCheck={false}
          autoComplete="off"
          onChange={e => {
            const val = e.target.value;
            const isLocal = /^http:\/\/(127\.0\.0\.1|\[::1\]|localhost)(:|\/|$)/.test(val.trim());
            onEdit({ base_url: val, route: isLocal ? 'loopback' : 'external_https' });
          }}
        />
      </label>
    </>
  );
}
