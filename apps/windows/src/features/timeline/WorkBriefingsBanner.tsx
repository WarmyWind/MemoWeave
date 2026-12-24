import {
  AlertTriangle, Calendar, Check, CheckSquare, FileText, Loader2, Sparkles, TrendingUp,
} from 'lucide-react';
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import Markdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { toast } from 'sonner';
import {
  dismissWorkBriefing,
  listWorkBriefings,
  refineWorkBriefing,
  type WorkBriefing,
} from '../../bridge';
import { subscribeStateChange } from '../../lib/useEventSync';
import { normalizeCjkBold } from '../chat/markdownUtils';
import {
  formatBriefingKindLabel,
  resolveBriefingBodyView,
} from '../settings/r38ProfileBriefingHelpers';

export type BriefingAction = 'refine' | 'dismiss';

const BRIEFING_MD_COMPONENTS = {
  table: ({ children }: { children?: ReactNode }) => (
    <div className="md-table-wrap">
      <table>{children}</table>
    </div>
  ),
  a: ({ children, href }: { children?: ReactNode; href?: string }) => (
    <span>
      {children}
      {href && <span className="muted">（{href}）</span>}
    </span>
  ),
  img: ({ alt }: { alt?: string }) => <span className="muted">[图片：{alt || '未命名'}]</span>,
};

export function WorkBriefingCard({
  briefing,
  busyAction,
  onRefine,
  onDismiss,
}: {
  briefing: WorkBriefing;
  busyAction?: BriefingAction;
  onRefine: (id: string) => void;
  onDismiss: (id: string) => void;
}) {
  const bodyView = resolveBriefingBodyView(briefing);
  const progress = briefing.progress_items ?? [];
  const todos = briefing.open_todos ?? [];
  const conflicts = briefing.conflicts ?? [];
  const deadlines = briefing.deadlines ?? [];

  return (
    <article className="tl-briefing-card">
      <div className="tl-post-meeting-head">
        <div className="tl-post-meeting-title-row">
          <span className="tl-post-meeting-badge">
            <FileText size={12} aria-hidden="true" />
            <span>{formatBriefingKindLabel(briefing.kind)}</span>
          </span>
          <strong className="tl-briefing-title">{briefing.title}</strong>
          <span className="tl-post-meeting-meta">{briefing.period_label}</span>
          {briefing.refined_by_ai && (
            <span className="tl-post-meeting-ai-pill">
              <Sparkles size={11} aria-hidden="true" />
              <span>AI 已润色</span>
            </span>
          )}
        </div>
        <div className="tl-briefing-head-actions">
          <button
            type="button"
            className="tl-chip-btn tl-post-meeting-act-btn"
            disabled={Boolean(busyAction)}
            onClick={() => onRefine(briefing.id)}
          >
            {busyAction === 'refine' ? <Loader2 size={12} className="spin" aria-hidden="true" /> : <Sparkles size={12} aria-hidden="true" />}
            <span>{busyAction === 'refine' ? '润色中…' : 'AI 润色'}</span>
          </button>
          <button
            type="button"
            className="tl-chip-btn tl-post-meeting-dismiss"
            disabled={Boolean(busyAction)}
            onClick={() => onDismiss(briefing.id)}
          >
            <Check size={12} aria-hidden="true" />
            <span>{busyAction === 'dismiss' ? '处理中…' : '知道了'}</span>
          </button>
        </div>
      </div>

      {bodyView.mode === 'refined_markdown' ? (
        <div className="tl-briefing-markdown" data-testid="briefing-refined-markdown">
          <Markdown
            remarkPlugins={[remarkGfm]}
            skipHtml
            components={BRIEFING_MD_COMPONENTS}
          >
            {normalizeCjkBold(bodyView.markdown)}
          </Markdown>
        </div>
      ) : bodyView.mode === 'structured' ? (
        <div className="tl-briefing-grid" data-testid="briefing-structured-grid">
          {progress.length > 0 && (
            <div className="tl-briefing-sec">
              <h4><TrendingUp size={12} aria-hidden="true" />关键进展</h4>
              <ul>{progress.map((item, idx) => <li key={idx}>{item}</li>)}</ul>
            </div>
          )}
          {todos.length > 0 && (
            <div className="tl-briefing-sec">
              <h4><CheckSquare size={12} aria-hidden="true" />待办事项</h4>
              <ul>{todos.map((item, idx) => <li key={idx}>{item}</li>)}</ul>
            </div>
          )}
          {conflicts.length > 0 && (
            <div className="tl-briefing-sec is-warn">
              <h4><AlertTriangle size={12} aria-hidden="true" />待确认冲突</h4>
              <ul>{conflicts.map((item, idx) => <li key={idx}>{item}</li>)}</ul>
            </div>
          )}
          {deadlines.length > 0 && (
            <div className="tl-briefing-sec is-accent">
              <h4><Calendar size={12} aria-hidden="true" />近期截止日期</h4>
              <ul>{deadlines.map((item, idx) => <li key={idx}>{item}</li>)}</ul>
            </div>
          )}
        </div>
      ) : (
        <p className="tl-briefing-empty" data-testid="briefing-empty-state">
          {bodyView.message}
        </p>
      )}
    </article>
  );
}

export function WorkBriefingsBanner({
  memoryReady,
  refreshRevision = 0,
}: {
  memoryReady: boolean;
  refreshRevision?: number;
}) {
  const [briefings, setBriefings] = useState<WorkBriefing[]>([]);
  const [busyById, setBusyById] = useState<Record<string, BriefingAction | undefined>>({});
  const alive = useRef(true);

  const setCardBusy = useCallback((id: string, action?: BriefingAction) => {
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
      setBriefings([]);
      return;
    }
    try {
      const list = await listWorkBriefings(false);
      if (alive.current) setBriefings(list.filter(b => !b.dismissed));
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

  async function handleRefine(id: string) {
    if (busyById[id]) return;
    setCardBusy(id, 'refine');
    try {
      const res = await refineWorkBriefing(id);
      if (alive.current) {
        setBriefings(prev => prev.map(item => (item.id === id ? res.briefing : item)));
      }
      if (res.used_ai) {
        toast.success(res.note || '已使用当前模型润色工作简报');
      } else {
        toast.info(res.note || '已整理工作简报内容');
      }
    } catch (e) {
      toast.error((e as Error).message || 'AI 润色工作简报失败');
    } finally {
      if (alive.current) setCardBusy(id, undefined);
    }
  }

  async function handleDismiss(id: string) {
    if (busyById[id]) return;
    setCardBusy(id, 'dismiss');
    try {
      await dismissWorkBriefing(id);
      if (alive.current) setBriefings(prev => prev.filter(item => item.id !== id));
      toast.success('已收起工作简报');
    } catch (e) {
      toast.error((e as Error).message || '收起工作简报失败');
    } finally {
      if (alive.current) setCardBusy(id, undefined);
    }
  }

  if (!memoryReady || briefings.length === 0) return null;
  return (
    <section className="tl-briefing-strip" aria-label="定时工作简报">
      {briefings.map(briefing => (
        <WorkBriefingCard
          key={briefing.id}
          briefing={briefing}
          busyAction={busyById[briefing.id]}
          onRefine={id => void handleRefine(id)}
          onDismiss={id => void handleDismiss(id)}
        />
      ))}
    </section>
  );
}
