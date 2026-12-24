//! Real process-exit cuts in the default session-import producer; zero inference.
use super::*;
use crate::native_import::SelectedImport;
use memoweave_ingestion::{batch_jobs::BatchItemState, importers::ImportWorkerClient};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}
fn parser() -> Arc<ImportWorkerClient> {
    Arc::new(
        ImportWorkerClient::open(
            &workspace(),
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    )
}
fn enabled(root: &DesktopRoot) {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: root.profile.policy().cache_stamp().unwrap().epochs.policy,
        },
    })
    .unwrap();
}
fn rows(root: &DesktopRoot) -> i64 {
    root.profile
        .storage()
        .read_view()
        .query(|c| c.query_row("SELECT count(*) FROM ing_sources", [], |r| r.get(0)))
        .unwrap()
}
#[test]
fn cancelled_session_admission_does_not_open_a_source_or_change_policy() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    enabled(&root);
    let input = temp.path().join("cancelled.md");
    std::fs::write(&input, b"Explicit unadmitted cancellation control.").unwrap();
    let selection = root
        .stage_selected_import(SelectedImport::open(&input).unwrap())
        .unwrap();
    let before = root.profile.policy().cache_stamp().unwrap().epochs;
    let seq = root.profile.storage().memory_seq().unwrap();
    let error = root
        .imports
        .adopt_session(
            selection.id,
            ImportUse::Background,
            before.policy,
            Arc::new(AtomicBool::new(true)),
        )
        .unwrap_err();
    assert_eq!(error.code, "import_cancelled");
    assert_eq!(rows(&root), 0);
    assert_eq!(root.profile.policy().cache_stamp().unwrap().epochs, before);
    assert_eq!(root.profile.storage().memory_seq().unwrap(), seq);
    assert!(!root.imports.has_batch(selection.id).unwrap());
}

