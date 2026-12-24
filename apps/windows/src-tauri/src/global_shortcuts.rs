//! Pure Win32 `RegisterHotKey`/`UnregisterHotKey` global shortcuts thread for Tauri host.
use memoweave_desktop_api::SystemErgonomicsSettings;
use std::{
    collections::VecDeque,
    ffi::c_void,
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;
const MOD_NOREPEAT: u32 = 0x4000;

const WM_QUIT: u32 = 0x0012;
const WM_HOTKEY: u32 = 0x0312;
const WM_RECONFIGURE: u32 = 0x0401;
const PM_NOREMOVE: u32 = 0x0000;

const HOTKEY_QUICK_SEARCH_ID: i32 = 1;
const HOTKEY_TOGGLE_PERCEPTION_ID: i32 = 2;

pub const EVENT_QUICK_SEARCH: &str = "memoweave://shortcut-quick-search";
pub const EVENT_TOGGLE_PERCEPTION: &str = "memoweave://shortcut-toggle-perception";

#[repr(C)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterHotKey(hwnd: *mut c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
    fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
    fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn PeekMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32, remove: u32) -> i32;
    fn PostThreadMessageW(id_thread: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

pub fn parse_win32_hotkey(combo: &str) -> Result<(u32, u32), String> {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        return Err("快捷键不能为空".into());
    }
    let mut mods = MOD_NOREPEAT;
    let mut has_mod = false;
    let mut vk: Option<u32> = None;
    for part in trimmed.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "alt" => { mods |= MOD_ALT; has_mod = true; }
            "ctrl" | "control" => { mods |= MOD_CONTROL; has_mod = true; }
            "shift" => { mods |= MOD_SHIFT; has_mod = true; }
            "win" | "super" | "meta" => { mods |= MOD_WIN; has_mod = true; }
            other => {
                if vk.is_some() {
                    return Err(format!("快捷键格式无效：{trimmed}"));
                }
                let code = match other {
                    "space" => 0x20,
                    "tab" => 0x09,
                    "enter" | "return" => 0x0D,
                    "esc" | "escape" => 0x1B,
                    "backspace" => 0x08,
                    "insert" => 0x2D,
                    "delete" | "del" => 0x2E,
                    "home" => 0x24,
                    "end" => 0x23,
                    "pageup" => 0x21,
                    "pagedown" => 0x22,
                    "left" => 0x25,
                    "up" => 0x26,
                    "right" => 0x27,
                    "down" => 0x28,
                    s if s.len() == 1 => {
                        let b = s.as_bytes()[0].to_ascii_uppercase();
                        if b.is_ascii_uppercase() || b.is_ascii_digit() {
                            u32::from(b)
                        } else {
                            return Err(format!("不支持的按键：{part}"));
                        }
                    }
                    s if s.starts_with('f')
                        && s[1..].parse::<u32>().is_ok_and(|n| (1..=12).contains(&n)) =>
                    {
                        0x70 + s[1..].parse::<u32>().unwrap() - 1
                    }
                    _ => return Err(format!("不支持的按键：{part}")),
                };
                vk = Some(code);
            }
        }
    }
    if !has_mod {
        return Err(format!("快捷键 {trimmed} 缺少修饰键"));
    }
    let key = vk.ok_or_else(|| format!("快捷键 {trimmed} 缺少主键"))?;
    Ok((mods, key))
}

struct PendingApply {
    settings: SystemErgonomicsSettings,
    reply: Sender<Vec<String>>,
}

