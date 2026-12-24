// Configured pi-ai transport. Backward-compatible for custom adapters plus all official pi-ai@1.10.0 providers.
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync } from 'node:fs';
import { promisify } from 'node:util';
import { lazyStream } from '@earendil-works/pi-ai';
import { streamSimple as anthropic } from '@earendil-works/pi-ai/api/anthropic-messages';
import { streamSimple as openai } from '@earendil-works/pi-ai/api/openai-completions';
import { googleAiUltraProvider, radiusProvider } from '@earendil-works/pi-ai/providers/all';
import {
  findAdcPath,
  findGcloudBinary,
  getOfficialProviderMap,
  GOOGLE_AI_ULTRA_CLIENT_REASON,
  isOfficialProvider,
  LEGACY_PROVIDERS,
  normalizeModelId,
  normalizeProviderId,
  parseGoogleAiUltraClient,
  PROVIDER_ENV_VARS,
  resolveHomeDir,
} from './catalog.mjs';
import { getProxyEnv, normalizeProxyUrl } from './proxy.mjs';

const execFileAsync = promisify(execFile);
const GCLOUD_TOKEN_TTL_MS = 45 * 60 * 1000;
const GCLOUD_KEY_SENTINEL = 'memoweave-gcloud-bearer-sentinel';
const OAUTH_REFRESH_MARGIN_MS = 5 * 60 * 1000;
const transientConnectionErrors = new Set([
  'ECONNRESET', 'ETIMEDOUT', 'EAI_AGAIN', 'ENETUNREACH', 'UND_ERR_SOCKET', 'UND_ERR_CONNECT_TIMEOUT',
]);

export const OFFICIAL_CONFIG_KEYS = new Set([
  'provider', 'route', 'model', 'endpoint', 'baseUrl', 'base_url',
  'apiKey', 'api_key', 'authMode', 'auth_mode',
  'project', 'gcp_project', 'location', 'gcp_location',
  'serviceAccountPath', 'service_account_path',
  'region', 'aws_region', 'awsProfile', 'aws_profile',
  'awsAccessKeyId', 'aws_access_key_id', 'awsSecretAccessKey', 'aws_secret_access_key',
  'awsSessionToken', 'aws_session_token', 'awsBearerToken', 'aws_bearer_token',
  'oauth', 'oauthCredentials', 'oauth_credentials', 'oauthClient',
  'clientId', 'client_id', 'clientSecret', 'client_secret',
  'proxyUrl', 'proxy_url', 'proxyMode', 'proxy_mode',
  'headers', 'env', 'reasoning', 'supportsImage', 'supports_image',
  'gateway', 'thinkingLevel', 'thinking_level',
]);

const VALID_AUTH_MODES = new Set([
  'api-key', 'oauth', 'gcloud', 'adc', 'service-account',
  'default', 'profile', 'access-key', 'bearer', 'none',
]);
const VALID_PROXY_MODES = new Set(['auto', 'env', 'explicit', 'off', 'none', 'direct']);

let gcloudTokenCache = { token: null, expiresAt: 0 };
export function clearGcloudTokenCache() { gcloudTokenCache = { token: null, expiresAt: 0 }; }
export function isLegacyProvider(provider) { return LEGACY_PROVIDERS.has(provider ?? 'openai_compatible'); }

function cleanApiBasePath(pathname) {
  const trimmed = pathname.replace(/\/$/, '');
  if (!trimmed || !trimmed.startsWith('/') || trimmed.includes('//')) return null;
  const segments = trimmed.slice(1).split('/');
  if (!segments.length || segments.some(s => !s || s === '.' || s === '..' || !/^[A-Za-z0-9._~-]+$/.test(s))) return null;
  return trimmed;
}

function isCleanStr(v, maxLen = 4096) {
  return typeof v === 'string' && v.length > 0 && Buffer.byteLength(v) <= maxLen && !/[\x00-\x1f\x7f]/.test(v);
}

function validateStringMap(obj, maxEntries = 32, maxVal = 4096) {
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return false;
  const entries = Object.entries(obj);
  if (entries.length > maxEntries) return false;
  return entries.every(([k, v]) => isCleanStr(k, 128) && isCleanStr(v, maxVal));
}

