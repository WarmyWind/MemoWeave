use memoweave_desktop::{UiError, error};
use std::path::PathBuf;

fn unavailable() -> UiError {
    error(
        "report_output_picker_unavailable",
        "暂时无法打开文件夹选择器，请稍后重试。",
    )
}

#[cfg(windows)]
pub(super) fn choose() -> Result<Option<PathBuf>, UiError> {
    choose_with_title("选择工作汇报导出文件夹")
}

#[cfg(windows)]
pub(crate) fn choose_with_title(title: &'static str) -> Result<Option<PathBuf>, UiError> {
    std::thread::Builder::new()
        .name("native-folder-picker".into())
        .spawn(move || choose_on_sta(title))
        .map_err(|_| unavailable())?
        .join()
        .map_err(|_| unavailable())?
}

#[cfg(not(windows))]
pub(super) fn choose() -> Result<Option<PathBuf>, UiError> {
    Err(unavailable())
}

#[cfg(windows)]
fn choose_on_sta(title: &str) -> Result<Option<PathBuf>, UiError> {
    use windows::Win32::{
        Foundation::ERROR_CANCELLED,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST,
            FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    };
    use windows::core::{HRESULT, PCWSTR};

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
                    | FOS_PATHMUSTEXIST
                    | FOS_DONTADDTORECENT
                    | FOS_NOCHANGEDIR
                    | FOS_PICKFOLDERS,
            )
            .map_err(|_| unavailable())?;
        let title = title.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        dialog
            .SetTitle(PCWSTR(title.as_ptr()))
            .map_err(|_| unavailable())?;
        if let Err(failure) = dialog.Show(None) {
            if failure.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
                return Ok(None);
            }
            return Err(unavailable());
        }
        let item = dialog.GetResult().map_err(|_| unavailable())?;
        let name = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|_| unavailable())?;
        let path = name.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(name.0.cast()));
        path.map(Some).map_err(|_| unavailable())
    }
}
