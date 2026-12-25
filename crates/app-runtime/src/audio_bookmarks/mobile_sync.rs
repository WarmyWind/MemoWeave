//! Mobile voice bookmark staging, idempotent ingestion, and deferred attachment on transcription.
use super::*;

pub(super) fn normalize_mobile_category(raw: Option<&str>) -> String {
    let cat = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match cat.as_str() {
        "decision" => "decision",
        "action" | "todo" => "action",
        "question" => "question",
        _ => "highlight",
    }
    .to_owned()
}

pub(super) fn mobile_bookmark_id(
    client_bookmark_id: Option<&str>,
    created_at_ms: i64,
    offset_ms: u64,
    category: &str,
    label: &str,
) -> String {
    if let Some(cid) = client_bookmark_id.map(str::trim).filter(|s| !s.is_empty()) {
        if cid.starts_with("mob-bm-") && cid.len() <= 112 {
            let safe: String = cid
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
            if safe.len() > "mob-bm-".len() {
                return safe;
            }
        }
        let safe: String = cid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .take(96)
            .collect();
        if !safe.is_empty() {
            return format!("mob-bm-{safe}");
        }
        return format!("mob-bm-{}", short_hash(cid));
    }
    format!(
        "mob-bm-{}",
        short_hash(&format!("{created_at_ms}:{offset_ms}:{category}:{label}"))
    )
}

/// Scans any unattached `mobile-bm-pending:*` voice bookmarks whose timestamp falls within
/// `[recorded_at_ms - 30_000, recorded_at_ms + 60_000]` (without belonging to a clearly later
/// recording start) OR whose inferred `bm_start_ms = created_at_ms - offset_ms` falls within
/// `[recorded_at_ms - 30_000, recorded_at_ms + 30_000]`, and attaches them to `entry_id` + `source_key`.
pub(crate) fn attach_pending_mobile_bookmarks(
    kb: &KbStore,
    entry_id: EntityId,
    source_key: &str,
    recorded_at_ms: i64,
) -> Result<u32, UiError> {
    if !kb.is_readable() {
        return Ok(0);
    }
    let window_min_ms = recorded_at_ms.saturating_sub(MOBILE_PENDING_SEARCH_WINDOW_MS);
    let window_max_ms = recorded_at_ms.saturating_add(MOBILE_PENDING_SEARCH_WINDOW_MS);
    let expiry_cutoff_ms = now_ms()
        .min(recorded_at_ms)
        .saturating_sub(MOBILE_PENDING_ORPHAN_TTL_MS);

    let pending: Vec<(String, Option<String>, i64, i64)> = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT id, source_id, created_at, offset_ms
                 FROM kbg_audio_bookmarks
                 WHERE timeline_entry_id IS NULL
                   AND source_id LIKE 'mobile-bm-pending:%'
                   AND created_at >= ?1
                   AND created_at <= ?2
                 ORDER BY created_at DESC
                 LIMIT 200",
                rusqlite::params![window_min_ms, window_max_ms],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?.max(0))),
            )
        })
        .map_err(|_| bookmark_err())?;
    let has_expired_orphans = kb
        .storage_reader()
        .query(|db| {
            db.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM kbg_audio_bookmarks
                     WHERE timeline_entry_id IS NULL
                       AND source_id LIKE 'mobile-bm-pending:%'
                       AND created_at < ?1
                 )",
                [expiry_cutoff_ms],
                |r| r.get::<_, i64>(0),
            )
        })
        .unwrap_or(0)
        != 0;
    let entry_start_ms = kb
        .get_timeline_entry(entry_id)
        .ok()
        .flatten()
        .filter(|e| !e.deleted && e.occurred_ms > 0)
        .map(|e| e.occurred_ms)
        .unwrap_or(recorded_at_ms);
    let ts_min_ms = recorded_at_ms.saturating_sub(MOBILE_PENDING_ATTACH_BEFORE_MS);
    let ts_max_ms = recorded_at_ms.saturating_add(MOBILE_PENDING_ATTACH_AFTER_MS);
    let start_min_ms = recorded_at_ms.saturating_sub(MOBILE_PENDING_ATTACH_START_WINDOW_MS);
    let start_max_ms = recorded_at_ms.saturating_add(MOBILE_PENDING_ATTACH_START_WINDOW_MS);
    let entry_start_min_ms = entry_start_ms.saturating_sub(MOBILE_PENDING_ATTACH_START_WINDOW_MS);
    let entry_start_max_ms = entry_start_ms.saturating_add(MOBILE_PENDING_ATTACH_START_WINDOW_MS);
    let matched_ids: Vec<String> = pending
        .into_iter()
        .filter_map(|(id, src_id, created_at, offset_ms)| {
            let (pending_ts, explicit_start_ms) = src_id
                .as_deref()
                .and_then(parse_pending_mobile_source_id)
                .unwrap_or((created_at, None));
            let inferred_start_ms = explicit_start_ms
                .or_else(|| (offset_ms > 0).then(|| pending_ts.saturating_sub(offset_ms)));
            if let Some(exp_start) = explicit_start_ms {
                let matches_segment_start = exp_start >= start_min_ms && exp_start <= start_max_ms;
                let matches_entry_start =
                    exp_start >= entry_start_min_ms && exp_start <= entry_start_max_ms;
                return (matches_segment_start || matches_entry_start).then_some(id);
            }
            let ts_in_window = pending_ts >= ts_min_ms && pending_ts <= ts_max_ms;
            let start_in_window = inferred_start_ms.is_some_and(|bm_start| {
                (bm_start >= start_min_ms && bm_start <= start_max_ms)
                    || (bm_start >= entry_start_min_ms && bm_start <= entry_start_max_ms)
            });
            let starts_clearly_later = inferred_start_ms
                .is_some_and(|bm_start| bm_start > start_max_ms.max(entry_start_max_ms));
            ((ts_in_window && !starts_clearly_later) || start_in_window).then_some(id)
        })
        .collect();
    if matched_ids.is_empty() && !has_expired_orphans {
        return Ok(0);
    }
    let tid_str = entry_id.to_string();
    let clean_source = (!source_key.trim().is_empty()).then(|| source_key.trim().to_owned());
    let count = matched_ids.len() as u32;
    kb.commit_kbg(
        "voice_bookmark_attach_mobile",
        &(&tid_str, &clean_source, &matched_ids, expiry_cutoff_ms),
        |tx| {
            for id in &matched_ids {
                tx.execute(
                    "UPDATE kbg_audio_bookmarks
                     SET timeline_entry_id=?2, source_id=?3
                     WHERE id=?1 AND timeline_entry_id IS NULL",
                    rusqlite::params![id, tid_str, clean_source],
                )?;
            }
            let expired_deleted = if has_expired_orphans {
                tx.execute(
                    "DELETE FROM kbg_audio_bookmarks
                     WHERE timeline_entry_id IS NULL
                       AND source_id LIKE 'mobile-bm-pending:%'
                       AND created_at < ?1",
                    [expiry_cutoff_ms],
                )?
            } else {
                0
            };
            Ok(serde_json::json!({
                "timeline_entry_id": tid_str,
                "attached": count,
                "expired_orphans_deleted": expired_deleted,
            }))
        },
    )?;
    Ok(count)
}

