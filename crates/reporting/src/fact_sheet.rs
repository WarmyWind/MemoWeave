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

impl ReportEngine {
    fn resolved_imported_modified_at(&self, e: &WorkEventRecord) -> Option<TimeMark> {
        let mut latest: Option<TimeMark> = None;
        for reference in e.supporting_evidence() {
            if let Some(m_at) = self.sources.imported_modified_at(&reference.source)
                && m_at.utc.timestamp_millis() >= MIN_VALID_IMPORTED_MTIME_MS
                && latest.as_ref().is_none_or(|cur| m_at.utc > cur.utc)
            {
                latest = Some(m_at);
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
                        if let Some(m_at) = self.resolved_imported_modified_at(&event) {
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
                if let Some(m_at) = self.resolved_imported_modified_at(e) {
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
