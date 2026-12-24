//! Smart Mainland China download mirror router for app updates & Slim component hydration.
//!
//! Features:
//! - Bundled + remotely hot-updatable `packaging/mirrors.json` (12h local cache).
//! - Concurrent latency racing across China acceleration nodes + GitHub direct fast-path (< 650ms).
//! - Automatic multi-node failover with HTTP Range resume for large installers & runtime packs.
//! - Strict safety: only GitHub URLs (`github.com` / `raw.githubusercontent.com`) are ever rewritten;
//!   loopback test URLs and custom enterprise endpoints are always untouched.
use crate::{
    desktop_root::DesktopRoot,
    runtime_distribution::default_install_dir,
    winhttp_client,
};
use memoweave_desktop::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, atomic::AtomicBool},
    time::{Duration, Instant},
};

pub const REMOTE_MIRRORS_MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/WarmyWind/MemoWeave/main/packaging/mirrors.json";
const DEFAULT_PROBE_URL: &str =
    "https://github.com/WarmyWind/MemoWeave/releases/latest/download/latest.json";
const EMBEDDED_MIRRORS_JSON: &str = include_str!("../../../packaging/mirrors.json");
const DIRECT_FAST_PATH_MS: u64 = 650;
const PROBE_CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const REMOTE_MANIFEST_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const PROBE_TIMEOUT_MS: i32 = 2_800;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MirrorNodeConfig {
    pub id: String,
    pub label: String,
    #[serde(default = "default_region")]
    pub region: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default = "default_priority")]
    pub priority: u32,
}

fn default_region() -> String {
    "cn".into()
}
fn default_kind() -> String {
    "github_prefix".into()
}
fn default_priority() -> u32 {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MirrorManifestFile {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    probe_url: Option<String>,
    #[serde(default)]
    nodes: Vec<MirrorNodeConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DownloadMirrorPrefs {
    /// `"auto" | "direct" | "node:<id>" | "custom"`.
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub custom_prefix: Option<String>,
}

fn default_mode() -> String {
    "auto".into()
}

impl Default for DownloadMirrorPrefs {
    fn default() -> Self {
        Self {
            mode: "auto".into(),
            custom_prefix: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedRoute {
    pub node_id: String,
    pub node_label: String,
    pub is_direct: bool,
    pub url: String,
}

#[derive(Debug, Clone)]
struct CachedProbe {
    probed_at: Instant,
    latencies: HashMap<String, Option<u64>>,
    best_auto_id: String,
}

static PROBE_CACHE: OnceLock<Mutex<Option<CachedProbe>>> = OnceLock::new();

fn probe_cache() -> &'static Mutex<Option<CachedProbe>> {
    PROBE_CACHE.get_or_init(|| Mutex::new(None))
}

fn app_state_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return PathBuf::from(local).join("MemoWeave");
    }
    std::env::temp_dir().join("MemoWeave")
}

fn prefs_file_path() -> PathBuf {
    app_state_dir().join("download-mirror-prefs.json")
}

fn remote_mirrors_cache_path() -> PathBuf {
    app_state_dir().join("mirrors-cache.json")
}

pub(crate) fn load_mirror_prefs() -> DownloadMirrorPrefs {
    let Ok(raw) = fs::read_to_string(prefs_file_path()) else {
        return DownloadMirrorPrefs::default();
    };
    serde_json::from_str::<DownloadMirrorPrefs>(&raw).unwrap_or_default()
}

pub(crate) fn save_mirror_prefs(prefs: &DownloadMirrorPrefs) -> Result<(), UiError> {
    let path = prefs_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|_| error("mirror_io_error", "无法创建下载加速配置目录。"))?;
    }
    let body = serde_json::to_vec_pretty(prefs)
        .map_err(|_| error("mirror_io_error", "无法序列化下载加速配置。"))?;
    fs::write(&path, body).map_err(|_| error("mirror_io_error", "无法保存下载加速配置。"))?;
    Ok(())
}

