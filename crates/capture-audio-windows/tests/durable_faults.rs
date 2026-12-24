//! Public/owned silence only. No natural microphone is opened by these tests.
#![cfg(windows)]
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_capture_audio_windows::{buffer::*, ingest::*, native::*, pump::*};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::UseScope;
use memoweave_storage::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool, mpsc::sync_channel},
    time::Duration,
};
use zeroize::Zeroizing;
#[derive(Serialize, Deserialize)]
struct Spooled {
    record: SourceRecord,
    wav: String,
}
fn profile(path: &Path) -> ProfileKey {
    ProfileKey::load_or_create_dpapi(&path.join("keys"), uuid::Uuid::from_bytes([83; 16])).unwrap()
}
fn open(path: &Path) -> (Storage, Arc<SourceStore>) {
    let key = profile(path);
    let mut registry = MigrationRegistry::default();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(
            BlobStore::new(path.join("blobs"), &key)
                .unwrap()
                .with_compressed_writes(),
        ),
        Arc::new(|r, _| {
            r.kind == SourceKind::SystemAudio
                && r.resource.id == "owned-native-crash-fixture"
                && r.use_scope == UseScope::LongTerm
        }),
    ));
    (db, sources)
}

fn committed_blob(db: &Storage, path: &Path) -> BlobReceipt {
    let raw = db
        .read_view()
        .query(|view| {
            view.query_row("SELECT blob_json FROM ing_sources", [], |row| {
                row.get::<_, String>(0)
            })
        })
        .unwrap();
    let receipt: BlobReceipt = serde_json::from_str(&raw).unwrap();
    let stored = std::fs::read(path.join("blobs").join(&receipt.relative_path)).unwrap();
    assert!(stored.starts_with(b"MWBLB02\0"));
    assert_eq!(stored.len() as u64, receipt.encrypted_bytes);
    assert_eq!(
        format!("{:x}", Sha256::digest(&stored)),
        receipt.encrypted_sha256
    );
    receipt
}
fn capture_owned(path: &Path) -> Spooled {
    let route = select_process(std::process::id()).unwrap();
    let exact = route.clone();
    let (tx, rx) = sync_channel::<RawAudioBlock>(8);
    let identity = CaptureIdentity {
        stream_id: StreamId::new(),
        route,
        resource_id: "owned-native-crash-fixture".into(),
        scope: UseScope::LongTerm,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        clock: clock_anchor(DeviceId::new(), BootId::new(), "Asia/Shanghai".into()).unwrap(),
    };
    let report = run_capture(
        identity.route.clone(),
        Arc::new(move |r| r == &exact),
        &AtomicBool::new(false),
        Duration::from_secs(2),
        tx,
    )
    .unwrap();
    assert!(report.native_stop_succeeded);
    assert!(report.frames > 0);
    let block = rx.into_iter().next().expect("own-process native packet");
    let p = prepare(&identity, &block).unwrap();
    let result = Spooled {
        record: p.record,
        wav: STANDARD.encode(&p.wav[..]),
    };
    profile(path)
        .protected_document(path.join("chunk-spool.aead"), "wac-owned-fault-spool")
        .unwrap()
        .write(&serde_json::to_vec(&result).unwrap())
        .unwrap();
    result
}
fn spooled(path: &Path) -> Spooled {
    let raw = Zeroizing::new(
        profile(path)
            .protected_document(path.join("chunk-spool.aead"), "wac-owned-fault-spool")
            .unwrap()
            .read()
            .unwrap()
            .unwrap(),
    );
    serde_json::from_slice(&raw).unwrap()
}
#[test]
fn native_crash_child() {
    let Some(path) = std::env::var_os("MEMOWEAVE_WAC_FAULT_DIR") else {
        return;
    };
    let path = std::path::PathBuf::from(path);
    let stage = std::env::var("MEMOWEAVE_WAC_FAULT_STAGE").unwrap();
    let input = if stage == "replay" {
        spooled(&path)
    } else {
        capture_owned(&path)
    };
    let (db, sources) = open(&path);
    let raw = Zeroizing::new(STANDARD.decode(&input.wav).unwrap());
    let receipt = sources.accept(input.record, &raw).unwrap();
    let read = Zeroizing::new(
        sources
            .raw_bytes(&receipt.source, &UseScope::LongTerm)
            .unwrap(),
    );
    assert_eq!(*read, *raw);
    assert_eq!(
        receipt.content_sha256,
        format!("{:x}", Sha256::digest(&read[..]))
    );
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM ing_sources", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        1
    );
    if stage == "after_commit_before_ack" {
        std::process::exit(93)
    }
    profile(&path).protected_document(path.join("stored-ack.aead"),"wac-owned-stored-ack").unwrap().write(&serde_json::to_vec(&serde_json::json!({"source":receipt.source,"entity":receipt.revision.entity_id,"hash":receipt.content_sha256,"stored":true,"processed":false})).unwrap()).unwrap();
    if stage == "after_ack" {
        std::process::exit(93)
    }
}
#[test]
#[ignore = "Actual native own-process capture, two genuine process deaths and independent DPAPI/ING recovery"]
fn native_ing_commit_crash_before_receipt_recovers_exact_encrypted_chunk() {
    let began = std::time::Instant::now();
    let mut original_bytes = 0;
    let mut encrypted_bytes = 0;
    for stage in ["after_commit_before_ack", "after_ack"] {
        let tmp = tempfile::tempdir().unwrap();
        let child = |mode: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "native_crash_child", "--nocapture"])
                .env("MEMOWEAVE_WAC_FAULT_DIR", tmp.path())
                .env("MEMOWEAVE_WAC_FAULT_STAGE", mode)
                .output()
                .unwrap()
        };
        let exit = child(stage);
        assert_eq!(
            exit.status.code(),
            Some(93),
            "{}",
            String::from_utf8_lossy(&exit.stderr)
        );
        assert_eq!(
            tmp.path().join("stored-ack.aead").exists(),
            stage == "after_ack"
        );
        let before = spooled(tmp.path());
        let source = before.record.source.clone();
        let first_blob = {
            let (db, _) = open(tmp.path());
            committed_blob(&db, tmp.path())
        };
        for _ in 0..10 {
            let replay = child("replay");
            assert!(
                replay.status.success(),
                "{}",
                String::from_utf8_lossy(&replay.stderr)
            );
        }
        let (db, sources) = open(tmp.path());
        let replayed_blob = committed_blob(&db, tmp.path());
        assert_eq!(replayed_blob.metadata.blob_id, first_blob.metadata.blob_id);
        assert_eq!(replayed_blob.encrypted_sha256, first_blob.encrypted_sha256);
        original_bytes += replayed_blob.metadata.plaintext_bytes;
        encrypted_bytes += replayed_blob.encrypted_bytes;
        let raw = sources.raw_bytes(&source, &UseScope::LongTerm).unwrap();
        assert_eq!(STANDARD.encode(&raw), before.wav);
        assert_eq!(
            db.read_view()
                .query(
                    |c| c.query_row("SELECT count(*) FROM ing_sources", [], |r| r
                        .get::<_, u32>(0))
                )
                .unwrap(),
            1
        );
        let ack = profile(tmp.path())
            .protected_document(tmp.path().join("stored-ack.aead"), "wac-owned-stored-ack")
            .unwrap()
            .read()
            .unwrap()
            .unwrap();
        let ack: serde_json::Value = serde_json::from_slice(&ack).unwrap();
        assert_eq!(ack["stored"], true);
        assert_eq!(ack["processed"], false);
        assert_eq!(ack["source"], serde_json::to_value(source).unwrap());
        assert!(
            !std::fs::read(tmp.path().join("chunk-spool.aead"))
                .unwrap()
                .windows(4)
                .any(|w| w == b"RIFF")
        );
    }
    println!(
        "WAC_RECOVERY actual_native_own_process=true actual_process_deaths=2 independent_replay_processes=20 durable_dpapi=true source_count_per_case=1 raw_bytes_equal=true compressed_blob_identity_unchanged=true original_bytes={original_bytes} encrypted_bytes={encrypted_bytes} processed_false=true elapsed_ms={}",
        began.elapsed().as_millis()
    );
}
#[cfg(feature = "fault-injection")]
#[test]
#[ignore = "Actual native capture and real SQLite allocation-full; no host volume quota change"]
fn native_storage_full_never_acknowledges_new_chunk_and_keeps_old_source() {
    let tmp = tempfile::tempdir().unwrap();
    let captured = capture_owned(tmp.path());
    let (db, sources) = open(tmp.path());
    let raw = Zeroizing::new(STANDARD.decode(&captured.wav).unwrap());
    let prior = sources.accept(captured.record.clone(), &raw).unwrap();
    let before = db.memory_seq().unwrap();
    let second = capture_owned(tmp.path());
    let second_raw = Zeroizing::new(STANDARD.decode(&second.wav).unwrap());
    db.set_test_page_limit(None).unwrap();
    let mut next = second.record;
    // Force an actual SQL allocation while preserving a valid captured WAV.
    next.display_name = "isolated metadata allocation pressure ".repeat(200);
    let result = sources.accept(next, &second_raw);
    assert!(matches!(result, Err(IngestionError::Persistence(_))));
    assert_eq!(db.memory_seq().unwrap(), before);
    assert_eq!(
        *sources
            .raw_bytes(&prior.source, &UseScope::LongTerm)
            .unwrap(),
        *raw
    );
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM ing_sources", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        1
    );
    drop(sources);
    drop(db);
    let (_, sources) = open(tmp.path());
    assert_eq!(
        *sources
            .raw_bytes(&prior.source, &UseScope::LongTerm)
            .unwrap(),
        *raw
    );
    println!(
        "WAC_FULL actual_native=true sqlite_allocation_limit=true new_source_receipt=false original_source_reopen=true host_volume_full=false"
    );
}
