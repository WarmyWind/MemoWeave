use memoweave_domain::{RunId, Validate};
use memoweave_ingestion::import_selection::*;
fn selection() -> BatchSelection {
    BatchSelection {
        id: RunId::new(),
        files: vec![BatchFileSelection {
            id: RunId::new(),
            name: "project/draft.md".into(),
            bytes: 17,
            format: "markdown".into(),
            sha256: "a".repeat(64),
            modified_at: None,
            aliases: vec![],
        }],
        candidate_files: 1,
        duplicate_files: 0,
        issues: vec![],
        truncated: false,
        total_bytes: 17,
        expires_in_seconds: 600,
    }
}
#[test]
fn selection_metadata_is_closed_bounded_and_grants_no_source_identity() {
    let value = selection();
    value.validate().unwrap();
    let mut wire = serde_json::to_value(&value).unwrap();
    wire["source_access_granted"] = true.into();
    assert!(serde_json::from_value::<BatchSelection>(wire).is_err());
    for name in [
        "C:\\private.md",
        "../escape.md",
        "/absolute.md",
        "\\\\server\\share\\file.md",
    ] {
        let mut v = selection();
        v.files[0].name = name.into();
        assert!(v.validate().is_err());
    }
    let mut bad = selection();
    bad.total_bytes += 1;
    assert!(bad.validate().is_err());
    let mut duplicate = selection();
    duplicate.files.push(duplicate.files[0].clone());
    duplicate.candidate_files = 2;
    duplicate.total_bytes = 34;
    assert!(duplicate.validate().is_err());
}
