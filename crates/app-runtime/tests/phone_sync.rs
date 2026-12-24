#![cfg(windows)]
//! Default Root and real pinned TLS. The phone is the Rust protocol client.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_policy::{DesiredState, ObservedState};
use memoweave_sync::{pairing::PairingQr, transport::*, *};
use std::{
    net::TcpStream,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "http://tauri.localhost/",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        },
    )
}

fn settings(view: DesktopView) -> PhoneSyncSettings {
    let DesktopView::PhoneSyncSettings { settings } = view else {
        panic!("phone settings")
    };
    settings
}

fn observe(root: &DesktopRoot, ready: impl Fn(&PhoneSyncSettings) -> bool) -> PhoneSyncSettings {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let view = settings(ask(root, DesktopAction::GetPhoneSyncSettings {}).unwrap());
        if ready(&view) {
            return view;
        }
        assert!(Instant::now() < deadline, "expected settings condition");
        thread::sleep(Duration::from_millis(10));
    }
}

fn open(path: &Path) -> Arc<DesktopRoot> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match DesktopRoot::open(path, None) {
            Ok(root) => return root,
            Err(e) if e.code == "profile_already_open" && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("{}", e.code),
        }
    }
}

fn start(root: &DesktopRoot) -> PhoneSyncSettings {
    settings(
        ask(
            root,
            DesktopAction::StartPhoneSync {
                address: "127.0.0.1:0".into(),
            },
        )
        .unwrap(),
    )
}

fn code(root: &DesktopRoot) -> PairingQr {
    let DesktopView::PhonePairCode { pairing } =
        ask(root, DesktopAction::CreatePhonePairCode {}).unwrap()
    else {
        panic!("pairing grant")
    };
    let grant: PairingQr = serde_json::from_str(&pairing.code).unwrap();
    assert_eq!(pairing.short_code, grant.short_code);
    assert_eq!(pairing.short_code.len(), 6);
    assert!(!format!("{pairing:?}").contains(&grant.token));
    assert!(!format!("{pairing:?}").contains(&grant.short_code));
    grant
}

fn connect(
    grant: &PairingQr,
    phone: &PhoneIdentity,
    token: Option<&str>,
) -> Result<PhoneChannel, memoweave_sync::device_trust::TrustError> {
    PhoneChannel::connect(
        grant.endpoint.parse().unwrap(),
        &URL_SAFE_NO_PAD.decode(&grant.certificate_der).unwrap(),
        &grant.certificate_sha256,
        phone,
        token,
    )
}

fn pair(
    root: &DesktopRoot,
    grant: PairingQr,
    id: DeviceId,
    approved: bool,
) -> (Arc<PhoneIdentity>, PairingQr) {
    let phone = Arc::new(PhoneIdentity::generate(id));
    if approved {
        let _channel = connect(&grant, &phone, Some(&grant.token)).unwrap();
        observe(root, |s| s.devices.iter().any(|d| d.device == id));
    } else {
        assert!(connect(&grant, &phone, Some("000000")).is_err());
    }
    (phone, grant)
}

fn apply_phone_control(
    client: &mut PhoneChannel,
    phone: DeviceId,
    boot: BootId,
    expected: DesiredState,
) -> ControlVersion {
    control_session(client, phone, boot, expected).0
}

fn send_phone(client: &mut PhoneChannel, phone: DeviceId, session: RunId, body: SyncBody) {
    client
        .send(
            &SyncMessage {
                schema_version: 1,
                message_id: RunId::new(),
                session_id: session,
                device_id: phone,
                required_features: vec![],
                body,
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
}

fn control_session(
    client: &mut PhoneChannel,
    phone: DeviceId,
    boot: BootId,
    expected: DesiredState,
) -> (ControlVersion, RunId) {
    let (control, session) = start_control_session(client, phone, boot, expected);
    acknowledge_control(
        client,
        phone,
        boot,
        session,
        control.clone(),
        if expected == DesiredState::Stopped {
            ObservedState::Stopped
        } else {
            ObservedState::Paused
        },
    );
    (control, session)
}

fn start_control_session(
    client: &mut PhoneChannel,
    phone: DeviceId,
    boot: BootId,
    expected: DesiredState,
) -> (ControlVersion, RunId) {
    let session = RunId::new();
    let send = |client: &mut PhoneChannel, body| send_phone(client, phone, session, body);
    send(
        client,
        SyncBody::Hello {
            identity: DeviceIdentity {
                device_id: phone,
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
        SyncBody::ClockProbe {
            probe_id: RunId::new(),
            sender_time: TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "UTC".into(),
                uncertainty_ms: 1,
            },
            sender_boot: boot,
        },
    );
    assert!(matches!(
        SyncMessage::decode(&client.receive().unwrap())
            .unwrap()
            .body,
        SyncBody::ClockReply { .. }
    ));
    let SyncBody::ControlSnapshot {
        control,
        sources,
        purges,
    } = SyncMessage::decode(&client.receive().unwrap())
        .unwrap()
        .body
    else {
        panic!("control snapshot must precede data")
    };
    assert!(purges.is_empty());
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].desired, expected);
    assert_eq!(sources[0].source_id, format!("phone-microphone:{phone}"));
    assert_eq!(
        sources[0].active_until.is_some(),
        expected == DesiredState::Active
    );
    (control, session)
}

fn acknowledge_control(
    client: &mut PhoneChannel,
    phone: DeviceId,
    boot: BootId,
    session: RunId,
    control: ControlVersion,
    observed: ObservedState,
) {
    send_phone(
        client,
        phone,
        session,
        SyncBody::ControlApplied {
            control,
            boot_id: boot,
            purge_receipts: vec![],
            positions: vec![StopPosition {
                source_id: format!("phone-microphone:{phone}"),
                observed,
                stopped_at: matches!(observed, ObservedState::Stopped | ObservedState::Paused)
                    .then_some(MonotonicStamp {
                        device_id: phone,
                        boot_id: boot,
                        elapsed_ms: 1,
                    }),
                last_source: None,
            }],
        },
    );
}

#[test]
fn global_stop_waits_for_exact_trusted_phone_cohort_and_current_operation() {
    let tmp = tempfile::tempdir().unwrap();
    let root = open(&tmp.path().join("profile"));
    start(&root);
    let first = DeviceId::new();
    let second = DeviceId::new();
    let boot = BootId::new();
    let (a, qa) = pair(&root, code(&root), first, true);
    let (b, qb) = pair(&root, code(&root), second, true);
    let global = || {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global control")
        };
        control
    };
    let phone = |control: GlobalControlStatus| {
        control
            .endpoints
            .into_iter()
            .find(|endpoint| endpoint.id == "phone-capture")
            .unwrap()
    };
    let await_state = |id, state: &str| {
        observe(&root, |view| {
            view.devices.iter().any(|device| {
                device.device == id
                    && device
                        .latest_control
                        .as_ref()
                        .is_some_and(|value| value.matches_current && value.observed == state)
            })
        });
    };
    let mut late = connect(&qa, &a, None).unwrap();
    let (old, late_session) = start_control_session(&mut late, first, boot, DesiredState::Paused);
    let stopped_at = Instant::now();
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let response_ms = stopped_at.elapsed().as_millis();
    assert!(response_ms < 2000);
    assert!(!phone(global()).confirmed);
    acknowledge_control(
        &mut late,
        first,
        boot,
        late_session,
        old.clone(),
        ObservedState::Paused,
    );
    let SyncBody::ControlSnapshot { control, .. } = phone_reply(&mut late) else {
        panic!("new stop snapshot")
    };
    assert!(control.version > old.version);
    assert!(late.receive().is_err());
    assert!(!phone(global()).confirmed);

    let mut first_channel = connect(&qa, &a, None).unwrap();
    let (stop_version, session) =
        start_control_session(&mut first_channel, first, boot, DesiredState::Stopped);
    acknowledge_control(
        &mut first_channel,
        first,
        boot,
        session,
        stop_version,
        ObservedState::Unavailable,
    );
    await_state(first, "unavailable");
    assert!(!phone(global()).confirmed);
    drop(first_channel);

    let mut first_channel = connect(&qa, &a, None).unwrap();
    let first_stop = apply_phone_control(&mut first_channel, first, boot, DesiredState::Stopped);
    await_state(first, "stopped");
    let pending = phone(global());
    assert!(!pending.confirmed && pending.capture_stopped.is_none());
    drop(first_channel);

    let mut second_channel = connect(&qb, &b, None).unwrap();
    apply_phone_control(&mut second_channel, second, boot, DesiredState::Stopped);
    await_state(second, "stopped");
    let complete = phone(global());
    assert!(
        complete.confirmed
            && complete.capture_stopped == Some(true)
            && complete.last_sequence.is_none()
    );
    drop(second_channel);

    let deadline = Instant::now() + Duration::from_secs(6);
    let version = loop {
        let snapshot = global();
        if snapshot.local_confirmed && snapshot.persistence == "saved" {
            break snapshot.version;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    };
    ask(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: version,
        },
    )
    .unwrap();
    while global().blocked {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    assert!(!phone(global()).confirmed);
    let generation = observe(&root, |_| true)
        .devices
        .into_iter()
        .find(|device| device.device == second)
        .unwrap()
        .generation;
    ask(
        &root,
        DesktopAction::RevokePhonePairing {
            device: second,
            expected_generation: generation,
        },
    )
    .unwrap();
    assert!(connect(&qb, &b, None).is_err());
    let mut first_channel = connect(&qa, &a, None).unwrap();
    let second_stop = apply_phone_control(&mut first_channel, first, boot, DesiredState::Stopped);
    assert!(second_stop.version > first_stop.version);
    await_state(first, "stopped");
    assert!(
        !phone(global()).confirmed,
        "revocation must not remove an unconfirmed stop target"
    );
    println!(
        "POL_PHONE_STOP real_tls=true actual_android=false enrolled_devices=2 late_ack_discarded=1 unavailable_unconfirmed=1 offline_unconfirmed=1 revoked_unconfirmed=1 exact_group_confirmed=true response_ms={response_ms}"
    );
}

#[test]
fn capture_only_resume_preserves_only_acknowledged_phone_authority() {
    let tmp = tempfile::tempdir().unwrap();
    let root = open(&tmp.path().join("profile"));
    start(&root);
    let a_id = DeviceId::new();
    let b_id = DeviceId::new();
    let boot = BootId::new();
    let (a, qa) = pair(&root, code(&root), a_id, true);
    let (b, qb) = pair(&root, code(&root), b_id, true);
    let policy = root.profile().policy();
    let revision = || policy.snapshot().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: revision(),
        },
    )
    .unwrap();
    let read_devices = || observe(&root, |_| true).devices;
    for device in read_devices() {
        ask(
            &root,
            DesktopAction::GrantPhoneCapture {
                device: device.device,
                expected_generation: device.generation,
                expected_policy: revision(),
                minutes: 60,
                persistent: None,
            },
        )
        .unwrap();
    }
    let authorized = read_devices()
        .into_iter()
        .find(|item| item.device == a_id)
        .unwrap()
        .capture_until
        .unwrap()
        .utc;
    let grants = policy.snapshot().unwrap().grants;
    let capture = |action| {
        let DesktopView::CaptureControl { control } = ask(&root, action).unwrap() else {
            panic!("capture control")
        };
        control
    };
    let phone = |control: CaptureControlStatus| {
        control
            .endpoints
            .into_iter()
            .find(|endpoint| endpoint.id == "phone-capture")
            .unwrap()
    };
    let pause = capture(DesktopAction::PauseAllCapture {});
    assert!(pause.local_confirmed && pause.paused && !pause.blocked_by_emergency);
    let pending = phone(pause.clone());
    assert!(pending.included && pending.input_stopped.is_none());

    let mut a_channel = connect(&qa, &a, None).unwrap();
    let applied = apply_phone_control(&mut a_channel, a_id, boot, DesiredState::Paused);
    observe(&root, |view| {
        view.devices.iter().any(|device| {
            device.device == a_id
                && device
                    .latest_control
                    .as_ref()
                    .is_some_and(|value| value.version == applied.version && value.matches_current)
        })
    });
    assert!(
        phone(capture(DesktopAction::GetCaptureControl {}))
            .input_stopped
            .is_none()
    );
    drop(a_channel);
    let resumed = capture(DesktopAction::ResumePausedCapture {
        expected_version: pause.version,
    });
    assert!(!resumed.paused);
    let devices = read_devices();
    assert_eq!(
        devices
            .iter()
            .find(|device| device.device == a_id)
            .unwrap()
            .capture_until
            .as_ref()
            .unwrap()
            .utc,
        authorized
    );
    assert!(
        devices
            .iter()
            .find(|device| device.device == b_id)
            .unwrap()
            .capture_until
            .is_none()
    );
    assert_eq!(policy.snapshot().unwrap().grants, grants);

    let mut a_channel = connect(&qa, &a, None).unwrap();
    apply_phone_control(&mut a_channel, a_id, boot, DesiredState::Active);
    drop(a_channel);
    let mut b_channel = connect(&qb, &b, None).unwrap();
    apply_phone_control(&mut b_channel, b_id, boot, DesiredState::Paused);
    drop(b_channel);
    capture(DesktopAction::PauseAllCapture {});
    let mut a_channel = connect(&qa, &a, None).unwrap();
    let applied = apply_phone_control(&mut a_channel, a_id, boot, DesiredState::Paused);
    observe(&root, |view| {
        view.devices.iter().any(|device| {
            device.device == a_id
                && device
                    .latest_control
                    .as_ref()
                    .is_some_and(|value| value.version == applied.version && value.matches_current)
        })
    });
    let confirmed = phone(capture(DesktopAction::GetCaptureControl {}));
    assert!(
        confirmed.included
            && confirmed.input_stopped == Some(true)
            && confirmed.cleanup_finished == Some(true)
    );
    println!(
        "POL_PHONE_PAUSE real_tls=true actual_android=false targeted_initially=2 offline_unknown=1 confirmed_before_resume=1 restored_same_deadline=1 offline_reactivated=0 policy_grants_unchanged=true exact_single_target_confirmed=true"
    );
}

