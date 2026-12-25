import { useMemo, useState } from 'react';
import {
  Check,
  Compass,
  ExternalLink,
  Focus,
  GitBranch,
  MessageSquare,
  RefreshCw,
  Sparkles,
  X,
} from 'lucide-react';
import type { KbWeaveInsightItem, KbWorkstreamItem } from '../../bridge';
import {
  buildInsightAskPrompt,
  buildWorkstreamAskPrompt,
  formatInsightKindLabel,
  formatInsightSeverity,
  formatWorkstreamCadenceLabel,
  formatWorkstreamHealth,
  formatWorkstreamKindLabel,
  parseEvidenceRefTarget,
} from './weaveHelpers';

type CockpitTab = 'insights' | 'workstreams';
type InsightFilter =
  | 'active'
  | 'hidden_dependency'
  | 'contradiction_or_supersession'
  | 'recurring_bottleneck'
  | 'resolved';

const INSIGHT_FILTERS: ReadonlyArray<{ id: InsightFilter; label: string }> = [
  { id: 'active', label: '待关注' },
  { id: 'hidden_dependency', label: '隐性依赖' },
  { id: 'contradiction_or_supersession', label: '决策冲突' },
  { id: 'recurring_bottleneck', label: '反复卡点' },
  { id: 'resolved', label: '已处理' },
];

interface Props {
  open: boolean;
  loading?: boolean;
  insights: readonly KbWeaveInsightItem[];
  workstreams: readonly KbWorkstreamItem[];
  resolvingId?: string | null;
  onClose: () => void;
  onRefresh?: () => void;
  onOpenDeepWeave: () => void;
  onFocusNodeIds: (nodeIds: string[], label: string) => void;
  onOpenEvent?: (eventId: string) => void;
  onAskInChat?: (prompt: string, relatedNodeIds: string[]) => void;
  onResolveInsight?: (
    insight: KbWeaveInsightItem,
    status: 'accepted' | 'dismissed' | 'active',
  ) => void;
}

