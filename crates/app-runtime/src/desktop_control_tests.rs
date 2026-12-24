//! Real default Root/catalog/broker/native producer; no model inference.
use super::*;
use memoweave_agent_host::{ToolBroker, ToolError};
use memoweave_policy::session_permissions::SessionMode;
use serde_json::{Value, json};
use std::{
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
struct Producer(Child);
impl Drop for Producer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(v) = poll() {
            return v;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "bounded native Root fixture"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
fn action(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .unwrap()
}
fn choose(root: &DesktopRoot, session: RunId, control: bool) {
    let DesktopView::BuiltinWindows {
        options,
        revision,
        model_revision,
        ..
    } = action(root, DesktopAction::ListBuiltinWindows { session })
    else {
        panic!("catalog")
    };
    let selection = options
        .into_iter()
        .find(|o| o.label == "MemoWeave owned native control fixture")
        .unwrap()
        .id;
    action(
        root,
        DesktopAction::SelectBuiltinWindow {
            session,
            selection,
            expected_revision: revision,
            expected_model_revision: model_revision,
            allow_external: true,
            allow_control: control,
        },
    );
}
fn open(root: &DesktopRoot) -> RunId {
    let DesktopView::BuiltinSession { session } =
        action(root, DesktopAction::OpenBuiltinSession {})
    else {
        panic!("session")
    };
    session.id
}
fn tool(broker: &ToolBroker, session: RunId, name: &str, args: Value, now: u64) -> Value {
    let prepared = broker
        .prepare(session, RunId::new(), name, args, now)
        .unwrap();
    assert!(!prepared.needs_approval);
    broker
        .execute(session, prepared.ticket, now, &|| false)
        .unwrap()
}
fn plan(observation: &Value, label: &str, text: &str) -> Value {
    let control = observation["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["accessible_label"] == label)
        .unwrap();
    json!({"observation":observation["observation"],"control_token":control["control_token"],"action":"set_value","text":text})
}
#[test]
#[ignore = "actual default Root/current Codex metadata and native UIA; real 61-second token expiry; no inference"]
fn actual_default_control_scope_forgery_replay_question_and_expiry() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let fixture = temp.path().join("fixture");
    std::fs::create_dir_all(&fixture).unwrap();
    let mut producer = Producer(
        Command::new("powershell.exe")
            .creation_flags(0x08000000)
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(workspace.join("evals/modules/EXE/window-controls-fixture.ps1"))
            .arg("-FixtureRoot")
            .arg(&fixture)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    wait(|| {
        assert!(producer.0.try_wait().unwrap().is_none());
        fixture.join("ready.json").is_file().then_some(())
    });
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    root.configure_window_controls(&workspace.join("target/debug/window-control-worker.exe"))
        .unwrap();
    let DesktopView::LlmSettings { settings, .. } = action(&root, DesktopAction::GetLlmSettings {})
    else {
        panic!("settings")
    };
    let DesktopView::LlmSettings { settings, .. } = action(
        &root,
        DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: memoweave_model_gateway::llm_settings::LlmChoice { provider: memoweave_model_gateway::llm_settings::LlmProvider::OpenaiCompatible, endpoint: std::env::var("MEMOWEAVE_TEST_LLM_ENDPOINT").unwrap_or_else(|_| "https://qianfan.baidubce.com/v2".into()), model: std::env::var("MEMOWEAVE_TEST_LLM_MODEL").unwrap_or_else(|_| "qianfan-code-latest".into()), route: memoweave_model_gateway::llm_settings::LlmRoute::ExternalHttps, ..Default::default() }, credential: memoweave_model_gateway::llm_settings::CredentialChange::Replace { secret: std::env::var("MEMOWEAVE_TEST_LLM_API_KEY").unwrap_or_else(|_| "explicit-test-api-key".into()) }, secrets: None },
    ) else {
        panic!("codex")
    };
    assert_eq!(settings.choice.unwrap().model, "gpt-6.1-sol");
    let session = open(&root);
    choose(&root, session, false);
    let broker = root
        .pi
        .control_test_question(session, SessionMode::FullAccess)
        .unwrap();
    let observation = tool(&broker, session, "observe_window_controls", json!({}), 1);
    let original = plan(&observation, "Draft name", "MUST_NOT_WRITE");
    assert_eq!(
        broker
            .prepare(session, RunId::new(), "act_on_window_control", original, 2)
            .unwrap_err(),
        ToolError::Denied
    );
    choose(&root, session, true);
    let broker = root
        .pi
        .control_test_question(session, SessionMode::FullAccess)
        .unwrap();
    let observation = tool(&broker, session, "observe_window_controls", json!({}), 3);
    let original = plan(&observation, "Draft name", "actual default Root 😀");
    let mut extra = original.clone();
    extra["hwnd"] = json!(1);
    assert_eq!(
        broker
            .prepare(session, RunId::new(), "act_on_window_control", extra, 4)
            .unwrap_err(),
        ToolError::Invalid
    );
    let mut forged = original.clone();
    forged["control_token"] = json!(RunId::new());
    assert_eq!(
        broker
            .prepare(session, RunId::new(), "act_on_window_control", forged, 5)
            .unwrap_err(),
        ToolError::Denied
    );
    let second = open(&root);
    choose(&root, second, true);
    let foreign = root
        .pi
        .control_test_question(second, SessionMode::FullAccess)
        .unwrap();
    assert_eq!(
        foreign
            .prepare(
                second,
                RunId::new(),
                "act_on_window_control",
                original.clone(),
                6
            )
            .unwrap_err(),
        ToolError::Denied
    );
    let prepared = broker
        .prepare(
            session,
            RunId::new(),
            "act_on_window_control",
            original.clone(),
            7,
        )
        .unwrap();
    let receipt = broker
        .execute(session, prepared.ticket, 8, &|| false)
        .unwrap();
    assert_eq!(receipt["state"], "dispatched");
    assert_eq!(receipt["independently_verified"], false);
    wait(|| {
        serde_json::from_slice::<Value>(&std::fs::read(fixture.join("state.json")).ok()?)
            .ok()
            .filter(|v| v["text"] == "actual default Root 😀")
    });
    assert_eq!(
        broker
            .prepare(
                session,
                RunId::new(),
                "act_on_window_control",
                original.clone(),
                9
            )
            .unwrap_err(),
        ToolError::Denied
    );
    let fresh = root
        .pi
        .control_test_question(session, SessionMode::FullAccess)
        .unwrap();
    assert_eq!(
        fresh
            .prepare(session, RunId::new(), "act_on_window_control", original, 10)
            .unwrap_err(),
        ToolError::Denied
    );
    let observation = tool(&fresh, session, "observe_window_controls", json!({}), 11);
    let expiring = plan(&observation, "Draft name", "EXPIRED_MUST_NOT_WRITE");
    let started = Instant::now();
    std::thread::sleep(Duration::from_secs(61));
    assert_eq!(
        fresh
            .prepare(session, RunId::new(), "act_on_window_control", expiring, 12)
            .unwrap_err(),
        ToolError::Denied
    );
    let latest = root
        .pi
        .control_test_question(session, SessionMode::RequestApproval)
        .unwrap();
    let observation = tool(&latest, session, "observe_window_controls", json!({}), 13);
    let args = plan(&observation, "Draft name", "APPROVAL_REQUIRED");
    let call = RunId::new();
    let prepared = latest
        .prepare(session, call, "act_on_window_control", args.clone(), 14)
        .unwrap();
    assert!(prepared.needs_approval);
    let details = latest
        .approval_details(session, prepared.ticket, 15)
        .unwrap();
    assert_eq!(details.arguments, args);
    let mut changed = args.clone();
    changed["text"] = json!("CHANGED_AFTER_PREVIEW");
    assert!(
        latest
            .prepare(session, call, "act_on_window_control", changed, 15)
            .is_err()
    );
    let DesktopView::BuiltinSession { session: view } =
        action(&root, DesktopAction::GetBuiltinSession { session })
    else {
        panic!("view")
    };
    action(
        &root,
        DesktopAction::WithdrawBuiltinWindow {
            session,
            expected_revision: view.window.unwrap().revision,
        },
    );
    assert!(latest.confirm(session, prepared.ticket, 16).is_err());
    assert!(
        latest
            .execute(session, prepared.ticket, 17, &|| false)
            .is_err()
    );
    let state: Value =
        serde_json::from_slice(&std::fs::read(fixture.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["text"], "actual default Root 😀");
    let out = workspace.join("artifacts/agent/window-controls");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("core-native.json"),serde_json::to_vec_pretty(&json!({"actual_default_Root":true,"actual_native_UIA":true,"actual_model_requests":0,"uses_production_question_scope_builder":true,"read_only_full_access_denied":true,"forged_token_extra_hwnd_cross_session_and_used_token_denied":true,"new_question_invalidates_old_observation":true,"actual_expiry_wait_ms":started.elapsed().as_millis(),"expired_prepare_denied":true,"changed_parameter_call_and_withdrawn_ticket_denied":true,"actual_dispatch_receipt":receipt,"independent_native_state":state,"whole_card_accepted":false})).unwrap()).unwrap();
}
