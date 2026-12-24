export type LlmProviderId = 'openai_compatible' | 'anthropic_messages' | (string & {});

export interface ProviderCredentialStatus {
  has_api_key: boolean;
  has_client_secret: boolean;
  has_oauth_credentials: boolean;
  oauth_expires_at?: number | null;
  oauth_account_label?: string | null;
  has_aws_access_key: boolean;
  has_aws_session_token: boolean;
  has_aws_bearer_token: boolean;
  client_id?: string | null;
}

export interface SecretChange {
  kind: 'keep' | 'clear' | 'replace';
  secret?: string;
}

export interface ProviderSecretChanges {
  api_key?: SecretChange | null;
  client_secret?: SecretChange | null;
  aws_access_key_id?: SecretChange | null;
  aws_secret_access_key?: SecretChange | null;
  aws_session_token?: SecretChange | null;
  aws_bearer_token?: SecretChange | null;
}

export interface PiModelEntry {
  id: string;
  name: string;
  api: string;
  reasoning?: boolean;
  input?: string[];
  supportsImage?: boolean;
  contextWindow?: number;
  maxTokens?: number;
  baseUrl?: string;
}

export interface PiProviderOAuthMeta {
  flowId?: string;
  id?: string;
  providerId?: string;
  name: string;
  isSubscription?: boolean;
  loginLabel?: string;
  signedInLabel?: string;
  requiresClientCredentials?: boolean;
  clientCredentialEnvVar?: string;
  reason?: string;
}

export interface PiProviderEntry {
  id: string;
  name: string;
  official: boolean;
  api?: string;
  apis?: string[];
  baseUrl?: string;
  authMethods?: string[];
  envVars?: string[];
  oauth?: PiProviderOAuthMeta | null;
  requiresClientCredentials?: boolean;
  requiresClientCredentialsReason?: string;
  models: PiModelEntry[];
}

export interface PiProviderCatalog {
  schema_version: number;
  pi_version: string;
  generatedAt?: number | null;
  oauthProviders: PiProviderOAuthMeta[];
  providers: PiProviderEntry[];
}

export interface PiLocalAuthInfo {
  schema_version: number;
  pi_version: string;
  gcloud: {
    installed: boolean;
    path: string | null;
    account: string | null;
    project: string | null;
    hasCredentialsDb: boolean;
  };
  adc: {
    exists: boolean;
    path: string | null;
    windowsExists: boolean;
    posixExists: boolean;
  };
  googleApplicationCredentials: { set: boolean; exists: boolean };
  googleAiUltraClientConfigured: boolean;
  piCliAuth: {
    exists: boolean;
    path: string | null;
    providers: string[];
    details: { id: string; type: string }[];
  };
  envVars: Record<string, boolean>;
}

export interface PiCliAuthImportResult {
  imported_providers: string[];
  skipped: string[];
  exists: boolean;
  error?: string | null;
}

export interface PiOauthStartOptions {
  client_id?: string | null;
  client_secret?: string | null;
  proxy_mode?: string | null;
  proxy_url?: string | null;
  gateway?: string | null;
  base_url?: string | null;
  method?: string | null;
  domain?: string | null;
}

export type PiOauthState =
  | 'idle'
  | 'starting'
  | 'awaiting_user'
  | 'awaiting_input'
  | 'exchanging'
  | 'succeeded'
  | 'failed'
  | 'cancelled'
  | 'client_credentials_required';

export interface PiOauthStatus {
  status: PiOauthState;
  session_id?: string | null;
  provider?: string | null;
  auth_url?: string | null;
  auth_instructions?: string | null;
  device_code?: {
    user_code: string;
    verification_uri: string;
    expires_in?: number | null;
    interval?: number | null;
  } | null;
  info_notices?: { message: string; links?: { label: string; url: string }[] }[];
  progress_message?: string | null;
  prompt?: {
    kind: string;
    message: string;
    placeholder?: string | null;
    options?: { id: string; label: string; description?: string | null }[];
  } | null;
  error_code?: string | null;
  error?: string | null;
}

export const GOOGLE_CLOUD_CREDENTIALS_URL = 'https://console.cloud.google.com/apis/credentials';
export const GOOGLE_AI_ULTRA_DOCS_URL = 'https://aistudio.google.com/docs/google-ai-plan-in-other-apps';
export const GOOGLE_AI_STUDIO_KEY_URL = 'https://aistudio.google.com/apikey';

export const RECOMMENDED_IDS = [
  'google-ai-ultra',
  'google-vertex',
  'google',
  'anthropic',
  'openai',
  'openai-codex',
  'deepseek',
  'openrouter',
  'github-copilot',
];

