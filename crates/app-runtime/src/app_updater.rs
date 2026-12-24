//! Track 10B: Pure-Rust Ed25519 signed update checker & NSIS passive installer launcher.
use crate::{
    backup_recovery::current_app_version,
    desktop_root::DesktopRoot,
    download_mirrors,
    runtime_distribution::{default_install_dir, default_runtimes_dir},
    winhttp_client,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_desktop::*;
use memoweave_storage::zip_extract::sha256_file;
use memoweave_sync::ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const OFFICIAL_GITHUB_REPO: &str = "WarmyWind/MemoWeave";
pub const OFFICIAL_EMBEDDED_ED25519_PUBKEY_B64: &str =
    "VQP7e5R1aZuVQDsgY5TW/Xay89jdfgieK3eyKQbLwJI=";
pub const DEFAULT_GITHUB_FEED_URL: &str =
    "https://github.com/WarmyWind/MemoWeave/releases/latest/download/latest.json";
pub const DEFAULT_GITHUB_RELEASES_API_URL: &str =
    "https://api.github.com/repos/WarmyWind/MemoWeave/releases/latest";
pub const DEFAULT_GITHUB_RELEASES_PAGE_URL: &str =
    "https://github.com/WarmyWind/MemoWeave/releases/latest";
pub(crate) const NSIS_SILENT_UPDATE_ARGS: &[&str] = &["/S", "/UPDATE", "/R"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VerifiedUpdateCandidate {
    pub version: String,
    pub download_url: String,
    pub expected_sha256: String,
    pub signature_verified: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct UpdaterConfig {
    pub pubkey_bytes: Option<[u8; 32]>,
    pub feed_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct UpdateManifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    signature: Option<String>,
    #[serde(default)]
    platforms: Option<std::collections::BTreeMap<String, PlatformEntry>>,
}

#[derive(Debug, Clone, Deserialize)]
struct PlatformEntry {
    url: String,
    #[serde(default)]
    sha256: Option<String>,
    #[serde(default)]
    signature: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubReleaseAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubReleaseAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

fn is_placeholder_feed_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.is_empty() || lower.contains("releases.memoweave.local")
}

fn extract_sha256_digest(raw: Option<&str>) -> String {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return String::new();
    };
    let candidate = s
        .strip_prefix("sha256:")
        .or_else(|| s.strip_prefix("SHA256:"))
        .unwrap_or(s)
        .trim();
    if candidate.len() == 64 && candidate.bytes().all(|b| b.is_ascii_hexdigit()) {
        candidate.to_ascii_lowercase()
    } else {
        String::new()
    }
}

fn parse_update_payload(body: &[u8]) -> Result<UpdateManifest, UiError> {
    if let Ok(manifest) = serde_json::from_slice::<UpdateManifest>(body) {
        return Ok(manifest);
    }
    if let Ok(gh) = serde_json::from_slice::<GitHubReleasePayload>(body) {
        let version = gh
            .tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_owned();
        if version.is_empty() {
            return Err(error("invalid_update_manifest", "GitHub Release 标签版本号无效。"));
        }
        let chosen_asset = gh
            .assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with("x64-setup.exe") && !n.contains("slim")
            })
            .or_else(|| {
                gh.assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with("x64-slim-setup.exe"))
            })
            .or_else(|| {
                gh.assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
            });
        let dl_url = chosen_asset
            .map(|a| a.browser_download_url.clone())
            .or(gh.html_url)
            .unwrap_or_else(|| DEFAULT_GITHUB_RELEASES_PAGE_URL.to_owned());
        let sha256 = chosen_asset
            .map(|a| extract_sha256_digest(a.digest.as_deref()))
            .filter(|s| !s.is_empty());
        return Ok(UpdateManifest {
            version,
            notes: gh.body,
            pub_date: gh.published_at,
            url: Some(dl_url),
            sha256,
            signature: None,
            platforms: None,
        });
    }
    Err(error("invalid_update_manifest", "更新清单 JSON 格式无效。"))
}

fn clean_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

fn decode_hex_bytes(raw: &str) -> Option<Vec<u8>> {
    let s = raw.trim();
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        out.push(u8::from_str_radix(&s[i..i + 2], 16).ok()?);
    }
    Some(out)
}

