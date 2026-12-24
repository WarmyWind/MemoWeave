//! Native boundary and immutable staging; no model-quality claim.
use super::*;
use serde_json::json;

#[test]
fn native_drop_is_opaque_atomic_frozen_bounded_and_has_no_business_write() {
    let temp = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(&temp.path().join("profile"), None).unwrap();
    let before = root.profile.storage().memory_seq().unwrap();
    let first = temp.path().join("原生拖入 甲.md");
    let second = temp.path().join("second.txt");
    std::fs::write(&first, "UNIQUE-STAGED-BODY-ONLY-123\n").unwrap();
    std::fs::write(&second, "second native fixture").unwrap();
    let paths = vec![first.clone(), second.clone()];
    root.native_file_drop(&paths).unwrap();
    let snapshot = root.drops.snapshot().unwrap();
    assert_eq!(snapshot.selections.len(), 2);
    let serialized = serde_json::to_string(&snapshot).unwrap();
    assert!(!serialized.contains("UNIQUE-STAGED-BODY"));
    assert!(!serialized.contains(&temp.path().display().to_string()));
    // Even a genuine pending delivery cannot be consumed by an unknown session.
    assert!(
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::ClaimBuiltinDrop {
                session: RunId::new(),
                id: snapshot.selections[0].id
            }
        })
        .is_err()
    );
    assert_eq!(root.drops.snapshot().unwrap().selections.len(), 2);
    let bad = temp.path().join("unsupported.exe");
    std::fs::write(&bad, "not executable").unwrap();
    assert!(root.native_file_drop(&[first.clone(), bad]).is_err());
    assert_eq!(root.drops.snapshot().unwrap().selections.len(), 2);
    assert!(root.native_file_drop(&vec![first.clone(); 9]).is_err());
    assert_eq!(root.drops.snapshot().unwrap().selections.len(), 2);
    std::fs::write(&first, "replacement after OS delivery").unwrap();
    let selection = root.drops.take(snapshot.selections[0].id).unwrap();
    let frozen = root.imports.staging().take(selection.id).unwrap();
    assert_eq!(frozen.bytes(), b"UNIQUE-STAGED-BODY-ONLY-123\n");
    assert!(root.drops.take(selection.id).is_err());
    root.drops.discard(snapshot.selections[1].id).unwrap();
    assert!(root.drops.snapshot().unwrap().selections.is_empty());
    let manual = root
        .stage_selected_import(crate::native_import::SelectedImport::open(&second).unwrap())
        .unwrap();
    assert!(root.drops.discard(manual.id).is_err());
    assert_eq!(
        root.imports.staging().take(manual.id).unwrap().bytes(),
        b"second native fixture"
    );
    for action in [
        json!({"kind":"native_file_drop","paths":[first]}),
        json!({"kind":"claim_builtin_drop","session":RunId::new(),"id":RunId::new(),"path":second}),
    ] {
        assert!(serde_json::from_value::<DesktopAction>(action).is_err());
    }
    assert_eq!(root.profile.storage().memory_seq().unwrap(), before);
    assert!(!temp.path().join("profile/exports").exists());
}
