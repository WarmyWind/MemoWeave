import Markdown from 'react-markdown';
import remarkGfm from 'remark-gfm';

const LEGACY_VISUAL_RE = /\r?\n{1,2}\[画面摘要\]\s*\r?\n[\s\S]*$/;
const LEGACY_VISUAL_HEAD_RE = /^\s*\[画面摘要\]\s*(?:\r?\n|[:：]\s*)[\s\S]*$/;

export function stripLegacyVisualSummary(raw: string): string {
  if (!raw || !raw.includes('[画面摘要]')) return raw;
  if (LEGACY_VISUAL_HEAD_RE.test(raw)) return '';
  return raw.replace(LEGACY_VISUAL_RE, '').trimEnd();
}

export function normalizeVisualMarkdown(raw: string): string {
  return raw
    .replace(/\r\n/g, '\n')
    .replace(/\*\*\s*([^*\n]+?)\s*\*\*/g, (_, inner: string) => `**${inner.trim()}**`)
    .replace(/([*_~`])\s+([*_~`])/g, '$1$2')
    .trim();
}

export function stripMarkdownToPlain(raw: string): string {
  if (!raw) return '';
  return raw
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}#{1,6}\s+/gm, '')
    .replace(/^\s{0,3}>\s?/gm, '')
    .replace(/^\s{0,3}(?:[-*+•]|\d+[.)])\s+(?:\[[ xX]\]\s+)?/gm, '')
    .replace(/\*\*([^*\n]+?)\*\*/g, '$1')
    .replace(/__([^_\n]+?)__/g, '$1')
    .replace(/\*([^*\n]+?)\*/g, '$1')
    .replace(/`([^`\n]+?)`/g, '$1')
    .replace(/\s+/g, ' ')
    .trim();
}

export function VisualSummaryMarkdown({
  text,
  className = '',
}: {
  text: string;
  className?: string;
}) {
  const normalized = normalizeVisualMarkdown(text);
  if (!normalized) return null;
  return (
    <div className={`event-visual-md${className ? ` ${className}` : ''}`}>
      <Markdown
        remarkPlugins={[remarkGfm]}
        skipHtml
        components={{
          a: ({ children }) => <span>{children}</span>,
          img: ({ alt }) => <span className="muted">[图片：{alt || '未命名'}]</span>,
        }}
      >
        {normalized}
      </Markdown>
    </div>
  );
}
