// Dynamic provider/model catalog from @earendil-works/pi-ai@1.10.0 & local auth detection.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  builtinProviders,
  getBuiltinModelDataGeneratedAt,
  googleAiUltraProvider,
} from '@earendil-works/pi-ai/providers/all';

export const PI_VERSION = '1.10.0';
export const GOOGLE_AI_ULTRA_CLIENT_REASON =
  'Google AI Ultra 需要经 Google 审核批准的桌面端 OAuth 客户端凭据（clientId 与 clientSecret），暂不支持直接一键登录。请改用其他模型或配置已批准的客户端凭据。';

export const LEGACY_PROVIDERS = new Set(['openai_compatible', 'anthropic_messages']);
export const OFFICIAL_OAUTH_FLOW_IDS = [
  'anthropic',
  'openai-codex',
  'openai-chatgpt',
  'github-copilot',
  'google-ai-ultra',
  'openrouter',
  'kimi-coding',
  'meta',
  'xai',
  'radius',
];

const WINDOWS_DEFAULT_GCLOUD =
  'C:\\Users\\Administrator\\AppData\\Local\\Google\\Cloud SDK\\google-cloud-sdk\\bin\\gcloud.cmd';

export const PROVIDER_ENV_VARS = {
  'amazon-bedrock': ['AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY', 'AWS_SESSION_TOKEN', 'AWS_PROFILE', 'AWS_REGION', 'AWS_BEARER_TOKEN_BEDROCK'],
  'ant-ling': ['ANT_LING_API_KEY'],
  anthropic: ['ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_OAUTH_TOKEN'],
  azure: ['AZURE_OPENAI_API_KEY', 'AZURE_OPENAI_RESOURCE_NAME', 'AZURE_OPENAI_BASE_URL'],
  baseten: ['BASETEN_API_KEY'],
  cerebras: ['CEREBRAS_API_KEY'],
  'cloudflare-ai-gateway': ['CLOUDFLARE_API_KEY', 'CLOUDFLARE_ACCOUNT_ID', 'CLOUDFLARE_GATEWAY_ID'],
  'cloudflare-workers-ai': ['CLOUDFLARE_API_KEY', 'CLOUDFLARE_ACCOUNT_ID'],
  deepseek: ['DEEPSEEK_API_KEY'],
  fireworks: ['FIREWORKS_API_KEY'],
  'github-copilot': ['COPILOT_GITHUB_TOKEN'],
  google: ['GEMINI_API_KEY'],
  'google-ai-ultra': ['PI_GOOGLE_AI_ULTRA_CLIENT'],
  'google-vertex': ['GOOGLE_CLOUD_API_KEY', 'GOOGLE_APPLICATION_CREDENTIALS', 'GOOGLE_CLOUD_PROJECT', 'GOOGLE_CLOUD_LOCATION'],
  groq: ['GROQ_API_KEY'],
  huggingface: ['HF_TOKEN'],
  'kimi-coding': ['KIMI_API_KEY'],
  meta: ['META_API_KEY'],
  minimax: ['MINIMAX_API_KEY'],
  'minimax-cn': ['MINIMAX_CN_API_KEY'],
  mistral: ['MISTRAL_API_KEY'],
  moonshotai: ['MOONSHOT_API_KEY'],
  'moonshotai-cn': ['MOONSHOT_API_KEY'],
  nvidia: ['NVIDIA_API_KEY'],
  openai: ['OPENAI_API_KEY'],
  'openai-codex': [],
  opencode: ['OPENCODE_API_KEY'],
  'opencode-go': ['OPENCODE_API_KEY'],
  openrouter: ['OPENROUTER_API_KEY'],
  'qwen-token-plan': ['QWEN_TOKEN_PLAN_TEAM_API_KEY', 'QWEN_TOKEN_PLAN_API_KEY'],
  'qwen-token-plan-cn': ['QWEN_TOKEN_PLAN_TEAM_CN_API_KEY', 'QWEN_TOKEN_PLAN_CN_API_KEY'],
  'qwen-token-plan-individual': ['QWEN_TOKEN_PLAN_INDIVIDUAL_API_KEY', 'QWEN_TOKEN_PLAN_API_KEY'],
  'qwen-token-plan-individual-cn': ['QWEN_TOKEN_PLAN_INDIVIDUAL_CN_API_KEY', 'QWEN_TOKEN_PLAN_CN_API_KEY'],
  radius: ['RADIUS_API_KEY'],
  together: ['TOGETHER_API_KEY'],
  typesafe: ['TYPESAFE_API_KEY'],
  'vercel-ai-gateway': ['AI_GATEWAY_API_KEY'],
  xai: ['XAI_API_KEY'],
  xiaomi: ['XIAOMI_API_KEY'],
  'xiaomi-token-plan-ams': ['XIAOMI_TOKEN_PLAN_AMS_API_KEY'],
  'xiaomi-token-plan-cn': ['XIAOMI_TOKEN_PLAN_CN_API_KEY'],
  'xiaomi-token-plan-sgp': ['XIAOMI_TOKEN_PLAN_SGP_API_KEY'],
  zai: ['ZAI_API_KEY'],
  'zai-coding-cn': ['ZAI_CODING_CN_API_KEY'],
};

