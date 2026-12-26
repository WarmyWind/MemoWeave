//! Native LLM settings and an explicit content-free Pi connection probe.
use crate::profile::LocalProfile;
use memoweave_agent_host::{
    ParameterKind, ToolBroker, ToolError, ToolRegistration,
    pi_process::{
        AnalyzeImageError, AnalyzeImageResult, OauthRefreshHandler, PiError, PiFailureCode,
        PiFailureDetail, PiOutcome, PiProcess, PiRunBudget, PiUpdate,
    },
};
use memoweave_desktop::{UiError, error, valid_external_https_url};
use memoweave_domain::RunId;
use memoweave_model_gateway::{llm_settings::*, pi_oauth::*, pi_probe::*};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// Conservative bilingual token estimator aligned with Phase 6 Stage 0 preflight:
/// counts CJK ideographs/kana/hangul/full-width punctuation at ~1.35 tokens/char
/// and ASCII/Latin characters at ~0.28 tokens/char.
pub fn estimate_bilingual_tokens(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    let mut cjk = 0u64;
    let mut other = 0u64;
    for ch in text.chars() {
        let code = ch as u32;
        if (0x3000..=0x303F).contains(&code)
            || (0x3400..=0x4DBF).contains(&code)
            || (0x4E00..=0x9FFF).contains(&code)
            || (0xF900..=0xFAFF).contains(&code)
            || (0xFF00..=0xFFEF).contains(&code)
            || (0x3040..=0x30FF).contains(&code)
            || (0xAC00..=0xD7AF).contains(&code)
        {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    let est = (cjk as f64 * 1.35 + other as f64 * 0.28).ceil() as u64;
    est.max(1)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MeteredCompletion {
    pub text: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub model_id: String,
    pub provider_id: String,
    pub latency_ms: u64,
    pub usage_estimated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadonlyLlmErrorKind {
    Cancelled,
    Timeout,
    Unavailable,
    RateLimited,
    TransientUpstream,
    AuthOrQuota,
    ContextLimit,
    InvalidOutput,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadonlyLlmError {
    pub kind: ReadonlyLlmErrorKind,
    pub http_status: Option<u16>,
    pub message: String,
    pub raw_code: Option<String>,
    pub raw_detail: Option<String>,
}

impl ReadonlyLlmError {
    pub fn new(kind: ReadonlyLlmErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            http_status: None,
            message: message.into(),
            raw_code: None,
            raw_detail: None,
        }
    }

    pub fn with_status(
        kind: ReadonlyLlmErrorKind,
        http_status: Option<u16>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            http_status,
            message: message.into(),
            raw_code: None,
            raw_detail: None,
        }
    }

    pub fn with_raw_diag(mut self, code: Option<&str>, detail: Option<&str>) -> Self {
        self.raw_code = code
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        self.raw_detail = detail
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(320).collect());
        self
    }

    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind,
            ReadonlyLlmErrorKind::RateLimited | ReadonlyLlmErrorKind::TransientUpstream
        )
    }

    pub fn should_auto_pause(&self) -> bool {
        matches!(
            self.kind,
            ReadonlyLlmErrorKind::Cancelled | ReadonlyLlmErrorKind::AuthOrQuota
        )
    }
}

impl std::fmt::Display for ReadonlyLlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ReadonlyLlmError {}

impl From<ReadonlyLlmError> for String {
    fn from(err: ReadonlyLlmError) -> Self {
        err.message
    }
}

fn provider_id_string(provider: &LlmProvider) -> String {
    serde_json::to_value(provider)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "builtin".to_owned())
}

fn build_readonly_deny_broker() -> Result<Arc<ToolBroker>, ReadonlyLlmError> {
    let deny_tool = ToolRegistration {
        name: "noop_readonly_guard".into(),
        description: "disabled".into(),
        parameters: ParameterKind::Query,
        impact: memoweave_policy::session_permissions::ToolImpact::Read,
        resource: memoweave_policy::Resource {
            channel: memoweave_policy::Channel::MemorySource,
            id: "grooming-readonly-guard".into(),
        },
        authorize: Arc::new(|_, _, _| false),
        execute: Arc::new(|_, _| Err(ToolError::Denied)),
    };
    ToolBroker::new(vec![deny_tool], Arc::new(|| None))
        .map(Arc::new)
        .map_err(|_| ReadonlyLlmError::new(ReadonlyLlmErrorKind::Unavailable, "无法初始化只读工具护栏"))
}

fn classify_pi_failure(detail: Option<PiFailureDetail>) -> (ReadonlyLlmErrorKind, Option<u16>) {
    let Some(detail) = detail else {
        return (ReadonlyLlmErrorKind::Failed, None);
    };
    if let Some(status) = detail.http_status {
        if status == 429 {
            return (ReadonlyLlmErrorKind::RateLimited, Some(status));
        }
        if matches!(status, 401 | 402 | 403) {
            return (ReadonlyLlmErrorKind::AuthOrQuota, Some(status));
        }
        if (500..=599).contains(&status) {
            return (ReadonlyLlmErrorKind::TransientUpstream, Some(status));
        }
    }
    let kind = match detail.code {
        PiFailureCode::ContextLimit => ReadonlyLlmErrorKind::ContextLimit,
        PiFailureCode::Network | PiFailureCode::IncompleteStream => {
            ReadonlyLlmErrorKind::TransientUpstream
        }
        PiFailureCode::ModelAdmissionTimeout | PiFailureCode::ToolTimeout => {
            ReadonlyLlmErrorKind::Timeout
        }
        _ => ReadonlyLlmErrorKind::Failed,
    };
    (kind, detail.http_status)
}

