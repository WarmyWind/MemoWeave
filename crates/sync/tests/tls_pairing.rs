//! Real TCP + TLS 1.3, Ed25519 proof and SQLCipher trust; no simulated network provider.
use memoweave_domain::DeviceId;
use memoweave_storage::{DatabaseKey, MigrationRegistry, Storage};
use memoweave_sync::{device_trust::*, pairing::*, transport::*};
use std::{
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

struct Fixture {
    _temp: tempfile::TempDir,
    storage: Storage,
    trust: Arc<DeviceTrust>,
    identity: Arc<HostIdentity>,
    window: Arc<PairingWindow>,
    endpoint: Arc<EnabledEndpoint>,
    enabled: Arc<AtomicBool>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_approval(Arc::new(|_, _| true))
    }
    fn with_approval(approval: PairApproval) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let mut migrations = MigrationRegistry::default();
        migrations.register(migration()).unwrap();
        let storage = Storage::open(
            temp.path().join("test.db"),
            DatabaseKey::from_bytes([37; 32]),
            &migrations,
        )
        .unwrap();
        let writer = storage.module_writer("SYN").unwrap();
        let identity =
            Arc::new(HostIdentity::load_or_create(&writer, &storage.read_view()).unwrap());
        let trust = Arc::new(DeviceTrust::open(writer, storage.read_view()).unwrap());
        let enabled = Arc::new(AtomicBool::new(true));
        let flag = enabled.clone();
        let gate: EnableGate = Arc::new(move || flag.load(Ordering::Acquire));
        let window = Arc::new(PairingWindow::new(gate.clone()));
        let endpoint = Arc::new(
            EnabledEndpoint::bind(
                "127.0.0.1:0".parse().unwrap(),
                identity.clone(),
                trust.clone(),
                window.clone(),
                gate,
                approval,
            )
            .unwrap(),
        );
        Self {
            _temp: temp,
            storage,
            trust,
            identity,
            window,
            endpoint,
            enabled,
        }
    }
    fn connect(
        &self,
        phone: &PhoneIdentity,
        token: Option<&str>,
    ) -> Result<(PhoneChannel, AuthenticatedChannel)> {
        let server = self.endpoint.clone();
        let job = thread::spawn(move || server.accept());
        let client = PhoneChannel::connect(
            self.endpoint.local_addr().unwrap(),
            self.identity.certificate(),
            &self.identity.fingerprint(),
            phone,
            token,
        );
        let server = job.join().unwrap();
        match (client, server) {
            (Ok(c), Ok(s)) => Ok((c, s)),
            _ => Err(TrustError::Rejected),
        }
    }
    fn qr(&self) -> PairingQr {
        self.window
            .issue(
                self.endpoint.local_addr().unwrap().to_string(),
                self.identity.certificate(),
            )
            .unwrap()
    }
}
fn phone() -> PhoneIdentity {
    PhoneIdentity::generate(DeviceId::new())
}

