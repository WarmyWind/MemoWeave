//! Date constraints guide evidence selection within the authorized recall scope.
use chrono::{Days, NaiveDate};
use memoweave_domain::calendar::mentions::{CalendarMention, DayWindow, calendar_mentions};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TemporalIntent {
    EventDate,
    InPeriod,
    StateAt,
    Duration,
    Order,
    Ordinary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DateConstraint {
    Within,
    Before,
    Through,
    After,
    Since,
}

#[derive(Debug, Serialize)]
pub struct TemporalQuery {
    pub intent: TemporalIntent,
    constraint: DateConstraint,
    windows: Vec<DayWindow>,
}

impl TemporalQuery {
    pub fn new(question: &str, question_day: Option<NaiveDate>) -> Self {
        let lower = question.to_ascii_lowercase();
        let english = lower
            .split(|c: char| !c.is_ascii_alphabetic())
            .collect::<Vec<_>>();
        let cues = calendar_mentions(question, question_day);
        let constraint = cues
            .first()
            .map_or(DateConstraint::Within, |cue| date_constraint(&lower, cue));
        let contains = |terms: &[&str]| terms.iter().any(|term| lower.contains(term));
        let intent = if contains(&[
            "how long",
            "how many days",
            "how many months",
            "how many years",
            "how much time",
            "how many weeks",
            "多久",
            "多长时间",
            "相隔",
        ]) {
            TemporalIntent::Duration
        } else if contains(&["as of ", "截至", "截止到", "到那时"]) {
            TemporalIntent::StateAt
        } else if contains(&[
            "which happened first",
            "which came first",
            "before or after",
            "先后",
            "哪个先",
            "哪个更早",
        ]) {
            TemporalIntent::Order
        } else if english.contains(&"when")
            || contains(&[
                "what date",
                "what day",
                "what year",
                "which month",
                "what month",
                "which year",
                "何时",
                "哪天",
                "几号",
                "哪年",
                "几月",
                "什么时候",
                "最早",
                "最近一次",
            ])
        {
            TemporalIntent::EventDate
        } else if !cues.is_empty() {
            TemporalIntent::InPeriod
        } else {
            TemporalIntent::Ordinary
        };
        let mut windows = Vec::new();
        if constraint == DateConstraint::Within
            && let Some(window) = joined_window(&lower, &cues)
        {
            windows.push(window);
        } else {
            for cue in cues {
                if !windows.contains(&cue.window) {
                    windows.push(cue.window);
                }
            }
        }
        Self {
            intent,
            constraint,
            windows,
        }
    }

    pub fn active(&self) -> bool {
        self.intent != TemporalIntent::Ordinary
    }

    pub fn lookup_windows(&self) -> impl Iterator<Item = DayWindow> + '_ {
        self.windows
            .iter()
            .copied()
            .filter_map(|window| {
                let dates = Days::new(30);
                let toward = |end: NaiveDate| {
                    Some(DayWindow {
                        start: end.checked_sub_days(dates)?,
                        end,
                    })
                };
                let from = |start: NaiveDate| {
                    Some(DayWindow {
                        start,
                        end: start.checked_add_days(dates)?,
                    })
                };
                match self.constraint {
                    DateConstraint::Within => {
                        ((window.end - window.start).num_days() <= 30).then_some(window)
                    }
                    DateConstraint::Before => toward(window.start.pred_opt()?),
                    DateConstraint::Through => toward(window.end),
                    DateConstraint::After => from(window.end.succ_opt()?),
                    DateConstraint::Since => from(window.start),
                }
            })
            .take(2)
    }

    fn matches(&self, candidate: DayWindow) -> bool {
        self.windows.is_empty()
            || self.windows.iter().any(|target| match self.constraint {
                DateConstraint::Within => candidate.overlaps(*target),
                DateConstraint::Before => candidate.end < target.start,
                DateConstraint::Through => candidate.end <= target.end,
                DateConstraint::After => candidate.start > target.end,
                DateConstraint::Since => candidate.start >= target.start,
            })
    }

    pub(crate) fn evidence_score(
        &self,
        text: &str,
        day: Option<NaiveDate>,
        matches_event: impl Fn(&str) -> bool,
    ) -> f64 {
        if !self.active() {
            return 0.;
        }
        let mut score: f64 = if day.is_some_and(|day| self.matches(DayWindow::day(day))) {
            if self.windows.is_empty() { 0.20 } else { 0.60 }
        } else {
            0.
        };
        for cue in calendar_mentions(text, day) {
            if !self.matches(cue.window) {
                continue;
            }
            let same_clause = matches_event(quote_clause(text, &cue));
            let signal =
                if self.intent == TemporalIntent::Duration && cue.duration_start == Some(true) {
                    1.0
                } else if self.windows.is_empty() {
                    if cue.window.start == cue.window.end {
                        0.72
                    } else {
                        0.60
                    }
                } else {
                    1.0
                };
            score = score.max(signal * if same_clause { 1.0 } else { 0.42 });
        }
        score
    }
}

