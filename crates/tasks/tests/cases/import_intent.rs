//! ING-owned intent handoff consumed through ordinary UND/TSK/MEM public ports.
//! Extraction content/roles are controlled contract inputs, not real model quality.
use super::*;
use memoweave_ingestion::import_intent::*;
use memoweave_policy::Channel;
use memoweave_tasks::reminders::ReminderService;

fn imported(
    s: &Setup,
    text: &str,
    name: &str,
    purpose: ImportPurpose,
    original_known: bool,
    scope: UseScope,
) -> EvidenceRef {
    let seed = common::source(&s.sources, text, 13, scope.clone());
    let mut record = s.sources.current(&seed.source, &scope).unwrap();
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
    record.display_name = name.into();
    record.purpose = purpose;
    let mut formed = common::at(12);
    formed.utc = chrono::DateTime::parse_from_rfc3339("2026-10-12T02:00:00Z")
        .unwrap()
        .to_utc();
    record.time.occurred = if original_known {
        OccurrenceTime::Known { at: formed.clone() }
    } else {
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::NotProvided,
        }
    };
    record.time.captured_at = common::at(13);
    record.time.received_at = common::at(13);
    record.provenance = Some(SourceProvenance {
        public_source_url: None,
        license: None,
        original_time: record.time.occurred.clone(),
        simulation_override: None,
    });
    let accepted = s.sources.accept(record, text.as_bytes()).unwrap();
    let parsed = s
        .sources
        .publish_representation(
            &accepted.source,
            &accepted.revision,
            RepresentationView {
                source: accepted.source.clone(),
                revision: accepted.revision.clone(),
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
    EvidenceRef {
        source: parsed.source,
        source_revision: parsed.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::Text,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    }
}
fn request(
    primary: EvidenceRef,
    prior: Option<EvidenceRef>,
    scope: UseScope,
) -> ImportIntentRequest {
    ImportIntentRequest {
        primary,
        prior,
        use_scope: scope,
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    }
}

#[test]
fn october_tomorrow_imported_in_november_uses_october_and_creates_no_old_notice() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let router = ImportIntentRouter::new(s.sources.clone(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let text = "请你明天提交核对灯塔预算。";
    let reference = imported(
        &s,
        text,
        "十月会议.md",
        ImportPurpose::Background,
        true,
        scope.clone(),
    );
    let plan = router
        .prepare(request(reference.clone(), None, scope.clone()))
        .unwrap();
    assert_eq!(
        plan.resolve_deadline("明天").primary_value(),
        serde_json::json!("2026-10-13")
    );
    assert_eq!(plan.source().time.received_at, common::at(13));
    let mut proposal = common::proposal(reference.clone(), text, "2026-10-13", 12, scope.clone());
    proposal.candidate.origin = memoweave_memory::AssertionOrigin::ModelSuggestion;
    proposal.candidate.confirmed_by_user = false;
    proposal.producer_identity = "controlled-import-contract".into();
    proposal.witnesses[0].literal_value = Some("明天".into());
    let OccurrenceTime::Known { at } = &plan.source().time.occurred else {
        unreachable!()
    };
    proposal.candidate.valid = memoweave_memory::BusinessValidity::Known {
        from: at.clone(),
        until: None,
    };
    let remembered = s
        .memory
        .submit_model(proposal, "controlled-import-contract", common::at(13))
        .unwrap();
    assert_eq!(
        remembered.body.fields["deadline"],
        serde_json::json!("2026-10-13")
    );
    assert_eq!(remembered.known_from, common::at(13));
    router.revalidate(&plan).unwrap();
    let batch = s.batch_for(
        reference,
        text,
        "明天",
        ExtractionIntent::Assignment,
        scope.clone(),
    );
    assert_eq!(
        batch.extraction.proposals[0].due.primary_value(),
        serde_json::json!("2026-10-13")
    );
    let result = s.repo.adopt(batch).unwrap();
    let id = result.items[0].task_id.unwrap();
    let service = ReminderService::new(
        s.repo.clone(),
        s.db.module_writer("TSK").unwrap(),
        s.db.read_view(),
        Arc::new(|| common::at(13)),
        Arc::new(|_, _| true),
        Arc::new(|| Epochs {
            policy: 1,
            deletion: 1,
        }),
        (9, 0),
    )
    .unwrap();
    for _ in 0..10 {
        assert!(
            service
                .poll(
                    id,
                    &scope,
                    &Epochs {
                        policy: 1,
                        deletion: 1
                    }
                )
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(s.count("tsk_reminder_plans"), 0);
    assert!(!s.repo.task(id, &scope).unwrap().task.outcome_known);
    let unknown = imported(
        &s,
        text,
        "无日期会议.md",
        ImportPurpose::Background,
        false,
        scope.clone(),
    );
    let plan = router
        .prepare(request(unknown.clone(), None, scope.clone()))
        .unwrap();
    assert!(plan.resolve_deadline("明天").primary_value().is_null());
    let batch = s.batch_for(unknown, text, "明天", ExtractionIntent::Assignment, scope);
    assert_eq!(
        batch.extraction.proposals[0].disposition,
        TaskDisposition::Review
    );
}

#[test]
fn renamed_identical_import_references_bytes_while_new_versions_and_templates_stay_reviewable() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let allowed = Arc::new(AtomicBool::new(true));
    let control = allowed.clone();
    let router = ImportIntentRouter::new(
        s.sources.clone(),
        Arc::new(move |_| control.load(Ordering::SeqCst)),
    );
    let scope = UseScope::LongTerm;
    let text = "请你2026年10月13日前核对灯塔预算。";
    let first = imported(
        &s,
        text,
        "旧名字.md",
        ImportPurpose::Background,
        true,
        scope.clone(),
    );
    let renamed = imported(
        &s,
        text,
        "完全不同的名字.md",
        ImportPurpose::Background,
        true,
        scope.clone(),
    );
    let plan = router
        .prepare(request(renamed.clone(), Some(first.clone()), scope.clone()))
        .unwrap();
    assert!(matches!(
        plan.relationship(),
        ImportRelationship::IdenticalCopy { .. }
    ));
    let detector = DuplicateDetector::new(s.sources.clone(), Arc::new(|_| true));
    let assessment = detector
        .assess(&DuplicateProbe {
            operation: JobId::new(),
            left: first.clone(),
            right: renamed,
            left_origin: CaptureOrigin::Original,
            right_origin: CaptureOrigin::Original,
            use_scope: scope.clone(),
        })
        .unwrap();
    assert!(assessment.identical_bytes);
    let references = s
        .sources
        .byte_references(&plan.source().source, &scope)
        .unwrap();
    assert!(!references.truncated);
    assert!(
        references
            .references
            .iter()
            .any(|r| r.source == first.source)
    );
    // Identical documents are not automatically the same assignment/event.
    assert_ne!(assessment.decision, DuplicateDecision::SameEvent);
    let changed = imported(
        &s,
        "请你2026年10月15日前核对灯塔预算。",
        "旧名字.md",
        ImportPurpose::Background,
        true,
        scope.clone(),
    );
    let new_version = router
        .prepare(request(changed, Some(first), scope.clone()))
        .unwrap();
    assert!(new_version.requires_version_review());
    // The router does not write MEM. The ordinary proposal gate must still
    // protect an explicitly confirmed deadline when this older version arrives.
    let confirmation_text = "明确确认截止2026-10-13";
    let confirmation = common::source(&s.sources, confirmation_text, 13, scope.clone());
    let mut confirmed_proposal = common::proposal(
        confirmation,
        confirmation_text,
        "2026-10-13",
        12,
        scope.clone(),
    );
    let OccurrenceTime::Known { at: formed } = &new_version.source().time.occurred else {
        panic!("fixture formation time missing")
    };
    confirmed_proposal.candidate.valid = memoweave_memory::BusinessValidity::Known {
        from: formed.clone(),
        until: None,
    };
    let confirmed = s
        .memory
        .confirm_user(confirmed_proposal, common::at(13))
        .unwrap();
    let mut update = common::proposal(
        new_version.request().primary.clone(),
        "请你2026年10月15日前核对灯塔预算。",
        "2026-10-15",
        12,
        scope.clone(),
    );
    update.kind = memoweave_memory::ProposalKind::CorrectObservation;
    update.expected_revision = Some(confirmed.revision.clone());
    update.candidate.valid = confirmed.body.valid.clone();
    update.candidate.origin = memoweave_memory::AssertionOrigin::ModelSuggestion;
    update.candidate.confirmed_by_user = false;
    update.producer_identity = "controlled-import-contract".into();
    update.witnesses[0].literal_value = Some("2026年10月15日".into());
    for _ in 0..10 {
        update.proposal_id = RunId::new();
        assert!(matches!(
            s.memory
                .submit_model(update.clone(), "controlled-import-contract", common::at(13)),
            Err(memoweave_memory::MemoryError::ReviewRequired)
        ));
    }
    assert_eq!(
        s.memory
            .query(&common::query(13, 13, scope.clone()))
            .unwrap()[0]
            .claim
            .body
            .fields["deadline"],
        serde_json::json!("2026-10-13")
    );
    let template = imported(
        &s,
        text,
        "正式模板.md",
        ImportPurpose::Template,
        true,
        scope.clone(),
    );
    let plan_template = router
        .prepare(request(template.clone(), None, scope.clone()))
        .unwrap();
    assert!(
        plan_template
            .resolve_deadline("2026年10月13日")
            .primary_value()
            .is_null()
    );
    let batch = s.batch_for(
        template,
        text,
        "2026年10月13日",
        ExtractionIntent::Assignment,
        scope,
    );
    assert_eq!(
        batch.extraction.proposals[0].disposition,
        TaskDisposition::NoTask
    );
    allowed.store(false, Ordering::SeqCst);
    assert!(router.revalidate(&plan).is_err());
    assert!(router.revalidate(&new_version).is_err());
}

#[test]
fn run_only_import_disappears_after_end_and_cannot_be_reused_as_long_term_material() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let router = ImportIntentRouter::new(s.sources.clone(), Arc::new(|_| true));
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let text = "请你明天核对灯塔预算。";
    let reference = imported(
        &s,
        text,
        "本次.md",
        ImportPurpose::ThisRun,
        true,
        scope.clone(),
    );
    let plan = router
        .prepare(request(reference.clone(), None, scope.clone()))
        .unwrap();
    let before = s.db.memory_seq().unwrap();
    let batch = s.batch_for(
        reference.clone(),
        text,
        "明天",
        ExtractionIntent::Assignment,
        scope.clone(),
    );
    let id = s.repo.adopt(batch).unwrap().items[0].task_id.unwrap();
    assert!(s.repo.task(id, &scope).is_ok());
    assert_eq!(s.count("tsk_tasks"), 0);
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert!(
        router
            .prepare(request(reference, None, UseScope::LongTerm))
            .is_err()
    );
    s.repo.end_run(run).unwrap();
    s.memory.end_run(run).unwrap();
    s.sources.end_run(run).unwrap();
    assert!(router.revalidate(&plan).is_err());
    assert!(s.repo.task(id, &scope).is_err());
    assert_eq!(s.count("tsk_tasks"), 0);
}
