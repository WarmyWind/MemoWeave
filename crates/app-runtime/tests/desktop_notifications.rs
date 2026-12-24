#![cfg(windows)]
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_notifications::{Action, Category, Snapshot, State, Title};
use std::time::{Duration, Instant};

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
fn notices(root: &DesktopRoot) -> Snapshot {
    let DesktopView::Notifications { snapshot } =
        ask(root, DesktopAction::GetNotifications {}).unwrap()
    else {
        panic!("wrong view")
    };
    snapshot
}
fn until<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let began = Instant::now();
    loop {
        if let Some(value) = f() {
            return value;
        }
        assert!(
            began.elapsed() < Duration::from_secs(45),
            "actual notification did not settle"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
#[test]
fn actual_missing_pi_runtime_emits_a_settings_failure_without_granting_memory_or_capture() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    assert!(ask(&root, DesktopAction::OpenBuiltinSession {}).is_err());
    let snapshot = notices(&root);
    assert_eq!(snapshot.items.len(), 1);
    let n = &snapshot.items[0];
    assert_eq!(
        (n.category, n.title, n.state, n.action),
        (
            Category::System,
            Title::ModelUnavailable,
            State::Failed,
            Some(Action::OpenSettings)
        )
    );
    for _ in 0..30 {
        assert_eq!(notices(&root).revision, snapshot.revision);
    }
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
}

#[test]
fn direct_assignment_analysis_failure_is_not_reported_as_completed_memory_organization() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let source = SourceRef {
        device_id: root.profile().identity().device,
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let revision = RevisionRef {
        entity_id: EntityId::new(),
        revision_id: RevisionId::new(),
        number: 1,
    };
    let policy = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    assert!(
        ask(
            &root,
            DesktopAction::ProcessWorkSource {
                source,
                expected_revision: revision,
                expected_policy: policy
            }
        )
        .is_err()
    );
    let snapshot = notices(&root);
    let notice = snapshot
        .items
        .iter()
        .find(|n| n.title == Title::AnalyzingImports)
        .unwrap();
    assert_eq!(notice.state, State::Failed);
    assert_eq!(notice.action, Some(Action::OpenSettings));
    assert!(
        snapshot
            .items
            .iter()
            .all(|n| n.title != Title::OrganizingMemory)
    );
}

#[test]
fn actual_missing_model_install_is_reported_once_and_polling_does_not_reopen_dismissed_faults() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let missing = dir.path().join("private-path-canary-missing-model");
    assert!(
        root.configure_import_speech(&missing, dir.path().join("missing-python.exe"))
            .is_err()
    );
    let snapshot = until(|| {
        let snapshot = notices(&root);
        snapshot
            .items
            .iter()
            .any(|n| n.title == Title::ModelUnavailable && n.state == State::Failed)
            .then_some(snapshot)
    });
    assert_eq!(snapshot.items.len(), 1);
    assert_eq!(snapshot.items[0].action, Some(Action::OpenSettings));
    assert!(
        snapshot.items[0]
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("语音识别组件")),
        "expected specific component detail, got {:?}",
        snapshot.items[0].detail
    );
    assert!(
        !serde_json::to_string(&snapshot)
            .unwrap()
            .contains("private-path-canary")
    );
    ask(
        &root,
        DesktopAction::AcknowledgeNotification {
            id: snapshot.items[0].id,
            dismiss: true,
        },
    )
    .unwrap();
    let dismissed = notices(&root);
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(notices(&root).revision, dismissed.revision);
    assert!(notices(&root).items.is_empty());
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
#[ignore = "actual own silent process WASAPI -> ING/local VAD, content-free stream notices and native stop acknowledgement"]
fn actual_capture_stream_is_one_transcription_notice_and_terminates_after_native_stop() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap().into();
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    root.configure_import_speech(&workspace, python).unwrap();
    let policy = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy,
        },
    )
    .unwrap();
    let selection = root.stage_audio_process(std::process::id()).unwrap();
    let policy = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::StartAudioInput {
            selection: selection.id,
            expected_policy: policy,
        },
    )
    .unwrap();
    let running = until(|| {
        notices(&root)
            .items
            .into_iter()
            .find(|n| n.category == Category::Transcription && n.state == State::Running)
    });
    std::thread::sleep(Duration::from_millis(1200));
    let same = notices(&root);
    assert_eq!(
        same.items
            .iter()
            .filter(|n| n.category == Category::Transcription)
            .count(),
        1
    );
    assert_eq!(
        same.items
            .iter()
            .find(|n| n.id == running.id)
            .unwrap()
            .sequence,
        running.sequence
    );
    ask(
        &root,
        DesktopAction::StopAudioInput {
            input: AudioInputKind::Computer,
        },
    )
    .unwrap();
    until(|| {
        let DesktopView::AudioCaptureStatus { inputs, .. } =
            ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
        else {
            panic!("wrong view")
        };
        inputs
            .iter()
            .all(|i| i.input_stopped && !i.cleanup_pending)
            .then_some(())
    });
    let stopped = until(|| {
        notices(&root)
            .items
            .into_iter()
            .find(|n| n.id == running.id && n.state == State::Cancelled)
    });
    assert_eq!(stopped.attempt, 1);
    let path = workspace.join("artifacts/notifications");
    std::fs::create_dir_all(&path).unwrap();
    let binary = workspace
        .join(".local")
        .join(format!("notice-capture-{}", RunId::new()))
        .join("desktop-notifications.exe");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::copy(std::env::current_exe().unwrap(), &binary).unwrap();
    let digest = {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut file = std::fs::File::open(&binary).unwrap();
        let mut hash = Sha256::new();
        let mut buffer = vec![0u8; 65536];
        loop {
            let n = file.read(&mut buffer).unwrap();
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
        }
        format!("{:x}", hash.finalize())
    };
    std::fs::write(path.join("actual-capture.json"), serde_json::to_vec_pretty(&serde_json::json!({
        "actual_root":true,"actual_wasapi":true,"own_silent_process":true,"running":running,"stopped":stopped,
        "binary_file":binary.strip_prefix(&workspace).unwrap().to_string_lossy().replace('\\',"/"),"binary_sha256":digest,
        "natural_microphone_test":false,"asr_quality_claim":false,"MVP_complete":false
    })).unwrap()).unwrap();
}
