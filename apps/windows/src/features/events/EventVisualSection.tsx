import { Eye, Image as ImageIcon, RefreshCw, X, ZoomIn } from 'lucide-react';
import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { toast } from 'sonner';
import {
  analyzeEventImageNow,
  getPerceptionStatus,
  readEventKeyframe,
} from '../../bridge';
import { VisualSummaryMarkdown } from './visualText';

function visualStatusBadge(status?: string | null): { text: string; tone?: 'warning' } | null {
  if (!status || status === 'none' || status === 'done') return null;
  if (status === 'pending') return { text: '待识图' };
  if (status === 'skipped_no_vision') return { text: '未启用识图' };
  if (status === 'failed') return { text: '识图未完成', tone: 'warning' };
  return null;
}

export function EventVisualSection({
  eventId,
  keyframePath,
  visualSummary,
  visualStatus,
  visualModel,
  onUpdated,
}: {
  eventId: string;
  keyframePath?: string | null;
  visualSummary?: string | null;
  visualStatus?: string | null;
  visualModel?: string | null;
  onUpdated?: () => void;
}) {
  const [dataUrl, setDataUrl] = useState<string | null>(null);
  const [loadingImg, setLoadingImg] = useState(false);
  const [imgError, setImgError] = useState('');
  const [visionReady, setVisionReady] = useState<boolean | null>(null);
  const [analyzing, setAnalyzing] = useState(false);
  const [localSummary, setLocalSummary] = useState<string | null | undefined>(visualSummary);
  const [localStatus, setLocalStatus] = useState<string | null | undefined>(visualStatus);
  const [localModel, setLocalModel] = useState<string | null | undefined>(visualModel);
  const [lightboxOpen, setLightboxOpen] = useState(false);

  useEffect(() => {
    setLocalSummary(visualSummary);
    setLocalStatus(visualStatus);
    setLocalModel(visualModel);
  }, [eventId, visualSummary, visualStatus, visualModel]);

  useEffect(() => {
    if (!keyframePath) {
      setDataUrl(null);
      setLoadingImg(false);
      setImgError('');
      return;
    }
    let alive = true;
    setLoadingImg(true);
    setImgError('');
    void readEventKeyframe(eventId)
      .then(kf => {
        if (alive) setDataUrl(kf.data_url);
      })
      .catch(e => {
        if (alive) {
          setDataUrl(null);
          setImgError((e as Error).message || '关键帧暂不可读取。');
        }
      })
      .finally(() => {
        if (alive) setLoadingImg(false);
      });
    return () => { alive = false; };
  }, [eventId, keyframePath]);

  useEffect(() => {
    if (!keyframePath) return;
    let alive = true;
    void getPerceptionStatus()
      .then(st => { if (alive) setVisionReady(st.vision_ready); })
      .catch(() => { if (alive) setVisionReady(false); });
    return () => { alive = false; };
  }, [keyframePath]);

  useEffect(() => {
    if (!lightboxOpen) return;
    function onKey(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setLightboxOpen(false);
      }
    }
    window.addEventListener('keydown', onKey, { capture: true });
    return () => window.removeEventListener('keydown', onKey, { capture: true });
  }, [lightboxOpen]);

  const hasContent = Boolean(keyframePath || localSummary || (localStatus && localStatus !== 'none'));
  if (!hasContent) return null;

  async function handleReanalyze() {
    if (analyzing || !keyframePath || !visionReady) return;
    setAnalyzing(true);
    try {
      const res = await analyzeEventImageNow(eventId);
      setLocalStatus(res.visual_status);
      setLocalSummary(res.visual_summary ?? null);
      setLocalModel(res.visual_model ?? null);
      if (res.visual_status === 'done') {
        toast.success('已完成画面识图分析');
      } else if (res.visual_status === 'skipped_no_vision') {
        toast.warning('当前模型不支持识图，请在模型设置中选择支持识图的模型');
      } else {
        toast.error('识图分析未完成，请稍后重试');
      }
      onUpdated?.();
    } catch (e) {
      toast.error((e as Error).message || '重新识图失败');
    } finally {
      setAnalyzing(false);
    }
  }

  const statusInfo = visualStatusBadge(localStatus);

  return (
    <section className="event-section event-visual-section" aria-label="画面关键帧与识图摘要">
      <div className="event-visual-head">
        <div className="event-visual-title">
          <h3>
            <ImageIcon size={14} aria-hidden="true" />
            画面关键帧与识图摘要
          </h3>
          {localModel && (
            <span className="event-visual-model">
              <Eye size={10} aria-hidden="true" />
              {localModel}
            </span>
          )}
          {statusInfo && (
            <span className="event-visual-badge" data-tone={statusInfo.tone}>
              {statusInfo.text}
            </span>
          )}
        </div>
        {keyframePath && (
          <button
            type="button"
            className="evidence-action event-visual-retry"
            disabled={analyzing || visionReady !== true}
            title={visionReady === false ? '需在「设置 → 模型与对话」选择支持识图的模型（如 glm-5.4 / gemini-4-neon）' : '使用当前支持识图的模型重新分析此关键帧'}
            onClick={() => void handleReanalyze()}
          >
            <RefreshCw size={12} className={analyzing ? 'llm-spin' : undefined} aria-hidden="true" />
            {analyzing ? '识图中…' : '重新识图'}
          </button>
        )}
      </div>

      {keyframePath && (
        <div className="event-visual-frame-wrap">
          {loadingImg ? (
            <div className="event-visual-skeleton" role="status">正在加载关键帧…</div>
          ) : dataUrl ? (
            <button
              type="button"
              className="event-visual-thumb"
              aria-label="点击放大查看关键帧"
              onClick={() => setLightboxOpen(true)}
            >
              <img src={dataUrl} alt="窗口关键帧缩略图" loading="lazy" />
              <span className="event-visual-zoom-hint" aria-hidden="true">
                <ZoomIn size={13} />点击放大
              </span>
            </button>
          ) : imgError ? (
            <p className="muted event-visual-err">{imgError}</p>
          ) : null}
        </div>
      )}

      {localSummary && (
        <div className="event-visual-summary">
          <VisualSummaryMarkdown text={localSummary} />
        </div>
      )}

      {lightboxOpen && dataUrl && createPortal(
        <div
          className="event-visual-lightbox"
          role="dialog"
          aria-modal="true"
          aria-label="关键帧大图预览"
          onClick={e => { if (e.target === e.currentTarget) setLightboxOpen(false); }}
        >
          <div className={`event-visual-lightbox-dialog${localSummary ? '' : ' no-caption'}`}>
            <div className="event-visual-lightbox-bar">
              <span>{localModel ? `识图模型：${localModel}` : '关键帧预览'}</span>
              <button
                type="button"
                className="event-visual-lightbox-close"
                aria-label="关闭大图预览"
                onClick={() => setLightboxOpen(false)}
              >
                <X size={16} aria-hidden="true" />关闭
              </button>
            </div>
            <div className="event-visual-lightbox-stage">
              <img src={dataUrl} alt="窗口关键帧原图" />
            </div>
            {localSummary && (
              <div className="event-visual-lightbox-caption">
                <VisualSummaryMarkdown text={localSummary} />
              </div>
            )}
          </div>
        </div>,
        document.body,
      )}
    </section>
  );
}
