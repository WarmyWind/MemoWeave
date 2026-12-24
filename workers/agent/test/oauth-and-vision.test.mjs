import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { OFFICIAL_OAUTH_FLOW_IDS } from '../catalog.mjs';
import { sanitizeErrorMessage, SUPPORTED_OAUTH_PROVIDERS } from '../oauth.mjs';

const hostPath = fileURLToPath(new URL('../host.mjs', import.meta.url));
const oauthPath = fileURLToPath(new URL('../oauth.mjs', import.meta.url));
const probePath = fileURLToPath(new URL('../probe.mjs', import.meta.url));

async function wait(fn, ms = 8000) {
  const end = Date.now() + ms;
  while (!fn()) {
    assert.ok(Date.now() < end, 'test wait timed out');
    await new Promise(r => setTimeout(r, 15));
  }
}

function spawnNdjson(script, args = [], extraEnv = {}) {
  const child = spawn(process.execPath, [script, ...args], {
    windowsHide: true,
    stdio: ['pipe', 'pipe', 'pipe'],
    env: { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, TEMP: process.env.TEMP, ...extraEnv },
  });
  const events = [];
  const errors = [];
  let buf = '';
  child.stdout.on('data', b => {
    buf += b.toString('utf8');
    for (;;) {
      const nl = buf.indexOf('\n');
      if (nl < 0) break;
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      if (line) events.push(JSON.parse(line));
    }
  });
  child.stderr.on('data', b => errors.push(b.toString('utf8')));
  return { child, events, errors };
}

test('oauth.mjs covers all 10 official flows and sanitizes secrets in error messages', () => {
  for (const id of OFFICIAL_OAUTH_FLOW_IDS) {
    assert.ok(SUPPORTED_OAUTH_PROVIDERS.has(id), `missing ${id}`);
  }
  const clean = sanitizeErrorMessage('Failed with Bearer secretTok123 and refresh_token=abc&client_secret=xyz');
  assert.ok(!clean.includes('secretTok123'));
  assert.ok(!clean.includes('=abc'));
  assert.ok(!clean.includes('=xyz'));
});

test('oauth.mjs surfaces requiresClientCredentials when google-ai-ultra client is missing', async () => {
  const p = spawnNdjson(oauthPath);
  try {
    p.child.stdin.end(JSON.stringify({ provider: 'google-ai-ultra' }) + '\n');
    await wait(() => p.child.exitCode !== null);
    assert.equal(p.child.exitCode, 1);
    assert.deepEqual(p.errors, []);
    const err = p.events.find(e => e.type === 'error');
    assert.equal(err.code, 'client_credentials_required');
    assert.equal(err.requiresClientCredentials, true);
  } finally {
    p.child.kill();
  }
});

test('oauth.mjs forwards auth_url, Google Unpaid Services info notice, and prompt_code, then cancels cleanly', async () => {
  const p = spawnNdjson(oauthPath);
  try {
    p.child.stdin.write(JSON.stringify({
      provider: 'google-ai-ultra',
      clientId: 'test-desktop-client-id',
      clientSecret: 'test-desktop-client-secret-canary',
    }) + '\n');
    await wait(() => p.events.some(e => e.type === 'auth_url')
      && p.events.some(e => e.type === 'info')
      && p.events.some(e => e.type === 'prompt_code'));
    const authUrl = p.events.find(e => e.type === 'auth_url');
    assert.ok(authUrl.url.startsWith('https://accounts.google.com/o/oauth2/v2/auth?'));
    const info = p.events.find(e => e.type === 'info');
    assert.ok(info.message.includes('Unpaid Services'));
    assert.ok(info.links.some(l => l.url.includes('ai.google.dev')));
    assert.ok(!JSON.stringify(p.events).includes('canary'));
    p.child.stdin.write(JSON.stringify({ type: 'cancel' }) + '\n');
    await wait(() => p.child.exitCode !== null);
    assert.equal(p.child.exitCode, 0);
    assert.deepEqual(p.errors, []);
  } finally {
    p.child.kill();
  }
});

