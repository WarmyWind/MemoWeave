//! Actual default Root, policy, SQLCipher and ING proof. Time and speech are
//! controlled inputs to the production observation owner.
use super::*;
use memoweave_capture_audio_windows::{
    AudioPacket, AudioRoute, OriginalAudioFormat,
    buffer::{PacketBuffer, RawAudioBlock},
    ingest::{CaptureIdentity, ClockAnchor, prepare},
    resample::BlockResampler,
};
use memoweave_ingestion::duplicates::{
    CaptureOrigin, DuplicateDecision, DuplicateDetector, DuplicateProbe,
};
use memoweave_lifecycle::retention::*;
use memoweave_sync::transfers::phone_microphone;
use memoweave_tasks::{
    TaskRepository, assignment::AssignmentBatch, upsert::TaskReconciliationRequest,
};
use memoweave_understanding::{association::CatalogSnapshot, extraction::*};
use serde_json::json;
use zeroize::Zeroizing;

const SPEECH: &str = "Review the north bridge budget against the approved specification and send the signed reconciliation draft to the owner.";
const OTHER: &str = "Please choose the afternoon train and reserve a table for the visiting museum delegation before their scheduled arrival.";
const RATE: u64 = 16_000;
const SAMPLES: u64 = RATE * 8;

fn epochs(root: &DesktopRoot) -> Epochs {
    root.profile.policy().cache_stamp().unwrap().epochs
}

fn memory(root: &DesktopRoot) {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epochs(root).policy,
        },
    })
    .unwrap();
}

