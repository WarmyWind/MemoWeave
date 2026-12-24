//! Actual Root composition tests; no model/device substitutes and no hardware
//! quality claim. Physical pause/resume has a separate explicit ignored probe.
use super::*;
fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    memoweave_desktop::dispatch(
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
fn emergency_stop_does_not_wait_on_capture_command_and_capture_resume_cannot_clear_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    ask(&root, DesktopAction::PauseAllCapture {}).unwrap();
    let paused = state(&root);
    let guard = root.capture_commands.lock().unwrap();
    let start = std::time::Instant::now();
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    drop(guard);
    assert_eq!(
        ask(
            &root,
            DesktopAction::ResumePausedCapture {
                expected_version: paused.version
            }
        )
        .unwrap_err()
        .code,
        "capture_state_changed"
    );
    assert!(state(&root).blocked_by_emergency);
    assert!(!root.capture_admission.processing_allowed());
    assert!(!root.capture_admission.capture_allowed());
}

#[test]
fn pause_all_then_emergency_stop_then_resume_clears_pause_and_allows_proactive_audio() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();

    // Enable long-term work memory first.
    let initial_policy = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: initial_policy,
        },
    )
    .unwrap();

    // 1. Unified Pause Capture.
    ask(&root, DesktopAction::PauseAllCapture {}).unwrap();
    let paused = state(&root);
    assert!(paused.paused);
    assert!(!paused.phone_paired);
    assert!(root.capture_admission.capture_paused());
    let policy_now = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    assert_eq!(
        ask(
            &root,
            DesktopAction::SetProactiveAudio {
                enabled: true,
                preferred_label: None,
                expected_policy: policy_now,
            }
        )
        .unwrap_err()
        .code,
        "capture_paused"
    );

    // 2. Escalate to Emergency Stop while unified pause is active.
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let stopped = loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global control")
        };
        if control.local_confirmed && control.persistence == "saved" {
            break control;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(stopped.blocked);
    let during_stop = state(&root);
    assert!(during_stop.blocked_by_emergency);
    assert!(
        !during_stop.paused,
        "emergency stop must atomically clear unified pause"
    );
    assert!(!root.capture_admission.capture_paused());
    assert!(!root.capture_admission.capture_allowed());

    // 3. Resume background and new work.
    ask(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: stopped.version,
        },
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global control")
        };
        if !control.blocked && control.persistence == "saved" {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let recovered = state(&root);
    assert!(!recovered.blocked_by_emergency);
    assert!(!recovered.paused);
    assert!(!root.capture_admission.capture_paused());
    assert!(root.capture_admission.capture_allowed());

    // 4. Immediately enabling SetProactiveAudio(true) must succeed with ZERO capture_paused deadlock.
    let fresh_policy = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::AudioCaptureStatus {
        proactive_enabled, ..
    } = ask(
        &root,
        DesktopAction::SetProactiveAudio {
            enabled: true,
            preferred_label: None,
            expected_policy: fresh_policy,
        },
    )
    .expect("SetProactiveAudio(true) must not be deadlocked after pause -> emergency_stop -> resume")
    else {
        panic!("audio status")
    };
    assert!(proactive_enabled);
}

