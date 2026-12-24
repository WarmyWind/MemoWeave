//! Owned Pi process. Model messages can request tools but never approve them.
use crate::{PreparedTool, ToolBroker, ToolError};
use memoweave_domain::RunId;
use memoweave_model_gateway::llm_settings::LlmChoice;
use memoweave_model_gateway::{
    llm_settings::LlmSettingsStore,
    pi_probe::{PI_VERSION, PiProbeClient, normalize_node_path},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc,
        mpsc::{Receiver, RecvTimeoutError, sync_channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;
const MAX_FRAME: usize = 262144;
#[cfg(all(test, windows))]
#[path = "pi_permission_tests.rs"]
mod permission_tests;
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PiError {
    #[error("pi_runtime_unavailable")]
    Unavailable,
    #[error("pi_protocol_rejected")]
    Protocol,
    #[error("pi_protocol_binding_rejected")]
    EnvelopeRejected,
    #[error("pi_native_command_rejected")]
    HostRejected,
    #[error("pi_run_cancelled")]
    Cancelled,
    #[error("pi_run_timeout")]
    Timeout,
    #[error("pi_run_budget_exhausted")]
    BudgetExhausted,
    #[error("pi_model_failed")]
    ModelFailed(PiFailureDetail),
}
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PiRunBudget {
    Standard,
    Question,
    Work,
}
impl PiRunBudget {
    pub fn duration(self) -> Duration {
        Duration::from_secs(match self {
            Self::Standard => 120,
            Self::Question => 180,
            Self::Work => 600,
        })
    }
    fn model_requests(self) -> usize {
        match self {
            Self::Standard => 8,
            Self::Question => 12,
            Self::Work => 16,
        }
    }
    fn tools(self) -> usize {
        if matches!(self, Self::Work) { 64 } else { 32 }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiOutcome {
    Completed,
    Failed,
    Cancelled,
}
pub enum PiUpdate {
    ModelPermitted,
    Progress,
    Text(String),
    ToolStarted {
        id: RunId,
        tool: String,
        query: Option<String>,
    },
    AwaitingApproval(PreparedTool),
    ToolResult {
        id: RunId,
        tool: String,
        result: Value,
    },
    ToolFailed {
        id: RunId,
        reason: ToolError,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PiFailureCode {
    ModelAdmissionTimeout, ModelAdmissionDenied, ToolTimeout, MissingToolOutput,
    DuplicateItem, InvalidToolArguments, ContextLimit, IncompleteStream, Network,
    HttpError, Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PiFailureDetail {
    pub code: PiFailureCode,
    pub http_status: Option<u16>,
}
fn failure_detail(event: &Value) -> Result<Option<PiFailureDetail>, PiError> {
    let Some(value) = event.get("failure_detail") else { return Ok(None) };
    let detail: PiFailureDetail = serde_json::from_value(value.clone()).map_err(|_|PiError::Protocol)?;
    if event["state"] != "failed" || detail.http_status.is_some_and(|s| !(100..=599).contains(&s)) {
        return Err(PiError::Protocol);
    }
    Ok(Some(detail))
}
#[derive(Debug)]
pub struct PiRunResult {
    pub outcome: PiOutcome,
    pub tool_calls: u32,
    pub failure_detail: Option<PiFailureDetail>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}
impl PiRunResult {
    /// A preflight without its required tool output must preserve an actual
    /// failed/cancelled model outcome rather than relabel it as malformed JSON.
    pub fn required_output_error(&self) -> PiError {
        match self.outcome {
            PiOutcome::Failed => PiError::ModelFailed(self.failure_detail.unwrap_or(PiFailureDetail {
                code: PiFailureCode::Unknown,
                http_status: None,
            })),
            PiOutcome::Cancelled => PiError::Cancelled,
            PiOutcome::Completed => PiError::Protocol,
        }
    }
}
#[derive(Debug, Clone)]
pub struct ModelAdmission {
    pub call_id: RunId,
    pub context_sha256: String,
    /// Actual serialized HTTP body bytes, not a tokenizer or price estimate.
    pub input_bytes: u64,
}
fn model_admission_with_limit(
    event: &Value,
    binding: &LlmChoice,
    seen: &mut BTreeSet<RunId>,
    maximum: usize,
) -> Result<ModelAdmission, PiError> {
    let call_id: RunId =
        serde_json::from_value(event["call_id"].clone()).map_err(|_| PiError::Protocol)?;
    let context = event["context_sha256"].as_str().ok_or(PiError::Protocol)?;
    let input_bytes = event["input_bytes"].as_u64().ok_or(PiError::Protocol)?;
    if event["model"] != json!(binding.model)
        || event["provider"] != json!(binding.provider)
        || event["route"] != json!(binding.route)
        || context.len() != 64
        || !context
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || input_bytes == 0
        || input_bytes > 1 << 20
        || !seen.insert(call_id)
        || seen.len() > maximum
    {
        return Err(PiError::Protocol);
    }
    Ok(ModelAdmission {
        call_id,
        context_sha256: context.into(),
        input_bytes,
    })
}
#[cfg(test)]
fn model_admission(
    event: &Value,
    binding: &LlmChoice,
    seen: &mut BTreeSet<RunId>,
) -> Result<ModelAdmission, PiError> {
    model_admission_with_limit(event, binding, seen, 8)
}
pub type OauthRefreshHandler = Arc<dyn Fn(&str, Zeroizing<String>) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnalyzeImageResult {
    pub text: String,
    pub model_id: String,
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnalyzeImageError {
    #[error("image_input_unsupported")]
    Unsupported,
    #[error("image_too_large")]
    TooLarge,
    #[error("image_read_failed")]
    ReadFailed,
    #[error("image_timeout")]
    Timeout,
    #[error("empty_response")]
    EmptyResponse,
    #[error("session_busy")]
    Busy,
    #[error("session_unavailable")]
    Unavailable,
    #[error("model_request_failed")]
    ModelFailed(Option<PiFailureDetail>),
    #[error("{0}")]
    Pi(#[from] PiError),
}

pub struct PiProcess {
    child: Option<Child>,
    input: Option<ChildStdin>,
    events: Option<Receiver<Result<Value, PiError>>>,
    reader: Option<JoinHandle<()>>,
    session: RunId,
    sequence: u64,
    model_binding: Option<LlmChoice>,
    on_oauth_refreshed: Option<OauthRefreshHandler>,
}
impl Drop for PiProcess {
    fn drop(&mut self) {
        self.input.take();
        self.events.take();
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
impl PiProcess {
    pub fn open(
        runtime: &PiProbeClient,
        settings: &LlmSettingsStore,
        revision: u64,
        session: RunId,
        tools: &Value,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Self, PiError> {
        Self::open_with_polling(runtime,settings,revision,session,tools,cancel,cancel)
    }
    pub fn open_with_polling(
        runtime:&PiProbeClient,
        settings:&LlmSettingsStore,
        revision:u64,
        session:RunId,
        tools:&Value,
        cancel:&dyn Fn()->bool,
        poll_cancel:&dyn Fn()->bool,
    )->Result<Self,PiError>{
        if cancel() {
            return Err(PiError::Cancelled);
        }
        let mut command = runtime.agent_command().map_err(|_| PiError::Unavailable)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| PiError::Unavailable)?;
        let input = child.stdin.take().ok_or(PiError::Unavailable)?;
        let output = child.stdout.take().ok_or(PiError::Unavailable)?;
        let (tx, rx) = sync_channel(64);
        let reader = std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            loop {
                let mut line = Zeroizing::new(Vec::new());
                let n = (&mut reader)
                    .take((MAX_FRAME + 1) as u64)
                    .read_until(b'\n', &mut line);
                let message = match n {
                    Ok(0) => break,
                    Ok(_) if line.len() <= MAX_FRAME && line.last() == Some(&b'\n') => {
                        serde_json::from_slice::<Value>(&line).map_err(|_| PiError::Protocol)
                    }
                    _ => Err(PiError::Protocol),
                };
                let failed = message.is_err();
                if tx.send(message).is_err() || failed {
                    break;
                }
            }
        });
        let mut own = Self {
            child: Some(child),
            input: Some(input),
            events: Some(rx),
            reader: Some(reader),
            session,
            sequence: 0,
            model_binding: None,
            on_oauth_refreshed: None,
        };
        let start = Instant::now();
        let ready = own.receive_gated(start, Duration::from_secs(12), cancel, poll_cancel)?;
        if ready["type"] != "ready" || !ready["session"].is_null() || ready["pi_version"] != PI_VERSION
        {
            return Err(PiError::Protocol);
        }
        let request = RunId::new();
        let req_str = request.to_string();
        let sess_str = session.to_string();
        settings
            .write_pi_initialize_payload(revision, &req_str, &sess_str, tools, |_, frame| {
                own.send_raw(frame)
            })
            .map_err(|_| PiError::Unavailable)??;
        let initialized = own.receive_gated(start, Duration::from_secs(12), cancel, poll_cancel)?;
        if initialized["type"] != "initialized"
            || initialized["request_id"] != json!(request)
            || initialized["session"] != json!(session)
            || initialized["pi_version"] != PI_VERSION
        {
            return Err(PiError::Protocol);
        }
        let configured = settings
            .snapshot()
            .map_err(|_| PiError::Unavailable)?
            .choice
            .ok_or(PiError::Unavailable)?;
        if initialized["model"] != json!(configured.model)
            || initialized["provider"] != json!(configured.provider)
            || initialized["route"] != json!(configured.route)
        {
            return Err(PiError::Protocol);
        }
        own.model_binding = Some(configured);
        Ok(own)
    }
    pub fn set_oauth_refresh_handler(&mut self, handler: OauthRefreshHandler) {
        self.on_oauth_refreshed = Some(handler);
    }
    fn send_raw(&mut self, frame: &[u8]) -> Result<(), PiError> {
        if frame.len() > MAX_FRAME - 1 {
            return Err(PiError::Protocol);
        }
        let mut raw = Zeroizing::new(Vec::with_capacity(frame.len() + 1));
        raw.extend_from_slice(frame);
        raw.push(b'\n');
        let input = self.input.as_mut().ok_or(PiError::Unavailable)?;
        input.write_all(&raw).map_err(|_| PiError::Unavailable)?;
        input.flush().map_err(|_| PiError::Unavailable)
    }
    fn send(&mut self, message: &impl Serialize) -> Result<(), PiError> {
        let raw = Zeroizing::new(serde_json::to_vec(message).map_err(|_| PiError::Protocol)?);
        self.send_raw(&raw)
    }
    fn receive(
        &mut self,
        start: Instant,
        limit: Duration,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value, PiError> {
        loop {
            if cancel() {
                return Err(PiError::Cancelled);
            }
            if start.elapsed() > limit {
                return Err(PiError::Timeout);
            }
            match self
                .events
                .as_ref()
                .ok_or(PiError::Unavailable)?
                .recv_timeout(Duration::from_millis(25))
            {
                Ok(Ok(value)) => {
                    validate_event(&value, self.sequence)?;
                    self.sequence = value["sequence"].as_u64().ok_or(PiError::Protocol)?;
                    if value["type"] == "oauth_credentials_refreshed" {
                        if self.model_binding.is_none() || value["session"] != json!(self.session) {
                            return Err(PiError::EnvelopeRejected);
                        }
                        let provider = value["provider"].as_str().ok_or(PiError::Protocol)?;
                        let creds = value.get("credentials").filter(|v| v.is_object()).ok_or(PiError::Protocol)?;
                        if let Some(handler) = &self.on_oauth_refreshed
                            && let Ok(serialized) = serde_json::to_string(creds)
                        {
                            handler(provider, Zeroizing::new(serialized));
                        }
                        continue;
                    }
                    return Ok(value);
                }
                Ok(Err(e)) => return Err(e),
                Err(RecvTimeoutError::Disconnected) => return Err(PiError::Unavailable),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
    /// Approval callback belongs to native Core/UI; it is never serialized to Pi.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        run: RunId,
        text: &str,
        broker: &Arc<ToolBroker>,
        now: &dyn Fn() -> u64,
        cancel: &dyn Fn() -> bool,
        admit_model: &dyn Fn(&ModelAdmission) -> bool,
        approve: &dyn Fn(&PreparedTool) -> bool,
        update: &mut dyn FnMut(PiUpdate),
    ) -> Result<PiRunResult, PiError> {
        self.run_with_budget(
            run,
            text,
            broker,
            now,
            cancel,
            admit_model,
            approve,
            update,
            PiRunBudget::Standard,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn run_with_budget(
        &mut self,
        run: RunId,
        text: &str,
        broker: &Arc<ToolBroker>,
        now: &dyn Fn() -> u64,
        cancel: &dyn Fn() -> bool,
        admit_model: &dyn Fn(&ModelAdmission) -> bool,
        approve: &dyn Fn(&PreparedTool) -> bool,
        update: &mut dyn FnMut(PiUpdate),
        budget: PiRunBudget,
    ) -> Result<PiRunResult, PiError> {
        self.run_with_polling(run,text,broker,now,cancel,cancel,admit_model,approve,update,budget)
    }
    /// Empty pipe polls may use a cheap native cancellation signal. Every
    /// received frame still passes the full authority gate before dispatch;
    /// model requests and tools additionally keep their existing live checks.
    #[allow(clippy::too_many_arguments)]
    pub fn run_with_polling(
        &mut self,
        run:RunId,
        text:&str,
        broker:&Arc<ToolBroker>,
        now:&dyn Fn()->u64,
        cancel:&dyn Fn()->bool,
        poll_cancel:&dyn Fn()->bool,
        admit_model:&dyn Fn(&ModelAdmission)->bool,
        approve:&dyn Fn(&PreparedTool)->bool,
        update:&mut dyn FnMut(PiUpdate),
        budget:PiRunBudget,
    )->Result<PiRunResult,PiError>{
        if text.trim().is_empty() || text.len() > 32768 {
            return Err(PiError::Protocol);
        }
        self.send(&json!({"schema_version":1,"type":"prompt","request_id":run,"session":self.session,"text":text,"budget":budget}))?;
        let at = Instant::now();
        let stopped = || cancel() || at.elapsed() >= budget.duration();
        let mut calls = BTreeSet::new();
        let mut model_calls = BTreeSet::new();
        let mut bytes = 0usize;
        loop {
            let event = self.receive_gated(at, budget.duration() + Duration::from_secs(5), cancel, poll_cancel)?;
            if at.elapsed() >= budget.duration() {
                return Err(PiError::Timeout);
            }
            if event["session"] != json!(self.session) || event["run"] != json!(run) {
                return Err(PiError::EnvelopeRejected);
            }
            match event["type"].as_str().ok_or(PiError::Protocol)? {
                "started" => {
                    if event["request_id"] != json!(run) {
                        return Err(PiError::Protocol);
                    }
                }
                "progress" => update(PiUpdate::Progress),
                "model_request" => {
                    let binding = self.model_binding.as_ref().ok_or(PiError::Protocol)?;
                    let admission = model_admission_with_limit(
                        &event,
                        binding,
                        &mut model_calls,
                        budget.model_requests(),
                    )?;
                    let allowed = !stopped() && admit_model(&admission) && !stopped();
                    self.send(&json!({"schema_version":1,"type":"model_permit","request_id":run,"session":self.session,"call_id":admission.call_id,"context_sha256":admission.context_sha256,"allowed":allowed}))?;
                    if !allowed {
                        return Err(if at.elapsed() >= budget.duration() {
                            PiError::Timeout
                        } else {
                            PiError::Cancelled
                        });
                    }
                    update(PiUpdate::ModelPermitted);
                }
                "text_delta" => {
                    let text = event["text"].as_str().ok_or(PiError::Protocol)?;
                    bytes = bytes.saturating_add(text.len());
                    if bytes > 65536 {
                        return Err(PiError::Protocol);
                    }
                    update(PiUpdate::Text(text.into()));
                }
                "tool_request" => {
                    let call = event["call_id"].as_str().ok_or(PiError::Protocol)?;
                    let name = event["tool"].as_str().ok_or(PiError::Protocol)?;
                    if call.is_empty()
                        || call.len() > 128
                        || call.chars().any(char::is_control)
                        || !calls.insert(call.to_string())
                        || calls.len() > budget.tools()
                    {
                        return Err(PiError::Protocol);
                    }
                    let arguments = event.get("arguments").ok_or(PiError::Protocol)?.clone();
                    let query = arguments
                        .get("query")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.chars().take(64).collect::<String>());
                    let invocation = RunId::new();
                    update(PiUpdate::ToolStarted {
                        id: invocation,
                        tool: name.into(),
                        query,
                    });
                    let result = (|| {
                        let prepared =
                            broker.prepare(self.session, invocation, name, arguments, now())?;
                        if prepared.needs_approval {
                            update(PiUpdate::AwaitingApproval(prepared.clone()));
                            if !approve(&prepared) {
                                let _ =
                                    broker.execute(self.session, prepared.ticket, now(), &|| true);
                                return Err(ToolError::NotApproved);
                            }
                            broker.confirm(self.session, prepared.ticket, now())?;
                        }
                        broker.execute(self.session, prepared.ticket, now(), &stopped)
                    })();
                    if at.elapsed() >= budget.duration() {
                        return Err(PiError::Timeout);
                    }
                    if cancel() {
                        return Err(PiError::Cancelled);
                    }
                    let (value, is_error) = match result {
                        Ok(value) => {
                            update(PiUpdate::ToolResult {
                                id: invocation,
                                tool: name.into(),
                                result: value.clone(),
                            });
                            (value, false)
                        }
                        Err(e) => {
                            let value = json!({"error":e.to_string()});
                            update(PiUpdate::ToolFailed {
                                id: invocation,
                                reason: e,
                            });
                            (value, true)
                        }
                    };
                    self.send(&json!({"schema_version":1,"type":"tool_result","request_id":run,"session":self.session,"call_id":call,"text":value.to_string(),"is_error":is_error}))?;
                }
                "finished" => {
                    if event["error_code"] == "run_deadline_exceeded" {
                        return Err(PiError::Timeout);
                    }
                    if event["error_code"] == "run_budget_exhausted" {
                        return Err(PiError::BudgetExhausted);
                    }
                    let outcome = match event["state"].as_str() {
                        Some("completed") => PiOutcome::Completed,
                        Some("cancelled") => PiOutcome::Cancelled,
                        Some("failed") => PiOutcome::Failed,
                        _ => return Err(PiError::Protocol),
                    };
                    let usage = event.get("usage");
                    let input_tokens = usage
                        .and_then(|u| {
                            u.get("input_tokens")
                                .or_else(|| u.get("inputTokens"))
                                .or_else(|| u.get("input"))
                                .and_then(Value::as_u64)
                        })
                        .unwrap_or(0);
                    let output_tokens = usage
                        .and_then(|u| {
                            u.get("output_tokens")
                                .or_else(|| u.get("outputTokens"))
                                .or_else(|| u.get("output"))
                                .and_then(Value::as_u64)
                        })
                        .unwrap_or(0);
                    return Ok(PiRunResult {
                        outcome,
                        tool_calls: calls.len() as u32,
                        failure_detail: failure_detail(&event)?,
                        input_tokens,
                        output_tokens,
                    });
                }
                "error" => return Err(PiError::HostRejected),
                _ => return Err(PiError::Protocol),
            }
        }
    }
    fn receive_gated(&mut self,start:Instant,limit:Duration,cancel:&dyn Fn()->bool,poll_cancel:&dyn Fn()->bool)->Result<Value,PiError>{
        let event=self.receive(start,limit,poll_cancel)?;
        if cancel(){return Err(PiError::Cancelled)}
        Ok(event)
    }
    /// Analyze a local image file via `imagePath` (respects `MAX_FRAME = 262144`).
    pub fn analyze_image(
        &mut self,
        image_path: &Path,
        prompt: &str,
        max_tokens: Option<u32>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<AnalyzeImageResult, AnalyzeImageError> {
        if self.model_binding.is_none() {
            return Err(AnalyzeImageError::Unavailable);
        }
        if prompt.trim().is_empty() || prompt.len() > 32768 {
            return Err(PiError::Protocol.into());
        }
        if let Some(mt) = max_tokens
            && !(1..=16384).contains(&mt)
        {
            return Err(PiError::Protocol.into());
        }
        let normalized = normalize_node_path(image_path).map_err(|_| AnalyzeImageError::ReadFailed)?;
        let path_str = normalized.to_str().ok_or(AnalyzeImageError::ReadFailed)?;
        let req = RunId::new();
        let req_id = req.to_string();
        let mut frame = json!({
            "schema_version": 1,
            "type": "analyze_image",
            "id": req_id,
            "request_id": req,
            "session": self.session,
            "imagePath": path_str,
            "prompt": prompt,
        });
        if let Some(mt) = max_tokens {
            frame["maxTokens"] = json!(mt);
        }
        self.send(&frame)?;
        let start = Instant::now();
        let event = self.receive_gated(start, Duration::from_secs(65), cancel, cancel)?;
        if event["session"] != json!(self.session) || event["id"].as_str() != Some(req_id.as_str()) {
            return Err(PiError::EnvelopeRejected.into());
        }
        match event["type"].as_str() {
            Some("analyze_image_result") => Ok(AnalyzeImageResult {
                text: event["text"].as_str().ok_or(PiError::Protocol)?.to_owned(),
                model_id: event["modelId"].as_str().ok_or(PiError::Protocol)?.to_owned(),
                provider: event["provider"].as_str().ok_or(PiError::Protocol)?.to_owned(),
            }),
            Some("error") => {
                let code = event["error_code"].as_str().unwrap_or("");
                let detail = event
                    .get("failure_detail")
                    .and_then(|v| serde_json::from_value::<PiFailureDetail>(v.clone()).ok());
                Err(match code {
                    "image_input_unsupported" => AnalyzeImageError::Unsupported,
                    "image_too_large" => AnalyzeImageError::TooLarge,
                    "image_read_failed" => AnalyzeImageError::ReadFailed,
                    "image_timeout" => AnalyzeImageError::Timeout,
                    "empty_response" => AnalyzeImageError::EmptyResponse,
                    "session_busy" => AnalyzeImageError::Busy,
                    "session_unavailable" => AnalyzeImageError::Unavailable,
                    _ => AnalyzeImageError::ModelFailed(detail),
                })
            }
            _ => Err(PiError::Protocol.into()),
        }
    }
}
fn validate_event(value: &Value, previous: u64) -> Result<(), PiError> {
    let object = value.as_object().ok_or(PiError::Protocol)?;
    if value["schema_version"] != 1
        || !value["sequence"]
            .as_u64()
            .is_some_and(|n| n == previous.saturating_add(1))
    {
        return Err(PiError::Protocol);
    }
    let fields: &[&str] = match value["type"].as_str() {
        Some("ready") => &["host_id", "pi_version", "route"],
        Some("initialized") => &[
            "request_id",
            "pi_version",
            "tools",
            "route",
            "provider",
            "model",
        ],
        Some("started" | "cancelled" | "stopped") => &["request_id"],
        Some("progress") => &["stage"],
        Some("text_delta") => &["text"],
        Some("tool_request") => &["call_id", "tool", "arguments"],
        Some("model_request") => &[
            "call_id",
            "context_sha256",
            "input_bytes",
            "model",
            "provider",
            "route",
        ],
        Some("finished") => &["state", "turns", "tool_calls", "usage", "error_code", "failure_detail"],
        Some("oauth_credentials_refreshed") => &["provider", "credentials"],
        Some("analyze_image_result") => &["id", "request_id", "text", "modelId", "provider"],
        Some("error") => &["request_id", "error_code", "id", "failure_detail"],
        _ => return Err(PiError::Protocol),
    };
    if object.keys().any(|k| {
        !fields.contains(&k.as_str())
            && !matches!(
                k.as_str(),
                "schema_version" | "type" | "session" | "run" | "sequence"
            )
    }) {
        return Err(PiError::Protocol);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn missing_preflight_output_preserves_failure_and_cancellation_instead_of_protocol_error() {
        let detail = PiFailureDetail { code: PiFailureCode::Network, http_status: None };
        let mut result = PiRunResult { outcome: PiOutcome::Failed, tool_calls: 0, failure_detail: Some(detail), input_tokens: 0, output_tokens: 0 };
        assert_eq!(result.required_output_error(), PiError::ModelFailed(detail));
        result.failure_detail = None;
        assert_eq!(result.required_output_error(), PiError::ModelFailed(PiFailureDetail { code: PiFailureCode::Unknown, http_status: None }));
        result.outcome = PiOutcome::Cancelled;
        assert_eq!(result.required_output_error(), PiError::Cancelled);
        result.outcome = PiOutcome::Completed;
        assert_eq!(result.required_output_error(), PiError::Protocol);
    }
    use super::*;
    fn binding() -> LlmChoice {
        LlmChoice {
            provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible,
            route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps,
            endpoint: "https://api.example.invalid/v1".into(),
            model: "fixture-model".into(),
            ..Default::default()
        }
    }
    fn request() -> Value {
        json!({"schema_version":1,"type":"model_request","session":RunId::new(),"run":RunId::new(),"sequence":1,"call_id":RunId::new(),"context_sha256":"a".repeat(64),"input_bytes":345,"provider":"openai_compatible","route":"external_https","model":"fixture-model"})
    }
    #[test]
    fn failure_metadata_is_closed_and_cannot_carry_provider_text_or_invalid_status() {
        let good=json!({"state":"failed","failure_detail":{"code":"model_admission_timeout","http_status":null}});
        assert!(failure_detail(&good).unwrap().is_some());
        assert!(failure_detail(&json!({"state":"failed"})).unwrap().is_none());
        for bad in [
            json!({"state":"completed","failure_detail":{"code":"http_error","http_status":401}}),
            json!({"state":"failed","failure_detail":{"code":"http_error","http_status":999}}),
            json!({"state":"failed","failure_detail":{"code":"arbitrary-provider-text","http_status":400}}),
            json!({"state":"failed","failure_detail":{"code":"http_error","http_status":400,"message":"private provider body"}}),
        ] { assert!(failure_detail(&bad).is_err()); }
    }
    #[test]
    fn idle_polling_checks_cancellation_without_revalidating_content_until_a_frame_arrives() {
        use std::sync::atomic::{AtomicUsize,Ordering};
        let (tx,rx)=sync_channel(1);
        let mut process=PiProcess{child:None,input:None,events:Some(rx),reader:None,session:RunId::new(),sequence:0,model_binding:None,on_oauth_refreshed:None};
        let polls=AtomicUsize::new(0);let gates=AtomicUsize::new(0);
        let result=process.receive_gated(Instant::now(),Duration::from_secs(5),&||{gates.fetch_add(1,Ordering::Relaxed);false},&||{if polls.fetch_add(1,Ordering::Relaxed)==1{tx.send(Ok(json!({"schema_version":1,"type":"text_delta","session":RunId::new(),"run":RunId::new(),"sequence":1,"text":"explicit native-boundary fixture"}))).unwrap();}false}).unwrap();
        assert_eq!(result["type"],"text_delta");assert!(polls.load(Ordering::Relaxed)>=2);assert_eq!(gates.load(Ordering::Relaxed),1);
    }
    #[test]
    fn every_received_sensitive_frame_still_requires_fresh_authority_and_idle_cancel_releases_none() {
        let kinds=[json!({"type":"text_delta","text":"explicit undisclosed fixture"}),json!({"type":"tool_request","tool":"memory_search","call_id":"controlled-call","arguments":{"query":"fixture"}}),json!({"type":"model_request","call_id":RunId::new(),"context_sha256":"a".repeat(64),"input_bytes":50,"provider":"openai_compatible","route":"external_https","model":"fixture-model"})];
        for mut frame in kinds {
            frame["schema_version"]=json!(1);frame["sequence"]=json!(1);frame["session"]=json!(RunId::new());frame["run"]=json!(RunId::new());
            let (tx,rx)=sync_channel(1);tx.send(Ok(frame)).unwrap();
            let mut process=PiProcess{child:None,input:None,events:Some(rx),reader:None,session:RunId::new(),sequence:0,model_binding:None,on_oauth_refreshed:None};
            assert!(matches!(process.receive_gated(Instant::now(),Duration::from_secs(1),&||true,&||false),Err(PiError::Cancelled)));
        }
        let (_tx,rx)=sync_channel(1);
        let mut process=PiProcess{child:None,input:None,events:Some(rx),reader:None,session:RunId::new(),sequence:0,model_binding:None,on_oauth_refreshed:None};
        assert!(matches!(process.receive_gated(Instant::now(),Duration::from_secs(1),&||panic!("an empty canceled pipe discloses no frame"),&||true),Err(PiError::Cancelled)));
    }
    #[test]
    fn model_identity_body_witness_limits_and_one_use_call_ids_are_bound() {
        let mut seen = BTreeSet::new();
        let original = request();
        assert!(validate_event(&original, 0).is_ok());
        let admission = model_admission(&original, &binding(), &mut seen).unwrap();
        assert_eq!(admission.input_bytes, 345);
        assert_eq!(admission.context_sha256, "a".repeat(64));
        assert!(model_admission(&original, &binding(), &mut seen).is_err());
        for (field, bad) in [
            ("model", json!("unselected-model")),
            ("provider", json!("anthropic_messages")),
            ("route", json!("loopback")),
            ("input_bytes", json!(0)),
            ("input_bytes", json!(1048577)),
            ("context_sha256", json!("A".repeat(64))),
            ("call_id", json!("not-a-call-id")),
        ] {
            let mut event = request();
            event[field] = bad;
            assert!(
                model_admission(&event, &binding(), &mut BTreeSet::new()).is_err(),
                "{field}"
            );
        }
        let mut forged = request();
        forged["allowed"] = json!(true);
        assert!(validate_event(&forged, 0).is_err());
    }
    #[test]
    fn at_most_eight_distinct_model_requests_are_admitted_per_run() {
        let mut seen = BTreeSet::new();
        for _ in 0..8 {
            assert!(model_admission(&request(), &binding(), &mut seen).is_ok());
        }
        assert!(model_admission(&request(), &binding(), &mut seen).is_err());
    }
    #[test]
    fn native_question_and_work_presets_remain_bounded_without_widening_model_identity() {
        for (budget, requests, tools, seconds) in [
            (PiRunBudget::Standard, 8, 32, 120),
            (PiRunBudget::Question, 12, 32, 180),
            (PiRunBudget::Work, 16, 64, 600),
        ] {
            assert_eq!(budget.model_requests(), requests);
            assert_eq!(budget.tools(), tools);
            assert_eq!(budget.duration(), Duration::from_secs(seconds));
            let mut seen = BTreeSet::new();
            for _ in 0..requests {
                assert!(
                    model_admission_with_limit(
                        &request(),
                        &binding(),
                        &mut seen,
                        budget.model_requests()
                    )
                    .is_ok()
                );
            }
            assert!(
                model_admission_with_limit(
                    &request(),
                    &binding(),
                    &mut seen,
                    budget.model_requests()
                )
                .is_err()
            );
            let mut changed = request();
            changed["model"] = json!("unapproved-model");
            assert!(
                model_admission_with_limit(
                    &changed,
                    &binding(),
                    &mut BTreeSet::new(),
                    budget.model_requests()
                )
                .is_err()
            );
        }
    }
    #[test]
    fn forged_results_unknown_fields_and_replayed_sequences_are_not_worker_events() {
        let good = json!({"schema_version":1,"type":"tool_request","session":RunId::new(),"run":RunId::new(),"sequence":1,"tool":"memory_search","call_id":"actual-model-call","arguments":{"query":"explicit fixture"}});
        assert!(validate_event(&good, 0).is_ok());
        assert!(validate_event(&good, 1).is_err());
        let mut forged = good.clone();
        forged["approved"] = json!(true);
        assert!(validate_event(&forged, 0).is_err());
        forged = good;
        forged["type"] = json!("tool_result");
        assert!(validate_event(&forged, 0).is_err());
    }
    #[test]
    fn oauth_refresh_and_analyze_image_events_are_accepted_and_forwarded() {
        let sess = RunId::new();
        let refresh = json!({"schema_version":1,"type":"oauth_credentials_refreshed","session":sess,"run":null,"sequence":1,"provider":"google-ai-ultra","credentials":{"type":"oauth","access":"a","refresh":"r","expires":123,"dpopNonce":"n2"}});
        let img = json!({"schema_version":1,"type":"analyze_image_result","session":sess,"run":null,"sequence":2,"id":"img-1","request_id":RunId::new(),"text":"ok","modelId":"gemini-4-neon","provider":"google-ai-ultra"});
        let err = json!({"schema_version":1,"type":"error","session":sess,"run":null,"sequence":3,"id":"img-2","error_code":"model_request_failed","failure_detail":{"code":"http_error","http_status":429}});
        assert!(validate_event(&refresh, 0).is_ok());
        assert!(validate_event(&img, 1).is_ok());
        assert!(validate_event(&err, 2).is_ok());
        let (tx, rx) = sync_channel(4);
        tx.send(Ok(refresh)).unwrap();
        tx.send(Ok(img)).unwrap();
        let seen = Arc::new(std::sync::Mutex::new(None::<(String, String)>));
        let seen_clone = seen.clone();
        let mut process = PiProcess { child: None, input: None, events: Some(rx), reader: None, session: sess, sequence: 0, model_binding: Some(binding()), on_oauth_refreshed: None };
        process.set_oauth_refresh_handler(Arc::new(move |prov, raw| {
            *seen_clone.lock().unwrap() = Some((prov.to_owned(), raw.to_string()));
        }));
        let next = process.receive(Instant::now(), Duration::from_secs(1), &|| false).unwrap();
        assert_eq!(next["type"], "analyze_image_result");
        let (prov, raw) = seen.lock().unwrap().clone().unwrap();
        assert_eq!(prov, "google-ai-ultra");
        assert!(raw.contains("\"dpopNonce\":\"n2\""));
    }
}
