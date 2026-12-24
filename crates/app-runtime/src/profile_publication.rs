//! Resolve the one database selected for normal profile startup.
use super::{ProfileError, ProfileIdentity, retirement};
use crate::profile::migration::PrimaryActivationReceipt;
use memoweave_domain::{SourceRef, Validate};
use memoweave_ingestion::{Availability, SourceRecord, SourceStore};
use memoweave_lifecycle::{DeletionCoordinator, sha256};
use memoweave_memory::recovery::{MemoryRecoveryControl, RecoveredEntityEvidence};
use memoweave_policy::{PolicyService, UseScope};
use memoweave_reporting::recovery::ReportRecoveryControl;
use memoweave_storage::{BlobStore, ProfileKey, Storage};
use memoweave_tasks::recovery::TaskRecoveryControl;
use memoweave_understanding::outcomes::RecoveredOutcomeReads;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PublishedPrimary {
    pub schema_version: u32,
    pub profile: Uuid,
    pub directory_sha256: String,
    pub scope_sha256: String,
    pub snapshot: Uuid,
    pub rules_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_sha256: Option<String>,
    pub receipt: PrimaryActivationReceipt,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SourceCustody {
    pub source: SourceRef,
    pub entity: memoweave_domain::EntityId,
    pub resource: memoweave_policy::Resource,
    pub permission_until: Option<i64>,
    pub original: bool,
}

pub(super) type PublishedSourceRules = BTreeMap<String, SourceCustody>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkCustody {
    pub source_rules_sha256: String,
    pub previous_owner: memoweave_domain::EntityId,
    pub events: RecoveredOutcomeReads,
    pub entities: RecoveredEntityEvidence,
}

pub(crate) struct PublishedWorkAccess {
    pub previous_owner: memoweave_domain::EntityId,
    pub events: Arc<RecoveredOutcomeReads>,
    pub entities: Arc<RecoveredEntityEvidence>,
    pub memory: Arc<MemoryRecoveryControl>,
    pub tasks: Arc<TaskRecoveryControl>,
    pub reports: Arc<ReportRecoveryControl>,
}

pub(super) fn directory_digest(root: &Path) -> String {
    let units: Vec<u8> = root
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    sha256(&units)
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn verify_path(path: PathBuf, file: bool) -> Result<PathBuf, ProfileError> {
    let valid_type = if file { path.is_file() } else { path.is_dir() };
    if !valid_type
        || path
            .canonicalize()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?
            != path
    {
        return Err(ProfileError::ControlRecoveryRequired);
    }
    Ok(path)
}

impl PublishedPrimary {
    pub fn directory(
        &self,
        root: &Path,
        identity: &ProfileIdentity,
    ) -> Result<PathBuf, ProfileError> {
        if self.schema_version != 2
            || self.profile != identity.profile
            || self.receipt.destination != identity.device
            || self.directory_sha256 != directory_digest(root)
            || !digest(&self.scope_sha256)
            || !digest(&self.rules_sha256)
            || self
                .work_sha256
                .as_ref()
                .is_some_and(|value| !digest(value))
            || !digest(&self.receipt.deletion_sha256)
            || !digest(&self.receipt.policy_sha256)
            || self.snapshot.is_nil()
            || self.receipt.shadow_epochs.validate().is_err()
            || self.receipt.shadow_memory_seq <= self.receipt.base_memory_seq
        {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        verify_path(
            root.join("primary-activation")
                .join(self.receipt.operation.to_string())
                .join(&self.scope_sha256),
            false,
        )
    }

    pub fn database(&self, directory: &Path) -> Result<PathBuf, ProfileError> {
        verify_path(directory.join(format!("{}.db", self.snapshot)), true)
    }

    pub fn source_rules(
        &self,
        key: &ProfileKey,
        directory: &Path,
    ) -> Result<PublishedSourceRules, ProfileError> {
        verify_path(directory.join("source-custody.aead"), true)?;
        let (bytes, rules) = read_source_rules(key, directory)?;
        if sha256(&bytes) != self.rules_sha256 || rules.len() != self.receipt.restored_sources {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        Ok(rules)
    }

    pub fn work_access(
        &self,
        key: &ProfileKey,
        root: &Path,
        directory: &Path,
    ) -> Result<Option<PublishedWorkAccess>, ProfileError> {
        let Some(expected) = self.work_sha256.as_ref() else {
            return Ok(None);
        };
        verify_path(directory.join("work-custody.aead"), true)?;
        let bytes = work_document(key, directory)?
            .read()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?
            .ok_or(ProfileError::ControlRecoveryRequired)?;
        if &sha256(&bytes) != expected {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        let work =
            serde_json::from_slice(&bytes).map_err(|_| ProfileError::ControlRecoveryRequired)?;
        super::migration::load_published_work(key, root, self.receipt.operation, work).map(Some)
    }

    pub fn check_head(
        &self,
        storage: &Storage,
        policy: &PolicyService,
        exact: bool,
    ) -> Result<(), ProfileError> {
        let journal = policy
            .control_journal_checkpoint()
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        let deletion = DeletionCoordinator::durable_checkpoint(&storage.read_view())
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        let sequence = storage.memory_seq().map_err(|_| ProfileError::Storage)?;
        let expected = &self.receipt;
        let adopted =
            DeletionCoordinator::adopted_migration_epoch(&storage.read_view(), expected.operation)
                .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        if adopted != Some(expected.shadow_epochs.deletion)
            || journal.epochs.deletion > deletion.deletion_epoch
            || sequence < expected.shadow_memory_seq
            || journal.epochs.policy < expected.shadow_epochs.policy
            || journal.epochs.deletion < expected.shadow_epochs.deletion
            || deletion.deletion_epoch == expected.shadow_epochs.deletion
                && deletion.sha256 != expected.deletion_sha256
            || exact
                && (sequence != expected.shadow_memory_seq
                    || journal.epochs != expected.shadow_epochs
                    || journal.sha256 != expected.policy_sha256)
        {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        Ok(())
    }
}

pub(super) fn read_source_rules(
    key: &ProfileKey,
    directory: &Path,
) -> Result<(Vec<u8>, PublishedSourceRules), ProfileError> {
    let bytes = source_document(key, directory)?
        .read()
        .map_err(|_| ProfileError::ControlRecoveryRequired)?
        .ok_or(ProfileError::ControlRecoveryRequired)?;
    let rules =
        serde_json::from_slice(&bytes).map_err(|_| ProfileError::ControlRecoveryRequired)?;
    Ok((bytes, rules))
}

pub(super) fn verify_sources(
    key: &ProfileKey,
    directory: &Path,
    db: &Storage,
    rules: &PublishedSourceRules,
    live: &dyn Fn() -> bool,
) -> Result<(), ProfileError> {
    let originals = verify_path(directory.join("blobs"), false)?;
    let blobs = BlobStore::new(originals, key).map_err(|_| ProfileError::Storage)?;
    let sources = SourceStore::new(
        db.module_writer("ING").map_err(|_| ProfileError::Storage)?,
        db.read_view(),
        Arc::new(blobs),
        Arc::new(|_, _| true),
    );
    for (key, rule) in rules {
        if !live() || rule.source.idempotency_key() != *key {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        let current = sources
            .current(&rule.source, &UseScope::LongTerm)
            .map_err(|_| ProfileError::ControlRecoveryRequired)?;
        if !rule.matches(&current)
            || (current.availability.raw == Availability::Available) != rule.original
        {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        if rule.original {
            let original = Zeroizing::new(
                sources
                    .display_raw_bytes(&rule.source, &UseScope::LongTerm)
                    .map_err(|_| ProfileError::ControlRecoveryRequired)?,
            );
            if sha256(&original) != current.content_sha256 {
                return Err(ProfileError::ControlRecoveryRequired);
            }
        }
    }
    Ok(())
}

pub(super) fn source_document(
    key: &ProfileKey,
    directory: &Path,
) -> Result<memoweave_storage::ProtectedDocument, ProfileError> {
    key.protected_document(
        directory.join("source-custody.aead"),
        "OPS-primary-source-custody-v1",
    )
    .map_err(|_| ProfileError::Authentication)
}

pub(super) fn work_document(
    key: &ProfileKey,
    directory: &Path,
) -> Result<memoweave_storage::ProtectedDocument, ProfileError> {
    key.protected_document(
        directory.join("work-custody.aead"),
        "OPS-primary-work-custody-v1",
    )
    .map_err(|_| ProfileError::Authentication)
}

impl SourceCustody {
    pub fn matches(&self, record: &SourceRecord) -> bool {
        self.source == record.source
            && self.entity == record.revision.entity_id
            && self.resource == record.resource
    }
}

pub(super) fn active_policy(
    key: &ProfileKey,
    directory: &Path,
) -> Result<memoweave_storage::ProtectedDocument, ProfileError> {
    verify_path(directory.join("policy.aead"), true)?;
    retirement::policy_document(key, directory)
}
