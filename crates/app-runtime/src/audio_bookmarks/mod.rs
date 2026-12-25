//! Voice Highlight Bookmarks & Inline Audio Project Re-Assignment.
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{KbStore, StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms},
};
use chrono::{Duration, NaiveTime, TimeZone};
use memoweave_desktop::{
    DesktopView, KbArchiveMode, KbGraphQuery, UiError, VoiceBookmarkItem, error,
};
use memoweave_domain::{EntityId, RunId};
use memoweave_policy::Stage;
use memoweave_storage::rusqlite;
use sha2::{Digest, Sha256};

fn bookmark_err() -> UiError {
    error("audio_bookmark_storage_error", "语音重点标记读写失败，请稍后重试。")
}

fn short_hash(s: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(s.as_bytes()));
    hex.chars().take(16).collect()
}

const MOBILE_BOOKMARK_SPAN_BEFORE_MS: i64 = 15_000;
const MOBILE_BOOKMARK_SPAN_AFTER_MS: i64 = 20_000;
const MOBILE_BOOKMARK_MAX_START_DELTA_MS: u64 = 60_000;
const MOBILE_BOOKMARK_SINGLE_SEGMENT_SPAN_MS: i64 = 25_000;
const MOBILE_BOOKMARK_FALLBACK_SPAN_MS: i64 = 45_000;
const MOBILE_PENDING_ATTACH_BEFORE_MS: i64 = 30_000;
const MOBILE_PENDING_ATTACH_AFTER_MS: i64 = 60_000;
const MOBILE_PENDING_ATTACH_START_WINDOW_MS: i64 = 30_000;
const MOBILE_PENDING_SEARCH_WINDOW_MS: i64 = 12 * 3_600_000;
const MOBILE_PENDING_ORPHAN_TTL_MS: i64 = 7 * 24 * 3_600_000;
const MOBILE_PENDING_SOURCE_PREFIX: &str = "mobile-bm-pending:";
const LIVE_CAPTURE_RECENT_FALLBACK_WINDOW_MS: i64 = 180_000;

mod correlation;
mod mobile_sync;
#[allow(unused_imports)]
pub(crate) use correlation::correlate_bookmark_to_segment_line;
pub(crate) use mobile_sync::attach_pending_mobile_bookmarks;
#[allow(unused_imports)]
use correlation::*;
#[allow(unused_imports)]
use mobile_sync::*;

fn normalize_category(raw: Option<&str>) -> Result<String, UiError> {
    let cat = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "highlight".into());
    let mapped = match cat.as_str() {
        "highlight" => "highlight",
        "decision" => "decision",
        "action" | "todo" => "action",
        "question" => "question",
        _ => {
            return Err(error(
                "invalid_bookmark_category",
                "标记分类仅支持 highlight、decision、action 或 question。",
            ));
        }
    };
    Ok(mapped.to_owned())
}

