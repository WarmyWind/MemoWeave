import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { FolderKanban, FolderOpen } from 'lucide-react';
import { toast } from 'sonner';
import {
  kbCompleteCommitment,
  pickLocalFolder,
  request,
  type AgentSelection,
  type AgentSettings,
  type ChatCitation,
  type ChatHistoryTurn,
  type CodexExecutionMode,
  type ImportAdoption,
  type Item,
  type KbNodesChatContextPayload,
  type OpenCommitment,
  type SavedChatSession,
} from '../../bridge';
import type { SelectedSessionRequest } from '../../app/useSavedChatSessions';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { humanizeUiError } from '../../lib/humanizeUiError';
import { splitSourcePath } from '../../lib/formatPath';
import { subscribeStateChange } from '../../lib/useEventSync';
import {
  ChatFolderImportSession,
  type FolderImportTriggerRequest,
} from '../import/ConversationalFolderImportCard';
import { shouldStartFreshSessionForFolderImport } from '../import/folderImportHelpers';
import type { AppControlHost } from './appControlTypes';
import { AudioAttributionBanner, ChatAudioAttributionSession } from './AudioAttributionCard';
import { readAnswerAst } from './ChatAnswerView';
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
import { ChatLlmTurnArticle } from './ChatLlmTurnArticle';
import {
  CHAT_PENDING_STATES,
  entryAnswerText,
  hydrateSessionItems,
  phaseLabels,
  serializeTimelineItems,
  type ChatDrawerState,
  type ChatEntry,
  type ChatTimelineItem,
} from './chatPaneHelpers';
import { preserveSessionMeta } from './chatStorage';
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
import { fileToBase64, isDuplicateAttachment, QuestionAttachments } from './QuestionAttachments';
import { ScopeAdjust } from './ScopeAdjust';
import { SourcesDrawer } from './SourcesDrawer';
import { appendThinkingChunk } from './thinkingHelpers';
import { formatToolStepSummary } from './toolStepFormat';
import { ConversationConnection, TurnFeedback } from './TurnFeedback';
import { dispatchLocalChatCommand, useChatGlobalShortcuts } from './useChatCommon';
import { useDropOverlay, useExternalChatStream } from './useChatStream';
import type { WorkspaceHandlers } from './WorkspaceResultCard';
import './chat.css';
import './chat-flagship.css';

