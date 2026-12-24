//! Actual WTS/session-power notifications. No API here locks/unlocks the user's workstation.
use crate::AudioError;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::sync_channel,
};
use windows::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, RemoteDesktop::*, StationsAndDesktops::*},
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, PWSTR, w},
};

pub fn input_desktop_is_default() -> bool {
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return false;
        };
        let mut name = [0u16; 256];
        let mut needed = 0;
        let result = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            (name.len() * 2) as u32,
            Some(&mut needed),
        );
        let _ = CloseDesktop(desktop);
        if result.is_err() || needed > 512 {
            return false;
        }
        let length = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        String::from_utf16_lossy(&name[..length]).eq_ignore_ascii_case("default")
    }
}

fn connected_and_unlocked(session_id: u32) -> bool {
    let mut buffer = PWSTR::null();
    let mut bytes = 0;
    // Read the state of our own session. A disconnected session can still
    // return a Default desktop handle from OpenInputDesktop.
    unsafe {
        if WTSQuerySessionInformationW(None, session_id, WTSSessionInfoEx, &mut buffer, &mut bytes)
            .is_err()
            || buffer.is_null()
        {
            return false;
        }
        let ready = bytes as usize >= size_of::<WTSINFOEXW>() && {
            let info = buffer.0.cast::<WTSINFOEXW>().read_unaligned();
            info.Level == 1 && {
                let session = info.Data.WTSInfoExLevel1;
                session.SessionId == session_id
                    && session.SessionState == WTSActive
                    && session.SessionFlags == WTS_SESSIONSTATE_UNLOCK as i32
            }
        };
        WTSFreeMemory(buffer.0.cast());
        ready
    }
}

const SESSION_READY: u64 = 1;

