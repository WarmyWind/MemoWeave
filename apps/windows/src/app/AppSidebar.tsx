import { useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowLeft,
  Check,
  ChevronDown,
  ChevronRight,
  Loader2,
  Pencil,
  Pin,
  Search,
  Smartphone,
  SquarePen,
  Trash2,
  X,
} from 'lucide-react';
import type {
  AudioKnowledgeActivity,
  AudioStatus,
  PerceptionStatus,
  SavedChatSession,
  Status,
} from '../bridge';
import { useSlidingIndicator } from '../lib/useSlidingIndicator';
import { groupChatSessions } from '../features/chat/sessionHistoryHelpers';
import { NotificationCenter } from '../features/notifications/NotificationCenter';
import {
  resolveSettingsSubTarget,
  searchSettingsItems,
  settingsGroupForTarget,
  settingsGroupIcons,
  settingsGroups,
  settingsSubItemsForGroup,
  type SettingsGroup,
  type SettingsTarget,
} from '../features/settings/settingsMeta';
import { AppIcon } from './AppIcon';
import { CaptureHubPopover } from './CaptureHubPopover';

const shortSettingsLabels: Record<SettingsGroup, string> = {
  capture: '采集',
  memory: '记忆',
  model: '模型',
  personal: '个人',
  advanced: '进阶',
};

