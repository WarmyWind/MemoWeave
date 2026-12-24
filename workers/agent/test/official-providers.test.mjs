import assert from 'node:assert/strict';
import http from 'node:http';
import { test } from 'node:test';
import {
  clearGcloudTokenCache,
  configuredModel,
  validateConfiguration,
} from '../model-routing.mjs';
import { probe } from '../probe.mjs';

async function withServer(handler, fn) {
  const srv = http.createServer(handler);
  await new Promise(r => srv.listen(0, '127.0.0.1', r));
  try {
    await fn(srv.address().port);
  } finally {
    srv.closeAllConnections();
    await new Promise(r => srv.close(r));
  }
}

function sendInteractionsSse(res, text) {
  res.writeHead(200, { 'content-type': 'text/event-stream' });
  const events = [
    { event_type: 'step.start', index: 0, step: { type: 'thought' } },
    { event_type: 'step.delta', index: 0, delta: { type: 'thought_summary', content: { type: 'text', text: 'thinking' } } },
    { event_type: 'step.stop', index: 0 },
    { event_type: 'step.start', index: 1, step: { type: 'model_output' } },
    { event_type: 'step.delta', index: 1, delta: { type: 'text', text } },
    { event_type: 'step.stop', index: 1 },
    { event_type: 'interaction.completed', interaction: { id: 'int-1', status: 'completed', usage: { total_input_tokens: 5, total_output_tokens: 2, total_thought_tokens: 10, total_tokens: 17 } } },
  ];
  res.end(events.map(e => `data: ${JSON.stringify(e)}\n\n`).join('') + 'data: [DONE]\n\n');
}

function sendGeminiSse(res, text) {
  res.writeHead(200, { 'content-type': 'text/event-stream' });
  const chunk = {
    responseId: 'resp-1',
    candidates: [{ content: { role: 'model', parts: [{ text }] }, finishReason: 'STOP' }],
    usageMetadata: { promptTokenCount: 5, candidatesTokenCount: 2, totalTokenCount: 7 },
  };
  res.end(`data: ${JSON.stringify(chunk)}\n\n`);
}

test('google-ai-ultra requires client credentials when unconfigured and reports structured error', async () => {
  const prev = process.env.PI_GOOGLE_AI_ULTRA_CLIENT;
  delete process.env.PI_GOOGLE_AI_ULTRA_CLIENT;
  try {
    const res = await probe({ schema_version: 1, provider: 'google-ai-ultra', model: 'gemini-4-neon' });
    assert.equal(res.state, 'failed');
    assert.equal(res.code, 'client_credentials_required');
    assert.equal(res.requiresClientCredentials, true);
    assert.equal(res.requests, 0);
    assert.ok(res.message.includes('clientId'));
  } finally {
    if (prev !== undefined) process.env.PI_GOOGLE_AI_ULTRA_CLIENT = prev;
  }
});

test('google-ai-ultra probes google-interactions, normalizes chat: prefix, and clamps reasoning', async () => {
  let seen = null;
  await withServer(async (req, res) => {
    let raw = '';
    for await (const chunk of req) raw += chunk;
    seen = { url: req.url, auth: req.headers.authorization, body: JSON.parse(raw) };
    sendInteractionsSse(res, 'OK');
  }, async (port) => {
    const r = await probe({
      schema_version: 1,
      provider: 'google-ai-ultra',
      model: 'chat:gemini-4-neon',
      route: 'loopback',
      baseUrl: `http://127.0.0.1:${port}/v1beta`,
      clientId: 'test-client-id',
      clientSecret: 'test-client-secret-canary',
      oauth: {
        type: 'oauth',
        access: 'ya29-test-access-canary',
        refresh: '1//test-refresh-canary',
        expires: Date.now() + 3600_000,
      },
    });
    assert.equal(r.state, 'connected', JSON.stringify(r));
    assert.equal(r.pi_version, '1.10.0');
    assert.equal(r.modelId, 'gemini-4-neon');
    assert.equal(r.resolvedApi, 'google-interactions');
    assert.equal(r.supportsImage, true);
    assert.equal(r.replyPreview, 'OK');
    assert.ok(!JSON.stringify(r).includes('canary'));
    assert.equal(seen.url, '/v1beta/interactions:createPerUserQuota');
    assert.equal(seen.auth, 'Bearer ya29-test-access-canary');
    assert.equal(seen.body.model, 'gemini-4-neon');
    assert.equal(seen.body.generation_config.max_output_tokens, 512);
    assert.equal(seen.body.generation_config.thinking_level, 'low');
  });
});