pub(super) fn grant(root: &DesktopRoot, resource: Resource) {
    let policy = root.profile.policy();
    let current = policy.snapshot().unwrap();
    let mut grants = current.grants;
    for permission in [Permission::Memory, Permission::Perception] {
        grants.push(Grant {
            id: GrantId::new(),
            permission,
            resources: [resource.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: Some(chrono::Utc::now() + chrono::Duration::days(1)),
            revoked: false,
        });
    }
    policy
        .replace_grants(current.epochs.policy, grants, "native-dual-capture-fixture")
        .unwrap();
}

fn publish(
    root: &DesktopRoot,
    mut record: SourceRecord,
    bytes: &[u8],
    ext: RepresentationExtension,
    transcript: &str,
    core: std::ops::Range<u64>,
) -> (SourceRecord, RepresentationView) {
    let scope = UseScope::LongTerm;
    grant(root, record.resource.clone());
    record.epochs = epochs(root);
    root.profile
        .retention()
        .register_batch(
            vec![RetentionRegistration {
                key: text_retention_key(&record.source),
                owner: "ING".into(),
                class: RetentionClass::WorkText,
                anchor_ms: record.time.captured_at.utc.timestamp_millis(),
                explicit_until_ms: None,
                sources: vec![record.source.clone()],
                derived_keys: vec![],
            }],
            record.epochs.clone(),
        )
        .unwrap();
    let ready = root
        .capture_admission
        .with_record(&record, Arc::new(|| true), || {
            let sources = &root.modules.sources;
            let stored = sources.accept(record.clone(), bytes).unwrap();
            Ok(sources
                .publish_representation(
                    &stored.source,
                    &stored.revision,
                    RepresentationView {
                        source: stored.source.clone(),
                        revision: stored.revision.clone(),
                        units: vec![ParsedUnit {
                            unit: DocumentUnit::TranscriptSegment {
                                segment_zero_based: 0,
                            },
                            text: transcript.into(),
                            audio_range: Some(EvidenceLocator::Audio {
                                start_sample: core.start,
                                end_sample: core.end,
                                sample_rate: RATE as u32,
                                channel: 0,
                            }),
                        }],
                        gaps: vec![],
                        audio_layout: Some(AudioLayout {
                            samples_per_channel: core.end,
                            sample_rate: RATE as u32,
                            channels: 1,
                        }),
                        image_layout: None,
                        extensions: vec![ext],
                    },
                    true,
                )
                .unwrap())
        })
        .unwrap();
    let view = root.modules.sources.view(&ready.source, &scope).unwrap();
    (ready, view)
}

fn windows(root: &DesktopRoot, at: TimeMark) -> (SourceRecord, RepresentationView) {
    let format = OriginalAudioFormat {
        sample_rate: RATE as u32,
        channels: 1,
        bits_per_sample: 32,
        floating_point: true,
    };
    let mut buffer = PacketBuffer::new(format.clone()).unwrap();
    for second in 0..SAMPLES / RATE {
        let packet = AudioPacket {
            format: format.clone(),
            samples: Zeroizing::new(vec![0.04; RATE as usize]),
            frames: RATE as u32,
            device_position: second * RATE,
            qpc_100ns: Some((second + 1) * 10_000_000),
            discontinuity: false,
            silent: false,
            clipped_samples: 0,
        };
        assert!(buffer.push(packet).unwrap().is_empty());
    }
    let block = buffer.finish().unwrap();
    let capture = prepare(
        &CaptureIdentity {
            stream_id: StreamId::new(),
            route: AudioRoute::Microphone {
                endpoint_id: "controlled-microphone".into(),
            },
            resource_id: format!("root-audio:{}", RunId::new()),
            scope: UseScope::LongTerm,
            epochs: epochs(root),
            clock: ClockAnchor {
                qpc_100ns: 10_000_000,
                at,
                elapsed_ms: 1000,
                device_id: root.profile.identity().device,
                boot_id: BootId::new(),
            },
        },
        &block,
    )
    .unwrap();
    assert!(capture.metadata.chunk.timestamp_reliable);
    publish(
        root,
        capture.record,
        &capture.wav,
        RepresentationExtension {
            namespace: "WAC.capture".into(),
            schema_version: 1,
            artifact: TextArtifact::Transcript,
            payload: json!({"capture": capture.metadata}),
            dependencies: vec![],
        },
        SPEECH,
        0..SAMPLES,
    )
}

fn phone(
    root: &DesktopRoot,
    at: TimeMark,
    transcript: &str,
    quality: memoweave_sync::AudioQuality,
) -> (SourceRecord, RepresentationView) {
    let bytes = "controlled phone bytes";
    let device = DeviceId::new();
    let leading_samples = RATE / 4;
    let input_start = 14 * RATE;
    let mut record = crate::question_source::record(
        bytes,
        device,
        phone_microphone(device),
        RunId::new(),
        epochs(root),
        TimeMark {
            // The manifest's raw wall clock can differ from the receiver's
            // corrected speech interval.
            utc: at.utc - chrono::Duration::minutes(4) - chrono::Duration::milliseconds(250),
            ..at.clone()
        },
        "controlled phone capture",
    );
    record.kind = SourceKind::Microphone;
    record.use_scope = UseScope::LongTerm;
    record.purpose = ImportPurpose::Background;
    record.mime_type = "audio/ogg".into();
    record.time.occurred = OccurrenceTime::Interval {
        range: TimeRange {
            start: at.clone(),
            end: TimeMark {
                utc: at.utc + chrono::Duration::seconds(8),
                ..at
            },
        },
    };
    record.time.monotonic = Some(MonotonicStamp {
        device_id: device,
        boot_id: BootId::new(),
        elapsed_ms: 1000,
    });
    record.time.received_at = super::now();
    record.time.recorded_at = record.time.received_at.clone();
    publish(
        root,
        record,
        bytes.as_bytes(),
        RepresentationExtension {
            namespace: "SYN.capture".into(),
            schema_version: 1,
            artifact: TextArtifact::Transcript,
            payload: json!({"layout": memoweave_sync::AudioLayout {
                sample_rate: RATE as u32, input_start,
                input_end: input_start + leading_samples + SAMPLES,
                core_start: input_start + leading_samples,
                core_end: input_start + leading_samples + SAMPLES, quality,
            }}),
            dependencies: vec![],
        },
        transcript,
        leading_samples..leading_samples + SAMPLES,
    )
}

#[test]
#[ignore = "exports a local native voice enrollment profile from the pinned public AMI fixture"]
fn export_voice_enrollment_profile() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let corpus: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/identity/calibration/corpus.json")).unwrap(),
    )
    .unwrap();
    let rows = corpus["rows"].as_array().unwrap();
    let find = |id: &str| rows.iter().find(|row| row["id"] == id).unwrap();
    let enrollment = find("enroll-quality-v3-ES2002b-2-0290000-0300000");
    let known = find("test-ES2002c-2-0668000");
    let unknown = find("test-ES2002c-0-0992000");
    assert_eq!(enrollment["person"], known["person"]);
    assert_ne!(enrollment["recording"], known["recording"]);
    assert_ne!(enrollment["person"], unknown["person"]);

    let directory = tempfile::Builder::new()
        .prefix("voice-enrollment-")
        .tempdir_in(workspace.join(".local"))
        .unwrap();
    let root = DesktopRoot::open(&directory.path().join("profile"), None).unwrap();
    memory(&root);
    let route = || AudioRoute::Microphone {
        endpoint_id: "public-ami-fixture".into(),
    };
    let mut evidence = publish_public_voice(workspace, &root, enrollment, 40, route()).0;
    evidence["queries"] = json!({
        "known": publish_public_voice(workspace, &root, known, 20, route()).0,
        "unknown": publish_public_voice(workspace, &root, unknown, 8, route()).0,
    });
    std::fs::write(
        directory.path().join("fixture.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    drop(root);
    println!("VOICE_ENROLLMENT_PROFILE={}", directory.keep().display());
}

fn publish_public_voice(
    workspace: &Path,
    root: &DesktopRoot,
    row: &serde_json::Value,
    seconds_ago: i64,
    route: AudioRoute,
) -> (
    serde_json::Value,
    SourceRecord,
    RepresentationView,
    Zeroizing<Vec<f32>>,
) {
    use sha2::{Digest, Sha256};

    let pcm = std::fs::read(workspace.join(row["pcm_path"].as_str().unwrap())).unwrap();
    let pcm_sha256 = format!("{:x}", Sha256::digest(&pcm));
    assert_eq!(row["pcm_sha256"], pcm_sha256);
    assert_eq!(row["quality"]["overlap"], false);
    let (frames, remainder) = pcm.as_chunks::<4>();
    assert!(remainder.is_empty());
    assert!((4 * RATE..=10 * RATE).contains(&(frames.len() as u64)));
    let samples = Zeroizing::new(
        frames
            .iter()
            .map(|frame| f32::from_le_bytes(*frame))
            .collect::<Vec<_>>(),
    );
    let (episode, record, view, model) = publish_voice_audio(
        root,
        &samples,
        seconds_ago,
        route,
        "Test annotation for a single-speaker excerpt of the AMI project meeting.",
    );
    let receipt = json!({
        "episode": episode,
        "source_revision": record.revision,
        "capture_wav_sha256": record.content_sha256,
        "public_excerpt": row["id"],
        "public_pcm_sha256": pcm_sha256,
    });
    (receipt, record, view, model)
}

fn publish_voice_audio(
    root: &DesktopRoot,
    samples: &[f32],
    seconds_ago: i64,
    route: AudioRoute,
    transcript: &str,
) -> (
    EntityId,
    SourceRecord,
    RepresentationView,
    Zeroizing<Vec<f32>>,
) {
    let block = voice_block(samples);
    let model = BlockResampler::new(block.format.sample_rate)
        .unwrap()
        .process(&block)
        .unwrap();
    let mut at = super::now();
    at.utc -= chrono::Duration::seconds(seconds_ago);
    let capture = prepare(
        &CaptureIdentity {
            stream_id: StreamId::new(),
            route,
            resource_id: format!("voice-enrollment-fixture:{}", RunId::new()),
            scope: UseScope::LongTerm,
            epochs: epochs(root),
            clock: ClockAnchor {
                qpc_100ns: 10_000_000,
                at,
                elapsed_ms: 1000,
                device_id: root.profile.identity().device,
                boot_id: BootId::new(),
            },
        },
        &block,
    )
    .unwrap();
    // The real audio is replayed through storage. Here the transcript is a fixture
    // label, with its exact range set for the acoustic comparison.
    let (record, view) = publish(
        root,
        capture.record,
        &capture.wav,
        RepresentationExtension {
            namespace: "WAC.capture".into(),
            schema_version: 1,
            artifact: TextArtifact::Transcript,
            payload: json!({"capture": capture.metadata}),
            dependencies: vec![],
        },
        transcript,
        0..model.mono.len() as u64,
    );
    root.profile
        .retention()
        .register_batch(
            vec![RetentionRegistration {
                key: binary_retention_key(&record.source),
                owner: "ING".into(),
                class: RetentionClass::OriginalAudio,
                anchor_ms: record.time.captured_at.utc.timestamp_millis(),
                explicit_until_ms: None,
                sources: vec![record.source.clone()],
                derived_keys: vec![],
            }],
            epochs(root),
        )
        .unwrap();
    let record = root
        .modules
        .sources
        .current(&record.source, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(record.availability.raw, Availability::Available);
    assert_eq!(
        root.modules
            .sources
            .display_raw_bytes(&record.source, &UseScope::LongTerm)
            .unwrap()
            .as_slice(),
        capture.wav.as_slice()
    );
    let observed = root
        .audio
        .observation_owner()
        .observe(&record, &view, epochs(root), Arc::new(|| true))
        .unwrap();
    assert_eq!(observed.observed_units, 1);
    let [episode] = observed.episodes.as_slice() else {
        panic!("one native observation")
    };
    (*episode, record, view, model.mono)
}

pub(super) fn voice_block(samples: &[f32]) -> RawAudioBlock {
    let format = OriginalAudioFormat {
        sample_rate: RATE as u32,
        channels: 1,
        bits_per_sample: 32,
        floating_point: true,
    };
    let mut buffer = PacketBuffer::new(format.clone()).unwrap();
    let mut blocks = Vec::new();
    for (second, chunk) in samples.chunks(RATE as usize).enumerate() {
        blocks.extend(
            buffer
                .push(AudioPacket {
                    format: format.clone(),
                    samples: Zeroizing::new(chunk.to_vec()),
                    frames: chunk.len() as u32,
                    device_position: second as u64 * RATE,
                    qpc_100ns: Some((second as u64 + 1) * 10_000_000),
                    discontinuity: false,
                    silent: false,
                    clipped_samples: 0,
                })
                .unwrap(),
        );
    }
    blocks.extend(buffer.finish());
    assert_eq!(blocks.len(), 1);
    blocks.pop().unwrap()
}

#[test]
#[ignore = "uses the installed decoder, VAD and CAM++ with public AMI capture fixtures"]
fn isolated_process_voice_matches_and_revocation_withdraws_automatic_attribution() {
    use memoweave_ingestion::importers::ImportWorkerClient;

    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let reference: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/identity/calibration/corpus.json")).unwrap(),
    )
    .unwrap();
    let clips = reference["rows"].as_array().unwrap();
    let row = |id: &str| clips.iter().find(|clip| clip["id"] == id).unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(workspace, python.clone()).unwrap());
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("profile");
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client)).unwrap();
    memory(&root);
    root.configure_import_speech(workspace, python).unwrap();
    let DesktopView::AudioInputs {
        options,
        policy_revision,
    } = action(&root, DesktopAction::ListAudioInputs {})
    else {
        panic!("native audio inputs")
    };
    let ordinary = options
        .into_iter()
        .find(|input| {
            input.input == memoweave_desktop::AudioInputKind::Computer
                && !input.isolated_voice_available
        })
        .expect("ordinary WASAPI loopback route");
    let denied = root
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::StartIsolatedVoiceInput {
                selection: ordinary.id,
                expected_policy: policy_revision,
            },
        })
        .unwrap_err();
    assert_eq!(denied.code, "voice_capture_requires_application");
    let selected = root.stage_audio_process(std::process::id()).unwrap();
    assert!(selected.isolated_voice_available);
    let route =
        memoweave_capture_audio_windows::native::select_process(std::process::id()).unwrap();
    let (enrollment, original, original_view, original_pcm) = publish_public_voice(
        workspace,
        &root,
        row("enroll-quality-v3-ES2002b-2-0290000-0300000"),
        40,
        route.clone(),
    );
    let (known, known_audio, known_view, known_pcm) = publish_public_voice(
        workspace,
        &root,
        row("test-ES2002c-2-0668000"),
        20,
        route.clone(),
    );
    let (unknown, unknown_audio, unknown_view, unknown_pcm) = publish_public_voice(
        workspace,
        &root,
        row("test-ES2002c-0-0992000"),
        8,
        route.clone(),
    );
    let (quiet_id, quiet, quiet_view, quiet_model) = publish_voice_audio(
        &root,
        &vec![0.0; 4 * RATE as usize],
        6,
        route.clone(),
        "Test annotation for a segment with no detected voice.",
    );
    // Publisher's 16kHz mono PCM16 array recording, [130s, 140s).
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    let mut wav =
        std::fs::File::open(workspace.join("data/public/raw/ami/ES2002a.Array1-01.wav")).unwrap();
    let mut header = [0; 44];
    wav.read_exact(&mut header).unwrap();
    assert_eq!(
        &header[8..40],
        b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data"
    );
    wav.seek(SeekFrom::Start(44 + 130 * RATE * 2)).unwrap();
    let mut original_overlap = vec![0u8; 10 * RATE as usize * 2];
    wav.read_exact(&mut original_overlap).unwrap();
    let overlap_pcm = Zeroizing::new(
        original_overlap
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| f32::from(i16::from_le_bytes(*frame)) / 32768.0)
            .collect::<Vec<_>>(),
    );
    let pcm_digest = Sha256::digest(
        overlap_pcm
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    );
    assert_eq!(
        format!("{pcm_digest:x}"),
        "3b9d48da71738de1817a6c853e9f8e4af8dbf30f96d1becb3d7725534cf2e9cd"
    );
    let (overlap_id, overlap, overlap_view, overlap_model) = publish_voice_audio(
        &root,
        &overlap_pcm,
        4,
        AudioRoute::SystemMix {
            endpoint_id: "public-ami-room-array".into(),
        },
        "Test annotation for overlapping speakers in an AMI room recording.",
    );
    let enrollment_id = serde_json::from_value(enrollment["episode"].clone()).unwrap();
    let known_id = serde_json::from_value(known["episode"].clone()).unwrap();
    let unknown_id = serde_json::from_value(unknown["episode"].clone()).unwrap();
    let details = |root: &DesktopRoot, episode| {
        let DesktopView::EventDetail { detail } =
            action(root, DesktopAction::ReadObservationSources { episode })
        else {
            panic!("observation detail")
        };
        *detail
    };
    let name = "自动匹配试验人物";
    let detail = details(&root, enrollment_id);
    let segment_key = detail.sources[0].units[0]
        .speaker_review_key
        .clone()
        .unwrap();
    let context = DetailContext::Observation;
    let DesktopView::SpeakerPeople { options } = action(
        &root,
        DesktopAction::CreateSpeakerPerson {
            context,
            record_id: enrollment_id,
            version: detail.version.clone(),
            segment_key: segment_key.clone(),
            name: name.into(),
        },
    ) else {
        panic!("native person")
    };
    let person = options[0].id;
    let DesktopView::WorkspaceRoute { route: WorkspaceRoute::SpeakerReview { episodes, .. } } =
        action(&root, DesktopAction::RunWorkspaceCommand {
            text: format!("把那段发言改成{name}"),
            event: None,
        })
    else {
        panic!("speaker review from the chat entry point");
    };
    assert!(episodes.iter().any(|episode| episode.episode == enrollment_id && episode.segment == segment_key));
    let DesktopView::SpeakerReviewPreview { token, .. } = action(
        &root,
        DesktopAction::PreviewSpeakerReview {
            context,
            record_id: enrollment_id,
            version: detail.version,
            segment_key: segment_key.clone(),
            person,
        },
    ) else {
        panic!("manual speaker preview")
    };
    action(&root, DesktopAction::ApplySpeakerReview { token });
    let DesktopView::VoiceEnrollmentPreview { token, .. } = action(
        &root,
        DesktopAction::PreviewVoiceEnrollment {
            context,
            record_id: enrollment_id,
            version: details(&root, enrollment_id).version,
            segment_key,
        },
    ) else {
        panic!("voice enrollment preview")
    };
    action(
        &root,
        DesktopAction::ApplyVoiceEnrollment {
            token,
            authorized_single_speaker: true,
        },
    );
    assert!(root.speaker_voice.profile_for_person(person).unwrap().is_some());
    let voice_state = || {
        let DesktopView::PersonDirectory { items, .. } = action(&root, DesktopAction::ListPeople {
            event: None, after: None, query: name.into(),
        }) else {
            panic!("native person directory");
        };
        let entry = items.iter().find(|entry| entry.person == Some(person)).expect("confirmed speaker in directory");
        assert!(entry.links.iter().any(|link| link.relation == memoweave_memory_graph::Relation::Speaker));
        entry.voice.clone()
    };
    assert_eq!(voice_state(), "registered");

    let current_epochs = epochs(&root);
    let match_fixture =
        |label: &str, record: &SourceRecord, view: &RepresentationView, pcm: &[f32]| {
            root.speaker_voice
                .match_captured_speaker(record, view, pcm, &current_epochs, Arc::new(|| true))
                .unwrap_or_else(|error| panic!("{label}: {}", error.code))
        };
    assert_eq!(
        match_fixture("manual", &original, &original_view, &original_pcm),
        0,
        "manual attribution remains authoritative"
    );
    assert_eq!(
        match_fixture("known", &known_audio, &known_view, &known_pcm),
        1
    );
    assert_eq!(
        match_fixture("unknown", &unknown_audio, &unknown_view, &unknown_pcm),
        0
    );
    assert_eq!(match_fixture("quiet", &quiet, &quiet_view, &quiet_model), 0);
    assert!(
        details(&root, quiet_id).sources[0].units[0]
            .speaker
            .is_none()
    );
    assert!(
        root.speaker_voice
            .match_captured_speaker(
                &overlap,
                &overlap_view,
                &overlap_model,
                &current_epochs,
                Arc::new(|| true)
            )
            .is_err()
    );
    assert!(
        details(&root, overlap_id).sources[0].units[0]
            .speaker
            .is_none()
    );
    let found = details(&root, known_id);
    assert_eq!(
        found.sources[0].units[0].identity_status.as_deref(),
        Some("auto_matched")
    );
    assert_eq!(
        found.sources[0].units[0].speaker.as_ref().unwrap().id,
        person
    );
    assert!(
        details(&root, unknown_id).sources[0].units[0]
            .speaker
            .is_none()
    );
    // Feed the same public excerpt through the normal capture sink. SenseVoice chooses
    // the range here, so the result cannot rely on the hand-authored transcript above.
    let resource = Resource {
        channel: Channel::SystemAudio,
        id: format!("voice-sink-fixture:{}", RunId::new()),
    };
    grant(&root, resource.clone());
    let identity = CaptureIdentity {
        stream_id: StreamId::new(),
        route,
        resource_id: resource.id,
        scope: UseScope::LongTerm,
        epochs: epochs(&root),
        clock: ClockAnchor {
            qpc_100ns: 10_000_000,
            at: super::now(),
            elapsed_ms: 1000,
            device_id: root.profile.identity().device,
            boot_id: BootId::new(),
        },
    };
    let capture_start = std::time::Instant::now();
    let (captured_source, units) = root
        .audio
        .capture_sink(true, Arc::default())
        .process(
            &identity,
            &voice_block(&known_pcm),
            "public AMI replay",
            Arc::new(|| true),
        )
        .unwrap();
    println!(
        "VOICE_CAPTURE_SINK recognized_units={units} elapsed_ms={}",
        capture_start.elapsed().as_millis()
    );
    assert!(units > 0);
    let captured_identities = root
        .modules
        .identities
        .for_source(&captured_source, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(
        captured_identities.len(),
        1,
        "expected one automatic identity from the live capture sink"
    );
    assert_eq!(
        captured_identities[0].decision.status,
        memoweave_identity::MatchStatus::AutoMatched
    );
    assert_eq!(
        captured_identities[0].decision.person.unwrap().entity_id,
        person
    );
    let DesktopView::VoiceProfiles { items, .. } =
        action(&root, DesktopAction::GetVoiceProfiles { after: None })
    else {
        panic!("voice profiles")
    };
    action(
        &root,
        DesktopAction::RevokeVoiceProfile {
            expected_revision: items[0].revision.clone(),
        },
    );
    assert!(root.speaker_voice.profile_for_person(person).unwrap().is_none());
    assert_eq!(voice_state(), "not_registered");
    drop(root);
    let root = DesktopRoot::open(&profile, None).unwrap();
    let withdrawn = details(&root, known_id);
    assert_eq!(
        withdrawn.sources[0].units[0].identity_status.as_deref(),
        Some("needs_review")
    );
    assert!(withdrawn.sources[0].units[0].speaker.is_none());
    assert!(
        root.modules
            .identities
            .for_source(&captured_source, &UseScope::LongTerm)
            .unwrap()
            .iter()
            .all(|row| row.decision.person.is_none())
    );
    assert_eq!(
        details(&root, enrollment_id).sources[0].units[0]
            .identity_status
            .as_deref(),
        Some("user_confirmed")
    );
    println!(
        "VOICE_CAPTURE_ACOUSTIC actual_local_models=true prepared_process_loopback_pcm=true match=1 unknown=0 silence_unnamed=true ordinary_mix_opt_in_refused=true overlap_in_ordinary_mix_unnamed=true automatic_withdrawn_after_cold_start=true"
    );
}

