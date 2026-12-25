import { CloudDownload, RotateCcw, SlidersHorizontal, Square } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  cancelRuntimeHydration,
  downloadAndHydrateRuntimeComponent,
  getRuntimeHydrationProgress,
  type RuntimeComponentId,
  type RuntimeDistributionStatus,
  type RuntimeHydrationProgress,
} from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { isValidSha256Hex } from './backupHelpers';
import {
  CANCELLED_HYDRATION_NOTICE,
  clampProgressPercent,
  formatHydrationBytes,
  formatHydrationStage,
  formatRuntimeComponentLabel,
  isHydrationCancelledError,
  isSafeHttpDownloadUrl,
  resolveComponentManifestDefaults,
} from './updaterHelpers';

export function RuntimeOnlineHydrationForm({
  connected,
  status,
  onHydrated,
}: {
  connected: boolean;
  status: RuntimeDistributionStatus | null;
  onHydrated: () => Promise<void>;
}) {
  const [compId, setCompId] = useState<RuntimeComponentId>('local-runtime');
  const [downloadUrl, setDownloadUrl] = useState('');
  const [expectedSha, setExpectedSha] = useState('');
  const [busy, setBusy] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState<RuntimeHydrationProgress | null>(null);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const lockRef = useRef(false);
  const cancelRequestedRef = useRef(false);
  const manualUrlRef = useRef(false);
  const manualShaRef = useRef(false);

  const pollProgress = useCallback(async (): Promise<RuntimeHydrationProgress | null> => {
    if (!connected) return null;
    try {
      const next = await getRuntimeHydrationProgress();
      if (alive.current && next.state !== 'idle') setProgress(next);
      return next;
    } catch {
      return null;
    }
  }, [connected]);

  useEffect(() => {
    const defaults = resolveComponentManifestDefaults(status, compId);
    if (!manualUrlRef.current && defaults.downloadUrl) {
      setDownloadUrl(defaults.downloadUrl);
    }
    if (!manualShaRef.current && defaults.expectedSha256) {
      setExpectedSha(defaults.expectedSha256);
    }
  }, [status, compId]);

  useEffect(() => {
    alive.current = true;
    if (connected) void pollProgress();
    return () => { alive.current = false; };
  }, [connected, pollProgress]);

  useEffect(() => {
    if (!connected || !busy) return;
    const timer = window.setInterval(() => void pollProgress(), 400);
    return () => window.clearInterval(timer);
  }, [connected, busy, pollProgress]);

  function onSelectComponent(nextId: RuntimeComponentId) {
    manualUrlRef.current = false;
    manualShaRef.current = false;
    setCompId(nextId);
    const defaults = resolveComponentManifestDefaults(status, nextId);
    setDownloadUrl(defaults.downloadUrl);
    setExpectedSha(defaults.expectedSha256);
    setError('');
  }

  async function handleCancelDownload() {
    if (!connected || cancelling) return;
    cancelRequestedRef.current = true;
    setCancelling(true);
    try {
      const next = await cancelRuntimeHydration();
      if (alive.current) {
        setProgress({
          ...next,
          state: next.state === 'idle' ? 'cancelled' : next.state,
          detail: next.detail || CANCELLED_HYDRATION_NOTICE,
        });
      }
      toast.info(CANCELLED_HYDRATION_NOTICE);
    } catch (e) {
      if (alive.current) setError((e as Error).message || '取消下载失败。');
    } finally {
      if (alive.current) setCancelling(false);
    }
  }

  async function handleDownloadHydrate() {
    if (!connected || busy || lockRef.current) return;
    if (!isSafeHttpDownloadUrl(downloadUrl)) {
      setError('请输入有效的 HTTPS 或本机回环（127.0.0.1 / localhost）下载地址。');
      return;
    }
    if (!isValidSha256Hex(expectedSha)) {
      setError('请输入 64 位十六进制 SHA-256 校验值。');
      return;
    }
    lockRef.current = true;
    cancelRequestedRef.current = false;
    setBusy(true);
    setError('');
    setProgress({
      component_id: compId,
      state: 'downloading',
      downloaded_bytes: 0,
      total_bytes: 0,
      percent: 0,
      detail: '正在建立断点续传连接…',
    });
    try {
      const updated = await downloadAndHydrateRuntimeComponent(
        compId,
        downloadUrl.trim(),
        expectedSha.trim().toLowerCase(),
      );
      await pollProgress();
      if (alive.current) {
        setProgress(prev => ({
          component_id: compId,
          state: 'done',
          downloaded_bytes: prev?.downloaded_bytes ?? updated.bytes,
          total_bytes: prev?.total_bytes ?? updated.bytes,
          percent: 100,
          detail: `${updated.label} 校验并安装完成`,
        }));
      }
      toast.success(`${updated.label} 在线下载并校验成功`);
      await onHydrated();
    } catch (e) {
      const latest = await pollProgress();
      const cancelled = cancelRequestedRef.current || latest?.state === 'cancelled' || isHydrationCancelledError(e);
      if (alive.current) {
        if (cancelled) {
          setProgress(prev => ({
            component_id: latest?.component_id ?? prev?.component_id ?? compId,
            state: 'cancelled',
            downloaded_bytes: latest?.downloaded_bytes ?? prev?.downloaded_bytes ?? 0,
            total_bytes: latest?.total_bytes ?? prev?.total_bytes ?? 0,
            percent: latest?.percent ?? prev?.percent ?? 0,
            detail: CANCELLED_HYDRATION_NOTICE,
          }));
        } else {
          setError((e as Error).message || '在线下载并校验组件失败。');
        }
      }
    } finally {
      lockRef.current = false;
      cancelRequestedRef.current = false;
      if (alive.current) setBusy(false);
    }
  }

  const showProgress = Boolean(progress && progress.state !== 'idle');
  const stage = formatHydrationStage(progress?.state ?? 'idle');
  const pct = clampProgressPercent(progress?.percent ?? 0);
  const defaults = resolveComponentManifestDefaults(status, compId);
  const isActiveTransfer =
    progress?.state === 'downloading' || progress?.state === 'verifying' || progress?.state === 'extracting';
  const canStart = Boolean(connected && !busy && downloadUrl.trim() && isValidSha256Hex(expectedSha));

  return (
    <div className="bkp-card rdist-online-card" aria-labelledby="rdist-online-title">
      <div className="bkp-card-head">
        <div className="bkp-card-title-group">
          <strong id="rdist-online-title" className="bkp-card-title">
            <CloudDownload size={14} aria-hidden="true" />
            在线下载并安装离线组件
          </strong>
          <small>自动适配中国大陆加速节点与多节点故障切换，支持断点续传与安全完整性校验。</small>
        </div>
        <div className="bkp-head-right">
          {progress?.state === 'downloading' ? (
            <button
              type="button"
              className="btn-secondary bkp-action-btn rdist-cancel-btn"
              disabled={!connected || cancelling}
              onClick={() => void handleCancelDownload()}
            >
              <Square size={12} aria-hidden="true" />
              <span>{cancelling ? '正在取消…' : '取消下载'}</span>
            </button>
          ) : (
            <button
              type="button"
              className="btn-primary bkp-action-btn"
              disabled={!canStart}
              onClick={() => void handleDownloadHydrate()}
            >
              {error ? <RotateCcw size={13} aria-hidden="true" /> : <CloudDownload size={14} aria-hidden="true" />}
              <span>
                {busy
                  ? '下载校验中…'
                  : error
                    ? '重试下载安装'
                    : progress?.state === 'cancelled'
                      ? '继续断点下载'
                      : defaults.installed
                        ? '重新下载并校验'
                        : '一键下载并安装'}
              </span>
            </button>
          )}
        </div>
      </div>

      <label className="bkp-field">
        <span>选择目标组件</span>
        <UiSelect
          ariaLabel="在线下载目标组件"
          value={compId}
          disabled={!connected || busy}
          onValueChange={v => onSelectComponent(v as RuntimeComponentId)}
          options={[
            { value: 'local-runtime', label: '离线语音与文字识别组件（语音转录 / 画面文字 / 语义检索）' },
            { value: 'pi-runtime', label: '内置助手运行环境' },
          ]}
        />
      </label>

      <details className="settings-disclosure rdist-feed-disclosure" open={!defaults.readyForAutoDownload}>
        <summary>
          <span className="bkp-summary-left">
            <SlidersHorizontal size={13} aria-hidden="true" />
            高级：自定义组件下载地址与完整性校验摘要
          </span>
        </summary>
        <div className="bkp-remote-body">
          <div className="bkp-two-col">
            <label className="bkp-field">
              <span>组件下载地址（HTTPS / 本机回环）</span>
              <input
                type="url"
                aria-label="组件下载地址"
                placeholder="https://releases.example.com/local-runtime.zip"
                disabled={!connected || busy}
                value={downloadUrl}
                onChange={e => { manualUrlRef.current = true; setDownloadUrl(e.target.value); setError(''); }}
              />
            </label>
            <label className="bkp-field">
              <span>预期完整性校验值（64 位十六进制）</span>
              <input
                type="text"
                aria-label="在线下载预期 SHA-256 校验值"
                placeholder="输入 64 位校验摘要"
                spellCheck={false}
                disabled={!connected || busy}
                value={expectedSha}
                onChange={e => { manualShaRef.current = true; setExpectedSha(e.target.value); setError(''); }}
              />
            </label>
          </div>
        </div>
      </details>

      {showProgress && progress && (
        <div className="rdist-progress-box" data-tone={stage.tone} role="status" aria-live="polite">
          <div className="rdist-progress-head">
            <strong data-component-id={progress.component_id || undefined}>
              {formatRuntimeComponentLabel(progress.component_id)} · {stage.label}
            </strong>
            <span className="rdist-progress-nums">
              {pct}% · {formatHydrationBytes(progress.downloaded_bytes, progress.total_bytes)}
            </span>
          </div>
          <div className="rdist-progress-track" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
            <div
              className={`rdist-progress-fill${isActiveTransfer ? ' is-animated' : ''}`}
              style={{ width: `${pct}%` }}
            />
          </div>
          {progress.detail && progress.detail !== stage.label && (
            <small className="rdist-progress-detail">{progress.detail}</small>
          )}
        </div>
      )}

      {error && (
        <div className="rdist-inline-err-row" role="alert">
          <p className="bkp-inline-err">{error}</p>
          <button
            type="button"
            className="btn-secondary rdist-retry-btn"
            disabled={!canStart}
            onClick={() => void handleDownloadHydrate()}
          >
            <RotateCcw size={12} aria-hidden="true" />
            <span>重试</span>
          </button>
        </div>
      )}
    </div>
  );
}
