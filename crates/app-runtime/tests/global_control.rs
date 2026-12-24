#![cfg(windows)]
//! Public default Root and protected profile integration. No device or model
//! substitute is presented as physical capture/inference quality.
use memoweave_app_runtime::{desktop_root::DesktopRoot, profile::LocalProfile, work_registry::*};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_policy::UseScope;
use std::{
    fs,
    path::Path,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}
fn control(root: &DesktopRoot) -> GlobalControlStatus {
    match ask(root, DesktopAction::GetGlobalControl {}).unwrap() {
        DesktopView::GlobalControl { control } => control,
        _ => panic!("control"),
    }
}
fn wait(
    root: &DesktopRoot,
    condition: impl Fn(&GlobalControlStatus) -> bool,
) -> GlobalControlStatus {
    let start = Instant::now();
    loop {
        let s = control(root);
        if condition(&s) {
            return s;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn open(path: &Path) -> Arc<DesktopRoot> {
    let start = Instant::now();
    loop {
        match DesktopRoot::open(path, None) {
            Ok(root) => return root,
            Err(e)
                if e.code == "profile_already_open" && start.elapsed() < Duration::from_secs(5) =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("{}", e.code),
        }
    }
}
fn grants(path: &Path) -> serde_json::Value {
    let p = LocalProfile::open(path).unwrap();
    serde_json::to_value(p.policy().snapshot().unwrap().grants).unwrap()
}

#[test]
fn public_default_root_persists_stop_and_keeps_remote_unknown_without_adding_grants() {
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("profile");
    let initial = grants(&profile);
    let root = open(&profile);
    let start = Instant::now();
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let response_ms = start.elapsed().as_millis();
    assert!(response_ms < 2000);
    let stopped = wait(&root, |s| s.local_confirmed && s.persistence == "saved");
    assert!(stopped.blocked);
    assert!(
        !stopped
            .endpoints
            .iter()
            .find(|e| e.id == "phone-capture")
            .unwrap()
            .confirmed
    );
    assert_eq!(
        ask(&root, DesktopAction::OpenBuiltinSession {})
            .unwrap_err()
            .code,
        "global_work_stopped"
    );
    assert!(matches!(
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap(),
        DesktopView::MemorySettings { .. }
    ));
    drop(root);
    let root = open(&profile);
    let restored = wait(&root, |s| s.local_confirmed && s.persistence == "saved");
    assert!(restored.blocked);
    assert!(restored.version > stopped.version);
    assert!(
        ask(
            &root,
            DesktopAction::ResumeGlobalWork {
                expected_version: stopped.version
            }
        )
        .is_err()
    );
    ask(
        &root,
        DesktopAction::ResumeGlobalWork {
            expected_version: restored.version,
        },
    )
    .unwrap();
    wait(&root, |s| !s.blocked && s.persistence == "saved");
    drop(root);
    let start = Instant::now();
    let after = loop {
        match LocalProfile::open(&profile) {
            Ok(p) => break p,
            Err(memoweave_app_runtime::profile::ProfileError::AlreadyOpen)
                if start.elapsed() < Duration::from_secs(5) =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("{e}"),
        }
    };
    assert_eq!(
        serde_json::to_value(after.policy().snapshot().unwrap().grants).unwrap(),
        initial
    );
    println!(
        "POL004_PUBLIC_ROOT response_ms={response_ms} cold_stop=true phone_confirmed=false grants_unchanged=true model_called=false"
    );
}

#[test]
fn independent_owned_processing_fault_does_not_reopen_admission_or_invent_an_agent_run() {
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let works = RootWorkRegistry::with_stop_signal(8, stop.clone()).unwrap();
    let (ready, started) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let w = works.clone();
    let thread = std::thread::spawn(move || {
        w.execute(UseScope::LongTerm, Arc::new(|| true), |permit| {
            ready.send(()).unwrap();
            blocked.recv().unwrap();
            assert!(!permit.is_live());
        })
    });
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    let start = Instant::now();
    works.suspend().unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(works.active_kind_count(WorkKind::Processing).unwrap(), 1);
    assert_eq!(works.active_kind_count(WorkKind::Agent).unwrap(), 0);
    assert!(works.resume().is_err());
    assert!(
        works
            .execute_agent(
                UseScope::RunOnly {
                    run_id: RunId::new()
                },
                Arc::new(|| true),
                |_| panic!("must not run")
            )
            .is_err()
    );
    release.send(()).unwrap();
    assert!(thread.join().unwrap().is_err());
    works.cancel_all_and_wait(Duration::ZERO).unwrap();
    assert!(works.is_draining().unwrap());
    works.resume().unwrap();
    assert!(
        works
            .execute(UseScope::LongTerm, Arc::new(|| true), |_| ())
            .is_ok()
    );
}

#[test]
fn invalid_legacy_stop_record_keeps_recovery_required_and_preserves_original_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("profile");
    let profile = LocalProfile::open(&folder).unwrap();
    profile
        .protected_document("global-control.aead", "root-global-control-v1")
        .unwrap()
        .write(b"{invalid_control}")
        .unwrap();
    drop(profile);
    let legacy = folder.join("global-control.aead");
    let original = fs::read(&legacy).unwrap();
    let root = open(&folder);
    let s = wait(&root, |s| s.local_confirmed);
    assert!(s.blocked && s.recovery_required);
    assert_eq!(s.persistence, "failed");
    assert_eq!(
        ask(&root, DesktopAction::OpenBuiltinSession {})
            .unwrap_err()
            .code,
        "global_work_stopped"
    );
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    assert_eq!(
        ask(
            &root,
            DesktopAction::ResumeGlobalWork {
                expected_version: s.version
            }
        )
        .unwrap_err()
        .code,
        "global_control_recovery_required"
    );
    assert_eq!(fs::read(legacy).unwrap(), original);
    assert_eq!(root.profile().policy().global_stop().unwrap(), None);
    println!(
        "POL_STOP_LEGACY_DAMAGED recovery_required=true repeated_stop_did_not_rewrite=true resume_denied=true"
    );
}

#[test]
fn cold_stop_uses_current_authority_after_legacy_record_rollback_or_loss() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("profile");
    let profile = LocalProfile::open(&folder).unwrap();
    let legacy = folder.join("global-control.aead");
    profile
        .protected_document("global-control.aead", "root-global-control-v1")
        .unwrap()
        .write(br#"{"version":12,"blocked":false}"#)
        .unwrap();
    drop(profile);
    let old_record = fs::read(&legacy).unwrap();
    let root = open(&folder);
    let initial = control(&root);
    assert!(!initial.blocked && initial.version == 12 && !initial.recovery_required);
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let stopped = wait(&root, |s| s.persistence == "saved" && s.local_confirmed);
    assert!(stopped.blocked && stopped.version > initial.version);
    drop(root);
    assert_eq!(fs::read(&legacy).unwrap(), old_record);

    let root = open(&folder);
    let restored = wait(&root, |s| s.persistence == "saved" && s.local_confirmed);
    assert!(restored.blocked && restored.version > stopped.version);
    drop(root);
    fs::remove_file(&legacy).unwrap();
    let root = open(&folder);
    let restored_without_legacy = wait(&root, |s| s.persistence == "saved" && s.local_confirmed);
    assert!(restored_without_legacy.blocked && restored_without_legacy.version > restored.version);
    assert!(!legacy.exists());
    assert_eq!(
        ask(&root, DesktopAction::OpenBuiltinSession {})
            .unwrap_err()
            .code,
        "global_work_stopped"
    );
    println!(
        "POL_STOP_ROOT_MIGRATION legacy_active_version={} first_stop_version={} older_legacy_reopened_stopped=true legacy_missing_reopened_stopped=true legacy_not_recreated=true",
        initial.version, stopped.version
    );
}

#[test]
fn cold_stop_reconciles_lagging_sql_projection_and_refuses_a_rolled_back_or_missing_intent() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("profile");
    let archive = temp.path().join("archive");
    fs::create_dir(&archive).unwrap();
    let root = open(&folder);
    let intent_file = folder.join("policy.aead");
    let previous_intent = fs::read(&intent_file).unwrap();
    let snapshot = root
        .profile()
        .storage()
        .create_snapshot(&archive, || Ok(()))
        .unwrap();
    root.profile().storage().verify_snapshot(&snapshot).unwrap();
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let saved = wait(&root, |s| s.persistence == "saved" && s.local_confirmed);
    let current_intent = fs::read(&intent_file).unwrap();
    drop(root);

    let isolated = temp.path().join("older-sql-projection");
    fs::create_dir(&isolated).unwrap();
    for name in [
        "profile-header.json",
        "profile-key.dpapi",
        "identity.aead",
        "profile-ready.aead",
    ] {
        fs::copy(folder.join(name), isolated.join(name)).unwrap();
    }
    fs::copy(snapshot.path, isolated.join("main.db")).unwrap();
    fs::write(isolated.join("policy.aead"), &current_intent).unwrap();
    let reopened = open(&isolated);
    let reconciled = wait(&reopened, |s| s.persistence == "saved" && s.local_confirmed);
    assert!(reconciled.blocked && reconciled.version > saved.version);
    drop(reopened);

    let refused = || {
        let host = memoweave_app_runtime::desktop_root::startup(
            ["--profile".to_owned(), folder.to_str().unwrap().to_owned()],
            None,
        );
        let request = |action| {
            dispatch(
                host.as_ref(),
                "main",
                "tauri://localhost",
                &IpcRequest {
                    schema_version: 1,
                    request_id: RunId::new(),
                    action,
                },
            )
        };
        let DesktopView::Status { status } = request(DesktopAction::GetStatus {}).unwrap() else {
            panic!("startup status required");
        };
        assert!(!status.core_ready && !status.memory_ready && status.sources.is_empty());
        assert_eq!(
            request(DesktopAction::GetGlobalControl {})
                .unwrap_err()
                .code,
            "profile_control_recovery_required"
        );
    };
    fs::write(&intent_file, &previous_intent).unwrap();
    refused();
    assert_eq!(fs::read(&intent_file).unwrap(), previous_intent);
    fs::remove_file(&intent_file).unwrap();
    refused();
    assert!(!intent_file.exists());
    fs::write(&intent_file, current_intent).unwrap();
    let current = open(&folder);
    assert!(wait(&current, |s| s.persistence == "saved" && s.local_confirmed).blocked);
    println!(
        "POL_STOP_PROJECTION verified_encrypted_snapshot=true lagging_sql_replayed_stopped=true stale_intent_denied=true missing_intent_denied=true authentic_pair_reopens_stopped=true"
    );
}

#[test]
fn emergency_stop_stays_closed_during_a_journal_write_failure_and_retries_the_same_intent() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("profile");
    let root = open(&directory);
    let journal = directory.join("policy.aead");
    let retained = temp.path().join("retained-policy.aead");
    fs::rename(&journal, &retained).unwrap();
    fs::create_dir(&journal).unwrap();

    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let failed = wait(&root, |s| s.persistence == "failed");
    assert!(failed.blocked && !failed.recovery_required);
    assert_eq!(
        ask(&root, DesktopAction::OpenBuiltinSession {})
            .unwrap_err()
            .code,
        "global_work_stopped"
    );
    assert!(
        ask(
            &root,
            DesktopAction::ResumeGlobalWork {
                expected_version: failed.version
            }
        )
        .is_err()
    );

    fs::remove_dir(&journal).unwrap();
    fs::rename(&retained, &journal).unwrap();
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let saved = wait(&root, |s| s.persistence == "saved" && s.local_confirmed);
    assert_eq!(saved.version, failed.version);
    assert!(saved.blocked);
    drop(root);
    let reopened = open(&directory);
    assert!(wait(&reopened, |s| s.persistence == "saved" && s.local_confirmed).blocked);
    println!(
        "POL_STOP_WRITE_FAILURE blocked_while_unsaved=true resume_denied=true retry_retained_same_version=true cold_reopen_stopped=true"
    );
}

#[test]
fn native_snapshot_revisions_fence_concurrent_stop_resume_reads() {
    let temp = tempfile::tempdir().unwrap();
    let root = open(&temp.path().join("profile"));
    let readers = (0..3)
        .map(|_| {
            let root = root.clone();
            std::thread::spawn(move || {
                (0..40)
                    .map(|_| {
                        let s = control(&root);
                        (s.snapshot_revision, s.version)
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    for _ in 0..5 {
        ask(&root, DesktopAction::EmergencyStop {}).unwrap();
        let stopped = wait(&root, |s| s.local_confirmed && s.persistence == "saved");
        ask(
            &root,
            DesktopAction::ResumeGlobalWork {
                expected_version: stopped.version,
            },
        )
        .unwrap();
        wait(&root, |s| !s.blocked && s.persistence == "saved");
    }
    let mut rows = readers
        .into_iter()
        .flat_map(|r| r.join().unwrap())
        .collect::<Vec<_>>();
    rows.sort_unstable();
    assert!(rows.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].1));
}
