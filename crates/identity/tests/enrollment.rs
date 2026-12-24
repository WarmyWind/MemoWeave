use memoweave_domain::*;
use memoweave_identity::{enrollment::*, *};
use memoweave_ingestion::*;
use memoweave_memory::{Entity, EntityKind, MemoryRepository};
use memoweave_model_gateway::*;
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
#[path = "cases/actual_review.rs"]
mod actual_review_cases;
#[path = "cases/enrollment_review.rs"]
mod enrollment_review_cases;
#[path = "cases/real_lifecycle.rs"]
mod real_lifecycle_cases;
#[path = "cases/revisions.rs"]
mod revision_cases;

struct Operator {
    cap: Capability,
    calls: Arc<AtomicUsize>,
}
impl ModelProvider for Operator {
    fn capability(&self) -> Capability {
        self.cap
    }
    fn model_identity(&self) -> &str {
        if self.cap == Capability::Vad {
            "test-vad"
        } else {
            "test-camplus"
        }
    }
    fn infer(&self, r: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let output = if self.cap == Capability::Vad {
            InferenceOutput::Vad {
                segments: vec![SpeechSpan {
                    start_sample: 16000,
                    end_sample: 176000,
                }],
                covered_samples: 192000,
            }
        } else {
            let mut v = vec![0.; 192];
            v[0] = 1.;
            InferenceOutput::Speaker {
                vector: v,
                dimension: 192,
                audio_ms: 12000,
            }
        };
        Ok(InferenceResult {
            request_id: r.request_id,
            model_identity: r.model_identity.clone(),
            input_revision: r.input_revision.clone(),
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output,
            processing_ms: 1,
            warnings: vec![],
        })
    }
}
fn record(bytes: &[u8], scope: UseScope) -> SourceRecord {
    let purpose = if matches!(scope, UseScope::RunOnly { .. }) {
        ImportPurpose::ThisRun
    } else {
        ImportPurpose::Background
    };
    let at = TimeMark {
        utc: chrono::DateTime::parse_from_rfc3339("2026-11-13T02:00:00Z")
            .unwrap()
            .to_utc(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    SourceRecord {
        schema_version: 1,
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind: SourceKind::ImportedAudio,
        resource: Resource {
            channel: Channel::ImportedAudio,
            id: "explicit-test-enrollment-input".into(),
        },
        display_name: "虚构音频功能测试".into(),
        mime_type: "audio/x-pcm-f32le".into(),
        content_sha256: format!("{:x}", Sha256::digest(bytes)),
        content_bytes: bytes.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Known { at: at.clone() },
            captured_at: at.clone(),
            received_at: at.clone(),
            recorded_at: at,
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose,
        use_scope: scope,
        availability: SourceAvailability {
            raw: Availability::Available,
            transcript: Availability::Available,
            excerpt: Availability::Available,
            image: Availability::Unavailable {
                reason: UnavailableReason::NotCollected,
            },
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    }
}
fn witness(sources: &SourceStore, consent: &EnrollmentConsent) -> EvidenceRef {
    let text = consent_text(consent);
    let mut r = record(text.as_bytes(), UseScope::LongTerm);
    r.kind = SourceKind::UserCorrection;
    r.resource.channel = Channel::TextInput;
    r.resource.id = "explicit-consent-UI".into();
    r.mime_type = "text/plain".into();
    r.purpose = ImportPurpose::Background;
    let r = sources.accept(r, text.as_bytes()).unwrap();
    let view = RepresentationView {
        source: r.source.clone(),
        revision: r.revision.clone(),
        units: vec![ParsedUnit {
            unit: DocumentUnit::UserStatement,
            text: text.clone(),
            audio_range: None,
        }],
        gaps: vec![],
        audio_layout: None,
        image_layout: None,
        extensions: vec![],
    };
    let r = sources
        .publish_representation(&r.source, &r.revision, view, false)
        .unwrap();
    EvidenceRef {
        source: r.source,
        source_revision: r.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}
fn audio(sources: &SourceStore, scope: UseScope, frequency: f32) -> SourceRecord {
    let bytes: Vec<_> = (0..192000)
        .flat_map(|n| {
            let x: f32 = if (16000..176000).contains(&n) {
                (n as f32 * std::f32::consts::TAU * frequency / 16000.).sin() * 0.2
            } else {
                0.001
            };
            x.to_le_bytes()
        })
        .collect();
    sources.accept(record(&bytes, scope), &bytes).unwrap()
}
struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    people: Arc<MemoryRepository>,
    blobs: Arc<BlobStore>,
    calls: Arc<AtomicUsize>,
    features: Arc<AtomicBool>,
    raw: Arc<AtomicBool>,
    jobs: Arc<AtomicBool>,
}
impl Setup {
    fn new(path: &std::path::Path) -> Self {
        let mut registry = MigrationRegistry::default();
        registry.register(memoweave_ingestion::migration()).unwrap();
        registry
            .register(memoweave_ingestion::binary_retention_migration())
            .unwrap();
        registry
            .register(memoweave_ingestion::canonical_links::canonical_links_migration())
            .unwrap();
        registry
            .register(memoweave_ingestion::lifecycle_migration())
            .unwrap();
        registry.register(memoweave_memory::migration()).unwrap();
        registry
            .register(memoweave_memory::lifecycle::lifecycle_migration())
            .unwrap();
        registry
            .register(memoweave_identity::enrollment::migration())
            .unwrap();
        registry
            .register(memoweave_identity::revisions::migration())
            .unwrap();
        registry
            .register(memoweave_identity::lifecycle::migration())
            .unwrap();
        registry
            .register(memoweave_identity::lifecycle::reassessment_migration())
            .unwrap();
        let key = ProfileKey::from_bytes(uuid_for_profile(), [73; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let blobs = Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap());
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            blobs.clone(),
            Arc::new(|_, _| true),
        ));
        let people = Arc::new(
            MemoryRepository::new(
                db.module_writer("MEM").unwrap(),
                db.read_view(),
                sources.clone(),
                Arc::new(|_| true),
            )
            .unwrap(),
        );
        Self {
            db,
            sources,
            people,
            blobs,
            calls: Arc::new(AtomicUsize::new(0)),
            features: Arc::new(AtomicBool::new(true)),
            raw: Arc::new(AtomicBool::new(true)),
            jobs: Arc::new(AtomicBool::new(true)),
        }
    }
    fn store(&self) -> EnrollmentStore {
        let features = self.features.clone();
        let raw = self.raw.clone();
        let jobs = self.jobs.clone();
        EnrollmentStore::new(
            self.db.module_writer("IDN").unwrap(),
            self.db.read_view(),
            EnrollmentServices {
                sources: self.sources.clone(),
                people: self.people.clone(),
                blobs: self.blobs.clone(),
                embedder: Arc::new(
                    SpeakerEmbedder::new(
                        Arc::new(Operator {
                            cap: Capability::Speaker,
                            calls: self.calls.clone(),
                        }),
                        192,
                    )
                    .unwrap(),
                ),
                vad: Arc::new(Operator {
                    cap: Capability::Vad,
                    calls: self.calls.clone(),
                }),
                access: Arc::new(move |_, access| match access {
                    VoiceAccess::Feature => features.load(Ordering::SeqCst),
                    VoiceAccess::SampleAudio => raw.load(Ordering::SeqCst),
                }),
                jobs: Arc::new(move |_| jobs.load(Ordering::SeqCst)),
            },
        )
        .unwrap()
    }
    fn person(&self) -> PersonRef {
        let id = EntityId::new();
        self.people
            .create_entity(
                Entity {
                    id,
                    kind: EntityKind::Person,
                    name: "同名的王主任".into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                Epochs {
                    policy: 1,
                    deletion: 1,
                },
            )
            .unwrap();
        PersonRef { entity_id: id }
    }
}
fn uuid_for_profile() -> uuid::Uuid {
    uuid::Uuid::from_u128(73)
}
fn command(
    setup: &Setup,
    person: PersonRef,
    audio: &SourceRecord,
    retain: bool,
    profile: EntityId,
    expected: Option<RevisionRef>,
) -> EnrollmentCommand {
    let evidence = EvidenceRef {
        source: audio.source.clone(),
        source_revision: audio.revision.clone(),
        locator: EvidenceLocator::Audio {
            start_sample: 0,
            end_sample: setup
                .sources
                .view(&audio.source, &audio.use_scope)
                .unwrap()
                .audio_layout
                .as_ref()
                .map_or(audio.content_bytes / 4, |a| a.samples_per_channel),
            sample_rate: 16000,
            channel: 0,
        },
    };
    let consent = EnrollmentConsent {
        action: "enroll_voice".into(),
        person,
        segment: evidence.clone(),
        retain_original: retain,
        allow_feature_long_term: true,
        single_speaker_confirmed: true,
    };
    let confirmation = witness(&setup.sources, &consent);
    EnrollmentCommand {
        operation_id: JobId::new(),
        profile_id: profile,
        expected_profile: expected,
        consent,
        consent_witness: confirmation,
        segment: SpeakerSegment {
            cluster: SpeakerClusterId {
                recording_id: RunId::new(),
                cluster_id: EntityId::new(),
            },
            evidence,
            recording_device: audio.source.device_id,
            quality: VoiceQuality {
                voiced_ms: 0,
                snr_db: None,
                overlap: None,
                clipped_fraction: 0.,
            },
        },
        input_scope: audio.use_scope.clone(),
    }
}
#[test]
fn explicit_feature_only_consent_outlives_transient_pcm_without_any_sample_audio_blob() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let store = setup.store();
    let person = setup.person();
    let run = RunId::new();
    let audio = audio(&setup.sources, UseScope::RunOnly { run_id: run }, 200.);
    let cmd = command(&setup, person, &audio, false, EntityId::new(), None);
    let before = setup
        .blobs
        .inspect_orphans(&Default::default())
        .unwrap()
        .len();
    let receipt = store.enroll(&cmd).unwrap();
    assert_eq!(receipt.sample_count, 1);
    assert!(!receipt.suggested_sample_target_met);
    assert!(!receipt.original_retained);
    assert!(store.sample_audio(receipt.sample_id).is_err());
    assert_eq!(
        setup
            .blobs
            .inspect_orphans(&Default::default())
            .unwrap()
            .len(),
        before
    );
    for _ in 0..10 {
        assert_eq!(store.enroll(&cmd).unwrap().sample_id, receipt.sample_id);
    }
    assert_eq!(setup.calls.load(Ordering::SeqCst), 2);
    assert_eq!(store.samples(cmd.profile_id).unwrap().len(), 1);
    setup.sources.end_run(run).unwrap();
    assert!(
        setup
            .sources
            .raw_bytes(&audio.source, &audio.use_scope)
            .is_err()
    );
    assert_eq!(store.profile(cmd.profile_id).unwrap().features.len(), 1);
    for _ in 0..10 {
        let profile = store.profile(cmd.profile_id).unwrap();
        assert_eq!(profile.features.len(), 1);
        let f = &profile.features[0];
        assert!(cosine(f, f).unwrap() > 0.99999);
    }
    assert_eq!(store.samples(cmd.profile_id).unwrap().len(), 1); // reading/matching never enrolls
    let mut availability = setup
        .sources
        .current(&cmd.consent_witness.source, &UseScope::LongTerm)
        .unwrap()
        .availability;
    availability.raw = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    setup
        .sources
        .set_availability(&cmd.consent_witness.source, availability)
        .unwrap();
    assert_eq!(store.profile(cmd.profile_id).unwrap().features.len(), 1); // unchanged consent text remains usable
    setup.features.store(false, Ordering::SeqCst);
    assert!(store.profile(cmd.profile_id).is_err());
}
#[test]
fn retained_sample_is_independent_encrypted_audio_and_two_recordings_make_a_ready_profile() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let store = setup.store();
    let person = setup.person();
    let profile = EntityId::new();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let first = store
        .enroll(&command(&setup, person, &a, true, profile, None))
        .unwrap();
    assert_eq!(
        store.sample_audio(first.sample_id).unwrap().len(),
        192000 * 4
    );
    let b = audio(&setup.sources, UseScope::LongTerm, 260.);
    let cmd = command(
        &setup,
        person,
        &b,
        false,
        profile,
        Some(first.profile_revision),
    );
    let second = store.enroll(&cmd).unwrap();
    assert_eq!(second.sample_count, 2);
    assert_eq!(second.voiced_ms, 20000);
    assert_eq!(second.independent_recordings, 2);
    assert!(second.suggested_sample_target_met);
    let count = setup.calls.load(Ordering::SeqCst);
    let mut duplicate = cmd;
    duplicate.operation_id = JobId::new();
    duplicate.expected_profile = Some(second.profile_revision);
    assert!(store.enroll(&duplicate).is_err());
    assert_eq!(setup.calls.load(Ordering::SeqCst), count);
    setup.raw.store(false, Ordering::SeqCst);
    assert!(store.sample_audio(first.sample_id).is_err());
    assert_eq!(store.profile(profile).unwrap().features.len(), 2);
}
#[test]
fn missing_or_changed_consent_unknown_overlap_and_cancel_do_not_enroll() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let store = setup.store();
    let p = setup.person();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let good = command(&setup, p, &a, false, EntityId::new(), None);
    let mut changed = good.clone();
    changed.consent.retain_original = true;
    assert!(store.enroll(&changed).is_err());
    setup.jobs.store(false, Ordering::SeqCst);
    assert!(store.enroll(&good).is_err());
    setup.jobs.store(true, Ordering::SeqCst);
    let mut unknown = good;
    unknown.operation_id = JobId::new();
    unknown.consent.single_speaker_confirmed = false;
    unknown.consent_witness = witness(&setup.sources, &unknown.consent);
    assert!(store.enroll(&unknown).is_err());
    assert_eq!(store.samples(unknown.profile_id).unwrap().len(), 0);
}

