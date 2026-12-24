use super::*;
use memoweave_memory::VerificationScope;
use memoweave_policy::{Channel, Resource};
use memoweave_understanding::{contributions::*, episodes::ObservationInput, *};
use std::sync::Mutex;

fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn user_command(
    s: &Setup,
    id: EntityId,
    action: TaskUserAction,
    scope: UseScope,
) -> TaskCommandReceipt {
    let intent = TaskUserIntent {
        operation: RunId::new(),
        actor: s.user,
        task: s.repo.task(id, &scope).unwrap().task.revision.clone(),
        use_scope: scope.clone(),
        processing_epochs: epochs(),
        action,
    };
    let confirmation = common::source(&s.sources, &task_command_confirmation(&intent), 13, scope);
    s.repo
        .command(
            TaskUserCommand {
                intent,
                confirmation,
            },
            Arc::new(|_| true),
        )
        .unwrap()
}
fn create_task(s: &Setup, due: &str, scope: UseScope) -> EntityId {
    let batch = s.batch(
        &format!("请你{due}前核对灯塔预算。"),
        due,
        ExtractionIntent::Assignment,
        scope,
    );
    s.repo.adopt(batch).unwrap().items[0].task_id.unwrap()
}
fn artifact_source(s: &Setup, text: &str, scope: UseScope) -> EvidenceRef {
    let original = common::source(&s.sources, text, 13, scope.clone());
    let mut record = s.sources.current(&original.source, &scope).unwrap();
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
    record.kind = SourceKind::AgentArtifact;
    record.resource = Resource {
        channel: Channel::File,
        id: "trusted-test-receipt-source".into(),
    };
    record.processing = ProcessingState::Received;
    let receipt = s.sources.accept(record, text.as_bytes()).unwrap();
    let unit = DocumentUnit::Text;
    let view = RepresentationView {
        source: receipt.source.clone(),
        revision: receipt.revision.clone(),
        units: vec![ParsedUnit {
            unit: unit.clone(),
            text: text.into(),
            audio_range: None,
        }],
        gaps: vec![],
        audio_layout: None,
        image_layout: None,
        extensions: vec![],
    };
    let parsed = s
        .sources
        .publish_representation(&receipt.source, &receipt.revision, view, false)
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
fn outcome(
    s: &Setup,
    stage: WorkStage,
    scope: Option<VerificationScope>,
    use_scope: UseScope,
) -> EntityId {
    let tool = scope.is_some();
    let logical_action = RunId::new();
    let origin = if tool {
        ObservationOrigin::ToolReceipt
    } else {
        ObservationOrigin::UserConfirmation
    };
    let mut command = OutcomeCommand {
        operation: JobId::new(),
        logical_action,
        proposal: WorkEventProposal {
            schema_version: 1,
            proposal_id: RunId::new(),
            episode_id: EntityId::new(),
            thread_id: None,
            project: Some(s.project),
            actor: if tool { None } else { Some(s.user) },
            stage: stage.clone(),
            level: EvidenceLevel::Reported,
            origin: origin.clone(),
            model_generated: false,
            contribution: Contribution::Unknown,
            evidence: vec![],
            claimed_receipt: None,
            use_scope: use_scope.clone(),
        },
        object: None,
        links: vec![],
        epochs: epochs(),
    };
    let reference = if tool {
        artifact_source(
            s,
            &format!("工具范围契约测试 {scope:?} 动作{logical_action}；未实际对外发送"),
            use_scope.clone(),
        )
    } else {
        common::source(
            &s.sources,
            &stage_confirmation(&command, &stage),
            13,
            use_scope.clone(),
        )
    };
    let observation = s
        .episodes
        .ingest(ObservationInput {
            operation_id: JobId::new(),
            producer_item: logical_action.to_string(),
            evidence: reference.clone(),
            origin,
            lane: "task-stage-fixture".into(),
            topic: None,
            possible_thread_ids: vec![],
            use_scope: use_scope.clone(),
            processing_epochs: epochs(),
        })
        .unwrap();
    command.proposal.episode_id = observation.episode_id;
    command.proposal.evidence.push(FieldEvidence {
        field: "stage".into(),
        reference: reference.clone(),
        exact_quote: None,
    });
    let activity = if let Some(scope) = scope {
        let id = RunId::new();
        command.proposal.claimed_receipt = Some(id);
        OutcomeActivity::Artifact {
            receipt: RegisteredReceipt {
                id,
                scope,
                evidence: reference,
            },
        }
    } else {
        OutcomeActivity::UserConfirmed { stage }
    };
    s.outcome_facts.lock().unwrap().insert(
        logical_action,
        OutcomeFacts {
            activity,
            actor: command.proposal.actor,
            participation: Participation::Unknown,
            creator: if tool {
                CreationOrigin::Agent
            } else {
                CreationOrigin::Human
            },
            extent: "仅本阶段及已绑定任务范围".into(),
        },
    );
    s.outcomes.adopt(command).unwrap().id
}
fn verify(
    s: &Setup,
    id: EntityId,
    event: EntityId,
    coverage: CompletionCoverage,
    scope: UseScope,
) -> TaskVerificationCommand {
    TaskVerificationCommand {
        operation: RunId::new(),
        task: s.repo.task(id, &scope).unwrap().task.revision.clone(),
        event,
        binding_evidence: vec![if matches!(scope, UseScope::RunOnly { .. }) {
            common::source(&s.sources, "本次任务与此阶段的明确绑定", 13, scope.clone())
        } else {
            s.proof.clone()
        }],
        coverage,
        use_scope: scope,
        processing_epochs: epochs(),
    }
}
fn reminder(
    s: &Setup,
    clock: Arc<Mutex<TimeMark>>,
    allowed: Arc<AtomicBool>,
    current_epochs: Arc<Mutex<Epochs>>,
) -> ReminderService {
    ReminderService::new(
        s.repo.clone(),
        s.db.module_writer("TSK").unwrap(),
        s.db.read_view(),
        Arc::new(move || clock.lock().unwrap().clone()),
        Arc::new(move |_, _| allowed.load(Ordering::SeqCst)),
        Arc::new(move || current_epochs.lock().unwrap().clone()),
        (9, 0),
    )
    .unwrap()
}

#[test]
fn scoped_completion_matrix_preserves_drafts_delivery_acceptance_and_unspecified_requirements() {
    let cases = [
        (
            CompletionStandard::UserConfirmedDelivery,
            Some(VerificationScope::DeliveryReceipt),
            WorkStage::Delivered,
            CompletionCoverage::EntireTask,
            true,
        ),
        (
            CompletionStandard::DraftReady,
            Some(VerificationScope::FileBytesMatch),
            WorkStage::SavedCopy,
            CompletionCoverage::EntireTask,
            false,
        ),
        (
            CompletionStandard::DraftReady,
            Some(VerificationScope::DocumentReadBack),
            WorkStage::SavedCopy,
            CompletionCoverage::EntireTask,
            true,
        ),
        (
            CompletionStandard::NewFileSaved,
            Some(VerificationScope::DocumentReadBack),
            WorkStage::SavedCopy,
            CompletionCoverage::StageOnly,
            false,
        ),
        (
            CompletionStandard::NewFileSaved,
            Some(VerificationScope::FileBytesMatch),
            WorkStage::SavedCopy,
            CompletionCoverage::EntireTask,
            true,
        ),
        (
            CompletionStandard::UserConfirmedDelivery,
            None,
            WorkStage::Delivered,
            CompletionCoverage::EntireTask,
            true,
        ),
        (
            CompletionStandard::VerifiedDelivery,
            None,
            WorkStage::Delivered,
            CompletionCoverage::EntireTask,
            false,
        ),
        (
            CompletionStandard::VerifiedDelivery,
            Some(VerificationScope::DeliveryReceipt),
            WorkStage::Delivered,
            CompletionCoverage::EntireTask,
            true,
        ),
        (
            CompletionStandard::VerifiedAcceptance,
            None,
            WorkStage::Accepted,
            CompletionCoverage::EntireTask,
            false,
        ),
        (
            CompletionStandard::VerifiedAcceptance,
            Some(VerificationScope::AcceptanceReceipt),
            WorkStage::Accepted,
            CompletionCoverage::EntireTask,
            true,
        ),
        (
            CompletionStandard::Unspecified,
            Some(VerificationScope::DocumentReadBack),
            WorkStage::SavedCopy,
            CompletionCoverage::EntireTask,
            false,
        ),
    ];
    for (standard, proof, stage, coverage, complete) in cases {
        let temp = tempfile::tempdir().unwrap();
        let s = Setup::new(temp.path(), Arc::new(|_| true));
        let scope = UseScope::LongTerm;
        let id = create_task(&s, "2026年11月20日", scope.clone());
        user_command(
            &s,
            id,
            TaskUserAction::SetCompletionStandard { standard },
            scope.clone(),
        );
        let event = outcome(&s, stage, proof, scope.clone());
        let command = verify(&s, id, event, coverage, scope.clone());
        let result = s
            .repo
            .apply_outcome(command.clone(), Arc::new(|_, _, _| true))
            .unwrap();
        assert_eq!(result.state == TaskState::Completed, complete);
        let current = s.repo.task(id, &scope).unwrap();
        assert_eq!(current.task.outcome_known, complete);
        assert_eq!(current.stage_evidence.len(), 1);
        for _ in 0..10 {
            assert_eq!(
                s.repo
                    .apply_outcome(command.clone(), Arc::new(|_, _, _| true))
                    .unwrap()
                    .task,
                result.task
            );
        }
        let repeat = verify(&s, id, event, command.coverage, scope.clone());
        assert!(
            !s.repo
                .apply_outcome(repeat, Arc::new(|_, _, _| true))
                .unwrap()
                .changed
        );
    }
    println!("TASK_COMPLETION_MATRIX cases=11 unsupported_completion=0");
}

#[test]
fn stage_binding_user_actions_and_final_revocation_cannot_finish_the_wrong_task() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = create_task(&s, "2026年11月20日", scope.clone());
    let event = outcome(
        &s,
        WorkStage::SavedCopy,
        Some(VerificationScope::DocumentReadBack),
        scope.clone(),
    );
    assert!(
        s.repo
            .apply_outcome(
                verify(&s, id, event, CompletionCoverage::EntireTask, scope.clone()),
                Arc::new(|_, _, _| false)
            )
            .is_err()
    );
    assert_eq!(
        s.repo.task(id, &scope).unwrap().task.state,
        TaskState::Pending
    );
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let n = calls.clone();
    assert!(
        s.repo
            .apply_outcome(
                verify(&s, id, event, CompletionCoverage::EntireTask, scope.clone()),
                Arc::new(move |_, _, _| n.fetch_add(1, Ordering::SeqCst) == 0)
            )
            .is_err()
    );
    assert_eq!(
        s.repo.task(id, &scope).unwrap().task.state,
        TaskState::Pending
    );
    user_command(
        &s,
        id,
        TaskUserAction::Pause {
            reason: "等待新要求".into(),
        },
        scope.clone(),
    );
    s.repo
        .apply_outcome(
            verify(&s, id, event, CompletionCoverage::StageOnly, scope.clone()),
            Arc::new(|_, _, _| true),
        )
        .unwrap();
    assert_eq!(
        s.repo.task(id, &scope).unwrap().task.state,
        TaskState::Blocked
    );
    user_command(&s, id, TaskUserAction::MarkCompleted, scope.clone());
    assert!(s.repo.task(id, &scope).unwrap().task.outcome_known);
    user_command(
        &s,
        id,
        TaskUserAction::SetCompletionStandard {
            standard: CompletionStandard::VerifiedDelivery,
        },
        scope.clone(),
    );
    assert_eq!(
        s.repo.task(id, &scope).unwrap().task.state,
        TaskState::AwaitingAcceptance
    );
}

