import { useEffect, useRef, useState } from 'react';
import { Copy, ExternalLink, LogIn, LogOut, ShieldCheck, X } from 'lucide-react';
import { toast } from 'sonner';
import { request, type PiOauthStatus, type PiProviderOAuthMeta, type ProviderCredentialStatus } from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import {
  canonicalProviderId,
  GOOGLE_AI_ULTRA_DOCS_URL,
  GOOGLE_CLOUD_CREDENTIALS_URL,
} from './piContracts';

export async function openSafeExternalUrl(url: string) {
  if (!url.startsWith('https://')) {
    toast.error('仅支持打开安全的 HTTPS 链接');
    return;
  }
  try {
    await request({ kind: 'open_external_url', url });
  } catch (e) {
    toast.error((e as Error).message || '无法打开外部链接');
  }
}

function localizeOAuthError(raw?: string | null, fallback = 'OAuth 登录失败，请重试。'): string {
  const s = (raw || '').trim();
  if (!s) return fallback;
  if (/client_credentials_required|Google AI Ultra requires|app-registered/i.test(s)) {
    return 'Google AI Ultra 需要用户自备且经 Google 批准的 Desktop OAuth Client ID 与 Client Secret（或设置环境变量 PI_GOOGLE_AI_ULTRA_CLIENT）。';
  }
  return s;
}

function formatExpiry(ms?: number | null): string {
  if (!ms || ms <= 0) return '';
  const diff = ms - Date.now();
  if (diff <= 0) return '已过期（使用时将尝试自动刷新）';
  const mins = Math.round(diff / 60000);
  if (mins < 60) return `约 ${mins} 分钟后到期`;
  const hrs = Math.round(mins / 60);
  if (hrs < 48) return `约 ${hrs} 小时后到期`;
  return `${new Date(ms).toLocaleDateString('zh-CN')} 到期`;
}