#[test]
fn raw_permission_cut_at_commit_removes_only_the_uncommitted_prepared_audio_copy() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let p = setup.person();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let cmd = command(&setup, p, &a, true, EntityId::new(), None);
    let raw_checks = Arc::new(AtomicUsize::new(0));
    let checks = raw_checks.clone();
    let store = EnrollmentStore::new(
        setup.db.module_writer("IDN").unwrap(),
        setup.db.read_view(),
        EnrollmentServices {
            sources: setup.sources.clone(),
            people: setup.people.clone(),
            blobs: setup.blobs.clone(),
            embedder: Arc::new(
                SpeakerEmbedder::new(
                    Arc::new(Operator {
                        cap: Capability::Speaker,
                        calls: setup.calls.clone(),
                    }),
                    192,
                )
                .unwrap(),
            ),
            vad: Arc::new(Operator {
                cap: Capability::Vad,
                calls: setup.calls.clone(),
            }),
            access: Arc::new(move |_, access| match access {
                VoiceAccess::Feature => true,
                VoiceAccess::SampleAudio => checks.fetch_add(1, Ordering::SeqCst) == 0,
            }),
            jobs: Arc::new(|_| true),
        },
    )
    .unwrap();
    let before = setup
        .blobs
        .inspect_orphans(&Default::default())
        .unwrap()
        .len();
    assert!(store.enroll(&cmd).is_err());
    assert!(raw_checks.load(Ordering::SeqCst) >= 2);
    assert!(store.samples(cmd.profile_id).unwrap().is_empty());
    assert_eq!(
        setup
            .blobs
            .inspect_orphans(&Default::default())
            .unwrap()
            .len(),
        before
    );
    assert!(setup.sources.raw_bytes(&a.source, &a.use_scope).is_ok()); // separate original source is untouched
}

