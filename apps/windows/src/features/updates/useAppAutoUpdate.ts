import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  checkAppUpdate,
  downloadAndInstallUpdate,
  type AppUpdateCheckResult,
  type AppUpdateInstallResult,
} from '../../bridge';
import { openSafeExternalUrl } from '../settings/PiOAuthCard';
import { isSafeHttpDownloadUrl } from '../settings/updaterHelpers';

export const OFFICIAL_GITHUB_REPO = 'WarmyWind/MemoWeave';
export const OFFICIAL_GITHUB_RELEASES_URL = 'https://github.com/WarmyWind/MemoWeave/releases/latest';

const STORAGE_KEY = 'memoweave.desktop.auto_update.v1';
const AUTO_CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;
const STARTUP_CHECK_DELAY_MS = 8_000;

export interface AutoUpdatePrefs {
  autoCheckEnabled: boolean;
  dismissedVersion: string | null;
  lastCheckedAtMs: number;
}

export const DEFAULT_AUTO_UPDATE_PREFS: AutoUpdatePrefs = {
  autoCheckEnabled: true,
  dismissedVersion: null,
  lastCheckedAtMs: 0,
};

export function readAutoUpdatePrefs(): AutoUpdatePrefs {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULT_AUTO_UPDATE_PREFS };
    const parsed = JSON.parse(raw) as Partial<AutoUpdatePrefs>;
    return {
      autoCheckEnabled: typeof parsed.autoCheckEnabled === 'boolean' ? parsed.autoCheckEnabled : true,
      dismissedVersion:
        typeof parsed.dismissedVersion === 'string' && parsed.dismissedVersion.trim()
          ? parsed.dismissedVersion.trim()
          : null,
      lastCheckedAtMs:
        typeof parsed.lastCheckedAtMs === 'number' && Number.isFinite(parsed.lastCheckedAtMs)
          ? parsed.lastCheckedAtMs
          : 0,
    };
  } catch {
    return { ...DEFAULT_AUTO_UPDATE_PREFS };
  }
}

export function saveAutoUpdatePrefs(next: AutoUpdatePrefs): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Ignore restricted storage environments.
  }
}

export function normalizeVersionTag(raw?: string | null): string {
  return (raw || '').trim().replace(/^v/i, '');
}

export function shouldAutoPushUpdate(
  result: AppUpdateCheckResult | null,
  dismissedVersion: string | null,
): boolean {
  if (!result?.update_available) return false;
  const latest = normalizeVersionTag(result.latest_version);
  if (!latest) return false;
  const dismissed = normalizeVersionTag(dismissedVersion);
  return !dismissed || latest !== dismissed;
}

export function isAutoCheckDue(lastCheckedAtMs: number, nowMs = Date.now()): boolean {
  return !Number.isFinite(lastCheckedAtMs) || lastCheckedAtMs <= 0 || nowMs - lastCheckedAtMs >= AUTO_CHECK_INTERVAL_MS;
}

export interface AppAutoUpdateController {
  autoCheckEnabled: boolean;
  setAutoCheckEnabled: (enabled: boolean) => void;
  checking: boolean;
  installing: boolean;
  result: AppUpdateCheckResult | null;
  installResult: AppUpdateInstallResult | null;
  error: string;
  lastCheckedAtMs: number;
  hasPendingUpdate: boolean;
  bannerVisible: boolean;
  checkNow: (customFeedUrl?: string, silent?: boolean) => Promise<AppUpdateCheckResult | null>;
  installNow: () => Promise<void>;
  openReleasePage: () => Promise<void>;
  dismissUpdateBanner: () => void;
}

