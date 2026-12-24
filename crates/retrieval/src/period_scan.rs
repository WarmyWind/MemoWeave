//! Stable complete enumeration is separate from ranked Top-K retrieval.
use crate::*;
use memoweave_domain::*;
use memoweave_memory::MemoryRepository;
use memoweave_policy::UseScope;
use memoweave_understanding::outcomes::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanRequest {
    pub query: QuerySpec,
    pub known_at: TimeMark,
    pub epochs: Epochs,
}
pub type ScanGate = Arc<dyn Fn(&ScanRequest) -> bool + Send + Sync>;
pub type Watermark = Arc<dyn Fn() -> u64 + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanStart {
    pub scan_id: RunId,
    pub cursor: String,
    pub candidate_count: u64,
    pub unknown_occurrence_count: u64,
    pub observed_memory_seq: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeriodEvent {
    pub event: WorkEventRecord,
    pub late: bool,
    pub uncertain_period: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeriodBatch {
    pub scan_id: RunId,
    pub query_id: RunId,
    pub query_revision: u32,
    pub period: TimeRange,
    pub known_at: TimeMark,
    pub observed_memory_seq: u64,
    pub candidate_count: u64,
    pub scanned_count: u64,
    pub unknown_occurrence_count: u64,
    pub events: Vec<PeriodEvent>,
    pub gaps: Vec<ContextGap>,
    pub next_cursor: Option<String>,
    /// Only exhaustion of the captured candidate-ID set. Never a claim of evidence completeness.
    pub enumeration_complete: bool,
    pub evidence_complete: bool,
}
struct ScanState {
    request: ScanRequest,
    ids: Vec<(EntityId, bool)>,
    position: usize,
    cursor: String,
    watermark: u64,
    gap_count: u64,
    unknown_count: u64,
}
pub struct PeriodScanner {
    outcomes: Arc<OutcomeStore>,
    memory: Arc<MemoryRepository>,
    gate: ScanGate,
    watermark: Watermark,
    scans: Mutex<BTreeMap<RunId, ScanState>>,
}
fn gap(code: &str) -> ContextGap {
    ContextGap {
        code: code.into(),
        description: code.into(),
        relevant_sources: vec![],
        competing_objects: vec![],
    }
}
impl PeriodScanner {
    pub fn new(
        outcomes: Arc<OutcomeStore>,
        memory: Arc<MemoryRepository>,
        gate: ScanGate,
        watermark: Watermark,
    ) -> Self {
        Self {
            outcomes,
            memory,
            gate,
            watermark,
            scans: Mutex::new(BTreeMap::new()),
        }
    }
    fn project_matches(&self, request: &ScanRequest, project: Option<EntityId>) -> bool {
        match request.query.project_hint {
            None => true,
            Some(hint) => self
                .memory
                .resolve_entity(hint)
                .ok()
                .zip(project.and_then(|p| self.memory.resolve_entity(p).ok()))
                .is_some_and(|(a, b)| a.entity.id == b.entity.id),
        }
    }
    pub fn begin(&self, request: ScanRequest) -> Result<ScanStart, RetrievalError> {
        request.query.validate()?;
        request
            .known_at
            .validate()
            .map_err(|_| RetrievalError::Invalid)?;
        let period = request
            .query
            .period
            .as_ref()
            .ok_or(RetrievalError::Invalid)?;
        if period.start.utc == period.end.utc
            || request
                .query
                .known_at
                .as_ref()
                .is_some_and(|t| *t != request.known_at)
            || request.epochs.validate().is_err()
            || !(self.gate)(&request)
        {
            return Err(RetrievalError::Unavailable);
        }
        let snapshot = self
            .outcomes
            .snapshot_event_ids(&request.query.use_scope, Some(period), &request.known_at)
            .map_err(|_| RetrievalError::Unavailable)?;
        let mut ids = snapshot
            .matched
            .into_iter()
            .filter(|p| self.project_matches(&request, p.project))
            .map(|p| (p.id, false))
            .collect::<Vec<_>>();
        let unknown = snapshot
            .unknown_occurrence
            .into_iter()
            .filter(|p| self.project_matches(&request, p.project))
            .map(|p| (p.id, true))
            .collect::<Vec<_>>();
        let unknown_count = unknown.len() as u64;
        let count = ids.len() as u64;
        ids.extend(unknown);
        let mut scans = self.scans.lock().map_err(|_| RetrievalError::Persistence)?;
        if scans.len() >= 64 || !(self.gate)(&request) {
            return Err(RetrievalError::Unavailable);
        }
        let id = RunId::new();
        let cursor = RunId::new().to_string();
        let watermark = (self.watermark)();
        scans.insert(
            id,
            ScanState {
                request,
                ids,
                position: 0,
                cursor: cursor.clone(),
                watermark,
                gap_count: 0,
                unknown_count,
            },
        );
        Ok(ScanStart {
            scan_id: id,
            cursor,
            candidate_count: count,
            unknown_occurrence_count: unknown_count,
            observed_memory_seq: watermark,
        })
    }
    pub fn next(
        &self,
        id: RunId,
        cursor: &str,
        scope: &UseScope,
        epochs: &Epochs,
        page_size: u32,
    ) -> Result<PeriodBatch, RetrievalError> {
        if !(1..=200).contains(&page_size) {
            return Err(RetrievalError::Invalid);
        }
        let mut scans = self.scans.lock().map_err(|_| RetrievalError::Persistence)?;
        let s = scans.get_mut(&id).ok_or(RetrievalError::Stale)?;
        if s.cursor != cursor
            || s.request.query.use_scope != *scope
            || s.request.epochs != *epochs
            || !(self.gate)(&s.request)
        {
            return Err(RetrievalError::Stale);
        }
        let period = s.request.query.period.as_ref().unwrap();
        let end = (s.position + page_size as usize).min(s.ids.len());
        let mut events = vec![];
        let mut gaps = vec![];
        for &(event_id, unknown) in &s.ids[s.position..end] {
            match self
                .outcomes
                .event_as_known(event_id, scope, epochs, &s.request.known_at)
            {
                Ok(event) if self.project_matches(&s.request, event.event.project) => {
                    if unknown {
                        gaps.push(gap("unknown_original_occurrence"));
                        continue;
                    }
                    let uncertain_period = match &event.occurred {
                        OccurrenceTime::Interval { range } => {
                            range.start.utc < period.start.utc || range.end.utc >= period.end.utc
                        }
                        _ => false,
                    };
                    if uncertain_period {
                        gaps.push(gap("occurrence_interval_overlaps_period"));
                    }
                    events.push(PeriodEvent {
                        late: event.known_at.utc >= period.end.utc,
                        event,
                        uncertain_period,
                    });
                }
                _ => gaps.push(gap("captured_event_currently_unavailable")),
            }
        }
        if !(self.gate)(&s.request)
            || events.iter().any(|e| {
                self.outcomes
                    .event_as_known(e.event.id, scope, epochs, &s.request.known_at)
                    .is_err()
            })
        {
            return Err(RetrievalError::Stale);
        }
        let complete = end == s.ids.len();
        if complete
            && s.ids.iter().any(|(event_id, unknown)| {
                !*unknown
                    && self
                        .outcomes
                        .event_as_known(*event_id, scope, epochs, &s.request.known_at)
                        .is_err()
            })
        {
            gaps.push(gap("earlier_page_event_currently_unavailable"));
        }
        s.gap_count += gaps.len() as u64;
        s.position = end;
        s.cursor = RunId::new().to_string();
        Ok(PeriodBatch {
            scan_id: id,
            query_id: s.request.query.query_id,
            query_revision: s.request.query.revision,
            period: period.clone(),
            known_at: s.request.known_at.clone(),
            observed_memory_seq: s.watermark,
            candidate_count: (s.ids.len() as u64) - s.unknown_count,
            scanned_count: end as u64,
            unknown_occurrence_count: s.unknown_count,
            events,
            gaps,
            next_cursor: (!complete).then(|| s.cursor.clone()),
            enumeration_complete: complete,
            evidence_complete: complete && s.gap_count == 0,
        })
    }
    pub fn serialized_batch(
        &self,
        batch: &PeriodBatch,
    ) -> Result<Zeroizing<Vec<u8>>, RetrievalError> {
        let scans = self.scans.lock().map_err(|_| RetrievalError::Persistence)?;
        let s = scans.get(&batch.scan_id).ok_or(RetrievalError::Stale)?;
        if batch.query_id != s.request.query.query_id
            || batch.query_revision != s.request.query.revision
            || !(self.gate)(&s.request)
        {
            return Err(RetrievalError::Stale);
        }
        let bytes = Zeroizing::new(serde_json::to_vec(batch).map_err(|_| RetrievalError::Invalid)?);
        if batch.events.iter().any(|e| {
            self.outcomes
                .event(e.event.id, &s.request.query.use_scope, &s.request.epochs)
                .is_err()
        }) || batch.enumeration_complete
            && batch.evidence_complete
            && s.ids.iter().any(|(id, unknown)| {
                !*unknown
                    && self
                        .outcomes
                        .event(*id, &s.request.query.use_scope, &s.request.epochs)
                        .is_err()
            })
            || !(self.gate)(&s.request)
        {
            return Err(RetrievalError::Stale);
        }
        Ok(bytes)
    }
    pub fn close(&self, id: RunId) -> Result<(), RetrievalError> {
        self.scans
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .remove(&id);
        Ok(())
    }
    pub fn end_run(&self, run: RunId) -> Result<(), RetrievalError> {
        self.scans
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .retain(|_, s| s.request.query.use_scope != UseScope::RunOnly { run_id: run });
        Ok(())
    }
    pub fn invalidate(&self) -> Result<(), RetrievalError> {
        self.scans
            .lock()
            .map_err(|_| RetrievalError::Persistence)?
            .clear();
        Ok(())
    }
}
