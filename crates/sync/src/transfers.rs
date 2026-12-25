//! Durable receive journal. Final raw sources belong to ING, never to this module's SQL tables.
use crate::{clock_watermark::StreamWatermark, *};
use memoweave_domain::*;
use memoweave_ingestion::{
    Availability, ImportPurpose, ProcessingState, SourceAvailability, SourceLifecycle,
    SourceRecord, SourceStore, UnavailableReason,
};
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, StorageError};
use rusqlite::params;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("sync source is denied by current controls")]
    Denied,
    #[error("the same recording was removed by current controls")]
    RemovedRecording,
    #[error("temporary scope has no durable primary receipt")]
    TemporaryScope,
    #[error("invalid or conflicting sync content")]
    Invalid,
    #[error("sync staging capacity exceeded")]
    Capacity,
    #[error("source transfer is incomplete")]
    Incomplete,
    #[error("sync storage unavailable")]
    Storage,
    #[error("source is not processed at a committed memory position")]
    NotProcessed,
}
type Result<T> = std::result::Result<T, TransferError>;
pub type ReceiveGate = Arc<dyn Fn(&SourceManifest) -> bool + Send + Sync>;
pub type RecordingGate = Arc<dyn Fn(&SourceRef) -> bool + Send + Sync>;
pub type TransferPermit = Arc<dyn Fn() -> bool + Send + Sync>;
/// Wrap the durable ING write and readback in the application's native authority.
pub type VerifiedIngest = Arc<
    dyn Fn(
            &SourceManifest,
            &SourceRecord,
            TransferPermit,
            &mut dyn FnMut() -> Result<()>,
        ) -> Result<()>
        + Send
        + Sync,
>;

pub fn phone_microphone(device: DeviceId) -> Resource {
    Resource {
        channel: Channel::Microphone,
        id: format!("phone-microphone:{device}"),
    }
}
pub fn migration() -> Migration {
    Migration {
        owner: "SYN",
        version: 2,
        tables: &["syn_transfers", "syn_chunks", "syn_clock_samples"],
        sql: "CREATE TABLE syn_transfers(source_key TEXT PRIMARY KEY,device_id TEXT NOT NULL,stream_id TEXT NOT NULL,sequence INTEGER NOT NULL,manifest_hash TEXT NOT NULL,manifest_json TEXT NOT NULL,record_json TEXT NOT NULL,storage_receipt TEXT NOT NULL,stored INTEGER NOT NULL DEFAULT 0,processed_seq INTEGER,received_ms INTEGER NOT NULL); CREATE INDEX syn_transfer_stream ON syn_transfers(device_id,stream_id,sequence); CREATE TABLE syn_chunks(source_key TEXT NOT NULL REFERENCES syn_transfers(source_key) ON DELETE CASCADE,chunk_index INTEGER NOT NULL,sha256 TEXT NOT NULL,bytes BLOB NOT NULL,PRIMARY KEY(source_key,chunk_index)); CREATE TABLE syn_clock_samples(device_id TEXT NOT NULL,boot_id TEXT NOT NULL,estimate_json TEXT NOT NULL,PRIMARY KEY(device_id,boot_id));",
    }
}

pub fn recording_lookup_migration() -> Migration {
    Migration {
        owner: "SYN",
        version: 6,
        tables: &[],
        sql: "CREATE INDEX syn_stored_capture ON syn_transfers(
            device_id,
            json_extract(manifest_json, '$.content_sha256'),
            json_extract(manifest_json, '$.time.monotonic.boot_id'),
            json_extract(manifest_json, '$.time.monotonic.elapsed_ms')
        ) WHERE stored=1;",
    }
}

