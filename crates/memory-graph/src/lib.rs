//! Ephemeral evidence graph. Business owners supply current, readable records.
pub mod hub_ranking;
pub mod weaving_topology;

use memoweave_domain::{EntityId, Epochs, RevisionRef, SourceRef, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{VecDeque, hash_map::RandomState};
use std::hash::{BuildHasher, Hasher};

#[inline]
pub(crate) fn random_seed() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u64(0x9e37_79b9_7f4a_7c15);
    h.finish()
}

#[inline]
pub(crate) fn hash_bytes(seed: u64, mut bytes: &[u8]) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut h = seed ^ (bytes.len() as u64).wrapping_mul(K);
    while bytes.len() >= 8 {
        let w = u64::from_ne_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        h = (h.rotate_left(5) ^ w).wrapping_mul(K);
        bytes = &bytes[8..];
    }
    if bytes.len() >= 4 {
        let w = u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        h = (h.rotate_left(5) ^ u64::from(w)).wrapping_mul(K);
        bytes = &bytes[4..];
    }
    if !bytes.is_empty() {
        let mut tail = 0u64;
        for &b in bytes {
            tail = (tail << 8) | u64::from(b);
        }
        h = (h.rotate_left(5) ^ tail).wrapping_mul(K);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^ (h >> 27)
}

#[inline]
fn hash_edge_key(seed: u64, u: usize, v: usize, rel: Relation, evidence_key: &str) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut h = seed ^ (u as u64).wrapping_mul(K);
    h = (h.rotate_left(5) ^ (v as u64)).wrapping_mul(K);
    h = (h.rotate_left(5) ^ (rel as u64)).wrapping_mul(K);
    hash_bytes(h, evidence_key.as_bytes())
}

/// Compact flat open-addressing table indexing `&[GraphNode]` by `id` (`0` = empty, `idx + 1` = occupied).
struct NodeIdIndex {
    seed: u64,
    table: Vec<u32>,
    mask: usize,
}

impl NodeIdIndex {
    fn with_capacity(n: usize) -> Self {
        let cap = (n.saturating_mul(2)).next_power_of_two().max(16);
        Self {
            seed: random_seed(),
            table: vec![0u32; cap],
            mask: cap - 1,
        }
    }

    #[inline]
    fn insert(&mut self, nodes: &[GraphNode], idx: usize) -> bool {
        let key = nodes[idx].id.as_str();
        let mut slot = (hash_bytes(self.seed, key.as_bytes()) as usize) & self.mask;
        loop {
            let cur = self.table[slot];
            if cur == 0 {
                self.table[slot] = (idx + 1) as u32;
                return true;
            }
            if nodes[(cur - 1) as usize].id == key {
                return false;
            }
            slot = (slot + 1) & self.mask;
        }
    }

    #[inline]
    fn get(&self, nodes: &[GraphNode], key: &str) -> Option<usize> {
        let mut slot = (hash_bytes(self.seed, key.as_bytes()) as usize) & self.mask;
        loop {
            let cur = self.table[slot];
            if cur == 0 {
                return None;
            }
            let idx = (cur - 1) as usize;
            if nodes[idx].id == key {
                return Some(idx);
            }
            slot = (slot + 1) & self.mask;
        }
    }
}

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

#[inline]
fn relation_endpoints_match(relation: Relation, from: NodeKind, to: NodeKind) -> bool {
    match relation {
        Relation::Speaker => {
            from == NodeKind::Person
                && matches!(to, NodeKind::Event | NodeKind::Observation | NodeKind::Transcript)
        }
        Relation::MentionedIn => {
            from == NodeKind::Person
                && matches!(
                    to,
                    NodeKind::Event
                        | NodeKind::Observation
                        | NodeKind::Document
                        | NodeKind::Audio
                        | NodeKind::Transcript
                        | NodeKind::Image
                        | NodeKind::Source
                )
        }
        Relation::AssignedBy | Relation::AssignedTo => {
            from == NodeKind::Person && matches!(to, NodeKind::Event | NodeKind::Task)
        }
        Relation::CoParticipant => from == NodeKind::Person && to == NodeKind::Person,
        rel if rel.is_work_link() => from == NodeKind::Event && to == NodeKind::Event,
        _ => true,
    }
}

