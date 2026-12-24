// Explicit connection check and CLI metadata modes (--list-providers, --detect-auth, --import-pi-auth).
// No prompt/tool/work-body field is accepted in probe payloads.
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import {
  detectLocalAuth,
  GOOGLE_AI_ULTRA_CLIENT_REASON,
  isOfficialProvider,
  LEGACY_PROVIDERS,
  listProviders,
  PI_VERSION,
  readPiCliAuth,
} from './catalog.mjs';
import {
  checkMissingCredentials,
  configuredModel,
  configuredStream,
  OFFICIAL_CONFIG_KEYS,
  validateConfiguration,
} from './model-routing.mjs';
import { configureProxy } from './proxy.mjs';

const LEGACY_REQUIRED = ['schema_version', 'provider', 'endpoint', 'model', 'route', 'api_key'];
const LEGACY_ALLOWED = new Set([
  ...LEGACY_REQUIRED,
  'proxyUrl', 'proxy_url', 'proxyMode', 'proxy_mode',
  'reasoning', 'supportsImage', 'supports_image', 'timeoutMs', 'timeout_ms',
]);
const OFFICIAL_ALLOWED = new Set([...OFFICIAL_CONFIG_KEYS, 'schema_version', 'timeoutMs', 'timeout_ms']);

export function validateProbe(c) {
  if (!c || typeof c !== 'object' || Array.isArray(c)) throw Error('invalid_configuration');
  const provider = c.provider;
  if (typeof provider !== 'string' || !provider) throw Error('invalid_configuration');
  if (LEGACY_PROVIDERS.has(provider)) {
    if (Object.keys(c).some(k => !LEGACY_ALLOWED.has(k))
      || LEGACY_REQUIRED.some(k => !(k in c))
      || c.schema_version !== 1) {
      throw Error('invalid_configuration');
    }
  } else if (isOfficialProvider(provider)) {
    if ((c.schema_version !== undefined && c.schema_version !== 1)
      || Object.keys(c).some(k => !OFFICIAL_ALLOWED.has(k))) {
      throw Error('invalid_configuration');
    }
  } else {
    throw Error('invalid_configuration');
  }
  const timeout = c.timeoutMs ?? c.timeout_ms;
  if (timeout !== undefined && (!Number.isInteger(timeout) || timeout < 500 || timeout > 60000)) {
    throw Error('invalid_configuration');
  }
  validateConfiguration(c);
  const copy = { ...c };
  for (const k of ['oauth', 'oauthCredentials', 'oauth_credentials']) {
    if (copy[k] && typeof copy[k] === 'object') copy[k] = { ...copy[k] };
  }
  return copy;
}

function redactPreview(text, secrets) {
  let out = String(text || '').replace(/\s+/g, ' ').trim();
  for (const s of secrets) {
    if (typeof s === 'string' && s.length >= 6) out = out.split(s).join('[redacted]');
  }
  return out.replace(/Bearer\s+[A-Za-z0-9._~+/=-]+/gi, 'Bearer [redacted]').slice(0, 120);
}

function scrubConfig(c) {
  if (!c || typeof c !== 'object') return;
  for (const k of ['api_key', 'apiKey', 'clientSecret', 'client_secret', 'awsSecretAccessKey',
    'aws_secret_access_key', 'awsSessionToken', 'aws_session_token', 'awsBearerToken', 'aws_bearer_token']) {
    if (k in c) c[k] = null;
  }
  const oauth = c.oauth ?? c.oauthCredentials ?? c.oauth_credentials;
  if (oauth && typeof oauth === 'object') {
    oauth.access = null;
    oauth.refresh = null;
    oauth.clientSecret = null;
  }
}

function classifyFailure(status, errorMessage) {
  if (status === 401) return 'unauthorized';
  if (status === 403) return 'forbidden';
  if (status === 404) return 'model_not_found';
  if (status === 429) return 'rate_limited';
  if (status === 400 || status === 422) return 'request_rejected';
  const msg = String(errorMessage || '');
  if (msg.includes('client_credentials_required') || msg.includes('generative-language.peruserquota')) {
    return 'client_credentials_required';
  }
  if (/credential|api key|no credentials|not found.*gcloud|could not load the default credentials/i.test(msg)) {
    return 'credential_required';
  }
  return 'connection_failed';
}

