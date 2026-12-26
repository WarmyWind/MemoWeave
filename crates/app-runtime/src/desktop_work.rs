//! Evidence-bound assignment analysis of a native source. TSK owns tasks.
use crate::{
    desktop_llm::DesktopLlm,
    desktop_task_admission::TaskAdmission,
    lifecycle_registry::LifecycleModules,
    profile::LocalProfile,
    structured_pi::PiStructuredProvider,
    work_registry::{RootWorkRegistry, WorkGate, WorkPermit},
};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_job_runtime::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_model_gateway::*;
use memoweave_model_gateway::{
    agent_selection::AgentSelectionStore,
    llm_settings::{LlmRoute, LlmSettings},
};
use memoweave_policy::{Stage, UseScope};
use memoweave_tasks::{TaskRepository, assignment::*};
use memoweave_understanding::{UnderstandingError, extraction::*};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
fn failed() -> UiError {
    error(
        "work_processing_unavailable",
        "本轮工作分析尚未完成，请核对资料和组件状态后重试。",
    )
}
fn extraction_failed(failure: UnderstandingError) -> UiError {
    match failure {
        UnderstandingError::ProviderFailed(reason) => match reason {
            ProviderFailure::AuthenticationRequired => error(
                "work_model_authentication_required",
                "当前模型拒绝了交办分析请求。请在「设置 → 模型与对话 → 内置模型」检查登录或模型访问权限后重试。",
            ),
            ProviderFailure::RateLimited => error(
                "work_model_rate_limited",
                "当前模型达到请求频率或使用额度限制。请稍后重试，或检查服务额度。",
            ),
            ProviderFailure::ConnectionUnavailable => error(
                "work_model_connection_unavailable",
                "当前模型的连接或服务暂时不可用。请检查连接后重试。",
            ),
            ProviderFailure::TimedOut => error(
                "work_model_timed_out",
                "本轮交办分析已超时。请稍后重试。",
            ),
            ProviderFailure::ContextLimit => error(
                "work_model_context_limit",
                "这份资料超出当前模型可分析的长度。请将资料拆成较短的部分后重试。",
            ),
            ProviderFailure::InvalidOutput => error(
                "work_model_invalid_output",
                "当前模型返回的交办结果无法处理。请重试或检查模型设置。",
            ),
        },
        UnderstandingError::InferenceFailed => error(
            "work_model_inference_failed",
            "当前模型未完成交办分析。请核对模型配置或连接后重试。",
        ),
        UnderstandingError::Invalid => error(
            "work_analysis_evidence_unverified",
            "交办分析结果未能通过原文核验。请查看来源或重试。",
        ),
        _ => failed(),
    }
}
fn hash(value: &impl serde::Serialize) -> Result<String, UiError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| failed())?)
    ))
}

enum WorkModel {
    Configured {
        settings: LlmSettings,
        identity: String,
        live: WorkGate,
    },
    Local(Arc<LocalProvider>),
    LocalStructured,
}
impl WorkModel {
    fn identity(&self) -> &str {
        match self {
            Self::Configured { identity, .. } => identity,
            Self::Local(provider) => provider.model_identity(),
            Self::LocalStructured => "local-structured-todos-v1",
        }
    }
}

fn external_harness_authorized(profile: &LocalProfile) -> bool {
    profile
        .policy()
        .snapshot()
        .ok()
        .and_then(|snap| crate::agent_background::consented_provider(&snap))
        .is_some()
}

struct LocalStructuredAssignmentProvider;

fn extract_source_text_from_prompt(prompt_text: &str) -> String {
    // AssignmentExtractor concatenates `extraction-prompt.txt` with a JSON object
    // containing `"source_text": "..."`. Unwrap the JSON payload when present.
    for marker in ["{\"context\":", "{\"occurred\":", "{\"source_text\":"] {
        if let Some(pos) = prompt_text.rfind(marker)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&prompt_text[pos..])
            && let Some(src) = val.get("source_text").and_then(|v| v.as_str())
        {
            return src.to_owned();
        }
    }
    prompt_text.to_owned()
}

