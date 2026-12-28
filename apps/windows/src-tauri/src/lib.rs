//! Native Tauri host. Business composition lives in app-runtime.
pub use memoweave_desktop_api::*;
use std::sync::Arc;
#[cfg(windows)]
mod global_shortcuts;
#[cfg(windows)]
mod host {
    use super::*;
    use tauri::{Emitter, Manager};
    pub(crate) mod window_lifecycle;
    struct Bridge(Arc<dyn DesktopCore>);

    fn state_topics(action: &DesktopAction) -> &'static [&'static str] {
        match action {
            DesktopAction::EmergencyStop {}
            | DesktopAction::ResumeGlobalWork { .. }
            | DesktopAction::PauseAllCapture {}
            | DesktopAction::ResumePausedCapture { .. }
            | DesktopAction::StartAudioInput { .. }
            | DesktopAction::StartIsolatedVoiceInput { .. }
            | DesktopAction::StopAudioInput { .. }
            | DesktopAction::PauseAudioInput { .. }
            | DesktopAction::ResumeAudioInput { .. }
            | DesktopAction::SetProactiveAudio { .. }
            | DesktopAction::StartScreenWindow { .. }
            | DesktopAction::StopScreenCapture {}
            | DesktopAction::PauseScreenCapture {}
            | DesktopAction::ResumeScreenCapture { .. }
            | DesktopAction::SavePerceptionPolicy { .. }
            | DesktopAction::SnoozePerceptionToday {}
            | DesktopAction::ClearPerceptionSnooze {}
            | DesktopAction::StartPhoneSync { .. }
            | DesktopAction::StopPhoneSync {}
            | DesktopAction::DecidePhonePairing { .. }
            | DesktopAction::RevokePhonePairing { .. }
            | DesktopAction::GrantPhoneCapture { .. }
            | DesktopAction::PausePhoneCapture { .. } => &["control"],
            DesktopAction::RunWorkspaceCommand { .. }
            | DesktopAction::AcceptHotwordSuggestion { .. }
            | DesktopAction::ExecuteFolderImportPlan { .. } => &["data", "control"],
            DesktopAction::UpdateAgentBudget { .. }
            | DesktopAction::ResetAgentBudget { .. }
            | DesktopAction::SetLocalMcpEnabled { .. } => &["agent", "control"],
            DesktopAction::SaveUiPreferences { .. } => &["appearance"],
            DesktopAction::SelectAgent { .. }
            | DesktopAction::ScanExternalAgents {}
            | DesktopAction::SaveLlmSettings { .. }
            | DesktopAction::ImportPiCliAuth { .. }
            | DesktopAction::LogoutPiProvider { .. }
            | DesktopAction::SetAgentSettings { .. }
            | DesktopAction::SetAgentBackground { .. }
            | DesktopAction::SetBuiltinMemoryConsent { .. }
            | DesktopAction::ProbeLlmConnection { .. }
            | DesktopAction::SaveChatSession { .. }
            | DesktopAction::DeleteChatSession { .. } => &["agent"],
            DesktopAction::SetMemorySettings { .. } => &["agent", "control", "data", "notifications"],
            DesktopAction::AdoptImportFile { .. }
            | DesktopAction::AdoptImportBatch { .. }
            | DesktopAction::RebuildSemanticIndex { .. } => &["notifications", "data"],
            DesktopAction::AcknowledgeNotification { .. }
            | DesktopAction::SetSystemReminders { .. }
            | DesktopAction::DismissSystemReminder { .. }
            | DesktopAction::CancelImportBatch { .. }
            | DesktopAction::RetryImportBatch { .. }
            | DesktopAction::SendBuiltinMessage { .. }
            | DesktopAction::SendScopedBuiltinMessage { .. }
            | DesktopAction::SendBuiltinMethod { .. } => &["notifications"],
            DesktopAction::ApplyDataChange { .. }
            | DesktopAction::SetRetentionDays { .. }
            | DesktopAction::ApplyProjectReview { .. }
            | DesktopAction::ApplySpeakerReview { .. }
            | DesktopAction::ApplyTaskCandidate { .. }
            | DesktopAction::ControlWorkTask { .. }
            | DesktopAction::SetWorkTaskDeadline { .. }
            | DesktopAction::CreateScopedWorkReport { .. }
            | DesktopAction::CreatePreviousMonthReport { .. }
            | DesktopAction::EditReportText { .. }
            | DesktopAction::DeleteWorkReport { .. }
            | DesktopAction::ArchiveWorkReport { .. }
            | DesktopAction::KbCreateNode { .. }
            | DesktopAction::KbUpdateNode { .. }
            | DesktopAction::KbDeleteNode { .. }
            | DesktopAction::KbRestoreNode { .. }
            | DesktopAction::KbCreateEdge { .. }
            | DesktopAction::KbUpdateEdge { .. }
            | DesktopAction::KbDeleteEdge { .. }
            | DesktopAction::KbMergeNodes { .. }
            | DesktopAction::KbBatchDeleteNodes { .. }
            | DesktopAction::KbBatchGroupProject { .. }
            | DesktopAction::KbReorganizeSelection { .. }
            | DesktopAction::RetryImportItem { .. }
            | DesktopAction::KbCreateTimelineEntry { .. }
            | DesktopAction::KbUpdateTimelineEntry { .. }
            | DesktopAction::KbDeleteTimelineEntry { .. }
            | DesktopAction::KbRestoreTimelineEntry { .. }
            | DesktopAction::KbSmartCurateGraph {}
            | DesktopAction::KbSmartCurateTimeline { .. }
            | DesktopAction::RunKbGrooming { .. }
            | DesktopAction::ResolveKbGroomProposal { .. }
            | DesktopAction::KbArchiveItems { .. }
            | DesktopAction::KbUnarchiveItems { .. }
            | DesktopAction::KbApplySmartArchive { .. }
            | DesktopAction::RunAutoArchiveNow {}
            | DesktopAction::AnalyzeEventImageNow { .. }
            | DesktopAction::ClaimAudioSpeaker { .. }
            | DesktopAction::UpdateAudioTranscriptUnit { .. }
            | DesktopAction::ReapplyHotwordsRecent { .. }
            | DesktopAction::DismissHotwordSuggestion { .. }
            | DesktopAction::CreateEncryptedBackup { .. }
            | DesktopAction::RestoreEncryptedBackup { .. }
            | DesktopAction::DismissRestoreNotice {}
            | DesktopAction::RunDbMaintenance {}
            | DesktopAction::SaveRemoteBackupConfig { .. }
            | DesktopAction::UploadEncryptedBackupRemote { .. }
            | DesktopAction::DownloadRemoteBackup { .. }
            | DesktopAction::HydrateRuntimeComponent { .. }
            | DesktopAction::DownloadAndHydrateRuntimeComponent { .. }
            | DesktopAction::CancelRuntimeHydration {}
            | DesktopAction::SaveSystemErgonomics { .. }
            | DesktopAction::RefinePostMeetingSummary { .. }
            | DesktopAction::SaveUserMemoryProfile { .. }
            | DesktopAction::SaveBriefingSettings { .. }
            | DesktopAction::RefineWorkBriefing { .. }
            | DesktopAction::ImportKbMarkdownVault { .. }
            | DesktopAction::UndoKbAction {}
            | DesktopAction::RedoKbAction {}
            | DesktopAction::CleanupShortNoiseAudio {}
            | DesktopAction::KbLinkMention { .. }
            | DesktopAction::AddVoiceBookmark { .. }
            | DesktopAction::DeleteVoiceBookmark { .. }
            | DesktopAction::KbCompleteCommitment { .. } => &["data"],
            DesktopAction::DismissPostMeetingSummary { .. }
            | DesktopAction::MaterializePostMeetingSummary { .. }
            | DesktopAction::GenerateWorkBriefing { .. }
            | DesktopAction::DismissWorkBriefing { .. }
            | DesktopAction::ResolveAudioAttribution { .. }
            | DesktopAction::AddWatchedFolder { .. }
            | DesktopAction::RemoveWatchedFolder { .. }
            | DesktopAction::ScanWatchedFolder { .. }
            | DesktopAction::ReassignAudioProject { .. } => &["data", "notifications"],
            _ => &[],
        }
    }

    #[tauri::command]
    async fn core_request(
        window: tauri::WebviewWindow,
        state: tauri::State<'_, Bridge>,
        request: IpcRequest,
    ) -> Result<DesktopView, UiError> {
        let origin = window
            .url()
            .map_err(|_| error("forbidden_origin", "无法确定页面来源。"))?;
        let core = state.inner().0.clone();
        let core_after = state.inner().0.clone();
        let label = window.label().to_string();
        let origin = origin.to_string();
        let applies_data_change = matches!(&request.action, DesktopAction::ApplyDataChange { .. });
        let topics = state_topics(&request.action);
        let view = tauri::async_runtime::spawn_blocking(move || {
            dispatch(core.as_ref(), &label, &origin, &request)
        })
        .await
        .map_err(|_| error("core_unavailable", "工作服务暂时不可用。"))??;
        if topics.contains(&"control") {
            window_lifecycle::sync_tray_perception_label(
                window.app_handle(),
                core_after.native_perception_paused(),
            );
        }
        if applies_data_change
            && matches!(&view, DesktopView::DataProgress { progress } if progress.read_restricted)
        {
            let _ = window.emit("memoweave-data-scope-changed", ());
        }
        for topic in topics {
            let _ = window.emit("memoweave-state-changed", serde_json::json!({ "topic": topic }));
        }
        Ok(view)
    }
    pub fn run(core: Arc<dyn DesktopCore>) {
        run_with_options(core, false);
    }

    pub fn run_with_options(core: Arc<dyn DesktopCore>, started_autostart: bool) {
        tauri::Builder::default()
            .manage(Bridge(core.clone()))
            .manage(window_lifecycle::WindowLifecycle::default())
            .setup(move |app| {
                if let Some(window) = app.get_webview_window("main") {
                    window_lifecycle::apply_initial_window_geometry(&window);
                    if started_autostart {
                        let _ = window.hide();
                    }
                }
                window_lifecycle::install_tray(app, core.native_perception_paused());
                let handle = app.handle().clone();
                core.native_notification_foreground(Arc::new(move || {
                    let target = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                            let _ = window.emit("memoweave-state-changed", serde_json::json!({ "topic": "notifications" }));
                        }
                    });
                }));
                let agent_handle = app.handle().clone();
                core.native_agent_state_changed(Arc::new(move || {
                    let target = agent_handle.clone();
                    let _ = agent_handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            let _ = window.emit("memoweave-state-changed", serde_json::json!({ "topic": "agent" }));
                        }
                    });
                }));
                let control_handle = app.handle().clone();
                let control_core = core.clone();
                core.native_control_state_changed(Arc::new(move || {
                    let target = control_handle.clone();
                    let paused = control_core.native_perception_paused();
                    let _ = control_handle.run_on_main_thread(move || {
                        window_lifecycle::sync_tray_perception_label_now(&target, paused);
                        if let Some(window) = target.get_webview_window("main") {
                            let _ = window.emit("memoweave-state-changed", serde_json::json!({ "topic": "control" }));
                        }
                    });
                }));
                let stream_handle = app.handle().clone();
                core.native_chat_stream_event(Arc::new(move |payload| {
                    if let Some(window) = stream_handle.get_webview_window("main") {
                        let _ = window.emit("memoweave-chat-stream", payload);
                    }
                }));
                let mobile_cmd_handle = app.handle().clone();
                core.native_mobile_command(Arc::new(move |payload| {
                    let target = mobile_cmd_handle.clone();
                    let _ = mobile_cmd_handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            let _ = window.emit("memoweave-mobile-command", payload);
                        }
                    });
                }));
                let topics_handle = app.handle().clone();
                core.native_topics_changed(Arc::new(move |topics| {
                    let target = topics_handle.clone();
                    let _ = topics_handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            for topic in topics {
                                let _ = window.emit("memoweave-state-changed", serde_json::json!({ "topic": topic }));
                            }
                        }
                    });
                }));
                let nav_handle = app.handle().clone();
                core.native_workspace_navigate(Arc::new(move |payload| {
                    let target = nav_handle.clone();
                    let _ = nav_handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            let _ = window.emit("memoweave-workspace-navigate", payload);
                        }
                    });
                }));
                let audio_level_handle = app.handle().clone();
                core.native_audio_level(Arc::new(move |payload| {
                    if let Some(window) = audio_level_handle.get_webview_window("main") {
                        let _ = window.emit("memoweave-audio-level", payload);
                    }
                }));
                let audio_activity_handle = app.handle().clone();
                core.native_audio_activity(Arc::new(move |payload| {
                    let target = audio_activity_handle.clone();
                    let _ = audio_activity_handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            let _ = window.emit("memoweave-audio-activity", payload);
                        }
                    });
                }));
                let weave_progress_handle = app.handle().clone();
                core.native_kb_weave_progress(Arc::new(move |payload| {
                    let target = weave_progress_handle.clone();
                    let _ = weave_progress_handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            let _ = window.emit("memoweave-kb-weave-progress", payload);
                        }
                    });
                }));
                let shortcut_handle = app.handle().clone();
                if let Some(mgr) = crate::global_shortcuts::GlobalShortcutManager::start(Arc::new(move |ev_name| {
                    let target = shortcut_handle.clone();
                    let _ = shortcut_handle.run_on_main_thread(move || {
                        if let Some(window) = target.get_webview_window("main") {
                            if ev_name == crate::global_shortcuts::EVENT_QUICK_SEARCH {
                                let _ = window.show();
                                let _ = window.unminimize();
                                let _ = window.set_focus();
                            }
                            let _ = window.emit(ev_name, ());
                        }
                    });
                })) {
                    let mgr = Arc::new(mgr);
                    let mgr_apply = mgr.clone();
                    core.native_shortcuts_changed(Arc::new(move |settings| mgr_apply.apply(&settings)));
                    app.manage(mgr);
                }
                Ok(())
            })
            .invoke_handler(tauri::generate_handler![core_request, window_lifecycle::get_desktop_close_prompt, window_lifecycle::respond_desktop_close])
            .on_window_event(|window, event| {
                window_lifecycle::close_requested(window, event);
                match event {
                    tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Enter { .. }) => {
                        let _ = window.emit("memoweave-drag-state", serde_json::json!({ "dragging": true }));
                    }
                    tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Leave) => {
                        let _ = window.emit("memoweave-drag-state", serde_json::json!({ "dragging": false }));
                    }
                    tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) => {
                        let _ = window.emit("memoweave-drag-state", serde_json::json!({ "dragging": false }));
                        if window.label() != "main"
                            || !window
                                .get_webview_window("main")
                                .and_then(|w| w.url().ok())
                                .is_some_and(|u| valid_origin(u.as_str()))
                        {
                            return;
                        }
                        let core = window.state::<Bridge>().inner().0.clone();
                        let paths = paths.clone();
                        let win = window.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            let _ = core.native_file_drop(&paths);
                            let _ = win.emit("memoweave-state-changed", serde_json::json!({ "topic": "drops" }));
                        });
                    }
                    _ => {}
                }
            })
            .on_page_load(|webview, _| {
                if webview
                    .url()
                    .ok()
                    .is_some_and(|u| !valid_origin(u.as_str()))
                {
                    let _ = webview.close();
                }
            })
            .build(tauri::generate_context!())
            .expect("desktop host")
            .run(|app, event| {
                if matches!(event, tauri::RunEvent::Exit)
                    && let Some(bridge) = app.try_state::<Bridge>()
                {
                    let core = bridge.inner().0.clone();
                    let _ = core.native_stop_before_exit();
                }
            });
    }
}
pub fn has_autostart_arg<S: AsRef<str>>(args: &[S]) -> bool {
    args.iter().any(|arg| arg.as_ref() == "--autostart")
}

