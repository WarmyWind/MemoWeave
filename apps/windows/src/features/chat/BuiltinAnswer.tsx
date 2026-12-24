import { Children, isValidElement, cloneElement, memo, useCallback, useMemo, useRef, useState, type ReactNode, type ReactElement } from 'react';
import Markdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';

const REMARK_PLUGINS = [remarkGfm];

const MarkdownBody = memo(function MarkdownBody({
  markdown,
  components,
}: {
  markdown: string;
  components: Components;
}) {
  return (
    <Markdown remarkPlugins={REMARK_PLUGINS} skipHtml components={components}>
      {markdown}
    </Markdown>
  );
});
import type { ChatCitation } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import { CodeBlock, STREAM_CARET_SENTINEL } from './CodeBlock';
import {
  ANSWER_TOKEN_PATTERN,
  ANSWER_UUID_PATTERN,
  normalizeCjkBold,
  resolveCitationToken,
} from './markdownUtils';
import { useSmoothStreamText } from './smoothStreamReveal';
import { cleanSnippetText } from './SourcesDrawer';

function InlineCode({ children, className }: { children?: ReactNode; className?: string }) {
  const textVal = Children.toArray(children).map(c => (typeof c === 'string' ? c : '')).join('');
  const isBlock = Boolean(className && /language-/.test(className));
  const isShort = !isBlock && textVal.length > 0 && textVal.length <= 24 && !/\s/.test(textVal) && !/[\\/]/.test(textVal);
  const merged = isShort ? (className ? `${className} inline-code-short` : 'inline-code-short') : className;
  return <code className={merged}>{children}</code>;
}

function prepareStreamingMarkdown(raw: string, streaming: boolean): string {
  if (!streaming) return raw;
  const trimmed = raw.replace(/\s+$/, '');
  if (!trimmed) return STREAM_CARET_SENTINEL;
  const fenceMatches = trimmed.match(/^\s*```/gm);
  const unclosedFence = (fenceMatches?.length ?? 0) % 2 === 1;
  if (unclosedFence) {
    return `${trimmed}${STREAM_CARET_SENTINEL}\n\`\`\``;
  }
  const lines = trimmed.split('\n');
  const lastLine = lines[lines.length - 1] ?? '';
  // If ending cleanly on a Markdown table row, keep the caret inside the last cell
  if (/^\s*\|.+\|\s*$/.test(lastLine)) {
    const idx = lastLine.lastIndexOf('|');
    lines[lines.length - 1] = `${lastLine.slice(0, idx).replace(/\s+$/, '')}${STREAM_CARET_SENTINEL} |`;
    return lines.join('\n');
  }
  return `${trimmed}${STREAM_CARET_SENTINEL}`;
}

function Identifier({ value }: { value: string }) {
  const [open, setOpen] = useState(false);
  return (
    <span className="answer-identifier">
      <button type="button" aria-expanded={open} onClick={() => setOpen(v => !v)}>
        {open ? '收起标识' : '查看标识'}
      </button>
      {open && <code>{value}</code>}
    </span>
  );
}

function InlineCitationBadge({
  hit,
  onOpen,
}: {
  hit: ChatCitation;
  onOpen?: (id: string) => void;
}) {
  const isContext = hit.source_kind === 'context' || /^C\d{1,2}$/i.test(hit.id);
  const shortName = splitSourcePath(hit.label).name || hit.label;
  const rawText = hit.text?.trim() || (isContext ? '已由本地工作服务核验背景摘要。' : '');
  const snippet = useMemo(() => cleanSnippetText(rawText).slice(0, 140), [rawText]);
  return (
    <span className="inline-citation-wrap">
      <button
        type="button"
        className="inline-citation-chip"
        data-citation-id={hit.id}
        data-kind={isContext ? 'context' : undefined}
        aria-label={`查看引用来源 ${hit.id}：${shortName}`}
        onClick={() => onOpen?.(hit.id)}
      >
        {hit.id}
      </button>
      <span className="inline-citation-tooltip" role="tooltip">
        <strong>{hit.id} · {shortName}</strong>
        {snippet && <small>{snippet}{hit.text && hit.text.length > 140 ? '…' : ''}</small>}
      </span>
    </span>
  );
}

function readable(
  children: ReactNode,
  citationMap: Map<string, ChatCitation>,
  onOpenCitation?: (id: string) => void,
): ReactNode {
  return Children.map(children, child => {
    if (typeof child === 'string') {
      const parts = child.split(ANSWER_TOKEN_PATTERN);
      return parts.map((part, i) => {
        if (!part) return null;
        if (part === STREAM_CARET_SENTINEL) return <span key={i} className="stream-caret chat-stream-caret" aria-hidden="true" />;
        if (ANSWER_UUID_PATTERN.test(part)) return <Identifier key={i} value={part} />;
        const hit = resolveCitationToken(part, citationMap);
        if (hit) {
          return <InlineCitationBadge key={i} hit={hit} onOpen={onOpenCitation} />;
        }
        return part;
      });
    }
    if (
      isValidElement<{ children?: ReactNode }>(child) &&
      child.props.children &&
      child.type !== CodeBlock &&
      child.type !== InlineCode &&
      child.type !== 'code' &&
      child.type !== 'pre'
    ) {
      return cloneElement(child as ReactElement<{ children?: ReactNode }>, {
        children: readable(child.props.children, citationMap, onOpenCitation),
      });
    }
    return child;
  });
}

