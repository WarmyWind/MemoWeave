import { useState } from 'react';
import { ChevronDown, ChevronRight, Network, X } from 'lucide-react';
import type { KbNodesChatContextPayload } from '../../bridge';

export interface GraphChatContextRequest {
  nonce: number;
  context: KbNodesChatContextPayload;
}

const textEncoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;

function utf8ByteLength(text: string): number {
  if (textEncoder) return textEncoder.encode(text).length;
  return text.length * 3;
}

function truncateUtf8(text: string, maxBytes: number): string {
  if (utf8ByteLength(text) <= maxBytes) return text;
  const suffix = '\n…（已按会话背景预算截断）';
  const budget = Math.max(256, maxBytes - utf8ByteLength(suffix));
  const lines = text.split('\n');
  const kept: string[] = [];
  let used = 0;
  for (const line of lines) {
    const add = utf8ByteLength(line) + (kept.length > 0 ? 1 : 0);
    if (used + add > budget) {
      if (kept.length === 0) {
        let out = '';
        for (const ch of line) {
          const b = utf8ByteLength(ch);
          if (used + b > budget) break;
          out += ch;
          used += b;
        }
        kept.push(out);
      }
      break;
    }
    kept.push(line);
    used += add;
  }
  return kept.join('\n') + suffix;
}

export function prependGraphContextToPrompt(
  question: string,
  context: KbNodesChatContextPayload | null | undefined,
  maxUtf8Bytes = 14800,
): string {
  if (!context || !context.context_markdown.trim()) return question;
  const header = `以下是用户在知识图谱中导入的专题背景（${context.title}，共 ${context.node_count} 个节点、${context.edge_count} 条关联）：\n\n`;
  const footer = `\n\n---\n用户问题：\n${question}`;
  const overhead = utf8ByteLength(header) + utf8ByteLength(footer);
  const bodyBudget = Math.max(512, maxUtf8Bytes - overhead);
  const body = truncateUtf8(context.context_markdown.trim(), bodyBudget);
  return `${header}${body}${footer}`;
}

export function GraphContextCard({
  context,
  applied = false,
  onClear,
}: {
  context: KbNodesChatContextPayload;
  applied?: boolean;
  onClear: () => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const previewItems = context.items.slice(0, 8);
  const extraCount = Math.max(0, context.items.length - previewItems.length);

  return (
    <section
      className={`chat-graph-context-card${applied ? ' is-applied' : ''}`}
      data-testid="chat-graph-context-card"
      aria-label="图谱知识背景"
    >
      <div className="chat-graph-context-head">
        <div className="chat-graph-context-title">
          <span className="chat-graph-context-icon" aria-hidden="true">
            <Network size={14} strokeWidth={1.9} />
          </span>
          <div className="chat-graph-context-copy">
            <strong>
              已导入 {context.node_count} 个图谱节点作为本次会话背景
              {applied && <span className="chat-graph-context-badge">已带入对话</span>}
            </strong>
            <span>
              {context.title}
              {context.edge_count > 0 ? ` · ${context.edge_count} 条内部关联` : ''}
            </span>
          </div>
        </div>
        <div className="chat-graph-context-actions">
          <button
            type="button"
            className="chat-graph-context-toggle"
            aria-expanded={expanded}
            onClick={() => setExpanded(v => !v)}
          >
            {expanded ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
            <span>{expanded ? '收起详情' : '查看背景'}</span>
          </button>
          <button
            type="button"
            className="chat-graph-context-close"
            aria-label="移除图谱背景"
            title="移除图谱背景"
            onClick={onClear}
          >
            <X size={13} strokeWidth={2} aria-hidden="true" />
          </button>
        </div>
      </div>

      {previewItems.length > 0 && (
        <div className="chat-graph-context-pills">
          {previewItems.map(item => (
            <span key={item.id} className="chat-graph-context-pill" title={item.summary || item.title}>
              {item.title}
            </span>
          ))}
          {extraCount > 0 && <span className="chat-graph-context-pill is-more">+{extraCount} 项</span>}
        </div>
      )}

      {expanded && (
        <pre className="chat-graph-context-preview">{context.context_markdown}</pre>
      )}
    </section>
  );
}
