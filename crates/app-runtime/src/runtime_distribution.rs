//! Track 4B: Slim/Bundled distribution inspection, updater readiness & verified component hydration.
use crate::{backup_recovery::current_app_version, desktop_root::DesktopRoot, download_mirrors, winhttp_client};
use memoweave_desktop::*;
use memoweave_storage::{
    StorageError,
    zip_extract::{extract_zip_safely, sha256_file},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const VERIFIED_MARKER: &str = ".verified.json";

#[derive(Debug, Clone, Deserialize)]
struct ComponentManifestEntry {
    id: String,
    label: String,
    version: String,
    sha256: String,
    bytes: u64,
    #[serde(default)]
    url_template: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ComponentManifest {
    #[serde(default)]
    app_version: Option<String>,
    #[serde(default)]
    components: Vec<ComponentManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HydratedMarker {
    component_id: String,
    sha256: String,
    extracted_files: u32,
    extracted_bytes: u64,
    hydrated_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct WorkersDescriptorHint {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    distribution_mode: Option<String>,
}

pub(crate) fn default_install_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn default_runtimes_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return PathBuf::from(local).join("MemoWeave").join("runtimes");
    }
    std::env::temp_dir().join("MemoWeave").join("runtimes")
}

fn default_manifest_entries() -> Vec<ComponentManifestEntry> {
    vec![
        ComponentManifestEntry {
            id: "local-runtime".into(),
            label: "本地语音/OCR/向量模型与 Python 运行时".into(),
            version: "py3.11.11".into(),
            sha256: String::new(),
            bytes: 0,
            url_template: None,
        },
        ComponentManifestEntry {
            id: "pi-runtime".into(),
            label: "内置 Agent (Node.js + Pi) 运行时".into(),
            version: "node22".into(),
            sha256: String::new(),
            bytes: 0,
            url_template: None,
        },
    ]
}

fn component_sentinel(id: &str) -> &'static str {
    match id {
        "local-runtime" => "python/python.exe",
        "pi-runtime" => "node.exe",
        _ => "",
    }
}

fn dir_size_bytes(root: &Path) -> u64 {
    const MAX_ENTRIES: usize = 200_000;
    const MAX_DEPTH: usize = 32;
    let mut total = 0u64;
    let mut visited = 0usize;
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH || visited >= MAX_ENTRIES {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for item in read_dir.flatten() {
            visited += 1;
            if visited > MAX_ENTRIES {
                break;
            }
            let Ok(ft) = item.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((item.path(), depth + 1));
                }
            } else if ft.is_file()
                && let Ok(meta) = item.metadata()
            {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn fallback_dir_digest(dir: &Path, sentinel: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    for candidate in ["manifest.json", "inventory.json", "files.json"] {
        let path = dir.join(candidate);
        if path.is_file()
            && let Ok(bytes) = fs::read(&path)
        {
            return Some(format!("{:x}", Sha256::digest(&bytes)));
        }
    }
    let mut entries: Vec<(String, u64)> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let len = e
                .metadata()
                .ok()
                .map(|m| if m.is_file() { m.len() } else { 0 })
                .unwrap_or(0);
            (name, len)
        })
        .collect();
    entries.sort();
    let mut h = Sha256::new();
    for (name, len) in entries {
        h.update(name.as_bytes());
        h.update(b":");
        h.update(len.to_le_bytes());
        h.update(b"\n");
    }
    if !sentinel.is_empty()
        && let Ok(meta) = fs::metadata(dir.join(sentinel))
    {
        h.update(sentinel.as_bytes());
        h.update(b"=");
        h.update(meta.len().to_le_bytes());
    }
    Some(format!("{:x}", h.finalize()))
}

fn check_updater_configured(install_dir: &Path, explicit: Option<&Path>) -> bool {
    let candidates: Vec<PathBuf> = explicit
        .into_iter()
        .map(Path::to_path_buf)
        .chain([
            install_dir.join("windows-updater.json"),
            install_dir.join("packaging/windows-updater.json"),
        ])
        .collect();
    for path in candidates {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let pubkey = val
            .pointer("/plugins/updater/pubkey")
            .or_else(|| val.get("pubkey"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !pubkey.is_empty()
            && !pubkey.contains("REPLACE_IN_CI")
            && !pubkey.contains("PLACEHOLDER")
        {
            return true;
        }
    }
    false
}

fn is_valid_sha256_hex(raw: &str) -> bool {
    let s = raw.trim();
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn has_valid_hydrated_marker(component_dir: &Path, expected_component_id: &str) -> bool {
    let Ok(raw) = fs::read_to_string(component_dir.join(VERIFIED_MARKER)) else {
        return false;
    };
    let Ok(marker) = serde_json::from_str::<HydratedMarker>(&raw) else {
        return false;
    };
    marker.component_id == expected_component_id && is_valid_sha256_hex(&marker.sha256)
}

fn load_component_manifest(install_dir: &Path) -> Option<ComponentManifest> {
    fs::read_to_string(install_dir.join("runtime-components.json"))
        .or_else(|_| fs::read_to_string(install_dir.join("packaging/runtime-components.json")))
        .ok()
        .and_then(|s| serde_json::from_str::<ComponentManifest>(&s).ok())
}

fn pinned_manifest_sha256(install_dir: &Path, component_id: &str) -> Option<String> {
    let manifest = load_component_manifest(install_dir)?;
    manifest
        .components
        .into_iter()
        .find(|c| c.id == component_id)
        .map(|c| c.sha256.trim().to_ascii_lowercase())
        .filter(|s| is_valid_sha256_hex(s))
}

fn is_approved_component_url(url: &str, approved_mirror_prefixes: &[String]) -> Result<(), UiError> {
    let clean_url = url.trim();
    let ep = winhttp_client::parse_and_validate_remote_url(clean_url)
        .map_err(|msg| error("invalid_component_url", &msg))?;
    if !ep.https || ep.is_loopback {
        return Err(error(
            "untrusted_component_url",
            "组件下载仅支持公网 HTTPS 加密地址，已拒绝不安全链接。",
        ));
    }
    let host_ok = ep.host.eq_ignore_ascii_case("github.com")
        || ep.host.eq_ignore_ascii_case("objects.githubusercontent.com");
    let lower_url = clean_url.to_ascii_lowercase();
    let mirror_ok = approved_mirror_prefixes.iter().any(|prefix| {
        let norm = prefix.trim().to_ascii_lowercase();
        if !norm.ends_with('/') || !lower_url.starts_with(&norm) {
            return false;
        }
        let Some(tail) = clean_url.get(norm.len()..) else {
            return false;
        };
        let lower_tail = tail.to_ascii_lowercase();
        if lower_tail.starts_with("http://") || lower_tail.starts_with("https://") {
            download_mirrors::is_github_acceleratable_url(tail)
        } else {
            true
        }
    });
    if !host_ok && !mirror_ok {
        return Err(error(
            "untrusted_component_url",
            "组件下载地址不在官方 GitHub 或受信任的加速节点范围内，已拒绝下载。",
        ));
    }
    Ok(())
}

pub(crate) fn validate_production_component_local_hydrate(
    install_dir: &Path,
    component_id: &str,
    expected_sha256: &str,
) -> Result<String, UiError> {
    let cid = component_id.trim();
    if !matches!(cid, "local-runtime" | "pi-runtime") {
        return Err(error("invalid_component", "不支持的运行时组件标识。"));
    }
    let clean_sha = expected_sha256.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&clean_sha) {
        return Err(error("invalid_request", "组件 SHA-256 校验值格式无效。"));
    }
    if let Some(pinned_sha) = pinned_manifest_sha256(install_dir, cid) {
        if !clean_sha.eq_ignore_ascii_case(&pinned_sha) {
            return Err(error(
                "manifest_sha256_mismatch",
                "请求的组件校验值与官方清单不一致，已拒绝安装。",
            ));
        }
        return Ok(pinned_sha);
    }
    Ok(clean_sha)
}

pub(crate) fn validate_production_component_download(
    install_dir: &Path,
    component_id: &str,
    download_url: &str,
    expected_sha256: &str,
    approved_mirror_prefixes: &[String],
) -> Result<(String, String), UiError> {
    let cid = component_id.trim();
    let pinned_sha = validate_production_component_local_hydrate(install_dir, cid, expected_sha256)?;
    let clean_url = download_url.trim();
    is_approved_component_url(clean_url, approved_mirror_prefixes)?;
    Ok((clean_url.to_owned(), pinned_sha))
}

pub(crate) fn inspect_distribution_status(
    install_dir: &Path,
    runtimes_dir: &Path,
    updater_cfg: Option<&Path>,
) -> RuntimeDistributionStatus {
    let descriptor_hint = fs::read_to_string(install_dir.join("local-workers.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<WorkersDescriptorHint>(&s).ok());
    let distribution_mode = match descriptor_hint.as_ref() {
        Some(h)
            if h.schema_version == 3
                || h.distribution_mode.as_deref() == Some("slim") =>
        {
            "slim".to_owned()
        }
        _ => "bundled".to_owned(),
    };
    let manifest = load_component_manifest(install_dir);
    let app_version = manifest
        .as_ref()
        .and_then(|m| m.app_version.clone())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(current_app_version);
    let entries = manifest
        .map(|m| m.components)
        .filter(|c| !c.is_empty())
        .unwrap_or_else(default_manifest_entries);

    let mut components = Vec::with_capacity(entries.len());
    for entry in entries {
        let sentinel = component_sentinel(&entry.id);
        let bundled_dir = install_dir.join(&entry.id);
        let hydrated_dir = runtimes_dir.join(&entry.id);
        let marker = fs::read_to_string(hydrated_dir.join(VERIFIED_MARKER))
            .ok()
            .and_then(|s| serde_json::from_str::<HydratedMarker>(&s).ok());
        let bundled_ok = !sentinel.is_empty() && bundled_dir.join(sentinel).is_file();
        let hydrated_ok = marker.is_some() && hydrated_dir.is_dir();

        let (installed, verified, bytes, sha256, install_path, detail) = if bundled_ok {
            let resolved_bytes = if entry.bytes > 0 {
                entry.bytes
            } else {
                dir_size_bytes(&bundled_dir)
            };
            let resolved_sha = if !entry.sha256.trim().is_empty() {
                Some(entry.sha256.clone())
            } else {
                fallback_dir_digest(&bundled_dir, sentinel)
            };
            (
                true,
                true,
                resolved_bytes,
                resolved_sha,
                Some(bundled_dir.to_string_lossy().into_owned()),
                "随安装包离线内置，已就绪。".into(),
            )
        } else if let Some(m) = marker.filter(|_| hydrated_ok) {
            let resolved_bytes = if m.extracted_bytes > 0 {
                m.extracted_bytes
            } else {
                dir_size_bytes(&hydrated_dir)
            };
            let resolved_sha = if !m.sha256.trim().is_empty() {
                Some(m.sha256)
            } else {
                fallback_dir_digest(&hydrated_dir, sentinel)
            };
            (
                true,
                true,
                resolved_bytes,
                resolved_sha,
                Some(hydrated_dir.to_string_lossy().into_owned()),
                format!("已按需校验解压（{} 个文件）。", m.extracted_files),
            )
        } else {
            (
                false,
                false,
                entry.bytes,
                (!entry.sha256.trim().is_empty()).then(|| entry.sha256.clone()),
                None,
                "尚未安装，可通过离线扩展包按需安装。".into(),
            )
        };
        let resolved_url_template = entry
            .url_template
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.replace("{{app_version}}", &app_version)
                    .replace("{{version}}", &entry.version)
                    .replace("{{id}}", &entry.id)
            });
        components.push(RuntimeComponentStatus {
            id: entry.id,
            label: entry.label,
            version: entry.version,
            installed,
            verified,
            bytes,
            sha256,
            url_template: resolved_url_template,
            install_path,
            detail,
        });
    }
    let needs_hydration =
        distribution_mode == "slim" && components.iter().any(|c| !c.installed);
    RuntimeDistributionStatus {
        app_version,
        distribution_mode,
        needs_hydration,
        updater_configured: check_updater_configured(install_dir, updater_cfg),
        update_channel: "stable".into(),
        runtimes_dir: runtimes_dir.to_string_lossy().into_owned(),
        components,
    }
}

pub(crate) fn hydrate_component_into(
    runtimes_dir: &Path,
    component_id: &str,
    archive_path: &Path,
    expected_sha256: &str,
) -> Result<RuntimeComponentStatus, UiError> {
    let label = match component_id {
        "local-runtime" => "本地语音/OCR/向量模型与 Python 运行时",
        "pi-runtime" => "内置 Agent (Node.js + Pi) 运行时",
        _ => return Err(error("invalid_component", "不支持的运行时组件标识。")),
    };
    if !archive_path.is_file() {
        return Err(error("archive_not_found", "指定的组件归档文件不存在。"));
    }
    fs::create_dir_all(runtimes_dir)
        .map_err(|_| error("hydrate_io_error", "无法创建运行时扩展目录。"))?;
    let target_dir = runtimes_dir.join(component_id);
    let receipt = extract_zip_safely(archive_path, &target_dir, expected_sha256).map_err(|e| {
        match e {
            StorageError::Rejected(ref code) if code == "sha256_mismatch" => error(
                "sha256_mismatch",
                "组件归档 SHA-256 校验不匹配，已拒绝安装。",
            ),
            StorageError::Rejected(ref code) if code == "unsafe_archive_path" => error(
                "unsafe_archive_path",
                "组件归档包含非法路径穿越（zip-slip），已拒绝安装。",
            ),
            _ => error("hydrate_failed", "组件归档校验或解压失败。"),
        }
    })?;
    let marker = HydratedMarker {
        component_id: component_id.to_owned(),
        sha256: receipt.archive_sha256.clone(),
        extracted_files: receipt.extracted_files,
        extracted_bytes: receipt.extracted_bytes,
        hydrated_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    let marker_bytes = serde_json::to_vec_pretty(&marker)
        .map_err(|_| error("hydrate_io_error", "无法写入组件校验标记。"))?;
    fs::write(target_dir.join(VERIFIED_MARKER), marker_bytes)
        .map_err(|_| error("hydrate_io_error", "无法写入组件校验标记。"))?;
    Ok(RuntimeComponentStatus {
        id: component_id.to_owned(),
        label: label.into(),
        version: "hydrated".into(),
        installed: true,
        verified: true,
        bytes: receipt.extracted_bytes,
        sha256: Some(receipt.archive_sha256),
        url_template: None,
        install_path: Some(target_dir.to_string_lossy().into_owned()),
        detail: format!("已校验并安装（{} 个文件）。", receipt.extracted_files),
    })
}

fn set_progress(
    slot: &Mutex<RuntimeHydrationProgress>,
    component_id: &str,
    state: &str,
    downloaded: u64,
    total: u64,
    detail: Option<String>,
) {
    let percent = if state == "done" {
        100
    } else if total > 0 {
        ((downloaded.saturating_mul(100)) / total).min(100) as u8
    } else {
        0
    };
    if let Ok(mut g) = slot.lock() {
        *g = RuntimeHydrationProgress {
            component_id: Some(component_id.to_owned()),
            state: state.to_owned(),
            downloaded_bytes: downloaded,
            total_bytes: total,
            percent,
            detail,
        };
    }
}

pub(crate) fn download_and_hydrate_component_into(
    runtimes_dir: &Path,
    component_id: &str,
    download_url: &str,
    expected_sha256: &str,
    progress: &Arc<Mutex<RuntimeHydrationProgress>>,
    cancel: &Arc<AtomicBool>,
) -> Result<RuntimeComponentStatus, UiError> {
    if !matches!(component_id, "local-runtime" | "pi-runtime") {
        return Err(error("invalid_component", "不支持的运行时组件标识。"));
    }
    let downloads_dir = runtimes_dir.join(".downloads");
    let part_path = downloads_dir.join(format!("{component_id}.zip.part"));
    let mark_cancelled = |part: &Path| -> UiError {
        let existing = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        let prev_total = progress
            .lock()
            .map(|g| g.total_bytes)
            .unwrap_or(0)
            .max(existing);
        set_progress(
            progress,
            component_id,
            "cancelled",
            existing,
            prev_total,
            Some("已取消下载，已保留断点续传缓存，可随时继续安装。".into()),
        );
        error("hydration_cancelled", "已取消运行时组件下载，断点缓存已保留。")
    };
    if cancel.load(Ordering::Acquire) {
        return Err(mark_cancelled(&part_path));
    }
    set_progress(progress, component_id, "downloading", 0, 0, Some("正在智能优选下载节点并建立断点续传连接…".into()));
    let slot_route = progress.clone();
    let cid_route = component_id.to_owned();
    let active_route_label = Arc::new(Mutex::new(String::new()));
    let active_route_for_cb = active_route_label.clone();
    let slot_cb = progress.clone();
    let cid_cb = component_id.to_owned();
    let cancel_cb = cancel.clone();
    let active_route_for_prog = active_route_label.clone();
    let dl_wrapped = match download_mirrors::download_resumable_with_mirrors(
        download_url,
        &part_path,
        60_000,
        2 * 1024 * 1024 * 1024,
        Some(cancel.as_ref()),
        move |route_label| {
            if let Ok(mut g) = active_route_for_cb.lock() {
                *g = route_label.to_owned();
            }
            let existing = slot_route.lock().map(|g| (g.downloaded_bytes, g.total_bytes)).unwrap_or((0, 0));
            set_progress(
                &slot_route,
                &cid_route,
                "downloading",
                existing.0,
                existing.1,
                Some(format!("正在通过 {route_label} 断点下载…")),
            );
        },
        move |done, total| {
            if !cancel_cb.load(Ordering::Acquire) {
                let note = active_route_for_prog
                    .lock()
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("加速节点：{s}"));
                set_progress(&slot_cb, &cid_cb, "downloading", done, total, note);
            }
        },
    ) {
        Ok(r) => r,
        Err(msg) if msg == winhttp_client::DOWNLOAD_CANCELLED_ERR => {
            return Err(mark_cancelled(&part_path));
        }
        Err(msg) => {
            set_progress(progress, component_id, "error", 0, 0, Some(msg.clone()));
            return Err(error("download_failed", &msg));
        }
    };
    let dl = dl_wrapped.receipt;
    let route_used = dl_wrapped.node_label;
    if cancel.load(Ordering::Acquire) {
        return Err(mark_cancelled(&part_path));
    }
    set_progress(
        progress,
        component_id,
        "verifying",
        dl.downloaded_bytes,
        dl.total_bytes,
        Some(if dl.resumed {
            format!("通过 {route_used} 断点续传完成，正在校验归档 SHA-256…")
        } else {
            format!("通过 {route_used} 下载完成，正在校验归档 SHA-256…")
        }),
    );
    let actual_sha = match sha256_file(&part_path) {
        Ok((sha, _)) => sha,
        Err(_) => {
            let msg = "无法读取已下载组件归档。".to_owned();
            set_progress(progress, component_id, "error", dl.downloaded_bytes, dl.total_bytes, Some(msg.clone()));
            return Err(error("hydrate_io_error", &msg));
        }
    };
    if !actual_sha.eq_ignore_ascii_case(expected_sha256.trim()) {
        let _ = fs::remove_file(&part_path);
        let msg = "组件归档 SHA-256 校验不匹配，已删除损坏缓存并拒绝安装。".to_owned();
        set_progress(progress, component_id, "error", dl.downloaded_bytes, dl.total_bytes, Some(msg.clone()));
        return Err(error("sha256_mismatch", &msg));
    }
    set_progress(
        progress,
        component_id,
        "extracting",
        dl.downloaded_bytes,
        dl.total_bytes,
        Some("校验通过，正在原子解压运行时…".into()),
    );
    match hydrate_component_into(runtimes_dir, component_id, &part_path, expected_sha256) {
        Ok(status) => {
            let _ = fs::remove_file(&part_path);
            set_progress(
                progress,
                component_id,
                "done",
                dl.downloaded_bytes,
                dl.total_bytes.max(dl.downloaded_bytes),
                Some(status.detail.clone()),
            );
            Ok(status)
        }
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            set_progress(progress, component_id, "error", dl.downloaded_bytes, dl.total_bytes, Some(err.message.clone()));
            Err(err)
        }
    }
}

impl DesktopRoot {
    pub(crate) fn get_runtime_distribution_status_impl(
        &self,
    ) -> Result<RuntimeDistributionStatus, UiError> {
        let install_dir = default_install_dir();
        let runtimes_dir = default_runtimes_dir();
        Ok(inspect_distribution_status(&install_dir, &runtimes_dir, None))
    }

    pub(crate) fn hydrate_runtime_component_impl(
        &self,
        component_id: &str,
        archive_path: &str,
        expected_sha256: &str,
    ) -> Result<RuntimeComponentStatus, UiError> {
        let runtimes_dir = default_runtimes_dir();
        hydrate_component_into(
            &runtimes_dir,
            component_id.trim(),
            Path::new(archive_path.trim()),
            expected_sha256.trim(),
        )
    }

    pub(crate) fn download_and_hydrate_runtime_component_impl(
        &self,
        component_id: &str,
        download_url: &str,
        expected_sha256: &str,
    ) -> Result<RuntimeComponentStatus, UiError> {
        let runtimes_dir = default_runtimes_dir();
        self.hydration_cancel_flag().store(false, Ordering::Release);
        download_and_hydrate_component_into(
            &runtimes_dir,
            component_id.trim(),
            download_url.trim(),
            expected_sha256.trim(),
            self.hydration_progress_slot(),
            self.hydration_cancel_flag(),
        )
    }

    pub(crate) fn get_runtime_hydration_progress_impl(
        &self,
    ) -> Result<RuntimeHydrationProgress, UiError> {
        Ok(self
            .hydration_progress_slot()
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default())
    }

    pub(crate) fn cancel_runtime_hydration_impl(&self) -> Result<RuntimeHydrationProgress, UiError> {
        self.hydration_cancel_flag().store(true, Ordering::Release);
        let mut guard = self
            .hydration_progress_slot()
            .lock()
            .map_err(|_| error("hydration_unavailable", "无法访问组件下载进度状态。"))?;
        if guard.state != "done" {
            guard.state = "cancelled".into();
            guard.detail = Some("已取消下载，已保留断点续传缓存，可随时继续安装。".into());
        }
        Ok(guard.clone())
    }
}

#[cfg(test)]
#[path = "runtime_distribution_tests.rs"]
mod tests;