function validateOptionalUrl(raw, route) {
  if (typeof raw !== 'string' || !raw.length || raw.length > 2048 || raw.includes('\\') || /[\x00-\x1f\x7f]/.test(raw)) {
    throw Error('invalid_configuration');
  }
  const u = new URL(raw);
  const local = ['127.0.0.1', '[::1]', 'localhost'].includes(u.hostname);
  if (u.username || u.password || u.search || u.hash || u.port === '0') throw Error('invalid_configuration');
  if (route === 'loopback' && (u.protocol !== 'http:' || !local)) throw Error('invalid_configuration');
  if (route === 'external_https' && (u.protocol !== 'https:' || local)) throw Error('invalid_configuration');
  return raw.replace(/\/$/, '');
}

export async function requestWitness(input, init, maxBytes = 1048576) {
  let body = init?.body;
  if (body === undefined && input instanceof Request) {
    const reader = input.clone().body?.getReader();
    if (!reader) throw Error('model_body_missing');
    const chunks = [];
    let length = 0;
    try {
      for (;;) {
        const next = await reader.read();
        if (next.done) break;
        length += next.value.byteLength;
        if (length > maxBytes) { void reader.cancel(); throw Error('model_body_limit'); }
        chunks.push(Buffer.from(next.value));
      }
    } finally { reader.releaseLock(); }
    body = Buffer.concat(chunks, length);
  }
  if (typeof body === 'string') body = Buffer.from(body);
  else if (body instanceof ArrayBuffer) body = Buffer.from(body);
  else if (ArrayBuffer.isView(body)) body = Buffer.from(body.buffer, body.byteOffset, body.byteLength);
  else throw Error('model_body_unsupported');
  if (!body.length || body.length > maxBytes) throw Error('model_body_limit');
  return { context_sha256: createHash('sha256').update(body).digest('hex'), input_bytes: body.length };
}

