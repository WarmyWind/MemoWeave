import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Calendar,
  CheckSquare,
  Clock,
  Command,
  FileText,
  FolderOpen,
  FolderPlus,
  History,
  Keyboard,
  MessageSquare,
  Moon,
  Pin,
  Plug,
  Radio,
  Search,
  Settings,
  Share2,
  SlidersHorizontal,
  Sparkles,
  SquarePen,
  Sun,
  Users,
  X,
} from 'lucide-react';
import {
  request,
  type QuickSearchEvidence,
  type QuickSearchResults,
  type SavedChatSession,
} from '../../bridge';
import { resolvedAppearanceMode, type Appearance } from '../appearance/appearance';
import {
  searchSettingsItems,
  settingsGroups,
  type SettingsTarget,
} from '../settings/settingsMeta';
import {
  buildInstantActions,
  clearRecentPaletteJumps,
  filterInstantActions,
  formatLocalIsoDate,
  formatRelativeSessionTime,
  parseTimelineDateJump,
  readRecentPaletteJumps,
  recordRecentPaletteJump,
  searchSavedChatSessions,
  type CommandActionId,
  type RecentPaletteJump,
} from './commandPaletteHelpers';
import {
  buildAskPromptForEntity,
  buildAskPromptForEvent,
  buildAskPromptForEvidence,
  buildAskPromptForFact,
  buildAskPromptForTask,
  countQuickSearchFilters,
  filterQuickSearchResults,
  QUICK_SEARCH_FILTERS,
  type QuickSearchSourceFilter,
} from './quickSearchHelpers';
import './search.css';

type Props = {
  open: boolean;
  memoryReady: boolean;
  chatSessions?: SavedChatSession[];
  appearance?: Appearance;
  today?: string;
  capturePaused?: boolean;
  captureBlocked?: boolean;
  proactiveEnabled?: boolean;
  onClose: () => void;
  onOpenMemorySettings: () => void;
  onOpenTask: (id: string) => void;
  onOpenEvent: (id: string) => void;
  onOpenGraph: () => void;
  onOpenGraphNode?: (nodeId: string) => void;
  onAskChat: (prompt: string) => void;
  onNewChat?: () => void;
  onSelectChatSession?: (session: SavedChatSession) => void;
  onOpenTimelineDate?: (date: string) => void;
  onOpenCommitments?: () => void;
  onOpenWeeklyBriefing?: () => void;
  onOpenDeepWeave?: () => void;
  onOpenPeople?: () => void;
  onOpenTasksDrawer?: () => void;
  onOpenSettingsTarget?: (target: SettingsTarget) => void;
  onStartFolderImport?: () => void;
  onAppearanceChange?: (next: Appearance) => void;
  onToggleCapture?: () => void;
  onOpenShortcuts?: () => void;
};

type PaletteEntry = {
  key: string;
  category: string;
  title: string;
  subtitle?: string;
  previewText?: string;
  badges?: string[];
  shortcut?: string;
  primaryLabel: string;
  canAsk: boolean;
  activate: () => void;
  ask?: () => void;
};

const entityKindLabels: Record<string, string> = {
  project: '项目',
  person: '人物',
  topic: '主题',
  decision: '决策',
  note: '笔记',
  event: '事件',
  task: '任务',
  document: '文档',
};

function cleanSnippet(raw: string): string {
  return raw
    .replace(/^#{1,6}\s+/gm, '')
    .replace(/^\s*[-*+]\s+\[[ xX]\]\s+/gm, '☐ ')
    .replace(/^\s*[-*+]\s+/gm, '• ')
    .replace(/\*\*(.*?)\*\*/g, '$1')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/\n+/g, ' ')
    .replace(/\s{2,}/g, ' ')
    .replace(/^\d{1,3}-\d{2}-\d{2}\s*/, '')
    .replace(/^[·•\s—\-:：,，.。;；]+/, '')
    .trim();
}

function HighlightedText({ text, query }: { text: string; query: string }) {
  const cleaned = cleanSnippet(text);
  const trimmed = query.trim();
  if (!trimmed) return <>{cleaned}</>;
  const lower = cleaned.toLowerCase();
  const needle = trimmed.toLowerCase();
  const parts: Array<{ value: string; hit: boolean }> = [];
  let cursor = 0;
  while (cursor < cleaned.length) {
    const idx = lower.indexOf(needle, cursor);
    if (idx === -1) {
      parts.push({ value: cleaned.slice(cursor), hit: false });
      break;
    }
    if (idx > cursor) parts.push({ value: cleaned.slice(cursor, idx), hit: false });
    parts.push({ value: cleaned.slice(idx, idx + trimmed.length), hit: true });
    cursor = idx + trimmed.length;
  }
  return (
    <>
      {parts.map((part, index) =>
        part.hit ? <mark key={index}>{part.value}</mark> : <span key={index}>{part.value}</span>,
      )}
    </>
  );
}

function ActionIcon({ id, effectiveTheme }: { id: CommandActionId; effectiveTheme: 'light' | 'dark' }) {
  const p = { size: 14, strokeWidth: 1.85, 'aria-hidden': true as const };
  switch (id) {
    case 'new_chat': return <SquarePen {...p} />;
    case 'toggle_capture': return <Radio {...p} />;
    case 'toggle_theme': return effectiveTheme === 'dark' ? <Sun {...p} /> : <Moon {...p} />;
    case 'theme_light': return <Sun {...p} />;
    case 'theme_dark': return <Moon {...p} />;
    case 'theme_system': return <SlidersHorizontal {...p} />;
    case 'import_folder': return <FolderPlus {...p} />;
    case 'open_graph': return <Share2 {...p} />;
    case 'open_timeline':
    case 'open_timeline_today': return <Calendar {...p} />;
    case 'open_commitments': return <Clock {...p} />;
    case 'open_weekly_briefing': return <Sparkles {...p} />;
    case 'open_deep_weave': return <Sparkles {...p} />;
    case 'open_local_mcp': return <Plug {...p} />;
    case 'open_people': return <Users {...p} />;
    case 'open_tasks': return <CheckSquare {...p} />;
    case 'open_watched_folders': return <FolderOpen {...p} />;
    case 'open_shortcuts': return <Keyboard {...p} />;
    case 'open_settings': return <Settings {...p} />;
    default: return <Command {...p} />;
  }
}

