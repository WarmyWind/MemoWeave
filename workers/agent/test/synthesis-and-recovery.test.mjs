import {test} from 'node:test';
import assert from 'node:assert/strict';
import http from 'node:http';
import {spawn} from 'node:child_process';
import {randomUUID} from 'node:crypto';
import {fileURLToPath} from 'node:url';
import {configuredModel} from '../model-routing.mjs';
import {GOOGLE_AI_ULTRA_CLIENT_REASON} from '../catalog.mjs';

const host = fileURLToPath(new URL('../host.mjs', import.meta.url));
const pause = ms => new Promise(r => setTimeout(r, ms));
async function until(fn) {
  const at = Date.now();
  while (!fn()) { assert(Date.now() - at < 10000, 'timeout'); await pause(10); }
}
function open() {
  const child = spawn(process.execPath, [host], { windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'], env: { SystemRoot: process.env.SystemRoot } });
  const events = [], errors = [];
  let buf = '';
  child.stdout.on('data', b => { buf += b; for (;;) { const i = buf.indexOf('\n'); if (i < 0) break; events.push(JSON.parse(buf.slice(0, i))); buf = buf.slice(i + 1); } });
  child.stderr.on('data', b => errors.push(String(b)));
  const session = randomUUID();
  return {
    child, events, errors,
    send(type, fields = {}) { const id = fields.request_id || randomUUID(); child.stdin.write(JSON.stringify({ schema_version: 1, type, session, request_id: id, ...fields }) + '\n'); return id; },
    permit(e, allowed) { this.send('model_permit', { request_id: e.run, call_id: e.call_id, context_sha256: e.context_sha256, allowed }); },
  };
}
async function server(handler, fn) {
  const s = http.createServer(handler);
  await new Promise(r => s.listen(0, '127.0.0.1', r));
  try { await fn(s.address().port); } finally { s.closeAllConnections(); await new Promise(r => s.close(r)); }
}
function reply(res, delta, finish) {
  res.writeHead(200, { 'content-type': 'text/event-stream' });
  res.end('data: ' + JSON.stringify({ id: 'c', object: 'chat.completion.chunk', created: 0, model: 'fixture', choices: [{ index: 0, delta, finish_reason: null }] })
    + '\n\ndata: ' + JSON.stringify({ id: 'c', choices: [{ index: 0, delta: {}, finish_reason: finish }] })
    + '\n\ndata: [DONE]\n\n');
}
async function init(h, port, tools = []) {
  await until(() => h.events.some(e => e.type === 'ready'));
  h.send('initialize', { endpoint: `http://127.0.0.1:${port}/v1`, model: 'fixture', tools });
  await until(() => h.events.some(e => e.type === 'initialized'));
}
async function drive(h) {
  const admitted = new Set(), answered = new Set();
  await until(() => {
    for (const e of h.events) {
      if (e.type === 'model_request' && !admitted.has(e.call_id)) { admitted.add(e.call_id); h.permit(e, true); }
      if (e.type === 'tool_request' && !answered.has(e.call_id)) { answered.add(e.call_id); h.send('tool_result', { request_id: e.run, call_id: e.call_id, text: '{"hits":1}', is_error: false }); }
    }
    return h.events.some(e => e.type === 'finished');
  });
}
const memTool = [{ name: 'memory_search', description: 'search', parameters: { type: 'object', properties: { query: { type: 'string' } }, required: ['query'], additionalProperties: false } }];

test('legacy openai_compatible uses larger window, maxTokens, and max_tokens field', () => {
  const m = configuredModel({ endpoint: 'http://127.0.0.1:8000/v1', model: 'glm-5.4' });
  assert.equal(m.contextWindow, 128000);
  assert.equal(m.maxTokens, 8192);
  assert.equal(m.compat.maxTokensField, 'max_tokens');
  assert.match(GOOGLE_AI_ULTRA_CLIENT_REASON, /凭据/);
});

test('reasoning-only length turn triggers one synthesis retry with tool_choice none', async () => {
  const bodies = [];
  await server(async (req, res) => {
    let raw = ''; for await (const ch of req) raw += ch;
    bodies.push(JSON.parse(raw));
    if (bodies.length === 1) reply(res, { role: 'assistant', reasoning_content: 'thinking only' }, 'length');
    else reply(res, { role: 'assistant', content: '最终汇总答案：负责人林知微。' }, 'stop');
  }, async port => {
    const h = open();
    try {
      await init(h, port, memTool);
      h.send('prompt', { text: '谁是负责人？', budget: 'question' });
      await drive(h);
      const done = h.events.find(e => e.type === 'finished');
      assert.equal(done.state, 'completed');
      assert.equal(bodies.length, 2);
      assert.equal(bodies[0].max_tokens, 4096);
      assert.equal(bodies[1].max_tokens, 8192);
      assert.equal(bodies[1].tool_choice, 'none');
      assert.equal(h.events.filter(e => e.type === 'text_delta').map(e => e.text).join(''), '最终汇总答案：负责人林知微。');
      assert.deepEqual(h.errors, []);
    } finally { h.child.kill(); }
  });
});
test('question budget forces synthesis turn at turns-1 when model keeps calling tools', async () => {
  const bodies = [];
  await server(async (req, res) => {
    let raw = ''; for await (const ch of req) raw += ch;
    const b = JSON.parse(raw);
    bodies.push(b);
    if (b.tool_choice === 'none') {
      reply(res, { role: 'assistant', content: '依据已有结果汇总完成。' }, 'stop');
    } else {
      reply(res, { role: 'assistant', tool_calls: [{ index: 0, id: 'tc-' + bodies.length, type: 'function', function: { name: 'memory_search', arguments: '{"query":"q"}' } }] }, 'tool_calls');
    }
  }, async port => {
    const h = open();
    try {
      await init(h, port, memTool);
      h.send('prompt', { text: '查一下资料', budget: 'question' });
      await drive(h);
      const done = h.events.find(e => e.type === 'finished');
      assert.equal(done.state, 'completed');
      assert.equal(bodies.length, 12);
      assert.equal(bodies[11].tool_choice, 'none');
      assert.equal(h.events.filter(e => e.type === 'text_delta').map(e => e.text).join(''), '依据已有结果汇总完成。');
      assert.deepEqual(h.errors, []);
    } finally { h.child.kill(); }
  });
});

test('persistent reasoning-only length returns failed incomplete_stream instead of silent blank', async () => {
  let count = 0;
  await server(async (req, res) => {
    count++;
    for await (const _ of req) {}
    reply(res, { role: 'assistant', reasoning_content: 'only reasoning' }, 'length');
  }, async port => {
    const h = open();
    try {
      await init(h, port, memTool);
      h.send('prompt', { text: '回答我', budget: 'question' });
      await drive(h);
      const done = h.events.find(e => e.type === 'finished');
      assert.equal(count, 2);
      assert.equal(done.state, 'failed');
      assert.deepEqual(done.failure_detail, { code: 'incomplete_stream', http_status: 200 });
      assert.deepEqual(h.errors, []);
    } finally { h.child.kill(); }
  });
});