fn observe(root: &DesktopRoot, (record, view): &(SourceRecord, RepresentationView)) -> u32 {
    let receipt = root
        .audio
        .observation_owner()
        .observe(record, view, epochs(root), Arc::new(|| true))
        .unwrap();
    assert_eq!(receipt.observed_units, 1);
    receipt
        .associated_recordings
        .expect("association read completed")
}

fn action(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .unwrap()
}

fn set_owner(root: &DesktopRoot) {
    action(
        root,
        DesktopAction::SetOwnerProfile {
            display_name: "Controlled dual recording owner".into(),
            expected_revision: None,
            expected_policy: epochs(root).policy,
        },
    );
}

pub(super) fn confirm_task(
    root: &DesktopRoot,
    (record, view): &(SourceRecord, RepresentationView),
) -> EntityId {
    let owner = root.profile.identity().owner;
    let unit = &view.units[0];
    let input = EvidenceRef {
        source: record.source.clone(),
        source_revision: record.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: unit.unit.clone(),
            start_char: 0,
            end_char: unit.text.chars().count() as u32,
        },
    };
    let extraction = ExtractionRequest {
        operation_id: JobId::new(),
        primary: input.clone(),
        use_scope: UseScope::LongTerm,
        context: ExtractionContext {
            current_user: owner,
            speaker: None,
            listener: Some(owner),
            current_project: None,
            catalog_ids: vec![owner],
            context_evidence: vec![],
            existing_tasks: vec![],
        },
    };
    let catalog = CatalogSnapshot::read(&root.modules.memory, &[owner]).unwrap();
    let proposals = validate_extraction(
        &extraction,
        record,
        &unit.text,
        RawExtraction {
            intent: ExtractionIntent::SelfPlan,
            tasks: vec![RawTaskMention {
                quote: unit.text.clone(),
                goal_quote: unit.text.clone(),
                assignee_quote: String::new(),
                due_quote: String::new(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: String::new(),
                requirements_quote: String::new(),
            }],
        },
        &catalog,
    )
    .unwrap();
    // Controlled extraction output only. Production TSK persistence and the
    // native user correction/confirmation below exercise the actual paths.
    let producer = TaskRepository::new(
        root.profile.storage().module_writer("TSK").unwrap(),
        root.profile.storage().read_view(),
        root.modules.sources.clone(),
        root.modules.memory.clone(),
        root.modules.canonical.clone(),
        Arc::new(|_| true),
    );
    let result = producer
        .adopt(AssignmentBatch {
            operation: RunId::new(),
            current_user: owner,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: extraction.operation_id,
                model_identity: "authored-dual-capture-task".into(),
                input,
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: epochs(root),
                use_scope: UseScope::LongTerm,
            },
        })
        .unwrap();
    let candidate = result.items[0].candidate_id.unwrap();
    let DesktopView::TaskCandidatePreview { token, .. } = action(
        root,
        DesktopAction::PreviewTaskCandidate {
            candidate,
            decision: TaskReviewChoice::Confirm,
        },
    ) else {
        panic!("explicit candidate confirmation is available")
    };
    let DesktopView::TaskCandidateApplied {
        task: Some(revision),
        ..
    } = action(root, DesktopAction::ApplyTaskCandidate { token })
    else {
        panic!("confirmed task is available")
    };
    revision.entity_id
}

