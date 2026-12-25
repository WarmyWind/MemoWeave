//! Authoritative source receipts and immutable parsed representations.
use crate::*;
use memoweave_domain::*;
use memoweave_policy::{Stage, UseScope};
use memoweave_storage::{
    BlobReceipt, BlobStore, CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView,
    StorageError,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use zeroize::{Zeroize, Zeroizing};
#[path = "source_catalog.rs"]
mod catalog;
pub use catalog::*;
#[path = "canonical_ephemeral.rs"]
mod canonical_ephemeral;
#[path = "read_snapshot.rs"]
mod read_snapshot;
#[path = "source_lifecycle.rs"]
mod source_lifecycle;
pub use source_lifecycle::lifecycle_migration;
#[path = "text_expiry.rs"]
mod text_expiry;
pub use text_expiry::{
    DependentTextExpiryReceipt, DependentTextImpact, TextExpiryReceipt, WorkTextExpiryScope,
};
#[path = "evidence_dependencies.rs"]
mod evidence_dependencies;
pub use evidence_dependencies::SourceEvidenceInput;
#[path = "source_processing.rs"]
mod source_processing;
pub use source_processing::SourceProcessingReceipt;
#[path = "document_versions.rs"]
pub mod document_versions;
#[path = "source_reassessment.rs"]
mod source_reassessment;
pub use source_reassessment::{SourceLifecycleGate, SourceLifecyclePort, reassessment_migration};
#[path = "source_restore.rs"]
mod source_restore;
pub use source_restore::{ArchivedSourceRevision, SourceRestoreBatch};

pub type SourceGate = Arc<dyn Fn(&SourceRecord, Stage) -> bool + Send + Sync>;
pub type SourceBinaryGate = Arc<dyn Fn(&SourceRecord) -> bool + Send + Sync>;
/// Independent text TTL, supplied by Root's retention service. Permission
/// revocation still belongs to SourceGate. Must be bounded and read-only.
pub type SourceTextRetentionGate = Arc<dyn Fn(&SourceRecord) -> bool + Send + Sync>;
#[derive(Debug, Clone)]
pub struct SourceLifecycleIdentity {
    pub source: SourceRef,
    pub use_scope: UseScope,
    pub canonical_group: String,
    pub content_sha256: String,
}
pub fn migration() -> Migration {
    Migration {
        owner: "ING",
        version: 1,
        tables: &["ing_sources", "ing_revisions"],
        sql: "CREATE TABLE ing_sources(source_key TEXT PRIMARY KEY,source_id TEXT NOT NULL UNIQUE,identity_hash TEXT NOT NULL,content_sha256 TEXT NOT NULL,current_json TEXT NOT NULL,blob_json TEXT,canonical_group TEXT NOT NULL,recorded_ms INTEGER NOT NULL,occurred_ms INTEGER); CREATE INDEX ing_sources_content ON ing_sources(content_sha256); CREATE INDEX ing_sources_recorded ON ing_sources(recorded_ms); CREATE INDEX ing_sources_occurred ON ing_sources(occurred_ms); CREATE TABLE ing_revisions(source_id TEXT NOT NULL,number INTEGER NOT NULL,revision_id TEXT NOT NULL UNIQUE,record_json TEXT NOT NULL,view_json TEXT NOT NULL,PRIMARY KEY(source_id,number));",
    }
}

struct Ephemeral {
    record: SourceRecord,
    view: RepresentationView,
    bytes: Zeroizing<Vec<u8>>,
    identity_hash: String,
    binary_expires_ms: Option<i64>,
    canonical_group: String,
}
impl Drop for Ephemeral {
    fn drop(&mut self) {
        for unit in &mut self.view.units {
            unit.text.zeroize();
        }
        self.record.display_name.zeroize();
        self.canonical_group.zeroize();
        fn erase(value: &mut Value) {
            match value {
                Value::String(text) => text.zeroize(),
                Value::Array(items) => items.iter_mut().for_each(erase),
                Value::Object(items) => items.values_mut().for_each(erase),
                _ => (),
            }
        }
        for extension in &mut self.view.extensions {
            erase(&mut extension.payload);
        }
    }
}
pub struct SourceStore {
    writer: ModuleWriter,
    reader: ReadView,
    blobs: Arc<BlobStore>,
    gate: SourceGate,
    binary_gate: SourceBinaryGate,
    text_retention_gate: SourceTextRetentionGate,
    lifecycle_enabled: bool,
    writes: Mutex<()>,
    ephemeral: Mutex<BTreeMap<String, Ephemeral>>,
    binary_retention: bool,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

fn persist(_: impl std::fmt::Display) -> IngestionError {
    IngestionError::Persistence("source_store".into())
}
fn decode<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, IngestionError> {
    serde_json::from_str(raw).map_err(persist)
}
fn hash(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn identity_hash(record: &SourceRecord) -> Result<String, IngestionError> {
    let mut identity = serde_json::to_value(record).map_err(persist)?;
    for key in ["revision", "epochs", "availability", "processing", "lifecycle"] {
        identity.as_object_mut().unwrap().remove(key);
    }
    if let Some(time) = identity.get_mut("time").and_then(Value::as_object_mut) {
        time.remove("received_at");
        time.remove("recorded_at");
    }
    Ok(hash(&identity))
}
fn denied(record: &SourceRecord) -> Option<UnavailableReason> {
    match record.lifecycle {
        SourceLifecycle::Active => None,
        SourceLifecycle::Excluded => Some(UnavailableReason::Excluded),
        SourceLifecycle::Deleted => Some(UnavailableReason::Deleted),
    }
}
fn raw_available(value: &Availability) -> bool {
    matches!(value, Availability::Available)
}
impl SourceStore {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        blobs: Arc<BlobStore>,
        gate: SourceGate,
    ) -> Self {
        let lifecycle_enabled = reader.query(|c| c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='ing_lifecycle_dependencies'",[],|r|r.get::<_,i64>(0))).is_ok_and(|n|n==1);
        Self {
            writer,
            reader,
            blobs,
            gate,
            binary_gate: Arc::new(|_| true),
            text_retention_gate: Arc::new(|_| true),
            lifecycle_enabled,
            writes: Mutex::new(()),
            ephemeral: Mutex::new(BTreeMap::new()),
            binary_retention: false,
            clock: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(i64::MAX, |d| {
                        i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
                    })
            }),
        }
    }
    fn db_current(
        &self,
        source: &SourceRef,
    ) -> Result<Option<(SourceRecord, String)>, IngestionError> {
        let result = self.reader.query(|c| {
            c.query_row(
                "SELECT current_json,identity_hash FROM ing_sources WHERE source_key=?1",
                [source.idempotency_key()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
        });
        match result {
            Ok((raw, key)) => Ok(Some((decode(&raw)?, key))),
            Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => Ok(None),
            Err(error) => Err(persist(error)),
        }
    }
    pub fn with_binary_access_gate(mut self, gate: SourceBinaryGate) -> Self {
        self.binary_gate = gate;
        self
    }
    pub fn with_text_retention_gate(mut self, gate: SourceTextRetentionGate) -> Self {
        self.text_retention_gate = gate;
        self
    }
    /// Non-content metadata for the trusted Core's lifecycle checks. It never
    /// calls SourceGate recursively and never grants access to source content.
    pub fn lifecycle_identity(
        &self,
        source: &SourceRef,
    ) -> Result<SourceLifecycleIdentity, IngestionError> {
        let (record, _) = self.internal_current(source)?;
        let group = if let Some(entry) = self
            .ephemeral
            .lock()
            .map_err(persist)?
            .get(&source.idempotency_key())
        {
            entry.canonical_group.clone()
        } else {
            self.reader
                .query(|c| {
                    c.query_row(
                        "SELECT canonical_group FROM ing_sources WHERE source_key=?1",
                        [source.idempotency_key()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(persist)?
        };
        Ok(SourceLifecycleIdentity {
            source: source.clone(),
            use_scope: record.use_scope,
            canonical_group: group,
            content_sha256: record.content_sha256,
        })
    }
    fn internal_current(
        &self,
        source: &SourceRef,
    ) -> Result<(SourceRecord, String), IngestionError> {
        if let Some(entry) = self
            .ephemeral
            .lock()
            .map_err(persist)?
            .get(&source.idempotency_key())
        {
            return Ok((entry.record.clone(), entry.identity_hash.clone()));
        }
        self.db_current(source)?
            .ok_or(IngestionError::Unavailable(UnavailableReason::NotCollected))
    }
    fn allowed(
        &self,
        record: &SourceRecord,
        scope: &UseScope,
        stage: Stage,
    ) -> Result<(), IngestionError> {
        if self.binary_retention
            && stage == Stage::Parse
            && matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage)
            && self
                .binary_deadline(&record.source)?
                .is_some_and(|d| d <= (self.clock)())
        {
            return Err(IngestionError::Unavailable(UnavailableReason::Expired));
        }
        if record.use_scope != *scope {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        if let Some(reason) = denied(record) {
            return Err(IngestionError::Unavailable(reason));
        }
        if !(self.gate)(record, stage) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        Ok(())
    }
    /// ACK is returned only after encrypted bytes and the source transaction commit.
    pub fn accept(
        &self,
        mut record: SourceRecord,
        bytes: &[u8],
    ) -> Result<SourceRecord, IngestionError> {
        record.validate()?;
        if record.content_bytes != bytes.len() as u64
            || record.content_sha256 != format!("{:x}", Sha256::digest(bytes))
        {
            return Err(IngestionError::Invalid);
        }
        self.allowed(&record, &record.use_scope, Stage::Persist)?;
        // Reconnect changes receipt clocks without changing the device source.
        let identity_hash = identity_hash(&record)?;
        let _write = self.writes.lock().map_err(persist)?;
        match self.internal_current(&record.source) {
            Ok((old, old_hash)) => {
                self.allowed(&old, &record.use_scope, Stage::Persist)?;
                if old_hash != identity_hash {
                    return Err(IngestionError::Conflict);
                }
                return Ok(old);
            }
            Err(IngestionError::Unavailable(UnavailableReason::NotCollected)) => (),
            Err(error) => return Err(error),
        }
        record.revision.number = 1;
        record.processing = ProcessingState::Received;
        record.availability = SourceAvailability {
            raw: Availability::Available,
            transcript: Availability::Unavailable {
                reason: if matches!(
                    record.kind,
                    SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
                ) {
                    UnavailableReason::Pending
                } else {
                    UnavailableReason::NotCollected
                },
            },
            excerpt: Availability::Unavailable {
                reason: UnavailableReason::Pending,
            },
            image: match record.kind {
                SourceKind::Screen => Availability::Available,
                SourceKind::ImportedImage => Availability::Unavailable {
                    reason: UnavailableReason::Pending,
                },
                _ => Availability::Unavailable {
                    reason: UnavailableReason::NotCollected,
                },
            },
        };
        let view = RepresentationView {
            source: record.source.clone(),
            revision: record.revision.clone(),
            units: vec![],
            gaps: vec![],
            audio_layout: None,
            image_layout: None,
            extensions: vec![],
        };
        if matches!(record.use_scope, UseScope::RunOnly { .. }) {
            self.allowed(&record, &record.use_scope, Stage::Persist)?;
            self.ephemeral.lock().map_err(persist)?.insert(
                record.source.idempotency_key(),
                Ephemeral {
                    record: record.clone(),
                    view,
                    bytes: Zeroizing::new(bytes.to_vec()),
                    identity_hash,
                    canonical_group: format!("source:{}", record.source.idempotency_key()),
                    binary_expires_ms: if self.binary_retention && record.kind == SourceKind::Screen
                    {
                        Some(
                            record
                                .time
                                .captured_at
                                .utc
                                .timestamp_millis()
                                .saturating_add(300000),
                        )
                    } else {
                        None
                    },
                },
            );
            return Ok(record);
        }
        let receipt = if matches!(record.kind, SourceKind::Microphone | SourceKind::SystemAudio)
            && record.mime_type == "audio/wav"
        {
            self.blobs.put_compressible(record.source.clone(), record.epochs.clone(), "source", bytes)
        } else {
            self.blobs.put(record.source.clone(), record.epochs.clone(), "source", bytes)
        }
        .map_err(persist)?;
        let spec = CommandSpec {
            idempotency_key: format!("ing:receive:{}", record.source.idempotency_key()),
            input_hash: identity_hash.clone(),
            epochs: record.epochs.clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("source:{}", record.revision.entity_id),
                expected_revision: 0,
            }],
        };
        let result = self
            .writer
            .command(
                &spec,
                || {
                    self.allowed(&record, &record.use_scope, Stage::Persist)
                        .map_err(|_| StorageError::Rejected("source_revoked".into()))
                },
                |tx| {
                    let raw = serde_json::to_string(&record)
                        .map_err(|_| StorageError::Rejected("source_encoding".into()))?;
                    let occurred = match &record.time.occurred {
                        OccurrenceTime::Known { at } => Some(at.utc.timestamp_millis()),
                        OccurrenceTime::Interval { range } => {
                            Some(range.start.utc.timestamp_millis())
                        }
                        OccurrenceTime::Unknown { .. } => None,
                    };
                    tx.execute(
                        "INSERT INTO ing_sources VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                        rusqlite::params![
                            record.source.idempotency_key(),
                            record.revision.entity_id.to_string(),
                            identity_hash,
                            record.content_sha256,
                            raw,
                            serde_json::to_string(&receipt).unwrap(),
                            format!("source:{}", record.source.idempotency_key()),
                            record.time.recorded_at.utc.timestamp_millis(),
                            occurred
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO ing_revisions VALUES(?1,1,?2,?3,?4)",
                        [
                            record.revision.entity_id.to_string(),
                            record.revision.revision_id.to_string(),
                            raw,
                            serde_json::to_string(&view).unwrap(),
                        ],
                    )?;
                    if self.binary_retention && record.kind == SourceKind::Screen {
                        // Default deadline commits with the source receipt: a
                        // crash before SCR's optional keyframe promotion cannot
                        // leave an unbounded ordinary screenshot on disk.
                        tx.execute(
                            "INSERT INTO ing_binary_deadlines VALUES(?1,?2,?3,'scheduled')",
                            rusqlite::params![
                                record.source.idempotency_key(),
                                record
                                    .time
                                    .captured_at
                                    .utc
                                    .timestamp_millis()
                                    .saturating_add(300000),
                                serde_json::to_string(&receipt).unwrap()
                            ],
                        )?;
                    }
                    tx.emit(
                        "source.received",
                        json!({"source":record.source,"revision":record.revision}),
                    )?;
                    Ok(json!({"revision":record.revision}))
                },
            )
            .map_err(persist)?;
        let revision: RevisionRef =
            serde_json::from_value(result.result["revision"].clone()).map_err(persist)?;
        self.committed_record(&record.source, &record.use_scope, &revision)
    }
    pub fn current(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<SourceRecord, IngestionError> {
        let (mut record, _) = self.internal_current(source)?;
        if !(self.text_retention_gate)(&record) {
            record.availability.transcript = Availability::Unavailable {
                reason: UnavailableReason::Expired,
            };
            record.availability.excerpt = Availability::Unavailable {
                reason: UnavailableReason::Expired,
            };
        }
        if !(self.binary_gate)(&record) {
            record.availability.raw = Availability::Unavailable {
                reason: UnavailableReason::Deleted,
            };
            if matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage) {
                record.availability.image = Availability::Unavailable {
                    reason: UnavailableReason::Deleted,
                };
            }
        }
        if self.binary_retention
            && self
                .binary_deadline(source)?
                .is_some_and(|d| d <= (self.clock)())
        {
            record.availability.raw = Availability::Unavailable {
                reason: UnavailableReason::Expired,
            };
            if matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage) {
                record.availability.image = Availability::Unavailable {
                    reason: UnavailableReason::Expired,
                };
            }
        }
        self.allowed(&record, scope, Stage::QueryDisplay)?;
        Ok(record)
    }
    pub fn raw_bytes(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<Vec<u8>, IngestionError> {
        self.artifact_bytes(source, scope, false)
    }
    pub fn image_bytes(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<Vec<u8>, IngestionError> {
        self.artifact_bytes(source, scope, true)
    }
    fn artifact_bytes(
        &self,
        source: &SourceRef,
        scope: &UseScope,
        image: bool,
    ) -> Result<Vec<u8>, IngestionError> {
        self.artifact_bytes_at_stage(source, scope, image, Stage::Parse)
    }
    /// Read-only local display. It requires current source, binary and scope
    /// permission; it grants neither a parse job nor external model access.
    pub fn display_raw_bytes(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<Vec<u8>, IngestionError> {
        self.artifact_bytes_at_stage(source, scope, false, Stage::QueryDisplay)
    }
    pub fn display_image_bytes(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<Vec<u8>, IngestionError> {
        self.artifact_bytes_at_stage(source, scope, true, Stage::QueryDisplay)
    }
    /// Lists authorized audio sources recorded at or after `since_ms` (newest first).
    pub fn list_recent_audio_sources(
        &self,
        since_ms: i64,
        scope: &UseScope,
        limit: usize,
    ) -> Result<Vec<SourceRef>, IngestionError> {
        if *scope != UseScope::LongTerm || limit == 0 {
            return Ok(Vec::new());
        }
        let cap = limit.min(2000) as i64;
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT current_json FROM ing_sources WHERE recorded_ms >= ?1 ORDER BY recorded_ms DESC LIMIT ?2",
                    rusqlite::params![since_ms, cap],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persist)?;
        let mut out = Vec::new();
        for raw in rows {
            let Ok(rec) = decode::<SourceRecord>(&raw) else {
                continue;
            };
            if !matches!(
                rec.kind,
                SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
            ) {
                continue;
            }
            if self.current(&rec.source, scope).is_ok() {
                out.push(rec.source);
            }
        }
        Ok(out)
    }
    /// Lists authorized visual sources (`Screen` / `ImportedImage`, newest first).
    pub fn list_recent_visual_sources(
        &self,
        scope: &UseScope,
        limit: usize,
    ) -> Result<Vec<SourceRef>, IngestionError> {
        if *scope != UseScope::LongTerm || limit == 0 {
            return Ok(Vec::new());
        }
        let cap = limit.min(512) as i64;
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT current_json FROM ing_sources ORDER BY recorded_ms DESC LIMIT ?1",
                    rusqlite::params![cap],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persist)?;
        let mut out = Vec::new();
        for raw in rows {
            let Ok(rec) = decode::<SourceRecord>(&raw) else {
                continue;
            };
            if !matches!(rec.kind, SourceKind::Screen | SourceKind::ImportedImage) {
                continue;
            }
            if self.current(&rec.source, scope).is_ok() {
                out.push(rec.source);
            }
        }
        Ok(out)
    }
    fn artifact_bytes_at_stage(
        &self,
        source: &SourceRef,
        scope: &UseScope,
        image: bool,
        stage: Stage,
    ) -> Result<Vec<u8>, IngestionError> {
        let record = self.current(source, scope)?;
        self.allowed(&record, scope, stage)?;
        let availability = if image {
            &record.availability.image
        } else {
            &record.availability.raw
        };
        if let Availability::Unavailable { reason } = availability {
            return Err(IngestionError::Unavailable(reason.clone()));
        }
        if !raw_available(availability) {
            return Err(IngestionError::Unavailable(UnavailableReason::Pending));
        }
        let mut bytes = if matches!(scope, UseScope::RunOnly { .. }) {
            self.ephemeral
                .lock()
                .map_err(persist)?
                .get(&source.idempotency_key())
                .ok_or(IngestionError::Unavailable(UnavailableReason::Expired))?
                .bytes
                .to_vec()
        } else {
            let raw = self
                .reader
                .query(|c| {
                    c.query_row(
                        "SELECT blob_json FROM ing_sources WHERE source_key=?1",
                        [source.idempotency_key()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(persist)?;
            let receipt: BlobReceipt = decode(&raw)?;
            self.blobs.get(&receipt).map_err(|error| match error {
                StorageError::Authentication => {
                    IngestionError::Unavailable(UnavailableReason::Corrupt)
                }
                StorageError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound => {
                    IngestionError::Unavailable(UnavailableReason::FileMissing)
                }
                _ => persist(error),
            })?
        };
        let current = match self.current(source, scope) {
            Ok(current) if self.allowed(&current, scope, stage).is_ok() => current,
            _ => {
                bytes.zeroize();
                return Err(IngestionError::Unavailable(
                    UnavailableReason::PermissionDenied,
                ));
            }
        };
        if !raw_available(if image {
            &current.availability.image
        } else {
            &current.availability.raw
        }) {
            bytes.zeroize();
            return Err(IngestionError::Unavailable(UnavailableReason::Expired));
        }
        Ok(bytes)
    }
    fn historical_view(
        &self,
        reference: &EvidenceRef,
    ) -> Result<RepresentationView, IngestionError> {
        if let Some(entry) = self
            .ephemeral
            .lock()
            .map_err(persist)?
            .get(&reference.source.idempotency_key())
        {
            if entry.view.revision != reference.source_revision {
                return Err(IngestionError::Conflict);
            }
            return Ok(entry.view.clone());
        }
        let raw=self.reader.query(|c|c.query_row("SELECT view_json FROM ing_revisions WHERE source_id=?1 AND number=?2 AND revision_id=?3",[reference.source_revision.entity_id.to_string(),reference.source_revision.number.to_string(),reference.source_revision.revision_id.to_string()],|r|r.get::<_,String>(0))).map_err(|_|IngestionError::Conflict)?;
        decode(&raw)
    }
    fn historical_view_shared(&self,reference:&EvidenceRef,scope:&UseScope)->Result<Arc<RepresentationView>,IngestionError> {
        if let Some(view)=read_snapshot::get(self as *const Self as usize,reference,scope){return Ok(view);}
        self.historical_view(reference).map(Arc::new)
    }
    pub fn publish_representation(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        view: RepresentationView,
        partial: bool,
    ) -> Result<SourceRecord, IngestionError> {
        self.publish_representation_checked(source, expected, view, partial, |_| true)
    }
    /// Additional pure source-state guard for consumers whose input can expire
    /// independently of the source. Runs under the same source write lock.
    pub fn publish_representation_checked(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        view: RepresentationView,
        partial: bool,
        live: impl Fn(&SourceRecord) -> bool,
    ) -> Result<SourceRecord, IngestionError> {
        self.publish_representation_with_epochs(source, expected, view, partial, None, live)
    }
    pub(crate) fn publish_representation_for_job(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        view: RepresentationView,
        partial: bool,
        processing_epochs: &Epochs,
        live: impl Fn(&SourceRecord) -> bool,
    ) -> Result<SourceRecord, IngestionError> {
        processing_epochs
            .validate()
            .map_err(|_| IngestionError::Invalid)?;
        self.publish_representation_with_epochs(
            source,
            expected,
            view,
            partial,
            Some(processing_epochs),
            live,
        )
    }
    fn publish_representation_with_epochs(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        mut view: RepresentationView,
        partial: bool,
        processing_epochs: Option<&Epochs>,
        live: impl Fn(&SourceRecord) -> bool,
    ) -> Result<SourceRecord, IngestionError> {
        let _write = self.writes.lock().map_err(persist)?;
        let (current, _) = self.internal_current(source)?;
        self.allowed(&current, &current.use_scope, Stage::Parse)?;
        if !(self.text_retention_gate)(&current) {
            return Err(IngestionError::Unavailable(UnavailableReason::Expired));
        }
        if !live(&current) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        if current.revision.entity_id != expected.entity_id
            || view.source != *source
            || view.revision != *expected
            || view.units.iter().map(|x| x.text.len()).sum::<usize>() > 4 << 20
            || view.extensions.len() > 16
            || serde_json::to_vec(&view.extensions).map_err(persist)?.len() > 4 << 20
        {
            return Err(IngestionError::Invalid);
        }
        let mut seen = std::collections::BTreeSet::new();
        if view.extensions.iter().any(|item| {
            item.schema_version == 0
                || item.namespace.is_empty()
                || item.namespace.len() > 64
                || !item
                    .namespace
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
                || !seen.insert(item.namespace.clone())
                || item.dependencies.len() > 128
                || item
                    .dependencies
                    .iter()
                    .any(|x| x.validate().is_err() || x.source == view.source)
        }) {
            return Err(IngestionError::Invalid);
        }
        seen.clear();
        self.check_dependencies(&view, &current.use_scope, None)?;
        if view
            .units
            .iter()
            .any(|u| !seen.insert(serde_json::to_string(&u.unit).unwrap()))
        {
            return Err(IngestionError::Invalid);
        }
        if !partial && !view.gaps.is_empty() {
            return Err(IngestionError::Invalid);
        }
        if partial && view.gaps.is_empty() {
            view.gaps.push(ParseGap {
                unit: None,
                audio_range: None,
                reason: UnavailableReason::ParseFailed,
            });
        }
        let input_hash = if let Some(epochs) = processing_epochs {
            hash(
                &json!({"expected":expected,"view":view,"partial":partial,"processing_epochs":epochs}),
            )
        } else {
            hash(&json!({"expected":expected,"view":view,"partial":partial}))
        };
        let mut next = current.clone();
        next.revision = RevisionRef {
            entity_id: expected.entity_id,
            revision_id: RevisionId::new(),
            number: expected.number + 1,
        };
        view.revision = next.revision.clone();
        next.processing = if partial {
            ProcessingState::PartiallyParsed
        } else {
            ProcessingState::MemoryPending
        };
        next.availability.excerpt = if partial {
            Availability::Partial {
                reason: view
                    .gaps
                    .first()
                    .map(|g| g.reason.clone())
                    .unwrap_or(UnavailableReason::ParseFailed),
            }
        } else {
            Availability::Available
        };
        if view.audio_layout.is_some() {
            next.availability.transcript = next.availability.excerpt.clone();
        }
        if view.image_layout.is_some() && current.availability.raw == Availability::Available {
            next.availability.image = Availability::Available;
        }
        if matches!(next.use_scope, UseScope::RunOnly { .. }) {
            if current.revision != *expected {
                return Err(IngestionError::Conflict);
            }
            self.allowed(&next, &next.use_scope, Stage::Parse)?;
            if !live(&next) || !(self.text_retention_gate)(&next) {
                return Err(IngestionError::Unavailable(
                    UnavailableReason::PermissionDenied,
                ));
            }
            let mut entries = self.ephemeral.lock().map_err(persist)?;
            let entry = entries
                .get_mut(&source.idempotency_key())
                .ok_or(IngestionError::Conflict)?;
            entry.record = next.clone();
            entry.view = view;
            return Ok(next);
        }
        let spec = CommandSpec {
            idempotency_key: format!(
                "ing:parse:{}:{}:{input_hash}",
                source.idempotency_key(),
                expected.revision_id
            ),
            input_hash,
            epochs: processing_epochs.unwrap_or(&next.epochs).clone(),
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("source:{}", expected.entity_id),
                expected_revision: expected.number,
            }],
        };
        let result = self
            .writer
            .command(
                &spec,
                || {
                    self.allowed(&next, &next.use_scope, Stage::Parse)
                        .and_then(|()| {
                            if live(&next) && (self.text_retention_gate)(&next) {
                                self.check_dependencies(&view, &next.use_scope, None)
                            } else {
                                Err(IngestionError::Unavailable(
                                    UnavailableReason::PermissionDenied,
                                ))
                            }
                        })
                        .map_err(|_| StorageError::Rejected("source_revoked".into()))
                },
                |tx| {
                    let now: String = tx.query_row(
                        "SELECT current_json FROM ing_sources WHERE source_key=?1",
                        [source.idempotency_key()],
                        |r| r.get(0),
                    )?;
                    let now: SourceRecord = serde_json::from_str(&now)
                        .map_err(|_| StorageError::Rejected("source_encoding".into()))?;
                    if denied(&now).is_some() {
                        return Err(StorageError::Rejected("source_unavailable".into()));
                    }
                    let raw = serde_json::to_string(&next).unwrap();
                    tx.execute(
                        "INSERT INTO ing_revisions VALUES(?1,?2,?3,?4,?5)",
                        [
                            next.revision.entity_id.to_string(),
                            next.revision.number.to_string(),
                            next.revision.revision_id.to_string(),
                            raw.clone(),
                            serde_json::to_string(&view).unwrap(),
                        ],
                    )?;
                    tx.execute(
                        "UPDATE ing_sources SET current_json=?1 WHERE source_key=?2",
                        [raw, source.idempotency_key()],
                    )?;
                    if self.lifecycle_enabled {
                        for dependency in view.extensions.iter().flat_map(|e|&e.dependencies) {
                            tx.execute("INSERT OR IGNORE INTO ing_lifecycle_dependencies VALUES(?1,?2,?3,?4)",[next.revision.revision_id.to_string(),source.idempotency_key(),dependency.source.idempotency_key(),dependency.source_revision.revision_id.to_string()])?;
                        }
                    }
                    tx.emit(
                        "source.parsed",
                        json!({"source":source,"revision":next.revision,"partial":partial}),
                    )?;
                    Ok(json!({"revision":next.revision}))
                },
            )
            .map_err(|e| {
                if matches!(e, StorageError::Conflict) {
                    IngestionError::Conflict
                } else {
                    persist(e)
                }
            })?;
        let revision: RevisionRef =
            serde_json::from_value(result.result["revision"].clone()).map_err(persist)?;
        self.committed_record(source, &next.use_scope, &revision)
    }
    fn committed_record(
        &self,
        source: &SourceRef,
        scope: &UseScope,
        revision: &RevisionRef,
    ) -> Result<SourceRecord, IngestionError> {
        let current = self.current(source, scope)?;
        if current.revision == *revision {
            return Ok(current);
        }
        let raw=self.reader.query(|c|c.query_row("SELECT record_json FROM ing_revisions WHERE source_id=?1 AND number=?2 AND revision_id=?3",[revision.entity_id.to_string(),revision.number.to_string(),revision.revision_id.to_string()],|r|r.get::<_,String>(0))).map_err(persist)?;
        let mut old: SourceRecord = decode(&raw)?;
        old.availability = current.availability;
        old.lifecycle = current.lifecycle;
        self.allowed(&old, scope, Stage::QueryDisplay)?;
        Ok(old)
    }
    /// Core lifecycle commands own authorization for this metadata-only operation.
    pub fn set_availability(
        &self,
        source: &SourceRef,
        availability: SourceAvailability,
    ) -> Result<(), IngestionError> {
        self.update_status(source, |record| {
            if self.binary_retention
                && ((availability.raw == Availability::Available
                    && record.availability.raw != Availability::Available)
                    || (availability.image == Availability::Available
                        && record.availability.image != Availability::Available))
            {
                let present = if let Some(entry) = self
                    .ephemeral
                    .lock()
                    .map_err(persist)?
                    .get(&source.idempotency_key())
                {
                    !entry.bytes.is_empty()
                } else {
                    self.reader
                        .query(|c| {
                            c.query_row(
                                "SELECT blob_json IS NOT NULL FROM ing_sources WHERE source_key=?1",
                                [source.idempotency_key()],
                                |r| r.get::<_, bool>(0),
                            )
                        })
                        .map_err(persist)?
                };
                if !present {
                    return Err(IngestionError::Unavailable(UnavailableReason::Expired));
                }
            }
            record.availability = availability;
            Ok(())
        })
    }
    pub fn set_lifecycle(
        &self,
        source: &SourceRef,
        state: SourceLifecycle,
    ) -> Result<(), IngestionError> {
        self.update_status(source, |record| {
            if record.lifecycle == SourceLifecycle::Deleted && state != SourceLifecycle::Deleted {
                return Err(IngestionError::Unavailable(UnavailableReason::Deleted));
            }
            record.lifecycle = state;
            Ok(())
        })
    }
    pub fn mark_understood(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
    ) -> Result<(), IngestionError> {
        self.mark_understood_checked(source, expected, |_| true)
    }
    pub fn mark_understood_checked(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        live: impl Fn(&SourceRecord) -> bool,
    ) -> Result<(), IngestionError> {
        self.update_status_checked(
            source,
            |record| {
                if record.revision != *expected {
                    return Err(IngestionError::Conflict);
                }
                if !matches!(
                    record.processing,
                    ProcessingState::MemoryPending
                        | ProcessingState::Parsed
                        | ProcessingState::PartiallyParsed
                        | ProcessingState::Understood
                ) {
                    return Err(IngestionError::Invalid);
                }
                if record.processing != ProcessingState::PartiallyParsed {
                    record.processing = ProcessingState::Understood;
                }
                Ok(())
            },
            |r| live(r) && self.allowed(r, &r.use_scope, Stage::QueryDisplay).is_ok(),
        )
    }
    /// A failed first parse leaves durable raw bytes intact. A failed reparse
    /// cannot erase an already usable representation or clobber a newer result.
    pub fn mark_parse_failed(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        live: impl Fn(&SourceRecord) -> bool,
    ) -> Result<(), IngestionError> {
        self.update_status_checked(
            source,
            |record| {
                if record.revision != *expected {
                    return Err(IngestionError::Conflict);
                }
                if !matches!(
                    record.processing,
                    ProcessingState::Received | ProcessingState::Parsing | ProcessingState::Failed
                ) {
                    return Ok(());
                }
                record.processing = ProcessingState::Failed;
                let failed = Availability::Unavailable {
                    reason: UnavailableReason::ParseFailed,
                };
                record.availability.excerpt = failed.clone();
                if matches!(
                    record.kind,
                    SourceKind::ImportedAudio | SourceKind::Microphone | SourceKind::SystemAudio
                ) {
                    record.availability.transcript = failed.clone();
                }
                if record.kind == SourceKind::ImportedImage {
                    record.availability.image = failed;
                }
                Ok(())
            },
            |r| live(r) && self.allowed(r, &r.use_scope, Stage::Parse).is_ok(),
        )
    }
    fn update_status(
        &self,
        source: &SourceRef,
        update: impl FnOnce(&mut SourceRecord) -> Result<(), IngestionError>,
    ) -> Result<(), IngestionError> {
        self.update_status_checked(source, update, |_| true)
    }
    fn update_status_checked(
        &self,
        source: &SourceRef,
        update: impl FnOnce(&mut SourceRecord) -> Result<(), IngestionError>,
        live: impl Fn(&SourceRecord) -> bool,
    ) -> Result<(), IngestionError> {
        let _write = self.writes.lock().map_err(persist)?;
        let (mut current, _) = self.internal_current(source)?;
        if !live(&current) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        update(&mut current)?;
        if !live(&current) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        if let Some(entry) = self
            .ephemeral
            .lock()
            .map_err(persist)?
            .get_mut(&source.idempotency_key())
        {
            entry.record = current;
            return Ok(());
        }
        let raw = serde_json::to_string(&current).map_err(persist)?;
        let spec = CommandSpec {
            idempotency_key: format!("ing:availability:{}", RunId::new()),
            input_hash: format!("{:x}", Sha256::digest(raw.as_bytes())),
            epochs: current.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || {
                    if live(&current) {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("source_state_revoked".into()))
                    }
                },
                |tx| {
                    tx.execute(
                        "UPDATE ing_sources SET current_json=?1 WHERE source_key=?2",
                        [raw, source.idempotency_key()],
                    )?;
                    tx.emit("source.availability.changed", json!({"source":source}))?;
                    Ok(json!(true))
                },
            )
            .map_err(persist)?;
        Ok(())
    }
    pub fn end_run(&self, run_id: RunId) -> Result<usize, IngestionError> {
        let mut entries = self.ephemeral.lock().map_err(persist)?;
        let before = entries.len();
        entries.retain(|_, entry| entry.record.use_scope != UseScope::RunOnly { run_id });
        Ok(before - entries.len())
    }
    pub fn view(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<RepresentationView, IngestionError> {
        let current = self.current(source, scope)?;
        let reference = EvidenceRef {
            source: source.clone(),
            source_revision: current.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: 1,
            },
        };
        let mut view = self.historical_view_shared(&reference,scope)?.as_ref().clone();
        view.units.retain(|unit| {
            !matches!(
                if matches!(unit.unit, DocumentUnit::TranscriptSegment { .. }) {
                    &current.availability.transcript
                } else {
                    &current.availability.excerpt
                },
                Availability::Unavailable { .. }
            )
        });
        view.extensions.retain(|item| {
            !matches!(
                match item.artifact {
                    TextArtifact::Transcript => &current.availability.transcript,
                    TextArtifact::Excerpt => &current.availability.excerpt,
                },
                Availability::Unavailable { .. }
            )
        });
        self.check_dependencies(&view, scope, None)?;
        let after = self.current(source, scope)?;
        if after.revision != view.revision || after.availability != current.availability {
            return Err(IngestionError::Conflict);
        }
        Ok(view)
    }
    fn artifact_for(locator: &EvidenceLocator) -> Option<TextArtifact> {
        match locator {
            EvidenceLocator::Text {
                unit: DocumentUnit::TranscriptSegment { .. },
                ..
            } => Some(TextArtifact::Transcript),
            EvidenceLocator::Text { .. } => Some(TextArtifact::Excerpt),
            _ => None,
        }
    }
    fn dependency_scope(
        &self,
        source: &SourceRef,
        derived_scope: &UseScope,
    ) -> Result<UseScope, IngestionError> {
        let (record, _) = self.internal_current(source)?;
        if record.use_scope != *derived_scope
            && !matches!(
                (&record.use_scope, derived_scope),
                (UseScope::LongTerm, UseScope::RunOnly { .. })
            )
        {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        Ok(record.use_scope)
    }
    /// A derived R1 object may depend on currently authorized long-term input.
    /// The parent keeps its own scope/permissions; promotion and cross-run
    /// references are rejected. Direct current/view/resolve remain exact-scope.
    pub fn resolve_dependency(
        &self,
        reference: &EvidenceRef,
        derived_scope: &UseScope,
    ) -> Result<ResolvedEvidence, IngestionError> {
        let stored_scope = self.dependency_scope(&reference.source, derived_scope)?;
        self.resolve(reference, &stored_scope)
    }
    /// Iterative bounded traversal avoids recursive/cyclic producer metadata.
    /// A denied correction blocks the derived text, never revives an older value.
    fn check_dependencies(
        &self,
        view: &RepresentationView,
        scope: &UseScope,
        artifact: Option<TextArtifact>,
    ) -> Result<(), IngestionError> {
        let mut pending: Vec<(EvidenceRef, UseScope)> = view
            .extensions
            .iter()
            .filter(|x| artifact.as_ref().is_none_or(|a| x.artifact == *a))
            .flat_map(|x| x.dependencies.clone())
            .map(|reference| (reference, scope.clone()))
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        while let Some((reference, parent_scope)) = pending.pop() {
            let identity = serde_json::to_string(&(&reference, &parent_scope)).map_err(persist)?;
            if !seen.insert(identity) {
                continue;
            }
            if seen.len() > 1024 {
                return Err(IngestionError::Invalid);
            }
            let stored_scope = self.dependency_scope(&reference.source, &parent_scope)?;
            let current = self.current(&reference.source, &stored_scope)?;
            if current.revision != reference.source_revision {
                return Err(IngestionError::Conflict);
            }
            let availability = match &reference.locator {
                EvidenceLocator::Audio { .. } => &current.availability.raw,
                EvidenceLocator::Screen { .. } => &current.availability.image,
                _ if Self::artifact_for(&reference.locator) == Some(TextArtifact::Transcript) => {
                    &current.availability.transcript
                }
                _ => &current.availability.excerpt,
            };
            if let Availability::Unavailable { reason } = availability {
                return Err(IngestionError::Unavailable(reason.clone()));
            }
            let dependent = self.historical_view_shared(&reference,&stored_scope)?;
            resolve_position(&reference, &dependent)?;
            if let Some(artifact) = Self::artifact_for(&reference.locator) {
                pending.extend(
                    dependent
                        .extensions
                        .iter()
                        .filter(|x| x.artifact == artifact)
                        .flat_map(|x| x.dependencies.clone())
                        .map(|reference| (reference, stored_scope.clone())),
                );
            }
            let after = self.current(&reference.source, &stored_scope)?;
            if after.revision != current.revision || after.availability != current.availability {
                return Err(IngestionError::Conflict);
            }
        }
        Ok(())
    }
}

impl SourceStore {
    fn binary_deadline(&self, source: &SourceRef) -> Result<Option<i64>, IngestionError> {
        if let Some(entry) = self
            .ephemeral
            .lock()
            .map_err(persist)?
            .get(&source.idempotency_key())
        {
            return Ok(entry.binary_expires_ms);
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT expires_ms FROM ing_binary_deadlines WHERE source_key=?1",
                    [source.idempotency_key()],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map_err(persist)?;
        Ok(rows.first().copied())
    }
    /// Required by the screen host before accepting frames. Existing general
    /// source stores can migrate before enabling deadline enforcement.
    pub fn with_binary_retention(
        mut self,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Self, IngestionError> {
        self.reader
            .query(|c| {
                c.query_row("SELECT count(*) FROM ing_binary_deadlines", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .map_err(persist)?;
        self.binary_retention = true;
        self.clock = clock;
        Ok(self)
    }
    pub fn binary_retention_enabled(&self) -> bool {
        self.binary_retention
    }
    /// Core supplies a trusted authorization predicate. Models cannot schedule
    /// retention, and a deadline never restores missing or expired bytes.
    pub fn schedule_binary_expiry(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        expires_ms: i64,
        live: impl Fn(&SourceRecord) -> bool,
    ) -> Result<(), IngestionError> {
        if !self.binary_retention || expires_ms < 0 {
            return Err(IngestionError::Invalid);
        }
        self.expire_binary_if_due(source, (self.clock)())?;
        let _lock = self.writes.lock().map_err(persist)?;
        let (record, _) = self.internal_current(source)?;
        if record.revision != *expected
            || record.availability.raw != Availability::Available
            || !live(&record)
        {
            return Err(IngestionError::Conflict);
        }
        if !live(&record) {
            return Err(IngestionError::Invalid);
        }
        if let Some(entry) = self
            .ephemeral
            .lock()
            .map_err(persist)?
            .get_mut(&source.idempotency_key())
        {
            entry.binary_expires_ms = Some(expires_ms);
            return Ok(());
        }
        let receipt: Option<String> = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT blob_json FROM ing_sources WHERE source_key=?1",
                    [source.idempotency_key()],
                    |r| r.get(0),
                )
            })
            .map_err(persist)?;
        let receipt = receipt.ok_or(IngestionError::Invalid)?;
        let spec = CommandSpec {
            idempotency_key: format!("ing:deadline:{}", RunId::new()),
            input_hash: format!(
                "{:x}",
                Sha256::digest(format!("{}:{expires_ms}", source.idempotency_key()))
            ),
            epochs: record.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if live(&record){Ok(())}else{Err(StorageError::Rejected("retention_revoked".into()))},|tx|{
            tx.execute("INSERT INTO ing_binary_deadlines VALUES(?1,?2,?3,'scheduled') ON CONFLICT(source_key) DO UPDATE SET expires_ms=excluded.expires_ms,receipt_json=excluded.receipt_json,status='scheduled'",rusqlite::params![source.idempotency_key(),expires_ms,receipt])?;
            tx.emit("source.binary.deadline",json!({"source":source,"expires_ms":expires_ms}))?;Ok(json!(true))
        }).map_err(persist)?;
        Ok(())
    }
    /// Restrict reads durably before deleting one encrypted object. If physical
    /// deletion fails, the ledger remains and a later sweep retries it.
    pub fn expire_binary_if_due(
        &self,
        source: &SourceRef,
        now_ms: i64,
    ) -> Result<bool, IngestionError> {
        if !self.binary_retention {
            return Err(IngestionError::Invalid);
        }
        let _lock = self.writes.lock().map_err(persist)?;
        {
            let mut entries = self.ephemeral.lock().map_err(persist)?;
            if let Some(entry) = entries.get_mut(&source.idempotency_key()) {
                if entry.binary_expires_ms.is_none_or(|d| d > now_ms) {
                    return Ok(false);
                }
                entry.bytes.zeroize();
                entry.bytes.clear();
                entry.binary_expires_ms = None;
                entry.record.availability.raw = Availability::Unavailable {
                    reason: UnavailableReason::Expired,
                };
                if matches!(
                    entry.record.kind,
                    SourceKind::Screen | SourceKind::ImportedImage
                ) {
                    entry.record.availability.image = Availability::Unavailable {
                        reason: UnavailableReason::Expired,
                    };
                }
                return Ok(true);
            }
        }
        let rows:Vec<(i64,String)>=self.reader.query(|c|c.query_map("SELECT expires_ms,receipt_json FROM ing_binary_deadlines WHERE source_key=?1 AND expires_ms<=?2",rusqlite::params![source.idempotency_key(),now_ms],|r|Ok((r.get(0)?,r.get(1)?)))).map_err(persist)?;
        let Some((deadline, receipt_json)) = rows.first() else {
            return Ok(false);
        };
        let receipt: BlobReceipt = decode(receipt_json)?;
        let (mut current, _) = self.internal_current(source)?;
        if receipt.metadata.source != *source {
            return Err(IngestionError::Invalid);
        }
        current.availability.raw = Availability::Unavailable {
            reason: UnavailableReason::Expired,
        };
        if matches!(current.kind, SourceKind::Screen | SourceKind::ImportedImage) {
            current.availability.image = Availability::Unavailable {
                reason: UnavailableReason::Expired,
            };
        }
        let spec = CommandSpec {
            idempotency_key: format!("ing:expire:{}:{deadline}", source.idempotency_key()),
            input_hash: format!("{:x}", Sha256::digest(receipt_json)),
            epochs: current.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "UPDATE ing_sources SET current_json=?1 WHERE source_key=?2",
                        rusqlite::params![
                            serde_json::to_string(&current).unwrap(),
                            source.idempotency_key()
                        ],
                    )?;
                    tx.execute(
                        "UPDATE ing_binary_deadlines SET status='purging' WHERE source_key=?1",
                        [source.idempotency_key()],
                    )?;
                    tx.emit("source.availability.changed", json!({"source":source}))?;
                    Ok(json!(true))
                },
            )
            .map_err(persist)?;
        self.blobs.remove(&receipt).map_err(persist)?;
        let finish = CommandSpec {
            idempotency_key: format!("ing:expire-finish:{}:{deadline}", source.idempotency_key()),
            input_hash: spec.input_hash,
            epochs: current.epochs,
            compare_and_swap: vec![],
        };
        self.writer
            .command(
                &finish,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "UPDATE ing_sources SET blob_json=NULL WHERE source_key=?1",
                        [source.idempotency_key()],
                    )?;
                    tx.execute(
                        "DELETE FROM ing_binary_deadlines WHERE source_key=?1",
                        [source.idempotency_key()],
                    )?;
                    tx.emit("source.binary.removed", json!({"source":source}))?;
                    Ok(json!(true))
                },
            )
            .map_err(persist)?;
        Ok(true)
    }
    pub fn sweep_binary_expiry(&self, now_ms: i64) -> Result<usize, IngestionError> {
        if !self.binary_retention {
            return Err(IngestionError::Invalid);
        }
        let mut sources:Vec<SourceRef>=self.reader.query(|c|{
            c.query_map("SELECT s.current_json FROM ing_binary_deadlines d JOIN ing_sources s ON s.source_key=d.source_key WHERE d.expires_ms<=?1 LIMIT 1000",[now_ms],|r|r.get::<_,String>(0))
        }).map_err(persist)?.into_iter().map(|r|decode::<SourceRecord>(&r).map(|r|r.source)).collect::<Result<_,_>>()?;
        sources.extend(
            self.ephemeral
                .lock()
                .map_err(persist)?
                .values()
                .filter(|e| e.binary_expires_ms.is_some_and(|d| d <= now_ms))
                .map(|e| e.record.source.clone()),
        );
        let mut removed = 0;
        for source in sources {
            removed += usize::from(self.expire_binary_if_due(&source, now_ms)?);
        }
        Ok(removed)
    }

    /// Returns the filesystem modification timestamp captured in the import batch ledger
    /// for an imported file, when available.
    pub fn imported_modified_at(&self, source: &SourceRef) -> Option<TimeMark> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT metadata_json FROM ing_import_batch_items WHERE source_key=?1 AND metadata_json IS NOT NULL",
                    [source.idempotency_key()],
                    |r| r.get::<_, String>(0),
                )
            })
            .ok()?;
        let raw = rows.first()?;
        let meta: crate::import_selection::BatchFileSelection = serde_json::from_str(raw).ok()?;
        meta.modified_at
    }

    /// Finds the most recent authorized active source whose `display_name` matches
    /// the given exact path/label (or normalized slash / leaf name fallback).
    pub fn find_active_by_display_name(
        &self,
        target: &str,
        scope: &UseScope,
    ) -> Option<SourceRecord> {
        let needle = target.trim();
        if needle.is_empty() || *scope != UseScope::LongTerm {
            return None;
        }
        let norm_needle = needle.replace('\\', "/");
        let leaf_needle = norm_needle.rsplit('/').next().unwrap_or(&norm_needle);
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT current_json FROM ing_sources ORDER BY recorded_ms DESC LIMIT 4000",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .ok()?;
        let mut leaf_candidate: Option<SourceRecord> = None;
        for raw in rows {
            let Ok(rec) = decode::<SourceRecord>(&raw) else {
                continue;
            };
            if rec.lifecycle != SourceLifecycle::Active {
                continue;
            }
            let rec_norm = rec.display_name.trim().replace('\\', "/");
            if rec_norm == norm_needle || rec_norm.eq_ignore_ascii_case(&norm_needle) {
                if let Ok(cur) = self.current(&rec.source, scope) {
                    return Some(cur);
                }
            } else if leaf_candidate.is_none() {
                let rec_leaf = rec_norm.rsplit('/').next().unwrap_or(&rec_norm);
                if !leaf_needle.is_empty()
                    && (rec_leaf == leaf_needle || rec_leaf.eq_ignore_ascii_case(leaf_needle))
                    && let Ok(cur) = self.current(&rec.source, scope)
                {
                    leaf_candidate = Some(cur);
                }
            }
        }
        leaf_candidate
    }
}

pub fn binary_retention_migration() -> Migration {
    Migration {
        owner: "ING",
        version: 2,
        tables: &["ing_binary_deadlines"],
        sql: "CREATE TABLE ing_binary_deadlines(source_key TEXT PRIMARY KEY,expires_ms INTEGER NOT NULL,receipt_json TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('scheduled','purging'))); CREATE INDEX ing_binary_deadlines_due ON ing_binary_deadlines(expires_ms);",
    }
}

/// Additive hot-path covering indexes for source catalog, batch history, and binary expiry sweeps.
pub fn hot_path_indexes_migration() -> Migration {
    Migration {
        owner: "ING",
        version: 8,
        tables: &[],
        sql: "CREATE INDEX IF NOT EXISTS ing_sources_group_recorded_idx ON ing_sources(canonical_group, recorded_ms DESC);
              CREATE INDEX IF NOT EXISTS ing_import_batches_active_idx ON ing_import_batches(cancelled, created_ms ASC);
              CREATE INDEX IF NOT EXISTS ing_binary_deadlines_status_due_idx ON ing_binary_deadlines(status, expires_ms);",
    }
}
impl EvidenceResolver for SourceStore {
    fn read_snapshot(&self,source:&SourceRef,revision:&RevisionRef,scope:&UseScope)->Result<Box<dyn EvidenceReadSnapshot + '_>,IngestionError> {
        let view=self.view(source,scope)?;
        if view.revision!=*revision{return Err(IngestionError::Conflict);}
        Ok(Box::new(read_snapshot::pin(self as *const Self as usize,scope.clone(),view)?))
    }
    fn lifecycle_affected(
        &self,
        targets: &[SourceRef],
    ) -> Result<AffectedEvidence, IngestionError> {
        self.affected_evidence(targets)
    }
    fn resolve(
        &self,
        reference: &EvidenceRef,
        scope: &UseScope,
    ) -> Result<ResolvedEvidence, IngestionError> {
        let current = self.current(&reference.source, scope)?;
        if current.revision.entity_id != reference.source_revision.entity_id {
            return Err(IngestionError::Conflict);
        }
        let availability = match &reference.locator {
            EvidenceLocator::Audio { .. } => &current.availability.raw,
            EvidenceLocator::Screen { .. } => &current.availability.image,
            EvidenceLocator::Text {
                unit: DocumentUnit::TranscriptSegment { .. },
                ..
            } => &current.availability.transcript,
            _ => &current.availability.excerpt,
        };
        if let Availability::Unavailable { reason } = availability {
            return Err(IngestionError::Unavailable(reason.clone()));
        }
        let historical = self.historical_view_shared(reference,scope)?;
        if let Some(artifact) = Self::artifact_for(&reference.locator) {
            self.check_dependencies(&historical, scope, Some(artifact))?;
        }
        let exact_text = match read_snapshot::text(self as *const Self as usize,reference,scope) {
            Some(text)=>Some(text?),
            None=>resolve_position(reference,&historical)?,
        };
        let after = self.current(&reference.source, scope)?;
        if after.revision != current.revision || after.availability != current.availability {
            return Err(IngestionError::Conflict);
        }
        let group = if matches!(scope, UseScope::RunOnly { .. }) {
            self.ephemeral_group(&current.source, scope)?
        } else {
            self.reader
                .query(|c| {
                    c.query_row(
                        "SELECT canonical_group FROM ing_sources WHERE source_key=?1",
                        [current.source.idempotency_key()],
                        |r| r.get::<_, String>(0),
                    )
                })
                .map_err(persist)?
        };
        let latest = self.current(&reference.source, scope)?;
        if latest.revision != after.revision || latest.availability != after.availability {
            return Err(IngestionError::Conflict);
        }
        Ok(ResolvedEvidence {
            reference: reference.clone(),
            current_revision: after.revision,
            availability: after.availability,
            exact_text,
            use_scope: scope.clone(),
            canonical_group: group,
            time: current.time,
            source_kind: current.kind,
        })
    }
}