test('host.mjs emits pi_version 1.10.0, gates analyze_image on text-only models, and supports vision on google-ai-ultra', async () => {
  const h1 = spawnNdjson(hostPath);
  const s1 = randomUUID();
  try {
    await wait(() => h1.events.some(e => e.type === 'ready'));
    assert.equal(h1.events[0].pi_version, '1.10.0');
    h1.child.stdin.write(JSON.stringify({
      schema_version: 1, type: 'initialize', request_id: randomUUID(), session: s1,
      endpoint: 'http://127.0.0.1:19997/v1', model: 'text-only', tools: [],
    }) + '\n');
    await wait(() => h1.events.some(e => e.type === 'initialized'));
    assert.equal(h1.events.find(e => e.type === 'initialized').pi_version, '1.10.0');
    h1.child.stdin.write(JSON.stringify({
      type: 'analyze_image', id: 'img-blocked', imageBase64: 'iVBORw0KGgo=', prompt: 'Describe',
    }) + '\n');
    await wait(() => h1.events.some(e => e.type === 'error' && e.id === 'img-blocked'));
    assert.equal(h1.events.find(e => e.id === 'img-blocked').error_code, 'image_input_unsupported');
    assert.deepEqual(h1.errors, []);
  } finally {
    h1.child.kill();
  }

  const seenBodies = [];
  const srv = http.createServer(async (req, res) => {
    let raw = '';
    for await (const chunk of req) raw += chunk;
    seenBodies.push(JSON.parse(raw));
    res.writeHead(200, { 'content-type': 'text/event-stream' });
    const evs = [
      { event_type: 'step.start', index: 0, step: { type: 'model_output' } },
      { event_type: 'step.delta', index: 0, delta: { type: 'text', text: 'Q4 Revenue +28%' } },
      { event_type: 'step.stop', index: 0 },
      { event_type: 'interaction.completed', interaction: { id: 'int-v1', status: 'completed' } },
    ];
    res.end(evs.map(e => `data: ${JSON.stringify(e)}\n\n`).join('') + 'data: [DONE]\n\n');
  });
  await new Promise(r => srv.listen(0, '127.0.0.1', r));
  const tmp = mkdtempSync(path.join(os.tmpdir(), 'mw-img-'));
  const pngPath = path.join(tmp, 'sample.png');
  const tinyPng = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=', 'base64');
  writeFileSync(pngPath, tinyPng);
  const h2 = spawnNdjson(hostPath);
  const s2 = randomUUID();
  try {
    await wait(() => h2.events.some(e => e.type === 'ready'));
    h2.child.stdin.write(JSON.stringify({
      schema_version: 1, type: 'initialize', request_id: randomUUID(), session: s2,
      provider: 'google-ai-ultra', model: 'chat:gemini-4-neon', route: 'loopback',
      baseUrl: `http://127.0.0.1:${srv.address().port}/v1beta`,
      clientId: 'cid', clientSecret: 'csec',
      oauth: { type: 'oauth', access: 'ya29-tok', refresh: 'ref', expires: Date.now() + 3600_000 },
      tools: [],
    }) + '\n');
    await wait(() => h2.events.some(e => e.type === 'initialized'));
    assert.equal(h2.events.find(e => e.type === 'initialized').model, 'chat:gemini-4-neon');
    h2.child.stdin.write(JSON.stringify({
      type: 'analyze_image', id: 'img-path', imagePath: pngPath, prompt: 'Read the chart text.',
    }) + '\n');
    await wait(() => h2.events.some(e => e.type === 'analyze_image_result' && e.id === 'img-path'));
    const r1 = h2.events.find(e => e.id === 'img-path');
    assert.equal(r1.text, 'Q4 Revenue +28%');
    assert.equal(r1.modelId, 'gemini-4-neon');
    assert.equal(r1.provider, 'google-ai-ultra');
    const imgPart = seenBodies[0].input[0].content.find(c => c.type === 'image');
    assert.equal(imgPart.mime_type, 'image/png');
    assert.equal(imgPart.data, tinyPng.toString('base64'));
    h2.child.stdin.write(JSON.stringify({
      type: 'analyze_image', id: 'img-b64', imageBase64: `data:image/png;base64,${tinyPng.toString('base64')}`, prompt: 'Read again.',
    }) + '\n');
    await wait(() => h2.events.some(e => e.type === 'analyze_image_result' && e.id === 'img-b64'));
    assert.deepEqual(h2.errors, []);
  } finally {
    h2.child.kill();
    rmSync(tmp, { recursive: true, force: true });
    srv.closeAllConnections();
    await new Promise(r => srv.close(r));
  }
});

test('probe.mjs CLI --list-providers and --detect-auth exit 0 with clean JSON', async () => {
  const lp = spawnNdjson(probePath, ['--list-providers']);
  await wait(() => lp.child.exitCode !== null);
  assert.equal(lp.child.exitCode, 0);
  assert.equal(lp.events[0].providers.length, 46);
  const da = spawnNdjson(probePath, ['--detect-auth'], { GEMINI_API_KEY: 'secret-canary-do-not-print' });
  await wait(() => da.child.exitCode !== null);
  assert.equal(da.child.exitCode, 0);
  assert.equal(da.events[0].envVars.GEMINI_API_KEY, true);
  assert.ok(!JSON.stringify(da.events[0]).includes('secret-canary'));
});
