use super::*;
use memoweave_tasks::due_dates::*;

fn command(s: &Setup, id: EntityId, action: TaskUserAction, scope: UseScope) -> TaskUserCommand {
    let intent = TaskUserIntent {
        operation: RunId::new(),
        actor: s.user,
        task: s.repo.task(id, &scope).unwrap().task.revision.clone(),
        use_scope: scope.clone(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        action,
    };
    let proof = common::source(&s.sources, &task_command_confirmation(&intent), 13, scope);
    TaskUserCommand {
        intent,
        confirmation: proof,
    }
}
fn run(s: &Setup, id: EntityId, action: TaskUserAction, scope: UseScope) -> TaskCommandReceipt {
    s.repo
        .command(command(s, id, action, scope), Arc::new(|_| true))
        .unwrap()
}

#[test]
fn twenty_two_calendar_truths_keep_original_occurrence_timezone_and_unknowns() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let cases: Vec<serde_json::Value> = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/lighthouse/date-cases.json")).unwrap(),
    )
    .unwrap();
    assert!(cases.len() >= 20);
    let mut checked = 0;
    for case in cases {
        let zone = case["timezone"].as_str().unwrap();
        let occurred = case["occurred_at"].as_str().map_or(
            OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            |s| OccurrenceTime::Known {
                at: TimeMark {
                    utc: chrono::DateTime::parse_from_rfc3339(s).unwrap().to_utc(),
                    original_timezone: zone.into(),
                    uncertainty_ms: 0,
                },
            },
        );
        let actual = assess_due(case["phrase"].as_str().unwrap(), &occurred, zone, None);
        assert_eq!(
            actual.resolution.primary_value(),
            case["expected"],
            "{}",
            case["id"]
        );
        checked += 1;
        if case["phrase"].as_str().unwrap().contains("下班前") {
            assert!(!matches!(
                actual.resolution,
                memoweave_domain::calendar::CalendarResolution::Date {
                    exact_utc: Some(_),
                    ..
                }
            ));
        }
    }
    assert_eq!(checked, 22);
    let at = OccurrenceTime::Known {
        at: TimeMark {
            utc: chrono::DateTime::parse_from_rfc3339("2026-10-01T00:30:00Z")
                .unwrap()
                .to_utc(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        },
    };
    assert_eq!(
        assess_due("明天", &at, "Asia/Shanghai", Some("America/New_York"))
            .resolution
            .primary_value(),
        serde_json::json!("2026-10-01")
    );
    assert_eq!(
        assess_due("明天", &at, "Asia/Shanghai", None)
            .resolution
            .primary_value(),
        serde_json::json!("2026-10-02")
    );
    let before = assess_due("本周五下班前", &at, "Asia/Shanghai", None);
    assert!(matches!(
        before.resolution,
        memoweave_domain::calendar::CalendarResolution::Date {
            exact_utc: None,
            ..
        }
    ));
}

