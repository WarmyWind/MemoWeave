//! Track 6A & 6B: Pre-DB-open startup in-place restore applier (with automatic rollback)
//! and background scheduled remote backup runner (clean condvar shutdown on Drop).
use crate::desktop_root::DesktopRoot;
use memoweave_desktop::RestoreNotice;
use memoweave_storage::{
    ProfileKey,
    backup_crypto::verify_archive_fast_manifest,
    sqlite_health::verify_sqlite_file,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, UNIX_EPOCH},
};
use uuid::Uuid;

pub(crate) const PENDING_RESTORE_MARKER: &str = ".pending-restore.json";
pub(crate) const LAST_RESTORE_NOTICE_FILE: &str = ".last-restore-notice.json";
pub(crate) const DEFAULT_LOCAL_BACKUP_KEEP_COUNT: usize = 7;
pub(crate) const DEFAULT_LOCAL_BACKUP_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(crate) const DEFAULT_ROLLBACK_KEEP_COUNT: usize = 2;
const STALE_TEMP_MAX_AGE_SECS: u64 = 3_600;
const STALE_CORRUPT_BACKUP_MIN_AGE_SECS: u64 = 60;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BackupRotationReport {
    pub kept: u32,
    pub removed: u32,
    pub corrupt_removed: u32,
    pub temp_removed: u32,
    pub reclaimed_bytes: u64,
}

#[derive(Deserialize)]
struct PendingRestoreMarker {
    backup_id: String,
    staged_dir: String,
    #[serde(default)]
    rollback_dir: String,
}

