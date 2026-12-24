//! Real ING/MEM/TSK + SQLCipher. Proposal text is authored contract input.
use super::*;
use memoweave_domain::ports::*;

fn port(s: &Setup) -> TaskLifecyclePort {
    TaskLifecyclePort {
        tasks: s.repo.clone(),
        gate: Arc::new(|_| true),
    }
}
fn lifecycle(targets: Vec<SourceRef>, action: LifecycleAction) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            allowed_sources: targets.clone(),
            purpose: "task-lifecycle-contract".into(),
        },
        targets,
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}
fn batch(s: &Setup) -> AssignmentBatch {
    s.batch(
        "请你明天核对灯塔预算，金额是100元。",
        "明天",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    )
}
fn confirm(s: &Setup, id: EntityId, action: TaskUserAction) -> TaskUserCommand {
    let intent = TaskUserIntent {
        operation: RunId::new(),
        actor: s.user,
        task: s
            .repo
            .task(id, &UseScope::LongTerm)
            .unwrap()
            .task
            .revision
            .clone(),
        use_scope: UseScope::LongTerm,
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        action,
    };
    let confirmation = common::source(
        &s.sources,
        &task_command_confirmation(&intent),
        14,
        UseScope::LongTerm,
    );
    let command = TaskUserCommand {
        intent,
        confirmation,
    };
    s.repo.command(command.clone(), Arc::new(|_| true)).unwrap();
    command
}

