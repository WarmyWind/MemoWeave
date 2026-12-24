import { Activity, CheckCircle2, RefreshCw, ShieldAlert } from 'lucide-react';
import { useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  runDbMaintenance,
  type DbHealthStatus,
  type DbMaintenanceResult,
} from '../../bridge';
import { formatByteSize, formatTimestampZh } from './backupHelpers';

export function DbHealthCard({
  connected,
  health,
  loading,
  onMaintained,
}: {
  connected: boolean;
  health: DbHealthStatus | null;
  loading: boolean;
  onMaintained: () => Promise<void>;
}) {
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<DbMaintenanceResult | null>(null);
  const [error, setError] = useState('');
  const lockRef = useRef(false);

  async function handleRun() {
    if (!connected || running || lockRef.current) return;
    lockRef.current = true;
    setRunning(true);
    setError('');
    try {
      const res = await runDbMaintenance();
      setResult(res);
      toast.success(res.integrity_ok ? '数据库巡检与整理完成' : '巡检完成，请关注完整性提示');
      await onMaintained();
    } catch (e) {
      setError((e as Error).message || '数据库维护执行失败。');
    } finally {
      lockRef.current = false;
      setRunning(false);
    }
  }

  const ok = health ? health.integrity_ok : true;

  return (
    <div className="bkp-card" aria-label="SQLite 数据库健康与维护">
      <div className="bkp-card-head">
        <div className="bkp-card-title-group">
          <strong className="bkp-card-title">
            <Activity size={14} aria-hidden="true" />
            SQLite 数据库健康与维护
          </strong>
          <small>实时监控主库与 WAL 日志体积，随时执行完整性校验与安全 Checkpoint 整理。</small>
        </div>
        <div className="bkp-head-right">
          {health && (
            <span className="settings-pill" data-tone={ok ? 'positive' : 'warning'}>
              {ok ? <CheckCircle2 size={12} aria-hidden="true" /> : <ShieldAlert size={12} aria-hidden="true" />}
              {ok ? '完整性正常' : health.integrity_message || '需要检查'}
            </span>
          )}
          <button
            type="button"
            className="btn-secondary bkp-action-btn"
            disabled={!connected || running}
            onClick={() => void handleRun()}
          >
            <RefreshCw size={13} className={running ? 'llm-spin' : undefined} aria-hidden="true" />
            {running ? '巡检整理中…' : '执行健康巡检与整理'}
          </button>
        </div>
      </div>
      {health ? (
        <>
          <div className="bkp-metrics-grid">
            <div className="bkp-metric">
              <span>主库大小 (main.db)</span>
              <strong>{formatByteSize(health.db_bytes)}</strong>
            </div>
            <div className="bkp-metric">
              <span>WAL 日志大小</span>
              <strong>{formatByteSize(health.wal_bytes)}</strong>
            </div>
            <div className="bkp-metric">
              <span>数据页 / 空闲页</span>
              <strong>{health.page_count.toLocaleString()} / {health.freelist_pages.toLocaleString()}</strong>
            </div>
            <div className="bkp-metric">
              <span>最近加密备份</span>
              <strong className="is-date">{formatTimestampZh(health.last_backup_ms)}</strong>
            </div>
          </div>
          <p className="bkp-meta-strip">
            <span>最近巡检：{formatTimestampZh(health.last_check_ms)}</span>
            <span>最近整理：{formatTimestampZh(health.last_checkpoint_ms)}</span>
          </p>
        </>
      ) : (
        <p className="bkp-muted-line">{loading ? '正在读取数据库健康指标…' : '连接工作服务后显示数据库健康状态。'}</p>
      )}
      {result && (
        <div className={`bkp-banner ${result.integrity_ok ? 'is-ok' : 'is-warn'}`} role="status">
          <strong>{result.summary}</strong>
          <span>
            WAL：{formatByteSize(result.before_wal_bytes)} → {formatByteSize(result.after_wal_bytes)}
            {' · '}主库：{formatByteSize(result.before_db_bytes)} → {formatByteSize(result.after_db_bytes)}
          </span>
        </div>
      )}
      {error && <p className="bkp-inline-err" role="alert">{error}</p>}
    </div>
  );
}
