use memoweave_domain::*;
use memoweave_storage::*;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};
use uuid::Uuid;
fn key() -> ProfileKey {
    ProfileKey::from_bytes(Uuid::from_u128(42), [8; 32])
}
fn source(n: u64) -> SourceRef {
    SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: n,
    }
}

#[test]
fn one_blob_removal_is_idempotent_bounded_and_preserves_other_ciphertexts() {
    let tmp = tempfile::tempdir().unwrap();
    let store = BlobStore::new(tmp.path(), &key()).unwrap();
    let one = store
        .put(source(1), epoch(), "voice-enrollment", b"private sample A")
        .unwrap();
    let two = store
        .put(source(2), epoch(), "voice-enrollment", b"private sample B")
        .unwrap();
    let mut forged = one.clone();
    forged.relative_path = "../outside.mwb".into();
    assert!(store.remove(&forged).is_err());
    assert_eq!(store.get(&one).unwrap(), b"private sample A");
    store.remove(&one).unwrap();
    store.remove(&one).unwrap();
    assert!(!tmp.path().join(one.relative_path).exists());
    assert_eq!(store.get(&two).unwrap(), b"private sample B");
}
fn epoch() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}

#[test]
fn lossless_and_legacy_envelopes_reopen_with_exact_bytes() {
    let root = tempfile::tempdir().unwrap();
    let audio = b"authored wave payload for exact storage\0\0\0\0".repeat(4096);
    let legacy = BlobStore::new(root.path(), &key()).unwrap();
    let original = legacy.put_compressible(source(1), epoch(), "source", &audio).unwrap();
    let store = BlobStore::new(root.path(), &key()).unwrap().with_compressed_writes();
    let compressed = store.put_compressible(source(2), epoch(), "source", &audio).unwrap();
    let empty = store.put_compressible(source(3), epoch(), "source", &[]).unwrap();
    assert_eq!(original.metadata.plaintext_sha256, compressed.metadata.plaintext_sha256);
    assert_eq!(original.metadata.plaintext_bytes, compressed.metadata.plaintext_bytes);
    assert!(compressed.encrypted_bytes < original.encrypted_bytes / 4);
    assert_eq!(empty.encrypted_bytes, 96);
    assert_eq!(std::fs::read(root.path().join(&original.relative_path)).unwrap()[..8], b"MWBLB01\0"[..]);

    let cold = BlobStore::new(root.path(), &key()).unwrap();
    assert_eq!(cold.get(&original).unwrap(), audio);
    assert_eq!(cold.get(&compressed).unwrap(), audio);
    assert!(cold.get(&empty).unwrap().is_empty());
    let path = root.path().join(&compressed.relative_path);
    let stored = std::fs::read(&path).unwrap();
    assert_eq!(&stored[..8], b"MWBLB02\0");
    for offset in [6, 8, 20, 32, 80, stored.len() - 1] {
        let mut swapped = stored.clone();
        swapped[offset] ^= if offset == 6 { b'2' ^ b'1' } else { 1 };
        std::fs::write(&path, &swapped).unwrap();
        let mut changed = compressed.clone();
        changed.encrypted_sha256 = format!("{:x}", Sha256::digest(&swapped));
        assert!(cold.get(&changed).is_err(), "modified compressed envelope at {offset}");
    }
    std::fs::write(&path, &stored).unwrap();
    let mut metadata = compressed.clone();
    metadata.metadata.plaintext_bytes = 129 << 20;
    assert!(cold.get(&metadata).is_err());
    cold.remove(&compressed).unwrap();
    cold.remove(&compressed).unwrap();
    assert!(cold.get(&compressed).is_err());
    assert_eq!(cold.get(&original).unwrap(), audio);
}

