//! Safe resolution and OS-level opening/revealing of original local source files
//! referenced by chat citations.
//!
//! Security guarantees:
//! - Executable and script extensions are unconditionally blocked.
//! - Relative paths resolved against imported/watched folder roots are canonicalized
//!   and verified to remain strictly inside the folder root (zero path traversal).
//! - Launch uses Win32 `ShellExecuteW` directly (never `cmd /c`) or `explorer.exe /select,`.
//! - When an original path was single-file imported or moved, authorized archived raw
//!   bytes (only for safe document/media extensions) can be opened from a read-only
//!   cache copy inside the profile directory.

use crate::kb_store::KbStore;
use memoweave_desktop::{UiError, error};
use memoweave_ingestion::SourceStore;
use memoweave_policy::UseScope;
use std::path::{Component, Path, PathBuf};

const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe",
    "msi",
    "msp",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "scr",
    "com",
    "pif",
    "reg",
    "hta",
    "lnk",
    "dll",
    "sys",
    "drv",
    "ocx",
    "cpl",
    "msc",
    "jar",
    "sh",
    "bash",
    "py",
    "pyw",
    "inf",
    "scf",
    "url",
    "appref-ms",
    "gadget",
    "application",
];

const ARCHIVE_MATERIALIZE_ALLOWLIST: &[&str] = &[
    "pdf",
    "docx",
    "doc",
    "xlsx",
    "xls",
    "csv",
    "pptx",
    "ppt",
    "txt",
    "md",
    "markdown",
    "rtf",
    "png",
    "jpg",
    "jpeg",
    "webp",
    "gif",
    "bmp",
    "wav",
    "mp3",
    "m4a",
    "flac",
    "ogg",
    "opus",
    "aac",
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

pub(crate) fn is_blocked_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    BLOCKED_EXTENSIONS.contains(&lower.as_str())
}

pub(crate) fn is_archive_allowlisted(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    ARCHIVE_MATERIALIZE_ALLOWLIST.contains(&lower.as_str())
}

pub(crate) fn validate_safe_existing_file(path: &Path) -> Result<PathBuf, UiError> {
    if is_blocked_extension(path) {
        return Err(error(
            "blocked_file_type",
            "出于安全保护，不支持直接打开可执行程序或脚本文件。",
        ));
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| {
        error(
            "source_file_not_found",
            "未找到对应的原始本地文件，可能已被移动或删除。",
        )
    })?;
    let meta = std::fs::metadata(&canonical).map_err(|_| {
        error(
            "source_file_not_found",
            "无法读取目标文件信息，请检查文件权限或路径。",
        )
    })?;
    if !meta.is_file() {
        return Err(error("invalid_path", "目标路径不是可打开的文件。"));
    }
    if is_blocked_extension(&canonical) {
        return Err(error(
            "blocked_file_type",
            "出于安全保护，不支持直接打开可执行程序或脚本文件。",
        ));
    }
    Ok(strip_windows_verbatim_prefix(&canonical))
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
    if rel
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
        return None;
    }
    let canonical_root = std::fs::canonicalize(root_path).ok()?;
    let candidate = canonical_root.join(rel);
    if !candidate.exists() {
        return None;
    }
    let canonical_file = std::fs::canonicalize(&candidate).ok()?;
    if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
        return None;
    }
    Some(canonical_file)
}

fn collect_known_folder_roots(kb: &KbStore) -> Vec<(String, String, Option<String>)> {
    let mut out: Vec<(String, String, Option<String>)> = Vec::new();
    if let Ok(rows) = kb.storage_reader().query(|db| {
        db.query_map(
            "SELECT root_path, root_name, files_json FROM kbg_folder_import_plans ORDER BY updated_at_ms DESC LIMIT 40",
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
            "SELECT path, name FROM kbg_watched_folders ORDER BY last_scan_ms DESC LIMIT 40",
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
) -> Result<Option<PathBuf>, UiError> {
    let Some(rec) = sources.find_active_by_display_name(candidate, &UseScope::LongTerm) else {
        return Ok(None);
    };
    let leaf = sanitize_filename_leaf(&rec.display_name);
    let leaf_path = Path::new(&leaf);
    if is_blocked_extension(leaf_path) || !is_archive_allowlisted(leaf_path) {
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
    if reveal_only {
        let arg = format!("/select,{}", display.to_string_lossy());
        std::process::Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .map_err(|_| error("open_file_failed", "无法拉起资源管理器定位该文件。"))?;
        return Ok(());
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

/// Resolves a citation label or file path and opens (or reveals) it in the OS.
pub(crate) fn open_local_source_file(
    kb: &KbStore,
    sources: &SourceStore,
    profile_dir: &Path,
    raw_path_or_label: &str,
    reveal_only: bool,
) -> Result<LocalSourceOpenOutcome, UiError> {
    let trimmed = raw_path_or_label.trim();
    if trimmed.is_empty() {
        return Err(error("invalid_path", "文件路径为空，无法打开。"));
    }

    // 1. Direct absolute disk path
    let direct = Path::new(trimmed);
    let (resolved, from_archive) = if direct.is_absolute() && direct.exists() {
        (validate_safe_existing_file(direct)?, false)
    } else if let Some(found) = find_in_folder_roots(kb, trimmed) {
        (validate_safe_existing_file(&found)?, false)
    } else if let Some(cached) = materialize_from_archive(sources, profile_dir, trimmed)? {
        (cached, true)
    } else {
        return Err(error(
            "source_file_not_found",
            "未找到对应的原始本地文件（可能已移动、删除，或该来源仅保留了文本摘要）。",
        ));
    };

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

    #[test]
    fn blocks_executable_and_script_extensions() {
        let dir = std::env::temp_dir().join(format!("mw-open-sec-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        for ext in ["exe", "BAT", "ps1", "lnk", "js", "cmd", "vbs", "msi"] {
            let p = dir.join(format!("payload.{ext}"));
            std::fs::write(&p, b"test").unwrap();
            let err = validate_safe_existing_file(&p).unwrap_err();
            assert_eq!(err.code, "blocked_file_type", "must block .{ext}");
        }
        let ok_doc = dir.join("summary.docx");
        std::fs::write(&ok_doc, b"PK\x03\x04demo").unwrap();
        let resolved = validate_safe_existing_file(&ok_doc).unwrap();
        assert!(resolved.is_file());
        assert!(!resolved.to_string_lossy().starts_with(r"\\?\"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_parent_traversal_and_resolves_inside_root() {
        let dir = std::env::temp_dir().join(format!("mw-open-root-{}", uuid::Uuid::new_v4()));
        let sub = dir.join("子目录");
        std::fs::create_dir_all(&sub).unwrap();
        let doc = sub.join("周报.md");
        std::fs::write(&doc, b"# report").unwrap();

        assert!(sanitize_relative_path("../secret.txt").is_none());
        assert!(sanitize_relative_path(r"a\..\..\Windows\win.ini").is_none());
        let rel = sanitize_relative_path("子目录/周报.md").unwrap();
        let found = resolve_inside_root(dir.to_str().unwrap(), &rel).unwrap();
        assert!(found.ends_with(Path::new("子目录").join("周报.md")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
