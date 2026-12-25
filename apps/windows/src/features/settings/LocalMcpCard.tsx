import { useCallback, useEffect, useRef, useState } from 'react';
import { Check, Copy, Plug, ShieldCheck } from 'lucide-react';
import { toast } from 'sonner';
import {
  getLocalMcpStatus,
  setLocalMcpEnabled,
  type LocalMcpStatus,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { UiSwitch } from '../../components/ui/Switch';
import { subscribeStateChange } from '../../lib/useEventSync';
import './local-mcp-card.css';

export function formatLocalMcpBindAddress(bindUrl?: string): string {
  if (!bindUrl) return '127.0.0.1';
  return bindUrl.replace(/^https?:\/\//i, '').replace(/\/+$/, '');
}

export function buildLocalMcpConfigSnippet(discoveryPath: string): string {
  const cleanPath = discoveryPath.trim() || 'local-mcp-bridge.json';
  const localAppDataMatch = cleanPath.match(/^(.*\\AppData\\Local)\\/i);
  const command = localAppDataMatch
    ? `${localAppDataMatch[1]}\\织记\\local-runtime\\python\\python.exe`
    : 'python';
  const scriptPath = localAppDataMatch
    ? `${localAppDataMatch[1]}\\织记\\local-runtime\\workers\\execution\\memoweave_mcp.py`
    : 'memoweave_mcp.py';
  return JSON.stringify(
    {
      mcpServers: {
        memoweave: {
          command,
          args: [
            scriptPath,
            '--local-instance',
            '--discovery-file',
            cleanPath,
          ],
        },
      },
    },
    null,
    2,
  );
}

export interface LocalMcpCardProps {
  connected: boolean;
  refreshRevision: number;
  initialStatus?: LocalMcpStatus | null;
}

export function LocalMcpCard({
  connected,
  refreshRevision,
  initialStatus = null,
}: LocalMcpCardProps) {
  const [status, setStatus] = useState<LocalMcpStatus | null>(initialStatus);
  const [loading, setLoading] = useState(false);
  const [toggling, setToggling] = useState(false);
  const [copied, setCopied] = useState(false);
  const [copiedPath, setCopiedPath] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true);
  const copiedTimer = useRef<number | undefined>(undefined);
  const copiedPathTimer = useRef<number | undefined>(undefined);

  const load = useCallback(async () => {
    if (!connected) return;
    setLoading(true);
    setError('');
    try {
      const next = await getLocalMcpStatus();
      if (alive.current) setStatus(next);
    } catch (e) {
      if (alive.current) setError((e as Error).message || '无法读取本地 MCP 控制服务状态。');
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) {
      if (!initialStatus) setStatus(null);
      return () => {
        alive.current = false;
        window.clearTimeout(copiedTimer.current);
        window.clearTimeout(copiedPathTimer.current);
      };
    }
    void load();
    const unsub = subscribeStateChange(['agent', 'control'], () => void load());
    return () => {
      alive.current = false;
      window.clearTimeout(copiedTimer.current);
      window.clearTimeout(copiedPathTimer.current);
      unsub();
    };
  }, [connected, refreshRevision, load, initialStatus]);

  async function handleToggle(nextEnabled: boolean) {
    if (!connected || toggling) return;
    setToggling(true);
    setError('');
    try {
      const updated = await setLocalMcpEnabled(nextEnabled);
      if (!alive.current) return;
      setStatus(updated);
      toast.success(
        updated.enabled
          ? '已开启本地 MCP 控制服务（127.0.0.1 回环保护）'
          : '已关闭本地 MCP 控制服务',
      );
    } catch (e) {
      const msg = (e as Error).message || '更新本地 MCP 控制服务状态失败。';
      if (alive.current) setError(msg);
      toast.error(msg);
    } finally {
      if (alive.current) setToggling(false);
    }
  }

  async function handleCopySnippet() {
    if (!status?.discovery_path) return;
    const snippet = buildLocalMcpConfigSnippet(status.discovery_path);
    try {
      await navigator.clipboard.writeText(snippet);
      setCopied(true);
      window.clearTimeout(copiedTimer.current);
      copiedTimer.current = window.setTimeout(() => setCopied(false), 2200);
      toast.success('已复制 MCP 接入配置（JSON）');
    } catch {
      toast.error('无法访问系统剪贴板，请展开下方预览手动复制。');
    }
  }

  async function handleCopyDiscoveryPath() {
    if (!status?.discovery_path) return;
    try {
      await navigator.clipboard.writeText(status.discovery_path);
      setCopiedPath(true);
      window.clearTimeout(copiedPathTimer.current);
      copiedPathTimer.current = window.setTimeout(() => setCopiedPath(false), 2000);
      toast.success('已复制发现文件路径');
    } catch {
      toast.warning('未能访问系统剪贴板，请手动选中路径复制');
    }
  }

  const enabled = Boolean(status?.enabled);
  const running = Boolean(status?.enabled && status?.running);
  const bindAddress = formatLocalMcpBindAddress(status?.bind_url);
  const snippet = status?.discovery_path ? buildLocalMcpConfigSnippet(status.discovery_path) : '';

  return (
    <section
      className="memory-settings local-mcp-card"
      aria-labelledby="local-mcp-title"
      data-testid="local-mcp-card"
    >
      <div className="settings-card-head">
        <div>
          <h3 id="local-mcp-title" className="local-mcp-heading">
            <Plug size={15} strokeWidth={1.85} aria-hidden="true" />
            <span>本地 MCP 控制服务（外部 AI 客户端接入）</span>
          </h3>
          <p>仅监听本机回环地址 127.0.0.1，由独立随机 Bearer Token 保护，应用退出即自动关闭。</p>
        </div>
        <span
          className="settings-pill"
          data-tone={running ? 'positive' : enabled ? 'warning' : undefined}
          data-testid="local-mcp-status-pill"
        >
          {running ? '运行中' : enabled ? '启动中' : '未开启'}
        </span>
      </div>

      {error && (
        <div style={{ marginTop: 10 }}>
          <InlineAlert message={error} onDismiss={() => setError('')} />
        </div>
      )}

      <div className="settings-group-card">
        <div className="setting-row-block">
          <div>
            <strong>本地 MCP 控制服务（外部 AI 客户端接入）</strong>
            <small>
              默认关闭。开启后，Claude Desktop、Antigravity、Cursor、Hermes 等本机客户端可通过标准 MCP 协议安全调用织记受控工具。
            </small>
          </div>
          <div className="setting-row-right">
            <UiSwitch
              ariaLabel="本地 MCP 控制服务（外部 AI 客户端接入）"
              checked={enabled}
              disabled={!connected || toggling || (loading && !status)}
              onCheckedChange={next => void handleToggle(next)}
            />
          </div>
        </div>

        {enabled && status && (
          <div className="local-mcp-details" data-testid="local-mcp-details">
            <div className="local-mcp-meta-grid">
              <div className="local-mcp-meta-row">
                <span className="local-mcp-meta-label">监听地址</span>
                <code className="local-mcp-meta-value" data-testid="local-mcp-bind-url">
                  {bindAddress}
                </code>
              </div>
              <div className="local-mcp-meta-row">
                <span className="local-mcp-meta-label">发现文件</span>
                <div className="local-mcp-meta-value-wrap">
                  <code className="local-mcp-meta-value" title={status.discovery_path}>
                    {status.discovery_path}
                  </code>
                  {status.discovery_path && (
                    <button
                      type="button"
                      className="btn-ghost local-mcp-mini-copy"
                      aria-label="复制发现文件路径"
                      title={copiedPath ? '已复制路径' : '复制发现文件路径'}
                      onClick={() => void handleCopyDiscoveryPath()}
                    >
                      {copiedPath ? <Check size={12.5} strokeWidth={2.2} aria-hidden="true" /> : <Copy size={12.5} strokeWidth={1.85} aria-hidden="true" />}
                    </button>
                  )}
                </div>
              </div>
              <div className="local-mcp-meta-row">
                <span className="local-mcp-meta-label">令牌摘要</span>
                <code className="local-mcp-meta-value" data-testid="local-mcp-token-hint">
                  {status.token_hint || '已生成独立随机令牌（仅发现文件可见）'}
                </code>
              </div>
            </div>

            <div className="local-mcp-actions-row">
              <span className="local-mcp-security-note">
                <ShieldCheck size={13.5} strokeWidth={1.9} aria-hidden="true" />
                <span>高风险写操作与采集启动仍受本机安全审批拦截</span>
              </span>
              <button
                type="button"
                className="btn-primary local-mcp-copy-btn"
                data-testid="local-mcp-copy-btn"
                onClick={() => void handleCopySnippet()}
              >
                {copied ? <Check size={13.5} strokeWidth={2.2} aria-hidden="true" /> : <Copy size={13.5} strokeWidth={1.9} aria-hidden="true" />}
                <span>{copied ? '已复制配置' : '复制 MCP 接入配置'}</span>
              </button>
            </div>

            {snippet && (
              <details className="settings-disclosure local-mcp-disclosure">
                <summary>查看 MCP 客户端配置预览（memoweave_mcp.py --local-instance）</summary>
                <pre className="local-mcp-snippet">{snippet}</pre>
              </details>
            )}
          </div>
        )}
      </div>

      {!connected && !status && (
        <p className="muted" style={{ marginTop: 10 }}>
          工作服务尚未连接，连接后即可按需开启本地 MCP 控制服务。
        </p>
      )}
    </section>
  );
}
