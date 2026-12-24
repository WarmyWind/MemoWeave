//! Track 24B: Bounded in-memory Knowledge Graph Edit Undo / Redo stack (`MAX_UNDO_DEPTH = 30`).
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{
        KbStore, StoredArchive, StoredKbEdge, StoredKbNode, StoredNodeOverride, now_ms,
        remove_node_index_tx, sync_node_index_tx,
    },
};
use memoweave_desktop::{DesktopView, KbArchiveTarget, KbUndoState, UiError, error};
use memoweave_domain::EntityId;
use memoweave_storage::rusqlite;
use std::collections::VecDeque;

pub(crate) const MAX_UNDO_DEPTH: usize = 30;

#[derive(Debug, Clone)]
pub(crate) struct BatchDeletedNode {
    pub node_id: String,
    pub is_stored: bool,
    pub before_override: Option<StoredNodeOverride>,
}

#[derive(Debug, Clone)]
pub(crate) enum KbUndoOp {
    CreateNode {
        node: StoredKbNode,
        project_edge: Option<StoredKbEdge>,
    },
    UpdateStoredNode {
        before: StoredKbNode,
        after: StoredKbNode,
    },
    UpdateNodeOverride {
        node_id: String,
        before: Option<StoredNodeOverride>,
        after: StoredNodeOverride,
    },
    DeleteNode {
        node_id: String,
        is_stored: bool,
        before_override: Option<StoredNodeOverride>,
        incident_edge_ids: Vec<String>,
    },
    BatchDeleteNodes {
        nodes: Vec<BatchDeletedNode>,
        incident_edge_ids: Vec<String>,
    },
    CreateEdge {
        edge: StoredKbEdge,
    },
    DeleteEdge {
        edge_id: String,
        before_stored: Option<StoredKbEdge>,
    },
    SetArchive {
        before: Vec<(KbArchiveTarget, Option<StoredArchive>)>,
        after: Vec<(KbArchiveTarget, StoredArchive)>,
    },
    MergeNodes {
        keep_id: String,
        merged_pairs: Vec<(String, String)>,
        redirected_entities: Vec<(EntityId, EntityId)>,
        chained_merges_before: Vec<(String, String, String)>,
        before_merged_nodes: Vec<StoredKbNode>,
        before_keep_node: Option<StoredKbNode>,
        after_keep_node: Option<StoredKbNode>,
        before_keep_override: Option<StoredNodeOverride>,
        after_keep_override: Option<StoredNodeOverride>,
        before_edges: Vec<StoredKbEdge>,
        after_edges: Vec<StoredKbEdge>,
        before_timeline_persons: Vec<(EntityId, Vec<String>)>,
        after_timeline_persons: Vec<(EntityId, Vec<String>)>,
        before_project_nodes: Vec<(String, Option<String>)>,
        after_project_nodes: Vec<(String, Option<String>)>,
        before_project_overrides: Vec<(String, Option<String>)>,
        after_project_overrides: Vec<(String, Option<String>)>,
        before_timeline_projects: Vec<(EntityId, Option<String>)>,
        after_timeline_projects: Vec<(EntityId, Option<String>)>,
        proposal_id: Option<String>,
    },
    UpdateTimelineLink {
        entry_id: EntityId,
        before_project_id: Option<String>,
        after_project_id: Option<String>,
        before_person_ids: Vec<String>,
        after_person_ids: Vec<String>,
    },
    Compound {
        ops: Vec<KbUndoOp>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct KbUndoEntry {
    pub label: String,
    pub op: KbUndoOp,
}

#[derive(Debug, Default)]
pub(crate) struct KbUndoStack {
    undo: VecDeque<KbUndoEntry>,
    redo: Vec<KbUndoEntry>,
}

impl KbUndoStack {
    pub fn push(&mut self, label: impl Into<String>, op: KbUndoOp) {
        self.redo.clear();
        self.undo.push_back(KbUndoEntry {
            label: label.into(),
            op,
        });
        while self.undo.len() > MAX_UNDO_DEPTH {
            self.undo.pop_front();
        }
    }

    pub fn attach_proposal_to_latest(&mut self, proposal_id: String) {
        if let Some(last) = self.undo.back_mut()
            && let KbUndoOp::MergeNodes { proposal_id: slot, .. } = &mut last.op
            && slot.is_none()
        {
            *slot = Some(proposal_id);
        }
    }

    pub fn state(&self) -> KbUndoState {
        KbUndoState {
            can_undo: !self.undo.is_empty(),
            can_redo: !self.redo.is_empty(),
            undo_label: self.undo.back().map(|e| e.label.clone()),
            redo_label: self.redo.last().map(|e| e.label.clone()),
            undo_depth: self.undo.len() as u32,
            redo_depth: self.redo.len() as u32,
        }
    }
}

pub(crate) fn upsert_node_tx(
    tx: &memoweave_storage::TxContext<'_>,
    node: &StoredKbNode,
    ts: i64,
) -> memoweave_storage::Result<()> {
    let tags_json = serde_json::to_string(&node.tags).unwrap_or_else(|_| "[]".into());
    let aliases_json = serde_json::to_string(&node.aliases).unwrap_or_else(|_| "[]".into());
    let ev_json = serde_json::to_string(&node.evidence_ids).unwrap_or_else(|_| "[]".into());
    let restored_updated_ms = if node.updated_ms > 0 { node.updated_ms } else { ts };
    tx.execute(
        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
         ON CONFLICT(id) DO UPDATE SET kind=excluded.kind,title=excluded.title,summary=excluded.summary,tags_json=excluded.tags_json,aliases_json=excluded.aliases_json,project_id=excluded.project_id,role=excluded.role,identity=excluded.identity,verified=excluded.verified,evidence_json=excluded.evidence_json,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
        rusqlite::params![
            node.id, node.kind, node.title, node.summary, tags_json, aliases_json,
            node.project_id, node.role, node.identity, i32::from(node.verified),
            node.origin, ev_json, node.created_ms, restored_updated_ms, i32::from(node.deleted),
        ],
    )?;
    sync_node_index_tx(tx, &node.id, ts)
}

pub(crate) fn upsert_override_tx(
    tx: &memoweave_storage::TxContext<'_>,
    ov: &StoredNodeOverride,
    ts: i64,
) -> memoweave_storage::Result<()> {
    let tags_json = ov.tags.as_ref().map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into()));
    let aliases_json = ov.aliases.as_ref().map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into()));
    let ev_json = ov.evidence_ids.as_ref().map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into()));
    tx.execute(
        "INSERT INTO kbg_node_overrides(node_id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,evidence_json,deleted,updated_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
         ON CONFLICT(node_id) DO UPDATE SET kind=excluded.kind,title=excluded.title,summary=excluded.summary,tags_json=excluded.tags_json,aliases_json=excluded.aliases_json,project_id=excluded.project_id,role=excluded.role,identity=excluded.identity,verified=excluded.verified,evidence_json=excluded.evidence_json,deleted=excluded.deleted,updated_ms=excluded.updated_ms",
        rusqlite::params![
            ov.node_id, ov.kind, ov.title, ov.summary, tags_json, aliases_json,
            ov.project_id, ov.role, ov.identity, ov.verified.map(i32::from),
            ev_json, i32::from(ov.deleted), ts,
        ],
    )?;
    sync_node_index_tx(tx, &ov.node_id, ts)
}