#[test]
fn expiry_reassesses_direct_and_derived_tasks_and_keeps_independent_corroboration() {
    let directory = tempfile::tempdir().unwrap();
    let expiring = Arc::new(std::sync::OnceLock::new());
    let due = Arc::new(AtomicBool::new(false));
    let text_gate: SourceTextRetentionGate = {
        let (due, expiring) = (due.clone(), expiring.clone());
        Arc::new(move |record| {
            !due.load(Ordering::SeqCst) || expiring.get() != Some(&record.source)
        })
    };
    let s = Setup::with_text_gate(directory.path(), Arc::new(|_| true), text_gate.clone());
    let direct_batch = batch(&s);
    let parent = direct_batch.extraction.input.clone();
    expiring.set(parent.source.clone()).unwrap();
    let direct = s.repo.adopt(direct_batch).unwrap().items[0]
        .task_id
        .unwrap();
    let proof = confirm(
        &s,
        direct,
        TaskUserAction::SetDue {
            expression: "后天".into(),
            timezone: None,
        },
    );
    let expected_due = s
        .repo
        .task(direct, &UseScope::LongTerm)
        .unwrap()
        .task
        .due
        .clone();
    let scope = UseScope::LongTerm;
    let original = common::source(&s.sources, "独立保存的原始资料", 13, scope.clone());
    let excerpt = "请你明天整理灯塔原始报价。";
    let transcript = "请你明天复核灯塔工单。";
    let speech = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let record = s
        .sources
        .publish_representation(
            &original.source,
            &original.source_revision,
            RepresentationView {
                source: original.source.clone(),
                revision: original.source_revision.clone(),
                units: vec![
                    ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: excerpt.into(),
                        audio_range: None,
                    },
                    ParsedUnit {
                        unit: speech.clone(),
                        text: transcript.into(),
                        audio_range: None,
                    },
                ],
                gaps: vec![],
                image_layout: None,
                audio_layout: Some(AudioLayout {
                    samples_per_channel: 16000,
                    sample_rate: 16000,
                    channels: 1,
                }),
                extensions: vec![RepresentationExtension {
                    namespace: "task_retention_test".into(),
                    schema_version: 1,
                    artifact: TextArtifact::Excerpt,
                    payload: serde_json::json!({"copy":excerpt}),
                    dependencies: vec![parent.clone()],
                }],
            },
            false,
        )
        .unwrap();
    let reference = |unit, text: &str| EvidenceRef {
        source: record.source.clone(),
        source_revision: record.revision.clone(),
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let borrowed = reference(DocumentUnit::Text, excerpt);
    let independent = reference(speech, transcript);
    let adopt = |reference, text, goal| {
        let batch = s.batch_for_goal(
            reference,
            text,
            goal,
            "明天",
            ExtractionIntent::Assignment,
            scope.clone(),
        );
        s.repo.adopt(batch).unwrap().items[0].task_id.unwrap()
    };
    let dependent_id = adopt(borrowed.clone(), excerpt, "整理灯塔原始报价");
    let unchanged_id = adopt(independent.clone(), transcript, "复核灯塔工单");
    let unchanged_revision = s
        .repo
        .task(unchanged_id, &scope)
        .unwrap()
        .task
        .revision
        .clone();
    due.store(true, Ordering::SeqCst);
    assert!(s.repo.task(direct, &scope).is_err());
    let deadline = common::at(20).utc.timestamp_millis();
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let exact = |source: &SourceRef, end| {
        *source == parent.source && end == deadline && due.load(Ordering::SeqCst)
    };
    s.sources
        .expire_text_if_due(&parent.source, deadline, epochs.clone(), exact)
        .unwrap();
    let receipt = s
        .sources
        .expire_dependent_text_if_due(&parent.source, deadline, epochs.clone(), exact)
        .unwrap();
    assert_eq!(receipt.affected.len(), 1);
    assert!(receipt.affected[0].matches_reference(&borrowed));
    assert!(!receipt.affected[0].matches_reference(&independent));
    let targets = [(parent.source.clone(), deadline, receipt.affected.as_slice())];
    let before = s.db.memory_seq().unwrap();
    let stored_history = s.count("tsk_task_history");
    let checks = std::cell::Cell::new(0);
    assert!(
        s.repo
            .expire_text_if_due(&targets, epochs.clone(), || {
                checks.set(checks.get() + 1);
                checks.get() < 4
            })
            .is_err()
    );
    assert_eq!(checks.get(), 4);
    assert_eq!(s.db.memory_seq().unwrap(), before);
    assert_eq!(s.count("tsk_task_history"), stored_history);
    let started = std::time::Instant::now();
    s.repo
        .expire_text_if_due(&targets, epochs.clone(), || true)
        .unwrap();
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let after = s.db.memory_seq().unwrap();
    s.repo
        .expire_text_if_due(&targets, epochs, || true)
        .unwrap();
    assert_eq!(s.db.memory_seq().unwrap(), after);
    assert_eq!(s.count("tsk_task_history"), 2);
    assert_eq!(s.count("tsk_source_denials"), 0);
    assert_eq!(
        s.sources.display_raw_bytes(&record.source, &scope).unwrap(),
        "独立保存的原始资料".as_bytes()
    );
    assert_eq!(
        s.sources.view(&record.source, &scope).unwrap().units[0].text,
        transcript
    );
    drop(s);
    let cold = Setup::with_text_gate(directory.path(), Arc::new(|_| true), text_gate);
    assert!(cold.repo.task(dependent_id, &scope).is_err());
    let revised = cold.repo.task(direct, &scope).unwrap();
    assert_eq!(revised.task.title, "来源变化，待核对的任务");
    assert_eq!(revised.task.state, TaskState::AwaitingClarification);
    assert_eq!(revised.task.due, expected_due);
    assert_eq!(revised.task.sources, [proof.confirmation]);
    assert_eq!(
        cold.repo.task(unchanged_id, &scope).unwrap().task.revision,
        unchanged_revision
    );
    println!(
        "TSK_TEXT_EXPIRY direct_reassessed=1 derived_removed=1 independent_transcript_kept=1 independent_due_kept=true raw_preserved=true revoked_commit_rolled_back=true replay_writes=0 cold_reopen=true cleanup_ms={elapsed_ms:.3}"
    );
}