fn validate_and_index(
    nodes: &[GraphNode],
    edges: &[EvidenceEdge],
    need_edge_index: bool,
) -> Result<(NodeIdIndex, Vec<(usize, usize)>), GraphError> {
    if nodes.len() > MAX_INPUT || edges.len() > MAX_INPUT * 3 {
        return Err(GraphError::Invalid);
    }
    let mut id_map = NodeIdIndex::with_capacity(nodes.len());
    for (idx, n) in nodes.iter().enumerate() {
        if n.id.is_empty()
            || n.id.len() > 256
            || n.label.is_empty()
            || (n.label.len() > 256 && n.label.chars().count() > 256)
            || n.availability.len() > 64
            || n.time_label.as_ref().is_some_and(|v| v.len() > 256)
            || !id_map.insert(nodes, idx)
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

    let edge_cap = (edges.len().saturating_mul(2)).next_power_of_two().max(16);
    let edge_mask = edge_cap - 1;
    let edge_seed = id_map.seed ^ 0xa076_1d64_78bd_642f;
    let mut edge_table = vec![0u32; edge_cap];
    let mut resolved = Vec::with_capacity(edges.len());

    // 2-slot recent-endpoint cache avoids redundant hashes on star hubs & chains.
    let mut cache: [(&str, usize); 2] = [("", 0), ("", 0)];
    let mut cache_len = 0usize;

    for (e_idx, e) in edges.iter().enumerate() {
        let from_s = e.from.as_str();
        let u = if cache_len > 0 && cache[0].0 == from_s {
            cache[0].1
        } else if cache_len > 1 && cache[1].0 == from_s {
            cache[1].1
        } else {
            let Some(found) = id_map.get(nodes, from_s) else {
                return Err(GraphError::Invalid);
            };
            cache[1] = cache[0];
            cache[0] = (from_s, found);
            cache_len = (cache_len + 1).min(2);
            found
        };

        let to_s = e.to.as_str();
        let v = if cache[0].0 == to_s {
            cache[0].1
        } else if cache_len > 1 && cache[1].0 == to_s {
            cache[1].1
        } else {
            let Some(found) = id_map.get(nodes, to_s) else {
                return Err(GraphError::Invalid);
            };
            cache[1] = cache[0];
            cache[0] = (to_s, found);
            cache_len = (cache_len + 1).min(2);
            found
        };

        if u == v
            || !relation_endpoints_match(e.relation, nodes[u].kind, nodes[v].kind)
            || e.evidence_key.is_empty()
            || e.evidence_key.len() > 512
            || e.status.len() > 64
        {
            return Err(GraphError::Invalid);
        }

        let mut slot = (hash_edge_key(edge_seed, u, v, e.relation, &e.evidence_key) as usize) & edge_mask;
        loop {
            let cur = edge_table[slot];
            if cur == 0 {
                edge_table[slot] = (e_idx + 1) as u32;
                break;
            }
            let prev = (cur - 1) as usize;
            if resolved[prev] == (u, v)
                && edges[prev].relation == e.relation
                && edges[prev].evidence_key == e.evidence_key
            {
                return Err(GraphError::Invalid);
            }
            slot = (slot + 1) & edge_mask;
        }
        resolved.push((u, v));
    }
    if !need_edge_index {
        resolved.clear();
    }
    Ok((id_map, resolved))
}

fn validate_records(nodes: &[GraphNode], edges: &[EvidenceEdge]) -> Result<(), GraphError> {
    validate_and_index(nodes, edges, false).map(|_| ())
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
    let (id_map, resolved_edges) = validate_and_index(&nodes, &edges, true)?;
    if !(1..=MAX_NODES).contains(&limit) || !(1..=2).contains(&hops) {
        return Err(GraphError::Invalid);
    }

    let n_all = nodes.len();
    let is_readable: Vec<bool> = nodes.iter().map(&readable).collect();

    let mut order: Vec<usize> = Vec::with_capacity(limit.min(n_all) + 1);
    let mut truncated_nodes = false;
    if let Some(c) = center {
        let Some(center_idx) = id_map.get(&nodes, c) else {
            return Err(GraphError::Unavailable);
        };
        if !is_readable[center_idx] {
            return Err(GraphError::Unavailable);
        }

        // Build flat CSR adjacency over readable edges ONLY (2 Vec allocations total, zero per-node Vecs).
        let mut degree = vec![0usize; n_all];
        let mut total_half_edges = 0usize;
        for &(u, v) in &resolved_edges {
            if is_readable[u] && is_readable[v] {
                degree[u] += 1;
                degree[v] += 1;
                total_half_edges += 2;
            }
        }
        let mut offsets = vec![0usize; n_all + 1];
        for i in 0..n_all {
            offsets[i + 1] = offsets[i] + degree[i];
        }
        let mut adj = vec![0usize; total_half_edges];
        let mut cursor = offsets[..n_all].to_vec();
        for &(u, v) in &resolved_edges {
            if is_readable[u] && is_readable[v] {
                adj[cursor[u]] = v;
                cursor[u] += 1;
                adj[cursor[v]] = u;
                cursor[v] += 1;
            }
        }

        let mut seen = vec![false; n_all];
        let mut dedup_stamp = vec![0u32; n_all];
        let mut step = 0u32;
        seen[center_idx] = true;
        let mut queue: VecDeque<(usize, u8)> = VecDeque::with_capacity(limit.min(n_all) + 1);
        queue.push_back((center_idx, 0u8));
        let mut next_buf: Vec<usize> = Vec::new();
        while let Some((u, depth)) = queue.pop_front() {
            if order.len() == limit {
                truncated_nodes = true;
                break;
            }
            order.push(u);
            if depth == hops {
                continue;
            }
            let queued_total = order.len() + queue.len();
            let rem = (limit + 1).saturating_sub(queued_total);
            if rem == 0 {
                continue;
            }
            let start = offsets[u];
            let end = offsets[u + 1];
            if start == end {
                continue;
            }
            step = step.wrapping_add(1);
            next_buf.clear();
            for &v in &adj[start..end] {
                if !seen[v] && dedup_stamp[v] != step {
                    dedup_stamp[v] = step;
                    next_buf.push(v);
                }
            }
            if next_buf.is_empty() {
                continue;
            }
            if next_buf.len() > rem {
                next_buf.select_nth_unstable_by(rem - 1, |&a, &b| nodes[a].id.cmp(&nodes[b].id));
                next_buf.truncate(rem);
            }
            next_buf.sort_unstable_by(|&a, &b| nodes[a].id.cmp(&nodes[b].id));
            for &v in &next_buf {
                seen[v] = true;
                queue.push_back((v, depth + 1));
            }
        }
        if !queue.is_empty() && order.len() == limit {
            truncated_nodes = true;
        }
    } else {
        let mut all_idx: Vec<usize> = (0..n_all).filter(|&i| is_readable[i]).collect();
        if all_idx.len() > limit {
            truncated_nodes = true;
            all_idx.select_nth_unstable_by(limit - 1, |&a, &b| nodes[a].id.cmp(&nodes[b].id));
            all_idx.truncate(limit);
        }
        all_idx.sort_unstable_by(|&a, &b| nodes[a].id.cmp(&nodes[b].id));
        order = all_idx;
    }

    let mut selected_mask = vec![false; n_all];
    for &idx in &order {
        selected_mask[idx] = true;
    }

    let mut sel_edge_indices: Vec<usize> = Vec::new();
    for (e_idx, &(u, v)) in resolved_edges.iter().enumerate() {
        if selected_mask[u] && selected_mask[v] {
            sel_edge_indices.push(e_idx);
        }
    }
    sel_edge_indices.sort_unstable_by(|&a, &b| {
        let ea = &edges[a];
        let eb = &edges[b];
        (&ea.from, &ea.to, &ea.evidence_key, ea.relation)
            .cmp(&(&eb.from, &eb.to, &eb.evidence_key, eb.relation))
    });
    let truncated = truncated_nodes || sel_edge_indices.len() > MAX_EDGES;
    sel_edge_indices.truncate(MAX_EDGES);

    let out_nodes: Vec<GraphNode> = order.iter().map(|&idx| nodes[idx].clone()).collect();
    let out_edges: Vec<EvidenceEdge> = sel_edge_indices
        .iter()
        .map(|&e_idx| edges[e_idx].clone())
        .collect();

    drop(id_map);
    if current().as_ref() != Some(&epochs) {
        return Err(GraphError::Unavailable);
    }
    let result = GraphSlice {
        epochs,
        center: center.map(str::to_owned),
        nodes: out_nodes,
        edges: out_edges,
        truncated,
        next: None,
        gaps: if truncated { vec![GraphGap::QueryBudget] } else { vec![] },
        anchors: vec![],
    };
    result.validate()?;
    Ok(result)
}
