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

fn format_pending_mobile_source_id(created_at_ms: i64, recording_started_ms: Option<i64>) -> String {
    match recording_started_ms.filter(|&ms| ms > 0) {
        Some(start_ms) => format!("{MOBILE_PENDING_SOURCE_PREFIX}{created_at_ms}:start={start_ms}"),
        None => format!("{MOBILE_PENDING_SOURCE_PREFIX}{created_at_ms}"),
    }
}

fn parse_pending_mobile_source_id(raw: &str) -> Option<(i64, Option<i64>)> {
    let rest = raw.strip_prefix(MOBILE_PENDING_SOURCE_PREFIX)?;
    if let Some((ts_part, start_part)) = rest.split_once(":start=") {
        let ts = ts_part.parse::<i64>().ok()?;
        let start = start_part.parse::<i64>().ok().filter(|&ms| ms > 0);
        Some((ts, start))
    } else {
        let ts = rest.parse::<i64>().ok()?;
        Some((ts, None))
    }
}

/// Correlates a voice bookmark to the nearest timestamped `[HH:MM:SS]` transcript line
/// inside a coalesced multi-segment voice timeline body (handling midnight rollover cleanly).
#[allow(dead_code)]
pub(crate) fn correlate_bookmark_to_segment_line(
    body: &str,
    entry_start_ms: i64,
    bookmark_created_ms: i64,
    offset_ms: u64,
) -> Option<String> {
    let target_ms = if offset_ms > 0 {
        entry_start_ms.saturating_add(offset_ms as i64)
    } else {
        bookmark_created_ms
    };
    let tz = &chrono::Local;
    let start_local = chrono::DateTime::from_timestamp_millis(entry_start_ms)?.with_timezone(tz);
    let base_date = start_local.date_naive();
    let max_reasonable_ms = entry_start_ms.saturating_add(12 * 3_600_000);
    let mut best: Option<(u64, String)> = None;

    for raw_line in body.lines() {
        let line = raw_line.trim();
        let bytes = line.as_bytes();
        if bytes.len() < 10
            || bytes[0] != b'['
            || bytes[3] != b':'
            || bytes[6] != b':'
            || bytes[9] != b']'
            || !bytes[1].is_ascii_digit()
            || !bytes[2].is_ascii_digit()
            || !bytes[4].is_ascii_digit()
            || !bytes[5].is_ascii_digit()
            || !bytes[7].is_ascii_digit()
            || !bytes[8].is_ascii_digit()
        {
            continue;
        }
        let h: u32 = ((bytes[1] - b'0') * 10 + (bytes[2] - b'0')) as u32;
        let m: u32 = ((bytes[4] - b'0') * 10 + (bytes[5] - b'0')) as u32;
        let s: u32 = ((bytes[7] - b'0') * 10 + (bytes[8] - b'0')) as u32;
        let Some(t) = NaiveTime::from_hms_opt(h, m, s) else {
            continue;
        };
        let line_ms = resolve_hms_in_tz(tz, base_date, t, entry_start_ms, max_reasonable_ms)
            .or_else(|| {
                let sh = &chrono_tz::Asia::Shanghai;
                let sh_date = chrono::DateTime::from_timestamp_millis(entry_start_ms)?
                    .with_timezone(sh)
                    .date_naive();
                resolve_hms_in_tz(sh, sh_date, t, entry_start_ms, max_reasonable_ms)
            });
        let Some(line_ms) = line_ms else {
            continue;
        };
        let text = line[10..].trim();
        if text.is_empty() {
            continue;
        }
        let delta = target_ms.abs_diff(line_ms);
        if best.as_ref().is_none_or(|(best_d, _)| delta < *best_d) {
            best = Some((delta, text.to_owned()));
        }
    }
    best.map(|(_, text)| text)
}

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

