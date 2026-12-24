//! Resolve displayed relations through their owners. Evidence keys select edges,
//! while the owners supply the current records and exact source positions.
use super::*;
use memoweave_memory::{AssertionOrigin, FactView};
use memoweave_memory_graph::{EvidenceEdge, GraphNode, NodeKind, Relation};
use memoweave_understanding::outcomes::WorkEventRecord;
use std::collections::HashSet;

#[derive(PartialEq, Eq)]
pub(super) struct RelationEvidence {
    pub origin: GraphEvidenceOrigin,
    pub references: Vec<EvidenceRef>,
}

fn claim_origin(fact: &FactView) -> GraphEvidenceOrigin {
    match fact.claim.body.origin {
        AssertionOrigin::ModelSuggestion => GraphEvidenceOrigin::ModelSuggestion,
        AssertionOrigin::UserStatement => GraphEvidenceOrigin::UserStatement,
        AssertionOrigin::ToolObservation => GraphEvidenceOrigin::ToolObservation,
    }
}

impl DesktopRoot {
    fn graph_work_record(
        &self,
        node: &GraphNode,
        epochs: &Epochs,
    ) -> Result<WorkEventRecord, UiError> {
        self.modules
            .outcomes
            .event(
                node.entity.ok_or_else(unavailable)?,
                &UseScope::LongTerm,
                epochs,
            )
            .map_err(|_| unavailable())
    }

    fn graph_observations(&self, id: EntityId) -> Result<Vec<EvidenceRef>, UiError> {
        Ok(self
            .modules
            .episodes
            .episode(id, &UseScope::LongTerm)
            .map_err(|_| unavailable())?
            .record
            .episode
            .observations)
    }

    fn graph_speaker_evidence(
        &self,
        observation: EntityId,
        people: &[(EntityId, Option<&str>)],
    ) -> Result<Vec<EvidenceRef>, UiError> {
        let detail = self
            .event_details
            .context_detail(DetailContext::Observation, observation)?;
        people
            .iter()
            .map(|(person, key)| {
                let segment = detail
                    .sources
                    .iter()
                    .flat_map(|source| &source.units)
                    .find_map(|unit| {
                        let segment = unit.speaker_review_key.as_deref()?;
                        (key.is_none_or(|key| key == segment)
                            && unit.speaker.as_ref().is_some_and(|speaker| {
                                speaker.id == *person && speaker.status == "user_confirmed"
                            }))
                        .then_some(segment)
                    })
                    .ok_or_else(unavailable)?;
                let (_, point) = self.event_details.speaker_point(
                    DetailContext::Observation,
                    observation,
                    &detail.version,
                    segment,
                )?;
                Ok(point.transcript)
            })
            .collect()
    }