const GOOGLE_IDS = new Set(['google-ai-ultra', 'google-vertex', 'google']);
const ANTHROPIC_IDS = new Set(['anthropic']);
const OPENAI_IDS = new Set(['openai', 'openai-codex', 'openai-chatgpt']);
const CN_IDS = new Set([
  'deepseek', 'kimi-coding', 'moonshotai', 'moonshotai-cn',
  'minimax', 'minimax-cn', 'zai', 'zai-coding-cn', 'ant-ling', 'qianfan',
  'qwen-token-plan', 'qwen-token-plan-cn',
  'qwen-token-plan-individual', 'qwen-token-plan-individual-cn',
  'xiaomi', 'xiaomi-token-plan-ams', 'xiaomi-token-plan-cn', 'xiaomi-token-plan-sgp',
]);
const CLOUD_IDS = new Set([
  'amazon-bedrock', 'azure', 'cloudflare-ai-gateway', 'cloudflare-workers-ai',
  'vercel-ai-gateway', 'openrouter', 'github-copilot', 'huggingface',
  'together', 'fireworks', 'groq', 'cerebras', 'baseten', 'nvidia',
  'mistral', 'meta', 'xai', 'radius', 'opencode', 'opencode-go', 'typesafe',
]);

export function isLegacyProvider(id: string): boolean {
  return id === 'openai_compatible' || id === 'anthropic_messages';
}

export function canonicalProviderId(id: string): string {
  return id === 'openai-chatgpt' ? 'openai' : id;
}

export function providerAuthBadges(p: PiProviderEntry): string[] {
  const methods = p.authMethods || [];
  const badges: string[] = [];
  if (p.oauth || methods.includes('oauth')) badges.push('OAuth');
  if (methods.includes('api-key')) badges.push('API Key');
  if (
    methods.some(m =>
      m === 'gcloud' || m === 'adc' || m === 'service-account' ||
      m === 'default' || m === 'profile' || m === 'access-key' || m === 'bearer'
    )
  ) {
    badges.push('Cloud');
  }
  if (!p.official && badges.length === 0) badges.push('自定义');
  return badges;
}

export interface ProviderGroup {
  key: string;
  label: string;
  items: PiProviderEntry[];
}

export function groupProviders(providers: PiProviderEntry[], query: string): ProviderGroup[] {
  const q = query.trim().toLowerCase();
  const matches = (p: PiProviderEntry) =>
    !q || p.id.toLowerCase().includes(q) || p.name.toLowerCase().includes(q);
  const filtered = providers.filter(matches);
  const byId = new Map(filtered.map(p => [p.id, p]));
  const groups: ProviderGroup[] = [];
  if (!q) {
    const rec = RECOMMENDED_IDS.map(id => byId.get(id)).filter((x): x is PiProviderEntry => !!x);
    if (rec.length) groups.push({ key: 'rec', label: '常用推荐', items: rec });
  }
  const custom = filtered.filter(p => !p.official);
  const google = filtered.filter(p => p.official && GOOGLE_IDS.has(p.id));
  const anthropic = filtered.filter(p => p.official && ANTHROPIC_IDS.has(p.id));
  const openai = filtered.filter(p => p.official && OPENAI_IDS.has(p.id));
  const cn = filtered.filter(p => p.official && CN_IDS.has(p.id));
  const cloud = filtered.filter(p => p.official && CLOUD_IDS.has(p.id));
  const other = filtered.filter(
    p => p.official && !GOOGLE_IDS.has(p.id) && !ANTHROPIC_IDS.has(p.id) &&
      !OPENAI_IDS.has(p.id) && !CN_IDS.has(p.id) && !CLOUD_IDS.has(p.id)
  );
  if (google.length) groups.push({ key: 'google', label: 'Google', items: google });
  if (anthropic.length) groups.push({ key: 'anthropic', label: 'Anthropic', items: anthropic });
  if (openai.length) groups.push({ key: 'openai', label: 'OpenAI', items: openai });
  if (cn.length) groups.push({ key: 'cn', label: '国产模型', items: cn });
  if (cloud.length || other.length) {
    groups.push({ key: 'cloud', label: '云平台与聚合', items: [...cloud, ...other] });
  }
  if (custom.length) groups.push({ key: 'custom', label: '自定义与本机', items: custom });
  return groups;
}

export function formatContextWindow(tokens?: number): string {
  if (!tokens || tokens <= 0) return '';
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    return `${Number.isInteger(m) ? m : m.toFixed(1)}M`;
  }
  return `${Math.round(tokens / 1000)}K`;
}

export const QIANFAN_NEUTRAL_PROVIDER: PiProviderEntry = {
  id: 'qianfan',
  name: '百度千帆',
  official: true,
  baseUrl: 'https://qianfan.baidubce.com/v2',
  authMethods: ['api-key'],
  models: [
    { id: 'ernie-4.5-turbo-128k', name: 'ERNIE 4.5 Turbo', api: 'openai-completions' },
    { id: 'deepseek-v3', name: 'DeepSeek V3', api: 'openai-completions' },
  ],
};

export function mergeNeutralProviders(catalogProviders: PiProviderEntry[]): PiProviderEntry[] {
  const hasQianfan = catalogProviders.some(p => p.id === 'qianfan' || p.id.includes('qianfan'));
  if (hasQianfan) return catalogProviders;
  return [...catalogProviders, QIANFAN_NEUTRAL_PROVIDER];
}

export const FALLBACK_PROVIDERS: PiProviderEntry[] = [
  { id: 'openai_compatible', name: 'OpenAI 兼容服务（自定义 / 本机）', official: false, authMethods: ['api-key', 'none'], models: [] },
  { id: 'anthropic_messages', name: 'Anthropic Messages（自定义）', official: false, authMethods: ['api-key', 'none'], models: [] },
  QIANFAN_NEUTRAL_PROVIDER,
];
