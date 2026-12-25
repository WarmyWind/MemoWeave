//! Opt-in Persistent Local MCP Loopback Bridge (`LocalMcpServer`, default OFF).
//!
//! When explicitly enabled by the user:
//! - Persists `{ "enabled": true }` atomically to `<profile_root>/local-mcp-settings.json`.
//! - Starts a loopback-only (`127.0.0.1:0`) HTTP bridge protected by a freshly minted
//!   64-hex random Bearer token.
//! - Atomically writes discovery metadata to `<profile_root>/local-mcp-bridge.json`:
//!   `{"url":"http://127.0.0.1:<port>","token":"<64-hex>","pid":<pid>,"version":"<ver>"}`.
//! - Removes `local-mcp-bridge.json` cleanly when disabled OR dropped on exit.
//! - NEVER returns the raw Bearer token over unauthenticated IPC (`DesktopView::LocalMcpStatus`
//!   exposes only a masked `token_hint`).
use crate::{
    desktop_root::DesktopRoot,
    kb_retrieval_bridge::{RetrievalBridgeConfig, RetrievalBridgeHandle},
};
use memoweave_desktop::{DesktopView, UiError, error};
use memoweave_policy::UseScope;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, Weak},
};

pub const LOCAL_MCP_SETTINGS_FILE: &str = "local-mcp-settings.json";
pub const LOCAL_MCP_DISCOVERY_FILE: &str = "local-mcp-bridge.json";
pub const LOCAL_MCP_CAPABILITIES: [&str; 4] = ["tools", "resources", "prompts", "health"];
const MCP_SCRIPT_REL: &str = "workers/execution/memoweave_mcp.py";

fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        let bytes = stripped.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return stripped.to_owned();
        }
    }
    raw.into_owned()
}

