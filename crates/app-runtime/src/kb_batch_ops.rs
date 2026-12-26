//! Round 44A: Graph Multi-Select Batch Operations, Scoped Subgraph Reorganization & Graph-to-Chat Context Builder.
use crate::{
    desktop_root::{
        DesktopRoot,
        kb_curation::{detect_duplicate_groups, nodes_merge_conflict},
        kb_graph_ops::valid_kb_node_kind,
    },
    kb_index::extract_distinctive_terms,
    kb_store::{StoredKbEdge, StoredKbNode, StoredNodeOverride, now_ms, remove_node_index_tx},
    kb_undo::{BatchDeletedNode, KbUndoOp, upsert_edge_tx, upsert_node_tx, upsert_override_tx},
};
use memoweave_desktop::*;
use memoweave_domain::RunId;
use memoweave_policy::{Stage, UseScope};
use memoweave_storage::rusqlite;
use std::collections::{BTreeMap, BTreeSet};

const MAX_BATCH_IDS: usize = 200;
const MAX_CHAT_CONTEXT_NODES: usize = 60;
const MAX_CHAT_CONTEXT_CHARS: usize = 24_000;

fn kind_zh(kind: &str) -> &'static str {
    match kind {
        "project" => "项目",
        "topic" => "主题",
        "document" => "文档",
        "person" => "人物",
        "decision" => "决策",
        "task" => "任务",
        "note" => "笔记",
        "event" => "事件",
        "fact" => "事实",
        "audio" => "音频",
        "transcript" => "转写",
        "image" => "图片",
        "source" => "来源",
        _ => "节点",
    }
}

fn dedupe_ids(raw: &[String], cap: usize) -> Result<Vec<String>, UiError> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len().min(cap));
    for id in raw {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
            if out.len() > cap {
                return Err(error(
                    "invalid_request",
                    &format!("单次批量操作最多支持 {cap} 个图谱节点。"),
                ));
            }
        }
    }
    if out.is_empty() {
        return Err(error("invalid_request", "请至少选择 1 个有效的图谱节点。"));
    }
    Ok(out)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{prefix}…")
}

fn normalize_dup_title_key(label: &str) -> String {
    let stripped = label
        .trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '「' | '」' | '『' | '』' | '《' | '》' | '"' | '\'' | '“' | '”' | '[' | ']' | ' ' | '　'
            )
        });
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        if matches!(ch, ' ' | '　' | '\t' | '\r' | '\n' | '-' | '_' | '·' | '•') {
            continue;
        }
        for lc in ch.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn node_keep_rank(node: &KbGraphNode) -> (u8, u8, u8, usize, usize, u32) {
    (
        u8::from(node.verified),
        u8::from(node.entity.is_some()),
        u8::from(node.origin == "system"),
        node.summary.chars().count(),
        node.aliases.len(),
        node.evidence_count,
    )
}

fn is_generic_tag(tag: &str) -> bool {
    matches!(
        tag.trim(),
        "资料文档" | "文档" | "笔记" | "记录" | "待办" | "归档" | "未分类" | "导入"
    )
}

fn node_distinctive_terms(node: &KbGraphNode) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let mut text = node.label.clone();
    for a in &node.aliases {
        text.push(' ');
        text.push_str(a);
    }
    for t in &node.tags {
        if !is_generic_tag(t) {
            text.push(' ');
            text.push_str(t);
        }
    }
    let (bg, asc) = extract_distinctive_terms(&text);
    let mut terms: BTreeSet<String> = bg.into_iter().chain(asc).collect();
    let mut clean_tags = BTreeSet::new();
    for t in &node.tags {
        let tc = t.trim().to_lowercase();
        if tc.chars().count() >= 2 && !is_generic_tag(&tc) {
            clean_tags.insert(tc.clone());
            terms.insert(tc);
        }
    }
    // Extract contiguous title tokens (>= 3 chars) for strong title-stem overlap
    let mut title_stems = BTreeSet::new();
    let norm_label = node.label.trim().to_lowercase();
    for seg in norm_label.split(|c: char| {
        !c.is_alphanumeric() && !crate::kb_index::is_han(c)
    }) {
        if seg.chars().count() >= 3 {
            title_stems.insert(seg.to_owned());
        }
    }
    (terms, clean_tags, title_stems)
}

fn has_strong_title_substring(a: &str, b: &str) -> bool {
    let ca: Vec<char> = a.chars().filter(|c| c.is_alphanumeric() || crate::kb_index::is_han(*c)).collect();
    let cb: Vec<char> = b.chars().filter(|c| c.is_alphanumeric() || crate::kb_index::is_han(*c)).collect();
    if ca.len() < 4 || cb.len() < 4 {
        return false;
    }
    // Check for any shared 4-char window in both cleaned titles
    let mut windows = BTreeSet::new();
    for w in ca.windows(4) {
        let s: String = w.iter().collect();
        windows.insert(s);
    }
    for w in cb.windows(4) {
        let s: String = w.iter().collect();
        if windows.contains(&s) {
            return true;
        }
    }
    false
}

fn uf_find(parent: &mut [usize], x: usize) -> usize {
    if parent[x] == x {
        return x;
    }
    parent[x] = uf_find(parent, parent[x]);
    parent[x]
}

fn uf_union(parent: &mut [usize], a: usize, b: usize) {
    let ra = uf_find(parent, a);
    let rb = uf_find(parent, b);
    if ra != rb {
        parent[rb] = ra;
    }
}

fn uf_union_conflict_checked(
    parent: &mut [usize],
    a: usize,
    b: usize,
    nodes: &[KbGraphNode],
) -> bool {
    let ra = uf_find(parent, a);
    let rb = uf_find(parent, b);
    if ra == rb {
        return false;
    }
    let comp_a: Vec<usize> = (0..parent.len())
        .filter(|&k| uf_find(parent, k) == ra)
        .collect();
    let comp_b: Vec<usize> = (0..parent.len())
        .filter(|&k| uf_find(parent, k) == rb)
        .collect();
    for &u in &comp_a {
        for &v in &comp_b {
            if nodes_merge_conflict(&nodes[u], &nodes[v]) {
                return false;
            }
        }
    }
    parent[rb] = ra;
    true
}

