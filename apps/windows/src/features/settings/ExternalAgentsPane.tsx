import { useEffect, useRef, useState, type ReactNode } from 'react';
import { KeyRound } from 'lucide-react';
import { toast } from 'sonner';
import { getPerceptionPolicy, launchExternalAgentReauth, request, type AgentModelOption, type AgentSettings, type CodexBinding, type ExternalAgent, type ExternalBackend, type View } from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { UiSelect } from '../../components/ui/Select';
import { subscribeStateChange } from '../../lib/useEventSync';
import { humanizeUiError } from '../../lib/humanizeUiError';
import { AgentSettingsPane } from './AgentSettingsPane';
import {
  resolveActiveAgentBannerState,
  resolveExternalAuthPill,
  resolveExternalReauthAction,
  type ExternalAuthPill,
} from './externalAuthHelpers';
import {
  harnessLabel,
  harnessStatus,
  isSupportedExternalBackend,
  normalizeReasoning,
  otherModelHarnesses,
  REASONING_OPTIONS,
  supportedHarnesses,
  useHarnessScan,
  type Harness,
} from './harnesses';
import {
  buildHarnessModelOptions,
  CUSTOM_MODEL_VALUE,
  decodeModel,
  parseCustomModelInput,
} from './modelOptionUtils';

type AgentView = Extract<View, { kind: 'agent_selection' }>;
type Mode = 'builtin' | 'external';

function notInstalledHint(id: Harness['id']): string {
  if (id === 'pi') return '未检测到本机 Pi CLI，可运行 npm i -g @earendil-works/pi-coding-agent 安装（织记不内置）。';
  if (id === 'hermes') return '未检测到本机 Hermes Agent。';
  return '点击右上角「检测已安装的代理」完成环境核对后即可选用。';
}

function probeFailedHint(id: Harness['id']): string {
  if (id === 'pi') return '本地 Pi CLI 会话握手未通过，请核对 Node.js、登录状态或网络代理设置。';
  if (id === 'hermes') return '本地 Hermes Agent 状态核对未通过，请运行 hermes status 检查登录与网络设置。';
  if (id === 'agy') return '本地 Antigravity CLI 会话握手未通过，请核对登录或网络代理设置。';
  return '本地 Codex 配置校验未通过，请核对 ~/.codex/config.toml 或登录状态。';
}

