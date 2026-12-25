import { memo, useMemo } from 'react';
import { ArrowRight, CheckSquare, Clock, GitBranch, Sparkles, User } from 'lucide-react';
import type { ChatCitation, DecisionEvolution, OpenCommitment } from '../../bridge';
import {
  buildContextualFollowups,
  formatDecisionEvolutionStatus,
  formatModalityLabel,
} from './chatEvidenceInsights';

export interface AnswerInsightsStripProps {
  question: string;
  answer: string;
  citations?: readonly ChatCitation[];
  decisionEvolutions?: readonly DecisionEvolution[];
  openCommitments?: readonly OpenCommitment[];
  showFollowups?: boolean;
  disabled?: boolean;
  onSelectFollowup?: (prompt: string) => void;
}

export const AnswerInsightsStrip = memo(function AnswerInsightsStrip({
  question,
  answer,
  citations,
  decisionEvolutions,
  openCommitments,
  showFollowups = false,
  disabled = false,
  onSelectFollowup,
}: AnswerInsightsStripProps) {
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
            citations,
            decisionEvolutions,
            openCommitments,
          })
        : [],
    [showFollowups, onSelectFollowup, question, answer, citations, decisionEvolutions, openCommitments],
  );

  if (!evolutions.length && !commitments.length && !followups.length) {
    return null;
  }

  return (
    <div className="answer-insights-strip" data-testid="answer-insights-strip">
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
                    <span className="answer-evo-node is-prev">
                      <span className="answer-evo-tag">原定</span>
                      <span className="answer-evo-val">{evo.previous.value}</span>
                      {(evo.previous.date || evo.previous.modality) && (
                        <small>
                          {[formatModalityLabel(evo.previous.modality), evo.previous.date].filter(Boolean).join(' · ')}
                        </small>
                      )}
                    </span>
                    <ArrowRight size={13} strokeWidth={2} className="answer-evo-arrow" aria-hidden="true" />
                    <span className="answer-evo-node is-latest">
                      <span className="answer-evo-tag">最新</span>
                      <span className="answer-evo-val">{evo.latest.value}</span>
                      {(evo.latest.date || evo.latest.modality) && (
                        <small>
                          {[formatModalityLabel(evo.latest.modality), evo.latest.date].filter(Boolean).join(' · ')}
                        </small>
                      )}
                    </span>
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
            {commitments.map(item => (
              <li key={item.id} className="answer-commitment-row">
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
                    <span className="answer-meta-chip">
                      {formatModalityLabel(item.modality)}
                      {item.occurred_date ? ` · ${item.occurred_date}` : ''}
                    </span>
                  </div>
                </div>
                {item.evidence_quote && (
                  <p className="answer-commitment-quote" title={item.source_label}>
                    “{item.evidence_quote}”
                  </p>
                )}
              </li>
            ))}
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
