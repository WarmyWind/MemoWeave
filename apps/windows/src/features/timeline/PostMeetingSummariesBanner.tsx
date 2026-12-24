import {
  Check, CheckCircle2, CheckSquare, Clock, FilePlus2, Headphones, Loader2, Sparkles, Users,
} from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  dismissPostMeetingSummary,
  listPostMeetingSummaries,
  materializePostMeetingSummary,
  refinePostMeetingSummary,
  type PostMeetingSummary,
} from '../../bridge';
import { subscribeStateChange } from '../../lib/useEventSync';
import { formatMeetingDurationZh } from '../settings/ergonomicsHelpers';

type CardAction = 'dismiss' | 'materialize' | 'refine';

export function PostMeetingSummariesBanner({
  memoryReady,
  refreshRevision = 0,
  onMaterialized,
}: {
  memoryReady: boolean;
  refreshRevision?: number;
  onMaterialized?: () => void;
}) {
  const [summaries, setSummaries] = useState<PostMeetingSummary[]>([]);
  const [busyById, setBusyById] = useState<Record<string, CardAction | undefined>>({});
  const alive = useRef(true);

  const setCardBusy = useCallback((id: string, action?: CardAction) => {
    setBusyById(prev => {
      if (!action) {
        if (!(id in prev)) return prev;
        const next = { ...prev };
        delete next[id];
        return next;
      }
      return { ...prev, [id]: action };
    });
  }, []);

  const load = useCallback(async () => {
    if (!memoryReady) {
      setSummaries([]);
      return;
    }
    try {
      const list = await listPostMeetingSummaries();
      if (alive.current) setSummaries(list.filter(item => !item.dismissed));
    } catch {
      // non-fatal
    }
  }, [memoryReady]);

  useEffect(() => {
    alive.current = true;
    void load();
    if (!memoryReady) return () => { alive.current = false; };
    const unsub = subscribeStateChange(['data', 'notifications'], () => void load());
    return () => { alive.current = false; unsub(); };
  }, [memoryReady, refreshRevision, load]);

  async function handleDismiss(id: string) {
    if (busyById[id]) return;
    setCardBusy(id, 'dismiss');
    try {
      await dismissPostMeetingSummary(id);
      if (alive.current) {
        setSummaries(prev => prev.filter(item => item.id !== id));
      }
      toast.success('已收起会后摘要卡片');
    } catch (e) {
      toast.error((e as Error).message || '收起会后摘要失败');
    } finally {
      if (alive.current) setCardBusy(id, undefined);
    }
  }

  async function handleMaterialize(id: string) {
    if (busyById[id]) return;
    setCardBusy(id, 'materialize');
    try {
      const res = await materializePostMeetingSummary(id, true);
      if (alive.current) {
        setSummaries(prev => prev.map(item => (item.id === id ? res.summary : item)));
      }
      toast.success(res.message || '已写入时间线纪要与图谱');
      onMaterialized?.();
    } catch (e) {
      toast.error((e as Error).message || '写入时间线纪要与图谱失败');
    } finally {
      if (alive.current) setCardBusy(id, undefined);
    }
  }

  async function handleRefine(id: string) {
    if (busyById[id]) return;
    setCardBusy(id, 'refine');
    try {
      const res = await refinePostMeetingSummary(id);
      if (alive.current) {
        setSummaries(prev => prev.map(item => (item.id === id ? res.summary : item)));
      }
      if (res.used_ai) {
        toast.success(res.note || '已通过当前模型提炼会议纪要与行动项');
      } else {
        toast.info(res.note || '已提取会议要点与行动项');
      }
    } catch (e) {
      toast.error((e as Error).message || 'AI 提炼会议纪要与行动项失败');
    } finally {
      if (alive.current) setCardBusy(id, undefined);
    }
  }

  if (!memoryReady || summaries.length === 0) return null;

  return (
    <section className="tl-post-meeting-strip" aria-label="会议结束轻量摘要">
      {summaries.map(summary => {
        const cardBusy = busyById[summary.id];
        const isMaterialized = Boolean(summary.materialized_entry_id);
        const actionItems = summary.action_items ?? [];
        return (
          <article key={summary.id} className="tl-post-meeting-card">
            <div className="tl-post-meeting-head">
              <div className="tl-post-meeting-title-row">
                <span className="tl-post-meeting-badge">
                  <Headphones size={12} aria-hidden="true" />
                  <span>{summary.meeting_app || '会议摘要'}</span>
                </span>
                {summary.refined_by_ai && (
                  <span className="tl-post-meeting-ai-pill">
                    <Sparkles size={11} aria-hidden="true" />
                    <span>AI 已提炼</span>
                  </span>
                )}
                <span className="tl-post-meeting-meta">
                  <Clock size={11} aria-hidden="true" />
                  <span>{formatMeetingDurationZh(summary.duration_sec)}</span>
                  <span>· {summary.segment_count} 段记录</span>
                </span>
              </div>
              <button
                type="button"
                className="tl-chip-btn tl-post-meeting-dismiss"
                disabled={Boolean(cardBusy)}
                onClick={() => void handleDismiss(summary.id)}
              >
                <Check size={12} aria-hidden="true" />
                <span>{cardBusy === 'dismiss' ? '处理中…' : '知道了'}</span>
              </button>
            </div>

            {summary.speakers.length > 0 && (
              <div className="tl-post-meeting-speakers" aria-label="参会发言人">
                <Users size={11} aria-hidden="true" />
                {summary.speakers.map(speaker => (
                  <span key={speaker} className="tl-entity-pill is-person">{speaker}</span>
                ))}
              </div>
            )}

            {summary.key_points.length > 0 && (
              <ul className="tl-post-meeting-points">
                {summary.key_points.map((point, idx) => (
                  <li key={idx}>{point}</li>
                ))}
              </ul>
            )}

            {actionItems.length > 0 && (
              <div className="tl-post-meeting-todo-strip" aria-label="会议行动项">
                {actionItems.map((item, idx) => (
                  <span key={idx} className="tl-post-meeting-todo-pill">
                    <CheckSquare size={11} aria-hidden="true" />
                    <span>{item}</span>
                  </span>
                ))}
              </div>
            )}

            <div className="tl-post-meeting-actions">
              {isMaterialized ? (
                <span className="tl-post-meeting-materialized-badge" role="status">
                  <CheckCircle2 size={12} aria-hidden="true" />
                  <span>已写入时间线{summary.materialized_node_id ? '与图谱' : ''}</span>
                </span>
              ) : (
                <button
                  type="button"
                  className="tl-chip-btn tl-post-meeting-act-btn is-primary"
                  disabled={Boolean(cardBusy)}
                  onClick={() => void handleMaterialize(summary.id)}
                >
                  {cardBusy === 'materialize'
                    ? <Loader2 size={12} className="spin" aria-hidden="true" />
                    : <FilePlus2 size={12} aria-hidden="true" />}
                  <span>{cardBusy === 'materialize' ? '写入中…' : '转为时间线纪要与图谱'}</span>
                </button>
              )}
              <button
                type="button"
                className="tl-chip-btn tl-post-meeting-act-btn"
                disabled={Boolean(cardBusy)}
                onClick={() => void handleRefine(summary.id)}
              >
                {cardBusy === 'refine'
                  ? <Loader2 size={12} className="spin" aria-hidden="true" />
                  : <Sparkles size={12} aria-hidden="true" />}
                <span>{cardBusy === 'refine' ? '提炼中…' : 'AI 提炼纪要与行动项'}</span>
              </button>
            </div>
          </article>
        );
      })}
    </section>
  );
}
