//! Native LLM settings and an explicit content-free Pi connection probe.
use crate::profile::LocalProfile;
use memoweave_agent_host::{
    ParameterKind, ToolBroker, ToolError, ToolRegistration,
    pi_process::{
        AnalyzeImageError, AnalyzeImageResult, OauthRefreshHandler, PiError, PiOutcome, PiProcess,
        PiRunBudget, PiUpdate,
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
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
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
    pub fn new(profile: &LocalProfile, _stopped: Arc<AtomicBool>) -> Self {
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
        self.active.lock().is_ok_and(|a| {
            if let Some(a) = &*a {
                a.store(true, Ordering::Release);
                true
            } else {
                false
            }
        })
    }
    pub(crate) fn request_global_stop(&self) {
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
        !self.busy.load(Ordering::Acquire)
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

    /// Runs a single bounded read-only text completion (0 tools, max 1 model request) using the
    /// currently configured built-in Pi LLM. Never mutates user data or executes side effects.
    pub fn complete_text_readonly(
        &self,
        prompt: &str,
        timeout: std::time::Duration,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        let runtime = self.runtime().map_err(|_| "模型运行时未就绪".to_owned())?;
        let store = self.store().map_err(|_| "模型配置不可用".to_owned())?;
        let snap = store.snapshot().map_err(|_| "无法读取模型配置".to_owned())?;
        if snap.choice.is_none() {
            return Err("尚未配置深度梳理模型".to_owned());
        }
        let started = Instant::now();
        let is_cancelled = || cancel.load(Ordering::Acquire) || started.elapsed() >= timeout;
        let session = RunId::new();
        let mut process = PiProcess::open(
            &runtime,
            store,
            snap.revision,
            session,
            &json!([]),
            &is_cancelled,
        )
        .map_err(|e| format!("无法启动只读模型会话：{e}"))?;
        if let Some(handler) = self.oauth_refresh_handler() {
            process.set_oauth_refresh_handler(handler);
        }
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
        let broker = Arc::new(
            ToolBroker::new(vec![deny_tool], Arc::new(|| None))
                .map_err(|_| "无法初始化只读工具护栏".to_owned())?,
        );
        let run = RunId::new();
        let now_fn = || chrono::Utc::now().timestamp_millis().max(0) as u64;
        let model_calls = std::sync::atomic::AtomicU32::new(0);
        let admit_model = |_: &memoweave_agent_host::pi_process::ModelAdmission| {
            !is_cancelled() && model_calls.fetch_add(1, Ordering::AcqRel) == 0
        };
        let mut out = String::new();
        let res = process
            .run_with_budget(
                run,
                prompt,
                &broker,
                &now_fn,
                &is_cancelled,
                &admit_model,
                &|_| false,
                &mut |upd| {
                    if let PiUpdate::Text(delta) = upd {
                        out.push_str(&delta);
                    }
                },
                PiRunBudget::Standard,
            )
            .map_err(|e| format!("深度模型推理失败：{e}"))?;
        if res.outcome != PiOutcome::Completed || out.trim().is_empty() {
            return Err("深度模型未返回有效输出".to_owned());
        }
        Ok(out)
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
}