pub(crate) fn detect_china_mainland_hint() -> bool {
    if chrono::Local::now().offset().local_minus_utc() == 8 * 3600 {
        return true;
    }
    for key in ["LANG", "LC_ALL", "LC_MESSAGES"] {
        if let Ok(val) = std::env::var(key) {
            let lower = val.to_ascii_lowercase();
            if lower.contains("zh_cn") || lower.contains("zh-cn") {
                return true;
            }
        }
    }
    false
}

pub(crate) fn is_github_acceleratable_url(url: &str) -> bool {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://github.com/") || lower.starts_with("https://raw.githubusercontent.com/")
}

fn is_safe_mirror_prefix(prefix: &str) -> bool {
    let p = prefix.trim();
    if !p.starts_with("https://") || p.len() < 12 || p.len() > 256 || p.chars().any(char::is_control) {
        return false;
    }
    let Ok(ep) = winhttp_client::parse_and_validate_remote_url(p) else {
        return false;
    };
    ep.https && !ep.is_loopback
}

fn normalize_prefix(prefix: &str) -> String {
    let p = prefix.trim();
    if p.ends_with('/') {
        p.to_owned()
    } else {
        format!("{p}/")
    }
}

pub(crate) fn rewrite_url_for_node(canonical_url: &str, node: &MirrorNodeConfig) -> Option<String> {
    let target = canonical_url.trim();
    if !is_github_acceleratable_url(target) {
        return if node.kind == "direct" {
            Some(target.to_owned())
        } else {
            None
        };
    }
    match node.kind.as_str() {
        "direct" => Some(target.to_owned()),
        "github_prefix" | "custom" => {
            if !is_safe_mirror_prefix(&node.prefix) {
                return None;
            }
            Some(format!("{}{}", normalize_prefix(&node.prefix), target))
        }
        "release_base" => {
            if !is_safe_mirror_prefix(&node.prefix) {
                return None;
            }
            let prefix = normalize_prefix(&node.prefix);
            if let Some(idx) = target.find("/releases/download/") {
                let tail = &target[idx + "/releases/download/".len()..];
                return Some(format!("{prefix}{tail}"));
            }
            if let Some(idx) = target.find("/releases/latest/download/") {
                let tail = &target[idx + "/releases/latest/download/".len()..];
                return Some(format!("{prefix}latest/{tail}"));
            }
            None
        }
        _ => None,
    }
}

fn sanitize_manifest_nodes(mut nodes: Vec<MirrorNodeConfig>) -> Vec<MirrorNodeConfig> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    nodes.sort_by_key(|n| n.priority);
    for mut n in nodes {
        n.id = n.id.trim().to_owned();
        n.label = n.label.trim().to_owned();
        if n.id.is_empty() || n.label.is_empty() || !seen.insert(n.id.clone()) {
            continue;
        }
        if n.kind == "direct" {
            n.prefix.clear();
            out.push(n);
        } else if matches!(n.kind.as_str(), "github_prefix" | "release_base")
            && is_safe_mirror_prefix(&n.prefix)
        {
            n.prefix = normalize_prefix(&n.prefix);
            out.push(n);
        }
    }
    if !out.iter().any(|n| n.kind == "direct") {
        out.push(MirrorNodeConfig {
            id: "github-direct".into(),
            label: "GitHub 官方直连".into(),
            region: "global".into(),
            kind: "direct".into(),
            prefix: String::new(),
            priority: 100,
        });
    }
    out
}

fn parse_manifest_json(raw: &str) -> Option<(String, Vec<MirrorNodeConfig>)> {
    let parsed = serde_json::from_str::<MirrorManifestFile>(raw).ok()?;
    let nodes = sanitize_manifest_nodes(parsed.nodes);
    if nodes.is_empty() {
        return None;
    }
    let probe = parsed
        .probe_url
        .map(|s| s.trim().to_owned())
        .filter(|s| is_github_acceleratable_url(s))
        .unwrap_or_else(|| DEFAULT_PROBE_URL.to_owned());
    Some((probe, nodes))
}

