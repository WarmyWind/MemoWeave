//! Persist a device's control version before sending it on any connection.
use crate::{
    ControlVersion, DevicePurge, SourceControl, SyncMessage, primary_session::PrimaryControls,
    transfers::TransferError, transport::FRAME_LIMIT,
};
use memoweave_domain::{DeviceId, Epochs, MAX_WIRE_INTEGER, RunId};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView};
use rusqlite::params;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Mutex, RwLock},
};

pub fn migration() -> Migration {
    Migration {
        owner: "SYN",
        version: 3,
        tables: &["syn_control_versions"],
        sql: "CREATE TABLE syn_control_versions(device_id TEXT PRIMARY KEY, version INTEGER NOT NULL, policy_epoch INTEGER NOT NULL, deletion_epoch INTEGER NOT NULL, content_sha256 TEXT NOT NULL);",
    }
}

pub fn capture_authority_migration() -> Migration {
    Migration {
        owner: "SYN",
        version: 4,
        tables: &["syn_capture_controls"],
        sql: "CREATE TABLE syn_capture_controls(device_id TEXT NOT NULL, version INTEGER NOT NULL, trust_generation INTEGER NOT NULL, policy_epoch INTEGER NOT NULL, deletion_epoch INTEGER NOT NULL, applied INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(device_id,version)); CREATE INDEX syn_unprocessed_sources ON syn_transfers(source_key) WHERE stored=1 AND processed_seq IS NULL;",
    }
}

#[derive(Clone)]
struct RecordedControl {
    control: ControlVersion,
    content_sha256: String,
}

struct IssuedCapture {
    generation: u64,
    epochs: Epochs,
    applied: bool,
}

struct LedgerEntries {
    latest: BTreeMap<String, RecordedControl>,
    captures: BTreeMap<(String, u64), IssuedCapture>,
}

pub struct ControlLedger {
    writer: ModuleWriter,
    serial: Mutex<()>,
    entries: RwLock<LedgerEntries>,
}

pub struct ControlAuthority {
    pub epochs: Epochs,
    pub stop_operation: Option<RunId>,
    pub retention_revision: u64,
}

