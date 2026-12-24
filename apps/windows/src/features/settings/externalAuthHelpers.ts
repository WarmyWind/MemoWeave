import type { AgentSettings, ExternalAgent, ExternalAuthStatus } from '../../bridge';

export interface ExternalAuthPill {
  status: 'expired' | 'missing';
  label: string;
  tone: 'warning' | 'neutral';
  hint: string;
  reauthCommand: string;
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