fn load_local_mirror_catalog(install_dir: &Path) -> (String, Vec<MirrorNodeConfig>, String) {
    let cache_path = remote_mirrors_cache_path();
    if let Ok(raw) = fs::read_to_string(&cache_path)
        && let Some((probe, nodes)) = parse_manifest_json(&raw)
    {
        return (probe, nodes, "remote_cached".into());
    }
    for candidate in [
        install_dir.join("mirrors.json"),
        install_dir.join("packaging/mirrors.json"),
    ] {
        if let Ok(raw) = fs::read_to_string(&candidate)
            && let Some((probe, nodes)) = parse_manifest_json(&raw)
        {
            return (probe, nodes, "bundled".into());
        }
    }
    let (probe, nodes) = parse_manifest_json(EMBEDDED_MIRRORS_JSON).unwrap_or_else(|| {
        (
            DEFAULT_PROBE_URL.to_owned(),
            sanitize_manifest_nodes(Vec::new()),
        )
    });
    (probe, nodes, "builtin".into())
}

fn should_refresh_remote_cache() -> bool {
    let path = remote_mirrors_cache_path();
    let Ok(meta) = fs::metadata(&path) else {
        return true;
    };
    let Ok(modified) = meta.modified() else {
        return true;
    };
    modified
        .elapsed()
        .map(|age| age >= REMOTE_MANIFEST_TTL)
        .unwrap_or(true)
}

fn try_refresh_remote_mirrors(nodes: &[MirrorNodeConfig]) -> Option<(String, Vec<MirrorNodeConfig>)> {
    // Try up to 3 fastest/prioritized nodes (plus direct) to pull updated packaging/mirrors.json.
    let mut attempts: Vec<String> = Vec::new();
    for node in nodes.iter().take(4) {
        if let Some(u) = rewrite_url_for_node(REMOTE_MIRRORS_MANIFEST_URL, node) {
            attempts.push(u);
        }
    }
    if !attempts.iter().any(|u| u == REMOTE_MIRRORS_MANIFEST_URL) {
        attempts.push(REMOTE_MIRRORS_MANIFEST_URL.to_owned());
    }
    for url in attempts {
        if let Ok((status, _, body)) = winhttp_client::send_request_with_body(
            "GET",
            &url,
            None,
            None,
            &[("Accept", "application/json")],
            None,
            2_500,
            64 * 1024,
        ) && (200..300).contains(&status)
            && let Ok(text) = std::str::from_utf8(&body)
            && let Some((probe, parsed_nodes)) = parse_manifest_json(text)
        {
            let cache_path = remote_mirrors_cache_path();
            if let Some(parent) = cache_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&cache_path, text);
            return Some((probe, parsed_nodes));
        }
    }
    None
}

fn probe_single_url(url: &str) -> Option<u64> {
    let started = Instant::now();
    let res = winhttp_client::send_request_with_body(
        "GET",
        url,
        None,
        None,
        &[("Range", "bytes=0-63"), ("Accept", "application/json, */*")],
        None,
        PROBE_TIMEOUT_MS,
        4096,
    );
    match res {
        Ok((status, _, _)) if (200..300).contains(&status) || status == 206 => {
            Some(started.elapsed().as_millis().max(1) as u64)
        }
        _ => None,
    }
}

