#![cfg(windows)]
//! Public Root IPC and protected policy, without device/model substitutes.
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use std::sync::Arc;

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
fn state(root: &DesktopRoot) -> CaptureControlStatus {
    let DesktopView::CaptureControl { control } =
        ask(root, DesktopAction::GetCaptureControl {}).unwrap()
    else {
        panic!("capture control")
    };
    control
}
#[test]
fn public_capture_pause_keeps_processing_open_no_source_opens_and_no_grant_is_added() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let grants = serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap();
    ask(&root, DesktopAction::PauseAllCapture {}).unwrap();
    let paused = state(&root);
    assert!(paused.paused && paused.local_confirmed);
    assert!(paused.endpoints.iter().all(|e| !e.included));
    let phone = paused
        .endpoints
        .iter()
        .find(|e| e.id == "phone-capture")
        .unwrap();
    assert!(phone.input_stopped.is_none() && phone.cleanup_finished.is_none());
    root.work_registry()
        .execute(UseScope::LongTerm, Arc::new(|| true), |permit| {
            assert!(permit.is_live())
        })
        .unwrap();
    for action in [
        DesktopAction::StartAudioInput {
            selection: RunId::new(),
            expected_policy: 1,
        },
        DesktopAction::StartScreenWindow {
            selection: RunId::new(),
            expected_policy: 1,
        },
    ] {
        assert_eq!(ask(&root, action).unwrap_err().code, "capture_paused")
    }
    assert_eq!(
        ask(
            &root,
            DesktopAction::ResumePausedCapture {
                expected_version: 0
            }
        )
        .unwrap_err()
        .code,
        "invalid_request"
    );
    ask(
        &root,
        DesktopAction::ResumePausedCapture {
            expected_version: paused.version,
        },
    )
    .unwrap();
    assert!(!state(&root).paused);
    assert!(
        matches!(ask(&root,DesktopAction::GetAudioCaptureStatus{}).unwrap(),DesktopView::AudioCaptureStatus{inputs,..}if inputs.is_empty())
    );
    assert!(matches!(
        ask(&root, DesktopAction::GetScreenCaptureStatus {}).unwrap(),
        DesktopView::ScreenCaptureStatus { input: None, .. }
    ));
    assert_eq!(
        serde_json::to_value(root.profile().policy().snapshot().unwrap().grants).unwrap(),
        grants
    );
}
#[test]
fn public_capture_old_resume_is_rejected_and_emergency_keeps_processing_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    ask(&root, DesktopAction::PauseAllCapture {}).unwrap();
    let first = state(&root);
    ask(&root, DesktopAction::PauseAllCapture {}).unwrap();
    assert_eq!(state(&root).version, first.version);
    ask(
        &root,
        DesktopAction::ResumePausedCapture {
            expected_version: first.version,
        },
    )
    .unwrap();
    ask(&root, DesktopAction::PauseAllCapture {}).unwrap();
    let latest = state(&root);
    assert!(latest.version > first.version && latest.snapshot_revision > first.snapshot_revision);
    assert_eq!(
        ask(
            &root,
            DesktopAction::ResumePausedCapture {
                expected_version: first.version
            }
        )
        .unwrap_err()
        .code,
        "capture_state_changed"
    );
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    assert!(state(&root).blocked_by_emergency);
    assert!(
        ask(
            &root,
            DesktopAction::ResumePausedCapture {
                expected_version: latest.version
            }
        )
        .is_err()
    );
    assert!(
        root.work_registry()
            .execute(UseScope::LongTerm, Arc::new(|| true), |_| ())
            .is_err()
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let stopped = loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global")
        };
        if control.local_confirmed && control.persistence == "saved" {
            break control;
        }
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    ask(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: stopped.version,
        },
    )
    .unwrap();
    loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global")
        };
        if !control.blocked && control.persistence == "saved" {
            break;
        }
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        ask(
            &root,
            DesktopAction::ResumePausedCapture {
                expected_version: latest.version
            }
        )
        .unwrap_err()
        .code,
        "capture_state_changed"
    );
    let after = state(&root);
    assert!(!after.paused);
    assert!(after.endpoints.iter().all(|e| !e.included));
}