pub struct TransferStore {
    writer: ModuleWriter,
    reader: ReadView,
    sources: Arc<SourceStore>,
    gate: ReceiveGate,
    receipt_gate: ReceiveGate,
    recording_gate: Option<RecordingGate>,
    verified_ingest: Option<VerifiedIngest>,
    serial: Mutex<()>,
    max_staging_bytes: u64,
}
struct Pending {
    manifest: SourceManifest,
    hash: String,
    record: SourceRecord,
    receipt: RunId,
    stored: bool,
    processed: Option<u64>,
}
impl Pending {
    fn receipt(&self, kind: ReceiptKind) -> SourceReceipt {
        SourceReceipt {
            source: self.manifest.source.clone(),
            manifest_sha256: self.hash.clone(),
            receipt: kind,
        }
    }
}
#[derive(Debug)]
pub struct TransferPosition {
    pub missing: Vec<u32>,
    pub stored: Option<SourceReceipt>,
    pub processed: Option<SourceReceipt>,
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn decode<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T> {
    serde_json::from_str(raw).map_err(|_| TransferError::Storage)
}
fn sql_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let n = row.get::<_, i64>(index)?;
    u64::try_from(n).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, n))
}
fn sql_optional_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<u64>> {
    row.get::<_, Option<i64>>(index)?
        .map(|n| u64::try_from(n).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, n)))
        .transpose()
}
#[cfg(feature = "fault-injection")]
fn failpoint(point: &str) {
    if std::env::var("MEMOWEAVE_SYNC_FAILPOINT").as_deref() == Ok(point) {
        std::process::exit(73)
    }
}
#[cfg(not(feature = "fault-injection"))]
fn failpoint(_: &str) {}
impl TransferStore {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        sources: Arc<SourceStore>,
        gate: ReceiveGate,
    ) -> Self {
        Self {
            writer,
            reader,
            sources,
            receipt_gate: gate.clone(),
            recording_gate: None,
            gate,
            verified_ingest: None,
            serial: Mutex::new(()),
            max_staging_bytes: 512 * 1024 * 1024,
        }
    }
    pub fn with_verified_ingest(mut self, ingest: VerifiedIngest) -> Self {
        self.verified_ingest = Some(ingest);
        self
    }
    pub fn with_receipt_gate(mut self, gate: ReceiveGate) -> Self {
        self.receipt_gate = gate;
        self
    }
    pub fn with_recording_gate(mut self, gate: RecordingGate) -> Self {
        self.recording_gate = Some(gate);
        self
    }
    pub fn with_staging_limit(mut self, bytes: u64) -> Self {
        self.max_staging_bytes = bytes;
        self
    }
    fn allowed(&self, manifest: &SourceManifest) -> Result<()> {
        if manifest.use_scope != UseScope::LongTerm {
            return Err(TransferError::TemporaryScope);
        }
        if !(self.gate)(manifest) {
            return Err(TransferError::Denied);
        }
        Ok(())
    }
    fn pending(&self, source: &SourceRef) -> Result<Option<Pending>> {
        let row=self.reader.query(|c|c.query_row("SELECT manifest_json,manifest_hash,record_json,storage_receipt,stored,processed_seq FROM syn_transfers WHERE source_key=?1",[source.idempotency_key()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,bool>(4)?,sql_optional_u64(r,5)?))));
        match row {
            Ok((m, hash, r, receipt, stored, processed)) => Ok(Some(Pending {
                manifest: decode(&m)?,
                hash,
                record: decode(&r)?,
                receipt: decode(&format!("\"{receipt}\""))?,
                stored,
                processed,
            })),
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
            Err(_) => Err(TransferError::Storage),
        }
    }

    pub(crate) fn authorizes_prior_generation_capture(
        &self,
        device: DeviceId,
        current_generation: u64,
        control: &ControlVersion,
    ) -> bool {
        if current_generation <= 1 || control.validate().is_err() {
            return false;
        }
        let Ok(version) = i64::try_from(control.version) else {
            return false;
        };
        self.reader
            .query(|c| {
                c.query_row(
                    "SELECT trust_generation, policy_epoch, deletion_epoch, applied \
                     FROM syn_capture_controls \
                     WHERE device_id=?1 AND version=?2",
                    params![device.to_string(), version],
                    |r| {
                        Ok((
                            sql_u64(r, 0)?,
                            sql_u64(r, 1)?,
                            sql_u64(r, 2)?,
                            r.get::<_, bool>(3)?,
                        ))
                    },
                )
            })
            .is_ok_and(|(generation, policy, deletion, applied)| {
                applied
                    && generation < current_generation
                    && policy == control.epochs.policy
                    && deletion == control.epochs.deletion
            })
    }

    pub(crate) fn processed_for_work(
        &self,
        device: DeviceId,
        requested: &[SourceRef],
    ) -> Result<Vec<SourceRef>> {
        let mut available = Vec::new();
        for source in requested {
            if source.device_id != device {
                return Err(TransferError::Denied);
            }
            if self.pending(source)?.is_some_and(|row| {
                row.manifest.source == *source
                    && row.stored
                    && row.processed.is_some()
                    && (self.receipt_gate)(&row.manifest)
            }) {
                available.push(source.clone());
            }
        }
        Ok(available)
    }

    fn stored_copies_of(&self, manifest: &SourceManifest) -> Result<Vec<SourceRef>> {
        let (Some(_), Some(position), Some(range)) = (
            &self.recording_gate,
            &manifest.time.monotonic,
            &manifest.audio_layout,
        ) else {
            return Ok(vec![]);
        };
        if position.device_id != manifest.source.device_id {
            return Err(TransferError::Invalid);
        }
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT manifest_json FROM syn_transfers
                 WHERE stored=1 AND device_id=?1 AND source_key<>?2
                 AND json_extract(manifest_json, '$.content_sha256')=?3
                 AND json_extract(manifest_json, '$.time.monotonic.boot_id')=?4
                 AND json_extract(manifest_json, '$.time.monotonic.elapsed_ms')=?5",
                    params![
                        manifest.source.device_id.to_string(),
                        manifest.source.idempotency_key(),
                        manifest.content_sha256,
                        position.boot_id.to_string(),
                        position.elapsed_ms as i64
                    ],
                    |row| row.get::<_, String>(0),
                )
            })
            .map_err(|_| TransferError::Storage)?;
        let mut copies = vec![];
        for raw in rows {
            let old: SourceManifest = decode(&raw)?;
            if old.time.monotonic.as_ref() == Some(position)
                && old.audio_layout.as_ref().is_some_and(|old| {
                    (
                        old.sample_rate,
                        old.input_start,
                        old.input_end,
                        old.core_start,
                        old.core_end,
                    ) == (
                        range.sample_rate,
                        range.input_start,
                        range.input_end,
                        range.core_start,
                        range.core_end,
                    )
                })
            {
                copies.push(old.source);
            }
        }
        Ok(copies)
    }
    fn spec(&self, manifest: &SourceManifest, operation: &str, input_hash: String) -> CommandSpec {
        CommandSpec {
            idempotency_key: format!("syn:{operation}:{}", manifest.source.idempotency_key()),
            input_hash,
            epochs: manifest.control.epochs.clone(),
            compare_and_swap: vec![],
        }
    }
    fn live(&self, manifest: &SourceManifest) -> memoweave_storage::Result<()> {
        self.allowed(manifest)
            .map_err(|_| StorageError::Rejected("sync_source_denied".into()))
    }
    fn checked(&self, manifest: &SourceManifest, session_live: &dyn Fn() -> bool) -> Result<()> {
        if !session_live() {
            return Err(TransferError::Denied);
        }
        self.allowed(manifest)
    }
    fn checked_write(
        &self,
        manifest: &SourceManifest,
        session_live: &dyn Fn() -> bool,
    ) -> memoweave_storage::Result<()> {
        self.checked(manifest, session_live)
            .map_err(|_| StorageError::Rejected("sync_source_denied".into()))
    }
    fn verify_ingest(&self, record: &SourceRecord, raw: &[u8]) -> Result<()> {
        self.sources
            .accept(record.clone(), raw)
            .map_err(|_| TransferError::Storage)?;
        let readback = Zeroizing::new(
            self.sources
                .raw_bytes(&record.source, &record.use_scope)
                .map_err(|_| TransferError::Storage)?,
        );
        if readback.as_slice() != raw {
            return Err(TransferError::Storage);
        }
        Ok(())
    }
    /// Caller supplies the authenticated device and primary receipt time, never a trusted device ID from JSON.
    pub fn begin(
        &self,
        authenticated: DeviceId,
        manifest: &SourceManifest,
        received_at: TimeMark,
    ) -> Result<TransferPosition> {
        self.begin_checked(authenticated, manifest, received_at, &|| true)
    }
    pub(crate) fn begin_checked(
        &self,
        authenticated: DeviceId,
        manifest: &SourceManifest,
        received_at: TimeMark,
        session_live: &dyn Fn() -> bool,
    ) -> Result<TransferPosition> {
        manifest.validate().map_err(|_| TransferError::Invalid)?;
        received_at.validate().map_err(|_| TransferError::Invalid)?;
        if manifest.source.device_id != authenticated
            || manifest.mime_type != "audio/ogg"
            || manifest.audio_layout.is_none()
        {
            return Err(TransferError::Invalid);
        }
        self.checked(manifest, session_live)?;
        let hash = manifest
            .canonical_sha256()
            .map_err(|_| TransferError::Invalid)?;
        let _serial = self.serial.lock().map_err(|_| TransferError::Storage)?;
        let existing = self.pending(&manifest.source)?;
        if existing.as_ref().is_some_and(|old| old.hash != hash) {
            return Err(TransferError::Invalid);
        }
        if let Some(old) = existing.as_ref().filter(|old| old.stored) {
            return self.position_inner(old);
        }
        let copies = self.stored_copies_of(manifest)?;
        let recording_allowed = || {
            self.recording_gate
                .as_ref()
                .is_none_or(|gate| copies.iter().all(|reference| gate(reference)))
        };
        if !recording_allowed() {
            return Err(TransferError::RemovedRecording);
        }
        let live = || session_live() && recording_allowed();
        if let Some(old) = existing {
            self.checked(manifest, &live)?;
            return self.position_inner(&old);
        }
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let mut time = manifest.time.clone();
        time.received_at = received_at.clone();
        time.recorded_at = received_at.clone();
        if let Some(position) = &manifest.time.monotonic
            && let Some(estimate) = self.clock(authenticated, position.boot_id)?
            && let Some(corrected) = estimate.correct(&manifest.time.captured_at, position)
        {
            let offset = corrected.utc - manifest.time.captured_at.utc;
            let uncertainty = corrected.uncertainty_ms;
            let adjust = |at: &mut TimeMark| {
                at.utc = at
                    .utc
                    .checked_add_signed(offset)
                    .ok_or(TransferError::Invalid)?;
                at.uncertainty_ms = at.uncertainty_ms.max(uncertainty);
                Ok::<_, TransferError>(())
            };
            match &mut time.occurred {
                OccurrenceTime::Known { at } => adjust(at)?,
                OccurrenceTime::Interval { range } => {
                    adjust(&mut range.start)?;
                    adjust(&mut range.end)?
                }
                OccurrenceTime::Unknown { .. } => (),
            }
        }
        let record = SourceRecord {
            schema_version: 1,
            source: manifest.source.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: manifest.kind.clone(),
            resource: phone_microphone(authenticated),
            display_name: "手机语音片段".into(),
            mime_type: manifest.mime_type.clone(),
            content_sha256: manifest.content_sha256.clone(),
            content_bytes: manifest.total_bytes,
            time,
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: manifest.use_scope.clone(),
            availability: SourceAvailability {
                raw: pending.clone(),
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: manifest.control.epochs.clone(),
        };
        record.validate().map_err(|_| TransferError::Invalid)?;
        let receipt = RunId::new();
        let spec = self.spec(manifest, "begin", hash.clone());
        self.writer
            .command(
                &spec,
                || self.checked_write(manifest, &live),
                |tx| {
                    let count: u64 = tx.query_row(
                        "SELECT count(*) FROM syn_transfers WHERE stored=0",
                        [],
                        |r| sql_u64(r, 0),
                    )?;
                    if count >= 4096 {
                        return Err(StorageError::Rejected("sync_capacity".into()));
                    }
                    tx.execute(
                        "INSERT INTO syn_transfers VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,NULL,?9)",
                        params![
                            manifest.source.idempotency_key(),
                            authenticated.to_string(),
                            manifest.source.stream_id.to_string(),
                            manifest.source.sequence as i64,
                            hash,
                            serde_json::to_string(manifest).unwrap(),
                            serde_json::to_string(&record).unwrap(),
                            receipt.to_string(),
                            received_at.utc.timestamp_millis()
                        ],
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(|_| TransferError::Storage)?;
        self.position_inner(
            &self
                .pending(&manifest.source)?
                .ok_or(TransferError::Storage)?,
        )
    }
    pub fn position(
        &self,
        authenticated: DeviceId,
        source: &SourceRef,
        manifest_hash: &str,
    ) -> Result<TransferPosition> {
        if authenticated != source.device_id {
            return Err(TransferError::Denied);
        }
        let pending = self.pending(source)?.ok_or(TransferError::Invalid)?;
        if pending.hash != manifest_hash {
            return Err(TransferError::Invalid);
        }
        self.position_inner(&pending)
    }
    /// Receipt queries never stage a manifest, request chunks or read original audio.
    pub(crate) fn known_receipt_checked(
        &self,
        device: DeviceId,
        manifest: &SourceManifest,
        known: RunId,
        session_live: &dyn Fn() -> bool,
    ) -> Result<SourceReceipt> {
        manifest.validate().map_err(|_| TransferError::Invalid)?;
        let live = || {
            manifest.source.device_id == device
                && manifest.use_scope == UseScope::LongTerm
                && session_live()
                && (self.receipt_gate)(manifest)
        };
        if !live() {
            return Err(TransferError::Denied);
        }
        let hash = manifest
            .canonical_sha256()
            .map_err(|_| TransferError::Invalid)?;
        let accepted = self
            .pending(&manifest.source)?
            .filter(|stored| stored.stored && stored.receipt == known && stored.hash == hash)
            .ok_or(TransferError::Invalid)?;
        self.verify_current_source(&accepted)?;
        if !live() {
            return Err(TransferError::Denied);
        }
        let state = accepted.processed.map_or(
            ReceiptKind::StoredOnPrimary {
                storage_receipt: known,
            },
            |memory_seq| ReceiptKind::ProcessedAtMemorySeq {
                storage_receipt: known,
                memory_seq,
            },
        );
        Ok(accepted.receipt(state))
    }
    fn position_inner(&self, pending: &Pending) -> Result<TransferPosition> {
        self.allowed(&pending.manifest)?;
        let existing = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT chunk_index FROM syn_chunks WHERE source_key=?1 ORDER BY chunk_index",
                    [pending.manifest.source.idempotency_key()],
                    |r| r.get::<_, u32>(0),
                )
            })
            .map_err(|_| TransferError::Storage)?;
        let missing = if pending.stored {
            vec![]
        } else {
            pending
                .manifest
                .chunks
                .iter()
                .filter(|c| existing.binary_search(&c.index).is_err())
                .map(|c| c.index)
                .collect()
        };
        // Historical durability is distinct from current availability; lifecycle denial still wins.
        if pending.stored {
            self.verify_current_source(pending)?;
        }
        Ok(TransferPosition {
            missing,
            stored: pending.stored.then(|| {
                pending.receipt(ReceiptKind::StoredOnPrimary {
                    storage_receipt: pending.receipt,
                })
            }),
            processed: pending.processed.map(|memory_seq| {
                pending.receipt(ReceiptKind::ProcessedAtMemorySeq {
                    storage_receipt: pending.receipt,
                    memory_seq,
                })
            }),
        })
    }
    fn verify_current_source(&self, pending: &Pending) -> Result<()> {
        let current = self
            .sources
            .current(&pending.manifest.source, &pending.manifest.use_scope)
            .map_err(|_| TransferError::Denied)?;
        if current.content_sha256 != pending.manifest.content_sha256 {
            return Err(TransferError::Invalid);
        }
        Ok(())
    }
    pub fn put_chunk(
        &self,
        authenticated: DeviceId,
        source: &SourceRef,
        manifest_hash: &str,
        index: u32,
        bytes: &[u8],
    ) -> Result<()> {
        self.put_chunk_checked(authenticated, source, manifest_hash, index, bytes, &|| true)
    }
    pub(crate) fn put_chunk_checked(
        &self,
        authenticated: DeviceId,
        source: &SourceRef,
        manifest_hash: &str,
        index: u32,
        bytes: &[u8],
        session_live: &dyn Fn() -> bool,
    ) -> Result<()> {
        if authenticated != source.device_id {
            return Err(TransferError::Denied);
        }
        let _serial = self.serial.lock().map_err(|_| TransferError::Storage)?;
        let pending = self.pending(source)?.ok_or(TransferError::Invalid)?;
        self.checked(&pending.manifest, session_live)?;
        let expected = pending
            .manifest
            .chunks
            .get(index as usize)
            .ok_or(TransferError::Invalid)?;
        if pending.hash != manifest_hash
            || bytes.len() != expected.bytes as usize
            || digest(bytes) != expected.sha256
        {
            return Err(TransferError::Invalid);
        }
        if pending.stored {
            return Ok(());
        }
        let present = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT sha256 FROM syn_chunks WHERE source_key=?1 AND chunk_index=?2",
                    params![source.idempotency_key(), index],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| TransferError::Storage)?;
        if let Some(old) = present.first() {
            return if old == &expected.sha256 {
                Ok(())
            } else {
                Err(TransferError::Invalid)
            };
        }
        let used: u64 = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT coalesce(sum(length(bytes)),0) FROM syn_chunks",
                    [],
                    |r| sql_u64(r, 0),
                )
            })
            .map_err(|_| TransferError::Storage)?;
        if used.saturating_add(bytes.len() as u64) > self.max_staging_bytes {
            return Err(TransferError::Capacity);
        }
        let spec = self.spec(
            &pending.manifest,
            &format!("chunk:{index}"),
            expected.sha256.clone(),
        );
        self.writer
            .command(
                &spec,
                || self.checked_write(&pending.manifest, session_live),
                |tx| {
                    tx.execute(
                        "INSERT INTO syn_chunks VALUES(?1,?2,?3,?4)",
                        params![source.idempotency_key(), index, expected.sha256, bytes],
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(|_| TransferError::Storage)?;
        Ok(())
    }
    /// Returns a stable receipt only after ING has committed and independently authenticated the bytes.
    pub fn finalize(
        &self,
        authenticated: DeviceId,
        source: &SourceRef,
        manifest_hash: &str,
    ) -> Result<SourceReceipt> {
        self.finalize_checked(authenticated, source, manifest_hash, Arc::new(|| true))
    }
    pub(crate) fn finalize_checked(
        &self,
        authenticated: DeviceId,
        source: &SourceRef,
        manifest_hash: &str,
        session_live: TransferPermit,
    ) -> Result<SourceReceipt> {
        if authenticated != source.device_id {
            return Err(TransferError::Denied);
        }
        let _serial = self.serial.lock().map_err(|_| TransferError::Storage)?;
        let pending = self.pending(source)?.ok_or(TransferError::Invalid)?;
        self.checked(&pending.manifest, session_live.as_ref())?;
        if pending.hash != manifest_hash {
            return Err(TransferError::Invalid);
        }
        if pending.stored {
            return self
                .position_inner(&pending)?
                .stored
                .ok_or(TransferError::Storage);
        }
        let copies = self.stored_copies_of(&pending.manifest)?;
        let session_live = if let Some(gate) = self.recording_gate.clone() {
            if copies.iter().any(|reference| !gate(reference)) {
                return Err(TransferError::RemovedRecording);
            }
            let transport = session_live;
            Arc::new(move || transport() && copies.iter().all(|reference| gate(reference)))
                as TransferPermit
        } else {
            session_live
        };
        let rows=self.reader.query(|c|c.query_map("SELECT chunk_index,bytes FROM syn_chunks WHERE source_key=?1 ORDER BY chunk_index",[source.idempotency_key()],|r|Ok((r.get::<_,u32>(0)?,r.get::<_,Vec<u8>>(1)?)))).map_err(|_|TransferError::Storage)?;
        if rows.len() != pending.manifest.chunks.len() {
            return Err(TransferError::Incomplete);
        }
        let mut raw = Zeroizing::new(Vec::with_capacity(pending.manifest.total_bytes as usize));
        for ((index, mut bytes), expected) in rows.into_iter().zip(&pending.manifest.chunks) {
            use zeroize::Zeroize;
            if index != expected.index
                || bytes.len() != expected.bytes as usize
                || digest(&bytes) != expected.sha256
            {
                bytes.zeroize();
                return Err(TransferError::Invalid);
            }
            raw.extend_from_slice(&bytes);
            bytes.zeroize();
        }
        if raw.len() as u64 != pending.manifest.total_bytes
            || digest(&raw) != pending.manifest.content_sha256
        {
            return Err(TransferError::Invalid);
        }
        self.checked(&pending.manifest, session_live.as_ref())?;
        if let Some(ingest) = &self.verified_ingest {
            let mut verified = false;
            ingest(
                &pending.manifest,
                &pending.record,
                session_live.clone(),
                &mut || {
                    self.verify_ingest(&pending.record, &raw)?;
                    verified = true;
                    Ok(())
                },
            )?;
            if !verified {
                return Err(TransferError::Storage);
            }
        } else {
            self.verify_ingest(&pending.record, &raw)?;
        }
        failpoint("after_ing_readback");
        let spec = self.spec(&pending.manifest, "stored", pending.hash.clone());
        self.writer
            .command(
                &spec,
                || self.checked_write(&pending.manifest, session_live.as_ref()),
                |tx| {
                    tx.execute(
                        "UPDATE syn_transfers SET stored=1 WHERE source_key=?1",
                        [source.idempotency_key()],
                    )?;
                    tx.execute(
                        "DELETE FROM syn_chunks WHERE source_key=?1",
                        [source.idempotency_key()],
                    )?;
                    tx.emit(
                        "sync.source.stored",
                        json!({"source":source,"storage_receipt":pending.receipt}),
                    )?;
                    Ok(json!({"storage_receipt":pending.receipt}))
                },
            )
            .map_err(|_| TransferError::Storage)?;
        failpoint("after_stored_commit");
        self.position_inner(&self.pending(source)?.ok_or(TransferError::Storage)?)?
            .stored
            .ok_or(TransferError::Storage)
    }
    pub fn watermarks(
        &self,
        device: DeviceId,
        stream: StreamId,
    ) -> Result<(StreamWatermark, StreamWatermark)> {
        let rows=self.reader.query(|c|c.query_map("SELECT sequence,processed_seq FROM syn_transfers WHERE device_id=?1 AND stream_id=?2 AND stored=1 ORDER BY sequence",params![device.to_string(),stream.to_string()],|r|Ok((sql_u64(r,0)?,sql_optional_u64(r,1)?)))).map_err(|_|TransferError::Storage)?;
        Ok((
            StreamWatermark::from_sequences(rows.iter().map(|r| r.0).collect())
                .ok_or(TransferError::Storage)?,
            StreamWatermark::from_sequences(
                rows.iter().filter(|r| r.1.is_some()).map(|r| r.0).collect(),
            )
            .ok_or(TransferError::Storage)?,
        ))
    }
    pub fn device_counts(&self, device: DeviceId) -> Result<(u64, u64)> {
        self.reader.query(|c| c.query_row(
            "SELECT count(*),count(processed_seq) FROM syn_transfers WHERE device_id=?1 AND stored=1",
            [device.to_string()], |r| Ok((sql_u64(r,0)?, sql_u64(r,1)?)),
        )).map_err(|_| TransferError::Storage)
    }
    /// Bounded, read-only recovery page for the native processing owner.
    pub fn unprocessed_page(&self, after: Option<&str>, limit: u32) -> Result<Vec<SourceManifest>> {
        if !(1..=64).contains(&limit) || after.is_some_and(|key| key.len() > 128) {
            return Err(TransferError::Invalid);
        }
        self.reader.query(|c| c.query_map(
            "SELECT manifest_json FROM syn_transfers WHERE stored=1 AND processed_seq IS NULL AND source_key>?1 ORDER BY source_key LIMIT ?2",
            params![after.unwrap_or_default(), limit], |row| row.get::<_,String>(0),
        )).map_err(|_| TransferError::Storage)?.iter().map(|raw| decode(raw)).collect()
    }
    /// Typed ING proof binds this exact source/revision to its committed position; network data cannot construct it.
    pub fn record_processed(
        &self,
        proof: &memoweave_ingestion::SourceProcessingReceipt,
    ) -> Result<SourceReceipt> {
        let _serial = self.serial.lock().map_err(|_| TransferError::Storage)?;
        let pending = self
            .pending(proof.source())?
            .ok_or(TransferError::Invalid)?;
        self.allowed(&pending.manifest)?;
        if !pending.stored {
            return Err(TransferError::NotProcessed);
        }
        self.sources
            .verify_processing_receipt(proof, &pending.manifest.use_scope)
            .map_err(|_| TransferError::NotProcessed)?;
        let spec = self.spec(
            &pending.manifest,
            &format!("processed:{}", proof.revision().revision_id),
            pending.hash.clone(),
        );
        self.writer.command(&spec,||{
            self.live(&pending.manifest)?;
            self.sources.verify_processing_receipt(proof,&pending.manifest.use_scope).map_err(|_|StorageError::Rejected("sync_processing_stale".into()))
        },|tx|{
            tx.execute("UPDATE syn_transfers SET processed_seq=?1 WHERE source_key=?2 AND (processed_seq IS NULL OR processed_seq<?1)",params![proof.memory_seq() as i64,proof.source().idempotency_key()])?;
            tx.emit("sync.source.processed",json!({"source":proof.source(),"storage_receipt":pending.receipt,"memory_seq":proof.memory_seq()}))?;Ok(json!(true))
        }).map_err(|_|TransferError::Storage)?;
        self.position_inner(
            &self
                .pending(proof.source())?
                .ok_or(TransferError::Storage)?,
        )?
        .processed
        .ok_or(TransferError::NotProcessed)
    }
    pub fn clock(
        &self,
        device: DeviceId,
        boot: BootId,
    ) -> Result<Option<crate::clock_watermark::ClockEstimate>> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT estimate_json FROM syn_clock_samples WHERE device_id=?1 AND boot_id=?2",
                    params![device.to_string(), boot.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| TransferError::Storage)?;
        rows.first().map(|s| decode(s)).transpose()
    }
    pub fn record_clock(
        &self,
        authenticated: DeviceId,
        estimate: &crate::clock_watermark::ClockEstimate,
    ) -> Result<()> {
        if authenticated != estimate.device_id
            || estimate.measured_phone_elapsed_ms > MAX_WIRE_INTEGER
            || estimate.uncertainty_ms > MAX_WIRE_INTEGER
        {
            return Err(TransferError::Invalid);
        }
        let raw = serde_json::to_string(estimate).map_err(|_| TransferError::Invalid)?;
        let spec = CommandSpec {
            idempotency_key: format!(
                "syn:clock:{}:{}:{}",
                authenticated,
                estimate.boot_id,
                RunId::new()
            ),
            input_hash: digest(raw.as_bytes()),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||Ok(()),|tx|{
            tx.execute("INSERT INTO syn_clock_samples VALUES(?1,?2,?3) ON CONFLICT(device_id,boot_id) DO UPDATE SET estimate_json=excluded.estimate_json",params![authenticated.to_string(),estimate.boot_id.to_string(),raw])?;Ok(json!(true))
        }).map_err(|_|TransferError::Storage)?;
        Ok(())
    }
}
