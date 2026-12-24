//! Perception Policy Engine: schedules (with cross-midnight & snooze),
//! app/window watchlist, hard-enforced sensitive-window denylist, Win32
//! window enumeration, SQLite persistence (`PCP/1`), and sandboxed keyframes.
use crate::profile::LocalProfile;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Datelike, Days, NaiveTime, TimeZone};
use memoweave_desktop::{
    EventKeyframeData, PerceptionPolicy, RunningWindowInfo, UiError, WindowWatchPreset, error,
};
use memoweave_domain::{EntityId, Epochs, RunId};
use memoweave_storage::{CommandSpec, Migration, ModuleWriter, ReadView, rusqlite};
use memoweave_sync::{
    mobile_hotwords::{MAX_MOBILE_HOTWORD_BYTES, MAX_MOBILE_HOTWORDS, MobileHotwordsMutation, MobileHotwordsSnapshotData},
    mobile_schedule::{MobileScheduleRule, MobileScheduleSnapshotData},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub const REDACTED_WINDOW_TITLE: &str = "[隐私窗口已屏蔽]";
pub const MAX_KEYFRAME_BYTES: usize = 4 * 1024 * 1024;
pub const KEYFRAME_MAX_WIDTH: u32 = 1280;
pub const VLM_THROTTLE_SECS: u64 = 15;
pub const VISION_ANALYSIS_MAX_TOKENS: u32 = 1024;

pub const VISION_ANALYSIS_PROMPT: &str = "你是严谨的中文视觉记录助手。仅根据图片中真实可见的内容，用3至5条完整、简洁的中文纯文本要点或短句描述画面（禁止使用 ## 标题、** 加粗等 Markdown 语法，也不要留未写完的半句）：\
1. 页面主题与标题（如有）；\
2. 图表、表格、数字、百分比与关键指标（逐项如实抄录，不得估算或补造）；\
3. 流程图/架构图中的节点、颜色、箭头方向与关系；\
4. 嵌入图片或示意图中的明确视觉要素。\
禁止臆测未在画面中出现的信息，禁止编造人名、日期或结论；若画面无实质内容请直接回复「无明显视觉要点」。";

/// Hard-enforced sensitive-window process denylist (checked BEFORE watchlist; cannot be bypassed).
pub const HARD_DENIED_PROCESSES: &[&str] = &[
    "memoweave-desktop.exe",
    "1password.exe",
    "bitwarden.exe",
    "keepass.exe",
    "keepassxc.exe",
    "dashlane.exe",
    "enpass.exe",
    "lastpass.exe",
    "roboform.exe",
    "lockapp.exe",
    "logonui.exe",
    "credentialuibroker.exe",
    "consent.exe",
];

/// Hard-enforced sensitive-window title keywords (case-insensitive; checked BEFORE watchlist).
pub const HARD_DENIED_TITLE_KEYWORDS: &[&str] = &[
    "inprivate",
    "incognito",
    "无痕",
    "隐私窗口",
    "private browsing",
    "password",
    "密码管理",
    "网上银行",
    "支付宝付款",
    "微信支付",
];

pub fn migration() -> Migration {
    Migration {
        owner: "PCP",
        version: 1,
        tables: &["pcp_policy", "pcp_event_visuals", "pcp_watcher_meta"],
        sql: "CREATE TABLE IF NOT EXISTS pcp_policy(id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL, payload_json TEXT NOT NULL, updated_ms INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS pcp_event_visuals(event_id TEXT PRIMARY KEY, keyframe_rel TEXT, visual_summary TEXT, visual_model TEXT, visual_status TEXT NOT NULL, window_label TEXT, updated_ms INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS pcp_visuals_status_idx ON pcp_event_visuals(visual_status, updated_ms);
        CREATE TABLE IF NOT EXISTS pcp_watcher_meta(meta_key TEXT PRIMARY KEY, meta_value TEXT NOT NULL, updated_ms INTEGER NOT NULL);",
    }
}

pub fn window_watch_presets() -> Vec<WindowWatchPreset> {
    let mk = |id: &str, label: &str, cat: &str, procs: &[&str], img: bool| WindowWatchPreset {
        id: id.into(),
        label: label.into(),
        category: cat.into(),
        process_names: procs.iter().map(|s| (*s).into()).collect(),
        capture_text: true,
        capture_images: img,
    };
    vec![
        mk("word", "Word", "办公文档", &["WINWORD.EXE"], true),
        mk("powerpoint", "PowerPoint", "演示文稿", &["POWERPNT.EXE"], true),
        mk("excel", "Excel", "电子表格", &["EXCEL.EXE"], true),
        mk("wps_writer", "WPS 文字", "办公文档", &["wps.exe", "wpsoffice.exe"], true),
        mk("wps_presentation", "WPS 演示", "演示文稿", &["wpp.exe", "wpsoffice.exe"], true),
        mk("wps_spreadsheet", "WPS 表格", "电子表格", &["et.exe", "wpsoffice.exe"], true),
        mk("notepad", "记事本", "文本编辑", &["notepad.exe"], false),
        mk("vscode", "VS Code", "开发工具", &["Code.exe"], false),
        mk("edge", "Edge", "浏览器", &["msedge.exe"], true),
        mk("chrome", "Chrome", "浏览器", &["chrome.exe"], true),
        mk("feishu", "飞书", "协作沟通", &["Feishu.exe", "Lark.exe"], true),
        mk("dingtalk", "钉钉", "协作沟通", &["DingTalk.exe"], true),
        mk("wxwork", "企业微信", "协作沟通", &["WXWork.exe"], true),
        mk("notion", "Notion", "知识笔记", &["Notion.exe"], true),
        mk("obsidian", "Obsidian", "知识笔记", &["Obsidian.exe"], false),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerceptionChannel {
    Audio,
    Screen,
}

impl PerceptionChannel {
    pub fn matches_scope(self, scope: &str) -> bool {
        match (self, scope) {
            (_, "both") => true,
            (Self::Audio, "audio") => true,
            (Self::Screen, "screen") => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleEvaluation {
    pub active: bool,
    pub reason: &'static str,
    pub next_transition_ms: Option<i64>,
    pub active_rule_label: Option<String>,
}

pub fn parse_hm(value: &str) -> Option<NaiveTime> {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return None;
    }
    let h: u32 = value[0..2].parse().ok()?;
    let m: u32 = value[3..5].parse().ok()?;
    NaiveTime::from_hms_opt(h, m, 0)
}

fn resolve_local_ms<Tz: TimeZone>(
    tz: &Tz,
    date: chrono::NaiveDate,
    time: NaiveTime,
) -> Option<i64> {
    let naive = date.and_time(time);
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| tz.from_local_datetime(&(naive + chrono::Duration::hours(1))).earliest())
        .map(|dt| dt.to_utc().timestamp_millis())
}

pub fn next_local_midnight_ms<Tz: TimeZone>(local_now: DateTime<Tz>) -> i64 {
    let tz = local_now.timezone();
    let tomorrow = local_now
        .date_naive()
        .checked_add_days(Days::new(1))
        .unwrap_or_else(|| local_now.date_naive());
    resolve_local_ms(&tz, tomorrow, NaiveTime::MIN)
        .unwrap_or_else(|| local_now.to_utc().timestamp_millis() + 86_400_000)
}

/// Pure schedule evaluator supporting snooze, scope filtering, overlapping rules,
/// cross-midnight intervals (including Sun->Mon wrap), and DST/local offset transitions.
pub fn evaluate_schedule<Tz: TimeZone>(
    policy: &PerceptionPolicy,
    local_now: DateTime<Tz>,
    channel: PerceptionChannel,
) -> ScheduleEvaluation {
    let now_ms = local_now.to_utc().timestamp_millis();
    if let Some(until) = policy.snooze_until_ms
        && now_ms < until
    {
        return ScheduleEvaluation {
            active: false,
            reason: "snoozed",
            next_transition_ms: Some(until),
            active_rule_label: None,
        };
    }
    if !policy.schedule_enabled {
        return ScheduleEvaluation {
            active: true,
            reason: "schedule_disabled",
            next_transition_ms: None,
            active_rule_label: None,
        };
    }
    let tz = local_now.timezone();
    let today = local_now.date_naive();
    let mut raw: Vec<(i64, i64, String)> = Vec::new();
    for rule in &policy.schedules {
        if !rule.enabled || !channel.matches_scope(&rule.scope) {
            continue;
        }
        let (Some(start_t), Some(end_t)) = (parse_hm(&rule.start_hm), parse_hm(&rule.end_hm))
        else {
            continue;
        };
        let wraps = start_t >= end_t;
        for offset_days in -1i64..=8i64 {
            let Some(day) = (if offset_days < 0 {
                today.checked_sub_days(Days::new((-offset_days) as u64))
            } else {
                today.checked_add_days(Days::new(offset_days as u64))
            }) else {
                continue;
            };
            let iso_day = day.weekday().number_from_monday() as u8;
            if !rule.days_of_week.contains(&iso_day) {
                continue;
            }
            let Some(start_ms) = resolve_local_ms(&tz, day, start_t) else {
                continue;
            };
            let end_day = if wraps {
                let Some(next) = day.checked_add_days(Days::new(1)) else {
                    continue;
                };
                next
            } else {
                day
            };
            let Some(end_ms) = resolve_local_ms(&tz, end_day, end_t) else {
                continue;
            };
            if end_ms > start_ms {
                raw.push((start_ms, end_ms, rule.label.clone()));
            }
        }
    }
    if raw.is_empty() {
        return ScheduleEvaluation {
            active: false,
            reason: "no_enabled_rules",
            next_transition_ms: None,
            active_rule_label: None,
        };
    }
    raw.sort_by_key(|(s, e, _)| (*s, *e));
    let mut merged: Vec<(i64, i64, String)> = Vec::new();
    for (s, e, label) in raw {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            if e > last.1 {
                last.1 = e;
            }
        } else {
            merged.push((s, e, label));
        }
    }
    for &(s, e, ref label) in &merged {
        if now_ms >= s && now_ms < e {
            return ScheduleEvaluation {
                active: true,
                reason: "in_schedule",
                next_transition_ms: Some(e),
                active_rule_label: Some(label.clone()),
            };
        }
    }
    let next = merged.iter().find(|(s, _, _)| *s > now_ms).map(|(s, _, _)| *s);
    ScheduleEvaluation {
        active: false,
        reason: "outside_schedule",
        next_transition_ms: next,
        active_rule_label: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowMatch {
    pub rule_id: String,
    pub rule_label: String,
    pub capture_text: bool,
    pub capture_images: bool,
    pub auto_project_id: Option<String>,
}

pub fn normalize_exe_basename(value: &str) -> String {
    let trimmed = value.trim();
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase()
}

pub fn is_window_hard_denied(process_name: &str, title: &str) -> bool {
    let proc_norm = normalize_exe_basename(process_name);
    if !proc_norm.is_empty() && HARD_DENIED_PROCESSES.iter().any(|p| *p == proc_norm) {
        return true;
    }
    let title_lower = title.to_lowercase();
    HARD_DENIED_TITLE_KEYWORDS
        .iter()
        .any(|kw| title_lower.contains(&kw.to_lowercase()))
}

pub fn is_window_denied(policy: &PerceptionPolicy, process_name: &str, title: &str) -> bool {
    if is_window_hard_denied(process_name, title) {
        return true;
    }
    let proc_norm = normalize_exe_basename(process_name);
    if !proc_norm.is_empty()
        && policy
            .denied_process_names
            .iter()
            .any(|p| normalize_exe_basename(p) == proc_norm)
    {
        return true;
    }
    let title_lower = title.to_lowercase();
    policy.denied_title_keywords.iter().any(|kw| {
        let k = kw.trim().to_lowercase();
        !k.is_empty() && title_lower.contains(&k)
    })
}

pub fn match_window_rule(
    policy: &PerceptionPolicy,
    process_name: &str,
    title: &str,
) -> Option<WindowMatch> {
    if is_window_denied(policy, process_name, title) || !policy.watchlist_enabled {
        return None;
    }
    let proc_norm = normalize_exe_basename(process_name);
    let title_lower = title.to_lowercase();
    for rule in &policy.watchlist {
        if !rule.enabled || (!rule.capture_text && !rule.capture_images) {
            continue;
        }
        let proc_ok = rule.process_names.is_empty()
            || (!proc_norm.is_empty()
                && rule
                    .process_names
                    .iter()
                    .any(|p| normalize_exe_basename(p) == proc_norm));
        if !proc_ok {
            continue;
        }
        let include_ok = rule.title_include.is_empty()
            || rule.title_include.iter().any(|kw| {
                let k = kw.trim().to_lowercase();
                !k.is_empty() && title_lower.contains(&k)
            });
        if !include_ok {
            continue;
        }
        let excluded = rule.title_exclude.iter().any(|kw| {
            let k = kw.trim().to_lowercase();
            !k.is_empty() && title_lower.contains(&k)
        });
        if excluded {
            continue;
        }
        return Some(WindowMatch {
            rule_id: rule.id.clone(),
            rule_label: rule.label.clone(),
            capture_text: rule.capture_text,
            capture_images: rule.capture_images,
            auto_project_id: rule.auto_project_id.clone(),
        });
    }
    if policy.watchlist_mode == "all_except_denied" && !proc_norm.is_empty() {
        return Some(WindowMatch {
            rule_id: "all_except_denied".into(),
            rule_label: "全部非屏蔽窗口".into(),
            capture_text: true,
            capture_images: policy.image_vision_enabled,
            auto_project_id: None,
        });
    }
    None
}

fn bad_policy(msg: &str) -> UiError {
    error("invalid_perception_policy", msg)
}

fn clean_strings(items: Vec<String>, max_len: usize, max_items: usize, lower_exe: bool) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in items {
        let s = if lower_exe {
            normalize_exe_basename(&raw)
        } else {
            raw.trim().to_owned()
        };
        if s.is_empty() || s.len() > max_len {
            continue;
        }
        let key = s.to_lowercase();
        if seen.insert(key) {
            out.push(s);
            if out.len() >= max_items {
                break;
            }
        }
    }
    out
}

pub fn validate_and_normalize_policy(policy: &mut PerceptionPolicy) -> Result<(), UiError> {
    if policy.schedules.len() > 64 {
        return Err(bad_policy("时间表规则最多支持 64 条。"));
    }
    if policy.watchlist.len() > 128 {
        return Err(bad_policy("窗口监控规则最多支持 128 条。"));
    }
    if !matches!(policy.watchlist_mode.as_str(), "watchlist_only" | "all_except_denied") {
        return Err(bad_policy("无效的窗口监控模式。"));
    }
    if !(1..=3650).contains(&policy.auto_archive_after_days) {
        return Err(bad_policy("自动归档天数必须在 1 到 3650 之间。"));
    }
    if policy.snooze_until_ms.is_some_and(|ts| ts < 0) {
        return Err(bad_policy("暂停截止时间无效。"));
    }
    let mut sched_ids = BTreeSet::new();
    for rule in &mut policy.schedules {
        rule.id = rule.id.trim().to_owned();
        if rule.id.is_empty() {
            rule.id = format!("sched-{}", RunId::new());
        }
        if rule.id.len() > 128 || !sched_ids.insert(rule.id.clone()) {
            return Err(bad_policy("时间表规则 ID 无效或重复。"));
        }
        rule.label = rule.label.trim().to_owned();
        if rule.label.is_empty() || rule.label.len() > 128 {
            return Err(bad_policy("时间表规则名称不能为空且不超过 128 字符。"));
        }
        if rule.days_of_week.is_empty() || rule.days_of_week.iter().any(|d| !(1..=7).contains(d)) {
            return Err(bad_policy("时间表星期范围必须为 1（周一）至 7（周日）。"));
        }
        let uniq: BTreeSet<u8> = rule.days_of_week.iter().copied().collect();
        rule.days_of_week = uniq.into_iter().collect();
        if parse_hm(&rule.start_hm).is_none() || parse_hm(&rule.end_hm).is_none() {
            return Err(bad_policy("时间格式必须为 HH:mm（例如 09:00）。"));
        }
        if !matches!(rule.scope.as_str(), "both" | "audio" | "screen") {
            return Err(bad_policy("时间表作用域必须为 both、audio 或 screen。"));
        }
    }
    let mut rule_ids = BTreeSet::new();
    for rule in &mut policy.watchlist {
        rule.id = rule.id.trim().to_owned();
        if rule.id.is_empty() {
            rule.id = format!("watch-{}", RunId::new());
        }
        if rule.id.len() > 128 || !rule_ids.insert(rule.id.clone()) {
            return Err(bad_policy("窗口规则 ID 无效或重复。"));
        }
        rule.label = rule.label.trim().to_owned();
        if rule.label.is_empty() || rule.label.len() > 128 {
            return Err(bad_policy("窗口规则名称不能为空且不超过 128 字符。"));
        }
        rule.process_names = clean_strings(std::mem::take(&mut rule.process_names), 128, 32, true);
        rule.title_include = clean_strings(std::mem::take(&mut rule.title_include), 128, 32, false);
        rule.title_exclude = clean_strings(std::mem::take(&mut rule.title_exclude), 128, 32, false);
        rule.auto_project_id = rule
            .auto_project_id
            .take()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s.len() <= 256);
    }
    policy.denied_process_names =
        clean_strings(std::mem::take(&mut policy.denied_process_names), 128, 256, true);
    policy.denied_title_keywords =
        clean_strings(std::mem::take(&mut policy.denied_title_keywords), 128, 256, false);
    if policy.meeting_apps.len() > 32 {
        return Err(bad_policy("会议应用列表最多支持 32 项。"));
    }
    policy.meeting_apps = clean_strings(std::mem::take(&mut policy.meeting_apps), 128, 32, true);
    let sens = policy.audio_sensitivity.trim().to_ascii_lowercase();
    policy.audio_sensitivity = if sens.is_empty() {
        memoweave_desktop::default_audio_sensitivity()
    } else {
        sens
    };
    if !matches!(
        policy.audio_sensitivity.as_str(),
        "quiet_study" | "balanced" | "noisy_office"
    ) {
        return Err(bad_policy(
            "无效的音频灵敏度预设，仅支持 quiet_study、balanced 或 noisy_office。",
        ));
    }
    let raw_hw: Vec<String> = std::mem::take(&mut policy.hotwords)
        .into_iter()
        .filter(|s| !s.chars().any(char::is_control))
        .collect();
    policy.hotwords = clean_strings(raw_hw, MAX_MOBILE_HOTWORD_BYTES, MAX_MOBILE_HOTWORDS, false);
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundWindow {
    pub hwnd: u64,
    pub pid: u32,
    pub process_name: String,
    pub title: String,
    pub is_self: bool,
}

#[cfg(windows)]
fn process_basename_for_pid(pid: u32) -> Option<String> {
    use windows::{
        Win32::{
            Foundation::CloseHandle,
            System::Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        core::PWSTR,
    };
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    }
    .is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let base = full.rsplit(['\\', '/']).next().unwrap_or(&full).trim();
    (!base.is_empty()).then(|| base.to_owned())
}

#[cfg(windows)]
fn window_title_safe(hwnd: windows::Win32::Foundation::HWND, pid: u32) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    // Never send WM_GETTEXT into our own process to avoid UI-thread deadlock.
    if pid == std::process::id() {
        return REDACTED_WINDOW_TITLE.into();
    }
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if n <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..n as usize]).trim().to_owned()
    }
}

