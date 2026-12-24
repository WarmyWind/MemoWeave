#![cfg(windows)]
use memoweave_app_runtime::{desktop_root::DesktopRoot, native_import::SelectedImport};
use memoweave_desktop::*;
use memoweave_domain::RunId;
#[test]
fn native_selection_and_discard_write_no_source_names_paths_content_or_permissions_to_actual_profile()
 {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("selected-work-canary.txt");
    std::fs::write(&input, b"selected-body-canary").unwrap();
    let root = DesktopRoot::open(&dir.path().join("profile"), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let selection = root
        .stage_selected_import(SelectedImport::open(&input).unwrap())
        .unwrap();
    assert_eq!(selection.name, "selected-work-canary.txt");
    assert_eq!(selection.bytes, 20);
    assert_eq!(selection.format, "txt");
    let json = serde_json::to_string(&selection).unwrap();
    assert!(!json.contains("path"));
    assert!(!json.contains("selected-body-canary"));
    let request = IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action: DesktopAction::DiscardImportFile { id: selection.id },
    };
    assert!(dispatch(&*root, "main", "https://example.com", &request).is_err());
    assert!(
        matches!(dispatch(&*root,"main","tauri://localhost",&request).unwrap(),DesktopView::ImportFileDiscarded{id} if id==selection.id)
    );
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    assert_eq!(
        std::fs::read_dir(root.profile().directory().join("blobs"))
            .unwrap()
            .count(),
        0
    );
    let names = root
        .profile()
        .storage()
        .read_view()
        .query(|c| {
            c.query_row("SELECT COUNT(*) FROM ing_sources", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .unwrap();
    assert_eq!(names, 0);
    assert!(serde_json::from_value::<IpcRequest>(serde_json::json!({"schema_version":1,"request_id":RunId::new(),"action":{"kind":"choose_import_file","path":input}})).is_err());
}
