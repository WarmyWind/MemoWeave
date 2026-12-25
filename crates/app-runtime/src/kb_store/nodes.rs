//! Knowledge Base node, override, edge, soft-delete, and undo-restore CRUD operations.
use super::*;

impl KbStore {
    pub fn upsert_node(&self, node: &StoredKbNode) -> Result<(), UiError> {
        let tags_json = serde_json::to_string(&node.tags).unwrap_or_else(|_| "[]".into());
        let aliases_json = serde_json::to_string(&node.aliases).unwrap_or_else(|_| "[]".into());
        let evidence_json =
            serde_json::to_string(&node.evidence_ids).unwrap_or_else(|_| "[]".into());
        self.commit("upsert_node", node, |tx| {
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
            Ok(serde_json::json!({"id": node.id}))
        })?;
        Ok(())
    }

    pub fn get_node(&self, id: &str) -> Result<Option<StoredKbNode>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted FROM kbg_nodes WHERE id=?1",
                    [id],
                    |r| {
                        Ok(StoredKbNode {
                            id: r.get(0)?,
                            kind: r.get(1)?,
                            title: r.get(2)?,
                            summary: r.get(3)?,
                            tags: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                            aliases: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                            project_id: r.get(6)?,
                            role: r.get(7)?,
                            identity: r.get(8)?,
                            verified: r.get::<_, i32>(9)? != 0,
                            origin: r.get(10)?,
                            evidence_ids: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
                            created_ms: r.get(12)?,
                            updated_ms: r.get(13)?,
                            deleted: r.get::<_, i32>(14)? != 0,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    pub fn list_nodes(&self, include_deleted: bool) -> Result<Vec<StoredKbNode>, UiError> {
        let sql = if include_deleted {
            "SELECT id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted FROM kbg_nodes ORDER BY created_ms DESC"
        } else {
            "SELECT id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted FROM kbg_nodes WHERE deleted=0 ORDER BY created_ms DESC"
        };
        self.reader
            .query(|db| {
                db.query_map(sql, [], Self::map_node_row)
            })
            .map_err(|_| kb_err())
    }

    /// Indexed query using `kbg_nodes_kind_active_idx` (`WHERE deleted=0 AND kind=?1 ORDER BY updated_ms DESC LIMIT ?2`)
    /// so project/person lookups never scan document/fact/topic rows.
    pub fn list_active_nodes_by_kind(
        &self,
        kinds: &[&str],
        limit_per_kind: usize,
    ) -> Result<Vec<StoredKbNode>, UiError> {
        if kinds.is_empty() || limit_per_kind == 0 {
            return Ok(Vec::new());
        }
        let lim = limit_per_kind.min(i64::MAX as usize) as i64;
        self.reader
            .query(|db| {
                let mut out = Vec::new();
                for &kind in kinds {
                    let rows = db.query_map(
                        "SELECT id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted
                         FROM kbg_nodes
                         WHERE deleted=0 AND kind=?1
                         ORDER BY updated_ms DESC
                         LIMIT ?2",
                        rusqlite::params![kind, lim],
                        Self::map_node_row,
                    )?;
                    out.extend(rows);
                }
                Ok(out)
            })
            .map_err(|_| kb_err())
    }

    fn map_node_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredKbNode> {
        Ok(StoredKbNode {
            id: r.get(0)?,
            kind: r.get(1)?,
            title: r.get(2)?,
            summary: r.get(3)?,
            tags: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
            aliases: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
            project_id: r.get(6)?,
            role: r.get(7)?,
            identity: r.get(8)?,
            verified: r.get::<_, i32>(9)? != 0,
            origin: r.get(10)?,
            evidence_ids: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
            created_ms: r.get(12)?,
            updated_ms: r.get(13)?,
            deleted: r.get::<_, i32>(14)? != 0,
        })
    }

    pub fn upsert_override(&self, ov: &StoredNodeOverride) -> Result<(), UiError> {
        let tags_json = ov.tags.as_ref().map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into()));
        let aliases_json = ov.aliases.as_ref().map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into()));
        let evidence_json = ov.evidence_ids.as_ref().map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into()));
        self.commit("upsert_override", ov, |tx| {
            tx.execute(
                "INSERT INTO kbg_node_overrides(node_id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,evidence_json,deleted,updated_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
                 ON CONFLICT(node_id) DO UPDATE SET kind=excluded.kind,title=excluded.title,summary=excluded.summary,tags_json=excluded.tags_json,aliases_json=excluded.aliases_json,project_id=excluded.project_id,role=excluded.role,identity=excluded.identity,verified=excluded.verified,evidence_json=excluded.evidence_json,deleted=excluded.deleted,updated_ms=excluded.updated_ms",
                rusqlite::params![
                    ov.node_id,
                    ov.kind,
                    ov.title,
                    ov.summary,
                    tags_json,
                    aliases_json,
                    ov.project_id,
                    ov.role,
                    ov.identity,
                    ov.verified.map(i32::from),
                    evidence_json,
                    i32::from(ov.deleted),
                    ov.updated_ms,
                ],
            )?;
            sync_node_index_tx(tx, &ov.node_id, ov.updated_ms)?;
            Ok(serde_json::json!({"node_id": ov.node_id}))
        })?;
        Ok(())
    }

    pub fn list_overrides(&self) -> Result<BTreeMap<String, StoredNodeOverride>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT node_id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,evidence_json,deleted,updated_ms FROM kbg_node_overrides",
                    [],
                    |r| {
                        Ok(StoredNodeOverride {
                            node_id: r.get(0)?,
                            kind: r.get(1)?,
                            title: r.get(2)?,
                            summary: r.get(3)?,
                            tags: r.get::<_, Option<String>>(4)?.and_then(|s| serde_json::from_str(&s).ok()),
                            aliases: r.get::<_, Option<String>>(5)?.and_then(|s| serde_json::from_str(&s).ok()),
                            project_id: r.get(6)?,
                            role: r.get(7)?,
                            identity: r.get(8)?,
                            verified: r.get::<_, Option<i32>>(9)?.map(|v| v != 0),
                            evidence_ids: r.get::<_, Option<String>>(10)?.and_then(|s| serde_json::from_str(&s).ok()),
                            deleted: r.get::<_, i32>(11)? != 0,
                            updated_ms: r.get(12)?,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().map(|o| (o.node_id.clone(), o)).collect())
    }

    pub fn upsert_edge(&self, edge: &StoredKbEdge) -> Result<(), UiError> {
        let evidence_json = serde_json::to_string(&edge.evidence_ids).unwrap_or_else(|_| "[]".into());
        self.commit("upsert_edge", edge, |tx| {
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
            Ok(serde_json::json!({"id": edge.id}))
        })?;
        Ok(())
    }

    pub fn list_edges(&self, include_deleted: bool) -> Result<Vec<StoredKbEdge>, UiError> {
        let sql = if include_deleted {
            "SELECT id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted FROM kbg_edges"
        } else {
            "SELECT id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted FROM kbg_edges WHERE deleted=0"
        };
        self.reader
            .query(|db| {
                db.query_map(sql, [], |r| {
                    Ok(StoredKbEdge {
                        id: r.get(0)?,
                        from_id: r.get(1)?,
                        to_id: r.get(2)?,
                        relation: r.get(3)?,
                        relation_label: r.get(4)?,
                        note: r.get(5)?,
                        origin: r.get(6)?,
                        evidence_ids: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                        created_ms: r.get(8)?,
                        updated_ms: r.get(9)?,
                        deleted: r.get::<_, i32>(10)? != 0,
                    })
                })
            })
            .map_err(|_| kb_err())
    }

    pub fn mark_edge_deleted(&self, edge_id: &str) -> Result<(), UiError> {
        let ts = now_ms();
        self.commit("delete_edge", &edge_id, |tx| {
            tx.execute(
                "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                rusqlite::params![edge_id, ts],
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO kbg_deleted_edges(edge_key, deleted_ms) VALUES(?1,?2)",
                rusqlite::params![edge_id, ts],
            )?;
            Ok(serde_json::json!({"edge_id": edge_id}))
        })?;
        Ok(())
    }

    pub fn list_deleted_edges(&self) -> Result<BTreeSet<String>, UiError> {
        let rows = self
            .reader
            .query(|db| db.query_map("SELECT edge_key FROM kbg_deleted_edges", [], |r| r.get::<_, String>(0)))
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().collect())
    }

    pub fn soft_delete_node(&self, node_id: &str) -> Result<(String, u32), UiError> {
        let ts = now_ms();
        let token = format!("undo-node-{}", RunId::new());
        let is_stored = self.get_node(node_id)?.is_some();
        let incident_ids: Vec<String> = self
            .list_edges_for_nodes(&[node_id.to_owned()])?
            .into_iter()
            .filter(|e| e.from_id == node_id || e.to_id == node_id)
            .map(|e| e.id)
            .collect();
        let cascaded = incident_ids.len() as u32;
        let payload = serde_json::json!({
            "node_id": node_id,
            "is_stored": is_stored,
            "incident_edge_ids": incident_ids,
        });
        let payload_str = payload.to_string();
        self.commit("delete_node", &payload, |tx| {
            if is_stored {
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
            for eid in &incident_ids {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![eid, ts],
                )?;
            }
            tx.execute(
                "INSERT INTO kbg_undo_tokens(token,target_kind,target_id,payload_json,created_ms) VALUES(?1,'node',?2,?3,?4)",
                rusqlite::params![token, node_id, payload_str, ts],
            )?;
            remove_node_index_tx(tx, node_id)?;
            Ok(serde_json::json!({"deleted_id": node_id}))
        })?;
        Ok((token, cascaded))
    }

    pub fn restore_node(&self, token: &str) -> Result<String, UiError> {
        let raw = self
            .reader
            .query(|db| {
                db.query_row(
                    "SELECT target_id, payload_json FROM kbg_undo_tokens WHERE token=?1 AND target_kind='node'",
                    [token],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| error("undo_expired", "撤销令牌无效或已过期。"))?;
        let payload: serde_json::Value = serde_json::from_str(&raw.1).unwrap_or_default();
        let is_stored = payload.get("is_stored").and_then(|v| v.as_bool()).unwrap_or(false);
        let incident: Vec<String> = payload
            .get("incident_edge_ids")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let ts = now_ms();
        self.commit("restore_node", &token, |tx| {
            if is_stored {
                tx.execute(
                    "UPDATE kbg_nodes SET deleted=0, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![raw.0, ts],
                )?;
            } else {
                tx.execute(
                    "UPDATE kbg_node_overrides SET deleted=0, updated_ms=?2 WHERE node_id=?1",
                    rusqlite::params![raw.0, ts],
                )?;
            }
            for eid in &incident {
                tx.execute(
                    "UPDATE kbg_edges SET deleted=0, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![eid, ts],
                )?;
            }
            tx.execute("DELETE FROM kbg_undo_tokens WHERE token=?1", [token])?;
            sync_node_index_tx(tx, &raw.0, ts)?;
            Ok(serde_json::json!({"restored_id": raw.0}))
        })?;
        Ok(raw.0)
    }
}
