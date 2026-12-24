//! Ephemeral evidence graph. Business owners supply current, readable records.
use memoweave_domain::{EntityId, Epochs, RevisionRef, SourceRef, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const MAX_NODES: usize = 300;
pub const MAX_EDGES: usize = 600;
const MAX_INPUT: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Event,
    Observation,
    Person,
    Project,
    Fact,
    Task,
    Document,
    Audio,
    Transcript,
    Image,
    Source,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GraphNode {
    pub id: String,
    pub kind: NodeKind,
    pub label: String,
    pub entity: Option<EntityId>,
    pub source: Option<SourceRef>,
    pub revision: Option<RevisionRef>,
    pub time_label: Option<String>,
    pub availability: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Evidence,
    ObservedIn,
    Participant,
    Subject,
    Project,
    Task,
    VersionCandidate,
    ConfirmedFact,
    CandidateFact,
    HistoricalFact,
    Speaker,
    MentionedIn,
    AssignedBy,
    AssignedTo,
    CoParticipant,
    RelatedWork,
    WorkRequirement,
    WorkAction,
    WorkProduct,
    WorkFeedback,
    WorkChange,
}

impl Relation {
    pub fn is_work_link(self) -> bool {
        matches!(
            self,
            Self::RelatedWork | Self::WorkRequirement | Self::WorkAction | Self::WorkProduct
                | Self::WorkFeedback | Self::WorkChange
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EvidenceEdge {
    pub from: String,
    pub to: String,
    pub relation: Relation,
    /// Owner-supplied proof key; similarity alone is not a business relation.
    pub evidence_key: String,
    pub status: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GraphGap {
    OwnerPage,
    QueryBudget,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GraphSlice {
    pub epochs: Epochs,
    pub center: Option<String>,
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<EvidenceEdge>,
    pub truncated: bool,
    pub next: Option<EntityId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gaps: Vec<GraphGap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum GraphError {
    #[error("invalid_graph")]
    Invalid,
    #[error("graph_unavailable")]
    Unavailable,
}

impl GraphSlice {
    pub fn validate(&self) -> Result<(), GraphError> {
        self.epochs.validate().map_err(|_| GraphError::Invalid)?;
        if self.nodes.len() > MAX_NODES || self.edges.len() > MAX_EDGES {
            return Err(GraphError::Invalid);
        }
        validate_records(&self.nodes, &self.edges)?;
        if self.gaps.len() > 2 || self.anchors.len() > self.nodes.len()
            || self.anchors.iter().any(|id| !self.nodes.iter().any(|node| node.id == *id))
        {
            return Err(GraphError::Invalid);
        }
        if self
            .center
            .as_ref()
            .is_some_and(|c| !self.nodes.iter().any(|n| &n.id == c))
        {
            return Err(GraphError::Invalid);
        }
        Ok(())
    }
}

fn validate_records(nodes: &[GraphNode], edges: &[EvidenceEdge]) -> Result<(), GraphError> {
    if nodes.len() > MAX_INPUT || edges.len() > MAX_INPUT * 3 {
        return Err(GraphError::Invalid);
    }
    let mut ids = BTreeMap::new();
    for n in nodes {
        if n.id.is_empty()
            || n.id.len() > 256
            || n.label.is_empty()
            || n.label.chars().count() > 256
            || n.availability.len() > 64
            || n.time_label.as_ref().is_some_and(|v| v.len() > 256)
            || ids.insert(&n.id, n.kind).is_some()
        {
            return Err(GraphError::Invalid);
        }
        if let Some(s) = &n.source {
            s.validate().map_err(|_| GraphError::Invalid)?;
        }
        if n.revision
            .as_ref()
            .is_some_and(|r| r.number == 0 || r.number > 9_007_199_254_740_991)
        {
            return Err(GraphError::Invalid);
        }
    }
    let mut unique = BTreeSet::new();
    for e in edges {
        let (Some(&from), Some(&to)) = (ids.get(&e.from), ids.get(&e.to)) else {
            return Err(GraphError::Invalid);
        };
        let endpoints_match = match e.relation {
            Relation::Speaker => from == NodeKind::Person
                && matches!(to, NodeKind::Event | NodeKind::Observation | NodeKind::Transcript),
            Relation::MentionedIn => from == NodeKind::Person && matches!(
                to, NodeKind::Event | NodeKind::Observation | NodeKind::Document | NodeKind::Audio
                    | NodeKind::Transcript | NodeKind::Image | NodeKind::Source
            ),
            Relation::AssignedBy | Relation::AssignedTo => from == NodeKind::Person
                && matches!(to, NodeKind::Event | NodeKind::Task),
            Relation::CoParticipant => from == NodeKind::Person && to == NodeKind::Person,
            relation if relation.is_work_link() => from == NodeKind::Event && to == NodeKind::Event,
            _ => true,
        };
        if e.from == e.to
            || !endpoints_match
            || e.evidence_key.is_empty()
            || e.evidence_key.len() > 512
            || e.status.len() > 64
            || !unique.insert((&e.from, &e.to, e.relation, &e.evidence_key))
        {
            return Err(GraphError::Invalid);
        }
    }
    Ok(())
}

/// Filter before traversal: inaccessible nodes cannot bridge two readable nodes.
/// The caller's epoch closure rechecks actual policy/deletion after projection.
pub fn project(
    epochs: Epochs,
    nodes: Vec<GraphNode>,
    edges: Vec<EvidenceEdge>,
    center: Option<&str>,
    limit: usize,
    readable: impl Fn(&GraphNode) -> bool,
    current: impl Fn() -> Option<Epochs>,
) -> Result<GraphSlice, GraphError> {
    project_neighborhood(epochs, nodes, edges, center, limit, 2, readable, current)
}

/// One or two actual relation hops. This changes traversal, not authorization;
/// denied nodes are still removed before they can connect readable records.
#[allow(clippy::too_many_arguments)]
pub fn project_neighborhood(
    epochs: Epochs,
    nodes: Vec<GraphNode>,
    edges: Vec<EvidenceEdge>,
    center: Option<&str>,
    limit: usize,
    hops: u8,
    readable: impl Fn(&GraphNode) -> bool,
    current: impl Fn() -> Option<Epochs>,
) -> Result<GraphSlice, GraphError> {
    if current().as_ref() != Some(&epochs) {
        return Err(GraphError::Unavailable);
    }
    validate_records(&nodes, &edges)?;
    if !(1..=MAX_NODES).contains(&limit) || !(1..=2).contains(&hops) {
        return Err(GraphError::Invalid);
    }
    let map: BTreeMap<_, _> = nodes
        .into_iter()
        .filter(|n| readable(n))
        .map(|n| (n.id.clone(), n))
        .collect();
    let edges: Vec<_> = edges
        .into_iter()
        .filter(|e| map.contains_key(&e.from) && map.contains_key(&e.to))
        .collect();
    let mut adjacency: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in &edges {
        adjacency
            .entry(e.from.clone())
            .or_default()
            .push(e.to.clone());
        adjacency
            .entry(e.to.clone())
            .or_default()
            .push(e.from.clone());
    }
    let mut order = Vec::new();
    if let Some(c) = center {
        if !map.contains_key(c) {
            return Err(GraphError::Unavailable);
        }
        let mut seen = BTreeSet::from([c.to_owned()]);
        let mut queue = VecDeque::from([(c.to_owned(), 0u8)]);
        while let Some((id, depth)) = queue.pop_front() {
            order.push(id.clone());
            if depth == hops {
                continue;
            }
            let mut next = adjacency.get(&id).cloned().unwrap_or_default();
            next.sort_unstable();
            for neighbor in next {
                if seen.insert(neighbor.clone()) {
                    queue.push_back((neighbor, depth + 1));
                }
            }
        }
    } else {
        order.extend(map.keys().cloned());
    }
    let truncated = order.len() > limit;
    let selected: BTreeSet<String> = order.iter().take(limit).cloned().collect();
    let nodes = order
        .into_iter()
        .take(limit)
        .map(|id| map[&id].clone())
        .collect();
    let mut edges: Vec<_> = edges
        .into_iter()
        .filter(|e| selected.contains(e.from.as_str()) && selected.contains(e.to.as_str()))
        .collect();
    edges.sort_by(|a, b| {
        (&a.from, &a.to, &a.evidence_key, a.relation).cmp(&(&b.from, &b.to, &b.evidence_key, b.relation))
    });
    let truncated = truncated || edges.len() > MAX_EDGES;
    edges.truncate(MAX_EDGES);
    if current().as_ref() != Some(&epochs) {
        return Err(GraphError::Unavailable);
    }
    let result = GraphSlice {
        epochs,
        center: center.map(str::to_owned),
        nodes,
        edges,
        truncated,
        next: None,
        gaps: if truncated { vec![GraphGap::QueryBudget] } else { vec![] },
        anchors: vec![],
    };
    result.validate()?;
    Ok(result)
}