pub struct SessionSignals {
    // Publish the WTS decision and its generation together.
    state: AtomicU64,
    session_id: u32,
}
impl SessionSignals {
    pub fn allowed(&self) -> bool {
        // Secure/private desktop transitions need not emit WTS lock events.
        // Recheck the actual input desktop at every capture gate, even when
        // the last session notification still says unlocked.
        self.state.load(Ordering::Acquire) & SESSION_READY != 0 && input_desktop_is_default()
    }
    pub fn generation(&self) -> u64 {
        self.state.load(Ordering::Acquire) >> 1
    }
    fn update(&self, ready: bool) {
        let mut previous = self.state.load(Ordering::Acquire);
        loop {
            let next = (previous & !SESSION_READY).wrapping_add(2) | u64::from(ready);
            match self.state.compare_exchange_weak(
                previous,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(current) => previous = current,
            }
        }
    }
    fn event(&self, event: u32, session: u32) {
        if session != self.session_id {
            return;
        }
        let ready = match event {
            WTS_CONSOLE_DISCONNECT
            | WTS_REMOTE_DISCONNECT
            | WTS_SESSION_LOGOFF
            | WTS_SESSION_LOCK => false,
            // Desktop selection can lag WTS. Check it at the capture gate
            // rather than storing an input-desktop observation here.
            WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT | WTS_SESSION_UNLOCK => {
                connected_and_unlocked(session)
            }
            _ => return,
        };
        self.update(ready);
    }
}
unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
    }
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const SessionSignals;
    if !pointer.is_null() {
        let state = unsafe { &*pointer };
        if message == WM_WTSSESSION_CHANGE {
            state.event(wparam.0 as u32, lparam.0 as u32);
            return LRESULT(0);
        }
        if message == WM_POWERBROADCAST {
            let ready = match wparam.0 as u32 {
                PBT_APMSUSPEND => false,
                PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => {
                    connected_and_unlocked(state.session_id)
                }
                _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            };
            state.update(ready);
            return LRESULT(1);
        }
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
pub struct SessionGuard {
    pub signals: Arc<SessionSignals>,
    window: usize,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl SessionGuard {
    pub fn start() -> Result<Self, AudioError> {
        let mut session_id = 0;
        unsafe {
            ProcessIdToSessionId(std::process::id(), &mut session_id)
                .map_err(|_| AudioError::Invalid)?
        };
        let signals = Arc::new(SessionSignals {
            state: AtomicU64::new(0),
            session_id,
        });
        let state = signals.clone();
        let (tx, rx) = sync_channel(1);
        let worker = std::thread::spawn(move || unsafe {
            let result = (|| -> Result<HWND, AudioError> {
                let module = GetModuleHandleW(None).map_err(|_| AudioError::Invalid)?;
                let instance = HINSTANCE(module.0);
                let class_name = format!(
                    "MemoWeaveAudioSession-{}-{}\0",
                    std::process::id(),
                    memoweave_domain::RunId::new()
                )
                .encode_utf16()
                .collect::<Vec<_>>();
                let class = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance,
                    lpszClassName: PCWSTR(class_name.as_ptr()),
                    ..Default::default()
                };
                if RegisterClassW(&class) == 0 {
                    return Err(AudioError::Invalid);
                }
                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class.lpszClassName,
                    w!("MemoWeave Audio Session Guard"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    // Keep the window hidden and top-level so it receives power broadcasts.
                    None,
                    None,
                    Some(instance),
                    Some(Arc::as_ptr(&state).cast()),
                ) {
                    Ok(hwnd) => hwnd,
                    Err(_) => {
                        let _ = UnregisterClassW(class.lpszClassName, Some(instance));
                        return Err(AudioError::Invalid);
                    }
                };
                if WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION).is_err() {
                    let _ = DestroyWindow(hwnd);
                    let _ = UnregisterClassW(class.lpszClassName, Some(instance));
                    return Err(AudioError::Invalid);
                }
                state.update(connected_and_unlocked(state.session_id));
                if tx.send(Ok(hwnd.0 as usize)).is_err() {
                    let _ = WTSUnRegisterSessionNotification(hwnd);
                    let _ = DestroyWindow(hwnd);
                    let _ = UnregisterClassW(class.lpszClassName, Some(instance));
                    return Ok(hwnd);
                }
                let mut message = MSG::default();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    if message.message == WM_CLOSE && message.hwnd == hwnd {
                        break;
                    }
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                state.update(false);
                let _ = WTSUnRegisterSessionNotification(hwnd);
                let _ = DestroyWindow(hwnd);
                let _ = UnregisterClassW(class.lpszClassName, Some(instance));
                Ok(hwnd)
            })();
            if let Err(error) = result {
                state.update(false);
                let _ = tx.send(Err(error));
            }
        });
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(window)) => Ok(Self {
                signals,
                window,
                worker: Some(worker),
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                signals.update(false);
                Err(AudioError::ActivationTimeout)
            }
        }
    }
    #[cfg(feature = "fault-injection")]
    pub fn inject_own_window_session_event_for_test(
        &self,
        event: u32,
        session: u32,
    ) -> Result<(), AudioError> {
        unsafe {
            PostMessageW(
                Some(HWND(self.window as *mut _)),
                WM_WTSSESSION_CHANGE,
                WPARAM(event as usize),
                LPARAM(session as isize),
            )
            .map_err(|_| AudioError::Invalid)
        }
    }
    #[cfg(feature = "fault-injection")]
    pub fn own_session_id_for_test(&self) -> u32 {
        self.signals.session_id
    }
}
impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.signals.update(false);
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.window as *mut _)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::core::BOOL;

    #[test]
    #[ignore = "Requires an interactive Windows user session; messages target only this test window"]
    fn hidden_guard_window_handles_suspend_and_resume_notifications() {
        unsafe extern "system" fn find_owned_window(window: HWND, parameter: LPARAM) -> BOOL {
            let (owned, found) = unsafe { &mut *(parameter.0 as *mut (HWND, bool)) };
            *found |= window == *owned;
            BOOL(1)
        }

        let guard = SessionGuard::start().unwrap();
        assert!(guard.signals.allowed());
        let owned = HWND(guard.window as *mut _);
        let mut enumeration = (owned, false);
        unsafe {
            EnumWindows(
                Some(find_owned_window),
                LPARAM(std::ptr::from_mut(&mut enumeration) as isize),
            )
            .unwrap();
            assert!(!IsWindowVisible(owned).as_bool());
        }
        assert!(
            enumeration.1,
            "power notifications require a top-level window"
        );
        let before = guard.signals.generation();
        for (event, ready, expected_generation) in [
            (PBT_APMSUSPEND, false, before + 1),
            (PBT_APMRESUMEAUTOMATIC, true, before + 2),
        ] {
            unsafe {
                PostMessageW(
                    Some(owned),
                    WM_POWERBROADCAST,
                    WPARAM(event as usize),
                    LPARAM(0),
                )
                .unwrap();
            }
            let deadline = Instant::now() + Duration::from_secs(1);
            while guard.signals.generation() != expected_generation {
                assert!(
                    Instant::now() < deadline,
                    "test power event was not received"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(guard.signals.allowed(), ready);
        }
    }
}