export function ChatPane({
  active,
  memoryReady = true,
  ready,
  checking = false,
  configurationState = '',
  quote,
  onRemoveQuote,
  backendId = 'codex',
  model,
  provider,
  harnessName = 'Codex',
  selection,
  onAgentSwitched,
  agentSettings,
  onAgentSettingsChanged,
  connectionError,
  draftText: input,
  onDraftChange: setInput,
  onModelSettings,
  onPreparationTask,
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
  savedSessions: externalSavedSessions,
  selectedSessionRequest = null,
  newChatNonce = 0,
  newChatSilent = false,
  onActiveSessionIdChange,
  onSessionsSynced,
}: {
  active: boolean;
  memoryReady?: boolean;
  ready: boolean;
  checking?: boolean;
  configurationState?: string;
  quote: Item | null;
  onRemoveQuote: () => void;
  backendId?: string;
  model: string;
  provider: string;
  harnessName?: string;
  selection?: AgentSelection | null;
  onAgentSwitched?: () => void;
  agentSettings: AgentSettings | null;
  onAgentSettingsChanged: () => Promise<void>;
  connectionError: string;
  draftText: string;
  onDraftChange: (text: string, expectedText?: string) => void;
  onModelSettings: () => void;
  onPreparationTask: (id: string) => void;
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
  savedSessions?: SavedChatSession[];
  selectedSessionRequest?: SelectedSessionRequest | null;
  newChatNonce?: number;
  newChatSilent?: boolean;
  onActiveSessionIdChange?: (sessionId: string) => void;
  onSessionsSynced?: (sessions: SavedChatSession[]) => void;
}) {
  const [sessionId, setSessionId] = useState<string>(() => crypto.randomUUID());
  const [savedSessions, setSavedSessions] = useState<SavedChatSession[]>(externalSavedSessions ?? []);
  const [items, setItems] = useState<ChatTimelineItem[]>([]);
  const [error, setError] = useState('');
  const [errorCode, setErrorCode] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [adjust, setAdjust] = useState<string | null>(null);
  const [drawer, setDrawer] = useState<ChatDrawerState>(null);
  const [attachments, setAttachments] = useState<ImportAdoption[]>([]);
  const [attachmentBusy, setAttachmentBusy] = useState(false);
  const [localSettings, setLocalSettings] = useState<AgentSettings | null>(null);
  const [updatingMode, setUpdatingMode] = useState(false);
  const [enablingMemory, setEnablingMemory] = useState(false);
  const [memoryHintDismissed, setMemoryHintDismissed] = useState(false);
  const [approvingId, setApprovingId] = useState<string | null>(null);
  const [thinkingByTurn, setThinkingByTurn] = useState<Record<string, string>>({});
  const [localFolderTrigger, setLocalFolderTrigger] = useState<FolderImportTriggerRequest | null>(null);
  const [dismissedFolderNonce, setDismissedFolderNonce] = useState(0);
  const [folderImportActive, setFolderImportActive] = useState(() => Boolean(folderImportTrigger));
  const [localAudioAttrNonce, setLocalAudioAttrNonce] = useState(0);
  const [audioAttrExpanded, setAudioAttrExpanded] = useState(false);
  const [activeGraphContext, setActiveGraphContext] = useState<KbNodesChatContextPayload | null>(null);
  const [graphContextApplied, setGraphContextApplied] = useState(false);
  const lastGraphContextNonce = useRef(0);
  const handledExternalFolderNonceRef = useRef(0);
  const pickingFolderRef = useRef(false);
  const lastSelectedSessionNonceRef = useRef(0);
  const lastNewChatNonceRef = useRef(newChatNonce);

  useEffect(() => {
    if (externalSavedSessions) setSavedSessions(externalSavedSessions);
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

  const handleDismissFolderImport = useCallback(() => {
    setDismissedFolderNonce(prev =>
      Math.max(prev, folderImportTrigger?.nonce ?? 0, localFolderTrigger?.nonce ?? 0),
    );
    setLocalFolderTrigger(null);
    setFolderImportActive(false);
    onClearFolderImportTrigger?.();
  }, [folderImportTrigger?.nonce, localFolderTrigger?.nonce, onClearFolderImportTrigger]);

  const effectiveSettings = localSettings ?? agentSettings;
  useEffect(() => { setLocalSettings(null); }, [agentSettings]);
  useEffect(() => { if (ready) setError(prev => (prev.includes('尚未就绪') ? '' : prev)); }, [ready]);

  const itemsRef = useRef(items);
  const thinkingByTurnRef = useRef(thinkingByTurn);
  const savedSessionsRef = useRef(savedSessions);
  const restoredSessionMetaRef = useRef<SavedChatSession | null>(null);
  const pendingReads = useRef(new Set<string>());
  const streamedIdsRef = useRef(new Set<string>());
  const draft = useRef<HTMLTextAreaElement>(null);
  const attachmentRefs = useRef(attachments);
  const mounted = useRef(true);
  const sessionEpochRef = useRef(0);
  const composing = useRef(false);
  const pickingWorkspaceRef = useRef(false);
  const lastSavedSig = useRef('');
  const approvingIdRef = useRef(approvingId);
  const submittingRef = useRef(submitting);
  const onModelSettingsRef = useRef(onModelSettings);
  itemsRef.current = items;
  thinkingByTurnRef.current = thinkingByTurn;
  savedSessionsRef.current = savedSessions;
  attachmentRefs.current = attachments;
  approvingIdRef.current = approvingId;
  submittingRef.current = submitting;
  onModelSettingsRef.current = onModelSettings;

  const llmEntries = useMemo(
    () => items.filter((i): i is Extract<ChatTimelineItem, { kind: 'llm' }> => i.kind === 'llm').map(i => i.entry),
    [items],
  );
  const activePending = llmEntries.find(e => e.pending && !e.closed);
  const hasPending = Boolean(activePending);
  const hasPendingRef = useRef(hasPending);
  hasPendingRef.current = hasPending;
  const lastItem = items.at(-1);
  const activeThinkingLen = activePending ? (thinkingByTurn[activePending.id]?.length ?? 0) : 0;
  const follow = useStickyAutoScroll(
    active,
    sessionId,
    lastItem?.id,
    `${submitting}:${items.length}:${activePending?.message.markdown?.length ?? 0}:${activeThinkingLen}:${activePending?.message.state}:${activePending?.message.tool_steps?.length ?? 0}`,
  );

  const dropOverlay = useDropOverlay(active, `${sessionId}:${appControlHost.appearance.mode}`);

  // Real-time token-by-token streaming & live tool step events via Tauri event bus
  useExternalChatStream({
    onDeltaSignal: id => {
      streamedIdsRef.current.add(id);
    },
    onThinkingDelta: (id, chunk) => {
      if (!mounted.current || !chunk) return;
      const target = itemsRef.current.find(it => it.kind === 'llm' && it.id === id);
      if (target && target.kind === 'llm' && (target.entry.closed || target.entry.stopping)) return;
      setThinkingByTurn(prev => {
        const next = appendThinkingChunk(prev[id], chunk);
        return next === prev[id] ? prev : { ...prev, [id]: next };
      });
    },
    onDelta: (id, chunk) => {
      if (!mounted.current) return;
      streamedIdsRef.current.add(id);
      setItems(old =>
        old.map(item => {
          if (item.kind !== 'llm' || item.id !== id || item.entry.closed || item.entry.stopping) return item;
          const prevMd = item.entry.message.markdown ?? '';
          return {
            ...item,
            entry: {
              ...item.entry,
              message: {
                ...item.entry.message,
                state: 'answering',
                markdown: prevMd + chunk,
              },
            },
          };
        }),
      );
    },
    onStep: (id, step) => {
      if (!mounted.current) return;
      setItems(old =>
        old.map(item => {
          if (item.kind !== 'llm' || item.id !== id || item.entry.closed) return item;
          const steps = [...(item.entry.message.tool_steps ?? [])];
          const idx = step.id ? steps.findIndex(s => s.id === step.id) : -1;
          const mergedStep = idx >= 0 && step.summary === `调用工具: ${step.kind}` && steps[idx].summary && steps[idx].summary !== step.summary
            ? { ...step, summary: steps[idx].summary }
            : step;
          if (idx >= 0) steps[idx] = mergedStep;
          else if (steps.length < 64) steps.push(mergedStep);
          return {
            ...item,
            entry: {
              ...item.entry,
              message: {
                ...item.entry.message,
                tool_steps: steps,
                detail: formatToolStepSummary(mergedStep).headline,
              },
            },
          };
        }),
      );
    },
    onStatus: (id, state, detail) => {
      if (!mounted.current) return;
      setItems(old =>
        old.map(item => {
          if (item.kind !== 'llm' || item.id !== id || item.entry.closed) return item;
          return {
            ...item,
            entry: {
              ...item.entry,
              message: { ...item.entry.message, state, detail: detail ?? item.entry.message.detail },
            },
          };
        }),
      );
    },
    onDone: id => {
      streamedIdsRef.current.delete(id);
      if (!mounted.current) return;
      void request({ kind: 'chat_read', id })
        .then(v => {
          if (!mounted.current || v.kind !== 'chat_message' || v.message.id !== id) return;
          const liveThink = thinkingByTurnRef.current[id];
          const isStillPending = CHAT_PENDING_STATES.includes(v.message.state);
          const mergedThinking = v.message.thinking_summary?.trim()
            ? v.message.thinking_summary
            : (liveThink?.trim() ? liveThink : undefined);
          setItems(old =>
            old.map(item =>
              item.kind === 'llm' && item.id === id && !item.entry.closed && !item.entry.stopping
                ? { ...item, entry: { ...item.entry, message: { ...v.message, thinking_summary: mergedThinking }, pending: isStillPending } }
                : item,
            ),
          );
          if (!isStillPending) {
            setThinkingByTurn(prev => {
              if (!(id in prev)) return prev;
              const copy = { ...prev };
              delete copy[id];
              return copy;
            });
          }
        })
        .catch(() => {});
    },
  });

  // Report active session ID to unified left sidebar
  useEffect(() => {
    onActiveSessionIdChange?.(sessionId);
  }, [sessionId, onActiveSessionIdChange]);

  // Load saved sessions on mount + live refresh on mobile sync / agent updates
  // Always start on a fresh empty New Chat page (NEVER auto-restore savedSessions[0])
  useEffect(() => {
    let alive = true;
    const loadSessions = async () => {
      try {
        const v = await request({ kind: 'list_chat_sessions' });
        if (!alive || v.kind !== 'chat_sessions') return;
        setSavedSessions(v.sessions);
        onSessionsSynced?.(v.sessions);
      } catch {
        // ignore transient errors
      }
    };
    void loadSessions();
    const unsub = subscribeStateChange(['agent'], () => void loadSessions());
    return () => { alive = false; unsub(); };
  }, [backendId]);

  // Persist ALL terminal turns (including answered, failed, unavailable, stopped) in chronological order
  useEffect(() => {
    const turns = serializeTimelineItems(items, model || harnessName);
    if (!turns.length) return;
    const sig = JSON.stringify([sessionId, turns.map(t => [t.id, t.state, t.answer.length, t.tool_steps?.length ?? 0, t.thinking_summary?.length ?? 0, t.decision_evolutions?.length ?? 0, t.open_commitments?.length ?? 0, t.cross_modal_evidence?.length ?? 0, t.workspace_view ?? null])]);
    if (sig === lastSavedSig.current) return;
    lastSavedSig.current = sig;
    const existing =
      savedSessionsRef.current.find(s => s.id === sessionId) ??
      (restoredSessionMetaRef.current?.id === sessionId ? restoredSessionMetaRef.current : undefined);
    const defaultTitle = (turns[0].question.trim() || '新会话').slice(0, 36);
    const session = preserveSessionMeta(existing, sessionId, defaultTitle, backendId, model || null, turns);
    void request({ kind: 'save_chat_session', session })
      .then(v => {
        if (mounted.current && v.kind === 'chat_sessions') {
          setSavedSessions(v.sessions);
          onSessionsSynced?.(v.sessions);
        }
      })
      .catch(() => {});
  }, [items, sessionId, backendId, model, harnessName]);

  useEffect(() => { if (active && quote) draft.current?.focus(); }, [active, quote]);

  useChatGlobalShortcuts({
    active,
    canStop: Boolean(activePending),
    onNew: startNewSession,
    onStop: () => { if (activePending) void stopActiveEntry(activePending); },
  });

  // Fallback polling to synchronize approval prompts, final citations & terminal state
  useEffect(() => {
    let alive = true;
    async function poll() {
      if (document.hidden) return;
      for (const item of [...itemsRef.current].reverse()) {
        if (item.kind !== 'llm') continue;
        const entry = item.entry;
        if (!entry.pending || entry.closed || entry.stopping || entry.restored || entry.message.state === 'unavailable' || pendingReads.current.has(entry.id)) continue;
        pendingReads.current.add(entry.id);
        try {
          const v = await request({ kind: 'chat_read', id: entry.id });
          if (v.kind !== 'chat_message' || v.message.id !== entry.id) throw Error('回答标记不匹配。');
          readAnswerAst(v.message.answer, v.message.citations);
          if (alive) {
            const isTerminal = !CHAT_PENDING_STATES.includes(v.message.state);
            setItems(old =>
              old.map(it => {
                if (it.kind !== 'llm' || it.id !== entry.id || it.entry.closed || it.entry.stopping) return it;
                if (it.entry.message.query_revision > v.message.query_revision) return it;
                const isStillPending = !isTerminal;
                const localMd = it.entry.message.markdown;
                if (!isStillPending) {
                  streamedIdsRef.current.delete(entry.id);
                }
                // Never overwrite live rAF-buffered stream markdown with async poll snapshots while pending
                const keepLiveStream = isStillPending && (isTauri() || streamedIdsRef.current.has(entry.id));
                const nextMd = keepLiveStream ? localMd : v.message.markdown;
                const liveThink = thinkingByTurnRef.current[entry.id];
                const nextThinking = v.message.thinking_summary?.trim()
                  ? v.message.thinking_summary
                  : (liveThink?.trim() ? liveThink : it.entry.message.thinking_summary);
                return {
                  ...it,
                  entry: {
                    ...it.entry,
                    message: { ...v.message, markdown: nextMd, thinking_summary: nextThinking },
                    pending: isStillPending,
                  },
                };
              }),
            );
            if (isTerminal) {
              setThinkingByTurn(prev => {
                if (!(entry.id in prev)) return prev;
                const copy = { ...prev };
                delete copy[entry.id];
                return copy;
              });
            }
          }
        } catch (e) {
          if (alive) {
            setItems(old =>
              old.map(it =>
                it.kind === 'llm' && it.id === entry.id && !it.entry.closed && !it.entry.stopping
                  ? {
                      ...it,
                      entry: {
                        ...it.entry,
                        pending: false,
                        message: { ...it.entry.message, state: 'unavailable', detail: humanizeUiError(e, '对话读取暂时中断，请重试。'), pending_approval: null, can_adjust: false },
                      },
                    }
                  : it,
              ),
            );
          }
        } finally {
          pendingReads.current.delete(entry.id);
        }
      }
    }
    const timer = window.setInterval(() => void poll(), 450);
    void poll();
    const visibility = () => { if (!document.hidden) void poll(); };
    document.addEventListener('visibilitychange', visibility);
    return () => {
      alive = false;
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', visibility);
    };
  }, []);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      for (const it of itemsRef.current) {
        if (it.kind === 'llm' && !it.entry.closed && !it.entry.restored) {
          void request({ kind: 'chat_close', id: it.id }).catch(() => {});
        }
      }
    };
  }, []);

  useEffect(() => () => {
    for (const file of attachmentRefs.current) {
      void request({ kind: 'close_temporary_import', id: file.id }).catch(() => {});
    }
  }, []);

  function clearPendingAttachments() {
    for (const file of attachmentRefs.current) {
      void request({ kind: 'close_temporary_import', id: file.id }).catch(() => {});
    }
    attachmentRefs.current = [];
    setAttachments([]);
  }

  function startNewSession(options?: { silent?: boolean; preserveGraphContext?: boolean; preserveFolderImport?: boolean }) {
    sessionEpochRef.current += 1;
    const hadSessionState = Boolean(
      itemsRef.current.length > 0 ||
        folderImportActive ||
        audioAttrExpanded ||
        activeGraphContext ||
        input.trim() ||
        quote ||
        attachmentRefs.current.length > 0,
    );
    dropOverlay.reset();
    streamedIdsRef.current.clear();
    for (const it of itemsRef.current) {
      if (it.kind === 'llm' && !it.entry.closed && !it.entry.restored) {
        void request({ kind: 'chat_close', id: it.id }).catch(() => {});
      }
    }
    clearPendingAttachments();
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
    setInput('');
    onRemoveQuote();
    restoredSessionMetaRef.current = null;
    setSessionId(crypto.randomUUID());
    setItems([]);
    setThinkingByTurn({});
    setDrawer(null);
    setAdjust(null);
    setError('');
    setErrorCode('');
    setSubmitting(false);
    setApprovingId(null);
    lastSavedSig.current = '';
    if (hadSessionState && !options?.silent) {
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
      itemsRef.current.length > 0 || error || errorCode || input.trim(),
    );
    if (shouldStartFreshSessionForFolderImport(hasExisting, folderImportTrigger.startFreshSession)) {
      startNewSession({ silent: true, preserveFolderImport: true });
    } else if (folderImportTrigger.startFreshSession !== false) {
      setError('');
      setErrorCode('');
      setInput('');
    }
    setLocalFolderTrigger(null);
    setFolderImportActive(true);
  }, [folderImportTrigger, dismissedFolderNonce]);

  // BUG-1: Pick folder FIRST without clearing/switching current session; start fresh session ONLY after path is chosen
  const launchFolderImport = useCallback(async () => {
    if (pickingFolderRef.current) return;
    pickingFolderRef.current = true;
    try {
      const pickedPath = await pickLocalFolder('选择要智能整理的资料文件夹');
      if (!mounted.current || !pickedPath) return;
      const hasExisting = Boolean(
        itemsRef.current.length > 0 || error || errorCode || input.trim(),
      );
      if (shouldStartFreshSessionForFolderImport(hasExisting, true)) {
        startNewSession({ silent: true, preserveFolderImport: true });
      } else {
        setError('');
        setErrorCode('');
        setInput('');
      }
      setFolderImportActive(true);
      setLocalFolderTrigger({ nonce: Date.now(), mode: 'path', path: pickedPath });
    } catch (e) {
      toast.error((e as Error).message || '打开文件夹选择器失败');
    } finally {
      pickingFolderRef.current = false;
    }
  }, [error, errorCode, input]);

  useEffect(() => {
    if (!graphChatContext || graphChatContext.nonce === lastGraphContextNonce.current) return;
    lastGraphContextNonce.current = graphChatContext.nonce;
    startNewSession({ silent: true, preserveGraphContext: true });
    setActiveGraphContext(graphChatContext.context);
    setGraphContextApplied(false);
  }, [graphChatContext]);

  function openSavedSession(session: SavedChatSession) {
    sessionEpochRef.current += 1;
    dropOverlay.reset();
    streamedIdsRef.current.clear();
    for (const it of itemsRef.current) {
      if (it.kind === 'llm' && !it.entry.closed && !it.entry.restored) {
        void request({ kind: 'chat_close', id: it.id }).catch(() => {});
      }
    }
    clearPendingAttachments();
    if (folderImportTrigger?.nonce) setDismissedFolderNonce(folderImportTrigger.nonce);
    setFolderImportActive(false);
    setLocalFolderTrigger(null);
    onClearFolderImportTrigger?.();
    setAudioAttrExpanded(false);
    setActiveGraphContext(null);
    setGraphContextApplied(false);
    onClearGraphContext?.();
    const hydrated = hydrateSessionItems(session);
    restoredSessionMetaRef.current = session;
    setSessionId(session.id);
    setItems(hydrated);
    setThinkingByTurn({});
    setDrawer(null);
    setAdjust(null);
    setError('');
    setErrorCode('');
    setSubmitting(false);
    setApprovingId(null);
    const sigTurns = serializeTimelineItems(hydrated, model || harnessName);
    lastSavedSig.current = JSON.stringify([session.id, sigTurns.map(t => [t.id, t.state, t.answer.length, t.tool_steps?.length ?? 0, t.thinking_summary?.length ?? 0, t.workspace_view ?? null])]);
  }

  // Handle left-sidebar selection of a saved history thread
  useEffect(() => {
    if (!selectedSessionRequest || selectedSessionRequest.nonce === lastSelectedSessionNonceRef.current) return;
    lastSelectedSessionNonceRef.current = selectedSessionRequest.nonce;
    openSavedSession(selectedSessionRequest.session);
  }, [selectedSessionRequest]);

  // Handle left-sidebar `+ 新对话` or `对话` nav reset trigger
  useEffect(() => {
    if (newChatNonce === lastNewChatNonceRef.current) return;
    lastNewChatNonceRef.current = newChatNonce;
    startNewSession({ silent: newChatSilent });
  }, [newChatNonce, newChatSilent]);

  async function handleHtmlDrop(event: DragEvent<HTMLElement>) {
    event.preventDefault();
    event.stopPropagation();
    dropOverlay.reset();
    if (!ready || submitting || hasPending || attachments.length >= 8) return;
    const droppedFiles = Array.from(event.dataTransfer?.files ?? []);
    if (!droppedFiles.length) return;
    setAttachmentBusy(true);
    setError('');
    try {
      const policy = await request({ kind: 'get_memory_settings' });
      if (policy.kind !== 'memory_settings') throw Error('未能核对当前资料权限。');
      const next = [...attachmentRefs.current];
      let added = 0;
      for (const file of droppedFiles) {
        if (next.length >= 8) break;
        if (next.some(f => f.name.toLowerCase() === file.name.toLowerCase())) continue;
        const b64 = await fileToBase64(file);
        const adopted = await request({
          kind: 'attach_dropped_file',
          name: file.name,
          bytes_base64: b64,
          expected_policy: policy.settings.policy_revision,
        });
        if (adopted.kind === 'import_adopted' && !isDuplicateAttachment(next, adopted.adoption)) {
          next.push(adopted.adoption);
          added++;
        }
      }
      if (added > 0 && mounted.current) {
        setAttachments(next);
        toast.success(`已附加 ${added} 份拖入资料`);
      }
    } catch (e) {
      if (mounted.current) setError((e as Error).message);
    } finally {
      if (mounted.current) setAttachmentBusy(false);
    }
  }

  async function changeMode(mode: CodexExecutionMode) {
    if (updatingMode || !ready) return;
    setUpdatingMode(true);
    setError('');
    try {
      const res = await request({ kind: 'set_codex_execution_mode', mode });
      if (res.kind === 'agent_settings') {
        setLocalSettings(res.settings);
        await onAgentSettingsChanged();
      }
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setUpdatingMode(false);
    }
  }

  async function chooseWorkspace() {
    if (pickingWorkspaceRef.current || updatingMode || !ready) return;
    pickingWorkspaceRef.current = true;
    setUpdatingMode(true);
    setError('');
    try {
      const res = await request({ kind: 'choose_codex_workspace' });
      if (res.kind === 'agent_settings') {
        setLocalSettings(res.settings);
        await onAgentSettingsChanged();
        if (res.settings.workspace_custom) toast.success(`已设置工作目录：${res.settings.workspace_label}`);
      }
    } catch (e) {
      setError((e as Error).message);
    } finally {
      pickingWorkspaceRef.current = false;
      setUpdatingMode(false);
    }
  }

  async function clearWorkspace() {
    if (updatingMode || !ready) return;
    setUpdatingMode(true);
    setError('');
    try {
      const res = await request({ kind: 'clear_codex_workspace' });
      if (res.kind === 'agent_settings') {
        setLocalSettings(res.settings);
        await onAgentSettingsChanged();
        toast.success('已恢复默认工作区 (exports)');
      }
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setUpdatingMode(false);
    }
  }

  async function enableMemoryAccess() {
    if (enablingMemory || !ready) return;
    setEnablingMemory(true);
    setError('');
    try {
      const mem = await request({ kind: 'get_memory_settings' });
      if (mem.kind === 'memory_settings' && !mem.settings.enabled) {
        await request({ kind: 'set_memory_settings', enabled: true, expected_policy: mem.settings.policy_revision });
      }
      const latestAgent = await request({ kind: 'get_agent_settings' });
      if (latestAgent.kind === 'agent_settings') {
        const next = await request({ kind: 'set_agent_background', enabled: true, expected_policy: latestAgent.settings.policy_revision });
        if (next.kind === 'agent_settings') setLocalSettings(next.settings);
      }
      await onAgentSettingsChanged();
      toast.success('已开启本机记忆库与导入资料访问');
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setEnablingMemory(false);
    }
  }

  const decideApproval = useCallback(async (entryId: string, requestId: string, approve: boolean) => {
    if (approvingIdRef.current) return;
    const originEpoch = sessionEpochRef.current;
    setApprovingId(requestId);
    setError('');
    try {
      const res = await request({ kind: 'decide_codex_approval', id: entryId, request_id: requestId, approve });
      if (!mounted.current || sessionEpochRef.current !== originEpoch) return;
      if (res.kind === 'chat_message') {
        setItems(old =>
          old.map(it =>
            it.kind === 'llm' && it.id === entryId
              ? { ...it, entry: { ...it.entry, message: res.message, pending: CHAT_PENDING_STATES.includes(res.message.state) } }
              : it,
          ),
        );
      }
    } catch (e) {
      if (mounted.current && sessionEpochRef.current === originEpoch) setError((e as Error).message);
    } finally {
      if (mounted.current && sessionEpochRef.current === originEpoch) setApprovingId(null);
    }
  }, []);

  async function submitPrompt(overrideText?: string, baseItems?: ChatTimelineItem[]) {
    const question = (overrideText ?? input).trim();
    if (composing.current || submitting || attachmentBusy || attachments.some(f => !f.units) || !question || hasPending) return;
    const originEpoch = sessionEpochRef.current;
    const isFromComposer = overrideText === undefined;
    const rawComposerVal = input;
    const id = crypto.randomUUID();
    const refs = quote ? [quote.id] : [];
    const createdAtMs = Date.now();
    setError('');
    setErrorCode('');
    setSubmitting(true);
    try {
      const localTurn = await dispatchLocalChatCommand({
        question,
        eventId: quote?.id ?? null,
        createdAtMs,
        attachmentsCount: attachments.length,
        appControlHost,
      });
      if (!mounted.current || sessionEpochRef.current !== originEpoch) return;
      if (localTurn) {
        setItems(prev => [...(baseItems ?? prev), { kind: 'local', id: localTurn.id, createdAtMs, turn: localTurn }]);
        if (isFromComposer) setInput('', rawComposerVal);
        onRemoveQuote();
        return;
      }

      // 3. External Harness LLM turn
      let canSend = ready;
      if (!canSend) {
        const deadline = Date.now() + 12000;
        while (mounted.current && sessionEpochRef.current === originEpoch) {
          const probe = await request({ kind: 'get_agent_selection' }).catch(() => null);
          if (!mounted.current || sessionEpochRef.current !== originEpoch) return;
          if (probe?.kind === 'agent_selection') {
            if (probe.ready) {
              canSend = true;
              onAgentSwitched?.();
              void onAgentSettingsChanged();
              break;
            }
            const stillChecking = probe.switching || probe.configuration_state === 'checking';
            if (!stillChecking || Date.now() >= deadline) {
              onAgentSwitched?.();
              break;
            }
          } else {
            break;
          }
          await new Promise(resolve => setTimeout(resolve, 250));
          if (!mounted.current || sessionEpochRef.current !== originEpoch) return;
        }
      }
      if (!mounted.current || sessionEpochRef.current !== originEpoch) return;
      if (!canSend) {
        setError(`当前 ${harnessName} 尚未就绪，可点击上方代理胶囊一键启用或检测，也可直接输入本地控制指令。`);
        return;
      }
      const sourceItems = baseItems ?? itemsRef.current;
      const history: ChatHistoryTurn[] = sourceItems
        .filter((it): it is Extract<ChatTimelineItem, { kind: 'llm' }> => it.kind === 'llm' && !it.entry.pending && !it.entry.stopping && it.entry.message.state === 'answered')
        .slice(-10)
        .map(it => ({ question: it.entry.question, answer: entryAnswerText(it.entry) }))
        .filter(t => t.answer.trim().length > 0);
      const shouldInjectGraphContext = Boolean(activeGraphContext && !graphContextApplied);
      const maxBytes = history.length > 0 || attachments.length > 0 ? 14800 : 28000;
      const payloadText = shouldInjectGraphContext
        ? prependGraphContextToPrompt(question, activeGraphContext, maxBytes)
        : question;
      const action =
        history.length > 0
          ? { kind: 'chat_send_with_history' as const, text: payloadText, event_refs: refs, input_ids: attachments.map(f => f.id), history }
          : attachments.length > 0
            ? { kind: 'chat_send_with_inputs' as const, text: payloadText, event_refs: refs, input_ids: attachments.map(f => f.id) }
            : { kind: 'chat_send' as const, text: payloadText, event_refs: refs };
      const view = await request(action, id);
      const accepted = view.kind === 'chat_accepted' && view.run_id === id;
      if (!mounted.current || sessionEpochRef.current !== originEpoch) {
        if (accepted) {
          void request({ kind: 'chat_close', id }).catch(() => {});
        }
        return;
      }
      if (!accepted) throw Error('问题接收回执不匹配。');
      if (shouldInjectGraphContext) setGraphContextApplied(true);
      const newEntry: ChatEntry = {
        id,
        question,
        pending: true,
        createdAtMs,
        modelLabel: model || harnessName,
        message: {
          id,
          state: 'retrieving',
          detail: '',
          answer: null,
          markdown: null,
          execution_mode: codexMode,
          tool_steps: [],
          pending_approval: null,
          citations: [],
          query_revision: 1,
          can_adjust: false,
          scope_label: '',
        },
      };
      setThinkingByTurn(prev => {
        if (!(id in prev)) return prev;
        const copy = { ...prev };
        delete copy[id];
        return copy;
      });
      setItems(old => [...(baseItems ?? old), { kind: 'llm', id, createdAtMs, entry: newEntry }]);
      attachmentRefs.current = [];
      setAttachments([]);
      if (isFromComposer) setInput('', rawComposerVal);
      onRemoveQuote();
    } catch (failure) {
      if (!mounted.current || sessionEpochRef.current !== originEpoch) return;
      const msg = humanizeUiError(failure, '本轮对话未能完成（本机数据安全），请重试。');
      const code = (failure as { code?: string }).code ?? '';
      setError(msg);
      setErrorCode(code);
      const failedEntry: ChatEntry = {
        id,
        question,
        pending: false,
        closed: true,
        createdAtMs,
        modelLabel: model || harnessName,
        message: {
          id,
          state: 'failed',
          detail: msg,
          error_code: code || undefined,
          answer: null,
          markdown: null,
          execution_mode: codexMode,
          tool_steps: [],
          pending_approval: null,
          citations: [],
          query_revision: 1,
          can_adjust: false,
          scope_label: '',
        },
      };
      setItems(old => [...(baseItems ?? old), { kind: 'llm', id, createdAtMs, entry: failedEntry }]);
      if (isFromComposer) setInput('', rawComposerVal);
      onRemoveQuote();
    } finally {
      if (mounted.current && sessionEpochRef.current === originEpoch) setSubmitting(false);
    }
  }
  const submitPromptRef = useRef(submitPrompt);
  submitPromptRef.current = submitPrompt;

  async function stopActiveEntry(entry: ChatEntry) {
    if (entry.stopping || entry.closed) return;
    const liveThink = thinkingByTurnRef.current[entry.id];
    setThinkingByTurn(prev => {
      if (!(entry.id in prev)) return prev;
      const copy = { ...prev };
      delete copy[entry.id];
      return copy;
    });
    // Immediately mark stopped & release active lock so session switching is never blocked
    setItems(old =>
      old.map(it =>
        it.kind === 'llm' && it.id === entry.id
          ? {
              ...it,
              entry: {
                ...it.entry,
                pending: false,
                stopping: false,
                closed: true,
                message: {
                  ...it.entry.message,
                  state: 'stopped',
                  detail: it.entry.message.markdown ? '已保留已生成的部分内容。' : '已停止本次生成。',
                  thinking_summary: it.entry.message.thinking_summary || (liveThink?.trim() ? liveThink : undefined),
                  pending_approval: null,
                  can_adjust: false,
                },
              },
            }
          : it,
      ),
    );
    void request({ kind: 'chat_close', id: entry.id }).catch(() => {});
  }

  const deleteTurnById = useCallback((targetId: string) => {
    const originEpoch = sessionEpochRef.current;
    const prevSnapshot = itemsRef.current;
    const hit = prevSnapshot.find(it => it.id === targetId);
    if (!hit) return;
    if (hit.kind === 'llm' && !hit.entry.closed && !hit.entry.restored) {
      void request({ kind: 'chat_close', id: hit.id }).catch(() => {});
    }
    setItems(old => old.filter(it => it.id !== targetId));
    setDrawer(d => (d?.messageId === targetId ? null : d));
    toast('已删除该轮对话', {
      duration: 5000,
      action: {
        label: '撤销',
        onClick: () => {
          if (!mounted.current || sessionEpochRef.current !== originEpoch) return;
          setItems(prevSnapshot);
        },
      },
    });
  }, []);

  const regenerateTurn = useCallback((targetId: string, promptText: string) => {
    const idx = itemsRef.current.findIndex(it => it.id === targetId);
    if (idx < 0 || hasPendingRef.current || submittingRef.current) return;
    const prefix = itemsRef.current.slice(0, idx);
    setDrawer(null);
    void submitPromptRef.current(promptText, prefix);
  }, []);

  const toggleSources = useCallback((messageId: string, citations: ChatCitation[], activeId: string | null = null) => {
    setDrawer(current => {
      if (current && current.messageId === messageId && activeId === null) return null;
      return { messageId, citations, activeId };
    });
  }, []);

  const handleDecideApproval = useCallback(
    (entryId: string, requestId: string, approve: boolean) => {
      void decideApproval(entryId, requestId, approve);
    },
    [decideApproval],
  );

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

  const phases = useMemo(() => phaseLabels(harnessName), [harnessName]);
  const codexMode: CodexExecutionMode = effectiveSettings?.execution_mode ?? 'request_approval';
  const memoryConnected = !!effectiveSettings?.background_enabled && (effectiveSettings.memory_enabled ?? true);
  useEffect(() => { if (memoryConnected) setMemoryHintDismissed(false); }, [memoryConnected]);
  const showMemoryTopBanner = Boolean(ready && effectiveSettings && !memoryConnected && !memoryHintDismissed);
  const workspaceFull = effectiveSettings?.workspace_label || '默认工作区 (exports)';
  const shortWorkspace = effectiveSettings?.workspace_custom ? splitSourcePath(workspaceFull).name || workspaceFull : '默认工作区';
  const isEmpty = items.length === 0 && !folderImportActive && !audioAttrExpanded;

  const composerAlerts = (
    <>
      {!ready && checking && (
        <InlineAlert tone="info" role="status" message={`正在核对 ${harnessName} 连接与权限，稍候即可对话…`} />
      )}
      {!folderImportActive && !ready && !checking && (
        <InlineAlert
          tone="warning"
          role="status"
          message={
            connectionError ||
            (configurationState === 'failed'
              ? `${harnessName} 连接校验未通过，可点击上方胶囊「一键检测」或前往模型设置核对。`
              : `${harnessName} 尚未就绪，点击上方代理胶囊即可立即启用或检测（本地控制指令可直接使用）。`)
          }
          actionLabel="前往配置"
          onAction={onModelSettings}
        />
      )}
      {showMemoryTopBanner && (
        <InlineAlert
          tone="warning"
          role="status"
          message={`当前未授权 ${harnessName} 读取本机记忆与导入资料，开启后即可结合工作记忆回答。`}
          actionLabel={enablingMemory ? '正在开启…' : '开启记忆库访问'}
          onAction={() => void enableMemoryAccess()}
          onDismiss={() => setMemoryHintDismissed(true)}
        />
      )}
      {error && (() => {
        const isBudgetErr = isEgressBudgetError(errorCode, error);
        return (
          <InlineAlert
            tone="warning"
            message={isBudgetErr ? resolveEgressBudgetMessage(error) : error}
            actionLabel={
              errorCode === 'memory_disabled'
                ? '前往开启工作记忆 →'
                : isBudgetErr
                  ? EGRESS_BUDGET_ACTION_LABEL
                  : undefined
            }
            onAction={
              errorCode === 'memory_disabled'
                ? () => workspace.onSettings('memory')
                : isBudgetErr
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
      quoteLabel={quote?.title}
      quoteRemoveVariant="icon"
      onRemoveQuote={onRemoveQuote}
      onSubmit={() => void submitPrompt()}
    >
        <QuestionAttachments
          files={attachments}
          active={active}
          disabled={!ready || submitting || hasPending}
          onChange={setAttachments}
          onBusy={setAttachmentBusy}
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
                allowReadOnly
                mode={codexMode}
                disabled={!ready || updatingMode || hasPending}
                onChange={m => void changeMode(m)}
              />
              {codexMode !== 'read_only' && (
                <div className="composer-workspace" title={`工作目录：${workspaceFull}`}>
                  <button
                    type="button"
                    className="composer-workspace-btn"
                    disabled={!ready || updatingMode || hasPending}
                    onClick={() => void chooseWorkspace()}
                    aria-label={`选择工作目录，当前 ${workspaceFull}`}
                  >
                    <FolderOpen size={13} strokeWidth={1.75} aria-hidden="true" />
                    <span>{shortWorkspace}</span>
                  </button>
                  {effectiveSettings?.workspace_custom && (
                    <button
                      type="button"
                      className="composer-workspace-clear"
                      title="恢复默认工作区 (exports)"
                      aria-label="恢复默认工作区"
                      disabled={!ready || updatingMode || hasPending}
                      onClick={() => void clearWorkspace()}
                    >
                      ×
                    </button>
                  )}
                </div>
              )}
              {ready && effectiveSettings && (
                memoryConnected ? (
                  <span className="composer-memory-pill is-connected-dot" title="已允许读取本机记忆与导入资料">
                    <span className="composer-memory-dot" aria-hidden="true" />
                    <span>已连记忆库</span>
                  </span>
                ) : (
                  <button
                    type="button"
                    className={`composer-memory-pill${showMemoryTopBanner ? ' is-off-subtle' : ' is-off'}`}
                    disabled={enablingMemory}
                    onClick={() => void enableMemoryAccess()}
                    title="点击一键开启记忆库与导入资料访问"
                  >
                    未连记忆库
                  </button>
                )
              )}
              <ChatSendControls
                isPending={Boolean(activePending)}
                onStop={() => { if (activePending) void stopActiveEntry(activePending); }}
                sendDisabled={submitting || attachmentBusy || attachments.some(f => !f.units) || !input.trim()}
              />
            </>
          }
        >
          <ChatComposerTextarea
            textareaRef={draft}
            id="chat-input"
            value={input}
            active={active}
            memoryReady={memoryReady}
            composingRef={composing}
            maxLength={5400}
            placeholder={codexMode === 'read_only' ? '说说你想了解什么，输入 / 唤出模板或 @ 引用图谱实体…' : `说说你想了解什么、输入 / 唤出模板、@ 引用实体，或让 ${harnessName} 处理工作…`}
            onChange={setInput}
            onSubmit={() => void submitPrompt()}
            getLastQuestion={() => [...itemsRef.current].reverse().map(it => (it.kind === 'llm' ? it.entry.question : it.turn.question))[0]}
          />
        </QuestionAttachments>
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
      className="dialogue chat-pane"
      hidden={!active}
      aria-label={`${harnessName} 对话`}
      {...dropOverlay.dragHandlers}
      onDrop={e => void handleHtmlDrop(e)}
    >
      <ChatToolbarHeader
        returnTrailLabel={returnTrailLabel}
        onReturnTrail={onReturnTrail}
        connectionSlot={
          <ConversationConnection
            route={harnessName}
            model={model || provider}
            ready={ready}
            checking={checking}
            selection={selection}
            agentSettings={effectiveSettings}
            onSettings={onModelSettings}
            onSwitched={onAgentSwitched}
          />
        }
        newDisabled={false}
        hideNewSession={isEmpty}
        onNewSession={() => startNewSession()}
      />

      <div className="chat-content-body">
        <ChatDropOverlay visible={dropOverlay.draggingOver} />
        <div className="chat-shell-main">
          {isEmpty ? (
            <ChatEmptyStage
              title={`向 ${harnessName} 提问或交办工作`}
              subtitle="问工作记忆、管采集设备，或直接交办任务"
              disabled={submitting}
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
              onPickPrompt={q => void submitPrompt(q)}
              onStartFolderImport={() => void launchFolderImport()}
              composer={composerElement}
            />
          ) : (
            <>
              <div className="chat-scroll-viewport" aria-label="对话消息" ref={follow.ref} onScroll={follow.onScroll}>
                <div className="chat-thread-inner">
                  {graphContextBanner}
                  <ChatAudioAttributionSession
                    memoryReady={memoryReady}
                    openTriggerNonce={effectiveAudioAttrNonce}
                    onResolved={onDataChanged}
                    onExpandedChange={setAudioAttrExpanded}
                  />
                  {items.map(item => {
                    if (item.kind === 'local') {
                      const turn = item.turn;
                      return (
                        <ChatLocalTurnItem
                          key={turn.id}
                          turn={turn}
                          active={active}
                          disabled={submitting || hasPending}
                          appControlHost={appControlHost}
                          workspace={workspace}
                          onPreparationTask={onPreparationTask}
                          onEditResend={nextText => regenerateTurn(turn.id, nextText)}
                          onDelete={() => deleteTurnById(turn.id)}
                          onUpdateCard={nextCard => setItems(old => old.map(it => (it.kind === 'local' && it.id === turn.id && it.turn.kind === 'app_control' ? { ...it, turn: { ...it.turn, card: nextCard } } : it)))}
                          onUpdateView={nextView => setItems(old => old.map(it => (it.kind === 'local' && it.id === turn.id && it.turn.kind === 'workspace' ? { ...it, turn: { ...it.turn, view: nextView } } : it)))}
                        />
                      );
                    }

                    const isLastItem = items[items.length - 1]?.id === item.entry.id;
                    return (
                      <ChatLlmTurnArticle
                        key={item.entry.id}
                        entry={item.entry}
                        liveThinking={thinkingByTurn[item.entry.id]}
                        harnessName={harnessName}
                        phases={phases}
                        submitting={submitting}
                        hasPending={hasPending}
                        approvingId={approvingId}
                        drawerMessageId={drawer?.messageId ?? null}
                        isLatestTurn={isLastItem}
                        onRegenerate={regenerateTurn}
                        onDelete={deleteTurnById}
                        onDecideApproval={handleDecideApproval}
                        onToggleSources={toggleSources}
                        onAdjust={setAdjust}
                        onSelectFollowup={q => void submitPrompt(q)}
                        completedCommitmentIds={completedCommitmentIds}
                        onCompleteCommitment={handleCompleteCommitment}
                        onInspectSource={handleInspectInsightSource}
                        onModelSettings={handleModelSettings}
                      />
                    );
                  })}
                  {folderImportActive && (
                    <ChatFolderImportSession
                      trigger={effectiveFolderTrigger}
                      sessionId={sessionId}
                      onOpenGraphNode={nid => {
                        if (onOpenGraphNode) onOpenGraphNode(nid);
                        else appControlHost.onNavigate('graph');
                      }}
                      onCompleted={onDataChanged}
                      onDismiss={handleDismissFolderImport}
                    />
                  )}
                  {submitting && !hasPending && <TurnFeedback label="正在思考…" active />}
                </div>
              </div>
              <ScrollToBottomPill visible={!follow.atLatest} streaming={Boolean(activePending || submitting)} onJump={follow.jump} />
              {adjust && llmEntries.find(e => e.id === adjust && e.message.can_adjust) && (
                <ScopeAdjust
                  message={llmEntries.find(e => e.id === adjust)!.message}
                  onClose={() => setAdjust(null)}
                  onApplied={revision => {
                    setDrawer(d => (d?.messageId === adjust ? null : d));
                    setThinkingByTurn(prev => {
                      if (!adjust || !(adjust in prev)) return prev;
                      const copy = { ...prev };
                      delete copy[adjust];
                      return copy;
                    });
                    setItems(old =>
                      old.map(it =>
                        it.kind === 'llm' && it.id === adjust
                          ? {
                              ...it,
                              entry: {
                                ...it.entry,
                                pending: true,
                                message: {
                                  ...it.entry.message,
                                  state: 'retrieving',
                                  detail: '正在按本次范围重新查询…',
                                  answer: null,
                                  markdown: null,
                                  thinking_summary: undefined,
                                  pending_approval: null,
                                  citations: [],
                                  can_adjust: false,
                                  query_revision: Math.max(it.entry.message.query_revision, revision),
                                },
                              },
                            }
                          : it,
                      ),
                    );
                    setAdjust(null);
                  }}
                />
              )}
              {composerElement}
            </>
          )}
        </div>
        {drawer && (
          <SourcesDrawer
            citations={drawer.citations}
            activeCitationId={drawer.activeId}
            crossModalLinks={llmEntries.find(e => e.id === drawer.messageId)?.message.cross_modal_links}
            onClose={() => setDrawer(null)}
          />
        )}
      </div>
    </section>
  );
}
