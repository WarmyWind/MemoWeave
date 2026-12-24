//! Literal civil-date cues for evidence lookup and display. A cue dates the
//! wording in a quote, preserving the quote's attribution and modality.
use super::{DATE, EXPLICIT_MONTH, number, year};
use chrono::{Datelike, Days, Months, NaiveDate};
use regex::{Captures, Match, Regex};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayWindow {
    pub start: NaiveDate,
    pub end: NaiveDate,
}

impl DayWindow {
    pub fn day(date: NaiveDate) -> Self {
        Self {
            start: date,
            end: date,
        }
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.start <= other.end && other.start <= self.end
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CalendarMention {
    pub expression: String,
    pub start_char: u32,
    pub end_char: u32,
    pub window: DayWindow,
    /// Calendar-week and rolling-week readings when the wording allows either.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub possible_windows: Option<[DayWindow; 2]>,
    /// Present only when the expression was interpreted from the source day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor_day: Option<NaiveDate>,
    /// The window estimates the start of an explicitly ongoing duration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_start: Option<bool>,
}

const MONTH: &str = r"jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|jun(?:e)?|jul(?:y)?|aug(?:ust)?|sep(?:t(?:ember)?)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?";
static NAMED_DATES: LazyLock<[Regex; 3]> = LazyLock::new(|| {
    [
        Regex::new(&format!(r"(?i)\b(?P<m>{MONTH})\.?\s+(?P<d>[0-9]{{1,2}})(?:st|nd|rd|th)?(?:\s*,\s*|\s+)(?P<y>[0-9]{{4}})\b")).unwrap(),
        Regex::new(&format!(r"(?i)\b(?P<d>[0-9]{{1,2}})(?:st|nd|rd|th)?\s+(?P<m>{MONTH})\.?(?:\s*,\s*|\s+)(?P<y>[0-9]{{4}})\b")).unwrap(),
        Regex::new(&format!(r"(?i)\b(?P<m>{MONTH})\.?(?:\s*,\s*|\s+)(?P<y>[0-9]{{4}})\b")).unwrap(),
    ]
});
static ISO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<y>[0-9]{4})-(?P<m>[0-9]+)(?:-(?P<d>[0-9]+))?(?P<extra>(?:-[0-9]+)+)?").unwrap()
});
static YEARS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        Regex::new(r"(?i)\b(?:in|during|throughout|the year|before|after|by|since|as of|until)\s+(?P<y>[0-9]{4})\b").unwrap(),
        Regex::new(r"(?P<y>[0-9零〇一二三四五六七八九]{4})年").unwrap(),
    ]
});
static RELATIVE_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:(?P<day>day before yesterday|day after tomorrow|yesterday|today|tomorrow|last night)|(?P<which>last|previous|this|next)\s+(?P<unit>weekend|week|month|year|monday|tuesday|wednesday|thursday|friday|saturday|sunday))\b").unwrap()
});
static RELATIVE_HAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?P<day>大前天|大后天|前天|昨天|昨晚|今天|今晚|明天|明早|后天)|(?P<which>上上|下下|上|本|这|下)(?:个)?(?P<unit>星期|周|月)(?P<weekday>[一二三四五六日天])?|(?P<year>去年|今年|明年)").unwrap()
});
static OFFSET_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?P<n>[0-9]{1,3}|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|a|an)\s+(?P<unit>days?|weeks?|months?|years?)\s+(?P<dir>ago|from now)\b").unwrap()
});
static OFFSET_HAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?P<n>[0-9零〇一二两三四五六七八九十]+)\s*(?P<unit>天|周|星期|个月|年)(?P<dir>前|后)",
    )
    .unwrap()
});
static ONGOING_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bfor\s+(?:(?:about|around|roughly|approximately)\s+)?(?P<n>[0-9]{1,3}|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|a|an)\s+(?P<unit>days?|weeks?|months?|years?)\s+(?:now|so far|to date)\b").unwrap()
});
static ONGOING_HAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:至今|到现在(?:已经)?)(?:大约|约)?(?P<n>[0-9零〇一二两三四五六七八九十]+)\s*(?P<unit>天|周|星期|个月|年)").unwrap()
});

fn civil(year: i32, month: u32, day: Option<u32>) -> Option<DayWindow> {
    let start = NaiveDate::from_ymd_opt(year, month, day.unwrap_or(1))?;
    let end = if day.is_some() {
        start
    } else {
        start.checked_add_months(Months::new(1))?.pred_opt()?
    };
    Some(DayWindow { start, end })
}

fn full_year(year: i32) -> Option<DayWindow> {
    Some(DayWindow {
        start: NaiveDate::from_ymd_opt(year, 1, 1)?,
        end: NaiveDate::from_ymd_opt(year, 12, 31)?,
    })
}

