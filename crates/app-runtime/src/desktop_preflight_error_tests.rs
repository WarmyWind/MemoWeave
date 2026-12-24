//! Real Root and pinned Pi SDK against controlled HTTP failures.
//! This is a diagnostic boundary check, not a model quality or login test.
use super::*;
use crate::native_import::SelectedImport;
use memoweave_ingestion::importers::ImportWorkerClient;
use memoweave_model_gateway::llm_settings::{CredentialChange, LlmChoice, LlmProvider, LlmRoute};
use std::{
    io::{ErrorKind, Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread::JoinHandle,
    time::Instant,
};

fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest { schema_version: 1, request_id: RunId::new(), action }).unwrap()
}

struct FailureServer {
    port: u16,
    stop: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
    thread: JoinHandle<()>,
}

fn failure_server(status: &'static str) -> FailureServer {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    server.set_nonblocking(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let requests = Arc::new(AtomicUsize::new(0));
    let finished = stop.clone();
    let count = requests.clone();
    let http = std::thread::spawn(move || {
        let started = Instant::now();
        while !finished.load(Ordering::Acquire) && started.elapsed().as_secs() < 40 {
            let Ok((mut client, _)) = server.accept() else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            };
            client.set_nonblocking(false).unwrap();
            client.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 8192];
            loop {
                let n = match client.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(error)
                        if bytes.is_empty()
                            && matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                    {
                        break;
                    }
                    Err(error) => panic!("reading controlled HTTP request: {error}"),
                };
                bytes.extend_from_slice(&buffer[..n]);
                assert!(bytes.len() <= 65536);
                if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length = headers.lines().find_map(|s| s.strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap())).unwrap_or(0);
                    if bytes.len() >= end + 4 + length { break; }
                }
            }
            if bytes.is_empty() {
                continue;
            }
            assert!(bytes.starts_with(b"POST "));
            count.fetch_add(1, Ordering::AcqRel);
            let body = r#"{"error":{"message":"PRIVATE-AUTH-DETAIL-SHOULD-NOT-APPEAR","type":"test_provider_error"}}"#;
            write!(client, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    FailureServer { port, stop, requests, thread: http }
}

fn configure_failing_model(root: &DesktopRoot, port: u16) {
    let DesktopView::LlmSettings { settings, .. } = ask(root, DesktopAction::GetLlmSettings {}) else { panic!("settings") };
    ask(root, DesktopAction::SaveLlmSettings { expected_revision: settings.revision, choice: LlmChoice {
        provider: LlmProvider::OpenaiCompatible, endpoint: format!("http://127.0.0.1:{port}/v1"),
        model: "explicit-http-error-control".into(), route: LlmRoute::Loopback,
        ..Default::default()
    }, credential: CredentialChange::Clear,
    secrets: None, });
}

