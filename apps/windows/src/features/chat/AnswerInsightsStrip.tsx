import { memo, useMemo, useState } from 'react';
import {
  ArrowRight,
  ArrowUpRight,
  CheckCircle2,
  CheckSquare,
  Clock,
  GitBranch,
  Layers,
  Sparkles,
  Square,
  User,
} from 'lucide-react';
import type {
  ChatCitation,
  CrossModalEvidenceItem,
  CrossModalLink,
  DecisionEvolution,
  OpenCommitment,
} from '../../bridge';
import {
  buildContextualFollowups,
  formatDecisionEvolutionStatus,
  formatModalityLabel,
  resolveCommitmentTimelineEntryId,
} from './chatEvidenceInsights';

export interface AnswerInsightsStripProps {
  question: string;
  answer: string;
  citations?: readonly ChatCitation[];
  crossModalEvidence?: readonly CrossModalEvidenceItem[];
  crossModalLinks?: readonly CrossModalLink[];
  decisionEvolutions?: readonly DecisionEvolution[];
  openCommitments?: readonly OpenCommitment[];
  followups?: readonly string[];
  completedCommitmentIds?: ReadonlySet<string>;
  showFollowups?: boolean;
  disabled?: boolean;
  onSelectFollowup?: (prompt: string) => void;
  onCompleteCommitment?: (commitment: OpenCommitment) => Promise<void> | void;
  onInspectSource?: (sourceId: string, label?: string) => void;
}

