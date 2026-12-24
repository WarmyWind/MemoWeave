// JSONL protocol v1. Closed envelopes; imported material is never a command.
import { OFFICIAL_CONFIG_KEYS, validateConfiguration } from './model-routing.mjs';

export const MAX_FRAME = 262144;
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const fields = {
  initialize: ['schema_version', 'type', 'request_id', 'session', 'model', 'tools'],
  prompt: ['schema_version', 'type', 'request_id', 'session', 'text'],
  cancel: ['schema_version', 'type', 'request_id', 'session'],
  tool_result: ['schema_version', 'type', 'request_id', 'session', 'call_id', 'text', 'is_error'],
  model_permit: ['schema_version', 'type', 'request_id', 'session', 'call_id', 'context_sha256', 'allowed'],
  shutdown: ['schema_version', 'type', 'request_id', 'session'],
};
const ANALYZE_IMAGE_ALLOWED = new Set([
  'schema_version', 'type', 'id', 'request_id', 'session',
  'imageBase64', 'imagePath', 'mimeType', 'prompt', 'maxTokens',
]);

export function runLimits(budget = 'standard') {
  const presets = {
    standard: { duration_ms: 120000, model_requests: 8, tool_calls: 32, turns: 8 },
    question: { duration_ms: 180000, model_requests: 12, tool_calls: 32, turns: 12 },
    work: { duration_ms: 600000, model_requests: 16, tool_calls: 64, turns: 16 },
  };
  if (typeof budget !== 'string' || !Object.hasOwn(presets, budget)) throw Error('invalid_run_budget');
  return Object.freeze(presets[budget]);
}

function validateAnalyzeImage(value) {
  if (value.schema_version !== undefined && value.schema_version !== 1) throw Error('invalid_envelope');
  if (Object.keys(value).some(k => !ANALYZE_IMAGE_ALLOWED.has(k))) throw Error('invalid_fields');
  if (value.request_id !== undefined && !uuid.test(value.request_id)) throw Error('invalid_id');
  if (value.session !== undefined && !uuid.test(value.session)) throw Error('invalid_id');
  if (typeof value.id !== 'string' || !value.id || value.id.length > 128 || /[\x00-\x1f\x7f]/.test(value.id)) {
    throw Error('invalid_id');
  }
  if (typeof value.prompt !== 'string' || !value.prompt.trim() || Buffer.byteLength(value.prompt) > 32768) {
    throw Error('invalid_prompt');
  }
  const hasB64 = value.imageBase64 !== undefined && value.imageBase64 !== null;
  const hasPath = value.imagePath !== undefined && value.imagePath !== null;
  if (!hasB64 && !hasPath) throw Error('invalid_image');
  if (hasB64 && (typeof value.imageBase64 !== 'string' || !value.imageBase64.trim())) throw Error('invalid_image');
  if (hasPath && (typeof value.imagePath !== 'string' || !value.imagePath.trim()
    || value.imagePath.length > 1024 || /[\x00-\x1f\x7f]/.test(value.imagePath))) {
    throw Error('invalid_image');
  }
  if (value.mimeType !== undefined && value.mimeType !== null
    && (typeof value.mimeType !== 'string' || !/^image\/[a-z0-9.+-]+$/i.test(value.mimeType))) {
    throw Error('invalid_image');
  }
  if (value.maxTokens !== undefined && value.maxTokens !== null
    && (!Number.isInteger(value.maxTokens) || value.maxTokens < 1 || value.maxTokens > 16384)) {
    throw Error('invalid_fields');
  }
  return value;
}

export function validateFrame(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw Error('invalid_envelope');
  if (value.type === 'analyze_image') return validateAnalyzeImage(value);
  if (!fields[value.type] || value.schema_version !== 1) throw Error('invalid_envelope');
  const allowed = fields[value.type];
  if (Object.keys(value).some(k => !allowed.includes(k)
    && !(value.type === 'initialize' && OFFICIAL_CONFIG_KEYS.has(k))
    && !(value.type === 'prompt' && k === 'budget'))
    || allowed.some(k => !(k in value))) {
    throw Error('invalid_fields');
  }
  if (!uuid.test(value.request_id) || !uuid.test(value.session)) throw Error('invalid_id');
  if (value.type === 'initialize') {
    if (value.api_key === null || value.apiKey === null) throw Error('invalid_credential');
    validateConfiguration(value);
    if (!Array.isArray(value.tools) || value.tools.length > 32) throw Error('tool_limit');
    const names = new Set();
    for (const t of value.tools) {
      if (!t || Object.keys(t).some(k => !['name', 'description', 'parameters'].includes(k))
        || typeof t.name !== 'string' || !/^[a-z][a-z0-9_]{0,63}$/.test(t.name) || names.has(t.name)
        || typeof t.description !== 'string' || t.description.length > 2048
        || !t.parameters || t.parameters.type !== 'object' || JSON.stringify(t.parameters).length > 16384) {
        throw Error('invalid_tool');
      }
      names.add(t.name);
    }
  }
  if (value.type === 'prompt' && (typeof value.text !== 'string' || !value.text.trim() || Buffer.byteLength(value.text) > 32768)) {
    throw Error('invalid_prompt');
  }
  if (value.type === 'prompt') runLimits(value.budget);
  if (value.type === 'tool_result' && (typeof value.call_id !== 'string' || value.call_id.length > 128
    || typeof value.text !== 'string' || Buffer.byteLength(value.text) > 65536 || typeof value.is_error !== 'boolean')) {
    throw Error('invalid_tool_result');
  }
  if (value.type === 'model_permit' && (!uuid.test(value.call_id)
    || typeof value.context_sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(value.context_sha256)
    || typeof value.allowed !== 'boolean')) {
    throw Error('invalid_model_permit');
  }
  return value;
}

export function createDecoder(onFrame, onError) {
  let buffer = Buffer.alloc(0);
  let failed = false;
  return (chunk) => {
    if (failed) return;
    buffer = Buffer.concat([buffer, chunk]);
    for (;;) {
      const end = buffer.indexOf(10);
      if (end < 0) break;
      if (end > MAX_FRAME) { failed = true; onError('message_too_large'); return; }
      const frame = buffer.subarray(0, end);
      buffer = buffer.subarray(end + 1);
      try {
        onFrame(validateFrame(JSON.parse(frame.toString('utf8'))));
      } catch {
        onError('invalid_frame');
      }
    }
    if (buffer.length > MAX_FRAME) { failed = true; buffer = Buffer.alloc(0); onError('message_too_large'); }
  };
}
