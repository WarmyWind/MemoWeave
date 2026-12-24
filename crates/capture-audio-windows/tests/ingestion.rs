use memoweave_capture_audio_windows::{buffer::*, ingest::*, *};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use memoweave_storage::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;

fn identity(scope: UseScope) -> CaptureIdentity {
    CaptureIdentity {
        stream_id: StreamId::new(),
        route: AudioRoute::ProcessTree {
            process_id: 10,
            process_created_100ns: "123".into(),
        },
        resource_id: "opaque-explicit-process-grant".into(),
        scope,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        clock: ClockAnchor {
            qpc_100ns: 10_000_000,
            at: TimeMark {
                utc: chrono::DateTime::parse_from_rfc3339("2026-11-14T01:00:00Z")
                    .unwrap()
                    .to_utc(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 1,
            },
            elapsed_ms: 1000,
            device_id: DeviceId::new(),
            boot_id: BootId::new(),
        },
    }
}
fn block() -> RawAudioBlock {
    let format = OriginalAudioFormat {
        sample_rate: 48000,
        channels: 2,
        bits_per_sample: 16,
        floating_point: false,
    };
    let mut buffer = PacketBuffer::new(format.clone()).unwrap();
    buffer
        .push(AudioPacket {
            format,
            frames: 48000,
            samples: Zeroizing::new(vec![0.25; 96000]),
            device_position: 48_000,
            qpc_100ns: Some(20_000_000),
            discontinuity: false,
            silent: false,
            clipped_samples: 0,
        })
        .unwrap();
    buffer.finish().unwrap()
}
fn setup(path: &std::path::Path, gate: Arc<AtomicBool>) -> (Storage, Arc<SourceStore>) {
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([53; 16]), [8; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let blobs = Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap());
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        blobs,
        Arc::new(move |_, _| gate.load(Ordering::Acquire)),
    ));
    (db, sources)
}
#[test]
fn ten_actual_ing_retries_one_raw_blob_and_no_fake_transcript_or_processed_state() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources) = setup(temp.path(), allowed.clone());
    let identity = identity(UseScope::LongTerm);
    let block = block();
    let live = allowed.clone();
    let sink = IngestionSink {
        sources: sources.clone(),
        gate: Arc::new(move |_| live.load(Ordering::Acquire)),
    };
    let mut ids = Vec::new();
    for _ in 0..10 {
        ids.push(sink.accept(&identity, &block).unwrap().revision.entity_id)
    }
    assert!(ids.iter().all(|id| *id == ids[0]));
    let prepared = prepare(&identity, &block).unwrap();
    let raw = sources
        .raw_bytes(&prepared.record.source, &identity.scope)
        .unwrap();
    assert_eq!(*raw, *prepared.wav);
    let metadata = read_capture_metadata(&raw).unwrap();
    assert_eq!(metadata.chunk.format.channels, 2);
    assert_eq!(metadata.chunk.format.sample_rate, 48000);
    assert_eq!(metadata.chunk.model_samples, 16000);
    assert_eq!(metadata.model_global_start_sample, 16000);
    assert_eq!(metadata.chunk.elapsed_ms, 2000);
    let stored = sources
        .current(&prepared.record.source, &identity.scope)
        .unwrap();
    assert_eq!(stored.kind, SourceKind::SystemAudio);
    assert_eq!(stored.processing, ProcessingState::Received);
    assert!(!matches!(
        stored.availability.transcript,
        Availability::Available
    ));
    let count = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
                r.get::<_, u32>(0)
            })
        })
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(db.memory_seq().unwrap(), 1);
    allowed.store(false, Ordering::Release);
    assert!(sink.accept(&identity, &block).is_err());
    assert!(
        sources
            .raw_bytes(&prepared.record.source, &identity.scope)
            .is_err()
    );
}

#[test]
fn a_chunk_keeps_qpc_capture_time_and_records_its_actual_later_receipt() {
    let identity = identity(UseScope::LongTerm);
    let block = block();
    let before = chrono::Utc::now();
    let prepared = prepare(&identity, &block).unwrap();
    assert_eq!(
        prepared.record.time.captured_at,
        prepared.metadata.chunk.captured_at
    );
    assert!(prepared.record.time.received_at.utc >= before);
    assert_eq!(
        prepared.record.time.received_at,
        prepared.record.time.recorded_at
    );
    assert_ne!(
        prepared.record.time.recorded_at.utc,
        prepared.record.time.captured_at.utc
    );
}
#[test]
fn run_only_never_creates_durable_receipt_and_missing_packet_timestamp_stays_unknown() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let run = RunId::new();
    let identity = identity(UseScope::RunOnly { run_id: run });
    let mut block = block();
    block.timestamp_errors = 1;
    let prepared = prepare(&identity, &block).unwrap();
    assert!(matches!(
        prepared.record.time.occurred,
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::UnreliableClock
        }
    ));
    let sink = IngestionSink {
        sources: sources.clone(),
        gate: Arc::new(|_| true),
    };
    let receipt = sink.accept(&identity, &block).unwrap();
    assert!(matches!(receipt.use_scope, UseScope::RunOnly { .. }));
    let count = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
                r.get::<_, u32>(0)
            })
        })
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(sources.end_run(run).unwrap(), 1);
    assert!(sources.raw_bytes(&receipt.source, &identity.scope).is_err());
    assert!(identity.clock.time_at(25 * 3600 * 10_000_000).is_err());
}
