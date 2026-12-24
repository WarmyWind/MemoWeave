//! Read current UND events; never accept a model-supplied completion proof DTO.
use super::*;
use memoweave_memory::VerificationScope;
use memoweave_understanding::{
    EvidenceLevel, WorkStage,
    outcomes::{OutcomeStore, WorkEventRecord},
};

pub fn verification_reminder_migration() -> Migration {
    Migration {
        owner: "TSK",
        version: 3,
        tables: &["tsk_outcome_operations", "tsk_reminder_plans"],
        sql: include_str!("../migrations/003_verification_reminders.sql"),
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStageEvidence {
    pub event: EntityId,
    pub stage: WorkStage,
    pub level: EvidenceLevel,
    pub verification_scope: Option<VerificationScope>,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionCoverage {
    StageOnly,
    EntireTask,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskVerificationCommand {
    pub operation: RunId,
    pub task: RevisionRef,
    pub event: EntityId,
    pub binding_evidence: Vec<EvidenceRef>,
    pub coverage: CompletionCoverage,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskVerificationReceipt {
    pub task: RevisionRef,
    pub state: TaskState,
    pub changed: bool,
    pub reason: String,
}
pub type TaskOutcomeGate =
    Arc<dyn Fn(&TaskVerificationCommand, &Task, &WorkEventRecord) -> bool + Send + Sync>;
pub type TaskCurrentEpochs = Arc<dyn Fn() -> Epochs + Send + Sync>;
pub(crate) type OutcomeReadPort = (Arc<OutcomeStore>, TaskCurrentEpochs);
impl TaskRepository {
    pub fn with_outcomes(
        mut self,
        store: Arc<OutcomeStore>,
        current_epochs: Arc<dyn Fn() -> Epochs + Send + Sync>,
    ) -> Self {
        self.outcomes = Some((store, current_epochs));
        self
    }
    fn outcome_live(
        &self,
        command: &TaskVerificationCommand,
        task: &Task,
        gate: &TaskOutcomeGate,
    ) -> bool {
        let Some((store, _)) = &self.outcomes else {
            return false;
        };
        command.processing_epochs.validate().is_ok()
            && !command.binding_evidence.is_empty()
            && command.binding_evidence.len() <= 32
            && command.use_scope == task.use_scope
            && command.binding_evidence.iter().all(|r| {
                self.sources
                    .resolve(r, &command.use_scope)
                    .is_ok_and(|v| v.current_revision == r.source_revision)
            })
            && store
                .event(
                    command.event,
                    &command.use_scope,
                    &command.processing_epochs,
                )
                .is_ok_and(|e| e.event.project == task.project && gate(command, task, &e))
    }
    pub fn apply_outcome(
        &self,
        command: TaskVerificationCommand,
        gate: TaskOutcomeGate,
    ) -> Result<TaskVerificationReceipt, TaskError> {
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        let mut record = self.task(command.task.entity_id, &command.use_scope)?;
        if !self.outcome_live(&command, &record.task, &gate) {
            return Err(TaskError::Unavailable);
        }
        let hash = assignment::digest(&command)?;
        let previous = if let UseScope::RunOnly { run_id } = &command.use_scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.outcome_operations.get(&command.operation))
                .cloned()
        } else {
            match self.reader.query(|c|c.query_row("SELECT request_hash,receipt_json FROM tsk_outcome_operations WHERE operation_id=?1",[command.operation.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))){
                Ok((h,r))=>Some((h,serde_json::from_str(&r).map_err(|_|TaskError::Persistence)?)),Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows))=>None,_=>return Err(TaskError::Persistence)}
        };
        if let Some((old, receipt)) = previous {
            return if old == hash {
                Ok(receipt)
            } else {
                Err(TaskError::Conflict)
            };
        }
        if record.task.revision != command.task {
            return Err(TaskError::Conflict);
        }
        let event = self
            .outcomes
            .as_ref()
            .unwrap()
            .0
            .event(
                command.event,
                &command.use_scope,
                &command.processing_epochs,
            )
            .map_err(|_| TaskError::Unavailable)?;
        let old_revision = record.task.revision.number;
        let strong = matches!(
            event.event.level,
            EvidenceLevel::ToolVerified | EvidenceLevel::UserConfirmed
        );
        let seen = record
            .stage_evidence
            .iter()
            .any(|p| p.event == command.event);
        let terminal = matches!(
            record.task.state,
            TaskState::Completed | TaskState::Cancelled
        );
        let changed = strong && !seen && !terminal;
        let reason = if !strong {
            "reported_or_observed_is_not_completion"
        } else if seen {
            "event_already_applied"
        } else if terminal {
            "terminal_task_requires_explicit_reopen"
        } else {
            "scoped_stage_recorded"
        };
        if changed {
            if record.stage_evidence.len() >= 64 {
                return Err(TaskError::Invalid);
            }
            let proof = match (
                &event.event.stage,
                &event.event.level,
                &event.verification_scope,
            ) {
                (
                    WorkStage::SavedCopy | WorkStage::DraftCreated,
                    EvidenceLevel::ToolVerified,
                    Some(VerificationScope::DocumentReadBack),
                ) if record.task.completion_standard == CompletionStandard::DraftReady => {
                    Some(CompletionProof::VerifiedDraftContent)
                }
                (
                    WorkStage::SavedCopy,
                    EvidenceLevel::ToolVerified,
                    Some(VerificationScope::DocumentReadBack | VerificationScope::FileBytesMatch),
                ) => Some(CompletionProof::VerifiedNewFile),
                (WorkStage::Delivered, EvidenceLevel::UserConfirmed, _) => {
                    Some(CompletionProof::UserConfirmedDelivery)
                }
                (
                    WorkStage::Delivered,
                    EvidenceLevel::ToolVerified,
                    Some(VerificationScope::DeliveryReceipt),
                ) => Some(CompletionProof::VerifiedDelivery),
                (
                    WorkStage::Accepted,
                    EvidenceLevel::ToolVerified,
                    Some(VerificationScope::AcceptanceReceipt),
                ) => Some(CompletionProof::VerifiedAcceptance),
                _ => None,
            };
            let complete = command.coverage == CompletionCoverage::EntireTask
                && proof
                    .as_ref()
                    .is_some_and(|p| completion_satisfied(&record.task.completion_standard, p))
                && !crate::dependencies::unresolved_dependencies(&record.task);
            if complete {
                record.task.state = TaskState::Completed;
                record.task.outcome_known = true;
                record.state_reason = None;
            } else if matches!(
                record.task.state,
                TaskState::Pending | TaskState::InProgress | TaskState::AwaitingAcceptance
            ) && matches!(
                event.event.stage,
                WorkStage::SavedCopy
                    | WorkStage::DraftCreated
                    | WorkStage::Delivered
                    | WorkStage::Accepted
            ) {
                record.task.state = TaskState::AwaitingAcceptance;
            }
            record.stage_evidence.push(TaskStageEvidence {
                event: command.event,
                stage: event.event.stage.clone(),
                level: event.event.level.clone(),
                verification_scope: event.verification_scope.clone(),
                epochs: command.processing_epochs.clone(),
            });
            for proof in &event.event.evidence {
                if !record.task.sources.contains(&proof.reference) {
                    record.task.sources.push(proof.reference.clone());
                }
            }
            for proof in &command.binding_evidence {
                if !record.context_evidence.contains(proof) {
                    record.context_evidence.push(proof.clone());
                }
            }
            record.task.revision.number = old_revision
                .checked_add(1)
                .filter(|n| *n <= MAX_WIRE_INTEGER)
                .ok_or(TaskError::Invalid)?;
            record.task.revision.revision_id = RevisionId::new();
            self.stamp_revision(&mut record)?;
        }
        let receipt = TaskVerificationReceipt {
            task: record.task.revision.clone(),
            state: record.task.state.clone(),
            changed,
            reason: reason.into(),
        };
        if let UseScope::RunOnly { run_id } = &command.use_scope {
            if !self.outcome_live(&command, &record.task, &gate) || !self.record_live(&record) {
                return Err(TaskError::Unavailable);
            }
            let mut runs = self.temporary.lock().map_err(|_| TaskError::Persistence)?;
            let state = runs.entry(*run_id).or_default();
            if state.outcome_operations.len() >= 4096 {
                return Err(TaskError::Unavailable);
            }
            if changed {
                state.history.insert(
                    (record.task.task_id, record.task.revision.number),
                    record.clone(),
                );
                state.tasks.insert(record.task.task_id, record);
            }
            state
                .outcome_operations
                .insert(command.operation, (hash, receipt.clone()));
            return Ok(receipt);
        }
        let spec = CommandSpec {
            idempotency_key: format!("tsk:outcome:{}", command.operation),
            input_hash: hash.clone(),
            epochs: command.processing_epochs.clone(),
            compare_and_swap: if changed {
                vec![CompareAndSwap {
                    entity_key: format!("task:{}", record.task.task_id),
                    expected_revision: old_revision,
                }]
            } else {
                vec![]
            },
        };
        self.writer.command(&spec,||if self.outcome_live(&command,&record.task,&gate)&&self.record_live(&record){Ok(())}else{Err(StorageError::Rejected("task_outcome_gate_changed".into()))},|tx|{
            if changed {let body=serde_json::to_string(&record).unwrap();tx.execute("UPDATE tsk_tasks SET current_json=?1,state=?2 WHERE task_id=?3",rusqlite::params![body,serde_json::to_string(&record.task.state).unwrap(),record.task.task_id.to_string()])?;
                tx.execute("INSERT INTO tsk_task_history VALUES(?1,?2,?3)",rusqlite::params![record.task.task_id.to_string(),record.task.revision.number as i64,body])?;}
            tx.execute("INSERT INTO tsk_outcome_operations VALUES(?1,?2,?3)",rusqlite::params![command.operation.to_string(),hash,serde_json::to_string(&receipt).unwrap()])?;
            tx.emit("task.stage_checked",json!({"task":record.task.task_id,"event":command.event,"state":record.task.state,"changed":changed}))?;
            Ok(serde_json::to_value(&receipt).unwrap())
        }).map_err(|e|match e {StorageError::Conflict=>TaskError::Conflict,StorageError::Rejected(_)=>TaskError::Unavailable,_=>TaskError::Persistence})?;
        if !self.outcome_live(&command, &record.task, &gate) {
            return Err(TaskError::Unavailable);
        }
        Ok(receipt)
    }
}