    pub(super) fn graph_relation_evidence(
        &self,
        edge: &EvidenceEdge,
        from: &GraphNode,
        to: &GraphNode,
        epochs: &Epochs,
    ) -> Result<RelationEvidence, UiError> {
        use GraphEvidenceOrigin as Origin;
        use Relation::*;
        let (origin, mut references) = match edge.relation {
            relation if relation.is_work_link() => {
                let record = self.graph_work_record(from, epochs)?;
                let previous = self.graph_work_record(to, epochs)?;
                if record.current_token() != edge.evidence_key
                    || !record.command.links.iter().any(|link| {
                        link.previous == previous.id
                            && (relation == RelatedWork
                                || crate::graph_paths::work_relation(&link.relation) == relation)
                    })
                {
                    return Err(unavailable());
                }
                let mut references = record.supporting_evidence();
                references.extend(previous.supporting_evidence());
                (Origin::WorkRecord, references)
            }
            Evidence if edge.status == "native_import_receipt" => (Origin::ImportReceipt, vec![]),
            Evidence if from.kind == NodeKind::Event && to.kind == NodeKind::Observation => {
                let observation = to.entity.ok_or_else(unavailable)?;
                let record = self.graph_work_record(from, epochs)?;
                if record.event.episode_id != observation {
                    return Err(unavailable());
                }
                (
                    Origin::Observation,
                    self.graph_observations(observation)?
                        .into_iter()
                        .filter(|r| self.modules.sources.resolve(r, &UseScope::LongTerm).is_ok())
                        .collect(),
                )
            }
            Participant | Project | Evidence if from.kind == NodeKind::Event => {
                let record = self.graph_work_record(from, epochs)?;
                if edge.relation == Project
                    && let Some(reference) = &record.project_review_confirmation
                {
                    (Origin::UserReview, vec![reference.clone()])
                } else {
                    (
                        Origin::WorkRecord,
                        record
                            .supporting_evidence()
                            .into_iter()
                            .filter(|r| to.source.as_ref().is_none_or(|source| &r.source == source))
                            .collect(),
                    )
                }
            }
            ObservedIn => {
                let source = to.source.as_ref().ok_or_else(unavailable)?;
                let observations = self.graph_observations(from.entity.ok_or_else(unavailable)?)?;
                (
                    Origin::Observation,
                    observations
                        .into_iter()
                        .filter(|r| &r.source == source)
                        .filter(|r| self.modules.sources.resolve(r, &UseScope::LongTerm).is_ok())
                        .collect(),
                )
            }
            CandidateFact | ConfirmedFact | HistoricalFact => {
                let fact = self.graph_fact(to)?.ok_or_else(unavailable)?;
                let evidence = &fact.claim.body.evidence;
                if let Some(source) = &from.source {
                    (
                        claim_origin(&fact),
                        evidence
                            .iter()
                            .filter(|r| &r.source == source)
                            .cloned()
                            .collect(),
                    )
                } else {
                    let id = from.entity.ok_or_else(unavailable)?;
                    let sources: HashSet<_> = match from.kind {
                        NodeKind::Observation => self
                            .graph_observations(id)?
                            .into_iter()
                            .map(|r| r.source)
                            .collect(),
                        NodeKind::Event => match self.import_activities.graph(id)? {
                            Some(graph) => {
                                graph.nodes.into_iter().filter_map(|n| n.source).collect()
                            }
                            None => self
                                .graph_work_record(from, epochs)?
                                .supporting_evidence()
                                .into_iter()
                                .map(|r| r.source)
                                .collect(),
                        },
                        _ => return Err(unavailable()),
                    };
                    (
                        Origin::SharedSource,
                        evidence
                            .iter()
                            .filter(|r| sources.contains(&r.source))
                            .cloned()
                            .collect(),
                    )
                }
            }
            Subject | Project if from.kind == NodeKind::Fact => {
                let fact = self.graph_fact(from)?.ok_or_else(unavailable)?;
                (claim_origin(&fact), fact.claim.body.evidence.clone())
            }
            MentionedIn | AssignedBy | AssignedTo => {
                let mut refs = self.graph_mention_evidence_for_edge(edge, from, to, epochs);
                if refs.is_empty()
                    && let Some(single) = self.graph_mention_evidence(from)
                {
                    refs.push(single);
                }
                if refs.is_empty()
                    && let Some(src) = to.source.as_ref().or(from.source.as_ref())
                    && let Ok(view) = self.modules.sources.view(src, &UseScope::LongTerm)
                    && let Some(first) = view.units.first()
                {
                    refs.push(EvidenceRef {
                        source: src.clone(),
                        source_revision: view.revision,
                        locator: EvidenceLocator::Text {
                            unit: first.unit.clone(),
                            start_char: 0,
                            end_char: first.text.chars().count().min(300) as u32,
                        },
                    });
                }
                (Origin::TextRule, refs)
            }
            Speaker => (
                Origin::UserReview,
                self.graph_speaker_evidence(
                    to.entity.ok_or_else(unavailable)?,
                    &[(
                        from.entity.ok_or_else(unavailable)?,
                        Some(edge.evidence_key.as_str()),
                    )],
                )?,
            ),
            CoParticipant => {
                let observation = edge
                    .evidence_key
                    .strip_prefix("observation:")
                    .and_then(|id| uuid::Uuid::parse_str(id).ok())
                    .and_then(|id| EntityId::try_from(id).ok())
                    .ok_or_else(unavailable)?;
                (
                    Origin::SharedObservation,
                    self.graph_speaker_evidence(
                        observation,
                        &[
                            (from.entity.ok_or_else(unavailable)?, None),
                            (to.entity.ok_or_else(unavailable)?, None),
                        ],
                    )?,
                )
            }
            _ => return Err(unavailable()),
        };
        let mut seen = HashSet::new();
        references.retain(|r| seen.insert(r.clone()));
        if origin != Origin::ImportReceipt && references.is_empty() {
            return Err(unavailable());
        }
        Ok(RelationEvidence { origin, references })
    }
}
