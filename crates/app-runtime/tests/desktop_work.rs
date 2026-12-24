#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{importers::ImportWorkerClient, *};
use std::{sync::Arc, time::Instant};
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
fn memory(root: &DesktopRoot, enabled: bool) {
    let epoch = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        root,
        RunId::new(),
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy: epoch,
        },
    )
    .unwrap();
}
fn set_owner(root: &DesktopRoot) {
    let epoch = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        root,
        RunId::new(),
        DesktopAction::SetOwnerProfile {
            display_name: "林工".into(),
            expected_revision: None,
            expected_policy: epoch,
        },
    )
    .unwrap();
}
#[test]
fn local_work_requires_real_component_memory_and_explicit_owner_and_rejects_model_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::WorkUnderstandingStatus {
        model_state,
        owner_ready,
        can_process,
        ..
    } = ask(
        &root,
        RunId::new(),
        DesktopAction::GetWorkUnderstandingStatus {},
    )
    .unwrap()
    else {
        panic!()
    };
    assert_eq!(model_state, "not_configured");
    assert!(!owner_ready && !can_process);
    memory(&root, true);
    set_owner(&root);
    let DesktopView::WorkUnderstandingStatus {
        owner_ready,
        can_process,
        ..
    } = ask(
        &root,
        RunId::new(),
        DesktopAction::GetWorkUnderstandingStatus {},
    )
    .unwrap()
    else {
        panic!()
    };
    assert!(owner_ready && !can_process);
    assert!(
        root.configure_work_understanding(
            std::path::Path::new("relative"),
            dir.path().join("python.exe")
        )
        .is_err()
    );
    let forged = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"get_work_understanding_status","model_root":"C:/untrusted"}});
    assert!(serde_json::from_value::<IpcRequest>(forged).is_err());
}

#[test]
#[ignore = "requires real installed Pi and Codex login, plus the local import worker"]
fn configured_codex_extracts_exact_task_evidence_and_respects_revocation() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let directory = tempfile::tempdir().unwrap();
    let inputs = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(directory.path(), None, Some(client)).unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    memory(&root, true);
    set_owner(&root);

    let DesktopView::LlmSettings { settings, .. } =
        ask(&root, RunId::new(), DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("could not read LLM configuration");
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        &root,
        RunId::new(),
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("could not configure Codex");
    };
    assert_eq!(settings.choice.as_ref().unwrap().model, "gpt-6.1-sol");

    let policy = || root.profile().policy().cache_stamp().unwrap().epochs.policy;
    let consent = |enabled| {
        ask(
            &root,
            RunId::new(),
            DesktopAction::SetBuiltinMemoryConsent {
                enabled,
                expected_policy: policy(),
                expected_model_revision: settings.revision,
            },
        )
        .unwrap();
    };
    let text = "林工，请在2027年2月18日前把蓝桉项目的验收对照表发给王主任。务必核对原始凭证。";
    let negated = "林工，不用整理验收对照表，也不需要提交。刚才说的是例子，没有新的交办。";
    let mut results = vec![];
    for (name, body) in [("assignment", text), ("negation", negated)] {
        let path = inputs.path().join(format!("{name}.txt"));
        std::fs::write(&path, body).unwrap();
        let staged = root
            .stage_selected_import(SelectedImport::open(&path).unwrap())
            .unwrap();
        let DesktopView::ImportAdopted { adoption } = ask(
            &root,
            RunId::new(),
            DesktopAction::AdoptImportFile {
                id: staged.id,
                purpose: ImportUse::Background,
                expected_policy: policy(),
            },
        )
        .unwrap() else {
            panic!("could not adopt the fixture");
        };
        let action = || DesktopAction::ProcessWorkSource {
            source: adoption.source.clone(),
            expected_revision: adoption.revision.clone(),
            expected_policy: policy(),
        };
        if name == "assignment" {
            assert_eq!(
                ask(&root, RunId::new(), action()).unwrap_err().code,
                "work_model_permission_required",
            );
            consent(true);
        }
        let operation = RunId::new();
        let DesktopView::WorkProcessed {
            receipt,
            candidates,
        } = ask(&root, operation, action()).unwrap()
        else {
            panic!("missing processing receipt");
        };
        assert_eq!(
            receipt.model_identity.as_deref(),
            Some("pi-ai/openai_codex/gpt-6.1-sol")
        );
        assert!(receipt.complete);
        assert_eq!(receipt.processed_units, 1);
        if name == "assignment" {
            assert_eq!(candidates.len(), 1);
            assert!(body.contains(&candidates[0].goal));
            let due = candidates[0].due_original.as_deref().unwrap();
            assert!(due.contains("2027年2月18日") && body.contains(due));
            let DesktopView::WorkProcessed {
                receipt: replay, ..
            } = ask(&root, operation, action()).unwrap()
            else {
                panic!("missing replay receipt");
            };
            assert_eq!(replay.job, receipt.job);
        } else {
            assert!(candidates.is_empty());
            consent(false);
            assert_eq!(
                ask(&root, RunId::new(), action()).unwrap_err().code,
                "work_model_permission_required",
            );
        }
        results.push(serde_json::json!({
            "scenario":name,"elapsed_ms":receipt.elapsed_ms,
            "candidate_count":candidates.len(),"model":receipt.model_identity,
        }));
    }
    let tasks: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|connection| {
            connection.query_row("SELECT COUNT(*) FROM tsk_tasks", [], |row| row.get(0))
        })
        .unwrap();
    assert_eq!(tasks, 0);
    println!(
        "{}",
        serde_json::json!({"actual_default_root":true,"fixture":"authored input","checks":results,
            "refused_before_consent":true,"refused_after_revocation":true,"confirmed_tasks":tasks})
    );
}

