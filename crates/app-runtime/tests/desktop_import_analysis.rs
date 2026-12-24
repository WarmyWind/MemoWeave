#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_batch::FrozenBatch};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{ProcessingState, importers::ImportWorkerClient};
use memoweave_understanding::import_analysis::*;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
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
fn policy(root: &DesktopRoot) -> u64 {
    root.profile().policy().cache_stamp().unwrap().epochs.policy
}
fn memory(root: &DesktopRoot, enabled: bool) {
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy: policy(root),
        },
    )
    .unwrap();
}
fn rows(root: &DesktopRoot, batch: RunId) -> Vec<ImportAnalysis> {
    let DesktopView::ImportAnalysis { items, .. } =
        ask(root, DesktopAction::GetImportAnalysis { batch }).unwrap()
    else {
        panic!()
    };
    items
}
fn until<T>(mut read: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = read() {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(360),
            "actual background analysis did not settle"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
fn add(root: &DesktopRoot, files: &[PathBuf]) -> RunId {
    let selection = root
        .stage_selected_batch(FrozenBatch::from_files(files).unwrap())
        .unwrap();
    ask(
        root,
        DesktopAction::AdoptImportBatch {
            batch: selection.id,
            purpose: ImportUse::Background,
            expected_policy: policy(root),
        },
    )
    .unwrap();
    selection.id
}
fn notices(root: &DesktopRoot) -> memoweave_notifications::Snapshot {
    let DesktopView::Notifications { snapshot } =
        ask(root, DesktopAction::GetNotifications {}).unwrap()
    else {
        panic!()
    };
    snapshot
}
fn tasks(root: &DesktopRoot) -> i64 {
    root.profile()
        .storage()
        .read_view()
        .query(|c| c.query_row("SELECT count(*) FROM tsk_tasks", [], |r| r.get(0)))
        .unwrap()
}
#[test]
#[ignore = "actual local AppContainer parser and Qwen; automatic analysis, cold interruption, cancellation and withdrawal"]
fn actual_automatic_import_analysis_recovers_without_promoting_historical_assignments() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("profile");
    let inputs = temp.path().join("inputs");
    std::fs::create_dir(&inputs).unwrap();
    let assignment = "林工，下周五前请把灯塔项目的验收预算表整理好，交给王主任。金额按原始凭证核对，不要把草稿当成已提交。";
    let negative = "林工，不用整理验收预算表。刚才读的是示例，不是新的交办，也不需要提交。";
    let first = inputs.join("a-assignment.txt");
    let second = inputs.join("b-negative.txt");
    std::fs::write(&first, assignment).unwrap();
    std::fs::write(&second, negative).unwrap();
    let public = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/readme.md");
    assert!(public.is_file());
    let files = vec![first, second, public];
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client.clone())).unwrap();
    memory(&root, true);
    let batch = add(&root, &files);
    let waiting = until(|| {
        let r = rows(&root, batch);
        (r.len() == 3 && r.iter().all(|r| r.state == AnalysisState::WaitingModel)).then_some(r)
    });
    assert!(waiting.iter().all(|r| r.attempt == 1 && r.result.is_none()));
    assert!(notices(&root).items.iter().any(|n| n.title
        == memoweave_notifications::Title::AnalyzingImports
        && n.state == memoweave_notifications::State::WaitingInput
        && n.total == Some(3)));
    // An actual incomplete installation fails closed; no fake provider or output.
    assert!(
        root.configure_work_understanding(&inputs, python.clone())
            .is_err()
    );
    assert!(
        matches!(ask(&root,DesktopAction::GetWorkUnderstandingStatus{}).unwrap(),DesktopView::WorkUnderstandingStatus{model_state,can_process:false,..} if model_state=="failed")
    );
    assert!(
        rows(&root, batch)
            .iter()
            .all(|r| r.state == AnalysisState::WaitingModel && r.result.is_none())
    );
    drop(root);
    std::thread::sleep(Duration::from_millis(250));
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client.clone())).unwrap();
    root.configure_work_understanding(&workspace, python.clone())
        .unwrap();
    until(|| {
        rows(&root, batch)
            .iter()
            .all(|r| r.state == AnalysisState::WaitingOwner)
            .then_some(())
    });
    ask(
        &root,
        DesktopAction::SetOwnerProfile {
            display_name: "林工".into(),
            expected_revision: None,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let start = Instant::now();
    let before = until(|| {
        let r = rows(&root, batch);
        assert!(
            !r.iter().any(|r| matches!(
                r.state,
                AnalysisState::Failed | AnalysisState::Partial | AnalysisState::Cancelled
            )),
            "{}",
            serde_json::to_string(&r).unwrap()
        );
        (r.iter().any(|r| r.state == AnalysisState::Completed)
            && r.iter().any(|r| r.state == AnalysisState::Running))
        .then_some(r)
    });
    let completed: Vec<_> = before
        .iter()
        .filter(|r| r.state == AnalysisState::Completed)
        .cloned()
        .collect();
    let interrupted = before
        .iter()
        .find(|r| r.state == AnalysisState::Running)
        .unwrap()
        .clone();
    drop(root);
    std::thread::sleep(Duration::from_secs(2));
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(client)).unwrap();
    root.configure_work_understanding(&workspace, python)
        .unwrap();
    let finished = until(|| {
        let r = rows(&root, batch);
        (r.len() == 3 && r.iter().all(|r| r.state.terminal())).then_some(r)
    });
    assert!(
        finished.iter().all(|r| r.state == AnalysisState::Completed),
        "{}",
        serde_json::to_string(&finished).unwrap()
    );
    assert!(finished.iter().all(
        |r| r.result.as_ref().unwrap().processing_warnings == vec!["background_cpu_execution"]
    ));
    for old in &completed {
        assert_eq!(finished.iter().find(|r| r.item == old.item).unwrap(), old);
    }
    assert!(
        finished
            .iter()
            .find(|r| r.item == interrupted.item)
            .unwrap()
            .attempt
            > interrupted.attempt
    );
    let DesktopView::ImportBatchProgress { batch: parsed } =
        ask(&root, DesktopAction::GetImportBatchProgress { batch }).unwrap()
    else {
        panic!()
    };
    for row in &finished {
        let actual = root.imported_source(&row.source).unwrap();
        assert!(matches!(
            actual.0.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        assert_eq!(actual.0.processing, ProcessingState::MemoryPending);
    }
    let assignment_id = parsed
        .items
        .iter()
        .find(|i| {
            i.metadata
                .as_ref()
                .is_some_and(|m| m.name == "a-assignment.txt")
        })
        .unwrap()
        .id;
    let negative_id = parsed
        .items
        .iter()
        .find(|i| {
            i.metadata
                .as_ref()
                .is_some_and(|m| m.name == "b-negative.txt")
        })
        .unwrap()
        .id;
    assert!(
        finished
            .iter()
            .find(|r| r.item == assignment_id)
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .candidates
            > 0
    );
    assert_eq!(
        finished
            .iter()
            .find(|r| r.item == negative_id)
            .unwrap()
            .result
            .as_ref()
            .unwrap()
            .candidates,
        0
    );
    assert_eq!(tasks(&root), 0);
    until(|| {
        notices(&root)
            .items
            .iter()
            .any(|n| {
                n.title == memoweave_notifications::Title::AnalyzingImports
                    && n.state == memoweave_notifications::State::Completed
                    && n.completed == Some(3)
                    && n.total == Some(3)
            })
            .then_some(())
    });
    let samples: Vec<f64> = (0..30)
        .map(|_| {
            let at = Instant::now();
            ask(&root, DesktopAction::GetStatus {}).unwrap();
            at.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    let removed = finished
        .iter()
        .find(|r| r.item == negative_id)
        .unwrap()
        .source
        .clone();
    assert!(root.delete_source(&removed).unwrap().local_complete);
    assert!(!rows(&root, batch).iter().any(|r| r.source == removed));
    let queue_rows: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT count(*) FROM und_import_analysis WHERE source_key=?1",
                [removed.idempotency_key()],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(
        queue_rows, 0,
        "UND owns removal of its technical handoff rows"
    );
    // A new batch is explicitly cancelled while the actual model is running.
    let large_file = inputs.join("explicit-coverage-gap.txt");
    std::fs::write(&large_file, assignment.repeat(100)).unwrap();
    let large_batch = add(&root, &[large_file]);
    let partial = until(|| {
        let r = rows(&root, large_batch);
        (r.len() == 1 && r[0].state.terminal()).then_some(r)
    });
    assert_eq!(partial[0].state, AnalysisState::Partial);
    let gap = partial[0].result.as_ref().unwrap();
    assert!(!gap.complete && gap.skipped_units > 0 && gap.processed_units == 0);
    assert_eq!(tasks(&root), 0);
    let cancelled_file = inputs.join("cancel.txt");
    std::fs::write(&cancelled_file, assignment.repeat(12)).unwrap();
    let cancelled_batch = add(&root, &[cancelled_file]);
    until(|| {
        rows(&root, cancelled_batch)
            .iter()
            .any(|r| r.state == AnalysisState::Running)
            .then_some(())
    });
    ask(
        &root,
        DesktopAction::CancelImportBatch {
            batch: cancelled_batch,
        },
    )
    .unwrap();
    let cancelled = until(|| {
        let r = rows(&root, cancelled_batch);
        (!r.is_empty() && r.iter().all(|r| r.state == AnalysisState::Cancelled)).then_some(r)
    });
    assert!(cancelled.iter().all(|r| r.result.is_none()));
    assert_eq!(tasks(&root), 0);
    let withdrawn_file = inputs.join("withdraw.txt");
    std::fs::write(&withdrawn_file, assignment.repeat(11)).unwrap();
    let withdrawn_batch = add(&root, &[withdrawn_file]);
    until(|| {
        rows(&root, withdrawn_batch)
            .iter()
            .any(|r| r.state == AnalysisState::Running)
            .then_some(())
    });
    memory(&root, false);
    assert!(
        ask(
            &root,
            DesktopAction::GetImportAnalysis {
                batch: withdrawn_batch
            }
        )
        .is_err()
    );
    until(|| {
        notices(&root)
            .items
            .iter()
            .filter(|n| n.title == memoweave_notifications::Title::AnalyzingImports)
            .all(|n| n.state.terminal())
            .then_some(())
    });
    std::thread::sleep(Duration::from_secs(2));
    memory(&root, true);
    let withdrawn = until(|| {
        let r = rows(&root, withdrawn_batch);
        (!r.is_empty() && r.iter().all(|r| r.state == AnalysisState::Cancelled)).then_some(r)
    });
    assert!(withdrawn.iter().all(|r| r.result.is_none()));
    assert_eq!(tasks(&root), 0);
    let out = workspace.join("artifacts/understanding/import-background-analysis.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"actual_local_parser":true,"actual_local_qwen":true,"actual_missing_component_denied":true,"lifecycle_handoff_rows_removed":queue_rows==0,"waiting_model":waiting,"completed_before_cold":completed,"interrupted":interrupted,"finished":finished,"partial_coverage":partial,"cancelled":cancelled,"withdrawn":withdrawn,"status_query_ms":samples,"elapsed_ms":start.elapsed().as_millis(),"actual_tasks_created":0,"general_fact_entity_memory_complete":false,"MVP_complete":false})).unwrap()).unwrap();
}