pub(super) fn event_count(root: &DesktopRoot, topic: &str) -> usize {
    root.profile
        .storage()
        .pending_outbox_topic("dual-capture-task-regression", topic, None, 1000)
        .unwrap()
        .len()
}

fn worker_drained(root: &DesktopRoot) {
    use memoweave_ingestion::canonical_links::CANONICAL_CHANGED_TOPIC;
    let until = std::time::Instant::now() + Duration::from_secs(8);
    loop {
        if root
            .profile
            .storage()
            .pending_outbox_topic(
                "desktop-task-associations",
                CANONICAL_CHANGED_TOPIC,
                None,
                16,
            )
            .unwrap()
            .is_empty()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < until,
            "pending ING event did not reach TSK"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "seeds an isolated Windows WebView deletion replay directory"]
fn seed_capture_deletion_replay() {
    use super::copy_publication_tests::{actual_markdown, inputs};
    use memoweave_execution::OutputFormat;
    use memoweave_sync::{device_trust::DeviceTrust, pairing::PairingWindow, transport::*};

    let local = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join(".local");
    let temp = tempfile::Builder::new()
        .prefix("capture-deletion-")
        .tempdir_in(local)
        .unwrap();
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open(&profile, None).unwrap();
    memory(&root);
    let mut at = super::now();
    at.utc -= chrono::Duration::minutes(10);
    let (pc, pc_view) = windows(&root, at.clone());
    let original = root.audio.observation_owner().observe(
        &pc, &pc_view, epochs(&root), Arc::new(|| true),
    ).unwrap();
    assert_eq!(original.associated_recordings, Some(0));
    assert_eq!(original.episodes.len(), 1);
    let episode = original.episodes[0];
    let phone = phone(&root, at, SPEECH, memoweave_sync::AudioQuality::Normal);
    let linked = root.audio.observation_owner().observe(
        &phone.0, &phone.1, epochs(&root), Arc::new(|| true),
    ).unwrap();
    assert_eq!(linked.associated_recordings, Some(1));
    assert_eq!(linked.episodes.len(), 1);
    let (unrelated, _) = root.user_inputs.publish(
        "Independent fixture source", epochs(&root).policy,
        |_| "Separate evidence that must remain visible after the scoped deletion.".into(),
    ).unwrap();
    let unit = &pc_view.units[0];
    let evidence = EvidenceRef {
        source: pc.source.clone(),
        source_revision: pc_view.revision,
        locator: EvidenceLocator::Text {
            unit: unit.unit.clone(), start_char: 0, end_char: unit.text.chars().count() as u32,
        },
    };
    let proof = actual_markdown(&temp.path().join("exports"),
        b"# Bridge budget review\n\nCheck the approved specification before sending the draft.\n",
    );
    let publication = root.copy_publisher.publish(
        &proof, RunId::new(), OutputFormat::Markdown,
        inputs(&root, RunId::new(), vec![(evidence, UseScope::LongTerm)]), Arc::new(|| true),
    );
    assert_eq!(publication.state, "saved_copy", "{:?}", publication.code);
    let event = publication.work_event.unwrap();
    let artifact = publication.source.unwrap();

    // Issue and approve a pairing only for the synthetic phone on loopback.
    // Its disconnected state must produce a pending, zero-ACK endpoint in the UI.
    let storage = root.profile.storage();
    let writer = storage.module_writer("SYN").unwrap();
    let host = Arc::new(HostIdentity::load_or_create(&writer, &storage.read_view()).unwrap());
    let trust = Arc::new(DeviceTrust::open(writer, storage.read_view()).unwrap());
    let enabled = Arc::new(|| true);
    let window = Arc::new(PairingWindow::new(enabled.clone()));
    let endpoint = EnabledEndpoint::bind(
        "127.0.0.1:0".parse().unwrap(), host.clone(), trust.clone(), window.clone(),
        enabled, Arc::new(|_, _| true),
    ).unwrap();
    let address = endpoint.local_addr().unwrap();
    let pairing = window.issue(address.to_string(), host.certificate()).unwrap();
    let device = PhoneIdentity::generate(phone.0.source.device_id);
    let accept = std::thread::spawn(move || endpoint.accept());
    let channel = PhoneChannel::connect(address, host.certificate(), &host.fingerprint(),
        &device, Some(&pairing.token)).unwrap();
    assert_eq!(accept.join().unwrap().unwrap().device_id(), device.device_id);
    assert_eq!(trust.current(device.device_id).unwrap().generation, 1);
    drop(channel);
    drop(trust);
    drop(root);

    let root = DesktopRoot::open(&profile, None).unwrap();
    let DesktopView::DataPreview { preview: backup_plan } = action(
        &root, DesktopAction::PreviewManagedBackup { include_originals: false },
    ) else { panic!("backup preview is available") };
    let DesktopView::ManagedBackup { backup } = action(
        &root, DesktopAction::ApplyDataChange { token: backup_plan.token },
    ) else { panic!("backup is saved") };
    let DesktopView::DataPreview { preview } = action(
        &root, DesktopAction::PreviewDataDeletion {
            selection: memoweave_desktop::DataDeletionSelection::Observation { episode },
        },
    ) else { panic!("observation deletion preview is available") };
    assert_eq!(preview.source_count, 2);
    assert_eq!(preview.independent_files, 1);
    assert_eq!(preview.device_copies.len(), 1);
    assert_eq!(preview.device_copies[0].device, device.device_id);
    assert_eq!(preview.device_copies[0].target_count, 1);
    assert_eq!(preview.device_copies[0].confirmed_targets, 0);
    assert_eq!(preview.backup_copies.len(), 1);
    assert_eq!(preview.backup_copies[0].backup_id, backup.backup_id);
    for expected in [&pc.source, &phone.0.source] {
        assert!(preview.samples.iter().any(|sample| &sample.source == expected));
    }
    action(&root, DesktopAction::DiscardDataPreview { token: preview.token });
    std::fs::write(temp.path().join("fixture.json"), serde_json::to_vec(&json!({
        "episode": episode, "phone_episode": linked.episodes[0],
        "windows": pc.source, "phone": phone.0.source,
        "artifact": artifact, "event": event, "unrelated": unrelated.source,
        "text": SPEECH, "backup": backup.backup_id, "epochs": epochs(&root),
    })).unwrap()).unwrap();
    drop(root);
    println!("CAPTURE_DELETION_PROFILE={}", temp.keep().display());
}

#[test]
fn default_root_reconciles_two_confirmed_tasks_after_restart_and_recovers_a_committed_retry() {
    let scope = UseScope::LongTerm;
    for commit_before_close in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(directory.path(), None).unwrap();
        memory(&root);
        set_owner(&root);
        let mut at = super::now();
        at.utc -= chrono::Duration::minutes(10);
        let pc = windows(&root, at.clone());
        assert_eq!(observe(&root, &pc), 0);
        let pc_task = confirm_task(&root, &pc);
        let same = phone(
            &root,
            at.clone(),
            SPEECH,
            memoweave_sync::AudioQuality::Normal,
        );
        let phone_task = confirm_task(&root, &same);
        let later = phone(
            &root,
            TimeMark {
                utc: at.utc + chrono::Duration::seconds(20),
                ..at
            },
            SPEECH,
            memoweave_sync::AudioQuality::Normal,
        );
        let independent = confirm_task(&root, &later);
        assert_eq!(root.modules.tasks.list(&scope, 0, 20).unwrap().len(), 3);
        assert_ne!(pc_task, phone_task);
        // Close once with the committed ING event still pending; close again
        // with the TSK commit already present and the delivery receipt pending.
        let lock = root.task_edits.clone();
        let held = lock.lock().unwrap();
        assert_eq!(observe(&root, &same), 1);
        let mut changes = root
            .modules
            .canonical
            .history(&pc.0.source, &scope)
            .unwrap();
        assert_eq!(changes.len(), 1);
        let change = changes.pop().unwrap();
        let operation = change.operation;
        if commit_before_close {
            let receipt = root
                .modules
                .tasks
                .reconcile_sources(
                    TaskReconciliationRequest {
                        operation,
                        source_change: change,
                        current_user: root.profile.identity().owner,
                        use_scope: scope.clone(),
                        processing_epochs: epochs(&root),
                    },
                    Arc::new(|_| true),
                )
                .unwrap();
            assert_eq!(receipt.aliases.len(), 1);
            // The original acknowledgement must still succeed at a newer epoch.
            grant(
                &root,
                Resource {
                    channel: Channel::Microphone,
                    id: "unrelated-epoch-change".into(),
                },
            );
        }
        assert_eq!(
            root.modules
                .tasks
                .has_reconciled_source_association(operation)
                .unwrap(),
            commit_before_close
        );
        drop(root);
        drop(held);
        let root = DesktopRoot::open(directory.path(), None).unwrap();
        worker_drained(&root);
        assert!(
            root.modules
                .tasks
                .has_reconciled_source_association(operation)
                .unwrap()
        );
        let left = root.modules.tasks.task(pc_task, &scope).unwrap();
        let right = root.modules.tasks.task(phone_task, &scope).unwrap();
        assert_eq!(left.task.revision, right.task.revision);
        assert_eq!(left.task.revision.number, 2);
        assert_eq!(left.origins.len(), 2);
        assert!(left.protected_fields.contains("assignee"));
        assert_ne!(left.task.task_id, independent);
        assert_eq!(root.modules.tasks.list(&scope, 0, 20).unwrap().len(), 2);
        assert_eq!(observe(&root, &same), 0);
        root.task_associations.wake();
        worker_drained(&root);
        assert_eq!(event_count(&root, "task.created"), 3);
        assert_eq!(event_count(&root, "task.merged"), 1);
        let events = root
            .profile
            .storage()
            .pending_outbox("dual-capture-side-effects", 1000)
            .unwrap();
        assert!(
            !events
                .iter()
                .any(|event| event.topic.starts_with("execution.")
                    || event.topic.starts_with("reminder."))
        );
        assert_eq!(
            root.modules
                .tasks
                .task(pc_task, &scope)
                .unwrap()
                .task
                .revision,
            left.task.revision
        );
    }
}

