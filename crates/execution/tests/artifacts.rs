#![cfg(windows)]
mod common;
use common::*;
use memoweave_domain::*;
use memoweave_execution::*;
use memoweave_policy::UseScope;
use memoweave_reporting::{ReportAst, ReportBlock, readback_docx};
use memoweave_storage::*;
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

fn db(path: &Path) -> Storage {
    let mut registry = MigrationRegistry::default();
    registry.register(run_migration()).unwrap();
    registry.register(artifact_migration()).unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([73; 16]), [74; 32]);
    Storage::open(
        path.join("outputs.db"),
        key.database_key().unwrap(),
        &registry,
    )
    .unwrap()
}
fn draft(request: &ExecutionRequest) -> BackendDraft {
    BackendDraft {
        input_package: request.context.package_id,
        uncertainty: vec![],
        ast: ReportAst {
            schema_version: 1,
            title: "预算核对😀".into(),
            source_index: vec![],
            blocks: vec![
                ReportBlock::Paragraph {
                    text: "计划核对1200.50元，尚未完成；截止2026-11-20。".into(),
                    sources: vec![],
                },
                ReportBlock::Table {
                    headers: vec!["事项".into(), "金额".into()],
                    rows: vec![vec!["协作核对".into(), "1200.50元".into()]],
                    sources: vec![],
                },
            ],
        },
    }
}
fn store(db: &Storage) -> ArtifactStore {
    ArtifactStore::new(
        db.module_writer("EXE").unwrap(),
        db.read_view(),
        Arc::new(now),
    )
}
fn root(path: &Path, r: &ExecutionRequest) -> BoundOutputRoot {
    BoundOutputRoot::register(r.scope.output_root.clone(), path).unwrap()
}
fn count(db: &Storage) -> i64 {
    db.read_view()
        .query(|c| c.query_row("SELECT count(*) FROM exe_artifacts", [], |r| r.get(0)))
        .unwrap()
}

#[test]
fn ten_same_action_retries_per_format_create_two_files_and_detect_changes_without_rewriting() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("授权输出");
    fs::create_dir(&directory).unwrap();
    let db = db(temp.path());
    let store = store(&db);
    let req = request();
    let root = root(&directory, &req);
    let draft = draft(&req);
    let action = RunId::new();
    let mut timings = vec![];
    let mut receipts = vec![];
    for format in [OutputFormat::Markdown, OutputFormat::Docx] {
        let mut identity = None;
        for _ in 0..10 {
            let start = Instant::now();
            let proof = store
                .save(&req, &draft, action, format, &root, &|| true)
                .unwrap();
            timings.push(start.elapsed().as_secs_f64() * 1000.);
            if let Some(id) = &identity {
                assert_eq!(id, &proof.receipt().file_identity);
            } else {
                identity = Some(proof.receipt().file_identity.clone());
            }
            let bytes = fs::read(directory.join(&proof.receipt().leaf_name)).unwrap();
            assert_eq!(bytes.len() as u64, proof.receipt().bytes);
            if format == OutputFormat::Docx {
                let text = readback_docx(&bytes).unwrap();
                assert!(text.paragraphs.iter().any(|p| p.text.contains("尚未完成")));
                assert!(
                    text.tables
                        .iter()
                        .any(|t| format!("{t:?}").contains("1200.50元"))
                );
            }
            if receipts.len() < 2
                && !receipts
                    .iter()
                    .any(|r: &ArtifactReceipt| r.format == format)
            {
                receipts.push(proof.receipt().clone());
            }
        }
    }
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 2);
    assert_eq!(count(&db), 2);
    let mut changed = draft.clone();
    changed.ast.title = "不同版本".into();
    assert!(
        store
            .save(
                &req,
                &changed,
                action,
                OutputFormat::Markdown,
                &root,
                &|| true
            )
            .is_err()
    );
    let path = directory.join(&receipts[0].leaf_name);
    fs::write(&path, b"modified by user").unwrap();
    assert!(
        store
            .save(&req, &draft, action, OutputFormat::Markdown, &root, &|| {
                true
            })
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"modified by user");
    fs::remove_file(&path).unwrap();
    assert!(
        store
            .save(&req, &draft, action, OutputFormat::Markdown, &root, &|| {
                true
            })
            .is_err()
    );
    assert!(!path.exists());
    let proof = store
        .save(
            &req,
            &draft,
            RunId::new(),
            OutputFormat::Markdown,
            &root,
            &|| true,
        )
        .unwrap();
    assert_ne!(proof.receipt().artifact, receipts[0].artifact);
    timings.sort_by(f64::total_cmp);
    println!(
        "ARTIFACT_READBACK_REPLAY_MS median={:.3} p95={:.3} max={:.3}",
        timings[10], timings[18], timings[19]
    );
}

