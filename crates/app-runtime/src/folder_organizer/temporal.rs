//! File-date temporal fidelity: mtime sanitization, filename period parsing, and group temporal stats.
use super::rules::*;
use chrono::{Datelike, NaiveDate, NaiveTime, TimeZone};
use std::collections::BTreeMap;

pub(crate) fn sanitize_file_mtime_ms(raw_ms: i64, now: i64) -> Option<i64> {
    if raw_ms < MIN_VALID_WORK_MS || raw_ms > now.saturating_add(7 * 86_400_000) {
        return None;
    }
    Some(raw_ms.min(now))
}

pub(super) fn shanghai_date_to_ms(year: i32, month: u32, day: u32, hour: u32) -> Option<i64> {
    if !(2000..=2099).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let d = NaiveDate::from_ymd_opt(year, month, day)?;
    let t = NaiveTime::from_hms_opt(hour, 0, 0)?;
    let dt = chrono_tz::Asia::Shanghai
        .from_local_datetime(&d.and_time(t))
        .earliest()?;
    Some(dt.to_utc().timestamp_millis())
}

pub(crate) fn shanghai_ymd_hm(ts_ms: i64) -> Option<(i32, u32, u32, String, String)> {
    if ts_ms < MIN_VALID_WORK_MS {
        return None;
    }
    let dt = chrono::DateTime::from_timestamp_millis(ts_ms)?
        .with_timezone(&chrono_tz::Asia::Shanghai);
    Some((
        dt.year(),
        dt.month(),
        dt.day(),
        dt.format("%Y-%m-%d").to_string(),
        dt.format("%H:%M").to_string(),
    ))
}

fn preceded_by_id_prefix(chars: &[char], digit_start: usize) -> bool {
    let mut end = digit_start;
    while end > 0 && matches!(chars[end - 1], ' ' | '-' | '_' | '.' | ':' | '：' | '/') {
        end -= 1;
    }
    if end == 0 {
        return false;
    }
    if chars[end - 1] == '#' {
        return true;
    }
    let tail_start = end.saturating_sub(2);
    let tail: String = chars[tail_start..end].iter().collect();
    if ["单号", "工单", "订单", "发票", "编号", "单", "号"]
        .iter()
        .any(|kw| tail.ends_with(kw))
    {
        return true;
    }
    if end >= 2 {
        let ascii_pair: String = chars[end - 2..end]
            .iter()
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let left_boundary_ok = end == 2 || !chars[end - 3].is_ascii_alphabetic();
        if left_boundary_ok && matches!(ascii_pair.as_str(), "id" | "no" | "sn") {
            return true;
        }
    }
    false
}

