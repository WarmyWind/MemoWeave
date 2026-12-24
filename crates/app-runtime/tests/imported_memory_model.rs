#![cfg(windows)]
//! Genuine configured GPT-6.1 Sol + Pi/pi-ai, real parser and actual MEM owner.
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_batch::FrozenBatch};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::batch_jobs::*;
use memoweave_ingestion::importers::ImportWorkerClient;
use memoweave_memory::{AssertionOrigin, BusinessValidity};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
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

#[test]
#[ignore = "actual configured Codex model and local parser; authored load text, not a semantic quality benchmark"]
fn actual_configured_pi_processes_load_text_without_requiring_nonempty_candidates() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    std::fs::create_dir(&input).unwrap();
    std::fs::write(input.join("load.md"), "# Explicitly authored load record 0\nThis is a software test input with identifier LOAD-0. It contains no real user work facts, project assignments or confirmed people.\n").unwrap();
    let parser = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let root =
        DesktopRoot::open_with_import_runtime(&temp.path().join("profile"), None, Some(parser))
            .unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let DesktopView::LlmSettings { settings, .. } =
        ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("wrong settings")
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("wrong settings")
    };
    ask(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: policy(&root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
    let selected = root
        .stage_selected_batch(FrozenBatch::from_directory(&input).unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: selected.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let start = Instant::now();
    let item = loop {
        let DesktopView::ImportBatchProgress { batch } = ask(
            &root,
            DesktopAction::GetImportBatchProgress { batch: selected.id },
        )
        .unwrap() else {
            panic!("wrong batch")
        };
        if batch.items[0].state == BatchItemState::Parsed {
            break batch.items[0].clone();
        }
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(75));
    };
    let result = root.organize_imported_memory(
        &item.source,
        &item.result.as_ref().unwrap().revision,
        Arc::new(AtomicBool::new(false)),
    );
    std::fs::create_dir_all(workspace.join("artifacts/memory")).unwrap();
    std::fs::write(
        workspace.join("artifacts/memory/load-text-model.json"),
        serde_json::to_vec_pretty(
            &json!({"actual_configured_model":true,"authored_load_input":true,"result":result}),
        )
        .unwrap(),
    )
    .unwrap();
    let receipt = result.unwrap();
    assert_eq!(receipt.model, "gpt-6.1-sol");
    assert_eq!(receipt.provider, "openai_codex");
    assert!(receipt.complete);
    assert_eq!(receipt.processed_chunks, receipt.input_chunks);
    assert_eq!(receipt.processed_chunks, 1);
    assert!(receipt.model_admissions > 0);
}

#[test]
#[ignore = "actual configured Codex login/GPT-6.1 Sol and pinned local parser"]
fn actual_configured_pi_extracts_literal_imported_memory_and_cold_read_preserves_candidates() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    std::fs::create_dir(&input).unwrap();
    let public = workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let bytes = std::fs::read(&public).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        "a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3"
    );
    std::fs::write(input.join("FancyZones-DCR.md"), bytes).unwrap();
    let fixture = "这是明确编写的软件验证资料，不是真实用户工作事实。\n灯塔项目拟定预算为200.00元，联系人李明。\n资料没有记录最终采用、提交或验收。";
    std::fs::write(input.join("budget-control.txt"), fixture).unwrap();
    let parser = Arc::new(
        ImportWorkerClient::open(
            &workspace,
            std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into(),
        )
        .unwrap(),
    );
    let profile = temp.path().join("profile");
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(parser.clone())).unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let DesktopView::LlmSettings { settings, .. } =
        ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("wrong settings")
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap() else {
        panic!("wrong settings")
    };
    assert_eq!(settings.choice.as_ref().unwrap().model, "gpt-6.1-sol");
    let selected = root
        .stage_selected_batch(FrozenBatch::from_directory(&input).unwrap())
        .unwrap();
    ask(
        &root,
        DesktopAction::AdoptImportBatch {
            batch: selected.id,
            purpose: ImportUse::Background,
            expected_policy: policy(&root),
        },
    )
    .unwrap();
    let start = Instant::now();
    let batch = loop {
        let DesktopView::ImportBatchProgress { batch } = ask(
            &root,
            DesktopAction::GetImportBatchProgress { batch: selected.id },
        )
        .unwrap() else {
            panic!("wrong batch")
        };
        if batch
            .items
            .iter()
            .all(|i| i.state == BatchItemState::Parsed)
        {
            break batch;
        }
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(75));
    };
    let first = &batch.items[0];
    assert!(
        root.organize_imported_memory(
            &first.source,
            &first.result.as_ref().unwrap().revision,
            Arc::new(AtomicBool::new(false))
        )
        .is_err()
    );
    ask(
        &root,
        DesktopAction::SetBuiltinMemoryConsent {
            enabled: true,
            expected_policy: policy(&root),
            expected_model_revision: settings.revision,
        },
    )
    .unwrap();
    let mut evidence = vec![];
    let mut receipts = vec![];
    let mut control_found = false;
    for item in &batch.items {
        let receipt = root
            .organize_imported_memory(
                &item.source,
                &item.result.as_ref().unwrap().revision,
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap();
        assert_eq!(receipt.model, "gpt-6.1-sol");
        assert_eq!(receipt.provider, "openai_codex");
        assert!(receipt.complete);
        assert_eq!(receipt.input_chunks, receipt.processed_chunks);
        assert!(receipt.model_admissions >= receipt.processed_chunks);
        assert!(!receipt.revisions.is_empty());
        for revision in &receipt.revisions {
            let fact = root.read_memory_candidate(revision).unwrap().claim;
            assert_eq!(fact.body.origin, AssertionOrigin::ModelSuggestion);
            assert!(!fact.body.confirmed_by_user);
            assert!(fact.body.verifications.is_empty());
            assert!(fact.body.subject.is_none());
            assert!(matches!(fact.body.valid, BusinessValidity::Unknown { .. }));
            assert!(fact.body.evidence.iter().all(|r| r.source == item.source));
            if item.metadata.as_ref().unwrap().name == "budget-control.txt"
                && ["budget", "amount", "cost"]
                    .iter()
                    .any(|field| fact.body.fields.get(*field) == Some(&json!("200.00")))
            {
                control_found = true;
            }
            evidence.push(fact);
        }
        receipts.push(receipt);
    }
    std::fs::create_dir_all(workspace.join("artifacts/memory")).unwrap();
    std::fs::write(workspace.join("artifacts/memory/configured-import-observed.json"), serde_json::to_vec_pretty(&json!({"receipts":receipts,"candidates":evidence,"literal_budget_200_verified":control_found,"authored_and_public_only":true})).unwrap()).unwrap();
    assert!(
        control_found,
        "Actual configured model did not produce the literal 200.00 budget candidate"
    );
    let entity_count: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|c| c.query_row("SELECT count(*) FROM mem_entities", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(entity_count, 0);
    drop(root);
    let root = DesktopRoot::open_with_import_runtime(&profile, None, Some(parser)).unwrap();
    for fact in &evidence {
        assert_eq!(
            root.read_memory_candidate(&fact.revision)
                .unwrap()
                .claim
                .body
                .fields,
            fact.body.fields
        );
    }
    let item = &batch.items[0];
    assert!(root.delete_source(&item.source).unwrap().local_complete);
    for fact in evidence
        .iter()
        .filter(|f| f.body.evidence.iter().any(|r| r.source == item.source))
    {
        assert!(root.read_memory_candidate(&fact.revision).is_err());
    }
    let output = json!({"actual_agent":"builtin_pi","actual_pi_ai":true,"provider":"openai_codex","model":"gpt-6.1-sol","actual_appcontainer_parser":true,"public_documents":1,"authored_controls":1,"public_sha256":"a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3","public_url":"https://github.com/microsoft/PowerToys/blob/55a250284a4414c0ae172a56d0ccf366c5b2034c/doc/specs/FancyZones-DCR.md","license":"MIT","unconsented_request_denied":true,"literal_budget_200_verified":control_found,"canonical_entities_created":entity_count,"all_candidates_unconfirmed":true,"cold_read_matches":true,"source_delete_denies":true,"receipts":receipts,"candidates":evidence,"default_background_integrated":false,"whole_card_accepted":false,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/memory")).unwrap();
    std::fs::write(
        workspace.join("artifacts/memory/configured-import.json"),
        serde_json::to_vec_pretty(&output).unwrap(),
    )
    .unwrap();
    println!(
        "CONFIGURED_MEMORY {}",
        json!({"model":"gpt-6.1-sol","receipts":receipts.len(),"candidates":evidence.len(),"literal_budget_200_verified":control_found,"canonical_entities_created":entity_count,"cold_read_matches":true})
    );
}
