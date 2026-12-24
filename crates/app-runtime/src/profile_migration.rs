//! Native source-side control check using the existing Windows profile lock.
use super::{LocalProfile, ProfileError, ProfileFiles, ReadyProfile, retirement};
use memoweave_domain::{DeviceId, RunId, SourceRef};
use memoweave_ingestion::IngestionError;
use memoweave_lifecycle::{
    BackupArchiveIdentity, DeletionCoordinator, DurableDeletionCheckpoint, LifecycleError,
    RecoveredBackup, RecoveryKey,
    managed_backup::ManagedBackups,
    restore::{ReplayedBackup, stage_backup_with_deletion_replay},
};
use memoweave_policy::Stage;
use memoweave_storage::{ProtectedDocument, Storage};
use memoweave_sync::primary_migration::{
    ControlCheckPurpose, ControlCheckRequest, ControlCheckpoint, ControlFloor, MigrationArchive,
    MigrationCheckError, MigrationWatermark, PendingControlCheck, PrimaryControlSigner, PrimaryPin,
    VerifiedControlCheckpoint,
};
use std::{path::Path, sync::Arc};

#[path = "profile_retrieval_restore.rs"]
mod retrieval_restore;
#[path = "profile_activation.rs"]
mod activation;
#[path = "profile_semantic_restore.rs"]
mod semantic_restore;
#[path = "profile_source_restore.rs"]
mod source_restore;
pub use semantic_restore::{RebuiltSemantic, SemanticRecoveryReceipt};
pub use source_restore::{RebuiltSources, rebuild_migration_sources};
pub(super) use source_restore::load_published_work;
#[path = "profile_exchange.rs"]
mod exchange;
pub use exchange::{PrimaryExchange, PrimaryExchangeError};
pub use activation::{PrimaryActivationReceipt, PrimaryMigrationTarget};

#[derive(Debug, thiserror::Error)]
pub enum MigrationSourceError {
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error("a readable and authenticated source backup is required")]
    BackupUnavailable,
    #[error("current source control records could not be authenticated")]
    ControlUnavailable,
    #[error(transparent)]
    Check(#[from] MigrationCheckError),
}

pub struct MigrationDeletionReplay {
    proof: Vec<u8>,
    deletion: DurableDeletionCheckpoint,
    source_rules: Vec<u8>,
}

impl MigrationDeletionReplay {
    pub fn proof(&self) -> &[u8] {
        &self.proof
    }

    pub fn ledger_bytes(&self) -> &[u8] {
        self.deletion.replay_bytes()
    }

    pub fn source_rules(&self) -> &[u8] {
        &self.source_rules
    }
}

fn migration_archive(identity: BackupArchiveIdentity) -> MigrationArchive {
    MigrationArchive {
        backup_id: identity.backup_id,
        manifest_sha256: identity.manifest_sha256,
        watermark: MigrationWatermark {
            epochs: identity.epochs,
            memory_seq: identity.memory_seq,
        },
    }
}

/// Holds the same directory and host-wide profile locks as the desktop
/// runtime, with no capture, sync or business workers started.
pub struct PrimaryMigrationSource {
    profile: Arc<LocalProfile>,
    backups: ManagedBackups,
    signer: PrimaryControlSigner,
}

impl PrimaryMigrationSource {
    pub fn open(directory: &Path) -> Result<Self, MigrationSourceError> {
        let profile = LocalProfile::open_inner(directory, false)?;
        let identity = profile.identity();
        let signer =
            PrimaryControlSigner::from_profile(&profile.key, identity.device, identity.owner)?;
        let backups = profile
            .open_managed_backups()
            .map_err(|_| MigrationSourceError::BackupUnavailable)?;
        Ok(Self {
            profile,
            backups,
            signer,
        })
    }

    pub fn pin(&self) -> &PrimaryPin {
        self.signer.pin()
    }