pub(crate) fn upsert_edge_tx(
    tx: &memoweave_storage::TxContext<'_>,
    edge: &StoredKbEdge,
    ts: i64,
) -> memoweave_storage::Result<()> {
    let ev_json = serde_json::to_string(&edge.evidence_ids).unwrap_or_else(|_| "[]".into());
    tx.execute(
        "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
         ON CONFLICT(id) DO UPDATE SET from_id=excluded.from_id,to_id=excluded.to_id,relation=excluded.relation,relation_label=excluded.relation_label,note=excluded.note,evidence_json=excluded.evidence_json,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
        rusqlite::params![
            edge.id, edge.from_id, edge.to_id, edge.relation, edge.relation_label,
            edge.note, edge.origin, ev_json, edge.created_ms, ts, i32::from(edge.deleted),
        ],
    )?;
    Ok(())
}

fn apply_archive_slot_tx(
    tx: &memoweave_storage::TxContext<'_>,
    target: &KbArchiveTarget,
    arch: Option<&StoredArchive>,
    ts: i64,
) -> memoweave_storage::Result<()> {
    if let Some(a) = arch {
        tx.execute(
            "INSERT INTO kbg_archives(target_kind,target_id,archived,archived_at,archive_bucket,archive_reason,updated_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(target_kind,target_id) DO UPDATE SET archived=excluded.archived,archived_at=excluded.archived_at,archive_bucket=excluded.archive_bucket,archive_reason=excluded.archive_reason,updated_ms=excluded.updated_ms",
            rusqlite::params![
                target.target_kind, target.target_id, i32::from(a.archived),
                a.archived_at, a.archive_bucket, a.archive_reason, ts,
            ],
        )?;
    } else {
        tx.execute(
            "DELETE FROM kbg_archives WHERE target_kind=?1 AND target_id=?2",
            rusqlite::params![target.target_kind, target.target_id],
        )?;
    }
    if target.target_kind == "node" {
        sync_node_index_tx(tx, &target.target_id, ts)?;
    }
    Ok(())
}

