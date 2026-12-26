import { ArrowDownToLine, CheckCircle2, ExternalLink, Gauge, Globe, RefreshCw, ShieldAlert, ShieldCheck, SlidersHorizontal } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  checkAppUpdate,
  downloadAndInstallUpdate,
  getDownloadMirrorStatus,
  saveDownloadMirrorConfig,
  type AppUpdateCheckResult,
  type AppUpdateInstallResult,
  type DownloadMirrorStatus,
} from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { UiSwitch } from '../../components/ui/Switch';
import { humanizeUiError } from '../../lib/humanizeUiError';
import {
  OFFICIAL_GITHUB_RELEASES_URL,
  OFFICIAL_GITHUB_REPO,
  readAutoUpdatePrefs,
  saveAutoUpdatePrefs,
  type AppAutoUpdateController,
} from '../updates/useAppAutoUpdate';
import { shortHash } from './backupHelpers';
import { openSafeExternalUrl } from './PiOAuthCard';
import { describeAppUpdateStatus, isSafeHttpDownloadUrl } from './updaterHelpers';

function formatLastChecked(ts: number): string {
  if (!ts || !Number.isFinite(ts)) return '尚未检查';
  try {
    return new Date(ts).toLocaleString('zh-CN', {
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
    });
  } catch {
    return '刚刚';
  }
}

