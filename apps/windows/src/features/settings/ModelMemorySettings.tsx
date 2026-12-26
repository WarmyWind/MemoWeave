import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import {
  request,
  type AgentSelection,
  type AgentSettings,
  type ExternalBackend,
  type LlmSettings,
  type View,
} from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { UiSwitch } from '../../components/ui/Switch';
import { humanizeUiError } from '../../lib/humanizeUiError';
import { subscribeStateChange } from '../../lib/useEventSync';
import { harnessLabel } from './harnesses';

export interface ModelMemoryPermissionsState {
  llm: LlmSettings | null;
  related: Extract<View, { kind: 'builtin_memory_consent' }> | null;
  imports: Extract<View, { kind: 'import_memory_settings' }> | null;
  agentSelection: Extract<View, { kind: 'agent_selection' }> | null;
  agentSettings: AgentSettings | null;
}

export interface ResolvedConnectedEngine {
  mode: 'external' | 'builtin' | 'none';
  label: string;
  agentName: string;
  backendId: ExternalBackend | 'builtin_pi' | null;
  hasBuiltinModel: boolean;
  hasExternalAgent: boolean;
}

export function resolveConnectedModelMemoryEngine(
  state: ModelMemoryPermissionsState | null | undefined,
  scope: 'auto' | 'builtin' = 'auto',
): ResolvedConnectedEngine {
  if (!state) {
    return {
      mode: 'none',
      label: '',
      agentName: '',
      backendId: null,
      hasBuiltinModel: false,
      hasExternalAgent: false,
    };
  }
  const hasBuiltinModel = Boolean(state.llm?.choice);
  const selChoice: AgentSelection['choice'] | undefined = state.agentSelection?.selection?.choice;
  const externalChoice = selChoice && selChoice.backend !== 'builtin_pi' ? selChoice : null;
  const isExternalSelected = Boolean(externalChoice);
  const settingsBackend = state.agentSettings?.harness_id;
  const externalBackendId: ExternalBackend | null = externalChoice
    ? externalChoice.backend
    : settingsBackend && state.agentSettings?.configured
      ? settingsBackend
      : null;

  const hasExternalAgent = Boolean(
    scope !== 'builtin' &&
      externalBackendId &&
      (state.agentSelection?.ready ||
        state.agentSettings?.configured ||
        state.agentSettings?.enabled ||
        Boolean(externalChoice?.binding)),
  );

  if (scope !== 'builtin' && hasExternalAgent && externalBackendId && (isExternalSelected || !hasBuiltinModel)) {
    const agentName = harnessLabel(externalBackendId);
    const modelName =
      state.agentSettings?.model ||
      externalChoice?.binding?.model ||
      state.agentSettings?.provider ||
      externalChoice?.binding?.provider ||
      '';
    const label = modelName ? `${agentName} · ${modelName}` : agentName;
    return {
      mode: 'external',
      label,
      agentName,
      backendId: externalBackendId,
      hasBuiltinModel,
      hasExternalAgent: true,
    };
  }

  if (hasBuiltinModel && state.llm?.choice) {
    const modelName = state.llm.choice.model || state.llm.choice.provider;
    const isLocal = state.llm.choice.route === 'loopback';
    const label = isLocal ? `本机模型 · ${modelName}` : `内置模型 · ${modelName}`;
    return {
      mode: 'builtin',
      label,
      agentName: isLocal ? '本机模型' : '内置模型',
      backendId: 'builtin_pi',
      hasBuiltinModel: true,
      hasExternalAgent,
    };
  }

  return {
    mode: 'none',
    label: '',
    agentName: '',
    backendId: null,
    hasBuiltinModel: false,
    hasExternalAgent: false,
  };
}

type Props = {
  connected: boolean;
  memoryEnabled: boolean;
  refreshRevision: number;
  expectedModelRevision?: number;
  disabled?: boolean;
  scope?: 'auto' | 'builtin';
  context?: 'onboarding' | 'settings';
  initialState?: ModelMemoryPermissionsState | null;
  onChanged: () => void | Promise<void>;
  onOpenMemory?: () => void;
  onOpenModel?: () => void;
};