/// Returns true for phantom Windows shell/overlay/IME host windows that should not clutter the watchlist picker.
pub fn is_phantom_shell_window(process_name: &str, title: &str) -> bool {
    let proc_lc = process_name.trim().to_ascii_lowercase();
    let title_lc = title.trim().to_ascii_lowercase();
    if title_lc.is_empty() || proc_lc.is_empty() {
        return true;
    }
    const PHANTOM_PROCS: &[&str] = &[
        "nvidia overlay.exe",
        "nvsphelper64.exe",
        "textinputhost.exe",
        "searchhost.exe",
        "startmenuexperiencehost.exe",
        "shellexperiencehost.exe",
        "widgetboard.exe",
        "widgets.exe",
        "runtimebroker.exe",
        "ctfmon.exe",
        "gamebar.exe",
        "gamebarftserver.exe",
    ];
    const PHANTOM_TITLES: &[&str] = &[
        "dummylayeredwnd",
        "program manager",
        "default ime",
        "msctfime ui",
        "windows input experience",
        "windows 输入体验",
        "microsoft text input application",
        "nvidia geforce overlay",
        "nvidia geforce overlay dt",
        "desktopwindowxamlsource",
        "popuphost",
        "coreinput",
    ];
    PHANTOM_PROCS.contains(&proc_lc.as_str())
        || PHANTOM_TITLES.contains(&title_lc.as_str())
        || title_lc.starts_with("dummylayeredwnd")
}

