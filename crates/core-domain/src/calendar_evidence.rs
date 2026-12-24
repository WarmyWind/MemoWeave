//! Verify a temporal reading against a literal excerpt before doing calendar arithmetic.
use super::mentions::{DayWindow, calendar_mentions};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeBasis {
    Literal,
    SourceDay,
    ReportedBy,
    Unresolved,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct BoundTime {
    pub quote_start_char: u32,
    pub quote_end_char: u32,
    pub source_day: Option<NaiveDate>,
    pub basis: TimeBasis,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<DayWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub possible_windows: Option<[DayWindow; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_start: Option<bool>,
}

/// The caller selects the event wording and its basis. Only a date expression in
/// that exact wording can yield an event window. A report day records when the
/// statement was made or an upper bound, depending on the caller's reading.
pub fn bind_time(
    excerpt: &str,
    quote: &str,
    expression: &str,
    basis: TimeBasis,
    source_day: Option<NaiveDate>,
) -> Option<BoundTime> {
    if quote.trim().is_empty() || quote.chars().count() > 600 || quote.contains(['\r', '\n']) {
        return None;
    }
    let start = excerpt.find(quote)?;
    let start_char = u32::try_from(excerpt[..start].chars().count()).ok()?;
    let end_char = start_char.checked_add(u32::try_from(quote.chars().count()).ok()?)?;
    let mut binding = BoundTime {
        quote_start_char: start_char,
        quote_end_char: end_char,
        source_day,
        basis,
        window: None,
        possible_windows: None,
        estimated_start: None,
    };
    if basis == TimeBasis::Literal {
        if expression.trim().is_empty() || !quote.contains(expression) {
            return None;
        }
        if let Some(cue) = calendar_mentions(quote, source_day)
            .into_iter()
            .find(|cue| cue.expression == expression)
        {
            binding.window = Some(cue.window);
            binding.possible_windows = cue.possible_windows;
            binding.estimated_start = cue.duration_start;
        } else {
            binding.basis = TimeBasis::Unresolved;
        }
    } else if !expression.is_empty() {
        return None;
    } else if source_day.is_none() && matches!(basis, TimeBasis::SourceDay | TimeBasis::ReportedBy)
    {
        binding.basis = TimeBasis::Unresolved;
    }
    Some(binding)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ElapsedDays {
    pub min_days: i64,
    pub max_days: i64,
}

/// Civil-day difference for two valid windows with established order.
pub fn elapsed_days(start: DayWindow, end: DayWindow) -> Option<ElapsedDays> {
    if start.start > start.end || end.start > end.end || start.end > end.start {
        return None;
    }
    Some(ElapsedDays {
        min_days: (end.start - start.end).num_days(),
        max_days: (end.end - start.start).num_days(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporal_binding_requires_the_date_inside_the_exact_event_quote() {
        let day = "2023-12-06".parse().unwrap();
        let excerpt = "问: 练小提琴多久了？\n答: 我练钢琴 for four months now.";
        assert!(
            bind_time(
                excerpt,
                "练小提琴多久",
                "for four months now",
                TimeBasis::Literal,
                Some(day)
            )
            .is_none()
        );
        let literal = bind_time(
            excerpt,
            "我练钢琴 for four months now.",
            "for four months now",
            TimeBasis::Literal,
            Some(day),
        )
        .unwrap();
        assert_eq!(literal.window.unwrap().start, "2023-08-01".parse().unwrap());
        assert_eq!(literal.estimated_start, Some(true));
        assert_eq!(
            literal.quote_start_char as usize,
            "问: 练小提琴多久了？\n答: ".chars().count()
        );
        let report = bind_time(
            excerpt,
            "练小提琴多久",
            "",
            TimeBasis::ReportedBy,
            Some(day),
        )
        .unwrap();
        assert_eq!(report.source_day, Some(day));
        assert!(report.window.is_none());
    }

    #[test]
    fn elapsed_days_retains_uncertainty_and_requires_chronological_endpoints() {
        let early = DayWindow {
            start: "2024-02-28".parse().unwrap(),
            end: "2024-02-29".parse().unwrap(),
        };
        let late = DayWindow::day("2024-03-02".parse().unwrap());
        assert_eq!(
            elapsed_days(early, late),
            Some(ElapsedDays {
                min_days: 2,
                max_days: 3
            })
        );
        assert_eq!(elapsed_days(late, early), None);
        assert_eq!(elapsed_days(early, early), None);
    }
}