fn map_pi_cancelled(stopped_or_cancelled: bool, timed_out: bool) -> ReadonlyLlmError {
    if !stopped_or_cancelled && timed_out {
        ReadonlyLlmError::new(
            ReadonlyLlmErrorKind::Timeout,
            "内置模型本轮响应超时，已安全保存进度；请检查网络或稍候点击「继续梳理」。",
        )
    } else {
        ReadonlyLlmError::new(ReadonlyLlmErrorKind::Cancelled, "模型只读推理已取消")
    }
}

fn humanize_pi_model_failure(
    kind: ReadonlyLlmErrorKind,
    detail: Option<PiFailureDetail>,
) -> &'static str {
    match kind {
        ReadonlyLlmErrorKind::RateLimited => {
            "内置模型服务请求过于频繁触发限流，已安全保存进度；请稍候 1–2 分钟后点击「继续梳理」。"
        }
        ReadonlyLlmErrorKind::AuthOrQuota => match detail.and_then(|d| d.http_status) {
            Some(402) => {
                "内置模型账号额度或账单配额不足，已安全保存进度；请检查账号余额或切换模型后点击「继续梳理」。"
            }
            _ => {
                "内置模型鉴权失效或无访问权限，已安全保存进度；请前往「设置 → 模型与对话 → 内置模型」检查密钥或重新登录后点击「继续梳理」。"
            }
        },
        ReadonlyLlmErrorKind::ContextLimit => {
            "本批内容长度超出当前模型上下文上限，已安全保存进度；建议切换更大上下文模型后点击「继续梳理」。"
        }
        ReadonlyLlmErrorKind::Timeout => {
            "内置模型本轮响应超时，已安全保存进度；请检查网络后点击「继续梳理」。"
        }
        ReadonlyLlmErrorKind::TransientUpstream => {
            "内置模型上游服务连接波动或响应中断，已安全保存进度；请稍候点击「继续梳理」。"
        }
        _ => match detail.map(|d| d.code) {
            Some(PiFailureCode::ModelAdmissionDenied) => {
                "内置模型请求未通过授权校验，已安全保存进度；请检查模型连接设置后重试。"
            }
            Some(
                PiFailureCode::InvalidToolArguments
                | PiFailureCode::MissingToolOutput
                | PiFailureCode::DuplicateItem,
            ) => "内置模型本轮输出格式异常，已安全保存进度；点击「继续梳理」将自动重试本批。",
            _ => "内置模型本轮推理未完成，已安全保存进度；请检查模型连接与额度后点击「继续梳理」。",
        },
    }
}

fn map_pi_error(err: PiError, stopped_or_cancelled: bool, timed_out: bool) -> ReadonlyLlmError {
    match err {
        PiError::Cancelled => map_pi_cancelled(stopped_or_cancelled, timed_out),
        PiError::Timeout => ReadonlyLlmError::new(
            ReadonlyLlmErrorKind::Timeout,
            "内置模型本轮响应超时，已安全保存进度；请检查网络后点击「继续梳理」。",
        ),
        PiError::Unavailable => ReadonlyLlmError::new(
            ReadonlyLlmErrorKind::Unavailable,
            "内置模型运行时尚未就绪，已安全保存进度；请前往「设置 → 模型与对话 → 内置模型」核对组件。",
        ),
        PiError::BudgetExhausted => ReadonlyLlmError::new(
            ReadonlyLlmErrorKind::AuthOrQuota,
            "内置模型单轮调用额度已达上限，已安全保存进度；请稍候点击「继续梳理」。",
        ),
        PiError::ModelFailed(detail) => {
            let (kind, status) = classify_pi_failure(Some(detail));
            ReadonlyLlmError::with_status(
                kind,
                status,
                humanize_pi_model_failure(kind, Some(detail)),
            )
        }
        PiError::Protocol => ReadonlyLlmError::new(
            ReadonlyLlmErrorKind::InvalidOutput,
            "内置模型本轮请求或输出格式异常，已安全保存进度；点击「继续梳理」可重试本批。",
        ),
        PiError::EnvelopeRejected | PiError::HostRejected => ReadonlyLlmError::new(
            ReadonlyLlmErrorKind::Failed,
            "内置模型连接校验未通过，已安全保存进度；请前往「设置 → 模型与对话 → 内置模型」重新核对模型配置。",
        ),
    }
}

