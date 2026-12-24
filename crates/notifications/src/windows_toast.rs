//! Content-free Windows Toast adapter. Registration is an explicit native
//! operation; this module neither schedules tasks nor grants source access.
#[path = "windows_toast_activation.rs"]
mod activation;
#[path = "windows_toast_registration.rs"]
mod registration;
use memoweave_domain::RunId;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::{DateTime, IReference, PropertyValue, TypedEventHandler},
    UI::Notifications::{
        NotificationSetting, ToastFailedEventArgs, ToastNotification, ToastNotificationManager,
    },
    Win32::{
        Foundation::PROPERTYKEY,
        Storage::FileSystem::MoveFileW,
        System::{
            Com::StructuredStorage::{
                PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
            },
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
            },
            Variant::VT_LPWSTR,
        },
        UI::Shell::{
            FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, PropertiesSystem::IPropertyStore,
            SHCNE_CREATE, SHCNF_FLUSH, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath,
            SLGP_RAWPATH, SetCurrentProcessExplicitAppUserModelID, ShellLink,
        },
    },
    core::{HSTRING, Interface, PCWSTR, PWSTR},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToastPermission {
    Enabled,
    DisabledForApplication,
    DisabledForUser,
    DisabledByGroupPolicy,
    DisabledByManifest,
    Unavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTitle {
    TaskDue,
    NeedsAttention,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastDelivery {
    AcceptedBySystem,
    Disabled(ToastPermission),
    Unavailable,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastEvent {
    Activated(RunId),
    Failed(RunId),
}

struct Apartment(bool);
impl Apartment {
    fn enter() -> windows::core::Result<Self> {
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result.is_ok() {
            Ok(Self(true))
        } else if result.0 == 0x80010106u32 as i32 {
            Ok(Self(false))
        } else {
            Err(result.into())
        }
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
fn io_error(error: std::io::Error) -> windows::core::Error {
    windows::core::Error::from_hresult(windows::core::HRESULT::from_win32(
        error.raw_os_error().unwrap_or(5) as u32,
    ))
}
fn path_text(path: &Path) -> windows::core::Result<String> {
    path.to_str()
        .map(|s| s.strip_prefix("\\\\?\\").unwrap_or(s))
        .filter(|s| !s.contains(['\0', '"', '\r', '\n']) && path.is_absolute())
        .map(str::to_owned)
        .ok_or_else(|| {
            windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057u32 as i32))
        })
}
const APP_ID_KEY: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};

/// Native caller supplies its actual executable and protected profile directory.
/// Neither path is an IPC/model argument. Existing shortcuts are verified before
/// reuse; an unrelated existing file is never overwritten.
pub fn register(
    profile: RunId,
    executable: &Path,
    directory: &Path,
) -> windows::core::Result<PathBuf> {
    let _com = Apartment::enter()?;
    let executable = executable.canonicalize().map_err(io_error)?;
    let directory = directory.canonicalize().map_err(io_error)?;
    let exe = path_text(&executable)?;
    let directory_text = path_text(&directory)?;
    let trailing = directory_text
        .chars()
        .rev()
        .take_while(|c| *c == '\\')
        .count();
    let arguments = format!("--profile \"{}{}\"", directory_text, "\\".repeat(trailing));
    let appid = format!("MemoWeave.{}", profile.as_uuid().simple());
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None)? };
    let folder = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    let folder = PathBuf::from(folder?).join("MemoWeave");
    std::fs::create_dir_all(&folder).map_err(io_error)?;
    let shortcut = folder.join(format!("MemoWeave-{}.lnk", profile.as_uuid().simple()));
    let location = wide(&path_text(&shortcut)?);
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
    let file: IPersistFile = link.cast()?;
    let props: IPropertyStore = link.cast()?;
    if shortcut.exists() {
        unsafe {
            file.Load(PCWSTR(location.as_ptr()), STGM_READ)?;
        }
        let mut old_exe = [0u16; 32768];
        let mut old_args = [0u16; 32768];
        unsafe {
            link.GetPath(&mut old_exe, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
            link.GetArguments(&mut old_args)?;
        }
        let end = |text: &[u16]| text.iter().position(|n| *n == 0).unwrap_or(text.len());
        let property = unsafe { props.GetValue(&APP_ID_KEY)? };
        let old_id = unsafe {
            if property.Anonymous.Anonymous.vt != VT_LPWSTR {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x80070057u32 as i32,
                )));
            }
            property.Anonymous.Anonymous.Anonymous.pwszVal.to_string()?
        };
        if PathBuf::from(String::from_utf16_lossy(&old_exe[..end(&old_exe)]))
            .canonicalize()
            .ok()
            .as_ref()
            != Some(&executable)
            || String::from_utf16_lossy(&old_args[..end(&old_args)]) != arguments
            || old_id != appid
        {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x80070057u32 as i32,
            )));
        }
    } else {
        // Save a fresh owned file, then publish without replacing a path that
        // may have appeared meanwhile. Never leave a broken final shortcut.
        let pending = folder.join(format!(".MemoWeave-{}.pending.lnk", RunId::new()));
        let pending_wide = wide(&path_text(&pending)?);
        let reserved = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending)
            .map_err(io_error)?;
        drop(reserved);
        let target = wide(&exe);
        let args = wide(&arguments);
        let mut id = wide(&appid);
        let property = std::mem::ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        pwszVal: PWSTR(id.as_mut_ptr()),
                    },
                }),
            },
        });
        // SetValue copies the borrowed string; this PROPVARIANT does not own it.
        let result = (|| unsafe {
            link.SetPath(PCWSTR(target.as_ptr()))?;
            link.SetArguments(PCWSTR(args.as_ptr()))?;
            props.SetValue(&APP_ID_KEY, &*property)?;
            props.Commit()?;
            file.Save(PCWSTR(pending_wide.as_ptr()), true)?;
            MoveFileW(PCWSTR(pending_wide.as_ptr()), PCWSTR(location.as_ptr()))
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&pending);
        }
        result?;
        unsafe {
            SHChangeNotify(
                SHCNE_CREATE,
                SHCNF_PATHW | SHCNF_FLUSH,
                Some(location.as_ptr().cast()),
                None,
            );
        }
    }
    registration::register_id(&appid, profile, &exe, &arguments)?;
    unsafe {
        SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(appid))?;
    }
    Ok(shortcut)
}