#[derive(Deserialize)]
struct ProfileHeaderId {
    profile: Uuid,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn is_safe_dot_dir(name: &str, prefix: &str) -> bool {
    !name.is_empty()
        && name.starts_with(prefix)
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
}

fn write_notice(profile_dir: &Path, backup_id: String, rolled_back: bool, message: impl Into<String>) {
    let notice = RestoreNotice {
        backup_id,
        restored_at_ms: now_ms(),
        rolled_back,
        message: message.into(),
    };
    if let Ok(bytes) = serde_json::to_vec_pretty(&notice) {
        let tmp = profile_dir.join(".last-restore-notice.tmp");
        let write_ok = fs::File::create(&tmp).and_then(|mut f| {
            f.write_all(&bytes)?;
            f.sync_all()
        });
        if write_ok.is_ok() {
            let _ = fs::rename(&tmp, profile_dir.join(LAST_RESTORE_NOTICE_FILE));
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

pub(crate) fn read_last_restore_notice(profile_dir: &Path) -> Option<RestoreNotice> {
    let raw = fs::read(profile_dir.join(LAST_RESTORE_NOTICE_FILE)).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub(crate) fn dismiss_last_restore_notice(profile_dir: &Path) -> bool {
    let p = profile_dir.join(LAST_RESTORE_NOTICE_FILE);
    if p.is_file() {
        fs::remove_file(&p).is_ok()
    } else {
        false
    }
}

fn known_aead_purpose(lower_name: &str) -> Option<String> {
    let fixed = match lower_name {
        "identity.aead" => Some("OPS-profile-identity-v1"),
        "profile-ready.aead" => Some("OPS-profile-ready-v1"),
        "policy.aead" => Some("POL-intents"),
        "saved-proofs.aead" => Some("OPS-saved-proofs-v1"),
        "global-control.aead" => Some("root-global-control-v1"),
        "backup-meta.aead" => Some("OPS-backup-meta-v1"),
        "backup-remote.aead" => Some("OPS-backup-remote-v1"),
        "proactive-audio.aead" => Some("WAC-proactive-audio-v1"),
        "external-agents-scan.aead" => Some("MDL-EXT-SCAN-v1"),
        "llm-settings.aead" => Some("MDL-LLM-v1"),
        "llm-probe-status.aead" => Some("MDL-LLM-PROBE-v1"),
        "phone-sync-listener.aead" => Some("SYN-phone-sync-listener-v1"),
        "system-reminders.aead" => Some("NTF-reminders-v1"),
        "external-harness-auth.aead" => Some("desktop-harness-auth-v1"),
        "external-harness-prefs.aead" => Some("desktop-harness-prefs-v1"),
        "onboarding.aead" => Some("UIW-onboarding-v1"),
        "agent-selection.aead" => Some("MDL-agent-selection-v1"),
        "chat-sessions.aead" => Some("desktop-chat-sessions-v1"),
        "confirmed-people-meta.aead" => Some("desktop-people-meta-v1"),
        "notifications-ack.aead" => Some("desktop-notices-ack-v1"),
        "managed-backups.aead" => Some("LIF-managed-backups-v1"),
        "source-custody.aead" => Some("OPS-primary-source-custody-v1"),
        "work-custody.aead" => Some("OPS-primary-work-custody-v1"),
        _ => None,
    };
    if let Some(purpose) = fixed {
        return Some(purpose.to_owned());
    }
    let stem = lower_name.strip_suffix(".aead")?;
    if !stem.is_ascii() {
        return None;
    }
    if let Some(op) = stem.strip_prefix("activation-")
        && Uuid::parse_str(op).is_ok()
    {
        return Some("OPS-primary-activation-stage-v1".to_owned());
    }
    if let Some(op) = stem.strip_prefix("primary-retirement-")
        && Uuid::parse_str(op).is_ok()
    {
        return Some("OPS-pending-primary-retirement-v1".to_owned());
    }
    if let Some(rest) = stem.strip_prefix("restore-")
        && rest.len() > 37
        && rest.as_bytes()[rest.len() - 37] == b'-'
        && Uuid::parse_str(&rest[rest.len() - 36..]).is_ok()
    {
        let kind = &rest[..rest.len() - 37];
        if !kind.is_empty() {
            return Some(format!("OPS-source-restore-{kind}-v1"));
        }
    }
    if let Some(rest) = stem.strip_prefix("handoff-")
        && rest.len() > 37
        && rest.as_bytes()[36] == b'-'
        && Uuid::parse_str(&rest[..36]).is_ok()
    {
        let kind = &rest[37..];
        if !kind.is_empty() {
            return Some(format!("OPS-local-handoff-{kind}-v1"));
        }
    }
    None
}

fn verify_aead_tree(dir: &Path, key: &ProfileKey, depth: usize, top_level: bool) -> Result<(), String> {
    if depth > 8 {
        return Err("受保护文件目录层级过深。".into());
    }
    let entries = fs::read_dir(dir).map_err(|_| "无法遍历资料目录以校验受保护文件。".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "无法读取资料目录条目。".to_owned())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|_| format!("无法读取文件属性：{name}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!("资料目录不允许包含符号链接：{name}"));
        }
        let lower = name.to_ascii_lowercase();
        if meta.is_file() {
            if !lower.ends_with(".aead") {
                continue;
            }
            let purpose = known_aead_purpose(&lower)
                .ok_or_else(|| format!("发现无法使用当前资料密钥核验的受保护文件：{name}"))?;
            let doc = key
                .protected_document(path, &purpose)
                .map_err(|_| format!("受保护文件 {name} 密钥派生失败。"))?;
            match doc.read() {
                Ok(Some(_)) => {}
                _ => {
                    return Err(format!("受保护文件 {name} 密钥校验或解密失败。"));
                }
            }
        } else if meta.is_dir() {
            if top_level {
                if lower == "primary-activation" {
                    verify_aead_tree(&path, key, depth + 1, false)?;
                }
            } else if lower != "blobs" {
                verify_aead_tree(&path, key, depth + 1, false)?;
            }
        }
    }
    Ok(())
}

pub(super) fn verify_aead_files_in_dir(dir: &Path, key: &ProfileKey) -> Result<(), String> {
    verify_aead_tree(dir, key, 0, true)
}

fn verify_profile_dir_db(dir: &Path, full_integrity: bool) -> Result<(), String> {
    let db_path = dir.join("main.db");
    let key_path = dir.join("profile-key.dpapi");
    let hdr_path = dir.join("profile-header.json");
    if !db_path.is_file() || !key_path.is_file() || !hdr_path.is_file() {
        return Err("缺少核心数据库、密钥或资料头元数据文件。".into());
    }
    let hdr_bytes = fs::read(&hdr_path).map_err(|_| "无法读取资料头元数据。".to_owned())?;
    let hdr: ProfileHeaderId =
        serde_json::from_slice(&hdr_bytes).map_err(|_| "资料头元数据损坏。".to_owned())?;
    let key = ProfileKey::load_or_create_dpapi(dir, hdr.profile)
        .map_err(|_| "无法解封资料库密钥。".to_owned())?;
    let db_key = key.database_key().map_err(|_| "无法派生数据库密钥。".to_owned())?;
    let (ok, msg) = verify_sqlite_file(&db_path, &db_key, full_integrity)
        .map_err(|_| "数据库无法打开或解密失败。".to_owned())?;
    if !ok {
        return Err(format!("数据库完整性校验失败：{msg}"));
    }
    verify_aead_files_in_dir(dir, &key)?;
    Ok(())
}

fn clear_sqlite_sidecars(profile_dir: &Path) {
    for suffix in ["main.db-wal", "main.db-shm", "main.db-journal"] {
        let p = profile_dir.join(suffix);
        if p.exists() {
            let _ = fs::remove_file(p);
        }
    }
}

pub(super) fn copy_dir_recursive_safe(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|_| "无法创建回滚保护子目录。".to_owned())?;
    let entries = fs::read_dir(src).map_err(|_| "无法读取待备份子目录。".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "无法遍历待备份子目录。".to_owned())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| "无法读取文件属性。".to_owned())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let target = dst.join(&name);
        if meta.is_dir() {
            copy_dir_recursive_safe(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target).map_err(|_| "无法保存子目录回滚副本。".to_owned())?;
        }
    }
    Ok(())
}

fn copy_missing_dir_recursive_safe(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|_| "无法创建回滚保护子目录。".to_owned())?;
    let entries = fs::read_dir(src).map_err(|_| "无法读取待备份子目录。".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "无法遍历待备份子目录。".to_owned())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| "无法读取文件属性。".to_owned())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let target = dst.join(&name);
        if meta.is_dir() {
            copy_missing_dir_recursive_safe(&path, &target)?;
        } else if meta.is_file() && !target.exists() {
            fs::copy(&path, &target).map_err(|_| "无法补充保存子目录回滚副本。".to_owned())?;
        }
    }
    Ok(())
}

