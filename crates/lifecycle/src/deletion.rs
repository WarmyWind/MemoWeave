//! Deny before asynchronous cleanup. Failed persistence remains restricted in
//! this process and is retryable; it never reports a durable deletion receipt.
use crate::*;
pub use crate::deletion_replay::{DurableDeletionCheckpoint, MigrationDeletion, migration_deletion_migration};
use memoweave_domain::{ports::*, *};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, RwLock},
};

pub fn migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 1,
        tables: &[
            "lif_denials",
            "lif_group_denials",
            "lif_operations",
            "lif_participant_steps",
        ],
        sql: "CREATE TABLE lif_denials(source_key TEXT NOT NULL,artifacts TEXT NOT NULL,operation_id TEXT NOT NULL,PRIMARY KEY(source_key,artifacts)); CREATE TABLE lif_group_denials(group_key TEXT PRIMARY KEY,operation_id TEXT NOT NULL); CREATE TABLE lif_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,command_json TEXT NOT NULL,preview_json TEXT NOT NULL,flush_complete INTEGER NOT NULL); CREATE TABLE lif_participant_steps(operation_id TEXT NOT NULL,module_id TEXT NOT NULL,receipt_json TEXT NOT NULL,PRIMARY KEY(operation_id,module_id));",
    }
}
pub type DeletionGate = Arc<dyn Fn(&LifecyclePreview, &AccessScope) -> bool + Send + Sync>;
/// Core must cancel old work and invalidate affected caches before returning.
/// This hook must not wait on the main storage writer.
pub type RuntimeInvalidator =
    Arc<dyn Fn(&LifecycleCommand) -> Result<(), DomainError> + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletionProgress {
    pub operation_id: RunId,
    pub durable_tombstone: bool,
    pub applied_epochs: Epochs,
    pub runtime_invalidated: bool,
    pub local_complete: bool,
    pub receipts: Vec<LifecycleReceipt>,
    pub pending_modules: Vec<String>,
    pub copies: Vec<CopyImpact>,
    /// Internal copy accounting uses the committed command's exact origin scope.
    #[serde(skip)]
    pub device_targets: Vec<SourceRef>,
}

/// Exact origin-device targets from a committed, explicitly approved deletion.
#[derive(Clone)]
pub struct DurableDeviceDeletion {
    pub operation_id: RunId,
    pub artifacts: LifecycleArtifacts,
    pub targets: Vec<SourceRef>,
}

#[derive(Default)]
struct Denials {
    source: BTreeSet<String>,
    binary: BTreeSet<String>,
    groups: BTreeSet<String>,
    migrated_events: BTreeSet<EntityId>,
    deletion_epoch: u64,
    pending: BTreeMap<RunId, (String, LifecycleCommand)>,
    device_deletions: BTreeMap<DeviceId, Arc<Vec<DurableDeviceDeletion>>>,
}

