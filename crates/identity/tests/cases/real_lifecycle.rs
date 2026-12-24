//! Small actual-worker control/erasure regression, separate from quality fitting.
use super::*;
use memoweave_domain::ports::*;
use memoweave_identity::lifecycle::*;
pub(super) struct CountActual {
    pub(super) provider: Arc<LocalProvider>,
    pub(super) calls: Arc<AtomicUsize>,
}
impl ModelProvider for CountActual {
    fn capability(&self) -> Capability {
        self.provider.capability()
    }
    fn model_identity(&self) -> &str {
        self.provider.model_identity()
    }
    fn infer(&self, request: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.provider.infer(request)
    }
}
#[test]
#[ignore = "requires pinned public AMI strict enrollment and actual local AppContainer VAD/CAM++"]
fn actual_workers_enroll_then_raw_delete_source_rebuild_and_feature_erase_without_new_inference() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let started = std::time::Instant::now();
    let corpus_bytes =
        std::fs::read(root.join("artifacts/identity/calibration/corpus.json")).unwrap();
    let corpus: serde_json::Value = serde_json::from_slice(&corpus_bytes).unwrap();
    assert_eq!(corpus["revision"], 3);
    let rows = corpus["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["split"] == "enroll")
        .take(3)
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r["person"] == rows[0]["person"]));
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let vad =
        Arc::new(LocalProvider::open(config_for_install(&root, python.clone(), "vad")).unwrap());
    let cam = Arc::new(LocalProvider::open(config_for_install(&root, python, "speaker")).unwrap());
    let calls = Arc::new(AtomicUsize::new(0));
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let person = setup.person();
    let profile = EntityId::new();
    let enrollment = Arc::new(
        EnrollmentStore::new(
            setup.db.module_writer("IDN").unwrap(),
            setup.db.read_view(),
            EnrollmentServices {
                sources: setup.sources.clone(),
                people: setup.people.clone(),
                blobs: setup.blobs.clone(),
                embedder: Arc::new(
                    SpeakerEmbedder::new(
                        Arc::new(CountActual {
                            provider: cam.clone(),
                            calls: calls.clone(),
                        }),
                        192,
                    )
                    .unwrap(),
                ),
                vad: Arc::new(CountActual {
                    provider: vad.clone(),
                    calls: calls.clone(),
                }),
                access: Arc::new(|_, _| true),
                jobs: Arc::new(|_| true),
            },
        )
        .unwrap()
        .with_voice_control_gate(Arc::new(|_| true))
        .with_voice_lifecycle_gate(Arc::new(|_| true)),
    );
    let mut sources = vec![];
    let mut receipts = vec![];
    let mut expected = None;
    let publisher_dates = rows
        .iter()
        .map(|row| row["original_date_only"].clone())
        .collect::<Vec<_>>();
    for row in &rows {
        let bytes = std::fs::read(root.join(row["pcm_path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            row["pcm_sha256"].as_str().unwrap()
        );
        let mut metadata = record(&bytes, UseScope::LongTerm);
        metadata.provenance = Some(SourceProvenance {
            public_source_url: None,
            license: corpus["sources"][row["recording"].as_str().unwrap()]["license"]
                .as_str()
                .map(str::to_owned),
            original_time: OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            simulation_override: Some(metadata.time.occurred.clone()),
        });
        let source = setup.sources.accept(metadata, &bytes).unwrap();
        let receipt = enrollment
            .enroll(&command(&setup, person, &source, true, profile, expected))
            .unwrap();
        expected = Some(receipt.profile_revision.clone());
        sources.push(source);
        receipts.push(receipt)
    }
    assert_eq!(enrollment.profile(profile).unwrap().features.len(), 3);
    let before = calls.load(Ordering::SeqCst);
    assert_eq!(before, 6);
    let metadata = Arc::new(
        EnrollmentStore::open_metadata(
            setup.db.module_writer("IDN").unwrap(),
            setup.db.read_view(),
            EnrollmentMetadataServices {
                sources: setup.sources.clone(),
                people: setup.people.clone(),
                blobs: setup.blobs.clone(),
                access: Arc::new(|_, _| true),
                jobs: Arc::new(|_| false),
            },
        )
        .unwrap()
        .with_voice_lifecycle_gate(Arc::new(|_| true)),
    );
    let port = IdentityLifecyclePort {
        identities: Arc::new(super::revision_cases::store(&setup)),
        enrollment: metadata,
        gate: Arc::new(|_| true),
    };
    let query = corpus["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "test-ES2002c-1-0052000")
        .unwrap();
    assert_eq!(query["person"], rows[0]["person"]);
    assert!(
        rows.iter()
            .all(|row| row["recording"] != query["recording"])
    );
    let policy_bytes =
        std::fs::read(root.join("artifacts/identity/calibration/development-policy.json")).unwrap();
    let policy: MatchingPolicy = serde_json::from_slice(&policy_bytes).unwrap();
    let query_calls = Arc::new(AtomicUsize::new(0));
    let query_vad = CountActual {
        provider: vad.clone(),
        calls: query_calls.clone(),
    };
    let query_embedder = SpeakerEmbedder::new(
        Arc::new(CountActual {
            provider: cam.clone(),
            calls: query_calls.clone(),
        }),
        192,
    )
    .unwrap();
    let (_, segment, feature) = super::actual_review_cases::extract_corpus_query(
        &root,
        query,
        &setup.sources,
        &query_vad,
        &query_embedder,
        &policy,
    );
    assert_eq!(query_calls.load(Ordering::SeqCst), 2);
    let profile_ids = [profile];
    let match_query = || {
        port.enrollment.match_current(
            CurrentMatchRequest {
                segment: &segment,
                feature: &feature,
                profile_ids: &profile_ids,
                scope: &UseScope::LongTerm,
                domain: query["domain"].as_str().unwrap(),
                policy: &policy,
            },
            &|| true,
        )
    };
    let initial = match_query().unwrap();
    assert_eq!(initial.identity.status, MatchStatus::AutoMatched);
    assert_eq!(initial.identity.person, Some(person));
    assert!(enrollment.sample_audio(receipts[0].sample_id).is_ok());
    let reassess = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Reindex,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            allowed_sources: vec![sources[0].source.clone()],
            purpose: "actual-local-voice-profile-proof-reassessment".into(),
        },
        targets: vec![sources[0].source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let reassessment_start = std::time::Instant::now();
    assert!(port.apply(&reassess).unwrap().complete);
    let reassessment_ms = reassessment_start.elapsed().as_secs_f64() * 1000.;
    let checked:(bool,i64,i64)=setup.db.read_view().query(|db|db.query_row("SELECT complete,profiles_checked,profiles_usable FROM idn_lifecycle_operations WHERE operation_id=?1",[reassess.operation_id.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))).unwrap();
    assert_eq!(checked, (true, 1, 1));
    assert_eq!(calls.load(Ordering::SeqCst), before);
    assert_eq!(
        enrollment.profile(profile).unwrap().revision,
        expected.clone().unwrap()
    );
    let intent = VoiceControlIntent {
        operation: RunId::new(),
        expected_profile: expected.unwrap(),
        action: VoiceControlAction::DeleteSampleOriginal {
            sample_id: receipts[0].sample_id,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let control = VoiceControlCommand {
        confirmation: super::revision_cases::proof(
            &setup,
            &voice_control_text(&intent),
            UseScope::LongTerm,
        ),
        intent,
    };
    enrollment.control_voice(&control).unwrap();
    assert!(enrollment.sample_audio(receipts[0].sample_id).is_err());
    assert_eq!(enrollment.profile(profile).unwrap().features.len(), 3);
    let after_raw_delete = match_query().unwrap();
    assert_eq!(after_raw_delete.identity.status, initial.identity.status);
    assert_eq!(after_raw_delete.identity.person, initial.identity.person);
    let deletion = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![sources[1].source.clone()],
            purpose: "explicit-public-research-lifecycle".into(),
        },
        targets: vec![sources[1].source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    enrollment.cleanup_voice_sources(&deletion).unwrap();
    setup.sources.apply(&deletion).unwrap();
    let remaining = enrollment.profile(profile).unwrap();
    assert_eq!(remaining.features.len(), 2);
    assert!(
        !remaining
            .enrollment_sample_ids
            .contains(&receipts[1].sample_id)
    );
    let intent = VoiceControlIntent {
        operation: RunId::new(),
        expected_profile: remaining.revision,
        action: VoiceControlAction::RevokeProfileFeatures {
            profile_id: profile,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 2,
        },
    };
    let revoke = VoiceControlCommand {
        confirmation: super::revision_cases::proof(
            &setup,
            &voice_control_text(&intent),
            UseScope::LongTerm,
        ),
        intent,
    };
    let result = enrollment.control_voice(&revoke).unwrap();
    assert_eq!(result.removed_features, 2);
    assert!(enrollment.profile(profile).is_err());
    assert!(matches!(match_query(), Err(IdentityError::Revoked)));
    let independent_original = enrollment.sample_audio(receipts[2].sample_id).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(independent_original.as_slice())),
        rows[2]["pcm_sha256"].as_str().unwrap()
    );
    for _ in 0..10 {
        enrollment.control_voice(&revoke).unwrap();
        enrollment.cleanup_voice_sources(&deletion).unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), before);
    assert_eq!(query_calls.load(Ordering::SeqCst), 2);
    assert!(matches!(match_query(), Err(IdentityError::Revoked)));
    let erased:i64=setup.db.read_view().query(|c|c.query_row("SELECT count(*) FROM idn_samples WHERE json_extract(record_json,'$.feature') IS NOT NULL",[],|r|r.get(0))).unwrap();
    assert_eq!(erased, 0);
    let report = serde_json::json!({"actual_appcontainer_vad_cam":true,"actual_sqlcipher":true,"corpus_sha256":format!("{:x}",Sha256::digest(&corpus_bytes)),"model_identity":cam.model_identity(),"strict_enrollments":3,"actual_inferences_before_cleanup":before,"new_inferences_during_controls_and_ten_replays":calls.load(Ordering::SeqCst)-before,"raw_delete_retained_features":3,"whole_source_rebuild_remaining_features":2,"feature_erasure_remaining_vectors":erased,"independent_original_still_readable":true,"elapsed_seconds":started.elapsed().as_secs_f64(),"scope":"Explicit authored research consent; public AMI. Actual local workers and encrypted storage. No natural user consent or matching accuracy claim."});
    let mut report = report;
    report["actual_profile_reassessment"] = serde_json::json!({"profiles_checked":1,"profiles_usable":1,"sample_proofs":3,"elapsed_ms":reassessment_ms,"new_inference":false,"native_profile_revision_unchanged":true,"reassessment_store_models_configured":0});
    report["current_match_probe"] = serde_json::json!({
        "query_id": query["id"],
        "query_sha256": query["pcm_sha256"],
        "publisher_date_only": query["original_date_only"],
        "policy_sha256": format!("{:x}", Sha256::digest(&policy_bytes)),
        "separate_recording_from_enrollment": true,
        "inferences_for_query_preparation": 2,
        "initial_status": initial.identity.status,
        "after_original_deletion": after_raw_delete.identity.status,
        "after_feature_revocation": "revoked",
        "independent_original_sha256_matches_fixture": true,
        "new_inferences_during_rematching_or_control": 0,
        "scope": "Previously known diagnostic clip from a separate recording; no new matching quality claim."
    });
    report["publisher_dates_only"] = serde_json::json!(publisher_dates);
    report["date_scope"] = serde_json::json!(
        "Publisher date-only strings preserved; exact original instant unavailable in this slice. SourceRecord test occurrence is an explicit simulation_override, not a claimed new natural recording."
    );
    let output = if let Some(output) = std::env::var_os("MEMOWEAVE_IDN_LIFECYCLE_REPORT") {
        let output = std::path::PathBuf::from(output);
        assert!(!output.exists(), "preserve earlier lifecycle results");
        output
    } else if std::env::var("MEMOWEAVE_IDN_REVIEW_CONTROLS").as_deref() == Ok("1") {
        let output = root.join("artifacts/identity/frozen-review/current-lifecycle.json");
        assert!(!output.exists(), "preserve earlier lifecycle results");
        output
    } else {
        root.join("artifacts/identity/feedback-native.json")
    };
    std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    println!("IDN_ACTUAL_LIFECYCLE {report}");
    vad.unload();
    cam.unload();
}
