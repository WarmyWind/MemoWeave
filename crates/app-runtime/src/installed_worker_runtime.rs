//! Local worker deployment selected by the installer.
use serde::Deserialize;
use std::{
    fs::File,
    io::Read,
    path::{Component, Path, PathBuf, Prefix},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    schema_version: u32,
    workspace: Option<PathBuf>,
    base_python: Option<PathBuf>,
    #[serde(default)]
    distribution_mode: Option<String>,
}

pub(super) struct InstalledWorkers {
    pub workspace: PathBuf,
    pub base_python: PathBuf,
}

fn local_disk(path: &Path) -> bool {
    path.is_absolute()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
}

impl InstalledWorkers {
    pub(super) fn load(installation: &Path) -> Option<Self> {
        const MAX_DESCRIPTOR_BYTES: u64 = 8 * 1024;
        let file = File::open(installation.join("local-workers.json")).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(MAX_DESCRIPTOR_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_DESCRIPTOR_BYTES {
            return None;
        }
        let descriptor: Descriptor = serde_json::from_slice(&bytes).ok()?;
        let (workspace, base_python) = match (
            descriptor.schema_version,
            descriptor.workspace,
            descriptor.base_python,
        ) {
            (1, Some(workspace), Some(base_python)) => (workspace, base_python),
            (2, None, None) => {
                let installation = installation.canonicalize().ok()?;
                let workspace = installation.join("local-runtime").canonicalize().ok()?;
                let base_python = workspace.join("python/python.exe").canonicalize().ok()?;
                if !workspace.starts_with(&installation) || !base_python.starts_with(&workspace) {
                    return None;
                }
                (workspace, base_python)
            }
            (3, None, None) if descriptor.distribution_mode.as_deref() == Some("slim") => {
                let hydrated = crate::runtime_distribution::default_runtimes_dir()
                    .join("local-runtime")
                    .canonicalize()
                    .ok()?;
                let base_python = hydrated.join("python/python.exe").canonicalize().ok()?;
                if !base_python.starts_with(&hydrated) {
                    return None;
                }
                (hydrated, base_python)
            }
            _ => return None,
        };
        if local_disk(&workspace)
            && workspace.is_dir()
            && local_disk(&base_python)
            && base_python.is_file()
        {
            Some(Self {
                workspace,
                base_python,
            })
        } else {
            None
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn write_descriptor(installation: &Path, value: serde_json::Value) {
        fs::write(
            installation.join("local-workers.json"),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn existing_workstation_deployment_keeps_its_absolute_paths() {
        let installation = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let python = workspace.path().join("python.exe");
        fs::write(&python, []).unwrap();
        write_descriptor(
            installation.path(),
            json!({"schema_version": 1, "workspace": workspace.path(), "base_python": python}),
        );
        let deployment = InstalledWorkers::load(installation.path()).unwrap();
        assert_eq!(deployment.workspace, workspace.path());
        assert_eq!(deployment.base_python, python);
    }

    #[test]
    fn portable_deployment_requires_its_packaged_interpreter() {
        let installation = tempfile::tempdir().unwrap();
        let runtime = installation.path().join("local-runtime");
        let python = runtime.join("python/python.exe");
        write_descriptor(installation.path(), json!({"schema_version": 2}));
        assert!(InstalledWorkers::load(installation.path()).is_none());

        fs::create_dir_all(python.parent().unwrap()).unwrap();
        fs::write(&python, []).unwrap();
        let deployment = InstalledWorkers::load(installation.path()).unwrap();
        assert_eq!(deployment.workspace, runtime.canonicalize().unwrap());
        assert_eq!(deployment.base_python, python.canonicalize().unwrap());

        write_descriptor(
            installation.path(),
            json!({"schema_version": 2, "workspace": runtime, "base_python": python}),
        );
        assert!(InstalledWorkers::load(installation.path()).is_none());
    }
}
