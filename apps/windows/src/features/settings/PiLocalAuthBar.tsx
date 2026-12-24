import { CheckCircle2, Download, RefreshCw } from 'lucide-react';
import type { PiLocalAuthInfo } from './piContracts';

export function PiLocalAuthBar({
  auth,
  detecting,
  importing,
  disabled,
  onDetect,
  onImportPiCli,
}: {
  auth: PiLocalAuthInfo | null;
  detecting: boolean;
  importing: boolean;
  disabled?: boolean;
  onDetect: () => void;
  onImportPiCli: () => void;
}) {
  const piCount = auth?.piCliAuth?.providers?.length || 0;
  return (
    <div className="llm-auth-bar" aria-label="本机认证检测">
      <div className="llm-auth-bar-items">
        <span className="llm-auth-bar-label">本机认证</span>
        {auth ? (
          <>
            <span
              className="settings-pill"
              data-tone={auth.gcloud.installed && (auth.gcloud.account || auth.gcloud.hasCredentialsDb) ? 'positive' : undefined}
              title={auth.gcloud.path || undefined}
            >
              {auth.gcloud.installed
                ? `gcloud: ${auth.gcloud.account || (auth.gcloud.hasCredentialsDb ? '已登录' : '未登录')}${auth.gcloud.project ? ` (${auth.gcloud.project})` : ''}`
                : 'gcloud: 未安装'}
            </span>
            <span className="settings-pill" data-tone={auth.adc.exists ? 'positive' : undefined}>
              ADC: {auth.adc.exists ? '已就绪' : '未配置'}
            </span>
            <span
              className="settings-pill"
              data-tone={auth.googleAiUltraClientConfigured ? 'positive' : undefined}
              title="环境变量 PI_GOOGLE_AI_ULTRA_CLIENT"
            >
              {auth.googleAiUltraClientConfigured && <CheckCircle2 size={12} aria-hidden="true" />}
              PI_GOOGLE_AI_ULTRA_CLIENT: {auth.googleAiUltraClientConfigured ? '已配置' : '未配置'}
            </span>
            <span className="settings-pill" data-tone={auth.piCliAuth.exists && piCount > 0 ? 'positive' : undefined}>
              ~/.pi: {auth.piCliAuth.exists ? (piCount > 0 ? `${piCount} 个凭据` : '无凭据') : '未发现'}
            </span>
          </>
        ) : (
          <span className="muted">{detecting ? '正在检测本机认证…' : '尚未检测'}</span>
        )}
      </div>
      <div className="llm-auth-bar-actions">
        {auth?.piCliAuth.exists && piCount > 0 && (
          <button
            type="button"
            className="btn-secondary"
            disabled={disabled || importing}
            onClick={onImportPiCli}
          >
            <Download size={13} aria-hidden="true" />
            {importing ? '导入中…' : '导入 ~/.pi 认证'}
          </button>
        )}
        <button
          type="button"
          className="btn-ghost"
          disabled={disabled || detecting}
          onClick={onDetect}
          aria-label="检测本机认证"
        >
          <RefreshCw size={13} className={detecting ? 'llm-spin' : undefined} aria-hidden="true" />
          检测
        </button>
      </div>
    </div>
  );
}
