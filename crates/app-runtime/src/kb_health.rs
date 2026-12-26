//! Read-only, fast (< 50 ms) Knowledge Base Health Report computation.
use crate::{
    audio_project_filing,
    desktop_root::DesktopRoot,
    kb_backlinks::{collect_search_terms, find_unlinked_mention_term},
    kb_store::KbStore,
    watched_folders,
};
use memoweave_desktop::{
    DesktopView, KbArchiveMode, KbGraphQuery, KbHealthDuplicateGroup, KbHealthHubBrief,
    KbHealthNodeBrief, KbHealthReport, UiError, error,
};
use memoweave_policy::Stage;
use std::collections::{BTreeMap, BTreeSet};

const MAX_ORPHAN_NODES: usize = 20;
const MAX_TOP_HUBS: usize = 10;
const MAX_DUPLICATE_GROUPS: usize = 20;
const MAX_SAMPLE_ENTITIES_FOR_MENTIONS: usize = 15;
const MAX_TIMELINE_SCAN_FOR_MENTIONS: usize = 150;
const MAX_NODE_SCAN_FOR_MENTIONS: usize = 200;

fn normalize_title_for_duplicate(title: &str) -> String {
    title
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '-' | '_' | '·' | '•' | '（' | '）' | '(' | ')' | '【' | '】' | '[' | ']' | '/' | '\\'
                )
        })
        .collect()
}

fn orphan_kind_priority(kind: &str) -> u8 {
    match kind {
        "project" => 0,
        "person" => 1,
        "document" => 2,
        "decision" => 3,
        _ => 4,
    }
}

/// Deterministic, transparent health score (`0..=100`):
/// - Starts at 100
/// - Orphan rate penalty: up to 35 pts (only when `total_nodes >= 2`)
/// - Duplicate title groups penalty: 6 pts each, capped at 25 pts
/// - Unlinked mention opportunities penalty: 1.5 pts each, capped at 20 pts
/// - Pending audio attributions penalty: 4 pts each, capped at 20 pts
pub(crate) fn compute_health_score(
    total_nodes: usize,
    orphan_rate: f32,
    duplicate_groups: usize,
    unlinked_opportunities: usize,
    pending_audio: usize,
) -> u8 {
    let orphan_penalty = if total_nodes >= 2 {
        (orphan_rate.clamp(0.0, 1.0) * 35.0).min(35.0)
    } else {
        0.0
    };
    let dup_penalty = (duplicate_groups as f32 * 6.0).min(25.0);
    let mention_penalty = (unlinked_opportunities as f32 * 1.5).min(20.0);
    let audio_penalty = (pending_audio as f32 * 4.0).min(20.0);
    let total_penalty = orphan_penalty + dup_penalty + mention_penalty + audio_penalty;
    (100.0 - total_penalty).round().clamp(0.0, 100.0) as u8
}

