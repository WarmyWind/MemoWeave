//! Native-only backend configuration. Handshake performs no model turn.
use crate::codex_dispatch::{CodexTransport, QUESTION_TEMPLATE};
use crate::profile::LocalProfile;
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_execution::{
    AGY_BACKEND_ID, BackendDescriptor, CODEX_BACKEND_ID, CodexBridge, CodexBridgeConfig,
    HERMES_BACKEND_ID, PI_BACKEND_ID,
};
use memoweave_model_gateway::{budget::*, egress::*, *};
use memoweave_policy::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
pub(crate) const ACCOUNT: &str = "root-codex-question-v1";
pub(crate) const AGY_ACCOUNT: &str = "root-harness-agy-v1";
pub(crate) const PI_ACCOUNT: &str = "root-harness-pi-v1";
pub(crate) const HERMES_ACCOUNT: &str = "root-harness-hermes-v1";
pub(crate) const LIMIT: u64 = 1_000_000;
pub(crate) const ALL_EXTERNAL_HARNESSES: [&str; 4] = ["codex", "agy", "pi", "hermes"];
pub(crate) fn budget_account_for_harness(
    harness_id: &str,
) -> Result<(&'static str, &'static str), UiError> {
    match harness_id {
        "codex" => Ok(("codex", ACCOUNT)),
        "agy" => Ok(("agy", AGY_ACCOUNT)),
        "pi" => Ok(("pi", PI_ACCOUNT)),
        "hermes" => Ok(("hermes", HERMES_ACCOUNT)),
        _ => Err(error(
            "invalid_harness_id",
            "仅支持为外部代理（codex / agy / pi / hermes）配置本机调用额度。",
        )),
    }
}
pub(crate) fn agent_resource() -> Resource {
    Resource {
        channel: Channel::Agent,
        id: "root-installed-codex-question-v1".into(),
    }
}
pub(crate) fn question_resource() -> Resource {
    Resource {
        channel: Channel::TextInput,
        id: "root-explicit-question-v1".into(),
    }
}
pub(crate) fn allowed(profile: &LocalProfile, provider: &str) -> bool {
    let Ok(stamp) = profile.policy().cache_stamp() else {
        return false;
    };
    [
        ScopeQuery {
            stage: Stage::ExternalExecute,
            resource: agent_resource(),
            purpose: "work_question".into(),
            use_scope: UseScope::LongTerm,
            route: DataRoute::External {
                provider_id: provider.into(),
            },
            epochs: stamp.epochs.clone(),
        },
        ScopeQuery {
            stage: Stage::QueryDisplay,
            resource: question_resource(),
            purpose: "work_question".into(),
            use_scope: UseScope::LongTerm,
            route: DataRoute::External {
                provider_id: provider.into(),
            },
            epochs: stamp.epochs.clone(),
        },
    ]
    .iter()
    .all(|q| {
        profile
            .policy()
            .decide(q, chrono::Utc::now())
            .is_ok_and(|d| d.allowed)
    }) && profile.policy().cache_is_current(&stamp)
}
fn unavailable() -> UiError {
    error(
        "agent_runtime_unavailable",
        "本地外部代理或词表组件未能验证，请检查安装与登录。",
    )
}
fn normalize_harness(harness_id: &str) -> Result<(&'static str, &'static str), UiError> {
    match harness_id {
        "codex" => Ok(("codex", CODEX_BACKEND_ID)),
        "agy" => Ok(("agy", AGY_BACKEND_ID)),
        "pi" => Ok(("pi", PI_BACKEND_ID)),
        "hermes" => Ok(("hermes", HERMES_BACKEND_ID)),
        _ => Err(unavailable()),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handshake {
    schema_version: u32,
    backend: Option<BackendDescriptor>,
    configuration_sha256: Option<String>,
    code: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    model_send: bool,
    executable: Option<ExecutableBinding>,
    #[serde(default)]
    available_models: Vec<memoweave_model_gateway::agent_discovery::AgentModelOption>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutableBinding {
    executable: String,
    executable_sha256: String,
}
pub(crate) struct DesktopAgent {
    pub harness_id: &'static str,
    pub budget_account: &'static str,
    pub transport: Arc<CodexTransport>,
    pub ledger: Arc<BudgetLedger>,
    pub gateway: Arc<EgressGateway>,
    pub local_meter: Arc<LocalProvider>,
    pub backend: BackendDescriptor,
    pub binding: memoweave_model_gateway::agent_selection::CodexBinding,
    pub available_models: Vec<memoweave_model_gateway::agent_discovery::AgentModelOption>,
    sweep: Option<ChatSweep>,
}
struct ChatSweep {
    signal: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Drop for ChatSweep {
    fn drop(&mut self) {
        if let Ok(mut stop) = self.signal.0.lock() {
            *stop = true;
            self.signal.1.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn handshake(
    root: &Path,
    python: &Path,
    harness_id: &str,
    binding: Option<&memoweave_model_gateway::agent_selection::CodexBinding>,
) -> Result<Handshake, UiError> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(python);
    cmd.args(["-B", "-X", "utf8", "-u"])
        .arg(root.join("workers/execution/handshake.py"))
        .current_dir(root.join("workers/execution"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if harness_id == "pi"
        && std::env::var_os("MEMOWEAVE_NODE_EXE").is_none()
        && let Some(node) = memoweave_model_gateway::agent_discovery::bundled_node_exe(root)
    {
        cmd.env("MEMOWEAVE_NODE_EXE", node);
    }
    let mut child = cmd.spawn().map_err(|_| unavailable())?;
    let mut payload = if let Some(binding) = binding {
        serde_json::json!({
            "harness": harness_id,
            "executable": binding.executable,
            "executable_sha256": binding.executable_sha256
        })
    } else {
        serde_json::json!({ "harness": harness_id })
    };
    if let Some(binding) = binding
        && matches!(harness_id, "pi" | "hermes")
    {
        if !binding.provider.is_empty() {
            payload["provider"] = serde_json::json!(binding.provider);
        }
        if !binding.model.is_empty() {
            payload["model"] = serde_json::json!(binding.model);
        }
        if let Some(r) = binding.reasoning.as_deref().filter(|s| !s.is_empty()) {
            let key = if harness_id == "pi" { "thinking" } else { "reasoning" };
            payload[key] = serde_json::json!(r);
        }
    }
    let mut pipe = child.stdin.take().ok_or_else(unavailable)?;
    let raw = serde_json::to_vec(&payload).map_err(|_| unavailable())?;
    if pipe
        .write_all(&raw)
        .and_then(|_| pipe.write_all(b"\n"))
        .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(unavailable());
    }
    drop(pipe);
    let output = child.stdout.take().ok_or_else(unavailable)?;
    let reader = std::thread::spawn(move || {
        let mut bytes = vec![];
        output.take(65537).read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(120);
    let success = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
    if !success || bytes.len() > 65536 {
        return Err(error("agent_handshake_process_failed","代理校验进程未能正常完成，请核对本机组件。"));
    }
    let result: Handshake = serde_json::from_slice(&bytes).map_err(|_| error("agent_handshake_invalid","代理校验回执无法识别，请核对组件版本。"))?;
    if result.schema_version != 1 || result.model_send || result.code.is_some() {
        eprintln!(
            "memoweave: handshake rejected harness={} code={:?} detail={:?}",
            harness_id, result.code, result.detail
        );
        return Err(error("agent_handshake_rejected","代理协议或登录状态未能验证，请重新检测代理。"));
    }
    Ok(result)
}
impl DesktopAgent {
    pub fn verify_binding(
        root: &Path,
        python: &Path,
        harness_id: &str,
        expected: &memoweave_model_gateway::agent_selection::CodexBinding,
    ) -> Result<(), UiError> {
        let (harness, expected_backend) = normalize_harness(harness_id)?;
        let h = handshake(root, python, harness, Some(expected))?;
        let backend = h.backend.ok_or_else(unavailable)?;
        backend.validate().map_err(|_| unavailable())?;
        if backend.backend_id != expected_backend {
            return Err(unavailable());
        }
        let exe = h.executable.ok_or_else(unavailable)?;
        if exe.executable != expected.executable
            || exe.executable_sha256 != expected.executable_sha256
            || backend.harness_version != expected.harness_version
            || backend.protocol_sha256 != expected.protocol_sha256
            || backend.model_provider != expected.provider
            || backend.model != expected.model
            || h.configuration_sha256.as_ref() != Some(&expected.configuration_sha256)
        {
            return Err(error(
                "agent_binding_changed",
                "代理程序或模型配置已变化，请重新检测并选择。",
            ));
        }
        Ok(())
    }
    pub fn open(
        profile: &Arc<LocalProfile>,
        sources: Arc<memoweave_ingestion::SourceStore>,
        root: &Path,
        python: PathBuf,
    ) -> Result<Self, UiError> {
        Self::open_bound_harness(profile, sources, root, python, "codex", None)
    }
    #[allow(dead_code)]
    pub fn open_bound(
        profile: &Arc<LocalProfile>,
        sources: Arc<memoweave_ingestion::SourceStore>,
        root: &Path,
        python: PathBuf,
        expected: Option<&memoweave_model_gateway::agent_selection::CodexBinding>,
    ) -> Result<Self, UiError> {
        Self::open_bound_harness(profile, sources, root, python, "codex", expected)
    }
    pub fn open_bound_harness(
        profile: &Arc<LocalProfile>,
        sources: Arc<memoweave_ingestion::SourceStore>,
        root: &Path,
        python: PathBuf,
        harness_id: &str,
        expected: Option<&memoweave_model_gateway::agent_selection::CodexBinding>,
    ) -> Result<Self, UiError> {
        Self::open_bound_harness_opts(profile, sources, root, python, harness_id, expected, false)
    }
    pub fn open_bound_harness_opts(
        profile: &Arc<LocalProfile>,
        sources: Arc<memoweave_ingestion::SourceStore>,
        root: &Path,
        python: PathBuf,
        harness_id: &str,
        expected: Option<&memoweave_model_gateway::agent_selection::CodexBinding>,
        allow_recomputed_config: bool,
    ) -> Result<Self, UiError> {
        let (harness, expected_backend) = normalize_harness(harness_id)?;
        if !root.is_absolute() || !python.is_absolute() {
            return Err(unavailable());
        }
        let root = root.canonicalize().map_err(|_| unavailable())?;
        let python = python.canonicalize().map_err(|_| unavailable())?;
        let handshake = handshake(&root, &python, harness, expected)?;
        let backend = handshake.backend.ok_or_else(unavailable)?;
        backend
            .validate()
            .map_err(|_| error("agent_backend_rejected", "该代理的只读执行能力未通过核对。"))?;
        if backend.backend_id != expected_backend {
            return Err(error("agent_backend_rejected", "该代理后端标识与预期不匹配。"));
        }
        let executable = handshake.executable.ok_or_else(unavailable)?;
        let is_tunable = matches!(harness, "pi" | "hermes");
        let binding = memoweave_model_gateway::agent_selection::CodexBinding {
            executable: executable.executable,
            executable_sha256: executable.executable_sha256,
            harness_version: backend.harness_version.clone(),
            protocol_sha256: backend.protocol_sha256.clone(),
            configuration_sha256: handshake.configuration_sha256.ok_or_else(unavailable)?,
            provider: backend.model_provider.clone(),
            model: backend.model.clone(),
            reasoning: if is_tunable {
                expected.and_then(|e| e.reasoning.clone())
            } else {
                None
            },
        };
        binding.validate_for(harness).map_err(|_| unavailable())?;
        if let Some(e) = expected
            && e != &binding
        {
            let same_core = e.executable == binding.executable
                && e.executable_sha256 == binding.executable_sha256
                && e.harness_version == binding.harness_version
                && e.protocol_sha256 == binding.protocol_sha256
                && e.provider == binding.provider
                && e.model == binding.model
                && e.reasoning == binding.reasoning;
            let allowed_recompute = allow_recomputed_config && is_tunable && same_core;
            let only_legacy_agy_cfg_hash = harness == "agy"
                && same_core
                && is_legacy_agy_configuration_sha256(
                    &binding.provider,
                    &binding.model,
                    &e.configuration_sha256,
                );
            if !allowed_recompute && !only_legacy_agy_cfg_hash {
                eprintln!(
                    "memoweave: agent_binding_changed harness={} diff(exe={},exe_sha={},ver={},proto={},cfg={},prov={},model={})",
                    harness,
                    e.executable != binding.executable,
                    e.executable_sha256 != binding.executable_sha256,
                    e.harness_version != binding.harness_version,
                    e.protocol_sha256 != binding.protocol_sha256,
                    e.configuration_sha256 != binding.configuration_sha256,
                    e.provider != binding.provider,
                    e.model != binding.model,
                );
                return Err(error(
                    "agent_binding_changed",
                    "代理程序或模型配置已变化，请重新检测并选择。",
                ));
            }
        }
        let local_meter = Arc::new(LocalProvider::open(token_meter_config(&root, python.clone()))
            .map_err(|_| error("agent_token_meter_unavailable","外部代理问答的本地词表组件未就绪，请核对本机模型组件。"))?);
        let is_deep = matches!(binding.reasoning.as_deref(), Some("xhigh" | "max" | "ultra"));
        let timeout = if is_tunable && is_deep {
            Duration::from_secs(360)
        } else if is_tunable {
            Duration::from_secs(330)
        } else {
            Duration::from_secs(180)
        };
        let transport = CodexTransport::new(
            CodexBridge::new(CodexBridgeConfig {
                python,
                bridge: root.join("workers/execution/bridge.py"),
                backend: backend.clone(),
                configuration_sha256: binding.configuration_sha256.clone(),
                timeout,
            })
            .and_then(|bridge| {
                bridge.with_executable(&binding.executable, &binding.executable_sha256)
            })
            .and_then(|bridge| {
                if is_tunable {
                    bridge
                        .with_reasoning(binding.reasoning.as_deref())?
                        .with_model_override(Some(&binding.provider), Some(&binding.model))
                } else {
                    Ok(bridge)
                }
            })
            .map_err(|_| unavailable())?,
        );
        let (_, budget_account) = budget_account_for_harness(harness)?;
        let db = profile.storage();
        let ledger = Arc::new(BudgetLedger::new(
            db.module_writer("MDL").map_err(|_| unavailable())?,
            db.read_view(),
        ));
        let gateway = Arc::new(
            EgressGateway::new(
                profile.policy().clone(),
                ledger.clone(),
                transport.verifier(sources),
                EgressConfig {
                    enabled: true,
                    provider_id: backend.model_provider.clone(),
                    agent_resource: agent_resource(),
                    account_id: budget_account.into(),
                    price: Price {
                        version: "token-admission-no-monetary-price-claim-v1".into(),
                        unit: BudgetUnit::Tokens,
                        input_micro_per_million: None,
                        output_micro_per_million: None,
                    },
                    protocol_token_reserve: 8192,
                    instruction_templates: BTreeMap::from([(
                        "work_question".into(),
                        QUESTION_TEMPLATE.into(),
                    )]),
                },
                transport.clone(),
            )
            .map_err(|_| unavailable())?,
        );
        Ok(Self {
            harness_id: harness,
            budget_account,
            transport,
            ledger,
            gateway,
            local_meter,
            backend,
            binding,
            available_models: handshake.available_models.into_iter().take(64).collect(),
            sweep: None,
        })
    }
    #[allow(dead_code)]
    pub fn open_bound_harness_with_retry(
        profile: &Arc<LocalProfile>,
        sources: Arc<memoweave_ingestion::SourceStore>,
        root: &Path,
        python: PathBuf,
        harness_id: &str,
        expected: Option<&memoweave_model_gateway::agent_selection::CodexBinding>,
    ) -> Result<Self, UiError> {
        Self::open_bound_harness_with_retry_opts(
            profile, sources, root, python, harness_id, expected, false,
        )
    }
    pub fn open_bound_harness_with_retry_opts(
        profile: &Arc<LocalProfile>,
        sources: Arc<memoweave_ingestion::SourceStore>,
        root: &Path,
        python: PathBuf,
        harness_id: &str,
        expected: Option<&memoweave_model_gateway::agent_selection::CodexBinding>,
        allow_recomputed_config: bool,
    ) -> Result<Self, UiError> {
        let mut last_err = None;
        for delay_ms in [0u64, 350u64] {
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            match Self::open_bound_harness_opts(
                profile,
                sources.clone(),
                root,
                python.clone(),
                harness_id,
                expected,
                allow_recomputed_config,
            ) {
                Ok(runtime) => return Ok(runtime),
                Err(err) => {
                    let retryable = matches!(
                        err.code.as_str(),
                        "agent_handshake_rejected" | "agent_handshake_process_failed"
                    );
                    last_err = Some(err);
                    if !retryable {
                        break;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(unavailable))
    }
    pub fn initialize_budget(&self, epochs: Epochs) -> Result<(), UiError> {
        self.ledger
            .ensure_configured(self.budget_account, BudgetUnit::Tokens, LIMIT, epochs)
            .map_err(|_| unavailable())
    }
    pub fn start_sweep(&mut self, chat: &Arc<crate::chat::RootChatService>) -> Result<(), UiError> {
        let chat = Arc::downgrade(chat);
        let signal = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let stop = signal.clone();
        let worker = std::thread::Builder::new()
            .name("question-expiry".into())
            .spawn(move || {
                loop {
                    let Ok(stopped) = stop.0.lock() else { break };
                    if *stopped {
                        break;
                    }
                    let Ok((stopped, _)) = stop.1.wait_timeout(stopped, Duration::from_millis(500))
                    else {
                        break;
                    };
                    if *stopped {
                        break;
                    }
                    drop(stopped);
                    let Some(chat) = chat.upgrade() else { break };
                    let _ = chat.sweep();
                }
            })
            .map_err(|_| unavailable())?;
        self.sweep = Some(ChatSweep {
            signal,
            worker: Some(worker),
        });
        Ok(())
    }
}

fn legacy_agy_configuration_sha256(
    provider: &str,
    model: &str,
    modes: &[&str],
    routing_env: &BTreeMap<String, String>,
) -> Option<String> {
    let payload = serde_json::json!({
        "model": model,
        "modes": modes,
        "provider": provider,
        "routing_environment": routing_env,
    });
    let raw = serde_json::to_vec(&payload).ok()?;
    Some(format!("{:x}", Sha256::digest(&raw)))
}

fn current_agy_routing_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for (k, v) in std::env::vars() {
        if [
            "HTTP_PROXY",
            "HTTPS_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "GOOGLE_CLOUD_PROJECT",
        ]
        .iter()
        .any(|allowed| k.eq_ignore_ascii_case(allowed))
        {
            env.insert(k, v);
        }
    }
    env
}

fn is_legacy_agy_configuration_sha256(provider: &str, model: &str, expected_sha256: &str) -> bool {
    let routing_env = current_agy_routing_env();
    const LEGACY_MODE_SETS: &[&[&str]] = &[
        &["accept-edits", "auto", "default", "plan"],
        &["accept-edits", "default", "plan"],
    ];
    LEGACY_MODE_SETS.iter().any(|modes| {
        legacy_agy_configuration_sha256(provider, model, modes, &routing_env)
            .as_deref()
            == Some(expected_sha256)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_agy_configuration_hashes_match_v0_1_16_digests() {
        let empty = BTreeMap::new();
        assert_eq!(
            legacy_agy_configuration_sha256(
                "antigravity",
                "gemini-4-neon-high",
                &["accept-edits", "auto", "default", "plan"],
                &empty,
            )
            .as_deref(),
            Some("bb96a8197edf20dc96e2f8c36d0ef4f14ad190d0fc7ce2def626349fb5a9a34e")
        );
        let h2 = legacy_agy_configuration_sha256(
            "antigravity",
            "gemini-4-neon-high",
            &["accept-edits", "default", "plan"],
            &empty,
        )
        .unwrap();
        assert!(h2.starts_with("8b8687d5a1c2"));
        let mut with_proxy = BTreeMap::new();
        with_proxy.insert("HTTP_PROXY".into(), "http://127.0.0.1:7890".into());
        with_proxy.insert("HTTPS_PROXY".into(), "http://127.0.0.1:7890".into());
        assert_eq!(
            legacy_agy_configuration_sha256(
                "antigravity",
                "gemini-4-neon-high",
                &["accept-edits", "auto", "default", "plan"],
                &with_proxy,
            )
            .as_deref(),
            Some("10016ec6ddc5abd7cdbcdf4d05b2788ff523a218f00bc73116422ee1d52ea844")
        );
    }
}
