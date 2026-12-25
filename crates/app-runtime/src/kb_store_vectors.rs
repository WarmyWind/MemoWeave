//! Knowledge Base FTS5 index, hash/neural vector sync, and batch lookup queries.
use super::*;

pub(crate) fn remove_node_index_tx(
    tx: &memoweave_storage::TxContext<'_>,
    node_id: &str,
) -> memoweave_storage::Result<()> {
    let existing = tx.query_map(
        "SELECT fts_rowid FROM kbg_node_index_state WHERE node_id=?1",
        [node_id],
        |r| r.get::<_, i64>(0),
    )?;
    for rowid in existing {
        tx.execute("DELETE FROM kbg_nodes_fts WHERE rowid=?1", [rowid])?;
    }
    tx.execute("DELETE FROM kbg_node_index_state WHERE node_id=?1", [node_id])?;
    tx.execute("DELETE FROM kbg_node_vectors WHERE node_id=?1", [node_id])?;
    tx.execute("DELETE FROM kbg_node_neural_vectors WHERE node_id=?1", [node_id])?;
    Ok(())
}

pub(crate) fn sync_node_index_tx(
    tx: &memoweave_storage::TxContext<'_>,
    node_id: &str,
    ts: i64,
) -> memoweave_storage::Result<()> {
    let archived = tx
        .query_map(
            "SELECT archived FROM kbg_archives WHERE target_kind='node' AND target_id=?1",
            [node_id],
            |r| r.get::<_, i32>(0),
        )?
        .into_iter()
        .next()
        .is_some_and(|v| v != 0);
    if archived {
        return remove_node_index_tx(tx, node_id);
    }
    let node_row = tx
        .query_map(
            "SELECT kind,title,summary,tags_json,aliases_json,deleted FROM kbg_nodes WHERE id=?1",
            [node_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    serde_json::from_str::<Vec<String>>(&r.get::<_, String>(3)?).unwrap_or_default(),
                    serde_json::from_str::<Vec<String>>(&r.get::<_, String>(4)?).unwrap_or_default(),
                    r.get::<_, i32>(5)? != 0,
                ))
            },
        )?
        .into_iter()
        .next();
    let ov_row = tx
        .query_map(
            "SELECT kind,title,summary,tags_json,aliases_json,deleted FROM kbg_node_overrides WHERE node_id=?1",
            [node_id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok()),
                    r.get::<_, Option<String>>(4)?.and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok()),
                    r.get::<_, i32>(5)? != 0,
                ))
            },
        )?
        .into_iter()
        .next();
    let (mut kind, mut title, mut summary, mut tags, mut aliases) = if let Some((k, t, s, tg, al, deleted)) = node_row {
        if deleted {
            return remove_node_index_tx(tx, node_id);
        }
        (k, t, s, tg, al)
    } else if let Some(eid) = node_id.strip_prefix("entity:")
        && ov_row.is_some()
    {
        // Confirmed `entity:` node with a persisted user override: pull canonical name/aliases
        // from `mem_entities` (best-effort) so it stays indexed in FTS5 & vectors!
        let mem_base = tx
            .query_map(
                "SELECT current_json FROM mem_entities WHERE entity_id=?1",
                [eid],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|rows| rows.into_iter().next())
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
        if let Some(val) = mem_base {
            let ent = val.get("entity");
            let redirected = ent
                .and_then(|e| e.get("redirected_to"))
                .is_some_and(|v| !v.is_null());
            if redirected {
                return remove_node_index_tx(tx, node_id);
            }
            let k = ent
                .and_then(|e| e.get("kind"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| "topic".into());
            let t = ent
                .and_then(|e| e.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let al = ent
                .and_then(|e| e.get("aliases"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            (k, t, String::new(), Vec::new(), al)
        } else {
            ("topic".to_owned(), String::new(), String::new(), Vec::new(), Vec::new())
        }
    } else {
        return remove_node_index_tx(tx, node_id);
    };
    if let Some((ok, ot, os, otags, oal, odel)) = ov_row {
        if odel {
            return remove_node_index_tx(tx, node_id);
        }
        if let Some(v) = ok { kind = v; }
        if let Some(v) = ot && !v.trim().is_empty() { title = v; }
        if let Some(v) = os { summary = v; }
        if let Some(v) = otags { tags = v; }
        if let Some(v) = oal {
            for a in v {
                let clean = a.trim();
                if !clean.is_empty() && !aliases.iter().any(|x| x.trim().eq_ignore_ascii_case(clean)) {
                    aliases.push(clean.to_owned());
                }
            }
        }
    }
    if title.trim().is_empty() && summary.trim().is_empty() && aliases.is_empty() && tags.is_empty() {
        return remove_node_index_tx(tx, node_id);
    }
    let chash = crate::kb_index::node_content_hash(&kind, &title, &summary, &tags, &aliases);
    let existing = tx
        .query_map(
            "SELECT fts_rowid, content_hash FROM kbg_node_index_state WHERE node_id=?1",
            [node_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )?
        .into_iter()
        .next();
    if let Some((_, ref old_hash)) = existing
        && old_hash == &chash
    {
        return Ok(());
    }
    let (head_tokens, body_tokens) =
        crate::kb_index::build_node_fts_columns(&title, &aliases, &tags, &summary);
    let rowid = if let Some((old_rowid, _)) = existing {
        tx.execute("DELETE FROM kbg_nodes_fts WHERE rowid=?1", [old_rowid])?;
        tx.execute(
            "UPDATE kbg_node_index_state SET content_hash=?2, updated_ms=?3 WHERE node_id=?1",
            rusqlite::params![node_id, chash, ts],
        )?;
        old_rowid
    } else {
        tx.execute(
            "INSERT INTO kbg_node_index_state(node_id,content_hash,updated_ms) VALUES(?1,?2,?3)",
            rusqlite::params![node_id, chash, ts],
        )?;
        tx.query_row(
            "SELECT fts_rowid FROM kbg_node_index_state WHERE node_id=?1",
            [node_id],
            |r| r.get::<_, i64>(0),
        )?
    };
    tx.execute(
        "INSERT INTO kbg_nodes_fts(rowid,head_tokens,body_tokens) VALUES(?1,?2,?3)",
        rusqlite::params![rowid, head_tokens, body_tokens],
    )?;
    let vec = crate::kb_index::compute_node_vector(&title, &aliases, &tags, &summary);
    let blob = crate::kb_index::encode_vector(&vec);
    tx.execute(
        "INSERT INTO kbg_node_vectors(node_id,content_hash,dims,vector,updated_ms) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(node_id) DO UPDATE SET content_hash=excluded.content_hash,dims=excluded.dims,vector=excluded.vector,updated_ms=excluded.updated_ms",
        rusqlite::params![node_id, chash, crate::kb_index::HASH_VEC_DIMS as i64, blob, ts],
    )?;
    Ok(())
}

impl KbStore {
    pub fn ensure_index_synced(&self, max_batch: usize) -> Result<usize, UiError> {
        let cap = max_batch.clamp(1, 512) as i64;
        let mut missing = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT n.id FROM kbg_nodes n
                     LEFT JOIN kbg_node_index_state s ON s.node_id = n.id
                     LEFT JOIN kbg_node_overrides o ON o.node_id = n.id
                     LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = n.id
                     WHERE n.deleted=0 AND COALESCE(o.deleted,0)=0 AND COALESCE(a.archived,0)=0
                       AND s.node_id IS NULL
                     LIMIT ?1",
                    [cap],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| kb_err())?;
        let remaining = (cap as usize).saturating_sub(missing.len());
        if remaining > 0 {
            let extra = self
                .reader
                .query(|db| {
                    db.query_map(
                        "SELECT o.node_id FROM kbg_node_overrides o
                         LEFT JOIN kbg_nodes n ON n.id = o.node_id
                         LEFT JOIN kbg_node_index_state s ON s.node_id = o.node_id
                         LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = o.node_id
                         WHERE n.id IS NULL AND o.node_id LIKE 'entity:%'
                           AND o.deleted=0 AND COALESCE(a.archived,0)=0
                           AND s.node_id IS NULL
                         LIMIT ?1",
                        [remaining as i64],
                        |r| r.get::<_, String>(0),
                    )
                })
                .unwrap_or_default();
            missing.extend(extra);
        }
        if missing.is_empty() || !self.profile.memory_allowed(Stage::Persist) {
            return Ok(0);
        }
        let ts = now_ms();
        let count = missing.len();
        let _ = self.commit_background("backfill_node_index", &missing, |tx| {
            for id in &missing {
                sync_node_index_tx(tx, id, ts)?;
            }
            Ok(serde_json::json!({"synced": count}))
        });
        Ok(count)
    }

    pub fn search_fts_candidates(&self, fts_expr: &str, limit: usize) -> Result<Vec<(String, f64)>, UiError> {
        if fts_expr.trim().is_empty() || limit == 0 {
            return Ok(vec![]);
        }
        let cap = limit.min(256) as i64;
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT s.node_id, bm25(kbg_nodes_fts, 4.0, 1.0)
                     FROM kbg_nodes_fts
                     JOIN kbg_node_index_state s ON s.fts_rowid = kbg_nodes_fts.rowid
                     WHERE kbg_nodes_fts MATCH ?1
                     ORDER BY bm25(kbg_nodes_fts, 4.0, 1.0)
                     LIMIT ?2",
                    rusqlite::params![fts_expr, cap],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn get_nodes_by_ids(&self, ids: &[String]) -> Result<Vec<StoredKbNode>, UiError> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let ids_json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted
                     FROM kbg_nodes
                     WHERE deleted=0 AND id IN (SELECT value FROM json_each(?1))",
                    [&ids_json],
                    |r| {
                        Ok(StoredKbNode {
                            id: r.get(0)?, kind: r.get(1)?, title: r.get(2)?, summary: r.get(3)?,
                            tags: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                            aliases: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
                            project_id: r.get(6)?, role: r.get(7)?, identity: r.get(8)?,
                            verified: r.get::<_, i32>(9)? != 0, origin: r.get(10)?,
                            evidence_ids: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
                            created_ms: r.get(12)?, updated_ms: r.get(13)?, deleted: r.get::<_, i32>(14)? != 0,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn get_overrides_by_ids(&self, ids: &[String]) -> Result<BTreeMap<String, StoredNodeOverride>, UiError> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let ids_json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT node_id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,evidence_json,deleted,updated_ms
                     FROM kbg_node_overrides WHERE node_id IN (SELECT value FROM json_each(?1))",
                    [&ids_json],
                    |r| {
                        Ok(StoredNodeOverride {
                            node_id: r.get(0)?, kind: r.get(1)?, title: r.get(2)?, summary: r.get(3)?,
                            tags: r.get::<_, Option<String>>(4)?.and_then(|s| serde_json::from_str(&s).ok()),
                            aliases: r.get::<_, Option<String>>(5)?.and_then(|s| serde_json::from_str(&s).ok()),
                            project_id: r.get(6)?, role: r.get(7)?, identity: r.get(8)?,
                            verified: r.get::<_, Option<i32>>(9)?.map(|v| v != 0),
                            evidence_ids: r.get::<_, Option<String>>(10)?.and_then(|s| serde_json::from_str(&s).ok()),
                            deleted: r.get::<_, i32>(11)? != 0, updated_ms: r.get(12)?,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().map(|o| (o.node_id.clone(), o)).collect())
    }

    pub fn get_node_vectors_by_ids(&self, ids: &[String]) -> Result<BTreeMap<String, Vec<f32>>, UiError> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let ids_json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT node_id, vector FROM kbg_node_vectors WHERE node_id IN (SELECT value FROM json_each(?1))",
                    [&ids_json],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
            })
            .map_err(|_| kb_err())?;
        let mut out = BTreeMap::new();
        for (id, blob) in rows {
            if let Some(v) = crate::kb_index::decode_vector(&blob) {
                out.insert(id, v);
            }
        }
        Ok(out)
    }

    pub fn sync_neural_vectors(
        &self,
        embedder: &dyn crate::kb_index::KbTextEmbedder,
        max_batch: usize,
    ) -> Result<usize, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Ok(0);
        }
        let model_id = embedder.model_id();
        if model_id.trim().is_empty() {
            return Ok(0);
        }
        let cap = max_batch.clamp(1, 128) as i64;
        let dirty: Vec<(String, String)> = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT s.node_id, s.content_hash
                     FROM kbg_node_index_state s
                     LEFT JOIN kbg_nodes n ON n.id = s.node_id
                     LEFT JOIN kbg_node_neural_vectors v
                       ON v.node_id = s.node_id AND v.model_id = ?1
                     WHERE v.node_id IS NULL OR v.content_hash != s.content_hash
                     ORDER BY COALESCE(n.updated_ms, s.updated_ms) DESC
                     LIMIT ?2",
                    rusqlite::params![model_id, cap],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| kb_err())?;
        if dirty.is_empty() {
            return Ok(0);
        }
        let ids: Vec<String> = dirty.iter().map(|(id, _)| id.clone()).collect();
        let nodes = self.get_nodes_by_ids(&ids)?;
        let overrides = self.get_overrides_by_ids(&ids).unwrap_or_default();
        let hash_map: BTreeMap<String, String> = dirty.into_iter().collect();
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();
        let mut to_embed: Vec<(String, String, String)> = Vec::with_capacity(ids.len());
        for n in &nodes {
            seen_ids.insert(n.id.clone());
            let ov = overrides.get(&n.id);
            if n.deleted || ov.is_some_and(|o| o.deleted) {
                continue;
            }
            let title = ov.and_then(|o| o.title.as_deref()).unwrap_or(&n.title);
            let summary = ov.and_then(|o| o.summary.as_deref()).unwrap_or(&n.summary);
            let tags = ov.and_then(|o| o.tags.as_ref()).unwrap_or(&n.tags);
            let aliases = ov.and_then(|o| o.aliases.as_ref()).unwrap_or(&n.aliases);
            let text = crate::kb_index::format_node_embed_text(title, aliases, tags, summary);
            if let Some(chash) = hash_map.get(&n.id) {
                to_embed.push((n.id.clone(), chash.clone(), text));
            }
        }
        for id in &ids {
            if seen_ids.contains(id) || !id.starts_with("entity:") {
                continue;
            }
            let Some(ov) = overrides.get(id).filter(|o| !o.deleted) else {
                continue;
            };
            let base = self.get_memory_entity_base(id);
            let title = ov
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| base.as_ref().map(|(_, name, _)| name.clone()))
                .unwrap_or_default();
            let summary = ov.summary.as_deref().unwrap_or("");
            let tags = ov.tags.as_deref().unwrap_or(&[]);
            let mut aliases = base.map(|(_, _, al)| al).unwrap_or_default();
            if let Some(ov_al) = &ov.aliases {
                for a in ov_al {
                    if !aliases.iter().any(|x| x.trim().eq_ignore_ascii_case(a.trim())) {
                        aliases.push(a.clone());
                    }
                }
            }
            let text = crate::kb_index::format_node_embed_text(&title, &aliases, tags, summary);
            if !text.trim().is_empty()
                && let Some(chash) = hash_map.get(id)
            {
                to_embed.push((id.clone(), chash.clone(), text));
            }
        }
        if to_embed.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = to_embed.iter().map(|(_, _, t)| t.clone()).collect();
        let Ok(mut vecs) = embedder.embed_batch(&texts) else {
            return Ok(0);
        };
        if vecs.len() != to_embed.len() {
            return Ok(0);
        }
        let ts = now_ms();
        let count = vecs.len();
        let mut rows = Vec::with_capacity(count);
        for ((nid, chash, _), vec) in to_embed.into_iter().zip(vecs.iter_mut()) {
            if vec.is_empty() {
                continue;
            }
            crate::kb_index::l2_normalize_vec(vec);
            rows.push((nid, chash, vec.len() as i64, crate::kb_index::encode_vector(vec)));
        }
        if rows.is_empty() {
            return Ok(0);
        }
        let written = rows.len();
        let _ = self.commit_background("sync_neural_vectors", &(model_id, written), |tx| {
            for (nid, chash, dims, blob) in &rows {
                tx.execute(
                    "INSERT INTO kbg_node_neural_vectors(node_id,model_id,content_hash,dims,vector,updated_ms)
                     VALUES(?1,?2,?3,?4,?5,?6)
                     ON CONFLICT(node_id,model_id) DO UPDATE SET content_hash=excluded.content_hash,dims=excluded.dims,vector=excluded.vector,updated_ms=excluded.updated_ms",
                    rusqlite::params![nid, model_id, chash, dims, blob, ts],
                )?;
            }
            Ok(serde_json::json!({"synced": written, "model_id": model_id}))
        });
        Ok(written)
    }

    pub fn list_neural_vectors_for_model(
        &self,
        model_id: &str,
        limit: usize,
    ) -> Result<Vec<(String, Vec<f32>)>, UiError> {
        if model_id.trim().is_empty() || limit == 0 {
            return Ok(vec![]);
        }
        let cap = limit.min(8192) as i64;
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT v.node_id, v.vector
                     FROM kbg_node_neural_vectors v
                     JOIN kbg_node_index_state s ON s.node_id = v.node_id
                     LEFT JOIN kbg_nodes n ON n.id = v.node_id
                     WHERE v.model_id = ?1
                     ORDER BY COALESCE(n.updated_ms, s.updated_ms) DESC
                     LIMIT ?2",
                    rusqlite::params![model_id, cap],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
            })
            .map_err(|_| kb_err())?;
        let mut out = Vec::with_capacity(rows.len());
        for (id, blob) in rows {
            if let Some(v) = crate::kb_index::decode_vector(&blob) {
                out.push((id, v));
            }
        }
        Ok(out)
    }

    pub fn list_archived_node_ids(&self, ids: &[String]) -> Result<BTreeSet<String>, UiError> {
        if ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let ids_json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT target_id FROM kbg_archives WHERE target_kind='node' AND archived=1 AND target_id IN (SELECT value FROM json_each(?1))",
                    [&ids_json],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().collect())
    }

    pub fn list_recent_active_node_ids(
        &self,
        since_ms: i64,
        limit: usize,
    ) -> Result<Vec<String>, UiError> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let cap = limit.min(256) as i64;
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT n.id FROM kbg_nodes n
                     LEFT JOIN kbg_node_overrides o ON o.node_id = n.id
                     LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = n.id
                     WHERE n.deleted=0 AND COALESCE(o.deleted,0)=0 AND COALESCE(a.archived,0)=0
                       AND n.updated_ms >= ?1
                     ORDER BY n.updated_ms DESC
                     LIMIT ?2",
                    rusqlite::params![since_ms, cap],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn list_active_node_ids_by_period(
        &self,
        year: Option<i32>,
        month: u32,
        limit: usize,
    ) -> Result<Vec<String>, UiError> {
        if limit == 0 || !(1..=12).contains(&month) {
            return Ok(vec![]);
        }
        let cap = limit.min(256) as i64;
        if let Some(y) = year {
            let Some(start) = chrono::NaiveDate::from_ymd_opt(y, month, 1)
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .and_then(|dt| chrono_tz::Asia::Shanghai.from_local_datetime(&dt).earliest())
                .map(|dt| dt.to_utc().timestamp_millis())
            else {
                return Ok(vec![]);
            };
            let (ny, nm) = if month == 12 { (y + 1, 1) } else { (y, month + 1) };
            let Some(end) = chrono::NaiveDate::from_ymd_opt(ny, nm, 1)
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .and_then(|dt| chrono_tz::Asia::Shanghai.from_local_datetime(&dt).earliest())
                .map(|dt| dt.to_utc().timestamp_millis())
            else {
                return Ok(vec![]);
            };
            let ym_like = format!("%\"{y:04}-{month:02}\"%");
            let zh_like = format!("%\"{y}年{month}月\"%");
            self.reader
                .query(|db| {
                    db.query_map(
                        "SELECT n.id FROM kbg_nodes n
                         LEFT JOIN kbg_node_overrides o ON o.node_id = n.id
                         LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = n.id
                         WHERE n.deleted=0 AND COALESCE(o.deleted,0)=0 AND COALESCE(a.archived,0)=0
                           AND ((n.updated_ms >= ?1 AND n.updated_ms < ?2)
                                OR COALESCE(o.tags_json, n.tags_json) LIKE ?3
                                OR COALESCE(o.tags_json, n.tags_json) LIKE ?4)
                         ORDER BY n.updated_ms DESC
                         LIMIT ?5",
                        rusqlite::params![start, end, ym_like, zh_like, cap],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| kb_err())
        } else {
            let ym_like = format!("%-{month:02}\"%");
            let zh_like = format!("%年{month}月\"%");
            let rows = self
                .reader
                .query(|db| {
                    db.query_map(
                        "SELECT n.id, n.updated_ms, COALESCE(o.tags_json, n.tags_json)
                         FROM kbg_nodes n
                         LEFT JOIN kbg_node_overrides o ON o.node_id = n.id
                         LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = n.id
                         WHERE n.deleted=0 AND COALESCE(o.deleted,0)=0 AND COALESCE(a.archived,0)=0
                           AND (n.updated_ms >= ?1
                                OR COALESCE(o.tags_json, n.tags_json) LIKE ?2
                                OR COALESCE(o.tags_json, n.tags_json) LIKE ?3)
                         ORDER BY n.updated_ms DESC
                         LIMIT 512",
                        rusqlite::params![crate::folder_organizer::MIN_VALID_WORK_MS, ym_like, zh_like],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)),
                    )
                })
                .map_err(|_| kb_err())?;
            let ym_suffix = format!("-{month:02}\"");
            let zh_suffix = format!("年{month}月\"");
            let mut matched = Vec::new();
            for (id, updated_ms, tags_json) in rows {
                let ts_match = crate::folder_organizer::shanghai_ymd_hm(updated_ms)
                    .is_some_and(|(_, m, _, _, _)| m == month);
                let tag_match = tags_json.contains(&ym_suffix) || tags_json.contains(&zh_suffix);
                if ts_match || tag_match {
                    matched.push(id);
                    if matched.len() >= limit {
                        break;
                    }
                }
            }
            Ok(matched)
        }
    }

    pub fn list_dated_active_node_ids(&self, limit: usize) -> Result<Vec<String>, UiError> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let cap = limit.min(128) as i64;
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT n.id FROM kbg_nodes n
                     LEFT JOIN kbg_node_overrides o ON o.node_id = n.id
                     LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = n.id
                     WHERE n.deleted=0 AND COALESCE(o.deleted,0)=0 AND COALESCE(a.archived,0)=0
                       AND n.updated_ms >= ?1
                     ORDER BY n.updated_ms DESC
                     LIMIT ?2",
                    rusqlite::params![crate::folder_organizer::MIN_VALID_WORK_MS, cap],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn list_edges_for_nodes(&self, ids: &[String]) -> Result<Vec<StoredKbEdge>, UiError> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let ids_json = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted
                     FROM kbg_edges
                     WHERE deleted=0
                       AND id NOT IN (SELECT edge_key FROM kbg_deleted_edges)
                       AND (from_id IN (SELECT value FROM json_each(?1)) OR to_id IN (SELECT value FROM json_each(?1)))",
                    [&ids_json],
                    |r| {
                        Ok(StoredKbEdge {
                            id: r.get(0)?, from_id: r.get(1)?, to_id: r.get(2)?,
                            relation: r.get(3)?, relation_label: r.get(4)?, note: r.get(5)?,
                            origin: r.get(6)?,
                            evidence_ids: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
                            created_ms: r.get(8)?, updated_ms: r.get(9)?, deleted: r.get::<_, i32>(10)? != 0,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())
    }

    #[cfg(test)]
    pub fn bulk_upsert_nodes_and_edges(
        &self,
        nodes: &[StoredKbNode],
        edges: &[StoredKbEdge],
    ) -> Result<(), UiError> {
        self.commit("bulk_upsert_kb", &(nodes.len(), edges.len()), |tx| {
            for node in nodes {
                let tags_json = serde_json::to_string(&node.tags).unwrap_or_else(|_| "[]".into());
                let aliases_json = serde_json::to_string(&node.aliases).unwrap_or_else(|_| "[]".into());
                let ev_json = serde_json::to_string(&node.evidence_ids).unwrap_or_else(|_| "[]".into());
                tx.execute(
                    "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
                     ON CONFLICT(id) DO UPDATE SET kind=excluded.kind,title=excluded.title,summary=excluded.summary,tags_json=excluded.tags_json,aliases_json=excluded.aliases_json,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
                    rusqlite::params![node.id, node.kind, node.title, node.summary, tags_json, aliases_json, node.project_id, node.role, node.identity, i32::from(node.verified), node.origin, ev_json, node.created_ms, node.updated_ms, i32::from(node.deleted)],
                )?;
                sync_node_index_tx(tx, &node.id, node.updated_ms)?;
            }
            for e in edges {
                let ev_json = serde_json::to_string(&e.evidence_ids).unwrap_or_else(|_| "[]".into());
                tx.execute(
                    "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                     ON CONFLICT(id) DO UPDATE SET from_id=excluded.from_id,to_id=excluded.to_id,relation=excluded.relation,relation_label=excluded.relation_label,note=excluded.note,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
                    rusqlite::params![e.id, e.from_id, e.to_id, e.relation, e.relation_label, e.note, e.origin, ev_json, e.created_ms, e.updated_ms, i32::from(e.deleted)],
                )?;
            }
            Ok(serde_json::json!({"nodes": nodes.len(), "edges": edges.len()}))
        })?;
        Ok(())
    }
}
