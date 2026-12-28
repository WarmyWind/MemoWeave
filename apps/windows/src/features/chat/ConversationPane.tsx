import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { request, type AgentSelection, type AgentSettings, type Item, type LlmProbeResult, type SavedChatSession, type View } from '../../bridge';
import type { SelectedSessionRequest } from '../../app/useSavedChatSessions';
import { subscribeStateChange } from '../../lib/useEventSync';
import type { Appearance } from '../appearance/appearance';
import type { FolderImportTriggerRequest } from '../import/ConversationalFolderImportCard';
import { harnessLabel } from '../settings/harnesses';
import type { ModelSettingsTarget } from '../graph/weaveHelpers';
import type { AppControlHost } from './appControlTypes';
import type { GraphChatContextRequest } from './GraphContextCard';
import type { WorkspaceHandlers } from './WorkspaceResultCard';

const BuiltinChatPane = lazy(() => import('./BuiltinChatPane').then(m => ({ default: m.BuiltinChatPane })));
const ChatPane = lazy(() => import('./ChatPane').then(m => ({ default: m.ChatPane })));

type Props = {
  active: boolean;
  ready: boolean;
  quote: Item | null;
  onRemoveQuote: () => void;
  contextRevision: number;
  memoryReady: boolean;
  externalDraft?: { nonce: number; text: string } | null;
  onPreparationTask: (id: string) => void;
  onModelSettings: (target?: ModelSettingsTarget) => void;
  workspace: WorkspaceHandlers;
  appearance: Appearance;
  onAppearance: (next: Appearance) => void;
  onNavigate: (page: 'chat' | 'timeline' | 'graph' | 'people') => void;
  returnTrailLabel?: string | null;
  onReturnTrail?: () => void;
  onOpenEvent?: (eventId: string) => void;
  onOpenGraphNode?: (nodeId: string) => void;
  onDataChanged?: () => void;
  folderImportTrigger?: FolderImportTriggerRequest | null;
  onClearFolderImportTrigger?: () => void;
  audioAttributionOpenNonce?: number;
  graphChatContext?: GraphChatContextRequest | null;
  onClearGraphContext?: () => void;
  onReplayOnboarding: () => void;
  onRefreshStatus: () => Promise<void>;
  savedSessions?: SavedChatSession[];
  selectedSessionRequest?: SelectedSessionRequest | null;
  newChatNonce?: number;
  newChatSilent?: boolean;
  onClearSelectedSession?: () => void;
  onActiveSessionIdChange?: (sessionId: string) => void;
  onSessionsSynced?: (sessions: SavedChatSession[]) => void;
};

type AgentConnection = {
  agent: Extract<View, { kind: 'builtin_agent_status' }> | null;
  selection: Extract<View, { kind: 'agent_selection' }>;
  agentSettings: AgentSettings | null;
  probeFailed: boolean;
  probeError: LlmProbeResult | null;
};

export function selectionKey(selection: AgentSelection) {
  return selection.choice.backend;
}