fn ensure_rollback_snapshot(profile_dir: &Path, marker_rollback: &str) -> Result<PathBuf, String> {
    if is_safe_dot_dir(marker_rollback, ".pre-restore-") {
        let existing = profile_dir.join(marker_rollback);
        if existing.is_dir()
            && existing.join("main.db").is_file()
            && existing.join("profile-key.dpapi").is_file()
        {
            // Preserve any companion files created after staging so rollback remains lossless.
            if let Ok(entries) = fs::read_dir(profile_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name == "profile.lock" {
                        continue;
                    }
                    let lower = name.to_ascii_lowercase();
                    if !(lower.ends_with(".aead") || lower.ends_with(".json")) {
                        continue;
                    }
                    let dst = existing.join(&name);
                    if dst.exists() {
                        continue;
                    }
                    let path = entry.path();
                    if let Ok(meta) = fs::symlink_metadata(&path)
                        && meta.is_file()
                        && !meta.file_type().is_symlink()
                    {
                        fs::copy(&path, &dst)
                            .map_err(|_| "无法补充保存原资料伴随文件回滚副本。".to_owned())?;
                    }
                }
            }
            for subdir in ["primary-activation", "blobs"] {
                let src = profile_dir.join(subdir);
                let dst = existing.join(subdir);
                if let Ok(meta) = fs::symlink_metadata(&src)
                    && meta.is_dir()
                    && !meta.file_type().is_symlink()
                {
                    copy_missing_dir_recursive_safe(&src, &dst)?;
                }
            }
            return Ok(existing);
        }
    }
    let fallback = profile_dir.join(format!(".pre-restore-{}", now_ms()));
    fs::create_dir_all(&fallback).map_err(|_| "无法创建回滚保护目录。".to_owned())?;
    let entries = fs::read_dir(profile_dir).map_err(|_| "无法读取原资料目录。".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "无法遍历原资料目录。".to_owned())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "profile.lock" {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| "无法读取原资料文件属性。".to_owned())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            let lower = name.to_ascii_lowercase();
            if lower == "main.db"
                || lower == "main.db-wal"
                || lower == "main.db-shm"
                || lower == "main.db-journal"
                || lower == "profile-key.dpapi"
                || lower.ends_with(".aead")
                || lower.ends_with(".json")
            {
                fs::copy(&path, fallback.join(&name))
                    .map_err(|_| "无法保存原资料回滚副本。".to_owned())?;
            }
        } else if meta.is_dir()
            && (name.eq_ignore_ascii_case("primary-activation")
                || name.eq_ignore_ascii_case("blobs"))
        {
            copy_dir_recursive_safe(&path, &fallback.join(&name))?;
        }
    }
    Ok(fallback)
}