export function validateConfiguration(c) {
  if (!c || typeof c !== 'object' || Array.isArray(c)) throw Error('invalid_configuration');
  const provider = c.provider ?? 'openai_compatible';
  if (typeof provider !== 'string' || !provider) throw Error('invalid_configuration');

  if (LEGACY_PROVIDERS.has(provider)) {
    const route = c.route ?? 'loopback';
    if (!['loopback', 'external_https'].includes(route)) throw Error('invalid_configuration');
    if (typeof c.endpoint !== 'string' || c.endpoint.length > 2048 || typeof c.model !== 'string' || !c.model
      || c.model.trim() !== c.model || Buffer.byteLength(c.model) > 128 || /[\x00-\x1f\x7f]/.test(c.model)
      || (c.api_key !== undefined && c.api_key !== null && !isCleanStr(c.api_key, 4096))) {
      throw Error('invalid_configuration');
    }
    const u = new URL(c.endpoint);
    const local = ['127.0.0.1', '[::1]'].includes(u.hostname);
    if (u.username || u.password || u.search || u.hash || u.port === '0'
      || u.href.replace(/\/$/, '') !== c.endpoint.replace(/\/$/, '') || c.endpoint.includes('\\')
      || (route === 'loopback' && (u.protocol !== 'http:' || !local))
      || (route === 'external_https' && (u.protocol !== 'https:' || local))) {
      throw Error('invalid_configuration');
    }
    if (provider === 'openai_compatible' && !cleanApiBasePath(u.pathname)) throw Error('invalid_configuration');
    if (provider === 'anthropic_messages' && !['/', '/v1', '/v1/'].includes(u.pathname) && !cleanApiBasePath(u.pathname)) {
      throw Error('invalid_configuration');
    }
    if (c.proxyUrl !== undefined || c.proxy_url !== undefined) {
      const pu = c.proxyUrl ?? c.proxy_url;
      if (pu !== null && pu !== '' && !normalizeProxyUrl(pu)) throw Error('invalid_configuration');
    }
    return { ...c, provider, route };
  }

  if (!isOfficialProvider(provider)) throw Error('invalid_configuration');
  const route = c.route ?? 'external_https';
  if (!['loopback', 'external_https'].includes(route)) throw Error('invalid_configuration');
  if (typeof c.model !== 'string' || !c.model || c.model.trim() !== c.model
    || Buffer.byteLength(c.model) > 256 || /[\x00-\x1f\x7f]/.test(c.model)) {
    throw Error('invalid_configuration');
  }
  const normalizedModel = normalizeModelId(c.model);
  if (!normalizedModel) throw Error('invalid_configuration');
  const apiKey = c.apiKey ?? c.api_key;
  if (apiKey !== undefined && apiKey !== null && !isCleanStr(apiKey, 8192)) throw Error('invalid_configuration');
  const authMode = c.authMode ?? c.auth_mode;
  if (authMode !== undefined && authMode !== null && !VALID_AUTH_MODES.has(authMode)) throw Error('invalid_configuration');
  const proxyMode = c.proxyMode ?? c.proxy_mode;
  if (proxyMode !== undefined && proxyMode !== null && !VALID_PROXY_MODES.has(String(proxyMode).toLowerCase())) {
    throw Error('invalid_configuration');
  }
  const proxyUrl = c.proxyUrl ?? c.proxy_url;
  if (proxyUrl !== undefined && proxyUrl !== null && proxyUrl !== '' && !normalizeProxyUrl(proxyUrl)) {
    throw Error('invalid_configuration');
  }
  const rawEndpoint = c.baseUrl ?? c.base_url ?? c.endpoint;
  if (rawEndpoint !== undefined && rawEndpoint !== null && rawEndpoint !== '') {
    validateOptionalUrl(rawEndpoint, route);
  }
  const gateway = c.gateway;
  if (gateway !== undefined && gateway !== null && gateway !== '') validateOptionalUrl(gateway, route);
  for (const field of ['project', 'gcp_project', 'location', 'gcp_location', 'serviceAccountPath', 'service_account_path',
    'region', 'aws_region', 'awsProfile', 'aws_profile', 'awsAccessKeyId', 'aws_access_key_id',
    'awsSecretAccessKey', 'aws_secret_access_key', 'awsSessionToken', 'aws_session_token',
    'awsBearerToken', 'aws_bearer_token', 'clientId', 'client_id', 'clientSecret', 'client_secret']) {
    if (c[field] !== undefined && c[field] !== null && c[field] !== '' && !isCleanStr(c[field], 4096)) {
      throw Error('invalid_configuration');
    }
  }
  const oauth = c.oauth ?? c.oauthCredentials ?? c.oauth_credentials;
  if (oauth !== undefined && oauth !== null && (typeof oauth !== 'object' || Array.isArray(oauth))) {
    throw Error('invalid_configuration');
  }
  if (c.headers !== undefined && c.headers !== null && !validateStringMap(c.headers)) throw Error('invalid_configuration');
  if (c.env !== undefined && c.env !== null && !validateStringMap(c.env)) throw Error('invalid_configuration');
  return { ...c, provider, route };
}

function getProviderInstance(canonicalId, config, env = process.env) {
  if (canonicalId === 'google-ai-ultra') {
    const client = parseGoogleAiUltraClient(config, env) ?? { clientId: '', clientSecret: '' };
    return googleAiUltraProvider(client);
  }
  if (canonicalId === 'radius') {
    const gw = config.gateway || config.baseUrl || config.base_url || config.endpoint;
    if (gw) return radiusProvider({ gateway: gw });
  }
  return getOfficialProviderMap().get(canonicalId);
}

