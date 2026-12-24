#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::importers::ImportWorkerClient;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
fn ask(root: &DesktopRoot, id: RunId, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        root,
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: id,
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
        RunId::new(),
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy: epoch(root),
        },
    )
    .unwrap();
}
fn adopt(root: &DesktopRoot, path: &Path, purpose: ImportUse) -> ImportAdoption {
    let selected = root
        .stage_selected_import(SelectedImport::open(path).unwrap())
        .unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(
        root,
        RunId::new(),
        DesktopAction::AdoptImportFile {
            id: selected.id,
            purpose,
            expected_policy: epoch(root),
        },
    )
    .unwrap() else {
        panic!()
    };
    adoption
}
#[test]
fn semantic_configuration_cannot_imply_memory_authority_or_accept_untrusted_component_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::SemanticStatus {
        model_state,
        indexed,
        building,
        can_rebuild,
    } = ask(&root, RunId::new(), DesktopAction::GetSemanticStatus {}).unwrap()
    else {
        panic!()
    };
    assert_eq!(model_state, "not_configured");
    assert!(!indexed && !building && !can_rebuild);
    assert!(root.search_work_semantic("budget", 5).is_err());
    assert!(
        ask(
            &root,
            RunId::new(),
            DesktopAction::RebuildSemanticIndex {
                expected_policy: epoch(&root)
            }
        )
        .is_err()
    );
    assert!(
        root.configure_semantic_retrieval(Path::new("relative"), dir.path().join("python.exe"))
            .is_err()
    );
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    let forged = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"get_semantic_status","model_root":"C:/untrusted"}});
    assert!(serde_json::from_value::<IpcRequest>(forged).is_err());
}

#[test]
#[ignore = "actual BGE worker with an isolated Windows process-memory limit and a pinned public work document"]
fn actual_embedding_memory_pressure_preserves_local_lexical_controls() {
    use sha2::{Digest, Sha256};
    use std::{fs, path::PathBuf, thread};

    let control = PathBuf::from(std::env::var_os("MEMOWEAVE_MEMORY_TEST_CONTROL").unwrap());
    let profile = PathBuf::from(std::env::var_os("MEMOWEAVE_MEMORY_TEST_PROFILE").unwrap());
    let mode = std::env::var("MEMOWEAVE_MEMORY_TEST_MODE").unwrap();
    assert!(matches!(mode.as_str(), "baseline" | "limited" | "restored"));
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let parser = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(parser)).unwrap();
    let public = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let sha = format!("{:x}", Sha256::digest(fs::read(&public).unwrap()));
    assert_eq!(
        sha,
        "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3"
    );
    let read_evidence = || {
        root.search_work_text("FancyZones")
            .unwrap()
            .hits
            .into_iter()
            .next()
            .unwrap()
            .reference
            .clone()
    };
    let expected_reference = profile.join("memory-test-reference.json");
    let original = if mode == "restored" {
        let reference = read_evidence();
        let original: memoweave_ingestion::EvidenceRef =
            serde_json::from_slice(&fs::read(expected_reference).unwrap()).unwrap();
        assert_eq!(reference, original);
        reference
    } else {
        memory(&root, true);
        let adoption = adopt(&root, &public, ImportUse::Background);
        let reference = read_evidence();
        assert_eq!(reference.source, adoption.source);
        fs::write(expected_reference, serde_json::to_vec(&reference).unwrap()).unwrap();
        reference
    };
    fs::write(control.join("ready"), b"public source saved").unwrap();
    let waiting = Instant::now();
    while !control.join("continue").exists() {
        assert!(
            waiting.elapsed() < Duration::from_secs(15),
            "memory test controller did not respond"
        );
        thread::sleep(Duration::from_millis(20));
    }

    let mut latencies = Vec::new();
    let start = Instant::now();
    let rebuild = thread::scope(|scope| {
        let handle = scope.spawn(|| {
            root.configure_semantic_retrieval(&workspace, python)?;
            ask(
                &root,
                RunId::new(),
                DesktopAction::RebuildSemanticIndex { expected_policy: epoch(&root) },
            )
        });
        for _ in 0..30 {
            let at = Instant::now();
            let DesktopView::Status { status } =
                ask(&root, RunId::new(), DesktopAction::GetStatus {}).unwrap()
            else {
                panic!("local status")
            };
            assert!(status.core_ready);
            assert_eq!(read_evidence(), original);
            latencies.push(at.elapsed().as_secs_f64() * 1000.);
            thread::sleep(Duration::from_millis(20));
        }
        handle.join().unwrap()
    });
    latencies.sort_by(f64::total_cmp);
    let DesktopView::SemanticStatus { model_state, indexed, building, can_rebuild } =
        ask(&root, RunId::new(), DesktopAction::GetSemanticStatus {}).unwrap()
    else {
        panic!("semantic status")
    };
    assert!(!building && can_rebuild);
    let code = rebuild.as_ref().err().map(|error| error.code.as_str());
    let vectors = if mode == "limited" {
        assert_eq!(code, Some("semantic_unavailable"));
        assert!(!indexed);
        assert!(root.search_work_semantic("窗口布局", 5).is_err());
        None
    } else {
        let Ok(DesktopView::SemanticRebuilt { receipt }) = rebuild.as_ref() else {
            panic!("expected a successful rebuild, received {code:?}");
        };
        assert!(indexed && receipt.sources == 1 && receipt.vectors > 0);
        let semantic = root.search_work_semantic("窗口布局", 5).unwrap();
        assert!(semantic.hits.iter().any(|hit| hit.reference.source == original.source));
        Some(receipt.vectors)
    };
    assert_eq!(read_evidence(), original);
    println!(
        "BGE_MEMORY_LIMIT {}",
        serde_json::json!({
            "mode": mode,
            "source_sha256": sha,
            "model_state": model_state,
            "indexed": indexed,
            "rebuild_error": code,
            "can_rebuild": can_rebuild,
            "published_vectors": vectors,
            "local_source_preserved": true,
            "reopened_limited_profile": mode == "restored",
            "status_and_lexical_samples": latencies.len(),
            "status_and_lexical_p95_ms": latencies[28],
            "elapsed_ms": start.elapsed().as_millis(),
        })
    );
}

