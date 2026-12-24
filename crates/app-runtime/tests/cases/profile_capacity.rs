use std::{
    fs::{self, File, OpenOptions},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

pub const LOGICAL_BUDGET_BYTES: u64 = 10_000_000_000;

pub fn sparse_capacity_file(profile: &Path) -> File {
    let path = profile.join("test-sparse-capacity.bin");
    File::create_new(&path).unwrap();
    let fsutil = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/fsutil.exe");
    assert!(Command::new(fsutil).args(["sparse", "setflag"]).arg(&path).status().unwrap().success());
    assert_ne!(fs::metadata(&path).unwrap().file_attributes() & 0x200, 0);
    OpenOptions::new().write(true).open(path).unwrap()
}
