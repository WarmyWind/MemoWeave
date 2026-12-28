//! Window actions stay in the native host and require its current close prompt.
use super::{Bridge, UiError, WindowCloseBehavior, error, valid_origin};
use memoweave_domain::RunId;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::{
    Emitter, Manager,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const CLOSE_EVENT: &str = "memoweave-desktop-close";
pub(crate) const DEFAULT_WINDOW_WIDTH: f64 = 1200.0;
pub(crate) const DEFAULT_WINDOW_HEIGHT: f64 = 760.0;
pub(crate) const MIN_WINDOW_WIDTH: f64 = 960.0;
pub(crate) const MIN_WINDOW_HEIGHT: f64 = 640.0;
const INITIAL_WORK_AREA_MARGIN: f64 = 48.0;
const INITIAL_WORK_AREA_MAX_RATIO: f64 = 0.88;

/// Computes a consistent floating default logical window size that never fills
/// or overflows high-DPI monitors (e.g. 2880x1800 @ 200% -> 1440x852 logical
/// work area) while preserving comfortable desktop proportions.
pub(crate) fn compute_initial_window_logical_size(
    work_area_logical: Option<(f64, f64)>,
) -> (f64, f64) {
    let Some((work_w, work_h)) = work_area_logical else {
        return (DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT);
    };
    if !work_w.is_finite() || !work_h.is_finite() || work_w <= 0.0 || work_h <= 0.0 {
        return (DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT);
    }
    let max_w = (work_w - INITIAL_WORK_AREA_MARGIN)
        .min(work_w * INITIAL_WORK_AREA_MAX_RATIO)
        .max(0.0);
    let max_h = (work_h - INITIAL_WORK_AREA_MARGIN)
        .min(work_h * INITIAL_WORK_AREA_MAX_RATIO)
        .max(0.0);
    let width = DEFAULT_WINDOW_WIDTH
        .min(max_w)
        .max(MIN_WINDOW_WIDTH.min(work_w))
        .round();
    let height = DEFAULT_WINDOW_HEIGHT
        .min(max_h)
        .max(MIN_WINDOW_HEIGHT.min(work_h))
        .round();
    (width, height)
}

pub(super) fn apply_initial_window_geometry(window: &tauri::WebviewWindow) {
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());
    let work_logical = monitor.as_ref().map(|m| {
        let work = m.work_area();
        let scale = m.scale_factor().max(1.0);
        (
            work.size.width as f64 / scale,
            work.size.height as f64 / scale,
        )
    });
    let (width, height) = compute_initial_window_logical_size(work_logical);
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    }
    let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize::new(width, height)));
    if let Some(m) = monitor {
        let work = m.work_area();
        let scale = m.scale_factor().max(1.0);
        let phys_w = (width * scale).round();
        let phys_h = (height * scale).round();
        let x = work.position.x + ((work.size.width as f64 - phys_w) / 2.0).max(0.0).round() as i32;
        let y =
            work.position.y + ((work.size.height as f64 - phys_h) / 2.0).max(0.0).round() as i32;
        let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(x, y)));
    } else {
        let _ = window.center();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseDisposition {
    ShowPrompt,
    HideToTray,
    ExitImmediately,
    StopAndExitSilently,
}

pub(crate) fn resolve_close_action(
    already_prompted: bool,
    behavior: WindowCloseBehavior,
    tray_ready: bool,
    work_active: bool,
) -> CloseDisposition {
    if already_prompted {
        return CloseDisposition::ShowPrompt;
    }
    match behavior {
        WindowCloseBehavior::Ask => CloseDisposition::ShowPrompt,
        WindowCloseBehavior::MinimizeToTray => {
            if tray_ready {
                CloseDisposition::HideToTray
            } else {
                CloseDisposition::ShowPrompt
            }
        }
        WindowCloseBehavior::Exit => {
            if work_active {
                CloseDisposition::StopAndExitSilently
            } else {
                CloseDisposition::ExitImmediately
            }
        }
    }
}

#[derive(Clone, Serialize)]
pub(super) struct ClosePrompt {
    token: RunId,
    tray_available: bool,
    stop_started: bool,
    work_active: bool,
}

struct PendingClose {
    prompt: ClosePrompt,
    busy: bool,
}

#[derive(Default)]
pub(super) struct WindowLifecycle {
    tray_ready: AtomicBool,
    exit_in_progress: AtomicBool,
    pending: Mutex<Option<PendingClose>>,
    toggle_perception_item: Mutex<Option<MenuItem<tauri::Wry>>>,
}

pub(crate) fn try_begin_exit(exit_in_progress: &AtomicBool) -> bool {
    exit_in_progress
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

fn spawn_background_exit(
    handle: tauri::AppHandle,
    core: Arc<dyn super::DesktopCore>,
    prompt_on_failure: bool,
) {
    let lifecycle = handle.state::<WindowLifecycle>();
    if !try_begin_exit(&lifecycle.exit_in_progress) {
        return;
    }
    if !prompt_on_failure
        && let Some(window) = handle.get_webview_window("main")
    {
        let _ = window.hide();
    }
    tauri::async_runtime::spawn(async move {
        let stop_core = core.clone();
        let stopped = tauri::async_runtime::spawn_blocking(move || {
            stop_core.native_stop_before_exit()
        })
        .await
        .ok()
        .is_some_and(|r| r.is_ok());
        if stopped || !prompt_on_failure {
            handle.exit(0);
        } else {
            handle
                .state::<WindowLifecycle>()
                .exit_in_progress
                .store(false, Ordering::Release);
            let target = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                show_main(&target);
                if let Some(window) = target.get_webview_window("main")
                    && trusted(&window)
                {
                    prompt(&window, true, true);
                }
            });
        }
    });
}

