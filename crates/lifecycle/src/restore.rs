//! Stage an authenticated backup in the isolated portable catalog.
use crate::{
    ExportManifest, LifecycleError, RecoveredBackup, RecoveryKey,
    deletion_replay::DeletionReplay,
    export::{read_portable_object, require_isolated_storage, store_isolated},
    managed_backup::ManagedBackups,
    open_backup, sha256,
};
use memoweave_domain::{EntityId, Epochs, RevisionId, RunId, Validate, ports::PortableKind};
use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
use rand::{RngCore, rngs::OsRng};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedBackup {
    pub backup_id: RunId,
    pub export_operation: RunId,
    pub archive_epochs: Epochs,
    pub staged_objects: u64,
    pub staged_originals: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayedBackup {
    pub staged: StagedBackup,
    pub current_epochs: Epochs,
    pub blocked_objects: u64,
    pub blocked_originals: u64,
}

pub struct ReplayedArchive<'a> {
    archive: &'a RecoveredBackup,
    manifest: ExportManifest,
    retained_files: BTreeSet<String>,
}

impl ReplayedArchive<'_> {
    pub fn manifest(&self) -> &ExportManifest {
        &self.manifest
    }

    pub fn file(&self, path: &str) -> Option<&[u8]> {
        if self.retained_files.contains(path) {
            self.archive.file(path)
        } else {
            None
        }
    }
}

pub fn replay_archive<'a>(
    backup: &'a RecoveredBackup,
    current_epochs: &Epochs,
    deletion_sha256: &str,
    ledger_bytes: &[u8],
    live: &impl Fn() -> bool,
) -> Result<ReplayedArchive<'a>, LifecycleError> {
    if !live() {
        return Err(LifecycleError::NotAuthorized);
    }
    let archive = backup.manifest();
    if current_epochs.validate().is_err()
        || current_epochs.policy < archive.epochs.policy
        || current_epochs.deletion < archive.epochs.deletion
    {
        return Err(LifecycleError::Stale);
    }
    let ledger =
        DeletionReplay::authenticate(ledger_bytes, current_epochs.deletion, deletion_sha256)?;
    let retained_revisions = surviving_objects(backup, &ledger, live)?;
    let mut manifest = archive.clone();
    manifest.epochs = current_epochs.clone();
    manifest
        .objects
        .retain(|item| retained_revisions.contains(&item.revision.revision_id));
    manifest.originals.retain(|item| {
        retained_revisions.contains(&item.source_revision.revision_id)
            && !ledger.denies_original(&item.source)
    });
    let retained_files = manifest
        .objects
        .iter()
        .map(|item| item.relative_path.clone())
        .chain(
            manifest
                .originals
                .iter()
                .map(|item| item.relative_path.clone()),
        )
        .collect();
    Ok(ReplayedArchive {
        archive: backup,
        manifest,
        retained_files,
    })
}

/// Apply current restrictions before any archive payload reaches the isolation
/// transaction. Root supplies the independently verified epochs and digest.
pub fn stage_backup_with_deletion_replay(
    backup: &RecoveredBackup,
    isolation: &Storage,
    current_epochs: &Epochs,
    deletion_sha256: &str,
    ledger_bytes: &[u8],
    live: impl Fn() -> bool,
) -> Result<ReplayedBackup, LifecycleError> {
    require_isolated_storage(isolation)?;
    let archive = backup.manifest();
    let replayed = replay_archive(backup, current_epochs, deletion_sha256, ledger_bytes, &live)?;
    let identity = backup.identity()?;
    let commitment = serde_json::to_vec(&(
        "lif:restore-deletion:v1",
        identity.backup_id,
        identity.manifest_sha256,
        current_epochs,
        deletion_sha256,
    ))
    .map_err(|_| LifecycleError::Invalid)?;
    let staged = stage_manifest(
        backup,
        replayed.manifest(),
        sha256(&commitment),
        isolation,
        live,
    )?;
    Ok(ReplayedBackup {
        current_epochs: current_epochs.clone(),
        blocked_objects: archive.objects.len() as u64 - staged.staged_objects,
        blocked_originals: archive.originals.len() as u64 - staged.staged_originals,
        staged,
    })
}

