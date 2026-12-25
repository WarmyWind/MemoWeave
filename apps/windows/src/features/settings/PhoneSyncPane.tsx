import {useEffect, useMemo, useRef, useState} from 'react';
import {Check, Copy, Maximize2, ShieldCheck, X} from 'lucide-react';
import {toast} from 'sonner';
import {
  getPerceptionStatus,
  request,
  type PerceptionStatus,
  type PhonePairCode,
  type PhoneSyncAction,
  type PhoneSyncDevice,
  type PhoneSyncSettings,
} from '../../bridge';
import {InlineAlert} from '../../components/ui/InlineAlert';
import {encodePairingUri, generateQrMatrix, generateQrPathD} from '../../lib/qrSvg';
import {subscribeStateChange} from '../../lib/useEventSync';

const controlLabel: Record<string, string> = {
  active: '收音中',
  paused: '已暂停',
  snoozed: '今日已暂停',
  sleeping_schedule: '非感知休眠中',
  stopped: '手机待机',
  unavailable: '输入不可用',
  unknown: '状态待确认',
};

function fingerprint(value: string) {
  return value.match(/.{1,8}/g)?.join(' ') ?? value;
}

/**
 * Formats a 6-digit short sync code as two 3-digit tabular groups (e.g. "482 916").
 */
export function formatShortSyncCode(raw?: string | null): string {
  const digits = (raw ?? '').replace(/\D+/g, '');
  if (digits.length === 6) return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  return (raw ?? '').trim();
}

function formatRemainingTime(seconds: number): string {
  const clamped = Math.max(0, Math.floor(seconds));
  const mins = Math.floor(clamped / 60);
  const secs = clamped % 60;
  return `${mins}:${String(secs).padStart(2, '0')}`;
}

