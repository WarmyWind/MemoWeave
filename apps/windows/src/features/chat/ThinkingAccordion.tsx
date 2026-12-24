import { useEffect, useRef, useState } from 'react';
import { ChevronDown, ChevronRight, Loader2, Sparkles } from 'lucide-react';
import { countThinkingChars, formatThinkingHeader } from './thinkingHelpers';

export function ThinkingAccordion({
  text,
  streaming,
}: {
  text?: string | null;
  streaming: boolean;
}) {
  const content = text ?? '';
  const hasText = countThinkingChars(content) > 0;
  const [manualOpen, setManualOpen] = useState<boolean | null>(null);
  const prevStreaming = useRef(streaming);
  const bodyRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    // Auto-collapse once thinking/answer finishes streaming; allow manual toggle anytime after
    if (prevStreaming.current && !streaming) {
      setManualOpen(false);
    } else if (!prevStreaming.current && streaming) {
      setManualOpen(null);
    }
    prevStreaming.current = streaming;
  }, [streaming]);

  const open = manualOpen ?? streaming;

  useEffect(() => {
    if (!streaming || !open) return;
    const el = bodyRef.current;
    if (!el) return;
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 64) {
      el.scrollTop = el.scrollHeight;
    }
  }, [content, streaming, open]);

  if (!hasText) return null;

  const title = formatThinkingHeader(content, streaming);
  const charCount = countThinkingChars(content);

  return (
    <div
      className="thinking-accordion"
      data-open={open}
      data-streaming={streaming}
    >
      <button
        type="button"
        className="thinking-toggle"
        aria-expanded={open}
        onClick={() => setManualOpen(!open)}
      >
        <span className="thinking-toggle-left">
          {open
            ? <ChevronDown size={14} strokeWidth={1.85} aria-hidden="true" />
            : <ChevronRight size={14} strokeWidth={1.85} aria-hidden="true" />}
          {streaming
            ? <Loader2 size={12.5} className="spin thinking-live-icon" aria-hidden="true" />
            : <Sparkles size={12.5} className="thinking-done-icon" aria-hidden="true" />}
          <span className="thinking-title">{title}</span>
        </span>
        <span className="thinking-pill" data-streaming={streaming}>
          {streaming ? `${charCount} 字` : open ? '收起' : '展开'}
        </span>
      </button>
      {open && (
        <div ref={bodyRef} className="thinking-body" role="region" aria-label="模型思考过程">
          <div className="thinking-text">{content}</div>
        </div>
      )}
    </div>
  );
}