#[test]
#[ignore = "actual default Root, public files, pinned BGE, actual per-query R1, cold restart and cancellation"]
fn actual_default_semantic_rebuild_query_cold_restart_and_revoke() {
    use sha2::{Digest, Sha256};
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
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let mut public = vec![];
    for relative in [
        "microsoft-PowerToys/doc/specs/readme.md",
        "microsoft-PowerToys/doc/specs/FancyZones-DCR.md",
    ] {
        let path = workspace.join("data/public/raw").join(relative);
        let bytes = std::fs::read(&path).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        let asset = inventory["assets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["relative_path"] == relative)
            .unwrap();
        assert_eq!(asset["sha256"].as_str().unwrap(), sha);
        let source = adopt(&root, &path, ImportUse::Background);
        public.push((relative, sha, source));
    }
    let private = inputs.path().join("run-only.txt");
    std::fs::write(
        &private,
        "R1SEMANTIC_PRIVATE_7391 should never enter long term search",
    )
    .unwrap();
    let temporary = adopt(&root, &private, ImportUse::ThisQuestion);
    let setup = Instant::now();
    root.configure_semantic_retrieval(&workspace, python.clone())
        .unwrap();
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
    let id = RunId::new();
    let action = DesktopAction::RebuildSemanticIndex {
        expected_policy: epoch(&root),
    };
    let started = Instant::now();
    let DesktopView::SemanticRebuilt { receipt } = ask(&root, id, action.clone()).unwrap() else {
        panic!()
    };
    let rebuild_ms = started.elapsed().as_secs_f64() * 1000.;
    assert_eq!(receipt.sources, 2);
    assert!(receipt.vectors > 0 && receipt.documents >= 2);
    let DesktopView::SemanticRebuilt { receipt: replayed } = ask(&root, id, action).unwrap() else {
        panic!()
    };
    assert_eq!(
        serde_json::to_value(&receipt).unwrap(),
        serde_json::to_value(replayed).unwrap()
    );
    let queries = [
        (
            "How do PowerToys specifications gather feedback and where are they stored after approval?",
            0usize,
        ),
        (
            "Which keyboard shortcuts move a window between FancyZones layouts?",
            1,
        ),
        ("怎样用快捷键在不同的窗口分区之间移动窗口？", 1),
    ];
    let mut samples = vec![];
    for (text, target) in queries {
        for iteration in 0..3 {
            let at = Instant::now();
            let result = root.search_work_semantic(text, 10).unwrap();
            let ms = at.elapsed().as_secs_f64() * 1000.;
            assert!(!result.hits.is_empty());
            assert!(
                result
                    .hits
                    .iter()
                    .any(|h| h.reference.source == public[target].2.source)
            );
            assert!(
                result
                    .hits
                    .iter()
                    .all(|h| h.reference.source != temporary.source
                        && !h.exact_text.contains("R1SEMANTIC_PRIVATE_7391"))
            );
            samples.push(serde_json::json!({"query":text,"iteration":iteration,"elapsed_ms":ms,"compared_vectors":result.compared_vectors,"target_rank":result.hits.iter().position(|h|h.reference.source==public[target].2.source).map(|p|p+1),"hits":result.hits}));
        }
    }
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    let counts = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            let sources = c.query_row("SELECT COUNT(*) FROM ing_sources", [], |r| {
                r.get::<_, i64>(0)
            })?;
            let open = c.query_row(
                "SELECT COUNT(*) FROM lif_temporary_runs WHERE json_extract(body_json,'$.state')!='closed'",
                [],
                |r| r.get::<_, i64>(0),
            )?;
            Ok((sources, open))
        })
        .unwrap();
    assert_eq!(counts.0, 2);
    assert_eq!(
        counts.1, 1,
        "only the explicitly retained raw R1 import remains open"
    );
    ask(
        &root,
        RunId::new(),
        DesktopAction::CloseTemporaryImport { id: temporary.id },
    )
    .unwrap();
    // Cancellation keeps the prior activated generation usable.
    let worker = root.clone();
    let requested = epoch(&root);
    let join = std::thread::spawn(move || {
        ask(
            &worker,
            RunId::new(),
            DesktopAction::RebuildSemanticIndex {
                expected_policy: requested,
            },
        )
    });
    let until = Instant::now() + Duration::from_secs(10);
    while root.work_registry().active_count().unwrap() == 0 {
        assert!(!join.is_finished());
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(50));
    let at = Instant::now();
    ask(&root, RunId::new(), DesktopAction::CancelSemanticRebuild {}).unwrap();
    assert!(join.join().unwrap().is_err());
    let cancel_ms = at.elapsed().as_secs_f64() * 1000.;
    assert_eq!(
        root.search_work_semantic(queries[0].0, 10)
            .unwrap()
            .generation,
        receipt.generation
    );
    let first = public[0].2.source.clone();
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(cold.search_work_semantic(queries[0].0, 10).is_err());
    cold.configure_semantic_retrieval(&workspace, python)
        .unwrap();
    let at = Instant::now();
    let result = cold.search_work_semantic(queries[0].0, 10).unwrap();
    let cold_query_ms = at.elapsed().as_secs_f64() * 1000.;
    assert_eq!(result.generation, receipt.generation);
    memory(&cold, false);
    assert!(cold.search_work_semantic(queries[0].0, 10).is_err());
    memory(&cold, true);
    assert!(cold.delete_source(&first).unwrap().local_complete);
    assert!(
        cold.search_work_semantic(queries[0].0, 10).is_err(),
        "source deletion retires the affected complete generation"
    );
    let DesktopView::SemanticStatus { indexed, .. } =
        ask(&cold, RunId::new(), DesktopAction::GetSemanticStatus {}).unwrap()
    else {
        panic!()
    };
    assert!(!indexed);
    let DesktopView::SemanticRebuilt {
        receipt: after_delete,
    } = ask(
        &cold,
        RunId::new(),
        DesktopAction::RebuildSemanticIndex {
            expected_policy: epoch(&cold),
        },
    )
    .unwrap()
    else {
        panic!()
    };
    assert_eq!(after_delete.sources, 1);
    let result = cold.search_work_semantic(queries[0].0, 10).unwrap();
    assert!(result.hits.iter().all(|h| h.reference.source != first));
    assert!(
        cold.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .all(|g| !matches!(g.permission, memoweave_policy::Permission::Cloud))
    );
    let out = workspace.join("artifacts/retrieval/default-semantic.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"actual_local_bge":true,"setup_ms":setup_ms,"rebuild_ms":rebuild_ms,"receipt":receipt,"public_sources":public,"samples":samples,"cancel_ms":cancel_ms,"cold_query_ms":cold_query_ms,"run_only_excluded":true,"queries_closed":true,"memory_off_denied":true,"deleted_source_filtered":true,"MVP_complete":false})).unwrap()).unwrap();
}

