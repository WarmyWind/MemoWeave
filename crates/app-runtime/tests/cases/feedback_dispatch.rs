//! Actual Root command adapter and encrypted storage; the acoustic decision is
//! an authored control, not an accuracy result or a natural-user authorization.
use super::*;
use memoweave_app_runtime::feedback_dispatch::IdentityFeedbackHandler;
use memoweave_identity::{revisions::*, *};
use memoweave_memory::feedback::*;

#[test]
fn actual_root_feedback_handler_binds_payload_cancellation_and_identity_commit() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), false);
    let memory = Arc::new(
        MemoryRepository::new(
            s.db.module_writer("MEM").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let mut people = vec![];
    for name in ["王主任", "李经理"] {
        let id = EntityId::new();
        memory
            .create_entity(
                Entity {
                    id,
                    kind: EntityKind::Person,
                    name: name.into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                epochs.clone(),
            )
            .unwrap();
        people.push(PersonRef { entity_id: id })
    }
    let raw = (0..160000)
        .flat_map(|i| ((i as f32 * 0.03).sin() * 0.1).to_le_bytes())
        .collect::<Vec<_>>();
    let mut record = s
        .sources
        .current(&s.parent.source, &UseScope::LongTerm)
        .unwrap();
    record.source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    record.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    record.kind = SourceKind::ImportedAudio;
    record.resource = Resource {
        channel: Channel::ImportedAudio,
        id: "explicit-public-tone-feedback-contract".into(),
    };
    record.mime_type = "audio/x-pcm-f32le".into();
    record.content_sha256 = format!("{:x}", Sha256::digest(&raw));
    record.content_bytes = raw.len() as u64;
    let audio = s.sources.accept(record, &raw).unwrap();
    let reference = EvidenceRef {
        source: audio.source.clone(),
        source_revision: audio.revision.clone(),
        locator: EvidenceLocator::Audio {
            start_sample: 0,
            end_sample: 160000,
            sample_rate: 16000,
            channel: 0,
        },
    };
    let audio = s
        .sources
        .publish_representation(
            &audio.source,
            &audio.revision,
            RepresentationView {
                source: audio.source.clone(),
                revision: audio.revision.clone(),
                units: vec![],
                gaps: vec![],
                audio_layout: Some(AudioLayout {
                    samples_per_channel: 160000,
                    sample_rate: 16000,
                    channels: 1,
                }),
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    let reference = EvidenceRef {
        source: audio.source.clone(),
        source_revision: audio.revision.clone(),
        locator: reference.locator,
    };
    let identity = Arc::new(
        IdentityStore::new(
            s.db.module_writer("IDN").unwrap(),
            s.db.read_view(),
            IdentityServices {
                sources: s.sources.clone(),
                people: memory.clone(),
                read: Arc::new(|_, _, _| true),
                observations: Arc::new(|_| true),
                corrections: Arc::new(|_| true),
                lifecycle: Arc::new(|_| true),
            },
        )
        .unwrap(),
    );
    let cluster = SpeakerClusterId {
        recording_id: RunId::new(),
        cluster_id: EntityId::new(),
    };
    let observed = identity
        .observe(IdentityObservation {
            operation: RunId::new(),
            segment: SpeakerSegment {
                cluster,
                evidence: reference.clone(),
                recording_device: audio.source.device_id,
                quality: VoiceQuality {
                    voiced_ms: 10000,
                    snr_db: Some(20.),
                    overlap: Some(false),
                    clipped_fraction: 0.,
                },
            },
            decision: IdentityMatch {
                cluster,
                status: MatchStatus::AutoMatched,
                person: Some(people[0]),
                candidates: vec![IdentityCandidate {
                    person: people[0],
                    profile_revision: RevisionRef {
                        entity_id: EntityId::new(),
                        revision_id: RevisionId::new(),
                        number: 1,
                    },
                    cosine: 0.9,
                }],
                rejection: None,
                user_confirmation: None,
                threshold_version: Some("authored-control-not-real-matching".into()),
            },
            expected_revision: None,
            use_scope: UseScope::LongTerm,
            epochs: epochs.clone(),
        })
        .unwrap();
    let intent = IdentityCorrectionIntent {
        operation: RunId::new(),
        cluster,
        segment: reference.clone(),
        expected_revision: Some(observed.revision.clone()),
        action: IdentityCorrectionAction::Assign { person: people[1] },
        use_scope: UseScope::LongTerm,
        epochs: epochs.clone(),
    };
    let text = correction_text(&intent);
    let mut proof = s
        .sources
        .current(&s.parent.source, &UseScope::LongTerm)
        .unwrap();
    proof.source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    proof.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    proof.content_sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
    proof.content_bytes = text.len() as u64;
    let saved = s.sources.accept(proof, text.as_bytes()).unwrap();
    let saved = s
        .sources
        .publish_representation(
            &saved.source,
            &saved.revision,
            RepresentationView {
                source: saved.source.clone(),
                revision: saved.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: text.clone(),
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
    let confirmation = EvidenceRef {
        source: saved.source,
        source_revision: saved.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let command = IdentityCorrectionCommand {
        intent: intent.clone(),
        confirmation,
    };
    let view = identity.clone();
    let target = reference.clone();
    let active = Arc::new(AtomicBool::new(true));
    let gate = active.clone();
    let feedback = FeedbackService::new(
        memory,
        Arc::new(move |request| {
            let current = view
                .current(cluster, &target, &UseScope::LongTerm)
                .map_err(|_| memoweave_memory::MemoryError::Unavailable)?;
            if !matches!(&request.target,FeedbackTarget::Record{revision,..} if revision==&current.revision)
            {
                return Err(memoweave_memory::MemoryError::Conflict);
            };
            Ok(FeedbackSnapshot {
                stamp: FeedbackStamp {
                    revision: current.revision.number,
                    epochs: request.epochs.clone(),
                },
                allowed_sources: vec![target.source.clone()],
                impacts: vec![FeedbackImpact {
                    owner: FeedbackOwner::Idn,
                    revision: current.revision,
                    sources: vec![target.source.clone()],
                    effect: FeedbackEffect::InvalidateContext,
                }],
            })
        }),
        Arc::new(move |_, _| gate.load(Ordering::SeqCst)),
    );
    let prepared = feedback
        .prepare(FeedbackIntent {
            operation: intent.operation,
            kind: FeedbackKind::Identity,
            target: FeedbackTarget::Record {
                owner: FeedbackOwner::Idn,
                revision: observed.revision.clone(),
                evidence: vec![reference.clone()],
            },
            change_sha256: feedback_payload_hash(&command).unwrap(),
            use_scope: UseScope::LongTerm,
            epochs,
            known_at: audio.time.recorded_at,
            meaning_scope: None,
            explicit_general_scope: false,
        })
        .unwrap();
    let handler = IdentityFeedbackHandler::new(identity.clone(), command);
    active.store(false, Ordering::SeqCst);
    assert!(feedback.dispatch_external(&prepared, &handler).is_err());
    assert_eq!(
        identity
            .current(cluster, &reference, &UseScope::LongTerm)
            .unwrap()
            .revision,
        observed.revision
    );
    active.store(true, Ordering::SeqCst);
    let applied = feedback.dispatch_external(&prepared, &handler).unwrap();
    assert_eq!(applied.owner, FeedbackOwner::Idn);
    assert!(applied.requires_reassessment);
    assert_eq!(
        identity
            .current(cluster, &reference, &UseScope::LongTerm)
            .unwrap()
            .decision
            .person,
        Some(people[1])
    );
    assert!(feedback.dispatch_external(&prepared, &handler).is_err());
    println!(
        "ROOT_FEEDBACK actual_production_adapter=true actual_sqlcipher=true cancelled_not_written=true identity_committed=true stale_reapply_denied=true acoustic_truth=authored_contract"
    );
}
