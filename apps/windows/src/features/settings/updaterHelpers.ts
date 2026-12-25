import type {
  AppUpdateCheckResult,
  RuntimeComponentId,
  RuntimeComponentStatus,
  RuntimeDistributionStatus,
} from '../../backupDistContracts';
import { formatByteSize, isValidSha256Hex } from './backupHelpers';

export const CANCELLED_HYDRATION_NOTICE = '已取消下载（已保留断点续传缓存 .part，再次点击可继续）';

export function formatRuntimeComponentLabel(id: string | null | undefined): string {
  switch ((id ?? '').trim()) {
    case 'local-runtime':
      return '离线语音与文字识别组件';
    case 'pi-runtime':
      return '内置助手运行环境';
    default:
      return '离线运行组件';
  }
}

export function isSafeHttpDownloadUrl(raw: string): boolean {
  const t = raw.trim();
  if (!t) return false;
  try {
    const parsed = new URL(t);
    if (parsed.protocol === 'https:') return Boolean(parsed.hostname);
    if (parsed.protocol === 'http:') {
      const h = parsed.hostname.toLowerCase();
      return h === '127.0.0.1' || h === 'localhost' || h === '::1' || h === '[::1]';
    }
    return false;
  } catch {
    return false;
  }
}

export interface HydrationStageDisplay {
  label: string;
  tone: 'neutral' | 'active' | 'positive' | 'warning' | 'danger';
}

export function formatHydrationStage(state: string): HydrationStageDisplay {
  switch (state) {
    case 'downloading':
      return { label: '正在断点下载…', tone: 'active' };
    case 'verifying':
      return { label: '正在校验 SHA-256…', tone: 'active' };
    case 'extracting':
      return { label: '正在解压并部署组件…', tone: 'active' };
    case 'done':
      return { label: '下载并校验完成', tone: 'positive' };
    case 'cancelled':
      return { label: CANCELLED_HYDRATION_NOTICE, tone: 'warning' };
    case 'error':
      return { label: '下载或校验未完成', tone: 'warning' };
    default:
      return { label: '等待开始', tone: 'neutral' };
  }
}

export function clampProgressPercent(percent: number): number {
  if (!Number.isFinite(percent)) return 0;
  return Math.max(0, Math.min(100, Math.round(percent)));
}

export function formatHydrationBytes(downloaded: number, total: number): string {
  const dl = formatByteSize(Math.max(0, downloaded || 0));
  if (Number.isFinite(total) && total > 0) {
    return `${dl} / ${formatByteSize(total)}`;
  }
  return dl;
}

export interface AppUpdateSummaryDisplay {
  headline: string;
  tone: 'positive' | 'accent' | 'muted';
  signatureLabel: string;
  signatureVerified: boolean;
  canInstall: boolean;
}

export function describeAppUpdateStatus(res: AppUpdateCheckResult): AppUpdateSummaryDisplay {
  const canInstall = Boolean(
    res.update_available &&
    res.signature_verified === true &&
    res.download_url &&
    isSafeHttpDownloadUrl(res.download_url) &&
    res.sha256 &&
    isValidSha256Hex(res.sha256),
  );
  return {
    headline: res.update_available
      ? `发现新版本 v${(res.latest_version ?? '').replace(/^v/i, '') || '新版本'}`
      : '当前已是最新版本',
    tone: res.update_available ? 'accent' : 'positive',
    signatureLabel: res.signature_verified
      ? 'Ed25519 签名已校验'
      : res.update_available
        ? '未通过官方签名校验 · 请前往 GitHub Releases 手动下载'
        : '未签名 / 未配置公钥',
    signatureVerified: Boolean(res.signature_verified),
    canInstall,
  };
}

export interface ComponentManifestDefaults {
  componentId: RuntimeComponentId;
  downloadUrl: string;
  expectedSha256: string;
  bytes: number;
  label: string;
  installed: boolean;
  readyForAutoDownload: boolean;
}

export function resolveComponentManifestDefaults(
  status: RuntimeDistributionStatus | null | undefined,
  componentId: RuntimeComponentId,
): ComponentManifestDefaults {
  const match = status?.components.find(c => c.id === componentId) ?? null;
  const downloadUrl = (match?.url_template ?? '').trim();
  const expectedSha256 = (match?.sha256 ?? '').trim().toLowerCase();
  return {
    componentId,
    downloadUrl,
    expectedSha256,
    bytes: match?.bytes ?? 0,
    label: match?.label ?? componentId,
    installed: Boolean(match?.installed),
    readyForAutoDownload: Boolean(
      downloadUrl &&
      isSafeHttpDownloadUrl(downloadUrl) &&
      expectedSha256 &&
      isValidSha256Hex(expectedSha256),
    ),
  };
}

export function shouldShowSlimOnboardingBanner(
  status: RuntimeDistributionStatus | null | undefined,
  dismissed: boolean,
): boolean {
  return Boolean(!dismissed && status?.needs_hydration === true);
}

export interface MissingRuntimeSummary {
  missingCount: number;
  totalMissingBytes: number;
  sizeLabel: string;
  primaryMissing: RuntimeComponentStatus | null;
  missingComponents: RuntimeComponentStatus[];
}

export function summarizeMissingRuntimeComponents(
  status: RuntimeDistributionStatus | null | undefined,
): MissingRuntimeSummary {
  const missingComponents = (status?.components ?? []).filter(c => !c.installed);
  const totalMissingBytes = missingComponents.reduce(
    (sum, c) => sum + (Number.isFinite(c.bytes) && c.bytes > 0 ? c.bytes : 0),
    0,
  );
  const primaryMissing =
    missingComponents.find(c => c.id === 'local-runtime') ??
    missingComponents[0] ??
    null;
  return {
    missingCount: missingComponents.length,
    totalMissingBytes,
    sizeLabel: totalMissingBytes > 0 ? formatByteSize(totalMissingBytes) : '待检测',
    primaryMissing,
    missingComponents,
  };
}

export function isHydrationCancelledError(err: unknown): boolean {
  const code = String((err as { code?: string } | null)?.code ?? '').toLowerCase();
  const msg = String((err as { message?: string } | null)?.message ?? err ?? '').toLowerCase();
  return code.includes('cancel') || msg.includes('cancel') || msg.includes('已取消');
}
