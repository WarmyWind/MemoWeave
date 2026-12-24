import { useEffect, useMemo, useState } from 'react';
import { Check, Copy, RefreshCw, ShieldCheck, Smartphone } from 'lucide-react';
import { toast } from 'sonner';
import { request, type PhoneSyncSettings } from '../../bridge';
import { encodePairingUri, generateQrMatrix, generateQrPathD } from '../../lib/qrSvg';
import type { AppControlCardData, AppControlHost } from './appControlTypes';

type PhoneQrCard = Extract<AppControlCardData, { card: 'phone_qr' }>;

export function AppControlCardPhone({
  card,
  host,
  onUpdateCard,
}: {
  card: PhoneQrCard;
  host: AppControlHost;
  onUpdateCard?: (next: AppControlCardData) => void;
}) {
  const [pairingCode, setPairingCode] = useState(card.pairingCode);
  const [settings, setSettings] = useState<PhoneSyncSettings | null>(null);
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    let alive = true;
    async function poll() {
      try {
        const res = await request({ kind: 'get_phone_sync_settings' });
        if (alive && res.kind === 'phone_sync_settings') setSettings(res.settings);
      } catch {
        // ignore transient errors
      }
    }
    void poll();
    const timer = window.setInterval(() => void poll(), 2000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, []);

  const qrSvg = useMemo(() => {
    if (!pairingCode) return null;
    const uri = encodePairingUri(pairingCode);
    const matrix = generateQrMatrix(uri);
    if (!matrix) return null;
    const path = generateQrPathD(matrix, 4);
    const scale = Math.max(3, Math.ceil(240 / path.viewBoxSize));
    return { ...path, px: path.viewBoxSize * scale };
  }, [pairingCode]);

  async function copyCode() {
    try {
      await navigator.clipboard.writeText(pairingCode);
      setCopied(true);
      toast.success('配对码已复制到剪贴板');
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      toast.error('未能复制到剪贴板');
    }
  }

  async function regenerateCode() {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      const res = await request({ kind: 'create_phone_pair_code' });
      if (res.kind === 'phone_pair_code') {
        setPairingCode(res.pairing.code);
        onUpdateCard?.({
          ...card,
          pairingCode: res.pairing.code,
          expiresInSeconds: res.pairing.expires_in_seconds,
        });
        toast.success('已刷新配对二维码');
      }
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function approvePending(approved: boolean) {
    const req = settings?.pending_approval;
    if (!req || busy) return;
    setBusy(true);
    setError('');
    try {
      const res = await request({ kind: 'decide_phone_pairing', request: req.request, approved });
      if (res.kind === 'phone_sync_settings') setSettings(res.settings);
      await host.onRefreshStatus();
      toast.success(approved ? '已批准手机配对' : '已拒绝配对请求');
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function grant60Min() {
    const dev = settings?.devices[0];
    if (!dev || busy) return;
    setBusy(true);
    setError('');
    try {
      const mem = await request({ kind: 'get_memory_settings' });
      let policy = settings?.policy_revision ?? (mem.kind === 'memory_settings' ? mem.settings.policy_revision : 1);
      if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
        const on = await request({ kind: 'set_memory_settings', enabled: true, expected_policy: mem.settings.policy_revision });
        if (on.kind === 'memory_settings') policy = on.settings.policy_revision;
      }
      const res = await request({
        kind: 'grant_phone_capture',
        device: dev.device,
        expected_generation: dev.generation,
        expected_policy: policy,
        minutes: 60,
      });
      if (res.kind === 'phone_sync_settings') setSettings(res.settings);
      await host.onRefreshStatus();
      toast.success('已授权手机采集 60 分钟');
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  const listener = settings?.listener || card.listener;
  const devices = settings?.devices ?? [];
  const pending = settings?.pending_approval ?? card.pendingApproval;

  return (
    <section className="chat-interactive-card" data-domain="phone" aria-label={card.title}>
      <header className="cic-header">
        <div className="cic-title-wrap">
          <span className="cic-icon" data-tone="ok"><Smartphone size={15} strokeWidth={1.85} aria-hidden="true" /></span>
          <h3>{card.title}</h3>
        </div>
        <span className="cic-pill" data-tone="ok">监听中 · {listener}</span>
      </header>
      <div className="cic-phone-qr-body">
        {qrSvg && (
          <div className="cic-qr-frame" aria-label="手机配对二维码">
            <svg
              className="qr-code-svg"
              width={qrSvg.px}
              height={qrSvg.px}
              viewBox={`0 0 ${qrSvg.viewBoxSize} ${qrSvg.viewBoxSize}`}
              shapeRendering="crispEdges"
              role="img"
              aria-label="织记手机配对二维码"
            >
              <rect width={qrSvg.viewBoxSize} height={qrSvg.viewBoxSize} fill="#FFFFFF" />
              <path d={qrSvg.d} fill="#0F172A" />
            </svg>
          </div>
        )}
        <div className="cic-phone-qr-info">
          <p className="cic-desc">请在同一 Wi-Fi / 局域网下的手机端「织记 → 收音与连接」扫描左侧二维码或粘贴配对码完成配对。</p>
          <div className="cic-actions">
            <button type="button" className="btn-primary" onClick={() => void copyCode()}>
              {copied ? <Check size={13} strokeWidth={2} aria-hidden="true" /> : <Copy size={13} strokeWidth={1.8} aria-hidden="true" />}
              <span>{copied ? '已复制配对码' : '复制配对码'}</span>
            </button>
            <button type="button" className="btn-secondary" disabled={busy} onClick={() => void regenerateCode()}>
              <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true" />
              <span>刷新二维码</span>
            </button>
            <button type="button" className="btn-ghost" onClick={() => host.onSettings('phone')}>前往手机同步设置</button>
          </div>
          {pending && (
            <div className="cic-inline-notice" role="region" aria-label="待批准的配对请求">
              <p><strong>收到手机配对请求</strong> · 设备 {pending.device.slice(0, 8)}（指纹 {pending.public_key_sha256.slice(0, 16)}…）</p>
              <div className="cic-actions">
                <button type="button" className="btn-primary" disabled={busy} onClick={() => void approvePending(true)}>
                  <ShieldCheck size={13} strokeWidth={1.9} aria-hidden="true" />
                  <span>批准配对</span>
                </button>
                <button type="button" className="btn-secondary" disabled={busy} onClick={() => void approvePending(false)}>拒绝</button>
              </div>
            </div>
          )}
          {devices.length > 0 && (
            <div className="cic-rows">
              {devices.map(d => (
                <div key={d.device} className="cic-row">
                  <span className="cic-row-label">已配对手机 {d.device.slice(0, 8)}</span>
                  <span className="cic-row-val" data-tone={d.capture_until ? 'ok' : 'warn'}>
                    {d.capture_until ? '已授权采集' : '未授权采集'} · 已同步 {d.stored_sources} 条
                  </span>
                  {!d.capture_until && (
                    <button type="button" className="cic-row-link" disabled={busy} onClick={() => void grant60Min()}>授权 60 分钟</button>
                  )}
                </div>
              ))}
            </div>
          )}
          {error && <p className="cic-error" role="alert">{error}</p>}
        </div>
      </div>
    </section>
  );
}
