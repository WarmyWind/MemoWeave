#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::importers::ImportWorkerClient;
use memoweave_policy::*;
use sha2::{Digest, Sha256};
use std::{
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
fn settings(root: &DesktopRoot) -> AgentSettings {
    let DesktopView::AgentSettings { settings } =
        ask(root, DesktopAction::GetAgentSettings {}).unwrap()
    else {
        panic!()
    };
    settings
}
#[test]
fn default_background_requires_separate_actual_memory_and_agent_authority() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let state = settings(&root);
    assert!(!state.background_enabled);
    assert!(
        ask(
            &root,
            DesktopAction::SetAgentBackground {
                enabled: true,
                expected_policy: state.policy_revision
            }
        )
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
    let forged = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"set_agent_background","enabled":true,"expected_policy":1,"resources":["all"]}});
    assert!(serde_json::from_value::<IpcRequest>(forged).is_err());
}
fn work_question_allowed(root: &DesktopRoot, resource: Resource, provider: &str) -> bool {
    root.profile()
        .policy()
        .decide(
            &ScopeQuery {
                stage: Stage::QueryDisplay,
                resource,
                purpose: "work_question".into(),
                use_scope: UseScope::LongTerm,
                route: DataRoute::External {
                    provider_id: provider.into(),
                },
                epochs: root.profile().policy().cache_stamp().unwrap().epochs,
            },
            chrono::Utc::now(),
        )
        .unwrap()
        .allowed
}
fn adopt(root: &DesktopRoot, workspace: &std::path::Path, relative: &str) -> ImportAdoption {
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let asset = inventory["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["relative_path"] == relative)
        .unwrap();
    let path = workspace.join("data/public/raw").join(relative);
    assert_eq!(
        format!("{:x}", Sha256::digest(std::fs::read(&path).unwrap())),
        asset["sha256"].as_str().unwrap()
    );
    let selected = root
        .stage_selected_import(SelectedImport::open(&path).unwrap())
        .unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(
        root,
        DesktopAction::AdoptImportFile {
            id: selected.id,
            purpose: ImportUse::Background,
            expected_policy: settings(root).policy_revision,
        },
    )
    .unwrap() else {
        panic!()
    };
    adoption
}
#[test]
#[ignore = "actual default indexed memory, current Codex/local vocabulary, background consent and cold revocation"]
fn actual_question_automatically_retrieves_authorized_local_work_text_without_attachments() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings(&root).policy_revision,
        },
    )
    .unwrap();
    let first = adopt(&root, &workspace, "microsoft-PowerToys/doc/specs/readme.md");
    let first_resource = root.imported_source(&first.source).unwrap().0.resource;
    root.configure_agent(&workspace, python).unwrap();
    let state = settings(&root);
    let provider = state.provider.clone().unwrap();
    ask(
        &root,
        DesktopAction::SetAgentSettings {
            enabled: true,
            expected_policy: state.policy_revision,
        },
    )
    .unwrap();
    assert!(!work_question_allowed(
        &root,
        first_resource.clone(),
        &provider
    ));
    ask(
        &root,
        DesktopAction::SetAgentBackground {
            enabled: true,
            expected_policy: settings(&root).policy_revision,
        },
    )
    .unwrap();
    assert!(settings(&root).background_enabled);
    assert!(work_question_allowed(
        &root,
        first_resource.clone(),
        &provider
    ));
    assert!(!work_question_allowed(
        &root,
        first_resource.clone(),
        "unapproved-provider"
    ));
    let id = RunId::new();
    let started = Instant::now();
    let question = "这份 PowerToys 规格说明文档中，规格通过什么方式收集反馈，以及签字确认后放到哪里？只依据已授权记忆回答并引用资料。";
    dispatch(
        root.as_ref(),
        "main",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: id,
            action: DesktopAction::ChatSend {
                text: question.into(),
                event_refs: vec![],
            },
        },
    )
    .unwrap();
    let message = loop {
        let DesktopView::ChatMessage { message } =
            ask(&root, DesktopAction::ChatRead { id }).unwrap()
        else {
            panic!()
        };
        if !["retrieving", "answering"].contains(&message.state.as_str()) {
            break message;
        }
        assert!(started.elapsed() < Duration::from_secs(180));
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(message.state, "answered", "{}", message.detail);
    let answer = serde_json::to_string(&message.answer).unwrap();
    std::fs::write(workspace.join("artifacts/desktop/background-observed.json"),serde_json::to_vec_pretty(&serde_json::json!({"answer":message.answer,"citations":message.citations,"native_query_hits":root.search_work_text(question).unwrap().hits})).unwrap()).unwrap();
    assert!(
        answer.to_lowercase().contains("wiki")
            && (answer.contains("PR") || answer.to_lowercase().contains("pull request")),
        "actual answer: {answer}"
    );
    assert!(
        message
            .citations
            .iter()
            .any(|c| c.label.contains("readme.md"))
    );
    let elapsed = started.elapsed().as_secs_f64() * 1000.;
    ask(
        &root,
        DesktopAction::SetAgentBackground {
            enabled: false,
            expected_policy: settings(&root).policy_revision,
        },
    )
    .unwrap();
    assert!(ask(&root, DesktopAction::ChatRead { id }).is_err());
    assert!(!work_question_allowed(&root, first_resource, &provider));
    assert!(!root.search_work_text("PowerToys").unwrap().hits.is_empty());
    ask(
        &root,
        DesktopAction::SetAgentBackground {
            enabled: true,
            expected_policy: settings(&root).policy_revision,
        },
    )
    .unwrap();
    let second = adopt(
        &root,
        &workspace,
        "microsoft-PowerToys/doc/specs/FancyZones-DCR.md",
    );
    let resource = root.imported_source(&second.source).unwrap().0.resource;
    assert!(work_question_allowed(&root, resource, &provider));
    let spent = settings(&root).spent;
    assert!(spent > 0);
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    let state = settings(&cold);
    assert!(!state.configured && state.background_enabled);
    ask(
        &cold,
        DesktopAction::SetAgentBackground {
            enabled: false,
            expected_policy: state.policy_revision,
        },
    )
    .unwrap();
    assert!(!settings(&cold).background_enabled);
    assert!(!cold.search_work_text("PowerToys").unwrap().hits.is_empty());
    let result = serde_json::json!({"actual_default_root":true,"actual_fts_retrieval":true,"actual_current_codex":true,"actual_local_vocabulary":true,"manual_attachments":0,"explicit_background_consent":true,"before_consent_source_not_exportable":true,"provider_bound":true,"elapsed_ms":elapsed,"spent_tokens":spent,"answer":message.answer,"citations":message.citations,"revoke_cleared_answer_and_kept_local_text":true,"new_native_source_inherited_existing_consent":true,"cold_can_revoke_without_agent":true,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/desktop")).unwrap();
    std::fs::write(
        workspace.join("artifacts/desktop/default-background.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    println!(
        "DEFAULT_BACKGROUND actual_fts=true actual_codex=true manual_attachments=0 elapsed_ms={elapsed:.3}"
    );
}

#[test]
fn codex_execution_mode_persists_across_cold_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(settings(&root).execution_mode, CodexExecutionMode::RequestApproval);
    assert!(!settings(&root).workspace_custom);

    for mode in [
        CodexExecutionMode::FullAccess,
        CodexExecutionMode::ReadOnly,
        CodexExecutionMode::RequestApproval,
    ] {
        let updated = ask(&root, DesktopAction::SetCodexExecutionMode { mode }).unwrap();
        let DesktopView::AgentSettings { settings: next } = updated else {
            panic!("expected agent_settings");
        };
        assert_eq!(next.execution_mode, mode);
    }

    ask(
        &root,
        DesktopAction::SetCodexExecutionMode {
            mode: CodexExecutionMode::FullAccess,
        },
    )
    .unwrap();
    drop(root);

    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(settings(&cold).execution_mode, CodexExecutionMode::FullAccess);

    ask(
        &cold,
        DesktopAction::SetCodexExecutionMode {
            mode: CodexExecutionMode::ReadOnly,
        },
    )
    .unwrap();
    drop(cold);

    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(settings(&reopened).execution_mode, CodexExecutionMode::ReadOnly);
}
