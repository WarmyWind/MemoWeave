//! Actual VAD/CAM++ and encrypted stores, followed by explicit user-command
//! controls. This is not a native settings interaction or new blind benchmark.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_identity::revisions::*;
use std::collections::BTreeMap;

pub(super) fn extract_corpus_query(
    root: &std::path::Path,
    query: &serde_json::Value,
    sources: &SourceStore,
    vad: &dyn ModelProvider,
    embedder: &SpeakerEmbedder,
    policy: &MatchingPolicy,
) -> (SourceRecord, SpeakerSegment, VoiceFeature) {
    let bytes = std::fs::read(root.join(query["pcm_path"].as_str().unwrap())).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        query["pcm_sha256"].as_str().unwrap()
    );
    let source = sources
        .accept(record(&bytes, UseScope::LongTerm), &bytes)
        .unwrap();
    let pcm = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect::<Vec<_>>();
    let job = JobId::new();
    let result = vad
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
                pcm_f32_base64: STANDARD.encode(&bytes),
                sample_rate: 16000,
                channels: 1,
                offset_ms: 0,
            },
        })
        .unwrap();
    let InferenceOutput::Vad {
        segments,
        covered_samples,
    } = result.output
    else {
        panic!("wrong actual VAD output")
    };
    assert_eq!(covered_samples, pcm.len() as u64);
    // Single-speaker ground truth is supplied by the public corpus.
    let quality = quality::assess_quality(&pcm, &segments, true).unwrap();
    let segment = SpeakerSegment {
        cluster: SpeakerClusterId {
            recording_id: RunId::new(),
            cluster_id: EntityId::new(),
        },
        recording_device: source.source.device_id,
        quality,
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
    };
    let gate: IdentityJobGate = Arc::new(|_, _, _| true);
    let EmbeddingOutcome::Ready(feature) = embedder
        .extract_for_matching(
            &source,
            &segment,
            &pcm,
            job,
            MatchingJob {
                live: &gate,
                policy,
            },
        )
        .unwrap()
    else {
        panic!("expected an eligible public query")
    };
    (source, segment, feature)
}