struct ReadonlyInFlightGuard(Arc<AtomicUsize>);
impl ReadonlyInFlightGuard {
    fn enter(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(counter.clone())
    }
}
impl Drop for ReadonlyInFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Bounded reusable read-only Pi subprocess session for multi-step weaving pipelines.
/// Note: `workers/agent/host.mjs` appends each prompt/response pair to `agent.state.messages`
/// up to 512 KiB; therefore this session caps both sequential calls (`<= 10`) and cumulative
/// context bytes (`<= 384 KiB`), auto-rotating on cap/revision-change/error, and provides
/// explicit `reset()` for callers running independent stateless map-reduce batches.
pub struct ReadonlyPiSession {
    runtime: Arc<PiProbeClient>,
    store: Arc<LlmSettingsStore>,
    oauth_refresh: Option<OauthRefreshHandler>,
    broker: Arc<ToolBroker>,
    stopped: Arc<AtomicBool>,
    cancel_epoch_ref: Arc<AtomicU64>,
    cancel_epoch_at_open: u64,
    in_flight: Arc<AtomicUsize>,
    process: Option<PiProcess>,
    revision: u64,
    model_id: String,
    provider_id: String,
    max_calls: u32,
    max_context_bytes: usize,
    calls_used: u32,
    accumulated_bytes: usize,
}

impl ReadonlyPiSession {
    pub fn reset(&mut self) {
        self.process.take();
        self.calls_used = 0;
        self.accumulated_bytes = 0;
    }

    pub fn calls_used(&self) -> u32 {
        self.calls_used
    }

    pub fn accumulated_bytes(&self) -> usize {
        self.accumulated_bytes
    }

    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn is_stopped_or_cancelled(&self, cancel: &AtomicBool) -> bool {
        cancel.load(Ordering::Acquire)
            || self.stopped.load(Ordering::Acquire)
            || self.cancel_epoch_ref.load(Ordering::Acquire) != self.cancel_epoch_at_open
    }

    fn ensure_process(
        &mut self,
        prompt_bytes: usize,
        cancel: &AtomicBool,
        started: Instant,
        timeout: Duration,
    ) -> Result<(), ReadonlyLlmError> {
        let snap = self
            .store
            .snapshot()
            .map_err(|_| ReadonlyLlmError::new(ReadonlyLlmErrorKind::Unavailable, "无法读取模型配置"))?;
        let Some(choice) = snap.choice else {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Unavailable,
                "尚未配置深度梳理模型",
            ));
        };
        let needs_rotate = self.process.is_none()
            || self.revision != snap.revision
            || self.calls_used >= self.max_calls
            || self.accumulated_bytes.saturating_add(prompt_bytes) > self.max_context_bytes;
        if !needs_rotate {
            return Ok(());
        }
        self.reset();
        self.revision = snap.revision;
        self.model_id = choice.model;
        self.provider_id = provider_id_string(&choice.provider);
        let is_cancelled = || self.is_stopped_or_cancelled(cancel) || started.elapsed() >= timeout;
        let mut proc = PiProcess::open_with_polling(
            &self.runtime,
            &self.store,
            self.revision,
            RunId::new(),
            &json!([]),
            &is_cancelled,
            &is_cancelled,
        )
        .map_err(|err| {
            map_pi_error(
                err,
                self.is_stopped_or_cancelled(cancel),
                started.elapsed() >= timeout,
            )
        })?;
        if let Some(handler) = &self.oauth_refresh {
            proc.set_oauth_refresh_handler(handler.clone());
        }
        self.process = Some(proc);
        Ok(())
    }

    pub fn complete(
        &mut self,
        prompt: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<MeteredCompletion, ReadonlyLlmError> {
        if self.is_stopped_or_cancelled(cancel) {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Cancelled,
                "模型只读推理已取消",
            ));
        }
        if prompt.trim().is_empty() {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::InvalidOutput,
                "只读推理提示词为空",
            ));
        }
        let _guard = ReadonlyInFlightGuard::enter(&self.in_flight);
        let started = Instant::now();
        self.ensure_process(prompt.len(), cancel, started, timeout)?;
        let stopped = self.stopped.clone();
        let epoch_ref = self.cancel_epoch_ref.clone();
        let epoch_at_open = self.cancel_epoch_at_open;
        let is_cancelled = || {
            cancel.load(Ordering::Acquire)
                || stopped.load(Ordering::Acquire)
                || epoch_ref.load(Ordering::Acquire) != epoch_at_open
                || started.elapsed() >= timeout
        };
        let now_fn = || chrono::Utc::now().timestamp_millis().max(0) as u64;
        let model_calls = std::sync::atomic::AtomicU32::new(0);
        let admit_model = |_: &memoweave_agent_host::pi_process::ModelAdmission| {
            !is_cancelled() && model_calls.fetch_add(1, Ordering::AcqRel) == 0
        };
        let mut out = String::new();
        let proc = self
            .process
            .as_mut()
            .ok_or_else(|| ReadonlyLlmError::new(ReadonlyLlmErrorKind::Unavailable, "模型会话未初始化"))?;
        let res = match proc.run_with_polling(
            RunId::new(),
            prompt,
            &self.broker,
            &now_fn,
            &is_cancelled,
            &is_cancelled,
            &admit_model,
            &|_| false,
            &mut |upd| {
                if let PiUpdate::Text(delta) = upd {
                    out.push_str(&delta);
                }
            },
            PiRunBudget::Standard,
        ) {
            Ok(res) => res,
            Err(err) => {
                self.reset();
                return Err(map_pi_error(
                    err,
                    self.is_stopped_or_cancelled(cancel),
                    started.elapsed() >= timeout,
                ));
            }
        };
        if res.outcome == PiOutcome::Cancelled {
            self.reset();
            return Err(map_pi_cancelled(
                self.is_stopped_or_cancelled(cancel),
                started.elapsed() >= timeout,
            ));
        }
        if res.outcome != PiOutcome::Completed {
            self.reset();
            let (kind, status) = classify_pi_failure(res.failure_detail);
            return Err(ReadonlyLlmError::with_status(
                kind,
                status,
                humanize_pi_model_failure(kind, res.failure_detail),
            ));
        }
        if out.trim().is_empty() {
            self.reset();
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::InvalidOutput,
                "深度模型未返回有效输出",
            ));
        }
        self.calls_used = self.calls_used.saturating_add(1);
        self.accumulated_bytes = self
            .accumulated_bytes
            .saturating_add(prompt.len())
            .saturating_add(out.len());
        let (input_tokens, output_tokens, usage_estimated) =
            if res.input_tokens > 0 || res.output_tokens > 0 {
                (res.input_tokens, res.output_tokens, false)
            } else {
                (
                    estimate_bilingual_tokens(prompt),
                    estimate_bilingual_tokens(&out),
                    true,
                )
            };
        let latency_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        Ok(MeteredCompletion {
            text: out,
            input_tokens,
            output_tokens,
            model_id: self.model_id.clone(),
            provider_id: self.provider_id.clone(),
            latency_ms,
            usage_estimated,
        })
    }
}
fn is_oauth_in_flight(state: PiOauthState) -> bool {
    matches!(
        state,
        PiOauthState::Starting
            | PiOauthState::AwaitingUser
            | PiOauthState::AwaitingInput
            | PiOauthState::Exchanging
    )
}