#[test]
fn delete_removes_task_history_and_origins_and_blocks_recreation_even_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    let id = s.repo.adopt(b.clone()).unwrap().items[0].task_id.unwrap();
    let p = port(&s);
    let c = lifecycle(
        vec![b.extraction.input.source.clone()],
        LifecycleAction::Delete,
    );
    assert_eq!(p.inspect(&c).unwrap()[0].object_id, id);
    assert!(p.apply(&c).unwrap().complete);
    assert!(p.apply(&c).unwrap().complete);
    assert!(s.repo.task(id, &UseScope::LongTerm).is_err());
    assert_eq!(s.count("tsk_task_history"), 0);
    assert_eq!(s.count("tsk_origins"), 0);
    assert!(s.repo.adopt(b.clone()).is_err());
    let reopened = TaskRepository::new(
        s.db.module_writer("TSK").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.memory.clone(),
        s.canonical.clone(),
        Arc::new(|_| true),
    );
    assert!(reopened.adopt(b).is_err());
}

#[test]
fn surviving_applied_confirmation_keeps_due_but_erases_unsupported_derived_fields() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    let id = s.repo.adopt(b.clone()).unwrap().items[0].task_id.unwrap();
    let proof = confirm(
        &s,
        id,
        TaskUserAction::SetDue {
            expression: "后天".into(),
            timezone: None,
        },
    );
    let before = s.repo.task(id, &UseScope::LongTerm).unwrap();
    port(&s)
        .apply(&lifecycle(
            vec![b.extraction.input.source.clone()],
            LifecycleAction::Exclude,
        ))
        .unwrap();
    let after = s.repo.task(id, &UseScope::LongTerm).unwrap();
    assert_eq!(after.task.due, before.task.due);
    assert_eq!(after.task.due_original.as_deref(), Some("后天"));
    assert_eq!(after.task.title, "来源变化，待核对的任务");
    assert_eq!(after.task.state, TaskState::AwaitingClarification);
    assert_eq!(after.task.project, None);
    assert_eq!(after.task.assignee, None);
    assert!(after.task.requirements.is_empty());
    assert!(after.task.dependencies.is_empty());
    assert!(after.task.sources.contains(&proof.confirmation));
    assert!(!serde_json::to_string(&after).unwrap().contains("100元"));
    assert_eq!(s.count("tsk_task_history"), 1);
    assert_eq!(after.task.revision.number, before.task.revision.number + 1);
}

#[test]
fn deleting_confirmation_does_not_leave_its_due_or_completion_authority() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    let id = s.repo.adopt(b).unwrap().items[0].task_id.unwrap();
    let due = confirm(
        &s,
        id,
        TaskUserAction::SetDue {
            expression: "后天".into(),
            timezone: None,
        },
    );
    let done = confirm(&s, id, TaskUserAction::MarkCompleted);
    port(&s)
        .apply(&lifecycle(
            vec![
                due.confirmation.source.clone(),
                done.confirmation.source.clone(),
            ],
            LifecycleAction::Delete,
        ))
        .unwrap();
    let after = s.repo.task(id, &UseScope::LongTerm).unwrap();
    assert_eq!(after.task.due_original, None);
    assert_eq!(after.task.state, TaskState::AwaitingClarification);
    assert!(!after.task.outcome_known);
    assert!(after.protected_fields.is_empty());
    assert!(s.repo.command(due, Arc::new(|_| true)).is_err());
}

