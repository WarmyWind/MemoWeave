//! Actual default Root, protected preference and owned threads. Blocking work
//! is an explicit software fault control, never a real model/device claim.
use super::*;
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
fn request(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}
fn state(root: &DesktopRoot) -> GlobalControlStatus {
    let DesktopView::GlobalControl { control } =
        request(root, DesktopAction::GetGlobalControl {}).unwrap()
    else {
        panic!("control")
    };
    control
}
fn wait(root: &DesktopRoot, check: impl Fn(&GlobalControlStatus) -> bool) -> GlobalControlStatus {
    let started = Instant::now();
    loop {
        let s = state(root);
        if check(&s) {
            return s;
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn actual_root_stop_is_durable_phone_unknown_and_resume_does_not_add_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("profile");
    let root = DesktopRoot::open(&folder, None).unwrap();
    let grants = serde_json::to_value(root.profile.policy().snapshot().unwrap().grants).unwrap();
    let started = Instant::now();
    request(&root, DesktopAction::EmergencyStop {}).unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    let stopped = wait(&root, |s| s.local_confirmed && s.persistence == "saved");
    assert!(stopped.blocked);
    assert!(!stopped.phone_paired);
    let DesktopView::Status { status } = request(&root, DesktopAction::GetStatus {}).unwrap() else {
        panic!("status")
    };
    assert!(status.global_stopped);
    assert!(
        !stopped
            .endpoints
            .iter()
            .find(|s| s.id == "phone-capture")
            .unwrap()
            .confirmed
    );
    assert_eq!(
        request(&root, DesktopAction::OpenBuiltinSession {})
            .unwrap_err()
            .code,
        "global_work_stopped"
    );
    assert_eq!(
        serde_json::to_value(root.profile.policy().snapshot().unwrap().grants).unwrap(),
        grants
    );
    drop(root);
    let opened = Instant::now();
    let root = loop {
        match DesktopRoot::open(&folder, None) {
            Ok(r) => break r,
            Err(e)
                if e.code == "profile_already_open"
                    && opened.elapsed() < Duration::from_secs(5) =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("{}", e.code),
        }
    };
    let restored = wait(&root, |s| s.local_confirmed && s.persistence == "saved");
    assert!(restored.blocked);
    assert!(
        request(
            &root,
            DesktopAction::ResumeGlobalWork {
                expected_version: stopped.version
            }
        )
        .is_err()
    );
    request(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: restored.version,
        },
    )
    .unwrap();
    wait(&root, |s| !s.blocked && s.persistence == "saved");
    assert!(!root.works.is_draining().unwrap());
    assert_eq!(
        serde_json::to_value(root.profile.policy().snapshot().unwrap().grants).unwrap(),
        grants
    );
}
#[test]
fn blocked_owned_work_is_unknown_without_delaying_stop_or_reopening_admission() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let (ready, started) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let works = root.works.clone();
    let worker = std::thread::spawn(move || {
        works.execute(UseScope::LongTerm, Arc::new(|| true), move |permit| {
            ready.send(()).unwrap();
            blocked.recv().unwrap();
            assert!(!permit.is_live());
        })
    });
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    let start = Instant::now();
    request(&root, DesktopAction::EmergencyStop {}).unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    let pending = state(&root);
    assert!(!pending.local_confirmed);
    assert!(
        !pending
            .endpoints
            .iter()
            .find(|e| e.id == "local-processing")
            .unwrap()
            .confirmed
    );
    assert!(
        request(
            &root,
            DesktopAction::ResumeGlobalWork {
                expected_version: pending.version
            }
        )
        .is_err()
    );
    assert!(
        root.works
            .execute(UseScope::LongTerm, Arc::new(|| true), |_| panic!(
                "must not start"
            ))
            .is_err()
    );
    release.send(()).unwrap();
    assert!(worker.join().unwrap().is_err());
    wait(&root, |s| s.local_confirmed && s.persistence == "saved");
    root.works.cancel_all_and_wait(Duration::ZERO).unwrap();
    assert!(root.works.is_draining().unwrap());
    let final_state = state(&root);
    request(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: final_state.version,
        },
    )
    .unwrap();
    wait(&root, |s| !s.blocked);
    assert!(
        root.works
            .execute(UseScope::LongTerm, Arc::new(|| true), |_| ())
            .is_ok()
    );
}

#[test]
fn stale_resume_after_reopening_cannot_suspend_live_admission() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    request(&root, DesktopAction::EmergencyStop {}).unwrap();
    let stopped = wait(&root, |s| s.local_confirmed && s.persistence == "saved");
    request(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: stopped.version,
        },
    )
    .unwrap();
    wait(&root, |s| !s.blocked && s.persistence == "saved");
    assert!(
        request(
            &root,
            DesktopAction::ResumeGlobalWork {
                expected_version: stopped.version
            }
        )
        .is_err()
    );
    assert!(!root.works.is_draining().unwrap());
    assert!(
        root.works
            .execute(UseScope::LongTerm, Arc::new(|| true), |_| ())
            .is_ok()
    );
}