#[test]
#[ignore = "uses recorded byte tails from the owned public WASAPI replay windows"]
fn actual_public_wasapi_buffers_round_trip_through_encrypted_compression() {
    let inputs = std::env::var_os("MEMOWEAVE_PUBLIC_WASAPI_CAPTURES").unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = BlobStore::new(root.path(), &key()).unwrap().with_compressed_writes();
    let mut sequence = 0;
    let mut original_bytes = 0;
    let mut compressed_bytes = 0;
    for directory in std::env::split_paths(&inputs) {
        let player: serde_json::Value = serde_json::from_slice(&std::fs::read(directory.join("player.json")).unwrap()).unwrap();
        assert_eq!(player["public_fixture"], true);
        let trace = std::fs::read_to_string(directory.join("process.log")).unwrap();
        let complete: serde_json::Value = serde_json::from_str(trace.lines().last().unwrap()).unwrap();
        assert_eq!(complete["kind"], "complete");
        assert_eq!(complete["scope"], "process");
        assert_eq!(complete["actual_wasapi"], true);
        assert_eq!(complete["ambient_audio_persisted"], false);
        let native = std::fs::read(directory.join("public-tail.f32")).unwrap();
        assert_eq!(native.len(), complete["tail_samples"].as_u64().unwrap() as usize * 4);
        let chunk_bytes = 8 * complete["sample_rate"].as_u64().unwrap() as usize
            * complete["channels"].as_u64().unwrap() as usize * 4;
        for part in native.chunks(chunk_bytes) {
            sequence += 1;
            let start = std::time::Instant::now();
            let packed = store.put_compressible(source(sequence), epoch(), "source", part).unwrap();
            let compressed_write = start.elapsed();
            let start = std::time::Instant::now();
            let raw = store.put(source(sequence), epoch(), "source", part).unwrap();
            let raw_write = start.elapsed();
            let start = std::time::Instant::now();
            assert_eq!(store.get(&packed).unwrap(), part);
            let compressed_read = start.elapsed();
            let start = std::time::Instant::now();
            assert_eq!(store.get(&raw).unwrap(), part);
            let raw_read = start.elapsed();
            assert_eq!(raw.metadata.plaintext_sha256, packed.metadata.plaintext_sha256);
            original_bytes += raw.encrypted_bytes;
            compressed_bytes += packed.encrypted_bytes;
            println!("PUBLIC_WASAPI_LOSSLESS {}", serde_json::json!({
                "chunk_sha256": packed.metadata.plaintext_sha256, "input_bytes": part.len(),
                "original_encrypted_bytes": raw.encrypted_bytes, "compressed_encrypted_bytes": packed.encrypted_bytes,
                "compressed_write_ms": compressed_write.as_secs_f64() * 1000.,
                "original_write_ms": raw_write.as_secs_f64() * 1000.,
                "compressed_read_ms": compressed_read.as_secs_f64() * 1000.,
                "original_read_ms": raw_read.as_secs_f64() * 1000.,
            }));
        }
    }
    assert!(sequence > 0);
    assert!(compressed_bytes < original_bytes);
    println!("PUBLIC_WASAPI_LOSSLESS_TOTAL chunks={sequence} original_encrypted_bytes={original_bytes} compressed_encrypted_bytes={compressed_bytes} exact_native_float_bytes=true");
}

#[test]
fn one_hundred_parallel_objects_have_independent_authenticated_envelopes() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Arc::new(BlobStore::new(tmp.path(), &key()).unwrap());
    let threads: Vec<_> = (0..100)
        .map(|n| {
            let store = store.clone();
            std::thread::spawn(move || {
                let body = format!("private source fixture {n} 预算核对");
                let receipt = store
                    .put(source(n), epoch(), "audio", body.as_bytes())
                    .unwrap();
                assert_eq!(store.get(&receipt).unwrap(), body.as_bytes());
                receipt
            })
        })
        .collect();
    let receipts: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let mut nonces = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for receipt in &receipts {
        ids.insert(receipt.metadata.blob_id);
        let bytes = std::fs::read(tmp.path().join(&receipt.relative_path)).unwrap();
        assert!(nonces.insert(bytes[8..20].to_vec()));
        assert!(nonces.insert(bytes[20..32].to_vec()));
        assert!(!bytes.windows(22).any(|v| v == b"private source fixture"));
    }
    assert_eq!(nonces.len(), 200);
    assert!(store.inspect_orphans(&ids).unwrap().is_empty());
}