test('google-ai-ultra refreshes expired OAuth token via DPoP and preserves dpopKey/dpopNonce', async () => {
  const { privateKey } = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign']);
  const { kty, crv, x, y, d } = await crypto.subtle.exportKey('jwk', privateKey);
  const dpopKey = { kty, crv, x, y, d };
  const origFetch = globalThis.fetch;
  let tokenCalls = 0;
  let refreshed = null;
  globalThis.fetch = async (input, init) => {
    const url = typeof input === 'string' ? input : input.url;
    if (url === 'https://oauth2.googleapis.com/token') {
      tokenCalls++;
      assert.ok(init.headers.DPoP);
      return new Response(JSON.stringify({ access_token: 'ya29-fresh-token', expires_in: 3600 }), {
        status: 200,
        headers: { 'content-type': 'application/json', 'dpop-nonce': 'nonce-new-42' },
      });
    }
    return origFetch(input, init);
  };
  try {
    await withServer(async (req, res) => {
      assert.equal(req.headers.authorization, 'Bearer ya29-fresh-token');
      sendInteractionsSse(res, 'OK refreshed');
    }, async (port) => {
      const r = await probe({
        schema_version: 1,
        provider: 'google-ai-ultra',
        model: 'gemini-4-neon',
        route: 'loopback',
        baseUrl: `http://127.0.0.1:${port}/v1beta`,
        clientId: 'cid-1',
        clientSecret: 'csec-1',
        oauth: { type: 'oauth', access: 'expired-tok', refresh: 'ref-1', expires: Date.now() - 1000, dpopKey },
      }, { onCredentialsRefreshed: (p, creds) => { refreshed = { p, creds }; } });
      assert.equal(r.state, 'connected', JSON.stringify(r));
      assert.equal(tokenCalls, 1);
      assert.equal(refreshed.p, 'google-ai-ultra');
      assert.equal(refreshed.creds.access, 'ya29-fresh-token');
      assert.equal(refreshed.creds.dpopNonce, 'nonce-new-42');
      assert.deepEqual(refreshed.creds.dpopKey, dpopKey);
    });
  } finally {
    globalThis.fetch = origFetch;
  }
});

test('google-vertex gcloud caches token, sends Bearer + x-goog-user-project, and strips x-goog-api-key', async () => {
  clearGcloudTokenCache();
  let tokenFetches = 0;
  let lastHeaders = null;
  let lastBody = null;
  await withServer(async (req, res) => {
    lastHeaders = req.headers;
    let raw = '';
    for await (const chunk of req) raw += chunk;
    lastBody = JSON.parse(raw);
    sendGeminiSse(res, 'OK');
  }, async (port) => {
    const cfg = {
      schema_version: 1,
      provider: 'google-vertex',
      model: 'chat:gemini-4-neon',
      authMode: 'gcloud',
      project: 'demo-proj',
      location: 'global',
      route: 'loopback',
      baseUrl: `http://127.0.0.1:${port}/v1/projects/demo-proj/locations/global`,
    };
    const provider = async () => { tokenFetches++; return 'gcloud-tok-canary-123'; };
    const r1 = await probe(cfg, { gcloudTokenProvider: provider });
    const r2 = await probe(cfg, { gcloudTokenProvider: provider });
    assert.equal(r1.state, 'connected', JSON.stringify(r1));
    assert.equal(r2.state, 'connected', JSON.stringify(r2));
    assert.equal(tokenFetches, 1);
    assert.equal(r1.modelId, 'gemini-4-neon');
    assert.equal(r1.resolvedApi, 'google-vertex');
    assert.equal(lastHeaders.authorization, 'Bearer gcloud-tok-canary-123');
    assert.equal(lastHeaders['x-goog-user-project'], 'demo-proj');
    assert.equal(lastHeaders['x-goog-api-key'], undefined);
    assert.equal(lastBody.generationConfig.maxOutputTokens, 512);
    assert.ok(!JSON.stringify(r1).includes('canary'));
  });
  clearGcloudTokenCache();
});

test('google API key, vertex auth validation, bedrock config, and custom model fallback work cleanly', async () => {
  await withServer(async (req, res) => {
    assert.equal(req.headers['x-goog-api-key'], 'AIza-test-canary');
    sendGeminiSse(res, 'OK');
  }, async (port) => {
    const r = await probe({
      schema_version: 1,
      provider: 'google',
      model: 'gemini-3-flash-preview',
      route: 'loopback',
      baseUrl: `http://127.0.0.1:${port}/v1beta`,
      apiKey: 'AIza-test-canary',
    });
    assert.equal(r.state, 'connected', JSON.stringify(r));
    assert.ok(!JSON.stringify(r).includes('canary'));
  });
  assert.equal((await probe({ schema_version: 1, provider: 'google-vertex', model: 'gemini-4-neon', authMode: 'gcloud' })).code, 'invalid_configuration');
  assert.equal((await probe({ schema_version: 1, provider: 'google-vertex', model: 'gemini-4-neon', authMode: 'api-key' })).code, 'credential_required');
  assert.ok(validateConfiguration({ provider: 'amazon-bedrock', model: 'anthropic.claude-sonnet-4', region: 'us-west-2', authMode: 'profile', awsProfile: 'dev' }));
  const custom = configuredModel({ provider: 'google-vertex', model: 'chat:gemini-custom-preview', supportsImage: true });
  assert.equal(custom.id, 'gemini-custom-preview');
  assert.equal(custom.api, 'google-vertex');
  assert.deepEqual(custom.input, ['text', 'image']);
  assert.throws(() => validateConfiguration({ provider: 'openai_codex', model: 'gpt-5' }));
  assert.ok(validateConfiguration({ provider: 'openai-codex', model: 'gpt-5.4' }));
  assert.ok(validateConfiguration({ provider: 'openai-chatgpt', model: 'gpt-5.4' }));
});
