import type { BackupDistAction, BackupDistView } from './backupDistContracts';
import type { ChatAgentAction, ChatAgentView } from './bridge/chat';
import type { CoreDesktopAction, CoreDesktopView } from './bridge/coreTypes';
import type { ErgonomicsAction, ErgonomicsView } from './bridge/ergonomics';
import { rawInvokeRequest } from './bridge/invoke';
import type { PerceptionAction, PerceptionView } from './bridge/perception';
import type { UiControlAction, UiControlView } from './bridge/uiControl';
import type { WorkspaceAction, WorkspaceView } from './features/chat/workspaceContracts';
import type { ReportAction, ReportView } from './features/reports/contracts';
import type { KbAction, KbView } from './kbContracts';

export * from './bridge/invoke';
export * from './bridge/backupDist';
export * from './bridge/kb';
export * from './bridge/perception';
export * from './bridge/ergonomics';
export * from './bridge/uiControl';
export * from './bridge/coreTypes';
export * from './bridge/chat';
export * from './features/settings/piContracts';

export type Action =
  | BackupDistAction
  | WorkspaceAction
  | KbAction
  | PerceptionAction
  | ErgonomicsAction
  | UiControlAction
  | ReportAction
  | CoreDesktopAction
  | ChatAgentAction;

export type View =
  | BackupDistView
  | WorkspaceView
  | KbView
  | PerceptionView
  | ErgonomicsView
  | UiControlView
  | ReportView
  | CoreDesktopView
  | ChatAgentView;

export function request(action: Action, requestId = crypto.randomUUID()): Promise<View> {
  return rawInvokeRequest<View>(action, requestId);
}
