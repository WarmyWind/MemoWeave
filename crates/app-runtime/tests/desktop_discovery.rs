#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::RunId;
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
#[test]
fn missing_discovery_runtime_has_no_guessed_agents_or_memory_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(matches!(
        ask(&root, DesktopAction::GetExternalAgents {}).unwrap(),
        DesktopView::ExternalAgents {
            runtime_ready: false,
            scanning: false,
            snapshot: None
        }
    ));
    assert!(ask(&root, DesktopAction::ScanExternalAgents {}).is_err());
    assert!(matches!(
        ask(&root, DesktopAction::CancelExternalAgentScan {}).unwrap(),
        DesktopView::ExternalAgentScanCancellation { requested: false }
    ));
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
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
#[ignore = "actual installed Codex metadata handshake, without a model turn"]
fn actual_vendor_metadata_and_cancellation_do_not_enable_agent_or_capture() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    root.configure_agent_discovery(&workspace, std::path::Path::new(&python))
        .unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let DesktopView::ExternalAgents {
        snapshot: Some(snapshot),
        scanning: false,
        ..
    } = ask(&root, DesktopAction::ScanExternalAgents {}).unwrap()
    else {
        panic!("wrong result")
    };
    assert!(!snapshot.model_send);
    assert_eq!(snapshot.agents.len(), 5);
    let codex = &snapshot.agents[0];
    assert!(codex.installed && codex.readonly_query);
    assert_eq!(codex.version.as_deref(), Some("0.169.0"));
    assert!(snapshot.agents.iter().all(|a| a.execution_modes.is_empty()));
    let owner = Arc::clone(&root);
    let thread = std::thread::spawn(move || ask(&owner, DesktopAction::ScanExternalAgents {}));
    let started = Instant::now();
    while !matches!(
        ask(&root, DesktopAction::GetExternalAgents {}).unwrap(),
        DesktopView::ExternalAgents { scanning: true, .. }
    ) {
        assert!(started.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ask(&root, DesktopAction::ScanExternalAgents {}).is_err());
    std::thread::sleep(Duration::from_millis(150));
    let cancelled = Instant::now();
    assert!(matches!(
        ask(&root, DesktopAction::CancelExternalAgentScan {}).unwrap(),
        DesktopView::ExternalAgentScanCancellation { requested: true }
    ));
    assert_eq!(
        thread.join().unwrap().unwrap_err().code,
        "agent_scan_cancelled"
    );
    assert!(matches!(
        ask(&root, DesktopAction::GetExternalAgents {}).unwrap(),
        DesktopView::ExternalAgents {
            scanning: false,
            ..
        }
    ));
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    let output = serde_json::json!({"metadata":snapshot,"cancel_ms":cancelled.elapsed().as_secs_f64()*1000.,"model_turns":0,"agent_enabled_by_detection":false,"memory_writes":0,"MVP_complete":false});
    std::fs::create_dir_all(workspace.join("artifacts/models")).unwrap();
    std::fs::write(
        workspace.join("artifacts/models/agent-discovery-root.json"),
        serde_json::to_vec_pretty(&output).unwrap(),
    )
    .unwrap();
    println!("AGENT_DISCOVERY {}", output);
}
