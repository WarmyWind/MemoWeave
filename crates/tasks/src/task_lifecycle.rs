//! Task-owned cleanup, minimal reassessment and portable snapshots. No other
//! module reads task tables. Confirmed fields need surviving applied UI proofs.
use super::*;
use memoweave_domain::ports::*;
use std::collections::HashSet;
pub fn task_lifecycle_migration() -> Migration {
    Migration {
        owner: "TSK",
        version: 4,
        tables: &["tsk_source_denials", "tsk_lifecycle_operations"],
        sql: "CREATE TABLE tsk_source_denials(source_key TEXT PRIMARY KEY); CREATE TABLE tsk_lifecycle_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL);",
    }
}
pub type TaskLifecycleGate = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
pub struct TaskLifecyclePort {
    pub tasks: Arc<TaskRepository>,
    pub gate: TaskLifecycleGate,
}
fn failure(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::SourceUnavailable,
        message_key: "task.lifecycle.unavailable".into(),
        retryable: false,
        trace_id: c.operation_id,
        field: None,
    }
}

struct EvidenceChange<'a> {
    spec: CommandSpec,
    operation: Option<RunId>,
    deny_sources: &'a [SourceRef],
    remove_history: bool,
}

#[derive(Default)]
struct MatchingTasks {
    ids: BTreeSet<EntityId>,
    history: Vec<(String, i64)>,
    merge_backups: Vec<String>,
}