pub(crate) fn tray_perception_label(paused: bool) -> &'static str {
    if paused {
        "恢复本机感知"
    } else {
        "暂停本机感知"
    }
}

pub(crate) fn take_cloned_slot<T: Clone>(slot: &Mutex<Option<T>>) -> Option<T> {
    slot.lock().ok().and_then(|guard| guard.clone())
}

pub(super) fn sync_tray_perception_label_now(app: &tauri::AppHandle, paused: bool) {
    let item = take_cloned_slot(&app.state::<WindowLifecycle>().toggle_perception_item);
    if let Some(item) = item {
        let _ = item.set_text(tray_perception_label(paused));
    }
}

pub(super) fn sync_tray_perception_label(app: &tauri::AppHandle, paused: bool) {
    let target = app.clone();
    let _ = app.run_on_main_thread(move || {
        sync_tray_perception_label_now(&target, paused);
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Choice {
    KeepOpen,
    Background,
    StopAndExit,
}

fn stale() -> UiError {
    error("window_close_stale", "关闭提示已变化，请重新核对。")
}

fn trusted(window: &tauri::WebviewWindow) -> bool {
    window.label() == "main" && window.url().is_ok_and(|url| valid_origin(url.as_str()))
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn upsert_pending_close(
    pending: &mut Option<PendingClose>,
    tray_ready: bool,
    work_active: bool,
    stop_started: bool,
) -> ClosePrompt {
    match pending.as_mut() {
        Some(existing) => {
            existing.prompt.tray_available = tray_ready;
            existing.prompt.stop_started |= stop_started;
            existing.prompt.work_active = work_active;
            existing.prompt.clone()
        }
        None => {
            let created = PendingClose {
                prompt: ClosePrompt {
                    token: RunId::new(),
                    tray_available: tray_ready,
                    stop_started,
                    work_active,
                },
                busy: false,
            };
            let view = created.prompt.clone();
            *pending = Some(created);
            view
        }
    }
}

fn prompt(window: &tauri::WebviewWindow, work_active: bool, stop_started: bool) {
    let state = window.state::<WindowLifecycle>();
    let Ok(mut pending) = state.pending.lock() else {
        return;
    };
    let tray_ready = state.tray_ready.load(Ordering::Acquire);
    let view = upsert_pending_close(&mut pending, tray_ready, work_active, stop_started);
    drop(pending);
    let _ = window.emit(CLOSE_EVENT, view);
}

pub(super) fn install_tray(app: &tauri::App, initial_paused: bool) {
    let result = (|| -> tauri::Result<()> {
        let Some(icon) = app.default_window_icon().cloned() else {
            return Ok(());
        };
        let quick_search =
            MenuItem::with_id(app, "tray-quick-search", "快速搜索记忆", true, None::<&str>)?;
        let toggle_perception = MenuItem::with_id(
            app,
            "tray-toggle-perception",
            tray_perception_label(initial_paused),
            true,
            None::<&str>,
        )?;
        let show = MenuItem::with_id(app, "tray-show-main", "显示主窗口", true, None::<&str>)?;
        let quit = MenuItem::with_id(app, "tray-quit", "退出织记", true, None::<&str>)?;
        let menu = Menu::with_items(app, &[&quick_search, &toggle_perception, &show, &quit])?;
        if let Ok(mut slot) = app.state::<WindowLifecycle>().toggle_perception_item.lock() {
            *slot = Some(toggle_perception.clone());
        }
        TrayIconBuilder::with_id("workspace")
            .icon(icon)
            .tooltip("织记 · MemoWeave")
            .menu(&menu)
            .show_menu_on_left_click(false)
            .on_menu_event(|app, event| match event.id().as_ref() {
                "tray-quick-search" => {
                    show_main(app);
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.emit(crate::global_shortcuts::EVENT_QUICK_SEARCH, ());
                    }
                }
                "tray-toggle-perception" => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.emit(crate::global_shortcuts::EVENT_TOGGLE_PERCEPTION, ());
                    }
                }
                "tray-show-main" => show_main(app),
                "tray-quit" => {
                    let core = app.state::<Bridge>().inner().0.clone();
                    let work_active = core.native_window_work_active();
                    spawn_background_exit(app.clone(), core, work_active);
                }
                _ => {}
            })
            .on_tray_icon_event(|tray, event| {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) {
                    show_main(tray.app_handle());
                }
            })
            .build(app)?;
        app.state::<WindowLifecycle>()
            .tray_ready
            .store(true, Ordering::Release);
        Ok(())
    })();
    if result.is_err() {
        eprintln!("native_tray unavailable");
    }
}

