//! Operational domain tools for `AppControlRegistry`:
//! - `memoweave_tasks_and_notices`
//! - `memoweave_capture_and_perception`
//! - `memoweave_app_settings`
//! - `memoweave_agent_and_models`
//! - `memoweave_phone_sync`
use crate::{
    app_control_registry::{RiskTier, ToolSpec},
    desktop_root::DesktopRoot,
};
use memoweave_desktop::{
    DesktopAction, DesktopCore, DesktopView, IpcRequest, SystemErgonomicsSettings, UiError,
    UserMemoryProfile, error,
};
use memoweave_domain::{DeviceId, RunId, SourceRef};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn call_action(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}

fn to_json(view: DesktopView) -> Result<Value, UiError> {
    serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化返回结果失败。"))
}

fn str_vec(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

// ---------- 5. memoweave_tasks_and_notices ----------

fn risk_tasks_and_notices(args: &Value) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "list_tasks" | "list_notices" | "get_reminder_settings" => RiskTier::ReadOnly,
        _ => RiskTier::ReversibleLocal,
    }
}

fn topics_tasks_and_notices(args: &Value) -> &'static [&'static str] {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "mark_notice_read" | "mark_all_notices_read" | "set_reminder_settings" => {
            &["notifications"]
        }
        _ => &[],
    }
}

fn exec_tasks_and_notices(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match action {
        "list_tasks" => to_json(call_action(
            root,
            DesktopAction::GetWorkQueue {
                task_after: None,
                candidate_after: None,
            },
        )?),
        "list_notices" => to_json(call_action(root, DesktopAction::GetNotifications {})?),
        "mark_notice_read" => {
            let raw_id = args
                .get("notice_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "mark_notice_read 需要提供 notice_id。"))?;
            let id: RunId = serde_json::from_value(json!(raw_id))
                .map_err(|_| error("invalid_arguments", "notice_id 不是有效的 UUID。"))?;
            let dismiss = args
                .get("dismiss")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            to_json(call_action(
                root,
                DesktopAction::AcknowledgeNotification { id, dismiss },
            )?)
        }
        "mark_all_notices_read" => {
            let dismiss = args
                .get("dismiss")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let DesktopView::Notifications { snapshot } =
                call_action(root, DesktopAction::GetNotifications {})?
            else {
                return Err(error("notifications_unavailable", "通知列表暂时不可用。"));
            };
            let mut marked = 0u32;
            for item in &snapshot.items {
                if !item.read || dismiss {
                    if call_action(
                        root,
                        DesktopAction::AcknowledgeNotification {
                            id: item.task,
                            dismiss,
                        },
                    )
                    .is_ok()
                    {
                        marked += 1;
                    }
                }
            }
            let updated = call_action(root, DesktopAction::GetNotifications {})?;
            Ok(json!({ "marked_count": marked, "notifications": updated }))
        }
        "get_reminder_settings" => {
            let include_list = args
                .get("include_list")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            to_json(call_action(
                root,
                DesktopAction::GetSystemReminders { list: include_list },
            )?)
        }
        "set_reminder_settings" => {
            let enabled = args
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| error("invalid_arguments", "set_reminder_settings 需要提供 enabled 布尔值。"))?;
            let DesktopView::SystemReminders { status, .. } =
                call_action(root, DesktopAction::GetSystemReminders { list: false })?
            else {
                return Err(error("reminder_unavailable", "提醒设置暂时不可用。"));
            };
            let view = call_action(
                root,
                DesktopAction::SetSystemReminders {
                    enabled,
                    expected_revision: status.revision,
                },
            )?;
            Ok(json!({
                "previous_enabled": status.enabled,
                "result": view,
                "undo_available": true,
            }))
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_tasks_and_notices 不支持该 action。",
        )),
    }
}

// ---------- 6. memoweave_capture_and_perception ----------

fn is_update_policy_approval_required(root: Option<&DesktopRoot>, args: &Value) -> bool {
    if args.get("image_vision_enabled").and_then(Value::as_bool) == Some(true)
        || args.get("allow_visual_chat_context").and_then(Value::as_bool) == Some(true)
    {
        return true;
    }
    if let Some(mode) = args.get("watchlist_mode").and_then(Value::as_str)
        && !mode.trim().eq_ignore_ascii_case("watchlist_only")
    {
        return true;
    }
    let touches_denied_procs = args.get("denied_process_names").is_some();
    let touches_denied_titles = args.get("denied_title_keywords").is_some();
    if !touches_denied_procs && !touches_denied_titles {
        return false;
    }
    let Some(current) = root.and_then(|r| {
        match call_action(r, DesktopAction::GetPerceptionPolicy {}) {
            Ok(DesktopView::PerceptionPolicy { policy }) => Some(policy),
            _ => None,
        }
    }) else {
        // Without live policy context, conservatively require approval when modifying denylists.
        return true;
    };
    if touches_denied_procs {
        let proposed: BTreeSet<String> = str_vec(args, "denied_process_names")
            .into_iter()
            .map(|s| crate::perception_policy::normalize_exe_basename(&s))
            .filter(|s| !s.is_empty())
            .collect();
        let relaxes = current.denied_process_names.iter().any(|cur| {
            let norm = crate::perception_policy::normalize_exe_basename(cur);
            !norm.is_empty() && !proposed.contains(&norm)
        });
        if relaxes {
            return true;
        }
    }
    if touches_denied_titles {
        let proposed: BTreeSet<String> = str_vec(args, "denied_title_keywords")
            .into_iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let relaxes = current.denied_title_keywords.iter().any(|cur| {
            let norm = cur.trim().to_lowercase();
            !norm.is_empty() && !proposed.contains(&norm)
        });
        if relaxes {
            return true;
        }
    }
    false
}

