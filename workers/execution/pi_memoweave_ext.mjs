// Zero-dependency Pi CLI extension exposing MemoWeave's loopback AppControl & KB bridge.
import http from 'node:http';

const MAX_TOOL_CALL_BODY_BYTES = 65536;
const MAX_RESPONSE_BYTES = 524288;
const LIST_TIMEOUT_MS = 8000;
const CALL_TIMEOUT_MS = 20000;

const LEGACY_ENDPOINTS = {
  memoweave_search_memory: '/v1/search_memory',
  memoweave_query_kg: '/v1/query_kg',
  memoweave_filter_timeline: '/v1/filter_timeline',
  memoweave_get_source_slice: '/v1/get_source_slice',
  memoweave_list_visual_sources: '/v1/list_visual_sources',
};

const LEGACY_TOOLS = [
  {
    name: 'memoweave_search_memory',
    label: 'Search MemoWeave Memory',
    description: 'Search authorized local MemoWeave memory sources and snippets (read-only).',
    promptSnippet: 'Search authorized MemoWeave memory sources and excerpts',
    risk_tier: 'read_only',
    inputSchema: {
      type: 'object',
      properties: {
        query: { type: 'string', description: 'Search query text' },
        limit: { type: 'integer', minimum: 1, maximum: 12 },
        source_kind: { type: 'string', description: 'Optional source kind filter' },
      },
      required: ['query'],
      additionalProperties: false,
    },
  },
  {
    name: 'memoweave_query_kg',
    label: 'Query MemoWeave KG',
    description: 'Query MemoWeave knowledge graph nodes, aliases, and up to 2-hop relations (read-only).',
    promptSnippet: 'Query MemoWeave knowledge graph nodes and up to 2-hop relations',
    risk_tier: 'read_only',
    inputSchema: {
      type: 'object',
      properties: {
        query: { type: 'string', description: 'Entity, project, person, or topic query' },
        hops: { type: 'integer', minimum: 1, maximum: 2 },
        limit: { type: 'integer', minimum: 1, maximum: 10 },
      },
      required: ['query'],
      additionalProperties: false,
    },
  },
  {
    name: 'memoweave_filter_timeline',
    label: 'Filter MemoWeave Timeline',
    description: 'Filter authorized timeline records by date range (YYYY-MM-DD), keyword, or source kind.',
    promptSnippet: 'Filter MemoWeave timeline entries by date range or keyword',
    risk_tier: 'read_only',
    inputSchema: {
      type: 'object',
      properties: {
        date_from: { type: 'string', description: 'Inclusive start date YYYY-MM-DD' },
        date_to: { type: 'string', description: 'Inclusive end date YYYY-MM-DD' },
        query: { type: 'string', description: 'Optional keyword filter' },
        source_kind: { type: 'string', description: 'Optional source kind filter' },
        limit: { type: 'integer', minimum: 1, maximum: 12 },
      },
      additionalProperties: false,
    },
  },
  {
    name: 'memoweave_get_source_slice',
    label: 'Get MemoWeave Source Slice',
    description: 'Read a bounded text slice (<=3000 chars) of an authorized source_id.',
    promptSnippet: 'Read a bounded text slice of an authorized MemoWeave source_id',
    risk_tier: 'read_only',
    inputSchema: {
      type: 'object',
      properties: {
        source_id: { type: 'string', description: 'Opaque authorized source_id' },
        offset_chars: { type: 'integer', minimum: 0 },
        max_chars: { type: 'integer', minimum: 1, maximum: 3000 },
      },
      required: ['source_id'],
      additionalProperties: false,
    },
  },
  {
    name: 'memoweave_list_visual_sources',
    label: 'List MemoWeave Visual Sources',
    description: 'List opt-in authorized visual/keyframe image attachments with ephemeral read-only paths (returns enabled:false when disabled).',
    promptSnippet: 'List opt-in authorized visual/keyframe attachments with read-only image paths',
    risk_tier: 'read_only',
    inputSchema: {
      type: 'object',
      properties: {
        query: { type: 'string', description: 'Optional keyword filter for visual sources' },
        limit: { type: 'integer', minimum: 1, maximum: 3 },
      },
      additionalProperties: false,
    },
  },
];

function getBridgeConfig() {
  const rawUrl = (process.env.MEMOWEAVE_RETRIEVAL_URL || '').trim().replace(/\/+$/, '');
  const token = (process.env.MEMOWEAVE_RETRIEVAL_TOKEN || '').trim();
  if (!rawUrl.startsWith('http://127.0.0.1:') || !token) {
    return null;
  }
  let parsed;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return null;
  }
  if (parsed.protocol !== 'http:' || parsed.hostname !== '127.0.0.1' || !parsed.port) {
    return null;
  }
  return { rawUrl, port: Number(parsed.port), token };
}

