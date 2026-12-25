import { CheckCircle2, HardDriveDownload, Package, ShieldCheck } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  getRuntimeDistributionStatus,
  hydrateRuntimeComponent,
  type RuntimeComponentId,
  type RuntimeDistributionStatus,
} from '../../bridge';
import { UiSelect } from '../../components/ui/Select';
import { subscribeStateChange } from '../../lib/useEventSync';
import { AppUpdaterCard } from './AppUpdaterCard';
import { formatByteSize, isLocalWindowsAbsPath, isValidSha256Hex, shortHash } from './backupHelpers';
import { RuntimeOnlineHydrationForm } from './RuntimeOnlineHydrationForm';

export function RuntimeDistributionCard({
  connected,
  refreshRevision = 0,
}: {
  connected: boolean;
  refreshRevision?: number;
}) {
  const [status, setStatus] = useState<RuntimeDistributionStatus | null>(null);
  const [loading, setLoading] = useState(false);
  const [compId, setCompId] = useState<RuntimeComponentId>('local-runtime');
  const [archivePath, setArchivePath] = useState('');
  const [expectedSha, setExpectedSha] = useState('');
  const [hydrating, setHydrating] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const lockRef = useRef(false);

  const load = useCallback(async () => {
    if (!connected) return;
    setLoading(true);
    try {
      const res = await getRuntimeDistributionStatus();
      if (alive.current) setStatus(res);
    } catch {
      // non-fatal
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) {
      setStatus(null);
      return () => { alive.current = false; };
    }
    void load();
    const unsub = subscribeStateChange(['data'], () => void load());
    return () => { alive.current = false; unsub(); };
  }, [connected, refreshRevision, load]);

  function onSelectComponent(nextId: RuntimeComponentId) {
    setCompId(nextId);
    const match = status?.components.find(c => c.id === nextId);
    if (match?.sha256 && !expectedSha.trim()) {
      setExpectedSha(match.sha256);
    }
    setError('');
  }

  async function handleHydrate() {
    if (!connected || hydrating || lockRef.current) return;
    if (!isLocalWindowsAbsPath(archivePath)) {
      setError('请输入有效的组件归档本机绝对路径（.zip）。');
      return;
    }
    if (!isValidSha256Hex(expectedSha)) {
      setError('请输入 64 位十六进制 SHA-256 校验值。');
      return;
    }
    lockRef.current = true;
    setHydrating(true);
    setError('');
    try {
      const updated = await hydrateRuntimeComponent({
        component_id: compId,
        archive_path: archivePath.trim(),
        expected_sha256: expectedSha.trim().toLowerCase(),
      });
      toast.success(`${updated.label} 校验并导入成功`);
      setArchivePath('');
      await load();
    } catch (e) {
      setError((e as Error).message || '导入校验运行组件失败。');
    } finally {
      lockRef.current = false;
      setHydrating(false);
    }
  }

  const isSlim = status?.distribution_mode === 'slim';

  return (
    <section className="data-settings rdist-section" aria-labelledby="rdist-title">
      <div className="settings-card-head">
        <div>
          <h2 id="rdist-title" className="bkp-section-heading">
            <Package size={15} aria-hidden="true" />
            运行组件与更新状态
          </h2>
          <p>查看本机离线组件校验状态、分发模式及签名更新渠道配置。</p>
        </div>
        {status && (
          <div className="rdist-pills">
            <span className="settings-pill">织记 v{status.app_version}</span>
            <span className="settings-pill" data-tone={isSlim ? 'warning' : 'positive'}>
              {isSlim ? '轻量按需包' : '完整离线包'}
            </span>
            <span className="settings-pill" data-tone={status.updater_configured ? 'positive' : undefined}>
              <ShieldCheck size={12} aria-hidden="true" />
              {status.updater_configured
                ? `签名校验更新已就绪 · ${status.update_channel}`
                : `官方更新渠道 · ${status.update_channel}`}
            </span>
          </div>
        )}
      </div>
      {status ? (
        <div className="bkp-card rdist-card">
          <ul className="rdist-comp-list" aria-label="本机运行组件列表">
            {status.components.map(comp => {
              const pillTone = comp.installed && comp.verified ? 'positive' : comp.installed ? 'warning' : undefined;
              const pillText = comp.installed && comp.verified
                ? '已安装 · 已校验'
                : comp.installed
                  ? '已安装 · 待校验'
                  : '未安装';
              return (
                <li key={comp.id} className="rdist-comp-row">
                  <div className="rdist-comp-main">
                    <div className="rdist-comp-top">
                      <strong>{comp.label}</strong>
                      <code className="rdist-comp-id">{comp.id}</code>
                      {comp.version && <span className="rdist-comp-ver">v{comp.version}</span>}
                    </div>
                    <small>{comp.detail}</small>
                    <div className="rdist-comp-meta">
                      <span>体积：{formatByteSize(comp.bytes)}</span>
                      <span>SHA-256：{shortHash(comp.sha256)}</span>
                    </div>
                  </div>
                  <span className="settings-pill" data-tone={pillTone}>
                    {comp.installed && comp.verified && <CheckCircle2 size={12} aria-hidden="true" />}
                    {pillText}
                  </span>
                </li>
              );
            })}
          </ul>
          <p className="bkp-path-echo" title={status.runtimes_dir}>组件目录：{status.runtimes_dir}</p>
        </div>
      ) : (
        <p className="bkp-muted-line">{loading ? '正在检测本机运行组件状态…' : '连接工作服务后显示组件与更新信息。'}</p>
      )}

      <div className="bkp-stack">
        <RuntimeOnlineHydrationForm connected={connected} status={status} onHydrated={load} />

        <details className="settings-disclosure bkp-remote-disclosure">
          <summary>
            <span className="bkp-summary-left">
              <HardDriveDownload size={14} aria-hidden="true" />
              离线导入 / 校验本地组件包（.zip 备用方案）
            </span>
          </summary>
          <div className="bkp-remote-body">
            <div className="bkp-two-col">
              <label className="bkp-field">
                <span>目标组件</span>
                <UiSelect
                  ariaLabel="目标运行组件"
                  value={compId}
                  disabled={!connected || hydrating}
                  onValueChange={v => onSelectComponent(v as RuntimeComponentId)}
                  options={[
                    { value: 'local-runtime', label: '离线语音与文字识别组件 (local-runtime)' },
                    { value: 'pi-runtime', label: '内置助手运行环境 (pi-runtime)' },
                  ]}
                />
              </label>
              <label className="bkp-field">
                <span>组件归档路径（.zip）</span>
                <input
                  type="text"
                  aria-label="组件归档路径"
                  placeholder="例如 D:\Downloads\local-runtime.zip"
                  disabled={!connected || hydrating}
                  value={archivePath}
                  onChange={e => { setArchivePath(e.target.value); setError(''); }}
                />
              </label>
            </div>
            <label className="bkp-field">
              <span>预期 SHA-256 校验值（64 位十六进制）</span>
              <div className="bkp-input-row">
                <input
                  type="text"
                  aria-label="预期 SHA-256 校验值"
                  placeholder="输入 64 位 SHA-256 摘要"
                  spellCheck={false}
                  disabled={!connected || hydrating}
                  value={expectedSha}
                  onChange={e => { setExpectedSha(e.target.value); setError(''); }}
                />
                <button
                  type="button"
                  className="btn-primary bkp-action-btn"
                  disabled={!connected || hydrating || !archivePath.trim() || !isValidSha256Hex(expectedSha)}
                  onClick={() => void handleHydrate()}
                >
                  {hydrating ? '校验导入中…' : '校验并导入组件'}
                </button>
              </div>
            </label>
            {error && <p className="bkp-inline-err" role="alert">{error}</p>}
          </div>
        </details>

        <AppUpdaterCard
          connected={connected}
          appVersion={status?.app_version}
          updaterConfigured={status?.updater_configured}
          updateChannel={status?.update_channel}
        />
      </div>
    </section>
  );
}
