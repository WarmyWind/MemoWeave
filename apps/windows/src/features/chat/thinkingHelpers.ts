export const THINKING_MAX_CHARS = 8000;

export function countThinkingChars(text: string | null | undefined): number {
  const trimmed = (text ?? '').trim();
  if (!trimmed) return 0;
  return Array.from(trimmed).length;
}

export function appendThinkingChunk(
  prev: string | null | undefined,
  delta: string | null | undefined,
  maxChars = THINKING_MAX_CHARS,
): string {
  const base = prev ?? '';
  const chunk = delta ?? '';
  if (!chunk) return base;
  const combined = base + chunk;
  if (combined.length <= maxChars) return combined;
  const chars = Array.from(combined);
  return chars.length <= maxChars ? combined : chars.slice(0, maxChars).join('');
}

export function formatThinkingHeader(text: string | null | undefined, streaming: boolean): string {
  if (streaming) return '思考中…';
  return `思考过程（${countThinkingChars(text)} 字）`;
}