function requestBridge(method, endpoint, payload, signal, timeoutMs) {
  return new Promise((resolve) => {
    const cfg = getBridgeConfig();
    if (!cfg) {
      resolve({ statusCode: 0, ok: false, text: JSON.stringify({ error: 'retrieval_bridge_unconfigured' }) });
      return;
    }
    if (signal?.aborted) {
      resolve({ statusCode: 0, ok: false, text: JSON.stringify({ error: 'cancelled' }) });
      return;
    }
    let body = null;
    const headers = {
      Authorization: `Bearer ${cfg.token}`,
      'X-MemoWeave-Token': cfg.token,
    };
    if (method === 'POST') {
      body = Buffer.from(JSON.stringify(payload ?? {}), 'utf8');
      if (body.length > MAX_TOOL_CALL_BODY_BYTES) {
        resolve({ statusCode: 413, ok: false, text: JSON.stringify({ ok: false, error: { code: 'payload_too_large', message: '工具调用参数超过 64 KiB 限制。' } }) });
        return;
      }
      headers['Content-Type'] = 'application/json';
      headers['Content-Length'] = body.length;
    }
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      if (signal) signal.removeEventListener('abort', onAbort);
      resolve(result);
    };
    const req = http.request(
      {
        hostname: '127.0.0.1',
        port: cfg.port,
        path: endpoint,
        method,
        headers,
        timeout: timeoutMs,
      },
      (res) => {
        const chunks = [];
        let total = 0;
        res.on('data', (chunk) => {
          total += chunk.length;
          if (total <= MAX_RESPONSE_BYTES) chunks.push(chunk);
        });
        res.on('end', () => {
          const statusCode = res.statusCode || 500;
          const text = Buffer.concat(chunks).toString('utf8');
          const ok = statusCode >= 200 && statusCode < 300;
          finish({ statusCode, ok, text: text || JSON.stringify({ error: `http_${statusCode}` }) });
        });
      },
    );
    const onAbort = () => req.destroy(new Error('cancelled'));
    if (signal) signal.addEventListener('abort', onAbort, { once: true });
    req.on('timeout', () => req.destroy(new Error('timeout')));
    req.on('error', (err) => {
      const msg = err?.message || '';
      const code = msg === 'cancelled' ? 'cancelled' : msg === 'timeout' ? 'bridge_timeout' : 'bridge_unreachable';
      const retryable = code === 'bridge_timeout' || code === 'bridge_unreachable';
      finish({ statusCode: 0, ok: false, text: JSON.stringify({ ok: false, retryable, error: { code, message: code === 'bridge_timeout' ? '织记本地桥接响应超时，可稍后重试一次。' : code } }) });
    });
    if (body) req.write(body);
    req.end();
  });
}

function formatLabel(name) {
  const clean = String(name || '').replace(/^memoweave_/, '').replace(/_/g, ' ').trim();
  if (!clean) return 'MemoWeave Tool';
  return 'MemoWeave: ' + clean.replace(/\b\w/g, (c) => c.toUpperCase());
}

function normalizeSpec(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const name = String(raw.name || '').trim();
  if (!name) return null;
  const description = String(raw.description || '').trim() || `MemoWeave controlled tool: ${name}`;
  const schema =
    (raw.inputSchema && typeof raw.inputSchema === 'object' && !Array.isArray(raw.inputSchema))
      ? raw.inputSchema
      : (raw.input_schema && typeof raw.input_schema === 'object' && !Array.isArray(raw.input_schema))
        ? raw.input_schema
        : { type: 'object', properties: {} };
  const riskTier = String(raw.risk_tier || raw.riskTier || 'read_only').trim().toLowerCase();
  return {
    name,
    label: String(raw.label || '').trim() || formatLabel(name),
    description,
    promptSnippet: String(raw.promptSnippet || '').trim() || description.slice(0, 160),
    riskTier,
    parameters: schema,
  };
}

async function fetchToolsCatalog() {
  const res = await requestBridge('GET', '/v1/tools/list', null, null, LIST_TIMEOUT_MS);
  if (res.statusCode === 200) {
    try {
      const parsed = JSON.parse(res.text);
      if (parsed && Array.isArray(parsed.tools)) {
        const tools = parsed.tools.map(normalizeSpec).filter(Boolean);
        return { tools, useUnified: true };
      }
    } catch {
      return { tools: [], useUnified: true };
    }
  }
  if (res.statusCode === 404 || res.statusCode === 405 || res.statusCode === 501) {
    return {
      tools: LEGACY_TOOLS.map(normalizeSpec).filter(Boolean),
      useUnified: false,
    };
  }
  return { tools: [], useUnified: true };
}

function formatApprovalResult(toolName, parsed) {
  const resObj = parsed && typeof parsed.result === 'object' && parsed.result !== null ? parsed.result : {};
  const reason = String(resObj.reason || '').trim();
  const guidance =
    '此操作属于高风险权限控制，需要用户在织记（MemoWeave）客户端中显式确认后才能执行。' +
    (reason ? `原因：${reason} ` : '') +
    '请如实告知用户并引导其在织记中手动确认，切勿盲目重试。';
  const payload = {
    ok: false,
    approval_required: true,
    requires_user_confirmation: true,
    tool: String(resObj.tool || toolName),
    action: resObj.action ?? null,
    risk_tier: String(resObj.risk_tier || 'approval_required'),
    reason,
    guidance,
    result: resObj,
  };
  return {
    content: [{ type: 'text', text: JSON.stringify(payload) }],
    details: {},
  };
}