pub(crate) fn select_best_auto_node(
    nodes: &[MirrorNodeConfig],
    latencies: &HashMap<String, Option<u64>>,
    china_hint: bool,
) -> String {
    let direct_id = nodes
        .iter()
        .find(|n| n.kind == "direct")
        .map(|n| n.id.clone())
        .unwrap_or_else(|| "github-direct".into());
    let direct_ms = latencies.get(&direct_id).copied().flatten();

    let fastest_cn = nodes
        .iter()
        .filter(|n| n.kind != "direct")
        .filter_map(|n| latencies.get(&n.id).copied().flatten().map(|ms| (&n.id, ms)))
        .min_by_key(|(_, ms)| *ms);

    // If direct GitHub is already fast (< 650ms), prefer direct for lowest risk.
    if let Some(dms) = direct_ms
        && dms <= DIRECT_FAST_PATH_MS
    {
        return direct_id;
    }
    if let Some((cn_id, cn_ms)) = fastest_cn {
        match direct_ms {
            None => return cn_id.clone(),
            Some(dms) if cn_ms.saturating_mul(100) <= dms.saturating_mul(75) || china_hint && cn_ms < dms => {
                return cn_id.clone();
            }
            Some(_) => return direct_id,
        }
    }
    if direct_ms.is_some() {
        return direct_id;
    }
    if china_hint
        && let Some(first_cn) = nodes.iter().find(|n| n.kind != "direct")
    {
        return first_cn.id.clone();
    }
    direct_id
}

fn run_concurrent_probe(probe_url: &str, nodes: &[MirrorNodeConfig], china_hint: bool) -> CachedProbe {
    let results: Mutex<HashMap<String, Option<u64>>> = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        for node in nodes {
            let Some(url) = rewrite_url_for_node(probe_url, node) else {
                continue;
            };
            let id = node.id.clone();
            let res_ref = &results;
            scope.spawn(move || {
                let lat = probe_single_url(&url);
                if let Ok(mut guard) = res_ref.lock() {
                    guard.insert(id, lat);
                }
            });
        }
    });
    let latencies = results.into_inner().unwrap_or_default();
    let best_auto_id = select_best_auto_node(nodes, &latencies, china_hint);
    CachedProbe {
        probed_at: Instant::now(),
        latencies,
        best_auto_id,
    }
}

fn get_or_probe(probe_url: &str, nodes: &[MirrorNodeConfig], china_hint: bool, force_probe: bool) -> CachedProbe {
    if !force_probe
        && let Ok(guard) = probe_cache().lock()
        && let Some(cached) = guard.as_ref()
        && cached.probed_at.elapsed() < PROBE_CACHE_TTL
    {
        return cached.clone();
    }
    let fresh = run_concurrent_probe(probe_url, nodes, china_hint);
    if let Ok(mut guard) = probe_cache().lock() {
        *guard = Some(fresh.clone());
    }
    fresh
}

