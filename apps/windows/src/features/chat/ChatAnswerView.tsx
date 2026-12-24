import { Fragment, useMemo, type ReactNode } from 'react';
import type { ChatCitation } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import { BuiltinAnswer } from './BuiltinAnswer';
import { cleanSnippetText } from './SourcesDrawer';
import { resolveCitationToken } from './markdownUtils';

export type AstBlock =
  | { kind: 'heading'; level: number; text: string }
  | { kind: 'paragraph'; text: string; sources: string[] }
  | { kind: 'list'; items: string[]; sources: string[] }
  | { kind: 'table'; headers: string[]; rows: string[][]; sources: string[] };

export type ReportAst = {
  schema_version: 1;
  title: string;
  blocks: AstBlock[];
  source_index: { id: string; label: string }[];
};

export function readAnswerAst(value: unknown, citations: ChatCitation[]): ReportAst | null {
  if (!value) return null;
  const v = value as ReportAst;
  const ids = new Set(citations.map(c => c.id));
  const strings = (a: unknown): a is string[] =>
    Array.isArray(a) && a.length <= 1000 && a.every(t => typeof t === 'string' && t.length <= 65536);
  if (
    JSON.stringify(value).length > 131072 ||
    v.schema_version !== 1 ||
    typeof v.title !== 'string' ||
    v.title.length > 4096 ||
    !Array.isArray(v.blocks) ||
    v.blocks.length > 200 ||
    !Array.isArray(v.source_index) ||
    !v.source_index.every(s => s && ids.has(s.id) && typeof s.label === 'string')
  ) {
    throw Error('回答结构无法核验，请重新查询。');
  }
  for (const b of v.blocks) {
    if (!b || typeof b.kind !== 'string') throw Error('回答结构无效。');
    if (b.kind === 'heading') {
      if (!Number.isInteger(b.level) || b.level < 1 || b.level > 6 || typeof b.text !== 'string') {
        throw Error('回答标题无效。');
      }
    } else {
      if (!strings(b.sources) || !b.sources.every(id => ids.has(id))) throw Error('回答包含无法核验的引用。');
      if (b.kind === 'paragraph' && typeof b.text === 'string') continue;
      if (b.kind === 'list' && strings(b.items)) continue;
      if (
        b.kind === 'table' &&
        strings(b.headers) &&
        Array.isArray(b.rows) &&
        b.rows.length <= 1000 &&
        b.rows.every(r => strings(r) && r.length === b.headers.length)
      ) {
        continue;
      }
      throw Error('回答内容无效。');
    }
  }
  return v;
}

export function astToText(ast: ReportAst | null): string {
  if (!ast) return '';
  const parts: string[] = [];
  if (ast.title) parts.push(ast.title);
  for (const b of ast.blocks) {
    if (b.kind === 'heading') parts.push(b.text);
    else if (b.kind === 'paragraph') parts.push(b.text);
    else if (b.kind === 'list') parts.push(b.items.map(t => `- ${t}`).join('\n'));
    else if (b.kind === 'table') parts.push([b.headers.join(' | '), ...b.rows.map(r => r.join(' | '))].join('\n'));
  }
  return parts.join('\n\n');
}

function inlineCitations(
  text: string,
  citationMap: Map<string, ChatCitation>,
  onOpenCitation?: (id: string) => void,
): ReactNode {
  return text.split(/(\[[SC]\d{1,2}\]|\bS\d{1,2}\b)/ig).map((part, idx) => {
    const hit = resolveCitationToken(part, citationMap);
    if (!hit) return <Fragment key={idx}>{part}</Fragment>;
    const isContext = hit.source_kind === 'context' || /^C\d{1,2}$/i.test(hit.id);
    const shortName = splitSourcePath(hit.label).name || hit.label;
    return (
      <span key={idx} className="inline-citation-wrap">
        <button
          type="button"
          className="inline-citation-chip"
          data-citation-id={hit.id}
          data-kind={isContext ? 'context' : undefined}
          title={`查看来源：${shortName}`}
          onClick={() => onOpenCitation?.(hit.id)}
        >
          {hit.id}
        </button>
        <span className="inline-citation-tooltip" role="tooltip">
          <strong>{hit.id} · {shortName}</strong>
          {(hit.text?.trim() || isContext) && (
            <small>{cleanSnippetText(hit.text?.trim() || '已由本地工作服务核验背景摘要。').slice(0, 140)}</small>
          )}
        </span>
      </span>
    );
  });
}

export function astToMarkdown(ast: ReportAst | null): string {
  if (!ast) return '';
  const parts: string[] = [];
  if (ast.title) parts.push(`### ${ast.title}`);
  for (const b of ast.blocks) {
    if (b.kind === 'heading') {
      const hashes = '#'.repeat(Math.max(2, Math.min(6, b.level + 1)));
      parts.push(`${hashes} ${b.text}`);
    } else if (b.kind === 'paragraph') {
      parts.push(b.text);
    } else if (b.kind === 'list') {
      parts.push(b.items.map(t => `- ${t}`).join('\n'));
    } else if (b.kind === 'table') {
      const sep = b.headers.map(() => '---').join(' | ');
      parts.push([
        `| ${b.headers.join(' | ')} |`,
        `| ${sep} |`,
        ...b.rows.map(r => `| ${r.join(' | ')} |`),
      ].join('\n'));
    }
  }
  return parts.join('\n\n');
}

export function StructuredAstAnswer({
  answer,
  citations,
  onOpenCitation,
  animateReveal = false,
}: {
  answer: unknown;
  citations: ChatCitation[];
  onOpenCitation?: (id: string) => void;
  animateReveal?: boolean;
}) {
  const ast = readAnswerAst(answer, citations);
  const citationMap = useMemo(() => {
    const map = new Map<string, ChatCitation>();
    for (const c of citations) {
      if (c.label === '本轮对话上下文') continue;
      const upper = c.id.toUpperCase();
      if (upper.startsWith('S') || upper.startsWith('C')) map.set(upper, c);
    }
    return map;
  }, [citations]);
  if (!ast) return null;
  if (animateReveal) {
    return (
      <BuiltinAnswer
        text={astToMarkdown(ast)}
        citations={citations}
        streaming={false}
        animateReveal={true}
        onOpenCitation={onOpenCitation}
      />
    );
  }
  return (
    <div className="chat-answer">
      <h3>{ast.title}</h3>
      {ast.blocks.map((b, i) =>
        b.kind === 'heading' ? (
          <h4 key={i}>{b.text}</h4>
        ) : b.kind === 'paragraph' ? (
          <p key={i}>{inlineCitations(b.text, citationMap, onOpenCitation)}</p>
        ) : b.kind === 'list' ? (
          <ul key={i}>{b.items.map((t, n) => <li key={n}>{inlineCitations(t, citationMap, onOpenCitation)}</li>)}</ul>
        ) : (
          <div className="md-table-wrap" key={i}>
            <table>
              <thead>
                <tr>{b.headers.map((t, n) => <th key={n}>{t}</th>)}</tr>
              </thead>
              <tbody>
                {b.rows.map((r, n) => (
                  <tr key={n}>{r.map((t, k) => <td key={k}>{inlineCitations(t, citationMap, onOpenCitation)}</td>)}</tr>
                ))}
              </tbody>
            </table>
          </div>
        ),
      )}
    </div>
  );
}