export function normalizeModelId(id) {
  if (typeof id !== 'string') return '';
  const trimmed = id.trim();
  return trimmed.startsWith('chat:') ? trimmed.slice(5) : trimmed;
}

export function normalizeProviderId(id) {
  if (typeof id !== 'string') return '';
  const trimmed = id.trim();
  if (trimmed === 'openai-chatgpt') return 'openai';
  return trimmed;
}

export function parseGoogleAiUltraClient(config = {}, env = process.env) {
  const oauth = config.oauth ?? config.oauthCredentials ?? config.oauth_credentials;
  const directId = config.clientId ?? config.client_id ?? config.oauthClient?.clientId ?? oauth?.clientId;
  const directSecret = config.clientSecret ?? config.client_secret ?? config.oauthClient?.clientSecret ?? oauth?.clientSecret;
  if (typeof directId === 'string' && directId.trim() && typeof directSecret === 'string' && directSecret.trim()) {
    return { clientId: directId.trim(), clientSecret: directSecret.trim() };
  }
  const raw = env?.PI_GOOGLE_AI_ULTRA_CLIENT;
  if (typeof raw !== 'string' || !raw.trim()) return null;
  const trimmed = raw.trim();
  if (trimmed.startsWith('{')) {
    try {
      const parsed = JSON.parse(trimmed);
      const id = parsed?.clientId ?? parsed?.client_id;
      const secret = parsed?.clientSecret ?? parsed?.client_secret;
      if (typeof id === 'string' && id.trim() && typeof secret === 'string' && secret.trim()) {
        return { clientId: id.trim(), clientSecret: secret.trim() };
      }
    } catch {
      return null;
    }
    return null;
  }
  const colon = trimmed.indexOf(':');
  if (colon > 0 && colon < trimmed.length - 1) {
    const id = trimmed.slice(0, colon).trim();
    const secret = trimmed.slice(colon + 1).trim();
    if (id && secret) return { clientId: id, clientSecret: secret };
  }
  return null;
}

let cachedCatalog = null;
let cachedProviderMap = null;

function authMethodsFor(provider) {
  if (provider.id === 'google-vertex') return ['gcloud', 'adc', 'service-account', 'api-key'];
  if (provider.id === 'amazon-bedrock') return ['default', 'profile', 'access-key', 'bearer'];
  const methods = [];
  if (provider.auth?.apiKey) methods.push('api-key');
  if (provider.auth?.oauth) methods.push('oauth');
  return methods;
}

