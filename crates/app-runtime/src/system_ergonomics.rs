//! Track 12: Windows autostart (HKCU Run Win32 FFI), shortcut validation,
//! persisted ergonomics settings, and zero-API post-meeting summary cards.
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{KbStore, now_ms},
};
use memoweave_desktop::{
    PostMeetingSummary, SystemErgonomicsSettings, UiError, VoiceBookmarkItem, WindowCloseBehavior,
    error,
};
use memoweave_domain::RunId;
use memoweave_storage::rusqlite;
use std::{
    collections::BTreeSet,
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex},
};

pub const DEFAULT_RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const AUTOSTART_VALUE_NAME: &str = "MemoWeave";
const ERGONOMICS_FILE: &str = "system-ergonomics.json";

type HKey = *mut c_void;
const HKEY_CURRENT_USER: HKey = 0x8000_0001usize as HKey;
const KEY_READ: u32 = 0x20019;
const KEY_SET_VALUE: u32 = 0x0002;
const KEY_WRITE: u32 = 0x20006;
const REG_SZ: u32 = 1;
const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        hkey: HKey,
        subkey: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        sam: u32,
        security: *const c_void,
        result: *mut HKey,
        disposition: *mut u32,
    ) -> u32;
    fn RegOpenKeyExW(
        hkey: HKey,
        subkey: *const u16,
        options: u32,
        sam: u32,
        result: *mut HKey,
    ) -> u32;
    fn RegSetValueExW(
        hkey: HKey,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        cb_data: u32,
    ) -> u32;
    fn RegDeleteValueW(hkey: HKey, name: *const u16) -> u32;
    fn RegQueryValueExW(
        hkey: HKey,
        name: *const u16,
        reserved: *const u32,
        kind: *mut u32,
        data: *mut u8,
        cb_data: *mut u32,
    ) -> u32;
    #[cfg(test)]
    fn RegDeleteKeyW(hkey: HKey, subkey: *const u16) -> u32;
    fn RegCloseKey(hkey: HKey) -> u32;
}

struct RegKeyGuard(HKey);
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn clean_exe_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

pub(crate) fn set_autostart_in_subkey(
    subkey: &str,
    value_name: &str,
    enabled: bool,
    exe_path: &Path,
) -> Result<bool, String> {
    let sub_w = wide(subkey);
    let val_w = wide(value_name);
    if enabled {
        let mut hkey: HKey = ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                sub_w.as_ptr(),
                0,
                ptr::null(),
                0,
                KEY_WRITE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return Err(format!("无法打开开机自启注册表项（错误码 {rc}）。"));
        }
        let _guard = RegKeyGuard(hkey);
        let cmd = format!("\"{}\" --autostart", clean_exe_path(exe_path));
        let cmd_w = wide(&cmd);
        let bytes_len = (cmd_w.len() * 2) as u32;
        let rc2 = unsafe {
            RegSetValueExW(
                hkey,
                val_w.as_ptr(),
                0,
                REG_SZ,
                cmd_w.as_ptr().cast(),
                bytes_len,
            )
        };
        if rc2 != ERROR_SUCCESS {
            return Err(format!("写入开机自启注册表项失败（错误码 {rc2}）。"));
        }
        Ok(true)
    } else {
        let mut hkey: HKey = ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_SET_VALUE, &mut hkey)
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return Err(format!("无法访问开机自启注册表项（错误码 {rc}）。"));
        }
        let _guard = RegKeyGuard(hkey);
        let rc2 = unsafe { RegDeleteValueW(hkey, val_w.as_ptr()) };
        if rc2 != ERROR_SUCCESS && rc2 != ERROR_FILE_NOT_FOUND {
            return Err(format!("移除开机自启注册表项失败（错误码 {rc2}）。"));
        }
        Ok(false)
    }
}

pub(crate) fn query_autostart_command_in_subkey(subkey: &str, value_name: &str) -> Option<String> {
    let sub_w = wide(subkey);
    let val_w = wide(value_name);
    let mut hkey: HKey = ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) };
    if rc != ERROR_SUCCESS || hkey.is_null() {
        return None;
    }
    let _guard = RegKeyGuard(hkey);
    let mut kind = 0u32;
    let mut cb = 0u32;
    let rc2 = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            ptr::null(),
            &mut kind,
            ptr::null_mut(),
            &mut cb,
        )
    };
    if rc2 != ERROR_SUCCESS || kind != REG_SZ || cb <= 2 || cb > 8192 {
        return None;
    }
    let mut buf = vec![0u16; (cb as usize).div_ceil(2)];
    let mut actual = (buf.len() * 2) as u32;
    let rc3 = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            ptr::null(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut actual,
        )
    };
    if rc3 != ERROR_SUCCESS || kind != REG_SZ || actual <= 2 {
        return None;
    }
    let u16_len = (actual as usize / 2).min(buf.len());
    let decoded = String::from_utf16_lossy(&buf[..u16_len])
        .trim_end_matches('\0')
        .trim()
        .to_owned();
    (!decoded.is_empty()).then_some(decoded)
}

