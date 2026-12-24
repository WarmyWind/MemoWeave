//! Conservative calendar expressions anchored to occurrence, never receipt/import time.
use crate::*;
use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[path = "calendar_mentions.rs"]
pub mod mentions;
#[path = "calendar_evidence.rs"]
pub mod evidence;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CalendarPrecision {
    Date,
    Exact,
    Interval,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CalendarResolution {
    Date {
        date: NaiveDate,
        timezone: String,
        precision: CalendarPrecision,
        exact_utc: Option<DateTime<Utc>>,
    },
    Range {
        start: NaiveDate,
        end: NaiveDate,
        timezone: String,
    },
    Month {
        year: i32,
        month: u32,
        timezone: String,
    },
    Unknown {
        reason: String,
    },
}
impl CalendarResolution {
    pub fn primary_value(&self) -> serde_json::Value {
        match self {
            Self::Date {
                precision: CalendarPrecision::Exact,
                exact_utc: Some(value),
                timezone,
                ..
            } => timezone
                .parse::<Tz>()
                .map(|zone| serde_json::json!(value.with_timezone(&zone).to_rfc3339()))
                .unwrap_or(serde_json::Value::Null),
            Self::Date { date, .. } => serde_json::json!(date.to_string()),
            Self::Range { start, end, .. } => {
                serde_json::json!([start.to_string(), end.to_string()])
            }
            Self::Month { year, month, .. } => serde_json::json!(format!("{year:04}-{month:02}")),
            Self::Unknown { .. } => serde_json::Value::Null,
        }
    }
}
static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<y>[0-9零〇一二两三四五六七八九十百千万亿]+)[-年](?P<m>[0-9零〇一二两三四五六七八九十]+)[-月](?P<d>[0-9零〇一二两三四五六七八九十]+)(?:日|号)?").unwrap()
});
static EXPLICIT_MONTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<y>[0-9零〇一二两三四五六七八九十百千万亿]+)年(?P<m>[0-9零〇一二两三四五六七八九十]+)月").unwrap()
});
static EXPLICIT_YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9零〇一二两三四五六七八九十百千万亿]+年").unwrap());
static MONTH_DAY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<m>[0-9一二三四五六七八九十]+)月(?P<d>[0-9一二三四五六七八九十]+)(?:日|号)")
        .unwrap()
});
static MONTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?P<m>[0-9一二三四五六七八九十]+)月").unwrap());
static NEXT_MONTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"下个?月(?P<d>[0-9一二三四五六七八九十]+)(?:日|号)").unwrap());
static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<h>[0-9]+|[零〇一二三四五六七八九十两]+)(?:点|时|:)(?P<m>[0-9]+|[零〇一二三四五六七八九十两]+)?分?(?P<half>半)?").unwrap()
});
fn unknown(reason: &str) -> CalendarResolution {
    CalendarResolution::Unknown {
        reason: reason.into(),
    }
}
fn digit(c: char) -> Option<u32> {
    match c {
        '〇' => Some(0),
        '两' => Some(2),
        _ => c.to_digit(10).or_else(|| {
            "零一二三四五六七八九"
                .chars()
                .position(|d| c == d)
                .map(|d| d as u32)
        }),
    }
}
fn number(text: &str) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    if let Ok(value) = text.parse() {
        return Some(value);
    }
    if let Some((tens, ones)) = text.split_once('十') {
        if tens.chars().count() > 1 || ones.chars().count() > 1 {
            return None;
        }
        let a = if tens.is_empty() {
            1
        } else {
            digit(tens.chars().next()?)?
        };
        let b = if ones.is_empty() {
            0
        } else {
            digit(ones.chars().next()?)?
        };
        Some(a * 10 + b)
    } else {
        text.chars().try_fold(0u32, |value, c| {
            value.checked_mul(10)?.checked_add(digit(c)?)
        })
    }
}
fn year(text: &str) -> Option<i32> {
    if text.chars().count() == 4 && text.chars().all(|c| digit(c).is_some()) {
        return number(text).map(|year| year as i32);
    }
    let (thousands, rest) = text.split_once('千')?;
    let place = |value: &str| {
        let mut chars = value.chars();
        let first = digit(chars.next()?)?;
        (first != 0 && chars.next().is_none()).then_some(first)
    };
    let thousands = place(thousands)?;
    let (hundreds, tail) = match rest.split_once('百') {
        Some((hundreds, tail)) => (place(hundreds)?, tail),
        None => (0, rest),
    };
    let last_two = if tail.is_empty() {
        0
    } else if let Some(ones) = tail.strip_prefix(['零', '〇']) {
        if ones.contains('十') {
            number(ones)?
        } else {
            place(ones)?
        }
    } else if tail.contains('十') {
        number(tail)?
    } else {
        return None;
    };
    (last_two < 100).then_some((1000 * thousands + 100 * hundreds + last_two) as i32)
}
fn anchor(time: &OccurrenceTime, zone: Tz) -> Option<NaiveDate> {
    let (start, end) = match time {
        OccurrenceTime::Known { at } => (at, at),
        OccurrenceTime::Interval { range } => (&range.start, &range.end),
        OccurrenceTime::Unknown { .. } => return None,
    };
    let error = |at: &TimeMark| Duration::try_milliseconds(i64::try_from(at.uncertainty_ms).ok()?);
    let low = start.utc.checked_sub_signed(error(start)?)?.with_timezone(&zone).date_naive();
    let high = end.utc.checked_add_signed(error(end)?)?.with_timezone(&zone).date_naive();
    (low == high).then_some(low)
}

