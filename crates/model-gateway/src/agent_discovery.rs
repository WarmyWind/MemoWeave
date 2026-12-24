//! Content-free installed Agent metadata. No turn, credentials or tool capability is inferred.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentModelOption {
    pub provider: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalAgent {
    pub id: String,
    pub label: String,
    pub installed: bool,
    pub executable: Option<String>,
    pub executable_sha256: Option<String>,
    pub version: Option<String>,
    pub configuration: String,
    pub protocol: String,
    pub readonly_query: bool,
    pub execution_modes: Vec<String>,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_sha256: Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub configuration_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_models: Vec<AgentModelOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reauth_command: Option<String>,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forged_execution_or_model_send_is_not_discovery_metadata() {
        let base = AgentDiscovery {
            schema_version: 1,
            model_send: false,
            elapsed_ms: 0,
            agents: ["codex", "agy", "pi", "hermes", "claude", "dsh", "opencode"]
                .map(|id| ExternalAgent {
                    id: id.into(),
                    label: id.into(),
                    installed: false,
                    executable: None,
                    executable_sha256: None,
                    version: None,
                    configuration: "unknown".into(),
                    protocol: "unverified".into(),
                    readonly_query: false,
                    execution_modes: vec![],
                    code: "not_installed".into(),
                    provider: None,
                    model: None,
                    protocol_sha256: None,
                    configuration_sha256: None,
                    available_models: vec![],
                    auth_status: None,
                    auth_hint: None,
                    reauth_command: None,
                })
                .to_vec(),
        };
        base.validate().unwrap();
        let mut forged = base.clone();
        forged.model_send = true;
        assert!(forged.validate().is_err());
        let mut forged = base.clone();
        forged.agents[4].readonly_query = true;
        assert!(forged.validate().is_err());
        let mut forged = base.clone();
        forged.agents[0].execution_modes.push("full_access".into());
        assert!(forged.validate().is_err());
        let mut forged = base;
        forged.agents.swap(0, 1);
        assert!(forged.validate().is_err());
    }
    #[test]
    fn modified_probe_is_rejected_before_any_process_launch() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("workers/execution");
        std::fs::create_dir_all(&folder).unwrap();
        for (file, bytes) in [
            (
                "discover.py",
                include_bytes!("../../../workers/execution/discover.py").as_slice(),
            ),
            (
                "codex_appserver.py",
                include_bytes!("../../../workers/execution/codex_appserver.py").as_slice(),
            ),
            (
                "agy_acp.py",
                include_bytes!("../../../workers/execution/agy_acp.py").as_slice(),
            ),
            (
                "pi_rpc.py",
                include_bytes!("../../../workers/execution/pi_rpc.py").as_slice(),
            ),
            (
                "hermes_cli.py",
                include_bytes!("../../../workers/execution/hermes_cli.py").as_slice(),
            ),
            (
                "process_job.py",
                include_bytes!("../../../workers/execution/process_job.py").as_slice(),
            ),
            (
                "memoweave_mcp.py",
                include_bytes!("../../../workers/execution/memoweave_mcp.py").as_slice(),
            ),
            (
                "pi_memoweave_ext.mjs",
                include_bytes!("../../../workers/execution/pi_memoweave_ext.mjs").as_slice(),
            ),
            (
                "memoweave_kb_cli.py",
                include_bytes!("../../../workers/execution/memoweave_kb_cli.py").as_slice(),
            ),
        ] {
            std::fs::write(folder.join(file), bytes).unwrap();
        }
        let executable = std::env::current_exe().unwrap();
        let client = AgentDiscoveryClient::open(temp.path(), &executable).unwrap();
        assert!(matches!(
            client.scan(&AtomicBool::new(true)),
            Err(DiscoveryError::Cancelled)
        ));
        std::fs::write(folder.join("discover.py"), "tampered").unwrap();
        assert!(matches!(
            client.scan(&AtomicBool::new(false)),
            Err(DiscoveryError::Unavailable)
        ));
        assert!(AgentDiscoveryClient::open(Path::new("relative"), &executable).is_err());
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentDiscovery {
    pub schema_version: u32,
    pub agents: Vec<ExternalAgent>,
    pub model_send: bool,
    pub elapsed_ms: u64,
}
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    #[error("agent_discovery_unavailable")]
    Unavailable,
    #[error("agent_discovery_cancelled")]
    Cancelled,
    #[error("agent_discovery_timeout")]
    Timeout,
}
fn unavailable() -> DiscoveryError {
    DiscoveryError::Unavailable
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
impl AgentDiscovery {
    fn validate(&self) -> Result<(), DiscoveryError> {
        if self.schema_version != 1
            || self.model_send
            || self.elapsed_ms > 90_000
            || self.agents.len() != 7
        {
            return Err(unavailable());
        }
        for (entry, id) in self
            .agents
            .iter()
            .zip(["codex", "agy", "pi", "hermes", "claude", "dsh", "opencode"])
        {
            if entry.id != id
                || !entry.execution_modes.is_empty()
                || !["unknown", "configured", "missing_authentication"]
                    .contains(&entry.configuration.as_str())
                || !["unverified", "verified_readonly"].contains(&entry.protocol.as_str())
                || ![
                    "not_installed",
                    "adapter_not_verified",
                    "readonly_only",
                    "executable_changed",
                    "missing_authentication",
                    "incompatible_version",
                    "incompatible_schema",
                    "metadata_probe_failed",
                    "native_probe_unavailable",
                ]
                .contains(&entry.code.as_str())
                || entry.label.len() > 64
                || entry.executable.as_ref().is_some_and(|s| {
                    s.len() > 32768 || !Path::new(s).is_absolute() || s.starts_with("\\\\")
                })
                || entry
                    .executable_sha256
                    .as_ref()
                    .is_some_and(|s| !valid_hash(s))
                || entry
                    .protocol_sha256
                    .as_ref()
                    .is_some_and(|s| !valid_hash(s))
                || [&entry.model, &entry.provider, &entry.version]
                    .into_iter()
                    .flatten()
                    .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_control))
                || entry.auth_status.as_deref().is_some_and(|s| {
                    !matches!(s, "ready" | "expired" | "missing" | "unknown")
                })
                || entry.auth_hint.as_deref().is_some_and(|s| {
                    s.len() > 256 || s.chars().any(char::is_control)
                })
                || entry.reauth_command.as_deref().is_some_and(|s| {
                    !matches!(
                        s,
                        "pi auth login google-ai-ultra"
                            | "hermes login"
                            | "codex login"
                            | "agy login"
                    )
                })
                || entry.available_models.len() > 64
                || entry.available_models.iter().any(|m| {
                    m.provider.is_empty()
                        || m.provider.len() > 256
                        || m.provider.chars().any(char::is_control)
                        || m.id.is_empty()
                        || m.id.len() > 256
                        || m.id.chars().any(char::is_control)
                        || m.label
                            .as_deref()
                            .is_some_and(|l| l.len() > 256 || l.chars().any(char::is_control))
                })
                || entry.readonly_query
                    && (!((id == "codex"
                        && entry
                            .version
                            .as_deref()
                            .is_some_and(crate::agent_selection::supported_codex_version))
                        || (id == "agy"
                            && entry
                                .version
                                .as_deref()
                                .is_some_and(crate::agent_selection::supported_agy_version))
                        || (id == "pi"
                            && entry
                                .version
                                .as_deref()
                                .is_some_and(crate::agent_selection::supported_pi_version))
                        || (id == "hermes"
                            && entry
                                .version
                                .as_deref()
                                .is_some_and(crate::agent_selection::supported_hermes_version)))
                        || !entry.installed
                        || entry.configuration != "configured"
                        || entry.protocol != "verified_readonly"
                        || entry.executable_sha256.is_none()
                        || entry.protocol_sha256.is_none()
                        || entry.executable.is_none()
                        || entry.provider.is_none()
                        || entry.model.is_none()
                        || entry.code != "readonly_only")
            {
                return Err(unavailable());
            }
        }
        Ok(())
    }
}
pub struct AgentDiscoveryClient {
    root: PathBuf,
    python: PathBuf,
}
impl AgentDiscoveryClient {
    pub fn runtime_paths(&self)->(PathBuf,PathBuf){(self.root.clone(),self.python.clone())}
    pub fn open(root: &Path, python: &Path) -> Result<Self, DiscoveryError> {
        let root = crate::pi_probe::local_path(root).map_err(|_| unavailable())?;
        let python = crate::pi_probe::local_path(python).map_err(|_| unavailable())?;
        if !python.is_file()
            || python
                .extension()
                .is_none_or(|e| !e.eq_ignore_ascii_case("exe"))
        {
            return Err(unavailable());
        }
        // --base-python is an actual interpreter, not a venv redirector whose
        // separate interpreter could survive terminating the owned process.
        if python
            .parent()
            .and_then(Path::parent)
            .is_some_and(|p| p.join("pyvenv.cfg").exists())
        {
            return Err(unavailable());
        }
        let client = Self { root, python };
        client.verify()?;
        Ok(client)
    }
    fn verify(&self) -> Result<(), DiscoveryError> {
        for (file, expected) in [
            (
                "discover.py",
                include_bytes!("../../../workers/execution/discover.py").as_slice(),
            ),
            (
                "codex_appserver.py",
                include_bytes!("../../../workers/execution/codex_appserver.py").as_slice(),
            ),
            (
                "agy_acp.py",
                include_bytes!("../../../workers/execution/agy_acp.py").as_slice(),
            ),
            (
                "pi_rpc.py",
                include_bytes!("../../../workers/execution/pi_rpc.py").as_slice(),
            ),
            (
                "hermes_cli.py",
                include_bytes!("../../../workers/execution/hermes_cli.py").as_slice(),
            ),
            (
                "process_job.py",
                include_bytes!("../../../workers/execution/process_job.py").as_slice(),
            ),
            (
                "memoweave_mcp.py",
                include_bytes!("../../../workers/execution/memoweave_mcp.py").as_slice(),
            ),
            (
                "pi_memoweave_ext.mjs",
                include_bytes!("../../../workers/execution/pi_memoweave_ext.mjs").as_slice(),
            ),
            (
                "memoweave_kb_cli.py",
                include_bytes!("../../../workers/execution/memoweave_kb_cli.py").as_slice(),
            ),
        ] {
            let raw = std::fs::read(self.root.join("workers/execution").join(file))
                .map_err(|_| unavailable())?;
            if hash(&raw) != hash(expected) {
                return Err(unavailable());
            }
        }
        Ok(())
    }
    pub fn scan(&self, cancel: &AtomicBool) -> Result<AgentDiscovery, DiscoveryError> {
        let result: AgentDiscovery = serde_json::from_slice(&self.run(&[], cancel)?)
            .map_err(|_| unavailable())?;
        result.validate()?;
        Ok(result)
    }
    fn run(&self, arguments: &[&str], cancel: &AtomicBool) -> Result<Vec<u8>, DiscoveryError> {
        self.verify()?;
        if cancel.load(Ordering::Acquire) {
            return Err(DiscoveryError::Cancelled);
        }
        let mut command = Command::new(&self.python);
        command
            .args(["-B", "-X", "utf8", "-u"])
            .arg(self.root.join("workers/execution/discover.py"))
            .args(arguments)
            .current_dir(self.root.join("workers/execution"))
            .env_clear()
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut extra_keys = codex_provider_env_keys();
        extra_keys.sort_unstable();
        extra_keys.dedup();
        for (key, value) in std::env::vars_os() {
            let allowed_base = [
                "SYSTEMROOT",
                "WINDIR",
                "PATH",
                "PATHEXT",
                "USERPROFILE",
                "HOMEDRIVE",
                "HOMEPATH",
                "LOCALAPPDATA",
                "APPDATA",
                "TEMP",
                "TMP",
                "CODEX_HOME",
                "OPENAI_API_KEY",
                "CODEX_API_KEY",
                "OPENAI_BASE_URL",
                "GEMINI_API_KEY",
                "GOOGLE_API_KEY",
                "GOOGLE_CLOUD_PROJECT",
                "GOOGLE_APPLICATION_CREDENTIALS",
                "AGY_HOME",
                "HERMES_HOME",
                "PI_CODING_AGENT_DIR",
                "PI_TELEMETRY",
                "PI_OFFLINE",
                "MEMOWEAVE_NODE_EXE",
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "NO_PROXY",
                "ALL_PROXY",
            ]
            .iter()
            .any(|k| key.eq_ignore_ascii_case(k));
            if allowed_base
                || extra_keys
                    .iter()
                    .any(|k| key.eq_ignore_ascii_case(k.as_str()))
            {
                command.env(key, value);
            }
        }
        if std::env::var_os("MEMOWEAVE_NODE_EXE").is_none()
            && let Some(node) = bundled_node_exe(&self.root)
        {
            command.env("MEMOWEAVE_NODE_EXE", node);
        }
        let mut child = command.spawn().map_err(|_| unavailable())?;
        let output = child.stdout.take().ok_or_else(unavailable)?;
        let reader = std::thread::spawn(move || {
            let mut bytes = vec![];
            let status = output.take(65537).read_to_end(&mut bytes);
            (status, bytes)
        });
        let start = Instant::now();
        let outcome = loop {
            let stop = if cancel.load(Ordering::Acquire) {
                Some(DiscoveryError::Cancelled)
            } else if start.elapsed() > Duration::from_secs(75) {
                Some(DiscoveryError::Timeout)
            } else {
                None
            };
            if let Some(error) = stop {
                let _ = child.kill();
                let _ = child.wait();
                break Err(error);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    break if status.success() {
                        Ok(())
                    } else {
                        Err(unavailable())
                    };
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(unavailable());
                }
            }
        };
        let captured = reader.join();
        outcome?;
        let (status, bytes) = captured.map_err(|_| unavailable())?;
        status.map_err(|_| unavailable())?;
        if bytes.len() > 65536 {
            return Err(unavailable());
        }
        Ok(bytes)
    }
}
pub fn bundled_node_exe(root: &Path) -> Option<PathBuf> {
    let mut cands = Vec::with_capacity(6);
    if let Some(p) = std::env::var_os("MEMOWEAVE_NODE_EXE").map(PathBuf::from) {
        cands.push(p);
    }
    if let Some(parent) = root.parent() {
        cands.push(parent.join("pi-runtime").join("node.exe"));
        cands.push(parent.join("pi-runtime").join("node").join("node.exe"));
    }
    cands.push(root.join("pi-runtime").join("node.exe"));
    cands.push(root.join(".tools").join("agent-node").join("node.exe"));
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        cands.push(dir.join("pi-runtime").join("node.exe"));
    }
    cands.into_iter().find_map(|p| {
        let s = p.to_string_lossy();
        let clean = match s.strip_prefix("\\\\?\\") {
            Some(rest) if !rest.to_ascii_uppercase().starts_with("UNC\\") => PathBuf::from(rest),
            _ => p,
        };
        (clean.is_absolute() && !clean.to_string_lossy().starts_with("\\\\") && clean.is_file())
            .then_some(clean)
    })
}
fn valid_env_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
}
fn codex_provider_env_keys() -> Vec<String> {
    let Some(home) = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(|p| PathBuf::from(p).join(".codex"))
    }) else {
        return vec![];
    };
    if !home.is_absolute() || home.to_string_lossy().starts_with("\\\\") {
        return vec![];
    }
    let cfg = home.join("config.toml");
    let Ok(meta) = std::fs::symlink_metadata(&cfg) else {
        return vec![];
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 256 << 10 {
        return vec![];
    }
    let Ok(text) = std::fs::read_to_string(&cfg) else {
        return vec![];
    };
    let Ok(value) = toml::from_str::<toml::Value>(&text) else {
        return vec![];
    };
    let mut keys = vec![];
    if let Some(providers) = value.get("model_providers").and_then(toml::Value::as_table) {
        for entry in providers.values().filter_map(toml::Value::as_table) {
            if let Some(k) = entry.get("env_key").and_then(toml::Value::as_str)
                && valid_env_name(k)
            {
                keys.push(k.to_string());
            }
            if let Some(headers) = entry
                .get("env_http_headers")
                .and_then(toml::Value::as_table)
            {
                for hv in headers.values().filter_map(toml::Value::as_str) {
                    if valid_env_name(hv) {
                        keys.push(hv.to_string());
                    }
                }
            }
        }
    }
    keys
}