fn check_runtime_root(root: &Path) -> Option<(String, String)> {
    let script = root.join(MCP_SCRIPT_REL);
    if !script.is_file() {
        return None;
    }
    for py_rel in ["python/python.exe", ".venv/Scripts/python.exe"] {
        let py = root.join(py_rel);
        if py.is_file() {
            return Some((clean_display_path(&py), clean_display_path(&script)));
        }
    }
    None
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalWorkersDescriptor {
    schema_version: u32,
    workspace: Option<PathBuf>,
    base_python: Option<PathBuf>,
    #[serde(default)]
    distribution_mode: Option<String>,
}

fn load_descriptor_runtime_paths(
    install_dir: &Path,
    runtimes_dir: Option<&Path>,
) -> Option<(String, String)> {
    const MAX_BYTES: u64 = 8 * 1024;
    let file = fs::File::open(install_dir.join("local-workers.json")).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::io::Read::take(file, MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let desc: LocalWorkersDescriptor = serde_json::from_slice(&bytes).ok()?;
    let (workspace, base_python) = match (desc.schema_version, desc.workspace, desc.base_python) {
        (1, Some(workspace), Some(base_python)) => (workspace, base_python),
        (2, None, None) => {
            let install = install_dir.canonicalize().ok()?;
            let workspace = install.join("local-runtime").canonicalize().ok()?;
            let base_python = workspace.join("python/python.exe").canonicalize().ok()?;
            if !workspace.starts_with(&install) || !base_python.starts_with(&workspace) {
                return None;
            }
            (workspace, base_python)
        }
        (3, None, None) if desc.distribution_mode.as_deref() == Some("slim") => {
            let rt_root = runtimes_dir
                .map(Path::to_path_buf)
                .unwrap_or_else(crate::runtime_distribution::default_runtimes_dir);
            let hydrated = rt_root.join("local-runtime").canonicalize().ok()?;
            let base_python = hydrated.join("python/python.exe").canonicalize().ok()?;
            if !base_python.starts_with(&hydrated) {
                return None;
            }
            (hydrated, base_python)
        }
        _ => return None,
    };
    let script = workspace.join(MCP_SCRIPT_REL);
    if base_python.is_file() && script.is_file() {
        Some((clean_display_path(&base_python), clean_display_path(&script)))
    } else {
        None
    }
}

pub(crate) fn resolve_mcp_runtime_paths_from(
    exe_dir: Option<&Path>,
    runtimes_dir: Option<&Path>,
    cwd: Option<&Path>,
) -> (Option<String>, Option<String>) {
    // 1. Installed Full/Slim/Custom deployment descriptor next to executable
    if let Some(install_dir) = exe_dir {
        if let Some((py, script)) = load_descriptor_runtime_paths(install_dir, runtimes_dir) {
            return (Some(py), Some(script));
        }
        // Direct sibling `local-runtime/` fallback (Full install without descriptor)
        if let Some((py, script)) = check_runtime_root(&install_dir.join("local-runtime")) {
            return (Some(py), Some(script));
        }
    }
    // 2. Slim hydrated runtime under `%LOCALAPPDATA%\MemoWeave\runtimes\local-runtime`
    if let Some(rt_dir) = runtimes_dir
        && let Some((py, script)) = check_runtime_root(&rt_dir.join("local-runtime"))
    {
        return (Some(py), Some(script));
    }
    // 3. Development / source workspace fallback (cwd or executable ancestors)
    for start in [cwd, exe_dir].into_iter().flatten() {
        for ancestor in start.ancestors().take(6) {
            if let Some((py, script)) = check_runtime_root(ancestor) {
                return (Some(py), Some(script));
            }
        }
    }
    (None, None)
}

fn resolve_mcp_runtime_paths() -> (Option<String>, Option<String>) {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let runtimes_dir = crate::runtime_distribution::default_runtimes_dir();
    let cwd = std::env::current_dir().ok();
    resolve_mcp_runtime_paths_from(exe_dir.as_deref(), Some(&runtimes_dir), cwd.as_deref())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedLocalMcpSettings {
    #[serde(default)]
    enabled: bool,
}

struct ActiveLocalMcp {
    _handle: RetrievalBridgeHandle,
    bind_url: String,
    token_hint: String,
}

pub(crate) struct LocalMcpManager {
    profile_dir: PathBuf,
    settings_path: PathBuf,
    discovery_path: PathBuf,
    enabled: Mutex<bool>,
    active: Mutex<Option<ActiveLocalMcp>>,
}

fn mask_token(token: &str) -> String {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".into();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••{tail}")
}

fn atomic_write_json(path: &Path, value: &serde_json::Value) -> Result<(), UiError> {
    let parent = path
        .parent()
        .ok_or_else(|| error("local_mcp_io_error", "无法确定本地 MCP 配置目录。"))?;
    fs::create_dir_all(parent)
        .map_err(|_| error("local_mcp_io_error", "无法创建本地 MCP 配置目录。"))?;
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|_| error("local_mcp_io_error", "无法序列化本地 MCP 配置文件。"))?;
    let stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("local-mcp");
    let tmp = parent.join(format!(".{stem}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        std::io::Write::write_all(&mut file, &bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(error("local_mcp_io_error", "无法写入本地 MCP 配置文件。"));
    }
    Ok(())
}

impl LocalMcpManager {
    pub fn open(profile_dir: &Path) -> Self {
        let settings_path = profile_dir.join(LOCAL_MCP_SETTINGS_FILE);
        let discovery_path = profile_dir.join(LOCAL_MCP_DISCOVERY_FILE);
        // Clean up any stale discovery file left behind from an abrupt crash.
        let _ = fs::remove_file(&discovery_path);
        let initial_enabled = fs::read_to_string(&settings_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedLocalMcpSettings>(&raw).ok())
            .is_some_and(|s| s.enabled);
        Self {
            profile_dir: profile_dir.to_path_buf(),
            settings_path,
            discovery_path,
            enabled: Mutex::new(initial_enabled),
            active: Mutex::new(None),
        }
    }

    pub fn is_enabled_persisted(&self) -> bool {
        self.enabled.lock().map(|g| *g).unwrap_or(false)
    }

    pub fn status(&self) -> DesktopView {
        let enabled = self.enabled.lock().map(|g| *g).unwrap_or(false);
        let (running, bind_url, token_hint) = self
            .active
            .lock()
            .ok()
            .and_then(|g| {
                g.as_ref().map(|a| {
                    (
                        true,
                        Some(a.bind_url.clone()),
                        Some(a.token_hint.clone()),
                    )
                })
            })
            .unwrap_or((false, None, None));
        let (python_path, mcp_script_path) = resolve_mcp_runtime_paths();
        DesktopView::LocalMcpStatus {
            enabled,
            running,
            bind_url,
            discovery_path: self.discovery_path.to_string_lossy().into_owned(),
            token_hint,
            python_path,
            mcp_script_path,
            capabilities: LOCAL_MCP_CAPABILITIES
                .iter()
                .map(|c| (*c).to_owned())
                .collect(),
        }
    }

    pub fn start_if_enabled(&self, root: &DesktopRoot, weak_root: Weak<DesktopRoot>) {
        if !self.is_enabled_persisted() || root.is_globally_stopped() {
            return;
        }
        let _ = self.ensure_started(root, weak_root);
    }

    pub fn set_enabled(
        &self,
        root: &DesktopRoot,
        weak_root: Weak<DesktopRoot>,
        enabled: bool,
    ) -> Result<DesktopView, UiError> {
        atomic_write_json(
            &self.settings_path,
            &json!({ "enabled": enabled }),
        )?;
        if let Ok(mut flag) = self.enabled.lock() {
            *flag = enabled;
        }
        if enabled {
            self.ensure_started(root, weak_root)?;
        } else {
            self.stop();
        }
        root.notify_topics_changed(&["agent", "control"]);
        Ok(self.status())
    }

    fn ensure_started(
        &self,
        root: &DesktopRoot,
        weak_root: Weak<DesktopRoot>,
    ) -> Result<(), UiError> {
        let mut slot = self
            .active
            .lock()
            .map_err(|_| error("local_mcp_unavailable", "本地 MCP 服务锁不可用。"))?;
        if slot.is_some() {
            return Ok(());
        }
        let mut cfg: RetrievalBridgeConfig = root.build_app_control_retrieval_config();
        cfg.retrieval_scope = UseScope::LongTerm;
        cfg.max_calls = usize::MAX;
        cfg.app_control_root = Some(weak_root);
        // External local MCP clients NEVER bypass high-risk confirmation gates.
        cfg.allow_high_risk = false;
        let handle = RetrievalBridgeHandle::start(cfg)
            .ok_or_else(|| error("local_mcp_start_failed", "无法在 127.0.0.1 启动本地 MCP 监听端口。"))?;
        let spec = handle.spec();
        let bind_url = spec.url.clone();
        let token_hint = mask_token(&spec.token);
        let discovery_payload = json!({
            "schema_version": 1,
            "url": bind_url,
            "token": spec.token.as_str(),
            "pid": std::process::id(),
            "version": env!("CARGO_PKG_VERSION"),
            "profile_dir": self.profile_dir.to_string_lossy().as_ref(),
            "started_at_ms": chrono::Utc::now().timestamp_millis(),
            "capabilities": ["tools", "resources", "prompts", "health"],
        });
        atomic_write_json(&self.discovery_path, &discovery_payload)?;
        *slot = Some(ActiveLocalMcp {
            _handle: handle,
            bind_url,
            token_hint,
        });
        Ok(())
    }

    pub fn stop(&self) {
        let active = self.active.lock().ok().and_then(|mut slot| slot.take());
        // Remove the discovery file immediately so no new external client discovers a stopping port,
        // then drop the loopback bridge handle cleanly outside the mutex.
        let _ = fs::remove_file(&self.discovery_path);
        drop(active);
    }
}

impl Drop for LocalMcpManager {
    fn drop(&mut self) {
        self.stop();
    }
}

impl DesktopRoot {
    pub(crate) fn get_local_mcp_status_impl(&self) -> DesktopView {
        self.local_mcp_manager().status()
    }

    pub(crate) fn set_local_mcp_enabled_impl(&self, enabled: bool) -> Result<DesktopView, UiError> {
        let weak = self.self_weak_ref().ok_or_else(|| {
            error("local_mcp_unavailable", "核心服务尚未完成初始化，请稍后重试。")
        })?;
        self.local_mcp_manager().set_enabled(self, weak, enabled)
    }

    pub(crate) fn stop_local_mcp_if_running(&self) {
        self.local_mcp_manager().stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p2_01_atomic_write_json_uses_randomized_temp_file_and_ignores_predictable_tmp_collision() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(LOCAL_MCP_DISCOVERY_FILE);
        // Pre-create a blocking directory at the old predictable `local-mcp-bridge.json.tmp` path.
        let predictable = target.with_extension("json.tmp");
        fs::create_dir_all(&predictable).unwrap();

        let payload1 = json!({"url": "http://127.0.0.1:41234", "token": "a".repeat(64)});
        atomic_write_json(&target, &payload1).unwrap();
        let read1: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(read1, payload1);

        // Overwrite atomically with rotated credentials.
        let payload2 = json!({"url": "http://127.0.0.1:41235", "token": "b".repeat(64)});
        atomic_write_json(&target, &payload2).unwrap();
        let read2: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(read2, payload2);

        // Zero leftover randomized `.tmp` files in directory (only target + planted directory).
        let entries: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries.len(), 2, "no randomized temp files may remain: {entries:?}");
        assert!(entries.contains(&LOCAL_MCP_DISCOVERY_FILE.to_owned()));
    }

    #[test]
    fn phase3_resolve_mcp_runtime_paths_supports_full_slim_dev_and_strips_verbatim_prefix() {
        // 1. Full NSIS schema v2 descriptor next to exe_dir
        let full_dir = tempfile::tempdir().unwrap();
        let full_py = full_dir.path().join("local-runtime/python/python.exe");
        let full_mcp = full_dir
            .path()
            .join("local-runtime/workers/execution/memoweave_mcp.py");
        fs::create_dir_all(full_py.parent().unwrap()).unwrap();
        fs::create_dir_all(full_mcp.parent().unwrap()).unwrap();
        fs::write(&full_py, b"").unwrap();
        fs::write(&full_mcp, b"# mcp").unwrap();
        fs::write(
            full_dir.path().join("local-workers.json"),
            r#"{"schema_version":2}"#,
        )
        .unwrap();

        let (py, script) =
            resolve_mcp_runtime_paths_from(Some(full_dir.path()), None, None);
        let py = py.expect("full runtime python_path");
        let script = script.expect("full runtime mcp_script_path");
        assert!(!py.starts_with(r"\\?\"), "verbatim prefix must be stripped: {py}");
        assert!(!script.starts_with(r"\\?\"), "verbatim prefix must be stripped: {script}");
        assert!(py.ends_with("python.exe"));
        assert!(script.ends_with("memoweave_mcp.py"));

        // 2. Slim hydrated runtime via schema v3 descriptor (`distribution_mode: "slim"`)
        let slim_exe = tempfile::tempdir().unwrap();
        let slim_rt = tempfile::tempdir().unwrap();
        let slim_py = slim_rt.path().join("local-runtime/python/python.exe");
        let slim_mcp = slim_rt
            .path()
            .join("local-runtime/workers/execution/memoweave_mcp.py");
        fs::create_dir_all(slim_py.parent().unwrap()).unwrap();
        fs::create_dir_all(slim_mcp.parent().unwrap()).unwrap();
        fs::write(&slim_py, b"").unwrap();
        fs::write(&slim_mcp, b"# mcp").unwrap();
        fs::write(
            slim_exe.path().join("local-workers.json"),
            r#"{"schema_version":3,"distribution_mode":"slim"}"#,
        )
        .unwrap();

        let (py2, script2) = resolve_mcp_runtime_paths_from(
            Some(slim_exe.path()),
            Some(slim_rt.path()),
            None,
        );
        let py2 = py2.expect("slim runtime python_path");
        let script2 = script2.expect("slim runtime mcp_script_path");
        assert!(!py2.starts_with(r"\\?\"));
        assert!(py2.ends_with("python.exe"));
        assert!(script2.ends_with("memoweave_mcp.py"));

        // 3. Dev workspace fallback (.venv/Scripts/python.exe)
        let dev_ws = tempfile::tempdir().unwrap();
        let dev_py = dev_ws.path().join(".venv/Scripts/python.exe");
        let dev_mcp = dev_ws.path().join("workers/execution/memoweave_mcp.py");
        fs::create_dir_all(dev_py.parent().unwrap()).unwrap();
        fs::create_dir_all(dev_mcp.parent().unwrap()).unwrap();
        fs::write(&dev_py, b"").unwrap();
        fs::write(&dev_mcp, b"# mcp").unwrap();

        let (py3, script3) = resolve_mcp_runtime_paths_from(None, None, Some(dev_ws.path()));
        assert_eq!(py3.as_deref(), Some(clean_display_path(&dev_py).as_str()));
        assert_eq!(
            script3.as_deref(),
            Some(clean_display_path(&dev_mcp).as_str())
        );
    }
}
