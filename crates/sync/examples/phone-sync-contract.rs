//! Explicit AND client contract endpoint. ACKs are authored test replies, never storage evidence.
use memoweave_domain::*;
use memoweave_policy::{DesiredState, ObservedState};
use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
use memoweave_sync::{device_trust::*, pairing::*, transport::*, *};
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    sync::Arc,
    time::{Duration, Instant},
};
fn mark() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "UTC".into(),
        uncertainty_ms: 1,
    }
}
struct Sample {
    manifest: SourceManifest,
    hash: String,
    receipt: RunId,
}
fn send(channel: &mut AuthenticatedChannel, session: RunId, primary: DeviceId, body: SyncBody) {
    channel
        .send(
            &SyncMessage {
                schema_version: 1,
                message_id: RunId::new(),
                session_id: session,
                device_id: primary,
                required_features: FEATURES.iter().map(|s| (*s).into()).collect(),
                body,
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
}
fn main() {
    let dir = std::path::PathBuf::from(
        std::env::args_os()
            .nth(1)
            .expect("private output directory"),
    );
    fs::create_dir_all(&dir).unwrap();
    let mut registry = MigrationRegistry::default();
    registry.register(migration()).unwrap();
    let mut key = [0; 32];
    OsRng.fill_bytes(&mut key);
    let storage = Storage::open(
        dir.join("contract.db"),
        DatabaseKey::from_bytes(key),
        &registry,
    )
    .unwrap();
    let writer = storage.module_writer("SYN").unwrap();
    let host = Arc::new(HostIdentity::load_or_create(&writer, &storage.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer, storage.read_view()).unwrap());
    let window = Arc::new(PairingWindow::new(Arc::new(|| true)));
    let endpoint = EnabledEndpoint::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        trust,
        window.clone(),
        Arc::new(|| true),
        Arc::new(|_, _| true),
    )
    .unwrap();
    let mut qr = serde_json::to_value(
        window
            .issue(
                endpoint.local_addr().unwrap().to_string(),
                host.certificate(),
            )
            .unwrap(),
    )
    .unwrap();
    qr["endpoint"] = format!("10.0.2.2:{}", endpoint.local_addr().unwrap().port()).into();
    fs::write(dir.join("qr.json"), serde_json::to_vec(&qr).unwrap()).unwrap();
    let primary = DeviceId::new();
    let primary_boot = BootId::new();
    let mut samples: BTreeMap<String, Sample> = BTreeMap::new();
    let mut bytes_received = 0;
    let mut purged_source = None;
    for round in 0..3 {
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut channel = loop {
            if let Ok(channel) = endpoint.accept() {
                break channel;
            }
            assert!(
                Instant::now() < deadline,
                "client contract connection missing"
            );
        };
        let hello = SyncMessage::decode(&channel.receive().unwrap()).unwrap();
        assert_eq!(hello.device_id, channel.device_id());
        let session = hello.session_id;
        assert!(matches!(hello.body, SyncBody::Hello { .. }));
        let probe = SyncMessage::decode(&channel.receive().unwrap()).unwrap();
        let SyncBody::ClockProbe {
            probe_id,
            sender_time,
            ..
        } = probe.body
        else {
            panic!("expected calibration before content")
        };
        send(
            &mut channel,
            session,
            primary,
            SyncBody::ClockReply {
                probe_id,
                sender_time,
                receiver_received: mark(),
                receiver_sent: mark(),
                receiver_boot: primary_boot,
                receiver_monotonic: None,
            },
        );
        let control = ControlVersion {
            version: if round == 0 { 2 } else { 3 },
            epochs: Epochs {
                policy: if round == 0 { 2 } else { 3 },
                deletion: if round == 0 { 1 } else { 2 },
            },
        };
        let purges = if round > 0 {
            let key = samples.keys().next().unwrap().clone();
            let sample = samples.get(&key).unwrap();
            purged_source = Some(sample.manifest.source.clone());
            vec![DevicePurge {
                operation_id: RunId::try_from(uuid::Uuid::from_bytes([61; 16])).unwrap(),
                scope: PurgeScope::AllArtifacts,
                sources: vec![sample.manifest.source.clone()],
            }]
        } else {
            vec![]
        };
        let source_id = format!("phone-microphone:{}", channel.device_id());
        send(
            &mut channel,
            session,
            primary,
            SyncBody::ControlSnapshot {
                control: control.clone(),
                sources: vec![SourceControl {
                    source_id,
                    desired: DesiredState::Paused,
                    active_until: None,
                }],
                purges,
            },
        );
        let applied = SyncMessage::decode(&channel.receive().unwrap()).unwrap();
        let SyncBody::ControlApplied {
            control: ack,
            positions,
            ..
        } = applied.body
        else {
            panic!("content before control acknowledgment")
        };
        assert_eq!(ack, control);
        assert!(
            positions
                .iter()
                .all(|p| p.observed != ObservedState::Active)
        );
        while let Ok(raw) = channel.receive() {
            let request = SyncMessage::decode(&raw).unwrap();
            assert_eq!(request.device_id, channel.device_id());
            let SyncBody::Manifest {
                manifest,
                known_storage_receipt,
            } = request.body
            else {
                panic!("expected manifest")
            };
            assert!(manifest.audio_layout.is_some());
            assert_ne!(purged_source.as_ref(), Some(&manifest.source));
            let hash = manifest.canonical_sha256().unwrap();
            let source = manifest.source.clone();
            let key = source.idempotency_key();
            if let Some(sample) = samples.get(&key) {
                assert_eq!(sample.hash, hash);
                let receipt = if known_storage_receipt == Some(sample.receipt) {
                    ReceiptKind::ProcessedAtMemorySeq {
                        storage_receipt: sample.receipt,
                        memory_seq: 42,
                    }
                } else {
                    ReceiptKind::StoredOnPrimary {
                        storage_receipt: sample.receipt,
                    }
                };
                send(
                    &mut channel,
                    session,
                    primary,
                    SyncBody::Receipt {
                        receipt: SourceReceipt {
                            source,
                            manifest_sha256: hash,
                            receipt,
                        },
                    },
                );
                continue;
            }
            assert_eq!(round, 0);
            let indices = (0..manifest.chunks.len() as u32).collect();
            send(
                &mut channel,
                session,
                primary,
                SyncBody::MissingChunks {
                    source: source.clone(),
                    manifest_sha256: hash.clone(),
                    indices,
                },
            );
            let mut audio = Vec::new();
            for index in 0..manifest.chunks.len() {
                let message = SyncMessage::decode(&channel.receive().unwrap()).unwrap();
                let SyncBody::Chunk {
                    index: got,
                    bytes,
                    sha256,
                    ..
                } = message.body
                else {
                    panic!("chunk descriptor missing")
                };
                assert_eq!(got as usize, index);
                let chunk = channel.receive().unwrap();
                assert_eq!(chunk.len(), bytes as usize);
                assert_eq!(format!("{:x}", Sha256::digest(&chunk)), sha256);
                audio.extend_from_slice(&chunk);
                bytes_received += chunk.len();
                if index + 1 < manifest.chunks.len() {
                    send(
                        &mut channel,
                        session,
                        primary,
                        SyncBody::MissingChunks {
                            source: source.clone(),
                            manifest_sha256: hash.clone(),
                            indices: ((index + 1) as u32..manifest.chunks.len() as u32).collect(),
                        },
                    );
                }
            }
            assert_eq!(
                format!("{:x}", Sha256::digest(&audio)),
                manifest.content_sha256
            );
            assert_eq!(&audio[..4], b"OggS");
            let receipt = RunId::new();
            samples.insert(
                key,
                Sample {
                    manifest: *manifest,
                    hash: hash.clone(),
                    receipt,
                },
            );
            send(
                &mut channel,
                session,
                primary,
                SyncBody::Receipt {
                    receipt: SourceReceipt {
                        source,
                        manifest_sha256: hash,
                        receipt: ReceiptKind::StoredOnPrimary {
                            storage_receipt: receipt,
                        },
                    },
                },
            );
        }
    }
    assert_eq!(samples.len(), 2);
    endpoint.disable();
    fs::remove_file(dir.join("qr.json")).unwrap();
    println!(
        "AND_CLIENT_CONTRACT tls_actual=true android_client_actual=true control_before_upload=true uploaded_sources=2 actual_ogg_bytes={bytes_received} deletion_before_resend=true known_receipt_query=true stored_processed_replies=authored_contract_fixtures primary_durability_claim=false"
    );
}
