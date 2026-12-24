use super::*;
use memoweave_app_runtime::{
    desktop_migration::MigrationDesktop,
    desktop_root::startup,
    profile::{LocalProfile, ProfileError},
};
use memoweave_storage::ProfileKey;
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

const PUBLIC_WORK_SPEC: &str = include_str!(
    "../../../../evals/modules/AGT/evidence/work-validation/originals/settings-search.md"
);

fn desktop(
    root: Arc<DesktopRoot>,
    directory: &Path,
    runtime: &(PathBuf, PathBuf),
    choices: impl IntoIterator<Item = PathBuf>,
) -> MigrationDesktop {
    let arguments = vec![
        "--profile".to_owned(),
        directory.display().to_string(),
        "--embedding-runtime-root".to_owned(),
        runtime.0.display().to_string(),
        "--base-python".to_owned(),
        runtime.1.display().to_string(),
    ];
    let choices = Mutex::new(choices.into_iter().collect::<VecDeque<_>>());
    MigrationDesktop::new(
        root,
        directory.to_owned(),
        Some(runtime.clone()),
        Arc::new(move || startup(arguments.clone(), None)),
        Arc::new(move |_| Ok(Some(choices.lock().unwrap().pop_front().unwrap()))),
    )
}

fn ipc(root: &dyn DesktopCore, action: DesktopAction) -> Result<DesktopView, UiError> {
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

fn migration(
    root: &dyn DesktopCore,
    command: PrimaryMigrationCommand,
) -> Result<PrimaryMigrationView, UiError> {
    let DesktopView::PrimaryMigration { migration } =
        ipc(root, DesktopAction::PrimaryMigration { command })?
    else {
        panic!("expected a native migration receipt");
    };
    Ok(migration)
}

fn advance(root: &dyn DesktopCore, step: PrimaryExchangeStep) -> PrimaryMigrationView {
    migration(root, PrimaryMigrationCommand::Advance { step })
        .unwrap_or_else(|error| panic!("{step:?}: {error:?}"))
}

fn step(view: &PrimaryMigrationView, expected: PrimaryExchangeStep) {
    assert!(view.active);
    assert_eq!(
        view.progress.as_ref().map(|progress| progress.step),
        Some(expected)
    );
}

fn enable_memory(root: &DesktopRoot) {
    let expected_policy = root.profile().policy().cache_stamp().unwrap().epochs.policy;
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy,
        },
    )
    .unwrap();
}

fn anchor(root: &DesktopRoot) -> OwnedRetirementAnchor {
    let profile = root.profile();
    let key =
        ProfileKey::load_or_create_dpapi(profile.directory(), profile.identity().profile).unwrap();
    OwnedRetirementAnchor::for_profile(&key)
}

fn backup_with_source(root: &DesktopRoot) -> (DataManagedBackup, SourceRecord, i64) {
    enable_memory(root);
    let sources = seed(root);
    let evidence = source_fixture::source(&sources, PUBLIC_WORK_SPEC, 20, UseScope::LongTerm);
    let source = sources
        .current(&evidence.source, &UseScope::LongTerm)
        .unwrap();
    let now = chrono::Utc::now();
    let expiry = now + chrono::Duration::days(1);
    let policy = root.profile().policy();
    let mut snapshot = policy.snapshot().unwrap();
    snapshot.grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: [source.resource.clone()].into(),
        purposes: ["work_memory".into()].into(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: Some(expiry),
        revoked: false,
    });
    let epochs = policy
        .replace_grants(
            snapshot.epochs.policy,
            snapshot.grants,
            "settings-handoff-fixture",
        )
        .unwrap();
    root.profile()
        .retention()
        .register_batch(
            vec![
                RetentionRegistration {
                    key: text_retention_key(&source.source),
                    owner: "ING".into(),
                    class: RetentionClass::WorkText,
                    anchor_ms: now.timestamp_millis(),
                    explicit_until_ms: None,
                    sources: vec![source.source.clone()],
                    derived_keys: vec![],
                },
                RetentionRegistration {
                    key: binary_retention_key(&source.source),
                    owner: "ING".into(),
                    class: RetentionClass::FixedOriginal,
                    anchor_ms: now.timestamp_millis(),
                    explicit_until_ms: Some(expiry.timestamp_millis()),
                    sources: vec![source.source.clone()],
                    derived_keys: vec![],
                },
            ],
            epochs,
        )
        .unwrap();
    let DesktopView::DataPreview { preview } = ask(
        root,
        DesktopAction::PreviewManagedBackup {
            include_originals: true,
        },
    )
    .unwrap() else {
        panic!("expected managed backup preview");
    };
    let DesktopView::ManagedBackup { backup } = ask(
        root,
        DesktopAction::ApplyDataChange {
            token: preview.token,
        },
    )
    .unwrap() else {
        panic!("expected managed backup receipt");
    };
    assert_eq!((backup.source_count, backup.original_count), (1, 1));
    (backup, source, expiry.timestamp_millis())
}

