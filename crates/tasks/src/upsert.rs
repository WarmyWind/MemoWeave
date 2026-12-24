//! Own task snapshots, origins, candidates and history; no EXE dispatch here.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::MemoryRepository;
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError, TxContext,
};
use memoweave_understanding::extraction::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, RwLock},
};
use zeroize::Zeroize;
pub mod task_associations;
pub use task_associations::*;
pub mod commands;
pub use commands::*;
#[path = "candidate_review.rs"]
pub mod candidate_review;
pub use candidate_review::*;
#[path = "verification_projection.rs"]
pub mod verification_projection;
pub use verification_projection::*;
#[path = "reminders.rs"]
pub mod reminders;
pub use reminders::*;
#[path = "snapshots.rs"]
pub mod snapshots;
pub use snapshots::*;
#[path = "task_lifecycle.rs"]
pub mod lifecycle;
pub use lifecycle::*;
#[path = "task_recovery.rs"]
pub mod recovery;

pub fn migration() -> Migration {
    Migration {
        owner: "TSK",
        version: 1,
        tables: &[
            "tsk_tasks",
            "tsk_task_history",
            "tsk_origins",
            "tsk_candidates",
            "tsk_operations",
            "tsk_redirects",
            "tsk_association_operations",
            "tsk_task_merges",
            "tsk_merge_sources",
        ],
        sql: include_str!("../migrations/001_tasks.sql"),
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskOrigin {
    pub source: EvidenceRef,
    pub quote: EvidenceRef,
    pub goal_key: String,
    pub canonical_family: String,
    pub unit_key: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRecord {
    #[serde(default)]
    pub recorded_at: Option<TimeMark>,
    pub task: Task,
    pub origins: Vec<TaskOrigin>,
    pub context_evidence: Vec<EvidenceRef>,
    pub protected_fields: BTreeSet<String>,
    #[serde(default)]
    pub redirected_to: Option<EntityId>,
    #[serde(default)]
    pub state_reason: Option<String>,
    #[serde(default)]
    pub stage_evidence: Vec<TaskStageEvidence>,
    #[serde(default = "initial_reminder_generation")]
    pub reminder_generation: u64,
    #[serde(default)]
    pub snoozed_until: Option<TimeMark>,
}
fn initial_reminder_generation() -> u64 {
    1
}
impl Drop for TaskRecord {
    fn drop(&mut self) {
        self.task.title.zeroize();
        self.task.due_original.zeroize();
        self.state_reason.zeroize();
        for s in &mut self.task.requirements {
            s.zeroize();
        }
        for d in &mut self.task.dependencies {
            d.description.zeroize();
        }
        for o in &mut self.origins {
            o.goal_key.zeroize();
            o.unit_key.zeroize();
            o.canonical_family.zeroize();
        }
    }
}

impl TaskRecord {
    /// Sources whose permissions and retention apply to this task revision.
    pub fn source_refs(&self) -> Vec<&SourceRef> {
        TaskRepository::lifecycle_references(self)
            .into_iter()
            .map(|evidence| &evidence.source)
            .collect()
    }
}
#[derive(Default)]
struct TemporaryTasks {
    history: BTreeMap<(EntityId, u64), TaskRecord>,
    tasks: BTreeMap<EntityId, TaskRecord>,
    candidates: BTreeMap<EntityId, TaskCandidate>,
    operations: BTreeMap<RunId, (String, AssignmentReceipt)>,
    redirects: BTreeMap<EntityId, EntityId>,
    associations: BTreeMap<RunId, (String, TaskReconciliationReceipt)>,
    merge_backups: BTreeMap<EntityId, task_associations::TaskMergeBackup>,
    user_operations: BTreeMap<RunId, (String, TaskCommandReceipt)>,
    outcome_operations: BTreeMap<RunId, (String, TaskVerificationReceipt)>,
}
struct PlannedTask {
    record: TaskRecord,
    expected: u64,
    created: bool,
}
struct AssignmentPlan {
    tasks: BTreeMap<EntityId, PlannedTask>,
    candidates: Vec<TaskCandidate>,
    receipt: AssignmentReceipt,
    canonical_generation: u64,
    family_inputs: BTreeMap<String, SourceRecord>,
}
pub struct TaskRepository {
    writer: ModuleWriter,
    reader: ReadView,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    canonical: Arc<canonical_links::CanonicalLinks>,
    gate: TaskCommitGate,
    edits: Mutex<()>,
    temporary: Mutex<BTreeMap<RunId, TemporaryTasks>>,
    outcomes: Option<OutcomeReadPort>,
    clock: Arc<dyn Fn() -> TimeMark + Send + Sync>,
    lifecycle_ready: bool,
    lifecycle_reads_valid: bool,
    denied_sources: RwLock<BTreeSet<String>>,
    recovery: Option<Arc<recovery::TaskRecoveryControl>>,
    published_recovery: bool,
}
impl TaskRepository {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        canonical: Arc<canonical_links::CanonicalLinks>,
        gate: TaskCommitGate,
    ) -> Self {
        let (lifecycle_ready, lifecycle_reads_valid, denied_sources) =
            Self::initial_lifecycle(&reader);
        Self {
            writer,
            reader,
            sources,
            memory,
            canonical,
            gate,
            edits: Mutex::new(()),
            temporary: Mutex::new(BTreeMap::new()),
            outcomes: None,
            clock: Arc::new(|| TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "UTC".into(),
                uncertainty_ms: 0,
            }),
            lifecycle_ready,
            lifecycle_reads_valid,
            denied_sources: RwLock::new(denied_sources),
            recovery: None,
            published_recovery: false,
        }
    }
    fn live(&self, batch: &AssignmentBatch) -> bool {
        self.lifecycle_reads_valid
            && batch.extraction.proposals.iter().all(|p| {
                assignment::proposal_evidence(p)
                    .iter()
                    .all(|e| self.source_allowed(&e.source))
            })
            && assignment::batch_live(batch, &self.sources, &self.memory, &self.gate)
    }
    fn record_live(&self, record: &TaskRecord) -> bool {
        self.record_live_at(record, false)
    }
    fn record_live_at(&self, record: &TaskRecord, historical: bool) -> bool {
        self.record_sources_live(record, historical)
            && record.stage_evidence.iter().all(|proof| {
                self.outcomes
                    .as_ref()
                    .is_some_and(|(store, current_epochs)| {
                        store
                            .event(proof.event, &record.task.use_scope, &current_epochs())
                            .is_ok_and(|e| {
                                e.event.stage == proof.stage
                                    && e.event.level == proof.level
                                    && e.verification_scope == proof.verification_scope
                            })
                    })
            })
            && self.recovery_for(&record.task.revision).is_none_or(|control| {
                control.allows_record(record, historical)
                    && self.recovery_evidence_live(record, historical)
            })
    }
    fn record_sources_live(&self, record: &TaskRecord, historical: bool) -> bool {
        self.lifecycle_reads_valid
            && Self::lifecycle_references(record)
                .iter()
                .all(|e| self.source_allowed(&e.source))
            && record
                .task
                .sources
                .iter()
                .chain(&record.context_evidence)
                .all(|e| {
                    self.sources
                        .resolve(e, &record.task.use_scope)
                        .is_ok_and(|r| historical || r.current_revision == e.source_revision)
                })
    }
    pub fn task(&self, id: EntityId, scope: &UseScope) -> Result<TaskRecord, TaskError> {
        let id = self.resolve_id(id, scope)?;
        let record = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.tasks.get(&id))
                .cloned()
                .ok_or(TaskError::Unavailable)?
        } else {
            let raw = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT current_json FROM tsk_tasks WHERE task_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| TaskError::Unavailable)?;
            serde_json::from_str(&raw).map_err(|_| TaskError::Persistence)?
        };
        if record.task.use_scope != *scope
            || self.recovery_for(&record.task.revision).is_some() && record.redirected_to.is_some()
            || !self.record_live(&record)
        {
            return Err(TaskError::Unavailable);
        }
        Ok(record)
    }

    fn origin_task_ids(&self, keys: &BTreeSet<String>) -> Result<Vec<EntityId>, TaskError> {
        let raw = serde_json::to_string(&keys).map_err(|_| TaskError::Invalid)?;
        self.reader
            .query(|c| {
                c.query_map(
                    "SELECT DISTINCT task_id FROM tsk_origins
                    WHERE source_key IN (SELECT value FROM json_each(?1))
                    ORDER BY task_id LIMIT 513",
                    [raw],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| TaskError::Persistence)?
            .into_iter()
            .map(|id| {
                serde_json::from_value(serde_json::Value::String(id))
                    .map_err(|_| TaskError::Persistence)
            })
            .collect()
    }

    /// Current long-term tasks for exact assignment origins, for a source-level
    /// view. Evidence-unit lookups should use `for_evidence`.
    pub fn for_origins(&self, sources: &[SourceRef]) -> Result<(Vec<TaskRecord>, bool), TaskError> {
        if sources.len() > 128 || sources.iter().any(|source| source.validate().is_err()) {
            return Err(TaskError::Invalid);
        }
        let keys = sources.iter().map(SourceRef::idempotency_key).collect();
        let ids = self.origin_task_ids(&keys)?;
        let truncated = ids.len() > 512;
        let mut seen = BTreeSet::new();
        let records = ids
            .into_iter()
            .take(512)
            .filter_map(|id| self.task(id, &UseScope::LongTerm).ok())
            .filter(|record| {
                record
                    .origins
                    .iter()
                    .any(|origin| sources.contains(&origin.quote.source))
                    && seen.insert(record.task.task_id)
            })
            .collect();
        Ok((records, truncated))
    }

    /// Related tasks only when an actual assignment quote points into one of
    /// these exact evidence units. Sharing a file alone is not a task link.
    pub fn for_evidence(
        &self,
        evidence: &[EvidenceRef],
        scope: &UseScope,
    ) -> Result<Vec<TaskRecord>, TaskError> {
        if evidence.is_empty()
            || evidence.len() > 128
            || evidence.iter().any(|r| r.validate().is_err())
        {
            return Err(TaskError::Invalid);
        }
        let keys = evidence
            .iter()
            .map(|r| r.source.idempotency_key())
            .collect::<BTreeSet<_>>();
        let ids = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .map(|s| s.tasks.keys().copied().collect::<Vec<_>>())
                .unwrap_or_default()
        } else {
            self.origin_task_ids(&keys)?
        };
        if ids.len() > 512 {
            return Err(TaskError::Invalid);
        }
        let same_unit = |a: &EvidenceRef, b: &EvidenceRef| {
            a.source == b.source
                && match (&a.locator, &b.locator) {
                    (
                        EvidenceLocator::Text {
                            unit: x,
                            start_char: a,
                            end_char: b,
                        },
                        EvidenceLocator::Text {
                            unit: y,
                            start_char: c,
                            end_char: d,
                        },
                    ) => x == y && a < d && c < b,
                    (x, y) => x == y,
                }
        };
        Ok(ids
            .into_iter()
            .filter_map(|id| self.task(id, scope).ok())
            .filter(|r| {
                r.origins
                    .iter()
                    .any(|o| evidence.iter().any(|e| same_unit(e, &o.quote)))
            })
            .collect())
    }
    fn origin(
        &self,
        p: &TaskExtractionProposal,
        scope: &UseScope,
    ) -> Result<TaskOrigin, TaskError> {
        let EvidenceLocator::Text { unit, .. } = &p.goal.evidence.locator else {
            return Err(TaskError::Invalid);
        };
        let resolved = self
            .sources
            .resolve(&p.quote.evidence, scope)
            .map_err(|_| TaskError::Unavailable)?;
        let state = self
            .canonical
            .group_status(&p.quote.evidence.source, scope)
            .map_err(|_| TaskError::Unavailable)?;
        if !state.current_verified || state.group != resolved.canonical_group {
            return Err(TaskError::Unavailable);
        }
        Ok(TaskOrigin {
            source: p.goal.evidence.clone(),
            quote: p.quote.evidence.clone(),
            goal_key: assignment::digest(&assignment::normalized_goal(&p.goal.text))?,
            canonical_family: resolved.canonical_group,
            unit_key: serde_json::to_string(unit).map_err(|_| TaskError::Invalid)?,
        })
    }
    fn load(&self, id: EntityId, scope: &UseScope) -> Result<TaskRecord, TaskError> {
        if let UseScope::RunOnly { run_id } = scope {
            return self
                .temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.tasks.get(&id))
                .cloned()
                .ok_or(TaskError::Unavailable);
        }
        let raw = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT current_json FROM tsk_tasks WHERE task_id=?1",
                    [id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| TaskError::Unavailable)?;
        let record: TaskRecord = serde_json::from_str(&raw).map_err(|_| TaskError::Persistence)?;
        if record.task.use_scope != *scope
            || record
                .task
                .sources
                .iter()
                .chain(&record.context_evidence)
                .any(|e| {
                    !self.source_allowed(&e.source)
                        || self.sources.current(&e.source, scope).is_err()
                })
        {
            return Err(TaskError::Unavailable);
        }
        Ok(record)
    }
    fn origin_key(record: &TaskRecord, origin: &TaskOrigin) -> Result<String, TaskError> {
        assignment::digest(&(
            origin.source.source.idempotency_key(),
            &origin.unit_key,
            &origin.goal_key,
            record.task.project,
            record.task.assignee,
        ))
    }
    fn candidate_key(candidate: &TaskCandidate) -> Result<String, TaskError> {
        let unit = match &candidate.proposal.goal.evidence.locator {
            EvidenceLocator::Text { unit, .. } => unit,
            _ => return Err(TaskError::Invalid),
        };
        assignment::digest(&(
            candidate.source.source.idempotency_key(),
            unit,
            assignment::normalized_goal(&candidate.proposal.goal.text),
        ))
    }
    fn normalize_candidates(
        &self,
        scope: &UseScope,
        plan: &mut AssignmentPlan,
    ) -> Result<(), TaskError> {
        let mut normalized = BTreeMap::<String, TaskCandidate>::new();
        for mut candidate in plan.candidates.drain(..) {
            let key = Self::candidate_key(&candidate)?;
            let old = candidate.candidate_id;
            let existing = if let Some(c) = normalized.get(&key) {
                Some(c.clone())
            } else if let UseScope::RunOnly { run_id } = scope {
                self.temporary
                    .lock()
                    .map_err(|_| TaskError::Persistence)?
                    .get(run_id)
                    .and_then(|s| {
                        s.candidates
                            .values()
                            .find(|c| Self::candidate_key(c).ok().as_ref() == Some(&key))
                            .cloned()
                    })
            } else {
                match self.reader.query(|c| {
                    c.query_row(
                        "SELECT candidate_json FROM tsk_candidates WHERE candidate_key=?1",
                        [&key],
                        |r| r.get::<_, String>(0),
                    )
                }) {
                    Ok(raw) => Some(
                        serde_json::from_str::<TaskCandidate>(&raw)
                            .map_err(|_| TaskError::Persistence)?,
                    ),
                    Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => None,
                    Err(_) => return Err(TaskError::Persistence),
                }
            };
            if let Some(existing) = existing {
                let id = existing.candidate_id;
                if existing.resolution.is_some() {
                    candidate = existing;
                } else {
                    candidate.candidate_id = id;
                }
                for item in &mut plan.receipt.items {
                    if item.candidate_id == Some(old) {
                        item.candidate_id = Some(id);
                    }
                }
            }
            normalized.insert(key, candidate);
        }
        plan.candidates = normalized.into_values().collect();
        Ok(())
    }
    fn same_event(&self, a: &TaskOrigin, b: &TaskOrigin, scope: &UseScope) -> bool {
        if a.source.source == b.source.source {
            return a.unit_key == b.unit_key;
        }
        matches!(a.quote.locator, EvidenceLocator::Text { .. })
            && matches!(b.quote.locator, EvidenceLocator::Text { .. })
            && memoweave_ingestion::duplicates::audio_evidence_overlaps(
                &self.sources, &a.quote, &b.quote, scope,
            )
    }
    fn canonical_entity(&self, id: Option<EntityId>) -> Option<EntityId> {
        id.and_then(|id| self.memory.resolve_entity(id).ok().map(|e| e.entity.id))
    }
    fn matches(
        &self,
        p: &TaskExtractionProposal,
        origin: &TaskOrigin,
        scope: &UseScope,
    ) -> Result<Vec<TaskRecord>, TaskError> {
        let members = self
            .canonical
            .members(&origin.source.source, scope)
            .map_err(|_| TaskError::Unavailable)?;
        if !members.status.current_verified {
            return Err(TaskError::Unavailable);
        }
        let mut ids = BTreeSet::new();
        if let UseScope::RunOnly { run_id } = scope {
            if let Some(state) = self
                .temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
            {
                for (id, r) in &state.tasks {
                    if r.origins.iter().any(|o| {
                        members.sources.contains(&o.source.source) && o.goal_key == origin.goal_key
                    }) {
                        ids.insert(*id);
                    }
                }
            }
        } else {
            for source in members.sources {
                let found = self
                    .reader
                    .query(|c| {
                        c.query_map(
                            "SELECT task_id FROM tsk_origins WHERE source_key=?1 AND goal_key=?2",
                            rusqlite::params![source.idempotency_key(), origin.goal_key],
                            |r| r.get::<_, String>(0),
                        )
                    })
                    .map_err(|_| TaskError::Persistence)?;
                for id in found {
                    ids.insert(
                        serde_json::from_value(serde_json::Value::String(id))
                            .map_err(|_| TaskError::Persistence)?,
                    );
                }
            }
        }
        let mut records = vec![];
        for id in ids {
            if let Ok(r) = self.load(id, scope)
                && self.canonical_entity(r.task.project) == p.project.selected
                && self.canonical_entity(r.task.assignee) == p.assignee.selected
                && r.origins
                    .iter()
                    .any(|o| o.goal_key == origin.goal_key && self.same_event(o, origin, scope))
            {
                records.push(r);
            }
        }
        Ok(records)
    }
    fn candidate(
        plan: &mut AssignmentPlan,
        batch: &AssignmentBatch,
        p: &TaskExtractionProposal,
        reason: &str,
        existing: Vec<EntityId>,
    ) {
        let id = EntityId::new();
        let mut reasons = p.review_reasons.clone();
        if !reason.is_empty() {
            reasons.push(reason.into());
        }
        plan.candidates.push(TaskCandidate {
            candidate_id: id,
            proposal: p.clone(),
            existing_tasks: existing,
            reasons,
            source: batch.extraction.input.clone(),
            use_scope: batch.extraction.use_scope.clone(),
            resolution: None,
        });
        plan.receipt.items.push(AssignmentReceiptItem {
            ordinal: p.ordinal,
            effect: AssignmentEffect::Candidate,
            task_id: None,
            candidate_id: Some(id),
        });
    }
    fn prepare(&self, batch: &AssignmentBatch) -> Result<AssignmentPlan, TaskError> {
        let scope = &batch.extraction.use_scope;
        if batch
            .extraction
            .proposals
            .iter()
            .filter(|p| {
                matches!(
                    p.disposition,
                    TaskDisposition::ReviseExisting
                        | TaskDisposition::CorrectExisting
                        | TaskDisposition::CancelExisting
                )
            })
            .count()
            > 1
        {
            return Err(TaskError::Invalid);
        }
        let mut plan = AssignmentPlan {
            tasks: BTreeMap::new(),
            candidates: vec![],
            receipt: AssignmentReceipt {
                operation: batch.operation,
                items: vec![],
            },
            canonical_generation: self
                .canonical
                .generation(scope)
                .map_err(|_| TaskError::Unavailable)?,
            family_inputs: BTreeMap::new(),
        };
        for p in &batch.extraction.proposals {
            assignment::validate_proposal(batch, p, &self.sources, &self.memory)?;
            if matches!(
                p.disposition,
                TaskDisposition::NoTask | TaskDisposition::OtherPerson
            ) {
                plan.receipt.items.push(AssignmentReceiptItem {
                    ordinal: p.ordinal,
                    effect: AssignmentEffect::Skipped,
                    task_id: None,
                    candidate_id: None,
                });
                continue;
            }
            if p.disposition == TaskDisposition::Review {
                Self::candidate(&mut plan, batch, p, "", p.existing_task_candidates.clone());
                continue;
            }
            let Ok(origin) = self.origin(p, scope) else {
                Self::candidate(
                    &mut plan,
                    batch,
                    p,
                    "source_group_requires_review",
                    p.existing_task_candidates.clone(),
                );
                continue;
            };
            let members = self
                .canonical
                .members(&p.quote.evidence.source, scope)
                .map_err(|_| TaskError::Unavailable)?;
            if members.status.generation != plan.canonical_generation
                || !members.status.current_verified
            {
                return Err(TaskError::Conflict);
            }
            for source in members.sources {
                let record = self
                    .sources
                    .current(&source, scope)
                    .map_err(|_| TaskError::Unavailable)?;
                plan.family_inputs.insert(source.idempotency_key(), record);
            }
            if p.disposition == TaskDisposition::Create {
                let mut existing = self.matches(p, &origin, scope)?;
                if existing.is_empty()
                    && let Some(binding) = &batch.change_binding
                {
                    if binding.evidence.is_empty()
                        || !p.existing_task_candidates.contains(&binding.task.entity_id)
                    {
                        Self::candidate(
                            &mut plan,
                            batch,
                            p,
                            "continuing_task_binding_not_supported",
                            p.existing_task_candidates.clone(),
                        );
                        continue;
                    }
                    let bound = self.load(binding.task.entity_id, scope)?;
                    if bound.task.revision != binding.task {
                        return Err(TaskError::Conflict);
                    }
                    if bound.task.assignee != p.assignee.selected
                        || p.project
                            .selected
                            .is_some_and(|id| bound.task.project != Some(id))
                        || assignment::normalized_goal(&bound.task.title)
                            != assignment::normalized_goal(&p.goal.text)
                    {
                        Self::candidate(
                            &mut plan,
                            batch,
                            p,
                            "continuing_goal_conflicts_with_bound_task",
                            vec![bound.task.task_id],
                        );
                        continue;
                    }
                    existing.push(bound);
                }
                // A repeated model item inside one batch uses the same planned
                // task too; the model's ordinal is never a persistent identity.
                for planned in plan.tasks.values() {
                    if planned.record.task.project == p.project.selected
                        && planned.record.task.assignee == p.assignee.selected
                        && planned.record.origins.iter().any(|o| {
                            o.goal_key == origin.goal_key && self.same_event(o, &origin, scope)
                        })
                        && !existing
                            .iter()
                            .any(|r| r.task.task_id == planned.record.task.task_id)
                    {
                        existing.push(planned.record.clone());
                    }
                }
                if existing.len() > 1 {
                    Self::candidate(
                        &mut plan,
                        batch,
                        p,
                        "existing_duplicate_tasks_need_reconciliation",
                        existing.iter().map(|r| r.task.task_id).collect(),
                    );
                    continue;
                }
                if let Some(mut record) = existing.pop() {
                    let id = record.task.task_id;
                    if record.protected_fields.contains("requester")
                        && record.task.requester != p.requester.selected
                    {
                        Self::candidate(
                            &mut plan,
                            batch,
                            p,
                            "confirmed_requester_conflicts_with_new_identity",
                            vec![id],
                        );
                        continue;
                    }
                    let old_number = record.task.revision.number;
                    let same_origin = record
                        .origins
                        .iter()
                        .any(|o| o.source == origin.source && o.quote == origin.quote);
                    let before = assignment::digest(&record)?;
                    if !record.protected_fields.contains("title") {
                        record.task.title = p.goal.text.clone();
                    }
                    if !record.protected_fields.contains("requirements") {
                        record.task.requirements = vec![p.quote.text.clone()];
                    }
                    if !record.protected_fields.contains("due") {
                        if record.task.due != p.due {
                            record.reminder_generation = record
                                .reminder_generation
                                .checked_add(1)
                                .filter(|n| *n <= MAX_WIRE_INTEGER)
                                .ok_or(TaskError::Invalid)?;
                            record.snoozed_until = None;
                        }
                        record.task.due = p.due.clone();
                        record.task.due_original = p.due_original.as_ref().map(|f| f.text.clone());
                    }
                    if !record.protected_fields.contains("requester") {
                        record.task.requester = p.requester.selected;
                    }
                    if same_origin && before == assignment::digest(&record)? {
                        plan.receipt.items.push(AssignmentReceiptItem {
                            ordinal: p.ordinal,
                            effect: AssignmentEffect::Duplicate,
                            task_id: Some(id),
                            candidate_id: None,
                        });
                        continue;
                    }
                    record.origins.retain(|o| {
                        !(o.source.source == origin.source.source
                            && o.unit_key == origin.unit_key
                            && o.goal_key == origin.goal_key)
                    });
                    record.origins.push(origin);
                    record
                        .task
                        .sources
                        .retain(|e| e.source != p.quote.evidence.source);
                    record.task.sources.push(p.quote.evidence.clone());
                    record.context_evidence = p.context_dependencies.clone();
                    let expected = plan.tasks.get(&id).map_or(old_number, |t| t.expected);
                    record.task.revision.number = expected
                        .checked_add(1)
                        .filter(|n| *n <= MAX_WIRE_INTEGER)
                        .ok_or(TaskError::Invalid)?;
                    record.task.revision.revision_id = RevisionId::new();
                    let created = plan.tasks.get(&id).is_some_and(|t| t.created);
                    plan.tasks.insert(
                        id,
                        PlannedTask {
                            record,
                            expected,
                            created,
                        },
                    );
                    plan.receipt.items.push(AssignmentReceiptItem {
                        ordinal: p.ordinal,
                        effect: AssignmentEffect::Duplicate,
                        task_id: Some(id),
                        candidate_id: None,
                    });
                    continue;
                }
                let old_ids = if let UseScope::RunOnly { run_id } = scope {
                    self.temporary
                        .lock()
                        .map_err(|_| TaskError::Persistence)?
                        .get(run_id)
                        .map_or(vec![], |s| {
                            s.tasks
                                .values()
                                .filter(|r| {
                                    r.redirected_to.is_none()
                                        && r.origins.iter().any(|o| {
                                            o.source.source == origin.source.source
                                                && o.unit_key == origin.unit_key
                                                && o.source.source_revision
                                                    != origin.source.source_revision
                                        })
                                })
                                .map(|r| r.task.task_id)
                                .collect()
                        })
                } else {
                    let rows=self.reader.query(|c|c.query_map("SELECT task_id,origin_json FROM tsk_origins WHERE source_key=?1 AND unit_key=?2",rusqlite::params![origin.source.source.idempotency_key(),origin.unit_key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(|_|TaskError::Persistence)?;
                    let mut ids = vec![];
                    for (id, raw) in rows {
                        let old: TaskOrigin =
                            serde_json::from_str(&raw).map_err(|_| TaskError::Persistence)?;
                        if old.source.source_revision != origin.source.source_revision {
                            ids.push(
                                serde_json::from_value(serde_json::Value::String(id))
                                    .map_err(|_| TaskError::Persistence)?,
                            );
                        }
                    }
                    ids
                };
                if !old_ids.is_empty() {
                    Self::candidate(
                        &mut plan,
                        batch,
                        p,
                        "source_revision_changed_goal_requires_review",
                        old_ids,
                    );
                    continue;
                }
                let id = EntityId::new();
                let task = Task {
                    schema_version: 1,
                    task_id: id,
                    revision: RevisionRef {
                        entity_id: id,
                        revision_id: RevisionId::new(),
                        number: 1,
                    },
                    title: p.goal.text.clone(),
                    project: p.project.selected,
                    requester: p.requester.selected,
                    assignee: p.assignee.selected,
                    explicit_assignment: true,
                    acceptance: Acceptance::Unknown,
                    state: TaskState::Pending,
                    due_original: p.due_original.as_ref().map(|f| f.text.clone()),
                    due: p.due.clone(),
                    requirements: vec![p.quote.text.clone()],
                    dependencies: vec![],
                    completion_standard: CompletionStandard::Unspecified,
                    outcome_known: false,
                    sources: vec![p.quote.evidence.clone()],
                    use_scope: scope.clone(),
                };
                let record = TaskRecord {
                    recorded_at: None,
                    task,
                    origins: vec![origin],
                    context_evidence: p.context_dependencies.clone(),
                    protected_fields: BTreeSet::new(),
                    redirected_to: None,
                    state_reason: None,
                    stage_evidence: vec![],
                    reminder_generation: 1,
                    snoozed_until: None,
                };
                plan.tasks.insert(
                    id,
                    PlannedTask {
                        record,
                        expected: 0,
                        created: true,
                    },
                );
                plan.receipt.items.push(AssignmentReceiptItem {
                    ordinal: p.ordinal,
                    effect: AssignmentEffect::Created,
                    task_id: Some(id),
                    candidate_id: None,
                });
            } else {
                let Some(binding) = &batch.change_binding else {
                    Self::candidate(
                        &mut plan,
                        batch,
                        p,
                        "existing_task_binding_required",
                        p.existing_task_candidates.clone(),
                    );
                    continue;
                };
                if binding.evidence.is_empty()
                    || !p.existing_task_candidates.contains(&binding.task.entity_id)
                {
                    Self::candidate(
                        &mut plan,
                        batch,
                        p,
                        "existing_task_binding_not_supported",
                        p.existing_task_candidates.clone(),
                    );
                    continue;
                }
                let mut record = self.load(binding.task.entity_id, scope)?;
                if record.task.revision != binding.task {
                    return Err(TaskError::Conflict);
                }
                if p.project.selected.is_some() && record.task.project != p.project.selected {
                    Self::candidate(
                        &mut plan,
                        batch,
                        p,
                        "project_conflicts_with_bound_task",
                        vec![record.task.task_id],
                    );
                    continue;
                }
                if p.disposition == TaskDisposition::ReviseExisting
                    && record.protected_fields.contains("due")
                {
                    Self::candidate(
                        &mut plan,
                        batch,
                        p,
                        "manual_due_requires_explicit_user_action",
                        vec![record.task.task_id],
                    );
                    continue;
                }
                let number = record.task.revision.number;
                match p.disposition {
                    TaskDisposition::ReviseExisting => {
                        if p.due_original.is_none() {
                            Self::candidate(
                                &mut plan,
                                batch,
                                p,
                                "revised_due_not_stated",
                                vec![record.task.task_id],
                            );
                            continue;
                        }
                        if record.task.due != p.due {
                            record.reminder_generation = record
                                .reminder_generation
                                .checked_add(1)
                                .filter(|n| *n <= MAX_WIRE_INTEGER)
                                .ok_or(TaskError::Invalid)?;
                            record.snoozed_until = None;
                        }
                        record.task.due = p.due.clone();
                        record.task.due_original = p.due_original.as_ref().map(|f| f.text.clone());
                    }
                    TaskDisposition::CorrectExisting => {
                        if let Some(owner) = p.assignee.selected {
                            if record.protected_fields.contains("assignee") {
                                Self::candidate(
                                    &mut plan,
                                    batch,
                                    p,
                                    "manual_assignee_requires_user_action",
                                    vec![record.task.task_id],
                                );
                                continue;
                            }
                            record.task.assignee = Some(owner);
                        } else {
                            Self::candidate(
                                &mut plan,
                                batch,
                                p,
                                "corrected_field_unknown",
                                vec![record.task.task_id],
                            );
                            continue;
                        }
                    }
                    TaskDisposition::CancelExisting => {
                        if record.task.state == TaskState::Completed {
                            Self::candidate(
                                &mut plan,
                                batch,
                                p,
                                "completed_task_requires_explicit_user_action",
                                vec![record.task.task_id],
                            );
                            continue;
                        }
                        record.task.state = TaskState::Cancelled;
                    }
                    _ => return Err(TaskError::Invalid),
                }
                if !record.task.sources.contains(&p.quote.evidence) {
                    record.task.sources.push(p.quote.evidence.clone());
                }
                record.origins.push(origin);
                for e in &p.context_dependencies {
                    if !record.context_evidence.contains(e) {
                        record.context_evidence.push(e.clone());
                    }
                }
                record.task.revision.number = number
                    .checked_add(1)
                    .filter(|n| *n <= MAX_WIRE_INTEGER)
                    .ok_or(TaskError::Invalid)?;
                record.task.revision.revision_id = RevisionId::new();
                let id = record.task.task_id;
                plan.tasks.insert(
                    id,
                    PlannedTask {
                        record,
                        expected: number,
                        created: false,
                    },
                );
                plan.receipt.items.push(AssignmentReceiptItem {
                    ordinal: p.ordinal,
                    effect: AssignmentEffect::Updated,
                    task_id: Some(id),
                    candidate_id: None,
                });
            }
        }
        self.normalize_candidates(scope, &mut plan)?;
        Ok(plan)
    }
    fn plan_live(&self, batch: &AssignmentBatch, plan: &AssignmentPlan) -> bool {
        self.live(batch)
            && self
                .canonical
                .generation(&batch.extraction.use_scope)
                .is_ok_and(|g| g == plan.canonical_generation)
            && plan.family_inputs.values().all(|old| {
                self.sources
                    .current(&old.source, &batch.extraction.use_scope)
                    .is_ok_and(|now| {
                        now.revision == old.revision && now.availability == old.availability
                    })
            })
    }
    pub fn adopt(&self, batch: AssignmentBatch) -> Result<AssignmentReceipt, TaskError> {
        if !self.live(&batch) {
            return Err(TaskError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        let hash = assignment::digest(&batch)?;
        let scope = &batch.extraction.use_scope;
        let prior = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.operations.get(&batch.operation))
                .cloned()
        } else {
            match self.reader.query(|c| {
                c.query_row(
                    "SELECT request_hash,receipt_json FROM tsk_operations WHERE operation_id=?1",
                    [batch.operation.to_string()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            }) {
                Ok((h, r)) => Some((
                    h,
                    serde_json::from_str(&r).map_err(|_| TaskError::Persistence)?,
                )),
                Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => None,
                Err(_) => return Err(TaskError::Persistence),
            }
        };
        if let Some((prior, receipt)) = prior {
            if prior != hash {
                return Err(TaskError::Conflict);
            }
            return Ok(receipt);
        }
        let mut plan = self.prepare(&batch)?;
        for t in plan.tasks.values_mut() {
            self.stamp_revision(&mut t.record)?;
        }
        if let UseScope::RunOnly { run_id } = scope {
            if !self.plan_live(&batch, &plan) {
                return Err(TaskError::Unavailable);
            }
            let mut states = self.temporary.lock().map_err(|_| TaskError::Persistence)?;
            let state = states.entry(*run_id).or_default();
            for (id, t) in plan.tasks {
                state
                    .history
                    .insert((id, t.record.task.revision.number), t.record.clone());
                state.tasks.insert(id, t.record);
            }
            for c in plan.candidates {
                state.candidates.insert(c.candidate_id, c);
            }
            state
                .operations
                .insert(batch.operation, (hash, plan.receipt.clone()));
            return Ok(plan.receipt);
        }
        let spec = CommandSpec {
            idempotency_key: format!("tsk:assignment:{}", batch.operation),
            input_hash: hash.clone(),
            epochs: batch.extraction.processing_epochs.clone(),
            compare_and_swap: plan
                .tasks
                .iter()
                .map(|(id, t)| CompareAndSwap {
                    entity_key: format!("task:{id}"),
                    expected_revision: t.expected,
                })
                .collect(),
        };
        let written=self.writer.command(&spec,||{if self.plan_live(&batch,&plan){Ok(())}else{Err(StorageError::Rejected("task_inputs_unavailable".into()))}},|tx|{
            for (id,t)in &plan.tasks {
                Self::write_active_revision(tx, &t.record)?;
                tx.emit(if t.created{"task.created"}else{"task.changed"},json!({"task_id":id,"revision":t.record.task.revision,"dispatch_execution":false}))?;
            }
            for candidate in &plan.candidates {let changed=tx.execute("INSERT INTO tsk_candidates VALUES(?1,?2,?3,?4) ON CONFLICT(candidate_key) DO UPDATE SET candidate_json=excluded.candidate_json WHERE tsk_candidates.candidate_id=excluded.candidate_id",rusqlite::params![candidate.candidate_id.to_string(),candidate.source.source.idempotency_key(),serde_json::to_string(candidate).unwrap(),Self::candidate_key(candidate).unwrap()])?;if changed!=1{return Err(StorageError::Conflict);}tx.emit("task.candidate.changed",json!({"candidate_id":candidate.candidate_id,"dispatch_execution":false}))?;}
            tx.execute("INSERT INTO tsk_operations VALUES(?1,?2,?3)",rusqlite::params![batch.operation.to_string(),hash,serde_json::to_string(&plan.receipt).unwrap()])?;
            Ok(serde_json::to_value(&plan.receipt).unwrap())
        }).map_err(|e|match e{StorageError::Rejected(_)=>TaskError::Unavailable,StorageError::Conflict=>TaskError::Conflict,_=>TaskError::Persistence})?;
        serde_json::from_value(written.result).map_err(|_| TaskError::Persistence)
    }
    fn write_active_revision(tx: &TxContext<'_>, record: &TaskRecord) -> memoweave_storage::Result<()> {
        let task = &record.task;
        let id = task.task_id.to_string();
        let encode = |_| StorageError::Rejected("task_encoding".into());
        let body = serde_json::to_string(record).map_err(encode)?;
        tx.execute(
            "INSERT INTO tsk_tasks VALUES(?1,?2,?3,?4,?5) ON CONFLICT(task_id) DO UPDATE SET current_json=excluded.current_json,project_id=excluded.project_id,assignee_id=excluded.assignee_id,state=excluded.state",
            rusqlite::params![id, body, task.project.map(|value| value.to_string()), task.assignee.map(|value| value.to_string()), serde_json::to_string(&task.state).map_err(encode)?],
        )?;
        tx.execute("INSERT INTO tsk_task_history VALUES(?1,?2,?3)", rusqlite::params![id, task.revision.number as i64, body])?;
        tx.execute("DELETE FROM tsk_origins WHERE task_id=?1", [&id])?;
        for origin in &record.origins {
            let key = Self::origin_key(record, origin).map_err(|_| StorageError::Rejected("task_origin".into()))?;
            tx.execute("INSERT INTO tsk_origins VALUES(?1,?2,?3,?4,?5,?6,?7)", rusqlite::params![key, id, origin.source.source.idempotency_key(), origin.unit_key, origin.goal_key, origin.canonical_family, serde_json::to_string(origin).map_err(encode)?])?;
        }
        Ok(())
    }
    /// A bounded scan; the Core can page and sort visible tasks for its UI.
    pub fn list(
        &self,
        scope: &UseScope,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<TaskRecord>, TaskError> {
        if limit == 0 || limit > 200 {
            return Err(TaskError::Invalid);
        }
        let records = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .map_or(vec![], |s| {
                    s.tasks
                        .values()
                        .filter(|r| r.redirected_to.is_none())
                        .skip(offset as usize)
                        .take(limit as usize)
                        .cloned()
                        .collect()
                })
        } else {
            self.reader
                .query(|c| {
                    c.query_map(
                        "SELECT current_json FROM tsk_tasks WHERE NOT EXISTS(SELECT 1 FROM tsk_redirects d WHERE d.old_task_id=tsk_tasks.task_id) ORDER BY task_id LIMIT ?1 OFFSET ?2",
                        rusqlite::params![limit, offset],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| TaskError::Persistence)?
                .into_iter()
                .map(|raw| {
                    serde_json::from_str::<TaskRecord>(&raw).map_err(|_| TaskError::Persistence)
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        Ok(records
            .into_iter()
            .filter(|r| r.task.use_scope == *scope && self.record_live(r))
            .collect())
    }
    pub fn candidates(&self, scope: &UseScope) -> Result<Vec<TaskCandidate>, TaskError> {
        self.candidates_filtered(scope, None)
    }
    /// Filter before the bounded read; a busy unrelated source cannot hide this
    /// source's candidates behind the global first page.
    pub fn candidates_for_source(
        &self,
        scope: &UseScope,
        source: &SourceRef,
    ) -> Result<Vec<TaskCandidate>, TaskError> {
        self.candidates_filtered(scope, Some(source))
    }
    fn candidates_filtered(
        &self,
        scope: &UseScope,
        source: Option<&SourceRef>,
    ) -> Result<Vec<TaskCandidate>, TaskError> {
        let candidates = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .map_or(vec![], |s| {
                    s.candidates
                        .values()
                        .filter(|c| {
                            c.resolution.is_none() && source.is_none_or(|s| c.source.source == *s)
                        })
                        .take(200)
                        .cloned()
                        .collect()
                })
        } else {
            self.reader
                .query(|c| {
                    if let Some(source)=source {return c.query_map("SELECT candidate_json FROM tsk_candidates WHERE source_key=?1 AND json_extract(candidate_json,'$.resolution') IS NULL ORDER BY candidate_id LIMIT 200",[source.idempotency_key()],|r|r.get::<_,String>(0));}
                    c.query_map(
                        "SELECT candidate_json FROM tsk_candidates WHERE json_extract(candidate_json,'$.resolution') IS NULL ORDER BY candidate_id LIMIT 200",
                        [],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| TaskError::Persistence)?
                .into_iter()
                .map(|raw| {
                    serde_json::from_str::<TaskCandidate>(&raw).map_err(|_| TaskError::Persistence)
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        Ok(candidates
            .into_iter()
            .filter(|c| {
                c.resolution.is_none()
                    && c.use_scope == *scope
                    && self.source_allowed(&c.source.source)
                    && assignment::proposal_evidence(&c.proposal)
                        .iter()
                        .all(|e| self.source_allowed(&e.source))
                    && self
                        .sources
                        .resolve(&c.proposal.quote.evidence, scope)
                        .is_ok_and(|r| {
                            r.current_revision == c.proposal.quote.evidence.source_revision
                        })
                    && c.proposal.context_dependencies.iter().all(|e| {
                        self.sources
                            .resolve(e, scope)
                            .is_ok_and(|r| r.current_revision == e.source_revision)
                    })
            })
            .collect())
    }
    pub fn end_run(&self, run: RunId) -> Result<(), TaskError> {
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        self.temporary
            .lock()
            .map_err(|_| TaskError::Persistence)?
            .remove(&run);
        Ok(())
    }
}