fn get_bookmark_by_id(kb: &KbStore, id: &str) -> Result<Option<VoiceBookmarkItem>, UiError> {
    if !kb.is_readable() {
        return Ok(None);
    }
    kb.storage_reader()
        .query(|db| {
            let mut rows = db.query_map(
                "SELECT id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at
                 FROM kbg_audio_bookmarks
                 WHERE id=?1
                 LIMIT 1",
                [id],
                |r| {
                    Ok(VoiceBookmarkItem {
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
            )?;
            Ok(rows.pop())
        })
        .map_err(|_| bookmark_err())
}

fn default_label_for_category(cat: &str) -> &'static str {
    match cat {
        "decision" => "关键决策",
        "action" => "行动待办",
        "question" => "待确认问题",
        _ => "重点标记",
    }
}

fn list_bookmarks_from_kb(
    kb: &KbStore,
    source_id: Option<&str>,
    timeline_entry_id: Option<&str>,
) -> Result<Vec<VoiceBookmarkItem>, UiError> {
    if !kb.is_readable() {
        return Ok(Vec::new());
    }
    let src_filter = source_id.map(str::trim).filter(|s| !s.is_empty());
    let tl_filter = timeline_entry_id.map(str::trim).filter(|s| !s.is_empty());
    kb.storage_reader()
        .query(|db| {
            let map_row = |r: &rusqlite::Row<'_>| {
                Ok(VoiceBookmarkItem {
                    id: r.get(0)?,
                    source_id: r.get(1)?,
                    timeline_entry_id: r.get(2)?,
                    offset_ms: r.get::<_, i64>(3)?.max(0) as u64,
                    label: r.get(4)?,
                    category: r.get(5)?,
                    note: r.get(6)?,
                    created_at: r.get(7)?,
                })
            };
            match (src_filter, tl_filter) {
                (Some(s), Some(t)) => db.query_map(
                    "SELECT id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at
                     FROM kbg_audio_bookmarks
                     WHERE source_id=?1 AND timeline_entry_id=?2
                     ORDER BY offset_ms ASC, created_at DESC
                     LIMIT 200",
                    rusqlite::params![s, t],
                    map_row,
                ),
                (Some(s), None) => db.query_map(
                    "SELECT id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at
                     FROM kbg_audio_bookmarks
                     WHERE source_id=?1
                     ORDER BY offset_ms ASC, created_at DESC
                     LIMIT 200",
                    rusqlite::params![s],
                    map_row,
                ),
                (None, Some(t)) => db.query_map(
                    "SELECT id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at
                     FROM kbg_audio_bookmarks
                     WHERE timeline_entry_id=?1
                     ORDER BY offset_ms ASC, created_at DESC
                     LIMIT 200",
                    rusqlite::params![t],
                    map_row,
                ),
                (None, None) => db.query_map(
                    "SELECT id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at
                     FROM kbg_audio_bookmarks
                     ORDER BY created_at DESC, offset_ms ASC
                     LIMIT 200",
                    [],
                    map_row,
                ),
            }
        })
        .map_err(|_| bookmark_err())
}

impl DesktopRoot {
    pub(crate) fn add_voice_bookmark_impl(
        &self,
        source_id: Option<&str>,
        timeline_entry_id: Option<&str>,
        offset_ms: Option<u64>,
        label: Option<&str>,
        category: Option<&str>,
        note: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再添加语音重点标记。",
            ));
        }
        let cat = normalize_category(category)?;
        let clean_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>())
            .unwrap_or_else(|| default_label_for_category(&cat).to_owned());
        let clean_note = note
            .map(str::trim)
            .map(|s| s.chars().take(1000).collect::<String>())
            .unwrap_or_default();

        let mut resolved_source_id = source_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut resolved_timeline_id = timeline_entry_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut resolved_offset_ms = offset_ms;

        let kb = self.kb_store_ref();

        // If neither source_id nor timeline_entry_id was explicitly supplied,
        // auto-attach to the currently active audio capture session or most recent audio timeline entry.
        let mut live_capture_active = false;
        if resolved_source_id.is_none() && resolved_timeline_id.is_none() {
            if let Some((active_res, elapsed_ms)) = self.audio_active_bookmark_context() {
                live_capture_active = true;
                resolved_source_id = Some(active_res);
                if resolved_offset_ms.is_none() {
                    resolved_offset_ms = Some(elapsed_ms);
                }
                if let Some(active_eid) = self.perception_coalescer_active_audio_entry_id() {
                    resolved_timeline_id = Some(active_eid.to_string());
                }
            }
            let now = now_ms();
            if resolved_timeline_id.is_none()
                && let Ok(entries) = kb.list_timeline_entries(false)
                && let Some(recent_audio) = entries.into_iter().find(|e| {
                    !e.deleted
                        && (e.entry_type == "voice"
                            || matches!(e.source_type.as_str(), "audio" | "mobile"))
                        && (!live_capture_active
                            || now.saturating_sub(e.occurred_ms.max(e.updated_ms))
                                <= LIVE_CAPTURE_RECENT_FALLBACK_WINDOW_MS)
                })
            {
                resolved_timeline_id = Some(recent_audio.id.to_string());
                if resolved_source_id.is_none() {
                    resolved_source_id = recent_audio
                        .source_ref
                        .as_ref()
                        .map(|sr| sr.idempotency_key());
                }
            }
        } else if resolved_source_id.is_none()
            && let Some(ref tid_str) = resolved_timeline_id
            && let Ok(uuid) = uuid::Uuid::parse_str(tid_str)
            && let Ok(eid) = EntityId::try_from(uuid)
            && let Ok(Some(entry)) = kb.get_timeline_entry(eid)
        {
            resolved_source_id = entry.source_ref.as_ref().map(|sr| sr.idempotency_key());
        }

        let ts = now_ms();
        let bookmark = VoiceBookmarkItem {
            id: format!("vbm-{}", RunId::new()),
            source_id: resolved_source_id,
            timeline_entry_id: resolved_timeline_id,
            offset_ms: resolved_offset_ms.unwrap_or(0),
            label: clean_label,
            category: cat,
            note: clean_note,
            created_at: ts,
        };

        kb.commit_kbg("voice_bookmark_add", &bookmark, |tx| {
            tx.execute(
                "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                rusqlite::params![
                    bookmark.id,
                    bookmark.source_id,
                    bookmark.timeline_entry_id,
                    bookmark.offset_ms as i64,
                    bookmark.label,
                    bookmark.category,
                    bookmark.note,
                    bookmark.created_at,
                ],
            )?;
            Ok(serde_json::json!({"id": bookmark.id}))
        })?;

        Ok(DesktopView::VoiceBookmark { bookmark })
    }

    pub(crate) fn list_voice_bookmarks_impl(
        &self,
        source_id: Option<&str>,
        timeline_entry_id: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        let bookmarks =
            list_bookmarks_from_kb(self.kb_store_ref(), source_id, timeline_entry_id)?;
        Ok(DesktopView::VoiceBookmarks { bookmarks })
    }

    pub(crate) fn delete_voice_bookmark_impl(&self, raw_id: &str) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再删除语音标记。",
            ));
        }
        let id = raw_id.trim();
        if id.is_empty() {
            return Err(error("invalid_request", "请指定要删除的语音标记 ID。"));
        }
        let kb = self.kb_store_ref();
        kb.commit_kbg("voice_bookmark_delete", &id, |tx| {
            tx.execute("DELETE FROM kbg_audio_bookmarks WHERE id=?1", [id])?;
            Ok(serde_json::json!({"deleted_id": id}))
        })?;
        let bookmarks = list_bookmarks_from_kb(kb, None, None)?;
        Ok(DesktopView::VoiceBookmarks { bookmarks })
    }

    /// Re-assigns an audio timeline recording to an existing project, a newly created project,
    /// or clears its project attribution to `独立存档` when both `project_id` and `new_project_title` are omitted.
    pub(crate) fn reassign_audio_project_impl(
        &self,
        raw_timeline_entry_id: &str,
        project_id: Option<&str>,
        new_project_title: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再修改语音归属项目。",
            ));
        }
        let tid_trim = raw_timeline_entry_id.trim();
        let uuid = uuid::Uuid::parse_str(tid_trim)
            .map_err(|_| error("invalid_request", "timeline_entry_id 不是有效的 UUID。"))?;
        let entry_id = EntityId::try_from(uuid)
            .map_err(|_| error("invalid_request", "timeline_entry_id 无效。"))?;

        let kb = self.kb_store_ref();
        let mut entry = kb
            .get_timeline_entry(entry_id)?
            .filter(|e| !e.deleted && e.entry_type != "tombstone")
            .ok_or_else(|| error("timeline_entry_not_found", "未找到对应的语音时间线记录。"))?;

        let ts = now_ms();
        let from_timeline = format!("timeline:{entry_id}");
        let from_source = entry
            .source_ref
            .as_ref()
            .map(|sr| format!("source:{}", sr.idempotency_key()));
        let source_key_opt = entry.source_ref.as_ref().map(|sr| sr.idempotency_key());

        // Clear any existing `belongs_to` edges from this recording to previous projects
        // using indexed incident-edge lookup and a single batched delete transaction.
        let mut lookup_ids = vec![from_timeline.clone()];
        if let Some(ref fs) = from_source {
            lookup_ids.push(fs.clone());
        }
        let stale_edge_ids: Vec<String> = kb
            .list_edges_for_nodes(&lookup_ids)
            .unwrap_or_default()
            .into_iter()
            .filter(|edge| {
                edge.relation == "belongs_to"
                    && (edge.from_id == from_timeline
                        || from_source.as_deref() == Some(edge.from_id.as_str()))
            })
            .map(|edge| edge.id)
            .collect();
        let mut affected_edges = kb
            .mark_edges_deleted_batch(&stale_edge_ids)
            .unwrap_or(0);

        let clean_new_title = new_project_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>());
        let clean_proj_id = project_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let (final_pid, final_ptitle, attr_status, affected_nodes, message): (
            Option<String>,
            Option<String>,
            &str,
            u32,
            String,
        ) = if let Some(title) = clean_new_title {
            let new_pid = format!("kb-project:{}", RunId::new());
            kb.upsert_node(&StoredKbNode {
                id: new_pid.clone(),
                kind: "project".into(),
                title: title.clone(),
                summary: format!("由语音记录重新归档新建的项目：{}", entry.title),
                tags: vec!["推进项目".into(), "语音新建".into()],
                aliases: Vec::new(),
                project_id: None,
                role: None,
                identity: None,
                verified: true,
                origin: "manual".into(),
                evidence_ids: vec![entry_id.to_string()],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            })?;
            let edge_id = format!(
                "kb-edge:audio-project:{}:{}",
                short_hash(&from_timeline),
                short_hash(&new_pid)
            );
            kb.upsert_edge(&StoredKbEdge {
                id: edge_id,
                from_id: from_timeline.clone(),
                to_id: new_pid.clone(),
                relation: "belongs_to".into(),
                relation_label: "归属项目".into(),
                note: Some("语音归属调整".into()),
                origin: "manual".into(),
                evidence_ids: vec![entry_id.to_string()],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            })?;
            affected_edges += 1;
            entry.project_id = Some(new_pid.clone());
            entry.tags.retain(|t| t != "独立存档");
            entry.updated_ms = ts;
            kb.upsert_timeline_entry(&entry)?;
            (
                Some(new_pid),
                Some(title.clone()),
                "user_confirmed",
                2,
                format!("已新建项目「{title}」并将该语音记录归入其中。"),
            )
        } else if let Some(raw_pid) = clean_proj_id {
            let merges = kb.list_merges()?;
            let resolved_pid = KbStore::resolve_merge_target(&merges, &raw_pid);
            let resolved_title = kb
                .get_node(&resolved_pid)?
                .filter(|n| !n.deleted)
                .map(|n| n.title)
                .or_else(|| {
                    self.kb_list_graph_impl(&KbGraphQuery {
                        archive_mode: KbArchiveMode::All,
                        include_unverified: Some(true),
                        ..Default::default()
                    })
                    .ok()
                    .and_then(|snap| {
                        snap.nodes
                            .into_iter()
                            .find(|n| n.id == resolved_pid)
                            .map(|n| n.label)
                    })
                })
                .ok_or_else(|| error("project_not_found", "未找到目标项目节点。"))?;

            let edge_id = format!(
                "kb-edge:audio-project:{}:{}",
                short_hash(&from_timeline),
                short_hash(&resolved_pid)
            );
            kb.upsert_edge(&StoredKbEdge {
                id: edge_id,
                from_id: from_timeline.clone(),
                to_id: resolved_pid.clone(),
                relation: "belongs_to".into(),
                relation_label: "归属项目".into(),
                note: Some("语音归属调整".into()),
                origin: "manual".into(),
                evidence_ids: vec![entry_id.to_string()],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            })?;
            affected_edges += 1;
            if let Ok(Some(mut proj_node)) = kb.get_node(&resolved_pid)
                && !proj_node.deleted
            {
                let ev = entry_id.to_string();
                if !proj_node.evidence_ids.contains(&ev) {
                    proj_node.evidence_ids.push(ev);
                    proj_node.updated_ms = ts;
                    let _ = kb.upsert_node(&proj_node);
                }
            }
            entry.project_id = Some(resolved_pid.clone());
            entry.tags.retain(|t| t != "独立存档");
            entry.updated_ms = ts;
            kb.upsert_timeline_entry(&entry)?;
            (
                Some(resolved_pid),
                Some(resolved_title.clone()),
                "user_confirmed",
                1,
                format!("已将该语音记录重新归属至项目「{resolved_title}」。"),
            )
        } else {
            // Clear project attribution -> mark as 独立存档
            entry.project_id = None;
            if !entry.tags.iter().any(|t| t == "独立存档") {
                entry.tags.push("独立存档".into());
            }
            entry.updated_ms = ts;
            kb.upsert_timeline_entry(&entry)?;
            (
                None,
                None,
                "standalone_archived",
                1,
                "已取消项目归属，将该语音记录设为「独立存档」。".into(),
            )
        };

        // Update matching `kbg_audio_attributions` rows cleanly.
        let tid_str = entry_id.to_string();
        let _ = kb.commit_kbg(
            "audio_attr_reassign",
            &(&tid_str, &final_pid, attr_status),
            |tx| {
                tx.execute(
                    "UPDATE kbg_audio_attributions
                     SET status=?2, matched_project_id=?3, matched_project_title=?4, updated_at=?5
                     WHERE timeline_entry_id=?1",
                    rusqlite::params![tid_str, attr_status, final_pid, final_ptitle, ts],
                )?;
                if let Some(ref skey) = source_key_opt {
                    tx.execute(
                        "UPDATE kbg_audio_attributions
                         SET status=?2, matched_project_id=?3, matched_project_title=?4, updated_at=?5
                         WHERE source_id=?1",
                        rusqlite::params![skey, attr_status, final_pid, final_ptitle, ts],
                    )?;
                }
                Ok(serde_json::json!({"timeline_entry_id": tid_str, "status": attr_status}))
            },
        );

        Ok(DesktopView::KbBatchMutation {
            affected_nodes,
            affected_edges,
            message,
            project_id: final_pid,
            project_title: final_ptitle,
        })
    }
}

#[cfg(test)]
mod tests;