fn apply_kb_undo_tx(
    tx: &memoweave_storage::TxContext<'_>,
    op: &KbUndoOp,
    ts: i64,
) -> memoweave_storage::Result<()> {
    match op {
        KbUndoOp::CreateNode { node, project_edge } => {
            tx.execute(
                "UPDATE kbg_nodes SET deleted=1, updated_ms=?2 WHERE id=?1",
                rusqlite::params![node.id, ts],
            )?;
            remove_node_index_tx(tx, &node.id)?;
            if let Some(pe) = project_edge {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![pe.id, ts],
                )?;
            }
        }
        KbUndoOp::UpdateStoredNode { before, .. } => upsert_node_tx(tx, before, ts)?,
        KbUndoOp::UpdateNodeOverride { node_id, before, .. } => {
            if let Some(ov) = before {
                upsert_override_tx(tx, ov, ts)?;
            } else {
                tx.execute("DELETE FROM kbg_node_overrides WHERE node_id=?1", [node_id])?;
                sync_node_index_tx(tx, node_id, ts)?;
            }
        }
        KbUndoOp::DeleteNode {
            node_id,
            is_stored,
            before_override,
            incident_edge_ids,
        } => {
            if *is_stored {
                tx.execute(
                    "UPDATE kbg_nodes SET deleted=0, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![node_id, ts],
                )?;
            } else if let Some(ov) = before_override {
                upsert_override_tx(tx, ov, ts)?;
            } else {
                tx.execute("DELETE FROM kbg_node_overrides WHERE node_id=?1", [node_id])?;
            }
            for eid in incident_edge_ids {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=0, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![eid, ts],
                )?;
            }
            sync_node_index_tx(tx, node_id, ts)?;
        }
        KbUndoOp::BatchDeleteNodes {
            nodes,
            incident_edge_ids,
        } => {
            for item in nodes {
                if item.is_stored {
                    tx.execute(
                        "UPDATE kbg_nodes SET deleted=0, updated_ms=?2 WHERE id=?1",
                        rusqlite::params![item.node_id, ts],
                    )?;
                } else if let Some(ov) = &item.before_override {
                    upsert_override_tx(tx, ov, ts)?;
                } else {
                    tx.execute(
                        "DELETE FROM kbg_node_overrides WHERE node_id=?1",
                        [&item.node_id],
                    )?;
                }
                sync_node_index_tx(tx, &item.node_id, ts)?;
            }
            for eid in incident_edge_ids {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=0, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![eid, ts],
                )?;
            }
        }
        KbUndoOp::CreateEdge { edge } => {
            tx.execute(
                "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                rusqlite::params![edge.id, ts],
            )?;
        }
        KbUndoOp::DeleteEdge {
            edge_id,
            before_stored,
        } => {
            tx.execute("DELETE FROM kbg_deleted_edges WHERE edge_key=?1", [edge_id])?;
            if let Some(e) = before_stored {
                upsert_edge_tx(tx, e, ts)?;
            }
        }
        KbUndoOp::SetArchive { before, .. } => {
            for (t, a) in before {
                apply_archive_slot_tx(tx, t, a.as_ref(), ts)?;
            }
        }
        KbUndoOp::MergeNodes {
            keep_id,
            merged_pairs,
            chained_merges_before,
            before_merged_nodes,
            before_keep_node,
            before_keep_override,
            before_edges,
            before_timeline_persons,
            before_project_nodes,
            before_project_overrides,
            before_timeline_projects,
            proposal_id,
            ..
        } => {
            for (mid, _) in merged_pairs {
                tx.execute("DELETE FROM kbg_node_merges WHERE merged_id=?1", [mid])?;
            }
            for (mid, old_target, lbl) in chained_merges_before {
                tx.execute(
                    "INSERT OR REPLACE INTO kbg_node_merges(merged_id,target_id,merged_label,merged_ms) VALUES(?1,?2,?3,?4)",
                    rusqlite::params![mid, old_target, lbl, ts],
                )?;
            }
            for mn in before_merged_nodes {
                upsert_node_tx(tx, mn, ts)?;
            }
            if let Some(kn) = before_keep_node {
                upsert_node_tx(tx, kn, ts)?;
            } else if let Some(ov) = before_keep_override {
                upsert_override_tx(tx, ov, ts)?;
            } else {
                tx.execute("DELETE FROM kbg_node_overrides WHERE node_id=?1", [keep_id])?;
                sync_node_index_tx(tx, keep_id, ts)?;
            }
            for e in before_edges {
                upsert_edge_tx(tx, e, ts)?;
            }
            for (eid, pids) in before_timeline_persons {
                let pj = serde_json::to_string(pids).unwrap_or_else(|_| "[]".into());
                tx.execute(
                    "UPDATE kbg_timeline_entries SET person_ids_json=?2, updated_ms=?3 WHERE id=?1",
                    rusqlite::params![eid.to_string(), pj, ts],
                )?;
            }
            for (nid, pid) in before_project_nodes {
                tx.execute(
                    "UPDATE kbg_nodes SET project_id=?2 WHERE id=?1",
                    rusqlite::params![nid, pid],
                )?;
            }
            for (nid, pid) in before_project_overrides {
                tx.execute(
                    "UPDATE kbg_node_overrides SET project_id=?2 WHERE node_id=?1",
                    rusqlite::params![nid, pid],
                )?;
            }
            for (eid, pid) in before_timeline_projects {
                tx.execute(
                    "UPDATE kbg_timeline_entries SET project_id=?2 WHERE id=?1",
                    rusqlite::params![eid.to_string(), pid],
                )?;
            }
            if let Some(pid) = proposal_id {
                tx.execute(
                    "UPDATE kbg_groom_proposals SET status='pending', resolved_ms=NULL, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![pid, ts],
                )?;
            }
        }
        KbUndoOp::UpdateTimelineLink {
            entry_id,
            before_project_id,
            before_person_ids,
            ..
        } => {
            let pj = serde_json::to_string(before_person_ids).unwrap_or_else(|_| "[]".into());
            tx.execute(
                "UPDATE kbg_timeline_entries SET project_id=?2, person_ids_json=?3, updated_ms=?4 WHERE id=?1",
                rusqlite::params![entry_id.to_string(), before_project_id, pj, ts],
            )?;
        }
        KbUndoOp::Compound { ops } => {
            for sub in ops.iter().rev() {
                apply_kb_undo_tx(tx, sub, ts)?;
            }
        }
    }
    Ok(())
}