#[cfg(windows)]
pub use host::{run, run_with_options};

#[cfg(all(test, windows))]
mod host_tests {
    use super::*;

    #[test]
    fn parses_autostart_cli_flag_and_tray_perception_labels() {
        assert!(!has_autostart_arg::<&str>(&[]));
        assert!(!has_autostart_arg(&["--profile", "D:\\tmp"]));
        assert!(has_autostart_arg(&["--autostart"]));
        assert!(has_autostart_arg(&["--profile", "D:\\tmp", "--autostart"]));
        assert_eq!(host::window_lifecycle::tray_perception_label(false), "暂停本机感知");
        assert_eq!(host::window_lifecycle::tray_perception_label(true), "恢复本机感知");
    }

    #[test]
    fn resolves_window_close_disposition_for_ask_tray_and_exit() {
        use host::window_lifecycle::{CloseDisposition, resolve_close_action};

        // Ask always prompts (even when idle) so user can pick tray vs exit and remember choice
        assert_eq!(
            resolve_close_action(false, WindowCloseBehavior::Ask, true, false),
            CloseDisposition::ShowPrompt
        );
        assert_eq!(
            resolve_close_action(false, WindowCloseBehavior::Ask, true, true),
            CloseDisposition::ShowPrompt
        );
        // MinimizeToTray hides directly when tray is ready; falls back to prompt if tray missing
        assert_eq!(
            resolve_close_action(false, WindowCloseBehavior::MinimizeToTray, true, false),
            CloseDisposition::HideToTray
        );
        assert_eq!(
            resolve_close_action(false, WindowCloseBehavior::MinimizeToTray, true, true),
            CloseDisposition::HideToTray
        );
        assert_eq!(
            resolve_close_action(false, WindowCloseBehavior::MinimizeToTray, false, false),
            CloseDisposition::ShowPrompt
        );
        // Exit closes immediately when idle, or stops gracefully in background when work active
        assert_eq!(
            resolve_close_action(false, WindowCloseBehavior::Exit, true, false),
            CloseDisposition::ExitImmediately
        );
        assert_eq!(
            resolve_close_action(false, WindowCloseBehavior::Exit, true, true),
            CloseDisposition::StopAndExitSilently
        );
        // Active close prompt always keeps showing prompt
        assert_eq!(
            resolve_close_action(true, WindowCloseBehavior::MinimizeToTray, true, false),
            CloseDisposition::ShowPrompt
        );
    }

