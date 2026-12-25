import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Clock, Copy, ExternalLink, FileText, FolderOpen, Layers, Loader2, RotateCw, SlidersHorizontal, X } from 'lucide-react';
import { toast } from 'sonner';
import { openLocalSourceFile, type ChatCitation, type CrossModalLink } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import {
  formatModalityLabel,
  resolveCitationEvidenceMeta,
  summarizeCrossModalCitations,
  type EvidenceModality,
} from './chatEvidenceInsights';
import {
  isEvidenceCitation,
  isGraphContextCitation,
  summarizeCitationCounts,
} from './markdownUtils';

const GENERIC_SOURCE_LABELS = new Set([
  '',
  '关联来源',
  '已核验工作背景',
  '本次提问',
  '本轮对话上下文',
]);

export function isOpenableLocalSource(citation: ChatCitation): boolean {
  if (!citation || isGraphContextCitation(citation)) return false;
  const kind = (citation.source_kind || '').toLowerCase();
  if (kind === 'context' || kind === 'question' || kind === 'screen' || kind === 'screen_capture') {
    return false;
  }
  if ((citation.id || '').toLowerCase().startsWith('window:')) return false;
  const label = (citation.label || '').trim();
  if (!label || GENERIC_SOURCE_LABELS.has(label)) return false;
  if (label.endsWith('· 本次窗口观察') || label.endsWith('· 可见窗口')) return false;
  return true;
}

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
      toast.success('已复制回答内容');
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      toast.warning('未能访问系统剪贴板，请手动选中复制');
    }
  }

  return (
    <div className="chat-action-bar">
      {!!copyText && (
        <button
          type="button"
          className="chat-action-btn"
          data-copied={copied ? 'true' : undefined}
          onClick={() => void copy()}
          aria-label={copied ? '已复制回答' : '复制回答'}
          title={copied ? '已复制' : '复制 Markdown 回答'}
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
  const [openingMode, setOpeningMode] = useState<'open' | 'reveal' | null>(null);
  const [openNotice, setOpenNotice] = useState<{ tone: 'ok' | 'info' | 'warn'; text: string } | null>(null);
  const ref = useRef<HTMLElement>(null);
  const { folder, name } = splitSourcePath(citation.label);
  const badge = fileBadge(citation.label, citation.source_kind, citation.id);
  const evidenceMeta = useMemo(() => resolveCitationEvidenceMeta(citation), [citation]);
  const text = useMemo(() => cleanSnippetText(citation.text || ''), [citation.text]);
  const long = text.length > 180 || text.split('\n').length > 4;
  const canOpenFile = useMemo(() => isOpenableLocalSource(citation), [citation]);

  useEffect(() => {
    if (highlighted) {
      setExpanded(true);
      ref.current?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    }
  }, [highlighted]);

  async function triggerOpen(revealOnly: boolean) {
    if (!canOpenFile || openingMode) return;
    setOpeningMode(revealOnly ? 'reveal' : 'open');
    setOpenNotice(null);
    try {
      const res = await openLocalSourceFile(citation.label, revealOnly);
      setOpenNotice({
        tone: res.from_archive ? 'info' : 'ok',
        text: res.message || (revealOnly ? '已在资源管理器中定位文件。' : '已打开原文件。'),
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : '未找到对应的原始本地文件。';
      setOpenNotice({ tone: 'warn', text: msg });
    } finally {
      setOpeningMode(null);
    }
  }

  return (
    <article ref={ref} className="source-card" data-active={highlighted} data-citation={citation.id}>
      <div className="source-card-head">
        <span className="source-ext-badge" data-tone={badge.tone}>{badge.ext}</span>
        {canOpenFile ? (
          <button
            type="button"
            className="source-card-title is-link"
            title={`点击打开原文件：${citation.label}`}
            disabled={openingMode !== null}
            onClick={() => void triggerOpen(false)}
          >
            <span>{name || citation.label}</span>
          </button>
        ) : (
          <strong className="source-card-title" title={citation.label}>{name || citation.label}</strong>
        )}
        <span className="source-id-chip">{citation.id}</span>
      </div>
      {folder && <p className="source-card-path" title={folder}>{folder}</p>}
      {(evidenceMeta.timestampLabel || evidenceMeta.correlationReasons.length > 0 || evidenceMeta.modality === 'bookmark') && (
        <div className="source-card-evidence-tags">
          {evidenceMeta.modality === 'bookmark' && (
            <span className="source-evidence-pill is-modality">{evidenceMeta.modalityLabel}</span>
          )}
          {evidenceMeta.timestampLabel && (
            <span className="source-evidence-pill is-time">
              <Clock size={10.5} strokeWidth={1.9} aria-hidden="true" />
              <span>{evidenceMeta.timestampLabel}</span>
            </span>
          )}
          {evidenceMeta.correlationReasons.map(reason => (
            <span key={reason} className="source-evidence-pill is-reason">{reason}</span>
          ))}
        </div>
      )}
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
      {canOpenFile && (
        <div className="source-card-actions">
          <button
            type="button"
            className="source-open-btn is-primary"
            disabled={openingMode !== null}
            onClick={() => void triggerOpen(false)}
            title="使用系统默认应用打开原始文件"
          >
            {openingMode === 'open'
              ? <Loader2 size={12} className="spin" aria-hidden="true" />
              : <ExternalLink size={12} strokeWidth={1.8} aria-hidden="true" />}
            <span>打开原文件</span>
          </button>
          <button
            type="button"
            className="source-open-btn"
            disabled={openingMode !== null}
            onClick={() => void triggerOpen(true)}
            title="在资源管理器中定位文件位置"
          >
            {openingMode === 'reveal'
              ? <Loader2 size={12} className="spin" aria-hidden="true" />
              : <FolderOpen size={12} strokeWidth={1.8} aria-hidden="true" />}
            <span>定位文件</span>
          </button>
        </div>
      )}
      {openNotice && (
        <p className="source-card-status" data-tone={openNotice.tone} role="status">
          {openNotice.text}
        </p>
      )}
    </article>
  );
}

export function SourcesDrawer({
  citations,
  activeCitationId,
  crossModalLinks,
  onClose,
}: {
  citations: ChatCitation[];
  activeCitationId?: string | null;
  crossModalLinks?: CrossModalLink[];
  onClose: () => void;
}) {
  const [modalityFilter, setModalityFilter] = useState<'all' | EvidenceModality>('all');
  const summary = useMemo(() => summarizeCitationCounts(citations), [citations]);
  const crossSummary = useMemo(
    () => summarizeCrossModalCitations(citations, crossModalLinks),
    [citations, crossModalLinks],
  );

  useEffect(() => {
    setModalityFilter('all');
  }, [activeCitationId, citations]);

  const filteredCitations = useMemo(() => {
    if (modalityFilter === 'all') return citations;
    return citations.filter(c => resolveCitationEvidenceMeta(c).modality === modalityFilter);
  }, [citations, modalityFilter]);

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.key === 'Escape' && !e.defaultPrevented && !e.isComposing) {
        if (document.querySelector('dialog[open], [aria-modal="true"]')) return;
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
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
      {(crossSummary.summaryLabel || crossSummary.modalities.length >= 2) && (
        <div className="sources-cross-modal-bar" data-testid="sources-cross-modal-bar">
          {crossSummary.summaryLabel && (
            <span className="sources-cross-modal-pill">
              <Layers size={11.5} strokeWidth={1.9} aria-hidden="true" />
              <span>{crossSummary.summaryLabel}</span>
            </span>
          )}
          {crossSummary.modalities.length >= 2 && (
            <div className="sources-modality-filters" role="group" aria-label="按来源模态筛选">
              <button
                type="button"
                aria-pressed={modalityFilter === 'all'}
                onClick={() => setModalityFilter('all')}
              >
                全部 ({citations.length})
              </button>
              {crossSummary.modalities.map(mod => (
                <button
                  key={mod}
                  type="button"
                  aria-pressed={modalityFilter === mod}
                  onClick={() => setModalityFilter(mod)}
                >
                  {formatModalityLabel(mod)} ({crossSummary.counts[mod] ?? 0})
                </button>
              ))}
            </div>
          )}
        </div>
      )}
      <div className="sources-drawer-list">
        {filteredCitations.map(c => (
          <SourceCard key={c.id} citation={c} highlighted={activeCitationId === c.id} />
        ))}
      </div>
    </aside>
  );
}