fn month_name(name: &str) -> Option<u32> {
    let short = name.get(..3)?.to_ascii_lowercase();
    [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|m| *m == short)
    .map(|i| i as u32 + 1)
}

fn day_shift(base: NaiveDate, offset: i64) -> Option<NaiveDate> {
    if offset < 0 {
        base.checked_sub_days(Days::new(offset.unsigned_abs()))
    } else {
        base.checked_add_days(Days::new(offset as u64))
    }
}

fn month_shift(base: NaiveDate, offset: i64) -> Option<NaiveDate> {
    let months = Months::new(offset.unsigned_abs().try_into().ok()?);
    if offset < 0 {
        base.checked_sub_months(months)
    } else {
        base.checked_add_months(months)
    }
}

fn week(base: NaiveDate, offset: i64, first: i64, last: i64) -> Option<DayWindow> {
    let monday = day_shift(
        base,
        7 * offset - i64::from(base.weekday().num_days_from_monday()),
    )?;
    Some(DayWindow {
        start: day_shift(monday, first)?,
        end: day_shift(monday, last)?,
    })
}

fn alternate_week(
    expression: &str,
    anchor: Option<NaiveDate>,
    primary: DayWindow,
) -> Option<DayWindow> {
    let mut words = expression.split_ascii_whitespace();
    let previous = words.next()?;
    if !(previous.eq_ignore_ascii_case("last") || previous.eq_ignore_ascii_case("previous"))
        || !words.next()?.eq_ignore_ascii_case("week")
        || words.next().is_some()
    {
        return None;
    }
    let day = anchor?;
    let rolling = DayWindow {
        start: day_shift(day, -7)?,
        end: day.pred_opt()?,
    };
    (rolling != primary).then_some(rolling)
}

fn english_relative(c: &Captures<'_>, base: NaiveDate) -> Option<DayWindow> {
    if let Some(day) = c.name("day") {
        let offset = match day.as_str().to_ascii_lowercase().as_str() {
            "day before yesterday" => -2,
            "yesterday" | "last night" => -1,
            "today" => 0,
            "tomorrow" => 1,
            _ => 2,
        };
        return day_shift(base, offset).map(DayWindow::day);
    }
    let offset = match c["which"].to_ascii_lowercase().as_str() {
        "last" | "previous" => -1,
        "next" => 1,
        _ => 0,
    };
    let unit = c["unit"].to_ascii_lowercase();
    match unit.as_str() {
        "week" => week(base, offset, 0, 6),
        "weekend" => week(base, offset, 5, 6),
        "month" => {
            month_shift(base, offset).and_then(|month| civil(month.year(), month.month(), None))
        }
        "year" => full_year(base.year().checked_add(offset as i32)?),
        day => {
            let d = [
                "monday",
                "tuesday",
                "wednesday",
                "thursday",
                "friday",
                "saturday",
                "sunday",
            ]
            .iter()
            .position(|s| *s == day)? as i64;
            if offset < 0 {
                let elapsed = (i64::from(base.weekday().num_days_from_monday()) - d).rem_euclid(7);
                day_shift(base, -(if elapsed == 0 { 7 } else { elapsed })).map(DayWindow::day)
            } else {
                week(base, offset, d, d)
            }
        }
    }
}

fn han_relative(c: &Captures<'_>, base: NaiveDate) -> Option<DayWindow> {
    if let Some(day) = c.name("day") {
        let offset = match day.as_str() {
            "大前天" => -3,
            "前天" => -2,
            "昨天" | "昨晚" => -1,
            "今天" | "今晚" => 0,
            "明天" | "明早" => 1,
            "后天" => 2,
            _ => 3,
        };
        return day_shift(base, offset).map(DayWindow::day);
    }
    if let Some(y) = c.name("year") {
        let offset = match y.as_str() {
            "去年" => -1,
            "明年" => 1,
            _ => 0,
        };
        return full_year(base.year().checked_add(offset)?);
    }
    let offset = match &c["which"] {
        "上上" => -2,
        "上" => -1,
        "下" => 1,
        "下下" => 2,
        _ => 0,
    };
    if &c["unit"] == "月" {
        return month_shift(base, offset)
            .and_then(|month| civil(month.year(), month.month(), None));
    }
    match c.name("weekday") {
        None => week(base, offset, 0, 6),
        Some(d) => {
            let d = match d.as_str() {
                "日" | "天" => 6,
                other => i64::from(number(other)?).checked_sub(1)?,
            };
            week(base, offset, d, d)
        }
    }
}

fn count(text: &str) -> Option<u32> {
    number(text).or_else(|| {
        if matches!(text, "a" | "an") {
            return Some(1);
        }
        [
            "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
            "eleven", "twelve",
        ]
        .iter()
        .position(|word| *word == text)
        .map(|i| i as u32 + 1)
    })
}