pub struct GlobalShortcutManager {
    thread_id: u32,
    pending: Arc<Mutex<VecDeque<PendingApply>>>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl GlobalShortcutManager {
    pub fn start(on_trigger: Arc<dyn Fn(&'static str) + Send + Sync>) -> Option<Self> {
        let pending: Arc<Mutex<VecDeque<PendingApply>>> = Arc::new(Mutex::new(VecDeque::new()));
        let worker_pending = pending.clone();
        let startup_aborted = Arc::new(AtomicBool::new(false));
        let worker_aborted = startup_aborted.clone();
        let (tid_tx, tid_rx) = mpsc::channel::<u32>();
        let handle = thread::Builder::new()
            .name("memoweave-global-hotkeys".into())
            .spawn(move || {
                // Force creation of the Win32 thread message queue before publishing thread_id.
                let mut init_msg: Msg = unsafe { std::mem::zeroed() };
                unsafe { PeekMessageW(&mut init_msg, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
                let tid = unsafe { GetCurrentThreadId() };
                if worker_aborted.load(Ordering::Acquire) || tid_tx.send(tid).is_err() {
                    return;
                }
                let mut registered_ids: Vec<i32> = Vec::new();
                let mut msg: Msg = unsafe { std::mem::zeroed() };
                loop {
                    let rc = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
                    if rc <= 0 {
                        break;
                    }
                    match msg.message {
                        WM_RECONFIGURE => {
                            loop {
                                let req = worker_pending.lock().ok().and_then(|mut q| q.pop_front());
                                let Some(req) = req else { break };
                                let warnings =
                                    reconfigure_hotkeys(&mut registered_ids, &req.settings);
                                let _ = req.reply.send(warnings);
                            }
                        }
                        WM_HOTKEY => {
                            let id = msg.wparam as i32;
                            if id == HOTKEY_QUICK_SEARCH_ID {
                                on_trigger(EVENT_QUICK_SEARCH);
                            } else if id == HOTKEY_TOGGLE_PERCEPTION_ID {
                                on_trigger(EVENT_TOGGLE_PERCEPTION);
                            }
                        }
                        _ => {}
                    }
                }
                for id in registered_ids {
                    unsafe {
                        UnregisterHotKey(ptr::null_mut(), id);
                    }
                }
            })
            .ok()?;
        let thread_id = match tid_rx.recv_timeout(Duration::from_secs(2)) {
            Ok(tid) => tid,
            Err(_) => {
                startup_aborted.store(true, Ordering::Release);
                if let Ok(tid) = tid_rx.try_recv() {
                    unsafe {
                        PostThreadMessageW(tid, WM_QUIT, 0, 0);
                    }
                    let _ = handle.join();
                }
                return None;
            }
        };
        Some(Self {
            thread_id,
            pending,
            handle: Mutex::new(Some(handle)),
        })
    }

    pub fn apply(&self, settings: &SystemErgonomicsSettings) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        if let Ok(mut queue) = self.pending.lock() {
            queue.push_back(PendingApply {
                settings: settings.clone(),
                reply: tx,
            });
        } else {
            return vec!["全局快捷键线程暂不可用。".into()];
        }
        let posted = unsafe { PostThreadMessageW(self.thread_id, WM_RECONFIGURE, 0, 0) };
        if posted == 0 {
            return rx
                .try_recv()
                .unwrap_or_else(|_| vec!["全局快捷键线程暂不可用。".into()]);
        }
        rx.recv_timeout(Duration::from_secs(2))
            .unwrap_or_else(|_| vec!["全局快捷键更新超时。".into()])
    }

    pub fn shutdown(&self) {
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        if let Ok(mut slot) = self.handle.lock()
            && let Some(h) = slot.take()
        {
            let _ = h.join();
        }
    }
}

impl Drop for GlobalShortcutManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn reconfigure_hotkeys(
    registered_ids: &mut Vec<i32>,
    settings: &SystemErgonomicsSettings,
) -> Vec<String> {
    for id in registered_ids.drain(..) {
        unsafe {
            UnregisterHotKey(ptr::null_mut(), id);
        }
    }
    if !settings.shortcuts_enabled {
        return Vec::new();
    }
    let mut warnings = Vec::new();
    for (id, label, combo) in [
        (HOTKEY_QUICK_SEARCH_ID, "全局搜索", settings.quick_search_shortcut.as_str()),
        (
            HOTKEY_TOGGLE_PERCEPTION_ID,
            "切换感知",
            settings.toggle_perception_shortcut.as_str(),
        ),
    ] {
        match parse_win32_hotkey(combo) {
            Ok((mods, vk)) => {
                let ok = unsafe { RegisterHotKey(ptr::null_mut(), id, mods, vk) };
                if ok != 0 {
                    registered_ids.push(id);
                } else {
                    warnings.push(format!(
                        "{label}快捷键 {combo} 已被系统或其他应用占用，未生效。"
                    ));
                }
            }
            Err(err) => warnings.push(format!("{label}快捷键无效：{err}")),
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combos_registers_reconfigures_and_shuts_down_cleanly() {
        let (mods0, vk0) = parse_win32_hotkey("Ctrl+Shift+Space").unwrap();
        assert_eq!(mods0, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT);
        assert_eq!(vk0, 0x20);
        let (mods1, vk1) = parse_win32_hotkey("Alt+Shift+Space").unwrap();
        assert_eq!(mods1, MOD_ALT | MOD_SHIFT | MOD_NOREPEAT);
        assert_eq!(vk1, 0x20);
        let (mods_k, vk_k) = parse_win32_hotkey("Ctrl+Alt+K").unwrap();
        assert_eq!(mods_k, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT);
        assert_eq!(vk_k, u32::from(b'K'));
        let (mods_num, vk_num) = parse_win32_hotkey("Ctrl+Shift+9").unwrap();
        assert_eq!(mods_num, MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT);
        assert_eq!(vk_num, u32::from(b'9'));
        for f in 1..=12u32 {
            let (_, vk_f) = parse_win32_hotkey(&format!("Ctrl+Alt+F{f}")).unwrap();
            assert_eq!(vk_f, 0x70 + f - 1);
        }
        assert!(parse_win32_hotkey("M").is_err());
        assert!(parse_win32_hotkey("Space").is_err());

        let mgr = GlobalShortcutManager::start(Arc::new(|_| {})).expect("shortcut thread started");
        let mgr2 = GlobalShortcutManager::start(Arc::new(|_| {})).expect("second manager started");
        let chord = SystemErgonomicsSettings {
            launch_at_login: false,
            shortcuts_enabled: true,
            quick_search_shortcut: "Ctrl+Alt+Shift+F11".into(),
            toggle_perception_shortcut: "Ctrl+Alt+Shift+F12".into(),
            post_meeting_summary_enabled: true,
            ..Default::default()
        };
        let w1 = mgr.apply(&chord);
        assert!(w1.is_empty(), "unexpected hotkey warnings: {w1:?}");
        // Attempting to bind the same occupied chord on a second manager MUST emit clear Chinese conflict warnings!
        let w_conflict = mgr2.apply(&chord);
        assert_eq!(w_conflict.len(), 2, "expected 2 conflict warnings, got {w_conflict:?}");
        assert!(w_conflict.iter().all(|w| w.contains("已被系统或其他应用占用")));
        let w2 = mgr.apply(&SystemErgonomicsSettings {
            shortcuts_enabled: false,
            ..Default::default()
        });
        assert!(w2.is_empty());
        mgr2.shutdown();
        mgr.shutdown();
    }

    #[test]
    fn concurrent_apply_requests_are_drained_fifo_without_dropping_replies() {
        let mgr = Arc::new(
            GlobalShortcutManager::start(Arc::new(|_| {})).expect("shortcut thread started"),
        );
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let mut handles = Vec::new();
        for i in 0..8usize {
            let mgr = mgr.clone();
            let barrier = barrier.clone();
            handles.push(thread::spawn(move || {
                let settings = SystemErgonomicsSettings {
                    shortcuts_enabled: false,
                    quick_search_shortcut: format!("Ctrl+Alt+Shift+F{}", (i % 12) + 1),
                    toggle_perception_shortcut: "Ctrl+Alt+Shift+F12".into(),
                    ..Default::default()
                };
                barrier.wait();
                mgr.apply(&settings)
            }));
        }
        for h in handles {
            let warnings = h.join().unwrap();
            assert!(
                warnings.is_empty(),
                "concurrent apply must not drop reply channels or time out, got: {warnings:?}"
            );
        }
        mgr.shutdown();
    }
}
