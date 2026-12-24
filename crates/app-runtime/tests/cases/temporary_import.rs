use super::*;
use memoweave_ingestion::{ImportPurpose, importers::*};
fn public_input() -> (
    std::path::PathBuf,
    std::path::PathBuf,
    Arc<ImportWorkerClient>,
) {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let doc = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "document" && a["relative_path"].as_str().unwrap().ends_with(".md"))
        .unwrap();
    let path = workspace
        .join("data/public/raw")
        .join(doc["relative_path"].as_str().unwrap());
    assert_eq!(
        SelectedImport::open(&path).unwrap().sha256(),
        doc["sha256"].as_str().unwrap()
    );
    (workspace, path, client)
}
fn content_rows(root: &DesktopRoot) -> i64 {
    root.profile().storage().read_view().query(|c|c.query_row("SELECT (SELECT COUNT(*) FROM ing_sources)+(SELECT COUNT(*) FROM ing_revisions)+(SELECT COUNT(*) FROM sto_jobs)+(SELECT COUNT(*) FROM lif_retention_entries)",[],|r|r.get::<_,i64>(0))).unwrap()
}
#[test]
#[ignore = "actual default R1 parser, DPAPI and SQLCipher"]
fn actual_r1_document_parses_without_long_term_memory_grants_or_persistent_input_and_closes_on_drop()
 {
    let (workspace, path, client) = public_input();
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    let original_policy = root.profile().policy().snapshot().unwrap();
    assert!(original_policy.grants.is_empty());
    let select = root
        .stage_selected_import(SelectedImport::open(&path).unwrap())
        .unwrap();
    let start = std::time::Instant::now();
    let DesktopView::ImportAdopted { adoption } = ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: select.id,
            purpose: ImportUse::ThisQuestion,
            expected_policy: revision(&root),
        },
    )
    .unwrap() else {
        panic!("wrong view")
    };
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(adoption.state, "temporary_parsed");
    assert!(adoption.temporary_run.is_some());
    assert!(adoption.units > 0);
    let (record, view) = root.temporary_import_source(select.id).unwrap();
    assert_eq!(record.purpose, ImportPurpose::ThisRun);
    assert!(
        matches!(record.use_scope,memoweave_policy::UseScope::RunOnly{run_id} if Some(run_id)==adoption.temporary_run)
    );
    assert!(!view.units.is_empty());
    assert!(root.imported_source(&record.source).is_err());
    assert_eq!(content_rows(&root), 0);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    assert_eq!(revision(&root), original_policy.epochs.policy);
    assert_eq!(
        std::fs::read_dir(root.profile().directory().join("blobs"))
            .unwrap()
            .count(),
        0
    );
    // Unrelated long-term memory toggles do not convert or grant access to R1.
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: revision(&root),
        },
    )
    .unwrap();
    assert!(root.temporary_import_source(select.id).is_ok());
    assert!(root.imported_source(&record.source).is_err());
    let grants = root.profile().policy().snapshot().unwrap().grants;
    assert!(
        ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: select.id,
                purpose: ImportUse::Background,
                expected_policy: revision(&root)
            }
        )
        .is_err()
    );
    assert_eq!(root.profile().policy().snapshot().unwrap().grants, grants);
    assert_eq!(content_rows(&root), 0);
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: revision(&root),
        },
    )
    .unwrap();
    assert!(root.temporary_import_source(select.id).is_ok());
    let DesktopView::TemporaryImportClosed {
        cleanup_pending, ..
    } = ask(&root, DesktopAction::CloseTemporaryImport { id: select.id }).unwrap()
    else {
        panic!("wrong view")
    };
    assert!(!cleanup_pending);
    assert!(root.temporary_import_source(select.id).is_err());
    assert!(matches!(
        ask(&root, DesktopAction::CloseTemporaryImport { id: select.id }).unwrap(),
        DesktopView::TemporaryImportClosed {
            cleanup_pending: false,
            ..
        }
    ));
    let next = root
        .stage_selected_import(SelectedImport::open(&path).unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: next.id,
            purpose: ImportUse::ThisQuestion,
            expected_policy: revision(&root),
        },
    )
    .unwrap();
    assert!(root.temporary_import_source(next.id).is_ok());
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(cold.temporary_import_source(next.id).is_err());
    assert_eq!(content_rows(&cold), 0);
    let metadata = cold
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_map("SELECT body_json FROM lif_temporary_runs", [], |r| {
                r.get::<_, String>(0)
            })
        })
        .unwrap();
    assert_eq!(metadata.len(), 2);
    assert!(metadata.iter().all(|s| {
        let v: serde_json::Value = serde_json::from_str(s).unwrap();
        v["state"] == "closed" && !s.contains("FancyZones") && !s.contains(&record.content_sha256)
    }));
    let result = serde_json::json!({"kind":"actual-default-r1-public-document","elapsed_ms":elapsed_ms,"units":adoption.units,"default_memory_grants":0,"persistent_content_jobs_retention_rows":0,"original_time_unknown":matches!(record.time.occurred,OccurrenceTime::Unknown{..}),"explicit_close_erased":true,"owner_drop_closed_remaining_run":true,"cold_reopen_cannot_read":true,"question_or_Agent_attachment_complete":false});
    std::fs::write(
        workspace.join("artifacts/import/temporary-import.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("R1_IMPORT_ACTUAL {}", result);
}

#[test]
#[ignore = "actual R1 native worker and source erasure only after real process exit"]
fn actual_r1_close_restricts_immediately_and_erases_only_after_native_worker_join() {
    use super::cancellation::Observed;
    use std::{
        sync::{Mutex, mpsc},
        time::{Duration, Instant},
    };
    let (workspace, path, client) = public_input();
    let dir = tempfile::tempdir().unwrap();
    let (ready, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    let root = DesktopRoot::open_with_import_monitor(
        dir.path(),
        None,
        Some(client),
        Arc::new(move |p| {
            ready.send(p).unwrap();
            wait.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }),
    )
    .unwrap();
    let selected = root
        .stage_selected_import(SelectedImport::open(&path).unwrap())
        .unwrap();
    let owner = root.clone();
    let expected_policy = revision(&root);
    let worker = std::thread::spawn(move || {
        ask(
            &owner,
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::ThisQuestion,
                expected_policy,
            },
        )
    });
    let ImportProgress::WorkerReady {
        broker_pid,
        worker_pid,
    } = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    let broker = Observed::open(broker_pid);
    let parser = Observed::open(worker_pid);
    assert!(root.temporary_import_source(selected.id).is_ok());
    let at = Instant::now();
    let DesktopView::TemporaryImportClosed {
        cleanup_pending, ..
    } = ask(
        &root,
        DesktopAction::CloseTemporaryImport { id: selected.id },
    )
    .unwrap()
    else {
        panic!("wrong view")
    };
    assert!(cleanup_pending);
    assert!(root.temporary_import_source(selected.id).is_err());
    assert_eq!(root.work_registry().active_count().unwrap(), 1);
    release.send(()).unwrap();
    assert!(worker.join().unwrap().is_err());
    assert!(broker.exited());
    assert!(parser.exited());
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    assert!(matches!(
        ask(
            &root,
            DesktopAction::CloseTemporaryImport { id: selected.id }
        )
        .unwrap(),
        DesktopView::TemporaryImportClosed {
            cleanup_pending: false,
            ..
        }
    ));
    assert_eq!(content_rows(&root), 0);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    let result = serde_json::json!({"kind":"actual-r1-import-close-and-join","read_restricted_before_join":true,"first_close_pending":true,"broker_and_worker_exited_at_join":true,"persistent_input_rows":0,"completed_after_join":true,"elapsed_including_controlled_500ms_wait_ms":at.elapsed().as_secs_f64()*1000.0});
    std::fs::write(
        workspace.join("artifacts/import/temporary-import-cancel.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("R1_IMPORT_CLOSE {}", result);
}
