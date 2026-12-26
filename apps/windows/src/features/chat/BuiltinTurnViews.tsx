import { Fragment, memo, Suspense } from 'react';
import type { BuiltinSession, BuiltinTurn, ChatCitation, OpenCommitment, SavedChatSession, SavedChatTurn } from '../../bridge';
import { AnswerInsightsStrip } from './AnswerInsightsStrip';
import { AppControlCard } from './AppControlCard';
import type { AppControlHost } from './appControlTypes';
import { BuiltinAnswer } from './BuiltinAnswer';
import { BuiltinDocumentList } from './BuiltinDocuments';
import { BuiltinPreparation } from './BuiltinPreparation';
import { BuiltinProcessing } from './BuiltinProcessing';
import { BuiltinProgress } from './BuiltinProgress';
import { BuiltinQuestionScope } from './BuiltinScopeAdjust';
import { BuiltinGeneratedFiles } from './BuiltinToolApproval';
import { resolveOriginEngineLabel } from './chatPaneHelpers';
import { formatTurnTime, hydrateSavedTurnToLocal } from './chatStorage';
import { citationsWithTarget } from './markdownUtils';
import { filterVisibleCitations, MessageActionBar } from './SourcesDrawer';
import { ToolStepsAccordion } from './ToolStepsAccordion';
import { TurnFeedback } from './TurnFeedback';
import { UserBubble } from './UserBubble';
import { WeaveLogo } from './WeaveLogo';
import { WorkspaceResultCard, type WorkspaceHandlers } from './WorkspaceResultCard';

export function BuiltinArchiveTurnArticle({
  turn,
  originBackend,
  fallbackModel,
  active,
  drawerTurnId,
  appControlHost,
  workspace,
  onPreparationTask,
  onToggleSources,
  onRetryPrompt,
  onSelectFollowup,
  showFollowups = false,
  completedCommitmentIds,
  onCompleteCommitment,
  onInspectSource,
}: {
  turn: SavedChatTurn;
  originBackend?: string | null;
  fallbackModel?: string | null;
  active: boolean;
  drawerTurnId: string | null;
  appControlHost: AppControlHost;
  workspace: WorkspaceHandlers;
  onPreparationTask: (id: string) => void;
  onToggleSources: (turnId: string, list: ChatCitation[], activeId?: string | null) => void;
  onRetryPrompt?: (question: string, turnId?: string) => void;
  onSelectFollowup?: (prompt: string) => void;
  showFollowups?: boolean;
  completedCommitmentIds?: ReadonlySet<string>;
  onCompleteCommitment?: (commitment: OpenCommitment) => Promise<void> | void;
  onInspectSource?: (turnId: string, citations: ChatCitation[], sourceId: string, label?: string) => void;
}) {
  const localHydrated = hydrateSavedTurnToLocal(turn);
  const visibleCitations = filterVisibleCitations(turn.citations || []);
  const timeStr = formatTurnTime(turn.created_at_ms);
  const isFailed = turn.state === 'failed' || turn.state === 'unavailable';
  const isStopped = turn.state === 'cancelled' || turn.state === 'stopped';
  const originEngine = originBackend ? resolveOriginEngineLabel(originBackend, turn.model || fallbackModel) : null;
  const failTitle = originEngine && originEngine !== '内置助手'
    ? `${originEngine} 回答未完成`
    : '本次回答未完成';
  return (
    <article className="chat-message" key={turn.id}>
      <UserBubble
        text={turn.question}
        disabled={!onRetryPrompt}
        onEditResend={onRetryPrompt ? nextText => onRetryPrompt(nextText, turn.id) : undefined}
      />
      <div className="chat-ai-row">
        <span className="chat-ai-avatar" aria-hidden="true"><WeaveLogo size={14} /></span>
        <div className="chat-ai-body">
          {localHydrated ? (
            localHydrated.kind === 'app_control' ? (
              <AppControlCard card={localHydrated.card} host={appControlHost} />
            ) : (
              <WorkspaceResultCard view={localHydrated.view} active={active} onTask={onPreparationTask} {...workspace} />
            )
          ) : isFailed || isStopped ? (
            <>
              {!!turn.tool_steps?.length && <ToolStepsAccordion steps={turn.tool_steps} />}
              <TurnFeedback
                label={isFailed ? failTitle : '本次回答已停止'}
                detail={turn.answer || undefined}
                failure={isFailed}
                onRetry={onRetryPrompt ? () => onRetryPrompt(turn.question, turn.id) : undefined}
                retryLabel={isStopped ? '重新生成' : '重试'}
              />
            </>
          ) : (
            <>
              {!!turn.tool_steps?.length && <ToolStepsAccordion steps={turn.tool_steps} />}
              <Suspense fallback={<pre>{turn.answer}</pre>}>
                <BuiltinAnswer
                  text={turn.answer}
                  citations={turn.citations || visibleCitations}
                  animateReveal={false}
                  onOpenCitation={cid => onToggleSources(turn.id, citationsWithTarget(visibleCitations, turn.citations, cid), cid)}
                />
              </Suspense>
              <MessageActionBar
                copyText={turn.answer}
                citations={visibleCitations}
                activeSources={drawerTurnId === turn.id}
                onOpenSources={() => onToggleSources(turn.id, visibleCitations)}
                metaLabel={[turn.model || fallbackModel || '内置助手', timeStr].filter(Boolean).join(' · ')}
              />
              <AnswerInsightsStrip
                question={turn.question}
                answer={turn.answer}
                citations={visibleCitations}
                crossModalEvidence={turn.cross_modal_evidence}
                crossModalLinks={turn.cross_modal_links}
                decisionEvolutions={turn.decision_evolutions}
                openCommitments={turn.open_commitments}
                followups={turn.followups}
                completedCommitmentIds={completedCommitmentIds}
                showFollowups={showFollowups && Boolean(onSelectFollowup)}
                onSelectFollowup={onSelectFollowup}
                onCompleteCommitment={onCompleteCommitment}
                onInspectSource={
                  onInspectSource
                    ? (sourceId, label) => onInspectSource(turn.id, turn.citations || visibleCitations, sourceId, label)
                    : undefined
                }
              />
            </>
          )}
        </div>
      </div>
    </article>
  );
}

