import { Fragment, memo } from 'react';
import type { ChatCitation, OpenCommitment } from '../../bridge';
import { humanizeUiError } from '../../lib/humanizeUiError';
import { AnswerInsightsStrip } from './AnswerInsightsStrip';
import { BuiltinAnswer } from './BuiltinAnswer';
import { astToText, readAnswerAst, StructuredAstAnswer } from './ChatAnswerView';
import {
  EGRESS_BUDGET_ACTION_LABEL,
  isEgressBudgetError,
  resolveEgressBudgetMessage,
} from './chatBudgetGuidance';
import { ChatApprovalCard } from './ChatComposerPrimitives';
import { phaseLabels, type ChatEntry } from './chatPaneHelpers';
import { formatTurnTime } from './chatStorage';
import { citationsWithTarget } from './markdownUtils';
import { filterVisibleCitations, MessageActionBar } from './SourcesDrawer';
import { ThinkingAccordion } from './ThinkingAccordion';
import { ToolStepsAccordion } from './ToolStepsAccordion';
import { TurnFeedback } from './TurnFeedback';
import { UserBubble } from './UserBubble';
import { WeaveLogo } from './WeaveLogo';

export const ChatLlmTurnArticle = memo(function ChatLlmTurnArticle({
  entry: e,
  liveThinking,
  harnessName,
  phases,
  submitting,
  hasPending,
  approvingId,
  drawerMessageId,
  isLatestTurn = false,
  onRegenerate,
  onDelete,
  onDecideApproval,
  onToggleSources,
  onAdjust,
  onSelectFollowup,
  completedCommitmentIds,
  onCompleteCommitment,
  onInspectSource,
  onModelSettings,
}: {
  entry: ChatEntry;
  liveThinking?: string;
  harnessName: string;
  phases: Record<string, string>;
  submitting: boolean;
  hasPending: boolean;
  approvingId: string | null;
  drawerMessageId: string | null;
  isLatestTurn?: boolean;
  onRegenerate: (entryId: string, promptText: string) => void;
  onDelete: (entryId: string) => void;
  onDecideApproval: (entryId: string, requestId: string, approve: boolean) => void;
  onToggleSources: (messageId: string, citations: ChatCitation[], activeId?: string | null) => void;
  onAdjust: (entryId: string) => void;
  onSelectFollowup?: (prompt: string) => void;
  completedCommitmentIds?: ReadonlySet<string>;
  onCompleteCommitment?: (commitment: OpenCommitment) => Promise<void> | void;
  onInspectSource?: (turnId: string, citations: ChatCitation[], sourceId: string, label?: string) => void;
  onModelSettings?: () => void;
}) {
  const answered = e.message.state === 'answered' && !e.stopping;
  const streamingNow = e.pending && Boolean(e.message.markdown);
  const thinkingText = e.pending
    ? (liveThinking || e.message.thinking_summary || '')
    : (e.message.thinking_summary || liveThinking || '');
  const thinkingStreaming = Boolean(e.pending && !e.stopping && thinkingText.trim());
  const ast = !e.message.markdown ? readAnswerAst(e.message.answer, e.message.citations) : null;
  const usedIds = ast ? new Set(ast.source_index.map(s => s.id)) : undefined;
  const visibleCitations = filterVisibleCitations(e.message.citations, usedIds);
  const copyText = e.message.markdown || astToText(ast);
  const timeStr = formatTurnTime(e.createdAtMs);
  const displayEngineName = e.restored
    ? (e.originEngineLabel || e.modelLabel || '助手')
    : harnessName;
  const effectivePhases = e.restored ? phaseLabels(displayEngineName) : phases;
  const metaLabel = [e.modelLabel || displayEngineName, timeStr].filter(Boolean).join(' · ');
  const isBudgetError = !e.stopping && isEgressBudgetError(e.message.error_code, e.message.detail);
  const feedbackDetail = e.stopping
    ? undefined
    : isBudgetError
      ? resolveEgressBudgetMessage(e.message.detail)
      : e.message.detail
        ? humanizeUiError({ code: e.message.error_code, message: e.message.detail })
        : undefined;

  return (
    <Fragment>
      <article className="chat-message" data-message={e.id}>
        <UserBubble
          text={e.question}
          disabled={e.pending || submitting}
          onEditResend={nextText => onRegenerate(e.id, nextText)}
          onDelete={() => onDelete(e.id)}
        />
        <div className="chat-ai-row">
          <span className="chat-ai-avatar" aria-hidden="true"><WeaveLogo size={14} /></span>
          <div className="chat-ai-body">
            {!answered && !streamingNow && !thinkingStreaming && (
              <TurnFeedback
                label={e.stopping ? '正在停止…' : effectivePhases[e.message.state] || '正在思考…'}
                detail={feedbackDetail}
                errorCode={e.stopping ? undefined : e.message.error_code}
                errorDetail={e.stopping ? undefined : e.message.error_detail}
                active={e.pending || e.stopping}
                failure={['failed', 'unavailable'].includes(e.message.state)}
                actionLabel={isBudgetError && onModelSettings ? EGRESS_BUDGET_ACTION_LABEL : undefined}
                onAction={isBudgetError ? onModelSettings : undefined}
                onRetry={!e.pending && !e.stopping ? () => onRegenerate(e.id, e.question) : undefined}
                retryLabel={e.message.state === 'stopped' || e.message.state === 'cancelled' ? '重新生成' : '重试'}
              />
            )}
            {Boolean(thinkingText.trim()) && (
              <ThinkingAccordion text={thinkingText} streaming={thinkingStreaming && !streamingNow} />
            )}
            {!!e.message.tool_steps?.length && (
              <ToolStepsAccordion steps={e.message.tool_steps} defaultOpen={false} />
            )}
            {e.message.pending_approval && (
              <ChatApprovalCard
                ariaLabel="等待确认的操作"
                heading={e.message.pending_approval.summary}
                details={e.message.pending_approval.details}
                busy={approvingId === e.message.pending_approval.request_id}
                approveLabel="允许执行"
                rejectLabel="拒绝"
                onApprove={() => onDecideApproval(e.id, e.message.pending_approval!.request_id, true)}
                onReject={() => onDecideApproval(e.id, e.message.pending_approval!.request_id, false)}
              />
            )}
            {e.message.markdown ? (
              <BuiltinAnswer
                text={e.message.markdown}
                citations={e.message.citations}
                streaming={streamingNow}
                animateReveal={!e.restored}
                onOpenCitation={cid => onToggleSources(e.id, citationsWithTarget(visibleCitations, e.message.citations, cid), cid)}
              />
            ) : (
              <StructuredAstAnswer
                answer={e.message.answer}
                citations={e.message.citations}
                animateReveal={!e.restored}
                onOpenCitation={cid => onToggleSources(e.id, citationsWithTarget(visibleCitations, e.message.citations, cid), cid)}
              />
            )}
            {answered && (
              <>
                <MessageActionBar
                  copyText={copyText}
                  citations={visibleCitations}
                  activeSources={drawerMessageId === e.id}
                  onOpenSources={() => onToggleSources(e.id, visibleCitations)}
                  canAdjust={e.message.can_adjust}
                  adjustDisabled={e.pending || e.stopping}
                  onAdjust={() => onAdjust(e.id)}
                  onRegenerate={() => onRegenerate(e.id, e.question)}
                  regenerateDisabled={submitting || hasPending}
                  metaLabel={metaLabel}
                />
                <AnswerInsightsStrip
                  question={e.question}
                  answer={copyText}
                  citations={visibleCitations}
                  crossModalEvidence={e.message.cross_modal_evidence}
                  crossModalLinks={e.message.cross_modal_links}
                  decisionEvolutions={e.message.decision_evolutions}
                  openCommitments={e.message.open_commitments}
                  followups={e.message.followups}
                  completedCommitmentIds={completedCommitmentIds}
                  showFollowups={isLatestTurn && !submitting && !hasPending}
                  disabled={submitting || hasPending}
                  onSelectFollowup={onSelectFollowup}
                  onCompleteCommitment={onCompleteCommitment}
                  onInspectSource={
                    onInspectSource
                      ? (sourceId, label) => onInspectSource(e.id, e.message.citations || visibleCitations, sourceId, label)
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
