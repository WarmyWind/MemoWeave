//! SYN-owned trust metadata. Revocation denies existing sessions before disk I/O.
use memoweave_domain::{DeviceId, Epochs};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, RwLock},
};

#[derive(Debug, thiserror::Error)]
pub enum TrustError {
    #[error("sync authentication rejected")]
    Rejected,
    #[error("sync transport unavailable")]
    Transport,
    #[error("sync trust storage unavailable")]
    Storage,
}
pub type Result<T> = std::result::Result<T, TrustError>;
pub type EnableGate = Arc<dyn Fn() -> bool + Send + Sync>;

pub fn migration() -> Migration {
    Migration {
        owner: "SYN",
        version: 1,
        tables: &["syn_identity", "syn_trust"],
        sql: "CREATE TABLE syn_identity(singleton INTEGER PRIMARY KEY CHECK(singleton=1),certificate BLOB NOT NULL,private_key BLOB NOT NULL); CREATE TABLE syn_trust(device_id TEXT PRIMARY KEY,public_key BLOB NOT NULL,generation INTEGER NOT NULL,revoked INTEGER NOT NULL);",
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TrustedDevice {
    pub device_id: DeviceId,
    pub public_key: [u8; 32],
    pub generation: u64,
    pub revoked: bool,
}
pub struct DeviceSummary {
    pub device_id: DeviceId,
    pub generation: u64,
    pub public_key_sha256: String,
}
pub struct DeviceBinding {
    pub device_id: DeviceId,
    pub generation: u64,
    pub revoked: bool,
}
pub struct DeviceTrust {
    writer: ModuleWriter,
    records: RwLock<BTreeMap<String, TrustedDevice>>,
    serial: Mutex<()>,
}
impl DeviceTrust {
    pub fn open(writer: ModuleWriter, reader: ReadView) -> Result<Self> {
        let records = reader
            .query(|c| {
                c.query_map(
                    "SELECT device_id,public_key,generation,revoked FROM syn_trust",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Vec<u8>>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, bool>(3)?,
                        ))
                    },
                )
            })
            .map_err(|_| TrustError::Storage)?;
        let mut map = BTreeMap::new();
        for (id, key, generation, revoked) in records {
            let device_id =
                serde_json::from_value(serde_json::json!(id)).map_err(|_| TrustError::Storage)?;
            let generation = u64::try_from(generation)
                .ok()
                .filter(|g| *g > 0)
                .ok_or(TrustError::Storage)?;
            map.insert(
                id,
                TrustedDevice {
                    device_id,
                    public_key: key.try_into().map_err(|_| TrustError::Storage)?,
                    generation,
                    revoked,
                },
            );
        }
        Ok(Self {
            writer,
            records: RwLock::new(map),
            serial: Mutex::new(()),
        })
    }
    pub fn current(&self, id: DeviceId) -> Result<TrustedDevice> {
        self.records
            .read()
            .map_err(|_| TrustError::Storage)?
            .get(&id.to_string())
            .filter(|r| !r.revoked)
            .cloned()
            .ok_or(TrustError::Rejected)
    }
    pub fn check(&self, id: DeviceId, generation: u64) -> Result<()> {
        if self.current(id)?.generation == generation {
            Ok(())
        } else {
            Err(TrustError::Rejected)
        }
    }
    pub fn paired_devices(&self) -> Result<Vec<DeviceSummary>> {
        Ok(self
            .records
            .read()
            .map_err(|_| TrustError::Storage)?
            .values()
            .filter(|r| !r.revoked)
            .map(|r| DeviceSummary {
                device_id: r.device_id,
                generation: r.generation,
                public_key_sha256: format!("{:x}", Sha256::digest(r.public_key)),
            })
            .collect())
    }
    /// Preserve the identity of an unpaired device for copy accounting.
    pub fn known_devices(&self) -> Result<Vec<DeviceBinding>> {
        Ok(self
            .records
            .read()
            .map_err(|_| TrustError::Storage)?
            .values()
            .map(|record| DeviceBinding {
                device_id: record.device_id,
                generation: record.generation,
                revoked: record.revoked,
            })
            .collect())
    }
    /// Freeze the known pairing generations across a caller's durable confirmation.
    pub fn with_known_devices<T>(&self, confirm: impl FnOnce(Vec<DeviceBinding>) -> T) -> Result<T> {
        let _edit = self.serial.lock().map_err(|_| TrustError::Storage)?;
        Ok(confirm(self.known_devices()?))
    }
    /// Called only after a fresh, single-use pairing grant and key proof.
    pub(crate) fn pair(&self, id: DeviceId, key: [u8; 32]) -> Result<TrustedDevice> {
        let _lock = self.serial.lock().map_err(|_| TrustError::Storage)?;
        let generation = self
            .records
            .read()
            .map_err(|_| TrustError::Storage)?
            .get(&id.to_string())
            .map_or(Some(1), |r| r.generation.checked_add(1))
            .filter(|g| *g <= memoweave_domain::MAX_WIRE_INTEGER)
            .ok_or(TrustError::Rejected)?;
        let record = TrustedDevice {
            device_id: id,
            public_key: key,
            generation,
            revoked: false,
        };
        self.persist(&record)?;
        self.records
            .write()
            .map_err(|_| TrustError::Storage)?
            .insert(id.to_string(), record.clone());
        Ok(record)
    }
    pub fn revoke(&self, id: DeviceId) -> Result<()> {
        self.revoke_current(id, None)
    }
    pub fn revoke_at(&self, id: DeviceId, generation: u64) -> Result<()> {
        self.revoke_current(id, Some(generation))
    }
    fn revoke_current(&self, id: DeviceId, expected_generation: Option<u64>) -> Result<()> {
        let _lock = self.serial.lock().map_err(|_| TrustError::Storage)?;
        let record = {
            let mut state = self.records.write().map_err(|_| TrustError::Storage)?;
            let record = state.get_mut(&id.to_string()).ok_or(TrustError::Rejected)?;
            if expected_generation.is_some_and(|generation| record.generation != generation) {
                return Err(TrustError::Rejected);
            }
            record.revoked = true;
            record.clone()
        };
        // Failed persistence leaves this process restricted; callers must not acknowledge durable success.
        self.persist(&record)
    }
    fn persist(&self, record: &TrustedDevice) -> Result<()> {
        let bytes = serde_json::to_vec(record).map_err(|_| TrustError::Storage)?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let spec = CommandSpec {
            idempotency_key: format!(
                "syn:trust:{}:{}:{}",
                record.device_id, record.generation, record.revoked
            ),
            input_hash: hash,
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            compare_and_swap: vec![],
        };
        self.writer.command(&spec, || Ok(()), |tx| {
            tx.execute("INSERT INTO syn_trust VALUES(?1,?2,?3,?4) ON CONFLICT(device_id) DO UPDATE SET public_key=excluded.public_key,generation=excluded.generation,revoked=excluded.revoked",
                params![record.device_id.to_string(), record.public_key.as_slice(), record.generation as i64, record.revoked])?;
            // Receipts contain only necessary identifiers; never tokens/private keys.
            Ok(serde_json::json!({"device_id":record.device_id,"generation":record.generation,"revoked":record.revoked}))
        }).map_err(|_: StorageError| TrustError::Storage)?;
        Ok(())
    }
}
