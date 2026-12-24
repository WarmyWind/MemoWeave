//! Native, encrypted folder exchange for the single-primary migration protocol.
use super::{
    LocalProfile, MigrationReplayError, MigrationSourceError, PrimaryActivationReceipt,
    PrimaryMigrationSource, PrimaryMigrationTarget, ProfileError, migration_archive,
    recover_retirement_request, replay_migration_copy, request_deletion_replay,
    source_restore::restore_resources,
};
use crate::profile::{ProfileFiles, ReadyProfile, local, publication};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use memoweave_desktop::{PrimaryBackupChoice, PrimaryExchangeProgress, PrimaryExchangeStep};
use memoweave_domain::{GrantId, RunId};
use memoweave_lifecycle::{LifecycleError, RecoveredBackup, RecoveryKey, open_backup};
use memoweave_model_gateway::LocalProvider;
use memoweave_policy::{Grant, Permission, Resource, Stage, UseScope};
use memoweave_storage::{
    DatabaseKey, MigrationRegistry, ProfileKey, ProtectedDocument, Storage, StorageError,
};
use memoweave_sync::primary_migration::{
    ControlCheckPurpose, ControlCheckRequest, ControlFloor, MigrationArchive, MigrationCheckError,
    PendingControlCheck, PrimaryPin,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

const INVITATION: &str = "invitation";
const CHECK: &str = "receiver-request";
const DELETIONS: &str = "current-deletions";
const RULES: &str = "current-source-rules";
const CONTROLS: &str = "signed-controls";
const STOP: &str = "stop-request";
const RECEIPT: &str = "stop-receipt";

#[derive(Debug, thiserror::Error)]
pub enum PrimaryExchangeError {
    #[error("exchange folder or code could not be authenticated")]
    InvalidExchange,
    #[error("the exchange is waiting for the matching earlier step")]
    WrongStep,
    #[error("the receiver must explicitly enable work memory")]
    ReceiverMemoryRequired,
    #[error("exchange could not be saved")]
    Io,
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(transparent)]
    Archive(#[from] LifecycleError),
    #[error(transparent)]
    Check(#[from] MigrationCheckError),
    #[error(transparent)]
    Source(#[from] MigrationSourceError),
    #[error(transparent)]
    Replay(#[from] MigrationReplayError),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Invitation {
    version: u32,
    source: PrimaryPin,
    archive: MigrationArchive,
    floor: ControlFloor,
    archive_key: [u8; 32],
    objects: usize,
    originals: usize,
}
impl Drop for Invitation {
    fn drop(&mut self) {
        self.archive_key.zeroize();
    }
}

pub struct PrimaryExchange {
    directory: PathBuf,
    id: RunId,
    key: ProfileKey,
    invitation: Invitation,
}

impl PrimaryExchange {
    pub fn available_backups(
        directory: &Path,
    ) -> Result<Vec<PrimaryBackupChoice>, PrimaryExchangeError> {
        let source = PrimaryMigrationSource::open(directory)?;
        if !source.profile.memory_allowed(Stage::QueryDisplay) {
            return Ok(Vec::new());
        }
        Ok(source
            .backups
            .list()?
            .into_iter()
            .filter(|backup| {
                !backup.invalidation_pending
                    && !backup.key_invalidated
                    && source
                        .profile
                        .retention()
                        .before_deadline(backup.read_until_ms)
            })
            .map(|backup| PrimaryBackupChoice {
                backup_id: backup.backup_id,
                created_at: backup.created_at.utc.to_rfc3339(),
                source_count: backup.source_count,
                original_count: backup.original_count,
            })
            .collect())
    }

    pub fn create(
        source_directory: &Path,
        backup: RunId,
        parent: &Path,
    ) -> Result<(Self, Zeroizing<String>), PrimaryExchangeError> {
        let source = PrimaryMigrationSource::open(source_directory)?;
        let parent = exchange_directory(parent)?;
        if parent.starts_with(source.profile.directory()) {
            return Err(PrimaryExchangeError::InvalidExchange);
        }
        let id = RunId::new();
        let directory = parent.join(format!("MemoWeave-handoff-{id}"));
        fs::create_dir(&directory).map_err(|_| PrimaryExchangeError::Io)?;
        let secret = RecoveryKey::generate();
        let key = ProfileKey::from_bytes(id.as_uuid(), *secret.expose_for_separate_storage());
        let result = (|| {
            let (archive, floor, archive_key) =
                source.export_exchange_archive(backup, &directory.join("archive"))?;
            let recovered = open_backup(&directory.join("archive"), Some(&archive_key))?;
            let invitation = Invitation {
                version: 1,
                source: source.pin().clone(),
                archive,
                floor,
                archive_key: *archive_key.expose_for_separate_storage(),
                objects: recovered.manifest().objects.len(),
                originals: recovered.manifest().originals.len(),
            };
            let exchange = Self {
                directory: directory.clone(),
                id,
                key,
                invitation,
            };
            exchange.write(INVITATION, &exchange.invitation)?;
            let code = Zeroizing::new(format!(
                "MW1.{id}.{}",
                URL_SAFE_NO_PAD.encode(secret.expose_for_separate_storage())
            ));
            Ok((exchange, code))
        })();
        if result.is_err() {
            // Remove only the operation folder this invocation created.
            if directory
                .canonicalize()
                .is_ok_and(|actual| actual == directory)
            {
                let _ = fs::remove_dir_all(&directory);
            }
        }
        result
    }

    pub fn open(directory: &Path, code: &str) -> Result<Self, PrimaryExchangeError> {
        let directory = exchange_directory(directory)?;
        if code.len() > 96 {
            return Err(PrimaryExchangeError::InvalidExchange);
        }
        let mut parts = code.trim().split('.');
        if parts.next() != Some("MW1") {
            return Err(PrimaryExchangeError::InvalidExchange);
        }
        let id = parts
            .next()
            .and_then(|part| Uuid::parse_str(part).ok())
            .and_then(|id| RunId::try_from(id).ok())
            .ok_or(PrimaryExchangeError::InvalidExchange)?;
        let secret = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(parts.next().unwrap_or_default())
                .map_err(|_| PrimaryExchangeError::InvalidExchange)?,
        );
        if parts.next().is_some() {
            return Err(PrimaryExchangeError::InvalidExchange);
        }
        let key = ProfileKey::from_bytes(
            id.as_uuid(),
            secret
                .as_slice()
                .try_into()
                .map_err(|_| PrimaryExchangeError::InvalidExchange)?,
        );
        let invitation: Invitation = read_json(&exchange_document(&key, &directory, INVITATION)?)?
            .ok_or(PrimaryExchangeError::InvalidExchange)?;
        if invitation.version != 1 {
            return Err(PrimaryExchangeError::InvalidExchange);
        }
        Ok(Self {
            directory,
            id,
            key,
            invitation,
        })
    }

    pub fn folder_name(&self) -> String {
        self.directory
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    }

    pub fn progress(
        &self,
        profile_directory: &Path,
    ) -> Result<PrimaryExchangeProgress, PrimaryExchangeError> {
        use PrimaryExchangeStep::*;
        let files = ProfileFiles::open(profile_directory, false)?;
        let device = files.identity.device;
        let check = self.read::<ControlCheckRequest>(CHECK)?;
        let stop = self.read::<ControlCheckRequest>(STOP)?;
        if let Some(check) = &check {
            self.check_request(check, ControlCheckPurpose::DeletionReplay)?;
        }
        if let Some(stop) = &stop {
            self.check_request(stop, ControlCheckPurpose::PrimaryRetirement)?;
            if check.as_ref().map(ControlCheckRequest::destination) != Some(stop.destination()) {
                return Err(PrimaryExchangeError::WrongStep);
            }
        }
        let has_controls = self.document(CONTROLS)?.read()?.is_some();
        let has_receipt = self.document(RECEIPT)?.read()?.is_some();
        let published = matches!(&files.ready, Some(ReadyProfile::Activated(selected))
            if stop.as_ref().is_some_and(|request| request.operation() == selected.receipt.operation));
        drop(files);
        let destination = check.as_ref().map(ControlCheckRequest::destination);
        let mut prepared_sources = None;
        let step = if device == self.invitation.source.device {
            if has_receipt {
                SourceStopped
            } else if stop.is_some() {
                StopSource
            } else if has_controls {
                WaitingForStopRequest
            } else if check.is_some() {
                WriteControls
            } else {
                WaitingForRequest
            }
        } else {
            if destination.is_some_and(|value| value != device) {
                return Err(PrimaryExchangeError::WrongStep);
            }
            if published {
                ReceiverPublished
            } else if let Some(stop) = stop.as_ref().filter(|_| has_receipt) {
                let ready =
                    PrimaryMigrationTarget::saved_preparation(profile_directory, stop.operation())?;
                prepared_sources = ready.as_ref().map(|receipt| receipt.restored_sources);
                if ready.is_some() {
                    PublishReceiver
                } else {
                    PrepareReceiver
                }
            } else if stop.is_some() {
                WaitingForReceipt
            } else if has_controls {
                ConfirmReceiver
            } else if check.is_some() {
                WaitingForControls
            } else {
                RequestControls
            }
        };
        Ok(PrimaryExchangeProgress {
            step,
            archive: self.invitation.archive.backup_id,
            source: self.invitation.source.device,
            destination,
            objects: self.invitation.objects,
            originals: self.invitation.originals,
            prepared_sources,
        })
    }

    pub fn request_controls(&self, directory: &Path) -> Result<(), PrimaryExchangeError> {
        let profile = LocalProfile::open_inner(directory, false)?;
        if profile.identity().device == self.invitation.source.device
            || profile.publication().is_some()
        {
            return Err(PrimaryExchangeError::WrongStep);
        }
        let note = self.receiver_document(&profile, CHECK)?;
        let request = match read_json::<ControlCheckRequest>(&note)? {
            Some(existing) => existing,
            None => {
                if self.read::<ControlCheckRequest>(CHECK)?.is_some() {
                    return Err(PrimaryExchangeError::WrongStep);
                }
                let request = request_deletion_replay(
                    self.invitation.source.clone(),
                    profile.identity().device,
                    &self.archive()?,
                    self.invitation.floor.clone(),
                )?
                .request()
                .clone();
                write_json(&note, &request)?;
                request
            }
        };
        self.check_request(&request, ControlCheckPurpose::DeletionReplay)?;
        self.write_once(CHECK, &request)
    }

    pub fn write_controls(&self, directory: &Path) -> Result<(), PrimaryExchangeError> {
        let source = PrimaryMigrationSource::open(directory)?;
        let request = self.required::<ControlCheckRequest>(CHECK)?;
        self.check_request(&request, ControlCheckPurpose::DeletionReplay)?;
        if self.read::<ControlCheckRequest>(STOP)?.is_some() {
            return Err(PrimaryExchangeError::WrongStep);
        }
        let proof = source.attest_deletion_replay(&request)?;
        self.document(DELETIONS)?.write(proof.ledger_bytes())?;
        self.document(RULES)?.write(proof.source_rules())?;
        self.document(CONTROLS)?.write(proof.proof())?;
        Ok(())
    }

    pub fn confirm_receiver(&self, directory: &Path) -> Result<(), PrimaryExchangeError> {
        let profile = LocalProfile::open_inner(directory, false)?;
        require_receiver_memory(&profile)?;
        let check = self.receiver_check(&profile)?;
        let pending =
            PendingControlCheck::recover_deletion_replay(check, profile.identity().device)?;
        let note = self.receiver_document(&profile, STOP)?;
        if let Some(existing) = read_json::<ControlCheckRequest>(&note)? {
            recover_retirement_request(&profile, existing.operation())?;
            return self.write_once(STOP, &existing);
        }
        if self.read::<ControlCheckRequest>(STOP)?.is_some() {
            return Err(PrimaryExchangeError::WrongStep);
        }
        let archive = self.archive()?;
        let proof = self.required_bytes(CONTROLS)?;
        let ledger = Zeroizing::new(self.required_bytes(DELETIONS)?);
        let rules = Zeroizing::new(self.required_bytes(RULES)?);
        let mut schema = MigrationRegistry::default();
        schema.register(memoweave_lifecycle::deletion::migration())?;
        schema.register(memoweave_lifecycle::portable_migration())?;
        let scratch = tempfile::tempdir().map_err(|_| PrimaryExchangeError::Io)?;
        let scratch_key = RecoveryKey::generate();
        let isolation = Storage::open(
            scratch.path().join("isolated.db"),
            DatabaseKey::from_bytes(*scratch_key.expose_for_separate_storage()),
            &schema,
        )?;
        let replayed = replay_migration_copy(
            pending,
            &proof,
            &ledger,
            &rules,
            &archive,
            &isolation,
            || true,
        )?;
        let stop = replayed.request_retirement(&profile)?.request().clone();
        write_json(&note, &stop)?;
        self.write_once(STOP, &stop)
    }

    pub fn retire_source(&self, directory: &Path) -> Result<(), PrimaryExchangeError> {
        let request = self.required::<ControlCheckRequest>(STOP)?;
        self.check_request(&request, ControlCheckPurpose::PrimaryRetirement)?;
        let check = self.required::<ControlCheckRequest>(CHECK)?;
        self.check_request(&check, ControlCheckPurpose::DeletionReplay)?;
        if request.destination() != check.destination() {
            return Err(PrimaryExchangeError::WrongStep);
        }
        let receipt = match PrimaryMigrationSource::open(directory) {
            Ok(primary) => primary.retire(&request)?,
            Err(MigrationSourceError::Profile(ProfileError::PrimaryRetired)) => {
                PrimaryMigrationSource::resume_retirement(directory, &request)?
            }
            Err(error) => return Err(error.into()),
        };
        let document = self.document(RECEIPT)?;
        if let Some(existing) = document.read()? {
            if existing != receipt {
                return Err(PrimaryExchangeError::InvalidExchange);
            }
        } else {
            document.write(&receipt)?;
        }
        Ok(())
    }

    pub fn prepare_receiver(
        &self,
        directory: &Path,
        model: Arc<LocalProvider>,
    ) -> Result<PrimaryActivationReceipt, PrimaryExchangeError> {
        let request = self.receiving_stop(directory)?;
        let receipt = self.required_bytes(RECEIPT)?;
        let archive = self.archive()?;
        {
            let profile = LocalProfile::open_inner(directory, false)?;
            require_receiver_memory(&profile)?;
            let pending = recover_retirement_request(&profile, request.operation())?;
            let checked = pending.verify(&receipt)?;
            let resources = restore_resources(
                &profile,
                request.operation(),
                &archive,
                checked.checkpoint(),
            )?;
            authorize_sources(&profile, resources)?;
        }
        let target = PrimaryMigrationTarget::open(directory)?;
        Ok(target.prepare_activation(request.operation(), &receipt, &archive, model, || true)?)
    }

    pub fn publish_receiver(
        &self,
        directory: &Path,
    ) -> Result<PrimaryActivationReceipt, PrimaryExchangeError> {
        let request = self.receiving_stop(directory)?;
        let ready = PrimaryMigrationTarget::saved_preparation(directory, request.operation())?
            .ok_or(PrimaryExchangeError::WrongStep)?;
        Ok(PrimaryMigrationTarget::publish_activation(
            directory,
            &ready,
            || true,
        )?)
    }

    fn archive(&self) -> Result<RecoveredBackup, PrimaryExchangeError> {
        let path = publication::verify_path(self.directory.join("archive"), false)?;
        let key = RecoveryKey::from_bytes(self.invitation.archive_key);
        let archive = open_backup(&path, Some(&key))?;
        if migration_archive(archive.identity()?) != self.invitation.archive
            || archive.manifest().objects.len() != self.invitation.objects
            || archive.manifest().originals.len() != self.invitation.originals
        {
            return Err(PrimaryExchangeError::InvalidExchange);
        }
        Ok(archive)
    }

    fn check_request(
        &self,
        request: &ControlCheckRequest,
        purpose: ControlCheckPurpose,
    ) -> Result<(), PrimaryExchangeError> {
        if request.primary() != &self.invitation.source
            || request.archive() != &self.invitation.archive
            || request.purpose() != purpose
        {
            return Err(PrimaryExchangeError::InvalidExchange);
        }
        Ok(())
    }

    fn receiver_check(
        &self,
        profile: &LocalProfile,
    ) -> Result<ControlCheckRequest, PrimaryExchangeError> {
        let transfer = self.required::<ControlCheckRequest>(CHECK)?;
        if Some(&transfer)
            != read_json::<ControlCheckRequest>(&self.receiver_document(profile, CHECK)?)?.as_ref()
        {
            return Err(PrimaryExchangeError::WrongStep);
        }
        self.check_request(&transfer, ControlCheckPurpose::DeletionReplay)?;
        Ok(transfer)
    }

    fn receiving_stop(
        &self,
        directory: &Path,
    ) -> Result<ControlCheckRequest, PrimaryExchangeError> {
        let files = ProfileFiles::open(directory, false)?;
        let document = local_note(&files.key, &files.directory, self.id, STOP)?;
        let local: ControlCheckRequest =
            read_json(&document)?.ok_or(PrimaryExchangeError::WrongStep)?;
        let transfer = self.required::<ControlCheckRequest>(STOP)?;
        if local != transfer || transfer.destination() != files.identity.device {
            return Err(PrimaryExchangeError::WrongStep);
        }
        self.check_request(&transfer, ControlCheckPurpose::PrimaryRetirement)?;
        Ok(local)
    }

    fn receiver_document(
        &self,
        profile: &LocalProfile,
        kind: &str,
    ) -> Result<ProtectedDocument, PrimaryExchangeError> {
        local_note(&profile.key, profile.directory(), self.id, kind)
    }
    fn document(&self, kind: &str) -> Result<ProtectedDocument, PrimaryExchangeError> {
        exchange_document(&self.key, &self.directory, kind)
    }
    fn read<T: DeserializeOwned>(&self, kind: &str) -> Result<Option<T>, PrimaryExchangeError> {
        read_json(&self.document(kind)?)
    }
    fn required<T: DeserializeOwned>(&self, kind: &str) -> Result<T, PrimaryExchangeError> {
        self.read(kind)?.ok_or(PrimaryExchangeError::WrongStep)
    }
    fn required_bytes(&self, kind: &str) -> Result<Vec<u8>, PrimaryExchangeError> {
        self.document(kind)?
            .read()?
            .ok_or(PrimaryExchangeError::WrongStep)
    }
    fn write(&self, kind: &str, value: &impl Serialize) -> Result<(), PrimaryExchangeError> {
        write_json(&self.document(kind)?, value)
    }
    fn write_once<T: Serialize + DeserializeOwned + PartialEq>(
        &self,
        kind: &str,
        value: &T,
    ) -> Result<(), PrimaryExchangeError> {
        if let Some(previous) = self.read::<T>(kind)? {
            if &previous != value {
                return Err(PrimaryExchangeError::WrongStep);
            }
            return Ok(());
        }
        self.write(kind, value)
    }
}

fn exchange_directory(path: &Path) -> Result<PathBuf, PrimaryExchangeError> {
    let directory = path.canonicalize().map_err(|_| PrimaryExchangeError::Io)?;
    if !local(&directory) || !directory.is_dir() {
        return Err(PrimaryExchangeError::InvalidExchange);
    }
    Ok(directory)
}

fn exchange_document(
    key: &ProfileKey,
    directory: &Path,
    kind: &str,
) -> Result<ProtectedDocument, PrimaryExchangeError> {
    let path = directory.join(format!("{kind}.aead"));
    if path.try_exists().map_err(|_| PrimaryExchangeError::Io)? {
        publication::verify_path(path.clone(), true)?;
    }
    Ok(key.protected_document(path, &format!("OPS-transfer-{kind}-v1"))?)
}

fn local_note(
    key: &ProfileKey,
    directory: &Path,
    id: RunId,
    kind: &str,
) -> Result<ProtectedDocument, PrimaryExchangeError> {
    Ok(key.protected_document(
        directory.join(format!("handoff-{id}-{kind}.aead")),
        &format!("OPS-local-handoff-{kind}-v1"),
    )?)
}

fn read_json<T: DeserializeOwned>(
    document: &ProtectedDocument,
) -> Result<Option<T>, PrimaryExchangeError> {
    document
        .read()?
        .map(|bytes| {
            serde_json::from_slice(&Zeroizing::new(bytes))
                .map_err(|_| PrimaryExchangeError::InvalidExchange)
        })
        .transpose()
}

fn write_json(
    document: &ProtectedDocument,
    value: &impl Serialize,
) -> Result<(), PrimaryExchangeError> {
    let bytes = Zeroizing::new(
        serde_json::to_vec(value).map_err(|_| PrimaryExchangeError::InvalidExchange)?,
    );
    Ok(document.write(&bytes)?)
}

fn require_receiver_memory(profile: &LocalProfile) -> Result<(), PrimaryExchangeError> {
    if !profile.memory_allowed(Stage::Persist)
        || !profile.memory_allowed(Stage::QueryDisplay)
        || profile
            .policy()
            .global_stop()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?
            .is_some_and(|stop| stop.blocked)
    {
        return Err(PrimaryExchangeError::ReceiverMemoryRequired);
    }
    Ok(())
}

fn authorize_sources(
    profile: &LocalProfile,
    resources: BTreeMap<Resource, Option<i64>>,
) -> Result<(), PrimaryExchangeError> {
    let mut snapshot = profile
        .policy()
        .snapshot()
        .map_err(|_| ProfileError::ControlRecoveryRequired)?;
    let declared = snapshot
        .grants
        .iter()
        .filter(|grant| {
            grant.permission == Permission::Memory
                && grant.use_scope == UseScope::LongTerm
                && grant.purposes.contains("work_memory")
        })
        .flat_map(|grant| grant.resources.iter().cloned())
        .collect::<BTreeSet<_>>();
    let mut additions = BTreeMap::<_, BTreeSet<Resource>>::new();
    for (resource, deadline) in resources {
        if declared.contains(&resource) || !profile.retention().before_deadline(deadline) {
            continue;
        }
        let deadline = deadline
            .map(|value| {
                chrono::DateTime::from_timestamp_millis(value)
                    .ok_or(PrimaryExchangeError::InvalidExchange)
            })
            .transpose()?;
        additions.entry(deadline).or_default().insert(resource);
    }
    if additions.is_empty() {
        return Ok(());
    }
    snapshot
        .grants
        .extend(additions.into_iter().map(|(expires_at, resources)| Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources,
            purposes: ["work_memory".into()].into(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at,
            revoked: false,
        }));
    profile
        .policy()
        .replace_grants(
            snapshot.epochs.policy,
            snapshot.grants,
            "confirmed-primary-migration",
        )
        .map_err(|_| ProfileError::ControlRecoveryRequired)?;
    Ok(())
}
