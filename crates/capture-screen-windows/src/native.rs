//! HWND identities are process-time + per-window property, never title matches.
use crate::*;
use memoweave_domain::RunId;
use windows::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE, HWND, RECT},
        Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::WindowsAndMessaging::{
            GW_HWNDPREV, GetForegroundWindow, GetPropW, GetWindow, GetWindowRect,
            GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, RemovePropW, SetPropW,
        },
    },
    core::w,
};

const PROPERTY: windows::core::PCWSTR = w!("MemoWeave.WindowSession.v1");
const CHOICE_PROPERTY: windows::core::PCWSTR = w!("MemoWeave.WindowChoice.v1");

/// Metadata-only native chooser. Listing does not create a window session or
/// read any client controls. The choice is rebound and checked at explicit start.
#[derive(Clone)]
pub struct WindowChoice {
    pub hwnd: u64,
    pub process_id: u32,
    pub process_created_100ns: u64,
    pub title: String,
    instance_marker: usize,
}
impl WindowChoice {
    pub fn snapshot(value: u64) -> Result<Self, ScreenError> {
        use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
        let window = hwnd(value);
        let (pid, created) = process_time(window)?;
        let mut text = [0u16; 257];
        let n = unsafe { GetWindowTextW(window, &mut text) };
        if n <= 0 {
            return Err(ScreenError::Invalid);
        }
        let mut instance_marker = unsafe { GetPropW(window, CHOICE_PROPERTY) }.0 as usize;
        if instance_marker == 0 {
            instance_marker = RunId::new().as_uuid().as_u128() as usize | 1;
            unsafe {
                SetPropW(
                    window,
                    CHOICE_PROPERTY,
                    Some(HANDLE(instance_marker as *mut _)),
                )
            }
            .map_err(|_| ScreenError::Unavailable(Visibility::Protected))?;
        }
        let choice = Self {
            hwnd: value,
            process_id: pid,
            process_created_100ns: created,
            title: String::from_utf16_lossy(&text[..n as usize]),
            instance_marker,
        };
        choice.check()?;
        Ok(choice)
    }
    fn check(&self) -> Result<(), ScreenError> {
        if process_time(hwnd(self.hwnd))? != (self.process_id, self.process_created_100ns)
            || unsafe { GetPropW(hwnd(self.hwnd), CHOICE_PROPERTY) }.0 as usize
                != self.instance_marker
        {
            return Err(ScreenError::Revoked);
        }
        Ok(())
    }
    pub fn bind(&self) -> Result<NativeWindowSession, ScreenError> {
        self.bind_for(false)
    }
    /// Independent, native-owned lease for one explicitly selected Agent
    /// session. It neither replaces observation authority nor another lease.
    pub fn lease(&self) -> Result<NativeWindowSession, ScreenError> {
        self.bind_for(true)
    }
    fn bind_for(&self, leased: bool) -> Result<NativeWindowSession, ScreenError> {
        self.check()?;
        let session = NativeWindowSession::selected_for(self.hwnd, leased)?;
        if session.identity().process_id != self.process_id
            || session.identity().process_created_100ns != self.process_created_100ns.to_string()
        {
            return Err(ScreenError::Revoked);
        }
        self.check()?;
        Ok(session)
    }
}
pub fn window_choices() -> Result<Vec<WindowChoice>, ScreenError> {
    use windows::{
        Win32::{Foundation::LPARAM, UI::WindowsAndMessaging::EnumWindows},
        core::BOOL,
    };
    unsafe extern "system" fn collect(window: HWND, context: LPARAM) -> BOOL {
        let choices = unsafe { &mut *(context.0 as *mut Vec<WindowChoice>) };
        if choices.len() >= 128
            || !unsafe { IsWindowVisible(window) }.as_bool()
            || cloaked(window) != Some(false)
        {
            return BOOL(1);
        }
        if let Ok((pid, _)) = process_time(window) {
            // GetWindowText can send WM_GETTEXT to our own window procedure.
            // Exclude this host before reading titles to avoid a UI-thread wait.
            if pid == std::process::id() {
                return BOOL(1);
            }
            if let Ok(choice) = WindowChoice::snapshot(window.0 as usize as u64) {
                choices.push(choice)
            }
        }
        BOOL(1)
    }
    let mut choices = Vec::new();
    unsafe {
        EnumWindows(
            Some(collect),
            LPARAM(&mut choices as *mut Vec<WindowChoice> as isize),
        )
    }
    .map_err(|_| ScreenError::Platform)?;
    Ok(choices)
}
fn hwnd(value: u64) -> HWND {
    HWND(value as usize as *mut std::ffi::c_void)
}
fn process_time(window: HWND) -> Result<(u32, u64), ScreenError> {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    if id == 0 {
        return Err(ScreenError::Unavailable(Visibility::Closed));
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }
        .map_err(|_| ScreenError::Unavailable(Visibility::Protected))?;
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let result =
        unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) };
    let _ = unsafe { CloseHandle(handle) };
    result.map_err(|_| ScreenError::Platform)?;
    Ok((
        id,
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
    ))
}
fn marker(session: &WindowSession) -> Result<usize, ScreenError> {
    usize::from_str_radix(&session.instance_nonce[..16], 16)
        .map(|x| x | 1)
        .map_err(|_| ScreenError::Invalid)
}