pub(super) fn close_requested(window: &tauri::Window, event: &tauri::WindowEvent) {
    let tauri::WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let Some(webview) = window.get_webview_window("main").filter(trusted) else {
        return;
    };
    if window.label() != webview.label() {
        return;
    }
    let state = window.state::<WindowLifecycle>();
    if state.exit_in_progress.load(Ordering::Acquire) {
        api.prevent_close();
        return;
    }
    let already_prompted = state.pending.lock().map_or(true, |prompt| prompt.is_some());
    let tray_ready = state.tray_ready.load(Ordering::Acquire);
    let core = window.state::<Bridge>().inner().0.clone();
    let behavior = core.native_window_close_behavior();
    let work_active = core.native_window_work_active();
    match resolve_close_action(already_prompted, behavior, tray_ready, work_active) {
        CloseDisposition::ShowPrompt => {
            api.prevent_close();
            prompt(&webview, work_active, false);
        }
        CloseDisposition::HideToTray => {
            api.prevent_close();
            let _ = webview.hide();
        }
        CloseDisposition::ExitImmediately => {
            api.prevent_close();
            spawn_background_exit(window.app_handle().clone(), core, false);
        }
        CloseDisposition::StopAndExitSilently => {
            api.prevent_close();
            spawn_background_exit(window.app_handle().clone(), core, true);
        }
    }
}

#[tauri::command]
pub(super) fn get_desktop_close_prompt(
    window: tauri::WebviewWindow,
    lifecycle: tauri::State<'_, WindowLifecycle>,
) -> Result<Option<ClosePrompt>, UiError> {
    if !trusted(&window) {
        return Err(stale());
    }
    Ok(lifecycle
        .pending
        .lock()
        .map_err(|_| stale())?
        .as_ref()
        .map(|pending| pending.prompt.clone()))
}

