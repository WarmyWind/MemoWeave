use super::*;
use memoweave_domain::ports::*;
fn reindex(source: &SourceRef) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Reindex,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            allowed_sources: vec![source.clone()],
            purpose: "controlled-identity-proof-reassessment".into(),
        },
        targets: vec![source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}
fn stats(setup: &Setup, c: &LifecycleCommand) -> (bool, i64, i64, i64, i64) {
    setup.db.read_view().query(|db|db.query_row("SELECT complete,identity_checked,identity_usable,profiles_checked,profiles_usable FROM idn_lifecycle_operations WHERE operation_id=?1",[c.operation_id.to_string()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))).unwrap()
}
fn rows(setup: &Setup, table: &str, column: &str) -> Vec<String> {
    setup
        .db
        .read_view()
        .query(|db| {
            db.query_map(
                &format!("SELECT {column} FROM {table} ORDER BY {column}"),
                [],
                |r| r.get(0),
            )
        })
        .unwrap()
}

fn expire_fixture_text(setup: &Setup, source: &SourceRef) -> DependentTextExpiryReceipt {
    let target = source.clone();
    let owner = SourceStore::new(
        setup.db.module_writer("ING").unwrap(),
        setup.db.read_view(),
        setup.blobs.clone(),
        Arc::new(|_, _| true),
    )
    .with_text_retention_gate(Arc::new(move |record| record.source != target));
    let deadline = chrono::Utc::now().timestamp_millis();
    let due = |candidate: &SourceRef, at| candidate == source && at == deadline;
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    owner
        .expire_text_if_due(source, deadline, epochs.clone(), due)
        .unwrap();
    owner
        .expire_dependent_text_if_due(source, deadline, epochs, due)
        .unwrap()
}

#[test]
fn expiring_identity_feedback_preserves_newer_confirmation_and_rechecks_each_independent_rejection()
{
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let wrong = setup.person();
    let other = setup.person();
    let right = setup.person();
    let identities = Arc::new(store(&setup));
    let port = IdentityLifecyclePort {
        identities: identities.clone(),
        enrollment: Arc::new(setup.store()),
        gate: Arc::new(|_| true),
    };
    let observation = observation(&setup, wrong, UseScope::LongTerm);
    let segment = &observation.segment;
    let current = || {
        identities
            .current(segment.cluster, &segment.evidence, &UseScope::LongTerm)
            .unwrap()
    };
    let start = identities.observe(observation.clone()).unwrap();
    let first = correction(
        &setup,
        &observation,
        start.revision,
        IdentityCorrectionAction::Reject { person: wrong },
    );
    let second = correction(
        &setup,
        &observation,
        identities.correct(first.clone()).unwrap().revision,
        IdentityCorrectionAction::Reject { person: other },
    );
    let assignment = correction(
        &setup,
        &observation,
        identities.correct(second.clone()).unwrap().revision,
        IdentityCorrectionAction::Assign { person: right },
    );
    identities.correct(assignment.clone()).unwrap();
    assert_eq!(current().rejected_people, [wrong, other]);

    for (proof, expected) in [
        (&first.confirmation, vec![other]),
        (&second.confirmation, vec![]),
    ] {
        let ingress = expire_fixture_text(&setup, &proof.source);
        let targets = [(
            ingress.source,
            ingress.deadline_ms,
            ingress.affected.as_slice(),
        )];
        let seq = setup.db.memory_seq().unwrap();
        assert!(
            port.expire_text_if_due(&targets, observation.epochs.clone(), || false)
                .is_err()
        );
        assert_eq!(setup.db.memory_seq().unwrap(), seq);
        port.expire_text_if_due(&targets, observation.epochs.clone(), || true)
            .unwrap();
        let updated = current();
        assert_eq!(updated.rejected_people, expected);
        assert_eq!(updated.decision.person, Some(right));
        assert_eq!(
            updated.confirmation.as_ref(),
            Some(&assignment.confirmation)
        );
        assert!(
            rows(&setup, "idn_identity_history", "record_json")
                .iter()
                .all(|row| !row.contains(&proof.source.stream_id.to_string()))
        );
        let seq = setup.db.memory_seq().unwrap();
        port.expire_text_if_due(&targets, observation.epochs.clone(), || true)
            .unwrap();
        assert_eq!(setup.db.memory_seq().unwrap(), seq);
    }
    let ingress = expire_fixture_text(&setup, &assignment.confirmation.source);
    assert!(
        identities
            .current(segment.cluster, &segment.evidence, &UseScope::LongTerm)
            .is_err()
    );
    let targets = [(
        ingress.source,
        ingress.deadline_ms,
        ingress.affected.as_slice(),
    )];
    port.expire_text_if_due(&targets, observation.epochs, || true)
        .unwrap();
    let reset = current();
    assert_eq!(reset.decision.status, MatchStatus::NeedsReview);
    assert!(
        reset.manually_corrected && reset.decision.person.is_none() && reset.confirmation.is_none()
    );
    assert!(
        setup
            .sources
            .display_raw_bytes(&segment.evidence.source, &UseScope::LongTerm)
            .is_ok()
    );
}

