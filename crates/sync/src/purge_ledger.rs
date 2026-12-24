//! Acknowledged exact-device cleanup, scoped to the trusted key generation.
use crate::{ControlVersion, DevicePurge, PurgeScope, transfers::TransferError};
use memoweave_domain::{DeviceId, MAX_WIRE_INTEGER, RunId, SourceRef};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use rusqlite::params;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};
use uuid::Uuid;

// The version-one shard size is part of the durable purge ID derivation.
const TARGETS_PER_SHARD: usize = 1024;
const OPERATIONS_PER_SNAPSHOT: usize = 32;

pub fn migration() -> Migration {
    Migration {
        owner: "SYN",
        version: 5,
        tables: &["syn_device_purge_receipts"],
        sql: "CREATE TABLE syn_device_purge_receipts(device_id TEXT NOT NULL,trust_generation INTEGER NOT NULL,purge_id TEXT NOT NULL,control_version INTEGER NOT NULL,PRIMARY KEY(device_id,trust_generation,purge_id));",
    }
}

type ReceiptIndex = BTreeMap<(DeviceId, u64), BTreeSet<RunId>>;

pub struct PurgeLedger {
    writer: ModuleWriter,
    receipts: Mutex<ReceiptIndex>,
}

impl PurgeLedger {
    pub fn open(writer: ModuleWriter, reader: &ReadView) -> Result<Self, TransferError> {
        let rows = reader
            .query(|connection| {
                connection.query_map(
                    "SELECT device_id,trust_generation,purge_id FROM syn_device_purge_receipts",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
            })
            .map_err(|_| TransferError::Storage)?;
        let mut receipts = ReceiptIndex::new();
        for (device, generation, purge) in rows {
            let device =
                DeviceId::try_from(Uuid::parse_str(&device).map_err(|_| TransferError::Storage)?)
                    .map_err(|_| TransferError::Storage)?;
            let purge =
                RunId::try_from(Uuid::parse_str(&purge).map_err(|_| TransferError::Storage)?)
                    .map_err(|_| TransferError::Storage)?;
            let generation = u64::try_from(generation)
                .ok()
                .filter(|number| (1..=MAX_WIRE_INTEGER).contains(number))
                .ok_or(TransferError::Storage)?;
            receipts
                .entry((device, generation))
                .or_default()
                .insert(purge);
        }
        Ok(Self {
            writer,
            receipts: Mutex::new(receipts),
        })
    }

    /// Only one bounded set enters a control snapshot. The next connection
    /// asks for remaining work after the current application receipt commits.
    pub fn pending<'a>(
        &self,
        device: DeviceId,
        generation: u64,
        deletions: impl Iterator<Item = (RunId, PurgeScope, &'a [SourceRef])>,
    ) -> Result<Vec<DevicePurge>, TransferError> {
        let receipts = self.receipts.lock().map_err(|_| TransferError::Storage)?;
        let confirmed = receipts.get(&(device, generation));
        let mut pending = Vec::new();
        let mut targets = 0;
        for (operation, scope, sources) in deletions {
            for (shard, sources) in sources.chunks(TARGETS_PER_SHARD).enumerate() {
                let operation_id = shard_id(operation, shard);
                if confirmed.is_some_and(|ids| ids.contains(&operation_id)) {
                    continue;
                }
                targets += sources.len();
                if targets > TARGETS_PER_SHARD || pending.len() == OPERATIONS_PER_SNAPSHOT {
                    return Ok(pending);
                }
                if sources.iter().any(|source| source.device_id != device) {
                    return Err(TransferError::Invalid);
                }
                pending.push(DevicePurge {
                    operation_id,
                    scope: scope.clone(),
                    sources: sources.to_vec(),
                });
            }
        }
        Ok(pending)
    }

    /// Call with the authenticated session's validated receipt set.
    pub fn confirm(
        &self,
        device: DeviceId,
        generation: u64,
        control: &ControlVersion,
        purge_receipts: &[RunId],
        live: impl Fn() -> bool,
    ) -> Result<(), TransferError> {
        control.validate().map_err(|_| TransferError::Invalid)?;
        if !(1..=MAX_WIRE_INTEGER).contains(&generation) {
            return Err(TransferError::Invalid);
        }
        let mut receipts = self.receipts.lock().map_err(|_| TransferError::Storage)?;
        if !live() {
            return Err(TransferError::Denied);
        }
        let scope = (device, generation);
        let known = receipts.get(&scope);
        let new = purge_receipts
            .iter()
            .copied()
            .filter(|id| known.is_none_or(|confirmed| !confirmed.contains(id)))
            .collect::<BTreeSet<_>>();
        if new.is_empty() {
            return Ok(());
        }
        let input =
            serde_json::to_vec(&(scope, control, &new)).map_err(|_| TransferError::Invalid)?;
        let spec = CommandSpec {
            idempotency_key: format!(
                "syn:device-purges:{device}:{generation}:{}",
                control.version
            ),
            input_hash: format!("{:x}", Sha256::digest(input)),
            epochs: control.epochs.clone(),
            compare_and_swap: vec![],
        };
        let device_key = device.to_string();
        self.writer.command(&spec, || {
            if live() { Ok(()) } else { Err(StorageError::Rejected("device_purge_control_stale".into())) }
        }, |tx| {
            for id in &new {
                tx.execute(
                    "INSERT INTO syn_device_purge_receipts VALUES(?1,?2,?3,?4) ON CONFLICT(device_id,trust_generation,purge_id) DO NOTHING",
                    params![device_key, generation as i64, id.to_string(), control.version as i64],
                )?;
            }
            Ok(json!(true))
        }).map_err(|_| TransferError::Storage)?;
        receipts.entry(scope).or_default().extend(new);
        Ok(())
    }

    pub fn confirmed_count(&self, device: DeviceId, generation: u64) -> Result<u64, TransferError> {
        let receipts = self.receipts.lock().map_err(|_| TransferError::Storage)?;
        Ok(receipts
            .get(&(device, generation))
            .map_or(0, |ids| ids.len() as u64))
    }

    /// Count only targets in this committed operation's acknowledged shards.
    /// The caller supplies the same ordered origin targets used by `pending`.
    pub fn confirmed_targets(
        &self,
        device: DeviceId,
        generation: u64,
        operation: RunId,
        targets: &[SourceRef],
    ) -> Result<usize, TransferError> {
        if !(1..=MAX_WIRE_INTEGER).contains(&generation)
            || targets.is_empty()
            || targets.len() > 10_000
            || targets.iter().any(|source| source.device_id != device)
        {
            return Err(TransferError::Invalid);
        }
        let receipts = self.receipts.lock().map_err(|_| TransferError::Storage)?;
        let Some(confirmed) = receipts.get(&(device, generation)) else {
            return Ok(0);
        };
        Ok(targets
            .chunks(TARGETS_PER_SHARD)
            .enumerate()
            .filter(|(shard, _)| confirmed.contains(&shard_id(operation, *shard)))
            .map(|(_, sources)| sources.len())
            .sum())
    }
}

fn shard_id(operation: RunId, shard: usize) -> RunId {
    if shard == 0 {
        return operation;
    }
    let digest = Sha256::new()
        .chain_update(b"MemoWeave device purge shard v1")
        .chain_update(operation.as_uuid().as_bytes())
        .chain_update((shard as u64).to_be_bytes())
        .finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    RunId::try_from(Uuid::from_bytes(bytes)).expect("version-eight UUID is non-nil")
}