#[derive(serde::Deserialize)]
struct PublicClip {
    audio_file: String,
    ogg_sha256: String,
    samples: u64,
}

fn phone_reply(client: &mut PhoneChannel) -> SyncBody {
    SyncMessage::decode(&client.receive().unwrap())
        .unwrap()
        .body
}

fn offer(
    client: &mut PhoneChannel,
    session: RunId,
    manifest: &SourceManifest,
    stored: Option<RunId>,
) -> SyncBody {
    send_phone(
        client,
        manifest.source.device_id,
        session,
        SyncBody::Manifest {
            manifest: Box::new(manifest.clone()),
            known_storage_receipt: stored,
        },
    );
    phone_reply(client)
}

fn send_clip(
    client: &mut PhoneChannel,
    session: RunId,
    manifest: &SourceManifest,
    raw: &[u8],
    drop_ack: bool,
) -> Option<RunId> {
    let hash = manifest.canonical_sha256().unwrap();
    let mut response = offer(client, session, manifest, None);
    let mut sent = std::collections::BTreeSet::new();
    loop {
        match response {
            SyncBody::Receipt { receipt } => {
                assert_eq!(receipt.source, manifest.source);
                assert_eq!(receipt.manifest_sha256, hash);
                let ReceiptKind::StoredOnPrimary { storage_receipt } = receipt.receipt else {
                    panic!("stored receipt")
                };
                return Some(storage_receipt);
            }
            SyncBody::MissingChunks {
                source,
                manifest_sha256,
                indices,
            } => {
                assert_eq!(
                    (source, manifest_sha256),
                    (manifest.source.clone(), hash.clone())
                );
                let index = *indices.last().unwrap();
                assert!(sent.insert(index));
                let digest = &manifest.chunks[index as usize];
                send_phone(
                    client,
                    manifest.source.device_id,
                    session,
                    SyncBody::Chunk {
                        source: manifest.source.clone(),
                        manifest_sha256: hash.clone(),
                        index,
                        bytes: digest.bytes,
                        sha256: digest.sha256.clone(),
                    },
                );
                let offset = index as usize * CHUNK_BYTES as usize;
                client
                    .send(&raw[offset..offset + digest.bytes as usize])
                    .unwrap();
                if drop_ack && sent.len() == manifest.chunks.len() {
                    return None;
                }
                response = phone_reply(client);
            }
            _ => panic!("expected missing chunks or stored receipt"),
        }
    }
}

