#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, profile::LocalProfile};
use memoweave_desktop::*;
use memoweave_domain::RunId;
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
fn selection_is_real_persistent_state_without_granting_memory_or_external_questions() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let DesktopView::AgentSelection {
        selection,
        ready: false,
        ..
    } = ask(&root, DesktopAction::GetAgentSelection {}).unwrap()
    else {
        panic!("wrong default")
    };
    assert!(selection.choice.is_pi());
    let DesktopView::AgentSelection {
        selection: saved, ..
    } = ask(
        &root,
        DesktopAction::SelectAgent {
            expected_revision: selection.revision,
            backend: "builtin_pi".into(),
            candidate_sha256: None,
            reasoning: None,
            provider: None,
            model: None,
        },
    )
    .unwrap()
    else {
        panic!("wrong view")
    };
    assert_eq!(saved.revision, 2);
    assert!(
        ask(
            &root,
            DesktopAction::SelectAgent {
                expected_revision: 1,
                backend: "builtin_pi".into(),
                candidate_sha256: None,
                reasoning: None,
                provider: None,
                model: None,
            }
        )
        .is_err()
    );
    assert!(
        ask(
            &root,
            DesktopAction::ChatSend {
                text: "must not be sent".into(),
                event_refs: vec![]
            }
        )
        .is_err()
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
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::AgentSelection { selection, .. } =
        ask(&root, DesktopAction::GetAgentSelection {}).unwrap()
    else {
        panic!("wrong view")
    };
    assert_eq!(selection.revision, 2);
    assert!(selection.choice.is_pi());
}
#[test]
fn unavailable_or_unselected_agents_cannot_be_enabled_through_candidate_or_tool_fields() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    for backend in ["claude", "dsh", "opencode", "codex", "pi", "hermes"] {
        assert!(
            ask(
                &root,
                DesktopAction::SelectAgent {
                    expected_revision: 1,
                    backend: backend.into(),
                    candidate_sha256: Some("0".repeat(64)),
                    reasoning: None,
                    provider: None,
                    model: None,
                }
            )
            .is_err()
        );
    }
    let DesktopView::AgentSelection { selection, .. } =
        ask(&root, DesktopAction::GetAgentSelection {}).unwrap()
    else {
        panic!("wrong view")
    };
    assert_eq!(selection.revision, 1);
    assert!(serde_json::from_value::<DesktopAction>(serde_json::json!({"kind":"select_agent","expected_revision":1,"backend":"codex","candidate_sha256":null,"executable":"C:\\unknown.exe","approved":true})).is_err());
}
#[test]
fn corrupt_agent_choice_blocks_agent_routes_without_breaking_the_existing_profile() {
    let dir = tempfile::tempdir().unwrap();
    let profile = LocalProfile::open(dir.path()).unwrap();
    let path = profile.directory().join("agent-selection.aead");
    std::fs::write(&path, b"explicit corrupt choice").unwrap();
    drop(profile);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(ask(&root, DesktopAction::GetAgentSelection {}).is_err());
    assert!(ask(&root, DesktopAction::OpenBuiltinSession {}).is_err());
    assert!(
        ask(
            &root,
            DesktopAction::ChatSend {
                text: "must not be sent".into(),
                event_refs: vec![]
            }
        )
        .is_err()
    );
    assert!(matches!(
        ask(&root, DesktopAction::GetStatus {}).unwrap(),
        DesktopView::Status {
            status
        } if status.core_ready
    ));
    assert_eq!(std::fs::read(path).unwrap(), b"explicit corrupt choice");
}