export async function probe(configuration, extra = {}) {
  let c;
  try {
    c = validateProbe(configuration);
  } catch {
    return { schema_version: 1, state: 'failed', code: 'invalid_configuration', requests: 0, pi_version: PI_VERSION };
  }
  try {
    configureProxy({ proxyUrl: c.proxyUrl ?? c.proxy_url, proxyMode: c.proxyMode ?? c.proxy_mode });
  } catch {
    scrubConfig(c);
    return { schema_version: 1, state: 'failed', code: 'invalid_configuration', requests: 0, pi_version: PI_VERSION };
  }
  const legacy = LEGACY_PROVIDERS.has(c.provider);
  const missing = checkMissingCredentials(c);
  if (missing) {
    scrubConfig(c);
    return {
      schema_version: 1,
      state: 'failed',
      code: missing.code,
      requests: 0,
      pi_version: PI_VERSION,
      ...(missing.requiresClientCredentials ? { requiresClientCredentials: true, message: GOOGLE_AI_ULTRA_CLIENT_REASON } : {}),
    };
  }
  const oauth = c.oauth ?? c.oauthCredentials ?? c.oauth_credentials;
  const secrets = [c.api_key, c.apiKey, c.clientSecret, c.client_secret, oauth?.access, oauth?.refresh, oauth?.clientSecret];
  const timeoutMs = c.timeoutMs ?? c.timeout_ms ?? (legacy ? 8000 : 20000);
  const abort = new AbortController();
  const timer = setTimeout(() => abort.abort(), timeoutMs);
  const startedAt = Date.now();
  let requests = 0;
  let status = 0;
  const baseFetch = extra.fetch ?? globalThis.fetch;
  const fail = (code) => ({
    schema_version: 1,
    state: 'failed',
    code,
    requests,
    pi_version: PI_VERSION,
    ...(code === 'client_credentials_required' ? { requiresClientCredentials: true, message: GOOGLE_AI_ULTRA_CLIENT_REASON } : {}),
  });
  try {
    const model = configuredModel(c);
    let fetchBound;
    if (legacy) {
      const base = new URL(c.endpoint);
      const allowed = c.provider === 'anthropic_messages'
        ? `${base.pathname.replace(/\/v1\/?$/, '').replace(/\/$/, '')}/v1/messages`
        : `${base.pathname.replace(/\/$/, '')}/chat/completions`;
      fetchBound = async (input, init) => {
        const u = new URL(typeof input === 'string' ? input : input.url);
        if (u.origin !== base.origin || u.pathname !== allowed
          || (u.search && !(c.provider === 'anthropic_messages' && u.search === '?beta=true'))
          || u.hash || ++requests > 1) {
          throw Error('probe_route_denied');
        }
        const response = await baseFetch(input, { ...init, redirect: 'error', signal: abort.signal });
        status = response.status;
        return response;
      };
    } else {
      fetchBound = async (input, init) => {
        if (++requests > 1) throw Error('probe_route_denied');
        const nextInit = input instanceof Request && init === undefined ? undefined : { ...init, redirect: 'error', signal: abort.signal };
        const response = await baseFetch(input, nextInit);
        status = response.status;
        return response;
      };
    }
    const stream = configuredStream(c, {
      fetch: fetchBound,
      maxTokens: 512,
      onResponse: ({ status: s }) => { status = s; },
      gcloudTokenProvider: extra.gcloudTokenProvider,
      onCredentialsRefreshed: extra.onCredentialsRefreshed,
    });
    const streamOpts = {
      signal: abort.signal,
      timeoutMs,
      ...(model.reasoning ? { reasoning: 'minimal' } : {}),
    };
    const message = await stream(
      model,
      { messages: [{ role: 'user', content: 'Reply OK.', timestamp: 0 }] },
      streamOpts,
    ).result();
    if (abort.signal.aborted) return fail('timeout');
    if (message.stopReason === 'error' || message.stopReason === 'aborted') {
      return fail(classifyFailure(status, message.errorMessage));
    }
    const text = (message.content || [])
      .filter(b => b.type === 'text' && typeof b.text === 'string')
      .map(b => b.text)
      .join('');
    if (!text.trim()) return fail('empty_response');
    return {
      schema_version: 1,
      state: 'connected',
      code: null,
      requests: requests || 1,
      pi_version: PI_VERSION,
      provider: c.provider,
      modelId: model.id,
      resolvedApi: model.api,
      supportsImage: Boolean(model.input?.includes('image')),
      latencyMs: Date.now() - startedAt,
      replyPreview: redactPreview(text, secrets),
    };
  } catch (err) {
    return fail(abort.signal.aborted ? 'timeout' : classifyFailure(status, err?.message));
  } finally {
    clearTimeout(timer);
    scrubConfig(c);
  }
}

function writeAndExit(value, code = 0) {
  process.stdout.end(JSON.stringify(value) + '\n', () => process.exit(code));
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  const arg = process.argv[2];
  if (arg === '--list-providers') {
    writeAndExit(listProviders(), 0);
  } else if (arg === '--detect-auth') {
    writeAndExit(detectLocalAuth(), 0);
  } else if (arg === '--import-pi-auth') {
    writeAndExit(readPiCliAuth(), 0);
  } else {
    let raw = Buffer.alloc(0);
    let oversized = false;
    process.stdin.on('data', (b) => {
      if (oversized) return;
      raw = Buffer.concat([raw, b]);
      if (raw.length > 65536) {
        oversized = true;
        raw.fill(0);
        raw = Buffer.alloc(0);
        process.stdin.destroy();
        writeAndExit({ schema_version: 1, state: 'failed', code: 'invalid_configuration', requests: 0, pi_version: PI_VERSION }, 0);
      }
    });
    process.stdin.on('end', async () => {
      if (oversized) return;
      let result;
      try {
        const c = JSON.parse(raw.toString('utf8'));
        raw.fill(0);
        raw = Buffer.alloc(0);
        result = await probe(c);
      } catch {
        result = { schema_version: 1, state: 'failed', code: 'invalid_configuration', requests: 0, pi_version: PI_VERSION };
      }
      writeAndExit(result, 0);
    });
  }
}
