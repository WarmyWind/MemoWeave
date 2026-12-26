//! Explicit metadata scans remain separate from choosing or enabling an Agent.
use memoweave_desktop::{DesktopView, UiError, error};
use memoweave_model_gateway::agent_discovery::*;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct DesktopDiscovery {
    client: Mutex<Option<Arc<AgentDiscoveryClient>>>,
    latest: Mutex<Option<AgentDiscovery>>,
    storage: Option<memoweave_storage::ProtectedDocument>,
    active: Mutex<Option<Arc<AtomicBool>>>,
    runtime_auth_overrides: Mutex<std::collections::BTreeMap<String, (String, String)>>,
}
pub(crate) fn reauth_command_for(harness_id: &str) -> Option<&'static str> {
    match harness_id {
        "pi" => Some("pi auth login google-ai-ultra"),
        "hermes" => Some("hermes login"),
        "codex" => Some("codex login"),
        "agy" => Some("agy login"),
        _ => None,
    }
}
pub(crate) fn classify_runtime_auth_failure(
    harness_id: &str,
    code: Option<&str>,
    detail: Option<&str>,
) -> Option<(&'static str, String)> {
    let low_code = code.unwrap_or("").to_ascii_lowercase();
    let low_detail = detail.unwrap_or("").to_ascii_lowercase();
    let is_auth = matches!(
        low_code.as_str(),
        "missing_authentication" | "auth_expired" | "auth_failed" | "unauthorized"
    ) || [
        "invalid_grant",
        "invalid_state",
        "token expired",
        "token_expired",
        "auth expired",
        "oauth",
        "re-authenticate",
        "unauthorized",
        "not authenticated",
        "login required",
        "run /login",
        "sign-in is no longer valid",
        "authentication failed",
        "invalid refresh token",
    ]
    .iter()
    .any(|k| low_detail.contains(k));
    if !is_auth {
        return None;
    }
    let label = match harness_id {
        "pi" => "Google AI Ultra (Pi)",
        "hermes" => "Hermes Agent",
        "codex" => "Codex",
        "agy" => "Antigravity (AGY)",
        _ => "外部代理",
    };
    Some((
        "expired",
        format!("{label} 授权已过期或失效，请重新登录后点击重新检测。"),
    ))
}
fn failed() -> UiError {
    error(
        "agent_discovery_unavailable",
        "代理检测组件未能验证，请核对本机安装。",
    )
}
impl DesktopDiscovery {
    pub(crate) fn client(&self) -> Result<Arc<AgentDiscoveryClient>, UiError> {
        self.client.lock().map_err(|_| failed())?.clone().ok_or_else(failed)
    }
    pub fn models_for_harness(&self, harness_id: &str) -> Vec<AgentModelOption> {
        self.latest
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .and_then(|s| s.agents.into_iter().find(|a| a.id == harness_id))
            .map(|a| a.available_models)
            .unwrap_or_default()
    }
    pub fn runtime_paths(&self)->Result<(std::path::PathBuf,std::path::PathBuf),UiError>{
        let client=self.client.lock().map_err(|_|failed())?.clone().ok_or_else(failed)?;
        Ok(client.runtime_paths())
    }
    pub fn external_candidate(&self,harness_id:&str,digest:&str)->Result<memoweave_model_gateway::agent_selection::CodexBinding,UiError>{
        let snapshot=self.latest.lock().map_err(|_|failed())?.clone().ok_or_else(failed)?;
        let c=snapshot.agents.into_iter().find(|c|c.id==harness_id&&c.readonly_query&&c.executable_sha256.as_deref()==Some(digest)).ok_or_else(failed)?;
        let binding=memoweave_model_gateway::agent_selection::CodexBinding{executable:c.executable.ok_or_else(failed)?,executable_sha256:c.executable_sha256.ok_or_else(failed)?,harness_version:c.version.ok_or_else(failed)?,protocol_sha256:c.protocol_sha256.ok_or_else(failed)?,configuration_sha256:c.configuration_sha256.ok_or_else(failed)?,provider:c.provider.ok_or_else(failed)?,model:c.model.ok_or_else(failed)?,reasoning:None};
        binding.validate_for(harness_id).map_err(|_|failed())?;
        Ok(binding)
    }
    #[allow(dead_code)]
    pub fn codex_candidate(&self,digest:&str)->Result<memoweave_model_gateway::agent_selection::CodexBinding,UiError>{
        self.external_candidate("codex", digest)
    }
    #[allow(dead_code)]
    pub fn agy_candidate(&self,digest:&str)->Result<memoweave_model_gateway::agent_selection::CodexBinding,UiError>{
        self.external_candidate("agy", digest)
    }
    pub fn new() -> Self {
        Self {
            client: Mutex::new(None),
            latest: Mutex::new(None),
            storage: None,
            active: Mutex::new(None),
            runtime_auth_overrides: Mutex::new(Default::default()),
        }
    }
    pub fn with_profile(profile: &crate::profile::LocalProfile) -> Self {
        let storage = profile
            .protected_document("external-agents-scan.aead", "MDL-EXT-SCAN-v1")
            .ok();
        let persisted = storage
            .as_ref()
            .and_then(|doc| doc.read().ok().flatten())
            .and_then(|bytes| serde_json::from_slice::<AgentDiscovery>(&bytes).ok())
            .map(|mut snap| {
                // Only keep previously detected executables that still exist on disk.
                for agent in &mut snap.agents {
                    if let Some(exe) = &agent.executable
                        && !Path::new(exe).exists()
                    {
                        agent.installed = false;
                        agent.readonly_query = false;
                        agent.executable = None;
                    }
                }
                snap
            });
        Self {
            client: Mutex::new(None),
            latest: Mutex::new(persisted),
            storage,
            active: Mutex::new(None),
            runtime_auth_overrides: Mutex::new(Default::default()),
        }
    }
    pub(crate) fn mark_runtime_auth_failure(
        &self,
        harness_id: &str,
        code: Option<&str>,
        detail: Option<&str>,
    ) -> bool {
        let Some((status, hint)) = classify_runtime_auth_failure(harness_id, code, detail) else {
            return false;
        };
        let Ok(mut map) = self.runtime_auth_overrides.lock() else {
            return false;
        };
        let next = (status.to_owned(), hint);
        if map.get(harness_id) == Some(&next) {
            return false;
        }
        map.insert(harness_id.to_owned(), next);
        true
    }
    pub(crate) fn clear_runtime_auth_override(&self, harness_id: &str) -> bool {
        self.runtime_auth_overrides
            .lock()
            .ok()
            .and_then(|mut map| map.remove(harness_id))
            .is_some()
    }
    pub(crate) fn auth_state_for(
        &self,
        harness_id: &str,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let cmd = reauth_command_for(harness_id).map(str::to_owned);
        if let Ok(map) = self.runtime_auth_overrides.lock()
            && let Some((status, hint)) = map.get(harness_id)
        {
            return (Some(status.clone()), Some(hint.clone()), cmd);
        }
        if let Ok(snap) = self.latest.lock()
            && let Some(agent) = snap
                .as_ref()
                .and_then(|s| s.agents.iter().find(|a| a.id == harness_id))
        {
            return (
                agent.auth_status.clone(),
                agent.auth_hint.clone(),
                agent.reauth_command.clone().or(cmd),
            );
        }
        (None, None, cmd)
    }
    pub fn configure(&self, root: &Path, python: &Path) -> Result<(), UiError> {
        let client = AgentDiscoveryClient::open(root, python).map_err(|_| failed())?;
        *self.client.lock().map_err(|_| failed())? = Some(Arc::new(client));
        Ok(())
    }
    pub fn view(&self) -> Result<DesktopView, UiError> {
        let mut snapshot = self.latest.lock().map_err(|_| failed())?.clone();
        if let Some(snap) = &mut snapshot {
            let overrides = self
                .runtime_auth_overrides
                .lock()
                .map(|m| m.clone())
                .unwrap_or_default();
            for agent in &mut snap.agents {
                if agent.reauth_command.is_none() {
                    agent.reauth_command = reauth_command_for(&agent.id).map(str::to_owned);
                }
                if let Some((status, hint)) = overrides.get(&agent.id) {
                    agent.auth_status = Some(status.clone());
                    agent.auth_hint = Some(hint.clone());
                }
            }
        }
        Ok(DesktopView::ExternalAgents {
            runtime_ready: self.client.lock().map_err(|_| failed())?.is_some(),
            scanning: self.active.lock().map_err(|_| failed())?.is_some(),
            snapshot,
        })
    }
    pub fn scan(&self) -> Result<DesktopView, UiError> {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut active = self.active.lock().map_err(|_| failed())?;
            if active.is_some() {
                return Err(error("agent_scan_busy", "代理检测仍在收尾，请稍后重试。"));
            }
            *active = Some(cancel.clone());
        }
        struct Reset<'a>(&'a Mutex<Option<Arc<AtomicBool>>>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                if let Ok(mut active) = self.0.lock() {
                    *active = None
                }
            }
        }
        let _reset = Reset(&self.active);
        let client = self.client()?;
        let result = client.scan(&cancel).map_err(|e| match e {
            DiscoveryError::Cancelled => error("agent_scan_cancelled", "已停止本次代理检测。"),
            DiscoveryError::Timeout => {
                error("agent_scan_timeout", "本次代理检测超时，已结束探针进程。")
            }
            _ => failed(),
        })?;
        if let Some(doc) = &self.storage
            && let Ok(bytes) = serde_json::to_vec(&result)
        {
            let _ = doc.write(&bytes);
        }
        if let Ok(mut overrides) = self.runtime_auth_overrides.lock() {
            overrides.clear();
        }
        *self.latest.lock().map_err(|_| failed())? = Some(result);
        drop(_reset);
        self.view()
    }
    pub fn cancel(&self) -> bool {
        self.active.lock().is_ok_and(|a| {
            if let Some(flag) = &*a {
                flag.store(true, Ordering::Release);
                true
            } else {
                false
            }
        })
    }
}
