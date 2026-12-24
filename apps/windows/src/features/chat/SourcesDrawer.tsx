import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Copy, FileText, RotateCw, SlidersHorizontal, X } from 'lucide-react';
import type { ChatCitation } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import {
  isEvidenceCitation,
  isGraphContextCitation,
  summarizeCitationCounts,
} from './markdownUtils';

export function filterVisibleCitations(citations: ChatCitation[], usedIds?: Set<string>): ChatCitation[] {
  const evidence = citations.filter(c => isEvidenceCitation(c) && c.id.startsWith('S'));
  let selectedEvidence = evidence;
  if (usedIds) {
    const matched = evidence.filter(c => usedIds.has(c.id));
    if (matched.length) selectedEvidence = matched;
  }
  const contexts = citations.filter(c => isGraphContextCitation(c));
  return [...selectedEvidence, ...contexts];
}

export function cleanSnippetText(raw: string): string {
  return raw
    .replace(/```[^\n]*\n([\s\S]*?)```/g, '$1')
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/^\s*[-*]\s+\[[ xX]\]\s+/gm, '• ')
    .replace(/^\s*[-*]\s+/gm, '• ')
    .replace(/\*\*([^*\n]+)\*\*/g, '$1')
    .replace(/__([^_\n]+)__/g, '$1')
    .replace(/~~([^~\n]+)~~/g, '$1')
    .replace(/`([^`\n]+)`/g, '$1')
    .replace(/\[([^\]]+)\]\(([^)]+)\)/g, '$1')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}

function fileBadge(label: string, sourceKind?: string, id?: string): { ext: string; tone: string } {
  const kind = (sourceKind || '').toLowerCase();
  if (kind === 'microphone' || kind === 'system_audio' || kind === 'imported_audio' || kind === 'audio_recording' || kind === 'audio' || kind === 'voice' || kind.includes('audio')) {
    return { ext: '音频', tone: 'audio' };
  }
  if (kind === 'screen' || kind === 'screen_capture' || kind === 'imported_image') {
    return { ext: '截图', tone: 'media' };
  }
  if (kind === 'context' || (id && /^C\d{1,2}$/i.test(id))) {
    return { ext: '图谱', tone: 'context' };
  }
  const name = splitSourcePath(label).name;
  const dot = name.lastIndexOf('.');
  const raw = (dot >= 0 ? name.slice(dot + 1) : '').toLowerCase();
  if (raw === 'md' || raw === 'markdown') return { ext: 'MD', tone: 'md' };
  if (raw === 'docx' || raw === 'doc') return { ext: 'DOCX', tone: 'doc' };
  if (raw === 'xlsx' || raw === 'xls' || raw === 'csv') return { ext: raw.toUpperCase(), tone: 'sheet' };
  if (raw === 'pptx' || raw === 'ppt') return { ext: 'PPTX', tone: 'slide' };
  if (raw === 'pdf') return { ext: 'PDF', tone: 'pdf' };
  if (['wav', 'mp3', 'm4a', 'aac', 'flac', 'ogg', 'opus'].includes(raw)) return { ext: '音频', tone: 'audio' };
  if (['png', 'jpg', 'jpeg', 'webp'].includes(raw)) return { ext: raw.toUpperCase(), tone: 'media' };
  if (raw) return { ext: raw.slice(0, 4).toUpperCase(), tone: 'txt' };
  return { ext: 'DOC', tone: 'txt' };
}

export function MessageActionBar({
  copyText,
  citations,
  activeSources = false,
  onOpenSources,
  canAdjust = false,
  adjustDisabled = false,
  onAdjust,
  onRegenerate,
  regenerateDisabled = false,
  metaLabel,
}: {
  copyText?: string;
  citations: ChatCitation[];
  activeSources?: boolean;
  onOpenSources: () => void;
  canAdjust?: boolean;
  adjustDisabled?: boolean;
  onAdjust?: () => void;
  onRegenerate?: () => void;
  regenerateDisabled?: boolean;
  metaLabel?: string;
}) {
  const [copied, setCopied] = useState(false);
  const summary = useMemo(() => summarizeCitationCounts(citations), [citations]);

  async function copy() {
    if (!copyText) return;
    try {
      await navigator.clipboard.writeText(copyText);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      // clipboard unavailable
    }
  }

  return (
    <div className="chat-action-bar">
      {!!copyText && (
        <button
          type="button"
          className="chat-action-btn"
          onClick={() => void copy()}
          aria-label={copied ? '已复制回答' : '复制回答'}
          title={copied ? '已复制' : '复制'}
        >
          {copied ? <Check size={13} strokeWidth={2} aria-hidden="true" /> : <Copy size={13} strokeWidth={1.75} aria-hidden="true" />}
          <span>{copied ? '已复制' : '复制'}</span>
        </button>
      )}
      {onRegenerate && (
        <button
          type="button"
          className="chat-action-btn"
          disabled={regenerateDisabled}
          onClick={onRegenerate}
          aria-label="重新生成回答"
          title="重新生成"
        >
          <RotateCw size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>重新生成</span>
        </button>
      )}
      {summary.footerLabel && (
        <button
          type="button"
          className="sources-pill-btn"
          data-active={activeSources}
          aria-label="回答依据"
          aria-expanded={activeSources}
          onClick={onOpenSources}
        >
          <FileText size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>{summary.footerLabel}</span>
        </button>
      )}
      {canAdjust && onAdjust && (
        <button type="button" className="chat-action-btn" disabled={adjustDisabled} onClick={onAdjust}>
          <SlidersHorizontal size={13} strokeWidth={1.75} aria-hidden="true" />
          <span>调整范围</span>
        </button>
      )}
      {metaLabel && <span className="chat-action-meta">{metaLabel}</span>}
    </div>
  );
}

function SourceCard({ citation, highlighted }: { citation: ChatCitation; highlighted: boolean }) {
  const [expanded, setExpanded] = useState(highlighted);
  const ref = useRef<HTMLElement>(null);
  const { folder, name } = splitSourcePath(citation.label);
  const badge = fileBadge(citation.label, citation.source_kind, citation.id);
  const text = useMemo(() => cleanSnippetText(citation.text || ''), [citation.text]);
  const long = text.length > 180 || text.split('\n').length > 4;

  useEffect(() => {
    if (highlighted) {
      setExpanded(true);
      ref.current?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    }
  }, [highlighted]);

  return (
    <article ref={ref} className="source-card" data-active={highlighted} data-citation={citation.id}>
      <div className="source-card-head">
        <span className="source-ext-badge" data-tone={badge.tone}>{badge.ext}</span>
        <strong className="source-card-title" title={citation.label}>{name || citation.label}</strong>
        <span className="source-id-chip">{citation.id}</span>
      </div>
      {folder && <p className="source-card-path" title={folder}>{folder}</p>}
      {text ? (
        <div className="source-card-body">
          <p className={expanded ? '' : 'is-clamped'}>{text}</p>
          <div className="source-card-meta">
            {citation.truncated && <span className="muted">仅展示部分原文</span>}
            {long && (
              <button type="button" className="source-expand-btn" onClick={() => setExpanded(v => !v)}>
                {expanded ? '收起' : '展开全文'}
              </button>
            )}
          </div>
        </div>
      ) : (
        <p className="source-card-empty">
          {isGraphContextCitation(citation) ? '已由本地工作服务核验背景摘要。' : '当前片段仅含来源定位信息。'}
        </p>
      )}
    </article>
  );
}

export function SourcesDrawer({
  citations,
  activeCitationId,
  onClose,
}: {
  citations: ChatCitation[];
  activeCitationId?: string | null;
  onClose: () => void;
}) {
  const summary = useMemo(() => summarizeCitationCounts(citations), [citations]);
  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === 'Escape') onClose();
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  return (
    <aside className="sources-drawer" aria-label="回答依据">
      <header className="sources-drawer-header">
        <div>
          <h2>引用来源</h2>
          <p>{summary.drawerSubtitle}</p>
        </div>
        <button type="button" className="sources-close-btn" aria-label="关闭引用来源" onClick={onClose}>
          <X size={16} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </header>
      <div className="sources-drawer-list">
        {citations.map(c => (
          <SourceCard key={c.id} citation={c} highlighted={activeCitationId === c.id} />
        ))}
      </div>
    </aside>
  );
}