fn offset_range(c: &Captures<'_>, base: NaiveDate) -> Option<DayWindow> {
    let value = i64::from(count(&c["n"].to_ascii_lowercase())?);
    let offset = match c
        .name("dir")
        .map(|dir| dir.as_str().to_ascii_lowercase())
        .as_deref()
    {
        Some("from now" | "后") => value,
        _ => -value,
    };
    // Months and years in natural relative speech are calendar periods.
    match c["unit"].to_ascii_lowercase().trim_end_matches('s') {
        "day" | "天" if value <= 366 => day_shift(base, offset).map(DayWindow::day),
        "week" | "周" | "星期" if value <= 104 => {
            let day = day_shift(base, offset * 7)?;
            week(day, 0, 0, 6)
        }
        "month" | "个月" if value <= 24 => {
            let month = month_shift(base, offset)?;
            civil(month.year(), month.month(), None)
        }
        "year" | "年" if value <= 10 => full_year(base.year().checked_add(offset as i32)?),
        _ => None,
    }
}

/// Read bounded, non-overlapping expressions from the exact quoted text.
/// A caller supplies a day derived from original occurrence when available.
pub fn calendar_mentions(text: &str, anchor: Option<NaiveDate>) -> Vec<CalendarMention> {
    let text = &text[..text.char_indices().nth(4096).map_or(text.len(), |(i, _)| i)];
    let mut spans = Vec::new();
    let mut add = |at: Match<'_>, window: Option<DayWindow>, anchor_day, duration_start| {
        spans.push((at.start(), at.end(), window, anchor_day, duration_start));
    };
    for re in [&*DATE, &*EXPLICIT_MONTH, &*ISO]
        .into_iter()
        .chain(NAMED_DATES.iter())
    {
        let is_iso = std::ptr::eq(re, &*ISO);
        for c in re.captures_iter(text) {
            let at = c.get(0).unwrap();
            if is_iso
                && text[..at.start()]
                    .chars()
                    .next_back()
                    .is_some_and(|ch| ch.is_ascii_alphanumeric())
            {
                continue;
            }
            let date = (|| {
                if c.name("extra").is_some() {
                    return None;
                }
                let raw_m = &c["m"];
                if raw_m.bytes().all(|b| b.is_ascii_digit()) && raw_m.len() > 2 {
                    return None;
                }
                let year = year(&c["y"])?;
                let month = number(raw_m).or_else(|| month_name(raw_m))?;
                let day = match c.name("d") {
                    Some(d) => {
                        let raw_d = d.as_str();
                        if raw_d.bytes().all(|b| b.is_ascii_digit()) && raw_d.len() > 2 {
                            return None;
                        }
                        Some(number(raw_d)?)
                    }
                    None => None,
                };
                civil(year, month, day)
            })();
            add(at, date, None, false);
        }
    }
    for re in YEARS.iter() {
        for c in re.captures_iter(text) {
            let at = c.name("y").unwrap();
            if text[..at.start()]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_digit() || "零〇一二三四五六七八九".contains(ch))
            {
                continue;
            }
            add(at, year(at.as_str()).and_then(full_year), None, false);
        }
    }
    if let Some(base) = anchor {
        for c in RELATIVE_EN.captures_iter(text) {
            add(
                c.get(0).unwrap(),
                english_relative(&c, base),
                Some(base),
                false,
            );
        }
        for c in RELATIVE_HAN.captures_iter(text) {
            add(c.get(0).unwrap(), han_relative(&c, base), Some(base), false);
        }
        for re in [&*OFFSET_EN, &*OFFSET_HAN] {
            for c in re.captures_iter(text) {
                add(c.get(0).unwrap(), offset_range(&c, base), Some(base), false);
            }
        }
        for re in [&*ONGOING_EN, &*ONGOING_HAN] {
            for c in re.captures_iter(text) {
                add(c.get(0).unwrap(), offset_range(&c, base), Some(base), true);
            }
        }
    }
    // Prefer a full date over overlapping month/year components.
    spans.sort_unstable_by_key(|(start, end, ..)| (*start, std::cmp::Reverse(*end)));
    let mut mentions = Vec::new();
    let mut previous_end = 0;
    for (start, end, window, anchor_day, duration_start) in spans {
        if start < previous_end {
            continue;
        }
        previous_end = end;
        let Some(window) = window else {
            continue;
        };
        let expression = &text[start..end];
        let possible_windows =
            alternate_week(expression, anchor_day, window).map(|other| [window, other]);
        let bounds = possible_windows.map_or(window, |[first, second]| DayWindow {
            start: first.start.min(second.start),
            end: first.end.max(second.end),
        });
        mentions.push(CalendarMention {
            expression: expression.to_owned(),
            start_char: text[..start].chars().count() as u32,
            end_char: text[..end].chars().count() as u32,
            window: bounds,
            possible_windows,
            anchor_day,
            duration_start: duration_start.then_some(true),
        });
        if mentions.len() == 12 {
            break;
        }
    }
    mentions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn cues_resolve_bilingual_dates_and_keep_literal_positions_at_year_boundary() {
        let text =
            "✅ 昨天收到了，所以说明 last week。正式日期 July 11, 2022，二〇二三年八月是存档。";
        let cues = calendar_mentions(text, Some(day("2024-01-01")));
        assert_eq!(cues.len(), 4);
        assert_eq!(cues[0].window, DayWindow::day(day("2023-12-31")));
        assert_eq!(
            cues[1].window,
            DayWindow {
                start: day("2023-12-25"),
                end: day("2023-12-31")
            }
        );
        assert_eq!(cues[2].window, DayWindow::day(day("2022-07-11")));
        assert_eq!(cues[3].window.end, day("2023-08-31"));
        for cue in cues {
            assert_eq!(
                text.chars()
                    .skip(cue.start_char as usize)
                    .take((cue.end_char - cue.start_char) as usize)
                    .collect::<String>(),
                cue.expression
            );
        }
    }

    #[test]
    fn cues_leave_unanchored_relative_phrases_and_non_calendar_values_unresolved() {
        assert!(calendar_mentions("上个月、昨天、three days ago，报价82400元。", None).is_empty());
        let cues = calendar_mentions(
            "last Sunday; 2 months ago; 2024-03-17",
            Some(day("2024-03-18")),
        );
        assert_eq!(cues[0].window, DayWindow::day(day("2024-03-17")));
        assert_eq!(
            cues[1].window,
            DayWindow {
                start: day("2024-01-01"),
                end: day("2024-01-31")
            }
        );
        assert_eq!(cues[2].anchor_day, None);
        assert!(calendar_mentions("2024年2月30日、31 February 2024", None).is_empty());
    }

    #[test]
    fn ongoing_durations_estimate_a_start_window_without_claiming_an_exact_day() {
        let base = Some(day("2023-12-06"));
        for quote in [
            "I've trained for about four months now.",
            "练习持续至今约四个月。",
        ] {
            let cues = calendar_mentions(quote, base);
            assert_eq!(cues.len(), 1);
            assert_eq!(cues[0].duration_start, Some(true));
            assert_eq!(
                cues[0].window,
                DayWindow {
                    start: day("2023-08-01"),
                    end: day("2023-08-31")
                }
            );
        }
        assert!(calendar_mentions("We plan to train for four months.", base).is_empty());
    }

    #[test]
    fn ambiguous_last_week_keeps_both_readings_and_the_statement_day() {
        let base = day("2023-04-02");
        let cues = calendar_mentions("I graduated last week.", Some(base));
        let cue = &cues[0];
        let [calendar, rolling] = cue.possible_windows.unwrap();
        assert_eq!(calendar.start, day("2023-03-20"));
        assert_eq!(calendar.end, day("2023-03-26"));
        assert_eq!(rolling.start, day("2023-03-26"));
        assert_eq!(rolling.end, day("2023-04-01"));
        assert_eq!(
            cue.window,
            DayWindow {
                start: calendar.start,
                end: rolling.end
            }
        );
        assert_eq!(cue.anchor_day, Some(base));
    }

    #[test]
    fn iso_and_year_cues_reject_serial_codes_invalid_days_and_long_digit_runs() {
        for bogus in [
            "SN-2024-12-001",
            "工单SN-2024-12-001已归档",
            "2024-12-99",
            "2024-12-24-001",
            "12024年",
            "编号12024年汇报",
            "12024-12-24",
            "2024-123",
        ] {
            assert!(
                calendar_mentions(bogus, None).is_empty(),
                "expected no bogus date window for {bogus:?}, got {:?}",
                calendar_mentions(bogus, None)
            );
        }

        let ym = calendar_mentions("归档周期 2024-12 汇总", None);
        assert_eq!(ym.len(), 1);
        assert_eq!(ym[0].expression, "2024-12");
        assert_eq!(
            ym[0].window,
            DayWindow {
                start: day("2024-12-01"),
                end: day("2024-12-31"),
            }
        );

        let ymd = calendar_mentions("发布日期 2024-12-24 定稿", None);
        assert_eq!(ymd.len(), 1);
        assert_eq!(ymd[0].expression, "2024-12-24");
        assert_eq!(ymd[0].window, DayWindow::day(day("2024-12-24")));

        let yr = calendar_mentions("2024年总结", None);
        assert_eq!(yr.len(), 1);
        assert_eq!(yr[0].expression, "2024");
        assert_eq!(
            yr[0].window,
            DayWindow {
                start: day("2024-01-01"),
                end: day("2024-12-31"),
            }
        );
    }
}
