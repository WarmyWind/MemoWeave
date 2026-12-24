use memoweave_domain::calendar::*;
use memoweave_domain::*;
use serde_json::{Value, json};

#[test]
fn interval_endpoint_uncertainty_cannot_invent_a_source_civil_day() {
    let mark = |value: &str, uncertainty_ms| TimeMark {
        utc: value.parse().unwrap(), original_timezone: "Asia/Shanghai".into(), uncertainty_ms,
    };
    let start = mark("2024-03-15T16:00:01Z", 2_000);
    let end = mark("2024-03-16T03:00:00Z", 0);
    assert!(occurrence_day(&OccurrenceTime::Interval { range: TimeRange { start, end } }).is_none());
    let precise = OccurrenceTime::Known { at: mark("2024-03-15T16:30:00Z", 0) };
    assert_eq!(occurrence_day(&precise).unwrap().to_string(), "2024-03-16");
}

#[test]
fn spoken_years_hold_the_literal_year_and_ambiguous_years_never_borrow_the_anchor() {
    let occurred = OccurrenceTime::Known {
        at: TimeMark {
            utc: "2026-11-19T06:00:00Z".parse().unwrap(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        },
    };
    for (phrase, expected) in [
        ("二零二七年二月十八日前", "2027-02-18"),
        (
            "两千零二十七年二月十八日下午三点前",
            "2027-02-18T15:00:00+08:00",
        ),
        ("二〇二七年二月", "2027-02"),
        ("2027年二月", "2027-02"),
        ("明年二月十八日", "2027-02-18"),
    ] {
        assert_eq!(
            resolve_calendar(phrase, &occurred, "Asia/Shanghai").primary_value(),
            json!(expected),
            "{phrase}"
        );
    }
    let unknown = OccurrenceTime::Unknown {
        reason: UnknownTimeReason::NotProvided,
    };
    assert_eq!(
        resolve_calendar("二〇二七年二月十八日", &unknown, "Asia/Shanghai").primary_value(),
        json!("2027-02-18")
    );
    for phrase in [
        "二零七年二月十八日",
        "两千二年二月十八日",
        "12027年二月十八日",
        "一万二千零二十七年二月十八日",
        "二零二七年二月三十一日",
    ] {
        assert_eq!(
            resolve_calendar(phrase, &occurred, "Asia/Shanghai").primary_value(),
            Value::Null,
            "{phrase}"
        );
    }
}

#[test]
fn chinese_clock_digits_preserve_explicit_deadline_precision_instead_of_dropping_the_hour() {
    let anchor = OccurrenceTime::Known {
        at: TimeMark {
            utc: chrono::DateTime::parse_from_rfc3339("2026-11-15T02:00:00Z")
                .unwrap()
                .to_utc(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        },
    };
    for (text, expected) in [
        ("2026年11月18日下午三点前", "2026-11-18T15:00:00+08:00"),
        ("2026年11月18日下午二点前", "2026-11-18T14:00:00+08:00"),
        ("2026年11月18日十五点三十分", "2026-11-18T15:30:00+08:00"),
        ("2026年11月18日下午三点半", "2026-11-18T15:30:00+08:00"),
        ("2026年11月18日下午两点", "2026-11-18T14:00:00+08:00"),
        ("2026-11-18 15:30", "2026-11-18T15:30:00+08:00"),
        ("下周三15点", "2026-11-18T15:00:00+08:00"),
    ] {
        assert_eq!(
            resolve_calendar(text, &anchor, "Asia/Shanghai").primary_value(),
            json!(expected),
            "{text}"
        );
    }
    for text in [
        "2026年11月18日下午一两点",
        "2026年11月18日下午十一二点",
        "2026年11月18日二十四点",
        "2026年11月18日十五点六十分",
        "2026年11月18日三点十五分半",
    ] {
        assert!(
            matches!(
                resolve_calendar(text, &anchor, "Asia/Shanghai"),
                CalendarResolution::Unknown { .. }
            ),
            "{text}"
        );
    }
}
#[test]
fn twenty_two_independent_date_fixtures_use_occurrence_instead_of_receipt() {
    let fixtures: Vec<Value> = serde_json::from_str(include_str!(
        "../../../evals/fixtures/lighthouse/date-cases.json"
    ))
    .unwrap();
    assert!(fixtures.len() >= 22);
    for fixture in fixtures {
        let zone = fixture["timezone"].as_str().unwrap();
        let occurred = fixture["occurred_at"]
            .as_str()
            .map(|value| OccurrenceTime::Known {
                at: TimeMark {
                    utc: chrono::DateTime::parse_from_rfc3339(value)
                        .unwrap()
                        .to_utc(),
                    original_timezone: zone.into(),
                    uncertainty_ms: 0,
                },
            })
            .unwrap_or(OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            });
        let actual = resolve_calendar(fixture["phrase"].as_str().unwrap(), &occurred, zone);
        assert_eq!(
            actual.primary_value(),
            fixture["expected"],
            "{}: {actual:?}",
            fixture["id"]
        );
    }
}
#[test]
fn dst_ambiguity_clock_uncertainty_and_negated_dates_remain_unresolved() {
    let known = |utc: &str, zone: &str, uncertainty_ms| OccurrenceTime::Known {
        at: TimeMark {
            utc: chrono::DateTime::parse_from_rfc3339(utc).unwrap().to_utc(),
            original_timezone: zone.into(),
            uncertainty_ms,
        },
    };
    let fold = known("2026-11-01T05:30:00Z", "America/New_York", 0);
    assert!(
        matches!(resolve_calendar("今天1点30",&fold,"Asia/Shanghai"),CalendarResolution::Unknown {reason} if reason=="ambiguous_local_time")
    );
    let gap = known("2026-03-08T05:30:00Z", "America/New_York", 0);
    assert!(
        matches!(resolve_calendar("今天2点30",&gap,"Asia/Shanghai"),CalendarResolution::Unknown {reason} if reason=="nonexistent_local_time")
    );
    let uncertain = known("2026-10-31T15:59:59Z", "Asia/Shanghai", 2000);
    assert_eq!(
        resolve_calendar("明天", &uncertain, "Asia/Shanghai").primary_value(),
        Value::Null
    );
    let day = known("2026-10-05T01:00:00Z", "Asia/Shanghai", 0);
    assert_eq!(
        resolve_calendar("不是明天", &day, "Asia/Shanghai").primary_value(),
        Value::Null
    );
    assert_eq!(
        resolve_calendar("今天下午5点前", &day, "Asia/Shanghai").primary_value(),
        json!("2026-10-05T17:00:00+08:00")
    );
}