#[test]
fn hundred_service_restarts_and_retransmissions_show_one_notice_then_replanning_uses_only_the_new_deadline()
 {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = create_task(&s, "2026年11月20日", scope.clone());
    let clock = Arc::new(Mutex::new(common::at(13)));
    let allowed = Arc::new(AtomicBool::new(true));
    let policy = Arc::new(Mutex::new(epochs()));
    let service = reminder(&s, clock.clone(), allowed.clone(), policy.clone());
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    user_command(
        &s,
        id,
        TaskUserAction::SetDue {
            expression: "2026年11月21日".into(),
            timezone: None,
        },
        scope.clone(),
    );
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    let cancelled: i64 =
        s.db.read_view()
            .query(|c| {
                c.query_row(
                    "SELECT count(*) FROM tsk_reminder_plans WHERE state='\"cancelled\"'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert_eq!(cancelled, 1);
    *clock.lock().unwrap() = common::at(20);
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    *clock.lock().unwrap() = common::at(21);
    let mut shown = 0;
    for _ in 0..100 {
        let restarted = reminder(&s, clock.clone(), allowed.clone(), policy.clone());
        if let Some(notice) = restarted.poll(id, &scope, &epochs()).unwrap() {
            assert!(notice.notice().date_only);
            assert!(notice.notice().outcome_unknown);
            assert!(restarted.serialized_notice(&notice).is_ok());
            restarted.acknowledge(&notice, true, &epochs()).unwrap();
            shown += 1;
        }
    }
    assert_eq!(shown, 1);
    assert!(!s.repo.task(id, &scope).unwrap().task.outcome_known);
    for _ in 0..3 {
        user_command(
            &s,
            id,
            TaskUserAction::SetDue {
                expression: "2026年11月21日".into(),
                timezone: None,
            },
            scope.clone(),
        );
        assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    }
}

#[test]
fn late_month_old_documents_do_not_replay_notifications_or_assert_noncompletion() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let text = "请你2026年10月13日前核对灯塔预算。";
    let original = common::source(&s.sources, text, 13, scope.clone());
    let mut late = s.sources.current(&original.source, &scope).unwrap();
    late.source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    late.revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    let mut happened = common::at(13);
    happened.utc -= chrono::Duration::days(31);
    late.time.occurred = OccurrenceTime::Known {
        at: happened.clone(),
    };
    late.time.captured_at = happened;
    let accepted = s.sources.accept(late, text.as_bytes()).unwrap();
    let unit = DocumentUnit::UserStatement;
    let view = RepresentationView {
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
    };
    let parsed = s
        .sources
        .publish_representation(&accepted.source, &accepted.revision, view, false)
        .unwrap();
    let reference = EvidenceRef {
        source: parsed.source,
        source_revision: parsed.revision,
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let batch = s.batch_for(
        reference,
        text,
        "2026年10月13日",
        ExtractionIntent::Assignment,
        scope.clone(),
    );
    let id = s.repo.adopt(batch).unwrap().items[0].task_id.unwrap();
    let clock = Arc::new(Mutex::new(common::at(13)));
    let service = reminder(
        &s,
        clock,
        Arc::new(AtomicBool::new(true)),
        Arc::new(Mutex::new(epochs())),
    );
    for _ in 0..10 {
        assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    }
    let task = s.repo.task(id, &scope).unwrap();
    assert_eq!(task.task.state, TaskState::Pending);
    assert!(!task.task.outcome_known);
    assert_eq!(s.count("tsk_reminder_plans"), 0);
}

#[test]
fn hundred_polls_per_due_snooze_and_changed_generation_each_claim_once_virtual_clock() {
    let temp=tempfile::tempdir().unwrap();let s=Setup::new(temp.path(),Arc::new(|_|true));
    let scope=UseScope::LongTerm;let id=create_task(&s,"2026年11月20日",scope.clone());
    let clock=Arc::new(Mutex::new(common::at(20)));let allowed=Arc::new(AtomicBool::new(true));let policy=Arc::new(Mutex::new(epochs()));
    let mut old_claim=None;
    for phase in 0..3 {
        let mut claimed=0;
        for _ in 0..100 {
            let service=reminder(&s,clock.clone(),allowed.clone(),policy.clone());
            if let Some(pending)=service.poll(id,&scope,&epochs()).unwrap(){
                assert_eq!(pending.notice().kind,if phase==1 {ReminderKind::Snoozed}else{ReminderKind::Due});
                assert!(service.serialized_notice(&pending).is_ok());service.acknowledge(&pending,true,&epochs()).unwrap();claimed+=1;old_claim=Some(pending);
            }
        }
        assert_eq!(claimed,1,"phase {phase}");
        if phase==0 {
            let mut until=clock.lock().unwrap().clone();until.utc+=chrono::Duration::minutes(15);
            user_command(&s,id,TaskUserAction::Snooze {until:until.clone()},scope.clone());
            let service=reminder(&s,clock.clone(),allowed.clone(),policy.clone());assert!(service.serialized_notice(old_claim.as_ref().unwrap()).is_err());assert!(service.poll(id,&scope,&epochs()).unwrap().is_none());
            *clock.lock().unwrap()=until;
        }else if phase==1 {
            user_command(&s,id,TaskUserAction::SetDue {expression:"2026年11月21日".into(),timezone:None},scope.clone());
            let service=reminder(&s,clock.clone(),allowed.clone(),policy.clone());assert!(service.serialized_notice(old_claim.as_ref().unwrap()).is_err());assert!(service.poll(id,&scope,&epochs()).unwrap().is_none());
            *clock.lock().unwrap()=common::at(21);
        }
    }
    assert_eq!(s.count("tsk_reminder_plans"),3);
    assert_eq!(s.repo.task(id,&scope).unwrap().task.state,TaskState::Pending);
    assert!(!s.repo.task(id,&scope).unwrap().task.outcome_known);
}

#[test]
fn exact_time_unknown_delivery_and_changes_to_a_past_deadline_never_replay_old_plans() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = create_task(&s, "2026年11月20日", scope.clone());
    let clock = Arc::new(Mutex::new(common::at(13)));
    let service = reminder(
        &s,
        clock.clone(),
        Arc::new(AtomicBool::new(true)),
        Arc::new(Mutex::new(epochs())),
    );
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    user_command(
        &s,
        id,
        TaskUserAction::SetDue {
            expression: "2026年10月13日".into(),
            timezone: None,
        },
        scope.clone(),
    );
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    let active: i64 =
        s.db.read_view()
            .query(|c| {
                c.query_row(
                    "SELECT count(*) FROM tsk_reminder_plans WHERE state='\"scheduled\"'",
                    [],
                    |r| r.get(0),
                )
            })
            .unwrap();
    assert_eq!(active, 0);
    user_command(
        &s,
        id,
        TaskUserAction::SetDue {
            expression: "2026年11月20日14:30".into(),
            timezone: None,
        },
        scope.clone(),
    );
    let mut before = common::at(20);
    before.utc += chrono::Duration::hours(4) + chrono::Duration::minutes(29);
    *clock.lock().unwrap() = before;
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    clock.lock().unwrap().utc += chrono::Duration::minutes(1);
    let pending = service.poll(id, &scope, &epochs()).unwrap().unwrap();
    assert!(!pending.notice().date_only);
    service.acknowledge(&pending, false, &epochs()).unwrap();
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    clock.lock().unwrap().utc += chrono::Duration::minutes(6);
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
}

#[test]
fn snooze_is_explicit_and_old_claims_cannot_revive_after_permission_epochs_change() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = create_task(&s, "2026年11月20日", scope.clone());
    let clock = Arc::new(Mutex::new(common::at(13)));
    let allowed = Arc::new(AtomicBool::new(true));
    let policy = Arc::new(Mutex::new(epochs()));
    let service = reminder(&s, clock.clone(), allowed.clone(), policy.clone());
    let mut until = common::at(13);
    until.utc += chrono::Duration::hours(1);
    user_command(
        &s,
        id,
        TaskUserAction::Snooze {
            until: until.clone(),
        },
        scope.clone(),
    );
    assert!(service.poll(id, &scope, &epochs()).unwrap().is_none());
    *clock.lock().unwrap() = until;
    let pending = service.poll(id, &scope, &epochs()).unwrap().unwrap();
    assert_eq!(pending.notice().kind, ReminderKind::Snoozed);
    allowed.store(false, Ordering::SeqCst);
    assert!(service.serialized_notice(&pending).is_err());
    allowed.store(true, Ordering::SeqCst);
    *policy.lock().unwrap() = Epochs {
        policy: 2,
        deletion: 1,
    };
    assert!(service.serialized_notice(&pending).is_err());
    assert!(
        service
            .poll(
                id,
                &scope,
                &Epochs {
                    policy: 2,
                    deletion: 1
                }
            )
            .unwrap()
            .is_none()
    );
    // An old claim without a native display ACK remains uncertain, never
    // automatically repeated merely because the app or permission restarted.
    assert_eq!(
        s.repo.task(id, &scope).unwrap().task.state,
        TaskState::Pending
    );
    *clock.lock().unwrap() = common::at(20);
    let due = service
        .poll(
            id,
            &scope,
            &Epochs {
                policy: 2,
                deletion: 1,
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(due.notice().kind, ReminderKind::Due);
}

#[test]
fn two_concurrent_service_instances_cannot_both_claim_the_same_notice() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = create_task(&s, "2026年11月20日", scope.clone());
    let clock = Arc::new(Mutex::new(common::at(20)));
    let allowed = Arc::new(AtomicBool::new(true));
    let policy = Arc::new(Mutex::new(epochs()));
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let mut workers = vec![];
    for _ in 0..2 {
        let service = reminder(&s, clock.clone(), allowed.clone(), policy.clone());
        let b = barrier.clone();
        workers.push(std::thread::spawn(move || {
            b.wait();
            service
                .poll(id, &UseScope::LongTerm, &epochs())
                .unwrap()
                .is_some()
        }));
    }
    assert_eq!(
        workers
            .into_iter()
            .map(|w| w.join().unwrap() as usize)
            .sum::<usize>(),
        1
    );
}

#[test]
fn temporary_stage_projection_and_reminder_claims_leave_no_sql_business_state() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let id = create_task(&s, "2026年11月20日", scope.clone());
    let event = outcome(
        &s,
        WorkStage::SavedCopy,
        Some(VerificationScope::DocumentReadBack),
        scope.clone(),
    );
    let before = s.db.memory_seq().unwrap();
    s.repo
        .apply_outcome(
            verify(&s, id, event, CompletionCoverage::StageOnly, scope.clone()),
            Arc::new(|_, _, _| true),
        )
        .unwrap();
    let service = reminder(
        &s,
        Arc::new(Mutex::new(common::at(20))),
        Arc::new(AtomicBool::new(true)),
        Arc::new(Mutex::new(epochs())),
    );
    let pending = service.poll(id, &scope, &epochs()).unwrap().unwrap();
    service.acknowledge(&pending, true, &epochs()).unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert_eq!(s.count("tsk_outcome_operations"), 0);
    assert_eq!(s.count("tsk_reminder_plans"), 0);
    service.end_run(run).unwrap();
    s.repo.end_run(run).unwrap();
    s.outcomes.end_run(run).unwrap();
    s.episodes.end_run(run).unwrap();
    assert!(s.repo.task(id, &scope).is_err());
}

#[cfg(windows)]
#[path = "../../../execution/tests/common/mod.rs"]
mod execution_fixture;
#[cfg(windows)]
#[test]
fn actual_docx_save_readback_und_receipt_and_task_stage_do_not_complete_the_whole_assignment() {
    use memoweave_execution::*;
    use memoweave_reporting::{ReportAst, ReportBlock};
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = create_task(&s, "2026年11月20日", scope.clone());
    let request = execution_fixture::request();
    let directory = temp.path().join("actual-new-files");
    std::fs::create_dir(&directory).unwrap();
    let store = ArtifactStore::new(
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(|| common::at(13)),
    );
    let root = BoundOutputRoot::register(request.scope.output_root.clone(), &directory).unwrap();
    let draft = BackendDraft {
        input_package: request.context.package_id,
        ast: ReportAst {
            schema_version: 1,
            title: "核对预算初稿".into(),
            blocks: vec![ReportBlock::Paragraph {
                text: "仅形成初稿，1200.50元尚未发送。".into(),
                sources: vec![],
            }],
            source_index: vec![],
        },
        uncertainty: vec![],
    };
    let proof = store
        .save(
            &request,
            &draft,
            RunId::new(),
            OutputFormat::Docx,
            &root,
            &|| true,
        )
        .unwrap();
    assert!(directory.join(&proof.receipt().leaf_name).exists());
    let receipt_id: RunId = proof.receipt().artifact.as_uuid().try_into().unwrap();
    let reference = artifact_source(
        &s,
        &serde_json::to_string(proof.receipt()).unwrap(),
        scope.clone(),
    );
    let observed = s
        .episodes
        .ingest(ObservationInput {
            operation_id: JobId::new(),
            producer_item: proof.receipt().artifact.to_string(),
            evidence: reference.clone(),
            origin: ObservationOrigin::ToolReceipt,
            lane: "actual-saved-artifact".into(),
            topic: None,
            possible_thread_ids: vec![],
            use_scope: scope.clone(),
            processing_epochs: epochs(),
        })
        .unwrap();
    let action = proof.receipt().action;
    let proposal = WorkEventProposal {
        schema_version: 1,
        proposal_id: RunId::new(),
        episode_id: observed.episode_id,
        thread_id: None,
        project: Some(s.project),
        actor: None,
        stage: WorkStage::SavedCopy,
        level: EvidenceLevel::ToolVerified,
        origin: ObservationOrigin::ToolReceipt,
        model_generated: false,
        contribution: Contribution::AgentAssisted,
        evidence: vec![FieldEvidence {
            field: "saved_artifact".into(),
            reference: reference.clone(),
            exact_quote: None,
        }],
        claimed_receipt: Some(receipt_id),
        use_scope: scope.clone(),
    };
    s.outcome_facts.lock().unwrap().insert(
        action,
        OutcomeFacts {
            activity: OutcomeActivity::Artifact {
                receipt: RegisteredReceipt {
                    id: receipt_id,
                    scope: VerificationScope::DocumentReadBack,
                    evidence: reference,
                },
            },
            actor: None,
            participation: Participation::DraftCreation,
            creator: CreationOrigin::Agent,
            extent: "已回读的这一份初稿；未对外交付".into(),
        },
    );
    let event = s
        .outcomes
        .adopt(OutcomeCommand {
            operation: JobId::new(),
            logical_action: action,
            proposal,
            object: None,
            links: vec![],
            epochs: epochs(),
        })
        .unwrap()
        .id;
    let command = verify(&s, id, event, CompletionCoverage::StageOnly, scope.clone());
    let result = s
        .repo
        .apply_outcome(command, Arc::new(|_, _, _| true))
        .unwrap();
    assert_eq!(result.state, TaskState::AwaitingAcceptance);
    assert!(!s.repo.task(id, &scope).unwrap().task.outcome_known);
}
