//! Complete enumeration, current evidence checks and immutable event identity.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use memoweave_retrieval::{ContextGap, QuerySpec, period_scan::*};
use memoweave_understanding::{outcomes::*, *};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};

#[derive(Debug, Clone)]
pub struct SheetRequest {
    pub spec: ReportSpec,
    pub use_scope: UseScope,
    pub epochs: Epochs,
    /// Core's observed capture gaps, not inferred from the absence of events.
    pub capture_gaps: Vec<ContextGap>,
}
pub type ReportGate = Arc<dyn Fn(&SheetRequest) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReportSource {
    pub id: String,
    pub reference: EvidenceRef,
    pub exact_text: Option<String>,
    pub can_play_audio: bool,
    pub can_view_image: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EvidenceFact {
    pub event_id: EntityId,
    pub thread_id: Option<EntityId>,
    pub object: Option<RevisionRef>,
    pub occurred: OccurrenceTime,
    pub known_at: TimeMark,
    pub stage: WorkStage,
    pub level: EvidenceLevel,
    pub contribution: Contribution,
    pub actor: Option<EntityId>,
    pub extent: String,
    pub late_recorded: bool,
    pub uncertain_period: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub after_period: bool,
    pub sources: Vec<ReportSource>,
    pub canonical_groups: Vec<String>,
    pub verification_scope: Option<memoweave_memory::VerificationScope>,
}
/// No Deserialize or mutable public fields: only a live full scan can produce it.
pub struct EvidenceSheet {
    pub(crate) request: SheetRequest,
    pub(crate) facts: Vec<EvidenceFact>,
    pub(crate) fingerprints: Vec<(EntityId, String)>,
    pub(crate) gaps: Vec<ContextGap>,
    pub(crate) observed_memory_seq: u64,
    pub(crate) candidate_count: u64,
    pub(crate) unknown_occurrence_count: u64,
}
impl EvidenceSheet {
    pub fn spec(&self) -> &ReportSpec {
        &self.request.spec
    }
    pub fn facts(&self) -> &[EvidenceFact] {
        &self.facts
    }
    pub fn gaps(&self) -> &[ContextGap] {
        &self.gaps
    }
    pub fn observed_memory_seq(&self) -> u64 {
        self.observed_memory_seq
    }
    pub fn candidate_count(&self) -> u64 {
        self.candidate_count
    }
    pub fn unknown_occurrence_count(&self) -> u64 {
        self.unknown_occurrence_count
    }
    pub fn sha256(&self) -> Result<String, ReportingError> {
        Ok(format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(
                    &self.request.spec,
                    &self.request.use_scope,
                    &self.request.epochs,
                    &self.facts,
                    &self.gaps,
                    self.observed_memory_seq,
                ))
                .map_err(|_| ReportingError::Invalid)?
            )
        ))
    }
}
pub struct ReportEngine {
    scanner: Arc<PeriodScanner>,
    outcomes: Arc<OutcomeStore>,
    sources: Arc<SourceStore>,
    gate: ReportGate,
}
struct FactScan {
    start: ScanStart,
    facts: Vec<EvidenceFact>,
    fingerprints: Vec<(EntityId, String)>,
    gaps: Vec<ContextGap>,
}

#[derive(Default)]
struct RelatedWork {
    threads: BTreeSet<EntityId>,
    objects: BTreeSet<EntityId>,
}
impl RelatedWork {
    fn from_facts(facts: &[EvidenceFact]) -> Self {
        let certain = facts.iter().filter(|fact| !fact.uncertain_period);
        Self {
            threads: certain.clone().filter_map(|fact| fact.thread_id).collect(),
            objects: certain
                .filter_map(|fact| fact.object.as_ref().map(|o| o.entity_id))
                .collect(),
        }
    }
    fn matches(&self, event: &WorkEventRecord) -> bool {
        event
            .event
            .thread_id
            .is_some_and(|id| self.threads.contains(&id))
            || event
                .command
                .object
                .as_ref()
                .is_some_and(|o| self.objects.contains(&o.entity_id))
    }
}

