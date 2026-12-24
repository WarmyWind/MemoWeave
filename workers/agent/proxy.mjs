// Global fetch proxy & env configuration with loopback bypass (Node 22 + undici).
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Agent, Dispatcher, ProxyAgent, setGlobalDispatcher } from 'undici';

const LOOPBACK_HOSTS = new Set(['127.0.0.1', 'localhost', '::1', '[::1]', '0.0.0.0']);
const DEFAULT_NO_PROXY = ['127.0.0.1', 'localhost', '::1'];
let activeDispatcher = null;
let currentState = { mode: 'off', httpProxy: null, httpsProxy: null, noProxy: [...DEFAULT_NO_PROXY] };

function stripBrackets(host) {
  return host.startsWith('[') && host.endsWith(']') ? host.slice(1, -1) : host;
}

export function normalizeProxyUrl(raw, fallbackScheme = 'http') {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed || /[\x00-\x1f\x7f]/.test(trimmed)) return null;
  const candidate = trimmed.includes('://') ? trimmed : `${fallbackScheme}://${trimmed}`;
  try {
    const u = new URL(candidate);
    if (u.protocol !== 'http:' && u.protocol !== 'https:') return null;
    if (!u.hostname || u.port === '0') return null;
    return u.href.replace(/\/$/, '');
  } catch {
    return null;
  }
}

export function redactProxyUrl(raw) {
  if (!raw) return null;
  try {
    const u = new URL(raw);
    if (u.username || u.password) {
      u.username = '';
      u.password = '';
    }
    return u.href.replace(/\/$/, '');
  } catch {
    return null;
  }
}

export function parseNoProxy(raw) {
  const set = new Set(DEFAULT_NO_PROXY);
  if (typeof raw === 'string') {
    for (const part of raw.split(/[;,\s]+/)) {
      const item = part.trim().toLowerCase();
      if (!item || item === '<local>') continue;
      set.add(stripBrackets(item));
    }
  }
  return [...set];
}

export function shouldBypassProxy(hostname, port = '', noProxyList = DEFAULT_NO_PROXY) {
  const host = stripBrackets(String(hostname || '').trim().toLowerCase());
  if (!host) return true;
  if (LOOPBACK_HOSTS.has(host) || host.startsWith('127.')) return true;
  for (const entry of noProxyList) {
    if (entry === '*') return true;
    const [rawDomain, rawPort] = entry.includes(':') && !entry.includes('::') ? entry.split(':') : [entry, ''];
    if (rawPort && String(port || '') && rawPort !== String(port)) continue;
    const domain = rawDomain.replace(/^\*\./, '').replace(/^[.*]/, '');
    if (!domain) continue;
    if (host === domain || host.endsWith(`.${domain}`)) return true;
  }
  return false;
}

export function parseWindowsProxyServer(server, override = '') {
  if (typeof server !== 'string' || !server.trim()) return null;
  const trimmed = server.trim();
  let httpProxy = null;
  let httpsProxy = null;
  if (trimmed.includes('=')) {
    for (const part of trimmed.split(';')) {
      const idx = part.indexOf('=');
      if (idx < 0) continue;
      const key = part.slice(0, idx).trim().toLowerCase();
      const val = part.slice(idx + 1).trim();
      if (key === 'http') httpProxy = normalizeProxyUrl(val, 'http');
      if (key === 'https') httpsProxy = normalizeProxyUrl(val, 'http');
    }
    if (!httpsProxy && httpProxy) httpsProxy = httpProxy;
    if (!httpProxy && httpsProxy) httpProxy = httpsProxy;
  } else {
    httpProxy = normalizeProxyUrl(trimmed, 'http');
    httpsProxy = httpProxy;
  }
  if (!httpProxy && !httpsProxy) return null;
  return { httpProxy, httpsProxy, noProxy: parseNoProxy(override) };
}

