//! LazyGraphRAG-style Cross-Document Candidate Pack Builder & Bi-Temporal Topology Diagnostics.
//!
//! Feeds Stage 2 of MemoWeave's Tier-2 Deep Weaving Engine (`kb_weave`) in pure Rust (`< 15ms` on
//! 10,000 nodes in release, `< 100ms` in debug) using flat CSR arrays & open-addressing hash tables:
//! 1. **Structural Isolation Diagnosis**: distinguishes true degree-0 islands and flat directory-star
//!    leaves (`part_of`/`belongs_to`/`observed_in`/`mentioned_in` only) from richly woven semantic nodes.
//! 2. **Louvain Community Detection** on flat CSR adjacency weighted by bi-temporal edge salience
//!    (decaying expired/superseded edges while boosting active causal/dependency/governance relations).
//! 3. **Zero-Per-Node-Alloc Sparse CSR Inverted Index + Optional Dense Embedding kNN**: discovers
//!    high-value cross-folder, cross-modal, cross-community, and isolated-anchor bridge candidates
//!    without ever performing `O(N^2)` pairwise comparisons.

use crate::hash_bytes;
use crate::hub_ranking::{
    HubEdgeInput, edge_bitemporal_multiplier, edge_salience_weight, is_edge_expired_or_superseded,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::OnceLock;
use std::time::Instant;

const MIN_VALID_WORK_MS: i64 = 946_684_800_000; // 2000-01-01T00:00:00Z
const MAX_TOKENS_PER_NODE: usize = 20;
const MAX_LABEL_TOKENS: usize = 10;
const MAX_META_TOKENS: usize = 16;
const MAX_SUMMARY_PREFIX_CHARS: usize = 64;
const HASH_SEED: u64 = 0x517c_c1b7_2722_0a95;
const MAX_POSTINGS_SCAN_PER_TERM: usize = 96;

/// Identity hasher for already-mixed `u64` keys (eliminates SipHash overhead).
#[derive(Default)]
struct IdentityU64Hasher(u64);

impl Hasher for IdentityU64Hasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        self.0 = hash_bytes(HASH_SEED, bytes);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = i;
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

type FastU64Map<V> = HashMap<u64, V, BuildHasherDefault<IdentityU64Hasher>>;
type FastU64Set = HashSet<u64, BuildHasherDefault<IdentityU64Hasher>>;

/// Flat open-addressing index from `&str` node IDs to dense `usize` indices (`0` = empty).
struct StrIndex {
    table: Vec<u32>,
    mask: usize,
}

impl StrIndex {
    fn build(nodes: &[&WeaveNodeInput]) -> Self {
        let cap = (nodes.len().saturating_mul(2)).next_power_of_two().max(16);
        let mask = cap - 1;
        let mut table = vec![0u32; cap];
        for (idx, n) in nodes.iter().enumerate() {
            let key = n.id.as_str();
            let mut slot = (hash_bytes(HASH_SEED, key.as_bytes()) as usize) & mask;
            loop {
                let cur = table[slot];
                if cur == 0 {
                    table[slot] = (idx + 1) as u32;
                    break;
                }
                if nodes[(cur - 1) as usize].id == key {
                    break;
                }
                slot = (slot + 1) & mask;
            }
        }
        Self { table, mask }
    }

    #[inline]
    fn get(&self, nodes: &[&WeaveNodeInput], key: &str) -> Option<usize> {
        let mut slot = (hash_bytes(HASH_SEED, key.as_bytes()) as usize) & self.mask;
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

/// Compact flat open-addressing `u64 -> u32` intern table (`val == 0` means empty, stores `id + 1`).
struct FlatU64Interner {
    keys: Vec<u64>,
    vals: Vec<u32>,
    mask: usize,
    len: usize,
}

impl FlatU64Interner {
    fn with_capacity(expected_items: usize) -> Self {
        let cap = (expected_items.saturating_mul(2)).next_power_of_two().max(64);
        Self {
            keys: vec![0u64; cap],
            vals: vec![0u32; cap],
            mask: cap - 1,
            len: 0,
        }
    }

    fn grow(&mut self) {
        let new_cap = self.keys.len() * 2;
        let new_mask = new_cap - 1;
        let mut nkeys = vec![0u64; new_cap];
        let mut nvals = vec![0u32; new_cap];
        for i in 0..self.keys.len() {
            let v = self.vals[i];
            if v != 0 {
                let k = self.keys[i];
                let mut slot = (k as usize) & new_mask;
                while nvals[slot] != 0 {
                    slot = (slot + 1) & new_mask;
                }
                nkeys[slot] = k;
                nvals[slot] = v;
            }
        }
        self.keys = nkeys;
        self.vals = nvals;
        self.mask = new_mask;
    }

    #[inline]
    fn intern(&mut self, key: u64) -> (u32, bool) {
        if (self.len + 1) * 10 >= self.keys.len() * 7 {
            self.grow();
        }
        let mut slot = (key as usize) & self.mask;
        loop {
            let v = self.vals[slot];
            if v == 0 {
                let id = self.len as u32;
                self.keys[slot] = key;
                self.vals[slot] = id + 1;
                self.len += 1;
                return (id, true);
            }
            if self.keys[slot] == key {
                return (v - 1, false);
            }
            slot = (slot + 1) & self.mask;
        }
    }

    #[inline]
    fn get(&self, key: u64) -> Option<u32> {
        let mut slot = (key as usize) & self.mask;
        loop {
            let v = self.vals[slot];
            if v == 0 {
                return None;
            }
            if self.keys[slot] == key {
                return Some(v - 1);
            }
            slot = (slot + 1) & self.mask;
        }
    }
}

const WEAVE_STOP_TERMS: &[&str] = &[
    "项目", "会议", "工作", "记录", "文档", "报告", "方案", "计划", "总结", "笔记", "通知", "资料",
    "问题", "任务", "进度", "今天", "明天", "昨天", "本周", "本月", "今年", "大家", "我们", "他们",
    "公司", "部门", "团队", "系统", "功能", "数据", "需求", "测试", "开发", "设计", "时间", "内容",
    "信息", "情况", "结果", "原因", "建议", "处理", "分析", "整理", "同步", "确认", "待办", "归档",
    "其他", "未知", "默认", "示例", "附件", "语音", "录音", "截图", "窗口", "备注", "路径", "修改",
    "历史", "阶段", "管理", "运营", "业务", "相关", "推进", "开展", "完成", "需要", "当前", "目前",
    "the", "and", "for", "with", "this", "that", "from", "have", "will", "note", "todo", "test",
    "doc", "file", "task", "work", "item", "user", "plan", "data", "info", "none", "null", "true",
    "false", "meeting", "project", "report", "update", "review", "status", "summary",
];

/// Open-addressing stop-hash set (`0` = empty) for branch-free O(1) stop-term rejection.
struct StopHashTable {
    keys: Vec<u64>,
    mask: usize,
}

impl StopHashTable {
    fn build() -> Self {
        let cap = (WEAVE_STOP_TERMS.len() * 4).next_power_of_two();
        let mask = cap - 1;
        let mut keys = vec![0u64; cap];
        for &term in WEAVE_STOP_TERMS {
            let h = hash_bytes(HASH_SEED, term.as_bytes()).max(1);
            let mut slot = (h as usize) & mask;
            while keys[slot] != 0 && keys[slot] != h {
                slot = (slot + 1) & mask;
            }
            keys[slot] = h;
        }
        Self { keys, mask }
    }

    #[inline]
    fn contains(&self, h: u64) -> bool {
        let key = h.max(1);
        let mut slot = (key as usize) & self.mask;
        loop {
            let cur = self.keys[slot];
            if cur == 0 {
                return false;
            }
            if cur == key {
                return true;
            }
            slot = (slot + 1) & self.mask;
        }
    }
}

fn stop_table() -> &'static StopHashTable {
    static TABLE: OnceLock<StopHashTable> = OnceLock::new();
    TABLE.get_or_init(StopHashTable::build)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct WeaveNodeInput {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub summary: String,
    /// Optional logical folder/cluster group key used to prioritize cross-folder bridges.
    #[serde(default)]
    pub folder_group: Option<String>,
    /// Optional source modality (`"document" | "voice" | "screen" | "meeting" | "note"`).
    #[serde(default)]
    pub modality: Option<String>,
    /// Optional existing workstream membership ID.
    #[serde(default)]
    pub workstream_id: Option<String>,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub is_historical: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Optional pre-normalized dense embedding vector (blended cleanly when available).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CandidatePackConfig {
    /// Maximum number of candidate packs emitted per run (default `24`).
    pub max_packs: usize,
    /// Maximum number of nodes per pack (default `12`, keeping LLM prompts bounded).
    pub max_nodes_per_pack: usize,
    /// Target cap of isolated/star-only anchor nodes per pack (default `4`).
    pub max_isolated_anchors_per_pack: usize,
    /// Minimum lexical/embedding similarity required to propose a candidate bridge (`0.0..=1.0`).
    pub min_similarity: f64,
    /// Reference timestamp in epoch milliseconds (`0` disables age decay).
    pub ref_now_ms: i64,
    pub prioritize_isolated: bool,
    pub prioritize_cross_folder: bool,
    pub prioritize_cross_modal: bool,
}

impl Default for CandidatePackConfig {
    fn default() -> Self {
        Self {
            max_packs: 24,
            max_nodes_per_pack: 12,
            max_isolated_anchors_per_pack: 6,
            min_similarity: 0.16,
            ref_now_ms: 0,
            prioritize_isolated: true,
            prioritize_cross_folder: true,
            prioritize_cross_modal: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CandidatePackKind {
    IsolatedAnchorBridge,
    CrossFolderBridge,
    CrossModalCluster,
    CommunityRefinement,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CandidateBridgePair {
    pub from_id: String,
    pub to_id: String,
    pub similarity: f64,
    pub cross_folder: bool,
    pub cross_modal: bool,
    pub cross_community: bool,
    #[serde(default)]
    pub shared_signals: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CrossDocCandidatePack {
    pub pack_id: String,
    pub pack_kind: CandidatePackKind,
    pub primary_community_id: Option<usize>,
    pub node_ids: Vec<String>,
    pub isolated_node_ids: Vec<String>,
    pub candidate_pairs: Vec<CandidateBridgePair>,
    pub priority_score: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct TopologyDiagnostics {
    pub active_node_count: usize,
    pub isolated_node_count: usize,
    pub star_only_node_count: usize,
    /// Fraction of active nodes that are either degree-0 or attached only via a single flat star edge.
    pub effective_isolation_ratio: f64,
    pub semantic_edge_count: usize,
    pub flat_edge_count: usize,
    pub expired_or_superseded_edge_count: usize,
    pub community_count: usize,
    pub modularity_q: f64,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WeaveTopologyPlan {
    pub packs: Vec<CrossDocCandidatePack>,
    pub diagnostics: TopologyDiagnostics,
}

/// Returns `true` for shallow directory-tree, raw attachment, or untyped lexical-mention edges
/// that do NOT capture cross-document causal, dependency, governance, or decision semantics.
pub fn is_flat_structural_relation(relation: &str) -> bool {
    matches!(
        relation.trim().to_ascii_lowercase().as_str(),
        "part_of"
            | "belongs_to"
            | "observed_in"
            | "evidence"
            | "mentioned_in"
            | "reference_for"
            | "archived_under"
            | "candidate_fact"
            | "historical_fact"
            | "version_candidate"
    )
}

#[inline]
fn is_han(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

#[inline]
fn emit_token_if_new(
    bytes: &[u8],
    weight: f32,
    cap: usize,
    stops: &StopHashTable,
    seen: &mut Vec<u64>,
    emit: &mut impl FnMut(u64, &[u8], f32),
) {
    if seen.len() >= cap || bytes.is_empty() {
        return;
    }
    let h = hash_bytes(HASH_SEED, bytes);
    if stops.contains(h) || seen.contains(&h) {
        return;
    }
    seen.push(h);
    emit(h, bytes, weight);
}

/// Zero-allocation token emitter: emits CJK bigrams, short entity phrases, Han+digit composite
/// identifiers (e.g. `专题02`), and ASCII words directly from `&str` byte slices.
fn scan_text_tokens(
    text: &str,
    max_chars: usize,
    cap: usize,
    weight_boost: bool,
    stops: &StopHashTable,
    seen: &mut Vec<u64>,
    emit: &mut impl FnMut(u64, &[u8], f32),
) {
    if text.is_empty() || seen.len() >= cap {
        return;
    }
    let w = if weight_boost { 1.45f32 } else { 1.0f32 };
    let bytes_all = text.as_bytes();
    let mut char_count = 0usize;
    let mut iter = text.char_indices().peekable();
    let mut ascii_buf = [0u8; 32];

    while let Some((idx, ch)) = iter.next() {
        char_count += 1;
        if char_count > max_chars || seen.len() >= cap {
            break;
        }
        if is_han(ch) {
            let run_start = idx;
            let mut prev2_pos = idx;
            let mut prev_pos = idx;
            let mut prev_end = idx + ch.len_utf8();
            let mut han_len = 1usize;
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if char_count >= max_chars || !is_han(next_ch) {
                    break;
                }
                iter.next();
                char_count += 1;
                let cur_end = next_idx + next_ch.len_utf8();
                emit_token_if_new(&bytes_all[prev_pos..cur_end], w, cap, stops, seen, emit);
                prev2_pos = prev_pos;
                prev_pos = next_idx;
                prev_end = cur_end;
                han_len += 1;
                if seen.len() >= cap {
                    break;
                }
            }
            if weight_boost && (2..=5).contains(&han_len) {
                emit_token_if_new(&bytes_all[run_start..prev_end], w * 1.2, cap, stops, seen, emit);
            }
            if let Some(&(d_start, d_ch)) = iter.peek()
                && d_ch.is_ascii_digit()
                && han_len >= 2
            {
                let mut d_end = d_start;
                let mut d_cnt = 0usize;
                while let Some(&(ni, nc)) = iter.peek() {
                    if !nc.is_ascii_digit() || d_cnt >= 4 || char_count >= max_chars {
                        break;
                    }
                    iter.next();
                    char_count += 1;
                    d_end = ni + nc.len_utf8();
                    d_cnt += 1;
                }
                if (1..=3).contains(&d_cnt) {
                    emit_token_if_new(&bytes_all[prev2_pos..d_end], w * 1.25, cap, stops, seen, emit);
                }
            }
        } else if ch.is_ascii_alphanumeric() {
            let mut nlen = 0usize;
            let mut has_alpha = ch.is_ascii_alphabetic();
            ascii_buf[nlen] = ch.to_ascii_lowercase() as u8;
            nlen += 1;
            while let Some(&(_, next_ch)) = iter.peek() {
                if char_count >= max_chars
                    || !(next_ch.is_ascii_alphanumeric() || matches!(next_ch, '_' | '-'))
                {
                    break;
                }
                iter.next();
                char_count += 1;
                if next_ch.is_ascii_alphabetic() {
                    has_alpha = true;
                }
                if nlen < ascii_buf.len() {
                    ascii_buf[nlen] = next_ch.to_ascii_lowercase() as u8;
                    nlen += 1;
                }
            }
            let mut s = 0usize;
            let mut e = nlen;
            while s < e && matches!(ascii_buf[s], b'_' | b'-') {
                s += 1;
            }
            while e > s && matches!(ascii_buf[e - 1], b'_' | b'-') {
                e -= 1;
            }
            if has_alpha && e - s >= 2 {
                emit_token_if_new(&ascii_buf[s..e], w * 1.15, cap, stops, seen, emit);
            }
        }
    }
}

fn scan_node_tokens(
    node: &WeaveNodeInput,
    stops: &StopHashTable,
    seen: &mut Vec<u64>,
    summary_cap: usize,
    mut emit: impl FnMut(u64, &[u8], f32),
) {
    seen.clear();
    // Reserve dedicated token slots for tags/aliases & summary so long titles never starve them.
    scan_text_tokens(&node.label, 64, MAX_LABEL_TOKENS, true, stops, seen, &mut emit);
    for alias in node.aliases.iter().take(4) {
        scan_text_tokens(alias, 36, MAX_META_TOKENS, true, stops, seen, &mut emit);
    }
    for tag in node.tags.iter().take(6) {
        if tag.contains("历史阶段") || tag == "工作区" || tag == "资料文档" || tag == "智能梳理" {
            continue;
        }
        scan_text_tokens(tag, 28, MAX_META_TOKENS, true, stops, seen, &mut emit);
    }
    if summary_cap > 0 && seen.len() < summary_cap {
        scan_text_tokens(
            &node.summary,
            MAX_SUMMARY_PREFIX_CHARS,
            summary_cap,
            false,
            stops,
            seen,
            &mut emit,
        );
    }
}

fn cosine_f32(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        na += xf * xf;
        nb += yf * yf;
    }
    if na <= 1e-12 || nb <= 1e-12 {
        0.0
    } else {
        (dot / (na.sqrt() * nb.sqrt())).clamp(0.0, 1.0)
    }
}

/// Flat CSR Louvain community detection (2 Vec allocations total, zero per-node Vecs).
fn detect_communities_csr(
    n: usize,
    active_nodes: &[&WeaveNodeInput],
    adj_offsets: &[usize],
    adj_nbrs: &[(usize, f64)],
    weighted_deg: &[f64],
    merged_edges: &[(usize, usize, f64)],
    total_edge_weight: f64,
) -> (Vec<usize>, usize, f64) {
    if n == 0 || total_edge_weight <= 1e-12 {
        return ((0..n).collect(), n, 0.0);
    }
    let two_m = 2.0 * total_edge_weight;
    let mut comm: Vec<usize> = (0..n).collect();
    let mut sigma_tot = weighted_deg.to_vec();
    let mut order: Vec<usize> = (0..n)
        .filter(|&i| adj_offsets[i] < adj_offsets[i + 1])
        .collect();
    order.sort_unstable_by(|&a, &b| {
        weighted_deg[b]
            .total_cmp(&weighted_deg[a])
            .then_with(|| active_nodes[a].id.cmp(&active_nodes[b].id))
    });

    let mut comm_w = vec![0.0f64; n];
    let mut comm_mark = vec![0u32; n];
    let mut stamp = 0u32;
    let mut touched: Vec<usize> = Vec::with_capacity(64);

    for _ in 0..4 {
        let mut moved = false;
        for &u in &order {
            let k_u = weighted_deg[u];
            let c_old = comm[u];
            sigma_tot[c_old] -= k_u;
            stamp = stamp.wrapping_add(1);
            touched.clear();
            comm_mark[c_old] = stamp;
            comm_w[c_old] = 0.0;
            touched.push(c_old);
            for &(v, w) in &adj_nbrs[adj_offsets[u]..adj_offsets[u + 1]] {
                let cv = comm[v];
                if comm_mark[cv] != stamp {
                    comm_mark[cv] = stamp;
                    comm_w[cv] = w;
                    touched.push(cv);
                } else {
                    comm_w[cv] += w;
                }
            }
            let old_sc = comm_w[c_old] - (k_u * sigma_tot[c_old]) / two_m;
            let mut best_c = c_old;
            let mut best_sc = old_sc;
            for &c in &touched {
                let sc = comm_w[c] - (k_u * sigma_tot[c]) / two_m;
                if sc > best_sc + 1e-12
                    || ((sc - best_sc).abs() <= 1e-12
                        && c != c_old
                        && best_c != c_old
                        && c < best_c)
                {
                    best_sc = sc;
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
    let k_comms = next_cid;
    let mut comm_internal = vec![0.0f64; k_comms];
    let mut comm_total_deg = vec![0.0f64; k_comms];
    for i in 0..n {
        comm_total_deg[comm[i]] += weighted_deg[i];
    }
    for &(u, v, w) in merged_edges {
        if comm[u] == comm[v] {
            comm_internal[comm[u]] += w;
        }
    }
    let mut q = 0.0f64;
    for c in 0..k_comms {
        let e_cc = (2.0 * comm_internal[c]) / two_m;
        let a_c = comm_total_deg[c] / two_m;
        q += e_cc - a_c * a_c;
    }
    (comm, k_comms, q.clamp(-0.5, 1.0))
}

fn node_recency_boost(node: &WeaveNodeInput, ref_now_ms: i64) -> f64 {
    if node.is_historical {
        return 0.45;
    }
    if ref_now_ms >= MIN_VALID_WORK_MS && node.updated_ms >= MIN_VALID_WORK_MS {
        let age_days = (ref_now_ms.saturating_sub(node.updated_ms) as f64) / 86_400_000.0;
        0.55 + 0.95 * (-age_days.max(0.0) / 45.0).exp()
    } else {
        1.0
    }
}

#[inline]
fn pack_pair_u64(u: usize, v: usize) -> u64 {
    let (a, b) = if u < v { (u as u64, v as u64) } else { (v as u64, u as u64) };
    (a << 32) | (b & 0xFFFF_FFFF)
}

/// Builds bounded, high-leverage Cross-Document Candidate Packs targeting isolated nodes,
/// directory-star leaves, cross-folder bridges, and cross-modal clusters for Stage 2 LLM weaving.
pub fn build_cross_doc_candidate_packs(
    nodes: &[WeaveNodeInput],
    edges: &[HubEdgeInput],
    cfg: &CandidatePackConfig,
) -> WeaveTopologyPlan {
    let started = Instant::now();
    let active_nodes: Vec<&WeaveNodeInput> = nodes.iter().filter(|n| !n.archived).collect();
    let n = active_nodes.len();
    if n == 0 || cfg.max_packs == 0 || cfg.max_nodes_per_pack < 2 {
        return WeaveTopologyPlan {
            packs: Vec::new(),
            diagnostics: TopologyDiagnostics {
                active_node_count: n,
                elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
                ..Default::default()
            },
        };
    }

    let id_index = StrIndex::build(&active_nodes);

    // 1. Scan edges into flat CSR adjacency (zero per-node Vecs, zero BTreeMap).
    let mut active_deg = vec![0usize; n];
    let mut semantic_deg = vec![0usize; n];
    let mut raw_edges: Vec<(usize, usize, f64)> = Vec::with_capacity(edges.len());
    let mut existing_semantic_pairs: FastU64Set =
        HashSet::with_capacity_and_hasher(edges.len() / 2 + 16, BuildHasherDefault::default());
    let mut semantic_edge_count = 0usize;
    let mut flat_edge_count = 0usize;
    let mut expired_or_superseded_edge_count = 0usize;

    let mut cache: [(&str, usize); 2] = [("", 0), ("", 0)];
    let mut cache_len = 0usize;

    for e in edges {
        let from_s = e.from.as_str();
        let u = if cache_len > 0 && cache[0].0 == from_s {
            cache[0].1
        } else if cache_len > 1 && cache[1].0 == from_s {
            cache[1].1
        } else {
            let Some(found) = id_index.get(&active_nodes, from_s) else {
                continue;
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
            let Some(found) = id_index.get(&active_nodes, to_s) else {
                continue;
            };
            cache[1] = cache[0];
            cache[0] = (to_s, found);
            cache_len = (cache_len + 1).min(2);
            found
        };
        if u == v {
            continue;
        }
        let expired = is_edge_expired_or_superseded(e, cfg.ref_now_ms);
        if expired {
            expired_or_superseded_edge_count += 1;
        }
        let flat = is_flat_structural_relation(&e.relation);
        if !expired {
            active_deg[u] += 1;
            active_deg[v] += 1;
            if flat {
                flat_edge_count += 1;
                // Skip redundant same-folder parent-child directory-star edges (`belongs_to`/`part_of`)
                // when proposing cross-doc bridges so packs prioritize true cross-folder & cross-modal links.
                let same_folder = match (
                    active_nodes[u].folder_group.as_deref(),
                    active_nodes[v].folder_group.as_deref(),
                ) {
                    (Some(fa), Some(fb)) if !fa.is_empty() => fa == fb,
                    _ => false,
                };
                if same_folder
                    && matches!(
                        e.relation.trim().to_ascii_lowercase().as_str(),
                        "part_of" | "belongs_to" | "reference_for"
                    )
                {
                    existing_semantic_pairs.insert(pack_pair_u64(u, v));
                }
            } else {
                semantic_edge_count += 1;
                semantic_deg[u] += 1;
                semantic_deg[v] += 1;
                existing_semantic_pairs.insert(pack_pair_u64(u, v));
            }
        }
        let bitemp = edge_bitemporal_multiplier(e, cfg.ref_now_ms);
        let conf = e.confidence.map(|c| c.clamp(0.15, 1.0)).unwrap_or(1.0);
        let w = edge_salience_weight(&e.relation) * bitemp * conf;
        let (a, b) = if u < v { (u, v) } else { (v, u) };
        raw_edges.push((a, b, w));
    }

    raw_edges.sort_unstable_by(|x, y| x.0.cmp(&y.0).then_with(|| x.1.cmp(&y.1)));
    let mut merged_edges: Vec<(usize, usize, f64)> = Vec::with_capacity(raw_edges.len());
    let mut pair_deg = vec![0usize; n];
    for (a, b, w) in raw_edges {
        if let Some(last) = merged_edges.last_mut()
            && last.0 == a
            && last.1 == b
        {
            last.2 = last.2.max(w) + 0.25 * last.2.min(w);
        } else {
            merged_edges.push((a, b, w));
            pair_deg[a] += 1;
            pair_deg[b] += 1;
        }
    }

    let mut adj_offsets = vec![0usize; n + 1];
    for i in 0..n {
        adj_offsets[i + 1] = adj_offsets[i] + pair_deg[i];
    }
    let mut adj_nbrs = vec![(0usize, 0.0f64); adj_offsets[n]];
    let mut adj_cur = adj_offsets[..n].to_vec();
    let mut weighted_deg = vec![0.0f64; n];
    let mut total_edge_weight = 0.0f64;
    for &(u, v, w) in &merged_edges {
        adj_nbrs[adj_cur[u]] = (v, w);
        adj_cur[u] += 1;
        adj_nbrs[adj_cur[v]] = (u, w);
        adj_cur[v] += 1;
        weighted_deg[u] += w;
        weighted_deg[v] += w;
        total_edge_weight += w;
    }

    let mut is_isolated = vec![false; n];
    let mut is_star_only = vec![false; n];
    let mut isolated_node_count = 0usize;
    let mut star_only_node_count = 0usize;
    for i in 0..n {
        if active_deg[i] == 0 {
            is_isolated[i] = true;
            isolated_node_count += 1;
        } else if semantic_deg[i] == 0 && active_deg[i] <= 1 {
            is_star_only[i] = true;
            star_only_node_count += 1;
        }
    }
    let effective_isolation_ratio =
        ((isolated_node_count + star_only_node_count) as f64) / (n as f64);

    // 2. Fast flat-CSR Louvain communities on weighted bi-temporal graph.
    let (comm, community_count, modularity_q) = detect_communities_csr(
        n,
        &active_nodes,
        &adj_offsets,
        &adj_nbrs,
        &weighted_deg,
        &merged_edges,
        total_edge_weight,
    );

    // 3. Flat CSR inverted index: ZERO per-node Vecs, ZERO per-term Vecs, ZERO per-token Strings!
    let stops = stop_table();
    let mut interner = FlatU64Interner::with_capacity(n * 2);
    let mut term_df: Vec<u32> = Vec::with_capacity(n * 2);
    let mut node_term_offsets: Vec<u32> = Vec::with_capacity(n + 1);
    let mut flat_node_terms: Vec<(u32, f32)> = Vec::with_capacity(n * 10);
    let mut seen_buf: Vec<u64> = Vec::with_capacity(MAX_TOKENS_PER_NODE);
    let summary_cap = if n >= 2_000 { 12 } else { MAX_TOKENS_PER_NODE };

    node_term_offsets.push(0);
    for node in &active_nodes {
        scan_node_tokens(node, stops, &mut seen_buf, summary_cap, |h, _bytes, weight| {
            let (tid, is_new) = interner.intern(h);
            if is_new {
                term_df.push(1);
            } else {
                term_df[tid as usize] += 1;
            }
            flat_node_terms.push((tid, weight));
        });
        node_term_offsets.push(flat_node_terms.len() as u32);
    }

    let num_terms = term_df.len();
    let df_hard_drop = ((n * 55) / 100).max(512) as u32;
    let n_f = n as f64;
    let mut term_idf: Vec<f64> = vec![0.0; num_terms];
    let mut post_offsets: Vec<u32> = vec![0u32; num_terms + 1];
    for tid in 0..num_terms {
        let df = term_df[tid];
        if df >= 2 && df <= df_hard_drop {
            term_idf[tid] = ((n_f + 1.0) / (f64::from(df) + 1.0)).ln() + 1.0;
            post_offsets[tid + 1] = post_offsets[tid] + df;
        } else {
            post_offsets[tid + 1] = post_offsets[tid];
        }
    }
    let mut flat_postings: Vec<(u32, f32)> = vec![(0u32, 0.0f32); post_offsets[num_terms] as usize];
    let mut post_cur = post_offsets[..num_terms].to_vec();
    let mut node_norm = vec![0.0f64; n];
    for i in 0..n {
        let s = node_term_offsets[i] as usize;
        let e = node_term_offsets[i + 1] as usize;
        let mut sq = 0.0f64;
        for &(tid, w) in &flat_node_terms[s..e] {
            let t = tid as usize;
            let idf = term_idf[t];
            if idf > 0.0 {
                let tw = f64::from(w) * idf;
                sq += tw * tw;
                let p = post_cur[t] as usize;
                flat_postings[p] = (i as u32, w);
                post_cur[t] += 1;
            }
        }
        node_norm[i] = sq.sqrt();
    }

    // 4. Select top priority seed nodes (isolated + star-only + cross-modal + recent active hubs).
    let mut seed_scores: Vec<(usize, f64)> = Vec::with_capacity(n);
    for i in 0..n {
        if node_norm[i] <= 1e-9 && active_nodes[i].embedding.is_none() {
            continue;
        }
        let node = active_nodes[i];
        let mut s = node_recency_boost(node, cfg.ref_now_ms);
        if cfg.prioritize_isolated && is_isolated[i] {
            s += 2.60;
        } else if cfg.prioritize_isolated && is_star_only[i] {
            s += 1.95;
        } else if semantic_deg[i] == 0 {
            s += 1.10;
        }
        if cfg.prioritize_cross_modal
            && node
                .modality
                .as_deref()
                .is_some_and(|m| matches!(m, "voice" | "meeting" | "screen"))
        {
            s += 0.65;
        }
        if matches!(
            node.kind.as_str(),
            "project" | "decision" | "topic" | "workstream" | "event"
        ) {
            s += 0.45;
        }
        seed_scores.push((i, s));
    }
    seed_scores.sort_unstable_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| active_nodes[a.0].id.cmp(&active_nodes[b.0].id))
    });
    let seed_budget = (cfg.max_packs.saturating_mul(5)).clamp(24, 144).min(seed_scores.len());
    seed_scores.truncate(seed_budget);

    // 5. Dense stamped accumulator for zero-allocation sparse neighbor discovery!
    let mut acc_dot = vec![0.0f64; n];
    let mut acc_stamp = vec![0u32; n];
    let mut step = 0u32;
    let mut touched: Vec<usize> = Vec::with_capacity(256);

    #[derive(Clone)]
    struct RawBridge {
        u: usize,
        v: usize,
        sim: f64,
        score: f64,
        cross_folder: bool,
        cross_modal: bool,
        cross_community: bool,
    }
    let mut best_bridges: FastU64Map<RawBridge> =
        HashMap::with_capacity_and_hasher(seed_budget * 8, BuildHasherDefault::default());

    for &(u, _) in &seed_scores {
        step = step.wrapping_add(1);
        touched.clear();
        let norm_u = node_norm[u];
        if norm_u > 1e-9 {
            let ts = node_term_offsets[u] as usize;
            let te = node_term_offsets[u + 1] as usize;
            for &(tid, wu) in &flat_node_terms[ts..te] {
                let t = tid as usize;
                let idf = term_idf[t];
                if idf <= 0.0 {
                    continue;
                }
                let q_w = f64::from(wu) * idf * idf;
                let ps = post_offsets[t] as usize;
                let pe = post_offsets[t + 1] as usize;
                let plen = pe - ps;
                let stride = (plen / MAX_POSTINGS_SCAN_PER_TERM).max(1);
                let mut k = ps;
                let mut scanned = 0usize;
                while k < pe && scanned < MAX_POSTINGS_SCAN_PER_TERM {
                    let (v_u32, wv) = flat_postings[k];
                    k += stride;
                    scanned += 1;
                    let v = v_u32 as usize;
                    if v == u {
                        continue;
                    }
                    if acc_stamp[v] != step {
                        acc_stamp[v] = step;
                        acc_dot[v] = q_w * f64::from(wv);
                        touched.push(v);
                    } else {
                        acc_dot[v] += q_w * f64::from(wv);
                    }
                }
            }
        }

        if active_nodes[u].embedding.is_some() && touched.len() < 16 {
            for &(v, _) in seed_scores.iter().take(48) {
                if v != u && acc_stamp[v] != step && active_nodes[v].embedding.is_some() {
                    acc_stamp[v] = step;
                    acc_dot[v] = 0.0;
                    touched.push(v);
                }
            }
        }

        let mut local_top: Vec<RawBridge> = Vec::with_capacity(16);
        for &v in &touched {
            let pkey = pack_pair_u64(u, v);
            if existing_semantic_pairs.contains(&pkey) {
                continue;
            }
            let lex_sim = if norm_u > 1e-9 && node_norm[v] > 1e-9 {
                (acc_dot[v] / (norm_u * node_norm[v])).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let emb_sim = match (&active_nodes[u].embedding, &active_nodes[v].embedding) {
                (Some(ea), Some(eb)) => cosine_f32(ea, eb),
                _ => 0.0,
            };
            let sim = if emb_sim > 0.0 && lex_sim > 0.0 {
                (0.55 * emb_sim + 0.45 * lex_sim).max(emb_sim.max(lex_sim) * 0.85)
            } else {
                lex_sim.max(emb_sim)
            };
            if sim < cfg.min_similarity {
                continue;
            }
            let cross_folder = match (
                active_nodes[u].folder_group.as_deref(),
                active_nodes[v].folder_group.as_deref(),
            ) {
                (Some(fa), Some(fb)) if !fa.is_empty() && !fb.is_empty() => fa != fb,
                _ => false,
            };
            let cross_modal = match (
                active_nodes[u].modality.as_deref(),
                active_nodes[v].modality.as_deref(),
            ) {
                (Some(ma), Some(mb)) if !ma.is_empty() && !mb.is_empty() => ma != mb,
                _ => false,
            };
            let cross_community = comm[u] != comm[v];
            let mut score = sim;
            if cfg.prioritize_cross_folder && cross_folder {
                score *= 1.32;
            }
            if cfg.prioritize_cross_modal && cross_modal {
                score *= 1.28;
            }
            if cross_community {
                score *= 1.20;
            }
            if cfg.prioritize_isolated
                && (is_isolated[u] || is_star_only[u] || is_isolated[v] || is_star_only[v])
            {
                score *= 1.22;
            }
            let (pu, pv) = if u < v { (u, v) } else { (v, u) };
            local_top.push(RawBridge {
                u: pu,
                v: pv,
                sim,
                score,
                cross_folder,
                cross_modal,
                cross_community,
            });
        }
        local_top.sort_unstable_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.u.cmp(&b.u))
                .then_with(|| a.v.cmp(&b.v))
        });
        for br in local_top.into_iter().take(8) {
            let pkey = pack_pair_u64(br.u, br.v);
            best_bridges
                .entry(pkey)
                .and_modify(|prev| {
                    if br.score > prev.score {
                        *prev = br.clone();
                    }
                })
                .or_insert(br);
        }
    }

    let mut all_bridges: Vec<RawBridge> = best_bridges.into_values().collect();
    all_bridges.sort_unstable_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| active_nodes[a.u].id.cmp(&active_nodes[b.u].id))
            .then_with(|| active_nodes[a.v].id.cmp(&active_nodes[b.v].id))
    });

    // Compute readable shared distinctive tokens ONLY for the small winning set of pairs!
    let mut shared_signals_for = |u: usize, v: usize| -> Vec<String> {
        let mut map_u: FastU64Map<String> =
            HashMap::with_capacity_and_hasher(MAX_TOKENS_PER_NODE * 2, BuildHasherDefault::default());
        scan_node_tokens(active_nodes[u], stops, &mut seen_buf, summary_cap, |h, bytes, _| {
            if let Some(tid) = interner.get(h)
                && term_idf[tid as usize] > 0.0
                && let Ok(s) = std::str::from_utf8(bytes)
            {
                map_u.insert(h, s.to_owned());
            }
        });
        let mut shared: Vec<(f64, String)> = Vec::new();
        scan_node_tokens(active_nodes[v], stops, &mut seen_buf, summary_cap, |h, _, _| {
            if let Some(tok) = map_u.remove(&h)
                && let Some(tid) = interner.get(h)
            {
                shared.push((term_idf[tid as usize], tok));
            }
        });
        shared.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        shared.into_iter().take(4).map(|(_, s)| s).collect()
    };

    // 6. Assemble non-redundant, compact Cross-Document Candidate Packs (`<= cfg.max_nodes_per_pack`).
    let mut node_adj_bridges: HashMap<usize, Vec<usize>> = HashMap::new();
    for (b_idx, br) in all_bridges.iter().enumerate() {
        node_adj_bridges.entry(br.u).or_default().push(b_idx);
        node_adj_bridges.entry(br.v).or_default().push(b_idx);
    }

    let mut used_bridge = vec![false; all_bridges.len()];
    let mut node_pack_hits = vec![0usize; n];
    let mut packs: Vec<CrossDocCandidatePack> = Vec::new();

    for seed_bi in 0..all_bridges.len() {
        if packs.len() >= cfg.max_packs {
            break;
        }
        if used_bridge[seed_bi] {
            continue;
        }
        let sb = &all_bridges[seed_bi];
        if node_pack_hits[sb.u] >= 2 && node_pack_hits[sb.v] >= 2 {
            continue;
        }

        let mut members: Vec<usize> = vec![sb.u, sb.v];
        let mut member_set: BTreeSet<usize> = BTreeSet::from([sb.u, sb.v]);
        let mut pack_bridges: Vec<usize> = vec![seed_bi];
        used_bridge[seed_bi] = true;

        let mut iso_count = usize::from(is_isolated[sb.u] || is_star_only[sb.u])
            + usize::from(is_isolated[sb.v] || is_star_only[sb.v]);

        let mut frontier_cursor = 0usize;
        while frontier_cursor < members.len()
            && members.len() < cfg.max_nodes_per_pack
            && pack_bridges.len() < cfg.max_nodes_per_pack * 2
        {
            let cur = members[frontier_cursor];
            frontier_cursor += 1;
            if let Some(incident) = node_adj_bridges.get(&cur) {
                for &bi in incident {
                    if used_bridge[bi] {
                        continue;
                    }
                    let br = &all_bridges[bi];
                    let other = if br.u == cur { br.v } else { br.u };
                    if member_set.contains(&other) {
                        used_bridge[bi] = true;
                        pack_bridges.push(bi);
                        continue;
                    }
                    if members.len() >= cfg.max_nodes_per_pack {
                        continue;
                    }
                    let other_iso = is_isolated[other] || is_star_only[other];
                    if other_iso && iso_count >= cfg.max_isolated_anchors_per_pack {
                        continue;
                    }
                    used_bridge[bi] = true;
                    member_set.insert(other);
                    members.push(other);
                    if other_iso {
                        iso_count += 1;
                    }
                    pack_bridges.push(bi);
                }
            }
        }

        for &m in &members {
            node_pack_hits[m] += 1;
        }

        let mut isolated_node_ids: Vec<String> = members
            .iter()
            .copied()
            .filter(|&m| is_isolated[m] || is_star_only[m])
            .map(|m| active_nodes[m].id.clone())
            .collect();
        isolated_node_ids.sort();

        let mut cross_folder_cnt = 0usize;
        let mut cross_modal_cnt = 0usize;
        let mut score_sum = 0.0f64;
        let mut candidate_pairs: Vec<CandidateBridgePair> = Vec::with_capacity(pack_bridges.len());
        for bi in pack_bridges {
            let br = &all_bridges[bi];
            if br.cross_folder {
                cross_folder_cnt += 1;
            }
            if br.cross_modal {
                cross_modal_cnt += 1;
            }
            score_sum += br.score;
            candidate_pairs.push(CandidateBridgePair {
                from_id: active_nodes[br.u].id.clone(),
                to_id: active_nodes[br.v].id.clone(),
                similarity: br.sim,
                cross_folder: br.cross_folder,
                cross_modal: br.cross_modal,
                cross_community: br.cross_community,
                shared_signals: shared_signals_for(br.u, br.v),
            });
        }

        let pack_kind = if !isolated_node_ids.is_empty() {
            CandidatePackKind::IsolatedAnchorBridge
        } else if cross_modal_cnt > 0 {
            CandidatePackKind::CrossModalCluster
        } else if cross_folder_cnt > 0 {
            CandidatePackKind::CrossFolderBridge
        } else {
            CandidatePackKind::CommunityRefinement
        };

        let mut comm_freq: HashMap<usize, usize> = HashMap::new();
        for &m in &members {
            *comm_freq.entry(comm[m]).or_insert(0) += 1;
        }
        let primary_community_id = comm_freq
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(cid, _)| cid);

        let mut node_ids: Vec<String> = members
            .iter()
            .map(|&m| active_nodes[m].id.clone())
            .collect();
        node_ids.sort();
        let pack_seed = node_ids.join("|");
        let pack_id = format!("wpack-{:016x}", hash_bytes(HASH_SEED, pack_seed.as_bytes()));
        let priority_score = score_sum / (candidate_pairs.len().max(1) as f64)
            * (1.0 + 0.12 * (candidate_pairs.len().min(8) as f64))
            * (1.0 + 0.15 * (isolated_node_ids.len().min(4) as f64));

        packs.push(CrossDocCandidatePack {
            pack_id,
            pack_kind,
            primary_community_id,
            node_ids,
            isolated_node_ids,
            candidate_pairs,
            priority_score,
        });
    }

    packs.sort_by(|a, b| {
        b.priority_score
            .total_cmp(&a.priority_score)
            .then_with(|| a.pack_id.cmp(&b.pack_id))
    });

    WeaveTopologyPlan {
        packs,
        diagnostics: TopologyDiagnostics {
            active_node_count: n,
            isolated_node_count,
            star_only_node_count,
            effective_isolation_ratio,
            semantic_edge_count,
            flat_edge_count,
            expired_or_superseded_edge_count,
            community_count,
            modularity_q,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        },
    }
}
