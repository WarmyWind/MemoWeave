import { AlertTriangle, Cloud, CloudUpload, Copy, Eye, EyeOff, FolderSearch, PlugZap, Save } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  downloadRemoteBackup,
  listRemoteBackups,
  saveRemoteBackupConfig,
  testRemoteBackupConnection,
  uploadEncryptedBackupRemote,
  type RemoteBackupConfig,
  type RemoteBackupItem,
  type RemoteBackupProviderKind,
  type RemoteBackupTestResult,
  type RemoteBackupUploadResult,
} from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { humanizeUiError } from '../../lib/humanizeUiError';
import {
  buildRemoteDownloadPath,
  formatByteSize,
  formatTimestampZh,
  remoteCredentialLabels,
  validateAutoBackupPassphrase,
} from './backupHelpers';
import { RemoteBackupsList } from './RemoteBackupsList';

export function RemoteBackupDisclosure({
  connected,
  config,
  defaultDir,
  onSaved,
  onDownloadedToRestore,
}: {
  connected: boolean;
  config: RemoteBackupConfig | null;
  defaultDir: string;
  onSaved: (next: RemoteBackupConfig) => void;
  onDownloadedToRestore: (localPath: string, item: RemoteBackupItem) => void;
}) {
  const [enabled, setEnabled] = useState(false);
  const [provider, setProvider] = useState<RemoteBackupProviderKind>('webdav');
  const [endpointUrl, setEndpointUrl] = useState('');
  const [region, setRegion] = useState('us-east-1');
  const [bucket, setBucket] = useState('');
  const [username, setUsername] = useState('');
  const [secret, setSecret] = useState('');
  const [clearSecret, setClearSecret] = useState(false);
  const [showSecret, setShowSecret] = useState(false);
  const [backupPassphrase, setBackupPassphrase] = useState('');
  const [clearPassphrase, setClearPassphrase] = useState(false);
  const [showPassphrase, setShowPassphrase] = useState(false);
  const [pathPrefix, setPathPrefix] = useState('');
  const [intervalHours, setIntervalHours] = useState('24');
  const [busy, setBusy] = useState<'' | 'save' | 'test' | 'upload' | 'list' | 'download'>('');
  const [downloadingPath, setDownloadingPath] = useState('');
  const [remoteItems, setRemoteItems] = useState<RemoteBackupItem[] | null>(null);
  const [testRes, setTestRes] = useState<RemoteBackupTestResult | null>(null);
  const [uploadRes, setUploadRes] = useState<RemoteBackupUploadResult | null>(null);
  const [error, setError] = useState('');
  const lockRef = useRef(false);

  useEffect(() => {
    if (!config) return;
    setEnabled(config.enabled);
    setProvider(config.provider_kind === 's3_compatible' ? 's3_compatible' : 'webdav');
    setEndpointUrl(config.endpoint_url || '');
    setRegion(config.region || 'us-east-1');
    setBucket(config.bucket || '');
    setUsername(config.username || '');
    setPathPrefix(config.path_prefix || '');
    setIntervalHours(String(config.auto_interval_hours ?? 24));
    setSecret('');
    setClearSecret(false);
    setBackupPassphrase('');
    setClearPassphrase(false);
  }, [config]);

  async function handleSave() {
    if (!connected || busy || lockRef.current) return;
    const hours = Math.max(0, Math.min(8760, Math.round(Number(intervalHours) || 0)));
    const trimmedPass = backupPassphrase.trim();
    if (!clearPassphrase && trimmedPass) {
      const passErr = validateAutoBackupPassphrase(trimmedPass);
      if (passErr) {
        setError(passErr);
        return;
      }
    }
    lockRef.current = true;
    setBusy('save');
    setError('');
    try {
      const saved = await saveRemoteBackupConfig({
        enabled,
        provider_kind: provider,
        endpoint_url: endpointUrl.trim(),
        username: username.trim() || undefined,
        secret: secret.trim() ? secret : undefined,
        clear_secret: clearSecret || undefined,
        path_prefix: pathPrefix.trim() || undefined,
        region: provider === 's3_compatible' ? (region.trim() || 'us-east-1') : undefined,
        bucket: provider === 's3_compatible' ? (bucket.trim() || undefined) : undefined,
        backup_passphrase: !clearPassphrase && trimmedPass ? trimmedPass : undefined,
        clear_backup_passphrase: clearPassphrase || undefined,
        auto_interval_hours: hours,
      });
      onSaved(saved);
      setSecret('');
      setClearSecret(false);
      setBackupPassphrase('');
      setClearPassphrase(false);
      toast.success('远程端到端加密备份配置已保存');
    } catch (e) {
      setError((e as Error).message || '保存远程备份配置失败。');
    } finally {
      lockRef.current = false;
      setBusy('');
    }
  }

  async function handleListBackups() {
    if (!connected || busy || lockRef.current) return;
    lockRef.current = true;
    setBusy('list');
    setError('');
    try {
      const items = await listRemoteBackups();
      setRemoteItems(items);
      toast.success(items.length > 0 ? `已读取 ${items.length} 份云端加密备份` : '云端目录暂无 .mwbackup 备份');
    } catch (e) {
      setError((e as Error).message || '读取云端备份列表失败。');
    } finally {
      lockRef.current = false;
      setBusy('');
    }
  }

  async function handleDownloadBackup(item: RemoteBackupItem) {
    if (!connected || busy || lockRef.current) return;
    const outputPath = buildRemoteDownloadPath(defaultDir, item.name);
    if (!outputPath) {
      setError('尚未获取到默认本机备份目录，请稍后重试。');
      return;
    }
    lockRef.current = true;
    setBusy('download');
    setDownloadingPath(item.remote_path);
    setError('');
    try {
      const res = await downloadRemoteBackup(item.remote_path, outputPath);
      toast.success(`已下载并校验 ${item.name}（${formatByteSize(res.bytes)}），已填入恢复向导`);
      onDownloadedToRestore(res.local_path, item);
    } catch (e) {
      setError((e as Error).message || '下载云端加密备份失败。');
    } finally {
      lockRef.current = false;
      setBusy('');
      setDownloadingPath('');
    }
  }

  async function handleTest() {
    if (!connected || busy || lockRef.current) return;
    lockRef.current = true;
    setBusy('test');
    setError('');
    setTestRes(null);
    try {
      const res = await testRemoteBackupConnection();
      setTestRes(res);
      if (res.reachable) toast.success(`远程端点连接正常 (${res.latency_ms} ms)`);
    } catch (e) {
      setError((e as Error).message || '远程连接测试失败。');
    } finally {
      lockRef.current = false;
      setBusy('');
    }
  }

  async function handleUpload() {
    if (!connected || busy || lockRef.current) return;
    lockRef.current = true;
    setBusy('upload');
    setError('');
    setUploadRes(null);
    try {
      const res = await uploadEncryptedBackupRemote();
      setUploadRes(res);
      toast.success('已加密并上传至远程备份端点，请妥善保存恢复密钥');
    } catch (e) {
      setError((e as Error).message || '远程加密上传失败。');
    } finally {
      lockRef.current = false;
      setBusy('');
    }
  }

  async function copyUploadKey() {
    if (!uploadRes) return;
    try {
      await navigator.clipboard.writeText(uploadRes.recovery_key);
      toast.success('远程备份恢复密钥已复制');
    } catch {
      toast.error('无法访问剪贴板，请手动复制');
    }
  }

  const hasSecret = Boolean(config?.has_secret);
  const hasPassphrase = Boolean(config?.has_backup_passphrase);
  const provLabel = provider === 's3_compatible' ? 'S3 兼容' : 'WebDAV';
  const credLabels = remoteCredentialLabels(provider);
  const parsedInterval = Math.max(0, Math.round(Number(intervalHours) || 0));
  const needsPassphraseHint = parsedInterval > 0 && (!hasPassphrase || clearPassphrase);

  return (
    <details className="settings-disclosure bkp-remote-disclosure">
      <summary>
        <span className="bkp-summary-left">
          <Cloud size={14} aria-hidden="true" />
          可选远程端到端加密备份（WebDAV / S3 兼容）
        </span>
        <span className="settings-pill" data-tone={config?.enabled ? 'positive' : undefined}>
          {config?.enabled ? `已启用 · ${provLabel}` : '未启用'}
        </span>
      </summary>
      <div className="bkp-remote-body">
        <div className="bkp-toggle-row">
          <div>
            <strong>启用远程加密备份</strong>
            <small>所有数据均在本机加密为 .mwbackup 密文后再上传，远端无法读取明文。</small>
          </div>
          <UiSwitch
            checked={enabled}
            disabled={!connected || !!busy}
            ariaLabel="启用远程加密备份"
            onCheckedChange={setEnabled}
          />
        </div>
        <div className="bkp-two-col">
          <label className="bkp-field">
            <span>远端协议类型</span>
            <UiSelect
              ariaLabel="远程备份协议"
              value={provider}
              disabled={!connected || !!busy}
              onValueChange={v => setProvider(v as RemoteBackupProviderKind)}
              options={[
                { value: 'webdav', label: 'WebDAV (HTTPS)' },
                { value: 's3_compatible', label: 'S3 兼容对象存储 (HTTPS)' },
              ]}
            />
          </label>
          <label className="bkp-field">
            <span>自动备份间隔（小时，0 表示仅手动）</span>
            <input
              type="number"
              min="0"
              max="8760"
              aria-label="自动备份间隔小时"
              disabled={!connected || !!busy}
              value={intervalHours}
              onChange={e => setIntervalHours(e.target.value)}
            />
          </label>
        </div>
        <label className="bkp-field">
          <span>HTTPS 端点地址</span>
          <input
            type="url"
            aria-label="远程备份 HTTPS 端点地址"
            placeholder={credLabels.endpointPlaceholder}
            disabled={!connected || !!busy}
            value={endpointUrl}
            onChange={e => { setEndpointUrl(e.target.value); setError(''); }}
          />
        </label>
        {provider === 's3_compatible' && (
          <div className="bkp-two-col">
            <label className="bkp-field">
              <span>区域（Region）</span>
              <input
                type="text"
                aria-label="S3 区域 Region"
                placeholder="us-east-1 / auto / cn-hangzhou"
                disabled={!connected || !!busy}
                value={region}
                onChange={e => setRegion(e.target.value)}
              />
            </label>
            <label className="bkp-field">
              <span>存储桶（Bucket，可选）</span>
              <input
                type="text"
                aria-label="S3 存储桶 Bucket"
                placeholder="可选，如 memoweave-backups"
                disabled={!connected || !!busy}
                value={bucket}
                onChange={e => setBucket(e.target.value)}
              />
            </label>
          </div>
        )}

        <div className="bkp-two-col">
          <label className="bkp-field">
            <span>{credLabels.usernameLabel}</span>
            <input
              type="text"
              aria-label={credLabels.usernameLabel}
              autoComplete="off"
              placeholder={credLabels.usernamePlaceholder}
              disabled={!connected || !!busy}
              value={username}
              onChange={e => setUsername(e.target.value)}
            />
          </label>
          <label className="bkp-field">
            <span>路径前缀</span>
            <input
              type="text"
              aria-label="远程备份路径前缀"
              placeholder="如 memoweave-backups"
              disabled={!connected || !!busy}
              value={pathPrefix}
              onChange={e => setPathPrefix(e.target.value)}
            />
          </label>
        </div>
        <label className="bkp-field">
          <span>{credLabels.secretLabel}</span>
          <div className="bkp-input-row">
            <input
              type={showSecret ? 'text' : 'password'}
              aria-label={credLabels.secretLabel}
              autoComplete="new-password"
              placeholder={hasSecret ? '已加密保存（留空保持不变）' : credLabels.secretPlaceholder}
              disabled={!connected || !!busy || clearSecret}
              value={secret}
              onChange={e => setSecret(e.target.value)}
            />
            <button
              type="button"
              className="btn-ghost bkp-icon-btn"
              aria-label={showSecret ? '隐藏密钥' : '显示密钥'}
              onClick={() => setShowSecret(v => !v)}
            >
              {showSecret ? <EyeOff size={14} aria-hidden="true" /> : <Eye size={14} aria-hidden="true" />}
            </button>
            {hasSecret && (
              <label className="bkp-clear-check">
                <input
                  type="checkbox"
                  checked={clearSecret}
                  disabled={!!busy}
                  onChange={e => { setClearSecret(e.target.checked); if (e.target.checked) setSecret(''); }}
                />
                <span>清除密钥</span>
              </label>
            )}
          </div>
        </label>
        <label className="bkp-field">
          <span>定时自动备份口令（&gt;= 12 位）</span>
          <div className="bkp-input-row">
            <input
              type={showPassphrase ? 'text' : 'password'}
              aria-label="定时自动备份口令"
              autoComplete="new-password"
              placeholder={hasPassphrase ? '已加密保存（留空保持不变）' : '至少 12 位口令，用于后台定时加密上传'}
              disabled={!connected || !!busy || clearPassphrase}
              value={backupPassphrase}
              onChange={e => { setBackupPassphrase(e.target.value); setError(''); }}
            />
            <button
              type="button"
              className="btn-ghost bkp-icon-btn"
              aria-label={showPassphrase ? '隐藏备份口令' : '显示备份口令'}
              onClick={() => setShowPassphrase(v => !v)}
            >
              {showPassphrase ? <EyeOff size={14} aria-hidden="true" /> : <Eye size={14} aria-hidden="true" />}
            </button>
            {hasPassphrase && (
              <label className="bkp-clear-check">
                <input
                  type="checkbox"
                  checked={clearPassphrase}
                  disabled={!!busy}
                  onChange={e => { setClearPassphrase(e.target.checked); if (e.target.checked) setBackupPassphrase(''); }}
                />
                <span>清除口令</span>
              </label>
            )}
          </div>
        </label>
        {needsPassphraseHint && (
          <div className="bkp-banner is-warn" role="note">
            <div className="bkp-banner-head">
              <AlertTriangle size={14} aria-hidden="true" />
              <strong>尚未配置定时自动备份口令</strong>
            </div>
            <span>
              已设置每 {parsedInterval} 小时自动备份，但未保存持久化加密口令。请设置至少 12 位口令并保存，后台定时上传才会生效。
            </span>
          </div>
        )}
        <div className="bkp-btn-bar">
          <button type="button" className="btn-primary bkp-action-btn" disabled={!connected || !!busy} onClick={() => void handleSave()}>
            <Save size={13} aria-hidden="true" />
            {busy === 'save' ? '保存中…' : '保存配置'}
          </button>
          <button type="button" className="btn-secondary bkp-action-btn" disabled={!connected || !!busy || !endpointUrl.trim()} onClick={() => void handleTest()}>
            <PlugZap size={13} aria-hidden="true" />
            {busy === 'test' ? '测试中…' : '测试连接'}
          </button>
          <button type="button" className="btn-secondary bkp-action-btn" disabled={!connected || !!busy || !config?.enabled} onClick={() => void handleUpload()}>
            <CloudUpload size={13} aria-hidden="true" />
            {busy === 'upload' ? '加密上传中…' : '立即加密上传'}
          </button>
          <button type="button" className="btn-secondary bkp-action-btn" disabled={!connected || !!busy || !config?.endpoint_url} onClick={() => void handleListBackups()}>
            <FolderSearch size={13} aria-hidden="true" />
            {busy === 'list' ? '读取中…' : '查看云端备份'}
          </button>
        </div>
        {config?.last_upload_ms && (
          <p className="bkp-muted-line">
            最近远端上传：{formatTimestampZh(config.last_upload_ms)}
            {config.last_upload_backup_id ? ` · ${config.last_upload_backup_id.slice(0, 8)}` : ''}
          </p>
        )}
        {config?.last_error && (
          <div className="bkp-banner is-warn" role="status">
            <strong>最近后台同步提示</strong>
            <span>{humanizeUiError(config.last_error, '上次云端备份同步未能完成（本机数据安全），请检查网络或配置后重试。')}</span>
          </div>
        )}
        {remoteItems !== null && (
          <RemoteBackupsList
            items={remoteItems}
            downloadingPath={downloadingPath}
            disabled={!connected || !!busy}
            onDownload={item => void handleDownloadBackup(item)}
          />
        )}
        {testRes && (
          <div className={`bkp-banner ${testRes.reachable ? 'is-ok' : 'is-warn'}`} role="status">
            <strong>{testRes.reachable ? `连接正常（HTTP ${testRes.status_code ?? 200} · ${testRes.latency_ms} ms）` : '远端连接测试未通过'}</strong>
            {testRes.error && <span>{humanizeUiError(testRes.error, '无法连通远端备份地址（本机数据安全），请核对地址、网络与凭据。')}</span>}
          </div>
        )}
        {uploadRes && (
          <div className="bkp-receipt-card" role="status">
            <div className="bkp-receipt-head">
              <strong>远程上传成功 · 请保存本次恢复密钥</strong>
              <button type="button" className="btn-secondary bkp-action-btn" onClick={() => void copyUploadKey()}>
                <Copy size={13} aria-hidden="true" />复制密钥
              </button>
            </div>
            <code className="bkp-key-box">{uploadRes.recovery_key}</code>
            <div className="bkp-receipt-meta">
              <span>指纹：{uploadRes.key_fingerprint}</span>
              <span>体积：{formatByteSize(uploadRes.archive_bytes)}</span>
            </div>
            <p className="bkp-path-echo" title={uploadRes.remote_url}>远端位置：{uploadRes.remote_url}</p>
          </div>
        )}
        {error && <p className="bkp-inline-err" role="alert">{error}</p>}
      </div>
    </details>
  );
}
