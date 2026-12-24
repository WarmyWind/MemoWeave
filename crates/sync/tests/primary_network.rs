//! Actual loopback TCP/TLS faults; authored payload bytes measure transport, not speech quality.
use memoweave_domain::*;
use memoweave_ingestion::SourceStore;
use memoweave_policy::{DesiredState, ObservedState, UseScope};
use memoweave_storage::*;
use memoweave_sync::{
    device_trust::*, pairing::*, primary_session::*, transfers::TransferStore, transport::*, *,
};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
fn now() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "UTC".into(),
        uncertainty_ms: 1,
    }
}
fn send(client: &mut PhoneChannel, device: DeviceId, session: RunId, body: SyncBody) {
    client
        .send(
            &SyncMessage {
                schema_version: 1,
                message_id: RunId::new(),
                session_id: session,
                device_id: device,
                required_features: FEATURES.iter().map(|s| (*s).into()).collect(),
                body,
            }
            .encode()
            .unwrap(),
        )
        .unwrap()
}
fn receive(client: &mut PhoneChannel) -> SyncBody {
    SyncMessage::decode(&client.receive().unwrap())
        .unwrap()
        .body
}
fn handshake(
    client: &mut PhoneChannel,
    device: DeviceId,
    boot: BootId,
    origin: Instant,
    session: RunId,
    before_ack: impl FnOnce(),
) {
    send(
        client,
        device,
        session,
        SyncBody::Hello {
            identity: DeviceIdentity {
                device_id: device,
                role: DeviceRole::Phone,
                certificate_sha256: "a".repeat(64),
            },
            boot_id: boot,
            control: ControlVersion {
                version: 1,
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            },
        },
    );
    send(
        client,
        device,
        session,
        SyncBody::ClockProbe {
            probe_id: RunId::new(),
            sender_time: now(),
            sender_boot: boot,
        },
    );
    assert!(matches!(receive(client), SyncBody::ClockReply { .. }));
    let SyncBody::ClockProbe {
        probe_id,
        sender_time,
        ..
    } = receive(client)
    else {
        panic!("primary clock probe missing")
    };
    let received = now();
    send(
        client,
        device,
        session,
        SyncBody::ClockReply {
            probe_id,
            sender_time,
            receiver_received: received,
            receiver_sent: now(),
            receiver_boot: boot,
            receiver_monotonic: Some(MonotonicStamp {
                device_id: device,
                boot_id: boot,
                elapsed_ms: origin.elapsed().as_millis() as u64,
            }),
        },
    );
    let SyncBody::ControlSnapshot {
        control,
        sources,
        purges,
    } = receive(client)
    else {
        panic!("control snapshot missing")
    };
    assert!(purges.is_empty());
    before_ack();
    send(
        client,
        device,
        session,
        SyncBody::ControlApplied {
            control,
            boot_id: boot,
            positions: sources
                .into_iter()
                .map(|s| StopPosition {
                    source_id: s.source_id,
                    observed: ObservedState::Stopped,
                    stopped_at: Some(MonotonicStamp {
                        device_id: device,
                        boot_id: boot,
                        elapsed_ms: origin.elapsed().as_millis() as u64,
                    }),
                    last_source: None,
                })
                .collect(),
            purge_receipts: vec![],
        },
    );
}
#[test]
fn thousand_actual_tls_connections_resume_after_dropped_frames_and_unread_durable_acks() {
    let dir = tempfile::tempdir().unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([43; 16]), [88; 32]);
    let mut migrations = MigrationRegistry::default();
    migrations.register(migration()).unwrap();
    migrations
        .register(memoweave_sync::transfers::migration())
        .unwrap();
    migrations
        .register(memoweave_ingestion::migration())
        .unwrap();
    let db = Storage::open(
        dir.path().join("primary.db"),
        key.database_key().unwrap(),
        &migrations,
    )
    .unwrap();
    let writer = db.module_writer("SYN").unwrap();
    let host = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
    let phones = [
        PhoneIdentity::generate(DeviceId::new()),
        PhoneIdentity::generate(DeviceId::new()),
    ];
    let window = Arc::new(PairingWindow::new(Arc::new(|| true)));
    let endpoint = Arc::new(
        EnabledEndpoint::bind(
            "127.0.0.1:0".parse().unwrap(),
            host.clone(),
            trust,
            window.clone(),
            Arc::new(|| true),
            Arc::new(|_, _| true),
        )
        .unwrap(),
    );
    for phone in &phones {
        let qr = window
            .issue(
                endpoint.local_addr().unwrap().to_string(),
                host.certificate(),
            )
            .unwrap();
        let listener = endpoint.clone();
        let server = std::thread::spawn(move || listener.accept().unwrap());
        let client = PhoneChannel::connect(
            endpoint.local_addr().unwrap(),
            host.certificate(),
            &host.fingerprint(),
            phone,
            Some(&qr.token),
        )
        .unwrap();
        drop((client, server.join().unwrap()));
    }
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    ));
    let transfers = Arc::new(TransferStore::new(
        writer,
        db.read_view(),
        sources.clone(),
        Arc::new(|_| true),
    ));
    let control_version = Arc::new(AtomicU64::new(2));
    let shared_version = control_version.clone();
    let protocol = PrimarySession {
        device_id: DeviceId::new(),
        boot_id: BootId::new(),
        certificate_sha256: host.fingerprint(),
        transfers: transfers.clone(),
        work_view: None,
        timeline: None,
        mobile_companion: None,
        controls: Arc::new(move |device| {
            Ok(PrimaryControls {
                retention_revision: 1,
                control: ControlVersion {
                    version: shared_version.load(Ordering::Acquire),
                    epochs: Epochs {
                        policy: 2,
                        deletion: 1,
                    },
                },
                sources: vec![SourceControl {
                    source_id: format!("phone-microphone:{device}"),
                    desired: DesiredState::Paused,
                    active_until: None,
                }],
                purges: vec![],
            })
        }),
    };
    let listener = endpoint.clone();
    let server = std::thread::spawn(move || {
        let mut ended = 0;
        let observed = std::cell::Cell::new(0);
        for _ in 0..1001 {
            let deadline = Instant::now() + Duration::from_secs(15);
            let channel = loop {
                match listener.accept() {
                    Ok(c) => break c,
                    Err(_) => {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            };
            let authenticated = channel.device_id();
            let generation = channel.trust_generation();
            let result = protocol.serve_observed(channel, 100, |ack| {
                assert_eq!(ack.device, authenticated);
                assert_eq!(ack.trust_generation, generation);
                assert_eq!(ack.control.version, 2);
                assert!(ack.purge_receipts.is_empty());
                assert_eq!(ack.positions.len(), 1);
                let position = &ack.positions[0];
                assert_eq!(
                    position.source_id,
                    format!("phone-microphone:{authenticated}")
                );
                assert_eq!(position.observed, ObservedState::Stopped);
                assert_eq!(
                    position.stopped_at.as_ref().unwrap().boot_id,
                    ack.phone_boot
                );
                observed.set(observed.get() + 1);
            });
            assert!(
                matches!(result, Ok(()) | Err(PrimarySessionError::Channel)),
                "{result:?}"
            );
            ended += 1;
        }
        (ended, observed.get())
    });
    let streams = [StreamId::new(), StreamId::new()];
    let boots = [BootId::new(), BootId::new()];
    let origin = Instant::now();
    let bytes = (0..CHUNK_BYTES as usize * 2 + 29)
        .map(|i| (i % 239) as u8)
        .collect::<Vec<_>>();
    let manifests = (0..100)
        .map(|i| {
            let time = now();
            SourceManifest {
                source: SourceRef {
                    device_id: phones[i % 2].device_id,
                    stream_id: streams[i % 2],
                    sequence: (i / 2 + 1) as u64,
                },
                kind: SourceKind::Microphone,
                time: TemporalContext {
                    occurred: OccurrenceTime::Known { at: time.clone() },
                    captured_at: time.clone(),
                    received_at: time.clone(),
                    recorded_at: time,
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
                total_bytes: bytes.len() as u64,
                content_sha256: format!("{:x}", Sha256::digest(&bytes)),
                chunks: bytes
                    .chunks(CHUNK_BYTES as usize)
                    .enumerate()
                    .map(|(i, c)| ChunkDigest {
                        index: i as u32,
                        bytes: c.len() as u32,
                        sha256: format!("{:x}", Sha256::digest(c)),
                    })
                    .collect(),
                audio_layout: Some(AudioLayout {
                    sample_rate: 16000,
                    input_start: 0,
                    input_end: 320000,
                    core_start: 0,
                    core_end: 320000,
                    quality: AudioQuality::Normal,
                }),
            }
        })
        .collect::<Vec<_>>();
    let mut observed = std::collections::BTreeMap::new();
    let mut dropped_after_manifest = 0;
    let mut unread_chunk_responses = 0;
    let started = Instant::now();
    for round in 0..1000 {
        let i = (round * 37) % 100;
        let m = &manifests[i];
        let phone = &phones[i % 2];
        let mut channel = PhoneChannel::connect(
            endpoint.local_addr().unwrap(),
            host.certificate(),
            &host.fingerprint(),
            phone,
            None,
        )
        .unwrap();
        let session = RunId::new();
        handshake(
            &mut channel,
            phone.device_id,
            boots[i % 2],
            origin,
            session,
            || {},
        );
        send(
            &mut channel,
            phone.device_id,
            session,
            SyncBody::Manifest {
                manifest: Box::new(m.clone()),
                known_storage_receipt: None,
            },
        );
        if round < 100 {
            dropped_after_manifest += 1;
            drop(channel);
            continue;
        }
        match receive(&mut channel) {
            SyncBody::Receipt { receipt } => {
                let value = serde_json::to_value(&receipt).unwrap();
                if let Some(old) = observed.insert(m.source.idempotency_key(), value.clone()) {
                    assert_eq!(old, value)
                }
            }
            SyncBody::MissingChunks { indices, .. } => {
                for index in indices {
                    let chunk = &m.chunks[index as usize];
                    send(
                        &mut channel,
                        phone.device_id,
                        session,
                        SyncBody::Chunk {
                            source: m.source.clone(),
                            manifest_sha256: m.canonical_sha256().unwrap(),
                            index,
                            bytes: chunk.bytes,
                            sha256: chunk.sha256.clone(),
                        },
                    );
                    channel
                        .send(
                            bytes
                                .chunks(CHUNK_BYTES as usize)
                                .nth(index as usize)
                                .unwrap(),
                        )
                        .unwrap();
                    if round < 200 {
                        unread_chunk_responses += 1;
                        break;
                    }
                    let response = receive(&mut channel);
                    if let SyncBody::Receipt { receipt } = response {
                        let value = serde_json::to_value(&receipt).unwrap();
                        if let Some(old) =
                            observed.insert(m.source.idempotency_key(), value.clone())
                        {
                            assert_eq!(old, value)
                        }
                    }
                }
            }
            _ => panic!("unexpected durable response"),
        }
    }
    let mut stale = PhoneChannel::connect(
        endpoint.local_addr().unwrap(),
        host.certificate(),
        &host.fingerprint(),
        &phones[0],
        None,
    )
    .unwrap();
    handshake(
        &mut stale,
        phones[0].device_id,
        boots[0],
        origin,
        RunId::new(),
        || {
            control_version.store(3, Ordering::Release);
        },
    );
    assert!(
        matches!(receive(&mut stale),SyncBody::ControlSnapshot{control,..} if control.version==3)
    );
    drop(stale);
    assert_eq!(server.join().unwrap(), (1001, 1000));
    assert_eq!(observed.len(), 100);
    assert_eq!(dropped_after_manifest, 100);
    assert_eq!(unread_chunk_responses, 100);
    for m in &manifests {
        assert_eq!(
            sources.raw_bytes(&m.source, &UseScope::LongTerm).unwrap(),
            bytes
        );
        assert!(
            transfers
                .position(
                    m.source.device_id,
                    &m.source,
                    &m.canonical_sha256().unwrap()
                )
                .unwrap()
                .processed
                .is_none()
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
    println!(
        "SYN_TLS_FAULT actual_tcp_tls_sessions=1001 observed_phone_controls=1000 stale_control_ack_ignored=1 dropped_manifest_responses=100 unread_chunk_responses=100 primary_sources=100 device_count=2 duplicates=0 parsing_paused_processed_ack=0 verified_bytes={} elapsed_ms={}",
        100 * bytes.len(),
        started.elapsed().as_millis()
    );
}
