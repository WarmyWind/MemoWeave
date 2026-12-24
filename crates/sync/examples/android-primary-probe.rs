//! Real production session + SQLCipher/Blob/ING test host. Parsing is deliberately paused.
use memoweave_domain::*;
use memoweave_ingestion::SourceStore;
use memoweave_policy::{DesiredState, UseScope};
use memoweave_storage::*;
use memoweave_sync::{
    device_trust::*, pairing::*, primary_session::*, transfers::TransferStore, transport::*,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    sync::Arc,
    time::{Duration, Instant},
};
fn main() {
    let folder =
        std::path::PathBuf::from(std::env::args_os().nth(1).expect("private probe directory"));
    fs::create_dir_all(&folder).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [26; 32]);
    let mut registry = MigrationRegistry::default();
    registry.register(migration()).unwrap();
    registry
        .register(memoweave_sync::transfers::migration())
        .unwrap();
    registry.register(memoweave_ingestion::migration()).unwrap();
    let db = Storage::open(
        folder.join("primary.db"),
        key.database_key().unwrap(),
        &registry,
    )
    .unwrap();
    let writer = db.module_writer("SYN").unwrap();
    let host = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
    let window = Arc::new(PairingWindow::new(Arc::new(|| true)));
    // Unconditional gates/approval are limited to this isolated public-fixture example, never registered by OPS.
    let endpoint = EnabledEndpoint::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        trust,
        window.clone(),
        Arc::new(|| true),
        Arc::new(|_, _| true),
    )
    .unwrap();
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(folder.join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    ));
    let transfers = Arc::new(TransferStore::new(
        writer,
        db.read_view(),
        sources.clone(),
        Arc::new(|_| true),
    ));
    let protocol = PrimarySession {
        device_id: DeviceId::new(),
        boot_id: BootId::new(),
        certificate_sha256: host.fingerprint(),
        transfers: transfers.clone(),
        work_view: None,
        timeline: None,
        mobile_companion: None,
        controls: Arc::new(|device| {
            Ok(PrimaryControls {
                retention_revision: 1,
                control: memoweave_sync::ControlVersion {
                    version: 2,
                    epochs: Epochs {
                        policy: 2,
                        deletion: 1,
                    },
                },
                sources: vec![memoweave_sync::SourceControl {
                    source_id: format!("phone-microphone:{device}"),
                    desired: DesiredState::Paused,
                    active_until: None,
                }],
                purges: vec![],
            })
        }),
    };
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
    fs::write(folder.join("qr.json"), serde_json::to_vec(&qr).unwrap()).unwrap();
    for round in 0..4 {
        let until = Instant::now() + Duration::from_secs(60);
        let channel = loop {
            if let Ok(channel) = endpoint.accept() {
                break channel;
            }
            assert!(Instant::now() < until, "Android primary connection missing")
        };
        // The final control-only connection ends immediately after the applied ACK.
        let result = protocol.serve(channel, if round == 3 { 0 } else { 128 });
        assert!(
            matches!(result, Ok(()) | Err(PrimarySessionError::Channel)),
            "{result:?}"
        );
    }
    let manifests = db
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT manifest_json,stored,processed_seq FROM syn_transfers",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ))
                },
            )
        })
        .unwrap();
    assert_eq!(manifests.len(), 2);
    let mut bytes = 0;
    for (raw, stored, processed) in manifests {
        let m: memoweave_sync::SourceManifest = serde_json::from_str(&raw).unwrap();
        assert!(stored);
        assert!(processed.is_none());
        let actual = sources.raw_bytes(&m.source, &UseScope::LongTerm).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(&actual)), m.content_sha256);
        bytes += actual.len();
        let source = sources.current(&m.source, &UseScope::LongTerm).unwrap();
        assert_eq!(source.time.occurred, m.time.occurred);
        assert!(source.time.received_at.utc > source.time.captured_at.utc);
    }
    let clock_count = db
        .read_view()
        .query(|c| {
            c.query_row("SELECT count(*) FROM syn_clock_samples", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(clock_count, 1);
    println!(
        "SYN_ANDROID_PRIMARY actual_android_client=true actual_tls=true production_primary_session=true actual_sqlcipher_ing_blob=true sources=2 durable_ogg_bytes={bytes} clock_samples=1 late_original_dates_preserved=true parsing_paused=true processed_ack=0 authored_durable_ack=false"
    );
}