#[test]
fn explicit_wait_pause_resume_and_cancel_keep_different_states_unknown_acceptance_and_history() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = s
        .repo
        .adopt(s.batch(
            "请你核对灯塔预算。",
            "",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    assert_eq!(
        run(&s, id, TaskUserAction::Start, scope.clone()).state,
        TaskState::InProgress
    );
    assert_eq!(
        run(
            &s,
            id,
            TaskUserAction::Pause {
                reason: "用户暂停，先核对版本".into()
            },
            scope.clone()
        )
        .state,
        TaskState::Blocked
    );
    assert_eq!(
        s.repo.task(id, &scope).unwrap().state_reason.as_deref(),
        Some("用户暂停，先核对版本")
    );
    assert_eq!(
        run(
            &s,
            id,
            TaskUserAction::WaitFor {
                dependency: "等客户确认金额".into()
            },
            scope.clone()
        )
        .state,
        TaskState::WaitingOthers
    );
    let waiting = s.repo.task(id, &scope).unwrap();
    assert_eq!(waiting.task.dependencies[0].resolved, None);
    assert!(waiting.task.due.primary_value().is_null());
    assert_eq!(waiting.task.acceptance, Acceptance::Unknown);
    assert!(!waiting.task.outcome_known);
    assert_eq!(
        run(
            &s,
            id,
            TaskUserAction::ResolveDependency {
                index: 0,
                confirmed: false
            },
            scope.clone()
        )
        .state,
        TaskState::WaitingOthers
    );
    assert_eq!(
        s.repo.task(id, &scope).unwrap().task.dependencies[0].resolved,
        Some(false)
    );
    assert!(matches!(
        s.repo.command(
            command(&s, id, TaskUserAction::Start, scope.clone()),
            Arc::new(|_| true)
        ),
        Err(TaskError::Invalid)
    ));
    assert_eq!(
        run(&s, id, TaskUserAction::Resume, scope.clone()).state,
        TaskState::WaitingOthers
    );
    assert_eq!(
        run(
            &s,
            id,
            TaskUserAction::ResolveDependency {
                index: 0,
                confirmed: true
            },
            scope.clone()
        )
        .state,
        TaskState::Pending
    );
    assert_eq!(
        run(&s, id, TaskUserAction::Start, scope.clone()).state,
        TaskState::InProgress
    );
    assert_eq!(
        run(&s, id, TaskUserAction::Cancel, scope.clone()).state,
        TaskState::Cancelled
    );
    assert!(matches!(
        s.repo.command(
            command(&s, id, TaskUserAction::Start, scope.clone()),
            Arc::new(|_| true)
        ),
        Err(TaskError::Invalid)
    ));
    assert_eq!(
        run(&s, id, TaskUserAction::Reopen, scope.clone()).state,
        TaskState::Pending
    );
    assert_eq!(s.repo.task(id, &scope).unwrap().task.task_id, id);
    assert!(s.count("tsk_task_history") >= 9);
}

#[test]
fn user_due_confirmation_is_idempotent_protected_from_models_and_remains_run_scoped() {
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let temp = tempfile::tempdir().unwrap();
        let s = Setup::new(temp.path(), Arc::new(|_| true));
        let batch = s.batch(
            "请你明天核对灯塔预算。",
            "明天",
            ExtractionIntent::Assignment,
            scope.clone(),
        );
        let id = s.repo.adopt(batch.clone()).unwrap().items[0]
            .task_id
            .unwrap();
        let change = command(
            &s,
            id,
            TaskUserAction::SetDue {
                expression: "下周二".into(),
                timezone: None,
            },
            scope.clone(),
        );
        let receipt = s.repo.command(change.clone(), Arc::new(|_| true)).unwrap();
        assert!(!receipt.needs_clarification);
        for _ in 0..10 {
            assert_eq!(
                s.repo
                    .command(change.clone(), Arc::new(|_| true))
                    .unwrap()
                    .task,
                receipt.task
            );
        }
        let mut rerun = batch.clone();
        rerun.operation = RunId::new();
        s.repo.adopt(rerun).unwrap();
        let current = s.repo.task(id, &scope).unwrap();
        assert_eq!(
            current.task.due.primary_value(),
            serde_json::json!("2026-11-17")
        );
        assert!(current.protected_fields.contains("due"));
        assert_eq!(current.task.acceptance, Acceptance::Unknown);
        let mut tampered = change;
        tampered.intent.action = TaskUserAction::Cancel;
        tampered.intent.operation = RunId::new();
        assert!(matches!(
            s.repo.command(tampered, Arc::new(|_| true)),
            Err(TaskError::Unavailable)
        ));
        if let UseScope::RunOnly { run_id } = scope {
            assert_eq!(s.count("tsk_tasks"), 0);
            assert_eq!(s.count("tsk_user_operations"), 0);
            s.repo.end_run(run_id).unwrap();
            assert!(s.repo.task(id, &UseScope::RunOnly { run_id }).is_err());
        }
    }
}

#[test]
fn a_user_command_cut_at_commit_cannot_change_task_or_leave_a_receipt() {
    use std::sync::atomic::AtomicUsize;
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let id = s
        .repo
        .adopt(s.batch(
            "请你核对灯塔预算。",
            "",
            ExtractionIntent::Assignment,
            UseScope::LongTerm,
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    let before = s
        .repo
        .task(id, &UseScope::LongTerm)
        .unwrap()
        .task
        .revision
        .clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let result = s.repo.command(
        command(&s, id, TaskUserAction::Cancel, UseScope::LongTerm),
        Arc::new(move |_| count.fetch_add(1, Ordering::SeqCst) == 0),
    );
    assert!(matches!(result, Err(TaskError::Unavailable)));
    assert_eq!(
        s.repo.task(id, &UseScope::LongTerm).unwrap().task.revision,
        before
    );
    assert_eq!(s.count("tsk_user_operations"), 0);
    assert!(calls.load(Ordering::SeqCst) >= 2);
}
