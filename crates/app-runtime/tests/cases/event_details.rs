//! Actual encrypted source/episode/outcome ports; content, roles and timing are
//! authored UI contracts. Tone is not claimed to contain the supplied words.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_app_runtime::{event_details::*, timeline::*};
use memoweave_desktop::*;
use memoweave_understanding::episodes::*;
use memoweave_understanding::project_reviews::*;
use std::sync::atomic::AtomicI64;
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}

fn tone() -> Vec<u8> {
    let pcm = (0..16000)
        .map(|i| ((i as f32 * 0.05).sin() * 1000.) as i16 as u16)
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let mut wav = vec![];
    wav.extend(b"RIFF");
    wav.extend((36 + pcm.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(16000u32.to_le_bytes());
    wav.extend(32000u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((pcm.len() as u32).to_le_bytes());
    wav.extend(pcm);
    wav
}
fn source(s: &Setup, kind: SourceKind, text: &str) -> EvidenceRef {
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
    record.kind = kind.clone();
    record.display_name = "明确编写的来源界面契约".into();
    record.resource.channel = match kind {
        SourceKind::ImportedAudio => Channel::ImportedAudio,
        SourceKind::Screen => Channel::Window,
        _ => Channel::File,
    };
    let(bytes,mime,unit,audio,image)=match kind{
        SourceKind::ImportedAudio=>(tone(),"audio/wav",DocumentUnit::TranscriptSegment{segment_zero_based:0},Some(AudioLayout{samples_per_channel:16000,sample_rate:16000,channels:1}),None),
        SourceKind::Screen=>(STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j/rEAAAAASUVORK5CYII=").unwrap(),"image/png",DocumentUnit::OcrLine{line_zero_based:0},None,Some(ImageLayout{width:1,height:1})),
        _=>(text.as_bytes().to_vec(),"text/plain",DocumentUnit::Text,None,None),
    };
    record.mime_type = mime.into();
    record.content_sha256 = format!("{:x}", Sha256::digest(&bytes));
    record.content_bytes = bytes.len() as u64;
    let accepted = s.sources.accept(record, &bytes).unwrap();
    let audio_range = audio.as_ref().map(|_| EvidenceLocator::Audio {
        start_sample: 0,
        end_sample: 16000,
        sample_rate: 16000,
        channel: 0,
    });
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
                    audio_range,
                }],
                gaps: vec![],
                audio_layout: audio,
                image_layout: image,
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
fn event(
    outcomes: &OutcomeStore,
    episodes: &EpisodeStore,
    refs: &[EvidenceRef],
    origin: ObservationOrigin,
) -> EntityId {
    let observation = episodes
        .ingest(ObservationInput {
            operation_id: JobId::new(),
            producer_item: RunId::new().to_string(),
            evidence: refs[0].clone(),
            origin: origin.clone(),
            lane: RunId::new().to_string(),
            topic: None,
            possible_thread_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: epochs(),
        })
        .unwrap();
    outcomes
        .adopt(OutcomeCommand {
            operation: JobId::new(),
            logical_action: RunId::new(),
            proposal: WorkEventProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                episode_id: observation.episode_id,
                thread_id: None,
                project: None,
                actor: None,
                stage: WorkStage::Mentioned,
                level: EvidenceLevel::Reported,
                origin,
                model_generated: true,
                contribution: Contribution::Unknown,
                evidence: refs
                    .iter()
                    .map(|r| FieldEvidence {
                        field: "authored_contract_statement".into(),
                        reference: r.clone(),
                        exact_quote: None,
                    })
                    .collect(),
                claimed_receipt: None,
                use_scope: UseScope::LongTerm,
            },
            object: None,
            links: vec![],
            epochs: epochs(),
        })
        .unwrap()
        .id
}
#[test]
fn actual_four_source_details_have_no_invented_tracks_and_media_handles_recheck_availability() {
    let dir = tempfile::tempdir().unwrap();
    let setup = Setup::new(dir.path(), false);
    let services = &setup.registrar.services;
    let episodes = services.episodes.clone();
    let outcomes = Arc::new(OutcomeStore::new(
        setup.db.module_writer("UND").unwrap(),
        setup.db.read_view(),
        setup.sources.clone(),
        episodes.clone(),
        services.memory.clone(),
        EntityId::new(),
        Arc::new(|_| true),
        Arc::new(|_| {
            Ok(OutcomeFacts {
                activity: OutcomeActivity::Reported,
                actor: None,
                participation: memoweave_understanding::contributions::Participation::Unknown,
                creator: memoweave_understanding::contributions::CreationOrigin::Unknown,
                extent: "编写的来源展示契约，不是模型质量真值".into(),
            })
        }),
        Arc::new(now),
    ));
    let audio = source(&setup, SourceKind::ImportedAudio, "编写的语音片段展示文字");
    let image = source(&setup, SourceKind::Screen, "编写的可见文字展示");
    let file = source(&setup, SourceKind::ImportedDocument, "文档中明确保留的段落");
    let second_file = source(
        &setup,
        SourceKind::ImportedDocument,
        "另一份独立文档的保留段落",
    );
    let ids = [
        event(
            &outcomes,
            &episodes,
            std::slice::from_ref(&audio),
            ObservationOrigin::Utterance,
        ),
        event(
            &outcomes,
            &episodes,
            std::slice::from_ref(&image),
            ObservationOrigin::VisibleState,
        ),
        event(
            &outcomes,
            &episodes,
            std::slice::from_ref(&file),
            ObservationOrigin::ImportedMaterial,
        ),
        event(
            &outcomes,
            &episodes,
            &[file.clone(), second_file],
            ObservationOrigin::ImportedMaterial,
        ),
    ];
    let active = Arc::new(AtomicBool::new(true));
    let gate = active.clone();
    let clock = Arc::new(AtomicI64::new(now().utc.timestamp_millis()));
    let current = clock.clone();
    let root = EventDetailService::new(
        setup.sources.clone(),
        services.memory.clone(),
        outcomes,
        episodes,
        Arc::new(move || TimelineAuthority {
            scope: UseScope::LongTerm,
            epochs: epochs(),
            now: TimeMark {
                utc: chrono::DateTime::from_timestamp_millis(current.load(Ordering::SeqCst))
                    .unwrap(),
                original_timezone: "UTC".into(),
                uncertainty_ms: 0,
            },
            memory_seq: 1,
            allowed: gate.load(Ordering::SeqCst),
        }),
    );
    let a = root.detail(ids[0]).unwrap();
    assert_eq!(a.sources.len(), 1);
    assert_eq!(a.sources[0].media_kind.as_deref(), Some("audio"));
    assert_eq!(a.sources[0].units[0].start_ms, Some(0));
    assert!(a.sources[0].units[0].speaker.is_none());
    assert_eq!(
        root.detail(ids[0]).unwrap().version,
        a.version,
        "random handles must not invalidate a stable view"
    );
    let media = a.sources[0].media_handle.unwrap();
    let DesktopView::SourceMedia {
        mime_type, base64, ..
    } = root.media(media).unwrap()
    else {
        panic!()
    };
    assert_eq!(mime_type, "audio/wav");
    assert!(STANDARD.decode(base64).unwrap().starts_with(b"RIFF"));
    assert!(root.media(RunId::new()).is_err());
    let screen = root.detail(ids[1]).unwrap();
    assert_eq!(screen.sources[0].media_kind.as_deref(), Some("image"));
    assert!(screen.sources[0].units[0].start_ms.is_none());
    let document = root.detail(ids[2]).unwrap();
    assert!(document.sources[0].media_handle.is_none());
    assert!(document.sources[0].units[0].start_ms.is_none());
    assert_eq!(root.detail(ids[3]).unwrap().sources.len(), 2);
    let mut available = setup
        .sources
        .current(&audio.source, &UseScope::LongTerm)
        .unwrap()
        .availability;
    available.raw = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    setup
        .sources
        .set_availability(&audio.source, available)
        .unwrap();
    assert!(root.media(media).is_err());
    let expired = root.detail(ids[0]).unwrap();
    assert_ne!(expired.version, a.version);
    assert!(expired.sources[0].media_handle.is_none());
    assert!(!expired.sources[0].units.is_empty());
    assert_eq!(
        expired.sources[0].availability["raw"].reason.as_deref(),
        Some("expired")
    );
    let image_handle = screen.sources[0].media_handle.unwrap();
    clock.fetch_add(120000, Ordering::SeqCst);
    assert!(root.media(image_handle).is_err());
    let fresh_image = root.detail(ids[1]).unwrap().sources[0].media_handle.unwrap();
    let mut image_availability = setup
        .sources
        .current(&image.source, &UseScope::LongTerm)
        .unwrap()
        .availability;
    image_availability.image = Availability::Unavailable {
        reason: UnavailableReason::NotCollected,
    };
    setup.sources.set_availability(&image.source, image_availability).unwrap();
    let unretained = root.detail(ids[1]).unwrap();
    assert_ne!(unretained.version, screen.version);
    assert_eq!(unretained.sources[0].availability["image"].reason.as_deref(), Some("not_collected"));
    assert!(unretained.sources[0].media_handle.is_none());
    assert!(!unretained.sources[0].units.is_empty());
    assert!(root.media(fresh_image).is_err());
    active.store(false, Ordering::SeqCst);
    assert!(root.detail(ids[2]).is_err());
    assert!(root.media(image_handle).is_err());
    println!(
        "EVENT_DETAIL actual_sqlcipher=true source_cases=4 multisource_two_documents=true real_wav_bytes=true real_png_bytes=true authored_semantic_truth=true no_invented_media=true raw_expired_text_readable=true image_not_retained_text_readable=true revoked_and_expired_handles_denied=true"
    );
}

fn project(s: &Setup, name: &str) -> EntityId {
    let id = EntityId::new();
    s.registrar
        .services
        .memory
        .create_entity(
            Entity {
                id,
                kind: EntityKind::Project,
                name: name.into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    id
}
fn project_proof(s: &Setup, intent: &ProjectReviewIntent) -> EvidenceRef {
    let text = project_review_confirmation(intent);
    let mut record = s
        .sources
        .current(&s.parent.source, &s.request.scope.use_scope)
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
    record.display_name = "明确项目纠正操作".into();
    record.content_bytes = text.len() as u64;
    record.content_sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
    let record = s.sources.accept(record, text.as_bytes()).unwrap();
    let record = s
        .sources
        .publish_representation(
            &record.source,
            &record.revision,
            RepresentationView {
                source: record.source.clone(),
                revision: record.revision.clone(),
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
    EvidenceRef {
        source: record.source,
        source_revision: record.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}
fn reviewed(s: &Setup) -> (Arc<OutcomeStore>, Arc<ProjectReviewStore>) {
    let reviews = Arc::new(
        ProjectReviewStore::new(
            s.db.module_writer("UND").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            s.registrar.services.memory.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let outcomes = Arc::new(
        OutcomeStore::new(
            s.db.module_writer("UND").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            s.registrar.services.episodes.clone(),
            s.registrar.services.memory.clone(),
            EntityId::new(),
            Arc::new(|_| true),
            Arc::new(|_| {
                Ok(OutcomeFacts {
                    activity: OutcomeActivity::Reported,
                    actor: None,
                    participation: memoweave_understanding::contributions::Participation::Unknown,
                    creator: memoweave_understanding::contributions::CreationOrigin::Unknown,
                    extent: "项目纠正的受控契约，不声明语义模型质量".into(),
                })
            }),
            Arc::new(now),
        )
        .with_project_reviews(reviews.clone()),
    );
    (outcomes, reviews)
}
fn review_command(
    s: &Setup,
    event: &WorkEventRecord,
    expected: Option<RevisionRef>,
    project: Option<EntityId>,
    day: i64,
) -> ProjectReviewCommand {
    let mut at = now();
    at.utc += chrono::Duration::days(day);
    let intent = ProjectReviewIntent {
        operation: RunId::new(),
        event: event.id,
        expected_fingerprint: event.fingerprint.clone(),
        expected_review: expected,
        project,
        use_scope: event.event.use_scope.clone(),
        epochs: epochs(),
        known_at: at,
    };
    let confirmation = project_proof(s, &intent);
    ProjectReviewCommand {
        intent,
        confirmation,
    }
}
fn through_feedback_service(
    s: &Setup,
    outcomes: Arc<OutcomeStore>,
    command: ProjectReviewCommand,
) -> memoweave_memory::feedback::FeedbackApplied {
    use memoweave_app_runtime::feedback_dispatch::ProjectFeedbackHandler;
    use memoweave_memory::feedback::*;
    let initial = outcomes
        .event(
            command.intent.event,
            &command.intent.use_scope,
            &command.intent.epochs,
        )
        .unwrap();
    let reference = initial.event.evidence[0].reference.clone();
    let expected = initial.current_token();
    let read = outcomes.clone();
    let intent = command.intent.clone();
    let reader: FeedbackReader = Arc::new(move |_| {
        let current = read
            .event(intent.event, &intent.use_scope, &intent.epochs)
            .map_err(|_| memoweave_memory::MemoryError::Unavailable)?;
        if current.current_token() != expected {
            return Err(memoweave_memory::MemoryError::Conflict);
        }
        Ok(FeedbackSnapshot {
            stamp: FeedbackStamp {
                revision: current.project_review.as_ref().map_or(1, |r| r.number + 1),
                epochs: intent.epochs.clone(),
            },
            allowed_sources: current
                .supporting_evidence()
                .iter()
                .map(|e| e.source.clone())
                .collect(),
            impacts: vec![],
        })
    });
    let active = Arc::new(AtomicBool::new(true));
    let gate = active.clone();
    let service = FeedbackService::new(
        s.registrar.services.memory.clone(),
        reader,
        Arc::new(move |_, _| gate.load(Ordering::SeqCst)),
    );
    let prepared = service
        .prepare(FeedbackIntent {
            operation: command.intent.operation,
            kind: FeedbackKind::ProjectAssociation,
            target: FeedbackTarget::Evidence { reference },
            change_sha256: feedback_payload_hash(&command).unwrap(),
            use_scope: command.intent.use_scope.clone(),
            epochs: command.intent.epochs.clone(),
            known_at: command.intent.known_at.clone(),
            meaning_scope: None,
            explicit_general_scope: false,
        })
        .unwrap();
    let handler = ProjectFeedbackHandler::new(outcomes, command);
    active.store(false, Ordering::SeqCst);
    assert!(service.dispatch_external(&prepared, &handler).is_err());
    active.store(true, Ordering::SeqCst);
    let receipt = service.dispatch_external(&prepared, &handler).unwrap();
    assert_eq!(receipt.owner, FeedbackOwner::Und);
    assert!(receipt.requires_reassessment);
    assert!(service.dispatch_external(&prepared, &handler).is_err());
    println!(
        "PROJECT_FEEDBACK actual_unified_feedback_service=true actual_root_owner_handler=true cancel_before_apply_denied=true stale_preview_denied=true"
    );
    receipt
}

#[test]
fn actual_project_correction_keeps_event_id_distinct_known_times_and_survives_a_real_database_reopen()
 {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let a = project(&s, "甲项目");
    let b = project(&s, "乙项目");
    let (outcomes, reviews) = reviewed(&s);
    let doc = source(&s, SourceKind::ImportedDocument, "明确记录的原始项目背景");
    let id = event(
        &outcomes,
        &s.registrar.services.episodes,
        std::slice::from_ref(&doc),
        ObservationOrigin::ImportedMaterial,
    );
    let original = outcomes.event(id, &UseScope::LongTerm, &epochs()).unwrap();
    let first = review_command(&s, &original, None, Some(a), 1);
    let dispatched = through_feedback_service(&s, outcomes.clone(), first.clone());
    let first_result = outcomes.correct_project(first.clone(), &|| true).unwrap();
    assert_eq!(first_result.revision, dispatched.revision);
    assert_eq!(
        outcomes.correct_project(first, &|| true).unwrap().revision,
        first_result.revision
    );
    assert_eq!(
        outcomes
            .event(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .event
            .project,
        Some(a)
    );
    let second = review_command(
        &s,
        &original,
        Some(first_result.revision.clone()),
        Some(b),
        2,
    );
    let second_result = outcomes.correct_project(second.clone(), &|| true).unwrap();
    assert_eq!(second_result.revision.entity_id, id);
    assert_eq!(second_result.revision.number, 2);
    let current = outcomes.event(id, &UseScope::LongTerm, &epochs()).unwrap();
    assert_eq!(current.id, id);
    assert_eq!(current.event.project, Some(b));
    assert_eq!(
        current.command.proposal.project, None,
        "original observation is immutable"
    );
    assert_eq!(
        outcomes
            .adopt(original.command.clone())
            .unwrap()
            .event
            .project,
        Some(b),
        "old producer replay cannot remove explicit review"
    );
    assert_eq!(
        outcomes
            .event_as_known(id, &UseScope::LongTerm, &epochs(), &now())
            .unwrap()
            .event
            .project,
        None
    );
    let mut at = now();
    at.utc += chrono::Duration::days(1);
    assert_eq!(
        outcomes
            .event_as_known(id, &UseScope::LongTerm, &epochs(), &at)
            .unwrap()
            .event
            .project,
        Some(a)
    );
    let snapshot = outcomes
        .snapshot_event_ids(&UseScope::LongTerm, None, &at)
        .unwrap();
    assert_eq!(
        snapshot
            .matched
            .iter()
            .chain(&snapshot.unknown_occurrence)
            .find(|p| p.id == id)
            .unwrap()
            .project,
        Some(a)
    );
    assert!(
        outcomes
            .correct_project(review_command(&s, &original, None, None, 3), &|| true)
            .is_err()
    );
    drop(outcomes);
    drop(reviews);
    drop(s);
    let s = Setup::new(dir.path(), false);
    let (outcomes, _) = reviewed(&s);
    let restored = outcomes.event(id, &UseScope::LongTerm, &epochs()).unwrap();
    assert_eq!(restored.id, id);
    assert_eq!(restored.event.project, Some(b));
    assert_eq!(restored.project_review, Some(second_result.revision));
    println!(
        "PROJECT_REVIEW actual_sqlcipher=true same_event_id=true old_producer_preserves_review=true as_known_projects=3 database_reopen=true"
    );
}

#[test]
fn cancelled_project_write_and_withdrawn_historical_feedback_never_restore_an_old_project() {
    use memoweave_domain::ports::*;
    use std::sync::atomic::AtomicUsize;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let a = project(&s, "反馈甲项目");
    let b = project(&s, "反馈乙项目");
    let (outcomes, reviews) = reviewed(&s);
    let doc = source(&s, SourceKind::ImportedDocument, "待核对的项目背景");
    let id = event(
        &outcomes,
        &s.registrar.services.episodes,
        std::slice::from_ref(&doc),
        ObservationOrigin::ImportedMaterial,
    );
    let original = outcomes.event(id, &UseScope::LongTerm, &epochs()).unwrap();
    let cancelled = review_command(&s, &original, None, Some(a), 1);
    let count = AtomicUsize::new(0);
    let before = s.db.memory_seq().unwrap();
    assert!(
        outcomes
            .correct_project(cancelled, &|| count.fetch_add(1, Ordering::SeqCst) < 2)
            .is_err()
    );
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert!(
        reviews
            .current(id, &UseScope::LongTerm, None)
            .unwrap()
            .is_none()
    );
    let first = review_command(&s, &original, None, Some(a), 1);
    let old_proof = first.confirmation.clone();
    let first_result = outcomes.correct_project(first, &|| true).unwrap();
    let second = review_command(&s, &original, Some(first_result.revision), Some(b), 2);
    let second_result = outcomes.correct_project(second, &|| true).unwrap();
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![old_proof.source.clone()],
            purpose: "explicit-project-feedback-withdrawal".into(),
        },
        targets: vec![old_proof.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    assert!(
        outcomes
            .lifecycle_inspect(&command)
            .unwrap()
            .iter()
            .any(|d| d.object_id == id)
    );
    s.sources.apply(&command).unwrap();
    outcomes
        .lifecycle_clean_checked(&command, &|_| true)
        .unwrap();
    assert!(outcomes.event(id, &UseScope::LongTerm, &epochs()).is_err());
    assert_eq!(
        reviews.head_revision(id, &UseScope::LongTerm).unwrap(),
        Some(second_result.revision.clone())
    );
    let remaining =
        s.db.read_view()
            .query(|c| {
                c.query_row(
                    "SELECT count(*) FROM und_work_events WHERE event_id=?1",
                    [id.to_string()],
                    |r| r.get::<_, i64>(0),
                )
            })
            .unwrap();
    assert_eq!(
        remaining, 1,
        "withdrawing only the annotation must not delete the original work observation"
    );
    let next = review_command(&s, &original, Some(second_result.revision), Some(a), 3);
    let fresh = outcomes.correct_project(next, &|| true).unwrap();
    assert_eq!(fresh.revision.number, 3);
    let mut erased_at = now();
    erased_at.utc += chrono::Duration::days(2);
    assert!(
        outcomes
            .event_as_known(id, &UseScope::LongTerm, &epochs(), &erased_at)
            .is_err(),
        "an erased review interval is unknown, not a restored original association"
    );
    assert!(
        outcomes
            .event_as_known(id, &UseScope::LongTerm, &epochs(), &now())
            .is_ok()
    );
    assert_eq!(
        outcomes
            .event(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .event
            .project,
        Some(a)
    );
    println!(
        "PROJECT_WITHDRAWAL cancelled_commit_no_write=true historical_proof_removes_review_history=true no_silent_original_project=true explicit_new_feedback_allowed=true original_work_retained=true"
    );
}

#[test]
fn temporary_project_review_is_volatile_and_a_closed_run_cannot_apply_it_again() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), true);
    let project = project(&s, "已有的临时运行背景项目");
    let (outcomes, reviews) = reviewed(&s);
    let scope = s.request.scope.use_scope.clone();
    let mut record = s.sources.current(&s.parent.source, &scope).unwrap();
    let text = "仅本次任务的明确项目背景";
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
    record.kind = SourceKind::ImportedDocument;
    record.resource.channel = Channel::File;
    record.content_bytes = text.len() as u64;
    record.content_sha256 = format!("{:x}", Sha256::digest(text));
    let record = s.sources.accept(record, text.as_bytes()).unwrap();
    let record = s
        .sources
        .publish_representation(
            &record.source,
            &record.revision,
            RepresentationView {
                source: record.source.clone(),
                revision: record.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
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
    let evidence = EvidenceRef {
        source: record.source,
        source_revision: record.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::Text,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let obs = s
        .registrar
        .services
        .episodes
        .ingest(ObservationInput {
            operation_id: JobId::new(),
            producer_item: RunId::new().to_string(),
            evidence: evidence.clone(),
            origin: ObservationOrigin::ImportedMaterial,
            lane: "r1-project-document".into(),
            topic: None,
            possible_thread_ids: vec![],
            use_scope: scope.clone(),
            processing_epochs: epochs(),
        })
        .unwrap();
    let proposal = WorkEventProposal {
        schema_version: 1,
        proposal_id: RunId::new(),
        episode_id: obs.episode_id,
        thread_id: None,
        project: None,
        actor: None,
        stage: WorkStage::Mentioned,
        level: EvidenceLevel::Reported,
        origin: ObservationOrigin::ImportedMaterial,
        model_generated: true,
        contribution: Contribution::Unknown,
        evidence: vec![FieldEvidence {
            field: "statement".into(),
            reference: evidence,
            exact_quote: None,
        }],
        claimed_receipt: None,
        use_scope: scope.clone(),
    };
    let event = outcomes
        .adopt(OutcomeCommand {
            operation: JobId::new(),
            logical_action: RunId::new(),
            proposal,
            object: None,
            links: vec![],
            epochs: epochs(),
        })
        .unwrap();
    let command = review_command(&s, &event, None, Some(project), 1);
    let before = s.db.memory_seq().unwrap();
    let applied = outcomes.correct_project(command.clone(), &|| true).unwrap();
    assert_eq!(
        outcomes
            .correct_project(command.clone(), &|| true)
            .unwrap()
            .revision,
        applied.revision
    );
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert_eq!(
        s.db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM und_project_reviews", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    outcomes.end_run(s.request.run).unwrap();
    assert!(outcomes.event(event.id, &scope, &epochs()).is_err());
    assert!(outcomes.correct_project(command, &|| true).is_err());
    assert!(reviews.current(event.id, &scope, None).is_err());
    println!(
        "PROJECT_R1 actual_sqlcipher_business_writes=0 idempotent_ram_revision=true closed_run_denied=true"
    );
}

#[test]
fn root_project_preview_is_read_only_apply_is_idempotent_and_changed_authority_cannot_commit() {
    use memoweave_app_runtime::project_feedback::*;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path(), false);
    let a = project(&s, "实际项目预览甲");
    let b = project(&s, "实际项目预览乙");
    let delivered = s
        .deliver(&[
            (OutputFormat::Markdown, RunId::new()),
            (OutputFormat::Docx, RunId::new()),
        ])
        .unwrap();
    let id = delivered.registered[1].saved_work_event;
    let mut clock = now();
    clock.utc += chrono::Duration::days(1);
    let state = Arc::new(std::sync::Mutex::new(TimelineAuthority {
        scope: UseScope::LongTerm,
        epochs: epochs(),
        now: clock,
        memory_seq: s.db.memory_seq().unwrap(),
        allowed: true,
    }));
    let current = state.clone();
    let details = Arc::new(EventDetailService::new(
        s.sources.clone(),
        s.registrar.services.memory.clone(),
        s.registrar.services.outcomes.clone(),
        s.registrar.services.episodes.clone(),
        Arc::new(move || current.lock().unwrap().clone()),
    ));
    let root = RootProjectFeedbackService::new(
        details.clone(),
        DeviceId::new(),
        Resource {
            channel: Channel::TextInput,
            id: "explicit-root-user-project-feedback-fixture".into(),
        },
    )
    .unwrap();
    let DesktopView::ProjectOptions { options } = root.search("实际项目预览甲").unwrap()
    else {
        panic!()
    };
    assert_eq!(options[0].id, a);
    let original = details.detail(id).unwrap();
    let before = s.db.memory_seq().unwrap();
    let DesktopView::ProjectReviewPreview { token, .. } =
        root.preview(id, &original.version, Some(a)).unwrap()
    else {
        panic!()
    };
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert!(details.detail(id).unwrap().project.is_none());
    let DesktopView::ProjectReviewApplied { revision, .. } = root.apply(token).unwrap() else {
        panic!()
    };
    let DesktopView::ProjectReviewApplied {
        revision: replayed, ..
    } = root.apply(token).unwrap()
    else {
        panic!()
    };
    assert_eq!(revision, replayed);
    let corrected = details.detail(id).unwrap();
    assert_eq!(corrected.id, id);
    assert_eq!(corrected.project.unwrap().id, a);
    assert!(
        corrected
            .sources
            .iter()
            .flat_map(|s| &s.units)
            .any(|u| u.label == "结构化归属确认" && u.text.contains("实际项目预览甲"))
    );
    let run_count =
        s.db.read_view()
            .query(|c| c.query_row("SELECT count(*) FROM exe_runs", [], |r| r.get::<_, i64>(0)))
            .unwrap();
    assert_eq!(
        run_count, 1,
        "project feedback must not create an agent execution"
    );
    let next = details.detail(id).unwrap();
    let DesktopView::ProjectReviewPreview { token: stale, .. } =
        root.preview(id, &next.version, Some(b)).unwrap()
    else {
        panic!()
    };
    state.lock().unwrap().epochs.policy += 1;
    let before = s.db.memory_seq().unwrap();
    assert!(root.apply(stale).is_err());
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert_eq!(
        s.registrar
            .services
            .outcomes
            .event(id, &UseScope::LongTerm, &epochs())
            .unwrap()
            .event
            .project,
        Some(a)
    );
    println!(
        "PROJECT_ROOT_UI actual_docx_source=true preview_writes=0 apply_replays=1 same_event_id=true scope_epoch_cut_no_write=true new_execution_runs=0 structured_confirmation_visible=true"
    );
}