pub(crate) fn risk_capture_and_perception_with_root(
    root: Option<&DesktopRoot>,
    args: &Value,
) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "get_status" | "get_policy" | "get_pending_audio_attributions" | "audio_live_level" => {
            RiskTier::ReadOnly
        }
        "start_audio" | "start_screen" | "resume_all" | "mic_self_check" => {
            RiskTier::ApprovalRequired
        }
        "snooze_today" => {
            if args.get("clear").and_then(Value::as_bool) == Some(true) {
                RiskTier::ApprovalRequired
            } else {
                RiskTier::ReversibleLocal
            }
        }
        "update_policy" => {
            if is_update_policy_approval_required(root, args) {
                RiskTier::ApprovalRequired
            } else {
                RiskTier::ReversibleLocal
            }
        }
        _ => RiskTier::ReversibleLocal,
    }
}

fn risk_capture_and_perception(args: &Value) -> RiskTier {
    risk_capture_and_perception_with_root(None, args)
}

fn topics_capture_and_perception(args: &Value) -> &'static [&'static str] {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "pause_all" | "resume_all" | "update_policy" | "snooze_today" | "update_hotwords"
        | "start_audio" | "start_screen" => &["control"],
        "cleanup_short_noise" | "add_voice_bookmark" | "delete_voice_bookmark" => &["data"],
        "resolve_audio_attribution" => &["data", "notifications"],
        _ => &[],
    }
}

