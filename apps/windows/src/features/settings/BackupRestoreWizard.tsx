import { CheckCircle2, Eye, EyeOff, RotateCcw, ShieldCheck, ShieldX, Sparkles } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  restoreEncryptedBackup,
  verifyEncryptedBackup,
  type EncryptedBackupReceipt,
  type EncryptedBackupRestoreResult,
  type EncryptedBackupVerification,
} from '../../bridge';
import { formatByteSize, formatTimestampZh, isLocalWindowsAbsPath } from './backupHelpers';

export interface DownloadedRemoteBackup {
  path: string;
  name: string;
  seq: number;
}

export function BackupRestoreWizard({
  connected,
  latestReceipt,
  downloadedBackup,
  onRestored,
}: {
  connected: boolean;
  latestReceipt: EncryptedBackupReceipt | null;
  downloadedBackup?: DownloadedRemoteBackup | null;
  onRestored: () => Promise<void>;
}) {
  const [backupPath, setBackupPath] = useState('');
  const [recoveryKey, setRecoveryKey] = useState('');
  const [showKey, setShowKey] = useState(false);
  const [targetDir, setTargetDir] = useState('');
  const [verifying, setVerifying] = useState(false);
  const [verification, setVerification] = useState<EncryptedBackupVerification | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [restoreRes, setRestoreRes] = useState<EncryptedBackupRestoreResult | null>(null);
  const [downloadedHint, setDownloadedHint] = useState('');
  const [error, setError] = useState('');
  const opLockRef = useRef(false);
  const cardRef = useRef<HTMLDivElement | null>(null);
  const keyInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!downloadedBackup?.path) return;
    setBackupPath(downloadedBackup.path);
    setVerification(null);
    setRestoreRes(null);
    setConfirmOpen(false);
    setError('');
    setDownloadedHint(`已填入云端下载的归档：${downloadedBackup.name}，请输入恢复密钥后点击校验或恢复。`);
    cardRef.current?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    window.setTimeout(() => keyInputRef.current?.focus(), 180);
  }, [downloadedBackup?.seq]);

  useEffect(() => {
    if (!confirmOpen) return;
    function onKey(e: KeyboardEvent) {
      if (e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape' && !restoring) {
        e.preventDefault();
        e.stopPropagation();
        setConfirmOpen(false);
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [confirmOpen, restoring]);

  function fillLatest() {
    if (!latestReceipt) return;
    setBackupPath(latestReceipt.path);
    setRecoveryKey(latestReceipt.recovery_key);
    setVerification(null);
    setRestoreRes(null);
    setConfirmOpen(false);
    setDownloadedHint('');
    setError('');
  }

  async function handleVerify() {
    if (!connected || verifying || restoring || opLockRef.current) return;
    if (!isLocalWindowsAbsPath(backupPath)) {
      setError('请输入有效的 .mwbackup 本机绝对路径。');
      return;
    }
    if (!recoveryKey.trim()) {
      setError('请输入对应的恢复密钥。');
      return;
    }
    opLockRef.current = true;
    setVerifying(true);
    setError('');
    setVerification(null);
    setRestoreRes(null);
    try {
      const res = await verifyEncryptedBackup({ path: backupPath.trim(), recovery_key: recoveryKey.trim() });
      setVerification(res);
      if (res.valid) toast.success('备份归档与恢复密钥校验通过');
    } catch (e) {
      setError((e as Error).message || '校验备份失败。');
    } finally {
      opLockRef.current = false;
      setVerifying(false);
    }
  }

  async function handleRestore() {
    if (!connected || restoring || verifying || opLockRef.current) return;
    if (!isLocalWindowsAbsPath(backupPath) || !recoveryKey.trim()) {
      setError('请先填写有效的备份文件路径和恢复密钥。');
      return;
    }
    const target = targetDir.trim() || undefined;
    if (target && !isLocalWindowsAbsPath(target)) {
      setError('指定恢复目录必须是有效的本机绝对路径。');
      return;
    }
    opLockRef.current = true;
    setRestoring(true);
    setError('');
    setRestoreRes(null);
    try {
      const res = await restoreEncryptedBackup({
        path: backupPath.trim(),
        recovery_key: recoveryKey.trim(),
        target_profile_dir: target,
      });
      setRestoreRes(res);
      setConfirmOpen(false);
      toast.success(res.requires_restart ? '恢复已就绪，请重启织记完成切换' : '备份已成功恢复至目标目录');
      await onRestored();
    } catch (e) {
      setError((e as Error).message || '恢复备份失败。');
    } finally {
      opLockRef.current = false;
      setRestoring(false);
    }
  }

  const busy = verifying || restoring;
  const readyInputs = Boolean(backupPath.trim() && recoveryKey.trim());

  return (
    <div ref={cardRef} className="bkp-card" aria-label="备份校验与跨机恢复向导">
      <div className="bkp-card-head">
        <div className="bkp-card-title-group">
          <strong className="bkp-card-title">
            <RotateCcw size={14} aria-hidden="true" />
            备份校验与跨机恢复向导
          </strong>
          <small>支持在新设备或隔离目录验证 .mwbackup 归档并安全恢复，原资料库自动保留回滚副本。</small>
        </div>
        {latestReceipt && (
          <button type="button" className="btn-ghost bkp-fill-btn" disabled={busy} onClick={fillLatest}>
            <Sparkles size={12} aria-hidden="true" />
            填入刚生成的备份
          </button>
        )}
      </div>
      {downloadedHint && (
        <div className="bkp-banner is-ok" role="status">
          <span>{downloadedHint}</span>
        </div>
      )}
      <div className="bkp-form-grid">
        <label className="bkp-field">
          <span>备份归档文件路径（.mwbackup）</span>
          <input
            type="text"
            aria-label="待校验的备份文件路径"
            placeholder="例如 D:\Backups\memoweave-backup-20261219-2200.mwbackup"
            disabled={!connected || busy}
            value={backupPath}
            onChange={e => { setBackupPath(e.target.value); setVerification(null); setConfirmOpen(false); setDownloadedHint(''); setError(''); }}
          />
        </label>
        <label className="bkp-field">
          <span>恢复密钥</span>
          <div className="bkp-input-row">
            <input
              ref={keyInputRef}
              type={showKey ? 'text' : 'password'}
              aria-label="恢复密钥"
              autoComplete="off"
              placeholder="输入 MW-XXXX-... 或自定义恢复口令"
              disabled={!connected || busy}
              value={recoveryKey}
              onChange={e => { setRecoveryKey(e.target.value); setVerification(null); setConfirmOpen(false); setError(''); }}
            />
            <button
              type="button"
              className="btn-ghost bkp-icon-btn"
              aria-label={showKey ? '隐藏恢复密钥' : '显示恢复密钥'}
              onClick={() => setShowKey(v => !v)}
            >
              {showKey ? <EyeOff size={14} aria-hidden="true" /> : <Eye size={14} aria-hidden="true" />}
            </button>
            <button
              type="button"
              className="btn-secondary bkp-action-btn"
              disabled={!connected || busy || !readyInputs}
              onClick={() => void handleVerify()}
            >
              <ShieldCheck size={13} aria-hidden="true" />
              {verifying ? '校验中…' : '验证备份与密钥'}
            </button>
          </div>
        </label>
        <label className="bkp-field">
          <span>恢复到指定空目录（可选，用于跨机/隔离验证）</span>
          <input
            type="text"
            aria-label="恢复到指定空目录"
            placeholder="留空则安全暂存并恢复当前资料库；填写本机空目录可隔离恢复验证"
            disabled={!connected || busy}
            value={targetDir}
            onChange={e => { setTargetDir(e.target.value); setConfirmOpen(false); setError(''); }}
          />
        </label>
      </div>
      {verification && (
        <div className={`bkp-banner ${verification.valid ? 'is-ok' : 'is-err'}`} role="status">
          <div className="bkp-banner-head">
            {verification.valid ? <CheckCircle2 size={14} aria-hidden="true" /> : <ShieldX size={14} aria-hidden="true" />}
            <strong>{verification.valid ? '校验通过' : '校验失败'}</strong>
          </div>
          {verification.valid ? (
            <span>
              时间：{formatTimestampZh(verification.created_at_ms)} · 版本 v{verification.app_version || '未知'}
              {' · '}{verification.file_count} 个文件（{formatByteSize(verification.total_bytes)}）
              {' · '}数据库完整性：{verification.db_integrity_ok ? '正常' : '异常'}
            </span>
          ) : (
            <span>{verification.error || '恢复密钥错误或备份文件已损坏'}</span>
          )}
        </div>
      )}
      <div className="bkp-restore-actions">
        {!confirmOpen ? (
          <button
            type="button"
            className="btn-secondary bkp-action-btn"
            disabled={!connected || busy || !readyInputs}
            onClick={() => setConfirmOpen(true)}
          >
            <RotateCcw size={13} aria-hidden="true" />
            确认恢复备份
          </button>
        ) : (
          <div className="bkp-confirm-bar" role="region" aria-label="确认恢复操作">
            <span>
              {targetDir.trim()
                ? `即将解密并恢复到空目录：${targetDir.trim()}`
                : '即将保留当前资料库回滚副本并暂存恢复，完成后需重启织记生效。'}
            </span>
            <div className="bkp-confirm-btns">
              <button type="button" className="btn-primary bkp-action-btn" disabled={busy} onClick={() => void handleRestore()}>
                {restoring ? '正在恢复…' : '立即执行恢复'}
              </button>
              <button type="button" className="btn-ghost" disabled={busy} onClick={() => setConfirmOpen(false)}>取消</button>
            </div>
          </div>
        )}
      </div>
      {restoreRes && (
        <div className={`bkp-banner ${restoreRes.requires_restart ? 'is-warn' : 'is-ok'}`} role="status">
          <strong>{restoreRes.requires_restart ? '备份已暂存恢复，请重启织记桌面端生效' : '备份已成功恢复至目标目录'}</strong>
          <span>
            目录：{restoreRes.restored_dir} · 文件 {restoreRes.file_count} 项 · 数据库完整性：{restoreRes.db_integrity_ok ? '正常' : '异常'}
          </span>
        </div>
      )}
      {error && <p className="bkp-inline-err" role="alert">{error}</p>}
    </div>
  );
}
