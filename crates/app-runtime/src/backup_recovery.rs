//! Track 4A + 6: Encrypted `.mwbackup` (`MWBK/1`) backup/verify/restore, startup applier,
//! scheduled remote upload, SQLite health & E2EE WebDAV/S3 SigV4.
#[path = "backup_scheduler.rs"]
mod scheduler;

pub(crate) use scheduler::{
    RemoteBackupScheduler, ScheduledBackupOutcome, apply_pending_restore_if_present,
};

use crate::{desktop_root::DesktopRoot, s3_sigv4, winhttp_client};
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_desktop::*;
use memoweave_storage::{
    ProfileKey,
    backup_crypto::{
        BACKUP_MAGIC_BYTES, BundleFile, generate_recovery_key, open_encrypted_archive,
        validate_bundle_rel_path, validate_recovery_key, verify_archive_fast_manifest,
        write_encrypted_archive,
    },
    sqlite_health::verify_sqlite_file,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::Write as _,
    path::{Component, Path, PathBuf, Prefix},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const BACKUP_META_DOC: &str = "backup-meta.aead";
const BACKUP_META_PURPOSE: &str = "OPS-backup-meta-v1";
const REMOTE_CFG_DOC: &str = "backup-remote.aead";
const REMOTE_CFG_PURPOSE: &str = "OPS-backup-remote-v1";
const MANIFEST_REL_PATH: &str = "_meta/backup-manifest.json";
const MAX_COMPANION_BYTES: u64 = 32 << 20;
const MAX_SUBTREE_FILE_BYTES: u64 = 128 << 20;
const MAX_TOTAL_BUNDLE_BYTES: u64 = 448 << 20;
const MAX_SUBTREE_DEPTH: usize = 8;
pub(crate) const DEFAULT_REMOTE_BACKUP_KEEP_COUNT: usize = 10;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct BackupMeta {
    last_check_ms: Option<i64>,
    last_checkpoint_ms: Option<i64>,
    last_backup_ms: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct BackupPayloadManifest {
    schema_version: u32,
    backup_id: String,
    profile_id: Uuid,
    created_at_ms: i64,
    app_version: String,
    master_key_b64: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct StoredRemoteConfig {
    enabled: bool,
    provider_kind: String,
    endpoint_url: String,
    username: Option<String>,
    secret: Option<String>,
    path_prefix: Option<String>,
    #[serde(default)]
    region: Option<String>,
    #[serde(default)]
    bucket: Option<String>,
    #[serde(default)]
    backup_passphrase: Option<String>,
    auto_interval_hours: u32,
    last_upload_ms: Option<i64>,
    last_upload_backup_id: Option<String>,
    #[serde(default)]
    last_upload_profile_mtime_ms: Option<i64>,
    #[serde(default)]
    last_upload_profile_size_bytes: Option<u64>,
    last_error: Option<String>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn current_app_version() -> String {
    env!("MEMOWEAVE_APP_VERSION").trim().to_owned()
}

fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

fn is_local_absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && !path.components().any(|c| matches!(c, Component::ParentDir))
        && matches!(
            path.components().next(),
            Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
}

fn should_include_companion(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with('.')
        || lower == "profile.lock"
        || lower == "profile-key.dpapi"
        || lower.ends_with(".pending")
        || lower.ends_with(".tmp")
        || lower.ends_with("-wal")
        || lower.ends_with("-shm")
        || lower.ends_with("-journal")
    {
        return false;
    }
    lower.ends_with(".aead") || lower.ends_with(".json")
}

fn is_windows_reserved_segment(seg: &str) -> bool {
    let stem = seg.split('.').next().unwrap_or(seg).to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

fn is_safe_restore_rel_path(rel: &str) -> bool {
    if validate_bundle_rel_path(rel).is_err() || rel.chars().any(char::is_control) {
        return false;
    }
    let lower = rel.to_ascii_lowercase();
    if lower == "profile.lock" || lower == "profile-key.dpapi" {
        return false;
    }
    let mut depth = 0usize;
    for seg in rel.split('/') {
        depth += 1;
        if depth > MAX_SUBTREE_DEPTH + 1
            || seg.is_empty()
            || seg.starts_with('.')
            || seg.ends_with(' ')
            || seg.ends_with('.')
            || is_windows_reserved_segment(seg)
        {
            return false;
        }
    }
    true
}

fn resolve_safe_staged_dest(staging_root: &Path, rel: &str) -> Result<PathBuf, UiError> {
    if !is_safe_restore_rel_path(rel) {
        return Err(error("backup_invalid", "备份包含非法路径。"));
    }
    let mut cur = staging_root.to_path_buf();
    let segments: Vec<&str> = rel.split('/').collect();
    for (idx, seg) in segments.iter().enumerate() {
        cur.push(seg);
        if let Ok(meta) = fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return Err(error("backup_invalid", "恢复目录不允许包含符号链接。"));
        }
        if idx + 1 < segments.len() {
            fs::create_dir_all(&cur)
                .map_err(|_| error("restore_io_error", "无法创建恢复子目录。"))?;
        }
    }
    Ok(cur)
}

fn collect_subtree_files(
    dir: &Path,
    rel_prefix: &str,
    depth: usize,
    remaining_budget: &mut u64,
    out: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), UiError> {
    if depth > MAX_SUBTREE_DEPTH {
        return Ok(());
    }
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return Ok(());
    };
    if !dir_meta.is_dir() || dir_meta.file_type().is_symlink() {
        return Ok(());
    }
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let read_dir = fs::read_dir(dir)
        .map_err(|_| error("backup_io_error", "无法读取资料附属目录。"))?;
    for entry in read_dir {
        let entry = entry.map_err(|_| error("backup_io_error", "无法遍历资料附属目录。"))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if name.starts_with('.')
            || lower.ends_with(".tmp")
            || lower.ends_with(".pending")
            || lower.ends_with("-wal")
            || lower.ends_with("-shm")
            || lower.ends_with("-journal")
        {
            continue;
        }
        entries.push((name, entry.path()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in entries {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = format!("{rel_prefix}/{name}");
        if !is_safe_restore_rel_path(&rel) {
            continue;
        }
        if meta.is_dir() {
            collect_subtree_files(&path, &rel, depth + 1, remaining_budget, out)?;
        } else if meta.is_file() {
            let file_len = meta.len();
            if file_len > MAX_SUBTREE_FILE_BYTES {
                return Err(error(
                    "backup_too_large",
                    "单个附属文件超过备份体积上限，无法打包。",
                ));
            }
            let cost = file_len.saturating_add(rel.len() as u64 + 64);
            if cost > *remaining_budget {
                return Err(error(
                    "backup_too_large",
                    "资料备份总体积超过安全上限，请清理冗余媒体后再导出。",
                ));
            }
            let bytes = fs::read(&path)
                .map_err(|_| error("backup_io_error", "无法读取资料附属文件。"))?;
            *remaining_budget = remaining_budget.saturating_sub(cost);
            out.push((rel, bytes));
        }
    }
    Ok(())
}

fn atomic_write_file(path: &Path, bytes: &[u8]) -> Result<(), UiError> {
    let parent = path
        .parent()
        .ok_or_else(|| error("restore_io_error", "缺少目标父目录。"))?;
    let tmp_path = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(error("restore_io_error", "无法写入恢复标记临时文件。"));
    }
    if fs::rename(&tmp_path, path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(error("restore_io_error", "无法原子提交恢复标记文件。"));
    }
    Ok(())
}

fn extract_manifest_and_db_key(
    files: &[BundleFile],
) -> Result<(BackupPayloadManifest, Zeroizing<[u8; 32]>), UiError> {
    let raw = files
        .iter()
        .find(|f| f.rel_path == MANIFEST_REL_PATH)
        .ok_or_else(|| error("backup_invalid", "恢复密钥错误或备份文件已损坏"))?;
    let manifest: BackupPayloadManifest = serde_json::from_slice(&raw.bytes)
        .map_err(|_| error("backup_invalid", "恢复密钥错误或备份文件已损坏"))?;
    let decoded = Zeroizing::new(
        STANDARD
            .decode(manifest.master_key_b64.trim())
            .map_err(|_| error("backup_invalid", "恢复密钥错误或备份文件已损坏"))?,
    );
    let master: [u8; 32] = decoded
        .as_slice()
        .try_into()
        .map_err(|_| error("backup_invalid", "恢复密钥错误或备份文件已损坏"))?;
    Ok((manifest, Zeroizing::new(master)))
}

fn to_public_remote(cfg: &StoredRemoteConfig) -> RemoteBackupConfig {
    let region = cfg
        .region
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("us-east-1")
        .to_owned();
    RemoteBackupConfig {
        enabled: cfg.enabled,
        provider_kind: if cfg.provider_kind.is_empty() {
            "webdav".into()
        } else {
            cfg.provider_kind.clone()
        },
        endpoint_url: cfg.endpoint_url.clone(),
        username: cfg.username.clone().filter(|s| !s.is_empty()),
        path_prefix: cfg.path_prefix.clone().filter(|s| !s.is_empty()),
        region: Some(region),
        bucket: cfg.bucket.clone().filter(|s| !s.is_empty()),
        auto_interval_hours: cfg.auto_interval_hours,
        has_secret: cfg.secret.as_deref().is_some_and(|s| !s.is_empty()),
        has_backup_passphrase: cfg
            .backup_passphrase
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty()),
        last_upload_ms: cfg.last_upload_ms,
        last_upload_backup_id: cfg.last_upload_backup_id.clone(),
        last_error: cfg.last_error.clone(),
    }
}

impl DesktopRoot {
    fn load_backup_meta(&self) -> BackupMeta {
        self.profile()
            .protected_document(BACKUP_META_DOC, BACKUP_META_PURPOSE)
            .ok()
            .and_then(|doc| doc.read().ok().flatten())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_backup_meta(&self, meta: &BackupMeta) {
        if let Ok(doc) = self.profile().protected_document(BACKUP_META_DOC, BACKUP_META_PURPOSE)
            && let Ok(bytes) = serde_json::to_vec(meta)
        {
            let _ = doc.write(&bytes);
        }
    }

    fn load_remote_config(&self) -> StoredRemoteConfig {
        let mut cfg = self
            .profile()
            .protected_document(REMOTE_CFG_DOC, REMOTE_CFG_PURPOSE)
            .ok()
            .and_then(|doc| doc.read().ok().flatten())
            .and_then(|bytes| serde_json::from_slice::<StoredRemoteConfig>(&bytes).ok())
            .unwrap_or_default();
        if cfg.provider_kind.is_empty() {
            cfg.provider_kind = "webdav".into();
        }
        cfg
    }

    fn save_remote_config_doc(&self, cfg: &StoredRemoteConfig) -> Result<(), UiError> {
        let doc = self
            .profile()
            .protected_document(REMOTE_CFG_DOC, REMOTE_CFG_PURPOSE)
            .map_err(|_| error("backup_storage_error", "无法访问远程备份加密配置。"))?;
        let bytes = Zeroizing::new(
            serde_json::to_vec(cfg)
                .map_err(|_| error("backup_storage_error", "无法序列化远程备份配置。"))?,
        );
        doc.write(&bytes)
            .map_err(|_| error("backup_storage_error", "无法保存远程备份配置。"))
    }

    pub(crate) fn create_encrypted_backup_impl(
        &self,
        output_path: &str,
        recovery_key: Option<&str>,
    ) -> Result<EncryptedBackupReceipt, UiError> {
        let out = PathBuf::from(output_path.trim());
        if !is_local_absolute_path(&out) {
            return Err(error("invalid_path", "备份路径必须是有效的本机绝对路径。"));
        }
        let key = match recovery_key.map(str::trim).filter(|s| !s.is_empty()) {
            Some(supplied) => validate_recovery_key(supplied).map_err(|_| {
                error("invalid_recovery_key", "自定义恢复口令至少需要 12 个字符且不能包含控制字符。")
            })?,
            None => generate_recovery_key(),
        };
        let staging = tempfile::tempdir()
            .map_err(|_| error("backup_io_error", "无法创建临时快照目录。"))?;
        let snap_db = staging.path().join("main.db");
        self.profile()
            .storage()
            .vacuum_into(&snap_db)
            .map_err(|_| error("backup_snapshot_failed", "创建数据库一致性快照失败。"))?;
        let db_bytes = fs::read(&snap_db)
            .map_err(|_| error("backup_io_error", "无法读取数据库快照文件。"))?;
        let backup_id = Uuid::new_v4().to_string();
        let created_at_ms = now_ms();
        let app_version = current_app_version();
        let (profile_id, master) = self.profile().backup_key_material();
        let manifest = BackupPayloadManifest {
            schema_version: 1,
            backup_id: backup_id.clone(),
            profile_id,
            created_at_ms,
            app_version: app_version.clone(),
            master_key_b64: STANDARD.encode(master.as_slice()),
        };
        let manifest_bytes = Zeroizing::new(
            serde_json::to_vec(&manifest)
                .map_err(|_| error("backup_io_error", "无法生成备份清单。"))?,
        );
        let mut files = vec![
            BundleFile {
                rel_path: MANIFEST_REL_PATH.into(),
                bytes: manifest_bytes.to_vec(),
            },
            BundleFile {
                rel_path: "main.db".into(),
                bytes: db_bytes,
            },
        ];
        let mut remaining_budget = MAX_TOTAL_BUNDLE_BYTES.saturating_sub(
            files
                .iter()
                .map(|f| f.bytes.len() as u64 + f.rel_path.len() as u64 + 64)
                .sum::<u64>(),
        );
        let profile_dir = self.profile().directory();
        if let Ok(entries) = fs::read_dir(profile_dir) {
            let mut companions = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !should_include_companion(&name) || !is_safe_restore_rel_path(&name) {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_COMPANION_BYTES {
                    continue;
                }
                if let Ok(bytes) = fs::read(entry.path()) {
                    let cost = bytes.len() as u64 + name.len() as u64 + 64;
                    remaining_budget = remaining_budget.saturating_sub(cost);
                    companions.push((name, bytes));
                }
            }
            companions.sort_by(|a, b| a.0.cmp(&b.0));
            for (name, bytes) in companions {
                files.push(BundleFile { rel_path: name, bytes });
            }
        }
        let mut subtree_files = Vec::new();
        collect_subtree_files(
            &profile_dir.join("blobs"),
            "blobs",
            0,
            &mut remaining_budget,
            &mut subtree_files,
        )?;
        collect_subtree_files(
            &profile_dir.join("primary-activation"),
            "primary-activation",
            0,
            &mut remaining_budget,
            &mut subtree_files,
        )?;
        for (rel_path, bytes) in subtree_files {
            files.push(BundleFile { rel_path, bytes });
        }
        let (header, archive_bytes, sha256) = write_encrypted_archive(
            &out,
            &backup_id,
            created_at_ms,
            &app_version,
            &key,
            &files,
        )
        .map_err(|_| error("backup_write_failed", "加密写入备份归档失败。"))?;
        let mut meta = self.load_backup_meta();
        meta.last_backup_ms = Some(created_at_ms);
        self.save_backup_meta(&meta);
        Ok(EncryptedBackupReceipt {
            path: clean_display_path(&out),
            backup_id: header.backup_id,
            recovery_key: (*key).clone(),
            key_fingerprint: header.key_fingerprint,
            created_at_ms,
            file_count: header.file_count,
            archive_bytes,
            sha256,
        })
    }
}

impl DesktopRoot {
    pub(crate) fn verify_encrypted_backup_impl(
        &self,
        path: &str,
        recovery_key: &str,
    ) -> Result<EncryptedBackupVerification, UiError> {
        let archive_path = Path::new(path.trim());
        if !archive_path.is_file() {
            return Ok(EncryptedBackupVerification {
                valid: false,
                backup_id: None,
                created_at_ms: None,
                app_version: None,
                file_count: 0,
                total_bytes: 0,
                db_integrity_ok: false,
                error: Some("备份文件不存在或无法读取。".into()),
            });
        }
        // Fast streaming manifest + ciphertext SHA-256 check BEFORE PBKDF2 derivation so
        // truncated or bit-rotted archives fail in milliseconds without CPU/UI stall.
        if verify_archive_fast_manifest(archive_path).is_err() {
            return Ok(EncryptedBackupVerification {
                valid: false,
                backup_id: None,
                created_at_ms: None,
                app_version: None,
                file_count: 0,
                total_bytes: 0,
                db_integrity_ok: false,
                error: Some("恢复密钥错误或备份文件已损坏".into()),
            });
        }
        let Ok((header, files)) = open_encrypted_archive(archive_path, recovery_key) else {
            return Ok(EncryptedBackupVerification {
                valid: false,
                backup_id: None,
                created_at_ms: None,
                app_version: None,
                file_count: 0,
                total_bytes: 0,
                db_integrity_ok: false,
                error: Some("恢复密钥错误或备份文件已损坏".into()),
            });
        };
        let Ok((manifest, master)) = extract_manifest_and_db_key(&files) else {
            return Ok(EncryptedBackupVerification {
                valid: false,
                backup_id: Some(header.backup_id),
                created_at_ms: Some(header.created_at_ms),
                app_version: Some(header.app_version),
                file_count: header.file_count,
                total_bytes: header.plaintext_bytes,
                db_integrity_ok: false,
                error: Some("恢复密钥错误或备份文件已损坏".into()),
            });
        };
        let Some(db_file) = files.iter().find(|f| f.rel_path == "main.db") else {
            return Ok(EncryptedBackupVerification {
                valid: false,
                backup_id: Some(header.backup_id),
                created_at_ms: Some(header.created_at_ms),
                app_version: Some(header.app_version),
                file_count: header.file_count,
                total_bytes: header.plaintext_bytes,
                db_integrity_ok: false,
                error: Some("备份缺少核心数据库文件。".into()),
            });
        };
        let staging = tempfile::tempdir()
            .map_err(|_| error("backup_io_error", "无法创建校验临时目录。"))?;
        let mut seen_paths = BTreeSet::new();
        for file in &files {
            if file.rel_path == MANIFEST_REL_PATH {
                continue;
            }
            if !is_safe_restore_rel_path(&file.rel_path)
                || !seen_paths.insert(file.rel_path.to_ascii_lowercase())
            {
                return Ok(EncryptedBackupVerification {
                    valid: false,
                    backup_id: Some(header.backup_id),
                    created_at_ms: Some(header.created_at_ms),
                    app_version: Some(header.app_version),
                    file_count: header.file_count,
                    total_bytes: header.plaintext_bytes,
                    db_integrity_ok: false,
                    error: Some("备份包含非法或重复路径。".into()),
                });
            }
            if file.rel_path.to_ascii_lowercase().ends_with(".aead") {
                let dest = resolve_safe_staged_dest(staging.path(), &file.rel_path)?;
                fs::write(&dest, &file.bytes)
                    .map_err(|_| error("backup_io_error", "无法写入临时校验受保护文件。"))?;
            }
        }
        let db_path = staging.path().join("main.db");
        fs::write(&db_path, &db_file.bytes)
            .map_err(|_| error("backup_io_error", "无法写入临时校验数据库。"))?;
        let profile_key = ProfileKey::from_bytes(manifest.profile_id, *master);
        let db_ok = profile_key
            .database_key()
            .ok()
            .and_then(|k| verify_sqlite_file(&db_path, &k, false).ok())
            .is_some_and(|(ok, _)| ok);
        let aead_res = if db_ok {
            scheduler::verify_aead_files_in_dir(staging.path(), &profile_key)
        } else {
            Ok(())
        };
        let valid = db_ok && aead_res.is_ok();
        let total_bytes: u64 = files.iter().map(|f| f.bytes.len() as u64).sum();
        Ok(EncryptedBackupVerification {
            valid,
            backup_id: Some(header.backup_id),
            created_at_ms: Some(header.created_at_ms),
            app_version: Some(header.app_version),
            file_count: header.file_count,
            total_bytes,
            db_integrity_ok: db_ok,
            error: if !db_ok {
                Some("数据库完整性校验未通过。".into())
            } else {
                aead_res.err()
            },
        })
    }
}

impl DesktopRoot {
    pub(crate) fn restore_encrypted_backup_impl(
        &self,
        path: &str,
        recovery_key: &str,
        target_profile_dir: Option<&str>,
    ) -> Result<EncryptedBackupRestoreResult, UiError> {
        let archive_path = Path::new(path.trim());
        let (header, files) = open_encrypted_archive(archive_path, recovery_key)
            .map_err(|_| error("backup_invalid", "恢复密钥错误或备份文件已损坏"))?;
        let (manifest, master) = extract_manifest_and_db_key(&files)?;
        let staging = tempfile::tempdir()
            .map_err(|_| error("restore_io_error", "无法创建恢复临时目录。"))?;
        let mut restored_files = 0u32;
        let mut seen_paths = BTreeSet::new();
        for file in &files {
            if file.rel_path == MANIFEST_REL_PATH {
                continue;
            }
            if !seen_paths.insert(file.rel_path.to_ascii_lowercase()) {
                return Err(error("backup_invalid", "备份包含重复路径。"));
            }
            let dest = resolve_safe_staged_dest(staging.path(), &file.rel_path)?;
            fs::write(&dest, &file.bytes)
                .map_err(|_| error("restore_io_error", "无法解压恢复文件。"))?;
            restored_files += 1;
        }
        let staged_db = staging.path().join("main.db");
        if !staged_db.is_file() {
            return Err(error("backup_invalid", "备份缺少核心数据库文件。"));
        }
        let profile_key = ProfileKey::from_bytes(manifest.profile_id, *master);
        let db_key = profile_key
            .database_key()
            .map_err(|_| error("backup_invalid", "无法派生数据库校验密钥。"))?;
        let (integrity_ok, _) = verify_sqlite_file(&staged_db, &db_key, true)
            .map_err(|_| error("backup_corrupted", "数据库完整性校验失败，已拒绝恢复。"))?;
        if !integrity_ok {
            return Err(error("backup_corrupted", "数据库完整性校验失败，已拒绝恢复。"));
        }
        scheduler::verify_aead_files_in_dir(staging.path(), &profile_key)
            .map_err(|msg| error("backup_corrupted", &msg))?;
        ProfileKey::write_dpapi_key(staging.path(), manifest.profile_id, &master)
            .map_err(|_| error("restore_key_error", "无法为本机重新封装资料库密钥。"))?;

        if let Some(target_raw) = target_profile_dir.map(str::trim).filter(|s| !s.is_empty()) {
            let target = PathBuf::from(target_raw);
            if !is_local_absolute_path(&target) {
                return Err(error("invalid_path", "目标恢复目录必须是本机绝对路径。"));
            }
            if target.exists() {
                let non_empty = fs::read_dir(&target)
                    .map_err(|_| error("restore_io_error", "无法读取目标恢复目录。"))?
                    .next()
                    .is_some();
                if non_empty {
                    return Err(error(
                        "target_not_empty",
                        "目标目录非空，请选择空目录或新建目录进行恢复。",
                    ));
                }
            } else {
                fs::create_dir_all(&target)
                    .map_err(|_| error("restore_io_error", "无法创建目标恢复目录。"))?;
            }
            copy_dir_files(staging.path(), &target)?;
            return Ok(EncryptedBackupRestoreResult {
                restored_dir: clean_display_path(&target),
                backup_id: header.backup_id,
                file_count: restored_files + 1,
                db_integrity_ok: true,
                requires_restart: false,
            });
        }
        // In-place profile restore: take safety rollback snapshot first, then stage verified copy.
        let profile_dir = self.profile().directory();
        let ts = now_ms();
        let rollback_dir = profile_dir.join(format!(".pre-restore-{ts}"));
        fs::create_dir_all(&rollback_dir)
            .map_err(|_| error("restore_io_error", "无法创建恢复前回滚保护目录。"))?;
        self.profile()
            .storage()
            .vacuum_into(&rollback_dir.join("main.db"))
            .map_err(|_| error("restore_io_error", "无法创建当前数据库回滚副本。"))?;
        for entry in fs::read_dir(profile_dir)
            .map_err(|_| error("restore_io_error", "无法读取原资料目录以创建回滚副本。"))?
        {
            let entry =
                entry.map_err(|_| error("restore_io_error", "无法遍历原资料目录条目。"))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != "profile-key.dpapi" && !should_include_companion(&name) {
                continue;
            }
            let src_path = entry.path();
            let meta = fs::symlink_metadata(&src_path)
                .map_err(|_| error("restore_io_error", "无法读取原资料文件属性。"))?;
            if !meta.is_file() || meta.file_type().is_symlink() {
                continue;
            }
            fs::copy(&src_path, rollback_dir.join(&name))
                .map_err(|_| error("restore_io_error", "无法复制原资料伴随文件至回滚目录。"))?;
        }
        for subdir in ["primary-activation", "blobs"] {
            let src_dir = profile_dir.join(subdir);
            if let Ok(meta) = fs::symlink_metadata(&src_dir)
                && meta.is_dir()
                && !meta.file_type().is_symlink()
            {
                let dst = rollback_dir.join(subdir);
                scheduler::copy_dir_recursive_safe(&src_dir, &dst)
                    .map_err(|msg| error("restore_io_error", &msg))?;
            }
        }
        let pending_dir = profile_dir.join(format!(".pending-restore-{}", header.backup_id));
        if pending_dir.exists() {
            let _ = fs::remove_dir_all(&pending_dir);
        }
        fs::create_dir_all(&pending_dir)
            .map_err(|_| error("restore_io_error", "无法暂存已校验恢复文件。"))?;
        if let Err(err) = copy_dir_files(staging.path(), &pending_dir) {
            let _ = fs::remove_dir_all(&pending_dir);
            return Err(err);
        }
        let marker = serde_json::json!({
            "backup_id": header.backup_id,
            "staged_dir": pending_dir.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            "rollback_dir": rollback_dir.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            "staged_at_ms": ts,
        });
        let marker_bytes = serde_json::to_vec_pretty(&marker)
            .map_err(|_| error("restore_io_error", "无法序列化待恢复标记。"))?;
        if let Err(err) =
            atomic_write_file(&profile_dir.join(scheduler::PENDING_RESTORE_MARKER), &marker_bytes)
        {
            let _ = fs::remove_dir_all(&pending_dir);
            return Err(err);
        }
        Ok(EncryptedBackupRestoreResult {
            restored_dir: clean_display_path(profile_dir),
            backup_id: header.backup_id,
            file_count: restored_files + 1,
            db_integrity_ok: true,
            requires_restart: true,
        })
    }
}

fn copy_dir_files(src: &Path, dst: &Path) -> Result<(), UiError> {
    for entry in fs::read_dir(src).map_err(|_| error("restore_io_error", "无法读取暂存目录。"))? {
        let entry = entry.map_err(|_| error("restore_io_error", "无法遍历暂存目录。"))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|_| error("restore_io_error", "无法读取暂存文件属性。"))?;
        if meta.file_type().is_symlink() {
            return Err(error("backup_invalid", "恢复目录不允许包含符号链接。"));
        }
        let target = dst.join(entry.file_name());
        if meta.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|_| error("restore_io_error", "无法创建恢复目录。"))?;
            copy_dir_files(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)
                .map_err(|_| error("restore_io_error", "无法写入恢复文件。"))?;
        }
    }
    Ok(())
}

impl DesktopRoot {
    pub(crate) fn get_db_health_impl(&self) -> Result<DbHealthStatus, UiError> {
        let snap = self
            .profile()
            .storage()
            .db_health()
            .map_err(|_| error("db_health_unavailable", "暂时无法读取数据库健康状态。"))?;
        let ts = now_ms();
        let mut meta = self.load_backup_meta();
        meta.last_check_ms = Some(ts);
        self.save_backup_meta(&meta);
        Ok(DbHealthStatus {
            db_bytes: snap.db_bytes,
            wal_bytes: snap.wal_bytes,
            shm_bytes: snap.shm_bytes,
            page_count: snap.page_count,
            freelist_pages: snap.freelist_pages,
            integrity_ok: snap.integrity_ok,
            integrity_message: snap.integrity_message,
            last_check_ms: meta.last_check_ms,
            last_checkpoint_ms: meta.last_checkpoint_ms,
            last_backup_ms: meta.last_backup_ms,
            last_restore_notice: scheduler::read_last_restore_notice(self.profile().directory()),
        })
    }

    pub(crate) fn dismiss_restore_notice_impl(&self) -> Result<bool, UiError> {
        Ok(scheduler::dismiss_last_restore_notice(
            self.profile().directory(),
        ))
    }

    pub(crate) fn run_db_maintenance_impl(&self) -> Result<DbMaintenanceResult, UiError> {
        let res = self
            .profile()
            .storage()
            .run_maintenance()
            .map_err(|_| error("db_maintenance_failed", "执行数据库维护失败，请稍后重试。"))?;
        let ts = now_ms();
        let mut meta = self.load_backup_meta();
        meta.last_check_ms = Some(ts);
        meta.last_checkpoint_ms = Some(ts);
        self.save_backup_meta(&meta);
        let summary = if res.integrity_ok {
            format!(
                "WAL 检查点已完成（WAL {} B → {} B），完整性校验通过（{}）。",
                res.before_wal_bytes, res.after_wal_bytes, res.integrity_message
            )
        } else {
            format!("WAL 检查点已执行，但完整性检查返回异常：{}", res.integrity_message)
        };
        Ok(DbMaintenanceResult {
            before_wal_bytes: res.before_wal_bytes,
            after_wal_bytes: res.after_wal_bytes,
            before_db_bytes: res.before_db_bytes,
            after_db_bytes: res.after_db_bytes,
            wal_bytes: res.after_wal_bytes,
            db_bytes: res.after_db_bytes,
            integrity_ok: res.integrity_ok,
            integrity_message: res.integrity_message,
            summary,
        })
    }

    pub(crate) fn get_remote_backup_config_impl(&self) -> Result<RemoteBackupConfig, UiError> {
        Ok(to_public_remote(&self.load_remote_config()))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn save_remote_backup_config_impl(
        &self,
        enabled: bool,
        provider_kind: &str,
        endpoint_url: &str,
        username: Option<&str>,
        secret: Option<&str>,
        clear_secret: Option<bool>,
        path_prefix: Option<&str>,
        region: Option<&str>,
        bucket: Option<&str>,
        backup_passphrase: Option<&str>,
        clear_backup_passphrase: Option<bool>,
        auto_interval_hours: u32,
    ) -> Result<RemoteBackupConfig, UiError> {
        if !matches!(provider_kind, "webdav" | "s3_compatible") {
            return Err(error("invalid_provider", "仅支持 WebDAV 或 S3 兼容对象存储。"));
        }
        let trimmed_url = endpoint_url.trim();
        if enabled || !trimmed_url.is_empty() {
            winhttp_client::parse_and_validate_remote_url(trimmed_url)
                .map_err(|msg| error("insecure_remote_url", &msg))?;
        }
        let mut cfg = self.load_remote_config();
        cfg.enabled = enabled;
        cfg.provider_kind = provider_kind.to_owned();
        cfg.endpoint_url = trimmed_url.to_owned();
        cfg.username = username.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        cfg.path_prefix = path_prefix
            .map(|s| s.trim().trim_matches('/').to_owned())
            .filter(|s| !s.is_empty());
        if let Some(r) = region {
            let rt = r.trim();
            cfg.region = Some(if rt.is_empty() { "us-east-1".into() } else { rt.to_owned() });
        } else if cfg.region.is_none() {
            cfg.region = Some("us-east-1".into());
        }
        if let Some(b) = bucket {
            let bt = b.trim().trim_matches('/');
            cfg.bucket = (!bt.is_empty()).then(|| bt.to_owned());
        }
        cfg.auto_interval_hours = auto_interval_hours;
        if clear_secret == Some(true) {
            cfg.secret = None;
        } else if let Some(sec) = secret.map(str::trim).filter(|s| !s.is_empty()) {
            cfg.secret = Some(sec.to_owned());
        }
        if clear_backup_passphrase == Some(true) {
            cfg.backup_passphrase = None;
        } else if let Some(pass) = backup_passphrase.map(str::trim).filter(|s| !s.is_empty()) {
            let valid = validate_recovery_key(pass).map_err(|_| {
                error("invalid_recovery_key", "持久化备份口令至少需要 12 个字符且不能包含控制字符。")
            })?;
            cfg.backup_passphrase = Some((*valid).clone());
        }
        cfg.last_error = None;
        self.save_remote_config_doc(&cfg)?;
        Ok(to_public_remote(&cfg))
    }
}

fn send_remote_signed(
    cfg: &StoredRemoteConfig,
    method: &str,
    url: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
    timeout_ms: i32,
    max_resp_bytes: usize,
) -> Result<(u16, u64, Vec<u8>), String> {
    if cfg.provider_kind == "s3_compatible" {
        let ak = cfg.username.as_deref().map(str::trim).unwrap_or("");
        let sk = cfg.secret.as_deref().map(str::trim).unwrap_or("");
        if ak.is_empty() || sk.is_empty() {
            return Err("S3 兼容模式需同时填写 Access Key ID 与 Secret Access Key。".into());
        }
        let region = cfg.region.as_deref().unwrap_or("us-east-1");
        let signed = s3_sigv4::sign_s3_request(
            method,
            url,
            region,
            ak,
            sk,
            body.unwrap_or(&[]),
            extra_headers,
            chrono::Utc::now(),
        )?;
        let header_refs: Vec<(&str, &str)> =
            signed.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        winhttp_client::send_request_with_body(
            method, url, None, None, &header_refs, body, timeout_ms, max_resp_bytes,
        )
    } else {
        winhttp_client::send_request_with_body(
            method,
            url,
            cfg.username.as_deref(),
            cfg.secret.as_deref(),
            extra_headers,
            body,
            timeout_ms,
            max_resp_bytes,
        )
    }
}

impl DesktopRoot {
    pub(crate) fn test_remote_backup_connection_impl(
        &self,
    ) -> Result<RemoteBackupTestResult, UiError> {
        let cfg = self.load_remote_config();
        if cfg.endpoint_url.trim().is_empty() {
            return Err(error("remote_not_configured", "请先填写远程备份地址。"));
        }
        winhttp_client::parse_and_validate_remote_url(&cfg.endpoint_url)
            .map_err(|msg| error("insecure_remote_url", &msg))?;
        let attempt = if cfg.provider_kind == "s3_compatible" {
            let base = s3_sigv4::s3_bucket_base_url(&cfg.endpoint_url, cfg.bucket.as_deref())
                .map_err(|msg| error("insecure_remote_url", &msg))?;
            let probe_url = format!("{base}/");
            match send_remote_signed(&cfg, "HEAD", &probe_url, &[], None, 8_000, 0) {
                Ok((405, _, _)) => {
                    let list_url = format!("{base}/?list-type=2&max-keys=1");
                    send_remote_signed(&cfg, "GET", &list_url, &[], None, 8_000, 64 * 1024)
                        .map(|(s, l, _)| (s, l))
                }
                other => other.map(|(s, l, _)| (s, l)),
            }
        } else {
            let first = winhttp_client::send_request(
                "OPTIONS", &cfg.endpoint_url, cfg.username.as_deref(), cfg.secret.as_deref(), &[], None, 8_000,
            );
            match first {
                Ok((405, _)) => winhttp_client::send_request(
                    "HEAD", &cfg.endpoint_url, cfg.username.as_deref(), cfg.secret.as_deref(), &[], None, 8_000,
                ),
                other => other,
            }
        };
        match attempt {
            Ok((status, latency_ms)) if (200..300).contains(&status) => {
                Ok(RemoteBackupTestResult {
                    reachable: true,
                    status_code: Some(status),
                    endpoint_url: cfg.endpoint_url,
                    latency_ms,
                    error: None,
                })
            }
            Ok((status @ (401 | 403), latency_ms)) => Ok(RemoteBackupTestResult {
                reachable: false,
                status_code: Some(status),
                endpoint_url: cfg.endpoint_url,
                latency_ms,
                error: Some(format!("远程备份鉴权失败（HTTP {status}），请核对账号与密钥。")),
            }),
            Ok((status, latency_ms)) => Ok(RemoteBackupTestResult {
                reachable: false,
                status_code: Some(status),
                endpoint_url: cfg.endpoint_url,
                latency_ms,
                error: Some(format!("远程服务返回 HTTP {status}。")),
            }),
            Err(msg) => Ok(RemoteBackupTestResult {
                reachable: false,
                status_code: None,
                endpoint_url: cfg.endpoint_url,
                latency_ms: 0,
                error: Some(msg),
            }),
        }
    }

    pub(crate) fn upload_encrypted_backup_remote_impl(
        &self,
        recovery_key: Option<&str>,
    ) -> Result<RemoteBackupUploadResult, UiError> {
        let mut cfg = self.load_remote_config();
        if cfg.endpoint_url.trim().is_empty() {
            return Err(error("remote_not_configured", "请先配置并保存远程备份地址。"));
        }
        winhttp_client::parse_and_validate_remote_url(&cfg.endpoint_url)
            .map_err(|msg| error("insecure_remote_url", &msg))?;
        let tmp = tempfile::tempdir()
            .map_err(|_| error("backup_io_error", "无法创建临时上传目录。"))?;
        let tmp_archive = tmp.path().join("upload.mwbackup");
        let receipt = self.create_encrypted_backup_impl(
            &tmp_archive.to_string_lossy(),
            recovery_key,
        )?;
        let ciphertext = fs::read(&tmp_archive)
            .map_err(|_| error("backup_io_error", "无法读取已加密的备份文件。"))?;
        if !ciphertext.starts_with(BACKUP_MAGIC_BYTES) {
            return Err(error("backup_invalid", "待上传备份未通过端到端加密校验。"));
        }
        let prefix = cfg
            .path_prefix
            .as_deref()
            .map(|p| p.trim().trim_matches('/'))
            .filter(|p| !p.is_empty());
        let obj_key = match prefix {
            Some(p) => format!("{p}/{}.mwbackup", receipt.backup_id),
            None => format!("{}.mwbackup", receipt.backup_id),
        };
        let remote_url = if cfg.provider_kind == "s3_compatible" {
            s3_sigv4::s3_object_url(&cfg.endpoint_url, cfg.bucket.as_deref(), &obj_key)
                .map_err(|msg| error("insecure_remote_url", &msg))?
        } else {
            let base = cfg.endpoint_url.trim().trim_end_matches('/');
            format!("{base}/{obj_key}")
        };
        let headers = [
            ("Content-Type", "application/octet-stream"),
            ("X-MemoWeave-Backup-Format", "MWBK/1"),
        ];
        match send_remote_signed(&cfg, "PUT", &remote_url, &headers, Some(&ciphertext), 30_000, 0) {
            Ok((status, _, _)) if matches!(status, 200 | 201 | 204) => {
                let uploaded_at_ms = now_ms();
                let (fp_mtime, fp_size) = scheduler::profile_dirty_fingerprint(self.profile().directory());
                cfg.last_upload_ms = Some(uploaded_at_ms);
                cfg.last_upload_backup_id = Some(receipt.backup_id.clone());
                cfg.last_upload_profile_mtime_ms = Some(fp_mtime);
                cfg.last_upload_profile_size_bytes = Some(fp_size);
                cfg.last_error = None;
                let _ = self.save_remote_config_doc(&cfg);
                Ok(RemoteBackupUploadResult {
                    backup_id: receipt.backup_id,
                    recovery_key: receipt.recovery_key,
                    key_fingerprint: receipt.key_fingerprint,
                    remote_url,
                    archive_bytes: receipt.archive_bytes,
                    uploaded_at_ms,
                })
            }
            Ok((status, _, _)) => {
                let msg = format!("远程备份上传被拒绝（HTTP {status}）。");
                cfg.last_error = Some(msg.clone());
                let _ = self.save_remote_config_doc(&cfg);
                Err(error("remote_upload_failed", &msg))
            }
            Err(msg) => {
                cfg.last_error = Some(msg.clone());
                let _ = self.save_remote_config_doc(&cfg);
                Err(error("remote_upload_failed", &msg))
            }
        }
    }
}

impl DesktopRoot {
    pub(crate) fn list_remote_backups_impl(&self) -> Result<Vec<RemoteBackupItem>, UiError> {
        let cfg = self.load_remote_config();
        if cfg.endpoint_url.trim().is_empty() {
            return Err(error("remote_not_configured", "请先配置并保存远程备份地址。"));
        }
        let parsed = winhttp_client::parse_and_validate_remote_url(&cfg.endpoint_url)
            .map_err(|msg| error("insecure_remote_url", &msg))?;
        if cfg.provider_kind == "s3_compatible" {
            let url = s3_sigv4::s3_list_url(
                &cfg.endpoint_url,
                cfg.bucket.as_deref(),
                cfg.path_prefix.as_deref(),
            )
            .map_err(|msg| error("insecure_remote_url", &msg))?;
            let (status, _, body) =
                send_remote_signed(&cfg, "GET", &url, &[], None, 15_000, 4 * 1024 * 1024)
                    .map_err(|msg| error("remote_list_failed", &msg))?;
            if !(200..300).contains(&status) {
                return Err(error(
                    "remote_list_failed",
                    &format!("获取 S3 远程备份列表失败（HTTP {status}）。"),
                ));
            }
            let xml = String::from_utf8_lossy(&body);
            return Ok(s3_sigv4::parse_s3_list_objects_xml(&xml));
        }
        let base = cfg.endpoint_url.trim().trim_end_matches('/');
        let prefix = cfg
            .path_prefix
            .as_deref()
            .map(|p| p.trim().trim_matches('/'))
            .filter(|p| !p.is_empty());
        let list_url = match prefix {
            Some(p) => format!("{base}/{p}/"),
            None => format!("{base}/"),
        };
        let propfind_body = b"<?xml version=\"1.0\" encoding=\"utf-8\"?><d:propfind xmlns:d=\"DAV:\"><d:prop><d:getcontentlength/><d:getlastmodified/><d:getetag/></d:prop></d:propfind>";
        let headers = [("Depth", "1"), ("Content-Type", "application/xml; charset=utf-8")];
        let (status, _, body) = send_remote_signed(
            &cfg,
            "PROPFIND",
            &list_url,
            &headers,
            Some(propfind_body),
            15_000,
            4 * 1024 * 1024,
        )
        .map_err(|msg| error("remote_list_failed", &msg))?;
        if !matches!(status, 200 | 207) {
            return Err(error(
                "remote_list_failed",
                &format!("获取 WebDAV 远程备份列表失败（HTTP {status}）。"),
            ));
        }
        let xml = String::from_utf8_lossy(&body);
        Ok(s3_sigv4::parse_webdav_propfind_xml(&xml, &parsed.path))
    }

    pub(crate) fn download_remote_backup_impl(
        &self,
        remote_path: &str,
        output_path: &str,
    ) -> Result<(String, String, u64, String), UiError> {
        let cfg = self.load_remote_config();
        if cfg.endpoint_url.trim().is_empty() {
            return Err(error("remote_not_configured", "请先配置并保存远程备份地址。"));
        }
        let rp = remote_path.trim().trim_start_matches('/');
        if rp.is_empty() || rp.contains("..") || !rp.to_ascii_lowercase().ends_with(".mwbackup") {
            return Err(error("invalid_request", "远程备份路径必须是有效的 .mwbackup 文件。"));
        }
        let out = PathBuf::from(output_path.trim());
        if !is_local_absolute_path(&out) {
            return Err(error("invalid_path", "下载保存路径必须是有效的本机绝对路径。"));
        }
        let download_url = if cfg.provider_kind == "s3_compatible" {
            s3_sigv4::s3_object_url(&cfg.endpoint_url, cfg.bucket.as_deref(), rp)
                .map_err(|msg| error("insecure_remote_url", &msg))?
        } else {
            let base = cfg.endpoint_url.trim().trim_end_matches('/');
            format!("{base}/{}", s3_sigv4::aws_uri_encode(rp, false))
        };
        let (status, _, bytes) =
            send_remote_signed(&cfg, "GET", &download_url, &[], None, 60_000, 256 << 20)
                .map_err(|msg| error("remote_download_failed", &msg))?;
        if !(200..300).contains(&status) {
            return Err(error(
                "remote_download_failed",
                &format!("下载远程备份失败（HTTP {status}）。"),
            ));
        }
        if !bytes.starts_with(BACKUP_MAGIC_BYTES) {
            return Err(error(
                "backup_invalid",
                "下载的文件未包含有效的 MWBK 加密备份头，已拒绝落盘。",
            ));
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .map_err(|_| error("backup_io_error", "无法创建本地保存目录。"))?;
        }
        let tmp_name = format!(".{}.dl-tmp", Uuid::new_v4());
        let tmp_path = out
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(tmp_name);
        fs::write(&tmp_path, &bytes)
            .map_err(|_| error("backup_io_error", "无法写入临时下载文件。"))?;
        let fast_verified = match verify_archive_fast_manifest(&tmp_path) {
            Ok(v) => v,
            Err(_) => {
                let _ = fs::remove_file(&tmp_path);
                return Err(error(
                    "backup_invalid",
                    "下载的加密备份未通过完整性摘要校验（可能传输截断或损坏），已拒绝覆盖本地文件。",
                ));
            }
        };
        if fs::rename(&tmp_path, &out).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return Err(error("backup_io_error", "无法原子提交下载的备份文件。"));
        }
        Ok((
            clean_display_path(&out),
            rp.to_owned(),
            fast_verified.archive_bytes,
            fast_verified.archive_sha256,
        ))
    }

    /// Best-effort bounded remote retention rotation after a scheduled upload.
    /// Lists remote `.mwbackup` archives (newest-first), always protects the newly uploaded
    /// `newest_backup_id` and newest `keep_latest.max(1)` snapshots, and issues `DELETE` for
    /// excess older snapshots. Non-fatal if the remote endpoint disallows `DELETE`.
    pub(crate) fn prune_remote_backups_after_upload(
        &self,
        newest_backup_id: &str,
        keep_latest: usize,
    ) -> u32 {
        let effective_keep = keep_latest.max(1);
        let Ok(items) = self.list_remote_backups_impl() else {
            return 0;
        };
        if items.len() <= effective_keep {
            return 0;
        }
        let cfg = self.load_remote_config();
        let newest_marker = format!("{newest_backup_id}.mwbackup");
        let mut kept = 0usize;
        let mut to_delete = Vec::new();
        // Always reserve a kept slot for the snapshot we just uploaded, even under clock skew.
        let newest_present = items
            .iter()
            .any(|it| it.name.eq_ignore_ascii_case(&newest_marker) || it.remote_path.contains(newest_backup_id));
        if newest_present {
            kept = 1;
        }
        for item in &items {
            if item.name.eq_ignore_ascii_case(&newest_marker)
                || item.remote_path.contains(newest_backup_id)
            {
                continue;
            }
            if kept < effective_keep {
                kept += 1;
            } else {
                to_delete.push(item.remote_path.clone());
            }
        }
        let mut deleted = 0u32;
        for rp in to_delete {
            let clean_rp = rp.trim().trim_start_matches('/');
            if clean_rp.is_empty()
                || clean_rp.contains("..")
                || !clean_rp.to_ascii_lowercase().ends_with(".mwbackup")
            {
                continue;
            }
            let delete_url = if cfg.provider_kind == "s3_compatible" {
                match s3_sigv4::s3_object_url(&cfg.endpoint_url, cfg.bucket.as_deref(), clean_rp) {
                    Ok(u) => u,
                    Err(_) => continue,
                }
            } else {
                let base = cfg.endpoint_url.trim().trim_end_matches('/');
                format!("{base}/{}", s3_sigv4::aws_uri_encode(clean_rp, false))
            };
            if let Ok((status, _, _)) =
                send_remote_signed(&cfg, "DELETE", &delete_url, &[], None, 15_000, 0)
                && matches!(status, 200 | 202 | 204 | 404)
            {
                deleted = deleted.saturating_add(1);
            }
        }
        deleted
    }

    pub(crate) fn run_scheduled_remote_backup_if_due(
        &self,
        now_ms_override: Option<i64>,
    ) -> ScheduledBackupOutcome {
        self.run_scheduled_remote_backup_with_retention(
            now_ms_override,
            DEFAULT_REMOTE_BACKUP_KEEP_COUNT,
        )
    }

    pub(crate) fn run_scheduled_remote_backup_with_retention(
        &self,
        now_ms_override: Option<i64>,
        remote_keep_count: usize,
    ) -> ScheduledBackupOutcome {
        let mut cfg = self.load_remote_config();
        if !cfg.enabled || cfg.auto_interval_hours == 0 || cfg.endpoint_url.trim().is_empty() {
            return ScheduledBackupOutcome::SkippedDisabled;
        }
        let pass = cfg
            .backup_passphrase
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let Some(passphrase) = pass else {
            cfg.last_error = Some(
                "已开启定时远程备份，但尚未配置持久化备份口令，请先保存备份口令后再启用自动上传。"
                    .into(),
            );
            let _ = self.save_remote_config_doc(&cfg);
            return ScheduledBackupOutcome::MissingPassphrase;
        };
        let now = now_ms_override.unwrap_or_else(now_ms);
        let interval_ms = i64::from(cfg.auto_interval_hours) * 3_600_000;
        if let Some(last) = cfg.last_upload_ms
            && now.saturating_sub(last) < interval_ms
        {
            return ScheduledBackupOutcome::SkippedNotDue;
        }
        let (cur_mtime, cur_size) = scheduler::profile_dirty_fingerprint(self.profile().directory());
        if cfg.last_upload_ms.is_some()
            && cfg.last_upload_profile_mtime_ms == Some(cur_mtime)
            && cfg.last_upload_profile_size_bytes == Some(cur_size)
        {
            return ScheduledBackupOutcome::SkippedUnchanged;
        }
        match self.upload_encrypted_backup_remote_impl(Some(&passphrase)) {
            Ok(uploaded) => {
                if remote_keep_count > 0 {
                    let _ =
                        self.prune_remote_backups_after_upload(&uploaded.backup_id, remote_keep_count);
                }
                ScheduledBackupOutcome::Uploaded
            }
            Err(_) => ScheduledBackupOutcome::Failed,
        }
    }
}

#[cfg(test)]
#[path = "backup_recovery_tests.rs"]
mod tests;