fn exec_capture_and_perception(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match action {
        "get_status" => {
            let capture = call_action(root, DesktopAction::GetCaptureControl {})?;
            let perception = call_action(root, DesktopAction::GetPerceptionStatus {})?;
            let audio = call_action(root, DesktopAction::GetAudioCaptureStatus {})?;
            let screen = call_action(root, DesktopAction::GetScreenCaptureStatus {})?;
            let (processing_stage, recent_activities, last_activity_at_ms) = match &audio {
                DesktopView::AudioCaptureStatus {
                    processing_stage,
                    recent_activities,
                    last_activity_at_ms,
                    ..
                } => (
                    processing_stage.clone(),
                    recent_activities.clone(),
                    *last_activity_at_ms,
                ),
                _ => (String::new(), Vec::new(), None),
            };
            Ok(json!({
                "capture_control": capture,
                "perception_status": perception,
                "audio_status": audio,
                "screen_status": screen,
                "processing_stage": processing_stage,
                "recent_activities": recent_activities,
                "last_activity_at_ms": last_activity_at_ms,
            }))
        }
        "pause_all" => {
            let view = call_action(root, DesktopAction::PauseAllCapture {})?;
            Ok(json!({ "result": view, "undo_available": true }))
        }
        "resume_all" => {
            let DesktopView::CaptureControl { control } =
                call_action(root, DesktopAction::GetCaptureControl {})?
            else {
                return Err(error("capture_control_unavailable", "无法读取采集控制状态。"));
            };
            let view = call_action(
                root,
                DesktopAction::ResumePausedCapture {
                    expected_version: control.version,
                },
            )?;
            Ok(json!({ "result": view, "undo_available": true }))
        }
        "get_policy" => to_json(call_action(root, DesktopAction::GetPerceptionPolicy {})?),
        "update_policy" => {
            let DesktopView::PerceptionPolicy { policy: current } =
                call_action(root, DesktopAction::GetPerceptionPolicy {})?
            else {
                return Err(error("perception_unavailable", "无法读取感知策略。"));
            };
            let mut next = current.clone();
            if let Some(v) = args.get("schedule_enabled").and_then(Value::as_bool) {
                next.schedule_enabled = v;
            }
            if let Some(v) = args.get("watchlist_enabled").and_then(Value::as_bool) {
                next.watchlist_enabled = v;
            }
            if let Some(v) = args.get("watchlist_mode").and_then(Value::as_str) {
                next.watchlist_mode = v.trim().to_owned();
            }
            if let Some(v) = args.get("image_vision_enabled").and_then(Value::as_bool) {
                next.image_vision_enabled = v;
            }
            if let Some(v) = args.get("allow_visual_chat_context").and_then(Value::as_bool) {
                next.allow_visual_chat_context = v;
            }
            if let Some(v) = args.get("auto_archive_enabled").and_then(Value::as_bool) {
                next.auto_archive_enabled = v;
            }
            if let Some(v) = args.get("auto_archive_after_days").and_then(Value::as_u64) {
                next.auto_archive_after_days = v.clamp(1, 3650) as u32;
            }
            if let Some(v) = args.get("hotword_correction_enabled").and_then(Value::as_bool) {
                next.hotword_correction_enabled = v;
            }
            if let Some(v) = args.get("hotword_use_kb_names").and_then(Value::as_bool) {
                next.hotword_use_kb_names = v;
            }
            if let Some(v) = args.get("hotword_fuzzy_pinyin").and_then(Value::as_bool) {
                next.hotword_fuzzy_pinyin = v;
            }
            if let Some(v) = args.get("auto_meeting_dual_track").and_then(Value::as_bool) {
                next.auto_meeting_dual_track = v;
            }
            if let Some(v) = args.get("audio_sensitivity").and_then(Value::as_str) {
                next.audio_sensitivity = v.trim().to_ascii_lowercase();
            }
            if args.get("denied_process_names").is_some() {
                next.denied_process_names = str_vec(args, "denied_process_names");
            }
            if args.get("denied_title_keywords").is_some() {
                next.denied_title_keywords = str_vec(args, "denied_title_keywords");
            }
            let saved = call_action(
                root,
                DesktopAction::SavePerceptionPolicy {
                    expected_revision: Some(current.revision),
                    policy: next,
                },
            )?;
            Ok(json!({
                "previous": current,
                "result": saved,
                "undo_available": true,
            }))
        }
        "snooze_today" => {
            let clear = args.get("clear").and_then(Value::as_bool).unwrap_or(false);
            let view = if clear {
                call_action(root, DesktopAction::ClearPerceptionSnooze {})?
            } else {
                call_action(root, DesktopAction::SnoozePerceptionToday {})?
            };
            Ok(json!({ "result": view, "undo_available": true }))
        }
        "update_hotwords" => {
            let DesktopView::PerceptionPolicy { policy: current } =
                call_action(root, DesktopAction::GetPerceptionPolicy {})?
            else {
                return Err(error("perception_unavailable", "无法读取感知策略。"));
            };
            let prev_hotwords = current.hotwords.clone();
            let mut next = current.clone();
            if args.get("hotwords").is_some() {
                next.hotwords = str_vec(args, "hotwords");
            } else {
                let mut set: BTreeSet<String> = next.hotwords.iter().cloned().collect();
                for w in str_vec(args, "add_hotwords") {
                    let clean = w.trim();
                    if !clean.is_empty() {
                        set.insert(clean.to_owned());
                    }
                }
                for w in str_vec(args, "remove_hotwords") {
                    set.remove(w.trim());
                }
                next.hotwords = set.into_iter().collect();
            }
            if let Some(v) = args.get("hotword_correction_enabled").and_then(Value::as_bool) {
                next.hotword_correction_enabled = v;
            }
            let saved = call_action(
                root,
                DesktopAction::SavePerceptionPolicy {
                    expected_revision: Some(current.revision),
                    policy: next,
                },
            )?;
            Ok(json!({
                "previous_hotwords": prev_hotwords,
                "result": saved,
                "undo_available": true,
            }))
        }
        "cleanup_short_noise" => {
            to_json(call_action(root, DesktopAction::CleanupShortNoiseAudio {})?)
        }
        "get_pending_audio_attributions" => to_json(call_action(
            root,
            DesktopAction::GetPendingAudioAttributions {},
        )?),
        "resolve_audio_attribution" => {
            let attribution_id = args
                .get("attribution_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    error("invalid_arguments", "resolve_audio_attribution 需要提供 attribution_id。")
                })?
                .to_owned();
            let decision = args
                .get("decision")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    error("invalid_arguments", "resolve_audio_attribution 需要提供 decision。")
                })?
                .to_owned();
            let project_id = args
                .get("project_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let new_project_title = args
                .get("new_project_title")
                .and_then(Value::as_str)
                .map(str::to_owned);
            to_json(call_action(
                root,
                DesktopAction::ResolveAudioAttribution {
                    attribution_id,
                    decision,
                    project_id,
                    new_project_title,
                },
            )?)
        }
        "start_audio" => {
            let DesktopView::AudioInputs {
                options,
                policy_revision,
            } = call_action(root, DesktopAction::ListAudioInputs {})?
            else {
                return Err(error("audio_unavailable", "无法枚举音频输入设备。"));
            };
            let target_label = args
                .get("device_label")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_lowercase());
            let chosen = if let Some(lbl) = target_label {
                options
                    .iter()
                    .find(|o| o.label.to_lowercase().contains(&lbl))
            } else {
                options.iter().find(|o| o.default).or_else(|| options.first())
            };
            let Some(opt) = chosen else {
                return Err(error("audio_input_not_found", "未找到可用的音频输入设备。"));
            };
            to_json(call_action(
                root,
                DesktopAction::StartAudioInput {
                    selection: opt.id,
                    expected_policy: policy_revision,
                },
            )?)
        }
        "start_screen" => {
            let DesktopView::ScreenWindows {
                options,
                policy_revision,
            } = call_action(root, DesktopAction::ListScreenWindows {})?
            else {
                return Err(error("screen_unavailable", "无法枚举可采集窗口。"));
            };
            let target_title = args
                .get("window_title")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_lowercase());
            let chosen = if let Some(title) = target_title {
                options
                    .iter()
                    .find(|o| o.label.to_lowercase().contains(&title))
            } else {
                options.first()
            };
            let Some(opt) = chosen else {
                return Err(error("screen_window_not_found", "未找到匹配的可采集窗口。"));
            };
            to_json(call_action(
                root,
                DesktopAction::StartScreenWindow {
                    selection: opt.id,
                    expected_policy: policy_revision,
                },
            )?)
        }
        "audio_live_level" => to_json(call_action(root, DesktopAction::GetAudioLiveLevel {})?),
        "mic_self_check" => {
            let duration_ms = args.get("duration_ms").and_then(Value::as_u64);
            to_json(call_action(
                root,
                DesktopAction::RunMicSelfCheck { duration_ms },
            )?)
        }
        "add_voice_bookmark" => {
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let timeline_entry_id = args
                .get("timeline_entry_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let offset_ms = args.get("offset_ms").and_then(Value::as_u64);
            let label = args.get("label").and_then(Value::as_str).map(str::to_owned);
            let category = args
                .get("category")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let note = args.get("note").and_then(Value::as_str).map(str::to_owned);
            to_json(call_action(
                root,
                DesktopAction::AddVoiceBookmark {
                    source_id,
                    timeline_entry_id,
                    offset_ms,
                    label,
                    category,
                    note,
                },
            )?)
        }
        "delete_voice_bookmark" => {
            let id = args
                .get("bookmark_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    error("invalid_arguments", "delete_voice_bookmark 需要提供 bookmark_id。")
                })?
                .to_owned();
            to_json(call_action(root, DesktopAction::DeleteVoiceBookmark { id })?)
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_capture_and_perception 不支持该 action。",
        )),
    }
}