export function HarnessRow({ harness, agent, activeBinding, authPill, reauthing, selected, disabled, reasoning, modelValue, modelOptions, modelTitle, displayProvider, displayModel, onModelChange, onReasoningChange, onChoose, onReauth }: {
  harness: Harness;
  agent?: ExternalAgent;
  activeBinding?: CodexBinding | null;
  authPill: ExternalAuthPill | null;
  reauthing: boolean;
  selected: boolean;
  disabled: boolean;
  reasoning: string;
  modelValue: string;
  modelOptions: { value: string; label: string }[];
  modelTitle?: string;
  displayProvider: string;
  displayModel: string;
  onModelChange: (provider: string, model: string, hash: string | null) => void;
  onReasoningChange: (next: string, hash: string | null) => void;
  onChoose: (hash: string) => void;
  onReauth: () => void;
}) {
  const [customOpen, setCustomOpen] = useState(false);
  const [customInput, setCustomInput] = useState('');
  const [customError, setCustomError] = useState('');
  const customRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (customOpen) customRef.current?.focus();
  }, [customOpen]);

  const supported = isSupportedExternalBackend(harness.id);
  const tunable = harness.id === 'pi' || harness.id === 'hermes';
  const binding = supported && agent?.readonly_query ? agent.executable_sha256 : null;
  const effectiveHash = binding ?? (selected ? activeBinding?.executable_sha256 ?? null : null);

  function applyCustomModel() {
    const fallbackProv = displayProvider || agent?.provider || '';
    const parsed = parseCustomModelInput(customInput, fallbackProv);
    if (!parsed) {
      setCustomError('请输入有效的模型名（如 gemini-4-neon 或 provider/model）');
      return;
    }
    setCustomError('');
    setCustomOpen(false);
    setCustomInput('');
    onModelChange(parsed.provider, parsed.model, effectiveHash);
  }
  const version = agent?.version || activeBinding?.harness_version || '';
  const isOptionalUnauthed = Boolean(!selected && (authPill || agent?.code === 'missing_authentication'));
  const statusText = selected
    ? (version ? `当前已选 · ${version}` : '当前已选')
    : isOptionalUnauthed
      ? (version ? `已安装 · ${version} · ${authPill?.label || '待登录'}` : (authPill?.label || '待登录'))
      : harnessStatus(agent);
  const pillTone = isOptionalUnauthed
    ? (authPill?.status === 'expired' ? 'warning' : undefined)
    : selected || binding
      ? 'positive'
      : agent?.code === 'incompatible_version' || agent?.code === 'metadata_probe_failed'
        ? 'warning'
        : undefined;
  const reasoningTag = reasoning ? ` · 思考深度 ${reasoning}` : '';
  const pair = displayProvider && displayModel ? `${displayProvider} / ${displayModel}` : (displayModel || displayProvider);
  const explanation = selected && activeBinding
    ? `${pair}${reasoningTag} · 已配置并生效，支持工作记忆问答与工作目录读写`
    : binding
      ? `${pair}${reasoningTag} · 支持工作记忆问答与工作目录读写`
      : !supported
        ? '会话适配待接入'
        : isOptionalUnauthed
          ? ''
          : agent?.code === 'incompatible_version'
            ? '本机版本的会话协议尚未通过校验。'
            : agent?.code === 'metadata_probe_failed'
              ? probeFailedHint(harness.id)
              : agent?.code === 'not_installed'
                ? notInstalledHint(harness.id)
                : '点击右上角「检测已安装的代理」完成环境核对后即可选用。';

  const reauthAction = supported
    ? resolveExternalReauthAction(harness.id, agent, activeBinding, authPill)
    : null;
  const showReauthBtn = Boolean(reauthAction?.visible);
  const reauthBtnClass =
    reauthAction?.emphasis === 'subtle'
      ? 'btn-ghost external-reauth-btn is-subtle'
      : reauthAction?.emphasis === 'warning'
        ? 'btn-secondary external-reauth-btn is-warning'
        : 'btn-secondary external-reauth-btn';

  return <article className="external-agent" data-agent={harness.id}>
    <div className="external-agent-head">
     <div className="external-agent-title">
      <h4>{harness.name}</h4>
      <span className="settings-pill" data-tone={pillTone}>{statusText}</span>
      {authPill && !isOptionalUnauthed && <span className="settings-pill external-auth-pill" data-tone={authPill.tone === 'warning' ? 'warning' : undefined}>{authPill.label}</span>}
     </div>
     {(binding || (tunable && effectiveHash) || showReauthBtn) && <div className="external-agent-actions">
      {tunable && effectiveHash && <label className="external-agent-reasoning external-agent-model">
       <span>模型</span>
       <UiSelect
        value={modelValue}
        options={modelOptions}
        placeholder="未发现模型"
        ariaLabel={`${harness.name} 模型`}
        title={modelTitle}
        disabled={disabled || modelOptions.length === 0}
        onValueChange={next => {
         if (next === CUSTOM_MODEL_VALUE) {
          setCustomError('');
          setCustomInput('');
          setCustomOpen(true);
          return;
         }
         const parsed = decodeModel(next);
         if (parsed) {
          setCustomOpen(false);
          setCustomError('');
          onModelChange(parsed.provider, parsed.model, effectiveHash);
         }
        }}
       />
      </label>}
      {tunable && effectiveHash && <label className="external-agent-reasoning">
       <span>思考深度</span>
       <UiSelect
        value={reasoning}
        options={REASONING_OPTIONS}
        ariaLabel={`${harness.name} 思考深度`}
        disabled={disabled}
        onValueChange={next => onReasoningChange(next, effectiveHash)}
       />
      </label>}
      {showReauthBtn && reauthAction && <button type="button" className={reauthBtnClass} data-testid={`external-reauth-btn-${harness.id}`} data-reauth-emphasis={reauthAction.emphasis} aria-label={`${reauthAction.label} ${harness.name}`} disabled={disabled || reauthing}
       title={reauthAction.title}
       onClick={onReauth}><KeyRound size={13} aria-hidden="true" />{reauthing ? '正在打开终端…' : reauthAction.label}</button>}
      {binding && <button type="button" className={selected ? 'btn-secondary' : 'btn-primary'} aria-label={`选择 ${harness.name} 代理`} disabled={disabled || selected}
       onClick={() => onChoose(binding)}>{selected ? '已选作会话代理' : '用于对话'}</button>}
     </div>}
    </div>
    {tunable && customOpen && <div className="external-agent-custom-model" role="group" aria-label={`${harness.name} 自定义模型`}>
      <input
        ref={customRef}
        type="text"
        value={customInput}
        disabled={disabled}
        maxLength={256}
        placeholder="输入 provider/model 或模型名，如 google-ai-ultra/gemini-4-neon"
        aria-label={`${harness.name} 自定义模型输入`}
        onChange={e => { setCustomInput(e.target.value); if (customError) setCustomError(''); }}
        onKeyDown={e => {
          if (e.key === 'Enter') { e.preventDefault(); applyCustomModel(); }
          else if (e.key === 'Escape') { e.preventDefault(); setCustomOpen(false); setCustomError(''); }
        }}
      />
      <button type="button" className="btn-primary" disabled={disabled || !customInput.trim()} onClick={applyCustomModel}>应用</button>
      <button type="button" className="btn-secondary" disabled={disabled} onClick={() => { setCustomOpen(false); setCustomError(''); }}>取消</button>
      {customError && <span className="external-agent-custom-err" role="alert">{customError}</span>}
    </div>}
    {explanation && <p className="muted">{explanation}</p>}
    {(agent?.installed || activeBinding?.executable) && <details className="settings-disclosure"><summary>本机程序路径</summary><div className="settings-disclosure-body"><p>{agent?.executable || activeBinding?.executable || '原生程序路径待核对'}</p></div></details>}
  </article>;
}