pub struct NativeWindowSession {
    identity: WindowSession,
    leased: bool,
}
fn lease_property(session: &WindowSession) -> Vec<u16> {
    format!("MemoWeave.WindowLease.v1.{}\0", session.session_id)
        .encode_utf16()
        .collect()
}
impl NativeWindowSession {
    /// Called only after an explicit window selection; the caller then binds the
    /// returned session ID to its POL resource and captured policy stamp.
    pub fn selected(value: u64) -> Result<Self, ScreenError> {
        Self::selected_for(value, false)
    }
    fn selected_for(value: u64, leased: bool) -> Result<Self, ScreenError> {
        if value == 0
            || value > memoweave_domain::MAX_WIRE_INTEGER
            || !unsafe { IsWindow(Some(hwnd(value))) }.as_bool()
        {
            return Err(ScreenError::Invalid);
        }
        let (process_id, created) = process_time(hwnd(value))?;
        let id = RunId::new();
        let nonce = format!("{:032x}", id.as_uuid().as_u128() | 1);
        let identity = WindowSession {
            session_id: id,
            hwnd: value,
            process_id,
            process_created_100ns: created.to_string(),
            instance_nonce: nonce,
        };
        identity.validate()?;
        let property = HANDLE(marker(&identity)? as *mut std::ffi::c_void);
        let lease_key = lease_property(&identity);
        let key = if leased {
            windows::core::PCWSTR(lease_key.as_ptr())
        } else {
            PROPERTY
        };
        unsafe { SetPropW(hwnd(value), key, Some(property)) }
            .map_err(|_| ScreenError::Unavailable(Visibility::Protected))?;
        let session = Self { identity, leased };
        session.check_identity()?;
        Ok(session)
    }
    pub fn identity(&self) -> &WindowSession {
        &self.identity
    }
    /// Synchronous C0 cut. Other holders may keep the object alive, but no
    /// capture using this nonce can pass the next native identity check.
    pub fn revoke(&self) -> Result<(), ScreenError> {
        if self.check_identity().is_ok() {
            let lease_key = lease_property(&self.identity);
            let key = if self.leased {
                windows::core::PCWSTR(lease_key.as_ptr())
            } else {
                PROPERTY
            };
            unsafe { RemovePropW(hwnd(self.identity.hwnd), key) }
                .map_err(|_| ScreenError::Platform)?;
        }
        Ok(())
    }
    pub fn check_identity(&self) -> Result<(), ScreenError> {
        check_identity(&self.identity)
    }
    pub fn visibility(&self) -> Result<(Visibility, Option<PixelRect>), ScreenError> {
        visibility(&self.identity)
    }
    /// Explicit session selection includes activation for a requested read.
    /// Never steal focus from an unrelated application, restore minimization,
    /// or authorize pixels merely because activation succeeded.
    pub fn activate_from_host(&self) -> Result<(), ScreenError> {
        self.check_identity()?;
        let target = hwnd(self.identity.hwnd);
        if unsafe { IsIconic(target) }.as_bool() {
            return Err(ScreenError::Unavailable(Visibility::Minimized));
        }
        let current = unsafe { GetForegroundWindow() };
        if current != target {
            let mut owner = 0;
            unsafe { GetWindowThreadProcessId(current, Some(&mut owner)) };
            if owner != std::process::id()
                || !unsafe { windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(target) }
                    .as_bool()
            {
                return Err(ScreenError::Unavailable(Visibility::Background));
            }
        }
        self.check_identity()
    }
}
impl Drop for NativeWindowSession {
    fn drop(&mut self) {
        // A new session may already have replaced our property. Never clear it.
        let _ = self.revoke();
    }
}
pub fn check_identity(session: &WindowSession) -> Result<(), ScreenError> {
    session.validate()?;
    let window = hwnd(session.hwnd);
    if !unsafe { IsWindow(Some(window)) }.as_bool() {
        return Err(ScreenError::Unavailable(Visibility::Closed));
    }
    let (pid, created) = process_time(window)?;
    let expected = marker(session)?;
    let single = unsafe { GetPropW(window, PROPERTY) }.0 as usize == expected;
    let leased = || {
        let key = lease_property(session);
        unsafe { GetPropW(window, windows::core::PCWSTR(key.as_ptr())) }.0 as usize == expected
    };
    if pid != session.process_id
        || created.to_string() != session.process_created_100ns
        || !(single || leased())
    {
        return Err(ScreenError::Revoked);
    }
    Ok(())
}
fn rectangle(window: HWND) -> Result<PixelRect, ScreenError> {
    let mut r = RECT::default();
    if unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .is_err()
        || r.right <= r.left
        || r.bottom <= r.top
    {
        unsafe { GetWindowRect(window, &mut r) }.map_err(|_| ScreenError::Platform)?;
    }
    let width = i64::from(r.right) - i64::from(r.left);
    let height = i64::from(r.bottom) - i64::from(r.top);
    if width <= 0 || height <= 0 || width > u32::MAX as i64 || height > u32::MAX as i64 {
        return Err(ScreenError::Unavailable(Visibility::Unknown));
    }
    let result = PixelRect {
        left: r.left,
        top: r.top,
        width: width as u32,
        height: height as u32,
    };
    if !result.valid() {
        return Err(ScreenError::Invalid);
    }
    Ok(result)
}
fn cloaked(window: HWND) -> Option<bool> {
    let mut value = 0u32;
    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            &mut value as *mut _ as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
    }
    .ok()?;
    Some(value != 0)
}
fn confirmed_empty_window(window: HWND) -> bool {
    let mut bounds = RECT::default();
    unsafe { GetWindowRect(window, &mut bounds) }.is_ok()
        && bounds.right >= bounds.left
        && bounds.bottom >= bounds.top
        && (bounds.right == bounds.left || bounds.bottom == bounds.top)
}
/// WGC can capture obscured/backstage content; policy permits only confirmed
/// foreground pixels. Conservatively skip an entire intersected viewport.
fn unknown_visibility(bit: u8, category: &'static str) -> (Visibility, Option<PixelRect>) {
    static REPORTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    if REPORTED.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) & bit == 0 {
        eprintln!("screen_visibility_unknown category={category}");
    }
    (Visibility::Unknown, None)
}
pub fn visibility(session: &WindowSession) -> Result<(Visibility, Option<PixelRect>), ScreenError> {
    // DWM bounds are physical pixels. A Tauri background thread can inherit a
    // virtualized coordinate context; normalize all geometry for this call and
    // restore the caller's context before returning to its UI/framework code.
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        SetThreadDpiAwarenessContext,
    };
    struct Coordinates(DPI_AWARENESS_CONTEXT);
    impl Drop for Coordinates {
        fn drop(&mut self) {
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if previous.0.is_null() {
        return Err(ScreenError::Platform);
    }
    let _coordinates = Coordinates(previous);
    check_identity(session)?;
    let window = hwnd(session.hwnd);
    if unsafe { IsIconic(window) }.as_bool() {
        return Ok((Visibility::Minimized, None));
    }
    if !unsafe { IsWindowVisible(window) }.as_bool() || cloaked(window) != Some(false) {
        return Ok(unknown_visibility(1, "target_visibility"));
    }
    if unsafe { GetForegroundWindow() } != window {
        return Ok((Visibility::Background, None));
    }
    let viewport = rectangle(window)?;
    // A full WGC surface can include offscreen portions. Initial support is a
    // viewport wholly inside one monitor; crossing/partially offscreen is unknown.
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return Ok(unknown_visibility(2, "monitor_info"));
    }
    let area = PixelRect {
        left: info.rcMonitor.left,
        top: info.rcMonitor.top,
        width: (info.rcMonitor.right - info.rcMonitor.left) as u32,
        height: (info.rcMonitor.bottom - info.rcMonitor.top) as u32,
    };
    if !area.contains(&viewport) {
        return Ok(unknown_visibility(4, "monitor_bounds"));
    }
    let mut current = unsafe { GetWindow(window, GW_HWNDPREV) }.ok();
    let mut count = 0;
    while let Some(above) = current {
        count += 1;
        if count > 4096 {
            return Ok(unknown_visibility(8, "z_order_limit"));
        }
        if unsafe { IsWindowVisible(above) }.as_bool() && !unsafe { IsIconic(above) }.as_bool() {
            match cloaked(above) {
                None => return Ok(unknown_visibility(16, "above_cloaking")),
                Some(true) => (),
                Some(false) => match rectangle(above) {
                    Ok(r) if viewport.intersects(&r) => return Ok((Visibility::Occluded, None)),
                    Err(_) if confirmed_empty_window(above) => (),
                    Err(_) => return Ok(unknown_visibility(32, "above_geometry")),
                    _ => (),
                },
            }
        }
        current = unsafe { GetWindow(above, GW_HWNDPREV) }.ok();
    }
    Ok((Visibility::Foreground, Some(viewport)))
}