// ---------- 7. memoweave_app_settings ----------

fn risk_app_settings(args: &Value) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "get_owner"
        | "get_ergonomics"
        | "get_user_profile"
        | "list_briefings"
        | "get_retention" => RiskTier::ReadOnly,
        "update_retention"
        | "analyze_folder_for_import"
        | "add_watched_folder"
        | "scan_watched_folder" => RiskTier::ApprovalRequired,
        "set_ergonomics" => {
            if args.get("launch_at_login").and_then(Value::as_bool) == Some(true) {
                RiskTier::ApprovalRequired
            } else {
                RiskTier::ReversibleLocal
            }
        }
        _ => RiskTier::ReversibleLocal,
    }
}

fn topics_app_settings(args: &Value) -> &'static [&'static str] {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "set_owner" | "set_ergonomics" | "update_user_profile" | "update_retention"
        | "retry_import_item" => &["data"],
        "generate_briefing" | "rebuild_semantic_index" | "add_watched_folder"
        | "remove_watched_folder" | "scan_watched_folder" => &["data", "notifications"],
        _ => &[],
    }
}

fn exec_app_settings(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match action {
        "get_owner" => to_json(call_action(root, DesktopAction::GetOwnerProfile {})?),
        "set_owner" => {
            let display_name = args
                .get("display_name")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "set_owner 需要提供 display_name。"))?
                .to_owned();
            let DesktopView::OwnerProfile { profile } =
                call_action(root, DesktopAction::GetOwnerProfile {})?
            else {
                return Err(error("owner_unavailable", "无法读取本人称呼档案。"));
            };
            let view = call_action(
                root,
                DesktopAction::SetOwnerProfile {
                    display_name,
                    expected_revision: profile.revision.clone(),
                    expected_policy: profile.policy_revision,
                },
            )?;
            Ok(json!({
                "previous": profile,
                "result": view,
                "undo_available": true,
            }))
        }
        "get_ergonomics" => to_json(call_action(root, DesktopAction::GetSystemErgonomics {})?),
        "set_ergonomics" => {
            let current = root.ergonomics_store().settings();
            let next = SystemErgonomicsSettings {
                launch_at_login: args
                    .get("launch_at_login")
                    .and_then(Value::as_bool)
                    .unwrap_or(current.launch_at_login),
                shortcuts_enabled: args
                    .get("shortcuts_enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(current.shortcuts_enabled),
                quick_search_shortcut: args
                    .get("quick_search_shortcut")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| current.quick_search_shortcut.clone()),
                toggle_perception_shortcut: args
                    .get("toggle_perception_shortcut")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| current.toggle_perception_shortcut.clone()),
                post_meeting_summary_enabled: args
                    .get("post_meeting_summary_enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(current.post_meeting_summary_enabled),
                close_behavior: match args.get("close_behavior").and_then(Value::as_str) {
                    Some("ask") => memoweave_desktop::WindowCloseBehavior::Ask,
                    Some("minimize_to_tray") => {
                        memoweave_desktop::WindowCloseBehavior::MinimizeToTray
                    }
                    Some("exit") => memoweave_desktop::WindowCloseBehavior::Exit,
                    Some(other) => {
                        return Err(memoweave_desktop::error(
                            "invalid_request",
                            &format!(
                                "不支持的关闭窗口行为「{other}」，请使用 ask、minimize_to_tray 或 exit。"
                            ),
                        ));
                    }
                    None => current.close_behavior,
                },
            };
            let view = root.save_system_ergonomics_impl(next)?;
            Ok(json!({
                "previous": current,
                "result": view,
                "undo_available": true,
            }))
        }
        "get_user_profile" => {
            let profile = root.get_user_memory_profile_impl()?;
            Ok(json!({ "profile": profile }))
        }
        "update_user_profile" => {
            let current = root.get_user_memory_profile_impl()?;
            let next = UserMemoryProfile {
                enabled: args
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(current.enabled),
                display_role: args
                    .get("display_role")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| current.display_role.clone()),
                reporting_style: args
                    .get("reporting_style")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| current.reporting_style.clone()),
                focus_projects: if args.get("focus_projects").is_some() {
                    str_vec(args, "focus_projects")
                } else {
                    current.focus_projects.clone()
                },
                domain_glossary: if args.get("domain_glossary").is_some() {
                    str_vec(args, "domain_glossary")
                } else {
                    current.domain_glossary.clone()
                },
                custom_preferences: args
                    .get("custom_preferences")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| current.custom_preferences.clone()),
                updated_at_ms: 0,
            };
            let saved = root.save_user_memory_profile_impl(next)?;
            Ok(json!({
                "previous": current,
                "current": saved,
                "undo_available": true,
            }))
        }
        "list_briefings" => {
            let include_dismissed = args
                .get("include_dismissed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let briefings = root.list_work_briefings_impl(include_dismissed)?;
            Ok(json!({ "briefings": briefings }))
        }
        "generate_briefing" => {
            let kind = args
                .get("briefing_kind")
                .and_then(Value::as_str)
                .unwrap_or("daily");
            let (briefing, created) = root.generate_work_briefing_impl(kind)?;
            Ok(json!({ "briefing": briefing, "created": created }))
        }
        "get_retention" => {
            let DesktopView::DataSettings { settings } =
                call_action(root, DesktopAction::GetDataSettings { after: None })?
            else {
                return Err(error("data_settings_unavailable", "无法读取数据保留周期设置。"));
            };
            Ok(json!({
                "work_days": settings.work_days,
                "audio_days": settings.audio_days,
                "execution_days": settings.execution_days,
                "diagnostic_days": settings.diagnostic_days,
                "retention_revision": settings.retention_revision,
                "source_count": settings.source_count,
            }))
        }
        "update_retention" => {
            let audio_days = args
                .get("audio_days")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let work_days = args
                .get("work_days")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let execution_days = args
                .get("execution_days")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            let diagnostic_days = args
                .get("diagnostic_days")
                .and_then(Value::as_u64)
                .map(|v| v as u32);
            to_json(call_action(
                root,
                DesktopAction::SetRetentionDays {
                    audio_days,
                    work_days,
                    execution_days,
                    diagnostic_days,
                },
            )?)
        }
        "rebuild_semantic_index" => {
            let DesktopView::MemorySettings { settings } =
                call_action(root, DesktopAction::GetMemorySettings {})?
            else {
                return Err(error("memory_unavailable", "无法获取策略版本。"));
            };
            to_json(call_action(
                root,
                DesktopAction::RebuildSemanticIndex {
                    expected_policy: settings.policy_revision,
                },
            )?)
        }
        "retry_import_item" => {
            let batch_raw = args
                .get("batch_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "retry_import_item 需要提供 batch_id。"))?;
            let batch: RunId = serde_json::from_value(json!(batch_raw))
                .map_err(|_| error("invalid_arguments", "batch_id 不是有效的 UUID。"))?;
            let source: SourceRef = serde_json::from_value(
                args.get("source").cloned().unwrap_or(Value::Null),
            )
            .map_err(|_| error("invalid_arguments", "retry_import_item 需要提供有效的 source 对象。"))?;
            to_json(call_action(
                root,
                DesktopAction::RetryImportItem { batch, source },
            )?)
        }
        "analyze_folder_for_import" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    error("invalid_arguments", "analyze_folder_for_import 需要提供本地目录 path。")
                })?
                .to_owned();
            let large_file_threshold_mb = args
                .get("large_file_threshold_mb")
                .and_then(Value::as_u64);
            to_json(call_action(
                root,
                DesktopAction::AnalyzeFolderForImport {
                    path,
                    large_file_threshold_mb,
                },
            )?)
        }
        "add_watched_folder" => {
            let path = args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    error("invalid_arguments", "add_watched_folder 需要提供本地目录 path。")
                })?
                .to_owned();
            let auto_parse_new = args.get("auto_parse_new").and_then(Value::as_bool);
            let large_file_threshold_mb = args
                .get("large_file_threshold_mb")
                .and_then(Value::as_u64);
            to_json(call_action(
                root,
                DesktopAction::AddWatchedFolder {
                    path,
                    auto_parse_new,
                    large_file_threshold_mb,
                },
            )?)
        }
        "remove_watched_folder" => {
            let id = args
                .get("folder_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    error("invalid_arguments", "remove_watched_folder 需要提供 folder_id。")
                })?
                .to_owned();
            to_json(call_action(root, DesktopAction::RemoveWatchedFolder { id })?)
        }
        "scan_watched_folder" => {
            let id = args
                .get("folder_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            to_json(call_action(root, DesktopAction::ScanWatchedFolder { id })?)
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_app_settings 不支持该 action。",
        )),
    }
}

