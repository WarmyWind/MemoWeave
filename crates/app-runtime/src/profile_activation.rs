//! Build a complete receiving database behind the exclusive profile lock.
use super::{
    LocalProfile, MigrationReplayError, ProfileError, retirement,
    source_restore::{MaterializedMigration, materialize_migration},
};
use crate::{
    profile::{
        ProfileFiles, ReadyProfile, completed_document,
        publication::{self, PublishedPrimary},
    },
    work_registry::WorkGate,
};
use memoweave_domain::{DeviceId, Epochs, RunId, Validate};
use memoweave_lifecycle::{
    DeletionCoordinator, MigrationDeletion, RecoveredBackup, retention::RetentionStore, sha256,
};
use memoweave_model_gateway::{LocalProvider, ModelProvider};
use memoweave_policy::{PolicyService, Stage};
use memoweave_storage::{BlobStore, ProtectedDocument, Storage, StorageError};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceivingHead {
    epochs: Epochs,
    policy_generation: u64,
    policy_sha256: String,
    deletion_sha256: String,
    memory_seq: u64,
}

impl ReceivingHead {
    fn current(profile: &LocalProfile) -> Result<Self, MigrationReplayError> {
        let policy = profile
            .policy()
            .control_journal_checkpoint()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        let deletion = DeletionCoordinator::durable_checkpoint(&profile.storage().read_view())?;
        if deletion.deletion_epoch != policy.epochs.deletion {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        Ok(Self {
            epochs: policy.epochs,
            policy_generation: policy.generation,
            policy_sha256: policy.sha256,
            deletion_sha256: deletion.sha256,
            memory_seq: profile
                .storage()
                .memory_seq()
                .map_err(|_| ProfileError::Storage)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrimaryActivationReceipt {
    pub operation: RunId,
    pub destination: DeviceId,
    pub base_memory_seq: u64,
    pub shadow_memory_seq: u64,
    pub shadow_epochs: Epochs,
    pub deletion_sha256: String,
    pub policy_sha256: String,
    pub restored_sources: usize,
    pub retained_artifacts: usize,
    pub lexical_documents: usize,
    pub semantic_generation: Option<RunId>,
    pub semantic_vectors: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivationStage {
    schema_version: u32,
    operation: RunId,
    destination: DeviceId,
    profile: Uuid,
    snapshot: Uuid,
    base: ReceivingHead,
    retirement_sha256: String,
    sources_sha256: String,
    model_identity: String,
    ready: Option<PrimaryActivationReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    custody_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work_sha256: Option<String>,
}

/// Owns the receiver's directory and host-wide locks without starting its
/// capture, sync, retention sweep or desktop runtime.
pub struct PrimaryMigrationTarget {
    profile: Arc<LocalProfile>,
    preparation: Mutex<()>,
}

impl PrimaryMigrationTarget {
    pub(super) fn saved_preparation(
        directory: &Path,
        operation: RunId,
    ) -> Result<Option<PrimaryActivationReceipt>, ProfileError> {
        let files = ProfileFiles::open(directory, false)?;
        let document = stage_document(&files.key, &files.directory, operation)?;
        let Some(bytes) = document.read().map_err(|_| ProfileError::ControlRecoveryRequired)? else {
            return Ok(None);
        };
        let stage: ActivationStage = serde_json::from_slice(&bytes)
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        if stage.schema_version != 1 || stage.operation != operation
            || stage.profile != files.identity.profile || stage.destination != files.identity.device
        {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        Ok(stage.ready)
    }

    pub fn open(directory: &Path) -> Result<Self, ProfileError> {
        let profile = LocalProfile::open_inner(directory, false)?;
        if profile.publication().is_some() {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        Ok(Self {
            profile,
            preparation: Mutex::new(()),
        })
    }

    pub fn prepare_activation(
        &self,
        operation: RunId,
        retirement_receipt: &[u8],
        archive: &RecoveredBackup,
        local: Arc<LocalProvider>,
        live: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<PrimaryActivationReceipt, MigrationReplayError> {
        let _serial = self
            .preparation
            .try_lock()
            .map_err(|_| ProfileError::AlreadyOpen)?;
        let base = ReceivingHead::current(&self.profile)?;
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        if stamp.epochs != base.epochs {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        let profile = self.profile.clone();
        let seq = base.memory_seq;
        let live: WorkGate = Arc::new(move || {
            live()
                && profile.policy().cache_is_current(&stamp)
                && profile
                    .storage()
                    .memory_seq()
                    .is_ok_and(|current| current == seq)
        });
        let document = stage_document(&self.profile.key, self.profile.directory(), operation)?;
        let retirement_sha256 = sha256(retirement_receipt);
        let model_identity = local.model_identity().to_owned();
        let mut opened = None;
        let shadow = materialize_migration(
            self.profile.clone(),
            operation,
            retirement_receipt,
            archive,
            live.clone(),
            |profile, operation, commitment, live| {
                let scope = scope_digest(&base, commitment, &model_identity)?;
                let directory = stage_directory(profile, operation, &scope)?;
                let existing = document
                    .read()
                    .map_err(|_| ProfileError::ControlRecoveryRequired)?;
                let existing: Option<ActivationStage> = existing
                    .map(|bytes| serde_json::from_slice(&bytes))
                    .transpose()
                    .map_err(|_| ProfileError::ControlRecoveryRequired)?;
                if existing.as_ref().is_some_and(|stage| {
                    stage.schema_version != 1
                        || stage.operation != operation
                        || stage.destination != profile.identity().device
                        || stage.profile != profile.identity().profile
                        || stage.retirement_sha256 != retirement_sha256
                }) {
                    return Err(ProfileError::ControlRecoveryRequired.into());
                }
                let stage = if let Some(stage) = existing.filter(|stage| {
                    stage.base == base
                        && stage.sources_sha256 == commitment
                        && stage.model_identity == model_identity
                }) {
                    stage
                } else {
                    let snapshot = profile
                        .storage()
                        .create_snapshot(&directory, || {
                            live().then_some(()).ok_or_else(|| {
                                StorageError::Rejected("activation_authority_changed".into())
                            })
                        })
                        .map_err(|_| ProfileError::Storage)?;
                    if snapshot.memory_seq != base.memory_seq {
                        return Err(ProfileError::ControlRecoveryRequired.into());
                    }
                    profile
                        .storage()
                        .verify_snapshot(&snapshot)
                        .map_err(|_| ProfileError::Storage)?;
                    let stage = ActivationStage {
                        schema_version: 1,
                        operation,
                        destination: profile.identity().device,
                        profile: profile.identity().profile,
                        snapshot: snapshot.id,
                        base: base.clone(),
                        retirement_sha256: retirement_sha256.clone(),
                        sources_sha256: commitment.into(),
                        model_identity: model_identity.clone(),
                        ready: None,
                        custody_sha256: None,
                        work_sha256: None,
                    };
                    let policy = profile.policy_document()?;
                    let bytes = Zeroizing::new(
                        policy
                            .read()
                            .map_err(|_| ProfileError::ControlRecoveryRequired)?
                            .ok_or(ProfileError::ControlRecoveryRequired)?,
                    );
                    if sha256(&bytes) != base.policy_sha256 {
                        return Err(ProfileError::ControlRecoveryRequired.into());
                    }
                    retirement::policy_document(&profile.key, &directory)?
                        .write_checked(&bytes, || live())
                        .map_err(|_| ProfileError::ControlRecoveryRequired)?;
                    write_stage(&document, &stage, live)?;
                    stage
                };
                if !live() {
                    return Err(ProfileError::ControlRecoveryRequired.into());
                }
                let db = open_shadow(profile, &directory, stage.snapshot)?;
                let current_seq = db.memory_seq().map_err(|_| ProfileError::Storage)?;
                if stage
                    .ready
                    .as_ref()
                    .map_or(current_seq < base.memory_seq, |receipt| {
                        current_seq != receipt.shadow_memory_seq
                    })
                {
                    return Err(ProfileError::ControlRecoveryRequired.into());
                }
                let blobs = BlobStore::new(directory.join("blobs"), &profile.key)
                    .map_err(|_| ProfileError::Storage)?;
                opened = Some((stage, directory));
                Ok((db, blobs))
            },
        )?;
        let (mut stage, directory) = opened.ok_or(ProfileError::Storage)?;
        let custody = serde_json::to_vec(&shadow.custody)
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        let work =
            serde_json::to_vec(&shadow.work).map_err(|_| ProfileError::ControlRecoveryRequired)?;
        let receipt =
            self.finish_shadow(operation, &base, &directory, shadow, local, live.clone())?;
        if ReceivingHead::current(&self.profile)? != base || !live() {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        if stage
            .ready
            .as_ref()
            .is_some_and(|previous| previous != &receipt)
        {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        let custody_sha256 = seal_prepared(
            publication::source_document(&self.profile.key, &directory)?,
            &custody,
            stage.custody_sha256.as_deref(),
            &live,
        )?;
        let work_sha256 = seal_prepared(
            publication::work_document(&self.profile.key, &directory)?,
            &work,
            stage.work_sha256.as_deref(),
            &live,
        )?;
        if stage.ready.is_none() || stage.custody_sha256.is_none() || stage.work_sha256.is_none() {
            stage.ready = Some(receipt.clone());
            stage.custody_sha256 = Some(custody_sha256);
            stage.work_sha256 = Some(work_sha256);
            write_stage(&document, &stage, &live)?;
        }
        Ok(receipt)
    }

    /// Select this exact verified preparation under the normal profile locks.
    /// A retry can finish a published host binding that preceded the root marker.
    pub fn publish_activation(
        directory: &Path,
        expected: &PrimaryActivationReceipt,
        live: impl Fn() -> bool,
    ) -> Result<PrimaryActivationReceipt, MigrationReplayError> {
        let files = ProfileFiles::open(directory, false)?;
        let anchor = retirement::host_anchor(&files.key)?;
        if let Some(ReadyProfile::Activated(selected)) = &files.ready {
            if &selected.receipt != expected
                || !matches!(anchor, Some(retirement::HostAnchor::Activation(previous)) if &previous == selected)
                || !live()
            {
                return Err(ProfileError::ControlRecoveryRequired.into());
            }
            let exact = selected.as_ref().clone();
            let policy_document = files.policy_document()?;
            retirement::ensure_policy_active(&policy_document)?;
            LocalProfile::open_files(files, Some(exact), policy_document)?;
            return Ok(expected.clone());
        }
        let operation = expected.operation;
        let document = stage_document(&files.key, &files.directory, operation)?;
        let stage: ActivationStage = serde_json::from_slice(
            &document
                .read()
                .map_err(|_| ProfileError::ControlRecoveryRequired)?
                .ok_or(ProfileError::ControlRecoveryRequired)?,
        )
        .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        if stage.schema_version != 1
            || stage.operation != operation
            || stage.destination != files.identity.device
            || stage.profile != files.identity.profile
            || stage.ready.as_ref() != Some(expected)
            || !live()
        {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        let selected = PublishedPrimary {
            schema_version: 2,
            profile: stage.profile,
            directory_sha256: publication::directory_digest(&files.directory),
            scope_sha256: scope_digest(&stage.base, &stage.sources_sha256, &stage.model_identity)?,
            snapshot: stage.snapshot,
            rules_sha256: stage
                .custody_sha256
                .ok_or(ProfileError::ControlRecoveryRequired)?,
            work_sha256: stage.work_sha256,
            receipt: expected.clone(),
        };
        match anchor {
            None => {}
            Some(retirement::HostAnchor::Activation(previous)) if *previous == selected => {}
            Some(_) => return Err(ProfileError::ControlRecoveryRequired.into()),
        }
        let policy_document = files.policy_document()?;
        retirement::ensure_policy_active(&policy_document)?;
        let profile = LocalProfile::open_files(files, None, policy_document)?;
        if ReceivingHead::current(&profile)? != stage.base {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        let stage_directory = selected.directory(profile.directory(), profile.identity())?;
        let rules = selected.source_rules(&profile.key, &stage_directory)?;
        selected.work_access(&profile.key, profile.directory(), &stage_directory)?;
        let db = open_shadow(&profile, &stage_directory, selected.snapshot)?;
        let policy = shadow_policy(&profile, &stage_directory, &db)?;
        selected.check_head(&db, &policy, true)?;
        publication::verify_sources(&profile.key, &stage_directory, &db, &rules, &live)?;
        if !live() {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        discard_unselected_copies(profile.directory(), operation, &stage_directory)?;

        let marker = completed_document(&profile.key, profile.directory())?;
        let encoded =
            serde_json::to_vec(&selected).map_err(|_| ProfileError::ControlRecoveryRequired)?;
        retirement::persist_activation(&profile.key, &selected, &live)?;
        marker
            .write_checked(&encoded, live)
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        Ok(expected.clone())
    }

    fn finish_shadow(
        &self,
        operation: RunId,
        base: &ReceivingHead,
        directory: &Path,
        shadow: MaterializedMigration,
        local: Arc<LocalProvider>,
        live: WorkGate,
    ) -> Result<PrimaryActivationReceipt, MigrationReplayError> {
        let build_live = live.clone();
        let vectors = shadow
            .rebuilt
            .rebuild_semantic(local, move || build_live())?
            .receipt;
        let storage = &shadow.storage;
        let policy = shadow_policy(&self.profile, directory, storage)?;
        let retention_live = live.clone();
        let receiver = self.profile.clone();
        let retention = RetentionStore::new(
            storage
                .module_writer("LIF")
                .map_err(|_| ProfileError::Storage)?,
            storage.read_view(),
            Arc::new(|| chrono::Utc::now().timestamp_millis()),
            Arc::new(move || retention_live() && receiver.memory_allowed(Stage::Persist)),
        )?;
        let retained_artifacts = shadow.retention.len();
        for entries in shadow.retention.chunks(1000) {
            retention.restore_batch(entries.to_vec(), base.epochs.clone(), || live())?;
        }
        let mut applied = base.epochs.clone();
        applied.deletion = applied
            .deletion
            .max(shadow.old_deletion_epoch)
            .checked_add(1)
            .ok_or(ProfileError::ControlRecoveryRequired)?;
        applied
            .validate()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        let deletion = DeletionCoordinator::adopt_migration_deletions(
            storage,
            &MigrationDeletion {
                operation,
                source_epoch: shadow.old_deletion_epoch,
                source_sha256: &shadow.old_deletion_sha256,
                ledger: &shadow.old_deletions,
                applied_epochs: applied.clone(),
            },
            || live(),
        )?;
        if deletion.deletion_epoch != applied.deletion || !live() {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        let actual = policy
            .adopt_deletion_epoch(applied.deletion)
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        let journal = policy
            .control_journal_checkpoint()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        if actual != applied || journal.epochs != applied {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        Ok(PrimaryActivationReceipt {
            operation,
            destination: self.profile.identity().device,
            base_memory_seq: base.memory_seq,
            shadow_memory_seq: storage.memory_seq().map_err(|_| ProfileError::Storage)?,
            shadow_epochs: applied,
            deletion_sha256: deletion.sha256,
            policy_sha256: journal.sha256,
            restored_sources: shadow.rebuilt.sources.len(),
            retained_artifacts,
            lexical_documents: shadow.rebuilt.lexical_documents,
            semantic_generation: vectors.generation,
            semantic_vectors: vectors.vectors,
        })
    }
}

fn discard_unselected_copies(
    root: &Path,
    operation: RunId,
    selected: &Path,
) -> Result<(), ProfileError> {
    let operation = operation.to_string();
    let parent = selected
        .parent()
        .ok_or(ProfileError::ControlRecoveryRequired)?;
    for entry in fs::read_dir(parent).map_err(|_| ProfileError::Io)? {
        let entry = entry.map_err(|_| ProfileError::Io)?;
        if entry.path() != selected
            && entry.file_name().to_str().is_some_and(|name| {
                name.len() == 64
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
        {
            let directory = publication::verify_path(entry.path(), false)?;
            fs::remove_dir_all(directory).map_err(|_| ProfileError::Io)?;
        }
    }
    let preview = root.join("source-rebuild").join(operation);
    if preview.try_exists().map_err(|_| ProfileError::Io)? {
        let directory = publication::verify_path(preview, false)?;
        fs::remove_dir_all(directory).map_err(|_| ProfileError::Io)?;
    }
    Ok(())
}

fn open_shadow(
    profile: &LocalProfile,
    directory: &Path,
    snapshot: Uuid,
) -> Result<Storage, ProfileError> {
    let file = publication::verify_path(directory.join(format!("{snapshot}.db")), true)?;
    Storage::open(
        file,
        profile
            .key
            .database_key()
            .map_err(|_| ProfileError::Authentication)?,
        &crate::schema::registry().map_err(|_| ProfileError::Storage)?,
    )
    .map_err(|_| ProfileError::Storage)
}

fn shadow_policy(
    profile: &LocalProfile,
    directory: &Path,
    storage: &Storage,
) -> Result<PolicyService, ProfileError> {
    PolicyService::open(
        storage
            .module_writer("POL")
            .map_err(|_| ProfileError::Storage)?,
        storage.read_view(),
        publication::active_policy(&profile.key, directory)?,
    )
    .map_err(|_| ProfileError::ControlRecoveryRequired)
}

fn stage_document(
    key: &memoweave_storage::ProfileKey,
    directory: &Path,
    operation: RunId,
) -> Result<ProtectedDocument, ProfileError> {
    key.protected_document(
        directory.join(format!("activation-{operation}.aead")),
        "OPS-primary-activation-stage-v1",
    )
    .map_err(|_| ProfileError::Authentication)
}

fn scope_digest(
    base: &ReceivingHead,
    commitment: &str,
    model_identity: &str,
) -> Result<String, ProfileError> {
    let bytes = serde_json::to_vec(&(base, commitment, model_identity))
        .map_err(|_| ProfileError::ControlRecoveryRequired)?;
    Ok(sha256(&bytes))
}

fn stage_directory(
    profile: &LocalProfile,
    operation: RunId,
    scope: &str,
) -> Result<PathBuf, ProfileError> {
    let path = profile
        .directory()
        .join("primary-activation")
        .join(operation.to_string())
        .join(scope);
    fs::create_dir_all(&path).map_err(|_| ProfileError::Io)?;
    if path.canonicalize().map_err(|_| ProfileError::Io)? != path {
        return Err(ProfileError::ControlRecoveryRequired);
    }
    Ok(path)
}

fn write_stage(
    document: &ProtectedDocument,
    stage: &ActivationStage,
    live: &WorkGate,
) -> Result<(), ProfileError> {
    let bytes = serde_json::to_vec(stage).map_err(|_| ProfileError::ControlRecoveryRequired)?;
    document
        .write_checked(&bytes, || live())
        .map_err(|_| ProfileError::ControlRecoveryRequired)
}

fn seal_prepared(
    document: ProtectedDocument,
    content: &[u8],
    previous_sha256: Option<&str>,
    live: &WorkGate,
) -> Result<String, ProfileError> {
    let digest = sha256(content);
    if previous_sha256.is_some_and(|expected| expected != digest) {
        return Err(ProfileError::ControlRecoveryRequired);
    }
    match document
        .read()
        .map_err(|_| ProfileError::ControlRecoveryRequired)?
    {
        Some(existing) if existing == content => {}
        None if previous_sha256.is_none() => document
            .write_checked(content, || live())
            .map_err(|_| ProfileError::ControlRecoveryRequired)?,
        _ => return Err(ProfileError::ControlRecoveryRequired),
    }
    Ok(digest)
}
