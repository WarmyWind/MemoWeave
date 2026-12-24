//! Managed subprocess OAuth login coordinator for all 10 official Pi 1.10.0 flows.
//! Raw tokens, client secrets, and user input are never stored in status DTOs or Debug output.
use crate::{
    llm_settings::{
        LlmSettingsError, LlmSettingsStore, canonical_provider_id, normalize_proxy_mode,
        valid_proxy_url,
    },
    pi_probe::PiProbeClient,
};
use memoweave_domain::RunId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_EVENT_LINE: usize = 262_144;
const MAX_INFO_NOTICES: usize = 32;
pub const SUPPORTED_OAUTH_PROVIDERS: &[&str] = &[
    "anthropic",
    "openai-codex",
    "openai-chatgpt",
    "openai",
    "github-copilot",
    "google-ai-ultra",
    "openrouter",
    "kimi-coding",
    "meta",
    "xai",
    "radius",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PiOauthState {
    #[default]
    Idle,
    Starting,
    AwaitingUser,
    AwaitingInput,
    Exchanging,
    Succeeded,
    Failed,
    Cancelled,
    ClientCredentialsRequired,
}
impl PiOauthState {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Idle | Self::Succeeded | Self::Failed | Self::Cancelled | Self::ClientCredentialsRequired
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiOauthDeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiOauthLink {
    pub label: String,
    pub url: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiOauthInfoNotice {
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<PiOauthLink>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiOauthPromptOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiOauthPrompt {
    pub kind: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<PiOauthPromptOption>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PiOauthStatus {
    pub status: PiOauthState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_code: Option<PiOauthDeviceCode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub info_notices: Vec<PiOauthInfoNotice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PiOauthPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PiOauthStartOptions {
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub proxy_mode: Option<String>,
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub gateway: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
}
impl std::fmt::Debug for PiOauthStartOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PiOauthStartOptions")
            .field("client_id", &self.client_id.as_ref().map(|_| "[set]"))
            .field("client_secret", &self.client_secret.as_ref().map(|_| "[redacted]"))
            .field("proxy_mode", &self.proxy_mode)
            .field("proxy_url", &self.proxy_url.as_ref().map(|_| "[set]"))
            .field("method", &self.method)
            .finish()
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PiOauthInput(pub String);
impl std::fmt::Debug for PiOauthInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PiOauthInput([redacted])")
    }
}
struct ActiveSession {
    session_id: String,
    stdin: Option<ChildStdin>,
    cancelled: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}
struct OauthState {
    status: PiOauthStatus,
    active: Option<ActiveSession>,
    on_change: Option<Arc<dyn Fn() + Send + Sync>>,
}
pub struct PiOauthManager {
    inner: Arc<Mutex<OauthState>>,
}
impl Default for PiOauthManager {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for PiOauthManager {
    fn drop(&mut self) {
        let _ = self.cancel(None);
    }
}
fn stop_session(mut active: ActiveSession) {
    active.cancelled.store(true, Ordering::Release);
    if let Some(mut stdin) = active.stdin.take() {
        let _ = stdin.write_all(b"{\"type\":\"cancel\"}\n");
        let _ = stdin.flush();
    }
    let child_arc = active.child;
    if let Ok(mut guard) = child_arc.lock()
        && let Some(mut child) = guard.take()
    {
        let deadline = Instant::now() + Duration::from_millis(200);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
            }
        }
    }
}
fn clean_opt(v: Option<&str>) -> Result<Option<String>, LlmSettingsError> {
    let Some(s) = v.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() > 4096 || s.chars().any(char::is_control) {
        return Err(LlmSettingsError::Invalid);
    }
    Ok(Some(s.to_owned()))
}
impl PiOauthManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(OauthState {
                status: PiOauthStatus::default(),
                active: None,
                on_change: None,
            })),
        }
    }
    pub fn set_on_change(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut state) = self.inner.lock() {
            state.on_change = Some(cb);
        }
    }
    pub fn status(&self) -> PiOauthStatus {
        self.inner
            .lock()
            .map(|s| s.status.clone())
            .unwrap_or_default()
    }
    pub fn start(
        &self,
        runtime: &PiProbeClient,
        store: Arc<LlmSettingsStore>,
        provider: &str,
        options: PiOauthStartOptions,
    ) -> Result<PiOauthStatus, LlmSettingsError> {
        let provider = provider.trim();
        if !SUPPORTED_OAUTH_PROVIDERS.contains(&provider) {
            return Err(LlmSettingsError::Invalid);
        }
        let opt_cid = clean_opt(options.client_id.as_deref())?;
        let opt_cs = clean_opt(options.client_secret.as_deref())?.map(Zeroizing::new);
        let opt_pm = match options.proxy_mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(m) => Some(normalize_proxy_mode(m).ok_or(LlmSettingsError::Invalid)?.to_owned()),
        };
        let opt_pu = clean_opt(options.proxy_url.as_deref())?;
        if let Some(pu) = &opt_pu
            && !valid_proxy_url(pu)
        {
            return Err(LlmSettingsError::Invalid);
        }
        let opt_gw = clean_opt(options.gateway.as_deref())?;
        let opt_base = clean_opt(options.base_url.as_deref())?;
        let opt_method = clean_opt(options.method.as_deref())?;
        let opt_domain = clean_opt(options.domain.as_deref())?;
        if opt_cid.is_some() || opt_cs.is_some() {
            store.set_oauth_client(provider, opt_cid.as_deref(), opt_cs.as_deref().map(String::as_str))?;
        }
        let init_line = store.with_oauth_context(provider, |saved_cid, saved_cs, saved_pm, saved_pu| {
            let mut map = Map::new();
            map.insert("provider".into(), json!(provider));
            if let Some(cid) = opt_cid.as_deref().or(saved_cid) {
                map.insert("clientId".into(), json!(cid));
            }
            if let Some(cs) = opt_cs.as_deref().map(String::as_str).or(saved_cs) {
                map.insert("clientSecret".into(), json!(cs));
            }
            if let Some(pm) = opt_pm.as_deref().or(saved_pm) {
                map.insert("proxyMode".into(), json!(pm));
            }
            if let Some(pu) = opt_pu.as_deref().or(saved_pu) {
                map.insert("proxyUrl".into(), json!(pu));
            }
            if let Some(gw) = &opt_gw {
                map.insert("gateway".into(), json!(gw));
            }
            if let Some(b) = &opt_base {
                map.insert("baseUrl".into(), json!(b));
            }
            if let Some(m) = &opt_method {
                map.insert("method".into(), json!(m));
            }
            if let Some(d) = &opt_domain {
                map.insert("domain".into(), json!(d));
            }
            let mut raw = Zeroizing::new(serde_json::to_vec(&Value::Object(map)).unwrap_or_default());
            raw.push(b'\n');
            raw
        })?;
        let prev = self.inner.lock().map_err(|_| LlmSettingsError::Unavailable)?.active.take();
        if let Some(p) = prev {
            stop_session(p);
        }
        let mut command = runtime.oauth_command()?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| LlmSettingsError::Unavailable)?;
        let mut stdin = child.stdin.take().ok_or(LlmSettingsError::Unavailable)?;
        let stdout = child.stdout.take().ok_or(LlmSettingsError::Unavailable)?;
        if stdin.write_all(&init_line).is_err() || stdin.flush().is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(LlmSettingsError::Unavailable);
        }
        let session_id = RunId::new().to_string();
        let canonical = canonical_provider_id(provider).to_owned();
        let cancelled = Arc::new(AtomicBool::new(false));
        let child_arc = Arc::new(Mutex::new(Some(child)));
        let status = PiOauthStatus {
            status: PiOauthState::Starting,
            session_id: Some(session_id.clone()),
            provider: Some(canonical.clone()),
            ..Default::default()
        };
        {
            let mut state = self.inner.lock().map_err(|_| LlmSettingsError::Unavailable)?;
            state.status = status.clone();
            state.active = Some(ActiveSession {
                session_id: session_id.clone(),
                stdin: Some(stdin),
                cancelled: cancelled.clone(),
                child: child_arc.clone(),
            });
        }
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            read_oauth_stream(inner, store, stdout, child_arc, cancelled, session_id, canonical);
        });
        Ok(status)
    }
    pub fn submit_input(
        &self,
        session_id: &str,
        value: &str,
    ) -> Result<PiOauthStatus, LlmSettingsError> {
        let trimmed = value.trim();
        if session_id.trim().is_empty()
            || trimmed.len() > 8192
            || trimmed.chars().any(|c| c == '\n' || c == '\r' || c == '\0')
        {
            return Err(LlmSettingsError::Invalid);
        }
        let mut state = self.inner.lock().map_err(|_| LlmSettingsError::Unavailable)?;
        let Some(active) = state.active.as_mut() else {
            return Err(LlmSettingsError::Changed);
        };
        if active.session_id != session_id {
            return Err(LlmSettingsError::Changed);
        }
        let Some(stdin) = active.stdin.as_mut() else {
            return Err(LlmSettingsError::Unavailable);
        };
        let mut line = Zeroizing::new(
            serde_json::to_vec(&json!({ "type": "input", "value": trimmed }))
                .map_err(|_| LlmSettingsError::Invalid)?,
        );
        line.push(b'\n');
        stdin
            .write_all(&line)
            .and_then(|_| stdin.flush())
            .map_err(|_| LlmSettingsError::Unavailable)?;
        state.status.prompt = None;
        state.status.status = PiOauthState::Exchanging;
        Ok(state.status.clone())
    }
    pub fn cancel(&self, session_id: Option<&str>) -> PiOauthStatus {
        let (removed, status) = {
            let Ok(mut state) = self.inner.lock() else {
                return PiOauthStatus::default();
            };
            let matches = state
                .active
                .as_ref()
                .is_some_and(|a| session_id.is_none_or(|id| id == a.session_id));
            let removed = if matches {
                state.status.prompt = None;
                state.status.status = PiOauthState::Cancelled;
                state.active.take()
            } else {
                None
            };
            (removed, state.status.clone())
        };
        if let Some(active) = removed {
            stop_session(active);
        }
        status
    }
}
fn read_oauth_stream(
    inner: Arc<Mutex<OauthState>>,
    store: Arc<LlmSettingsStore>,
    stdout: std::process::ChildStdout,
    child_arc: Arc<Mutex<Option<Child>>>,
    cancelled: Arc<AtomicBool>,
    session_id: String,
    canonical_provider: String,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut line = Zeroizing::new(Vec::new());
        let n = (&mut reader)
            .take((MAX_EVENT_LINE + 1) as u64)
            .read_until(b'\n', &mut line);
        let Ok(count) = n else { break };
        if count == 0 {
            break;
        }
        if line.len() > MAX_EVENT_LINE {
            break;
        }
        let Ok(event) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let notify = apply_event(&inner, &store, &session_id, &canonical_provider, &event);
        if let Some(cb) = notify {
            cb();
        }
    }
    if let Ok(mut guard) = child_arc.lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.wait();
    }
    let notify = {
        let Ok(mut state) = inner.lock() else { return };
        if state.status.session_id.as_deref() == Some(session_id.as_str()) {
            if state.active.as_ref().is_some_and(|a| a.session_id == session_id) {
                state.active = None;
            }
            if !state.status.status.is_terminal() {
                state.status.prompt = None;
                if cancelled.load(Ordering::Acquire) {
                    state.status.status = PiOauthState::Cancelled;
                } else {
                    state.status.status = PiOauthState::Failed;
                    state.status.error = Some("登录进程提前退出。".into());
                }
            }
            state.on_change.clone()
        } else {
            None
        }
    };
    if let Some(cb) = notify {
        cb();
    }
}
fn apply_event(
    inner: &Arc<Mutex<OauthState>>,
    store: &Arc<LlmSettingsStore>,
    session_id: &str,
    canonical_provider: &str,
    event: &Value,
) -> Option<Arc<dyn Fn() + Send + Sync>> {
    let kind = event.get("type").and_then(Value::as_str)?;
    let mut should_notify = false;
    let saved_creds_result = if kind == "credentials" {
        let prov = event
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or(canonical_provider);
        let serialized = event
            .get("credentials")
            .filter(|v| v.is_object())
            .and_then(|v| serde_json::to_string(v).ok())
            .map(Zeroizing::new);
        Some(match serialized {
            Some(raw) => store.set_oauth_credentials(prov, raw),
            None => Err(LlmSettingsError::Invalid),
        })
    } else {
        None
    };
    let mut state = inner.lock().ok()?;
    if state.status.session_id.as_deref() != Some(session_id) {
        return None;
    }
    match kind {
        "auth_url" => {
            if let Some(url) = event.get("url").and_then(Value::as_str) {
                state.status.auth_url = Some(url.to_owned());
            }
            state.status.auth_instructions = event
                .get("instructions")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if state.status.status != PiOauthState::AwaitingInput {
                state.status.status = PiOauthState::AwaitingUser;
            }
        }
        "device_code" => {
            if let (Some(uc), Some(uri)) = (
                event.get("userCode").and_then(Value::as_str),
                event.get("verificationUri").and_then(Value::as_str),
            ) {
                state.status.device_code = Some(PiOauthDeviceCode {
                    user_code: uc.to_owned(),
                    verification_uri: uri.to_owned(),
                    expires_in: event.get("expiresIn").and_then(Value::as_u64),
                    interval: event.get("interval").and_then(Value::as_u64),
                });
                if state.status.status != PiOauthState::AwaitingInput {
                    state.status.status = PiOauthState::AwaitingUser;
                }
            }
        }
        "info" => {
            if let Some(msg) = event.get("message").and_then(Value::as_str)
                && state.status.info_notices.len() < MAX_INFO_NOTICES
            {
                let links = event
                    .get("links")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                Some(PiOauthLink {
                                    label: item.get("label")?.as_str()?.to_owned(),
                                    url: item.get("url")?.as_str()?.to_owned(),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                state.status.info_notices.push(PiOauthInfoNotice {
                    message: msg.to_owned(),
                    links,
                });
            }
        }
        "progress" => {
            state.status.progress_message = event
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        "prompt_code" => {
            let prompt_kind = event
                .get("promptType")
                .and_then(Value::as_str)
                .unwrap_or("text")
                .to_owned();
            let message = event
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let placeholder = event
                .get("placeholder")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let options = event
                .get("options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|item| {
                            Some(PiOauthPromptOption {
                                id: item.get("id")?.as_str()?.to_owned(),
                                label: item
                                    .get("label")
                                    .and_then(Value::as_str)
                                    .or_else(|| item.get("id").and_then(Value::as_str))?
                                    .to_owned(),
                                description: item
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            state.status.prompt = Some(PiOauthPrompt {
                kind: prompt_kind,
                message,
                placeholder,
                options,
            });
            state.status.status = PiOauthState::AwaitingInput;
        }
        "credentials" => {
            state.status.prompt = None;
            match saved_creds_result.unwrap_or(Err(LlmSettingsError::Invalid)) {
                Ok(()) => {
                    state.status.status = PiOauthState::Succeeded;
                    state.status.error = None;
                    state.status.error_code = None;
                    should_notify = true;
                }
                Err(_) => {
                    state.status.status = PiOauthState::Failed;
                    state.status.error_code = Some("persist_failed".into());
                    state.status.error = Some("无法加密保存登录凭据。".into());
                }
            }
        }
        "error" => {
            let code = event
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("oauth_failed")
                .to_owned();
            let needs_client = code == "client_credentials_required"
                || event
                    .get("requiresClientCredentials")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let msg = if needs_client {
                "此提供方需要经审核批准的桌面端 OAuth 客户端凭据（clientId 与 clientSecret），暂不支持直接一键登录。请改用其他模型或配置已批准的客户端凭据。".to_owned()
            } else {
                event
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("登录未完成。")
                    .to_owned()
            };
            state.status.prompt = None;
            state.status.status = if needs_client {
                PiOauthState::ClientCredentialsRequired
            } else if code == "cancelled" {
                PiOauthState::Cancelled
            } else {
                PiOauthState::Failed
            };
            state.status.error_code = Some(code);
            state.status.error = Some(msg);
            should_notify = true;
        }
        _ => {}
    }
    if should_notify {
        state.on_change.clone()
    } else {
        None
    }
}
