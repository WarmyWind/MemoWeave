import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import {
  detectLocalAuth,
  findAdcPath,
  findCatalogModel,
  findCatalogProvider,
  listProviders,
  normalizeModelId,
  normalizeProviderId,
  OFFICIAL_OAUTH_FLOW_IDS,
  parseGoogleAiUltraClient,
  PI_VERSION,
  readPiCliAuth,
} from '../catalog.mjs';
import {
  configureProxy,
  parseWindowsProxyServer,
  redactProxyUrl,
  resetProxy,
  resolveProxyConfig,
  shouldBypassProxy,
} from '../proxy.mjs';

test('catalog lists all 44 official pi-ai@1.10.0 providers, 10 OAuth providers, and 2 custom adapters', () => {
  const cat = listProviders();
  assert.equal(cat.pi_version, PI_VERSION);
  assert.equal(cat.providers.length, 46);
  const oauthIds = cat.oauthProviders.map(o => o.id).sort();
  assert.deepEqual(oauthIds, [...OFFICIAL_OAUTH_FLOW_IDS].sort());
  const ultra = findCatalogProvider('google-ai-ultra');
  assert.ok(ultra);
  assert.equal(ultra.requiresClientCredentials, true);
  assert.equal(ultra.oauth.requiresClientCredentials, true);
  assert.deepEqual(ultra.authMethods, ['oauth']);
  assert.deepEqual(
    ultra.models.map(m => m.id).sort(),
    ['gemini-3.5-flash-lite', 'gemini-4-carbon', 'gemini-4-hydrogen', 'gemini-4-neon'],
  );
  for (const m of ultra.models) {
    assert.equal(m.api, 'google-interactions');
    assert.equal(m.reasoning, true);
    assert.deepEqual(m.input, ['text', 'image']);
    assert.equal(m.supportsImage, true);
  }
  const vertex = findCatalogProvider('google-vertex');
  assert.ok(vertex);
  assert.deepEqual(vertex.authMethods, ['gcloud', 'adc', 'service-account', 'api-key']);
  assert.ok(findCatalogModel('google-vertex', 'gemini-4-neon'));
  assert.ok(findCatalogModel('google-vertex', 'chat:gemini-4-neon'));
  assert.ok(findCatalogModel('google-ai-ultra', 'chat:gemini-4-neon'));
  assert.equal(normalizeModelId('chat:gemini-4-neon'), 'gemini-4-neon');
  assert.equal(normalizeModelId('gemini-4-neon'), 'gemini-4-neon');
  assert.equal(normalizeProviderId('openai-chatgpt'), 'openai');
  assert.ok(findCatalogProvider('openai_compatible'));
  assert.ok(findCatalogProvider('anthropic_messages'));
});

test('parseGoogleAiUltraClient accepts config, JSON env, and id:secret env', () => {
  assert.equal(parseGoogleAiUltraClient({}, {}), null);
  assert.deepEqual(
    parseGoogleAiUltraClient({ clientId: 'cid', clientSecret: 'csec' }, {}),
    { clientId: 'cid', clientSecret: 'csec' },
  );
  assert.deepEqual(
    parseGoogleAiUltraClient({}, { PI_GOOGLE_AI_ULTRA_CLIENT: '{"client_id":"j1","client_secret":"j2"}' }),
    { clientId: 'j1', clientSecret: 'j2' },
  );
  assert.deepEqual(
    parseGoogleAiUltraClient({}, { PI_GOOGLE_AI_ULTRA_CLIENT: 'p1:p2' }),
    { clientId: 'p1', clientSecret: 'p2' },
  );
});