/// Extracts an explicit calendar period/date hint from a filename or path
/// (e.g. `2026年3月`, `26年3月`, `2026-03-18`, `2026-03`, `202603`, `20251120`).
/// Returns the latest valid timestamp `<= now` found in `text`.
pub(crate) fn extract_explicit_period_ms(text: &str, now: i64) -> Option<i64> {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut best: Option<i64> = None;

    let mut consider = |year: i32, month: u32, day: u32| {
        if let Some(ms) = shanghai_date_to_ms(year, month, day, 12)
            && ms >= MIN_VALID_WORK_MS
            && ms <= now
        {
            best = Some(best.map_or(ms, |old| old.max(ms)));
        }
    };

    let parse_digits = |start: usize, max_len: usize| -> (u32, usize) {
        let mut val = 0u32;
        let mut cnt = 0usize;
        while start + cnt < len && cnt < max_len && chars[start + cnt].is_ascii_digit() {
            val = val * 10 + (chars[start + cnt] as u32 - '0' as u32);
            cnt += 1;
        }
        (val, cnt)
    };

    let mut i = 0usize;
    while i < len {
        if !chars[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // Only start at the beginning of a digit run so mid-number substrings are ignored.
        if i > 0 && chars[i - 1].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut run_end = i;
        while run_end < len && chars[run_end].is_ascii_digit() {
            run_end += 1;
        }
        let run_len = run_end - i;

        if run_len == 8 {
            // YYYYMMDD
            let (y, _) = parse_digits(i, 4);
            let (m, _) = parse_digits(i + 4, 2);
            let (d, _) = parse_digits(i + 6, 2);
            if (2000..=2099).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
                consider(y as i32, m, d);
            }
            i = run_end;
            continue;
        }
        if run_len == 6 {
            // YYYYMM (e.g. 202603), ignoring document/ticket/invoice IDs like 工单202401 / SN-202503.
            if !preceded_by_id_prefix(&chars, i) {
                let (y, _) = parse_digits(i, 4);
                let (m, _) = parse_digits(i + 4, 2);
                if (2000..=2099).contains(&y) && (1..=12).contains(&m) {
                    consider(y as i32, m, 15);
                }
            }
            i = run_end;
            continue;
        }
        if run_len == 4 {
            let (y, _) = parse_digits(i, 4);
            if (2000..=2099).contains(&y) && run_end < len {
                let sep = chars[run_end];
                if sep == '年' {
                    let (m, m_len) = parse_digits(run_end + 1, 2);
                    if m_len > 0
                        && (1..=12).contains(&m)
                        && run_end + 1 + m_len < len
                        && chars[run_end + 1 + m_len] == '月'
                    {
                        let after_m = run_end + 1 + m_len + 1;
                        let (d, d_len) = parse_digits(after_m, 2);
                        if d_len > 0
                            && (1..=31).contains(&d)
                            && after_m + d_len < len
                            && matches!(chars[after_m + d_len], '日' | '号')
                        {
                            consider(y as i32, m, d);
                        } else {
                            consider(y as i32, m, 15);
                        }
                    }
                } else if matches!(sep, '-' | '/' | '.' | '_') {
                    let m_start = run_end + 1;
                    let mut m_end = m_start;
                    while m_end < len && chars[m_end].is_ascii_digit() {
                        m_end += 1;
                    }
                    let m_len = m_end - m_start;
                    // Require a 2-digit month after `_` / `.` so version/sequence suffixes
                    // such as `v2024_1.docx` or `img_2025_2.png` are not misread as periods.
                    let min_m_len = if matches!(sep, '_' | '.') { 2 } else { 1 };
                    if (min_m_len..=2).contains(&m_len) {
                        let (m, _) = parse_digits(m_start, m_len);
                        if (1..=12).contains(&m) {
                            if m_end < len
                                && chars[m_end] == sep
                                && m_end + 1 < len
                                && chars[m_end + 1].is_ascii_digit()
                            {
                                let d_start = m_end + 1;
                                let mut d_end = d_start;
                                while d_end < len && chars[d_end].is_ascii_digit() {
                                    d_end += 1;
                                }
                                let d_len = d_end - d_start;
                                if (1..=2).contains(&d_len) {
                                    let (d, _) = parse_digits(d_start, d_len);
                                    if (1..=31).contains(&d) {
                                        consider(y as i32, m, d);
                                    }
                                }
                                i = d_end;
                                continue;
                            }
                            consider(y as i32, m, 15);
                        }
                    }
                }
            }
            i = run_end;
            continue;
        }
        if run_len == 2 && run_end < len && chars[run_end] == '年' {
            // 26年3月 -> 2026年3月 (only 20..=39 to avoid ambiguous numbers)
            let (yy, _) = parse_digits(i, 2);
            if (20..=39).contains(&yy) {
                let (m, m_len) = parse_digits(run_end + 1, 2);
                if m_len > 0
                    && (1..=12).contains(&m)
                    && run_end + 1 + m_len < len
                    && chars[run_end + 1 + m_len] == '月'
                {
                    let after_m = run_end + 1 + m_len + 1;
                    let (d, d_len) = parse_digits(after_m, 2);
                    if d_len > 0
                        && (1..=31).contains(&d)
                        && after_m + d_len < len
                        && matches!(chars[after_m + d_len], '日' | '号')
                    {
                        consider(2000 + yy as i32, m, d);
                    } else {
                        consider(2000 + yy as i32, m, 15);
                    }
                }
            }
        }
        i = run_end;
    }

    best
}