impl DesktopRoot {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_mobile_voice_bookmark_impl(
        &self,
        client_bookmark_id: Option<&str>,
        created_at_ms: i64,
        offset_ms: u64,
        recording_started_ms: Option<i64>,
        category: Option<&str>,
        label: Option<&str>,
        note: Option<&str>,
    ) -> Result<VoiceBookmarkItem, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再同步手机语音重点标记。",
            ));
        }
        let ts = if created_at_ms > 0 {
            created_at_ms
        } else {
            now_ms()
        };
        let bm_start_ms = recording_started_ms
            .filter(|&ms| ms > 0)
            .or_else(|| (offset_ms > 0).then(|| ts.saturating_sub(offset_ms as i64)));
        let cat = normalize_mobile_category(category);
        let clean_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>())
            .unwrap_or_else(|| default_label_for_category(&cat).to_owned());
        let clean_note = note
            .map(str::trim)
            .map(|s| s.chars().take(1000).collect::<String>())
            .unwrap_or_default();
        let id = mobile_bookmark_id(client_bookmark_id, ts, offset_ms, &cat, &clean_label);

        let kb = self.kb_store_ref();
        let existing = get_bookmark_by_id(kb, &id)?;
        let (resolved_timeline_id, resolved_source_id) =
            if let Some((tid, sid)) =
                find_matching_voice_entry_for_mobile_bookmark(kb, ts, offset_ms, bm_start_ms)
            {
                (Some(tid), sid)
            } else if let Some(prev) = existing.filter(|b| b.timeline_entry_id.is_some()) {
                (prev.timeline_entry_id, prev.source_id)
            } else {
                (
                    None,
                    Some(format_pending_mobile_source_id(
                        ts,
                        recording_started_ms.filter(|&ms| ms > 0),
                    )),
                )
            };

        let bookmark = VoiceBookmarkItem {
            id,
            source_id: resolved_source_id,
            timeline_entry_id: resolved_timeline_id,
            offset_ms,
            label: clean_label,
            category: cat,
            note: clean_note,
            created_at: ts,
        };

        kb.commit_kbg("voice_bookmark_mobile_upsert", &bookmark, |tx| {
            tx.execute(
                "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(id) DO UPDATE SET
                   source_id=excluded.source_id,
                   timeline_entry_id=excluded.timeline_entry_id,
                   offset_ms=excluded.offset_ms,
                   label=excluded.label,
                   category=excluded.category,
                   note=excluded.note,
                   created_at=excluded.created_at",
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

        self.notify_topics_changed(&["data"]);
        Ok(bookmark)
    }
}