impl DesktopRoot {
    /// Computes a fast read-only Knowledge Base Health Report (`< 50 ms`).
    pub(crate) fn kb_get_health_report_impl(&self) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "请先在「设置 → 记忆与资料 → 工作记忆与备份清理」开启本机工作记忆。",
            ));
        }

        let kb = self.kb_store_ref();
        let merges = kb.list_merges()?;
        let archives = kb.list_archives().unwrap_or_default();
        let snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::Active,
            include_unverified: Some(true),
            ..Default::default()
        })?;

        let total_nodes = snap.nodes.len();
        let total_edges = snap.edges.len();
        let mut total_projects = 0usize;
        let mut total_documents = 0usize;
        let mut total_people = 0usize;

        for node in &snap.nodes {
            match node.kind.as_str() {
                "project" => total_projects += 1,
                "person" => total_people += 1,
                "document" => total_documents += 1,
                _ if node.id.starts_with("source:") => total_documents += 1,
                _ => {}
            }
        }

        // Degree map + adjacency set over active KG edges.
        let mut degree_map: BTreeMap<&str, usize> = BTreeMap::new();
        let mut adj_map: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for edge in &snap.edges {
            *degree_map.entry(edge.from.as_str()).or_insert(0) += 1;
            *degree_map.entry(edge.to.as_str()).or_insert(0) += 1;
            adj_map
                .entry(edge.from.as_str())
                .or_default()
                .insert(edge.to.as_str());
            adj_map
                .entry(edge.to.as_str())
                .or_default()
                .insert(edge.from.as_str());
        }

        // Active timeline entries (audio records count + fast mention scan corpus).
        let timeline_entries = kb.list_timeline_entries(false).unwrap_or_default();
        let active_timeline: Vec<_> = timeline_entries
            .into_iter()
            .filter(|e| {
                !e.deleted
                    && e.entry_type != "tombstone"
                    && !archives
                        .get(&("timeline".into(), e.id.to_string()))
                        .is_some_and(|a| a.archived)
            })
            .collect();
        let total_audio_records = active_timeline
            .iter()
            .filter(|e| e.entry_type == "voice" || e.source_type == "audio")
            .count();

        // Explicit timeline edges to exclude already-linked timeline entries from unlinked estimate.
        let mut linked_timeline_pairs: BTreeSet<(String, String)> = BTreeSet::new();
        for se in kb.list_edges(false).unwrap_or_default() {
            if let Some(tid) = se.from_id.strip_prefix("timeline:") {
                let target = KbStore::resolve_merge_target(&merges, &se.to_id);
                linked_timeline_pairs.insert((target, tid.to_owned()));
            } else if let Some(tid) = se.to_id.strip_prefix("timeline:") {
                let target = KbStore::resolve_merge_target(&merges, &se.from_id);
                linked_timeline_pairs.insert((target, tid.to_owned()));
            }
        }

        // Orphans & Top hubs
        let mut all_orphans: Vec<&memoweave_desktop::KbGraphNode> = Vec::new();
        let mut hubs: Vec<KbHealthHubBrief> = Vec::new();
        for node in &snap.nodes {
            let deg = degree_map.get(node.id.as_str()).copied().unwrap_or(0);
            if deg == 0 {
                all_orphans.push(node);
            } else {
                hubs.push(KbHealthHubBrief {
                    id: node.id.clone(),
                    title: node.label.clone(),
                    kind: node.kind.clone(),
                    degree: deg,
                });
            }
        }
        let orphan_count = all_orphans.len();
        let orphan_rate = if total_nodes == 0 {
            0.0
        } else {
            ((orphan_count as f32 / total_nodes as f32) * 1000.0).round() / 1000.0
        };
        all_orphans.sort_by(|a, b| {
            orphan_kind_priority(&a.kind)
                .cmp(&orphan_kind_priority(&b.kind))
                .then_with(|| a.label.cmp(&b.label))
                .then_with(|| a.id.cmp(&b.id))
        });
        let orphan_nodes: Vec<KbHealthNodeBrief> = all_orphans
            .into_iter()
            .take(MAX_ORPHAN_NODES)
            .map(|n| KbHealthNodeBrief {
                id: n.id.clone(),
                title: n.label.clone(),
                kind: n.kind.clone(),
            })
            .collect();

        hubs.sort_by(|a, b| {
            b.degree
                .cmp(&a.degree)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.id.cmp(&b.id))
        });
        hubs.truncate(MAX_TOP_HUBS);

        // Duplicate normalized title groups among active nodes.
        let mut title_buckets: BTreeMap<String, Vec<(&str, &str)>> = BTreeMap::new();
        for node in &snap.nodes {
            let norm = normalize_title_for_duplicate(&node.label);
            if norm.chars().count() < 2 {
                continue;
            }
            title_buckets
                .entry(norm)
                .or_default()
                .push((node.id.as_str(), node.label.as_str()));
        }
        let mut duplicate_title_groups: Vec<KbHealthDuplicateGroup> = title_buckets
            .into_iter()
            .filter(|(_, members)| members.len() >= 2)
            .map(|(normalized_title, members)| KbHealthDuplicateGroup {
                normalized_title,
                node_ids: members.iter().map(|(id, _)| (*id).to_owned()).collect(),
                titles: members.iter().map(|(_, title)| (*title).to_owned()).collect(),
            })
            .collect();
        duplicate_title_groups.sort_by(|a, b| {
            b.node_ids
                .len()
                .cmp(&a.node_ids.len())
                .then_with(|| a.normalized_title.cmp(&b.normalized_title))
        });
        duplicate_title_groups.truncate(MAX_DUPLICATE_GROUPS);

        // Fast bounded estimate of unlinked mention opportunities across top projects & people.
        let mut key_entities: Vec<&memoweave_desktop::KbGraphNode> = snap
            .nodes
            .iter()
            .filter(|n| matches!(n.kind.as_str(), "project" | "person"))
            .collect();
        key_entities.sort_by(|a, b| {
            let da = degree_map.get(a.id.as_str()).copied().unwrap_or(0);
            let db = degree_map.get(b.id.as_str()).copied().unwrap_or(0);
            db.cmp(&da)
                .then_with(|| (a.kind != "project").cmp(&(b.kind != "project")))
                .then_with(|| a.label.cmp(&b.label))
        });
        key_entities.truncate(MAX_SAMPLE_ENTITIES_FOR_MENTIONS);

        let mut unlinked_mention_opportunities = 0usize;
        if !key_entities.is_empty() {
            let tl_slice = &active_timeline[..active_timeline.len().min(MAX_TIMELINE_SCAN_FOR_MENTIONS)];
            let tl_texts: Vec<(String, Option<String>, Vec<String>, String)> = tl_slice
                .iter()
                .map(|e| {
                    (
                        e.id.to_string(),
                        e.project_id
                            .as_deref()
                            .map(|p| KbStore::resolve_merge_target(&merges, p)),
                        e.person_ids
                            .iter()
                            .map(|p| KbStore::resolve_merge_target(&merges, p))
                            .collect(),
                        format!("{}\n{}", e.title, e.body),
                    )
                })
                .collect();
            let node_slice = &snap.nodes[..snap.nodes.len().min(MAX_NODE_SCAN_FOR_MENTIONS)];
            let node_texts: Vec<(&str, String)> = node_slice
                .iter()
                .map(|n| (n.id.as_str(), format!("{}\n{}", n.label, n.summary)))
                .collect();

            for entity in key_entities {
                let terms = collect_search_terms(&entity.label, &entity.aliases);
                if terms.is_empty() {
                    continue;
                }
                for (eid_str, proj_id, person_ids, text) in &tl_texts {
                    if proj_id.as_deref() == Some(entity.id.as_str())
                        || person_ids.iter().any(|p| p == &entity.id)
                        || linked_timeline_pairs.contains(&(entity.id.clone(), eid_str.clone()))
                    {
                        continue;
                    }
                    if find_unlinked_mention_term(text, &terms).is_some() {
                        unlinked_mention_opportunities += 1;
                    }
                }
                let neighbors = adj_map.get(entity.id.as_str());
                for (other_id, text) in &node_texts {
                    if *other_id == entity.id.as_str()
                        || neighbors.is_some_and(|set| set.contains(*other_id))
                    {
                        continue;
                    }
                    if find_unlinked_mention_term(text, &terms).is_some() {
                        unlinked_mention_opportunities += 1;
                    }
                }
            }
        }

        let pending_audio_attributions =
            audio_project_filing::list_pending_attributions(kb).map_or(0, |v| v.len());
        let watched_folder_count = watched_folders::count_watched_folders(kb).unwrap_or(0);

        let health_score = compute_health_score(
            total_nodes,
            orphan_rate,
            duplicate_title_groups.len(),
            unlinked_mention_opportunities,
            pending_audio_attributions,
        );

        Ok(DesktopView::KbHealthReport {
            report: KbHealthReport {
                total_nodes,
                total_edges,
                total_projects,
                total_documents,
                total_people,
                total_audio_records,
                orphan_count,
                orphan_rate,
                orphan_nodes,
                top_hubs: hubs,
                unlinked_mention_opportunities,
                duplicate_title_groups,
                pending_audio_attributions,
                watched_folder_count,
                health_score,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kb_store::{StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms};
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};
    use memoweave_domain::{EntityId, RunId};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    #[test]
    fn health_report_computes_counts_orphans_hubs_duplicates_and_deterministic_score() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        let kb = root.kb_store_for_test();
        let ts = now_ms();
        for (id, kind, title, summary) in [
            ("p1", "project", "星河交付专项", "核心交付"),
            ("p2", "project", "星河 交付专项", "重复标题项目"),
            ("per1", "person", "周明远", "负责人"),
            ("doc1", "document", "架构设计方案", "星河交付专项一期文档"),
            ("orphan1", "note", "孤立灵感笔记", "暂未建立关联"),
        ] {
            kb.upsert_node(&StoredKbNode {
                id: id.into(),
                kind: kind.into(),
                title: title.into(),
                summary: summary.into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                verified: true,
                origin: "manual".into(),
                evidence_ids: vec![],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            })
            .unwrap();
        }
        kb.upsert_edge(&StoredKbEdge {
            id: "e1".into(),
            from_id: "per1".into(),
            to_id: "p1".into(),
            relation: "owner".into(),
            relation_label: "负责".into(),
            note: None,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
        kb.upsert_edge(&StoredKbEdge {
            id: "e2".into(),
            from_id: "doc1".into(),
            to_id: "p1".into(),
            relation: "belongs_to".into(),
            relation_label: "归属项目".into(),
            note: None,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: EntityId::new(),
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "站会录音".into(),
            body: "周明远确认了本周进度。".into(),
            occurred_date: "2026-12-20".into(),
            occurred_time: "09:30".into(),
            occurred_ms: ts,
            tags: vec!["语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: None,
            dedupe_key: None,
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        let started = std::time::Instant::now();
        let DesktopView::KbHealthReport { report } =
            ask(&root, DesktopAction::KbGetHealthReport {}).unwrap()
        else {
            panic!("expected KbHealthReport");
        };
        assert!(
            started.elapsed().as_millis() < 500,
            "health report should be fast"
        );
        assert_eq!(report.total_nodes, 5);
        assert_eq!(report.total_edges, 2);
        assert_eq!(report.total_projects, 2);
        assert_eq!(report.total_documents, 1);
        assert_eq!(report.total_people, 1);
        assert_eq!(report.total_audio_records, 1);
        assert_eq!(report.orphan_count, 2); // p2 & orphan1
        assert_eq!(report.orphan_nodes.len(), 2);
        assert_eq!(report.top_hubs[0].id, "p1");
        assert_eq!(report.top_hubs[0].degree, 2);
        assert_eq!(report.duplicate_title_groups.len(), 1);
        assert_eq!(report.duplicate_title_groups[0].node_ids.len(), 2);
        assert!(report.unlinked_mention_opportunities >= 1);
        assert_eq!(report.watched_folder_count, 0);
        assert!(report.health_score < 100);
        assert_eq!(
            report.health_score,
            compute_health_score(
                report.total_nodes,
                report.orphan_rate,
                report.duplicate_title_groups.len(),
                report.unlinked_mention_opportunities,
                report.pending_audio_attributions,
            )
        );
    }
}