fn apply_kb_redo_tx(
    tx: &memoweave_storage::TxContext<'_>,
    op: &KbUndoOp,
    ts: i64,
) -> memoweave_storage::Result<()> {
    match op {
        KbUndoOp::CreateNode { node, project_edge } => {
            upsert_node_tx(tx, node, ts)?;
            if let Some(pe) = project_edge {
                upsert_edge_tx(tx, pe, ts)?;
            }
        }
        KbUndoOp::UpdateStoredNode { after, .. } => upsert_node_tx(tx, after, ts)?,
        KbUndoOp::UpdateNodeOverride { after, .. } => upsert_override_tx(tx, after, ts)?,
        KbUndoOp::DeleteNode {
            node_id,
            is_stored,
            incident_edge_ids,
            ..
        } => {
            if *is_stored {
                tx.execute(
                    "UPDATE kbg_nodes SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![node_id, ts],
                )?;
            } else {
                tx.execute(
                    "INSERT INTO kbg_node_overrides(node_id,deleted,updated_ms) VALUES(?1,1,?2)
                     ON CONFLICT(node_id) DO UPDATE SET deleted=1, updated_ms=excluded.updated_ms",
                    rusqlite::params![node_id, ts],
                )?;
            }
            for eid in incident_edge_ids {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![eid, ts],
                )?;
            }
            remove_node_index_tx(tx, node_id)?;
        }
        KbUndoOp::BatchDeleteNodes {
            nodes,
            incident_edge_ids,
        } => {
            for item in nodes {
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
            for eid in incident_edge_ids {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![eid, ts],
                )?;
            }
        }
        KbUndoOp::CreateEdge { edge } => {
            tx.execute(
                "DELETE FROM kbg_deleted_edges WHERE edge_key=?1",
                [&edge.id],
            )?;
            upsert_edge_tx(tx, edge, ts)?;
        }
        KbUndoOp::DeleteEdge { edge_id, .. } => {
            tx.execute(
                "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                rusqlite::params![edge_id, ts],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO kbg_deleted_edges(edge_key, deleted_ms) VALUES(?1,?2)",
                rusqlite::params![edge_id, ts],
            )?;
        }
        KbUndoOp::SetArchive { after, .. } => {
            for (t, a) in after {
                apply_archive_slot_tx(tx, t, Some(a), ts)?;
            }
        }
        KbUndoOp::MergeNodes {
            keep_id,
            merged_pairs,
            after_keep_node,
            after_keep_override,
            after_edges,
            after_timeline_persons,
            after_project_nodes,
            after_project_overrides,
            after_timeline_projects,
            proposal_id,
            ..
        } => {
            for (mid, label) in merged_pairs {
                tx.execute(
                    "INSERT OR REPLACE INTO kbg_node_merges(merged_id,target_id,merged_label,merged_ms) VALUES(?1,?2,?3,?4)",
                    rusqlite::params![mid, keep_id, label, ts],
                )?;
                tx.execute(
                    "UPDATE kbg_nodes SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![mid, ts],
                )?;
                remove_node_index_tx(tx, mid)?;
                tx.execute(
                    "UPDATE kbg_node_merges SET target_id=?1 WHERE target_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
            }
            if let Some(kn) = after_keep_node {
                upsert_node_tx(tx, kn, ts)?;
            } else if let Some(ov) = after_keep_override {
                upsert_override_tx(tx, ov, ts)?;
            }
            for e in after_edges {
                upsert_edge_tx(tx, e, ts)?;
            }
            for (eid, pids) in after_timeline_persons {
                let pj = serde_json::to_string(pids).unwrap_or_else(|_| "[]".into());
                tx.execute(
                    "UPDATE kbg_timeline_entries SET person_ids_json=?2, updated_ms=?3 WHERE id=?1",
                    rusqlite::params![eid.to_string(), pj, ts],
                )?;
            }
            for (nid, pid) in after_project_nodes {
                tx.execute(
                    "UPDATE kbg_nodes SET project_id=?2 WHERE id=?1",
                    rusqlite::params![nid, pid],
                )?;
            }
            for (nid, pid) in after_project_overrides {
                tx.execute(
                    "UPDATE kbg_node_overrides SET project_id=?2 WHERE node_id=?1",
                    rusqlite::params![nid, pid],
                )?;
            }
            for (eid, pid) in after_timeline_projects {
                tx.execute(
                    "UPDATE kbg_timeline_entries SET project_id=?2 WHERE id=?1",
                    rusqlite::params![eid.to_string(), pid],
                )?;
            }
            if let Some(pid) = proposal_id {
                tx.execute(
                    "UPDATE kbg_groom_proposals SET status='merged', resolved_ms=?2, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![pid, ts],
                )?;
            }
        }
        KbUndoOp::UpdateTimelineLink {
            entry_id,
            after_project_id,
            after_person_ids,
            ..
        } => {
            let pj = serde_json::to_string(after_person_ids).unwrap_or_else(|_| "[]".into());
            tx.execute(
                "UPDATE kbg_timeline_entries SET project_id=?2, person_ids_json=?3, updated_ms=?4 WHERE id=?1",
                rusqlite::params![entry_id.to_string(), after_project_id, pj, ts],
            )?;
        }
        KbUndoOp::Compound { ops } => {
            for sub in ops {
                apply_kb_redo_tx(tx, sub, ts)?;
            }
        }
    }
    Ok(())
}

