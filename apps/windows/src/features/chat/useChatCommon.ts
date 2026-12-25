import { useEffect, type Dispatch, type RefObject, type SetStateAction } from 'react';
import { toast } from 'sonner';
import { request, type SavedChatSession } from '../../bridge';
import { executeAppControl } from './appControlExec';
import { parseAppControlIntent } from './appControlRouter';
import type { AppControlHost } from './appControlTypes';
import { buildMemoryDisabledCard, isMemoryDisabledError, isWorkspaceHandledView } from './chatComposerHelpers';
import type { LocalCardTurn } from './chatStorage';
import type { WorkspaceResult } from './workspaceContracts';

export function useChatGlobalShortcuts({
  active,
  canStop,
  onNew,
  onStop,
}: {
  active: boolean;
  canStop: boolean;
  onNew: () => void;
  onStop: () => void;
}) {
  useEffect(() => {
    if (!active) return;
    function onKey(e: KeyboardEvent) {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && !e.isComposing && e.key.toLowerCase() === 'n') {
        if (e.defaultPrevented) return;
        e.preventDefault();
        onNew();
        return;
      }
      if (e.key === 'Escape' && !e.defaultPrevented && canStop) {
        e.preventDefault();
        onStop();
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [active, canStop, onNew, onStop]);
}

export function useChatSessionActions({
  aliveRef,
  savedSessionsRef,
  setSavedSessions,
  setError,
  onAfterDelete,
  onAfterRename,
}: {
  aliveRef: RefObject<boolean>;
  savedSessionsRef: RefObject<SavedChatSession[]>;
  setSavedSessions: Dispatch<SetStateAction<SavedChatSession[]>>;
  setError: (msg: string) => void;
  onAfterDelete?: (targetId: string) => void;
  onAfterRename?: (updated: SavedChatSession) => void;
}) {
  async function deleteSavedSession(targetId: string) {
    const backup = savedSessionsRef.current.find(s => s.id === targetId);
    try {
      const v = await request({ kind: 'delete_chat_session', session_id: targetId });
      if (aliveRef.current && v.kind === 'chat_sessions') {
        setSavedSessions(v.sessions);
        onAfterDelete?.(targetId);
        if (backup) {
          toast('已删除会话', {
            duration: 5000,
            action: {
              label: '撤销',
              onClick: () => {
                void request({ kind: 'save_chat_session', session: backup }).then(res => {
                  if (aliveRef.current && res.kind === 'chat_sessions') setSavedSessions(res.sessions);
                });
              },
            },
          });
        }
      }
    } catch (e) {
      if (aliveRef.current) setError((e as Error).message);
    }
  }

  async function renameSavedSession(session: SavedChatSession, nextTitle: string) {
    const updated: SavedChatSession = { ...session, title: nextTitle.slice(0, 80), custom_title: true };
    try {
      const v = await request({ kind: 'save_chat_session', session: updated });
      if (aliveRef.current && v.kind === 'chat_sessions') {
        setSavedSessions(v.sessions);
        onAfterRename?.(updated);
        toast.success('会话名称已更新');
      }
    } catch (e) {
      if (aliveRef.current) setError((e as Error).message);
    }
  }

  async function togglePinSession(session: SavedChatSession) {
    const updated: SavedChatSession = { ...session, pinned: !session.pinned };
    try {
      const v = await request({ kind: 'save_chat_session', session: updated });
      if (aliveRef.current && v.kind === 'chat_sessions') setSavedSessions(v.sessions);
    } catch (e) {
      if (aliveRef.current) setError((e as Error).message);
    }
  }

  return { deleteSavedSession, renameSavedSession, togglePinSession };
}

export async function dispatchLocalChatCommand({
  question,
  eventId,
  createdAtMs,
  attachmentsCount = 0,
  requireWorkspaceRoute = false,
  appControlHost,
}: {
  question: string;
  eventId: string | null;
  createdAtMs: number;
  attachmentsCount?: number;
  requireWorkspaceRoute?: boolean;
  appControlHost: AppControlHost;
}): Promise<LocalCardTurn | null> {
  const appIntent = parseAppControlIntent(question);
  if (appIntent && (appIntent.kind === 'emergency_stop' || attachmentsCount === 0)) {
    const result = await executeAppControl(appIntent, appControlHost);
    return { id: crypto.randomUUID(), kind: 'app_control', question, card: result.card, createdAtMs };
  }
  if (attachmentsCount > 0) return null;
  try {
    const local = await request({ kind: 'run_workspace_command', text: question, event: eventId });
    if (isWorkspaceHandledView(local)) {
      return { id: crypto.randomUUID(), kind: 'workspace', question, view: local as WorkspaceResult, createdAtMs };
    }
    if (requireWorkspaceRoute && local.kind !== 'workspace_route') {
      throw Error('工作台回执无法核对。');
    }
    return null;
  } catch (wsErr) {
    if (isMemoryDisabledError(wsErr)) {
      return {
        id: crypto.randomUUID(),
        kind: 'app_control',
        question,
        createdAtMs,
        card: buildMemoryDisabledCard(question, (wsErr as Error)?.message ?? ''),
      };
    }
    throw wsErr;
  }
}
