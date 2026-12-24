import type { SourceMediaChunk } from '../../bridge';

export const AUDIO_CHUNK_BYTES = 524_288;
export const MAX_AUDIO_MEDIA_BYTES = 64 * 1024 * 1024;
export const TRANSCRIPT_UNIT_MAX_CHARS = 4000;

export const ALLOWED_AUDIO_MIMES = new Set([
  'audio/wav',
  'audio/ogg',
  'audio/mpeg',
  'audio/flac',
]);

export const ALLOWED_IMAGE_MIMES = new Set([
  'image/png',
  'image/jpeg',
  'image/webp',
]);

export function computeChunkProgressPercent(loadedBytes: number, totalBytes: number): number {
  if (!Number.isFinite(totalBytes) || totalBytes <= 0) return 0;
  const clamped = Math.max(0, Math.min(loadedBytes, totalBytes));
  return Math.max(0, Math.min(100, Math.round((clamped / totalBytes) * 100)));
}

export function formatAudioLoadLabel(progressPct: number | null): string {
  if (progressPct === null || !Number.isFinite(progressPct)) return '正在核验来源';
  const pct = Math.max(0, Math.min(100, Math.round(progressPct)));
  return `正在分段加载原音 ${pct}%…`;
}

export function decodeBase64Bytes(base64: string): Uint8Array<ArrayBuffer> {
  if (!base64) return new Uint8Array(new ArrayBuffer(0));
  const decoded = atob(base64);
  const bytes = new Uint8Array(new ArrayBuffer(decoded.length));
  for (let i = 0; i < decoded.length; i++) {
    bytes[i] = decoded.charCodeAt(i);
  }
  return bytes;
}

export function validateAudioChunkHeader(
  chunk: SourceMediaChunk,
  expectedHandle: string,
  expectedRevision: string,
  expectedMime: string | null,
  expectedOffset: number,
): void {
  if (
    chunk.handle !== expectedHandle ||
    chunk.source_revision !== expectedRevision ||
    !ALLOWED_AUDIO_MIMES.has(chunk.mime_type) ||
    (expectedMime !== null && chunk.mime_type !== expectedMime)
  ) {
    throw new Error('来源版本已变化，请重新打开。');
  }
  if (chunk.total_bytes > MAX_AUDIO_MEDIA_BYTES) {
    throw new Error('原音文件超过 64 MiB 分段上限。');
  }
  if (chunk.offset_bytes !== expectedOffset || (!chunk.done && chunk.next_offset <= expectedOffset)) {
    throw new Error('分段偏移量异常，请重试。');
  }
}

export function validateTranscriptUnitEdit(
  draft: string,
  original: string,
): { ok: true; trimmed: string; unchanged: boolean; chars: number } | { ok: false; error: string; chars: number } {
  const trimmed = draft.trim();
  const chars = Array.from(trimmed).length;
  if (!trimmed) {
    return { ok: false, error: '转写内容不能为空。', chars: 0 };
  }
  if (chars > TRANSCRIPT_UNIT_MAX_CHARS) {
    return { ok: false, error: `转写内容不得超过 ${TRANSCRIPT_UNIT_MAX_CHARS.toLocaleString('en-US')} 个字符。`, chars };
  }
  return { ok: true, trimmed, unchanged: trimmed === original.trim(), chars };
}

export function formatTranscriptEditToast(suggestionsAdded: number): string {
  const base = '已保存转录修改并更新索引';
  if (suggestionsAdded > 0) {
    return `${base} · 已自动推荐 ${suggestionsAdded} 条热词候选`;
  }
  return base;
}