function oauthFlowIdFor(providerId) {
  if (providerId === 'openai') return 'openai-chatgpt';
  return providerId;
}

function toCatalogModel(m) {
  const input = Array.isArray(m.input) && m.input.length ? [...m.input] : ['text'];
  return {
    id: normalizeModelId(m.id),
    name: m.name || normalizeModelId(m.id),
    api: m.api,
    reasoning: Boolean(m.reasoning),
    input,
    supportsImage: input.includes('image'),
    contextWindow: Number(m.contextWindow || 0),
    maxTokens: Number(m.maxTokens || 0),
    baseUrl: m.baseUrl || '',
    ...(m.thinkingLevelMap ? { thinkingLevelMap: { ...m.thinkingLevelMap } } : {}),
  };
}

function loadExtraDataFiles() {
  const map = new Map();
  try {
    const dataDir = fileURLToPath(
      new URL('./node_modules/@earendil-works/pi-ai/dist/providers/data/', import.meta.url),
    );
    for (const file of readdirSync(dataDir)) {
      if (!file.endsWith('.json') || file.startsWith('.')) continue;
      const id = file.slice(0, -5);
      const raw = JSON.parse(readFileSync(path.join(dataDir, file), 'utf8'));
      const models = [];
      for (const [api, entries] of Object.entries(raw || {})) {
        if (!entries || typeof entries !== 'object') continue;
        for (const [key, item] of Object.entries(entries)) {
          if (!item || typeof item !== 'object') continue;
          if (item.type && item.type !== 'chat') continue;
          if (!item.type && (key.startsWith('image:') || key.startsWith('classifier:'))) continue;
          models.push(toCatalogModel({ ...item, api: item.api || api, id: item.id || key }));
        }
      }
      map.set(id, models);
    }
  } catch { /* fallback to builtinProviders only */ }
  return map;
}

export function getOfficialProviderMap() {
  if (cachedProviderMap) return cachedProviderMap;
  const map = new Map();
  for (const p of builtinProviders()) map.set(p.id, p);
  map.set('google-ai-ultra', googleAiUltraProvider({ clientId: '', clientSecret: '' }));
  cachedProviderMap = map;
  return map;
}

export function isOfficialProvider(id) {
  return getOfficialProviderMap().has(normalizeProviderId(id));
}