/// A civil day is available only when the occurrence and its error bounds fit
/// within one day in the source's original timezone.
pub fn occurrence_day(time: &OccurrenceTime) -> Option<NaiveDate> {
    time.validate().ok()?;
    let original = match time {
        OccurrenceTime::Known { at } => &at.original_timezone,
        OccurrenceTime::Interval { range } => &range.start.original_timezone,
        OccurrenceTime::Unknown { .. } => return None,
    };
    anchor(time, original.parse().ok()?)
}
fn next_month(date: NaiveDate) -> Option<NaiveDate> {
    let (year, month) = if date.month() == 12 {
        (date.year() + 1, 1)
    } else {
        (date.year(), date.month() + 1)
    };
    NaiveDate::from_ymd_opt(year, month, 1)
}

pub fn resolve_calendar(
    text: &str,
    occurred: &OccurrenceTime,
    explicit_timezone: &str,
) -> CalendarResolution {
    let source_zone = match occurred {
        OccurrenceTime::Known { at } => &at.original_timezone,
        OccurrenceTime::Interval { range } => &range.start.original_timezone,
        OccurrenceTime::Unknown { .. } => explicit_timezone,
    };
    let Ok(zone) = source_zone.parse::<Tz>() else {
        return unknown("invalid_timezone");
    };
    if occurred.validate().is_err() {
        return unknown("invalid_origin");
    }
    let mut text = text.trim();
    for marker in [
        "改为",
        "调整为",
        "改到",
        "推迟到",
        "提前到",
        "改成",
        "，是",
        ",是",
        "而是",
    ] {
        if let Some((_, after)) = text.rsplit_once(marker) {
            text = after.trim();
        }
    }
    if text.contains("不是") || text.starts_with("不在") || text.starts_with("非") {
        return unknown("negated_expression");
    }
    if ["尽快", "有空", "适时"]
        .iter()
        .any(|word| text.contains(word))
    {
        return unknown("vague");
    }
    if ["如果", "等审批", "通过后", "获批后"]
        .iter()
        .any(|word| text.contains(word))
    {
        return unknown("conditional");
    }
    if ["下次", "开会前", "会议前"]
        .iter()
        .any(|word| text.contains(word))
    {
        return unknown("needs_reference");
    }
    let base = anchor(occurred, zone);
    if let Some((left, right)) = text.split_once('到') {
        if let CalendarResolution::Date { date: start, .. } = single(left, base, zone)
            && let CalendarResolution::Date { date: end, .. } = single(right, Some(start), zone)
        {
            return if start <= end {
                CalendarResolution::Range {
                    start,
                    end,
                    timezone: zone.to_string(),
                }
            } else {
                unknown("reversed_range")
            };
        }
        return unknown("unresolved_range");
    }
    single(text, base, zone)
}
fn single(text: &str, base: Option<NaiveDate>, zone: Tz) -> CalendarResolution {
    let make = |date: NaiveDate| {
        if let Some(clock) = CLOCK.captures(text) {
            let written_hour = &clock["h"];
            if !written_hour.is_ascii()
                && written_hour.chars().count() > 1
                && !written_hour.contains('十')
            {
                return unknown("ambiguous_clock");
            }
            let hour = number(&clock["h"].replace('两', "二")).map(|hour| {
                if hour < 12 && (text.contains("下午") || text.contains("晚上")) {
                    hour + 12
                } else {
                    hour
                }
            });
            let minute = if let Some(value) = clock.name("m") {
                let Some(value) = number(value.as_str()) else {
                    return unknown("invalid_clock");
                };
                if clock.name("half").is_some() {
                    return unknown("invalid_clock");
                }
                value
            } else if clock.name("half").is_some() {
                30
            } else {
                0
            };
            let Some(time) = hour.and_then(|hour| NaiveTime::from_hms_opt(hour, minute, 0)) else {
                return unknown("invalid_clock");
            };
            return match zone.from_local_datetime(&date.and_time(time)) {
                LocalResult::Single(value) => CalendarResolution::Date {
                    date,
                    timezone: zone.to_string(),
                    precision: CalendarPrecision::Exact,
                    exact_utc: Some(value.to_utc()),
                },
                LocalResult::Ambiguous(..) => unknown("ambiguous_local_time"),
                LocalResult::None => unknown("nonexistent_local_time"),
            };
        }
        let interval = ["早", "上午", "下午", "晚上"]
            .iter()
            .any(|word| text.contains(word));
        CalendarResolution::Date {
            date,
            timezone: zone.to_string(),
            precision: if interval {
                CalendarPrecision::Interval
            } else {
                CalendarPrecision::Date
            },
            exact_utc: None,
        }
    };
    if let Some(c) = DATE.captures(text) {
        let date = year(&c["y"])
            .and_then(|year| NaiveDate::from_ymd_opt(year, number(&c["m"])?, number(&c["d"])?));
        return date.map(make).unwrap_or_else(|| unknown("invalid_date"));
    }
    if let Some(c) = EXPLICIT_MONTH.captures(text) {
        if let (Some(year), Some(month @ 1..=12)) = (year(&c["y"]), number(&c["m"])) {
            return CalendarResolution::Month {
                year,
                month,
                timezone: zone.to_string(),
            };
        }
        return unknown("invalid_month");
    }
    if EXPLICIT_YEAR.is_match(text) {
        return unknown("unresolved_explicit_year");
    }
    let Some(base) = base else {
        return unknown("unknown_or_ambiguous_origin_date");
    };
    if let Some(c) = NEXT_MONTH.captures(text) {
        return next_month(base)
            .and_then(|date| date.with_day(number(&c["d"])?))
            .map(make)
            .unwrap_or_else(|| unknown("invalid_date"));
    }
    if let Some(c) = MONTH_DAY.captures(text) {
        let year = base.year()
            + if text.contains("去年") {
                -1
            } else if text.contains("明年") {
                1
            } else {
                0
            };
        return NaiveDate::from_ymd_opt(
            year,
            number(&c["m"]).unwrap_or(0),
            number(&c["d"]).unwrap_or(0),
        )
        .map(make)
        .unwrap_or_else(|| unknown("invalid_date"));
    }
    if let Some(c) = MONTH.captures(text) {
        let month = number(&c["m"]).unwrap_or(0);
        if !(1..=12).contains(&month) {
            return unknown("invalid_month");
        }
        let year = base.year()
            + if text.contains("去年") {
                -1
            } else if text.contains("明年") {
                1
            } else {
                0
            };
        return CalendarResolution::Month {
            year,
            month,
            timezone: zone.to_string(),
        };
    }
    let offset = if text.contains("后天") {
        Some(2)
    } else if text.contains("明天") || text.contains("明早") {
        Some(1)
    } else if text.contains("今天") || text.contains("今晚") || text.contains("今早") {
        Some(0)
    } else {
        None
    };
    if let Some(offset) = offset {
        return base
            .checked_add_signed(Duration::days(offset))
            .map(make)
            .unwrap_or_else(|| unknown("date_overflow"));
    }
    if text.contains("月底") || text.contains("月末") {
        return next_month(base)
            .and_then(|date| date.pred_opt())
            .map(make)
            .unwrap_or_else(|| unknown("date_overflow"));
    }
    if let Some(position) = text
        .find('周')
        .or_else(|| text.find("星期").map(|x| x + "星".len()))
    {
        let rest = &text[position + "周".len()..];
        let target = rest.chars().next().and_then(|c| match c {
            '一' => Some(0),
            '二' => Some(1),
            '三' => Some(2),
            '四' => Some(3),
            '五' => Some(4),
            '六' => Some(5),
            '日' | '天' => Some(6),
            _ => None,
        });
        if let Some(target) = target {
            let weekday = base.weekday().num_days_from_monday() as i64;
            let week = if text.contains("下周") || text.contains("下星期") {
                7
            } else if text.contains("上周") || text.contains("上星期") {
                -7
            } else {
                0
            };
            if week == 0 && target < weekday && !text.contains("本周") && !text.contains("这周")
            {
                return unknown("ambiguous_past_weekday");
            }
            return base
                .checked_add_signed(Duration::days(week + target - weekday))
                .map(make)
                .unwrap_or_else(|| unknown("date_overflow"));
        }
    }
    unknown("unsupported_expression")
}