    fn export_exchange_archive(
        &self,
        id: RunId,
        directory: &Path,
    ) -> Result<(MigrationArchive, ControlFloor, RecoveryKey), MigrationSourceError> {
        let archive = self.archive(id)?;
        let (checkpoint, _) = self.current_controls()?;
        let key = self.backups.copy_for_migration(id, directory, || {
            self.profile.memory_allowed(Stage::QueryDisplay)
        }).map_err(|_| MigrationSourceError::BackupUnavailable)?;
        Ok((archive, ControlFloor {
            watermark: checkpoint.watermark,
            policy_generation: checkpoint.policy_generation,
        }, key))
    }

    pub fn archive(&self, backup: RunId) -> Result<MigrationArchive, MigrationSourceError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(MigrationSourceError::ControlUnavailable);
        }
        let storage = self.profile.storage();
        let invalidated = DeletionCoordinator::durable_backup_invalidations(&storage.read_view())
            .map_err(|_| MigrationSourceError::ControlUnavailable)?;
        let expired = self
            .profile
            .retention()
            .managed_backup_invalidations()
            .map_err(|_| MigrationSourceError::ControlUnavailable)?;
        if invalidated.contains(&backup) || expired.contains(&backup) {
            return Err(MigrationSourceError::BackupUnavailable);
        }
        let identity = self
            .backups
            .authenticated_identity(backup)
            .map_err(|_| MigrationSourceError::BackupUnavailable)?;
        Ok(migration_archive(identity))
    }

    pub fn attest(&self, request: &ControlCheckRequest) -> Result<Vec<u8>, MigrationSourceError> {
        if request.purpose() != ControlCheckPurpose::Preflight {
            return Err(MigrationCheckError::Invalid.into());
        }
        let archive = self.archive(request.archive().backup_id)?;
        Ok(self.attest_controls(request, &archive, &[])?.proof)
    }

    /// Issue restrictions for an independently held copy that was recorded on
    /// this source. This uses the sealed identity without reading revoked keys.
    pub fn attest_deletion_replay(
        &self,
        request: &ControlCheckRequest,
    ) -> Result<MigrationDeletionReplay, MigrationSourceError> {
        if request.purpose() != ControlCheckPurpose::DeletionReplay {
            return Err(MigrationCheckError::Invalid.into());
        }
        let (archive, targets) = self.recorded_archive(request.archive().backup_id)?;
        self.attest_controls(request, &archive, &targets)
    }

    fn recorded_archive(
        &self,
        backup_id: RunId,
    ) -> Result<(MigrationArchive, Vec<SourceRef>), MigrationSourceError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(MigrationSourceError::ControlUnavailable);
        }
        let (recorded, targets) = self
            .backups
            .recorded_scope(backup_id)
            .map_err(|_| MigrationSourceError::BackupUnavailable)?;
        Ok((migration_archive(recorded), targets))
    }

    fn attest_controls(
        &self,
        request: &ControlCheckRequest,
        archive: &MigrationArchive,
        targets: &[SourceRef],
    ) -> Result<MigrationDeletionReplay, MigrationSourceError> {
        let (mut checkpoint, deletion) = self.current_controls()?;
        let source_rules = if request.purpose() == ControlCheckPurpose::DeletionReplay {
            let rules = source_restore::source_rules(&self.profile, archive.backup_id, targets)?;
            checkpoint.source_rules_sha256 = Some(memoweave_lifecycle::sha256(&rules));
            rules
        } else {
            vec![]
        };
        let proof = self.signer.attest(request, archive, checkpoint)?;
        Ok(MigrationDeletionReplay {
            proof,
            deletion,
            source_rules,
        })
    }

    fn current_controls(
        &self,
    ) -> Result<(ControlCheckpoint, DurableDeletionCheckpoint), MigrationSourceError> {
        let source = &self.profile;
        let policy = source
            .policy()
            .control_journal_checkpoint()
            .map_err(|_| MigrationSourceError::ControlUnavailable)?;
        let storage = source.storage();
        let deletion = DeletionCoordinator::durable_checkpoint(&storage.read_view())
            .map_err(|_| MigrationSourceError::ControlUnavailable)?;
        if policy.epochs.deletion != deletion.deletion_epoch {
            return Err(MigrationSourceError::ControlUnavailable);
        }
        let memory_seq = storage
            .memory_seq()
            .map_err(|_| MigrationSourceError::ControlUnavailable)?;
        Ok((
            ControlCheckpoint {
                watermark: MigrationWatermark {
                    epochs: policy.epochs,
                    memory_seq,
                },
                policy_generation: policy.generation,
                policy_sha256: policy.sha256,
                deletion_sha256: deletion.sha256.clone(),
                source_rules_sha256: None,
            },
            deletion,
        ))
    }

    /// Finish the explicit handoff while the normal desktop remains closed.
    /// Publication requires the same control checkpoint the receiver applied.
    pub fn retire(self, request: &ControlCheckRequest) -> Result<Vec<u8>, MigrationSourceError> {
        if request.purpose() != ControlCheckPurpose::PrimaryRetirement {
            return Err(MigrationCheckError::Invalid.into());
        }
        let (archive, targets) = self.recorded_archive(request.archive().backup_id)?;
        let (mut checkpoint, _) = self.current_controls()?;
        checkpoint.source_rules_sha256 = Some(memoweave_lifecycle::sha256(
            &source_restore::source_rules(&self.profile, archive.backup_id, &targets)?,
        ));
        let previous_policy_sha256 = checkpoint.policy_sha256.clone();
        let policy = self.profile.policy_document()?;
        self.signer
            .certify_retirement(request, &archive, checkpoint, |receipt| {
                memoweave_policy::seal_primary_retirement(
                    &policy,
                    &previous_policy_sha256,
                    receipt,
                )
                .map_err(|_| ProfileError::ControlRecoveryRequired)?;
                retirement::persist_host_anchor(
                    &self.profile.key,
                    receipt,
                    self.profile.publication(),
                )?;
                Ok(())
            })
    }

    /// Recover the same pending or previously published handoff without
    /// opening the business database or starting a primary runtime.
    pub fn resume_retirement(
        directory: &Path,
        request: &ControlCheckRequest,
    ) -> Result<Vec<u8>, MigrationSourceError> {
        let files = ProfileFiles::open(directory, false)?;
        let published = match &files.ready {
            Some(ReadyProfile::Activated(selected)) => Some(selected.as_ref()),
            _ => None,
        };
        let policy = files.policy_document()?;
        let proof = memoweave_policy::primary_retirement(&policy)
            .map_err(|_| ProfileError::ControlRecoveryRequired)?
            .ok_or(ProfileError::ControlRecoveryRequired)?;
        let identity = &files.identity;
        let source =
            PrimaryControlSigner::from_profile(&files.key, identity.device, identity.owner)?;
        source.verify_retirement_receipt(request, &proof)?;
        retirement::persist_host_anchor(&files.key, &proof, published)?;
        Ok(proof)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MigrationReplayError {
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Check(#[from] MigrationCheckError),
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error(transparent)]
    Ingestion(#[from] IngestionError),
    #[error(transparent)]
    Retrieval(#[from] memoweave_retrieval::RetrievalError),
    #[error(transparent)]
    Memory(#[from] memoweave_memory::MemoryError),
    #[error(transparent)]
    Understanding(#[from] memoweave_understanding::UnderstandingError),
    #[error(transparent)]
    Tasks(#[from] memoweave_tasks::TaskError),
    #[error(transparent)]
    Reports(#[from] memoweave_reporting::ReportingError),
    #[error(transparent)]
    Procedures(#[from] memoweave_procedures::ProcedureError),
}

#[derive(Debug)]
pub struct PreparedPrimaryMigration<'a> {
    replayed: ReplayedBackup,
    verified: VerifiedControlCheckpoint,
    ledger: &'a [u8],
    source_rules: &'a [u8],
}

impl PreparedPrimaryMigration<'_> {
    pub fn replayed(&self) -> &ReplayedBackup {
        &self.replayed
    }

    pub fn request_retirement(
        self,
        destination: &LocalProfile,
    ) -> Result<PendingControlCheck, MigrationReplayError> {
        let pending = self.verified.request_retirement()?;
        let request = pending.request();
        if request.destination() != destination.identity().device {
            return Err(MigrationCheckError::NotTrusted.into());
        }
        if destination.publication().is_some_and(|active| active.receipt.operation == request.operation()) {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        let document = destination_retirement_document(destination, request.operation())?;
        let bytes = serde_json::to_vec(request).map_err(|_| MigrationCheckError::Invalid)?;
        let previous = document.read().map_err(|_| ProfileError::ControlRecoveryRequired)?;
        if previous.as_ref().is_some_and(|original| original != &bytes) {
            return Err(ProfileError::ControlRecoveryRequired.into());
        }
        source_restore::seal_restore_inputs(
            destination,
            request.operation(),
            self.ledger,
            self.source_rules,
        )?;
        if previous.is_none() {
            document.write(&bytes).map_err(|_| ProfileError::ControlRecoveryRequired)?;
        }
        Ok(pending)
    }
}

fn destination_retirement_document(
    destination: &LocalProfile,
    operation: RunId,
) -> Result<ProtectedDocument, ProfileError> {
    destination.protected_document(
        &format!("primary-retirement-{operation}.aead"),
        "OPS-pending-primary-retirement-v1",
    )
}

pub fn recover_retirement_request(
    destination: &LocalProfile,
    operation: RunId,
) -> Result<PendingControlCheck, MigrationReplayError> {
    let document = destination_retirement_document(destination, operation)?;
    let bytes = document
        .read()
        .map_err(|_| ProfileError::ControlRecoveryRequired)?
        .ok_or(ProfileError::ControlRecoveryRequired)?;
    let request =
        serde_json::from_slice(&bytes).map_err(|_| ProfileError::ControlRecoveryRequired)?;
    Ok(PendingControlCheck::recover_retirement(
        request,
        operation,
        destination.identity().device,
    )?)
}

pub fn request_deletion_replay(
    trusted_source: PrimaryPin,
    destination: DeviceId,
    archive: &RecoveredBackup,
    minimum: ControlFloor,
) -> Result<PendingControlCheck, MigrationReplayError> {
    Ok(PendingControlCheck::for_purpose(
        trusted_source,
        destination,
        migration_archive(archive.identity()?),
        minimum,
        ControlCheckPurpose::DeletionReplay,
    )?)
}

/// Verify the one-time request and the separately decrypted archive before
/// allowing the LIF module to stage the restricted contents.
pub fn replay_migration_copy<'a>(
    pending: PendingControlCheck,
    proof: &[u8],
    ledger: &'a [u8],
    source_rules: &'a [u8],
    archive: &RecoveredBackup,
    isolation: &Storage,
    live: impl Fn() -> bool,
) -> Result<PreparedPrimaryMigration<'a>, MigrationReplayError> {
    if pending.request().purpose() != ControlCheckPurpose::DeletionReplay
        || *pending.request().archive() != migration_archive(archive.identity()?)
    {
        return Err(MigrationCheckError::NotTrusted.into());
    }
    let verified = pending.verify(proof)?;
    let checkpoint = verified.checkpoint();
    source_restore::verify_source_rules(archive.identity()?.backup_id, checkpoint, source_rules)?;
    let replayed = stage_backup_with_deletion_replay(
        archive,
        isolation,
        &checkpoint.watermark.epochs,
        &checkpoint.deletion_sha256,
        ledger,
        live,
    )?;
    Ok(PreparedPrimaryMigration {
        replayed,
        verified,
        ledger,
        source_rules,
    })
}