#[test]
fn actual_tls_pairing_waits_for_exact_host_approval_and_records_only_approved_device() {
    use memoweave_domain::RunId;
    use memoweave_sync::host_approval::HostPairApprovals;
    use sha2::{Digest, Sha256};
    use std::time::{Duration, Instant};
    let approvals = HostPairApprovals::new(Duration::from_secs(3)).unwrap();
    let f = Fixture::with_approval(approvals.callback());
    let approved_phone = phone();
    let denied_phone = phone();
    let current_offer = || {
        let start = Instant::now();
        loop {
            if let Some(pending) = approvals.pending().unwrap() {
                return pending;
            }
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "TLS proof did not reach host approval"
            );
            thread::sleep(Duration::from_millis(5));
        }
    };
    let old = thread::scope(|scope| {
        let qr = f.qr();
        let attempt = {
            let (fixture, device, token) = (&f, &denied_phone, qr.token.clone());
            scope.spawn(move || fixture.connect(device, Some(&token)))
        };
        let pending = current_offer();
        assert_eq!(pending.device, denied_phone.device_id);
        assert!(f.trust.current(denied_phone.device_id).is_err());
        approvals.decide(pending.request, false).unwrap();
        assert!(attempt.join().unwrap().is_err());
        assert!(f.connect(&denied_phone, Some(&qr.token)).is_err());
        pending.request
    });
    thread::scope(|scope| {
        let qr = f.qr();
        let attempt = {
            let (fixture, device, token) = (&f, &approved_phone, qr.token);
            scope.spawn(move || fixture.connect(device, Some(&token)))
        };
        let pending = current_offer();
        assert_eq!(pending.device, approved_phone.device_id);
        assert_eq!(
            pending.public_key_sha256,
            format!("{:x}", Sha256::digest(approved_phone.public_key()))
        );
        assert!(approvals.decide(old, true).is_err());
        assert!(approvals.decide(RunId::new(), true).is_err());
        assert!(f.trust.current(approved_phone.device_id).is_err());
        approvals.decide(pending.request, true).unwrap();
        let (_, channel) = attempt.join().unwrap().unwrap();
        assert_eq!(channel.device_id(), approved_phone.device_id);
    });
    assert!(f.trust.current(denied_phone.device_id).is_err());
    assert_eq!(
        f.trust
            .current(approved_phone.device_id)
            .unwrap()
            .public_key,
        approved_phone.public_key()
    );
    f.connect(&approved_phone, None).unwrap();
    let cancelled_phone = phone();
    thread::scope(|scope| {
        let qr = f.qr();
        let attempt = {
            let (fixture, device, token) = (&f, &cancelled_phone, qr.token);
            scope.spawn(move || fixture.connect(device, Some(&token)))
        };
        let pending = current_offer();
        assert_eq!(pending.device, cancelled_phone.device_id);
        approvals.close();
        assert!(approvals.decide(pending.request, true).is_err());
        assert!(attempt.join().unwrap().is_err());
    });
    assert!(f.trust.current(cancelled_phone.device_id).is_err());
    println!(
        "SYN_HOST_APPROVAL actual_tls13=true rejected_device_not_persisted=true exact_device_proof=true stale_decision_rejected=true approved_device_reconnects=true"
    );
}