fn surviving_objects(
    backup: &RecoveredBackup,
    ledger: &DeletionReplay,
    live: &impl Fn() -> bool,
) -> Result<BTreeSet<RevisionId>, LifecycleError> {
    let manifest = backup.manifest();
    let originals: BTreeMap<_, _> = manifest
        .originals
        .iter()
        .map(|item| (item.source_revision.revision_id, item))
        .collect();
    let mut matched_originals = 0;
    let mut removed = vec![false; manifest.objects.len()];
    let mut rejected_entities = ledger.events.iter().copied().collect::<VecDeque<_>>();
    let mut remaining = BTreeMap::<EntityId, usize>::new();
    let mut dependents = BTreeMap::<EntityId, Vec<usize>>::new();
    for (index, item) in manifest.objects.iter().enumerate() {
        if !live() {
            return Err(LifecycleError::NotAuthorized);
        }
        let bytes = backup
            .file(&item.relative_path)
            .ok_or(LifecycleError::Invalid)?;
        let object = read_portable_object(manifest, item, bytes)?;
        if let Some(original) = originals.get(&item.revision.revision_id) {
            let record = &object.body["record"];
            if object.module_id != "ING"
                || object.kind != PortableKind::Source
                || object.revision != original.source_revision
                || record["source"]
                    != serde_json::to_value(&original.source)
                        .map_err(|_| LifecycleError::Invalid)?
                || record["content_sha256"].as_str() != Some(original.sha256.as_str())
                || record["content_bytes"].as_u64() != Some(original.bytes)
            {
                return Err(LifecycleError::Invalid);
            }
            matched_originals += 1;
        }
        let entity = object.revision.entity_id;
        let count = remaining.entry(entity).or_default();
        if ledger.events.contains(&entity)
            || object
                .sources
                .iter()
                .any(|source| ledger.denies_source(source))
        {
            removed[index] = true;
            continue;
        }
        *count += 1;
        for relation in object.related_entities {
            dependents.entry(relation).or_default().push(index);
        }
    }
    if matched_originals != manifest.originals.len() {
        return Err(LifecycleError::Invalid);
    }
    rejected_entities.extend(
        remaining
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(id, _)| *id),
    );
    while let Some(entity) = rejected_entities.pop_front() {
        for index in dependents.remove(&entity).into_iter().flatten() {
            if removed[index] {
                continue;
            }
            removed[index] = true;
            let id = manifest.objects[index].revision.entity_id;
            let count = remaining.get_mut(&id).ok_or(LifecycleError::Invalid)?;
            *count -= 1;
            if *count == 0 {
                rejected_entities.push_back(id);
            }
        }
    }
    Ok(manifest
        .objects
        .iter()
        .zip(removed)
        .filter_map(|(item, removed)| (!removed).then_some(item.revision.revision_id))
        .collect())
}

/// Authenticate a managed archive and exercise the actual isolated write path.
/// This review owns a transient SQLCipher database and returns only counts and
/// archive watermarks. Those watermarks cannot authorize a production restore.
pub fn review_managed_backup(
    backups: &ManagedBackups,
    backup: RunId,
    live: impl Fn() -> bool,
) -> Result<StagedBackup, LifecycleError> {
    if !live() {
        return Err(LifecycleError::NotAuthorized);
    }
    let scratch = tempfile::Builder::new()
        .prefix("memoweave-backup-review-")
        .tempdir()
        .map_err(|_| LifecycleError::Persistence)?;
    let reviewed = (|| {
        let mut registry = MigrationRegistry::default();
        registry
            .register(crate::deletion::migration())
            .and_then(|()| registry.register(crate::portable_migration()))
            .map_err(|_| LifecycleError::Persistence)?;
        let mut key = Zeroizing::new([0; 32]);
        OsRng
            .try_fill_bytes(&mut *key)
            .map_err(|_| LifecycleError::Persistence)?;
        let isolation = Storage::open(
            scratch.path().join("review.db"),
            DatabaseKey::from_bytes(*key),
            &registry,
        )
        .map_err(|_| LifecycleError::Persistence)?;
        backups.stage(backup, &isolation, &live)
    })();
    scratch.close().map_err(|_| LifecycleError::Persistence)?;
    if !live() {
        return Err(LifecycleError::NotAuthorized);
    }
    reviewed
}

/// The destination receives only LIF's isolated tables. A restore caller still
/// needs an independently current control ledger before importing any staged
/// object into an operational profile.
pub fn stage_authenticated_backup(
    directory: &Path,
    recovery_key: Option<&RecoveryKey>,
    isolation: &Storage,
    live: impl Fn() -> bool,
) -> Result<StagedBackup, LifecycleError> {
    if !live() {
        return Err(LifecycleError::NotAuthorized);
    }
    require_isolated_storage(isolation)?;
    let backup = open_backup(directory, recovery_key)?;
    stage_recovered_backup(&backup, isolation, live)
}

pub(crate) fn stage_recovered_backup(
    backup: &RecoveredBackup,
    isolation: &Storage,
    live: impl Fn() -> bool,
) -> Result<StagedBackup, LifecycleError> {
    let manifest = backup.manifest();
    let manifest_bytes =
        serde_json::to_vec_pretty(manifest).map_err(|_| LifecycleError::Invalid)?;
    stage_manifest(backup, manifest, sha256(&manifest_bytes), isolation, live)
}

fn stage_manifest(
    backup: &RecoveredBackup,
    manifest: &ExportManifest,
    input_hash: String,
    isolation: &Storage,
    live: impl Fn() -> bool,
) -> Result<StagedBackup, LifecycleError> {
    let staged_objects = store_isolated(
        isolation,
        manifest,
        input_hash,
        |path, _, _| backup.file(path).ok_or(LifecycleError::Invalid),
        live,
    )?;
    Ok(StagedBackup {
        backup_id: backup.backup_id,
        export_operation: manifest.operation,
        archive_epochs: backup.manifest().epochs.clone(),
        staged_objects,
        staged_originals: manifest.originals.len() as u64,
    })
}