export function BuiltinArchiveThread({
  archive,
  active,
  drawerTurnId,
  appControlHost,
  workspace,
  onPreparationTask,
  onToggleSources,
  onRetryPrompt,
  onSelectFollowup,
  onCloseArchive,
  completedCommitmentIds,
  onCompleteCommitment,
  onInspectSource,
}: {
  archive: SavedChatSession;
  active: boolean;
  drawerTurnId: string | null;
  appControlHost: AppControlHost;
  workspace: WorkspaceHandlers;
  onPreparationTask: (id: string) => void;
  onToggleSources: (turnId: string, list: ChatCitation[], activeId?: string | null) => void;
  onRetryPrompt?: (question: string, turnId?: string) => void;
  onSelectFollowup?: (prompt: string) => void;
  onCloseArchive: () => void;
  completedCommitmentIds?: ReadonlySet<string>;
  onCompleteCommitment?: (commitment: OpenCommitment) => Promise<void> | void;
  onInspectSource?: (turnId: string, citations: ChatCitation[], sourceId: string, label?: string) => void;
}) {
  return (
    <>
      <div className="archived-session-banner">
        <span>正在查看历史会话「{archive.title}」</span>
        <button type="button" onClick={onCloseArchive}>返回当前对话</button>
      </div>
      {archive.turns.map((turn, idx) => (
        <BuiltinArchiveTurnArticle
          key={turn.id}
          turn={turn}
          originBackend={archive.backend}
          fallbackModel={archive.model}
          active={active}
          drawerTurnId={drawerTurnId}
          appControlHost={appControlHost}
          workspace={workspace}
          onPreparationTask={onPreparationTask}
          onToggleSources={onToggleSources}
          onRetryPrompt={onRetryPrompt}
          onSelectFollowup={onSelectFollowup}
          showFollowups={idx === archive.turns.length - 1}
          completedCommitmentIds={completedCommitmentIds}
          onCompleteCommitment={onCompleteCommitment}
          onInspectSource={onInspectSource}
        />
      ))}
    </>
  );
}

