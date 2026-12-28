//! Phase 6 Knowledge Weaving storage layer (`KBG/12`):
//! bi-temporal edges, resumable weave runs, content-addressed item cache,
//! organic workstreams, and deduplicated strategic insights.
use super::*;

const WEAVE_BATCH_CHUNK_SIZE: usize = 64;

fn severity_rank(severity: &str) -> u8 {
    match severity.trim().to_ascii_lowercase().as_str() {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

fn valid_insight_status(status: &str) -> bool {
    matches!(status, "active" | "accepted" | "resolved" | "dismissed")
}

fn non_neg_u64(v: i64) -> u64 {
    v.max(0) as u64
}

fn non_neg_u32(v: i64) -> u32 {
    v.clamp(0, u32::MAX as i64) as u32
}

impl KbStore {
    fn map_bitemporal_edge_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredBiTemporalEdge> {
        let edge = StoredKbEdge {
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
        };
        Ok(StoredBiTemporalEdge {
            edge,
            valid_from_ms: r.get(11)?,
            valid_until_ms: r.get(12)?,
            confidence: r.get(13)?,
            superseded_by_edge_id: r.get(14)?,
        })
    }

    fn map_weave_run_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredWeaveRun> {
        Ok(StoredWeaveRun {
            run_id: r.get(0)?,
            mode: r.get(1)?,
            scope_json: r.get(2)?,
            schema_version: r.get(3)?,
            status: r.get(4)?,
            stage: r.get(5)?,
            backend_label: r.get(6)?,
            estimated_tokens: non_neg_u64(r.get(7)?),
            max_token_budget: non_neg_u64(r.get(8)?),
            tokens_in: non_neg_u64(r.get(9)?),
            tokens_out: non_neg_u64(r.get(10)?),
            llm_calls: non_neg_u32(r.get(11)?),
            total_items: non_neg_u32(r.get(12)?),
            completed_items: non_neg_u32(r.get(13)?),
            nodes_upserted: non_neg_u32(r.get(14)?),
            edges_upserted: non_neg_u32(r.get(15)?),
            workstreams_upserted: non_neg_u32(r.get(16)?),
            insights_created: non_neg_u32(r.get(17)?),
            cursor_json: r.get(18)?,
            pause_reason: r.get(19)?,
            error_message: r.get(20)?,
            started_ms: r.get(21)?,
            updated_ms: r.get(22)?,
            finished_ms: r.get(23)?,
        })
    }

    fn map_weave_item_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredWeaveItem> {
        Ok(StoredWeaveItem {
            item_key: r.get(0)?,
            schema_version: r.get(1)?,
            content_sha256: r.get(2)?,
            run_id: r.get(3)?,
            status: r.get(4)?,
            distilled_json: r.get(5)?,
            tokens_in: non_neg_u64(r.get(6)?),
            tokens_out: non_neg_u64(r.get(7)?),
            updated_ms: r.get(8)?,
        })
    }

    fn map_workstream_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredWorkstream> {
        Ok(StoredWorkstream {
            id: r.get(0)?,
            title: r.get(1)?,
            workstream_kind: r.get(2)?,
            cadence: r.get(3)?,
            health_status: r.get(4)?,
            summary_md: r.get(5)?,
            current_state: r.get(6)?,
            milestones_json: r.get(7)?,
            member_node_ids: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
            key_people_ids: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
            evidence_refs: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
            valid_from_ms: r.get(11)?,
            valid_until_ms: r.get(12)?,
            last_activity_ms: r.get(13)?,
            origin: r.get(14)?,
            user_pinned: r.get::<_, i32>(15)? != 0,
            archived: r.get::<_, i32>(16)? != 0,
            run_id: r.get(17)?,
            created_ms: r.get(18)?,
            updated_ms: r.get(19)?,
        })
    }

    fn map_weave_insight_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredWeaveInsight> {
        Ok(StoredWeaveInsight {
            id: r.get(0)?,
            fingerprint: r.get(1)?,
            kind: r.get(2)?,
            severity: r.get(3)?,
            confidence: r.get(4)?,
            title: r.get(5)?,
            summary: r.get(6)?,
            action_suggestion: r.get(7)?,
            workstream_ids: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
            related_node_ids: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
            evidence_refs: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
            status: r.get(11)?,
            resolution_note: r.get(12)?,
            valid_from_ms: r.get(13)?,
            valid_until_ms: r.get(14)?,
            run_id: r.get(15)?,
            created_ms: r.get(16)?,
            updated_ms: r.get(17)?,
            resolved_ms: r.get(18)?,
        })
    }

    fn exec_upsert_bitemporal_edge_tx(
        tx: &memoweave_storage::TxContext<'_>,
        item: &StoredBiTemporalEdge,
    ) -> memoweave_storage::Result<()> {
        let edge = &item.edge;
        let evidence_json =
            serde_json::to_string(&edge.evidence_ids).unwrap_or_else(|_| "[]".into());
        let conf = item.confidence.map(|c| c.clamp(0.0, 1.0));
        // Non-destructive invariant: an `llm_woven` upsert never overwrites a user `manual`
        // or `curated` edge's label, note, relation, or origin — it only enriches nullable
        // bi-temporal metadata while leaving manual curation intact.
        tx.execute(
            "INSERT INTO kbg_edges(
                id,from_id,to_id,relation,relation_label,note,origin,evidence_json,
                created_ms,updated_ms,deleted,valid_from_ms,valid_until_ms,confidence,superseded_by_edge_id
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
             ON CONFLICT(id) DO UPDATE SET
                from_id = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.from_id ELSE excluded.from_id END,
                to_id = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.to_id ELSE excluded.to_id END,
                relation = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.relation ELSE excluded.relation END,
                relation_label = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.relation_label ELSE excluded.relation_label END,
                note = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.note ELSE excluded.note END,
                origin = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.origin ELSE excluded.origin END,
                evidence_json = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.evidence_json ELSE excluded.evidence_json END,
                updated_ms = excluded.updated_ms,
                deleted = CASE WHEN kbg_edges.origin IN ('manual','curated') AND excluded.origin = 'llm_woven' THEN kbg_edges.deleted ELSE excluded.deleted END,
                valid_from_ms = COALESCE(excluded.valid_from_ms, kbg_edges.valid_from_ms),
                valid_until_ms = COALESCE(excluded.valid_until_ms, kbg_edges.valid_until_ms),
                confidence = COALESCE(excluded.confidence, kbg_edges.confidence),
                superseded_by_edge_id = COALESCE(excluded.superseded_by_edge_id, kbg_edges.superseded_by_edge_id)",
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
                item.valid_from_ms,
                item.valid_until_ms,
                conf,
                item.superseded_by_edge_id,
            ],
        )?;
        Ok(())
    }

    pub fn upsert_bitemporal_edge(
        &self,
        edge: &StoredBiTemporalEdge,
        background: bool,
    ) -> Result<(), UiError> {
        let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
            Self::exec_upsert_bitemporal_edge_tx(tx, edge)?;
            Ok(serde_json::json!({"id": edge.edge.id}))
        };
        if background {
            self.commit_background("upsert_bitemporal_edge", edge, apply)?;
        } else {
            self.commit("upsert_bitemporal_edge", edge, apply)?;
        }
        Ok(())
    }

    pub fn upsert_bitemporal_edges_batch(
        &self,
        edges: &[StoredBiTemporalEdge],
        background: bool,
    ) -> Result<u32, UiError> {
        if edges.is_empty() {
            return Ok(0);
        }
        let mut total = 0u32;
        for chunk in edges.chunks(WEAVE_BATCH_CHUNK_SIZE) {
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for item in chunk {
                    Self::exec_upsert_bitemporal_edge_tx(tx, item)?;
                }
                Ok(serde_json::json!({"bitemporal_edges": chunk.len()}))
            };
            if background {
                self.commit_background("upsert_bitemporal_edges_batch", &chunk.len(), apply)?;
            } else {
                self.commit("upsert_bitemporal_edges_batch", &chunk.len(), apply)?;
            }
            total = total.saturating_add(chunk.len() as u32);
        }
        Ok(total)
    }

    pub fn mark_edge_superseded(
        &self,
        old_edge_id: &str,
        new_edge_id: &str,
        valid_until_ms: Option<i64>,
        background: bool,
    ) -> Result<bool, UiError> {
        let old_id = old_edge_id.trim();
        let new_id = new_edge_id.trim();
        if old_id.is_empty() || new_id.is_empty() || old_id == new_id {
            return Ok(false);
        }
        let ts = now_ms();
        let effective_until = valid_until_ms.unwrap_or(ts);
        let payload = (old_id, new_id, effective_until);
        let mut updated = false;
        let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
            let changed = tx.execute(
                "UPDATE kbg_edges
                 SET superseded_by_edge_id=?2,
                     valid_until_ms=COALESCE(valid_until_ms, ?3),
                     updated_ms=?4
                 WHERE id=?1 AND deleted=0",
                rusqlite::params![old_id, new_id, effective_until, ts],
            )?;
            updated = changed > 0;
            Ok(serde_json::json!({"superseded": old_id, "by": new_id, "changed": changed}))
        };
        if background {
            self.commit_background("mark_edge_superseded", &payload, apply)?;
        } else {
            self.commit("mark_edge_superseded", &payload, apply)?;
        }
        Ok(updated)
    }

    pub fn list_bitemporal_edges(
        &self,
        include_deleted: bool,
    ) -> Result<Vec<StoredBiTemporalEdge>, UiError> {
        let sql = if include_deleted {
            "SELECT id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted,valid_from_ms,valid_until_ms,confidence,superseded_by_edge_id FROM kbg_edges"
        } else {
            "SELECT id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted,valid_from_ms,valid_until_ms,confidence,superseded_by_edge_id FROM kbg_edges WHERE deleted=0"
        };
        self.reader
            .query(|db| db.query_map(sql, [], Self::map_bitemporal_edge_row))
            .map_err(|_| kb_err())
    }

    /// Fast sparse lookup of bi-temporal metadata for active edges that carry any temporal,
    /// confidence, or supersession fields.
    pub fn list_edge_temporal_meta(&self) -> Result<BTreeMap<String, BiTemporalEdgeMeta>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT id,valid_from_ms,valid_until_ms,confidence,superseded_by_edge_id
                     FROM kbg_edges
                     WHERE deleted=0
                       AND (valid_from_ms IS NOT NULL
                            OR valid_until_ms IS NOT NULL
                            OR confidence IS NOT NULL
                            OR superseded_by_edge_id IS NOT NULL)",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            BiTemporalEdgeMeta {
                                valid_from_ms: r.get(1)?,
                                valid_until_ms: r.get(2)?,
                                confidence: r.get(3)?,
                                superseded_by_edge_id: r.get(4)?,
                            },
                        ))
                    },
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().collect())
    }

    pub fn upsert_weave_run(
        &self,
        run: &StoredWeaveRun,
        background: bool,
    ) -> Result<(), UiError> {
        let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
            tx.execute(
                "INSERT INTO kbg_weave_runs(
                    run_id,mode,scope_json,schema_version,status,stage,backend_label,
                    estimated_tokens,max_token_budget,tokens_in,tokens_out,llm_calls,
                    total_items,completed_items,nodes_upserted,edges_upserted,
                    workstreams_upserted,insights_created,cursor_json,pause_reason,
                    error_message,started_ms,updated_ms,finished_ms
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)
                 ON CONFLICT(run_id) DO UPDATE SET
                    mode=excluded.mode,
                    scope_json=excluded.scope_json,
                    schema_version=excluded.schema_version,
                    status=excluded.status,
                    stage=excluded.stage,
                    backend_label=excluded.backend_label,
                    estimated_tokens=excluded.estimated_tokens,
                    max_token_budget=excluded.max_token_budget,
                    tokens_in=excluded.tokens_in,
                    tokens_out=excluded.tokens_out,
                    llm_calls=excluded.llm_calls,
                    total_items=excluded.total_items,
                    completed_items=excluded.completed_items,
                    nodes_upserted=excluded.nodes_upserted,
                    edges_upserted=excluded.edges_upserted,
                    workstreams_upserted=excluded.workstreams_upserted,
                    insights_created=excluded.insights_created,
                    cursor_json=excluded.cursor_json,
                    pause_reason=excluded.pause_reason,
                    error_message=excluded.error_message,
                    updated_ms=excluded.updated_ms,
                    finished_ms=excluded.finished_ms",
                rusqlite::params![
                    run.run_id,
                    run.mode,
                    run.scope_json,
                    run.schema_version,
                    run.status,
                    run.stage,
                    run.backend_label,
                    run.estimated_tokens.min(i64::MAX as u64) as i64,
                    run.max_token_budget.min(i64::MAX as u64) as i64,
                    run.tokens_in.min(i64::MAX as u64) as i64,
                    run.tokens_out.min(i64::MAX as u64) as i64,
                    i64::from(run.llm_calls),
                    i64::from(run.total_items),
                    i64::from(run.completed_items),
                    i64::from(run.nodes_upserted),
                    i64::from(run.edges_upserted),
                    i64::from(run.workstreams_upserted),
                    i64::from(run.insights_created),
                    run.cursor_json,
                    run.pause_reason,
                    run.error_message,
                    run.started_ms,
                    run.updated_ms,
                    run.finished_ms,
                ],
            )?;
            Ok(serde_json::json!({"run_id": run.run_id, "status": run.status}))
        };
        if background {
            self.commit_background("upsert_weave_run", run, apply)?;
        } else {
            self.commit("upsert_weave_run", run, apply)?;
        }
        Ok(())
    }

    pub fn get_weave_run(&self, run_id: &str) -> Result<Option<StoredWeaveRun>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT run_id,mode,scope_json,schema_version,status,stage,backend_label,
                            estimated_tokens,max_token_budget,tokens_in,tokens_out,llm_calls,
                            total_items,completed_items,nodes_upserted,edges_upserted,
                            workstreams_upserted,insights_created,cursor_json,pause_reason,
                            error_message,started_ms,updated_ms,finished_ms
                     FROM kbg_weave_runs WHERE run_id=?1",
                    [run_id],
                    Self::map_weave_run_row,
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    pub fn latest_weave_run(&self) -> Result<Option<StoredWeaveRun>, UiError> {
        Ok(self.list_weave_runs(1)?.into_iter().next())
    }

    pub fn list_weave_runs(&self, limit: usize) -> Result<Vec<StoredWeaveRun>, UiError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let lim = limit.min(i64::MAX as usize) as i64;
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT run_id,mode,scope_json,schema_version,status,stage,backend_label,
                            estimated_tokens,max_token_budget,tokens_in,tokens_out,llm_calls,
                            total_items,completed_items,nodes_upserted,edges_upserted,
                            workstreams_upserted,insights_created,cursor_json,pause_reason,
                            error_message,started_ms,updated_ms,finished_ms
                     FROM kbg_weave_runs
                     ORDER BY updated_ms DESC, started_ms DESC
                     LIMIT ?1",
                    [lim],
                    Self::map_weave_run_row,
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn latest_resumable_weave_run(&self) -> Result<Option<StoredWeaveRun>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT run_id,mode,scope_json,schema_version,status,stage,backend_label,
                            estimated_tokens,max_token_budget,tokens_in,tokens_out,llm_calls,
                            total_items,completed_items,nodes_upserted,edges_upserted,
                            workstreams_upserted,insights_created,cursor_json,pause_reason,
                            error_message,started_ms,updated_ms,finished_ms
                     FROM kbg_weave_runs
                     WHERE status IN ('paused', 'failed')
                     ORDER BY updated_ms DESC
                     LIMIT 1",
                    [],
                    Self::map_weave_run_row,
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    /// Reconciles any `running` weave runs left behind by a crash or abrupt exit into
    /// resumable `paused` (`pause_reason = 'interrupted_restart'`) state with 0 re-billed tokens.
    /// Short-circuits read-only with 0 write transactions when no stale runs exist.
    pub fn reconcile_stale_running_weave_runs(&self) -> Result<u32, UiError> {
        let stale_count: i64 = self
            .reader
            .query(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM kbg_weave_runs WHERE status='running'",
                    [],
                    |r| r.get(0),
                )
            })
            .map_err(|_| kb_err())?;
        if stale_count <= 0 {
            return Ok(0);
        }
        let ts = now_ms();
        let mut updated = 0u32;
        self.commit_background("reconcile_stale_weave_runs", &ts, |tx| {
            let changed = tx.execute(
                "UPDATE kbg_weave_runs
                 SET status='paused',
                     pause_reason=COALESCE(NULLIF(pause_reason, ''), 'interrupted_restart'),
                     updated_ms=?1
                 WHERE status='running'",
                rusqlite::params![ts],
            )?;
            updated = changed as u32;
            Ok(serde_json::json!({"reconciled_runs": updated}))
        })?;
        Ok(updated)
    }

    fn exec_upsert_weave_item_tx(
        tx: &memoweave_storage::TxContext<'_>,
        item: &StoredWeaveItem,
    ) -> memoweave_storage::Result<()> {
        tx.execute(
            "INSERT INTO kbg_weave_items(
                item_key,schema_version,content_sha256,run_id,status,distilled_json,
                tokens_in,tokens_out,updated_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(item_key, schema_version) DO UPDATE SET
                content_sha256=excluded.content_sha256,
                run_id=excluded.run_id,
                status=excluded.status,
                distilled_json=excluded.distilled_json,
                tokens_in=excluded.tokens_in,
                tokens_out=excluded.tokens_out,
                updated_ms=excluded.updated_ms",
            rusqlite::params![
                item.item_key,
                item.schema_version,
                item.content_sha256,
                item.run_id,
                item.status,
                item.distilled_json,
                item.tokens_in.min(i64::MAX as u64) as i64,
                item.tokens_out.min(i64::MAX as u64) as i64,
                item.updated_ms,
            ],
        )?;
        Ok(())
    }

    pub fn upsert_weave_item(
        &self,
        item: &StoredWeaveItem,
        background: bool,
    ) -> Result<(), UiError> {
        let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
            Self::exec_upsert_weave_item_tx(tx, item)?;
            Ok(serde_json::json!({"item_key": item.item_key}))
        };
        if background {
            self.commit_background("upsert_weave_item", item, apply)?;
        } else {
            self.commit("upsert_weave_item", item, apply)?;
        }
        Ok(())
    }

    pub fn upsert_weave_items_batch(
        &self,
        items: &[StoredWeaveItem],
        background: bool,
    ) -> Result<u32, UiError> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut total = 0u32;
        for chunk in items.chunks(WEAVE_BATCH_CHUNK_SIZE) {
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for item in chunk {
                    Self::exec_upsert_weave_item_tx(tx, item)?;
                }
                Ok(serde_json::json!({"weave_items": chunk.len()}))
            };
            if background {
                self.commit_background("upsert_weave_items_batch", &chunk.len(), apply)?;
            } else {
                self.commit("upsert_weave_items_batch", &chunk.len(), apply)?;
            }
            total = total.saturating_add(chunk.len() as u32);
        }
        Ok(total)
    }

    pub fn get_weave_item(
        &self,
        item_key: &str,
        schema_version: i32,
    ) -> Result<Option<StoredWeaveItem>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT item_key,schema_version,content_sha256,run_id,status,distilled_json,tokens_in,tokens_out,updated_ms
                     FROM kbg_weave_items
                     WHERE item_key=?1 AND schema_version=?2",
                    rusqlite::params![item_key, schema_version],
                    Self::map_weave_item_row,
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    /// Fast preflight cache lookup mapping `item_key -> content_sha256` for completed
    /// distillations at `schema_version`.
    pub fn list_cached_weave_item_hashes(
        &self,
        schema_version: i32,
    ) -> Result<BTreeMap<String, String>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT item_key, content_sha256
                     FROM kbg_weave_items
                     WHERE schema_version=?1 AND status='completed'",
                    [schema_version],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().collect())
    }

    pub fn list_weave_items_for_run(&self, run_id: &str) -> Result<Vec<StoredWeaveItem>, UiError> {
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT item_key,schema_version,content_sha256,run_id,status,distilled_json,tokens_in,tokens_out,updated_ms
                     FROM kbg_weave_items
                     WHERE run_id=?1
                     ORDER BY updated_ms DESC",
                    [run_id],
                    Self::map_weave_item_row,
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn list_completed_weave_items(
        &self,
        schema_version: i32,
        limit: usize,
    ) -> Result<Vec<StoredWeaveItem>, UiError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let lim = limit.min(i64::MAX as usize) as i64;
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT item_key,schema_version,content_sha256,run_id,status,distilled_json,tokens_in,tokens_out,updated_ms
                     FROM kbg_weave_items
                     WHERE schema_version=?1 AND status='completed'
                     ORDER BY updated_ms DESC
                     LIMIT ?2",
                    rusqlite::params![schema_version, lim],
                    Self::map_weave_item_row,
                )
            })
            .map_err(|_| kb_err())
    }

    fn exec_upsert_workstream_tx(
        tx: &memoweave_storage::TxContext<'_>,
        ws: &StoredWorkstream,
    ) -> memoweave_storage::Result<()> {
        let members_json =
            serde_json::to_string(&ws.member_node_ids).unwrap_or_else(|_| "[]".into());
        let people_json =
            serde_json::to_string(&ws.key_people_ids).unwrap_or_else(|_| "[]".into());
        let evidence_json =
            serde_json::to_string(&ws.evidence_refs).unwrap_or_else(|_| "[]".into());
        tx.execute(
            "INSERT INTO kbg_workstreams(
                id,title,workstream_kind,cadence,health_status,summary_md,current_state,
                milestones_json,member_node_ids_json,key_people_ids_json,evidence_refs_json,
                valid_from_ms,valid_until_ms,last_activity_ms,origin,user_pinned,archived,
                run_id,created_ms,updated_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)
             ON CONFLICT(id) DO UPDATE SET
                title = CASE WHEN kbg_workstreams.user_pinned = 1 AND excluded.origin = 'llm_woven' THEN kbg_workstreams.title ELSE excluded.title END,
                workstream_kind = excluded.workstream_kind,
                cadence = excluded.cadence,
                health_status = excluded.health_status,
                summary_md = excluded.summary_md,
                current_state = excluded.current_state,
                milestones_json = excluded.milestones_json,
                member_node_ids_json = excluded.member_node_ids_json,
                key_people_ids_json = excluded.key_people_ids_json,
                evidence_refs_json = excluded.evidence_refs_json,
                valid_from_ms = COALESCE(excluded.valid_from_ms, kbg_workstreams.valid_from_ms),
                valid_until_ms = excluded.valid_until_ms,
                last_activity_ms = MAX(kbg_workstreams.last_activity_ms, excluded.last_activity_ms),
                origin = CASE WHEN kbg_workstreams.origin = 'manual' AND excluded.origin = 'llm_woven' THEN kbg_workstreams.origin ELSE excluded.origin END,
                user_pinned = MAX(kbg_workstreams.user_pinned, excluded.user_pinned),
                archived = CASE WHEN kbg_workstreams.archived = 1 AND excluded.origin = 'llm_woven' THEN 1 ELSE excluded.archived END,
                run_id = COALESCE(excluded.run_id, kbg_workstreams.run_id),
                updated_ms = excluded.updated_ms",
            rusqlite::params![
                ws.id,
                ws.title,
                ws.workstream_kind,
                ws.cadence,
                ws.health_status,
                ws.summary_md,
                ws.current_state,
                ws.milestones_json,
                members_json,
                people_json,
                evidence_json,
                ws.valid_from_ms,
                ws.valid_until_ms,
                ws.last_activity_ms,
                ws.origin,
                i32::from(ws.user_pinned),
                i32::from(ws.archived),
                ws.run_id,
                ws.created_ms,
                ws.updated_ms,
            ],
        )?;
        Ok(())
    }

    pub fn upsert_workstream(
        &self,
        ws: &StoredWorkstream,
        background: bool,
    ) -> Result<(), UiError> {
        let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
            Self::exec_upsert_workstream_tx(tx, ws)?;
            Ok(serde_json::json!({"workstream_id": ws.id}))
        };
        if background {
            self.commit_background("upsert_workstream", ws, apply)?;
        } else {
            self.commit("upsert_workstream", ws, apply)?;
        }
        Ok(())
    }

    pub fn upsert_workstreams_batch(
        &self,
        items: &[StoredWorkstream],
        background: bool,
    ) -> Result<u32, UiError> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut total = 0u32;
        for chunk in items.chunks(WEAVE_BATCH_CHUNK_SIZE) {
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for ws in chunk {
                    Self::exec_upsert_workstream_tx(tx, ws)?;
                }
                Ok(serde_json::json!({"workstreams": chunk.len()}))
            };
            if background {
                self.commit_background("upsert_workstreams_batch", &chunk.len(), apply)?;
            } else {
                self.commit("upsert_workstreams_batch", &chunk.len(), apply)?;
            }
            total = total.saturating_add(chunk.len() as u32);
        }
        Ok(total)
    }

    pub fn get_workstream(&self, id: &str) -> Result<Option<StoredWorkstream>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT id,title,workstream_kind,cadence,health_status,summary_md,current_state,
                            milestones_json,member_node_ids_json,key_people_ids_json,evidence_refs_json,
                            valid_from_ms,valid_until_ms,last_activity_ms,origin,user_pinned,archived,
                            run_id,created_ms,updated_ms
                     FROM kbg_workstreams WHERE id=?1",
                    [id],
                    Self::map_workstream_row,
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    pub fn list_workstreams(
        &self,
        include_archived: bool,
        limit: usize,
    ) -> Result<Vec<StoredWorkstream>, UiError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let lim = limit.min(i64::MAX as usize) as i64;
        let sql = if include_archived {
            "SELECT id,title,workstream_kind,cadence,health_status,summary_md,current_state,
                    milestones_json,member_node_ids_json,key_people_ids_json,evidence_refs_json,
                    valid_from_ms,valid_until_ms,last_activity_ms,origin,user_pinned,archived,
                    run_id,created_ms,updated_ms
             FROM kbg_workstreams
             ORDER BY archived ASC, user_pinned DESC, last_activity_ms DESC, updated_ms DESC
             LIMIT ?1"
        } else {
            "SELECT id,title,workstream_kind,cadence,health_status,summary_md,current_state,
                    milestones_json,member_node_ids_json,key_people_ids_json,evidence_refs_json,
                    valid_from_ms,valid_until_ms,last_activity_ms,origin,user_pinned,archived,
                    run_id,created_ms,updated_ms
             FROM kbg_workstreams
             WHERE archived=0
             ORDER BY user_pinned DESC, last_activity_ms DESC, updated_ms DESC
             LIMIT ?1"
        };
        self.reader
            .query(|db| db.query_map(sql, [lim], Self::map_workstream_row))
            .map_err(|_| kb_err())
    }

    pub fn set_workstream_pinned(&self, id: &str, pinned: bool) -> Result<bool, UiError> {
        let ts = now_ms();
        let mut updated = false;
        self.commit("set_workstream_pinned", &(id, pinned), |tx| {
            let changed = tx.execute(
                "UPDATE kbg_workstreams SET user_pinned=?2, updated_ms=?3 WHERE id=?1",
                rusqlite::params![id, i32::from(pinned), ts],
            )?;
            updated = changed > 0;
            Ok(serde_json::json!({"id": id, "pinned": pinned, "changed": changed}))
        })?;
        Ok(updated)
    }

    pub fn set_workstream_archived(&self, id: &str, archived: bool) -> Result<bool, UiError> {
        let ts = now_ms();
        let mut updated = false;
        self.commit("set_workstream_archived", &(id, archived), |tx| {
            let changed = tx.execute(
                "UPDATE kbg_workstreams SET archived=?2, updated_ms=?3 WHERE id=?1",
                rusqlite::params![id, i32::from(archived), ts],
            )?;
            updated = changed > 0;
            Ok(serde_json::json!({"id": id, "archived": archived, "changed": changed}))
        })?;
        Ok(updated)
    }

    /// Inserts or updates a weave insight deduplicated by `fingerprint`.
    /// Returns `Ok(true)` if inserted or updated while still `active`, or `Ok(false)` if
    /// suppressed because an existing insight with the same fingerprint was already
    /// `dismissed`, `resolved`, or `accepted` (anti-resurrection invariant).
    fn exec_upsert_weave_insight_tx(
        tx: &memoweave_storage::TxContext<'_>,
        insight: &StoredWeaveInsight,
    ) -> memoweave_storage::Result<bool> {
        let existing_status: Option<String> = tx
            .query_map(
                "SELECT status FROM kbg_weave_insights WHERE fingerprint=?1 LIMIT 1",
                rusqlite::params![insight.fingerprint],
                |r| r.get(0),
            )?
            .into_iter()
            .next();
        if let Some(ref st) = existing_status
            && matches!(st.as_str(), "dismissed" | "resolved" | "accepted")
            && insight.status == "active"
        {
            return Ok(false);
        }
        let ws_json =
            serde_json::to_string(&insight.workstream_ids).unwrap_or_else(|_| "[]".into());
        let nodes_json =
            serde_json::to_string(&insight.related_node_ids).unwrap_or_else(|_| "[]".into());
        let evidence_json =
            serde_json::to_string(&insight.evidence_refs).unwrap_or_else(|_| "[]".into());
        let conf = insight.confidence.clamp(0.0, 1.0);
        tx.execute(
            "INSERT INTO kbg_weave_insights(
                id,fingerprint,kind,severity,confidence,title,summary,action_suggestion,
                workstream_ids_json,related_node_ids_json,evidence_refs_json,status,
                resolution_note,valid_from_ms,valid_until_ms,run_id,created_ms,updated_ms,resolved_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)
             ON CONFLICT(fingerprint) DO UPDATE SET
                kind=excluded.kind,
                severity=excluded.severity,
                confidence=excluded.confidence,
                title=excluded.title,
                summary=excluded.summary,
                action_suggestion=excluded.action_suggestion,
                workstream_ids_json=excluded.workstream_ids_json,
                related_node_ids_json=excluded.related_node_ids_json,
                evidence_refs_json=excluded.evidence_refs_json,
                valid_from_ms=COALESCE(excluded.valid_from_ms, kbg_weave_insights.valid_from_ms),
                valid_until_ms=excluded.valid_until_ms,
                run_id=COALESCE(excluded.run_id, kbg_weave_insights.run_id),
                updated_ms=excluded.updated_ms",
            rusqlite::params![
                insight.id,
                insight.fingerprint,
                insight.kind,
                insight.severity,
                conf,
                insight.title,
                insight.summary,
                insight.action_suggestion,
                ws_json,
                nodes_json,
                evidence_json,
                insight.status,
                insight.resolution_note,
                insight.valid_from_ms,
                insight.valid_until_ms,
                insight.run_id,
                insight.created_ms,
                insight.updated_ms,
                insight.resolved_ms,
            ],
        )?;
        Ok(true)
    }

    pub fn upsert_weave_insight(
        &self,
        insight: &StoredWeaveInsight,
        background: bool,
    ) -> Result<bool, UiError> {
        let mut applied = false;
        let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
            applied = Self::exec_upsert_weave_insight_tx(tx, insight)?;
            Ok(serde_json::json!({"fingerprint": insight.fingerprint, "applied": applied}))
        };
        if background {
            self.commit_background("upsert_weave_insight", insight, apply)?;
        } else {
            self.commit("upsert_weave_insight", insight, apply)?;
        }
        Ok(applied)
    }

    pub fn upsert_weave_insights_batch(
        &self,
        items: &[StoredWeaveInsight],
        background: bool,
    ) -> Result<u32, UiError> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut applied_total = 0u32;
        for chunk in items.chunks(WEAVE_BATCH_CHUNK_SIZE) {
            let mut chunk_applied = 0u32;
            let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
                for item in chunk {
                    if Self::exec_upsert_weave_insight_tx(tx, item)? {
                        chunk_applied += 1;
                    }
                }
                Ok(serde_json::json!({"insights_applied": chunk_applied}))
            };
            if background {
                self.commit_background("upsert_weave_insights_batch", &chunk.len(), apply)?;
            } else {
                self.commit("upsert_weave_insights_batch", &chunk.len(), apply)?;
            }
            applied_total = applied_total.saturating_add(chunk_applied);
        }
        Ok(applied_total)
    }

    pub fn get_weave_insight(&self, id: &str) -> Result<Option<StoredWeaveInsight>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT id,fingerprint,kind,severity,confidence,title,summary,action_suggestion,
                            workstream_ids_json,related_node_ids_json,evidence_refs_json,status,
                            resolution_note,valid_from_ms,valid_until_ms,run_id,created_ms,updated_ms,resolved_ms
                     FROM kbg_weave_insights WHERE id=?1",
                    [id],
                    Self::map_weave_insight_row,
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    pub fn list_weave_insights(
        &self,
        status: Option<&str>,
        kind: Option<&str>,
        workstream_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<StoredWeaveInsight>, UiError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let clean_status = status.map(str::trim).filter(|s| !s.is_empty() && *s != "all");
        let clean_kind = kind.map(str::trim).filter(|s| !s.is_empty() && *s != "all");
        let clean_ws = workstream_id.map(str::trim).filter(|s| !s.is_empty());
        // When filtering in-Rust by workstream_id we scan a wider window so truncation
        // never drops matching insights for a specific workstream.
        let sql_limit = if clean_ws.is_some() {
            limit.saturating_mul(8).clamp(limit, 1000)
        } else {
            limit.min(1000)
        } as i64;
        let mut rows = self
            .reader
            .query(|db| match (clean_status, clean_kind) {
                (Some(st), Some(kd)) => db.query_map(
                    "SELECT id,fingerprint,kind,severity,confidence,title,summary,action_suggestion,
                            workstream_ids_json,related_node_ids_json,evidence_refs_json,status,
                            resolution_note,valid_from_ms,valid_until_ms,run_id,created_ms,updated_ms,resolved_ms
                     FROM kbg_weave_insights
                     WHERE status=?1 AND kind=?2
                     ORDER BY CASE lower(severity)
                         WHEN 'critical' THEN 0
                         WHEN 'high' THEN 1
                         WHEN 'medium' THEN 2
                         WHEN 'low' THEN 3
                         ELSE 4
                     END ASC, confidence DESC, updated_ms DESC
                     LIMIT ?3",
                    rusqlite::params![st, kd, sql_limit],
                    Self::map_weave_insight_row,
                ),
                (Some(st), None) => db.query_map(
                    "SELECT id,fingerprint,kind,severity,confidence,title,summary,action_suggestion,
                            workstream_ids_json,related_node_ids_json,evidence_refs_json,status,
                            resolution_note,valid_from_ms,valid_until_ms,run_id,created_ms,updated_ms,resolved_ms
                     FROM kbg_weave_insights
                     WHERE status=?1
                     ORDER BY CASE lower(severity)
                         WHEN 'critical' THEN 0
                         WHEN 'high' THEN 1
                         WHEN 'medium' THEN 2
                         WHEN 'low' THEN 3
                         ELSE 4
                     END ASC, confidence DESC, updated_ms DESC
                     LIMIT ?2",
                    rusqlite::params![st, sql_limit],
                    Self::map_weave_insight_row,
                ),
                (None, Some(kd)) => db.query_map(
                    "SELECT id,fingerprint,kind,severity,confidence,title,summary,action_suggestion,
                            workstream_ids_json,related_node_ids_json,evidence_refs_json,status,
                            resolution_note,valid_from_ms,valid_until_ms,run_id,created_ms,updated_ms,resolved_ms
                     FROM kbg_weave_insights
                     WHERE kind=?1
                     ORDER BY CASE lower(severity)
                         WHEN 'critical' THEN 0
                         WHEN 'high' THEN 1
                         WHEN 'medium' THEN 2
                         WHEN 'low' THEN 3
                         ELSE 4
                     END ASC, confidence DESC, updated_ms DESC
                     LIMIT ?2",
                    rusqlite::params![kd, sql_limit],
                    Self::map_weave_insight_row,
                ),
                (None, None) => db.query_map(
                    "SELECT id,fingerprint,kind,severity,confidence,title,summary,action_suggestion,
                            workstream_ids_json,related_node_ids_json,evidence_refs_json,status,
                            resolution_note,valid_from_ms,valid_until_ms,run_id,created_ms,updated_ms,resolved_ms
                     FROM kbg_weave_insights
                     ORDER BY CASE lower(severity)
                         WHEN 'critical' THEN 0
                         WHEN 'high' THEN 1
                         WHEN 'medium' THEN 2
                         WHEN 'low' THEN 3
                         ELSE 4
                     END ASC, confidence DESC, updated_ms DESC
                     LIMIT ?1",
                    rusqlite::params![sql_limit],
                    Self::map_weave_insight_row,
                ),
            })
            .map_err(|_| kb_err())?;
        if let Some(ws_id) = clean_ws {
            rows.retain(|item| item.workstream_ids.iter().any(|w| w == ws_id));
        }
        rows.sort_by(|a, b| {
            severity_rank(&a.severity)
                .cmp(&severity_rank(&b.severity))
                .then_with(|| {
                    b.confidence
                        .partial_cmp(&a.confidence)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.updated_ms.cmp(&a.updated_ms))
        });
        rows.truncate(limit);
        Ok(rows)
    }

    pub fn resolve_weave_insight(
        &self,
        insight_id: &str,
        status: &str,
        note: Option<&str>,
    ) -> Result<Option<StoredWeaveInsight>, UiError> {
        let clean_status = status.trim().to_ascii_lowercase();
        if !valid_insight_status(&clean_status) {
            return Err(error(
                "invalid_insight_status",
                "无效的洞察状态，仅支持 active、accepted、resolved 或 dismissed。",
            ));
        }
        let clean_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(1000).collect::<String>());
        let ts = now_ms();
        let resolved_ms = if clean_status == "active" {
            None
        } else {
            Some(ts)
        };
        let mut changed_any = false;
        self.commit(
            "resolve_weave_insight",
            &(insight_id, &clean_status, &clean_note),
            |tx| {
                let changed = tx.execute(
                    "UPDATE kbg_weave_insights
                     SET status=?2,
                         resolution_note=COALESCE(?3, resolution_note),
                         updated_ms=?4,
                         resolved_ms=?5
                     WHERE id=?1",
                    rusqlite::params![insight_id, clean_status, clean_note, ts, resolved_ms],
                )?;
                changed_any = changed > 0;
                Ok(serde_json::json!({"id": insight_id, "status": clean_status, "changed": changed}))
            },
        )?;
        if !changed_any {
            return Ok(None);
        }
        self.get_weave_insight(insight_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_policy::{Grant, Permission, UseScope};
    use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};

    fn enable_memory(profile: &LocalProfile) {
        let policy = profile.policy();
        let snap = policy.snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: BTreeSet::from([crate::profile::memory_resource()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        });
        policy
            .replace_grants(snap.epochs.policy, grants, "test-enable-memory")
            .unwrap();
    }

    #[test]
    fn kbg_v11_to_v12_additive_migration_preserves_existing_edges_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("upgrade.db");

        // 1. Open DB strictly at KBG v1..v11 (pre-Phase 6 schema) and seed an edge.
        {
            let mut reg_v11 = MigrationRegistry::default();
            for m in [
                migration(),
                index_and_grooming_migration(),
                perception_depth_migration(),
                neural_vectors_migration(),
                meeting_summaries_migration(),
                meeting_summaries_closure_migration(),
                turn_telemetry_migration(),
                user_profile_and_briefings_migration(),
                audio_attribution_and_folder_organizer_migration(),
                watched_folders_and_audio_bookmarks_migration(),
                hot_path_indexes_migration(),
            ] {
                reg_v11.register(m).unwrap();
            }
            let db = Storage::open(&db_path, DatabaseKey::from_bytes([77; 32]), &reg_v11).unwrap();
            let writer = db.module_writer("KBG").unwrap();
            let spec = CommandSpec {
                idempotency_key: "kbg:seed-v11-edge".into(),
                input_hash: input_hash("seed-v11-edge"),
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                compare_and_swap: vec![],
            };
            writer
                .command(
                    &spec,
                    || Ok(()),
                    |tx| {
                        tx.execute(
                            "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted)
                             VALUES('e-legacy','n1','n2','relates_to','关联',NULL,'manual','[]',1000,1000,0)",
                            [],
                        )?;
                        Ok(serde_json::json!({"ok": true}))
                    },
                )
                .unwrap();
        }

        // 2. Re-open with full v1..v12 registry -> migration runs cleanly, legacy edge intact!
        let mut reg_v12 = MigrationRegistry::default();
        for m in [
            migration(),
            index_and_grooming_migration(),
            perception_depth_migration(),
            neural_vectors_migration(),
            meeting_summaries_migration(),
            meeting_summaries_closure_migration(),
            turn_telemetry_migration(),
            user_profile_and_briefings_migration(),
            audio_attribution_and_folder_organizer_migration(),
            watched_folders_and_audio_bookmarks_migration(),
            hot_path_indexes_migration(),
            knowledge_weaving_migration(),
        ] {
            reg_v12.register(m).unwrap();
        }
        let db = Storage::open(&db_path, DatabaseKey::from_bytes([77; 32]), &reg_v12).unwrap();
        let (id, vf, vu, conf, sup): (String, Option<i64>, Option<i64>, Option<f64>, Option<String>) =
            db.read_view()
                .query(|c| {
                    c.query_row(
                        "SELECT id,valid_from_ms,valid_until_ms,confidence,superseded_by_edge_id FROM kbg_edges WHERE id='e-legacy'",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                    )
                })
                .unwrap();
        assert_eq!(id, "e-legacy");
        assert!(vf.is_none() && vu.is_none() && conf.is_none() && sup.is_none());

        // All 4 new tables must exist and be queryable.
        for tbl in [
            "kbg_weave_runs",
            "kbg_weave_items",
            "kbg_workstreams",
            "kbg_weave_insights",
        ] {
            let cnt: i64 = db
                .read_view()
                .query(|c| c.query_row(&format!("SELECT COUNT(*) FROM {tbl}"), [], |r| r.get(0)))
                .unwrap();
            assert_eq!(cnt, 0);
        }
        drop(db);

        // 3. Re-opening again at v12 must be 100% idempotent.
        let db2 = Storage::open(&db_path, DatabaseKey::from_bytes([77; 32]), &reg_v12).unwrap();
        assert!(db2.db_health().unwrap().integrity_ok);
    }

    #[test]
    fn weave_store_crud_bitemporal_edges_stale_reconcile_and_insight_anti_resurrection() {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        enable_memory(&profile);
        let kb = KbStore::new(profile).unwrap();
        let ts = now_ms();

        // 1. Stale running weave run reconciles cleanly to paused('interrupted_restart').
        assert_eq!(kb.reconcile_stale_running_weave_runs().unwrap(), 0);
        let run = StoredWeaveRun {
            run_id: "weave-run-1".into(),
            mode: "deep".into(),
            scope_json: r#"{"kind":"incremental"}"#.into(),
            schema_version: 1,
            status: "running".into(),
            stage: "distill".into(),
            backend_label: "built-in:test".into(),
            estimated_tokens: 12_000,
            max_token_budget: 100_000,
            tokens_in: 3_100,
            tokens_out: 900,
            llm_calls: 2,
            total_items: 10,
            completed_items: 4,
            nodes_upserted: 6,
            edges_upserted: 5,
            workstreams_upserted: 0,
            insights_created: 0,
            cursor_json: r#"{"batch":2}"#.into(),
            pause_reason: None,
            error_message: None,
            started_ms: ts - 5000,
            updated_ms: ts - 1000,
            finished_ms: None,
        };
        kb.upsert_weave_run(&run, true).unwrap();
        assert_eq!(kb.reconcile_stale_running_weave_runs().unwrap(), 1);
        let resumed = kb.latest_resumable_weave_run().unwrap().expect("resumable run");
        assert_eq!(resumed.run_id, "weave-run-1");
        assert_eq!(resumed.status, "paused");
        assert_eq!(resumed.pause_reason.as_deref(), Some("interrupted_restart"));
        assert_eq!(resumed.tokens_in, 3_100);
        assert_eq!(resumed.completed_items, 4);

        // 2. Content-addressed item cache lookup.
        let item = StoredWeaveItem {
            item_key: "node:doc-1".into(),
            schema_version: 1,
            content_sha256: "abc123".into(),
            run_id: "weave-run-1".into(),
            status: "completed".into(),
            distilled_json: r#"{"entities":[]}"#.into(),
            tokens_in: 1200,
            tokens_out: 300,
            updated_ms: ts,
        };
        kb.upsert_weave_item(&item, true).unwrap();
        let hashes = kb.list_cached_weave_item_hashes(1).unwrap();
        assert_eq!(hashes.get("node:doc-1").map(String::as_str), Some("abc123"));
        assert_eq!(kb.list_weave_items_for_run("weave-run-1").unwrap().len(), 1);

        // 3. Bi-temporal edges: manual edge label preserved against llm_woven, and supersession works.
        kb.upsert_edge(&StoredKbEdge {
            id: "e-manual".into(),
            from_id: "n-a".into(),
            to_id: "n-b".into(),
            relation: "depends_on".into(),
            relation_label: "用户手动标注依赖".into(),
            note: Some("keep-me".into()),
            origin: "manual".into(),
            evidence_ids: vec!["ev1".into()],
            created_ms: ts - 100,
            updated_ms: ts - 100,
            deleted: false,
        })
        .unwrap();
        kb.upsert_bitemporal_edge(
            &StoredBiTemporalEdge {
                edge: StoredKbEdge {
                    id: "e-manual".into(),
                    from_id: "n-a".into(),
                    to_id: "n-b".into(),
                    relation: "relates_to".into(),
                    relation_label: "LLM猜测关系".into(),
                    note: Some("overwrite-attempt".into()),
                    origin: "llm_woven".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts,
                    deleted: false,
                },
                valid_from_ms: Some(ts - 10_000),
                valid_until_ms: None,
                confidence: Some(0.92),
                superseded_by_edge_id: None,
            },
            true,
        )
        .unwrap();
        let edges = kb.list_bitemporal_edges(false).unwrap();
        let e_man = edges.iter().find(|e| e.edge.id == "e-manual").unwrap();
        assert_eq!(e_man.edge.relation_label, "用户手动标注依赖");
        assert_eq!(e_man.edge.note.as_deref(), Some("keep-me"));
        assert_eq!(e_man.edge.origin, "manual");
        assert_eq!(e_man.confidence, Some(0.92));

        assert!(
            kb.mark_edge_superseded("e-manual", "e-new", Some(ts), true)
                .unwrap()
        );
        let meta = kb.list_edge_temporal_meta().unwrap();
        assert_eq!(
            meta.get("e-manual")
                .and_then(|m| m.superseded_by_edge_id.as_deref()),
            Some("e-new")
        );

        // Origin upgrade: `auto` -> `llm_woven` -> `manual` must update origin,
        // and subsequent `llm_woven` upsert must NOT overwrite the now-`manual` edge!
        kb.upsert_edge(&StoredKbEdge {
            id: "e-origin-upgrade".into(),
            from_id: "n-a".into(),
            to_id: "n-c".into(),
            relation: "relates_to".into(),
            relation_label: "自动关联".into(),
            note: None,
            origin: "auto".into(),
            evidence_ids: vec![],
            created_ms: ts - 200,
            updated_ms: ts - 200,
            deleted: false,
        })
        .unwrap();
        kb.upsert_bitemporal_edge(
            &StoredBiTemporalEdge {
                edge: StoredKbEdge {
                    id: "e-origin-upgrade".into(),
                    from_id: "n-a".into(),
                    to_id: "n-c".into(),
                    relation: "depends_on".into(),
                    relation_label: "织网依赖".into(),
                    note: None,
                    origin: "llm_woven".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts,
                    deleted: false,
                },
                valid_from_ms: Some(ts),
                valid_until_ms: None,
                confidence: Some(0.85),
                superseded_by_edge_id: None,
            },
            true,
        )
        .unwrap();
        assert_eq!(
            kb.list_bitemporal_edges(false)
                .unwrap()
                .into_iter()
                .find(|e| e.edge.id == "e-origin-upgrade")
                .unwrap()
                .edge
                .origin,
            "llm_woven"
        );
        kb.upsert_bitemporal_edge(
            &StoredBiTemporalEdge {
                edge: StoredKbEdge {
                    id: "e-origin-upgrade".into(),
                    from_id: "n-a".into(),
                    to_id: "n-c".into(),
                    relation: "blocks".into(),
                    relation_label: "人工确认阻塞".into(),
                    note: Some("user-locked".into()),
                    origin: "manual".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts + 10,
                    deleted: false,
                },
                valid_from_ms: Some(ts),
                valid_until_ms: None,
                confidence: Some(1.0),
                superseded_by_edge_id: None,
            },
            false,
        )
        .unwrap();
        // Subsequent llm_woven attempt must respect upgraded manual origin.
        kb.upsert_bitemporal_edge(
            &StoredBiTemporalEdge {
                edge: StoredKbEdge {
                    id: "e-origin-upgrade".into(),
                    from_id: "n-a".into(),
                    to_id: "n-c".into(),
                    relation: "relates_to".into(),
                    relation_label: "不应覆盖人工".into(),
                    note: None,
                    origin: "llm_woven".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts + 20,
                    deleted: false,
                },
                valid_from_ms: None,
                valid_until_ms: None,
                confidence: Some(0.6),
                superseded_by_edge_id: None,
            },
            true,
        )
        .unwrap();
        let upgraded = kb
            .list_bitemporal_edges(false)
            .unwrap()
            .into_iter()
            .find(|e| e.edge.id == "e-origin-upgrade")
            .unwrap();
        assert_eq!(upgraded.edge.origin, "manual");
        assert_eq!(upgraded.edge.relation_label, "人工确认阻塞");
        assert_eq!(upgraded.edge.note.as_deref(), Some("user-locked"));

        // 4. Workstream pinning protects title against llm_woven overwrites.
        let ws = StoredWorkstream {
            id: "ws-1".into(),
            title: "季度履约专项".into(),
            workstream_kind: "recurring_cycle".into(),
            cadence: "weekly".into(),
            health_status: "at_risk".into(),
            summary_md: "总结".into(),
            current_state: "等待审批".into(),
            milestones_json: "[]".into(),
            member_node_ids: vec!["n-a".into(), "n-b".into()],
            key_people_ids: vec!["p-1".into()],
            evidence_refs: vec!["node:n-a".into()],
            valid_from_ms: Some(ts - 86_400_000),
            valid_until_ms: None,
            last_activity_ms: ts,
            origin: "llm_woven".into(),
            user_pinned: false,
            archived: false,
            run_id: Some("weave-run-1".into()),
            created_ms: ts,
            updated_ms: ts,
        };
        kb.upsert_workstream(&ws, true).unwrap();
        assert!(kb.set_workstream_pinned("ws-1", true).unwrap());
        let mut ws_renamed = ws.clone();
        ws_renamed.title = "LLM新标题".into();
        ws_renamed.current_state = "已推进".into();
        kb.upsert_workstream(&ws_renamed, true).unwrap();
        let got_ws = kb.get_workstream("ws-1").unwrap().unwrap();
        assert_eq!(got_ws.title, "季度履约专项");
        assert_eq!(got_ws.current_state, "已推进");
        assert!(got_ws.user_pinned);

        // 5. Insights: priority ordering + dismissed anti-resurrection!
        let ins_low = StoredWeaveInsight {
            id: "ins-low".into(),
            fingerprint: "fp-low".into(),
            kind: "hidden_dependency".into(),
            severity: "low".into(),
            confidence: 0.80,
            title: "低优观察".into(),
            summary: "摘要".into(),
            action_suggestion: "观察".into(),
            workstream_ids: vec!["ws-1".into()],
            related_node_ids: vec!["n-a".into()],
            evidence_refs: vec!["node:n-a".into()],
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: None,
            valid_until_ms: None,
            run_id: Some("weave-run-1".into()),
            created_ms: ts,
            updated_ms: ts,
            resolved_ms: None,
        };
        let ins_high = StoredWeaveInsight {
            id: "ins-high".into(),
            fingerprint: "fp-high".into(),
            kind: "recurring_bottleneck".into(),
            severity: "high".into(),
            confidence: 0.91,
            title: "跨周期阻塞".into(),
            summary: "连续三周卡在同环节".into(),
            action_suggestion: "升级对齐".into(),
            workstream_ids: vec!["ws-1".into()],
            related_node_ids: vec!["n-b".into()],
            evidence_refs: vec!["node:n-b".into()],
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: None,
            valid_until_ms: None,
            run_id: Some("weave-run-1".into()),
            created_ms: ts,
            updated_ms: ts - 10,
            resolved_ms: None,
        };
        let ins_low_newer = StoredWeaveInsight {
            id: "ins-low-2".into(),
            fingerprint: "fp-low-2".into(),
            kind: "hidden_dependency".into(),
            severity: "low".into(),
            confidence: 0.99,
            title: "更新的低优观察".into(),
            summary: "摘要2".into(),
            action_suggestion: "观察2".into(),
            workstream_ids: vec!["ws-1".into()],
            related_node_ids: vec!["n-a".into()],
            evidence_refs: vec!["node:n-a".into()],
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: None,
            valid_until_ms: None,
            run_id: Some("weave-run-1".into()),
            created_ms: ts + 50,
            updated_ms: ts + 50,
            resolved_ms: None,
        };
        assert!(kb.upsert_weave_insight(&ins_low, true).unwrap());
        assert!(kb.upsert_weave_insight(&ins_low_newer, true).unwrap());
        assert!(kb.upsert_weave_insight(&ins_high, true).unwrap());
        // With SQL `LIMIT 1` (no workstream filter), older `high` insight MUST still rank ahead
        // of newer `low` insights instead of being truncated before Rust sorting!
        let top1 = kb.list_weave_insights(Some("active"), None, None, 1).unwrap();
        assert_eq!(top1.len(), 1);
        assert_eq!(top1[0].id, "ins-high");

        let listed = kb
            .list_weave_insights(Some("active"), None, Some("ws-1"), 10)
            .unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].id, "ins-high");

        let resolved = kb
            .resolve_weave_insight("ins-high", "dismissed", Some("已知晓"))
            .unwrap()
            .unwrap();
        assert_eq!(resolved.status, "dismissed");
        assert_eq!(resolved.resolution_note.as_deref(), Some("已知晓"));
        assert!(resolved.resolved_ms.is_some());

        // Re-emitting the exact same fingerprint as active MUST NOT resurrect it!
        assert!(!kb.upsert_weave_insight(&ins_high, true).unwrap());
        let after = kb.get_weave_insight("ins-high").unwrap().unwrap();
        assert_eq!(after.status, "dismissed");
    }
}