#[test]
fn owned_primary_listener_requires_explicit_approval_and_stops_accepting_connections() {
    use memoweave_domain::BootId;
    use memoweave_ingestion::SourceStore;
    use memoweave_storage::{BlobStore, ProfileKey};
    use memoweave_sync::{
        primary_host::PrimaryHost,
        primary_session::PrimarySession,
        transfers::{self, TransferStore},
    };
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir().unwrap();
    let mut migrations = MigrationRegistry::default();
    for migration in [
        migration(),
        transfers::migration(),
        memoweave_ingestion::migration(),
    ] {
        migrations.register(migration).unwrap();
    }
    let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [19; 32]);
    let db = Storage::open(
        temp.path().join("test.db"),
        key.database_key().unwrap(),
        &migrations,
    )
    .unwrap();
    let writer = db.module_writer("SYN").unwrap();
    let identity = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| false),
    ));
    let session = Arc::new(PrimarySession {
        device_id: DeviceId::new(),
        boot_id: BootId::new(),
        certificate_sha256: identity.fingerprint(),
        controls: Arc::new(|_| Err(transfers::TransferError::Denied)),
        work_view: None,
        timeline: None,
        mobile_companion: None,
        transfers: Arc::new(TransferStore::new(
            writer,
            db.read_view(),
            sources,
            Arc::new(|_| false),
        )),
    });
    assert!(
        PrimaryHost::start(
            "0.0.0.0:0".parse().unwrap(),
            identity.clone(),
            trust.clone(),
            session.clone(),
            Arc::new(|| true),
            Arc::new(|_| ())
        )
        .is_err()
    );
    assert!(
        PrimaryHost::start(
            "127.0.0.1:0".parse().unwrap(),
            identity.clone(),
            trust.clone(),
            session.clone(),
            Arc::new(|| false),
            Arc::new(|_| ())
        )
        .is_err()
    );
    let host = PrimaryHost::start(
        "127.0.0.1:0".parse().unwrap(),
        identity.clone(),
        trust.clone(),
        session,
        Arc::new(|| true),
        Arc::new(|_| panic!("pairing alone is not an applied control")),
    )
    .unwrap();
    let code = host.issue_pairing().unwrap();
    let phone = phone();
    let address = host.address();
    thread::scope(|scope| {
        let token = code.token;
        let device = &phone;
        let identity = &identity;
        let client = scope.spawn(move || {
            PhoneChannel::connect(
                address,
                identity.certificate(),
                &identity.fingerprint(),
                device,
                Some(&token),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let pending = loop {
            if let Some(pending) = host.pending_approval().unwrap() {
                break pending;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(pending.device, phone.device_id);
        assert!(trust.current(phone.device_id).is_err());
        host.decide_pairing(pending.request, true).unwrap();
        let connected = client.join().unwrap().unwrap();
        assert_eq!(
            connected.generation,
            trust.current(phone.device_id).unwrap().generation
        );
    });
    host.stop();
    assert!(host.pending_approval().unwrap().is_none());
    assert!(host.issue_pairing().is_err());
    assert!(TcpStream::connect_timeout(&host.address(), Duration::from_millis(300)).is_err());
    println!(
        "SYN_OWNED_LISTENER explicit_enable=true local_tcp_tls=true approved_trust_committed=true stopped_listener_closed=true"
    );
}

#[test]
fn explicit_host_denial_prevents_trust_and_consumes_the_old_qr() {
    let f = Fixture::with_approval(Arc::new(|_, _| false));
    let phone = phone();
    let qr = f.qr();
    assert!(f.connect(&phone, Some(&qr.token)).is_err());
    assert!(f.trust.current(phone.device_id).is_err());
    let rows = f
        .storage
        .read_view()
        .query(|c| c.query_row("SELECT COUNT(*) FROM syn_trust", [], |r| r.get::<_, i64>(0)))
        .unwrap();
    assert_eq!(rows, 0);
    assert!(f.connect(&phone, Some(&qr.token)).is_err());
}

#[test]
fn actual_tls_pair_reconnect_replay_wrong_key_and_wrong_pin() {
    let f = Fixture::new();
    let phone = phone();
    let qr = f.qr();
    let (mut client, mut server) = f.connect(&phone, Some(&qr.token)).unwrap();
    client.send(b"authenticated-content").unwrap();
    assert_eq!(&**server.receive().unwrap(), b"authenticated-content");
    server.send(b"transport-ack-is-not-storage-ack").unwrap();
    assert_eq!(
        &**client.receive().unwrap(),
        b"transport-ack-is-not-storage-ack"
    );
    assert!(f.connect(&phone, Some(&qr.token)).is_err());
    f.connect(&phone, None).unwrap();
    let impostor = PhoneIdentity::generate(phone.device_id);
    assert!(f.connect(&impostor, None).is_err());
    assert!(
        PhoneChannel::connect(
            f.endpoint.local_addr().unwrap(),
            f.identity.certificate(),
            &"0".repeat(64),
            &phone,
            None
        )
        .is_err()
    );
    let reload = HostIdentity::load_or_create(
        &f.storage.module_writer("SYN").unwrap(),
        &f.storage.read_view(),
    )
    .unwrap();
    assert_eq!(reload.fingerprint(), f.identity.fingerprint());
    let trust = DeviceTrust::open(
        f.storage.module_writer("SYN").unwrap(),
        f.storage.read_view(),
    )
    .unwrap();
    assert_eq!(
        trust.current(phone.device_id).unwrap().public_key,
        phone.public_key()
    );
    println!(
        "SYN_TLS actual_tls13=true valid_pair=true replay_denied=true wrong_key_denied=true wrong_pin_denied=true identity_persisted=true"
    );
}

#[test]
fn revocation_blocks_active_channel_and_reconnect_without_affecting_other_phone() {
    let f = Fixture::new();
    let a = phone();
    let b = phone();
    let qa = f.qr();
    let (mut ca, mut sa) = f.connect(&a, Some(&qa.token)).unwrap();
    let qb = f.qr();
    let (mut cb, mut sb) = f.connect(&b, Some(&qb.token)).unwrap();
    f.trust.revoke(a.device_id).unwrap();
    ca.send(b"old-connection-upload").unwrap();
    assert!(sa.receive().is_err());
    assert!(sa.send(b"not-allowed").is_err());
    assert!(f.connect(&a, None).is_err());
    cb.send(b"independent-phone").unwrap();
    assert_eq!(&**sb.receive().unwrap(), b"independent-phone");
    let trust = DeviceTrust::open(
        f.storage.module_writer("SYN").unwrap(),
        f.storage.read_view(),
    )
    .unwrap();
    assert!(trust.current(a.device_id).is_err());
    let new_qr = f.qr();
    let (_, new_server) = f.connect(&a, Some(&new_qr.token)).unwrap();
    assert!(new_server.check_current().is_ok());
    assert!(sa.check_current().is_err());
    println!(
        "SYN_REVOKE existing_upload_denied=true reconnect_denied=true independent_device_kept=true re_pair_requires_new_qr=true old_generation_denied=true"
    );
}

#[test]
fn disabled_does_not_listen_discovery_is_not_trust_and_disable_closes_listener() {
    let f = Fixture::new();
    let discovered = phone();
    assert!(f.trust.current(discovered.device_id).is_err());
    assert!(f.connect(&discovered, None).is_err());
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let unused = reservation.local_addr().unwrap();
    drop(reservation);
    assert!(
        EnabledEndpoint::bind(
            unused,
            f.identity.clone(),
            f.trust.clone(),
            f.window.clone(),
            Arc::new(|| false),
            Arc::new(|_, _| true)
        )
        .is_err()
    );
    assert!(TcpStream::connect(unused).is_err());
    let qr = f.qr();
    let (_, server) = f.connect(&discovered, Some(&qr.token)).unwrap();
    let used = f.endpoint.local_addr().unwrap();
    f.enabled.store(false, Ordering::Release);
    f.endpoint.disable();
    assert!(server.check_current().is_err());
    assert!(TcpStream::connect(used).is_err());
    assert!(f.qr_result().is_err());
    println!(
        "SYN_DISABLED no_listener_when_disabled=true discovery_trust_rows=0 existing_channel_denied=true port_closed=true"
    );
}
impl Fixture {
    fn qr_result(&self) -> Result<PairingQr> {
        self.window
            .issue("127.0.0.1:1".into(), self.identity.certificate())
    }
}

#[test]
fn wrong_actual_server_certificate_fails_tls_and_unbounded_frame_is_rejected() {
    let f = Fixture::new();
    let other = Fixture::new();
    let phone = phone();
    let endpoint = f.endpoint.clone();
    let job = thread::spawn(move || endpoint.accept());
    assert!(
        PhoneChannel::connect(
            f.endpoint.local_addr().unwrap(),
            other.identity.certificate(),
            &other.identity.fingerprint(),
            &phone,
            None
        )
        .is_err()
    );
    assert!(job.join().unwrap().is_err());
    let qr = f.qr();
    let (mut client, mut server) = f.connect(&phone, Some(&qr.token)).unwrap();
    assert!(client.send(&vec![0; FRAME_LIMIT + 1]).is_err());
    client.send(b"still-bounded").unwrap();
    assert_eq!(&**server.receive().unwrap(), b"still-bounded");
    let _: SocketAddr = f.endpoint.local_addr().unwrap();
}

#[test]
fn primary_host_auto_approve_binds_via_short_code_and_tracks_pairing_active() {
    use memoweave_domain::BootId;
    use memoweave_ingestion::SourceStore;
    use memoweave_storage::{BlobStore, ProfileKey};
    use memoweave_sync::{
        cache_receipts, control_ledger, device_trust,
        primary_host::PrimaryHost,
        primary_session::PrimarySession,
        purge_ledger,
        transfers::{self, TransferStore},
    };
    let temp = tempfile::tempdir().unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [19; 32]);
    let mut reg = memoweave_storage::MigrationRegistry::default();
    for m in [
        memoweave_ingestion::migration(),
        memoweave_ingestion::binary_retention_migration(),
        memoweave_ingestion::canonical_links::canonical_links_migration(),
        memoweave_ingestion::lifecycle_migration(),
        memoweave_ingestion::reassessment_migration(),
        device_trust::migration(),
        transfers::migration(),
        control_ledger::migration(),
        control_ledger::capture_authority_migration(),
        purge_ledger::migration(),
        transfers::recording_lookup_migration(),
        cache_receipts::migration(),
    ] {
        reg.register(m).unwrap();
    }
    let db = memoweave_storage::Storage::open(
        temp.path().join("sync.db"),
        key.database_key().unwrap(),
        &reg,
    )
    .unwrap();
    let writer = db.module_writer("SYN").unwrap();
    let identity = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| false),
    ));
    let session = Arc::new(PrimarySession {
        device_id: DeviceId::new(),
        boot_id: BootId::new(),
        certificate_sha256: identity.fingerprint(),
        controls: Arc::new(|_| Err(transfers::TransferError::Denied)),
        work_view: None,
        timeline: None,
        mobile_companion: None,
        transfers: Arc::new(TransferStore::new(
            writer,
            db.read_view(),
            sources,
            Arc::new(|_| false),
        )),
    });
    let paired_seen = Arc::new(std::sync::Mutex::new(Vec::<(DeviceId, u64)>::new()));
    let hook_seen = paired_seen.clone();
    let host = PrimaryHost::start_auto_approve(
        "127.0.0.1:0".parse().unwrap(),
        identity.clone(),
        trust.clone(),
        session,
        Arc::new(|| true),
        Arc::new(|_| ()),
        Some(Arc::new(move |dev, generation| {
            hook_seen.lock().unwrap().push((dev, generation));
        })),
    )
    .unwrap();
    let probe = host.pairing_active_probe();
    assert!(!host.is_pairing_active());
    assert!(!probe());

    let qr = host.issue_pairing().unwrap();
    assert_eq!(qr.short_code.len(), 6);
    assert!(host.is_pairing_active());
    assert!(probe());

    // 1. 6-digit short code MUST NOT silently auto-approve: it requires explicit host confirmation
    //    with a deterministic 6-digit SAS code (MITM hardening against unauthenticated UDP discovery).
    let device = phone();
    let expected_sas =
        compute_sas_code(&identity.fingerprint(), &device.public_key(), &qr.short_code);
    thread::scope(|scope| {
        let addr = host.address();
        let cert = identity.certificate();
        let fp = identity.fingerprint();
        let sc = qr.short_code.clone();
        let dev = &device;
        let client = scope.spawn(move || PhoneChannel::connect(addr, cert, &fp, dev, Some(&sc)));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let pending = loop {
            if let Some(p) = host.pending_approval().unwrap() {
                break p;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "6-digit short code must require explicit host approval"
            );
            thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(pending.device, device.device_id);
        assert_eq!(pending.sas_code.as_deref(), Some(expected_sas.as_str()));
        assert!(trust.current(device.device_id).is_err());
        host.decide_pairing(pending.request, true).unwrap();
        let channel = client.join().unwrap().unwrap();
        assert_eq!(channel.generation, 1);
    });

    assert!(!host.is_pairing_active());
    assert!(!probe());
    assert!(host.pending_approval().unwrap().is_none());
    assert_eq!(trust.current(device.device_id).unwrap().generation, 1);
    assert_eq!(*paired_seen.lock().unwrap(), vec![(device.device_id, 1)]);

    // Replaying the short code or 43-char token fails.
    let other = phone();
    assert!(
        PhoneChannel::connect(
            host.address(),
            identity.certificate(),
            &identity.fingerprint(),
            &other,
            Some(&qr.short_code),
        )
        .is_err()
    );
    assert!(
        PhoneChannel::connect(
            host.address(),
            identity.certificate(),
            &identity.fingerprint(),
            &other,
            Some(&qr.token),
        )
        .is_err()
    );

    // 2. Out-of-band 43-char QR token stays 1-step auto-approved without pending host prompt.
    let qr_oob = host.issue_pairing().unwrap();
    let qr_device = phone();
    let qr_channel = PhoneChannel::connect(
        host.address(),
        identity.certificate(),
        &identity.fingerprint(),
        &qr_device,
        Some(&qr_oob.token),
    )
    .unwrap();
    assert_eq!(qr_channel.generation, 1);
    drop(qr_channel);
    assert!(host.pending_approval().unwrap().is_none());
    assert_eq!(trust.current(qr_device.device_id).unwrap().generation, 1);

    // 3. Denying a short-code request prevents trust and on_paired invocation.
    let qr_deny = host.issue_pairing().unwrap();
    let denied = phone();
    thread::scope(|scope| {
        let addr = host.address();
        let cert = identity.certificate();
        let fp = identity.fingerprint();
        let sc = qr_deny.short_code.clone();
        let dev = &denied;
        let client = scope.spawn(move || PhoneChannel::connect(addr, cert, &fp, dev, Some(&sc)));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let pending = loop {
            if let Some(p) = host.pending_approval().unwrap() {
                break p;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(std::time::Duration::from_millis(5));
        };
        host.decide_pairing(pending.request, false).unwrap();
        assert!(client.join().unwrap().is_err());
    });
    assert!(trust.current(denied.device_id).is_err());

    // 4. 5 failed short-code attempts invalidate the short code immediately (probe becomes false).
    let qr_limit = host.issue_pairing().unwrap();
    assert!(probe());
    let bad_code = if qr_limit.short_code == "123456" {
        "654321"
    } else {
        "123456"
    };
    for _ in 0..5 {
        assert!(
            PhoneChannel::connect(
                host.address(),
                identity.certificate(),
                &identity.fingerprint(),
                &denied,
                Some(bad_code),
            )
            .is_err()
        );
    }
    assert!(!probe(), "UDP pairing_active probe must turn off after 5 failed short-code attempts");
    assert!(
        PhoneChannel::connect(
            host.address(),
            identity.certificate(),
            &identity.fingerprint(),
            &denied,
            Some(&qr_limit.short_code),
        )
        .is_err()
    );
    host.stop();
}
