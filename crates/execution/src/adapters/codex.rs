//! Fixed child protocol. Only the Core's MDL egress transport may call invoke.
use crate::*;
use memoweave_domain::*;
use memoweave_reporting::ReportAst;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

pub const WARM_IDLE_TTL: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, PartialEq, Eq)]
struct WarmCacheKey {
    backend_id: String,
    executable_sha256: String,
    provider: String,
    model: String,
    reasoning: String,
    workspace_dir: String,
    allow_tools: bool,
    execution_mode: String,
    retrieval_bridge_enabled: bool,
}

struct WarmBridgeProcess {
    key: WarmCacheKey,
    child: Child,
    stdin: ChildStdin,
    receiver: mpsc::Receiver<Result<WireEvent, ()>>,
    last_used: Instant,
}

impl WarmBridgeProcess {
    fn shutdown(mut self) {
        let _ = self.stdin.write_all(b"{\"shutdown\":true}\n");
        let _ = self.stdin.flush();
        drop(self.stdin);
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct CodexBridgeConfig {
    pub python: PathBuf,
    pub bridge: PathBuf,
    pub backend: BackendDescriptor,
    pub configuration_sha256: String,
    pub timeout: Duration,
}
pub struct CodexBridge {
    config: CodexBridgeConfig,
    executable: Option<serde_json::Value>,
    reasoning: Option<String>,
    provider_override: Option<String>,
    model_override: Option<String>,
    warm_pool: Mutex<Option<WarmBridgeProcess>>,
    warm_idle_ttl: Duration,
}
impl Drop for CodexBridge {
    fn drop(&mut self) {
        self.evict_warm();
    }
}
#[derive(Debug, Clone, Default)]
pub struct DriverControl {
    pub turn_completed: bool,
    pub stop_acknowledged: bool,
    pub model_send_possible: bool,
    pub confirmed_not_sent: bool,
    pub warm_reused: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub code: Option<String>,
    pub detail: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}
#[derive(Clone)]
pub struct RetrievalBridgeSpec {
    pub url: String,
    pub token: Zeroizing<String>,
}
impl std::fmt::Debug for RetrievalBridgeSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetrievalBridgeSpec")
            .field("url", &self.url)
            .field("token", &"[REDACTED]")
            .finish()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexWorkMode {
    ReadOnly,
    RequestApproval,
    FullAccess,
}
impl CodexWorkMode {
    fn as_wire(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::RequestApproval => "request_approval",
            Self::FullAccess => "full_access",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WireToolStep {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub status: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireApprovalPrompt {
    pub request_id: String,
    pub method: String,
    pub summary: String,
    pub details: String,
}
pub enum DriverOutput {
    Draft(BackendDraft),
    Clarification(String),
    WorkAnswer {
        markdown: String,
        tool_steps: Vec<WireToolStep>,
    },
    Stopped,
    NotSent,
    Unknown,
}
pub struct DriverReply {
    pub output: DriverOutput,
    pub control: DriverControl,
    pub usage: Option<DriverUsage>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverPhase {
    Ready,
    SendBoundary,
    TurnStarted,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GeneratedEnvelope {
    status: String,
    draft: Option<ReportAst>,
    question: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireResult {
    status: String,
    output: Option<GeneratedEnvelope>,
    #[serde(default)]
    markdown: Option<String>,
    #[serde(default)]
    tool_steps: Vec<WireToolStep>,
    stop_acknowledged: bool,
    usage: Option<DriverUsage>,
    code: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    native_items: Option<u64>,
    #[serde(default)]
    warm_reused: bool,
}
#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum WireEvent {
    Ready { descriptor: BackendDescriptor },
    SendBoundary,
    Started,
    Thinking { delta: String },
    Delta { text: String },
    Activity { step: WireToolStep },
    ApprovalNeeded {
        request_id: String,
        method: String,
        summary: String,
        details: String,
    },
    Result { result: WireResult },
}
pub fn sanitize_error_detail(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(256));
    let mut prev_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() { ' ' } else { ch };
        if mapped.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut redacted_tokens = Vec::new();
    let mut skip_next = false;
    for tok in trimmed.split(' ') {
        if skip_next {
            redacted_tokens.push("[REDACTED]".to_owned());
            skip_next = false;
            continue;
        }
        let low = tok.to_ascii_lowercase();
        if matches!(low.as_str(), "bearer" | "basic" | "token") {
            redacted_tokens.push(tok.to_owned());
            skip_next = true;
            continue;
        }
        if let Some(pos) = low.find(['=', ':']) {
            let key = &low[..pos];
            if key.contains("token")
                || key.contains("secret")
                || key.contains("password")
                || key.contains("passwd")
                || key.contains("cookie")
                || key.contains("authorization")
                || key.contains("api_key")
                || key.contains("apikey")
                || key.contains("api-key")
            {
                let sep = &tok[pos..=pos];
                redacted_tokens.push(format!("{}{sep}[REDACTED]", &tok[..pos]));
                continue;
            }
        }
        if (tok.starts_with("sk-")
            || tok.starts_with("AIza")
            || tok.starts_with("ya29.")
            || tok.starts_with("eyJ"))
            && tok.len() >= 18
        {
            redacted_tokens.push("[REDACTED]".to_owned());
        } else {
            redacted_tokens.push(tok.to_owned());
        }
    }
    let joined = redacted_tokens.join(" ");
    if joined.chars().count() > 240 {
        let mut s: String = joined.chars().take(239).collect();
        s.push('…');
        Some(s)
    } else {
        Some(joined)
    }
}

fn unknown(code: &str, possible: bool) -> DriverReply {
    DriverReply {
        output: DriverOutput::Unknown,
        control: DriverControl {
            model_send_possible: possible,
            code: Some(code.into()),
            ..DriverControl::default()
        },
        usage: None,
    }
}
impl CodexBridge {
    pub fn model_provider(&self)->&str{&self.config.backend.model_provider}
    pub fn model_name(&self)->&str{&self.config.backend.model}
    pub fn backend_id(&self)->&str{&self.config.backend.backend_id}
    pub fn reasoning_level(&self)->Option<&str>{self.reasoning.as_deref()}
    pub fn with_warm_idle_ttl(mut self, ttl: Duration) -> Self {
        self.warm_idle_ttl = ttl.clamp(Duration::from_millis(50), Duration::from_secs(600));
        self
    }
    pub fn evict_warm(&self) {
        if let Ok(mut guard) = self.warm_pool.lock()
            && let Some(proc) = guard.take()
        {
            proc.shutdown();
        }
    }
    fn warm_cache_key(
        &self,
        workspace_dir: &str,
        allow_tools: bool,
        execution_mode: &str,
        retrieval_bridge_enabled: bool,
    ) -> WarmCacheKey {
        let exe_sha = self
            .executable
            .as_ref()
            .and_then(|v| v.get("executable_sha256"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        WarmCacheKey {
            backend_id: self.config.backend.backend_id.clone(),
            executable_sha256: exe_sha,
            provider: self
                .provider_override
                .clone()
                .unwrap_or_else(|| self.config.backend.model_provider.clone()),
            model: self
                .model_override
                .clone()
                .unwrap_or_else(|| self.config.backend.model.clone()),
            reasoning: self.reasoning.clone().unwrap_or_default(),
            workspace_dir: workspace_dir.to_owned(),
            allow_tools,
            execution_mode: execution_mode.to_owned(),
            retrieval_bridge_enabled,
        }
    }
    fn spawn_bridge_proc(
        &self,
        persistent: bool,
        channel_cap: usize,
        key: WarmCacheKey,
    ) -> Result<WarmBridgeProcess, ()> {
        let mut command = Command::new(&self.config.python);
        command
            .args(["-B", "-X", "utf8", "-u"])
            .arg(&self.config.bridge)
            .current_dir(self.config.bridge.parent().unwrap())
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if persistent {
            command
                .arg("--persistent")
                .arg("--idle-ttl")
                .arg(format!("{:.3}", self.warm_idle_ttl.as_secs_f64()));
        }
        self.attach_node_env(&mut command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command.spawn().map_err(|_| ())?;
        let stdin = child.stdin.take().ok_or(())?;
        let stdout = child.stdout.take().ok_or(())?;
        let (sender, receiver) = mpsc::sync_channel(channel_cap);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut bytes = Zeroizing::new(Vec::new());
                let read = (&mut reader)
                    .take((1 << 20) + 1)
                    .read_until(b'\n', &mut bytes);
                match read {
                    Ok(0) => break,
                    Ok(_) if bytes.len() <= 1 << 20 && bytes.last() == Some(&b'\n') => {
                        let event = serde_json::from_slice::<WireEvent>(&bytes).map_err(|_| ());
                        if sender.send(event).is_err() {
                            return;
                        }
                    }
                    _ => {
                        let _ = sender.send(Err(()));
                        return;
                    }
                }
            }
        });
        Ok(WarmBridgeProcess {
            key,
            child,
            stdin,
            receiver,
            last_used: Instant::now(),
        })
    }
    fn take_or_spawn_warm(&self, key: WarmCacheKey, channel_cap: usize) -> Result<WarmBridgeProcess, ()> {
        if let Ok(mut guard) = self.warm_pool.lock()
            && let Some(mut slot) = guard.take()
        {
            let alive = slot.child.try_wait().ok().flatten().is_none();
            if alive && slot.key == key && slot.last_used.elapsed() < self.warm_idle_ttl {
                return Ok(slot);
            }
            slot.shutdown();
        }
        self.spawn_bridge_proc(true, channel_cap, key)
    }
    fn return_warm(&self, mut proc: WarmBridgeProcess) {
        proc.last_used = Instant::now();
        if let Ok(mut guard) = self.warm_pool.lock() {
            if let Some(prev) = guard.replace(proc) {
                prev.shutdown();
            }
        } else {
            proc.shutdown();
        }
    }
    pub fn new(mut config: CodexBridgeConfig) -> Result<Self, ExecutionError> {
        config.backend.validate()?;
        if config.configuration_sha256.len() != 64
            || !config
                .configuration_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
        {
            return Err(ExecutionError::Invalid);
        }
        if config.timeout < Duration::from_secs(1) || config.timeout > Duration::from_secs(600) {
            return Err(ExecutionError::Invalid);
        }
        config.python = config
            .python
            .canonicalize()
            .map_err(|_| ExecutionError::Unavailable)?;
        config.bridge = config
            .bridge
            .canonicalize()
            .map_err(|_| ExecutionError::Unavailable)?;
        if !config.python.is_file() || !config.bridge.is_file() {
            return Err(ExecutionError::Unavailable);
        }
        Ok(Self {
            config,
            executable: None,
            reasoning: None,
            provider_override: None,
            model_override: None,
            warm_pool: Mutex::new(None),
            warm_idle_ttl: WARM_IDLE_TTL,
        })
    }
    pub fn with_executable(mut self, path: &str, digest: &str) -> Result<Self, ExecutionError> {
        if !std::path::Path::new(path).is_absolute()
            || path.starts_with("\\\\")
            || digest.len() != 64
            || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(ExecutionError::Invalid);
        }
        self.executable = Some(json!({"executable":path,"executable_sha256":digest}));
        Ok(self)
    }
    pub fn with_reasoning(mut self, reasoning: Option<&str>) -> Result<Self, ExecutionError> {
        self.reasoning = match reasoning.map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(v) => {
                let norm = v.to_ascii_lowercase();
                if !is_valid_reasoning_level(&norm) {
                    return Err(ExecutionError::Invalid);
                }
                Some(norm)
            }
        };
        Ok(self)
    }
    pub fn with_model_override(
        mut self,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<Self, ExecutionError> {
        let check = |v: Option<&str>| -> Result<Option<String>, ExecutionError> {
            match v.map(str::trim).filter(|s| !s.is_empty()) {
                None => Ok(None),
                Some(s) if s.len() <= 256 && !s.chars().any(char::is_control) => Ok(Some(s.into())),
                _ => Err(ExecutionError::Invalid),
            }
        };
        self.provider_override = check(provider)?;
        self.model_override = check(model)?;
        Ok(self)
    }
    fn attach_options(&self, payload: &mut serde_json::Value) {
        let id = self.config.backend.backend_id.as_str();
        if !matches!(id, PI_BACKEND_ID | HERMES_BACKEND_ID) {
            return;
        }
        if let Some(r) = &self.reasoning {
            let key = if id == PI_BACKEND_ID { "thinking" } else { "reasoning" };
            payload[key] = json!(r);
        }
        if let Some(p) = &self.provider_override {
            payload["provider"] = json!(p);
        }
        if let Some(m) = &self.model_override {
            payload["model"] = json!(m);
        }
        if id == HERMES_BACKEND_ID {
            payload["expected_harness_version"] = json!(self.config.backend.harness_version);
        }
    }
    fn effective_timeout(&self, floor_secs: u64) -> Duration {
        let id = self.config.backend.backend_id.as_str();
        let min_secs = if matches!(id, PI_BACKEND_ID | HERMES_BACKEND_ID) {
            if matches!(self.reasoning.as_deref(), Some("xhigh" | "max" | "ultra")) {
                floor_secs.max(360)
            } else {
                floor_secs.max(320)
            }
        } else {
            floor_secs
        };
        self.config.timeout.max(Duration::from_secs(min_secs))
    }
    fn attach_node_env(&self, command: &mut Command) {
        if self.config.backend.backend_id != PI_BACKEND_ID
            || std::env::var_os("MEMOWEAVE_NODE_EXE").is_some()
        {
            return;
        }
        let mut cands = Vec::with_capacity(5);
        if let Some(root) = self
            .config
            .bridge
            .parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
        {
            if let Some(parent) = root.parent() {
                cands.push(parent.join("pi-runtime").join("node.exe"));
                cands.push(parent.join("pi-runtime").join("node").join("node.exe"));
            }
            cands.push(root.join("pi-runtime").join("node.exe"));
            cands.push(root.join(".tools").join("agent-node").join("node.exe"));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            cands.push(dir.join("pi-runtime").join("node.exe"));
        }
        if let Some(node) = cands.into_iter().find_map(|p| {
            let s = p.to_string_lossy();
            let clean = match s.strip_prefix("\\\\?\\") {
                Some(rest) if !rest.to_ascii_uppercase().starts_with("UNC\\") => {
                    PathBuf::from(rest)
                }
                _ => p,
            };
            (clean.is_absolute() && !clean.to_string_lossy().starts_with("\\\\") && clean.is_file())
                .then_some(clean)
        }) {
            command.env("MEMOWEAVE_NODE_EXE", node);
        }
    }
    /// `live` comes from the single EgressGateway, combined with run control.
    /// This low-level method never authorizes or accounts for an export itself.
    pub fn invoke(
        &self,
        text: &str,
        allowed_source_ids: &BTreeSet<String>,
        package: RunId,
        live: &dyn Fn() -> bool,
        progress: &dyn Fn(DriverPhase),
    ) -> DriverReply {
        self.invoke_with_timeout(
            text,
            allowed_source_ids,
            package,
            self.effective_timeout(0),
            live,
            progress,
        )
    }

    pub fn invoke_with_timeout(
        &self,
        text: &str,
        allowed_source_ids: &BTreeSet<String>,
        package: RunId,
        timeout: Duration,
        live: &dyn Fn() -> bool,
        progress: &dyn Fn(DriverPhase),
    ) -> DriverReply {
        self.invoke_with_timeout_and_thinking(
            text,
            allowed_source_ids,
            package,
            timeout,
            live,
            progress,
            &|_| {},
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn invoke_with_timeout_and_thinking(
        &self,
        text: &str,
        allowed_source_ids: &BTreeSet<String>,
        package: RunId,
        timeout: Duration,
        live: &dyn Fn() -> bool,
        progress: &dyn Fn(DriverPhase),
        on_thinking: &dyn Fn(String),
    ) -> DriverReply {
        if text.is_empty() || text.len() > 480 << 10 || allowed_source_ids.len() > 64 || !live() {
            return DriverReply {
                output: DriverOutput::NotSent,
                control: DriverControl {
                    code: Some("pre_send_rejected".into()),
                    confirmed_not_sent: true,
                    ..DriverControl::default()
                },
                usage: None,
            };
        }
        let use_warm = self.config.backend.backend_id == PI_BACKEND_ID;
        let warm_key = self.warm_cache_key("", false, "read_only", false);
        let mut proc = match if use_warm {
            self.take_or_spawn_warm(warm_key, 128)
        } else {
            self.spawn_bridge_proc(false, 16, warm_key)
        } {
            Ok(p) => p,
            Err(_) => {
                return DriverReply {
                    output: DriverOutput::NotSent,
                    control: DriverControl {
                        code: Some("bridge_spawn_failed".into()),
                        confirmed_not_sent: true,
                        ..DriverControl::default()
                    },
                    usage: None,
                };
            }
        };
        let mut payload = json!({"schema_version":1,"backend_id":self.config.backend.backend_id,"text":text,"expected_model":self.config.backend.model,
            "expected_provider":self.config.backend.model_provider,"expected_protocol_sha256":self.config.backend.protocol_sha256,"expected_configuration_sha256":self.config.configuration_sha256});
        if let Some(executable) = &self.executable {
            payload["executable"] = executable.clone();
        }
        if !allowed_source_ids.is_empty(){payload["allowed_source_ids"]=json!(allowed_source_ids);}
        self.attach_options(&mut payload);
        let mut encoded = Zeroizing::new(serde_json::to_vec(&payload).unwrap());
        encoded.push(b'\n');
        if encoded.len() > 512 << 10
            || !live()
            || proc
                .stdin
                .write_all(&encoded)
                .and_then(|_| proc.stdin.flush())
                .is_err()
        {
            proc.shutdown();
            return unknown("bridge_input_not_confirmed", false);
        }
        let deadline = Instant::now() + self.effective_timeout(0).min(timeout);
        let mut cancellation = None;
        let mut ready = false;
        let mut boundary = false;
        let mut started = false;
        let reply = loop {
            if !live() && cancellation.is_none() {
                cancellation = Some(Instant::now());
                if proc
                    .stdin
                    .write_all(b"{\"cancel\":true}\n")
                    .and_then(|_| proc.stdin.flush())
                    .is_err()
                {
                    break unknown("cancel_channel_closed", boundary);
                }
            }
            if Instant::now() >= deadline
                || cancellation.is_some_and(|at| at.elapsed() >= Duration::from_secs(12))
            {
                break unknown("bridge_deadline_no_terminal", boundary);
            }
            let event = match proc.receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(event)) => event,
                Ok(Err(())) => break unknown("invalid_bridge_protocol", boundary),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break unknown("bridge_disconnected_no_terminal", boundary);
                }
            };
            match event {
                WireEvent::Ready { descriptor } => {
                    if ready
                        || descriptor.validate().is_err()
                        || descriptor.backend_id != self.config.backend.backend_id
                        || descriptor.harness_version != self.config.backend.harness_version
                        || descriptor.protocol_sha256 != self.config.backend.protocol_sha256
                        || descriptor.model != self.config.backend.model
                        || descriptor.model_provider != self.config.backend.model_provider
                        || descriptor.data_route != self.config.backend.data_route
                    {
                        break unknown("bridge_backend_mismatch", boundary);
                    }
                    ready = true;
                    progress(DriverPhase::Ready);
                }
                WireEvent::SendBoundary if ready && !boundary => {
                    boundary = true;
                    progress(DriverPhase::SendBoundary);
                }
                WireEvent::Started if ready && boundary && !started => {
                    started = true;
                    progress(DriverPhase::TurnStarted);
                }
                WireEvent::Thinking { delta } if ready && started => {
                    if !delta.is_empty() {
                        on_thinking(delta);
                    }
                }
                WireEvent::Result { mut result } => {
                    let mut control = DriverControl {
                        turn_completed: false,
                        stop_acknowledged: false,
                        model_send_possible: boundary,
                        confirmed_not_sent: false,
                        warm_reused: result.warm_reused,
                        input_tokens: result.usage.as_ref().map_or(0, |u| u.input_tokens),
                        output_tokens: result.usage.as_ref().map_or(0, |u| u.output_tokens),
                        code: result.code.take(),
                        detail: result.detail.take().and_then(|s| sanitize_error_detail(&s)),
                    };
                    if result.usage.as_ref().is_some_and(|u| {
                        u.input_tokens > MAX_WIRE_INTEGER || u.output_tokens > MAX_WIRE_INTEGER
                    }) {
                        break unknown("invalid_usage", boundary);
                    }
                    let output = match result.status.as_str() {
                        "not_sent"
                            if !started && !result.stop_acknowledged && result.output.is_none() =>
                        {
                            control.confirmed_not_sent = true;
                            DriverOutput::NotSent
                        }
                        "stopped"
                            if started
                                && result.stop_acknowledged
                                && result.output.is_none()
                                && result.native_items == Some(0) =>
                        {
                            control.stop_acknowledged = true;
                            DriverOutput::Stopped
                        }
                        "unknown" if !result.stop_acknowledged && result.output.is_none() => {
                            DriverOutput::Unknown
                        }
                        "draft" | "clarification"
                            if started
                                && result.native_items == Some(0)
                                && !result.stop_acknowledged =>
                        {
                            control.turn_completed = true;
                            let Some(mut envelope) = result.output.take() else {
                                break unknown("missing_generated_envelope", boundary);
                            };
                            if !live() {
                                control.stop_acknowledged = true;
                                DriverOutput::Stopped
                            } else if result.status == "draft"
                                && envelope.status == "draft"
                                && envelope.question.is_none()
                            {
                                let Some(ast) = envelope.draft.take() else {
                                    break unknown("missing_report_ast", boundary);
                                };
                                if ast.validate().is_err() || ast.blocks.is_empty()
                                    || ast
                                        .source_index
                                        .iter()
                                        .any(|s| !allowed_source_ids.contains(&s.id))
                                {
                                    break unknown("unapproved_report_sources", boundary);
                                }
                                DriverOutput::Draft(BackendDraft {
                                    ast,
                                    input_package: package,
                                    uncertainty: vec![],
                                })
                            } else if result.status == "clarification"
                                && envelope.status == "clarification"
                                && envelope.draft.is_none()
                            {
                                let Some(question) = envelope.question.take() else {
                                    break unknown("missing_clarification", boundary);
                                };
                                if question.is_empty() || question.len() > 2048 {
                                    break unknown("invalid_clarification", boundary);
                                }
                                DriverOutput::Clarification(question)
                            } else {
                                break unknown("invalid_generated_envelope", boundary);
                            }
                        }
                        _ => break unknown("invalid_bridge_terminal", boundary),
                    };
                    break DriverReply {
                        output,
                        control,
                        usage: result.usage,
                    };
                }
                _ => break unknown("invalid_bridge_event_order", boundary),
            }
        };
        if use_warm && reply.control.turn_completed && reply.control.code.is_none() && live() {
            self.return_warm(proc);
        } else {
            proc.shutdown();
        }
        reply
    }

    /// Workspace read/write & tool execution path for Codex. Caller owns `live` and approval decisions.
    #[allow(clippy::too_many_arguments)]
    pub fn invoke_work(
        &self,
        mode: CodexWorkMode,
        workspace_dir: &std::path::Path,
        text: &str,
        live: &dyn Fn() -> bool,
        progress: &dyn Fn(DriverPhase),
        on_activity: &dyn Fn(WireToolStep),
        on_approval: &dyn Fn(WireApprovalPrompt) -> Option<bool>,
        on_delta: &dyn Fn(String),
    ) -> DriverReply {
        self.invoke_work_with_retrieval(
            mode,
            workspace_dir,
            text,
            None,
            live,
            progress,
            on_activity,
            on_approval,
            on_delta,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn invoke_work_with_retrieval(
        &self,
        mode: CodexWorkMode,
        workspace_dir: &std::path::Path,
        text: &str,
        retrieval_bridge: Option<&RetrievalBridgeSpec>,
        live: &dyn Fn() -> bool,
        progress: &dyn Fn(DriverPhase),
        on_activity: &dyn Fn(WireToolStep),
        on_approval: &dyn Fn(WireApprovalPrompt) -> Option<bool>,
        on_delta: &dyn Fn(String),
    ) -> DriverReply {
        self.invoke_work_with_retrieval_and_thinking(
            mode,
            workspace_dir,
            text,
            retrieval_bridge,
            live,
            progress,
            on_activity,
            on_approval,
            on_delta,
            &|_| {},
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn invoke_work_with_retrieval_and_thinking(
        &self,
        mode: CodexWorkMode,
        workspace_dir: &std::path::Path,
        text: &str,
        retrieval_bridge: Option<&RetrievalBridgeSpec>,
        live: &dyn Fn() -> bool,
        progress: &dyn Fn(DriverPhase),
        on_activity: &dyn Fn(WireToolStep),
        on_approval: &dyn Fn(WireApprovalPrompt) -> Option<bool>,
        on_delta: &dyn Fn(String),
        on_thinking: &dyn Fn(String),
    ) -> DriverReply {
        if text.is_empty()
            || text.len() > 480 << 10
            || !workspace_dir.is_absolute()
            || !workspace_dir.is_dir()
            || !live()
        {
            return DriverReply {
                output: DriverOutput::NotSent,
                control: DriverControl {
                    code: Some("pre_send_rejected".into()),
                    confirmed_not_sent: true,
                    ..DriverControl::default()
                },
                usage: None,
            };
        }
        let use_warm = self.config.backend.backend_id == PI_BACKEND_ID;
        let ws_canon = workspace_dir
            .canonicalize()
            .unwrap_or_else(|_| workspace_dir.to_path_buf());
        let warm_key = self.warm_cache_key(
            ws_canon.to_string_lossy().as_ref(),
            mode != CodexWorkMode::ReadOnly,
            mode.as_wire(),
            retrieval_bridge.is_some(),
        );
        let mut proc = match if use_warm {
            self.take_or_spawn_warm(warm_key, 512)
        } else {
            self.spawn_bridge_proc(false, 512, warm_key)
        } {
            Ok(p) => p,
            Err(_) => {
                return DriverReply {
                    output: DriverOutput::NotSent,
                    control: DriverControl {
                        code: Some("bridge_spawn_failed".into()),
                        confirmed_not_sent: true,
                        ..DriverControl::default()
                    },
                    usage: None,
                };
            }
        };
        let mut payload = json!({
            "schema_version": 1,
            "backend_id": self.config.backend.backend_id,
            "text": text,
            "expected_model": self.config.backend.model,
            "expected_provider": self.config.backend.model_provider,
            "expected_protocol_sha256": self.config.backend.protocol_sha256,
            "expected_configuration_sha256": self.config.configuration_sha256,
            "execution_mode": mode.as_wire(),
            "workspace_dir": workspace_dir.to_string_lossy().as_ref(),
        });
        if let Some(executable) = &self.executable {
            payload["executable"] = executable.clone();
        }
        if let Some(rb) = retrieval_bridge {
            payload["retrieval_bridge"] = json!({
                "url": rb.url,
                "token": rb.token.as_str(),
            });
        }
        self.attach_options(&mut payload);
        let mut encoded = Zeroizing::new(serde_json::to_vec(&payload).unwrap());
        encoded.push(b'\n');
        if encoded.len() > 512 << 10
            || !live()
            || proc
                .stdin
                .write_all(&encoded)
                .and_then(|_| proc.stdin.flush())
                .is_err()
        {
            proc.shutdown();
            return unknown("bridge_input_not_confirmed", false);
        }
        let mut deadline = Instant::now() + self.effective_timeout(240);
        let mut cancellation = None;
        let mut ready = false;
        let mut boundary = false;
        let mut started = false;
        let reply = loop {
            if !live() && cancellation.is_none() {
                cancellation = Some(Instant::now());
                if proc
                    .stdin
                    .write_all(b"{\"cancel\":true}\n")
                    .and_then(|_| proc.stdin.flush())
                    .is_err()
                {
                    break unknown("cancel_channel_closed", boundary);
                }
            }
            if Instant::now() >= deadline
                || cancellation.is_some_and(|at| at.elapsed() >= Duration::from_secs(12))
            {
                break unknown("bridge_deadline_no_terminal", boundary);
            }
            let event = match proc.receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(event)) => event,
                Ok(Err(())) => break unknown("invalid_bridge_protocol", boundary),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break unknown("bridge_disconnected_no_terminal", boundary);
                }
            };
            match event {
                WireEvent::Ready { descriptor } => {
                    if ready
                        || descriptor.backend_id != self.config.backend.backend_id
                        || descriptor.harness_version != self.config.backend.harness_version
                        || descriptor.protocol_sha256 != self.config.backend.protocol_sha256
                        || descriptor.model != self.config.backend.model
                        || descriptor.model_provider != self.config.backend.model_provider
                        || descriptor.data_route != self.config.backend.data_route
                        || descriptor.capabilities.external_delivery
                    {
                        break unknown("bridge_backend_mismatch", boundary);
                    }
                    ready = true;
                    progress(DriverPhase::Ready);
                }
                WireEvent::SendBoundary if ready && !boundary => {
                    boundary = true;
                    progress(DriverPhase::SendBoundary);
                }
                WireEvent::Started if ready && boundary && !started => {
                    started = true;
                    progress(DriverPhase::TurnStarted);
                }
                WireEvent::Thinking { delta } if ready && started => {
                    if !delta.is_empty() {
                        on_thinking(delta);
                    }
                }
                WireEvent::Delta { text } if ready && started => {
                    if !text.is_empty() {
                        on_delta(text);
                    }
                }
                WireEvent::Activity { step } if ready && started => {
                    on_activity(step);
                }
                WireEvent::ApprovalNeeded {
                    request_id,
                    method,
                    summary,
                    details,
                } if ready && started => {
                    let wait_at = Instant::now();
                    let decision = on_approval(WireApprovalPrompt {
                        request_id: request_id.clone(),
                        method,
                        summary,
                        details,
                    });
                    deadline += wait_at.elapsed();
                    let Some(approve) = decision else {
                        if cancellation.is_none() {
                            cancellation = Some(Instant::now());
                            let _ = proc.stdin.write_all(b"{\"cancel\":true}\n");
                            let _ = proc.stdin.flush();
                        }
                        continue;
                    };
                    let msg = serde_json::to_vec(&json!({
                        "approval_response": {
                            "request_id": request_id,
                            "approve": approve,
                        }
                    }))
                    .unwrap();
                    if proc
                        .stdin
                        .write_all(&msg)
                        .and_then(|_| proc.stdin.write_all(b"\n"))
                        .and_then(|_| proc.stdin.flush())
                        .is_err()
                    {
                        break unknown("approval_channel_closed", boundary);
                    }
                }
                WireEvent::Result { mut result } => {
                    let mut control = DriverControl {
                        turn_completed: false,
                        stop_acknowledged: false,
                        model_send_possible: boundary,
                        confirmed_not_sent: false,
                        warm_reused: result.warm_reused,
                        input_tokens: result.usage.as_ref().map_or(0, |u| u.input_tokens),
                        output_tokens: result.usage.as_ref().map_or(0, |u| u.output_tokens),
                        code: result.code.take(),
                        detail: result.detail.take().and_then(|s| sanitize_error_detail(&s)),
                    };
                    if result.usage.as_ref().is_some_and(|u| {
                        u.input_tokens > MAX_WIRE_INTEGER || u.output_tokens > MAX_WIRE_INTEGER
                    }) {
                        break unknown("invalid_usage", boundary);
                    }
                    let output = match result.status.as_str() {
                        "not_sent"
                            if !started && !result.stop_acknowledged && result.output.is_none() =>
                        {
                            control.confirmed_not_sent = true;
                            DriverOutput::NotSent
                        }
                        "stopped" if started && result.stop_acknowledged => {
                            control.stop_acknowledged = true;
                            DriverOutput::Stopped
                        }
                        "unknown" if !result.stop_acknowledged => DriverOutput::Unknown,
                        "work_answer" if started && !result.stop_acknowledged => {
                            control.turn_completed = true;
                            if !live() {
                                control.stop_acknowledged = true;
                                DriverOutput::Stopped
                            } else {
                                let any_rejected = result
                                    .tool_steps
                                    .iter()
                                    .any(|s| s.status == "rejected");
                                let markdown = result
                                    .markdown
                                    .take()
                                    .filter(|m| !m.trim().is_empty())
                                    .unwrap_or_else(|| {
                                        if any_rejected {
                                            "已拒绝执行该操作，未对本机文件或系统做任何更改。".into()
                                        } else {
                                            "操作已完成。".into()
                                        }
                                    });
                                DriverOutput::WorkAnswer {
                                    markdown,
                                    tool_steps: result.tool_steps,
                                }
                            }
                        }
                        "draft" | "clarification"
                            if mode == CodexWorkMode::ReadOnly
                                && started
                                && !result.stop_acknowledged =>
                        {
                            control.turn_completed = true;
                            let Some(mut envelope) = result.output.take() else {
                                break unknown("missing_generated_envelope", boundary);
                            };
                            if !live() {
                                control.stop_acknowledged = true;
                                DriverOutput::Stopped
                            } else if result.status == "draft"
                                && envelope.status == "draft"
                                && envelope.question.is_none()
                            {
                                let Some(ast) = envelope.draft.take() else {
                                    break unknown("missing_report_ast", boundary);
                                };
                                if ast.validate().is_err() || ast.blocks.is_empty() {
                                    break unknown("invalid_generated_envelope", boundary);
                                }
                                DriverOutput::Draft(BackendDraft {
                                    ast,
                                    input_package: RunId::new(),
                                    uncertainty: vec![],
                                })
                            } else if result.status == "clarification"
                                && envelope.status == "clarification"
                                && envelope.draft.is_none()
                            {
                                let Some(question) = envelope.question.take() else {
                                    break unknown("missing_clarification", boundary);
                                };
                                if question.is_empty() || question.len() > 2048 {
                                    break unknown("invalid_clarification", boundary);
                                }
                                DriverOutput::Clarification(question)
                            } else {
                                break unknown("invalid_generated_envelope", boundary);
                            }
                        }
                        _ => break unknown("invalid_bridge_terminal", boundary),
                    };
                    break DriverReply {
                        output,
                        control,
                        usage: result.usage,
                    };
                }
                _ => break unknown("invalid_bridge_event_order", boundary),
            }
        };
        if use_warm && reply.control.turn_completed && reply.control.code.is_none() && live() {
            self.return_warm(proc);
        } else {
            proc.shutdown();
        }
        reply
    }
}
impl Drop for GeneratedEnvelope {
    fn drop(&mut self) {
        if let Some(ast) = self.draft.take() {
            let _wipe = BackendDraft {
                ast,
                input_package: RunId::new(),
                uncertainty: vec![],
            };
        }
        if let Some(question) = &mut self.question {
            question.zeroize();
        }
    }
}

#[cfg(test)]
mod detail_tests {
    use super::sanitize_error_detail;

    #[test]
    fn sanitizes_secrets_and_truncates() {
        let raw = "HTTP 401\nAuthorization: Bearer ya29.secret_token_1234567890 api_key=sk-abcdef12345678901234";
        let clean = sanitize_error_detail(raw).unwrap();
        assert!(!clean.contains("ya29."));
        assert!(!clean.contains("sk-abcdef"));
        assert!(clean.contains("[REDACTED]"));
        assert!(!clean.contains('\n'));
        let long = "a".repeat(300);
        let trunc = sanitize_error_detail(&long).unwrap();
        assert_eq!(trunc.chars().count(), 240);
        assert!(trunc.ends_with('…'));
    }

    #[test]
    fn warm_pool_reuses_same_key_evicts_on_mismatch_ttl_and_drop() {
        use super::*;
        use std::sync::{Arc, Mutex};
        let py = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.venv/Scripts/python.exe");
        if !py.is_file() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws1 = dir.path().join("ws1");
        let ws2 = dir.path().join("ws2");
        std::fs::create_dir_all(&ws1).unwrap();
        std::fs::create_dir_all(&ws2).unwrap();
        let log = dir.path().join("bridge.log");
        let fake_bridge = dir.path().join("fake_bridge.py");
        let script = format!(
            r#"import json, os, sys
log_p = {log:?}
def lg(o):
    with open(log_p, 'a', encoding='utf8') as f: f.write(json.dumps(o) + '\n')
lg({{'start': os.getpid(), 'argv': sys.argv[1:]}})
turns = 0
for raw in sys.stdin:
    req = json.loads(raw)
    if req == {{'shutdown': True}}:
        lg({{'shutdown': os.getpid()}}); break
    turns += 1
    desc = {{'backend_id': req['backend_id'], 'harness_version': '0.74.2', 'protocol_sha256': req['expected_protocol_sha256'], 'model_provider': req['expected_provider'], 'model': req['expected_model'], 'data_route': {{'kind': 'external', 'provider_id': req['expected_provider']}}, 'capabilities': {{'structured_drafts': True, 'ephemeral_threads': True, 'interruption': True, 'native_tools': True, 'original_file_edits': False, 'external_delivery': False, 'provider_hard_output_token_limit': False}}}}
    for ev in [{{'event': 'ready', 'descriptor': desc}}, {{'event': 'send_boundary'}}, {{'event': 'started'}}, {{'event': 'thinking', 'delta': 'step-1'}}, {{'event': 'delta', 'text': 'ans'}}, {{'event': 'result', 'result': {{'status': 'work_answer', 'output': None, 'markdown': 'ans', 'tool_steps': [], 'stop_acknowledged': False, 'usage': {{'inputTokens': 5, 'outputTokens': 3}}, 'code': None, 'native_items': 0, 'warm_reused': turns > 1}}}}]:
        print(json.dumps(ev), flush=True)
"#,
            log = log.to_string_lossy()
        );
        std::fs::write(&fake_bridge, script).unwrap();
        let backend = BackendDescriptor {
            backend_id: PI_BACKEND_ID.into(),
            harness_version: "0.74.2".into(),
            protocol_sha256: "a".repeat(64),
            model_provider: "google-ai-ultra".into(),
            model: "gemini-4-neon".into(),
            data_route: memoweave_policy::DataRoute::External {
                provider_id: "google-ai-ultra".into(),
            },
            capabilities: BackendCapabilities {
                structured_drafts: true,
                ephemeral_threads: true,
                interruption: true,
                native_tools: false,
                original_file_edits: false,
                external_delivery: false,
                provider_hard_output_token_limit: false,
            },
        };
        let bridge = CodexBridge::new(CodexBridgeConfig {
            python: py,
            bridge: fake_bridge,
            backend,
            configuration_sha256: "b".repeat(64),
            timeout: Duration::from_secs(30),
        })
        .unwrap()
        .with_warm_idle_ttl(Duration::from_millis(250));
        let thoughts = Arc::new(Mutex::new(Vec::<String>::new()));
        let th = thoughts.clone();
        let run = |ws: &std::path::Path| {
            bridge.invoke_work_with_retrieval_and_thinking(
                CodexWorkMode::RequestApproval,
                ws,
                "hi",
                None,
                &|| true,
                &|_| {},
                &|_| {},
                &|_| Some(false),
                &|_| {},
                &|d| th.lock().unwrap().push(d),
            )
        };
        let r1 = run(&ws1);
        assert!(!r1.control.warm_reused);
        assert_eq!(r1.control.input_tokens, 5);
        assert_eq!(r1.control.output_tokens, 3);
        let r2 = run(&ws1);
        assert!(r2.control.warm_reused, "same key within TTL must reuse warm bridge");
        let r3 = run(&ws2);
        assert!(!r3.control.warm_reused, "changed workspace must evict warm bridge");
        std::thread::sleep(Duration::from_millis(320));
        let r4 = run(&ws2);
        assert!(!r4.control.warm_reused, "expired TTL must evict warm bridge");
        drop(bridge);
        assert_eq!(thoughts.lock().unwrap().len(), 4);
        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let starts = lines.iter().filter(|v| v.get("start").is_some()).count();
        let shutdowns = lines.iter().filter(|v| v.get("shutdown").is_some()).count();
        assert_eq!(starts, 3);
        assert_eq!(shutdowns, 3, "every warm bridge process must shut down cleanly");
    }
}
