//! The transferable part of the durable ledger contains restrictions only.
use crate::{
    DeletionCoordinator, LifecycleError, LifecyclePreview, LifecycleSelector,
    selectors::valid_canonical_group, sha256,
};
use memoweave_domain::{
    EntityId, Epochs, MAX_WIRE_INTEGER, RunId, SourceRef, Validate,
    ports::{LifecycleAction, LifecycleArtifacts, LifecycleCommand},
};
use memoweave_storage::{CommandSpec, Migration, ReadView, Storage, StorageError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use zeroize::Zeroizing;

const VERSION: u32 = 1;
const MAX_REPLAY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeletionReplay {
    schema_version: u32,
    pub(crate) deletion_epoch: u64,
    pub(crate) sources: BTreeSet<String>,
    pub(crate) originals: BTreeSet<String>,
    pub(crate) groups: BTreeSet<String>,
    pub(crate) events: BTreeSet<EntityId>,
}

impl DeletionReplay {
    fn empty() -> Self {
        Self {
            schema_version: VERSION,
            deletion_epoch: 1,
            sources: BTreeSet::new(),
            originals: BTreeSet::new(),
            groups: BTreeSet::new(),
            events: BTreeSet::new(),
        }
    }

    fn merge(&mut self, inherited: Self) {
        self.deletion_epoch = self.deletion_epoch.max(inherited.deletion_epoch);
        self.sources.extend(inherited.sources);
        self.originals.extend(inherited.originals);
        self.groups.extend(inherited.groups);
        self.events.extend(inherited.events);
    }

    pub(crate) fn authenticate(
        bytes: &[u8],
        deletion_epoch: u64,
        expected_sha256: &str,
    ) -> Result<Self, LifecycleError> {
        if bytes.len() > MAX_REPLAY_BYTES || sha256(bytes) != expected_sha256 {
            return Err(LifecycleError::NotAuthorized);
        }
        let replay: Self = serde_json::from_slice(bytes).map_err(|_| LifecycleError::Invalid)?;
        if replay.schema_version != VERSION
            || !(1..=MAX_WIRE_INTEGER).contains(&deletion_epoch)
            || replay.deletion_epoch != deletion_epoch
            || replay
                .groups
                .iter()
                .any(|group| !valid_canonical_group(group))
        {
            return Err(LifecycleError::Stale);
        }
        Ok(replay)
    }

    pub(crate) fn denies_source(&self, source: &SourceRef) -> bool {
        let key = source.idempotency_key();
        self.sources.contains(&key) || self.groups.contains(&format!("source:{key}"))
    }

    pub(crate) fn denies_original(&self, source: &SourceRef) -> bool {
        self.denies_source(source) || self.originals.contains(&source.idempotency_key())
    }
}

pub fn migration_deletion_migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 9,
        tables: &["lif_migration_deletions"],
        sql: "CREATE TABLE lif_migration_deletions(
                  operation_id TEXT PRIMARY KEY, source_epoch INTEGER NOT NULL,
                  applied_epoch INTEGER NOT NULL UNIQUE, applied_policy INTEGER NOT NULL,
                  source_sha256 TEXT NOT NULL,
                  ledger_json TEXT NOT NULL);",
    }
}

/// Restriction-only input. The composition root supplies the digest and epoch
/// it verified against the old primary's signed, committed retirement.
pub struct MigrationDeletion<'a> {
    pub operation: RunId,
    pub source_epoch: u64,
    pub source_sha256: &'a str,
    pub ledger: &'a [u8],
    pub applied_epochs: Epochs,
}

fn has_migration_storage(reader: &ReadView) -> Result<bool, LifecycleError> {
    reader
        .query(|db| {
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='lif_migration_deletions' AND type='table')",
                [],
                |row| row.get(0),
            )
        })
        .map_err(|_| LifecycleError::Persistence)
}