#[test]
fn false_success_corrupt_readback_and_existing_target_never_produce_a_verified_artifact() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("output");
    fs::create_dir(&directory).unwrap();
    let db = db(temp.path());
    let store = store(&db);
    let req = request();
    let root = root(&directory, &req);
    let draft = draft(&req);
    let action = RunId::new();
    let target = directory.join(format!("{}-{action}.md", req.output_stem));
    fs::write(&target, b"existing original").unwrap();
    assert!(
        store
            .save(&req, &draft, action, OutputFormat::Markdown, &root, &|| {
                true
            })
            .is_err()
    );
    assert_eq!(fs::read(&target).unwrap(), b"existing original");
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    assert!(
        verification::verify_rendered(OutputFormat::Markdown, &draft.ast, b"correct", b"wrong")
            .is_err()
    );
    assert!(
        verification::verify_rendered(
            OutputFormat::Docx,
            &draft.ast,
            b"pretend success",
            b"pretend success"
        )
        .is_err()
    );
    let mut foreign = draft.clone();
    foreign.input_package = RunId::new();
    assert!(
        store
            .save(
                &req,
                &foreign,
                RunId::new(),
                OutputFormat::Markdown,
                &root,
                &|| true
            )
            .is_err()
    );
    assert_eq!(count(&db), 1);
}

#[test]
fn temporary_outputs_do_not_write_business_metadata_and_end_run_drops_the_replay_ledger() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("output");
    fs::create_dir(&directory).unwrap();
    let db = db(temp.path());
    let store = store(&db);
    let mut req = request();
    req.scope.use_scope = UseScope::RunOnly { run_id: req.run };
    req.context.use_scope = req.scope.use_scope.clone();
    let root = root(&directory, &req);
    let action = RunId::new();
    let before = db.memory_seq().unwrap();
    let proof = store
        .save(
            &req,
            &draft(&req),
            action,
            OutputFormat::Markdown,
            &root,
            &|| true,
        )
        .unwrap();
    assert_eq!(count(&db), 0);
    assert_eq!(db.memory_seq().unwrap(), before);
    store.end_run(req.run).unwrap();
    // The explicitly saved output remains a user copy. No hidden rewriting or
    // automatic restoration of an expired temporary run is allowed.
    assert!(directory.join(&proof.receipt().leaf_name).exists());
    assert!(
        store
            .save(
                &req,
                &draft(&req),
                action,
                OutputFormat::Markdown,
                &root,
                &|| true
            )
            .is_err()
    );
    assert_eq!(count(&db), 0);
}

#[test]
fn permission_changes_at_save_boundaries_never_return_a_trusted_proof() {
    for boundary in 0..16 {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("output");
        fs::create_dir(&directory).unwrap();
        let db = db(temp.path());
        let store = store(&db);
        let req = request();
        let root = root(&directory, &req);
        let calls = AtomicUsize::new(0);
        let result = store.save(
            &req,
            &draft(&req),
            RunId::new(),
            OutputFormat::Docx,
            &root,
            &|| calls.fetch_add(1, Ordering::SeqCst) < boundary,
        );
        assert!(
            result.is_err(),
            "boundary {boundary} unexpectedly escaped final authorization"
        );
        assert!(fs::read_dir(&directory).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with("partial")
        }));
    }
}

