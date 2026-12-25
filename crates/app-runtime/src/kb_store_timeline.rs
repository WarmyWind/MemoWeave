//! Knowledge Base timeline entries, archives, reports metadata, and native timeline projection.
use super::*;
use crate::timeline::{NativeTimelineSource, TimelineAuthority, TimelineError, WorkTimelineItem};
use chrono::NaiveDate;
use memoweave_desktop::KbArchiveTarget;

impl KbStore {
    pub fn upsert_timeline_entry(&self, entry: &StoredTimelineEntry) -> Result<(), UiError> {
        self.upsert_timeline_entry_inner(entry, false)
    }

    /// Background timeline upsert yielding cleanly to interactive chat/UI writes.
    pub fn upsert_timeline_entry_background(
        &self,
        entry: &StoredTimelineEntry,
    ) -> Result<(), UiError> {
        self.upsert_timeline_entry_inner(entry, true)
    }

    fn upsert_timeline_entry_inner(
        &self,
        entry: &StoredTimelineEntry,
        background: bool,
    ) -> Result<(), UiError> {
        let tags_json = serde_json::to_string(&entry.tags).unwrap_or_else(|_| "[]".into());
        let person_ids_json =
            serde_json::to_string(&entry.person_ids).unwrap_or_else(|_| "[]".into());
        let all_refs = entry.all_source_refs();
        let source_ref_json = match all_refs.len() {
            0 => None,
            1 => serde_json::to_string(&all_refs[0]).ok(),
            _ => serde_json::to_string(&all_refs).ok(),
        };
        let apply = |tx: &memoweave_storage::TxContext<'_>| -> memoweave_storage::Result<serde_json::Value> {
            tx.execute(
                "INSERT INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
                 ON CONFLICT(id) DO UPDATE SET entry_type=excluded.entry_type,source_type=excluded.source_type,title=excluded.title,body=excluded.body,occurred_date=excluded.occurred_date,occurred_time=excluded.occurred_time,occurred_ms=excluded.occurred_ms,tags_json=excluded.tags_json,project_id=excluded.project_id,person_ids_json=excluded.person_ids_json,todo_status=excluded.todo_status,source_ref_json=excluded.source_ref_json,source_label=excluded.source_label,updated_ms=excluded.updated_ms,deleted=excluded.deleted",
                rusqlite::params![
                    entry.id.to_string(),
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
                    entry.created_ms,
                    entry.updated_ms,
                    i32::from(entry.deleted),
                ],
            )?;
            Ok(serde_json::json!({"id": entry.id}))
        };
        if background {
            self.commit_background("upsert_timeline", entry, apply)?;
        } else {
            self.commit("upsert_timeline", entry, apply)?;
        }
        Ok(())
    }

    pub fn find_timeline_by_dedupe(&self, dedupe_key: &str) -> Result<Option<StoredTimelineEntry>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted FROM kbg_timeline_entries WHERE dedupe_key=?1",
                    [dedupe_key],
                    Self::map_timeline_row,
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    pub fn get_timeline_entry(&self, id: EntityId) -> Result<Option<StoredTimelineEntry>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted FROM kbg_timeline_entries WHERE id=?1",
                    [id.to_string()],
                    Self::map_timeline_row,
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows.into_iter().next())
    }

    pub fn list_timeline_entries(&self, include_deleted: bool) -> Result<Vec<StoredTimelineEntry>, UiError> {
        let sql = if include_deleted {
            "SELECT id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted FROM kbg_timeline_entries ORDER BY occurred_ms DESC"
        } else {
            "SELECT id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted FROM kbg_timeline_entries WHERE deleted=0 ORDER BY occurred_ms DESC"
        };
        self.reader
            .query(|db| db.query_map(sql, [], Self::map_timeline_row))
            .map_err(|_| kb_err())
    }

    /// Indexed time-range query for active non-tombstone timeline entries in `[start_ms, end_ms)`.
    pub fn list_timeline_entries_in_range(
        &self,
        start_ms: i64,
        end_ms: i64,
        source_type: Option<&str>,
    ) -> Result<Vec<StoredTimelineEntry>, UiError> {
        self.reader
            .query(|db| match source_type {
                Some(st) => db.query_map(
                    "SELECT id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted
                     FROM kbg_timeline_entries
                     WHERE deleted=0 AND source_type=?1 AND occurred_ms>=?2 AND occurred_ms<?3 AND entry_type!='tombstone'
                     ORDER BY occurred_ms DESC",
                    rusqlite::params![st, start_ms, end_ms],
                    Self::map_timeline_row,
                ),
                None => db.query_map(
                    "SELECT id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted
                     FROM kbg_timeline_entries
                     WHERE deleted=0 AND occurred_ms>=?1 AND occurred_ms<?2 AND entry_type!='tombstone'
                     ORDER BY occurred_ms DESC",
                    rusqlite::params![start_ms, end_ms],
                    Self::map_timeline_row,
                ),
            })
            .map_err(|_| kb_err())
    }

    /// Indexed range query for active non-tombstone timeline entries at or before `cutoff_ms`
    /// using `kbg_timeline_active_occurred_idx`, avoiding full-table scans during auto-archiving.
    pub fn list_timeline_entries_before(
        &self,
        cutoff_ms: i64,
    ) -> Result<Vec<StoredTimelineEntry>, UiError> {
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted
                     FROM kbg_timeline_entries
                     WHERE deleted=0 AND occurred_ms<=?1 AND entry_type!='tombstone'
                     ORDER BY occurred_ms DESC",
                    rusqlite::params![cutoff_ms],
                    Self::map_timeline_row,
                )
            })
            .map_err(|_| kb_err())
    }

    /// Loads audio bookmarks created within `[start_ms, end_ms]` (ascending) so post-meeting
    /// recaps can weave user-marked decisions, action items, and highlights directly into summaries.
    pub(crate) fn list_audio_bookmarks_in_range(
        &self,
        start_ms: i64,
        end_ms: i64,
    ) -> Result<Vec<memoweave_desktop::VoiceBookmarkItem>, UiError> {
        if !self.is_readable() || end_ms < start_ms {
            return Ok(Vec::new());
        }
        self.reader
            .query(|db| {
                db.query_map(
                    "SELECT id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at
                     FROM kbg_audio_bookmarks
                     WHERE created_at>=?1 AND created_at<=?2
                     ORDER BY created_at ASC
                     LIMIT 64",
                    rusqlite::params![start_ms, end_ms],
                    |r| {
                        Ok(memoweave_desktop::VoiceBookmarkItem {
                            id: r.get(0)?,
                            source_id: r.get(1)?,
                            timeline_entry_id: r.get(2)?,
                            offset_ms: r.get::<_, i64>(3)?.max(0) as u64,
                            label: r.get(4)?,
                            category: r.get(5)?,
                            note: r.get(6)?,
                            created_at: r.get(7)?,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())
    }

    pub fn list_deleted_timeline_ids(&self) -> Result<BTreeSet<EntityId>, UiError> {
        let raw = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT id FROM kbg_timeline_entries WHERE deleted=1",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| kb_err())?;
        Ok(raw
            .into_iter()
            .filter_map(|s| uuid::Uuid::parse_str(&s).ok())
            .filter_map(|u| EntityId::try_from(u).ok())
            .collect())
    }

    fn map_timeline_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredTimelineEntry> {
        let raw_id: String = r.get(0)?;
        let id = uuid::Uuid::parse_str(&raw_id)
            .ok()
            .and_then(|u| EntityId::try_from(u).ok())
            .unwrap_or_else(EntityId::new);
        let raw_sr: Option<String> = r.get(12)?;
        let (source_ref, extra_source_refs) = match raw_sr
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            Some(serde_json::Value::Array(arr)) => {
                let mut parsed: Vec<SourceRef> = arr
                    .into_iter()
                    .filter_map(|v| serde_json::from_value(v).ok())
                    .take(64)
                    .collect();
                if parsed.is_empty() {
                    (None, Vec::new())
                } else {
                    let primary = parsed.remove(0);
                    (Some(primary), parsed)
                }
            }
            Some(val) => (serde_json::from_value(val).ok(), Vec::new()),
            None => (None, Vec::new()),
        };
        Ok(StoredTimelineEntry {
            id,
            entry_type: r.get(1)?,
            source_type: r.get(2)?,
            title: r.get(3)?,
            body: r.get(4)?,
            occurred_date: r.get(5)?,
            occurred_time: r.get(6)?,
            occurred_ms: r.get(7)?,
            tags: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
            project_id: r.get(9)?,
            person_ids: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
            todo_status: r.get(11)?,
            source_ref,
            extra_source_refs,
            source_label: r.get(13)?,
            dedupe_key: r.get(14)?,
            created_ms: r.get(15)?,
            updated_ms: r.get(16)?,
            deleted: r.get::<_, i32>(17)? != 0,
        })
    }

    pub fn soft_delete_timeline_entry(&self, id: EntityId) -> Result<String, UiError> {
        let ts = now_ms();
        let token = format!("undo-tl-{}", RunId::new());
        let id_str = id.to_string();
        let exists = self.get_timeline_entry(id)?.is_some();
        let payload = serde_json::json!({"entry_id": id_str, "exists": exists}).to_string();
        self.commit("delete_timeline", &id_str, |tx| {
            if exists {
                tx.execute(
                    "UPDATE kbg_timeline_entries SET deleted=1, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![id_str, ts],
                )?;
            } else {
                // Soft-hide native event ID by inserting a deleted tombstone row.
                tx.execute(
                    "INSERT OR REPLACE INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                     VALUES(?1,'tombstone','system','','','1970-01-01','00:00',0,'[]',NULL,'[]',NULL,NULL,NULL,NULL,?2,?2,1)",
                    rusqlite::params![id_str, ts],
                )?;
            }
            tx.execute(
                "INSERT INTO kbg_undo_tokens(token,target_kind,target_id,payload_json,created_ms) VALUES(?1,'timeline',?2,?3,?4)",
                rusqlite::params![token, id_str, payload, ts],
            )?;
            Ok(serde_json::json!({"deleted_id": id_str}))
        })?;
        Ok(token)
    }

    pub fn restore_timeline_entry(&self, token: &str) -> Result<EntityId, UiError> {
        let (target_id, payload_str) = self
            .reader
            .query(|db| {
                db.query_row(
                    "SELECT target_id, payload_json FROM kbg_undo_tokens WHERE token=?1 AND target_kind='timeline'",
                    [token],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| error("undo_expired", "撤销令牌无效或已过期。"))?;
        let payload: serde_json::Value = serde_json::from_str(&payload_str).unwrap_or_default();
        let exists = payload.get("exists").and_then(|v| v.as_bool()).unwrap_or(true);
        let ts = now_ms();
        self.commit("restore_timeline", &token, |tx| {
            if exists {
                tx.execute(
                    "UPDATE kbg_timeline_entries SET deleted=0, updated_ms=?2 WHERE id=?1",
                    rusqlite::params![target_id, ts],
                )?;
            } else {
                tx.execute("DELETE FROM kbg_timeline_entries WHERE id=?1 AND entry_type='tombstone'", [&target_id])?;
            }
            tx.execute("DELETE FROM kbg_undo_tokens WHERE token=?1", [token])?;
            Ok(serde_json::json!({"restored_id": target_id}))
        })?;
        let uuid = uuid::Uuid::parse_str(&target_id).map_err(|_| kb_err())?;
        EntityId::try_from(uuid).map_err(|_| kb_err())
    }

    pub fn set_archive(
        &self,
        targets: &[KbArchiveTarget],
        archived: bool,
        bucket: Option<&str>,
        reason: Option<&str>,
    ) -> Result<u32, UiError> {
        if targets.is_empty() {
            return Ok(0);
        }
        let ts = now_ms();
        let at_iso = archived.then(|| chrono::Utc::now().to_rfc3339());
        let count = targets.len() as u32;
        self.commit("set_archive", &(targets, archived, bucket, reason), |tx| {
            for t in targets {
                tx.execute(
                    "INSERT INTO kbg_archives(target_kind,target_id,archived,archived_at,archive_bucket,archive_reason,updated_ms)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)
                     ON CONFLICT(target_kind,target_id) DO UPDATE SET archived=excluded.archived,archived_at=excluded.archived_at,archive_bucket=excluded.archive_bucket,archive_reason=excluded.archive_reason,updated_ms=excluded.updated_ms",
                    rusqlite::params![
                        t.target_kind,
                        t.target_id,
                        i32::from(archived),
                        at_iso,
                        bucket.map(str::trim).filter(|s| !s.is_empty()),
                        reason.map(str::trim).filter(|s| !s.is_empty()),
                        ts,
                    ],
                )?;
                if t.target_kind == "node" {
                    sync_node_index_tx(tx, &t.target_id, ts)?;
                }
            }
            Ok(serde_json::json!({"affected": count}))
        })?;
        Ok(count)
    }

    pub fn list_archives(&self) -> Result<BTreeMap<(String, String), StoredArchive>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT target_kind,target_id,archived,archived_at,archive_bucket,archive_reason FROM kbg_archives",
                    [],
                    |r| {
                        Ok(StoredArchive {
                            target_kind: r.get(0)?,
                            target_id: r.get(1)?,
                            archived: r.get::<_, i32>(2)? != 0,
                            archived_at: r.get(3)?,
                            archive_bucket: r.get(4)?,
                            archive_reason: r.get(5)?,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows
            .into_iter()
            .map(|a| ((a.target_kind.clone(), a.target_id.clone()), a))
            .collect())
    }

    pub fn set_report_meta(
        &self,
        report_id: EntityId,
        archived: Option<bool>,
        deleted: Option<bool>,
    ) -> Result<StoredReportMeta, UiError> {
        let id = report_id.to_string();
        let mut current = self.list_reports_meta()?.remove(&id).unwrap_or(StoredReportMeta {
            report_id: id.clone(),
            archived: false,
            archived_at: None,
            deleted: false,
        });
        if let Some(a) = archived {
            current.archived = a;
            current.archived_at = a.then(|| chrono::Utc::now().to_rfc3339());
        }
        if let Some(d) = deleted {
            current.deleted = d;
        }
        let ts = now_ms();
        self.commit("report_meta", &current, |tx| {
            tx.execute(
                "INSERT INTO kbg_reports_meta(report_id,archived,archived_at,deleted,updated_ms)
                 VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(report_id) DO UPDATE SET archived=excluded.archived,archived_at=excluded.archived_at,deleted=excluded.deleted,updated_ms=excluded.updated_ms",
                rusqlite::params![
                    current.report_id,
                    i32::from(current.archived),
                    current.archived_at,
                    i32::from(current.deleted),
                    ts,
                ],
            )?;
            Ok(serde_json::json!({"report_id": current.report_id}))
        })?;
        Ok(current)
    }

    pub fn list_reports_meta(&self) -> Result<BTreeMap<String, StoredReportMeta>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT report_id,archived,archived_at,deleted FROM kbg_reports_meta",
                    [],
                    |r| {
                        Ok(StoredReportMeta {
                            report_id: r.get(0)?,
                            archived: r.get::<_, i32>(1)? != 0,
                            archived_at: r.get(2)?,
                            deleted: r.get::<_, i32>(3)? != 0,
                        })
                    },
                )
            })
            .map_err(|_| kb_err())?;
        Ok(rows
            .into_iter()
            .map(|m| (m.report_id.clone(), m))
            .collect())
    }

    /// Upsert a synced mobile memo or turn into Timeline so it appears immediately on Desktop Timeline & Ctrl+K.
    pub fn upsert_mobile_memo(
        &self,
        dedupe_key: &str,
        title: &str,
        body: &str,
        reference_date: Option<&str>,
        timestamp_ms: i64,
    ) -> Result<EntityId, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error("memory_disabled", "工作记忆未开启。"));
        }
        let existing = self.find_timeline_by_dedupe(dedupe_key)?;
        let local_dt = chrono::DateTime::from_timestamp_millis(timestamp_ms)
            .unwrap_or_else(chrono::Utc::now)
            .with_timezone(&chrono_tz::Asia::Shanghai);
        let occurred_date = reference_date
            .map(str::trim)
            .filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
            .map(str::to_owned)
            .unwrap_or_else(|| local_dt.format("%Y-%m-%d").to_string());
        let occurred_time = local_dt.format("%H:%M").to_string();
        let occurred_ms = parse_occurred_ms(&occurred_date, &occurred_time).unwrap_or(timestamp_ms);
        let ts = now_ms();
        let id = existing.as_ref().map(|e| e.id).unwrap_or_else(EntityId::new);
        let entry = StoredTimelineEntry {
            id,
            entry_type: "mobile_memo".into(),
            source_type: "mobile".into(),
            title: title.chars().take(120).collect(),
            body: body.chars().take(8000).collect(),
            occurred_date,
            occurred_time,
            occurred_ms,
            tags: vec!["手机同步".into()],
            project_id: existing.as_ref().and_then(|e| e.project_id.clone()),
            person_ids: existing.as_ref().map(|e| e.person_ids.clone()).unwrap_or_default(),
            todo_status: None,
            source_ref: None,
            extra_source_refs: Vec::new(),
            source_label: Some("手机同步备忘".into()),
            dedupe_key: Some(dedupe_key.to_owned()),
            created_ms: existing.as_ref().map(|e| e.created_ms).unwrap_or(ts),
            updated_ms: ts,
            deleted: existing.as_ref().is_some_and(|e| e.deleted),
        };
        self.upsert_timeline_entry(&entry)?;
        Ok(id)
    }

    pub fn timeline_projection(entry: &StoredTimelineEntry) -> Option<WorkTimelineItem> {
        let utc = chrono::DateTime::from_timestamp_millis(entry.occurred_ms)?;
        let at = TimeMark {
            utc,
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let stage = match entry.entry_type.as_str() {
            "mobile_memo" => "mobile_memo",
            "decision" => "decision",
            "milestone" => "milestone",
            "meeting" | "meeting_summary" => "meeting",
            "todo" => "todo",
            "curated_digest" => "curated_digest",
            "import_doc" => "import_doc",
            "work_event" => "work_event",
            _ => "manual_note",
        };
        // Keep timeline extent strictly concise (title only) so EventReader H1 never concatenates body prose!
        let extent = entry.title.clone();
        let action = RunId::try_from(entry.id.as_uuid()).unwrap_or_else(|_| RunId::new());
        Some(WorkTimelineItem {
            id: entry.id,
            occurred: OccurrenceTime::Known { at: at.clone() },
            stage: stage.into(),
            extent,
            known_at: at,
            logical_action: action,
        })
    }
}

