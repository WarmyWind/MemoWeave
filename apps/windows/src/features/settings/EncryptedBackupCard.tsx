import { Check, Copy, Eye, EyeOff, FolderOutput, KeyRound, Lock } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import { createEncryptedBackup, type EncryptedBackupReceipt } from '../../bridge';
import {
  defaultBackupFileName,
  formatByteSize,
  isLocalWindowsAbsPath,
  resolveBackupOutputPath,
  shortHash,
} from './backupHelpers';

export function EncryptedBackupCard({
  connected,
  defaultDir,
  onCreated,
}: {
  connected: boolean;
  defaultDir: string;
  onCreated: (receipt: EncryptedBackupReceipt) => Promise<void> | void;
}) {
  const [outputPath, setOutputPath] = useState('');
  const [passphrase, setPassphrase] = useState('');
  const [showPass, setShowPass] = useState(false);
  const [creating, setCreating] = useState(false);
  const [receipt, setReceipt] = useState<EncryptedBackupReceipt | null>(null);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState('');
  const pickLockRef = useRef(false);
  const createLockRef = useRef(false);
  const copiedTimerRef = useRef<number | undefined>(undefined);

  useEffect(() => () => window.clearTimeout(copiedTimerRef.current), []);

  useEffect(() => {
    if (!outputPath && defaultDir) {
      setOutputPath(`${defaultDir}\\${defaultBackupFileName()}`);
    }
  }, [defaultDir, outputPath]);

  function fillDefaultPath() {
    if (pickLockRef.current) return;
    pickLockRef.current = true;
    try {
      const base = defaultDir || 'C:\\MemoWeaveBackups';
      setOutputPath(`${base}\\${defaultBackupFileName()}`);
      setError('');
    } finally {
      pickLockRef.current = false;
    }
  }

  async function handleCreate() {
    if (!connected || creating || createLockRef.current) return;
    const resolved = resolveBackupOutputPath(outputPath);
    if (!isLocalWindowsAbsPath(resolved)) {
      setError('请输入有效的本机绝对路径（例如 D:\\Backups\\memoweave.mwbackup 或目录路径）。');
      return;
    }
    createLockRef.current = true;
    setCreating(true);
    setError('');
    setCopied(false);
    try {
      const keyArg = passphrase.trim() || undefined;
      const res = await createEncryptedBackup({ output_path: resolved, recovery_key: keyArg });
      setOutputPath(res.path);
      setReceipt(res);
      setPassphrase('');
      toast.success('端到端加密备份已生成，请务必保存恢复密钥');
      await onCreated(res);
    } catch (e) {
      setError((e as Error).message || '生成加密备份失败。');
    } finally {
      createLockRef.current = false;
      setCreating(false);
    }
  }

  async function copyKey() {
    if (!receipt) return;
    try {
      await navigator.clipboard.writeText(receipt.recovery_key);
      setCopied(true);
      window.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = window.setTimeout(() => setCopied(false), 2200);
      toast.success('恢复密钥已复制到剪贴板');
    } catch {
      toast.error('无法访问剪贴板，请手动选中复制');
    }
  }

  return (
    <div className="bkp-card" aria-label="一键端到端加密备份">
      <div className="bkp-card-head">
        <div className="bkp-card-title-group">
          <strong className="bkp-card-title">
            <Lock size={14} aria-hidden="true" />
            一键端到端加密备份（.mwbackup）
          </strong>
          <small>使用一致性快照打包主数据库与加密配置；输入目录时自动生成带时间戳的文件名。</small>
        </div>
      </div>
      <div className="bkp-form-grid">
        <label className="bkp-field">
          <span>输出文件路径或目标目录</span>
          <div className="bkp-input-row">
            <input
              type="text"
              aria-label="加密备份输出路径"
              placeholder="例如 D:\Backups\memoweave-backup-20261219-2200.mwbackup"
              disabled={!connected || creating}
              value={outputPath}
              onChange={e => { setOutputPath(e.target.value); setError(''); }}
            />
            <button type="button" className="btn-secondary bkp-action-btn" disabled={creating} onClick={fillDefaultPath}>
              <FolderOutput size={13} aria-hidden="true" />
              默认路径
            </button>
          </div>
        </label>
        <label className="bkp-field">
          <span>自定义恢复口令（可选，至少 12 位）</span>
          <div className="bkp-input-row">
            <input
              type={showPass ? 'text' : 'password'}
              aria-label="自定义恢复口令"
              autoComplete="new-password"
              placeholder="留空则自动生成高强度恢复密钥 MW-XXXX-..."
              disabled={!connected || creating}
              value={passphrase}
              onChange={e => { setPassphrase(e.target.value); setError(''); }}
            />
            <button
              type="button"
              className="btn-ghost bkp-icon-btn"
              aria-label={showPass ? '隐藏恢复口令' : '显示恢复口令'}
              onClick={() => setShowPass(v => !v)}
            >
              {showPass ? <EyeOff size={14} aria-hidden="true" /> : <Eye size={14} aria-hidden="true" />}
            </button>
            <button
              type="button"
              className="btn-primary bkp-action-btn"
              disabled={!connected || creating || !outputPath.trim()}
              onClick={() => void handleCreate()}
            >
              <KeyRound size={13} aria-hidden="true" />
              {creating ? '正在加密备份…' : '生成加密备份'}
            </button>
          </div>
        </label>
      </div>
      {error && <p className="bkp-inline-err" role="alert">{error}</p>}
      {receipt && (
        <div className="bkp-receipt-card" role="status" aria-label="加密备份恢复密钥回执">
          <div className="bkp-receipt-head">
            <strong>恢复密钥（仅本次完整显示，跨机恢复必需）</strong>
            <button type="button" className="btn-secondary bkp-action-btn" onClick={() => void copyKey()}>
              {copied ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
              {copied ? '已复制' : '复制密钥'}
            </button>
          </div>
          <code className="bkp-key-box">{receipt.recovery_key}</code>
          <p className="bkp-receipt-warn">请立即离线抄录或存入密码管理器；织记不会明文存储此密钥，丢失后无法解密归档。</p>
          <div className="bkp-receipt-meta">
            <span>指纹：{receipt.key_fingerprint}</span>
            <span>体积：{formatByteSize(receipt.archive_bytes)}</span>
            <span>文件：{receipt.file_count} 项</span>
            <span>SHA-256：{shortHash(receipt.sha256)}</span>
          </div>
          <p className="bkp-path-echo" title={receipt.path}>已写入：{receipt.path}</p>
        </div>
      )}
    </div>
  );
}
