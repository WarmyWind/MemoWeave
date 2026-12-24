use crate::{
    graph_paths::{WorkNeighborhoodQuery, facts_for_sources, work_neighborhood},
    pi_query::PiQueryServices,
};
use memoweave_domain::{
    EntityId, Epochs, OccurrenceTime, RevisionRef, SourceRef, TimeMark, calendar::occurrence_day,
};
use memoweave_ingestion::{DocumentUnit, EvidenceLocator, EvidenceRef, EvidenceResolver};
use memoweave_memory::FactView;
use memoweave_memory_graph::Relation;
use memoweave_policy::UseScope;
use memoweave_retrieval::fulltext::FulltextHit;
use memoweave_retrieval::hybrid::HybridResult;
use serde::Serialize;
use std::collections::{BTreeSet, HashSet};

#[derive(Serialize)]
pub(crate) struct WorkStep {
    from: EntityId,
    to: EntityId,
    from_label: String,
    to_label: String,
    relation: Relation,
    from_occurred: OccurrenceTime,
    to_occurred: OccurrenceTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    calendar_days_since_previous: Option<i64>,
    #[serde(skip)]
    from_version: String,
    #[serde(skip)]
    to_version: String,
}

fn calendar_days_since_previous(
    current: &OccurrenceTime,
    previous: &OccurrenceTime,
) -> Option<i64> {
    fn zone(value: &OccurrenceTime) -> Option<&str> {
        match value {
            OccurrenceTime::Known { at } => Some(&at.original_timezone),
            OccurrenceTime::Interval { range }
                if range.start.original_timezone == range.end.original_timezone =>
            {
                Some(&range.start.original_timezone)
            }
            _ => None,
        }
    }
    if zone(current)? != zone(previous)? {
        return None;
    }
    let days = (occurrence_day(current)? - occurrence_day(previous)?).num_days();
    (days >= 0).then_some(days)
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Path {
    Work {
        steps: Vec<WorkStep>,
        references: Vec<EvidenceRef>,
    },
    SharedFact {
        revision: RevisionRef,
        predicate: String,
        state: &'static str,
        #[serde(skip)]
        head: RevisionRef,
        references: Vec<EvidenceRef>,
    },
}

impl Path {
    pub(crate) fn references(&self) -> &[EvidenceRef] {
        match self {
            Self::Work { references, .. } | Self::SharedFact { references, .. } => references,
        }
    }

    fn current(&self, service: &PiQueryServices, epochs: &Epochs, now: &TimeMark) -> bool {
        let scope = UseScope::LongTerm;
        match self {
            Self::Work { steps, .. } => steps.iter().all(|step| {
                [(step.from, &step.from_version), (step.to, &step.to_version)]
                    .into_iter()
                    .all(|(id, token)| {
                        service
                            .outcomes
                            .event(id, &scope, epochs)
                            .is_ok_and(|event| event.current_token() == *token)
                    })
            }),
            Self::SharedFact { revision, head, .. } => service
                .memory
                .current_source_fact(revision, now)
                .is_ok_and(|fact| fact.head_revision == *head),
        }
    }
}

#[derive(Default)]
pub(crate) struct RecallGraph {
    pub paths: Vec<Path>,
    pub truncated: bool,
}

impl RecallGraph {
    pub(crate) fn current(
        &self,
        service: &PiQueryServices,
        epochs: &Epochs,
        at: &TimeMark,
    ) -> bool {
        self.paths
            .iter()
            .all(|path| path.current(service, epochs, at))
    }
}

fn text_evidence(reference: &EvidenceRef) -> bool {
    matches!(reference.locator, EvidenceLocator::Text { .. })
}

fn trim_evidence(reference: &EvidenceRef) -> EvidenceRef {
    let mut reference = reference.clone();
    if let EvidenceLocator::Text {
        start_char,
        end_char,
        ..
    } = &mut reference.locator
    {
        *end_char = (*end_char).min(start_char.saturating_add(900));
    }
    reference
}

fn fact_path(fact: FactView, seeds: &BTreeSet<String>) -> Option<Path> {
    let refs = &fact.claim.body.evidence;
    let anchor = refs
        .iter()
        .find(|r| text_evidence(r) && seeds.contains(&r.source.idempotency_key()))?;
    let peer = refs
        .iter()
        .find(|r| text_evidence(r) && r.source != anchor.source)?;
    let state = if fact.claim.change == memoweave_memory::ProposalKind::Conflict {
        "conflict"
    } else if fact.claim.body.confirmed_by_user {
        "user_confirmed"
    } else {
        "candidate"
    };
    Some(Path::SharedFact {
        revision: fact.claim.revision.clone(),
        head: fact.head_revision.clone(),
        predicate: fact.claim.body.predicate.clone(),
        state,
        references: vec![trim_evidence(anchor), trim_evidence(peer)],
    })
}

pub(crate) fn expand(
    service: &PiQueryServices,
    result: &HybridResult,
    seeds: &[EntityId],
    project: Option<EntityId>,
    at: &TimeMark,
    epochs: &Epochs,
    live: &dyn Fn() -> bool,
) -> RecallGraph {
    let mut output = RecallGraph::default();
    let mut steps_seen = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let sources: Vec<SourceRef> = result
        .evidence
        .iter()
        .filter_map(|hit| {
            seen.insert(hit.reference.source.idempotency_key())
                .then(|| hit.reference.source.clone())
        })
        .take(8)
        .collect();
    let mut starts = seeds.iter().copied().take(2).collect::<Vec<_>>();
    if starts.len() < 2
        && !sources.is_empty()
        && live()
        && let Ok(events) = service
            .outcomes
            .event_candidates_for_sources(&sources, at, 6)
    {
        for event in events {
            if !starts.contains(&event) {
                starts.push(event);
            }
        }
    }
    let matches_project = |candidate: Option<EntityId>| {
        project.is_none_or(|p| {
            candidate
                .and_then(|id| service.memory.resolve_entity(id).ok())
                .is_some_and(|entry| entry.entity.id == p)
        })
    };
    let mut expanded = 0;
    for start in starts {
        if !live() {
            break;
        }
        let Ok(neighborhood) = work_neighborhood(
            &service.outcomes,
            WorkNeighborhoodQuery {
                start,
                at,
                epochs,
                hops: 2,
                live,
                readable: &|record| {
                    matches_project(record.event.project)
                        && record
                            .supporting_evidence()
                            .iter()
                            .all(|r| service.disclosable(r))
                },
            },
        ) else {
            continue;
        };
        expanded += 1;
        output.truncated |= neighborhood.truncated;
        let paths = neighborhood.paths(start);
        output.truncated |= paths.len() > 4;
        for path in paths.into_iter().take(4) {
            let steps: Vec<_> = path
                .iter()
                .map(|step| {
                    let from = &neighborhood.records[&step.from];
                    let to = &neighborhood.records[&step.to];
                    WorkStep {
                        from: from.id,
                        to: to.id,
                        relation: step.relation,
                        from_occurred: from.occurred.clone(),
                        to_occurred: to.occurred.clone(),
                        calendar_days_since_previous: calendar_days_since_previous(
                            &from.occurred,
                            &to.occurred,
                        ),
                        from_label: from.contribution.extent.chars().take(160).collect(),
                        to_label: to.contribution.extent.chars().take(160).collect(),
                        from_version: from.current_token(),
                        to_version: to.current_token(),
                    }
                })
                .collect();
            let records: BTreeSet<_> = path.iter().flat_map(|step| [step.from, step.to]).collect();
            let references: Option<Vec<_>> = records
                .iter()
                .map(|id| {
                    neighborhood.records[id]
                        .supporting_evidence()
                        .iter()
                        .find(|r| text_evidence(r))
                        .map(trim_evidence)
                })
                .collect();
            if let Some(references) = references
                && steps_seen.insert(path)
            {
                output.paths.push(Path::Work { steps, references });
            }
        }
        if expanded == 2 {
            break;
        }
    }
    if !sources.is_empty()
        && live()
        && let Ok(facts) = facts_for_sources(&service.memory, &sources, at, 24, |r| {
            service.disclosable(r)
        })
    {
        output.truncated |= facts.truncated;
        let seeds = sources.iter().map(SourceRef::idempotency_key).collect();
        let paths: Vec<_> = facts
            .items
            .into_iter()
            .filter(|fact| matches_project(fact.claim.body.project))
            .filter_map(|fact| fact_path(fact, &seeds))
            .collect();
        output.truncated |= paths.len() > 4;
        output.paths.extend(paths.into_iter().take(4));
    }
    output.paths.retain(|path| {
        path.references()
            .iter()
            .all(|reference| service.disclosable(reference))
    });
    output
}

/// Widen a short quote only when the exact larger window is readable and
/// disclosable. Context outside the selected parsed unit stays out of this hit.
pub(crate) fn context_reference(service: &PiQueryServices, reference: &EvidenceRef) -> EvidenceRef {
    let EvidenceLocator::Text {
        unit,
        start_char,
        end_char,
    } = &reference.locator
    else {
        return reference.clone();
    };
    if end_char.saturating_sub(*start_char) >= 850 {
        return reference.clone();
    }
    let scope = UseScope::LongTerm;
    let Ok(view) = service.sources.view(&reference.source, &scope) else {
        return reference.clone();
    };
    if view.revision != reference.source_revision {
        return reference.clone();
    }
    let Some(parsed) = view.units.iter().find(|parsed| &parsed.unit == unit) else {
        return reference.clone();
    };
    let Some((start_char, end_char)) =
        memoweave_retrieval::recall_rank::context_span(&parsed.text, *start_char, *end_char, 1120)
    else {
        return reference.clone();
    };
    let context = EvidenceRef {
        source: reference.source.clone(),
        source_revision: reference.source_revision.clone(),
        locator: EvidenceLocator::Text {
            unit: unit.clone(),
            start_char,
            end_char,
        },
    };
    if service.disclosable(&context) && service.sources.resolve(&context, &scope).is_ok() {
        context
    } else {
        reference.clone()
    }
}

pub(crate) fn adjacent_references(
    service: &PiQueryServices,
    reference: &EvidenceRef,
) -> Vec<EvidenceRef> {
    let EvidenceLocator::Text { unit, .. } = &reference.locator else {
        return vec![];
    };
    let position = match unit {
        DocumentUnit::TranscriptSegment { segment_zero_based } => *segment_zero_based,
        DocumentUnit::DocxParagraph {
            paragraph_zero_based,
        } => *paragraph_zero_based,
        _ => return vec![],
    };
    let Ok(view) = service.sources.view(&reference.source, &UseScope::LongTerm) else {
        return vec![];
    };
    if view.revision != reference.source_revision {
        return vec![];
    }
    view.units
        .iter()
        .filter(|parsed| match (&parsed.unit, unit) {
            (
                DocumentUnit::TranscriptSegment { segment_zero_based },
                DocumentUnit::TranscriptSegment { .. },
            ) => (1..=2).contains(&position.abs_diff(*segment_zero_based)),
            (
                DocumentUnit::DocxParagraph {
                    paragraph_zero_based,
                },
                DocumentUnit::DocxParagraph { .. },
            ) => position.abs_diff(*paragraph_zero_based) == 1,
            _ => false,
        })
        .filter_map(|parsed| {
            let end_char = parsed.text.chars().take(600).count() as u32;
            (end_char > 0).then(|| EvidenceRef {
                source: reference.source.clone(),
                source_revision: view.revision.clone(),
                locator: EvidenceLocator::Text {
                    unit: parsed.unit.clone(),
                    start_char: 0,
                    end_char,
                },
            })
        })
        .filter(|evidence| service.disclosable(evidence))
        .take(4)
        .collect()
}

fn largely_overlaps(left: &EvidenceRef, right: &EvidenceRef) -> bool {
    if left.source != right.source || left.source_revision != right.source_revision {
        return false;
    }
    let (
        EvidenceLocator::Text {
            unit: a,
            start_char: a_start,
            end_char: a_end,
        },
        EvidenceLocator::Text {
            unit: b,
            start_char: b_start,
            end_char: b_end,
        },
    ) = (&left.locator, &right.locator)
    else {
        return false;
    };
    a == b
        && memoweave_retrieval::recall_rank::largely_overlapping_spans(
            (*a_start, *a_end),
            (*b_start, *b_end),
        )
}

pub(crate) fn prefer_distinct_quotes(hits: &mut Vec<FulltextHit>) {
    let mut distinct: Vec<FulltextHit> = Vec::with_capacity(hits.len());
    let mut repeated = vec![];
    for hit in std::mem::take(hits) {
        if distinct
            .iter()
            .any(|prior| largely_overlaps(&prior.reference, &hit.reference))
        {
            repeated.push(hit);
        } else {
            distinct.push(hit);
        }
    }
    distinct.append(&mut repeated);
    *hits = distinct;
}

pub(crate) fn retained_paths(graph: &mut RecallGraph, evidence: &HashSet<EvidenceRef>) {
    let before = graph.paths.len();
    graph.paths.retain(|path| {
        path.references()
            .iter()
            .all(|reference| evidence.contains(reference))
    });
    graph.truncated |= graph.paths.len() < before;
}

pub(crate) const DELIVERED_QUOTES: usize = 12;
pub(crate) const EVIDENCE_SCAN_QUOTES: usize = 32;
const PATH_QUOTE_RESERVE: usize = 4;

/// Keep the leading search hits and make room for the missing quotes of one
/// path that already has a relevant quote in the answer window.
pub(crate) fn prioritize_path_quotes(hits: &mut [FulltextHit], graph: &RecallGraph) {
    if hits.len() <= DELIVERED_QUOTES {
        return;
    }
    let (direct, rest) = hits.split_at_mut(DELIVERED_QUOTES - PATH_QUOTE_RESERVE);
    let contains = |hits: &[FulltextHit], reference: &EvidenceRef| {
        hits.iter().any(|hit| &hit.reference == reference)
    };
    if let Some(path) = graph.paths.iter().find(|path| {
        let references = path.references();
        references.iter().any(|r| contains(direct, r))
            && references
                .iter()
                .all(|r| contains(direct, r) || contains(rest, r))
            && references
                .iter()
                .any(|r| contains(&rest[PATH_QUOTE_RESERVE..], r))
    }) {
        rest.sort_by_key(|hit| !path.references().contains(&hit.reference));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::{DeviceId, RevisionId, StreamId};

    #[test]
    fn work_path_calendar_gap_requires_comparable_dates_in_the_same_zone() {
        let occurrence = |value: &str, zone: &str| OccurrenceTime::Known {
            at: TimeMark {
                utc: value.parse().unwrap(),
                original_timezone: zone.into(),
                uncertainty_ms: 0,
            },
        };
        let previous = occurrence("2024-03-15T15:50:00Z", "Asia/Shanghai");
        let next = occurrence("2024-03-15T16:10:00Z", "Asia/Shanghai");
        assert_eq!(calendar_days_since_previous(&next, &previous), Some(1));
        assert_eq!(calendar_days_since_previous(&previous, &next), None);
        assert_eq!(
            calendar_days_since_previous(&next, &occurrence("2024-03-15T15:50:00Z", "UTC")),
            None
        );
    }

    #[test]
    fn answer_window_keeps_the_leading_hits_and_both_quotes_of_a_relevant_path() {
        let device_id = DeviceId::new();
        let stream_id = StreamId::new();
        let revision = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let mut hits: Vec<_> = (0..16)
            .map(|sequence| FulltextHit {
                document_key: sequence.to_string(),
                reference: EvidenceRef {
                    source: SourceRef {
                        device_id,
                        stream_id,
                        sequence,
                    },
                    source_revision: revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::Text,
                        start_char: 0,
                        end_char: 12,
                    },
                },
                exact_text: "source quote".into(),
                project: None,
                rank: 1.0 / (61 + sequence) as f64,
            })
            .collect();
        let anchor = hits[1].reference.clone();
        let peer = hits[15].reference.clone();
        let mut graph = RecallGraph {
            paths: vec![Path::SharedFact {
                revision: revision.clone(),
                head: revision,
                predicate: "quote".into(),
                state: "candidate",
                references: vec![anchor.clone(), peer.clone()],
            }],
            truncated: false,
        };
        prioritize_path_quotes(&mut hits, &graph);
        assert!(
            hits[..8]
                .iter()
                .enumerate()
                .all(|(i, hit)| hit.reference.source.sequence == i as u64)
        );
        assert!(
            hits[..DELIVERED_QUOTES]
                .iter()
                .any(|hit| hit.reference == peer)
        );
        retained_paths(&mut graph, &HashSet::from([anchor.clone(), peer]));
        assert_eq!(graph.paths.len(), 1);
        retained_paths(&mut graph, &HashSet::from([anchor]));
        assert!(graph.paths.is_empty() && graph.truncated);
    }
}