#[test]
fn export_pages_actual_revisions_and_rejects_partial_dependencies_or_wrong_action() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    let id = s.repo.adopt(b.clone()).unwrap().items[0].task_id.unwrap();
    confirm(&s, id, TaskUserAction::MarkCompleted);
    let row = s.repo.task(id, &UseScope::LongTerm).unwrap();
    let all = row
        .task
        .sources
        .iter()
        .chain(&row.context_evidence)
        .map(|e| e.source.clone())
        .collect();
    let p = port(&s);
    let c = lifecycle(all, LifecycleAction::Export);
    let a = p.export(&c, None, 1).unwrap();
    assert_eq!(a.objects.len(), 1);
    let z = p.export(&c, a.next.as_deref(), 128).unwrap();
    assert_eq!(z.objects.len(), 1);
    let mut revisions = a
        .objects
        .into_iter()
        .chain(z.objects)
        .map(|o| o.revision)
        .collect::<Vec<_>>();
    revisions.sort_by_key(|r| r.number);
    assert_eq!(revisions[1], row.task.revision);
    assert!(
        p.export(
            &lifecycle(vec![b.extraction.input.source], LifecycleAction::Export),
            None,
            128
        )
        .is_err()
    );
    let mut wrong = c.clone();
    wrong.action = LifecycleAction::Delete;
    assert!(p.export(&wrong, None, 128).is_err());
    assert!(p.export(&c, None, 129).is_err());
    assert_eq!(s.count("tsk_lifecycle_operations"), 0);
}

#[test]
fn scope_epoch_binary_only_and_final_authority_checks_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    s.repo.adopt(b.clone()).unwrap();
    let c = lifecycle(vec![b.extraction.input.source], LifecycleAction::Delete);
    let p = port(&s);
    let mut wrong = c.clone();
    wrong.scope.allowed_sources.clear();
    assert!(p.apply(&wrong).is_err());
    wrong = c.clone();
    wrong.scope.epochs.policy = 0;
    assert!(p.apply(&wrong).is_err());
    wrong = c.clone();
    wrong.artifacts = LifecycleArtifacts::BinaryOnly;
    assert!(p.apply(&wrong).is_err());
    let denied = TaskLifecyclePort {
        tasks: s.repo.clone(),
        gate: Arc::new(|_| false),
    };
    assert!(denied.apply(&c).is_err());
    assert!(
        denied
            .export(&lifecycle(c.targets, LifecycleAction::Export), None, 1)
            .is_err()
    );
    assert_eq!(s.count("tsk_tasks"), 1);
    assert_eq!(s.count("tsk_lifecycle_operations"), 0);
}

#[test]
fn reparse_preserves_explicit_due_and_wait_dependency_but_removes_stale_model_content() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    let id = s.repo.adopt(b.clone()).unwrap().items[0].task_id.unwrap();
    confirm(
        &s,
        id,
        TaskUserAction::SetDue {
            expression: "后天".into(),
            timezone: None,
        },
    );
    confirm(
        &s,
        id,
        TaskUserAction::WaitFor {
            dependency: "等待负责人确认新的预算版本".into(),
        },
    );
    let original = b.extraction.input;
    let mut view = s
        .sources
        .view(&original.source, &UseScope::LongTerm)
        .unwrap();
    view.units[0].text = "更正后的材料不包含原来的分派或金额。".into();
    s.sources
        .publish_representation(&original.source, &original.source_revision, view, false)
        .unwrap();
    assert!(s.repo.task(id, &UseScope::LongTerm).is_err());
    let p = port(&s);
    let c = lifecycle(vec![original.source], LifecycleAction::Reindex);
    assert!(p.apply(&c).unwrap().complete);
    let row = s.repo.task(id, &UseScope::LongTerm).unwrap();
    assert_eq!(row.task.due_original.as_deref(), Some("后天"));
    assert_eq!(row.task.state, TaskState::WaitingOthers);
    assert_eq!(row.task.dependencies.len(), 1);
    assert_eq!(
        row.task.dependencies[0].description,
        "等待负责人确认新的预算版本"
    );
    assert!(row.origins.is_empty());
    assert!(!serde_json::to_string(&row).unwrap().contains("100元"));
    let revision = row.task.revision.clone();
    p.apply(&c).unwrap();
    assert_eq!(
        s.repo.task(id, &UseScope::LongTerm).unwrap().task.revision,
        revision
    );
}

