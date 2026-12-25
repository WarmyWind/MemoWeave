//! Bounded batched SQLite writes & O(1) active-node lookup cache for folder/watched ingestion.
use super::*;

/// Maximum rows written per single SQLite transaction chunk so WAL stays bounded
/// and interactive writes can cleanly interleave between chunks.
const KB_BATCH_CHUNK_SIZE: usize = 64;

/// Preloaded snapshot of active, non-deleted, non-merged KB nodes keyed by
/// `(kind, normalize_canonical_title(title))`, eliminating O(G * N) full-table scans
/// during folder organization and watched-folder incremental sync.
pub(crate) struct ActiveKbNodeLookup {
    by_kind_title: BTreeMap<(String, String), (u8, String)>,
}

impl ActiveKbNodeLookup {
    pub(crate) fn load(kb: &KbStore) -> Self {
        let merges = kb.list_merges().unwrap_or_default();
        let overrides = kb.list_overrides().unwrap_or_default();
        let nodes = kb.list_nodes(false).unwrap_or_default();
        let mut by_kind_title: BTreeMap<(String, String), (u8, String)> = BTreeMap::new();
        for node in nodes {
            if node.deleted {
                continue;
            }
            if KbStore::resolve_merge_target(&merges, &node.id) != node.id {
                continue;
            }
            let ov = overrides.get(&node.id);
            if ov.is_some_and(|o| o.deleted) {
                continue;
            }
            let effective_kind = ov.and_then(|o| o.kind.as_deref()).unwrap_or(&node.kind);
            let effective_title = ov
                .and_then(|o| o.title.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&node.title);
            let norm = crate::desktop_root::kb_curation::normalize_canonical_title(effective_title);
            if norm.is_empty() {
                continue;
            }
            let rank = Self::origin_rank(&node.origin, &node.id);
            let key = (effective_kind.to_owned(), norm);
            match by_kind_title.get(&key) {
                Some((best_rank, best_id)) if (*best_rank, best_id.as_str()) <= (rank, node.id.as_str()) => {}
                _ => {
                    by_kind_title.insert(key, (rank, node.id));
                }
            }
        }
        Self { by_kind_title }
    }

    fn origin_rank(origin: &str, id: &str) -> u8 {
        if origin == "manual" {
            0
        } else if id.starts_with("kb-folder-") {
            1
        } else if id.starts_with("kb-project:") || id.starts_with("kb-topic:") {
            2
        } else {
            3
        }
    }

    pub(crate) fn find(&self, kind: &str, title: &str) -> Option<String> {
        let norm = crate::desktop_root::kb_curation::normalize_canonical_title(title);
        if norm.is_empty() {
            return None;
        }
        self.by_kind_title
            .get(&(kind.to_owned(), norm))
            .map(|(_, id)| id.clone())
    }

    pub(crate) fn remember(&mut self, kind: &str, title: &str, id: &str, origin: &str) {
        let norm = crate::desktop_root::kb_curation::normalize_canonical_title(title);
        if norm.is_empty() {
            return;
        }
        let rank = Self::origin_rank(origin, id);
        let key = (kind.to_owned(), norm);
        match self.by_kind_title.get(&key) {
            Some((best_rank, best_id)) if (*best_rank, best_id.as_str()) <= (rank, id) => {}
            _ => {
                self.by_kind_title.insert(key, (rank, id.to_owned()));
            }
        }
    }
}