#[test]
#[ignore = "actual default Root, pinned local Qwen, actual native imports and TSK persistence"]
fn actual_local_import_analysis_keeps_background_candidates_and_template_no_task_after_cold_open() {
    use sha2::{Digest, Sha256};
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let inputs = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    memory(&root, true);
    set_owner(&root);
    let setup = Instant::now();
    root.configure_work_understanding(&workspace, python)
        .unwrap();
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
    let text = "林工，下周五前请把灯塔项目的验收预算表整理好，交给王主任。金额按原始凭证核对，不要把草稿当成已提交。";
    let public = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/readme.md");
    let public_bytes = std::fs::read(&public).unwrap();
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let asset = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["relative_path"] == "microsoft-PowerToys/doc/specs/readme.md")
        .unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&public_bytes)),
        asset["sha256"].as_str().unwrap()
    );
    let mut rows = vec![];
    let mut kept = None;
    for (label, purpose, body, expected_candidates) in [
        (
            "background",
            ImportUse::Background,
            text.to_owned(),
            Some(true),
        ),
        (
            "template",
            ImportUse::Template,
            text.to_owned(),
            Some(false),
        ),
        (
            "negated",
            ImportUse::Background,
            "林工，不用整理验收预算表。刚才读的是示例，不是新的交办，也不需要提交。".into(),
            Some(false),
        ),
        (
            "public_specs",
            ImportUse::Background,
            String::from_utf8(public_bytes.clone()).unwrap(),
            None,
        ),
    ] {
        let path = inputs.path().join(format!("{label}.txt"));
        std::fs::write(&path, &body).unwrap();
        let selected = root
            .stage_selected_import(SelectedImport::open(&path).unwrap())
            .unwrap();
        let epoch = root.profile().policy().cache_stamp().unwrap().epochs.policy;
        let DesktopView::ImportAdopted { adoption } = ask(
            &root,
            RunId::new(),
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose,
                expected_policy: epoch,
            },
        )
        .unwrap() else {
            panic!()
        };
        let id = RunId::new();
        let action = DesktopAction::ProcessImportedWork {
            source: adoption.source.clone(),
            expected_revision: adoption.revision.clone(),
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        };
        let start = Instant::now();
        let DesktopView::WorkProcessed {
            receipt,
            candidates,
        } = ask(&root, id, action.clone()).unwrap()
        else {
            panic!()
        };
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.;
        assert!(receipt.complete && receipt.processed_units > 0 && receipt.skipped_units == 0);
        if let Some(any) = expected_candidates {
            assert_eq!(!candidates.is_empty(), any, "{label}");
        }
        for c in &candidates {
            assert!(body.contains(&c.goal), "unbound candidate quote");
            assert!(!c.reasons.is_empty());
        }
        let actual = root.imported_source(&adoption.source).unwrap();
        assert!(matches!(
            actual.0.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        assert_eq!(actual.0.processing, ProcessingState::MemoryPending);
        let tasks = root
            .profile()
            .storage()
            .read_view()
            .query(|c| c.query_row("SELECT COUNT(*) FROM tsk_tasks", [], |r| r.get::<_, i64>(0)))
            .unwrap();
        assert_eq!(
            tasks, 0,
            "background material is not an actual current assignment"
        );
        let replay = ask(&root, id, action).unwrap();
        let DesktopView::WorkProcessed {
            receipt: again,
            candidates: replayed,
        } = replay
        else {
            panic!()
        };
        assert_eq!(again.job, receipt.job);
        assert_eq!(again.elapsed_ms, receipt.elapsed_ms);
        assert_eq!(
            serde_json::to_value(replayed).unwrap(),
            serde_json::to_value(&candidates).unwrap()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        if label == "background" {
            kept = Some((
                adoption.source.clone(),
                adoption.revision.clone(),
                candidates.iter().map(|c| c.id).collect::<Vec<_>>(),
            ));
        }
        rows.push(serde_json::json!({"label":label,"source_sha256":format!("{:x}",Sha256::digest(body.as_bytes())),"receipt":receipt,"candidates":candidates,"elapsed_ms":elapsed_ms,"same_request_replayed":true,"actual_tasks_created":tasks,"unknown_original_time":true}));
    }
    let cancel_path = inputs.path().join("cancel.txt");
    std::fs::write(&cancel_path, text.repeat(20)).unwrap();
    let selected = root
        .stage_selected_import(SelectedImport::open(&cancel_path).unwrap())
        .unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(
        &root,
        RunId::new(),
        DesktopAction::AdoptImportFile {
            id: selected.id,
            purpose: ImportUse::Background,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap() else {
        panic!()
    };
    let worker = root.clone();
    let action = DesktopAction::ProcessImportedWork {
        source: adoption.source.clone(),
        expected_revision: adoption.revision.clone(),
        expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
    };
    let join = std::thread::spawn(move || ask(&worker, RunId::new(), action));
    let until = Instant::now() + std::time::Duration::from_secs(10);
    while root.work_registry().active_count().unwrap() == 0 {
        assert!(!join.is_finished());
        assert!(Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    let cancelling = Instant::now();
    ask(
        &root,
        RunId::new(),
        DesktopAction::CancelImportedWork {
            source: adoption.source,
            expected_revision: adoption.revision,
        },
    )
    .unwrap();
    assert!(join.join().unwrap().is_err());
    let cancel_ms = cancelling.elapsed().as_secs_f64() * 1000.;
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    let (source, revision, ids) = kept.unwrap();
    memory(&root, false);
    assert!(root.imported_work_candidates(&source, &revision).is_err());
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(cold.imported_work_candidates(&source, &revision).is_err());
    memory(&cold, true);
    let candidates = cold.imported_work_candidates(&source, &revision).unwrap();
    assert_eq!(candidates.iter().map(|c| c.id).collect::<Vec<_>>(), ids);
    assert!(cold.delete_source(&source).unwrap().local_complete);
    assert!(cold.imported_work_candidates(&source, &revision).is_err());
    let out = workspace.join("artifacts/understanding/default-work.json");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(out,serde_json::to_vec_pretty(&serde_json::json!({"actual_default_root":true,"actual_local_qwen":true,"setup_ms":setup_ms,"cases":rows,"cancel_ms":cancel_ms,"cancelled_parent_exited":true,"cold_candidates_without_model":true,"memory_off_denied":true,"deleted_source_denied":true,"MVP_complete":false})).unwrap()).unwrap();
}
