//! Safe resolution and OS-level opening/revealing of original local source files
//! referenced by chat citations.
//!
//! Security guarantees:
//! - UNC, verbatim UNC, and device paths (`\\...`, `//...`, `\\?\UNC\...`, `\\.\...`)
//!   are unconditionally rejected BEFORE any `.exists()` or `.canonicalize()` call so
//!   outbound SMB / Net-NTLMv2 hash leakage is impossible.
//! - Direct absolute paths MUST canonicalize strictly inside a registered imported/watched
//!   folder root, managed `<profile_dir>/{exports,cache,artifacts}`, or an exact active
//!   imported source path recorded in MemoWeave's DB.
//! - Direct OS execution (`ShellExecuteW("open", ...)`) is governed by a strict safe
//!   extension allowlist (`SAFE_OPEN_EXTENSIONS`). Files outside the allowlist (e.g.,
//!   `.docm`, `.xlsm`, `.chm`, `.iso`, `.vhdx`, `.msix`, `.appinstaller`, `.exe`, `.bat`,
//!   `.ps1`, `.svg`, `.html`) are refused for direct `open` while `reveal_only`
//!   (`explorer.exe /select,`) remains available for valid confined files.
//! - Launch uses Win32 `ShellExecuteW` directly (never `cmd /c`) or `explorer.exe /select,`.

use crate::kb_store::KbStore;
use memoweave_desktop::{UiError, error};
use memoweave_ingestion::SourceStore;
use memoweave_policy::UseScope;
use std::path::{Component, Path, PathBuf};

/// Strict allowlist of document and media extensions permitted for OS `ShellExecuteW("open")`.
const SAFE_OPEN_EXTENSIONS: &[&str] = &[
    "pdf",
    "docx",
    "xlsx",
    "pptx",
    "txt",
    "md",
    "markdown",
    "csv",
    "json",
    "png",
    "jpg",
    "jpeg",
    "webp",
    "gif",
    "bmp",
    "wav",
    "mp3",
    "m4a",
    "ogg",
    "opus",
    "flac",
    "mp4",
    "webm",
    "rtf",
    "odt",
    "ods",
    "odp",
    "epub",
    "log",
    "yaml",
    "yml",
    "toml",
    "xml",
    "ini",
];

#[derive(Debug, Clone)]
pub struct LocalSourceOpenOutcome {
    pub opened: bool,
    pub resolved_path: String,
    pub from_archive: bool,
    pub message: String,
}

pub(crate) fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Rejects UNC (`\\server\share`, `//server/share`), verbatim (`\\?\...`, `\\?\UNC\...`),
/// device (`\\.\...`), control chars, and Windows root-relative/drive-relative paths
/// BEFORE touching the filesystem (`.exists()` / `.canonicalize()`).
pub(crate) fn is_forbidden_unc_or_device_path(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty()
        || s.chars().any(char::is_control)
        || s.starts_with(r"\\")
        || s.starts_with("//")
        || s.starts_with(r"\/")
        || s.starts_with(r"/\")
    {
        return true;
    }
    let path = Path::new(s);
    if path.is_absolute() {
        #[cfg(windows)]
        {
            let mut comps = path.components();
            let valid_disk = matches!(
                (comps.next(), comps.next()),
                (Some(Component::Prefix(p)), Some(Component::RootDir))
                    if matches!(p.kind(), std::path::Prefix::Disk(_))
            );
            if !valid_disk {
                return true;
            }
        }
        false
    } else {
        // Reject Windows root-relative (\Windows\...) and drive-relative (C:foo) paths
        path.components()
            .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
    }
}

fn is_forbidden_canonical_path(canon: &Path) -> bool {
    let raw = canon.to_string_lossy();
    if raw.starts_with(r"\\?\UNC\") || raw.starts_with(r"\\.\") {
        return true;
    }
    #[cfg(windows)]
    {
        let valid = matches!(
            canon.components().next(),
            Some(Component::Prefix(p))
                if matches!(
                    p.kind(),
                    std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
                )
        );
        if !valid {
            return true;
        }
    }
    false
}

pub(crate) fn is_safe_open_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    SAFE_OPEN_EXTENSIONS.contains(&lower.as_str())
}