export function listProviders() {
  if (cachedCatalog) return cachedCatalog;
  const instances = getOfficialProviderMap();
  const dataFiles = loadExtraDataFiles();
  const providers = [];
  const oauthProviders = [];

  for (const p of instances.values()) {
    const chatModels = (p.getModels?.() || []).map(toCatalogModel);
    const models = chatModels.length ? chatModels : (dataFiles.get(p.id) || []);
    const apis = [...new Set(models.map(m => m.api).filter(Boolean))];
    const defaultBaseUrl = p.baseUrl || models.find(m => m.baseUrl)?.baseUrl || '';
    const hasOAuth = Boolean(p.auth?.oauth);
    const requiresClientCredentials = p.id === 'google-ai-ultra';
    const entry = {
      id: p.id,
      name: p.name || p.id,
      official: true,
      api: apis[0] || '',
      apis,
      baseUrl: defaultBaseUrl,
      authMethods: authMethodsFor(p),
      envVars: PROVIDER_ENV_VARS[p.id] ? [...PROVIDER_ENV_VARS[p.id]] : [],
      ...(hasOAuth ? {
        oauth: {
          flowId: oauthFlowIdFor(p.id),
          name: p.auth.oauth.name,
          isSubscription: Boolean(p.auth.oauth.isSubscription),
          ...(p.auth.oauth.loginLabel ? { loginLabel: p.auth.oauth.loginLabel } : {}),
          ...(p.auth.oauth.signedInLabel ? { signedInLabel: p.auth.oauth.signedInLabel } : {}),
          ...(requiresClientCredentials ? {
            requiresClientCredentials: true,
            clientCredentialEnvVar: 'PI_GOOGLE_AI_ULTRA_CLIENT',
            reason: GOOGLE_AI_ULTRA_CLIENT_REASON,
          } : {}),
        },
      } : {}),
      ...(requiresClientCredentials ? {
        requiresClientCredentials: true,
        requiresClientCredentialsReason: GOOGLE_AI_ULTRA_CLIENT_REASON,
      } : {}),
      models,
    };
    providers.push(entry);
    if (hasOAuth) {
      oauthProviders.push({
        id: oauthFlowIdFor(p.id),
        providerId: p.id,
        name: p.auth.oauth.name,
        isSubscription: Boolean(p.auth.oauth.isSubscription),
        requiresClientCredentials,
        ...(requiresClientCredentials ? { clientCredentialEnvVar: 'PI_GOOGLE_AI_ULTRA_CLIENT', reason: GOOGLE_AI_ULTRA_CLIENT_REASON } : {}),
      });
    }
  }

  providers.push(
    {
      id: 'openai_compatible',
      name: 'OpenAI-Compatible (Custom)',
      official: false,
      api: 'openai-completions',
      apis: ['openai-completions'],
      baseUrl: '',
      authMethods: ['api-key', 'none'],
      envVars: [],
      models: [],
    },
    {
      id: 'anthropic_messages',
      name: 'Anthropic Messages (Custom)',
      official: false,
      api: 'anthropic-messages',
      apis: ['anthropic-messages'],
      baseUrl: '',
      authMethods: ['api-key', 'none'],
      envVars: [],
      models: [],
    },
  );

  cachedCatalog = {
    schema_version: 1,
    pi_version: PI_VERSION,
    generatedAt: getBuiltinModelDataGeneratedAt() ?? null,
    oauthProviders,
    providers,
  };
  return cachedCatalog;
}

export function findCatalogProvider(providerId) {
  const canonical = normalizeProviderId(providerId);
  return listProviders().providers.find(p => p.id === canonical || p.id === providerId) || null;
}

export function findCatalogModel(providerId, modelId) {
  const provider = findCatalogProvider(providerId);
  if (!provider) return null;
  const normalized = normalizeModelId(modelId);
  return provider.models.find(m => m.id === normalized) || null;
}

export function resolveHomeDir(env = process.env) {
  return env.USERPROFILE || env.HOME || os.homedir();
}

export function findGcloudBinary(env = process.env) {
  const names = process.platform === 'win32' ? ['gcloud.cmd', 'gcloud.exe', 'gcloud'] : ['gcloud'];
  const pathVal = env.PATH || env.Path || '';
  for (const dir of pathVal.split(path.delimiter)) {
    const trimmed = dir.trim();
    if (!trimmed) continue;
    for (const name of names) {
      const candidate = path.join(trimmed, name);
      try { if (existsSync(candidate)) return candidate; } catch { /* ignore */ }
    }
  }
  if (process.platform === 'win32') {
    const fallbacks = [];
    if (env.LOCALAPPDATA) {
      fallbacks.push(path.join(env.LOCALAPPDATA, 'Google', 'Cloud SDK', 'google-cloud-sdk', 'bin', 'gcloud.cmd'));
    }
    fallbacks.push(WINDOWS_DEFAULT_GCLOUD);
    for (const candidate of fallbacks) {
      try { if (existsSync(candidate)) return candidate; } catch { /* ignore */ }
    }
  }
  return null;
}

export function getAdcCandidatePaths(env = process.env) {
  const home = resolveHomeDir(env);
  const appData = env.APPDATA || (home ? path.join(home, 'AppData', 'Roaming') : '');
  const windowsPath = appData ? path.join(appData, 'gcloud', 'application_default_credentials.json') : null;
  const posixPath = home ? path.join(home, '.config', 'gcloud', 'application_default_credentials.json') : null;
  return { windowsPath, posixPath };
}

