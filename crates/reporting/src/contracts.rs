use chrono::{Datelike, LocalResult, NaiveDate, TimeZone};
use chrono_tz::Tz;
use memoweave_domain::*;
use memoweave_retrieval::{ContextGap, SelectedEvidence};
use memoweave_understanding::{Contribution, EvidenceLevel, WorkStage};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReportSpec {
    pub schema_version: u32,
    pub report_id: RunId,
    pub question_id: RunId,
    pub project: Option<EntityId>,
    /// Half-open business period, independent of knowledge cutoff and import time.
    pub period: TimeRange,
    pub timezone: String,
    pub business_as_of: TimeMark,
    pub knowledge_as_of: TimeMark,
    pub audience: Option<EntityId>,
    pub instruction: String,
}
impl ReportSpec {
    pub fn previous_month(query_time: &TimeMark) -> Result<TimeRange, ReportingError> {
        let zone = Self::report_zone(query_time)?;
        let date = query_time.utc.with_timezone(&zone).date_naive();
        let end =
            NaiveDate::from_ymd_opt(date.year(), date.month(), 1).ok_or(ReportingError::Invalid)?;
        let (year, month) = if date.month() == 1 {
            (date.year() - 1, 12)
        } else {
            (date.year(), date.month() - 1)
        };
        let start = NaiveDate::from_ymd_opt(year, month, 1).ok_or(ReportingError::Invalid)?;
        Self::at_dates(zone, start, end)
    }

    /// The form selects inclusive local dates. The fact engine reads a half-open interval.
    pub fn for_dates(
        query_time: &TimeMark,
        start: NaiveDate,
        last: NaiveDate,
    ) -> Result<TimeRange, ReportingError> {
        let zone = Self::report_zone(query_time)?;
        let today = query_time.utc.with_timezone(&zone).date_naive();
        if last < start || last > today {
            return Err(ReportingError::Invalid);
        }
        Self::at_dates(zone, start, last.succ_opt().ok_or(ReportingError::Invalid)?)
    }

    fn report_zone(query_time: &TimeMark) -> Result<Tz, ReportingError> {
        query_time.validate().map_err(|_| ReportingError::Invalid)?;
        query_time.original_timezone.parse().map_err(|_| ReportingError::Invalid)
    }

    fn at_dates(zone: Tz, start: NaiveDate, end: NaiveDate) -> Result<TimeRange, ReportingError> {
        let midnight = |date: NaiveDate| {
            let local = date.and_hms_opt(0, 0, 0).ok_or(ReportingError::Invalid)?;
            match zone.from_local_datetime(&local) {
                LocalResult::Single(utc) => Ok(TimeMark {
                    utc: utc.to_utc(),
                    original_timezone: zone.to_string(),
                    uncertainty_ms: 0,
                }),
                _ => Err(ReportingError::AmbiguousPeriod),
            }
        };
        Ok(TimeRange {
            start: midnight(start)?,
            end: midnight(end)?,
        })
    }
    pub fn in_period(&self, occurred: &TimeMark) -> bool {
        self.period.start.utc <= occurred.utc && occurred.utc < self.period.end.utc
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReportFact {
    pub id: EntityId,
    pub revision: RevisionRef,
    pub description: String,
    pub occurred: OccurrenceTime,
    pub known_at: TimeMark,
    pub stage: WorkStage,
    pub level: EvidenceLevel,
    pub contribution: Contribution,
    pub evidence: Vec<SelectedEvidence>,
    pub canonical_group: String,
    pub after_period_progress: bool,
    pub late_recorded: bool,
    pub uncertain: Vec<String>,
}
impl ReportFact {
    pub fn verified_personal_delivery(&self) -> bool {
        matches!(
            self.contribution,
            Contribution::SelfAuthored | Contribution::AgentAssisted
        ) && self.stage == WorkStage::Delivered
            && self.level == EvidenceLevel::ToolVerified
            && !self.evidence.is_empty()
            && self.uncertain.is_empty()
            && !self.after_period_progress
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FactSheet {
    pub spec: ReportSpec,
    pub facts: Vec<ReportFact>,
    pub gaps: Vec<ContextGap>,
    pub complete_enumeration: bool,
    pub snapshot_memory_seq: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportClaim {
    pub text: String,
    pub fact_ids: Vec<EntityId>,
    pub evidence_ids: Vec<String>,
    pub uncertainty: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReportBlock {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph {
        text: String,
        sources: Vec<String>,
    },
    List {
        items: Vec<String>,
        sources: Vec<String>,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
        sources: Vec<String>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportAst {
    pub schema_version: u32,
    pub title: String,
    pub blocks: Vec<ReportBlock>,
    pub source_index: Vec<SourceLabel>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceLabel {
    pub id: String,
    pub label: String,
}
#[derive(Debug, thiserror::Error)]
pub enum ReportingError {
    #[error("report structure rejected")]
    Invalid,
    #[error("report period is ambiguous")]
    AmbiguousPeriod,
    #[error("report evidence is incomplete")]
    Incomplete,
    #[error("report rendering failed")]
    Rendering,
}
impl ReportAst {
    pub fn validate(&self) -> Result<(), ReportingError> {
        if self.schema_version != 1
            || self.title.trim().is_empty()
            || self.title.len() > 4096
            || self.blocks.len() > 2000
            || self.source_index.len() > 10000
        {
            return Err(ReportingError::Invalid);
        }
        let valid_text = |text: &str| {
            text.len() <= 65536
                && !text.chars().any(|c| {
                    (c < ' ' && !matches!(c, '\n' | '\r' | '\t'))
                        || matches!(c, '\u{fffe}' | '\u{ffff}')
                })
        };
        if !valid_text(&self.title) || self.title.contains(['\n', '\r']) {
            return Err(ReportingError::Invalid);
        }
        let mut ids = BTreeSet::new();
        for source in &self.source_index {
            if source.id.is_empty()
                || source.id.len() > 128
                || !source
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
                || !ids.insert(source.id.clone())
                || source.label.len() > 16384
                || !valid_text(&source.label)
            {
                return Err(ReportingError::Invalid);
            }
        }
        let valid_sources = |refs: &Vec<String>| refs.iter().all(|source| ids.contains(source));
        for block in &self.blocks {
            let valid = match block {
                ReportBlock::Heading { level, text } => {
                    (1..=6).contains(level) && valid_text(text) && !text.contains(['\n', '\r'])
                }
                ReportBlock::Paragraph { text, sources } => {
                    valid_text(text) && valid_sources(sources)
                }
                ReportBlock::List { items, sources } => {
                    items.len() <= 1000
                        && items.iter().all(|text| valid_text(text))
                        && valid_sources(sources)
                }
                ReportBlock::Table {
                    headers,
                    rows,
                    sources,
                } => {
                    !headers.is_empty()
                        && headers.len() <= 20
                        && headers.iter().all(|s| valid_text(s))
                        && rows.len() <= 1000
                        && rows.iter().all(|row| {
                            row.len() == headers.len() && row.iter().all(|s| valid_text(s))
                        })
                        && valid_sources(sources)
                }
            };
            if !valid {
                return Err(ReportingError::Invalid);
            }
        }
        if serde_json::to_vec(self)
            .map_err(|_| ReportingError::Invalid)?
            .len()
            > 4 << 20
        {
            return Err(ReportingError::Invalid);
        }
        Ok(())
    }
}
