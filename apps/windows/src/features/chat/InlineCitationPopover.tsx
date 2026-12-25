import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Clock, ExternalLink, FileText, FolderOpen, Loader2 } from 'lucide-react';
import { toast } from 'sonner';
import { openLocalSourceFile, type ChatCitation } from '../../bridge';
import { splitSourcePath } from '../../lib/formatPath';
import { resolveCitationEvidenceMeta } from './chatEvidenceInsights';
import { cleanSnippetText, isOpenableLocalSource } from './SourcesDrawer';

export interface CitationPopoverPlacement {
  align: 'left' | 'center' | 'right';
  placement: 'top' | 'bottom';
}

export function resolveCitationFileBadge(
  label: string,
  sourceKind?: string,
  id?: string,
): { ext: string; tone: string } {
  const kind = (sourceKind || '').toLowerCase();
  if (
    kind === 'microphone' ||
    kind === 'system_audio' ||
    kind === 'imported_audio' ||
    kind === 'audio_recording' ||
    kind === 'audio' ||
    kind === 'voice' ||
    kind.includes('audio')
  ) {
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

/**
 * Pure boundary-safe popover placement calculator so inline citation preview cards
 * never clip off the left, right, or top edges of the Chat scroll container.
 */
export function computeCitationPopoverPlacement(
  chipRect: { left: number; right: number; top: number; bottom: number },
  boundsRect: { left: number; right: number; top: number; bottom: number },
  cardWidth = 304,
  cardHeight = 168,
): CitationPopoverPlacement {
  const chipCenterX = (chipRect.left + chipRect.right) / 2;
  const halfCard = cardWidth / 2;
  let align: 'left' | 'center' | 'right' = 'center';
  if (chipCenterX - halfCard < boundsRect.left + 12) {
    align = 'left';
  } else if (chipCenterX + halfCard > boundsRect.right - 12) {
    align = 'right';
  }
  const spaceAbove = chipRect.top - boundsRect.top;
  const spaceBelow = boundsRect.bottom - chipRect.bottom;
  const placement: 'top' | 'bottom' =
    spaceAbove < cardHeight + 12 && spaceBelow > spaceAbove ? 'bottom' : 'top';
  return { align, placement };
}

export function InlineCitationBadge({
  hit,
  onOpen,
}: {
  hit: ChatCitation;
  onOpen?: (id: string) => void;
}) {
  const isContext = hit.source_kind === 'context' || /^C\d{1,2}$/i.test(hit.id);
  const { folder, name } = splitSourcePath(hit.label);
  const shortName = name || hit.label;
  const rawText = hit.text?.trim() || (isContext ? '已由本地工作服务核验背景摘要。' : '');
  const snippet = useMemo(() => cleanSnippetText(rawText).slice(0, 160), [rawText]);
  const badge = useMemo(() => resolveCitationFileBadge(hit.label, hit.source_kind, hit.id), [hit.label, hit.source_kind, hit.id]);
  const evidenceMeta = useMemo(() => resolveCitationEvidenceMeta(hit), [hit]);
  const canOpenFile = useMemo(() => isOpenableLocalSource(hit), [hit]);

  const [hovered, setHovered] = useState(false);
  const [pos, setPos] = useState<CitationPopoverPlacement>({ align: 'center', placement: 'top' });
  const [openingMode, setOpeningMode] = useState<'open' | 'reveal' | null>(null);
  const wrapRef = useRef<HTMLSpanElement>(null);
  const closeTimerRef = useRef<number | null>(null);

  const clearCloseTimer = useCallback(() => {
    if (closeTimerRef.current !== null) {
      window.clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  }, []);

  useEffect(() => () => clearCloseTimer(), [clearCloseTimer]);

  const updatePlacement = useCallback(() => {
    const el = wrapRef.current;
    if (!el || typeof window === 'undefined') return;
    const chipRect = el.getBoundingClientRect();
    const scrollHost = el.closest('.chat-scroll-viewport, .chat-messages');
    const boundsRect = scrollHost
      ? scrollHost.getBoundingClientRect()
      : { left: 0, right: window.innerWidth, top: 48, bottom: window.innerHeight };
    setPos(computeCitationPopoverPlacement(chipRect, boundsRect));
  }, []);

  const openCard = useCallback(() => {
    clearCloseTimer();
    updatePlacement();
    setHovered(true);
  }, [clearCloseTimer, updatePlacement]);

  const scheduleClose = useCallback(() => {
    clearCloseTimer();
    closeTimerRef.current = window.setTimeout(() => {
      closeTimerRef.current = null;
      setHovered(false);
    }, 140);
  }, [clearCloseTimer]);

  useEffect(() => {
    if (!hovered) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setHovered(false);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [hovered]);

  async function handleFileAction(revealOnly: boolean) {
    if (!canOpenFile || openingMode) return;
    setOpeningMode(revealOnly ? 'reveal' : 'open');
    try {
      const res = await openLocalSourceFile(hit.label, revealOnly);
      toast.success(res.message || (revealOnly ? '已在资源管理器中定位文件' : '已打开原始文件'));
    } catch (err) {
      toast.warning(err instanceof Error ? err.message : '未找到对应的本地原始文件');
    } finally {
      setOpeningMode(null);
    }
  }

  return (
    <span
      ref={wrapRef}
      className="inline-citation-wrap"
      data-open={hovered ? 'true' : undefined}
      onMouseEnter={openCard}
      onMouseLeave={scheduleClose}
      onFocus={openCard}
      onBlur={e => {
        if (!wrapRef.current?.contains(e.relatedTarget as Node | null)) {
          scheduleClose();
        }
      }}
    >
      <button
        type="button"
        className="inline-citation-chip"
        data-citation-id={hit.id}
        data-kind={isContext ? 'context' : undefined}
        aria-label={`查看引用来源 ${hit.id}：${shortName}`}
        onClick={() => {
          setHovered(false);
          onOpen?.(hit.id);
        }}
      >
        {hit.id}
      </button>
      <span
        className="inline-citation-tooltip"
        role="tooltip"
        data-open={hovered ? 'true' : undefined}
        data-align={pos.align}
        data-placement={pos.placement}
        onMouseEnter={clearCloseTimer}
        onMouseLeave={scheduleClose}
      >
        <span className="inline-citation-card-head">
          <span className="source-ext-badge" data-tone={badge.tone}>{badge.ext}</span>
          <strong title={hit.label}>{hit.id} · {shortName}</strong>
        </span>
        {(folder || evidenceMeta.timestampLabel) && (
          <span className="inline-citation-card-meta">
            {evidenceMeta.timestampLabel && (
              <span className="inline-citation-time">
                <Clock size={10} strokeWidth={1.9} aria-hidden="true" />
                <span>{evidenceMeta.timestampLabel}</span>
              </span>
            )}
            {folder && <span className="inline-citation-card-path" title={folder}>{folder}</span>}
          </span>
        )}
        {snippet && <small>{snippet}{rawText.length > 160 ? '…' : ''}</small>}
        <span className="inline-citation-card-actions" data-testid="inline-citation-actions">
          {onOpen && (
            <button
              type="button"
              className="inline-citation-action-btn is-primary"
              onClick={e => {
                e.stopPropagation();
                setHovered(false);
                onOpen(hit.id);
              }}
            >
              <FileText size={11} strokeWidth={1.9} aria-hidden="true" />
              <span>查看依据</span>
            </button>
          )}
          {canOpenFile && (
            <>
              <button
                type="button"
                className="inline-citation-action-btn"
                disabled={openingMode !== null}
                onClick={e => {
                  e.stopPropagation();
                  void handleFileAction(false);
                }}
              >
                {openingMode === 'open'
                  ? <Loader2 size={11} className="spin" aria-hidden="true" />
                  : <ExternalLink size={11} strokeWidth={1.85} aria-hidden="true" />}
                <span>打开文件</span>
              </button>
              <button
                type="button"
                className="inline-citation-action-btn"
                disabled={openingMode !== null}
                title="在资源管理器中定位"
                aria-label="在资源管理器中定位文件"
                onClick={e => {
                  e.stopPropagation();
                  void handleFileAction(true);
                }}
              >
                {openingMode === 'reveal'
                  ? <Loader2 size={11} className="spin" aria-hidden="true" />
                  : <FolderOpen size={11} strokeWidth={1.85} aria-hidden="true" />}
              </button>
            </>
          )}
        </span>
      </span>
    </span>
  );
}
