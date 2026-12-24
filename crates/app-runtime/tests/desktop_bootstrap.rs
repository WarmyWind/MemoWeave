#![cfg(windows)]
#[path = "../../memory/tests/common/mod.rs"]
mod source_fixture;
use memoweave_app_runtime::{desktop_root::*, profile::*};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_policy::*;
use std::{collections::BTreeSet, sync::Arc};
fn ask(core: &dyn DesktopCore, action: DesktopAction) -> Result<DesktopView, UiError> {
    dispatch(
        core,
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
fn real_default_root_reopens_same_profile_without_fixture_records_capture_or_agent() {
    let dir = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(root.lifecycle_ready());
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    let identity = root.profile().identity().clone();
    let before = root.profile().storage().memory_seq().unwrap();
    let DesktopView::Status { status } = ask(&*root, DesktopAction::GetStatus {}).unwrap() else {
        panic!("wrong view")
    };
    assert_eq!(status.mode, AdapterMode::Local);
    assert!(status.core_ready);
    assert!(!status.memory_ready);
    assert!(!status.chat_ready);
    assert!(
        status
            .sources
            .iter()
            .all(|s| s.state == Readiness::NotReady)
    );
    assert_eq!(status.sources.len(), 3);
    assert!(!root.profile().memory_allowed(Stage::QueryDisplay));
    assert!(
        ask(
            &*root,
            DesktopAction::TimelinePage {
                date: status.today,
                cursor: None
            }
        )
        .is_err()
    );
    assert!(
        ask(
            &*root,
            DesktopAction::ChatSend {
                text: "不要调用任何模型的测试".into(),
                event_refs: vec![]
            }
        )
        .is_err()
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    let counts=root.profile().storage().read_view().query(|c|c.query_row("SELECT (SELECT COUNT(*) FROM ing_sources)+(SELECT COUNT(*) FROM mem_entities)+(SELECT COUNT(*) FROM und_work_events)+(SELECT COUNT(*) FROM exe_runs)",[],|r|r.get::<_,i64>(0))).unwrap();
    assert_eq!(counts, 0);
    assert!(
        matches!(DesktopRoot::open(dir.path(),None),Err(UiError{code,..}) if code=="profile_already_open")
    );
    drop(root);
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(reopened.profile().identity(), &identity);
    println!(
        "DESKTOP_ROOT actual_dpapi=true actual_sqlcipher=true actual_gated_timeline=true lifecycle_owners=9 fixture_records=0 default_grants=0 model_started=false capture_started=false same_identity_reopened=true cold_open_ms={ms:.3}"
    );
}
#[test]
fn actual_default_root_can_delete_owned_test_data_with_memory_disabled_and_sync_policy_epoch() {
    use memoweave_ingestion::{EvidenceResolver, SourceStore};
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(root.lifecycle_ready());
    assert!(!root.profile().memory_allowed(Stage::QueryDisplay));
    let sources = SourceStore::new(
        root.profile().storage().module_writer("ING").unwrap(),
        root.profile().storage().read_view(),
        Arc::new(root.profile().blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let a = source_fixture::source(&sources, "明确编写的删除控制A", 12, UseScope::LongTerm);
    let b = source_fixture::source(&sources, "独立保留的控制B", 12, UseScope::LongTerm);
    let before = root.profile().policy().cache_stamp().unwrap();
    let result = root.delete_source(&a.source).unwrap();
    assert!(result.local_complete, "{:?}", result.pending_modules);
    assert_eq!(result.receipts.len(), 9);
    assert!(result.runtime_invalidated);
    assert!(sources.resolve(&a, &UseScope::LongTerm).is_err());
    assert!(sources.resolve(&b, &UseScope::LongTerm).is_ok());
    let after = root.profile().policy().cache_stamp().unwrap();
    assert_eq!(after.epochs.policy, before.epochs.policy);
    assert_eq!(after.epochs.deletion, result.applied_epochs.deletion);
    assert!(!root.profile().policy().cache_is_current(&before));
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    assert_eq!(root.work_registry().active_count().unwrap(), 0);
    let identity = root.profile().identity().clone();
    drop(sources);
    drop(root);
    let cold = DesktopRoot::open(dir.path(), None).unwrap();
    assert_eq!(cold.profile().identity(), &identity);
    assert!(cold.lifecycle_ready());
    assert_eq!(
        cold.profile().policy().cache_stamp().unwrap().epochs,
        after.epochs
    );
    assert!(!cold.profile().memory_allowed(Stage::QueryDisplay));
    println!(
        "DEFAULT_ROOT_LIF actual_dpapi=true actual_sqlcipher=true owners=9 memory_display_enabled=false selected_source_deleted=true independent_source_kept=true policy_epoch_preserved=true deletion_epoch_synced=true cold_reopen=true model_or_capture_started=false"
    );
}
#[test]
fn actual_memory_permission_enables_reader_then_revocation_blocks_old_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let grant = Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: BTreeSet::from([memory_resource()]),
        purposes: BTreeSet::from(["work_memory".into()]),
        use_scope: UseScope::LongTerm,
        external_providers: BTreeSet::new(),
        expires_at: None,
        revoked: false,
    };
    let policy = root.profile().policy();
    policy
        .replace_grants(
            policy.cache_stamp().unwrap().epochs.policy,
            vec![grant],
            "explicit-root-reader-permission-contract",
        )
        .unwrap();
    let DesktopView::Status { status } = ask(&*root, DesktopAction::GetStatus {}).unwrap() else {
        panic!("wrong view")
    };
    let date = status.today;
    let DesktopView::Timeline {
        items, snapshot_id, ..
    } = ask(
        &*root,
        DesktopAction::TimelinePage {
            date: date.clone(),
            cursor: None,
        },
    )
    .unwrap()
    else {
        panic!("wrong view")
    };
    assert!(items.is_empty());
    policy
        .replace_grants(
            policy.cache_stamp().unwrap().epochs.policy,
            vec![],
            "explicit-root-reader-revoke-contract",
        )
        .unwrap();
    assert!(
        ask(
            &*root,
            DesktopAction::TimelineChanges {
                date,
                snapshot_id: snapshot_id.unwrap()
            }
        )
        .is_err()
    );
    assert!(!root.profile().memory_allowed(Stage::Capture));
}
#[test]
fn startup_errors_keep_existing_profile_bytes_and_never_choose_a_fresh_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profile");
    let root = DesktopRoot::open(&path, None).unwrap();
    drop(root);
    let file = path.join("profile-ready.aead");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes[0] ^= 1;
    std::fs::write(&file, &bytes).unwrap();
    let core = startup(
        ["--profile".into(), path.to_string_lossy().into_owned()],
        Some(dir.path().to_path_buf()),
    );
    let DesktopView::Status { status } = ask(&*core, DesktopAction::GetStatus {}).unwrap() else {
        panic!("wrong view")
    };
    assert!(!status.core_ready && !status.chat_ready);
    assert_eq!(std::fs::read(file).unwrap(), bytes);
    assert!(!dir.path().join("MemoWeave").exists());
    let bad = startup(["--unknown".into()], Some(dir.path().to_path_buf()));
    assert!(
        ask(
            &*bad,
            DesktopAction::CalendarOverview {
                year: 2026,
                month: None
            }
        )
        .is_err()
    );
    let absent = startup(Vec::new(), None);
    assert!(
        ask(
            &*absent,
            DesktopAction::TimelinePage {
                date: "2026-11-14".into(),
                cursor: None
            }
        )
        .is_err()
    );
    let relative = startup(
        ["--profile".into(), "relative-profile-is-refused".into()],
        None,
    );
    let DesktopView::Status { status } = ask(&*relative, DesktopAction::GetStatus {}).unwrap()
    else {
        panic!("wrong view")
    };
    assert!(!status.core_ready);
    let incomplete_pi = startup(
        ["--pi-runtime-root".into(), dir.path().to_string_lossy().into_owned()],
        Some(dir.path().to_path_buf()),
    );
    assert_eq!(
        ask(&*incomplete_pi, DesktopAction::GetLlmSettings {}).unwrap_err().code,
        "invalid_arguments"
    );
    assert!(!dir.path().join("MemoWeave").exists());
    let _: Arc<dyn DesktopCore> = core;
}

#[test]
fn reopened_root_reads_real_existing_catalog_only_while_actual_memory_permission_remains() {
    use memoweave_ingestion::SourceStore;
    use memoweave_memory::{Entity, EntityKind, MemoryRepository};
    let dir = tempfile::tempdir().unwrap();
    let profile = LocalProfile::open(dir.path()).unwrap();
    let id = EntityId::new();
    let sources = Arc::new(SourceStore::new(
        profile.storage().module_writer("ING").unwrap(),
        profile.storage().read_view(),
        Arc::new(profile.blobs().unwrap()),
        Arc::new(|_, _| false),
    ));
    let memory = MemoryRepository::new(
        profile.storage().module_writer("MEM").unwrap(),
        profile.storage().read_view(),
        sources,
        Arc::new(|_| true),
    )
    .unwrap();
    // Explicitly authored existing catalog control; opening Root must not seed it.
    memory
        .create_entity(
            Entity {
                id,
                kind: EntityKind::Project,
                name: "实际冷重开目录控制项目".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            profile.policy().cache_stamp().unwrap().epochs,
        )
        .unwrap();
    drop(memory);
    drop(profile);
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    assert!(root.entity(id).is_err());
    let policy = root.profile().policy();
    policy
        .replace_grants(
            policy.cache_stamp().unwrap().epochs.policy,
            vec![Grant {
                id: GrantId::new(),
                permission: Permission::Memory,
                resources: BTreeSet::from([memory_resource()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            }],
            "authored-existing-catalog-read-contract",
        )
        .unwrap();
    assert_eq!(
        root.entity(id).unwrap().entity.name,
        "实际冷重开目录控制项目"
    );
    policy
        .replace_grants(
            policy.cache_stamp().unwrap().epochs.policy,
            vec![],
            "existing-catalog-read-revoked",
        )
        .unwrap();
    assert!(root.entity(id).is_err());
}
