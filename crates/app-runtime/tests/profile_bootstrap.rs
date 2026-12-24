#![cfg(windows)]
//! Actual DPAPI, SQLCipher, exclusive Windows file handles and process death.
use memoweave_app_runtime::profile::*;
use memoweave_domain::*;
use memoweave_lifecycle::retention::*;
use memoweave_policy::*;
use std::{collections::BTreeSet, path::PathBuf};

#[test]
fn real_profile_cold_reopen_preserves_random_identity_and_does_not_grant_memory_or_capture() {
    let dir = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let profile = LocalProfile::open(dir.path()).unwrap();
    let first_ms = started.elapsed().as_secs_f64() * 1000.;
    let identity = profile.identity().clone();
    assert!(!profile.storage().cipher_version().unwrap().is_empty());
    assert!(profile.policy().snapshot().unwrap().grants.is_empty());
    for stage in [
        Stage::Capture,
        Stage::Persist,
        Stage::Parse,
        Stage::QueryDisplay,
        Stage::ExternalExecute,
    ] {
        assert!(!profile.memory_allowed(stage));
    }
    assert_eq!(profile.retention().policy().unwrap().work_days, 180);
    assert_eq!(
        profile
            .storage()
            .read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM mem_entities", [], |r| r
                    .get::<_, i64>(0))
            )
            .unwrap(),
        0
    );
    let bytes = std::fs::read(dir.path().join("main.db")).unwrap();
    assert!(!bytes.starts_with(b"SQLite format 3"));
    assert!(matches!(
        LocalProfile::open(dir.path()),
        Err(ProfileError::AlreadyOpen)
    ));
    for name in [
        "identity.aead",
        "IDENTITY.AEAD",
        "profile-key.dpapi",
        "../outside.aead",
        "main.db",
        "policy.aead",
        "IDENTITY.AEAD.",
        "NUL.aead",
        "COM1.aead",
    ] {
        assert!(profile.protected_document(name, "test").is_err());
    }
    let document = profile
        .protected_document("root-public-test.aead", "owned-test")
        .unwrap();
    document
        .write(b"Public profile test, no captured work.")
        .unwrap();
    drop(document);
    drop(profile);
    let reopened = LocalProfile::open(dir.path()).unwrap();
    assert_eq!(reopened.identity(), &identity);
    assert_eq!(
        reopened
            .protected_document("root-public-test.aead", "owned-test")
            .unwrap()
            .read()
            .unwrap()
            .unwrap(),
        b"Public profile test, no captured work."
    );
    let other = tempfile::tempdir().unwrap();
    let second = LocalProfile::open(other.path()).unwrap();
    assert_ne!(second.identity(), &identity);
    assert_ne!(
        std::fs::read(dir.path().join("profile-key.dpapi")).unwrap(),
        std::fs::read(other.path().join("profile-key.dpapi")).unwrap()
    );
    println!(
        "ROOT_PROFILE actual_dpapi=true actual_sqlcipher=true cold_reopen_same_identity=true two_random_profiles=true business_entities=0 permissions_default_denied=true exclusive_lock=true open_ms={first_ms:.3}"
    );
}

#[test]
fn missing_identity_key_or_header_never_reinitializes_an_existing_profile() {
    for name in [
        "identity.aead",
        "profile-key.dpapi",
        "profile-header.json",
        "main.db",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let identity = profile.identity().clone();
        drop(profile);
        let path = dir.path().join(name);
        let bytes = std::fs::read(&path).unwrap();
        let database = std::fs::read(dir.path().join("main.db")).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            LocalProfile::open(dir.path()),
            Err(ProfileError::Incomplete)
        ));
        assert!(
            !path.exists(),
            "missing profile component was silently regenerated"
        );
        if name != "main.db" {
            assert_eq!(std::fs::read(dir.path().join("main.db")).unwrap(), database);
        }
        std::fs::write(path, bytes).unwrap();
        assert_eq!(
            LocalProfile::open(dir.path()).unwrap().identity(),
            &identity
        );
    }
    println!(
        "ROOT_PROFILE_MISSING cases=4 no_new_key=true no_new_identity=true no_database_overwrite=true restored_original_files_reopen=true"
    );
}

