//! Next-Gen Core Hub Ranking, Typed Edge Salience, Community Cohesion & Graph Evolution Analytics.
//!
//! Solves naive degree-only Core Hub failure modes (ADR-004 `<= 14` hubs):
//! 1. **Mega-Hub Hairball Starvation**: prevents one noisy folder/archive with dozens of raw
//!    `observed_in`/`evidence` attachments from drowning out other active project communities.
//! 2. **Flat Unweighted Edges**: weights high-salience structural & evolution edges (`supersedes`,
//!    `contradicts`, `owner`, `depends_on`, `decision`, `belongs_to`) far above low-signal noise.
//! 3. **Temporal Blindness (ADR-003)**: balances graph centrality with exponential recency decay
//!    and historical-archive dampening so active work leads the default Core Hub canvas.
//! 4. **Graph Evolution Awareness**: down-ranks superseded decisions (`supersedes` target) and
//!    surfaces unresolved contradiction endpoints (`contradicts`) & cross-community bridge hubs.

use crate::{GraphSlice, NodeKind, Relation};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const DEFAULT_MAX_CORE_HUBS: usize = 14;
pub const DEFAULT_SMALL_GRAPH_THRESHOLD: usize = 12;
const MIN_VALID_WORK_MS: i64 = 946_684_800_000; // 2000-01-01T00:00:00Z

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct HubNodeInput {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub evidence_count: u32,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default)]
    pub is_historical: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional workstream membership ID (from `kbg_workstreams`) for workstream-aware Core Hub diversity.
    #[serde(default)]
    pub workstream_id: Option<String>,
    /// Marks a primary workstream hub or user-pinned workstream anchor.
    #[serde(default)]
    pub is_workstream_anchor: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HubEdgeInput {
    pub from: String,
    pub to: String,
    pub relation: String,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default = "default_edge_evidence")]
    pub evidence_count: u32,
    /// Bi-temporal validity start timestamp (epoch ms).
    #[serde(default)]
    pub valid_from_ms: Option<i64>,
    /// Bi-temporal validity end timestamp (epoch ms); edges past `valid_until_ms` decay cleanly.
    #[serde(default)]
    pub valid_until_ms: Option<i64>,
    /// Semantic edge confidence (`0.0..=1.0`, defaults to `1.0` when omitted).
    #[serde(default)]
    pub confidence: Option<f64>,
    /// Non-empty when this edge has been superseded by a newer edge (`KBG/12` bi-temporal lineage).
    #[serde(default)]
    pub superseded_by_edge_id: Option<String>,
}

impl Default for HubEdgeInput {
    fn default() -> Self {
        Self {
            from: String::new(),
            to: String::new(),
            relation: String::new(),
            updated_ms: 0,
            evidence_count: default_edge_evidence(),
            valid_from_ms: None,
            valid_until_ms: None,
            confidence: None,
            superseded_by_edge_id: None,
        }
    }
}

fn default_edge_evidence() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HubRankingConfig {
    /// Maximum Core Hubs returned (ADR-004 default: `14`).
    pub max_hubs: usize,
    /// Small graphs (`<= threshold` active nodes) keep all active nodes so fresh graphs hide nothing.
    pub small_graph_threshold: usize,
    /// Personalized PageRank damping factor (`alpha`, default `0.85`).
    pub damping: f64,
    /// Number of PPR power iterations (default `20`).
    pub ppr_iterations: usize,
    /// Exponential recency half-life in days (default `45.0`).
    pub recency_half_life_days: f64,
    /// Multiplier applied to historical-archive nodes (default `0.38`).
    pub historical_decay: f64,
    /// Maximum share of `max_hubs` one community may occupy while another multi-node community has 0 hubs.
    pub max_per_community_share: f64,
    /// Reference timestamp in epoch milliseconds (`0` disables age decay).
    pub ref_now_ms: i64,
}