export function AppSidebar({
  settings,
  onboardingOpen,
  page,
  settingsTarget,
  status,
  audioStatus,
  recentAudioActivities = [],
  perceptionStatus,
  memoryReady,
  settingsRevision,
  captureHubOpen,
  proactiveBusy,
  proactiveError,
  hasPendingUpdate = false,
  initialSettingsQuery = '',
  chatSessions = [],
  activeChatSessionId = '',
  streamingSessionIds,
  unreadReadySessionIds,
  onExitSettings,
  onSelectSettingsGroup,
  onOpenSearch,
  onSelectPage,
  onNewChat,
  onSelectChatSession,
  onDeleteChatSession,
  onRenameChatSession,
  onTogglePinChatSession,
  onCaptureHubOpenChange,
  onToggleProactive,
  onOpenSettings,
  onOpenEvent,
  onOpenGraphNode,
  onOpenAudioAttribution,
  onPerceptionStatus,
  onRefreshStatus,
  onRefreshCaptureStatus,
  onOpenTask,
  onNotificationsOpenChange,
  onNotificationAction,
  onToggleSettingsGear,
}: {
  settings: boolean;
  onboardingOpen: boolean;
  page: 'timeline' | 'chat' | 'graph';
  settingsTarget: SettingsTarget;
  status: Status | null;
  audioStatus: AudioStatus | null;
  recentAudioActivities?: AudioKnowledgeActivity[];
  perceptionStatus: PerceptionStatus | null;
  memoryReady: boolean;
  settingsRevision: number;
  captureHubOpen: boolean;
  proactiveBusy: boolean;
  proactiveError: string;
  hasPendingUpdate?: boolean;
  initialSettingsQuery?: string;
  chatSessions?: SavedChatSession[];
  activeChatSessionId?: string;
  streamingSessionIds?: ReadonlySet<string>;
  unreadReadySessionIds?: ReadonlySet<string>;
  onExitSettings: () => void;
  onSelectSettingsGroup: (target: SettingsTarget) => void;
  onOpenSearch: () => void;
  onSelectPage: (p: 'chat' | 'timeline' | 'graph') => void;
  onNewChat?: () => void;
  onSelectChatSession?: (session: SavedChatSession) => void;
  onDeleteChatSession?: (sessionId: string) => void;
  onRenameChatSession?: (session: SavedChatSession, nextTitle: string) => void;
  onTogglePinChatSession?: (session: SavedChatSession) => void;
  onCaptureHubOpenChange: (open: boolean) => void;
  onToggleProactive: (enabled: boolean) => Promise<void>;
  onOpenSettings: (target: SettingsTarget) => void;
  onOpenEvent?: (eventId: string) => void;
  onOpenGraphNode?: (nodeId: string) => void;
  onOpenAudioAttribution?: () => void;
  onPerceptionStatus: (st: PerceptionStatus) => void;
  onRefreshStatus: () => Promise<void>;
  onRefreshCaptureStatus: () => void;
  onOpenTask: (id: string) => void;
  onNotificationsOpenChange: (open: boolean) => void;
  onNotificationAction: (action: string) => void;
  onToggleSettingsGear: () => void;
}) {
  const activeSettingsGroup = settingsGroupForTarget(settingsTarget);
  const activeSubTarget = resolveSettingsSubTarget(settingsTarget);
  const [settingsQuery, setSettingsQuery] = useState(initialSettingsQuery);
  const [historySearchOpen, setHistorySearchOpen] = useState(false);
  const [historyQuery, setHistoryQuery] = useState('');
  const [editingSessionId, setEditingSessionId] = useState<string | null>(null);
  const [editTitleDraft, setEditTitleDraft] = useState('');
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const renameCancelledRef = useRef(false);
  const primaryNavRef = useRef<HTMLElement>(null);
  const primaryNavPillStyle = useSlidingIndicator(
    primaryNavRef,
    'button.selected',
    [page, settings, onboardingOpen],
    'y',
  );

  useEffect(() => {
    if (!settings) setSettingsQuery('');
  }, [settings]);

  useEffect(() => {
    if (settings) {
      setEditingSessionId(null);
      setConfirmDeleteId(null);
    }
  }, [settings]);

  useEffect(() => {
    if (!confirmDeleteId) return;
    function onKey(e: KeyboardEvent) {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === 'Escape') {
        if (document.querySelector('dialog[open], [aria-modal="true"]')) return;
        e.preventDefault();
        e.stopPropagation();
        setConfirmDeleteId(null);
      }
    }
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [confirmDeleteId]);

  const trimmedQuery = settingsQuery.trim();
  const filteredSettingsItems = useMemo(
    () => (trimmedQuery ? searchSettingsItems(trimmedQuery) : []),
    [trimmedQuery],
  );

  const sessionGroups = useMemo(
    () => groupChatSessions(chatSessions, historyQuery),
    [chatSessions, historyQuery],
  );

  function commitRename(session: SavedChatSession) {
    if (renameCancelledRef.current) {
      renameCancelledRef.current = false;
      setEditingSessionId(null);
      return;
    }
    const trimmed = editTitleDraft.trim();
    setEditingSessionId(null);
    if (trimmed && trimmed !== session.title) {
      onRenameChatSession?.(session, trimmed);
    }
  }

  return (
    <aside className={`rail${settings ? ' rail-settings' : ''}${onboardingOpen && !settings ? ' rail-onboarding' : ''}`}>
      <div className="brand" aria-label="织记">
        <div className="brand-mark" data-tauri-drag-region>
          <svg viewBox="0 0 32 32" fill="none" stroke="currentColor" strokeWidth="2.8" strokeLinecap="round" aria-hidden="true">
            <path d="m7 4 20 20M4 9l19 19M4 18l10 10M18 4l10 10M25 4 5 24M28 9 9 28M28 18 18 28M14 4 4 14" />
          </svg>
          <span className="brand-name" aria-hidden="true">织记</span>
        </div>
        <div className="brand-drag-spacer" data-tauri-drag-region aria-hidden="true" />
        {!settings && onNewChat && (
          <button
            type="button"
            className="rail-brand-new-chat"
            data-testid="rail-new-chat-btn"
            title="新建对话 (Ctrl+N)"
            aria-label="新建对话"
            onClick={onNewChat}
          >
            <SquarePen size={14} strokeWidth={1.85} aria-hidden="true" />
          </button>
        )}
      </div>
      {settings ? (
        <>
          <button type="button" className="settings-exit" title="返回工作区" onClick={onExitSettings}>
            <ArrowLeft size={15} strokeWidth={1.75} aria-hidden="true" />
            <span>返回</span>
          </button>

          <div className="rail-settings-search" data-testid="settings-search-box">
            <Search size={13} strokeWidth={1.85} className="rail-settings-search-icon" aria-hidden="true" />
            <input
              type="search"
              aria-label="搜索设置项"
              placeholder="搜索设置项…"
              value={settingsQuery}
              onChange={e => setSettingsQuery(e.target.value)}
              onKeyDown={e => {
                if (e.key === 'Escape' && settingsQuery && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                  e.preventDefault();
                  e.stopPropagation();
                  setSettingsQuery('');
                }
              }}
            />
            {settingsQuery && (
              <button
                type="button"
                className="rail-settings-search-clear"
                aria-label="清空设置搜索"
                onClick={() => setSettingsQuery('')}
              >
                <X size={12} strokeWidth={2} aria-hidden="true" />
              </button>
            )}
          </div>

          <div className="rail-settings-scroll">
            {trimmedQuery ? (
              <div className="rail-settings-search-results" role="region" aria-label="设置搜索结果">
                {filteredSettingsItems.length === 0 ? (
                  <p className="rail-settings-search-empty">未找到匹配的设置项</p>
                ) : (
                  filteredSettingsItems.map(item => {
                    const isCurrent = activeSubTarget === item.target;
                    return (
                      <button
                        key={item.target}
                        type="button"
                        className={`rail-settings-result-btn${isCurrent ? ' is-active' : ''}`}
                        aria-current={isCurrent ? 'true' : undefined}
                        onClick={() => onSelectSettingsGroup(item.target)}
                      >
                        <strong>{item.label}</strong>
                        <small>{settingsGroups[item.group]} · {item.description}</small>
                      </button>
                    );
                  })
                )}
              </div>
            ) : (
              <>
                <div className="rail-section-label">设置</div>
                <nav aria-label="设置分组">
                  {(Object.keys(settingsGroups) as SettingsGroup[]).map(id => {
                    const isActiveGroup = activeSettingsGroup === id;
                    const subItems = settingsSubItemsForGroup(id);
                    const isAdvanced = id === 'advanced';
                    return (
                      <div key={id} className={`rail-settings-group${isActiveGroup ? ' is-expanded' : ''}${isAdvanced ? ' is-advanced-group' : ''}`}>
                        {isAdvanced && (
                          <div className="rail-settings-advanced-divider" role="separator" aria-hidden="true" />
                        )}
                        <button
                          type="button"
                          title={settingsGroups[id]}
                          data-settings-group={id}
                          aria-current={isActiveGroup && settingsTarget === id ? 'true' : undefined}
                          aria-expanded={isActiveGroup}
                          className={isActiveGroup ? 'is-group-active' : undefined}
                          onClick={() => onSelectSettingsGroup(id)}
                        >
                          {settingsGroupIcons[id]}
                          <span className="rail-label-full">{settingsGroups[id]}</span>
                          <span className="rail-label-short">{shortSettingsLabels[id]}</span>
                          <span className="rail-group-chevron" aria-hidden="true">
                            {isActiveGroup ? <ChevronDown size={13} strokeWidth={1.8} /> : <ChevronRight size={13} strokeWidth={1.8} />}
                          </span>
                        </button>
                        {isActiveGroup && subItems.length > 0 && (
                          <div className="rail-settings-sublist" role="group" aria-label={`${settingsGroups[id]}子菜单`}>
                            {subItems.map(sub => {
                              const subActive = activeSubTarget === sub.target;
                              return (
                                <button
                                  key={sub.target}
                                  type="button"
                                  className={`rail-sub-item${subActive ? ' is-active' : ''}`}
                                  title={sub.description}
                                  aria-current={subActive ? 'true' : undefined}
                                  onClick={() => onSelectSettingsGroup(sub.target)}
                                >
                                  <span>{sub.label}</span>
                                </button>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </nav>
              </>
            )}
          </div>
          <span className="rail-local-badge is-compact" title="所有工作记忆均加密存储在你的本机设备">
            <AppIcon name="shield" /><span>本机离线加密存储</span>
          </span>
        </>
      ) : (
        <>
          <button type="button" className="rail-search" aria-label="搜索本地记忆与快捷命令" title="打开命令面板与记忆搜索 (Ctrl+K)" onClick={onOpenSearch}>
            <Search size={15} strokeWidth={1.75} aria-hidden="true" />
            <span>搜索记忆</span><span className="rail-shortcut">Ctrl+K</span>
          </button>
          <nav ref={primaryNavRef} className="rail-nav-sliding" aria-label="主导航">
            <span className="mw-sliding-pill-vertical" style={primaryNavPillStyle} aria-hidden="true" />
            {(['chat', 'timeline', 'graph'] as const).map(p => {
              const label = { timeline: '时间线', chat: '对话', graph: '图谱' }[p];
              const current = !settings && !onboardingOpen && (page === p);
              return (
                <button key={p} type="button" title={label} aria-current={current ? 'page' : undefined} className={current ? 'selected' : ''} onClick={() => onSelectPage(p)}>
                  <AppIcon name={p} /><span>{label}</span>
                </button>
              );
            })}
          </nav>

          <div className="rail-divider" role="separator" />

          <section className="rail-history" aria-label="历史对话" data-testid="rail-chat-history">
            <div className="rail-history-head">
              <span className="rail-history-title">
                历史对话{chatSessions.length > 0 ? ` (${chatSessions.length})` : ''}
              </span>
              <div className="rail-history-head-actions">
                {chatSessions.length > 0 && (
                  <button
                    type="button"
                    className={`rail-history-head-btn${historySearchOpen ? ' is-active' : ''}`}
                    title={historySearchOpen ? '收起搜索' : '搜索历史对话'}
                    aria-label="搜索历史对话"
                    aria-expanded={historySearchOpen}
                    onClick={() => {
                      setHistorySearchOpen(v => {
                        if (v) setHistoryQuery('');
                        return !v;
                      });
                    }}
                  >
                    <Search size={12.5} strokeWidth={1.85} aria-hidden="true" />
                  </button>
                )}
              </div>
            </div>

            {historySearchOpen && (
              <div className="rail-history-search">
                <Search size={12} strokeWidth={1.85} className="rail-history-search-icon" aria-hidden="true" />
                <input
                  type="search"
                  autoFocus
                  value={historyQuery}
                  aria-label="筛选历史对话"
                  placeholder="筛选历史对话…"
                  onChange={e => setHistoryQuery(e.target.value)}
                  onKeyDown={e => {
                    if (e.key === 'Escape' && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                      e.preventDefault();
                      e.stopPropagation();
                      setHistoryQuery('');
                      setHistorySearchOpen(false);
                    }
                  }}
                />
                {historyQuery && (
                  <button
                    type="button"
                    className="rail-settings-search-clear"
                    aria-label="清空历史筛选"
                    onClick={() => setHistoryQuery('')}
                  >
                    <X size={11} strokeWidth={2} aria-hidden="true" />
                  </button>
                )}
              </div>
            )}

            <div className="rail-history-list">
              {chatSessions.length === 0 ? (
                <p className="rail-history-empty">问答后自动保存在本机</p>
              ) : sessionGroups.length === 0 ? (
                <p className="rail-history-empty">未找到「{historyQuery}」</p>
              ) : (
                sessionGroups.map(group => (
                  <div key={group.key} className="rail-history-group">
                    <div className="rail-history-group-label">{group.label}</div>
                    <ul>
                      {group.items.map(session => {
                        const isActive = !settings && !onboardingOpen && page === 'chat' && session.id === activeChatSessionId;
                        const isStreaming = Boolean(streamingSessionIds?.has(session.id));
                        const isUnreadReady = !isStreaming && !isActive && Boolean(unreadReadySessionIds?.has(session.id));
                        const isEditing = editingSessionId === session.id;
                        const isConfirming = confirmDeleteId === session.id;
                        const isMobile = session.source === 'mobile' || session.backend === 'mobile';
                        return (
                          <li
                            key={session.id}
                            className={`rail-history-item${isActive ? ' is-active' : ''}${isStreaming ? ' is-streaming' : ''}`}
                            data-pinned={session.pinned || undefined}
                            data-streaming={isStreaming ? 'true' : undefined}
                          >
                            {isEditing ? (
                              <form
                                className="rail-history-rename"
                                onSubmit={e => {
                                  e.preventDefault();
                                  commitRename(session);
                                }}
                              >
                                <input
                                  autoFocus
                                  value={editTitleDraft}
                                  maxLength={60}
                                  aria-label="编辑对话标题"
                                  onChange={e => setEditTitleDraft(e.target.value)}
                                  onBlur={() => commitRename(session)}
                                  onKeyDown={e => {
                                    if (e.key === 'Escape' && !e.nativeEvent.isComposing && e.keyCode !== 229) {
                                      e.preventDefault();
                                      e.stopPropagation();
                                      renameCancelledRef.current = true;
                                      setEditingSessionId(null);
                                    }
                                  }}
                                />
                                <button type="submit" aria-label="保存标题" title="保存">
                                  <Check size={12} strokeWidth={2.1} aria-hidden="true" />
                                </button>
                              </form>
                            ) : isConfirming ? (
                              <div className="rail-history-confirm" role="group" aria-label="确认删除对话">
                                <span>删除此对话？</span>
                                <div className="rail-history-confirm-btns">
                                  <button
                                    type="button"
                                    className="is-danger"
                                    onClick={() => {
                                      setConfirmDeleteId(null);
                                      onDeleteChatSession?.(session.id);
                                    }}
                                  >
                                    删除
                                  </button>
                                  <button type="button" onClick={() => setConfirmDeleteId(null)}>
                                    取消
                                  </button>
                                </div>
                              </div>
                            ) : (
                              <>
                                <button
                                  type="button"
                                  className="rail-history-row-btn"
                                  aria-current={isActive ? 'true' : undefined}
                                  title={isStreaming ? `${session.title || '未命名对话'} · 正在生成回答` : (session.title || '未命名对话')}
                                  onClick={() => onSelectChatSession?.(session)}
                                >
                                  {session.pinned && <Pin size={11} strokeWidth={2} className="rail-history-mark is-pin" aria-hidden="true" />}
                                  {isMobile && <Smartphone size={11} strokeWidth={1.9} className="rail-history-mark is-mobile" aria-hidden="true" />}
                                  <span className="rail-history-row-title">{session.title || '未命名对话'}</span>
                                  {isStreaming && (
                                    <span
                                      className="rail-history-status is-streaming"
                                      data-testid={`rail-history-spinner-${session.id}`}
                                      role="status"
                                      aria-label="正在生成回答"
                                      title="正在后台生成回答"
                                    >
                                      <Loader2 size={13} strokeWidth={2.1} className="spin" aria-hidden="true" />
                                    </span>
                                  )}
                                  {isUnreadReady && (
                                    <span
                                      className="rail-history-status is-ready-dot"
                                      data-testid={`rail-history-ready-${session.id}`}
                                      role="status"
                                      aria-label="后台回答已生成"
                                      title="后台回答已生成"
                                    />
                                  )}
                                </button>
                                <div className="rail-history-row-actions">
                                  {onTogglePinChatSession && (
                                    <button
                                      type="button"
                                      className={`rail-history-icon-btn${session.pinned ? ' is-pinned' : ''}`}
                                      title={session.pinned ? '取消置顶' : '置顶对话'}
                                      aria-label={session.pinned ? `取消置顶 ${session.title}` : `置顶对话 ${session.title}`}
                                      onClick={e => {
                                        e.stopPropagation();
                                        onTogglePinChatSession(session);
                                      }}
                                    >
                                      <Pin size={11.5} strokeWidth={1.85} aria-hidden="true" />
                                    </button>
                                  )}
                                  {onRenameChatSession && (
                                    <button
                                      type="button"
                                      className="rail-history-icon-btn"
                                      title="重命名对话"
                                      aria-label={`重命名对话 ${session.title}`}
                                      onClick={e => {
                                        e.stopPropagation();
                                        renameCancelledRef.current = false;
                                        setConfirmDeleteId(null);
                                        setEditTitleDraft(session.title || '');
                                        setEditingSessionId(session.id);
                                      }}
                                    >
                                      <Pencil size={11.5} strokeWidth={1.85} aria-hidden="true" />
                                    </button>
                                  )}
                                  {onDeleteChatSession && (
                                    <button
                                      type="button"
                                      className="rail-history-icon-btn is-delete"
                                      title="删除对话"
                                      aria-label={`删除对话 ${session.title}`}
                                      onClick={e => {
                                        e.stopPropagation();
                                        setEditingSessionId(null);
                                        setConfirmDeleteId(session.id);
                                      }}
                                    >
                                      <Trash2 size={11.5} strokeWidth={1.85} aria-hidden="true" />
                                    </button>
                                  )}
                                </div>
                              </>
                            )}
                          </li>
                        );
                      })}
                    </ul>
                  </div>
                ))
              )}
            </div>
          </section>
        </>
      )}

      <div className="rail-bottom" data-testid="rail-bottom-controls">
        <CaptureHubPopover
          status={status}
          audioStatus={audioStatus}
          recentAudioActivities={recentAudioActivities}
          perceptionStatus={perceptionStatus}
          memoryReady={memoryReady}
          settingsRevision={settingsRevision}
          open={captureHubOpen}
          proactiveBusy={proactiveBusy}
          proactiveError={proactiveError}
          onOpenChange={onCaptureHubOpenChange}
          onToggleProactive={onToggleProactive}
          onOpenSettings={onOpenSettings}
          onOpenEvent={onOpenEvent}
          onOpenGraphNode={onOpenGraphNode}
          onOpenAudioAttribution={onOpenAudioAttribution}
          onPerceptionStatus={onPerceptionStatus}
          onRefreshStatus={onRefreshStatus}
          onRefreshCaptureStatus={onRefreshCaptureStatus}
        />
        <div className="rail-actions">
          <NotificationCenter
            systemConnected={!!status?.core_ready && status.mode === 'local'}
            memoryReady={memoryReady}
            refreshRevision={settingsRevision}
            onTask={onOpenTask}
            onOpenChange={onNotificationsOpenChange}
            connected={!!status?.core_ready && (status.mode === 'local' || status.mode === 'ui_contract')}
            onAction={onNotificationAction}
          />
          <button
            type="button"
            className={`gear${settings ? ' selected' : ''}`}
            title={hasPendingUpdate ? '发现新版本 · 点击前往设置更新' : (settings ? '返回工作区' : '设置')}
            aria-expanded={settings}
            aria-pressed={settings}
            onClick={onToggleSettingsGear}
          >
            <AppIcon name="gear" /><span>设置</span>
            {hasPendingUpdate && <span className="rail-gear-update-dot" aria-label="发现新版本" />}
          </button>
        </div>
      </div>
    </aside>
  );
}
