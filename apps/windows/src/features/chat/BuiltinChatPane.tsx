import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type DragEvent } from 'react';
import { AppWindow, FolderKanban } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbCompleteCommitment,
  pickLocalFolder,
  request,
  type AgentSelection,
  type BuiltinDocumentSelection,
  type BuiltinSession,
  type BuiltinTurn,
  type BuiltinTurnTarget,
  type ChatCitation,
  type KbNodesChatContextPayload,
  type OpenCommitment,
  type SavedChatSession,
  type SavedChatTurn,
} from '../../bridge';
import type { SelectedSessionRequest } from '../../app/useSavedChatSessions';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { subscribeStateChange } from '../../lib/useEventSync';
import {
  ChatFolderImportSession,
  type FolderImportTriggerRequest,
} from '../import/ConversationalFolderImportCard';
import { shouldStartFreshSessionForFolderImport } from '../import/folderImportHelpers';
import type { AppControlHost } from './appControlTypes';
import { AudioAttributionBanner, ChatAudioAttributionSession } from './AudioAttributionCard';
import {
  adoptDroppedBuiltinFiles,
  buildBuiltinSavedTurns,
  mergeBuiltinSessionTurns,
  mergeBuiltinTurnsPreservingStream,
  prepareBuiltinArchiveContinuation,
  prepareBuiltinArchiveRetry,
  prepareBuiltinLiveTurnRetry,
  resolveBuiltinPersistedSessionId,
  type InterruptedBuiltinTurn,
} from './builtinChatHelpers';
import { BuiltinDocumentPicker } from './BuiltinDocuments';
import { BuiltinMethodInputs } from './BuiltinMethodInputs';
import { BuiltinToolApproval } from './BuiltinToolApproval';
import { BuiltinArchiveThread, BuiltinArchiveTurnArticle, BuiltinAsideRail, BuiltinLiveTurnArticle } from './BuiltinTurnViews';
import { BuiltinVersionChoice } from './BuiltinVersionChoice';
import { BuiltinWindowPicker } from './BuiltinWindowPicker';
import {
  chatBackgroundStore,
  computeSavedSig,
  useChatBackgroundSnapshot,
} from './chatBackgroundStore';
import { loadDynamicChatStarters, type DynamicChatStarter } from './chatDynamicStarters';
import { resolveCommitmentTimelineEntryId, resolveInsightSourceAction } from './chatEvidenceInsights';
import {
  EGRESS_BUDGET_ACTION_LABEL,
  isEgressBudgetError,
  resolveEgressBudgetMessage,
} from './chatBudgetGuidance';
import {
  ChatComposerShell,
  ChatComposerTextarea,
  ChatLocalTurnItem,
  ChatSendControls,
} from './ChatComposerPrimitives';
import { mergeChronologicalTurns, preserveSessionMeta, type LocalCardTurn } from './chatStorage';
import {
  ChatDropOverlay,
  ChatEmptyStage,
  ChatToolbarHeader,
  ScrollToBottomPill,
  useStickyAutoScroll,
} from './ChatStreamPrimitives';
import { ExecutionPermissions } from './ExecutionPermissions';
import {
  GraphContextCard,
  prependGraphContextToPrompt,
  type GraphChatContextRequest,
} from './GraphContextCard';
import { runOfflineMemoryFallback, shouldAttemptOfflineMemoryFallback } from './offlineMemoryFallback';
import { SourcesDrawer } from './SourcesDrawer';
import { ConversationConnection, TurnFeedback } from './TurnFeedback';
import { dispatchLocalChatCommand, useChatGlobalShortcuts } from './useChatCommon';
import { useDropOverlay } from './useChatStream';
import { UserBubble } from './UserBubble';
import { WeaveLogo } from './WeaveLogo';
import type { WorkspaceHandlers } from './WorkspaceResultCard';
import './chat.css';
import './chat-flagship.css';

const stopConfirmationWaitMs = 2000;