#[test]
#[ignore = "actual public Ogg, local signed decoder/VAD/ASR, SQLCipher and default Root over pinned TLS"]
fn actual_phone_audio_persists_then_processes_twenty_public_ogg_sources() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let clips = std::env::var_os("MEMOWEAVE_PHONE_AUDIO_FIXTURES")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| workspace.join(".local/1118-phone-public-ogg"));
    let files: Vec<PublicClip> =
        serde_json::from_slice(&std::fs::read(clips.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(files.len(), 20);
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let decoder = Arc::new(
        memoweave_ingestion::importers::ImportWorkerClient::open(&workspace, python.clone())
            .unwrap(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let profile = tmp.path().join("profile");
    let root =
        DesktopRoot::open_with_import_runtime(&profile, None, Some(decoder.clone())).unwrap();
    let device = DeviceId::new();
    let boot = BootId::new();
    let stream = StreamId::new();
    start(&root);
    let (phone, mut grant) = pair(&root, code(&root), device, true);
    let epoch = || root.profile().policy().snapshot().unwrap().epochs.policy;
    let generation = observe(&root, |view| !view.devices.is_empty()).devices[0].generation;
    let allow = || {
        ask(
            &root,
            DesktopAction::GrantPhoneCapture {
                device,
                expected_generation: generation,
                expected_policy: epoch(),
                minutes: 60,
                persistent: None,
            },
        )
    };
    assert_eq!(allow().unwrap_err().code, "phone_memory_required");
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(),
        },
    )
    .unwrap();

    let mut client = connect(&grant, &phone, None).unwrap();
    let (unauthorized, session) = control_session(&mut client, device, boot, DesiredState::Paused);
    let mut sources = Vec::new();
    let now = chrono::Utc::now();
    for (index, file) in files.iter().enumerate() {
        let raw = std::fs::read(clips.join(&file.audio_file)).unwrap();
        assert_eq!(fingerprint(&raw), file.ogg_sha256);
        let at = TimeMark {
            utc: now - chrono::Duration::minutes((index + 1) as i64),
            original_timezone: "UTC".into(),
            uncertainty_ms: 1,
        };
        let manifest = SourceManifest {
            source: SourceRef {
                device_id: device,
                stream_id: stream,
                sequence: (index + 1) as u64,
            },
            kind: SourceKind::Microphone,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at.clone() },
                captured_at: at.clone(),
                received_at: at.clone(),
                recorded_at: at,
                valid: None,
                monotonic: Some(MonotonicStamp {
                    device_id: device,
                    boot_id: boot,
                    elapsed_ms: (index + 1) as u64 * 60_000,
                }),
            },
            use_scope: memoweave_policy::UseScope::LongTerm,
            control: unauthorized.clone(),
            mime_type: "audio/ogg".into(),
            total_bytes: raw.len() as u64,
            content_sha256: file.ogg_sha256.clone(),
            chunks: raw
                .chunks(CHUNK_BYTES as usize)
                .enumerate()
                .map(|(index, part)| ChunkDigest {
                    index: index as u32,
                    bytes: part.len() as u32,
                    sha256: fingerprint(part),
                })
                .collect(),
            audio_layout: Some(AudioLayout {
                sample_rate: 16_000,
                input_start: 0,
                input_end: file.samples,
                core_start: 320,
                core_end: file.samples - 320,
                quality: AudioQuality::Normal,
            }),
        };
        sources.push((manifest, raw));
    }
    send_phone(
        &mut client,
        device,
        session,
        SyncBody::Manifest {
            manifest: Box::new(sources[0].0.clone()),
            known_storage_receipt: None,
        },
    );
    assert!(client.receive().is_err());
    assert_eq!(observe(&root, |_| true).devices[0].stored_sources, 0);
    allow().unwrap();
    let mut client = connect(&grant, &phone, None).unwrap();
    let first_capture = control_session(&mut client, device, boot, DesiredState::Active).0;
    observe(&root, |view| {
        view.devices[0]
            .latest_control
            .as_ref()
            .is_some_and(|receipt| {
                receipt.version == first_capture.version && receipt.matches_current
            })
    });
    drop(client);
    ask(
        &root,
        DesktopAction::PausePhoneCapture {
            device,
            expected_generation: generation,
        },
    )
    .unwrap();
    for (manifest, _) in &mut sources {
        manifest.control = first_capture.clone();
    }

    let before_upload = Instant::now();
    let mut client = connect(&grant, &phone, None).unwrap();
    let (_, session) = control_session(&mut client, device, boot, DesiredState::Paused);
    assert!(send_clip(&mut client, session, &sources[0].0, &sources[0].1, true).is_none());
    drop(client);
    observe(&root, |view| view.devices[0].stored_sources == 1);
    let mut client = connect(&grant, &phone, None).unwrap();
    let (_, session) = control_session(&mut client, device, boot, DesiredState::Paused);
    let mut receipts = std::collections::BTreeMap::new();
    for (manifest, raw) in sources.iter().rev() {
        let id = send_clip(&mut client, session, manifest, raw, false).unwrap();
        assert!(receipts.insert(manifest.source.sequence, id).is_none());
    }
    assert_eq!(
        receipts
            .values()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        20
    );
    let before_recognition = observe(&root, |view| view.devices[0].stored_sources == 20);
    assert_eq!(before_recognition.devices[0].processed_sources, 0);
    let upload_ms = before_upload.elapsed().as_millis();
    drop(client);
    drop(root);

    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(decoder)).unwrap();
    let restarted = start(&root);
    assert_eq!(restarted.devices[0].stored_sources, 20);
    assert_eq!(restarted.devices[0].processed_sources, 0);
    grant.endpoint = restarted.listener.unwrap();
    let recognition_started = Instant::now();
    root.configure_import_speech(&workspace, python).unwrap();
    loop {
        let view = observe(&root, |_| true);
        let processed = view.devices[0].processed_sources;
        if processed == 20 {
            break;
        }
        assert!(
            recognition_started.elapsed() < Duration::from_secs(240),
            "processed {processed} of 20 sources"
        );
        thread::sleep(Duration::from_millis(250));
    }
    let recognition_ms = recognition_started.elapsed().as_millis();
    let mut client = connect(&grant, &phone, None).unwrap();
    let (_, session) = control_session(&mut client, device, boot, DesiredState::Paused);
    let storage = root.profile().storage();
    let source_store = memoweave_ingestion::SourceStore::new(
        storage.module_writer("ING").unwrap(),
        storage.read_view(),
        Arc::new(root.profile().blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let mut units = 0usize;
    let mut indexed = 0i64;
    for (manifest, raw) in &sources {
        let id = receipts[&manifest.source.sequence];
        let SyncBody::Receipt { receipt } = offer(&mut client, session, manifest, Some(id)) else {
            panic!("processed receipt")
        };
        let ReceiptKind::ProcessedAtMemorySeq {
            storage_receipt,
            memory_seq,
        } = receipt.receipt
        else {
            panic!("committed processing position")
        };
        assert_eq!(storage_receipt, id);
        assert_eq!(
            receipt.manifest_sha256,
            manifest.canonical_sha256().unwrap()
        );
        assert!(memory_seq > 0 && memory_seq <= storage.memory_seq().unwrap());
        let record = source_store
            .current(&manifest.source, &manifest.use_scope)
            .unwrap();
        assert_eq!(
            record.processing,
            memoweave_ingestion::ProcessingState::Understood
        );
        assert_eq!(record.content_sha256, manifest.content_sha256);
        assert_eq!(
            source_store
                .display_raw_bytes(&manifest.source, &manifest.use_scope)
                .unwrap(),
            *raw
        );
        assert_eq!(record.time.captured_at.utc, manifest.time.captured_at.utc);
        let view = source_store
            .view(&manifest.source, &manifest.use_scope)
            .unwrap();
        assert!(view.gaps.is_empty());
        let core = manifest.audio_layout.as_ref().unwrap();
        for unit in &view.units {
            assert!(
                matches!(unit.audio_range, Some(memoweave_ingestion::EvidenceLocator::Audio {start_sample, end_sample, ..}) if start_sample >= core.core_start && end_sample <= core.core_end)
            );
        }
        units += view.units.len();
        indexed += storage
            .read_view()
            .query(|db| {
                db.query_row(
                    "SELECT count(*) FROM ret_search_documents WHERE source_key=?1",
                    [manifest.source.idempotency_key()],
                    |r| r.get::<_, i64>(0),
                )
            })
            .unwrap();
    }
    assert!(units >= 20 && indexed >= 20);
    let bytes: usize = sources.iter().map(|(_, raw)| raw.len()).sum();
    println!(
        "SYN_DEFAULT_ROOT_AUDIO actual_tls=true actual_android=false actual_local_decoder_vad_asr=true sources=20 saved=20 pre_model_processed=0 processed=20 invalid_capture_rejected=1 dropped_receipts_recovered=1 distinct_sources=20 bytes={bytes} recognized_units={units} indexed_documents={indexed} upload_ms={upload_ms} recognition_ms={recognition_ms}"
    );
}

#[test]
fn default_root_pairs_persists_control_versions_and_revokes_actual_connections() {
    let tmp = tempfile::tempdir().unwrap();
    let profile = tmp.path().join("profile");
    let root = open(&profile);
    let initial_policy =
        serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap();
    assert!(observe(&root, |_| true).listener.is_none());
    assert!(ask(&root, DesktopAction::CreatePhonePairCode {}).is_err());
    assert!(
        ask(
            &root,
            DesktopAction::StartPhoneSync {
                address: "0.0.0.0:0".into()
            }
        )
        .is_err()
    );
    let initial = start(&root);
    assert!(initial.can_pair);
    let (rejected, used) = pair(&root, code(&root), DeviceId::new(), false);
    assert!(connect(&used, &rejected, None).is_err());
    assert!(observe(&root, |_| true).devices.is_empty());

    let phone_id = DeviceId::new();
    let boot = BootId::new();
    let (phone, mut grant) = pair(&root, code(&root), phone_id, true);
    assert!(connect(&grant, &rejected, Some(&grant.token)).is_err());
    let mut channel = connect(&grant, &phone, None).unwrap();
    let initial_version = apply_phone_control(&mut channel, phone_id, boot, DesiredState::Paused);
    let active = observe(&root, |s| {
        s.devices
            .first()
            .is_some_and(|d| d.latest_control.is_some())
    });
    assert!(
        active.devices[0]
            .latest_control
            .as_ref()
            .unwrap()
            .matches_current
    );
    assert_eq!(
        active.devices[0].latest_control.as_ref().unwrap().observed,
        "paused"
    );

    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    assert!(ask(&root, DesktopAction::CreatePhonePairCode {}).is_err());
    assert!(
        !observe(&root, |_| true).devices[0]
            .latest_control
            .as_ref()
            .unwrap()
            .matches_current
    );
    let mut stopped_channel = connect(&grant, &phone, None).unwrap();
    let stop_version =
        apply_phone_control(&mut stopped_channel, phone_id, boot, DesiredState::Stopped);
    assert!(stop_version.version > initial_version.version);
    let observed = observe(&root, |s| {
        s.devices[0]
            .latest_control
            .as_ref()
            .is_some_and(|o| o.matches_current && o.observed == "stopped")
    });
    assert_eq!(
        observed.devices[0].latest_control.as_ref().unwrap().version,
        stop_version.version
    );

    // Both actual sockets are blocked awaiting frames. Closing the listener also
    // interrupts both protocol readers rather than waiting for socket timeouts.
    let started = Instant::now();
    assert!(
        settings(ask(&root, DesktopAction::StopPhoneSync {}).unwrap())
            .listener
            .is_none()
    );
    let close_ms = started.elapsed().as_millis();
    assert!(close_ms < 2000, "listener close {close_ms} ms");
    assert!(channel.receive().is_err() && stopped_channel.receive().is_err());
    assert!(TcpStream::connect(grant.endpoint.parse::<std::net::SocketAddr>().unwrap()).is_err());
    drop(root);

    let root = open(&profile);
    let previous = observe(&root, |_| true);
    assert!(previous.listener.is_none() && previous.devices[0].latest_control.is_none());
    let restarted = start(&root);
    assert_eq!(initial.certificate_sha256, restarted.certificate_sha256);
    grant.endpoint = restarted.listener.unwrap();
    let mut channel = connect(&grant, &phone, None).unwrap();
    let reopened = apply_phone_control(&mut channel, phone_id, boot, DesiredState::Stopped);
    assert!(reopened.version > stop_version.version);
    let mut repeated = connect(&grant, &phone, None).unwrap();
    assert_eq!(
        apply_phone_control(&mut repeated, phone_id, boot, DesiredState::Stopped),
        reopened
    );
    drop(channel);
    drop(repeated);
    let generation = restarted.devices[0].generation;
    assert!(
        ask(
            &root,
            DesktopAction::RevokePhonePairing {
                device: phone_id,
                expected_generation: generation + 1
            }
        )
        .is_err()
    );
    let revoked = settings(
        ask(
            &root,
            DesktopAction::RevokePhonePairing {
                device: phone_id,
                expected_generation: generation,
            },
        )
        .unwrap(),
    );
    assert!(revoked.devices.is_empty());
    assert!(connect(&grant, &phone, None).is_err());
    assert_eq!(
        serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap(),
        initial_policy
    );
    drop(root);
    assert!(observe(&open(&profile), |_| true).devices.is_empty());
    println!(
        "SYN_DEFAULT_ROOT real_tls=true actual_android=false denied_pairing=1 stale_approval_rejected=2 revoked_key_rejected=1 listener_close_ms={close_ms} initial_control={} stop_control={} reopened_control={} grants_unchanged=true",
        initial_version.version, stop_version.version, reopened.version
    );
}

#[test]
fn multi_clip_phone_audio_completes_asr_and_emits_organized_receipts_across_restart() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let runtime_root = workspace.join(".local/windows-workers-020/payload");
    let python = runtime_root.join("python/python.exe");
    let sample_ogg = workspace.join("artifacts/import/fixtures/audio_ogg_opus.ogg");
    if !python.is_file() || !sample_ogg.is_file() {
        // Staged worker runtime not present on bare CI checkout; skip gracefully.
        return;
    }
    let raw = std::fs::read(&sample_ogg).unwrap();
    let ogg_hash = fingerprint(&raw);
    // 18.04s @ 16kHz (~288,640 samples); exercise non-zero stream offsets like Android Proactive VAD.
    let total_samples: u64 = 288_640;

    let decoder = Arc::new(
        memoweave_ingestion::importers::ImportWorkerClient::open(&runtime_root, python.clone())
            .unwrap(),
    );
    let tmp = tempfile::tempdir().unwrap();
    let profile = tmp.path().join("profile");
    let root =
        DesktopRoot::open_with_import_runtime(&profile, None, Some(decoder.clone())).unwrap();
    let device = DeviceId::new();
    let boot = BootId::new();
    let stream = StreamId::new();
    start(&root);
    let (phone, mut grant) = pair(&root, code(&root), device, true);
    let epoch = || root.profile().policy().snapshot().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(),
        },
    )
    .unwrap();
    let generation = observe(&root, |view| !view.devices.is_empty()).devices[0].generation;
    ask(
        &root,
        DesktopAction::GrantPhoneCapture {
            device,
            expected_generation: generation,
            expected_policy: epoch(),
            minutes: 60,
            persistent: None,
        },
    )
    .unwrap();

    let mut client = connect(&grant, &phone, None).unwrap();
    let (capture_control, session) =
        control_session(&mut client, device, boot, DesiredState::Active);
    observe(&root, |view| {
        view.devices[0]
            .latest_control
            .as_ref()
            .is_some_and(|r| r.version == capture_control.version && r.matches_current)
    });

    let now = chrono::Utc::now();
    let build_manifest = |seq: u64, base_offset: u64| {
        let at = TimeMark {
            utc: now - chrono::Duration::minutes((4 - seq) as i64),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 256,
        };
        SourceManifest {
            source: SourceRef {
                device_id: device,
                stream_id: stream,
                sequence: seq,
            },
            kind: SourceKind::Microphone,
            time: TemporalContext {
                occurred: OccurrenceTime::Interval {
                    range: TimeRange {
                        start: at.clone(),
                        end: TimeMark {
                            utc: at.utc + chrono::Duration::seconds(18),
                            original_timezone: "Asia/Shanghai".into(),
                            uncertainty_ms: 256,
                        },
                    },
                },
                captured_at: at.clone(),
                received_at: at.clone(),
                recorded_at: at,
                valid: None,
                monotonic: Some(MonotonicStamp {
                    device_id: device,
                    boot_id: boot,
                    elapsed_ms: seq * 30_000,
                }),
            },
            use_scope: memoweave_policy::UseScope::LongTerm,
            control: capture_control.clone(),
            mime_type: "audio/ogg".into(),
            total_bytes: raw.len() as u64,
            content_sha256: ogg_hash.clone(),
            chunks: raw
                .chunks(CHUNK_BYTES as usize)
                .enumerate()
                .map(|(idx, part)| ChunkDigest {
                    index: idx as u32,
                    bytes: part.len() as u32,
                    sha256: fingerprint(part),
                })
                .collect(),
            audio_layout: Some(AudioLayout {
                sample_rate: 16_000,
                input_start: base_offset,
                input_end: base_offset + total_samples,
                core_start: base_offset + 5_120,
                core_end: base_offset + total_samples - 4_096,
                quality: AudioQuality::Normal,
            }),
        }
    };

    // Upload 2 clips BEFORE speech models are configured (simulating pending clips across cold restart).
    let m1 = build_manifest(1, 135_680);
    let m2 = build_manifest(2, 830_464);
    let r1 = send_clip(&mut client, session, &m1, &raw, false).unwrap();
    let r2 = send_clip(&mut client, session, &m2, &raw, false).unwrap();
    let before = observe(&root, |v| v.devices[0].stored_sources == 2);
    assert_eq!(before.devices[0].processed_sources, 0);
    drop(client);
    drop(root);

    // Cold restart with real speech runtime configured, then upload a 3rd clip live.
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(decoder)).unwrap();
    let restarted = start(&root);
    assert_eq!(restarted.devices[0].stored_sources, 2);
    assert_eq!(restarted.devices[0].processed_sources, 0);
    grant.endpoint = restarted.listener.unwrap();
    root.configure_import_speech(&runtime_root, python).unwrap();

    let m3 = build_manifest(3, 993_792);
    let mut client = connect(&grant, &phone, None).unwrap();
    let (_, session) = control_session(&mut client, device, boot, DesiredState::Paused);
    let r3 = send_clip(&mut client, session, &m3, &raw, false).unwrap();
    drop(client);

    // Wait for ALL 3/3 clips to complete ASR and emit organized receipts.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let view = observe(&root, |_| true);
        if view.devices[0].stored_sources == 3 && view.devices[0].processed_sources == 3 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected 3/3 organized phone clips, got {}/{}",
            view.devices[0].processed_sources,
            view.devices[0].stored_sources
        );
        thread::sleep(Duration::from_millis(250));
    }

    // Verify phone receives ProcessedAtMemorySeq organized receipt for all 3/3 clips and transcripts exist.
    let mut client = connect(&grant, &phone, None).unwrap();
    let (_, session) = control_session(&mut client, device, boot, DesiredState::Paused);
    for (manifest, receipt_id) in [(&m1, r1), (&m2, r2), (&m3, r3)] {
        let SyncBody::Receipt { receipt } = offer(&mut client, session, manifest, Some(receipt_id))
        else {
            panic!("expected organized receipt")
        };
        assert!(matches!(
            receipt.receipt,
            ReceiptKind::ProcessedAtMemorySeq {
                storage_receipt,
                memory_seq
            } if storage_receipt == receipt_id && memory_seq > 0
        ));
    }
}