export function configuredModel(configuration) {
  const c = validateConfiguration(configuration);
  if (LEGACY_PROVIDERS.has(c.provider)) {
    const supportsImg = c.supportsImage ?? c.supports_image ?? false;
    return {
      id: c.model,
      name: c.model,
      api: c.provider === 'anthropic_messages' ? 'anthropic-messages' : 'openai-completions',
      provider: 'memoweave-configured',
      baseUrl: c.provider === 'anthropic_messages'
        ? c.endpoint.replace(/\/v1\/?$/, '').replace(/\/$/, '')
        : c.endpoint.replace(/\/$/, ''),
      reasoning: Boolean(c.reasoning),
      input: supportsImg ? ['text', 'image'] : ['text'],
      contextWindow: 128000,
      maxTokens: 8192,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
      compat: {
        supportsStore: false,
        supportsDeveloperRole: false,
        supportsUsageInStreaming: true,
        ...(c.provider === 'openai_compatible' ? { maxTokensField: 'max_tokens' } : {}),
      },
    };
  }
  const canonicalId = normalizeProviderId(c.provider);
  const instance = getOfficialProviderMap().get(canonicalId);
  const normalizedId = normalizeModelId(c.model);
  const known = instance?.getModels?.().find(m => m.id === normalizedId);
  const rawBase = c.baseUrl ?? c.base_url ?? c.endpoint;
  const overrideBase = typeof rawBase === 'string' && rawBase ? rawBase.replace(/\/$/, '') : undefined;
  if (known) {
    const clone = { ...known, input: [...(known.input || ['text'])] };
    if (overrideBase) clone.baseUrl = overrideBase;
    if (c.supportsImage !== undefined || c.supports_image !== undefined) {
      clone.input = (c.supportsImage ?? c.supports_image) ? ['text', 'image'] : ['text'];
    }
    if (c.reasoning !== undefined) clone.reasoning = Boolean(c.reasoning);
    return clone;
  }
  const template = instance?.getModels?.()[0];
  const fallbackApi = template?.api || (canonicalId === 'google-vertex' ? 'google-vertex'
    : canonicalId === 'google' ? 'google-generative-ai'
    : canonicalId === 'google-ai-ultra' ? 'google-interactions'
    : canonicalId === 'amazon-bedrock' ? 'bedrock-converse-stream'
    : 'openai-completions');
  const supportsImg = c.supportsImage ?? c.supports_image ?? (template ? template.input?.includes('image') : true);
  return {
    id: normalizedId,
    name: normalizedId,
    api: fallbackApi,
    provider: canonicalId,
    baseUrl: overrideBase ?? instance?.baseUrl ?? template?.baseUrl ?? '',
    reasoning: c.reasoning !== undefined ? Boolean(c.reasoning) : Boolean(template?.reasoning),
    input: supportsImg ? ['text', 'image'] : ['text'],
    contextWindow: template?.contextWindow || 128000,
    maxTokens: template?.maxTokens || 8192,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    type: 'chat',
  };
}

function makeCodedError(code, message, extra = {}) {
  const err = new Error(message || code);
  err.code = code;
  Object.assign(err, extra);
  return err;
}

export async function getGcloudAccessToken(options = {}) {
  const now = Date.now();
  if (!options.force && gcloudTokenCache.token && now < gcloudTokenCache.expiresAt) {
    return gcloudTokenCache.token;
  }
  if (typeof options.gcloudTokenProvider === 'function') {
    const token = String(await options.gcloudTokenProvider()).trim();
    if (!token) throw makeCodedError('credential_required', 'gcloud returned an empty access token');
    gcloudTokenCache = { token, expiresAt: now + GCLOUD_TOKEN_TTL_MS };
    return token;
  }
  const env = { ...process.env, ...getProxyEnv() };
  const bin = findGcloudBinary(env);
  if (!bin) throw makeCodedError('credential_required', 'gcloud CLI not found');
  if (/[&|<>^%]/.test(bin)) throw makeCodedError('credential_required', 'Invalid gcloud binary path');
  const execOpts = { encoding: 'utf8', timeout: 15000, windowsHide: true, env, maxBuffer: 65536 };
  const { stdout } = process.platform === 'win32'
    ? await execFileAsync('cmd.exe', ['/d', '/s', '/c', `""${bin}" auth print-access-token"`], { ...execOpts, windowsVerbatimArguments: true })
    : await execFileAsync(bin, ['auth', 'print-access-token'], execOpts);
  const token = String(stdout || '').trim();
  if (!token) throw makeCodedError('credential_required', 'gcloud auth print-access-token returned empty');
  gcloudTokenCache = { token, expiresAt: now + GCLOUD_TOKEN_TTL_MS };
  return token;
}

function getOAuthCreds(c) {
  return c.oauth ?? c.oauthCredentials ?? c.oauth_credentials ?? null;
}

function resolveVertexAuthMode(c, env) {
  const explicit = c.authMode ?? c.auth_mode;
  if (explicit) return explicit;
  if (c.serviceAccountPath || c.service_account_path) return 'service-account';
  if (c.apiKey || c.api_key || env.GOOGLE_CLOUD_API_KEY) return 'api-key';
  if (findGcloudBinary(env)) return 'gcloud';
  return 'adc';
}

