import { CheckCircle2, Shield, ShieldAlert } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  dismissRestoreNotice,
  getDbHealth,
  getRemoteBackupConfig,
  getRuntimeDistributionStatus,
  type DbHealthStatus,
  type EncryptedBackupReceipt,
  type RemoteBackupConfig,
  type RemoteBackupItem,
} from '../../bridge';
import { subscribeStateChange } from '../../lib/useEventSync';
import { BackupRestoreWizard, type DownloadedRemoteBackup } from './BackupRestoreWizard';
import { deriveDefaultBackupDir, formatTimestampZh } from './backupHelpers';
import { DbHealthCard } from './DbHealthCard';
import { EncryptedBackupCard } from './EncryptedBackupCard';
import { RemoteBackupDisclosure } from './RemoteBackupDisclosure';
import './backup.css';

export function DbHealthMaintenanceSection({
  connected,
  refreshRevision = 0,
  onChanged,
}: {
  connected: boolean;
  refreshRevision?: number;
  onChanged: () => Promise<void>;
}) {
  const [health, setHealth] = useState<DbHealthStatus | null>(null);
  const [loading, setLoading] = useState(false);
  const alive = useRef(true);

  const loadHealth = useCallback(async () => {
    if (!connected) return;
    setLoading(true);
    try {
      const h = await getDbHealth().catch(() => null);
      if (alive.current && h) setHealth(h);
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) {
      setHealth(null);
      return () => { alive.current = false; };
    }
    void loadHealth();
    const unsub = subscribeStateChange(['data'], () => void loadHealth());
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, loadHealth]);

  return (
    <section className="data-settings bkp-section" aria-label="SQLite 数据库健康与维护">
      <DbHealthCard
        connected={connected}
        health={health}
        loading={loading}
        onMaintained={async () => { await loadHealth(); await onChanged(); }}
      />
    </section>
  );
}

export function BackupRecoverySection({
  connected,
  refreshRevision = 0,
  showDbHealth = true,
  onChanged,
}: {
  connected: boolean;
  refreshRevision?: number;
  showDbHealth?: boolean;
  onChanged: () => Promise<void>;
}) {
  const [health, setHealth] = useState<DbHealthStatus | null>(null);
  const [remoteCfg, setRemoteCfg] = useState<RemoteBackupConfig | null>(null);
  const [defaultDir, setDefaultDir] = useState('');
  const [loading, setLoading] = useState(false);
  const [dismissingNotice, setDismissingNotice] = useState(false);
  const [latestReceipt, setLatestReceipt] = useState<EncryptedBackupReceipt | null>(null);
  const [downloadedBackup, setDownloadedBackup] = useState<DownloadedRemoteBackup | null>(null);
  const alive = useRef(true);
  const dismissLockRef = useRef(false);
  const downloadSeqRef = useRef(0);

  const loadAll = useCallback(async () => {
    if (!connected) return;
    setLoading(true);
    try {
      const [h, r, dist] = await Promise.all([
        getDbHealth().catch(() => null),
        getRemoteBackupConfig().catch(() => null),
        getRuntimeDistributionStatus().catch(() => null),
      ]);
      if (!alive.current) return;
      if (h) setHealth(h);
      if (r) setRemoteCfg(r);
      if (dist?.runtimes_dir) setDefaultDir(deriveDefaultBackupDir(dist.runtimes_dir));
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) {
      setHealth(null);
      setRemoteCfg(null);
      return () => { alive.current = false; };
    }
    void loadAll();
    const unsub = subscribeStateChange(['data'], () => void loadAll());
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, loadAll]);

  async function handleDismissRestoreNotice() {
    if (!connected || dismissingNotice || dismissLockRef.current) return;
    dismissLockRef.current = true;
    setDismissingNotice(true);
    try {
      await dismissRestoreNotice();
      setHealth(prev => (prev ? { ...prev, last_restore_notice: null } : prev));
      toast.success('已确认恢复状态提示');
      await loadAll();
    } catch (e) {
      toast.error((e as Error).message || '清除恢复提示失败');
    } finally {
      dismissLockRef.current = false;
      setDismissingNotice(false);
    }
  }

  function handleDownloadedToRestore(localPath: string, item: RemoteBackupItem) {
    downloadSeqRef.current += 1;
    setDownloadedBackup({ path: localPath, name: item.name, seq: downloadSeqRef.current });
  }

  const restoreNotice = health?.last_restore_notice ?? null;

  return (
    <section className="data-settings bkp-section" aria-labelledby="bkp-section-title">
      <div className="settings-card-head">
        <div>
          <h2 id="bkp-section-title" className="bkp-section-heading">
            <Shield size={15} aria-hidden="true" />
            {showDbHealth ? '端到端加密备份、恢复与数据库健康' : '端到端加密备份与恢复'}
          </h2>
          <p>{showDbHealth
            ? '离线备份所有本机知识与记录，使用恢复密钥实现零信任跨机恢复，并维护 SQLite 数据库完整性。'
            : '离线加密备份全部本机知识与记录，使用恢复密钥实现跨机安全恢复。'}</p>
        </div>
      </div>
      <div className="bkp-stack">
        {restoreNotice && (
          <div
            className={`bkp-banner bkp-restore-notice ${restoreNotice.rolled_back ? 'is-err' : 'is-ok'}`}
            role="status"
            aria-label="最近一次备份恢复结果"
          >
            <div className="bkp-restore-notice-body">
              <div className="bkp-banner-head">
                {restoreNotice.rolled_back
                  ? <ShieldAlert size={15} aria-hidden="true" />
                  : <CheckCircle2 size={15} aria-hidden="true" />}
                <strong>
                  {restoreNotice.rolled_back ? '恢复未通过校验，已自动回滚原资料库' : '已完成加密备份恢复'}
                </strong>
              </div>
              <p className="bkp-restore-notice-msg">{restoreNotice.message}</p>
              <div className="bkp-restore-notice-meta">
                <span>备份 ID：<code>{restoreNotice.backup_id}</code></span>
                <span>恢复时间：{formatTimestampZh(restoreNotice.restored_at_ms)}</span>
              </div>
            </div>
            <button
              type="button"
              className="btn-secondary bkp-action-btn"
              disabled={dismissingNotice}
              onClick={() => void handleDismissRestoreNotice()}
            >
              {dismissingNotice ? '处理中…' : '知道了'}
            </button>
          </div>
        )}
        {showDbHealth && (
          <DbHealthCard
            connected={connected}
            health={health}
            loading={loading}
            onMaintained={async () => { await loadAll(); await onChanged(); }}
          />
        )}
        <EncryptedBackupCard
          connected={connected}
          defaultDir={defaultDir}
          onCreated={async receipt => { setLatestReceipt(receipt); await loadAll(); await onChanged(); }}
        />
        <BackupRestoreWizard
          connected={connected}
          latestReceipt={latestReceipt}
          downloadedBackup={downloadedBackup}
          onRestored={async () => { await loadAll(); await onChanged(); }}
        />
        <RemoteBackupDisclosure
          connected={connected}
          config={remoteCfg}
          defaultDir={defaultDir}
          onSaved={next => setRemoteCfg(next)}
          onDownloadedToRestore={handleDownloadedToRestore}
        />
      </div>
    </section>
  );
}
