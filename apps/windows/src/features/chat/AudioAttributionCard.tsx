import { useCallback, useEffect, useRef, useState } from 'react';
import { Check, Clock, FolderKanban, FolderPlus, Mic, MessageSquare, Sparkles, X } from 'lucide-react';
import { toast } from 'sonner';
import {
  getPendingAudioAttributions,
  resolveAudioAttribution,
  type AudioAttributionOption,
  type PendingAudioAttribution,
} from '../../bridge';
import { subscribeStateChange } from '../../lib/useEventSync';
import '../import/folder-import.css';
import { WeaveLogo } from './WeaveLogo';

const DEFAULT_FALLBACK_OPTIONS: AudioAttributionOption[] = [
  {
    id: 'opt_standalone_fallback',
    label: '单独存档（与项目无关）',
    decision: 'standalone',
    project_id: null,
    confidence: null,
    recommended: true,
  },
  {
    id: 'opt_create_project_fallback',
    label: '新建独立项目',
    decision: 'create_project',
    project_id: null,
    confidence: null,
    recommended: false,
  },
];

/**
 * Ensures every audio attribution prompt always provides >= 2 clickable preset
 * options (never forcing free-text typing).
 */
export function ensureAttributionOptions(item: PendingAudioAttribution): AudioAttributionOption[] {
  const existing = Array.isArray(item.options) ? [...item.options] : [];
  if (existing.length >= 2) return existing;
  const seen = new Set(existing.map(o => o.decision));
  for (const fallback of DEFAULT_FALLBACK_OPTIONS) {
    if (!seen.has(fallback.decision)) {
      existing.push(fallback);
      seen.add(fallback.decision);
    }
  }
  return existing;
}

export function AudioAttributionBannerView({
  pendingCount,
  onOpenChat,
  onLater,
}: {
  pendingCount: number;
  onOpenChat: () => void;
  onLater: () => void;
}) {
  if (!Number.isFinite(pendingCount) || pendingCount <= 0) return null;
  return (
    <div className="audio-attr-banner" role="region" aria-label="待确认语音项目归属" data-testid="audio-attribution-banner">
      <div className="audio-attr-banner-main">
        <span className="audio-attr-banner-icon" aria-hidden="true">
          <Mic size={14} strokeWidth={1.9} />
        </span>
        <div className="audio-attr-banner-copy">
          <strong>发现 {pendingCount} 条待确认项目归属的语音记录</strong>
          <span>一键点击归入对应项目、新建独立项目或单独存档，保持知识图谱整洁准确。</span>
        </div>
      </div>
      <div className="audio-attr-banner-actions">
        <button
          type="button"
          className="btn-primary audio-attr-banner-cta"
          data-testid="audio-attribution-open-btn"
          onClick={onOpenChat}
        >
          <MessageSquare size={13} strokeWidth={1.9} aria-hidden="true" />
          <span>进入对话确认归属</span>
        </button>
        <button type="button" className="btn-ghost" onClick={onLater}>
          稍后
        </button>
      </div>
    </div>
  );
}

export function AudioAttributionBanner({
  memoryReady,
  refreshRevision = 0,
  onOpenInChat,
}: {
  memoryReady: boolean;
  refreshRevision?: number;
  onOpenInChat: () => void;
}) {
  const [pendingCount, setPendingCount] = useState(0);
  const [dismissedCount, setDismissedCount] = useState<number | null>(null);
  const alive = useRef(true);

  const load = useCallback(async () => {
    if (!memoryReady) {
      setPendingCount(0);
      return;
    }
    try {
      const res = await getPendingAudioAttributions();
      if (!alive.current) return;
      const safeCount = typeof res.pending_count === 'number' && Number.isFinite(res.pending_count)
        ? res.pending_count
        : (Array.isArray(res.items) ? res.items.length : 0);
      setPendingCount(safeCount);
      if (safeCount === 0) {
        setDismissedCount(null);
      }
    } catch {
      // non-fatal
    }
  }, [memoryReady]);

  useEffect(() => {
    alive.current = true;
    void load();
    if (!memoryReady) return () => { alive.current = false; };
    const unsub = subscribeStateChange(['data', 'notifications'], () => void load());
    return () => {
      alive.current = false;
      unsub();
    };
  }, [memoryReady, refreshRevision, load]);

  if (!memoryReady || pendingCount <= 0 || dismissedCount === pendingCount) return null;

  return (
    <AudioAttributionBannerView
      pendingCount={pendingCount}
      onOpenChat={onOpenInChat}
      onLater={() => setDismissedCount(pendingCount)}
    />
  );
}

