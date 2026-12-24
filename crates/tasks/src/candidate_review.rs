//! Human review of a persisted candidate. Model adoption cannot use this port.
use super::*;
use crate::due_dates::assess_due_evidence;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateDecision {
    ConfirmCurrentTask,
    Dismiss,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateReviewIntent {
    pub operation: RunId,
    pub actor: EntityId,
    pub candidate: EntityId,
    pub expected_sha256: String,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
    pub decision: CandidateDecision,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateReviewCommand {
    pub intent: CandidateReviewIntent,
    pub confirmation: EvidenceRef,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateReviewReceipt {
    pub operation: RunId,
    pub candidate: EntityId,
    pub decision: CandidateDecision,
    pub task: Option<RevisionRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateResolution {
    pub request_sha256: String,
    pub reviewed_sha256: String,
    pub receipt: CandidateReviewReceipt,
    pub confirmation: EvidenceRef,
}
pub type CandidateReviewGate = Arc<dyn Fn(&CandidateReviewCommand) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskQueuePage {
    pub tasks: Vec<TaskRecord>,
    pub next: Option<EntityId>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateQueuePage {
    pub candidates: Vec<TaskCandidate>,
    pub next: Option<EntityId>,
}
pub fn candidate_fingerprint(candidate: &TaskCandidate) -> Result<String, TaskError> {
    assignment::digest(candidate)
}
pub fn candidate_review_confirmation(intent: &CandidateReviewIntent) -> String {
    serde_json::to_string(intent).expect("typed user intent")
}
impl TaskRepository {
    pub fn candidate_queue_page(
        &self,
        scope: &UseScope,
        after: Option<EntityId>,
        limit: u32,
    ) -> Result<CandidateQueuePage, TaskError> {
        if !(1..=100).contains(&limit) {
            return Err(TaskError::Invalid);
        }
        let mut rows = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .map_or(vec![], |s| {
                    s.candidates
                        .values()
                        .filter(|c| {
                            c.resolution.is_none() && after.is_none_or(|a| c.candidate_id > a)
                        })
                        .take(limit as usize + 1)
                        .cloned()
                        .collect()
                })
        } else {
            self.reader.query(|c|c.query_map("SELECT candidate_json FROM tsk_candidates WHERE candidate_id>?1 AND json_extract(candidate_json,'$.resolution') IS NULL ORDER BY candidate_id LIMIT ?2",rusqlite::params![after.map(|v|v.to_string()).unwrap_or_default(),limit+1],|r|r.get::<_,String>(0))).map_err(|_|TaskError::Persistence)?.into_iter().map(|s|serde_json::from_str::<TaskCandidate>(&s).map_err(|_|TaskError::Persistence)).collect::<Result<Vec<_>,_>>()?
        };
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next = if more {
            rows.last().map(|c| c.candidate_id)
        } else {
            None
        };
        rows.retain(|c| c.use_scope == *scope && c.resolution.is_none() && self.candidate_live(c));
        Ok(CandidateQueuePage {
            candidates: rows,
            next,
        })
    }
    pub fn task_queue_page(
        &self,
        scope: &UseScope,
        after: Option<EntityId>,
        limit: u32,
    ) -> Result<TaskQueuePage, TaskError> {
        if !(1..=100).contains(&limit) {
            return Err(TaskError::Invalid);
        }
        let mut rows = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .map_or(vec![], |s| {
                    s.tasks
                        .values()
                        .filter(|t| {
                            t.redirected_to.is_none() && after.is_none_or(|a| t.task.task_id > a)
                        })
                        .take(limit as usize + 1)
                        .cloned()
                        .collect()
                })
        } else {
            self.reader.query(|c|c.query_map("SELECT current_json FROM tsk_tasks WHERE task_id>?1 AND NOT EXISTS(SELECT 1 FROM tsk_redirects d WHERE d.old_task_id=tsk_tasks.task_id) ORDER BY task_id LIMIT ?2",rusqlite::params![after.map(|v|v.to_string()).unwrap_or_default(),limit+1],|r|r.get::<_,String>(0))).map_err(|_|TaskError::Persistence)?.into_iter().map(|s|serde_json::from_str::<TaskRecord>(&s).map_err(|_|TaskError::Persistence)).collect::<Result<Vec<_>,_>>()?
        };
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next = if more {
            rows.last().map(|r| r.task.task_id)
        } else {
            None
        };
        rows.retain(|r| r.task.use_scope == *scope && self.record_live(r));
        Ok(TaskQueuePage { tasks: rows, next })
    }
    /// Exact current candidate, including its user resolution for idempotent
    /// command replay. Ordinary pending lists hide resolved candidates.
    pub fn review_candidate_input(
        &self,
        id: EntityId,
        scope: &UseScope,
    ) -> Result<TaskCandidate, TaskError> {
        let candidate = if let UseScope::RunOnly { run_id } = scope {
            self.temporary
                .lock()
                .map_err(|_| TaskError::Persistence)?
                .get(run_id)
                .and_then(|s| s.candidates.get(&id))
                .cloned()
                .ok_or(TaskError::Unavailable)?
        } else {
            let raw = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT candidate_json FROM tsk_candidates WHERE candidate_id=?1",
                        [id.to_string()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(|_| TaskError::Unavailable)?;
            serde_json::from_str::<TaskCandidate>(&raw).map_err(|_| TaskError::Persistence)?
        };
        if candidate.use_scope != *scope || !self.candidate_live(&candidate) {
            return Err(TaskError::Unavailable);
        }
        Ok(candidate)
    }
    fn candidate_live(&self, candidate: &TaskCandidate) -> bool {
        std::iter::once(&candidate.source)
            .chain(assignment::proposal_evidence(&candidate.proposal))
            .chain(candidate.resolution.iter().map(|r| &r.confirmation))
            .all(|e| {
                self.source_allowed(&e.source)
                    && self
                        .sources
                        .resolve(e, &candidate.use_scope)
                        .is_ok_and(|r| r.current_revision == e.source_revision)
            })
    }
    fn review_live(
        &self,
        command: &CandidateReviewCommand,
        candidate: &TaskCandidate,
        gate: &CandidateReviewGate,
    ) -> bool {
        let i = &command.intent;
        (gate)(command)
            && i.processing_epochs.validate().is_ok()
            && self.candidate_live(candidate)
            && self.source_allowed(&command.confirmation.source)
            && self.memory.resolve_entity(i.actor).is_ok_and(|e| {
                e.entity.kind == memoweave_memory::EntityKind::Person
                    && e.entity.redirected_to.is_none()
            })
            && self
                .sources
                .current(&command.confirmation.source, &i.use_scope)
                .is_ok_and(|s| s.kind == SourceKind::UserCorrection)
            && self
                .sources
                .resolve(&command.confirmation, &i.use_scope)
                .is_ok_and(|r| {
                    r.current_revision == command.confirmation.source_revision
                        && r.exact_text.as_deref()
                            == Some(candidate_review_confirmation(i).as_str())
                })
    }
    pub fn review_candidate(
        &self,
        command: CandidateReviewCommand,
        gate: CandidateReviewGate,
    ) -> Result<CandidateReviewReceipt, TaskError> {
        let _edit = self.edits.lock().map_err(|_| TaskError::Persistence)?;
        let i = &command.intent;
        let mut candidate = self.review_candidate_input(i.candidate, &i.use_scope)?;
        if !self.review_live(&command, &candidate, &gate) {
            return Err(TaskError::Unavailable);
        }
        let request_hash = assignment::digest(&command)?;
        if let Some(old) = &candidate.resolution {
            return if old.request_sha256 == request_hash {
                Ok(old.receipt.clone())
            } else {
                Err(TaskError::Conflict)
            };
        }
        if candidate_fingerprint(&candidate)? != i.expected_sha256 {
            return Err(TaskError::Conflict);
        }
        let original = serde_json::to_string(&candidate).map_err(|_| TaskError::Invalid)?;
        let mut record = None;
        let mut canonical_generation = None;
        if i.decision == CandidateDecision::ConfirmCurrentTask {
            let p = &candidate.proposal;
            if !candidate.existing_tasks.is_empty()
                || !p.existing_task_candidates.is_empty()
                || !matches!(
                    p.intent,
                    ExtractionIntent::Assignment
                        | ExtractionIntent::Conditional
                        | ExtractionIntent::SelfPlan
                )
                || p.assignee.selected.is_some_and(|id| id != i.actor)
                || !matches!(
                    p.disposition,
                    TaskDisposition::Review | TaskDisposition::Create
                )
                || p.project.candidates.len() > 1
            {
                return Err(TaskError::Invalid);
            }
            // Validate every literal against the actual source, independent of
            // model eligibility. This batch is data and is never adopted.
            let batch = AssignmentBatch {
                operation: i.operation,
                current_user: i.actor,
                change_binding: None,
                extraction: ExtractionResult {
                    operation_id: JobId::new(),
                    model_identity: "user-review-validation-only".into(),
                    input: candidate.source.clone(),
                    proposals: vec![],
                    use_scope: i.use_scope.clone(),
                    processing_epochs: i.processing_epochs.clone(),
                    catalog_revisions: vec![],
                },
            };
            assignment::validate_proposal(&batch, p, &self.sources, &self.memory)?;
            canonical_generation = Some(
                self.canonical
                    .generation(&i.use_scope)
                    .map_err(|_| TaskError::Unavailable)?,
            );
            let origin = self.origin(p, &i.use_scope)?;
            let mut lookup = p.clone();
            lookup.assignee.selected = Some(i.actor);
            let mut existing = self.matches(&lookup, &origin, &i.use_scope)?;
            if existing.len() > 1 {
                return Err(TaskError::Conflict);
            }
            let existing = existing.pop();
            let due = if let Some(field) = &p.due_original {
                assess_due_evidence(&self.sources, &field.evidence, &i.use_scope, None)?.resolution
            } else {
                p.due.clone()
            };
            let dependencies = p
                .condition
                .iter()
                .map(|f| TaskDependency {
                    description: f.text.clone(),
                    resolved: None,
                    evidence: vec![f.evidence.clone()],
                })
                .collect::<Vec<_>>();
            let id = existing
                .as_ref()
                .map_or_else(EntityId::new, |record| record.task.task_id);
            let mut r = TaskRecord {
                recorded_at: None,
                task: Task {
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
                    assignee: Some(i.actor),
                    explicit_assignment: true,
                    acceptance: Acceptance::Unknown,
                    state: if dependencies.is_empty() {
                        TaskState::Pending
                    } else {
                        TaskState::WaitingOthers
                    },
                    due_original: p.due_original.as_ref().map(|f| f.text.clone()),
                    due,
                    requirements: vec![p.quote.text.clone()],
                    dependencies,
                    completion_standard: CompletionStandard::Unspecified,
                    outcome_known: false,
                    sources: vec![p.quote.evidence.clone(), command.confirmation.clone()],
                    use_scope: i.use_scope.clone(),
                },
                origins: vec![origin],
                context_evidence: assignment::proposal_evidence(p)
                    .into_iter()
                    .cloned()
                    .collect(),
                protected_fields: BTreeSet::from(["assignee".into()]),
                redirected_to: None,
                state_reason: None,
                stage_evidence: vec![],
                reminder_generation: 1,
                snoozed_until: None,
            };
            let mut expected = 0;
            if let Some(mut current) = existing {
                if assignment::normalized_goal(&current.task.title)
                    != assignment::normalized_goal(&r.task.title)
                    || current.task.requirements != r.task.requirements
                    || current.task.due != r.task.due
                    || current.task.requester != r.task.requester
                    || !current.task.dependencies.is_empty()
                    || !r.task.dependencies.is_empty()
                {
                    return Err(TaskError::Conflict);
                }
                for origin in &r.origins {
                    if !current
                        .origins
                        .iter()
                        .any(|old| old.source == origin.source && old.quote == origin.quote)
                    {
                        current.origins.push(origin.clone());
                    }
                }
                for evidence in &r.task.sources {
                    if !current.task.sources.contains(evidence) {
                        current.task.sources.push(evidence.clone());
                    }
                }
                for evidence in &r.context_evidence {
                    if !current.context_evidence.contains(evidence) {
                        current.context_evidence.push(evidence.clone());
                    }
                }
                current.protected_fields.insert("assignee".into());
                expected = current.task.revision.number;
                current.task.revision.number = expected
                    .checked_add(1)
                    .filter(|value| *value <= MAX_WIRE_INTEGER)
                    .ok_or(TaskError::Invalid)?;
                current.task.revision.revision_id = RevisionId::new();
                r = current;
            }
            self.stamp_revision(&mut r)?;
            if !self.record_live(&r) {
                return Err(TaskError::Unavailable);
            }
            record = Some(PlannedTask {
                record: r,
                expected,
                created: expected == 0,
            });
        }
        let receipt = CandidateReviewReceipt {
            operation: i.operation,
            candidate: i.candidate,
            decision: i.decision.clone(),
            task: record
                .as_ref()
                .map(|task| task.record.task.revision.clone()),
        };
        candidate.resolution = Some(CandidateResolution {
            request_sha256: request_hash.clone(),
            reviewed_sha256: i.expected_sha256.clone(),
            receipt: receipt.clone(),
            confirmation: command.confirmation.clone(),
        });
        let live = || {
            self.review_live(&command, &candidate, &gate)
                && canonical_generation.is_none_or(|generation| {
                    self.canonical
                        .generation(&i.use_scope)
                        .is_ok_and(|current| current == generation)
                })
                && record
                    .as_ref()
                    .is_none_or(|task| self.record_live(&task.record))
        };
        if let UseScope::RunOnly { run_id } = &i.use_scope {
            if !live() {
                return Err(TaskError::Unavailable);
            }
            let mut states = self.temporary.lock().map_err(|_| TaskError::Persistence)?;
            let state = states.get_mut(run_id).ok_or(TaskError::Unavailable)?;
            if let Some(task) = record {
                let r = task.record;
                state
                    .history
                    .insert((r.task.task_id, r.task.revision.number), r.clone());
                state.tasks.insert(r.task.task_id, r);
            }
            state.candidates.insert(i.candidate, candidate);
            return Ok(receipt);
        }
        let spec = CommandSpec {
            idempotency_key: format!("tsk:candidate-review:{}", i.operation),
            input_hash: request_hash,
            epochs: i.processing_epochs.clone(),
            compare_and_swap: record
                .iter()
                .map(|task| CompareAndSwap {
                    entity_key: format!("task:{}", task.record.task.task_id),
                    expected_revision: task.expected,
                })
                .collect(),
        };
        let written=self.writer.command(&spec,||if live(){Ok(())}else{Err(StorageError::Rejected("candidate-review-revoked".into()))},|tx|{
            let changed=tx.execute("UPDATE tsk_candidates SET candidate_json=?1 WHERE candidate_id=?2 AND candidate_json=?3",rusqlite::params![serde_json::to_string(&candidate).unwrap(),i.candidate.to_string(),original])?;
            if changed!=1{return Err(StorageError::Conflict)}
            if let Some(task)=&record{
                let r = &task.record;
                Self::write_active_revision(tx, r)?;
                tx.emit(if task.created { "task.created" } else { "task.source_attached" }, json!({"task_id":r.task.task_id,"revision":r.task.revision,"user_reviewed":true,"dispatch_execution":false}))?;
            }
            tx.emit("task.candidate.reviewed",json!({"candidate":i.candidate,"decision":i.decision,"task":receipt.task,"dispatch_execution":false}))?;Ok(serde_json::to_value(&receipt).unwrap())
        }).map_err(|e|match e{StorageError::Conflict=>TaskError::Conflict,StorageError::Rejected(_)=>TaskError::Unavailable,_=>TaskError::Persistence})?;
        serde_json::from_value(written.result).map_err(|_| TaskError::Persistence)
    }
}