fn validate_canonical_file(
    canonical: PathBuf,
    require_safe_open_ext: bool,
) -> Result<PathBuf, UiError> {
    if is_forbidden_canonical_path(&canonical) {
        return Err(error(
            "invalid_path",
            "出于安全保护，不支持访问网络共享路径或系统设备路径。",
        ));
    }
    let meta = std::fs::metadata(&canonical).map_err(|_| {
        error(
            "source_file_not_found",
            "无法读取目标文件信息，请检查文件权限或路径。",
        )
    })?;
    if !meta.is_file() {
        return Err(error("invalid_path", "目标路径不是可打开的文件。"));
    }
    if require_safe_open_ext && !is_safe_open_extension(&canonical) {
        return Err(error(
            "blocked_file_type",
            "出于安全保护，不支持直接打开此类型文件，请改用「在文件夹中显示」定位查看。",
        ));
    }
    Ok(strip_windows_verbatim_prefix(&canonical))
}

pub(crate) fn validate_safe_existing_file(path: &Path) -> Result<PathBuf, UiError> {
    let raw = path.to_string_lossy();
    if is_forbidden_unc_or_device_path(&raw) {
        return Err(error(
            "invalid_path",
            "出于安全保护，不支持访问网络共享路径或系统设备路径。",
        ));
    }
    if !is_safe_open_extension(path) {
        return Err(error(
            "blocked_file_type",
            "出于安全保护，不支持直接打开此类型文件，请改用「在文件夹中显示」定位查看。",
        ));
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| {
        error(
            "source_file_not_found",
            "未找到对应的原始本地文件，可能已被移动或删除。",
        )
    })?;
    validate_canonical_file(canonical, true)
}

fn sanitize_relative_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for seg in trimmed.split('/') {
        let s = seg.trim();
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." {
            return None;
        }
        out.push(s);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn resolve_inside_root(root_path: &str, rel: &Path) -> Option<PathBuf> {
    if is_forbidden_unc_or_device_path(root_path) {
        return None;
    }
    if rel
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return None;
    }
    let canonical_root = std::fs::canonicalize(root_path).ok()?;
    if is_forbidden_canonical_path(&canonical_root) {
        return None;
    }
    let candidate = canonical_root.join(rel);
    let canonical_file = std::fs::canonicalize(&candidate).ok()?;
    if is_forbidden_canonical_path(&canonical_file)
        || !canonical_file.starts_with(&canonical_root)
        || !canonical_file.is_file()
    {
        return None;
    }
    Some(canonical_file)
}

fn collect_known_folder_roots(kb: &KbStore) -> Vec<(String, String, Option<String>)> {
    let mut out: Vec<(String, String, Option<String>)> = Vec::new();
    if let Ok(rows) = kb.storage_reader().query(|db| {
        db.query_map(
            "SELECT root_path, root_name, files_json FROM kbg_folder_import_plans ORDER BY updated_at_ms DESC",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
    }) {
        out.extend(rows);
    }
    if let Ok(rows) = kb.storage_reader().query(|db| {
        db.query_map(
            "SELECT path, name FROM kbg_watched_folders ORDER BY last_scan_ms DESC",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, None)),
        )
    }) {
        for item in rows {
            if !out.iter().any(|existing| existing.0.eq_ignore_ascii_case(&item.0)) {
                out.push(item);
            }
        }
    }
    out
}