export function PhonePairCodeCard({
  pairing,
  remainingSeconds,
  copiedShort,
  copiedRaw,
  onCopyShortCode,
  onCopyRawCode,
  onOpenZoom,
}: {
  pairing: PhonePairCode;
  remainingSeconds?: number;
  copiedShort?: boolean;
  copiedRaw?: boolean;
  onCopyShortCode: () => void;
  onCopyRawCode: () => void;
  onOpenZoom?: () => void;
}) {
  const qrSvg = useMemo(() => {
    if (!pairing.code) return null;
    const uri = encodePairingUri(pairing.code);
    const matrix = generateQrMatrix(uri);
    if (!matrix) return null;
    const path = generateQrPathD(matrix, 4);
    const inlineScale = Math.max(3, Math.ceil(252 / path.viewBoxSize));
    return {
      ...path,
      inlinePx: path.viewBoxSize * inlineScale,
    };
  }, [pairing.code]);

  const formattedShort = formatShortSyncCode(pairing.short_code);
  const ttlSeconds = remainingSeconds ?? pairing.expires_in_seconds;

  return (
    <div className="capture-status-card phone-pair-card" data-testid="phone-pair-card">
      <div className="phone-pair-layout">
        {qrSvg && (
          <div className="phone-pair-qr" aria-label="手机配对二维码">
            <button
              type="button"
              className="phone-pair-qr-frame phone-pair-qr-trigger"
              onClick={onOpenZoom}
              title="点击放大二维码以便手机远距离扫码"
              aria-label="放大手机配对二维码"
            >
              <svg
                className="qr-code-svg"
                width={qrSvg.inlinePx}
                height={qrSvg.inlinePx}
                style={{width: qrSvg.inlinePx, height: qrSvg.inlinePx}}
                viewBox={`0 0 ${qrSvg.viewBoxSize} ${qrSvg.viewBoxSize}`}
                shapeRendering="crispEdges"
                role="img"
                aria-label="手机版织记扫码一键连接"
              >
                <rect width={qrSvg.viewBoxSize} height={qrSvg.viewBoxSize} fill="#FFFFFF" />
                <path d={qrSvg.d} fill="#000000" />
              </svg>
            </button>
            <div className="phone-pair-qr-caption">
              <small>手机版织记扫码一键连接</small>
              {onOpenZoom && (
                <button type="button" className="btn-ghost phone-pair-zoom-btn" onClick={onOpenZoom}>
                  <Maximize2 size={12} strokeWidth={1.8} aria-hidden="true" />
                  <span>放大二维码</span>
                </button>
              )}
            </div>
          </div>
        )}

        <div className="phone-pair-text-col">
          <div className="phone-pair-code-head">
            <div>
              <strong>6 位快捷同步码</strong>
              <small>
                剩余有效 {formatRemainingTime(ttlSeconds)} · 仅限当前局域网一次性配对
              </small>
            </div>
            <button
              type="button"
              className="btn-primary"
              data-testid="copy-short-sync-code-btn"
              disabled={!formattedShort}
              onClick={onCopyShortCode}
            >
              {copiedShort ? (
                <Check size={13} strokeWidth={2} aria-hidden="true" />
              ) : (
                <Copy size={13} strokeWidth={1.8} aria-hidden="true" />
              )}
              <span>{copiedShort ? '已复制 6 位同步码' : '复制 6 位同步码'}</span>
            </button>
          </div>

          {formattedShort && (
            <div className="phone-short-code-box" data-testid="phone-short-code-display" aria-label={`6 位同步码 ${formattedShort}`}>
              <span className="phone-short-code-digits">{formattedShort}</span>
              <span className="settings-pill" data-tone="positive">需在电脑端确认安全校验码</span>
            </div>
          )}

          <p className="capture-status-meta phone-pair-oneshot-caption">
            手机版织记扫码可一步自动完成配对并持久同步；输入 6 位同步码后需在电脑端确认配对请求并核对安全校验码。
          </p>

          <details className="settings-disclosure phone-pair-raw">
            <summary>高级：查看完整配对凭证</summary>
            <div className="phone-pair-raw-body">
              <div className="phone-pair-raw-actions">
                <span className="muted">适用于无法扫码或跨网段手动粘贴完整配对码</span>
                <button type="button" className="btn-secondary" onClick={onCopyRawCode}>
                  {copiedRaw ? <Check size={12} strokeWidth={2} aria-hidden="true" /> : <Copy size={12} strokeWidth={1.8} aria-hidden="true" />}
                  <span>{copiedRaw ? '已复制完整凭证' : '复制完整凭证'}</span>
                </button>
              </div>
              <label className="phone-pair-code" style={{margin: '8px 0 0'}}>
                <textarea readOnly rows={4} value={pairing.code} onFocus={event => event.target.select()} aria-label="完整配对凭证" />
              </label>
            </div>
          </details>
        </div>
      </div>
    </div>
  );
}

