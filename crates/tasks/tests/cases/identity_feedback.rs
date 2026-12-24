//! Actual IDN correction -> UND validator -> TSK update/conflict. Acoustic
//! decision and transcript/roles are authored controls, not model quality.
use super::*;
use memoweave_identity::{revisions::*, *};
use memoweave_memory::feedback::*;
use memoweave_policy::Channel;
use sha2::{Digest, Sha256};

fn source(s: &Setup, text: &str) -> (EvidenceRef, EvidenceRef) {
    let seed = common::source(&s.sources, text, 13, UseScope::LongTerm);
    let mut record = s
        .sources
        .current(&seed.source, &UseScope::LongTerm)
        .unwrap();
    let raw = (0..160000)
        .flat_map(|i| ((i as f32 * 0.03).sin() * 0.1).to_le_bytes())
        .collect::<Vec<_>>();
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
    record.resource.channel = Channel::ImportedAudio;
    record.mime_type = "audio/x-pcm-f32le".into();
    record.content_bytes = raw.len() as u64;
    record.content_sha256 = format!("{:x}", Sha256::digest(&raw));
    let accepted = s.sources.accept(record, &raw).unwrap();
    let unit = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let audio = EvidenceLocator::Audio {
        start_sample: 0,
        end_sample: 160000,
        sample_rate: 16000,
        channel: 0,
    };
    let parsed = s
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
                    audio_range: Some(audio.clone()),
                }],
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
    (
        EvidenceRef {
            source: parsed.source.clone(),
            source_revision: parsed.revision.clone(),
            locator: EvidenceLocator::Text {
                unit,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        },
        EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: audio,
        },
    )
}
#[test]
fn local_identity_reassessment_updates_unconfirmed_requester_and_preserves_confirmed_conflict() {
    for confirmed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let s = Setup::new(temp.path(), Arc::new(|_| true));
        let scope = UseScope::LongTerm;
        let right = EntityId::new();
        s.memory
            .create_entity(
                Entity {
                    id: right,
                    kind: EntityKind::Person,
                    name: "李经理".into(),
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
        let text = "请你明天核对灯塔预算。";
        let (primary, audio) = source(&s, text);
        let original = s.batch_for(
            primary.clone(),
            text,
            "明天",
            ExtractionIntent::Assignment,
            scope.clone(),
        );
        let id = s.repo.adopt(original).unwrap().items[0].task_id.unwrap();
        if confirmed {
            let intent = TaskUserIntent {
                operation: RunId::new(),
                actor: s.user,
                task: s.repo.task(id, &scope).unwrap().task.revision.clone(),
                use_scope: scope.clone(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                action: TaskUserAction::ConfirmRequester {
                    requester: s.speaker,
                },
            };
            let proof = common::source(
                &s.sources,
                &task_command_confirmation(&intent),
                13,
                scope.clone(),
            );
            s.repo
                .command(
                    TaskUserCommand {
                        intent,
                        confirmation: proof,
                    },
                    Arc::new(|_| true),
                )
                .unwrap();
        }
        let identity = IdentityStore::new(
            s.db.module_writer("IDN").unwrap(),
            s.db.read_view(),
            IdentityServices {
                sources: s.sources.clone(),
                people: s.memory.clone(),
                read: Arc::new(|_, _, _| true),
                observations: Arc::new(|_| true),
                corrections: Arc::new(|_| true),
                lifecycle: Arc::new(|_| true),
            },
        )
        .unwrap();
        let identity = Arc::new(identity);
        let cluster = SpeakerClusterId {
            recording_id: RunId::new(),
            cluster_id: EntityId::new(),
        };
        let wrong = PersonRef {
            entity_id: s.speaker,
        };
        let observed = identity
            .observe(IdentityObservation {
                operation: RunId::new(),
                segment: SpeakerSegment {
                    cluster,
                    evidence: audio.clone(),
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
                    person: Some(wrong),
                    candidates: vec![IdentityCandidate {
                        person: wrong,
                        profile_revision: RevisionRef {
                            entity_id: EntityId::new(),
                            revision_id: RevisionId::new(),
                            number: 1,
                        },
                        cosine: 0.99,
                    }],
                    rejection: None,
                    user_confirmation: None,
                    threshold_version: Some("controlled-wrong-identity".into()),
                },
                expected_revision: None,
                use_scope: scope.clone(),
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
            })
            .unwrap();
        let intent = IdentityCorrectionIntent {
            operation: RunId::new(),
            cluster,
            segment: audio.clone(),
            expected_revision: Some(observed.revision),
            action: IdentityCorrectionAction::Assign {
                person: PersonRef { entity_id: right },
            },
            use_scope: scope.clone(),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
        };
        let proof = common::source(&s.sources, &correction_text(&intent), 13, scope.clone());
        let change = IdentityCorrectionCommand {
            intent: intent.clone(),
            confirmation: proof.clone(),
        };
        let identity_view = identity.clone();
        let tasks_view = s.repo.clone();
        let audio_view = audio.clone();
        let scope_view = scope.clone();
        let feedback = FeedbackService::new(
            s.memory.clone(),
            Arc::new(move |request| {
                let current = identity_view
                    .current(cluster, &audio_view, &scope_view)
                    .map_err(|_| memoweave_memory::MemoryError::Unavailable)?;
                if !matches!(&request.target,FeedbackTarget::Record{revision,..} if revision==&current.revision)
                {
                    return Err(memoweave_memory::MemoryError::Conflict);
                }
                let task = tasks_view
                    .task(id, &scope_view)
                    .map_err(|_| memoweave_memory::MemoryError::Unavailable)?;
                let mut sources = vec![audio_view.source.clone()];
                for evidence in task.task.sources.iter().chain(task.context_evidence.iter()) {
                    if !sources.contains(&evidence.source) {
                        sources.push(evidence.source.clone())
                    }
                }
                let effect = if task.protected_fields.contains("requester") {
                    FeedbackEffect::KeepConfirmedAndReview
                } else {
                    FeedbackEffect::RefreshUnconfirmed
                };
                Ok(FeedbackSnapshot {
                    stamp: FeedbackStamp {
                        revision: current.revision.number,
                        epochs: request.epochs.clone(),
                    },
                    allowed_sources: sources.clone(),
                    impacts: vec![FeedbackImpact {
                        owner: FeedbackOwner::Tsk,
                        revision: task.task.revision.clone(),
                        sources,
                        effect,
                    }],
                })
            }),
            Arc::new(|_, _| true),
        );
        let prepared = feedback
            .prepare(FeedbackIntent {
                operation: intent.operation,
                kind: FeedbackKind::Identity,
                target: FeedbackTarget::Record {
                    owner: FeedbackOwner::Idn,
                    revision: intent.expected_revision.clone().expect("observed identity revision"),
                    evidence: vec![audio.clone()],
                },
                change_sha256: feedback_payload_hash(&change).unwrap(),
                use_scope: scope.clone(),
                epochs: intent.epochs.clone(),
                known_at: common::at(13),
                meaning_scope: None,
                explicit_general_scope: false,
            })
            .unwrap();
        assert_eq!(prepared.preview().snapshot.impacts.len(), 1);
        assert_eq!(
            matches!(
                prepared.preview().snapshot.impacts[0].effect,
                FeedbackEffect::KeepConfirmedAndReview
            ),
            confirmed
        );
        assert_eq!(
            feedback.authorize_external(&prepared, &change).unwrap(),
            FeedbackOwner::Idn
        );
        let receipt = identity.correct(change).unwrap();
        assert_eq!(receipt.affected_segment.source, primary.source);
        assert!(receipt.requires_dependency_reassessment);
        let current = identity.current(cluster, &audio, &scope).unwrap();
        assert_eq!(current.decision.person.unwrap().entity_id, right);
        let request = ExtractionRequest {
            operation_id: JobId::new(),
            primary: primary.clone(),
            use_scope: scope.clone(),
            context: ExtractionContext {
                current_user: s.user,
                speaker: Some(right),
                listener: Some(s.user),
                current_project: Some(s.project),
                catalog_ids: vec![s.user, s.speaker, right, s.project],
                context_evidence: vec![proof],
                existing_tasks: vec![],
            },
        };
        let catalog = CatalogSnapshot::read(&s.memory, &request.context.catalog_ids).unwrap();
        let raw = RawExtraction {
            intent: ExtractionIntent::Assignment,
            tasks: vec![RawTaskMention {
                quote: text.into(),
                goal_quote: "核对灯塔预算".into(),
                assignee_quote: "你".into(),
                due_quote: "明天".into(),
                condition_quote: String::new(),
                recipient_quote: String::new(),
                project_quote: "灯塔".into(),
                requirements_quote: String::new(),
            }],
        };
        let proposals = validate_extraction(
            &request,
            &s.sources.current(&primary.source, &scope).unwrap(),
            text,
            raw,
            &catalog,
        )
        .unwrap();
        let batch = AssignmentBatch {
            operation: RunId::new(),
            current_user: s.user,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: request.operation_id,
                input: primary.clone(),
                proposals,
                model_identity: "controlled-consumer-not-real-inference".into(),
                catalog_revisions: catalog.revisions(),
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                use_scope: scope.clone(),
            },
        };
        let outcome = s.repo.adopt(batch).unwrap();
        let task = s.repo.task(id, &scope).unwrap();
        let related = s
            .repo
            .for_evidence(std::slice::from_ref(&primary), &scope)
            .unwrap();
        assert_eq!(related.len(), 1);
        assert_eq!(related[0].task.task_id, id);
        let visible = identity.for_source(&audio.source, &scope).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(
            visible[0].decision.person,
            Some(PersonRef { entity_id: right })
        );
        if confirmed {
            assert_eq!(outcome.items[0].effect, AssignmentEffect::Candidate);
            assert_eq!(task.task.requester, Some(s.speaker));
            assert!(s.repo.candidates(&scope).unwrap().iter().any(|c| {
                c.reasons
                    .iter()
                    .any(|r| r == "confirmed_requester_conflicts_with_new_identity")
            }))
        } else {
            assert_eq!(outcome.items[0].task_id, Some(id));
            assert_eq!(task.task.requester, Some(right))
        }
        assert_eq!(s.memory.entity(s.speaker).unwrap().entity.name, "王主任");
        assert_eq!(s.memory.entity(right).unwrap().entity.name, "李经理");
    }
}