export function AudioAttributionCard({
  items,
  busyId,
  onChooseOption,
  onClose,
}: {
  items: PendingAudioAttribution[];
  busyId?: string | null;
  onChooseOption: (item: PendingAudioAttribution, option: AudioAttributionOption) => void;
  onClose?: () => void;
}) {
  if (!items.length) return null;

  return (
    <article className="chat-message" data-testid="audio-attribution-card">
      <div className="chat-ai-row">
        <span className="chat-ai-avatar" aria-hidden="true">
          <WeaveLogo size={14} />
        </span>
        <div className="chat-ai-body">
          <section className="audio-attr-card" aria-label="语音项目归属确认">
            <header className="audio-attr-card-head">
              <div className="audio-attr-card-title">
                <span className="audio-attr-badge">
                  <Sparkles size={12} strokeWidth={1.9} aria-hidden="true" />
                  <span>语音项目归属确认</span>
                </span>
                <span className="audio-attr-count">待确认 {items.length} 条</span>
              </div>
              {onClose && (
                <button
                  type="button"
                  className="btn-ghost audio-attr-close"
                  aria-label="收起语音归属确认"
                  onClick={onClose}
                >
                  <X size={14} strokeWidth={1.8} aria-hidden="true" />
                  <span>稍后处理</span>
                </button>
              )}
            </header>

            <p className="audio-attr-intro">
              以下语音片段涉及候选项目或语境较接近，请直接点选归属方案（无需手动输入），确认后立即同步到时间线与知识图谱：
            </p>

            <div className="audio-attr-list">
              {items.map(item => {
                const options = ensureAttributionOptions(item);
                const isBusy = busyId === item.id;
                return (
                  <div key={item.id} className="audio-attr-item" data-attribution-id={item.id}>
                    <div className="audio-attr-item-meta">
                      <span className="audio-attr-time">
                        <Clock size={11} strokeWidth={1.8} aria-hidden="true" />
                        <span>{item.recorded_at}</span>
                      </span>
                      {item.confidence > 0 && (
                        <span className="audio-attr-conf">
                          最高匹配度 {Math.round(item.confidence * 100)}%
                        </span>
                      )}
                    </div>
                    <blockquote className="audio-attr-excerpt">
                      “{item.transcript_excerpt || '（无转写摘要）'}”
                    </blockquote>
                    <div className="audio-attr-options" role="group" aria-label={`为 ${item.recorded_at} 语音选择项目归属`}>
                      {options.map(opt => {
                        const isLink = opt.decision === 'link_project';
                        const isCreate = opt.decision === 'create_project';
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            className={`audio-attr-opt-btn${opt.recommended ? ' is-recommended' : ''}`}
                            data-decision={opt.decision}
                            disabled={Boolean(busyId)}
                            onClick={() => onChooseOption(item, opt)}
                          >
                            {isLink ? (
                              <FolderKanban size={13} strokeWidth={1.85} aria-hidden="true" />
                            ) : isCreate ? (
                              <FolderPlus size={13} strokeWidth={1.85} aria-hidden="true" />
                            ) : (
                              <Check size={13} strokeWidth={1.85} aria-hidden="true" />
                            )}
                            <span>{isBusy ? '处理中…' : opt.label}</span>
                            {typeof opt.confidence === 'number' && opt.confidence > 0 && (
                              <span className="audio-attr-opt-score">{Math.round(opt.confidence * 100)}%</span>
                            )}
                            {opt.recommended && <span className="audio-attr-rec-pill">推荐</span>}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </div>
          </section>
        </div>
      </div>
    </article>
  );
}

/**
 * Stateful Chat-embedded controller that loads pending audio attributions,
 * shows either a compact banner or the full interactive disambiguation card,
 * and handles 1-click resolution with Sonner toast & view refresh.
 */
export function ChatAudioAttributionSession({
  memoryReady,
  openTriggerNonce = 0,
  onResolved,
  onExpandedChange,
}: {
  memoryReady: boolean;
  openTriggerNonce?: number;
  onResolved?: () => void;
  onExpandedChange?: (expanded: boolean) => void;
}) {
  const [items, setItems] = useState<PendingAudioAttribution[]>([]);
  const [expanded, setExpanded] = useState(false);
  const [dismissedCount, setDismissedCount] = useState<number | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const alive = useRef(true);

  const load = useCallback(async () => {
    if (!memoryReady) {
      setItems([]);
      return;
    }
    try {
      const res = await getPendingAudioAttributions();
      if (!alive.current) return;
      setItems(res.items);
      if (res.items.length === 0) {
        setExpanded(false);
        setDismissedCount(null);
      }
    } catch {
      // non-fatal
    }
  }, [memoryReady]);

  useEffect(() => {
    alive.current = true;
    void load();
    if (!memoryReady) return () => { alive.current = false; };
    const unsub = subscribeStateChange(['data', 'notifications'], () => void load());
    return () => {
      alive.current = false;
      unsub();
    };
  }, [memoryReady, load]);

  useEffect(() => {
    onExpandedChange?.(expanded && items.length > 0);
  }, [expanded, items.length, onExpandedChange]);

  useEffect(() => {
    if (openTriggerNonce > 0) {
      setDismissedCount(null);
      setExpanded(true);
      void load();
    }
  }, [openTriggerNonce, load]);

  async function handleChoose(item: PendingAudioAttribution, opt: AudioAttributionOption) {
    if (busyId) return;
    setBusyId(item.id);
    try {
      const res = await resolveAudioAttribution({
        attribution_id: item.id,
        decision: opt.decision,
        project_id: opt.project_id ?? null,
      });
      if (!alive.current) return;
      setItems(prev => prev.filter(x => x.id !== item.id));
      if (opt.decision === 'link_project' && res.matched_project_title) {
        toast.success(`已归入项目「${res.matched_project_title}」`);
      } else if (opt.decision === 'create_project') {
        toast.success(`已新建独立项目「${res.matched_project_title || '语音专项'}」并关联`);
      } else {
        toast.success('已将该条语音单独存档（不归入项目）');
      }
      if (res.pending_count === 0) setExpanded(false);
      onResolved?.();
    } catch (e) {
      toast.error((e as Error).message || '确认语音归属失败');
    } finally {
      if (alive.current) setBusyId(null);
    }
  }

  if (!memoryReady || items.length === 0) return null;

  if (expanded) {
    return (
      <AudioAttributionCard
        items={items}
        busyId={busyId}
        onChooseOption={(item, opt) => void handleChoose(item, opt)}
        onClose={() => {
          setExpanded(false);
          setDismissedCount(items.length);
        }}
      />
    );
  }

  if (dismissedCount === items.length) return null;

  return (
    <AudioAttributionBannerView
      pendingCount={items.length}
      onOpenChat={() => setExpanded(true)}
      onLater={() => setDismissedCount(items.length)}
    />
  );
}