export function PhonePairedDeviceCard({
  device,
  perception,
  canGrantCapture,
  policyRevision,
  busy,
  onGrantPersistent,
  onPauseCapture,
  onRevokePairing,
}: {
  device: PhoneSyncDevice;
  perception?: PerceptionStatus | null;
  canGrantCapture: boolean;
  policyRevision: number | null;
  busy: boolean;
  onGrantPersistent: () => void;
  onPauseCapture: () => void;
  onRevokePairing: () => void;
}) {
  const observed = device.latest_control?.observed;
  const pAudio = perception?.audio_state;
  const isPersistent = Boolean(device.persistent_sync);
  const hasActiveCapture = isPersistent || Boolean(device.capture_until);
  const policySuspended =
    (observed === 'active' || hasActiveCapture) &&
    (pAudio === 'snoozed' || pAudio === 'sleeping_schedule');

  const statusBadgeText =
    pAudio === 'snoozed' && policySuspended
      ? '手机今日已暂停'
      : pAudio === 'sleeping_schedule' && policySuspended
        ? '手机非感知休眠中'
        : observed === 'active'
          ? '收音中'
          : isPersistent
            ? '持久同步已启用'
            : device.capture_until
              ? '临时授权中（建议升级持久同步）'
              : observed
                ? (controlLabel[observed] ?? '状态待确认')
                : '已暂停采集';

  const badgeTone = policySuspended
    ? 'warning'
    : observed === 'active' || isPersistent
      ? 'positive'
      : device.capture_until
        ? 'warning'
        : undefined;

  return (
    <div className="capture-status-card phone-device" data-testid="phone-device-card" data-persistent={isPersistent ? 'true' : 'false'}>
      <div className="capture-status-head">
        <div className="capture-status-title">
          <strong>手机 {device.device.slice(0, 8)}</strong>
          <span className="settings-pill" data-tone={badgeTone}>
            {statusBadgeText}
          </span>
          {isPersistent && statusBadgeText !== '持久同步已启用' && (
            <span className="settings-pill" data-tone="positive">
              <ShieldCheck size={11} strokeWidth={2} aria-hidden="true" />
              <span>持久同步已启用</span>
            </span>
          )}
        </div>
        <div className="capture-status-actions">
          {!isPersistent && (
            <button
              type="button"
              className="btn-primary"
              data-testid="upgrade-persistent-sync-btn"
              disabled={busy || !canGrantCapture || policyRevision === null}
              onClick={onGrantPersistent}
            >
              {device.capture_until ? '升级为持久同步' : '开启持久同步'}
            </button>
          )}
          {hasActiveCapture && (
            <button
              type="button"
              className="btn-secondary"
              disabled={busy}
              onClick={onPauseCapture}
            >
              暂停采集
            </button>
          )}
          <button
            type="button"
            className="btn-ghost"
            disabled={busy}
            onClick={onRevokePairing}
          >
            取消配对
          </button>
        </div>
      </div>

      {isPersistent ? (
        <p className="capture-status-meta phone-persistent-hint">
          离线照常感知收音，恢复局域网自动同步，无需每 60 分钟反复授权。
        </p>
      ) : device.capture_until ? (
        <p className="capture-status-meta">
          当前为旧版限时授权（至 {new Date(device.capture_until.utc).toLocaleString()}），点击「升级为持久同步」后即可免反复授权。
        </p>
      ) : (
        <p className="capture-status-meta">
          已暂停采集授权；点击「开启持久同步」后，手机将自动持续收音并在局域网恢复时同步。
        </p>
      )}

      <p className="capture-status-meta">
        指纹：<code>{fingerprint(device.public_key_sha256)}</code>
      </p>
      <p className="capture-status-meta">
        累计收到保存回执 {device.stored_sources} 份，整理回执 {device.processed_sources} 份
        {device.confirmed_purge_batches > 0 ? ` · 已确认 ${device.confirmed_purge_batches} 批清理` : ''}。
      </p>
      {device.latest_control ? (
        <p className="capture-status-meta">
          最近同步控制版本 v{device.latest_control.version} · {new Date(device.latest_control.received_at.utc).toLocaleString()}
          {!device.latest_control.matches_current && ' · 等待手机下次同步确认'}
        </p>
      ) : (
        <p className="capture-status-meta">等待手机连接并同步回执。</p>
      )}
    </div>
  );
}

export function PhonePairedSuccessBanner({label}: {label: string}) {
  return (
    <div className="phone-paired-banner" data-testid="phone-paired-success-banner" role="status">
      <div className="phone-paired-banner-main">
        <span className="settings-pill" data-tone="positive">
          <Check size={12} strokeWidth={2.2} aria-hidden="true" />
          <span>已配对成功</span>
        </span>
        <span>{label} 已自动开启持久同步，一次性同步码已自动收起。</span>
      </div>
    </div>
  );
}

export function detectNewlyPairedDevice(
  baselineKeys: ReadonlySet<string> | null,
  devices: readonly PhoneSyncDevice[],
): PhoneSyncDevice | null {
  if (!baselineKeys) return null;
  for (const d of devices) {
    if (!baselineKeys.has(`${d.device}:${d.generation}`)) {
      return d;
    }
  }
  return null;
}