#[test]
#[ignore = "pinned native Pi SDK and controlled loopback HTTP401; no external model or credentials"]
fn actual_preflight_http_failure_reaches_turn_without_a_malformed_response_label() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(&temp.path().join("profile"), None, None).unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe")).unwrap();
    let FailureServer { port, stop, requests, thread: http } = failure_server("401 Unauthorized");
    configure_failing_model(&root, port);
    let DesktopView::BuiltinSession { session } = ask(&root, DesktopAction::OpenBuiltinSession {}) else { panic!("session") };
    ask(&root, DesktopAction::SendBuiltinMessage { session: session.id, text: "Explicit software diagnostic: say hello; do not query memory or create a file.".into() });
    let started = Instant::now();
    let session = loop {
        let DesktopView::BuiltinSession { session: current } = ask(&root, DesktopAction::GetBuiltinSession { session: session.id }) else { panic!("session") };
        if !current.busy { break current; }
        assert!(started.elapsed().as_secs() < 35);
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    stop.store(true, Ordering::Release);
    http.join().unwrap();
    assert_eq!(requests.load(Ordering::Acquire), 1);
    let turn = session.turns.last().unwrap();
    assert_eq!(turn.state, "failed");
    assert!(matches!(turn.failure, Some(BuiltinRunFailure::AgentFailed)));
    let detail = turn.failure_detail.as_ref().unwrap();
    assert_eq!(detail.code, "http_error");
    assert_eq!(detail.http_status, Some(401));
    assert!(turn.answer.is_empty() && turn.steps.is_empty() && session.artifacts.is_empty());
    let raw = serde_json::to_string(&session).unwrap();
    assert!(!raw.contains("PRIVATE-AUTH-DETAIL"));
    let output = workspace.join("artifacts/desktop/preflight-error");
    std::fs::create_dir_all(&output).unwrap();
    std::fs::write(output.join("controlled-http401.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "actual_default_Root":true,"actual_pinned_Pi_SDK":true,"controlled_HTTP_error":401,"HTTP_requests":1,
        "model_or_login_quality_claim":false,"external_credentials_used":false,"main_tool_calls":0,"artifacts_created":0,
        "turn_failure":"agent_failed","failure_detail":detail,"private_error_body_released":false,"MVP_complete":false
    })).unwrap()).unwrap();
}

#[test]
#[ignore = "actual default Root, native document parsing, pinned Pi and controlled loopback provider responses"]
fn actual_assignment_analysis_reports_provider_failure_and_preserves_source() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let parser = Arc::new(ImportWorkerClient::open(&workspace, python).unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open_with_import_runtime(
        &temp.path().join("profile"),
        None,
        Some(parser),
    ).unwrap();
    root.configure_pi_connection_runtime(&workspace, &workspace.join(".tools/agent-node/node.exe"))
        .unwrap();
    let policy = || root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(&root, DesktopAction::SetMemorySettings { enabled: true, expected_policy: policy() });
    ask(&root, DesktopAction::SetOwnerProfile {
        display_name: "交办试验".into(), expected_revision: None, expected_policy: policy(),
    });
    let path = temp.path().join("public-work-control.txt");
    std::fs::write(&path, "请在 2027 年 4 月 9 日前准备桥梁预算核对稿。\n").unwrap();
    let selected = root.stage_selected_import(SelectedImport::open(&path).unwrap()).unwrap();
    let DesktopView::ImportAdopted { adoption } = ask(&root, DesktopAction::AdoptImportFile {
        id: selected.id, purpose: ImportUse::Background, expected_policy: policy(),
    }) else { panic!("native import did not return a receipt") };

    for (status, expected) in [
        ("401 Unauthorized", "work_model_authentication_required"),
        ("403 Forbidden", "work_model_authentication_required"),
        ("429 Too Many Requests", "work_model_rate_limited"),
        ("503 Service Unavailable", "work_model_connection_unavailable"),
        ("504 Gateway Timeout", "work_model_timed_out"),
        ("400 Bad Request", "work_model_inference_failed"),
    ] {
        let server = failure_server(status);
        configure_failing_model(&root, server.port);
        let failure = root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::ProcessWorkSource {
                source: adoption.source.clone(),
                expected_revision: adoption.revision.clone(),
                expected_policy: policy(),
            },
        }).unwrap_err();
        server.stop.store(true, Ordering::Release);
        server.thread.join().unwrap();
        assert_eq!(server.requests.load(Ordering::Acquire), 1, "{status}");
        println!("WORK_ANALYSIS_PROVIDER_FAILURE status={status} native_code={}", failure.code);
        assert_eq!(failure.code, expected, "{status}");
        assert!(!format!("{failure:?}").contains("PRIVATE-AUTH-DETAIL"));
        assert_eq!(root.imported_source(&adoption.source).unwrap().0.revision, adoption.revision);
        assert!(root.modules.tasks.candidates_for_source(&UseScope::LongTerm, &adoption.source).unwrap().is_empty());
    }
}
