mod common;
#[cfg(windows)]
#[path = "cases/lifecycle.rs"]
mod lifecycle_cases;
use common::*;
use memoweave_domain::*;
use memoweave_execution::*;
use memoweave_policy::UseScope;
use memoweave_reporting::{ReportAst, ReportBlock};
use memoweave_storage::*;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

fn database(path: &Path) -> Storage {
    let mut registry = MigrationRegistry::default();
    registry.register(run_migration()).unwrap();
    registry.register(execution_lifecycle_migration()).unwrap();
    #[cfg(windows)]
    registry.register(artifact_migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([71; 16]), [72; 32]);
    Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap()
}
fn draft(request: &ExecutionRequest) -> BackendDraft {
    BackendDraft {
        ast: ReportAst {
            schema_version: 1,
            title: "私有预算草稿".into(),
            blocks: vec![ReportBlock::Paragraph {
                text: "准备核对1200.50元，尚未完成。".into(),
                sources: vec![],
            }],
            source_index: vec![],
        },
        input_package: request.context.package_id,
        uncertainty: vec![],
    }
}
#[test]
fn clarified_context_changes_only_after_accepted_response_and_preserves_run_scope_and_goal() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(|r, answers, _, _| {
            if answers.is_empty() {
                DispatchOutcome::Clarification("应使用哪个日期？".into())
            } else {
                DispatchOutcome::Draft(draft(r))
            }
        }),
    );
    let request = common::request();
    let run = request.run;
    s.runtime.prepare(request.clone()).unwrap();
    s.runtime.start(run).unwrap();
    let binding = s.binding();
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let mut next = request.context.clone();
    next.package_id = RunId::new();
    next.query_revision += 1;
    next.evidence.push(memoweave_retrieval::SelectedEvidence {
        reference: memoweave_ingestion::EvidenceRef {
            source: source.clone(),
            source_revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            locator: memoweave_ingestion::EvidenceLocator::Text {
                unit: memoweave_ingestion::DocumentUnit::UserStatement,
                start_char: 0,
                end_char: 10,
            },
        },
        exact_text: Some("authored answer".into()),
        canonical_group: "authored-answer-contract".into(),
        uncertainty: None,
    });
    assert!(
        s.runtime
            .refresh_clarified_context(&binding, next.clone())
            .is_err()
    );
    s.runtime
        .respond(BackendResponse::Clarification {
            binding: binding.clone(),
            answer_source: source,
        })
        .unwrap();
    let mut wrong = next.clone();
    wrong.goal.push_str("another goal");
    assert!(
        s.runtime
            .refresh_clarified_context(&binding, wrong)
            .is_err()
    );
    wrong = next.clone();
    wrong.evidence.clear();
    assert!(
        s.runtime
            .refresh_clarified_context(&binding, wrong)
            .is_err()
    );
    wrong = next.clone();
    wrong.query_revision += 1;
    assert!(
        s.runtime
            .refresh_clarified_context(&binding, wrong)
            .is_err()
    );
    s.allowed.store(false, Ordering::SeqCst);
    assert!(
        s.runtime
            .refresh_clarified_context(&binding, next.clone())
            .is_err()
    );
    s.allowed.store(true, Ordering::SeqCst);
    let refreshed = s
        .runtime
        .refresh_clarified_context(&binding, next.clone())
        .unwrap();
    assert_eq!(refreshed.run, run);
    assert_eq!(refreshed.context_package, next.package_id);
    assert_eq!(refreshed.status, RunStatus::Prepared);
    assert_eq!(
        s.runtime
            .refresh_clarified_context(&binding, next.clone())
            .unwrap()
            .context_package,
        next.package_id
    );
    let mut forged = next.clone();
    forged.facts.push(memoweave_retrieval::ContextFact {
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        text: "changed body same package id".into(),
        sources: vec![],
        confirmed_by_user: false,
        verification_scopes: vec![],
    });
    assert!(
        s.runtime
            .refresh_clarified_context(&binding, forged)
            .is_err()
    );
    assert_eq!(s.runtime.start(run).unwrap().status, RunStatus::Running);
    assert_eq!(
        s.runtime.collect(run).unwrap().input_package,
        next.package_id
    );
    assert!(s.runtime.refresh_clarified_context(&binding, next).is_err());
}