#[test]
fn deletion_clears_pending_candidates_as_well_as_current_and_historical_snapshots() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    let id = s.repo.adopt(b.clone()).unwrap().items[0].task_id.unwrap();
    let original = b.extraction.input;
    let mut view = s
        .sources
        .view(&original.source, &UseScope::LongTerm)
        .unwrap();
    let text = "请你整理灯塔材料。";
    view.units[0].text = text.into();
    let changed = s
        .sources
        .publish_representation(&original.source, &original.source_revision, view, false)
        .unwrap();
    let reference = EvidenceRef {
        source: changed.source,
        source_revision: changed.revision,
        locator: EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let b = s.batch_for(
        reference,
        text,
        "",
        ExtractionIntent::Assignment,
        UseScope::LongTerm,
    );
    assert_eq!(
        s.repo.adopt(b).unwrap().items[0].effect,
        AssignmentEffect::Candidate
    );
    assert_eq!(s.count("tsk_candidates"), 1);
    port(&s)
        .apply(&lifecycle(vec![original.source], LifecycleAction::Delete))
        .unwrap();
    assert_eq!(s.count("tsk_candidates"), 0);
    assert_eq!(s.count("tsk_task_history"), 0);
    assert!(s.repo.task(id, &UseScope::LongTerm).is_err());
}

#[test]
fn r1_is_not_accepted_as_a_persistent_cleanup_target_and_ends_through_run_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let run_id = RunId::new();
    let scope = UseScope::RunOnly { run_id };
    let b = s.batch(
        "请你明天核对灯塔预算，金额是100元。",
        "明天",
        ExtractionIntent::Assignment,
        scope.clone(),
    );
    let original = b.extraction.input.clone();
    let id = s.repo.adopt(b.clone()).unwrap().items[0].task_id.unwrap();
    assert!(s.repo.task(id, &scope).is_ok());
    assert_eq!(s.count("tsk_tasks"), 0);
    port(&s)
        .apply(&lifecycle(vec![original.source], LifecycleAction::Delete))
        .unwrap_err();
    assert!(s.repo.task(id, &scope).is_ok());
    s.repo.end_run(run_id).unwrap();
    assert!(s.repo.task(id, &scope).is_err());
    assert_eq!(s.count("tsk_tasks"), 0);
}

#[test]
fn reused_lifecycle_operation_with_different_targets_does_not_deny_the_other_source() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let a = batch(&s);
    let b = batch(&s);
    s.repo.adopt(a.clone()).unwrap();
    let id = s.repo.adopt(b.clone()).unwrap().items[0].task_id.unwrap();
    let p = port(&s);
    let c = lifecycle(vec![a.extraction.input.source], LifecycleAction::Delete);
    p.apply(&c).unwrap();
    let mut conflict = lifecycle(vec![b.extraction.input.source], LifecycleAction::Delete);
    conflict.operation_id = c.operation_id;
    assert!(p.apply(&conflict).is_err());
    assert!(s.repo.task(id, &UseScope::LongTerm).is_ok());
    assert_eq!(s.count("tsk_source_denials"), 1);
}

#[test]
fn writer_rechecks_authority_after_plan_and_rolls_back_database_changes() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let b = batch(&s);
    s.repo.adopt(b.clone()).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let p = TaskLifecyclePort {
        tasks: s.repo.clone(),
        gate: Arc::new(move |_| counter.fetch_add(1, Ordering::SeqCst) == 0),
    };
    let c = lifecycle(vec![b.extraction.input.source], LifecycleAction::Delete);
    assert!(p.apply(&c).is_err());
    assert!(calls.load(Ordering::SeqCst) >= 2);
    assert_eq!(s.count("tsk_tasks"), 1);
    assert_eq!(s.count("tsk_task_history"), 1);
    assert_eq!(s.count("tsk_source_denials"), 0);
    assert_eq!(s.count("tsk_lifecycle_operations"), 0);
}

