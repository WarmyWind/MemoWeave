//! Source-bound local project corrections. Original observations remain
//! immutable; current and as-known projections use explicit review revisions.
use crate::{UnderstandingError, outcomes::WorkEventRecord};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_policy::UseScope;
use memoweave_storage::{
    CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView, StorageError,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

pub fn project_review_migration() -> Migration {
    Migration {
        owner: "UND",
        version: 3,
        tables: &[
            "und_project_reviews",
            "und_project_review_operations",
            "und_project_review_denials",
        ],
        sql: "CREATE TABLE und_project_reviews(event_id TEXT NOT NULL,number INTEGER NOT NULL,known_ms INTEGER NOT NULL,body_json TEXT NOT NULL,PRIMARY KEY(event_id,number)); CREATE INDEX und_project_review_known ON und_project_reviews(event_id,known_ms,number); CREATE TABLE und_project_review_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,body_json TEXT NOT NULL); CREATE TABLE und_project_review_denials(event_id TEXT PRIMARY KEY,revision_json TEXT NOT NULL,known_ms INTEGER NOT NULL,first_known_ms INTEGER NOT NULL);",
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectReviewIntent {
    pub operation: RunId,
    pub event: EntityId,
    pub expected_fingerprint: String,
    pub expected_review: Option<RevisionRef>,
    pub project: Option<EntityId>,
    pub use_scope: UseScope,
    pub epochs: Epochs,
    pub known_at: TimeMark,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectReviewCommand {
    pub intent: ProjectReviewIntent,
    pub confirmation: EvidenceRef,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ProjectReview {
    pub revision: RevisionRef,
    pub command: ProjectReviewCommand,
    pub dependencies: Vec<EvidenceRef>,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProjectReviewContract {
    pub command: ProjectReviewCommand,
    pub review: ProjectReview,
}
pub fn project_review_confirmation(intent: &ProjectReviewIntent) -> String {
    serde_json::to_string(intent).expect("data-only project review intent")
}
pub type ProjectReviewGate = Arc<dyn Fn(&ProjectReviewCommand) -> bool + Send + Sync>;
pub type ReviewRunGate = Arc<dyn Fn(RunId) -> bool + Send + Sync>;
#[derive(Default)]
struct TemporaryReviews {
    runs: BTreeMap<RunId, Vec<ProjectReview>>,
    closed: BTreeSet<RunId>,
}
pub struct ProjectReviewStore {
    writer: ModuleWriter,
    reader: ReadView,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    gate: ProjectReviewGate,
    run_gate: Option<ReviewRunGate>,
    edits: Mutex<()>,
    temporary: Mutex<TemporaryReviews>,
}
fn fail(_: impl std::fmt::Display) -> UnderstandingError {
    UnderstandingError::Persistence
}
impl ProjectReviewStore {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        gate: ProjectReviewGate,
    ) -> Result<Self, UnderstandingError> {
        reader
            .query(|c| {
                c.query_row("SELECT count(*) FROM und_project_reviews", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .map_err(fail)?;
        Ok(Self {
            writer,
            reader,
            sources,
            memory,
            gate,
            run_gate: None,
            edits: Mutex::new(()),
            temporary: Mutex::new(TemporaryReviews::default()),
        })
    }
    /// A persistent lifecycle owner can deny retired runs without a second
    /// in-memory tombstone per closed run here.
    pub fn with_run_gate(mut self, gate: ReviewRunGate) -> Self {
        self.run_gate = Some(gate);
        self
    }
    fn run_open(&self, run: RunId, temporary: &TemporaryReviews) -> bool {
        !temporary.closed.contains(&run) && self.run_gate.as_ref().is_none_or(|gate| gate(run))
    }
    fn raw(
        &self,
        event: EntityId,
        scope: &UseScope,
        at: Option<&TimeMark>,
    ) -> Result<Option<ProjectReview>, UnderstandingError> {
        if let UseScope::RunOnly { run_id } = scope {
            let temporary = self.temporary.lock().map_err(fail)?;
            if !self.run_open(*run_id, &temporary) {
                return Err(UnderstandingError::Unavailable);
            }
            return Ok(temporary.runs.get(run_id).and_then(|items| {
                items
                    .iter()
                    .filter(|r| {
                        r.command.intent.event == event
                            && at.is_none_or(|at| r.command.intent.known_at.utc <= at.utc)
                    })
                    .max_by_key(|r| r.revision.number)
                    .cloned()
            }));
        }
        let denied = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT revision_json,first_known_ms FROM und_project_review_denials WHERE event_id=?1",
                    [event.to_string()],
                    |r| Ok((r.get::<_, String>(0)?,r.get::<_,i64>(1)?)),
                )
            })
            .map_err(fail)?;
        let rows=self.reader.query(|c|c.query_map("SELECT body_json FROM und_project_reviews WHERE event_id=?1 AND (?2 IS NULL OR known_ms<=?2) ORDER BY number DESC LIMIT 1",rusqlite::params![event.to_string(),at.map(|a|a.utc.timestamp_millis())],|r|r.get::<_,String>(0))).map_err(fail)?;
        let selected: Option<ProjectReview> = rows
            .first()
            .map(|raw| serde_json::from_str(raw).map_err(fail))
            .transpose()?;
        if let Some((revision, first_known)) = denied.first() {
            let retired: RevisionRef = serde_json::from_str(revision).map_err(fail)?;
            if !selected
                .as_ref()
                .is_some_and(|r| r.revision.number > retired.number)
            {
                if at.is_some_and(|at| at.utc.timestamp_millis() < *first_known) {
                    return Ok(None);
                }
                return Err(UnderstandingError::Unavailable);
            }
        }
        Ok(selected)
    }
    fn proof(&self, command: &ProjectReviewCommand) -> bool {
        crate::lifecycle::references_allowed(&self.reader, &[&command.confirmation])
            && self
                .sources
                .resolve(&command.confirmation, &command.intent.use_scope)
                .is_ok_and(|r| {
                    r.source_kind == SourceKind::UserCorrection
                        && r.current_revision == command.confirmation.source_revision
                        && r.exact_text.as_deref()
                            == Some(project_review_confirmation(&command.intent).as_str())
                })
    }
    fn head_state(
        &self,
        event: EntityId,
        scope: &UseScope,
    ) -> Result<(Option<RevisionRef>, Option<i64>), UnderstandingError> {
        if let Ok(Some(previous)) = self.raw(event, scope, None) {
            return Ok((
                Some(previous.revision),
                Some(previous.command.intent.known_at.utc.timestamp_millis()),
            ));
        }
        if matches!(scope, UseScope::LongTerm) {
            let denied=self.reader.query(|c|c.query_map("SELECT revision_json,known_ms FROM und_project_review_denials WHERE event_id=?1",[event.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))).map_err(fail)?;
            if let Some((revision, known)) = denied.first() {
                return Ok((
                    Some(serde_json::from_str(revision).map_err(fail)?),
                    Some(*known),
                ));
            }
        }
        let previous = self.raw(event, scope, None)?;
        Ok((
            previous.as_ref().map(|r| r.revision.clone()),
            previous
                .as_ref()
                .map(|r| r.command.intent.known_at.utc.timestamp_millis()),
        ))
    }
    pub fn head_revision(
        &self,
        event: EntityId,
        scope: &UseScope,
    ) -> Result<Option<RevisionRef>, UnderstandingError> {
        Ok(self.head_state(event, scope)?.0)
    }
    pub fn current(
        &self,
        event: EntityId,
        scope: &UseScope,
        known_at: Option<&TimeMark>,
    ) -> Result<Option<ProjectReview>, UnderstandingError> {
        if known_at.is_some_and(|a| a.validate().is_err()) {
            return Err(UnderstandingError::Invalid);
        }
        let review = self.raw(event, scope, known_at)?;
        if let Some(r) = &review
            && (r.command.intent.use_scope != *scope
                || !self.proof(&r.command)
                || r.command.intent.project.is_some_and(|p| {
                    !self.memory.entity(p).is_ok_and(|e| {
                        e.entity.kind == EntityKind::Project && e.entity.redirected_to.is_none()
                    })
                })
                || r.dependencies
                    .iter()
                    .any(|e| self.sources.resolve(e, scope).is_err()))
        {
            return Err(UnderstandingError::Unavailable);
        }
        Ok(review)
    }
    pub(crate) fn correct(
        &self,
        target: &WorkEventRecord,
        command: ProjectReviewCommand,
        live: &dyn Fn() -> bool,
    ) -> Result<ProjectReview, UnderstandingError> {
        let _edit = self.edits.lock().map_err(fail)?;
        let intent = &command.intent;
        if intent.event != target.id
            || intent.expected_fingerprint != target.fingerprint
            || intent.expected_fingerprint.len() != 64
            || intent.use_scope != target.event.use_scope
            || intent.known_at.validate().is_err()
            || intent.epochs.validate().is_err()
            || intent.known_at.utc < target.known_at.utc
            || !live()
            || !(self.gate)(&command)
            || !self.proof(&command)
            || intent.project.is_some_and(|p| {
                !self.memory.entity(p).is_ok_and(|e| {
                    e.entity.kind == EntityKind::Project && e.entity.redirected_to.is_none()
                })
            })
        {
            return Err(UnderstandingError::Invalid);
        }
        let raw = serde_json::to_string(&command).map_err(fail)?;
        let hash = format!("{:x}", Sha256::digest(raw.as_bytes()));
        if let UseScope::RunOnly { run_id } = intent.use_scope {
            let temp = self.temporary.lock().map_err(fail)?;
            if !self.run_open(run_id, &temp) {
                return Err(UnderstandingError::Unavailable);
            }
            if let Some(rows) = temp.runs.get(&run_id)
                && let Some(old) = rows
                    .iter()
                    .find(|r| r.command.intent.operation == intent.operation)
            {
                return if serde_json::to_string(&old.command).ok() == Some(raw.clone())
                    && rows
                        .iter()
                        .filter(|r| r.revision.entity_id == intent.event)
                        .max_by_key(|r| r.revision.number)
                        .is_some_and(|head| head.revision == old.revision)
                {
                    Ok(old.clone())
                } else {
                    Err(UnderstandingError::Invalid)
                };
            }
        }
        if !matches!(intent.use_scope, UseScope::RunOnly { .. }) {
            let rows=self.reader.query(|c|c.query_map("SELECT input_hash,body_json FROM und_project_review_operations WHERE operation_id=?1",[intent.operation.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(fail)?;
            if let Some((old, body)) = rows.first() {
                if old != &hash {
                    return Err(UnderstandingError::Invalid);
                }
                let r: ProjectReview = serde_json::from_str(body).map_err(fail)?;
                let current = self.current(intent.event, &intent.use_scope, None)?;
                if current.as_ref().map(|r| &r.revision) != Some(&r.revision) {
                    return Err(UnderstandingError::Unavailable);
                }
                return Ok(r);
            }
        }
        // A withdrawn proof is not an instruction to restore the previous
        // project. New explicit feedback can replace it using its CAS token.
        let (head, previous_known) = self.head_state(intent.event, &intent.use_scope)?;
        if head.as_ref() != intent.expected_review.as_ref()
            || previous_known.is_some_and(|ms| ms > intent.known_at.utc.timestamp_millis())
        {
            return Err(UnderstandingError::Unavailable);
        }
        let number = head.as_ref().map_or(1, |r| r.number + 1);
        if number > MAX_WIRE_INTEGER {
            return Err(UnderstandingError::Invalid);
        }
        let review = ProjectReview {
            revision: RevisionRef {
                entity_id: target.id,
                revision_id: RevisionId::new(),
                number,
            },
            command: command.clone(),
            dependencies: target
                .event
                .evidence
                .iter()
                .map(|f| f.reference.clone())
                .collect(),
        };
        let guard = || {
            live()
                && (self.gate)(&command)
                && self.proof(&command)
                && review
                    .dependencies
                    .iter()
                    .all(|e| self.sources.resolve(e, &intent.use_scope).is_ok())
        };
        if let UseScope::RunOnly { run_id } = intent.use_scope {
            let mut temp = self.temporary.lock().map_err(fail)?;
            if !self.run_open(run_id, &temp)
                || temp.runs.len() + temp.closed.len() >= 64 && !temp.runs.contains_key(&run_id)
                || temp.runs.get(&run_id).is_some_and(|r| r.len() >= 4096)
                || !guard()
            {
                return Err(UnderstandingError::Unavailable);
            }
            let rows = temp.runs.entry(run_id).or_default();
            if let Some(old) = rows
                .iter()
                .find(|r| r.command.intent.operation == intent.operation)
            {
                return if serde_json::to_string(&old.command).ok() == Some(raw) {
                    Ok(old.clone())
                } else {
                    Err(UnderstandingError::Invalid)
                };
            }
            rows.push(review.clone());
            return Ok(review);
        }
        let spec = CommandSpec {
            idempotency_key: format!("und:project-review:{}", intent.operation),
            input_hash: hash.clone(),
            epochs: intent.epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("project-review:{}", target.id),
                expected_revision: head.as_ref().map_or(0, |r| r.number),
            }],
        };
        let body = serde_json::to_string(&review).map_err(fail)?;
        self.writer
            .command(
                &spec,
                || {
                    if guard() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("project-review-revoked".into()))
                    }
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO und_project_reviews VALUES(?1,?2,?3,?4)",
                        rusqlite::params![
                            target.id.to_string(),
                            number as i64,
                            intent.known_at.utc.timestamp_millis(),
                            body
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO und_project_review_operations VALUES(?1,?2,?3)",
                        [intent.operation.to_string(), hash, body],
                    )?;
                    tx.emit(
                        "work.project.corrected",
                        json!({"event":target.id,"revision":review.revision}),
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(fail)?;
        Ok(review)
    }
    pub fn end_run(&self, run: RunId) -> Result<(), UnderstandingError> {
        let mut temp = self.temporary.lock().map_err(fail)?;
        if let Some(active) = &self.run_gate {
            if active(run) {
                return Err(UnderstandingError::Unavailable);
            }
            temp.runs.remove(&run);
            return Ok(());
        }
        if temp.runs.len() + temp.closed.len() >= 64
            && !temp.runs.contains_key(&run)
            && !temp.closed.contains(&run)
        {
            return Err(UnderstandingError::Unavailable);
        }
        temp.closed.insert(run);
        temp.runs.remove(&run);
        Ok(())
    }
    pub(crate) fn inspect(
        &self,
        c: &ports::LifecycleCommand,
    ) -> Result<Vec<ports::LifecycleDependency>, UnderstandingError> {
        let affected = self.sources.lifecycle_affected(&c.targets).map_err(fail)?;
        let rows = self
            .reader
            .query(|db| {
                db.query_map("SELECT body_json FROM und_project_reviews", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(fail)?;
        let mut out = BTreeMap::new();
        for raw in rows {
            let r: ProjectReview = serde_json::from_str(&raw).map_err(fail)?;
            if affected.includes(&r.command.confirmation)
                || c.targets.contains(&r.command.confirmation.source)
                || r.dependencies
                    .iter()
                    .any(|e| affected.includes(e) || c.targets.contains(&e.source))
            {
                out.insert(
                    r.revision.entity_id,
                    ports::LifecycleDependency {
                        object_id: r.revision.entity_id,
                        revision: Some(r.revision),
                        sources: r
                            .dependencies
                            .iter()
                            .map(|e| e.source.clone())
                            .chain(std::iter::once(r.command.confirmation.source.clone()))
                            .collect(),
                        canonical_groups: vec![],
                    },
                );
            }
        }
        Ok(out.into_values().collect())
    }
    pub(crate) fn clean_checked(
        &self,
        c: &ports::LifecycleCommand,
        gate: &dyn Fn(&ports::LifecycleCommand) -> bool,
    ) -> Result<(), UnderstandingError> {
        if !gate(c) {
            return Err(UnderstandingError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(fail)?;
        let ids = self
            .inspect(c)?
            .into_iter()
            .map(|d| d.object_id)
            .collect::<BTreeSet<_>>();
        if ids.is_empty() {
            return Ok(());
        }
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(c).map_err(fail)?));
        let spec = CommandSpec {
            idempotency_key: format!("und:project-review-clean:{}", c.operation_id),
            input_hash: hash,
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || if gate(c) { Ok(()) } else { Err(StorageError::Rejected("understanding_lifecycle_revoked".into())) },
                |tx| {
                    for id in &ids {
                        let rows=tx.query_map("SELECT body_json FROM und_project_reviews WHERE event_id=?1 ORDER BY number DESC LIMIT 1",[id.to_string()],|r|r.get::<_,String>(0))?;
                        let head:ProjectReview=serde_json::from_str(&rows[0]).map_err(|_|StorageError::Conflict)?;
                        let first_known:i64=tx.query_row("SELECT MIN(known_ms) FROM und_project_reviews WHERE event_id=?1",[id.to_string()],|r|r.get(0))?;
                        tx.execute(
                            "INSERT INTO und_project_review_denials VALUES(?1,?2,?3,?4) ON CONFLICT(event_id) DO UPDATE SET revision_json=excluded.revision_json,known_ms=excluded.known_ms,first_known_ms=MIN(first_known_ms,excluded.first_known_ms)",
                            rusqlite::params![id.to_string(),serde_json::to_string(&head.revision).map_err(|_|StorageError::Conflict)?,head.command.intent.known_at.utc.timestamp_millis(),first_known],
                        )?;
                        tx.execute(
                            "DELETE FROM und_project_reviews WHERE event_id=?1",
                            [id.to_string()],
                        )?;
                        tx.execute("DELETE FROM und_project_review_operations WHERE json_extract(body_json,'$.revision.entity_id')=?1",[id.to_string()])?;
                    }
                    Ok(json!(true))
                },
            )
            .map_err(fail)?;
        Ok(())
    }

    pub(crate) fn expire_matching(
        &self,
        spec: &CommandSpec,
        removed_events: &BTreeSet<EntityId>,
        affected: &dyn Fn(&EvidenceRef) -> bool,
        live: &dyn Fn() -> bool,
    ) -> Result<(), UnderstandingError> {
        let _edit = self.edits.lock().map_err(fail)?;
        if !live() {
            return Err(UnderstandingError::Unavailable);
        }
        let matches = |row: &ProjectReview| {
            removed_events.contains(&row.revision.entity_id)
                || affected(&row.command.confirmation)
                || row.dependencies.iter().any(affected)
        };
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT body_json FROM und_project_reviews ORDER BY event_id,number",
                    [],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(fail)?;
        let mut retired = BTreeMap::new();
        let mut revisions = Vec::new();
        for raw in rows {
            let row: ProjectReview = serde_json::from_str(&raw).map_err(fail)?;
            if matches(&row) {
                retired.insert(
                    row.revision.entity_id,
                    (
                        row.revision.clone(),
                        row.command.intent.known_at.utc.timestamp_millis(),
                    ),
                );
                revisions.push(row.revision);
            }
        }
        if !revisions.is_empty() {
            self.writer.command(spec, || {
                if live() { Ok(()) } else { Err(StorageError::Rejected("review-text-expiry-revoked".into())) }
            }, |tx| {
                for (event, (revision, known)) in &retired {
                    let key = event.to_string();
                    let first: i64 = tx.query_row(
                        "SELECT MIN(known_ms) FROM und_project_reviews WHERE event_id=?1", [&key], |row| row.get(0),
                    )?;
                    let body = serde_json::to_string(revision).map_err(|_| StorageError::Conflict)?;
                    tx.execute(
                        "INSERT INTO und_project_review_denials VALUES(?1,?2,?3,?4)
                         ON CONFLICT(event_id) DO UPDATE SET
                           revision_json=CASE WHEN json_extract(excluded.revision_json,'$.number')>json_extract(revision_json,'$.number') THEN excluded.revision_json ELSE revision_json END,
                           known_ms=MAX(known_ms,excluded.known_ms),first_known_ms=MIN(first_known_ms,excluded.first_known_ms)",
                        rusqlite::params![key, body, known, first],
                    )?;
                }
                for r in &revisions {
                    tx.execute("DELETE FROM und_project_reviews WHERE event_id=?1 AND number=?2", rusqlite::params![r.entity_id.to_string(), r.number as i64])?;
                    tx.execute("DELETE FROM und_project_review_operations WHERE json_extract(body_json,'$.revision.revision_id')=?1", [r.revision_id.to_string()])?;
                }
                Ok(json!(true))
            }).map_err(fail)?;
        }
        for rows in self.temporary.lock().map_err(fail)?.runs.values_mut() {
            rows.retain(|row| !matches(row));
        }
        Ok(())
    }
}