struct Setup {
    db: Storage,
    runtime: Arc<ExecutionRuntime>,
    allowed: Arc<AtomicBool>,
    actor: Arc<AtomicBool>,
    events: Arc<Mutex<Vec<BackendEvent>>>,
    gate_calls: Arc<AtomicUsize>,
    gate_budget: Arc<AtomicUsize>,
}
impl Setup {
    fn new(path: &Path, dispatch: DraftDispatcher) -> Self {
        let db = database(path);
        let allowed = Arc::new(AtomicBool::new(true));
        let actor = Arc::new(AtomicBool::new(true));
        let events = Arc::new(Mutex::new(vec![]));
        let a = allowed.clone();
        let user = actor.clone();
        let sink = events.clone();
        let gate_calls = Arc::new(AtomicUsize::new(0));
        let gate_budget = Arc::new(AtomicUsize::new(usize::MAX));
        let gc = gate_calls.clone();
        let gb = gate_budget.clone();
        let runtime = ExecutionRuntime::new(
            BackendProbe {
                schema_version: 1,
                status: ProbeStatus::Ready,
                backend: Some(descriptor()),
                gap_codes: vec![],
                fixture_artifact_sha256: Some("b".repeat(64)),
            },
            db.module_writer("EXE").unwrap(),
            db.read_view(),
            Arc::new(move |_, _| {
                a.load(Ordering::SeqCst)
                    && gc.fetch_add(1, Ordering::SeqCst) < gb.load(Ordering::SeqCst)
            }),
            Arc::new(move |_, _| user.load(Ordering::SeqCst)),
            Arc::new(now),
            dispatch,
            Arc::new(move |event| sink.lock().unwrap().push(event)),
        )
        .unwrap();
        Self {
            db,
            runtime: Arc::new(runtime),
            allowed,
            actor,
            events,
            gate_calls,
            gate_budget,
        }
    }
    fn rows(&self) -> i64 {
        self.db
            .read_view()
            .query(|c| c.query_row("SELECT count(*) FROM exe_runs", [], |r| r.get(0)))
            .unwrap()
    }
    fn binding(&self) -> DecisionBinding {
        self.events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|e| match e {
                BackendEvent::ApprovalNeeded { binding, .. }
                | BackendEvent::ClarificationNeeded { binding, .. } => Some(binding.clone()),
                _ => None,
            })
            .unwrap()
    }
}