impl DesktopRoot {
    /// Action 1: `kb_batch_delete_nodes` — atomic batch deletion of up to 200 nodes + incident edges,
    /// snapshotted as ONE atomic `kb_undo` entry for 1-click Ctrl+Z restore.
    pub(crate) fn kb_batch_delete_nodes_impl(&self, ids: &[String]) -> Result<DesktopView, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再修改知识图谱。",
            ));
        }
        let deduped = dedupe_ids(ids, MAX_BATCH_IDS)?;
        let snapshot = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let visible_labels: BTreeMap<String, String> = snapshot
            .nodes
            .iter()
            .map(|n| (n.id.clone(), n.label.clone()))
            .collect();
        let all_overrides = self.kb.list_overrides()?;
        let mut target_nodes: Vec<BatchDeletedNode> = Vec::new();
        let mut first_display_title: Option<String> = None;
        for nid in &deduped {
            let stored_opt = self.kb.get_node(nid)?;
            let is_active_stored = stored_opt.as_ref().is_some_and(|n| !n.deleted);
            if !visible_labels.contains_key(nid) && !is_active_stored {
                continue;
            }
            if first_display_title.is_none() {
                let title = all_overrides
                    .get(nid)
                    .and_then(|ov| ov.title.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        stored_opt
                            .as_ref()
                            .map(|n| n.title.trim())
                            .filter(|s| !s.is_empty())
                    })
                    .or_else(|| {
                        visible_labels
                            .get(nid)
                            .map(String::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or(nid.as_str());
                first_display_title = Some(title.to_owned());
            }
            let is_stored = stored_opt.is_some();
            let before_override = if is_stored {
                None
            } else {
                all_overrides.get(nid).cloned()
            };
            target_nodes.push(BatchDeletedNode {
                node_id: nid.clone(),
                is_stored,
                before_override,
            });
        }
        if target_nodes.is_empty() {
            return Err(error(
                "node_not_found",
                "未找到可删除的知识图谱节点，请刷新后重试。",
            ));
        }

        let target_set: BTreeSet<&str> =
            target_nodes.iter().map(|n| n.node_id.as_str()).collect();
        let stored_incident_edge_ids: Vec<String> = self
            .kb
            .list_edges(false)?
            .into_iter()
            .filter(|e| {
                target_set.contains(e.from_id.as_str()) || target_set.contains(e.to_id.as_str())
            })
            .map(|e| e.id)
            .collect();
        let visible_incident_edges = snapshot
            .edges
            .iter()
            .filter(|e| {
                target_set.contains(e.from.as_str()) || target_set.contains(e.to.as_str())
            })
            .count() as u32;
        let affected_nodes = target_nodes.len() as u32;
        let affected_edges = visible_incident_edges.max(stored_incident_edge_ids.len() as u32);

        let ts = now_ms();
        let payload_ids: Vec<&str> = target_nodes.iter().map(|n| n.node_id.as_str()).collect();
        self.kb.commit_kbg("kb_batch_delete_nodes", &payload_ids, |tx| {
            for item in &target_nodes {
                if item.is_stored {
                    tx.execute(
                        "UPDATE kbg_nodes SET deleted=1, updated_ms=?2 WHERE id=?1",
                        rusqlite::params![item.node_id, ts],
                    )?;
                } else {
                    tx.execute(
                        "INSERT INTO kbg_node_overrides(node_id,deleted,updated_ms) VALUES(?1,1,?2)
                         ON CONFLICT(node_id) DO UPDATE SET deleted=1, updated_ms=excluded.updated_ms",
                        rusqlite::params![item.node_id, ts],
                    )?;
                }
                remove_node_index_tx(tx, &item.node_id)?;
            }
            for eid in &stored_incident_edge_ids {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![eid, ts],
                )?;
            }
            Ok(serde_json::json!({
                "affected_nodes": affected_nodes,
                "affected_edges": affected_edges,
            }))
        })?;

        let undo_label = if affected_nodes == 1 {
            format!(
                "删除节点「{}」",
                first_display_title
                    .as_deref()
                    .unwrap_or_else(|| target_nodes[0].node_id.as_str())
            )
        } else {
            format!("批量删除 {affected_nodes} 个图谱节点")
        };
        self.record_kb_undo(
            undo_label,
            KbUndoOp::BatchDeleteNodes {
                nodes: target_nodes,
                incident_edge_ids: stored_incident_edge_ids,
            },
        );
        self.notify_topics_changed(&["data"]);
        Ok(DesktopView::KbBatchMutation {
            affected_nodes,
            affected_edges,
            message: format!(
                "已批量删除 {affected_nodes} 个图谱节点及 {affected_edges} 条关联连线（可 Ctrl+Z 一键恢复）。"
            ),
            project_id: None,
            project_title: None,
        })
    }

    /// Internal batch project grouping shared by `KbBatchGroupProject` and `KbReorganizeSelection(group_project)`.
    fn kb_batch_group_project_inner(
        &self,
        node_ids: &[String],
        project_id: Option<&str>,
        new_project_title: Option<&str>,
    ) -> Result<(u32, u32, String, String, bool), UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再修改知识图谱。",
            ));
        }
        let deduped = dedupe_ids(node_ids, MAX_BATCH_IDS)?;
        let snapshot = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let node_map: BTreeMap<String, KbGraphNode> = snapshot
            .nodes
            .iter()
            .cloned()
            .map(|n| (n.id.clone(), n))
            .collect();

        let ts = now_ms();
        let pid_clean = project_id.map(str::trim).filter(|s| !s.is_empty());
        let new_title_clean = new_project_title.map(str::trim).filter(|s| !s.is_empty());

        let (resolved_pid, resolved_title, new_project_node): (String, String, Option<StoredKbNode>) =
            if let Some(pid) = pid_clean {
                let target = node_map.get(pid).ok_or_else(|| {
                    error("node_not_found", "未找到指定的目标项目节点，请刷新后重试。")
                })?;
                (target.id.clone(), target.label.clone(), None)
            } else if let Some(title) = new_title_clean {
                if title.chars().count() > 160 || title.chars().any(char::is_control) {
                    return Err(error(
                        "invalid_node_title",
                        "新项目名称不能为空且不超过 160 字。",
                    ));
                }
                let id = format!("kb-node:{}", RunId::new());
                let stored = StoredKbNode {
                    id: id.clone(),
                    kind: "project".into(),
                    title: title.to_owned(),
                    summary: String::new(),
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
                };
                (id, title.to_owned(), Some(stored))
            } else {
                return Err(error("invalid_request", "请选择目标项目或填写新项目名称。"));
            };

        let member_ids: Vec<String> = deduped
            .into_iter()
            .filter(|id| id != &resolved_pid && node_map.contains_key(id))
            .collect();
        if member_ids.is_empty() && new_project_node.is_none() {
            return Err(error(
                "invalid_request",
                "所选节点中没有可归入该项目的其他有效节点。",
            ));
        }

        let mut already_linked: BTreeSet<String> = BTreeSet::new();
        for e in &snapshot.edges {
            if matches!(e.relation.as_str(), "belongs_to" | "project") {
                if e.to == resolved_pid {
                    already_linked.insert(e.from.clone());
                } else if e.from == resolved_pid {
                    already_linked.insert(e.to.clone());
                }
            }
        }
        for e in self.kb.list_edges(false)? {
            if matches!(e.relation.as_str(), "belongs_to" | "project") {
                if e.to_id == resolved_pid {
                    already_linked.insert(e.from_id);
                } else if e.from_id == resolved_pid {
                    already_linked.insert(e.to_id);
                }
            }
        }

        let all_overrides = self.kb.list_overrides()?;
        let mut edges_to_insert: Vec<StoredKbEdge> = Vec::new();
        let mut stored_updates: Vec<StoredKbNode> = Vec::new();
        let mut override_updates: Vec<StoredNodeOverride> = Vec::new();
        let mut undo_ops: Vec<KbUndoOp> = Vec::new();

        let created_new_project = new_project_node.is_some();
        if let Some(ref proj) = new_project_node {
            undo_ops.push(KbUndoOp::CreateNode {
                node: proj.clone(),
                project_edge: None,
            });
        }

        let mut affected_nodes = 0u32;
        for nid in &member_ids {
            let mut touched = false;
            if !already_linked.contains(nid) {
                let edge = StoredKbEdge {
                    id: format!("kb-edge:{}", RunId::new()),
                    from_id: nid.clone(),
                    to_id: resolved_pid.clone(),
                    relation: "belongs_to".into(),
                    relation_label: "归属项目".into(),
                    note: None,
                    origin: "manual".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts,
                    deleted: false,
                };
                undo_ops.push(KbUndoOp::CreateEdge { edge: edge.clone() });
                edges_to_insert.push(edge);
                touched = true;
            }
            let needs_project_field = node_map
                .get(nid)
                .is_some_and(|n| n.project_id.as_deref() != Some(resolved_pid.as_str()));
            if needs_project_field {
                if let Some(mut stored) = self.kb.get_node(nid)? {
                    let before = stored.clone();
                    stored.project_id = Some(resolved_pid.clone());
                    stored.updated_ms = ts;
                    undo_ops.push(KbUndoOp::UpdateStoredNode {
                        before,
                        after: stored.clone(),
                    });
                    stored_updates.push(stored);
                    touched = true;
                } else {
                    let before_ov = all_overrides.get(nid).cloned();
                    let mut ov = before_ov.clone().unwrap_or_else(|| StoredNodeOverride {
                        node_id: nid.clone(),
                        ..Default::default()
                    });
                    ov.project_id = Some(resolved_pid.clone());
                    ov.deleted = false;
                    ov.updated_ms = ts;
                    undo_ops.push(KbUndoOp::UpdateNodeOverride {
                        node_id: nid.clone(),
                        before: before_ov,
                        after: ov.clone(),
                    });
                    override_updates.push(ov);
                    touched = true;
                }
            }
            if touched {
                affected_nodes += 1;
            }
        }

        let created_edges = edges_to_insert.len() as u32;
        if !undo_ops.is_empty() {
            let commit_payload = (&resolved_pid, &member_ids, created_edges, created_new_project);
            self.kb
                .commit_kbg("kb_batch_group_project", &commit_payload, |tx| {
                    if let Some(ref proj) = new_project_node {
                        upsert_node_tx(tx, proj, ts)?;
                    }
                    for sn in &stored_updates {
                        upsert_node_tx(tx, sn, ts)?;
                    }
                    for ov in &override_updates {
                        upsert_override_tx(tx, ov, ts)?;
                    }
                    for edge in &edges_to_insert {
                        upsert_edge_tx(tx, edge, ts)?;
                    }
                    Ok(serde_json::json!({
                        "project_id": resolved_pid,
                        "affected_nodes": affected_nodes,
                        "created_edges": created_edges,
                    }))
                })?;

            self.record_kb_undo(
                format!("归入项目「{resolved_title}」"),
                KbUndoOp::Compound { ops: undo_ops },
            );
            self.notify_topics_changed(&["data"]);
        }

        Ok((
            affected_nodes,
            created_edges,
            resolved_pid,
            resolved_title,
            created_new_project,
        ))
    }

    /// Action 2: `kb_batch_group_project` — attach selected nodes to an existing or newly created project.
    pub(crate) fn kb_batch_group_project_impl(
        &self,
        node_ids: &[String],
        project_id: Option<&str>,
        new_project_title: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        let (affected_nodes, affected_edges, pid, ptitle, created_new) =
            self.kb_batch_group_project_inner(node_ids, project_id, new_project_title)?;
        let message = if created_new {
            format!(
                "已新建项目「{ptitle}」，并将 {affected_nodes} 个节点归入该项目（新增 {affected_edges} 条归属关系，可 Ctrl+Z 一键撤销）。"
            )
        } else if affected_nodes == 0 && affected_edges == 0 {
            format!("所选节点均已归入项目「{ptitle}」，无需重复关联。")
        } else {
            format!(
                "已将 {affected_nodes} 个节点归入项目「{ptitle}」，新增 {affected_edges} 条归属关系（可 Ctrl+Z 一键撤销）。"
            )
        };
        Ok(DesktopView::KbBatchMutation {
            affected_nodes,
            affected_edges,
            message,
            project_id: Some(pid),
            project_title: Some(ptitle),
        })
    }

    /// Action 3: `kb_reorganize_selection` — scoped reorganization (`auto_organize` | `reclassify` | `group_project`).
    pub(crate) fn kb_reorganize_selection_impl(
        &self,
        node_ids: &[String],
        mode: &str,
        target_kind: Option<&str>,
        target_project_id: Option<&str>,
        new_project_title: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再整理知识图谱。",
            ));
        }
        let norm_mode = match mode.trim().to_ascii_lowercase().as_str() {
            "" | "auto_organize" => "auto_organize",
            "reclassify" => "reclassify",
            "group_project" => "group_project",
            _ => {
                return Err(error(
                    "invalid_request",
                    "不支持的图谱整理模式（仅支持 auto_organize / reclassify / group_project）。",
                ));
            }
        };

        if norm_mode == "group_project" {
            let (updated_nodes, created_edges, pid, ptitle, created_new) =
                self.kb_batch_group_project_inner(node_ids, target_project_id, new_project_title)?;
            let summary = if created_new {
                format!(
                    "已新建项目「{ptitle}」，归入 {updated_nodes} 个节点并建立 {created_edges} 条归属关系。"
                )
            } else if updated_nodes == 0 && created_edges == 0 {
                format!("所选节点均已归入项目「{ptitle}」。")
            } else {
                format!(
                    "已将 {updated_nodes} 个节点归入项目「{ptitle}」，新增 {created_edges} 条归属关系。"
                )
            };
            return Ok(DesktopView::KbReorganizeResult {
                mode: "group_project".into(),
                merged_nodes: 0,
                updated_nodes,
                created_edges,
                project_id: Some(pid),
                project_title: Some(ptitle),
                summary,
            });
        }

        if norm_mode == "reclassify" {
            let kind = target_kind
                .map(|k| k.trim().to_ascii_lowercase())
                .filter(|k| valid_kb_node_kind(k))
                .ok_or_else(|| {
                    error(
                        "invalid_node_kind",
                        "请选择有效的目标节点类型（项目/主题/文档/人物/决策/任务等）。",
                    )
                })?;
            let deduped = dedupe_ids(node_ids, MAX_BATCH_IDS)?;
            let snapshot = self.kb_list_graph_impl(&KbGraphQuery {
                archive_mode: KbArchiveMode::All,
                include_unverified: Some(true),
                ..Default::default()
            })?;
            let node_map: BTreeMap<String, KbGraphNode> = snapshot
                .nodes
                .into_iter()
                .map(|n| (n.id.clone(), n))
                .collect();
            let all_overrides = self.kb.list_overrides()?;
            let ts = now_ms();

            let mut stored_updates: Vec<StoredKbNode> = Vec::new();
            let mut override_updates: Vec<StoredNodeOverride> = Vec::new();
            let mut undo_ops: Vec<KbUndoOp> = Vec::new();
            let mut valid_count = 0u32;

            for nid in &deduped {
                let Some(cur) = node_map.get(nid) else {
                    continue;
                };
                valid_count += 1;
                if cur.kind == kind {
                    continue;
                }
                if let Some(mut stored) = self.kb.get_node(nid)? {
                    let before = stored.clone();
                    stored.kind = kind.clone();
                    stored.updated_ms = ts;
                    undo_ops.push(KbUndoOp::UpdateStoredNode {
                        before,
                        after: stored.clone(),
                    });
                    stored_updates.push(stored);
                } else {
                    let before_ov = all_overrides.get(nid).cloned();
                    let mut ov = before_ov.clone().unwrap_or_else(|| StoredNodeOverride {
                        node_id: nid.clone(),
                        ..Default::default()
                    });
                    ov.kind = Some(kind.clone());
                    ov.deleted = false;
                    ov.updated_ms = ts;
                    undo_ops.push(KbUndoOp::UpdateNodeOverride {
                        node_id: nid.clone(),
                        before: before_ov,
                        after: ov.clone(),
                    });
                    override_updates.push(ov);
                }
            }
            if valid_count == 0 {
                return Err(error("node_not_found", "未找到可调整类型的知识图谱节点。"));
            }
            let updated_nodes = undo_ops.len() as u32;
            if !undo_ops.is_empty() {
                self.kb
                    .commit_kbg("kb_reorganize_reclassify", &(&kind, &deduped), |tx| {
                        for sn in &stored_updates {
                            upsert_node_tx(tx, sn, ts)?;
                        }
                        for ov in &override_updates {
                            upsert_override_tx(tx, ov, ts)?;
                        }
                        Ok(serde_json::json!({"updated_nodes": updated_nodes}))
                    })?;
                self.record_kb_undo(
                    format!("批量改类型为「{}」（{updated_nodes} 项）", kind_zh(&kind)),
                    KbUndoOp::Compound { ops: undo_ops },
                );
                self.notify_topics_changed(&["data"]);
            }
            let summary = if updated_nodes == 0 {
                format!("所选节点均已属于「{}」类型，无需变更。", kind_zh(&kind))
            } else {
                format!(
                    "已将 {updated_nodes} 个节点类型批量更新为「{}」（可 Ctrl+Z 一键撤销）。",
                    kind_zh(&kind)
                )
            };
            return Ok(DesktopView::KbReorganizeResult {
                mode: "reclassify".into(),
                merged_nodes: 0,
                updated_nodes,
                created_edges: 0,
                project_id: None,
                project_title: None,
                summary,
            });
        }

        // Mode: "auto_organize" (scoped strictly to the selected subgraph)
        let deduped = dedupe_ids(node_ids, MAX_BATCH_IDS)?;
        let initial_snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let initial_map: BTreeMap<String, KbGraphNode> = initial_snap
            .nodes
            .iter()
            .cloned()
            .map(|n| (n.id.clone(), n))
            .collect();
        let mut selected_ids: Vec<String> = deduped
            .into_iter()
            .filter(|id| initial_map.contains_key(id))
            .collect();
        if selected_ids.is_empty() {
            return Err(error("node_not_found", "未找到所选的知识图谱节点，请刷新后重试。"));
        }
        let initial_count = selected_ids.len() as u32;
        let selected_nodes_initial: Vec<KbGraphNode> = selected_ids
            .iter()
            .filter_map(|id| initial_map.get(id).cloned())
            .collect();

        let mut compound_ops: Vec<KbUndoOp> = Vec::new();
        let mut merged_nodes = 0u32;
        let mut updated_nodes = 0u32;
        let mut created_edges = 0u32;
        let mut result_project_id: Option<String> = None;
        let mut result_project_title: Option<String> = None;

        // Step A: Merge exact/normalized duplicate pairs strictly among selected_nodes
        let n_init = selected_nodes_initial.len();
        if n_init >= 2 {
            let mut parent: Vec<usize> = (0..n_init).collect();
            let id_to_idx: BTreeMap<&str, usize> = selected_nodes_initial
                .iter()
                .enumerate()
                .map(|(i, n)| (n.id.as_str(), i))
                .collect();

            // 1. Existing duplicate detector (handles person/project/topic aliases & short-vs-full names)
            for grp in detect_duplicate_groups(&selected_nodes_initial) {
                let idxs: Vec<usize> = grp
                    .member_ids
                    .iter()
                    .filter_map(|id| id_to_idx.get(id.as_str()).copied())
                    .collect();
                for w in idxs.windows(2) {
                    uf_union_conflict_checked(&mut parent, w[0], w[1], &selected_nodes_initial);
                }
            }
            // 2. Exact / normalized title matches for ANY identical node kind (incl. document/decision/task/note)
            let norm_keys: Vec<String> = selected_nodes_initial
                .iter()
                .map(|n| normalize_dup_title_key(&n.label))
                .collect();
            for i in 0..n_init {
                if norm_keys[i].chars().count() < 2 {
                    continue;
                }
                for j in (i + 1)..n_init {
                    if selected_nodes_initial[i].kind != selected_nodes_initial[j].kind {
                        continue;
                    }
                    if norm_keys[i] == norm_keys[j]
                        && !nodes_merge_conflict(
                            &selected_nodes_initial[i],
                            &selected_nodes_initial[j],
                        )
                    {
                        uf_union_conflict_checked(&mut parent, i, j, &selected_nodes_initial);
                    }
                }
            }

            let mut dup_clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for i in 0..n_init {
                let root = uf_find(&mut parent, i);
                dup_clusters.entry(root).or_default().push(i);
            }

            let mut remap: BTreeMap<String, String> = BTreeMap::new();
            for members in dup_clusters.into_values() {
                if members.len() < 2 {
                    continue;
                }
                let best_idx = *members
                    .iter()
                    .max_by(|&&a, &&b| {
                        node_keep_rank(&selected_nodes_initial[a])
                            .cmp(&node_keep_rank(&selected_nodes_initial[b]))
                            .then_with(|| selected_nodes_initial[b].id.cmp(&selected_nodes_initial[a].id))
                    })
                    .unwrap();
                let keep_id = selected_nodes_initial[best_idx].id.clone();
                let merge_ids: Vec<String> = members
                    .iter()
                    .filter(|&&i| i != best_idx)
                    .map(|&i| selected_nodes_initial[i].id.clone())
                    .collect();
                if merge_ids.is_empty() {
                    continue;
                }
                let (res, merge_undo) = self.kb_merge_nodes_inner(&keep_id, &merge_ids, false)?;
                merged_nodes += res.merged_ids.len() as u32;
                for mid in &res.merged_ids {
                    remap.insert(mid.clone(), keep_id.clone());
                }
                compound_ops.push(merge_undo);
            }
            if !remap.is_empty() {
                let mut seen = BTreeSet::new();
                let mut next_selected = Vec::new();
                for id in selected_ids {
                    let resolved = remap.get(&id).cloned().unwrap_or(id);
                    if seen.insert(resolved.clone()) {
                        next_selected.push(resolved);
                    }
                }
                selected_ids = next_selected;
            }
        }

        // Refresh snapshot after merges (if any) and work strictly on surviving selected nodes
        let snap = if merged_nodes > 0 {
            self.kb_list_graph_impl(&KbGraphQuery {
                archive_mode: KbArchiveMode::All,
                include_unverified: Some(true),
                ..Default::default()
            })?
        } else {
            initial_snap
        };
        let node_map: BTreeMap<String, KbGraphNode> = snap
            .nodes
            .iter()
            .cloned()
            .map(|n| (n.id.clone(), n))
            .collect();
        let selected_nodes: Vec<KbGraphNode> = selected_ids
            .iter()
            .filter_map(|id| node_map.get(id).cloned())
            .collect();
        let selected_set: BTreeSet<String> = selected_nodes.iter().map(|n| n.id.clone()).collect();
        let idx_by_id: BTreeMap<String, usize> = selected_nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();

        // Build adjacency + project links among selected nodes
        let mut adj_pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut proj_links: BTreeSet<(String, String)> = BTreeSet::new();
        let mut external_projects: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for n in &selected_nodes {
            if let Some(pid) = n.project_id.as_deref().filter(|s| !s.trim().is_empty()) {
                external_projects
                    .entry(n.id.clone())
                    .or_default()
                    .insert(pid.to_owned());
            }
        }
        for e in &snap.edges {
            if let (Some(&ia), Some(&ib)) = (idx_by_id.get(&e.from), idx_by_id.get(&e.to)) {
                let pair = if ia < ib { (ia, ib) } else { (ib, ia) };
                adj_pairs.insert(pair);
            }
            if matches!(e.relation.as_str(), "belongs_to" | "project") {
                proj_links.insert((e.from.clone(), e.to.clone()));
                proj_links.insert((e.to.clone(), e.from.clone()));
            }
            if selected_set.contains(&e.from)
                && node_map.get(&e.to).is_some_and(|n| n.kind == "project")
            {
                external_projects
                    .entry(e.from.clone())
                    .or_default()
                    .insert(e.to.clone());
            }
            if selected_set.contains(&e.to)
                && node_map.get(&e.from).is_some_and(|n| n.kind == "project")
            {
                external_projects
                    .entry(e.to.clone())
                    .or_default()
                    .insert(e.from.clone());
            }
        }

        let ts = now_ms();
        let all_overrides = self.kb.list_overrides()?;
        let mut edges_to_insert: Vec<StoredKbEdge> = Vec::new();
        let mut stored_updates: Vec<StoredKbNode> = Vec::new();
        let mut override_updates: Vec<StoredNodeOverride> = Vec::new();
        let mut link_undo_ops: Vec<KbUndoOp> = Vec::new();

        // Step B: If a single `project` node is selected, attach orphan selected non-project nodes to it
        let selected_projects: Vec<&KbGraphNode> = selected_nodes
            .iter()
            .filter(|n| n.kind == "project")
            .collect();
        if selected_projects.len() == 1 {
            let proj = selected_projects[0];
            let p_idx = idx_by_id[&proj.id];
            let mut linked_any_to_proj = false;
            for (idx, n) in selected_nodes.iter().enumerate() {
                if n.id == proj.id || n.kind == "project" {
                    continue;
                }
                let pair = if idx < p_idx { (idx, p_idx) } else { (p_idx, idx) };
                if !proj_links.contains(&(n.id.clone(), proj.id.clone())) {
                    let edge = StoredKbEdge {
                        id: format!("kb-edge:{}", RunId::new()),
                        from_id: n.id.clone(),
                        to_id: proj.id.clone(),
                        relation: "belongs_to".into(),
                        relation_label: "归属项目".into(),
                        note: Some("所选子图自动归属".into()),
                        origin: "curated".into(),
                        evidence_ids: vec![],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    };
                    link_undo_ops.push(KbUndoOp::CreateEdge { edge: edge.clone() });
                    edges_to_insert.push(edge);
                    adj_pairs.insert(pair);
                    proj_links.insert((n.id.clone(), proj.id.clone()));
                    proj_links.insert((proj.id.clone(), n.id.clone()));
                    linked_any_to_proj = true;

                    if n.project_id.is_none() {
                        if let Some(mut stored) = self.kb.get_node(&n.id)? {
                            let before = stored.clone();
                            stored.project_id = Some(proj.id.clone());
                            stored.updated_ms = ts;
                            link_undo_ops.push(KbUndoOp::UpdateStoredNode {
                                before,
                                after: stored.clone(),
                            });
                            stored_updates.push(stored);
                            updated_nodes += 1;
                        } else {
                            let before_ov = all_overrides.get(&n.id).cloned();
                            let mut ov = before_ov.clone().unwrap_or_else(|| StoredNodeOverride {
                                node_id: n.id.clone(),
                                ..Default::default()
                            });
                            ov.project_id = Some(proj.id.clone());
                            ov.deleted = false;
                            ov.updated_ms = ts;
                            link_undo_ops.push(KbUndoOp::UpdateNodeOverride {
                                node_id: n.id.clone(),
                                before: before_ov,
                                after: ov.clone(),
                            });
                            override_updates.push(ov);
                            updated_nodes += 1;
                        }
                    }
                }
            }
            if linked_any_to_proj {
                result_project_id = Some(proj.id.clone());
                result_project_title = Some(proj.label.clone());
            }
        } else if selected_projects.len() > 1 {
            // Multiple projects selected: wire any selected node whose `project_id` points to one of them
            let proj_id_set: BTreeSet<&str> =
                selected_projects.iter().map(|p| p.id.as_str()).collect();
            for (idx, n) in selected_nodes.iter().enumerate() {
                if n.kind == "project" {
                    continue;
                }
                if let Some(pid) = n.project_id.as_deref()
                    && proj_id_set.contains(pid)
                    && !proj_links.contains(&(n.id.clone(), pid.to_owned()))
                {
                    let p_idx = idx_by_id[pid];
                    let pair = if idx < p_idx { (idx, p_idx) } else { (p_idx, idx) };
                    let edge = StoredKbEdge {
                        id: format!("kb-edge:{}", RunId::new()),
                        from_id: n.id.clone(),
                        to_id: pid.to_owned(),
                        relation: "belongs_to".into(),
                        relation_label: "归属项目".into(),
                        note: Some("所选子图自动归属".into()),
                        origin: "curated".into(),
                        evidence_ids: vec![],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    };
                    link_undo_ops.push(KbUndoOp::CreateEdge { edge: edge.clone() });
                    edges_to_insert.push(edge);
                    adj_pairs.insert(pair);
                    proj_links.insert((n.id.clone(), pid.to_owned()));
                    proj_links.insert((pid.to_owned(), n.id.clone()));
                }
            }
        }

        // Step C: Link disconnected selected items sharing a common parent project or strong title/tag overlap
        let m = selected_nodes.len();
        if m >= 2 {
            let mut comp_parent: Vec<usize> = (0..m).collect();
            for &(ia, ib) in &adj_pairs {
                uf_union(&mut comp_parent, ia, ib);
            }
            let kw_info: Vec<(BTreeSet<String>, BTreeSet<String>, BTreeSet<String>)> =
                selected_nodes.iter().map(node_distinctive_terms).collect();

            struct LinkCandidate {
                i: usize,
                j: usize,
                score: u32,
                relation_label: &'static str,
                note: &'static str,
            }
            let mut candidates: Vec<LinkCandidate> = Vec::new();
            for i in 0..m {
                for j in (i + 1)..m {
                    if adj_pairs.contains(&(i, j)) {
                        continue;
                    }
                    if uf_find(&mut comp_parent, i) == uf_find(&mut comp_parent, j) {
                        // Already connected inside the selected subgraph — avoid spam edges!
                        continue;
                    }
                    let a = &selected_nodes[i];
                    let b = &selected_nodes[j];
                    // Signal 1: shared external parent project (not inside selected_set)
                    let shared_ext_project = external_projects
                        .get(&a.id)
                        .zip(external_projects.get(&b.id))
                        .is_some_and(|(pa, pb)| {
                            pa.intersection(pb).any(|pid| !selected_set.contains(pid))
                        });
                    if shared_ext_project {
                        candidates.push(LinkCandidate {
                            i,
                            j,
                            score: 90,
                            relation_label: "同属项目关联",
                            note: "共享所属项目",
                        });
                        continue;
                    }
                    // Signal 2: shared explicit tag or strong title/keyword overlap
                    let (terms_a, tags_a, stems_a) = &kw_info[i];
                    let (terms_b, tags_b, stems_b) = &kw_info[j];
                    let shared_tags = tags_a.intersection(tags_b).count();
                    let shared_terms = terms_a.intersection(terms_b).count();
                    let min_terms = terms_a.len().min(terms_b.len()).max(1);
                    let overlap_pct = (shared_terms * 100) / min_terms;
                    let shared_stem = stems_a.intersection(stems_b).next().is_some()
                        || has_strong_title_substring(&a.label, &b.label);

                    if shared_tags >= 1 {
                        candidates.push(LinkCandidate {
                            i,
                            j,
                            score: 85 + (shared_tags.min(3) as u32),
                            relation_label: "主题相关",
                            note: "共享核心标签",
                        });
                    } else if (shared_terms >= 2 && overlap_pct >= 45) || shared_stem {
                        let score = (70 + (overlap_pct.min(25) as u32)).min(95);
                        candidates.push(LinkCandidate {
                            i,
                            j,
                            score,
                            relation_label: "主题相关",
                            note: "标题与关键词高度相关",
                        });
                    }
                }
            }
            candidates.sort_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then_with(|| a.i.cmp(&b.i))
                    .then_with(|| a.j.cmp(&b.j))
            });
            let max_auto_links = m.min(24);
            let mut added_auto = 0usize;
            let mut added_deg = vec![0usize; m];
            for cand in candidates {
                if added_auto >= max_auto_links {
                    break;
                }
                if added_deg[cand.i] >= 2 || added_deg[cand.j] >= 2 {
                    continue;
                }
                if uf_find(&mut comp_parent, cand.i) == uf_find(&mut comp_parent, cand.j) {
                    continue;
                }
                let from_id = selected_nodes[cand.i].id.clone();
                let to_id = selected_nodes[cand.j].id.clone();
                let edge = StoredKbEdge {
                    id: format!("kb-edge:{}", RunId::new()),
                    from_id,
                    to_id,
                    relation: "related_to".into(),
                    relation_label: cand.relation_label.into(),
                    note: Some(cand.note.into()),
                    origin: "curated".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts,
                    deleted: false,
                };
                link_undo_ops.push(KbUndoOp::CreateEdge { edge: edge.clone() });
                edges_to_insert.push(edge);
                uf_union(&mut comp_parent, cand.i, cand.j);
                added_deg[cand.i] += 1;
                added_deg[cand.j] += 1;
                added_auto += 1;
            }
        }

        if !edges_to_insert.is_empty() || !stored_updates.is_empty() || !override_updates.is_empty() {
            created_edges = edges_to_insert.len() as u32;
            let payload_marker = (initial_count, created_edges, updated_nodes);
            self.kb
                .commit_kbg("kb_reorganize_auto_links", &payload_marker, |tx| {
                    for sn in &stored_updates {
                        upsert_node_tx(tx, sn, ts)?;
                    }
                    for ov in &override_updates {
                        upsert_override_tx(tx, ov, ts)?;
                    }
                    for edge in &edges_to_insert {
                        upsert_edge_tx(tx, edge, ts)?;
                    }
                    Ok(serde_json::json!({"created_edges": created_edges}))
                })?;
            compound_ops.extend(link_undo_ops);
        }

        if !compound_ops.is_empty() {
            self.record_kb_undo(
                format!("重新整理所选 {initial_count} 个节点"),
                KbUndoOp::Compound { ops: compound_ops },
            );
            self.notify_topics_changed(&["data"]);
        }

        let summary = if merged_nodes == 0 && updated_nodes == 0 && created_edges == 0 {
            format!("所选 {initial_count} 个节点结构已较清晰，未发现重复节点或需补全的高置信度关联。")
        } else {
            let mut parts = Vec::new();
            if merged_nodes > 0 {
                parts.push(format!("合并 {merged_nodes} 个重复节点"));
            }
            if created_edges > 0 {
                parts.push(format!("新增 {created_edges} 条关联连线"));
            }
            if updated_nodes > 0 {
                parts.push(format!("更新 {updated_nodes} 个节点归属"));
            }
            format!(
                "已整理所选 {initial_count} 个节点：{}（可 Ctrl+Z 一键撤销）。",
                parts.join("、")
            )
        };

        Ok(DesktopView::KbReorganizeResult {
            mode: "auto_organize".into(),
            merged_nodes,
            updated_nodes,
            created_edges,
            project_id: result_project_id,
            project_title: result_project_title,
            summary,
        })
    }

    /// Action 4: `kb_build_nodes_chat_context` — read-only, 0-LLM structured Markdown dossier builder
    /// for injecting selected graph nodes into a brand-new Chat session.
    pub(crate) fn kb_build_nodes_chat_context_impl(
        &self,
        node_ids: &[String],
    ) -> Result<DesktopView, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "请先在「设置 → 记忆与资料 → 工作记忆与备份清理」开启本机工作记忆。",
            ));
        }
        let deduped = dedupe_ids(node_ids, MAX_BATCH_IDS)?;
        let truncated_selection = deduped.len() > MAX_CHAT_CONTEXT_NODES;
        let capped_ids: Vec<String> = deduped.into_iter().take(MAX_CHAT_CONTEXT_NODES).collect();

        let snapshot = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let node_map: BTreeMap<String, KbGraphNode> = snapshot
            .nodes
            .iter()
            .cloned()
            .map(|n| (n.id.clone(), n))
            .collect();

        let selected_nodes: Vec<KbGraphNode> = capped_ids
            .iter()
            .filter_map(|id| node_map.get(id).cloned())
            .collect();
        if selected_nodes.is_empty() {
            return Err(error(
                "node_not_found",
                "未找到所选的知识图谱节点，请刷新图谱后重试。",
            ));
        }

        let selected_set: BTreeSet<&str> = selected_nodes.iter().map(|n| n.id.as_str()).collect();
        let lead = selected_nodes
            .iter()
            .find(|n| n.kind == "project")
            .unwrap_or(&selected_nodes[0]);
        let title = if selected_nodes.len() == 1 {
            format!("图谱专题：{}", lead.label)
        } else {
            format!("图谱专题：{} 等 {} 项", lead.label, selected_nodes.len())
        };

        // Internal edges & 1-hop external neighbors
        let mut internal_edges: Vec<&KbGraphEdge> = Vec::new();
        let mut neighbor_edges: BTreeMap<String, Vec<(&KbGraphEdge, &str)>> = BTreeMap::new();
        for e in &snapshot.edges {
            let from_in = selected_set.contains(e.from.as_str());
            let to_in = selected_set.contains(e.to.as_str());
            if from_in && to_in {
                internal_edges.push(e);
            } else if from_in && node_map.contains_key(&e.to) {
                neighbor_edges
                    .entry(e.to.clone())
                    .or_default()
                    .push((e, e.from.as_str()));
            } else if to_in && node_map.contains_key(&e.from) {
                neighbor_edges
                    .entry(e.from.clone())
                    .or_default()
                    .push((e, e.to.as_str()));
            }
        }

        let mut ranked_neighbors: Vec<(&KbGraphNode, Vec<(&KbGraphEdge, &str)>)> = neighbor_edges
            .into_iter()
            .filter_map(|(nid, links)| node_map.get(&nid).map(|n| (n, links)))
            .collect();
        ranked_neighbors.sort_by(|(na, la), (nb, lb)| {
            lb.len()
                .cmp(&la.len())
                .then_with(|| u8::from(nb.verified).cmp(&u8::from(na.verified)))
                .then_with(|| na.id.cmp(&nb.id))
        });
        ranked_neighbors.truncate(12);

        // Source excerpts for selected nodes carrying a SourceRef
        let mut source_snippets: BTreeMap<String, String> = BTreeMap::new();
        let mut selected_source_keys: BTreeSet<String> = BTreeSet::new();
        for n in &selected_nodes {
            if let Some(ref sr) = n.source {
                selected_source_keys.insert(sr.idempotency_key());
                if source_snippets.len() < 8
                    && let Ok(view) = self.modules.sources.view(sr, &UseScope::LongTerm)
                {
                    let excerpt = view
                        .units
                        .iter()
                        .map(|u| u.text.trim())
                        .filter(|t| !t.is_empty())
                        .take(5)
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !excerpt.is_empty() {
                        source_snippets.insert(n.id.clone(), truncate_chars(&excerpt, 420));
                    }
                }
            }
        }

        // Linked timeline snippets
        let selected_label_needles: Vec<String> = selected_nodes
            .iter()
            .filter(|n| matches!(n.kind.as_str(), "project" | "topic" | "decision"))
            .map(|n| n.label.trim().to_lowercase())
            .filter(|s| s.chars().count() >= 2)
            .collect();
        let mut timeline_snippets = Vec::new();
        if let Ok(entries) = self.kb.list_timeline_entries(false) {
            for entry in entries {
                let project_hit = entry
                    .project_id
                    .as_deref()
                    .is_some_and(|pid| selected_set.contains(pid));
                let person_hit = entry
                    .person_ids
                    .iter()
                    .any(|pid| selected_set.contains(pid.as_str()));
                let source_hit = entry
                    .source_ref
                    .as_ref()
                    .is_some_and(|sr| selected_source_keys.contains(&sr.idempotency_key()));
                let title_lc = entry.title.to_lowercase();
                let label_hit = !project_hit
                    && !person_hit
                    && !source_hit
                    && selected_label_needles
                        .iter()
                        .any(|needle| title_lc.contains(needle));
                if project_hit || person_hit || source_hit || label_hit {
                    timeline_snippets.push(entry);
                    if timeline_snippets.len() >= 12 {
                        break;
                    }
                }
            }
        }

        // Compile structured Markdown dossier
        let mut md = String::with_capacity(4096);
        md.push_str(&format!("# {title}\n\n"));
        md.push_str(&format!(
            "> 已从本机知识图谱导入 **{}** 个核心节点、**{}** 条内部关系",
            selected_nodes.len(),
            internal_edges.len()
        ));
        if !ranked_neighbors.is_empty() {
            md.push_str(&format!("，并附带 **{}** 个周边关联节点", ranked_neighbors.len()));
        }
        if !timeline_snippets.is_empty() {
            md.push_str(&format!("与 **{}** 条时间线记录", timeline_snippets.len()));
        }
        md.push_str("。\n");
        if truncated_selection {
            md.push_str(&format!(
                "> 注：所选节点超出上限，已自动截取前 {MAX_CHAT_CONTEXT_NODES} 个节点。\n"
            ));
        }

        md.push_str("\n## 核心节点明细\n");
        for n in &selected_nodes {
            md.push_str(&format!(
                "\n### [{}] {}\n",
                kind_zh(&n.kind),
                n.label
            ));
            let mut meta_parts: Vec<String> = vec![format!("ID: `{}`", n.id)];
            if !n.aliases.is_empty() {
                meta_parts.push(format!("别名: {}", n.aliases.join("、")));
            }
            if !n.tags.is_empty() {
                meta_parts.push(format!("标签: {}", n.tags.join(" / ")));
            }
            if let Some(ref role) = n.role {
                meta_parts.push(format!("角色: {role}"));
            }
            if let Some(ref ident) = n.identity {
                meta_parts.push(format!("身份: {ident}"));
            }
            if let Some(ref tl) = n.time_label {
                meta_parts.push(format!("时间: {tl}"));
            }
            if n.archived {
                meta_parts.push("状态: 已归档".into());
            }
            md.push_str(&format!("- {}\n", meta_parts.join(" · ")));
            if !n.summary.trim().is_empty() {
                md.push_str(&format!("- 摘要：{}\n", truncate_chars(&n.summary, 600)));
            }
            if let Some(excerpt) = source_snippets.get(&n.id) {
                md.push_str(&format!("- 原始资料摘录：{excerpt}\n"));
            }
        }

        if !internal_edges.is_empty() {
            md.push_str("\n## 节点间关系\n");
            for e in &internal_edges {
                let from_lbl = node_map
                    .get(&e.from)
                    .map(|n| n.label.as_str())
                    .unwrap_or(e.from.as_str());
                let to_lbl = node_map
                    .get(&e.to)
                    .map(|n| n.label.as_str())
                    .unwrap_or(e.to.as_str());
                if let Some(ref note) = e.note {
                    md.push_str(&format!(
                        "- {from_lbl} —[{}]→ {to_lbl}（{}）\n",
                        e.relation_label,
                        truncate_chars(note, 120)
                    ));
                } else {
                    md.push_str(&format!(
                        "- {from_lbl} —[{}]→ {to_lbl}\n",
                        e.relation_label
                    ));
                }
            }
        }

        if !ranked_neighbors.is_empty() {
            md.push_str("\n## 周边关联节点\n");
            for (nbr, links) in &ranked_neighbors {
                let (first_edge, anchor_id) = links[0];
                let anchor_lbl = node_map
                    .get(anchor_id)
                    .map(|n| n.label.as_str())
                    .unwrap_or(anchor_id);
                let brief = if nbr.summary.trim().is_empty() {
                    String::new()
                } else {
                    format!("：{}", truncate_chars(&nbr.summary, 140))
                };
                md.push_str(&format!(
                    "- [{}] {}（通过「{}」关联 {}）{}\n",
                    kind_zh(&nbr.kind),
                    nbr.label,
                    first_edge.relation_label,
                    anchor_lbl,
                    brief
                ));
            }
        }

        if !timeline_snippets.is_empty() {
            md.push_str("\n## 关联时间线与记录片段\n");
            for entry in &timeline_snippets {
                let when = if entry.occurred_time.trim().is_empty() {
                    entry.occurred_date.clone()
                } else {
                    format!("{} {}", entry.occurred_date, entry.occurred_time)
                };
                let body = truncate_chars(&entry.body, 220);
                if body.is_empty() {
                    md.push_str(&format!("- [{when}] {}\n", entry.title));
                } else {
                    md.push_str(&format!("- [{when}] {}：{body}\n", entry.title));
                }
            }
        }

        let context_markdown = if md.chars().count() > MAX_CHAT_CONTEXT_CHARS {
            let cut: String = md
                .chars()
                .take(MAX_CHAT_CONTEXT_CHARS.saturating_sub(24))
                .collect();
            format!("{cut}\n\n...（上下文已按安全上限截断）")
        } else {
            md
        };

        let items: Vec<KbChatContextNodeSummary> = selected_nodes
            .iter()
            .map(|n| KbChatContextNodeSummary {
                id: n.id.clone(),
                title: n.label.clone(),
                kind: n.kind.clone(),
                summary: truncate_chars(&n.summary, 200),
            })
            .collect();

        Ok(DesktopView::KbNodesChatContext {
            context: KbNodesChatContextPayload {
                title,
                node_count: selected_nodes.len() as u32,
                edge_count: internal_edges.len() as u32,
                items,
                context_markdown,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::{
        DeviceId, EntityId, GrantId, OccurrenceTime, RevisionId, RevisionRef, RunId, SourceKind,
        SourceRef, StreamId, TemporalContext, TimeMark, UnknownTimeReason,
    };
    use memoweave_ingestion::{
        Availability, ImportPurpose, ProcessingState, SourceAvailability, SourceLifecycle,
        SourceRecord, UnavailableReason,
        batch_jobs::{BatchItemResult, BatchItemState},
        import_selection::{BatchFileSelection, BatchSelection},
    };
    use memoweave_lifecycle::retention::{RetentionClass, RetentionRegistration};
    use memoweave_policy::{Channel, Grant, Permission, Resource, UseScope};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::time::{Duration, Instant};

    fn open_root() -> (tempfile::TempDir, Arc<DesktopRoot>) {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let policy = root.profile().policy().cache_stamp().unwrap().epochs.policy;
        let _ = ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: policy,
            },
        )
        .unwrap();
        (dir, root)
    }

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        dispatch(
            root,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action,
            },
        )
    }

    fn create_node(
        root: &DesktopRoot,
        kind: &str,
        title: &str,
        summary: &str,
        tags: Vec<&str>,
    ) -> KbGraphNode {
        let DesktopView::KbNodeSaved { node } = ask(
            root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: kind.into(),
                    title: title.into(),
                    summary: summary.into(),
                    tags: tags.into_iter().map(str::to_owned).collect(),
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        )
        .unwrap() else {
            panic!("expected KbNodeSaved");
        };
        node
    }

    fn list_all(root: &DesktopRoot) -> KbGraphSnapshot {
        let DesktopView::KbGraph { snapshot } = ask(
            root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery {
                    archive_mode: KbArchiveMode::All,
                    include_unverified: Some(true),
                    ..Default::default()
                },
            },
        )
        .unwrap() else {
            panic!("expected KbGraph");
        };
        snapshot
    }

    #[test]
    fn r44_retry_import_item_retries_only_failed_item_preserving_parsed_and_other_failed_siblings() {
        let (_dir, root) = open_root();
        let topic_hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = topic_hits.clone();
        root.native_topics_changed(Arc::new(move |topics| {
            if topics.contains(&"data") {
                hits_clone.fetch_add(1, Ordering::AcqRel);
            }
        }));

        let device: DeviceId = root.profile().identity().device;
        let now_tm = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let batch_id = RunId::new();
        let make_file = |name: &str, bytes: &[u8]| {
            use sha2::{Digest, Sha256};
            BatchFileSelection {
                id: RunId::new(),
                name: name.into(),
                bytes: bytes.len() as u64,
                format: "txt".into(),
                sha256: format!("{:x}", Sha256::digest(bytes)),
                modified_at: None,
                aliases: vec![],
            }
        };
        let bytes_a = b"alpha parsed document body".to_vec();
        let bytes_b = b"beta failed document body".to_vec();
        let bytes_c = b"gamma other failed document body".to_vec();
        let file_a = make_file("a_parsed.txt", &bytes_a);
        let file_b = make_file("b_failed.txt", &bytes_b);
        let file_c = make_file("c_failed.txt", &bytes_c);

        let src_a = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let src_b = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let src_c = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let sources = [src_a.clone(), src_b.clone(), src_c.clone()];
        let files = [file_a.clone(), file_b.clone(), file_c.clone()];
        let raw_payloads = [&bytes_a, &bytes_b, &bytes_c];

        // Grant long-term memory permissions for all 3 imported resources
        let snap = root.profile().policy().snapshot().unwrap();
        let mut grants = snap.grants;
        let resources: Vec<Resource> = sources
            .iter()
            .map(|s| Resource {
                channel: Channel::File,
                id: format!("root-import-{}", s.stream_id),
            })
            .collect();
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: resources.iter().cloned().collect(),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        });
        let epochs = root
            .profile()
            .policy()
            .replace_grants(snap.epochs.policy, grants, "r44-test-batch-grants")
            .unwrap();

        let producer = memoweave_ingestion::SourceStore::new(
            root.profile().storage().module_writer("ING").unwrap(),
            root.profile().storage().read_view(),
            Arc::new(root.profile().blobs().unwrap()),
            Arc::new(|_, _| true),
        );
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let anchor_ms = now_tm.utc.timestamp_millis();
        for ((file, src), (resource, raw)) in files
            .iter()
            .zip(sources.iter())
            .zip(resources.iter().zip(raw_payloads.iter()))
        {
            let record = SourceRecord {
                schema_version: 1,
                source: src.clone(),
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                kind: SourceKind::ImportedDocument,
                resource: resource.clone(),
                display_name: file.name.clone(),
                mime_type: "text/plain".into(),
                content_sha256: file.sha256.clone(),
                content_bytes: file.bytes,
                time: TemporalContext {
                    occurred: OccurrenceTime::Unknown {
                        reason: UnknownTimeReason::NotProvided,
                    },
                    captured_at: now_tm.clone(),
                    received_at: now_tm.clone(),
                    recorded_at: now_tm.clone(),
                    valid: None,
                    monotonic: None,
                },
                provenance: None,
                purpose: ImportPurpose::Background,
                use_scope: UseScope::LongTerm,
                availability: SourceAvailability {
                    raw: Availability::Available,
                    transcript: pending.clone(),
                    excerpt: pending.clone(),
                    image: pending.clone(),
                },
                processing: ProcessingState::Received,
                lifecycle: SourceLifecycle::Active,
                epochs: epochs.clone(),
            };
            root.profile()
                .retention()
                .register_batch(
                    vec![
                        RetentionRegistration {
                            key: crate::desktop_root::text_retention_key(src),
                            owner: "ING".into(),
                            class: RetentionClass::WorkText,
                            anchor_ms,
                            explicit_until_ms: None,
                            sources: vec![src.clone()],
                            derived_keys: vec![],
                        },
                        RetentionRegistration {
                            key: crate::desktop_root::binary_retention_key(src),
                            owner: "ING".into(),
                            class: RetentionClass::FixedOriginal,
                            anchor_ms,
                            explicit_until_ms: Some(anchor_ms + 86_400_000),
                            sources: vec![src.clone()],
                            derived_keys: vec![],
                        },
                    ],
                    epochs.clone(),
                )
                .unwrap();
            producer.accept(record, raw).unwrap();
        }

        let selection = BatchSelection {
            id: batch_id,
            files: files.to_vec(),
            candidate_files: files.len() as u32,
            duplicate_files: 0,
            issues: vec![],
            truncated: false,
            total_bytes: files.iter().map(|f| f.bytes).sum(),
            expires_in_seconds: 600,
        };
        let batches = root.imports_for_test().batches_store_for_test();
        batches
            .begin(
                &selection,
                &sources,
                ImportPurpose::Background,
                epochs,
                chrono::Utc::now().timestamp_millis(),
            )
            .unwrap();

        // Transition: A -> Queued -> Running -> Parsed (units=4), B -> Queued -> Running -> Failed, C -> Queued -> Running -> Failed
        let parsed_res = BatchItemResult {
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            units: 4,
            gaps: 0,
            processing_ms: 42,
            gap_reasons: vec![],
        };
        for (fid, final_state, res) in [
            (file_a.id, BatchItemState::Parsed, Some(parsed_res.clone())),
            (file_b.id, BatchItemState::Failed, None),
            (file_c.id, BatchItemState::Failed, None),
        ] {
            let b = batches.get(batch_id).unwrap();
            batches
                .transition(&b, fid, BatchItemState::AwaitingBytes, BatchItemState::Queued, None)
                .unwrap();
            let b = batches.get(batch_id).unwrap();
            batches
                .transition(&b, fid, BatchItemState::Queued, BatchItemState::Running, None)
                .unwrap();
            let b = batches.get(batch_id).unwrap();
            batches
                .transition(&b, fid, BatchItemState::Running, final_state, res)
                .unwrap();
        }

        // 1. Retrying already-parsed item A must fail cleanly with helpful Chinese error
        let err_a = ask(
            &root,
            DesktopAction::RetryImportItem {
                batch: batch_id,
                source: src_a.clone(),
            },
        )
        .unwrap_err();
        assert_eq!(err_a.code, "item_already_parsed");

        // 2. Retrying unknown source must fail cleanly
        let err_missing = ask(
            &root,
            DesktopAction::RetryImportItem {
                batch: batch_id,
                source: SourceRef {
                    device_id: device,
                    stream_id: StreamId::new(),
                    sequence: 9,
                },
            },
        )
        .unwrap_err();
        assert_eq!(err_missing.code, "batch_item_not_found");

        // 3. Retrying ONLY failed item B succeeds, emits ["data"], and ONLY B is re-queued & attempted!
        let DesktopView::ImportBatchProgress { batch: after_retry } = ask(
            &root,
            DesktopAction::RetryImportItem {
                batch: batch_id,
                source: src_b.clone(),
            },
        )
        .unwrap() else {
            panic!("expected ImportBatchProgress");
        };
        assert_eq!(after_retry.id, batch_id);
        assert!(topic_hits.load(Ordering::Acquire) >= 1);

        // Wait for the spawned batch worker to finish B (since client is None in unit test, B runs attempt 2 -> Failed)
        let deadline = Instant::now() + Duration::from_secs(5);
        let settled = loop {
            let DesktopView::ImportBatchProgress { batch } = ask(
                &root,
                DesktopAction::GetImportBatchProgress { batch: batch_id },
            )
            .unwrap() else {
                panic!("expected ImportBatchProgress");
            };
            let item_b = batch.items.iter().find(|i| i.source == src_b).unwrap();
            if item_b.attempt >= 2
                && !matches!(item_b.state, BatchItemState::Queued | BatchItemState::Running)
            {
                break batch;
            }
            assert!(Instant::now() < deadline, "batch worker did not settle item B");
            std::thread::sleep(Duration::from_millis(20));
        };

        let item_a = settled.items.iter().find(|i| i.source == src_a).unwrap();
        let item_b = settled.items.iter().find(|i| i.source == src_b).unwrap();
        let item_c = settled.items.iter().find(|i| i.source == src_c).unwrap();
        assert_eq!(item_a.state, BatchItemState::Parsed, "item A must remain Parsed");
        assert_eq!(item_a.attempt, 1, "item A must NOT be re-parsed");
        assert_eq!(item_a.result.as_ref().unwrap().units, 4);
        assert_eq!(item_b.attempt, 2, "item B must be retried exactly once");
        assert_eq!(item_c.state, BatchItemState::Failed, "sibling failed item C must stay Failed");
        assert_eq!(item_c.attempt, 1, "sibling failed item C must NOT be retried");

        // 4. Cancelled batch rejects RetryImportItem cleanly
        let _ = ask(&root, DesktopAction::CancelImportBatch { batch: batch_id }).unwrap();
        let err_cancelled = ask(
            &root,
            DesktopAction::RetryImportItem {
                batch: batch_id,
                source: src_b,
            },
        )
        .unwrap_err();
        assert_eq!(err_cancelled.code, "batch_cancelled");
    }

    #[test]
    fn r44_kb_batch_delete_nodes_and_one_click_undo_redo_restores_all_nodes_and_edges() {
        let (_dir, root) = open_root();
        let n1 = create_node(&root, "project", "权限梳理", "核心权限项目", vec!["安全"]);
        let n2 = create_node(&root, "document", "穿测清单", "穿测明细", vec!["安全"]);
        let n3 = create_node(&root, "topic", "保留节点", "不应被删除", vec![]);

        let DesktopView::KbEdgeSaved { edge: e12 } = ask(
            &root,
            DesktopAction::KbCreateEdge {
                input: KbCreateEdgeInput {
                    source_id: n2.id.clone(),
                    target_id: n1.id.clone(),
                    relation: Some("belongs_to".into()),
                    relation_label: "归属项目".into(),
                    note: None,
                },
            },
        )
        .unwrap() else {
            panic!("expected KbEdgeSaved");
        };
        let DesktopView::KbEdgeSaved { edge: e23 } = ask(
            &root,
            DesktopAction::KbCreateEdge {
                input: KbCreateEdgeInput {
                    source_id: n2.id.clone(),
                    target_id: n3.id.clone(),
                    relation: Some("related_to".into()),
                    relation_label: "关联".into(),
                    note: None,
                },
            },
        )
        .unwrap() else {
            panic!("expected KbEdgeSaved");
        };

        let DesktopView::KbBatchMutation {
            affected_nodes,
            affected_edges,
            project_id,
            project_title,
            ..
        } = ask(
            &root,
            DesktopAction::KbBatchDeleteNodes {
                ids: vec![n1.id.clone(), n2.id.clone(), n1.id.clone()],
            },
        )
        .unwrap() else {
            panic!("expected KbBatchMutation");
        };
        assert_eq!(affected_nodes, 2);
        assert_eq!(affected_edges, 2);
        assert!(project_id.is_none());
        assert!(project_title.is_none());

        let after_del = list_all(&root);
        assert!(!after_del.nodes.iter().any(|n| n.id == n1.id || n.id == n2.id));
        assert!(after_del.nodes.iter().any(|n| n.id == n3.id));
        assert!(!after_del.edges.iter().any(|e| e.id == e12.id || e.id == e23.id));

        // 1-click Undo restores BOTH nodes AND BOTH incident edges atomically
        let DesktopView::KbUndoApplied { direction, label, .. } =
            ask(&root, DesktopAction::UndoKbAction {}).unwrap() else {
            panic!("expected KbUndoApplied");
        };
        assert_eq!(direction, "undo");
        assert!(label.contains("批量删除 2 个图谱节点"));
        let after_undo = list_all(&root);
        assert!(after_undo.nodes.iter().any(|n| n.id == n1.id));
        assert!(after_undo.nodes.iter().any(|n| n.id == n2.id));
        assert!(after_undo.edges.iter().any(|e| e.id == e12.id));
        assert!(after_undo.edges.iter().any(|e| e.id == e23.id));

        // 1-click Redo removes them again
        let DesktopView::KbUndoApplied { direction: d2, .. } =
            ask(&root, DesktopAction::RedoKbAction {}).unwrap() else {
            panic!("expected KbUndoApplied");
        };
        assert_eq!(d2, "redo");
        let after_redo = list_all(&root);
        assert!(!after_redo.nodes.iter().any(|n| n.id == n1.id || n.id == n2.id));
        assert!(!after_redo.edges.iter().any(|e| e.id == e12.id || e.id == e23.id));
    }

    #[test]
    fn r44_kb_batch_group_project_creates_project_edges_and_undoes_cleanly() {
        let (_dir, root) = open_root();
        let d1 = create_node(&root, "document", "接口鉴权方案", "RBAC设计", vec![]);
        let d2 = create_node(&root, "document", "灰度发布手册", "发布检查单", vec![]);

        let DesktopView::KbBatchMutation {
            affected_nodes,
            affected_edges,
            project_id,
            project_title,
            ..
        } = ask(
            &root,
            DesktopAction::KbBatchGroupProject {
                node_ids: vec![d1.id.clone(), d2.id.clone()],
                project_id: None,
                new_project_title: Some("权限梳理和穿测".into()),
            },
        )
        .unwrap() else {
            panic!("expected KbBatchMutation");
        };
        assert_eq!(affected_nodes, 2);
        assert_eq!(affected_edges, 2);
        let pid = project_id.expect("new project_id");
        assert_eq!(project_title.as_deref(), Some("权限梳理和穿测"));

        let snap = list_all(&root);
        assert!(snap.nodes.iter().any(|n| n.id == pid && n.kind == "project"));
        assert!(snap.edges.iter().any(|e| e.from == d1.id && e.to == pid && e.relation == "belongs_to"));
        assert!(snap.edges.iter().any(|e| e.from == d2.id && e.to == pid && e.relation == "belongs_to"));

        // Re-running group on existing project skips existing edges cleanly
        let DesktopView::KbBatchMutation {
            affected_nodes: n_again,
            affected_edges: e_again,
            ..
        } = ask(
            &root,
            DesktopAction::KbBatchGroupProject {
                node_ids: vec![d1.id.clone(), d2.id.clone(), pid.clone()],
                project_id: Some(pid.clone()),
                new_project_title: None,
            },
        )
        .unwrap() else {
            panic!("expected KbBatchMutation");
        };
        assert_eq!((n_again, e_again), (0, 0));

        // 1-click Undo removes BOTH belongs_to edges AND the newly created project node!
        let _ = ask(&root, DesktopAction::UndoKbAction {}).unwrap();
        let after_undo = list_all(&root);
        assert!(!after_undo.nodes.iter().any(|n| n.id == pid));
        assert!(!after_undo.edges.iter().any(|e| e.to == pid));
        assert!(after_undo.nodes.iter().find(|n| n.id == d1.id).unwrap().project_id.is_none());
    }

    #[test]
    fn r44_kb_reorganize_selection_auto_organize_and_reclassify_with_atomic_undo() {
        let (_dir, root) = open_root();
        let proj = create_node(&root, "project", "权限梳理", "项目主节点", vec!["权限"]);
        let doc1 = create_node(&root, "document", "权限梳理方案", "完整版方案说明", vec!["权限"]);
        let doc1_dup = create_node(&root, "document", "《权限梳理-方案》", "", vec![]);
        let doc2 = create_node(&root, "document", "穿测验证清单", "穿测用例", vec!["穿测"]);
        let outside_dup = create_node(&root, "document", "权限梳理方案", "未选中的外部重复项", vec![]);

        // 1. auto_organize on selected subgraph [proj, doc1, doc1_dup, doc2] (EXCLUDING outside_dup!)
        let DesktopView::KbReorganizeResult {
            mode,
            merged_nodes,
            created_edges,
            project_id,
            project_title,
            ..
        } = ask(
            &root,
            DesktopAction::KbReorganizeSelection {
                node_ids: vec![
                    proj.id.clone(),
                    doc1.id.clone(),
                    doc1_dup.id.clone(),
                    doc2.id.clone(),
                ],
                mode: "auto_organize".into(),
                target_kind: None,
                target_project_id: None,
                new_project_title: None,
            },
        )
        .unwrap() else {
            panic!("expected KbReorganizeResult");
        };
        assert_eq!(mode, "auto_organize");
        assert_eq!(merged_nodes, 1, "selected duplicate pair must merge");
        assert_eq!(created_edges, 2, "surviving selected docs must link to selected project");
        assert_eq!(project_id.as_deref(), Some(proj.id.as_str()));
        assert_eq!(project_title.as_deref(), Some("权限梳理"));

        let after_org = list_all(&root);
        assert!(after_org.nodes.iter().any(|n| n.id == outside_dup.id), "unselected node must NOT be touched");
        assert!(!after_org.nodes.iter().any(|n| n.id == doc1_dup.id), "selected dup must be merged");
        assert!(after_org.edges.iter().any(|e| e.from == doc1.id && e.to == proj.id && e.relation == "belongs_to"));
        assert!(after_org.edges.iter().any(|e| e.from == doc2.id && e.to == proj.id && e.relation == "belongs_to"));

        // 1-click Undo restores BOTH the merged duplicate AND removes the auto-created edges!
        let _ = ask(&root, DesktopAction::UndoKbAction {}).unwrap();
        let after_undo_org = list_all(&root);
        assert!(after_undo_org.nodes.iter().any(|n| n.id == doc1_dup.id));
        assert!(!after_undo_org.edges.iter().any(|e| e.to == proj.id));

        // 2. reclassify [doc1, doc2] -> "decision" + 1-click Undo restores back to "document"
        let DesktopView::KbReorganizeResult {
            mode: m2,
            updated_nodes,
            ..
        } = ask(
            &root,
            DesktopAction::KbReorganizeSelection {
                node_ids: vec![doc1.id.clone(), doc2.id.clone()],
                mode: "reclassify".into(),
                target_kind: Some("decision".into()),
                target_project_id: None,
                new_project_title: None,
            },
        )
        .unwrap() else {
            panic!("expected KbReorganizeResult");
        };
        assert_eq!(m2, "reclassify");
        assert_eq!(updated_nodes, 2);
        let after_reclass = list_all(&root);
        assert_eq!(after_reclass.nodes.iter().find(|n| n.id == doc1.id).unwrap().kind, "decision");
        assert_eq!(after_reclass.nodes.iter().find(|n| n.id == doc2.id).unwrap().kind, "decision");

        let _ = ask(&root, DesktopAction::UndoKbAction {}).unwrap();
        let after_undo_reclass = list_all(&root);
        assert_eq!(after_undo_reclass.nodes.iter().find(|n| n.id == doc1.id).unwrap().kind, "document");
        assert_eq!(after_undo_reclass.nodes.iter().find(|n| n.id == doc2.id).unwrap().kind, "document");
    }

    #[test]
    fn r44_kb_build_nodes_chat_context_assembles_accurate_dossier_without_mutations() {
        let (_dir, root) = open_root();
        let proj = create_node(&root, "project", "权限梳理和穿测", "统一收敛生产权限边界", vec!["安全", "合规"]);
        let doc = create_node(&root, "document", "穿测回归报告", "共修复 3 项越权缺陷", vec!["安全"]);
        let person = create_node(&root, "person", "林知微", "安全架构负责人", vec![]);
        let _ = ask(
            &root,
            DesktopAction::KbCreateEdge {
                input: KbCreateEdgeInput {
                    source_id: doc.id.clone(),
                    target_id: proj.id.clone(),
                    relation: Some("belongs_to".into()),
                    relation_label: "归属项目".into(),
                    note: Some("Q4验收材料".into()),
                },
            },
        )
        .unwrap();
        let _ = ask(
            &root,
            DesktopAction::KbCreateEdge {
                input: KbCreateEdgeInput {
                    source_id: person.id.clone(),
                    target_id: proj.id.clone(),
                    relation: Some("owner".into()),
                    relation_label: "负责".into(),
                    note: None,
                },
            },
        )
        .unwrap();
        let _ = ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "decision".into(),
                    title: "确认穿测验收基线".into(),
                    body: "所有核心接口需通过 RBAC 越权回归测试。".into(),
                    occurred_date: "2026-12-20".into(),
                    occurred_time: "14:30".into(),
                    tags: vec!["安全".into()],
                    project_id: Some(proj.id.clone()),
                    person_ids: vec![person.id.clone()],
                    todo_status: None,
                },
            },
        )
        .unwrap();

        let undo_before = {
            let DesktopView::KbUndoState { state } =
                ask(&root, DesktopAction::GetKbUndoState {}).unwrap() else {
                panic!()
            };
            state.undo_depth
        };

        // Select ONLY [proj, doc] — `person` should appear under 周边关联节点, timeline entry under 关联时间线!
        let DesktopView::KbNodesChatContext { context } = ask(
            &root,
            DesktopAction::KbBuildNodesChatContext {
                node_ids: vec![proj.id.clone(), doc.id.clone()],
            },
        )
        .unwrap() else {
            panic!("expected KbNodesChatContext");
        };
        assert_eq!(context.title, "图谱专题：权限梳理和穿测 等 2 项");
        assert_eq!(context.node_count, 2);
        assert_eq!(context.edge_count, 1);
        assert_eq!(context.items.len(), 2);
        assert!(context.context_markdown.len() <= MAX_CHAT_CONTEXT_CHARS * 4);
        assert!(context.context_markdown.chars().count() <= MAX_CHAT_CONTEXT_CHARS);
        assert!(context.context_markdown.contains("权限梳理和穿测"));
        assert!(context.context_markdown.contains("穿测回归报告"));
        assert!(context.context_markdown.contains("归属项目"));
        assert!(context.context_markdown.contains("Q4验收材料"));
        assert!(context.context_markdown.contains("周边关联节点"));
        assert!(context.context_markdown.contains("林知微"));
        assert!(context.context_markdown.contains("确认穿测验收基线"));

        // Verify 0 mutations (undo stack depth unchanged)
        let undo_after = {
            let DesktopView::KbUndoState { state } =
                ask(&root, DesktopAction::GetKbUndoState {}).unwrap() else {
                panic!()
            };
            state.undo_depth
        };
        assert_eq!(undo_before, undo_after);
    }

    #[test]
    fn r44_kb_reorganize_links_strong_overlap_without_spam_and_supports_group_project_mode() {
        let (_dir, root) = open_root();
        let a = create_node(
            &root,
            "document",
            "网关权限校验设计方案",
            "权限中心改造细节",
            vec!["网关鉴权"],
        );
        let b = create_node(
            &root,
            "document",
            "网关权限校验压测报告",
            "压测验证记录",
            vec!["网关鉴权"],
        );
        let unrelated = create_node(
            &root,
            "note",
            "食堂菜谱建议",
            "周三新增水果",
            vec!["行政"],
        );

        let DesktopView::KbReorganizeResult {
            mode,
            merged_nodes,
            created_edges,
            ..
        } = ask(
            &root,
            DesktopAction::KbReorganizeSelection {
                node_ids: vec![a.id.clone(), b.id.clone(), unrelated.id.clone()],
                mode: "auto_organize".into(),
                target_kind: None,
                target_project_id: None,
                new_project_title: None,
            },
        )
        .unwrap() else {
            panic!("expected KbReorganizeResult");
        };
        assert_eq!(mode, "auto_organize");
        assert_eq!(merged_nodes, 0);
        assert_eq!(created_edges, 1, "only the strongly overlapping pair should link");

        let snap = list_all(&root);
        assert!(
            snap.edges.iter().any(|e| {
                ((e.from == a.id && e.to == b.id) || (e.from == b.id && e.to == a.id))
                    && e.relation == "related_to"
            }),
            "related docs must be linked"
        );
        assert!(
            !snap
                .edges
                .iter()
                .any(|e| e.from == unrelated.id || e.to == unrelated.id),
            "unrelated node must NOT receive spam edges"
        );

        // Also test group_project delegation mode
        let DesktopView::KbReorganizeResult {
            mode: m_gp,
            updated_nodes,
            created_edges: e_gp,
            project_id,
            project_title,
            ..
        } = ask(
            &root,
            DesktopAction::KbReorganizeSelection {
                node_ids: vec![a.id.clone(), b.id.clone()],
                mode: "group_project".into(),
                target_kind: None,
                target_project_id: None,
                new_project_title: Some("网关治理专项".into()),
            },
        )
        .unwrap() else {
            panic!("expected KbReorganizeResult");
        };
        assert_eq!(m_gp, "group_project");
        assert_eq!(updated_nodes, 2);
        assert_eq!(e_gp, 2);
        assert!(project_id.is_some());
        assert_eq!(project_title.as_deref(), Some("网关治理专项"));
    }
}