#[test]
fn confirming_a_late_candidate_with_current_association_keeps_the_existing_task() {
    let directory = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(directory.path(), None).unwrap();
    memory(&root);
    set_owner(&root);
    let mut at = super::now();
    at.utc -= chrono::Duration::minutes(10);
    let pc = windows(&root, at.clone());
    assert_eq!(observe(&root, &pc), 0);
    let task = confirm_task(&root, &pc);
    let same = phone(&root, at, SPEECH, memoweave_sync::AudioQuality::Normal);
    assert_eq!(observe(&root, &same), 1);
    worker_drained(&root);
    assert_eq!(confirm_task(&root, &same), task);
    let current = root.modules.tasks.task(task, &UseScope::LongTerm).unwrap();
    assert_eq!(current.origins.len(), 2);
    assert_eq!(current.task.revision.number, 2);
    assert_eq!(current.reminder_generation, 1);
    assert_eq!(event_count(&root, "task.created"), 1);
    assert_eq!(event_count(&root, "task.source_attached"), 1);
}

#[test]
fn default_capture_owner_links_late_phone_by_occurrence_and_keeps_other_audio_separate() {
    let directory = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(directory.path(), None).unwrap();
    memory(&root);
    let mut at = super::now();
    at.utc -= chrono::Duration::minutes(10);
    let pc = windows(&root, at.clone());
    assert_eq!(observe(&root, &pc), 0);
    let same = phone(
        &root,
        at.clone(),
        SPEECH,
        memoweave_sync::AudioQuality::Normal,
    );
    let scope = UseScope::LongTerm;
    let at_ms = at.utc.timestamp_millis();
    let neighbors = root
        .modules
        .sources
        .neighboring_microphone_captures(&same.0.source, at_ms - 60_000, at_ms + 60_000)
        .unwrap();
    assert_eq!(neighbors.len(), 1);
    assert_eq!(neighbors[0].source, pc.0.source);
    let quote = |view: &RepresentationView| EvidenceRef {
        source: view.source.clone(),
        source_revision: view.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: view.units[0].unit.clone(),
            start_char: 0,
            end_char: view.units[0].text.chars().count() as u32,
        },
    };
    let sources = root.modules.sources.clone();
    let proof_sources = sources.clone();
    let detector = DuplicateDetector::new(
        sources,
        Arc::new(move |probe| {
            crate::desktop_capture_links::verifies_original_pair(&proof_sources, probe)
        }),
    );
    let assessment = detector
        .assess(&DuplicateProbe {
            operation: JobId::new(),
            left: quote(&same.1),
            right: quote(&pc.1),
            left_origin: CaptureOrigin::Original,
            right_origin: CaptureOrigin::Original,
            use_scope: scope,
        })
        .unwrap();
    assert_eq!(
        assessment.decision,
        DuplicateDecision::SameEvent,
        "{assessment:?}"
    );
    drop(detector);
    assert_eq!(observe(&root, &same), 1);
    let later = phone(
        &root,
        TimeMark {
            utc: at.utc + chrono::Duration::seconds(20),
            ..at.clone()
        },
        SPEECH,
        memoweave_sync::AudioQuality::Normal,
    );
    assert_eq!(observe(&root, &later), 0);
    let changed = phone(
        &root,
        at.clone(),
        OTHER,
        memoweave_sync::AudioQuality::Normal,
    );
    assert_eq!(observe(&root, &changed), 0);
    let uncertain = phone(
        &root,
        TimeMark {
            uncertainty_ms: 2500,
            ..at.clone()
        },
        SPEECH,
        memoweave_sync::AudioQuality::Normal,
    );
    assert_eq!(observe(&root, &uncertain), 0);
    let unavailable = phone(
        &root,
        at,
        SPEECH,
        memoweave_sync::AudioQuality::SourceUnavailable,
    );
    assert_eq!(observe(&root, &unavailable), 0);
    assert_eq!(observe(&root, &same), 0);
    assert_eq!(
        root.modules
            .canonical
            .generation(&UseScope::LongTerm)
            .unwrap(),
        1
    );
    assert!(
        root.modules
            .tasks
            .candidates(&UseScope::LongTerm)
            .unwrap()
            .is_empty()
    );
    drop(root);
    let root = DesktopRoot::open(directory.path(), None).unwrap();
    let family = root
        .modules
        .canonical
        .members(&pc.0.source, &UseScope::LongTerm)
        .unwrap();
    assert!(family.status.current_verified);
    assert_eq!(family.sources.len(), 2);
    assert!(family.sources.contains(&pc.0.source) && family.sources.contains(&same.0.source));
    for independent in [later, changed, uncertain, unavailable] {
        assert_ne!(
            root.modules
                .canonical
                .group_status(&independent.0.source, &UseScope::LongTerm)
                .unwrap()
                .group,
            family.status.group
        );
    }
    let policy = root.profile.policy();
    let current = policy.snapshot().unwrap();
    let mut grants = current.grants;
    for grant in &mut grants {
        if grant.resources.contains(&same.0.resource) {
            grant.revoked = true;
        }
    }
    policy
        .replace_grants(current.epochs.policy, grants, "withdraw-phone-fixture")
        .unwrap();
    let affected = root
        .modules
        .canonical
        .group_status(&pc.0.source, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(affected.group, family.status.group);
    assert!(affected.needs_review && !affected.current_verified);
}