#[test]
#[ignore = "native child actor for real abrupt-exit matrix; not a production fault flag"]
fn session_journal_crash_child_actor() {
    let Some(folder) = std::env::var_os("MW_JOURNAL_CHILD_FOLDER").map(PathBuf::from) else {
        return;
    };
    let phase = std::env::var("MW_JOURNAL_CHILD_PHASE").unwrap();
    assert!(["journaled", "raw_stored", "parsed"].contains(&phase.as_str()));
    let root = DesktopRoot::open_with_import_runtime(&folder.join("profile"), None, Some(parser()))
        .unwrap();
    enabled(&root);
    let input = workspace().join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let selection = root
        .stage_selected_import(SelectedImport::open(&input).unwrap())
        .unwrap();
    let id = selection.id;
    let owner = Arc::downgrade(&root.imports);
    let sources = root.modules.sources.clone();
    *root.imports.session_import_hook.lock().unwrap() = Some(Arc::new(move |stage| {
        if stage != phase {
            return;
        }
        let imports = owner.upgrade().unwrap();
        let batch = imports.batch(id).unwrap();
        let source = &batch.items[0].source;
        let current = sources.current(source, &UseScope::LongTerm).ok();
        std::fs::write(folder.join("crash-pin.json"),serde_json::to_vec_pretty(&json!({"stage":stage,"batch":id,"source":source,"ledger_state":batch.items[0].state,"source_revision":current.as_ref().map(|r|&r.revision),"source_sha256":current.map(|r|r.content_sha256),"actual_exit_code":93})).unwrap()).unwrap();
        std::process::exit(93);
    }));
    let _ = root.imports.adopt_session(
        id,
        ImportUse::Background,
        root.profile.policy().cache_stamp().unwrap().epochs.policy,
        Arc::new(AtomicBool::new(false)),
    );
    panic!("real crash cut was not reached")
}
#[test]
#[ignore = "actual default Root/DPAPI/SQLCipher/native AppContainer parser and three real child exits; zero inference"]
fn actual_session_journal_recovers_all_source_publication_windows() {
    let workspace = workspace();
    let folder = workspace
        .join(".local")
        .join(format!("session-journal-{}", RunId::new()));
    std::fs::create_dir_all(&folder).unwrap();
    let input = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let bytes = std::fs::read(&input).unwrap();
    let expected_sha = format!("{:x}", Sha256::digest(&bytes));
    assert_eq!(
        expected_sha,
        "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3"
    );
    let mut results = vec![];
    for phase in ["journaled", "raw_stored", "parsed"] {
        let case = folder.join(phase);
        std::fs::create_dir_all(&case).unwrap();
        let at = Instant::now();
        let output = Command::new(std::env::current_exe().unwrap())
            .creation_flags(0x08000000)
            .args([
                "--exact",
                "desktop_root::session_journal_tests::session_journal_crash_child_actor",
                "--ignored",
                "--nocapture",
            ])
            .env("MW_JOURNAL_CHILD_FOLDER", &case)
            .env("MW_JOURNAL_CHILD_PHASE", phase)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(93),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let pin: Value =
            serde_json::from_slice(&std::fs::read(case.join("crash-pin.json")).unwrap()).unwrap();
        let id: RunId = serde_json::from_value(pin["batch"].clone()).unwrap();
        let source: SourceRef = serde_json::from_value(pin["source"].clone()).unwrap();
        let root =
            DesktopRoot::open_with_import_runtime(&case.join("profile"), None, Some(parser()))
                .unwrap();
        let batch = loop {
            let b = root.imports.batch(id).unwrap();
            if matches!(
                b.items[0].state,
                BatchItemState::Parsed | BatchItemState::MissingInput | BatchItemState::Failed
            ) {
                break b;
            }
            assert!(at.elapsed() < Duration::from_secs(40));
            std::thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.items[0].source, source);
        let event = EntityId::try_from(id.as_uuid()).unwrap();
        let DesktopView::MemoryGraph { graph } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemoryGraph {
                    event: Some(event),
                    after: None,
                },
            })
            .unwrap()
        else {
            panic!("graph")
        };
        assert!(graph.nodes.iter().any(|n| n.entity == Some(event)));
        let date = chrono::Utc::now()
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .date_naive()
            .to_string();
        let DesktopView::Timeline { items, .. } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::TimelinePage { date, cursor: None },
            })
            .unwrap()
        else {
            panic!("timeline")
        };
        assert_eq!(items.iter().filter(|i| i.id == event).count(), 1);
        let revision = if phase == "journaled" {
            assert_eq!(batch.items[0].state, BatchItemState::MissingInput);
            assert_eq!(rows(&root), 0);
            assert!(
                root.modules
                    .sources
                    .current(&source, &UseScope::LongTerm)
                    .is_err()
            );
            assert!(pin["source_revision"].is_null());
            None
        } else {
            assert_eq!(batch.items[0].state, BatchItemState::Parsed);
            assert_eq!(rows(&root), 1);
            let record = root
                .modules
                .sources
                .current(&source, &UseScope::LongTerm)
                .unwrap();
            assert_eq!(record.content_sha256, expected_sha);
            assert_eq!(
                root.modules
                    .sources
                    .display_raw_bytes(&source, &UseScope::LongTerm)
                    .unwrap(),
                bytes
            );
            let view = root
                .modules
                .sources
                .view(&source, &UseScope::LongTerm)
                .unwrap();
            assert!(!view.units.is_empty());
            assert!(view.gaps.is_empty());
            assert!(
                graph
                    .nodes
                    .iter()
                    .any(|n| n.source.as_ref() == Some(&source))
            );
            Some(record.revision)
        };
        let attempt = batch.items[0].attempt;
        drop(root);
        std::thread::sleep(Duration::from_millis(150));
        let root =
            DesktopRoot::open_with_import_runtime(&case.join("profile"), None, Some(parser()))
                .unwrap();
        let cold = root.imports.batch(id).unwrap();
        assert_eq!(cold.items[0].state, batch.items[0].state);
        assert_eq!(cold.items[0].attempt, attempt);
        if let Some(revision) = &revision {
            assert_eq!(
                root.modules
                    .sources
                    .current(&source, &UseScope::LongTerm)
                    .unwrap()
                    .revision,
                *revision
            );
        }
        results.push(json!({"phase":phase,"actual_exit":93,"pin":pin,"recovered_state":cold.items[0].state,"source_rows":rows(&root),"stable_second_reopen":true,"graph_visible":true,"elapsed_ms":at.elapsed().as_secs_f64()*1000.}));
    }
    let mut cancelled = vec![];
    for stage in ["journaled", "raw_stored"] {
        let case = folder.join(format!("cancel-{stage}"));
        std::fs::create_dir_all(&case).unwrap();
        let root =
            DesktopRoot::open_with_import_runtime(&case.join("profile"), None, Some(parser()))
                .unwrap();
        enabled(&root);
        let selection = root
            .stage_selected_import(SelectedImport::open(&input).unwrap())
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let hook_stop = stop.clone();
        *root.imports.session_import_hook.lock().unwrap() = Some(Arc::new(move |phase| {
            if phase == stage {
                hook_stop.store(true, Ordering::Release)
            }
        }));
        let error = root
            .imports
            .adopt_session(
                selection.id,
                ImportUse::Background,
                root.profile.policy().cache_stamp().unwrap().epochs.policy,
                stop,
            )
            .unwrap_err();
        assert_eq!(error.code, "import_cancelled");
        let batch = root.imports.batch(selection.id).unwrap();
        assert!(batch.cancelled);
        assert_eq!(batch.items[0].state, BatchItemState::Cancelled);
        let source = batch.items[0].source.clone();
        let revision = if stage == "journaled" {
            assert_eq!(rows(&root), 0);
            None
        } else {
            assert_eq!(rows(&root), 1);
            let record = root
                .modules
                .sources
                .current(&source, &UseScope::LongTerm)
                .unwrap();
            assert_eq!(record.revision.number, 1);
            assert_eq!(
                root.modules
                    .sources
                    .display_raw_bytes(&source, &UseScope::LongTerm)
                    .unwrap(),
                bytes
            );
            Some(record.revision)
        };
        drop(root);
        std::thread::sleep(Duration::from_millis(150));
        let root =
            DesktopRoot::open_with_import_runtime(&case.join("profile"), None, Some(parser()))
                .unwrap();
        let cold = root.imports.batch(selection.id).unwrap();
        assert!(cold.cancelled);
        assert_eq!(cold.items[0].state, BatchItemState::Cancelled);
        if let Some(revision) = revision {
            assert_eq!(
                root.modules
                    .sources
                    .current(&source, &UseScope::LongTerm)
                    .unwrap()
                    .revision,
                revision
            );
        }
        cancelled.push(json!({"stage":stage,"cancelled":true,"source_rows":rows(&root),"no_resume_on_reopen":true}));
    }
    let case = folder.join("bad_pdf");
    std::fs::create_dir_all(&case).unwrap();
    let bad = case.join("controlled-bad.pdf");
    std::fs::write(
        &bad,
        b"%PDF-1.4\nExplicitly authored malformed parser-failure fixture.\n",
    )
    .unwrap();
    let root =
        DesktopRoot::open_with_import_runtime(&case.join("profile"), None, Some(parser())).unwrap();
    enabled(&root);
    let selection = root
        .stage_selected_import(SelectedImport::open(&bad).unwrap())
        .unwrap();
    assert!(
        root.imports
            .adopt_session(
                selection.id,
                ImportUse::Background,
                root.profile.policy().cache_stamp().unwrap().epochs.policy,
                Arc::new(AtomicBool::new(false))
            )
            .is_err()
    );
    let batch = root.imports.batch(selection.id).unwrap();
    assert_eq!(batch.items[0].state, BatchItemState::Failed);
    assert_eq!(rows(&root), 1);
    let selection = root
        .stage_selected_import(SelectedImport::open(&bad).unwrap())
        .unwrap();
    let error = root
        .imports
        .adopt_session(
            selection.id,
            ImportUse::ThisQuestion,
            root.profile.policy().cache_stamp().unwrap().epochs.policy,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap_err();
    assert_eq!(error.code, "import_failed");
    assert_eq!(rows(&root), 1);
    assert!(!root.imports.has_batch(selection.id).unwrap());
    assert!(root.imports.temporary_source(selection.id).is_err());
    let report = json!({"recorded_at":chrono::Utc::now(),"actual_default_root":true,"actual_child_exits":3,"inference_requests":0,"public_source_sha256":expected_sha,"cases":results,"cancelled_cases":cancelled,"malformed_pdf_failed_ledger":true,"folder":folder.strip_prefix(&workspace).unwrap().to_string_lossy().replace('\\',"/"),"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/ingestion")).unwrap();
    std::fs::write(
        workspace.join("artifacts/ingestion/session-journal.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!("SESSION_JOURNAL_METRICS {report}");
}