    #[test]
    fn r37_01_tray_label_sync_lock_drop_stress_never_deadlocks() {
        use std::sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        use std::time::{Duration, Instant};

        enum UiMsg {
            SetText(&'static str, mpsc::Sender<()>),
            RunControlCallback(bool),
            Quit,
        }

        #[derive(Clone)]
        struct FakeMenuItem {
            ui_tx: mpsc::Sender<UiMsg>,
        }
        impl FakeMenuItem {
            fn set_text(&self, text: &'static str) {
                let (ack_tx, ack_rx) = mpsc::channel();
                let _ = self.ui_tx.send(UiMsg::SetText(text, ack_tx));
                let _ = ack_rx.recv_timeout(Duration::from_secs(3));
            }
        }

        let (ui_tx, ui_rx) = mpsc::channel::<UiMsg>();
        let slot: Arc<Mutex<Option<FakeMenuItem>>> =
            Arc::new(Mutex::new(Some(FakeMenuItem { ui_tx: ui_tx.clone() })));
        let updates = Arc::new(AtomicUsize::new(0));
        let ui_slot = slot.clone();
        let ui_updates = updates.clone();

        // Simulated Windows UI thread: handles both synchronous set_text RPCs and queued main-thread callbacks.
        let ui_thread = std::thread::spawn(move || {
            let mut last = "";
            while let Ok(msg) = ui_rx.recv() {
                match msg {
                    UiMsg::SetText(label, ack) => {
                        last = label;
                        ui_updates.fetch_add(1, Ordering::AcqRel);
                        let _ = ack.send(());
                    }
                    UiMsg::RunControlCallback(paused) => {
                        if let Some(item) = host::window_lifecycle::take_cloned_slot(&ui_slot) {
                            let _ = item;
                            last = host::window_lifecycle::tray_perception_label(paused);
                            ui_updates.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                    UiMsg::Quit => break,
                }
            }
            last
        });

        let started = Instant::now();
        let mut workers = Vec::new();
        for tid in 0..6usize {
            let s = slot.clone();
            let tx = ui_tx.clone();
            workers.push(std::thread::spawn(move || {
                for i in 0..80usize {
                    let paused = (tid + i) % 2 == 0;
                    let _ = tx.send(UiMsg::RunControlCallback(paused));
                    if let Some(item) = host::window_lifecycle::take_cloned_slot(&s) {
                        item.set_text(host::window_lifecycle::tray_perception_label(paused));
                    }
                }
            }));
        }
        for w in workers {
            w.join().expect("worker finished without panic");
        }
        let _ = ui_tx.send(UiMsg::Quit);
        let final_label = ui_thread.join().expect("ui thread exited cleanly");
        assert!(started.elapsed() < Duration::from_secs(5), "took too long");
        assert_eq!(updates.load(Ordering::Acquire), 6 * 80 * 2);
        assert!(matches!(final_label, "暂停本机感知" | "恢复本机感知"));
    }
}
