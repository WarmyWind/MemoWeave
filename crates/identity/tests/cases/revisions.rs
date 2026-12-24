//! Controlled identity decisions; actual SQLCipher/ING/MEM, not model accuracy.
use super::*;
use memoweave_identity::{lifecycle::*, revisions::*};
#[path = "reassessment.rs"]
mod reassessment;
pub(super) fn proof(setup: &Setup, text: &str, scope: UseScope) -> EvidenceRef {
    let mut raw = record(text.as_bytes(), scope);
    raw.kind = SourceKind::UserCorrection;
    raw.resource.channel = Channel::TextInput;
    raw.mime_type = "text/plain".into();
    let accepted = setup.sources.accept(raw, text.as_bytes()).unwrap();
    let unit = DocumentUnit::UserStatement;
    let parsed = setup
        .sources
        .publish_representation(
            &accepted.source,
            &accepted.revision,
            RepresentationView {
                source: accepted.source.clone(),
                revision: accepted.revision.clone(),
                units: vec![ParsedUnit {
                    unit: unit.clone(),
                    text: text.into(),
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
    EvidenceRef {
        source: parsed.source,
        source_revision: parsed.revision,
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}
pub(super) fn store(setup: &Setup) -> IdentityStore {
    IdentityStore::new(
        setup.db.module_writer("IDN").unwrap(),
        setup.db.read_view(),
        IdentityServices {
            sources: setup.sources.clone(),
            people: setup.people.clone(),
            read: Arc::new(|_, _, _| true),
            observations: Arc::new(|_| true),
            corrections: Arc::new(|_| true),
            lifecycle: Arc::new(|_| true),
        },
    )
    .unwrap()
}
fn observation(setup: &Setup, person: PersonRef, scope: UseScope) -> IdentityObservation {
    let audio = audio(&setup.sources, scope.clone(), 200.);
    let bound = command(setup, person, &audio, false, EntityId::new(), None);
    let cluster = bound.segment.cluster;
    IdentityObservation {
        operation: RunId::new(),
        segment: bound.segment,
        decision: IdentityMatch {
            cluster,
            status: MatchStatus::AutoMatched,
            person: Some(person),
            candidates: vec![IdentityCandidate {
                person,
                profile_revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                cosine: 0.95,
            }],
            rejection: None,
            user_confirmation: None,
            threshold_version: Some("controlled-decision-not-real-matching".into()),
        },
        expected_revision: None,
        use_scope: scope,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    }
}
fn correction(
    setup: &Setup,
    observation: &IdentityObservation,
    expected: RevisionRef,
    action: IdentityCorrectionAction,
) -> IdentityCorrectionCommand {
    let intent = IdentityCorrectionIntent {
        operation: RunId::new(),
        cluster: observation.segment.cluster,
        segment: observation.segment.evidence.clone(),
        expected_revision: Some(expected),
        action,
        use_scope: observation.use_scope.clone(),
        epochs: observation.epochs.clone(),
    };
    let confirmation = proof(setup, &correction_text(&intent), intent.use_scope.clone());
    IdentityCorrectionCommand {
        intent,
        confirmation,
    }
}

#[test]
fn first_user_assignment_requires_an_exact_current_audio_unit_and_cannot_replace_a_head() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let identity = store(&setup);
    let person = setup.person();
    let other = setup.person();
    let automatic = observation(&setup, other, UseScope::LongTerm);
    let mut segment = automatic.segment.evidence.clone();
    let record = setup
        .sources
        .current(&segment.source, &UseScope::LongTerm)
        .unwrap();
    let parsed = setup
        .sources
        .publish_representation(
            &record.source,
            &record.revision,
            RepresentationView {
                source: record.source.clone(),
                revision: record.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::TranscriptSegment {
                        segment_zero_based: 0,
                    },
                    text: "Explicitly reviewed transcript".into(),
                    audio_range: Some(segment.locator.clone()),
                }],
                gaps: vec![],
                audio_layout: Some(AudioLayout {
                    samples_per_channel: record.content_bytes / 4,
                    sample_rate: 16000,
                    channels: 1,
                }),
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    segment.source_revision = parsed.revision;
    let make_command = |segment, person| {
        let intent = IdentityCorrectionIntent {
            operation: RunId::new(),
            cluster: automatic.segment.cluster,
            segment,
            expected_revision: None,
            action: IdentityCorrectionAction::Assign { person },
            use_scope: UseScope::LongTerm,
            epochs: automatic.epochs.clone(),
        };
        let confirmation = proof(&setup, &correction_text(&intent), UseScope::LongTerm);
        IdentityCorrectionCommand {
            intent,
            confirmation,
        }
    };
    let mut wrong = segment.clone();
    if let EvidenceLocator::Audio { end_sample, .. } = &mut wrong.locator {
        *end_sample -= 1;
    }
    assert!(identity.correct(make_command(wrong, person)).is_err());
    let command = make_command(segment.clone(), person);
    let first = identity.correct(command.clone()).unwrap();
    assert!(first.previous_revision.is_none() && first.requires_dependency_reassessment);
    assert_eq!(first.revision.number, 1);
    assert_eq!(identity.correct(command).unwrap().revision, first.revision);
    assert!(
        identity
            .correct(make_command(segment.clone(), other))
            .is_err()
    );
    let state = store(&setup)
        .current(automatic.segment.cluster, &segment, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(state.decision.person, Some(person));
    assert!(matches!(state.decision.status, MatchStatus::UserConfirmed));
    assert!(!state.decision.can_authorize());
}

#[test]
fn manual_identity_is_local_persistent_and_survives_old_replays_new_models_and_clear() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let identity = store(&setup);
    let wrong = setup.person();
    let right = setup.person();
    let auto = observation(&setup, wrong, UseScope::LongTerm);
    let first = identity.observe(auto.clone()).unwrap();
    let other = observation(&setup, wrong, UseScope::LongTerm);
    identity.observe(other.clone()).unwrap();
    let command = correction(
        &setup,
        &auto,
        first.revision,
        IdentityCorrectionAction::Assign { person: right },
    );
    let corrected = identity.correct(command.clone()).unwrap();
    assert!(corrected.requires_dependency_reassessment);
    assert_eq!(
        corrected.affected_segment.source,
        auto.segment.evidence.source
    );
    for _ in 0..10 {
        identity.observe(auto.clone()).unwrap();
        identity.correct(command.clone()).unwrap();
    }
    let restarted = store(&setup);
    let current = restarted
        .current(
            auto.segment.cluster,
            &auto.segment.evidence,
            &UseScope::LongTerm,
        )
        .unwrap();
    assert_eq!(current.revision, corrected.revision);
    assert_eq!(current.decision.person, Some(right));
    assert_eq!(current.rejected_people, vec![wrong]);
    assert!(!current.decision.can_authorize());
    assert_eq!(
        restarted
            .current(
                other.segment.cluster,
                &other.segment.evidence,
                &UseScope::LongTerm
            )
            .unwrap()
            .decision
            .person,
        Some(wrong)
    );
    let mut new_model = auto.clone();
    new_model.operation = RunId::new();
    new_model.expected_revision = Some(current.revision.clone());
    new_model.decision.threshold_version = Some("new-model-space-not-a-new-user-decision".into());
    assert!(
        restarted
            .observe(new_model)
            .unwrap()
            .automatic_update_ignored
    );
    let clear = correction(
        &setup,
        &auto,
        current.revision,
        IdentityCorrectionAction::Clear,
    );
    restarted.correct(clear).unwrap();
    let current = restarted
        .current(
            auto.segment.cluster,
            &auto.segment.evidence,
            &UseScope::LongTerm,
        )
        .unwrap();
    assert_eq!(current.decision.status, MatchStatus::NeedsReview);
    assert!(current.rejected_people.is_empty());
    assert!(current.manually_corrected);
    identity.observe(auto.clone()).unwrap();
    assert_eq!(
        identity
            .current(
                auto.segment.cluster,
                &auto.segment.evidence,
                &UseScope::LongTerm
            )
            .unwrap()
            .decision
            .status,
        MatchStatus::NeedsReview
    );
    let source = setup
        .sources
        .current(&auto.segment.evidence.source, &UseScope::LongTerm)
        .unwrap();
    let mut representation = setup
        .sources
        .view(&source.source, &UseScope::LongTerm)
        .unwrap();
    representation.audio_layout = Some(AudioLayout {
        samples_per_channel: 192000,
        sample_rate: 16000,
        channels: 1,
    });
    let reparsed = setup
        .sources
        .publish_representation(&source.source, &source.revision, representation, false)
        .unwrap();
    let before = identity
        .current(
            auto.segment.cluster,
            &auto.segment.evidence,
            &UseScope::LongTerm,
        )
        .unwrap()
        .revision;
    let mut reparsed_observation = auto.clone();
    reparsed_observation.operation = RunId::new();
    reparsed_observation.segment.evidence.source_revision = reparsed.revision.clone();
    reparsed_observation.expected_revision = Some(before.clone());
    reparsed_observation.decision.threshold_version =
        Some("different-runtime-after-reparse".into());
    assert!(
        identity
            .observe(reparsed_observation)
            .unwrap()
            .automatic_update_ignored
    );
    let current = identity
        .current(
            auto.segment.cluster,
            &auto.segment.evidence,
            &UseScope::LongTerm,
        )
        .unwrap();
    assert_eq!(current.revision, before);
    assert_eq!(current.segment.source_revision, reparsed.revision);
    assert_eq!(current.decision.status, MatchStatus::NeedsReview);
    let old_preview = correction(
        &setup,
        &auto,
        before,
        IdentityCorrectionAction::Assign { person: right },
    );
    assert!(identity.correct(old_preview).is_err());
    assert_eq!(identity.correct(command).unwrap().revision, corrected.revision);
}
#[test]
fn wrong_confirmation_cannot_commit_and_run_only_identity_never_enters_sql_or_revives() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let identity = store(&setup);
    let wrong = setup.person();
    let right = setup.person();
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let auto = observation(&setup, wrong, scope.clone());
    let first = identity.observe(auto.clone()).unwrap();
    let mut command = correction(
        &setup,
        &auto,
        first.revision.clone(),
        IdentityCorrectionAction::Assign { person: right },
    );
    command.intent.action = IdentityCorrectionAction::Reject { person: wrong };
    assert!(identity.correct(command).is_err());
    let valid = correction(
        &setup,
        &auto,
        first.revision,
        IdentityCorrectionAction::Assign { person: right },
    );
    let seq = setup.db.memory_seq().unwrap();
    identity.correct(valid).unwrap();
    assert_eq!(setup.db.memory_seq().unwrap(), seq);
    let rows: i64 = setup
        .db
        .read_view()
        .query(|c| c.query_row("SELECT count(*) FROM idn_identity_heads", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(rows, 0);
    identity.end_run(run).unwrap();
    assert!(
        identity
            .current(auto.segment.cluster, &auto.segment.evidence, &scope)
            .is_err()
    );
    let mut again = auto;
    again.operation = RunId::new();
    assert!(identity.observe(again).is_err());
}
#[test]
fn delete_original_keeps_features_while_feature_erasure_keeps_independent_audio_without_inference()
{
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let enrollment = setup.store().with_voice_control_gate(Arc::new(|_| true));
    let person = setup.person();
    let profile = EntityId::new();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let first = enrollment
        .enroll(&command(&setup, person, &a, true, profile, None))
        .unwrap();
    let b = audio(&setup.sources, UseScope::LongTerm, 260.);
    let second = enrollment
        .enroll(&command(
            &setup,
            person,
            &b,
            true,
            profile,
            Some(first.profile_revision),
        ))
        .unwrap();
    let calls = setup.calls.load(Ordering::SeqCst);
    let intent = VoiceControlIntent {
        operation: RunId::new(),
        expected_profile: second.profile_revision,
        action: VoiceControlAction::DeleteSampleOriginal {
            sample_id: first.sample_id,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let raw_command = VoiceControlCommand {
        confirmation: proof(&setup, &voice_control_text(&intent), UseScope::LongTerm),
        intent,
    };
    let deleted = enrollment.control_voice(&raw_command).unwrap();
    assert_eq!(deleted.removed_originals, 1);
    assert_eq!(deleted.pending_blob_removals, 0);
    assert!(enrollment.sample_audio(first.sample_id).is_err());
    assert_eq!(enrollment.profile(profile).unwrap().features.len(), 2);
    let intent = VoiceControlIntent {
        operation: RunId::new(),
        expected_profile: deleted.profile_revisions[0].clone(),
        action: VoiceControlAction::RevokeProfileFeatures {
            profile_id: profile,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let feature_command = VoiceControlCommand {
        confirmation: proof(&setup, &voice_control_text(&intent), UseScope::LongTerm),
        intent,
    };
    let revoked = enrollment.control_voice(&feature_command).unwrap();
    assert_eq!(revoked.removed_features, 2);
    assert!(enrollment.profile(profile).is_err());
    assert_eq!(
        enrollment.sample_audio(second.sample_id).unwrap().len(),
        192000 * 4
    );
    for _ in 0..10 {
        enrollment.control_voice(&feature_command).unwrap();
    }
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    let remaining:i64=setup.db.read_view().query(|c|c.query_row("SELECT count(*) FROM idn_samples WHERE json_extract(record_json,'$.feature') IS NOT NULL",[],|r|r.get(0))).unwrap();
    assert_eq!(remaining, 0);
    let restarted = setup.store();
    assert!(restarted.profile(profile).is_err());
    assert!(restarted.sample_audio(second.sample_id).is_ok());
}

#[test]
fn whole_source_deletion_rebuilds_only_remaining_features_and_blocks_late_jobs_without_inference() {
    use memoweave_domain::ports::*;
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let enrollment = setup.store().with_voice_lifecycle_gate(Arc::new(|_| true));
    let person = setup.person();
    let profile = EntityId::new();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let old = command(&setup, person, &a, true, profile, None);
    let first = enrollment.enroll(&old).unwrap();
    let b = audio(&setup.sources, UseScope::LongTerm, 260.);
    let second = enrollment
        .enroll(&command(
            &setup,
            person,
            &b,
            true,
            profile,
            Some(first.profile_revision),
        ))
        .unwrap();
    let calls = setup.calls.load(Ordering::SeqCst);
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![a.source.clone()],
            purpose: "whole-source-test".into(),
        },
        targets: vec![a.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let receipt = enrollment.cleanup_voice_sources(&command).unwrap();
    assert_eq!(receipt.removed_features, 1);
    assert_eq!(receipt.removed_originals, 1);
    assert_eq!(receipt.pending_blob_removals, 0);
    let remaining = enrollment.profile(profile).unwrap();
    assert_eq!(remaining.enrollment_sample_ids, vec![second.sample_id]);
    assert_eq!(remaining.features.len(), 1);
    let mut late = old.clone();
    late.operation_id = JobId::new();
    late.expected_profile = Some(remaining.revision.clone());
    assert!(enrollment.enroll(&late).is_err());
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    setup.sources.apply(&command).unwrap();
    assert!(
        setup
            .sources
            .raw_bytes(&a.source, &UseScope::LongTerm)
            .is_err()
    );
    assert!(enrollment.sample_audio(first.sample_id).is_err());
    assert!(enrollment.sample_audio(second.sample_id).is_ok());
    for _ in 0..10 {
        enrollment.cleanup_voice_sources(&command).unwrap();
    }
    assert_eq!(
        enrollment.profile(profile).unwrap().revision,
        remaining.revision
    );
    assert_eq!(setup.calls.load(Ordering::SeqCst), calls);
    let erased: i64 = setup
        .db
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT count(*) FROM idn_samples WHERE source_key=?1",
                [a.source.idempotency_key()],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(erased, 0);
}

#[test]
fn unified_lifecycle_withdraws_historical_feedback_to_review_without_reviving_old_identity() {
    use memoweave_domain::ports::*;
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let identities = Arc::new(store(&setup));
    let enrollment = Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true)));
    let port = Arc::new(IdentityLifecyclePort {
        identities: identities.clone(),
        enrollment,
        gate: Arc::new(|_| true),
    });
    let wrong = setup.person();
    let right = setup.person();
    let auto = observation(&setup, wrong, UseScope::LongTerm);
    let initial = identities.observe(auto.clone()).unwrap();
    let first = correction(
        &setup,
        &auto,
        initial.revision,
        IdentityCorrectionAction::Assign { person: right },
    );
    let proof_source = first.confirmation.source.clone();
    let changed = identities.correct(first).unwrap();
    let second = correction(
        &setup,
        &auto,
        changed.revision,
        IdentityCorrectionAction::Assign { person: right },
    );
    identities.correct(second).unwrap();
    let deletion = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![proof_source.clone()],
            purpose: "withdraw-specific-feedback".into(),
        },
        targets: vec![proof_source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    let dependencies = port.inspect(&deletion).unwrap();
    assert_eq!(dependencies.len(), 1);
    assert!(dependencies[0].sources.contains(&proof_source));
    assert_eq!(port.capabilities().contract_version, 2);
    let mut registry = memoweave_lifecycle::ParticipantRegistry::default();
    registry.register(port.clone()).unwrap();
    registry
        .enable_persistent_type(memoweave_lifecycle::DerivedType {
            name: "idn.local_profile".into(),
            owner: "IDN",
            includes_original_binary: true,
        })
        .unwrap();
    registry.require_persistent("idn.local_profile").unwrap();
    assert!(port.export(&deletion, None, 100).is_err());
    let mut export = deletion.clone();
    export.action = LifecycleAction::Export;
    let before = setup.db.memory_seq().unwrap();
    assert!(port.export(&export, None, 100).unwrap().objects.is_empty());
    assert_eq!(setup.db.memory_seq().unwrap(), before);
    assert!(port.export(&export, None, 129).is_err());
    let mut forbidden = export.clone();
    forbidden.scope.allowed_sources.clear();
    assert!(port.export(&forbidden, None, 100).is_err());
    assert!(port.apply(&deletion).unwrap().complete);
    setup.sources.apply(&deletion).unwrap();
    let current = identities
        .current(
            auto.segment.cluster,
            &auto.segment.evidence,
            &UseScope::LongTerm,
        )
        .unwrap();
    assert_eq!(current.decision.status, MatchStatus::NeedsReview);
    assert!(current.confirmation.is_none() && current.rejected_people.is_empty());
    let mut late = auto.clone();
    late.operation = RunId::new();
    late.expected_revision = Some(current.revision.clone());
    assert!(identities.observe(late).unwrap().automatic_update_ignored);
    let head = current.revision;
    for _ in 0..10 {
        port.apply(&deletion).unwrap();
    }
    assert_eq!(
        identities
            .current(
                auto.segment.cluster,
                &auto.segment.evidence,
                &UseScope::LongTerm
            )
            .unwrap()
            .revision,
        head
    );
    let corrected = correction(
        &setup,
        &auto,
        head,
        IdentityCorrectionAction::Assign { person: right },
    );
    identities.correct(corrected).unwrap();
    assert_eq!(
        identities
            .current(
                auto.segment.cluster,
                &auto.segment.evidence,
                &UseScope::LongTerm
            )
            .unwrap()
            .decision
            .person,
        Some(right)
    );
    let rows:i64=setup.db.read_view().query(|c|c.query_row("SELECT count(*) FROM idn_identity_history WHERE json_extract(record_json,'$.confirmation.source.device_id')=?1",[proof_source.device_id.to_string()],|r|r.get(0))).unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn explicitly_reenrolling_revoked_profile_requires_fresh_consent_and_keeps_old_consent_dead() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let enrollment = setup.store().with_voice_control_gate(Arc::new(|_| true));
    let person = setup.person();
    let profile = EntityId::new();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let old = command(&setup, person, &a, true, profile, None);
    let first = enrollment.enroll(&old).unwrap();
    let intent = VoiceControlIntent {
        operation: RunId::new(),
        expected_profile: first.profile_revision,
        action: VoiceControlAction::RevokeProfileFeatures {
            profile_id: profile,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    let revoked = enrollment
        .control_voice(&VoiceControlCommand {
            confirmation: proof(&setup, &voice_control_text(&intent), UseScope::LongTerm),
            intent,
        })
        .unwrap();
    let before = setup.calls.load(Ordering::SeqCst);
    let mut stale = old.clone();
    stale.operation_id = JobId::new();
    stale.expected_profile = Some(revoked.profile_revisions[0].clone());
    assert!(enrollment.enroll(&stale).is_err());
    assert_eq!(setup.calls.load(Ordering::SeqCst), before);
    let b = audio(&setup.sources, UseScope::LongTerm, 260.);
    let mut fresh = command(
        &setup,
        person,
        &b,
        false,
        profile,
        Some(revoked.profile_revisions[0].clone()),
    );
    fresh.consent.action = "reenroll_voice".into();
    fresh.consent_witness = witness(&setup.sources, &fresh.consent);
    let new = enrollment.enroll(&fresh).unwrap();
    assert_eq!(new.sample_count, 1);
    assert_eq!(enrollment.profile(profile).unwrap().features.len(), 1);
    assert!(enrollment.sample_audio(first.sample_id).is_ok());
    let after = setup.calls.load(Ordering::SeqCst);
    assert_eq!(after, before + 2);
    stale.operation_id = JobId::new();
    stale.expected_profile = Some(new.profile_revision);
    assert!(enrollment.enroll(&stale).is_err());
    assert_eq!(setup.calls.load(Ordering::SeqCst), after);
}

#[test]
fn guarded_matching_reloads_profiles_instead_of_using_revoked_cached_vectors() {
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let enrollment = setup.store().with_voice_control_gate(Arc::new(|_| true));
    let person = setup.person();
    let profile = EntityId::new();
    let a = audio(&setup.sources, UseScope::LongTerm, 200.);
    let command = command(&setup, person, &a, true, profile, None);
    let receipt = enrollment.enroll(&command).unwrap();
    let cached = enrollment.profile(profile).unwrap();
    let policy = MatchingPolicy {
        version: "controlled-current-profile-test".into(),
        space: cached.space.clone(),
        calibrated_domain: "test".into(),
        accept_cosine: 0.8,
        review_cosine: 0.5,
        minimum_margin: 0.1,
        query_admission: None,
    };
    let mut segment = command.segment;
    segment.quality = VoiceQuality {
        voiced_ms: 10000,
        snr_db: Some(20.),
        overlap: Some(false),
        clipped_fraction: 0.,
    };
    let ids = [profile];
    let request = || CurrentMatchRequest {
        segment: &segment,
        feature: &cached.features[0],
        profile_ids: &ids,
        scope: &UseScope::LongTerm,
        domain: "test",
        policy: &policy,
    };
    assert_eq!(
        enrollment
            .match_current(request(), &|| true)
            .unwrap()
            .identity
            .status,
        MatchStatus::AutoMatched
    );
    let ticks = AtomicUsize::new(0);
    assert!(
        enrollment
            .match_current(request(), &|| ticks.fetch_add(1, Ordering::SeqCst) < 2)
            .is_err()
    );
    let intent = VoiceControlIntent {
        operation: RunId::new(),
        expected_profile: receipt.profile_revision,
        action: VoiceControlAction::RevokeProfileFeatures {
            profile_id: profile,
        },
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    enrollment
        .control_voice(&VoiceControlCommand {
            confirmation: proof(&setup, &voice_control_text(&intent), UseScope::LongTerm),
            intent,
        })
        .unwrap();
    assert_eq!(cached.features.len(), 1);
    assert!(enrollment.match_current(request(), &|| true).is_err());
}

#[test]
fn binary_only_keeps_confirmed_attribution_and_whole_source_erases_history_across_reopen() {
    use memoweave_domain::ports::*;
    let temp = tempfile::tempdir().unwrap();
    let setup = Setup::new(temp.path());
    let identities = Arc::new(store(&setup));
    let person = setup.person();
    let auto = observation(&setup, person, UseScope::LongTerm);
    let observed = identities.observe(auto.clone()).unwrap();
    identities
        .correct(correction(
            &setup,
            &auto,
            observed.revision,
            IdentityCorrectionAction::Assign { person },
        ))
        .unwrap();
    let port = IdentityLifecyclePort {
        identities: identities.clone(),
        enrollment: Arc::new(setup.store().with_voice_lifecycle_gate(Arc::new(|_| true))),
        gate: Arc::new(|_| true),
    };
    let binary = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![auto.segment.evidence.source.clone()],
            purpose: "expire-original-only".into(),
        },
        targets: vec![auto.segment.evidence.source.clone()],
        artifacts: LifecycleArtifacts::BinaryOnly,
    };
    port.apply(&binary).unwrap();
    setup.sources.apply(&binary).unwrap();
    assert!(
        setup
            .sources
            .raw_bytes(&auto.segment.evidence.source, &UseScope::LongTerm)
            .is_err()
    );
    assert_eq!(
        identities
            .current(
                auto.segment.cluster,
                &auto.segment.evidence,
                &UseScope::LongTerm
            )
            .unwrap()
            .decision
            .person,
        Some(person)
    );
    let mut all = binary;
    all.operation_id = RunId::new();
    all.artifacts = LifecycleArtifacts::AllArtifacts;
    all.scope.epochs.deletion = 3;
    port.apply(&all).unwrap();
    setup.sources.apply(&all).unwrap();
    let reopened = store(&setup);
    assert!(
        reopened
            .current(
                auto.segment.cluster,
                &auto.segment.evidence,
                &UseScope::LongTerm
            )
            .is_err()
    );
    assert!(reopened.observe(auto).is_err());
    let rows:i64=setup.db.read_view().query(|c|c.query_row("SELECT (SELECT count(*) FROM idn_identity_heads)+(SELECT count(*) FROM idn_identity_history)",[],|r|r.get(0))).unwrap();
    assert_eq!(rows, 0);
}