// ---------- 8. memoweave_agent_and_models ----------

fn risk_agent_and_models(args: &Value) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "get_selection"
        | "list_agents"
        | "get_llm_settings"
        | "get_usage_telemetry"
        | "get_agent_budget"
        | "get_local_mcp_status" => RiskTier::ReadOnly,
        "set_local_mcp_enabled" => RiskTier::ApprovalRequired,
        _ => RiskTier::ReversibleLocal,
    }
}

fn topics_agent_and_models(args: &Value) -> &'static [&'static str] {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "scan_agents" => &["agent"],
        "update_agent_budget" | "reset_agent_budget" | "set_local_mcp_enabled" => {
            &["agent", "control"]
        }
        _ => &[],
    }
}

fn exec_agent_and_models(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match action {
        "get_selection" => to_json(call_action(root, DesktopAction::GetAgentSelection {})?),
        "list_agents" => to_json(call_action(root, DesktopAction::GetExternalAgents {})?),
        "scan_agents" => to_json(call_action(root, DesktopAction::ScanExternalAgents {})?),
        "get_llm_settings" => to_json(call_action(root, DesktopAction::GetLlmSettings {})?),
        "get_usage_telemetry" => {
            let days = args
                .get("days")
                .and_then(Value::as_u64)
                .map(|d| d.clamp(1, 365) as u32);
            to_json(call_action(root, DesktopAction::GetUsageTelemetry { days })?)
        }
        "get_agent_budget" => {
            let DesktopView::AgentSettings { settings } =
                call_action(root, DesktopAction::GetAgentSettings {})?
            else {
                return Err(error("agent_unavailable", "无法读取代理额度状态。"));
            };
            Ok(json!({
                "harness_id": settings.harness_id,
                "active_budget": settings.budget,
                "harness_budgets": settings.harness_budgets,
                "token_limit": settings.token_limit,
                "spent": settings.spent,
                "reserved": settings.reserved,
            }))
        }
        "update_agent_budget" => {
            let harness_id = args
                .get("harness_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let limit_tokens = args.get("limit_tokens").and_then(Value::as_u64);
            let unlimited = args.get("unlimited").and_then(Value::as_bool);
            let reset_period = args
                .get("reset_period")
                .and_then(Value::as_str)
                .map(str::to_owned);
            to_json(call_action(
                root,
                DesktopAction::UpdateAgentBudget {
                    harness_id,
                    limit_tokens,
                    unlimited,
                    reset_period,
                },
            )?)
        }
        "reset_agent_budget" => {
            let harness_id = args
                .get("harness_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            to_json(call_action(
                root,
                DesktopAction::ResetAgentBudget { harness_id },
            )?)
        }
        "get_local_mcp_status" => to_json(call_action(root, DesktopAction::GetLocalMcpStatus {})?),
        "set_local_mcp_enabled" => {
            let enabled = args
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    error("invalid_arguments", "set_local_mcp_enabled 需要提供 enabled 布尔值。")
                })?;
            to_json(call_action(
                root,
                DesktopAction::SetLocalMcpEnabled { enabled },
            )?)
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_agent_and_models 不支持该 action。",
        )),
    }
}