impl KbStore {
    pub(crate) fn apply_kb_undo(&self, op: &KbUndoOp) -> Result<(), UiError> {
        let ts = now_ms();
        self.commit_kbg("kb_undo", &ts, |tx| {
            apply_kb_undo_tx(tx, op, ts)?;
            Ok(serde_json::json!({"ok": true}))
        })?;
        Ok(())
    }

    pub(crate) fn apply_kb_redo(&self, op: &KbUndoOp) -> Result<(), UiError> {
        let ts = now_ms();
        self.commit_kbg("kb_redo", &ts, |tx| {
            apply_kb_redo_tx(tx, op, ts)?;
            Ok(serde_json::json!({"ok": true}))
        })?;
        Ok(())
    }
}

impl DesktopRoot {
    pub(crate) fn record_kb_undo(&self, label: impl Into<String>, op: KbUndoOp) {
        if let Ok(mut stack) = self.kb_undo_lock() {
            stack.push(label, op);
        }
    }

    pub(crate) fn attach_groom_proposal_to_undo(&self, proposal_id: &str) {
        if let Ok(mut stack) = self.kb_undo_lock() {
            stack.attach_proposal_to_latest(proposal_id.to_owned());
        }
    }

    pub(crate) fn get_kb_undo_state_impl(&self) -> Result<KbUndoState, UiError> {
        let stack = self
            .kb_undo_lock()
            .map_err(|_| error("kb_undo_unavailable", "撤销栈暂时不可用。"))?;
        Ok(stack.state())
    }

