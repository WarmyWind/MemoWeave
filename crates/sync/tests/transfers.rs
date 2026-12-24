use memoweave_domain::*;
use memoweave_ingestion::SourceStore;
use memoweave_policy::UseScope;
use memoweave_storage::*;
use memoweave_sync::{transfers::*, *};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn mark(date: &str) -> TimeMark {
    TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339(date).unwrap().to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 256,
    }
}
fn manifest(source: SourceRef, raw: &[u8]) -> SourceManifest {
    let at = mark("2026-11-12T04:00:00Z");
    SourceManifest {
        source,
        kind: SourceKind::Microphone,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: at.clone() },
            captured_at: at.clone(),
            received_at: at.clone(),
            recorded_at: at,
            valid: None,
            monotonic: None,
        },
        use_scope: UseScope::LongTerm,
        control: ControlVersion {
            version: 1,
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        },
        mime_type: "audio/ogg".into(),
        total_bytes: raw.len() as u64,
        content_sha256: hash(raw),
        chunks: raw
            .chunks(CHUNK_BYTES as usize)
            .enumerate()
            .map(|(i, c)| ChunkDigest {
                index: i as u32,
                bytes: c.len() as u32,
                sha256: hash(c),
            })
            .collect(),
        audio_layout: Some(AudioLayout {
            sample_rate: 16000,
            input_start: 0,
            input_end: 160000,
            core_start: 100,
            core_end: 159900,
            quality: AudioQuality::Normal,
        }),
    }
}
fn setup(path: &Path, allowed: Arc<AtomicBool>) -> (Storage, Arc<SourceStore>, TransferStore) {
    let mut migrations = MigrationRegistry::default();
    for migration in [
        memoweave_sync::device_trust::migration(),
        memoweave_sync::transfers::migration(),
        memoweave_sync::control_ledger::migration(),
        memoweave_sync::control_ledger::capture_authority_migration(),
        memoweave_sync::purge_ledger::migration(),
        memoweave_sync::transfers::recording_lookup_migration(),
    ] {
        migrations.register(migration).unwrap();
    }
    migrations
        .register(memoweave_ingestion::migration())
        .unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([84; 16]), [45; 32]);
    let storage = Storage::open(
        path.join("primary.db"),
        key.database_key().unwrap(),
        &migrations,
    )
    .unwrap();
    let blobs = Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap());
    let source_gate = allowed.clone();
    let sources = Arc::new(SourceStore::new(
        storage.module_writer("ING").unwrap(),
        storage.read_view(),
        blobs,
        Arc::new(move |_, _| source_gate.load(Ordering::Acquire)),
    ));
    let receiver = TransferStore::new(
        storage.module_writer("SYN").unwrap(),
        storage.read_view(),
        sources.clone(),
        Arc::new(move |_| allowed.load(Ordering::Acquire)),
    );
    (storage, sources, receiver)
}
#[test]
fn missing_bad_duplicate_scope_capacity_and_durable_readback_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources, receiver) = setup(dir.path(), allowed.clone());
    let bytes = vec![83; CHUNK_BYTES as usize + 33];
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let m = manifest(source.clone(), &bytes);
    let sha = m.canonical_sha256().unwrap();
    let now = mark("2026-11-13T04:00:00Z");
    assert!(receiver.begin(DeviceId::new(), &m, now.clone()).is_err());
    assert_eq!(
        receiver
            .begin(source.device_id, &m, now.clone())
            .unwrap()
            .missing,
        vec![0, 1]
    );
    assert!(matches!(
        receiver.finalize(source.device_id, &source, &sha),
        Err(TransferError::Incomplete)
    ));
    assert!(
        receiver
            .put_chunk(source.device_id, &source, &sha, 0, b"corrupt")
            .is_err()
    );
    receiver
        .put_chunk(
            source.device_id,
            &source,
            &sha,
            1,
            &bytes[CHUNK_BYTES as usize..],
        )
        .unwrap();
    assert_eq!(
        receiver
            .position(source.device_id, &source, &sha)
            .unwrap()
            .missing,
        vec![0]
    );
    receiver
        .put_chunk(
            source.device_id,
            &source,
            &sha,
            1,
            &bytes[CHUNK_BYTES as usize..],
        )
        .unwrap();
    assert!(
        receiver
            .position(source.device_id, &source, &sha)
            .unwrap()
            .stored
            .is_none()
    );
    receiver
        .put_chunk(
            source.device_id,
            &source,
            &sha,
            0,
            &bytes[..CHUNK_BYTES as usize],
        )
        .unwrap();
    let receipt = receiver.finalize(source.device_id, &source, &sha).unwrap();
    assert!(matches!(
        receipt.receipt,
        ReceiptKind::StoredOnPrimary { .. }
    ));
    assert_eq!(
        sources.raw_bytes(&source, &UseScope::LongTerm).unwrap(),
        bytes
    );
    let actual = sources.current(&source, &UseScope::LongTerm).unwrap();
    assert_eq!(actual.time.occurred, m.time.occurred);
    assert_eq!(actual.time.received_at, now);
    assert!(
        receiver
            .position(source.device_id, &source, &sha)
            .unwrap()
            .processed
            .is_none()
    );
    let count = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM syn_chunks", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(count, 0);
    let mut collision = m.clone();
    collision.time.captured_at.uncertainty_ms += 1;
    assert!(
        receiver
            .begin(source.device_id, &collision, now.clone())
            .is_err()
    );
    allowed.store(false, Ordering::Release);
    assert!(receiver.position(source.device_id, &source, &sha).is_err());
    allowed.store(true, Ordering::Release);
    drop((receiver, sources, db));
    let (_, sources, receiver) = setup(dir.path(), allowed);
    assert_eq!(
        serde_json::to_value(receiver.finalize(source.device_id, &source, &sha).unwrap()).unwrap(),
        serde_json::to_value(receipt).unwrap()
    );
    assert_eq!(
        sources.raw_bytes(&source, &UseScope::LongTerm).unwrap(),
        bytes
    );
    let mut temporary = m.clone();
    temporary.source.sequence = 2;
    temporary.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    assert!(matches!(
        receiver.begin(source.device_id, &temporary, now.clone()),
        Err(TransferError::TemporaryScope)
    ));
    let mut another = m;
    another.source.sequence = 3;
    let sha = another.canonical_sha256().unwrap();
    let limited = receiver.with_staging_limit(1);
    limited.begin(source.device_id, &another, now).unwrap();
    assert!(matches!(
        limited.put_chunk(
            source.device_id,
            &another.source,
            &sha,
            0,
            &bytes[..CHUNK_BYTES as usize]
        ),
        Err(TransferError::Capacity)
    ));
}
#[test]
fn thousand_reconnect_drop_reorder_and_lost_ack_replays_keep_one_source_per_identity() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (mut db, mut sources, mut receiver) = setup(dir.path(), allowed.clone());
    let devices = [DeviceId::new(), DeviceId::new()];
    let streams = [StreamId::new(), StreamId::new()];
    // Authored transport bytes deliberately do not claim codec or ASR quality; real Android Ogg is tested separately.
    let raw = (0..CHUNK_BYTES as usize * 2 + 391)
        .map(|i| (i.wrapping_mul(37) % 251) as u8)
        .collect::<Vec<_>>();
    let manifests = (0..100)
        .map(|i| {
            manifest(
                SourceRef {
                    device_id: devices[i % 2],
                    stream_id: streams[i % 2],
                    sequence: (i / 2 + 1) as u64,
                },
                &raw,
            )
        })
        .collect::<Vec<_>>();
    let now = mark("2026-11-13T04:00:00Z");
    let started = std::time::Instant::now();
    let mut stored = std::collections::BTreeMap::new();
    let mut incomplete = 0;
    for round in 0..1000 {
        let i = (round * 37) % 100;
        let m = &manifests[i];
        let sha = m.canonical_sha256().unwrap();
        let position = receiver.begin(m.source.device_id, m, now.clone()).unwrap();
        if round < 100 {
            let index = (i % 3) as u32;
            let data = raw
                .chunks(CHUNK_BYTES as usize)
                .nth(index as usize)
                .unwrap();
            receiver
                .put_chunk(m.source.device_id, &m.source, &sha, index, data)
                .unwrap();
            assert!(matches!(
                receiver.finalize(m.source.device_id, &m.source, &sha),
                Err(TransferError::Incomplete)
            ));
            incomplete += 1;
        } else {
            // Resume only missing chunks, reversed; send each a second time to model lost chunk ACK.
            for index in position.missing.into_iter().rev() {
                let data = raw
                    .chunks(CHUNK_BYTES as usize)
                    .nth(index as usize)
                    .unwrap();
                receiver
                    .put_chunk(m.source.device_id, &m.source, &sha, index, data)
                    .unwrap();
                receiver
                    .put_chunk(m.source.device_id, &m.source, &sha, index, data)
                    .unwrap();
            }
            let receipt = receiver
                .finalize(m.source.device_id, &m.source, &sha)
                .unwrap();
            let encoded = serde_json::to_value(&receipt).unwrap();
            if let Some(old) = stored.insert(m.source.idempotency_key(), encoded.clone()) {
                assert_eq!(old, encoded)
            }
            assert!(
                receiver
                    .position(m.source.device_id, &m.source, &sha)
                    .unwrap()
                    .processed
                    .is_none()
            );
        }
        if [99, 249, 499, 749].contains(&round) {
            drop((receiver, sources, db));
            (db, sources, receiver) = setup(dir.path(), allowed.clone());
        }
    }
    assert_eq!(stored.len(), 100);
    assert_eq!(incomplete, 100);
    for m in &manifests {
        assert_eq!(
            sources.raw_bytes(&m.source, &UseScope::LongTerm).unwrap(),
            raw
        )
    }
    let count = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM ing_sources", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(count, 100);
    for i in 0..2 {
        let (received, processed) = receiver.watermarks(devices[i], streams[i]).unwrap();
        assert_eq!(received.contiguous, 50);
        assert_eq!(processed.contiguous, 0)
    }
    println!(
        "SYN_REPLAY rounds=1000 authored_transport_sources=100 device_count=2 rejected_incomplete=100 stable_receipts=100 database_reopens=4 primary_duplicate_sources=0 acknowledged_bytes_verified={} elapsed_ms={}",
        100 * raw.len(),
        started.elapsed().as_millis()
    );
}
#[test]
fn processing_requires_real_source_state_and_exact_revision_commit() {
    use memoweave_ingestion::{DocumentUnit, ParsedUnit, RepresentationView};
    let dir = tempfile::tempdir().unwrap();
    let (_, sources, receiver) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let bytes = b"authored_transport_state_test";
    let m = manifest(source.clone(), bytes);
    let sha = m.canonical_sha256().unwrap();
    receiver
        .begin(source.device_id, &m, mark("2026-11-13T04:00:00Z"))
        .unwrap();
    receiver
        .put_chunk(source.device_id, &source, &sha, 0, bytes)
        .unwrap();
    receiver.finalize(source.device_id, &source, &sha).unwrap();
    assert!(
        sources
            .processing_receipt(&source, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        receiver
            .position(source.device_id, &source, &sha)
            .unwrap()
            .processed
            .is_none()
    );
    let initial = sources.current(&source, &UseScope::LongTerm).unwrap();
    let view = RepresentationView {
        source: source.clone(),
        revision: initial.revision.clone(),
        units: vec![ParsedUnit {
            unit: DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            text: "明确编写的状态测试转录，不是ASR结果".into(),
            audio_range: None,
        }],
        gaps: vec![],
        audio_layout: None,
        image_layout: None,
        extensions: vec![],
    };
    let parsed = sources
        .publish_representation(&source, &initial.revision, view.clone(), false)
        .unwrap();
    assert!(
        sources
            .processing_receipt(&source, &UseScope::LongTerm)
            .is_err()
    );
    sources.mark_understood(&source, &parsed.revision).unwrap();
    let proof = sources
        .processing_receipt(&source, &UseScope::LongTerm)
        .unwrap();
    let processed = receiver.record_processed(&proof).unwrap();
    assert!(
        matches!(processed.receipt,ReceiptKind::ProcessedAtMemorySeq {memory_seq,..} if memory_seq==proof.memory_seq())
    );
    assert_eq!(
        receiver
            .watermarks(source.device_id, source.stream_id)
            .unwrap()
            .1
            .contiguous,
        1
    );
    let mut changed = view;
    changed.revision = parsed.revision.clone();
    changed.units[0].text = "new independent revision".into();
    sources
        .publish_representation(&source, &parsed.revision, changed, false)
        .unwrap();
    assert!(receiver.record_processed(&proof).is_err());
}
#[test]
fn deleting_the_original_after_staging_prevents_a_receipt_for_the_same_capture() {
    let dir = tempfile::tempdir().unwrap();
    let (_, sources, receiver) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
    let bytes = b"same_capture_transport_fixture";
    let device = DeviceId::new();
    let mut original = manifest(
        SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 1,
        },
        bytes,
    );
    original.time.monotonic = Some(MonotonicStamp {
        device_id: device,
        boot_id: BootId::new(),
        elapsed_ms: 1_000,
    });
    let removed = Arc::new(AtomicBool::new(false));
    let deleted_source = original.source.clone();
    let removed_for_gate = removed.clone();
    let receiver = receiver.with_recording_gate(Arc::new(move |source| {
        *source != deleted_source || !removed_for_gate.load(Ordering::Acquire)
    }));
    let at = mark("2026-11-13T04:00:00Z");
    let stage = |manifest: &SourceManifest| {
        let hash = manifest.canonical_sha256().unwrap();
        receiver.begin(device, manifest, at.clone()).unwrap();
        receiver
            .put_chunk(device, &manifest.source, &hash, 0, bytes)
            .unwrap();
        hash
    };
    let original_hash = stage(&original);
    receiver
        .finalize(device, &original.source, &original_hash)
        .unwrap();

    let mut replay = original.clone();
    replay.source.stream_id = StreamId::new();
    let replay_hash = stage(&replay);
    removed.store(true, Ordering::Release);
    assert!(matches!(
        receiver.finalize(device, &replay.source, &replay_hash),
        Err(TransferError::RemovedRecording)
    ));
    assert!(matches!(
        receiver.begin(device, &replay, at.clone()),
        Err(TransferError::RemovedRecording)
    ));
    assert!(
        sources
            .current(&replay.source, &UseScope::LongTerm)
            .is_err()
    );
    assert_eq!(receiver.device_counts(device).unwrap().0, 1);

    let mut separate = replay;
    separate.source.stream_id = StreamId::new();
    separate.time.monotonic.as_mut().unwrap().elapsed_ms += 1;
    let separate_hash = stage(&separate);
    receiver
        .finalize(device, &separate.source, &separate_hash)
        .unwrap();
    assert_eq!(
        sources
            .current(&separate.source, &UseScope::LongTerm)
            .unwrap()
            .content_sha256,
        hash(bytes)
    );
    assert_eq!(receiver.device_counts(device).unwrap().0, 2);
}