#[test]
fn actual_duplicate_merge_backup_is_removed_and_cannot_restore_deleted_content() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let text = "请你明天核对灯塔预算，重点检查合同金额、付款进度与验收资料，记录发现的每一项差异，所有数值保留原始凭证编号。";
    let a = s.audio_source(text, 0);
    let b = s.audio_source(text, 100);
    let left = s
        .repo
        .adopt(s.batch_for(
            a.clone(),
            text,
            "明天",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    s.repo
        .adopt(s.batch_for(
            b.clone(),
            text,
            "明天",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap();
    let change = s
        .canonical
        .apply(CanonicalOperation {
            operation: RunId::new(),
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            use_scope: scope.clone(),
            action: CanonicalAction::AutoLink {
                probe: DuplicateProbe {
                    operation: JobId::new(),
                    left: a.clone(),
                    right: b.clone(),
                    left_origin: CaptureOrigin::Original,
                    right_origin: CaptureOrigin::Original,
                    use_scope: scope.clone(),
                },
            },
        })
        .unwrap();
    let request = TaskReconciliationRequest {
        operation: RunId::new(),
        source_change: change,
        current_user: s.user,
        use_scope: scope.clone(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
    };
    s.repo
        .reconcile_sources(request.clone(), Arc::new(|_| true))
        .unwrap();
    assert_eq!(s.count("tsk_task_merges"), 1);
    let c = lifecycle(vec![a.source.clone()], LifecycleAction::Delete);
    let p = Arc::new(port(&s));
    let mut registry = memoweave_lifecycle::ParticipantRegistry::default();
    registry.register(p.clone()).unwrap();
    registry
        .enable_persistent_type(memoweave_lifecycle::DerivedType {
            name: "task.snapshots".into(),
            owner: "TSK",
            includes_original_binary: false,
        })
        .unwrap();
    registry.require_persistent("task.snapshots").unwrap();
    p.apply(&c).unwrap();
    assert_eq!(s.count("tsk_task_merges"), 0);
    assert_eq!(s.count("tsk_merge_sources"), 0);
    assert!(
        s.repo
            .reconcile_sources(request, Arc::new(|_| true))
            .is_err()
    );
    let remaining = s.repo.task(left, &scope).unwrap();
    assert!(remaining.task.sources.iter().all(|e| e.source != a.source));
    assert!(remaining.task.sources.iter().any(|e| e.source == b.source));
    let raw =
        s.db.read_view()
            .query(|db| {
                db.query_map("SELECT record_json FROM tsk_task_history", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .unwrap();
    for value in raw {
        let row: TaskRecord = serde_json::from_str(&value).unwrap();
        assert!(row.task.sources.iter().all(|e| e.source != a.source));
    }
}

#[test]
#[ignore = "explicit performance run: 200 real SQLCipher tasks, not model-quality evaluation"]
fn actual_task_lifecycle_performance() {
    use std::time::Instant;
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let mut targets = vec![];
    let started = Instant::now();
    for _ in 0..200 {
        let b = batch(&s);
        targets.push(b.extraction.input.source.clone());
        s.repo.adopt(b).unwrap();
    }
    let seed_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(s.count("tsk_tasks"), 200);
    let p = port(&s);
    let c = lifecycle(targets[..100].to_vec(), LifecycleAction::Delete);
    let mut ms = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        assert_eq!(p.inspect(&c).unwrap().len(), 100);
        ms.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    ms.sort_by(f64::total_cmp);
    let at = Instant::now();
    p.apply(&c).unwrap();
    let cleanup_ms = at.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(s.count("tsk_tasks"), 100);
    assert_eq!(s.count("tsk_task_history"), 100);
    println!(
        "TASK_LIFECYCLE_PERF {}",
        serde_json::json!({"actual_sqlcipher":true,"seed_tasks":200,"delete_sources":100,"inspect_samples":30,"seed_ms":seed_ms,"inspect_p50_ms":ms[14],"inspect_p95_ms":ms[28],"cleanup_single_ms":cleanup_ms,"build":"debug","model_called":false})
    );
}
