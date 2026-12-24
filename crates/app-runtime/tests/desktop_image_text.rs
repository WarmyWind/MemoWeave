#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::{importers::ImportWorkerClient, *};
use memoweave_policy::Stage;
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Instant};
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
#[test]
fn image_text_component_state_is_honest_and_untrusted_paths_cannot_enable_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::ImportStatus {
        parser_ready,
        image_text_state,
        ..
    } = ask(&root, DesktopAction::GetImportStatus {}).unwrap()
    else {
        panic!()
    };
    assert!(!parser_ready);
    assert_eq!(image_text_state, "not_configured");
    assert!(
        root.configure_image_text(
            std::path::Path::new("relative"),
            dir.path().join("missing.exe")
        )
        .is_err()
    );
    let request = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"get_import_status","ocr_runtime_root":"C:/untrusted"}});
    assert!(serde_json::from_value::<IpcRequest>(request).is_err());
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
#[ignore = "actual default Root with pinned Imports and local OCR, authored image plus real public-work screenshot"]
fn actual_native_import_recognizes_local_image_text_without_long_term_memory_or_agent() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    let setup = Instant::now();
    root.configure_image_text(&workspace, python).unwrap();
    let setup_ms = setup.elapsed().as_secs_f64() * 1000.;
    let DesktopView::ImportStatus {
        image_text_state, ..
    } = ask(&root, DesktopAction::GetImportStatus {}).unwrap()
    else {
        panic!()
    };
    assert_eq!(image_text_state, "ready");
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/import/fixtures.json")).unwrap(),
    )
    .unwrap();
    let mut cases = vec![];
    for id in ["image_png", "actual_public_screen_png"] {
        let input = manifest["samples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap();
        let path = workspace.join(input["path"].as_str().unwrap());
        let raw = std::fs::read(&path).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&raw)),
            input["sha256"].as_str().unwrap()
        );
        let selected = root
            .stage_selected_import(SelectedImport::open(&path).unwrap())
            .unwrap();
        let started = Instant::now();
        let DesktopView::ImportAdopted { adoption } = ask(
            &root,
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::ThisQuestion,
                expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
            },
        )
        .unwrap() else {
            panic!()
        };
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.;
        assert!(adoption.units > 0);
        let (record, view) = root.temporary_import_source(selected.id).unwrap();
        let text = view
            .units
            .iter()
            .map(|u| u.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains(input["truth"]["contains"].as_str().unwrap()),
            "{id} missing known marker"
        );
        assert!(matches!(
            record.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        let metadata = &view.extensions[0].payload["metadata"]["ocr"];
        assert!(metadata["model_identity"].as_str().is_some());
        assert_eq!(metadata["coordinates"], "encoded_image_pixels");
        assert!(adoption.processing_ms >= metadata["processing_ms"].as_u64().unwrap());
        for unit in &view.units {
            assert!(matches!(
                unit.unit,
                DocumentUnit::OcrLine { .. } | DocumentUnit::Text
            ));
            let evidence = EvidenceRef {
                source: record.source.clone(),
                source_revision: record.revision.clone(),
                locator: EvidenceLocator::Text {
                    unit: unit.unit.clone(),
                    start_char: 0,
                    end_char: unit.text.chars().count() as u32,
                },
            };
            assert_eq!(
                resolve_position(&evidence, &view).unwrap(),
                Some(unit.text.clone())
            );
            assert!(evidence.validate().is_ok());
        }
        assert!(!root.profile().memory_allowed(Stage::QueryDisplay));
        assert!(
            root.profile()
                .policy()
                .snapshot()
                .unwrap()
                .grants
                .is_empty()
        );
        let rows=root.profile().storage().read_view().query(|c|c.query_row("SELECT (SELECT COUNT(*) FROM ing_sources)+(SELECT COUNT(*) FROM ing_revisions)+(SELECT COUNT(*) FROM sto_jobs)+(SELECT COUNT(*) FROM lif_retention_entries)",[],|r|r.get::<_,i64>(0))).unwrap();
        assert_eq!(rows, 0);
        ask(
            &root,
            DesktopAction::CloseTemporaryImport { id: selected.id },
        )
        .unwrap();
        assert!(root.temporary_import_source(selected.id).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), raw);
        cases.push(serde_json::json!({"id":id,"input_sha256":input["sha256"],"units":adoption.units,"gaps":adoption.gaps,"elapsed_ms":elapsed_ms,"ocr_processing_ms":metadata["processing_ms"],"truth_marker_found":true,"retained_input_rows":rows,"unknown_original_time":true,"closed":true}));
    }
    let epoch = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: epoch,
        },
    )
    .unwrap();
    let image = manifest["samples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "actual_public_screen_png")
        .unwrap();
    let file = root
        .stage_selected_import(
            SelectedImport::open(&workspace.join(image["path"].as_str().unwrap())).unwrap(),
        )
        .unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: file.id,
            purpose: ImportUse::Background,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap() else {
        panic!()
    };
    let persisted = root.imported_source(&adoption.source).unwrap();
    assert!(
        persisted
            .1
            .units
            .iter()
            .any(|u| u.text.contains("MVP_VISIBLE_BUDGET_20261113"))
    );
    assert_eq!(persisted.0.processing, ProcessingState::MemoryPending);
    let stored_source = adoption.source;
    drop(root);
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(
        reopened
            .imported_source(&stored_source)
            .unwrap()
            .1
            .units
            .iter()
            .any(|u| u.text.contains("MVP_VISIBLE_BUDGET_20261113"))
    );
    let record = serde_json::json!({"actual_default_root":true,"actual_local_ocr":true,"agent_configured":false,"r1_cases_memory_off":true,"long_term_ocr_cold_reopen":true,"understanding_still_pending":true,"component_validation_ms":setup_ms,"cases":cases,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/import")).unwrap();
    std::fs::write(
        workspace.join("artifacts/import/default-image-text.json"),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
    println!("DEFAULT_IMAGE_TEXT actual_local_ocr=true samples=2 persisted_input_rows=0");
}
#[test]
#[ignore = "actual public work screenshot through local OCR and current Codex question context"]
fn actual_public_screenshot_local_text_reaches_the_question_agent() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    root.configure_image_text(&workspace, python.clone())
        .unwrap();
    root.configure_agent(&workspace, python).unwrap();
    let DesktopView::AgentSettings { settings } =
        ask(&root, DesktopAction::GetAgentSettings {}).unwrap()
    else {
        panic!()
    };
    ask(
        &root,
        DesktopAction::SetAgentSettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("artifacts/import/fixtures.json")).unwrap(),
    )
    .unwrap();
    let input = manifest["samples"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "actual_public_screen_png")
        .unwrap();
    let selected = root
        .stage_selected_import(
            SelectedImport::open(&workspace.join(input["path"].as_str().unwrap())).unwrap(),
        )
        .unwrap();
    assert_eq!(
        selected.bytes,
        std::fs::metadata(workspace.join(input["path"].as_str().unwrap()))
            .unwrap()
            .len()
    );
    let DesktopView::ImportAdopted { adoption } = ask(
        &root,
        DesktopAction::AdoptImportFile {
            id: selected.id,
            purpose: ImportUse::ThisQuestion,
            expected_policy: root.profile().policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert!(adoption.units > 1);
    let id = RunId::new();
    let started = Instant::now();
    dispatch(root.as_ref(),"main","tauri://localhost",&IpcRequest{schema_version:1,request_id:id,action:DesktopAction::ChatSendWithInputs{text:"请读取本次截图中以 MVP_VISIBLE_BUDGET_ 开头的完整标识，照原文给出，不推断已提交或已验收。".into(),event_refs:vec![],input_ids:vec![selected.id]}}).unwrap();
    let message = loop {
        let DesktopView::ChatMessage { message } =
            ask(&root, DesktopAction::ChatRead { id }).unwrap()
        else {
            panic!()
        };
        if !["retrieving", "answering"].contains(&message.state.as_str()) {
            break message;
        }
        assert!(started.elapsed().as_secs() < 180);
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(message.state, "answered", "{}", message.detail);
    assert!(
        serde_json::to_string(&message.answer)
            .unwrap()
            .contains("MVP_VISIBLE_BUDGET_20261113")
    );
    assert!(message.citations.iter().any(|c| c.id.starts_with('S')));
    let elapsed = started.elapsed().as_secs_f64() * 1000.;
    ask(&root, DesktopAction::ChatClose { id }).unwrap();
    assert!(root.temporary_import_source(selected.id).is_err());
    let result = serde_json::json!({"actual_default_root":true,"actual_local_ocr":true,"actual_current_codex":true,"input_sha256":input["sha256"],"ocr_units":adoption.units,"elapsed_ms":elapsed,"answer":message.answer,"citations":message.citations,"memory_off":!root.profile().memory_allowed(Stage::QueryDisplay),"closed":true,"MVP_complete":false});
    std::fs::write(
        workspace.join("artifacts/import/ocr-question.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!("OCR_QUESTION local_ocr=true actual_codex=true elapsed_ms={elapsed:.3}");
}