/// Checks whether a canonicalized direct disk path resides strictly inside an authorized root:
/// 1. Managed profile output/cache subtrees (`<profile>/exports`, `<profile>/cache`, `<profile>/artifacts`),
/// 2. Any registered imported folder plan root or watched folder root, OR
/// 3. An exact active imported source path recorded in `SourceStore`.
fn is_confined_direct_path(
    kb: &KbStore,
    sources: &SourceStore,
    profile_dir: &Path,
    canonical_target: &Path,
) -> bool {
    if is_forbidden_canonical_path(canonical_target) {
        return false;
    }
    // 1. Managed profile subtrees (excludes <profile_dir> root files like main.db / local-mcp-bridge.json)
    for managed_sub in ["exports", "cache", "artifacts"] {
        let sub_dir = profile_dir.join(managed_sub);
        if let Ok(canon_sub) = std::fs::canonicalize(&sub_dir)
            && !is_forbidden_canonical_path(&canon_sub)
            && canonical_target.starts_with(&canon_sub)
        {
            return true;
        }
    }
    // 2. Registered imported / watched folder roots
    for (root_path, _, _) in collect_known_folder_roots(kb) {
        if is_forbidden_unc_or_device_path(&root_path) {
            continue;
        }
        if let Ok(canon_root) = std::fs::canonicalize(&root_path)
            && !is_forbidden_canonical_path(&canon_root)
            && canonical_target.starts_with(&canon_root)
        {
            return true;
        }
    }
    // 3. Exact active imported source recorded in SourceStore (never leaf-name match!)
    let display_target = strip_windows_verbatim_prefix(canonical_target);
    let display_str = display_target.to_string_lossy();
    if let Some(rec) = sources.find_active_by_display_name(&display_str, &UseScope::LongTerm) {
        let rec_raw = rec.display_name.trim();
        if !is_forbidden_unc_or_device_path(rec_raw)
            && Path::new(rec_raw).is_absolute()
            && std::fs::canonicalize(rec_raw).ok().as_deref() == Some(canonical_target)
        {
            return true;
        }
    }
    false
}