export function ConversationPane(props: Props) {
  const [connection, setConnection] = useState<AgentConnection | null>(null);
  const [error, setError] = useState('');
  const [draft, setDraft] = useState<{ key: string; text: string } | null>(null);
  const [refreshNonce, setRefreshNonce] = useState(0);
  const fastPoll = useRef(false);
  const initialized = useRef(false);
  const prevBackendRef = useRef<string | null>(null);
  const clearedBeforeNonceRef = useRef(0);
  const selectedSessionNonceRef = useRef(props.selectedSessionRequest?.nonce ?? 0);
  selectedSessionNonceRef.current = props.selectedSessionRequest?.nonce ?? 0;
  const onClearSelectedSessionRef = useRef(props.onClearSelectedSession);
  onClearSelectedSessionRef.current = props.onClearSelectedSession;

  useEffect(() => {
    if (!props.externalDraft) return;
    const text = props.externalDraft.text;
    setDraft(current => ({ key: current?.key ?? 'pending', text }));
  }, [props.externalDraft?.nonce]);

  useEffect(() => {
    if (!props.newChatNonce) return;
    setDraft(current => (current ? { ...current, text: '' } : null));
  }, [props.newChatNonce]);

  useEffect(() => {
    if (!props.folderImportTrigger || props.folderImportTrigger.startFreshSession === false) return;
    setDraft(current => (current ? { ...current, text: '' } : null));
  }, [props.folderImportTrigger?.nonce, props.folderImportTrigger?.startFreshSession]);

  const refreshAgentSettings = useCallback(async () => {
    try {
      const res = await request({ kind: 'get_agent_settings' });
      if (res.kind === 'agent_settings') {
        setConnection(current => (current ? { ...current, agentSettings: res.settings } : current));
      }
    } catch {
      // ignore transient fetch errors
    }
  }, []);

  const triggerReload = useCallback(() => {
    setRefreshNonce(n => n + 1);
  }, []);

  const appControlHost = useMemo<AppControlHost>(
    () => ({
      appearance: props.appearance,
      onAppearance: props.onAppearance,
      onNavigate: props.onNavigate,
      onSettings: props.workspace.onSettings,
      onReplayOnboarding: props.onReplayOnboarding,
      onRefreshStatus: props.onRefreshStatus,
      onAgentSwitched: triggerReload,
      onOpenTask: props.onPreparationTask,
      onOpenReport: props.workspace.onOpenReport,
      onOpenObservation: props.workspace.onOpenObservation,
      onOpenObservations: props.workspace.onOpenObservations,
      onOpenEvent: props.onOpenEvent,
      onOpenGraphNode: props.onOpenGraphNode,
    }),
    [
      props.appearance,
      props.onAppearance,
      props.onNavigate,
      props.workspace,
      props.onReplayOnboarding,
      props.onRefreshStatus,
      triggerReload,
      props.onPreparationTask,
      props.onOpenEvent,
      props.onOpenGraphNode,
    ],
  );

  useEffect(() => {
    let alive = true;
    let inFlight = false;
    let rerunPending = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const scheduleNext = () => {
      if (!alive || inFlight || (!props.active && !fastPoll.current)) return;
      clearTimeout(timer);
      const delay = fastPoll.current ? 500 : 15000;
      timer = setTimeout(() => {
        timer = undefined;
        if (!alive) return;
        if (!document.hidden) void read();
        else {
          clearTimeout(timer);
          timer = setTimeout(() => {
            timer = undefined;
            if (alive) void read();
          }, 15000);
        }
      }, delay);
    };
    async function read() {
      if (!alive) return;
      if (inFlight) {
        rerunPending = true;
        return;
      }
      clearTimeout(timer);
      timer = undefined;
      inFlight = true;
      try {
        const choice = await request({ kind: 'get_agent_selection' });
        if (!alive) return;
        if (choice.kind !== 'agent_selection') throw Error('未能核对当前代理。');
        fastPoll.current = !!choice.switching || choice.configuration_state === 'checking';
        const key = selectionKey(choice.selection);
        if (prevBackendRef.current !== null && prevBackendRef.current !== key) {
          clearedBeforeNonceRef.current = Math.max(
            clearedBeforeNonceRef.current,
            selectedSessionNonceRef.current,
            Date.now(),
          );
          onClearSelectedSessionRef.current?.();
        }
        prevBackendRef.current = key;
        setDraft(current => (current?.key === key ? current : { key, text: current?.text ?? '' }));
        if (choice.selection.choice.backend === 'builtin_pi') {
          const [agent, probeView] = await Promise.all([
            request({ kind: 'get_builtin_agent_status' }),
            request({ kind: 'get_llm_probe_status' }).catch(() => null),
          ]);
          if (!alive) return;
          if (agent.kind !== 'builtin_agent_status') throw Error('未能核对模型连接。');
          const probeRes = probeView?.kind === 'llm_probe_status' ? probeView.result : null;
          const probeFailed = probeRes?.state === 'failed';
          setConnection({ agent, selection: choice, agentSettings: null, probeFailed, probeError: probeRes });
        } else {
          const settingsView = await request({ kind: 'get_agent_settings' }).catch(() => null);
          if (!alive) return;
          const agentSettings = settingsView?.kind === 'agent_settings' ? settingsView.settings : null;
          setConnection({ agent: null, selection: choice, agentSettings, probeFailed: false, probeError: null });
        }
        initialized.current = true;
        setError('');
      } catch (failure) {
        if (alive) setError((failure as Error).message);
      } finally {
        inFlight = false;
        if (alive) {
          if (rerunPending) {
            rerunPending = false;
            void read();
          } else {
            scheduleNext();
          }
        }
      }
    }
    const unsub = subscribeStateChange(['agent', 'data'], () => {
      clearTimeout(timer);
      timer = undefined;
      void read();
    });
    if (props.active || !initialized.current) void read();
    return () => {
      alive = false;
      clearTimeout(timer);
      timer = undefined;
      unsub();
    };
  }, [props.active, refreshNonce]);

  if (!connection) {
    return (
      <section className="dialogue" hidden={!props.active}>
        <p role="status" className="muted" style={{ padding: '28px' }}>{error || '正在读取当前代理设置…'}</p>
      </section>
    );
  }

  const { agent, selection, agentSettings, probeFailed } = connection;
  const key = selectionKey(selection.selection);
  const draftText = draft?.key === key ? draft.text : '';

  function onDraftChange(text: string, expectedText?: string) {
    setDraft(current => {
      if (current?.key !== key || (expectedText !== undefined && current.text !== expectedText)) return current;
      return { ...current, text };
    });
  }

  const choice = selection.selection.choice;
  const effectiveSelectedSessionRequest =
    props.selectedSessionRequest && props.selectedSessionRequest.nonce > clearedBeforeNonceRef.current
      ? props.selectedSessionRequest
      : null;
  return (
    <Suspense fallback={<section className="dialogue" hidden={!props.active}><div className="workspace-loading">加载中…</div></section>}>
      {choice.backend === 'builtin_pi' ? (
        <BuiltinChatPane
          key={key}
          active={props.active}
          model={agent?.model ?? null}
          localOnly={!!agent?.local_only}
          provider={agent?.provider ?? null}
          memoryQueryAllowed={!!agent?.memory_query_allowed}
          ready={!error && !!agent?.ready && selection.ready}
          probeFailed={probeFailed}
          selection={selection.selection}
          onAgentSwitched={triggerReload}
          connectionError={error}
          contextRevision={props.contextRevision}
          memoryReady={props.memoryReady}
          quoteLabel={props.quote?.title}
          quoteId={props.quote?.id}
          onRemoveQuote={props.onRemoveQuote}
          onPreparationTask={props.onPreparationTask}
          workspace={props.workspace}
          appControlHost={appControlHost}
          onModelSettings={() => props.onModelSettings('builtin_llm')}
          returnTrailLabel={props.returnTrailLabel}
          onReturnTrail={props.onReturnTrail}
          onOpenEvent={props.onOpenEvent}
          onOpenGraphNode={props.onOpenGraphNode}
          onDataChanged={props.onDataChanged}
          folderImportTrigger={props.folderImportTrigger}
          onClearFolderImportTrigger={props.onClearFolderImportTrigger}
          audioAttributionOpenNonce={props.audioAttributionOpenNonce}
          graphChatContext={props.graphChatContext}
          onClearGraphContext={props.onClearGraphContext}
          draftText={draftText}
          onDraftChange={onDraftChange}
          savedSessions={props.savedSessions}
          selectedSessionRequest={effectiveSelectedSessionRequest}
          newChatNonce={props.newChatNonce}
          newChatSilent={props.newChatSilent}
          onActiveSessionIdChange={props.onActiveSessionIdChange}
          onSessionsSynced={props.onSessionsSynced}
        />
      ) : (
        <ChatPane
          key={key}
          active={props.active}
          memoryReady={props.memoryReady}
          quote={props.quote}
          onRemoveQuote={props.onRemoveQuote}
          onModelSettings={() => props.onModelSettings('external_agents')}
          onPreparationTask={props.onPreparationTask}
          returnTrailLabel={props.returnTrailLabel}
          onReturnTrail={props.onReturnTrail}
          onOpenEvent={props.onOpenEvent}
          onOpenGraphNode={props.onOpenGraphNode}
          onDataChanged={props.onDataChanged}
          folderImportTrigger={props.folderImportTrigger}
          onClearFolderImportTrigger={props.onClearFolderImportTrigger}
          audioAttributionOpenNonce={props.audioAttributionOpenNonce}
          graphChatContext={props.graphChatContext}
          onClearGraphContext={props.onClearGraphContext}
          workspace={props.workspace}
          appControlHost={appControlHost}
          backendId={choice.backend}
          model={choice.binding.model}
          provider={choice.binding.provider}
          harnessName={harnessLabel(choice.backend)}
          selection={selection.selection}
          onAgentSwitched={triggerReload}
          agentSettings={agentSettings}
          onAgentSettingsChanged={refreshAgentSettings}
          connectionError={error}
          ready={!error && selection.ready}
          checking={!error && !selection.ready && (selection.switching || selection.configuration_state === 'checking')}
          configurationState={selection.configuration_state}
          draftText={draftText}
          onDraftChange={onDraftChange}
          savedSessions={props.savedSessions}
          selectedSessionRequest={effectiveSelectedSessionRequest}
          newChatNonce={props.newChatNonce}
          newChatSilent={props.newChatSilent}
          onActiveSessionIdChange={props.onActiveSessionIdChange}
          onSessionsSynced={props.onSessionsSynced}
        />
      )}
    </Suspense>
  );
}