#[test]
fn expired_enrollment_consent_rebuilds_voice_profile_from_the_remaining_saved_sample() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let person = setup.person();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let b = audio(&setup.sources, UseScope::LongTerm, 210.);
    let enrollment = Arc::new(setup.store());
    let port = IdentityLifecyclePort {
        identities: Arc::new(store(&setup)),
        enrollment: enrollment.clone(),
        gate: Arc::new(|_| true),
    };
    let profile = EntityId::new();
    let first = command(&setup, person, &a, true, profile, None);
    let added = enrollment.enroll(&first).unwrap();
    let second = command(
        &setup,
        person,
        &b,
        false,
        profile,
        Some(added.profile_revision.clone()),
    );
    enrollment.enroll(&second).unwrap();
    assert_eq!(enrollment.profile(profile).unwrap().features.len(), 2);
    let original = setup
        .sources
        .display_raw_bytes(&a.source, &UseScope::LongTerm)
        .unwrap();
    let calls = setup.calls.load(Ordering::SeqCst);

    let sound = expire_fixture_text(&setup, &a.source);
    let direct = [(sound.source, sound.deadline_ms, sound.affected.as_slice())];
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    port.expire_text_if_due(&direct, epochs.clone(), || true)
        .unwrap();
    assert_eq!(enrollment.profile(profile).unwrap().features.len(), 2);
    let consent = expire_fixture_text(&setup, &first.consent_witness.source);
    let target = [(
        consent.source,
        consent.deadline_ms,
        consent.affected.as_slice(),
    )];
    assert!(enrollment.profile(profile).is_err());
    port.expire_text_if_due(&target, epochs.clone(), || true)
        .unwrap();
    let stored = enrollment.samples(profile).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].consent_witness, second.consent_witness);
    assert!(
        rows(&setup, "idn_profile_history", "profile_json")
            .iter()
            .all(|row| !row.contains(&added.sample_id.to_string()))
    );
    assert!(rows(&setup, "idn_voice_pending_blobs", "blob_json").is_empty());
    assert_eq!(
        setup
            .sources
            .display_raw_bytes(&a.source, &UseScope::LongTerm)
            .unwrap(),
        original
    );
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    let seq = setup.db.memory_seq().unwrap();
    port.expire_text_if_due(&target, epochs, || true).unwrap();
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    drop(port);
    drop(enrollment);
    drop(setup);
    let reopened = Setup::new(temp.path());
    assert_eq!(reopened.store().profile(profile).unwrap().features.len(), 1);
}

