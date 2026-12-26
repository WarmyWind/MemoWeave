import { useCallback, useEffect, useRef, useState } from 'react';
import { toast } from 'sonner';
import { request, type SavedChatSession } from '../bridge';
import { subscribeStateChange } from '../lib/useEventSync';
import { chatBackgroundStore } from '../features/chat/chatBackgroundStore';

export interface SelectedSessionRequest {
  nonce: number;
  session: SavedChatSession;
}

export function useSavedChatSessions(connected: boolean) {
  const [sessions, setSessions] = useState<SavedChatSession[]>([]);
  const [activeSessionId, setActiveSessionId] = useState<string>('');
  const [selectedSessionRequest, setSelectedSessionRequest] = useState<SelectedSessionRequest | null>(null);
  const [newChatRequest, setNewChatRequest] = useState<{ nonce: number; silent: boolean }>({ nonce: 0, silent: false });

  const aliveRef = useRef(true);
  const sessionsRef = useRef(sessions);
  const activeSessionIdRef = useRef(activeSessionId);
  sessionsRef.current = sessions;
  activeSessionIdRef.current = activeSessionId;

  const refreshSessions = useCallback(async () => {
    try {
      const v = await request({ kind: 'list_chat_sessions' });
      if (aliveRef.current && v.kind === 'chat_sessions') {
        setSessions(v.sessions);
      }
    } catch {
      // non-fatal
    }
  }, []);

  useEffect(() => {
    aliveRef.current = true;
    if (!connected) return () => { aliveRef.current = false; };
    void refreshSessions();
    const unsub = subscribeStateChange(['agent', 'data'], () => {
      void refreshSessions();
    });
    return () => {
      aliveRef.current = false;
      unsub();
    };
  }, [connected, refreshSessions]);

  const onNewChat = useCallback((options?: { silent?: boolean }) => {
    setSelectedSessionRequest(null);
    setActiveSessionId('');
    setNewChatRequest(cur => ({ nonce: cur.nonce + 1, silent: Boolean(options?.silent) }));
  }, []);

  const onClearSelectedSession = useCallback(() => {
    setSelectedSessionRequest(null);
    setActiveSessionId('');
  }, []);

  const onSelectSession = useCallback((session: SavedChatSession) => {
    setActiveSessionId(session.id);
    setSelectedSessionRequest({ nonce: Date.now(), session });
  }, []);

  const onDeleteSession = useCallback(async (sessionId: string) => {
    const backup = sessionsRef.current.find(s => s.id === sessionId);
    chatBackgroundStore.deleteSession(sessionId);
    try {
      const v = await request({ kind: 'delete_chat_session', session_id: sessionId });
      if (!aliveRef.current || v.kind !== 'chat_sessions') return;
      setSessions(v.sessions);
      if (activeSessionIdRef.current === sessionId) {
        setSelectedSessionRequest(null);
        setActiveSessionId('');
        setNewChatRequest(cur => ({ nonce: cur.nonce + 1, silent: true }));
      }
      if (backup) {
        toast('已删除对话', {
          duration: 5000,
          action: {
            label: '撤销',
            onClick: () => {
              void request({ kind: 'save_chat_session', session: backup }).then(res => {
                if (aliveRef.current && res.kind === 'chat_sessions') {
                  setSessions(res.sessions);
                }
              });
            },
          },
        });
      }
    } catch (e) {
      toast.error((e as Error).message || '删除对话失败');
    }
  }, []);

  const onRenameSession = useCallback(async (session: SavedChatSession, nextTitle: string) => {
    const trimmed = nextTitle.trim();
    if (!trimmed || trimmed === session.title) return;
    const updated: SavedChatSession = {
      ...session,
      title: trimmed.slice(0, 80),
      custom_title: true,
    };
    try {
      const v = await request({ kind: 'save_chat_session', session: updated });
      if (!aliveRef.current || v.kind !== 'chat_sessions') return;
      setSessions(v.sessions);
      chatBackgroundStore.syncSavedSessionsMetadata(v.sessions);
      setSelectedSessionRequest(cur =>
        cur && cur.session.id === updated.id ? { ...cur, session: updated } : cur,
      );
      toast.success('对话标题已更新');
    } catch (e) {
      toast.error((e as Error).message || '重命名对话失败');
    }
  }, []);

  const onTogglePinSession = useCallback(async (session: SavedChatSession) => {
    const updated: SavedChatSession = { ...session, pinned: !session.pinned };
    try {
      const v = await request({ kind: 'save_chat_session', session: updated });
      if (aliveRef.current && v.kind === 'chat_sessions') {
        setSessions(v.sessions);
        chatBackgroundStore.syncSavedSessionsMetadata(v.sessions);
      }
    } catch (e) {
      toast.error((e as Error).message || '更新置顶状态失败');
    }
  }, []);

  const onSessionsSynced = useCallback((next: SavedChatSession[]) => {
    if (aliveRef.current) setSessions(next);
  }, []);

  return {
    sessions,
    activeSessionId,
    selectedSessionRequest,
    newChatNonce: newChatRequest.nonce,
    newChatSilent: newChatRequest.silent,
    refreshSessions,
    onNewChat,
    onClearSelectedSession,
    onSelectSession,
    onDeleteSession,
    onRenameSession,
    onTogglePinSession,
    onActiveSessionChange: setActiveSessionId,
    onSessionsSynced,
  };
}
