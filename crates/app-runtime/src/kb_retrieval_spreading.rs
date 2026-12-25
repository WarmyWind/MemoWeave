//! 1-2 Hop Typed Personalized PageRank (Spreading Activation) and Entity-Bridge Boosting for KBG.
//!
//! Replaces arbitrary SQL/BFS row-order neighbor expansion with principled, hub-damped spreading
//! activation over typed knowledge-graph relations (`supersedes`, `owner`, `depends_on`,
//! `project`, `decision`, etc.), amplifying multi-seed bridge nodes and query-relevant neighbors
//! while strictly preserving abstention (`FP = 0`) and temporal filters.
use crate::{
    kb_context::{MIN_VALID_WORK_MS, dedup_resolver, node_is_historical},
    kb_index::{
        compute_node_vector, compute_query_vector, contains_ascii_word_or_camel,
        contains_exact_phrase, cosine_similarity, count_matching_synonym_groups,
        extract_distinctive_terms, extract_terms, fast_lowercase, match_synonym_groups,
    },
    kb_store::{BiTemporalEdgeMeta, StoredKbEdge},
};
use std::collections::{BTreeMap, BTreeSet};

/// Lightweight resolved node metadata consumed by the spreading-activation scorer.
#[derive(Debug, Clone)]
pub(crate) struct SpreadingNodeView<'a> {
    pub kind: &'a str,
    pub title: &'a str,
    pub summary: &'a str,
    pub tags: &'a [String],
    pub aliases: &'a [String],
    pub updated_ms: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct SpreadingConfig {
    /// Hop-1 propagation damping factor.
    pub hop1_damping: f64,
    /// Hop-2 propagation damping factor.
    pub hop2_damping: f64,
    /// Hop-3 high-conductance propagation damping factor (for relational/bridge 3-hop chains).
    pub hop3_damping: f64,
    /// Sub-linear degree exponent `gamma` (`1 / deg^gamma`) suppressing noisy mega-hubs.
    pub hub_degree_exponent: f64,
    /// Multiplicative boost per additional distinct seed reaching a bridge node.
    pub bridge_boost_per_seed: f64,
    /// Whether historical nodes must be blocked from receiving or relaying activation.
    pub exclude_historical: bool,
    /// Reference timestamp for edge recency calibration and historical checks.
    pub ref_now_ms: i64,
    /// Whether the query explicitly asks for a historical period (disables current-state decay).
    pub explicit_period: bool,
    /// Optional `[start_ms, end_ms)` point-in-time window for explicit historical year/month queries.
    pub query_period_ms: Option<(i64, i64)>,
}

