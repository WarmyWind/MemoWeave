#![cfg(windows)]
use memoweave_app_runtime::native_batch::FrozenBatch;
use std::time::Instant;
#[test]
fn hundred_files_are_frozen_with_separate_metadata_and_single_use_ownership() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..100 {
        std::fs::write(
            dir.path().join(format!("record-{i:03}.md")),
            format!("# Explicitly authored batch fixture\nrecord {i}\n"),
        )
        .unwrap();
    }
    let at = Instant::now();
    let mut batch = FrozenBatch::from_directory(dir.path()).unwrap();
    assert_eq!(
        (batch.preview.files.len(), batch.preview.candidate_files),
        (100, 100)
    );
    assert!(batch.preview.issues.is_empty());
    assert!(!batch.preview.truncated);
    assert!(batch.preview.files.iter().all(|f| {
        f.modified_at
            .as_ref()
            .is_some_and(|t| t.original_timezone == "UTC")
    }));
    assert!(
        batch
            .preview
            .files
            .iter()
            .all(|f| !std::path::Path::new(&f.name).is_absolute())
    );
    let item = batch.preview.files[0].clone();
    let folder_name = dir.path().file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        item.name.starts_with(&folder_name),
        "expected folder prefix {folder_name} in {}",
        item.name
    );
    let target = dir.path().parent().unwrap().join(&item.name);
    let before = std::fs::read(&target).unwrap();
    std::fs::write(&target, b"changed after selection").unwrap();
    assert_eq!(batch.take(item.id).unwrap().bytes(), before);
    assert!(batch.take(item.id).is_err());
    assert_eq!(batch.pending(), 99);
    println!(
        "BATCH_NATIVE candidates=100 frozen=100 scan_ms={:.3} bytes={}",
        at.elapsed().as_secs_f64() * 1000.,
        batch.preview.total_bytes
    );
}
#[test]
fn aliases_and_corrupt_or_unsupported_files_do_not_abort_valid_siblings() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("history")).unwrap();
    std::fs::write(dir.path().join("current.md"), b"same frozen bytes").unwrap();
    std::fs::write(dir.path().join("history/older.md"), b"same frozen bytes").unwrap();
    std::fs::write(
        dir.path().join("broken.pdf"),
        b"not a valid PDF but frozen for later parsing",
    )
    .unwrap();
    std::fs::write(dir.path().join("script.ps1"), b"must never execute").unwrap();
    std::fs::write(dir.path().join("empty.txt"), []).unwrap();
    let batch = FrozenBatch::from_directory(dir.path()).unwrap();
    assert_eq!(batch.preview.candidate_files, 5);
    assert_eq!(batch.preview.duplicate_files, 1);
    assert_eq!(batch.preview.files.len(), 2);
    assert_eq!(batch.preview.issues.len(), 2);
    let md = batch
        .preview
        .files
        .iter()
        .find(|f| f.format == "markdown")
        .unwrap();
    assert_eq!(md.aliases.len(), 1);
    assert!(md.aliases[0].modified_at.is_some());
    assert!(batch.preview.files.iter().any(|f| f.format == "pdf")); // Freeze is not parser success.
}
#[test]
fn links_and_parent_junction_escapes_are_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("private.txt"), b"outside chosen root").unwrap();
    std::fs::write(dir.path().join("allowed.txt"), b"scoped bytes").unwrap();
    std::os::windows::fs::symlink_dir(other.path(), dir.path().join("escape")).unwrap();
    std::os::windows::fs::symlink_file(
        other.path().join("private.txt"),
        dir.path().join("direct.txt"),
    )
    .unwrap();
    let batch = FrozenBatch::from_directory(dir.path()).unwrap();
    assert_eq!(batch.preview.files.len(), 1);
    assert_eq!(
        batch
            .preview
            .issues
            .iter()
            .filter(|i| i.code == "link_not_followed")
            .count(),
        2
    );
    assert!(FrozenBatch::from_directory(&dir.path().join("escape")).is_err());
    assert!(FrozenBatch::from_directory(std::path::Path::new("relative")).is_err());
    assert!(FrozenBatch::from_directory(std::path::Path::new("\\\\not-a-host\\share")).is_err());
}
#[test]
fn oversized_selection_and_byte_limits_are_explicit() {
    let dir = tempfile::tempdir().unwrap();
    assert!(FrozenBatch::from_files(&vec![dir.path().join("nothing"); 1001]).is_err());
    assert!(FrozenBatch::from_files(&[]).is_err());
    let huge = dir.path().join("huge.wav");
    std::fs::File::create(&huge)
        .unwrap()
        .set_len(129 << 20)
        .unwrap();
    let batch = FrozenBatch::from_files(&[huge]).unwrap();
    assert!(batch.preview.truncated);
    assert!(batch.preview.files.is_empty());
    assert_eq!(batch.preview.issues[0].code, "batch_bytes_limit");
}
#[test]
fn default_root_batch_preview_creates_no_source_jobs_or_memory_permission() {
    use memoweave_app_runtime::desktop_root::DesktopRoot;
    use memoweave_desktop::*;
    use memoweave_domain::RunId;
    let files = tempfile::tempdir().unwrap();
    std::fs::write(files.path().join("note.md"), b"explicit selection only").unwrap();
    let profile = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(profile.path(), None).unwrap();
    let before = root.profile().storage().memory_seq().unwrap();
    let selected = root
        .stage_selected_batch(FrozenBatch::from_directory(files.path()).unwrap())
        .unwrap();
    let request = |action| IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    };
    assert!(matches!(
        root.handle(&request(DesktopAction::GetImportBatch {
            batch: selected.id
        }))
        .unwrap(),
        DesktopView::ImportBatchSelected { selection: Some(_) }
    ));
    assert_eq!(root.profile().storage().memory_seq().unwrap(), before);
    assert!(
        root.profile()
            .policy()
            .snapshot()
            .unwrap()
            .grants
            .is_empty()
    );
    root.handle(&request(DesktopAction::DiscardImportBatch {
        batch: selected.id,
    }))
    .unwrap();
    assert!(
        root.handle(&request(DesktopAction::GetImportBatch {
            batch: selected.id
        }))
        .is_err()
    );
}
#[test]
fn recursive_nested_subdirectories_with_office_formats_are_imported_completely() {
    use memoweave_domain::Validate;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("权限梳理和穿测");
    let sub1 = root.join("梳理逻辑").join("汇报包v2");
    let sub2 = root.join("客服中心").join("01_多组织").join("明细");
    std::fs::create_dir_all(&sub1).unwrap();
    std::fs::create_dir_all(&sub2).unwrap();
    std::fs::write(root.join("readme.txt"), b"root note").unwrap();
    std::fs::write(sub1.join("总览.md"), b"# Overview").unwrap();
    std::fs::write(sub1.join("台账.xlsx"), b"PK\x03\x04xlsx").unwrap();
    std::fs::write(sub2.join("汇报.pptx"), b"PK\x03\x04pptx").unwrap();
    std::fs::write(sub2.join("方案.docx"), b"PK\x03\x04docx").unwrap();

    let pool = memoweave_app_runtime::native_batch::BatchStaging::new().unwrap();
    let staged = pool.stage(FrozenBatch::from_directory(&root).unwrap()).unwrap();
    staged.validate().unwrap();
    assert_eq!(staged.files.len(), 5);
    assert!(staged.issues.is_empty());
    assert!(staged.files.iter().any(|f| f.format == "xlsx" && f.name.contains("台账.xlsx")));
    assert!(staged.files.iter().any(|f| f.format == "pptx" && f.name.contains("汇报.pptx")));
    assert!(staged.files.iter().any(|f| f.name.contains("01_多组织")));
}
#[test]
fn multiple_selected_directories_are_recursively_imported() {
    use memoweave_domain::Validate;
    let dir = tempfile::tempdir().unwrap();
    let d1 = dir.path().join("目录A").join("子目录");
    let d2 = dir.path().join("目录B");
    std::fs::create_dir_all(&d1).unwrap();
    std::fs::create_dir_all(&d2).unwrap();
    std::fs::write(d1.join("a.md"), b"doc a").unwrap();
    std::fs::write(d2.join("b.txt"), b"doc b").unwrap();

    let batch = FrozenBatch::from_directories(&[dir.path().join("目录A"), d2]).unwrap();
    batch.preview.validate().unwrap();
    assert_eq!(batch.preview.files.len(), 2);
}
