//! Source associations can retire duplicate task IDs, never restart work.
use super::*;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskReconciliationRequest {
    pub operation: RunId,
    pub source_change: canonical_links::CanonicalReceipt,
    pub current_user: EntityId,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskAliasChange {
    pub old_task: EntityId,
    pub canonical_task: EntityId,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskReconciliationReceipt {
    pub operation: RunId,
    pub aliases: Vec<TaskAliasChange>,
    pub needs_review: Vec<Vec<EntityId>>,
    pub restored: Vec<TaskAliasChange>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct TaskMergeBackup {
    pub(super) winner: TaskRecord,
    pub(super) loser: TaskRecord,
    winner_after: u64,
    loser_after: u64,
}
pub type TaskAssociationGate = Arc<dyn Fn(&TaskReconciliationRequest) -> bool + Send + Sync>;
impl TaskRepository {
    /// Used after a crash between the TSK commit and the outbox acknowledgement.
    /// This is a commit marker, and does not expose the task or its prior receipt.
    pub fn has_reconciled_source_association(&self, operation: RunId) -> Result<bool, TaskError> {
        self.reader
            .query(|connection| {
                connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tsk_association_operations WHERE operation_id=?1)",
                    [operation.to_string()],
                    |row| row.get(0),
                )
            })
            .map_err(|_| TaskError::Persistence)
    }

    pub(super) fn resolve_id(
        &self,
        mut id: EntityId,
        scope: &UseScope,
    ) -> Result<EntityId, TaskError> {
        let mut seen = BTreeSet::new();
        for _ in 0..32 {
            if !seen.insert(id) {
                return Err(TaskError::Conflict);
            }
            let next = if let UseScope::RunOnly { run_id } = scope {
                self.temporary
                    .lock()
                    .map_err(|_| TaskError::Persistence)?
                    .get(run_id)
                    .and_then(|s| s.redirects.get(&id))
                    .copied()
            } else {
                match self.reader.query(|c| {
                    c.query_row(
                        "SELECT canonical_task_id FROM tsk_redirects WHERE old_task_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                }) {
                    Ok(s) => Some(
                        serde_json::from_value(serde_json::Value::String(s))
                            .map_err(|_| TaskError::Persistence)?,
                    ),
                    Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => None,
                    Err(_) => return Err(TaskError::Persistence),
                }
            };
            if let Some(next) = next {
                if self.recovery_tracks_task(id) {
                    let alias = self.load(id, scope)?;
                    if alias.redirected_to != Some(next) || !self.record_live(&alias) {
                        return Err(TaskError::Unavailable);
                    }
                }
                id = next;
            } else {
                return Ok(id);
            }
        }
        Err(TaskError::Conflict)
    }
    fn association_live(
        &self,
        request: &TaskReconciliationRequest,
        gate: &TaskAssociationGate,
        snapshots: &[SourceRecord],
        generation: u64,
    ) -> bool {
        gate(request)
            && self
                .canonical
                .generation(&request.use_scope)
                .is_ok_and(|g| g == generation)
            && snapshots.iter().all(|s| {
                self.source_allowed(&s.source)
                    && self
                        .sources
                        .current(&s.source, &request.use_scope)
                        .is_ok_and(|r| r.revision == s.revision && r.availability == s.availability)
            })
    }
    pub fn reconcile_sources(
        &self,
        request: TaskReconciliationRequest,
        gate: TaskAssociationGate,
    ) -> Result<TaskReconciliationReceipt, TaskError> {
        if !gate(&request)
            || request.processing_epochs.validate().is_err()
            || request.source_change.members.len() > 256
            || request.source_change.creates_business_event
        {
            return Err(TaskError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        for member in &request.source_change.members {
            if !self.source_allowed(&member.source) {
                return Err(TaskError::Unavailable);
            }
            self.sources
                .current(&member.source, &request.use_scope)
                .map_err(|_| TaskError::Unavailable)?;
        }
        let hash = assignment::digest(&request)?;
        let scope = &request.use_scope;
        let previous = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.associations.get(&request.operation))
                .cloned()
        } else {
            match self.reader.query(|c|c.query_row("SELECT request_hash,receipt_json FROM tsk_association_operations WHERE operation_id=?1",[request.operation.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))){Ok((h,r))=>Some((h,serde_json::from_str(&r).map_err(|_|TaskError::Persistence)?)),Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows))=>None,Err(_)=>return Err(TaskError::Persistence)}
        };
        if let Some((previous, receipt)) = previous {
            if previous != hash {
                return Err(TaskError::Conflict);
            }
            return Ok(receipt);
        }
        let generation = self
            .canonical
            .generation(scope)
            .map_err(|_| TaskError::Unavailable)?;
        let mut sources = BTreeMap::new();
        let mut families = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for member in &request.source_change.members {
            let family = self
                .canonical
                .members(&member.source, scope)
                .map_err(|_| TaskError::Unavailable)?;
            if !family.status.current_verified || family.status.generation != generation {
                return Err(TaskError::Unavailable);
            }
            for source in family.sources {
                families.insert(source.idempotency_key(), family.status.group.clone());
                let record = self
                    .sources
                    .current(&source, scope)
                    .map_err(|_| TaskError::Unavailable)?;
                sources.insert(source.idempotency_key(), record);
            }
        }
        if let UseScope::RunOnly { run_id } = scope {
            if let Some(state) = self
                .temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
            {
                for (id, r) in &state.tasks {
                    if r.redirected_to.is_none()
                        && r.origins
                            .iter()
                            .any(|o| sources.contains_key(&o.source.source.idempotency_key()))
                    {
                        ids.insert(*id);
                    }
                }
            }
        } else {
            for key in sources.keys() {
                let found = self
                    .reader
                    .query(|c| {
                        c.query_map(
                            "SELECT task_id FROM tsk_origins WHERE source_key=?1",
                            [key],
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
            let record = self.load(id, scope)?;
            if record.redirected_to.is_none() && record.task.assignee == Some(request.current_user)
            {
                records.push(record);
            }
        }
        records.sort_by_key(|r| r.task.task_id);
        let mut plan = BTreeMap::<EntityId, PlannedTask>::new();
        let mut receipt = TaskReconciliationReceipt {
            operation: request.operation,
            aliases: vec![],
            needs_review: vec![],
            restored: vec![],
        };
        let mut consumed = BTreeSet::new();
        let mut backups = BTreeMap::<EntityId, TaskMergeBackup>::new();
        let mut removed_backups = BTreeSet::new();
        let old_backups = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .map_or(vec![], |s| {
                    s.merge_backups
                        .values()
                        .filter(|b| {
                            b.winner
                                .origins
                                .iter()
                                .chain(&b.loser.origins)
                                .any(|o| sources.contains_key(&o.source.source.idempotency_key()))
                        })
                        .cloned()
                        .collect()
                })
        } else {
            let mut found = BTreeMap::new();
            for key in sources.keys() {
                let rows=self.reader.query(|c|c.query_map("SELECT m.old_task_id,m.backup_json FROM tsk_task_merges m JOIN tsk_merge_sources s ON s.old_task_id=m.old_task_id WHERE s.source_key=?1",[key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(|_|TaskError::Persistence)?;
                for (id, body) in rows {
                    found.insert(
                        id,
                        serde_json::from_str::<TaskMergeBackup>(&body)
                            .map_err(|_| TaskError::Persistence)?,
                    );
                }
            }
            found.into_values().collect()
        };
        for backup in old_backups {
            let groups = |record: &TaskRecord| {
                record
                    .origins
                    .iter()
                    .map(|o| families.get(&o.source.source.idempotency_key()).cloned())
                    .collect::<Option<BTreeSet<_>>>()
            };
            let (Some(left), Some(right)) = (groups(&backup.winner), groups(&backup.loser)) else {
                continue;
            };
            if !left.is_disjoint(&right) {
                continue;
            }
            let winner = self.load(backup.winner.task.task_id, scope)?;
            let loser = self.load(backup.loser.task.task_id, scope)?;
            if winner.task.revision.number != backup.winner_after
                || loser.task.revision.number != backup.loser_after
                || !self.record_live(&backup.winner)
                || !self.record_live(&backup.loser)
            {
                receipt
                    .needs_review
                    .push(vec![winner.task.task_id, loser.task.task_id]);
                consumed.insert(winner.task.task_id);
                consumed.insert(loser.task.task_id);
                continue;
            }
            for (before, current) in [(&backup.winner, &winner), (&backup.loser, &loser)] {
                let mut restored = before.clone();
                restored.redirected_to = None;
                restored.task.revision.number = current
                    .task
                    .revision
                    .number
                    .checked_add(1)
                    .filter(|n| *n <= MAX_WIRE_INTEGER)
                    .ok_or(TaskError::Invalid)?;
                restored.task.revision.revision_id = RevisionId::new();
                let id = restored.task.task_id;
                plan.insert(
                    id,
                    PlannedTask {
                        record: restored,
                        expected: current.task.revision.number,
                        created: false,
                    },
                );
                consumed.insert(id);
            }
            removed_backups.insert(loser.task.task_id);
            receipt.restored.push(TaskAliasChange {
                old_task: loser.task.task_id,
                canonical_task: winner.task.task_id,
            });
        }
        for i in 0..records.len() {
            let seed = &records[i];
            if consumed.contains(&seed.task.task_id) {
                continue;
            }
            let mut group = vec![i];
            for (j, other) in records.iter().enumerate().skip(i + 1) {
                if consumed.contains(&other.task.task_id) {
                    continue;
                }
                if seed.task.project == other.task.project
                    && seed.task.assignee == other.task.assignee
                    && assignment::normalized_goal(&seed.task.title)
                        == assignment::normalized_goal(&other.task.title)
                    && seed.origins.iter().any(|a| {
                        other.origins.iter().any(|b| {
                            a.goal_key == b.goal_key
                                && families.get(&a.source.source.idempotency_key())
                                    == families.get(&b.source.source.idempotency_key())
                                && self.same_event(a, b, scope)
                        })
                    })
                {
                    group.push(j);
                }
            }
            if group.len() < 2 {
                continue;
            }
            let compatible = group.len() == 2
                && group.iter().all(|&j| {
                    let r = &records[j];
                    r.protected_fields.iter().all(|field| field == "assignee")
                        && r.task.state == TaskState::Pending
                        && r.task.acceptance == Acceptance::Unknown
                        && !r.task.outcome_known
                        && r.task.requester == seed.task.requester
                        && r.task.due == seed.task.due
                        && r.task.requirements == seed.task.requirements
                });
            if !compatible {
                receipt
                    .needs_review
                    .push(group.iter().map(|&j| records[j].task.task_id).collect());
                for j in group {
                    consumed.insert(records[j].task.task_id);
                }
                continue;
            }
            let mut winner = seed.clone();
            let canonical = winner.task.task_id;
            let winner_version = winner.task.revision.number;
            for &j in group.iter().skip(1) {
                let mut loser = records[j].clone();
                let id = loser.task.task_id;
                let number = loser.task.revision.number;
                backups.insert(
                    loser.task.task_id,
                    TaskMergeBackup {
                        winner: seed.clone(),
                        loser: loser.clone(),
                        winner_after: winner_version + 1,
                        loser_after: number + 1,
                    },
                );
                for origin in &loser.origins {
                    if !winner
                        .origins
                        .iter()
                        .any(|o| o.source == origin.source && o.quote == origin.quote)
                    {
                        winner.origins.push(origin.clone());
                    }
                }
                for source in &loser.task.sources {
                    if !winner.task.sources.contains(source) {
                        winner.task.sources.push(source.clone());
                    }
                }
                for e in &loser.context_evidence {
                    if !winner.context_evidence.contains(e) {
                        winner.context_evidence.push(e.clone());
                    }
                }
                winner.protected_fields.extend(loser.protected_fields.iter().cloned());
                loser.redirected_to = Some(canonical);
                loser.task.revision.number = number
                    .checked_add(1)
                    .filter(|n| *n <= MAX_WIRE_INTEGER)
                    .ok_or(TaskError::Invalid)?;
                loser.task.revision.revision_id = RevisionId::new();
                plan.insert(
                    id,
                    PlannedTask {
                        record: loser,
                        expected: number,
                        created: false,
                    },
                );
                receipt.aliases.push(TaskAliasChange {
                    old_task: id,
                    canonical_task: canonical,
                });
                consumed.insert(id);
            }
            winner.task.revision.number = winner_version
                .checked_add(1)
                .filter(|n| *n <= MAX_WIRE_INTEGER)
                .ok_or(TaskError::Invalid)?;
            winner.task.revision.revision_id = RevisionId::new();
            plan.insert(
                canonical,
                PlannedTask {
                    record: winner,
                    expected: winner_version,
                    created: false,
                },
            );
            consumed.insert(canonical);
        }
        for t in plan.values_mut() {
            self.stamp_revision(&mut t.record)?;
        }
        let snapshots = sources.into_values().collect::<Vec<_>>();
        if let UseScope::RunOnly { run_id } = scope {
            if !self.association_live(&request, &gate, &snapshots, generation)
                || !plan.values().all(|t| self.record_live(&t.record))
            {
                return Err(TaskError::Unavailable);
            }
            let mut states = self.temporary.lock().map_err(|_| TaskError::Persistence)?;
            let state = states.entry(*run_id).or_default();
            for (id, task) in plan {
                state
                    .history
                    .insert((id, task.record.task.revision.number), task.record.clone());
                state.tasks.insert(id, task.record);
            }
            for a in &receipt.aliases {
                state.redirects.insert(a.old_task, a.canonical_task);
            }
            for a in &receipt.restored {
                state.redirects.remove(&a.old_task);
            }
            for id in &removed_backups {
                state.merge_backups.remove(id);
            }
            state.merge_backups.extend(backups);
            state
                .associations
                .insert(request.operation, (hash, receipt.clone()));
            return Ok(receipt);
        }
        let spec = CommandSpec {
            idempotency_key: format!("tsk:source-association:{}", request.operation),
            input_hash: hash.clone(),
            epochs: request.processing_epochs.clone(),
            compare_and_swap: plan
                .iter()
                .map(|(id, t)| CompareAndSwap {
                    entity_key: format!("task:{id}"),
                    expected_revision: t.expected,
                })
                .collect(),
        };
        let result=self.writer.command(&spec,||if self.association_live(&request,&gate,&snapshots,generation)&&plan.values().all(|t|self.record_live(&t.record)){Ok(())}else{Err(StorageError::Rejected("task_association_unavailable".into()))},|tx|{
            for id in plan.keys(){tx.execute("DELETE FROM tsk_origins WHERE task_id=?1",[id.to_string()])?;}
            for (id,t)in &plan {
                let body=serde_json::to_string(&t.record).unwrap();
                tx.execute("UPDATE tsk_tasks SET current_json=?1 WHERE task_id=?2",rusqlite::params![body,id.to_string()])?;
                tx.execute("INSERT INTO tsk_task_history VALUES(?1,?2,?3)",rusqlite::params![id.to_string(),t.record.task.revision.number as i64,body])?;
                if t.record.redirected_to.is_none(){for o in &t.record.origins{tx.execute("INSERT INTO tsk_origins VALUES(?1,?2,?3,?4,?5,?6,?7)",rusqlite::params![Self::origin_key(&t.record,o).unwrap(),id.to_string(),o.source.source.idempotency_key(),o.unit_key,o.goal_key,o.canonical_family,serde_json::to_string(o).unwrap()])?;}}
            }
            for a in &receipt.aliases{tx.execute("INSERT INTO tsk_redirects VALUES(?1,?2)",rusqlite::params![a.old_task.to_string(),a.canonical_task.to_string()])?;tx.emit("task.merged",json!({"old_task_id":a.old_task,"canonical_task_id":a.canonical_task,"dispatch_execution":false}))?;}
            for (id,backup)in &backups{tx.execute("INSERT INTO tsk_task_merges VALUES(?1,?2)",rusqlite::params![id.to_string(),serde_json::to_string(backup).unwrap()])?;let keys=backup.winner.origins.iter().chain(&backup.loser.origins).map(|o|o.source.source.idempotency_key()).collect::<BTreeSet<_>>();for key in keys{tx.execute("INSERT INTO tsk_merge_sources VALUES(?1,?2)",rusqlite::params![id.to_string(),key])?;}}
            for a in &receipt.restored{tx.execute("DELETE FROM tsk_redirects WHERE old_task_id=?1",[a.old_task.to_string()])?;tx.emit("task.source_split",json!({"restored_task_id":a.old_task,"previous_canonical_task_id":a.canonical_task,"dispatch_execution":false}))?;}
            for id in &removed_backups{tx.execute("DELETE FROM tsk_task_merges WHERE old_task_id=?1",[id.to_string()])?;tx.execute("DELETE FROM tsk_merge_sources WHERE old_task_id=?1",[id.to_string()])?;}
            tx.execute("INSERT INTO tsk_association_operations VALUES(?1,?2,?3)",rusqlite::params![request.operation.to_string(),hash,serde_json::to_string(&receipt).unwrap()])?;Ok(serde_json::to_value(&receipt).unwrap())
        }).map_err(|e|match e{StorageError::Conflict=>TaskError::Conflict,StorageError::Rejected(_)=>TaskError::Unavailable,_=>TaskError::Persistence})?;
        serde_json::from_value(result.result).map_err(|_| TaskError::Persistence)
    }
}