const MIN_VALID_IMPORTED_MTIME_MS: i64 = 946_684_800_000;
const EXPLICIT_PERIOD_GAP_MS: i64 = 30 * 86_400_000;

fn preceded_by_id_marker(chars: &[char], run_start: usize) -> bool {
    let mut k = run_start;
    while k > 0 && matches!(chars[k - 1], ' ' | '\t' | ':' | '：' | '-' | '_' | '.' | '·') {
        k -= 1;
    }
    if k == 0 {
        return false;
    }
    if matches!(chars[k - 1], '#' | '№') {
        return true;
    }
    let prefix: String = chars[..k].iter().collect();
    let lower = prefix.to_ascii_lowercase();
    for m in ["单号", "编号", "订单", "工单", "发票"] {
        if prefix.ends_with(m) {
            return true;
        }
    }
    for m in ["id", "no", "sn"] {
        if let Some(before) = lower.strip_suffix(m)
            && !before
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}

/// Extracts an explicit calendar period/date from an imported filename/title
/// (e.g. `2025年3月总结.docx`, `2025-03-18`, `2025-03`, `202503`, `20250318`, `25年3月`).
pub(crate) fn extract_explicit_period_ms(
    text: &str,
    max_ms: i64,
    zone: chrono_tz::Tz,
) -> Option<i64> {
    use chrono::TimeZone;
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut best: Option<i64> = None;

    let mut consider = |year: i32, month: u32, day: u32| {
        if !(2000..=2099).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day)
        {
            return;
        }
        let Some(d) = chrono::NaiveDate::from_ymd_opt(year, month, day) else {
            return;
        };
        let Some(t) = chrono::NaiveTime::from_hms_opt(12, 0, 0) else {
            return;
        };
        let Some(dt) = zone.from_local_datetime(&d.and_time(t)).earliest() else {
            return;
        };
        let ms = dt.to_utc().timestamp_millis();
        if ms >= MIN_VALID_IMPORTED_MTIME_MS && ms <= max_ms {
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
        if !chars[i].is_ascii_digit() || (i > 0 && chars[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let mut run_end = i;
        while run_end < len && chars[run_end].is_ascii_digit() {
            run_end += 1;
        }
        let run_len = run_end - i;
        if run_len == 8 && !preceded_by_id_marker(&chars, i) {
            let (y, _) = parse_digits(i, 4);
            let (m, _) = parse_digits(i + 4, 2);
            let (d, _) = parse_digits(i + 6, 2);
            consider(y as i32, m, d);
        } else if run_len == 6 && !preceded_by_id_marker(&chars, i) {
            let (y, _) = parse_digits(i, 4);
            let (m, _) = parse_digits(i + 4, 2);
            consider(y as i32, m, 15);
        } else if run_len == 4 {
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
                    if (1..=2).contains(&m_len) {
                        let (m, _) = parse_digits(m_start, m_len);
                        if (1..=12).contains(&m) {
                            if m_end < len && chars[m_end] == sep {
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
                                        i = d_end;
                                        continue;
                                    }
                                }
                            }
                            consider(y as i32, m, 15);
                        }
                    }
                }
            }
        } else if run_len == 2 && run_end < len && chars[run_end] == '年' {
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

pub(crate) fn effective_imported_work_mark(
    modified_at: Option<TimeMark>,
    display_name: &str,
    max_ms: i64,
    zone: chrono_tz::Tz,
    timezone_name: &str,
) -> Option<TimeMark> {
    let m_at = modified_at.filter(|m| m.utc.timestamp_millis() >= MIN_VALID_IMPORTED_MTIME_MS);
    let hint_ms = extract_explicit_period_ms(display_name, max_ms, zone);
    match (m_at, hint_ms) {
        (Some(m), Some(h))
            if m.utc.timestamp_millis().saturating_sub(h) > EXPLICIT_PERIOD_GAP_MS =>
        {
            chrono::DateTime::from_timestamp_millis(h).map(|utc| TimeMark {
                utc,
                original_timezone: timezone_name.to_owned(),
                uncertainty_ms: 86_400_000,
            })
        }
        (Some(m), _) => Some(m),
        (None, Some(h)) => chrono::DateTime::from_timestamp_millis(h).map(|utc| TimeMark {
            utc,
            original_timezone: timezone_name.to_owned(),
            uncertainty_ms: 86_400_000,
        }),
        (None, None) => None,
    }
}

impl ReportEngine {
    fn resolved_imported_modified_at(
        &self,
        e: &WorkEventRecord,
        request: &SheetRequest,
    ) -> Option<TimeMark> {
        let zone: chrono_tz::Tz = request
            .spec
            .timezone
            .parse()
            .unwrap_or(chrono_tz::Asia::Shanghai);
        let max_ms = request
            .spec
            .business_as_of
            .utc
            .max(request.spec.knowledge_as_of.utc)
            .timestamp_millis();
        let mut latest: Option<TimeMark> = None;
        for reference in e.supporting_evidence() {
            let m_at = self.sources.imported_modified_at(&reference.source);
            let display_name = self
                .sources
                .current(&reference.source, &request.use_scope)
                .ok()
                .map(|r| r.display_name)
                .unwrap_or_default();
            if let Some(work_mark) = effective_imported_work_mark(
                m_at,
                &display_name,
                max_ms,
                zone,
                &request.spec.timezone,
            ) && latest.as_ref().is_none_or(|cur| work_mark.utc > cur.utc)
            {
                latest = Some(work_mark);
            }
        }
        latest
    }

    pub fn new(
        scanner: Arc<PeriodScanner>,
        outcomes: Arc<OutcomeStore>,
        sources: Arc<SourceStore>,
        gate: ReportGate,
    ) -> Self {
        Self {
            scanner,
            outcomes,
            sources,
            gate,
        }
    }
    pub fn enumerate(&self, request: SheetRequest) -> Result<EvidenceSheet, ReportingError> {
        let spec = &request.spec;
        if spec.schema_version != 1
            || spec.period.validate().is_err()
            || spec.period.start.utc >= spec.period.end.utc
            || spec.business_as_of.validate().is_err()
            || spec.business_as_of.utc < spec.period.end.utc
            || spec.knowledge_as_of.validate().is_err()
            || spec.timezone.parse::<chrono_tz::Tz>().is_err()
            || spec.instruction.trim().is_empty()
            || spec.instruction.len() > 16384
            || request.capture_gaps.len() > 1000
            || request.epochs.validate().is_err()
            || !(self.gate)(&request)
        {
            return Err(ReportingError::Invalid);
        }
        let mut scan = self.scan_period(&request, spec.period.clone(), None)?;
        if spec.business_as_of.utc > spec.period.end.utc {
            let related = RelatedWork::from_facts(&scan.facts);
            let later = self.scan_period(
                &request,
                TimeRange {
                    start: spec.period.end.clone(),
                    end: spec.business_as_of.clone(),
                },
                Some(&related),
            )?;
            if scan.start.observed_memory_seq != later.start.observed_memory_seq {
                return Err(ReportingError::Incomplete);
            }
            scan.facts.extend(later.facts);
            scan.fingerprints.extend(later.fingerprints);
            if !later.gaps.is_empty() {
                scan.gaps.push(ContextGap {
                    code: "after_period_coverage_gap".into(),
                    description: "期外存在发生时间不明、跨界或无法读取的记录，未全部列入相关进展。"
                        .into(),
                    relevant_sources: vec![],
                    competing_objects: vec![],
                });
            }
        }
        let sheet = EvidenceSheet {
            gaps: request
                .capture_gaps
                .iter()
                .cloned()
                .chain(scan.gaps)
                .collect(),
            request,
            facts: scan.facts,
            fingerprints: scan.fingerprints,
            observed_memory_seq: scan.start.observed_memory_seq,
            candidate_count: scan.start.candidate_count,
            unknown_occurrence_count: scan.start.unknown_occurrence_count,
        };
        self.check(&sheet)?;
        Ok(sheet)
    }

    fn scan_period(
        &self,
        request: &SheetRequest,
        period: TimeRange,
        related: Option<&RelatedWork>,
    ) -> Result<FactScan, ReportingError> {
        let spec = &request.spec;
        let start = self
            .scanner
            .begin(ScanRequest {
                query: QuerySpec {
                    schema_version: 1,
                    query_id: spec.question_id,
                    revision: 1,
                    text: spec.instruction.clone(),
                    event_refs: vec![],
                    project_hint: spec.project,
                    period: Some(period.clone()),
                    known_at: Some(spec.knowledge_as_of.clone()),
                    use_scope: request.use_scope.clone(),
                },
                known_at: spec.knowledge_as_of.clone(),
                epochs: request.epochs.clone(),
            })
            .map_err(|_| ReportingError::Incomplete)?;
        let result = (|| {
            let mut cursor = start.cursor.clone();
            let mut facts = vec![];
            let mut fingerprints = vec![];
            let mut gaps = vec![];
            let mut seen = BTreeSet::new();
            loop {
                let batch = self
                    .scanner
                    .next(
                        start.scan_id,
                        &cursor,
                        &request.use_scope,
                        &request.epochs,
                        100,
                    )
                    .map_err(|_| ReportingError::Incomplete)?;
                if !(self.gate)(request) {
                    return Err(ReportingError::Incomplete);
                }
                for e in batch.events {
                    if related.is_some_and(|work| e.uncertain_period || !work.matches(&e.event)) {
                        continue;
                    }
                    if !seen.insert(e.event.id) {
                        return Err(ReportingError::Invalid);
                    }
                    let fact = self.fact(
                        &e.event,
                        request,
                        e.late,
                        e.uncertain_period,
                        related.is_some(),
                    )?;
                    fingerprints.push((e.event.id, e.event.current_token()));
                    facts.push(fact);
                }
                gaps.extend(batch.gaps);
                if batch.enumeration_complete {
                    break;
                }
                cursor = batch.next_cursor.ok_or(ReportingError::Incomplete)?;
            }
            // Handle events whose original business occurrence time is unstated (`OccurrenceTime::Unknown`):
            // - If a supporting imported file carries a valid filesystem `modified_at` whose local date
            //   falls OUTSIDE `[period_start_date, period_end_date]` (e.g. March 2026 files in a Dec 2026
            //   weekly report), EXCLUDE it completely instead of leaking into `待确认发生时间的本期资料`.
            // - If `modified_at` falls INSIDE `[period_start_date, period_end_date]`, include it properly
            //   dated by its file modification date.
            // - Otherwise (no file mtime), include in-period recorded materials as provisional records.
            let zone: chrono_tz::Tz = spec
                .timezone
                .parse()
                .unwrap_or(chrono_tz::Asia::Shanghai);
            let period_start_date = period.start.utc.with_timezone(&zone).date_naive();
            let period_end_date = (period.end.utc - chrono::Duration::milliseconds(1))
                .with_timezone(&zone)
                .date_naive();
            let mut resolved_known_from_mtime: u64 = 0;
            let mut excluded_unknown: u64 = 0;
            if related.is_none() && start.unknown_occurrence_count > 0 {
                if let Ok(snapshot) = self.outcomes.snapshot_event_ids(
                    &request.use_scope,
                    Some(&period),
                    &spec.knowledge_as_of,
                ) {
                    for pointer in snapshot.unknown_occurrence {
                        let Ok(event) = self.outcomes.event_as_known(
                            pointer.id,
                            &request.use_scope,
                            &request.epochs,
                            &spec.knowledge_as_of,
                        ) else {
                            continue;
                        };
                        if spec.project.is_some() && event.event.project != spec.project {
                            continue;
                        }
                        if let Some(m_at) = self.resolved_imported_modified_at(&event, request) {
                            let m_date = m_at.utc.with_timezone(&zone).date_naive();
                            if m_date < period_start_date || m_date > period_end_date {
                                excluded_unknown += 1;
                                continue;
                            }
                            if !seen.insert(pointer.id) {
                                continue;
                            }
                            let late = event.known_at.utc >= period.end.utc;
                            if let Ok(fact) = self.fact(&event, request, late, false, false) {
                                fingerprints.push((event.id, event.current_token()));
                                facts.push(fact);
                                resolved_known_from_mtime += 1;
                            }
                        } else {
                            if pointer.known_at.utc < period.start.utc
                                || pointer.known_at.utc >= period.end.utc
                            {
                                excluded_unknown += 1;
                                continue;
                            }
                            if !seen.insert(pointer.id) {
                                continue;
                            }
                            if let Ok(fact) = self.fact(&event, request, false, false, false) {
                                fingerprints.push((event.id, event.current_token()));
                                facts.push(fact);
                            }
                        }
                    }
                }
            }
            // Deduplicate redundant Reported facts pointing to the exact same source set
            // (e.g., an imported WAV previously adopted once as an observation and once as a batch item).
            let mut dedup_facts = Vec::with_capacity(facts.len());
            let mut dedup_fingerprints = Vec::with_capacity(fingerprints.len());
            let mut reported_source_keys: BTreeSet<Vec<String>> = BTreeSet::new();
            let mut removed_known: u64 = 0;
            let mut removed_unknown: u64 = 0;
            for (fact, fp) in facts.into_iter().zip(fingerprints) {
                if fact.level == EvidenceLevel::Reported && !fact.sources.is_empty() {
                    let mut key: Vec<String> = fact.sources.iter().map(|s| s.id.clone()).collect();
                    key.sort();
                    key.dedup();
                    if !reported_source_keys.insert(key) {
                        if matches!(fact.occurred, OccurrenceTime::Unknown { .. }) {
                            removed_unknown += 1;
                        } else {
                            removed_known += 1;
                        }
                        continue;
                    }
                }
                dedup_facts.push(fact);
                dedup_fingerprints.push(fp);
            }
            let mut adjusted_start = start.clone();
            adjusted_start.candidate_count = adjusted_start
                .candidate_count
                .saturating_add(resolved_known_from_mtime)
                .saturating_sub(removed_known);
            adjusted_start.unknown_occurrence_count = adjusted_start
                .unknown_occurrence_count
                .saturating_sub(resolved_known_from_mtime)
                .saturating_sub(excluded_unknown)
                .saturating_sub(removed_unknown);
            if adjusted_start.unknown_occurrence_count == 0 {
                gaps.retain(|g| g.code != "unknown_original_occurrence");
            }
            Ok(FactScan {
                start: adjusted_start,
                facts: dedup_facts,
                fingerprints: dedup_fingerprints,
                gaps,
            })
        })();
        self.scanner
            .close(start.scan_id)
            .map_err(|_| ReportingError::Incomplete)?;
        result
    }
    fn fact(
        &self,
        e: &WorkEventRecord,
        request: &SheetRequest,
        late: bool,
        uncertain_period: bool,
        after_period: bool,
    ) -> Result<EvidenceFact, ReportingError> {
        let mut sources = vec![];
        for reference in e.supporting_evidence() {
            let r = self
                .sources
                .resolve(&reference, &request.use_scope)
                .map_err(|_| ReportingError::Incomplete)?;
            let bytes = serde_json::to_vec(&reference).map_err(|_| ReportingError::Invalid)?;
            let id = format!("s{:x}", Sha256::digest(bytes));
            if sources.iter().any(|s: &ReportSource| s.id == id) {
                continue;
            }
            sources.push(ReportSource {
                id,
                reference,
                exact_text: r.exact_text,
                can_play_audio: matches!(
                    r.source_kind,
                    SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
                ) && r.availability.raw == Availability::Available,
                can_view_image: matches!(
                    r.source_kind,
                    SourceKind::Screen | SourceKind::ImportedImage
                ) && r.availability.image == Availability::Available,
            });
        }
        if sources.is_empty() {
            return Err(ReportingError::Incomplete);
        }
        let effective_occurred = match &e.occurred {
            OccurrenceTime::Unknown { .. } => {
                if let Some(m_at) = self.resolved_imported_modified_at(e, request) {
                    OccurrenceTime::Known {
                        at: TimeMark {
                            utc: m_at.utc,
                            original_timezone: request.spec.timezone.clone(),
                            uncertainty_ms: m_at.uncertainty_ms,
                        },
                    }
                } else {
                    e.occurred.clone()
                }
            }
            other => other.clone(),
        };
        Ok(EvidenceFact {
            event_id: e.id,
            thread_id: e.event.thread_id,
            object: e.command.object.clone(),
            occurred: effective_occurred,
            known_at: e.known_at.clone(),
            stage: e.event.stage.clone(),
            level: e.event.level.clone(),
            contribution: e.contribution.kind.clone(),
            actor: e.contribution.actor,
            extent: e.contribution.extent.clone(),
            late_recorded: late,
            uncertain_period,
            after_period,
            sources,
            canonical_groups: e.canonical_groups.clone(),
            verification_scope: e.verification_scope.clone(),
        })
    }
    pub fn check(&self, sheet: &EvidenceSheet) -> Result<(), ReportingError> {
        if !(self.gate)(&sheet.request) {
            return Err(ReportingError::Incomplete);
        }
        for (fact, (id, fp)) in sheet.facts.iter().zip(&sheet.fingerprints) {
            let e = self
                .outcomes
                .event_as_known(
                    *id,
                    &sheet.request.use_scope,
                    &sheet.request.epochs,
                    &sheet.request.spec.knowledge_as_of,
                )
                .map_err(|_| ReportingError::Incomplete)?;
            if e.current_token() != *fp
                || serde_json::to_vec(fact).ok()
                    != serde_json::to_vec(&self.fact(
                        &e,
                        &sheet.request,
                        fact.late_recorded,
                        fact.uncertain_period,
                        fact.after_period,
                    )?)
                    .ok()
            {
                return Err(ReportingError::Incomplete);
            }
        }
        if !(self.gate)(&sheet.request) {
            return Err(ReportingError::Incomplete);
        }
        Ok(())
    }
}

#[cfg(test)]
mod p1_22_filename_period_tests {
    use super::*;
    use chrono::{Datelike, TimeZone};

    #[test]
    fn copied_historical_filename_overrides_fresh_ntfs_mtime_for_fact_sheet() {
        let tz = chrono_tz::Asia::Shanghai;
        let dec_now = tz.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap().to_utc();
        let fresh_mtime = TimeMark {
            utc: dec_now,
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let resolved = effective_imported_work_mark(
            Some(fresh_mtime.clone()),
            "2025年3月总结.docx",
            dec_now.timestamp_millis(),
            tz,
            "Asia/Shanghai",
        )
        .expect("must resolve explicit historical period");
        let local = resolved.utc.with_timezone(&tz);
        assert_eq!((local.year(), local.month()), (2025, 3));

        // Current-month filename keeps exact mtime
        let current = effective_imported_work_mark(
            Some(fresh_mtime.clone()),
            "2026年12月周报.docx",
            dec_now.timestamp_millis(),
            tz,
            "Asia/Shanghai",
        )
        .expect("must keep current mtime");
        assert_eq!(current.utc, fresh_mtime.utc);

        // Identifier numbers like 工单20250399 must NOT falsely override mtime
        let ticket = effective_imported_work_mark(
            Some(fresh_mtime.clone()),
            "工单20250399进展.docx",
            dec_now.timestamp_millis(),
            tz,
            "Asia/Shanghai",
        )
        .expect("must keep mtime for ticket ID");
        assert_eq!(ticket.utc, fresh_mtime.utc);
    }
}