#[test]
#[ignore = "requires original AMI cross-day corpus and actual local VAD/CAM++; module review controls, not GUI"]
fn actual_rejected_identity_review_does_not_train_or_overwrite_manual_selection() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let output = std::env::var_os("MEMOWEAVE_IDN_REVIEW_REPORT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("artifacts/identity/frozen-review/current-review.json"));
    assert!(
        !output.exists(),
        "preserve the original interaction control"
    );
    let corpus: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/identity/calibration/crossday-corpus.json")).unwrap(),
    )
    .unwrap();
    let policy: MatchingPolicy = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/identity/calibration/development-policy.json"))
            .unwrap(),
    )
    .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let vad =
        Arc::new(LocalProvider::open(config_for_install(&root, python.clone(), "vad")).unwrap());
    let cam = Arc::new(LocalProvider::open(config_for_install(&root, python, "speaker")).unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted_vad = Arc::new(real_lifecycle_cases::CountActual {
        provider: vad.clone(),
        calls: calls.clone(),
    });
    let embedder = Arc::new(
        SpeakerEmbedder::new(
            Arc::new(real_lifecycle_cases::CountActual {
                provider: cam.clone(),
                calls: calls.clone(),
            }),
            192,
        )
        .unwrap(),
    );
    let folder = tempfile::tempdir().unwrap();
    let setup = Setup::new(folder.path());
    let store = EnrollmentStore::new(
        setup.db.module_writer("IDN").unwrap(),
        setup.db.read_view(),
        EnrollmentServices {
            sources: setup.sources.clone(),
            people: setup.people.clone(),
            blobs: setup.blobs.clone(),
            embedder: embedder.clone(),
            vad: counted_vad.clone(),
            access: Arc::new(|_, _| true),
            jobs: Arc::new(|_| true),
        },
    )
    .unwrap();
    let mut people = BTreeMap::new();
    let mut profiles = BTreeMap::new();
    let mut streams = BTreeMap::new();
    let mut sequence = 0;
    for name in corpus["known_people"].as_array().unwrap() {
        let name = name.as_str().unwrap();
        people.insert(name.to_owned(), setup.person());
        profiles.insert(name.to_owned(), EntityId::new());
    }
    let mut insufficient = vec![];
    for row in corpus["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["split"] == "enroll")
    {
        let bytes = std::fs::read(root.join(row["pcm_path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            row["pcm_sha256"].as_str().unwrap()
        );
        let mut metadata = record(&bytes, UseScope::LongTerm);
        sequence += 1;
        metadata.source.stream_id = *streams
            .entry(row["recording"].as_str().unwrap().to_owned())
            .or_insert_with(StreamId::new);
        metadata.source.sequence = sequence;
        let source = setup.sources.accept(metadata, &bytes).unwrap();
        let name = row["person"].as_str().unwrap();
        let profile = profiles[name];
        let expected = store.profile(profile).ok().map(|p| p.revision);
        store
            .enroll(&command(
                &setup,
                people[name],
                &source,
                false,
                profile,
                expected,
            ))
            .unwrap();
        let review = store.review_profile(profile).unwrap();
        if review.sample_count == 1 {
            assert!(!review.suggested_sample_target_met);
            insufficient.push(review);
        }
    }
    assert_eq!(insufficient.len(), 3);
    let before_profiles = profiles
        .values()
        .map(|p| store.profile(*p).unwrap())
        .collect::<Vec<_>>();
    // A preserved difficult case from the original report, selected for a
    // diagnostic interaction; it is not counted as new held-out accuracy.
    let query = corpus["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "crossday-test-IN1005-2-25984000")
        .unwrap();
    let (source, segment, feature) = extract_corpus_query(
        &root,
        query,
        &setup.sources,
        counted_vad.as_ref(),
        &embedder,
        &policy,
    );
    let cluster = segment.cluster;
    let quality = &segment.quality;
    let decision = match_open_set(
        cluster,
        quality,
        &feature,
        &before_profiles,
        query["domain"].as_str().unwrap(),
        &policy,
    )
    .unwrap();
    assert_eq!(decision.identity.status, MatchStatus::NeedsReview);
    assert!(decision.identity.person.is_none());
    let identities = revision_cases::store(&setup);
    let original = IdentityObservation {
        operation: RunId::new(),
        segment: segment.clone(),
        decision: decision.identity.clone(),
        expected_revision: None,
        use_scope: UseScope::LongTerm,
        epochs: source.epochs.clone(),
    };
    let first = identities.observe(original.clone()).unwrap();
    let intent = IdentityCorrectionIntent {
        operation: RunId::new(),
        cluster,
        segment: segment.evidence.clone(),
        expected_revision: Some(first.revision),
        action: IdentityCorrectionAction::Assign {
            person: people["MIO043"],
        },
        use_scope: UseScope::LongTerm,
        epochs: source.epochs.clone(),
    };
    let confirmation = revision_cases::proof(&setup, &correction_text(&intent), UseScope::LongTerm);
    let corrected = identities
        .correct(IdentityCorrectionCommand {
            intent,
            confirmation,
        })
        .unwrap();
    let inference_count = calls.load(Ordering::SeqCst);
    for _ in 0..10 {
        identities.observe(original.clone()).unwrap();
    }
    let mut late = original.clone();
    late.operation = RunId::new();
    late.expected_revision = Some(corrected.revision.clone());
    assert!(identities.observe(late).unwrap().automatic_update_ignored);
    let current = identities
        .current(cluster, &segment.evidence, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(current.decision.status, MatchStatus::UserConfirmed);
    assert_eq!(current.decision.person, Some(people["MIO043"]));
    assert!(!current.decision.can_authorize());
    assert_eq!(current.revision, corrected.revision);
    for before in &before_profiles {
        let after = store.profile(before.profile_id).unwrap();
        assert_eq!(after.revision, before.revision);
        assert_eq!(after.enrollment_sample_ids, before.enrollment_sample_ids);
    }
    assert_eq!(calls.load(Ordering::SeqCst), inference_count);
    let report = serde_json::json!({"actual_local_VAD_CAM":true,"actual_SQLCipher":true,"strict_enrollments":9,"insufficient_first_profiles":insufficient,"actual_query_id":query["id"],"actual_query_sha256":query["pcm_sha256"],"initial_status":decision.identity.status,"initial_person_asserted":decision.identity.person.is_some(),"actual_quality":quality,"manual_status":current.decision.status,"manual_person_is_explicit_selection":true,"old_replays":10,"late_new_operation_ignored":true,"enrollment_revisions_and_samples_unchanged":true,"actual_inferences":inference_count,"new_inferences_during_manual_controls":0,"scope":"Actual frozen public AMI voices and local inference. User-command witnesses and authority gates are explicit module controls, not natural-user consent or native GUI interactions. Diagnostic case is chosen from the preserved old failures, not new benchmark evidence.","MVP_complete":false});
    std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    vad.unload();
    cam.unload();
}