impl Default for HubRankingConfig {
    fn default() -> Self {
        Self {
            max_hubs: DEFAULT_MAX_CORE_HUBS,
            small_graph_threshold: DEFAULT_SMALL_GRAPH_THRESHOLD,
            damping: 0.85,
            ppr_iterations: 20,
            recency_half_life_days: 45.0,
            historical_decay: 0.38,
            max_per_community_share: 0.40,
            ref_now_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RankedHub {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub score: f64,
    pub ppr_centrality: f64,
    pub weighted_degree: f64,
    pub raw_degree: usize,
    pub edge_salience_mean: f64,
    pub recency_factor: f64,
    pub community_id: usize,
    pub is_bridge: bool,
    pub superseded: bool,
    pub has_contradiction: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommunitySummary {
    pub community_id: usize,
    pub member_ids: Vec<String>,
    pub size: usize,
    pub internal_weight: f64,
    pub external_weight: f64,
    pub cohesion: f64,
    pub anchor_hub_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GraphIntelligenceReport {
    pub core_hubs: Vec<RankedHub>,
    pub communities: Vec<CommunitySummary>,
    /// Fraction of non-trivial (`size >= 2`) active communities represented in `core_hubs`.
    pub community_coverage: f64,
    /// Normalized Shannon entropy (`0.0..=1.0`) across entity kinds represented in `core_hubs`.
    pub kind_entropy: f64,
    /// Mean cohesion (`2*W_in / (2*W_in + W_ext)`) across non-trivial communities.
    pub mean_community_cohesion: f64,
    /// Newman-Girvan weighted modularity `Q` (`-0.5..=1.0`).
    pub modularity_q: f64,
    pub superseded_node_ids: Vec<String>,
    pub contradiction_pairs: Vec<(String, String)>,
}

/// Semantic salience weight for a KG relation type.
/// High-signal causal, dependency, governance & evolution edges (`blocks`, `causes`, `supersedes`,
/// `contradicts`, `depends_on`, `governs`, `mitigates`, `escalates_to`, `feeds_into`, `follows_up`)
/// strongly outweigh flat directory-tree & shallow attachment edges (`part_of`, `observed_in`,
/// `evidence`, `mentioned_in`).
pub fn edge_salience_weight(relation: &str) -> f64 {
    match relation.trim().to_ascii_lowercase().as_str() {
        "blocks" | "blocked_by" => 1.60,
        "causes" | "caused_by" | "mitigates" => 1.52,
        "supersedes" | "replaces" | "updates" => 1.50,
        "contradicts" | "conflicts_with" | "conflict" => 1.48,
        "depends_on" | "dependency" | "governs" | "escalates_to" => 1.45,
        "feeds_into" | "follows_up" => 1.38,
        "owned_by" | "owner" | "decision" | "decides" | "part_of_workstream" => 1.30,
        "project" | "belongs_to" | "assigned_to" | "assigned_by" | "participates_in"
        | "participant" => 1.05,
        "work_change" | "work_action" | "work_requirement" | "work_product" | "work_feedback" => {
            1.00
        }
        "co_participant" | "related_work" | "related_to" | "relates_to" | "subject" | "task"
        | "confirmed_fact" | "meeting_of" => 0.78,
        "part_of" => 0.45,
        "evidence" | "observed_in" | "mentioned_in" | "reference_for" | "archived_under"
        | "candidate_fact" | "historical_fact" | "version_candidate" => 0.42,
        _ => 0.65,
    }
}

/// Returns `true` when an edge is explicitly superseded or past its bi-temporal `valid_until_ms`.
pub fn is_edge_expired_or_superseded(edge: &HubEdgeInput, ref_now_ms: i64) -> bool {
    if edge
        .superseded_by_edge_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return true;
    }
    ref_now_ms >= MIN_VALID_WORK_MS
        && edge
            .valid_until_ms
            .is_some_and(|until| until >= MIN_VALID_WORK_MS && until < ref_now_ms)
}

/// Bi-temporal salience multiplier (`0.20` for expired/superseded edges, `0.75` for future-dated
/// edges not yet in effect, `1.0` for currently valid edges).
pub fn edge_bitemporal_multiplier(edge: &HubEdgeInput, ref_now_ms: i64) -> f64 {
    if is_edge_expired_or_superseded(edge, ref_now_ms) {
        return 0.20;
    }
    if ref_now_ms >= MIN_VALID_WORK_MS
        && edge.valid_from_ms.is_some_and(|from| from > ref_now_ms)
    {
        return 0.75;
    }
    1.0
}

fn is_supersedes_relation(rel_lc: &str) -> bool {
    matches!(rel_lc, "supersedes" | "replaces")
}

fn is_contradiction_relation(rel_lc: &str) -> bool {
    matches!(rel_lc, "contradicts" | "conflicts_with" | "conflict")
}

fn node_kind_prior(kind: &str) -> f64 {
    match kind.trim().to_ascii_lowercase().as_str() {
        "workstream" => 1.50,
        "project" => 1.45,
        "decision" => 1.22,
        "person" => 1.15,
        "topic" => 0.96,
        "task" => 0.85,
        "event" => 0.72,
        "fact" => 0.62,
        "document" | "note" | "audio" | "transcript" | "image" | "source" | "observation" => 0.45,
        _ => 0.60,
    }
}

fn node_recency_factor(node: &HubNodeInput, cfg: &HubRankingConfig) -> f64 {
    let tagged_hist = node.is_historical
        || node
            .tags
            .iter()
            .any(|t| t.contains("历史阶段") || t.eq_ignore_ascii_case("historical"));
    let base = if cfg.ref_now_ms >= MIN_VALID_WORK_MS && node.updated_ms >= MIN_VALID_WORK_MS {
        let age_days = (cfg.ref_now_ms.saturating_sub(node.updated_ms) as f64) / 86_400_000.0;
        let hl = cfg.recency_half_life_days.max(7.0);
        let decay = (-age_days.max(0.0) * std::f64::consts::LN_2 / hl).exp();
        0.35 + 0.65 * decay
    } else {
        0.72
    };
    if tagged_hist {
        (base * cfg.historical_decay).max(0.15)
    } else {
        base
    }
}

fn edge_effective_salience(edge: &HubEdgeInput, cfg: &HubRankingConfig) -> f64 {
    let base = edge_salience_weight(&edge.relation);
    let ev_mult = 1.0 + 0.14 * (1.0 + f64::from(edge.evidence_count.min(32))).ln();
    let rec_mult = if cfg.ref_now_ms >= MIN_VALID_WORK_MS && edge.updated_ms >= MIN_VALID_WORK_MS {
        let age_days = (cfg.ref_now_ms.saturating_sub(edge.updated_ms) as f64) / 86_400_000.0;
        0.76 + 0.24 * (-age_days.max(0.0) / 90.0).exp()
    } else {
        1.0
    };
    let bitemp_mult = edge_bitemporal_multiplier(edge, cfg.ref_now_ms);
    let conf_mult = edge.confidence.map(|c| c.clamp(0.15, 1.0)).unwrap_or(1.0);
    base * ev_mult * rec_mult * bitemp_mult * conf_mult
}

/// Computes weighted Personalized PageRank centrality, deterministic weighted Label Propagation
/// communities + cohesion/modularity `Q`, graph evolution annotations (`supersedes`/`contradicts`),
/// and recency-balanced community-diverse Core Hubs (`<= cfg.max_hubs`, default `14`).
pub fn rank_core_hubs(
    nodes: &[HubNodeInput],
    edges: &[HubEdgeInput],
    cfg: &HubRankingConfig,
) -> GraphIntelligenceReport {
    if nodes.is_empty() || cfg.max_hubs == 0 {
        return GraphIntelligenceReport {
            core_hubs: Vec::new(),
            communities: Vec::new(),
            community_coverage: 0.0,
            kind_entropy: 0.0,
            mean_community_cohesion: 0.0,
            modularity_q: 0.0,
            superseded_node_ids: Vec::new(),
            contradiction_pairs: Vec::new(),
        };
    }

    // Prefer active nodes unless ALL input nodes are archived (archive-only view).
    let has_active = nodes.iter().any(|n| !n.archived);
    let active_nodes: Vec<&HubNodeInput> = if has_active {
        nodes.iter().filter(|n| !n.archived).collect()
    } else {
        nodes.iter().collect()
    };
    let n = active_nodes.len();
    let mut id_to_idx: HashMap<&str, usize> = HashMap::with_capacity(n);
    for (idx, node) in active_nodes.iter().enumerate() {
        id_to_idx.insert(node.id.as_str(), idx);
    }

    // 1. Collect evolution metadata (`supersedes` targets & `contradicts` pairs) + weighted undirected adjacency.
    let mut superseded = vec![false; n];
    let mut has_contradiction = vec![false; n];
    let mut contradiction_pairs: Vec<(String, String)> = Vec::new();
    let mut pair_weights: BTreeMap<(usize, usize), (f64, f64, usize)> = BTreeMap::new(); // (total_w, salience_sum, count)

    for e in edges {
        let (Some(&u), Some(&v)) = (id_to_idx.get(e.from.as_str()), id_to_idx.get(e.to.as_str()))
        else {
            continue;
        };
        if u == v {
            continue;
        }
        let rel_lc = e.relation.trim().to_ascii_lowercase();
        let edge_expired = is_edge_expired_or_superseded(e, cfg.ref_now_ms);
        if !edge_expired && is_supersedes_relation(&rel_lc) {
            superseded[v] = true;
        }
        if !edge_expired && is_contradiction_relation(&rel_lc) {
            has_contradiction[u] = true;
            has_contradiction[v] = true;
            let pair = if active_nodes[u].id < active_nodes[v].id {
                (active_nodes[u].id.clone(), active_nodes[v].id.clone())
            } else {
                (active_nodes[v].id.clone(), active_nodes[u].id.clone())
            };
            if !contradiction_pairs.contains(&pair) {
                contradiction_pairs.push(pair);
            }
        }
        let w = edge_effective_salience(e, cfg);
        let bitemp_mult = edge_bitemporal_multiplier(e, cfg.ref_now_ms);
        let conf_mult = e.confidence.map(|c| c.clamp(0.15, 1.0)).unwrap_or(1.0);
        let raw_sal = edge_salience_weight(&e.relation) * bitemp_mult * conf_mult;
        let key = if u < v { (u, v) } else { (v, u) };
        pair_weights
            .entry(key)
            .and_modify(|(tw, ss, cnt)| {
                // Multi-relation edges between two nodes add diminishing returns rather than exploding.
                *tw = tw.max(w) + 0.25 * tw.min(w);
                *ss += raw_sal;
                *cnt += 1;
            })
            .or_insert((w, raw_sal, 1));
    }
    contradiction_pairs.sort();

    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    let mut weighted_deg = vec![0.0f64; n];
    let mut raw_deg = vec![0usize; n];
    let mut salience_sum = vec![0.0f64; n];
    let mut total_edge_weight = 0.0f64;

    for (&(u, v), &(w, sal, cnt)) in &pair_weights {
        adj[u].push((v, w));
        adj[v].push((u, w));
        weighted_deg[u] += w;
        weighted_deg[v] += w;
        raw_deg[u] += cnt;
        raw_deg[v] += cnt;
        salience_sum[u] += sal;
        salience_sum[v] += sal;
        total_edge_weight += w;
    }

    // 2. Personalized prior vector p(v) combining kind authority, recency, evidence, and evolution status.
    let mut recency = vec![0.0f64; n];
    let mut prior = vec![0.0f64; n];
    let mut prior_sum = 0.0f64;
    for i in 0..n {
        let node = active_nodes[i];
        let rec = node_recency_factor(node, cfg);
        recency[i] = rec;
        let kind_w = node_kind_prior(&node.kind);
        let verified_w = if node.verified { 1.12 } else { 0.96 };
        let workspace_w = if node.tags.iter().any(|t| t == "工作区" || t.eq_ignore_ascii_case("workspace")) {
            0.35
        } else {
            1.0
        };
        let archived_w = if node.archived { 0.12 } else { 1.0 };
        let superseded_w = if superseded[i] { 0.28 } else { 1.0 };
        let conflict_w = if has_contradiction[i] { 1.18 } else { 1.0 };
        let ev_w = 1.0 + 0.12 * (1.0 + f64::from(node.evidence_count.min(64))).ln();
        let p = (kind_w * rec * verified_w * workspace_w * archived_w * superseded_w * conflict_w * ev_w)
            .max(1e-6);
        prior[i] = p;
        prior_sum += p;
    }
    for p in &mut prior {
        *p /= prior_sum.max(1e-12);
    }

    // 3. Weighted Personalized PageRank (power iteration with damping).
    let mut pr = prior.clone();
    let mut next_pr = vec![0.0f64; n];
    let alpha = cfg.damping.clamp(0.1, 0.95);
    let iters = cfg.ppr_iterations.clamp(1, 50);
    for _ in 0..iters {
        let mut dangling_mass = 0.0f64;
        for i in 0..n {
            next_pr[i] = (1.0 - alpha) * prior[i];
            if adj[i].is_empty() {
                dangling_mass += pr[i];
            }
        }
        if dangling_mass > 0.0 {
            for i in 0..n {
                next_pr[i] += alpha * dangling_mass * prior[i];
            }
        }
        for u in 0..n {
            let deg_u = weighted_deg[u];
            if deg_u <= 1e-12 {
                continue;
            }
            let mass = alpha * pr[u] / deg_u;
            for &(v, w) in &adj[u] {
                next_pr[v] += mass * w;
            }
        }
        let mut diff = 0.0f64;
        for i in 0..n {
            diff += (next_pr[i] - pr[i]).abs();
            pr[i] = next_pr[i];
        }
        if diff < 1e-7 {
            break;
        }
    }

    // 4. Deterministic 2-Phase Louvain Modularity Optimization (O(E) dense arrays, zero inner HashMaps).
    // Phase 1: Local modularity-maximizing node moves; Phase 2: Coarsened community consolidation
    // so star-and-chain project domains stay cohesive instead of fragmenting into micro-chains.
    let mut comm: Vec<usize> = (0..n).collect();
    if total_edge_weight > 1e-12 {
        let two_m = 2.0 * total_edge_weight;
        let mut sigma_tot = weighted_deg.clone();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| {
            weighted_deg[b]
                .total_cmp(&weighted_deg[a])
                .then_with(|| active_nodes[a].id.cmp(&active_nodes[b].id))
        });

        let mut comm_w = vec![0.0f64; n];
        let mut comm_mark = vec![0u32; n];
        let mut stamp = 0u32;
        let mut touched: Vec<usize> = Vec::with_capacity(64);

        for _ in 0..12 {
            let mut moved = false;
            for &u in &order {
                if adj[u].is_empty() {
                    continue;
                }
                let k_u = weighted_deg[u];
                let c_old = comm[u];
                sigma_tot[c_old] -= k_u;

                stamp = stamp.wrapping_add(1);
                touched.clear();
                comm_mark[c_old] = stamp;
                comm_w[c_old] = 0.0;
                touched.push(c_old);

                for &(v, w) in &adj[u] {
                    let cv = comm[v];
                    if comm_mark[cv] != stamp {
                        comm_mark[cv] = stamp;
                        comm_w[cv] = w;
                        touched.push(cv);
                    } else {
                        comm_w[cv] += w;
                    }
                }

                let old_score = comm_w[c_old] - (k_u * sigma_tot[c_old]) / two_m;
                let mut best_c = c_old;
                let mut best_score = old_score;
                for &c in &touched {
                    let sc = comm_w[c] - (k_u * sigma_tot[c]) / two_m;
                    if sc > best_score + 1e-12
                        || ((sc - best_score).abs() <= 1e-12 && c != c_old && best_c != c_old && c < best_c)
                    {
                        best_score = sc;
                        best_c = c;
                    }
                }
                comm[u] = best_c;
                sigma_tot[best_c] += k_u;
                if best_c != c_old {
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }

        // Phase 2: Coarsened Louvain pass — iteratively merge adjacent communities whenever
        // Delta Q = (2 * W_{A,B} - sigma_A * sigma_B / m) / (2m) > 0.
        let mut raw_map = vec![usize::MAX; n];
        let mut next_cid = 0usize;
        for i in 0..n {
            let c = comm[i];
            if raw_map[c] == usize::MAX {
                raw_map[c] = next_cid;
                next_cid += 1;
            }
            comm[i] = raw_map[c];
        }
        let mut num_c = next_cid;
        if num_c > 1 {
            let mut c_sigma = vec![0.0f64; num_c];
            for i in 0..n {
                c_sigma[comm[i]] += weighted_deg[i];
            }
            let mut c_adj_map: BTreeMap<(usize, usize), f64> = BTreeMap::new();
            for (&(u, v), &(w, _, _)) in &pair_weights {
                let cu = comm[u];
                let cv = comm[v];
                if cu != cv {
                    let key = if cu < cv { (cu, cv) } else { (cv, cu) };
                    *c_adj_map.entry(key).or_insert(0.0) += w;
                }
            }
            let mut c_adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); num_c];
            for ((a, b), w) in c_adj_map {
                c_adj[a].push((b, w));
                c_adj[b].push((a, w));
            }
            let mut super_comm: Vec<usize> = (0..num_c).collect();
            let mut super_sigma = c_sigma.clone();
            let mut cw = vec![0.0f64; num_c];
            let mut cm = vec![0u32; num_c];
            let mut st = 0u32;
            let mut ctouched: Vec<usize> = Vec::with_capacity(32);
            for _ in 0..8 {
                let mut smoved = false;
                for a in 0..num_c {
                    if c_adj[a].is_empty() {
                        continue;
                    }
                    let k_a = c_sigma[a];
                    let sc_old = super_comm[a];
                    super_sigma[sc_old] -= k_a;
                    st = st.wrapping_add(1);
                    ctouched.clear();
                    cm[sc_old] = st;
                    cw[sc_old] = 0.0;
                    ctouched.push(sc_old);
                    for &(b, w) in &c_adj[a] {
                        let sb = super_comm[b];
                        if cm[sb] != st {
                            cm[sb] = st;
                            cw[sb] = w;
                            ctouched.push(sb);
                        } else {
                            cw[sb] += w;
                        }
                    }
                    let old_s = cw[sc_old] - (k_a * super_sigma[sc_old]) / two_m;
                    let mut best_s = sc_old;
                    let mut best_val = old_s;
                    for &sc in &ctouched {
                        let val = cw[sc] - (k_a * super_sigma[sc]) / two_m;
                        if val > best_val + 1e-12 {
                            best_val = val;
                            best_s = sc;
                        }
                    }
                    super_comm[a] = best_s;
                    super_sigma[best_s] += k_a;
                    if best_s != sc_old {
                        smoved = true;
                    }
                }
                if !smoved {
                    break;
                }
            }
            for c in &mut comm {
                *c = super_comm[*c];
            }
            num_c = super_comm.len();
            let _ = num_c;
        }
    }

    // Compact community IDs deterministically to 0..K ordered by descending community size then min member id.
    let mut raw_groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, &cid) in comm.iter().enumerate() {
        raw_groups.entry(cid).or_default().push(idx);
    }
    let mut group_list: Vec<Vec<usize>> = raw_groups.into_values().collect();
    for g in &mut group_list {
        g.sort_by(|&a, &b| active_nodes[a].id.cmp(&active_nodes[b].id));
    }
    group_list.sort_by(|a, b| {
        b.len()
            .cmp(&a.len())
            .then_with(|| active_nodes[a[0]].id.cmp(&active_nodes[b[0]].id))
    });
    let mut compact_comm = vec![0usize; n];
    for (new_cid, members) in group_list.iter().enumerate() {
        for &idx in members {
            compact_comm[idx] = new_cid;
        }
    }

    // 5. Compute bridge flags (dense accumulator, zero per-node map allocs), community cohesion & modularity Q.
    let k_comms = group_list.len();
    let mut is_bridge = vec![false; n];
    let mut b_weights = vec![0.0f64; k_comms];
    let mut b_mark = vec![0u32; k_comms];
    let mut b_step = 0u32;
    let mut b_touched: Vec<usize> = Vec::with_capacity(16);
    for u in 0..n {
        if adj[u].len() < 2 {
            continue;
        }
        b_step = b_step.wrapping_add(1);
        b_touched.clear();
        for &(v, w) in &adj[u] {
            let cv = compact_comm[v];
            if b_mark[cv] != b_step {
                b_mark[cv] = b_step;
                b_weights[cv] = w;
                b_touched.push(cv);
            } else {
                b_weights[cv] += w;
            }
        }
        if b_touched.len() >= 2 {
            let max_c = b_touched
                .iter()
                .map(|&c| b_weights[c])
                .fold(0.0f64, f64::max);
            let ext_w = weighted_deg[u] - max_c;
            if ext_w >= 0.75 && ext_w / weighted_deg[u].max(1e-9) >= 0.18 {
                is_bridge[u] = true;
            }
        }
    }
    let mut comm_internal = vec![0.0f64; k_comms];
    let mut comm_external = vec![0.0f64; k_comms];
    let mut comm_total_deg = vec![0.0f64; k_comms];
    for i in 0..n {
        comm_total_deg[compact_comm[i]] += weighted_deg[i];
    }
    for (&(u, v), &(w, _, _)) in &pair_weights {
        let cu = compact_comm[u];
        let cv = compact_comm[v];
        if cu == cv {
            comm_internal[cu] += w;
        } else {
            comm_external[cu] += w;
            comm_external[cv] += w;
        }
    }
    let modularity_q = if total_edge_weight > 1e-12 {
        let two_m = 2.0 * total_edge_weight;
        let mut q = 0.0f64;
        for c in 0..k_comms {
            let e_cc = (2.0 * comm_internal[c]) / two_m;
            let a_c = comm_total_deg[c] / two_m;
            q += e_cc - a_c * a_c;
        }
        q.clamp(-0.5, 1.0)
    } else {
        0.0
    };

    // 6. Composite raw hub score combining normalized PPR, sub-linear weighted degree,
    //    mean edge salience quality, recency, kind authority, bridge & evolution signals.
    let max_pr = pr.iter().copied().fold(0.0f64, f64::max).max(1e-12);
    let max_log_wdeg = weighted_deg
        .iter()
        .map(|&d| (1.0 + d).ln())
        .fold(0.0f64, f64::max)
        .max(1e-12);

    let mut raw_scores = vec![0.0f64; n];
    let mut mean_salience = vec![0.0f64; n];
    for i in 0..n {
        let node = active_nodes[i];
        let norm_pr = pr[i] / max_pr;
        let norm_deg = (1.0 + weighted_deg[i]).ln() / max_log_wdeg;
        let sal_mean = if raw_deg[i] > 0 {
            salience_sum[i] / (raw_deg[i] as f64)
        } else {
            0.50
        };
        mean_salience[i] = sal_mean;
        // Salience quality multiplier: hubs built from high-salience edges (owner/depends_on/decision/supersedes)
        // cleanly outrank noisy folders with dozens of 0.42-weight `observed_in` attachments.
        let sal_quality = (0.55 + 0.55 * (sal_mean / 1.25).clamp(0.0, 1.25)).clamp(0.55, 1.25);
        let kind_mult = match node.kind.trim().to_ascii_lowercase().as_str() {
            "workstream" => 1.34,
            "project" => 1.28,
            "decision" => 1.12,
            "person" => 1.08,
            "topic" => 0.96,
            "task" => 0.88,
            _ => 0.65,
        };
        let ws_anchor_bonus = if node.is_workstream_anchor { 1.18 } else { 1.0 };
        let bridge_bonus = if is_bridge[i] { 1.12 } else { 1.0 };
        let conflict_bonus = if has_contradiction[i] { 1.15 } else { 1.0 };
        let superseded_pen = if superseded[i] { 0.30 } else { 1.0 };
        let workspace_pen = if node.tags.iter().any(|t| t == "工作区" || t.eq_ignore_ascii_case("workspace")) {
            0.30
        } else {
            1.0
        };
        let kind_lc = node.kind.trim().to_ascii_lowercase();
        let is_low_salience_leaf_attachment = raw_deg[i] <= 1
            && sal_mean <= 0.50
            && matches!(
                kind_lc.as_str(),
                "document" | "note" | "source" | "observation" | "audio" | "transcript" | "image"
            );
        let leaf_pen = if is_low_salience_leaf_attachment { 0.32 } else { 1.0 };
        let connected_mult = if raw_deg[i] > 0 {
            1.0
        } else if matches!(kind_lc.as_str(), "project" | "workstream")
            && !node.archived
            && !node.is_historical
        {
            0.78
        } else {
            0.45
        };
        let active_project_floor = if matches!(kind_lc.as_str(), "project" | "workstream")
            && !node.archived
            && !node.is_historical
        {
            0.08
        } else {
            0.0
        };
        raw_scores[i] = (0.48 * norm_pr + 0.34 * norm_deg + 0.18 * recency[i] + active_project_floor)
            * sal_quality
            * (0.55 + 0.45 * recency[i])
            * kind_mult
            * ws_anchor_bonus
            * bridge_bonus
            * conflict_bonus
            * superseded_pen
            * workspace_pen
            * leaf_pen
            * connected_mult;
    }

    // Build community summaries with highest-scoring anchor hub per community.
    let mut communities = Vec::with_capacity(k_comms);
    let mut non_trivial_comms = 0usize;
    let mut cohesion_sum = 0.0f64;
    for (cid, members) in group_list.iter().enumerate() {
        let two_in = 2.0 * comm_internal[cid];
        let denom = two_in + comm_external[cid];
        let cohesion = if denom > 1e-12 {
            two_in / denom
        } else if members.len() == 1 {
            1.0
        } else {
            0.0
        };
        if members.len() >= 2 {
            non_trivial_comms += 1;
            cohesion_sum += cohesion;
        }
        let anchor_idx = *members
            .iter()
            .max_by(|&&a, &&b| {
                raw_scores[a]
                    .total_cmp(&raw_scores[b])
                    .then_with(|| active_nodes[b].id.cmp(&active_nodes[a].id))
            })
            .unwrap();
        communities.push(CommunitySummary {
            community_id: cid,
            member_ids: members.iter().map(|&i| active_nodes[i].id.clone()).collect(),
            size: members.len(),
            internal_weight: comm_internal[cid],
            external_weight: comm_external[cid],
            cohesion,
            anchor_hub_id: active_nodes[anchor_idx].id.clone(),
        });
    }
    let mean_community_cohesion = if non_trivial_comms > 0 {
        cohesion_sum / (non_trivial_comms as f64)
    } else {
        1.0
    };

    // 7. Recency-Balanced Community-Diverse Core Hub Selection (ADR-004 `<= max_hubs`).
    let selected_indices: Vec<usize> = if n <= cfg.small_graph_threshold {
        let mut all: Vec<usize> = (0..n).collect();
        all.sort_by(|&a, &b| {
            raw_scores[b]
                .total_cmp(&raw_scores[a])
                .then_with(|| active_nodes[a].id.cmp(&active_nodes[b].id))
        });
        all.truncate(cfg.max_hubs);
        all
    } else {
        let target = cfg.max_hubs.min(n);
        let soft_comm_cap = ((target as f64) * cfg.max_per_community_share.clamp(0.15, 1.0))
            .ceil()
            .max(2.0) as usize;
        let mut chosen = Vec::with_capacity(target);
        let mut is_chosen = vec![false; n];
        let mut comm_counts = vec![0usize; k_comms];
        let mut kind_counts: HashMap<&str, usize> = HashMap::new();
        let mut ws_counts: HashMap<&str, usize> = HashMap::new();
        let mut selected_neighbor_hits = vec![0usize; n];

        for _ in 0..target {
            // Check whether any active non-trivial community still has ZERO representation.
            let unrepresented_nontrivial = communities
                .iter()
                .any(|c| c.size >= 2 && comm_counts[c.community_id] == 0);

            let mut best_idx: Option<usize> = None;
            let mut best_util = -1.0f64;
            for i in 0..n {
                if is_chosen[i] {
                    continue;
                }
                let c = compact_comm[i];
                let c_cnt = comm_counts[c];
                let comm_sat = if c_cnt == 0 && communities[c].size >= 2 {
                    // Strong diversity lift for first representative of an active multi-node community.
                    1.38
                } else if unrepresented_nontrivial && c_cnt >= soft_comm_cap {
                    // Hard-damped saturation so one noisy mega-hub cannot starve unrepresented domains.
                    0.18 / (1.0 + (c_cnt - soft_comm_cap) as f64)
                } else {
                    1.0 / (1.0 + 0.58 * (c_cnt as f64))
                };
                // Workstream-aware diversity: ensure every distinct active workstream gets a first anchor.
                let ws_bal = match active_nodes[i].workstream_id.as_deref() {
                    Some(ws) if !ws.is_empty() => {
                        let wcnt = ws_counts.get(ws).copied().unwrap_or(0);
                        if wcnt == 0 {
                            1.32
                        } else {
                            1.0 / (1.0 + 0.35 * (wcnt as f64))
                        }
                    }
                    _ => 1.0,
                };
                let k_cnt = kind_counts
                    .get(active_nodes[i].kind.as_str())
                    .copied()
                    .unwrap_or(0);
                // Gentle kind diversity so projects/workstreams lead while key people/decisions aren't crowded out.
                let kind_bal = if matches!(active_nodes[i].kind.as_str(), "project" | "workstream") {
                    1.0 / (1.0 + 0.08 * (k_cnt as f64))
                } else {
                    1.0 / (1.0 + 0.16 * (k_cnt as f64))
                };
                // Mild MMR structural redundancy penalty if already directly adjacent to many chosen hubs.
                let red_pen = 1.0 / (1.0 + 0.14 * (selected_neighbor_hits[i] as f64));
                let util = raw_scores[i] * comm_sat * ws_bal * kind_bal * red_pen;
                let better = match best_idx {
                    None => true,
                    Some(prev) => {
                        util > best_util + 1e-12
                            || ((util - best_util).abs() <= 1e-12
                                && active_nodes[i].id < active_nodes[prev].id)
                    }
                };
                if better {
                    best_util = util;
                    best_idx = Some(i);
                }
            }
            let Some(pick) = best_idx else {
                break;
            };
            is_chosen[pick] = true;
            chosen.push(pick);
            comm_counts[compact_comm[pick]] += 1;
            *kind_counts.entry(active_nodes[pick].kind.as_str()).or_insert(0) += 1;
            if let Some(ws) = active_nodes[pick]
                .workstream_id
                .as_deref()
                .filter(|s| !s.is_empty())
            {
                *ws_counts.entry(ws).or_insert(0) += 1;
            }
            for &(nbr, _) in &adj[pick] {
                selected_neighbor_hits[nbr] += 1;
            }
        }
        // Sort final selected Core Hubs by composite importance score descending for clean UI display.
        chosen.sort_by(|&a, &b| {
            raw_scores[b]
                .total_cmp(&raw_scores[a])
                .then_with(|| active_nodes[a].id.cmp(&active_nodes[b].id))
        });
        chosen
    };

    // Compute diversity metrics over selected Core Hubs.
    let mut covered_nontrivial = 0usize;
    let mut chosen_comms = vec![false; k_comms];
    let mut final_kind_counts: HashMap<&str, usize> = HashMap::new();
    for &idx in &selected_indices {
        chosen_comms[compact_comm[idx]] = true;
        *final_kind_counts
            .entry(active_nodes[idx].kind.as_str())
            .or_insert(0) += 1;
    }
    for c in &communities {
        if c.size >= 2 && chosen_comms[c.community_id] {
            covered_nontrivial += 1;
        }
    }
    let community_coverage = if non_trivial_comms > 0 {
        (covered_nontrivial as f64) / (non_trivial_comms as f64)
    } else {
        1.0
    };
    let kind_entropy = if final_kind_counts.len() <= 1 || selected_indices.is_empty() {
        0.0
    } else {
        let total = selected_indices.len() as f64;
        let h: f64 = final_kind_counts
            .values()
            .map(|&cnt| {
                let p = (cnt as f64) / total;
                -p * p.ln()
            })
            .sum();
        h / (final_kind_counts.len() as f64).ln()
    };

    let core_hubs: Vec<RankedHub> = selected_indices
        .into_iter()
        .map(|i| RankedHub {
            id: active_nodes[i].id.clone(),
            kind: active_nodes[i].kind.clone(),
            label: active_nodes[i].label.clone(),
            score: raw_scores[i],
            ppr_centrality: pr[i],
            weighted_degree: weighted_deg[i],
            raw_degree: raw_deg[i],
            edge_salience_mean: mean_salience[i],
            recency_factor: recency[i],
            community_id: compact_comm[i],
            is_bridge: is_bridge[i],
            superseded: superseded[i],
            has_contradiction: has_contradiction[i],
        })
        .collect();

    let mut superseded_node_ids: Vec<String> = (0..n)
        .filter(|&i| superseded[i])
        .map(|i| active_nodes[i].id.clone())
        .collect();
    superseded_node_ids.sort();

    GraphIntelligenceReport {
        core_hubs,
        communities,
        community_coverage,
        kind_entropy,
        mean_community_cohesion,
        modularity_q,
        superseded_node_ids,
        contradiction_pairs,
    }
}

fn slice_kind_str(kind: NodeKind) -> &'static str {
    match kind {
        NodeKind::Event => "event",
        NodeKind::Observation => "observation",
        NodeKind::Person => "person",
        NodeKind::Project => "project",
        NodeKind::Fact => "fact",
        NodeKind::Task => "task",
        NodeKind::Document => "document",
        NodeKind::Audio => "audio",
        NodeKind::Transcript => "transcript",
        NodeKind::Image => "image",
        NodeKind::Source => "source",
    }
}

fn slice_rel_str(rel: Relation) -> &'static str {
    match rel {
        Relation::Evidence => "evidence",
        Relation::ObservedIn => "observed_in",
        Relation::Participant => "participant",
        Relation::Subject => "subject",
        Relation::Project => "project",
        Relation::Task => "task",
        Relation::VersionCandidate => "version_candidate",
        Relation::ConfirmedFact => "confirmed_fact",
        Relation::CandidateFact => "candidate_fact",
        Relation::HistoricalFact => "historical_fact",
        Relation::Speaker => "speaker",
        Relation::MentionedIn => "mentioned_in",
        Relation::AssignedBy => "assigned_by",
        Relation::AssignedTo => "assigned_to",
        Relation::CoParticipant => "co_participant",
        Relation::RelatedWork => "related_work",
        Relation::WorkRequirement => "work_requirement",
        Relation::WorkAction => "work_action",
        Relation::WorkProduct => "work_product",
        Relation::WorkFeedback => "work_feedback",
        Relation::WorkChange => "work_change",
    }
}

/// Convenience adapter ranking Core Hubs directly on a projected `GraphSlice`.
pub fn rank_graph_slice(slice: &GraphSlice, cfg: &HubRankingConfig) -> GraphIntelligenceReport {
    let nodes: Vec<HubNodeInput> = slice
        .nodes
        .iter()
        .map(|n| HubNodeInput {
            id: n.id.clone(),
            kind: slice_kind_str(n.kind).into(),
            label: n.label.clone(),
            archived: false,
            verified: n.availability == "user_confirmed" || n.entity.is_some(),
            evidence_count: u32::from(n.source.is_some()) + 1,
            updated_ms: 0,
            is_historical: false,
            tags: Vec::new(),
            workstream_id: None,
            is_workstream_anchor: false,
        })
        .collect();
    let edges: Vec<HubEdgeInput> = slice
        .edges
        .iter()
        .map(|e| HubEdgeInput {
            from: e.from.clone(),
            to: e.to.clone(),
            relation: slice_rel_str(e.relation).into(),
            updated_ms: 0,
            evidence_count: 1,
            ..Default::default()
        })
        .collect();
    rank_core_hubs(&nodes, &edges, cfg)
}
