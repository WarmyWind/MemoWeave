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
    path::{Path, PathBuf},
    sync::{Mutex, Weak},
};

pub const LOCAL_MCP_SETTINGS_FILE: &str = "local-mcp-settings.json";
pub const LOCAL_MCP_DISCOVERY_FILE: &str = "local-mcp-bridge.json";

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
        DesktopView::LocalMcpStatus {
            enabled,
            running,
            bind_url,
            discovery_path: self.discovery_path.to_string_lossy().into_owned(),
            token_hint,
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
}
