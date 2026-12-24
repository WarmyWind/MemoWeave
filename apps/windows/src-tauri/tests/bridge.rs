use memoweave_desktop::*;
use memoweave_domain::*;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
struct Counter(AtomicUsize);
impl DesktopCore for Counter {
    fn handle(&self, _: &IpcRequest) -> Result<DesktopView, UiError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(error("test_only", "测试端口"))
    }
}
fn req(action: DesktopAction) -> IpcRequest {
    IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    }
}
#[test]
fn unknown_commands_fields_and_remote_origins_never_reach_core() {
    let c = Counter(AtomicUsize::new(0));
    let request = req(DesktopAction::GetStatus {});
    for origin in [
        "https://evil.example/",
        "http://tauri.localhost.evil/",
        "file:///D:/secret.html",
        "http://localhost:1420",
        "http://user@tauri.localhost/",
        "http://tauri.localhost:8080/",
    ] {
        assert_eq!(
            dispatch(&c, "main", origin, &request).unwrap_err().code,
            "forbidden_origin"
        );
    }
    assert!(dispatch(&c, "other", "http://tauri.localhost/", &request).is_err());
    let mut bad = request.clone();
    bad.schema_version = 2;
    assert!(dispatch(&c, "main", "http://tauri.localhost/", &bad).is_err());
    for action in [
        json!({"kind":"shell","command":"whoami"}),
        json!({"kind":"get_status","path":"C:/Windows"}),
        json!({"kind":"read_file","path":"main.db"}),
    ] {
        assert!(
            serde_json::from_value::<IpcRequest>(
                json!({"schema_version":1,"request_id":RunId::new(),"action":action})
            )
            .is_err()
        );
    }
    assert_eq!(c.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        dispatch(&c, "main", "http://tauri.localhost/", &request)
            .unwrap_err()
            .code,
        "test_only"
    );
    assert_eq!(c.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        dispatch(
            &c,
            "main",
            "http://tauri.localhost/",
            &req(DesktopAction::PreviewHotwordCorrection {
                text: "a".repeat(8193),
                hotwords: None,
                hotword_use_kb_names: None,
                hotword_fuzzy_pinyin: None,
            })
        )
        .unwrap_err()
        .code,
        "invalid_request"
    );
    assert_eq!(c.0.load(Ordering::SeqCst), 1);
}
#[test]
fn bounded_messages_dates_and_strict_notification_links() {
    let c = Counter(AtomicUsize::new(0));
    for date in ["2026-02-30", "2026-1-1", "../../secret", "2026-11-14extra"] {
        assert!(
            dispatch(
                &c,
                "main",
                "http://tauri.localhost/",
                &req(DesktopAction::TimelinePage {
                    date: date.into(),
                    cursor: None
                })
            )
            .is_err()
        );
    }
    assert!(
        dispatch(
            &c,
            "main",
            "http://tauri.localhost/",
            &req(DesktopAction::ChatSend {
                text: "x".repeat(32769),
                event_refs: vec![]
            })
        )
        .is_err()
    );
    let id = EntityId::new();
    assert_eq!(
        parse_deep_link(&format!("memoweave://event/{id}")).unwrap(),
        id
    );
    for link in [
        format!("memoweave://event/{id}?path=C:/secret"),
        format!("https://event/{id}"),
        format!("memoweave://evil/{id}"),
        "memoweave://event/00000000-0000-0000-0000-000000000000".into(),
        format!("memoweave://event/{id}/extra"),
    ] {
        assert!(parse_deep_link(&link).is_err());
    }
    assert_eq!(c.0.load(Ordering::SeqCst), 0);
}
#[test]
fn native_default_adapter_cannot_claim_capture_or_agent_ready() {
    let target = EntityId::new();
    let c = DisconnectedCore::new(Some(target));
    let DesktopView::Status { status } = dispatch(
        &c,
        "main",
        "http://tauri.localhost/",
        &req(DesktopAction::GetStatus {}),
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(status.mode, AdapterMode::Disconnected);
    assert!(!status.core_ready && !status.chat_ready);
    assert_eq!(status.initial_event, Some(target));
    assert_eq!(status.sources.len(), 3);
    assert!(
        status
            .sources
            .iter()
            .all(|s| s.state == Readiness::NotReady)
    );
    assert!(
        dispatch(
            &c,
            "main",
            "http://tauri.localhost/",
            &req(DesktopAction::LocateEvent { event_id: target })
        )
        .is_err()
    );
    println!("UI_SHELL real_host_adapter=disconnected fabricated_active=0 navigation_entries=2");
}
#[test]
fn open_external_url_allows_only_clean_https_and_new_pi_actions_redact_secrets() {
    let c = Counter(AtomicUsize::new(0));
    for bad in [
        "http://example.com",
        "http://127.0.0.1:8080",
        "file:///C:/Windows/win.ini",
        "javascript:alert(1)",
        "https://user:pass@example.com/",
        "https://example.com/a\nb",
        "https://example.com:0/",
    ] {
        assert_eq!(
            dispatch(&c, "main", "http://tauri.localhost/", &req(DesktopAction::OpenExternalUrl { url: bad.into() }))
                .unwrap_err()
                .code,
            "invalid_url",
            "{bad}"
        );
    }
    assert!(valid_external_https_url("https://console.cloud.google.com/apis/credentials?project=demo"));
    assert_eq!(c.0.load(Ordering::SeqCst), 0);
    let start = DesktopAction::StartPiOauthLogin {
        provider: "google-ai-ultra".into(),
        options: memoweave_model_gateway::pi_oauth::PiOauthStartOptions {
            client_id: Some("cid".into()),
            client_secret: Some("super-secret-oauth-canary".into()),
            ..Default::default()
        },
    };
    assert!(!format!("{start:?}").contains("super-secret-oauth-canary"));
    let input = DesktopAction::SubmitPiOauthInput {
        session_id: "sess-1".into(),
        value: memoweave_model_gateway::pi_oauth::PiOauthInput("code-canary-999".into()),
    };
    assert!(!format!("{input:?}").contains("code-canary-999"));
}


#[test]
fn perception_actions_are_allowlisted_and_bounded() {
    let allowlist: serde_json::Value =
        serde_json::from_str(include_str!("../../../../specs/desktop-ui/ipc-allowlist.json"))
            .unwrap();
    let names: std::collections::BTreeSet<&str> = allowlist["requests"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    for expected in [
        "get_perception_policy",
        "save_perception_policy",
        "get_perception_status",
        "list_running_windows",
        "get_window_watch_presets",
        "snooze_perception_today",
        "clear_perception_snooze",
        "run_auto_archive_now",
        "read_event_keyframe",
        "analyze_event_image_now",
        "preview_hotword_correction",
    ] {
        assert!(names.contains(expected), "missing {expected} in ipc-allowlist.json");
    }
    let c = Counter(AtomicUsize::new(0));
    let mut bad = PerceptionPolicy::default();
    bad.auto_archive_after_days = 0;
    assert_eq!(
        dispatch(
            &c,
            "main",
            "http://tauri.localhost/",
            &req(DesktopAction::SavePerceptionPolicy {
                expected_revision: Some(0),
                policy: bad,
            })
        )
        .unwrap_err()
        .code,
        "invalid_request"
    );
    assert_eq!(c.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        dispatch(
            &c,
            "main",
            "http://tauri.localhost/",
            &req(DesktopAction::SavePerceptionPolicy {
                expected_revision: Some(0),
                policy: PerceptionPolicy::default(),
            })
        )
        .unwrap_err()
        .code,
        "test_only"
    );
    assert_eq!(c.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        dispatch(
            &c,
            "main",
            "http://tauri.localhost/",
            &req(DesktopAction::PreviewHotwordCorrection {
                text: "a".repeat(8193),
                hotwords: None,
                hotword_use_kb_names: None,
                hotword_fuzzy_pinyin: None,
            })
        )
        .unwrap_err()
        .code,
        "invalid_request"
    );
    assert_eq!(c.0.load(Ordering::SeqCst), 1);
}
