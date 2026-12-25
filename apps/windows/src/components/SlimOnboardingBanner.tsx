import { CloudDownload, Package, RotateCcw, Square, X } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  cancelRuntimeHydration,
  downloadAndHydrateRuntimeComponent,
  getRuntimeHydrationProgress,
  type RuntimeComponentId,
  type RuntimeDistributionStatus,
  type RuntimeHydrationProgress,
} from '../bridge';
import {
  CANCELLED_HYDRATION_NOTICE,
  clampProgressPercent,
  formatHydrationBytes,
  formatHydrationStage,
  formatRuntimeComponentLabel,
  isHydrationCancelledError,
  resolveComponentManifestDefaults,
  shouldShowSlimOnboardingBanner,
  summarizeMissingRuntimeComponents,
} from '../features/settings/updaterHelpers';
import './slim-onboarding-banner.css';

export function SlimOnboardingBanner({
  runtimeStatus,
  dismissed,
  onDismiss,
  onOpenRuntimeSettings,
  onHydrated,
}: {
  runtimeStatus: RuntimeDistributionStatus | null;
  dismissed: boolean;
  onDismiss: () => void;
  onOpenRuntimeSettings: () => void;
  onHydrated: () => Promise<void> | void;
}) {
  const [busy, setBusy] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState<RuntimeHydrationProgress | null>(null);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const cancelRef = useRef(false);

  const pollProgress = useCallback(async (): Promise<RuntimeHydrationProgress | null> => {
    try {
      const next = await getRuntimeHydrationProgress();
      if (alive.current && next.state !== 'idle') setProgress(next);
      return next;
    } catch {
      return null;
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  useEffect(() => {
    if (!busy) return;
    const t = window.setInterval(() => void pollProgress(), 400);
    return () => window.clearInterval(t);
  }, [busy, pollProgress]);

  if (!shouldShowSlimOnboardingBanner(runtimeStatus, dismissed)) return null;
  const summary = summarizeMissingRuntimeComponents(runtimeStatus);
  const targetId = (summary.primaryMissing?.id === 'pi-runtime' ? 'pi-runtime' : 'local-runtime') as RuntimeComponentId;
  const defaults = resolveComponentManifestDefaults(runtimeStatus, targetId);
  async function handleOneClickDownload() {
    if (busy) return;
    if (!defaults.readyForAutoDownload) {
      onOpenRuntimeSettings();
      return;
    }
    cancelRef.current = false;
    setBusy(true);
    setError('');
    setProgress({
      component_id: targetId,
      state: 'downloading',
      downloaded_bytes: 0,
      total_bytes: defaults.bytes,
      percent: 0,
      detail: '正在建立断点续传连接…',
    });
    try {
      const done = await downloadAndHydrateRuntimeComponent(targetId, defaults.downloadUrl, defaults.expectedSha256);
      await pollProgress();
      toast.success(`${done.label} 安装校验完成`);
      await onHydrated();
    } catch (e) {
      const latest = await pollProgress();
      if (alive.current) {
        if (cancelRef.current || latest?.state === 'cancelled' || isHydrationCancelledError(e)) {
          setProgress(prev => ({
            component_id: latest?.component_id ?? prev?.component_id ?? targetId,
            state: 'cancelled',
            downloaded_bytes: latest?.downloaded_bytes ?? prev?.downloaded_bytes ?? 0,
            total_bytes: latest?.total_bytes ?? prev?.total_bytes ?? defaults.bytes,
            percent: latest?.percent ?? prev?.percent ?? 0,
            detail: CANCELLED_HYDRATION_NOTICE,
          }));
        } else {
          setError((e as Error).message || '在线下载失败，可前往组件设置配置自定义镜像或离线包。');
        }
      }
    } finally {
      cancelRef.current = false;
      if (alive.current) setBusy(false);
    }
  }

  async function handleCancel() {
    if (cancelling) return;
    cancelRef.current = true;
    setCancelling(true);
    try {
      const next = await cancelRuntimeHydration();
      if (alive.current) setProgress({ ...next, state: 'cancelled', detail: CANCELLED_HYDRATION_NOTICE });
      toast.info(CANCELLED_HYDRATION_NOTICE);
    } catch (e) {
      if (alive.current) setError((e as Error).message || '取消下载失败。');
    } finally {
      if (alive.current) setCancelling(false);
    }
  }

  const stage = formatHydrationStage(progress?.state ?? 'idle');
  const pct = clampProgressPercent(progress?.percent ?? 0);
  const showProgress = Boolean(progress && progress.state !== 'idle');
  const isActiveTransfer =
    progress?.state === 'downloading' || progress?.state === 'verifying' || progress?.state === 'extracting';
  const isCancelled = progress?.state === 'cancelled';

  return (
    <section
      className="slim-banner"
      data-testid="slim-onboarding-banner"
      data-tone={error || isCancelled ? 'warning' : 'accent'}
      role="region"
      aria-label="轻量版首次启动组件提示"
    >
      <div className="slim-banner-row">
        <div className="slim-banner-copy">
          <span className="slim-banner-icon" aria-hidden="true"><Package /></span>
          <div className="slim-banner-text">
            <strong>轻量版首次启动：还需安装本机语音、文字识别与语义检索组件</strong>
            <small>
              待补齐 {summary.missingCount} 项离线组件（约 {summary.sizeLabel}），自动优选中国大陆加速节点，支持断点续传与安全完整性校验。
            </small>
          </div>
        </div>
        <div className="slim-banner-actions">
          {progress?.state === 'downloading' ? (
            <button
              type="button"
              className="slim-banner-btn slim-banner-secondary is-warn"
              disabled={cancelling}
              onClick={() => void handleCancel()}
            >
              <Square aria-hidden="true" />
              <span>{cancelling ? '正在取消…' : '取消下载'}</span>
            </button>
          ) : (
            <button
              type="button"
              className="slim-banner-btn slim-banner-primary"
              disabled={busy}
              onClick={() => void handleOneClickDownload()}
            >
              {error ? <RotateCcw aria-hidden="true" /> : <CloudDownload aria-hidden="true" />}
              <span>
                {busy
                  ? '下载校验中…'
                  : error
                    ? '重试安装离线组件'
                    : isCancelled
                      ? '继续断点下载'
                      : '一键安装本机离线组件'}
              </span>
            </button>
          )}
          <button type="button" className="slim-banner-btn slim-banner-secondary" onClick={onOpenRuntimeSettings}>
            组件与节点设置
          </button>
          <button
            type="button"
            className="slim-banner-btn slim-banner-dismiss"
            disabled={busy}
            onClick={onDismiss}
          >
            <X aria-hidden="true" />
            <span>稍后再说</span>
          </button>
        </div>
      </div>
      {showProgress && progress && (
        <div className="slim-banner-progress" role="status" aria-live="polite">
          <div className="slim-banner-progress-head">
            <span data-component-id={progress.component_id || undefined}>
              {formatRuntimeComponentLabel(progress.component_id)} · {stage.label}
            </span>
            <span>{pct}% · {formatHydrationBytes(progress.downloaded_bytes, progress.total_bytes)}</span>
          </div>
          <div className="slim-banner-track" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
            <div
              className={`slim-banner-fill${isActiveTransfer ? ' is-animated' : ''}`}
              data-tone={stage.tone}
              style={{ width: `${pct}%` }}
            />
          </div>
        </div>
      )}
      {error && (
        <div className="slim-banner-err-row" role="alert">
          <p className="slim-banner-err">{error}</p>
          <button
            type="button"
            className="slim-banner-retry-link"
            disabled={busy}
            onClick={() => void handleOneClickDownload()}
          >
            <RotateCcw size={12} aria-hidden="true" />
            <span>重试</span>
          </button>
        </div>
      )}
    </section>
  );
}