#[test]
fn corrupted_key_or_identity_authentication_fails_without_rewriting_bytes() {
    for name in ["identity.aead", "profile-key.dpapi", "profile-ready.aead"] {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let identity = profile.identity().clone();
        drop(profile);
        let path = dir.path().join(name);
        let original = std::fs::read(&path).unwrap();
        let mut changed = original.clone();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        std::fs::write(&path, &changed).unwrap();
        assert!(matches!(
            LocalProfile::open(dir.path()),
            Err(ProfileError::Authentication)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), changed);
        std::fs::write(path, original).unwrap();
        assert_eq!(
            LocalProfile::open(dir.path()).unwrap().identity(),
            &identity
        );
    }
    println!(
        "ROOT_PROFILE_AUTH actual_dpapi_tamper_denied=true actual_aead_tamper_denied=true no_auto_repair=true"
    );
}

#[test]
fn retention_registration_requires_actual_current_memory_permission() {
    let dir = tempfile::tempdir().unwrap();
    let profile = LocalProfile::open(dir.path()).unwrap();
    let registration = RetentionRegistration {
        key: "public-profile-registration-probe".into(),
        owner: "ING".into(),
        class: RetentionClass::WorkText,
        anchor_ms: chrono::Utc::now().timestamp_millis(),
        explicit_until_ms: None,
        sources: vec![SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        }],
        derived_keys: vec![],
    };
    let epoch = profile.policy().cache_stamp().unwrap().epochs;
    assert!(
        profile
            .retention()
            .register(registration.clone(), epoch.clone())
            .is_err()
    );
    profile
        .policy()
        .replace_grants(
            epoch.policy,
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
            "explicit-public-profile-memory-test",
        )
        .unwrap();
    let epoch = profile.policy().cache_stamp().unwrap().epochs;
    assert!(profile.memory_allowed(Stage::Persist));
    assert!(!profile.memory_allowed(Stage::Capture));
    assert!(!profile.memory_allowed(Stage::ExternalExecute));
    profile
        .retention()
        .register(registration.clone(), epoch.clone())
        .unwrap();
    profile
        .policy()
        .replace_grants(epoch.policy, vec![], "explicit-public-profile-revoke")
        .unwrap();
    let epoch = profile.policy().cache_stamp().unwrap().epochs;
    assert!(!profile.memory_allowed(Stage::QueryDisplay));
    assert!(profile.retention().register(registration, epoch).is_err());
    println!(
        "ROOT_PROFILE_POLICY actual_policy_gate=true no_fixture_allow=true memory_not_capture_or_execution=true revocation_denies_registration=true"
    );
}

#[test]
fn unfinished_owned_bootstrap_header_is_recovered_but_network_profiles_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::new_v4();
    std::fs::write(
        dir.path().join("profile-header.pending"),
        serde_json::to_vec(&serde_json::json!({"schema_version":1,"profile":id})).unwrap(),
    )
    .unwrap();
    let profile = LocalProfile::open(dir.path()).unwrap();
    assert_eq!(profile.identity().profile, id);
    assert!(!dir.path().join("profile-header.pending").exists());
    for path in [
        PathBuf::from("relative-profile"),
        PathBuf::from(r"\\uncontacted.invalid\share\profile"),
        PathBuf::from(r"\\?\UNC\uncontacted.invalid\share\profile"),
    ] {
        assert!(matches!(
            LocalProfile::open(&path),
            Err(ProfileError::InvalidPath)
        ));
    }
    println!(
        "ROOT_PROFILE_BOOTSTRAP owned_pending_uuid_recovered=true relative_and_unc_rejected_before_io=true"
    );
}