#[test]
#[ignore = "actual installed Codex plus local BGE; Chinese question has zero lexical matches in English public document"]
fn actual_current_codex_uses_local_semantic_background_when_lexical_has_no_hits() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    memory(&root, true);
    let source = adopt(
        &root,
        &workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/readme.md"),
        ImportUse::Background,
    );
    // Deliberately configure the Agent before the embedding component. The actual
    // per-attempt provider must see later local configuration.
    root.configure_agent(&workspace, python.clone()).unwrap();
    root.configure_semantic_retrieval(&workspace, python)
        .unwrap();
    ask(
        &root,
        RunId::new(),
        DesktopAction::RebuildSemanticIndex {
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    ask(
        &root,
        RunId::new(),
        DesktopAction::SetAgentSettings {
            enabled: true,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    ask(
        &root,
        RunId::new(),
        DesktopAction::SetAgentBackground {
            enabled: true,
            expected_policy: epoch(&root),
        },
    )
    .unwrap();
    let question = "已授权背景中的功能规格草案怎样收集审核意见，签字确认后保存在哪里？请引用原资料，不要补猜。";
    let lexical = root.search_work_text(question).unwrap();
    assert!(
        lexical.hits.is_empty(),
        "this end-to-end case must require semantic retrieval"
    );
    let semantic = root.search_work_semantic(question, 5).unwrap();
    assert!(
        semantic
            .hits
            .iter()
            .any(|h| h.reference.source == source.source)
    );
    let id = RunId::new();
    let at = Instant::now();
    ask(
        &root,
        id,
        DesktopAction::ChatSend {
            text: question.into(),
            event_refs: vec![],
        },
    )
    .unwrap();
    let message = loop {
        let DesktopView::ChatMessage { message } =
            ask(&root, RunId::new(), DesktopAction::ChatRead { id }).unwrap()
        else {
            panic!()
        };
        if !["retrieving", "answering"].contains(&message.state.as_str()) {
            break message;
        }
        assert!(at.elapsed() < Duration::from_secs(180));
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(message.state, "answered", "{}", message.detail);
    let answer = serde_json::to_string(&message.answer).unwrap();
    assert!(
        answer.to_lowercase().contains("wiki")
            && (answer.contains("PR") || answer.to_lowercase().contains("pull request")),
        "{answer}"
    );
    assert!(!message.citations.is_empty());
    let elapsed_ms = at.elapsed().as_secs_f64() * 1000.;
    ask(&root, RunId::new(), DesktopAction::ChatClose { id }).unwrap();
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    let out = workspace.join("artifacts/retrieval/default-semantic-agent.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"actual_current_codex":true,"actual_local_bge":true,"late_component_configuration":true,"manual_attachments":0,"lexical_hits":0,"semantic_hits":semantic.hits.len(),"elapsed_ms":elapsed_ms,"answer":message.answer,"citations":message.citations,"question_closed":true,"MVP_complete":false})).unwrap()).unwrap();
}