pub(crate) fn decode_ed25519_pubkey(raw: &str) -> Option<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("REPLACE_IN_CI")
        || trimmed.contains("PLACEHOLDER")
    {
        return None;
    }
    if trimmed.len() == 64
        && let Some(bytes) = decode_hex_bytes(trimmed)
        && let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice())
    {
        return Some(arr);
    }
    let decoded = STANDARD.decode(trimmed).ok()?;
    <[u8; 32]>::try_from(decoded.as_slice()).ok()
}

fn decode_ed25519_signature(raw: &str) -> Option<[u8; 64]> {
    let trimmed = raw.trim();
    if trimmed.len() == 128
        && let Some(bytes) = decode_hex_bytes(trimmed)
        && let Ok(arr) = <[u8; 64]>::try_from(bytes.as_slice())
    {
        return Some(arr);
    }
    let decoded = STANDARD.decode(trimmed).ok()?;
    <[u8; 64]>::try_from(decoded.as_slice()).ok()
}

pub(crate) fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let main = clean.split(['-', '+']).next()?.trim();
    let mut parts = main.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub(crate) fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub(crate) fn canonical_manifest_payload(version: &str, sha256: &str, url: &str) -> String {
    format!("{}\n{}\n{}", version.trim(), sha256.trim(), url.trim())
}

pub(crate) fn verify_ed25519_bytes(pubkey: &[u8; 32], message: &[u8], sig_str: &str) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(pubkey) else {
        return false;
    };
    let Some(sig_bytes) = decode_ed25519_signature(sig_str) else {
        return false;
    };
    let sig = Signature::from_bytes(&sig_bytes);
    vk.verify_strict(message, &sig).is_ok()
}

pub(crate) fn verify_manifest_ed25519(
    pubkey: &[u8; 32],
    version: &str,
    sha256: &str,
    url: &str,
    sig_str: &str,
) -> bool {
    let msg = canonical_manifest_payload(version, sha256, url);
    verify_ed25519_bytes(pubkey, msg.as_bytes(), sig_str)
}

pub(crate) fn validate_production_update_install(
    pinned: Option<&VerifiedUpdateCandidate>,
    download_url: &str,
    expected_sha256: &str,
    _launch_installer: bool,
) -> Result<(), UiError> {
    let clean_url = download_url.trim();
    let clean_sha = expected_sha256.trim().to_ascii_lowercase();
    if clean_sha.len() != 64 || !clean_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error("invalid_request", "安装包 SHA-256 校验值格式无效。"));
    }
    let ep = winhttp_client::parse_and_validate_remote_url(clean_url)
        .map_err(|msg| error("invalid_update_url", &msg))?;
    if !ep.https {
        return Err(error(
            "invalid_update_url",
            "更新安装包仅支持 HTTPS 加密链接，已拒绝非加密 HTTP 地址。",
        ));
    }
    let Some(candidate) = pinned.filter(|c| c.signature_verified) else {
        return Err(error(
            "update_signature_unverified",
            "更新包未通过官方签名校验，已拒绝自动安装，请前往 GitHub Releases 手动下载。",
        ));
    };
    if candidate.download_url.trim() != clean_url
        || !candidate.expected_sha256.eq_ignore_ascii_case(&clean_sha)
    {
        return Err(error(
            "update_signature_unverified",
            "更新包未通过官方签名校验，已拒绝自动安装，请前往 GitHub Releases 手动下载。",
        ));
    }
    Ok(())
}