export function AppUpdaterCard({
  connected,
  appVersion,
  updaterConfigured = false,
  updateChannel = 'stable',
  autoUpdate,
}: {
  connected: boolean;
  appVersion?: string | null;
  updaterConfigured?: boolean;
  updateChannel?: string | null;
  autoUpdate?: AppAutoUpdateController;
}) {
  const [feedUrl, setFeedUrl] = useState('');
  const [localChecking, setLocalChecking] = useState(false);
  const [localInstalling, setLocalInstalling] = useState(false);
  const [localResult, setLocalResult] = useState<AppUpdateCheckResult | null>(null);
  const [localInstallRes, setLocalInstallRes] = useState<AppUpdateInstallResult | null>(null);
  const [localError, setLocalError] = useState('');
  const [localAutoCheck, setLocalAutoCheck] = useState(() => readAutoUpdatePrefs().autoCheckEnabled);
  const [localLastChecked, setLocalLastChecked] = useState(() => readAutoUpdatePrefs().lastCheckedAtMs);
  const [mirrorStatus, setMirrorStatus] = useState<DownloadMirrorStatus | null>(null);
  const [mirrorMode, setMirrorMode] = useState('auto');
  const [customMirrorPrefix, setCustomMirrorPrefix] = useState('');
  const [mirrorBusy, setMirrorBusy] = useState(false);
  const lockRef = useRef(false);
  const aliveRef = useRef(true);

  const loadMirrorStatus = useCallback(async (probeNow = false) => {
    if (!connected) return;
    setMirrorBusy(true);
    try {
      const next = await getDownloadMirrorStatus(probeNow);
      if (aliveRef.current) {
        setMirrorStatus(next);
        setMirrorMode(next.mode || 'auto');
        setCustomMirrorPrefix(next.custom_prefix || '');
      }
      if (probeNow) {
        const ms = next.active_latency_ms ? ` · ${next.active_latency_ms}ms` : '';
        toast.success(`已优选下载节点：${next.active_node_label}${ms}`);
      }
    } catch (e) {
      if (probeNow && aliveRef.current) {
        setLocalError((e as Error).message || '测速优选下载节点失败。');
      }
    } finally {
      if (aliveRef.current) setMirrorBusy(false);
    }
  }, [connected]);

  useEffect(() => {
    aliveRef.current = true;
    if (connected) void loadMirrorStatus(false);
    return () => { aliveRef.current = false; };
  }, [connected, loadMirrorStatus]);

  async function handleMirrorModeChange(nextMode: string) {
    setMirrorMode(nextMode);
    setLocalError('');
    if (nextMode === 'custom') return;
    if (!connected || mirrorBusy) return;
    setMirrorBusy(true);
    try {
      const next = await saveDownloadMirrorConfig({
        mode: nextMode,
        custom_prefix: customMirrorPrefix.trim() || undefined,
        probe_now: nextMode === 'auto',
      });
      if (aliveRef.current) {
        setMirrorStatus(next);
        setMirrorMode(next.mode || nextMode);
      }
      toast.success(`下载节点已切换：${next.active_node_label}`);
    } catch (e) {
      if (aliveRef.current) setLocalError((e as Error).message || '保存下载加速节点失败。');
    } finally {
      if (aliveRef.current) setMirrorBusy(false);
    }
  }

  async function handleSaveCustomMirror() {
    const clean = customMirrorPrefix.trim();
    if (!clean.startsWith('https://') || clean.length < 12) {
      setLocalError('自定义镜像前缀必须以 https:// 开头（例如 https://mirror.example.com/）。');
      return;
    }
    if (!connected || mirrorBusy) return;
    setMirrorBusy(true);
    setLocalError('');
    try {
      const next = await saveDownloadMirrorConfig({
        mode: 'custom',
        custom_prefix: clean,
        probe_now: false,
      });
      if (aliveRef.current) {
        setMirrorStatus(next);
        setMirrorMode(next.mode || 'custom');
        setCustomMirrorPrefix(next.custom_prefix || clean);
      }
      toast.success('已保存自定义下载镜像前缀');
    } catch (e) {
      if (aliveRef.current) setLocalError((e as Error).message || '保存自定义镜像前缀失败。');
    } finally {
      if (aliveRef.current) setMirrorBusy(false);
    }
  }

  const checking = autoUpdate ? autoUpdate.checking : localChecking;
  const installing = autoUpdate ? autoUpdate.installing : localInstalling;
  const result = autoUpdate ? autoUpdate.result : localResult;
  const installRes = autoUpdate ? autoUpdate.installResult : localInstallRes;
  const error = autoUpdate ? (localError || autoUpdate.error) : localError;
  const autoCheckEnabled = autoUpdate ? autoUpdate.autoCheckEnabled : localAutoCheck;
  const lastCheckedAtMs = autoUpdate ? autoUpdate.lastCheckedAtMs : localLastChecked;

  function handleToggleAutoCheck(next: boolean) {
    if (autoUpdate) {
      autoUpdate.setAutoCheckEnabled(next);
    } else {
      setLocalAutoCheck(next);
      const cur = readAutoUpdatePrefs();
      saveAutoUpdatePrefs({ ...cur, autoCheckEnabled: next });
    }
    toast.success(next ? '已开启自动检查并推送新版本通知' : '已关闭自动检查更新，仍可随时手动检查');
  }

  async function handleCheck() {
    if (!connected || checking || installing) return;
    const customFeed = feedUrl.trim();
    if (customFeed && !isSafeHttpDownloadUrl(customFeed)) {
      setLocalError('自定义更新源仅支持 HTTPS 或本机回环（127.0.0.1 / localhost）地址。');
      return;
    }
    setLocalError('');
    if (autoUpdate) {
      await autoUpdate.checkNow(customFeed || undefined, false);
      return;
    }
    if (lockRef.current) return;
    lockRef.current = true;
    setLocalChecking(true);
    setLocalInstallRes(null);
    try {
      const res = await checkAppUpdate(customFeed || undefined);
      setLocalResult(res);
      const now = Date.now();
      setLocalLastChecked(now);
      const cur = readAutoUpdatePrefs();
      saveAutoUpdatePrefs({ ...cur, lastCheckedAtMs: now });
      if (res.update_available) {
        toast.success(`发现新版本 v${res.latest_version ?? ''}`);
      } else {
        toast.success(res.message || '当前已是最新版本');
      }
    } catch (e) {
      setLocalError((e as Error).message || '检查应用更新失败。');
    } finally {
      lockRef.current = false;
      setLocalChecking(false);
    }
  }

  async function handleInstall() {
    if (!connected || !result?.download_url || !result.sha256 || installing) return;
    if (autoUpdate) {
      await autoUpdate.installNow();
      return;
    }
    if (lockRef.current) return;
    lockRef.current = true;
    setLocalInstalling(true);
    setLocalError('');
    try {
      const res = await downloadAndInstallUpdate(result.download_url, result.sha256, true);
      setLocalInstallRes(res);
      toast.success(res.launched ? '更新安装包已校验并启动升级' : '更新安装包已下载并校验完成');
    } catch (e) {
      setLocalError((e as Error).message || '下载并升级失败。');
    } finally {
      lockRef.current = false;
      setLocalInstalling(false);
    }
  }

  async function handleOpenReleasePage() {
    if (autoUpdate) {
      await autoUpdate.openReleasePage();
      return;
    }
    const target =
      result?.download_url && result.download_url.startsWith('https://')
        ? result.download_url
        : OFFICIAL_GITHUB_RELEASES_URL;
    await openSafeExternalUrl(target);
  }

  const summary = result ? describeAppUpdateStatus(result) : null;
  const shownVersion = result?.current_version || appVersion || '—';

  return (
    <div className="bkp-card rdist-updater-card" aria-labelledby="app-updater-title" data-testid="app-updater-card">
      <div className="bkp-card-head">
        <div className="bkp-card-title-group">
          <strong id="app-updater-title" className="bkp-card-title">
            <ShieldCheck size={14} aria-hidden="true" />
            软件更新与自动推送
          </strong>
          <small>
            当前版本 v{shownVersion} · 官方仓库 {OFFICIAL_GITHUB_REPO}（{updateChannel || 'stable'}）
            {updaterConfigured ? ' · 安全签名校验已就绪' : ''} · 上次检查：{formatLastChecked(lastCheckedAtMs)}
          </small>
        </div>
        <div className="bkp-head-right">
          <button
            type="button"
            className="btn-secondary bkp-action-btn"
            disabled={!connected || checking || installing}
            onClick={() => void handleCheck()}
          >
            <RefreshCw size={13} className={checking ? 'spin' : undefined} aria-hidden="true" />
            <span>{checking ? '正在检查…' : '检查更新'}</span>
          </button>
        </div>
      </div>

      <div className="rdist-auto-push-row">
        <div className="rdist-auto-push-copy">
          <strong>自动检查并推送新版本</strong>
          <small>启动后与每 6 小时静默检查 GitHub Releases，有新版时顶部自动推送升级提醒。</small>
        </div>
        <UiSwitch
          checked={autoCheckEnabled}
          ariaLabel="自动检查并推送新版本"
          onCheckedChange={handleToggleAutoCheck}
        />
      </div>

      <div className="rdist-mirror-box" data-testid="download-mirror-panel">
        <div className="rdist-mirror-head">
          <div className="rdist-mirror-copy">
            <strong>
              <Globe size={13} aria-hidden="true" />
              下载加速节点（软件更新与轻量版组件包共用）
            </strong>
            <small>
              {mirrorStatus
                ? `当前优选：${mirrorStatus.active_node_label}${mirrorStatus.active_latency_ms ? `（${mirrorStatus.active_latency_ms}ms）` : ''} · 失败自动切换并断点续传`
                : '中国大陆网络自动优选低延迟加速节点，所有文件强制校验 SHA-256。'}
            </small>
          </div>
          <button
            type="button"
            className="btn-secondary bkp-action-btn"
            disabled={!connected || mirrorBusy}
            onClick={() => void loadMirrorStatus(true)}
          >
            <Gauge size={13} className={mirrorBusy ? 'spin' : undefined} aria-hidden="true" />
            <span>{mirrorBusy ? '测速中…' : '测速优选'}</span>
          </button>
        </div>
        <div className="rdist-mirror-controls">
          <UiSelect
            ariaLabel="下载加速节点模式"
            value={mirrorMode}
            disabled={!connected || mirrorBusy}
            onValueChange={v => void handleMirrorModeChange(v)}
            options={[
              { value: 'auto', label: '自动优选（中国大陆自动加速）' },
              { value: 'direct', label: '仅 GitHub 官方直连' },
              ...(mirrorStatus?.nodes ?? [])
                .filter(n => n.kind !== 'direct')
                .map(n => ({
                  value: `node:${n.id}`,
                  label: n.latency_ms
                    ? `${n.label}（${n.latency_ms}ms）`
                    : n.reachable === false
                      ? `${n.label}（暂不可达）`
                      : n.label,
                })),
              { value: 'custom', label: '自定义 HTTPS 镜像前缀…' },
            ]}
          />
        </div>
        {mirrorMode === 'custom' && (
          <div className="bkp-input-row rdist-mirror-custom">
            <input
              type="url"
              aria-label="自定义加速镜像前缀"
              placeholder="例如 https://mirror.example.com/"
              disabled={!connected || mirrorBusy}
              value={customMirrorPrefix}
              onChange={e => { setCustomMirrorPrefix(e.target.value); setLocalError(''); }}
            />
            <button
              type="button"
              className="btn-primary bkp-action-btn"
              disabled={!connected || mirrorBusy || !customMirrorPrefix.trim()}
              onClick={() => void handleSaveCustomMirror()}
            >
              应用镜像
            </button>
          </div>
        )}
      </div>

      <details className="settings-disclosure rdist-feed-disclosure">
        <summary>
          <span className="bkp-summary-left">
            <SlidersHorizontal size={13} aria-hidden="true" />
            自定义更新源 URL（留空默认同步 GitHub 仓库）
          </span>
        </summary>
        <div className="bkp-remote-body">
          <label className="bkp-field">
            <span>企业镜像或自定义更新清单地址（HTTPS / 本机回环，可选）</span>
            <input
              type="url"
              aria-label="自定义更新源 URL"
              placeholder={`https://github.com/${OFFICIAL_GITHUB_REPO}/releases/latest/download/latest.json`}
              disabled={!connected || checking || installing}
              value={feedUrl}
              onChange={e => { setFeedUrl(e.target.value); setLocalError(''); }}
            />
          </label>
        </div>
      </details>

      {result && summary && (
        <div className={`bkp-banner ${result.update_available ? 'is-ok' : ''}`} role="status">
          <div className="rdist-update-head">
            <div className="bkp-banner-head">
              <CheckCircle2 size={14} aria-hidden="true" />
              <strong>{summary.headline}</strong>
            </div>
            <span className="settings-pill" data-tone={summary.signatureVerified ? 'positive' : undefined}>
              {summary.signatureVerified
                ? <ShieldCheck size={11} aria-hidden="true" />
                : <ShieldAlert size={11} aria-hidden="true" />}
              {summary.signatureVerified ? summary.signatureLabel : 'GitHub 官方 HTTPS 通道'}
            </span>
          </div>
          {result.message && <p className="rdist-update-msg">{humanizeUiError(result.message, result.message)}</p>}
          {result.pub_date && <small className="bkp-muted-line">发布时间：{result.pub_date}</small>}
          {result.release_notes && (
            <pre className="rdist-release-notes">{result.release_notes}</pre>
          )}
          {result.update_available && (
            <div className="rdist-update-actions">
              {summary.canInstall ? (
                <button
                  type="button"
                  className="btn-primary bkp-action-btn"
                  disabled={!connected || installing || checking}
                  onClick={() => void handleInstall()}
                >
                  <ArrowDownToLine size={14} aria-hidden="true" />
                  <span>{installing ? '正在下载并校验升级包…' : '下载并一键升级'}</span>
                </button>
              ) : (
                <button
                  type="button"
                  className="btn-primary bkp-action-btn"
                  onClick={() => void handleOpenReleasePage()}
                >
                  <ExternalLink size={14} aria-hidden="true" />
                  <span>打开 GitHub 下载新版</span>
                </button>
              )}
              {result.sha256 && (
                <span className="bkp-muted-line">SHA-256：{shortHash(result.sha256, 16)}</span>
              )}
              {autoUpdate?.bannerVisible && (
                <button
                  type="button"
                  className="btn-ghost bkp-action-btn"
                  onClick={autoUpdate.dismissUpdateBanner}
                >
                  忽略此版本
                </button>
              )}
            </div>
          )}
        </div>
      )}

      {installRes && (
        <div className="bkp-banner is-ok" role="status">
          <div className="bkp-banner-head">
            <CheckCircle2 size={14} aria-hidden="true" />
            <strong>{installRes.message || '升级包准备就绪'}</strong>
          </div>
          <p className="bkp-path-echo" title={installRes.installer_path}>
            安装包：{installRes.installer_path}（SHA-256 {shortHash(installRes.sha256, 12)}）
          </p>
        </div>
      )}

      {error && (
        <div className="rdist-inline-err-row" role="alert">
          <p className="bkp-inline-err">{humanizeUiError(error, '检查或安装更新时遇到问题（本机数据安全），请稍后重试。')}</p>
          <button
            type="button"
            className="btn-secondary rdist-retry-btn"
            disabled={!connected || checking || installing}
            onClick={() => void handleCheck()}
          >
            <RefreshCw size={12} aria-hidden="true" />
            <span>重新检查</span>
          </button>
        </div>
      )}
    </div>
  );
}