async function readPermissions(): Promise<ModelMemoryPermissionsState> {
  const [model, related, imports, agentSel, agentSet] = await Promise.all([
    request({ kind: 'get_llm_settings' }).catch(() => null),
    request({ kind: 'get_builtin_memory_consent' }).catch(() => null),
    request({ kind: 'get_import_memory_settings' }).catch(() => null),
    request({ kind: 'get_agent_selection' }).catch(() => null),
    request({ kind: 'get_agent_settings' }).catch(() => null),
  ]);

  const llm = model && model.kind === 'llm_settings' ? model.settings : null;
  const relView = related && related.kind === 'builtin_memory_consent' ? related : null;
  const impView = imports && imports.kind === 'import_memory_settings' ? imports : null;
  const selView = agentSel && agentSel.kind === 'agent_selection' ? agentSel : null;
  const setView = agentSet && agentSet.kind === 'agent_settings' ? agentSet.settings : null;

  if (!llm && !selView && !setView) {
    throw new Error('暂无法读取模型与记忆授权状态，请稍后刷新重试。');
  }
  if (llm && impView && llm.revision !== impView.model_revision) {
    throw new Error('模型配置已更新，请刷新已保存的模型和记忆授权。');
  }
  return {
    llm,
    related: relView,
    imports: impView,
    agentSelection: selView,
    agentSettings: setView,
  };
}