#[cfg(windows)]
pub fn list_running_windows(policy: &PerceptionPolicy) -> Vec<RunningWindowInfo> {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, RECT},
            Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            UI::WindowsAndMessaging::{
                EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
                IsWindowVisible, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
            },
        },
        core::BOOL,
    };
    struct Ctx {
        raw: Vec<(u32, String, String)>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        if ctx.raw.len() >= 256 || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return BOOL(1);
        }
        let mut cloaked: u32 = 0;
        let cloaked_ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            )
        }
        .is_ok();
        if cloaked_ok && cloaked != 0 {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
            && (rect.right - rect.left <= 1 || rect.bottom - rect.top <= 1)
        {
            return BOOL(1);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return BOOL(1);
        }
        let self_pid = std::process::id();
        let title = window_title_safe(hwnd, pid);
        if title.is_empty() {
            return BOOL(1);
        }
        let proc_name = if pid == self_pid {
            "memoweave-desktop.exe".into()
        } else {
            process_basename_for_pid(pid).unwrap_or_default()
        };
        if proc_name.is_empty() || is_phantom_shell_window(&proc_name, &title) {
            return BOOL(1);
        }
        ctx.raw.push((pid, proc_name, title));
        BOOL(1)
    }
    let mut ctx = Ctx { raw: Vec::new() };
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize)) };
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (pid, process_name, title) in ctx.raw {
        let is_denied = is_window_denied(policy, &process_name, &title);
        let safe_title = if is_denied {
            REDACTED_WINDOW_TITLE.to_owned()
        } else {
            title
        };
        let key = (process_name.to_ascii_lowercase(), safe_title.clone());
        if seen.insert(key) {
            out.push(RunningWindowInfo {
                process_name,
                title: safe_title,
                pid,
                is_denied,
            });
        }
    }
    out.sort_by(|a, b| {
        a.process_name
            .to_ascii_lowercase()
            .cmp(&b.process_name.to_ascii_lowercase())
            .then_with(|| a.title.cmp(&b.title))
    });
    out
}

