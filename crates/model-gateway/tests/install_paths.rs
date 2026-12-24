#![cfg(windows)]
use memoweave_model_gateway::config_for_install;
use std::path::{Path, PathBuf};
#[test]
fn canonical_drive_and_unc_spellings_keep_same_installation_paths_for_native_workers() {
    for (normal, verbatim) in [
        (r"D:\Projects\MemoWeave", r"\\?\D:\Projects\MemoWeave"),
        (
            r"\\server\share\MemoWeave",
            r"\\?\UNC\server\share\MemoWeave",
        ),
        (r"D:\测试资料\织记", r"\\?\D:\测试资料\织记"),
    ] {
        let ordinary = config_for_install(
            Path::new(normal),
            PathBuf::from("python.exe"),
            "understanding",
        );
        let canonical = config_for_install(
            Path::new(verbatim),
            PathBuf::from("python.exe"),
            "understanding",
        );
        assert_eq!(ordinary.broker, canonical.broker);
        assert_eq!(ordinary.model_root, canonical.model_root);
        assert_eq!(ordinary.schema, canonical.schema);
        assert_eq!(ordinary.site_packages, canonical.site_packages);
    }
    let device = r"\\?\GLOBALROOT\Device\unapproved";
    let preserved = config_for_install(
        Path::new(device),
        PathBuf::from("python.exe"),
        "understanding",
    );
    assert!(preserved.broker.starts_with(device));
}