fn remove_stale_companions(profile_dir: &Path, incoming_dir: &Path) -> Result<(), String> {
    let mut incoming_names = BTreeSet::new();
    let incoming_entries =
        fs::read_dir(incoming_dir).map_err(|_| "无法读取恢复来源目录。".to_owned())?;
    for entry in incoming_entries {
        let entry = entry.map_err(|_| "无法遍历恢复来源目录。".to_owned())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.eq_ignore_ascii_case("profile.lock") {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_file()
            && !meta.file_type().is_symlink()
        {
            incoming_names.insert(name.to_ascii_lowercase());
        }
    }

    let existing_entries =
        fs::read_dir(profile_dir).map_err(|_| "无法读取原资料目录以清理残留文件。".to_owned())?;
    for entry in existing_entries {
        let entry = entry.map_err(|_| "无法遍历原资料目录。".to_owned())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.eq_ignore_ascii_case("profile.lock") {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| "无法读取原资料文件属性。".to_owned())?;
        let lower = name.to_ascii_lowercase();
        if meta.is_file() && !meta.file_type().is_symlink() {
            if (lower.ends_with(".aead") || lower.ends_with(".json"))
                && !incoming_names.contains(&lower)
            {
                fs::remove_file(&path)
                    .map_err(|_| format!("无法移除旧资料伴随文件：{name}"))?;
            }
        } else if meta.is_dir() && !meta.file_type().is_symlink() {
            if lower == "primary-activation" {
                fs::remove_dir_all(&path)
                    .map_err(|_| "无法清理旧资料主激活目录。".to_owned())?;
            } else if lower == "blobs" {
                fs::remove_dir_all(&path)
                    .map_err(|_| "无法清理旧资料媒体块目录。".to_owned())?;
            }
        }
    }
    Ok(())
}

fn atomic_copy_file(src: &Path, dst: &Path, name: &str) -> Result<(), String> {
    let parent = dst
        .parent()
        .ok_or_else(|| "缺少目标恢复目录。".to_owned())?;
    let tmp_path = parent.join(format!(".{name}.restore-tmp"));
    let write_res = (|| -> io::Result<()> {
        let mut reader = fs::File::open(src)?;
        let mut writer = fs::File::create(&tmp_path)?;
        io::copy(&mut reader, &mut writer)?;
        writer.sync_all()?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err("写入恢复临时文件失败。".to_owned());
    }
    fs::rename(&tmp_path, dst).map_err(|_| {
        let _ = fs::remove_file(&tmp_path);
        "原子替换恢复文件失败。".to_owned()
    })
}

fn atomic_copy_dir_into(src: &Path, dst: &Path) -> Result<(), String> {
    let entries = fs::read_dir(src).map_err(|_| "无法读取待恢复暂存目录。".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "无法遍历待恢复暂存目录。".to_owned())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.eq_ignore_ascii_case("profile.lock") {
            continue;
        }
        let src_path = entry.path();
        let meta =
            fs::symlink_metadata(&src_path).map_err(|_| "无法读取待恢复文件属性。".to_owned())?;
        if meta.file_type().is_symlink() {
            return Err(format!("恢复目录不允许包含符号链接：{name}"));
        }
        let dst_path = dst.join(&name);
        if meta.is_dir() {
            fs::create_dir_all(&dst_path).map_err(|_| "无法创建恢复子目录。".to_owned())?;
            atomic_copy_dir_into(&src_path, &dst_path)?;
        } else if meta.is_file() {
            atomic_copy_file(&src_path, &dst_path, &name)?;
        }
    }
    Ok(())
}

fn cleanup_pending(profile_dir: &Path, staged_path: Option<&Path>) {
    let _ = fs::remove_file(profile_dir.join(PENDING_RESTORE_MARKER));
    if let Some(sp) = staged_path
        && sp.is_dir()
    {
        let _ = fs::remove_dir_all(sp);
    }
}

/// Invoked on startup BEFORE SQLite opens `main.db` (while `profile.lock` is held).
pub(crate) fn apply_pending_restore_if_present(profile_dir: &Path) {
    let marker_path = profile_dir.join(PENDING_RESTORE_MARKER);
    if !marker_path.is_file() {
        return;
    }
    let Ok(raw) = fs::read(&marker_path) else {
        let _ = fs::remove_file(&marker_path);
        return;
    };
    let Ok(marker) = serde_json::from_slice::<PendingRestoreMarker>(&raw) else {
        let _ = fs::remove_file(&marker_path);
        write_notice(profile_dir, String::new(), true, "待恢复标记损坏，已跳过并保留原资料库。");
        return;
    };
    if !is_safe_dot_dir(&marker.staged_dir, ".pending-restore-") {
        cleanup_pending(profile_dir, None);
        write_notice(profile_dir, marker.backup_id, true, "待恢复目录路径无效，已保留原资料库。");
        return;
    }
    let staged_path = profile_dir.join(&marker.staged_dir);
    if !staged_path.is_dir() {
        cleanup_pending(profile_dir, None);
        write_notice(profile_dir, marker.backup_id, true, "待恢复暂存目录缺失，已保留原资料库。");
        return;
    }
    if let Err(reason) = verify_profile_dir_db(&staged_path, false) {
        cleanup_pending(profile_dir, Some(&staged_path));
        write_notice(
            profile_dir,
            marker.backup_id,
            true,
            format!("启动前校验待恢复快照失败（{reason}），已自动保留原资料库。"),
        );
        return;
    }
    let rollback_dir = match ensure_rollback_snapshot(profile_dir, &marker.rollback_dir) {
        Ok(dir) => dir,
        Err(reason) => {
            cleanup_pending(profile_dir, Some(&staged_path));
            write_notice(
                profile_dir,
                marker.backup_id,
                true,
                format!("无法保障回滚保护副本（{reason}），已中止恢复并保留原资料库。"),
            );
            return;
        }
    };
    clear_sqlite_sidecars(profile_dir);
    let swap_res = remove_stale_companions(profile_dir, &staged_path)
        .and_then(|()| atomic_copy_dir_into(&staged_path, profile_dir))
        .and_then(|()| {
            #[cfg(test)]
            if staged_path.join(".simulate-swap-corrupt").is_file() {
                let _ = fs::write(profile_dir.join("main.db"), b"simulated-corrupt-after-swap");
            }
            #[cfg(test)]
            if staged_path.join(".simulate-swap-corrupt-aead").is_file() {
                let _ = fs::write(
                    profile_dir.join("saved-proofs.aead"),
                    b"MWDOC01\0corrupt-aead-ciphertext-payload-triggering-rollback",
                );
            }
            verify_profile_dir_db(profile_dir, false)
        });
    if let Err(reason) = swap_res {
        clear_sqlite_sidecars(profile_dir);
        let _ = remove_stale_companions(profile_dir, &rollback_dir);
        let _ = atomic_copy_dir_into(&rollback_dir, profile_dir);
        cleanup_pending(profile_dir, Some(&staged_path));
        write_notice(
            profile_dir,
            marker.backup_id,
            true,
            format!("恢复切换后完整性核验失败（{reason}），已自动从安全副本回滚至原资料库。"),
        );
        return;
    }
    cleanup_pending(profile_dir, Some(&staged_path));
    let _ = prune_old_rollback_snapshots(profile_dir, DEFAULT_ROLLBACK_KEEP_COUNT);
    write_notice(
        profile_dir,
        marker.backup_id,
        false,
        "已在启动时完成加密备份就地恢复，并通过数据库与受保护文件完整性核验。",
    );
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        let Ok(meta) = fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(dir_size_bytes(&p));
        }
    }
    total
}