function extractCodeChild(children: ReactNode): { code: string; language?: string } | null {
  const list = Children.toArray(children);
  if (list.length !== 1) return null;
  const only = list[0];
  if (!isValidElement<{ className?: string; children?: ReactNode }>(only)) return null;
  const rawText = only.props.children;
  const code = Array.isArray(rawText)
    ? rawText.map(v => (typeof v === 'string' ? v : '')).join('')
    : typeof rawText === 'string'
      ? rawText
      : '';
  const match = /language-([^\s]+)/.exec(only.props.className || '');
  return { code, language: match?.[1] };
}

export const BuiltinAnswer = memo(function BuiltinAnswer({
  text,
  citations,
  onOpenCitation,
  streaming = false,
  animateReveal = streaming,
}: {
  text: string;
  citations?: ChatCitation[];
  onOpenCitation?: (id: string) => void;
  streaming?: boolean;
  animateReveal?: boolean;
}) {
  const onOpenCitationRef = useRef(onOpenCitation);
  onOpenCitationRef.current = onOpenCitation;
  const stableOpenCitation = useCallback((id: string) => {
    onOpenCitationRef.current?.(id);
  }, []);

  const citationsRef = useRef(citations);
  citationsRef.current = citations;
  const citationSignature = useMemo(() => {
    if (!citations?.length) return '';
    return citations
      .filter(c => c.label !== '本轮对话上下文')
      .map(c => `${c.id}\x1f${c.label}\x1f${c.source_kind ?? ''}\x1f${c.text ?? ''}`)
      .join('\x1e');
  }, [citations]);

  const citationMap = useMemo(() => {
    const map = new Map<string, ChatCitation>();
    for (const c of citationsRef.current || []) {
      if (c.label === '本轮对话上下文') continue;
      const upper = c.id.toUpperCase();
      if (upper.startsWith('S') || upper.startsWith('C')) map.set(upper, c);
    }
    return map;
  }, [citationSignature]);

  const { displayText, isRevealing } = useSmoothStreamText(text, streaming, animateReveal);
  const showCaret = streaming || isRevealing;

  const renderedMarkdown = useMemo(
    () => normalizeCjkBold(prepareStreamingMarkdown(displayText, showCaret)),
    [displayText, showCaret],
  );

  const components = useMemo<Components>(
    () => ({
      h1: ({ children }: { children?: ReactNode }) => <h1>{readable(children, citationMap, stableOpenCitation)}</h1>,
      h2: ({ children }: { children?: ReactNode }) => <h2>{readable(children, citationMap, stableOpenCitation)}</h2>,
      h3: ({ children }: { children?: ReactNode }) => <h3>{readable(children, citationMap, stableOpenCitation)}</h3>,
      h4: ({ children }: { children?: ReactNode }) => <h4>{readable(children, citationMap, stableOpenCitation)}</h4>,
      h5: ({ children }: { children?: ReactNode }) => <h5>{readable(children, citationMap, stableOpenCitation)}</h5>,
      h6: ({ children }: { children?: ReactNode }) => <h6>{readable(children, citationMap, stableOpenCitation)}</h6>,
      p: ({ children }: { children?: ReactNode }) => <p>{readable(children, citationMap, stableOpenCitation)}</p>,
      li: ({ children }: { children?: ReactNode }) => <li>{readable(children, citationMap, stableOpenCitation)}</li>,
      blockquote: ({ children }: { children?: ReactNode }) => <blockquote>{readable(children, citationMap, stableOpenCitation)}</blockquote>,
      td: ({ children }: { children?: ReactNode }) => <td>{readable(children, citationMap, stableOpenCitation)}</td>,
      th: ({ children }: { children?: ReactNode }) => <th>{readable(children, citationMap, stableOpenCitation)}</th>,
      table: ({ children }: { children?: ReactNode }) => (
        <div className="md-table-wrap">
          <table>{children}</table>
        </div>
      ),
      code: InlineCode,
      pre: ({ children }: { children?: ReactNode }) => {
        const extracted = extractCodeChild(children);
        if (extracted) {
          return <CodeBlock code={extracted.code} language={extracted.language} />;
        }
        return <pre>{children}</pre>;
      },
      a: ({ children, href }: { children?: ReactNode; href?: string }) => (
        <span>
          {readable(children, citationMap, stableOpenCitation)}
          {href && <span className="muted">（{href}）</span>}
        </span>
      ),
      img: ({ alt }: { alt?: string }) => <span className="muted">[图片：{alt || '未命名'}；此处未加载]</span>,
    }),
    [citationMap, stableOpenCitation],
  );

  return (
    <div className="chat-answer builtin-answer" data-streaming={streaming} data-revealing={showCaret}>
      <div className="answer-markdown">
        <MarkdownBody markdown={renderedMarkdown} components={components} />
      </div>
    </div>
  );
});
