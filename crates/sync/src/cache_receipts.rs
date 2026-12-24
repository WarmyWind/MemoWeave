//! Durable proofs of the two managed desktop views clearing obsolete phone caches.
use crate::{ControlVersion, transfers::TransferError};
use memoweave_domain::{DeviceId, MAX_WIRE_INTEGER};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use rusqlite::params;
use sha2::{Digest, Sha256};

pub const TASK_CACHE_RECEIPT: &str = "task-cache-receipt-v1";
pub const TIMELINE_CACHE_RECEIPT: &str = "timeline-cache-receipt-v1";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheReceipts {
    pub tasks: bool,
    pub timeline: bool,
}

impl CacheReceipts {
    pub(crate) fn any(self) -> bool {
        self.tasks || self.timeline
    }
}

pub fn migration() -> Migration {
    Migration {
        owner: "SYN",
        version: 7,
        tables: &["syn_phone_cache_receipts"],
        sql: "CREATE TABLE syn_phone_cache_receipts(
                device_id TEXT NOT NULL, trust_generation INTEGER NOT NULL,
                kind INTEGER NOT NULL CHECK(kind IN(0,1)),
                retention_revision INTEGER NOT NULL, control_version INTEGER NOT NULL,
                PRIMARY KEY(device_id, trust_generation, kind)
              );",
    }
}

pub struct CacheReceiptLedger {
    writer: ModuleWriter,
    reader: ReadView,
}

impl CacheReceiptLedger {
    pub fn new(writer: ModuleWriter, reader: ReadView) -> Self {
        Self { writer, reader }
    }

    pub fn confirmed(
        &self,
        device: DeviceId,
        generation: u64,
        revision: u64,
    ) -> Result<CacheReceipts, TransferError> {
        if !(1..=MAX_WIRE_INTEGER).contains(&generation)
            || !(1..=MAX_WIRE_INTEGER).contains(&revision)
        {
            return Err(TransferError::Invalid);
        }
        let rows = self.reader.query(|db| {
            db.query_map(
                "SELECT kind FROM syn_phone_cache_receipts
                 WHERE device_id=?1 AND trust_generation=?2 AND retention_revision>=?3",
                params![device.to_string(), generation as i64, revision as i64],
                |row| row.get::<_, u8>(0),
            )
        }).map_err(|_| TransferError::Storage)?;
        Ok(CacheReceipts {
            tasks: rows.contains(&0),
            timeline: rows.contains(&1),
        })
    }

    /// The caller has matched this exact control and trust generation on an
    /// authenticated channel. Any later revision also settles earlier revisions
    /// for the same device generation.
    pub fn confirm(
        &self,
        device: DeviceId,
        generation: u64,
        revision: u64,
        control: &ControlVersion,
        receipt: CacheReceipts,
        live: impl Fn() -> bool,
    ) -> Result<(), TransferError> {
        if !(1..=MAX_WIRE_INTEGER).contains(&generation)
            || !(1..=MAX_WIRE_INTEGER).contains(&revision)
            || control.validate().is_err()
        {
            return Err(TransferError::Invalid);
        }
        if !live() {
            return Err(TransferError::Denied);
        }
        if revision == 1 || !receipt.any() {
            return Ok(());
        }
        let prior = self.confirmed(device, generation, revision)?;
        let settled = [receipt.tasks && !prior.tasks, receipt.timeline && !prior.timeline];
        if !settled.contains(&true) {
            return Ok(());
        }
        let input = serde_json::to_vec(&(device, generation, revision, control, settled))
            .map_err(|_| TransferError::Invalid)?;
        let spec = CommandSpec {
            idempotency_key: format!(
                "syn:phone-cache:{device}:{generation}:{}:{}:{}",
                control.version, settled[0], settled[1]
            ),
            input_hash: format!("{:x}", Sha256::digest(input)),
            epochs: control.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec, || {
            if live() {
                Ok(())
            } else {
                Err(StorageError::Rejected("phone_cache_receipt_stale".into()))
            }
        }, |tx| {
            for (kind, _) in settled.into_iter().enumerate().filter(|(_, value)| *value) {
                tx.execute(
                    "INSERT INTO syn_phone_cache_receipts VALUES(?1,?2,?3,?4,?5)
                     ON CONFLICT(device_id,trust_generation,kind) DO UPDATE SET
                         retention_revision=excluded.retention_revision,control_version=excluded.control_version
                     WHERE syn_phone_cache_receipts.retention_revision<excluded.retention_revision
                       AND syn_phone_cache_receipts.control_version<excluded.control_version",
                    params![device.to_string(), generation as i64, kind as u8,
                        revision as i64, control.version as i64],
                )?;
            }
            Ok(serde_json::json!(true))
        }).map_err(|_| TransferError::Storage)?;
        Ok(())
    }
}
