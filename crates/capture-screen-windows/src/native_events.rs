//! Metadata-only OS events; no names, values, full documents or desktop pixels.
use crate::{
    native::NativeWindowSession,
    visibility::{FrameAdmission, FramePermit},
    *,
};
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use windows::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        WindowsAndMessaging::*,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSignal {
    Content,
    Geometry,
    ScopeLost,
}
struct WatchState {
    window: Arc<NativeWindowSession>,
    admission: FrameAdmission,
    permit: FramePermit,
    events: mpsc::SyncSender<WindowSignal>,
    halt: Arc<AtomicBool>,
}
thread_local! {static WATCH:RefCell<Option<WatchState>>=const {RefCell::new(None)};}
fn cut(state: &WatchState) {
    // C0 invalidation is synchronous and independent of a full event channel.
    let _ = state.admission.stop();
    state.halt.store(true, Ordering::Release);
    let _ = state.events.try_send(WindowSignal::ScopeLost);
}
unsafe extern "system" fn event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    WATCH.with(|cell| {
        // Out-of-context callbacks can reenter; a borrow failure is deferred to
        // the independent poll, never allowed to panic across the OS ABI.
        let Ok(guard) = cell.try_borrow() else { return };
        let Some(state) = guard.as_ref() else { return };
        if state.halt.load(Ordering::Acquire) {
            return;
        }
        let own = HWND(state.window.identity().hwnd as usize as *mut _);
        if event == EVENT_SYSTEM_DESKTOPSWITCH || (event == EVENT_SYSTEM_FOREGROUND && hwnd != own)
        {
            cut(state);
            return;
        }
        if hwnd != own && !unsafe { IsChild(own, hwnd) }.as_bool() {
            return;
        }
        if event == EVENT_OBJECT_DESTROY && hwnd == own && object == 0 {
            cut(state);
            return;
        }
        if object == -8 || object == -9 {
            return;
        } // caret / cursor, without reading text
        let signal = match event {
            EVENT_OBJECT_LOCATIONCHANGE => Some(WindowSignal::Geometry),
            EVENT_OBJECT_NAMECHANGE | EVENT_OBJECT_VALUECHANGE | EVENT_OBJECT_STATECHANGE => {
                Some(WindowSignal::Content)
            }
            _ => None,
        };
        if let Some(signal) = signal {
            let _ = state.events.try_send(signal);
        }
    });
}
pub struct NativeWindowWatch {
    halt: Arc<AtomicBool>,
    _window: Arc<NativeWindowSession>,
    admission: FrameAdmission,
    pub events: mpsc::Receiver<WindowSignal>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl NativeWindowWatch {
    pub fn start(
        window: Arc<NativeWindowSession>,
        admission: FrameAdmission,
        permit: FramePermit,
    ) -> Result<Self, ScreenError> {
        if window.visibility()?.0 != Visibility::Foreground || !admission.eligible(&permit) {
            return Err(ScreenError::Revoked);
        }
        let halt = Arc::new(AtomicBool::new(false));
        let (events, receive) = mpsc::sync_channel(16);
        let (ready, ack) = mpsc::sync_channel(1);
        let state = WatchState {
            window: window.clone(),
            admission: admission.clone(),
            permit,
            events,
            halt: halt.clone(),
        };
        let thread = std::thread::spawn(move || {
            WATCH.with(|slot| *slot.borrow_mut() = Some(state));
            let mut hooks = vec![];
            // Global range carries only foreground/desktop metadata. Content
            // events are restricted to the selected process at registration.
            for (first, last, pid) in [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, 0),
                (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH, 0),
                (
                    EVENT_OBJECT_DESTROY,
                    EVENT_OBJECT_VALUECHANGE,
                    WATCH.with(|c| c.borrow().as_ref().unwrap().window.identity().process_id),
                ),
            ] {
                let hook = unsafe { SetWinEventHook(first, last, None, Some(event), pid, 0, 0) };
                if hook.is_invalid() {
                    for hook in hooks {
                        let _ = unsafe { UnhookWinEvent(hook) };
                    }
                    WATCH.with(|c| {
                        if let Some(s) = c.borrow().as_ref() {
                            cut(s)
                        }
                    });
                    let _ = ready.send(false);
                    WATCH.with(|c| *c.borrow_mut() = None);
                    return;
                }
                hooks.push(hook);
            }
            let _ = ready.send(true);
            let mut message = MSG::default();
            loop {
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                    let _ = unsafe { TranslateMessage(&message) };
                    unsafe { DispatchMessageW(&message) };
                }
                let stopped = WATCH.with(|cell| {
                    let guard = cell.borrow();
                    let s = guard.as_ref().unwrap();
                    if s.halt.load(Ordering::Acquire) {
                        return true;
                    }
                    if !s.admission.eligible(&s.permit)
                        || !s
                            .window
                            .visibility()
                            .is_ok_and(|(v, _)| v == Visibility::Foreground)
                    {
                        cut(s);
                        return true;
                    }
                    false
                });
                if stopped {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            for hook in hooks {
                let _ = unsafe { UnhookWinEvent(hook) };
            }
            WATCH.with(|c| *c.borrow_mut() = None);
        });
        if !ack.recv_timeout(Duration::from_secs(2)).unwrap_or(false) {
            halt.store(true, Ordering::Release);
            let _ = admission.stop();
            let _ = thread.join();
            return Err(ScreenError::Platform);
        }
        Ok(Self {
            halt,
            _window: window,
            admission,
            events: receive,
            thread: Some(thread),
        })
    }
    pub fn stop(&mut self) {
        self.halt.store(true, Ordering::Release);
        let _ = self.admission.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Drop for NativeWindowWatch {
    fn drop(&mut self) {
        self.stop()
    }
}
