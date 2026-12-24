//! SQLite-persisted Knowledge Base store (owner: KBG, encrypted inside the profile DB).
use crate::profile::LocalProfile;
use chrono::{NaiveDate, NaiveTime, TimeZone};
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_policy::Stage;
use memoweave_storage::{CommandSpec, ModuleWriter, ReadView, rusqlite};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[path = "kb_store_schema.rs"]
mod schema;
#[path = "kb_store_timeline.rs"]
mod timeline;
#[path = "kb_store_vectors.rs"]
mod vectors;

pub use schema::*;
pub(crate) use timeline::CompositeNativeTimelineSource;
pub(crate) use vectors::{remove_node_index_tx, sync_node_index_tx};

pub(crate) type KbEmbedderProvider =
    Arc<dyn Fn() -> Option<Arc<dyn crate::kb_index::KbTextEmbedder>> + Send + Sync>;

pub(crate) struct KbStore {
    writer: ModuleWriter,
    reader: ReadView,
    profile: Arc<LocalProfile>,
    embedder_provider: std::sync::OnceLock<KbEmbedderProvider>,
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn parse_occurred_ms(date: &str, time: &str) -> Result<i64, UiError> {
    let d = NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d")
        .map_err(|_| error("invalid_date", "请输入有效的日期（YYYY-MM-DD）。"))?;
    let t = if time.trim().is_empty() {
        NaiveTime::from_hms_opt(9, 0, 0).unwrap()
    } else {
        NaiveTime::parse_from_str(time.trim(), "%H:%M")
            .or_else(|_| NaiveTime::parse_from_str(time.trim(), "%H:%M:%S"))
            .map_err(|_| error("invalid_time", "请输入有效的时间（HH:mm）。"))?
    };
    let dt = chrono_tz::Asia::Shanghai
        .from_local_datetime(&d.and_time(t))
        .earliest()
        .ok_or_else(|| error("invalid_date", "无法解析所选日期时间。"))?;
    Ok(dt.to_utc().timestamp_millis())
}

fn kb_err() -> UiError {
    error("kb_storage_error", "知识库持久化操作失败，请稍后重试。")
}

fn input_hash(value: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}


impl KbStore {
    pub fn new(profile: Arc<LocalProfile>) -> Result<Arc<Self>, UiError> {
        let storage = profile.storage();
        let writer = storage.module_writer("KBG").map_err(|_| kb_err())?;
        let reader = storage.read_view();
        Ok(Arc::new(Self {
            writer,
            reader,
            profile,
            embedder_provider: std::sync::OnceLock::new(),
        }))
    }

    pub(crate) fn set_embedder_provider(&self, provider: KbEmbedderProvider) {
        let _ = self.embedder_provider.set(provider);
    }

    pub(crate) fn active_embedder(&self) -> Option<Arc<dyn crate::kb_index::KbTextEmbedder>> {
        self.embedder_provider.get().and_then(|f| f())
    }

    pub fn is_readable(&self) -> bool {
        self.profile.memory_allowed(Stage::QueryDisplay)
    }

    pub(crate) fn storage_reader(&self) -> &ReadView {
        &self.reader
    }

