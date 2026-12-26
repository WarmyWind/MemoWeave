import type { AgentSettings, CodexBinding, ExternalAgent, ExternalAuthStatus } from '../../bridge';

export interface ExternalAuthPill {
  status: 'expired' | 'missing';
  label: string;
  tone: 'warning' | 'neutral';
  hint: string;
  reauthCommand: string;
}

export interface ExternalReauthAction {
  visible: boolean;
  label: '重新登录' | '去登录';
  emphasis: 'warning' | 'secondary' | 'subtle';
  reauthCommand: string;
  title: string;
}

const DEFAULT_REAUTH_COMMANDS: Record<string, string> = {
  pi: 'pi auth login google-ai-ultra',
  hermes: 'hermes login',
  codex: 'codex login',
  agy: 'agy login',
};

const DEFAULT_AUTH_HINTS: Record<string, string> = {
  pi: '可点击右侧「去登录」完成授权后切换使用。',
  hermes: '可点击右侧「去登录」完成授权后切换使用。',
  codex: '可点击右侧「去登录」完成授权后切换使用。',
  agy: '可点击右侧「去登录」完成授权后切换使用。',
};

export function resolveExternalAuthPill(
  agentId: string,
  agent?: Pick<ExternalAgent, 'auth_status' | 'auth_hint' | 'reauth_command' | 'code' | 'installed'>,
  settingsFallback?: Pick<AgentSettings, 'auth_status' | 'auth_hint' | 'reauth_command'> | null,
): ExternalAuthPill | null {
  const rawStatus: ExternalAuthStatus | undefined =
    agent?.auth_status ??
    settingsFallback?.auth_status ??
    (agent?.code === 'missing_authentication' ? 'missing' : undefined);

  if (rawStatus !== 'expired' && rawStatus !== 'missing') {
    return null;
  }

  const reauthCommand =
    agent?.reauth_command?.trim() ||
    settingsFallback?.reauth_command?.trim() ||
    DEFAULT_REAUTH_COMMANDS[agentId] ||
    '';

  const hint =
    agent?.auth_hint?.trim() ||
    settingsFallback?.auth_hint?.trim() ||
    DEFAULT_AUTH_HINTS[agentId] ||
    '可点击右侧「去登录」完成授权后切换使用。';

  return {
    status: rawStatus,
    label: rawStatus === 'expired' ? '登录已过期' : '待登录',
    tone: rawStatus === 'expired' ? 'warning' : 'neutral',
    hint,
    reauthCommand,
  };
}

/**
 * Always-accessible re-authentication button resolver for detected external CLI agents.
 * Even when a CLI agent currently scans as installed/connected (`authPill === null`),
 * users must still have a one-click way to re-login or switch accounts after a runtime
 * auth failure (rendered as a calm subtle action when healthy, or prominent when expired/missing).
 */
export function resolveExternalReauthAction(
  agentId: string,
  agent?: Pick<ExternalAgent, 'installed' | 'code' | 'readonly_query' | 'reauth_command'> | null,
  activeBinding?: Pick<CodexBinding, 'executable_sha256'> | null,
  authPill?: ExternalAuthPill | null,
): ExternalReauthAction | null {
  const defaultCmd = DEFAULT_REAUTH_COMMANDS[agentId];
  if (!defaultCmd && !authPill?.reauthCommand && !agent?.reauth_command) {
    return null;
  }

  const isDetected = Boolean(
    authPill ||
    activeBinding ||
    agent?.installed ||
    agent?.readonly_query ||
    (agent && agent.code && agent.code !== 'not_installed'),
  );
  if (!isDetected) {
    return null;
  }

  const reauthCommand =
    authPill?.reauthCommand?.trim() ||
    agent?.reauth_command?.trim() ||
    defaultCmd ||
    '';

  if (authPill?.status === 'expired' || agent?.code === 'metadata_probe_failed') {
    return {
      visible: true,
      label: '重新登录',
      emphasis: 'warning',
      reauthCommand,
      title: reauthCommand ? `打开终端重新登录（运行 ${reauthCommand}）` : '打开终端重新登录',
    };
  }

  if (authPill?.status === 'missing') {
    return {
      visible: true,
      label: '去登录',
      emphasis: 'secondary',
      reauthCommand,
      title: reauthCommand ? `打开终端完成登录授权（运行 ${reauthCommand}）` : '打开终端完成登录授权',
    };
  }

  return {
    visible: true,
    label: '重新登录',
    emphasis: 'subtle',
    reauthCommand,
    title: reauthCommand
      ? `打开终端重新登录或切换账号（运行 ${reauthCommand}）`
      : '打开终端重新登录或切换账号',
  };
}

export interface ActiveAgentBannerState {
  summary: string;
  isWarning: boolean;
}

/**
 * Compute the top status summary banner for ExternalAgentsPane so it NEVER
 * contradicts an expired/missing auth pill shown on the active agent card below.
 */
export function resolveActiveAgentBannerState(params: {
  waiting: boolean;
  connected: boolean;
  hasAgent: boolean;
  active: 'builtin' | 'external';
  current: string;
  agentReady: boolean;
  configurationState?: string | null;
  builtinProbeFailed: boolean;
  activeAuthPill: ExternalAuthPill | null;
}): ActiveAgentBannerState {
  const {
    waiting,
    connected,
    hasAgent,
    active,
    current,
    agentReady,
    configurationState,
    builtinProbeFailed,
    activeAuthPill,
  } = params;

  if (waiting) {
    return { summary: '正在核对并切换代理…', isWarning: false };
  }
  if (!hasAgent) {
    return {
      summary: connected ? '正在读取会话代理…' : '工作服务尚未连接',
      isWarning: false,
    };
  }
  if (active === 'builtin' && builtinProbeFailed) {
    return {
      summary: `当前生效：${current} · 连接测试未通过，请核对下方模型配置`,
      isWarning: true,
    };
  }
  if (active === 'external' && activeAuthPill?.status === 'expired') {
    return {
      summary: `当前生效：${current} · 登录已过期（点击下方「重新登录」）`,
      isWarning: true,
    };
  }
  if (active === 'external' && activeAuthPill?.status === 'missing') {
    return {
      summary: `当前生效：${current} · 待完成登录授权（点击下方「去登录」）`,
      isWarning: true,
    };
  }
  if (active === 'external' && configurationState === 'checking') {
    return {
      summary: `当前生效：${current} · 正在核对连接…`,
      isWarning: false,
    };
  }
  return {
    summary: `当前生效：${current} · ${agentReady ? '已就绪' : active === 'builtin' ? '待配置模型' : '待核对连接或问答权限'}`,
    isWarning: false,
  };
}
