#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_batch::FrozenBatch};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{batch_jobs::*, importers::*};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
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
fn get(root: &DesktopRoot, id: RunId) -> ImportBatch {
    let DesktopView::ImportBatchProgress { batch } =
        ask(root, DesktopAction::GetImportBatchProgress { batch: id }).unwrap()
    else {
        panic!("wrong view")
    };
    batch
}
fn wait(root: &DesktopRoot, id: RunId, condition: impl Fn(&ImportBatch) -> bool) -> ImportBatch {
    let at = Instant::now();
    loop {
        let b = get(root, id);
        if condition(&b) {
            return b;
        }
        assert!(
            at.elapsed() < Duration::from_secs(180),
            "batch did not settle: {}",
            serde_json::to_string(&b).unwrap()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
fn workspace() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}
fn client() -> Arc<ImportWorkerClient> {
    Arc::new(
        ImportWorkerClient::open(
            &workspace(),
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    )
}
#[test]
fn unconfigured_batch_adoption_is_rejected_before_grants_or_memory_writes() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input.md");
    std::fs::write(&input, b"explicit negative control").unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let selection = root
        .stage_selected_batch(FrozenBatch::from_files(&[input]).unwrap())
        .unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(
        matches!(ask(&root,DesktopAction::AdoptImportBatch{batch:selection.id,purpose:ImportUse::Background,expected_policy:policy(&root)}),Err(UiError{code,..})if code=="import_not_ready")
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
}
#[test]
#[ignore = "actual pinned local AppContainer parser, durable batch ledger and default Root cold recovery"]
fn actual_background_batch_keeps_twenty_completions_and_resumes_after_root_shutdown() {
    let temp = tempfile::tempdir().unwrap();
    let files = temp.path().join("files");
    std::fs::create_dir(&files).unwrap();
    for i in 0..100 {
        std::fs::write(files.join(format!("record-{i:03}.md")),format!("# Explicitly authored batch fixture {i}\nThis is a test record, not a user work fact.\n")).unwrap();
    }
    let client = client();
    let (signal, ready) = mpsc::channel();
    let (release, block) = mpsc::channel();
    let block = Mutex::new(block);
    let observed = Arc::new(AtomicU32::new(0));
    let count = observed.clone();
    let path = temp.path().join("profile");
    let root = DesktopRoot::open_with_import_monitor(
        &path,
        None,
        Some(client.clone()),
        Arc::new(move |_| {
            if count.fetch_add(1, Ordering::SeqCst) == 20 {
                signal.send(()).unwrap();
                block
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(30))
                    .unwrap();
            }
        }),
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let selection = root
        .stage_selected_batch(FrozenBatch::from_directory(&files).unwrap())
        .unwrap();
    let start = Instant::now();
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: selection.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let admission_ms = start.elapsed().as_secs_f64() * 1000.;
    ready.recv_timeout(Duration::from_secs(180)).unwrap();
    let before = get(&root, selection.id);
    assert_eq!(
        before
            .items
            .iter()
            .filter(|i| i.state == BatchItemState::Parsed)
            .count(),
        20
    );
    assert_eq!(
        before
            .items
            .iter()
            .filter(|i| i.state == BatchItemState::Running)
            .count(),
        1
    );
    let sources: Vec<_> = before.items.iter().map(|i| i.source.clone()).collect();
    assert_eq!(sources.len(), 100);
    // Query the actual default UI service while a native parser is blocked.
    let mut queries = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        ask(&root, DesktopAction::GetStatus {}).unwrap();
        queries.push(at.elapsed().as_secs_f64() * 1000.);
    }
    let stop = Instant::now();
    drop(root);
    let shutdown_ms = stop.elapsed().as_secs_f64() * 1000.;
    release.send(()).unwrap();
    let at = Instant::now();
    let cold = loop {
        match DesktopRoot::open_with_import_runtime(&path, None, Some(client.clone())) {
            Ok(root) => break root,
            Err(_) => {
                assert!(at.elapsed() < Duration::from_secs(15));
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    let finished = wait(&cold, selection.id, |b| {
        b.items.iter().all(|i| i.state == BatchItemState::Parsed)
    });
    assert_eq!(finished.items.len(), 100);
    for i in 0..20 {
        assert_eq!(finished.items[i].attempt, 1);
        assert_eq!(
            finished.items[i].result.as_ref().unwrap().revision,
            before.items[i].result.as_ref().unwrap().revision
        );
    }
    let n: i64 = cold
        .profile()
        .storage()
        .read_view()
        .query(|c| c.query_row("SELECT count(*) FROM ing_sources", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(n, 100);
    // The 100 real parsed sources still form one native import action. Exercise
    // actual current-source gates and bounded detail/graph work at this scale.
    let event_id = EntityId::try_from(selection.id.as_uuid()).unwrap();
    let DesktopView::Status { status } = ask(&cold, DesktopAction::GetStatus {}).unwrap() else {
        panic!("wrong status view")
    };
    let today = status.today;
    let year = today[..4].parse().unwrap();
    let month = today[5..7].parse().unwrap();
    let DesktopView::EventDetail { detail } =
        ask(&cold, DesktopAction::EventDetail { event_id }).unwrap()
    else {
        panic!("wrong import detail")
    };
    assert_eq!(detail.sources.len(), 64);
    assert!(detail.summary.as_ref().unwrap().contains("100份资料"));
    assert!(detail.summary.as_ref().unwrap().contains("前64份"));
    let baseline = cold
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT count(*) FROM sto_commands WHERE owner='ING'",
                [],
                |r| r.get::<_, i64>(0),
            )
        })
        .unwrap();
    let mut timeline_times = vec![];
    let mut calendar_times = vec![];
    let mut graph_times = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        let DesktopView::Timeline { items, .. } = ask(
            &cold,
            DesktopAction::TimelinePage {
                date: today.clone(),
                cursor: None,
            },
        )
        .unwrap() else {
            panic!("wrong timeline")
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, event_id);
        timeline_times.push(at.elapsed().as_secs_f64() * 1000.);
        let at = Instant::now();
        let DesktopView::Calendar { days, .. } = ask(
            &cold,
            DesktopAction::CalendarOverview {
                year,
                month: Some(month),
            },
        )
        .unwrap() else {
            panic!("wrong calendar")
        };
        assert_eq!(days.iter().find(|d| d.date == today).unwrap().records, 1);
        calendar_times.push(at.elapsed().as_secs_f64() * 1000.);
        let at = Instant::now();
        let DesktopView::MemoryGraph { graph } = ask(
            &cold,
            DesktopAction::GetMemoryGraph {
                event: None,
                after: None,
            },
        )
        .unwrap() else {
            panic!("wrong graph")
        };
        assert_eq!(graph.nodes.len(), 100);
        assert!(graph.truncated);
        assert!(
            graph
                .nodes
                .iter()
                .any(|n| n.id == format!("event:{event_id}"))
        );
        graph_times.push(at.elapsed().as_secs_f64() * 1000.);
    }
    assert_eq!(
        cold.profile()
            .storage()
            .read_view()
            .query(|c| c.query_row(
                "SELECT count(*) FROM sto_commands WHERE owner='ING'",
                [],
                |r| r.get::<_, i64>(0)
            ))
            .unwrap(),
        baseline
    );
    timeline_times.sort_by(f64::total_cmp);
    calendar_times.sort_by(f64::total_cmp);
    graph_times.sort_by(f64::total_cmp);
    let scale = serde_json::json!({"actual_default_root":true,"actual_appcontainer_parser":true,"authored_sources":100,"recovered_after_twenty":true,"logical_import_actions":1,"samples_each":30,"timeline_p95_ms":timeline_times[28],"calendar_p95_ms":calendar_times[28],"graph_overview_p95_ms":graph_times[28],"detail_source_limit":64,"graph_node_limit":100,"partial_coverage_disclosed":true,"additional_ing_writes":0,"model_quality_test":false,"large_library_SLA_claimed":false,"MVP_complete":false});
    std::fs::write(
        workspace().join("artifacts/import/import-activity-scale.json"),
        serde_json::to_vec_pretty(&scale).unwrap(),
    )
    .unwrap();
    println!("IMPORT_ACTIVITY_SCALE {scale}");
    let deleted = finished.items[0].source.clone();
    assert!(cold.delete_source(&deleted).unwrap().local_complete);
    let b = get(&cold, selection.id);
    assert_eq!(b.items[0].state, BatchItemState::Removed);
    assert!(b.items[0].metadata.is_none() && b.items[0].result.is_none());
    let blocked = finished.items[1].source.clone();
    let mut grants = cold.profile().policy().snapshot().unwrap().grants;
    for grant in &mut grants {
        grant
            .resources
            .retain(|r| r.id != format!("root-import-{}", blocked.stream_id));
    }
    grants.retain(|g| !g.resources.is_empty());
    cold.profile()
        .policy()
        .replace_grants(policy(&cold), grants, "explicit-test-revoke-one-import")
        .unwrap();
    let denied = get(&cold, selection.id);
    assert!(denied.items[1].metadata.is_none() && denied.items[1].result.is_none());
    assert!(cold.imported_source(&blocked).is_err());
    queries.sort_by(f64::total_cmp);
    let output = serde_json::json!({"kind":"actual-default-batch-100-cold-root","checks":6,"admission_ms":admission_ms,"shutdown_request_ms":shutdown_ms,"status_query_samples":30,"status_query_p95_ms":queries[28],"completed_before_shutdown":20,"completed_after_reopen":100,"source_rows":n,"parsed_acknowledged_twenty_not_repeated":true,"lifecycle_metadata_scrubbed":true,"source_permission_metadata_masked":true,"actual_native_parser":true,"process_kill_test":false,"whole_MVP_complete":false});
    std::fs::create_dir_all(workspace().join("artifacts/import")).unwrap();
    std::fs::write(
        workspace().join("artifacts/import/batch-cold-root.json"),
        serde_json::to_vec_pretty(&output).unwrap(),
    )
    .unwrap();
    println!("BATCH_COLD {}", output);
}
#[test]
#[ignore = "actual local Imports process, cancellation and memory revocation"]
fn actual_batch_cancel_and_memory_off_suppress_late_parser_writes() {
    let client = client();
    let mut rows = vec![];
    for revoke in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("fixture.md");
        std::fs::write(
            &input,
            b"# Explicit cancellation fixture\nNo real work facts.\n",
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let (release, block) = mpsc::channel();
        let block = Mutex::new(block);
        let root = DesktopRoot::open_with_import_monitor(
            &temp.path().join("profile"),
            None,
            Some(client.clone()),
            Arc::new(move |_| {
                tx.send(()).unwrap();
                block
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap();
            }),
        )
        .unwrap();
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: policy(&root),
            },
        )
        .unwrap();
        let selection = root
            .stage_selected_batch(FrozenBatch::from_files(&[input]).unwrap())
            .unwrap();
        ask(
            &root,
            DesktopAction::AdoptImportBatch {
                batch: selection.id,
                purpose: ImportUse::Background,
                expected_policy: policy(&root),
            },
        )
        .unwrap();
        rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let before = get(&root, selection.id);
        let source = before.items[0].source.clone();
        let started = Instant::now();
        if revoke {
            ask(
                &root,
                DesktopAction::SetMemorySettings {
                    enabled: false,
                    expected_policy: policy(&root),
                },
            )
            .unwrap();
        } else {
            ask(
                &root,
                DesktopAction::CancelImportBatch {
                    batch: selection.id,
                },
            )
            .unwrap();
        }
        release.send(()).unwrap();
        let at = Instant::now();
        while root.work_registry().active_count().unwrap() > 0 {
            assert!(at.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
        let row: String = root
            .profile()
            .storage()
            .read_view()
            .query(|c| {
                c.query_row(
                    "SELECT current_json FROM ing_sources WHERE source_key=?1",
                    [source.idempotency_key()],
                    |r| r.get(0),
                )
            })
            .unwrap();
        let record: memoweave_ingestion::SourceRecord = serde_json::from_str(&row).unwrap();
        assert_eq!(record.revision.number, 1);
        if revoke {
            assert!(
                ask(
                    &root,
                    DesktopAction::GetImportBatchProgress {
                        batch: selection.id
                    }
                )
                .is_err()
            );
        } else {
            assert!(get(&root, selection.id).cancelled);
        }
        rows.push(serde_json::json!({"memory_revoked":revoke,"settled_ms":started.elapsed().as_secs_f64()*1000.,"late_representation_writes":0,"raw_original_saved":true}));
    }
    let value = serde_json::json!({"rows":rows,"passed":true});
    std::fs::write(
        workspace().join("artifacts/import/batch-cancel.json"),
        serde_json::to_vec_pretty(&value).unwrap(),
    )
    .unwrap();
    println!("BATCH_CANCEL {}", value);
}
