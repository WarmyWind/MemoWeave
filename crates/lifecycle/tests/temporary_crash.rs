//! A real child process exits abruptly with only public authored residue.
//! This verifies the cleanup protocol, not MDL worker sandbox permissions.
use memoweave_domain::*;
use memoweave_lifecycle::{retention::*, temporary_scope::*, *};
use memoweave_storage::{MigrationRegistry, ProfileKey, Storage};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn db(path: &Path) -> Storage {
    let mut r = MigrationRegistry::default();
    for m in [
        migration(),
        portable_migration(),
        retention_migration(),
        temporary_scope_migration(),
    ] {
        r.register(m).unwrap();
    }
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([133; 16]), [134; 32]);
    Storage::open(path.join("main.db"), key.database_key().unwrap(), &r).unwrap()
}
struct OwnedResidue {
    root: PathBuf,
}
impl TemporaryParticipant for OwnedResidue {
    fn module_id(&self) -> &'static str {
        "MDL"
    }
    fn end_run(&self, run: RunId) -> Result<bool, LifecycleError> {
        let file = self.root.join(format!("r1-{run}.test-input"));
        match std::fs::remove_file(file) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(_) => Ok(false),
        }
    }
}
#[test]
fn abrupt_child_only_runs_under_parent_owned_test_directory() {
    let Some(path) = std::env::var_os("MEMOWEAVE_R1_CRASH_TEST_DIRECTORY") else {
        return;
    };
    let root = PathBuf::from(path);
    assert!(root.is_absolute());
    assert_eq!(
        std::fs::read(root.join("parent-owned-public-fixture.marker")).unwrap(),
        b"MEMOWEAVE_R1_PUBLIC_TEST_V1"
    );
    let storage = db(&root);
    let temp = TemporaryScopeRegistry::new(
        storage.module_writer("LIF").unwrap(),
        storage.read_view(),
        BootId::new(),
        epochs(),
        Arc::new(|| 1_000_000),
        vec![Arc::new(OwnedResidue { root: root.clone() })],
    )
    .unwrap();
    let run = temp.open(vec!["MDL".into()], &|| true).unwrap();
    std::fs::write(
        root.join(format!("r1-{run}.test-input")),
        b"Public authored crash residue. No actual user content.",
    )
    .unwrap();
    std::fs::write(root.join("run-id.json"), serde_json::to_vec(&run).unwrap()).unwrap();
    std::process::exit(73);
}
#[test]
fn actual_abrupt_process_exit_denies_old_run_before_startup_cleanup_and_removes_only_owned_residue()
{
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("parent-owned-public-fixture.marker"),
        b"MEMOWEAVE_R1_PUBLIC_TEST_V1",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("independent-user-output.txt"),
        b"Preserve this independent output",
    )
    .unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "abrupt_child_only_runs_under_parent_owned_test_directory",
            "--nocapture",
        ])
        .env("MEMOWEAVE_R1_CRASH_TEST_DIRECTORY", dir.path())
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(73));
    let run: RunId =
        serde_json::from_slice(&std::fs::read(dir.path().join("run-id.json")).unwrap()).unwrap();
    let residue = dir.path().join(format!("r1-{run}.test-input"));
    assert!(residue.is_file());
    let storage = db(dir.path());
    let registry = TemporaryScopeRegistry::new(
        storage.module_writer("LIF").unwrap(),
        storage.read_view(),
        BootId::new(),
        epochs(),
        Arc::new(|| 1_000_001),
        vec![Arc::new(OwnedResidue {
            root: dir.path().to_owned(),
        })],
    )
    .unwrap();
    assert!(!registry.allows(run));
    let receipts = registry.recover().unwrap();
    assert_eq!(receipts.len(), 1);
    assert!(receipts[0].complete);
    assert!(!residue.exists());
    assert_eq!(
        std::fs::read(dir.path().join("independent-user-output.txt")).unwrap(),
        b"Preserve this independent output"
    );
    assert!(registry.recover().unwrap().is_empty());
    println!(
        "R1_CRASH actual_child_exit=73 new_boot_denial_before_cleanup=true owned_residue_removed=true independent_output_preserved=true"
    );
}
