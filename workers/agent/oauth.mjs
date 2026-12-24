// Standalone OAuth helper for all 10 official @earendil-works/pi-ai@1.10.0 flows.
// Reads initial JSON config + optional follow-up lines on stdin; emits NDJSON on stdout.
// Never logs tokens or secrets to stderr.
import { randomUUID } from 'node:crypto';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { registerLazyOAuthFlows } from '@earendil-works/pi-ai/lazy-oauth';
import { googleAiUltraProvider, radiusProvider } from '@earendil-works/pi-ai/providers/all';
import {
  getOfficialProviderMap,
  GOOGLE_AI_ULTRA_CLIENT_REASON,
  normalizeProviderId,
  parseGoogleAiUltraClient,
} from './catalog.mjs';
import { configureProxy } from './proxy.mjs';

registerLazyOAuthFlows();

export const SUPPORTED_OAUTH_PROVIDERS = new Set([
  'anthropic', 'openai-codex', 'openai-chatgpt', 'openai', 'github-copilot',
  'google-ai-ultra', 'openrouter', 'kimi-coding', 'meta', 'xai', 'radius',
]);

export function sanitizeErrorMessage(raw) {
  const text = typeof raw === 'string' ? raw : (raw instanceof Error ? raw.message : String(raw || 'OAuth failed'));
  return text
    .replace(/Bearer\s+[A-Za-z0-9._~+/=-]+/gi, 'Bearer [redacted]')
    .replace(/(access_token|refresh_token|client_secret|id_token|dpop)=[^\s&"']+/gi, '$1=[redacted]')
    .replace(/"(access_token|refresh_token|client_secret|id_token|access|refresh)"\s*:\s*"[^"]*"/gi, '"$1":"[redacted]"')
    .slice(0, 500);
}

function resolveOAuthProvider(providerId, config, env = process.env) {
  const raw = String(providerId || '').trim();
  if (!SUPPORTED_OAUTH_PROVIDERS.has(raw)) {
    return { error: { code: 'unsupported_provider', message: `Unsupported OAuth provider: ${raw || '(empty)'}` } };
  }
  const canonical = normalizeProviderId(raw);
  if (canonical === 'google-ai-ultra') {
    const client = parseGoogleAiUltraClient(config, env);
    if (!client) {
      return {
        error: {
          code: 'client_credentials_required',
          requiresClientCredentials: true,
          provider: 'google-ai-ultra',
          message: GOOGLE_AI_ULTRA_CLIENT_REASON,
        },
      };
    }
    const provider = googleAiUltraProvider(client);
    return { canonical, oauth: provider.auth.oauth };
  }
  if (canonical === 'radius') {
    const gw = config.gateway || config.baseUrl || config.base_url;
    const provider = gw ? radiusProvider({ gateway: gw }) : getOfficialProviderMap().get('radius');
    return { canonical, oauth: provider.auth.oauth };
  }
  const provider = getOfficialProviderMap().get(canonical);
  if (!provider?.auth?.oauth) {
    return { error: { code: 'unsupported_provider', message: `Provider ${canonical} does not support OAuth` } };
  }
  return { canonical, oauth: provider.auth.oauth };
}

export async function runOAuth(config, io = {}) {
  const emit = io.emit ?? (obj => process.stdout.write(JSON.stringify(obj) + '\n'));
  const signal = io.signal ?? new AbortController().signal;
  const env = io.env ?? process.env;
  if (!config || typeof config !== 'object' || Array.isArray(config)) {
    emit({ type: 'error', code: 'invalid_configuration', message: 'Invalid OAuth configuration payload' });
    return { ok: false };
  }
  try {
    configureProxy({
      proxyUrl: config.proxyUrl ?? config.proxy_url,
      proxyMode: config.proxyMode ?? config.proxy_mode,
    }, env);
  } catch {
    emit({ type: 'error', code: 'invalid_proxy', message: 'Invalid proxy configuration' });
    return { ok: false };
  }

  const resolved = resolveOAuthProvider(config.provider, config, env);
  if (resolved.error) {
    emit({ type: 'error', ...resolved.error });
    return { ok: false, error: resolved.error };
  }
  const { canonical, oauth } = resolved;

  if (config.action === 'refresh') {
    const creds = config.credentials ?? config.oauth ?? config.oauthCredentials;
    if (!creds || typeof creds !== 'object' || !creds.refresh) {
      emit({ type: 'error', code: 'invalid_configuration', message: 'Refresh token credentials required' });
      return { ok: false };
    }
    try {
      const updated = await oauth.refresh({ type: 'oauth', ...creds }, signal);
      emit({ type: 'credentials', provider: canonical, credentials: updated });
      return { ok: true, provider: canonical, credentials: updated };
    } catch (err) {
      emit({ type: 'error', code: 'refresh_failed', message: sanitizeErrorMessage(err) });
      return { ok: false };
    }
  }

  const deviceId = typeof config.deviceId === 'string' && config.deviceId.trim()
    ? config.deviceId.trim()
    : randomUUID();
  const agentName = typeof config.agentName === 'string' && config.agentName.trim()
    ? config.agentName.trim()
    : 'MemoWeave';

  const interaction = {
    signal,
    notify(event) {
      if (!event || typeof event !== 'object') return;
      if (event.type === 'auth_url') {
        emit({ type: 'auth_url', url: event.url, ...(event.instructions ? { instructions: event.instructions } : {}) });
      } else if (event.type === 'device_code') {
        emit({
          type: 'device_code',
          userCode: event.userCode,
          verificationUri: event.verificationUri,
          ...(event.expiresInSeconds != null ? { expiresIn: event.expiresInSeconds } : {}),
          ...(event.intervalSeconds != null ? { interval: event.intervalSeconds } : {}),
        });
      } else if (event.type === 'info') {
        emit({ type: 'info', message: event.message, ...(Array.isArray(event.links) ? { links: event.links } : {}) });
      } else if (event.type === 'progress') {
        emit({ type: 'progress', message: event.message });
      }
    },
    async prompt(p) {
      if (p.type === 'select' && typeof config.method === 'string' && config.method) {
        if (p.options?.some(o => o.id === config.method)) return config.method;
      }
      if (p.type === 'text' && config.domain !== undefined && canonical === 'github-copilot') {
        return String(config.domain ?? '');
      }
      emit({
        type: 'prompt_code',
        promptType: p.type,
        message: p.message,
        ...(p.placeholder !== undefined ? { placeholder: p.placeholder } : {}),
        ...(Array.isArray(p.options) ? { options: p.options } : {}),
      });
      if (typeof io.readInput !== 'function') {
        return await new Promise((_, reject) => {
          const onAbort = () => reject(new Error('Prompt aborted'));
          if (p.signal?.aborted || signal.aborted) return onAbort();
          p.signal?.addEventListener('abort', onAbort, { once: true });
          signal.addEventListener('abort', onAbort, { once: true });
        });
      }
      return await io.readInput(p, signal);
    },
  };

  try {
    const credentials = await oauth.login(interaction, { getDeviceId: () => deviceId, agentName });
    emit({ type: 'credentials', provider: canonical, credentials });
    return { ok: true, provider: canonical, credentials };
  } catch (err) {
    const aborted = signal.aborted;
    emit({
      type: 'error',
      code: aborted ? 'cancelled' : 'oauth_failed',
      message: aborted ? 'Login cancelled' : sanitizeErrorMessage(err),
    });
    return { ok: false };
  }
}

function runCli() {
  const controller = new AbortController();
  let buf = '';
  let configResolved = false;
  let stdinClosed = false;
  let finished = false;
  const queuedLines = [];
  let waitingPrompt = null;

  const emit = (obj) => {
    if (finished) return;
    process.stdout.write(JSON.stringify(obj) + '\n');
  };
  const shutdown = (code) => {
    if (finished) return;
    finished = true;
    process.stdin.destroy();
    process.stdout.end(() => process.exit(code));
  };
  const cancel = () => {
    if (!controller.signal.aborted) controller.abort(new Error('Login cancelled'));
    if (waitingPrompt) {
      const w = waitingPrompt;
      waitingPrompt = null;
      w.reject(new Error('Login cancelled'));
    }
  };
  process.on('SIGTERM', cancel);
  process.on('SIGINT', cancel);

  function parseAnswer(line) {
    const trimmed = line.trim();
    if (trimmed.startsWith('{')) {
      try {
        const msg = JSON.parse(trimmed);
        if (msg?.type === 'cancel') return { cancel: true };
        if (msg && typeof msg === 'object') {
          const val = msg.value ?? msg.code ?? msg.input ?? msg.text ?? '';
          return { value: String(val) };
        }
      } catch { /* treat as raw line */ }
    }
    return { value: trimmed };
  }

  function deliverLine(line) {
    const parsed = parseAnswer(line);
    if (parsed.cancel) { cancel(); return; }
    if (waitingPrompt) {
      const w = waitingPrompt;
      waitingPrompt = null;
      w.resolve(parsed.value);
    } else {
      queuedLines.push(parsed.value);
    }
  }

  function readInput(prompt, overallSignal) {
    if (queuedLines.length > 0) return Promise.resolve(queuedLines.shift());
    if (stdinClosed && prompt.type !== 'manual_code') {
      return Promise.reject(new Error('Interactive input required but stdin is closed'));
    }
    return new Promise((resolve, reject) => {
      const cleanup = () => {
        prompt.signal?.removeEventListener('abort', onAbort);
        overallSignal.removeEventListener('abort', onAbort);
        if (waitingPrompt?.resolve === finishResolve) waitingPrompt = null;
      };
      const onAbort = () => { cleanup(); reject(new Error('Prompt aborted')); };
      const finishResolve = (val) => { cleanup(); resolve(val); };
      const finishReject = (err) => { cleanup(); reject(err); };
      if (prompt.signal?.aborted || overallSignal.aborted) return onAbort();
      waitingPrompt = { type: prompt.type, resolve: finishResolve, reject: finishReject };
      prompt.signal?.addEventListener('abort', onAbort, { once: true });
      overallSignal.addEventListener('abort', onAbort, { once: true });
    });
  }

  async function startWithRawConfig(raw) {
    configResolved = true;
    let config;
    try {
      config = JSON.parse(raw);
    } catch {
      emit({ type: 'error', code: 'invalid_configuration', message: 'Invalid JSON configuration on stdin' });
      shutdown(1);
      return;
    }
    const res = await runOAuth(config, { emit, signal: controller.signal, readInput });
    shutdown(res.ok ? 0 : (controller.signal.aborted ? 0 : 1));
  }

  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (chunk) => {
    buf += chunk;
    if (Buffer.byteLength(buf) > 131072) {
      emit({ type: 'error', code: 'message_too_large', message: 'Input exceeds limit' });
      shutdown(1);
      return;
    }
    for (;;) {
      const nl = buf.indexOf('\n');
      if (nl < 0) break;
      const line = buf.slice(0, nl);
      buf = buf.slice(nl + 1);
      if (!configResolved) {
        if (!line.trim()) continue;
        void startWithRawConfig(line);
      } else if (line.length > 0 || (waitingPrompt && waitingPrompt.type === 'text')) {
        deliverLine(line);
      }
    }
  });
  process.stdin.on('end', () => {
    stdinClosed = true;
    if (!configResolved) {
      if (buf.trim()) void startWithRawConfig(buf);
      else {
        emit({ type: 'error', code: 'invalid_configuration', message: 'Empty stdin configuration' });
        shutdown(1);
      }
      return;
    }
    if (buf.trim()) { deliverLine(buf); buf = ''; }
    if (waitingPrompt && waitingPrompt.type !== 'manual_code') {
      const w = waitingPrompt;
      waitingPrompt = null;
      w.reject(new Error('Interactive input required but stdin is closed'));
    }
  });
  process.stdin.on('error', () => { stdinClosed = true; });
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  runCli();
}