#[test]
fn get_status_phone_source_tracks_live_pairing_authorization_recording_and_controls() {
    let tmp = tempfile::tempdir().unwrap();
    let root = open(&tmp.path().join("profile"));
    let epoch = || root.profile().policy().cache_stamp().unwrap().epochs.policy;
    let phone_source = || -> SourceStatus {
        let DesktopView::Status { status } = ask(&root, DesktopAction::GetStatus {}).unwrap() else {
            panic!("status")
        };
        status
            .sources
            .into_iter()
            .find(|s| s.id == "phone")
            .unwrap()
    };
    let wait_phone_source = |pred: &dyn Fn(&SourceStatus) -> bool| -> SourceStatus {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let s = phone_source();
            if pred(&s) {
                return s;
            }
            assert!(Instant::now() < deadline, "unexpected phone status: {s:?}");
            thread::sleep(Duration::from_millis(15));
        }
    };

    // Enable long-term work memory so capture grants can be issued.
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(),
        },
    )
    .unwrap();

    // 1. Unpaired & listener off -> NotReady / "尚未配置".
    let s = phone_source();
    assert_eq!(s.state, Readiness::NotReady);
    assert_eq!(s.detail, "尚未配置");

    // 2. Listener active, no paired devices -> NotReady / "局域网监听中 · 等待配对".
    start(&root);
    let s = phone_source();
    assert_eq!(s.state, Readiness::NotReady);
    assert_eq!(s.detail, "局域网监听中 · 等待配对");

    // 3. 6-digit short-code pairing surfaces "待批准配对" + SAS code until explicitly approved,
    //    and once approved immediately binds AND grants persistent sync.
    let grant = code(&root);
    let device = DeviceId::new();
    let boot = BootId::new();
    let phone = Arc::new(PhoneIdentity::generate(device));
    let expected_sas = memoweave_sync::pairing::compute_sas_code(
        &grant.certificate_sha256,
        &phone.public_key(),
        &grant.short_code,
    );
    thread::scope(|scope| {
        let grant_ref = &grant;
        let phone_ref = &phone;
        let pair_client =
            scope.spawn(move || connect(grant_ref, phone_ref, Some(&grant_ref.short_code)));
        let pending_view = observe(&root, |v| v.pending_approval.is_some());
        let pending = pending_view.pending_approval.unwrap();
        assert_eq!(pending.device, device);
        assert_eq!(pending.sas_code.as_deref(), Some(expected_sas.as_str()));
        let s = phone_source();
        assert_eq!(s.state, Readiness::NotReady);
        assert_eq!(s.detail, "待批准配对");
        ask(
            &root,
            DesktopAction::DecidePhonePairing {
                request: pending.request,
                approved: true,
            },
        )
        .unwrap();
        let _paired = pair_client.join().unwrap().unwrap();
    });
    let paired_settings = observe(&root, |v| v.devices.len() == 1);
    let generation = paired_settings.devices[0].generation;
    assert!(paired_settings.devices[0].persistent_sync);
    assert!(paired_settings.pending_approval.is_none());
    let s = phone_source();
    assert_eq!(s.state, Readiness::WaitingAck);
    assert_eq!(s.detail, "已授权 · 等待手机同步");

    // 4. Explicit legacy finite grant (minutes: 60) still works cleanly.
    ask(
        &root,
        DesktopAction::GrantPhoneCapture {
            device,
            expected_generation: generation,
            expected_policy: epoch(),
            minutes: 60,
            persistent: None,
        },
    )
    .unwrap();
    let s = phone_source();
    assert_eq!(s.state, Readiness::WaitingAck);
    assert_eq!(s.detail, "已授权 · 等待手机同步");

    // 6. Phone connects and confirms standby (ObservedState::Paused) -> WaitingAck / "已授权 · 手机待机".
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) = start_control_session(&mut client, device, boot, DesiredState::Active);
        acknowledge_control(&mut client, device, boot, session, control, ObservedState::Paused);
        let s = wait_phone_source(&|s| s.detail == "已授权 · 手机待机");
        assert_eq!(s.state, Readiness::WaitingAck);
    }

    // 7. Phone connects and reports active recording (ObservedState::Active) -> Ready / "手机收音中".
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) = start_control_session(&mut client, device, boot, DesiredState::Active);
        acknowledge_control(&mut client, device, boot, session, control, ObservedState::Active);
        let s = wait_phone_source(&|s| s.detail == "手机收音中");
        assert_eq!(s.state, Readiness::Ready);
    }

    // 8. Unified PauseAllCapture -> WaitingAck until phone confirms pause -> Paused -> Resume restores.
    let DesktopView::CaptureControl { control: paused } =
        ask(&root, DesktopAction::PauseAllCapture {}).unwrap()
    else {
        panic!("capture control")
    };
    assert!(paused.paused);
    let s = phone_source();
    assert_eq!(s.state, Readiness::WaitingAck);
    assert_eq!(s.detail, "已暂停 · 等待手机停采回执");
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) = start_control_session(&mut client, device, boot, DesiredState::Paused);
        acknowledge_control(&mut client, device, boot, session, control, ObservedState::Paused);
        let s = wait_phone_source(&|s| s.state == Readiness::Paused);
        assert_eq!(s.detail, "已配对 · 授权已暂停");
    }
    ask(
        &root,
        DesktopAction::ResumePausedCapture {
            expected_version: paused.version,
        },
    )
    .unwrap();
    let s = phone_source();
    assert_eq!(s.state, Readiness::WaitingAck);
    assert_eq!(s.detail, "已授权 · 等待手机同步");

    // 9. PausePhoneCapture -> phone confirms -> NotReady / "已配对 · 授权已暂停".
    ask(
        &root,
        DesktopAction::PausePhoneCapture {
            device,
            expected_generation: generation,
        },
    )
    .unwrap();
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) = start_control_session(&mut client, device, boot, DesiredState::Paused);
        acknowledge_control(&mut client, device, boot, session, control, ObservedState::Paused);
        let s = wait_phone_source(&|s| s.state == Readiness::NotReady && s.detail == "已配对 · 授权已暂停");
        assert_eq!(s.state, Readiness::NotReady);
    }

    // 10. EmergencyStop while paired -> WaitingAck until phone confirms stop -> NotReady / "已确认手机停采".
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let s = phone_source();
    assert_eq!(s.state, Readiness::WaitingAck);
    assert_eq!(s.detail, "已急停 · 等待手机确认");
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) = start_control_session(&mut client, device, boot, DesiredState::Stopped);
        acknowledge_control(&mut client, device, boot, session, control, ObservedState::Stopped);
        let s = wait_phone_source(&|s| s.detail == "已确认手机停采");
        assert_eq!(s.state, Readiness::NotReady);
    }

    // Wait for global stop persistence & resume.
    let deadline = Instant::now() + Duration::from_secs(10);
    let stopped = loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global control")
        };
        if control.local_confirmed && control.persistence == "saved" {
            break control;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    };
    ask(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: stopped.version,
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global control")
        };
        if !control.blocked && control.persistence == "saved" {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let s = phone_source();
    assert_eq!(s.state, Readiness::NotReady);
    assert_eq!(s.detail, "已配对 · 未授权采集");

    // 11. Revoke pairing & stop listener -> back to "尚未配置".
    ask(
        &root,
        DesktopAction::RevokePhonePairing {
            device,
            expected_generation: generation,
        },
    )
    .unwrap();
    let s = phone_source();
    assert_eq!(s.state, Readiness::NotReady);
    assert_eq!(s.detail, "局域网监听中 · 等待配对");

    ask(&root, DesktopAction::StopPhoneSync {}).unwrap();
    let s = phone_source();
    assert_eq!(s.state, Readiness::NotReady);
    assert_eq!(s.detail, "尚未配置");
}

