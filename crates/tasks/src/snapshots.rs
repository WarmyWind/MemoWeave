//! Provider-owned current/history selection, never a cross-module SQL reader.
use super::*;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRevisionSnapshot {
    pub revisions: Vec<RevisionRef>,
    pub unknown_knowledge_time: Vec<EntityId>,
}
impl TaskRepository {
    /// Internal dependency token, not permission to display the task body.
    pub fn current_revision_token(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<RevisionRef, TaskError> {
        Ok(self
            .load(self.resolve_id(id, scope)?, scope)?
            .task
            .revision
            .clone())
    }
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> TimeMark + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }
    pub(crate) fn stamp_revision(&self, record: &mut TaskRecord) -> Result<(), TaskError> {
        let now = (self.clock)();
        now.validate().map_err(|_| TaskError::Invalid)?;
        if record
            .recorded_at
            .as_ref()
            .is_some_and(|old| old.utc > now.utc)
        {
            return Err(TaskError::Invalid);
        }
        record.recorded_at = Some(now);
        Ok(())
    }
    pub fn snapshot_revisions(
        &self,
        scope: &UseScope,
        known_at: Option<&TimeMark>,
    ) -> Result<TaskRevisionSnapshot, TaskError> {
        if known_at.is_some_and(|at| at.validate().is_err()) {
            return Err(TaskError::Invalid);
        }
        let rows: Vec<TaskRecord> = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .map_or(vec![], |s| {
                    if known_at.is_some() {
                        s.history.values().cloned().collect()
                    } else {
                        s.tasks.values().cloned().collect()
                    }
                })
        } else {
            let sql = if known_at.is_some() {
                "SELECT record_json FROM tsk_task_history ORDER BY task_id,number"
            } else {
                "SELECT current_json FROM tsk_tasks ORDER BY task_id"
            };
            self.reader
                .query(|c| c.query_map(sql, [], |r| r.get::<_, String>(0)))
                .map_err(|_| TaskError::Persistence)?
                .iter()
                .map(|r| serde_json::from_str(r).map_err(|_| TaskError::Persistence))
                .collect::<Result<_, _>>()?
        };
        let mut selected: BTreeMap<EntityId, TaskRecord> = BTreeMap::new();
        let mut unknown = BTreeSet::new();
        for row in rows {
            if row.task.use_scope != *scope {
                continue;
            }
            if let Some(at) = known_at {
                match &row.recorded_at {
                    None => {
                        if self.recovery_for(&row.task.revision).is_none() || self.record_live_at(&row, true) {
                            unknown.insert(row.task.task_id);
                        }
                        continue;
                    }
                    Some(t) if t.utc > at.utc => continue,
                    _ => {}
                }
            }
            let id = row.task.task_id;
            if selected
                .get(&id)
                .is_none_or(|old| old.task.revision.number < row.task.revision.number)
            {
                selected.insert(id, row);
            }
        }
        Ok(TaskRevisionSnapshot {
            revisions: selected
                .into_values()
                .filter(|r| r.redirected_to.is_none())
                .filter(|r| {
                    self.recovery_for(&r.task.revision).is_none_or(|control| {
                        control.selects(&r.task.revision, known_at)
                            && self.record_live_at(r, known_at.is_some())
                    })
                })
                .map(|r| r.task.revision.clone())
                .collect(),
            unknown_knowledge_time: unknown.into_iter().collect(),
        })
    }
    pub fn read_snapshot_revision(
        &self,
        revision: &RevisionRef,
        scope: &UseScope,
        historical: bool,
    ) -> Result<TaskRecord, TaskError> {
        let row: TaskRecord = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.history.get(&(revision.entity_id, revision.number)))
                .cloned()
                .ok_or(TaskError::Unavailable)?
        } else {
            let number = i64::try_from(revision.number).map_err(|_| TaskError::Invalid)?;
            let raw = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT record_json FROM tsk_task_history WHERE task_id=?1 AND number=?2",
                        rusqlite::params![revision.entity_id.to_string(), number],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| TaskError::Unavailable)?;
            serde_json::from_str(&raw).map_err(|_| TaskError::Persistence)?
        };
        if row.task.revision != *revision
            || row.task.use_scope != *scope
            || !self.record_live_at(&row, historical)
            || self.recovery_for(revision).is_some()
                && !historical
                && (row.redirected_to.is_some()
                    || !self
                        .load(row.task.task_id, scope)
                        .is_ok_and(|head| head.task.revision == *revision))
        {
            return Err(TaskError::Unavailable);
        }
        Ok(row)
    }
}
