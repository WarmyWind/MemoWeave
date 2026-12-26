import type { AgentModelOption } from '../../bridge';

export const MODEL_SEP = '\u001F';
export const CUSTOM_MODEL_VALUE = '__custom_model__';

const CONTROL_CHAR_RE = /[\u0000-\u001F\u007F]/;

function utf8Bytes(text: string): number {
  return new TextEncoder().encode(text).length;
}

export function encodeModel(provider?: string | null, model?: string | null): string {
  const m = (model ?? '').trim();
  if (!m) return '';
  return `${(provider ?? '').trim()}${MODEL_SEP}${m}`;
}

export function decodeModel(value: string): { provider: string; model: string } | null {
  const idx = value.indexOf(MODEL_SEP);
  if (idx < 0 || idx >= value.length - 1) return null;
  return { provider: value.slice(0, idx), model: value.slice(idx + 1) };
}

export function parseCustomModelInput(
  raw: string,
  fallbackProvider = '',
): { provider: string; model: string } | null {
  const trimmed = raw.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  const slash = trimmed.indexOf('/');
  let provider = fallbackProvider.trim();
  let model = trimmed;
  if (slash >= 0) {
    provider = trimmed.slice(0, slash).trim();
    model = trimmed.slice(slash + 1).trim();
    if (!provider || !model) return null;
  }
  if (!model || CONTROL_CHAR_RE.test(provider) || CONTROL_CHAR_RE.test(model)) return null;
  if (utf8Bytes(provider) > 256 || utf8Bytes(model) > 256) return null;
  return { provider, model };
}

export function buildHarnessModelOptions(
  rawModels: AgentModelOption[],
  current: { provider: string; model: string },
  allowCustom: boolean,
): { options: { value: string; label: string }[]; value: string } {
  const seen = new Set<string>();
  const merged: AgentModelOption[] = [];
  for (const opt of rawModels) {
    if (!opt) continue;
    const key = encodeModel(opt.provider, opt.id);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    merged.push(opt);
  }
  const curKey = encodeModel(current.provider, current.model);
  if (curKey && !seen.has(curKey)) {
    merged.unshift({ provider: (current.provider ?? '').trim(), id: (current.model ?? '').trim(), label: (current.model ?? '').trim() });
  }
  const providers = new Set(merged.map(m => (m.provider ?? '').trim()).filter(Boolean));
  const multiProvider = providers.size > 1;
  const options = merged.map(m => {
    const base = m.label || m.id;
    const prov = (m.provider ?? '').trim();
    return {
      value: encodeModel(prov, m.id),
      label: multiProvider && prov ? `${prov} / ${base}` : base,
    };
  });
  if (allowCustom) {
    options.push({ value: CUSTOM_MODEL_VALUE, label: '自定义模型…' });
  }
  return { options, value: curKey };
}