    fn apply_memory_undo_side_effects(&self, op: &KbUndoOp) {
        match op {
            KbUndoOp::MergeNodes {
                redirected_entities,
                ..
            } => {
                for &(from_eid, _) in redirected_entities.iter().rev() {
                    self.split_memory_entity_for_undo(from_eid);
                }
            }
            KbUndoOp::Compound { ops } => {
                for sub in ops.iter().rev() {
                    self.apply_memory_undo_side_effects(sub);
                }
            }
            _ => {}
        }
    }

    fn apply_memory_redo_side_effects(&self, op: &KbUndoOp) {
        match op {
            KbUndoOp::MergeNodes {
                redirected_entities,
                ..
            } => {
                for &(from_eid, keep_eid) in redirected_entities {
                    self.merge_memory_entity_for_redo(from_eid, keep_eid);
                }
            }
            KbUndoOp::Compound { ops } => {
                for sub in ops {
                    self.apply_memory_redo_side_effects(sub);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn undo_kb_action_impl(&self) -> Result<DesktopView, UiError> {
        let entry = {
            let mut stack = self
                .kb_undo_lock()
                .map_err(|_| error("kb_undo_unavailable", "撤销栈暂时不可用。"))?;
            stack
                .undo
                .pop_back()
                .ok_or_else(|| error("kb_undo_empty", "当前没有可撤销的图谱操作。"))?
        };
        if let Err(err) = self.kb_store_ref().apply_kb_undo(&entry.op) {
            if let Ok(mut stack) = self.kb_undo_lock() {
                stack.undo.push_back(entry);
            }
            return Err(err);
        }
        self.apply_memory_undo_side_effects(&entry.op);
        let label = entry.label.clone();
        let state = {
            let mut stack = self
                .kb_undo_lock()
                .map_err(|_| error("kb_undo_unavailable", "撤销栈暂时不可用。"))?;
            stack.redo.push(entry);
            stack.state()
        };
        Ok(DesktopView::KbUndoApplied {
            direction: "undo".into(),
            label,
            state,
        })
    }

    pub(crate) fn redo_kb_action_impl(&self) -> Result<DesktopView, UiError> {
        let entry = {
            let mut stack = self
                .kb_undo_lock()
                .map_err(|_| error("kb_undo_unavailable", "撤销栈暂时不可用。"))?;
            stack
                .redo
                .pop()
                .ok_or_else(|| error("kb_redo_empty", "当前没有可重做的图谱操作。"))?
        };
        if let Err(err) = self.kb_store_ref().apply_kb_redo(&entry.op) {
            if let Ok(mut stack) = self.kb_undo_lock() {
                stack.redo.push(entry);
            }
            return Err(err);
        }
        self.apply_memory_redo_side_effects(&entry.op);
        let label = entry.label.clone();
        let state = {
            let mut stack = self
                .kb_undo_lock()
                .map_err(|_| error("kb_undo_unavailable", "撤销栈暂时不可用。"))?;
            stack.undo.push_back(entry);
            stack.state()
        };
        Ok(DesktopView::KbUndoApplied {
            direction: "redo".into(),
            label,
            state,
        })
    }
}