export function PiOAuthCard({
  providerId,
  meta,
  credStatus,
  clientId,
  clientSecret,
  clearClientSecret,
  envClientConfigured,
  proxyMode,
  proxyUrl,
  disabled,
  runtimeReady,
  onClientIdChange,
  onClientSecretChange,
  onClearClientSecretChange,
  onRefreshSettings,
}: {
  providerId: string;
  meta?: PiProviderOAuthMeta | null;
  credStatus?: ProviderCredentialStatus | null;
  clientId: string;
  clientSecret: string;
  clearClientSecret: boolean;
  envClientConfigured: boolean;
  proxyMode?: string | null;
  proxyUrl?: string | null;
  disabled?: boolean;
  runtimeReady: boolean;
  onClientIdChange: (v: string) => void;
  onClientSecretChange: (v: string) => void;
  onClearClientSecretChange: (v: boolean) => void;
  onRefreshSettings: () => Promise<void>;
}) {
  const canonical = canonicalProviderId(providerId);
  const flowId = providerId === 'openai' ? 'openai-chatgpt' : (meta?.flowId || meta?.id || providerId);
  const isUltra = canonical === 'google-ai-ultra';
  const [status, setStatus] = useState<PiOauthStatus | null>(null);
  const [inputVal, setInputVal] = useState('');
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState('');
  const openedUrlRef = useRef<string | null>(null);
  const finishedSessionRef = useRef<string | null>(null);

  const isActive = !!(
    status &&
    status.provider === canonical &&
    (status.status === 'starting' ||
      status.status === 'awaiting_user' ||
      status.status === 'awaiting_input' ||
      status.status === 'exchanging')
  );
  const isSameProvider = !status || !status.provider || status.provider === canonical;
  const visibleStatus = isSameProvider ? status : null;

  useEffect(() => {
    let alive = true;
    const poll = async () => {
      try {
        const v = await request({ kind: 'get_pi_oauth_status' });
        if (!alive || v.kind !== 'pi_oauth_status') return;
        setStatus(v.status);
        if (
          v.status.status === 'succeeded' &&
          v.status.session_id &&
          finishedSessionRef.current !== v.status.session_id
        ) {
          finishedSessionRef.current = v.status.session_id;
          toast.success('OAuth 登录已完成并加密保存');
          await onRefreshSettings();
        }
        if (
          v.status.auth_url &&
          v.status.provider === canonical &&
          v.status.auth_url.startsWith('https://') &&
          openedUrlRef.current !== v.status.auth_url
        ) {
          openedUrlRef.current = v.status.auth_url;
          void openSafeExternalUrl(v.status.auth_url);
        }
      } catch {
        // ignore transient poll errors
      }
    };
    void poll();
    if (!isActive) return () => { alive = false; };
    const timer = window.setInterval(() => void poll(), 450);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [isActive, canonical, onRefreshSettings]);

  async function startLogin() {
    setBusy(true);
    setErr('');
    openedUrlRef.current = null;
    try {
      const v = await request({
        kind: 'start_pi_oauth_login',
        provider: flowId,
        options: {
          client_id: isUltra && clientId.trim() ? clientId.trim() : undefined,
          client_secret: isUltra && clientSecret.trim() ? clientSecret.trim() : undefined,
          proxy_mode: proxyMode || undefined,
          proxy_url: proxyMode === 'custom' && proxyUrl?.trim() ? proxyUrl.trim() : undefined,
        },
      });
      if (v.kind === 'pi_oauth_status') setStatus(v.status);
    } catch (e) {
      setErr(localizeOAuthError((e as Error).message));
    } finally {
      setBusy(false);
    }
  }

  async function cancelLogin() {
    setBusy(true);
    try {
      const v = await request({ kind: 'cancel_pi_oauth_login', session_id: visibleStatus?.session_id });
      if (v.kind === 'pi_oauth_status') setStatus(v.status);
    } catch (e) {
      setErr(localizeOAuthError((e as Error).message));
    } finally {
      setBusy(false);
    }
  }

  async function submitInput(val: string) {
    if (!visibleStatus?.session_id) return;
    setBusy(true);
    setErr('');
    try {
      const v = await request({
        kind: 'submit_pi_oauth_input',
        session_id: visibleStatus.session_id,
        value: val,
      });
      if (v.kind === 'pi_oauth_status') setStatus(v.status);
      setInputVal('');
    } catch (e) {
      setErr(localizeOAuthError((e as Error).message));
    } finally {
      setBusy(false);
    }
  }

  async function logout() {
    setBusy(true);
    setErr('');
    try {
      await request({ kind: 'logout_pi_provider', provider: canonical });
      toast('已退出该提供方的 OAuth 登录');
      await onRefreshSettings();
    } catch (e) {
      setErr(localizeOAuthError((e as Error).message));
    } finally {
      setBusy(false);
    }
  }

  const copyText = async (text: string, label: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast(`已复制${label}`);
    } catch {
      toast.error('复制失败');
    }
  };

  const connected = !!credStatus?.has_oauth_credentials;
  const expiryText = formatExpiry(credStatus?.oauth_expires_at);

  return (
    <div className="llm-oauth-card">
      <div className="llm-oauth-head">
        <div className="llm-oauth-title">
          <strong>{meta?.name || `${providerId} OAuth 登录`}</strong>
          <div className="llm-oauth-badges">
            {connected && (
              <span className="settings-pill" data-tone="positive">
                <ShieldCheck size={12} aria-hidden="true" />
                已连接{credStatus?.oauth_account_label ? ` · ${credStatus.oauth_account_label}` : ''}
              </span>
            )}
            {isUltra && envClientConfigured && (
              <span className="settings-pill" data-tone="positive">PI_GOOGLE_AI_ULTRA_CLIENT 已配置</span>
            )}
          </div>
          {connected && expiryText && <small>{expiryText}</small>}
        </div>
        <div className="llm-oauth-actions">
          {!isActive ? (
            <button
              type="button"
              className="btn-primary"
              disabled={disabled || busy || !runtimeReady}
              onClick={() => void startLogin()}
            >
              <LogIn size={14} aria-hidden="true" />
              {connected ? '重新登录' : '一键登录'}
            </button>
          ) : (
            <button
              type="button"
              className="btn-ghost"
              disabled={busy}
              onClick={() => void cancelLogin()}
            >
              <X size={14} aria-hidden="true" />
              取消
            </button>
          )}
          {connected && !isActive && (
            <button
              type="button"
              className="btn-secondary"
              disabled={disabled || busy}
              onClick={() => void logout()}
            >
              <LogOut size={14} aria-hidden="true" />
              退出登录
            </button>
          )}
        </div>
      </div>

      {isUltra && (
        <div className="llm-ultra-client">
          <div className="llm-sub-grid">
            <label>
              <span>Desktop OAuth Client ID</span>
              <input
                aria-label="Desktop OAuth Client ID"
                value={clientId}
                disabled={disabled || isActive}
                placeholder="xxx.apps.googleusercontent.com"
                spellCheck={false}
                autoComplete="off"
                onChange={e => onClientIdChange(e.target.value)}
              />
            </label>
            <label>
              <span>
                Client Secret
                {credStatus?.has_client_secret && !clearClientSecret && (
                  <span className="llm-badge" data-kind="saved">已保存</span>
                )}
              </span>
              <div className="llm-secret-inline">
                <input
                  type="password"
                  aria-label="Client Secret"
                  value={clientSecret}
                  disabled={disabled || isActive || clearClientSecret}
                  placeholder={credStatus?.has_client_secret ? '留空保留已保存的 Secret' : '输入已批准应用的 Client Secret'}
                  spellCheck={false}
                  autoComplete="new-password"
                  onChange={e => onClientSecretChange(e.target.value)}
                />
                {credStatus?.has_client_secret && (
                  <button
                    type="button"
                    className="btn-ghost"
                    disabled={disabled || isActive}
                    onClick={() => {
                      const next = !clearClientSecret;
                      onClearClientSecretChange(next);
                      if (next) onClientSecretChange('');
                    }}
                  >
                    {clearClientSecret ? '撤回清除' : '清除'}
                  </button>
                )}
              </div>
            </label>
          </div>
          <p className="llm-ultra-links">
            需要用户自备且经 Google 批准的桌面端 OAuth 凭据（或设置环境变量 <code>PI_GOOGLE_AI_ULTRA_CLIENT</code>）：
            <button type="button" className="llm-link-btn" onClick={() => void openSafeExternalUrl(GOOGLE_CLOUD_CREDENTIALS_URL)}>
              Google Cloud Credentials <ExternalLink size={11} aria-hidden="true" />
            </button>
            <button type="button" className="llm-link-btn" onClick={() => void openSafeExternalUrl(GOOGLE_AI_ULTRA_DOCS_URL)}>
              官方配置文档 <ExternalLink size={11} aria-hidden="true" />
            </button>
          </p>
        </div>
      )}

      {visibleStatus && visibleStatus.status !== 'idle' && (
        <div className="llm-oauth-flow" role="status">
          {isActive && (
            <p className="llm-oauth-progress">
              {visibleStatus.progress_message ||
                (visibleStatus.status === 'starting'
                  ? '正在启动授权流程…'
                  : visibleStatus.status === 'exchanging'
                  ? '正在交换并加密保存凭据…'
                  : visibleStatus.status === 'awaiting_input'
                  ? '请按下方提示完成输入。'
                  : '请在浏览器中完成授权登录…')}
            </p>
          )}
          {visibleStatus.auth_url && isActive && (
            <div className="llm-oauth-box">
              <div className="llm-oauth-box-row">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => void openSafeExternalUrl(visibleStatus.auth_url!)}
                >
                  <ExternalLink size={13} aria-hidden="true" />在浏览器中打开
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => void copyText(visibleStatus.auth_url!, '授权链接')}
                >
                  <Copy size={13} aria-hidden="true" />复制链接
                </button>
              </div>
              {visibleStatus.auth_instructions && (
                <p className="llm-oauth-note">{visibleStatus.auth_instructions}</p>
              )}
            </div>
          )}
          {visibleStatus.device_code && isActive && (
            <div className="llm-oauth-box">
              <div className="llm-oauth-box-row">
                <span>设备验证码：</span>
                <code className="llm-device-code">{visibleStatus.device_code.user_code}</code>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => void copyText(visibleStatus.device_code!.user_code, '设备码')}
                >
                  <Copy size={13} aria-hidden="true" />复制验证码
                </button>
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => void openSafeExternalUrl(visibleStatus.device_code!.verification_uri)}
                >
                  <ExternalLink size={13} aria-hidden="true" />打开验证页
                </button>
              </div>
            </div>
          )}
          {(visibleStatus.info_notices || []).map((notice, idx) => (
            <div key={idx} className="llm-oauth-notice">
              <span>{notice.message}</span>
              {(notice.links || []).map((link, lidx) => (
                <button
                  key={lidx}
                  type="button"
                  className="llm-link-btn"
                  onClick={() => void openSafeExternalUrl(link.url)}
                >
                  {link.label} <ExternalLink size={11} aria-hidden="true" />
                </button>
              ))}
            </div>
          ))}
          {visibleStatus.prompt && isActive && (
            <div className="llm-oauth-prompt">
              <p className="llm-oauth-note">{visibleStatus.prompt.message}</p>
              {visibleStatus.prompt.kind === 'select' && visibleStatus.prompt.options?.length ? (
                <div className="llm-oauth-options">
                  {visibleStatus.prompt.options.map(opt => (
                    <button
                      key={opt.id}
                      type="button"
                      className="btn-secondary"
                      disabled={busy}
                      onClick={() => void submitInput(opt.id)}
                    >
                      <strong>{opt.label}</strong>
                      {opt.description && <small>{opt.description}</small>}
                    </button>
                  ))}
                </div>
              ) : (
                <div className="llm-secret-inline">
                  <input
                    type={visibleStatus.prompt.kind === 'secret' ? 'password' : 'text'}
                    value={inputVal}
                    disabled={busy}
                    placeholder={visibleStatus.prompt.placeholder || '粘贴回调 URL 或授权码'}
                    spellCheck={false}
                    autoComplete="off"
                    onChange={e => setInputVal(e.target.value)}
                    onKeyDown={e => {
                      if (e.key === 'Enter' && inputVal.trim()) void submitInput(inputVal);
                    }}
                  />
                  <button
                    type="button"
                    className="btn-primary"
                    disabled={busy}
                    onClick={() => void submitInput(inputVal)}
                  >
                    提交
                  </button>
                </div>
              )}
            </div>
          )}
          {visibleStatus.status === 'client_credentials_required' && (
            <InlineAlert
              tone="warning"
              message={localizeOAuthError(
                visibleStatus.error,
                'Google AI Ultra 需要用户自备且经 Google 批准的 Desktop OAuth Client ID 与 Client Secret（或设置环境变量 PI_GOOGLE_AI_ULTRA_CLIENT）。',
              )}
            />
          )}
          {visibleStatus.status === 'failed' && (
            <InlineAlert message={localizeOAuthError(visibleStatus.error, 'OAuth 登录失败，请重试。')} />
          )}
          {visibleStatus.status === 'cancelled' && (
            <p className="llm-oauth-note">已取消本次登录。</p>
          )}
        </div>
      )}
      {err && <div style={{ marginTop: 8 }}><InlineAlert message={err} onDismiss={() => setErr('')} /></div>}
    </div>
  );
}