#[test]
fn armed_waiting_screen_reports_waiting_ack_and_supports_pause_and_emergency_stop() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();

    let screen_source = |root: &DesktopRoot| -> SourceStatus {
        let DesktopView::Status { status } = ask(root, DesktopAction::GetStatus {}).unwrap() else {
            panic!("status")
        };
        status
            .sources
            .into_iter()
            .find(|s| s.id == "screen")
            .unwrap()
    };

    assert_eq!(screen_source(&root).state, Readiness::NotReady);

    // 1. Arm Window OCR in waiting_window (background/occluded target window).
    root.screen
        .arm_waiting_window_for_test("ocr-live-test-8842.txt - Notepad");
    let armed = screen_source(&root);
    assert_eq!(armed.state, Readiness::WaitingAck);
    assert_eq!(armed.detail, "等待获准窗口回到前台且完整可见");

    // 2. Unified PauseAllCapture must enroll pc-screen and cleanly pause it.
    let DesktopView::CaptureControl { control: paused } =
        ask(&root, DesktopAction::PauseAllCapture {}).unwrap()
    else {
        panic!("capture control")
    };
    assert!(paused.paused);
    assert!(
        paused
            .endpoints
            .iter()
            .any(|e| e.id == "pc-screen" && e.included),
        "armed waiting_window screen must be included in PauseAllCapture"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let current = state(&root);
        if current.paused && current.local_confirmed {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(screen_source(&root).state, Readiness::Paused);

    // 3. Re-arm directly in waiting_window and verify EmergencyStop cleanly halts it.
    root.capture_admission.set_capture_paused(false);
    root.screen
        .arm_waiting_window_for_test("ocr-live-test-8842.txt - Notepad");
    assert_eq!(screen_source(&root).state, Readiness::WaitingAck);

    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let stopped = loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global control")
        };
        if control.local_confirmed && control.persistence == "saved" {
            break control;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert!(stopped.blocked);
    let after_stop = screen_source(&root);
    assert_eq!(after_stop.state, Readiness::NotReady);
    assert_eq!(after_stop.detail, "工作窗口感知已停止");

    // 4. Resume global work returns all sources cleanly to NotReady.
    ask(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: stopped.version,
        },
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let DesktopView::GlobalControl { control } =
            ask(&root, DesktopAction::GetGlobalControl {}).unwrap()
        else {
            panic!("global control")
        };
        if !control.blocked && control.persistence == "saved" {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let DesktopView::Status { status } = ask(&root, DesktopAction::GetStatus {}).unwrap() else {
        panic!("status")
    };
    assert!(!status.global_stopped);
    assert!(
        status
            .sources
            .iter()
            .all(|s| s.state == Readiness::NotReady),
        "expected all sources idle after stopping waiting window + resuming global work: {:?}",
        status.sources
    );
}

#[test]
fn proactive_audio_rejected_when_memory_disabled_and_never_reports_standby() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();

    // 1. Fresh profile has Working Memory OFF: enabling proactive audio must fail cleanly.
    let policy0 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let err = ask(
        &root,
        DesktopAction::SetProactiveAudio {
            enabled: true,
            preferred_label: None,
            expected_policy: policy0,
        },
    )
    .expect_err("SetProactiveAudio(true) must be rejected while Working Memory is OFF");
    assert_eq!(err.code, "memory_disabled");
    assert_eq!(err.message, "需先开启本机工作记忆，才能启用主动感知收音。");

    let DesktopView::AudioCaptureStatus {
        proactive_enabled,
        proactive_phase,
        ..
    } = ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("audio status");
    };
    assert!(
        !proactive_enabled,
        "rejected SetProactiveAudio(true) must never persist proactive_enabled=true"
    );
    assert_eq!(proactive_phase, "off");
    assert_ne!(proactive_phase, "standby");

    let DesktopView::Status { status } = ask(&root, DesktopAction::GetStatus {}).unwrap() else {
        panic!("status");
    };
    assert!(!status.memory_ready);
    let mic = status.sources.iter().find(|s| s.id == "microphone").unwrap();
    assert_eq!(mic.state, Readiness::NotReady);
    assert_eq!(mic.detail, "尚未选择音频输入");

    // 2. Enable Working Memory -> enable proactive audio -> disable Working Memory.
    let policy1 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy1,
        },
    )
    .unwrap();
    let policy2 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::AudioCaptureStatus {
        proactive_enabled: enabled_with_mem,
        ..
    } = ask(
        &root,
        DesktopAction::SetProactiveAudio {
            enabled: true,
            preferred_label: None,
            expected_policy: policy2,
        },
    )
    .unwrap()
    else {
        panic!("audio status");
    };
    assert!(enabled_with_mem);

    let policy3 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: policy3,
        },
    )
    .unwrap();

    let DesktopView::AudioCaptureStatus {
        proactive_enabled: enabled_after_disable,
        proactive_phase: phase_after_disable,
        ..
    } = ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("audio status");
    };
    assert!(
        !enabled_after_disable,
        "disabling Working Memory must disarm proactive audio"
    );
    assert_eq!(phase_after_disable, "off");
    assert_ne!(phase_after_disable, "standby");

    // 3. Re-enabling proactive audio while memory is off again must still be rejected.
    let policy4 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let err2 = ask(
        &root,
        DesktopAction::SetProactiveAudio {
            enabled: true,
            preferred_label: None,
            expected_policy: policy4,
        },
    )
    .expect_err("SetProactiveAudio(true) must stay rejected after disabling Working Memory");
    assert_eq!(err2.code, "memory_disabled");
}