#[tauri::command]
pub(super) async fn respond_desktop_close(
    window: tauri::WebviewWindow,
    lifecycle: tauri::State<'_, WindowLifecycle>,
    core: tauri::State<'_, Bridge>,
    token: RunId,
    choice: Choice,
    remember: Option<bool>,
) -> Result<(), UiError> {
    if !trusted(&window) {
        return Err(stale());
    }
    let remember = remember.unwrap_or(false);
    {
        let mut pending = lifecycle.pending.lock().map_err(|_| stale())?;
        let entry = pending
            .as_mut()
            .filter(|entry| entry.prompt.token == token && !entry.busy)
            .ok_or_else(stale)?;
        match choice {
            Choice::KeepOpen if !entry.prompt.stop_started => {
                pending.take();
                return Ok(());
            }
            Choice::Background if entry.prompt.tray_available && !entry.prompt.stop_started => {
                if remember {
                    let _ = core
                        .inner()
                        .0
                        .native_set_window_close_behavior(WindowCloseBehavior::MinimizeToTray);
                }
                window.hide().map_err(|_| {
                    error(
                        "window_background_unavailable",
                        "当前无法将织记收起到托盘。",
                    )
                })?;
                pending.take();
                return Ok(());
            }
            Choice::StopAndExit => {
                if !try_begin_exit(&lifecycle.exit_in_progress) {
                    return Err(stale());
                }
                if remember {
                    let _ = core
                        .inner()
                        .0
                        .native_set_window_close_behavior(WindowCloseBehavior::Exit);
                }
                entry.prompt.stop_started = true;
                entry.busy = true;
            }
            _ => return Err(stale()),
        }
    }
    let worker = core.inner().0.clone();
    let result = tauri::async_runtime::spawn_blocking(move || worker.native_stop_before_exit())
        .await
        .map_err(|_| error("native_exit_pending", "无法核对本机工作是否已经停止。"))
        .and_then(|result| result);
    let mut pending = lifecycle.pending.lock().map_err(|_| stale())?;
    if result.is_ok() {
        pending.take();
        drop(pending);
        window.app_handle().exit(0);
    } else {
        lifecycle.exit_in_progress.store(false, Ordering::Release);
        if let Some(entry) = pending.as_mut() {
            entry.busy = false;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p0_02_exit_in_progress_guard_is_single_flight_and_resettable() {
        let flag = AtomicBool::new(false);
        assert!(try_begin_exit(&flag), "first exit attempt acquires guard");
        assert!(
            !try_begin_exit(&flag),
            "concurrent or duplicate exit attempt must be ignored"
        );
        assert!(
            !try_begin_exit(&flag),
            "subsequent duplicate attempts must remain blocked"
        );
        flag.store(false, Ordering::Release);
        assert!(
            try_begin_exit(&flag),
            "reset after failed stop allows a clean retry"
        );
    }

    #[test]
    fn p3_03_reusing_pending_close_refreshes_work_active_and_monotonically_sets_stop_started() {
        let mut pending: Option<PendingClose> = None;

        // 1. Initial prompt created with idle state.
        let p1 = upsert_pending_close(&mut pending, false, false, false);
        assert!(!p1.tray_available);
        assert!(!p1.work_active);
        assert!(!p1.stop_started);

        // 2. Re-triggering while active recording started refreshes work_active & tray_available while preserving token.
        let p2 = upsert_pending_close(&mut pending, true, true, false);
        assert_eq!(p2.token, p1.token);
        assert!(p2.tray_available);
        assert!(p2.work_active);
        assert!(!p2.stop_started);

        // 3. Background exit stop failure re-prompts with stop_started = true.
        let p3 = upsert_pending_close(&mut pending, true, true, true);
        assert_eq!(p3.token, p1.token);
        assert!(p3.work_active);
        assert!(p3.stop_started);

        // 4. Subsequent re-prompt with stop_started = false keeps stop_started = true (monotonic OR)
        //    while still refreshing work_active to the latest live state.
        let p4 = upsert_pending_close(&mut pending, true, false, false);
        assert_eq!(p4.token, p1.token);
        assert!(!p4.work_active);
        assert!(p4.stop_started);
    }

    #[test]
    fn initial_window_size_stays_fixed_and_floating_across_hidpi_and_standard_monitors() {
        // 2880x1800 @ 200% DPI (logical 1440x900, work area ~1440x852): must NOT fill the screen
        let (w200, h200) = compute_initial_window_logical_size(Some((1440.0, 852.0)));
        assert_eq!(w200, 1200.0);
        assert_eq!(h200, 750.0);
        assert!(w200 < 1440.0 - 48.0 && h200 < 852.0 - 48.0);

        // 2880x1800 @ 175% DPI (logical work area ~1646x980): exact fixed default 1200x760
        assert_eq!(
            compute_initial_window_logical_size(Some((1646.0, 980.0))),
            (1200.0, 760.0)
        );

        // 2880x1800 @ 150% DPI (logical work area ~1920x1152): exact fixed default 1200x760
        assert_eq!(
            compute_initial_window_logical_size(Some((1920.0, 1152.0))),
            (1200.0, 760.0)
        );

        // 2880x1800 @ 225% DPI (logical work area ~1280x752): comfortably bounded, never maximized
        let (w225, h225) = compute_initial_window_logical_size(Some((1280.0, 752.0)));
        assert_eq!(w225, 1126.0);
        assert_eq!(h225, 662.0);
        assert!(w225 < 1280.0 && h225 < 752.0);

        // 1920x1080 @ 125% DPI (logical work area ~1536x816): floats cleanly inside work area
        assert_eq!(
            compute_initial_window_logical_size(Some((1536.0, 816.0))),
            (1200.0, 718.0)
        );

        // Missing or invalid monitor falls back to exact fixed default
        assert_eq!(
            compute_initial_window_logical_size(None),
            (DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
        );
        assert_eq!(
            compute_initial_window_logical_size(Some((0.0, 900.0))),
            (DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
        );
    }
}
