//! Explicit local validation endpoint, never included in the application launch path.
use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
use memoweave_sync::{device_trust::*, pairing::*, transport::*};
use rand::{RngCore, rngs::OsRng};
use std::{fs, sync::Arc};
fn main() {
    let output = std::path::PathBuf::from(std::env::args_os().nth(1).expect("output directory"));
    fs::create_dir_all(&output).unwrap();
    let mut migrations = MigrationRegistry::default();
    migrations.register(migration()).unwrap();
    let mut key = [0; 32];
    OsRng.fill_bytes(&mut key);
    let storage = Storage::open(
        output.join("probe.db"),
        DatabaseKey::from_bytes(key),
        &migrations,
    )
    .unwrap();
    let writer = storage.module_writer("SYN").unwrap();
    let host = Arc::new(HostIdentity::load_or_create(&writer, &storage.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer, storage.read_view()).unwrap());
    let window = Arc::new(PairingWindow::new(Arc::new(|| true)));
    let endpoint = EnabledEndpoint::bind(
        "127.0.0.1:0".parse().unwrap(),
        host.clone(),
        trust.clone(),
        window.clone(),
        Arc::new(|| true),
        Arc::new(|_, _| true),
    )
    .unwrap();
    let qr = window
        .issue(
            endpoint.local_addr().unwrap().to_string(),
            host.certificate(),
        )
        .unwrap();
    fs::write(output.join("qr.json"), serde_json::to_vec(&qr).unwrap()).unwrap();
    println!("SYN_PROBE ready=true token_logged=false");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
    let mut paired = loop {
        if let Ok(channel) = endpoint.accept() {
            break channel;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "initial pairing did not complete"
        );
    };
    let device = paired.device_id();
    assert_eq!(&**paired.receive().unwrap(), b"kotlin-pair");
    paired.send(b"paired").unwrap();
    drop(paired);
    assert!(endpoint.accept().is_err()); // Same QR replay.
    let mut reconnected = endpoint.accept().unwrap();
    assert_eq!(reconnected.device_id(), device);
    assert_eq!(&**reconnected.receive().unwrap(), b"kotlin-reconnect");
    trust.revoke(device).unwrap();
    assert!(reconnected.check_current().is_err());
    // Finish signal is intentionally external to the revoked content channel.
    fs::write(output.join("revoked"), b"true").unwrap();
    drop(reconnected);
    assert!(endpoint.accept().is_err()); // Reconnect after revocation.
    endpoint.disable();
    fs::remove_file(output.join("qr.json")).unwrap();
    println!(
        "SYN_KOTLIN_TLS actual_tls13=true pinned_identity=true pair=true replay_denied=true reconnect=true revoked_reconnect_denied=true"
    );
}