impl TaskRepository {
    pub(super) fn initial_lifecycle(reader: &ReadView) -> (bool, bool, BTreeSet<String>) {
        let tables=reader.query(|c|c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('tsk_source_denials','tsk_lifecycle_operations')",[],|r|r.get::<_,i64>(0)));
        match tables {
            Ok(0) => (false, true, BTreeSet::new()),
            Ok(2) => match reader.query(|c| {
                c.query_map(
                    "SELECT source_key FROM tsk_source_denials LIMIT 1000001",
                    [],
                    |r| r.get::<_, String>(0),
                )
            }) {
                Ok(rows) if rows.len() <= 1000000 && rows.iter().all(|s| s.len() <= 128) => {
                    (true, true, rows.into_iter().collect())
                }
                _ => (false, false, BTreeSet::new()),
            },
            _ => (false, false, BTreeSet::new()),
        }
    }
    pub(super) fn source_allowed(&self, source: &SourceRef) -> bool {
        self.lifecycle_reads_valid
            && self
                .denied_sources
                .read()
                .is_ok_and(|d| !d.contains(&source.idempotency_key()))
    }
    pub(super) fn lifecycle_references(record: &TaskRecord) -> Vec<&EvidenceRef> {
        record
            .task
            .sources
            .iter()
            .chain(&record.context_evidence)
            .chain(record.origins.iter().flat_map(|o| [&o.source, &o.quote]))
            .chain(record.task.dependencies.iter().flat_map(|d| &d.evidence))
            .collect()
    }
    fn lifecycle_rows(&self) -> Result<Vec<TaskRecord>, TaskError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map("SELECT current_json FROM tsk_tasks LIMIT 10001", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(|_| TaskError::Persistence)?;
        if rows.len() > 10000 {
            return Err(TaskError::Unavailable);
        }
        rows.into_iter()
            .map(|r| serde_json::from_str(&r).map_err(|_| TaskError::Persistence))
            .collect()
    }
    fn matching_tasks(
        &self,
        affected: &impl Fn(&EvidenceRef) -> bool,
    ) -> Result<MatchingTasks, TaskError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT task_id,number,record_json FROM tsk_task_history LIMIT 100001",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
            })
            .map_err(|_| TaskError::Persistence)?;
        if rows.len() > 100000 {
            return Err(TaskError::Unavailable);
        }
        let mut matching = MatchingTasks::default();
        for (key, number, raw) in rows {
            let record: TaskRecord =
                serde_json::from_str(&raw).map_err(|_| TaskError::Persistence)?;
            if Self::lifecycle_references(&record)
                .into_iter()
                .any(affected)
            {
                matching.ids.insert(record.task.task_id);
                matching.history.push((key, number));
            }
        }
        let backups = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT old_task_id,backup_json FROM tsk_task_merges LIMIT 100001",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| TaskError::Persistence)?;
        if backups.len() > 100000 {
            return Err(TaskError::Unavailable);
        }
        for (key, raw) in backups {
            let backup: task_associations::TaskMergeBackup =
                serde_json::from_str(&raw).map_err(|_| TaskError::Persistence)?;
            if [&backup.winner, &backup.loser]
                .into_iter()
                .any(|r| Self::lifecycle_references(r).into_iter().any(affected))
            {
                matching.ids.insert(backup.winner.task.task_id);
                matching.ids.insert(backup.loser.task.task_id);
                matching.merge_backups.push(key);
            }
        }
        Ok(matching)
    }
    fn surviving_confirmations(
        &self,
        record: &TaskRecord,
        affected: &impl Fn(&EvidenceRef) -> bool,
        deleting: bool,
    ) -> Vec<TaskUserIntent> {
        let mut result = vec![];
        for reference in &record.task.sources {
            if deleting && affected(reference) {
                continue;
            }
            let Ok(resolved) = self.sources.resolve(reference, &record.task.use_scope) else {
                continue;
            };
            if resolved.source_kind != SourceKind::UserCorrection
                || resolved.current_revision != reference.source_revision
            {
                continue;
            }
            let Some(text) = resolved.exact_text else {
                continue;
            };
            let Ok(intent) = serde_json::from_str::<TaskUserIntent>(&text) else {
                continue;
            };
            if task_command_confirmation(&intent) != text
                || intent.use_scope != record.task.use_scope
                || self
                    .resolve_id(intent.task.entity_id, &record.task.use_scope)
                    .ok()
                    != Some(record.task.task_id)
            {
                continue;
            }
            let command = TaskUserCommand {
                intent: intent.clone(),
                confirmation: reference.clone(),
            };
            let Ok(expected) = assignment::digest(&command) else {
                continue;
            };
            let applied = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT request_hash FROM tsk_user_operations WHERE operation_id=?1",
                        [intent.operation.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .ok();
            if applied.as_deref() == Some(expected.as_str()) {
                result.push(intent)
            }
        }
        result
    }
    fn conservative_reassessment(
        &self,
        old: &TaskRecord,
        affected: &impl Fn(&EvidenceRef) -> bool,
        deleting: bool,
    ) -> Result<Option<TaskRecord>, TaskError> {
        let live = |reference: &EvidenceRef| {
            (!deleting || !affected(reference))
                && self.source_allowed(&reference.source)
                && self
                    .sources
                    .resolve(reference, &old.task.use_scope)
                    .is_ok_and(|r| r.current_revision == reference.source_revision)
        };
        let mut record = old.clone();
        record.task.sources.retain(&live);
        record.context_evidence.retain(&live);
        record.origins.retain(|o| live(&o.source) && live(&o.quote));
        if record.task.sources.is_empty() {
            return Ok(None);
        }
        let title_supported = record.origins.iter().any(|o| {
            assignment::digest(&assignment::normalized_goal(&old.task.title))
                .ok()
                .as_ref()
                == Some(&o.goal_key)
                && self
                    .sources
                    .resolve(&o.source, &old.task.use_scope)
                    .is_ok_and(|r| {
                        r.exact_text
                            .is_some_and(|text| text.contains(&old.task.title))
                    })
        });
        if !title_supported {
            record.task.title.zeroize();
            record.task.title = "来源变化，待核对的任务".into();
        }
        let confirmations = self.surviving_confirmations(old, affected, deleting);
        let actions = || {
            confirmations
                .iter()
                .map(|confirmation| &confirmation.action)
        };
        let keep_dependencies = old.task.dependencies.iter().all(|d| {
            !d.evidence.is_empty() && d.evidence.iter().all(&live)
                && actions().any(|p|matches!(p,TaskUserAction::WaitFor{dependency} if dependency==&d.description))
        });
        let keep_state = actions().any(|p| match p {
            TaskUserAction::MarkCompleted => old.task.state == TaskState::Completed,
            TaskUserAction::Start => old.task.state == TaskState::InProgress,
            TaskUserAction::Cancel => old.task.state == TaskState::Cancelled,
            TaskUserAction::Pause { reason } | TaskUserAction::Block { reason } => {
                old.task.state == TaskState::Blocked && old.state_reason.as_ref() == Some(reason)
            }
            TaskUserAction::WaitFor { dependency } => {
                old.task.state == TaskState::WaitingOthers
                    && keep_dependencies
                    && old
                        .task
                        .dependencies
                        .iter()
                        .any(|d| d.description == *dependency)
            }
            TaskUserAction::Resume | TaskUserAction::Reopen => {
                old.task.state == TaskState::Pending && old.task.dependencies.is_empty()
            }
            _ => false,
        });
        let preserved = |field: &str| {
            old.protected_fields.contains(field)
                && actions().any(|p| match p {
                    TaskUserAction::ConfirmRequester { requester } => {
                        field == "requester"
                            && old.task.requester == Some(*requester)
                            && self.memory.entity(*requester).is_ok_and(|p| {
                                p.entity.kind == memoweave_memory::EntityKind::Person
                                    && p.entity.redirected_to.is_none()
                            })
                    }
                    TaskUserAction::SetDue { expression, .. } => {
                        field == "due" && old.task.due_original.as_deref() == Some(expression)
                    }
                    TaskUserAction::SetCompletionStandard { standard } => {
                        field == "completion_standard" && old.task.completion_standard == *standard
                    }
                    TaskUserAction::SetAcceptance { acceptance } => {
                        field == "acceptance" && old.task.acceptance == *acceptance
                    }
                    TaskUserAction::MarkCompleted => {
                        field == "state" && old.task.state == TaskState::Completed
                    }
                    _ => false,
                })
        };
        record.protected_fields.retain(|f| preserved(f));
        record.task.project = None;
        // A matching, applied self-acceptance can independently support the
        // personal task entry after the assignment record is removed.
        record.task.assignee = old.task.assignee.filter(|assignee| {
            old.task.acceptance == Acceptance::Accepted
                && record.protected_fields.contains("acceptance")
                && confirmations.iter().any(|confirmation| {
                    confirmation.actor == *assignee
                        && matches!(
                            confirmation.action,
                            TaskUserAction::SetAcceptance {
                                acceptance: Acceptance::Accepted,
                            }
                        )
                })
        });
        record.task.explicit_assignment = false;
        if !preserved("requester") {
            record.task.requester = None
        }
        if !preserved("due") {
            record.task.due_original.zeroize();
            record.task.due_original = None;
            record.task.due = memoweave_domain::calendar::CalendarResolution::Unknown {
                reason: "sources_changed_requires_review".into(),
            };
        }
        if !preserved("completion_standard") {
            record.task.completion_standard = CompletionStandard::Unspecified
        }
        if !preserved("acceptance") {
            record.task.acceptance = Acceptance::Unknown
        }
        if !keep_state {
            record.task.state = TaskState::AwaitingClarification;
            record.task.outcome_known = false;
        }
        for requirement in &mut record.task.requirements {
            requirement.zeroize()
        }
        record.task.requirements.clear();
        if !keep_dependencies {
            for dependency in &mut record.task.dependencies {
                dependency.description.zeroize()
            }
            record.task.dependencies.clear();
        }
        if !keep_state || record.task.state != TaskState::Blocked {
            record.state_reason.zeroize();
            record.state_reason = Some("sources_changed_requires_review".into());
        }
        record.stage_evidence.clear();
        if !preserved("due") || !actions().any(|p|matches!(p,TaskUserAction::Snooze{until} if old.snoozed_until.as_ref()==Some(until))) {
            record.snoozed_until = None;
        }
        record.reminder_generation = record
            .reminder_generation
            .checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INTEGER)
            .ok_or(TaskError::Invalid)?;
        record.task.revision.number = record
            .task
            .revision
            .number
            .checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INTEGER)
            .ok_or(TaskError::Invalid)?;
        record.task.revision.revision_id = RevisionId::new();
        self.stamp_revision(&mut record)?;
        Ok(Some(record))
    }

    /// Root supplies ING-confirmed direct text deadlines and dependent parsed
    /// revisions. Original evidence and independent parsed layers stay usable.
    pub fn expire_text_if_due(
        &self,
        targets: &[(SourceRef, i64, &[DependentTextImpact])],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<(), TaskError> {
        if targets.is_empty()
            || targets.len() > 128
            || epochs.validate().is_err()
            || targets
                .iter()
                .map(|(_, _, items)| items.len())
                .sum::<usize>()
                > 10_000
        {
            return Err(TaskError::Invalid);
        }
        let mut sources = HashSet::new();
        let mut revisions = BTreeMap::<_, Vec<_>>::new();
        for (source, deadline, items) in targets {
            if source.validate().is_err() || *deadline <= 0 || !sources.insert(source) {
                return Err(TaskError::Invalid);
            }
            for item in *items {
                if item.source.validate().is_err()
                    || !(1..=MAX_WIRE_INTEGER).contains(&item.revision.number)
                    || (!item.transcript && !item.excerpt)
                {
                    return Err(TaskError::Invalid);
                }
                revisions
                    .entry(item.revision.revision_id)
                    .or_default()
                    .push(item);
            }
        }
        let mut exact = targets.to_vec();
        exact.sort_by_cached_key(|(source, _, _)| source.idempotency_key());
        let input_hash = assignment::digest(&exact)?;
        let affected = |reference: &EvidenceRef| {
            (sources.contains(&reference.source)
                && matches!(reference.locator, EvidenceLocator::Text { .. }))
                || revisions
                    .get(&reference.source_revision.revision_id)
                    .is_some_and(|items| items.iter().any(|item| item.matches_reference(reference)))
        };
        if !self.lifecycle_ready || !self.lifecycle_reads_valid || !due() {
            return Err(TaskError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        if !due() {
            return Err(TaskError::Unavailable);
        }
        self.reconcile_evidence(
            EvidenceChange {
                spec: CommandSpec {
                    idempotency_key: format!("tsk:expire-text:{input_hash}"),
                    input_hash,
                    epochs,
                    compare_and_swap: vec![],
                },
                operation: None,
                deny_sources: &[],
                remove_history: true,
            },
            &affected,
            &due,
        )
    }

    fn reconcile_evidence(
        &self,
        mut change: EvidenceChange<'_>,
        affected: &impl Fn(&EvidenceRef) -> bool,
        live: &impl Fn() -> bool,
    ) -> Result<(), TaskError> {
        let mentions =
            |record: &TaskRecord| Self::lifecycle_references(record).into_iter().any(affected);
        let mut matched = self.matching_tasks(affected)?;
        let rows = self.lifecycle_rows()?;
        if !change.deny_sources.is_empty() {
            let mut denied = self
                .denied_sources
                .write()
                .map_err(|_| TaskError::Persistence)?;
            denied.extend(change.deny_sources.iter().map(SourceRef::idempotency_key));
        }
        let mut plan = Vec::new();
        for old in rows.iter().filter(|record| mentions(record)) {
            matched.ids.insert(old.task.task_id);
            plan.push((
                old.task.task_id,
                old.task.revision.number,
                self.conservative_reassessment(old, affected, change.remove_history)?,
            ));
        }
        let candidate_mentions = |candidate: &TaskCandidate| {
            assignment::proposal_evidence(&candidate.proposal)
                .into_iter()
                .any(affected)
                || candidate
                    .resolution
                    .as_ref()
                    .is_some_and(|r| affected(&r.confirmation))
        };
        self.temporary
            .lock()
            .map_err(|_| TaskError::Persistence)?
            .retain(|_, session| {
                !session
                    .tasks
                    .values()
                    .chain(session.history.values())
                    .any(mentions)
                    && !session.candidates.values().any(candidate_mentions)
                    && !session
                        .merge_backups
                        .values()
                        .any(|backup| mentions(&backup.winner) || mentions(&backup.loser))
            });
        let candidates = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT candidate_id,candidate_json FROM tsk_candidates LIMIT 100001",
                    [],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| TaskError::Persistence)?;
        if candidates.len() > 100_000 {
            return Err(TaskError::Unavailable);
        }
        let mut remove_candidates = Vec::new();
        for (id, raw) in candidates {
            let candidate = serde_json::from_str(&raw).map_err(|_| TaskError::Persistence)?;
            if candidate_mentions(&candidate) {
                remove_candidates.push(id);
            }
        }
        let remove_merges = if change.operation.is_some() {
            matched.ids.iter().map(ToString::to_string).collect()
        } else {
            matched.merge_backups
        };
        change.spec.compare_and_swap = plan
            .iter()
            .map(|(id, number, _)| CompareAndSwap {
                entity_key: format!("task:{id}"),
                expected_revision: *number,
            })
            .collect();
        self.writer.command(&change.spec, || {
            if live() { Ok(()) } else { Err(StorageError::Rejected("task_lifecycle_scope_changed".into())) }
        }, |tx| {
            if let Some(operation) = change.operation {
                tx.execute("INSERT INTO tsk_lifecycle_operations VALUES(?1,?2)",
                    rusqlite::params![operation.to_string(), change.spec.input_hash])?;
            }
            for source in change.deny_sources {
                tx.execute("INSERT OR IGNORE INTO tsk_source_denials VALUES(?1)", [source.idempotency_key()])?;
            }
            if change.remove_history {
                for (id, number) in &matched.history {
                    tx.execute("DELETE FROM tsk_task_history WHERE task_id=?1 AND number=?2", rusqlite::params![id, number])?;
                }
            }
            for id in &remove_merges {
                tx.execute("DELETE FROM tsk_task_merges WHERE old_task_id=?1", [id])?;
                tx.execute("DELETE FROM tsk_merge_sources WHERE old_task_id=?1", [id])?;
            }
            for (id, _, next) in &plan {
                let id = id.to_string();
                tx.execute("DELETE FROM tsk_origins WHERE task_id=?1", [&id])?;
                tx.execute("DELETE FROM tsk_reminder_plans WHERE task_id=?1", [&id])?;
                if let Some(record) = next {
                    let raw = serde_json::to_string(record).map_err(|_| StorageError::Conflict)?;
                    let state = serde_json::to_string(&record.task.state).map_err(|_| StorageError::Conflict)?;
                    tx.execute("UPDATE tsk_tasks SET current_json=?1,project_id=?2,assignee_id=?3,state=?4 WHERE task_id=?5",
                        rusqlite::params![raw, record.task.project.map(|p| p.to_string()),
                            record.task.assignee.map(|p| p.to_string()), state, id])?;
                    tx.execute("INSERT INTO tsk_task_history VALUES(?1,?2,?3)",
                        rusqlite::params![id, record.task.revision.number as i64, raw])?;
                    for origin in &record.origins {
                        let key = Self::origin_key(record, origin).map_err(|_| StorageError::Conflict)?;
                        let body = serde_json::to_string(origin).map_err(|_| StorageError::Conflict)?;
                        tx.execute("INSERT INTO tsk_origins VALUES(?1,?2,?3,?4,?5,?6,?7)",
                            rusqlite::params![key, id, origin.source.source.idempotency_key(), origin.unit_key,
                                origin.goal_key, origin.canonical_family, body])?;
                    }
                } else {
                    tx.execute("DELETE FROM tsk_tasks WHERE task_id=?1", [&id])?;
                }
            }
            for id in &remove_candidates {
                tx.execute("DELETE FROM tsk_candidates WHERE candidate_id=?1", [id])?;
            }
            let event = if change.operation.is_some() { "task.lifecycle.reassessed" } else { "task.text.expired" };
            tx.emit(event, json!({
                "operation_id": change.operation, "tasks": matched.ids.len(),
                "requires_review": true, "dispatch_execution": false,
            }))?;
            Ok(json!({"tasks": matched.ids.len()}))
        }).map_err(|_| TaskError::Persistence)?;
        if !live() {
            return Err(TaskError::Unavailable);
        }
        Ok(())
    }
}
impl TaskLifecyclePort {
    fn check(&self, c: &LifecycleCommand) -> Result<(), DomainError> {
        if !(self.gate)(c)
            || !self.tasks.lifecycle_ready
            || c.artifacts != LifecycleArtifacts::AllArtifacts
            || c.scope.epochs.validate().is_err()
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.targets
                .iter()
                .any(|s| s.validate().is_err() || !c.scope.allowed_sources.contains(s))
        {
            return Err(failure(c));
        }
        if c.targets.iter().any(|s| {
            self.tasks
                .sources
                .lifecycle_identity(s)
                .is_ok_and(|i| i.use_scope != UseScope::LongTerm)
        }) {
            return Err(failure(c));
        }
        Ok(())
    }
}
impl LifecycleParticipant for TaskLifecyclePort {
    fn module_id(&self) -> &'static str {
        "TSK"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        let ready = self.tasks.lifecycle_ready && self.tasks.lifecycle_reads_valid;
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: ready,
            invalidate: ready,
            cleanup: ready,
            export: ready,
            reassess: ready,
            binary_only: false,
        }
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        self.check(c)?;
        let affected = self
            .tasks
            .sources
            .lifecycle_affected(&c.targets)
            .map_err(|_| failure(c))?;
        let matching = self
            .tasks
            .matching_tasks(&|reference| affected.includes(reference))
            .map_err(|_| failure(c))?;
        let rows = self.tasks.lifecycle_rows().map_err(|_| failure(c))?;
        let result = rows
            .iter()
            .filter(|r| {
                matching.ids.contains(&r.task.task_id)
                    || TaskRepository::lifecycle_references(r)
                        .iter()
                        .any(|e| affected.includes(e))
            })
            .map(|r| LifecycleDependency {
                object_id: r.task.task_id,
                revision: Some(r.task.revision.clone()),
                sources: TaskRepository::lifecycle_references(r)
                    .into_iter()
                    .map(|e| e.source.clone())
                    .collect(),
                canonical_groups: r
                    .origins
                    .iter()
                    .map(|o| o.canonical_family.clone())
                    .collect(),
            })
            .collect();
        self.check(c)?;
        Ok(result)
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.check(c)?;
        if !matches!(c.action, LifecycleAction::Export)
            || !(1..=128).contains(&limit)
            || after.is_some_and(|v| v.len() > 64)
        {
            return Err(failure(c));
        }
        let cursor = after.unwrap_or("");
        let rows=self.tasks.reader.query(|db|db.query_map("SELECT record_json FROM tsk_task_history WHERE json_extract(record_json,'$.task.revision.revision_id')>?1 ORDER BY json_extract(record_json,'$.task.revision.revision_id') LIMIT ?2",rusqlite::params![cursor,limit],|r|r.get::<_,String>(0))).map_err(|_|failure(c))?;
        let mut objects = vec![];
        let mut last = None;
        for raw in &rows {
            let record: TaskRecord = serde_json::from_str(raw).map_err(|_| failure(c))?;
            last = Some(record.task.revision.revision_id.to_string());
            let references = TaskRepository::lifecycle_references(&record);
            if !references.iter().any(|e| c.targets.contains(&e.source)) {
                continue;
            }
            if record.task.use_scope != UseScope::LongTerm
                || references.iter().any(|e| !c.targets.contains(&e.source))
                || !self.tasks.record_live_at(&record, true)
            {
                return Err(failure(c));
            }
            objects.push(PortableObject {
                module_id: "TSK".into(),
                kind: PortableKind::Task,
                revision: record.task.revision.clone(),
                sources: references.into_iter().map(|e| e.source.clone()).collect(),
                related_entities: record
                    .task
                    .project
                    .into_iter()
                    .chain(record.task.requester)
                    .chain(record.task.assignee)
                    .chain(record.redirected_to)
                    .chain(record.stage_evidence.iter().map(|proof| proof.event))
                    .collect(),
                body: serde_json::to_value(&record).map_err(|_| failure(c))?,
            });
        }
        for object in &objects {
            let record: TaskRecord =
                serde_json::from_value(object.body.clone()).map_err(|_| failure(c))?;
            if !self.tasks.record_live_at(&record, true) {
                return Err(failure(c));
            }
        }
        self.check(c)?;
        Ok(PortablePage {
            objects,
            next: if rows.len() == limit as usize {
                last
            } else {
                None
            },
        })
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        self.check(c)?;
        if !matches!(
            c.action,
            LifecycleAction::Delete | LifecycleAction::Exclude | LifecycleAction::Reindex
        ) {
            return Err(failure(c));
        }
        let _edit = self.tasks.edits.lock().map_err(|_| failure(c))?;
        let hash = assignment::digest(c).map_err(|_| failure(c))?;
        match self.tasks.reader.query(|db| {
            db.query_row(
                "SELECT input_hash FROM tsk_lifecycle_operations WHERE operation_id=?1",
                [c.operation_id.to_string()],
                |r| r.get::<_, String>(0),
            )
        }) {
            Ok(previous) if previous == hash => {
                self.check(c)?;
                return Ok(LifecycleReceipt {
                    module_id: "TSK".into(),
                    operation_id: c.operation_id,
                    applied_epochs: c.scope.epochs.clone(),
                    remaining: 0,
                    complete: true,
                });
            }
            Ok(_) => return Err(failure(c)),
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {}
            Err(_) => return Err(failure(c)),
        }
        let affected = self
            .tasks
            .sources
            .lifecycle_affected(&c.targets)
            .map_err(|_| failure(c))?;
        let deleting = !matches!(c.action, LifecycleAction::Reindex);
        self.tasks
            .reconcile_evidence(
                EvidenceChange {
                    spec: CommandSpec {
                        idempotency_key: format!("tsk:lifecycle:{}", c.operation_id),
                        input_hash: hash,
                        epochs: c.scope.epochs.clone(),
                        compare_and_swap: vec![],
                    },
                    operation: Some(c.operation_id),
                    deny_sources: if deleting { &c.targets } else { &[] },
                    remove_history: deleting,
                },
                &|reference| affected.includes(reference),
                &|| (self.gate)(c),
            )
            .map_err(|_| failure(c))?;
        self.check(c)?;
        Ok(LifecycleReceipt {
            module_id: "TSK".into(),
            operation_id: c.operation_id,
            applied_epochs: c.scope.epochs.clone(),
            remaining: 0,
            complete: true,
        })
    }
}