pub(crate) fn inspect_download_mirror_status(probe_now: bool) -> DownloadMirrorStatus {
    let install_dir = default_install_dir();
    let prefs = load_mirror_prefs();
    let china_hint = detect_china_mainland_hint();
    let (mut probe_url, mut nodes, mut source) = load_local_mirror_catalog(&install_dir);
    if (probe_now || should_refresh_remote_cache())
        && let Some((remote_probe, remote_nodes)) = try_refresh_remote_mirrors(&nodes)
    {
        probe_url = remote_probe;
        nodes = remote_nodes;
        source = "remote_cached".into();
    }

    let cached_probe = if probe_now {
        Some(get_or_probe(&probe_url, &nodes, china_hint, true))
    } else {
        probe_cache().lock().ok().and_then(|g| g.clone())
    };

    let (active_node_id, active_node_label, active_latency_ms) = match prefs.mode.as_str() {
        "direct" => {
            let lat = cached_probe
                .as_ref()
                .and_then(|p| p.latencies.get("github-direct").copied().flatten());
            ("github-direct".into(), "GitHub 官方直连".into(), lat)
        }
        "custom" => {
            let label = prefs
                .custom_prefix
                .as_deref()
                .map(|p| format!("自定义镜像（{}）", p.trim_end_matches('/')))
                .unwrap_or_else(|| "自定义镜像".into());
            ("custom".into(), label, None)
        }
        m if m.starts_with("node:") => {
            let target_id = &m["node:".len()..];
            if let Some(found) = nodes.iter().find(|n| n.id == target_id) {
                let lat = cached_probe
                    .as_ref()
                    .and_then(|p| p.latencies.get(&found.id).copied().flatten());
                (found.id.clone(), found.label.clone(), lat)
            } else {
                ("github-direct".into(), "GitHub 官方直连".into(), None)
            }
        }
        _ => {
            let chosen_id = cached_probe
                .as_ref()
                .map(|p| p.best_auto_id.clone())
                .unwrap_or_else(|| {
                    if china_hint {
                        nodes
                            .iter()
                            .find(|n| n.kind != "direct")
                            .map(|n| n.id.clone())
                            .unwrap_or_else(|| "github-direct".into())
                    } else {
                        "github-direct".into()
                    }
                });
            let chosen_label = nodes
                .iter()
                .find(|n| n.id == chosen_id)
                .map(|n| n.label.clone())
                .unwrap_or_else(|| "GitHub 官方直连".into());
            let lat = cached_probe
                .as_ref()
                .and_then(|p| p.latencies.get(&chosen_id).copied().flatten());
            (chosen_id, chosen_label, lat)
        }
    };

    let node_statuses = nodes
        .into_iter()
        .map(|n| {
            let lat = cached_probe
                .as_ref()
                .and_then(|p| p.latencies.get(&n.id).copied().flatten());
            let reachable = cached_probe
                .as_ref()
                .and_then(|p| p.latencies.get(&n.id).map(Option::is_some));
            DownloadMirrorNodeStatus {
                id: n.id,
                label: n.label,
                region: n.region,
                kind: n.kind,
                prefix: n.prefix,
                latency_ms: lat,
                reachable,
            }
        })
        .collect();

    DownloadMirrorStatus {
        mode: prefs.mode,
        custom_prefix: prefs.custom_prefix,
        active_node_id,
        active_node_label,
        active_latency_ms,
        china_hint,
        mirrors_source: source,
        nodes: node_statuses,
    }
}

/// Build an ordered failover route list for a target URL.
/// Non-GitHub URLs (including loopback test servers & enterprise URLs) return a single direct route.
pub(crate) fn build_routes_for_url(canonical_url: &str, allow_probe: bool) -> Vec<ResolvedRoute> {
    let target = canonical_url.trim();
    if !is_github_acceleratable_url(target) {
        return vec![ResolvedRoute {
            node_id: "direct".into(),
            node_label: "直连".into(),
            is_direct: true,
            url: target.to_owned(),
        }];
    }
    let install_dir = default_install_dir();
    let prefs = load_mirror_prefs();
    let china_hint = detect_china_mainland_hint();
    let (probe_url, nodes, _) = load_local_mirror_catalog(&install_dir);

    if prefs.mode == "direct" {
        return vec![ResolvedRoute {
            node_id: "github-direct".into(),
            node_label: "GitHub 官方直连".into(),
            is_direct: true,
            url: target.to_owned(),
        }];
    }

    let mut ordered_nodes: Vec<MirrorNodeConfig> = Vec::new();
    if prefs.mode == "custom"
        && let Some(custom) = prefs.custom_prefix.as_deref().filter(|p| is_safe_mirror_prefix(p))
    {
        ordered_nodes.push(MirrorNodeConfig {
            id: "custom".into(),
            label: "自定义加速镜像".into(),
            region: "custom".into(),
            kind: "custom".into(),
            prefix: normalize_prefix(custom),
            priority: 0,
        });
    } else if let Some(target_id) = prefs.mode.strip_prefix("node:") {
        if let Some(chosen) = nodes.iter().find(|n| n.id == target_id) {
            ordered_nodes.push(chosen.clone());
        }
    }

    if prefs.mode == "auto" {
        let probed = if allow_probe {
            Some(get_or_probe(&probe_url, &nodes, china_hint, false))
        } else {
            probe_cache().lock().ok().and_then(|g| g.clone())
        };
        if let Some(p) = probed {
            let mut scored: Vec<(u8, u64, MirrorNodeConfig)> = nodes
                .iter()
                .map(|n| {
                    let is_best = if n.id == p.best_auto_id { 0 } else { 1 };
                    let lat = p.latencies.get(&n.id).copied().flatten().unwrap_or(99_999);
                    (is_best, lat, n.clone())
                })
                .collect();
            scored.sort_by_key(|(b, lat, n)| (*b, *lat, n.priority));
            for (_, _, n) in scored {
                if !ordered_nodes.iter().any(|x| x.id == n.id) {
                    ordered_nodes.push(n);
                }
            }
        } else {
            for n in &nodes {
                if !ordered_nodes.iter().any(|x| x.id == n.id) {
                    ordered_nodes.push(n.clone());
                }
            }
        }
    } else {
        // Explicit node or custom: still append direct & backups for resilient failover.
        for n in &nodes {
            if !ordered_nodes.iter().any(|x| x.id == n.id) {
                ordered_nodes.push(n.clone());
            }
        }
    }

    let mut routes = Vec::new();
    for node in ordered_nodes {
        if let Some(rewritten) = rewrite_url_for_node(target, &node) {
            routes.push(ResolvedRoute {
                node_id: node.id,
                node_label: node.label,
                is_direct: node.kind == "direct",
                url: rewritten,
            });
        }
    }
    if routes.is_empty() {
        routes.push(ResolvedRoute {
            node_id: "github-direct".into(),
            node_label: "GitHub 官方直连".into(),
            is_direct: true,
            url: target.to_owned(),
        });
    }
    routes
}