#[test]
fn phone_capture_inherits_active_background_consent_and_heals_legacy_paired_profiles() {
    use memoweave_model_gateway::{budget::*, egress::*};
    use memoweave_policy::{Channel, Grant, Permission, Resource, UseScope};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::AtomicBool;

    struct StubTransport(&'static str);
    impl EgressTransport for StubTransport {
        fn provider_id(&self) -> &str {
            self.0
        }
        fn send_checked(&self, _request: &EgressRequest, live: &dyn Fn() -> bool) -> TransportOutcome {
            if !live() {
                return TransportOutcome::NotSent;
            }
            TransportOutcome::Sent {
                output: "ok".into(),
                usage: Some(Usage {
                    input_tokens: 32,
                    output_tokens: 8,
                }),
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let profile_dir = tmp.path().join("profile");
    let root = open(&profile_dir);
    let epoch = |r: &DesktopRoot| r.profile().policy().snapshot().unwrap().epochs.policy;

    // 1. Enable working memory, seed an imported document + active external-agent
    //    background consent ("antigravity") BEFORE pairing any phone.
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let doc_resource = Resource {
        channel: Channel::File,
        id: "root-import-xinghai-doc".into(),
    };
    let agent_res = Resource {
        channel: Channel::Agent,
        id: "installed-codex-readonly-question".into(),
    };
    let bg_marker = Resource {
        channel: Channel::MemorySource,
        id: "root-agent-background-consent-v1".into(),
    };
    let bg_memory_id: GrantId =
        serde_json::from_value(serde_json::json!("7ad02643-0ea8-4bb7-9d36-f344c216b101")).unwrap();
    let bg_cloud_id: GrantId =
        serde_json::from_value(serde_json::json!("7ad02643-0ea8-4bb7-9d36-f344c216b102")).unwrap();
    {
        let policy = root.profile().policy();
        let mut snap = policy.snapshot().unwrap();
        snap.grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: BTreeSet::from([doc_resource.clone()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        });
        for (resource, permission) in [
            (agent_res.clone(), Permission::Execution),
            (agent_res.clone(), Permission::Cloud),
        ] {
            snap.grants.push(Grant {
                id: GrantId::new(),
                permission,
                resources: BTreeSet::from([resource]),
                purposes: BTreeSet::from(["work_question".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::from(["antigravity".into()]),
                expires_at: None,
                revoked: false,
            });
        }
        let bg_resources = BTreeSet::from([doc_resource.clone(), bg_marker.clone()]);
        for (id, permission) in [
            (bg_memory_id, Permission::Memory),
            (bg_cloud_id, Permission::Cloud),
        ] {
            snap.grants.push(Grant {
                id,
                permission,
                resources: bg_resources.clone(),
                purposes: BTreeSet::from(["work_question".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::from(["antigravity".into()]),
                expires_at: None,
                revoked: false,
            });
        }
        policy
            .replace_grants(snap.epochs.policy, snap.grants, "test-seed-agent-bg")
            .unwrap();
    }

    // 2. Pair phone, authorize phone capture, and sync a real phone clip over TLS
    //    WITHOUT toggling background memory consent OFF/ON.
    start(&root);
    let device = DeviceId::new();
    let boot = BootId::new();
    let (phone, grant) = pair(&root, code(&root), device, true);
    let generation = observe(&root, |v| v.devices.len() == 1).devices[0].generation;
    ask(
        &root,
        DesktopAction::GrantPhoneCapture {
            device,
            expected_generation: generation,
            expected_policy: epoch(&root),
            minutes: 60,
            persistent: None,
        },
    )
    .unwrap();

    let mut client = connect(&grant, &phone, None).unwrap();
    let (capture_control, session) =
        control_session(&mut client, device, boot, DesiredState::Active);
    observe(&root, |view| {
        view.devices[0].latest_control.as_ref().is_some_and(|r| {
            r.version == capture_control.version && r.matches_current
        })
    });
    let raw = b"OggS\x00\x02synthetic-phone-voice-clip-func-r8-01";
    let clip_source = SourceRef {
        device_id: device,
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let at = TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "UTC".into(),
        uncertainty_ms: 1,
    };
    let manifest = SourceManifest {
        source: clip_source.clone(),
        kind: SourceKind::Microphone,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: at.clone() },
            captured_at: at.clone(),
            received_at: at.clone(),
            recorded_at: at,
            valid: None,
            monotonic: Some(MonotonicStamp {
                device_id: device,
                boot_id: boot,
                elapsed_ms: 1_000,
            }),
        },
        use_scope: UseScope::LongTerm,
        control: capture_control,
        mime_type: "audio/ogg".into(),
        total_bytes: raw.len() as u64,
        content_sha256: fingerprint(raw),
        chunks: vec![ChunkDigest {
            index: 0,
            bytes: raw.len() as u32,
            sha256: fingerprint(raw),
        }],
        audio_layout: Some(AudioLayout {
            sample_rate: 16_000,
            input_start: 0,
            input_end: 16_000,
            core_start: 320,
            core_end: 15_680,
            quality: AudioQuality::Normal,
        }),
    };
    assert!(send_clip(&mut client, session, &manifest, raw, false).is_some());
    drop(client);
    observe(&root, |view| view.devices[0].stored_sources == 1);

    let phone_resource = memoweave_sync::transfers::phone_microphone(device);
    let make_gateway = |r: &DesktopRoot, provider: &'static str| {
        let ledger = Arc::new(BudgetLedger::new(
            r.profile().storage().module_writer("MDL").unwrap(),
            r.profile().storage().read_view(),
        ));
        ledger
            .configure(
                "func-r8-01-test",
                BudgetUnit::Tokens,
                100_000,
                r.profile().policy().cache_stamp().unwrap().epochs,
            )
            .unwrap();
        EgressGateway::new(
            r.profile().policy().clone(),
            ledger,
            Arc::new(|_, _, _| true),
            EgressConfig {
                enabled: true,
                provider_id: provider.into(),
                agent_resource: agent_res.clone(),
                account_id: "func-r8-01-test".into(),
                price: Price {
                    version: "token-admission-no-monetary-price-claim-v1".into(),
                    unit: BudgetUnit::Tokens,
                    input_micro_per_million: None,
                    output_micro_per_million: None,
                },
                protocol_token_reserve: 64,
                instruction_templates: BTreeMap::from([(
                    "work_question".into(),
                    "Answer grounded in sources.".into(),
                )]),
            },
            Arc::new(StubTransport(provider)),
        )
        .unwrap()
    };
    let local_device = root.profile().identity().device;
    let make_request = |run: RunId| EgressRequest {
        operation_id: JobId::new(),
        run_id: run,
        purpose: "work_question".into(),
        scope: UseScope::RunOnly { run_id: run },
        instructions: "Answer grounded in sources.".into(),
        sources: vec![
            EgressSlice {
                source: clip_source.clone(),
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                resource: phone_resource.clone(),
                artifact_id: "S1".into(),
                text: "手机语音同步测试：星海三期验收时间已确认。".into(),
            },
            EgressSlice {
                source: SourceRef {
                    device_id: local_device,
                    stream_id: StreamId::new(),
                    sequence: 1,
                },
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                resource: doc_resource.clone(),
                artifact_id: "S2".into(),
                text: "星海三期核心预算 628.5 万元。".into(),
            },
        ],
        max_output_tokens: 512,
    };

    // 3. Immediately after phone capture + sync (NO toggle OFF/ON!), EgressGateway
    //    must accept BOTH the phone clip and previously imported document!
    let gw = make_gateway(&root, "antigravity");
    let run1 = RunId::new();
    assert!(gw.permits_resource(
        &phone_resource,
        &UseScope::RunOnly { run_id: run1 },
        "work_question",
    ));
    let prepared = gw
        .prepare(make_request(run1))
        .expect("phone clip must inherit active external-agent background consent");
    assert_eq!(
        gw.send(prepared, &AtomicBool::new(false)).unwrap().output,
        "ok"
    );

    // Unrelated provider remains strictly denied.
    let other_gw = make_gateway(&root, "other-provider");
    assert!(!other_gw.permits_resource(
        &phone_resource,
        &UseScope::RunOnly {
            run_id: RunId::new()
        },
        "work_question",
    ));

    // 4. Simulate an upgraded pre-0.1.18 profile where phone_resource has local
    //    Permission::Memory but is missing from agent_background grants.
    {
        let policy = root.profile().policy();
        let mut snap = policy.snapshot().unwrap();
        for g in &mut snap.grants {
            if g.id == bg_memory_id || g.id == bg_cloud_id {
                g.resources.remove(&phone_resource);
            }
        }
        policy
            .replace_grants(
                snap.epochs.policy,
                snap.grants,
                "test-simulate-pre-0118-phone-grant-gap",
            )
            .unwrap();
    }
    assert!(matches!(
        gw.prepare(make_request(RunId::new())),
        Err(EgressError::Revoked)
    ));
    drop(gw);
    drop(other_gw);
    drop(root);

    // 5. Cold reopen must transparently self-heal the pre-0.1.18 phone grant on startup!
    let reopened = open(&profile_dir);
    let healed_epoch = epoch(&reopened);
    let gw_healed = make_gateway(&reopened, "antigravity");
    let run2 = RunId::new();
    assert!(gw_healed.permits_resource(
        &phone_resource,
        &UseScope::RunOnly { run_id: run2 },
        "work_question",
    ));
    let prepared = gw_healed
        .prepare(make_request(run2))
        .expect("upgraded profile with paired phone must self-heal on startup");
    assert_eq!(
        gw_healed.send(prepared, &AtomicBool::new(false)).unwrap().output,
        "ok"
    );
    drop(gw_healed);
    drop(reopened);

    // 6. Second cold reopen must be a zero-write idempotent no-op.
    let reopened_again = open(&profile_dir);
    assert_eq!(epoch(&reopened_again), healed_epoch);
}

#[test]
fn phone_stop_receipt_at_same_version_and_stale_active_ttl_clear_recording_status() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let root = open(&tmp.path().join("profile"));
    let control_notifications = Arc::new(AtomicUsize::new(0));
    let notified = control_notifications.clone();
    root.native_control_state_changed(Arc::new(move || {
        notified.fetch_add(1, Ordering::AcqRel);
    }));

    let epoch = || root.profile().policy().snapshot().unwrap().epochs.policy;
    let phone_source = || -> SourceStatus {
        let DesktopView::Status { status } = ask(&root, DesktopAction::GetStatus {}).unwrap()
        else {
            panic!("status")
        };
        status
            .sources
            .into_iter()
            .find(|s| s.id == "phone")
            .unwrap()
    };
    let wait_phone_source = |pred: &dyn Fn(&SourceStatus) -> bool| -> SourceStatus {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let s = phone_source();
            if pred(&s) {
                return s;
            }
            assert!(Instant::now() < deadline, "unexpected phone status: {s:?}");
            thread::sleep(Duration::from_millis(15));
        }
    };

    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(),
        },
    )
    .unwrap();
    start(&root);

    let device = DeviceId::new();
    let boot = BootId::new();
    let (phone, grant) = pair(&root, code(&root), device, true);
    let generation = observe(&root, |v| v.devices.len() == 1).devices[0].generation;
    ask(
        &root,
        DesktopAction::GrantPhoneCapture {
            device,
            expected_generation: generation,
            expected_policy: epoch(),
            minutes: 60,
            persistent: None,
        },
    )
    .unwrap();

    // 1. Phone reports active recording -> Ready / "手机收音中" and fires control notification.
    let before_active = control_notifications.load(Ordering::Acquire);
    let active_version = {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) =
            start_control_session(&mut client, device, boot, DesiredState::Active);
        acknowledge_control(
            &mut client,
            device,
            boot,
            session,
            control.clone(),
            ObservedState::Active,
        );
        let s = wait_phone_source(&|s| s.state == Readiness::Ready && s.detail == "手机收音中");
        assert_eq!(s.detail, "手机收音中");
        control.version
    };
    assert!(
        control_notifications.load(Ordering::Acquire) > before_active,
        "receiving active phone receipt must fire control state-change notification"
    );
    let settings_active = observe(&root, |v| {
        v.devices[0]
            .latest_control
            .as_ref()
            .is_some_and(|c| c.observed == "active")
    });
    assert_eq!(
        settings_active.devices[0]
            .latest_control
            .as_ref()
            .unwrap()
            .version,
        active_version
    );

    // 2. Phone taps Stop and pushes ObservedState::Stopped at the EXACT SAME control.version ->
    //    must immediately clear "手机收音中" -> "已授权 · 手机待机" AND fire control notification!
    let before_stop = control_notifications.load(Ordering::Acquire);
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) =
            start_control_session(&mut client, device, boot, DesiredState::Active);
        assert_eq!(
            control.version, active_version,
            "desktop control version stays unchanged while authorization lease is active"
        );
        acknowledge_control(
            &mut client,
            device,
            boot,
            session,
            control,
            ObservedState::Stopped,
        );
        let s = wait_phone_source(&|s| {
            s.state == Readiness::WaitingAck && s.detail == "已授权 · 手机待机"
        });
        assert_eq!(s.detail, "已授权 · 手机待机");
    }
    assert!(
        control_notifications.load(Ordering::Acquire) > before_stop,
        "receiving stopped phone receipt must fire control state-change notification"
    );
    let settings_stopped = observe(&root, |v| {
        v.devices[0]
            .latest_control
            .as_ref()
            .is_some_and(|c| c.observed == "stopped" && c.matches_current)
    });
    assert_eq!(
        settings_stopped.devices[0]
            .latest_control
            .as_ref()
            .unwrap()
            .version,
        active_version
    );

    // 3. Configure a short deterministic TTL (300ms) to verify BOTH active heartbeats keep
    //    "手机收音中" alive without flicker AND staleness TTL expires an unrefreshed active receipt.
    root.set_phone_active_receipt_ttl_for_test(Duration::from_millis(300));
    let before_ttl_active = control_notifications.load(Ordering::Acquire);
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) =
            start_control_session(&mut client, device, boot, DesiredState::Active);
        acknowledge_control(
            &mut client,
            device,
            boot,
            session,
            control,
            ObservedState::Active,
        );
        let s = wait_phone_source(&|s| s.state == Readiness::Ready && s.detail == "手机收音中");
        assert_eq!(s.detail, "手机收音中");
    }
    assert!(control_notifications.load(Ordering::Acquire) > before_ttl_active);

    // Wait half the TTL (150ms) and send a live heartbeat -> must refresh observed_at and stay Ready.
    thread::sleep(Duration::from_millis(150));
    let before_heartbeat = control_notifications.load(Ordering::Acquire);
    {
        let mut client = connect(&grant, &phone, None).unwrap();
        let (control, session) =
            start_control_session(&mut client, device, boot, DesiredState::Active);
        acknowledge_control(
            &mut client,
            device,
            boot,
            session,
            control,
            ObservedState::Active,
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while control_notifications.load(Ordering::Acquire) <= before_heartbeat {
            assert!(Instant::now() < deadline, "heartbeat receipt not observed");
            thread::sleep(Duration::from_millis(5));
        }
    }
    // Wait 180ms after heartbeat (330ms+ after initial receipt, but well within 300ms of heartbeat).
    thread::sleep(Duration::from_millis(180));
    let still_active = phone_source();
    assert_eq!(
        still_active.state,
        Readiness::Ready,
        "fresh heartbeat must keep active recording state without flickering"
    );
    assert_eq!(still_active.detail, "手机收音中");

    // Stop sending heartbeats (simulating force-killed phone or Wi-Fi drop) and exceed TTL ->
    // BOTH get_status AND get_phone_sync_settings must gracefully downgrade to standby.
    thread::sleep(Duration::from_millis(200));
    let expired_source = phone_source();
    assert_eq!(expired_source.state, Readiness::WaitingAck);
    assert_eq!(expired_source.detail, "已授权 · 手机待机");

    let expired_settings = settings(ask(&root, DesktopAction::GetPhoneSyncSettings {}).unwrap());
    let latest_obs = expired_settings.devices[0].latest_control.as_ref().unwrap();
    assert_eq!(latest_obs.observed, "stopped");
    assert!(latest_obs.matches_current);
}


