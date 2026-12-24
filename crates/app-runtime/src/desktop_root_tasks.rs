//! Native explicit task review and commands. Task truth stays in TSK.
use super::*;
use memoweave_memory::EntityKind;
use memoweave_tasks::*;
use std::time::{Duration, Instant};
fn failed() -> UiError {
    error("task_changed", "任务或授权已变化，请刷新后重新核对。")
}
fn hash(value: &impl serde::Serialize) -> Result<String, UiError> {
    use sha2::{Digest, Sha256};
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| failed())?)
    ))
}
fn choice(d: &CandidateDecision) -> TaskReviewChoice {
    match d {
        CandidateDecision::ConfirmCurrentTask => TaskReviewChoice::Confirm,
        CandidateDecision::Dismiss => TaskReviewChoice::Dismiss,
    }
}
fn can_confirm(c: &TaskCandidate, owner: EntityId) -> bool {
    c.existing_tasks.is_empty()
        && matches!(
            c.proposal.intent,
            memoweave_understanding::extraction::ExtractionIntent::Assignment
                | memoweave_understanding::extraction::ExtractionIntent::Conditional
                | memoweave_understanding::extraction::ExtractionIntent::SelfPlan
        )
        && c.proposal.existing_task_candidates.is_empty()
        && c.proposal.assignee.selected.is_none_or(|id| id == owner)
        && c.proposal.project.candidates.len() <= 1
        && matches!(
            c.proposal.disposition,
            memoweave_understanding::extraction::TaskDisposition::Review
                | memoweave_understanding::extraction::TaskDisposition::Create
        )
}
fn view(r: &TaskRecord) -> WorkTaskView {
    WorkTaskView {
        id: r.task.task_id,
        revision: r.task.revision.clone(),
        title: r.task.title.clone(),
        state: serde_json::to_value(&r.task.state)
            .unwrap()
            .as_str()
            .unwrap()
            .into(),
        acceptance: serde_json::to_value(&r.task.acceptance)
            .unwrap()
            .as_str()
            .unwrap()
            .into(),
        due_original: r.task.due_original.clone(),
        due_display: match r.task.due.primary_value() {
            serde_json::Value::Null => "日期待核对".into(),
            serde_json::Value::String(s) => s,
            value => value.to_string(),
        },
        due_confirmed: r.protected_fields.contains("due"),
        requirements: r.task.requirements.clone(),
        snoozed_until:r.snoozed_until.clone(),
        read_only: false,
    }
}
#[derive(Clone)]
pub(super) struct PendingReview {
    candidate: EntityId,
    fingerprint: String,
    decision: CandidateDecision,
    epochs: Epochs,
    owner: RevisionRef,
    until: Instant,
    command: Option<CandidateReviewCommand>,
    receipt: Option<CandidateReviewReceipt>,
}
impl DesktopRoot {
    pub(super) fn work_task(&self,id:EntityId)->Result<DesktopView,UiError> {
        let stamp = self.task_stamp()?;
        let owner = self.task_owner()?;
        let record = self.modules.tasks.task(id, &UseScope::LongTerm).map_err(|_| failed())?;
        let task = self.task_view_for_owner(&record, owner.entity.id).ok_or_else(failed)?;
        if !self.profile.policy().cache_is_current(&stamp) {
            return Err(failed());
        }
        Ok(DesktopView::WorkTask { task })
    }
    fn task_view_for_owner(&self, record: &TaskRecord, current_owner: EntityId) -> Option<WorkTaskView> {
        if record.task.assignee == Some(current_owner) {
            return Some(view(record));
        }
        let custody = self.profile.published_work()?;
        if record.task.assignee != Some(custody.previous_owner)
            || !self.modules.tasks.is_published_revision(&record.task.revision)
        {
            return None;
        }
        let mut task = view(record);
        task.read_only = true;
        Some(task)
    }
    fn task_owner(&self) -> Result<memoweave_memory::EntityRevision, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "开启本机工作记忆后即可查看今日待办与交办线索。",
            ));
        }
        self.modules
            .memory
            .entity_if_present(self.profile.identity().owner)
            .map_err(|_| failed())?
            .filter(|e| e.entity.kind == EntityKind::Person && e.entity.redirected_to.is_none())
            .ok_or_else(|| {
                error(
                    "owner_profile_required",
                    "请先在设置中填写你的称呼，再核对个人待办。",
                )
            })
    }
    fn task_stamp(&self) -> Result<memoweave_policy::PolicyCacheStamp, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "开启本机工作记忆后即可查看今日待办与交办线索。",
            ));
        }
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        if stamp.epochs.deletion != self.lifecycle.deletion_epoch() {
            return Err(failed());
        }
        Ok(stamp)
    }
    pub(super) fn work_queue(
        &self,
        task_after: Option<EntityId>,
        candidate_after: Option<EntityId>,
    ) -> Result<DesktopView, UiError> {
        let stamp = self.task_stamp()?;
        let owner = self.task_owner()?;
        let page = self
            .modules
            .tasks
            .task_queue_page(&UseScope::LongTerm, task_after, 32)
            .map_err(|_| failed())?;
        let pending = self
            .modules
            .tasks
            .candidate_queue_page(&UseScope::LongTerm, candidate_after, 32)
            .map_err(|_| failed())?;
        let tasks = page
            .tasks
            .iter()
            .filter_map(|record| self.task_view_for_owner(record, owner.entity.id))
            .collect();
        let candidates = pending
            .candidates
            .iter()
            .map(|c| {
                Ok(ReviewCandidateView {
                    id: c.candidate_id,
                    title: c.proposal.goal.text.clone(),
                    source_label: self
                        .modules
                        .sources
                        .current(&c.source.source, &UseScope::LongTerm)
                        .map_err(|_| failed())?
                        .display_name,
                    due_original: c.proposal.due_original.as_ref().map(|f| f.text.clone()),
                    can_confirm: can_confirm(c, owner.entity.id),
                })
            })
            .collect::<Result<Vec<_>, UiError>>()?;
        if !self.profile.policy().cache_is_current(&stamp) {
            return Err(failed());
        }
        Ok(DesktopView::WorkQueue {
            tasks,
            candidates,
            next_task: page.next,
            next_candidate: pending.next,
            policy_revision: stamp.epochs.policy,
        })
    }
    pub(super) fn preview_task_candidate(
        &self,
        id: EntityId,
        decision: TaskReviewChoice,
    ) -> Result<DesktopView, UiError> {
        let stamp = self.task_stamp()?;
        let owner = self.task_owner()?;
        let c = self
            .modules
            .tasks
            .review_candidate_input(id, &UseScope::LongTerm)
            .map_err(|_| failed())?;
        if c.resolution.is_some()
            || !self.profile.memory_allowed(Stage::Persist)
            || (decision == TaskReviewChoice::Confirm && !can_confirm(&c, owner.entity.id))
        {
            return Err(failed());
        }
        let source = self
            .modules
            .sources
            .current(&c.source.source, &UseScope::LongTerm)
            .map_err(|_| failed())?;
        let mut pending = self.task_reviews.lock().map_err(|_| failed())?;
        pending.retain(|_, p| p.until > Instant::now());
        if pending.len() >= 64 || !self.profile.policy().cache_is_current(&stamp) {
            return Err(failed());
        }
        let token = RunId::new();
        pending.insert(
            token,
            PendingReview {
                candidate: id,
                fingerprint: candidate_fingerprint(&c).map_err(|_| failed())?,
                decision: match decision {
                    TaskReviewChoice::Confirm => CandidateDecision::ConfirmCurrentTask,
                    TaskReviewChoice::Dismiss => CandidateDecision::Dismiss,
                },
                epochs: stamp.epochs,
                owner: owner.revision,
                until: Instant::now() + Duration::from_secs(120),
                command: None,
                receipt: None,
            },
        );
        let impacts = if decision == TaskReviewChoice::Confirm {
            vec![
                "确认这是你当前要做的工作，加入本机待办。".into(),
                "保留原话与日期疑问；是否接受、是否完成分别记录。".into(),
                "这一步不会运行 Agent 或开始执行。".into(),
            ]
        } else {
            vec![
                "本条候选不加入待办，保留这次核对决定。".into(),
                "原资料继续保留。".into(),
            ]
        };
        Ok(DesktopView::TaskCandidatePreview {
            token,
            title: c.proposal.goal.text.clone(),
            quote: c.proposal.quote.text.clone(),
            source_label: source.display_name,
            decision,
            impacts,
        })
    }
    fn before_task_write(&self) -> Result<(), UiError> {
        self.invalidate_chat()?;
        self.context_builder.invalidate().map_err(|_| failed())?;
        self.modules
            .context
            .invalidate_all()
            .map_err(|_| failed())?;
        self.works
            .cancel_all_and_wait(Duration::from_millis(500))
            .map_err(|_| error("task_cleanup_pending", "旧处理仍在退出，请稍后重新核对。"))
    }
    pub(super) fn apply_task_candidate(&self, token: RunId) -> Result<DesktopView, UiError> {
        let _edit = self.task_edits.lock().map_err(|_| failed())?;
        let mut p = self
            .task_reviews
            .lock()
            .map_err(|_| failed())?
            .get(&token)
            .cloned()
            .ok_or_else(failed)?;
        let stamp = self.task_stamp()?;
        let owner = self.task_owner()?;
        if Instant::now() >= p.until
            || stamp.epochs != p.epochs
            || owner.revision != p.owner
            || !self.profile.memory_allowed(Stage::Persist)
        {
            return Err(failed());
        }
        let current = self
            .modules
            .tasks
            .review_candidate_input(p.candidate, &UseScope::LongTerm)
            .map_err(|_| failed())?;
        if let Some(receipt) = &p.receipt {
            if current
                .resolution
                .as_ref()
                .is_none_or(|r| r.receipt.operation != receipt.operation)
            {
                return Err(failed());
            }
            return Ok(DesktopView::TaskCandidateApplied {
                candidate: receipt.candidate,
                task: receipt.task.clone(),
                decision: choice(&receipt.decision),
            });
        }
        if candidate_fingerprint(&current).map_err(|_| failed())? != p.fingerprint {
            return Err(failed());
        }
        self.before_task_write()?;
        if p.command.is_none() {
            let mut intent = CandidateReviewIntent {
                operation: token,
                actor: owner.entity.id,
                candidate: p.candidate,
                expected_sha256: p.fingerprint.clone(),
                use_scope: UseScope::LongTerm,
                processing_epochs: p.epochs.clone(),
                decision: p.decision.clone(),
            };
            let (reference, epochs) =
                self.user_inputs
                    .publish("交办核对", p.epochs.policy, |epochs| {
                        intent.processing_epochs = epochs.clone();
                        candidate_review_confirmation(&intent)
                    })?;
            p.epochs = epochs;
            p.command = Some(CandidateReviewCommand {
                intent,
                confirmation: reference,
            });
            self.task_reviews
                .lock()
                .map_err(|_| failed())?
                .insert(token, p.clone());
        }
        let command = p.command.clone().ok_or_else(failed)?;
        let proof = hash(&command)?;
        let profile = self.profile.clone();
        let memory = self.modules.memory.clone();
        let owner_revision = p.owner.clone();
        let epochs = p.epochs.clone();
        let base: crate::work_registry::WorkGate = Arc::new(move || {
            profile
                .policy()
                .cache_stamp()
                .is_ok_and(|s| s.epochs == epochs)
                && profile.memory_allowed(Stage::Persist)
                && profile.memory_allowed(Stage::QueryDisplay)
                && memory
                    .entity_if_present(owner_revision.entity_id)
                    .is_ok_and(|e| e.is_some_and(|e| e.revision == owner_revision))
        });
        let receipt = self
            .works
            .execute(UseScope::LongTerm, base, |work| {
                self.modules.tasks.review_candidate(
                    command,
                    Arc::new(move |c| work.is_live() && hash(c).is_ok_and(|s| s == proof)),
                )
            })
            .map_err(|_| failed())?
            .map_err(|_| failed())?;
        p.receipt = Some(receipt.clone());
        self.task_reviews
            .lock()
            .map_err(|_| failed())?
            .insert(token, p);
        Ok(DesktopView::TaskCandidateApplied {
            candidate: receipt.candidate,
            task: receipt.task,
            decision: choice(&receipt.decision),
        })
    }
    pub(super) fn set_work_task_deadline(
        &self,
        operation: RunId,
        expected: &RevisionRef,
        date: &str,
        time: Option<&str>,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        use chrono::Datelike;
        let invalid = || {
            error(
                "invalid_deadline",
                "请填写有效日期和钟点；未指定钟点时将只记录日期。",
            )
        };
        let parsed = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| invalid())?;
        if parsed.format("%Y-%m-%d").to_string() != date || !(1900..=9999).contains(&parsed.year())
        {
            return Err(invalid());
        }
        let expression = if let Some(time) = time {
            let parsed = chrono::NaiveTime::parse_from_str(time, "%H:%M").map_err(|_| invalid())?;
            if parsed.format("%H:%M").to_string() != time {
                return Err(invalid());
            }
            format!("{date} {time}")
        } else {
            date.to_owned()
        };
        self.apply_work_task_action(
            operation,
            expected,
            TaskUserAction::SetDue {
                expression,
                timezone: Some("Asia/Shanghai".into()),
            },
            expected_policy,
        )
    }
    pub(super) fn control_work_task(
        &self,
        operation: RunId,
        expected: &RevisionRef,
        control: &TaskControl,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        let action = match control {
            TaskControl::Snooze15Minutes=>TaskUserAction::Snooze {until:TimeMark {utc:chrono::Utc::now()+chrono::Duration::minutes(15),original_timezone:"Asia/Shanghai".into(),uncertainty_ms:0}},
            TaskControl::Start => TaskUserAction::Start,
            TaskControl::Complete => TaskUserAction::MarkCompleted,
            TaskControl::Cancel => TaskUserAction::Cancel,
            TaskControl::Reopen => TaskUserAction::Reopen,
            TaskControl::Accept => TaskUserAction::SetAcceptance {
                acceptance: Acceptance::Accepted,
            },
            TaskControl::Decline => TaskUserAction::SetAcceptance {
                acceptance: Acceptance::Declined,
            },
        };
        self.apply_work_task_action(operation, expected, action, expected_policy)
    }
    fn apply_work_task_action(
        &self,
        operation: RunId,
        expected: &RevisionRef,
        action: TaskUserAction,
        expected_policy: u64,
    ) -> Result<DesktopView, UiError> {
        // A bounded background reminder page shares this lock. Waiting for it
        // must not report a false task/permission change to an explicit edit.
        let _edit = self.task_edits.lock().map_err(|_| failed())?;
        let stamp = self.task_stamp()?;
        let owner = self.task_owner()?;
        if stamp.epochs.policy != expected_policy || !self.profile.memory_allowed(Stage::Persist) {
            return Err(failed());
        }
        let old = self
            .modules
            .tasks
            .task(expected.entity_id, &UseScope::LongTerm)
            .map_err(|_| failed())?;
        if old.task.revision != *expected || old.task.assignee != Some(owner.entity.id) {
            return Err(failed());
        }
        self.before_task_write()?;
        let mut intent = TaskUserIntent {
            operation,
            actor: owner.entity.id,
            task: expected.clone(),
            use_scope: UseScope::LongTerm,
            processing_epochs: stamp.epochs,
            action,
        };
        let (confirmation, epochs) =
            self.user_inputs
                .publish("待办状态核对", expected_policy, |epochs| {
                    intent.processing_epochs = epochs.clone();
                    task_command_confirmation(&intent)
                })?;
        let command = TaskUserCommand {
            intent,
            confirmation,
        };
        let proof = hash(&command)?;
        let profile = self.profile.clone();
        let memory = self.modules.memory.clone();
        let revision = owner.revision;
        let base: crate::work_registry::WorkGate = Arc::new(move || {
            profile
                .policy()
                .cache_stamp()
                .is_ok_and(|s| s.epochs == epochs)
                && profile.memory_allowed(Stage::Persist)
                && profile.memory_allowed(Stage::QueryDisplay)
                && memory
                    .entity_if_present(revision.entity_id)
                    .is_ok_and(|e| e.is_some_and(|e| e.revision == revision))
        });
        self.works
            .execute(UseScope::LongTerm, base, |work| {
                self.modules.tasks.command(
                    command,
                    Arc::new(move |c| work.is_live() && hash(c).is_ok_and(|s| s == proof)),
                )
            })
            .map_err(|_| failed())?
            .map_err(|_| failed())?;
        Ok(DesktopView::WorkTaskChanged {
            task: view(
                &self
                    .modules
                    .tasks
                    .task(expected.entity_id, &UseScope::LongTerm)
                    .map_err(|_| failed())?,
            ),
        })
    }
}