pub(crate) fn load_updater_config(install_dir: &Path, explicit: Option<&Path>) -> UpdaterConfig {
    let candidates: Vec<PathBuf> = explicit
        .into_iter()
        .map(Path::to_path_buf)
        .chain([
            install_dir.join("updater-config.json"),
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
        let pubkey_raw = val
            .pointer("/plugins/updater/pubkey")
            .or_else(|| val.get("pubkey"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let feed_raw = val
            .get("feed_url")
            .or_else(|| val.pointer("/plugins/updater/endpoints/0"))
            .and_then(|v| v.as_str())
            .map(|s| {
                s.trim()
                    .replace("{{target}}", "windows")
                    .replace("{{arch}}", "x86_64")
            })
            .filter(|s| !s.is_empty());
        let resolved_pk = decode_ed25519_pubkey(pubkey_raw)
            .or_else(|| decode_ed25519_pubkey(OFFICIAL_EMBEDDED_ED25519_PUBKEY_B64));
        return UpdaterConfig {
            pubkey_bytes: resolved_pk,
            feed_url: feed_raw,
        };
    }
    UpdaterConfig {
        pubkey_bytes: decode_ed25519_pubkey(OFFICIAL_EMBEDDED_ED25519_PUBKEY_B64),
        feed_url: None,
    }
}

fn is_slim_installation(install_dir: &Path) -> bool {
    fs::read_to_string(install_dir.join("local-workers.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .is_some_and(|v| {
            v.get("schema_version").and_then(|x| x.as_u64()) == Some(3)
                || v.get("distribution_mode").and_then(|x| x.as_str()) == Some("slim")
        })
}

pub(crate) fn check_app_update_with_config(
    current_version: &str,
    cfg: &UpdaterConfig,
    explicit_feed_url: Option<&str>,
) -> Result<AppUpdateCheckResult, UiError> {
    let updater_configured = cfg.pubkey_bytes.is_some();
    let explicit = explicit_feed_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let configured_feed = cfg
        .feed_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !is_placeholder_feed_url(s))
        .map(str::to_owned);

    let (primary_feed, fallback_github_api) = if let Some(url) = explicit.clone() {
        (url, None)
    } else if let Some(url) = configured_feed {
        let fb = if url == DEFAULT_GITHUB_FEED_URL {
            Some(DEFAULT_GITHUB_RELEASES_API_URL.to_owned())
        } else {
            None
        };
        (url, fb)
    } else {
        (
            DEFAULT_GITHUB_FEED_URL.to_owned(),
            Some(DEFAULT_GITHUB_RELEASES_API_URL.to_owned()),
        )
    };

    let fetch_json = |url: &str, timeout_ms: i32| -> Result<(u16, Vec<u8>), UiError> {
        winhttp_client::parse_and_validate_remote_url(url)
            .map_err(|msg| error("invalid_update_url", &msg))?;
        let (status, _, body) = winhttp_client::send_request_with_body(
            "GET",
            url,
            None,
            None,
            &[
                ("Accept", "application/vnd.github+json, application/json"),
                ("X-GitHub-Api-Version", "2022-11-28"),
            ],
            None,
            timeout_ms,
            512 * 1024,
        )
        .map_err(|msg| error("update_fetch_failed", &msg))?;
        Ok((status, body))
    };

    let prefer_slim = is_slim_installation(&default_install_dir());
    let routes = download_mirrors::build_routes_for_url(&primary_feed, true);
    let mut last_err: Option<UiError> = None;
    let mut saw_404 = false;

    for route in &routes {
        let timeout_ms = if route.is_direct { 15_000 } else { 8_000 };
        let (status, body) = match fetch_json(&route.url, timeout_ms) {
            Ok(pair) => pair,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        if status == 404 {
            saw_404 = true;
            continue;
        }
        if !(200..300).contains(&status) {
            last_err = Some(error(
                "update_fetch_failed",
                &format!("检查更新失败（{} HTTP {status}）。", route.node_label),
            ));
            continue;
        }
        let manifest = match parse_update_payload(&body) {
            Ok(m) => m,
            Err(e) => {
                if !route.is_direct {
                    last_err = Some(e);
                    continue;
                }
                return Err(e);
            }
        };
        let win_plat = manifest.platforms.as_ref().and_then(|p| {
            if prefer_slim {
                p.get("windows-x86_64-slim")
                    .or_else(|| p.get("windows-x86_64"))
                    .or_else(|| p.values().next())
            } else {
                p.get("windows-x86_64").or_else(|| p.values().next())
            }
        });
        let dl_url = win_plat
            .map(|p| p.url.clone())
            .or_else(|| manifest.url.clone())
            .unwrap_or_default();
        let sha256 = win_plat
            .and_then(|p| p.sha256.clone())
            .or_else(|| manifest.sha256.clone())
            .unwrap_or_default();
        let sig = win_plat
            .and_then(|p| p.signature.clone())
            .or_else(|| manifest.signature.clone());
        if !dl_url.is_empty()
            && let Err(msg) = winhttp_client::parse_and_validate_remote_url(&dl_url)
        {
            if !route.is_direct {
                last_err = Some(error("invalid_update_url", &msg));
                continue;
            }
            return Err(error("invalid_update_url", &msg));
        }
        let signature_verified = if let Some(pk) = &cfg.pubkey_bytes {
            match sig.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(sig_val) => {
                    if !verify_manifest_ed25519(pk, &manifest.version, &sha256, &dl_url, sig_val) {
                        let sig_err = error(
                            "invalid_update_signature",
                            "更新清单 Ed25519 签名校验失败，内容可能已被篡改，已拒绝更新。",
                        );
                        if !route.is_direct {
                            last_err = Some(sig_err);
                            continue;
                        }
                        return Err(sig_err);
                    }
                    true
                }
                None => {
                    // Untrusted mirrors must NEVER supply unsigned manifests when a pubkey is configured.
                    if !route.is_direct {
                        last_err = Some(error(
                            "invalid_update_signature",
                            "镜像节点返回的更新清单缺少 Ed25519 签名，已跳过该节点并回退官方源。",
                        ));
                        continue;
                    }
                    if explicit.is_some() {
                        return Err(error(
                            "invalid_update_signature",
                            "更新清单缺少 Ed25519 签名，已拒绝此更新。",
                        ));
                    }
                    false
                }
            }
        } else {
            false
        };
        let update_available = is_newer_version(&manifest.version, current_version);
        let route_note = if download_mirrors::is_github_acceleratable_url(&primary_feed) {
            format!("（节点：{}）", route.node_label)
        } else {
            String::new()
        };
        let message = if update_available {
            format!(
                "发现新版本 v{}（当前 v{}）{route_note}。",
                manifest.version.trim(),
                current_version
            )
        } else {
            format!("当前已是最新版本（v{}）{route_note}。", current_version)
        };
        return Ok(AppUpdateCheckResult {
            current_version: current_version.to_owned(),
            latest_version: Some(manifest.version),
            update_available,
            signature_verified,
            updater_configured,
            pub_date: manifest.pub_date,
            release_notes: manifest.notes,
            download_url: (!dl_url.is_empty()).then_some(dl_url),
            sha256: (!sha256.is_empty()).then_some(sha256),
            mirror_node_label: Some(route.node_label.clone()),
            message,
        });
    }

    if let Some(api_url) = fallback_github_api.as_deref() {
        let (fb_status, fb_body) = fetch_json(api_url, 15_000)?;
        if fb_status == 404 {
            return Ok(AppUpdateCheckResult {
                current_version: current_version.to_owned(),
                latest_version: Some(current_version.to_owned()),
                update_available: false,
                signature_verified: false,
                updater_configured,
                pub_date: None,
                release_notes: None,
                download_url: Some(DEFAULT_GITHUB_RELEASES_PAGE_URL.to_owned()),
                sha256: None,
                mirror_node_label: Some("GitHub 官方 API".into()),
                message: format!(
                    "当前已是最新版本（v{current_version}），GitHub 官方仓库（{OFFICIAL_GITHUB_REPO}）暂无更高版本发布。"
                ),
            });
        }
        if (200..300).contains(&fb_status) {
            let manifest = parse_update_payload(&fb_body)?;
            let dl_url = manifest.url.clone().unwrap_or_default();
            let sha256 = manifest.sha256.clone().unwrap_or_default();
            if !dl_url.is_empty() {
                winhttp_client::parse_and_validate_remote_url(&dl_url)
                    .map_err(|msg| error("invalid_update_url", &msg))?;
            }
            let update_available = is_newer_version(&manifest.version, current_version);
            let message = if update_available {
                format!(
                    "发现新版本 v{}（当前 v{}）（节点：GitHub 官方 API）。",
                    manifest.version.trim(),
                    current_version
                )
            } else {
                format!("当前已是最新版本（v{}）（节点：GitHub 官方 API）。", current_version)
            };
            return Ok(AppUpdateCheckResult {
                current_version: current_version.to_owned(),
                latest_version: Some(manifest.version),
                update_available,
                signature_verified: false,
                updater_configured,
                pub_date: manifest.pub_date,
                release_notes: manifest.notes,
                download_url: (!dl_url.is_empty()).then_some(dl_url),
                sha256: (!sha256.is_empty()).then_some(sha256),
                mirror_node_label: Some("GitHub 官方 API".into()),
                message,
            });
        }
    }

    if saw_404 {
        return Err(error("update_fetch_failed", "检查更新失败（HTTP 404）。"));
    }
    Err(last_err.unwrap_or_else(|| error("update_fetch_failed", "所有更新源均连接失败，请检查网络或切换加速节点。")))
}

pub(crate) fn download_and_install_update_into(
    updates_dir: &Path,
    download_url: &str,
    expected_sha256: &str,
    launch_installer: bool,
) -> Result<AppUpdateInstallResult, UiError> {
    let clean_sha = expected_sha256.trim().to_ascii_lowercase();
    if clean_sha.len() != 64 || !clean_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(error("invalid_request", "安装包 SHA-256 校验值格式无效。"));
    }
    winhttp_client::parse_and_validate_remote_url(download_url.trim())
        .map_err(|msg| error("invalid_update_url", &msg))?;
    fs::create_dir_all(updates_dir)
        .map_err(|_| error("update_io_error", "无法创建更新包下载目录。"))?;
    let short = &clean_sha[..12];
    let part_path = updates_dir.join(format!("memoweave-update-{short}.exe.part"));
    let final_path = updates_dir.join(format!("memoweave-update-{short}.exe"));
    let dl = download_mirrors::download_resumable_with_mirrors(
        download_url.trim(),
        &part_path,
        90_000,
        600 * 1024 * 1024,
        None,
        |_| {},
        |_, _| {},
    )
    .map_err(|msg| error("update_download_failed", &msg))?;
    let (actual_sha, _) = sha256_file(&part_path)
        .map_err(|_| error("update_io_error", "无法读取已下载的更新安装包。"))?;
    if !actual_sha.eq_ignore_ascii_case(&clean_sha) {
        let _ = fs::remove_file(&part_path);
        return Err(error(
            "sha256_mismatch",
            "更新安装包 SHA-256 校验不匹配，已删除损坏文件并拒绝安装。",
        ));
    }
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path)
        .map_err(|_| error("update_io_error", "无法原子提交已校验的更新安装包。"))?;
    let launched = if launch_installer {
        Command::new(&final_path)
            .args(NSIS_SILENT_UPDATE_ARGS)
            .spawn()
            .map_err(|_| error("update_launch_failed", "无法启动静默更新安装程序。"))?;
        true
    } else {
        false
    };
    let display = clean_path(&final_path);
    let route_suffix = if download_mirrors::is_github_acceleratable_url(download_url) {
        format!("（已通过 {} 下载）", dl.node_label)
    } else {
        String::new()
    };
    let message = if launched {
        format!("安装包 SHA-256 校验通过{route_suffix}，已启动静默更新安装程序。")
    } else {
        format!("安装包已下载并通过 SHA-256 完整性校验{route_suffix}，可随时安装。")
    };
    Ok(AppUpdateInstallResult {
        installer_path: display,
        sha256: actual_sha,
        launched,
        mirror_node_label: Some(dl.node_label),
        message,
    })
}