#[test]
#[ignore = "requires frozen public FLEURS PCM fixtures and real local Silero/CAM++ workers"]
fn actual_public_audio_enrollment_uses_local_vad_and_camplus_then_drops_transient_pcm() {
    struct Counted {
        inner: Arc<LocalProvider>,
        calls: Arc<AtomicUsize>,
    }
    impl ModelProvider for Counted {
        fn capability(&self) -> Capability {
            self.inner.capability()
        }
        fn model_identity(&self) -> &str {
            self.inner.model_identity()
        }
        fn infer(&self, r: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.inner.infer(r)
        }
    }
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let input: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join(".local/idn-enrollment-real-input.json")).unwrap(),
    )
    .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let vad =
        Arc::new(LocalProvider::open(config_for_install(&root, python.clone(), "vad")).unwrap());
    let speaker = Arc::new(
        LocalProvider::open(config_for_install(&root, python.clone(), "speaker")).unwrap(),
    );
    let decoder =
        Arc::new(memoweave_ingestion::importers::ImportWorkerClient::open(&root, python).unwrap());
    let actual_calls = Arc::new(AtomicUsize::new(0));
    let counted_vad = Arc::new(Counted {
        inner: vad.clone(),
        calls: actual_calls.clone(),
    });
    let counted_speaker = Arc::new(Counted {
        inner: speaker.clone(),
        calls: actual_calls.clone(),
    });
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let store = EnrollmentStore::new(
        setup.db.module_writer("IDN").unwrap(),
        setup.db.read_view(),
        EnrollmentServices {
            sources: setup.sources.clone(),
            people: setup.people.clone(),
            blobs: setup.blobs.clone(),
            embedder: Arc::new(SpeakerEmbedder::new(counted_speaker, 192).unwrap()),
            vad: counted_vad,
            access: Arc::new(|_, _| true),
            jobs: Arc::new(|_| true),
        },
    )
    .unwrap()
    .with_audio_decoder(decoder.clone());
    let imports: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/import/fixtures.json")).unwrap(),
    )
    .unwrap();
    let wav = imports["samples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "audio_wav")
        .unwrap();
    let mut rows = vec![
        serde_json::json!({"id":"ING-WAV-to-IDN","pcm_path":wav["path"],"pcm_sha256":wav["sha256"],"mime":"audio/wav"}),
    ];
    rows.extend(input["samples"].as_array().unwrap().iter().cloned());
    let mut outcomes = vec![];
    let mut accepted = 0;
    for row in &rows {
        let bytes = std::fs::read(root.join(row["pcm_path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            row["pcm_sha256"].as_str().unwrap()
        );
        let run = RunId::new();
        let mut source = record(&bytes, UseScope::RunOnly { run_id: run });
        if let Some(mime) = row["mime"].as_str() {
            source.mime_type = mime.into();
        }
        source.display_name = "公开FLEURS登记端口测试，人物标签为虚构".into();
        source.provenance = Some(SourceProvenance {
            public_source_url: input["source_url"].as_str().map(String::from),
            license: Some("CC-BY-4.0".into()),
            original_time: OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            simulation_override: Some(source.time.occurred.clone()),
        });
        let source = setup.sources.accept(source, &bytes).unwrap();
        let source = if source.mime_type == "audio/wav" {
            let gate: memoweave_ingestion::importers::ImportCommitGate = Arc::new(|_, _| true);
            let parsed = decoder
                .parse(
                    &source,
                    &bytes,
                    memoweave_ingestion::importers::ImportFormat::Wav,
                    JobId::new(),
                    &AtomicBool::new(false),
                    &gate,
                )
                .unwrap();
            memoweave_ingestion::importers::publish_import(&setup.sources, &source, &parsed, &gate)
                .unwrap()
        } else {
            source
        };
        // Each public recording gets a distinct fictional catalog label. The
        // dataset does not establish that two recordings belong to one person.
        let person = setup.person();
        let cmd = command(&setup, person, &source, false, EntityId::new(), None);
        let start = std::time::Instant::now();
        match store.enroll(&cmd) {
            Ok(receipt) => {
                let samples = store.samples(cmd.profile_id).unwrap();
                let sample = &samples[0];
                assert_eq!(
                    sample.feature.as_ref().unwrap().space.model_identity,
                    speaker.model_identity()
                );
                assert_eq!(sample.vad_model_identity, vad.model_identity());
                assert!(!sample.original_retained);
                assert!(store.sample_audio(receipt.sample_id).is_err());
                let blob: Option<String> = setup
                    .db
                    .read_view()
                    .query(|c| {
                        c.query_row(
                            "SELECT blob_json FROM idn_samples WHERE sample_id=?1",
                            [receipt.sample_id.to_string()],
                            |r| r.get(0),
                        )
                    })
                    .unwrap();
                assert!(blob.is_none());
                let before = actual_calls.load(Ordering::SeqCst);
                for _ in 0..10 {
                    assert_eq!(store.enroll(&cmd).unwrap().sample_id, receipt.sample_id);
                }
                assert_eq!(actual_calls.load(Ordering::SeqCst), before);
                setup.sources.end_run(run).unwrap();
                assert!(
                    setup
                        .sources
                        .raw_bytes(&source.source, &source.use_scope)
                        .is_err()
                );
                assert_eq!(store.profile(cmd.profile_id).unwrap().features.len(), 1);
                outcomes.push(serde_json::json!({"id":row["id"],"accepted":true,"seconds":start.elapsed().as_secs_f64(),"quality":sample.quality,"feature_dimension":sample.feature.as_ref().unwrap().values.len(),"no_sample_audio_blob":true,"transient_input_dropped":true,"ten_replays_same_sample":true}));
                accepted += 1;
            }
            Err(error) => {
                setup.sources.end_run(run).unwrap();
                outcomes.push(
                    serde_json::json!({"id":row["id"],"accepted":false,"reason":error.to_string()}),
                );
            }
        }
        if accepted >= 2 {
            break;
        }
    }
    let report = serde_json::json!({"model_identities":{"vad":vad.model_identity(),"speaker":speaker.model_identity()},"outcomes":outcomes,"accepted":accepted,"source":"Pinned public FLEURS Mandarin recordings. Original times unknown; explicit simulated occurrence.","quality_limit":"SNR is VAD-conditioned signal/noise estimate, not measured ground-truth SNR. Single-speaker review is an explicit test control based on the read-speech corpus, not an automatic overlap classifier.","identity_limit":"Distinct fictional people for each recording, no real identity or cross-recording sameness claim. Public fixture files outside the app profile are retained for repeatable evaluation."});
    std::fs::write(
        root.join("artifacts/identity/real-enrollment.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    vad.unload();
    speaker.unload();
    assert!(
        accepted >= 1,
        "all real recordings rejected; inspect quality report instead of claiming success"
    );
}

#[test]
#[ignore = "Requires revision-3 AMI corpus and actual Silero/CAM++ AppContainer workers"]
fn actual_calibration_enrollment_and_queries_use_real_guarded_workers() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let farfield = std::env::var("MEMOWEAVE_IDN_FARFIELD").as_deref() == Ok("1");
    let crossday = std::env::var("MEMOWEAVE_IDN_CROSSDAY").as_deref() == Ok("1");
    let frozen_review = std::env::var("MEMOWEAVE_IDN_FROZEN_REVIEW").as_deref() == Ok("1");
    if frozen_review {
        assert!(
            crossday,
            "this replay preserves exactly the original cross-day cohort"
        );
        assert!(
            !root
                .join("artifacts/identity/frozen-review/actual-crossday-query.json")
                .exists()
        );
    }
    let pc_render = std::env::var("MEMOWEAVE_IDN_PC_RENDER").as_deref() == Ok("1");
    let pc_dev = std::env::var("MEMOWEAVE_IDN_PC_DEV").as_deref() == Ok("1");
    let pc_regression = std::env::var("MEMOWEAVE_IDN_PC_REGRESSION").as_deref() == Ok("1");
    let android_codec = std::env::var("MEMOWEAVE_IDN_ANDROID_CODEC").as_deref() == Ok("1");
    assert!(
        [
            crossday,
            farfield,
            pc_render,
            pc_dev,
            pc_regression,
            android_codec
        ]
        .into_iter()
        .filter(|b| *b)
        .count()
            <= 1
    );
    let corpus_path = if android_codec {
        "artifacts/identity/calibration/android-corpus.json"
    } else if pc_regression {
        "artifacts/identity/calibration/pc-regression-corpus.json"
    } else if pc_dev {
        "artifacts/identity/calibration/pc-dev-corpus.json"
    } else if pc_render {
        "artifacts/identity/calibration/pc-corpus.json"
    } else if crossday {
        "artifacts/identity/calibration/crossday-corpus.json"
    } else if farfield {
        "artifacts/identity/calibration/farfield-corpus.json"
    } else {
        "artifacts/identity/calibration/corpus.json"
    };
    let corpus: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join(corpus_path)).unwrap()).unwrap();
    assert_eq!(corpus["revision"], 3);
    let policy_bytes = if pc_render || pc_dev || pc_regression || android_codec {
        let path = root
            .join(corpus["device_policy_path"].as_str().unwrap())
            .canonicalize()
            .unwrap();
        assert!(path.starts_with(root.join(".local")));
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            corpus["device_policy_sha256"].as_str().unwrap()
        );
        bytes
    } else {
        std::fs::read(root.join("artifacts/identity/calibration/development-policy.json")).unwrap()
    };
    let policy: MatchingPolicy = serde_json::from_slice(&policy_bytes).unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let vad =
        Arc::new(LocalProvider::open(config_for_install(&root, python.clone(), "vad")).unwrap());
    let speaker =
        Arc::new(LocalProvider::open(config_for_install(&root, python, "speaker")).unwrap());
    let embedder = Arc::new(SpeakerEmbedder::new(speaker.clone(), 192).unwrap());
    assert_eq!(*embedder.space(), policy.space);
    let directory = tempfile::tempdir().unwrap();
    let setup = Setup::new(directory.path());
    let store = EnrollmentStore::new(
        setup.db.module_writer("IDN").unwrap(),
        setup.db.read_view(),
        EnrollmentServices {
            sources: setup.sources.clone(),
            people: setup.people.clone(),
            blobs: setup.blobs.clone(),
            embedder: embedder.clone(),
            vad: vad.clone(),
            access: Arc::new(|_, _| true),
            jobs: Arc::new(|_| true),
        },
    )
    .unwrap();
    let mut people = std::collections::BTreeMap::new();
    let mut profiles = std::collections::BTreeMap::new();
    let mut parent_streams = std::collections::BTreeMap::new();
    let mut sequences = std::collections::BTreeMap::new();
    let device = DeviceId::new();
    let mut enrollment = Vec::new();
    for name in corpus["known_people"].as_array().unwrap() {
        people.insert(name.as_str().unwrap().to_owned(), setup.person());
        profiles.insert(name.as_str().unwrap().to_owned(), EntityId::new());
    }
    let read_source =
        |row: &serde_json::Value,
         parent_streams: &mut std::collections::BTreeMap<String, StreamId>,
         sequences: &mut std::collections::BTreeMap<String, u64>| {
            let raw = std::fs::read(root.join(row["pcm_path"].as_str().unwrap())).unwrap();
            assert_eq!(
                format!("{:x}", Sha256::digest(&raw)),
                row["pcm_sha256"].as_str().unwrap()
            );
            let run = RunId::new();
            let mut r = record(&raw, UseScope::RunOnly { run_id: run });
            let parent = row["recording"].as_str().unwrap().to_owned();
            r.source.device_id = device;
            r.source.stream_id = *parent_streams.entry(parent.clone()).or_default();
            let seq = sequences.entry(parent).or_insert(0);
            *seq += 1;
            r.source.sequence = *seq;
            r.display_name = "公开AMI声学校准片段".into();
            r.time.occurred = OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            };
            let r = setup.sources.accept(r, &raw).unwrap();
            let pcm = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect::<Vec<_>>();
            (r, pcm, raw, run)
        };
    for row in corpus["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["split"] == "enroll")
    {
        let name = row["person"].as_str().unwrap();
        let (source, _, _, run) = read_source(row, &mut parent_streams, &mut sequences);
        let id = profiles[name];
        let expected = store.profile(id).ok().map(|p| p.revision);
        let cmd = command(&setup, people[name], &source, false, id, expected);
        let receipt = store.enroll(&cmd).unwrap();
        assert!(!receipt.original_retained);
        assert!(store.sample_audio(receipt.sample_id).is_err());
        setup.sources.end_run(run).unwrap();
        enrollment.push(serde_json::json!({"id":row["id"],"sample_count":receipt.sample_count,"independent_recordings":receipt.independent_recordings,"voiced_ms":receipt.voiced_ms,"suggested_target_met":receipt.suggested_sample_target_met}));
    }
    let actual_profiles = profiles
        .values()
        .map(|id| store.profile(*id).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(actual_profiles.len(), 3);
    assert!(actual_profiles.iter().all(|p| p.features.len() == 3));
    let gate: IdentityJobGate = Arc::new(|_, _, _| true);
    let mut results = Vec::new();
    let started = std::time::Instant::now();
    for row in corpus["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["split"] != "enroll")
    {
        let (source, pcm, raw, run) = read_source(row, &mut parent_streams, &mut sequences);
        let job = JobId::new();
        let response = vad
            .infer(&InferenceRequest {
                schema_version: 1,
                request_id: job,
                capability: Capability::Vad,
                model_identity: vad.model_identity().into(),
                input_revision: source.revision.clone(),
                source: source.source.clone(),
                epochs: source.epochs.clone(),
                use_scope: source.use_scope.clone(),
                input: InferenceInput::Audio {
                    pcm_f32_base64: STANDARD.encode(&raw),
                    sample_rate: 16000,
                    channels: 1,
                    offset_ms: 0,
                },
            })
            .unwrap();
        let InferenceOutput::Vad {
            segments,
            covered_samples,
        } = response.output
        else {
            panic!("wrong VAD output")
        };
        assert_eq!(covered_samples, pcm.len() as u64);
        let quality = quality::assess_quality(&pcm, &segments, true).unwrap();
        let segment = SpeakerSegment {
            cluster: SpeakerClusterId {
                recording_id: run,
                cluster_id: EntityId::new(),
            },
            evidence: EvidenceRef {
                source: source.source.clone(),
                source_revision: source.revision.clone(),
                locator: EvidenceLocator::Audio {
                    start_sample: 0,
                    end_sample: pcm.len() as u64,
                    sample_rate: 16000,
                    channel: 0,
                },
            },
            recording_device: device,
            quality: quality.clone(),
        };
        let begin = std::time::Instant::now();
        let outcome = embedder
            .extract_for_matching(
                &source,
                &segment,
                &pcm,
                job,
                MatchingJob {
                    live: &gate,
                    policy: &policy,
                },
            )
            .unwrap();
        let (status, predicted, rejection, scores) = match outcome {
            EmbeddingOutcome::Rejected(reason) => {
                (MatchStatus::Unknown, None, Some(reason), vec![])
            }
            EmbeddingOutcome::Ready(feature) => {
                let decision = match_open_set(
                    segment.cluster,
                    &quality,
                    &feature,
                    &actual_profiles,
                    row["domain"].as_str().unwrap(),
                    &policy,
                )
                .unwrap();
                let predicted = decision.identity.person.and_then(|person| {
                    people
                        .iter()
                        .find(|(_, p)| **p == person)
                        .map(|(n, _)| n.clone())
                });
                let scores=decision.identity.candidates.iter().map(|candidate|serde_json::json!({"person":people.iter().find(|(_,person)|**person==candidate.person).map(|(name,_)|name),"cosine":candidate.cosine})).collect::<Vec<_>>();
                (
                    decision.identity.status,
                    predicted,
                    decision.identity.rejection,
                    scores,
                )
            }
        };
        results.push(serde_json::json!({"id":row["id"],"split":row["split"],"known":row["known"],"truth":row["person"],"status":status,"predicted":predicted,"rejection":rejection,"quality":quality,"acoustic_only_scores":scores,"matching_ms":begin.elapsed().as_secs_f64()*1000.}));
        setup.sources.end_run(run).unwrap();
    }
    let output = serde_json::json!({"policy":policy,"enrollment":enrollment,"profiles":actual_profiles,"rows":results,"elapsed_seconds":started.elapsed().as_secs_f64(),"scope":"Actual SQLCipher/ING/MEM/EnrollmentStore and AppContainer Silero/CAM++ query matching. Consent witnesses are explicit authored research controls, not natural users; public source excerpts only. Each parent recording shares one stream identity, so clips cannot inflate independent recording counts."});
    let output_path = if frozen_review {
        "artifacts/identity/frozen-review/actual-crossday-query.json"
    } else if android_codec {
        "artifacts/identity/calibration/actual-android-query.json"
    } else if pc_regression {
        "artifacts/identity/calibration/actual-pc-regression-query.json"
    } else if pc_dev {
        "artifacts/identity/calibration/actual-pc-dev-query.json"
    } else if pc_render {
        "artifacts/identity/calibration/actual-pc-query.json"
    } else if crossday {
        "artifacts/identity/calibration/actual-crossday-query.json"
    } else if farfield {
        "artifacts/identity/calibration/actual-farfield-query.json"
    } else {
        "artifacts/identity/calibration/actual-enrollment-query.json"
    };
    std::fs::write(
        root.join(output_path),
        serde_json::to_vec_pretty(&output).unwrap(),
    )
    .unwrap();
    vad.unload();
    speaker.unload();
    println!(
        "IDN_ACTUAL_CORPUS actual_appcontainer_vad_cam=true actual_sqlcipher_enrollment=true people={} samples={} queries={} transient_pcm_dropped=true elapsed_seconds={:.3}",
        people.len(),
        enrollment.len(),
        results.len(),
        started.elapsed().as_secs_f64()
    );
}