fn strip_todo_prefix(line: &str, in_todo_section: bool) -> Option<&str> {
    for prefix in [
        "- [ ] ",
        "- [ ]",
        "* [ ] ",
        "* [ ]",
        "☐ ",
        "☐",
        "□ ",
        "□",
        "待办：",
        "待办:",
        "行动项：",
        "行动项:",
        "TODO:",
        "TODO：",
    ] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    if in_todo_section {
        if let Some(rest) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("• "))
        {
            let trimmed = rest.trim();
            if !trimmed.starts_with("[x]") && !trimmed.starts_with("[X]") && !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
        // Numbered item like "1. 张三：..." or "1、"
        let bytes = line.as_bytes();
        let mut idx = 0;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx > 0 && idx <= 2 {
            let after = &line[idx..];
            if let Some(rest) = after
                .strip_prefix(". ")
                .or_else(|| after.strip_prefix('.'))
                .or_else(|| after.strip_prefix('、'))
                .or_else(|| after.strip_prefix(") "))
            {
                let trimmed = rest.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }
    None
}

impl ModelProvider for LocalStructuredAssignmentProvider {
    fn capability(&self) -> Capability {
        Capability::StructuredGeneration
    }
    fn model_identity(&self) -> &str {
        "local-structured-todos-v1"
    }
    fn infer(&self, request: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        let InferenceInput::StructuredText { text, .. } = &request.input else {
            return Err(InferenceError::Rejected("structured_text_required".into()));
        };
        let source_text = extract_source_text_from_prompt(text);
        let mut tasks = Vec::new();
        let mut in_todo_section = false;
        for raw_line in source_text.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('#') {
                let heading = line.trim_start_matches('#').trim();
                in_todo_section = heading.contains("待办")
                    || heading.contains("行动项")
                    || heading.contains("跟进")
                    || heading.contains("任务")
                    || heading.to_ascii_lowercase().contains("todo")
                    || heading.to_ascii_lowercase().contains("action item");
                continue;
            }
            let Some(body) = strip_todo_prefix(line, in_todo_section).filter(|s| !s.is_empty())
            else {
                continue;
            };
            let (assignee_quote, goal_part) =
                if let Some((who, task_text)) = body.split_once(['：', ':']) {
                    let who = who.trim();
                    let task_text = task_text.trim();
                    if !who.is_empty()
                        && who.chars().count() <= 12
                        && who.chars().all(|c| c.is_alphabetic() || c == ' ')
                        && !task_text.is_empty()
                    {
                        (who.to_owned(), task_text)
                    } else {
                        (String::new(), body)
                    }
                } else {
                    (String::new(), body)
                };
            let due_quote = extract_due_phrase(goal_part).unwrap_or_default();
            tasks.push(serde_json::json!({
                "quote": line,
                "goal_quote": goal_part,
                "assignee_quote": assignee_quote,
                "due_quote": due_quote,
                "condition_quote": "",
                "recipient_quote": "",
                "project_quote": "",
                "requirements_quote": ""
            }));
            // validate_extraction rejects more than 8 tasks per unit.
            if tasks.len() >= 8 {
                break;
            }
        }
        let intent = if tasks.is_empty() { "none" } else { "assignment" };
        Ok(InferenceResult {
            request_id: request.request_id,
            model_identity: self.model_identity().into(),
            input_revision: request.input_revision.clone(),
            epochs: request.epochs.clone(),
            use_scope: request.use_scope.clone(),
            output: InferenceOutput::StructuredGeneration {
                data: serde_json::json!({
                    "intent": intent,
                    "tasks": tasks,
                }),
            },
            processing_ms: 1,
            warnings: vec![],
        })
    }
}

fn extract_due_phrase(text: &str) -> Option<String> {
    for kw in [
        "今天下班前",
        "明天下班前",
        "后天下班前",
        "今天前",
        "明天前",
        "后天前",
        "本周一前",
        "本周二前",
        "本周三前",
        "本周四前",
        "本周五前",
        "本周六前",
        "本周日前",
        "本周末前",
        "本月底前",
        "下周一前",
        "下周二前",
        "下周三前",
        "下周四前",
        "下周五前",
        "下周末前",
        "下月底前",
        "本周一",
        "本周二",
        "本周三",
        "本周四",
        "本周五",
        "本周末",
        "本月底",
        "下周一",
        "下周二",
        "下周三",
        "下周四",
        "下周五",
        "下周末",
        "明天",
        "今天",
    ] {
        if let Some(pos) = text.find(kw) {
            return Some(text[pos..pos + kw.len()].to_owned());
        }
    }
    // Match "[YYYY年]M月D日/号[前|之前|截止]"
    if let Some(month_idx) = text.find('月') {
        let before = &text[..month_idx];
        let mut start = month_idx;
        for (i, ch) in before.char_indices().rev() {
            if ch.is_ascii_digit() || ch == '年' {
                start = i;
            } else {
                break;
            }
        }
        let after = &text[month_idx + '月'.len_utf8()..];
        let mut day_digits = 0usize;
        let mut chars = after.char_indices().peekable();
        while let Some((_, ch)) = chars.peek().copied() {
            if ch.is_ascii_digit() && day_digits < 2 {
                day_digits += 1;
                chars.next();
            } else {
                break;
            }
        }
        if start < month_idx && day_digits > 0 {
            if let Some((i, ch)) = chars.peek().copied() {
                if ch == '日' || ch == '号' {
                    let mut end_rel = i + ch.len_utf8();
                    let rest = &after[end_rel..];
                    for suffix in ["之前", "截止", "前"] {
                        if rest.starts_with(suffix) {
                            end_rel += suffix.len();
                            break;
                        }
                    }
                    let full_end = month_idx + '月'.len_utf8() + end_rel;
                    return Some(text[start..full_end].to_owned());
                }
            }
        }
    }
    None
}

fn configured_permission(profile: &LocalProfile, llm: &DesktopLlm, priority: Priority) -> bool {
    if priority == Priority::Background {
        crate::import_memory_policy::allowed(profile, llm)
    } else {
        crate::desktop_pi::memory_access(profile, llm)
    }
}

pub(crate) struct DesktopWork {
    profile: Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    tasks: Arc<TaskRepository>,
    works: Arc<RootWorkRegistry>,
    admission: Arc<TaskAdmission>,
    jobs: Arc<JobRuntime>,
    llm: Arc<DesktopLlm>,
    selection: Option<Arc<AgentSelectionStore>>,
    serial: Mutex<()>,
    component: Mutex<(&'static str, Option<Arc<LocalProvider>>)>,
    active: Mutex<Option<(SourceRef, RevisionRef, Arc<AtomicBool>)>>,
}
impl DesktopWork {
    pub fn new(
        profile: Arc<LocalProfile>,
        modules: &LifecycleModules,
        works: Arc<RootWorkRegistry>,
        admission: Arc<TaskAdmission>,
        llm: Arc<DesktopLlm>,
        selection: Option<Arc<AgentSelectionStore>>,
    ) -> Result<Arc<Self>, UiError> {
        let jobs = Arc::new(
            JobRuntime::new(
                profile
                    .storage()
                    .module_writer("STO")
                    .map_err(|_| failed())?,
                profile.storage().read_view(),
                2,
                300000,
            )
            .map_err(|_| failed())?,
        );
        Ok(Arc::new(Self {
            profile,
            sources: modules.sources.clone(),
            memory: modules.memory.clone(),
            tasks: modules.tasks.clone(),
            works,
            admission,
            jobs,
            llm,
            selection,
            serial: Mutex::new(()),
            component: Mutex::new(("not_configured", None)),
            active: Mutex::new(None),
        }))
    }
    fn begin_setup(&self, root: &Path, python: &Path) -> Result<(), UiError> {
        if !root.is_absolute() || !python.is_absolute() {
            return Err(error(
                "invalid_arguments",
                "工作理解组件需使用本地绝对位置。",
            ));
        }
        let mut slot = self.component.lock().map_err(|_| failed())?;
        if slot.0 != "not_configured" {
            return Err(failed());
        }
        slot.0 = "checking";
        Ok(())
    }
    fn opened(root: &Path, python: PathBuf) -> Result<Arc<LocalProvider>, UiError> {
        let provider = LocalProvider::open_cpu(config_for_install(root, python, "understanding"))
            .map_err(|_| failed())?;
        if provider.capability() != Capability::StructuredGeneration {
            return Err(failed());
        }
        Ok(Arc::new(provider))
    }
    fn install(&self, opened: Result<Arc<LocalProvider>, UiError>) -> Result<(), UiError> {
        let mut slot = self.component.lock().map_err(|_| failed())?;
        match opened {
            Ok(p) => {
                *slot = ("ready", Some(p));
                Ok(())
            }
            Err(e) => {
                *slot = ("failed", None);
                Err(e)
            }
        }
    }
    pub fn configure(&self, root: &Path, python: PathBuf) -> Result<(), UiError> {
        self.begin_setup(root, &python)?;
        self.install(Self::opened(root, python))
    }
    pub fn start(self: &Arc<Self>, root: PathBuf, python: PathBuf) -> Result<(), UiError> {
        self.begin_setup(&root, &python)?;
        let own = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("work-component-validation".into())
            .spawn(move || {
                let opened = Self::opened(&root, python);
                if let Some(owner) = own.upgrade() {
                    let _ = owner.install(opened);
                }
            })
            .is_err()
        {
            self.component.lock().map_err(|_| failed())?.0 = "failed";
            return Err(failed());
        }
        Ok(())
    }
    pub fn status(&self) -> Result<DesktopView, UiError> {
        self.status_for(Priority::Interactive)
    }

    pub(crate) fn status_for(&self, priority: Priority) -> Result<DesktopView, UiError> {
        let (settings, runtime, _) = self.llm.snapshot()?;
        let selected_pi = self
            .selection
            .as_ref()
            .and_then(|selection| selection.snapshot().ok())
            .map(|selected| selected.choice.is_pi());
        let probe_failed = self
            .llm
            .last_probe_for(settings.revision)
            .is_some_and(|p| p.state == memoweave_model_gateway::pi_probe::ProbeState::Failed);
        let ext_ok = (selected_pi == Some(false) && external_harness_authorized(&self.profile))
            || (selected_pi == Some(true) && probe_failed);
        let (model_state, model, external) = if ext_ok {
            ("ready", Some("本机结构化提取".into()), false)
        } else if let Some(choice) = settings.choice {
            let model_state = if selected_pi == Some(false) {
                "agent_unavailable"
            } else if !runtime || selected_pi.is_none() || self.llm.authentication_stamp().is_err()
            {
                "failed"
            } else if !configured_permission(&self.profile, &self.llm, priority) {
                "needs_permission"
            } else {
                "ready"
            };
            (
                model_state,
                Some(choice.model),
                choice.route != LlmRoute::Loopback,
            )
        } else {
            let state = match selected_pi {
                Some(true) => self.component.lock().map_err(|_| failed())?.0,
                Some(false) => "agent_unavailable",
                None => "failed",
            };
            (state, None, false)
        };
        let memory_enabled = self.profile.memory_allowed(Stage::QueryDisplay);
        let owner_ready = memory_enabled
            && self
                .memory
                .entity_if_present(self.profile.identity().owner)
                .map_err(|_| failed())?
                .is_some_and(|e| {
                    e.entity.kind == EntityKind::Person && e.entity.redirected_to.is_none()
                });
        let can_process = model_state == "ready"
            && owner_ready
            && self.profile.memory_allowed(Stage::Persist)
            && !self.works.is_draining().map_err(|_| failed())?;
        Ok(DesktopView::WorkUnderstandingStatus {
            model_state: model_state.into(),
            owner_ready,
            memory_enabled,
            can_process,
            model,
            external,
        })
    }

    fn select_model(&self, priority: Priority) -> Result<WorkModel, UiError> {
        let (settings, runtime, _) = self.llm.snapshot()?;
        let selection = self.selection.clone().ok_or_else(failed)?;
        let selected = selection.snapshot().map_err(|_| failed())?;
        if !selected.choice.is_pi() {
            if external_harness_authorized(&self.profile) {
                return Ok(WorkModel::LocalStructured);
            }
            return Err(error(
                "work_agent_unavailable",
                "当前代理没有交办分析入口，请在设置中核对 Agent。",
            ));
        }
        let probe_failed = self
            .llm
            .last_probe_for(settings.revision)
            .is_some_and(|p| p.state == memoweave_model_gateway::pi_probe::ProbeState::Failed);
        if probe_failed {
            return Ok(WorkModel::LocalStructured);
        }
        if settings.choice.is_none() {
            return self
                .component
                .lock()
                .map_err(|_| failed())?
                .1
                .clone()
                .map(WorkModel::Local)
                .ok_or_else(|| {
                    error(
                        "work_component_not_ready",
                        "请先在设置中配置交办分析使用的模型。",
                    )
                });
        }
        if !runtime {
            return Err(error(
                "work_component_not_ready",
                "已配置模型的 Pi 运行组件尚未就绪。",
            ));
        }
        if !configured_permission(&self.profile, &self.llm, priority) {
            return Err(error(
                "work_model_permission_required",
                "请允许当前模型使用这项工作资料后重试。",
            ));
        }
        let auth = self.llm.authentication_stamp()?;
        let revision = settings.revision;
        let profile = self.profile.clone();
        let llm = self.llm.clone();
        let live: WorkGate = Arc::new(move || {
            configured_permission(&profile, &llm, priority)
                && selection.snapshot().is_ok_and(|current| {
                    current.revision == selected.revision && current.choice.is_pi()
                })
                && llm
                    .snapshot()
                    .is_ok_and(|(current, ready, _)| ready && current.revision == revision)
                && llm
                    .authentication_stamp()
                    .is_ok_and(|current| current == auth)
        });
        let identity = PiStructuredProvider::identity(&settings).map_err(|_| failed())?;
        Ok(WorkModel::Configured {
            settings,
            identity,
            live,
        })
    }

    fn bound_provider(
        &self,
        model: &WorkModel,
        permit: ModelJobPermit,
        work: &WorkPermit,
        live: WorkGate,
        evidence: &EvidenceRef,
        priority: Priority,
    ) -> Result<Arc<dyn ModelProvider>, UiError> {
        match model {
            WorkModel::LocalStructured => Ok(Arc::new(LocalStructuredAssignmentProvider)),
            WorkModel::Local(provider) => {
                let proof = serde_json::to_value(&permit).map_err(|_| failed())?;
                let bound = JobBoundLocalProvider::new(
                    provider.clone(),
                    permit,
                    work.cancellation_signal(),
                    Arc::new(move |p| live() && serde_json::to_value(p).is_ok_and(|v| v == proof)),
                )
                .map_err(|_| failed())?;
                Ok(Arc::new(bound))
            }
            WorkModel::Configured { settings, .. } => {
                let profile = self.profile.clone();
                let llm = self.llm.clone();
                let sources = self.sources.clone();
                let evidence = evidence.clone();
                let allowed: WorkGate = Arc::new(move || {
                    live()
                        && if priority == Priority::Background {
                            sources
                                .current(&evidence.source, &UseScope::LongTerm)
                                .is_ok_and(|record| {
                                    record.revision == evidence.source_revision
                                        && crate::import_memory_policy::source_allowed(
                                            &profile, &llm, &record,
                                        )
                                })
                        } else {
                            crate::desktop_pi::evidence_egress(&profile, &llm, &sources, &evidence)
                        }
                });
                if !allowed() {
                    return Err(error(
                        "work_model_source_denied",
                        "这份资料尚未获得当前模型的使用许可。",
                    ));
                }
                let provider = PiStructuredProvider::new(
                    self.llm.runtime()?,
                    self.llm.shared_store()?,
                    settings,
                    work.clone(),
                    allowed,
                )
                .map_err(|_| failed())?
                .for_assignment(permit);
                Ok(Arc::new(provider))
            }
        }
    }
    pub fn cancel(&self, source: &SourceRef, revision: &RevisionRef) -> Result<bool, UiError> {
        {
            let active = self.active.lock().map_err(|_| failed())?;
            if let Some((s, r, signal)) = &*active {
                if s != source || r != revision {
                    return Err(error(
                        "work_processing_other_source",
                        "当前处理与这份资料不匹配。",
                    ));
                }
                signal.store(true, Ordering::Release);
            } else {
                return Ok(false);
            }
        }
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            if self.active.lock().map_err(|_| failed())?.is_none() {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(true)
    }
    fn result(&self, receipt: WorkProcessingReceipt) -> Result<DesktopView, UiError> {
        let candidates = self.read_candidates(&receipt.source, &receipt.source_revision)?;
        Ok(DesktopView::WorkProcessed {
            receipt,
            candidates,
        })
    }
    pub fn read_candidates(
        &self,
        source: &SourceRef,
        revision: &RevisionRef,
    ) -> Result<Vec<WorkCandidatePreview>, UiError> {
        if self
            .sources
            .current(source, &UseScope::LongTerm)
            .map_err(|_| failed())?
            .revision
            != *revision
        {
            return Err(failed());
        }
        let mut candidates = vec![];
        for c in self
            .tasks
            .candidates_for_source(&UseScope::LongTerm, source)
            .map_err(|_| failed())?
        {
            if c.source.source == *source && c.source.source_revision == *revision {
                if candidates.len() >= 64 {
                    break;
                }
                candidates.push(WorkCandidatePreview {
                    id: c.candidate_id,
                    goal: c.proposal.goal.text.clone(),
                    due_original: c.proposal.due_original.as_ref().map(|f| f.text.clone()),
                    reasons: c.reasons.clone(),
                });
            }
        }
        Ok(candidates)
    }
    pub fn process(
        self: &Arc<Self>,
        request: RunId,
        source: &SourceRef,
        expected: &RevisionRef,
        policy_revision: u64,
    ) -> Result<DesktopView, UiError> {
        self.process_guarded(
            request,
            source,
            expected,
            policy_revision,
            Arc::new(|| true),
            Priority::Interactive,
        )
    }
    /// Native background coordinator supplies a live batch/cancellation guard.
    pub(crate) fn process_guarded(
        self: &Arc<Self>,
        request: RunId,
        source: &SourceRef,
        expected: &RevisionRef,
        policy_revision: u64,
        parent: WorkGate,
        priority: Priority,
    ) -> Result<DesktopView, UiError> {
        if !parent() {
            return Err(failed());
        }
        let _serial = self
            .serial
            .try_lock()
            .map_err(|_| error("work_processing_busy", "已有资料正在分析，请稍后重试。"))?;
        let model = self.select_model(priority)?;
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        if stamp.epochs.policy != policy_revision
            || !self.profile.memory_allowed(Stage::Persist)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(error("settings_changed", "请开启工作记忆并刷新授权状态。"));
        }
        let owner = self
            .memory
            .entity_if_present(self.profile.identity().owner)
            .map_err(|_| failed())?
            .filter(|e| e.entity.kind == EntityKind::Person && e.entity.redirected_to.is_none())
            .ok_or_else(|| error("owner_profile_required", "请先在设置中明确你的称呼。"))?;
        let record = self
            .sources
            .current(source, &UseScope::LongTerm)
            .map_err(|_| failed())?;
        if record.revision != *expected
            || !matches!(
                record.kind,
                SourceKind::ImportedDocument
                    | SourceKind::ImportedImage
                    | SourceKind::ImportedAudio
                    | SourceKind::Screen
                    | SourceKind::Microphone
                    | SourceKind::SystemAudio
            )
        {
            return Err(failed());
        }
        let view = self
            .sources
            .view(source, &UseScope::LongTerm)
            .map_err(|_| failed())?;
        let units = if matches!(record.kind, SourceKind::ImportedImage | SourceKind::Screen) {
            match memoweave_ingestion::import_media::image_text_projection(&view)
                .map_err(|_| failed())?
            {
                Some(unit) => vec![unit],
                None => view
                    .units
                    .iter()
                    .filter(|u| !u.text.trim().is_empty())
                    .collect(),
            }
        } else {
            view.units
                .iter()
                .filter(|u| !u.text.trim().is_empty())
                .collect::<Vec<_>>()
        };
        if units.is_empty() {
            return Err(error(
                "work_text_required",
                "这份资料还没有可分析文字，请先完成识别。",
            ));
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        *self.active.lock().map_err(|_| failed())? =
            Some((source.clone(), expected.clone(), cancelled.clone()));
        struct Clear<'a>(&'a DesktopWork);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut active) = self.0.active.lock() {
                    *active = None;
                }
            }
        }
        let _active = Clear(self);
        let profile = self.profile.clone();
        let sources = self.sources.clone();
        let original = record.clone();
        let current = stamp.clone();
        let memory = self.memory.clone();
        let owner_revision = owner.revision.clone();
        let model_live = match &model {
            WorkModel::Configured { live, .. } => live.clone(),
            WorkModel::Local(_) | WorkModel::LocalStructured => Arc::new(|| true),
        };
        let base: WorkGate = Arc::new(move || {
            parent()
                && !cancelled.load(Ordering::Acquire)
                && model_live()
                && profile.policy().cache_is_current(&current)
                && profile.memory_allowed(Stage::Persist)
                && profile
                    .retention()
                    .allows(&crate::desktop_root::text_retention_key(&original.source))
                && sources
                    .current(&original.source, &UseScope::LongTerm)
                    .is_ok_and(|r| r.revision == original.revision)
                && memory
                    .entity(owner_revision.entity_id)
                    .is_ok_and(|e| e.revision == owner_revision)
        });
        let job_kind = if matches!(
            record.kind,
            SourceKind::Screen | SourceKind::Microphone | SourceKind::SystemAudio
        ) {
            "und.capture"
        } else {
            "und.import"
        };
        let mut key_input = vec![
            serde_json::json!(job_kind),
            serde_json::json!(request),
            serde_json::json!(stamp.epochs),
            serde_json::json!(owner.revision),
        ];
        if let WorkModel::Configured { settings, .. } = &model {
            key_input.push(serde_json::json!(settings.revision));
        }
        let key = hash(&key_input)?;
        self.works
            .execute(UseScope::LongTerm, base.clone(), |work| {
                let start = Instant::now();
                let wall = chrono::Utc::now().timestamp_millis();
                let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(move || {
                    wall.saturating_add(start.elapsed().as_millis().min(i64::MAX as u128) as i64)
                });
                let spec = JobSpec {
                    schema_version: 1,
                    kind: job_kind.into(),
                    source: source.clone(),
                    input_revision: expected.clone(),
                    epochs: stamp.epochs.clone(),
                    model_identity: model.identity().into(),
                    scope_fingerprint: key,
                    input_hash: record.content_sha256.clone(),
                    max_retries: 0,
                    retry_mode: RetryMode::Never,
                };
                let id = self
                    .jobs
                    .enqueue(spec.clone(), priority, clock())
                    .map_err(|_| failed())?;
                let info = self.jobs.inspect(id).map_err(|_| failed())?;
                if info.state == JobState::Succeeded {
                    let receipt: WorkProcessingReceipt =
                        serde_json::from_value(info.result.ok_or_else(failed)?)
                            .map_err(|_| failed())?;
                    return self.result(receipt);
                }
                let exact = serde_json::to_value(&spec).map_err(|_| failed())?;
                let lease = self
                    .jobs
                    .claim_job(id, clock(), |s| {
                        base() && serde_json::to_value(s).is_ok_and(|v| v == exact)
                    })
                    .map_err(|_| failed())?
                    .ok_or_else(|| {
                        if base() && self.jobs.inspect(id).is_ok_and(|job| job.state == JobState::Pending) {
                            let _ = self.jobs.cancel(id);
                            error("work_processing_capacity", "本机分析队列正忙。资料仍可查阅，请稍后重试。")
                        } else {
                            failed()
                        }
                    })?;
                if lease.job_id != id {
                    let _ = self.jobs.cancel(lease.job_id);
                    return Err(failed());
                }
                struct Release<'a> {
                    jobs: &'a JobRuntime,
                    lease: Lease,
                    done: bool,
                }
                impl Drop for Release<'_> {
                    fn drop(&mut self) {
                        if !self.done {
                            let _ = self.jobs.cancel(self.lease.job_id);
                            let _ = self.jobs.acknowledge_cancel(&self.lease);
                        }
                    }
                }
                let mut release = Release {
                    jobs: &self.jobs,
                    lease: lease.clone(),
                    done: false,
                };
                let jobs = self.jobs.clone();
                let active = lease.clone();
                let now = clock.clone();
                let parent = base.clone();
                let alive = work.clone();
                let live: WorkGate = Arc::new(move || {
                    alive.is_live()
                        && parent()
                        && jobs
                            .permits(&active, now(), |s| {
                                s.kind == active.spec.kind
                                    && s.source == active.spec.source
                                    && s.input_revision == active.spec.input_revision
                                    && s.epochs == active.spec.epochs
                                    && s.model_identity == active.spec.model_identity
                            })
                            .unwrap_or(false)
                });
                let mut processed = 0u32;
                let mut skipped = 0u32;
                let mut processing_warnings = vec![];
                for (index, unit) in units.iter().enumerate() {
                    if index >= 8 || unit.text.len() > 12000 {
                        skipped += 1;
                        continue;
                    }
                    if !live() {
                        return Err(failed());
                    }
                    let primary = EvidenceRef {
                        source: source.clone(),
                        source_revision: expected.clone(),
                        locator: EvidenceLocator::Text {
                            unit: unit.unit.clone(),
                            start_char: 0,
                            end_char: unit.text.chars().count().try_into().map_err(|_| failed())?,
                        },
                    };
                    let extraction = ExtractionRequest {
                        operation_id: id,
                        primary,
                        use_scope: UseScope::LongTerm,
                        context: ExtractionContext {
                            current_user: owner.entity.id,
                            speaker: None,
                            listener: None,
                            current_project: None,
                            catalog_ids: vec![owner.entity.id],
                            context_evidence: vec![],
                            existing_tasks: vec![],
                        },
                    };
                    let permit = ModelJobPermit {
                        job: id,
                        epochs: stamp.epochs.clone(),
                        use_scope: UseScope::LongTerm,
                        inputs: vec![BoundModelInput {
                            source: source.clone(),
                            revision: expected.clone(),
                        }],
                    };
                    let bound = self.bound_provider(
                        &model,
                        permit,
                        &work,
                        live.clone(),
                        &extraction.primary,
                        priority,
                    )?;
                    let digest = hash(&extraction)?;
                    let extraction_live = live.clone();
                    let extractor = AssignmentExtractor::new(
                        bound,
                        self.sources.clone(),
                        self.memory.clone(),
                        Arc::new(move |r| extraction_live() && hash(r).is_ok_and(|h| h == digest)),
                    )
                    .map_err(|_| failed())?;
                    let (mut result, warnings) = extractor
                        .extract_with_warnings(extraction)
                        .map_err(extraction_failed)?;
                    if warnings.iter().any(|w| w == "background_cpu_execution")
                        && processing_warnings.is_empty()
                    {
                        processing_warnings.push("background_cpu_execution".into());
                    }
                    if record.purpose == ImportPurpose::Background {
                        require_background_review(&mut result);
                    }
                    let batch = AssignmentBatch {
                        operation: RunId::new(),
                        current_user: owner.entity.id,
                        extraction: result,
                        change_binding: None,
                    };
                    self.admission
                        .adopt(&self.tasks, batch, live.clone())
                        .map_err(|_| error("work_candidate_unverified", "候选未能通过工作资料核验。请刷新资料后重试。"))?;
                    processed += 1;
                }
                if !live() {
                    return Err(failed());
                }
                let candidates = self
                    .tasks
                    .candidates_for_source(&UseScope::LongTerm, source)
                    .map_err(|_| failed())?
                    .into_iter()
                    .filter(|c| c.source.source == *source && c.source.source_revision == *expected)
                    .count();
                let receipt = WorkProcessingReceipt {
                    job: id,
                    source: source.clone(),
                    source_revision: expected.clone(),
                    processed_units: processed,
                    skipped_units: skipped,
                    candidates: candidates.try_into().map_err(|_| failed())?,
                    processing_warnings,
                    complete: skipped == 0 && view.gaps.is_empty(),
                    elapsed_ms: start.elapsed().as_millis().min(u64::MAX as u128) as u64,
                    model_identity: Some(model.identity().into()),
                };
                self.jobs
                    .complete(
                        &lease,
                        serde_json::to_value(&receipt).map_err(|_| failed())?,
                        clock(),
                        |_| base() && work.is_live(),
                    )
                    .map_err(|_| failed())?;
                release.done = true;
                self.result(receipt)
            })
            .map_err(|_| {
                error(
                    "work_processing_cancelled",
                    "本轮分析已停止，已接收资料仍可核对或删除。",
                )
            })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_structured_extractor_unwraps_json_prompt_and_extracts_markdown_checkboxes() {
        let doc = "# Q3 阿波罗三号启动会纪要\n项目: 阿波罗三号智能巡检系统\n参会人: 林晓东、周明远\n\n## 待办事项\n- [ ] 林晓东在本周五前完成巡检无人机固件测试\n- [ ] 周明远于2026年12月20日前确认星海光电传感器报价\n- [ ] 安排下周一的现场试点评审\n";
        let prompt = format!(
            "Extract work tasks.\n{}",
            serde_json::json!({
                "context": {"owner_names": ["林晓东"]},
                "source_text": doc
            })
        );
        let provider = LocalStructuredAssignmentProvider;
        let req = InferenceRequest {
            schema_version: 1,
            request_id: JobId::new(),
            capability: Capability::StructuredGeneration,
            model_identity: provider.model_identity().into(),
            input_revision: RevisionRef {
                entity_id: memoweave_domain::EntityId::new(),
                revision_id: memoweave_domain::RevisionId::new(),
                number: 1,
            },
            source: SourceRef {
                device_id: memoweave_domain::DeviceId::new(),
                stream_id: memoweave_domain::StreamId::new(),
                sequence: 1,
            },
            epochs: memoweave_domain::Epochs {
                policy: 1,
                deletion: 1,
            },
            use_scope: UseScope::LongTerm,
            input: InferenceInput::StructuredText {
                text: prompt,
                output_schema: serde_json::json!({}),
            },
        };
        let result = provider.infer(&req).expect("local structured inference");
        let InferenceOutput::StructuredGeneration { data } = result.output else {
            panic!("expected structured generation output");
        };
        assert_eq!(data["intent"].as_str(), Some("assignment"));
        let tasks = data["tasks"].as_array().expect("tasks array");
        assert_eq!(tasks.len(), 3, "should extract all 3 markdown checkboxes: {tasks:?}");
        assert!(tasks[0]["goal_quote"].as_str().unwrap().contains("固件测试"));
        assert_eq!(tasks[0]["due_quote"].as_str(), Some("本周五前"));
        assert!(tasks[1]["goal_quote"].as_str().unwrap().contains("星海光电"));
        assert!(tasks[1]["due_quote"].as_str().unwrap().contains("12月20日"));
        assert!(tasks[2]["goal_quote"].as_str().unwrap().contains("现场试点评审"));
    }
}