export function findAdcPath(env = process.env) {
  if (env.GOOGLE_APPLICATION_CREDENTIALS && existsSync(env.GOOGLE_APPLICATION_CREDENTIALS)) {
    return env.GOOGLE_APPLICATION_CREDENTIALS;
  }
  const { windowsPath, posixPath } = getAdcCandidatePaths(env);
  const ordered = process.platform === 'win32' ? [windowsPath, posixPath] : [posixPath, windowsPath];
  for (const p of ordered) {
    if (p && existsSync(p)) return p;
  }
  return null;
}

function readGcloudCoreConfig(env = process.env, gcloudPath = null) {
  const dirs = [];
  if (env.CLOUDSDK_CONFIG) dirs.push(env.CLOUDSDK_CONFIG);
  const home = resolveHomeDir(env);
  const appData = env.APPDATA || (home ? path.join(home, 'AppData', 'Roaming') : '');
  if (appData) dirs.push(path.join(appData, 'gcloud'));
  if (home) dirs.push(path.join(home, '.config', 'gcloud'));
  let account = null;
  let project = null;
  let hasCredentialsDb = false;
  for (const dir of dirs) {
    try {
      if (existsSync(path.join(dir, 'credentials.db'))) hasCredentialsDb = true;
      const activeFile = path.join(dir, 'active_config');
      const name = existsSync(activeFile) ? readFileSync(activeFile, 'utf8').trim() || 'default' : 'default';
      const cfgFile = path.join(dir, 'configurations', `config_${name}`);
      if (!existsSync(cfgFile)) continue;
      let inCore = false;
      for (const line of readFileSync(cfgFile, 'utf8').split(/\r?\n/)) {
        const t = line.trim();
        if (!t || t.startsWith('#') || t.startsWith(';')) continue;
        if (t.startsWith('[') && t.endsWith(']')) { inCore = t.slice(1, -1).trim() === 'core'; continue; }
        if (!inCore) continue;
        const eq = t.indexOf('=');
        if (eq <= 0) continue;
        const k = t.slice(0, eq).trim();
        const v = t.slice(eq + 1).trim();
        if (k === 'account' && v && !account) account = v;
        if (k === 'project' && v && !project) project = v;
      }
    } catch { /* ignore */ }
  }
  if ((!account || !project) && gcloudPath && !/[&|<>^%]/.test(gcloudPath)) {
    const query = (prop) => {
      try {
        const out = process.platform === 'win32'
          ? execFileSync('cmd.exe', ['/d', '/s', '/c', `""${gcloudPath}" config get-value ${prop}"`], { encoding: 'utf8', timeout: 3000, windowsHide: true, windowsVerbatimArguments: true, stdio: ['ignore', 'pipe', 'ignore'] })
          : execFileSync(gcloudPath, ['config', 'get-value', prop], { encoding: 'utf8', timeout: 3000, windowsHide: true, stdio: ['ignore', 'pipe', 'ignore'] });
        const val = out.trim();
        return val && val !== '(unset)' ? val : null;
      } catch { return null; }
    };
    if (!account) account = query('account');
    if (!project) project = query('project');
  }
  return { account, project, hasCredentialsDb };
}

export function getPiCliAuthPath(env = process.env) {
  const home = resolveHomeDir(env);
  return home ? path.join(home, '.pi', 'agent', 'auth.json') : null;
}

const DETECTED_ENV_KEYS = [...new Set([
  'GEMINI_API_KEY', 'GOOGLE_CLOUD_API_KEY', 'GOOGLE_APPLICATION_CREDENTIALS',
  'GOOGLE_CLOUD_PROJECT', 'GOOGLE_CLOUD_LOCATION', 'ANTHROPIC_API_KEY',
  'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_OAUTH_TOKEN', 'OPENAI_API_KEY',
  'AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY', 'AWS_PROFILE', 'AWS_REGION',
  'AWS_BEARER_TOKEN_BEDROCK', 'PI_GOOGLE_AI_ULTRA_CLIENT',
  ...Object.values(PROVIDER_ENV_VARS).flat(),
])].sort();