impl ControlLedger {
    pub fn open(writer: ModuleWriter, reader: &ReadView) -> Result<Self, TransferError> {
        let rows = reader
            .query(|connection| {
                connection.query_map(
                    "SELECT device_id,version,policy_epoch,deletion_epoch,content_sha256 FROM syn_control_versions",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?)),
                )
            })
            .map_err(|_| TransferError::Storage)?;
        let mut recorded = BTreeMap::new();
        for (device, version, policy, deletion, content_sha256) in rows {
            let control = ControlVersion {
                version: u64::try_from(version).map_err(|_| TransferError::Storage)?,
                epochs: Epochs {
                    policy: u64::try_from(policy).map_err(|_| TransferError::Storage)?,
                    deletion: u64::try_from(deletion).map_err(|_| TransferError::Storage)?,
                },
            };
            control.validate().map_err(|_| TransferError::Storage)?;
            recorded.insert(
                device,
                RecordedControl {
                    control,
                    content_sha256,
                },
            );
        }
        let issued = reader.query(|connection| connection.query_map(
            "SELECT device_id,version,trust_generation,policy_epoch,deletion_epoch,applied FROM syn_capture_controls",
            [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,bool>(5)?)),
        )).map_err(|_| TransferError::Storage)?;
        let mut captures = BTreeMap::new();
        for (device, version, generation, policy, deletion, applied) in issued {
            let control = ControlVersion {
                version: wire_number(version)?,
                epochs: Epochs {
                    policy: wire_number(policy)?,
                    deletion: wire_number(deletion)?,
                },
            };
            let generation = wire_number(generation)?;
            if recorded
                .get(&device)
                .is_none_or(|state| state.control.version < control.version)
            {
                return Err(TransferError::Storage);
            }
            captures.insert(
                (device, control.version),
                IssuedCapture {
                    generation,
                    epochs: control.epochs,
                    applied,
                },
            );
        }
        Ok(Self {
            writer,
            serial: Mutex::new(()),
            entries: RwLock::new(LedgerEntries {
                latest: recorded,
                captures,
            }),
        })
    }

    /// Match the exact capture authority as issued, under the current device key generation.
    /// Only in-memory committed metadata is read here, including within storage guards.
    pub fn authorizes_capture(
        &self,
        device: DeviceId,
        generation: u64,
        control: &ControlVersion,
    ) -> bool {
        self.entries.read().is_ok_and(|entries| {
            entries
                .captures
                .get(&(device.to_string(), control.version))
                .is_some_and(|capture| {
                    capture.applied
                        && capture.generation == generation
                        && capture.epochs == control.epochs
                })
        })
    }

    /// True when `control` was previously issued & confirmed for the SAME trusted `device`
    /// under an earlier trust generation (`capture.generation < current_generation`),
    /// e.g. after cleanly re-pairing the same phone to the same PC.
    pub fn authorizes_prior_generation_capture(
        &self,
        device: DeviceId,
        current_generation: u64,
        control: &ControlVersion,
    ) -> bool {
        self.entries.read().is_ok_and(|entries| {
            entries
                .captures
                .get(&(device.to_string(), control.version))
                .is_some_and(|capture| {
                    capture.applied
                        && capture.generation < current_generation
                        && capture.epochs == control.epochs
                })
        })
    }

    /// True if this paired device generation has any confirmed capture grant on record.
    pub fn has_confirmed_capture(&self, device: DeviceId, generation: u64) -> bool {
        let prefix = device.to_string();
        self.entries.read().is_ok_and(|entries| {
            entries.captures.iter().any(|((dev, _), capture)| {
                *dev == prefix && capture.applied && capture.generation == generation
            })
        })
    }

    /// The authenticated session has applied exactly this capture snapshot.
    pub fn confirm_capture(
        &self,
        device: DeviceId,
        generation: u64,
        control: &ControlVersion,
        live: impl Fn() -> bool,
    ) -> Result<(), TransferError> {
        let _edit = self.serial.lock().map_err(|_| TransferError::Storage)?;
        let device = device.to_string();
        let key = (device.clone(), control.version);
        if !live() {
            return Err(TransferError::Denied);
        }
        {
            let entries = self.entries.read().map_err(|_| TransferError::Storage)?;
            let issued = entries
                .captures
                .get(&key)
                .filter(|r| r.generation == generation && r.epochs == control.epochs)
                .ok_or(TransferError::Denied)?;
            if issued.applied {
                return Ok(());
            }
        }
        let spec = CommandSpec {
            idempotency_key: format!(
                "syn:control-applied:{device}:{}:{generation}",
                control.version
            ),
            input_hash: format!(
                "{:x}",
                Sha256::digest(
                    serde_json::to_vec(&(key.clone(), generation, control))
                        .map_err(|_| TransferError::Invalid)?
                )
            ),
            epochs: control.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec, || if live() { Ok(()) } else { Err(memoweave_storage::StorageError::Rejected("capture_control_stale".into())) }, |tx| {
            tx.execute("UPDATE syn_capture_controls SET applied=1 WHERE device_id=?1 AND version=?2 AND trust_generation=?3",
                params![device,control.version as i64,generation as i64])?;
            Ok(json!(true))
        }).map_err(|_| TransferError::Storage)?;
        self.entries
            .write()
            .map_err(|_| TransferError::Storage)?
            .captures
            .get_mut(&key)
            .ok_or(TransferError::Storage)?
            .applied = true;
        Ok(())
    }

    pub fn resolve(
        &self,
        device: DeviceId,
        authority: ControlAuthority,
        sources: Vec<SourceControl>,
        purges: Vec<DevicePurge>,
        capture_generation: Option<u64>,
        retention_current: impl Fn() -> bool,
    ) -> Result<PrimaryControls, TransferError> {
        let ControlAuthority { epochs, stop_operation, retention_revision } = authority;
        let active = sources
            .iter()
            .filter(|s| s.desired == memoweave_policy::DesiredState::Active)
            .count();
        if !(1..=MAX_WIRE_INTEGER).contains(&retention_revision)
            || capture_generation.is_some_and(|generation| {
            !(1..=MAX_WIRE_INTEGER).contains(&generation) || stop_operation.is_some() || active != 1
        }) || capture_generation.is_none() && active > 0
        {
            return Err(TransferError::Invalid);
        }
        let device = device.to_string();
        let bytes = match capture_generation {
            Some(generation) => {
                serde_json::to_vec(&(&epochs, stop_operation, &sources, &purges, generation))
            }
            None => serde_json::to_vec(&(&epochs, stop_operation, &sources, &purges)),
        }
        .map_err(|_| TransferError::Invalid)?;
        if bytes.len() > FRAME_LIMIT {
            return Err(TransferError::Capacity);
        }
        let mut content = Sha256::new();
        // Keep the hash for existing profiles on the initial policy. Later
        // revisions invalidate phone caches with the existing wire version.
        if retention_revision > 1 {
            content.update(b"memoweave/phone-retention/v1\0");
            content.update(retention_revision.to_be_bytes());
        }
        content.update(bytes);
        let content_sha256 = format!("{:x}", content.finalize());
        let _edit = self.serial.lock().map_err(|_| TransferError::Storage)?;
        if !retention_current() {
            return Err(TransferError::Denied);
        }
        let previous = self
            .entries
            .read()
            .map_err(|_| TransferError::Storage)?
            .latest
            .get(&device)
            .cloned();
        if let Some(old) = &previous {
            if epochs.policy < old.control.epochs.policy
                || epochs.deletion < old.control.epochs.deletion
            {
                return Err(TransferError::Denied);
            }
            if old.content_sha256 == content_sha256 {
                return Ok(PrimaryControls {
                    control: old.control.clone(),
                    retention_revision,
                    sources,
                    purges,
                });
            }
        }
        let version = previous.map_or(1, |old| old.control.version + 1);
        if version > MAX_WIRE_INTEGER {
            return Err(TransferError::Capacity);
        }
        let control = ControlVersion {
            version,
            epochs: epochs.clone(),
        };
        let proposed = PrimaryControls {
            control: control.clone(),
            retention_revision,
            sources,
            purges,
        };
        let sample = SyncMessage {
            schema_version: 1,
            message_id: RunId::new(),
            session_id: RunId::new(),
            device_id: DeviceId::new(),
            required_features: crate::FEATURES.iter().map(|f| (*f).to_owned()).collect(),
            body: proposed.body(),
        };
        if sample.encode().map_err(|_| TransferError::Invalid)?.len() > FRAME_LIMIT {
            return Err(TransferError::Capacity);
        }
        let spec = CommandSpec {
            idempotency_key: format!("syn:control:{device}:{version}"),
            input_hash: content_sha256.clone(),
            epochs,
            compare_and_swap: vec![],
        };
        self.writer.command(&spec, || {
            if retention_current() {
                Ok(())
            } else {
                Err(memoweave_storage::StorageError::Rejected("retention_revision_changed".into()))
            }
        }, |tx| {
            tx.execute(
                "INSERT INTO syn_control_versions VALUES(?1,?2,?3,?4,?5) ON CONFLICT(device_id) DO UPDATE SET version=excluded.version,policy_epoch=excluded.policy_epoch,deletion_epoch=excluded.deletion_epoch,content_sha256=excluded.content_sha256",
                params![device, version as i64, control.epochs.policy as i64, control.epochs.deletion as i64, content_sha256],
            )?;
            if let Some(generation) = capture_generation {
                tx.execute("INSERT INTO syn_capture_controls(device_id,version,trust_generation,policy_epoch,deletion_epoch) VALUES(?1,?2,?3,?4,?5)", params![device, version as i64, generation as i64, control.epochs.policy as i64, control.epochs.deletion as i64])?;
            }
            Ok(json!({"control_version":version}))
        }).map_err(|_| TransferError::Storage)?;
        let mut entries = self.entries.write().map_err(|_| TransferError::Storage)?;
        if let Some(generation) = capture_generation {
            entries.captures.insert(
                (device.clone(), version),
                IssuedCapture {
                    generation,
                    epochs: control.epochs.clone(),
                    applied: false,
                },
            );
        }
        entries.latest.insert(
            device,
            RecordedControl {
                control,
                content_sha256,
            },
        );
        Ok(proposed)
    }
}