export function checkMissingCredentials(configuration, env = process.env) {
  const c = validateConfiguration(configuration);
  if (LEGACY_PROVIDERS.has(c.provider)) {
    return c.route === 'external_https' && !c.api_key ? { code: 'credential_required' } : null;
  }
  const canonicalId = normalizeProviderId(c.provider);
  const oauth = getOAuthCreds(c);
  const authMode = c.authMode ?? c.auth_mode;
  const apiKey = c.apiKey ?? c.api_key;
  const mergedEnv = { ...env, ...(c.env || {}) };
  if (canonicalId === 'google-ai-ultra') {
    const client = parseGoogleAiUltraClient(c, mergedEnv);
    const hasAccess = Boolean(oauth?.access);
    const expired = typeof oauth?.expires === 'number' && oauth.expires > 0 && Date.now() + OAUTH_REFRESH_MARGIN_MS >= oauth.expires;
    if (!client && (!hasAccess || expired)) {
      return { code: 'client_credentials_required', requiresClientCredentials: true, message: GOOGLE_AI_ULTRA_CLIENT_REASON };
    }
    if (!hasAccess && !oauth?.refresh) return { code: 'credential_required' };
    return null;
  }
  if (canonicalId === 'openai-codex' || c.provider === 'openai-chatgpt' || authMode === 'oauth') {
    if (!oauth?.access && !oauth?.refresh) return { code: 'credential_required' };
    return null;
  }
  if (canonicalId === 'google-vertex') {
    const mode = resolveVertexAuthMode(c, mergedEnv);
    const project = c.project || c.gcp_project || mergedEnv.GOOGLE_CLOUD_PROJECT || mergedEnv.GCLOUD_PROJECT;
    if (mode === 'api-key') return (apiKey || mergedEnv.GOOGLE_CLOUD_API_KEY) ? null : { code: 'credential_required' };
    if (!project) return { code: 'invalid_configuration' };
    if (mode === 'service-account') {
      return (c.serviceAccountPath || c.service_account_path || mergedEnv.GOOGLE_APPLICATION_CREDENTIALS) ? null : { code: 'credential_required' };
    }
    if (mode === 'adc') return findAdcPath(mergedEnv) ? null : { code: 'credential_required' };
    if (mode === 'gcloud') return null; // verified on token fetch
    return { code: 'invalid_configuration' };
  }
  if (canonicalId === 'amazon-bedrock') return null; // SDK default chain may supply IAM/EC2/profile creds
  if (apiKey || oauth?.access || oauth?.refresh) return null;
  const vars = PROVIDER_ENV_VARS[canonicalId] || [];
  if (vars.some(v => Boolean(mergedEnv[v]))) return null;
  return { code: 'credential_required' };
}

function mergeHeaders(...sources) {
  const out = {};
  for (const src of sources) {
    if (!src || typeof src !== 'object') continue;
    for (const [k, v] of Object.entries(src)) {
      if (v === undefined || v === null) continue;
      const lower = k.toLowerCase();
      for (const existing of Object.keys(out)) {
        if (existing.toLowerCase() === lower) delete out[existing];
      }
      out[k] = String(v);
    }
  }
  return Object.keys(out).length ? out : undefined;
}

function createAuthContext(scopedEnv) {
  const home = resolveHomeDir(scopedEnv);
  return {
    env: async (name) => scopedEnv[name] ?? process.env[name],
    fileExists: async (p) => {
      if (!p) return false;
      const expanded = p.startsWith('~/') && home ? `${home}/${p.slice(2)}` : p;
      return existsSync(expanded);
    },
  };
}

function stripGoogleApiKeyHeader(input, init) {
  if (input instanceof Request) {
    const req = new Request(input, init);
    req.headers.delete('x-goog-api-key');
    return [req, undefined];
  }
  const headers = new Headers(init?.headers || {});
  headers.delete('x-goog-api-key');
  return [input, { ...init, headers }];
}

function wrapOfficialFetch({ destination, beforeRequest, onResponse, signal, stripGoogleKey, maxWitnessBytes }) {
  return async (input, init) => {
    const cancelled = () => signal?.aborted || init?.signal?.aborted;
    const witness = beforeRequest ? await requestWitness(input, init, maxWitnessBytes) : null;
    if (cancelled()) throw Error('model_request_cancelled');
    if (beforeRequest) await beforeRequest(witness, signal);
    if (cancelled()) throw Error('model_request_cancelled');
    let reqInput = input;
    let reqInit = { ...init, redirect: 'error' };
    if (stripGoogleKey) [reqInput, reqInit] = stripGoogleApiKeyHeader(reqInput, reqInit);
    const response = await destination(reqInput, reqInit);
    if (onResponse) await onResponse({ status: response.status });
    return response;
  };
}