/// Deterministic rule to infer a file's real work timestamp:
/// 1. Prefer valid filesystem `modified_ms` (`2000-01-01..=now`).
/// 2. If a filename/path carries an explicit business period (e.g. `2026年3月` or `2026-03`)
///    that is strictly > 30 days older than a freshly-copied `modified_ms` (within 14 days of `now`),
///    prefer the explicit business date so copied/downloaded historical archives retain their real period.
/// 3. If `modified_ms` is absent, fall back to the explicit filename/path date hint.
pub(crate) fn effective_file_work_ms(
    modified_ms: Option<i64>,
    rel_path: &str,
    file_name: &str,
    now: i64,
) -> Option<i64> {
    let mtime = modified_ms.and_then(|m| sanitize_file_mtime_ms(m, now));
    // Fast path: when filesystem mtime is strictly older than the 14-day copy window,
    // real mtime always wins — skip filename/path char scanning completely!
    if let Some(m) = mtime
        && now.saturating_sub(m) > RECENT_COPY_WINDOW_MS
    {
        return Some(m);
    }
    let hint = extract_explicit_period_ms(file_name, now)
        .or_else(|| extract_explicit_period_ms(rel_path, now));
    match (mtime, hint) {
        (Some(m), Some(h)) => {
            if m.saturating_sub(h) > EXPLICIT_DATE_GAP_MS {
                Some(h)
            } else {
                Some(m)
            }
        }
        (Some(m), None) => Some(m),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GroupTemporalStats {
    pub earliest_modified_ms: Option<i64>,
    pub latest_modified_ms: Option<i64>,
    pub anchor_work_ms: Option<i64>,
    pub dominant_period: Option<String>,
    pub dominant_ym_tag: Option<String>,
    pub dominant_zh_tag: Option<String>,
    pub is_historical: bool,
}

pub(crate) fn compute_group_temporal_stats(timestamps: &[i64], now: i64) -> GroupTemporalStats {
    let mut sorted: Vec<i64> = timestamps
        .iter()
        .copied()
        .filter_map(|t| sanitize_file_mtime_ms(t, now))
        .collect();
    if sorted.is_empty() {
        return GroupTemporalStats::default();
    }
    sorted.sort_unstable();
    let n = sorted.len();
    let earliest = sorted[0];
    let latest = sorted[n - 1];
    let median = sorted[n / 2];
    let p90 = sorted[((n - 1) * 90) / 100];

    let is_historical = now.saturating_sub(latest) > HISTORICAL_AGE_MS
        || (now.saturating_sub(median) > HISTORICAL_AGE_MS
            && now.saturating_sub(p90) > HISTORICAL_AGE_MS);
    let anchor = if is_historical && now.saturating_sub(latest) <= HISTORICAL_AGE_MS {
        p90
    } else {
        latest
    };

    let mut buckets: BTreeMap<(i32, u32), usize> = BTreeMap::new();
    for &t in &sorted {
        if let Some((y, m, _, _, _)) = shanghai_ymd_hm(t) {
            *buckets.entry((y, m)).or_default() += 1;
        }
    }
    let top_bucket = buckets
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
        .map(|(&ym, &cnt)| (ym, cnt));

    let (dominant_period, dominant_ym_tag, dominant_zh_tag) =
        if let Some(((top_y, top_m), top_cnt)) = top_bucket
            && top_cnt * 100 >= n * 60
        {
            (
                Some(format!("{top_y}年{top_m}月")),
                Some(format!("{top_y:04}-{top_m:02}")),
                Some(format!("{top_y}年{top_m}月")),
            )
        } else if let (Some((ey, em, _, _, _)), Some((ly, lm, _, _, _))) =
            (shanghai_ymd_hm(earliest), shanghai_ymd_hm(anchor))
        {
            let span_months = (ly - ey) * 12 + (lm as i32 - em as i32);
            let period = if ey == ly && em == lm {
                format!("{ey}年{em}月")
            } else if span_months <= 6 {
                format!("{ey}年{em}月–{ly}年{lm}月")
            } else if ey == ly {
                format!("{ey}年")
            } else {
                format!("{ey}年–{ly}年")
            };
            (
                Some(period),
                Some(format!("{ly:04}-{lm:02}")),
                Some(format!("{ly}年{lm}月")),
            )
        } else {
            (None, None, None)
        };

    GroupTemporalStats {
        earliest_modified_ms: Some(earliest),
        latest_modified_ms: Some(latest),
        anchor_work_ms: Some(anchor),
        dominant_period,
        dominant_ym_tag,
        dominant_zh_tag,
        is_historical,
    }
}