#[derive(Debug, Clone)]
pub(crate) struct MirroredDownloadReceipt {
    pub receipt: winhttp_client::ResumableDownloadReceipt,
    pub node_id: String,
    pub node_label: String,
}

/// Download a file with automatic mirror racing, multi-node failover, and HTTP Range resume.
pub(crate) fn download_resumable_with_mirrors(
    canonical_url: &str,
    part_path: &Path,
    timeout_ms: i32,
    max_total_bytes: u64,
    cancel: Option<&AtomicBool>,
    mut on_route: impl FnMut(&str),
    mut on_progress: impl FnMut(u64, u64),
) -> Result<MirroredDownloadReceipt, String> {
    let routes = build_routes_for_url(canonical_url, true);
    let mut last_err = String::new();
    for (idx, route) in routes.iter().enumerate() {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire)) {
            return Err(winhttp_client::DOWNLOAD_CANCELLED_ERR.to_owned());
        }
        let stage_label = if idx == 0 {
            route.node_label.clone()
        } else {
            format!("{}（已自动切换节点断点续传）", route.node_label)
        };
        on_route(&stage_label);
        match winhttp_client::download_resumable_file(
            &route.url,
            part_path,
            timeout_ms,
            max_total_bytes,
            cancel,
            &mut on_progress,
        ) {
            Ok(receipt) => {
                return Ok(MirroredDownloadReceipt {
                    receipt,
                    node_id: route.node_id.clone(),
                    node_label: route.node_label.clone(),
                });
            }
            Err(msg) if msg == winhttp_client::DOWNLOAD_CANCELLED_ERR => return Err(msg),
            Err(msg) => {
                last_err = format!("{}：{}", route.node_label, msg);
            }
        }
    }
    Err(if last_err.is_empty() {
        "所有下载节点均不可用，请检查网络连接。".into()
    } else {
        last_err
    })
}

impl DesktopRoot {
    pub(crate) fn get_download_mirror_status_impl(
        &self,
        probe_now: bool,
    ) -> Result<DownloadMirrorStatus, UiError> {
        Ok(inspect_download_mirror_status(probe_now))
    }