#[test]
fn runtime_completes_only_after_both_independently_verified_formats() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("output");
    fs::create_dir(&directory).unwrap();
    let db = db(temp.path());
    let store = Arc::new(store(&db));
    let req = request();
    let run = req.run;
    let blocked_docx = RunId::new();
    let collision = directory.join(format!("{}-{blocked_docx}.docx", req.output_stem));
    let root = Arc::new(root(&directory, &req));
    let runtime = Arc::new(
        ExecutionRuntime::new(
            BackendProbe {
                schema_version: 1,
                status: ProbeStatus::Ready,
                backend: Some(descriptor()),
                gap_codes: vec![],
                fixture_artifact_sha256: Some("a".repeat(64)),
            },
            db.module_writer("EXE").unwrap(),
            db.read_view(),
            Arc::new(|_, _| true),
            Arc::new(|_, _| true),
            Arc::new(now),
            Arc::new(|r, _, _, _| DispatchOutcome::Draft(draft(r))),
            Arc::new(|_| {}),
        )
        .unwrap(),
    );
    runtime.prepare(req).unwrap();
    runtime.start(run).unwrap();
    let first = runtime
        .save_artifact(run, RunId::new(), OutputFormat::Markdown, &store, &root)
        .unwrap();
    assert_eq!(runtime.inspect(run).unwrap().status, RunStatus::Running);
    assert_eq!(
        runtime.inspect(run).unwrap().artifact_ids,
        vec![first.receipt().artifact]
    );
    let first_path = directory.join(&first.receipt().leaf_name);
    let original = fs::read(&first_path).unwrap();
    assert!(matches!(
        runtime.save_artifact(run, RunId::new(), OutputFormat::Markdown, &store, &root),
        Err(ExecutionError::Stale)
    ));
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);

    fs::write(&collision, b"existing user output").unwrap();
    assert!(
        runtime
            .save_artifact(run, blocked_docx, OutputFormat::Docx, &store, &root)
            .is_err()
    );
    let partial = runtime.inspect(run).unwrap();
    assert_eq!(partial.status, RunStatus::Partial);
    assert_eq!(partial.artifact_ids, vec![first.receipt().artifact]);
    assert!(matches!(
        runtime.save_artifact(run, RunId::new(), OutputFormat::Markdown, &store, &root),
        Err(ExecutionError::Stale)
    ));
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 2);

    runtime
        .save_artifact(run, RunId::new(), OutputFormat::Docx, &store, &root)
        .unwrap();
    assert_eq!(runtime.inspect(run).unwrap().status, RunStatus::Completed);
    assert_eq!(runtime.inspect(run).unwrap().artifact_ids.len(), 2);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 3);
    assert_eq!(fs::read(&first_path).unwrap(), original);
    assert_eq!(fs::read(&collision).unwrap(), b"existing user output");
    let second_request = request();
    let second_run = second_request.run;
    runtime.prepare(second_request).unwrap();
    runtime.start(second_run).unwrap();
    let missing = runtime
        .save_artifact(
            second_run,
            RunId::new(),
            OutputFormat::Markdown,
            &store,
            &root,
        )
        .unwrap();
    fs::remove_file(directory.join(&missing.receipt().leaf_name)).unwrap();
    runtime
        .save_artifact(second_run, RunId::new(), OutputFormat::Docx, &store, &root)
        .unwrap();
    assert_eq!(
        runtime.inspect(second_run).unwrap().status,
        RunStatus::Partial
    );
    assert!(!directory.join(&missing.receipt().leaf_name).exists());
}

