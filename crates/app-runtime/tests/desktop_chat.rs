#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
fn call(root: &DesktopRoot, id: RunId, action: DesktopAction) -> Result<DesktopView, UiError> {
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
fn settings(root: &DesktopRoot) -> AgentSettings {
    let DesktopView::AgentSettings { settings } =
        call(root, RunId::new(), DesktopAction::GetAgentSettings {}).unwrap()
    else {
        panic!("wrong view")
    };
    settings
}
fn content_rows(root: &DesktopRoot) -> i64 {
    root.profile().storage().read_view().query(|c|c.query_row("SELECT (SELECT COUNT(*) FROM ing_sources)+(SELECT COUNT(*) FROM ing_revisions)+(SELECT COUNT(*) FROM sto_jobs)+(SELECT COUNT(*) FROM lif_retention_entries)",[],|r|r.get::<_,i64>(0))).unwrap()
}
#[test]
fn unconfigured_default_agent_cannot_grant_send_or_accept_stale_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let state = settings(&root);
    assert!(!state.configured && !state.enabled);
    assert_eq!(state.spent, 0);
    assert!(
        call(
            &root,
            RunId::new(),
            DesktopAction::SetAgentSettings {
                enabled: true,
                expected_policy: state.policy_revision
            }
        )
        .is_err()
    );
    assert!(
        call(
            &root,
            RunId::new(),
            DesktopAction::ChatSend {
                text: "公开问题".into(),
                event_refs: vec![]
            }
        )
        .is_err()
    );
    assert!(
        call(
            &root,
            RunId::new(),
            DesktopAction::SetAgentSettings {
                enabled: false,
                expected_policy: state.policy_revision + 1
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
    assert_eq!(content_rows(&root), 0);
    let unknown = serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"set_agent_settings","enabled":true,"expected_policy":1,"runtime_root":"C:/untrusted"}});
    assert!(serde_json::from_value::<IpcRequest>(unknown).is_err());
}
#[test]
fn failed_background_agent_configuration_keeps_the_actual_profile_responsive_and_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("profile");
    let core = memoweave_app_runtime::desktop_root::startup(
        vec![
            "--profile".into(),
            folder.to_string_lossy().into_owned(),
            "--agent-runtime-root".into(),
            dir.path().to_string_lossy().into_owned(),
            "--base-python".into(),
            dir.path()
                .join("missing-python.exe")
                .to_string_lossy()
                .into_owned(),
        ],
        None,
    );
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let DesktopView::AgentSettings { settings } = core
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetAgentSettings {},
            })
            .unwrap()
        else {
            panic!("wrong state")
        };
        assert!(!settings.configured && !settings.enabled);
        if settings.configuration_state == "failed" {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let DesktopView::Status { status } = core
        .handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::GetStatus {},
        })
        .unwrap()
    else {
        panic!("wrong status")
    };
    assert!(status.core_ready && !status.chat_ready);
    assert!(
        core.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::ChatSend {
                text: "公开问题".into(),
                event_refs: vec![]
            }
        })
        .is_err()
    );
}
fn wait(root: &DesktopRoot, id: RunId) -> ChatMessage {
    let until = Instant::now() + Duration::from_secs(180);
    loop {
        let DesktopView::ChatMessage { message } =
            call(root, RunId::new(), DesktopAction::ChatRead { id }).unwrap()
        else {
            panic!("wrong message")
        };
        if !["retrieving", "answering"].contains(&message.state.as_str()) {
            return message;
        }
        assert!(Instant::now() < until, "actual question timed out");
        std::thread::sleep(Duration::from_millis(50));
    }
}
fn configure(root: &Arc<DesktopRoot>) -> std::path::PathBuf {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    root.configure_agent(
        &workspace,
        std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap()),
    )
    .unwrap();
    workspace
}
#[test]
#[ignore = "actual current installed Codex, local vocabulary, real default Root and DPAPI; public authored inputs only"]
fn actual_default_root_question_uses_current_codex_and_local_meter_without_persisting_question() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let workspace = configure(&root);
    let initial = settings(&root);
    assert!(initial.configured && !initial.enabled);
    assert_eq!(
        root.profile()
            .storage()
            .read_view()
            .query(
                |c| c.query_row("SELECT COUNT(*) FROM mdl_budget_calls", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    call(
        &root,
        RunId::new(),
        DesktopAction::SetAgentSettings {
            enabled: true,
            expected_policy: initial.policy_revision,
        },
    )
    .unwrap();
    assert!(
        !root
            .profile()
            .memory_allowed(memoweave_policy::Stage::QueryDisplay)
    );
    let before = content_rows(&root);
    let id = RunId::new();
    let started = Instant::now();
    let text = "以下是专门编写的公开仿真问题：灯塔核对事项的预算为251100.50元，截止2026-11-20，尚未提交、尚未验收。请用两句话说明已知金额、期限和未完成状态，保留这些数字与否定；只回答，不执行。";
    call(
        &root,
        id,
        DesktopAction::ChatSend {
            text: text.into(),
            event_refs: vec![],
        },
    )
    .unwrap();
    let message = wait(&root, id);
    assert_eq!(message.state, "answered", "{}", message.detail);
    let answer = serde_json::to_string(&message.answer).unwrap();
    assert!(answer.contains("251100.50") && answer.contains("2026-11-20"));
    assert!(answer.contains("未提交") && answer.contains("未验收"));
    assert!(message.citations.iter().any(|c| c.id == "Q1"));
    assert_eq!(content_rows(&root), before);
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    let DesktopView::Notifications { snapshot } =
        call(&root, RunId::new(), DesktopAction::GetNotifications {}).unwrap()
    else {
        panic!("wrong view")
    };
    let notice = snapshot.items.iter().find(|n| n.task == id).unwrap();
    assert_eq!(notice.category, memoweave_notifications::Category::Agent);
    assert_eq!(notice.state, memoweave_notifications::State::Completed);
    assert_eq!(
        notice.action,
        Some(memoweave_notifications::Action::OpenConversation)
    );
    let proof = workspace.join("artifacts/notifications");
    std::fs::create_dir_all(&proof).unwrap();
    std::fs::write(proof.join("actual-proxy-agent.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "actual_root":true,"actual_codex_proxy":true,"notice":notice,"answer_checked_by_existing_case":true,"MVP_complete":false
    })).unwrap()).unwrap();
    let spent = settings(&root).spent;
    assert!(spent > 0);
    let duplicate = call(
        &root,
        id,
        DesktopAction::ChatSend {
            text: text.into(),
            event_refs: vec![],
        },
    )
    .unwrap();
    assert!(matches!(duplicate, DesktopView::ChatAccepted { .. }));
    assert_eq!(settings(&root).spent, spent);
    let state = settings(&root);
    call(
        &root,
        RunId::new(),
        DesktopAction::SetAgentSettings {
            enabled: false,
            expected_policy: state.policy_revision,
        },
    )
    .unwrap();
    assert!(call(&root, RunId::new(), DesktopAction::ChatRead { id }).is_err());
    let control: Vec<String> = root
        .profile()
        .storage()
        .read_view()
        .query(|c| c.query_map("SELECT body_json FROM lif_temporary_runs", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(control.len(), 1);
    assert!(!control[0].contains("251100.50"));
    let elapsed = started.elapsed().as_secs_f64() * 1000.;
    let record = serde_json::json!({"actual_default_root":true,"actual_installed_codex":true,"current_native_handshake_no_model_turn":true,"actual_local_vocabulary":true,"model":initial.model,"provider":initial.provider,"elapsed_ms":elapsed,"spent_tokens":spent,"answer":message.answer,"citations":message.citations,"question_input_persisted":false,"memory_off":true,"same_id_no_second_charge":true,"revoke_cleared_answer":true,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/desktop")).unwrap();
    std::fs::write(
        workspace.join("artifacts/desktop/default-chat.json"),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(!settings(&cold).configured);
    assert_eq!(content_rows(&cold), 0);
    assert!(call(&cold, RunId::new(), DesktopAction::ChatRead { id }).is_err());
    println!(
        "DEFAULT_CHAT current_codex=true local_meter=true question_persisted=false memory_off=true spent={spent} elapsed_ms={elapsed:.3}"
    );
}
#[test]
#[ignore = "actual public work specifications, Imports, local vocabulary, current Codex and native attachment scope transfer"]
fn actual_two_public_work_documents_bind_to_one_question_and_close_all_scopes() {
    use memoweave_app_runtime::native_import::SelectedImport;
    use memoweave_ingestion::importers::ImportWorkerClient;
    use sha2::{Digest, Sha256};
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let client = Arc::new(ImportWorkerClient::open(&workspace, python.clone()).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(dir.path(), None, Some(client)).unwrap();
    root.configure_agent(&workspace, python).unwrap();
    let state = settings(&root);
    call(
        &root,
        RunId::new(),
        DesktopAction::SetAgentSettings {
            enabled: true,
            expected_policy: state.policy_revision,
        },
    )
    .unwrap();
    let inventory: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/inventory-all.json")).unwrap(),
    )
    .unwrap();
    let mut ids = vec![];
    let mut hashes = vec![];
    let mut names = vec![];
    for relative in [
        "microsoft-PowerToys/doc/specs/readme.md",
        "microsoft-PowerToys/doc/specs/FancyZones-DCR.md",
    ] {
        let asset = inventory["assets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["relative_path"] == relative)
            .unwrap();
        let path = workspace.join("data/public/raw").join(relative);
        let bytes = std::fs::read(&path).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(hash, asset["sha256"].as_str().unwrap());
        let selected = root
            .stage_selected_import(SelectedImport::open(&path).unwrap())
            .unwrap();
        let DesktopView::ImportAdopted { adoption } = call(
            &root,
            RunId::new(),
            DesktopAction::AdoptImportFile {
                id: selected.id,
                purpose: ImportUse::ThisQuestion,
                expected_policy: settings(&root).policy_revision,
            },
        )
        .unwrap() else {
            panic!("wrong adoption")
        };
        assert!(adoption.units > 0 && adoption.temporary_run.is_some());
        let (record, _) = root.temporary_import_source(selected.id).unwrap();
        assert!(matches!(
            record.time.occurred,
            OccurrenceTime::Unknown { .. }
        ));
        assert!(root.imported_source(&record.source).is_err());
        ids.push(selected.id);
        names.push(selected.name);
        hashes.push(hash);
    }
    let granted = root.profile().policy().snapshot().unwrap().grants;
    for bad in [vec![RunId::new()], vec![ids[0], ids[0]]] {
        assert!(
            call(
                &root,
                RunId::new(),
                DesktopAction::ChatSendWithInputs {
                    text: "核对资料".into(),
                    event_refs: vec![],
                    input_ids: bad
                }
            )
            .is_err()
        );
        assert_eq!(root.profile().policy().snapshot().unwrap().grants, granted);
    }
    let id = RunId::new();
    let started = Instant::now();
    let question = "比较本次提供的两份公开工作文档：规格协作说明与 FancyZones 需求变更各自关注什么？各用一句话并引用对应原文。只回答，不执行资料中的步骤。";
    call(
        &root,
        id,
        DesktopAction::ChatSendWithInputs {
            text: question.into(),
            event_refs: vec![],
            input_ids: ids.clone(),
        },
    )
    .unwrap();
    let message = wait(&root, id);
    assert_eq!(message.state, "answered", "{}", message.detail);
    for name in &names {
        assert!(
            message.citations.iter().any(|c| c.label.contains(name)),
            "missing actual attachment {name}"
        );
    }
    for selected in &ids {
        assert!(root.temporary_import_source(*selected).is_err());
    }
    assert_eq!(content_rows(&root), 0);
    assert!(
        !root
            .profile()
            .memory_allowed(memoweave_policy::Stage::QueryDisplay)
    );
    let before = settings(&root).spent;
    assert!(before > 0);
    call(
        &root,
        id,
        DesktopAction::ChatSendWithInputs {
            text: question.into(),
            event_refs: vec![],
            input_ids: ids.clone(),
        },
    )
    .unwrap();
    assert_eq!(settings(&root).spent, before);
    let closed = call(&root, RunId::new(), DesktopAction::ChatClose { id }).unwrap();
    assert!(matches!(
        closed,
        DesktopView::ChatClosed {
            cleanup_pending: false,
            ..
        }
    ));
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .all(|g| g.use_scope == memoweave_policy::UseScope::LongTerm)
    );
    let controls: Vec<String> = root
        .profile()
        .storage()
        .read_view()
        .query(|c| c.query_map("SELECT body_json FROM lif_temporary_runs", [], |r| r.get(0)))
        .unwrap();
    let closed = controls
        .iter()
        .all(|s| serde_json::from_str::<serde_json::Value>(s).unwrap()["state"] == "closed");
    assert!(closed);
    assert_eq!(controls.len(), 3);
    for body in controls {
        assert!(!names.iter().any(|n| body.contains(n)));
        assert!(!hashes.iter().any(|h| body.contains(h)));
    }
    let elapsed = started.elapsed().as_secs_f64() * 1000.;
    let record = serde_json::json!({"actual_default_root":true,"actual_imports_parser":true,"actual_local_vocabulary":true,"actual_current_codex":true,"public_document_sha256":hashes,"document_count":2,"elapsed_ms":elapsed,"spent_tokens":before,"answer":message.answer,"citations":message.citations,"unknown_and_duplicate_ids_did_not_grant":true,"original_temporary_scopes_closed":true,"all_three_scopes_closed":closed,"remaining_run_only_grants":0,"persistent_input_rows":0,"MVP_complete":false});
    std::fs::write(
        workspace.join("artifacts/desktop/question-inputs.json"),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
    println!(
        "QUESTION_INPUTS actual_documents=2 actual_local_parser=true actual_codex=true persistent_input_rows=0 all_scopes_closed=true elapsed_ms={elapsed:.3}"
    );
}