pub(crate) struct CompositeNativeTimelineSource {
    imports: Arc<dyn NativeTimelineSource>,
    kb: Arc<KbStore>,
}

impl CompositeNativeTimelineSource {
    pub fn new(imports: Arc<dyn NativeTimelineSource>, kb: Arc<KbStore>) -> Arc<Self> {
        Arc::new(Self { imports, kb })
    }
}

impl NativeTimelineSource for CompositeNativeTimelineSource {
    fn range(
        &self,
        range: &TimeRange,
        state: &TimelineAuthority,
    ) -> Result<Vec<WorkTimelineItem>, TimelineError> {
        let mut items = self.imports.range(range, state)?;
        let archives = self.kb.list_archives().unwrap_or_default();
        let hidden_ids = self.kb.list_deleted_timeline_ids().unwrap_or_default();
        items.retain(|it| {
            !hidden_ids.contains(&it.id)
                && !archives
                    .get(&("timeline".into(), it.id.to_string()))
                    .is_some_and(|a| a.archived)
        });
        let start_ms = range.start.utc.timestamp_millis();
        let end_ms = range.end.utc.timestamp_millis();
        let in_range = self
            .kb
            .list_timeline_entries_in_range(start_ms, end_ms, None)
            .unwrap_or_default();
        for entry in in_range {
            if archives
                .get(&("timeline".into(), entry.id.to_string()))
                .is_some_and(|a| a.archived)
            {
                continue;
            }
            if let Some(proj) = KbStore::timeline_projection(&entry) {
                items.push(proj);
            }
        }
        Ok(items)
    }

    fn item(
        &self,
        id: EntityId,
        state: &TimelineAuthority,
    ) -> Result<Option<WorkTimelineItem>, TimelineError> {
        if let Ok(Some(entry)) = self.kb.get_timeline_entry(id) {
            if entry.deleted || entry.entry_type == "tombstone" {
                return Ok(None);
            }
            return Ok(KbStore::timeline_projection(&entry));
        }
        self.imports.item(id, state)
    }
}