#[cfg(windows)]
pub fn foreground_window() -> Option<ForegroundWindow> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let is_self = pid == std::process::id();
    let process_name = if is_self {
        "memoweave-desktop.exe".into()
    } else {
        process_basename_for_pid(pid)?
    };
    let title = window_title_safe(hwnd, pid);
    Some(ForegroundWindow {
        hwnd: hwnd.0 as usize as u64,
        pid,
        process_name,
        title,
        is_self,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventVisualRecord {
    pub event_id: String,
    pub keyframe_rel: Option<String>,
    pub visual_summary: Option<String>,
    pub visual_model: Option<String>,
    pub visual_status: String,
    pub window_label: Option<String>,
    pub updated_ms: i64,
}

fn pcp_err() -> UiError {
    error("perception_storage_error", "感知策略或视觉记录存储失败，请稍后重试。")
}

fn keyframe_err() -> UiError {
    error("keyframe_unavailable", "关键帧图片不可用或已失效。")
}

/// Strictly validates a relative keyframe filename inside `keyframes_root`:
/// no path separators, no `..`, no NUL, no symlinks, canonicalized prefix check,
/// size `<= 4 MiB`, and verified PNG/JPEG magic bytes.
pub fn validate_and_resolve_keyframe_path(
    keyframes_root: &Path,
    rel_name: &str,
) -> Result<(PathBuf, &'static str, u64), UiError> {
    if rel_name.is_empty()
        || rel_name.len() > 160
        || rel_name.contains(['/', '\\', '\0'])
        || rel_name.contains("..")
        || rel_name == "."
        || !rel_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(keyframe_err());
    }
    let root_meta = std::fs::symlink_metadata(keyframes_root).map_err(|_| keyframe_err())?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(keyframe_err());
    }
    let canon_root = keyframes_root.canonicalize().map_err(|_| keyframe_err())?;
    let candidate = canon_root.join(rel_name);
    let file_meta = std::fs::symlink_metadata(&candidate).map_err(|_| keyframe_err())?;
    if file_meta.file_type().is_symlink() || !file_meta.is_file() {
        return Err(keyframe_err());
    }
    let size = file_meta.len();
    if size == 0 || size > MAX_KEYFRAME_BYTES as u64 {
        return Err(keyframe_err());
    }
    let canon_file = candidate.canonicalize().map_err(|_| keyframe_err())?;
    if !canon_file.starts_with(&canon_root) || canon_file.parent() != Some(canon_root.as_path()) {
        return Err(keyframe_err());
    }
    let mut head = [0u8; 8];
    use std::io::Read;
    let mut f = std::fs::File::open(&canon_file).map_err(|_| keyframe_err())?;
    let n = f.read(&mut head).map_err(|_| keyframe_err())?;
    let mime = if n >= 8 && head == *b"\x89PNG\r\n\x1a\n" {
        "image/png"
    } else if n >= 3 && head[0] == 0xFF && head[1] == 0xD8 && head[2] == 0xFF {
        "image/jpeg"
    } else {
        return Err(keyframe_err());
    };
    Ok((canon_file, mime, size))
}

