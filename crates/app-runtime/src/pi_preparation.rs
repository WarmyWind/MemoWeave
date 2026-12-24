//! Bind a work request to an actually recalled task. Only independent copies
//! collected for this binding may project a stage, after the model turn exits.
use crate::{
    pi_files::PiFiles,
    pi_query::PiQuery,
    work_registry::{RootWorkRegistry, WorkGate},
};
use memoweave_agent_host::{ParameterKind, ToolError, ToolRegistration};
use memoweave_desktop::{
    BuiltinArtifact, BuiltinCopyPublication, BuiltinPreparation, BuiltinTurnTarget,
};
use memoweave_domain::*;
use memoweave_execution::OutputFormat;
use memoweave_ingestion::EvidenceResolver;
use memoweave_policy::UseScope;
use memoweave_policy::session_permissions::ToolImpact;
use memoweave_tasks::{Acceptance, CompletionCoverage, Task, TaskState, TaskVerificationCommand};
use memoweave_understanding::{EvidenceLevel, WorkStage};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    task: RunId,
    formats: Vec<OutputFormat>,
}
fn selection(value: &Value) -> Option<Selection> {
    let s: Selection = serde_json::from_value(value.clone()).ok()?;
    (!s.formats.is_empty()
        && s.formats.len() <= 2
        && !s
            .formats
            .iter()
            .enumerate()
            .any(|(i, f)| s.formats[..i].contains(f)))
    .then_some(s)
}
fn name(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Markdown => "markdown",
        OutputFormat::Docx => "docx",
    }
}
fn eligible(task: &Task, owner: EntityId) -> bool {
    task.assignee == Some(owner)
        && task.acceptance == Acceptance::Accepted
        && matches!(
            task.state,
            TaskState::Pending | TaskState::InProgress | TaskState::AwaitingAcceptance
        )
        && task.use_scope == UseScope::LongTerm
        && !task.sources.is_empty()
        && task.sources.len() <= 32
}
#[derive(Clone)]
struct Copy {
    id: RunId,
    format: OutputFormat,
    source: SourceRef,
    event: EntityId,
}
#[derive(Clone)]
struct Plan {
    token: RunId,
    turn: RunId,
    query_revision: u64,
    task: Task,
    formats: Vec<OutputFormat>,
    epochs: Epochs,
    model_revision: u64,
    copies: Vec<Copy>,
    unaccounted_commits: BTreeMap<&'static str, usize>,
    retry_only: Option<OutputFormat>,
    view: BuiltinPreparation,
    settled: bool,
}
pub(crate) struct RetryPlan(Plan);
#[derive(Default)]
struct State {
    turn: Option<(RunId, u64)>,
    offers: BTreeMap<RunId, Task>,
    plan: Option<Plan>,
}
pub(crate) struct PiPreparation {
    query: Arc<PiQuery>,
    works: Arc<RootWorkRegistry>,
    state: Mutex<State>,
}
impl PiPreparation {
    pub fn new(query: Arc<PiQuery>, works: Arc<RootWorkRegistry>) -> Arc<Self> {
        Arc::new(Self {
            query,
            works,
            state: Mutex::new(State::default()),
        })
    }
    pub fn reset(&self) {
        if let Ok(mut s) = self.state.lock() {
            *s = State::default()
        }
    }
    /// Offered handles are local, current-turn bindings; UUIDs from documents
    /// or earlier model turns cannot choose a task.
    pub fn offer(&self) -> Value {
        let Ok(service) = self.query.services() else {
            return json!([]);
        };
        let Some(scope) = self.query.snapshot() else {
            return json!([]);
        };
        let Ok(tasks) = self.query.preparation_tasks() else {
            return json!([]);
        };
        let mut current = vec![];
        for task in tasks {
            if current.iter().any(|t: &Task| t.task_id == task.task_id)
                || !eligible(&task, service.profile.identity().owner)
            {
                continue;
            }
            if service
                .tasks
                .task(task.task_id, &task.use_scope)
                .is_ok_and(|r| r.task.revision == task.revision)
            {
                current.push(task)
            }
        }
        let Ok(mut s) = self.state.lock() else {
            return json!([]);
        };
        if s.turn != Some((scope.turn, scope.revision)) {
            *s = State {
                turn: Some((scope.turn, scope.revision)),
                ..State::default()
            }
        }
        if s.plan.is_none() {
            for task in current.into_iter().take(8) {
                if !s.offers.values().any(|t| t.revision == task.revision) && s.offers.len() < 8 {
                    s.offers.insert(RunId::new(), task);
                }
            }
        }
        json!(s.offers.iter().map(|(token,t)|json!({"task_token":token,"title":t.title,"project":t.project,"due_original":t.due_original,"completion_standard":t.completion_standard,"note":"Choose only the task meant by this explicit work request. Same-name or missing decisive information requires clarification, not guessing."})).collect::<Vec<_>>())
    }
    fn select(&self, value: &Value, live: &dyn Fn() -> bool) -> Result<Value, ToolError> {
        let selected = selection(value).ok_or(ToolError::Invalid)?;
        let service = self.query.services().map_err(|_| ToolError::Unavailable)?;
        let scope = self.query.snapshot().ok_or(ToolError::Denied)?;
        if !scope.permits_preparation_lookup() || !live() || !self.query.context_current() {
            return Err(ToolError::Denied);
        }
        let task = {
            let s = self.state.lock().map_err(|_| ToolError::Unavailable)?;
            if s.turn != Some((scope.turn, scope.revision)) {
                return Err(ToolError::Stale);
            }
            if let Some(plan) = &s.plan {
                return if plan.token == selected.task && plan.formats == selected.formats {
                    Ok(
                        json!({"selected":true,"task":plan.task.task_id,"meaning":"Only a preparation binding; no task state has changed."}),
                    )
                } else {
                    Err(ToolError::Denied)
                };
            }
            s.offers
                .get(&selected.task)
                .cloned()
                .ok_or(ToolError::Denied)?
        };
        let current = service
            .tasks
            .task(task.task_id, &task.use_scope)
            .map_err(|_| ToolError::Stale)?;
        if current.task.revision != task.revision
            || !eligible(&current.task, service.profile.identity().owner)
        {
            return Err(ToolError::Stale);
        }
        let epochs = service
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| ToolError::Stale)?
            .epochs;
        let model_revision = service
            .llm
            .snapshot()
            .map_err(|_| ToolError::Stale)?
            .0
            .revision;
        let view = BuiltinPreparation {
            task: task.task_id,
            task_revision: task.revision.clone(),
            title: task.title.clone(),
            formats: selected.formats.iter().map(|f| name(*f).into()).collect(),
            verified_formats: vec![],
            retry_format: None,
            state: "preparing".into(),
            task_state: serde_json::to_value(&task.state)
                .map_err(|_| ToolError::Invalid)?
                .as_str()
                .ok_or(ToolError::Invalid)?
                .into(),
        };
        // Broker authorization can read this preparation's state.
        if !live() {
            return Err(ToolError::Stale);
        }
        let mut s = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        if s.turn != Some((scope.turn, scope.revision)) || s.plan.is_some() {
            return Err(ToolError::Stale);
        }
        s.plan = Some(Plan {
            token: selected.task,
            turn: scope.turn,
            query_revision: scope.revision,
            task,
            formats: selected.formats,
            epochs,
            model_revision,
            copies: vec![],
            unaccounted_commits: BTreeMap::new(),
            retry_only: None,
            view,
            settled: false,
        });
        Ok(
            json!({"selected":true,"meaning":"Only a native preparation binding. Save every requested format through write_markdown/write_docx. Task stage is verified after this turn ends; no delivery or completion is authorized."}),
        )
    }
    pub fn tool(self: &Arc<Self>) -> ToolRegistration {
        let authorize = self.clone();
        let execute = self.clone();
        ToolRegistration {name:"select_preparation_task".into(),description:"Bind this explicit work request to ONE task_token returned by memory_search.preparation_targets before writing drafts. List all requested formats: markdown and/or docx. This selects existing background only: no task creation, no completion and no external delivery. If the intended person/task/date is ambiguous, ask only the decisive clarification and preserve found background. Never select a guessed task or fabricate a token. If no actual task was recalled, draft without linking a task.".into(),
            parameters:ParameterKind::Structured{schema:json!({"type":"object","properties":{"task":{"type":"string","format":"uuid"},"formats":{"type":"array","items":{"type":"string","enum":["markdown","docx"]},"minItems":1,"maxItems":2,"uniqueItems":true}},"required":["task","formats"],"additionalProperties":false}),validate:Arc::new(|v|selection(v).is_some())},
            impact:ToolImpact::Read,resource:crate::profile::memory_resource(),
            authorize:Arc::new(move|_,epochs,_|authorize.query.snapshot().is_some_and(|q|q.permits_preparation_lookup())&&authorize.query.services().is_ok_and(|s|crate::desktop_pi::memory_access(&s.profile,&s.llm)&&s.profile.policy().cache_stamp().is_ok_and(|p|p.epochs==*epochs))),
            execute:Arc::new(move|v,live|execute.select(v,live))}
    }
    pub fn input_dependencies(&self) -> Result<Value, ToolError> {
        let s = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        Ok(s.plan.as_ref().map_or(Value::Null,|p|json!({"token":p.token,"turn":p.turn,"query_revision":p.query_revision,"task":p.task,"formats":p.formats,"retry_only":p.retry_only,"epochs":p.epochs,"model_revision":p.model_revision})))
    }
    pub fn project(&self) -> Option<EntityId> {
        self.state.lock().ok()?.plan.as_ref()?.task.project
    }
    pub fn target_current(&self) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        let binding = state
            .plan
            .as_ref()
            .filter(|plan| !plan.settled)
            .map(|plan| {
                (
                    plan.task.task_id,
                    plan.task.revision.clone(),
                    plan.task.use_scope.clone(),
                )
            });
        drop(state);
        binding.is_none_or(|(task, expected, scope)| {
            self.query.services().is_ok_and(|service| {
                service
                    .tasks
                    .current_revision_token(task, &scope)
                    .is_ok_and(|current| current == expected)
            })
        })
    }
    pub fn retry_only(&self) -> Option<&'static str> {
        self.active_retry().ok().flatten().map(name)
    }
    fn active_retry(&self) -> Result<Option<OutputFormat>, ToolError> {
        let state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        Ok(state
            .plan
            .as_ref()
            .filter(|plan| !plan.settled)
            .and_then(|plan| plan.retry_only))
    }
    pub fn permits_impact(&self, impact: ToolImpact) -> bool {
        matches!(impact, ToolImpact::Read | ToolImpact::CreateFile)
            || self.active_retry().is_ok_and(|retry| retry.is_none())
    }
    pub fn permits_format(&self, format: OutputFormat) -> bool {
        self.active_retry()
            .is_ok_and(|retry| retry.is_none_or(|only| only == format && self.target_current()))
    }
    pub fn write_attempt(&self, format: OutputFormat) -> Result<Option<RunId>, ToolError> {
        let state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        let Some(plan) = state.plan.as_ref().filter(|plan| !plan.settled) else {
            return Ok(None);
        };
        if plan.retry_only.is_some_and(|only| {
            only != format
                || plan.copies.iter().any(|copy| copy.format == format)
                || plan
                    .unaccounted_commits
                    .get(name(format))
                    .copied()
                    .unwrap_or(0)
                    > 0
        }) {
            return Err(ToolError::Denied);
        }
        Ok(Some(plan.token))
    }
    pub fn note_commit(&self, token: Option<RunId>, format: OutputFormat, uncertain: bool) {
        if let Ok(mut state) = self.state.lock()
            && let Some(plan) = state
                .plan
                .as_mut()
                .filter(|p| Some(p.token) == token && !p.settled)
        {
            let count = plan.unaccounted_commits.entry(name(format)).or_default();
            if uncertain {
                *count += 1;
            } else {
                *count = count.saturating_sub(1);
            }
        }
    }
    pub(crate) fn retry_plan(
        &self,
        expected: BuiltinTurnTarget,
        files: &PiFiles,
    ) -> Option<RetryPlan> {
        let plan = self.state.lock().ok()?.plan.clone()?;
        let missing = plan
            .formats
            .iter()
            .copied()
            .find(|format| plan.view.retry_format.as_deref() == Some(name(*format)))?;
        if !plan.settled
            || (plan.turn, plan.query_revision) != (expected.turn, expected.scope_revision)
            || !self.query.context_current()
            || self.query.snapshot().is_none_or(|scope| {
                (scope.turn, scope.revision) != (plan.turn, plan.query_revision) || scope.read_only
            })
        {
            return None;
        }
        let service = self.query.services().ok()?;
        let valid = service
            .profile
            .policy()
            .cache_stamp()
            .is_ok_and(|s| s.epochs == plan.epochs)
            && service
                .llm
                .snapshot()
                .is_ok_and(|s| s.0.revision == plan.model_revision)
            && crate::desktop_pi::memory_access(&service.profile, &service.llm)
            && service
                .tasks
                .current_revision_token(plan.task.task_id, &plan.task.use_scope)
                .is_ok_and(|r| r == plan.task.revision)
            && plan.task.sources.iter().all(|r| {
                service
                    .sources
                    .resolve(r, &plan.task.use_scope)
                    .is_ok_and(|v| v.current_revision == r.source_revision)
            })
            && !plan.copies.is_empty()
            && plan
                .copies
                .iter()
                .all(|copy| files.remains_verified(copy.id, &plan.epochs));
        valid.then(|| {
            let mut plan = plan;
            plan.retry_only = Some(missing);
            RetryPlan(plan)
        })
    }
    pub(crate) fn install_retry(
        &self,
        RetryPlan(mut plan): RetryPlan,
        turn: RunId,
        revision: u64,
    ) -> Result<(), ToolError> {
        let mut state = self.state.lock().map_err(|_| ToolError::Unavailable)?;
        if state
            .plan
            .as_ref()
            .is_none_or(|current| current.token != plan.token || !current.settled)
        {
            return Err(ToolError::Stale);
        }
        plan.token = RunId::new();
        plan.turn = turn;
        plan.query_revision = revision;
        plan.settled = false;
        plan.view.retry_format = None;
        plan.view.state = "preparing".into();
        *state = State {
            turn: Some((turn, revision)),
            offers: BTreeMap::new(),
            plan: Some(plan),
        };
        Ok(())
    }
    pub fn view(&self) -> Option<BuiltinPreparation> {
        self.state
            .lock()
            .ok()?
            .plan
            .as_ref()
            .map(|p| p.view.clone())
    }
    pub fn record_copy(
        &self,
        id: RunId,
        format: OutputFormat,
        publication: &BuiltinCopyPublication,
    ) {
        let Some(source) = publication.source.clone() else {
            return;
        };
        let Some(event) = publication.work_event else {
            return;
        };
        if publication.state != "saved_copy" || publication.temporary {
            return;
        }
        if let Ok(mut s) = self.state.lock()
            && let Some(plan) = &mut s.plan
            && !plan.settled
            && plan.formats.contains(&format)
            && plan.copies.len() < 32
        {
            let count = plan.unaccounted_commits.entry(name(format)).or_default();
            *count = count.saturating_sub(1);
            plan.copies.push(Copy {
                id,
                format,
                source,
                event,
            });
            plan.view.verified_formats = plan
                .formats
                .iter()
                .filter(|f| plan.copies.iter().any(|c| c.format == **f))
                .map(|f| name(*f).into())
                .collect();
        }
    }
    pub fn finish(
        &self,
        turn: RunId,
        settle_stage: bool,
        files: &[BuiltinArtifact],
        parent: WorkGate,
    ) {
        let plan = self.state.lock().ok().and_then(|s| s.plan.clone());
        let Some(plan) = plan.filter(|p| p.turn == turn && !p.settled) else {
            return;
        };
        let copies = plan
            .copies
            .iter()
            .filter(|c| {
                files.iter().any(|f| {
                    f.id == c.id
                        && f.publication.as_ref().is_some_and(|p| {
                            p.state == "saved_copy"
                                && p.work_event == Some(c.event)
                                && p.source.as_ref() == Some(&c.source)
                        })
                })
            })
            .cloned()
            .collect::<Vec<_>>();
        let missing = plan
            .formats
            .iter()
            .filter(|format| !copies.iter().any(|c| c.format == **format))
            .collect::<Vec<_>>();
        let result = (|| {
            let service = self.query.services().ok()?;
            if !settle_stage
                || !parent()
                || self.query.snapshot().is_none_or(|q| {
                    q.turn != turn || q.revision != plan.query_revision || q.read_only
                })
            {
                return None;
            }
            if !missing.is_empty() {
                return None;
            }
            let event = copies.last()?.event;
            let current = service
                .tasks
                .task(plan.task.task_id, &plan.task.use_scope)
                .ok()?;
            if current.task.revision != plan.task.revision {
                return None;
            }
            let expected = plan.clone();
            let checked = service.clone();
            let current_parent = parent.clone();
            let copies = copies.clone();
            let gate: WorkGate = Arc::new(move || {
                current_parent()
                    && checked
                        .profile
                        .policy()
                        .cache_stamp()
                        .is_ok_and(|s| s.epochs == expected.epochs)
                    && checked
                        .llm
                        .snapshot()
                        .is_ok_and(|s| s.0.revision == expected.model_revision)
                    && crate::desktop_pi::memory_access(&checked.profile, &checked.llm)
                    && expected.task.sources.iter().all(|r| {
                        checked
                            .sources
                            .resolve(r, &expected.task.use_scope)
                            .is_ok_and(|v| v.current_revision == r.source_revision)
                    })
                    && copies.iter().all(|c| {
                        checked
                            .sources
                            .current(&c.source, &expected.task.use_scope)
                            .is_ok()
                    })
            });
            let command = TaskVerificationCommand {
                operation: RunId::new(),
                task: plan.task.revision.clone(),
                event,
                binding_evidence: plan.task.sources.clone(),
                coverage: CompletionCoverage::StageOnly,
                use_scope: plan.task.use_scope.clone(),
                processing_epochs: plan.epochs.clone(),
            };
            let target = plan.task.clone();
            self.works
                .execute(plan.task.use_scope.clone(), gate, |work| {
                    service.tasks.apply_outcome(
                        command,
                        Arc::new(move |c, t, e| {
                            work.is_live()
                                && c.coverage == CompletionCoverage::StageOnly
                                && t.task_id == target.task_id
                                && t.project == target.project
                                && e.id == event
                                && e.event.stage == WorkStage::SavedCopy
                                && e.event.level == EvidenceLevel::ToolVerified
                        }),
                    )
                })
                .ok()?
                .ok()
        })();
        if result.is_some() {
            self.query.retire_prepared_projection(plan.task.task_id)
        }
        if let Ok(mut s) = self.state.lock()
            && let Some(current) = &mut s.plan
            && current.token == plan.token
        {
            current.settled = true;
            current.view.verified_formats = current
                .formats
                .iter()
                .filter(|format| copies.iter().any(|copy| copy.format == **format))
                .map(|format| name(*format).into())
                .collect();
            let uncertain = missing.iter().any(|format| {
                current
                    .unaccounted_commits
                    .get(name(**format))
                    .copied()
                    .unwrap_or(0)
                    > 0
                    || current.copies.iter().any(|copy| copy.format == **format)
            });
            if !uncertain
                && !copies.is_empty()
                && let [format] = missing.as_slice()
            {
                current.view.retry_format = Some(name(**format).into());
            }
            current.copies = copies;
            if let Some(receipt) = result {
                current.view.task_revision = receipt.task;
                current.view.task_state = serde_json::to_value(receipt.state)
                    .ok()
                    .and_then(|s| s.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "unknown".into());
                current.view.state = "awaiting_acceptance".into();
            } else {
                current.view.state = if uncertain {
                    "output_unknown"
                } else if settle_stage && missing.is_empty() {
                    "stage_pending"
                } else {
                    "partial"
                }
                .into();
            }
        }
    }
}