// ---------- 9. memoweave_phone_sync ----------

fn risk_phone_sync(args: &Value) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "get_status" => RiskTier::ReadOnly,
        "start_listener" | "create_pair_code" | "grant_capture" => RiskTier::ApprovalRequired,
        _ => RiskTier::ReversibleLocal,
    }
}

fn topics_phone_sync(args: &Value) -> &'static [&'static str] {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "get_status" => &[],
        _ => &["control"],
    }
}

fn exec_phone_sync(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match action {
        "get_status" => to_json(call_action(root, DesktopAction::GetPhoneSyncSettings {})?),
        "start_listener" => {
            let address = args
                .get("address")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    crate::desktop_phone_sync::detect_local_lan_address()
                        .unwrap_or_else(|| "127.0.0.1:37277".to_owned())
                });
            to_json(call_action(
                root,
                DesktopAction::StartPhoneSync { address },
            )?)
        }
        "stop_listener" => to_json(call_action(root, DesktopAction::StopPhoneSync {})?),
        "create_pair_code" => to_json(call_action(root, DesktopAction::CreatePhonePairCode {})?),
        "grant_capture" => {
            let raw_dev = args
                .get("device_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "grant_capture 需要提供 device_id。"))?;
            let device: DeviceId = serde_json::from_value(json!(raw_dev))
                .map_err(|_| error("invalid_arguments", "device_id 不是有效的 UUID。"))?;
            let minutes = args
                .get("minutes")
                .and_then(Value::as_u64)
                .unwrap_or(60)
                .clamp(1, 1440) as u32;
            let persistent = args.get("persistent").and_then(Value::as_bool);
            let DesktopView::PhoneSyncSettings { settings } =
                call_action(root, DesktopAction::GetPhoneSyncSettings {})?
            else {
                return Err(error("phone_sync_unavailable", "无法读取手机同步配置。"));
            };
            let matched = settings
                .devices
                .iter()
                .find(|d| d.device == device)
                .ok_or_else(|| error("phone_device_not_found", "未找到指定的已配对手机设备。"))?;
            let expected_policy = settings.policy_revision.ok_or_else(|| {
                error("phone_sync_unavailable", "手机同步策略版本当前不可用，请先开启工作记忆。")
            })?;
            to_json(call_action(
                root,
                DesktopAction::GrantPhoneCapture {
                    device,
                    expected_generation: matched.generation,
                    expected_policy,
                    minutes,
                    persistent,
                },
            )?)
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_phone_sync 不支持该 action。",
        )),
    }
}