export function readWindowsSystemProxy() {
  if (process.platform !== 'win32') return null;
  try {
    const key = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings';
    const out = execFileSync('reg.exe', ['query', key], {
      encoding: 'utf8',
      timeout: 1500,
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    const enabled = /ProxyEnable\s+REG_DWORD\s+0x([0-9a-f]+)/i.exec(out);
    if (!enabled || Number.parseInt(enabled[1], 16) === 0) return null;
    const server = /ProxyServer\s+REG_SZ\s+([^\r\n]+)/i.exec(out)?.[1]?.trim();
    const override = /ProxyOverride\s+REG_SZ\s+([^\r\n]+)/i.exec(out)?.[1]?.trim() || '';
    return parseWindowsProxyServer(server, override);
  } catch {
    return null;
  }
}

export function readGcloudProxy(env = process.env) {
  const dirs = [];
  if (env.CLOUDSDK_CONFIG) dirs.push(env.CLOUDSDK_CONFIG);
  if (env.APPDATA) dirs.push(path.join(env.APPDATA, 'gcloud'));
  const home = env.USERPROFILE || env.HOME || os.homedir();
  if (home) dirs.push(path.join(home, '.config', 'gcloud'));
  for (const dir of dirs) {
    try {
      const activeFile = path.join(dir, 'active_config');
      const name = existsSync(activeFile) ? readFileSync(activeFile, 'utf8').trim() || 'default' : 'default';
      const cfgFile = path.join(dir, 'configurations', `config_${name}`);
      if (!existsSync(cfgFile)) continue;
      const lines = readFileSync(cfgFile, 'utf8').split(/\r?\n/);
      let inProxy = false;
      const vals = {};
      for (const line of lines) {
        const t = line.trim();
        if (!t || t.startsWith('#') || t.startsWith(';')) continue;
        if (t.startsWith('[') && t.endsWith(']')) { inProxy = t.slice(1, -1).trim() === 'proxy'; continue; }
        if (!inProxy) continue;
        const eq = t.indexOf('=');
        if (eq > 0) vals[t.slice(0, eq).trim()] = t.slice(eq + 1).trim();
      }
      if (!vals.address) continue;
      const type = (vals.type || 'http').toLowerCase();
      if (type !== 'http' && type !== 'http_no_tunnel' && type !== 'https') continue;
      const scheme = type === 'https' ? 'https' : 'http';
      const port = vals.port ? `:${vals.port}` : '';
      const url = normalizeProxyUrl(`${scheme}://${vals.address}${port}`);
      if (url) return { httpProxy: url, httpsProxy: url, noProxy: [...DEFAULT_NO_PROXY] };
    } catch { /* ignore unreadable config */ }
  }
  return null;
}

export function resolveProxyConfig(options = {}, env = process.env) {
  const rawMode = (options.proxyMode ?? options.proxy_mode ?? '').toString().trim().toLowerCase();
  const explicitRaw = options.proxyUrl ?? options.proxy_url;
  const baseNoProxy = parseNoProxy(env.NO_PROXY || env.no_proxy || '');

  if (rawMode === 'off' || rawMode === 'none' || rawMode === 'direct') {
    return { mode: 'off', httpProxy: null, httpsProxy: null, noProxy: baseNoProxy };
  }
  if (explicitRaw) {
    const url = normalizeProxyUrl(explicitRaw);
    if (!url) throw new Error('invalid_proxy_url');
    return { mode: 'explicit', httpProxy: url, httpsProxy: url, noProxy: baseNoProxy };
  }
  if (rawMode === 'explicit') {
    return { mode: 'off', httpProxy: null, httpsProxy: null, noProxy: baseNoProxy };
  }
  const envHttps = normalizeProxyUrl(env.HTTPS_PROXY || env.https_proxy || env.ALL_PROXY || env.all_proxy || '');
  const envHttp = normalizeProxyUrl(env.HTTP_PROXY || env.http_proxy || env.ALL_PROXY || env.all_proxy || '');
  if (envHttps || envHttp) {
    return { mode: 'env', httpProxy: envHttp || envHttps, httpsProxy: envHttps || envHttp, noProxy: baseNoProxy };
  }
  if (rawMode === 'auto') {
    const win = options.readSystemProxy ? options.readSystemProxy() : readWindowsSystemProxy();
    if (win) return { mode: 'auto-system', httpProxy: win.httpProxy, httpsProxy: win.httpsProxy, noProxy: [...new Set([...baseNoProxy, ...win.noProxy])] };
    const gc = options.readGcloudProxy ? options.readGcloudProxy(env) : readGcloudProxy(env);
    if (gc) return { mode: 'auto-gcloud', httpProxy: gc.httpProxy, httpsProxy: gc.httpsProxy, noProxy: baseNoProxy };
  }
  return { mode: 'off', httpProxy: null, httpsProxy: null, noProxy: baseNoProxy };
}

class LoopbackBypassDispatcher extends Dispatcher {
  constructor(httpProxy, httpsProxy, noProxy) {
    super();
    this.direct = new Agent();
    this.httpAgent = httpProxy ? new ProxyAgent(httpProxy) : null;
    this.httpsAgent = httpsProxy ? (httpsProxy === httpProxy ? this.httpAgent : new ProxyAgent(httpsProxy)) : null;
    this.noProxy = noProxy;
  }
  dispatch(opts, handler) {
    let target;
    try { target = new URL(opts.origin); } catch { return this.direct.dispatch(opts, handler); }
    if (shouldBypassProxy(target.hostname, target.port, this.noProxy)) {
      return this.direct.dispatch(opts, handler);
    }
    const agent = target.protocol === 'http:' ? this.httpAgent : this.httpsAgent;
    return (agent || this.direct).dispatch(opts, handler);
  }
  async close() {
    const list = new Set([this.direct, this.httpAgent, this.httpsAgent].filter(Boolean));
    await Promise.allSettled([...list].map(a => a.close()));
  }
  async destroy(err) {
    const list = new Set([this.direct, this.httpAgent, this.httpsAgent].filter(Boolean));
    await Promise.allSettled([...list].map(a => a.destroy(err)));
  }
}

export function getProxyEnv(state = currentState) {
  const out = {};
  if (state.httpProxy) { out.HTTP_PROXY = state.httpProxy; out.http_proxy = state.httpProxy; }
  if (state.httpsProxy) { out.HTTPS_PROXY = state.httpsProxy; out.https_proxy = state.httpsProxy; }
  if (state.httpProxy || state.httpsProxy) {
    const np = [...new Set([...DEFAULT_NO_PROXY, ...(state.noProxy || [])])].join(',');
    out.NO_PROXY = np;
    out.no_proxy = np;
  }
  return out;
}

export function configureProxy(options = {}, env = process.env) {
  const resolved = resolveProxyConfig(options, env);
  const same = currentState.mode === resolved.mode
    && currentState.httpProxy === resolved.httpProxy
    && currentState.httpsProxy === resolved.httpsProxy
    && currentState.noProxy.join(',') === resolved.noProxy.join(',');
  if (same && activeDispatcher) {
    return { mode: currentState.mode, httpProxy: redactProxyUrl(currentState.httpProxy), httpsProxy: redactProxyUrl(currentState.httpsProxy), noProxy: currentState.noProxy };
  }
  const previous = activeDispatcher;
  if (resolved.httpProxy || resolved.httpsProxy) {
    activeDispatcher = new LoopbackBypassDispatcher(resolved.httpProxy, resolved.httpsProxy, resolved.noProxy);
    setGlobalDispatcher(activeDispatcher);
    if (options.exportEnv !== false) Object.assign(env, getProxyEnv(resolved));
  } else if (options.proxyMode || options.proxy_mode || previous) {
    activeDispatcher = new Agent();
    setGlobalDispatcher(activeDispatcher);
    if (options.exportEnv !== false && (options.proxyMode === 'off' || options.proxyMode === 'none' || options.proxyMode === 'direct' || options.proxy_mode === 'off' || options.proxy_mode === 'none' || options.proxy_mode === 'direct')) {
      for (const k of ['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy']) delete env[k];
    }
  }
  currentState = resolved;
  if (previous) void previous.close().catch(() => {});
  return { mode: resolved.mode, httpProxy: redactProxyUrl(resolved.httpProxy), httpsProxy: redactProxyUrl(resolved.httpsProxy), noProxy: resolved.noProxy };
}

export function resetProxy() {
  const previous = activeDispatcher;
  activeDispatcher = null;
  currentState = { mode: 'off', httpProxy: null, httpsProxy: null, noProxy: [...DEFAULT_NO_PROXY] };
  setGlobalDispatcher(new Agent());
  if (previous) void previous.close().catch(() => {});
}