export function BuiltinChatPane({
  active,
  model,
  ready,
  probeFailed = false,
  selection,
  onAgentSwitched,
  contextRevision,
  memoryReady,
  quoteLabel,
  quoteId,
  onRemoveQuote,
  localOnly,
  memoryQueryAllowed,
  onPreparationTask,
  onModelSettings,
  returnTrailLabel = null,
  onReturnTrail,
  onOpenEvent,
  onOpenGraphNode,
  onDataChanged,
  folderImportTrigger = null,
  onClearFolderImportTrigger,
  audioAttributionOpenNonce = 0,
  graphChatContext = null,
  onClearGraphContext,
  workspace,
  appControlHost,
  connectionError,
  draftText: text,
  onDraftChange: setText,
  savedSessions: externalSavedSessions,
  selectedSessionRequest = null,
  newChatNonce = 0,
  newChatSilent = false,
  onActiveSessionIdChange,
  onSessionsSynced,
}: {
  active: boolean;
  model: string | null;
  ready: boolean;
  probeFailed?: boolean;
  selection?: AgentSelection | null;
  onAgentSwitched?: () => void;
  contextRevision: number;
  memoryReady: boolean;
  quoteLabel?: string;
  quoteId?: string;
  onRemoveQuote: () => void;
  localOnly: boolean;
  provider: string | null;
  memoryQueryAllowed: boolean;
  onPreparationTask: (id: string) => void;
  onModelSettings: () => void;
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
  workspace: WorkspaceHandlers;
  appControlHost: AppControlHost;
  connectionError: string;
  draftText: string;
  onDraftChange: (text: string, expectedText?: string) => void;
  savedSessions?: SavedChatSession[];
  selectedSessionRequest?: SelectedSessionRequest | null;
  newChatNonce?: number;
  newChatSilent?: boolean;
  onActiveSessionIdChange?: (sessionId: string) => void;
  onSessionsSynced?: (sessions: SavedChatSession[]) => void;
}) {
  const [session, setSession] = useState<BuiltinSession | null>(null);
  const [error, setError] = useState('');
  const [errorCode, setErrorCode] = useState('');
  const [opening, setOpening] = useState(false);
  const [sending, setSending] = useState(false);
  const [changingMode, setChangingMode] = useState(false);
  const [localTurns, setLocalTurns] = useState<LocalCardTurn[]>([]);
  const [turnTimes, setTurnTimes] = useState<Record<string, number>>({});
  const [localSessionId, setLocalSessionId] = useState<string>(() => crypto.randomUUID());
  const [adoptedSessionId, setAdoptedSessionId] = useState<string | null>(null);
  const [adoptedArchiveMeta, setAdoptedArchiveMeta] = useState<SavedChatSession | null>(null);
  const [adoptedPrefixTurns, setAdoptedPrefixTurns] = useState<SavedChatTurn[]>([]);
  const [savedSessions, setSavedSessions] = useState<SavedChatSession[]>(externalSavedSessions ?? []);
  const [viewedArchive, setViewedArchive] = useState<SavedChatSession | null>(null);
  const [windowPickerOpen, setWindowPickerOpen] = useState(false);
  const [instanceRecorded, setInstanceRecorded] = useState(false);
  const [recordingException, setRecordingException] = useState(false);
  const [pendingDroppedDoc, setPendingDroppedDoc] = useState<BuiltinDocumentSelection | null>(null);
  const [stopCheck, setStopCheck] = useState<{ session: string; expected: BuiltinTurnTarget; unknown: boolean } | null>(null);
  const [drawer, setDrawer] = useState<{ turnId: string; citations: ChatCitation[]; activeId: string | null } | null>(null);
  const [interruptedTurn, setInterruptedTurn] = useState<InterruptedBuiltinTurn | null>(null);
  const [localFolderTrigger, setLocalFolderTrigger] = useState<FolderImportTriggerRequest | null>(null);
  const [dismissedFolderNonce, setDismissedFolderNonce] = useState(0);
  const [folderImportActive, setFolderImportActive] = useState(() => Boolean(folderImportTrigger));
  const [localAudioAttrNonce, setLocalAudioAttrNonce] = useState(0);
  const [audioAttrExpanded, setAudioAttrExpanded] = useState(false);
  const [activeGraphContext, setActiveGraphContext] = useState<KbNodesChatContextPayload | null>(null);
  const [graphContextApplied, setGraphContextApplied] = useState(false);
  const [dynamicStarters, setDynamicStarters] = useState<DynamicChatStarter[]>([]);
  const lastGraphContextNonce = useRef(0);
  const handledExternalFolderNonceRef = useRef(0);
  const pickingFolderRef = useRef(false);
  const lastSelectedSessionNonceRef = useRef(0);
  const lastNewChatNonceRef = useRef(newChatNonce);
  const offlineFallbackInFlightRef = useRef(false);

  useEffect(() => {
    if (externalSavedSessions) {
      setSavedSessions(externalSavedSessions);
      setViewedArchive(cur => {
        if (!cur) return cur;
        const fresh = externalSavedSessions.find(s => s.id === cur.id);
        return fresh ?? cur;
      });
    }
  }, [externalSavedSessions]);

  const effectiveFolderTrigger = useMemo(() => {
    if (!folderImportActive) return null;
    if (localFolderTrigger && (!folderImportTrigger || localFolderTrigger.nonce >= folderImportTrigger.nonce)) {
      return localFolderTrigger;
    }
    if (folderImportTrigger && folderImportTrigger.nonce > dismissedFolderNonce) {
      return folderImportTrigger;
    }
    return null;
  }, [folderImportActive, localFolderTrigger, folderImportTrigger, dismissedFolderNonce]);

  const effectiveAudioAttrNonce = audioAttributionOpenNonce + localAudioAttrNonce;

  useEffect(() => {
    if (audioAttributionOpenNonce > 0) setAudioAttrExpanded(true);
  }, [audioAttributionOpenNonce]);

  useEffect(() => {
    if (!active || !memoryReady) {
      if (!memoryReady) setDynamicStarters([]);
      return;
    }
    let live = true;
    const refreshStarters = () => {
      void loadDynamicChatStarters().then(list => {
        if (live) setDynamicStarters(list);
      });
    };
    refreshStarters();
    const unsub = subscribeStateChange(['data'], refreshStarters);
    return () => {
      live = false;
      unsub();
    };
  }, [active, memoryReady, contextRevision]);

  const handleDismissFolderImport = useCallback(() => {
    setDismissedFolderNonce(prev =>
      Math.max(prev, folderImportTrigger?.nonce ?? 0, localFolderTrigger?.nonce ?? 0),
    );
    setLocalFolderTrigger(null);
    setFolderImportActive(false);
    onClearFolderImportTrigger?.();
  }, [folderImportTrigger?.nonce, localFolderTrigger?.nonce, onClearFolderImportTrigger]);

  const current = useRef(session);
  const adoptedSessionIdRef = useRef(adoptedSessionId);
  const savedSessionsRef = useRef(savedSessions);
  const alive = useRef(true);
  const generation = useRef(0);
  const recoveringContext = useRef<string | null>(null);
  const lastSavedSig = useRef('');
  const composing = useRef(false);
  const draft = useRef<HTMLTextAreaElement>(null);
  const activeRef = useRef(active);
  const returnFocus = useRef(false);
  const streamedTurnsRef = useRef(new Set<string>());
  current.current = session;
  adoptedSessionIdRef.current = adoptedSessionId;
  savedSessionsRef.current = savedSessions;
  activeRef.current = active;

  const last = session?.turns.at(-1);
  const stopWaiting = Boolean(
    session?.busy &&
      stopCheck?.session === session.id &&
      last?.id === stopCheck.expected.turn &&
      last.query_scope?.revision === stopCheck.expected.scope_revision,
  );

  const dropOverlay = useDropOverlay(active, `${session?.id ?? localSessionId}:${appControlHost.appearance.mode}`);
  const clearPendingDroppedDoc = useCallback(() => setPendingDroppedDoc(null), []);
  const bgSnapshot = useChatBackgroundSnapshot();

  // Report active session ID to unified left sidebar
  const currentActiveSessionId =
    viewedArchive?.id ?? resolveBuiltinPersistedSessionId(adoptedSessionId, session?.id, localSessionId);
  const currentActiveSessionIdRef = useRef(currentActiveSessionId);
  currentActiveSessionIdRef.current = currentActiveSessionId;

  useEffect(() => {
    chatBackgroundStore.connect({ onSessionsSynced });
  }, [onSessionsSynced]);

  // Synchronize live Built-in Pi streaming turns from app-level chatBackgroundStore
  // (survives view switches to Graph/Timeline/Settings and switching between chat sessions!)
  useEffect(() => {
    if (viewedArchive) return;
    const liveBg = chatBackgroundStore.getBuiltinSession(currentActiveSessionId);
    if (!liveBg?.session) return;
    if (current.current && current.current.id === liveBg.session.id && liveBg.session.snapshot_revision < current.current.snapshot_revision) {
      return;
    }
    current.current = liveBg.session;
    setSession(liveBg.session);
    setTurnTimes(liveBg.turnTimes);
    if (liveBg.interruptedTurn) setInterruptedTurn(liveBg.interruptedTurn);
  }, [bgSnapshot.version, currentActiveSessionId, viewedArchive]);

  useEffect(() => {
    onActiveSessionIdChange?.(currentActiveSessionId);
    chatBackgroundStore.markSessionRead(currentActiveSessionId);
  }, [currentActiveSessionId, onActiveSessionIdChange]);

  // Load saved sessions when not controlled externally
  useEffect(() => {
    if (externalSavedSessions !== undefined) return;
    let live = true;
    const load = () => {
      void request({ kind: 'list_chat_sessions' })
        .then(v => {
          if (live && v.kind === 'chat_sessions') setSavedSessions(v.sessions);
        })
        .catch(() => {});
    };
    load();
    const unsub = subscribeStateChange(['agent'], load);
    return () => { live = false; unsub(); };
  }, [externalSavedSessions !== undefined]);

  // Track stable creation timestamps for built-in turns
  useEffect(() => {
    if (!session?.turns.length) return;
    setTurnTimes(prev => {
      let changed = false;
      const next = { ...prev };
      for (const t of session.turns) {
        if (!next[t.id]) {
          next[t.id] = Date.now();
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [session?.turns]);

  // Persist built-in (completed, failed, cancelled, interrupted) + local turns in EXACT chronological order
  // When retrying or continuing a restored archive, ALWAYS update `adoptedSessionId` in-place (zero duplicate rows).
  useEffect(() => {
    const activeId = resolveBuiltinPersistedSessionId(adoptedSessionId, session?.id, localSessionId);
    if (chatBackgroundStore.isStreaming(activeId)) return;
    const builtinSaved = buildBuiltinSavedTurns(session?.turns ?? [], turnTimes, model, interruptedTurn);
    const liveTurns = mergeChronologicalTurns(builtinSaved, localTurns);
    if (!liveTurns.length) return;
    const turns = mergeBuiltinSessionTurns(adoptedPrefixTurns, builtinSaved, localTurns);
    const sig = computeSavedSig(activeId, turns);
    if (sig === lastSavedSig.current || sig === chatBackgroundStore.getLastSavedSig(activeId)) {
      lastSavedSig.current = sig;
      return;
    }
    lastSavedSig.current = sig;
    const existing =
      savedSessionsRef.current.find(s => s.id === activeId) ??
      (adoptedArchiveMeta?.id === activeId ? adoptedArchiveMeta : undefined);
    const defaultTitle = (turns[0].question.trim() || '新会话').slice(0, 36);
    const saved = preserveSessionMeta(existing, activeId, defaultTitle, 'builtin_pi', model || null, turns);
    void request({ kind: 'save_chat_session', session: saved })
      .then(v => {
        if (alive.current && v.kind === 'chat_sessions') {
          setSavedSessions(v.sessions);
          onSessionsSynced?.(v.sessions);
        }
      })
      .catch(() => {});
  }, [session, localTurns, localSessionId, adoptedSessionId, adoptedPrefixTurns, adoptedArchiveMeta, model, turnTimes, interruptedTurn]);

  useEffect(() => {
    if (!stopWaiting || !stopCheck || stopCheck.unknown) return;
    const timer = window.setTimeout(() => {
      setStopCheck(cur => (cur === stopCheck ? { ...stopCheck, unknown: true } : cur));
    }, stopConfirmationWaitMs);
    return () => window.clearTimeout(timer);
  }, [stopCheck, stopWaiting]);

  const follow = useStickyAutoScroll(
    active,
    session?.id ?? viewedArchive?.id ?? localSessionId,
    last?.id ?? localTurns.at(-1)?.id,
    `${sending}:${last?.answer?.length ?? 0}:${last?.state}:${localTurns.length}:${session?.approval?.ticket}`,
  );

  useEffect(() => {
    if (!sending && returnFocus.current) {
      returnFocus.current = false;
      if (activeRef.current) draft.current?.focus();
    }
  }, [sending]);

  useChatGlobalShortcuts({
    active,
    canStop: Boolean(session?.busy),
    onNew: startNewChat,
    onStop: () => { void cancel(); },
  });

  const valid = (token: number) => alive.current && generation.current === token;

  function accept(next: BuiltinSession, token: number) {
    const prior = current.current;
    if (!valid(token) || !prior || prior.id !== next.id || next.snapshot_revision < prior.snapshot_revision) return;
    const liveBg = chatBackgroundStore.getBuiltinSession(currentActiveSessionIdRef.current);
    const mergedStreamed = liveBg?.streamedTurnIds ?? streamedTurnsRef.current;
    const mergedTurns = mergeBuiltinTurnsPreservingStream(prior, next, mergedStreamed);
    if (prior.turns.length > 0 && next.turns.length === 0) {
      const lost = [...prior.turns].reverse().find(t => !['completed', 'failed', 'cancelled'].includes(t.state));
      if (lost || prior.busy) {
        const question = (lost ?? prior.turns.at(-1)!).question;
        const reason = '会话上下文或权限已更新，本轮回答被中断，请点击重试。';
        setInterruptedTurn({ id: crypto.randomUUID(), question, reason, createdAtMs: Date.now() });
        toast.error(reason);
      }
    } else if (next.turns.length > 0) {
      setInterruptedTurn(null);
    }
    const merged = { ...next, turns: mergedTurns };
    current.current = merged;
    setSession(merged);
  }

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      generation.current++;
      // Never close an actively generating Built-in session on unmount — chatBackgroundStore owns it!
      if (current.current && !current.current.busy && !chatBackgroundStore.isStreaming(currentActiveSessionIdRef.current)) {
        void request({ kind: 'close_builtin_session', session: current.current.id }).catch(() => {});
      }
    };
  }, []);

  useLayoutEffect(() => {
    const prior = current.current;
    // Never interrupt or wipe a live background-generating session when Graph/Timeline bumps contextRevision!
    if (prior && memoryReady && (prior.busy || chatBackgroundStore.isStreaming(currentActiveSessionIdRef.current))) {
      return;
    }
    generation.current++;
    if (prior) {
      const activeTurn = prior.turns.find(t => !['completed', 'failed', 'cancelled'].includes(t.state));
      if (activeTurn) {
        const reason = '设置或记忆状态已变更，本轮回答被中断，请点击重试。';
        setInterruptedTurn({ id: crypto.randomUUID(), question: activeTurn.question, reason, createdAtMs: Date.now() });
        toast.error(reason);
      }
      const cleared = {
        ...prior,
        preparation: null,
        method_options: [],
        turns: [],
        approval: null,
        version_choice: null,
        artifacts: [],
        window: null,
        documents: [],
        related_processing: null,
        context_cleared: false,
      };
      current.current = cleared;
      setSession(cleared);
    }
    setError('');
    setStopCheck(null);
    setDrawer(null);
  }, [contextRevision, memoryReady]);

  useEffect(() => {
    if (!session?.id) return;
    let live = true;
    let inFlight = false;
    let busyPoll = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const update = async () => {
      if (inFlight || document.hidden || (!activeRef.current && !busyPoll)) return;
      // While chatBackgroundStore is actively streaming/polling this session, avoid duplicate local poll overwrites!
      if (chatBackgroundStore.isStreaming(currentActiveSessionIdRef.current)) {
        if (live) timer = setTimeout(() => void update(), 600);
        return;
      }
      inFlight = true;
      const token = generation.current;
      try {
        const v = await request({ kind: 'get_builtin_session', session: session.id });
        if (live && v.kind === 'builtin_session') {
          busyPoll = v.session.busy || !!v.session.approval || !!v.session.related_processing || v.session.preparation?.state === 'preparing';
          accept(v.session, token);
          if (valid(token) && recoveringContext.current) {
            const previous = recoveringContext.current;
            recoveringContext.current = null;
            setError(old => (old === previous ? '' : old));
          }
        }
      } catch (e) {
        if (live && valid(token)) {
          const message = (e as Error).message;
          if ((e as { code?: string }).code === 'builtin_context_changed') {
            recoveringContext.current = message;
          }
          setError(message);
        }
      } finally {
        inFlight = false;
        if (live) timer = setTimeout(() => void update(), busyPoll ? 450 : 10000);
      }
    };
    const unsub = subscribeStateChange(['notifications', 'data', 'agent'], () => {
      clearTimeout(timer);
      void update();
    });
    void update();
    return () => { live = false; clearTimeout(timer); unsub(); };
  }, [session?.id, contextRevision, memoryReady, active]);

  async function open(newConversation = false) {
    if (opening && !newConversation) return;
    setOpening(true);
    setError('');
    setErrorCode('');
    setStopCheck(null);
    setInstanceRecorded(false);
    setDrawer(null);
    setViewedArchive(null);
    setWindowPickerOpen(false);
    const token = ++generation.current;
    const prior = current.current;
    current.current = null;
    setSession(null);
    if (newConversation) {
      setLocalTurns([]);
      setTurnTimes({});
      setLocalSessionId(crypto.randomUUID());
      adoptedSessionIdRef.current = null;
      setAdoptedSessionId(null);
      setAdoptedArchiveMeta(null);
      setAdoptedPrefixTurns([]);
      lastSavedSig.current = '';
    }
    try {
      // Only close an IDLE prior session; if prior is busy, detach cleanly so chatBackgroundStore finishes it in background!
      if (prior && !prior.busy) {
        await request({ kind: 'close_builtin_session', session: prior.id }).catch(() => {});
      }
      if (!valid(token)) return;
      const v = await request({ kind: 'open_builtin_session' });
      if (v.kind !== 'builtin_session') throw Error('会话回执无法核对。');
      if (!valid(token)) {
        void request({ kind: 'close_builtin_session', session: v.session.id }).catch(() => {});
        return;
      }
      current.current = v.session;
      setSession(v.session);
      return v.session;
    } catch (e) {
      if (valid(token)) setError((e as Error).message);
    } finally {
      if (alive.current && valid(token)) setOpening(false);
    }
  }

  function startNewChat(options?: { silent?: boolean; preserveGraphContext?: boolean; preserveFolderImport?: boolean }) {
    const hadContent = Boolean(
      viewedArchive ||
        adoptedPrefixTurns.length > 0 ||
        (current.current?.turns.length ?? 0) > 0 ||
        localTurns.length > 0 ||
        interruptedTurn ||
        folderImportActive ||
        audioAttrExpanded ||
        activeGraphContext ||
        text.trim() ||
        quoteId,
    );
    dropOverlay.reset();
    streamedTurnsRef.current.clear();
    setInterruptedTurn(null);
    if (!options?.preserveFolderImport) {
      if (folderImportTrigger?.nonce) setDismissedFolderNonce(folderImportTrigger.nonce);
      setFolderImportActive(false);
      setLocalFolderTrigger(null);
      onClearFolderImportTrigger?.();
    }
    setAudioAttrExpanded(false);
    if (!options?.preserveGraphContext) {
      setActiveGraphContext(null);
      setGraphContextApplied(false);
      onClearGraphContext?.();
    }
    setText('');
    if (quoteId) onRemoveQuote();
    setViewedArchive(null);
    setLocalTurns([]);
    setTurnTimes({});
    setLocalSessionId(crypto.randomUUID());
    adoptedSessionIdRef.current = null;
    setAdoptedSessionId(null);
    setAdoptedArchiveMeta(null);
    setAdoptedPrefixTurns([]);
    setDrawer(null);
    setWindowPickerOpen(false);
    setStopCheck(null);
    setError('');
    setErrorCode('');
    setSending(false);
    lastSavedSig.current = '';
    if (ready) {
      void open(true);
    } else if (current.current) {
      const prior = current.current;
      current.current = null;
      setSession(null);
      if (!prior.busy) {
        void request({ kind: 'close_builtin_session', session: prior.id }).catch(() => {});
      }
    }
    if (hadContent && !options?.silent) {
      toast.success('已开启新会话');
    }
    requestAnimationFrame(() => draft.current?.focus());
  }

  // Handle external folderImportTrigger (from Settings / Graph / Timeline / Onboarding) after folder already picked
  useEffect(() => {
    if (
      !folderImportTrigger ||
      folderImportTrigger.nonce <= dismissedFolderNonce ||
      folderImportTrigger.nonce === handledExternalFolderNonceRef.current
    ) {
      return;
    }
    handledExternalFolderNonceRef.current = folderImportTrigger.nonce;
    const hasExisting = Boolean(
      viewedArchive ||
        (current.current?.turns.length ?? 0) > 0 ||
        localTurns.length > 0 ||
        interruptedTurn ||
        error ||
        errorCode ||
        text.trim(),
    );
    if (shouldStartFreshSessionForFolderImport(hasExisting, folderImportTrigger.startFreshSession)) {
      startNewChat({ silent: true, preserveFolderImport: true });
    } else if (folderImportTrigger.startFreshSession !== false) {
      setError('');
      setErrorCode('');
      setText('');
    }
    setLocalFolderTrigger(null);
    setFolderImportActive(true);
  }, [folderImportTrigger, dismissedFolderNonce]);

  // BUG-1: Pick folder FIRST without leaving/clearing current session; start fresh session ONLY after path is chosen
  const launchFolderImport = useCallback(async () => {
    if (pickingFolderRef.current) return;
    pickingFolderRef.current = true;
    try {
      const pickedPath = await pickLocalFolder('选择要智能整理的资料文件夹');
      if (!alive.current || !pickedPath) return;
      const hasExisting = Boolean(
        viewedArchive ||
          (current.current?.turns.length ?? 0) > 0 ||
          localTurns.length > 0 ||
          interruptedTurn ||
          error ||
          errorCode ||
          text.trim(),
      );
      if (shouldStartFreshSessionForFolderImport(hasExisting, true)) {
        startNewChat({ silent: true, preserveFolderImport: true });
      } else {
        setError('');
        setErrorCode('');
        setText('');
      }
      setViewedArchive(null);
      setFolderImportActive(true);
      setLocalFolderTrigger({ nonce: Date.now(), mode: 'path', path: pickedPath });
    } catch (e) {
      toast.error((e as Error).message || '打开文件夹选择器失败');
    } finally {
      pickingFolderRef.current = false;
    }
  }, [viewedArchive, localTurns.length, interruptedTurn, error, errorCode, text]);

  // Handle left-sidebar selection of a saved history thread (or live background streaming session!)
  useEffect(() => {
    if (!selectedSessionRequest || selectedSessionRequest.nonce === lastSelectedSessionNonceRef.current) return;
    lastSelectedSessionNonceRef.current = selectedSessionRequest.nonce;
    const target = selectedSessionRequest.session;
    const liveBg = chatBackgroundStore.getBuiltinSession(target.id);
    if (liveBg?.session) {
      current.current = liveBg.session;
      setSession(liveBg.session);
      adoptedSessionIdRef.current = liveBg.sessionId;
      setAdoptedSessionId(liveBg.sessionId);
      setAdoptedArchiveMeta(liveBg.existingMeta ?? target);
      setAdoptedPrefixTurns(liveBg.adoptedPrefixTurns);
      setLocalTurns(liveBg.localTurns);
      setTurnTimes(liveBg.turnTimes);
      setInterruptedTurn(liveBg.interruptedTurn);
      setViewedArchive(null);
      chatBackgroundStore.markSessionRead(target.id);
    } else {
      const liveId = resolveBuiltinPersistedSessionId(adoptedSessionIdRef.current, current.current?.id, localSessionId);
      const hasLiveContent =
        (current.current?.turns.length ?? 0) > 0 ||
        localTurns.length > 0 ||
        adoptedPrefixTurns.length > 0 ||
        Boolean(interruptedTurn);
      if (target.id === liveId && hasLiveContent) {
        setViewedArchive(null);
      } else {
        setViewedArchive(target);
      }
    }
    setDrawer(null);
    if (folderImportTrigger?.nonce) setDismissedFolderNonce(folderImportTrigger.nonce);
    setFolderImportActive(false);
    setLocalFolderTrigger(null);
    onClearFolderImportTrigger?.();
    setAudioAttrExpanded(false);
  }, [selectedSessionRequest, localSessionId, localTurns.length, adoptedPrefixTurns.length, interruptedTurn, folderImportTrigger?.nonce]);

  // Handle left-sidebar `+ 新对话` or `对话` nav reset trigger
  useEffect(() => {
    if (newChatNonce === lastNewChatNonceRef.current) return;
    lastNewChatNonceRef.current = newChatNonce;
    startNewChat({ silent: newChatSilent });
  }, [newChatNonce, newChatSilent]);

  useEffect(() => {
    if (!graphChatContext || graphChatContext.nonce === lastGraphContextNonce.current) return;
    lastGraphContextNonce.current = graphChatContext.nonce;
    startNewChat({ silent: true, preserveGraphContext: true });
    setActiveGraphContext(graphChatContext.context);
    setGraphContextApplied(false);
  }, [graphChatContext]);

  async function handleHtmlDrop(event: DragEvent<HTMLElement>) {
    event.preventDefault();
    event.stopPropagation();
    dropOverlay.reset();
    const droppedFiles = Array.from(event.dataTransfer?.files ?? []);
    if (!droppedFiles.length) return;
    if (!ready) {
      toast('请先在上方胶囊配置或切换可用对话模型，再拖入资料');
      return;
    }
    if (opening || sending) return;
    setError('');
    setErrorCode('');
    try {
      const target = current.current || (await open());
      if (!target) return;
      const { session: latestSession, added, consentNeeded } = await adoptDroppedBuiltinFiles(target, droppedFiles);
      if (added > 0 && alive.current) {
        accept(latestSession, generation.current);
        toast.success(`已附加 ${added} 份拖入资料`);
      }
      if (consentNeeded && alive.current) {
        setPendingDroppedDoc(consentNeeded);
      }
    } catch (e) {
      if (alive.current) {
        setError((e as Error).message);
        setErrorCode((e as { code?: string }).code ?? '');
      }
    }
  }

  async function sendPrompt(
    overrideText?: string,
    archiveAction?: { archive: SavedChatSession; mode: 'retry' | 'continue'; turnId?: string },
    liveRetryTurnId?: string,
  ) {
    const question = (overrideText ?? text).trim();
    if (
      composing.current ||
      !question ||
      session?.busy ||
      session?.mode === 'auto_approve' ||
      sending ||
      changingMode ||
      offlineFallbackInFlightRef.current
    ) {
      return;
    }
    const isFromComposer = overrideText === undefined;
    const rawVal = text;
    returnFocus.current = document.activeElement === draft.current;
    setSending(true);
    setError('');
    setErrorCode('');
    setInterruptedTurn(null);

    const archiveToAdopt = archiveAction?.archive ?? viewedArchive;
    let needsFreshBackendSession = false;
    if (archiveToAdopt) {
      const plan =
        archiveAction?.mode === 'retry'
          ? prepareBuiltinArchiveRetry(archiveToAdopt, archiveAction.turnId)
          : prepareBuiltinArchiveContinuation(archiveToAdopt);
      adoptedSessionIdRef.current = plan.adoptedSessionId;
      setAdoptedSessionId(plan.adoptedSessionId);
      setAdoptedArchiveMeta(plan.preservedArchive);
      setAdoptedPrefixTurns(plan.prefixTurns);
      setLocalSessionId(plan.adoptedSessionId);
      setLocalTurns([]);
      setTurnTimes({});
      lastSavedSig.current = '';
      needsFreshBackendSession = Boolean(current.current);
    } else if (liveRetryTurnId) {
      const activeId = resolveBuiltinPersistedSessionId(
        adoptedSessionIdRef.current,
        current.current?.id,
        localSessionId,
      );
      const existing =
        savedSessionsRef.current.find(s => s.id === activeId) ??
        (adoptedArchiveMeta?.id === activeId ? adoptedArchiveMeta : null);
      const plan = prepareBuiltinLiveTurnRetry({
        activeSessionId: activeId,
        existingSession: existing,
        adoptedPrefixTurns,
        liveBuiltinTurns: current.current?.turns ?? [],
        turnTimes,
        localTurns,
        model,
        targetTurnId: liveRetryTurnId,
      });
      adoptedSessionIdRef.current = plan.adoptedSessionId;
      setAdoptedSessionId(plan.adoptedSessionId);
      setAdoptedArchiveMeta(plan.preservedArchive);
      setAdoptedPrefixTurns(plan.prefixTurns);
      setLocalSessionId(plan.adoptedSessionId);
      setLocalTurns([]);
      setTurnTimes({});
      lastSavedSig.current = '';
      needsFreshBackendSession = true;
    }

    setViewedArchive(null);
    const requestGeneration = generation.current;
    let sendToken = requestGeneration;
    const createdAtMs = Date.now();
    try {
      const localTurn = await dispatchLocalChatCommand({
        question,
        eventId: quoteId ?? null,
        createdAtMs,
        requireWorkspaceRoute: true,
        appControlHost,
      });
      if (!valid(sendToken)) return;
      if (localTurn) {
        if (needsFreshBackendSession && current.current) {
          const prior = current.current;
          current.current = null;
          setSession(null);
          if (!prior.busy) {
            void request({ kind: 'close_builtin_session', session: prior.id }).catch(() => {});
          }
        }
        setLocalTurns(prior => [...prior, localTurn]);
        if (isFromComposer) setText('', rawVal);
        if (quoteId) onRemoveQuote();
        return;
      }

      // 3. Built-in LLM Conversation (with zero-LLM local memory fallback when unconfigured)
      if (!ready) {
        if (shouldAttemptOfflineMemoryFallback(question, memoryReady)) {
          let fallbackCard = null;
          offlineFallbackInFlightRef.current = true;
          try {
            fallbackCard = await runOfflineMemoryFallback(question, {
              unconfiguredReason: '尚未配置内置对话模型',
            });
          } finally {
            offlineFallbackInFlightRef.current = false;
          }
          if (!valid(sendToken)) return;
          if (fallbackCard) {
            if (needsFreshBackendSession && current.current) {
              const prior = current.current;
              current.current = null;
              setSession(null);
              if (!prior.busy) {
                void request({ kind: 'close_builtin_session', session: prior.id }).catch(() => {});
              }
            }
            const fallbackTurn: LocalCardTurn = {
              id: crypto.randomUUID(),
              kind: 'app_control',
              question,
              card: fallbackCard,
              createdAtMs,
            };
            setLocalTurns(prior => [...prior, fallbackTurn]);
            if (isFromComposer) setText('', rawVal);
            if (quoteId) onRemoveQuote();
            return;
          }
        }
        setErrorCode('model_not_configured');
        const queryHint = shouldAttemptOfflineMemoryFallback(question, memoryReady)
          ? `本地记忆库中暂未直接命中「${question.slice(0, 24)}${question.length > 24 ? '…' : ''}」。`
          : '';
        setError(`${queryHint}尚未配置内置对话模型。你仍可直接用自然语言控制全部织记设置与采集设备（如“切换深色模式”“查看采集状态”“测试当前模型连接”），或前往「模型与对话」连接本地/API 模型。`);
        return;
      }
      const target = needsFreshBackendSession ? await open(false) : (current.current || (await open(false)));
      if (!target) {
        if (valid(sendToken)) {
          const reason = '无法建立内置对话会话，请核对模型设置后重试。';
          setError(prev => prev || reason);
          setInterruptedTurn({ id: crypto.randomUUID(), question, reason, createdAtMs });
          toast.error(reason);
        }
        return;
      }
      sendToken = generation.current;
      const token = sendToken;
      const targetUiSessionId = adoptedSessionIdRef.current || target.id;
      const effectivePrefix = archiveToAdopt
        ? (archiveAction?.mode === 'retry'
            ? prepareBuiltinArchiveRetry(archiveToAdopt, archiveAction.turnId).prefixTurns
            : prepareBuiltinArchiveContinuation(archiveToAdopt).prefixTurns)
        : adoptedPrefixTurns;
      const effectiveExistingMeta =
        archiveToAdopt ??
        adoptedArchiveMeta ??
        savedSessionsRef.current.find(s => s.id === targetUiSessionId) ??
        null;
      chatBackgroundStore.startBuiltinPendingTurn({
        sessionId: targetUiSessionId,
        backendSessionId: target.id,
        question,
        model,
        existingMeta: effectiveExistingMeta,
        adoptedPrefixTurns: effectivePrefix,
        localTurns,
        turnTimes,
        session: target,
      });
      if (isFromComposer) setText('', rawVal);
      if (quoteId) onRemoveQuote();
      const shouldInjectGraphContext = Boolean(activeGraphContext && !graphContextApplied);
      const payloadText = shouldInjectGraphContext
        ? prependGraphContextToPrompt(question, activeGraphContext, 28000)
        : question;
      try {
        const v = await request(
          quoteId
            ? { kind: 'send_scoped_builtin_message', session: target.id, text: payloadText, event_refs: [quoteId] }
            : { kind: 'send_builtin_message', session: target.id, text: payloadText },
        );
        if (v.kind !== 'builtin_session') throw Error('问题回执无法核对。');
        chatBackgroundStore.syncBuiltinSession({
          sessionId: targetUiSessionId,
          session: v.session,
          model,
          existingMeta: effectiveExistingMeta,
          adoptedPrefixTurns: effectivePrefix,
          localTurns,
          turnTimes,
        });
        if (valid(token)) {
          if (shouldInjectGraphContext) setGraphContextApplied(true);
          accept(v.session, token);
        }
      } catch (sendErr) {
        const msg = (sendErr as Error).message || '发送失败，请点击重试。';
        const interrupted: InterruptedBuiltinTurn = { id: crypto.randomUUID(), question, reason: msg, createdAtMs };
        chatBackgroundStore.failBuiltinPending(targetUiSessionId, interrupted);
        throw sendErr;
      }
    } catch (e) {
      if (valid(sendToken)) {
        const msg = (e as Error).message || '发送失败，请点击重试。';
        setError(msg);
        setErrorCode((e as { code?: string }).code ?? '');
        setInterruptedTurn({ id: crypto.randomUUID(), question, reason: msg, createdAtMs });
        if (isFromComposer) setText('', rawVal);
        toast.error(msg);
      }
    } finally {
      if (valid(sendToken)) setSending(false);
    }
  }

  async function mode(value: BuiltinSession['mode']) {
    if (changingMode) return;
    setChangingMode(true);
    setError('');
    let token = generation.current;
    try {
      const target = current.current || (await open());
      if (!target) return;
      token = generation.current;
      const v = await request({ kind: 'set_builtin_session_mode', session: target.id, expected_revision: target.mode_revision, mode: value });
      if (v.kind === 'builtin_session') accept(v.session, token);
    } catch (e) {
      if (valid(token)) setError((e as Error).message);
    } finally {
      if (alive.current) setChangingMode(false);
    }
  }

  async function retryPreparation() {
    const target = current.current;
    const turn = target?.turns.at(-1);
    if (!target?.preparation?.retry_format || target.busy || !turn?.query_scope || sending || changingMode) return;
    const token = generation.current;
    setSending(true);
    setError('');
    try {
      const expected = { turn: turn.id, scope_revision: turn.query_scope.revision };
      const result = await request({ kind: 'retry_builtin_preparation', session: target.id, expected });
      if (result.kind !== 'builtin_session') throw Error('补做回执无法核对。');
      accept(result.session, token);
    } catch (failure) {
      if (valid(token)) setError((failure as Error).message);
    } finally {
      if (alive.current) setSending(false);
    }
  }

  async function cancel() {
    const target = current.current;
    const turn = target?.turns.at(-1);
    if (!target?.busy || !turn?.query_scope) return;
    const token = generation.current;
    const expected = { turn: turn.id, scope_revision: turn.query_scope.revision };
    const pending = { session: target.id, expected, unknown: false };
    setStopCheck(pending);
    try {
      const view = await request({ kind: 'cancel_builtin_session', session: target.id, expected });
      if (view.kind !== 'builtin_session' || view.session.id !== target.id) throw Error('停止状态待核对。');
      chatBackgroundStore.syncBuiltinSession({
        sessionId: currentActiveSessionIdRef.current,
        session: view.session,
        model,
      });
      accept(view.session, token);
    } catch {
      if (valid(token)) setStopCheck(old => (old === pending ? { ...pending, unknown: true } : old));
    }
  }

  async function recordException() {
    if (!session || !last?.can_record_preparation_exception || recordingException) return;
    const token = generation.current;
    setRecordingException(true);
    try {
      const view = await request({ kind: 'record_preparation_exception', session: session.id, turn: last.id });
      if (view.kind !== 'preparation_example_recorded') throw Error('准备例外的回执无法核对。');
      if (valid(token)) setInstanceRecorded(true);
    } catch (failure) {
      if (valid(token)) setError((failure as Error).message);
    } finally {
      if (alive.current) setRecordingException(false);
    }
  }

  const sendPromptRef = useRef(sendPrompt);
  sendPromptRef.current = sendPrompt;
  const acceptRef = useRef(accept);
  acceptRef.current = accept;
  const viewedArchiveRef = useRef(viewedArchive);
  viewedArchiveRef.current = viewedArchive;
  const adoptedArchiveMetaRef = useRef(adoptedArchiveMeta);
  adoptedArchiveMetaRef.current = adoptedArchiveMeta;
  const adoptedPrefixTurnsRef = useRef(adoptedPrefixTurns);
  adoptedPrefixTurnsRef.current = adoptedPrefixTurns;
  const onModelSettingsRef = useRef(onModelSettings);
  onModelSettingsRef.current = onModelSettings;

  const toggleSources = useCallback((turnId: string, list: ChatCitation[], activeId: string | null = null) => {
    setDrawer(cur => {
      if (cur && cur.turnId === turnId && activeId === null) return null;
      return { turnId, citations: list, activeId };
    });
  }, []);

  const handleLiveSendPrompt = useCallback((q: string) => {
    void sendPromptRef.current(q);
  }, []);

  const handleLiveRetryTurn = useCallback((tid: string, q: string) => {
    void sendPromptRef.current(q, undefined, tid);
  }, []);

  const handleLiveSessionUpdated = useCallback((s: BuiltinSession) => {
    acceptRef.current(s, generation.current);
  }, []);

  const handleLiveError = useCallback((s: string) => {
    if (alive.current) setError(s);
  }, []);

  const handleRetryArchivePrompt = useCallback((q: string, turnId?: string) => {
    const archive = viewedArchiveRef.current;
    if (!archive) return;
    void sendPromptRef.current(q, { archive, mode: 'retry', turnId });
  }, []);

  const handleRetryPrefixPrompt = useCallback((q: string, turnId?: string) => {
    const meta = adoptedArchiveMetaRef.current;
    if (!meta) return;
    void sendPromptRef.current(q, {
      archive: { ...meta, turns: adoptedPrefixTurnsRef.current },
      mode: 'retry',
      turnId,
    });
  }, []);

  const handleCloseArchive = useCallback(() => {
    setViewedArchive(null);
  }, []);

  const handleModelSettings = useCallback(() => {
    onModelSettingsRef.current();
  }, []);

  const [completedCommitmentIds, setCompletedCommitmentIds] = useState<Set<string>>(() => new Set());

  const handleCompleteCommitment = useCallback(async (commitment: OpenCommitment) => {
    const entryId = resolveCommitmentTimelineEntryId(commitment);
    if (!entryId) {
      toast.info('该线索源自非待办原始记录，已为你保留在对话摘要中');
      throw new Error('non_timeline_commitment');
    }
    setCompletedCommitmentIds(prev => new Set(prev).add(commitment.id));
    try {
      const res = await kbCompleteCommitment({ entry_id: entryId, todo_status: 'done' });
      onDataChanged?.();
      toast.success(`已完成「${commitment.text.slice(0, 22)}」`, {
        duration: 4500,
        action: {
          label: '撤销',
          onClick: () => {
            const revert = (
              res.previous_status === 'done'
                ? 'done'
                : res.previous_status === 'cancelled'
                  ? 'cancelled'
                  : 'open'
            ) as 'done' | 'open' | 'cancelled';
            void kbCompleteCommitment({ entry_id: entryId, todo_status: revert })
              .then(() => {
                setCompletedCommitmentIds(prev => {
                  const next = new Set(prev);
                  next.delete(commitment.id);
                  return next;
                });
                onDataChanged?.();
                toast.success('已撤销待办完成状态');
              })
              .catch(err => {
                toast.error(err instanceof Error ? err.message : '撤销待办状态失败');
              });
          },
        },
      });
    } catch (err) {
      setCompletedCommitmentIds(prev => {
        const next = new Set(prev);
        next.delete(commitment.id);
        return next;
      });
      toast.warning(err instanceof Error ? err.message : '该承诺暂无法直接标记，可在时间线核对');
      throw err;
    }
  }, [onDataChanged]);

  const handleInspectInsightSource = useCallback((turnId: string, citations: ChatCitation[], sourceId: string, label?: string) => {
    const action = resolveInsightSourceAction(sourceId, label, citations, {
      hasOpenEvent: Boolean(onOpenEvent),
      hasOpenGraphNode: Boolean(onOpenGraphNode),
    });
    if (action.kind === 'citation') {
      toggleSources(turnId, citations, action.citationId);
    } else if (action.kind === 'timeline' && onOpenEvent) {
      onOpenEvent(action.eventId);
    } else if (action.kind === 'graph_node' && onOpenGraphNode) {
      onOpenGraphNode(action.nodeId);
    } else if (action.kind === 'sources_drawer') {
      toggleSources(turnId, citations);
    }
  }, [toggleSources, onOpenEvent, onOpenGraphNode]);

  const orderedLiveItems = useMemo(() => {
    type LiveRow =
      | { kind: 'builtin'; id: string; createdAtMs: number; turn: BuiltinTurn }
      | { kind: 'local'; id: string; createdAtMs: number; turn: LocalCardTurn };
    const rows: LiveRow[] = [];
    for (const t of session?.turns ?? []) {
      rows.push({ kind: 'builtin', id: t.id, createdAtMs: turnTimes[t.id] || 0, turn: t });
    }
    for (const lt of localTurns) {
      rows.push({ kind: 'local', id: lt.id, createdAtMs: lt.createdAtMs, turn: lt });
    }
    rows.sort((a, b) => a.createdAtMs - b.createdAtMs);
    return rows;
  }, [session?.turns, localTurns, turnTimes]);

  const renderGeneration = generation.current;
  const hasAside = !!(session?.preparation || session?.artifacts?.length || session?.documents?.length || session?.related_processing);
  const showWindowPicker = !!session && (windowPickerOpen || !!session.window?.selected_label || !!session.window?.control_blocked);
  const modelLabel = model ? `${localOnly ? '本机' : '远程'} · ${model}` : null;
  const isEmpty =
    !viewedArchive &&
    adoptedPrefixTurns.length === 0 &&
    orderedLiveItems.length === 0 &&
    !interruptedTurn &&
    !folderImportActive &&
    !audioAttrExpanded;

  const composerAlerts = (
    <>
      {!folderImportActive && probeFailed && (
        <InlineAlert
          tone="warning"
          role="status"
          message="最近一次模型连接测试未通过，回答可能失败，可发「测试当前模型连接」自动诊断或核对模型配置。"
          actionLabel="核对模型设置"
          onAction={onModelSettings}
        />
      )}
      {!folderImportActive && !ready && connectionError && (
        <InlineAlert tone="warning" message={connectionError} actionLabel="前往配置模型" onAction={onModelSettings} />
      )}
      {instanceRecorded && <InlineAlert tone="info" role="status" message="已登记准备实例。" />}
      {stopWaiting && (
        <InlineAlert
          tone="info"
          role="status"
          message={stopCheck?.unknown ? '停止状态待核对，可以再次请求。' : '正在请求停止，等待实际回执。'}
        />
      )}
      {error && (() => {
        const isBudgetErr = isEgressBudgetError(errorCode, error);
        const isModelError =
          errorCode === 'model_not_configured' ||
          errorCode.startsWith('llm_') ||
          errorCode === 'connection_failed' ||
          errorCode === 'agent_not_configured';
        return (
          <InlineAlert
            tone="warning"
            message={isBudgetErr ? resolveEgressBudgetMessage(error) : error}
            actionLabel={
              errorCode === 'memory_disabled'
                ? '前往开启工作记忆 →'
                : isBudgetErr
                  ? EGRESS_BUDGET_ACTION_LABEL
                  : isModelError
                    ? '前往配置模型'
                    : undefined
            }
            onAction={
              errorCode === 'memory_disabled'
                ? () => workspace.onSettings('memory')
                : isBudgetErr || isModelError
                  ? onModelSettings
                  : undefined
            }
            onDismiss={() => { setError(''); setErrorCode(''); }}
          />
        );
      })()}
    </>
  );

  const composerElement = (
    <ChatComposerShell
      isEmpty={isEmpty}
      alerts={composerAlerts}
      quoteLabel={quoteLabel}
      quoteRemoveVariant="text"
      onRemoveQuote={onRemoveQuote}
      onSubmit={() => void sendPrompt()}
    >
        <BuiltinDocumentPicker
          active={active}
          session={session}
          disabled={!ready || opening || sending}
          contextRevision={contextRevision}
          externalSelection={pendingDroppedDoc}
          onExternalSelectionHandled={clearPendingDroppedDoc}
          ensureSession={async () => current.current || (await open())}
          onUpdated={s => accept(s, generation.current)}
          onError={setError}
          toolbar={
            <>
              {!isEmpty && (
                <button
                  type="button"
                  className={`composer-folder-btn${folderImportActive ? ' is-active' : ''}`}
                  data-testid="chat-import-folder-btn"
                  title="智能整理本地文件夹（只读体检并分层建图谱）"
                  onClick={() => void launchFolderImport()}
                >
                  <FolderKanban size={13} strokeWidth={1.8} aria-hidden="true" />
                  <span>导入文件夹</span>
                </button>
              )}
              <ExecutionPermissions
                mode={session?.mode || 'request_approval'}
                disabled={!ready || opening || sending || changingMode}
                onChange={value => { if (value !== 'read_only') void mode(value); }}
              />
              {ready && (
                <button
                  type="button"
                  className={`composer-window-btn${session?.window?.selected_label ? ' is-active' : ''}`}
                  disabled={opening || sending}
                  title={session?.window?.selected_label ? `已授权窗口：${session.window.selected_label}` : '选择本次会话授权读取的工作窗口'}
                  onClick={async () => {
                    if (!current.current) await open();
                    setWindowPickerOpen(v => !v);
                  }}
                >
                  <AppWindow size={13} strokeWidth={1.75} aria-hidden="true" />
                  <span>{session?.window?.selected_label ? '已选窗口' : '关联窗口'}</span>
                </button>
              )}
              {ready && <span className="conversation-memory">{memoryQueryAllowed ? '可查记忆' : '仅本轮'}</span>}
              <ChatSendControls
                isPending={Boolean(session?.busy)}
                stopDisabled={!last?.query_scope}
                onStop={() => void cancel()}
                sendDisabled={!text.trim() || session?.mode === 'auto_approve' || opening || sending || changingMode}
                sendTitle={!ready ? '未配置模型时仍可直接执行全部织记本地控制指令' : undefined}
                shortcutId="builtin-shortcut"
              />
            </>
          }
        >
          <ChatComposerTextarea
            textareaRef={draft}
            ariaLabel="你的问题或目标"
            ariaDescribedBy="builtin-shortcut"
            maxLength={4000}
            value={text}
            active={active}
            memoryReady={memoryReady}
            disabled={opening || sending}
            composingRef={composing}
            placeholder={
              ready
                ? '说说你想了解什么，输入 / 唤出办公模板或 @ 引用知识图谱实体…'
                : '可直接输入自然语言控制织记设置（如“切换深色模式”“查看采集状态”），或输入 / 查看模板…'
            }
            onChange={setText}
            onSubmit={() => void sendPrompt()}
            getLastQuestion={() => [...orderedLiveItems].reverse().map(it => it.turn.question)[0]}
          />
        </BuiltinDocumentPicker>
    </ChatComposerShell>
  );

  const graphContextBanner = activeGraphContext ? (
    <GraphContextCard
      context={activeGraphContext}
      applied={graphContextApplied}
      onClear={() => {
        setActiveGraphContext(null);
        setGraphContextApplied(false);
        onClearGraphContext?.();
      }}
    />
  ) : null;

  return (
    <section
      className={`dialogue chat-pane builtin-chat${hasAside ? ' has-content' : ''}`}
      hidden={!active}
      aria-label="内置助手对话"
      data-session={session?.id || ''}
      {...dropOverlay.dragHandlers}
      onDrop={e => void handleHtmlDrop(e)}
    >
      <ChatToolbarHeader
        returnTrailLabel={returnTrailLabel}
        onReturnTrail={onReturnTrail}
        connectionSlot={
          <ConversationConnection
            route="内置助手"
            model={modelLabel}
            ready={ready}
            probeFailed={probeFailed}
            selection={selection}
            onSettings={onModelSettings}
            onSwitched={onAgentSwitched}
          />
        }
        newDisabled={false}
        hideNewSession={isEmpty}
        onNewSession={() => startNewChat()}
      />

      <div className="chat-content-body">
        <ChatDropOverlay visible={dropOverlay.draggingOver} />
        <div className="builtin-main">
          {isEmpty ? (
            <ChatEmptyStage
              title="想了解什么，或要织记帮你完成什么？"
              subtitle="问工作记忆、管采集设备，或直接交办任务"
              disabled={opening || sending}
              dynamicStarters={dynamicStarters}
              banner={
                <>
                  {graphContextBanner}
                  <AudioAttributionBanner
                    memoryReady={memoryReady}
                    onOpenInChat={() => {
                      setAudioAttrExpanded(true);
                      setLocalAudioAttrNonce(n => n + 1);
                    }}
                  />
                </>
              }
              onPickPrompt={q => void sendPrompt(q)}
              onStartFolderImport={() => void launchFolderImport()}
              composer={composerElement}
            />
          ) : (
            <>
              <div className="chat-scroll-viewport" aria-label="对话消息" ref={follow.ref} onScroll={follow.onScroll}>
                <div className="chat-thread-inner">
                  {!viewedArchive && graphContextBanner}
                  {!viewedArchive && (
                    <ChatAudioAttributionSession
                      memoryReady={memoryReady}
                      openTriggerNonce={effectiveAudioAttrNonce}
                      onResolved={onDataChanged}
                      onExpandedChange={setAudioAttrExpanded}
                    />
                  )}
                  {viewedArchive && (
                    <BuiltinArchiveThread
                      archive={viewedArchive}
                      active={active}
                      drawerTurnId={drawer?.turnId ?? null}
                      appControlHost={appControlHost}
                      workspace={workspace}
                      onPreparationTask={onPreparationTask}
                      onToggleSources={toggleSources}
                      onRetryPrompt={handleRetryArchivePrompt}
                      onSelectFollowup={q => void sendPrompt(q, { archive: viewedArchive, mode: 'continue' })}
                      onCloseArchive={handleCloseArchive}
                      completedCommitmentIds={completedCommitmentIds}
                      onCompleteCommitment={handleCompleteCommitment}
                      onInspectSource={handleInspectInsightSource}
                    />
                  )}

                  {!viewedArchive &&
                    adoptedPrefixTurns.map(turn => (
                      <BuiltinArchiveTurnArticle
                        key={`prefix-${turn.id}`}
                        turn={turn}
                        originBackend={adoptedArchiveMeta?.backend}
                        fallbackModel={adoptedArchiveMeta?.model ?? model}
                        active={active}
                        drawerTurnId={drawer?.turnId ?? null}
                        appControlHost={appControlHost}
                        workspace={workspace}
                        onPreparationTask={onPreparationTask}
                        onToggleSources={toggleSources}
                        onRetryPrompt={adoptedArchiveMeta ? handleRetryPrefixPrompt : undefined}
                        completedCommitmentIds={completedCommitmentIds}
                        onCompleteCommitment={handleCompleteCommitment}
                        onInspectSource={handleInspectInsightSource}
                      />
                    ))}

                  {!viewedArchive &&
                    orderedLiveItems.map(item => {
                      if (item.kind === 'local') {
                        const lt = item.turn;
                        return (
                          <ChatLocalTurnItem
                            key={lt.id}
                            turn={lt}
                            active={active}
                            disabled={sending || Boolean(session?.busy)}
                            appControlHost={appControlHost}
                            workspace={workspace}
                            onPreparationTask={onPreparationTask}
                            onEditResend={handleLiveSendPrompt}
                            onDelete={() => setLocalTurns(prev => prev.filter(x => x.id !== lt.id))}
                            onUpdateCard={nextCard => setLocalTurns(prev => prev.map(x => (x.id === lt.id && x.kind === 'app_control' ? { ...x, card: nextCard } : x)))}
                            onUpdateView={nextView => setLocalTurns(prev => prev.map(x => (x.id === lt.id && x.kind === 'workspace' ? { ...x, view: nextView } : x)))}
                          />
                        );
                      }

                      const isLastLive = orderedLiveItems[orderedLiveItems.length - 1]?.id === item.turn.id;
                      return (
                        <BuiltinLiveTurnArticle
                          key={item.turn.id}
                          session={session!}
                          turn={item.turn}
                          createdAtMs={item.createdAtMs}
                          model={model}
                          sending={sending}
                          drawerTurnId={drawer?.turnId ?? null}
                          isLatestTurn={isLastLive}
                          onSendPrompt={handleLiveSendPrompt}
                          onRetryTurn={handleLiveRetryTurn}
                          onSessionUpdated={handleLiveSessionUpdated}
                          onError={handleLiveError}
                          onToggleSources={toggleSources}
                          completedCommitmentIds={completedCommitmentIds}
                          onCompleteCommitment={handleCompleteCommitment}
                          onInspectSource={handleInspectInsightSource}
                          onModelSettings={handleModelSettings}
                        />
                      );
                    })}
                  {!viewedArchive && interruptedTurn && (
                    <article className="chat-message" data-turn-interrupted="true">
                      <UserBubble
                        text={interruptedTurn.question}
                        disabled={sending}
                        onEditResend={nextText => void sendPrompt(nextText)}
                      />
                      <div className="chat-ai-row">
                        <span className="chat-ai-avatar" aria-hidden="true"><WeaveLogo size={14} /></span>
                        <div className="chat-ai-body">
                          <TurnFeedback
                            label="本轮回答未完成"
                            detail={interruptedTurn.reason}
                            failure
                            onRetry={() => {
                              const q = interruptedTurn.question;
                              if (text.trim() === q) setText('', text);
                              void sendPrompt(q);
                            }}
                            retryLabel="重试"
                          />
                        </div>
                      </div>
                    </article>
                  )}
                  {!viewedArchive && folderImportActive && (
                    <ChatFolderImportSession
                      trigger={effectiveFolderTrigger}
                      sessionId={session?.id ?? localSessionId}
                      onOpenGraphNode={nid => {
                        if (onOpenGraphNode) onOpenGraphNode(nid);
                        else appControlHost.onNavigate('graph');
                      }}
                      onCompleted={onDataChanged}
                      onDismiss={handleDismissFolderImport}
                    />
                  )}
                  {sending && !session?.busy && <TurnFeedback label="正在思考…" active />}
                </div>
              </div>

              {!!session?.method_options?.length && !session.busy && (
                <BuiltinMethodInputs
                  key={session.id}
                  session={session}
                  question={text}
                  onUpdated={next => { accept(next, renderGeneration); if (valid(renderGeneration)) setText('', text); }}
                />
              )}
              {last?.can_record_preparation_exception && (
                <button type="button" disabled={recordingException || !!session?.busy} onClick={() => void recordException()}>
                  登记缺文件例外
                </button>
              )}
              <ScrollToBottomPill visible={!follow.atLatest} streaming={Boolean(session?.busy || sending)} onJump={follow.jump} />
              {session?.approval && (
                <BuiltinToolApproval
                  session={session}
                  onUpdated={s => accept(s, renderGeneration)}
                  onError={s => { if (valid(renderGeneration)) setError(s); }}
                />
              )}
              {session?.version_choice && (
                <BuiltinVersionChoice
                  key={session.version_choice.ticket}
                  session={session}
                  onUpdated={s => accept(s, renderGeneration)}
                  onError={s => { if (valid(renderGeneration)) setError(s); }}
                />
              )}
              {showWindowPicker && session && (
                <BuiltinWindowPicker
                  key={session.id}
                  session={session}
                  onClose={() => setWindowPickerOpen(false)}
                  onUpdated={s => accept(s, renderGeneration)}
                  onError={s => { if (valid(renderGeneration)) setError(s); }}
                />
              )}
              {composerElement}
            </>
          )}
        </div>
        {hasAside && session && (
          <BuiltinAsideRail
            session={session}
            retrying={sending || changingMode}
            onPreparationTask={onPreparationTask}
            onRetryPreparation={() => void retryPreparation()}
            onSessionUpdated={s => accept(s, generation.current)}
            onError={setError}
            onExampleRegistered={() => setInstanceRecorded(true)}
          />
        )}
        {drawer && (
          <SourcesDrawer
            citations={drawer.citations}
            activeCitationId={drawer.activeId}
            crossModalLinks={session?.turns.find(t => t.id === drawer.turnId)?.cross_modal_links}
            onClose={() => setDrawer(null)}
          />
        )}
      </div>
    </section>
  );
}
