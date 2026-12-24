//! Window actions stay in the native host and require its current close prompt.
use super::{Bridge, UiError, WindowCloseBehavior, error, valid_origin};
use memoweave_domain::RunId;
use serde::{Deserialize, Serialize};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::{
    Emitter, Manager,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

const CLOSE_EVENT: &str = "memoweave-desktop-close";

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
    pending: Mutex<Option<PendingClose>>,
    toggle_perception_item: Mutex<Option<MenuItem<tauri::Wry>>>,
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

fn prompt(window: &tauri::WebviewWindow, work_active: bool, stop_started: bool) {
    let state = window.state::<WindowLifecycle>();
    let Ok(mut pending) = state.pending.lock() else {
        return;
    };
    let view = pending
        .get_or_insert_with(|| PendingClose {
            prompt: ClosePrompt {
                token: RunId::new(),
                tray_available: state.tray_ready.load(Ordering::Acquire),
                stop_started,
                work_active,
            },
            busy: false,
        })
        .prompt
        .clone();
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
                    if !core.native_window_work_active() {
                        let _ = core.native_stop_before_exit();
                        app.exit(0);
                    } else {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let stop_core = core.clone();
                            let stopped = tauri::async_runtime::spawn_blocking(move || {
                                stop_core.native_stop_before_exit()
                            })
                            .await
                            .ok()
                            .is_some_and(|r| r.is_ok());
                            if stopped {
                                handle.exit(0);
                            } else {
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
            let _ = core.native_stop_before_exit();
        }
        CloseDisposition::StopAndExitSilently => {
            api.prevent_close();
            let handle = window.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let stop_core = core.clone();
                let stopped = tauri::async_runtime::spawn_blocking(move || {
                    stop_core.native_stop_before_exit()
                })
                .await
                .ok()
                .is_some_and(|r| r.is_ok());
                if stopped {
                    handle.exit(0);
                } else {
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
    } else if let Some(entry) = pending.as_mut() {
        entry.busy = false;
    }
    result
}