pub(crate) fn ops_domain_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "memoweave_tasks_and_notices",
            description: "List MemoWeave work tasks, review candidates, and system notifications; mark one or all notifications as read/dismissed; inspect or toggle desktop reminder settings.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "list_tasks",
                            "list_notices",
                            "mark_notice_read",
                            "mark_all_notices_read",
                            "get_reminder_settings",
                            "set_reminder_settings"
                        ],
                        "description": "Tasks and notifications operation."
                    },
                    "notice_id": { "type": "string", "description": "UUID of the notification for mark_notice_read." },
                    "dismiss": { "type": "boolean", "description": "Whether to also dismiss the notification(s)." },
                    "enabled": { "type": "boolean", "description": "Enable/disable desktop reminders for set_reminder_settings." },
                    "include_list": { "type": "boolean", "description": "Whether to include scheduled reminder items." }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_tasks_and_notices,
            topics_classifier: topics_tasks_and_notices,
            execute: exec_tasks_and_notices,
        },
        ToolSpec {
            name: "memoweave_capture_and_perception",
            description: "Inspect audio/screen capture, perception status/policy, live audio meter, and non-destructive mic self-check; pause capture, snooze perception today, update safe policy/audio sensitivity or ASR hotwords, manage voice highlight bookmarks, clean short noise audio, resolve audio project attributions; or start/resume capture, clear snooze, or relax privacy/vision policy (approval required).",
            input_schema: serde_json::from_str(r#"{
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "get_status",
                            "pause_all",
                            "resume_all",
                            "get_policy",
                            "update_policy",
                            "snooze_today",
                            "update_hotwords",
                            "cleanup_short_noise",
                            "get_pending_audio_attributions",
                            "resolve_audio_attribution",
                            "start_audio",
                            "start_screen",
                            "audio_live_level",
                            "mic_self_check",
                            "add_voice_bookmark",
                            "delete_voice_bookmark"
                        ],
                        "description": "Capture and perception control action."
                    },
                    "clear": { "type": "boolean", "description": "For snooze_today: set true to clear an active snooze." },
                    "schedule_enabled": { "type": "boolean" },
                    "watchlist_enabled": { "type": "boolean" },
                    "watchlist_mode": { "type": "string", "enum": ["watchlist_only", "all_except_denied"] },
                    "image_vision_enabled": { "type": "boolean" },
                    "allow_visual_chat_context": { "type": "boolean" },
                    "auto_archive_enabled": { "type": "boolean" },
                    "auto_archive_after_days": { "type": "integer", "minimum": 1, "maximum": 3650 },
                    "hotword_correction_enabled": { "type": "boolean" },
                    "hotword_use_kb_names": { "type": "boolean" },
                    "hotword_fuzzy_pinyin": { "type": "boolean" },
                    "auto_meeting_dual_track": { "type": "boolean" },
                    "audio_sensitivity": { "type": "string", "enum": ["quiet_study", "balanced", "noisy_office"] },
                    "denied_process_names": { "type": "array", "items": { "type": "string" } },
                    "denied_title_keywords": { "type": "array", "items": { "type": "string" } },
                    "hotwords": { "type": "array", "items": { "type": "string" } },
                    "add_hotwords": { "type": "array", "items": { "type": "string" } },
                    "remove_hotwords": { "type": "array", "items": { "type": "string" } },
                    "attribution_id": { "type": "string" },
                    "decision": { "type": "string", "enum": ["link_project", "standalone", "create_project", "dismiss"] },
                    "project_id": { "type": "string" },
                    "new_project_title": { "type": "string" },
                    "device_label": { "type": "string", "description": "Optional audio input label hint for start_audio." },
                    "window_title": { "type": "string", "description": "Optional window title hint for start_screen." },
                    "duration_ms": { "type": "integer", "minimum": 500, "maximum": 5000, "description": "Sampling duration in ms for mic_self_check (default 2000)." },
                    "source_id": { "type": "string" },
                    "timeline_entry_id": { "type": "string" },
                    "offset_ms": { "type": "integer", "minimum": 0 },
                    "label": { "type": "string" },
                    "category": { "type": "string", "enum": ["highlight", "decision", "action", "question"] },
                    "note": { "type": "string" },
                    "bookmark_id": { "type": "string" }
                },
                "required": ["action"],
                "additionalProperties": false
            }"#).expect("valid memoweave_capture_and_perception schema"),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_capture_and_perception,
            topics_classifier: topics_capture_and_perception,
            execute: exec_capture_and_perception,
        },
        ToolSpec {
            name: "memoweave_app_settings",
            description: "Read or update MemoWeave owner profile, ergonomics (shortcuts, post-meeting summaries; enabling launch_at_login requires approval), cross-session user memory profile, work briefings, semantic index rebuild, import retry, watched folder removal; or update retention days, analyze local folders for import, and add/scan watched folders (approval required).",
            input_schema: serde_json::from_str(r#"{
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "get_owner",
                            "set_owner",
                            "get_ergonomics",
                            "set_ergonomics",
                            "get_user_profile",
                            "update_user_profile",
                            "list_briefings",
                            "generate_briefing",
                            "get_retention",
                            "update_retention",
                            "rebuild_semantic_index",
                            "retry_import_item",
                            "analyze_folder_for_import",
                            "add_watched_folder",
                            "remove_watched_folder",
                            "scan_watched_folder"
                        ],
                        "description": "Application settings and utilities action."
                    },
                    "display_name": { "type": "string" },
                    "launch_at_login": { "type": "boolean" },
                    "shortcuts_enabled": { "type": "boolean" },
                    "quick_search_shortcut": { "type": "string" },
                    "toggle_perception_shortcut": { "type": "string" },
                    "post_meeting_summary_enabled": { "type": "boolean" },
                    "close_behavior": { "type": "string", "enum": ["ask", "minimize_to_tray", "exit"] },
                    "enabled": { "type": "boolean" },
                    "display_role": { "type": "string" },
                    "reporting_style": { "type": "string" },
                    "focus_projects": { "type": "array", "items": { "type": "string" } },
                    "domain_glossary": { "type": "array", "items": { "type": "string" } },
                    "custom_preferences": { "type": "string" },
                    "include_dismissed": { "type": "boolean" },
                    "briefing_kind": { "type": "string", "enum": ["daily", "weekly"] },
                    "audio_days": { "type": "integer", "minimum": 1, "maximum": 3650 },
                    "work_days": { "type": "integer", "minimum": 1, "maximum": 3650 },
                    "execution_days": { "type": "integer", "minimum": 1, "maximum": 3650 },
                    "diagnostic_days": { "type": "integer", "minimum": 1, "maximum": 3650 },
                    "batch_id": { "type": "string" },
                    "source": { "type": "object" },
                    "path": { "type": "string" },
                    "large_file_threshold_mb": { "type": "integer", "minimum": 1, "maximum": 102400 },
                    "auto_parse_new": { "type": "boolean" },
                    "folder_id": { "type": "string" }
                },
                "required": ["action"],
                "additionalProperties": false
            }"#).expect("valid memoweave_app_settings schema"),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_app_settings,
            topics_classifier: topics_app_settings,
            execute: exec_app_settings,
        },
        ToolSpec {
            name: "memoweave_agent_and_models",
            description: "Inspect agent selection, discovered external agents, LLM settings, usage telemetry, local token budgets, and Local MCP bridge status; scan external agents, update/reset local token budgets, or enable/disable the persistent Local MCP bridge (approval required).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "get_selection",
                            "list_agents",
                            "scan_agents",
                            "get_llm_settings",
                            "get_usage_telemetry",
                            "get_agent_budget",
                            "update_agent_budget",
                            "reset_agent_budget",
                            "get_local_mcp_status",
                            "set_local_mcp_enabled"
                        ],
                        "description": "Agent, model, telemetry, budget, and Local MCP action."
                    },
                    "days": { "type": "integer", "minimum": 1, "maximum": 365 },
                    "harness_id": { "type": "string", "enum": ["codex", "agy", "pi", "hermes"] },
                    "limit_tokens": { "type": "integer", "minimum": 1000 },
                    "unlimited": { "type": "boolean" },
                    "reset_period": { "type": "string", "enum": ["manual", "daily", "monthly"] },
                    "enabled": { "type": "boolean" }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_agent_and_models,
            topics_classifier: topics_agent_and_models,
            execute: exec_agent_and_models,
        },
        ToolSpec {
            name: "memoweave_phone_sync",
            description: "Inspect MemoWeave phone companion sync status or stop the LAN sync listener; start the LAN sync listener, generate a one-time pairing code, or grant a mobile capture lease (approval required).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "get_status",
                            "start_listener",
                            "stop_listener",
                            "create_pair_code",
                            "grant_capture"
                        ],
                        "description": "Phone sync management action."
                    },
                    "address": { "type": "string", "description": "Optional explicit LAN or loopback IPv4:port for start_listener (e.g. 192.168.1.10:37277 or 127.0.0.1:37277; do not use 0.0.0.0). When omitted, auto-detects the local LAN IPv4 on port 37277 with 127.0.0.1:37277 fallback." },
                    "device_id": { "type": "string", "description": "Paired device UUID for grant_capture." },
                    "minutes": { "type": "integer", "minimum": 1, "maximum": 1440 },
                    "persistent": { "type": "boolean" }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_phone_sync,
            topics_classifier: topics_phone_sync,
            execute: exec_phone_sync,
        },
    ]
}