export const BuiltinLiveTurnArticle = memo(function BuiltinLiveTurnArticle({
  session,
  turn,
  createdAtMs,
  model,
  sending,
  drawerTurnId,
  isLatestTurn = false,
  onSendPrompt,
  onRetryTurn,
  onSessionUpdated,
  onError,
  onToggleSources,
  completedCommitmentIds,
  onCompleteCommitment,
  onInspectSource,
  onModelSettings,
}: {
  session: BuiltinSession;
  turn: BuiltinTurn;
  createdAtMs: number;
  model: string | null;
  sending: boolean;
  drawerTurnId: string | null;
  isLatestTurn?: boolean;
  onSendPrompt: (text: string) => void;
  onRetryTurn?: (turnId: string, text: string) => void;
  onSessionUpdated: (next: BuiltinSession) => void;
  onError: (msg: string) => void;
  onToggleSources: (turnId: string, list: ChatCitation[], activeId?: string | null) => void;
  completedCommitmentIds?: ReadonlySet<string>;
  onCompleteCommitment?: (commitment: OpenCommitment) => Promise<void> | void;
  onInspectSource?: (turnId: string, citations: ChatCitation[], sourceId: string, label?: string) => void;
  onModelSettings?: () => void;
}) {
  const visibleCitations = filterVisibleCitations(turn.citations || []);
  const completed = turn.state === 'completed';
  const streamingNow = turn.state === 'responding' && Boolean(turn.answer);
  const timeStr = formatTurnTime(createdAtMs);
  const triggerRetry = (nextText: string) => {
    if (onRetryTurn) onRetryTurn(turn.id, nextText);
    else onSendPrompt(nextText);
  };
  return (
    <Fragment>
      <article className="chat-message" data-turn={turn.id}>
        <UserBubble
          text={turn.question}
          disabled={sending || Boolean(session.busy)}
          onEditResend={triggerRetry}
        />
        <div className="chat-ai-row">
          <span className="chat-ai-avatar" aria-hidden="true"><WeaveLogo size={14} /></span>
          <div className="chat-ai-body">
            <BuiltinQuestionScope session={session} turn={turn} onUpdated={onSessionUpdated} onError={onError} />
            <BuiltinProgress turn={turn} onRetry={() => triggerRetry(turn.question)} onModelSettings={onModelSettings} />
            {completed && !turn.answer?.trim() && !(session.method_options?.length) && !(session.artifacts?.length) && !turn.can_record_preparation_exception && (
              <TurnFeedback
                label="回答未返回内容"
                detail="模型本轮未返回可显示的文本回复，请点击重试。"
                failure
                onRetry={() => triggerRetry(turn.question)}
                retryLabel="重试"
              />
            )}
            {turn.answer && (
              <Suspense fallback={<pre>{turn.answer}</pre>}>
                <BuiltinAnswer
                  text={turn.answer}
                  citations={turn.citations || visibleCitations}
                  streaming={streamingNow}
                  animateReveal={true}
                  onOpenCitation={cid => onToggleSources(turn.id, citationsWithTarget(visibleCitations, turn.citations, cid), cid)}
                />
              </Suspense>
            )}
            {completed && !!turn.answer && (
              <>
                <MessageActionBar
                  copyText={turn.answer}
                  citations={visibleCitations}
                  activeSources={drawerTurnId === turn.id}
                  onOpenSources={() => onToggleSources(turn.id, visibleCitations)}
                  onRegenerate={() => triggerRetry(turn.question)}
                  regenerateDisabled={sending || Boolean(session.busy)}
                  metaLabel={[model || '内置助手', timeStr].filter(Boolean).join(' · ')}
                />
                <AnswerInsightsStrip
                  question={turn.question}
                  answer={turn.answer}
                  citations={visibleCitations}
                  crossModalEvidence={turn.cross_modal_evidence}
                  crossModalLinks={turn.cross_modal_links}
                  decisionEvolutions={turn.decision_evolutions}
                  openCommitments={turn.open_commitments}
                  followups={turn.followups}
                  completedCommitmentIds={completedCommitmentIds}
                  showFollowups={isLatestTurn && !sending && !session.busy}
                  disabled={sending || Boolean(session.busy)}
                  onSelectFollowup={onSendPrompt}
                  onCompleteCommitment={onCompleteCommitment}
                  onInspectSource={
                    onInspectSource
                      ? (sourceId, label) => onInspectSource(turn.id, turn.citations || visibleCitations, sourceId, label)
                      : undefined
                  }
                />
              </>
            )}
          </div>
        </div>
      </article>
    </Fragment>
  );
});

export function BuiltinAsideRail({
  session,
  retrying,
  onPreparationTask,
  onRetryPreparation,
  onSessionUpdated,
  onError,
  onExampleRegistered,
}: {
  session: BuiltinSession;
  retrying: boolean;
  onPreparationTask: (id: string) => void;
  onRetryPreparation: () => void;
  onSessionUpdated: (next: BuiltinSession) => void;
  onError: (msg: string) => void;
  onExampleRegistered: () => void;
}) {
  return (
    <aside className="builtin-content" aria-label="关联内容">
      <h2>关联内容</h2>
      <p className="muted">本次关联的资料与生成产物，内容仍需核对。</p>
      <BuiltinProcessing session={session} onUpdated={onSessionUpdated} onError={onError} />
      <BuiltinDocumentList session={session} onUpdated={onSessionUpdated} onError={onError} />
      <BuiltinPreparation session={session} onTask={onPreparationTask} onRetry={onRetryPreparation} retrying={retrying} />
      <BuiltinGeneratedFiles session={session} onError={onError} onExampleRegistered={onExampleRegistered} />
    </aside>
  );
}
