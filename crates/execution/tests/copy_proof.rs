#![cfg(windows)]
use memoweave_execution::{
    copy_proof::verify_copy, native_files::OutputRoot, verification::ArtifactError,
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn real_reopen_rejects_claim_without_file_partial_bytes_and_wrong_identity() {
    let temp = tempfile::tempdir().unwrap();
    let root = OutputRoot::register(temp.path()).unwrap();
    let mut stage = root.pin().unwrap().create("new.partial").unwrap();
    stage
        .write(b"complete draft 1200.50; not delivered", &|| true)
        .unwrap();
    stage.readback().unwrap();
    let (identity, bytes) = stage.commit("new.md", &|| true).unwrap();
    let proof = verify_copy(&root, "new.md", &identity, &bytes, &|| true).unwrap();
    assert_eq!(proof.bytes(), bytes.as_slice());
    assert_eq!(proof.identity(), &identity);
    assert_eq!(proof.sha256().len(), 64);
    assert!(verify_copy(&root, "absent.md", &identity, &bytes, &|| true).is_err());
    std::fs::write(temp.path().join("partial.md"), b"complete draft").unwrap();
    let (partial_id, _) = root.pin().unwrap().read("partial.md").unwrap();
    assert!(matches!(
        verify_copy(&root, "partial.md", &partial_id, &bytes, &|| true),
        Err(ArtifactError::Verification)
    ));
    std::fs::write(temp.path().join("other.md"), &bytes).unwrap();
    assert!(matches!(
        verify_copy(&root, "other.md", &identity, &bytes, &|| true),
        Err(ArtifactError::Verification)
    ));
}

#[test]
fn authority_withdrawn_during_actual_read_refuses_proof_and_preserves_independent_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = OutputRoot::register(temp.path()).unwrap();
    let mut stage = root.pin().unwrap().create("stage.partial").unwrap();
    stage.write(b"saved copy", &|| true).unwrap();
    stage.readback().unwrap();
    let (identity, bytes) = stage.commit("copy.md", &|| true).unwrap();
    let calls = AtomicUsize::new(0);
    assert!(matches!(
        verify_copy(&root, "copy.md", &identity, &bytes, &|| calls
            .fetch_add(1, Ordering::SeqCst)
            == 0),
        Err(ArtifactError::Stale)
    ));
    assert_eq!(
        std::fs::read(temp.path().join("copy.md")).unwrap(),
        bytes.as_slice()
    );
    let mut collision = root.pin().unwrap().create("collision.partial").unwrap();
    collision.write(b"replacement", &|| true).unwrap();
    collision.readback().unwrap();
    assert!(collision.commit("copy.md", &|| true).is_err());
    assert_eq!(
        std::fs::read(temp.path().join("copy.md")).unwrap(),
        bytes.as_slice()
    );
}