pub(crate) struct PerceptionStore {
    writer: ModuleWriter,
    reader: ReadView,
    profile: Arc<LocalProfile>,
    cached: Mutex<PerceptionPolicy>,
}

fn input_hash(value: &impl serde::Serialize) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(value).unwrap_or_default()))
}

impl PerceptionStore {
    pub fn new(profile: Arc<LocalProfile>) -> Result<Arc<Self>, UiError> {
        let storage = profile.storage();
        let writer = storage.module_writer("PCP").map_err(|_| pcp_err())?;
        let reader = storage.read_view();
        let initial = Self::read_policy_from(&reader).unwrap_or_default();
        Ok(Arc::new(Self {
            writer,
            reader,
            profile,
            cached: Mutex::new(initial),
        }))
    }

    fn read_policy_from(reader: &ReadView) -> Option<PerceptionPolicy> {
        reader
            .query(|db| {
                Ok(db
                    .query_row(
                        "SELECT revision, payload_json, updated_ms FROM pcp_policy WHERE id = 1",
                        [],
                        |row| {
                            Ok((
                                row.get::<_, i64>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, i64>(2)?,
                            ))
                        },
                    )
                    .ok())
            })
            .ok()
            .flatten()
            .and_then(|(rev, json_str, updated_ms)| {
                let mut p: PerceptionPolicy = serde_json::from_str(&json_str).ok()?;
                p.revision = rev.max(0) as u64;
                p.updated_at_ms = updated_ms;
                Some(p)
            })
    }