export function useAppAutoUpdate({
  connected,
  onOpenUpdateSettings,
}: {
  connected: boolean;
  onOpenUpdateSettings?: () => void;
}): AppAutoUpdateController {
  const [prefs, setPrefs] = useState<AutoUpdatePrefs>(() => readAutoUpdatePrefs());
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [result, setResult] = useState<AppUpdateCheckResult | null>(null);
  const [installResult, setInstallResult] = useState<AppUpdateInstallResult | null>(null);
  const [error, setError] = useState('');
  const lockRef = useRef(false);
  const toastedVersionRef = useRef<string>('');
  const onOpenRef = useRef(onOpenUpdateSettings);
  onOpenRef.current = onOpenUpdateSettings;

  const updatePrefs = useCallback((patch: Partial<AutoUpdatePrefs>) => {
    setPrefs(prev => {
      const next = { ...prev, ...patch };
      saveAutoUpdatePrefs(next);
      return next;
    });
  }, []);

  const setAutoCheckEnabled = useCallback((enabled: boolean) => {
    updatePrefs({ autoCheckEnabled: enabled });
  }, [updatePrefs]);

  const checkNow = useCallback(async (customFeedUrl?: string, silent = false): Promise<AppUpdateCheckResult | null> => {
    if (!connected || lockRef.current) return null;
    const feed = (customFeedUrl || '').trim();
    if (feed && !isSafeHttpDownloadUrl(feed)) {
      if (!silent) {
        setError('自定义更新源仅支持 HTTPS 或本机回环（127.0.0.1 / localhost）地址。');
      }
      return null;
    }
    lockRef.current = true;
    setChecking(true);
    if (!silent) {
      setError('');
      setInstallResult(null);
    }
    try {
      const res = await checkAppUpdate(feed || undefined);
      setResult(res);
      const nowMs = Date.now();
      updatePrefs({ lastCheckedAtMs: nowMs });
      const latestTag = normalizeVersionTag(res.latest_version);
      if (res.update_available && latestTag) {
        if (!silent || toastedVersionRef.current !== latestTag) {
          toastedVersionRef.current = latestTag;
          toast.info(`发现织记新版本 v${latestTag}`, {
            description: '来自 GitHub 官方仓库 WarmyWind/MemoWeave，点击查看更新并升级。',
            duration: 5600,
            action: onOpenRef.current
              ? { label: '前往更新', onClick: () => onOpenRef.current?.() }
              : undefined,
          });
        }
      } else if (!silent) {
        toast.success(res.message || '当前已是最新版本');
      }
      return res;
    } catch (e) {
      if (!silent) {
        setError((e as Error).message || '检查应用更新失败，请确认网络连接后重试。');
      }
      return null;
    } finally {
      lockRef.current = false;
      setChecking(false);
    }
  }, [connected, updatePrefs]);

  // Background auto-check & auto-push on startup (delayed 8s) and every 6 hours
  useEffect(() => {
    if (!connected || !prefs.autoCheckEnabled) return;
    let alive = true;
    const runIfDue = () => {
      if (!alive || document.hidden) return;
      const latestPrefs = readAutoUpdatePrefs();
      if (!latestPrefs.autoCheckEnabled) return;
      if (isAutoCheckDue(latestPrefs.lastCheckedAtMs)) {
        void checkNow(undefined, true);
      }
    };
    const startupTimer = window.setTimeout(runIfDue, STARTUP_CHECK_DELAY_MS);
    const interval = window.setInterval(runIfDue, AUTO_CHECK_INTERVAL_MS);
    return () => {
      alive = false;
      window.clearTimeout(startupTimer);
      window.clearInterval(interval);
    };
  }, [connected, prefs.autoCheckEnabled, checkNow]);

  const installNow = useCallback(async () => {
    if (!connected || !result?.download_url || !result.sha256 || lockRef.current) return;
    lockRef.current = true;
    setInstalling(true);
    setError('');
    try {
      const res = await downloadAndInstallUpdate(result.download_url, result.sha256, true);
      setInstallResult(res);
      toast.success(res.launched ? '更新安装包已校验并启动升级' : '更新安装包已下载并校验完成');
    } catch (e) {
      setError((e as Error).message || '下载并升级失败。');
    } finally {
      lockRef.current = false;
      setInstalling(false);
    }
  }, [connected, result]);

  const openReleasePage = useCallback(async () => {
    const target =
      result?.download_url && result.download_url.startsWith('https://')
        ? result.download_url
        : OFFICIAL_GITHUB_RELEASES_URL;
    await openSafeExternalUrl(target);
  }, [result]);

  const dismissUpdateBanner = useCallback(() => {
    const latest = normalizeVersionTag(result?.latest_version);
    if (latest) {
      updatePrefs({ dismissedVersion: latest });
    }
  }, [result?.latest_version, updatePrefs]);

  const hasPendingUpdate = Boolean(result?.update_available && normalizeVersionTag(result.latest_version));
  const bannerVisible = shouldAutoPushUpdate(result, prefs.dismissedVersion);

  return {
    autoCheckEnabled: prefs.autoCheckEnabled,
    setAutoCheckEnabled,
    checking,
    installing,
    result,
    installResult,
    error,
    lastCheckedAtMs: prefs.lastCheckedAtMs,
    hasPendingUpdate,
    bannerVisible,
    checkNow,
    installNow,
    openReleasePage,
    dismissUpdateBanner,
  };
}
