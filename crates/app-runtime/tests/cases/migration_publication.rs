use super::OwnedRetirementAnchor;
use memoweave_app_runtime::{
    desktop_root::DesktopRoot,
    profile::{
        LocalProfile,
        migration::{PrimaryActivationReceipt, PrimaryMigrationSource, PrimaryMigrationTarget},
    },
};
use memoweave_ingestion::{SourceRecord, SourceStore};
use memoweave_policy::UseScope;
use memoweave_storage::{BlobReceipt, ProfileKey};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

pub(super) const EXISTING_ORIGINAL: &[u8] = b"receiver original kept across primary selection";
const CASE_ENV: &str = "MEMOWEAVE_TEST_PRIMARY_PUBLICATION";

pub(super) struct Witness<'a> {
    pub directory: &'a Path,
    pub receipt: &'a PrimaryActivationReceipt,
    pub previous: &'a PrimaryActivationReceipt,
    pub old_primary: &'a Path,
    pub retained: &'a SourceRecord,
    pub independent: &'a memoweave_domain::SourceRef,
    pub withdrawn: &'a memoweave_domain::SourceRef,
    pub original: &'a [u8],
    pub existing_blob: &'a BlobReceipt,
    pub term: &'a str,
}

pub(super) fn verify(witness: Witness<'_>) {
    let Witness {
        directory,
        receipt,
        previous,
        old_primary,
        retained,
        independent,
        withdrawn,
        original,
        existing_blob,
        term,
    } = witness;
    let profile = LocalProfile::open(directory).unwrap();
    assert_eq!(
        profile.storage().memory_seq().unwrap(),
        receipt.base_memory_seq
    );
    let identity = profile.identity().clone();
    let key = ProfileKey::load_or_create_dpapi(directory, identity.profile).unwrap();
    let anchor = OwnedRetirementAnchor::for_profile(&key);
    let copy = tempfile::tempdir().unwrap();
    let snapshot = profile
        .storage()
        .create_snapshot(copy.path(), || Ok(()))
        .unwrap();
    assert_eq!(snapshot.memory_seq, receipt.base_memory_seq);
    profile.storage().verify_snapshot(&snapshot).unwrap();
    fs::rename(snapshot.path, copy.path().join("main.db")).unwrap();
    for name in [
        "profile-header.json",
        "profile-key.dpapi",
        "identity.aead",
        "profile-ready.aead",
        "policy.aead",
    ] {
        fs::copy(directory.join(name), copy.path().join(name)).unwrap();
    }
    drop(profile);
    let base_db_sha = memoweave_lifecycle::sha256(&fs::read(directory.join("main.db")).unwrap());
    let ready_path = directory.join("profile-ready.aead");
    let base_marker = fs::read(&ready_path).unwrap();
    assert!(PrimaryMigrationTarget::publish_activation(directory, previous, || true).is_err());
    assert!(!anchor.path.exists());
    let old_copy = LocalProfile::open(copy.path()).unwrap();
    assert_eq!(old_copy.identity(), &identity);
    assert_eq!(
        old_copy.storage().memory_seq().unwrap(),
        receipt.base_memory_seq
    );
    drop(old_copy);

    let operation_root = directory
        .join("primary-activation")
        .join(receipt.operation.to_string());
    let stage = key
        .protected_document(
            directory.join(format!("activation-{}.aead", receipt.operation)),
            "OPS-primary-activation-stage-v1",
        )
        .unwrap();
    let stage: serde_json::Value = serde_json::from_slice(&stage.read().unwrap().unwrap()).unwrap();
    let snapshot = format!("{}.db", stage["snapshot"].as_str().unwrap());
    let selected_path = fs::read_dir(&operation_root)
        .unwrap()
        .find_map(|entry| {
            let path = entry.unwrap().path();
            path.join(&snapshot).is_file().then_some(path)
        })
        .unwrap();
    let restored_files = encrypted_paths(&selected_path.join("blobs"));
    assert_eq!(restored_files.len(), 1);
    let original_cipher = fs::read(&restored_files[0]).unwrap();
    let mut damaged = original_cipher.clone();
    damaged[0] ^= 1;
    fs::write(&restored_files[0], damaged).unwrap();
    assert!(PrimaryMigrationTarget::publish_activation(directory, receipt, || true).is_err());
    assert!(!anchor.path.exists());
    assert_eq!(fs::read(&ready_path).unwrap(), base_marker);
    fs::write(&restored_files[0], original_cipher).unwrap();

    let request_folder = tempfile::tempdir().unwrap();
    let request = request_folder.path().join("publish.json");
    fs::write(
        &request,
        serde_json::to_vec(&(directory, receipt, &anchor.path)).unwrap(),
    )
    .unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "migration_publication::publish_primary_and_exit",
            "--ignored",
            "--nocapture",
        ])
        .env(CASE_ENV, &request)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(94));
    assert!(anchor.path.is_file());
    assert_eq!(fs::read(&ready_path).unwrap(), base_marker);
    assert!(DesktopRoot::open(directory, None).is_err());
    assert!(DesktopRoot::open(copy.path(), None).is_err());
    assert!(DesktopRoot::open(old_primary, None).is_err());
    assert!(PrimaryMigrationTarget::publish_activation(directory, previous, || true).is_err());

    assert_eq!(fs::read_dir(&operation_root).unwrap().count(), 1);
    assert!(
        !directory
            .join("source-rebuild")
            .join(receipt.operation.to_string())
            .exists()
    );
    assert_eq!(
        &PrimaryMigrationTarget::publish_activation(directory, receipt, || true).unwrap(),
        receipt
    );
    let selected_marker = fs::read(&ready_path).unwrap();
    assert_ne!(selected_marker, base_marker);
    assert_eq!(
        &PrimaryMigrationTarget::publish_activation(directory, receipt, || true).unwrap(),
        receipt
    );
    assert_eq!(fs::read(&ready_path).unwrap(), selected_marker);
    let saved_anchor = fs::read(&anchor.path).unwrap();
    fs::remove_file(&anchor.path).unwrap();
    assert!(DesktopRoot::open(directory, None).is_err());
    fs::write(&anchor.path, saved_anchor).unwrap();
    let copied_marker = copy.path().join("profile-ready.aead");
    fs::write(copied_marker, &selected_marker).unwrap();
    assert!(DesktopRoot::open(copy.path(), None).is_err());

    let selected_database = selected_path.join(snapshot);
    let before_delete = fs::read(&selected_database).unwrap();
    let cold = LocalProfile::open(directory).unwrap();
    assert_eq!(
        cold.storage().memory_seq().unwrap(),
        receipt.shadow_memory_seq
    );
    drop(cold);
    let root = DesktopRoot::open(directory, None).unwrap();
    assert_eq!(root.profile().identity(), &identity);
    assert_eq!(
        root.profile().policy().cache_stamp().unwrap().epochs,
        receipt.shadow_epochs
    );
    let desktop_sequence = root.profile().storage().memory_seq().unwrap();
    assert!(desktop_sequence >= receipt.shadow_memory_seq);
    let startup_topics = root
        .profile()
        .storage()
        .pending_outbox("publication-regression", 1_000)
        .unwrap()
        .into_iter()
        .filter(|event| event.memory_seq > receipt.shadow_memory_seq)
        .map(|event| event.topic)
        .collect::<std::collections::BTreeSet<_>>();
    println!(
        "PRIMARY_ACTIVATION_BOOT selected_memory_seq={} desktop_memory_seq={desktop_sequence} startup_topics={startup_topics:?}",
        receipt.shadow_memory_seq,
    );
    let (record, view) = root.imported_source(&retained.source).unwrap();
    assert_eq!(record.revision, retained.revision);
    assert!(view.units.iter().any(|unit| unit.text.contains(term)));
    assert!(root.imported_source(withdrawn).is_err());
    let exact = root.search_work_text(term).unwrap();
    assert!(exact.hits.iter().any(|hit| {
        hit.reference.source == retained.source
            && hit.reference.source_revision == retained.revision
            && hit.exact_text.contains(term)
    }));
    let (workspace, python) = super::migration_semantic::runtime();
    root.configure_semantic_retrieval(&workspace, python)
        .unwrap();
    let semantic = root
        .search_work_semantic(super::migration_semantic::QUESTION, 10)
        .unwrap();
    assert_eq!(Some(semantic.generation), receipt.semantic_generation);
    assert!(
        semantic
            .hits
            .iter()
            .any(|hit| hit.reference.source_revision == retained.revision)
    );

    let ordinary_blobs = Arc::new(root.profile().blobs().unwrap());
    assert_eq!(
        ordinary_blobs.get(existing_blob).unwrap(),
        EXISTING_ORIGINAL
    );
    let storage = root.profile().storage();
    let reader = SourceStore::new(
        storage.module_writer("ING").unwrap(),
        storage.read_view(),
        ordinary_blobs,
        Arc::new(|_, _| true),
    );
    assert_eq!(
        reader
            .raw_bytes(&retained.source, &UseScope::LongTerm)
            .unwrap(),
        original
    );
    drop(reader);
    let deletion = root.delete_source(&retained.source).unwrap();
    assert!(deletion.local_complete);
    assert_eq!(
        deletion.applied_epochs.deletion,
        receipt.shadow_epochs.deletion + 1
    );
    assert!(restored_files.iter().all(|path| !path.exists()));
    assert!(root.imported_source(&retained.source).is_err());
    assert!(root.imported_source(independent).is_ok());
    drop(root);

    fs::write(&ready_path, &base_marker).unwrap();
    assert!(DesktopRoot::open(directory, None).is_err());
    fs::write(&ready_path, &selected_marker).unwrap();
    let current_database = fs::read(&selected_database).unwrap();
    fs::write(&selected_database, before_delete).unwrap();
    assert!(DesktopRoot::open(directory, None).is_err());
    fs::write(&selected_database, current_database).unwrap();
    let reopened = DesktopRoot::open(directory, None).unwrap();
    assert!(reopened.imported_source(&retained.source).is_err());
    assert!(reopened.imported_source(independent).is_ok());
    assert!(reopened.search_work_text(term).unwrap().hits.is_empty());
    drop(reopened);
    let source = PrimaryMigrationSource::open(directory).unwrap();
    assert_eq!(source.pin().device, identity.device);
    drop(source);
    assert_eq!(
        memoweave_lifecycle::sha256(&fs::read(directory.join("main.db")).unwrap()),
        base_db_sha
    );
    println!(
        "PRIMARY_ACTIVATION_PUBLISHED actual_crash_exit=94 pending_root_denied=true stale_copy_denied=true exact_resume=true cold_resume_stable=true old_primary_denied=true default_boot_matches=true missing_anchor_denied=true active_database_rollback_denied=true corrupt_original_rejected=true root_citation_exact=true actual_bge_generation_reused=true original_vaults_readable=2 physical_restore_deletion=true native_deletion_epoch={} first_receiver_database_unchanged=true",
        deletion.applied_epochs.deletion
    );
}

fn encrypted_paths(vault: &Path) -> Vec<PathBuf> {
    fs::read_dir(vault)
        .unwrap()
        .flat_map(|entry| {
            let entry = entry.unwrap();
            fs::read_dir(entry.path())
                .unwrap()
                .map(|child| child.unwrap().path())
        })
        .filter(|path| path.extension().is_some_and(|extension| extension == "mwb"))
        .collect()
}

#[test]
#[ignore = "invoked by the isolated publication crash regression"]
fn publish_primary_and_exit() {
    let request = PathBuf::from(std::env::var_os(CASE_ENV).unwrap());
    let (directory, receipt, anchor): (PathBuf, PrimaryActivationReceipt, PathBuf) =
        serde_json::from_slice(&fs::read(request).unwrap()).unwrap();
    let result = PrimaryMigrationTarget::publish_activation(&directory, &receipt, || {
        if anchor.is_file() {
            std::process::exit(94);
        }
        true
    });
    panic!("did not interrupt between host binding and startup marker: {result:?}");
}
