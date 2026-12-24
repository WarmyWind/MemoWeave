//! Native multi-file/folder selection. Frozen bytes are not import permission.
use crate::native_import::SelectedImport;
use memoweave_desktop::{
    BatchFileAlias, BatchFileSelection, BatchSelection, BatchSelectionIssue, UiError, error,
};
use memoweave_domain::{RunId, Validate};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::OpenOptions,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HANDLE},
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
            FILE_SHARE_WRITE, GetFinalPathNameByHandleW,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            FOS_ALLOWMULTISELECT, FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
            FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    },
    core::w,
};
const MAX_FILES: usize = 1000;
const MAX_SCAN_ENTRIES: usize = 16384;
const MAX_BYTES: usize = 128 << 20;

pub(crate) fn path_within_root(child: &Path, root: &Path) -> bool {
    let child_clean = strip_verbatim_prefix(child);
    let root_clean = strip_verbatim_prefix(root);
    let mut c_iter = child_clean.components();
    for r in root_clean.components() {
        let Some(c) = c_iter.next() else {
            return false;
        };
        if !c
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&r.as_os_str().to_string_lossy())
        {
            return false;
        }
    }
    true
}
fn invalid() -> UiError {
    error(
        "batch_selection_unavailable",
        "无法读取这批资料，请检查本地目录、文件与大小后重试。",
    )
}
pub struct FrozenBatch {
    pub preview: BatchSelection,
    files: BTreeMap<RunId, SelectedImport>,
    accepted_paths: Vec<PathBuf>,
}
struct BatchEntry {
    batch: FrozenBatch,
    deadline: std::time::Instant,
}
#[derive(Default)]
struct PoolState {
    entries: BTreeMap<RunId, BatchEntry>,
    stopping: bool,
}
pub struct BatchStaging {
    state: std::sync::Arc<(std::sync::Mutex<PoolState>, std::sync::Condvar)>,
    worker: Option<std::thread::JoinHandle<()>>,
    choosing: std::sync::atomic::AtomicBool,
}
impl BatchStaging {
    pub fn new() -> Result<Self, UiError> {
        let state = std::sync::Arc::new((
            std::sync::Mutex::new(PoolState::default()),
            std::sync::Condvar::new(),
        ));
        let shared = state.clone();
        let worker = std::thread::Builder::new()
            .name("batch-staging-expiry".into())
            .spawn(move || {
                let (lock, wake) = &*shared;
                let Ok(mut state) = lock.lock() else { return };
                loop {
                    state
                        .entries
                        .retain(|_, e| e.deadline > std::time::Instant::now());
                    if state.stopping {
                        state.entries.clear();
                        break;
                    }
                    let Ok((next, _)) = wake.wait_timeout(state, std::time::Duration::from_secs(1))
                    else {
                        break;
                    };
                    state = next;
                }
            })
            .map_err(|_| invalid())?;
        Ok(Self {
            state,
            worker: Some(worker),
            choosing: std::sync::atomic::AtomicBool::new(false),
        })
    }
    pub fn choose(&self, folder: bool) -> Result<Option<BatchSelection>, UiError> {
        use std::sync::atomic::Ordering;
        if self.choosing.swap(true, Ordering::AcqRel) {
            return Err(error("batch_picker_busy", "文件选择窗口已经打开。"));
        }
        struct Reset<'a>(&'a std::sync::atomic::AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release)
            }
        }
        let _reset = Reset(&self.choosing);
        choose_batch(folder)?
            .map(|batch| self.stage(batch))
            .transpose()
    }
    pub fn stage(&self, batch: FrozenBatch) -> Result<BatchSelection, UiError> {
        batch.preview.validate().map_err(|_| invalid())?;
        let mut state = self.state.0.lock().map_err(|_| invalid())?;
        state
            .entries
            .retain(|_, e| e.deadline > std::time::Instant::now());
        if state.stopping
            || state.entries.len() >= 2
            || state
                .entries
                .values()
                .map(|e| e.batch.preview.total_bytes)
                .sum::<u64>()
                + batch.preview.total_bytes
                > MAX_BYTES as u64
        {
            return Err(error(
                "batch_staging_full",
                "待处理批次已达上限，请先处理或移除现有批次。",
            ));
        }
        let preview = batch.preview.clone();
        state.entries.insert(
            preview.id,
            BatchEntry {
                batch,
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(600),
            },
        );
        self.state.1.notify_all();
        Ok(preview)
    }
    pub fn preview(&self, id: RunId) -> Result<BatchSelection, UiError> {
        let mut state = self.state.0.lock().map_err(|_| invalid())?;
        state
            .entries
            .retain(|_, e| e.deadline > std::time::Instant::now());
        let e = state.entries.get(&id).ok_or_else(invalid)?;
        let mut p = e.batch.preview.clone();
        p.expires_in_seconds = e
            .deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_secs();
        Ok(p)
    }
    pub fn take_file(&self, batch: RunId, id: RunId) -> Result<SelectedImport, UiError> {
        let mut state = self.state.0.lock().map_err(|_| invalid())?;
        state
            .entries
            .retain(|_, e| e.deadline > std::time::Instant::now());
        state
            .entries
            .get_mut(&batch)
            .ok_or_else(invalid)?
            .batch
            .take(id)
    }
    pub fn discard(&self, id: RunId) -> Result<(), UiError> {
        self.state
            .0
            .lock()
            .map_err(|_| invalid())?
            .entries
            .remove(&id);
        Ok(())
    }
}
impl Drop for BatchStaging {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.0.lock() {
            state.stopping = true;
            self.state.1.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl FrozenBatch {
    /// Trusted native boundary only; no IPC accepts these filesystem paths.
    pub fn from_files(paths: &[PathBuf]) -> Result<Self, UiError> {
        if paths.is_empty() || paths.len() > MAX_FILES {
            return Err(invalid());
        }
        let items = paths.iter().cloned().map(|p| (p, None)).collect();
        Self::freeze(items, &[], vec![], false)
    }
    pub fn from_directory(path: &Path) -> Result<Self, UiError> {
        Self::from_directories(&[path.to_path_buf()])
    }
    pub fn from_directories(paths: &[PathBuf]) -> Result<Self, UiError> {
        if paths.is_empty() || paths.len() > MAX_FILES {
            return Err(invalid());
        }
        let mut items = vec![];
        let mut roots = vec![];
        let mut issues = vec![];
        let mut truncated = false;
        let mut scanned = 0usize;
        // Keep directory handles until every selected byte is frozen; a rename
        // or reparse replacement cannot move traversal outside the selected root.
        let mut guards = vec![];
        for path in paths {
            if !path.is_absolute()
                || !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
            {
                return Err(invalid());
            }
            let root = locked_directory(path)?;
            let canonical = final_path(&root)?;
            let root_idx = roots.len();
            roots.push(canonical.clone());
            guards.push(root);
            let mut queue = VecDeque::from([(canonical.clone(), 0usize)]);
            while let Some((directory, depth)) = queue.pop_front() {
                let entries = match std::fs::read_dir(&directory) {
                    Ok(entries) => entries,
                    Err(_) if depth > 0 => {
                        issues.push(BatchSelectionIssue {
                            name: label(&directory),
                            code: "directory_unreadable".into(),
                        });
                        continue;
                    }
                    Err(_) => return Err(invalid()),
                };
                let mut names = vec![];
                for entry in entries {
                    if scanned >= MAX_SCAN_ENTRIES {
                        truncated = true;
                        break;
                    }
                    scanned += 1;
                    match entry {
                        Ok(e) => names.push(e.path()),
                        Err(_) => issues.push(BatchSelectionIssue {
                            name: "无法读取的目录条目".into(),
                            code: "entry_unreadable".into(),
                        }),
                    }
                }
                names.sort();
                for child in names {
                    let name = label(&child);
                    let Ok(metadata) = std::fs::symlink_metadata(&child) else {
                        issues.push(BatchSelectionIssue {
                            name,
                            code: "entry_unreadable".into(),
                        });
                        continue;
                    };
                    if metadata.file_type().is_symlink() {
                        issues.push(BatchSelectionIssue {
                            name,
                            code: "link_not_followed".into(),
                        });
                        continue;
                    }
                    if metadata.is_dir() {
                        if depth >= 16 {
                            issues.push(BatchSelectionIssue {
                                name,
                                code: "depth_limit".into(),
                            });
                            truncated = true;
                            continue;
                        }
                        match locked_directory(&child) {
                            Ok(guard) => {
                                let current = final_path(&guard)?;
                                if !path_within_root(&current, &canonical) {
                                    return Err(invalid());
                                }
                                guards.push(guard);
                                queue.push_back((current, depth + 1));
                            }
                            Err(_) => issues.push(BatchSelectionIssue {
                                name,
                                code: "directory_unreadable".into(),
                            }),
                        }
                    } else if metadata.is_file() {
                        if items.len() == MAX_FILES {
                            truncated = true;
                            break;
                        }
                        items.push((child, Some(root_idx)));
                    }
                }
                if truncated && (items.len() >= MAX_FILES || scanned >= MAX_SCAN_ENTRIES) {
                    break;
                }
            }
            if truncated && (items.len() >= MAX_FILES || scanned >= MAX_SCAN_ENTRIES) {
                break;
            }
        }
        let result = Self::freeze(items, &roots, issues, truncated);
        drop(guards);
        result
    }
    fn freeze(
        items: Vec<(PathBuf, Option<usize>)>,
        roots: &[PathBuf],
        mut issues: Vec<BatchSelectionIssue>,
        mut truncated: bool,
    ) -> Result<Self, UiError> {
        let candidate_files = items.len() as u32;
        let mut duplicate_files = 0;
        let mut files = BTreeMap::new();
        let mut accepted_paths = Vec::new();
        let mut preview = vec![];
        let mut hashes = BTreeMap::<String, usize>::new();
        let mut bytes = 0;
        for (path, root_idx) in items {
            let root = root_idx.and_then(|i| roots.get(i).map(PathBuf::as_path));
            let root_folder = root.and_then(|r| {
                r.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|n| !n.is_empty())
            });
            let display = root
                .and_then(|root| path.strip_prefix(root).ok())
                .map(|p| {
                    let rel = match &root_folder {
                        Some(folder) => Path::new(folder).join(p),
                        None => p.to_path_buf(),
                    };
                    rel.to_string_lossy()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(1024)
                        .collect::<String>()
                })
                .unwrap_or_else(|| label(&path));
            let fs_path = verbatim_fs_path(&path);
            if std::fs::symlink_metadata(&fs_path)
                .is_ok_and(|m| m.len() > MAX_BYTES.saturating_sub(bytes) as u64)
            {
                issues.push(BatchSelectionIssue {
                    name: display,
                    code: "batch_bytes_limit".into(),
                });
                truncated = true;
                continue;
            }
            let file = match SelectedImport::open_within(&fs_path, root) {
                Ok(file) => file,
                Err(e) => {
                    issues.push(BatchSelectionIssue {
                        name: label(&path),
                        code: e.code,
                    });
                    continue;
                }
            };
            if let Some(&at) = hashes.get(file.sha256()) {
                let item: &mut BatchFileSelection = &mut preview[at];
                duplicate_files += 1;
                if !item.aliases.iter().any(|n| n.name == display) && item.name != display {
                    item.aliases.push(BatchFileAlias {
                        name: display,
                        modified_at: file.modified_at.clone(),
                    });
                }
                accepted_paths.push(path);
                continue;
            }
            if bytes + file.bytes().len() > MAX_BYTES {
                issues.push(BatchSelectionIssue {
                    name: label(&path),
                    code: "batch_bytes_limit".into(),
                });
                truncated = true;
                continue;
            }
            bytes += file.bytes().len();
            let id = RunId::new();
            let format = serde_json::to_value(file.format())
                .map_err(|_| invalid())?
                .as_str()
                .ok_or_else(invalid)?
                .to_owned();
            let item = BatchFileSelection {
                id,
                name: display,
                bytes: file.bytes().len() as u64,
                format,
                sha256: file.sha256().into(),
                modified_at: file.modified_at.clone(),
                aliases: vec![],
            };
            hashes.insert(file.sha256().into(), preview.len());
            preview.push(item);
            files.insert(id, file);
            accepted_paths.push(path);
        }
        Ok(Self {
            preview: BatchSelection {
                id: RunId::new(),
                files: preview,
                candidate_files,
                duplicate_files,
                issues,
                truncated,
                total_bytes: bytes as u64,
                expires_in_seconds: 600,
            },
            files,
            accepted_paths,
        })
    }
    pub fn take(&mut self, id: RunId) -> Result<SelectedImport, UiError> {
        self.files.remove(&id).ok_or_else(invalid)
    }
    pub fn pending(&self) -> usize {
        self.files.len()
    }
    pub(crate) fn accepted_paths(&self) -> &[PathBuf] {
        &self.accepted_paths
    }
}
fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect()
}
fn locked_directory(path: &Path) -> Result<std::fs::File, UiError> {
    use std::os::windows::fs::OpenOptionsExt;
    let fs_path = verbatim_fs_path(path);
    let link_meta = std::fs::symlink_metadata(&fs_path).map_err(|_| invalid())?;
    if !link_meta.is_dir() || link_meta.file_type().is_symlink() {
        return Err(invalid());
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(&fs_path)
        .map_err(|_| invalid())?;
    let metadata = file.metadata().map_err(|_| invalid())?;
    if !metadata.is_dir() {
        return Err(invalid());
    }
    Ok(file)
}
fn final_path(file: &std::fs::File) -> Result<PathBuf, UiError> {
    let mut buffer = vec![0u16; 32768];
    let n = unsafe {
        GetFinalPathNameByHandleW(
            HANDLE(file.as_raw_handle()),
            &mut buffer,
            FILE_NAME_NORMALIZED,
        )
    } as usize;
    if n == 0 || n >= buffer.len() {
        return Err(invalid());
    }
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..n]));
    if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(invalid());
    }
    Ok(path)
}
/// Validate an existing user-selected local directory (no junctions/network shares),
/// returning the Windows verbatim (`\\?\`) path for long-path-safe filesystem traversal.
pub(crate) fn validate_local_directory_verbatim(path: &Path) -> Result<PathBuf, UiError> {
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(invalid());
    }
    let guard = locked_directory(path)?;
    let resolved = final_path(&guard)?;
    drop(guard);
    Ok(resolved)
}
/// Validate an existing user-selected local directory (no junctions/network shares),
/// returning a clean display path without the Windows `\\?\` verbatim prefix.
pub fn validate_local_directory(path: &Path) -> Result<PathBuf, UiError> {
    validate_local_directory_verbatim(path).map(|resolved| strip_verbatim_prefix(&resolved))
}
/// Convert an absolute Windows disk path to a normalized `\\?\` verbatim path so
/// Win32 filesystem calls work reliably even beyond the 260-character MAX_PATH limit.
pub(crate) fn verbatim_fs_path(path: &Path) -> PathBuf {
    use std::path::{Component, Prefix};
    let mut comps = path.components();
    match comps.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::VerbatimDisk(_) => path.to_path_buf(),
            Prefix::Disk(drive) => {
                let mut segments: Vec<&std::ffi::OsStr> = Vec::new();
                for c in comps {
                    match c {
                        Component::RootDir | Component::CurDir => {}
                        Component::ParentDir => {
                            segments.pop();
                        }
                        Component::Normal(seg) => segments.push(seg),
                        Component::Prefix(_) => {}
                    }
                }
                let drive_char = (drive as char).to_ascii_uppercase();
                let mut out = std::ffi::OsString::from(format!(r"\\?\{drive_char}:\"));
                for (idx, seg) in segments.into_iter().enumerate() {
                    if idx > 0 {
                        out.push(r"\");
                    }
                    out.push(seg);
                }
                PathBuf::from(out)
            }
            _ => path.to_path_buf(),
        },
        _ => path.to_path_buf(),
    }
}
pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.starts_with(&[92, 92, 63, 92]) && wide.get(5) == Some(&58) {
        PathBuf::from(std::ffi::OsString::from_wide(&wide[4..]))
    } else {
        path.to_path_buf()
    }
}
pub(crate) fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{stripped}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_owned()
    } else {
        raw.into_owned()
    }
}
/// Open a native folder picker on an STA thread and return a verified local directory.
pub fn choose_local_directory(title: &str) -> Result<Option<PathBuf>, UiError> {
    let title = title.to_owned();
    std::thread::spawn(move || choose_local_directory_on_sta(&title))
        .join()
        .map_err(|_| invalid())?
}
fn choose_local_directory_on_sta(title: &str) -> Result<Option<PathBuf>, UiError> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| invalid())?;
    }
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    let _com = Com;
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| invalid())?;
    let wide_title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    unsafe {
        dialog
            .SetOptions(
                dialog.GetOptions().map_err(|_| invalid())?
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_DONTADDTORECENT
                    | FOS_NOCHANGEDIR
                    | FOS_PICKFOLDERS,
            )
            .map_err(|_| invalid())?;
        dialog
            .SetTitle(windows::core::PCWSTR(wide_title.as_ptr()))
            .map_err(|_| invalid())?;
        if let Err(e) = dialog.Show(None) {
            if e.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(invalid());
        }
        let item = dialog.GetResult().map_err(|_| invalid())?;
        let name = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|_| invalid())?;
        let value = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        let path = PathBuf::from(value.map_err(|_| invalid())?);
        validate_local_directory(&path).map(Some)
    }
}
/// Fresh STA; selected native paths remain inside Core.
pub fn choose_batch(folder: bool) -> Result<Option<FrozenBatch>, UiError> {
    std::thread::spawn(move || choose_on_sta(folder))
        .join()
        .map_err(|_| invalid())?
}
fn choose_on_sta(folder: bool) -> Result<Option<FrozenBatch>, UiError> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| invalid())?;
    }
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    let _com = Com;
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }
            .map_err(|_| invalid())?;
    unsafe {
        let extra = if folder {
            FOS_PICKFOLDERS | FOS_ALLOWMULTISELECT
        } else {
            FOS_ALLOWMULTISELECT
        };
        dialog
            .SetOptions(
                dialog.GetOptions().map_err(|_| invalid())?
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_DONTADDTORECENT
                    | FOS_NOCHANGEDIR
                    | extra,
            )
            .map_err(|_| invalid())?;
        dialog
            .SetTitle(if folder {
                w!("选择工作资料文件夹")
            } else {
                w!("选择工作资料文件")
            })
            .map_err(|_| invalid())?;
        if let Err(e) = dialog.Show(None) {
            if e.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(invalid());
        }
        let results = dialog.GetResults().map_err(|_| invalid())?;
        let count = results.GetCount().map_err(|_| invalid())?;
        if count == 0 || count > MAX_FILES as u32 {
            return Err(invalid());
        }
        let mut paths = vec![];
        for index in 0..count {
            let item = results.GetItemAt(index).map_err(|_| invalid())?;
            let name = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|_| invalid())?;
            let value = name.to_string();
            CoTaskMemFree(Some(name.0.cast()));
            paths.push(PathBuf::from(value.map_err(|_| invalid())?));
        }
        if folder {
            FrozenBatch::from_directories(&paths).map(Some)
        } else {
            FrozenBatch::from_files(&paths).map(Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_pool_expiry_is_physical_without_a_read_and_unknown_ids_cannot_adopt() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("note.md"), b"explicit batch lifetime").unwrap();
        let pool = BatchStaging::new().unwrap();
        let selected = pool
            .stage(FrozenBatch::from_directory(dir.path()).unwrap())
            .unwrap();
        assert_eq!(pool.preview(selected.id).unwrap().files.len(), 1);
        assert!(pool.take_file(RunId::new(), selected.files[0].id).is_err());
        {
            let mut state = pool.state.0.lock().unwrap();
            state.entries.get_mut(&selected.id).unwrap().deadline =
                std::time::Instant::now() - std::time::Duration::from_secs(1);
            pool.state.1.notify_all();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !pool.state.0.lock().unwrap().entries.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(pool.preview(selected.id).is_err());
    }

    #[test]
    fn long_windows_paths_validate_cleanly_without_leaking_verbatim_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let mut deep = dir.path().to_path_buf();
        for i in 0..6 {
            deep.push(format!("segment_{i:02}_{}", "a".repeat(40)));
        }
        assert!(
            deep.to_string_lossy().len() > 260,
            "test path should exceed 260 chars: {}",
            deep.to_string_lossy().len()
        );
        let deep_verbatim = verbatim_fs_path(&deep);
        std::fs::create_dir_all(&deep_verbatim).unwrap();
        let deep_file = deep.join("deep_note.md");
        std::fs::write(verbatim_fs_path(&deep_file), b"long path note content").unwrap();

        let display = validate_local_directory(&deep).unwrap();
        assert!(
            !display.to_string_lossy().starts_with(r"\\?\"),
            "display path must not leak verbatim prefix: {}",
            display.display()
        );
        let verbatim = validate_local_directory_verbatim(&deep).unwrap();
        assert!(
            verbatim.to_string_lossy().starts_with(r"\\?\"),
            "verbatim path must keep prefix for Win32 traversal: {}",
            verbatim.display()
        );
        assert!(path_within_root(&verbatim.join("deep_note.md"), &display));

        let frozen = FrozenBatch::from_files(&[deep_file.clone()]).unwrap();
        assert_eq!(frozen.preview.files.len(), 1);
        assert_eq!(frozen.accepted_paths(), &[deep_file]);
    }
}