async function resolveOfficialRequest(c, model, options, extra) {
  const canonicalId = normalizeProviderId(c.provider);
  const env = { ...process.env, ...(c.env || {}) };
  const instance = getProviderInstance(canonicalId, c, env);
  if (!instance) throw makeCodedError('invalid_configuration', `Unknown provider: ${c.provider}`);
  let requestModel = { ...model };
  const explicitBase = (c.baseUrl ?? c.base_url ?? c.endpoint) || undefined;
  let apiKey = c.apiKey ?? c.api_key ?? undefined;
  let headers = mergeHeaders(c.headers, options.headers);
  let scopedEnv = { ...(c.env || {}) };
  let stripGoogleKey = false;
  const oauthCreds = getOAuthCreds(c);
  const authMode = c.authMode ?? c.auth_mode;
  const useOAuth = authMode === 'oauth' || canonicalId === 'google-ai-ultra'
    || canonicalId === 'openai-codex' || c.provider === 'openai-chatgpt' || (Boolean(oauthCreds) && !apiKey);

  if (canonicalId === 'google-vertex') {
    const mode = resolveVertexAuthMode(c, env);
    const project = c.project || c.gcp_project || env.GOOGLE_CLOUD_PROJECT || env.GCLOUD_PROJECT;
    const location = c.location || c.gcp_location || env.GOOGLE_CLOUD_LOCATION || 'global';
    if (project) scopedEnv.GOOGLE_CLOUD_PROJECT = project;
    if (location) scopedEnv.GOOGLE_CLOUD_LOCATION = location;
    if (mode === 'gcloud') {
      if (!project) throw makeCodedError('invalid_configuration', 'Vertex AI requires a project ID');
      const token = await getGcloudAccessToken({ gcloudTokenProvider: extra.gcloudTokenProvider });
      headers = mergeHeaders(headers, { Authorization: `Bearer ${token}`, 'x-goog-user-project': project });
      apiKey = GCLOUD_KEY_SENTINEL;
      stripGoogleKey = true;
      if (!explicitBase) {
        const host = location === 'global' ? 'aiplatform.googleapis.com' : `${location}-aiplatform.googleapis.com`;
        requestModel.baseUrl = `https://${host}/v1/projects/${encodeURIComponent(project)}/locations/${encodeURIComponent(location)}`;
      }
    } else if (mode === 'adc') {
      if (!project) throw makeCodedError('invalid_configuration', 'Vertex AI requires a project ID');
      const adcPath = findAdcPath(env);
      if (adcPath) scopedEnv.GOOGLE_APPLICATION_CREDENTIALS = adcPath;
      apiKey = undefined;
    } else if (mode === 'service-account') {
      if (!project) throw makeCodedError('invalid_configuration', 'Vertex AI requires a project ID');
      const saPath = c.serviceAccountPath || c.service_account_path || env.GOOGLE_APPLICATION_CREDENTIALS;
      if (!saPath) throw makeCodedError('credential_required', 'Service account credentials file required');
      scopedEnv.GOOGLE_APPLICATION_CREDENTIALS = saPath;
      apiKey = undefined;
    } else if (mode === 'api-key') {
      apiKey = apiKey || env.GOOGLE_CLOUD_API_KEY;
      if (!apiKey) throw makeCodedError('credential_required', 'Google Cloud API key required');
    } else {
      throw makeCodedError('invalid_configuration', `Unsupported Vertex auth mode: ${mode}`);
    }
    return { instance, requestModel, apiKey, headers, scopedEnv, stripGoogleKey };
  }

  if (canonicalId === 'amazon-bedrock') {
    const region = c.region || c.aws_region || env.AWS_REGION;
    if (region) scopedEnv.AWS_REGION = region;
    const mode = authMode || ((c.awsBearerToken || c.aws_bearer_token || apiKey) ? 'bearer'
      : (c.awsProfile || c.aws_profile) ? 'profile'
      : (c.awsAccessKeyId || c.aws_access_key_id) ? 'access-key' : 'default');
    if (mode === 'bearer') {
      apiKey = c.awsBearerToken || c.aws_bearer_token || apiKey || env.AWS_BEARER_TOKEN_BEDROCK;
      if (!apiKey) throw makeCodedError('credential_required', 'Bedrock bearer token required');
    } else if (mode === 'profile') {
      const profile = c.awsProfile || c.aws_profile || env.AWS_PROFILE;
      if (profile) scopedEnv.AWS_PROFILE = profile;
      apiKey = undefined;
    } else if (mode === 'access-key') {
      const ak = c.awsAccessKeyId || c.aws_access_key_id || env.AWS_ACCESS_KEY_ID;
      const sk = c.awsSecretAccessKey || c.aws_secret_access_key || env.AWS_SECRET_ACCESS_KEY;
      const st = c.awsSessionToken || c.aws_session_token || env.AWS_SESSION_TOKEN;
      if (!ak || !sk) throw makeCodedError('credential_required', 'AWS access key ID and secret required');
      scopedEnv.AWS_ACCESS_KEY_ID = ak;
      scopedEnv.AWS_SECRET_ACCESS_KEY = sk;
      if (st) scopedEnv.AWS_SESSION_TOKEN = st;
      apiKey = undefined;
    }
    return { instance, requestModel, apiKey, headers, scopedEnv, stripGoogleKey };
  }

  if (useOAuth) {
    const oauthHandler = instance.auth?.oauth;
    if (!oauthHandler) throw makeCodedError('invalid_configuration', `Provider ${canonicalId} does not support OAuth`);
    if (canonicalId === 'google-ai-ultra') {
      const client = parseGoogleAiUltraClient(c, env);
      const hasAccess = Boolean(oauthCreds?.access);
      const expired = typeof oauthCreds?.expires === 'number' && oauthCreds.expires > 0
        && Date.now() + OAUTH_REFRESH_MARGIN_MS >= oauthCreds.expires;
      if (!client && (!hasAccess || expired)) {
        throw makeCodedError('client_credentials_required', GOOGLE_AI_ULTRA_CLIENT_REASON, { requiresClientCredentials: true });
      }
    }
    if (!oauthCreds?.access && !oauthCreds?.refresh) {
      throw makeCodedError('credential_required', `OAuth credentials required for ${canonicalId}`);
    }
    let creds = { type: 'oauth', ...oauthCreds };
    const needsRefresh = typeof creds.expires === 'number' && creds.expires > 0
      && Date.now() + OAUTH_REFRESH_MARGIN_MS >= creds.expires;
    if ((needsRefresh || !creds.access) && creds.refresh) {
      creds = await oauthHandler.refresh(creds, AbortSignal.timeout(15000));
      if (extra.oauthRef) extra.oauthRef.current = creds;
      if (extra.onCredentialsRefreshed) await extra.onCredentialsRefreshed(canonicalId, creds);
    }
    const modelAuth = await oauthHandler.toAuth(creds);
    apiKey = modelAuth.apiKey;
    headers = mergeHeaders(modelAuth.headers, headers);
    if (modelAuth.baseUrl && !explicitBase) requestModel.baseUrl = modelAuth.baseUrl;
    return { instance, requestModel, apiKey, headers, scopedEnv, stripGoogleKey };
  }

  if (!apiKey && canonicalId === 'google') apiKey = env.GEMINI_API_KEY;
  if (!apiKey && instance.auth?.apiKey) {
    const resolved = await instance.auth.apiKey.resolve({
      ctx: createAuthContext(scopedEnv),
      credential: Object.keys(scopedEnv).length ? { type: 'api_key', env: scopedEnv } : undefined,
      signal: options.signal ?? AbortSignal.timeout(5000),
    });
    if (resolved) {
      apiKey = resolved.auth?.apiKey;
      headers = mergeHeaders(resolved.auth?.headers, headers);
      if (resolved.auth?.baseUrl && !explicitBase) requestModel.baseUrl = resolved.auth.baseUrl;
      if (resolved.env) scopedEnv = { ...resolved.env, ...scopedEnv };
    }
  }
  if (!apiKey && !headers?.Authorization && !headers?.authorization && !headers?.['x-api-key'] && !headers?.['x-goog-api-key']) {
    throw makeCodedError('credential_required', `Credentials required for ${canonicalId}`);
  }
  return { instance, requestModel, apiKey, headers, scopedEnv, stripGoogleKey };
}