#[test]
fn actual_current_manual_identity_and_feature_proofs_are_checked_without_rewriting_or_inference() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let person = setup.person();
    let identities = Arc::new(store(&setup));
    let enrollment = Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true)));
    let observation = observation(&setup, person, UseScope::LongTerm);
    let observed = identities.observe(observation.clone()).unwrap();
    let manual = identities
        .correct(correction(
            &setup,
            &observation,
            observed.revision,
            IdentityCorrectionAction::Assign { person },
        ))
        .unwrap();
    let audio = setup
        .sources
        .current(&observation.segment.evidence.source, &UseScope::LongTerm)
        .unwrap();
    let cmd = command(&setup, person, &audio, false, EntityId::new(), None);
    enrollment.enroll(&cmd).unwrap();
    let port = IdentityLifecyclePort {
        identities: identities.clone(),
        enrollment: enrollment.clone(),
        gate: Arc::new(|_| true),
    };
    let c = reindex(&audio.source);
    let native = rows(&setup, "idn_identity_history", "record_json");
    let profiles = rows(&setup, "idn_profiles", "current_json");
    let calls = setup.calls.load(Ordering::SeqCst);
    assert!(port.apply(&c).unwrap().complete);
    assert_eq!(stats(&setup, &c), (true, 1, 1, 1, 1));
    assert_eq!(rows(&setup, "idn_identity_history", "record_json"), native);
    assert_eq!(rows(&setup, "idn_profiles", "current_json"), profiles);
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    assert_eq!(
        identities
            .current(
                observation.segment.cluster,
                &observation.segment.evidence,
                &UseScope::LongTerm
            )
            .unwrap()
            .revision,
        manual.revision
    );
    let seq = setup.db.memory_seq().unwrap();
    port.apply(&c).unwrap();
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    let mut conflict = c.clone();
    conflict.action = LifecycleAction::Delete;
    assert!(port.apply(&conflict).is_err());
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    assert!(
        identities
            .current(
                observation.segment.cluster,
                &observation.segment.evidence,
                &UseScope::LongTerm
            )
            .is_ok()
    );
    assert!(enrollment.profile(cmd.profile_id).is_ok());
    let mut binary = c.clone();
    binary.operation_id = RunId::new();
    binary.action = LifecycleAction::Delete;
    binary.artifacts = LifecycleArtifacts::BinaryOnly;
    port.apply(&binary).unwrap();
    setup.sources.apply(&binary).unwrap();
    let mut after = c.clone();
    after.operation_id = RunId::new();
    port.apply(&after).unwrap();
    assert_eq!(stats(&setup, &after), (true, 1, 1, 1, 1));
    assert!(enrollment.profile(cmd.profile_id).is_ok());
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    println!(
        "IDN_REASSESS actual_sqlcipher=true controlled_acoustic_result=true native_identity_history_unchanged=true native_profiles_unchanged=true original_expiry_does_not_revoke_features=true no_new_inference=true conflict_ram_pollution=false"
    );
}
#[test]
fn stale_consent_is_actually_rechecked_and_cannot_revive_features_or_reassign_identity() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let person = setup.person();
    let identities = Arc::new(store(&setup));
    let enrollment = Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true)));
    let audio = audio(&setup.sources, UseScope::LongTerm, 200.);
    let cmd = command(&setup, person, &audio, false, EntityId::new(), None);
    enrollment.enroll(&cmd).unwrap();
    let calls = setup.calls.load(Ordering::SeqCst);
    let old = setup
        .sources
        .current(&cmd.consent_witness.source, &UseScope::LongTerm)
        .unwrap();
    setup
        .sources
        .publish_representation(
            &old.source,
            &old.revision,
            RepresentationView {
                source: old.source.clone(),
                revision: old.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: "已撤回这份受控声纹同意".into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    let before = rows(&setup, "idn_profiles", "current_json");
    let c = reindex(&cmd.consent_witness.source);
    let port = IdentityLifecyclePort {
        identities,
        enrollment: enrollment.clone(),
        gate: Arc::new(|_| true),
    };
    assert!(port.apply(&c).unwrap().complete);
    assert_eq!(stats(&setup, &c), (true, 0, 0, 1, 0));
    assert!(enrollment.profile(cmd.profile_id).is_err());
    assert_eq!(rows(&setup, "idn_profiles", "current_json"), before);
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    let cold = IdentityLifecyclePort {
        identities: Arc::new(store(&setup)),
        enrollment: Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true))),
        gate: Arc::new(|_| true),
    };
    let seq = setup.db.memory_seq().unwrap();
    cold.apply(&c).unwrap();
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    assert!(cold.enrollment.profile(cmd.profile_id).is_err());
}
#[test]
fn final_authority_loss_cannot_record_reassessment_completion() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let audio = audio(&setup.sources, UseScope::LongTerm, 200.);
    let calls = Arc::new(AtomicUsize::new(0));
    let n = calls.clone();
    let identities = Arc::new(store(&setup));
    let enrollment = Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true)));
    let port = IdentityLifecyclePort {
        identities: identities.clone(),
        enrollment: enrollment.clone(),
        gate: Arc::new(move |_| n.fetch_add(1, Ordering::SeqCst) < 9),
    };
    let c = reindex(&audio.source);
    assert!(port.apply(&c).is_err());
    assert!(calls.load(Ordering::SeqCst) >= 10);
    assert_eq!(stats(&setup, &c), (false, 0, 0, 0, 0));
    let current = IdentityLifecyclePort {
        identities,
        enrollment,
        gate: Arc::new(|_| true),
    };
    assert!(current.apply(&c).unwrap().complete);
    assert_eq!(stats(&setup, &c), (true, 0, 0, 0, 0));
    let seq = setup.db.memory_seq().unwrap();
    let mut bad = c;
    bad.operation_id = RunId::new();
    bad.targets.clear();
    assert!(current.apply(&bad).is_err());
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
}
#[test]
fn run_only_reassessment_and_mismatched_source_graph_are_rejected_before_writes() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let source = audio(
        &setup.sources,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
        200.,
    );
    let port = IdentityLifecyclePort {
        identities: Arc::new(store(&setup)),
        enrollment: Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true))),
        gate: Arc::new(|_| true),
    };
    let c = reindex(&source.source);
    let seq = setup.db.memory_seq().unwrap();
    assert!(port.apply(&c).is_err());
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    let other_temp = tempfile::tempdir().unwrap();
    let other = Setup::new(other_temp.path());
    let wrong = IdentityLifecyclePort {
        identities: port.identities,
        enrollment: Arc::new(other.store().with_voice_lifecycle_gate(Arc::new(|_| true))),
        gate: Arc::new(|_| true),
    };
    assert!(!wrong.capabilities().reassess);
    assert!(wrong.apply(&c).is_err());
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
}
#[test]
fn existing_voice_data_can_be_rechecked_and_erased_with_no_inference_models_configured() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let person = setup.person();
    let source = audio(&setup.sources, UseScope::LongTerm, 200.);
    let command = command(&setup, person, &source, true, EntityId::new(), None);
    let seeded = setup.store().with_voice_lifecycle_gate(Arc::new(|_| true));
    let original = seeded.enroll(&command).unwrap();
    let calls = setup.calls.load(Ordering::SeqCst);
    let metadata = Arc::new(
        EnrollmentStore::open_metadata(
            setup.db.module_writer("IDN").unwrap(),
            setup.db.read_view(),
            EnrollmentMetadataServices {
                sources: setup.sources.clone(),
                people: setup.people.clone(),
                blobs: setup.blobs.clone(),
                access: Arc::new(|_, _| true),
                jobs: Arc::new(|_| true),
            },
        )
        .unwrap()
        .with_voice_lifecycle_gate(Arc::new(|_| true)),
    );
    assert_eq!(
        metadata.profile(command.profile_id).unwrap().revision,
        original.profile_revision
    );
    assert!(
        !metadata
            .sample_audio(original.sample_id)
            .unwrap()
            .is_empty()
    );
    let seq = setup.db.memory_seq().unwrap();
    assert!(matches!(
        metadata.enroll(&command),
        Err(IdentityError::Pending)
    ));
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    let port = IdentityLifecyclePort {
        identities: Arc::new(store(&setup)),
        enrollment: metadata.clone(),
        gate: Arc::new(|_| true),
    };
    let c = reindex(&source.source);
    assert!(port.apply(&c).unwrap().complete);
    assert_eq!(stats(&setup, &c), (true, 0, 0, 1, 1));
    let mut binary = c.clone();
    binary.operation_id = RunId::new();
    binary.action = LifecycleAction::Delete;
    binary.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(port.apply(&binary).unwrap().complete);
    assert!(metadata.sample_audio(original.sample_id).is_err());
    assert!(metadata.profile(command.profile_id).is_ok());
    let mut delete = c;
    delete.operation_id = RunId::new();
    delete.action = LifecycleAction::Delete;
    assert!(port.apply(&delete).unwrap().complete);
    assert!(metadata.profile(command.profile_id).is_err());
    let seq = setup.db.memory_seq().unwrap();
    port.apply(&delete).unwrap();
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    println!(
        "IDN_METADATA actual_sqlcipher=true models_configured=0 previous_profile_read=true sample_read=true enroll_pending_without_write=true reassessed=true independent_raw_deleted=true features_erased=true new_inference=0"
    );
}
#[test]
#[ignore = "independent debug identity proof checking, controlled decisions"]
fn identity_reassessment_debug_storage_cost() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let person = setup.person();
    let identities = Arc::new(store(&setup));
    let base = observation(&setup, person, UseScope::LongTerm);
    let start = std::time::Instant::now();
    for _ in 0..100 {
        let mut obs = base.clone();
        obs.operation = RunId::new();
        obs.segment.cluster = SpeakerClusterId {
            recording_id: RunId::new(),
            cluster_id: EntityId::new(),
        };
        obs.decision.cluster = obs.segment.cluster;
        identities.observe(obs).unwrap();
    }
    let seed_ms = start.elapsed().as_secs_f64() * 1000.;
    let port = IdentityLifecyclePort {
        identities,
        enrollment: Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true))),
        gate: Arc::new(|_| true),
    };
    let c = reindex(&base.segment.evidence.source);
    let mut timings = vec![];
    for _ in 0..30 {
        let start = std::time::Instant::now();
        assert_eq!(port.inspect(&c).unwrap().len(), 100);
        timings.push(start.elapsed().as_secs_f64() * 1000.);
    }
    let start = std::time::Instant::now();
    port.apply(&c).unwrap();
    let reassess_ms = start.elapsed().as_secs_f64() * 1000.;
    assert_eq!(stats(&setup, &c), (true, 100, 100, 0, 0));
    timings.sort_by(f64::total_cmp);
    println!(
        "IDN_REASSESS_PERF {}",
        serde_json::json!({"identity_records":100,"audio_sources":1,"voice_profiles":0,"inspect_samples":30,"inspect_p50_ms":timings[14],"inspect_p95_ms":timings[28],"reassess_ms":reassess_ms,"seed_ms":seed_ms,"profile":"debug","model_inference":false})
    );
}
