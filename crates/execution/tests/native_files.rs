#![cfg(windows)]
use memoweave_execution::{native_files::*, verification::ArtifactError};
use std::{fs, path::Path, process::Command};

fn junction(link: &Path, target: &Path, work: &Path) {
    assert!(
        link.is_absolute()
            && target.is_absolute()
            && link.starts_with(work)
            && target.starts_with(work)
    );
    let script = work.join("create-junction.ps1");
    fs::write(&script,"param([string]$Link,[string]$Target)\n$ErrorActionPreference='Stop'\nNew-Item -ItemType Junction -Path $Link -Target $Target | Out-Null\n").unwrap();
    let result = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(script)
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "controlled junction creation failed"
    );
}

#[test]
fn actual_create_flush_independent_read_and_atomic_new_rename_preserve_chinese_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("授权目录");
    fs::create_dir(&directory).unwrap();
    let root = OutputRoot::register(&directory).unwrap();
    assert!(
        root.canonical_path()
            .as_os_str()
            .to_string_lossy()
            .starts_with("\\\\?\\Volume{")
    );
    let mut file = root.pin().unwrap().create("controlled.partial").unwrap();
    let bytes = "预算金额1200.50元，尚未完成。😀\n2026年11月20日前核对。".as_bytes();
    file.write(bytes, &|| true).unwrap();
    assert_eq!(file.readback().unwrap().as_slice(), bytes);
    let id = file.identity().unwrap();
    let (saved, read) = file.commit("预算核对.md", &|| true).unwrap();
    assert_eq!(id, saved);
    assert_eq!(read.as_slice(), bytes);
    assert_eq!(fs::read(directory.join("预算核对.md")).unwrap(), bytes);
    assert!(!directory.join("controlled.partial").exists());
}

#[test]
fn existing_file_and_link_targets_are_never_overwritten_and_abandoned_staging_is_deleted() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("outputs");
    fs::create_dir(&directory).unwrap();
    let original = directory.join("existing.md");
    fs::write(&original, b"untouched original").unwrap();
    let root = OutputRoot::register(&directory).unwrap();
    let mut stage = root.pin().unwrap().create("owned.partial").unwrap();
    stage.write(b"new draft", &|| true).unwrap();
    stage.readback().unwrap();
    assert!(matches!(
        stage.commit("existing.md", &|| true),
        Err(ArtifactError::Collision) | Err(ArtifactError::Native(_))
    ));
    assert_eq!(fs::read(original).unwrap(), b"untouched original");
    assert!(!directory.join("owned.partial").exists());
    {
        let mut stage = root.pin().unwrap().create("cancel.partial").unwrap();
        assert!(stage.write(b"not committed", &|| false).is_err());
    }
    assert!(!directory.join("cancel.partial").exists());
    {
        let mut stage = root
            .pin()
            .unwrap()
            .create("cancel-at-commit.partial")
            .unwrap();
        stage.write(b"not committed", &|| true).unwrap();
        stage.readback().unwrap();
        assert!(stage.commit("cancelled.md", &|| false).is_err());
    }
    assert!(!directory.join("cancelled.md").exists());
    assert!(!directory.join("cancel-at-commit.partial").exists());
}

#[test]
fn path_traversal_device_ads_unc_and_unverified_commit_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let root = OutputRoot::register(temp.path()).unwrap();
    for leaf in [
        "../escape.md",
        "..\\escape.md",
        "sub/file.md",
        "file:stream",
        "NUL.txt",
        "CON .md",
        "COM1.md",
        "LPT².txt",
        "file.",
        "space ",
        "a\0b",
    ] {
        assert!(!valid_leaf(leaf), "{leaf}");
        assert!(root.pin().unwrap().create(leaf).is_err());
    }
    for root in [
        "relative-output",
        "\\\\server\\share",
        "\\\\?\\C:\\Windows",
        "C:\\one\\..\\two",
    ] {
        assert!(OutputRoot::register(Path::new(root)).is_err());
    }
    let stage = root.pin().unwrap().create("empty.partial").unwrap();
    assert!(stage.commit("must-not-save.md", &|| true).is_err());
    assert!(!temp.path().join("must-not-save.md").exists());
}

#[test]
fn registered_root_replacement_and_junction_redirect_are_denied_before_creating_any_file() {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path();
    let directory = work.join("allowed");
    let moved = work.join("old");
    let outside = work.join("outside");
    fs::create_dir(&directory).unwrap();
    fs::create_dir(&outside).unwrap();
    let root = OutputRoot::register(&directory).unwrap();
    fs::rename(&directory, &moved).unwrap();
    fs::create_dir(&directory).unwrap();
    assert!(root.pin().is_err());
    fs::remove_dir(&directory).unwrap();
    junction(&directory, &outside, work);
    assert!(OutputRoot::register(&directory).is_err());
    assert!(root.pin().is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn pinned_ancestors_prevent_root_rename_during_the_write_transaction() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("allowed");
    let moved = temp.path().join("moved");
    fs::create_dir(&directory).unwrap();
    let root = OutputRoot::register(&directory).unwrap();
    let pin = root.pin().unwrap();
    assert!(fs::rename(&directory, &moved).is_err());
    let mut stage = pin.create("pinned.partial").unwrap();
    stage.write(b"current root only", &|| true).unwrap();
    stage.readback().unwrap();
    stage.commit("safe.md", &|| true).unwrap();
    fs::rename(&directory, &moved).unwrap();
    assert_eq!(
        fs::read(moved.join("safe.md")).unwrap(),
        b"current root only"
    );
}

#[cfg(feature = "fault-injection")]
#[test]
fn native_crash_child() {
    let Ok(path) = std::env::var("MEMOWEAVE_OUTPUT_CRASH_ROOT") else {
        return;
    };
    let root = OutputRoot::register(Path::new(&path)).unwrap();
    let mut stage = root.pin().unwrap().create("crash.partial").unwrap();
    stage.write(&vec![42; 131072], &|| true).unwrap();
    std::process::exit(74);
}

#[cfg(feature = "fault-injection")]
#[test]
fn actual_process_death_before_commit_removes_plaintext_staging_via_kernel_handles() {
    let temp = tempfile::tempdir().unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "native_crash_child", "--nocapture"])
        .env("MEMOWEAVE_OUTPUT_CRASH_ROOT", temp.path())
        .output()
        .unwrap();
    assert_eq!(child.status.code(), Some(74));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}
