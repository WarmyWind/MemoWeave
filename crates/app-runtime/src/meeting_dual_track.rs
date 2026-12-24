//! Auto Dual-Track Meeting Perception: meeting process detection, track-role attribution,
//! graceful speaker-less fallback, and zero-leak attach/detach state machine.
use crate::perception_policy::{foreground_window, list_running_windows, normalize_exe_basename};
use memoweave_desktop::{MeetingDualTrackStatus, PerceptionPolicy};
use memoweave_ingestion::RepresentationView;
use std::collections::BTreeSet;

pub const FALLBACK_NO_RENDER_ENDPOINT: &str =
    "当前设备未检测到可用外放/会议回环音轨，已保持本地麦克风单轨采集。";
pub const FALLBACK_LOOPBACK_UNAVAILABLE: &str =
    "当前设备会议回环音轨暂不可用或已断开，已保持本地麦克风单轨采集。";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedMeetingApp {
    pub process_name: String,
    pub display_name: String,
    pub process_id: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioTrackContext {
    pub track_role: Option<String>,
    pub meeting_app: Option<String>,
}

pub fn meeting_display_name(process_name: &str) -> String {
    let base = process_name
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(process_name.trim())
        .trim();
    match base.to_ascii_lowercase().as_str() {
        "wemeetapp.exe" => "腾讯会议".into(),
        "feishu.exe" | "lark.exe" => "飞书会议".into(),
        "ms-teams.exe" | "teams.exe" => "Microsoft Teams".into(),
        "zoom.exe" => "Zoom".into(),
        "dingtalk.exe" => "钉钉会议".into(),
        _ => {
            let stripped = if base.len() > 4 && base[base.len() - 4..].eq_ignore_ascii_case(".exe") {
                &base[..base.len() - 4]
            } else {
                base
            };
            if stripped.is_empty() {
                "会议应用".into()
            } else {
                stripped.to_owned()
            }
        }
    }
}

pub fn detect_meeting_app(
    candidates: &[(u32, String)],
    configured_apps: &[String],
) -> Option<DetectedMeetingApp> {
    let allow: BTreeSet<String> = configured_apps
        .iter()
        .map(|s| normalize_exe_basename(s))
        .filter(|s| !s.is_empty())
        .collect();
    if allow.is_empty() {
        return None;
    }
    let self_pid = std::process::id();
    for (pid, proc_name) in candidates {
        if *pid == 0 || *pid == self_pid {
            continue;
        }
        let norm = normalize_exe_basename(proc_name);
        if !norm.is_empty() && allow.contains(&norm) {
            return Some(DetectedMeetingApp {
                display_name: meeting_display_name(proc_name),
                process_name: norm,
                process_id: *pid,
            });
        }
    }
    None
}

#[cfg(windows)]
pub fn detect_active_meeting_process(policy: &PerceptionPolicy) -> Option<DetectedMeetingApp> {
    if !policy.auto_meeting_dual_track || policy.meeting_apps.is_empty() {
        return None;
    }
    let mut candidates: Vec<(u32, String)> = Vec::new();
    if let Some(fg) = foreground_window()
        && !fg.is_self
        && fg.pid != 0
    {
        candidates.push((fg.pid, fg.process_name));
    }
    for win in list_running_windows(policy) {
        if win.pid != 0 && !win.is_denied {
            candidates.push((win.pid, win.process_name));
        }
    }
    if let Ok(audio_procs) = memoweave_capture_audio_windows::native::audio_processes() {
        for ap in audio_procs {
            if let memoweave_capture_audio_windows::AudioRoute::ProcessTree { process_id, .. } =
                ap.route
            {
                candidates.push((process_id, ap.label));
            }
        }
    }
    detect_meeting_app(&candidates, &policy.meeting_apps)
}

pub fn default_track_speaker_label(
    track_role: Option<&str>,
    meeting_app: Option<&str>,
    enrolled_self_name: Option<&str>,
) -> Option<String> {
    match track_role {
        Some("local") => Some(
            enrolled_self_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| "我方".into()),
        ),
        Some("remote") => Some(
            meeting_app
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|app| format!("远端 · {app}"))
                .unwrap_or_else(|| "远端参会人".into()),
        ),
        _ => None,
    }
}

pub fn track_cluster_id(track_role: Option<&str>, meeting_app: Option<&str>) -> Option<String> {
    match track_role {
        Some("local") => Some("track:local".into()),
        Some("remote") => {
            let slug = meeting_app
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("remote")
                .to_lowercase();
            Some(format!("track:remote:{slug}"))
        }
        _ => None,
    }
}

pub fn extract_track_metadata(view: Option<&RepresentationView>) -> AudioTrackContext {
    let Some(view) = view else {
        return AudioTrackContext::default();
    };
    for ext in &view.extensions {
        if ext.namespace != "WAC.capture" {
            continue;
        }
        let Some(meta) = ext.payload.get("metadata") else {
            continue;
        };
        let track_role = meta
            .get("track_role")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| matches!(*s, "local" | "remote"))
            .map(str::to_owned);
        let meeting_app = meta
            .get("meeting_app")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if track_role.is_some() || meeting_app.is_some() {
            return AudioTrackContext {
                track_role,
                meeting_app,
            };
        }
    }
    AudioTrackContext::default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DualTrackAction {
    Noop,
    AttachRemote { process_id: u32, display_name: String },
    DetachRemote,
}