function makeTool(spec, useUnified) {
  const isReadOnly = spec.riskTier === 'read_only';
  const guideline = isReadOnly
    ? `Use ${spec.name} when follow-up read-only evidence from MemoWeave local memory or knowledge graph is needed.`
    : `Use ${spec.name} to perform MemoWeave controlled app or knowledge-base actions. If it returns approval_required, inform the user honestly without retrying blindly.`;
  return {
    name: spec.name,
    label: spec.label,
    description: spec.description,
    promptSnippet: spec.promptSnippet,
    promptGuidelines: [guideline],
    annotations: {
      readOnlyHint: isReadOnly,
      destructiveHint: spec.riskTier === 'approval_required',
      idempotentHint: isReadOnly,
      openWorldHint: false,
    },
    parameters: spec.parameters,
    async execute(_toolCallId, params, signal) {
      const argsObj = params && typeof params === 'object' && !Array.isArray(params) ? params : {};
      if (!useUnified) {
        const endpoint = LEGACY_ENDPOINTS[spec.name];
        if (!endpoint) {
          return {
            content: [{ type: 'text', text: JSON.stringify({ error: 'unknown_tool' }) }],
            details: {},
            isError: true,
          };
        }
        const res = await requestBridge('POST', endpoint, argsObj, signal, CALL_TIMEOUT_MS);
        return {
          content: [{ type: 'text', text: res.text }],
          details: {},
          ...(res.ok ? {} : { isError: true }),
        };
      }
      const res = await requestBridge(
        'POST',
        '/v1/tools/call',
        { name: spec.name, arguments: argsObj },
        signal,
        CALL_TIMEOUT_MS,
      );
      if (res.statusCode === 404 && LEGACY_ENDPOINTS[spec.name]) {
        const legacyRes = await requestBridge('POST', LEGACY_ENDPOINTS[spec.name], argsObj, signal, CALL_TIMEOUT_MS);
        return {
          content: [{ type: 'text', text: legacyRes.text }],
          details: {},
          ...(legacyRes.ok ? {} : { isError: true }),
        };
      }
      if (!res.ok) {
        let errText = res.text;
        if (res.statusCode === 429) {
          errText = JSON.stringify({
            ok: false,
            retryable: false,
            error: {
              code: 'call_limit_exceeded',
              message: '本轮工具调用次数已达上限，请直接基于已获取信息作答，切勿继续重试。',
              calls_remaining: 0,
            },
          });
        } else if (res.statusCode === 403) {
          let parsedErr = null;
          try { parsedErr = JSON.parse(res.text); } catch { parsedErr = null; }
          const errCode = parsedErr?.error?.code || parsedErr?.error || 'forbidden';
          errText = JSON.stringify({
            ok: false,
            retryable: false,
            error: {
              code: String(errCode),
              message: errCode === 'memory_scope_not_authorized'
                ? '当前对话未授权读取或修改长期工作记忆，请勿重复调用知识库工具。'
                : '织记本地桥接拒绝了本次请求。',
            },
          });
        }
        return {
          content: [{ type: 'text', text: errText }],
          details: {},
          isError: true,
        };
      }
      let parsed = null;
      try {
        parsed = JSON.parse(res.text);
      } catch {
        return { content: [{ type: 'text', text: res.text }], details: {} };
      }
      if (parsed && typeof parsed === 'object') {
        if (parsed.approval_required === true) {
          return formatApprovalResult(spec.name, parsed);
        }
        if (parsed.ok === false) {
          return {
            content: [{ type: 'text', text: res.text }],
            details: {},
            isError: true,
          };
        }
      }
      return {
        content: [{ type: 'text', text: res.text }],
        details: {},
      };
    },
  };
}

export default async function (pi) {
  const registeredNames = new Set();
  let loadPromise = null;
  let loaded = false;

  async function ensureToolsLoaded() {
    if (loaded) return;
    if (!loadPromise) {
      loadPromise = (async () => {
        const { tools, useUnified } = await fetchToolsCatalog();
        for (const spec of tools) {
          pi.registerTool(makeTool(spec, useUnified));
          registeredNames.add(spec.name);
        }
        if (tools.length > 0) {
          loaded = true;
        }
      })().finally(() => {
        if (!loaded) loadPromise = null;
      });
    }
    await loadPromise;
  }

  pi.on('session_start', async () => {
    await ensureToolsLoaded();
    try {
      const active = pi.getActiveTools?.() || [];
      const merged = [...new Set([...active, ...registeredNames])];
      if (merged.length !== active.length) pi.setActiveTools?.(merged);
    } catch {
      // keep registered defaultActive tools
    }
  });

  await ensureToolsLoaded();
}
