//! Restore authenticated task history and its live heads in a private candidate.
use super::*;
use chrono::{DateTime, Utc};
use memoweave_domain::ports::{PortableKind, PortableObject};
use memoweave_storage::{InitialRevision, TxContext};
use rusqlite::params;
use std::ops::Bound::{Excluded, Unbounded};

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRecoveryControl {
    tasks: BTreeMap<EntityId, TaskTimeline>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskTimeline {
    head: Option<RevisionRef>,
    head_available: bool,
    revisions: BTreeMap<u64, TaskPoint>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskPoint {
    revision: RevisionRef,
    known_at: Option<DateTime<Utc>>,
    body_sha256: Option<String>,
}

impl TaskRecoveryControl {
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Sign the selection boundary even for a revision that cannot be
    /// transferred. Otherwise an earlier "pending" task could become current.
    pub fn collect(
        repo: &TaskRepository,
        sources: &[SourceRef],
        task_allowed: impl Fn(EntityId) -> bool,
        event_allowed: impl Fn(EntityId) -> bool,
    ) -> Result<Self, TaskError> {
        let selected = sources
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let history =
            repo.reader
                .query(|db| {
                    db.query_map(
            "SELECT record_json FROM tsk_task_history ORDER BY task_id,number LIMIT 100001",
            [], |row| row.get::<_, String>(0),
        )
                })
                .map_err(persistence)?;
        if history.len() > 100_000 {
            return Err(TaskError::Unavailable);
        }
        let records = history
            .iter()
            .map(|raw| decode(raw))
            .collect::<Result<Vec<TaskRecord>, _>>()?;
        let related = records
            .iter()
            .filter(|record| {
                TaskRepository::lifecycle_references(record)
                    .iter()
                    .any(|e| selected.contains(&e.source.idempotency_key()))
                    && task_allowed(record.task.task_id)
            })
            .map(|record| record.task.task_id)
            .collect::<BTreeSet<_>>();
        let mut control = Self::default();
        for record in records.iter().filter(|r| related.contains(&r.task.task_id)) {
            validate_record(record)?;
            let proof = TaskRepository::lifecycle_references(record)
                .iter()
                .all(|e| selected.contains(&e.source.idempotency_key()))
                && repo.recovery_evidence_live(record, true)
                && record
                    .stage_evidence
                    .iter()
                    .all(|proof| event_allowed(proof.event));
            let timeline = control.tasks.entry(record.task.task_id).or_default();
            if timeline
                .revisions
                .insert(
                    record.task.revision.number,
                    TaskPoint {
                        revision: record.task.revision.clone(),
                        known_at: record.recorded_at.as_ref().map(|at| at.utc),
                        body_sha256: proof.then(|| assignment::digest(record)).transpose()?,
                    },
                )
                .is_some()
            {
                return Err(TaskError::Conflict);
            }
        }
        let ids = serde_json::to_string(&related).map_err(persistence)?;
        let heads = repo
            .reader
            .query(|db| {
                db.query_map(
            "SELECT current_json FROM tsk_tasks WHERE task_id IN (SELECT value FROM json_each(?1))",
            [ids], |row| row.get::<_, String>(0),
        )
            })
            .map_err(persistence)?;
        for raw in heads {
            let record: TaskRecord = decode(&raw)?;
            validate_record(&record)?;
            let timeline = control
                .tasks
                .get_mut(&record.task.task_id)
                .ok_or(TaskError::Conflict)?;
            let head = &record.task.revision;
            let Some((_, latest)) = timeline.revisions.last_key_value() else {
                return Err(TaskError::Conflict);
            };
            if latest.revision != *head {
                return Err(TaskError::Conflict);
            }
            timeline.head_available = latest.body_sha256.as_ref().is_some_and(|hash| {
                assignment::digest(&record).is_ok_and(|actual| &actual == hash)
            }) && repo.recovery_evidence_live(&record, false);
            timeline.head = Some(head.clone());
        }
        Ok(control)
    }

    fn point(&self, revision: &RevisionRef) -> Option<&TaskPoint> {
        let point = self
            .tasks
            .get(&revision.entity_id)?
            .revisions
            .get(&revision.number)?;
        (point.revision == *revision).then_some(point)
    }

    pub(super) fn allows_record(&self, record: &TaskRecord, historical: bool) -> bool {
        let revision = &record.task.revision;
        (historical || self.selects(revision, None))
            && self
                .point(revision)
                .and_then(|point| point.body_sha256.as_ref())
                .is_some_and(|hash| assignment::digest(record).is_ok_and(|actual| &actual == hash))
    }

    pub(super) fn selects(&self, revision: &RevisionRef, known_at: Option<&TimeMark>) -> bool {
        let Some(history) = self.tasks.get(&revision.entity_id) else {
            return false;
        };
        let Some(known_at) = known_at else {
            return history.head_available && history.head.as_ref() == Some(revision);
        };
        let Some((_, selected)) = history
            .revisions
            .iter()
            .rev()
            .find(|(_, point)| point.known_at.is_some_and(|at| at <= known_at.utc))
        else {
            return false;
        };
        if selected.revision != *revision {
            return false;
        }
        // A missing or undated successor can delimit this result at an
        // unknown time. Deleting its body cannot extend an earlier status.
        match history
            .revisions
            .range((Excluded(revision.number), Unbounded))
            .next()
        {
            Some((number, point)) => {
                *number == revision.number + 1 && point.known_at.is_some_and(|at| known_at.utc < at)
            }
            None => history.head.as_ref() == Some(revision),
        }
    }
}

#[derive(Default, Serialize)]
pub struct PreparedTasks {
    revisions: BTreeMap<EntityId, BTreeMap<u64, TaskRecord>>,
    heads: BTreeMap<EntityId, u64>,
}

#[derive(Debug, Clone, Copy)]
pub struct TaskRecoveryReceipt {
    pub revisions: usize,
    pub current_tasks: usize,
    pub aliases: usize,
    pub sequence: u64,
}

impl TaskRepository {
    pub fn with_recovery_control(mut self, control: Arc<TaskRecoveryControl>) -> Self {
        self.recovery = Some(control);
        self.published_recovery = false;
        self
    }

    pub fn with_published_recovery(mut self, control: Arc<TaskRecoveryControl>) -> Self {
        self.recovery = Some(control);
        self.published_recovery = true;
        self
    }

    pub fn is_published_revision(&self, revision: &RevisionRef) -> bool {
        self.published_recovery && self.recovery_for(revision).is_some()
    }

    pub(super) fn recovery_for(&self, revision: &RevisionRef) -> Option<&TaskRecoveryControl> {
        self.recovery.as_deref().filter(|control| {
            !self.published_recovery || control.point(revision).is_some()
        })
    }

    pub(super) fn recovery_tracks_task(&self, id: EntityId) -> bool {
        self.recovery.as_ref().is_some_and(|control| {
            !self.published_recovery || control.tasks.contains_key(&id)
        })
    }

    pub(super) fn recovery_evidence_live(&self, record: &TaskRecord, historical: bool) -> bool {
        let evidence = Self::lifecycle_references(record);
        !evidence.is_empty()
            && evidence.iter().all(|reference| {
                self.source_allowed(&reference.source)
                    && self
                        .sources
                        .resolve(reference, &record.task.use_scope)
                        .is_ok_and(|source| {
                            historical || source.current_revision == reference.source_revision
                        })
            })
    }

    pub fn prepare_recovery(
        &self,
        objects: impl IntoIterator<Item = PortableObject>,
    ) -> Result<PreparedTasks, TaskError> {
        let control = self.recovery.as_ref().ok_or(TaskError::Unavailable)?;
        let mut prepared = PreparedTasks::default();
        for object in objects {
            if object.module_id != "TSK" || object.kind != PortableKind::Task {
                return Err(TaskError::Invalid);
            }
            let Some(point) = control.point(&object.revision) else {
                continue;
            };
            if point.body_sha256.is_none() {
                continue;
            }
            let record: TaskRecord =
                serde_json::from_value(object.body).map_err(|_| TaskError::Invalid)?;
            validate_record(&record)?;
            if record.task.revision != object.revision || !control.allows_record(&record, true) {
                return Err(TaskError::Conflict);
            }
            if !self.record_live_at(&record, true) {
                continue;
            }
            let revision = &record.task.revision;
            let id = revision.entity_id;
            if self.record_live(&record) {
                prepared.heads.insert(id, revision.number);
            }
            if prepared
                .revisions
                .entry(id)
                .or_default()
                .insert(revision.number, record)
                .is_some()
            {
                return Err(TaskError::Conflict);
            }
        }
        // Do not revive an alias when its signed target is no longer present.
        let mut orphaned = Vec::new();
        for (id, number) in &prepared.heads {
            let mut next = prepared.revisions[id][number].redirected_to;
            let mut seen = BTreeSet::from([*id]);
            while let Some(target) = next {
                if !seen.insert(target) || seen.len() >= 32 {
                    return Err(TaskError::Conflict);
                }
                let Some(revision) = prepared.heads.get(&target) else {
                    orphaned.push(*id);
                    break;
                };
                next = prepared.revisions[&target][revision].redirected_to;
            }
        }
        for id in orphaned {
            prepared.heads.remove(&id);
        }
        Ok(prepared)
    }

    pub fn restore_candidate(
        &self,
        operation: RunId,
        prepared: &PreparedTasks,
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<TaskRecoveryReceipt, TaskError> {
        let allowed = || {
            live()
                && prepared
                    .revisions
                    .values()
                    .flat_map(|rows| rows.values())
                    .all(|row| self.record_live_at(row, true))
                && prepared.heads().all(|row| self.record_live(row))
        };
        if !allowed() {
            return Err(TaskError::Unavailable);
        }
        let revisions = prepared.revisions.values().map(BTreeMap::len).sum();
        let aliases = prepared
            .heads()
            .filter(|row| row.redirected_to.is_some())
            .count();
        let sequence = if revisions == 0 {
            self.writer.memory_seq().map_err(persistence)?
        } else {
            let initial = prepared
                .revisions
                .iter()
                .map(|(id, rows)| InitialRevision {
                    entity_key: format!("task:{id}"),
                    revision: *rows.last_key_value().unwrap().0,
                })
                .collect::<Vec<_>>();
            self.writer
                .restore_command(
                    &CommandSpec {
                        idempotency_key: format!("tsk:restore:{operation}"),
                        input_hash: assignment::digest(prepared)?,
                        epochs,
                        compare_and_swap: vec![],
                    },
                    &initial,
                    || {
                        allowed()
                            .then_some(())
                            .ok_or_else(|| StorageError::Rejected("task_restore_revoked".into()))
                    },
                    |tx| prepared.insert(tx),
                )
                .map_err(|error| match error {
                    StorageError::Conflict => TaskError::Conflict,
                    StorageError::Rejected(_) => TaskError::Unavailable,
                    _ => TaskError::Persistence,
                })?
                .memory_seq
        };
        Ok(TaskRecoveryReceipt {
            revisions,
            aliases,
            current_tasks: prepared.heads.len() - aliases,
            sequence,
        })
    }
}

impl PreparedTasks {
    fn heads(&self) -> impl Iterator<Item = &TaskRecord> {
        self.heads
            .iter()
            .map(|(id, number)| &self.revisions[id][number])
    }

    fn insert(&self, tx: &TxContext<'_>) -> memoweave_storage::Result<serde_json::Value> {
        for (id, rows) in &self.revisions {
            for (number, record) in rows {
                tx.execute(
                    "INSERT INTO tsk_task_history VALUES(?1,?2,?3)",
                    params![id.to_string(), *number as i64, encoded(record)?],
                )?;
            }
        }
        for row in self.heads() {
            let id = row.task.task_id.to_string();
            tx.execute(
                "INSERT INTO tsk_tasks VALUES(?1,?2,?3,?4,?5)",
                params![
                    id,
                    encoded(row)?,
                    row.task.project.map(|p| p.to_string()),
                    row.task.assignee.map(|p| p.to_string()),
                    encoded(&row.task.state)?,
                ],
            )?;
            if let Some(target) = row.redirected_to {
                tx.execute(
                    "INSERT INTO tsk_redirects VALUES(?1,?2)",
                    params![id, target.to_string()],
                )?;
            } else {
                for origin in &row.origins {
                    let key = TaskRepository::origin_key(row, origin)
                        .map_err(|_| StorageError::Conflict)?;
                    tx.execute(
                        "INSERT INTO tsk_origins VALUES(?1,?2,?3,?4,?5,?6,?7)",
                        params![
                            key,
                            id,
                            origin.source.source.idempotency_key(),
                            origin.unit_key,
                            origin.goal_key,
                            origin.canonical_family,
                            encoded(origin)?,
                        ],
                    )?;
                }
            }
        }
        tx.emit(
            "task.restore.committed",
            json!({"heads": self.heads.len(), "dispatch_execution": false}),
        )?;
        Ok(json!(true))
    }
}

fn validate_record(record: &TaskRecord) -> Result<(), TaskError> {
    let task = &record.task;
    if task.schema_version != 1
        || task.use_scope != UseScope::LongTerm
        || task.task_id != task.revision.entity_id
        || !(1..=MAX_WIRE_INTEGER).contains(&task.revision.number)
        || record
            .recorded_at
            .as_ref()
            .is_some_and(|at| at.validate().is_err())
        || record.redirected_to == Some(task.task_id)
    {
        return Err(TaskError::Invalid);
    }
    Ok(())
}

fn persistence(_: impl std::fmt::Display) -> TaskError {
    TaskError::Persistence
}

fn encoded(value: &impl Serialize) -> memoweave_storage::Result<String> {
    serde_json::to_string(value).map_err(|_| StorageError::Conflict)
}

fn decode<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, TaskError> {
    serde_json::from_str(raw).map_err(persistence)
}