fn send_file(from: &Path, to: &Path, name: &str) {
    fs::copy(from.join(name), to.join(name)).unwrap();
}

fn initial_transfer(from: &Path, to: &Path) {
    fs::create_dir_all(to.join("archive")).unwrap();
    send_file(from, to, "invitation.aead");
    for entry in fs::read_dir(from.join("archive")).unwrap() {
        let entry = entry.unwrap();
        assert!(entry.file_type().unwrap().is_file());
        fs::copy(entry.path(), to.join("archive").join(entry.file_name())).unwrap();
    }
}

#[test]
#[ignore = "uses the installed BGE AppContainer component and MEMOWEAVE_BASE_PYTHON"]
fn settings_moves_the_encrypted_backup_and_starts_the_receiving_desktop() {
    use PrimaryExchangeStep::*;
    use PrimaryMigrationCommand::*;
    let fixtures = tempfile::tempdir().unwrap();
    let old_profile = fixtures.path().join("old-profile");
    let new_profile = fixtures.path().join("new-profile");
    let other_profile = fixtures.path().join("other-profile");
    let from = fixtures.path().join("old-transfer");
    fs::create_dir(&from).unwrap();
    let runtime = migration_semantic::runtime();
    let old_root = DesktopRoot::open(&old_profile, None).unwrap();
    let old_device = old_root.profile().identity().device;
    let _old_anchor = anchor(&old_root);
    let (backup, source, expires_at) = backup_with_source(&old_root);
    let old = desktop(old_root, &old_profile, &runtime, [from.clone()]);

    assert!(matches!(
        LocalProfile::open(&old_profile),
        Err(ProfileError::AlreadyOpen)
    ));
    let denied = dispatch(
        &old,
        "other",
        "tauri://localhost",
        &IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::PrimaryMigration { command: Enter },
        },
    );
    assert!(denied.is_err());
    assert!(!migration(&old, Status).unwrap().active);
    let selection = migration(&old, Enter).unwrap();
    assert_eq!(selection.backups[0].backup_id, backup.backup_id);
    assert_eq!(
        ipc(&old, DesktopAction::GetDataSettings { after: None })
            .unwrap_err()
            .code,
        "migration_mode_required"
    );
    let invitation = migration(
        &old,
        Create {
            backup_id: backup.backup_id,
        },
    )
    .unwrap();
    step(&invitation, WaitingForRequest);
    let code = invitation.code.unwrap();
    assert!(!format!("{code:?}").contains(&code.0));
    assert!(migration(&old, Status).unwrap().code.is_none());
    let folder_name = invitation.folder_name.unwrap();
    let old_folder = from.join(&folder_name);
    let new_folder = fixtures.path().join("new-transfer").join(&folder_name);
    initial_transfer(&old_folder, &new_folder);

    let new_root = DesktopRoot::open(&new_profile, None).unwrap();
    enable_memory(&new_root);
    let new_device = new_root.profile().identity().device;
    let _new_anchor = anchor(&new_root);
    assert!(
        !new_root
            .profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .any(|grant| grant.resources.contains(&source.resource))
    );
    let new = desktop(
        new_root,
        &new_profile,
        &runtime,
        [new_folder.clone(), new_folder.clone()],
    );
    migration(&new, Enter).unwrap();
    assert_eq!(
        migration(
            &new,
            Open {
                code: PrimaryTransferCode("invalid-secret".into())
            }
        )
        .unwrap_err()
        .code,
        "migration_exchange_invalid"
    );
    step(
        &migration(&new, Open { code: code.clone() }).unwrap(),
        RequestControls,
    );
    step(&advance(&new, RequestControls), WaitingForControls);
    drop(new);
    let new = desktop(
        DesktopRoot::open(&new_profile, None).unwrap(),
        &new_profile,
        &runtime,
        [new_folder.clone()],
    );
    migration(&new, Enter).unwrap();
    step(
        &migration(&new, Open { code: code.clone() }).unwrap(),
        WaitingForControls,
    );

    send_file(&new_folder, &old_folder, "receiver-request.aead");
    let other = desktop(
        DesktopRoot::open(&other_profile, None).unwrap(),
        &other_profile,
        &runtime,
        [new_folder.clone()],
    );
    migration(&other, Enter).unwrap();
    assert_eq!(
        migration(&other, Open { code }).unwrap_err().code,
        "migration_step_changed"
    );
    step(&migration(&old, Status).unwrap(), WriteControls);
    step(&advance(&old, WriteControls), WaitingForStopRequest);
    for name in [
        "current-deletions.aead",
        "current-source-rules.aead",
        "signed-controls.aead",
    ] {
        send_file(&old_folder, &new_folder, name);
    }
    step(&migration(&new, Status).unwrap(), ConfirmReceiver);
    let rules = new_folder.join("current-source-rules.aead");
    fs::write(&rules, b"not an authenticated control document").unwrap();
    assert_eq!(
        migration(
            &new,
            Advance {
                step: ConfirmReceiver
            }
        )
        .unwrap_err()
        .code,
        "migration_exchange_invalid"
    );
    assert!(!new_folder.join("stop-request.aead").exists());
    send_file(&old_folder, &new_folder, "current-source-rules.aead");
    step(&advance(&new, ConfirmReceiver), WaitingForReceipt);
    fs::remove_file(&rules).unwrap();
    let before_stop = LocalProfile::open(&new_profile).unwrap();
    assert!(
        !before_stop
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .iter()
            .any(|grant| grant.resources.contains(&source.resource))
    );
    drop(before_stop);
    assert_eq!(
        migration(
            &new,
            Advance {
                step: PublishReceiver
            }
        )
        .unwrap_err()
        .code,
        "migration_step_changed"
    );

    send_file(&new_folder, &old_folder, "stop-request.aead");
    let pending = migration(&old, Status).unwrap();
    step(&pending, StopSource);
    let pending = pending.progress.unwrap();
    assert_eq!(
        (pending.source, pending.destination),
        (old_device, Some(new_device))
    );
    assert_eq!(
        LocalProfile::open(&old_profile).unwrap().identity().device,
        old_device
    );
    step(&advance(&old, StopSource), SourceStopped);
    assert!(matches!(
        LocalProfile::open(&old_profile),
        Err(ProfileError::PrimaryRetired)
    ));
    send_file(&old_folder, &new_folder, "stop-receipt.aead");
    step(&migration(&new, Status).unwrap(), PrepareReceiver);
    let prepared = advance(&new, PrepareReceiver);
    step(&prepared, PublishReceiver);
    assert_eq!(prepared.progress.unwrap().prepared_sources, Some(1));
    step(&advance(&new, PrepareReceiver), PublishReceiver);
    step(&advance(&new, PublishReceiver), ReceiverPublished);
    assert!(!migration(&new, Leave).unwrap().active);
    let DesktopView::Status { status } = ipc(&new, DesktopAction::GetStatus {}).unwrap() else {
        panic!("expected receiving desktop status");
    };
    assert!(status.core_ready && status.memory_ready, "{status:?}");
    let DesktopView::DataSettings { settings } =
        ipc(&new, DesktopAction::GetDataSettings { after: None }).unwrap()
    else {
        panic!("expected the receiving data settings");
    };
    assert_eq!(settings.source_count, 1);
    assert_eq!(settings.sources[0].source, source.source);
    assert!(!migration(&old, Leave).unwrap().active);
    let DesktopView::Status { status } = ipc(&old, DesktopAction::GetStatus {}).unwrap() else {
        panic!("expected retired desktop status");
    };
    assert!(!status.core_ready && status.detail.contains("已停止写入"));

    drop(new);
    let cold = LocalProfile::open(&new_profile).unwrap();
    assert_eq!(cold.identity().device, new_device);
    let restored = SourceStore::recovery_records(
        &cold.storage().read_view(),
        std::slice::from_ref(&source.source),
    )
    .unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].0.revision, source.revision);
    assert_eq!(restored[0].0.content_sha256, source.content_sha256);
    let grants = cold.policy().snapshot().unwrap().grants;
    let grant = grants
        .iter()
        .find(|grant| grant.resources.contains(&source.resource))
        .unwrap();
    assert!(grant.external_providers.is_empty());
    assert_eq!(grant.expires_at.unwrap().timestamp_millis(), expires_at);
    println!(
        "SETTINGS_HANDOFF independent_profiles=3 transfer_folders=2 encrypted_originals=1 approved_sources=1 wrong_code_rejected=true wrong_receiver_rejected=true corrupt_controls_rejected=true resumed_from_saved_controls=true permission_added_after_signed_stop=true prepared_retry=true old_stopped_only_after_confirmation=true normal_receiver_ready=true same_revision_source=true local_grant_keeps_old_expiry=true"
    );
}
