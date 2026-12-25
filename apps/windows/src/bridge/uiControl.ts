import { BridgeError, rawInvokeRequest } from './invoke';

export type UiThemeMode = 'light' | 'dark' | 'system';
export type UiControlShape = 'stacked' | 'cut' | 'round';

export interface UiPreferences {
  mode: UiThemeMode;
  shape: UiControlShape;
  primary: string;
  secondary: string;
  font_size_px: number;
}

export interface LocalMcpStatus {
  enabled: boolean;
  running: boolean;
  bind_url?: string;
  discovery_path: string;
  token_hint?: string;
  python_path?: string;
  mcp_script_path?: string;
  capabilities?: string[];
  resource_count?: number;
  prompt_count?: number;
}

export type UiControlAction =
  | { kind: 'get_ui_preferences' }
  | { kind: 'save_ui_preferences'; preferences: UiPreferences }
  | { kind: 'get_local_mcp_status' }
  | { kind: 'set_local_mcp_enabled'; enabled: boolean };

export type UiControlView =
  | { kind: 'ui_preferences'; preferences: UiPreferences }
  | ({ kind: 'local_mcp_status' } & LocalMcpStatus);

export async function getUiPreferences(): Promise<UiPreferences> {
  const v = await rawInvokeRequest<UiControlView>({ kind: 'get_ui_preferences' });
  if (v.kind !== 'ui_preferences') throw new BridgeError('unexpected_view', '无法读取界面外观偏好。');
  return v.preferences;
}

export async function saveUiPreferences(preferences: UiPreferences): Promise<UiPreferences> {
  const v = await rawInvokeRequest<UiControlView>({ kind: 'save_ui_preferences', preferences });
  if (v.kind !== 'ui_preferences') throw new BridgeError('unexpected_view', '保存界面外观偏好失败。');
  return v.preferences;
}

export async function getLocalMcpStatus(): Promise<LocalMcpStatus> {
  const v = await rawInvokeRequest<UiControlView>({ kind: 'get_local_mcp_status' });
  if (v.kind !== 'local_mcp_status') throw new BridgeError('unexpected_view', '无法读取本地 MCP 控制服务状态。');
  return {
    enabled: v.enabled,
    running: v.running,
    bind_url: v.bind_url,
    discovery_path: v.discovery_path,
    token_hint: v.token_hint,
    python_path: v.python_path,
    mcp_script_path: v.mcp_script_path,
    capabilities: v.capabilities,
  };
}

export async function setLocalMcpEnabled(enabled: boolean): Promise<LocalMcpStatus> {
  const v = await rawInvokeRequest<UiControlView>({ kind: 'set_local_mcp_enabled', enabled });
  if (v.kind !== 'local_mcp_status') throw new BridgeError('unexpected_view', '更新本地 MCP 控制服务开关失败。');
  return {
    enabled: v.enabled,
    running: v.running,
    bind_url: v.bind_url,
    discovery_path: v.discovery_path,
    token_hint: v.token_hint,
    python_path: v.python_path,
    mcp_script_path: v.mcp_script_path,
    capabilities: v.capabilities,
  };
}