export function ExternalAgentsPane({
  connected,
  revision,
  onChanged,
  children,
  controlledMode,
  viewSection = 'all',
  onSwitchSection,
  hideModeSwitcher = false,
  showAgentSettingsAlways = false,
  requestedTarget,
  requestedTargetNonce = 0,
}: {
  connected: boolean;
  revision: number;
  onChanged: () => Promise<void>;
  children?: ReactNode;
  controlledMode?: Mode;
  viewSection?: 'all' | 'external' | 'builtin';
  onSwitchSection?: (section: 'external' | 'builtin') => void;
  hideModeSwitcher?: boolean;
  showAgentSettingsAlways?: boolean;
  requestedTarget?: string;
  requestedTargetNonce?: number;
}) {
  const { view, busy, scan, cancel, error: scanError } = useHarnessScan(connected);
  const [agent, setAgent] = useState<AgentView | null>(null);
  const [builtinProbeFailed, setBuiltinProbeFailed] = useState(false);
  const [mode, setMode] = useState<Mode | null>(null);
  const [choosing, setChoosing] = useState(false);
  const [pendingReasoning, setPendingReasoning] = useState<Record<string, string>>({});
  const [pendingModel, setPendingModel] = useState<Record<string, { provider: string; model: string }>>({});
  const [settingsModels, setSettingsModels] = useState<{ backend: string; items: AgentModelOption[] }>({ backend: '', items: [] });
  const [activeAgentSettings, setActiveAgentSettings] = useState<{ backend: string; settings: AgentSettings } | null>(null);
  const [reauthingId, setReauthingId] = useState<string | null>(null);
  const [visualChatEnabled, setVisualChatEnabled] = useState<boolean | null>(null);
  const [error, setError] = useState('');
  const [readError, setReadError] = useState('');
  const alive = useRef(false);

  function accept(next: AgentView) {
    setAgent(current => current && current.selection.revision > next.selection.revision ? current : next);
  }

  useEffect(() => {
    alive.current = connected;
    if (!connected) return;
    let live = true;
    let inFlight = false;
    let rerunPending = false;
    let fetchSeq = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const scheduleNext = () => {
      if (!live || inFlight) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        if (!live) return;
        if (document.hidden) {
          scheduleNext();
          return;
        }
        void read();
      }, 1500);
    };
    async function read() {
      if (!live) return;
      if (inFlight) {
        rerunPending = true;
        return;
      }
      clearTimeout(timer);
      timer = undefined;
      inFlight = true;
      const seq = ++fetchSeq;
      try {
        const [next, probe, agSet] = await Promise.all([
          request({ kind: 'get_agent_selection' }),
          request({ kind: 'get_llm_probe_status' }).catch(() => null),
          request({ kind: 'get_agent_settings' }).catch(() => null),
        ]);
        if (!live || seq !== fetchSeq) return;
        if (next.kind !== 'agent_selection') throw Error('代理选择回执无法核对。');
        accept(next);
        if (agSet?.kind === 'agent_settings' && next.selection.choice.backend !== 'builtin_pi') {
          setActiveAgentSettings({ backend: next.selection.choice.backend, settings: agSet.settings });
          if (agSet.settings.available_models?.length) {
            setSettingsModels({ backend: next.selection.choice.backend, items: agSet.settings.available_models });
          }
        } else {
          setActiveAgentSettings(null);
        }
        setBuiltinProbeFailed(probe?.kind === 'llm_probe_status' && probe.result?.state === 'failed');
        setReadError('');
      } catch (failure) {
        if (live && seq === fetchSeq) setReadError((failure as Error).message);
      } finally {
        inFlight = false;
        if (live) {
          if (rerunPending) {
            rerunPending = false;
            void read();
          } else {
            scheduleNext();
          }
        }
      }
    }
    const triggerRefresh = () => {
      clearTimeout(timer);
      timer = undefined;
      void read();
    };
    const onVisibility = () => {
      if (!document.hidden) triggerRefresh();
    };
    const unsub = subscribeStateChange(['agent'], triggerRefresh);
    document.addEventListener('visibilitychange', onVisibility);
    void read();
    return () => {
      live = false;
      alive.current = false;
      clearTimeout(timer);
      timer = undefined;
      unsub();
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [connected, revision]);

  useEffect(() => {
    if (!connected) { setVisualChatEnabled(null); return; }
    let live = true;
    const readVisual = () => {
      getPerceptionPolicy()
        .then(p => { if (live) setVisualChatEnabled(Boolean(p.allow_visual_chat_context)); })
        .catch(() => {});
    };
    const unsub = subscribeStateChange(['control'], readVisual);
    readVisual();
    return () => { live = false; unsub(); };
  }, [connected, revision]);

  const choice = agent?.selection.choice;
  const active = choice && choice.backend !== 'builtin_pi' ? 'external' : 'builtin';
  const effectiveControlledMode = viewSection === 'all' ? controlledMode : viewSection;
  const displayed = effectiveControlledMode ?? mode ?? active;

  useEffect(() => {
    if (effectiveControlledMode || !requestedTarget) return;
    if (requestedTarget === 'builtin_llm') setMode('builtin');
    else if (requestedTarget === 'external_agents') setMode('external');
  }, [effectiveControlledMode, requestedTarget, requestedTargetNonce]);

  async function choose(backend: 'builtin_pi' | ExternalBackend, hash: string | null, opts?: { reasoning?: string | null; provider?: string | null; model?: string | null }) {
    if (!agent || choosing) return;
    setChoosing(true);
    setError('');
    try {
      const payload = backend === 'pi' || backend === 'hermes'
        ? { kind: 'select_agent' as const, expected_revision: agent.selection.revision, backend, candidate_sha256: hash, reasoning: opts?.reasoning ?? null, provider: opts?.provider ?? null, model: opts?.model ?? null }
        : { kind: 'select_agent' as const, expected_revision: agent.selection.revision, backend, candidate_sha256: hash };
      const result = await request(payload);
      if (result.kind !== 'agent_selection') throw Error('代理切换回执无法核对。');
      if (backend !== 'builtin_pi') {
        const currentSettings = await request({ kind: 'get_agent_settings' }).catch(() => null);
        if (currentSettings?.kind === 'agent_settings' && !currentSettings.settings.enabled) {
          await request({
            kind: 'set_agent_settings',
            enabled: true,
            expected_policy: currentSettings.settings.policy_revision,
          }).catch(() => {});
        }
      }
      if (alive.current) {
        const fresh = await request({ kind: 'get_agent_selection' }).catch(() => result);
        accept(fresh.kind === 'agent_selection' ? fresh : result);
        setPendingReasoning(prev => { const copy = { ...prev }; delete copy[backend]; return copy; });
        setPendingModel(prev => { const copy = { ...prev }; delete copy[backend]; return copy; });
        setMode(null);
        await onChanged();
      }
    } catch (failure) {
      if (alive.current) {
        setPendingModel(prev => { const copy = { ...prev }; delete copy[backend]; return copy; });
        setError((failure as Error).message);
      }
    } finally {
      if (alive.current) setChoosing(false);
    }
  }

  async function refreshPermission() {
    const next = await request({ kind: 'get_agent_selection' });
    if (alive.current && next.kind === 'agent_selection') accept(next);
    await onChanged();
  }

  async function handleScan() {
    await scan();
    if (alive.current) {
      await refreshPermission().catch(() => {});
    }
  }

  async function handleReauth(backend: ExternalBackend) {
    if (reauthingId) return;
    setReauthingId(backend);
    setError('');
    try {
      const res = await launchExternalAgentReauth(backend);
      if (!alive.current) return;
      const msg = res.message?.trim()
        ? res.message
        : `已打开终端执行 ${res.command}，完成登录后请点击「重新检测」。`;
      toast.success(msg, { duration: 6000 });
    } catch (failure) {
      if (alive.current) {
        const msg = humanizeUiError(failure, '无法打开重新登录终端，请核对本机命令行环境后重试。');
        setError(msg);
        toast.error(msg);
      }
    } finally {
      if (alive.current) setReauthingId(null);
    }
  }

  const waiting = Boolean(choosing || agent?.switching);
  const activeName = choice && choice.backend !== 'builtin_pi' ? harnessLabel(choice.backend) : '外部代理';
  const activeReasoning = choice && choice.backend !== 'builtin_pi' ? normalizeReasoning(choice.binding.reasoning) : '';
  const current = choice && choice.backend !== 'builtin_pi'
    ? `${activeName} · ${choice.binding.model}${activeReasoning ? ` · ${activeReasoning}` : ''}` : '内置对话助手';
  const activeDiscovered = choice && choice.backend !== 'builtin_pi'
    ? view?.snapshot?.agents.find(candidate => candidate.id === choice.backend)
    : undefined;
  const activeSettingsFallback =
    choice && choice.backend !== 'builtin_pi' && activeAgentSettings?.backend === choice.backend
      ? activeAgentSettings.settings
      : null;
  const activeAuthPill = choice && choice.backend !== 'builtin_pi'
    ? resolveExternalAuthPill(choice.backend, activeDiscovered, activeSettingsFallback)
    : null;
  const bannerState = resolveActiveAgentBannerState({
    waiting,
    connected,
    hasAgent: Boolean(agent),
    active,
    current,
    agentReady: Boolean(agent?.ready),
    configurationState: agent?.configuration_state,
    builtinProbeFailed,
    activeAuthPill,
  });
  const statusSummary = bannerState.summary;

  function renderHarness(harness: Harness) {
    const discovered = view?.snapshot?.agents.find(candidate => candidate.id === harness.id);
    const activeBinding = choice && choice.backend === harness.id ? choice.binding : null;
    const selected = choice?.backend === harness.id &&
      (!discovered?.executable_sha256 || discovered.executable_sha256 === choice.binding.executable_sha256) &&
      agent?.configuration_state !== 'failed';
    const targetBackend: ExternalBackend = isSupportedExternalBackend(harness.id) ? harness.id : 'codex';
    const pref = agent?.harness_prefs?.[harness.id];
    const savedReasoning = normalizeReasoning(selected ? activeBinding?.reasoning : (pref?.reasoning ?? activeBinding?.reasoning));
    const reasoning = selected ? savedReasoning : (pendingReasoning[harness.id] ?? savedReasoning);
    const savedProvider = (selected ? activeBinding?.provider : pref?.provider) || discovered?.provider || '';
    const savedModel = (selected ? activeBinding?.model : pref?.model) || discovered?.model || '';
    const modelChoice = pendingModel[harness.id] ?? { provider: savedProvider, model: savedModel };
    const rawModels = discovered?.available_models?.length
      ? discovered.available_models
      : (selected && settingsModels.backend === harness.id ? settingsModels.items : []);
    const tunable = harness.id === 'pi' || harness.id === 'hermes';
    const { options: modelOptions, value: curKey } = buildHarnessModelOptions(rawModels, modelChoice, tunable);
    const modelTitle = modelChoice.provider && modelChoice.model ? `${modelChoice.provider} / ${modelChoice.model}` : (modelChoice.model || undefined);
    const settingsFallback = activeAgentSettings?.backend === harness.id ? activeAgentSettings.settings : null;
    const authPill = resolveExternalAuthPill(harness.id, discovered, settingsFallback);
    return <HarnessRow key={harness.id} harness={harness} agent={discovered} activeBinding={activeBinding} authPill={authPill}
      reauthing={reauthingId === harness.id} selected={selected}
      disabled={busy || !!waiting || !agent} reasoning={reasoning} modelValue={curKey} modelOptions={modelOptions} modelTitle={modelTitle}
      displayProvider={modelChoice.provider} displayModel={modelChoice.model}
      onReauth={() => { if (isSupportedExternalBackend(harness.id)) void handleReauth(harness.id); }}
      onModelChange={(provider, model, hash) => {
        setPendingModel(prev => ({ ...prev, [harness.id]: { provider, model } }));
        if (selected && hash && isSupportedExternalBackend(harness.id)) {
          void choose(harness.id, hash, { provider: provider || null, model: model || null, reasoning: reasoning || null });
        }
      }}
      onReasoningChange={(next, hash) => {
        setPendingReasoning(prev => ({ ...prev, [harness.id]: next }));
        if (selected && hash && isSupportedExternalBackend(harness.id)) {
          void choose(harness.id, hash, { provider: modelChoice.provider || null, model: modelChoice.model || null, reasoning: next || null });
        }
      }}
      onChoose={hash => void choose(targetBackend, hash, { provider: modelChoice.provider || null, model: modelChoice.model || null, reasoning: reasoning || null })}/>;
  }
  return <>
    {!hideModeSwitcher && viewSection === 'all' && <section className="agent-route-settings" aria-labelledby="agent-route-title">
      <h3 id="agent-route-title">会话代理</h3>
      <div className="agent-route-options" role="group" aria-label="会话代理方式">
        <button type="button" aria-pressed={displayed === 'builtin'} disabled={!agent || !!waiting}
          onClick={() => { setMode('builtin'); setError(''); }}>
          <strong>内置对话助手</strong><span>由织记直接组织问答与工具调用，在下方配置本机或 API 模型。</span>
          {choice && active === 'builtin' && <small>当前选择</small>}
        </button>
        <button type="button" aria-pressed={displayed === 'external'} disabled={!agent || !!waiting}
          onClick={() => { setMode('external'); setError(''); }}>
          <strong>本机外部代理</strong><span>连接本机 Codex、Antigravity CLI、Pi CLI 或 Hermes Agent 处理对话与任务。</span>
          {active === 'external' && <small>当前选择</small>}
        </button>
      </div>
      <div className={`agent-route-current${bannerState.isWarning ? ' is-warning' : ''}`} data-testid="external-agent-status-banner">
        <p role="status">{statusSummary}</p>
        {visualChatEnabled !== null && (
          <span
            className="settings-pill"
            data-tone={visualChatEnabled ? 'positive' : undefined}
            title="可在「设置 → 采集与设备 → 工作窗口与规则」中切换视觉问答原件授权"
          >
            {visualChatEnabled ? '视觉问答原件：已开启' : '视觉问答：仅文字摘要'}
          </span>
        )}
        {displayed === 'builtin' && active === 'external' && <button type="button" className="btn-secondary" disabled={!!waiting}
          onClick={() => void choose('builtin_pi', null)}>切换回内置对话助手</button>}
      </div>
      {(error || readError) && <div style={{ marginTop: 10 }}><InlineAlert message={error || readError}/></div>}
    </section>}
    {!hideModeSwitcher && viewSection !== 'all' && <section className="agent-route-settings is-compact" aria-label="当前会话代理状态">
      <div className={`agent-route-current${bannerState.isWarning ? ' is-warning' : ''}`} data-testid="external-agent-status-banner" style={{ marginTop: 0 }}>
        <p role="status">{statusSummary}</p>
        <div className="setting-row-right">
          {visualChatEnabled !== null && (
            <span
              className="settings-pill"
              data-tone={visualChatEnabled ? 'positive' : undefined}
              title="可在「设置 → 采集与设备 → 工作窗口与规则」中切换视觉问答原件授权"
            >
              {visualChatEnabled ? '视觉问答原件：已开启' : '视觉问答：仅文字摘要'}
            </span>
          )}
          {viewSection === 'builtin' && active === 'external' && (
            <button type="button" className="btn-primary" disabled={!!waiting}
              onClick={() => void choose('builtin_pi', null)}>切换为内置对话助手</button>
          )}
          {viewSection === 'builtin' && active === 'builtin' && onSwitchSection && (
            <button type="button" className="btn-secondary" onClick={() => onSwitchSection('external')}>管理外部代理 →</button>
          )}
          {viewSection === 'external' && active === 'builtin' && onSwitchSection && (
            <button type="button" className="btn-secondary" onClick={() => onSwitchSection('builtin')}>配置内置模型 →</button>
          )}
        </div>
      </div>
      {(error || readError) && <div style={{ marginTop: 10 }}><InlineAlert message={error || readError}/></div>}
    </section>}
    {displayed === 'builtin' ? (
      <div className="settings-landing" data-settings-target="builtin_llm" tabIndex={-1}>{children}</div>
    ) : (
      <div className="settings-landing" data-settings-target="external_agents" tabIndex={-1}>
      <section className="memory-settings" aria-labelledby="external-harness-title">
        <div className="settings-card-head">
         <div>
          <h3 id="external-harness-title">选择外部代理</h3>
          <p>检测本机已安装的外部代理配置（如 Codex、Antigravity CLI、Pi CLI 或 Hermes Agent）。</p>
         </div>
         <div className="setting-row-right">
          <button type="button" className="btn-secondary" disabled={!connected || !view?.runtime_ready || busy || !!waiting} onClick={() => void handleScan()}>
            {busy ? '正在检测…' : view?.snapshot ? '重新检测' : '检测已安装的代理'}
          </button>
          {busy && <button type="button" className="btn-ghost" onClick={() => void cancel()}>停止</button>}
         </div>
        </div>
        {hideModeSwitcher && (error || readError) && <div style={{ marginBottom: 10 }}><InlineAlert message={error || readError}/></div>}
        {view?.runtime_ready === false && <InlineAlert tone="warning" message="本机代理检测组件未就绪（请通过完整安装包启动，或开发时指定本地运行环境）。"/>}
        {scanError && <InlineAlert message={scanError}/>}
        <div className="external-agent-choice">{supportedHarnesses.map(renderHarness)}</div>
        <details className="settings-disclosure other-external-agents"><summary>其他外部代理检测状态</summary>
          <div className="external-agent-list">{otherModelHarnesses.map(renderHarness)}</div>
        </details>
      </section>
      {(active === 'external' || showAgentSettingsAlways) && <AgentSettingsPane connected={connected} agentName={activeName}
        selectionKey={`${choice?.backend ?? 'none'}:${agent?.selection.revision ?? 0}:${agent?.configuration_state ?? ''}:${agent?.ready ? '1' : '0'}`} refreshRevision={revision} onChanged={refreshPermission}/>}
      </div>
    )}
  </>;
}
