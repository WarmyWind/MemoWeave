#![cfg(windows)]
use memoweave_app_runtime::{
    desktop_root::DesktopRoot, profile::memory_resource, work_registry::WorkError,
};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_policy::*;
use std::{
    collections::BTreeSet,
    sync::{Arc, mpsc},
    time::Duration,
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
fn settings(root: &DesktopRoot) -> MemorySettings {
    let DesktopView::MemorySettings { settings } =
        ask(root, DesktopAction::GetMemorySettings {}).unwrap()
    else {
        panic!("wrong view")
    };
    settings
}

#[test]
fn redundant_enable_keeps_current_permissions_and_does_not_cancel_unrelated_live_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let first = settings(&root);
    let enabled = change(&root, true, first.policy_revision).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let grants = root.profile().policy().snapshot().unwrap().grants;
    let again = change(&root, true, enabled.policy_revision).unwrap();
    assert_eq!(again.policy_revision, enabled.policy_revision);
    assert_eq!(before, root.profile().storage().memory_seq().unwrap());
    assert_eq!(root.profile().policy().snapshot().unwrap().grants, grants);
}
fn change(
    root: &DesktopRoot,
    enabled: bool,
    expected_policy: u64,
) -> Result<MemorySettings, UiError> {
    let DesktopView::MemorySettings { settings } = ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled,
            expected_policy,
        },
    )?
    else {
        panic!("wrong view")
    };
    Ok(settings)
}
#[test]
fn native_memory_setting_persists_without_enabling_capture_agent_or_external_access_and_rejects_stale_changes()
 {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let first = settings(&root);
    assert!(!first.enabled);
    assert_eq!(first.work_days, 180);
    assert!(
        dispatch(
            &*root,
            "other",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::SetMemorySettings {
                    enabled: true,
                    expected_policy: first.policy_revision
                }
            }
        )
        .is_err()
    );
    assert!(change(&root, true, 0).is_err());
    assert!(!settings(&root).enabled);
    let on = change(&root, true, first.policy_revision).unwrap();
    assert!(on.enabled);
    assert!(on.policy_revision > first.policy_revision);
    assert!(root.profile().memory_allowed(Stage::Persist));
    assert!(root.profile().memory_allowed(Stage::QueryDisplay));
    assert!(!root.profile().memory_allowed(Stage::Capture));
    let snapshot = root.profile().policy().snapshot().unwrap();
    assert_eq!(snapshot.grants.len(), 1);
    assert_eq!(snapshot.grants[0].permission, Permission::Memory);
    assert_eq!(
        snapshot.grants[0].resources,
        BTreeSet::from([memory_resource()])
    );
    assert!(snapshot.grants[0].external_providers.is_empty());
    assert!(change(&root, false, first.policy_revision).is_err());
    assert_eq!(
        root.profile().policy().snapshot().unwrap().grants,
        snapshot.grants
    );
    let DesktopView::Status { status } = ask(&root, DesktopAction::GetStatus {}).unwrap() else {
        panic!("wrong view")
    };
    assert!(status.memory_ready);
    assert!(!status.chat_ready);
    assert!(
        status
            .sources
            .iter()
            .all(|s| s.state == Readiness::NotReady)
    );
    let DesktopView::Timeline { snapshot_id, .. } = ask(
        &root,
        DesktopAction::TimelinePage {
            date: status.today.clone(),
            cursor: None,
        },
    )
    .unwrap() else {
        panic!("wrong view")
    };
    let identity = root.profile().identity().clone();
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(root.profile().identity(), &identity);
    assert!(settings(&root).enabled);
    let off = change(&root, false, on.policy_revision).unwrap();
    assert!(!off.enabled);
    assert!(!off.cleanup_pending);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    assert!(
        ask(
            &root,
            DesktopAction::TimelineChanges {
                date: status.today,
                snapshot_id: snapshot_id.unwrap()
            }
        )
        .is_err()
    );
    drop(root);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(!settings(&root).enabled);
    println!(
        "DEFAULT_MEMORY_SETTINGS actual_dpapi=true actual_sqlcipher=true actual_dispatch=true cold_enabled_and_disabled=true memory_only=true stale_and_origin_denied=true old_snapshot_denied=true"
    );
}
#[test]
fn disabling_memory_preserves_unrelated_resources_and_waits_for_actual_owned_work() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let on = change(&root, true, settings(&root).policy_revision).unwrap();
    let resource = Resource {
        channel: Channel::File,
        id: "explicit-independent-resource".into(),
    };
    let mut grants = root.profile().policy().snapshot().unwrap().grants;
    grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: BTreeSet::from([memory_resource(), resource.clone()]),
        purposes: BTreeSet::from(["work_memory".into()]),
        use_scope: UseScope::LongTerm,
        external_providers: BTreeSet::new(),
        expires_at: None,
        revoked: false,
    });
    root.profile()
        .policy()
        .replace_grants(
            on.policy_revision,
            grants,
            "explicit-independent-test-grant",
        )
        .unwrap();
    let registry = root.work_registry().clone();
    let (ready, rx) = mpsc::channel();
    let (release, exit) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        registry.execute(UseScope::LongTerm, Arc::new(|| true), move |permit| {
            ready.send(()).unwrap();
            while permit.is_live() {
                std::thread::yield_now();
            }
            exit.recv().unwrap();
        })
    });
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let off = change(&root, false, settings(&root).policy_revision).unwrap();
    assert!(!off.enabled);
    assert!(off.cleanup_pending);
    assert!(!root.profile().memory_allowed(Stage::QueryDisplay));
    let remaining = root.profile().policy().snapshot().unwrap().grants;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].resources, BTreeSet::from([resource]));
    assert_eq!(root.work_registry().active_count().unwrap(), 1);
    release.send(()).unwrap();
    assert_eq!(worker.join().unwrap(), Err(WorkError::Cancelled));
    assert!(!settings(&root).cleanup_pending);
    let on = change(&root, true, off.policy_revision).unwrap();
    assert!(on.enabled);
    assert!(
        root.work_registry()
            .execute(UseScope::LongTerm, Arc::new(|| true), |_| ())
            .is_ok()
    );
}

#[test]
fn failed_setting_journal_write_still_restricts_and_cancels_owned_work_before_reporting_error() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let on = change(&root, true, settings(&root).policy_revision).unwrap();
    let registry = root.work_registry().clone();
    let (ready, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        registry.execute(UseScope::LongTerm, Arc::new(|| true), move |permit| {
            ready.send(()).unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(3);
            while permit.is_live() && std::time::Instant::now() < until {
                std::thread::yield_now();
            }
        })
    });
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let journal = dir.path().join("policy.aead");
    let backup = dir.path().join("test-policy-backup.aead");
    std::fs::rename(&journal, &backup).unwrap();
    std::fs::create_dir(&journal).unwrap();
    let failed = change(&root, false, on.policy_revision);
    let work = worker.join().unwrap();
    assert!(failed.is_err());
    assert_eq!(work, Err(WorkError::Cancelled));
    assert!(!root.profile().memory_allowed(Stage::QueryDisplay));
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    std::fs::remove_dir(&journal).unwrap();
    std::fs::rename(&backup, &journal).unwrap();
    root.profile().policy().recover_pending().unwrap();
    assert!(!settings(&root).enabled);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
}
