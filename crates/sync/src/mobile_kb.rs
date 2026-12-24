//! Authenticated LAN Knowledge Base sync contracts (`mobile-kb-v1`).
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const MOBILE_KB_FEATURE: &str = "mobile-kb-v1";
pub const MAX_MOBILE_KB_NODES: usize = 250;
pub const MAX_MOBILE_KB_EDGES: usize = 500;
pub const MAX_MOBILE_KB_TIMELINE: usize = 120;
pub const MAX_MOBILE_ACTIVE_DATES: usize = 64;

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