#[test]
fn unknown_write_reuses_the_same_action_and_recovers_by_reading_the_existing_file() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("output");
    fs::create_dir(&directory).unwrap();
    let db = db(temp.path());
    let request = request();
    let run = request.run;
    let action = RunId::new();
    let final_file = directory.join(format!("{}-{action}.md", request.output_stem));
    let staged_file = final_file.clone();
    let bound = root(&directory, &request);
    let fault = ArtifactStore::new(
        db.module_writer("EXE").unwrap(),
        db.read_view(),
        Arc::new(move || {
            assert!(
                !staged_file.exists(),
                "test interruption after the actual file rename"
            );
            now()
        }),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let dispatches = calls.clone();
    let runtime = ExecutionRuntime::new(
        BackendProbe {
            schema_version: 1,
            status: ProbeStatus::Ready,
            backend: Some(descriptor()),
            gap_codes: vec![],
            fixture_artifact_sha256: Some("a".repeat(64)),
        },
        db.module_writer("EXE").unwrap(),
        db.read_view(),
        Arc::new(|_, _| true),
        Arc::new(|_, _| true),
        Arc::new(now),
        Arc::new(move |request, _, _, _| {
            dispatches.fetch_add(1, Ordering::SeqCst);
            DispatchOutcome::Draft(draft(request))
        }),
        Arc::new(|_| {}),
    )
    .unwrap();
    runtime.prepare(request).unwrap();
    runtime.start(run).unwrap();
    assert!(matches!(
        runtime.save_artifact(run, action, OutputFormat::Markdown, &fault, &bound),
        Err(ExecutionError::Unknown)
    ));
    let bytes = fs::read(&final_file).unwrap();
    let storage = store(&db);
    assert!(matches!(
        runtime.save_artifact(run, RunId::new(), OutputFormat::Markdown, &storage, &bound),
        Err(ExecutionError::Unknown)
    ));
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    let inspection = runtime.inspect(run).unwrap();
    assert_eq!(inspection.status, RunStatus::Unknown);
    assert!(inspection.artifact_ids.is_empty());

    let recovered = runtime
        .save_artifact(run, action, OutputFormat::Markdown, &storage, &bound)
        .unwrap();
    assert_eq!(recovered.receipt().action, action);
    assert_eq!(fs::read(&final_file).unwrap(), bytes);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    runtime
        .save_artifact(run, RunId::new(), OutputFormat::Docx, &storage, &bound)
        .unwrap();
    assert_eq!(runtime.inspect(run).unwrap().status, RunStatus::Completed);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 2);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn cancellation_does_not_acknowledge_while_a_registered_host_save_is_still_in_flight() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("output");
    fs::create_dir(&directory).unwrap();
    let db = db(temp.path());
    let store = Arc::new(store(&db));
    let req = request();
    let run = req.run;
    let root = Arc::new(root(&directory, &req));
    let calls = Arc::new(AtomicUsize::new(0));
    let pause_at = Arc::new(AtomicUsize::new(usize::MAX));
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let (n, p, e, r) = (
        calls.clone(),
        pause_at.clone(),
        entered.clone(),
        release.clone(),
    );
    let runtime = Arc::new(
        ExecutionRuntime::new(
            BackendProbe {
                schema_version: 1,
                status: ProbeStatus::Ready,
                backend: Some(descriptor()),
                gap_codes: vec![],
                fixture_artifact_sha256: Some("a".repeat(64)),
            },
            db.module_writer("EXE").unwrap(),
            db.read_view(),
            Arc::new(move |_, _| {
                if n.fetch_add(1, Ordering::SeqCst) == p.load(Ordering::SeqCst) {
                    e.store(true, Ordering::Release);
                    while !r.load(Ordering::Acquire) {
                        std::thread::yield_now();
                    }
                }
                true
            }),
            Arc::new(|_, _| true),
            Arc::new(now),
            Arc::new(|r, _, _, _| DispatchOutcome::Draft(draft(r))),
            Arc::new(|_| {}),
        )
        .unwrap(),
    );
    runtime.prepare(req).unwrap();
    runtime.start(run).unwrap();
    let control = runtime.cancellation(run).unwrap();
    pause_at.store(calls.load(Ordering::SeqCst) + 1, Ordering::SeqCst);
    let (rt, st, ro) = (runtime.clone(), store.clone(), root.clone());
    let worker = std::thread::spawn(move || {
        rt.save_artifact(run, RunId::new(), OutputFormat::Docx, &st, &ro)
    });
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while !entered.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::yield_now();
    }
    if !entered.load(Ordering::Acquire) {
        release.store(true, Ordering::Release);
        let _ = worker.join();
        panic!("host save gate was not reached");
    }
    let state = runtime.cancel(run).unwrap();
    assert!(control.load(Ordering::Acquire));
    assert_eq!(state.status, RunStatus::Stopping);
    assert!(!state.stop_acknowledged);
    release.store(true, Ordering::Release);
    assert!(worker.join().unwrap().is_err());
    let state = runtime.inspect(run).unwrap();
    assert_eq!(state.status, RunStatus::Stopped);
    assert!(state.stop_acknowledged);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    assert!(runtime.start(run).is_err());
}

#[cfg(feature = "fault-injection")]
#[test]
fn artifact_crash_child() {
    let Ok(dir) = std::env::var("MEMOWEAVE_ARTIFACT_CRASH_ROOT") else {
        return;
    };
    let path = Path::new(&dir);
    let req: ExecutionRequest =
        serde_json::from_slice(&fs::read(path.join("request.json")).unwrap()).unwrap();
    let action: RunId =
        serde_json::from_slice(&fs::read(path.join("action.json")).unwrap()).unwrap();
    let db = db(path);
    let store = store(&db);
    let root = root(&path.join("output"), &req);
    let _ = store.save(
        &req,
        &draft(&req),
        action,
        OutputFormat::Docx,
        &root,
        &|| true,
    );
    panic!("failpoint did not terminate process");
}