#[test]
fn mobile_hotwords_bidirectional_sync_roundtrip_updates_desktop_policy() {
    use memoweave_sync::mobile_hotwords::MOBILE_HOTWORDS_FEATURE;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let root = open(&tmp.path().join("profile"));
    let control_hits = Arc::new(AtomicUsize::new(0));
    let hits = control_hits.clone();
    root.native_control_state_changed(Arc::new(move || {
        hits.fetch_add(1, Ordering::AcqRel);
    }));

    // Seed Desktop hotword + KB person
    let DesktopView::PerceptionPolicy { mut policy } =
        ask(&root, DesktopAction::GetPerceptionPolicy {}).unwrap()
    else { panic!() };
    policy.hotwords = vec!["灯塔计划".into(), "林芝威 => 林知微".into()];
    let DesktopView::PerceptionPolicy { policy: saved } = ask(
        &root,
        DesktopAction::SavePerceptionPolicy {
            expected_revision: Some(policy.revision),
            policy,
        },
    )
    .unwrap()
    else { panic!() };
    let rev1 = saved.hotwords_revision;
    assert!(rev1 >= 1);

    let _started = start(&root);
    let device = DeviceId::new();
    let boot = BootId::new();
    let (phone, grant) = pair(&root, code(&root), device, true);

    // 1. Phone queries hotwords snapshot over authenticated TLS
    let mut client = connect(&grant, &phone, None).unwrap();
    let (_, session) = control_session(&mut client, device, boot, DesiredState::Paused);
    let req_q = RunId::new();
    client
        .send(
            &SyncMessage {
                schema_version: 1,
                message_id: RunId::new(),
                session_id: session,
                device_id: device,
                required_features: vec![MOBILE_HOTWORDS_FEATURE.into()],
                body: SyncBody::MobileHotwordsQuery { request_id: req_q },
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
    let SyncBody::MobileHotwordsSnapshot {
        request_id,
        hotword_correction_enabled,
        hotwords,
        revision,
        ..
    } = phone_reply(&mut client)
    else { panic!("expected MobileHotwordsSnapshot") };
    assert_eq!(request_id, req_q);
    assert!(hotword_correction_enabled);
    assert_eq!(hotwords, vec!["灯塔计划".to_owned(), "林芝威 => 林知微".to_owned()]);
    assert_eq!(revision, rev1);
    drop(client);

    // 2. Phone mutates hotwords -> Desktop persists, increments revision, notifies UI
    let before_notifies = control_hits.load(Ordering::Acquire);
    let mut client2 = connect(&grant, &phone, None).unwrap();
    let (_, session2) = control_session(&mut client2, device, boot, DesiredState::Paused);
    let req_m = RunId::new();
    client2
        .send(
            &SyncMessage {
                schema_version: 1,
                message_id: RunId::new(),
                session_id: session2,
                device_id: device,
                required_features: vec![MOBILE_HOTWORDS_FEATURE.into()],
                body: SyncBody::MobileHotwordsMutate {
                    request_id: req_m,
                    hotword_correction_enabled: true,
                    hotword_use_kb_names: true,
                    hotword_fuzzy_pinyin: false,
                    hotwords: vec!["灯塔计划".into(), "星云检索引擎".into()],
                    client_updated_at_ms: 1_800_000_000_000,
                },
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
    let SyncBody::MobileHotwordsSnapshot {
        request_id: ack_id,
        hotword_fuzzy_pinyin,
        hotwords: updated_words,
        revision: rev2,
        ..
    } = phone_reply(&mut client2)
    else { panic!("expected MobileHotwordsSnapshot ack") };
    assert_eq!(ack_id, req_m);
    assert!(!hotword_fuzzy_pinyin);
    assert_eq!(updated_words, vec!["灯塔计划".to_owned(), "星云检索引擎".to_owned()]);
    assert!(rev2 > rev1);
    assert!(control_hits.load(Ordering::Acquire) > before_notifies);

    let DesktopView::PerceptionPolicy { policy: desktop_after } =
        ask(&root, DesktopAction::GetPerceptionPolicy {}).unwrap()
    else { panic!() };
    assert!(!desktop_after.hotword_fuzzy_pinyin);
    assert_eq!(desktop_after.hotwords, vec!["灯塔计划".to_owned(), "星云检索引擎".to_owned()]);
    assert_eq!(desktop_after.hotwords_revision, rev2);
}


#[test]
fn mobile_speaker_claim_tls_roundtrip_applies_direct_and_timeline_item_fallback() {
    use memoweave_sync::mobile_speaker_claim::MOBILE_SPEAKER_CLAIM_FEATURE;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let tmp = tempfile::tempdir().unwrap();
    let root = open(&tmp.path().join("profile"));
    let data_hits = Arc::new(AtomicUsize::new(0));
    let hits = data_hits.clone();
    root.native_topics_changed(Arc::new(move |topics| {
        if topics.contains(&"data") {
            hits.fetch_add(1, Ordering::AcqRel);
        }
    }));

    // Enable memory so speaker claim persistence succeeds
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else { panic!() };
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();

    // Create a timeline entry to test timeline item_id fallback resolution too
    let DesktopView::KbTimelineEntrySaved { entry } = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: memoweave_desktop::KbCreateTimelineEntryInput {
                entry_type: "meeting".into(),
                title: "移动端会议录音".into(),
                body: "讨论星桥网关验收".into(),
                occurred_date: "2026-12-19".into(),
                occurred_time: "14:00".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    )
    .unwrap()
    else { panic!() };

    let _started = start(&root);
    let device = DeviceId::new();
    let boot = BootId::new();
    let (phone, grant) = pair(&root, code(&root), device, true);

    // 1. Direct source_id speaker claim over live TLS
    let src_key = format!("{}:{}:7", device, StreamId::new());
    let req1 = RunId::new();
    let mut client = connect(&grant, &phone, None).unwrap();
    let (_, session) = control_session(&mut client, device, boot, DesiredState::Active);
    client
        .send(
            &SyncMessage {
                schema_version: 1,
                message_id: RunId::new(),
                session_id: session,
                device_id: device,
                required_features: vec![MOBILE_SPEAKER_CLAIM_FEATURE.into()],
                body: SyncBody::MobileSpeakerClaim {
                    request_id: req1,
                    source_id: src_key.clone(),
                    unit_index: Some(0),
                    speaker_cluster_id: Some("spk-mobile-1".into()),
                    person_name: "林知微".into(),
                    enroll_voiceprint: Some(false),
                    claimed_at_ms: 1_800_000_000_000,
                },
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
    let SyncBody::MobileSpeakerClaimAck {
        request_id,
        applied,
        source_id,
        speaker_label,
        updated_units,
        enrolled_voiceprint,
        message,
        ..
    } = phone_reply(&mut client)
    else { panic!("expected MobileSpeakerClaimAck") };
    assert_eq!(request_id, req1);
    assert!(applied);
    assert_eq!(source_id, src_key);
    assert_eq!(speaker_label, "林知微");
    assert!(updated_units >= 1);
    assert!(!enrolled_voiceprint);
    assert!(message.contains("林知微"));
    assert!(data_hits.load(Ordering::Acquire) >= 1);
    drop(client);

    // 2. Timeline item_id fallback over live TLS
    let req2 = RunId::new();
    let mut client2 = connect(&grant, &phone, None).unwrap();
    let (_, session2) = control_session(&mut client2, device, boot, DesiredState::Active);
    client2
        .send(
            &SyncMessage {
                schema_version: 1,
                message_id: RunId::new(),
                session_id: session2,
                device_id: device,
                required_features: vec![MOBILE_SPEAKER_CLAIM_FEATURE.into()],
                body: SyncBody::MobileSpeakerClaim {
                    request_id: req2,
                    source_id: entry.id.to_string(),
                    unit_index: None,
                    speaker_cluster_id: None,
                    person_name: "陈明远".into(),
                    enroll_voiceprint: Some(false),
                    claimed_at_ms: 1_800_000_005_000,
                },
            }
            .encode()
            .unwrap(),
        )
        .unwrap();
    let SyncBody::MobileSpeakerClaimAck {
        request_id: ack2,
        applied: applied2,
        speaker_label: label2,
        ..
    } = phone_reply(&mut client2)
    else { panic!("expected second MobileSpeakerClaimAck") };
    assert_eq!(ack2, req2);
    assert!(applied2);
    assert_eq!(label2, "陈明远");
}

#[test]
fn one_shot_short_code_persistent_sync_survives_cold_restart_without_60m_expiry() {
    let tmp = tempfile::tempdir().unwrap();
    let profile_dir = tmp.path().join("profile");
    let root = open(&profile_dir);
    let epoch = |r: &DesktopRoot| r.profile().policy().snapshot().unwrap().epochs.policy;

    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    start(&root);

    // 1. Pair using the 6-digit short code (formatted with hyphen) with explicit host SAS approval.
    let mut grant = code(&root);
    let formatted_short = format!("{}-{}", &grant.short_code[..3], &grant.short_code[3..]);
    let device = DeviceId::new();
    let boot = BootId::new();
    let phone = PhoneIdentity::generate(device);
    let expected_sas = memoweave_sync::pairing::compute_sas_code(
        &grant.certificate_sha256,
        &phone.public_key(),
        &formatted_short,
    );
    thread::scope(|scope| {
        let grant_ref = &grant;
        let phone_ref = &phone;
        let sc = formatted_short.as_str();
        let pair_client = scope.spawn(move || {
            let mut ch = connect(grant_ref, phone_ref, Some(sc)).unwrap();
            // Immediately on the same connection after approval, phone receives DesiredState::Active!
            let _ = control_session(&mut ch, device, boot, DesiredState::Active);
        });
        let pending = observe(&root, |v| v.pending_approval.is_some())
            .pending_approval
            .unwrap();
        assert_eq!(pending.device, device);
        assert_eq!(pending.sas_code.as_deref(), Some(expected_sas.as_str()));
        ask(
            &root,
            DesktopAction::DecidePhonePairing {
                request: pending.request,
                approved: true,
            },
        )
        .unwrap();
        pair_client.join().unwrap();
    });

    let dev_view = observe(&root, |v| {
        v.devices.iter().any(|d| d.device == device && d.persistent_sync)
    });
    let dev = &dev_view.devices[0];
    assert!(dev.persistent_sync);
    let until = dev.capture_until.as_ref().expect("persistent capture lease").utc;
    // Must far exceed the old 60-minute horizon (> 365 days).
    assert!(until > chrono::Utc::now() + chrono::Duration::days(365));

    // Verify policy grant itself has expires_at == None (no 60-minute expiry).
    let snap = root.profile().policy().snapshot().unwrap();
    assert!(snap.grants.iter().any(|g| {
        !g.revoked
            && g.permission == memoweave_policy::Permission::Perception
            && g.expires_at.is_none()
            && g.resources
                .contains(&memoweave_sync::transfers::phone_microphone(device))
    }));

    // 2. Cold restart Desktop: persistent sync authority MUST survive without re-granting!
    drop(root);
    let root2 = open(&profile_dir);
    let restarted = start(&root2);
    grant.endpoint = restarted.listener.clone().unwrap();
    assert_eq!(restarted.devices.len(), 1);
    assert!(restarted.devices[0].persistent_sync);
    assert!(restarted.devices[0].capture_until.is_some());

    {
        let mut ch = connect(&grant, &phone, None).unwrap();
        let _ = control_session(&mut ch, device, boot, DesiredState::Active);
    }

    // 3. Explicit PausePhoneCapture turns off persistent sync until user explicitly grants minutes: 0.
    let generation = restarted.devices[0].generation;
    ask(
        &root2,
        DesktopAction::PausePhoneCapture {
            device,
            expected_generation: generation,
        },
    )
    .unwrap();
    let paused_view = observe(&root2, |v| !v.devices[0].persistent_sync);
    assert!(paused_view.devices[0].capture_until.is_none());
    {
        let mut ch = connect(&grant, &phone, None).unwrap();
        let _ = control_session(&mut ch, device, boot, DesiredState::Paused);
    }

    // 4. GrantPhoneCapture with minutes: 0 restores persistent sync directly.
    ask(
        &root2,
        DesktopAction::GrantPhoneCapture {
            device,
            expected_generation: generation,
            expected_policy: epoch(&root2),
            minutes: 0,
            persistent: Some(true),
        },
    )
    .unwrap();
    let restored = observe(&root2, |v| v.devices[0].persistent_sync);
    assert!(restored.devices[0].persistent_sync);
    assert!(
        restored.devices[0].capture_until.as_ref().unwrap().utc
            > chrono::Utc::now() + chrono::Duration::days(365)
    );
}