    fn epochs(&self) -> Epochs {
        self.profile
            .policy()
            .cache_stamp()
            .map(|s| s.epochs)
            .unwrap_or(Epochs { policy: 1, deletion: 1 })
    }

    fn commit<T: serde::Serialize>(
        &self,
        op: &str,
        payload: &T,
        apply: impl FnOnce(&memoweave_storage::TxContext<'_>) -> memoweave_storage::Result<serde_json::Value>,
    ) -> Result<(), UiError> {
        let spec = CommandSpec {
            idempotency_key: format!("pcp:{op}:{}", RunId::new()),
            input_hash: input_hash(payload),
            epochs: self.epochs(),
            compare_and_swap: vec![],
        };
        self.writer
            .command(&spec, || Ok(()), apply)
            .map_err(|_| pcp_err())?;
        Ok(())
    }

    pub fn policy(&self) -> PerceptionPolicy {
        self.cached.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn save_policy(
        &self,
        expected_revision: Option<u64>,
        mut next: PerceptionPolicy,
    ) -> Result<PerceptionPolicy, UiError> {
        validate_and_normalize_policy(&mut next)?;
        let mut guard = self.cached.lock().map_err(|_| pcp_err())?;
        if let Some(exp) = expected_revision
            && guard.revision != exp
        {
            return Err(error("settings_changed", "感知策略版本已变化，请刷新后重试。"));
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let hw_changed = next.hotwords != guard.hotwords
            || next.hotword_correction_enabled != guard.hotword_correction_enabled
            || next.hotword_use_kb_names != guard.hotword_use_kb_names
            || next.hotword_fuzzy_pinyin != guard.hotword_fuzzy_pinyin;
        if hw_changed {
            next.hotwords_revision = guard
                .hotwords_revision
                .max(next.hotwords_revision)
                .saturating_add(1);
            next.hotwords_updated_at_ms = now_ms;
        } else {
            next.hotwords_revision = guard.hotwords_revision;
            next.hotwords_updated_at_ms = guard.hotwords_updated_at_ms;
        }
        next.revision = guard.revision.saturating_add(1);
        next.updated_at_ms = now_ms;
        let payload_json = serde_json::to_string(&next).map_err(|_| pcp_err())?;
        let rev = next.revision as i64;
        self.commit("save_policy", &(rev, &payload_json), |tx| {
            tx.execute(
                "INSERT INTO pcp_policy(id, revision, payload_json, updated_ms) VALUES(1, ?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET revision=excluded.revision, payload_json=excluded.payload_json, updated_ms=excluded.updated_ms",
                rusqlite::params![rev, payload_json, now_ms],
            )?;
            Ok(serde_json::json!({"revision": rev}))
        })?;
        *guard = next.clone();
        Ok(next)
    }

    pub fn snooze_today(&self) -> Result<PerceptionPolicy, UiError> {
        let mut p = self.policy();
        let rev = p.revision;
        p.snooze_until_ms = Some(next_local_midnight_ms(chrono::Local::now()));
        self.save_policy(Some(rev), p)
    }

    pub fn clear_snooze(&self) -> Result<PerceptionPolicy, UiError> {
        let mut p = self.policy();
        let rev = p.revision;
        p.snooze_until_ms = None;
        self.save_policy(Some(rev), p)
    }

    pub fn mobile_schedule_snapshot(&self) -> MobileScheduleSnapshotData {
        let p = self.policy();
        let schedules = p
            .schedules
            .into_iter()
            .filter(|r| matches!(r.scope.as_str(), "audio" | "both"))
            .map(|r| MobileScheduleRule {
                id: r.id,
                label: r.label,
                enabled: r.enabled,
                days_of_week: r.days_of_week,
                start_hm: r.start_hm,
                end_hm: r.end_hm,
                scope: r.scope,
            })
            .collect();
        MobileScheduleSnapshotData {
            schedule_enabled: p.schedule_enabled,
            snooze_until_ms: p.snooze_until_ms,
            schedules,
            revision: p.revision,
            updated_at_ms: p.updated_at_ms,
        }
    }

    pub fn hotwords(&self) -> Vec<String> {
        self.policy().hotwords
    }

    pub fn add_hotword_entry(&self, entry: &str) -> Result<PerceptionPolicy, UiError> {
        let clean = entry.trim();
        if clean.is_empty()
            || clean.len() > MAX_MOBILE_HOTWORD_BYTES
            || clean.chars().any(char::is_control)
        {
            return Err(bad_policy("热词词条无效。"));
        }
        let mut p = self.policy();
        let rev = p.revision;
        if !p.hotwords.iter().any(|w| w.eq_ignore_ascii_case(clean)) {
            if p.hotwords.len() >= MAX_MOBILE_HOTWORDS {
                return Err(bad_policy("热词词典已达到上限（512 条）。"));
            }
            p.hotwords.push(clean.to_owned());
        }
        self.save_policy(Some(rev), p)
    }

    pub fn mobile_hotwords_snapshot(&self, kb_term_count: u32) -> MobileHotwordsSnapshotData {
        let p = self.policy();
        MobileHotwordsSnapshotData {
            hotword_correction_enabled: p.hotword_correction_enabled,
            hotword_use_kb_names: p.hotword_use_kb_names,
            hotword_fuzzy_pinyin: p.hotword_fuzzy_pinyin,
            hotwords: p.hotwords,
            kb_term_count,
            revision: p.hotwords_revision,
            updated_at_ms: if p.hotwords_updated_at_ms > 0 {
                p.hotwords_updated_at_ms
            } else {
                p.updated_at_ms.max(0)
            },
        }
    }

    pub fn apply_mobile_hotwords_mutation(
        &self,
        mutation: &MobileHotwordsMutation,
        kb_term_count: u32,
    ) -> Result<MobileHotwordsSnapshotData, UiError> {
        let mut p = self.policy();
        let rev = p.revision;
        p.hotword_correction_enabled = mutation.hotword_correction_enabled;
        p.hotword_use_kb_names = mutation.hotword_use_kb_names;
        p.hotword_fuzzy_pinyin = mutation.hotword_fuzzy_pinyin;
        p.hotwords = mutation.hotwords.clone();
        let saved = self.save_policy(Some(rev), p)?;
        let updated_at_ms = saved
            .hotwords_updated_at_ms
            .max(mutation.client_updated_at_ms)
            .max(0);
        Ok(MobileHotwordsSnapshotData {
            hotword_correction_enabled: saved.hotword_correction_enabled,
            hotword_use_kb_names: saved.hotword_use_kb_names,
            hotword_fuzzy_pinyin: saved.hotword_fuzzy_pinyin,
            hotwords: saved.hotwords,
            kb_term_count,
            revision: saved.hotwords_revision,
            updated_at_ms,
        })
    }

    pub fn keyframes_dir(&self) -> PathBuf {
        self.profile.directory().join("artifacts").join("keyframes")
    }

    pub fn save_keyframe_png(&self, event_id: EntityId, png_bytes: &[u8]) -> Result<String, UiError> {
        let (resized, _, _) =
            memoweave_capture_screen_windows::visual_utils::downsample_png_if_needed(
                png_bytes,
                KEYFRAME_MAX_WIDTH,
            )
            .map_err(|_| keyframe_err())?;
        if resized.len() > MAX_KEYFRAME_BYTES {
            return Err(keyframe_err());
        }
        let dir = self.keyframes_dir();
        std::fs::create_dir_all(&dir).map_err(|_| keyframe_err())?;
        let rel = format!("{event_id}.png");
        let tmp = dir.join(format!("{event_id}.png.tmp"));
        let dst = dir.join(&rel);
        std::fs::write(&tmp, &resized).map_err(|_| keyframe_err())?;
        std::fs::rename(&tmp, &dst).map_err(|_| {
            let _ = std::fs::remove_file(&tmp);
            keyframe_err()
        })?;
        Ok(rel)
    }

    pub fn resolve_event_keyframe(&self, event_id: EntityId) -> Result<(PathBuf, &'static str, u64, EventVisualRecord), UiError> {
        let rec = self.get_event_visual(&event_id.to_string())?.ok_or_else(keyframe_err)?;
        let rel = rec.keyframe_rel.as_deref().ok_or_else(keyframe_err)?;
        let (path, mime, bytes) = validate_and_resolve_keyframe_path(&self.keyframes_dir(), rel)?;
        Ok((path, mime, bytes, rec))
    }

    pub fn read_event_keyframe(&self, event_id: EntityId) -> Result<EventKeyframeData, UiError> {
        let (path, mime, bytes, _) = self.resolve_event_keyframe(event_id)?;
        let raw = std::fs::read(&path).map_err(|_| keyframe_err())?;
        if raw.len() > MAX_KEYFRAME_BYTES {
            return Err(keyframe_err());
        }
        Ok(EventKeyframeData {
            event_id,
            mime_type: mime.into(),
            data_url: format!("data:{mime};base64,{}", STANDARD.encode(raw)),
            bytes,
        })
    }

    pub fn upsert_event_visual(&self, rec: &EventVisualRecord) -> Result<(), UiError> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        self.commit("upsert_visual", &(&rec.event_id, &rec.visual_status, now_ms), |tx| {
            tx.execute(
                "INSERT INTO pcp_event_visuals(event_id, keyframe_rel, visual_summary, visual_model, visual_status, window_label, updated_ms)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(event_id) DO UPDATE SET keyframe_rel=COALESCE(excluded.keyframe_rel, pcp_event_visuals.keyframe_rel), visual_summary=excluded.visual_summary, visual_model=excluded.visual_model, visual_status=excluded.visual_status, window_label=COALESCE(excluded.window_label, pcp_event_visuals.window_label), updated_ms=excluded.updated_ms",
                rusqlite::params![
                    rec.event_id,
                    rec.keyframe_rel,
                    rec.visual_summary,
                    rec.visual_model,
                    rec.visual_status,
                    rec.window_label,
                    now_ms,
                ],
            )?;
            Ok(serde_json::json!({"event_id": rec.event_id}))
        })
    }

    pub fn get_event_visual(&self, event_id: &str) -> Result<Option<EventVisualRecord>, UiError> {
        self.reader
            .query(|db| {
                Ok(db
                    .query_row(
                        "SELECT event_id, keyframe_rel, visual_summary, visual_model, visual_status, window_label, updated_ms FROM pcp_event_visuals WHERE event_id = ?1",
                        rusqlite::params![event_id],
                        |row| {
                            Ok(EventVisualRecord {
                                event_id: row.get(0)?,
                                keyframe_rel: row.get(1)?,
                                visual_summary: row.get(2)?,
                                visual_model: row.get(3)?,
                                visual_status: row.get(4)?,
                                window_label: row.get(5)?,
                                updated_ms: row.get(6)?,
                            })
                        },
                    )
                    .ok())
            })
            .map_err(|_| pcp_err())
    }

    pub fn list_event_visuals(&self) -> Result<BTreeMap<String, EventVisualRecord>, UiError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT event_id, keyframe_rel, visual_summary, visual_model, visual_status, window_label, updated_ms FROM pcp_event_visuals",
                    [],
                    |row| {
                        Ok(EventVisualRecord {
                            event_id: row.get(0)?,
                            keyframe_rel: row.get(1)?,
                            visual_summary: row.get(2)?,
                            visual_model: row.get(3)?,
                            visual_status: row.get(4)?,
                            window_label: row.get(5)?,
                            updated_ms: row.get(6)?,
                        })
                    },
                )
            })
            .map_err(|_| pcp_err())?;
        Ok(rows.into_iter().map(|r| (r.event_id.clone(), r)).collect())
    }

    pub fn delete_event_visual(&self, event_id: &str) {
        if let Ok(Some(rec)) = self.get_event_visual(event_id)
            && let Some(rel) = rec.keyframe_rel.as_deref()
            && let Ok((path, _, _)) = validate_and_resolve_keyframe_path(&self.keyframes_dir(), rel)
        {
            let _ = std::fs::remove_file(path);
        }
        let _ = self.commit("delete_visual", &event_id, |tx| {
            tx.execute(
                "DELETE FROM pcp_event_visuals WHERE event_id = ?1",
                rusqlite::params![event_id],
            )?;
            Ok(serde_json::json!({"deleted": event_id}))
        });
    }
}