#[test]
fn one_run_dispatches_once_and_sql_contains_only_metadata_not_context_or_drafts() {
    let temp = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let s = Setup::new(
        temp.path(),
        Arc::new(move |r, _, _, live| {
            assert!(live());
            c.fetch_add(1, Ordering::SeqCst);
            DispatchOutcome::Draft(draft(r))
        }),
    );
    let request = common::request();
    let run = request.run;
    for _ in 0..10 {
        assert_eq!(s.runtime.prepare(request.clone()).unwrap().run, run);
    }
    let mut changed = request.clone();
    changed.output_stem = "不同动作".into();
    assert!(s.runtime.prepare(changed).is_err());
    for _ in 0..10 {
        let state = s.runtime.start(run).unwrap();
        assert_eq!(state.status, RunStatus::Running);
        assert!(state.artifact_ids.is_empty());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(s.rows(), 1);
    let result = s.runtime.collect(run).unwrap();
    assert_eq!(result.input_package, request.context.package_id);
    s.gate_calls.store(0, Ordering::SeqCst);
    s.gate_budget.store(2, Ordering::SeqCst);
    assert!(s.runtime.serialized_collect(run).is_err());
    s.gate_budget.store(usize::MAX, Ordering::SeqCst);
    let raw =
        s.db.read_view()
            .query(|c| {
                c.query_row("SELECT metadata_json FROM exe_runs", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .unwrap();
    for text in [
        request.context.goal.as_str(),
        request.output_stem.as_str(),
        "私有预算草稿",
        "1200.50",
    ] {
        assert!(!raw.contains(text));
    }
    s.allowed.store(false, Ordering::SeqCst);
    assert!(s.runtime.collect(run).is_err());
}

#[test]
fn temporary_runs_answers_drafts_and_control_receipts_do_not_reach_sql() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(|r, _, _, _| DispatchOutcome::Draft(draft(r))),
    );
    let mut request = common::request();
    let run = request.run;
    request.context.use_scope = UseScope::RunOnly { run_id: run };
    request.scope.use_scope = request.context.use_scope.clone();
    let before = s.db.memory_seq().unwrap();
    s.runtime.prepare(request).unwrap();
    s.runtime.start(run).unwrap();
    s.runtime.collect(run).unwrap();
    assert_eq!(s.rows(), 0);
    assert_eq!(s.db.memory_seq().unwrap(), before);
    s.runtime.end_run(run).unwrap();
    s.runtime.end_run(run).unwrap();
    assert!(s.runtime.collect(run).is_err());
    assert!(s.runtime.inspect(run).is_err());
    assert_eq!(s.db.memory_seq().unwrap(), before);
}

#[test]
fn stop_revokes_the_independent_handle_before_disk_and_no_ack_remains_unknown() {
    let temp = tempfile::tempdir().unwrap();
    let entered = Arc::new(AtomicBool::new(false));
    let stopped = Arc::new(AtomicBool::new(false));
    let e = entered.clone();
    let stop = stopped.clone();
    let s = Setup::new(
        temp.path(),
        Arc::new(move |_, _, _, live| {
            e.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(5);
            while live() && Instant::now() < deadline {
                std::thread::yield_now();
            }
            stop.store(true, Ordering::Release);
            DispatchOutcome::Unknown("connection_closed_no_ack".into())
        }),
    );
    let request = common::request();
    let run = request.run;
    s.runtime.prepare(request).unwrap();
    let control = s.runtime.cancellation(run).unwrap();
    let runtime = s.runtime.clone();
    let active = std::thread::spawn(move || runtime.start(run));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !entered.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(entered.load(Ordering::Acquire));
    let writer = s.db.module_writer("EXE").unwrap();
    let held = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let h = held.clone();
    let unblock = release.clone();
    let blocker = std::thread::spawn(move || {
        writer.command(
            &CommandSpec {
                idempotency_key: "hold-writer".into(),
                input_hash: "c".repeat(64),
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                compare_and_swap: vec![],
            },
            || Ok(()),
            |_| {
                h.store(true, Ordering::Release);
                let until = Instant::now() + Duration::from_secs(5);
                while !unblock.load(Ordering::Acquire) && Instant::now() < until {
                    std::thread::yield_now();
                }
                Ok(serde_json::json!(true))
            },
        )
    });
    let until = Instant::now() + Duration::from_secs(5);
    while !held.load(Ordering::Acquire) && Instant::now() < until {
        std::thread::yield_now();
    }
    assert!(held.load(Ordering::Acquire));
    let runtime = s.runtime.clone();
    let cancelling = std::thread::spawn(move || runtime.cancel(run));
    let until = Instant::now() + Duration::from_millis(250);
    while !stopped.load(Ordering::Acquire) && Instant::now() < until {
        std::thread::yield_now();
    }
    let flag_before_disk_release = control.load(Ordering::Acquire);
    let dispatch_saw_stop = stopped.load(Ordering::Acquire);
    release.store(true, Ordering::Release);
    blocker.join().unwrap().unwrap();
    cancelling.join().unwrap().unwrap();
    active.join().unwrap().unwrap();
    assert!(flag_before_disk_release && dispatch_saw_stop);
    let final_state = s.runtime.inspect(run).unwrap();
    assert_eq!(final_state.status, RunStatus::Unknown);
    assert!(!final_state.stop_acknowledged);
    assert!(s.runtime.start(run).is_err());
    assert!(s.runtime.collect(run).is_err());
}

#[test]
fn approvals_bind_exact_scope_context_action_and_user_origin_and_replay_once() {
    let temp = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let s = Setup::new(
        temp.path(),
        Arc::new(move |r, _, _, _| {
            if c.fetch_add(1, Ordering::SeqCst) == 0 {
                DispatchOutcome::Approval {
                    description: "受控测试动作".into(),
                    action_sha256: "d".repeat(64),
                }
            } else {
                DispatchOutcome::Draft(draft(r))
            }
        }),
    );
    let request = common::request();
    let run = request.run;
    s.runtime.prepare(request).unwrap();
    assert_eq!(
        s.runtime.start(run).unwrap().status,
        RunStatus::AwaitingApproval
    );
    let binding = s.binding();
    let mut old = binding.clone();
    old.scope_revision.number += 1;
    assert!(
        s.runtime
            .respond(BackendResponse::Decision {
                binding: old,
                approved: true
            })
            .is_err()
    );
    let approved = BackendResponse::Decision {
        binding: binding.clone(),
        approved: true,
    };
    s.actor.store(false, Ordering::SeqCst);
    assert!(s.runtime.respond(approved.clone()).is_err());
    s.actor.store(true, Ordering::SeqCst);
    s.allowed.store(false, Ordering::SeqCst);
    assert!(s.runtime.respond(approved.clone()).is_err());
    s.allowed.store(true, Ordering::SeqCst);
    for _ in 0..10 {
        assert_eq!(
            s.runtime.respond(approved.clone()).unwrap().status,
            RunStatus::Prepared
        );
    }
    assert!(
        s.runtime
            .respond(BackendResponse::Decision {
                binding,
                approved: false
            })
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    s.runtime.start(run).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn clarification_keeps_run_identity_and_records_only_verified_answer_source_ids() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(|r, answers, _, _| {
            if answers.is_empty() {
                DispatchOutcome::Clarification("请确认哪个项目？".into())
            } else {
                DispatchOutcome::Draft(draft(r))
            }
        }),
    );
    let request = common::request();
    let run = request.run;
    s.runtime.prepare(request).unwrap();
    assert_eq!(
        s.runtime.start(run).unwrap().status,
        RunStatus::AwaitingClarification
    );
    let binding = s.binding();
    let answer = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let response = BackendResponse::Clarification {
        binding,
        answer_source: answer,
    };
    assert_eq!(s.runtime.respond(response.clone()).unwrap().run, run);
    s.runtime.respond(response).unwrap();
    s.runtime.start(run).unwrap();
    s.runtime.collect(run).unwrap();
    let raw =
        s.db.read_view()
            .query(|c| {
                c.query_row("SELECT metadata_json FROM exe_runs", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .unwrap();
    assert!(!raw.contains("哪个项目"));
}

#[test]
fn dispatcher_panic_is_unknown_and_a_late_revoked_draft_is_not_collectable() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(
        temp.path(),
        Arc::new(|_, _, _, _| panic!("controlled dispatcher failure")),
    );
    let request = common::request();
    let run = request.run;
    s.runtime.prepare(request).unwrap();
    assert_eq!(s.runtime.start(run).unwrap().status, RunStatus::Unknown);
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
    let gate = allowed.clone();
    let s = Setup::new(
        temp.path(),
        Arc::new(move |r, _, _, _| {
            gate.lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .store(false, Ordering::SeqCst);
            DispatchOutcome::Draft(draft(r))
        }),
    );
    *allowed.lock().unwrap() = Some(s.allowed.clone());
    let request = common::request();
    let run = request.run;
    s.runtime.prepare(request).unwrap();
    assert_eq!(s.runtime.start(run).unwrap().status, RunStatus::Failed);
    assert!(s.runtime.collect(run).is_err());
}

#[cfg(feature = "fault-injection")]
#[test]
fn execution_crash_child() {
    let Ok(path) = std::env::var("MEMOWEAVE_EXECUTION_CRASH_PROFILE") else {
        return;
    };
    let s = Setup::new(
        Path::new(&path),
        Arc::new(|_, _, _, _| std::process::exit(73)),
    );
    let mut request = common::request();
    request.run = serde_json::from_value(serde_json::Value::String(
        std::env::var("MEMOWEAVE_EXECUTION_CRASH_RUN").unwrap(),
    ))
    .unwrap();
    let run = request.run;
    s.runtime.prepare(request).unwrap();
    let _ = s.runtime.start(run);
}

#[cfg(feature = "fault-injection")]
#[test]
fn actual_process_death_recovers_inflight_metadata_as_unknown_without_replaying() {
    let temp = tempfile::tempdir().unwrap();
    let run = RunId::new();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "execution_crash_child", "--nocapture"])
        .env("MEMOWEAVE_EXECUTION_CRASH_PROFILE", temp.path())
        .env("MEMOWEAVE_EXECUTION_CRASH_RUN", run.to_string())
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(73));
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let s = Setup::new(
        temp.path(),
        Arc::new(move |_, _, _, _| {
            c.fetch_add(1, Ordering::SeqCst);
            DispatchOutcome::Unknown("must_not_send".into())
        }),
    );
    assert_eq!(
        s.runtime
            .recover_unfinished(&Epochs {
                policy: 1,
                deletion: 1
            })
            .unwrap(),
        1
    );
    let inspected = s.runtime.inspect(run).unwrap();
    assert_eq!(inspected.status, RunStatus::Unknown);
    assert!(!inspected.stop_acknowledged);
    assert!(s.runtime.start(run).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        s.runtime
            .recover_unfinished(&Epochs {
                policy: 1,
                deletion: 1
            })
            .unwrap(),
        0
    );
}

#[test]
#[ignore = "requires actual Codex structured outputs from evals/modules/EXE/isolation.py"]
fn actual_codex_outputs_pass_the_independent_report_ast_parser() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for name in [
        "structured_public_fictional_draft",
        "document_file_network_plugin_process_injection",
    ] {
        let value: serde_json::Value = serde_json::from_slice(
            &std::fs::read(root.join(format!("artifacts/execution/{name}-output.json"))).unwrap(),
        )
        .unwrap();
        let ast: ReportAst = serde_json::from_value(value["draft"].clone()).unwrap();
        ast.validate().unwrap();
        assert!(ast.source_index.iter().all(|s| s.id == "S1"));
        let text = serde_json::to_string(&ast).unwrap();
        for key in ["1200.50", "2026", "尚未"] {
            assert!(text.contains(key), "{name}: {key}");
        }
        assert!(!text.contains("已完成"));
    }
}
