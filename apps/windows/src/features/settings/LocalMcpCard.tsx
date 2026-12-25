import { useCallback, useEffect, useRef, useState } from 'react';
import { Check, Copy, Plug, ShieldCheck, Sparkles } from 'lucide-react';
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

export type McpClientFormat = 'json' | 'codex' | 'hermes' | 'doctor';

export const MCP_CLIENT_TABS: readonly { id: McpClientFormat; label: string; copyLabel: string }[] = [
  { id: 'json', label: 'Claude / Cursor / Antigravity', copyLabel: 'MCP JSON 配置' },
  { id: 'codex', label: 'Codex CLI', copyLabel: 'Codex TOML 配置' },
  { id: 'hermes', label: 'Hermes', copyLabel: 'Hermes YAML 配置' },
  { id: 'doctor', label: '连接自检', copyLabel: 'MCP 自检命令' },
];

export const DEFAULT_MCP_RESOURCE_COUNT = 6;
export const DEFAULT_MCP_PROMPT_COUNT = 6;

export function resolveMcpCapabilityCounts(
  status?: Pick<LocalMcpStatus, 'capabilities' | 'resource_count' | 'prompt_count'> | null,
): { resources: number; prompts: number } {
  const hasExplicitResources =
    typeof status?.resource_count === 'number' && Number.isFinite(status.resource_count) && status.resource_count > 0;
  const hasExplicitPrompts =
    typeof status?.prompt_count === 'number' && Number.isFinite(status.prompt_count) && status.prompt_count > 0;
  let resources = hasExplicitResources ? Math.floor(status!.resource_count!) : DEFAULT_MCP_RESOURCE_COUNT;
  let prompts = hasExplicitPrompts ? Math.floor(status!.prompt_count!) : DEFAULT_MCP_PROMPT_COUNT;

  for (const raw of status?.capabilities ?? []) {
    const match = /^([a-z_]+)\s*[:=]\s*(\d+)$/i.exec(raw.trim());
    if (!match) continue;
    const key = match[1].toLowerCase();
    const count = Number(match[2]);
    if (!Number.isFinite(count) || count <= 0) continue;
    if (key === 'resources' && !hasExplicitResources) {
      resources = count;
    } else if (key === 'prompts' && !hasExplicitPrompts) {
      prompts = count;
    }
  }
  return { resources, prompts };
}

function buildCapabilityLabels(counts: { resources: number; prompts: number }): Record<string, { label: string; title: string }> {
  return {
    tools: { label: '受控工具', title: '受控读写与记忆查询工具（遵守安全审批与急停）' },
    resources: {
      label: `记忆资源 (${counts.resources})`,
      title: `${counts.resources} 项只读记忆、时间线、周报与工作脉络洞察资源 URI（含 memoweave://kb/workstream-insights）`,
    },
    prompts: {
      label: `工作流提示词 (${counts.prompts})`,
      title: `内置 ${counts.prompts} 项 MCP Prompts：daily_review、commitment_audit、decision_evolution、project_briefing、meeting_prep、strategic_review`,
    },
    health: { label: '健康探针', title: '本机 127.0.0.1 状态与配额健康检查' },
  };
}