#[test]
fn pause_all_then_disable_memory_then_reenable_memory_clears_pause_and_allows_proactive_audio() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let control_notifications = Arc::new(AtomicUsize::new(0));
    let notified = control_notifications.clone();
    root.native_control_state_changed(Arc::new(move || {
        notified.fetch_add(1, Ordering::AcqRel);
    }));

    // 1. Enable Working Memory and arm proactive audio.
    let policy0 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy0,
        },
    )
    .unwrap();
    let policy1 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::AudioCaptureStatus {
        proactive_enabled, ..
    } = ask(
        &root,
        DesktopAction::SetProactiveAudio {
            enabled: true,
            preferred_label: None,
            expected_policy: policy1,
        },
    )
    .unwrap()
    else {
        panic!("audio status")
    };
    assert!(proactive_enabled);

    // 2. Globally pause all capture.
    ask(&root, DesktopAction::PauseAllCapture {}).unwrap();
    let paused = state(&root);
    assert!(paused.paused);
    assert!(root.capture_admission.capture_paused());
    let policy_while_paused = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    assert_eq!(
        ask(
            &root,
            DesktopAction::SetProactiveAudio {
                enabled: true,
                preferred_label: None,
                expected_policy: policy_while_paused,
            }
        )
        .unwrap_err()
        .code,
        "capture_paused"
    );

    // 3. Disable Working Memory while globally paused: must disarm proactive audio,
    //    atomically clear capture_paused & CapturePause snapshot, and notify control listeners.
    let notifications_before = control_notifications.load(Ordering::Acquire);
    let policy2 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: false,
            expected_policy: policy2,
        },
    )
    .unwrap();

    assert!(
        control_notifications.load(Ordering::Acquire) > notifications_before,
        "disabling Working Memory must notify control state-change subscribers"
    );
    let after_disable = state(&root);
    assert!(
        !after_disable.paused,
        "disabling Working Memory must clear unified capture_paused lock"
    );
    assert!(!root.capture_admission.capture_paused());
    assert!(
        after_disable.version > paused.version,
        "clearing pause must bump capture_control version to invalidate stale resume"
    );
    assert!(
        after_disable
            .endpoints
            .iter()
            .all(|e| !e.included && e.error.is_none()),
        "stale pause endpoints/errors must be cleared: {:?}",
        after_disable.endpoints
    );
    assert_eq!(
        ask(
            &root,
            DesktopAction::ResumePausedCapture {
                expected_version: paused.version
            }
        )
        .unwrap_err()
        .code,
        "capture_state_changed"
    );
    let DesktopView::AudioCaptureStatus {
        proactive_enabled: enabled_after_disable,
        proactive_phase: phase_after_disable,
        ..
    } = ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("audio status")
    };
    assert!(!enabled_after_disable);
    assert_eq!(phase_after_disable, "off");

    // 4. Re-enable Working Memory -> immediately arm proactive audio with ZERO capture_paused error.
    let policy3 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: policy3,
        },
    )
    .unwrap();
    let after_reenable = state(&root);
    assert!(!after_reenable.paused);
    assert!(!root.capture_admission.capture_paused());
    assert!(root.capture_admission.capture_allowed());

    let policy4 = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::AudioCaptureStatus {
        proactive_enabled: rearmed,
        ..
    } = ask(
        &root,
        DesktopAction::SetProactiveAudio {
            enabled: true,
            preferred_label: None,
            expected_policy: policy4,
        },
    )
    .expect("SetProactiveAudio(true) must succeed with zero capture_paused error after pause -> memory off -> memory on")
    else {
        panic!("audio status")
    };
    assert!(rearmed);
}