#[test]
#[ignore = "Actual installed Codex selection, controlled old-operation disconnect, new Pi/Sol turn"]
fn old_unknown_codex_run_is_not_replayed_when_default_agent_switches_to_pi() {
    use memoweave_domain::{EntityId, GrantId, RevisionId, RevisionRef, TimeMark};
    use memoweave_execution::*;
    use memoweave_model_gateway::agent_selection::AgentChoice;
    use memoweave_policy::{Channel, DataRoute, Resource, UseScope};
    use memoweave_retrieval::{ContextPackage, QueryMode, TokenMeasure};
    use std::{
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    let directory = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(directory.path(), None).unwrap();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    root.configure_agent_discovery(&workspace, &python).unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    let DesktopView::ExternalAgents {
        snapshot: Some(snapshot),
        ..
    } = ask(&root, DesktopAction::ScanExternalAgents {}).unwrap()
    else {
        panic!("expected the installed agent catalog")
    };
    let executable = snapshot
        .agents
        .iter()
        .find(|agent| agent.id == "codex" && agent.readonly_query)
        .unwrap();
    let DesktopView::AgentSelection { selection, .. } = ask(
        &root,
        DesktopAction::SelectAgent {
            expected_revision: 1,
            backend: "codex".into(),
            candidate_sha256: executable.executable_sha256.clone(),
            reasoning: None,
            provider: None,
            model: None,
        },
    )
    .unwrap() else {
        panic!("expected the installed agent selection")
    };
    let AgentChoice::Codex { binding } = selection.choice else {
        panic!("expected Codex")
    };
    assert_eq!(binding.model, "gpt-6.1-sol");
    assert_eq!(binding.provider, "openai");
    let route = DataRoute::External {
        provider_id: binding.provider.clone(),
    };
    let clock: ExecutionClock = Arc::new(|| TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Etc/UTC".into(),
        uncertainty_ms: 0,
    });
    let at = clock();
    let mut until = at.clone();
    until.utc += chrono::Duration::minutes(5);
    let store = root.profile().storage();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
    let old = RunId::new();
    let dispatches = Arc::new(AtomicUsize::new(0));
    let observed_dispatches = dispatches.clone();
    let execution = ExecutionRuntime::new(
        BackendProbe {
            schema_version: 1,
            status: ProbeStatus::Ready,
            gap_codes: vec![],
            fixture_artifact_sha256: Some(binding.executable_sha256),
            backend: Some(BackendDescriptor {
                backend_id: CODEX_BACKEND_ID.into(),
                harness_version: binding.harness_version,
                protocol_sha256: binding.protocol_sha256,
                model_provider: binding.provider,
                model: binding.model,
                data_route: route.clone(),
                capabilities: BackendCapabilities {
                    structured_drafts: true,
                    ephemeral_threads: true,
                    interruption: true,
                    native_tools: false,
                    original_file_edits: false,
                    external_delivery: false,
                    provider_hard_output_token_limit: false,
                },
            }),
        },
        store.module_writer("EXE").unwrap(),
        store.read_view(),
        Arc::new(|_, _| true),
        Arc::new(|_, _| false),
        clock.clone(),
        Arc::new(move |_, _, _, _| {
            observed_dispatches.fetch_add(1, Ordering::SeqCst);
            DispatchOutcome::Unknown("owned_eval_transport_disconnected".into())
        }),
        Arc::new(|_| {}),
    )
    .unwrap();
    execution
        .prepare(ExecutionRequest {
            schema_version: 1,
            run: old,
            backend_id: CODEX_BACKEND_ID.into(),
            context: ContextPackage {
                temporal_basis: None,
                work_events: vec![],
                schema_version: 1,
                package_id: RunId::new(),
                query_id: RunId::new(),
                query_revision: 1,
                mode: QueryMode::Current,
                goal: "公开恢复测试草稿".into(),
                project: None,
                facts: vec![],
                evidence: vec![],
                gaps: vec![],
                conflicts: vec![],
                token_measure: TokenMeasure::ConservativeByteBound {
                    maximum_tokens: 2048,
                },
                created_at: at,
                expires_at: until.clone(),
                epochs: epochs.clone(),
                memory_seq: store.memory_seq().unwrap(),
                use_scope: UseScope::LongTerm,
            },
            scope: ExecutionScope {
                grant: GrantId::new(),
                revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 1,
                },
                output_root: Resource {
                    channel: Channel::OutputDirectory,
                    id: "public-eval".into(),
                },
                formats: vec![OutputFormat::Markdown],
                use_scope: UseScope::LongTerm,
                route,
                expires_at: until,
                epochs: epochs.clone(),
            },
            output_stem: "恢复测试".into(),
            reasoning: None,
            provider: None,
            model: None,
        })
        .unwrap();
    let _ = execution.start(old);
    let old_inspection = execution.inspect(old).unwrap();
    assert_eq!(old_inspection.status, RunStatus::Unknown);
    assert!(!old_inspection.stop_acknowledged);
    let old_state = serde_json::to_value(&old_inspection).unwrap();

    ask(
        &root,
        DesktopAction::SelectAgent {
            expected_revision: selection.revision,
            backend: "builtin_pi".into(),
            candidate_sha256: None,
            reasoning: None,
            provider: None,
            model: None,
        },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: 1, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    )
    .unwrap();
    assert!(matches!(
        ask(&root, DesktopAction::GetBuiltinAgentStatus {}).unwrap(),
        DesktopView::BuiltinAgentStatus { ready: true, model, .. }
            if model.as_deref() == Some("gpt-6.1-sol")
    ));
    assert!(execution.start(old).is_err());
    let DesktopView::BuiltinSession { session } =
        ask(&root, DesktopAction::OpenBuiltinSession {}).unwrap()
    else {
        panic!("expected a new native Pi session")
    };
    assert_ne!(session.id, old);
    ask(
        &root,
        DesktopAction::SendBuiltinMessage {
            session: session.id,
            text: "只回答23加19的结果，无需查询资料。".into(),
        },
    )
    .unwrap();
    let started = Instant::now();
    let reply = loop {
        match ask(
            &root,
            DesktopAction::GetBuiltinSession {
                session: session.id,
            },
        ) {
            Ok(DesktopView::BuiltinSession { session })
                if !session.busy && session.turns.len() == 1 =>
            {
                break session;
            }
            Ok(_) => {}
            Err(error) if error.code == "builtin_context_changed" => {}
            Err(error) => panic!("cannot read new Pi turn: {error:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(180));
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(
        reply.turns[0].state, "completed",
        "{:?}",
        reply.turns[0].failure
    );
    assert!(reply.turns[0].answer.contains("42"));
    assert!(reply.artifacts.is_empty() && reply.turns[0].citations.is_empty());
    assert_eq!(dispatches.load(Ordering::SeqCst), 1);
    assert_eq!(
        serde_json::to_value(execution.inspect(old).unwrap()).unwrap(),
        old_state
    );
    drop(execution);
    drop(root);

    let cold = DesktopRoot::open(directory.path(), None).unwrap();
    assert!(matches!(
        ask(&cold, DesktopAction::GetAgentSelection {}).unwrap(),
        DesktopView::AgentSelection { selection, .. } if selection.choice.is_pi()
    ));
    let store = cold.profile().storage();
    let cold_execution = ExecutionRuntime::open_metadata(
        store.module_writer("EXE").unwrap(),
        store.read_view(),
        clock,
        Arc::new(|_| {}),
    )
    .unwrap();
    let mut expected_cold_state = old_state;
    expected_cold_state["gaps"]
        .as_array_mut()
        .unwrap()
        .push("context_not_retained_after_restart".into());
    assert_eq!(
        serde_json::to_value(cold_execution.inspect(old).unwrap()).unwrap(),
        expected_cold_state
    );
    println!(
        "EXE_SWITCH installed_codex=true controlled_disconnection=true old_dispatches=1 old_run_replayed=false old_unknown_cold=true new_pi_model=gpt-6.1-sol new_answer_ms={}",
        started.elapsed().as_millis()
    );
}