    pub(crate) fn save_download_mirror_config_impl(
        &self,
        mode: &str,
        custom_prefix: Option<&str>,
        probe_now: bool,
    ) -> Result<DownloadMirrorStatus, UiError> {
        let clean_mode = mode.trim().to_owned();
        let clean_prefix = custom_prefix
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_prefix);
        if clean_mode == "custom" {
            let valid = clean_prefix.as_deref().is_some_and(is_safe_mirror_prefix);
            if !valid {
                return Err(error(
                    "invalid_request",
                    "自定义镜像前缀必须是有效的公网 HTTPS 地址（例如 https://mirror.example.com/）。",
                ));
            }
        }
        save_mirror_prefs(&DownloadMirrorPrefs {
            mode: clean_mode,
            custom_prefix: clean_prefix,
        })?;
        Ok(inspect_download_mirror_status(probe_now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_only_github_urls_and_preserves_loopback_and_enterprise_urls() {
        let gh_prefix = MirrorNodeConfig {
            id: "cn-edgeone".into(),
            label: "EdgeOne".into(),
            region: "cn".into(),
            kind: "github_prefix".into(),
            prefix: "https://edgeone.gh-proxy.org/".into(),
            priority: 10,
        };
        let release_bucket = MirrorNodeConfig {
            id: "cn-oss".into(),
            label: "阿里云 OSS".into(),
            region: "cn".into(),
            kind: "release_base".into(),
            prefix: "https://dl.memoweave.cn/releases/".into(),
            priority: 1,
        };

        let gh_url = "https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.67/MemoWeave_0.1.67_x64-setup.exe";
        assert_eq!(
            rewrite_url_for_node(gh_url, &gh_prefix).as_deref(),
            Some("https://edgeone.gh-proxy.org/https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.67/MemoWeave_0.1.67_x64-setup.exe")
        );
        assert_eq!(
            rewrite_url_for_node(gh_url, &release_bucket).as_deref(),
            Some("https://dl.memoweave.cn/releases/v0.1.67/MemoWeave_0.1.67_x64-setup.exe")
        );
        assert_eq!(
            rewrite_url_for_node("http://127.0.0.1:8080/latest.json", &gh_prefix),
            None
        );
        assert_eq!(
            rewrite_url_for_node("https://intranet.corp.example/latest.json", &gh_prefix),
            None
        );
        let routes = build_routes_for_url("http://127.0.0.1:8080/setup.exe", false);
        assert_eq!(routes.len(), 1);
        assert!(routes[0].is_direct);
    }

    #[test]
    fn select_best_auto_node_prefers_fast_direct_and_switches_to_fastest_cn_when_slow() {
        let (_, nodes) = parse_manifest_json(EMBEDDED_MIRRORS_JSON).unwrap();
        // Fast direct (< 650ms) stays on official GitHub direct
        let mut fast_direct = HashMap::new();
        fast_direct.insert("github-direct".into(), Some(220));
        fast_direct.insert("cn-edgeone".into(), Some(180));
        assert_eq!(select_best_auto_node(&nodes, &fast_direct, true), "github-direct");

        // Slow/blocked direct in China automatically selects fastest China node
        let mut slow_cn = HashMap::new();
        slow_cn.insert("github-direct".into(), Some(5200));
        slow_cn.insert("cn-edgeone".into(), Some(920));
        slow_cn.insert("cn-hk".into(), Some(380));
        slow_cn.insert("cn-cdn".into(), Some(540));
        assert_eq!(select_best_auto_node(&nodes, &slow_cn, true), "cn-hk");

        let mut blocked_direct = HashMap::new();
        blocked_direct.insert("github-direct".into(), None);
        blocked_direct.insert("cn-ghproxy-org".into(), Some(450));
        assert_eq!(select_best_auto_node(&nodes, &blocked_direct, true), "cn-ghproxy-org");
    }
}