export function WorkstreamInsightsCockpit({
  open,
  loading = false,
  insights,
  workstreams,
  resolvingId = null,
  onClose,
  onRefresh,
  onOpenDeepWeave,
  onFocusNodeIds,
  onOpenEvent,
  onAskInChat,
  onResolveInsight,
}: Props) {
  const [tab, setTab] = useState<CockpitTab>('insights');
  const [filter, setFilter] = useState<InsightFilter>('active');

  const activeInsights = useMemo(
    () => insights.filter(i => i.status === 'active'),
    [insights],
  );

  const visibleInsights = useMemo(() => {
    if (filter === 'resolved') {
      return insights.filter(i => i.status !== 'active');
    }
    if (filter === 'active') {
      return activeInsights;
    }
    return activeInsights.filter(i => i.kind === filter);
  }, [insights, activeInsights, filter]);

  const activeWorkstreams = useMemo(
    () => workstreams.filter(w => !w.archived),
    [workstreams],
  );

  if (!open) return null;

  return (
    <aside
      className="weave-cockpit-panel"
      data-testid="workstream-insights-cockpit"
      aria-label="工作脉络洞察回馈面板"
    >
      <div className="weave-cockpit-head">
        <div className="weave-cockpit-tabs" role="tablist" aria-label="洞察面板视图">
          <button
            type="button"
            role="tab"
            className="weave-cockpit-tab"
            data-testid="cockpit-tab-insights"
            aria-selected={tab === 'insights'}
            onClick={() => setTab('insights')}
          >
            <Sparkles size={12.5} strokeWidth={2} aria-hidden="true" />
            <span>行动洞察 ({activeInsights.length})</span>
          </button>
          <button
            type="button"
            role="tab"
            className="weave-cockpit-tab"
            data-testid="cockpit-tab-workstreams"
            aria-selected={tab === 'workstreams'}
            onClick={() => setTab('workstreams')}
          >
            <GitBranch size={12.5} strokeWidth={2} aria-hidden="true" />
            <span>工作脉络 ({activeWorkstreams.length})</span>
          </button>
        </div>

        <div className="weave-cockpit-head-actions">
          {onRefresh && (
            <button
              type="button"
              className="weave-cockpit-icon-btn"
              title="刷新脉络与洞察"
              aria-label="刷新脉络与洞察"
              disabled={loading}
              onClick={onRefresh}
            >
              <RefreshCw size={13.5} strokeWidth={1.9} className={loading ? 'spin' : undefined} aria-hidden="true" />
            </button>
          )}
          <button
            type="button"
            className="weave-cockpit-icon-btn"
            title="收起洞察面板"
            aria-label="收起工作脉络洞察面板"
            onClick={onClose}
          >
            <X size={14.5} strokeWidth={1.9} aria-hidden="true" />
          </button>
        </div>
      </div>

      {tab === 'insights' && (
        <div className="weave-cockpit-filters" role="group" aria-label="筛选洞察类别">
          {INSIGHT_FILTERS.map(f => (
            <button
              key={f.id}
              type="button"
              className="weave-filter-chip"
              aria-pressed={filter === f.id}
              onClick={() => setFilter(f.id)}
            >
              {f.label}
            </button>
          ))}
        </div>
      )}

      <div className="weave-cockpit-scroll">
        {tab === 'insights' ? (
          visibleInsights.length === 0 ? (
            <div className="weave-cockpit-empty" data-testid="cockpit-insights-empty">
              <Compass size={22} strokeWidth={1.7} style={{ color: 'var(--accent)' }} aria-hidden="true" />
              <h3>
                {filter === 'active'
                  ? '暂无待处理的工作洞察'
                  : filter === 'resolved'
                    ? '暂无已处理的洞察记录'
                    : '该类别下暂无待关注洞察'}
              </h3>
              <p>
                启动「AI 深度梳理」，由大模型跨文档发现隐性跨项目依赖、决策冲突更替、反复卡点与优先行动建议。
              </p>
              <button type="button" className="btn-primary" onClick={onOpenDeepWeave}>
                <Sparkles size={13} strokeWidth={2} aria-hidden="true" />
                <span>启动 AI 深度梳理</span>
              </button>
            </div>
          ) : (
            visibleInsights.map(insight => {
              const sev = formatInsightSeverity(insight.severity);
              const kindLabel = formatInsightKindLabel(insight.kind);
              const firstEventEv = (insight.evidence_refs ?? [])
                .map(parseEvidenceRefTarget)
                .find(target => target?.kind === 'event');
              const isBusy = resolvingId === insight.id;
              return (
                <article
                  key={insight.id}
                  className={`weave-card is-${sev.tone}`}
                  data-testid={`weave-insight-card-${insight.id}`}
                >
                  <div className="weave-card-badges">
                    <span className={`weave-badge is-${sev.tone}`}>{sev.label}</span>
                    <span className="weave-badge">{kindLabel}</span>
                    {insight.status !== 'active' && (
                      <span className="weave-badge is-positive">
                        {insight.status === 'accepted' ? '已采纳' : '已处理'}
                      </span>
                    )}
                  </div>

                  <h4 className="weave-card-title">{insight.title}</h4>
                  {insight.summary && <p className="weave-card-summary">{insight.summary}</p>}

                  {insight.action_suggestion && (
                    <div className="weave-action-callout">
                      <strong>建议下一步：</strong>
                      <span>{insight.action_suggestion}</span>
                    </div>
                  )}

                  <div className="weave-card-actions">
                    {insight.related_node_ids.length > 0 && (
                      <button
                        type="button"
                        className="weave-card-btn"
                        onClick={() => onFocusNodeIds(insight.related_node_ids, insight.title)}
                      >
                        <Focus size={11.5} strokeWidth={2} aria-hidden="true" />
                        <span>图谱高亮</span>
                      </button>
                    )}
                    {firstEventEv && onOpenEvent && (
                      <button
                        type="button"
                        className="weave-card-btn"
                        onClick={() => onOpenEvent(firstEventEv.id)}
                      >
                        <ExternalLink size={11.5} strokeWidth={2} aria-hidden="true" />
                        <span>查看依据</span>
                      </button>
                    )}
                    {onAskInChat && (
                      <button
                        type="button"
                        className="weave-card-btn"
                        onClick={() =>
                          onAskInChat(buildInsightAskPrompt(insight), insight.related_node_ids)
                        }
                      >
                        <MessageSquare size={11.5} strokeWidth={2} aria-hidden="true" />
                        <span>带入对话</span>
                      </button>
                    )}
                    {insight.status === 'active' && onResolveInsight && (
                      <>
                        <button
                          type="button"
                          className="weave-card-btn is-positive"
                          disabled={isBusy}
                          onClick={() => onResolveInsight(insight, 'accepted')}
                        >
                          <Check size={11.5} strokeWidth={2.2} aria-hidden="true" />
                          <span>已采纳</span>
                        </button>
                        <button
                          type="button"
                          className="weave-card-btn is-muted"
                          disabled={isBusy}
                          onClick={() => onResolveInsight(insight, 'dismissed')}
                        >
                          <span>暂不关注</span>
                        </button>
                      </>
                    )}
                  </div>
                </article>
              );
            })
          )
        ) : activeWorkstreams.length === 0 ? (
          <div className="weave-cockpit-empty" data-testid="cockpit-workstreams-empty">
            <GitBranch size={22} strokeWidth={1.7} style={{ color: 'var(--accent)' }} aria-hidden="true" />
            <h3>尚未合成工作脉络档案</h3>
            <p>
              运行「AI 深度梳理」后，系统将自动跨文档、会议与时间线串联周期运营、专项推进与制度治理脉络。
            </p>
            <button type="button" className="btn-primary" onClick={onOpenDeepWeave}>
              <Sparkles size={13} strokeWidth={2} aria-hidden="true" />
              <span>启动 AI 深度梳理</span>
            </button>
          </div>
        ) : (
          activeWorkstreams.map(ws => {
            const health = formatWorkstreamHealth(ws.health_status);
            const kindLabel = formatWorkstreamKindLabel(ws.workstream_kind);
            const cadenceLabel = formatWorkstreamCadenceLabel(ws.cadence);
            return (
              <article
                key={ws.id}
                className={`weave-card is-${health.tone}`}
                data-testid={`weave-workstream-card-${ws.id}`}
              >
                <div className="weave-card-badges">
                  <span className={`weave-badge is-${health.tone}`}>{health.label}</span>
                  <span className="weave-badge">{kindLabel}</span>
                  {cadenceLabel && <span className="weave-badge">{cadenceLabel}</span>}
                </div>

                <h4 className="weave-card-title">{ws.title}</h4>
                {(ws.current_state || ws.summary_md) && (
                  <p className="weave-card-summary">{ws.current_state || ws.summary_md}</p>
                )}

                {ws.milestones && ws.milestones.length > 0 && (
                  <div className="weave-milestones" aria-label="关键演进节点">
                    {ws.milestones.slice(0, 3).map((m, idx) => (
                      <div key={`${ws.id}-ms-${idx}`} className="weave-milestone-item">
                        {m.date && <span className="weave-milestone-date">{m.date}</span>}
                        <span>{m.title}</span>
                      </div>
                    ))}
                  </div>
                )}

                <div className="weave-card-actions">
                  {ws.member_node_ids.length > 0 && (
                    <button
                      type="button"
                      className="weave-card-btn"
                      onClick={() => onFocusNodeIds(ws.member_node_ids, ws.title)}
                    >
                      <Focus size={11.5} strokeWidth={2} aria-hidden="true" />
                      <span>图谱聚焦脉络 ({ws.member_node_ids.length})</span>
                    </button>
                  )}
                  {onAskInChat && (
                    <button
                      type="button"
                      className="weave-card-btn"
                      onClick={() =>
                        onAskInChat(buildWorkstreamAskPrompt(ws), ws.member_node_ids)
                      }
                    >
                      <MessageSquare size={11.5} strokeWidth={2} aria-hidden="true" />
                      <span>带入对话复盘</span>
                    </button>
                  )}
                </div>
              </article>
            );
          })
        )}
      </div>
    </aside>
  );
}
