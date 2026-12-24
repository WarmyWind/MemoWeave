//! Native owned one-shot Pi connection probe and metadata helpers. Secrets travel only on stdin.
use crate::llm_settings::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub const PI_VERSION: &str = "1.10.0";
const PROBE_TIMEOUT_SECS: u64 = 30;
const PROBE_MAX_STDOUT: usize = 16_384;
const CATALOG_MAX_STDOUT: usize = 16 * 1024 * 1024;
const DETECT_MAX_STDOUT: usize = 1024 * 1024;
const IMPORT_MAX_STDOUT: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LlmProbeResult {
    pub schema_version: u32,
    pub state: ProbeState,
    pub code: Option<ProbeCode>,
    pub requests: Option<u32>,
    pub pi_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, rename = "modelId", alias = "model_id", skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, rename = "resolvedApi", alias = "resolved_api", skip_serializing_if = "Option::is_none")]
    pub resolved_api: Option<String>,
    #[serde(default, rename = "supportsImage", alias = "supports_image", skip_serializing_if = "Option::is_none")]
    pub supports_image: Option<bool>,
    #[serde(default, rename = "latencyMs", alias = "latency_ms", skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(default, rename = "replyPreview", alias = "reply_preview", skip_serializing_if = "Option::is_none")]
    pub reply_preview: Option<String>,
    #[serde(default, rename = "requiresClientCredentials", alias = "requires_client_credentials", skip_serializing_if = "Option::is_none")]
    pub requires_client_credentials: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProbeState {
    Connected,
    Failed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProbeCode {
    InvalidConfiguration,
    CredentialRequired,
    ClientCredentialsRequired,
    Timeout,
    Unauthorized,
    Forbidden,
    ModelNotFound,
    RequestRejected,
    RateLimited,
    ConnectionFailed,
    EmptyResponse,
    Cancelled,
    ConfigurationChanged,
    RuntimeUnavailable,
}
impl LlmProbeResult {
    pub fn failed(code: ProbeCode) -> Self {
        Self {
            schema_version: 1,
            state: ProbeState::Failed,
            code: Some(code),
            requests: None,
            pi_version: PI_VERSION.into(),
            provider: None,
            model_id: None,
            resolved_api: None,
            supports_image: None,
            latency_ms: None,
            reply_preview: None,
            requires_client_credentials: None,
            message: None,
        }
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PiCliAuthImportResult {
    pub imported_providers: Vec<String>,
    pub skipped: Vec<String>,
    pub exists: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeLock {
    schema_version: u32,
    pi_version: String,
    node_version: String,
    node_sha256: String,
    files: std::collections::BTreeMap<String, String>,
}
pub struct PiProbeClient {
    root: PathBuf,
    node: PathBuf,
}
const FORWARDED_ENV_EXACT: &[&str] = &[
    "APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "HOMEDRIVE", "HOMEPATH",
    "PATH", "PATHEXT", "SYSTEMROOT", "COMSPEC", "TEMP", "TMP",
    "PI_GOOGLE_AI_ULTRA_CLIENT", "GCLOUD_PROJECT",
    "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY",
    "NODE_EXTRA_CA_CERTS", "SSL_CERT_FILE", "SSL_CERT_DIR",
    "GEMINI_API_KEY", "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_OAUTH_TOKEN",
    "OPENAI_API_KEY", "DEEPSEEK_API_KEY", "OPENROUTER_API_KEY", "GROQ_API_KEY",
    "MISTRAL_API_KEY", "XAI_API_KEY", "HF_TOKEN", "TOGETHER_API_KEY", "FIREWORKS_API_KEY",
    "CEREBRAS_API_KEY", "BASETEN_API_KEY", "NVIDIA_API_KEY", "KIMI_API_KEY",
    "MOONSHOT_API_KEY", "META_API_KEY", "MINIMAX_API_KEY", "MINIMAX_CN_API_KEY",
    "COPILOT_GITHUB_TOKEN", "OPENCODE_API_KEY", "RADIUS_API_KEY", "TYPESAFE_API_KEY",
    "AI_GATEWAY_API_KEY", "ANT_LING_API_KEY", "ZAI_API_KEY", "ZAI_CODING_CN_API_KEY",
];
const FORWARDED_ENV_PREFIXES: &[&str] = &[
    "GOOGLE_", "AWS_", "CLOUDSDK_", "AZURE_OPENAI_", "CLOUDFLARE_", "QWEN_TOKEN_PLAN_", "XIAOMI_",
];
pub(crate) fn apply_forwarded_env(command: &mut Command) {
    let mut seen = BTreeSet::new();
    for (key, value) in std::env::vars_os() {
        let Some(name) = key.to_str() else { continue };
        let upper = name.to_ascii_uppercase();
        let allowed = FORWARDED_ENV_EXACT.contains(&upper.as_str())
            || FORWARDED_ENV_PREFIXES.iter().any(|p| upper.starts_with(p));
        if allowed && seen.insert(upper) {
            command.env(key, value);
        }
    }
}
pub(crate) fn local_path(path: &Path) -> Result<PathBuf, LlmSettingsError> {
    if !path.is_absolute() {
        return Err(LlmSettingsError::Invalid);
    }
    #[cfg(windows)]
    {
        use std::{
            os::windows::ffi::{OsStrExt, OsStringExt},
            path::{Component, Prefix},
        };
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(LlmSettingsError::Invalid);
        }
        let canonical = path
            .canonicalize()
            .map_err(|_| LlmSettingsError::Unavailable)?;
        if !matches!(canonical.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(LlmSettingsError::Invalid);
        }
        let wide: Vec<u16> = canonical.as_os_str().encode_wide().collect();
        // Node 22's entrypoint resolver fails on verbatim disk paths. The
        // file remains canonical; only the Windows namespace prefix changes.
        if wide.starts_with(&[92, 92, 63, 92]) && wide.get(5) == Some(&58) {
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&wide[4..])));
        }
        Ok(canonical)
    }
    #[cfg(not(windows))]
    {
        path.canonicalize()
            .map_err(|_| LlmSettingsError::Unavailable)
    }
}
pub fn normalize_node_path(path: &Path) -> Result<PathBuf, LlmSettingsError> {
    local_path(path)
}
fn sha(path: &Path) -> std::io::Result<String> {
    Ok(format!("{:x}", Sha256::digest(std::fs::read(path)?)))
}
impl PiProbeClient {
    fn node_command(&self, script: &str) -> Result<Command, LlmSettingsError> {
        Self::open(&self.root, &self.node)?;
        let mut command = Command::new(&self.node);
        command
            .arg(self.root.join(script))
            .current_dir(&self.root)
            .env_clear();
        apply_forwarded_env(&mut command);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        Ok(command)
    }
    pub fn agent_command(&self) -> Result<Command, LlmSettingsError> {
        self.node_command("workers/agent/host.mjs")
    }
    pub fn oauth_command(&self) -> Result<Command, LlmSettingsError> {
        self.node_command("workers/agent/oauth.mjs")
    }
    pub fn open(root: &Path, node: &Path) -> Result<Self, LlmSettingsError> {
        if !root.is_absolute() || !node.is_absolute() {
            return Err(LlmSettingsError::Invalid);
        }
        let root = local_path(root)?;
        let node = local_path(node)?;
        let lock: RuntimeLock =
            serde_json::from_str(include_str!("../../../specs/models/pi-runtime.json"))
                .map_err(|_| LlmSettingsError::Unavailable)?;
        if lock.schema_version != 1
            || lock.pi_version != PI_VERSION
            || lock.node_version != "22.23.5"
            || sha(&node).ok().as_ref() != Some(&lock.node_sha256)
        {
            return Err(LlmSettingsError::Unavailable);
        }
        for (relative, expected) in &lock.files {
            let file = local_path(&root.join(relative))?;
            if !file.starts_with(&root) || sha(&file).ok().as_ref() != Some(expected) {
                return Err(LlmSettingsError::Unavailable);
            }
        }
        Ok(Self { root, node })
    }
    fn run_cli_stdout(
        &self,
        flag: &str,
        max_bytes: usize,
        timeout_secs: u64,
    ) -> Result<Zeroizing<Vec<u8>>, LlmSettingsError> {
        let mut command = self.node_command("workers/agent/probe.mjs")?;
        command
            .arg(flag)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|_| LlmSettingsError::Unavailable)?;
        let Some(output) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(LlmSettingsError::Unavailable);
        };
        let cap = (max_bytes + 1) as u64;
        let reader = std::thread::spawn(move || {
            let mut raw = Zeroizing::new(Vec::new());
            let res = output.take(cap).read_to_end(&mut raw);
            (res, raw)
        });
        let start = Instant::now();
        let mut ok = false;
        loop {
            if start.elapsed() > Duration::from_secs(timeout_secs) {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    ok = status.success();
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        let Ok((Ok(_), raw)) = reader.join() else {
            return Err(LlmSettingsError::Unavailable);
        };
        if !ok || raw.len() > max_bytes {
            return Err(LlmSettingsError::Unavailable);
        }
        Ok(raw)
    }
    pub fn list_providers(&self) -> Result<Value, LlmSettingsError> {
        let raw = self.run_cli_stdout("--list-providers", CATALOG_MAX_STDOUT, 15)?;
        let val: Value =
            serde_json::from_slice(&raw).map_err(|_| LlmSettingsError::Unavailable)?;
        if val.get("schema_version") != Some(&Value::from(1))
            || val.get("pi_version").and_then(Value::as_str) != Some(PI_VERSION)
        {
            return Err(LlmSettingsError::Unavailable);
        }
        Ok(val)
    }
    pub fn detect_local_auth(&self) -> Result<Value, LlmSettingsError> {
        let raw = self.run_cli_stdout("--detect-auth", DETECT_MAX_STDOUT, 15)?;
        let val: Value =
            serde_json::from_slice(&raw).map_err(|_| LlmSettingsError::Unavailable)?;
        if val.get("schema_version") != Some(&Value::from(1)) {
            return Err(LlmSettingsError::Unavailable);
        }
        Ok(val)
    }
    pub fn import_pi_cli_auth(
        &self,
        store: &LlmSettingsStore,
    ) -> Result<PiCliAuthImportResult, LlmSettingsError> {
        let raw = self.run_cli_stdout("--import-pi-auth", IMPORT_MAX_STDOUT, 15)?;
        let val: Value =
            serde_json::from_slice(&raw).map_err(|_| LlmSettingsError::Unavailable)?;
        let exists = val.get("exists").and_then(Value::as_bool).unwrap_or(false);
        let err = val.get("error").and_then(Value::as_str).map(str::to_owned);
        let mut imported = Vec::new();
        let mut skipped = Vec::new();
        if let Some(creds) = val.get("credentials").and_then(Value::as_object) {
            for (id, entry) in creds {
                if !is_official_provider(id) {
                    skipped.push(id.clone());
                    continue;
                }
                let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
                let saved = match kind {
                    "oauth" => serde_json::to_string(entry)
                        .ok()
                        .and_then(|s| store.set_oauth_credentials(id, Zeroizing::new(s)).ok())
                        .is_some(),
                    "api_key" => ["key", "apiKey", "api_key"]
                        .into_iter()
                        .find_map(|k| entry.get(k).and_then(Value::as_str))
                        .filter(|s| !s.is_empty())
                        .and_then(|k| {
                            store
                                .set_provider_api_key(id, Zeroizing::new(k.to_owned()))
                                .ok()
                        })
                        .is_some(),
                    _ => false,
                };
                if saved {
                    imported.push(id.clone());
                } else {
                    skipped.push(id.clone());
                }
            }
        }
        Ok(PiCliAuthImportResult {
            imported_providers: imported,
            skipped,
            exists,
            error: err,
        })
    }
    pub fn probe(
        &self,
        store: &LlmSettingsStore,
        revision: u64,
        cancel: &AtomicBool,
    ) -> LlmProbeResult {
        // Recheck pinned files after configuration and before any credential leaves Core.
        let Ok(mut command) = self.node_command("workers/agent/probe.mjs") else {
            return LlmProbeResult::failed(ProbeCode::RuntimeUnavailable);
        };
        if cancel.load(Ordering::Acquire) {
            return LlmProbeResult::failed(ProbeCode::Cancelled);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let Ok(mut child) = command.spawn() else {
            return LlmProbeResult::failed(ProbeCode::RuntimeUnavailable);
        };
        let Some(mut input) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return LlmProbeResult::failed(ProbeCode::RuntimeUnavailable);
        };
        if let Err(error) = store.write_connection_probe(revision, &mut input) {
            drop(input);
            let _ = child.kill();
            let _ = child.wait();
            return LlmProbeResult::failed(if error == LlmSettingsError::Changed {
                ProbeCode::ConfigurationChanged
            } else {
                ProbeCode::CredentialRequired
            });
        }
        drop(input);
        let Some(output) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return LlmProbeResult::failed(ProbeCode::RuntimeUnavailable);
        };
        let cap = (PROBE_MAX_STDOUT + 1) as u64;
        let reader = std::thread::spawn(move || {
            let mut raw = vec![];
            let result = output.take(cap).read_to_end(&mut raw);
            (result, raw)
        });
        let start = Instant::now();
        let mut terminal = None;
        loop {
            if cancel.load(Ordering::Acquire) {
                terminal = Some(ProbeCode::Cancelled)
            } else if !store.snapshot().is_ok_and(|s| s.revision == revision) {
                terminal = Some(ProbeCode::ConfigurationChanged)
            } else if start.elapsed() > Duration::from_secs(PROBE_TIMEOUT_SECS) {
                terminal = Some(ProbeCode::Timeout)
            }
            if terminal.is_some() {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        terminal = Some(ProbeCode::ConnectionFailed)
                    }
                    break;
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    terminal = Some(ProbeCode::ConnectionFailed);
                    break;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        let captured = reader.join();
        if let Some(code) = terminal {
            return LlmProbeResult::failed(code);
        }
        let Ok((Ok(_), raw)) = captured else {
            return LlmProbeResult::failed(ProbeCode::ConnectionFailed);
        };
        if raw.len() > PROBE_MAX_STDOUT {
            return LlmProbeResult::failed(ProbeCode::ConnectionFailed);
        }
        let Ok(result) = serde_json::from_slice::<LlmProbeResult>(&raw) else {
            return LlmProbeResult::failed(ProbeCode::ConnectionFailed);
        };
        if result.schema_version != 1
            || result.pi_version != PI_VERSION
            || result.requests.is_none_or(|n| n > 1)
            || (result.state == ProbeState::Connected && result.code.is_some())
            || (result.state == ProbeState::Failed && result.code.is_none())
        {
            return LlmProbeResult::failed(ProbeCode::ConnectionFailed);
        }
        result
    }
}
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn canonical_unicode_disk_path_works_for_node_without_allowing_network_paths() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("显式路径 测试");
        std::fs::create_dir(&dir).unwrap();
        let normal = local_path(&dir).unwrap();
        assert!(!normal.to_string_lossy().starts_with("\\\\?\\"));
        assert_eq!(normal.canonicalize().unwrap(), dir.canonicalize().unwrap());
        assert!(local_path(Path::new("\\\\unapproved-host\\share")).is_err());
    }
    #[test]
    fn probe_result_accepts_extended_fields_and_client_credentials_required() {
        let ok: LlmProbeResult = serde_json::from_str(
            r#"{"schema_version":1,"state":"connected","code":null,"requests":1,"pi_version":"1.10.0","provider":"google-ai-ultra","modelId":"gemini-4-neon","resolvedApi":"google-interactions","supportsImage":true,"latencyMs":420,"replyPreview":"OK"}"#,
        ).unwrap();
        assert_eq!(ok.supports_image, Some(true));
        assert_eq!(ok.model_id.as_deref(), Some("gemini-4-neon"));
        let err: LlmProbeResult = serde_json::from_str(
            r#"{"schema_version":1,"state":"failed","code":"client_credentials_required","requests":0,"pi_version":"1.10.0","requiresClientCredentials":true,"message":"need client"}"#,
        ).unwrap();
        assert_eq!(err.code, Some(ProbeCode::ClientCredentialsRequired));
        assert_eq!(err.requires_client_credentials, Some(true));
    }
}
