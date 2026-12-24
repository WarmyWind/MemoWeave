//! Native selection yields immutable, bounded RAM bytes. No path/byte grant is
//! deserializable, no staged name/body enters SQLCipher, and nothing is parsed
//! or adopted before a separate explicit purpose command.
use memoweave_desktop::{ImportSelection, UiError, error};
use memoweave_domain::RunId;
use memoweave_ingestion::importers::ImportFormat;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::Read,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HANDLE},
        Storage::FileSystem::{
            FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            GetDriveTypeW, GetFinalPathNameByHandleW,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE},
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
            FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    },
    core::w,
};
use zeroize::{Zeroize, Zeroizing};
const MAX_TOTAL: usize = 128 << 20;
const TTL: Duration = Duration::from_secs(600);
fn unavailable() -> UiError {
    error(
        "import_selection_unavailable",
        "无法读取所选文件，请检查本地文件后重试。",
    )
}
fn invalid() -> UiError {
    error(
        "import_selection_invalid",
        "请选择支持格式的本地普通文件，并核对文件大小。",
    )
}
fn local(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
}
fn format(path: &Path) -> Result<(ImportFormat, &'static str), UiError> {
    Ok(
        match path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "txt" | "csv" | "tsv" | "json" | "yaml" | "yml" | "log" | "ini" | "toml" | "xml"
            | "html" | "htm" => (ImportFormat::Txt, "text/plain"),
            "md" | "markdown" => (ImportFormat::Markdown, "text/markdown"),
            "docx" => (
                ImportFormat::Docx,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
            "xlsx" => (
                ImportFormat::Xlsx,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            "pptx" => (
                ImportFormat::Pptx,
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ),
            "pdf" => (ImportFormat::Pdf, "application/pdf"),
            "wav" => (ImportFormat::Wav, "audio/wav"),
            "mp3" => (ImportFormat::Mp3, "audio/mpeg"),
            "flac" => (ImportFormat::Flac, "audio/flac"),
            "ogg" | "opus" => (ImportFormat::OggOpus, "audio/ogg"),
            "png" => (ImportFormat::Png, "image/png"),
            "jpg" | "jpeg" => (ImportFormat::Jpeg, "image/jpeg"),
            _ => return Err(invalid()),
        },
    )
}
pub struct SelectedImport {
    pub(crate) name: String,
    pub(crate) bytes: Zeroizing<Vec<u8>>,
    pub(crate) sha256: String,
    pub(crate) format: ImportFormat,
    pub(crate) mime: &'static str,
    captured_at: memoweave_domain::TimeMark,
    pub(crate) modified_at: Option<memoweave_domain::TimeMark>,
}
impl Drop for SelectedImport {
    fn drop(&mut self) {
        self.name.zeroize();
    }
}
impl SelectedImport {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn format(&self) -> ImportFormat {
        self.format
    }
    pub fn mime(&self) -> &str {
        self.mime
    }
    pub fn captured_at(&self) -> &memoweave_domain::TimeMark {
        &self.captured_at
    }
    /// Trusted native adapter/test boundary only. No IPC path parameter exists.
    pub fn open(path: &Path) -> Result<Self, UiError> {
        Self::open_within(path,None)
    }
    /// Stage an explicitly user-dropped file payload from the WebView drag-and-drop handler.
    pub fn from_dropped_bytes(raw_name: &str, raw_bytes: Vec<u8>) -> Result<Self, UiError> {
        let trimmed = raw_name.trim();
        let file_name = Path::new(trimmed)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|n| {
                !n.is_empty()
                    && n.len() <= 255
                    && !n.contains(':')
                    && !n.contains('/')
                    && !n.contains('\\')
                    && !n.chars().any(char::is_control)
            })
            .ok_or_else(invalid)?
            .to_owned();
        let (format, mime) = format(Path::new(&file_name))?;
        if raw_bytes.is_empty() || raw_bytes.len() > format.byte_limit().min(12 << 20) {
            return Err(invalid());
        }
        let bytes = Zeroizing::new(raw_bytes);
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        Ok(Self {
            name: file_name,
            bytes,
            sha256,
            format,
            mime,
            captured_at: memoweave_domain::TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 0,
            },
            modified_at: None,
        })
    }
    pub(crate) fn open_within(path:&Path,root:Option<&Path>) -> Result<Self,UiError> {
        if !local(path) {
            return Err(invalid());
        }
        let (format, mime) = format(path)?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|n| n.len() <= 1024 && !n.contains(':') && !n.chars().any(char::is_control))
            .ok_or_else(invalid)?
            .to_owned();
        let link_meta = std::fs::symlink_metadata(path).map_err(|_| unavailable())?;
        if link_meta.file_type().is_symlink() || !link_meta.is_file() {
            return Err(invalid());
        }
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
            .open(path)
            .map_err(|_| unavailable())?;
        let metadata = file.metadata().map_err(|_| unavailable())?;
        if !metadata.is_file()
            || metadata.len() == 0
            || metadata.len() > format.byte_limit() as u64
        {
            return Err(invalid());
        }
        let mut final_name = vec![0u16; 32768];
        let len = unsafe {
            GetFinalPathNameByHandleW(
                HANDLE(file.as_raw_handle()),
                &mut final_name,
                FILE_NAME_NORMALIZED,
            )
        } as usize;
        if len == 0 || len >= final_name.len() {
            return Err(unavailable());
        }
        let final_path = PathBuf::from(std::ffi::OsString::from_wide(&final_name[..len]));
        if !local(&final_path) {
            return Err(invalid());
        }
        if root.is_some_and(|root| !crate::native_batch::path_within_root(&final_path, root)) {
            return Err(invalid());
        }
        let modified_at=metadata.modified().ok().map(|time|memoweave_domain::TimeMark{utc:chrono::DateTime::<chrono::Utc>::from(time),original_timezone:"UTC".into(),uncertainty_ms:0});
        let root = final_path
            .components()
            .next()
            .ok_or_else(invalid)?
            .as_os_str()
            .to_string_lossy()
            .to_string()
            + "\\";
        let drive: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
        let drive_type = unsafe { GetDriveTypeW(windows::core::PCWSTR(drive.as_ptr())) };
        if drive_type != DRIVE_FIXED && drive_type != DRIVE_REMOVABLE {
            return Err(invalid());
        }
        let mut bytes = Zeroizing::new(Vec::with_capacity(metadata.len() as usize));
        file.take(format.byte_limit() as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unavailable())?;
        if bytes.len() != metadata.len() as usize || bytes.len() > format.byte_limit() {
            return Err(invalid());
        }
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        Ok(Self {
            name,
            bytes,
            sha256,
            format,
            mime,
            captured_at: memoweave_domain::TimeMark {
                utc: chrono::Utc::now(),
                original_timezone: "Asia/Shanghai".into(),
                uncertainty_ms: 0,
            },
            modified_at,
        })
    }
}
fn choose() -> Result<Option<SelectedImport>, UiError> {
    // A fresh STA owns the modal dialog; no COM object crosses threads.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|_| unavailable())?;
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
            .map_err(|_| unavailable())?;
    unsafe {
        dialog
            .SetOptions(
                dialog.GetOptions().map_err(|_| unavailable())?
                    | FOS_FORCEFILESYSTEM
                    | FOS_FILEMUSTEXIST
                    | FOS_PATHMUSTEXIST
                    | FOS_DONTADDTORECENT
                    | FOS_NOCHANGEDIR,
            )
            .map_err(|_| unavailable())?;
        dialog
            .SetTitle(w!("选择交给织记的资料"))
            .map_err(|_| unavailable())?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC{pszName:w!("工作文档、音频和图片"),pszSpec:w!("*.txt;*.md;*.markdown;*.docx;*.xlsx;*.pptx;*.pdf;*.csv;*.json;*.yaml;*.yml;*.log;*.wav;*.mp3;*.flac;*.ogg;*.opus;*.png;*.jpg;*.jpeg")}]).map_err(|_|unavailable())?;
        if let Err(e) = dialog.Show(None) {
            if e.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(unavailable());
        }
        let item = dialog.GetResult().map_err(|_| unavailable())?;
        let name = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|_| unavailable())?;
        let value = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        let path = PathBuf::from(value.map_err(|_| invalid())?);
        SelectedImport::open(&path).map(Some)
    }
}
struct Entry {
    file: SelectedImport,
    deadline: Instant,
}
#[derive(Default)]
struct State {
    entries: BTreeMap<RunId, Entry>,
    stopping: bool,
}
pub struct ImportStaging {
    state: Arc<(Mutex<State>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
    choosing: AtomicBool,
}
impl ImportStaging {
    pub fn new() -> Result<Self, UiError> {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let shared = state.clone();
        let worker = std::thread::Builder::new()
            .name("import-staging-expiry".into())
            .spawn(move || {
                let (lock, wake) = &*shared;
                let Ok(mut state) = lock.lock() else {
                    return;
                };
                loop {
                    state.entries.retain(|_, e| e.deadline > Instant::now());
                    if state.stopping {
                        state.entries.clear();
                        break;
                    }
                    let Ok((next, _)) = wake.wait_timeout(state, Duration::from_secs(1)) else {
                        break;
                    };
                    state = next;
                }
            })
            .map_err(|_| unavailable())?;
        Ok(Self {
            state,
            worker: Mutex::new(Some(worker)),
            choosing: AtomicBool::new(false),
        })
    }
    pub fn choose(&self) -> Result<Option<ImportSelection>, UiError> {
        if self.choosing.swap(true, Ordering::AcqRel) {
            return Err(error("import_picker_busy", "文件选择窗口已经打开。"));
        }
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release)
            }
        }
        let _reset = Reset(&self.choosing);
        std::thread::spawn(choose)
            .join()
            .map_err(|_| unavailable())??
            .map(|file| self.stage(file))
            .transpose()
    }
    pub fn stage(&self, file: SelectedImport) -> Result<ImportSelection, UiError> {
        let mut state = self.state.0.lock().map_err(|_| unavailable())?;
        state.entries.retain(|_, e| e.deadline > Instant::now());
        if state.stopping
            || state.entries.len() >= 8
            || state
                .entries
                .values()
                .map(|e| e.file.bytes.len())
                .sum::<usize>()
                + file.bytes.len()
                > MAX_TOTAL
        {
            return Err(error(
                "import_staging_full",
                "待处理资料已达上限，请移除部分资料后重试。",
            ));
        }
        let id = RunId::new();
        let selection = ImportSelection {
            id,
            name: file.name.clone(),
            bytes: file.bytes.len() as u64,
            format: serde_json::to_value(file.format)
                .map_err(|_| invalid())?
                .as_str()
                .ok_or_else(invalid)?
                .into(),
            expires_in_seconds: TTL.as_secs(),
        };
        state.entries.insert(
            id,
            Entry {
                file,
                deadline: Instant::now() + TTL,
            },
        );
        self.state.1.notify_all();
        Ok(selection)
    }
    pub(crate) fn selected_bytes(&self, id: RunId) -> Result<u64, UiError> {
        let state = self.state.0.lock().map_err(|_| unavailable())?;
        state.entries.get(&id).filter(|e| e.deadline > Instant::now())
            .map(|e| e.file.bytes.len() as u64)
            .ok_or_else(selection_expired)
    }
    pub fn take(&self, id: RunId) -> Result<SelectedImport, UiError> {
        let mut state = self.state.0.lock().map_err(|_| unavailable())?;
        state.entries.retain(|_, e| e.deadline > Instant::now());
        state.entries.remove(&id).map(|e| e.file).ok_or_else(selection_expired)
    }
    pub fn discard(&self, id: RunId) -> Result<(), UiError> {
        let mut state = self.state.0.lock().map_err(|_| unavailable())?;
        state.entries.remove(&id);
        Ok(())
    }
}
fn selection_expired() -> UiError {
    error(
        "import_selection_expired",
        "所选资料已移除或到期，请重新选择。",
    )
}
impl Drop for ImportStaging {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.0.lock() {
            state.stopping = true;
            self.state.1.notify_all();
        }
        if let Ok(mut worker) = self.worker.lock()
            && let Some(worker) = worker.take()
        {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_bytes_are_frozen_single_use_bounded_and_physically_expired_without_a_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.txt");
        std::fs::write(&path, b"authored staging bytes").unwrap();
        let stage = ImportStaging::new().unwrap();
        let picked = SelectedImport::open(&path).unwrap();
        let digest = picked.sha256().to_owned();
        assert_eq!(picked.mime(), "text/plain");
        let selected = stage.stage(picked).unwrap();
        std::fs::write(&path, b"changed after selection").unwrap();
        let owned = stage.take(selected.id).unwrap();
        assert_eq!(owned.bytes(), b"authored staging bytes");
        assert_eq!(owned.sha256(), digest);
        assert!(stage.take(selected.id).is_err());
        for _ in 0..8 {
            stage.stage(SelectedImport::open(&path).unwrap()).unwrap();
        }
        assert!(stage.stage(SelectedImport::open(&path).unwrap()).is_err());
        {
            let mut state = stage.state.0.lock().unwrap();
            for entry in state.entries.values_mut() {
                entry.deadline = Instant::now() - Duration::from_secs(1);
            }
            stage.state.1.notify_all();
        }
        let until = Instant::now() + Duration::from_secs(3);
        while !stage.state.0.lock().unwrap().entries.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(stage.state.0.lock().unwrap().entries.is_empty());
        let last = stage.stage(SelectedImport::open(&path).unwrap()).unwrap();
        stage.discard(last.id).unwrap();
        stage.discard(last.id).unwrap();
        assert!(stage.take(last.id).is_err());
        let shared = stage.state.clone();
        drop(stage);
        assert!(shared.0.lock().unwrap().stopping);
        assert!(shared.0.lock().unwrap().entries.is_empty());
    }
    #[test]
    fn actual_native_file_checks_reject_unsupported_oversize_empty_ads_and_reparse_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let txt = dir.path().join("input.txt");
        std::fs::write(&txt, b"real selected bytes").unwrap();
        assert!(SelectedImport::open(Path::new("relative.txt")).is_err());
        assert!(SelectedImport::open(Path::new("\\\\server\\share\\input.txt")).is_err());
        assert!(SelectedImport::open(dir.path()).is_err());
        let empty = dir.path().join("empty.txt");
        std::fs::write(&empty, []).unwrap();
        assert!(SelectedImport::open(&empty).is_err());
        let script = dir.path().join("input.ps1");
        std::fs::write(&script, b"no execution").unwrap();
        assert!(SelectedImport::open(&script).is_err());
        let huge = dir.path().join("large.pdf");
        std::fs::File::create(&huge)
            .unwrap()
            .set_len(16 * 1024 * 1024 + 1)
            .unwrap();
        assert!(SelectedImport::open(&huge).is_err());
        let ads = PathBuf::from(format!("{}:side.txt", txt.display()));
        std::fs::write(&ads, b"alternate stream").unwrap();
        assert!(SelectedImport::open(&ads).is_err());
        let link = dir.path().join("link.txt");
        std::os::windows::fs::symlink_file(&txt, &link).unwrap();
        assert!(SelectedImport::open(&link).is_err());
        assert_eq!(std::fs::read(&txt).unwrap(), b"real selected bytes");
    }
}
