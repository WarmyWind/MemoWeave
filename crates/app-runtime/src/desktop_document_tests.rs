//! Default Root, actual local parser and Core; selected Codex metadata, no inference.
use super::*;
use crate::native_import::SelectedImport;
use memoweave_agent_host::{ToolBroker, ToolError};
use memoweave_ingestion::importers::ImportWorkerClient;
use memoweave_policy::session_permissions::SessionMode;
use serde_json::{Value, json};
use std::time::Instant;

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}
fn open(root: &DesktopRoot) -> RunId {
    let DesktopView::BuiltinSession { session } =
        ask(root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("session")
    };
    session.id
}
fn content_rows(root: &DesktopRoot) -> i64 {
    root.profile.storage().read_view().query(|c|c.query_row("SELECT (SELECT count(*) FROM ing_sources)+(SELECT count(*) FROM ing_revisions)+(SELECT count(*) FROM sto_jobs)+(SELECT count(*) FROM lif_retention_entries)+(SELECT count(*) FROM ret_search_documents)",[],|r|r.get(0))).unwrap()
}
fn call(broker: &ToolBroker, session: RunId, name: &str, args: Value, now: u64) -> Value {
    let p = broker
        .prepare(session, RunId::new(), name, args, now)
        .unwrap();
    assert!(!p.needs_approval);
    broker.execute(session, p.ticket, now, &|| false).unwrap()
}
fn attach(root: &DesktopRoot, session: RunId, path: &Path) -> (RunId, ImportUse) {
    let selection = root
        .stage_selected_import(SelectedImport::open(path).unwrap())
        .unwrap();
    let id = selection.id;
    let DesktopView::BuiltinDocumentSelected {
        purpose,
        policy_revision,
        model_revision,
        requires_external_consent,
        ..
    } = root
        .pi
        .register_document_for_test(session, selection)
        .unwrap()
    else {
        panic!("selection")
    };
    assert!(requires_external_consent);
    for (target, policy, model, allow) in [
        (RunId::new(), policy_revision, model_revision, true),
        (session, policy_revision + 1, model_revision, true),
        (session, policy_revision, model_revision + 1, true),
        (session, policy_revision, model_revision, false),
    ] {
        assert!(
            ask(
                root,
                DesktopAction::AdoptBuiltinDocument {
                    session: target,
                    id,
                    expected_policy: policy,
                    expected_model_revision: model,
                    allow_external: allow
                }
            )
            .is_err()
        );
    }
    ask(
        root,
        DesktopAction::AdoptBuiltinDocument {
            session,
            id,
            expected_policy: policy_revision,
            expected_model_revision: model_revision,
            allow_external: true,
        },
    )
    .unwrap();
    (id, purpose)
}
#[test]
#[ignore = "actual default Root, native AppContainer parser, current Codex login metadata; no model inference"]
fn actual_session_documents_are_scoped_paged_revocable_and_memory_optional() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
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
    let DesktopView::LlmSettings { settings, .. } =
        ask(&root, DesktopAction::GetLlmSettings {}).unwrap()
    else {
        panic!("settings")
    };
    let DesktopView::LlmSettings { settings, .. } = ask(
        &root,
        DesktopAction::SaveLlmSettings {
            expected_revision: settings.revision,
            choice: memoweave_model_gateway::llm_settings::LlmChoice {
                provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible,
                endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT")
                    .unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()),
                model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL")
                    .unwrap_or_else(|_| "qianfan-code-latest".into()),
                route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps,
                ..Default::default()
            },
            credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace {
                secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY")
                    .unwrap_or_else(|_| "explicit-test-api-key".into()),
            },
            secrets: None,
        },
    )
    .unwrap() else {
        panic!("codex")
    };
    assert_eq!(settings.choice.as_ref().unwrap().model, "gpt-6.1-sol");
    let session = open(&root);
    let other = open(&root);
    let source_path =
        workspace.join("data/public/raw/microsoft-PowerToys/doc/specs/FancyZones-DCR.md");
    let expected = format!(
        "用户编写的测试资料 😀，引用的公开资料如下。\n{}\n{}\nTAIL: 附件测试金额 853.67 CNY，未确认，不是实际预算。\n",
        std::fs::read_to_string(&source_path).unwrap(),
        "Controlled Unicode extension: 中文 😀.\n".repeat(145)
    );
    let path = temp.path().join("session-public.md");
    std::fs::write(&path, &expected).unwrap();
    let initial_policy = root.profile.policy().cache_stamp().unwrap().epochs;
    let initial_seq = root.profile.storage().memory_seq().unwrap();
    let initial_content = content_rows(&root);
    let started = Instant::now();
    let (id, purpose) = attach(&root, session, &path);
    let import_ms = started.elapsed().as_secs_f64() * 1000.;
    assert_eq!(purpose, ImportUse::ThisQuestion);
    assert_eq!(
        root.profile.policy().cache_stamp().unwrap().epochs,
        initial_policy
    );
    assert_eq!(content_rows(&root), initial_content);
    assert!(!root.profile.memory_allowed(Stage::Persist));
    let (record, representation) = root.imports.temporary_source(id).unwrap();
    let source = record.source.clone();
    let revision = record.revision.clone();
    let scope = record.use_scope.clone();
    assert!(matches!(scope, UseScope::RunOnly { .. }));
    assert!(
        ask(
            &root,
            DesktopAction::RemoveBuiltinDocument { session: other, id }
        )
        .is_err()
    );
    assert!(root.modules.sources.current(&source, &scope).is_ok());
    let broker = root
        .pi
        .control_test_question(session, SessionMode::RequestApproval)
        .unwrap();
    assert_eq!(
        call(&broker, session, "list_session_documents", json!({}), 1)["documents"][0]["id"],
        json!(id)
    );
    let mut args = json!({"document":id,"unit_index":0,"start_char":0,"max_chars":4096});
    let mut forged = args.clone();
    forged["path"] = json!("C:\\must-not-be-read");
    assert_eq!(
        broker
            .prepare(session, RunId::new(), "read_session_document", forged, 2)
            .unwrap_err(),
        ToolError::Invalid
    );
    assert!(
        broker
            .prepare(
                session,
                RunId::new(),
                "read_session_document",
                json!({"document":RunId::new(),"unit_index":0,"start_char":0,"max_chars":4096}),
                2
            )
            .is_err()
    );
    let foreign = root
        .pi
        .control_test_question(other, SessionMode::FullAccess)
        .unwrap();
    assert!(
        foreign
            .prepare(
                other,
                RunId::new(),
                "read_session_document",
                args.clone(),
                2
            )
            .is_err()
    );
    assert!(
        broker
            .prepare(
                session,
                RunId::new(),
                "memory_search",
                json!({"query":"session-public"}),
                2
            )
            .is_err()
    );
    let mut actual = String::new();
    let mut pages = 0;
    loop {
        let page = call(
            &broker,
            session,
            "read_session_document",
            args.clone(),
            3 + pages,
        );
        for slice in page["slices"].as_array().unwrap() {
            let reference: EvidenceRef =
                serde_json::from_value(slice["reference"].clone()).unwrap();
            assert_eq!(reference.source, source);
            assert_eq!(reference.source_revision, revision);
            assert_eq!(
                root.modules
                    .sources
                    .resolve(&reference, &scope)
                    .unwrap()
                    .exact_text
                    .as_deref(),
                slice["quote"].as_str()
            );
            actual.push_str(slice["quote"].as_str().unwrap());
        }
        pages += 1;
        if page["next"].is_null() {
            break;
        }
        args["unit_index"] = page["next"]["unit_index"].clone();
        args["start_char"] = page["next"]["start_char"].clone();
        assert!(pages < 20);
    }
    assert!(pages > 1);
    assert_eq!(
        actual,
        representation
            .units
            .iter()
            .map(|u| u.text.as_str())
            .collect::<String>()
    );
    assert!(actual.contains("853.67"));
    assert!(actual.contains('😀'));
    let mut timings = vec![];
    for i in 0..30 {
        let at = Instant::now();
        call(
            &broker,
            session,
            "read_session_document",
            json!({"document":id,"unit_index":0,"start_char":0,"max_chars":4096}),
            30 + i,
        );
        timings.push(at.elapsed().as_secs_f64() * 1000.);
    }
    timings.sort_by(f64::total_cmp);
    let pending = broker
        .prepare(
            session,
            RunId::new(),
            "read_session_document",
            json!({"document":id,"unit_index":0,"start_char":0,"max_chars":4096}),
            70,
        )
        .unwrap();
    ask(&root, DesktopAction::RemoveBuiltinDocument { session, id }).unwrap();
    assert!(
        broker
            .execute(session, pending.ticket, 71, &|| false)
            .is_err()
    );
    assert!(root.modules.sources.current(&source, &scope).is_err());
    assert!(root.imports.temporary_source(id).is_err());
    assert_eq!(content_rows(&root), initial_content);
    let (closed_id, _) = attach(&root, session, &path);
    let (closed_record, _) = root.imports.temporary_source(closed_id).unwrap();
    ask(&root, DesktopAction::CloseBuiltinSession { session }).unwrap();
    assert!(
        root.modules
            .sources
            .current(&closed_record.source, &closed_record.use_scope)
            .is_err()
    );
    // Model reconfiguration invalidates temporary selection and its source, even before another question.
    let (changed_id, _) = attach(&root, other, &path);
    let (changed_record, _) = root.imports.temporary_source(changed_id).unwrap();
    ask(
        &root,
        DesktopAction::SaveLlmSettings {
            expected_revision: settings.revision,
            choice: memoweave_model_gateway::llm_settings::LlmChoice {
                provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible,
                endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT")
                    .unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()),
                model: "reconfigured-model".into(),
                route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps,
                ..Default::default()
            },
            credential: memoweave_model_gateway::llm_settings::CredentialChange::Keep,
            secrets: None,
        },
    )
    .unwrap();
    assert!(
        root.modules
            .sources
            .current(&changed_record.source, &changed_record.use_scope)
            .is_err()
    );
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: root.profile.policy().cache_stamp().unwrap().epochs.policy,
        },
    )
    .unwrap();
    let (saved_id, purpose) = attach(&root, other, &path);
    assert_eq!(purpose, ImportUse::Background);
    let saved_docs = root.pi.session_documents_for_test(other).unwrap();
    assert_eq!(saved_docs[0].id, saved_id);
    let saved_source = root.pi.document_source_for_test(other, saved_id).unwrap();
    let batch = root.imports.batch(saved_id).unwrap();
    assert_eq!(batch.items.len(), 1);
    assert_eq!(batch.items[0].source, saved_source);
    assert!(matches!(
        batch.items[0].state,
        memoweave_ingestion::batch_jobs::BatchItemState::Parsed
    ));
    let event = EntityId::try_from(saved_id.as_uuid()).unwrap();
    let date = chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .date_naive()
        .to_string();
    let DesktopView::Timeline { items, .. } =
        ask(&root, DesktopAction::TimelinePage { date, cursor: None }).unwrap()
    else {
        panic!("timeline")
    };
    assert!(items.iter().any(|i| i.id == event));
    let DesktopView::MemoryGraph { graph } = ask(
        &root,
        DesktopAction::GetMemoryGraph {
            event: Some(event),
            after: None,
        },
    )
    .unwrap() else {
        panic!("graph")
    };
    assert!(
        graph
            .nodes
            .iter()
            .any(|n| n.source.as_ref() == Some(&saved_source))
    );
    ask(
        &root,
        DesktopAction::RemoveBuiltinDocument {
            session: other,
            id: saved_id,
        },
    )
    .unwrap();
    assert!(
        root.modules
            .sources
            .current(&saved_source, &UseScope::LongTerm)
            .is_ok()
    );
    println!(
        "SESSION_DOCUMENT_METRICS {}",
        json!({"import_ms":import_ms,"pages":pages,"unicode_chars":actual.chars().count(),"read_samples":30,"read_p50_ms":timings[14],"read_p95_ms":timings[28],"read_max_ms":timings[29],"model":"gpt-6.1-sol","inference_requests":0,"run_only_content_tables_unchanged":true,"lifecycle_metadata_can_advance_memory_seq":root.profile.storage().memory_seq().unwrap()>initial_seq,"cross_session_denied":true,"closed_and_model_changed_sources_denied":true,"r2_detach_keeps_saved_source":true})
    );
}
