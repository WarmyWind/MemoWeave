//! Authenticated LAN Knowledge Base sync contracts (`mobile-kb-v1` + `mobile-kb-delta-v1`).
use memoweave_domain::DeviceId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const MOBILE_KB_FEATURE: &str = "mobile-kb-v1";
pub const MOBILE_KB_DELTA_FEATURE: &str = "mobile-kb-delta-v1";
pub const MAX_MOBILE_KB_NODES: usize = 250;
pub const MAX_MOBILE_KB_EDGES: usize = 500;
pub const MAX_MOBILE_KB_TIMELINE: usize = 120;
pub const MAX_MOBILE_ACTIVE_DATES: usize = 64;
const KB_SNAPSHOT_ETAG_DOMAIN: &[u8] = b"MemoWeave/MobileKbSnapshot/etag-v1\0";
const MAX_DELTA_CACHE_SCOPES: usize = 64;
const MAX_BASELINES_PER_SCOPE: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MobileKbDeltaMode {
    Full,
    Delta,
    NotModified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileKbNode {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub summary: String,
    pub tags: Vec<String>,
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub verified: bool,
    pub archived: bool,
    pub relation_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileKbEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub relation: String,
    pub relation_label: String,
    pub status: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileTimelineItem {
    pub id: String,
    pub entry_type: String,
    pub source_type: String,
    pub title: String,
    pub body: String,
    pub occurred_date: String,
    pub occurred_time: String,
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo_status: Option<String>,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MobileKbSnapshotData {
    pub profile_id: String,
    pub active_dates: Vec<String>,
    pub nodes: Vec<MobileKbNode>,
    pub edges: Vec<MobileKbEdge>,
    pub timeline_entries: Vec<MobileTimelineItem>,
    pub archived_count: u32,
    pub duplicate_suggestions_count: u32,
}

fn feed_u32(hasher: &mut Sha256, value: u32) {
    hasher.update(value.to_be_bytes());
}

fn feed_bool(hasher: &mut Sha256, value: bool) {
    hasher.update([u8::from(value)]);
}

fn feed_str(hasher: &mut Sha256, value: &str) {
    let bytes = value.as_bytes();
    feed_u32(hasher, bytes.len() as u32);
    hasher.update(bytes);
}

fn feed_opt_str(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(s) => {
            hasher.update([1u8]);
            feed_str(hasher, s);
        }
        None => hasher.update([0u8]),
    }
}

fn feed_str_list(hasher: &mut Sha256, items: &[String]) {
    feed_u32(hasher, items.len() as u32);
    for item in items {
        feed_str(hasher, item);
    }
}

impl MobileKbSnapshotData {
    /// Deterministic cross-language canonical SHA-256 ETag (`mobile-kb-etag-v1`).
    /// Independent of DB/query row order across nodes, edges, timeline items, and active dates.
    pub fn canonical_etag(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(KB_SNAPSHOT_ETAG_DOMAIN);
        feed_str(&mut hasher, &self.profile_id);
        feed_u32(&mut hasher, self.archived_count);
        feed_u32(&mut hasher, self.duplicate_suggestions_count);

        let mut dates: Vec<&str> = self.active_dates.iter().map(String::as_str).collect();
        dates.sort_unstable_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        feed_u32(&mut hasher, dates.len() as u32);
        for d in dates {
            feed_str(&mut hasher, d);
        }

        let mut nodes: Vec<&MobileKbNode> = self.nodes.iter().collect();
        nodes.sort_unstable_by(|a, b| a.id.as_bytes().cmp(b.id.as_bytes()));
        feed_u32(&mut hasher, nodes.len() as u32);
        for n in nodes {
            feed_str(&mut hasher, &n.id);
            feed_str(&mut hasher, &n.kind);
            feed_str(&mut hasher, &n.label);
            feed_str(&mut hasher, &n.summary);
            feed_str_list(&mut hasher, &n.tags);
            feed_str_list(&mut hasher, &n.aliases);
            feed_opt_str(&mut hasher, n.project_id.as_deref());
            feed_opt_str(&mut hasher, n.role.as_deref());
            feed_bool(&mut hasher, n.verified);
            feed_bool(&mut hasher, n.archived);
            feed_u32(&mut hasher, n.relation_count);
        }

        let mut edges: Vec<&MobileKbEdge> = self.edges.iter().collect();
        edges.sort_unstable_by(|a, b| a.id.as_bytes().cmp(b.id.as_bytes()));
        feed_u32(&mut hasher, edges.len() as u32);
        for e in edges {
            feed_str(&mut hasher, &e.id);
            feed_str(&mut hasher, &e.from);
            feed_str(&mut hasher, &e.to);
            feed_str(&mut hasher, &e.relation);
            feed_str(&mut hasher, &e.relation_label);
            feed_str(&mut hasher, &e.status);
            feed_u32(&mut hasher, e.count);
        }

        let mut entries: Vec<&MobileTimelineItem> = self.timeline_entries.iter().collect();
        entries.sort_unstable_by(|a, b| a.id.as_bytes().cmp(b.id.as_bytes()));
        feed_u32(&mut hasher, entries.len() as u32);
        for t in entries {
            feed_str(&mut hasher, &t.id);
            feed_str(&mut hasher, &t.entry_type);
            feed_str(&mut hasher, &t.source_type);
            feed_str(&mut hasher, &t.title);
            feed_str(&mut hasher, &t.body);
            feed_str(&mut hasher, &t.occurred_date);
            feed_str(&mut hasher, &t.occurred_time);
            feed_str_list(&mut hasher, &t.tags);
            feed_opt_str(&mut hasher, t.project_label.as_deref());
            feed_opt_str(&mut hasher, t.todo_status.as_deref());
            feed_bool(&mut hasher, t.archived);
        }

        format!("{:x}", hasher.finalize())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobileKbDeltaPayload {
    pub profile_id: String,
    pub mode: MobileKbDeltaMode,
    pub etag: String,
    pub base_etag: Option<String>,
    pub cursor: u64,
    pub active_dates: Vec<String>,
    pub upserted_nodes: Vec<MobileKbNode>,
    pub removed_node_ids: Vec<String>,
    pub upserted_edges: Vec<MobileKbEdge>,
    pub removed_edge_ids: Vec<String>,
    pub upserted_timeline: Vec<MobileTimelineItem>,
    pub removed_timeline_ids: Vec<String>,
    pub archived_count: u32,
    pub duplicate_suggestions_count: u32,
}

impl MobileKbDeltaPayload {
    pub fn full(snapshot: MobileKbSnapshotData, etag: String, cursor: u64) -> Self {
        Self {
            profile_id: snapshot.profile_id,
            mode: MobileKbDeltaMode::Full,
            etag,
            base_etag: None,
            cursor,
            active_dates: snapshot.active_dates,
            upserted_nodes: snapshot.nodes,
            removed_node_ids: Vec::new(),
            upserted_edges: snapshot.edges,
            removed_edge_ids: Vec::new(),
            upserted_timeline: snapshot.timeline_entries,
            removed_timeline_ids: Vec::new(),
            archived_count: snapshot.archived_count,
            duplicate_suggestions_count: snapshot.duplicate_suggestions_count,
        }
    }

    pub fn not_modified(
        profile_id: String,
        etag: String,
        cursor: u64,
        archived_count: u32,
        duplicate_suggestions_count: u32,
    ) -> Self {
        Self {
            profile_id,
            mode: MobileKbDeltaMode::NotModified,
            etag,
            base_etag: None,
            cursor,
            active_dates: Vec::new(),
            upserted_nodes: Vec::new(),
            removed_node_ids: Vec::new(),
            upserted_edges: Vec::new(),
            removed_edge_ids: Vec::new(),
            upserted_timeline: Vec::new(),
            removed_timeline_ids: Vec::new(),
            archived_count,
            duplicate_suggestions_count,
        }
    }
}

/// Computes the minimal incremental delta from `baseline` to `current`.
/// Falls back automatically to `NotModified` if ETags match, or `Full` if profiles differ
/// or the delta would not shrink the payload compared to a full snapshot.
pub fn compute_kb_delta(
    baseline: &MobileKbSnapshotData,
    current: &MobileKbSnapshotData,
    base_etag: &str,
    current_etag: &str,
    cursor: u64,
) -> MobileKbDeltaPayload {
    if baseline.profile_id != current.profile_id {
        return MobileKbDeltaPayload::full(current.clone(), current_etag.to_owned(), cursor);
    }
    if base_etag == current_etag {
        return MobileKbDeltaPayload::not_modified(
            current.profile_id.clone(),
            current_etag.to_owned(),
            cursor,
            current.archived_count,
            current.duplicate_suggestions_count,
        );
    }

    let base_nodes: BTreeMap<&str, &MobileKbNode> =
        baseline.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let curr_node_ids: BTreeSet<&str> = current.nodes.iter().map(|n| n.id.as_str()).collect();
    let upserted_nodes: Vec<MobileKbNode> = current
        .nodes
        .iter()
        .filter(|n| base_nodes.get(n.id.as_str()).is_none_or(|prev| *prev != *n))
        .cloned()
        .collect();
    let removed_node_ids: Vec<String> = baseline
        .nodes
        .iter()
        .filter(|n| !curr_node_ids.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect();

    let base_edges: BTreeMap<&str, &MobileKbEdge> =
        baseline.edges.iter().map(|e| (e.id.as_str(), e)).collect();
    let curr_edge_ids: BTreeSet<&str> = current.edges.iter().map(|e| e.id.as_str()).collect();
    let upserted_edges: Vec<MobileKbEdge> = current
        .edges
        .iter()
        .filter(|e| base_edges.get(e.id.as_str()).is_none_or(|prev| *prev != *e))
        .cloned()
        .collect();
    let removed_edge_ids: Vec<String> = baseline
        .edges
        .iter()
        .filter(|e| !curr_edge_ids.contains(e.id.as_str()))
        .map(|e| e.id.clone())
        .collect();

    let base_tl: BTreeMap<&str, &MobileTimelineItem> = baseline
        .timeline_entries
        .iter()
        .map(|t| (t.id.as_str(), t))
        .collect();
    let curr_tl_ids: BTreeSet<&str> = current
        .timeline_entries
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    let upserted_timeline: Vec<MobileTimelineItem> = current
        .timeline_entries
        .iter()
        .filter(|t| base_tl.get(t.id.as_str()).is_none_or(|prev| *prev != *t))
        .cloned()
        .collect();
    let removed_timeline_ids: Vec<String> = baseline
        .timeline_entries
        .iter()
        .filter(|t| !curr_tl_ids.contains(t.id.as_str()))
        .map(|t| t.id.clone())
        .collect();

    let full_items = current.nodes.len() + current.edges.len() + current.timeline_entries.len();
    let delta_items = upserted_nodes.len()
        + removed_node_ids.len()
        + upserted_edges.len()
        + removed_edge_ids.len()
        + upserted_timeline.len()
        + removed_timeline_ids.len();

    if full_items > 0 && delta_items >= full_items {
        return MobileKbDeltaPayload::full(current.clone(), current_etag.to_owned(), cursor);
    }

    MobileKbDeltaPayload {
        profile_id: current.profile_id.clone(),
        mode: MobileKbDeltaMode::Delta,
        etag: current_etag.to_owned(),
        base_etag: Some(base_etag.to_owned()),
        cursor,
        active_dates: current.active_dates.clone(),
        upserted_nodes,
        removed_node_ids,
        upserted_edges,
        removed_edge_ids,
        upserted_timeline,
        removed_timeline_ids,
        archived_count: current.archived_count,
        duplicate_suggestions_count: current.duplicate_suggestions_count,
    }
}

/// Applies a received `MobileKbDeltaPayload` onto an optional local server baseline and
/// verifies that the reconstructed snapshot's canonical ETag matches `delta.etag`.
pub fn apply_kb_delta(
    baseline: Option<&MobileKbSnapshotData>,
    delta: &MobileKbDeltaPayload,
) -> Option<MobileKbSnapshotData> {
    match delta.mode {
        MobileKbDeltaMode::NotModified => {
            let base = baseline?;
            if base.profile_id != delta.profile_id || base.canonical_etag() != delta.etag {
                return None;
            }
            Some(base.clone())
        }
        MobileKbDeltaMode::Full => {
            let full = MobileKbSnapshotData {
                profile_id: delta.profile_id.clone(),
                active_dates: delta.active_dates.clone(),
                nodes: delta.upserted_nodes.clone(),
                edges: delta.upserted_edges.clone(),
                timeline_entries: delta.upserted_timeline.clone(),
                archived_count: delta.archived_count,
                duplicate_suggestions_count: delta.duplicate_suggestions_count,
            };
            (full.canonical_etag() == delta.etag).then_some(full)
        }
        MobileKbDeltaMode::Delta => {
            let base = baseline?;
            let expected_base = delta.base_etag.as_deref()?;
            if base.profile_id != delta.profile_id || base.canonical_etag() != expected_base {
                return None;
            }

            let removed_nodes: BTreeSet<&str> =
                delta.removed_node_ids.iter().map(String::as_str).collect();
            let mut node_map: BTreeMap<String, MobileKbNode> = base
                .nodes
                .iter()
                .filter(|n| !removed_nodes.contains(n.id.as_str()))
                .map(|n| (n.id.clone(), n.clone()))
                .collect();
            for n in &delta.upserted_nodes {
                node_map.insert(n.id.clone(), n.clone());
            }

            let removed_edges: BTreeSet<&str> =
                delta.removed_edge_ids.iter().map(String::as_str).collect();
            let mut edge_map: BTreeMap<String, MobileKbEdge> = base
                .edges
                .iter()
                .filter(|e| !removed_edges.contains(e.id.as_str()))
                .map(|e| (e.id.clone(), e.clone()))
                .collect();
            for e in &delta.upserted_edges {
                edge_map.insert(e.id.clone(), e.clone());
            }

            let removed_tl: BTreeSet<&str> = delta
                .removed_timeline_ids
                .iter()
                .map(String::as_str)
                .collect();
            let mut tl_map: BTreeMap<String, MobileTimelineItem> = base
                .timeline_entries
                .iter()
                .filter(|t| !removed_tl.contains(t.id.as_str()))
                .map(|t| (t.id.clone(), t.clone()))
                .collect();
            for t in &delta.upserted_timeline {
                tl_map.insert(t.id.clone(), t.clone());
            }

            let merged = MobileKbSnapshotData {
                profile_id: delta.profile_id.clone(),
                active_dates: delta.active_dates.clone(),
                nodes: node_map.into_values().collect(),
                edges: edge_map.into_values().collect(),
                timeline_entries: tl_map.into_values().collect(),
                archived_count: delta.archived_count,
                duplicate_suggestions_count: delta.duplicate_suggestions_count,
            };
            (merged.canonical_etag() == delta.etag).then_some(merged)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KbDeltaScopeKey {
    pub host_device_id: DeviceId,
    pub phone_device_id: DeviceId,
    pub month: Option<String>,
    pub date: Option<String>,
    pub query: Option<String>,
    pub archive_mode: Option<String>,
}

struct CachedScopeEntry {
    cursor: u64,
    last_access_seq: u64,
    baselines: Vec<(String, MobileKbSnapshotData)>,
}

/// Bounded in-memory baseline cache allowing `PrimarySession` to compute deterministic
/// `NotModified` / `Delta` / `Full` responses without requiring external storage schema changes.
#[derive(Default)]
pub struct KbDeltaCache {
    access_seq: u64,
    scopes: BTreeMap<KbDeltaScopeKey, CachedScopeEntry>,
}

impl KbDeltaCache {
    fn touch_seq(&mut self) -> u64 {
        self.access_seq = self.access_seq.saturating_add(1);
        self.access_seq
    }

    fn evict_if_full(&mut self) {
        while self.scopes.len() >= MAX_DELTA_CACHE_SCOPES {
            let Some(oldest_key) = self
                .scopes
                .iter()
                .min_by_key(|(_, entry)| entry.last_access_seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.scopes.remove(&oldest_key);
        }
    }

    pub fn record_snapshot(&mut self, key: KbDeltaScopeKey, snapshot: MobileKbSnapshotData) -> (String, u64) {
        let etag = snapshot.canonical_etag();
        let seq = self.touch_seq();
        if !self.scopes.contains_key(&key) {
            self.evict_if_full();
        }
        let entry = self.scopes.entry(key).or_insert_with(|| CachedScopeEntry {
            cursor: 0,
            last_access_seq: seq,
            baselines: Vec::new(),
        });
        entry.last_access_seq = seq;
        let same_as_latest = entry
            .baselines
            .last()
            .is_some_and(|(latest_etag, _)| latest_etag == &etag);
        if !same_as_latest || entry.cursor == 0 {
            entry.cursor = entry.cursor.saturating_add(1);
            entry.baselines.retain(|(existing_etag, _)| existing_etag != &etag);
            entry.baselines.push((etag.clone(), snapshot));
            while entry.baselines.len() > MAX_BASELINES_PER_SCOPE {
                entry.baselines.remove(0);
            }
        }
        (etag, entry.cursor)
    }

    pub fn negotiate_delta(
        &mut self,
        key: KbDeltaScopeKey,
        known_etag: Option<&str>,
        current: MobileKbSnapshotData,
    ) -> MobileKbDeltaPayload {
        let current_etag = current.canonical_etag();
        let baseline = known_etag.and_then(|wanted| {
            self.scopes.get(&key).and_then(|entry| {
                entry
                    .baselines
                    .iter()
                    .find(|(etag, _)| etag == wanted)
                    .map(|(_, snap)| snap.clone())
            })
        });
        let (recorded_etag, cursor) = self.record_snapshot(key, current.clone());
        debug_assert_eq!(recorded_etag, current_etag);

        if known_etag == Some(current_etag.as_str()) {
            return MobileKbDeltaPayload::not_modified(
                current.profile_id,
                current_etag,
                cursor,
                current.archived_count,
                current.duplicate_suggestions_count,
            );
        }

        if let (Some(base_etag), Some(base_snap)) = (known_etag, baseline.as_ref()) {
            return compute_kb_delta(base_snap, &current, base_etag, &current_etag, cursor);
        }

        MobileKbDeltaPayload::full(current, current_etag, cursor)
    }
}

pub fn valid_etag(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn valid_removed_ids(ids: &[String], max_items: usize, max_len: usize) -> bool {
    ids.len() <= max_items
        && ids.iter().all(|id| !id.trim().is_empty() && id.len() <= max_len)
        && ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
}

pub fn valid_profile_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 128
}

pub fn valid_active_dates(dates: &[String]) -> bool {
    dates.len() <= MAX_MOBILE_ACTIVE_DATES
        && dates.iter().all(|d| d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-')
}

pub fn valid_mobile_kb_nodes(nodes: &[MobileKbNode]) -> bool {
    nodes.len() <= MAX_MOBILE_KB_NODES
        && nodes.iter().all(|n| {
            !n.id.trim().is_empty()
                && n.id.len() <= 256
                && !n.kind.trim().is_empty()
                && n.kind.len() <= 32
                && !n.label.trim().is_empty()
                && n.label.len() <= 512
                && n.summary.len() <= 4096
                && n.tags.len() <= 32
                && n.tags.iter().all(|t| t.len() <= 64)
                && n.aliases.len() <= 32
                && n.aliases.iter().all(|a| a.len() <= 128)
                && n.project_id.as_ref().is_none_or(|p| p.len() <= 256)
                && n.role.as_ref().is_none_or(|r| r.len() <= 128)
        })
}

pub fn valid_mobile_kb_edges(edges: &[MobileKbEdge]) -> bool {
    edges.len() <= MAX_MOBILE_KB_EDGES
        && edges.iter().all(|e| {
            !e.id.trim().is_empty()
                && e.id.len() <= 256
                && !e.from.trim().is_empty()
                && e.from.len() <= 256
                && !e.to.trim().is_empty()
                && e.to.len() <= 256
                && !e.relation.trim().is_empty()
                && e.relation.len() <= 64
                && e.relation_label.len() <= 128
                && e.status.len() <= 64
        })
}

pub fn valid_mobile_timeline_items(items: &[MobileTimelineItem]) -> bool {
    items.len() <= MAX_MOBILE_KB_TIMELINE
        && items.iter().all(|t| {
            !t.id.trim().is_empty()
                && t.id.len() <= 128
                && !t.entry_type.trim().is_empty()
                && t.entry_type.len() <= 32
                && !t.source_type.trim().is_empty()
                && t.source_type.len() <= 32
                && !t.title.trim().is_empty()
                && t.title.len() <= 512
                && t.body.len() <= 8192
                && t.occurred_date.len() == 10
                && t.occurred_time.len() <= 16
                && t.tags.len() <= 32
                && t.tags.iter().all(|tag| tag.len() <= 64)
                && t.project_label.as_ref().is_none_or(|p| p.len() <= 256)
                && t.todo_status.as_ref().is_none_or(|s| s.len() <= 32)
        })
}

pub fn valid_mobile_kb_snapshot(data: &MobileKbSnapshotData) -> bool {
    valid_profile_id(&data.profile_id)
        && valid_active_dates(&data.active_dates)
        && valid_mobile_kb_nodes(&data.nodes)
        && valid_mobile_kb_edges(&data.edges)
        && valid_mobile_timeline_items(&data.timeline_entries)
}