    pub(crate) fn commit_kbg<T: Serialize>(
        &self,
        op: &str,
        payload: &T,
        apply: impl FnOnce(&memoweave_storage::TxContext<'_>) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<serde_json::Value, UiError> {
        self.commit(op, payload, apply)
    }


    fn write_epochs(&self) -> Result<Epochs, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error("memory_disabled", "请先开启本机工作记忆后再修改知识库。"));
        }
        Ok(self
            .profile
            .policy()
            .cache_stamp()
            .map(|s| s.epochs)
            .unwrap_or(Epochs {
                policy: 1,
                deletion: 1,
            }))
    }

    fn commit<T: Serialize>(
        &self,
        op: &str,
        payload: &T,
        apply: impl FnOnce(&memoweave_storage::TxContext<'_>) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<serde_json::Value, UiError> {
        let epochs = self.write_epochs()?;
        let spec = CommandSpec {
            idempotency_key: format!("kbg:{op}:{}", RunId::new()),
            input_hash: input_hash(payload),
            epochs,
            compare_and_swap: vec![],
        };
        let receipt = self
            .writer
            .command(&spec, || Ok(()), apply)
            .map_err(|_| kb_err())?;
        Ok(receipt.result)
    }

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
                db.query_map(sql, [], |r| {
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
                })
            })
            .map_err(|_| kb_err())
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
            .list_edges(false)?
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

    pub fn record_merges(
        &self,
        keep_id: &str,
        merged: &[(String, String)],
    ) -> Result<u32, UiError> {
        let ts = now_ms();
        let merged_set: BTreeSet<&str> = merged.iter().map(|(id, _)| id.as_str()).collect();
        let edges = self.list_edges(false)?;
        let mut rewired = 0u32;
        self.commit("merge_nodes", &(keep_id, merged), |tx| {
            for (mid, label) in merged {
                if mid == keep_id {
                    continue;
                }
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
            let mut seen_pairs: BTreeSet<(String, String, String)> = BTreeSet::new();
            for e in &edges {
                if !merged_set.contains(e.from_id.as_str())
                    && !merged_set.contains(e.to_id.as_str())
                    && e.from_id != e.to_id
                {
                    seen_pairs.insert((e.from_id.clone(), e.to_id.clone(), e.relation.clone()));
                }
            }
            for e in &edges {
                let nf = if merged_set.contains(e.from_id.as_str()) {
                    keep_id.to_owned()
                } else {
                    e.from_id.clone()
                };
                let nt = if merged_set.contains(e.to_id.as_str()) {
                    keep_id.to_owned()
                } else {
                    e.to_id.clone()
                };
                if nf == nt {
                    tx.execute(
                        "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                        rusqlite::params![e.id, ts],
                    )?;
                    rewired += 1;
                } else if nf != e.from_id || nt != e.to_id {
                    if !seen_pairs.insert((nf.clone(), nt.clone(), e.relation.clone())) {
                        tx.execute(
                            "UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1",
                            rusqlite::params![e.id, ts],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE kbg_edges SET from_id=?2, to_id=?3, updated_ms=?4 WHERE id=?1",
                            rusqlite::params![e.id, nf, nt, ts],
                        )?;
                    }
                    rewired += 1;
                }
            }
            Ok(serde_json::json!({"keep_id": keep_id, "rewired": rewired}))
        })?;
        Ok(rewired)
    }

    pub fn list_merges(&self) -> Result<BTreeMap<String, String>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT merged_id, target_id FROM kbg_node_merges",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().collect())
    }

    pub fn list_merges_with_labels(&self) -> Result<Vec<(String, String, String)>, UiError> {
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT merged_id, target_id, merged_label FROM kbg_node_merges",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn redirect_person_node_ids(
        &self,
        old_ids: &[String],
        new_id: &str,
        canonical_name: &str,
    ) -> Result<(), UiError> {
        let targets: BTreeSet<&str> = old_ids
            .iter()
            .map(String::as_str)
            .filter(|id| *id != new_id && id.starts_with("person-mention:"))
            .collect();
        if targets.is_empty() {
            return Ok(());
        }
        let merges = self.list_merges()?;
        let overrides = self.list_overrides()?;
        let edges = self.list_edges(false)?;
        let has_merge = merges.values().any(|t| targets.contains(t.as_str()));
        let has_override = targets.iter().any(|id| overrides.contains_key(*id));
        let has_edge = edges
            .iter()
            .any(|e| targets.contains(e.from_id.as_str()) || targets.contains(e.to_id.as_str()));
        if !has_merge && !has_override && !has_edge {
            return Ok(());
        }
        let ts = now_ms();
        let merged_override = if has_override {
            let mut dst = overrides.get(new_id).cloned().unwrap_or_else(|| StoredNodeOverride {
                node_id: new_id.to_owned(),
                ..Default::default()
            });
            let canon_lower = canonical_name.trim().to_lowercase();
            let mut merged_any = false;
            for old_id in &targets {
                let Some(ov) = overrides.get(*old_id).filter(|o| !o.deleted) else {
                    continue;
                };
                merged_any = true;
                if dst.kind.is_none() {
                    dst.kind = ov.kind.clone().or_else(|| Some("person".into()));
                }
                if dst.title.as_deref().is_none_or(|t| t.trim().is_empty()) {
                    dst.title = ov.title.clone();
                }
                if dst.summary.as_deref().is_none_or(|s| s.trim().is_empty()) {
                    dst.summary = ov.summary.clone();
                }
                if dst.project_id.is_none() {
                    dst.project_id = ov.project_id.clone();
                }
                if dst.role.is_none() {
                    dst.role = ov.role.clone();
                }
                if dst.identity.is_none() {
                    dst.identity = ov.identity.clone();
                }
                if let Some(src_aliases) = &ov.aliases {
                    let list = dst.aliases.get_or_insert_with(Vec::new);
                    for raw in src_aliases {
                        let clean = raw.trim().to_owned();
                        let lower = clean.to_lowercase();
                        if !clean.is_empty()
                            && lower != canon_lower
                            && !list.iter().any(|a| a.trim().to_lowercase() == lower)
                        {
                            list.push(clean);
                        }
                    }
                }
                if let Some(src_tags) = &ov.tags {
                    let list = dst.tags.get_or_insert_with(Vec::new);
                    for t in src_tags {
                        if !list.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                            list.push(t.clone());
                        }
                    }
                }
                if let Some(src_ev) = &ov.evidence_ids {
                    let list = dst.evidence_ids.get_or_insert_with(Vec::new);
                    for ev in src_ev {
                        if !list.contains(ev) {
                            list.push(ev.clone());
                        }
                    }
                }
            }
            if merged_any {
                if dst.title.as_deref().is_none_or(|t| t.trim().is_empty())
                    && !canonical_name.trim().is_empty()
                {
                    dst.title = Some(canonical_name.trim().to_owned());
                }
                dst.verified = Some(true);
                dst.deleted = false;
                dst.updated_ms = ts;
                Some(dst)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(ov) = merged_override {
            self.upsert_override(&ov)?;
        }
        let target_vec: Vec<&str> = targets.iter().copied().collect();
        self.commit("redirect_person_ids", &(new_id, &target_vec), |tx| {
            for old_id in &targets {
                tx.execute(
                    "UPDATE kbg_node_merges SET target_id=?1 WHERE target_id=?2 AND merged_id!=?1",
                    rusqlite::params![new_id, old_id],
                )?;
                tx.execute(
                    "DELETE FROM kbg_node_merges WHERE merged_id=?1 AND target_id=?2",
                    rusqlite::params![new_id, old_id],
                )?;
                tx.execute(
                    "DELETE FROM kbg_node_overrides WHERE node_id=?1 AND deleted=0",
                    rusqlite::params![old_id],
                )?;
            }
            tx.execute(
                "DELETE FROM kbg_node_merges WHERE merged_id=?1 AND target_id=?1",
                rusqlite::params![new_id],
            )?;
            if has_edge {
                let mut seen: BTreeSet<(String, String, String)> = BTreeSet::new();
                for e in &edges {
                    if !targets.contains(e.from_id.as_str())
                        && !targets.contains(e.to_id.as_str())
                        && e.from_id != e.to_id
                    {
                        seen.insert((e.from_id.clone(), e.to_id.clone(), e.relation.clone()));
                    }
                }
                for e in &edges {
                    let nf = if targets.contains(e.from_id.as_str()) { new_id } else { &e.from_id };
                    let nt = if targets.contains(e.to_id.as_str()) { new_id } else { &e.to_id };
                    if nf == nt || ((nf != e.from_id || nt != e.to_id) && !seen.insert((nf.into(), nt.into(), e.relation.clone()))) {
                        tx.execute("UPDATE kbg_edges SET deleted=1, updated_ms=?2 WHERE id=?1", rusqlite::params![e.id, ts])?;
                    } else if nf != e.from_id || nt != e.to_id {
                        tx.execute("UPDATE kbg_edges SET from_id=?2, to_id=?3, updated_ms=?4 WHERE id=?1", rusqlite::params![e.id, nf, nt, ts])?;
                    }
                }
            }
            Ok(serde_json::json!({"new_id": new_id, "count": target_vec.len()}))
        })?;
        Ok(())
    }

    pub fn rewrite_timeline_person_ids(
        &self,
        merged_ids: &[String],
        keep_id: &str,
    ) -> Result<(), UiError> {
        if merged_ids.is_empty() {
            return Ok(());
        }
        let merged_set: BTreeSet<&str> = merged_ids.iter().map(String::as_str).collect();
        let entries = self.list_timeline_entries(false)?;
        let ts = now_ms();
        for mut entry in entries {
            if !entry
                .person_ids
                .iter()
                .any(|pid| merged_set.contains(pid.as_str()))
            {
                continue;
            }
            let mut next = Vec::with_capacity(entry.person_ids.len());
            for pid in &entry.person_ids {
                let target = if merged_set.contains(pid.as_str()) {
                    keep_id.to_owned()
                } else {
                    pid.clone()
                };
                if !next.contains(&target) {
                    next.push(target);
                }
            }
            entry.person_ids = next;
            entry.updated_ms = ts;
            let _ = self.upsert_timeline_entry(&entry);
        }
        Ok(())
    }

    pub fn rewrite_merged_project_ids(
        &self,
        merged_ids: &[String],
        keep_id: &str,
    ) -> Result<(), UiError> {
        if merged_ids.is_empty() {
            return Ok(());
        }
        self.commit("rewrite_project_ids", &(keep_id, merged_ids), |tx| {
            for mid in merged_ids {
                if mid == keep_id {
                    continue;
                }
                tx.execute(
                    "UPDATE kbg_nodes SET project_id=?1 WHERE project_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
                tx.execute(
                    "UPDATE kbg_node_overrides SET project_id=?1 WHERE project_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
                tx.execute(
                    "UPDATE kbg_timeline_entries SET project_id=?1 WHERE project_id=?2",
                    rusqlite::params![keep_id, mid],
                )?;
            }
            Ok(serde_json::json!({"keep_id": keep_id, "count": merged_ids.len()}))
        })?;
        Ok(())
    }

    /// Best-effort read-only lookup of a non-redirected `mem_entities` row for an `entity:<uuid>`
    /// node ID so KBG FTS5 indexing and `kb_context` can serve confirmed system entities with
    /// user overrides seamlessly.
    pub fn get_memory_entity_base(&self, node_id: &str) -> Option<(String, String, Vec<String>)> {
        let eid = node_id.strip_prefix("entity:")?;
        let raw = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT current_json FROM mem_entities WHERE entity_id=?1",
                    [eid],
                    |r| r.get::<_, String>(0),
                )
            })
            .ok()?
            .into_iter()
            .next()?;
        let val: serde_json::Value = serde_json::from_str(&raw).ok()?;
        let ent = val.get("entity")?;
        if !ent.get("redirected_to").is_none_or(serde_json::Value::is_null) {
            return None;
        }
        let name = ent.get("name")?.as_str()?.trim().to_owned();
        if name.is_empty() {
            return None;
        }
        let kind = ent
            .get("kind")
            .and_then(|v| v.as_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "topic".into());
        let aliases = ent
            .get("aliases")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Some((kind, name, aliases))
    }

    pub fn resolve_merge_target(merges: &BTreeMap<String, String>, id: &str) -> String {
        let mut cur = id.to_owned();
        for _ in 0..16 {
            match merges.get(&cur) {
                Some(next) if next != &cur => cur = next.clone(),
                _ => break,
            }
        }
        cur
    }
}