export function PhoneSyncPane({connected, onChanged}: {connected: boolean; onChanged?: () => Promise<void> | void}) {
  const [settings, setSettings] = useState<PhoneSyncSettings | null>(null);
  const [perception, setPerception] = useState<PerceptionStatus | null>(null);
  const [code, setCode] = useState<PhonePairCode | null>(null);
  const [justPairedLabel, setJustPairedLabel] = useState<string | null>(null);
  const [remainingSeconds, setRemainingSeconds] = useState(0);
  const [address, setAddress] = useState('');
  const [addressTouched, setAddressTouched] = useState(false);
  const [qrZoomOpen, setQrZoomOpen] = useState(false);
  const [copiedShort, setCopiedShort] = useState(false);
  const [copiedRaw, setCopiedRaw] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState('');
  const revision = useRef(0);
  const pairingBaselineRef = useRef<Set<string> | null>(null);
  const codeActiveRef = useRef(false);
  const qrZoomPrevFocusRef = useRef<HTMLElement | null>(null);
  codeActiveRef.current = Boolean(code);

  useEffect(() => {
    setSettings(null);
    setCode(null);
    setBusy(false);
    setFailure('');
    if (!connected) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      const observed = revision.current;
      try {
        const view = await request({kind: 'get_phone_sync_settings'});
        if (disposed || observed !== revision.current) return;
        if (view.kind !== 'phone_sync_settings') throw Error('未能核对手机同步状态。');
        setSettings(view.settings);
        if (!view.settings.can_pair) {
          setCode(null);
          pairingBaselineRef.current = null;
        } else if (codeActiveRef.current) {
          const newlyPaired = detectNewlyPairedDevice(pairingBaselineRef.current, view.settings.devices);
          if (newlyPaired) {
            pairingBaselineRef.current = null;
            setCode(null);
            setQrZoomOpen(false);
            setJustPairedLabel(`手机 ${newlyPaired.device.slice(0, 8)}`);
            toast.success('手机配对成功，已自动开启持久同步');
            void onChanged?.();
          }
        }
        void getPerceptionStatus().then(st => { if (!disposed) setPerception(st); }).catch(() => {});
      } catch (cause) {
        if (!disposed && observed === revision.current) setFailure((cause as Error).message);
      } finally {
        if (!disposed) timer = setTimeout(() => void poll(), 1000);
      }
    }
    const unsub = subscribeStateChange(['control'], () => {
      clearTimeout(timer);
      void poll();
    });
    void poll();
    return () => {
      disposed = true;
      revision.current++;
      clearTimeout(timer);
      unsub();
    };
  }, [connected]);

  useEffect(() => {
    if (!addressTouched && !address && settings?.suggested_listener) {
      setAddress(settings.suggested_listener);
    }
  }, [settings?.suggested_listener, address, addressTouched]);

  useEffect(() => {
    if (!code) {
      setQrZoomOpen(false);
      setRemainingSeconds(0);
      return;
    }
    setCopiedShort(false);
    setCopiedRaw(false);
    const expiresAt = Date.now() + code.expires_in_seconds * 1000;
    setRemainingSeconds(code.expires_in_seconds);
    const tick = setInterval(() => {
      const left = Math.max(0, Math.ceil((expiresAt - Date.now()) / 1000));
      setRemainingSeconds(left);
      if (left <= 0) setCode(null);
    }, 1000);
    return () => clearInterval(tick);
  }, [code]);

  useEffect(() => {
    if (!qrZoomOpen) return;
    qrZoomPrevFocusRef.current = document.activeElement as HTMLElement | null;
    function onKey(event: KeyboardEvent) {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setQrZoomOpen(false);
        const prev = qrZoomPrevFocusRef.current;
        requestAnimationFrame(() => {
          if (prev && prev.isConnected) prev.focus({ preventScroll: true });
        });
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [qrZoomOpen]);

  const zoomQrSvg = useMemo(() => {
    if (!code?.code) return null;
    const uri = encodePairingUri(code.code);
    const matrix = generateQrMatrix(uri);
    if (!matrix) return null;
    const path = generateQrPathD(matrix, 4);
    const zoomScale = Math.max(4, Math.ceil(360 / path.viewBoxSize));
    return {
      ...path,
      zoomPx: path.viewBoxSize * zoomScale,
    };
  }, [code?.code]);

  async function copyShortCode() {
    const rawShort = (code?.short_code ?? '').replace(/\D+/g, '') || code?.short_code;
    if (!rawShort) return;
    try {
      await navigator.clipboard.writeText(rawShort);
      setCopiedShort(true);
      toast.success(`已复制 6 位同步码：${formatShortSyncCode(rawShort)}`);
      setTimeout(() => setCopiedShort(false), 2000);
    } catch {
      toast.error('未能写入剪贴板，请手动输入 6 位同步码');
    }
  }

  async function copyRawCode() {
    if (!code?.code) return;
    try {
      await navigator.clipboard.writeText(code.code);
      setCopiedRaw(true);
      toast.success('完整配对凭证已复制到剪贴板');
      setTimeout(() => setCopiedRaw(false), 2000);
    } catch {
      toast.error('未能写入剪贴板，请手动全选复制');
    }
  }

  async function change(action: PhoneSyncAction) {
    if (busy || !connected) return;
    const edit = ++revision.current;
    setBusy(true);
    setFailure('');
    setCode(null);
    if (action.kind === 'create_phone_pair_code') {
      setJustPairedLabel(null);
    }
    try {
      let view;
      try {
        view = await request(action);
      } catch (firstCause) {
        const errCode = (firstCause as {code?: string}).code ?? '';
        if (action.kind !== 'grant_phone_capture' || errCode !== 'phone_policy_changed') throw firstCause;
        const fresh = await request({kind: 'get_phone_sync_settings'});
        if (edit !== revision.current || fresh.kind !== 'phone_sync_settings' || fresh.settings.policy_revision === null) {
          throw firstCause;
        }
        setSettings(fresh.settings);
        view = await request({...action, expected_policy: fresh.settings.policy_revision});
      }
      if (edit !== revision.current) return;
      if (view.kind === 'phone_pair_code') {
        pairingBaselineRef.current = new Set((settings?.devices ?? []).map(d => `${d.device}:${d.generation}`));
        setCode(view.pairing);
      } else if (view.kind === 'phone_sync_settings') {
        setSettings(view.settings);
        if (action.kind === 'grant_phone_capture' && action.persistent) {
          toast.success('已启用持久同步，手机将自动持续收音并同步');
        } else if (action.kind === 'pause_phone_capture') {
          toast.success('已暂停该手机的采集同步');
        } else if (action.kind === 'revoke_phone_pairing') {
          toast.success('已取消手机配对');
        }
        if (action.kind !== 'create_phone_pair_code') {
          await onChanged?.();
        }
      } else {
        throw Error('未能核对手机操作回执。');
      }
    } catch (cause) {
      if (edit === revision.current) setFailure((cause as Error).message);
    } finally {
      if (edit === revision.current) {
        revision.current++;
        setBusy(false);
      }
    }
  }

  const pending = settings?.pending_approval;
  return (
    <section className="memory-settings phone-sync-settings" aria-labelledby="phone-sync-title">
      <div className="settings-card-head">
        <div>
          <h2 id="phone-sync-title">手机配对与同步</h2>
          <p>在同一局域网内扫码可一步自动配对；输入 6 位同步码后需在电脑端确认配对请求并核对安全校验码，配对后自动开启持久同步。</p>
        </div>
        {settings && (
          <span className="settings-pill" data-tone={settings.listener ? 'positive' : undefined}>
            {settings.listener ? '监听中' : '未开启'}
          </span>
        )}
      </div>

      {!connected && <p className="muted">本机工作服务连接后可管理手机。</p>}
      {connected && !settings && !failure && <p className="muted" role="status">正在读取设备状态…</p>}

      {settings && (
        <>
          <div className="settings-group-card">
            <div className="setting-row-block">
              <div>
                <strong>局域网监听</strong>
                <small>
                  {settings.listener
                    ? `正在监听 ${settings.listener}`
                    : settings.suggested_listener
                      ? `已自动检测本机局域网地址 ${settings.suggested_listener}`
                      : '输入本机局域网 IP 和端口以接收手机同步连接'}
                </small>
              </div>
              {settings.listener ? (
                <button type="button" className="btn-secondary" disabled={busy} onClick={() => void change({kind: 'stop_phone_sync'})}>
                  关闭监听
                </button>
              ) : (
                <form
                  className="settings-inline-input"
                  onSubmit={event => {
                    event.preventDefault();
                    if (address.trim()) void change({kind: 'start_phone_sync', address: address.trim()});
                  }}
                >
                  <input
                    aria-label="本机 IP 和端口"
                    value={address}
                    placeholder={settings.suggested_listener || '192.168.1.20:37277'}
                    onChange={event => {
                      setAddressTouched(true);
                      setAddress(event.target.value);
                    }}
                    maxLength={64}
                    required
                  />
                  <button type="submit" className="btn-primary" disabled={busy || !address.trim()}>
                    开启监听
                  </button>
                </form>
              )}
            </div>

            {settings.can_pair && (
              <div className="setting-row-block">
                <div>
                  <strong>{settings.devices.length > 0 ? '添加新手机设备' : '生成配对二维码与 6 位同步码'}</strong>
                  <small>扫码可一步自动配对并持久同步；输入 6 位同步码后需在电脑端确认配对请求并核对安全校验码。</small>
                </div>
                <button
                  type="button"
                  className="btn-secondary"
                  data-testid="phone-generate-code-btn"
                  disabled={busy}
                  onClick={() => void change({kind: 'create_phone_pair_code'})}
                >
                  {code ? '刷新同步码' : settings.devices.length > 0 ? '添加新设备' : '生成同步码'}
                </button>
              </div>
            )}
          </div>

          {justPairedLabel && !code && (
            <PhonePairedSuccessBanner label={justPairedLabel} />
          )}

          {code && settings.can_pair && (
            <PhonePairCodeCard
              pairing={code}
              remainingSeconds={remainingSeconds || code.expires_in_seconds}
              copiedShort={copiedShort}
              copiedRaw={copiedRaw}
              onCopyShortCode={() => void copyShortCode()}
              onCopyRawCode={() => void copyRawCode()}
              onOpenZoom={() => setQrZoomOpen(true)}
            />
          )}

          {pending && (
            <div className="capture-status-card phone-device">
              <div className="capture-status-head">
                <div className="capture-status-title">
                  <strong>收到手机配对请求</strong>
                  <span className="settings-pill" data-tone="warning">待确认</span>
                </div>
                <div className="capture-status-actions">
                  <button
                    type="button"
                    className="btn-primary"
                    disabled={busy}
                    onClick={() => void change({kind: 'decide_phone_pairing', request: pending.request, approved: true})}
                  >
                    批准配对
                  </button>
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={busy}
                    onClick={() => void change({kind: 'decide_phone_pairing', request: pending.request, approved: false})}
                  >
                    拒绝
                  </button>
                </div>
              </div>
              {pending.sas_code && (
                <p className="capture-status-meta" data-testid="phone-pending-sas-code">
                  安全校验码：<code>{pending.sas_code}</code>
                </p>
              )}
              <p className="capture-status-meta">
                核对手机上显示的指纹：<code>{fingerprint(pending.public_key_sha256)}</code>
              </p>
            </div>
          )}

          {settings.devices.length === 0 && (
            <div className="phone-empty-state" data-testid="phone-empty-state" role="status">
              <div className="phone-empty-head">
                <div>
                  <strong>还没有已配对手机</strong>
                  <p className="muted">
                    使用 Android 伴侣端扫码即可端到端加密直连同步，离线照常收音、回到局域网自动同步，无需经过云端中转。
                  </p>
                </div>
                {settings.can_pair && !code && (
                  <button
                    type="button"
                    className="btn-primary"
                    disabled={busy}
                    onClick={() => void change({kind: 'create_phone_pair_code'})}
                  >
                    立即生成配对二维码
                  </button>
                )}
              </div>
              <ol className="phone-empty-steps" aria-label="配对步骤">
                <li><span>1</span>{settings.listener ? '局域网监听已开启' : '开启上方局域网监听'}</li>
                <li><span>2</span>生成配对二维码或 6 位同步码</li>
                <li><span>3</span>手机扫码直连并自动启用持久同步</li>
              </ol>
            </div>
          )}

          {settings.devices.map(device => (
            <PhonePairedDeviceCard
              key={device.device}
              device={device}
              perception={perception}
              canGrantCapture={settings.can_grant_capture}
              policyRevision={settings.policy_revision}
              busy={busy}
              onGrantPersistent={() => {
                if (settings.policy_revision !== null) {
                  void change({
                    kind: 'grant_phone_capture',
                    device: device.device,
                    expected_generation: device.generation,
                    expected_policy: settings.policy_revision,
                    minutes: 0,
                    persistent: true,
                  });
                }
              }}
              onPauseCapture={() =>
                void change({
                  kind: 'pause_phone_capture',
                  device: device.device,
                  expected_generation: device.generation,
                })
              }
              onRevokePairing={() =>
                void change({
                  kind: 'revoke_phone_pairing',
                  device: device.device,
                  expected_generation: device.generation,
                })
              }
            />
          ))}

          {qrZoomOpen && zoomQrSvg && code && settings.can_pair && (
            <div
              className="phone-qr-lightbox-backdrop"
              role="presentation"
              onMouseDown={event => {
                if (event.target === event.currentTarget) setQrZoomOpen(false);
              }}
            >
              <div className="phone-qr-lightbox" role="dialog" aria-modal="true" aria-label="放大手机配对二维码">
                <div className="phone-qr-lightbox-head">
                  <div>
                    <strong>手机版织记扫码一键连接</strong>
                    <small>也可在手机版织记输入 6 位同步码 {formatShortSyncCode(code.short_code)}</small>
                  </div>
                  <button type="button" className="btn-ghost" aria-label="关闭放大二维码" onClick={() => setQrZoomOpen(false)}>
                    <X size={16} strokeWidth={1.8} aria-hidden="true" />
                  </button>
                </div>
                <div className="phone-qr-lightbox-frame">
                  <svg
                    className="qr-code-svg"
                    width={zoomQrSvg.zoomPx}
                    height={zoomQrSvg.zoomPx}
                    style={{width: zoomQrSvg.zoomPx, height: zoomQrSvg.zoomPx}}
                    viewBox={`0 0 ${zoomQrSvg.viewBoxSize} ${zoomQrSvg.viewBoxSize}`}
                    shapeRendering="crispEdges"
                    role="img"
                    aria-label="高清手机配对二维码"
                  >
                    <rect width={zoomQrSvg.viewBoxSize} height={zoomQrSvg.viewBoxSize} fill="#FFFFFF" />
                    <path d={zoomQrSvg.d} fill="#000000" />
                  </svg>
                </div>
                {code.short_code && (
                  <div className="phone-short-code-box is-compact">
                    <span className="phone-short-code-digits">{formatShortSyncCode(code.short_code)}</span>
                  </div>
                )}
                <p className="capture-status-meta" style={{textAlign: 'center', margin: 0}}>
                  剩余有效 {formatRemainingTime(remainingSeconds || code.expires_in_seconds)} · 按 Esc 或点击空白处关闭
                </p>
              </div>
            </div>
          )}
        </>
      )}

      {failure && (
        <div style={{marginTop: 10}}>
          <InlineAlert message={failure} onDismiss={() => setFailure('')} />
        </div>
      )}
    </section>
  );
}