impl Denials {
    fn remember_device_deletion(&mut self, command: &LifecycleCommand) {
        if !matches!(command.action, LifecycleAction::Delete) {
            return;
        }
        let mut by_device: BTreeMap<DeviceId, Vec<SourceRef>> = BTreeMap::new();
        for source in &command.targets {
            by_device
                .entry(source.device_id)
                .or_default()
                .push(source.clone());
        }
        for (device, targets) in by_device {
            let operations = Arc::make_mut(self.device_deletions.entry(device).or_default());
            operations.push(DurableDeviceDeletion {
                operation_id: command.operation_id,
                artifacts: command.artifacts.clone(),
                targets,
            });
        }
    }
}
pub struct DeletionCoordinator {
    writer: ModuleWriter,
    reader: ReadView,
    registry: Arc<ParticipantRegistry>,
    gate: DeletionGate,
    invalidator: RuntimeInvalidator,
    state: RwLock<Denials>,
    serial: Mutex<()>,
    cleaning: Mutex<BTreeSet<RunId>>,
}
struct Cleaning<'a> {
    active: &'a Mutex<BTreeSet<RunId>>,
    operation: RunId,
}
impl Drop for Cleaning<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.operation);
        }
    }
}
fn fail(_: impl std::fmt::Display) -> LifecycleError {
    LifecycleError::Persistence
}
impl DeletionCoordinator {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        registry: Arc<ParticipantRegistry>,
        gate: DeletionGate,
        invalidator: RuntimeInvalidator,
    ) -> Result<Self, LifecycleError> {
        let inherited = crate::deletion_replay::migrated_deletions(&reader)?;
        let mut state = Denials {
            deletion_epoch: inherited.deletion_epoch,
            source: inherited.sources,
            binary: inherited.originals,
            groups: inherited.groups,
            migrated_events: inherited.events,
            ..Denials::default()
        };
        for (key, kind) in reader
            .query(|c| {
                c.query_map("SELECT source_key,artifacts FROM lif_denials", [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
            })
            .map_err(fail)?
        {
            if kind == "binary_only" {
                state.binary.insert(key);
            } else {
                state.source.insert(key);
            }
        }
        state.groups.extend(
            reader
                .query(|c| {
                    c.query_map("SELECT group_key FROM lif_group_denials", [], |r| {
                        r.get::<_, String>(0)
                    })
                })
                .map_err(fail)?,
        );
        for body in reader
            .query(|c| {
                c.query_map(
                    "SELECT command_json FROM lif_operations ORDER BY rowid",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(fail)?
        {
            let command: LifecycleCommand = serde_json::from_str(&body).map_err(fail)?;
            state.deletion_epoch = state.deletion_epoch.max(command.scope.epochs.deletion);
            state.remember_device_deletion(&command);
        }
        Ok(Self {
            writer,
            reader,
            registry,
            gate,
            invalidator,
            state: RwLock::new(state),
            serial: Mutex::new(()),
            cleaning: Mutex::new(BTreeSet::new()),
        })
    }
    pub fn deletion_epoch(&self) -> u64 {
        self.state
            .read()
            .map(|s| s.deletion_epoch)
            .unwrap_or(MAX_WIRE_INTEGER)
    }
    /// Exact durable restriction only. Root must still check current policy;
    /// this does not authorize reads, exports, new inference or new actions.
    pub fn permits_cleanup(&self, command: &LifecycleCommand) -> bool {
        matches!(
            command.action,
            LifecycleAction::Delete | LifecycleAction::Exclude
        ) && command.scope.epochs.validate().is_ok()
            && command.scope.epochs.deletion <= self.deletion_epoch()
            && self.operation(command.operation_id).is_ok_and(|row| {
                row.is_some_and(|(_, stored, _, _)| {
                    serde_json::to_value(&stored)
                        .ok()
                        .zip(serde_json::to_value(command).ok())
                        .is_some_and(|(a, b)| a == b)
                })
            })
    }
    pub fn allows_source(&self, source: &SourceRef) -> bool {
        self.state.read().is_ok_and(|state| {
            let key = source.idempotency_key();
            !state.source.contains(&key) && !state.groups.contains(&format!("source:{key}"))
        })
    }
    pub fn allows_binary(&self, source: &SourceRef) -> bool {
        self.state.read().is_ok_and(|s| {
            let key = source.idempotency_key();
            !s.source.contains(&key)
                && !s.binary.contains(&key)
                && !s.groups.contains(&format!("source:{key}"))
        })
    }
    pub fn allows_migrated_event(&self, event: EntityId) -> bool {
        self.state.read().is_ok_and(|state| !state.migrated_events.contains(&event))
    }
    pub fn allows_canonical_group(&self, group: &str) -> bool {
        self.state.read().is_ok_and(|s| !s.groups.contains(group))
    }

    /// Cleanup commands for this origin only. Uncommitted restrictions block
    /// reads and transfers locally and cannot yet authorize device cleanup.
    pub fn device_deletions(
        &self,
        device: DeviceId,
        deletion_epoch: u64,
    ) -> Result<Option<Arc<Vec<DurableDeviceDeletion>>>, LifecycleError> {
        let state = self.state.read().map_err(fail)?;
        if state.deletion_epoch != deletion_epoch || !state.pending.is_empty() {
            return Err(LifecycleError::Stale);
        }
        Ok(state.device_deletions.get(&device).cloned())
    }

    fn operation(
        &self,
        id: RunId,
    ) -> Result<Option<(String, LifecycleCommand, LifecyclePreview, bool)>, LifecycleError> {
        let rows=self.reader.query(|c|c.query_map("SELECT input_hash,command_json,preview_json,flush_complete FROM lif_operations WHERE operation_id=?1",[id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,bool>(3)?)))).map_err(fail)?;
        rows.first()
            .map(|(hash, c, p, flush)| {
                Ok((
                    hash.clone(),
                    serde_json::from_str(c).map_err(fail)?,
                    serde_json::from_str(p).map_err(fail)?,
                    *flush,
                ))
            })
            .transpose()
    }
    pub fn begin(
        &self,
        inventory: &ScopeInventory,
        preview: &LifecyclePreview,
        approval: &AccessScope,
    ) -> Result<DeletionProgress, LifecycleError> {
        self.begin_inner(inventory, preview, approval, None)
    }
    /// Bind a native preview to the snapshot actually used by its inventory.
    /// A commit between review and deletion fails before publishing denials.
    pub fn begin_at_memory_seq(
        &self,
        inventory: &ScopeInventory,
        preview: &LifecyclePreview,
        approval: &AccessScope,
        expected_memory_seq: u64,
    ) -> Result<DeletionProgress, LifecycleError> {
        if expected_memory_seq.max(1) != inventory.revision {
            return Err(LifecycleError::Stale);
        }
        self.begin_inner(inventory, preview, approval, Some(expected_memory_seq))
    }
    fn begin_inner(
        &self,
        inventory: &ScopeInventory,
        preview: &LifecyclePreview,
        approval: &AccessScope,
        expected_memory_seq: Option<u64>,
    ) -> Result<DeletionProgress, LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        if matches!(preview.selector, LifecycleSelector::Export { .. })
            || approval.epochs != preview.epochs
            || preview
                .targets
                .iter()
                .any(|s| !approval.allowed_sources.contains(s))
            || !(self.gate)(preview, approval)
        {
            return Err(LifecycleError::NotAuthorized);
        }
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(preview, approval.grant_id)).map_err(fail)?)
        );
        if let Some((old, command, stored, flush)) = self.operation(preview.operation_id)? {
            if old != hash {
                return Err(LifecycleError::Stale);
            }
            self.remember_committed(&command)?;
            drop(_serial);
            return self.clean(&command, &stored, flush);
        }
        inventory.check_preview(preview)?;
        if inventory
            .sources
            .iter()
            .filter(|s| preview.targets.contains(&s.source))
            .any(|s| s.use_scope != Some(memoweave_policy::UseScope::LongTerm))
        {
            return Err(LifecycleError::Unsupported);
        }
        let (command, already_restricted) = {
            let state = self.state.read().map_err(fail)?;
            if let Some((old, c)) = state.pending.get(&preview.operation_id) {
                if old != &hash {
                    return Err(LifecycleError::Stale);
                }
                (c.clone(), true)
            } else {
                if preview.epochs.deletion < state.deletion_epoch
                    || preview.epochs.deletion >= MAX_WIRE_INTEGER
                {
                    return Err(LifecycleError::Stale);
                }
                let epochs = Epochs {
                    policy: preview.epochs.policy,
                    deletion: preview.epochs.deletion + 1,
                };
                let command = LifecycleCommand {
                    operation_id: preview.operation_id,
                    action: if matches!(preview.selector, LifecycleSelector::RevokeMemory { .. }) {
                        LifecycleAction::Exclude
                    } else {
                        LifecycleAction::Delete
                    },
                    scope: AccessScope {
                        grant_id: approval.grant_id,
                        epochs: epochs.clone(),
                        allowed_sources: preview.targets.clone(),
                        purpose: "lifecycle-confirmed-user-intent".into(),
                    },
                    targets: preview.targets.clone(),
                    artifacts: preview.artifacts.clone(),
                };
                (command, false)
            }
        };
        let groups = if preview.selector.closes_canonical_groups() {
            let targets = preview
                .targets
                .iter()
                .map(SourceRef::idempotency_key)
                .collect::<BTreeSet<_>>();
            inventory
                .sources
                .iter()
                .filter(|s| targets.contains(&s.source.idempotency_key()))
                .map(|s| s.canonical_group.clone())
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        let restrict = || -> Result<(), StorageError> {
            if already_restricted {
                return Ok(());
            }
            let mut state = self
                .state
                .write()
                .map_err(|_| StorageError::WriterUnavailable)?;
            state.deletion_epoch = command.scope.epochs.deletion;
            let target = if command.artifacts == LifecycleArtifacts::BinaryOnly {
                &mut state.binary
            } else {
                &mut state.source
            };
            target.extend(command.targets.iter().map(SourceRef::idempotency_key));
            state.groups.extend(groups.iter().cloned());
            state
                .pending
                .insert(command.operation_id, (hash.clone(), command.clone()));
            Ok(())
        };
        let flushed = if expected_memory_seq.is_none() {
            restrict().map_err(fail)?;
            (self.invalidator)(&command).is_ok()
        } else {
            false
        };
        let spec = CommandSpec {
            idempotency_key: format!("lif:deny:{}", preview.operation_id),
            input_hash: hash.clone(),
            epochs: command.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        let raw = serde_json::to_string(&command).map_err(fail)?;
        let plan = serde_json::to_string(preview).map_err(fail)?;
        let authorize = || {
            if (self.gate)(preview, approval) {
                Ok(())
            } else {
                Err(StorageError::Rejected("lifecycle-authority-revoked".into()))
            }
        };
        let write = |tx: &memoweave_storage::TxContext<'_>| {
            if expected_memory_seq.is_some() {
                restrict()?;
            }
            tx.execute(
                "INSERT INTO lif_operations VALUES(?1,?2,?3,?4,?5)",
                rusqlite::params![preview.operation_id.to_string(), hash, raw, plan, flushed],
            )?;
            for source in &command.targets {
                tx.execute("INSERT INTO lif_denials VALUES(?1,?2,?3) ON CONFLICT(source_key,artifacts) DO NOTHING",[source.idempotency_key(),if command.artifacts==LifecycleArtifacts::BinaryOnly {"binary_only".into()}else{"all_artifacts".into()},command.operation_id.to_string()])?;
            }
            for group in &groups {
                tx.execute(
                    "INSERT INTO lif_group_denials VALUES(?1,?2) ON CONFLICT(group_key) DO NOTHING",
                    [group.clone(), command.operation_id.to_string()],
                )?;
            }
            tx.emit(
                "lifecycle.denial.durable",
                json!({"operation_id":command.operation_id,"targets":command.targets.len()}),
            )?;
            Ok(json!(true))
        };
        let result = match expected_memory_seq.filter(|_| !already_restricted) {
            Some(sequence) => self
                .writer
                .command_at_memory_seq(&spec, sequence, authorize, write),
            None => self.writer.command(&spec, authorize, write),
        };
        result.map_err(|err| {
            if matches!(err, StorageError::Conflict) {
                LifecycleError::Stale
            } else {
                fail(err)
            }
        })?;
        self.remember_committed(&command)?;
        drop(_serial);
        self.clean(&command, preview, flushed)
    }

    fn remember_committed(&self, command: &LifecycleCommand) -> Result<(), LifecycleError> {
        let mut state = self.state.write().map_err(fail)?;
        if state.pending.remove(&command.operation_id).is_some() {
            state.remember_device_deletion(command);
        }
        Ok(())
    }
    pub fn resume(&self, operation_id: RunId) -> Result<DeletionProgress, LifecycleError> {
        let _serial = self.serial.lock().map_err(fail)?;
        let (_, command, preview, flushed) = self
            .operation(operation_id)?
            .ok_or(LifecycleError::Invalid)?;
        drop(_serial);
        self.clean(&command, &preview, flushed)
    }
    /// Read committed local receipts without re-running participants. Paired
    /// devices and independent copies keep their original disposition.
    pub fn progress(
        &self,
        operation_id: RunId,
    ) -> Result<Option<DeletionProgress>, LifecycleError> {
        let Some((_, command, preview, flushed)) = self.operation(operation_id)? else {
            return Ok(None);
        };
        Ok(Some(self.receipt_progress(&command, &preview, flushed)?))
    }
    pub fn recent(&self, limit: usize) -> Result<Vec<DeletionProgress>, LifecycleError> {
        if !(1..=50).contains(&limit) {
            return Err(LifecycleError::Invalid);
        }
        let ids = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT operation_id FROM lif_operations ORDER BY rowid DESC LIMIT ?1",
                    [limit as i64],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(fail)?;
        let mut result = Vec::with_capacity(ids.len());
        for id in ids {
            let operation = serde_json::from_value(serde_json::Value::String(id)).map_err(fail)?;
            result.push(
                self.progress(operation)?
                    .ok_or(LifecycleError::Persistence)?,
            );
        }
        Ok(result)
    }
    pub fn managed_backup_invalidations(&self) -> Result<BTreeSet<RunId>, LifecycleError> {
        Self::durable_backup_invalidations(&self.reader)
    }

    pub fn durable_backup_invalidations(
        reader: &ReadView,
    ) -> Result<BTreeSet<RunId>, LifecycleError> {
        reader.query(|db| db.query_map(
            "SELECT DISTINCT json_extract(copy.value,'$.copy_id') FROM lif_operations p
             JOIN json_each(p.preview_json,'$.copies') copy
             WHERE json_extract(copy.value,'$.disposition')='pending_backup_rewrite_or_invalidation'",
            [], |row| row.get::<_, String>(0),
        )).map_err(fail)?.into_iter().map(|id| serde_json::from_value(json!(id)).map_err(fail)).collect()
    }
    /// The shell's recent-history limit does not bound the recovery ledger.
    pub fn unfinished_local(&self) -> Result<Vec<RunId>, LifecycleError> {
        let ids = self.reader.query(|c| {
            c.query_map("SELECT operation_id FROM lif_operations ORDER BY rowid", [], |row| row.get::<_, String>(0))
        }).map_err(fail)?;
        let mut pending = Vec::new();
        for id in ids {
            let operation = serde_json::from_value(serde_json::Value::String(id)).map_err(fail)?;
            let progress = self.progress(operation)?.ok_or(LifecycleError::Persistence)?;
            if !progress.local_complete {
                pending.push(operation);
            }
        }
        Ok(pending)
    }
    fn required_owners(&self, command: &LifecycleCommand) -> BTreeSet<&'static str> {
        let mut required: BTreeSet<_> = if command.artifacts == LifecycleArtifacts::BinaryOnly {
            ["ING"].into_iter().collect()
        } else {
            ["ING", "MEM", "UND", "RET"].into_iter().collect()
        };
        required.extend(
            self.registry
                .participants()
                .filter(|p| {
                    command.artifacts != LifecycleArtifacts::BinaryOnly
                        || p.capabilities().binary_only
                })
                .map(|p| p.module_id()),
        );
        required
    }
    fn valid_receipt(receipt: &LifecycleReceipt, command: &LifecycleCommand, owner: &str) -> bool {
        receipt.operation_id == command.operation_id
            && receipt.module_id == owner
            && receipt.applied_epochs == command.scope.epochs
            && receipt.remaining <= MAX_WIRE_INTEGER
            && receipt.complete == (receipt.remaining == 0)
    }
    fn cleanup_port(
        &self,
        owner: &str,
        artifacts: &LifecycleArtifacts,
    ) -> Option<&dyn LifecycleParticipant> {
        self.registry.participants().find_map(|port| {
            let caps = port.capabilities();
            (port.module_id() == owner
                && caps.contract_version == 2
                && caps.invalidate
                && caps.cleanup
                && (*artifacts != LifecycleArtifacts::BinaryOnly || caps.binary_only))
                .then_some(port.as_ref())
        })
    }
    fn receipt_progress(
        &self,
        command: &LifecycleCommand,
        preview: &LifecyclePreview,
        flushed: bool,
    ) -> Result<DeletionProgress, LifecycleError> {
        let required = self.required_owners(command);
        let mut receipts = Vec::new();
        if flushed {
            let rows = self.reader.query(|c| {
                c.query_map("SELECT module_id,receipt_json FROM lif_participant_steps WHERE operation_id=?1 ORDER BY module_id", [command.operation_id.to_string()], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            }).map_err(fail)?;
            for (owner, body) in rows {
                let receipt: LifecycleReceipt = serde_json::from_str(&body).map_err(fail)?;
                if required.contains(owner.as_str())
                    && Self::valid_receipt(&receipt, command, &owner)
                {
                    receipts.push(receipt);
                }
            }
        }
        let pending_modules = required
            .into_iter()
            .filter(|owner| {
                self.cleanup_port(owner, &command.artifacts).is_none()
                    || !receipts.iter().any(|r| r.module_id == *owner && r.complete)
            })
            .map(str::to_owned)
            .collect::<Vec<_>>();
        Ok(DeletionProgress {
            operation_id: command.operation_id,
            durable_tombstone: true,
            applied_epochs: command.scope.epochs.clone(),
            runtime_invalidated: flushed,
            local_complete: flushed && pending_modules.is_empty(),
            receipts,
            pending_modules,
            copies: preview.copies.clone(),
            device_targets: if matches!(command.action, LifecycleAction::Delete) {
                command.targets.clone()
            } else {
                vec![]
            },
        })
    }
    fn clean(
        &self,
        command: &LifecycleCommand,
        preview: &LifecyclePreview,
        was_flushed: bool,
    ) -> Result<DeletionProgress, LifecycleError> {
        if !self
            .cleaning
            .lock()
            .map_err(fail)?
            .insert(command.operation_id)
        {
            return self
                .progress(command.operation_id)?
                .ok_or(LifecycleError::Persistence);
        }
        // A duplicate request observes the ledger while this operation runs.
        // Other operations remain independent even if a provider is blocked.
        let _cleanup = Cleaning {
            active: &self.cleaning,
            operation: command.operation_id,
        };
        let was_flushed = was_flushed
            || self
                .operation(command.operation_id)?
                .is_some_and(|(_, _, _, flushed)| flushed);
        let current = self.receipt_progress(command, preview, was_flushed)?;
        if current.local_complete {
            return Ok(current);
        }
        let flushed = was_flushed || (self.invalidator)(command).is_ok();
        if flushed && !was_flushed {
            let spec = CommandSpec {
                idempotency_key: format!("lif:flushed:{}", command.operation_id),
                input_hash: format!("{:x}", Sha256::digest(b"runtime-invalidated-v1")),
                epochs: command.scope.epochs.clone(),
                compare_and_swap: vec![],
            };
            self.writer
                .command(
                    &spec,
                    || Ok(()),
                    |tx| {
                        tx.execute(
                            "UPDATE lif_operations SET flush_complete=1 WHERE operation_id=?1",
                            [command.operation_id.to_string()],
                        )?;
                        Ok(json!(true))
                    },
                )
                .map_err(fail)?;
        }
        for owner in &current.pending_modules {
            if !flushed {
                break;
            }
            let Some(port) = self.cleanup_port(owner, &command.artifacts) else {
                continue;
            };
            let Ok(receipt) = port.apply(command) else {
                continue;
            };
            if !Self::valid_receipt(&receipt, command, owner) {
                continue;
            }
            let body = serde_json::to_string(&receipt).map_err(fail)?;
            let spec = CommandSpec {
                idempotency_key: format!(
                    "lif:step:{}:{owner}:{}",
                    command.operation_id,
                    format_args!("{:x}", Sha256::digest(body.as_bytes()))
                ),
                input_hash: format!("{:x}", Sha256::digest(body.as_bytes())),
                epochs: command.scope.epochs.clone(),
                compare_and_swap: vec![],
            };
            self.writer.command(&spec,||Ok(()),|tx|{tx.execute("INSERT INTO lif_participant_steps VALUES(?1,?2,?3) ON CONFLICT(operation_id,module_id) DO UPDATE SET receipt_json=excluded.receipt_json",[command.operation_id.to_string(),owner.to_string(),body])?;Ok(json!(true))}).map_err(fail)?;
        }
        self.receipt_progress(command, preview, flushed)
    }
}