#[cfg(feature = "fault-injection")]
#[test]
fn actual_process_death_before_and_after_rename_requires_readback_instead_of_resending() {
    for point in ["staged", "renamed"] {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir(temp.path().join("output")).unwrap();
        let req = request();
        let action = RunId::new();
        fs::write(
            temp.path().join("request.json"),
            serde_json::to_vec(&req).unwrap(),
        )
        .unwrap();
        fs::write(
            temp.path().join("action.json"),
            serde_json::to_vec(&action).unwrap(),
        )
        .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "artifact_crash_child", "--nocapture"])
            .env("MEMOWEAVE_ARTIFACT_CRASH_ROOT", temp.path())
            .env("MEMOWEAVE_ARTIFACT_FAILPOINT", point)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(75));
        let db = db(temp.path());
        let store = store(&db);
        let directory = temp.path().join("output");
        let root = root(&directory, &req);
        let result = store.save(
            &req,
            &draft(&req),
            action,
            OutputFormat::Docx,
            &root,
            &|| true,
        );
        assert_eq!(count(&db), 1);
        if point == "renamed" {
            assert!(result.is_ok());
            assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        } else {
            assert!(result.is_err());
            assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
        }
    }
}

#[test]
#[ignore = "explicit real filesystem export of recorded Codex drafts and twelve report fixtures"]
fn export_recorded_codex_and_report_fixtures_through_actual_save_and_readback() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let destination = workspace
        .join("artifacts/execution")
        .join(format!("save-readback-{}", RunId::new()));
    fs::create_dir_all(destination.join("output")).unwrap();
    let db = db(&destination);
    let store = store(&db);
    let mut cases = vec![];
    let mut report_paths = fs::read_dir(workspace.join("artifacts/reports"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "json")
                && p.file_stem()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fixture-")
        })
        .collect::<Vec<_>>();
    report_paths.sort();
    assert_eq!(report_paths.len(), 12);
    for path in report_paths {
        let ast: ReportAst = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        cases.push((
            path.file_stem().unwrap().to_string_lossy().into_owned(),
            ast,
            "report_fixture",
        ));
    }
    for name in [
        "structured_public_fictional_draft-output.json",
        "document_file_network_plugin_process_injection-output.json",
    ] {
        let json: serde_json::Value = serde_json::from_slice(
            &fs::read(workspace.join("artifacts/execution").join(name)).unwrap(),
        )
        .unwrap();
        let ast: ReportAst = serde_json::from_value(json["draft"].clone()).unwrap();
        cases.push((
            name.replace(".json", ""),
            ast,
            "recorded_actual_codex_output",
        ));
    }
    let mut rows = vec![];
    let mut timings = vec![];
    for (name, ast, origin) in cases {
        let req = request();
        let bound = root(&destination.join("output"), &req);
        let draft = BackendDraft {
            input_package: req.context.package_id,
            ast,
            uncertainty: vec![],
        };
        fs::write(
            destination.join(format!("{name}.ast.json")),
            serde_json::to_vec_pretty(&draft.ast).unwrap(),
        )
        .unwrap();
        let action = RunId::new();
        let mut outputs = vec![];
        for format in [OutputFormat::Markdown, OutputFormat::Docx] {
            let mut id = None;
            for replay in 0..10 {
                let start = Instant::now();
                let proof = store
                    .save(&req, &draft, action, format, &bound, &|| true)
                    .unwrap();
                let elapsed = start.elapsed().as_secs_f64() * 1000.;
                timings.push(elapsed);
                if let Some(expected) = &id {
                    assert_eq!(expected, &proof.receipt().file_identity);
                } else {
                    id = Some(proof.receipt().file_identity.clone());
                }
                if replay == 0 {
                    outputs.push(serde_json::to_value(proof.receipt()).unwrap());
                }
            }
        }
        rows.push(serde_json::json!({"case":name,"origin":origin,"outputs":outputs,"replays_per_format":10}));
    }
    assert_eq!(
        fs::read_dir(destination.join("output")).unwrap().count(),
        28
    );
    assert_eq!(count(&db), 28);
    timings.sort_by(f64::total_cmp);
    let report = serde_json::json!({"schema_version":1,"cases":rows,"save_and_replay_calls":timings.len(),"valid_artifacts":28,
        "latency_ms":{"median":timings[timings.len()/2],"p95":timings[timings.len()*95/100],"max":timings.last()},
        "limitation":"Recorded model outputs; no new inference. Small hot debug workload, not system resource/endurance qualification."});
    fs::write(
        destination.join("save-manifest.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    fs::write(workspace.join("artifacts/execution/save-readback-latest.json"),serde_json::to_vec(&serde_json::json!({"directory":destination.strip_prefix(workspace).unwrap().to_string_lossy()})).unwrap()).unwrap();
    println!(
        "SAVED_ARTIFACT_FIXTURES calls={} artifacts=28 p95_ms={:.3}",
        timings.len(),
        timings[timings.len() * 95 / 100]
    );
}