test('detectLocalAuth exposes zero secret values and readPiCliAuth imports ~/.pi/agent/auth.json', () => {
  const tmp = mkdtempSync(path.join(os.tmpdir(), 'mw-auth-'));
  try {
    const piDir = path.join(tmp, '.pi', 'agent');
    mkdirSync(piDir, { recursive: true });
    const piAuth = path.join(piDir, 'auth.json');
    const fixture = {
      'google-ai-ultra': {
        type: 'oauth',
        access: 'secret-access-canary-xyz',
        refresh: 'secret-refresh-canary-xyz',
        expires: Date.now() + 3600_000,
        dpopKey: { kty: 'EC', crv: 'P-256', x: 'x1', y: 'y1', d: 'secret-dpop-d-canary' },
        dpopNonce: 'nonce-1',
      },
      openai: { type: 'api_key', key: 'sk-secret-canary-xyz' },
    };
    writeFileSync(piAuth, JSON.stringify(fixture));
    const appData = path.join(tmp, 'AppData', 'Roaming');
    mkdirSync(path.join(appData, 'gcloud'), { recursive: true });
    const adcFile = path.join(appData, 'gcloud', 'application_default_credentials.json');
    writeFileSync(adcFile, '{"type":"authorized_user"}');
    const env = { USERPROFILE: tmp, APPDATA: appData, GEMINI_API_KEY: 'secret-gemini-canary' };
    const detected = detectLocalAuth({ env, gcloudPath: null });
    const serialized = JSON.stringify(detected);
    assert.ok(!serialized.includes('canary'));
    assert.equal(detected.envVars.GEMINI_API_KEY, true);
    assert.equal(detected.envVars.OPENAI_API_KEY, false);
    assert.equal(detected.adc.exists, true);
    assert.equal(detected.adc.windowsExists, true);
    assert.equal(findAdcPath(env), adcFile);
    assert.equal(detected.piCliAuth.exists, true);
    assert.deepEqual(detected.piCliAuth.providers.sort(), ['google-ai-ultra', 'openai']);
    const imported = readPiCliAuth({ env });
    assert.equal(imported.exists, true);
    assert.equal(imported.credentials['google-ai-ultra'].dpopNonce, 'nonce-1');
    assert.equal(imported.credentials['google-ai-ultra'].dpopKey.d, 'secret-dpop-d-canary');
    assert.equal(readPiCliAuth({ env: { USERPROFILE: path.join(tmp, 'missing') } }).exists, false);
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
});

test('proxy helpers bypass loopback, parse Windows proxy, and route external HTTP via proxy', async () => {
  assert.equal(shouldBypassProxy('127.0.0.1'), true);
  assert.equal(shouldBypassProxy('localhost'), true);
  assert.equal(shouldBypassProxy('::1'), true);
  assert.equal(shouldBypassProxy('[::1]'), true);
  assert.equal(shouldBypassProxy('generativelanguage.googleapis.com'), false);
  assert.equal(shouldBypassProxy('internal.corp', '', ['corp']), true);
  assert.equal(redactProxyUrl('http://user:pass@127.0.0.1:7890'), 'http://127.0.0.1:7890');
  assert.equal(parseWindowsProxyServer('127.0.0.1:7890').httpsProxy, 'http://127.0.0.1:7890');
  assert.equal(parseWindowsProxyServer('http=127.0.0.1:8080;https=127.0.0.1:8443').httpsProxy, 'http://127.0.0.1:8443');
  assert.equal(resolveProxyConfig({ proxyMode: 'off' }, { HTTPS_PROXY: 'http://127.0.0.1:7890' }).mode, 'off');
  assert.equal(resolveProxyConfig({ proxyUrl: 'http://127.0.0.1:7890' }, {}).mode, 'explicit');
  assert.equal(resolveProxyConfig({ proxyMode: 'auto', readSystemProxy: () => null, readGcloudProxy: () => ({ httpProxy: 'http://127.0.0.1:9000', httpsProxy: 'http://127.0.0.1:9000', noProxy: [] }) }, {}).mode, 'auto-gcloud');

  let proxiedTarget = null;
  let directHits = 0;
  const proxySrv = http.createServer((req, res) => { proxiedTarget = req.url; res.writeHead(200); res.end('via-proxy'); });
  proxySrv.on('connect', (req, sock) => {
    proxiedTarget = req.url;
    sock.write('HTTP/1.1 200 Connection Established\r\n\r\n');
    sock.once('data', () => {
      sock.end('HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nvia-proxy');
    });
  });
  const directSrv = http.createServer((req, res) => { directHits++; res.writeHead(200); res.end('direct'); });
  await new Promise(r => proxySrv.listen(0, '127.0.0.1', r));
  await new Promise(r => directSrv.listen(0, '127.0.0.1', r));
  try {
    const fakeEnv = {};
    configureProxy({ proxyUrl: `http://127.0.0.1:${proxySrv.address().port}` }, fakeEnv);
    assert.ok(fakeEnv.HTTPS_PROXY.includes(String(proxySrv.address().port)));
    assert.ok(fakeEnv.NO_PROXY.includes('127.0.0.1'));
    const r1 = await fetch('http://example.invalid/test');
    assert.equal(await r1.text(), 'via-proxy');
    assert.equal(proxiedTarget, 'example.invalid:80');
    const r2 = await fetch(`http://127.0.0.1:${directSrv.address().port}/ping`);
    assert.equal(await r2.text(), 'direct');
    assert.equal(directHits, 1);
  } finally {
    resetProxy();
    proxySrv.closeAllConnections();
    directSrv.closeAllConnections();
    await new Promise(r => proxySrv.close(r));
    await new Promise(r => directSrv.close(r));
  }
});