fn file_mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64)
}

fn file_older_than(meta: &fs::Metadata, min_age: Duration) -> bool {
    if min_age.is_zero() {
        return true;
    }
    meta.modified()
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= min_age)
}

/// Validates local `.mwbackup` archives via O(1)-RAM streaming SHA-256 manifest verification,
/// removes corrupt/truncated archives so they never displace healthy backups, enforces
/// bounded `(keep_latest, max_total_bytes)` retention while ALWAYS preserving at least 1
/// newest valid archive, and cleans up stale temporary backup files.
pub(crate) fn rotate_local_backups_in_dir(
    dir: &Path,
    keep_latest: usize,
    max_total_bytes: u64,
) -> BackupRotationReport {
    rotate_local_backups_with_ages(
        dir,
        keep_latest,
        max_total_bytes,
        Duration::from_secs(STALE_TEMP_MAX_AGE_SECS),
        Duration::from_secs(STALE_CORRUPT_BACKUP_MIN_AGE_SECS),
    )
}

pub(crate) fn rotate_local_backups_with_ages(
    dir: &Path,
    keep_latest: usize,
    max_total_bytes: u64,
    stale_temp_age: Duration,
    stale_corrupt_age: Duration,
) -> BackupRotationReport {
    let mut report = BackupRotationReport::default();
    let Ok(entries) = fs::read_dir(dir) else {
        return report;
    };
    struct ValidBackup {
        path: PathBuf,
        name: String,
        created_at_ms: i64,
        mtime_ms: i64,
        bytes: u64,
    }
    let mut valid = Vec::new();
    let mut corrupt = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".dl-tmp")
            || lower.ends_with(".restore-tmp")
            || (name.starts_with('.') && lower.ends_with(".tmp"))
        {
            if file_older_than(&meta, stale_temp_age) && fs::remove_file(&path).is_ok() {
                report.temp_removed = report.temp_removed.saturating_add(1);
                report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(meta.len());
            }
            continue;
        }
        if !lower.ends_with(".mwbackup") {
            continue;
        }
        match verify_archive_fast_manifest(&path) {
            Ok(verified) => {
                valid.push(ValidBackup {
                    path,
                    name,
                    created_at_ms: verified.header.created_at_ms,
                    mtime_ms: file_mtime_ms(&meta),
                    bytes: verified.archive_bytes,
                });
            }
            Err(_) => {
                let is_old = file_older_than(&meta, stale_corrupt_age);
                corrupt.push((path, meta.len(), is_old));
            }
        }
    }

    // Prune corrupt/truncated archives that are either settled (> min age) or alongside healthy
    // archives (so a corrupt file never occupies a retention slot).
    for (path, len, is_old) in corrupt {
        if is_old && fs::remove_file(&path).is_ok() {
            report.corrupt_removed = report.corrupt_removed.saturating_add(1);
            report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(len);
        }
    }

    // Sort valid backups newest-first by header timestamp, then file mtime, then name.
    valid.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| b.mtime_ms.cmp(&a.mtime_ms))
            .then_with(|| b.name.cmp(&a.name))
    });

    let effective_keep = keep_latest.max(1);
    let mut kept_bytes = 0u64;
    for item in valid {
        let within_count = (report.kept as usize) < effective_keep;
        let within_budget =
            report.kept == 0 || kept_bytes.saturating_add(item.bytes) <= max_total_bytes;
        if within_count && within_budget {
            report.kept = report.kept.saturating_add(1);
            kept_bytes = kept_bytes.saturating_add(item.bytes);
        } else if fs::remove_file(&item.path).is_ok() {
            report.removed = report.removed.saturating_add(1);
            report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(item.bytes);
        }
    }
    report
}