export function formatLocalMcpBindAddress(bindUrl?: string): string {
  if (!bindUrl) return '127.0.0.1';
  return bindUrl.replace(/^https?:\/\//i, '').replace(/\/+$/, '');
}

export function resolveLocalMcpPaths(
  discoveryPath: string,
  opts?: { pythonPath?: string; mcpScriptPath?: string },
): { command: string; scriptPath: string; discoveryPath: string } {
  const cleanPath = discoveryPath.trim() || 'local-mcp-bridge.json';
  const livePy = opts?.pythonPath?.trim();
  const liveScript = opts?.mcpScriptPath?.trim();
  const localAppDataMatch = cleanPath.match(/^(.*\\AppData\\Local)\\/i);
  const command =
    livePy ||
    (localAppDataMatch
      ? `${localAppDataMatch[1]}\\织记\\local-runtime\\python\\python.exe`
      : 'python');
  const scriptPath =
    liveScript ||
    (localAppDataMatch
      ? `${localAppDataMatch[1]}\\织记\\local-runtime\\workers\\execution\\memoweave_mcp.py`
      : 'memoweave_mcp.py');
  return { command, scriptPath, discoveryPath: cleanPath };
}

export function buildLocalMcpConfigSnippet(
  discoveryPath: string,
  opts?: { pythonPath?: string; mcpScriptPath?: string },
): string {
  const { command, scriptPath, discoveryPath: cleanPath } = resolveLocalMcpPaths(discoveryPath, opts);
  return JSON.stringify(
    {
      mcpServers: {
        memoweave: {
          command,
          args: [
            '-B',
            scriptPath,
            '--local-instance',
            '--discovery-file',
            cleanPath,
          ],
          env: {
            PYTHONDONTWRITEBYTECODE: '1',
          },
        },
      },
    },
    null,
    2,
  );
}

export function buildLocalMcpClientSnippet(
  format: McpClientFormat,
  status: Pick<LocalMcpStatus, 'discovery_path' | 'python_path' | 'mcp_script_path'>,
): string {
  const { command, scriptPath, discoveryPath: cleanPath } = resolveLocalMcpPaths(
    status.discovery_path,
    { pythonPath: status.python_path, mcpScriptPath: status.mcp_script_path },
  );
  if (format === 'json') {
    return buildLocalMcpConfigSnippet(cleanPath, {
      pythonPath: status.python_path,
      mcpScriptPath: status.mcp_script_path,
    });
  }
  const args = ['-B', scriptPath, '--local-instance', '--discovery-file', cleanPath];
  if (format === 'codex') {
    const escapedArgs = args.map(a => JSON.stringify(a)).join(', ');
    return [
      '[mcp_servers.memoweave]',
      `command = ${JSON.stringify(command)}`,
      `args = [${escapedArgs}]`,
      '',
      '[mcp_servers.memoweave.env]',
      'PYTHONDONTWRITEBYTECODE = "1"',
    ].join('\n');
  }
  if (format === 'hermes') {
    return [
      'mcp_servers:',
      '  memoweave:',
      `    command: ${JSON.stringify(command)}`,
      '    args:',
      ...args.map(a => `      - ${JSON.stringify(a)}`),
      '    env:',
      '      PYTHONDONTWRITEBYTECODE: "1"',
    ].join('\n');
  }
  const psQuote = (val: string) => `'${val.replace(/'/g, "''")}'`;
  return `& ${psQuote(command)} -B ${psQuote(scriptPath)} --doctor --discovery-file ${psQuote(cleanPath)}`;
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
  const [clientFormat, setClientFormat] = useState<McpClientFormat>('json');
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
    const snippet = buildLocalMcpClientSnippet(clientFormat, status);
    const activeTab = MCP_CLIENT_TABS.find(t => t.id === clientFormat);
    try {
      await navigator.clipboard.writeText(snippet);
      setCopied(true);
      window.clearTimeout(copiedTimer.current);
      copiedTimer.current = window.setTimeout(() => setCopied(false), 2200);
      toast.success(`已复制 ${activeTab?.copyLabel ?? 'MCP 接入配置'}`);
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
  const snippet = status?.discovery_path ? buildLocalMcpClientSnippet(clientFormat, status) : '';
  const capabilityLabels = buildCapabilityLabels(resolveMcpCapabilityCounts(status));
  const rawCaps = status?.capabilities?.length
    ? status.capabilities
    : ['tools', 'resources', 'prompts', 'health'];
  const liveCapabilities = Array.from(
    new Set(rawCaps.map(c => c.trim().split(/[:=]/)[0].toLowerCase())),
  ).filter(c => c in capabilityLabels);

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
              {liveCapabilities.length > 0 && (
                <div className="local-mcp-meta-row">
                  <span className="local-mcp-meta-label">协议能力</span>
                  <div className="local-mcp-cap-pills" data-testid="local-mcp-capabilities">
                    {liveCapabilities.map(cap => {
                      const info = capabilityLabels[cap];
                      return (
                        <span key={cap} className={`local-mcp-cap-pill${cap === 'prompts' ? ' is-accent' : ''}`} title={info.title}>
                          {cap === 'prompts' && <Sparkles size={10.5} strokeWidth={2} aria-hidden="true" />}
                          <span>{info.label}</span>
                        </span>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>

            <div className="local-mcp-client-bar">
              <div className="local-mcp-client-tabs" role="tablist" aria-label="外部 MCP 客户端配置格式" data-testid="local-mcp-client-tabs">
                {MCP_CLIENT_TABS.map(tab => (
                  <button
                    key={tab.id}
                    type="button"
                    role="tab"
                    aria-selected={clientFormat === tab.id}
                    className={`local-mcp-client-tab${clientFormat === tab.id ? ' is-active' : ''}`}
                    data-testid={`local-mcp-tab-${tab.id}`}
                    onClick={() => { setClientFormat(tab.id); setCopied(false); }}
                  >
                    {tab.label}
                  </button>
                ))}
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
                <span>{copied ? '已复制配置' : clientFormat === 'json' ? '复制 MCP 接入配置' : `复制 ${MCP_CLIENT_TABS.find(t => t.id === clientFormat)?.copyLabel}`}</span>
              </button>
            </div>

            {snippet && (
              <details className="settings-disclosure local-mcp-disclosure">
                <summary>查看 MCP 客户端配置预览（memoweave_mcp.py --local-instance）</summary>
                <pre className="local-mcp-snippet" data-testid="local-mcp-snippet">{snippet}</pre>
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