impl Default for SpreadingConfig {
    fn default() -> Self {
        Self {
            hop1_damping: 0.72,
            hop2_damping: 0.45,
            hop3_damping: 0.30,
            hub_degree_exponent: 0.65,
            bridge_boost_per_seed: 0.35,
            exclude_historical: false,
            ref_now_ms: 0,
            explicit_period: false,
            query_period_ms: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SpreadingOutput {
    /// Spreading activation mass per node ID (including multi-seed bridge amplification).
    pub activation: BTreeMap<String, f64>,
    /// Minimum hop distance from any seed (`0` = seed, `1` = 1-hop, `2` = 2-hop).
    pub min_hop: BTreeMap<String, usize>,
    /// Distinct seed IDs that activated each node (used to detect multi-seed entity bridges).
    pub seed_sources: BTreeMap<String, BTreeSet<String>>,
    /// Nodes activated by >= 2 distinct seeds (entity bridges).
    pub bridge_nodes: BTreeSet<String>,
    /// Query-guided relevance affinity for non-seed neighbors (used for neighbor prioritization).
    pub neighbor_query_affinity: BTreeMap<String, f64>,
}

/// Semantic conductance weight of a KG relation type for spreading activation
/// across the full Phase 6 bi-temporal 12-relation semantic vocabulary.
pub(crate) fn relation_conductance(relation: &str) -> f64 {
    match relation.trim().to_ascii_lowercase().as_str() {
        "supersedes" | "replaces" | "updates" | "contradicts" => 1.40,
        "blocks" | "causes" | "mitigates" | "governs" | "escalates_to" => 1.32,
        "owner" | "owned_by" | "depends_on" | "feeds_into" | "project" | "decision"
            | "belongs_to" | "part_of_workstream" => 1.22,
        "follows_up" | "participant" | "participates_in" | "assigned_to" | "assigned_by"
            | "subject" => 1.00,
        "evidence" | "co_participant" | "work_change" | "work_action" => 0.85,
        "related_work" | "mentioned_in" | "observed_in" | "part_of" => 0.45,
        _ => 0.75,
    }
}

/// Bi-temporal & confidence edge multiplier:
/// - Current-state queries (`!explicit_period` and `query_period_ms.is_none()`): decay expired
///   (`valid_until_ms < ref_now_ms`) or superseded (`superseded_by_edge_id.is_some()`) edges by
///   `0.20x` so active causal and ownership edges decisively dominate stale history without
///   severing provenance.
/// - Point-in-time historical queries (`query_period_ms = Some((p_start, p_end))`): boost edges
///   whose `[valid_from_ms, valid_until_ms]` interval overlaps `[p_start, p_end)` by `1.35x`
///   (even if later superseded!) and decay edges that only started after `p_end` or ended before
///   `p_start` by `0.20x`.
/// - Yearless historical period queries (`explicit_period == true, query_period_ms == None`):
///   preserve `1.0x` weight so historical reconstructions remain faithful.
/// - Confidence (`0.0..=1.0`) applies a bounded `[0.55, 1.05]` scaling factor.
pub(crate) fn bitemporal_edge_multiplier(
    valid_from_ms: Option<i64>,
    valid_until_ms: Option<i64>,
    superseded_by_edge_id: Option<&str>,
    confidence: Option<f64>,
    ref_now_ms: i64,
    explicit_period: bool,
    query_period_ms: Option<(i64, i64)>,
) -> f64 {
    let mut mult = 1.0f64;
    if let Some((p_start, p_end)) = query_period_ms {
        let has_vf = valid_from_ms.is_some_and(|vf| vf >= MIN_VALID_WORK_MS);
        let has_vu = valid_until_ms.is_some_and(|vu| vu >= MIN_VALID_WORK_MS);
        if has_vf || has_vu {
            let starts_after = valid_from_ms.is_some_and(|vf| vf >= MIN_VALID_WORK_MS && vf >= p_end);
            let ended_before =
                valid_until_ms.is_some_and(|vu| vu >= MIN_VALID_WORK_MS && vu < p_start);
            if starts_after || ended_before {
                mult *= 0.20;
            } else {
                mult *= 1.35;
            }
        }
    } else if !explicit_period {
        let is_superseded = superseded_by_edge_id
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        let is_expired = ref_now_ms >= MIN_VALID_WORK_MS
            && valid_until_ms.is_some_and(|until| until >= MIN_VALID_WORK_MS && until < ref_now_ms);
        let not_yet_effective = ref_now_ms >= MIN_VALID_WORK_MS
            && valid_from_ms.is_some_and(|from| from > ref_now_ms + 86_400_000);
        if is_superseded || is_expired {
            mult *= 0.20;
        } else if not_yet_effective {
            mult *= 0.65;
        }
    }
    if let Some(conf) = confidence.filter(|c| c.is_finite()) {
        let c = conf.clamp(0.0, 1.0);
        mult *= 0.55 + 0.50 * c;
    }
    mult
}

fn edge_effective_weight(
    edge: &StoredKbEdge,
    edge_meta: Option<&BiTemporalEdgeMeta>,
    cfg: &SpreadingConfig,
    target_relations: &[&'static str],
) -> f64 {
    let rel_lc = edge.relation.trim().to_ascii_lowercase();
    let mut base = relation_conductance(&rel_lc);
    if !target_relations.is_empty() {
        let matches_target = (target_relations.contains(&"depends_on")
            && matches!(rel_lc.as_str(), "depends_on" | "feeds_into"))
            || (target_relations.contains(&"belongs_to")
                && matches!(
                    rel_lc.as_str(),
                    "belongs_to" | "project" | "part_of" | "part_of_workstream"
                ))
            || (target_relations.contains(&"owner")
                && matches!(rel_lc.as_str(), "owner" | "owned_by" | "assigned_to" | "lead"))
            || (target_relations.contains(&"blocks")
                && matches!(rel_lc.as_str(), "blocks" | "causes" | "mitigates"))
            || (target_relations.contains(&"governs") && rel_lc == "governs");
        if matches_target {
            base *= 2.5;
        } else if matches!(rel_lc.as_str(), "mentioned_in" | "observed_in" | "related_work") {
            base *= 0.35;
        }
    }
    if let Some(meta) = edge_meta {
        base *= bitemporal_edge_multiplier(
            meta.valid_from_ms,
            meta.valid_until_ms,
            meta.superseded_by_edge_id.as_deref(),
            meta.confidence,
            cfg.ref_now_ms,
            cfg.explicit_period,
            cfg.query_period_ms,
        );
    }
    if !cfg.explicit_period
        && cfg.query_period_ms.is_none()
        && cfg.ref_now_ms >= MIN_VALID_WORK_MS
        && edge.updated_ms >= MIN_VALID_WORK_MS
    {
        let age_days = (cfg.ref_now_ms.saturating_sub(edge.updated_ms) as f64) / 86_400_000.0;
        base * (0.92 + 0.16 * (-age_days / 180.0).exp())
    } else {
        base
    }
}

/// Lightweight query affinity for 1-3 hop neighbor prioritization so dense hubs surface
/// query-relevant neighbors instead of arbitrary SQL row-order neighbors. Reuses precomputed
/// `cached_vec` from `kbg_node_vectors` when present to avoid redundant SHA-256 vectorization.
#[allow(clippy::too_many_arguments)]
fn compute_neighbor_query_affinity(
    node: &SpreadingNodeView<'_>,
    cached_vec: Option<&[f32]>,
    q_bigrams: &BTreeSet<String>,
    q_ascii: &BTreeSet<String>,
    dist_bg: &BTreeSet<String>,
    dist_asc: &BTreeSet<String>,
    q_syns: &BTreeSet<usize>,
    q_vec: &[f32],
) -> f64 {
    let title_trim = node.title.trim();
    let title_lc = fast_lowercase(title_trim);
    let short_sum: String = node.summary.chars().take(480).collect();
    let sum_lc = fast_lowercase(&short_sum);
    let mut head_orig = title_trim.to_owned();
    let mut head = title_lc;
    for a in node.aliases {
        head_orig.push(' ');
        head_orig.push_str(a);
        head.push(' ');
        head.push_str(&fast_lowercase(a));
    }
    for t in node.tags {
        head_orig.push(' ');
        head_orig.push_str(t);
        head.push(' ');
        head.push_str(&fast_lowercase(t));
    }
    let mut score = 0.0f64;
    for bg in q_bigrams {
        let wt = if dist_bg.contains(bg) { 1.0 } else { 0.45 };
        if head.contains(bg.as_str()) {
            score += 0.18 * wt;
        } else if sum_lc.contains(bg.as_str()) {
            score += 0.10 * wt;
        }
    }
    for w in q_ascii {
        let wt = if dist_asc.contains(w) { 1.2 } else { 0.5 };
        if contains_ascii_word_or_camel(&head_orig, &head, w) {
            score += 0.22 * wt;
        } else if contains_ascii_word_or_camel(&short_sum, &sum_lc, w) {
            score += 0.12 * wt;
        }
    }
    if !q_syns.is_empty() {
        let hits = count_matching_synonym_groups(&head, &sum_lc, q_syns);
        score += (hits as f64) * 0.14;
    }
    let cos = if let Some(cv) = cached_vec
        && cv.len() == q_vec.len()
    {
        cosine_similarity(q_vec, cv).max(0.0) as f64
    } else {
        let vec_sum: String = short_sum.chars().take(220).collect();
        let n_vec = compute_node_vector(node.title, node.aliases, node.tags, &vec_sum);
        cosine_similarity(q_vec, &n_vec).max(0.0) as f64
    };
    score += cos * 0.25;
    // Slight structural preference for concrete knowledge objects over generic workspace roots.
    if node.tags.iter().any(|t| t == "工作区") {
        score *= 0.4;
    } else if matches!(node.kind, "project" | "decision" | "person") {
        score += 0.03;
    }
    score.min(1.5)
}

/// Computes 1-3 hop hub-damped Typed Personalized PageRank / Spreading Activation over
/// the retrieved neighborhood graph starting strictly from grounded query seeds.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_spreading_activation(
    seeds: &[(String, f64)],
    edges: &[StoredKbEdge],
    edge_temporal_meta: Option<&BTreeMap<String, BiTemporalEdgeMeta>>,
    nodes: &BTreeMap<String, SpreadingNodeView<'_>>,
    cached_vecs: Option<&BTreeMap<String, Vec<f32>>>,
    query: &str,
    max_hops: usize,
    cfg: &SpreadingConfig,
) -> SpreadingOutput {
    let mut out = SpreadingOutput::default();
    if seeds.is_empty() || max_hops == 0 {
        return out;
    }

    let is_allowed = |id: &str| -> bool {
        match nodes.get(id) {
            Some(n) => {
                !cfg.exclude_historical || !node_is_historical(n.tags, n.updated_ms, cfg.ref_now_ms)
            }
            None => false,
        }
    };

    let rel_intent = detect_relational_query_intent(query);

    // 1. Build undirected weighted adjacency list over allowed nodes.
    let mut adj: BTreeMap<String, Vec<(String, f64)>> = BTreeMap::new();
    let mut weighted_deg: BTreeMap<String, f64> = BTreeMap::new();
    let mut dedup_edge: BTreeMap<(String, String), f64> = BTreeMap::new();
    for e in edges {
        if e.deleted || e.from_id == e.to_id {
            continue;
        }
        if !is_allowed(&e.from_id) || !is_allowed(&e.to_id) {
            continue;
        }
        let meta = edge_temporal_meta.and_then(|m| m.get(&e.id));
        let w = edge_effective_weight(e, meta, cfg, &rel_intent.target_relations);
        let key = if e.from_id < e.to_id {
            (e.from_id.clone(), e.to_id.clone())
        } else {
            (e.to_id.clone(), e.from_id.clone())
        };
        dedup_edge
            .entry(key)
            .and_modify(|old| *old = old.max(w))
            .or_insert(w);
    }
    for ((u, v), w) in dedup_edge {
        adj.entry(u.clone()).or_default().push((v.clone(), w));
        adj.entry(v.clone()).or_default().push((u.clone(), w));
        *weighted_deg.entry(u).or_default() += w;
        *weighted_deg.entry(v).or_default() += w;
    }

    // 2. Initialize normalized teleport vector p(u) over grounded seeds.
    let mut seed_mass: BTreeMap<String, f64> = BTreeMap::new();
    let mut total_seed = 0.0f64;
    for (id, sc) in seeds {
        if !is_allowed(id) {
            continue;
        }
        let pos_sc = sc.max(1e-4);
        seed_mass.insert(id.clone(), pos_sc);
        total_seed += pos_sc;
        out.min_hop.insert(id.clone(), 0);
        out.seed_sources
            .entry(id.clone())
            .or_default()
            .insert(id.clone());
    }
    if total_seed <= 0.0 {
        return out;
    }
    for v in seed_mass.values_mut() {
        *v /= total_seed;
    }

    // Helper: hub-damped transition probabilities out of `u`.
    let out_transitions = |u: &str| -> Vec<(String, f64)> {
        let Some(nbrs) = adj.get(u) else {
            return Vec::new();
        };
        let deg = weighted_deg.get(u).copied().unwrap_or(1.0).max(1e-6);
        let hub_damp = deg.powf(cfg.hub_degree_exponent).max(1.0);
        let sum_w: f64 = nbrs.iter().map(|(_, w)| *w).sum::<f64>().max(1e-6);
        // Normalize mass across neighbors while scaling total outgoing strength by sub-linear hub damping.
        let scale = (deg / sum_w).min(1.0) / hub_damp;
        nbrs.iter()
            .map(|(v, w)| (v.clone(), (*w) * scale))
            .collect()
    };

    // 3. Hop 1 spreading activation from seeds.
    let mut hop1_mass: BTreeMap<String, f64> = BTreeMap::new();
    let mut hop1_sources: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (seed_id, &p0) in &seed_mass {
        for (nbr, trans) in out_transitions(seed_id) {
            let delta = cfg.hop1_damping * p0 * trans;
            *hop1_mass.entry(nbr.clone()).or_default() += delta;
            hop1_sources
                .entry(nbr.clone())
                .or_default()
                .insert(seed_id.clone());
            out.min_hop.entry(nbr).or_insert(1);
        }
    }

    // 4. Hop 2 spreading activation from Hop-1 frontier (when max_hops >= 2).
    let mut hop2_mass: BTreeMap<String, f64> = BTreeMap::new();
    let mut hop2_sources: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if max_hops >= 2 {
        for (mid_id, &m1) in &hop1_mass {
            if m1 <= 1e-6 {
                continue;
            }
            let mid_srcs = hop1_sources.get(mid_id);
            for (nbr, trans) in out_transitions(mid_id) {
                if seed_mass.contains_key(&nbr) {
                    // Reinforce connected seed clusters gently when another seed reaches it in 2 hops.
                    if let Some(srcs) = mid_srcs
                        && srcs.iter().any(|s| s != &nbr)
                    {
                        *hop2_mass.entry(nbr.clone()).or_default() +=
                            cfg.hop2_damping * 0.5 * m1 * trans;
                        for s in srcs {
                            if s != &nbr {
                                hop2_sources
                                    .entry(nbr.clone())
                                    .or_default()
                                    .insert(s.clone());
                            }
                        }
                    }
                    continue;
                }
                let delta = cfg.hop2_damping * m1 * trans;
                *hop2_mass.entry(nbr.clone()).or_default() += delta;
                if let Some(srcs) = mid_srcs {
                    hop2_sources
                        .entry(nbr.clone())
                        .or_default()
                        .extend(srcs.iter().cloned());
                }
                out.min_hop.entry(nbr).or_insert(2);
            }
        }
    }

    // 4b. Narrow high-conductance Hop-3 spreading activation from top-12 Hop-2 frontier
    //     (enables 3-hop relational chains like `person -> project -> service -> infra` or
    //     `person -> team -> project -> program` without expanding noisy hub edges).
    let mut hop3_mass: BTreeMap<String, f64> = BTreeMap::new();
    let mut hop3_sources: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    if max_hops >= 3 && !hop2_mass.is_empty() {
        let mut hop2_ranked: Vec<(&String, f64)> = hop2_mass
            .iter()
            .filter(|(id, m2)| **m2 > 1e-6 && !seed_mass.contains_key(*id))
            .map(|(id, m2)| (id, *m2))
            .collect();
        hop2_ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        for (mid_id, m2) in hop2_ranked.into_iter().take(12) {
            let Some(nbrs) = adj.get(mid_id) else {
                continue;
            };
            let deg = weighted_deg.get(mid_id).copied().unwrap_or(1.0).max(1e-6);
            let hub_damp = deg.powf(cfg.hub_degree_exponent).max(1.0);
            let sum_w: f64 = nbrs.iter().map(|(_, w)| *w).sum::<f64>().max(1e-6);
            let scale = (deg / sum_w).min(1.0) / hub_damp;
            let mid_srcs = hop2_sources.get(mid_id);
            for (nbr, w) in nbrs {
                // Only traverse high-conductance typed edges on Hop 3 (skip noisy `mentioned_in`).
                if *w < 0.95 || seed_mass.contains_key(nbr) {
                    continue;
                }
                let delta = cfg.hop3_damping * m2 * ((*w) * scale);
                *hop3_mass.entry(nbr.clone()).or_default() += delta;
                if let Some(srcs) = mid_srcs {
                    hop3_sources
                        .entry(nbr.clone())
                        .or_default()
                        .extend(srcs.iter().cloned());
                }
                out.min_hop.entry(nbr.clone()).or_insert(3);
            }
        }
    }

    // 5. Merge activation masses, seed sources, multi-seed bridge boosts, and query affinities.
    let mut all_ids: BTreeSet<String> = BTreeSet::new();
    all_ids.extend(seed_mass.keys().cloned());
    all_ids.extend(hop1_mass.keys().cloned());
    all_ids.extend(hop2_mass.keys().cloned());
    all_ids.extend(hop3_mass.keys().cloned());

    let has_non_seed = all_ids.iter().any(|id| !seed_mass.contains_key(id));
    let (q_bg, q_asc, dist_bg, dist_asc, q_syns, q_vec) = if has_non_seed {
        let q_lc = query.trim().to_lowercase();
        let (qb, qa) = extract_terms(&q_lc);
        let (db, da) = extract_distinctive_terms(&q_lc);
        let qs = match_synonym_groups(&q_lc);
        let qv = compute_query_vector(&q_lc);
        (qb, qa, db, da, qs, qv)
    } else {
        (
            BTreeSet::new(),
            BTreeSet::new(),
            BTreeSet::new(),
            BTreeSet::new(),
            BTreeSet::new(),
            [0.0f32; crate::kb_index::HASH_VEC_DIMS],
        )
    };

    for id in all_ids {
        let m1 = hop1_mass.get(&id).copied().unwrap_or(0.0);
        let m2 = hop2_mass.get(&id).copied().unwrap_or(0.0);
        let m3 = hop3_mass.get(&id).copied().unwrap_or(0.0);
        let srcs = out.seed_sources.entry(id.clone()).or_default();
        if let Some(s1) = hop1_sources.get(&id) {
            srcs.extend(s1.iter().cloned());
        }
        if let Some(s2) = hop2_sources.get(&id) {
            srcs.extend(s2.iter().cloned());
        }
        if let Some(s3) = hop3_sources.get(&id) {
            srcs.extend(s3.iter().cloned());
        }
        // Distinct external seeds reaching this node (excluding self for seed nodes).
        let distinct_seeds = srcs.len();
        let is_bridge = distinct_seeds >= 2;
        if is_bridge {
            out.bridge_nodes.insert(id.clone());
        }
        let bridge_mult = if distinct_seeds >= 2 {
            1.0 + cfg.bridge_boost_per_seed * ((distinct_seeds - 1).min(3) as f64)
        } else {
            1.0
        };
        let mut act = (m1 + m2 + m3) * bridge_mult;
        if !seed_mass.contains_key(&id)
            && let Some(nv) = nodes.get(&id)
        {
            let cv = cached_vecs.and_then(|m| m.get(&id)).map(Vec::as_slice);
            let aff = compute_neighbor_query_affinity(
                nv, cv, &q_bg, &q_asc, &dist_bg, &dist_asc, &q_syns, &q_vec,
            );
            out.neighbor_query_affinity.insert(id.clone(), aff);
            // Multiply & additively blend query affinity so query-relevant 1-3 hop neighbors
            // decisively outrank noisy incidental hub neighbors.
            act = act * (1.0 + aff * 1.4) + aff * 0.08;
        }
        if act > 0.0 {
            out.activation.insert(id, act);
        }
    }

    out
}

/// Selects the highest-priority non-seed 1-hop / 2-hop neighbors up to `budget`, replacing
/// arbitrary row-order BFS truncation. Preserves deterministic tie-breaking.
pub(crate) fn select_prioritized_neighbors(
    spreading: &SpreadingOutput,
    seed_ids: &BTreeSet<String>,
    allowed_ids: &BTreeSet<String>,
    budget: usize,
) -> Vec<(String, usize, f64)> {
    if budget == 0 {
        return Vec::new();
    }
    let mut cands: Vec<(String, usize, f64, bool)> = spreading
        .activation
        .iter()
        .filter(|(id, _)| !seed_ids.contains(*id) && allowed_ids.contains(*id))
        .filter_map(|(id, &score)| {
            let hop = spreading.min_hop.get(id).copied()?;
            if hop == 0 {
                return None;
            }
            let is_bridge = spreading.bridge_nodes.contains(id);
            Some((id.clone(), hop, score, is_bridge))
        })
        .collect();

    cands.sort_by(|a, b| {
        // Strong multi-seed bridges and high-activation neighbors rise to the top regardless of
        // whether they are hop 1 or hop 2, while preserving hop-1 tie preference on equal score.
        let eff_a = a.2 + if a.3 { 0.05 } else { 0.0 };
        let eff_b = b.2 + if b.3 { 0.05 } else { 0.0 };
        eff_b
            .total_cmp(&eff_a)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.0.cmp(&b.0))
    });

    cands
        .into_iter()
        .take(budget)
        .map(|(id, hop, sc, _)| (id, hop, sc))
        .collect()
}

/// Applies 3rd-channel Graph RRF reinforcement (`w_graph / (K + graph_rank)`) onto existing
/// seed/candidate scores so nodes reinforced by coherent multi-hop connections get boosted
/// cleanly without violating grounded relevance.
pub(crate) fn apply_graph_rrf_reinforcement(
    ranked: &mut [(String, f64)],
    spreading: &SpreadingOutput,
) {
    if ranked.len() < 2 || spreading.activation.is_empty() {
        return;
    }
    let mut order: Vec<(&String, f64)> = spreading
        .activation
        .iter()
        .map(|(id, &sc)| (id, sc))
        .collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let mut graph_rank: BTreeMap<&str, usize> = BTreeMap::new();
    let mut prev: Option<f64> = None;
    let mut cur_rank = 0usize;
    for (pos, (id, sc)) in order.into_iter().enumerate() {
        if prev.is_none_or(|p| (p - sc).abs() > 1e-9) {
            cur_rank = pos + 1;
            prev = Some(sc);
        }
        graph_rank.insert(id.as_str(), cur_rank);
    }

    const K: f64 = 60.0;
    const GRAPH_RRF_WEIGHT: f64 = 0.32;
    for (id, sc) in ranked.iter_mut() {
        if let Some(&rk) = graph_rank.get(id.as_str()) {
            let bridge_extra = if spreading.bridge_nodes.contains(id) {
                0.004
            } else {
                0.0
            };
            *sc += GRAPH_RRF_WEIGHT / (K + rk as f64) + bridge_extra;
        }
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
}

/// Ranks edges connecting selected nodes so the highest-salience active semantic relations
/// (`supersedes`, `blocks`, `governs`, `owner`, `depends_on`, `decision`, `project`) and
/// highest-activation endpoints survive `max_edges`, while decaying expired/superseded edges
/// on current-state queries.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prioritize_edges(
    edges: Vec<StoredKbEdge>,
    edge_temporal_meta: Option<&BTreeMap<String, BiTemporalEdgeMeta>>,
    spreading: &SpreadingOutput,
    ref_now_ms: i64,
    explicit_period: bool,
    query_period_ms: Option<(i64, i64)>,
    max_edges: usize,
) -> Vec<StoredKbEdge> {
    let mut scored: Vec<(f64, StoredKbEdge)> = edges
        .into_iter()
        .map(|e| {
            let mut cond = relation_conductance(&e.relation);
            if let Some(meta) = edge_temporal_meta.and_then(|m| m.get(&e.id)) {
                cond *= bitemporal_edge_multiplier(
                    meta.valid_from_ms,
                    meta.valid_until_ms,
                    meta.superseded_by_edge_id.as_deref(),
                    meta.confidence,
                    ref_now_ms,
                    explicit_period,
                    query_period_ms,
                );
            }
            let a_from = spreading.activation.get(&e.from_id).copied().unwrap_or(0.0);
            let a_to = spreading.activation.get(&e.to_id).copied().unwrap_or(0.0);
            let bridge_bonus = if spreading.bridge_nodes.contains(&e.from_id)
                || spreading.bridge_nodes.contains(&e.to_id)
            {
                0.35
            } else {
                0.0
            };
            let sc = cond + (a_from + a_to) * 0.8 + bridge_bonus;
            (sc, e)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    scored.into_iter().take(max_edges).map(|(_, e)| e).collect()
}

/// Structured relational target intent extracted from explicit wh-questions (`"依赖什么"`,
/// `"哪位负责人"`, `"通过哪个项目关联"`, `"张伟答应了哪些还没完成的事"`). Empty for bare entity
/// lookups or direct fact queries.
#[derive(Debug, Clone, Default)]
pub(crate) struct RelationalQueryIntent {
    pub target_relations: Vec<&'static str>,
    pub target_kinds: Vec<&'static str>,
    pub bridge_intent: bool,
    pub commitment_intent: bool,
}

pub(crate) fn detect_relational_query_intent(query: &str) -> RelationalQueryIntent {
    let active = query
        .rsplit_once("当前追问：")
        .or_else(|| query.rsplit_once("当前追问:"))
        .map(|(_, tail)| tail.trim())
        .unwrap_or_else(|| query.trim());
    let lc = active.to_lowercase();
    const WH_CUES: &[&str] = &[
        "什么", "哪位", "哪个", "哪些", "哪版", "哪一版", "哪套", "哪项", "哪条", "哪份", "谁",
        "what", "which", "who",
    ];
    if !WH_CUES.iter().any(|w| lc.contains(w)) {
        return RelationalQueryIntent::default();
    }

    let mut intent = RelationalQueryIntent::default();
    const BRIDGE_CUES: &[&str] = &[
        "通过哪个", "通过什么", "通过哪", "共同关联", "共同项目", "如何关联", "怎么关联",
        "共同负责", "共同依赖", "connected through", "bridged by",
    ];
    if BRIDGE_CUES.iter().any(|c| lc.contains(c))
        || (lc.contains("关联") && (lc.contains("通过") || lc.contains("之间")))
    {
        intent.bridge_intent = true;
        if ["项目", "工程", "系统", "计划"].iter().any(|k| lc.contains(k)) {
            intent.target_kinds.push("project");
        } else if ["负责人", "谁", "哪位", "工程师", "同学"].iter().any(|k| lc.contains(k)) {
            intent.target_kinds.push("person");
        } else if ["基础设施", "底层", "集群", "专线", "平台"].iter().any(|k| lc.contains(k)) {
            intent.target_kinds.push("topic");
        }
    }

    const DEPENDS_CUES: &[&str] = &[
        "依赖什么", "依赖哪", "最终依赖", "底层依赖", "上游依赖", "下游依赖", "底层基础设施",
        "依赖的基础设施", "依赖的底层", "什么基础设施", "哪个基础设施", "什么服务", "哪个服务",
        "什么多活", "什么集群", "哪个集群", "什么平台", "depends on", "what infrastructure",
        "what service", "which service",
    ];
    if DEPENDS_CUES.iter().any(|c| lc.contains(c)) {
        intent.target_relations.push("depends_on");
        for k in ["topic", "project"] {
            if !intent.target_kinds.contains(&k) {
                intent.target_kinds.push(k);
            }
        }
    }

    const BELONGS_CUES: &[&str] = &[
        "隶属哪", "隶属于", "所属项目", "所属部门", "所属专项", "所属计划", "归属哪",
        "属于哪个", "属于什么", "最终归属", "最终属于", "哪个大项目", "哪个专项", "哪个计划",
        "belongs to", "which program", "which project",
    ];
    if !intent.bridge_intent && BELONGS_CUES.iter().any(|c| lc.contains(c)) {
        intent.target_relations.push("belongs_to");
        for k in ["project", "topic"] {
            if !intent.target_kinds.contains(&k) {
                intent.target_kinds.push(k);
            }
        }
    }

    const OWNER_CUES: &[&str] = &[
        "哪位总负责人", "总负责人", "哪位负责人", "谁负责", "谁主导", "谁牵头", "负责人是谁",
        "谁是总负责人", "主责人", "牵头人", "由谁负责", "由谁主导", "由哪位", "向上关联",
        "向上追溯", "追溯到哪位", "关联哪位负责人", "关联哪位", "关联谁", "who owns", "who leads",
        "who is the lead", "who is responsible",
    ];
    if intent.target_relations.is_empty() && OWNER_CUES.iter().any(|c| lc.contains(c)) {
        intent.target_relations.push("owner");
        if !intent.target_kinds.contains(&"person") {
            intent.target_kinds.push("person");
        }
    }

    const BLOCKS_CUES: &[&str] = &[
        "被什么阻塞", "被什么卡住", "被哪个阻塞", "被谁阻塞", "什么卡点", "什么瓶颈",
        "卡在什么", "卡在哪里", "由什么引起", "什么导致", "blocked by", "what blocks",
    ];
    if !intent.bridge_intent && BLOCKS_CUES.iter().any(|c| lc.contains(c)) {
        intent.target_relations.push("blocks");
    }

    const GOVERNS_CUES: &[&str] = &[
        "什么制度", "哪个制度", "什么规范", "哪个规范", "什么规则", "哪个规则", "什么标准",
        "哪个标准", "受什么约束", "依据什么标准", "适用什么规则", "适用哪版", "采用哪版",
        "执行哪版", "适用哪套", "哪版规范", "哪版规则", "哪版制度", "哪版标准", "规范约束",
        "什么sop", "governed by", "what policy", "which policy", "which version", "which rule",
        "which standard",
    ];
    if !intent.bridge_intent && GOVERNS_CUES.iter().any(|c| lc.contains(c)) {
        intent.target_relations.push("governs");
    }

    if !intent.bridge_intent
        && intent.target_relations.is_empty()
        && crate::kb_context::intel::query_has_commitment_intent(active)
    {
        intent.commitment_intent = true;
    }

    intent
}

/// Computes principled Rank-1 promotion scores for grounded relational/bridge answer nodes when
/// the user explicitly asks a wh-relational question (e.g. `"X依赖什么基础设施？"`,
/// `"X关联哪位负责人？"`, `"A和B通过哪个核心项目关联？"`, `"张伟答应了哪些还没完成的事"`).
/// Strictly excludes explicitly named anchor entities already mentioned verbatim in the query
/// and is a no-op on non-relational queries.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_relational_target_promotions(
    query: &str,
    visited: &BTreeMap<String, usize>,
    edges: &[StoredKbEdge],
    edge_temporal_meta: Option<&BTreeMap<String, BiTemporalEdgeMeta>>,
    nodes: &BTreeMap<String, SpreadingNodeView<'_>>,
    spreading: &SpreadingOutput,
    ref_now_ms: i64,
    explicit_period: bool,
    query_period_ms: Option<(i64, i64)>,
) -> BTreeMap<String, f64> {
    let intent = detect_relational_query_intent(query);
    if !intent.bridge_intent && intent.target_relations.is_empty() && !intent.commitment_intent {
        return BTreeMap::new();
    }
    let edge_bt_mult = |edge_id: &str| -> f64 {
        edge_temporal_meta
            .and_then(|m| m.get(edge_id))
            .map(|meta| {
                bitemporal_edge_multiplier(
                    meta.valid_from_ms,
                    meta.valid_until_ms,
                    meta.superseded_by_edge_id.as_deref(),
                    meta.confidence,
                    ref_now_ms,
                    explicit_period,
                    query_period_ms,
                )
            })
            .unwrap_or(1.0)
    };
    let q_lc = query.trim().to_lowercase();
    let is_named_anchor = |n: &SpreadingNodeView<'_>| -> bool {
        let t_lc = n.title.trim().to_lowercase();
        if t_lc.chars().count() >= 2 && contains_exact_phrase(&q_lc, &t_lc) {
            return true;
        }
        let has_paren = n.title.contains('(') || n.title.contains('（') || n.title.contains('即');
        if has_paren {
            let bilingual = dedup_resolver::extract_bilingual_aliases(n.title, n.aliases);
            return bilingual.iter().any(|al| {
                let al_lc = al.trim().to_lowercase();
                al_lc.chars().count() >= 2 && contains_exact_phrase(&q_lc, &al_lc)
            });
        }
        n.aliases.iter().any(|al| {
            let al_lc = al.trim().to_lowercase();
            al_lc.chars().count() >= 2 && contains_exact_phrase(&q_lc, &al_lc)
        })
    };

    let mut scores: BTreeMap<String, f64> = BTreeMap::new();

    // 1. Multi-seed bridge answer promotion (`"A 和 B 通过哪个核心项目关联？"`)
    if intent.bridge_intent {
        for id in &spreading.bridge_nodes {
            if !visited.contains_key(id) {
                continue;
            }
            let Some(nv) = nodes.get(id) else {
                continue;
            };
            if is_named_anchor(nv) {
                continue;
            }
            let kind_ok =
                intent.target_kinds.is_empty() || intent.target_kinds.contains(&nv.kind);
            if !kind_ok {
                continue;
            }
            let act = spreading.activation.get(id).copied().unwrap_or(0.0);
            let aff = spreading.neighbor_query_affinity.get(id).copied().unwrap_or(0.0);
            let sc = 2.0 + act + aff * 0.5;
            scores
                .entry(id.clone())
                .and_modify(|old| *old = old.max(sc))
                .or_insert(sc);
        }
    }

    // 2. Typed relation-hop endpoint promotion (`depends_on` / `belongs_to` terminal target / `owner` person)
    if !intent.target_relations.is_empty() {
        let has_outgoing_dep: BTreeSet<&str> = edges
            .iter()
            .filter(|e| {
                !e.deleted
                    && visited.contains_key(&e.from_id)
                    && visited.contains_key(&e.to_id)
                    && e.relation.eq_ignore_ascii_case("depends_on")
            })
            .map(|e| e.from_id.as_str())
            .collect();
        let has_outgoing_belongs: BTreeSet<&str> = edges
            .iter()
            .filter(|e| {
                !e.deleted
                    && visited.contains_key(&e.from_id)
                    && visited.contains_key(&e.to_id)
                    && matches!(
                        e.relation.trim().to_ascii_lowercase().as_str(),
                        "belongs_to" | "project" | "part_of" | "part_of_workstream"
                    )
            })
            .map(|e| e.from_id.as_str())
            .collect();
        for e in edges {
            if e.deleted || !visited.contains_key(&e.from_id) || !visited.contains_key(&e.to_id) {
                continue;
            }
            let rel = e.relation.trim().to_ascii_lowercase();
            let bt = edge_bt_mult(&e.id);
            if intent.target_relations.contains(&"depends_on")
                && matches!(rel.as_str(), "depends_on" | "feeds_into")
            {
                let target_id = if rel == "feeds_into" { &e.from_id } else { &e.to_id };
                if let Some(nv) = nodes.get(target_id)
                    && !is_named_anchor(nv)
                    && nv.kind != "person"
                    && (intent.target_kinds.is_empty() || intent.target_kinds.contains(&nv.kind))
                {
                    let act = spreading.activation.get(target_id).copied().unwrap_or(0.0);
                    let aff = spreading
                        .neighbor_query_affinity
                        .get(target_id)
                        .copied()
                        .unwrap_or(0.0);
                    let hop = visited.get(target_id).copied().unwrap_or(1);
                    let terminal_bonus = if !has_outgoing_dep.contains(target_id.as_str()) {
                        0.28 + 0.08 * (hop.min(3) as f64)
                    } else {
                        0.0
                    };
                    let sc = (1.6 + terminal_bonus) * bt + act + aff * 0.8;
                    scores
                        .entry(target_id.clone())
                        .and_modify(|old| *old = old.max(sc))
                        .or_insert(sc);
                }
            }
            if intent.target_relations.contains(&"belongs_to")
                && matches!(
                    rel.as_str(),
                    "belongs_to" | "project" | "part_of" | "part_of_workstream"
                )
            {
                let target_id = &e.to_id;
                if let Some(nv) = nodes.get(target_id)
                    && !is_named_anchor(nv)
                    && nv.kind != "person"
                    && (intent.target_kinds.is_empty() || intent.target_kinds.contains(&nv.kind))
                {
                    let act = spreading.activation.get(target_id).copied().unwrap_or(0.0);
                    let aff = spreading
                        .neighbor_query_affinity
                        .get(target_id)
                        .copied()
                        .unwrap_or(0.0);
                    let hop = visited.get(target_id).copied().unwrap_or(1);
                    let terminal_bonus = if !has_outgoing_belongs.contains(target_id.as_str()) {
                        0.28 + 0.08 * (hop.min(3) as f64)
                    } else {
                        0.0
                    };
                    let sc = (1.6 + terminal_bonus) * bt + act + aff * 0.8;
                    scores
                        .entry(target_id.clone())
                        .and_modify(|old| *old = old.max(sc))
                        .or_insert(sc);
                }
            }
            if intent.target_relations.contains(&"owner")
                && matches!(rel.as_str(), "owner" | "owned_by" | "assigned_to" | "lead")
            {
                for cand_id in [&e.from_id, &e.to_id] {
                    if let Some(nv) = nodes.get(cand_id)
                        && nv.kind == "person"
                        && !is_named_anchor(nv)
                    {
                        let act = spreading.activation.get(cand_id).copied().unwrap_or(0.0);
                        let aff = spreading
                            .neighbor_query_affinity
                            .get(cand_id)
                            .copied()
                            .unwrap_or(0.0);
                        let sc = 1.6 * bt + act + aff * 0.8;
                        scores
                            .entry(cand_id.clone())
                            .and_modify(|old| *old = old.max(sc))
                            .or_insert(sc);
                    }
                }
            }
            if intent.target_relations.contains(&"blocks")
                && matches!(rel.as_str(), "blocks" | "causes")
            {
                let blocker_id = &e.from_id;
                if let Some(nv) = nodes.get(blocker_id)
                    && !is_named_anchor(nv)
                {
                    let act = spreading.activation.get(blocker_id).copied().unwrap_or(0.0);
                    let aff = spreading
                        .neighbor_query_affinity
                        .get(blocker_id)
                        .copied()
                        .unwrap_or(0.0);
                    let sc = 1.7 * bt + act + aff * 0.8;
                    scores
                        .entry(blocker_id.clone())
                        .and_modify(|old| *old = old.max(sc))
                        .or_insert(sc);
                }
            }
            if intent.target_relations.contains(&"governs") && rel == "governs" {
                let policy_id = &e.from_id;
                if let Some(nv) = nodes.get(policy_id)
                    && !is_named_anchor(nv)
                {
                    let act = spreading.activation.get(policy_id).copied().unwrap_or(0.0);
                    let aff = spreading
                        .neighbor_query_affinity
                        .get(policy_id)
                        .copied()
                        .unwrap_or(0.0);
                    let sc = 1.7 * bt + act + aff * 0.8;
                    scores
                        .entry(policy_id.clone())
                        .and_modify(|old| *old = old.max(sc))
                        .or_insert(sc);
                }
            }
        }
    }

    // 3. Person -> Open-Commitment / Task promotion (`"张伟答应了哪些还没完成的事"`):
    //    Promote concrete open `task`/`todo` nodes first; fall back to `project`/`decision`
    //    only when no open `task`/`todo` node is linked to the named person.
    if intent.commitment_intent {
        let named_persons: BTreeSet<&str> = visited
            .keys()
            .filter_map(|id| {
                let nv = nodes.get(id)?;
                (nv.kind == "person" && is_named_anchor(nv)).then_some(id.as_str())
            })
            .collect();
        if !named_persons.is_empty() {
            let mut task_promos: BTreeMap<String, f64> = BTreeMap::new();
            let mut fallback_promos: BTreeMap<String, f64> = BTreeMap::new();
            for e in edges {
                if e.deleted || !visited.contains_key(&e.from_id) || !visited.contains_key(&e.to_id)
                {
                    continue;
                }
                let rel = e.relation.trim().to_ascii_lowercase();
                if !matches!(
                    rel.as_str(),
                    "assigned_to" | "owner" | "owned_by" | "work_action" | "participant"
                        | "participates_in" | "lead"
                ) {
                    continue;
                }
                let peer_id = if named_persons.contains(e.from_id.as_str()) {
                    &e.to_id
                } else if named_persons.contains(e.to_id.as_str()) {
                    &e.from_id
                } else {
                    continue;
                };
                if let Some(nv) = nodes.get(peer_id)
                    && !is_named_anchor(nv)
                    && !nv.title.contains("已完成")
                    && !nv.title.contains("已取消")
                {
                    let act = spreading.activation.get(peer_id).copied().unwrap_or(0.0);
                    let aff = spreading
                        .neighbor_query_affinity
                        .get(peer_id)
                        .copied()
                        .unwrap_or(0.0);
                    if matches!(nv.kind, "task" | "todo") {
                        let sc = 1.95 + act + aff * 0.5;
                        task_promos
                            .entry(peer_id.clone())
                            .and_modify(|old| *old = old.max(sc))
                            .or_insert(sc);
                    } else if matches!(nv.kind, "project" | "decision") {
                        let kind_boost = if nv.kind == "project" { 0.15 } else { 0.05 };
                        let sc = 1.5 + kind_boost + act + aff * 0.5;
                        fallback_promos
                            .entry(peer_id.clone())
                            .and_modify(|old| *old = old.max(sc))
                            .or_insert(sc);
                    }
                }
            }
            let chosen = if !task_promos.is_empty() {
                task_promos
            } else {
                fallback_promos
            };
            for (id, sc) in chosen {
                scores
                    .entry(id)
                    .and_modify(|old| *old = old.max(sc))
                    .or_insert(sc);
            }
        }
    }

    scores
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase6_relation_conductance_and_bitemporal_multiplier() {
        assert!(relation_conductance("supersedes") > relation_conductance("blocks"));
        assert!(relation_conductance("blocks") > relation_conductance("depends_on"));
        assert!(relation_conductance("depends_on") > relation_conductance("follows_up"));
        assert!(relation_conductance("governs") > relation_conductance("mentioned_in"));
        assert!(relation_conductance("part_of_workstream") > relation_conductance("part_of"));

        let now = MIN_VALID_WORK_MS + 90 * 86_400_000;
        let past = now - 30 * 86_400_000;
        let active = bitemporal_edge_multiplier(None, None, None, Some(0.9), now, false, None);
        let expired =
            bitemporal_edge_multiplier(None, Some(past), None, Some(0.9), now, false, None);
        let superseded = bitemporal_edge_multiplier(
            None,
            None,
            Some("edge-new"),
            Some(0.9),
            now,
            false,
            None,
        );
        let hist_expired =
            bitemporal_edge_multiplier(None, Some(past), None, Some(0.9), now, true, None);

        assert!((expired / active - 0.20).abs() < 1e-6);
        assert!((superseded / active - 0.20).abs() < 1e-6);
        assert!((hist_expired - active).abs() < 1e-6);
        assert!(
            bitemporal_edge_multiplier(None, None, None, Some(1.0), now, false, None)
                > bitemporal_edge_multiplier(None, None, None, Some(0.2), now, false, None)
        );

        // Point-in-time historical window boosts historically valid superseded edge over later active edge
        let p_start = past - 20 * 86_400_000;
        let p_end = past - 10 * 86_400_000;
        let hist_valid = bitemporal_edge_multiplier(
            Some(p_start - 5 * 86_400_000),
            Some(past),
            Some("edge-new"),
            Some(0.85),
            now,
            true,
            Some((p_start, p_end)),
        );
        let later_only = bitemporal_edge_multiplier(
            Some(now - 5 * 86_400_000),
            None,
            None,
            Some(0.95),
            now,
            true,
            Some((p_start, p_end)),
        );
        assert!(
            hist_valid > later_only * 4.0,
            "point-in-time historical edge ({hist_valid}) must decisively beat later-starting edge ({later_only})"
        );
        assert_eq!(
            detect_relational_query_intent("华东调账复核规范当前适用哪版规范约束？").target_relations,
            vec!["governs"]
        );
    }
}
