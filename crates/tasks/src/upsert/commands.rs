//! Explicit user commands. Model proposals use adopt(), never this authority port.
use super::*;
use crate::{dependencies::*, due_dates::*};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskUserAction {
    ConfirmRequester {
        requester: EntityId,
    },
    SetDue {
        expression: String,
        timezone: Option<String>,
    },
    SetCompletionStandard {
        standard: CompletionStandard,
    },
    MarkCompleted,
    Snooze {
        until: TimeMark,
    },
    Start,
    Pause {
        reason: String,
    },
    WaitFor {
        dependency: String,
    },
    ResolveDependency {
        index: u32,
        confirmed: bool,
    },
    Block {
        reason: String,
    },
    Resume,
    Cancel,
    Reopen,
    SetAcceptance {
        acceptance: Acceptance,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskUserIntent {
    pub operation: RunId,
    pub actor: EntityId,
    pub task: RevisionRef,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
    pub action: TaskUserAction,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskUserCommand {
    pub intent: TaskUserIntent,
    pub confirmation: EvidenceRef,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCommandReceipt {
    pub operation: RunId,
    pub task: RevisionRef,
    pub state: TaskState,
    pub needs_clarification: bool,
}
pub type TaskUserGate = Arc<dyn Fn(&TaskUserCommand) -> bool + Send + Sync>;
pub fn task_command_confirmation(intent: &TaskUserIntent) -> String {
    serde_json::to_string(intent).expect("typed user intent")
}
pub fn user_operations_migration() -> Migration {
    Migration {
        owner: "TSK",
        version: 2,
        tables: &["tsk_user_operations"],
        sql: "CREATE TABLE tsk_user_operations(operation_id TEXT PRIMARY KEY,request_hash TEXT NOT NULL,receipt_json TEXT NOT NULL);",
    }
}
impl TaskRepository {
    fn user_command_live(&self, command: &TaskUserCommand, gate: &TaskUserGate) -> bool {
        let i = &command.intent;
        let bounded = match &i.action {
            TaskUserAction::SetDue {
                expression,
                timezone,
            } => {
                !expression.is_empty()
                    && expression.len() <= 512
                    && timezone.as_ref().is_none_or(|s| s.len() <= 64)
            }
            TaskUserAction::Pause { reason } | TaskUserAction::Block { reason } => {
                !reason.trim().is_empty() && reason.len() <= 1024
            }
            TaskUserAction::WaitFor { dependency } => {
                !dependency.trim().is_empty() && dependency.len() <= 1024
            }
            _ => true,
        };
        if !bounded
            || !self.source_allowed(&command.confirmation.source)
            || !gate(command)
            || i.processing_epochs.validate().is_err()
            || !self
                .memory
                .resolve_entity(i.actor)
                .is_ok_and(|e| e.entity.kind == memoweave_memory::EntityKind::Person)
        {
            return false;
        }
        self.sources
            .current(&command.confirmation.source, &i.use_scope)
            .is_ok_and(|s| s.kind == SourceKind::UserCorrection)
            && self
                .sources
                .resolve(&command.confirmation, &i.use_scope)
                .is_ok_and(|r| {
                    r.current_revision == command.confirmation.source_revision
                        && r.exact_text.as_deref() == Some(task_command_confirmation(i).as_str())
                })
    }
    pub fn command(
        &self,
        command: TaskUserCommand,
        gate: TaskUserGate,
    ) -> Result<TaskCommandReceipt, TaskError> {
        if !self.user_command_live(&command, &gate) {
            return Err(TaskError::Unavailable);
        }
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        let i = &command.intent;
        let hash = assignment::digest(&command)?;
        let previous = if let UseScope::RunOnly { run_id } = &i.use_scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.user_operations.get(&i.operation))
                .cloned()
        } else {
            match self.reader.query(|c|c.query_row("SELECT request_hash,receipt_json FROM tsk_user_operations WHERE operation_id=?1",[i.operation.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))){Ok((h,r))=>Some((h,serde_json::from_str(&r).map_err(|_|TaskError::Persistence)?)),Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows))=>None,Err(_)=>return Err(TaskError::Persistence)}
        };
        if let Some((old, receipt)) = previous {
            if old != hash {
                return Err(TaskError::Conflict);
            }
            return Ok(receipt);
        }
        let mut record = self.task(i.task.entity_id, &i.use_scope)?;
        if record.task.revision != i.task {
            return Err(TaskError::Conflict);
        }
        let original_number = record.task.revision.number;
        if matches!(
            record.task.state,
            TaskState::Completed | TaskState::Cancelled
        ) && matches!(
            i.action,
            TaskUserAction::Pause { .. }
                | TaskUserAction::Block { .. }
                | TaskUserAction::WaitFor { .. }
        ) {
            return Err(TaskError::Invalid);
        }
        let mut needs_clarification = false;
        let proof_text = self
            .sources
            .resolve(&command.confirmation, &i.use_scope)
            .map_err(|_| TaskError::Unavailable)?
            .exact_text
            .ok_or(TaskError::Invalid)?;
        let literal = |text: &str| {
            memoweave_understanding::extraction::literal_field(
                &command.confirmation,
                &proof_text,
                text,
            )
            .ok_or(TaskError::Invalid)
        };
        match &i.action {
            TaskUserAction::ConfirmRequester { requester } => {
                let person = self
                    .memory
                    .entity(*requester)
                    .map_err(|_| TaskError::Invalid)?;
                if person.entity.kind != memoweave_memory::EntityKind::Person
                    || person.entity.redirected_to.is_some()
                {
                    return Err(TaskError::Invalid);
                }
                record.task.requester = Some(*requester);
                record.protected_fields.insert("requester".into());
            }
            TaskUserAction::SetDue {
                expression,
                timezone,
            } => {
                let field = literal(expression)?;
                let assessment = assess_due_evidence(
                    &self.sources,
                    &field.evidence,
                    &i.use_scope,
                    timezone.as_deref(),
                )?;
                needs_clarification = assessment.needs_clarification;
                if record.task.due != assessment.resolution {
                    record.reminder_generation = record
                        .reminder_generation
                        .checked_add(1)
                        .filter(|n| *n <= MAX_WIRE_INTEGER)
                        .ok_or(TaskError::Invalid)?;
                    record.snoozed_until = None;
                }
                record.task.due_original = Some(expression.clone());
                record.task.due = assessment.resolution;
                record.protected_fields.insert("due".into());
            }
            TaskUserAction::SetCompletionStandard { standard } => {
                let changed = record.task.completion_standard != *standard;
                record.task.completion_standard = standard.clone();
                record.protected_fields.insert("completion_standard".into());
                if changed && record.task.state == TaskState::Completed {
                    record.task.state = TaskState::AwaitingAcceptance;
                    record.task.outcome_known = false;
                }
            }
            TaskUserAction::MarkCompleted => {
                if record.task.state == TaskState::Cancelled {
                    return Err(TaskError::Invalid);
                }
                record.task.state = TaskState::Completed;
                record.task.outcome_known = true;
                record.protected_fields.insert("state".into());
                record.state_reason = None;
            }
            TaskUserAction::Snooze { until } => {
                let source = self
                    .sources
                    .current(&command.confirmation.source, &i.use_scope)
                    .map_err(|_| TaskError::Unavailable)?;
                if until.validate().is_err()
                    || until.utc <= source.time.recorded_at.utc
                    || matches!(
                        record.task.state,
                        TaskState::Completed | TaskState::Cancelled
                    )
                {
                    return Err(TaskError::Invalid);
                }
                record.snoozed_until = Some(until.clone());
                record.reminder_generation = record
                    .reminder_generation
                    .checked_add(1)
                    .filter(|n| *n <= MAX_WIRE_INTEGER)
                    .ok_or(TaskError::Invalid)?;
            }
            TaskUserAction::SetAcceptance { acceptance } => {
                record.task.acceptance = acceptance.clone();
                record.protected_fields.insert("acceptance".into());
            }
            TaskUserAction::WaitFor { dependency } => {
                let field = literal(dependency)?;
                if dependency.trim().is_empty() {
                    return Err(TaskError::Invalid);
                }
                record
                    .task
                    .dependencies
                    .push(waiting_dependency(dependency.clone(), field.evidence));
                record.task.state = TaskState::WaitingOthers;
                record.state_reason = None;
            }
            TaskUserAction::ResolveDependency { index, confirmed } => {
                let d = record
                    .task
                    .dependencies
                    .get_mut(*index as usize)
                    .ok_or(TaskError::Invalid)?;
                d.resolved = Some(*confirmed);
                d.evidence.push(command.confirmation.clone());
                if record.task.state == TaskState::WaitingOthers
                    && !unresolved_dependencies(&record.task)
                {
                    record.task.state = TaskState::Pending;
                }
            }
            TaskUserAction::Pause { reason } | TaskUserAction::Block { reason } => {
                literal(reason)?;
                if reason.trim().is_empty() {
                    return Err(TaskError::Invalid);
                }
                record.task.state = TaskState::Blocked;
                record.state_reason = Some(reason.clone());
            }
            TaskUserAction::Resume => {
                if !matches!(
                    record.task.state,
                    TaskState::Blocked | TaskState::WaitingOthers
                ) {
                    return Err(TaskError::Invalid);
                }
                record.task.state = resumed_state(&record.task);
                record.state_reason = None;
            }
            TaskUserAction::Start => {
                if unresolved_dependencies(&record.task)
                    || !matches!(
                        record.task.state,
                        TaskState::Pending | TaskState::AwaitingClarification
                    )
                {
                    return Err(TaskError::Invalid);
                }
                record.task.state = TaskState::InProgress;
                record.state_reason = None;
            }
            TaskUserAction::Cancel => {
                if record.task.state == TaskState::Completed {
                    return Err(TaskError::Invalid);
                }
                record.task.state = TaskState::Cancelled;
                record.state_reason = None;
            }
            TaskUserAction::Reopen => {
                if !matches!(
                    record.task.state,
                    TaskState::Completed | TaskState::Cancelled
                ) {
                    return Err(TaskError::Invalid);
                }
                record.task.state = resumed_state(&record.task);
                record.task.outcome_known = false;
                record.state_reason = None;
            }
        }
        if !record.task.sources.contains(&command.confirmation) {
            record.task.sources.push(command.confirmation.clone());
        }
        record.task.revision.number = original_number
            .checked_add(1)
            .filter(|n| *n <= MAX_WIRE_INTEGER)
            .ok_or(TaskError::Invalid)?;
        record.task.revision.revision_id = RevisionId::new();
        self.stamp_revision(&mut record)?;
        let receipt = TaskCommandReceipt {
            operation: i.operation,
            task: record.task.revision.clone(),
            state: record.task.state.clone(),
            needs_clarification,
        };
        if let UseScope::RunOnly { run_id } = &i.use_scope {
            if !self.user_command_live(&command, &gate) || !self.record_live(&record) {
                return Err(TaskError::Unavailable);
            }
            let mut states = self.temporary.lock().map_err(|_| TaskError::Persistence)?;
            let state = states.entry(*run_id).or_default();
            state.history.insert(
                (record.task.task_id, record.task.revision.number),
                record.clone(),
            );
            state.tasks.insert(record.task.task_id, record);
            state
                .user_operations
                .insert(i.operation, (hash, receipt.clone()));
            return Ok(receipt);
        }
        let spec = CommandSpec {
            idempotency_key: format!("tsk:user:{}", i.operation),
            input_hash: hash.clone(),
            epochs: i.processing_epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("task:{}", record.task.task_id),
                expected_revision: original_number,
            }],
        };
        let written=self.writer.command(&spec,||if self.user_command_live(&command,&gate)&&self.record_live(&record){Ok(())}else{Err(StorageError::Rejected("task_user_command_unavailable".into()))},|tx|{
            let body=serde_json::to_string(&record).unwrap();tx.execute("UPDATE tsk_tasks SET current_json=?1,state=?2 WHERE task_id=?3",rusqlite::params![body,serde_json::to_string(&record.task.state).unwrap(),record.task.task_id.to_string()])?;tx.execute("INSERT INTO tsk_task_history VALUES(?1,?2,?3)",rusqlite::params![record.task.task_id.to_string(),record.task.revision.number as i64,body])?;tx.execute("INSERT INTO tsk_user_operations VALUES(?1,?2,?3)",rusqlite::params![i.operation.to_string(),hash,serde_json::to_string(&receipt).unwrap()])?;tx.emit("task.user_changed",json!({"task_id":record.task.task_id,"revision":record.task.revision,"state":record.task.state,"dispatch_execution":false}))?;Ok(serde_json::to_value(&receipt).unwrap())
        }).map_err(|e|match e{StorageError::Conflict=>TaskError::Conflict,StorageError::Rejected(_)=>TaskError::Unavailable,_=>TaskError::Persistence})?;
        serde_json::from_value(written.result).map_err(|_| TaskError::Persistence)
    }
}