fn wire_number(number: i64) -> Result<u64, TransferError> {
    u64::try_from(number)
        .ok()
        .filter(|number| (1..=MAX_WIRE_INTEGER).contains(number))
        .ok_or(TransferError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_domain::TimeMark;
    use memoweave_policy::DesiredState;
    use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};

    #[test]
    fn p0_06_prior_generation_capture_recognized_without_relaxing_exact_generation_check() {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = MigrationRegistry::default();
        for m in [
            crate::device_trust::migration(),
            crate::transfers::migration(),
            migration(),
            capture_authority_migration(),
        ] {
            reg.register(m).unwrap();
        }
        let db = Storage::open(
            dir.path().join("ledger.db"),
            DatabaseKey::from_bytes([61; 32]),
            &reg,
        )
        .unwrap();
        let ledger = ControlLedger::open(db.module_writer("SYN").unwrap(), &db.read_view()).unwrap();
        let device = DeviceId::new();
        let epochs = Epochs {
            policy: 2,
            deletion: 1,
        };
        let active = SourceControl {
            source_id: format!("phone-microphone:{device}"),
            desired: DesiredState::Active,
            active_until: Some(TimeMark {
                utc: chrono::Utc::now() + chrono::Duration::minutes(30),
                original_timezone: "UTC".into(),
                uncertainty_ms: 0,
            }),
        };
        let gen1_ctrl = ledger
            .resolve(
                device,
                ControlAuthority {
                    epochs: epochs.clone(),
                    stop_operation: None,
                    retention_revision: 1,
                },
                vec![active],
                vec![],
                Some(1),
                || true,
            )
            .unwrap()
            .control;
        ledger
            .confirm_capture(device, 1, &gen1_ctrl, || true)
            .unwrap();

        // Exact generation check stays strict (gen 2 rejects gen 1 control).
        assert!(ledger.authorizes_capture(device, 1, &gen1_ctrl));
        assert!(!ledger.authorizes_capture(device, 2, &gen1_ctrl));

        // Prior-generation helper cleanly identifies gen 1 capture for the SAME device at gen 2.
        assert!(ledger.authorizes_prior_generation_capture(device, 2, &gen1_ctrl));
        assert!(!ledger.authorizes_prior_generation_capture(device, 1, &gen1_ctrl));
        assert!(!ledger.authorizes_prior_generation_capture(DeviceId::new(), 2, &gen1_ctrl));
    }
}
