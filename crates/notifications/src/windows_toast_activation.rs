//! COM activation enqueues an opaque ID. Core must recheck current source
//! rights, task generation and expiry before showing any task content.
use super::*;
use std::sync::mpsc;
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoRegisterClassObject, CoRevokeClassObject,
            IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE,
        },
        UI::Notifications::{
            INotificationActivationCallback, INotificationActivationCallback_Impl,
            NOTIFICATION_USER_INPUT_DATA,
        },
    },
    core::{BOOL, GUID, HRESULT, IUnknown, Ref, implement},
};
fn invalid() -> windows::core::Error {
    windows::core::Error::from_hresult(HRESULT(0x80070057u32 as i32))
}
fn text(value: PCWSTR, max: usize) -> windows::core::Result<String> {
    if value.is_null() {
        return Err(invalid());
    }
    for length in 0..=max {
        if unsafe { *value.0.add(length) } == 0 {
            return String::from_utf16(unsafe { std::slice::from_raw_parts(value.0, length) })
                .map_err(|_| invalid());
        }
    }
    Err(invalid())
}
#[implement(INotificationActivationCallback)]
struct Callback {
    appid: String,
    events: Arc<Mutex<VecDeque<ToastEvent>>>,
}
impl INotificationActivationCallback_Impl for Callback_Impl {
    fn Activate(
        &self,
        appid: &PCWSTR,
        args: &PCWSTR,
        _data: *const NOTIFICATION_USER_INPUT_DATA,
        count: u32,
    ) -> windows::core::Result<()> {
        if count != 0 || text(*appid, 128)? != self.appid {
            return Err(invalid());
        }
        let value = text(*args, 36)?;
        let id = RunId::try_from(uuid::Uuid::parse_str(&value).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
        if id.to_string() != value {
            return Err(invalid());
        }
        let mut events = self.events.lock().map_err(|_| invalid())?;
        if events.len() >= 256 {
            return Err(windows::core::Error::from_hresult(HRESULT(
                0x8007000eu32 as i32,
            )));
        }
        if !events.contains(&ToastEvent::Activated(id)) {
            events.push_back(ToastEvent::Activated(id));
        }
        Ok(())
    }
}
#[implement(IClassFactory)]
struct Factory {
    callback: INotificationActivationCallback,
}
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        out: *mut *mut std::ffi::c_void,
    ) -> windows::core::Result<()> {
        if iid.is_null() || out.is_null() {
            return Err(invalid());
        }
        unsafe {
            *out = std::ptr::null_mut();
        }
        if outer.as_ref().is_some() {
            return Err(windows::core::Error::from_hresult(HRESULT(
                0x80040110u32 as i32,
            )));
        }
        unsafe { self.callback.query(iid, out).ok() }
    }
    fn LockServer(&self, _lock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}
pub(super) struct Activator {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Activator {
    pub fn start(
        profile: RunId,
        events: Arc<Mutex<VecDeque<ToastEvent>>>,
    ) -> windows::core::Result<Self> {
        let (stop, receiver) = mpsc::channel();
        let (ready, result) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("windows-toast-activation".into())
            .spawn(move || {
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                if initialized.is_err() {
                    let _ = ready.send(Err(initialized));
                    return;
                }
                let callback: INotificationActivationCallback = Callback {
                    appid: format!("MemoWeave.{}", profile.as_uuid().simple()),
                    events,
                }
                .into();
                let factory: IClassFactory = Factory { callback }.into();
                let clsid = GUID::from_u128(profile.as_uuid().as_u128());
                match unsafe {
                    CoRegisterClassObject(&clsid, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE)
                } {
                    Ok(cookie) => {
                        if ready.send(Ok(())).is_ok() {
                            let _ = receiver.recv();
                        }
                        let _ = unsafe { CoRevokeClassObject(cookie) };
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error.code()));
                    }
                }
                drop(factory);
                unsafe {
                    CoUninitialize();
                }
            })
            .map_err(io_error)?;
        let owner = Self {
            stop: Some(stop),
            worker: Some(worker),
        };
        match result.recv().map_err(|_| invalid())? {
            Ok(()) => Ok(owner),
            Err(error) => Err(windows::core::Error::from_hresult(error)),
        }
    }
}
impl Drop for Activator {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
