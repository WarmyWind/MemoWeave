//! Local managed archives use a separately protected, revocable recovery key.
//! The archive and catalog contain no authority to open production data.
use crate::{
    BackupArchiveIdentity, CopyKind, CopyRecord, ExportPlan, LifecycleError, RecoveredBackup,
    RecoveryKey, backup::manifest_digest, export::{bounded_read, owned_directory, publish}, open_backup,
    restore::{StagedBackup, stage_recovered_backup},
    retention::{BackupRetention, RetentionStore},
};
use memoweave_domain::{Epochs, RunId, SourceRef, TimeMark, Validate, ports::LifecycleArtifacts};
use memoweave_storage::{ProtectedDocument, Storage};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedBackupInfo {
    pub backup_id: RunId,
    pub operation: RunId,
    pub created_at: TimeMark,
    pub epochs: Epochs,
    pub memory_seq: u64,
    pub source_count: u32,
    pub object_count: u32,
    pub original_count: u32,
    pub key_invalidated: bool,
    pub invalidation_pending: bool,
    #[serde(skip)]
    pub read_until_ms: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    info: ManagedBackupInfo,
    targets: Vec<SourceRef>,
    originals: Vec<SourceRef>,
    manifest_sha256: String,
    recovery_key: Option<[u8; 32]>,
    #[serde(default)]
    retention: Option<BackupRetention>,
}
impl Drop for Record {
    fn drop(&mut self) {
        self.recovery_key.zeroize();
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Catalog {
    records: BTreeMap<RunId, Record>,
}

#[derive(Default)]
struct State {
    catalog: Catalog,
    pending: BTreeSet<RunId>,
}

pub struct ManagedBackups {
    directory: PathBuf,
    keys: ProtectedDocument,
    retention: Arc<RetentionStore>,
    state: Mutex<State>,
}

impl ManagedBackups {
    pub fn open(
        directory: PathBuf,
        keys: ProtectedDocument,
        retention: Arc<RetentionStore>,
    ) -> Result<Self, LifecycleError> {
        let catalog: Catalog = match keys.read().map_err(|_| LifecycleError::Persistence)? {
            Some(bytes) => {
                let bytes = Zeroizing::new(bytes);
                serde_json::from_slice(&bytes).map_err(|_| LifecycleError::Invalid)?
            }
            None => Catalog::default(),
        };
        if catalog.records.iter().any(|(id, record)| {
            record.info.backup_id != *id
                || record.info.epochs.validate().is_err()
                || record.info.created_at.validate().is_err()
                || record.info.source_count as usize != record.targets.len()
                || record.info.key_invalidated != record.recovery_key.is_none()
                || record.info.invalidation_pending
        }) {
            return Err(LifecycleError::Invalid);
        }
        Ok(Self {
            directory,
            keys,
            retention,
            state: Mutex::new(State {
                catalog,
                pending: BTreeSet::new(),
            }),
        })
    }

    fn persist(&self, catalog: &Catalog, live: impl Fn() -> bool) -> Result<(), LifecycleError> {
        let bytes =
            Zeroizing::new(serde_json::to_vec(catalog).map_err(|_| LifecycleError::Invalid)?);
        self.keys
            .write_checked(&bytes, live)
            .map_err(|_| LifecycleError::Persistence)
    }

    pub fn create(
        &self,
        plan: &ExportPlan,
        live: impl Fn() -> bool,
    ) -> Result<ManagedBackupInfo, LifecycleError> {
        let mut state = self.state.lock().map_err(|_| LifecycleError::Persistence)?;
        let manifest = plan.manifest();
        let manifest_sha256 = manifest_digest(manifest)?;
        if let Some(record) = state
            .catalog
            .records
            .values()
            .find(|record| record.info.operation == manifest.operation)
        {
            return if record.manifest_sha256 == manifest_sha256 {
                Ok(record_info(record, &state.pending))
            } else {
                Err(LifecycleError::Stale)
            };
        }
        let mut originals = manifest
            .originals
            .iter()
            .map(|entry| entry.source.clone())
            .collect::<Vec<_>>();
        originals.sort_by_cached_key(SourceRef::idempotency_key);
        originals.dedup();
        let retention = self.retention.backup_retention(
            &manifest.targets,
            &originals,
            manifest.created_at.utc.timestamp_millis(),
        )?;
        let live = || live() && self.retention_allows(&retention);
        if !live() {
            return Err(LifecycleError::NotAuthorized);
        }
        std::fs::create_dir_all(&self.directory).map_err(|_| LifecycleError::Persistence)?;
        let recovery = RecoveryKey::generate();
        let receipt = plan.write_backup(&self.directory, &recovery, live)?;
        let verified = open_backup(&receipt.directory, Some(&recovery))?;
        if verified.backup_id != receipt.backup_id
            || manifest_digest(verified.manifest())? != manifest_sha256
        {
            return Err(LifecycleError::Invalid);
        }
        if !live() || !plan.check_current() {
            return Err(LifecycleError::NotAuthorized);
        }
        let info = ManagedBackupInfo {
            backup_id: receipt.backup_id,
            operation: manifest.operation,
            created_at: manifest.created_at.clone(),
            epochs: manifest.epochs.clone(),
            memory_seq: manifest.memory_seq,
            source_count: manifest.targets.len() as u32,
            object_count: manifest.objects.len() as u32,
            original_count: manifest.originals.len() as u32,
            key_invalidated: false,
            invalidation_pending: false,
            read_until_ms: retention.until_ms,
        };
        let mut next = state.catalog.clone();
        if next
            .records
            .insert(
                info.backup_id,
                Record {
                    info: info.clone(),
                    targets: manifest.targets.clone(),
                    originals,
                    manifest_sha256,
                    recovery_key: Some(*recovery.expose_for_separate_storage()),
                    retention: Some(retention.clone()),
                },
            )
            .is_some()
        {
            return Err(LifecycleError::Invalid);
        }
        self.persist(&next, || live() && plan.check_current())?;
        state.catalog = next;
        Ok(info)
    }

    pub fn list(&self) -> Result<Vec<ManagedBackupInfo>, LifecycleError> {
        let _ = self.expire_due();
        let state = self.state.lock().map_err(|_| LifecycleError::Persistence)?;
        let mut infos = state
            .catalog
            .records
            .values()
            .map(|record| record_info(record, &state.pending))
            .collect::<Vec<_>>();
        infos.sort_by_key(|info| (std::cmp::Reverse(info.created_at.utc), info.backup_id));
        Ok(infos)
    }

    pub fn copies(&self, artifacts: LifecycleArtifacts) -> Result<Vec<CopyRecord>, LifecycleError> {
        let _ = self.expire_due();
        let state = self.state.lock().map_err(|_| LifecycleError::Persistence)?;
        Ok(state
            .catalog
            .records
            .values()
            .filter(|record| record.recovery_key.is_some())
            .map(|record| CopyRecord {
                id: record.info.backup_id,
                kind: CopyKind::ManagedBackup,
                sources: match artifacts {
                    LifecycleArtifacts::AllArtifacts => record.targets.clone(),
                    LifecycleArtifacts::BinaryOnly => record.originals.clone(),
                },
            })
            .collect())
    }

    pub fn invalidate(&self, backup: RunId) -> Result<(), LifecycleError> {
        let mut state = self.state.lock().map_err(|_| LifecycleError::Persistence)?;
        let record = state
            .catalog
            .records
            .get(&backup)
            .ok_or(LifecycleError::Invalid)?;
        if record.recovery_key.is_none() {
            return Ok(());
        }
        state.pending.insert(backup);
        let mut next = state.catalog.clone();
        let record = next
            .records
            .get_mut(&backup)
            .ok_or(LifecycleError::Invalid)?;
        record.recovery_key.take().zeroize();
        record.info.key_invalidated = true;
        self.persist(&next, || true)?;
        state.catalog = next;
        state.pending.remove(&backup);
        Ok(())
    }

    fn retention_allows(&self, retention: &BackupRetention) -> bool {
        self.retention
            .current_backup_deadline(retention)
            .is_ok_and(|deadline| self.retention.before_deadline(deadline))
    }

    pub fn expire_due(&self) -> Result<(), LifecycleError> {
        let mut state = self.state.lock().map_err(|_| LifecycleError::Persistence)?;
        let mut changes = Vec::new();
        for (id, record) in &state.catalog.records {
            if record.recovery_key.is_none() {
                continue;
            }
            let mut schedule = match &record.retention {
                Some(schedule) => schedule.clone(),
                None => {
                    // Existing independently authenticated local catalogs can
                    // learn the original archive's guards from the live store.
                    let Ok(schedule) = self.retention.backup_retention(
                        &record.targets,
                        &record.originals,
                        record.info.created_at.utc.timestamp_millis(),
                    ) else {
                        continue;
                    };
                    schedule
                }
            };
            if let Ok(current) = self.retention.current_backup_deadline(&schedule) {
                schedule.until_ms = current;
            }
            let expired = !self.retention.before_deadline(schedule.until_ms);
            if expired || record.retention.as_ref() != Some(&schedule) {
                changes.push((*id, schedule, expired));
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let mut next = state.catalog.clone();
        for (id, schedule, expired) in &changes {
            let record = next.records.get_mut(id).ok_or(LifecycleError::Invalid)?;
            record.retention = Some(schedule.clone());
            if *expired {
                state.pending.insert(*id);
                record.recovery_key.take().zeroize();
                record.info.key_invalidated = true;
            }
        }
        self.persist(&next, || true)?;
        state.catalog = next;
        for (id, _, expired) in changes {
            if expired {
                state.pending.remove(&id);
            }
        }
        Ok(())
    }

    pub fn stage(
        &self,
        backup: RunId,
        isolation: &Storage,
        live: impl Fn() -> bool,
    ) -> Result<StagedBackup, LifecycleError> {
        crate::export::require_isolated_storage(isolation)?;
        self.with_authenticated(backup, live, |archive, _, live| {
            stage_recovered_backup(archive, isolation, live)
        })
    }

    pub fn authenticated_identity(
        &self,
        backup: RunId,
    ) -> Result<BackupArchiveIdentity, LifecycleError> {
        self.with_authenticated(backup, || true, |archive, _, _| archive.identity())
    }

    /// Export the exact authenticated encrypted archive. Its recovery key is
    /// returned only to the native caller for sealing into the exchange.
    pub fn copy_for_migration(
        &self,
        backup: RunId,
        destination: &Path,
        live: impl Fn() -> bool,
    ) -> Result<RecoveryKey, LifecycleError> {
        let source = self.directory.join(format!("backup-{backup}"));
        let parent = destination.parent().ok_or(LifecycleError::Invalid)?;
        let name = destination.file_name().ok_or(LifecycleError::Invalid)?;
        let target = owned_directory(parent)?.join(name);
        self.with_authenticated(backup, live, |archive, key, live| {
            fs::create_dir(&target).map_err(|_| LifecycleError::Persistence)?;
            let mut written = Vec::new();
            let result = (|| {
                let files = archive.manifest().objects.len() + archive.manifest().originals.len();
                for name in (0..files).map(|i| format!("{i:08}.bin")).chain(["envelope.json".to_owned()]) {
                    if !live() {
                        return Err(LifecycleError::NotAuthorized);
                    }
                    let bytes = bounded_read(&source.join(&name), 256 * 1024 * 1024 + 16)?;
                    let path = target.join(name);
                    publish(&path, &bytes)?;
                    written.push(path);
                }
                if open_backup(&target, Some(key))?.identity()? != archive.identity()? || !live() {
                    return Err(LifecycleError::Invalid);
                }
                Ok(RecoveryKey::from_bytes(*key.expose_for_separate_storage()))
            })();
            if result.is_err() {
                for path in written {
                    let _ = fs::remove_file(path);
                }
                let _ = fs::remove_dir(&target);
            }
            result
        })
    }

    /// Identify a previously authenticated archive using its sealed catalog entry.
    /// The identity remains available for restrictions even after key invalidation.
    pub fn recorded_identity(&self, backup: RunId) -> Result<BackupArchiveIdentity, LifecycleError> {
        self.recorded_scope(backup).map(|(identity, _)| identity)
    }

    pub fn recorded_scope(
        &self,
        backup: RunId,
    ) -> Result<(BackupArchiveIdentity, Vec<SourceRef>), LifecycleError> {
        let state = self.state.lock().map_err(|_| LifecycleError::Persistence)?;
        let record = state.catalog.records.get(&backup).ok_or(LifecycleError::Invalid)?;
        Ok((BackupArchiveIdentity {
            backup_id: record.info.backup_id,
            manifest_sha256: record.manifest_sha256.clone(),
            epochs: record.info.epochs.clone(),
            memory_seq: record.info.memory_seq,
        }, record.targets.clone()))
    }

    fn with_authenticated<T>(
        &self,
        backup: RunId,
        live: impl Fn() -> bool,
        use_archive: impl FnOnce(&RecoveredBackup, &RecoveryKey, &dyn Fn() -> bool) -> Result<T, LifecycleError>,
    ) -> Result<T, LifecycleError> {
        let _ = self.expire_due();
        let state = self.state.lock().map_err(|_| LifecycleError::Persistence)?;
        let record = state
            .catalog
            .records
            .get(&backup)
            .ok_or(LifecycleError::Invalid)?;
        let retention = record
            .retention
            .as_ref()
            .ok_or(LifecycleError::NotAuthorized)?;
        let live = || live() && self.retention_allows(retention);
        if !live() || state.pending.contains(&backup) {
            return Err(LifecycleError::NotAuthorized);
        }
        let key = RecoveryKey::from_bytes(
            *record
                .recovery_key
                .as_ref()
                .ok_or(LifecycleError::NotAuthorized)?,
        );
        let archive = open_backup(&self.directory.join(format!("backup-{backup}")), Some(&key))?;
        if archive.backup_id != backup
            || manifest_digest(archive.manifest())? != record.manifest_sha256
        {
            return Err(LifecycleError::Invalid);
        }
        if !live() {
            return Err(LifecycleError::NotAuthorized);
        }
        use_archive(&archive, &key, &live)
    }
}

fn record_info(record: &Record, pending: &BTreeSet<RunId>) -> ManagedBackupInfo {
    let mut info = record.info.clone();
    info.invalidation_pending = pending.contains(&info.backup_id);
    info.read_until_ms = record
        .retention
        .as_ref()
        .and_then(|schedule| schedule.until_ms);
    info
}
