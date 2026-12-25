//! Timestamp correlation, pending mobile bookmark token codec, and voice timeline span matching.
use super::*;

pub(super) fn format_pending_mobile_source_id(created_at_ms: i64, recording_started_ms: Option<i64>) -> String {
    match recording_started_ms.filter(|&ms| ms > 0) {
        Some(start_ms) => format!("{MOBILE_PENDING_SOURCE_PREFIX}{created_at_ms}:start={start_ms}"),
        None => format!("{MOBILE_PENDING_SOURCE_PREFIX}{created_at_ms}"),
    }
}

pub(super) fn parse_pending_mobile_source_id(raw: &str) -> Option<(i64, Option<i64>)> {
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

pub(super) fn resolve_hms_in_tz<Tz: TimeZone>(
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

pub(super) fn parse_last_hms_line_ms_in_tz<Tz: TimeZone>(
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
pub(super) fn parse_last_hms_line_ms(body: &str, entry_start_ms: i64) -> Option<i64> {
    parse_last_hms_line_ms_in_tz(body, entry_start_ms, &chrono::Local)
        .or_else(|| parse_last_hms_line_ms_in_tz(body, entry_start_ms, &chrono_tz::Asia::Shanghai))
}

/// Computes a voice timeline entry's tight actual recording span `[entry_start_ms, entry_end_ms]`:
/// from `entry.occurred_ms` to the last `[HH:MM:SS]` line timestamp (or at most `occurred_ms + 45s`
/// for entries without multi-line timestamps — NEVER a wide 6-minute forward window).
pub(super) fn voice_entry_span_ms(entry: &StoredTimelineEntry) -> (i64, i64) {
    let start = entry.occurred_ms;
    let end = match parse_last_hms_line_ms(&entry.body, start) {
        Some(last) if last > start.saturating_add(1_000) => last,
        Some(_) => start.saturating_add(MOBILE_BOOKMARK_SINGLE_SEGMENT_SPAN_MS),
        None => start.saturating_add(MOBILE_BOOKMARK_FALLBACK_SPAN_MS),
    };
    (start, end)
}

pub(super) fn find_matching_voice_entry_for_mobile_bookmark(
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