/// Prunes excess `.pre-restore-*` rollback snapshots beyond `keep_latest` while ALWAYS
/// protecting any directory referenced by an active `.pending-restore.json` marker and
/// cleaning orphaned `.restore-tmp` artifacts.
pub(crate) fn prune_old_rollback_snapshots(
    profile_dir: &Path,
    keep_latest: usize,
) -> BackupRotationReport {
    prune_old_rollback_snapshots_with_temp_age(
        profile_dir,
        keep_latest,
        Duration::from_secs(STALE_CORRUPT_BACKUP_MIN_AGE_SECS),
    )
}

pub(crate) fn prune_old_rollback_snapshots_with_temp_age(
    profile_dir: &Path,
    keep_latest: usize,
    stale_temp_age: Duration,
) -> BackupRotationReport {
    let mut report = BackupRotationReport::default();
    let mut protected = BTreeSet::new();
    let marker_path = profile_dir.join(PENDING_RESTORE_MARKER);
    if let Ok(raw) = fs::read(&marker_path)
        && let Ok(marker) = serde_json::from_slice::<PendingRestoreMarker>(&raw)
    {
        if !marker.rollback_dir.is_empty() {
            protected.insert(marker.rollback_dir);
        }
        if !marker.staged_dir.is_empty() {
            protected.insert(marker.staged_dir);
        }
    }
    let Ok(entries) = fs::read_dir(profile_dir) else {
        return report;
    };
    let mut rollbacks: Vec<(i64, i64, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() && name.to_ascii_lowercase().ends_with(".restore-tmp") {
            if file_older_than(&meta, stale_temp_age) && fs::remove_file(&path).is_ok() {
                report.temp_removed = report.temp_removed.saturating_add(1);
                report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(meta.len());
            }
            continue;
        }
        if meta.is_dir() && is_safe_dot_dir(&name, ".pre-restore-") {
            if protected.contains(&name) {
                report.kept = report.kept.saturating_add(1);
                continue;
            }
            let ts_suffix = name
                .strip_prefix(".pre-restore-")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            rollbacks.push((ts_suffix, file_mtime_ms(&meta), name, path));
        }
    }
    rollbacks.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
    });
    let unprotected_keep = keep_latest.saturating_sub(report.kept as usize);
    for (idx, (_, _, _, path)) in rollbacks.into_iter().enumerate() {
        if idx < unprotected_keep {
            report.kept = report.kept.saturating_add(1);
        } else {
            let bytes = dir_size_bytes(&path);
            if fs::remove_dir_all(&path).is_ok() {
                report.removed = report.removed.saturating_add(1);
                report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(bytes);
            }
        }
    }
    report
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ScheduledBackupOutcome {
    SkippedDisabled,
    SkippedNotDue,
    SkippedUnchanged,
    MissingPassphrase,
    Uploaded,
    Failed,
}