fn byte_at(text: &str, char_offset: u32) -> usize {
    text.char_indices()
        .nth(char_offset as usize)
        .map_or(text.len(), |(index, _)| index)
}

fn date_constraint(question: &str, cue: &CalendarMention) -> DateConstraint {
    let before = question[..byte_at(question, cue.start_char)].trim_end();
    let after = question[byte_at(question, cue.end_char)..].trim_start();
    let suffix = |term: &str| {
        before.strip_suffix(term).is_some_and(|prefix| {
            prefix
                .chars()
                .last()
                .is_none_or(|ch| !ch.is_ascii_alphabetic())
        })
    };
    if suffix("as of")
        || suffix("no later than")
        || suffix("by")
        || after.starts_with("之前含")
        || before.ends_with("截至")
    {
        DateConstraint::Through
    } else if suffix("before") || ["以前", "之前"].iter().any(|word| after.starts_with(word)) {
        DateConstraint::Before
    } else if suffix("since") || after.starts_with("起") {
        DateConstraint::Since
    } else if suffix("after") || ["之后", "以后"].iter().any(|word| after.starts_with(word)) {
        DateConstraint::After
    } else {
        DateConstraint::Within
    }
}

fn joined_window(question: &str, cues: &[CalendarMention]) -> Option<DayWindow> {
    let [first, last] = cues else {
        return None;
    };
    let prefix = question[..byte_at(question, first.start_char)].trim_end();
    let connector =
        question[byte_at(question, first.end_char)..byte_at(question, last.start_char)].trim();
    let joins = matches!(
        connector,
        "to" | "through" | "until" | "–" | "—" | "至" | "到"
    ) || (connector == "and" && prefix.ends_with("between"));
    (joins && first.window.start <= last.window.end).then_some(DayWindow {
        start: first.window.start,
        end: last.window.end,
    })
}

fn quote_clause<'a>(text: &'a str, cue: &CalendarMention) -> &'a str {
    let start = byte_at(text, cue.start_char);
    let end = byte_at(text, cue.end_char);
    let boundary = ['\n', '.', '!', '?', '。', '！', '？', ';', '；'];
    let left = text[..start]
        .rfind(boundary)
        .map_or(0, |i| i + text[i..].chars().next().unwrap().len_utf8());
    let right = text[end..].find(boundary).map_or(text.len(), |i| end + i);
    &text[left..right]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_day_is_weaker_than_a_reported_date_and_open_dates_keep_topic_recall() {
        let query = TemporalQuery::new("Who approved the quote on March 16, 2024?", None);
        let next_day = "2024-03-17".parse().unwrap();
        let same_day = "2024-03-16".parse().unwrap();
        assert_eq!(
            query.evidence_score("She approved it yesterday.", Some(next_day), |_| true),
            1.
        );
        assert_eq!(
            query.evidence_score("She discussed the quote.", Some(same_day), |_| true),
            0.60
        );
        assert_eq!(
            query.evidence_score("She approved it yesterday.", None, |_| true),
            0.
        );
        assert!(!TemporalQuery::new("Who approved the quote?", None).active());
    }

    #[test]
    fn directional_query_checks_the_event_date_and_retains_later_reports() {
        let query = TemporalQuery::new("What did she approve before March 16, 2024?", None);
        let day = Some("2024-03-20".parse().unwrap());
        let clauses = |text: &str| text.contains("approved");
        assert_eq!(
            query.evidence_score("She approved the cost on March 15, 2024.", day, clauses),
            1.
        );
        assert_eq!(
            query.evidence_score(
                "March 15, 2024 was a holiday. She approved the cost on March 16, 2024.",
                day,
                clauses
            ),
            0.42
        );
        assert_eq!(
            query.lookup_windows().next().unwrap().end,
            "2024-03-15".parse().unwrap()
        );
        let other = TemporalQuery::new("2024年3月16日之后发生了什么？", None);
        assert_eq!(
            other.lookup_windows().next().unwrap().start,
            "2024-03-17".parse().unwrap()
        );
    }
}