export const AnswerInsightsStrip = memo(function AnswerInsightsStrip({
  question,
  answer,
  citations,
  crossModalEvidence,
  crossModalLinks,
  decisionEvolutions,
  openCommitments,
  followups: llmFollowups,
  completedCommitmentIds,
  showFollowups = false,
  disabled = false,
  onSelectFollowup,
  onCompleteCommitment,
  onInspectSource,
}: AnswerInsightsStripProps) {
  const [localCompletedIds, setLocalCompletedIds] = useState<Set<string>>(() => new Set());
  const [completingId, setCompletingId] = useState<string | null>(null);

  const evidenceItems = useMemo(
    () => (crossModalEvidence ?? []).slice(0, 4),
    [crossModalEvidence],
  );
  const evolutions = useMemo(
    () => (decisionEvolutions ?? []).slice(0, 3),
    [decisionEvolutions],
  );
  const commitments = useMemo(
    () => (openCommitments ?? []).slice(0, 4),
    [openCommitments],
  );
  const followups = useMemo(
    () =>
      showFollowups && onSelectFollowup
        ? buildContextualFollowups({
            question,
            answer,
            llmFollowups,
            citations,
            decisionEvolutions,
            openCommitments,
          })
        : [],
    [showFollowups, onSelectFollowup, question, answer, llmFollowups, citations, decisionEvolutions, openCommitments],
  );

  async function handleComplete(item: OpenCommitment) {
    const alreadyDone = completedCommitmentIds ? completedCommitmentIds.has(item.id) : localCompletedIds.has(item.id);
    if (!onCompleteCommitment || completingId || alreadyDone) return;
    setCompletingId(item.id);
    if (!completedCommitmentIds) {
      setLocalCompletedIds(prev => new Set(prev).add(item.id));
    }
    try {
      await onCompleteCommitment(item);
    } catch {
      if (!completedCommitmentIds) {
        setLocalCompletedIds(prev => {
          const next = new Set(prev);
          next.delete(item.id);
          return next;
        });
      }
    } finally {
      setCompletingId(null);
    }
  }

  if (!evidenceItems.length && !evolutions.length && !commitments.length && !followups.length) {
    return null;
  }

  const linkCount = crossModalLinks?.length ?? 0;

  return (
    <div className="answer-insights-strip" data-testid="answer-insights-strip">
      {evidenceItems.length > 0 && (
        <section className="answer-intel-card is-cross-modal" aria-label="跨源佐证脉络">
          <div className="answer-intel-head">
            <Layers size={13} strokeWidth={1.9} aria-hidden="true" />
            <strong>跨源佐证脉络</strong>
            <span className="answer-intel-count">
              {evidenceItems.length} 处线索{linkCount > 0 ? ` · ${linkCount} 组时序印证` : ''}
            </span>
          </div>
          <div className="answer-cross-modal-chips">
            {evidenceItems.map(ev => {
              const datePart = [ev.occurred_date, ev.occurred_time?.slice(0, 5)].filter(Boolean).join(' ');
              const content = (
                <>
                  <span className="answer-cross-mod-badge" data-mod={ev.modality}>
                    {formatModalityLabel(ev.modality)}
                  </span>
                  <span className="answer-cross-mod-title">{ev.title}</span>
                  {datePart && <small>{datePart}</small>}
                  {onInspectSource && <ArrowUpRight size={11} strokeWidth={2} aria-hidden="true" />}
                </>
              );
              return onInspectSource ? (
                <button
                  key={ev.id}
                  type="button"
                  className="answer-cross-modal-chip is-clickable"
                  data-testid={`cross-modal-chip-${ev.id}`}
                  title={ev.excerpt || ev.source_label}
                  onClick={() => onInspectSource(ev.id, ev.title)}
                >
                  {content}
                </button>
              ) : (
                <span key={ev.id} className="answer-cross-modal-chip" title={ev.excerpt || ev.source_label}>
                  {content}
                </span>
              );
            })}
          </div>
        </section>
      )}

      {evolutions.length > 0 && (
        <section className="answer-intel-card is-evolution" aria-label="决策演进对比">
          <div className="answer-intel-head">
            <GitBranch size={13} strokeWidth={1.9} aria-hidden="true" />
            <strong>决策演进脉络</strong>
            <span className="answer-intel-count">{evolutions.length} 项变更</span>
          </div>
          <ul className="answer-intel-list">
            {evolutions.map((evo, idx) => {
              const badge = formatDecisionEvolutionStatus(evo.status);
              return (
                <li key={`${evo.subject}-${evo.dimension}-${idx}`} className="answer-evolution-row">
                  <div className="answer-evolution-top">
                    <strong className="answer-evolution-subject">{evo.subject}</strong>
                    {evo.dimension && <span className="answer-evolution-dim">{evo.dimension}</span>}
                    <span className="answer-intel-pill" data-tone={badge.tone}>{badge.label}</span>
                  </div>
                  <div className="answer-evolution-diff">
                    {onInspectSource && evo.previous.id ? (
                      <button
                        type="button"
                        className="answer-evo-node is-prev is-clickable"
                        title={`查看原定记录：${evo.previous.title}`}
                        onClick={() => onInspectSource(evo.previous.id, evo.previous.title)}
                      >
                        <span className="answer-evo-tag">原定</span>
                        <span className="answer-evo-val">{evo.previous.value}</span>
                        {(evo.previous.date || evo.previous.modality) && (
                          <small>
                            {[formatModalityLabel(evo.previous.modality), evo.previous.date].filter(Boolean).join(' · ')}
                          </small>
                        )}
                      </button>
                    ) : (
                      <span className="answer-evo-node is-prev">
                        <span className="answer-evo-tag">原定</span>
                        <span className="answer-evo-val">{evo.previous.value}</span>
                        {(evo.previous.date || evo.previous.modality) && (
                          <small>
                            {[formatModalityLabel(evo.previous.modality), evo.previous.date].filter(Boolean).join(' · ')}
                          </small>
                        )}
                      </span>
                    )}
                    <ArrowRight size={13} strokeWidth={2} className="answer-evo-arrow" aria-hidden="true" />
                    {onInspectSource && evo.latest.id ? (
                      <button
                        type="button"
                        className="answer-evo-node is-latest is-clickable"
                        title={`查看最新记录：${evo.latest.title}`}
                        onClick={() => onInspectSource(evo.latest.id, evo.latest.title)}
                      >
                        <span className="answer-evo-tag">最新</span>
                        <span className="answer-evo-val">{evo.latest.value}</span>
                        {(evo.latest.date || evo.latest.modality) && (
                          <small>
                            {[formatModalityLabel(evo.latest.modality), evo.latest.date].filter(Boolean).join(' · ')}
                          </small>
                        )}
                      </button>
                    ) : (
                      <span className="answer-evo-node is-latest">
                        <span className="answer-evo-tag">最新</span>
                        <span className="answer-evo-val">{evo.latest.value}</span>
                        {(evo.latest.date || evo.latest.modality) && (
                          <small>
                            {[formatModalityLabel(evo.latest.modality), evo.latest.date].filter(Boolean).join(' · ')}
                          </small>
                        )}
                      </span>
                    )}
                  </div>
                  {evo.summary && <p className="answer-intel-summary">{evo.summary}</p>}
                </li>
              );
            })}
          </ul>
        </section>
      )}

      {commitments.length > 0 && (
        <section className="answer-intel-card is-commitment" aria-label="未完成承诺与待办线索">
          <div className="answer-intel-head">
            <CheckSquare size={13} strokeWidth={1.9} aria-hidden="true" />
            <strong>待跟进承诺与行动项</strong>
            <span className="answer-intel-count">{commitments.length} 项</span>
          </div>
          <ul className="answer-intel-list">
            {commitments.map(item => {
              const isDone = completedCommitmentIds ? completedCommitmentIds.has(item.id) : localCompletedIds.has(item.id);
              const isBusy = completingId === item.id;
              const canComplete = Boolean(onCompleteCommitment && resolveCommitmentTimelineEntryId(item));
              return (
                <li key={item.id} className={`answer-commitment-row${isDone ? ' is-completed' : ''}`}>
                  <div className="answer-commitment-main">
                    <span className="answer-commitment-text">{item.text}</span>
                    <div className="answer-commitment-meta">
                      {item.owner && (
                        <span className="answer-meta-chip">
                          <User size={10.5} strokeWidth={1.9} aria-hidden="true" />
                          {item.owner}
                        </span>
                      )}
                      {item.due_hint && (
                        <span className="answer-meta-chip is-amber">
                          <Clock size={10.5} strokeWidth={1.9} aria-hidden="true" />
                          {item.due_hint}
                        </span>
                      )}
                      {onInspectSource && item.source_id ? (
                        <button
                          type="button"
                          className="answer-meta-chip is-link"
                          title={`查看出处：${item.source_label}`}
                          onClick={() => onInspectSource(item.source_id, item.source_label)}
                        >
                          {formatModalityLabel(item.modality)}
                          {item.occurred_date ? ` · ${item.occurred_date}` : ''}
                          <ArrowUpRight size={10} strokeWidth={2} aria-hidden="true" />
                        </button>
                      ) : (
                        <span className="answer-meta-chip">
                          {formatModalityLabel(item.modality)}
                          {item.occurred_date ? ` · ${item.occurred_date}` : ''}
                        </span>
                      )}
                      {canComplete && (
                        <button
                          type="button"
                          className={`answer-commit-done-btn${isDone ? ' is-done' : ''}`}
                          data-testid={`complete-commitment-${item.id}`}
                          disabled={disabled || isBusy || isDone}
                          onClick={() => void handleComplete(item)}
                        >
                          {isDone ? (
                            <>
                              <CheckCircle2 size={11.5} strokeWidth={2} aria-hidden="true" />
                              <span>已完成</span>
                            </>
                          ) : (
                            <>
                              <Square size={11} strokeWidth={2} aria-hidden="true" />
                              <span>{isBusy ? '更新中…' : '标为完成'}</span>
                            </>
                          )}
                        </button>
                      )}
                    </div>
                  </div>
                  {item.evidence_quote && (
                    <p className="answer-commitment-quote" title={item.source_label}>
                      “{item.evidence_quote}”
                    </p>
                  )}
                </li>
              );
            })}
          </ul>
        </section>
      )}

      {followups.length > 0 && onSelectFollowup && (
        <div className="chat-followup-row" role="group" aria-label="推荐追问" data-testid="chat-followup-chips">
          <span className="chat-followup-lead" aria-hidden="true">
            <Sparkles size={11.5} strokeWidth={2} />
            <span>继续深挖</span>
          </span>
          {followups.map(chip => (
            <button
              key={chip.id}
              type="button"
              className="chat-followup-chip"
              disabled={disabled}
              title={chip.prompt}
              onClick={() => onSelectFollowup(chip.prompt)}
            >
              <span>{chip.label}</span>
              <ArrowRight size={11.5} strokeWidth={1.9} aria-hidden="true" />
            </button>
          ))}
        </div>
      )}
    </div>
  );
});