export function detectLocalAuth(options = {}) {
  const env = options.env ?? process.env;
  const gcloudPath = options.gcloudPath !== undefined ? options.gcloudPath : findGcloudBinary(env);
  const gcloudCfg = gcloudPath || env.APPDATA || env.HOME || env.USERPROFILE || env.CLOUDSDK_CONFIG
    ? readGcloudCoreConfig(env, gcloudPath)
    : { account: null, project: null, hasCredentialsDb: false };
  const { windowsPath, posixPath } = getAdcCandidatePaths(env);
  const winAdcExists = Boolean(windowsPath && existsSync(windowsPath));
  const posixAdcExists = Boolean(posixPath && existsSync(posixPath));
  const gacVal = env.GOOGLE_APPLICATION_CREDENTIALS || '';
  const piAuthPath = options.piAuthPath ?? getPiCliAuthPath(env);
  let piAuthExists = false;
  const piAuthProviders = [];
  if (piAuthPath && existsSync(piAuthPath)) {
    piAuthExists = true;
    try {
      const parsed = JSON.parse(readFileSync(piAuthPath, 'utf8'));
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        for (const [id, entry] of Object.entries(parsed)) {
          if (entry && typeof entry === 'object' && (entry.type === 'oauth' || entry.type === 'api_key')) {
            piAuthProviders.push({ id, type: entry.type });
          }
        }
      }
    } catch { /* unreadable auth.json */ }
  }
  const envVars = {};
  for (const key of DETECTED_ENV_KEYS) envVars[key] = Boolean(env[key]);
  return {
    schema_version: 1,
    pi_version: PI_VERSION,
    gcloud: {
      installed: Boolean(gcloudPath),
      path: gcloudPath,
      account: gcloudCfg.account,
      project: gcloudCfg.project,
      hasCredentialsDb: gcloudCfg.hasCredentialsDb,
    },
    adc: {
      exists: winAdcExists || posixAdcExists,
      path: winAdcExists ? windowsPath : (posixAdcExists ? posixPath : null),
      windowsExists: winAdcExists,
      posixExists: posixAdcExists,
    },
    googleApplicationCredentials: {
      set: Boolean(gacVal),
      exists: Boolean(gacVal && existsSync(gacVal)),
    },
    googleAiUltraClientConfigured: Boolean(parseGoogleAiUltraClient({}, env)),
    piCliAuth: {
      exists: piAuthExists,
      path: piAuthPath,
      providers: piAuthProviders.map(p => p.id),
      details: piAuthProviders,
    },
    envVars,
  };
}

export function readPiCliAuth(options = {}) {
  const env = options.env ?? process.env;
  const piAuthPath = options.piAuthPath ?? getPiCliAuthPath(env);
  if (!piAuthPath || !existsSync(piAuthPath)) {
    return { schema_version: 1, pi_version: PI_VERSION, exists: false, credentials: {} };
  }
  try {
    const parsed = JSON.parse(readFileSync(piAuthPath, 'utf8'));
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { schema_version: 1, pi_version: PI_VERSION, exists: true, credentials: {}, error: 'invalid_format' };
    }
    const credentials = {};
    for (const [id, entry] of Object.entries(parsed)) {
      if (!entry || typeof entry !== 'object' || Array.isArray(entry)) continue;
      if (entry.type === 'oauth' || entry.type === 'api_key') credentials[id] = entry;
    }
    return { schema_version: 1, pi_version: PI_VERSION, exists: true, credentials };
  } catch {
    return { schema_version: 1, pi_version: PI_VERSION, exists: true, credentials: {}, error: 'read_failed' };
  }
}