/// Computes `(max_mtime_ms, total_size_bytes)` across profile data files, excluding
/// backup metadata/config files so updating `last_upload_ms` never triggers a false dirty loop.
pub(crate) fn profile_dirty_fingerprint(profile_dir: &Path) -> (i64, u64) {
    let mut max_mtime = 0i64;
    let mut total_size = 0u64;
    let Ok(entries) = fs::read_dir(profile_dir) else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with('.')
            || lower == "profile.lock"
            || lower == "backup-remote.aead"
            || lower == "backup-meta.aead"
            || lower.ends_with(".tmp")
            || lower.ends_with(".pending")
            || lower.ends_with("-shm")
        {
            continue;
        }
        let track = lower == "main.db"
            || lower == "main.db-wal"
            || lower.ends_with(".aead")
            || lower.ends_with(".json");
        if !track {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        total_size = total_size.saturating_add(meta.len());
        if let Ok(modified) = meta.modified()
            && let Ok(dur) = modified.duration_since(UNIX_EPOCH)
        {
            let ms = dur.as_millis().min(i64::MAX as u128) as i64;
            if ms > max_mtime {
                max_mtime = ms;
            }
        }
    }
    (max_mtime, total_size)
}

pub(crate) struct RemoteBackupScheduler {
    stop: Arc<(AtomicBool, Mutex<()>, Condvar)>,
    in_flight: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

struct InFlightGuard<'a>(&'a AtomicBool);
impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl RemoteBackupScheduler {
    pub(crate) fn start(root: Weak<DesktopRoot>) -> Self {
        let stop = Arc::new((AtomicBool::new(false), Mutex::new(()), Condvar::new()));
        let in_flight = Arc::new(AtomicBool::new(false));
        let sig = stop.clone();
        let busy = in_flight.clone();
        let handle = thread::Builder::new()
            .name("remote-backup-scheduler".into())
            .spawn(move || {
                let tick = Duration::from_secs(600);
                let (flag, lock, cv) = &*sig;
                while !flag.load(Ordering::Acquire) {
                    let guard = match lock.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    let _ = cv.wait_timeout(guard, tick);
                    if flag.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(owner) = root.upgrade() else {
                        break;
                    };
                    if owner.is_globally_stopped() {
                        continue;
                    }
                    if busy
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        continue;
                    }
                    let _in_flight = InFlightGuard(&busy);
                    let profile_dir = owner.profile().directory();
                    let _ = prune_old_rollback_snapshots(
                        profile_dir,
                        DEFAULT_ROLLBACK_KEEP_COUNT,
                    );
                    let managed_backups_dir = profile_dir.join("backups");
                    if managed_backups_dir.is_dir() {
                        let _ = rotate_local_backups_in_dir(
                            &managed_backups_dir,
                            DEFAULT_LOCAL_BACKUP_KEEP_COUNT,
                            DEFAULT_LOCAL_BACKUP_MAX_BYTES,
                        );
                    }
                    if !owner.is_globally_stopped() {
                        let _ = owner.run_scheduled_remote_backup_if_due(None);
                    }
                }
            })
            .ok();
        Self {
            stop,
            in_flight,
            handle,
        }
    }
}

impl Drop for RemoteBackupScheduler {
    fn drop(&mut self) {
        self.stop.0.store(true, Ordering::Release);
        if let Ok(_g) = self.stop.1.lock() {
            self.stop.2.notify_all();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.in_flight.store(false, Ordering::Release);
    }
}
