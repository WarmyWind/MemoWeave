//! Track 6A & 6B: Pre-DB-open startup in-place restore applier (with automatic rollback)
//! and background scheduled remote backup runner (clean condvar shutdown on Drop).
use crate::desktop_root::DesktopRoot;
use memoweave_desktop::RestoreNotice;
use memoweave_storage::{ProfileKey, sqlite_health::verify_sqlite_file};
use serde::{Deserialize, Serialize};
use std::{
    fs,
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
        if fs::write(&tmp, &bytes).is_ok() {
            let _ = fs::rename(&tmp, profile_dir.join(LAST_RESTORE_NOTICE_FILE));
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

fn ensure_rollback_snapshot(profile_dir: &Path, marker_rollback: &str) -> Result<PathBuf, String> {
    if is_safe_dot_dir(marker_rollback, ".pre-restore-") {
        let existing = profile_dir.join(marker_rollback);
        if existing.is_dir()
            && existing.join("main.db").is_file()
            && existing.join("profile-key.dpapi").is_file()
        {
            return Ok(existing);
        }
    }
    let fallback = profile_dir.join(format!(".pre-restore-{}", now_ms()));
    fs::create_dir_all(&fallback).map_err(|_| "无法创建回滚保护目录。".to_owned())?;
    let entries = fs::read_dir(profile_dir).map_err(|_| "无法读取原资料目录。".to_owned())?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "profile.lock" {
            continue;
        }
        let path = entry.path();
        if path.is_file() {
            let lower = name.to_ascii_lowercase();
            if lower == "main.db"
                || lower == "profile-key.dpapi"
                || lower.ends_with(".aead")
                || lower.ends_with(".json")
            {
                fs::copy(&path, fallback.join(&name))
                    .map_err(|_| "无法保存原资料回滚副本。".to_owned())?;
            }
        }
    }
    Ok(fallback)
}

fn atomic_copy_dir_into(src: &Path, dst: &Path) -> Result<(), String> {
    let entries = fs::read_dir(src).map_err(|_| "无法读取待恢复暂存目录。".to_owned())?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "profile.lock" {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        if src_path.is_dir() {
            fs::create_dir_all(&dst_path).map_err(|_| "无法创建恢复子目录。".to_owned())?;
            atomic_copy_dir_into(&src_path, &dst_path)?;
        } else if src_path.is_file() {
            let tmp_path = dst.join(format!(".{name}.restore-tmp"));
            fs::copy(&src_path, &tmp_path).map_err(|_| "写入恢复临时文件失败。".to_owned())?;
            fs::rename(&tmp_path, &dst_path).map_err(|_| {
                let _ = fs::remove_file(&tmp_path);
                "原子替换恢复文件失败。".to_owned()
            })?;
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
    let swap_res = atomic_copy_dir_into(&staged_path, profile_dir).and_then(|()| {
        #[cfg(test)]
        if staged_path.join(".simulate-swap-corrupt").is_file() {
            let _ = fs::write(profile_dir.join("main.db"), b"simulated-corrupt-after-swap");
        }
        verify_profile_dir_db(profile_dir, false)
    });
    if let Err(reason) = swap_res {
        clear_sqlite_sidecars(profile_dir);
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
    write_notice(
        profile_dir,
        marker.backup_id,
        false,
        "已在启动时完成加密备份就地恢复，并通过 SQLite quick_check 完整性核验。",
    );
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
    handle: Option<JoinHandle<()>>,
}

impl RemoteBackupScheduler {
    pub(crate) fn start(root: Weak<DesktopRoot>) -> Self {
        let stop = Arc::new((AtomicBool::new(false), Mutex::new(()), Condvar::new()));
        let sig = stop.clone();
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
                    if !owner.is_globally_stopped() {
                        let _ = owner.run_scheduled_remote_backup_if_due(None);
                    }
                }
            })
            .ok();
        Self { stop, handle }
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
    }
}
