import { useCallback, useEffect, useState } from 'react';
import {
  Activity,
  FolderSync,
  GitBranch,
  Link2,
  RefreshCw,
  Sparkles,
  Target,
} from 'lucide-react';
import { kbGetHealthReport, type KbHealthReport } from '../../bridge';

export interface KbHealthPanelProps {
  connected: boolean;
  epochKey: string;
  onLocateOrphans: () => void;
  onFocusNode: (nodeId: string) => void;
  onOpenCurate: () => void;
  onOpenWatchedFolders?: () => void;
  initialReport?: KbHealthReport | null;
}

export function healthScoreTone(score: number): 'positive' | 'warning' {
  if (score >= 80) return 'positive';
  return 'warning';
}

export function KbHealthPanel({
  connected,
  epochKey,
  onLocateOrphans,
  onFocusNode,
  onOpenCurate,
  onOpenWatchedFolders,
  initialReport = null,
}: KbHealthPanelProps) {
  const [report, setReport] = useState<KbHealthReport | null>(initialReport);
  const [loading, setLoading] = useState(!initialReport && connected);

  const load = useCallback(async () => {
    if (!connected) return;
    setLoading(true);
    try {
      const next = await kbGetHealthReport();
      setReport(next);
    } catch {
      // Non-fatal
    } finally {
      setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    if (initialReport) {
      setReport(initialReport);
      setLoading(false);
      return;
    }
    if (!connected) return;
    let alive = true;
    setLoading(true);
    kbGetHealthReport()
      .then(next => {
        if (alive) setReport(next);
      })
      .catch(() => {})
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [connected, epochKey, initialReport]);

  if (!connected && !report) return null;

  const tone = report ? healthScoreTone(report.health_score) : 'positive';
  const topHubs = report?.top_hubs.slice(0, 5) ?? [];
  const dupCount = report?.duplicate_title_groups.length ?? 0;

  return (
    <section className="kb-health-panel" data-testid="kb-health-panel" aria-label="知识库体检">
      <div className="kb-health-top">
        <div className="kb-health-title-group">
          <span className="kb-health-heading">
            <Activity size={14} strokeWidth={2} aria-hidden="true" />
            <strong>知识库体检</strong>
          </span>
          {report ? (
            <span className="kb-health-score-badge" data-tone={tone} data-testid="kb-health-score">
              健康分 {report.health_score} / 100
            </span>
          ) : (
            <span className="kb-health-loading">正在体检…</span>
          )}
          {report && (
            <div className="kb-health-totals" aria-label="知识库总量统计">
              <span>项目 {report.total_projects}</span>
              <span>文档 {report.total_documents}</span>
              <span>人物 {report.total_people}</span>
              <span>语音 {report.total_audio_records}</span>
              <span>关系 {report.total_edges}</span>
            </div>
          )}
        </div>
        <button
          type="button"
          className="kb-health-refresh-btn"
          title="重新体检"
          aria-label="重新体检知识库"
          disabled={loading}
          onClick={() => void load()}
        >
          <RefreshCw size={12} strokeWidth={1.9} aria-hidden="true" />
        </button>
      </div>

      {report && (
        <div className="kb-health-grid">
          <div className="kb-health-metric">
            <div className="kb-health-metric-head">
              <span className="kb-health-metric-label">孤立节点 ({report.orphan_count})</span>
              {report.orphan_count > 0 && (
                <button
                  type="button"
                  className="kb-health-action-btn"
                  data-testid="kb-health-locate-orphans"
                  onClick={onLocateOrphans}
                >
                  <Target size={11} aria-hidden="true" />
                  <span>定位孤立节点</span>
                </button>
              )}
            </div>
            <small className="muted">
              {report.orphan_count === 0
                ? '所有活跃节点均已编织入关系网络'
                : `占比 ${Math.round(report.orphan_rate * 100)}%，建议关联到对应项目或主题`}
            </small>
          </div>

          <div className="kb-health-metric">
            <div className="kb-health-metric-head">
              <span className="kb-health-metric-label">未链接提及机会 ({report.unlinked_mention_opportunities})</span>
              <Link2 size={12} className="muted" aria-hidden="true" />
            </div>
            <small className="muted">
              {report.unlinked_mention_opportunities > 0
                ? '点击任意节点详情即可「一键关联」散落提及'
                : '当前文本提及均已建立双向关联'}
            </small>
          </div>

          <div className="kb-health-metric">
            <div className="kb-health-metric-head">
              <span className="kb-health-metric-label">同名重复组 ({dupCount})</span>
              {dupCount > 0 && (
                <button
                  type="button"
                  className="kb-health-action-btn"
                  data-testid="kb-health-open-curate"
                  onClick={onOpenCurate}
                >
                  <Sparkles size={11} aria-hidden="true" />
                  <span>去重梳理</span>
                </button>
              )}
            </div>
            <small className="muted">
              {dupCount > 0 ? '检测到潜在重复实体，可一键安全合并' : '暂无疑似重复实体'}
            </small>
          </div>

          <div className="kb-health-metric">
            <div className="kb-health-metric-head">
              <span className="kb-health-metric-label">监控目录 ({report.watched_folder_count})</span>
              {onOpenWatchedFolders && (
                <button
                  type="button"
                  className="kb-health-action-btn"
                  onClick={onOpenWatchedFolders}
                >
                  <FolderSync size={11} aria-hidden="true" />
                  <span>管理</span>
                </button>
              )}
            </div>
            <small className="muted">
              {report.watched_folder_count > 0
                ? `已启用 ${report.watched_folder_count} 个常驻目录只读增量同步`
                : '可在「设置 → 记忆与资料 → 资料导入与工作目录」按需添加监控目录'}
            </small>
          </div>

          {topHubs.length > 0 && (
            <div className="kb-health-hubs-row">
              <span className="kb-health-hubs-label">
                <GitBranch size={12} aria-hidden="true" />
                <span>核心枢纽 Top {topHubs.length}</span>
              </span>
              <div className="kb-health-hub-chips">
                {topHubs.map(hub => (
                  <button
                    key={hub.id}
                    type="button"
                    className="kb-health-hub-chip"
                    onClick={() => onFocusNode(hub.id)}
                  >
                    <span className="kb-health-hub-name">{hub.title}</span>
                    <span className="kb-health-hub-deg">{hub.degree}</span>
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      )}
    </section>
  );
}