#[derive(Debug, Default)]
pub struct DualTrackTracker {
    failed_pid: Option<u32>,
    fallback_reason: Option<String>,
    status: MeetingDualTrackStatus,
}

impl DualTrackTracker {
    pub fn status(&self) -> MeetingDualTrackStatus {
        self.status.clone()
    }

    pub fn mark_attach_failed(&mut self, pid: u32, reason: &str) {
        self.failed_pid = Some(pid);
        self.fallback_reason = Some(reason.to_owned());
        self.status.remote_track_active = false;
        self.status.fallback_reason = Some(reason.to_owned());
    }

    pub fn clear(&mut self, enabled: bool) {
        self.failed_pid = None;
        self.fallback_reason = None;
        self.status = MeetingDualTrackStatus {
            enabled,
            ..Default::default()
        };
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reconcile(
        &mut self,
        enabled: bool,
        local_active: bool,
        detected: Option<DetectedMeetingApp>,
        manual_computer_active: bool,
        render_endpoint_available: bool,
        remote_running_pid: Option<u32>,
        remote_failed: bool,
    ) -> (DualTrackAction, MeetingDualTrackStatus) {
        if !enabled || !local_active {
            let action = if remote_running_pid.is_some() {
                DualTrackAction::DetachRemote
            } else {
                DualTrackAction::Noop
            };
            self.failed_pid = None;
            self.fallback_reason = None;
            self.status = MeetingDualTrackStatus {
                enabled,
                active: false,
                meeting_app: None,
                process_id: None,
                local_track_active: local_active,
                remote_track_active: false,
                fallback_reason: None,
                echo_suppressed_count: 0,
            };
            return (action, self.status.clone());
        }
        let Some(app) = detected else {
            let action = if remote_running_pid.is_some() {
                DualTrackAction::DetachRemote
            } else {
                DualTrackAction::Noop
            };
            self.failed_pid = None;
            self.fallback_reason = None;
            self.status = MeetingDualTrackStatus {
                enabled: true,
                active: false,
                meeting_app: None,
                process_id: None,
                local_track_active: true,
                remote_track_active: false,
                fallback_reason: None,
                echo_suppressed_count: 0,
            };
            return (action, self.status.clone());
        };
        if self.failed_pid.is_some_and(|p| p != app.process_id) {
            self.failed_pid = None;
            self.fallback_reason = None;
        }
        if manual_computer_active {
            let action = if remote_running_pid.is_some() {
                DualTrackAction::DetachRemote
            } else {
                DualTrackAction::Noop
            };
            self.status = MeetingDualTrackStatus {
                enabled: true,
                active: true,
                meeting_app: Some(app.display_name),
                process_id: Some(app.process_id),
                local_track_active: true,
                remote_track_active: true,
                fallback_reason: None,
                echo_suppressed_count: 0,
            };
            return (action, self.status.clone());
        }
        if remote_running_pid == Some(app.process_id) {
            if remote_failed {
                self.failed_pid = Some(app.process_id);
                self.fallback_reason = Some(FALLBACK_LOOPBACK_UNAVAILABLE.into());
                self.status = MeetingDualTrackStatus {
                    enabled: true,
                    active: true,
                    meeting_app: Some(app.display_name),
                    process_id: Some(app.process_id),
                    local_track_active: true,
                    remote_track_active: false,
                    fallback_reason: self.fallback_reason.clone(),
                    echo_suppressed_count: 0,
                };
                return (DualTrackAction::DetachRemote, self.status.clone());
            }
            self.status = MeetingDualTrackStatus {
                enabled: true,
                active: true,
                meeting_app: Some(app.display_name),
                process_id: Some(app.process_id),
                local_track_active: true,
                remote_track_active: true,
                fallback_reason: None,
                echo_suppressed_count: 0,
            };
            return (DualTrackAction::Noop, self.status.clone());
        }
        if !render_endpoint_available {
            self.failed_pid = Some(app.process_id);
            self.fallback_reason = Some(FALLBACK_NO_RENDER_ENDPOINT.into());
            let action = if remote_running_pid.is_some() {
                DualTrackAction::DetachRemote
            } else {
                DualTrackAction::Noop
            };
            self.status = MeetingDualTrackStatus {
                enabled: true,
                active: true,
                meeting_app: Some(app.display_name),
                process_id: Some(app.process_id),
                local_track_active: true,
                remote_track_active: false,
                fallback_reason: self.fallback_reason.clone(),
                echo_suppressed_count: 0,
            };
            return (action, self.status.clone());
        }
        if self.failed_pid == Some(app.process_id) {
            let action = if remote_running_pid.is_some() {
                DualTrackAction::DetachRemote
            } else {
                DualTrackAction::Noop
            };
            self.status = MeetingDualTrackStatus {
                enabled: true,
                active: true,
                meeting_app: Some(app.display_name),
                process_id: Some(app.process_id),
                local_track_active: true,
                remote_track_active: false,
                fallback_reason: self.fallback_reason.clone(),
                echo_suppressed_count: 0,
            };
            return (action, self.status.clone());
        }
        self.status = MeetingDualTrackStatus {
            enabled: true,
            active: true,
            meeting_app: Some(app.display_name.clone()),
            process_id: Some(app.process_id),
            local_track_active: true,
            remote_track_active: true,
            fallback_reason: None,
            echo_suppressed_count: 0,
        };
        (
            DualTrackAction::AttachRemote {
                process_id: app.process_id,
                display_name: app.display_name,
            },
            self.status.clone(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_desktop::default_meeting_apps;

    #[test]
    fn detects_all_preset_and_custom_meeting_apps_with_display_names() {
        let presets = default_meeting_apps();
        let cases = [
            ("WeMeetApp.exe", "腾讯会议"),
            ("C:\\Program Files\\Feishu\\Feishu.exe", "飞书会议"),
            ("lark.exe", "飞书会议"),
            ("ms-teams.exe", "Microsoft Teams"),
            ("Teams.exe", "Microsoft Teams"),
            ("Zoom.exe", "Zoom"),
            ("DingTalk.exe", "钉钉会议"),
        ];
        for (exe, expected) in cases {
            let hit = detect_meeting_app(&[(4201, exe.into())], &presets).expect(exe);
            assert_eq!(hit.display_name, expected);
            assert_eq!(hit.process_id, 4201);
        }
        let mut custom = presets.clone();
        custom.push("webexmeet.exe".into());
        let custom_hit = detect_meeting_app(&[(9901, "WebexMeet.exe".into())], &custom).unwrap();
        assert_eq!(custom_hit.display_name, "WebexMeet");
        assert!(detect_meeting_app(&[(100, "notepad.exe".into())], &presets).is_none());
    }

    #[test]
    fn local_and_remote_track_speaker_labels_respect_enrolled_self_and_app_name() {
        assert_eq!(default_track_speaker_label(Some("local"), Some("腾讯会议"), None).as_deref(), Some("我方"));
        assert_eq!(default_track_speaker_label(Some("local"), Some("腾讯会议"), Some("林知微")).as_deref(), Some("林知微"));
        assert_eq!(default_track_speaker_label(Some("remote"), Some("腾讯会议"), None).as_deref(), Some("远端 · 腾讯会议"));
        assert_eq!(default_track_speaker_label(Some("remote"), None, None).as_deref(), Some("远端参会人"));
        assert_eq!(default_track_speaker_label(None, None, None), None);
    }

    #[test]
    fn tracker_gracefully_falls_back_when_speakerless_and_detaches_cleanly() {
        let mut t = DualTrackTracker::default();
        let app = DetectedMeetingApp {
            process_name: "wemeetapp.exe".into(),
            display_name: "腾讯会议".into(),
            process_id: 5555,
        };
        // Speaker-less host: never attaches loopback, stays local-only with clear Chinese fallback.
        let (act, st) = t.reconcile(true, true, Some(app.clone()), false, false, None, false);
        assert_eq!(act, DualTrackAction::Noop);
        assert!(st.active && st.local_track_active && !st.remote_track_active);
        assert_eq!(st.fallback_reason.as_deref(), Some(FALLBACK_NO_RENDER_ENDPOINT));

        // With render endpoint: requests attach.
        t.clear(true);
        let (act, st) = t.reconcile(true, true, Some(app.clone()), false, true, None, false);
        assert_eq!(act, DualTrackAction::AttachRemote { process_id: 5555, display_name: "腾讯会议".into() });
        assert!(st.remote_track_active && st.fallback_reason.is_none());

        // Loopback error mid-call: detaches remote and keeps local active with fallback reason.
        let (act, st) = t.reconcile(true, true, Some(app.clone()), false, true, Some(5555), true);
        assert_eq!(act, DualTrackAction::DetachRemote);
        assert!(st.local_track_active && !st.remote_track_active);
        assert_eq!(st.fallback_reason.as_deref(), Some(FALLBACK_LOOPBACK_UNAVAILABLE));

        // Meeting closes: detaches cleanly, no stale meeting metadata.
        let (act, st) = t.reconcile(true, true, None, false, true, Some(5555), false);
        assert_eq!(act, DualTrackAction::DetachRemote);
        assert!(!st.active && st.meeting_app.is_none() && st.fallback_reason.is_none());

        // Toggle off while attached: detaches cleanly.
        let (act, st) = t.reconcile(false, true, Some(app), false, true, Some(5555), false);
        assert_eq!(act, DualTrackAction::DetachRemote);
        assert!(!st.enabled && !st.active && !st.remote_track_active);
    }
}