fn find_in_folder_roots(kb: &KbStore, candidate: &str) -> Option<PathBuf> {
    let norm = candidate.trim().replace('\\', "/");
    let rel_exact = sanitize_relative_path(&norm)?;
    let roots = collect_known_folder_roots(kb);
    let leaf = norm.rsplit('/').next().unwrap_or(&norm);

    for (root_path, root_name, files_json) in &roots {
        // 1. Direct relative join against root_path
        if let Some(found) = resolve_inside_root(root_path, &rel_exact) {
            return Some(found);
        }
        // 2. Strip leading "<root_name>/" when display_name includes the folder root name
        let prefix = format!("{}/", root_name.trim().replace('\\', "/"));
        if !prefix.is_empty()
            && let Some(stripped) = norm.strip_prefix(&prefix)
            && let Some(rel_stripped) = sanitize_relative_path(stripped)
            && let Some(found) = resolve_inside_root(root_path, &rel_stripped)
        {
            return Some(found);
        }
        // 3. Match exact rel_path or file_name inside recorded folder plan files_json
        if let Some(raw_files) = files_json
            && let Ok(parsed) = serde_json::from_str::<Vec<serde_json::Value>>(raw_files)
        {
            for item in &parsed {
                let rel_str = item
                    .get("rel_path")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .replace('\\', "/");
                let fname = item
                    .get("file_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let matched = (!rel_str.is_empty()
                    && (rel_str.eq_ignore_ascii_case(&norm)
                        || norm.ends_with(&format!("/{rel_str}"))))
                    || (!fname.is_empty() && fname.eq_ignore_ascii_case(leaf));
                if matched
                    && let Some(rel_p) = sanitize_relative_path(&rel_str)
                    && let Some(found) = resolve_inside_root(root_path, &rel_p)
                {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn sanitize_filename_leaf(raw: &str) -> String {
    let leaf = raw.replace('\\', "/");
    let leaf = leaf.rsplit('/').next().unwrap_or("source");
    let mut cleaned: String = leaf
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.is_empty() {
        "source.txt".to_owned()
    } else if cleaned.chars().count() > 96 {
        let ext = Path::new(&cleaned)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let stem: String = cleaned.chars().take(80).collect();
        format!("{stem}{ext}")
    } else {
        cleaned
    }
}

fn materialize_from_archive(
    sources: &SourceStore,
    profile_dir: &Path,
    candidate: &str,
    exact_match_only: bool,
) -> Result<Option<PathBuf>, UiError> {
    let Some(rec) = sources.find_active_by_display_name(candidate, &UseScope::LongTerm) else {
        return Ok(None);
    };
    if exact_match_only {
        let rec_norm = rec.display_name.trim().replace('\\', "/");
        let cand_norm = candidate.trim().replace('\\', "/");
        if !rec_norm.eq_ignore_ascii_case(&cand_norm) {
            return Ok(None);
        }
    }
    let leaf = sanitize_filename_leaf(&rec.display_name);
    let leaf_path = Path::new(&leaf);
    if !is_safe_open_extension(leaf_path) {
        return Ok(None);
    }
    let Ok(bytes) = sources.display_raw_bytes(&rec.source, &UseScope::LongTerm) else {
        return Ok(None);
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    let cache_dir = profile_dir.join("cache").join("opened-sources");
    std::fs::create_dir_all(&cache_dir).map_err(|_| {
        error(
            "archive_open_failed",
            "无法创建本地预览缓存目录以打开归档副本。",
        )
    })?;
    let hash_prefix: String = rec.content_sha256.chars().take(12).collect();
    let target = cache_dir.join(format!("{hash_prefix}_{leaf}"));
    if !target.exists() {
        std::fs::write(&target, &bytes).map_err(|_| {
            error(
                "archive_open_failed",
                "无法写出归档文件副本，请检查磁盘空间。",
            )
        })?;
    }
    let safe = validate_safe_existing_file(&target)?;
    Ok(Some(safe))
}

#[cfg(windows)]
fn launch_os_file(path: &Path, reveal_only: bool) -> Result<(), UiError> {
    let display = strip_windows_verbatim_prefix(path);
    if is_forbidden_unc_or_device_path(&display.to_string_lossy()) {
        return Err(error(
            "invalid_path",
            "出于安全保护，不支持打开网络共享路径或系统设备路径。",
        ));
    }
    if reveal_only {
        let arg = format!("/select,{}", display.to_string_lossy());
        std::process::Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .map_err(|_| error("open_file_failed", "无法拉起资源管理器定位该文件。"))?;
        return Ok(());
    }
    if !is_safe_open_extension(&display) {
        return Err(error(
            "blocked_file_type",
            "出于安全保护，不支持直接打开此类型文件，请改用「在文件夹中显示」定位查看。",
        ));
    }
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::{PCWSTR, w},
    };
    let wide: Vec<u16> = display
        .as_os_str()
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
            SW_SHOWNORMAL,
        )
    };
    if result.0 as usize <= 32 {
        return Err(error(
            "open_file_failed",
            "无法调用系统默认应用打开该文件，请确认已安装对应打开方式。",
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_os_file(_path: &Path, _reveal_only: bool) -> Result<(), UiError> {
    Err(error("open_file_failed", "当前平台暂不支持直接打开本地文件。"))
}

/// Resolves and validates a citation label or confined local path without launching the OS shell.
pub(crate) fn resolve_open_target(
    kb: &KbStore,
    sources: &SourceStore,
    profile_dir: &Path,
    raw_path_or_label: &str,
    reveal_only: bool,
) -> Result<(PathBuf, bool), UiError> {
    let trimmed = raw_path_or_label.trim();
    if trimmed.is_empty() {
        return Err(error("invalid_path", "文件路径为空，无法打开。"));
    }
    // 0. Reject UNC, verbatim UNC, device, and root/drive-relative paths BEFORE any
    //    filesystem call (`.exists()` / `.canonicalize()`) to prevent SMB/Net-NTLMv2 leaks.
    if is_forbidden_unc_or_device_path(trimmed) {
        return Err(error(
            "invalid_path",
            "出于安全保护，不支持打开网络共享路径或系统设备路径。",
        ));
    }

    // 1. Direct local absolute disk path — strictly confined to authorized roots
    let direct = Path::new(trimmed);
    if direct.is_absolute() {
        if let Ok(canonical) = std::fs::canonicalize(direct) {
            if is_forbidden_canonical_path(&canonical) {
                return Err(error(
                    "invalid_path",
                    "出于安全保护，不支持打开网络共享路径或系统设备路径。",
                ));
            }
            if !is_confined_direct_path(kb, sources, profile_dir, &canonical) {
                return Err(error(
                    "path_not_allowed",
                    "出于安全保护，仅支持打开已导入工作目录、已知来源或织记导出目录中的本地文件。",
                ));
            }
            let safe = validate_canonical_file(canonical, !reveal_only)?;
            return Ok((safe, false));
        }
        // If an originally imported single file was moved/deleted, fall back only on exact source path match.
        if let Some(cached) = materialize_from_archive(sources, profile_dir, trimmed, true)? {
            return Ok((cached, true));
        }
        return Err(error(
            "source_file_not_found",
            "未找到对应的原始本地文件（可能已移动、删除，或该来源仅保留了文本摘要）。",
        ));
    }

    // 2. Relative citation resolved strictly inside registered imported/watched folder roots
    if let Some(found) = find_in_folder_roots(kb, trimmed) {
        let safe = validate_canonical_file(found, !reveal_only)?;
        return Ok((safe, false));
    }

    // 3. Authorized archived copy materialized into <profile>/cache/opened-sources/
    if let Some(cached) = materialize_from_archive(sources, profile_dir, trimmed, false)? {
        return Ok((cached, true));
    }

    Err(error(
        "source_file_not_found",
        "未找到对应的原始本地文件（可能已移动、删除，或该来源仅保留了文本摘要）。",
    ))
}

/// Resolves a citation label or file path and opens (or reveals) it in the OS.
pub(crate) fn open_local_source_file(
    kb: &KbStore,
    sources: &SourceStore,
    profile_dir: &Path,
    raw_path_or_label: &str,
    reveal_only: bool,
) -> Result<LocalSourceOpenOutcome, UiError> {
    let (resolved, from_archive) =
        resolve_open_target(kb, sources, profile_dir, raw_path_or_label, reveal_only)?;

    launch_os_file(&resolved, reveal_only)?;
    let resolved_str = resolved.to_string_lossy().into_owned();
    let message = match (from_archive, reveal_only) {
        (false, false) => "已使用系统默认应用打开原文件。".to_owned(),
        (false, true) => "已在资源管理器中定位原文件。".to_owned(),
        (true, false) => "原文件路径不可用，已打开织记本地归档副本。".to_owned(),
        (true, true) => "原文件路径不可用，已在资源管理器中定位归档副本。".to_owned(),
    };
    Ok(LocalSourceOpenOutcome {
        opened: true,
        resolved_path: resolved_str,
        from_archive,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_root::DesktopRoot;
    use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};
    use memoweave_domain::RunId;

    fn open_test_root() -> (tempfile::TempDir, std::sync::Arc<DesktopRoot>) {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {},
            })
            .unwrap()
        else {
            panic!("expected MemorySettings");
        };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        })
        .unwrap();
        (dir, root)
    }

    #[test]
    fn rejects_unc_verbatim_unc_device_and_partial_windows_paths_before_fs_access() {
        let (_dir, root) = open_test_root();
        let forbidden = [
            r"\\attacker.example\share\doc.pdf",
            "//attacker.example/share/doc.pdf",
            r"\/attacker.example\share\doc.pdf",
            r"/\attacker.example\share\doc.pdf",
            r"\\?\UNC\attacker.example\share\doc.pdf",
            r"\\.\C:\Windows\win.ini",
            r"\\.\PhysicalDrive0",
            r"\\?\C:\Windows\win.ini",
            r"\Windows\win.ini",
            "/Windows/win.ini",
            "C:relative.pdf",
            "D:escape.txt",
        ];
        for raw in forbidden {
            assert!(
                is_forbidden_unc_or_device_path(raw),
                "is_forbidden_unc_or_device_path MUST reject {raw:?}"
            );
            let err_val = validate_safe_existing_file(Path::new(raw))
                .expect_err(&format!("validate_safe_existing_file MUST reject {raw:?}"));
            assert_eq!(err_val.code, "invalid_path", "bad code for {raw:?}");

            for reveal in [false, true] {
                let err_open = open_local_source_file(
                    root.kb_store_for_test(),
                    &root.modules_for_test().sources,
                    root.profile().directory(),
                    raw,
                    reveal,
                )
                .expect_err(&format!(
                    "open_local_source_file(reveal={reveal}) MUST reject {raw:?}"
                ));
                assert_eq!(err_open.code, "invalid_path", "bad code for {raw:?}");
            }
        }
    }

    #[test]
    fn enforces_strict_safe_extension_allowlist_and_blocks_dangerous_types() {
        let dir = tempfile::tempdir().unwrap();
        let dangerous = [
            "exe",
            "BAT",
            "ps1",
            "lnk",
            "js",
            "cmd",
            "vbs",
            "msi",
            "docm",
            "xlsm",
            "pptm",
            "chm",
            "iso",
            "vhdx",
            "msix",
            "appinstaller",
            "svg",
            "html",
            "htm",
            "hta",
        ];
        for ext in dangerous {
            let p = dir.path().join(format!("payload.{ext}"));
            std::fs::write(&p, b"test").unwrap();
            assert!(!is_safe_open_extension(&p), ".{ext} must NOT be allowlisted");
            let err = validate_safe_existing_file(&p).unwrap_err();
            assert_eq!(err.code, "blocked_file_type", "must block .{ext}");
        }

        // Extensionless files must also be blocked from direct ShellExecuteW("open")
        let no_ext = dir.path().join("hosts");
        std::fs::write(&no_ext, b"127.0.0.1 localhost").unwrap();
        assert!(!is_safe_open_extension(&no_ext));
        assert_eq!(
            validate_safe_existing_file(&no_ext).unwrap_err().code,
            "blocked_file_type"
        );

        // Safe allowlisted documents and media pass validation
        for ext in ["pdf", "docx", "xlsx", "pptx", "md", "json", "png", "mp3", "mp4", "yaml"] {
            let ok_doc = dir.path().join(format!("summary.{ext}"));
            std::fs::write(&ok_doc, b"demo").unwrap();
            assert!(is_safe_open_extension(&ok_doc), ".{ext} should be allowlisted");
            let resolved = validate_safe_existing_file(&ok_doc).unwrap();
            assert!(resolved.is_file());
            assert!(!resolved.to_string_lossy().starts_with(r"\\?\"));
        }
    }

    #[test]
    fn confines_direct_paths_to_authorized_roots_and_blocks_dangerous_execution_even_when_confined() {
        let (_dir, root) = open_test_root();
        let watched_tmp = tempfile::tempdir().unwrap();
        let watched_dir = watched_tmp.path().join("项目资料");
        std::fs::create_dir_all(&watched_dir).unwrap();

        let safe_doc = watched_dir.join("需求方案.md");
        std::fs::write(&safe_doc, "# spec").unwrap();
        let docm = watched_dir.join("macro.docm");
        std::fs::write(&docm, "macro").unwrap();
        let iso = watched_dir.join("image.iso");
        std::fs::write(&iso, "iso").unwrap();
        let chm = watched_dir.join("help.chm");
        std::fs::write(&chm, "chm").unwrap();
        let msix = watched_dir.join("pkg.msix");
        std::fs::write(&msix, "msix").unwrap();

        // Register watched folder in MemoWeave
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::AddWatchedFolder {
                path: watched_dir.to_string_lossy().into_owned(),
                auto_parse_new: Some(false),
                large_file_threshold_mb: None,
            },
        })
        .unwrap();

        // Unconfined file outside all registered roots and outside managed profile subdirs
        let outside_tmp = tempfile::tempdir().unwrap();
        let outside_file = outside_tmp.path().join("unrelated.txt");
        std::fs::write(&outside_file, "secret").unwrap();
        for reveal in [false, true] {
            let err = open_local_source_file(
                root.kb_store_for_test(),
                &root.modules_for_test().sources,
                root.profile().directory(),
                &outside_file.to_string_lossy(),
                reveal,
            )
            .expect_err("unrelated absolute file outside authorized roots must be refused");
            assert_eq!(err.code, "path_not_allowed");
        }

        // Sensitive JSON directly inside <profile_dir> root (not in exports/ or cache/) must be refused
        let profile_clean = strip_windows_verbatim_prefix(root.profile().directory());
        let bridge_secret = profile_clean.join("local-mcp-bridge.json");
        std::fs::write(&bridge_secret, r#"{"token":"secret"}"#).unwrap();
        let err_secret = open_local_source_file(
            root.kb_store_for_test(),
            &root.modules_for_test().sources,
            root.profile().directory(),
            &bridge_secret.to_string_lossy(),
            false,
        )
        .expect_err("profile root secrets must NOT be openable");
        assert_eq!(err_secret.code, "path_not_allowed");

        // Managed <profile_dir>/exports/ file IS allowed
        let exports_dir = profile_clean.join("exports");
        std::fs::create_dir_all(&exports_dir).unwrap();
        let exported_md = exports_dir.join("export.md");
        std::fs::write(&exported_md, "# export").unwrap();
        let (resolved_exp, from_arch) = resolve_open_target(
            root.kb_store_for_test(),
            &root.modules_for_test().sources,
            root.profile().directory(),
            &exported_md.to_string_lossy(),
            false,
        )
        .expect("managed exports/ markdown file must resolve cleanly");
        assert!(!from_arch);
        assert!(resolved_exp.ends_with("export.md"));

        // Registered watched folder safe doc IS allowed (direct absolute and relative)
        let (resolved_safe, _) = resolve_open_target(
            root.kb_store_for_test(),
            &root.modules_for_test().sources,
            root.profile().directory(),
            &safe_doc.to_string_lossy(),
            false,
        )
        .expect("safe doc inside registered watched folder must resolve");
        assert!(resolved_safe.ends_with("需求方案.md"));

        // Non-allowlisted files (.docm/.iso/.chm/.msix) inside watched folder MUST NOT execute on open,
        // while reveal_only remains permitted for valid confined files.
        for dangerous_file in [&docm, &iso, &chm, &msix] {
            let err = open_local_source_file(
                root.kb_store_for_test(),
                &root.modules_for_test().sources,
                root.profile().directory(),
                &dangerous_file.to_string_lossy(),
                false,
            )
            .expect_err(&format!(
                "direct open MUST block non-allowlisted file {}",
                dangerous_file.display()
            ));
            assert_eq!(err.code, "blocked_file_type");

            let (rev_path, _) = resolve_open_target(
                root.kb_store_for_test(),
                &root.modules_for_test().sources,
                root.profile().directory(),
                &dangerous_file.to_string_lossy(),
                true,
            )
            .expect("reveal_only should still locate valid confined files");
            assert!(rev_path.is_file());
        }
    }

    #[test]
    fn rejects_parent_traversal_and_resolves_inside_root() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("子目录");
        std::fs::create_dir_all(&sub).unwrap();
        let doc = sub.join("周报.md");
        std::fs::write(&doc, b"# report").unwrap();

        assert!(sanitize_relative_path("../secret.txt").is_none());
        assert!(sanitize_relative_path(r"a\..\..\Windows\win.ini").is_none());
        let rel = sanitize_relative_path("子目录/周报.md").unwrap();
        let found = resolve_inside_root(dir.path().to_str().unwrap(), &rel).unwrap();
        assert!(found.ends_with(Path::new("子目录").join("周报.md")));
    }
}