#[test]
fn one_day_late_source_keeps_raw_clock_and_uses_bounded_correction_in_original_work_day() {
    let dir = tempfile::tempdir().unwrap();
    let (_, sources, receiver) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
    let device = DeviceId::new();
    let boot = BootId::new();
    let bytes = b"clock_reconciliation_transport_fixture";
    let mut m = manifest(
        SourceRef {
            device_id: device,
            stream_id: StreamId::new(),
            sequence: 2,
        },
        bytes,
    );
    let original = mark("2026-11-12T17:30:00Z");
    m.time.occurred = OccurrenceTime::Known {
        at: original.clone(),
    };
    m.time.captured_at = original.clone();
    m.time.monotonic = Some(MonotonicStamp {
        device_id: device,
        boot_id: boot,
        elapsed_ms: 1000,
    });
    receiver
        .record_clock(
            device,
            &memoweave_sync::clock_watermark::ClockEstimate {
                device_id: device,
                boot_id: boot,
                primary_minus_phone_ms: -10800000,
                uncertainty_ms: 2,
                measured_phone_elapsed_ms: 86401000,
                measured_phone_utc_ms: mark("2026-11-13T17:30:00Z").utc.timestamp_millis(),
            },
        )
        .unwrap();
    let received = mark("2026-11-13T14:30:00Z");
    let sha = m.canonical_sha256().unwrap();
    receiver.begin(device, &m, received.clone()).unwrap();
    receiver
        .put_chunk(device, &m.source, &sha, 0, bytes)
        .unwrap();
    receiver.finalize(device, &m.source, &sha).unwrap();
    let source = sources.current(&m.source, &UseScope::LongTerm).unwrap();
    assert_eq!(source.time.captured_at, original);
    assert_eq!(source.time.received_at, received);
    let OccurrenceTime::Known { at } = source.time.occurred else {
        panic!("missing corrected occurrence")
    };
    assert_eq!(at.utc, mark("2026-11-12T14:30:00Z").utc);
    assert!(at.uncertainty_ms >= 8640);
    // The unrelated primary stream advances despite phone stream sequence 1 being absent.
    let pc = DeviceId::new();
    let current = manifest(
        SourceRef {
            device_id: pc,
            stream_id: StreamId::new(),
            sequence: 1,
        },
        bytes,
    );
    let hash = current.canonical_sha256().unwrap();
    receiver
        .begin(pc, &current, mark("2026-11-13T14:31:00Z"))
        .unwrap();
    receiver
        .put_chunk(pc, &current.source, &hash, 0, bytes)
        .unwrap();
    receiver.finalize(pc, &current.source, &hash).unwrap();
    assert_eq!(
        receiver
            .watermarks(device, m.source.stream_id)
            .unwrap()
            .0
            .contiguous,
        0
    );
    assert_eq!(
        receiver
            .watermarks(pc, current.source.stream_id)
            .unwrap()
            .0
            .contiguous,
        1
    );
    println!(
        "SYN_LATE offline_hours=24 original_phone_clock_preserved=true corrected_occurrence_previous_work_day=true unrelated_primary_stream_continues=true"
    );
}
#[cfg(feature = "fault-injection")]
#[test]
#[ignore = "Child process only; invoked by actual_process_death test"]
fn transfer_crash_child() {
    let folder =
        std::env::var_os("MEMOWEAVE_SYNC_CRASH_FOLDER").expect("parent-created fixture directory");
    let path = std::path::Path::new(&folder);
    let (_, _, receiver) = setup(path, Arc::new(AtomicBool::new(true)));
    let m: SourceManifest =
        serde_json::from_slice(&std::fs::read(path.join("manifest.json")).unwrap()).unwrap();
    receiver
        .finalize(
            m.source.device_id,
            &m.source,
            &m.canonical_sha256().unwrap(),
        )
        .unwrap();
    panic!("failpoint did not terminate process")
}
#[cfg(feature = "fault-injection")]
#[test]
fn actual_process_death_between_ing_and_journal_or_after_commit_recovers_same_source_and_receipt() {
    for point in ["after_ing_readback", "after_stored_commit"] {
        let dir = tempfile::tempdir().unwrap();
        let (db, sources, receiver) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
        let raw = vec![61; 270000];
        let m = manifest(
            SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            &raw,
        );
        let sha = m.canonical_sha256().unwrap();
        receiver
            .begin(m.source.device_id, &m, mark("2026-11-13T04:00:00Z"))
            .unwrap();
        for (i, chunk) in raw.chunks(CHUNK_BYTES as usize).enumerate() {
            receiver
                .put_chunk(m.source.device_id, &m.source, &sha, i as u32, chunk)
                .unwrap()
        }
        std::fs::write(
            dir.path().join("manifest.json"),
            serde_json::to_vec(&m).unwrap(),
        )
        .unwrap();
        drop((receiver, sources, db));
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "transfer_crash_child",
                "--ignored",
                "--nocapture",
            ])
            .env("MEMOWEAVE_SYNC_CRASH_FOLDER", dir.path())
            .env("MEMOWEAVE_SYNC_FAILPOINT", point)
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(73));
        let (db, sources, receiver) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
        let before = receiver
            .position(m.source.device_id, &m.source, &sha)
            .unwrap();
        assert_eq!(before.stored.is_some(), point == "after_stored_commit");
        let receipt = receiver
            .finalize(m.source.device_id, &m.source, &sha)
            .unwrap();
        if let Some(old) = before.stored {
            assert_eq!(
                serde_json::to_value(old).unwrap(),
                serde_json::to_value(&receipt).unwrap()
            )
        }
        assert_eq!(
            sources.raw_bytes(&m.source, &UseScope::LongTerm).unwrap(),
            raw
        );
        assert_eq!(
            db.read_view()
                .query(
                    |c| c.query_row("SELECT count(*) FROM ing_sources", [], |r| r
                        .get::<_, i64>(0))
                )
                .unwrap(),
            1
        );
        println!(
            "SYN_CRASH point={point} actual_process_exit=73 duplicate_sources=0 readback_ok=true"
        );
    }
}