function RecentIcon({ kind }: { kind: RecentPaletteJump['kind'] }) {
  const p = { size: 13.5, strokeWidth: 1.85, 'aria-hidden': true as const };
  switch (kind) {
    case 'chat': return <MessageSquare {...p} />;
    case 'graph_node': return <Share2 {...p} />;
    case 'event': return <Clock {...p} />;
    case 'task': return <CheckSquare {...p} />;
    case 'settings': return <Settings {...p} />;
    case 'date': return <Calendar {...p} />;
    default: return <History {...p} />;
  }
}

export function QuickSearchModal({
  open,
  memoryReady,
  chatSessions = [],
  appearance,
  today,
  capturePaused = false,
  captureBlocked = false,
  proactiveEnabled = false,
  onClose,
  onOpenMemorySettings,
  onOpenTask,
  onOpenEvent,
  onOpenGraph,
  onOpenGraphNode,
  onAskChat,
  onNewChat,
  onSelectChatSession,
  onOpenTimelineDate,
  onOpenCommitments,
  onOpenWeeklyBriefing,
  onOpenDeepWeave,
  onOpenPeople,
  onOpenTasksDrawer,
  onOpenSettingsTarget,
  onStartFolderImport,
  onAppearanceChange,
  onToggleCapture,
  onOpenShortcuts,
}: Props) {
  const [query, setQuery] = useState('');
  const [sourceFilter, setSourceFilter] = useState<QuickSearchSourceFilter>('all');
  const [results, setResults] = useState<QuickSearchResults | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const [activeIndex, setActiveIndex] = useState(0);
  const [recentJumps, setRecentJumps] = useState<RecentPaletteJump[]>(() => readRecentPaletteJumps());
  const modalRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const navigatedOutRef = useRef(false);
  const generation = useRef(0);
  const pointerPos = useRef<{ x: number; y: number } | null>(null);

  const effectiveTheme = resolvedAppearanceMode(appearance?.mode ?? 'light');
  const appearanceMode = appearance?.mode ?? 'light';

  const closeWithRestore = useCallback((restoreFocus = true) => {
    navigatedOutRef.current = !restoreFocus;
    onClose();
    if (restoreFocus) {
      const prev = previousFocusRef.current;
      requestAnimationFrame(() => {
        if (prev && prev.isConnected) prev.focus({ preventScroll: true });
      });
    }
  }, [onClose]);

  const logRecent = useCallback((jump: Omit<RecentPaletteJump, 'savedAtMs'>) => {
    setRecentJumps(recordRecentPaletteJump(jump));
  }, []);

  function activateByPointer(idx: number, clientX: number, clientY: number) {
    if (idx < 0) return;
    const prev = pointerPos.current;
    if (prev && Math.abs(prev.x - clientX) < 3 && Math.abs(prev.y - clientY) < 3) return;
    pointerPos.current = { x: clientX, y: clientY };
    setActiveIndex(idx);
  }

  const askPrompt = useCallback((prompt: string) => {
    onAskChat(prompt);
    closeWithRestore(false);
  }, [onAskChat, closeWithRestore]);

  const askWithEvidence = useCallback((item: QuickSearchEvidence) => {
    askPrompt(buildAskPromptForEvidence(item));
  }, [askPrompt]);

  const runInstantAction = useCallback((id: CommandActionId) => {
    switch (id) {
      case 'new_chat':
        onNewChat?.();
        closeWithRestore(false);
        return;
      case 'toggle_capture':
        if (captureBlocked && onOpenSettingsTarget) {
          onOpenSettingsTarget('capture');
          closeWithRestore(false);
          return;
        }
        onToggleCapture?.();
        closeWithRestore(true);
        return;
      case 'toggle_theme':
        if (appearance && onAppearanceChange) {
          const nextMode = effectiveTheme === 'dark' ? 'light' : 'dark';
          onAppearanceChange({ ...appearance, mode: nextMode });
        }
        closeWithRestore(true);
        return;
      case 'theme_light':
        if (appearance && onAppearanceChange) onAppearanceChange({ ...appearance, mode: 'light' });
        closeWithRestore(true);
        return;
      case 'theme_dark':
        if (appearance && onAppearanceChange) onAppearanceChange({ ...appearance, mode: 'dark' });
        closeWithRestore(true);
        return;
      case 'theme_system':
        if (appearance && onAppearanceChange) onAppearanceChange({ ...appearance, mode: 'system' });
        closeWithRestore(true);
        return;
      case 'import_folder':
        closeWithRestore(false);
        onStartFolderImport?.();
        return;
      case 'open_graph':
        onOpenGraph();
        closeWithRestore(false);
        return;
      case 'open_timeline':
      case 'open_timeline_today': {
        const targetDate = today && /^\d{4}-\d{2}-\d{2}$/.test(today) ? today : formatLocalIsoDate();
        if (onOpenTimelineDate) {
          logRecent({ id: `date:${targetDate}`, kind: 'date', label: `今日时间线 (${targetDate})`, targetId: targetDate });
          onOpenTimelineDate(targetDate);
        }
        closeWithRestore(false);
        return;
      }
      case 'open_commitments':
        onOpenCommitments?.();
        closeWithRestore(false);
        return;
      case 'open_weekly_briefing':
        onOpenWeeklyBriefing?.();
        closeWithRestore(false);
        return;
      case 'open_deep_weave':
        onOpenDeepWeave?.();
        closeWithRestore(false);
        return;
      case 'open_local_mcp':
        if (onOpenSettingsTarget) {
          logRecent({ id: 'settings:local_mcp', kind: 'settings', label: '外部代理 MCP 接入', subtitle: '进阶与开发者选项', targetId: 'local_mcp' });
          onOpenSettingsTarget('local_mcp');
        } else {
          onOpenMemorySettings();
        }
        closeWithRestore(false);
        return;
      case 'open_people':
        onOpenPeople?.();
        closeWithRestore(false);
        return;
      case 'open_tasks':
        onOpenTasksDrawer?.();
        closeWithRestore(false);
        return;
      case 'open_watched_folders':
        if (onOpenSettingsTarget) {
          logRecent({ id: 'settings:watched_folders', kind: 'settings', label: '监控工作目录', subtitle: '记忆与资料', targetId: 'watched_folders' });
          onOpenSettingsTarget('watched_folders');
        } else {
          onOpenMemorySettings();
        }
        closeWithRestore(false);
        return;
      case 'open_shortcuts':
        closeWithRestore(false);
        onOpenShortcuts?.();
        return;
      case 'open_settings':
        if (onOpenSettingsTarget) onOpenSettingsTarget('capture');
        else onOpenMemorySettings();
        closeWithRestore(false);
        return;
    }
  }, [
    appearance,
    captureBlocked,
    closeWithRestore,
    effectiveTheme,
    logRecent,
    onAppearanceChange,
    onNewChat,
    onOpenGraph,
    onOpenMemorySettings,
    onOpenPeople,
    onOpenSettingsTarget,
    onOpenTasksDrawer,
    onOpenTimelineDate,
    onOpenCommitments,
    onOpenWeeklyBriefing,
    onOpenDeepWeave,
    onStartFolderImport,
    onToggleCapture,
    onOpenShortcuts,
    today,
  ]);

  const runRecentJump = useCallback((jump: RecentPaletteJump) => {
    logRecent({ id: jump.id, kind: jump.kind, label: jump.label, subtitle: jump.subtitle, targetId: jump.targetId });
    if (jump.kind === 'chat') {
      const hit = chatSessions.find(s => s.id === jump.targetId);
      if (hit && onSelectChatSession) {
        onSelectChatSession(hit);
        closeWithRestore(false);
        return;
      }
    } else if (jump.kind === 'graph_node') {
      if (onOpenGraphNode) onOpenGraphNode(jump.targetId);
      else onOpenGraph();
      closeWithRestore(false);
      return;
    } else if (jump.kind === 'event') {
      onOpenEvent(jump.targetId);
      closeWithRestore(false);
      return;
    } else if (jump.kind === 'task') {
      onOpenTask(jump.targetId);
      closeWithRestore(false);
      return;
    } else if (jump.kind === 'settings') {
      if (onOpenSettingsTarget) onOpenSettingsTarget(jump.targetId as SettingsTarget);
      else onOpenMemorySettings();
      closeWithRestore(false);
      return;
    } else if (jump.kind === 'date' && onOpenTimelineDate) {
      onOpenTimelineDate(jump.targetId);
      closeWithRestore(false);
      return;
    }
    closeWithRestore(true);
  }, [
    chatSessions,
    closeWithRestore,
    logRecent,
    onOpenEvent,
    onOpenGraph,
    onOpenGraphNode,
    onOpenMemorySettings,
    onOpenSettingsTarget,
    onOpenTask,
    onOpenTimelineDate,
    onSelectChatSession,
  ]);

  const trimmedQuery = query.trim();
  const isAllFilter = sourceFilter === 'all';

  const allActions = useMemo(
    () =>
      buildInstantActions({
        effectiveTheme,
        appearanceMode,
        capturePaused,
        captureBlocked,
        proactiveEnabled,
        today,
      }),
    [effectiveTheme, appearanceMode, capturePaused, captureBlocked, proactiveEnabled, today],
  );

  const matchedActions = useMemo(
    () => (isAllFilter ? filterInstantActions(allActions, trimmedQuery) : []),
    [allActions, trimmedQuery, isAllFilter],
  );

  const dateJump = useMemo(
    () => (isAllFilter && onOpenTimelineDate ? parseTimelineDateJump(trimmedQuery, today) : null),
    [trimmedQuery, today, isAllFilter, onOpenTimelineDate],
  );

  const matchedChats = useMemo(
    () => (isAllFilter && onSelectChatSession ? searchSavedChatSessions(chatSessions, trimmedQuery, trimmedQuery ? 5 : 3) : []),
    [chatSessions, trimmedQuery, isAllFilter, onSelectChatSession],
  );

  const matchedSettings = useMemo(
    () => (isAllFilter && trimmedQuery && onOpenSettingsTarget ? searchSettingsItems(trimmedQuery).slice(0, 4) : []),
    [trimmedQuery, isAllFilter, onOpenSettingsTarget],
  );

  const visibleRecents = useMemo(() => {
    if (trimmedQuery || !isAllFilter) return [];
    return recentJumps.filter(j => {
      if (j.kind === 'chat') return chatSessions.some(s => s.id === j.targetId);
      return true;
    });
  }, [trimmedQuery, isAllFilter, recentJumps, chatSessions]);

  const filtered = useMemo(
    () => filterQuickSearchResults(results, sourceFilter),
    [results, sourceFilter],
  );
  const filterCounts = useMemo(
    () => countQuickSearchFilters(results),
    [results],
  );

  const entries = useMemo<PaletteEntry[]>(() => {
    const list: PaletteEntry[] = [];

    if (!trimmedQuery && isAllFilter) {
      for (const jump of visibleRecents) {
        list.push({
          key: `recent:${jump.kind}:${jump.targetId}`,
          category: '最近跳转',
          title: jump.label,
          subtitle: jump.subtitle || '上次访问的工作位置',
          previewText: jump.subtitle ? `${jump.label} · ${jump.subtitle}` : `快速回到「${jump.label}」`,
          badges: ['最近'],
          primaryLabel: '立即前往',
          canAsk: false,
          activate: () => runRecentJump(jump),
        });
      }
    }

    if (dateJump && onOpenTimelineDate) {
      list.push({
        key: `date:${dateJump.date}`,
        category: '日期直达',
        title: dateJump.label,
        subtitle: dateJump.hint,
        previewText: `切换时间线到 ${dateJump.date}，快速查看当日工作手记、会议纪要与资料记录。`,
        badges: ['时间线', dateJump.date],
        primaryLabel: '打开当日时间线',
        canAsk: true,
        activate: () => {
          logRecent({ id: `date:${dateJump.date}`, kind: 'date', label: dateJump.label, subtitle: '时间线', targetId: dateJump.date });
          onOpenTimelineDate(dateJump.date);
          closeWithRestore(false);
        },
        ask: () => askPrompt(`请结合本地工作记忆，帮我梳理 ${dateJump.date} 当天的主要工作进展、会议结论与待跟进事项。`),
      });
    }

    for (const action of matchedActions) {
      list.push({
        key: `action:${action.id}`,
        category: '快捷操作',
        title: action.label,
        subtitle: action.description,
        previewText: action.description,
        badges: [action.badge],
        shortcut: action.shortcut,
        primaryLabel: '执行操作',
        canAsk: false,
        activate: () => runInstantAction(action.id),
      });
    }

    for (const match of matchedChats) {
      const s = match.session;
      const relTime = formatRelativeSessionTime(s.updated_at_ms);
      const turnSummary = `${s.turns.length} 轮对话${relTime ? ` · ${relTime}` : ''}`;
      const lastTurn = s.turns[s.turns.length - 1];
      const richPreview = match.snippet || (lastTurn ? cleanSnippet(lastTurn.answer || lastTurn.question).slice(0, 180) : '点击继续这段历史对话');
      list.push({
        key: `chat:${s.id}`,
        category: trimmedQuery ? '历史对话' : '最近对话',
        title: s.title || '未命名对话',
        subtitle: turnSummary,
        previewText: richPreview,
        badges: [
          ...(s.pinned ? ['已置顶'] : []),
          ...(s.source === 'mobile' || s.backend === 'mobile' ? ['手机同步'] : []),
          `${s.turns.length} 轮`,
        ],
        primaryLabel: '打开对话',
        canAsk: false,
        activate: () => {
          logRecent({ id: `chat:${s.id}`, kind: 'chat', label: s.title || '未命名对话', subtitle: turnSummary, targetId: s.id });
          onSelectChatSession?.(s);
          closeWithRestore(false);
        },
      });
    }

    if (results) {
      filtered.entities.forEach(entity => {
        const kindLbl = entityKindLabels[entity.kind] || entity.kind;
        const details = [
          entity.summary,
          entity.aliases.length ? `别名：${entity.aliases.join('、')}` : '',
          entity.tags.length ? entity.tags.map(t => `#${t}`).join(' ') : '',
        ].filter(Boolean).join('\n');
        list.push({
          key: `entity:${entity.node_id}`,
          category: '知识图谱实体',
          title: entity.label,
          subtitle: kindLbl,
          previewText: details || '在知识图谱中定位并展开该实体的全部关联上下文。',
          badges: [kindLbl, ...(entity.archived ? ['已归档'] : [])],
          primaryLabel: '在图谱中定位',
          canAsk: true,
          activate: () => {
            logRecent({ id: `entity:${entity.node_id}`, kind: 'graph_node', label: entity.label, subtitle: `图谱 · ${kindLbl}`, targetId: entity.node_id });
            if (onOpenGraphNode) onOpenGraphNode(entity.node_id);
            else onOpenGraph();
            closeWithRestore(false);
          },
          ask: () => askPrompt(buildAskPromptForEntity(entity)),
        });
      });

      filtered.tasks.forEach(task => {
        list.push({
          key: `task:${task.id}`,
          category: '相关待办',
          title: task.title,
          subtitle: task.due_original ? `期限：${task.due_original}` : `状态：${task.state}`,
          previewText: task.due_original
            ? `待办状态：${task.state} · 约定截止：${task.due_original}`
            : `待办状态：${task.state} · 点击在侧边待办抽屉中快速核对。`,
          badges: ['待办', task.state],
          primaryLabel: '打开待办核对',
          canAsk: true,
          activate: () => {
            logRecent({ id: `task:${task.id}`, kind: 'task', label: task.title, subtitle: '待办核对', targetId: task.id });
            onOpenTask(task.id);
            closeWithRestore(false);
          },
          ask: () => askPrompt(buildAskPromptForTask(task)),
        });
      });

      filtered.events.forEach(ev => {
        const timeStr = ev.occurred_at
          ? new Date(ev.occurred_at).toLocaleString('zh-CN', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })
          : '';
        list.push({
          key: `event:${ev.id}`,
          category: '工作记录',
          title: ev.title,
          subtitle: timeStr || '时间线记录',
          previewText: ev.detail ? cleanSnippet(ev.detail).slice(0, 220) : '定位到时间线阅读该条工作记录与原始来源。',
          badges: ['时间线', ...(timeStr ? [timeStr] : [])],
          primaryLabel: '定位到时间线',
          canAsk: true,
          activate: () => {
            logRecent({ id: `event:${ev.id}`, kind: 'event', label: ev.title, subtitle: timeStr || '时间线', targetId: ev.id });
            onOpenEvent(ev.id);
            closeWithRestore(false);
          },
          ask: () => askPrompt(buildAskPromptForEvent(ev)),
        });
      });

      filtered.facts.forEach(fact => {
        const stateLabel = fact.state === 'user_confirmed' ? '已核对' : fact.state === 'conflict' ? '待核对' : '候选';
        list.push({
          key: `fact:${fact.id}`,
          category: '记忆事实',
          title: fact.predicate,
          subtitle: stateLabel,
          previewText: fact.summary || '在知识图谱中查看该条记忆事实及关联实体。',
          badges: ['记忆事实', stateLabel],
          primaryLabel: '前往图谱查看',
          canAsk: true,
          activate: () => {
            onOpenGraph();
            closeWithRestore(false);
          },
          ask: () => askPrompt(buildAskPromptForFact(fact)),
        });
      });

      filtered.evidence.forEach((ev, index) => {
        list.push({
          key: `ev:${ev.source.stream_id}-${ev.source.sequence}-${index}`,
          category: '原文证据',
          title: ev.source_label,
          subtitle: ev.event_id ? '含时间线定位' : '原文依据片段',
          previewText: cleanSnippet(ev.exact_text).slice(0, 240),
          badges: ['原文证据'],
          primaryLabel: ev.event_id ? '定位到时间线' : '带着这段去对话',
          canAsk: true,
          activate: () => {
            if (ev.event_id) {
              logRecent({ id: `event:${ev.event_id}`, kind: 'event', label: ev.source_label, subtitle: '原文证据', targetId: ev.event_id });
              onOpenEvent(ev.event_id);
              closeWithRestore(false);
            } else {
              askWithEvidence(ev);
            }
          },
          ask: () => askWithEvidence(ev),
        });
      });
    }

    for (const item of matchedSettings) {
      const groupName = settingsGroups[item.group];
      list.push({
        key: `settings:${item.target}`,
        category: '设置直达',
        title: item.label,
        subtitle: groupName,
        previewText: item.description,
        badges: ['设置', groupName],
        primaryLabel: '打开设置项',
        canAsk: false,
        activate: () => {
          logRecent({ id: `settings:${item.target}`, kind: 'settings', label: item.label, subtitle: groupName, targetId: item.target });
          onOpenSettingsTarget?.(item.target);
          closeWithRestore(false);
        },
      });
    }

    return list;
  }, [
    trimmedQuery,
    isAllFilter,
    visibleRecents,
    dateJump,
    matchedActions,
    matchedChats,
    matchedSettings,
    results,
    filtered,
    runRecentJump,
    runInstantAction,
    logRecent,
    onOpenTimelineDate,
    onSelectChatSession,
    onOpenGraphNode,
    onOpenGraph,
    onOpenTask,
    onOpenEvent,
    onOpenSettingsTarget,
    askPrompt,
    askWithEvidence,
    closeWithRestore,
  ]);

  const entryIndex = useMemo(() => {
    const map = new Map<string, number>();
    entries.forEach((entry, idx) => map.set(entry.key, idx));
    return map;
  }, [entries]);

  const activeEntry = entries.length > 0 ? entries[Math.min(activeIndex, entries.length - 1)] : null;

  useEffect(() => {
    setActiveIndex(0);
  }, [results, sourceFilter, open, trimmedQuery]);

  useEffect(() => {
    if (!open) {
      generation.current++;
      setQuery('');
      setSourceFilter('all');
      setResults(null);
      setError('');
      setLoading(false);
      setActiveIndex(0);
      return;
    }
    navigatedOutRef.current = false;
    previousFocusRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setRecentJumps(readRecentPaletteJumps());
    setError('');
    setQuery('');
    setSourceFilter('all');
    setResults(null);
    const id = requestAnimationFrame(() => {
      inputRef.current?.focus();
    });
    return () => cancelAnimationFrame(id);
  }, [open]);

  // Capture-phase keyboard handler: guarantees Escape NEVER leaks to Chat stream cancel, respects IME, plus Tab focus trap
  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent) {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        closeWithRestore(true);
        return;
      }
      if (event.key === 'Tab' && modalRef.current) {
        const focusables = Array.from(
          modalRef.current.querySelectorAll<HTMLElement>(
            'input:not(:disabled), button:not(:disabled), [tabindex]:not([tabindex="-1"])',
          ),
        ).filter(el => el.offsetParent !== null);
        if (focusables.length > 0) {
          const first = focusables[0];
          const last = focusables[focusables.length - 1];
          if (event.shiftKey && document.activeElement === first) {
            event.preventDefault();
            last.focus();
          } else if (!event.shiftKey && document.activeElement === last) {
            event.preventDefault();
            first.focus();
          }
        }
        return;
      }
      if (!entries.length) return;
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setActiveIndex(i => {
          const next = (i + 1) % entries.length;
          bodyRef.current?.querySelector<HTMLElement>(`[data-search-index="${next}"]`)?.scrollIntoView({ block: 'nearest' });
          return next;
        });
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        setActiveIndex(i => {
          const next = (i - 1 + entries.length) % entries.length;
          bodyRef.current?.querySelector<HTMLElement>(`[data-search-index="${next}"]`)?.scrollIntoView({ block: 'nearest' });
          return next;
        });
      } else if (event.key === 'Enter' && !event.isComposing) {
        const activeEl = document.activeElement;
        if (activeEl instanceof HTMLButtonElement && activeEl !== inputRef.current) return;
        event.preventDefault();
        const item = entries[Math.min(activeIndex, entries.length - 1)];
        if (event.shiftKey && item?.ask) item.ask();
        else item?.activate();
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, closeWithRestore, entries, activeIndex]);

  useEffect(() => {
    if (!open || !memoryReady) {
      setResults(null);
      setLoading(false);
      return;
    }
    if (!trimmedQuery) {
      generation.current++;
      setResults(null);
      setError('');
      setLoading(false);
      return;
    }
    const ticket = ++generation.current;
    setLoading(true);
    setError('');
    const timer = window.setTimeout(() => {
      void request({ kind: 'quick_search', query: trimmedQuery, limit: 15 })
        .then(view => {
          if (ticket !== generation.current) return;
          if (view.kind !== 'quick_search_results') throw Error('搜索返回格式无法核对。');
          setResults(view.results);
          setError('');
        })
        .catch(failure => {
          if (ticket !== generation.current) return;
          setResults(null);
          setError((failure as Error).message);
        })
        .finally(() => {
          if (ticket === generation.current) setLoading(false);
        });
    }, 180);
    return () => {
      window.clearTimeout(timer);
    };
  }, [open, trimmedQuery, memoryReady]);

  if (!open) return null;

  const entities = filtered.entities;
  const totalHits = filterCounts.all;
  const shownHits = filtered.total;
  const hasAnyRenderedSection = entries.length > 0;

  return (
    <div
      className="quick-search-backdrop"
      role="presentation"
      onMouseDown={event => {
        if (event.target === event.currentTarget) closeWithRestore(true);
      }}
    >
      <div
        ref={modalRef}
        className="quick-search-modal"
        data-testid="command-palette-modal"
        role="dialog"
        aria-modal="true"
        aria-label="全局命令面板与记忆检索"
      >
        <div className="quick-search-header">
          <Search size={17} strokeWidth={1.85} aria-hidden="true" />
          <input
            ref={inputRef}
            type="search"
            aria-label="搜索记忆、图谱、历史对话或输入快捷命令"
            placeholder={memoryReady ? '搜索记忆、图谱、历史对话、日期或命令（如 昨天 / 深色 / 新建）…' : '搜索历史对话、设置项或输入命令（如 新建对话 / 深色主题）…'}
            value={query}
            onChange={event => setQuery(event.target.value)}
          />
          {query && (
            <button
              type="button"
              className="quick-search-clear-btn"
              aria-label="清空输入"
              onClick={() => {
                setQuery('');
                inputRef.current?.focus();
              }}
            >
              清空
            </button>
          )}
          <button
            type="button"
            className="quick-search-close-btn"
            aria-label="关闭搜索"
            title="关闭 (Esc)"
            onClick={() => closeWithRestore(true)}
          >
            <X size={15} strokeWidth={1.8} aria-hidden="true" />
          </button>
        </div>

        <div className="quick-search-meta">
          <span>
            {loading
              ? `正在检索「${trimmedQuery}」…`
              : trimmedQuery
                ? results
                  ? sourceFilter === 'all'
                    ? `共命中 ${entries.length} 项（本地记忆 ${totalHits} 条）`
                    : `当前筛选 ${shownHits} / ${totalHits} 条本地记忆`
                  : entries.length > 0
                    ? `匹配 ${entries.length} 项工作台结果`
                    : !memoryReady
                      ? '工作记忆未开启 · 仅搜索工作台命令与历史对话'
                      : '本地即时检索'
                : '快捷命令 · 最近跳转 · 本地记忆全局直达'}
          </span>
          <span className="quick-search-meta-actions">
            {!memoryReady && (
              <button
                type="button"
                className="quick-search-meta-action"
                onClick={() => {
                  closeWithRestore(false);
                  onOpenMemorySettings();
                }}
              >
                开启工作记忆
              </button>
            )}
            {memoryReady && results && !results.semantic_used && !results.semantic_available && (
              <button
                type="button"
                className="quick-search-meta-action"
                onClick={() => {
                  closeWithRestore(false);
                  onOpenMemorySettings();
                }}
              >
                开启语义检索
              </button>
            )}
          </span>
        </div>

        {memoryReady && (trimmedQuery || results) && (
          <div className="quick-search-filters" data-testid="quick-search-filter-chips" role="tablist" aria-label="检索来源类型筛选">
            {QUICK_SEARCH_FILTERS.map((f, idx) => {
              const count = results && !f.crossCutting ? filterCounts[f.id] : null;
              const active = sourceFilter === f.id;
              const prev = idx > 0 ? QUICK_SEARCH_FILTERS[idx - 1] : null;
              const showDivider = Boolean(f.crossCutting && prev && !prev.crossCutting);
              return (
                <span key={f.id} className="quick-search-filter-item">
                  {showDivider && <span className="quick-search-filter-divider" aria-hidden="true" />}
                  <button
                    type="button"
                    role="tab"
                    aria-selected={active}
                    className={`quick-search-filter-chip${active ? ' is-active' : ''}${f.crossCutting ? ' is-source-filter' : ''}`}
                    onClick={() => setSourceFilter(f.id)}
                  >
                    <span>{f.label}</span>
                    {count !== null && <span className="quick-search-filter-count">{count}</span>}
                  </button>
                </span>
              );
            })}
          </div>
        )}

        <div className="quick-search-split">
          <div className="quick-search-body" ref={bodyRef}>
            {error && (
              <p className="error" role="alert">
                {error}
              </p>
            )}

            {!trimmedQuery && isAllFilter && visibleRecents.length > 0 && (
              <section className="quick-search-group" aria-label="最近跳转">
                <div className="quick-search-group-head">
                  <h3>最近跳转</h3>
                  <button
                    type="button"
                    className="quick-search-group-clear"
                    onClick={() => {
                      clearRecentPaletteJumps();
                      setRecentJumps([]);
                    }}
                  >
                    清除
                  </button>
                </div>
                <ul>
                  {visibleRecents.map(jump => {
                    const idx = entryIndex.get(`recent:${jump.kind}:${jump.targetId}`) ?? -1;
                    const isActive = idx === activeIndex;
                    return (
                      <li key={`recent:${jump.kind}:${jump.targetId}`}>
                        <button
                          type="button"
                          data-search-index={idx}
                          aria-selected={isActive}
                          className={`quick-search-item quick-search-action-item${isActive ? ' active' : ''}`}
                          onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                          onClick={() => runRecentJump(jump)}
                        >
                          <span className="quick-search-item-icon"><RecentIcon kind={jump.kind} /></span>
                          <span className="quick-search-item-copy">
                            <strong>{jump.label}</strong>
                            {jump.subtitle && <small>{jump.subtitle}</small>}
                          </span>
                          <span className="quick-search-badge">最近</span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </section>
            )}

            {dateJump && onOpenTimelineDate && (
              <section className="quick-search-group" aria-label="日期直达">
                <h3>日期直达</h3>
                <ul>
                  <li>
                    {(() => {
                      const idx = entryIndex.get(`date:${dateJump.date}`) ?? -1;
                      const isActive = idx === activeIndex;
                      return (
                        <button
                          type="button"
                          data-search-index={idx}
                          aria-selected={isActive}
                          className={`quick-search-item quick-search-action-item${isActive ? ' active' : ''}`}
                          onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                          onClick={() => {
                            logRecent({ id: `date:${dateJump.date}`, kind: 'date', label: dateJump.label, subtitle: '时间线', targetId: dateJump.date });
                            onOpenTimelineDate(dateJump.date);
                            closeWithRestore(false);
                          }}
                        >
                          <span className="quick-search-item-icon"><Calendar size={14} strokeWidth={1.85} aria-hidden="true" /></span>
                          <span className="quick-search-item-copy">
                            <strong>{dateJump.label}</strong>
                            <small>{dateJump.hint}</small>
                          </span>
                          <span className="quick-search-badge">时间线</span>
                        </button>
                      );
                    })()}
                  </li>
                </ul>
              </section>
            )}

            {matchedActions.length > 0 && (
              <section className="quick-search-group" aria-label="快捷操作">
                <h3>快捷操作</h3>
                <ul>
                  {matchedActions.map(action => {
                    const idx = entryIndex.get(`action:${action.id}`) ?? -1;
                    const isActive = idx === activeIndex;
                    return (
                      <li key={action.id}>
                        <button
                          type="button"
                          data-search-index={idx}
                          aria-selected={isActive}
                          className={`quick-search-item quick-search-action-item${isActive ? ' active' : ''}`}
                          onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                          onClick={() => runInstantAction(action.id)}
                        >
                          <span className="quick-search-item-icon">
                            <ActionIcon id={action.id} effectiveTheme={effectiveTheme} />
                          </span>
                          <span className="quick-search-item-copy">
                            <strong><HighlightedText text={action.label} query={trimmedQuery} /></strong>
                            <small>{action.description}</small>
                          </span>
                          {action.shortcut ? (
                            <kbd className="quick-search-kbd">{action.shortcut}</kbd>
                          ) : (
                            <span className="quick-search-badge">{action.badge}</span>
                          )}
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </section>
            )}

            {matchedChats.length > 0 && (
              <section className="quick-search-group" aria-label={trimmedQuery ? '历史对话' : '最近对话'}>
                <h3>{trimmedQuery ? `历史对话 (${matchedChats.length})` : '最近对话'}</h3>
                <ul>
                  {matchedChats.map(match => {
                    const s = match.session;
                    const idx = entryIndex.get(`chat:${s.id}`) ?? -1;
                    const isActive = idx === activeIndex;
                    const relTime = formatRelativeSessionTime(s.updated_at_ms);
                    return (
                      <li key={s.id}>
                        <button
                          type="button"
                          data-search-index={idx}
                          aria-selected={isActive}
                          className={`quick-search-item${isActive ? ' active' : ''}`}
                          onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                          onClick={() => {
                            logRecent({ id: `chat:${s.id}`, kind: 'chat', label: s.title || '未命名对话', subtitle: `${s.turns.length} 轮对话`, targetId: s.id });
                            onSelectChatSession?.(s);
                            closeWithRestore(false);
                          }}
                        >
                          <div className="quick-search-item-head">
                            <strong className="quick-search-chat-title">
                              {s.pinned && <Pin size={11} strokeWidth={2} className="quick-search-pin-icon" aria-hidden="true" />}
                              <HighlightedText text={s.title || '未命名对话'} query={trimmedQuery} />
                            </strong>
                            <span className="quick-search-badges">
                              {relTime && <span className="muted">{relTime}</span>}
                              <span className="quick-search-badge">{s.turns.length} 轮</span>
                            </span>
                          </div>
                          {match.snippet && (
                            <p className="quick-search-snippet">
                              <HighlightedText text={match.snippet} query={trimmedQuery} />
                            </p>
                          )}
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </section>
            )}

            {loading && !results && trimmedQuery && (
              <div className="quick-search-loading-bar" role="status" aria-label="正在检索本地记忆">
                <div className="quick-search-skeleton" />
                <div className="quick-search-skeleton is-short" />
              </div>
            )}

            {results && (
              <>
                {!!entities.length && (
                  <section className="quick-search-group" aria-label="知识图谱实体">
                    <h3>知识图谱实体 ({entities.length})</h3>
                    <ul>
                      {entities.map(entity => {
                        const idx = entryIndex.get(`entity:${entity.node_id}`) ?? -1;
                        const isActive = idx === activeIndex;
                        return (
                          <li key={entity.node_id}>
                            <button
                              type="button"
                              data-search-index={idx}
                              aria-selected={isActive}
                              className={`quick-search-item${isActive ? ' active' : ''}`}
                              onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                              onClick={() => {
                                logRecent({ id: `entity:${entity.node_id}`, kind: 'graph_node', label: entity.label, subtitle: `图谱 · ${entityKindLabels[entity.kind] || entity.kind}`, targetId: entity.node_id });
                                if (onOpenGraphNode) onOpenGraphNode(entity.node_id);
                                else onOpenGraph();
                                closeWithRestore(false);
                              }}
                            >
                              <div className="quick-search-item-head">
                                <strong>
                                  <HighlightedText text={entity.label} query={results.query} />
                                </strong>
                                <span className="quick-search-badges">
                                  <span className="quick-search-kind-pill" data-kind={entity.kind}>
                                    {entityKindLabels[entity.kind] || entity.kind}
                                  </span>
                                  {entity.archived && <span className="quick-search-badge">已归档</span>}
                                </span>
                              </div>
                              {(entity.summary || entity.aliases.length > 0 || entity.tags.length > 0) && (
                                <p className="quick-search-snippet">
                                  <HighlightedText
                                    text={[
                                      entity.summary,
                                      entity.aliases.length ? `别名：${entity.aliases.join('、')}` : '',
                                      entity.tags.length ? entity.tags.map(t => `#${t}`).join(' ') : '',
                                    ]
                                      .filter(Boolean)
                                      .join(' · ')}
                                    query={results.query}
                                  />
                                </p>
                              )}
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  </section>
                )}

                {!!filtered.tasks.length && (
                  <section className="quick-search-group" aria-label="相关待办">
                    <h3>相关待办 ({filtered.tasks.length})</h3>
                    <ul>
                      {filtered.tasks.map(task => {
                        const idx = entryIndex.get(`task:${task.id}`) ?? -1;
                        const isActive = idx === activeIndex;
                        return (
                          <li key={task.id}>
                            <button
                              type="button"
                              data-search-index={idx}
                              aria-selected={isActive}
                              className={`quick-search-item${isActive ? ' active' : ''}`}
                              onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                              onClick={() => {
                                logRecent({ id: `task:${task.id}`, kind: 'task', label: task.title, subtitle: '待办核对', targetId: task.id });
                                onOpenTask(task.id);
                                closeWithRestore(false);
                              }}
                            >
                              <div className="quick-search-item-head">
                                <strong><HighlightedText text={task.title} query={results.query} /></strong>
                                <span className="quick-search-badge">{task.state}</span>
                              </div>
                              {task.due_original && <span className="muted">期限：{task.due_original}</span>}
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  </section>
                )}

                {!!filtered.events.length && (
                  <section className="quick-search-group" aria-label="工作记录">
                    <h3>工作记录 ({filtered.events.length})</h3>
                    <ul>
                      {filtered.events.map(ev => {
                        const idx = entryIndex.get(`event:${ev.id}`) ?? -1;
                        const isActive = idx === activeIndex;
                        return (
                          <li key={ev.id}>
                            <button
                              type="button"
                              data-search-index={idx}
                              aria-selected={isActive}
                              className={`quick-search-item${isActive ? ' active' : ''}`}
                              onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                              onClick={() => {
                                logRecent({ id: `event:${ev.id}`, kind: 'event', label: ev.title, subtitle: '时间线', targetId: ev.id });
                                onOpenEvent(ev.id);
                                closeWithRestore(false);
                              }}
                            >
                              <div className="quick-search-item-head">
                                <strong><HighlightedText text={ev.title} query={results.query} /></strong>
                                {ev.occurred_at && (
                                  <span className="muted">
                                    {new Date(ev.occurred_at).toLocaleString('zh-CN', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' })}
                                  </span>
                                )}
                              </div>
                              {ev.detail && <p className="quick-search-snippet"><HighlightedText text={ev.detail} query={results.query} /></p>}
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  </section>
                )}

                {!!filtered.facts.length && (
                  <section className="quick-search-group" aria-label="记忆事实">
                    <h3>记忆事实 ({filtered.facts.length})</h3>
                    <ul>
                      {filtered.facts.map(fact => {
                        const idx = entryIndex.get(`fact:${fact.id}`) ?? -1;
                        const isActive = idx === activeIndex;
                        return (
                          <li key={fact.id}>
                            <button
                              type="button"
                              data-search-index={idx}
                              aria-selected={isActive}
                              className={`quick-search-item${isActive ? ' active' : ''}`}
                              onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                              onClick={() => {
                                onOpenGraph();
                                closeWithRestore(false);
                              }}
                            >
                              <div className="quick-search-item-head">
                                <strong>{fact.predicate}</strong>
                                <span className={`quick-search-badge${fact.state === 'conflict' ? ' is-warn' : ''}`}>
                                  {fact.state === 'user_confirmed' ? '已核对' : fact.state === 'conflict' ? '待核对' : '候选'}
                                </span>
                              </div>
                              {fact.summary && <p className="quick-search-snippet">{fact.summary}</p>}
                            </button>
                          </li>
                        );
                      })}
                    </ul>
                  </section>
                )}

                {!!filtered.evidence.length && (
                  <section className="quick-search-group" aria-label="原文证据">
                    <h3>原文证据 ({filtered.evidence.length})</h3>
                    <ul>
                      {filtered.evidence.map((ev, index) => {
                        const key = `ev:${ev.source.stream_id}-${ev.source.sequence}-${index}`;
                        const idx = entryIndex.get(key) ?? -1;
                        const isActive = idx === activeIndex;
                        return (
                          <li
                            key={`${ev.source.stream_id}-${ev.source.sequence}-${index}`}
                            data-search-index={idx}
                            aria-selected={isActive}
                            className={`quick-search-item is-clickable-card${isActive ? ' active' : ''}`}
                            onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                            onClick={() => {
                              if (ev.event_id) {
                                logRecent({ id: `event:${ev.event_id}`, kind: 'event', label: ev.source_label, subtitle: '原文证据', targetId: ev.event_id });
                                onOpenEvent(ev.event_id);
                                closeWithRestore(false);
                              } else {
                                askWithEvidence(ev);
                              }
                            }}
                          >
                            <div className="quick-search-item-head">
                              <strong><HighlightedText text={ev.source_label} query={results.query} /></strong>
                            </div>
                            <p className="quick-search-snippet">
                              <HighlightedText text={ev.exact_text} query={results.query} />
                            </p>
                            <div className="quick-search-item-actions" onClick={e => e.stopPropagation()}>
                              {ev.event_id && (
                                <button
                                  type="button"
                                  onClick={() => {
                                    onOpenEvent(ev.event_id!);
                                    closeWithRestore(false);
                                  }}
                                >
                                  定位到时间线
                                </button>
                              )}
                              <button type="button" onClick={() => askWithEvidence(ev)}>
                                带着这段去对话
                              </button>
                            </div>
                          </li>
                        );
                      })}
                    </ul>
                  </section>
                )}
              </>
            )}

            {matchedSettings.length > 0 && (
              <section className="quick-search-group" aria-label="设置直达">
                <h3>设置直达 ({matchedSettings.length})</h3>
                <ul>
                  {matchedSettings.map(item => {
                    const idx = entryIndex.get(`settings:${item.target}`) ?? -1;
                    const isActive = idx === activeIndex;
                    return (
                      <li key={item.target}>
                        <button
                          type="button"
                          data-search-index={idx}
                          aria-selected={isActive}
                          className={`quick-search-item quick-search-action-item${isActive ? ' active' : ''}`}
                          onMouseMove={e => activateByPointer(idx, e.clientX, e.clientY)}
                          onClick={() => {
                            logRecent({ id: `settings:${item.target}`, kind: 'settings', label: item.label, subtitle: settingsGroups[item.group], targetId: item.target });
                            onOpenSettingsTarget?.(item.target);
                            closeWithRestore(false);
                          }}
                        >
                          <span className="quick-search-item-icon"><Settings size={14} strokeWidth={1.85} aria-hidden="true" /></span>
                          <span className="quick-search-item-copy">
                            <strong><HighlightedText text={item.label} query={trimmedQuery} /></strong>
                            <small>{settingsGroups[item.group]} · {item.description}</small>
                          </span>
                          <span className="quick-search-badge">设置</span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </section>
            )}

            {!hasAnyRenderedSection && !loading && (
              results && totalHits > 0 && shownHits === 0 ? (
                <div className="quick-search-empty">
                  <p>当前来源筛选下暂无匹配项，可切回「全部」查看全部 {totalHits} 条结果。</p>
                  <button type="button" onClick={() => setSourceFilter('all')}>查看全部结果</button>
                </div>
              ) : !memoryReady && trimmedQuery ? (
                <div className="quick-search-empty">
                  <p>未找到匹配的命令或历史对话。开启工作记忆后可同时秒级检索本地文档、语音转写与图谱实体。</p>
                  <button
                    type="button"
                    onClick={() => {
                      closeWithRestore(false);
                      onOpenMemorySettings();
                    }}
                  >
                    前往记忆设置
                  </button>
                </div>
              ) : (
                <div className="quick-search-empty">
                  <p>没有匹配结果 — 未找到与「{trimmedQuery}」相关的记忆或命令，可换用更简短的关键词。</p>
                </div>
              )
            )}
          </div>

          {activeEntry && (
            <aside className="quick-search-preview" data-testid="command-palette-preview" aria-label="即时预览">
              <div className="quick-search-preview-head">
                <span className="quick-search-preview-cat">
                  <Sparkles size={11.5} strokeWidth={1.9} aria-hidden="true" />
                  <span>{activeEntry.category}</span>
                </span>
                {activeEntry.shortcut && <kbd className="quick-search-kbd">{activeEntry.shortcut}</kbd>}
              </div>
              <h4 className="quick-search-preview-title">{activeEntry.title}</h4>
              {activeEntry.subtitle && <p className="quick-search-preview-sub">{activeEntry.subtitle}</p>}
              {activeEntry.badges && activeEntry.badges.length > 0 && (
                <div className="quick-search-preview-badges">
                  {activeEntry.badges.map((b, i) => (
                    <span key={`${b}-${i}`} className="quick-search-badge">{b}</span>
                  ))}
                </div>
              )}
              {activeEntry.previewText && (
                <p className="quick-search-preview-body">{activeEntry.previewText}</p>
              )}
              <div className="quick-search-preview-actions">
                <button type="button" className="btn-primary quick-search-preview-btn" onClick={activeEntry.activate}>
                  <FileText size={13} strokeWidth={1.9} aria-hidden="true" />
                  <span>{activeEntry.primaryLabel}</span>
                </button>
                {activeEntry.canAsk && activeEntry.ask && (
                  <button type="button" className="btn-secondary quick-search-preview-btn" onClick={activeEntry.ask}>
                    <MessageSquare size={13} strokeWidth={1.9} aria-hidden="true" />
                    <span>带入对话追问</span>
                  </button>
                )}
              </div>
            </aside>
          )}
        </div>

        <div className="quick-search-footer" aria-hidden="true">
          <span>↑↓ 选择</span>
          <span>↵ 打开</span>
          <span>Shift+↵ 带入对话</span>
          <span>Esc 关闭</span>
        </div>
      </div>
    </div>
  );
}
