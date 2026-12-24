//! Authorized work-event and fact adjacency for the desktop graph and recall.
use memoweave_domain::{EntityId, Epochs, SourceRef, TimeMark};
use memoweave_ingestion::EvidenceRef;
use memoweave_memory::{MemoryError, MemoryRepository, source_facts::SourceFacts};
use memoweave_memory_graph::Relation;
use memoweave_policy::UseScope;
use memoweave_understanding::{
    UnderstandingError,
    outcomes::{EventRelation, OutcomeStore, WorkEventRecord},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_INCOMING: u32 = 16;
const MAX_BRANCHES: usize = 8;
const MAX_EVENT_READS: usize = 64;

pub(crate) fn work_relation(relation: &EventRelation) -> Relation {
    match relation {
        EventRelation::Requirement => Relation::WorkRequirement,
        EventRelation::Action => Relation::WorkAction,
        EventRelation::Product => Relation::WorkProduct,
        EventRelation::Feedback => Relation::WorkFeedback,
        EventRelation::Change => Relation::WorkChange,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct WorkLink {
    pub from: EntityId,
    pub to: EntityId,
    pub relation: Relation,
}

pub(crate) struct WorkNeighborhood {
    pub records: BTreeMap<EntityId, WorkEventRecord>,
    pub links: BTreeSet<WorkLink>,
    pub truncated: bool,
}

impl WorkNeighborhood {
    pub(crate) fn paths(&self, start: EntityId) -> Vec<Vec<WorkLink>> {
        let mut output = vec![];
        let mut seen = BTreeSet::from([start]);
        let mut queue = VecDeque::from([(start, Vec::new())]);
        while let Some((node, path)) = queue.pop_front() {
            if path.len() == 2 {
                continue;
            }
            let mut neighbors: Vec<_> = self
                .links
                .iter()
                .filter_map(|link| {
                    let peer = if link.from == node {
                        link.to
                    } else if link.to == node {
                        link.from
                    } else {
                        return None;
                    };
                    self.records
                        .get(&peer)
                        .map(|record| (link, peer, record.known_at.utc))
                })
                .collect();
            neighbors
                .sort_by_key(|(link, peer, at)| (std::cmp::Reverse(*at), *peer, link.relation));
            for (link, peer, _) in neighbors {
                let mut path = path.clone();
                path.push(*link);
                if seen.insert(peer) {
                    queue.push_back((peer, path.clone()));
                    output.push(path);
                } else if node == start && path.len() == 1 {
                    output.push(path);
                }
            }
        }
        output
    }
}

pub(crate) struct WorkNeighborhoodQuery<'a> {
    pub start: EntityId,
    pub at: &'a TimeMark,
    pub epochs: &'a Epochs,
    pub hops: u8,
    pub readable: &'a dyn Fn(&WorkEventRecord) -> bool,
    pub live: &'a dyn Fn() -> bool,
}

pub(crate) fn work_neighborhood(
    outcomes: &OutcomeStore,
    query: WorkNeighborhoodQuery<'_>,
) -> Result<WorkNeighborhood, UnderstandingError> {
    let scope = UseScope::LongTerm;
    if !(1..=2).contains(&query.hops) || !(query.live)() {
        return Err(UnderstandingError::Unavailable);
    }
    let seed = outcomes.event(query.start, &scope, query.epochs)?;
    if seed.known_at.utc > query.at.utc || !(query.readable)(&seed) {
        return Err(UnderstandingError::Unavailable);
    }
    let mut result = WorkNeighborhood {
        records: BTreeMap::from([(seed.id, seed)]),
        links: BTreeSet::new(),
        truncated: false,
    };
    let mut denied = BTreeSet::new();
    let mut queue = VecDeque::from([(query.start, 0)]);
    let mut visits = 0;
    while let Some((id, depth)) = queue.pop_front() {
        if !(query.live)() {
            return Err(UnderstandingError::Unavailable);
        }
        if depth == query.hops {
            continue;
        }
        let (candidates, bounded) = outcomes.bounded_event_neighbor_ids(
            id,
            &scope,
            query.at,
            query.epochs,
            MAX_INCOMING,
        )?;
        result.truncated |= bounded;
        let mut neighbors = vec![];
        for other in candidates {
            if denied.contains(&other) || id == other {
                continue;
            }
            let record = if let Some(record) = result.records.get(&other) {
                record.clone()
            } else {
                if visits == MAX_EVENT_READS {
                    result.truncated = true;
                    break;
                }
                visits += 1;
                match outcomes.event(other, &scope, query.epochs) {
                    Ok(record)
                        if record.known_at.utc <= query.at.utc && (query.readable)(&record) =>
                    {
                        record
                    }
                    _ => {
                        denied.insert(other);
                        continue;
                    }
                }
            };
            let current = &result.records[&id];
            let links: Vec<_> = [(&record, current), (current, &record)]
                .into_iter()
                .flat_map(|(from, to)| {
                    from.command
                        .links
                        .iter()
                        .filter(move |link| link.previous == to.id)
                        .map(move |link| WorkLink {
                            from: from.id,
                            to: to.id,
                            relation: work_relation(&link.relation),
                        })
                })
                .collect();
            if !links.is_empty() {
                neighbors.push((record, links));
            }
        }
        neighbors.sort_by_key(|(record, _)| (std::cmp::Reverse(record.known_at.utc), record.id));
        result.truncated |= neighbors.len() > MAX_BRANCHES;
        for (record, links) in neighbors.into_iter().take(MAX_BRANCHES) {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                result.records.entry(record.id)
            {
                queue.push_back((record.id, depth + 1));
                entry.insert(record);
            }
            result.links.extend(links);
        }
    }
    if !(query.live)()
        || result.records.values().any(|record| {
            !outcomes
                .event(record.id, &scope, query.epochs)
                .is_ok_and(|fresh| fresh.current_token() == record.current_token())
        })
    {
        return Err(UnderstandingError::Unavailable);
    }
    Ok(result)
}

pub(crate) fn facts_for_sources(
    memory: &MemoryRepository,
    sources: &[SourceRef],
    at: &TimeMark,
    limit: u32,
    readable: impl Fn(&EvidenceRef) -> bool,
) -> Result<SourceFacts, MemoryError> {
    let mut page = memory.source_facts(sources, at, limit)?;
    page.items.retain(|fact| {
        !fact.claim.body.evidence.is_empty() && fact.claim.body.evidence.iter().all(&readable)
    });
    Ok(page)
}