export function ModelMemorySettings({
  connected,
  memoryEnabled,
  refreshRevision,
  expectedModelRevision,
  disabled,
  scope = 'auto',
  context = 'settings',
  initialState,
  onChanged,
  onOpenMemory,
  onOpenModel,
}: Props) {
  const [value, setValue] = useState<ModelMemoryPermissionsState | null | undefined>(initialState);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const aliveRef = useRef(true);

  const load = useCallback(async () => {
    if (!connected || !memoryEnabled) return;
    setError('');
    try {
      const next = await readPermissions();
      if (aliveRef.current) setValue(next);
    } catch (e) {
      if (aliveRef.current) {
        setError(humanizeUiError(e, '无法读取模型与记忆授权，请稍后重试。'));
      }
    }
  }, [connected, memoryEnabled]);

  useEffect(() => {
    aliveRef.current = true;
    if (initialState !== undefined) {
      setValue(initialState);
      return () => {
        aliveRef.current = false;
      };
    }
    setValue(undefined);
    setError('');
    if (connected && memoryEnabled) {
      void load();
      const unsub = subscribeStateChange(['agent', 'llm', 'memory'], () => void load());
      return () => {
        aliveRef.current = false;
        unsub();
      };
    }
    return () => {
      aliveRef.current = false;
    };
  }, [connected, memoryEnabled, refreshRevision, expectedModelRevision, initialState, load]);

  async function changeBuiltin(permission: 'related' | 'imports', enabled: boolean) {
    if (!value?.imports || !memoryEnabled || disabled || saving) return;
    setSaving(true);
    setError('');
    try {
      const memory = await request({ kind: 'get_memory_settings' });
      if (memory.kind !== 'memory_settings' || !memory.settings.enabled) {
        throw new Error('请先开启本机工作记忆。');
      }
      const consent = {
        enabled,
        expected_policy: memory.settings.policy_revision,
        expected_model_revision: value.imports.model_revision,
      };
      const view = await request(
        permission === 'related'
          ? { kind: 'set_builtin_memory_consent', ...consent }
          : { kind: 'set_import_memory_settings', ...consent },
      );
      if (view.kind === 'builtin_memory_consent') {
        setValue(current => (current ? { ...current, related: view } : current));
      } else if (view.kind === 'import_memory_settings') {
        setValue(current => (current ? { ...current, imports: view } : current));
      } else {
        throw new Error('记忆授权回执无法核对，请刷新后重试。');
      }
      await onChanged();
    } catch (e) {
      setError(humanizeUiError(e, '更新模型记忆授权失败，请稍后重试。'));
    } finally {
      if (aliveRef.current) setSaving(false);
    }
  }

  async function changeExternal(permission: 'dialog' | 'background', enabled: boolean) {
    if (!value?.agentSettings || !memoryEnabled || disabled || saving) return;
    setSaving(true);
    setError('');
    try {
      let latest = value.agentSettings;
      if (permission === 'background' && enabled) {
        if (!latest.memory_enabled) {
          const mem = await request({ kind: 'get_memory_settings' });
          if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
            await request({
              kind: 'set_memory_settings',
              enabled: true,
              expected_policy: mem.settings.policy_revision,
            });
          }
          const refreshed = await request({ kind: 'get_agent_settings' });
          if (refreshed.kind === 'agent_settings') latest = refreshed.settings;
        }
        // Enabling background memory access requires external agent dialog authorization first;
        // perform both sequentially with refreshed policy_revision so 1 click always works.
        if (!latest.enabled) {
          const enabledRes = await request({
            kind: 'set_agent_settings',
            enabled: true,
            expected_policy: latest.policy_revision,
          });
          if (enabledRes.kind !== 'agent_settings') {
            throw new Error('代理对话授权回执无法核对，请刷新后重试。');
          }
          latest = enabledRes.settings;
        }
      }

      const view = await request(
        permission === 'dialog'
          ? { kind: 'set_agent_settings', enabled, expected_policy: latest.policy_revision }
          : { kind: 'set_agent_background', enabled, expected_policy: latest.policy_revision },
      );
      if (view.kind !== 'agent_settings') {
        throw new Error('外部代理记忆授权回执无法核对，请刷新后重试。');
      }
      if (aliveRef.current) {
        setValue(current => (current ? { ...current, agentSettings: view.settings } : current));
      }
      await onChanged();
      toast.success(
        permission === 'background'
          ? enabled
            ? '已允许读取本机记忆与导入资料'
            : '已关闭长期记忆读取授权'
          : enabled
            ? `已开启 ${engine.agentName} 对话`
            : `已关闭 ${engine.agentName} 对话`,
      );
    } catch (e) {
      const msg = humanizeUiError(e, '更新代理记忆授权失败，请稍后重试。');
      if (aliveRef.current) setError(msg);
      const refreshed = await request({ kind: 'get_agent_settings' }).catch(() => null);
      if (aliveRef.current && refreshed?.kind === 'agent_settings') {
        setValue(current => (current ? { ...current, agentSettings: refreshed.settings } : current));
      }
    } finally {
      if (aliveRef.current) setSaving(false);
    }
  }

  const engine = resolveConnectedModelMemoryEngine(value, scope);
  const builtinLocked =
    disabled ||
    saving ||
    !connected ||
    (expectedModelRevision !== undefined && expectedModelRevision !== value?.imports?.model_revision);
  const externalLocked = disabled || saving || !connected || !value?.agentSettings;

  return (
    <section className="model-memory-settings" aria-labelledby="model-memory-title" data-testid="model-memory-settings">
      <h3 id="model-memory-title">模型与记忆授权</h3>
      {!memoryEnabled ? (
        <div className="settings-group-card">
          <div className="setting-row-block">
            <div>
              <strong>工作记忆未开启</strong>
              <small>开启工作记忆后可分别授权模型访问权限。</small>
            </div>
            {onOpenMemory && (
              <button type="button" className="btn-ghost" onClick={onOpenMemory}>
                前往开启
              </button>
            )}
          </div>
        </div>
      ) : value === undefined ? (
        !error && (
          <p className="muted" role="status">
            正在读取记忆授权…
          </p>
        )
      ) : engine.mode === 'none' ? (
        <div className="settings-group-card" data-testid="model-memory-unconfigured">
          <div className="setting-row-block">
            <div>
              <strong>{scope === 'builtin' ? '尚未保存内置模型' : '尚未连接 AI 模型'}</strong>
              <small>
                {scope === 'builtin'
                  ? '先保存上方内置模型连接配置，再选择该模型的记忆访问授权。'
                  : '可先连接外部代理（如 Pi CLI / Codex）或保存内置模型配置，再选择记忆授权；暂不连接也可先正常导入资料。'}
              </small>
            </div>
            {onOpenModel && (
              <button type="button" className="btn-ghost" onClick={onOpenModel}>
                配置模型
              </button>
            )}
          </div>
        </div>
      ) : (
        <div className="settings-group-card" data-testid="model-memory-authorized-card">
          <div className="setting-row-block" data-testid="model-memory-connected-engine">
            <div>
              <strong>
                已连接 {engine.label}
              </strong>
              <small>
                {engine.mode === 'external'
                  ? context === 'onboarding'
                    ? `已复用第 1 步连接的本机 ${engine.agentName}，可直接开启下方对话与工作记忆读取授权。`
                    : `已连接本机 ${engine.agentName}，可直接管理下方对话与工作记忆读取授权。`
                  : '已识别当前已保存的模型连接，可按需开启长期记忆问答与后台资料整理授权。'}
              </small>
            </div>
            <div className="setting-row-right">
              <span className="settings-pill" data-tone="positive">已连接</span>
              {onOpenModel && (
                <button type="button" className="btn-ghost" onClick={onOpenModel}>
                  切换模型
                </button>
              )}
            </div>
          </div>

          {engine.mode === 'external' && value?.agentSettings && (
            <>
              <div className="setting-row-block" data-testid="model-memory-external-dialog-row">
                <div>
                  <strong>启用 {engine.agentName} 对话</strong>
                  <small>允许通过本机 {engine.agentName} 进行工作问答、深度梳理与文档分析。</small>
                </div>
                <UiSwitch
                  checked={Boolean(value.agentSettings.enabled)}
                  onCheckedChange={checked => void changeExternal('dialog', checked)}
                  disabled={externalLocked}
                  ariaLabel={`启用 ${engine.agentName} 对话`}
                />
              </div>
              <div className="setting-row-block" data-testid="model-memory-external-memory-row">
                <div>
                  <strong>允许 {engine.agentName} 读取本机记忆与导入资料</strong>
                  <small>开启后，对话问答与 AI 深度梳理将自动检索已导入文件夹与长期工作记忆，随时可关闭。</small>
                </div>
                <UiSwitch
                  checked={Boolean(value.agentSettings.background_enabled)}
                  onCheckedChange={checked => void changeExternal('background', checked)}
                  disabled={externalLocked}
                  ariaLabel={`允许 ${engine.agentName} 读取本机记忆与导入资料`}
                />
              </div>
            </>
          )}

          {engine.mode === 'builtin' && value?.related && value.imports && (
            <>
              {value.related.requires_external && (
                <div className="setting-row-block">
                  <div>
                    <strong>允许此模型使用相关长期记忆</strong>
                    <small>对话和手动分析按本轮范围发送已授权片段。</small>
                  </div>
                  <UiSwitch
                    checked={value.related.enabled}
                    onCheckedChange={checked => void changeBuiltin('related', checked)}
                    disabled={builtinLocked}
                    ariaLabel="允许此模型使用相关长期记忆"
                  />
                </div>
              )}
              <div className="setting-row-block">
                <div>
                  <strong>自动整理导入资料</strong>
                  <small>
                    {value.imports.requires_external
                      ? '在后台把已加入的资料文字发送给当前模型，整理带来源的记忆候选。'
                      : '在后台使用当前模型整理已加入的资料，保留可核对的来源。'}
                    更换模型后需重新开启。
                  </small>
                </div>
                <UiSwitch
                  checked={value.imports.enabled}
                  onCheckedChange={checked => void changeBuiltin('imports', checked)}
                  disabled={builtinLocked}
                  ariaLabel="自动整理导入资料"
                />
              </div>
            </>
          )}
        </div>
      )}
      {error && (
        <div style={{ marginTop: 8 }}>
          <InlineAlert tone="warning" message={error} onDismiss={() => setError('')} />
        </div>
      )}
    </section>
  );
}
