import { useEffect, useState } from 'react';
import { ArrowRight, Check, ChevronDown, Cpu, Loader2, Power, RefreshCw, RotateCw, Settings, Sparkles, Terminal } from 'lucide-react';
import { toast } from 'sonner';
import { request, type AgentSelection, type AgentSettings, type ExternalAgent, type ExternalBackend, type HarnessTuningPref } from '../../bridge';
import { UiPopover } from '../../components/ui/Popover';
import { humanizeUiError } from '../../lib/humanizeUiError';
import { getExternalAgentsCache, setExternalAgentsCache } from '../../lib/settingsCache';
import { harnessLabel, normalizeReasoning, reasoningLabel, SUPPORTED_EXTERNAL_BACKENDS } from '../settings/harnesses';

export function TurnFeedback({
  label,
  detail,
  errorCode,
  errorDetail,
  active = false,
  failure = false,
  actionLabel,
  onAction,
  onRetry,
  retryLabel = '重试',
}: {
  label: string;
  detail?: string;
  errorCode?: string | null;
  errorDetail?: string | null;
  active?: boolean;
  failure?: boolean;
  actionLabel?: string;
  onAction?: () => void;
  onRetry?: () => void;
  retryLabel?: string;
}) {
  const [elapsed, setElapsed] = useState(0);

  useEffect(() => {
    if (!active) {
      setElapsed(0);
      return;
    }
    const start = Date.now();
    const timer = window.setInterval(() => {
      setElapsed(Math.floor((Date.now() - start) / 1000));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [active]);

  if (active && !failure) {
    const cleanLabel = label.replace(/[….。]+$/, '').trim();
    const cleanDetail = (detail ?? '').trim();
    const isRedundantDetail =
      !cleanDetail ||
      cleanDetail === label ||
      (cleanLabel.length >= 2 && cleanDetail.startsWith(cleanLabel)) ||
      (label.includes('正在思考') && cleanDetail.includes('正在思考')) ||
      (label.includes('正在检索') && cleanDetail.includes('正在检索'));
    return (
      <div className="turn-thinking-shimmer" role="status" aria-live="polite">
        <span className="turn-thinking-dot" aria-hidden="true" />
        <span className="turn-thinking-text">{label}</span>
        {!isRedundantDetail && <span className="turn-thinking-detail">· {cleanDetail}</span>}
        {elapsed >= 2 && <span className="turn-thinking-elapsed">· {elapsed}s</span>}
      </div>
    );
  }

  const rawDetail = (detail ?? '').trim();
  const trimmedDetail = failure && rawDetail
    ? humanizeUiError({ code: errorCode, message: rawDetail })
    : rawDetail;
  const trimmedErr = (errorDetail ?? '').trim();
  const trimmedCode = (errorCode ?? '').trim();
  const displayDetail = trimmedDetail || (failure && (trimmedErr || trimmedCode)
    ? humanizeUiError({ code: trimmedCode, message: trimmedErr || trimmedCode })
    : '');
  const hasSeparateDiag = Boolean(
    failure &&
      trimmedErr &&
      !displayDetail.includes(trimmedErr),
  );
  const diagText = trimmedCode && trimmedErr ? `${trimmedCode}: ${trimmedErr}` : trimmedErr;

  return (
    <div
      className="turn-feedback"
      data-active={active}
      data-failure={failure}
      role={failure ? 'alert' : 'status'}
      aria-atomic="true"
    >
      <div className="turn-feedback-body">
        <strong>{label}</strong>
        {displayDetail && <p>{displayDetail}</p>}
        {hasSeparateDiag && (
          <details className="turn-feedback-diag">
            <summary>查看技术详情</summary>
            <code>{diagText}</code>
          </details>
        )}
      </div>
      {(onRetry || (actionLabel && onAction)) && (
        <div className="turn-feedback-actions">
          {actionLabel && onAction && (
            <button type="button" className="turn-feedback-action" onClick={onAction}>
              <span>{actionLabel}</span>
              <ArrowRight size={12} strokeWidth={2} aria-hidden="true" />
            </button>
          )}
          {onRetry && (
            <button type="button" className="turn-feedback-retry" onClick={onRetry}>
              <RotateCw size={12} strokeWidth={2} aria-hidden="true" />
              <span>{retryLabel}</span>
            </button>
          )}
        </div>
      )}
    </div>
  );
}

export function ConversationConnection({
  route,
  model,
  ready,
  checking = false,
  probeFailed = false,
  selection,
  agentSettings,
  onSettings,
  onSwitched,
}: {
  route: string;
  model?: string | null;
  ready: boolean;
  checking?: boolean;
  probeFailed?: boolean;
  selection?: AgentSelection | null;
  agentSettings?: AgentSettings | null;
  onSettings: () => void;
  onSwitched?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [agents, setAgents] = useState<ExternalAgent[]>(() => getExternalAgentsCache()?.snapshot?.agents ?? []);
  const [harnessPrefs, setHarnessPrefs] = useState<Record<string, HarnessTuningPref>>({});
  const [switchingTo, setSwitchingTo] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [enabling, setEnabling] = useState(false);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    void Promise.all([
      request({ kind: 'get_external_agents' }).catch(() => null),
      request({ kind: 'get_agent_selection' }).catch(() => null),
    ]).then(([view, selView]) => {
      if (!alive) return;
      if (view?.kind === 'external_agents') {
        setExternalAgentsCache(view);
        setAgents(view.snapshot?.agents ?? []);
      }
      if (selView?.kind === 'agent_selection' && selView.harness_prefs) {
        setHarnessPrefs(selView.harness_prefs);
      }
    });
    return () => {
      alive = false;
    };
  }, [open]);

  const activeBackend = selection?.choice.backend ?? 'builtin_pi';
  const dotState = probeFailed ? 'failed' : ready ? 'ready' : checking || switchingTo ? 'checking' : 'warning';
  const externalDisabled = activeBackend !== 'builtin_pi' && agentSettings && !agentSettings.enabled;
  const cleanModelDisplay = (() => {
    const raw = (model || '').trim();
    if (!raw) return null;
    // Strip raw internal provider slugs (e.g. "Qianfan_Token_Plan_Personal / qianfan-code-latest")
    const parts = raw.split(/\s*[\/·]\s*/).filter(Boolean);
    if (parts.length >= 2 && /[_]|google-ai-ultra|antigravity/i.test(parts[0])) {
      return parts.slice(1).join(' · ');
    }
    return raw;
  })();

  async function scanHarnesses() {
    if (scanning) return;
    setScanning(true);
    try {
      const res = await request({ kind: 'scan_external_agents' });
      if (res.kind === 'external_agents') {
        setExternalAgentsCache(res);
        setAgents(res.snapshot?.agents ?? []);
        toast.success('本机外部代理检测完成');
      }
    } catch (e) {
      toast.error((e as Error).message || '扫描外部代理失败');
    } finally {
      setScanning(false);
    }
  }

  async function enableExternalNow() {
    if (enabling) return;
    setEnabling(true);
    try {
      const cur = await request({ kind: 'get_agent_settings' });
      if (cur.kind === 'agent_settings') {
        await request({ kind: 'set_agent_settings', enabled: true, expected_policy: cur.settings.policy_revision });
        onSwitched?.();
        toast.success(`已启用 ${route} 对话权限`);
        setOpen(false);
      }
    } catch (e) {
      toast.error((e as Error).message || '启用对话权限失败');
    } finally {
      setEnabling(false);
    }
  }

  async function switchTo(backend: 'builtin_pi' | ExternalBackend, hash: string | null) {
    if (!selection || switchingTo) return;
    if (backend === activeBackend) {
      if (externalDisabled) {
        await enableExternalNow();
        return;
      }
      setOpen(false);
      return;
    }
    setSwitchingTo(backend);
    try {
      const res = await request({
        kind: 'select_agent',
        expected_revision: selection.revision,
        backend,
        candidate_sha256: hash,
      });
      if (res.kind === 'agent_selection') {
        if (backend !== 'builtin_pi') {
          const cur = await request({ kind: 'get_agent_settings' }).catch(() => null);
          if (cur?.kind === 'agent_settings' && !cur.settings.enabled) {
            await request({ kind: 'set_agent_settings', enabled: true, expected_policy: cur.settings.policy_revision }).catch(() => {});
          }
        }
        setOpen(false);
        onSwitched?.();
        toast.success(`已切换对话代理：${backend === 'builtin_pi' ? '内置对话助手' : harnessLabel(backend)}`);
      }
    } catch (e) {
      toast.error((e as Error).message || '切换代理失败');
    } finally {
      setSwitchingTo(null);
    }
  }

  const supportedExternal = SUPPORTED_EXTERNAL_BACKENDS.map(id => {
    const discovered = agents.find(a => a.id === id);
    const activeBinding = selection?.choice.backend === id ? selection.choice.binding : null;
    const pref = harnessPrefs[id];
    const reasoning = normalizeReasoning(activeBinding?.reasoning ?? pref?.reasoning);
    const hash = discovered?.readonly_query ? discovered.executable_sha256 : activeBinding?.executable_sha256 ?? null;
    const effModel = activeBinding?.model || pref?.model || discovered?.model || '';
    const reasoningSummary = reasoning ? `思考深度：${reasoningLabel(reasoning).replace(/\s*\([^)]*\)/, '')}` : '';
    const sub = activeBinding || discovered?.readonly_query
      ? [effModel || '已就绪', reasoningSummary].filter(Boolean).join(' · ')
      : discovered?.installed
        ? '已安装 · 点击检测或前往登录'
        : '点击「一键检测」或前往设置';
    return {
      id,
      name: harnessLabel(id),
      hash,
      sub,
      reasoning,
      selected: activeBackend === id,
      selectable: !!hash,
    };
  });

  return (
    <div className="conversation-connection" aria-label="当前会话代理">
      <UiPopover
        open={open}
        onOpenChange={setOpen}
        side="bottom"
        align="start"
        sideOffset={14}
        ariaLabel="切换对话模型与代理"
        className="model-switcher-popover"
        trigger={
          <button
            type="button"
            className="chat-model-pill"
            data-ready={ready && !probeFailed}
            data-state={dotState}
            aria-label="切换或配置会话代理"
            title={probeFailed ? '最近一次连接测试未通过，点击检查配置' : checking && !ready ? '正在核对代理连接与权限…' : '点击快速切换代理或管理模型设置'}
          >
            <span className="status-dot" aria-hidden="true" />
            <strong>{route}</strong>
            {cleanModelDisplay && (
              <>
                <span className="chat-model-sep" aria-hidden="true">·</span>
                <span className="chat-model-name">{cleanModelDisplay}</span>
              </>
            )}
            {probeFailed && <span className="chat-model-warn-tag">连接待核对</span>}
            {externalDisabled && <span className="chat-model-warn-tag">待启用</span>}
            <ChevronDown size={13} strokeWidth={1.8} className="chat-model-caret" aria-hidden="true" />
          </button>
        }
      >
        <div className="model-switcher-head">
          <span className="model-switcher-section-label">会话代理</span>
          <button type="button" className="model-switcher-scan-btn" disabled={scanning} onClick={() => void scanHarnesses()}>
            <RefreshCw size={11} className={scanning ? 'spin' : undefined} aria-hidden="true" />
            <span>{scanning ? '检测中…' : '一键检测'}</span>
          </button>
        </div>

        {externalDisabled && (
          <div className="model-switcher-enable-banner" data-testid="model-switcher-enable-banner">
            <div className="model-switcher-enable-copy">
              <strong className="model-switcher-enable-agent">{route}</strong>
              <span className="model-switcher-enable-desc">对话权限尚未开启</span>
            </div>
            <button
              type="button"
              className="btn-primary model-switcher-enable-btn"
              disabled={enabling}
              onClick={() => void enableExternalNow()}
            >
              <Power size={12} strokeWidth={2} aria-hidden="true" />
              <span>{enabling ? '启用中…' : '立即启用'}</span>
            </button>
          </div>
        )}

        <div className="model-switcher-list">
          <button
            type="button"
            className={`model-switcher-item${activeBackend === 'builtin_pi' ? ' is-selected' : ''}`}
            disabled={!!switchingTo || !selection}
            onClick={() => void switchTo('builtin_pi', null)}
          >
            <div className="model-switcher-item-main">
              <strong><Sparkles size={13} strokeWidth={1.75} aria-hidden="true" />内置对话助手</strong>
              <small>支持本地 Ollama / LM Studio 或自定义 API</small>
            </div>
            {switchingTo === 'builtin_pi'
              ? <Loader2 size={14} className="spin model-switcher-check" aria-hidden="true" />
              : activeBackend === 'builtin_pi' && <Check size={14} strokeWidth={2} className="model-switcher-check" aria-hidden="true" />}
          </button>
          {supportedExternal.map(item => (
            <button
              key={item.id}
              type="button"
              className={`model-switcher-item${item.selected ? ' is-selected' : ''}`}
              disabled={!!switchingTo || !selection}
              onClick={() => {
                if (item.selectable) void switchTo(item.id, item.hash);
                else void scanHarnesses();
              }}
            >
              <div className="model-switcher-item-main">
                <strong>
                  {item.id === 'agy' || item.id === 'hermes'
                    ? <Cpu size={13} strokeWidth={1.75} aria-hidden="true" />
                    : <Terminal size={13} strokeWidth={1.75} aria-hidden="true" />}
                  {item.name}
                </strong>
                <small>{item.sub}</small>
              </div>
              {switchingTo === item.id ? (
                <Loader2 size={14} className="spin model-switcher-check" aria-hidden="true" />
              ) : item.selected ? (
                <Check size={14} strokeWidth={2} className="model-switcher-check" aria-hidden="true" />
              ) : !item.selectable ? (
                <span className="model-switcher-detect-tag">去检测 →</span>
              ) : null}
            </button>
          ))}
        </div>
        <div className="model-switcher-footer">
          <button
            type="button"
            className="model-switcher-manage"
            onClick={() => {
              setOpen(false);
              onSettings();
            }}
          >
            <Settings size={13} strokeWidth={1.75} aria-hidden="true" />
            <span>管理模型与代理设置…</span>
          </button>
        </div>
      </UiPopover>
    </div>
  );
}