#[test]
fn unrelated_files_and_orphaned_data_are_not_adopted_as_a_new_profile() {
    for name in ["unrelated-work.txt", "policy.aead"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, b"Public authored orphan sentinel").unwrap();
        assert!(matches!(
            LocalProfile::open(dir.path()),
            Err(ProfileError::Incomplete)
        ));
        assert_eq!(
            std::fs::read(path).unwrap(),
            b"Public authored orphan sentinel"
        );
        assert!(!dir.path().join("profile-header.json").exists());
        assert!(!dir.path().join("profile-key.dpapi").exists());
        assert!(!dir.path().join("main.db").exists());
    }
    println!(
        "ROOT_PROFILE_ORPHAN cases=2 existing_bytes_untouched=true no_new_profile_or_key=true"
    );
}
#[test]
fn profile_child_abrupt_exit() {
    let Some(directory) = std::env::var_os("MEMOWEAVE_PROFILE_BOOT_TEST_ROOT") else {
        return;
    };
    let directory = PathBuf::from(directory);
    assert_eq!(
        std::fs::read(directory.join("parent-owned-profile-test.marker")).unwrap(),
        b"PUBLIC_ROOT_PROFILE_TEST_V1"
    );
    let profile = LocalProfile::open(&directory.join("profile")).unwrap();
    std::fs::write(
        directory.join("child-identity.json"),
        serde_json::to_vec(profile.identity()).unwrap(),
    )
    .unwrap();
    std::process::exit(73);
}
#[test]
fn actual_process_death_releases_profile_lock_and_preserves_dpapi_identity() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("parent-owned-profile-test.marker"),
        b"PUBLIC_ROOT_PROFILE_TEST_V1",
    )
    .unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "profile_child_abrupt_exit", "--nocapture"])
        .env("MEMOWEAVE_PROFILE_BOOT_TEST_ROOT", dir.path())
        .output()
        .unwrap()
        .status;
    assert_eq!(status.code(), Some(73));
    let identity: ProfileIdentity =
        serde_json::from_slice(&std::fs::read(dir.path().join("child-identity.json")).unwrap())
            .unwrap();
    assert_eq!(
        LocalProfile::open(&dir.path().join("profile"))
            .unwrap()
            .identity(),
        &identity
    );
    println!(
        "ROOT_PROFILE_CRASH actual_child_exit=73 os_lock_released=true original_dpapi_identity_reopened=true"
    );
}

#[test]
#[ignore = "child of the native duplicate profile process test"]
fn copied_profile_open_child() {
    use memoweave_app_runtime::profile::migration::{MigrationSourceError, PrimaryMigrationSource};

    let root = PathBuf::from(std::env::var_os("MEMOWEAVE_PROFILE_DUPLICATE_TEST_ROOT").unwrap());
    assert_eq!(
        std::fs::read(root.join("owned-duplicate-fixture")).unwrap(),
        b"MEMOWEAVE_DPAPI_COPY_TEST"
    );
    let copy = root.join("copy");
    match LocalProfile::open(&copy) {
        Err(ProfileError::AlreadyOpen) => {}
        Ok(_) => std::process::exit(74),
        Err(error) => panic!("unexpected copy open error: {error}"),
    }
    match PrimaryMigrationSource::open(&copy) {
        Err(MigrationSourceError::Profile(ProfileError::AlreadyOpen)) => std::process::exit(73),
        Ok(_) => std::process::exit(75),
        Err(error) => panic!("unexpected migration check error: {error}"),
    }
}

#[test]
fn copied_profile_cannot_open_while_the_same_dpapi_profile_is_active_in_another_process() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("owned-duplicate-fixture"),
        b"MEMOWEAVE_DPAPI_COPY_TEST",
    )
    .unwrap();
    let primary = root.path().join("primary");
    let copy = root.path().join("copy");
    let initial = LocalProfile::open(&primary).unwrap();
    let identity = initial.identity().clone();
    drop(initial);

    std::fs::create_dir(&copy).unwrap();
    for entry in std::fs::read_dir(&primary).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() && entry.file_name() != "profile.lock" {
            std::fs::copy(entry.path(), copy.join(entry.file_name())).unwrap();
        }
    }
    let original_database = std::fs::read(copy.join("main.db")).unwrap();
    let active = LocalProfile::open(&primary).unwrap();
    let response = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "copied_profile_open_child", "--ignored"])
        .env("MEMOWEAVE_PROFILE_DUPLICATE_TEST_ROOT", root.path())
        .status()
        .unwrap();
    assert_eq!(response.code(), Some(73));
    assert_eq!(std::fs::read(copy.join("main.db")).unwrap(), original_database);
    let unrelated = LocalProfile::open(&root.path().join("unrelated")).unwrap();
    assert_ne!(unrelated.identity().profile, identity.profile);
    drop(active);
    assert_eq!(LocalProfile::open(&copy).unwrap().identity(), &identity);
    println!("ROOT_PROFILE_DUPLICATE actual_process=true copied_db_writes=0 unrelated_profile_allowed=true copy_reopens_after_release=true copied_migration_check_refused=true");
}