pub(crate) fn query_autostart_in_subkey(subkey: &str, value_name: &str) -> bool {
    query_autostart_command_in_subkey(subkey, value_name).is_some()
}

pub(crate) fn is_installed_desktop_exe(exe_path: &Path) -> bool {
    let Some(name) = exe_path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !name.eq_ignore_ascii_case("memoweave-desktop.exe") {
        return false;
    }
    let clean = clean_exe_path(exe_path).to_ascii_lowercase();
    let temp_prefix = clean_exe_path(&std::env::temp_dir()).to_ascii_lowercase();
    if !temp_prefix.is_empty() && clean.starts_with(&temp_prefix) {
        return false;
    }
    if clean.contains(r"\target\debug\")
        || clean.contains(r"\target\release\")
        || clean.contains(r"\target\deps\")
    {
        return false;
    }
    true
}

pub fn normalize_shortcut_combo(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("快捷键不能为空。".into());
    }
    let mut has_ctrl = false;
    let mut has_alt = false;
    let mut has_shift = false;
    let mut has_win = false;
    let mut key: Option<String> = None;
    for part in trimmed.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => has_ctrl = true,
            "alt" => has_alt = true,
            "shift" => has_shift = true,
            "win" | "super" | "meta" => has_win = true,
            other => {
                if key.is_some() {
                    return Err(format!("快捷键包含多个主键：{trimmed}"));
                }
                let canonical = match other {
                    "space" => "Space".into(),
                    "tab" => "Tab".into(),
                    "enter" | "return" => "Enter".into(),
                    "esc" | "escape" => "Escape".into(),
                    "backspace" => "Backspace".into(),
                    "insert" => "Insert".into(),
                    "delete" | "del" => "Delete".into(),
                    "home" => "Home".into(),
                    "end" => "End".into(),
                    "pageup" => "PageUp".into(),
                    "pagedown" => "PageDown".into(),
                    "up" => "Up".into(),
                    "down" => "Down".into(),
                    "left" => "Left".into(),
                    "right" => "Right".into(),
                    s if s.len() == 1 && s.bytes().all(|b| b.is_ascii_alphanumeric()) => {
                        s.to_ascii_uppercase()
                    }
                    s if s.starts_with('f')
                        && s[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
                    {
                        s.to_ascii_uppercase()
                    }
                    _ => return Err(format!("不支持的按键名称：{part}")),
                };
                key = Some(canonical);
            }
        }
    }
    if !(has_ctrl || has_alt || has_shift || has_win) {
        return Err("全局快捷键至少需包含 Ctrl、Alt、Shift 或 Win 修饰键。".into());
    }
    let Some(k) = key else {
        return Err("全局快捷键缺少主键。".into());
    };
    let mut out = Vec::new();
    if has_ctrl { out.push("Ctrl"); }
    if has_alt { out.push("Alt"); }
    if has_shift { out.push("Shift"); }
    if has_win { out.push("Win"); }
    out.push(&k);
    Ok(out.join("+"))
}

pub(crate) struct SystemErgonomicsStore {
    path: PathBuf,
    run_subkey: String,
    settings: Mutex<SystemErgonomicsSettings>,
    shortcut_warnings: Mutex<Vec<String>>,
}

impl SystemErgonomicsStore {
    pub fn open(profile_dir: &Path) -> Self {
        Self::open_with_subkey(profile_dir, DEFAULT_RUN_SUBKEY)
    }

    pub(crate) fn open_with_subkey(profile_dir: &Path, subkey: &str) -> Self {
        let path = profile_dir.join(ERGONOMICS_FILE);
        let initial = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<SystemErgonomicsSettings>(&s).ok())
            .unwrap_or_default();
        Self {
            path,
            run_subkey: subkey.to_owned(),
            settings: Mutex::new(initial),
            shortcut_warnings: Mutex::new(Vec::new()),
        }
    }

    pub fn settings(&self) -> SystemErgonomicsSettings {
        self.settings.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn autostart_registered(&self) -> bool {
        query_autostart_in_subkey(&self.run_subkey, AUTOSTART_VALUE_NAME)
    }

    pub(crate) fn reconcile_launch_at_login_for_exe(&self, exe_path: &Path) -> Result<bool, String> {
        if !self.settings().launch_at_login {
            return Ok(false);
        }
        let expected_cmd = format!("\"{}\" --autostart", clean_exe_path(exe_path));
        if let Some(existing) =
            query_autostart_command_in_subkey(&self.run_subkey, AUTOSTART_VALUE_NAME)
            && existing.eq_ignore_ascii_case(&expected_cmd)
        {
            return Ok(false);
        }
        set_autostart_in_subkey(&self.run_subkey, AUTOSTART_VALUE_NAME, true, exe_path)?;
        Ok(true)
    }

    pub fn reconcile_launch_at_login(&self) -> Result<bool, String> {
        let Ok(exe) = std::env::current_exe() else {
            return Ok(false);
        };
        if !is_installed_desktop_exe(&exe) {
            return Ok(false);
        }
        self.reconcile_launch_at_login_for_exe(&exe)
    }

    pub fn shortcut_warnings(&self) -> Vec<String> {
        self.shortcut_warnings
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn set_shortcut_warnings(&self, warnings: Vec<String>) {
        if let Ok(mut g) = self.shortcut_warnings.lock() {
            *g = warnings;
        }
    }

    fn write_settings_file(&self, next: &SystemErgonomicsSettings) -> Result<(), UiError> {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let bytes = serde_json::to_vec_pretty(next)
            .map_err(|_| error("ergonomics_io_error", "无法序列化系统设置。"))?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, bytes)
            .and_then(|_| fs::rename(&tmp, &self.path))
            .map_err(|_| error("ergonomics_io_error", "无法保存系统便捷设置。"))
    }

    pub fn set_close_behavior(
        &self,
        behavior: WindowCloseBehavior,
    ) -> Result<SystemErgonomicsSettings, UiError> {
        let mut next = self.settings();
        next.close_behavior = behavior;
        self.write_settings_file(&next)?;
        if let Ok(mut g) = self.settings.lock() {
            *g = next.clone();
        }
        Ok(next)
    }

    pub fn save(
        &self,
        mut next: SystemErgonomicsSettings,
    ) -> Result<(SystemErgonomicsSettings, bool), UiError> {
        next.quick_search_shortcut = normalize_shortcut_combo(&next.quick_search_shortcut)
            .map_err(|m| error("invalid_shortcut", &m))?;
        next.toggle_perception_shortcut = normalize_shortcut_combo(&next.toggle_perception_shortcut)
            .map_err(|m| error("invalid_shortcut", &m))?;
        if next.shortcuts_enabled
            && next
                .quick_search_shortcut
                .eq_ignore_ascii_case(&next.toggle_perception_shortcut)
        {
            return Err(error(
                "duplicate_shortcut",
                "全局搜索与切换感知快捷键不能相同，请分别设置。",
            ));
        }
        let prev = self.settings();
        let currently_registered = self.autostart_registered();
        let registered = if next.launch_at_login != prev.launch_at_login
            || next.launch_at_login != currently_registered
        {
            let exe =
                std::env::current_exe().unwrap_or_else(|_| PathBuf::from("memoweave-desktop.exe"));
            set_autostart_in_subkey(
                &self.run_subkey,
                AUTOSTART_VALUE_NAME,
                next.launch_at_login,
                &exe,
            )
            .map_err(|m| error("autostart_registry_error", &m))?
        } else {
            currently_registered
        };
        self.write_settings_file(&next)?;
        if let Ok(mut g) = self.settings.lock() {
            *g = next.clone();
        }
        Ok((next, registered))
    }
}

const MAX_MEETING_UTTERANCES: usize = 600;
const PRESERVE_MEETING_OPENING_LINES: usize = 30;
const LATE_REMOTE_TAIL_GRACE_MS: i64 = 45_000;

const MEETING_KEY_POINT_CUES: &[&str] = &[
    "决定", "结论", "确认", "待办", "安排", "截止", "周", "点", "负责", "发布", "风险", "验收", "同步",
];
const MEETING_ACTION_CUES: &[&str] = &[
    "待办", "负责", "前确认", "需要", "计划", "跟进", "前完成", "安排", "截止", "提交", "推进", "核对",
];

fn has_salient_meeting_cue(text: &str) -> bool {
    MEETING_KEY_POINT_CUES.iter().any(|c| text.contains(c))
        || MEETING_ACTION_CUES.iter().any(|c| text.contains(c))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingUtterance {
    pub ts_ms: i64,
    pub speaker: String,
    pub text: String,
}

pub(crate) struct FinalizedMeetingTail {
    ended_at_ms: i64,
    summary_id: Option<String>,
    profile: Option<Arc<crate::profile::LocalProfile>>,
    pending_late: Vec<MeetingUtterance>,
}

impl std::fmt::Debug for FinalizedMeetingTail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FinalizedMeetingTail")
            .field("ended_at_ms", &self.ended_at_ms)
            .field("summary_id", &self.summary_id)
            .field("pending_late_len", &self.pending_late.len())
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct FinishedMeetingSession {
    pub meeting_app: String,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub segment_count: u32,
    pub speakers: Vec<String>,
    pub utterances: Vec<String>,
    pub detailed_utterances: Vec<MeetingUtterance>,
    pub(crate) tail_hook: Option<Arc<Mutex<Option<FinalizedMeetingTail>>>>,
}

#[derive(Default)]
pub struct MeetingSessionRecorder {
    active: Mutex<Option<ActiveMeeting>>,
    finalized_tail: Arc<Mutex<Option<FinalizedMeetingTail>>>,
}

struct ActiveMeeting {
    meeting_app: String,
    started_at_ms: i64,
    segment_count: u32,
    speakers: BTreeSet<String>,
    utterances: Vec<MeetingUtterance>,
}

impl MeetingSessionRecorder {
    pub fn on_meeting_active(&self, meeting_app: &str, now: i64) {
        if let Ok(mut tail) = self.finalized_tail.lock() {
            *tail = None;
        }
        if let Ok(mut g) = self.active.lock() {
            if g.is_none() {
                *g = Some(ActiveMeeting {
                    meeting_app: meeting_app.to_owned(),
                    started_at_ms: now,
                    segment_count: 0,
                    speakers: BTreeSet::new(),
                    utterances: Vec::new(),
                });
            }
        }
    }

    pub fn record_segment(&self, speaker: &str, text: &str) {
        self.record_segment_at(speaker, text, now_ms());
    }

    pub fn record_segment_at(&self, speaker: &str, text: &str, ts_ms: i64) {
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        let spk = speaker.trim();
        let mut recorded_active = false;
        if let Ok(mut g) = self.active.lock()
            && let Some(act) = g.as_mut()
        {
            recorded_active = true;
            act.segment_count = act.segment_count.saturating_add(1);
            if !spk.is_empty() {
                act.speakers.insert(spk.to_owned());
            }
            let item = MeetingUtterance {
                ts_ms,
                speaker: spk.to_owned(),
                text: clean.to_owned(),
            };
            if act.utterances.len() < MAX_MEETING_UTTERANCES {
                act.utterances.push(item);
            } else {
                // Salient-preserving eviction: keep opening lines & decision/action cues across
                // long (>40 min) meetings by evicting the oldest non-salient middle line.
                let evict_idx = act
                    .utterances
                    .iter()
                    .enumerate()
                    .skip(PRESERVE_MEETING_OPENING_LINES)
                    .find(|(_, u)| !has_salient_meeting_cue(&u.text))
                    .map(|(i, _)| i);
                if let Some(idx) = evict_idx {
                    act.utterances.remove(idx);
                    act.utterances.push(item);
                } else if has_salient_meeting_cue(&item.text)
                    && act.utterances.len() > PRESERVE_MEETING_OPENING_LINES
                {
                    act.utterances.remove(PRESERVE_MEETING_OPENING_LINES);
                    act.utterances.push(item);
                }
            }
        }
        if recorded_active {
            return;
        }
        // Late graceful-tail utterance arriving after `on_meeting_ended()`: buffer if summary is
        // not yet inserted, or weave directly into the persisted `PostMeetingSummary` within 45s.
        let late_target = if let Ok(mut tail_guard) = self.finalized_tail.lock()
            && let Some(tail) = tail_guard.as_mut()
            && ts_ms.saturating_sub(tail.ended_at_ms) <= LATE_REMOTE_TAIL_GRACE_MS
        {
            if let (Some(summary_id), Some(profile)) =
                (tail.summary_id.clone(), tail.profile.clone())
            {
                Some((summary_id, profile))
            } else {
                if tail.pending_late.len() < 32 {
                    tail.pending_late.push(MeetingUtterance {
                        ts_ms,
                        speaker: spk.to_owned(),
                        text: clean.to_owned(),
                    });
                }
                None
            }
        } else {
            None
        };
        if let Some((summary_id, profile)) = late_target
            && let Ok(kb) = KbStore::new(profile)
        {
            let _ = kb.append_late_meeting_tail_segment(&summary_id, spk, clean);
        }
    }

    pub fn on_meeting_ended(&self, ended_at_ms: i64) -> Option<FinishedMeetingSession> {
        let act = self.active.lock().ok()?.take()?;
        if act.segment_count == 0 {
            return None;
        }
        let ended = ended_at_ms.max(act.started_at_ms);
        if let Ok(mut tail) = self.finalized_tail.lock() {
            *tail = Some(FinalizedMeetingTail {
                ended_at_ms: ended,
                summary_id: None,
                profile: None,
                pending_late: Vec::new(),
            });
        }
        let utterances: Vec<String> = act.utterances.iter().map(|u| u.text.clone()).collect();
        Some(FinishedMeetingSession {
            meeting_app: act.meeting_app,
            started_at_ms: act.started_at_ms,
            ended_at_ms: ended,
            segment_count: act.segment_count,
            speakers: act.speakers.into_iter().collect(),
            utterances,
            detailed_utterances: act.utterances,
            tail_hook: Some(self.finalized_tail.clone()),
        })
    }
}

pub fn extract_deterministic_action_items(lines: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.chars().count() < 4 {
            continue;
        }
        if MEETING_ACTION_CUES.iter().any(|c| trimmed.contains(c)) {
            let clipped: String = trimmed.chars().take(120).collect();
            if seen.insert(clipped.to_lowercase()) {
                out.push(clipped);
                if out.len() >= 8 {
                    break;
                }
            }
        }
    }
    out
}

pub fn build_post_meeting_summary(
    session: &FinishedMeetingSession,
    created_at_ms: i64,
) -> PostMeetingSummary {
    build_post_meeting_summary_with_bookmarks(session, &[], created_at_ms)
}

fn format_bookmark_recap_line(prefix: &str, bm: &VoiceBookmarkItem) -> String {
    let label = bm.label.trim();
    let note = bm.note.trim();
    let combined = if note.is_empty() {
        format!("{prefix}{label}")
    } else {
        format!("{prefix}{label}（{note}）")
    };
    combined.chars().take(120).collect()
}

pub fn build_post_meeting_summary_with_bookmarks(
    session: &FinishedMeetingSession,
    bookmarks: &[VoiceBookmarkItem],
    created_at_ms: i64,
) -> PostMeetingSummary {
    let duration_sec = ((session.ended_at_ms - session.started_at_ms).max(0) / 1000) as u64;
    let mut ranked: Vec<(usize, usize, String)> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (idx, raw) in session.utterances.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.chars().count() < 4 {
            continue;
        }
        let clipped: String = trimmed.chars().take(96).collect();
        let norm = clipped.to_lowercase();
        if !seen.insert(norm) {
            continue;
        }
        let cue_hits = MEETING_KEY_POINT_CUES
            .iter()
            .filter(|&&c| clipped.contains(c))
            .count();
        let score = cue_hits * 10 + (clipped.chars().count().min(60) / 10);
        ranked.push((score, idx, clipped));
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut top: Vec<(usize, String)> = ranked
        .into_iter()
        .take(5)
        .map(|(_, i, s)| (i, s))
        .collect();
    top.sort_by_key(|(i, _)| *i);

    let mut key_points: Vec<String> = Vec::new();
    let mut seen_kp: BTreeSet<String> = BTreeSet::new();
    let mut action_items: Vec<String> = Vec::new();
    let mut seen_ai: BTreeSet<String> = BTreeSet::new();

    // Weave user-dropped voice bookmarks from the meeting span with highest priority.
    for bm in bookmarks {
        if bm.label.trim().is_empty() {
            continue;
        }
        match bm.category.trim().to_ascii_lowercase().as_str() {
            "action" | "todo" => {
                let line = format_bookmark_recap_line("【书签待办】", bm);
                if action_items.len() < 10 && seen_ai.insert(line.to_lowercase()) {
                    action_items.push(line);
                }
            }
            "decision" => {
                let line = format_bookmark_recap_line("【书签决策】", bm);
                if key_points.len() < 8 && seen_kp.insert(line.to_lowercase()) {
                    key_points.push(line);
                }
            }
            "question" => {
                let line = format_bookmark_recap_line("【书签问题】", bm);
                if key_points.len() < 8 && seen_kp.insert(line.to_lowercase()) {
                    key_points.push(line);
                }
            }
            _ => {
                let line = format_bookmark_recap_line("【书签重点】", bm);
                if key_points.len() < 8 && seen_kp.insert(line.to_lowercase()) {
                    key_points.push(line);
                }
            }
        }
    }

    for (_, pt) in top {
        if key_points.len() >= 8 {
            break;
        }
        if seen_kp.insert(pt.to_lowercase()) {
            key_points.push(pt);
        }
    }
    for act in extract_deterministic_action_items(&session.utterances) {
        if action_items.len() >= 10 {
            break;
        }
        if seen_ai.insert(act.to_lowercase()) {
            action_items.push(act);
        }
    }

    PostMeetingSummary {
        id: format!("pms-{}", RunId::new()),
        meeting_app: session.meeting_app.clone(),
        started_at_ms: session.started_at_ms,
        ended_at_ms: session.ended_at_ms,
        duration_sec,
        segment_count: session.segment_count,
        speakers: session.speakers.clone(),
        key_points,
        action_items,
        refined_by_ai: false,
        materialized_entry_id: None,
        materialized_node_id: None,
        created_at_ms,
        dismissed: false,
    }
}

fn row_to_post_meeting_summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<PostMeetingSummary> {
    let spk_s: String = r.get(6)?;
    let pts_s: String = r.get(7)?;
    let act_s: String = r.get(10)?;
    Ok(PostMeetingSummary {
        id: r.get(0)?,
        meeting_app: r.get(1)?,
        started_at_ms: r.get(2)?,
        ended_at_ms: r.get(3)?,
        duration_sec: r.get::<_, i64>(4)?.max(0) as u64,
        segment_count: r.get::<_, i64>(5)?.max(0) as u32,
        speakers: serde_json::from_str(&spk_s).unwrap_or_default(),
        key_points: serde_json::from_str(&pts_s).unwrap_or_default(),
        action_items: serde_json::from_str(&act_s).unwrap_or_default(),
        refined_by_ai: r.get::<_, i32>(11)? != 0,
        materialized_entry_id: r.get(12)?,
        materialized_node_id: r.get(13)?,
        created_at_ms: r.get(8)?,
        dismissed: r.get::<_, i32>(9)? != 0,
    })
}

const PMS_COLS: &str = "id,meeting_app,started_at_ms,ended_at_ms,duration_sec,segment_count,speakers_json,key_points_json,created_at_ms,dismissed,action_items_json,refined_by_ai,materialized_entry_id,materialized_node_id";

impl KbStore {
    pub(crate) fn insert_post_meeting_summary(&self, s: &PostMeetingSummary) -> Result<(), UiError> {
        let speakers_json = serde_json::to_string(&s.speakers).unwrap_or_else(|_| "[]".into());
        let points_json = serde_json::to_string(&s.key_points).unwrap_or_else(|_| "[]".into());
        let actions_json = serde_json::to_string(&s.action_items).unwrap_or_else(|_| "[]".into());
        self.commit_kbg("insert_post_meeting_summary", s, |tx| {
            tx.execute(
                "INSERT INTO kbg_meeting_summaries(id,meeting_app,started_at_ms,ended_at_ms,duration_sec,segment_count,speakers_json,key_points_json,created_at_ms,dismissed,action_items_json,refined_by_ai,materialized_entry_id,materialized_node_id)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                rusqlite::params![
                    s.id, s.meeting_app, s.started_at_ms, s.ended_at_ms, s.duration_sec as i64,
                    s.segment_count as i64, speakers_json, points_json, s.created_at_ms, i32::from(s.dismissed),
                    actions_json, i32::from(s.refined_by_ai), s.materialized_entry_id, s.materialized_node_id
                ],
            )?;
            Ok(serde_json::json!({"id": s.id}))
        })?;
        Ok(())
    }

    pub(crate) fn get_post_meeting_summary(&self, id: &str) -> Result<Option<PostMeetingSummary>, UiError> {
        let sql = format!("SELECT {PMS_COLS} FROM kbg_meeting_summaries WHERE id=?1");
        let rows = self
            .storage_reader()
            .query(|db| db.query_map(&sql, [id], row_to_post_meeting_summary))
            .map_err(|_| error("kb_storage_error", "读取会后摘要卡片失败。"))?;
        Ok(rows.into_iter().next())
    }

    pub(crate) fn list_post_meeting_summaries(&self, include_dismissed: bool) -> Result<Vec<PostMeetingSummary>, UiError> {
        let sql = if include_dismissed {
            format!("SELECT {PMS_COLS} FROM kbg_meeting_summaries ORDER BY created_at_ms DESC LIMIT 32")
        } else {
            format!("SELECT {PMS_COLS} FROM kbg_meeting_summaries WHERE dismissed=0 ORDER BY created_at_ms DESC LIMIT 32")
        };
        self.storage_reader()
            .query(|db| db.query_map(&sql, [], row_to_post_meeting_summary))
            .map_err(|_| error("kb_storage_error", "读取会后摘要卡片失败。"))
    }

    pub(crate) fn dismiss_post_meeting_summary(&self, id: &str) -> Result<u32, UiError> {
        let updated = self.commit_kbg("dismiss_post_meeting_summary", &(id, now_ms()), |tx| {
            let changed = tx.execute(
                "UPDATE kbg_meeting_summaries SET dismissed=1 WHERE id=?1",
                rusqlite::params![id],
            )?;
            let pending: i64 = tx
                .query_row("SELECT COUNT(*) FROM kbg_meeting_summaries WHERE dismissed=0", [], |r| r.get(0))
                .unwrap_or(0);
            Ok(serde_json::json!({"changed": changed, "pending": pending}))
        })?;
        if updated["changed"].as_u64().unwrap_or(0) == 0 {
            return Err(error("not_found", "未找到指定的会后摘要卡片。"));
        }
        Ok(updated["pending"].as_u64().unwrap_or(0) as u32)
    }

    pub(crate) fn update_post_meeting_summary_refinement(
        &self,
        id: &str,
        key_points: &[String],
        action_items: &[String],
        refined_by_ai: bool,
    ) -> Result<(), UiError> {
        let pts_json = serde_json::to_string(key_points).unwrap_or_else(|_| "[]".into());
        let act_json = serde_json::to_string(action_items).unwrap_or_else(|_| "[]".into());
        self.commit_kbg("refine_post_meeting_summary", &(id, refined_by_ai, now_ms()), |tx| {
            tx.execute(
                "UPDATE kbg_meeting_summaries SET key_points_json=?2, action_items_json=?3, refined_by_ai=?4 WHERE id=?1",
                rusqlite::params![id, pts_json, act_json, i32::from(refined_by_ai)],
            )?;
            Ok(serde_json::json!({"id": id}))
        })?;
        Ok(())
    }

    pub(crate) fn append_late_meeting_tail_segment(
        &self,
        id: &str,
        speaker: &str,
        text: &str,
    ) -> Result<bool, UiError> {
        let clean = text.trim();
        if clean.is_empty() {
            return Ok(false);
        }
        let spk = speaker.trim();
        // Perform the read-modify-write atomically inside a single serialized SQLite writer
        // transaction so concurrent late-tail writers (e.g. mic + remote loopback, or mid-insert
        // drain racing a live late segment) can never clobber each other's updates.
        let res = self.commit_kbg_background(
            "append_late_meeting_tail",
            &(id, spk, clean),
            |tx| {
                let rows: Vec<(i64, String, String, String)> = tx.query_map(
                    "SELECT segment_count, speakers_json, key_points_json, action_items_json
                     FROM kbg_meeting_summaries
                     WHERE id=?1
                     LIMIT 1",
                    rusqlite::params![id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;
                let Some((seg_cnt_raw, spk_s, pts_s, act_s)) = rows.into_iter().next() else {
                    return Ok(serde_json::json!({"updated": false}));
                };
                let next_count = (seg_cnt_raw.max(0) as u32).saturating_add(1);
                let mut speakers: Vec<String> = serde_json::from_str(&spk_s).unwrap_or_default();
                let mut key_points: Vec<String> = serde_json::from_str(&pts_s).unwrap_or_default();
                let mut action_items: Vec<String> =
                    serde_json::from_str(&act_s).unwrap_or_default();

                if !spk.is_empty() && !speakers.iter().any(|s| s == spk) {
                    speakers.push(spk.to_owned());
                }
                let clipped_kp: String = clean.chars().take(96).collect();
                if key_points.len() < 8
                    && MEETING_KEY_POINT_CUES.iter().any(|c| clipped_kp.contains(c))
                    && !key_points.iter().any(|p| p.eq_ignore_ascii_case(&clipped_kp))
                {
                    key_points.push(clipped_kp);
                }
                let clipped_ai: String = clean.chars().take(120).collect();
                if action_items.len() < 10
                    && MEETING_ACTION_CUES.iter().any(|c| clipped_ai.contains(c))
                    && !action_items
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(&clipped_ai))
                {
                    action_items.push(clipped_ai);
                }
                let speakers_json =
                    serde_json::to_string(&speakers).unwrap_or_else(|_| "[]".into());
                let pts_json =
                    serde_json::to_string(&key_points).unwrap_or_else(|_| "[]".into());
                let act_json =
                    serde_json::to_string(&action_items).unwrap_or_else(|_| "[]".into());
                tx.execute(
                    "UPDATE kbg_meeting_summaries
                     SET segment_count=?2, speakers_json=?3, key_points_json=?4, action_items_json=?5
                     WHERE id=?1",
                    rusqlite::params![id, next_count as i64, speakers_json, pts_json, act_json],
                )?;
                Ok(serde_json::json!({"updated": true, "segment_count": next_count}))
            },
        )?;
        Ok(res["updated"].as_bool().unwrap_or(false))
    }

    pub(crate) fn update_post_meeting_summary_materialized(
        &self,
        id: &str,
        entry_id: &str,
        node_id: Option<&str>,
    ) -> Result<(), UiError> {
        self.commit_kbg("materialize_post_meeting_summary", &(id, entry_id, node_id), |tx| {
            tx.execute(
                "UPDATE kbg_meeting_summaries SET materialized_entry_id=?2, materialized_node_id=?3 WHERE id=?1",
                rusqlite::params![id, entry_id, node_id],
            )?;
            Ok(serde_json::json!({"id": id, "entry_id": entry_id}))
        })?;
        Ok(())
    }
}

impl DesktopRoot {
    pub(crate) fn get_system_ergonomics_impl(&self) -> Result<memoweave_desktop::DesktopView, UiError> {
        let store = self.ergonomics_store();
        Ok(memoweave_desktop::DesktopView::SystemErgonomics {
            settings: store.settings(),
            autostart_registered: store.autostart_registered(),
            shortcut_warnings: store.shortcut_warnings(),
        })
    }

    pub(crate) fn save_system_ergonomics_impl(
        &self,
        next: SystemErgonomicsSettings,
    ) -> Result<memoweave_desktop::DesktopView, UiError> {
        let store = self.ergonomics_store();
        let (saved, autostart_registered) = store.save(next)?;
        let warnings = self.apply_native_shortcuts(&saved);
        store.set_shortcut_warnings(warnings.clone());
        Ok(memoweave_desktop::DesktopView::SystemErgonomics {
            settings: saved,
            autostart_registered,
            shortcut_warnings: warnings,
        })
    }

    pub(crate) fn set_window_close_behavior_impl(
        &self,
        behavior: WindowCloseBehavior,
    ) -> Result<(), UiError> {
        self.ergonomics_store().set_close_behavior(behavior)?;
        self.notify_topics_changed(&["data"]);
        Ok(())
    }

    pub(crate) fn list_post_meeting_summaries_impl(&self) -> Result<Vec<PostMeetingSummary>, UiError> {
        self.kb_store_ref().list_post_meeting_summaries(false)
    }

    pub(crate) fn dismiss_post_meeting_summary_impl(&self, id: &str) -> Result<u32, UiError> {
        let pending = self.kb_store_ref().dismiss_post_meeting_summary(id.trim())?;
        self.notify_topics_changed(&["data", "notifications"]);
        Ok(pending)
    }

    pub(crate) fn record_finished_meeting_summary_if_enabled(
        &self,
        mut session: FinishedMeetingSession,
    ) -> Option<PostMeetingSummary> {
        if !self.ergonomics_store().settings().post_meeting_summary_enabled
            || session.segment_count == 0
        {
            return None;
        }
        // Drain any remote-tail utterances flushed between `on_meeting_ended()` and here.
        if let Some(ref hook) = session.tail_hook
            && let Ok(mut guard) = hook.lock()
            && let Some(tail) = guard.as_mut()
            && !tail.pending_late.is_empty()
        {
            for late in tail.pending_late.drain(..) {
                session.segment_count = session.segment_count.saturating_add(1);
                if !late.speaker.is_empty() && !session.speakers.iter().any(|s| s == &late.speaker) {
                    session.speakers.push(late.speaker.clone());
                }
                session.utterances.push(late.text.clone());
                session.detailed_utterances.push(late);
            }
        }
        let kb = self.kb_store_ref();
        let bookmarks = kb
            .list_audio_bookmarks_in_range(
                session.started_at_ms.saturating_sub(5_000),
                session.ended_at_ms.saturating_add(30_000),
            )
            .unwrap_or_default();
        let summary = build_post_meeting_summary_with_bookmarks(&session, &bookmarks, now_ms());
        if kb.insert_post_meeting_summary(&summary).is_ok() {
            // Atomically install `summary_id`/`profile` AND drain any mid-insert utterances that
            // arrived into `pending_late` while `insert_post_meeting_summary` was committing.
            let mid_flight: Vec<MeetingUtterance> = if let Some(ref hook) = session.tail_hook
                && let Ok(mut guard) = hook.lock()
                && let Some(tail) = guard.as_mut()
            {
                tail.summary_id = Some(summary.id.clone());
                tail.profile = Some(self.profile().clone());
                std::mem::take(&mut tail.pending_late)
            } else {
                Vec::new()
            };
            let final_summary = if !mid_flight.is_empty() {
                for u in mid_flight {
                    let _ = kb.append_late_meeting_tail_segment(&summary.id, &u.speaker, &u.text);
                }
                kb.get_post_meeting_summary(&summary.id)
                    .ok()
                    .flatten()
                    .unwrap_or(summary)
            } else {
                summary
            };
            self.notify_topics_changed(&["data", "notifications"]);
            return Some(final_summary);
        }
        None
    }
}

#[path = "system_ergonomics_closure.rs"]
mod closure;

#[cfg(test)]
#[path = "system_ergonomics_tests.rs"]
mod tests;