export function configuredStream(configuration, extra = {}) {
  const c = validateConfiguration(configuration);
  if (LEGACY_PROVIDERS.has(c.provider)) {
    const base = new URL(c.endpoint);
    const { beforeRequest, onResponse, onCredentialsRefreshed: _ocr, gcloudTokenProvider: _gtp,
      maxWitnessBytes: _mwb, fetch: destination = globalThis.fetch, ...streamOptions } = extra;
    const stream = c.provider === 'anthropic_messages' ? anthropic : openai;
    return (model, context, options = {}) => stream(model, context, {
      ...options,
      ...streamOptions,
      apiKey: c.api_key || 'memoweave-loopback-no-secret',
      maxTokens: streamOptions.maxTokens ?? options.maxTokens ?? 4096,
      maxRetries: 0,
      maxRetryDelayMs: 1000,
      transport: 'sse',
      fetch: async (input, init) => {
        const url = new URL(typeof input === 'string' ? input : input.url);
        const expected = c.provider === 'anthropic_messages'
          ? `${base.pathname.replace(/\/v1\/?$/, '').replace(/\/$/, '')}/v1/messages`
          : `${base.pathname.replace(/\/$/, '')}/chat/completions`;
        if (url.origin !== base.origin || url.pathname !== expected || url.hash
          || (url.search && !(c.provider === 'anthropic_messages' && url.search === '?beta=true'))) {
          throw Error('configured_route_denied');
        }
        const cancelled = () => options.signal?.aborted || init?.signal?.aborted;
        const witness = beforeRequest ? await requestWitness(input, init) : null;
        const authorize = async () => {
          if (cancelled()) throw Error('model_request_cancelled');
          if (beforeRequest) await beforeRequest(witness, options.signal);
          if (cancelled()) throw Error('model_request_cancelled');
        };
        const send = () => destination(input, { ...init, redirect: 'error' });
        await authorize();
        let response;
        try {
          response = await send();
        } catch (error) {
          const body = init?.body;
          const replayable = typeof body === 'string' || body instanceof ArrayBuffer || ArrayBuffer.isView(body);
          if (!beforeRequest || cancelled() || !replayable
            || !(error instanceof TypeError) || !transientConnectionErrors.has(error.cause?.code)) throw error;
          await authorize();
          response = await send();
        }
        if (onResponse) await onResponse({ status: response.status });
        return response;
      },
      onPayload: p => (c.route === 'loopback' && c.provider === 'openai_compatible'
        ? { ...p, chat_template_kwargs: { enable_thinking: false } }
        : p),
    });
  }

  const oauthRef = { current: getOAuthCreds(c) };
  const { beforeRequest, onResponse, onCredentialsRefreshed, gcloudTokenProvider,
    maxWitnessBytes = 1048576, fetch: destination = globalThis.fetch, ...streamOptions } = extra;
  return (model, context, options = {}) => lazyStream(model, async () => {
    const activeCfg = oauthRef.current ? { ...c, oauth: oauthRef.current } : c;
    const resolved = await resolveOfficialRequest(activeCfg, model, options, {
      gcloudTokenProvider,
      oauthRef,
      onCredentialsRefreshed,
    });
    const boundFetch = wrapOfficialFetch({
      destination,
      beforeRequest,
      onResponse,
      signal: options.signal,
      stripGoogleKey: resolved.stripGoogleKey,
      maxWitnessBytes,
    });
    const envOpt = Object.keys(resolved.scopedEnv).length ? resolved.scopedEnv : undefined;
    return resolved.instance.streamSimple(resolved.requestModel, context, {
      ...options,
      ...streamOptions,
      ...(resolved.apiKey !== undefined ? { apiKey: resolved.apiKey } : {}),
      ...(resolved.headers ? { headers: resolved.headers } : {}),
      ...(envOpt ? { env: envOpt } : {}),
      maxTokens: streamOptions.maxTokens ?? options.maxTokens ?? 4096,
      maxRetries: streamOptions.maxRetries ?? 0,
      maxRetryDelayMs: streamOptions.maxRetryDelayMs ?? 1000,
      transport: streamOptions.transport ?? 'sse',
      fetch: boundFetch,
    });
  }, undefined, options?.signal);
}