pub(crate) fn migrated_deletions(reader: &ReadView) -> Result<DeletionReplay, LifecycleError> {
    let mut restrictions = DeletionReplay::empty();
    if !has_migration_storage(reader)? {
        return Ok(restrictions);
    }
    let rows = reader
        .query(|db| {
            db.query_map(
                "SELECT source_epoch,applied_epoch,source_sha256,ledger_json
                 FROM lif_migration_deletions ORDER BY applied_epoch",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
        })
        .map_err(|_| LifecycleError::Persistence)?;
    for (source, applied, digest, body) in rows {
        let source = u64::try_from(source).map_err(|_| LifecycleError::Invalid)?;
        let applied = u64::try_from(applied).map_err(|_| LifecycleError::Invalid)?;
        if applied <= source || applied > MAX_WIRE_INTEGER {
            return Err(LifecycleError::Invalid);
        }
        let mut replay = DeletionReplay::authenticate(body.as_bytes(), source, &digest)?;
        replay.deletion_epoch = applied;
        restrictions.merge(replay);
    }
    Ok(restrictions)
}

pub struct DurableDeletionCheckpoint {
    pub deletion_epoch: u64,
    pub sha256: String,
    replay: Zeroizing<Vec<u8>>,
    restrictions: DeletionReplay,
}

impl DurableDeletionCheckpoint {
    pub fn replay_bytes(&self) -> &[u8] {
        &self.replay
    }

    pub fn allows_source(&self, source: &SourceRef) -> bool {
        !self.restrictions.denies_source(source)
    }

    pub fn allows_original(&self, source: &SourceRef) -> bool {
        !self.restrictions.denies_original(source)
    }

    pub fn allows_canonical_group(&self, group: &str) -> bool {
        valid_canonical_group(group) && !self.restrictions.groups.contains(group)
    }

    pub fn allows_event(&self, id: EntityId) -> bool {
        !self.restrictions.events.contains(&id)
    }
}

impl DeletionCoordinator {
    pub fn adopted_migration_epoch(
        reader: &ReadView,
        operation: RunId,
    ) -> Result<Option<u64>, LifecycleError> {
        let values = reader
            .query(|db| {
                db.query_map(
                    "SELECT applied_epoch FROM lif_migration_deletions WHERE operation_id=?1",
                    [operation.to_string()],
                    |row| row.get::<_, i64>(0),
                )
            })
            .map_err(|_| LifecycleError::Persistence)?;
        values.first().copied().map(u64::try_from).transpose()
            .map_err(|_| LifecycleError::Invalid)
    }

    /// Install the authenticated old restrictions into an unopened receiving
    /// database. No cleanup command or device receipt is recreated.
    pub fn adopt_migration_deletions(
        storage: &Storage,
        input: &MigrationDeletion<'_>,
        live: impl Fn() -> bool,
    ) -> Result<DurableDeletionCheckpoint, LifecycleError> {
        if !live() || input.applied_epochs.validate().is_err() {
            return Err(LifecycleError::NotAuthorized);
        }
        let applied = input.applied_epochs.deletion;
        let authenticated =
            DeletionReplay::authenticate(input.ledger, input.source_epoch, input.source_sha256)?;
        let body = std::str::from_utf8(input.ledger).map_err(|_| LifecycleError::Invalid)?;
        let reader = storage.read_view();
        if !has_migration_storage(&reader)? {
            return Err(LifecycleError::Unsupported);
        }
        let writer = storage
            .module_writer("LIF")
            .map_err(|_| LifecycleError::Persistence)?;
        let seq = writer
            .memory_seq()
            .map_err(|_| LifecycleError::Persistence)?;
        let base = Self::durable_checkpoint(&reader)?;
        let old = reader
            .query(|db| {
                db.query_map(
                    "SELECT applied_epoch,applied_policy,source_sha256 FROM lif_migration_deletions WHERE operation_id=?1",
                    [input.operation.to_string()],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)),
                )
            })
            .map_err(|_| LifecycleError::Persistence)?;
        if let Some((prior_epoch, prior_policy, prior_digest)) = old.first() {
            if *prior_epoch == applied as i64
                && *prior_policy == input.applied_epochs.policy as i64
                && prior_digest == input.source_sha256
                && live()
            {
                return Ok(base);
            }
            return Err(LifecycleError::Stale);
        }
        if applied <= base.deletion_epoch || applied <= authenticated.deletion_epoch {
            return Err(LifecycleError::Stale);
        }
        let hash = serde_json::to_vec(&(
            input.source_epoch,
            input.source_sha256,
            &input.applied_epochs,
        ))
        .map_err(|_| LifecycleError::Invalid)?;
        writer
            .command_at_memory_seq(
                &CommandSpec {
                    idempotency_key: format!("lif:migration-deletions:{}", input.operation),
                    input_hash: sha256(&hash),
                    epochs: input.applied_epochs.clone(),
                    compare_and_swap: vec![],
                },
                seq,
                || {
                    live()
                        .then_some(())
                        .ok_or_else(|| StorageError::Rejected("migration_authority_changed".into()))
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO lif_migration_deletions VALUES(?1,?2,?3,?4,?5,?6)",
                        rusqlite::params![
                            input.operation.to_string(),
                            input.source_epoch as i64,
                            applied as i64,
                            input.applied_epochs.policy as i64,
                            input.source_sha256,
                            body
                        ],
                    )?;
                    Ok(serde_json::json!(true))
                },
            )
            .map_err(|_| LifecycleError::Persistence)?;
        Self::durable_checkpoint(&reader)
    }

    /// Snapshot the durable rows and check their source selectors against the
    /// committed commands. Root separately authenticates the current POL epoch.
    pub fn durable_checkpoint(
        reader: &ReadView,
    ) -> Result<DurableDeletionCheckpoint, LifecycleError> {
        let rows = reader
            .query(|db| {
                db.query_map(
                    "SELECT 'operation', operation_id, command_json, preview_json FROM lif_operations
                     UNION ALL SELECT 'source', source_key, artifacts, '' FROM lif_denials
                     UNION ALL SELECT 'group', group_key, operation_id, '' FROM lif_group_denials",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                        ))
                    },
                )
            })
            .map_err(|_| LifecycleError::Persistence)?;
        let mut replay = DeletionReplay::empty();
        let mut expected_sources = BTreeSet::new();
        let mut expected_originals = BTreeSet::new();
        let mut forget_operations = BTreeSet::new();
        let mut group_owners = BTreeSet::new();
        for (kind, key, payload, preview) in rows {
            match kind.as_str() {
                "operation" => {
                    let command: LifecycleCommand =
                        serde_json::from_str(&payload).map_err(|_| LifecycleError::Invalid)?;
                    let preview: LifecyclePreview =
                        serde_json::from_str(&preview).map_err(|_| LifecycleError::Invalid)?;
                    if !matches!(
                        command.action,
                        LifecycleAction::Delete | LifecycleAction::Exclude
                    ) || command.scope.epochs.validate().is_err()
                        || command.operation_id.to_string() != key
                        || preview.operation_id != command.operation_id
                        || preview.targets != command.targets
                        || preview.artifacts != command.artifacts
                        || command.targets.is_empty()
                        || command
                            .targets
                            .iter()
                            .any(|source| source.validate().is_err())
                    {
                        return Err(LifecycleError::Invalid);
                    }
                    replay.deletion_epoch =
                        replay.deletion_epoch.max(command.scope.epochs.deletion);
                    let denied = match command.artifacts {
                        LifecycleArtifacts::AllArtifacts => &mut expected_sources,
                        LifecycleArtifacts::BinaryOnly => &mut expected_originals,
                    };
                    denied.extend(command.targets.iter().map(SourceRef::idempotency_key));
                    if preview.selector.closes_canonical_groups() {
                        forget_operations.insert(key);
                    }
                    if let LifecycleSelector::ForgetEvent { event_id } = preview.selector {
                        replay.events.insert(event_id);
                    }
                }
                "source" if payload == "all_artifacts" => {
                    replay.sources.insert(key);
                }
                "source" if payload == "binary_only" => {
                    replay.originals.insert(key);
                }
                "group" if valid_canonical_group(&key) => {
                    replay.groups.insert(key);
                    group_owners.insert(payload);
                }
                _ => return Err(LifecycleError::Invalid),
            }
        }
        if replay.sources != expected_sources
            || replay.originals != expected_originals
            || !group_owners.is_subset(&forget_operations)
        {
            return Err(LifecycleError::Invalid);
        }
        replay.merge(migrated_deletions(reader)?);
        let bytes =
            Zeroizing::new(serde_json::to_vec(&replay).map_err(|_| LifecycleError::Invalid)?);
        if bytes.len() > MAX_REPLAY_BYTES {
            return Err(LifecycleError::Unsupported);
        }
        Ok(DurableDeletionCheckpoint {
            deletion_epoch: replay.deletion_epoch,
            sha256: sha256(&bytes),
            replay: bytes,
            restrictions: replay,
        })
    }
}