impl KbStore {
    /// Atomically merges and upserts a batch of KB nodes and edges in bounded chunks
    /// (<= 64 rows per transaction), reusing cached prepared statements and optionally
    /// yielding to interactive writers between chunks.
    pub fn upsert_nodes_and_edges_batch(
        &self,
        nodes: &[StoredKbNode],
        edges: &[StoredKbEdge],
        op: &str,
        background: bool,
    ) -> Result<(), UiError> {
        for chunk in nodes.chunks(KB_BATCH_CHUNK_SIZE) {
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for node in chunk {
                    let tags_json = serde_json::to_string(&node.tags).unwrap_or_else(|_| "[]".into());
                    let aliases_json = serde_json::to_string(&node.aliases).unwrap_or_else(|_| "[]".into());
                    let evidence_json = serde_json::to_string(&node.evidence_ids).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
                         ON CONFLICT(id) DO UPDATE SET kind=excluded.kind,title=excluded.title,summary=excluded.summary,tags_json=excluded.tags_json,aliases_json=excluded.aliases_json,project_id=excluded.project_id,role=excluded.role,identity=excluded.identity,verified=excluded.verified,evidence_json=excluded.evidence_json,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
                        rusqlite::params![
                            node.id,
                            node.kind,
                            node.title,
                            node.summary,
                            tags_json,
                            aliases_json,
                            node.project_id,
                            node.role,
                            node.identity,
                            i32::from(node.verified),
                            node.origin,
                            evidence_json,
                            node.created_ms,
                            node.updated_ms,
                            i32::from(node.deleted),
                        ],
                    )?;
                    sync_node_index_tx(tx, &node.id, node.updated_ms)?;
                }
                Ok(serde_json::json!({"nodes": chunk.len()}))
            };
            if background {
                self.commit_background(op, &chunk.len(), apply)?;
            } else {
                self.commit(op, &chunk.len(), apply)?;
            }
        }
        for chunk in edges.chunks(KB_BATCH_CHUNK_SIZE) {
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for edge in chunk {
                    let evidence_json =
                        serde_json::to_string(&edge.evidence_ids).unwrap_or_else(|_| "[]".into());
                    tx.execute(
                        "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                         ON CONFLICT(id) DO UPDATE SET from_id=excluded.from_id,to_id=excluded.to_id,relation=excluded.relation,relation_label=excluded.relation_label,note=excluded.note,evidence_json=excluded.evidence_json,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
                        rusqlite::params![
                            edge.id,
                            edge.from_id,
                            edge.to_id,
                            edge.relation,
                            edge.relation_label,
                            edge.note,
                            edge.origin,
                            evidence_json,
                            edge.created_ms,
                            edge.updated_ms,
                            i32::from(edge.deleted),
                        ],
                    )?;
                }
                Ok(serde_json::json!({"edges": chunk.len()}))
            };
            if background {
                self.commit_background(op, &chunk.len(), apply)?;
            } else {
                self.commit(op, &chunk.len(), apply)?;
            }
        }
        Ok(())
    }

    /// Upserts timeline entries in bounded transactional chunks, preserving existing row IDs
    /// and `created_ms` when a non-null `dedupe_key` already exists (idempotent re-sync).
    pub fn upsert_timeline_entries_batch(
        &self,
        entries: &[StoredTimelineEntry],
        op: &str,
        background: bool,
    ) -> Result<(), UiError> {
        for chunk in entries.chunks(KB_BATCH_CHUNK_SIZE) {
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for entry in chunk {
                    let tags_json =
                        serde_json::to_string(&entry.tags).unwrap_or_else(|_| "[]".into());
                    let person_ids_json =
                        serde_json::to_string(&entry.person_ids).unwrap_or_else(|_| "[]".into());
                    let all_refs = entry.all_source_refs();
                    let source_ref_json = match all_refs.len() {
                        0 => None,
                        1 => serde_json::to_string(&all_refs[0]).ok(),
                        _ => serde_json::to_string(&all_refs).ok(),
                    };
                    let mut effective_id = entry.id.to_string();
                    let mut effective_created = entry.created_ms;
                    if let Some(ref dk) = entry.dedupe_key {
                        let existing: Vec<(String, i64)> = tx.query_map(
                            "SELECT id, created_ms FROM kbg_timeline_entries WHERE dedupe_key=?1 LIMIT 1",
                            rusqlite::params![dk],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )?;
                        if let Some((eid, c_ms)) = existing.into_iter().next() {
                            effective_id = eid;
                            effective_created = c_ms;
                        }
                    }
                    tx.execute(
                        "INSERT INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
                         ON CONFLICT(id) DO UPDATE SET entry_type=excluded.entry_type,source_type=excluded.source_type,title=excluded.title,body=excluded.body,occurred_date=excluded.occurred_date,occurred_time=excluded.occurred_time,occurred_ms=excluded.occurred_ms,tags_json=excluded.tags_json,project_id=excluded.project_id,person_ids_json=excluded.person_ids_json,todo_status=excluded.todo_status,source_ref_json=excluded.source_ref_json,source_label=excluded.source_label,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
                        rusqlite::params![
                            effective_id,
                            entry.entry_type,
                            entry.source_type,
                            entry.title,
                            entry.body,
                            entry.occurred_date,
                            entry.occurred_time,
                            entry.occurred_ms,
                            tags_json,
                            entry.project_id,
                            person_ids_json,
                            entry.todo_status,
                            source_ref_json,
                            entry.source_label,
                            entry.dedupe_key,
                            effective_created,
                            entry.updated_ms,
                            i32::from(entry.deleted),
                        ],
                    )?;
                }
                Ok(serde_json::json!({"timeline_entries": chunk.len()}))
            };
            if background {
                self.commit_background(op, &chunk.len(), apply)?;
            } else {
                self.commit(op, &chunk.len(), apply)?;
            }
        }
        Ok(())
    }

    /// Soft-deletes timeline entries matched by `dedupe_key` (via `kbg_timeline_dedupe_idx`)
    /// in bounded transactional chunks.
    pub fn soft_delete_timeline_entries_by_dedupe_keys_batch(
        &self,
        dedupe_keys: &[String],
        ts: i64,
        background: bool,
    ) -> Result<u32, UiError> {
        if dedupe_keys.is_empty() {
            return Ok(0);
        }
        let mut deleted_total = 0u32;
        for chunk in dedupe_keys.chunks(KB_BATCH_CHUNK_SIZE) {
            let mut chunk_deleted = 0u32;
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for dk in chunk {
                    let changed = tx.execute(
                        "UPDATE kbg_timeline_entries SET deleted=1, updated_ms=?2 WHERE dedupe_key=?1 AND deleted=0",
                        rusqlite::params![dk, ts],
                    )?;
                    chunk_deleted += changed as u32;
                }
                Ok(serde_json::json!({"deleted_timeline": chunk_deleted}))
            };
            if background {
                self.commit_background("soft_delete_timeline_dedupe_batch", &chunk, apply)?;
            } else {
                self.commit("soft_delete_timeline_dedupe_batch", &chunk, apply)?;
            }
            deleted_total += chunk_deleted;
        }
        Ok(deleted_total)
    }

    /// Soft-deletes a batch of KB nodes (and removes their FTS/vector index rows)
    /// in bounded transactional chunks.
    pub fn soft_delete_nodes_batch(
        &self,
        node_ids: &[String],
        ts: i64,
        background: bool,
    ) -> Result<u32, UiError> {
        let mut deleted_total = 0u32;
        for chunk in node_ids.chunks(KB_BATCH_CHUNK_SIZE) {
            let mut chunk_deleted = 0u32;
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for nid in chunk {
                    let changed = tx.execute(
                        "UPDATE kbg_nodes SET deleted=1, updated_ms=?2 WHERE id=?1 AND deleted=0",
                        rusqlite::params![nid, ts],
                    )?;
                    if changed > 0 {
                        remove_node_index_tx(tx, nid)?;
                        chunk_deleted += 1;
                    }
                }
                Ok(serde_json::json!({"deleted": chunk_deleted}))
            };
            if background {
                self.commit_background("soft_delete_nodes_batch", &chunk, apply)?;
            } else {
                self.commit("soft_delete_nodes_batch", &chunk, apply)?;
            }
            deleted_total += chunk_deleted;
        }
        Ok(deleted_total)
    }

    /// Batch-deletes multiple edges in a single transaction.
    pub fn mark_edges_deleted_batch(&self, edge_ids: &[String]) -> Result<u32, UiError> {
        if edge_ids.is_empty() {
            return Ok(0);
        }
        let ts = now_ms();
        let count = edge_ids.len() as u32;
        self.commit("delete_edges_batch", &edge_ids, |tx| {
            for edge_id in edge_ids {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![edge_id, ts],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO kbg_deleted_edges(edge_key, deleted_ms) VALUES(?1,?2)",
                    rusqlite::params![edge_id, ts],
                )?;
            }
            Ok(serde_json::json!({"deleted_edges": count}))
        })?;
        Ok(count)
    }
}