fn normalize_mobile_category(raw: Option<&str>) -> String {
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

fn mobile_bookmark_id(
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

fn resolve_hms_in_tz<Tz: TimeZone>(
    tz: &Tz,
    base_date: chrono::NaiveDate,
    t: NaiveTime,
    entry_start_ms: i64,
    max_reasonable_ms: i64,
) -> Option<i64> {
    let mut cand_ms = tz
        .from_local_datetime(&base_date.and_time(t))
        .earliest()
        .map(|dt| dt.to_utc().timestamp_millis())?;
    if cand_ms < entry_start_ms.saturating_sub(60_000)
        && let Some(next_day_ms) = tz
            .from_local_datetime(&(base_date + Duration::days(1)).and_time(t))
            .earliest()
            .map(|dt| dt.to_utc().timestamp_millis())
        && next_day_ms >= entry_start_ms.saturating_sub(2_000)
        && next_day_ms <= max_reasonable_ms
    {
        cand_ms = next_day_ms;
    }
    (cand_ms >= entry_start_ms.saturating_sub(2_000) && cand_ms <= max_reasonable_ms)
        .then_some(cand_ms)
}

fn parse_last_hms_line_ms_in_tz<Tz: TimeZone>(
    body: &str,
    entry_start_ms: i64,
    tz: &Tz,
) -> Option<i64> {
    let start_local = chrono::DateTime::from_timestamp_millis(entry_start_ms)?.with_timezone(tz);
    let base_date = start_local.date_naive();
    let max_reasonable_ms = entry_start_ms.saturating_add(12 * 3_600_000);
    let mut latest: Option<i64> = None;

    for raw_line in body.lines() {
        let line = raw_line.trim_start();
        let bytes = line.as_bytes();
        if bytes.len() < 10
            || bytes[0] != b'['
            || bytes[3] != b':'
            || bytes[6] != b':'
            || bytes[9] != b']'
            || !bytes[1].is_ascii_digit()
            || !bytes[2].is_ascii_digit()
            || !bytes[4].is_ascii_digit()
            || !bytes[5].is_ascii_digit()
            || !bytes[7].is_ascii_digit()
            || !bytes[8].is_ascii_digit()
        {
            continue;
        }
        let h: u32 = ((bytes[1] - b'0') * 10 + (bytes[2] - b'0')) as u32;
        let m: u32 = ((bytes[4] - b'0') * 10 + (bytes[5] - b'0')) as u32;
        let s: u32 = ((bytes[7] - b'0') * 10 + (bytes[8] - b'0')) as u32;
        let Some(t) = NaiveTime::from_hms_opt(h, m, s) else {
            continue;
        };
        if let Some(cand_ms) =
            resolve_hms_in_tz(tz, base_date, t, entry_start_ms, max_reasonable_ms)
        {
            latest = Some(latest.map_or(cand_ms, |prev| prev.max(cand_ms)));
        }
    }
    latest
}

/// Extracts the latest `[HH:MM:SS]` line timestamp (anchored to `entry_start_ms`)
/// from a coalesced voice timeline entry body using the local system timezone,
/// falling back to `Asia/Shanghai` only if unavailable/unmatched. Handles midnight rollover cleanly.
fn parse_last_hms_line_ms(body: &str, entry_start_ms: i64) -> Option<i64> {
    parse_last_hms_line_ms_in_tz(body, entry_start_ms, &chrono::Local)
        .or_else(|| parse_last_hms_line_ms_in_tz(body, entry_start_ms, &chrono_tz::Asia::Shanghai))
}

/// Computes a voice timeline entry's tight actual recording span `[entry_start_ms, entry_end_ms]`:
/// from `entry.occurred_ms` to the last `[HH:MM:SS]` line timestamp (or at most `occurred_ms + 45s`
/// for entries without multi-line timestamps — NEVER a wide 6-minute forward window).
fn voice_entry_span_ms(entry: &StoredTimelineEntry) -> (i64, i64) {
    let start = entry.occurred_ms;
    let end = match parse_last_hms_line_ms(&entry.body, start) {
        Some(last) if last > start.saturating_add(1_000) => last,
        Some(_) => start.saturating_add(MOBILE_BOOKMARK_SINGLE_SEGMENT_SPAN_MS),
        None => start.saturating_add(MOBILE_BOOKMARK_FALLBACK_SPAN_MS),
    };
    (start, end)
}

fn find_matching_voice_entry_for_mobile_bookmark(
    kb: &KbStore,
    created_at_ms: i64,
    offset_ms: u64,
    bm_start_ms: Option<i64>,
) -> Option<(String, Option<String>)> {
    let range_start = created_at_ms.saturating_sub(MOBILE_PENDING_SEARCH_WINDOW_MS);
    let range_end = created_at_ms.saturating_add(3_600_000);
    let entries = kb
        .list_timeline_entries_in_range(range_start, range_end, Some("mobile"))
        .ok()?;
    let effective_start_ms = bm_start_ms
        .filter(|&ms| ms > 0)
        .or_else(|| (offset_ms > 0).then(|| created_at_ms.saturating_sub(offset_ms as i64)));
    let mut best: Option<(u64, u64, String, Option<String>)> = None;
    for entry in entries {
        if entry.deleted || entry.entry_type == "tombstone" {
            continue;
        }
        let is_mobile_voice = entry.source_type == "mobile" && entry.entry_type != "mobile_memo";
        if !is_mobile_voice {
            continue;
        }
        let (entry_start_ms, entry_end_ms) = voice_entry_span_ms(&entry);
        let min_ms = entry_start_ms.saturating_sub(MOBILE_BOOKMARK_SPAN_BEFORE_MS);
        let max_ms = entry_end_ms.saturating_add(MOBILE_BOOKMARK_SPAN_AFTER_MS);
        if created_at_ms < min_ms || created_at_ms > max_ms {
            continue;
        }
        if let Some(start_ms) = effective_start_ms
            && start_ms.abs_diff(entry_start_ms) > MOBILE_BOOKMARK_MAX_START_DELTA_MS
        {
            continue;
        }
        let start_delta = effective_start_ms
            .map(|s| s.abs_diff(entry_start_ms))
            .unwrap_or_else(|| created_at_ms.abs_diff(entry_start_ms));
        let created_delta = created_at_ms.abs_diff(entry_start_ms);
        let better = best.as_ref().is_none_or(|(best_sd, best_cd, _, _)| {
            (start_delta, created_delta) < (*best_sd, *best_cd)
        });
        if better {
            best = Some((
                start_delta,
                created_delta,
                entry.id.to_string(),
                entry.source_ref.as_ref().map(|sr| sr.idempotency_key()),
            ));
        }
    }
    best.map(|(_, _, tid, sid)| (tid, sid))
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
mod tests {
    use super::*;
    use crate::kb_store::StoredTimelineEntry;
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    fn open_enabled_root() -> (tempfile::TempDir, std::sync::Arc<DesktopRoot>) {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();
        (dir, root)
    }

    #[test]
    fn voice_bookmarks_crud_and_auto_attach_to_recent_audio_entry() {
        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let ts = now_ms();
        let audio_eid = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: audio_eid,
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "周会语音记录".into(),
            body: "讨论Q4交付节奏".into(),
            occurred_date: "2026-12-20".into(),
            occurred_time: "15:00".into(),
            occurred_ms: ts,
            tags: vec!["语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: Some("麦克风".into()),
            dedupe_key: None,
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        // Add bookmark without explicit source_id/timeline_entry_id -> auto-attaches to most recent audio entry!
        let DesktopView::VoiceBookmark { bookmark: b1 } = ask(
            &root,
            DesktopAction::AddVoiceBookmark {
                source_id: None,
                timeline_entry_id: None,
                offset_ms: Some(12_500),
                label: Some("下周五前完成压测".into()),
                category: Some("action".into()),
                note: Some("需提前准备测试数据".into()),
            },
        )
        .unwrap()
        else {
            panic!("expected VoiceBookmark");
        };
        assert_eq!(b1.timeline_entry_id.as_deref(), Some(audio_eid.to_string().as_str()));
        assert_eq!(b1.offset_ms, 12_500);
        assert_eq!(b1.category, "action");
        assert_eq!(b1.label, "下周五前完成压测");

        // Add a second explicit bookmark with default label
        let DesktopView::VoiceBookmark { bookmark: b2 } = ask(
            &root,
            DesktopAction::AddVoiceBookmark {
                source_id: Some("src-meeting-1".into()),
                timeline_entry_id: Some(audio_eid.to_string()),
                offset_ms: Some(45_000),
                label: None,
                category: Some("decision".into()),
                note: None,
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(b2.label, "关键决策");

        // List filtered by timeline_entry_id
        let DesktopView::VoiceBookmarks { bookmarks } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(audio_eid.to_string()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(bookmarks.len(), 2);

        // Delete first bookmark
        let DesktopView::VoiceBookmarks { bookmarks: after } = ask(
            &root,
            DesktopAction::DeleteVoiceBookmark { id: b1.id.clone() },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, b2.id);
    }

    #[test]
    fn reassign_audio_project_links_creates_and_clears_to_standalone_cleanly() {
        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let ts = now_ms();

        kb.upsert_node(&StoredKbNode {
            id: "proj-alpha".into(),
            kind: "project".into(),
            title: "阿尔法交付专项".into(),
            summary: "一期交付".into(),
            tags: vec!["推进项目".into()],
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
        })
        .unwrap();

        let audio_eid = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: audio_eid,
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "语音讨论 · 交付进度".into(),
            body: "确认本周节点".into(),
            occurred_date: "2026-12-20".into(),
            occurred_time: "16:00".into(),
            occurred_ms: ts,
            tags: vec!["语音".into(), "独立存档".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: Some("麦克风".into()),
            dedupe_key: None,
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        // 1. Assign to existing project `proj-alpha`
        let DesktopView::KbBatchMutation {
            project_id,
            project_title,
            ..
        } = ask(
            &root,
            DesktopAction::ReassignAudioProject {
                timeline_entry_id: audio_eid.to_string(),
                project_id: Some("proj-alpha".into()),
                new_project_title: None,
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(project_id.as_deref(), Some("proj-alpha"));
        assert_eq!(project_title.as_deref(), Some("阿尔法交付专项"));
        let e1 = kb.get_timeline_entry(audio_eid).unwrap().unwrap();
        assert_eq!(e1.project_id.as_deref(), Some("proj-alpha"));
        assert!(!e1.tags.iter().any(|t| t == "独立存档"));
        assert!(kb
            .list_edges(false)
            .unwrap()
            .iter()
            .any(|e| e.from_id == format!("timeline:{audio_eid}") && e.to_id == "proj-alpha" && e.relation == "belongs_to"));

        // 2. Reassign to a newly created project
        let DesktopView::KbBatchMutation {
            project_id: new_pid,
            project_title: new_title,
            ..
        } = ask(
            &root,
            DesktopAction::ReassignAudioProject {
                timeline_entry_id: audio_eid.to_string(),
                project_id: None,
                new_project_title: Some("贝塔扩容计划".into()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        let new_pid = new_pid.expect("new project id");
        assert_eq!(new_title.as_deref(), Some("贝塔扩容计划"));
        let edges_after = kb.list_edges(false).unwrap();
        assert!(
            !edges_after.iter().any(|e| e.from_id == format!("timeline:{audio_eid}") && e.to_id == "proj-alpha"),
            "old belongs_to edge must be removed"
        );
        assert!(edges_after
            .iter()
            .any(|e| e.from_id == format!("timeline:{audio_eid}") && e.to_id == new_pid && e.relation == "belongs_to"));

        // 3. Clear to 独立存档 (both None)
        let DesktopView::KbBatchMutation {
            project_id: cleared_pid,
            ..
        } = ask(
            &root,
            DesktopAction::ReassignAudioProject {
                timeline_entry_id: audio_eid.to_string(),
                project_id: None,
                new_project_title: None,
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert!(cleared_pid.is_none());
        let e3 = kb.get_timeline_entry(audio_eid).unwrap().unwrap();
        assert!(e3.project_id.is_none());
        assert!(e3.tags.iter().any(|t| t == "独立存档"));
    }

    #[test]
    fn fn_r57_offline_bookmark_never_misattaches_to_earlier_recording_and_attaches_when_target_audio_transcribes() {
        use memoweave_domain::{DeviceId, SourceRef, StreamId};

        let (_dir, root) = open_enabled_root();
        let device = DeviceId::new();

        // Exact 56-FN P1-1 timestamps in Asia/Shanghai:
        // - Online recording #1 at 2026-12-23 15:51:56
        // - Offline recording #2 at 2026-12-23 15:54:09
        // - Early offline bookmark arrives on LAN reconnect BEFORE #2 finishes SenseVoice transcription:
        //   created_at_ms = 2026-12-23 15:54:13, offset_ms = 6_000 (00:06)
        let t_rec1 = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 15, 51, 56)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let t_bm1 = t_rec1 + 5_000; // 15:52:01, offset 5s -> belongs strictly to 15:51 recording
        let t_rec2 = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 15, 54, 9)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let t_bm2_offline = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 15, 54, 13)
            .unwrap()
            .to_utc()
            .timestamp_millis();

        // 1. 15:51:56 online recording transcribes and gets its own 15:51 bookmark
        let src1 = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let seg1 = root
            .perception_coalescer_for_test()
            .record_mobile_audio_segment_detailed(
                "手机麦克风",
                "第一段在线会议记录：确认春雷专项节点",
                Some(src1.clone()),
                t_rec1,
            )
            .expect("recording 1");

        let bm1 = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-1551-online"),
                t_bm1,
                5_000,
                None,
                Some("decision"),
                Some("15:51节点决策"),
                Some("第一段自身标记"),
            )
            .unwrap();
        assert_eq!(
            bm1.timeline_entry_id.as_deref(),
            Some(seg1.entry_id.to_string().as_str()),
            "15:51 bookmark must attach immediately to 15:51 recording"
        );
        assert_eq!(
            bm1.source_id.as_deref(),
            Some(src1.idempotency_key().as_str())
        );

        // 2. Offline reconnect race: 15:54:13 (offset=6s) offline bookmark arrives 1s BEFORE 15:54:09 audio transcribes!
        //    MUST NOT mis-attach to the unrelated 15:51:56 recording (+137s away)!
        let bm2_early = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-1554-offline"),
                t_bm2_offline,
                6_000,
                None,
                Some("highlight"),
                Some("00:06离线重点"),
                Some("断网补传重点标记"),
            )
            .unwrap();
        assert!(
            bm2_early.timeline_entry_id.is_none(),
            "early 15:54:13 offline bookmark must stay pending and NEVER glue onto unrelated 15:51 recording: {bm2_early:?}"
        );
        assert_eq!(
            bm2_early.source_id.as_deref(),
            Some(format!("mobile-bm-pending:{t_bm2_offline}").as_str())
        );

        // Verify 15:51 recording still has ONLY its own single 15:51 bookmark
        let DesktopView::VoiceBookmarks { bookmarks: rec1_bms_before } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(seg1.entry_id.to_string()),
            },
        )
        .unwrap()
        else {
            panic!("expected VoiceBookmarks");
        };
        assert_eq!(rec1_bms_before.len(), 1);
        assert_eq!(rec1_bms_before[0].id, bm1.id);

        // 3. 15:54:09 offline audio finishes SenseVoice transcription and triggers deferred attachment!
        let src2 = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 2,
        };
        let seg2 = root
            .perception_coalescer_for_test()
            .record_mobile_audio_segment_detailed(
                "手机麦克风",
                "第二段离线补传记录：预算审批表已归档",
                Some(src2.clone()),
                t_rec2,
            )
            .expect("recording 2");
        assert_ne!(seg1.entry_id, seg2.entry_id);

        let attached = attach_pending_mobile_bookmarks(
            root.kb_store_for_test(),
            seg2.entry_id,
            &src2.idempotency_key(),
            t_rec2,
        )
        .unwrap();
        assert_eq!(attached, 1, "15:54 pending bookmark must attach to 15:54 recording");

        // 4. Final assertions:
        //    - 15:51 keeps ONLY its own 15:51 bookmark (len == 1)
        //    - 15:54 receives the 00:06 bookmark (len == 1)
        let DesktopView::VoiceBookmarks { bookmarks: rec1_bms } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(seg1.entry_id.to_string()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(rec1_bms.len(), 1, "15:51 recording must keep strictly its own bookmark");
        assert_eq!(rec1_bms[0].id, bm1.id);
        assert_eq!(rec1_bms[0].offset_ms, 5_000);

        let DesktopView::VoiceBookmarks { bookmarks: rec2_bms } = ask(
            &root,
            DesktopAction::ListVoiceBookmarks {
                source_id: None,
                timeline_entry_id: Some(seg2.entry_id.to_string()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(rec2_bms.len(), 1, "15:54 recording must receive the 00:06 offline bookmark");
        assert_eq!(rec2_bms[0].id, bm2_early.id);
        assert_eq!(rec2_bms[0].offset_ms, 6_000);
        assert_eq!(
            rec2_bms[0].source_id.as_deref(),
            Some(src2.idempotency_key().as_str())
        );

        // 5. Explicit recording_started_ms mismatch guard: a bookmark with explicit recording_started_ms
        //    far from 15:54:09 must NOT attach to 15:54:09 even if created_at_ms is close!
        let bm_explicit_other = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-explicit-other-start"),
                t_rec2 + 10_000,
                0,
                Some(t_rec2 - 120_000),
                Some("question"),
                Some("其他会话标记"),
                None,
            )
            .unwrap();
        assert!(
            bm_explicit_other.timeline_entry_id.is_none(),
            "bookmark whose explicit recording_started_ms is >60s away must stay pending"
        );
    }

    #[test]
    fn p2_07_many_old_pending_orphans_never_starve_new_bookmark_and_expire_after_7_days() {
        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let now = now_ms();
        let eight_days_ago = now - 8 * 24 * 3_600_000;
        let two_hours_ago = now - 2 * 3_600_000;

        // Seed 260 older pending orphans (220 expired >7d ago + 40 within 12h window) BEFORE the fresh bookmark.
        kb.commit_kbg("seed_orphans", &now, |tx| {
            for i in 0..260i64 {
                let ts = if i < 220 {
                    eight_days_ago - i * 1_000
                } else {
                    two_hours_ago - (i - 220) * 60_000
                };
                tx.execute(
                    "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
                     VALUES(?1,?2,NULL,1000,'孤立标记','highlight','',?3)",
                    rusqlite::params![
                        format!("mob-bm-orphan-{i}"),
                        format!("{MOBILE_PENDING_SOURCE_PREFIX}{ts}"),
                        ts,
                    ],
                )?;
            }
            Ok(serde_json::json!({"seeded": 260}))
        })
        .unwrap();

        // Insert a brand-new pending bookmark for a recording happening right now.
        let rec_ts = now;
        let bm_ts = rec_ts + 8_000;
        let fresh = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-fresh-after-260-orphans"),
                bm_ts,
                8_000,
                Some(rec_ts),
                Some("decision"),
                Some("最新重点"),
                None,
            )
            .unwrap();
        assert!(fresh.timeline_entry_id.is_none());

        let entry_id = EntityId::new();
        let attached = attach_pending_mobile_bookmarks(kb, entry_id, "src-live-audio", rec_ts).unwrap();
        assert_eq!(
            attached, 1,
            "260 older orphans must never starve attachment of a new pending bookmark"
        );

        let attached_item = get_bookmark_by_id(kb, &fresh.id).unwrap().unwrap();
        assert_eq!(
            attached_item.timeline_entry_id.as_deref(),
            Some(entry_id.to_string().as_str())
        );
        assert_eq!(attached_item.source_id.as_deref(), Some("src-live-audio"));

        // All 220 expired (>7 days old) orphans must be automatically purged, while the 40 recent ones stay.
        let remaining_pending: i64 = kb
            .storage_reader()
            .query(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM kbg_audio_bookmarks
                     WHERE timeline_entry_id IS NULL
                       AND source_id LIKE 'mobile-bm-pending:%'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
        assert_eq!(
            remaining_pending, 40,
            "expired >7d orphans must be deleted while recent pending bookmarks remain"
        );
    }

    #[test]
    fn p2_07_parse_last_hms_line_ms_resolves_non_utc8_timezones_and_midnight_rollover() {
        let ny_tz = chrono::FixedOffset::west_opt(5 * 3600).unwrap(); // UTC-5 (America/New_York)
        let berlin_tz = chrono::FixedOffset::east_opt(2 * 3600).unwrap(); // UTC+2 (Europe/Berlin)

        // 1. UTC-5 recording spanning >45s (09:10:00 -> 09:14:35)
        let start_ny = ny_tz
            .with_ymd_and_hms(2026, 12, 23, 9, 10, 0)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let body_ny = "[09:10:00] First segment\n[09:14:35] Bookmark anchor segment";
        let end_ny = parse_last_hms_line_ms_in_tz(body_ny, start_ny, &ny_tz).unwrap();
        assert_eq!(end_ny - start_ny, 275_000);

        // 2. UTC+2 midnight rollover (23:58:30 -> 00:02:15 next day)
        let start_berlin = berlin_tz
            .with_ymd_and_hms(2026, 12, 23, 23, 58, 30)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let body_berlin = "[23:58:30] Late call start\n[00:02:15] Past midnight update";
        let end_berlin =
            parse_last_hms_line_ms_in_tz(body_berlin, start_berlin, &berlin_tz).unwrap();
        assert_eq!(end_berlin - start_berlin, 225_000);

        // 3. System-local timezone resolution via `parse_last_hms_line_ms`
        let local_start_dt = chrono::Local::now() - Duration::minutes(5);
        let local_end_dt = local_start_dt + Duration::seconds(130);
        let local_body = format!(
            "[{}] Start\n[{}] End",
            local_start_dt.format("%H:%M:%S"),
            local_end_dt.format("%H:%M:%S")
        );
        let resolved =
            parse_last_hms_line_ms(&local_body, local_start_dt.timestamp_millis()).unwrap();
        let delta_ms = resolved - local_start_dt.timestamp_millis();
        assert!(
            (129_000..=131_000).contains(&delta_ms),
            "system-local [HH:MM:SS] span must resolve accurately (~130s), got delta_ms={delta_ms}"
        );
    }

    #[test]
    fn explicit_recording_started_ms_survives_pending_staging_and_attaches_on_multi_segment_entry() {
        use memoweave_domain::{DeviceId, SourceRef, StreamId};

        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let device = DeviceId::new();

        // A 12-minute mobile recording starts at 10:00:00; segment 2 lands at 10:11:30.
        let t_start = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 12, 23, 10, 0, 0)
            .unwrap()
            .to_utc()
            .timestamp_millis();
        let t_seg2 = t_start + 11 * 60_000 + 30_000;
        let t_bm_late = t_start + 10 * 60_000 + 15_000;

        // Bookmark arrives BEFORE transcription with offset_ms=0 but explicit recording_started_ms=t_start!
        let bm_pending = root
            .add_mobile_voice_bookmark_impl(
                Some("bm-long-rec-explicit-start"),
                t_bm_late,
                0,
                Some(t_start),
                Some("decision"),
                Some("十分钟后确认最终报价"),
                Some("依赖 explicit recording_started_ms"),
            )
            .unwrap();
        assert!(bm_pending.timeline_entry_id.is_none());
        assert_eq!(
            bm_pending.source_id.as_deref(),
            Some(format!("mobile-bm-pending:{t_bm_late}:start={t_start}").as_str())
        );

        // Segment 1 creates the timeline entry anchored at t_start; segment 2 appends to the same entry.
        let src1 = SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let entry_id = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: entry_id,
            entry_type: "voice".into(),
            source_type: "mobile".into(),
            title: "长会议移动录音".into(),
            body: "[10:00:00] 开场议程讨论\n[10:10:12] 确认最终报价为 88 万元\n[10:11:30] 汇总待办".into(),
            occurred_date: "2026-12-23".into(),
            occurred_time: "10:00".into(),
            occurred_ms: t_start,
            tags: vec!["手机同步".into(), "语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: Some(src1.clone()),
            extra_source_refs: vec![],
            source_label: Some("手机麦克风".into()),
            dedupe_key: None,
            created_ms: t_start,
            updated_ms: t_seg2,
            deleted: false,
        })
        .unwrap();

        // Attachment runs when segment 2 lands at t_seg2 (far from t_start, yet entry.occurred_ms == t_start!).
        let attached = attach_pending_mobile_bookmarks(
            kb,
            entry_id,
            &src1.idempotency_key(),
            t_seg2,
        )
        .unwrap();
        assert_eq!(
            attached, 1,
            "bookmark with explicit recording_started_ms must attach to multi-segment entry"
        );

        let updated = get_bookmark_by_id(kb, &bm_pending.id).unwrap().unwrap();
        assert_eq!(
            updated.timeline_entry_id.as_deref(),
            Some(entry_id.to_string().as_str())
        );

        // Verify correlate_bookmark_to_segment_line resolves the exact closest Chinese transcript line!
        let matched_line = correlate_bookmark_to_segment_line(
            "[10:00:00] 开场议程讨论\n[10:10:12] 确认最终报价为 88 万元\n[10:11:30] 汇总待办",
            t_start,
            t_bm_late,
            0,
        )
        .unwrap();
        assert_eq!(matched_line, "确认最终报价为 88 万元");
    }
}
