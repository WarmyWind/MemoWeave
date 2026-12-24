#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::importers::ImportWorkerClient;
use std::{path::Path, sync::Arc, time::Instant};
fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        },
    )
}
fn epoch(root: &DesktopRoot) -> u64 {
    root.profile().policy().cache_stamp().unwrap().epochs.policy
}
fn memory(root: &DesktopRoot, enabled: bool) {
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy: epoch(root),
        },
    )
    .unwrap();
}
fn queue(root: &DesktopRoot) -> (Vec<WorkTaskView>, Vec<ReviewCandidateView>) {
    let DesktopView::WorkQueue {
        tasks, candidates, ..
    } = ask(
        root,
        DesktopAction::GetWorkQueue {
            task_after: None,
            candidate_after: None,
        },
    )
    .unwrap()
    else {
        panic!()
    };
    (tasks, candidates)
}
#[test]
fn arbitrary_tokens_and_commands_cannot_create_user_proofs_or_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::GetWorkQueue {
                task_after: None,
                candidate_after: None
            }
        )
        .is_err()
    );
    assert!(
        ask(
            &root,
            DesktopAction::ApplyTaskCandidate {
                token: RunId::new()
            }
        )
        .is_err()
    );
    memory(&root, true);
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::PreviewTaskCandidate {
                candidate: EntityId::new(),
                decision: TaskReviewChoice::Confirm
            }
        )
        .is_err()
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    let forged = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"apply_task_candidate","token":RunId::new(),"actor":EntityId::new(),"source":"forged"}});
    assert!(serde_json::from_value::<IpcRequest>(forged).is_err());
}
#[test]
#[ignore = "actual Qwen -> UND -> same default TSK, native user proofs, task commands, cold reopen and deletion"]
fn actual_local_candidates_are_reviewed_into_persistent_personal_tasks() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let inputs = tempfile::tempdir().unwrap();
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    memory(&root, true);
    ask(
        &root,
        DesktopAction::SetOwnerProfile {
            display_name: "林工".into(),
            expected_revision: None,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    root.configure_work_understanding(&workspace, python)
        .unwrap();
    let text = "林工，下周五前请把灯塔项目的验收预算表整理好，交给王主任。金额按原始凭证核对，不要把草稿当成已提交。";
    let mut sources = vec![];
    for label in ["current-work", "review-and-dismiss"] {
        let path = inputs.path().join(format!("{label}.txt"));
        std::fs::write(&path, text).unwrap();
        let selected = root
            .stage_selected_import(SelectedImport::open(&path).unwrap())
            .unwrap();
        let DesktopView::ImportAdopted { adoption } = ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::Background,
                expected_policy: epoch(&root),
            },
        )
        .unwrap() else {
            panic!()
        };
        let DesktopView::WorkProcessed { candidates, .. } = ask(
            &root,
            DesktopAction::ProcessImportedWork {
                source: adoption.source.clone(),
                expected_revision: adoption.revision.clone(),
                expected_policy: epoch(&root),
            },
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(candidates.len(), 1);
        sources.push((adoption, candidates[0].id));
    }
    assert_eq!(queue(&root).0.len(), 0);
    assert_eq!(queue(&root).1.len(), 2);
    let DesktopView::TaskCandidatePreview { token: stale, .. } = ask(
        &root,
        DesktopAction::PreviewTaskCandidate {
            candidate: sources[0].1,
            decision: TaskReviewChoice::Confirm,
        },
    )
    .unwrap() else {
        panic!()
    };
    memory(&root, false);
    assert!(
        ask(
            &root,
            DesktopAction::GetWorkQueue {
                task_after: None,
                candidate_after: None
            }
        )
        .is_err()
    );
    memory(&root, true);
    assert!(ask(&root, DesktopAction::ApplyTaskCandidate { token: stale }).is_err());
    let DesktopView::TaskCandidatePreview { token, quote, .. } = ask(
        &root,
        DesktopAction::PreviewTaskCandidate {
            candidate: sources[0].1,
            decision: TaskReviewChoice::Confirm,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(text.contains(&quote));
    let at = Instant::now();
    let applied = ask(&root, DesktopAction::ApplyTaskCandidate { token }).unwrap();
    let confirm_ms = at.elapsed().as_secs_f64() * 1000.;
    assert_eq!(
        serde_json::to_value(&applied).unwrap(),
        serde_json::to_value(ask(&root, DesktopAction::ApplyTaskCandidate { token }).unwrap())
            .unwrap()
    );
    let (mut tasks, pending) = queue(&root);
    assert_eq!(tasks.len(), 1);
    assert_eq!(pending.len(), 1);
    assert_eq!(tasks[0].state, "pending");
    assert_eq!(tasks[0].acceptance, "unknown");
    assert_eq!(tasks[0].due_display, "日期待核对");
    assert!(tasks[0].requirements.iter().any(|s| text.contains(s)));
    let initial = tasks[0].revision.clone();
    let mut controls = vec![];
    for (control, state, acceptance) in [
        (TaskControl::Accept, "pending", "accepted"),
        (TaskControl::Start, "in_progress", "accepted"),
        (TaskControl::Complete, "completed", "accepted"),
        (TaskControl::Reopen, "pending", "accepted"),
        (TaskControl::Cancel, "cancelled", "accepted"),
    ] {
        let at = Instant::now();
        let DesktopView::WorkTaskChanged { task } = ask(
            &root,
            DesktopAction::ControlWorkTask {
                task: tasks[0].revision.clone(),
                control: control.clone(),
                expected_policy: epoch(&root),
            },
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(task.state, state);
        assert_eq!(task.acceptance, acceptance);
        controls.push(serde_json::json!({"control":control,"elapsed_ms":at.elapsed().as_secs_f64()*1000.,"revision":task.revision,"state":task.state}));
        tasks[0] = task;
    }
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        ask(
            &root,
            DesktopAction::ControlWorkTask {
                task: initial,
                control: TaskControl::Complete,
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    let DesktopView::TaskCandidatePreview { token, .. } = ask(
        &root,
        DesktopAction::PreviewTaskCandidate {
            candidate: sources[1].1,
            decision: TaskReviewChoice::Dismiss,
        },
    )
    .unwrap() else {
        panic!()
    };
    ask(&root, DesktopAction::ApplyTaskCandidate { token }).unwrap();
    assert_eq!(queue(&root).1.len(), 0);
    let mut samples = vec![];
    for _ in 0..60 {
        let at = Instant::now();
        assert_eq!(queue(&root).0.len(), 1);
        samples.push(at.elapsed().as_secs_f64() * 1000.)
    }
    samples.sort_by(f64::total_cmp);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .all(|g| g.permission != memoweave_policy::Permission::Cloud)
    );
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    let (cold_tasks, pending) = queue(&cold);
    assert_eq!(cold_tasks.len(), 1);
    assert_eq!(cold_tasks[0].revision, tasks[0].revision);
    assert_eq!(cold_tasks[0].state, "cancelled");
    assert!(pending.is_empty());
    assert!(
        ask(&cold, DesktopAction::ApplyTaskCandidate { token }).is_err(),
        "a serialized token cannot survive its native owner"
    );
    memory(&cold, false);
    assert!(
        ask(
            &cold,
            DesktopAction::GetWorkQueue {
                task_after: None,
                candidate_after: None
            }
        )
        .is_err()
    );
    memory(&cold, true);
    assert!(
        cold.delete_source(&sources[0].0.source)
            .unwrap()
            .local_complete
    );
    assert!(queue(&cold).0.is_empty());
    let out = workspace.join("artifacts/tasks/default-task-review.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"actual_local_qwen":true,"actual_user_correction_sources":true,"sources":sources,"confirm_ms":confirm_ms,"controls":controls,"queue_queries":60,"queue_p50_ms":samples[29],"queue_p95_ms":samples[56],"stale_preview_denied":true,"stale_task_revision_denied_without_write":true,"cold_without_model":true,"dismissed_stays_hidden":true,"deleted_source_removed_task":true,"no_agent_grants":true,"MVP_complete":false})).unwrap()).unwrap();
}