fn read_manifest_app_version(install_dir: &Path) -> Option<String> {
    for rel in ["runtime-components.json", "packaging/runtime-components.json"] {
        let Ok(raw) = fs::read_to_string(install_dir.join(rel)) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(ver) = val
            .get("app_version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(ver.to_owned());
        }
    }
    None
}

impl DesktopRoot {
    pub(crate) fn sync_verified_update_from_check(&self, result: &AppUpdateCheckResult) {
        if result.update_available
            && result.signature_verified
            && let (Some(ver), Some(url), Some(sha)) = (
                result.latest_version.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                result.download_url.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                result.sha256.as_deref().map(str::trim).filter(|s| {
                    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                }),
            )
        {
            self.record_verified_update(Some(VerifiedUpdateCandidate {
                version: ver.to_owned(),
                download_url: url.to_owned(),
                expected_sha256: sha.to_ascii_lowercase(),
                signature_verified: true,
            }));
        } else {
            self.record_verified_update(None);
        }
    }

    pub(crate) fn check_app_update_impl(
        &self,
        feed_url: Option<&str>,
    ) -> Result<AppUpdateCheckResult, UiError> {
        let install_dir = default_install_dir();
        let cfg = load_updater_config(&install_dir, None);
        let compiled = current_app_version();
        let cur = if compiled.trim().is_empty() {
            read_manifest_app_version(&install_dir).unwrap_or(compiled)
        } else {
            compiled
        };
        check_app_update_with_config(&cur, &cfg, feed_url)
    }

    pub(crate) fn download_and_install_update_impl(
        &self,
        download_url: &str,
        expected_sha256: &str,
        launch_installer: bool,
    ) -> Result<AppUpdateInstallResult, UiError> {
        let updates_dir = default_runtimes_dir().join(".updates");
        download_and_install_update_into(&updates_dir, download_url, expected_sha256, launch_installer)
    }
}

#[cfg(test)]
#[path = "app_updater_tests.rs"]
mod tests;