pub struct DesktopLlm {
    store: Option<Arc<LlmSettingsStore>>,
    probe_doc: Option<memoweave_storage::ProtectedDocument>,
    runtime: Mutex<Option<Arc<PiProbeClient>>>,
    active: Mutex<Option<Arc<AtomicBool>>>,
    stopped: Arc<AtomicBool>,
    readonly_cancel_epoch: Arc<AtomicU64>,
    readonly_in_flight: Arc<AtomicUsize>,
    busy: AtomicBool,
    last_probe: Mutex<Option<(u64, LlmProbeResult)>>,
    oauth: Arc<PiOauthManager>,
    oauth_active: Arc<AtomicBool>,
    #[cfg(test)]
    oauth_stop_spawns: std::sync::atomic::AtomicU64,
    catalog_cache: Mutex<Option<Value>>,
}
fn failed() -> UiError {
    error(
        "llm_settings_unavailable",
        "LLM配置未能验证，请保留原有配置并核对本地组件。",
    )
}
fn config_error(e: LlmSettingsError) -> UiError {
    match e {
        LlmSettingsError::Invalid => error(
            "invalid_llm_configuration",
            "请核对提供方、模型、服务地址与密钥格式。本机服务使用127.0.0.1或[::1]，外部地址需HTTPS。",
        ),
        LlmSettingsError::Changed => {
            error("llm_configuration_changed", "LLM配置已变化，请刷新后重试。")
        }
        _ => failed(),
    }
}
impl DesktopLlm {
    pub(crate) fn store(&self) -> Result<&LlmSettingsStore, UiError> {
        self.store.as_deref().ok_or_else(failed)
    }
    pub(crate) fn shared_store(&self) -> Result<Arc<LlmSettingsStore>, UiError> {
        self.store.clone().ok_or_else(failed)
    }
    pub(crate) fn runtime(&self) -> Result<Arc<PiProbeClient>, UiError> {
        self.runtime
            .lock()
            .map_err(|_| failed())?
            .clone()
            .ok_or_else(failed)
    }
    pub fn new(profile: &LocalProfile, stopped: Arc<AtomicBool>) -> Self {
        let store = profile
            .protected_document("llm-settings.aead", "MDL-LLM-v1")
            .ok()
            .and_then(|p| LlmSettingsStore::open(p).ok())
            .map(Arc::new);
        let probe_doc = profile
            .protected_document("llm-probe-status.aead", "MDL-LLM-PROBE-v1")
            .ok();
        let persisted_probe = probe_doc
            .as_ref()
            .and_then(|doc| doc.read().ok().flatten())
            .and_then(|bytes| serde_json::from_slice::<(u64, LlmProbeResult)>(&bytes).ok());
        let oauth = Arc::new(PiOauthManager::new());
        let oauth_active = Arc::new(AtomicBool::new(false));
        {
            let oauth_ref = oauth.clone();
            let flag = oauth_active.clone();
            oauth.set_on_change(Arc::new(move || {
                flag.store(is_oauth_in_flight(oauth_ref.status().status), Ordering::Release);
            }));
        }
        Self {
            store,
            probe_doc,
            runtime: Mutex::new(None),
            active: Mutex::new(None),
            stopped,
            readonly_cancel_epoch: Arc::new(AtomicU64::new(0)),
            readonly_in_flight: Arc::new(AtomicUsize::new(0)),
            busy: AtomicBool::new(false),
            last_probe: Mutex::new(persisted_probe),
            oauth,
            oauth_active,
            #[cfg(test)]
            oauth_stop_spawns: std::sync::atomic::AtomicU64::new(0),
            catalog_cache: Mutex::new(None),
        }
    }
    fn persist_probe(&self, value: &Option<(u64, LlmProbeResult)>) {
        if let Some(doc) = &self.probe_doc
            && let Ok(bytes) = serde_json::to_vec(value)
        {
            let _ = doc.write(&bytes);
        }
    }
    pub fn configure(&self, root: &Path, node: &Path) -> Result<(), UiError> {
        let client = PiProbeClient::open(root, node).map_err(config_error)?;
        *self.runtime.lock().map_err(|_| failed())? = Some(Arc::new(client));
        if let Ok(mut cache) = self.catalog_cache.lock() {
            *cache = None;
        }
        Ok(())
    }
    pub fn snapshot(&self) -> Result<(LlmSettings, bool, bool), UiError> {
        let settings = self.store()?.snapshot().map_err(config_error)?;
        Ok((
            settings,
            self.runtime.lock().map_err(|_| failed())?.is_some(),
            self.busy.load(Ordering::Acquire),
        ))
    }
    pub fn save(
        &self,
        revision: u64,
        choice: LlmChoice,
        credential: CredentialChange,
    ) -> Result<LlmSettings, UiError> {
        self.save_with_secrets(revision, choice, credential, None)
    }
    pub fn save_with_secrets(
        &self,
        revision: u64,
        choice: LlmChoice,
        credential: CredentialChange,
        secrets: Option<ProviderSecretChanges>,
    ) -> Result<LlmSettings, UiError> {
        let saved = self
            .store
            .as_ref()
            .ok_or_else(failed)?
            .save_with_secrets(revision, choice, credential, secrets)
            .map_err(config_error)?;
        if let Ok(mut slot) = self.last_probe.lock() {
            *slot = None;
            self.persist_probe(&slot);
        }
        Ok(saved)
    }
    pub fn last_probe_for(&self, revision: u64) -> Option<LlmProbeResult> {
        self.last_probe
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().filter(|(rev, _)| *rev == revision).map(|(_, r)| r.clone()))
    }
    /// Non-blocking check for whether the active Pi model supports image inputs.
    pub fn vision_ready(&self) -> bool {
        let Ok((settings, runtime_ready, _)) = self.snapshot() else {
            return false;
        };
        if !runtime_ready {
            return false;
        }
        let Some(choice) = settings.choice else {
            return false;
        };
        if let Some(flag) = choice.supports_image {
            return flag;
        }
        if let Some(probe) = self.last_probe_for(settings.revision)
            && let Some(flag) = probe.supports_image
        {
            return flag;
        }
        let provider_id = serde_json::to_value(&choice.provider)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        self.catalog_cache.lock().ok().is_some_and(|cache| {
            cache
                .as_ref()
                .and_then(|v| v.get("providers").and_then(Value::as_array))
                .is_some_and(|providers| {
                    providers.iter().any(|p| {
                        p.get("id").and_then(Value::as_str) == Some(provider_id.as_str())
                            && p.get("models")
                                .and_then(Value::as_array)
                                .is_some_and(|models| {
                                    models.iter().any(|m| {
                                        m.get("id").and_then(Value::as_str)
                                            == Some(choice.model.as_str())
                                            && m.get("supportsImage")
                                                .or_else(|| m.get("supports_image"))
                                                .and_then(Value::as_bool)
                                                == Some(true)
                                    })
                                })
                    })
                })
        })
    }
    pub(crate) fn authentication_stamp(&self) -> Result<String, UiError> {
        let settings = self.store()?.snapshot().map_err(config_error)?;
        Ok(format!("configuration:{}", settings.revision))
    }
    pub fn cancel(&self) -> bool {
        self.readonly_cancel_epoch.fetch_add(1, Ordering::AcqRel);
        let probe_cancelled = self.active.lock().is_ok_and(|a| {
            if let Some(a) = &*a {
                a.store(true, Ordering::Release);
                true
            } else {
                false
            }
        });
        probe_cancelled || self.readonly_in_flight.load(Ordering::Acquire) > 0
    }
    pub(crate) fn request_global_stop(&self) {
        self.readonly_cancel_epoch.fetch_add(1, Ordering::AcqRel);
        if let Ok(active) = self.active.try_lock()
            && let Some(signal) = active.as_ref()
        {
            signal.store(true, Ordering::Release);
        }
        if self.oauth_active.swap(false, Ordering::AcqRel) {
            #[cfg(test)]
            self.oauth_stop_spawns.fetch_add(1, Ordering::Relaxed);
            let oauth = self.oauth.clone();
            let oauth_active = self.oauth_active.clone();
            let _ = std::thread::Builder::new()
                .name("llm-oauth-stop".into())
                .spawn(move || {
                    let status = oauth.cancel(None);
                    oauth_active.store(is_oauth_in_flight(status.status), Ordering::Release);
                });
        }
    }
    pub(crate) fn control_quiescent(&self) -> bool {
        !self.busy.load(Ordering::Acquire) && self.readonly_in_flight.load(Ordering::Acquire) == 0
    }
    pub fn probe(&self, revision: u64) -> Result<(LlmProbeResult, u64), UiError> {
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err(error("llm_probe_busy", "已有连接检测正在进行。"));
        }
        struct Reset<'a>(&'a DesktopLlm);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                if let Ok(mut active) = self.0.active.lock() {
                    *active = None;
                }
                self.0.busy.store(false, Ordering::Release);
            }
        }
        let _reset = Reset(self);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.active.lock().map_err(|_| failed())? = Some(cancel.clone());
        let store = self.store.as_ref().ok_or_else(failed)?;
        let (settings, _, _) = self.snapshot()?;
        if settings.revision != revision {
            return Err(config_error(LlmSettingsError::Changed));
        }
        let Some(runtime) = self.runtime.lock().map_err(|_| failed())?.clone() else {
            return Ok((LlmProbeResult::failed(ProbeCode::RuntimeUnavailable), 0));
        };
        let at = Instant::now();
        let mut result = runtime.probe(store, revision, &cancel);
        if result.code == Some(ProbeCode::ClientCredentialsRequired)
            || result.requires_client_credentials == Some(true)
        {
            result.message = Some("此提供方需要经审核批准的桌面端 OAuth 客户端凭据（clientId 与 clientSecret），暂不支持直接一键登录。请改用其他模型或配置已批准的客户端凭据。".into());
        }
        if let Ok(mut slot) = self.last_probe.lock() {
            *slot = Some((revision, result.clone()));
            self.persist_probe(&slot);
        }
        Ok((
            result,
            at.elapsed().as_millis().min(u64::MAX as u128) as u64,
        ))
    }
    pub fn list_providers(&self) -> Result<Value, UiError> {
        if let Ok(cache) = self.catalog_cache.lock()
            && let Some(val) = cache.as_ref()
        {
            return Ok(val.clone());
        }
        let runtime = self.runtime()?;
        let catalog = runtime.list_providers().map_err(|_| {
            error("pi_catalog_unavailable", "无法读取内置 Pi 模型提供方目录，请核对组件。")
        })?;
        if let Ok(mut cache) = self.catalog_cache.lock() {
            *cache = Some(catalog.clone());
        }
        Ok(catalog)
    }
    pub fn detect_local_auth(&self) -> Result<Value, UiError> {
        let runtime = self.runtime()?;
        runtime.detect_local_auth().map_err(|_| {
            error("pi_detect_auth_failed", "无法检测本机认证状态，请核对本地组件。")
        })
    }
    pub fn import_pi_cli_auth(&self) -> Result<PiCliAuthImportResult, UiError> {
        let runtime = self.runtime()?;
        let store = self.store()?;
        runtime.import_pi_cli_auth(store).map_err(|_| {
            error("pi_import_auth_failed", "无法导入 ~/.pi/agent/auth.json 认证信息。")
        })
    }
    pub fn set_oauth_change_handler(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        let oauth = self.oauth.clone();
        let oauth_active = self.oauth_active.clone();
        self.oauth.set_on_change(Arc::new(move || {
            oauth_active.store(is_oauth_in_flight(oauth.status().status), Ordering::Release);
            cb();
        }));
    }
    pub fn start_oauth_login(
        &self,
        provider: &str,
        options: PiOauthStartOptions,
    ) -> Result<PiOauthStatus, UiError> {
        let runtime = self.runtime()?;
        let store = self.shared_store()?;
        self.oauth_active.store(true, Ordering::Release);
        match self.oauth.start(&runtime, store, provider, options) {
            Ok(status) => {
                self.oauth_active
                    .store(is_oauth_in_flight(status.status), Ordering::Release);
                Ok(status)
            }
            Err(err) => {
                self.oauth_active.store(
                    is_oauth_in_flight(self.oauth.status().status),
                    Ordering::Release,
                );
                Err(config_error(err))
            }
        }
    }
    pub fn oauth_status(&self) -> PiOauthStatus {
        let status = self.oauth.status();
        self.oauth_active
            .store(is_oauth_in_flight(status.status), Ordering::Release);
        status
    }
    pub fn submit_oauth_input(
        &self,
        session_id: &str,
        value: &str,
    ) -> Result<PiOauthStatus, UiError> {
        let res = self.oauth.submit_input(session_id, value);
        match res {
            Ok(status) => {
                self.oauth_active
                    .store(is_oauth_in_flight(status.status), Ordering::Release);
                Ok(status)
            }
            Err(err) => {
                self.oauth_active.store(
                    is_oauth_in_flight(self.oauth.status().status),
                    Ordering::Release,
                );
                Err(config_error(err))
            }
        }
    }
    pub fn cancel_oauth_login(&self, session_id: Option<&str>) -> PiOauthStatus {
        let status = self.oauth.cancel(session_id);
        self.oauth_active
            .store(is_oauth_in_flight(status.status), Ordering::Release);
        status
    }
    pub fn logout_provider(&self, provider: &str) -> Result<LlmSettings, UiError> {
        let saved = self.store()?.logout_provider(provider).map_err(config_error)?;
        if let Ok(mut slot) = self.last_probe.lock() {
            *slot = None;
            self.persist_probe(&slot);
        }
        Ok(saved)
    }
    pub fn oauth_refresh_handler(&self) -> Option<OauthRefreshHandler> {
        let store = self.store.clone()?;
        Some(Arc::new(move |provider, raw| {
            let _ = store.refresh_oauth_credentials(provider, raw);
        }))
    }
    /// Analyze a local image file using the currently saved Pi LLM configuration.
    /// Uses `imagePath` to respect `MAX_FRAME = 262144` and persists refreshed OAuth tokens.
    pub fn analyze_image(
        &self,
        image_path: &Path,
        prompt: &str,
        max_tokens: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<AnalyzeImageResult, AnalyzeImageError> {
        let is_cancelled = || cancel.load(Ordering::Acquire);
        self.analyze_image_with_cancel(image_path, prompt, max_tokens, &is_cancelled)
    }

    pub(crate) fn analyze_image_with_cancel(
        &self,
        image_path: &Path,
        prompt: &str,
        max_tokens: Option<u32>,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<AnalyzeImageResult, AnalyzeImageError> {
        if is_cancelled() {
            return Err(AnalyzeImageError::Pi(PiError::Cancelled));
        }
        let runtime = self.runtime().map_err(|_| AnalyzeImageError::Unavailable)?;
        let store = self.store().map_err(|_| AnalyzeImageError::Unavailable)?;
        let revision = store
            .snapshot()
            .map_err(|_| AnalyzeImageError::Unavailable)?
            .revision;
        let mut process = PiProcess::open(
            &runtime,
            store,
            revision,
            RunId::new(),
            &json!([]),
            is_cancelled,
        )
        .map_err(|e| match e {
            PiError::Unavailable => AnalyzeImageError::Unavailable,
            other => AnalyzeImageError::Pi(other),
        })?;
        if let Some(handler) = self.oauth_refresh_handler() {
            process.set_oauth_refresh_handler(handler);
        }
        process.analyze_image(image_path, prompt, max_tokens, is_cancelled)
    }

    /// Opens a bounded reusable read-only Pi session (0 tools, max 1 model request per call,
    /// capped at `max_calls <= 10` and `max_context_bytes <= 384 KiB`), honoring both `cancel`
    /// and global Emergency Stop / exit cancellation immediately.
    pub fn open_readonly_session(
        &self,
        max_calls: u32,
        max_context_bytes: usize,
        cancel: &AtomicBool,
    ) -> Result<ReadonlyPiSession, ReadonlyLlmError> {
        if cancel.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Cancelled,
                "模型只读推理已取消",
            ));
        }
        let runtime = self
            .runtime()
            .map_err(|_| ReadonlyLlmError::new(ReadonlyLlmErrorKind::Unavailable, "模型运行时未就绪"))?;
        let store = self
            .shared_store()
            .map_err(|_| ReadonlyLlmError::new(ReadonlyLlmErrorKind::Unavailable, "模型配置不可用"))?;
        let snap = store
            .snapshot()
            .map_err(|_| ReadonlyLlmError::new(ReadonlyLlmErrorKind::Unavailable, "无法读取模型配置"))?;
        let Some(choice) = snap.choice else {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Unavailable,
                "尚未配置深度梳理模型",
            ));
        };
        let broker = build_readonly_deny_broker()?;
        Ok(ReadonlyPiSession {
            runtime,
            store,
            oauth_refresh: self.oauth_refresh_handler(),
            broker,
            stopped: self.stopped.clone(),
            cancel_epoch_ref: self.readonly_cancel_epoch.clone(),
            cancel_epoch_at_open: self.readonly_cancel_epoch.load(Ordering::Acquire),
            in_flight: self.readonly_in_flight.clone(),
            process: None,
            revision: snap.revision,
            model_id: choice.model,
            provider_id: provider_id_string(&choice.provider),
            max_calls: max_calls.clamp(1, 10),
            max_context_bytes: max_context_bytes.clamp(16 * 1024, 384 * 1024),
            calls_used: 0,
            accumulated_bytes: 0,
        })
    }

    /// Runs a single isolated, metered read-only text completion (0 tools, max 1 model request)
    /// using the currently configured built-in Pi LLM. Returns exact token counts (with
    /// conservative bilingual fallback when provider omits usage), model/provider IDs, latency,
    /// and structured error classification. Immediately honors `cancel` and Emergency Stop.
    pub fn complete_text_readonly_metered(
        &self,
        prompt: &str,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<MeteredCompletion, ReadonlyLlmError> {
        let mut session = self.open_readonly_session(1, 384 * 1024, cancel)?;
        session.complete(prompt, timeout, cancel)
    }

    /// Runs a single bounded read-only text completion (0 tools, max 1 model request) using the
    /// currently configured built-in Pi LLM. Never mutates user data or executes side effects.
    pub fn complete_text_readonly(
        &self,
        prompt: &str,
        timeout: std::time::Duration,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        self.complete_text_readonly_metered(prompt, timeout, cancel)
            .map(|c| c.text)
            .map_err(|e| e.message)
    }
}
pub fn open_external_url(url: &str) -> Result<bool, UiError> {
    if !valid_external_https_url(url) {
        return Err(error("invalid_url", "仅允许打开安全的 HTTPS 外部链接。"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::{
            Win32::UI::Shell::ShellExecuteW,
            core::{PCWSTR, w},
        };
        let wide: Vec<u16> = std::ffi::OsStr::new(url)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                None,
                None,
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        };
        if result.0 as usize <= 32 {
            return Err(error("open_url_failed", "无法拉起默认浏览器打开链接。"));
        }
        Ok(true)
    }
    #[cfg(not(windows))]
    {
        Err(error("open_url_failed", "当前平台暂不支持打开外部链接。"))
    }
}

#[cfg(test)]
mod global_stop_tests {
    use super::*;

    #[test]
    fn request_global_stop_skips_thread_spawn_when_no_oauth_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let llm = DesktopLlm::new(&profile, Arc::new(AtomicBool::new(false)));

        // Repeated 35ms exit-poll / Emergency Stop calls when no OAuth is active must spawn 0 threads.
        for _ in 0..50 {
            llm.request_global_stop();
        }
        assert_eq!(llm.oauth_stop_spawns.load(Ordering::Relaxed), 0);

        // When an OAuth session is marked active, exactly 1 cancel thread is spawned across repeated polls.
        llm.oauth_active.store(true, Ordering::Release);
        for _ in 0..50 {
            llm.request_global_stop();
        }
        assert_eq!(llm.oauth_stop_spawns.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn metered_readonly_honors_cancel_emergency_stop_and_token_estimation() {
        assert_eq!(estimate_bilingual_tokens(""), 0);
        assert_eq!(estimate_bilingual_tokens("中文测试"), 6); // ceil(4 * 1.35) = 6
        assert_eq!(estimate_bilingual_tokens("hello world"), 4); // ceil(11 * 0.28) = 4

        let rl = ReadonlyLlmError::with_status(ReadonlyLlmErrorKind::RateLimited, Some(429), "429");
        assert!(rl.is_retryable());
        assert!(!rl.should_auto_pause());
        let auth = ReadonlyLlmError::with_status(ReadonlyLlmErrorKind::AuthOrQuota, Some(401), "401");
        assert!(!auth.is_retryable());
        assert!(auth.should_auto_pause());

        // Timeout triggered via deadline polling must map to Timeout (never auto-pause as Cancelled).
        let to_err = map_pi_error(PiError::Cancelled, false, true);
        assert_eq!(to_err.kind, ReadonlyLlmErrorKind::Timeout);
        assert!(!to_err.should_auto_pause());
        let cancel_err = map_pi_error(PiError::Cancelled, true, true);
        assert_eq!(cancel_err.kind, ReadonlyLlmErrorKind::Cancelled);
        assert!(cancel_err.should_auto_pause());

        // Zero raw Rust Debug names (`IncompleteStream`, `HttpError`) or snake_case codes in Pi error messages
        let proto_err = map_pi_error(PiError::Protocol, false, false);
        assert_eq!(proto_err.kind, ReadonlyLlmErrorKind::InvalidOutput);
        assert!(!proto_err.message.contains("pi_protocol_rejected"));
        let inc_err = map_pi_error(
            PiError::ModelFailed(PiFailureDetail {
                code: PiFailureCode::IncompleteStream,
                http_status: Some(502),
            }),
            false,
            false,
        );
        assert_eq!(inc_err.kind, ReadonlyLlmErrorKind::TransientUpstream);
        assert!(!inc_err.message.contains("IncompleteStream"));
        let auth401 = map_pi_error(
            PiError::ModelFailed(PiFailureDetail {
                code: PiFailureCode::HttpError,
                http_status: Some(401),
            }),
            false,
            false,
        );
        assert_eq!(auth401.kind, ReadonlyLlmErrorKind::AuthOrQuota);
        assert!(auth401.message.contains("鉴权") && !auth401.message.contains("HttpError"));
        let non_completed_402 = humanize_pi_model_failure(
            ReadonlyLlmErrorKind::AuthOrQuota,
            Some(PiFailureDetail {
                code: PiFailureCode::HttpError,
                http_status: Some(402),
            }),
        );
        assert!(non_completed_402.contains("额度"));
        let non_completed_none = humanize_pi_model_failure(ReadonlyLlmErrorKind::RateLimited, None);
        assert!(non_completed_none.contains("限流"));

        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let llm = DesktopLlm::new(&profile, stopped.clone());

        // 1. Pre-cancelled caller flag returns Cancelled immediately without spawning subprocess.
        let cancel = AtomicBool::new(true);
        let started = Instant::now();
        let err = llm
            .complete_text_readonly_metered("hello", Duration::from_secs(5), &cancel)
            .unwrap_err();
        assert_eq!(err.kind, ReadonlyLlmErrorKind::Cancelled);
        assert!(started.elapsed() < Duration::from_millis(200));
        assert!(llm.control_quiescent());

        // 2. Global Emergency Stop (`stopped == true`) cancels immediately even with cancel=false.
        stopped.store(true, Ordering::Release);
        let live_cancel = AtomicBool::new(false);
        let err2 = llm
            .complete_text_readonly_metered("hello", Duration::from_secs(5), &live_cancel)
            .unwrap_err();
        assert_eq!(err2.kind, ReadonlyLlmErrorKind::Cancelled);
        assert!(llm.control_quiescent());

        // 3. After resuming Emergency Stop, missing runtime reports Unavailable cleanly.
        stopped.store(false, Ordering::Release);
        let err3 = llm
            .complete_text_readonly_metered("hello", Duration::from_secs(5), &live_cancel)
            .unwrap_err();
        assert_eq!(err3.kind, ReadonlyLlmErrorKind::Unavailable);
        assert!(llm.control_quiescent());
    }
}