#[test]
fn tampering_wrong_key_truncation_and_metadata_swaps_fail_authentication() {
    let tmp = tempfile::tempdir().unwrap();
    let store = BlobStore::new(tmp.path(), &key()).unwrap();
    let receipt = store
        .put(
            source(1),
            epoch(),
            "image",
            b"private immutable plaintext marker",
        )
        .unwrap();
    let path = tmp.path().join(&receipt.relative_path);
    let original = std::fs::read(&path).unwrap();
    for offset in [0, 8, 20, 32, 80, original.len() - 1] {
        let mut bytes = original.clone();
        bytes[offset] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        let mut forged = receipt.clone();
        forged.encrypted_sha256 = format!("{:x}", Sha256::digest(&bytes));
        assert!(store.get(&forged).is_err(), "tampered byte {offset}");
    }
    std::fs::write(&path, &original[..20]).unwrap();
    assert!(store.get(&receipt).is_err());
    std::fs::write(&path, &original).unwrap();
    let wrong = BlobStore::new(
        tmp.path(),
        &ProfileKey::from_bytes(Uuid::from_u128(42), [9; 32]),
    )
    .unwrap();
    assert!(wrong.get(&receipt).is_err());
    let mut changed = receipt.clone();
    changed.metadata.source.sequence += 1;
    assert!(store.get(&changed).is_err());
    let mut escaped = receipt.clone();
    escaped.relative_path = "../outside.mwb".into();
    assert!(store.get(&escaped).is_err());
    assert_eq!(
        store.get(&receipt).unwrap(),
        b"private immutable plaintext marker"
    );
}

#[test]
fn protected_journal_is_bound_to_profile_purpose_and_fresh_nonces() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("control.mwd");
    let doc = key()
        .protected_document(path.clone(), "POL-intents")
        .unwrap();
    assert!(doc.read().unwrap().is_none());
    let mut nonces = BTreeSet::new();
    for n in 0..100 {
        let text = format!("restricted journal update {n}");
        doc.write(text.as_bytes()).unwrap();
        assert_eq!(doc.read().unwrap().unwrap(), text.as_bytes());
        let raw = std::fs::read(&path).unwrap();
        assert!(nonces.insert(raw[8..20].to_vec()));
        assert!(!raw.windows(18).any(|x| x == b"restricted journal"));
    }
    assert!(
        key()
            .protected_document(path.clone(), "OTHER-purpose")
            .unwrap()
            .read()
            .is_err()
    );
    let mut raw = std::fs::read(&path).unwrap();
    let last = raw.len() - 1;
    raw[last] ^= 1;
    std::fs::write(&path, raw).unwrap();
    assert!(doc.read().is_err());
}

#[cfg(windows)]
#[test]
fn actual_user_dpapi_round_trip_wrong_profile_and_corruption() {
    let tmp = tempfile::tempdir().unwrap();
    let profile = Uuid::new_v4();
    let first = ProfileKey::load_or_create_dpapi(tmp.path(), profile).unwrap();
    let second = ProfileKey::load_or_create_dpapi(tmp.path(), profile).unwrap();
    assert_eq!(
        *first.derive("test").unwrap(),
        *second.derive("test").unwrap()
    );
    assert!(ProfileKey::load_or_create_dpapi(tmp.path(), Uuid::new_v4()).is_err());
    let path = tmp.path().join("profile-key.dpapi");
    std::fs::write(&path, b"corrupt key envelope").unwrap();
    assert!(ProfileKey::load_or_create_dpapi(tmp.path(), profile).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"corrupt key envelope");
}

#[cfg(feature = "fault-injection")]
#[test]
fn blob_crash_child() {
    let Ok(root) = std::env::var("MEMOWEAVE_BLOB_ROOT") else {
        return;
    };
    let store = BlobStore::new(root, &key()).unwrap();
    let _ = store
        .put(source(1), epoch(), "audio", &vec![11; 1 << 20])
        .unwrap();
}

#[cfg(feature = "fault-injection")]
#[test]
fn process_death_before_receipt_produces_only_identifiable_unreferenced_ciphertext() {
    for point in ["after_write", "before_rename", "after_rename"] {
        let tmp = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "blob_crash_child", "--nocapture"])
            .env("MEMOWEAVE_BLOB_ROOT", tmp.path())
            .env("MEMOWEAVE_BLOB_FAILPOINT", point)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(72),
            "{point}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let store = BlobStore::new(tmp.path(), &key()).unwrap();
        let orphans = store.inspect_orphans(&BTreeSet::new()).unwrap();
        assert_eq!(orphans.len(), 1, "{point}");
        assert_eq!(orphans[0].ends_with(".mwb"), point == "after_rename");
    }
}