struct Active {
    toast: ToastNotification,
    activated: i64,
    failed: i64,
    expires_unix_ms: i64,
}
impl Drop for Active {
    fn drop(&mut self) {
        let _ = self.toast.RemoveActivated(self.activated);
        let _ = self.toast.RemoveFailed(self.failed);
    }
}
pub struct WindowsToast {
    primed: bool,
    appid: HSTRING,
    events: Arc<Mutex<VecDeque<ToastEvent>>>,
    active: Mutex<BTreeMap<RunId, Active>>,
    _activation: activation::Activator,
}
impl WindowsToast {
    /// OS history metadata for this profile only, without XML/body content.
    pub fn history_tags(&self) -> windows::core::Result<Vec<String>> {
        let _com = Apartment::enter()?;
        let history = ToastNotificationManager::History()?.GetHistoryWithId(&self.appid)?;
        let mut tags = vec![];
        for index in 0..history.Size()?.min(200) {
            tags.push(history.GetAt(index)?.Tag()?.to_string());
        }
        Ok(tags)
    }
    pub fn new(profile: RunId) -> windows::core::Result<Self> {
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let activation = activation::Activator::start(profile, events.clone())?;
        let mut native = Self {
            primed: false,
            _activation: activation,
            appid: HSTRING::from(format!("MemoWeave.{}", profile.as_uuid().simple())),
            events,
            active: Mutex::new(BTreeMap::new()),
        };
        if native
            .permission_result()
            .is_err_and(|e| e.code().0 == 0x80070490u32 as i32)
        {
            // Explicit initialization only: a fresh unpackaged app has no
            // per-app setting until its first notification. Remove this
            // suppressed, expiring registration immediately, as compat does.
            native.prime_registration()?;
            native.primed = true;
        }
        Ok(native)
    }
    /// Explicit user-requested system check; getters never call this.
    pub fn probe_permission(&self) -> windows::core::Result<ToastPermission> {
        self.prime_registration()?;
        self.permission_result()
    }
    fn prime_registration(&self) -> windows::core::Result<()> {
        let _com = Apartment::enter()?;
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from("<toast><visual><binding template=\"ToastGeneric\"><text>织记通知初始化</text></binding></visual><audio silent=\"true\"/></toast>"))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&HSTRING::from("MemoWeaveSetup"))?;
        toast.SetGroup(&HSTRING::from("setup"))?;
        toast.SetSuppressPopup(true)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| io_error(std::io::Error::other(e)))?
            .as_millis() as i64;
        let expires: IReference<DateTime> = PropertyValue::CreateDateTime(DateTime {
            UniversalTime: (now + 15_000 + 11_644_473_600_000) * 10_000,
        })?
        .cast()?;
        toast.SetExpirationTime(&expires)?;
        ToastNotificationManager::CreateToastNotifierWithId(&self.appid)?.Show(&toast)?;
        ToastNotificationManager::History()?.RemoveGroupedTagWithId(
            &HSTRING::from("MemoWeaveSetup"),
            &HSTRING::from("setup"),
            &self.appid,
        )?;
        Ok(())
    }
    pub fn registration_was_primed(&self) -> bool {
        self.primed
    }
    pub fn permission(&self) -> ToastPermission {
        self.permission_result()
            .unwrap_or(ToastPermission::Unavailable)
    }
    pub fn permission_result(&self) -> windows::core::Result<ToastPermission> {
        let _com = Apartment::enter()?;
        let setting =
            ToastNotificationManager::CreateToastNotifierWithId(&self.appid)?.Setting()?;
        Ok(match setting {
            NotificationSetting::Enabled => ToastPermission::Enabled,
            NotificationSetting::DisabledForApplication => ToastPermission::DisabledForApplication,
            NotificationSetting::DisabledForUser => ToastPermission::DisabledForUser,
            NotificationSetting::DisabledByGroupPolicy => ToastPermission::DisabledByGroupPolicy,
            NotificationSetting::DisabledByManifest => ToastPermission::DisabledByManifest,
            _ => ToastPermission::Unavailable,
        })
    }
    pub fn show(&self, id: RunId, title: ToastTitle, expires_unix_ms: i64) -> ToastDelivery {
        let permission = self.permission();
        if permission == ToastPermission::Unavailable {
            return ToastDelivery::Unavailable;
        }
        if permission != ToastPermission::Enabled {
            return ToastDelivery::Disabled(permission);
        }
        let shown = (|| -> windows::core::Result<()> {
            let _com = Apartment::enter()?;
            let mut active = self.active.lock().map_err(|_| {
                windows::core::Error::from_hresult(windows::core::HRESULT(0x80004005u32 as i32))
            })?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| {
                    windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057u32 as i32))
                })?
                .as_millis() as i64;
            active.retain(|_, notice| notice.expires_unix_ms > now);
            if active.contains_key(&id) {
                return Ok(());
            }
            if active.len() >= 200 {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x8007000eu32 as i32,
                )));
            }
            if expires_unix_ms <= now || expires_unix_ms > now.saturating_add(86_400_000) {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x80070057u32 as i32,
                )));
            }
            let title = match title {
                ToastTitle::TaskDue => "织记 · 有任务到期，请核对待办",
                ToastTitle::NeedsAttention => "织记 · 有工作需要检查",
            };
            let xml = XmlDocument::new()?;
            xml.LoadXml(&HSTRING::from(format!("<toast launch=\"{id}\"><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>打开织记查看当前可用记录。</text></binding></visual><audio silent=\"true\"/></toast>")))?;
            let toast = ToastNotification::CreateToastNotification(&xml)?;
            toast.SetTag(&HSTRING::from(id.to_string()))?;
            toast.SetGroup(&self.appid)?;
            let expires: IReference<DateTime> = PropertyValue::CreateDateTime(DateTime {
                UniversalTime: expires_unix_ms
                    .checked_add(11_644_473_600_000)
                    .and_then(|n| n.checked_mul(10_000))
                    .ok_or_else(|| {
                        windows::core::Error::from_hresult(windows::core::HRESULT(
                            0x80070057u32 as i32,
                        ))
                    })?,
            })?
            .cast()?;
            toast.SetExpirationTime(&expires)?;
            let events = self.events.clone();
            let activated = toast.Activated(&TypedEventHandler::new(move |_, _| {
                if let Ok(mut q) = events.lock()
                    && q.len() < 256
                {
                    q.push_back(ToastEvent::Activated(id));
                }
                Ok(())
            }))?;
            let events = self.events.clone();
            let failed = toast.Failed(&TypedEventHandler::<
                ToastNotification,
                ToastFailedEventArgs,
            >::new(move |_, _| {
                if let Ok(mut q) = events.lock()
                    && q.len() < 256
                {
                    q.push_back(ToastEvent::Failed(id));
                }
                Ok(())
            }))?;
            let current = Active {
                toast,
                activated,
                failed,
                expires_unix_ms,
            };
            ToastNotificationManager::CreateToastNotifierWithId(&self.appid)?
                .Show(&current.toast)?;
            active.insert(id, current);
            Ok(())
        })();
        if shown.is_ok() {
            ToastDelivery::AcceptedBySystem
        } else {
            ToastDelivery::Unavailable
        }
    }
    pub fn take_events(&self) -> Vec<ToastEvent> {
        self.events
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
    pub fn remove(&self, id: RunId) {
        if let Ok(_com) = Apartment::enter()
            && let Ok(history) = ToastNotificationManager::History()
        {
            let _ = history.RemoveGroupedTagWithId(
                &HSTRING::from(id.to_string()),
                &self.appid,
                &self.appid,
            );
        }
        if let Ok(mut active) = self.active.lock() {
            active.remove(&id);
        }
    }
    pub fn clear(&self) {
        if let Ok(_com) = Apartment::enter()
            && let Ok(history) = ToastNotificationManager::History()
        {
            let _ = history.ClearWithId(&self.appid);
        }
        if let Ok(mut active) = self.active.lock() {
            active.clear();
        }
    }
}
