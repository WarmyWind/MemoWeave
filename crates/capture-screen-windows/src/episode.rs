//! Context-aware active-app & window episode grouping with brief-glance hysteresis.
//!
//! Normalizes noisy Win32 window titles (dirty markers, unread badges, app suffixes,
//! PID tags) into canonical work contexts so rapid alt-tabs or document saves stay
//! inside one coherent episode while genuine work transitions flush cleanly.
use crate::perceptual::FrameTransition;

pub const DEFAULT_GLANCE_GRACE_MS: u64 = 15_000;
pub const DEFAULT_EPISODE_IDLE_SPLIT_MS: u64 = 300_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkContextKind {
    Ide,
    Browser,
    OfficeDoc,
    Meeting,
    Chat,
    Terminal,
    Design,
    Other,
}

impl WorkContextKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ide => "ide",
            Self::Browser => "browser",
            Self::OfficeDoc => "office_doc",
            Self::Meeting => "meeting",
            Self::Chat => "chat",
            Self::Terminal => "terminal",
            Self::Design => "design",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkContextKey {
    pub kind: WorkContextKind,
    pub process_norm: String,
    pub topic_stem: String,
    pub canonical_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeSnapshot {
    pub episode_id: u64,
    pub context: WorkContextKey,
    pub started_ms: u64,
    pub last_active_ms: u64,
    pub observed_frames: u64,
    pub deduped_frames: u64,
    pub stored_frames: u64,
    pub visual_shifts: u64,
}

impl EpisodeSnapshot {
    pub fn dwell_ms(&self) -> u64 {
        self.last_active_ms.saturating_sub(self.started_ms)
    }

    pub fn dedup_ratio(&self) -> f32 {
        if self.observed_frames == 0 {
            0.0
        } else {
            self.deduped_frames as f32 / self.observed_frames as f32
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EpisodeDecision {
    /// Stay within the current coherent work episode (no flush).
    Continue { episode_id: u64, resumed_after_glance: bool },
    /// Brief glance away; keep primary episode warm until grace window expires.
    HoldDuringGlance { active_episode_id: u64 },
    /// Genuine work-context transition or idle boundary; flush previous episode.
    Transition {
        closed: Option<EpisodeSnapshot>,
        started_episode_id: u64,
        context: WorkContextKey,
    },
}

const APP_TITLE_SUFFIXES: &[&str] = &[
    " - visual studio code",
    " - cursor",
    " - windsurf",
    " - google chrome",
    " - microsoft edge",
    " - edge",
    " — mozilla firefox",
    " - mozilla firefox",
    " - brave",
    " - wps office",
    " - wps 文字",
    " - wps 表格",
    " - wps 演示",
    " - microsoft word",
    " - word",
    " - microsoft excel",
    " - excel",
    " - microsoft powerpoint",
    " - powerpoint",
    " - notepad++",
    " - notepad",
    " - 记事本",
    " - obsidian",
    " - notion",
    " - figma",
];

fn classify_process(proc_norm: &str) -> WorkContextKind {
    match proc_norm {
        "code" | "code-insiders" | "cursor" | "windsurf" | "devenv" | "idea64" | "clion64"
        | "pycharm64" | "rustrover64" | "webstorm64" | "goland64" | "zed" => WorkContextKind::Ide,
        "chrome" | "msedge" | "firefox" | "brave" | "arc" | "opera" | "vivaldi" => {
            WorkContextKind::Browser
        }
        "wps" | "winword" | "excel" | "powerpnt" | "onenote" | "notion" | "obsidian"
        | "notepad" | "notepad++" | "acrobat" | "acrord32" | "foxitpdfreader" | "typora" => {
            WorkContextKind::OfficeDoc
        }
        "wemeetapp" | "zoom" | "teams" | "ms-teams" | "webex" => WorkContextKind::Meeting,
        "wechat" | "weixin" | "wxwork" | "feishu" | "lark" | "dingtalk" | "slack" | "discord"
        | "telegram" | "qq" => WorkContextKind::Chat,
        "windowsterminal" | "wt" | "powershell" | "pwsh" | "cmd" | "alacritty" | "wezterm" => {
            WorkContextKind::Terminal
        }
        "figma" | "photoshop" | "illustrator" | "blender" => WorkContextKind::Design,
        _ => WorkContextKind::Other,
    }
}

/// Strips trailing `（1234）` PID suffix, leading dirty/unread indicators (`*`, `●`, `(3)`),
/// and known browser/editor/office app suffixes using strictly UTF-8 char-safe operations.
pub fn normalize_window_topic(window_title: &str) -> String {
    let mut s = window_title.trim().to_owned();

    // Strip trailing `（digits）` PID label added by DesktopScreen.
    if let Some(open) = s.rfind('（')
        && s.ends_with('）')
    {
        let inside = &s[open + '（'.len_utf8()..s.len() - '）'.len_utf8()];
        if !inside.is_empty() && inside.chars().all(|c| c.is_ascii_digit()) {
            s.truncate(open);
            s = s.trim_end().to_owned();
        }
    }

    // Strip leading dirty markers & unread notification counters like `*`, `●`, `(3)`, `[12]`.
    loop {
        let trimmed = s.trim_start_matches(['*', '●', '•', '·', ' ']);
        if trimmed.len() != s.len() {
            s = trimmed.to_owned();
            continue;
        }
        let mut stripped_badge = false;
        for (open, close) in [('(', ')'), ('[', ']'), ('（', '）')] {
            if s.starts_with(open)
                && let Some(end) = s.find(close)
            {
                let inner = &s[open.len_utf8()..end];
                let is_counter = !inner.is_empty()
                    && inner.len() <= 5
                    && inner
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '+' || c == '条');
                if is_counter {
                    let rest = s[end + close.len_utf8()..].trim_start();
                    if !rest.is_empty() {
                        s = rest.to_owned();
                        stripped_badge = true;
                        break;
                    }
                }
            }
        }
        if !stripped_badge {
            break;
        }
    }

    // Strip known app suffix (case-insensitive ASCII suffix check, UTF-8 safe).
    loop {
        let lower = s.to_lowercase();
        let mut matched = false;
        for &suffix in APP_TITLE_SUFFIXES {
            if lower.ends_with(suffix) && s.len() > suffix.len() {
                let target_chars = s.chars().count().saturating_sub(suffix.chars().count());
                let candidate: String = s.chars().take(target_chars).collect();
                let candidate = candidate.trim();
                if !candidate.is_empty() {
                    s = candidate.to_owned();
                    matched = true;
                    break;
                }
            }
        }
        if !matched {
            break;
        }
    }

    // For IDE multi-segment titles ("file.rs - MemoWeave"), anchor on the workspace segment
    // when available so jumping across files inside one repo keeps one work episode.
    s.chars().take(80).collect::<String>().trim().to_owned()
}

pub fn normalize_work_context(process_name: &str, window_title: &str) -> WorkContextKey {
    let raw_proc = process_name
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let proc_norm = raw_proc
        .strip_suffix(".exe")
        .unwrap_or(&raw_proc)
        .to_owned();
    let kind = classify_process(&proc_norm);
    let mut topic_stem = normalize_window_topic(window_title);

    // For IDE windows like `desktop_screen.rs - MemoWeave`, group by project workspace (`MemoWeave`)
    // when the title has `file - project` structure so editing multiple files stays one episode.
    if kind == WorkContextKind::Ide
        && let Some((_, workspace)) = topic_stem.rsplit_once(" - ")
    {
        let ws = workspace.trim();
        if !ws.is_empty() && ws.chars().count() <= 48 {
            topic_stem = ws.to_owned();
        }
    }

    let topic_key = topic_stem.to_lowercase();
    let canonical_key = format!("{}::{}::{}", kind.as_str(), proc_norm, topic_key);
    WorkContextKey {
        kind,
        process_norm: proc_norm,
        topic_stem,
        canonical_key,
    }
}

struct PendingGlance {
    context: WorkContextKey,
    since_ms: u64,
}

/// Tracks active screen work episodes with brief-glance hysteresis and per-episode
/// deduplication statistics.
pub struct ScreenEpisodeTracker {
    glance_grace_ms: u64,
    idle_split_ms: u64,
    next_episode_id: u64,
    active: Option<EpisodeSnapshot>,
    pending_glance: Option<PendingGlance>,
    completed: Vec<EpisodeSnapshot>,
}

impl Default for ScreenEpisodeTracker {
    fn default() -> Self {
        Self::new(DEFAULT_GLANCE_GRACE_MS, DEFAULT_EPISODE_IDLE_SPLIT_MS)
    }
}

impl ScreenEpisodeTracker {
    pub fn new(glance_grace_ms: u64, idle_split_ms: u64) -> Self {
        Self {
            glance_grace_ms,
            idle_split_ms: idle_split_ms.max(10_000),
            next_episode_id: 1,
            active: None,
            pending_glance: None,
            completed: Vec::new(),
        }
    }

    pub fn active_episode(&self) -> Option<&EpisodeSnapshot> {
        self.active.as_ref()
    }

    pub fn completed_episodes(&self) -> &[EpisodeSnapshot] {
        &self.completed
    }

    pub fn on_window_focus(
        &mut self,
        process_name: &str,
        window_title: &str,
        now_ms: u64,
    ) -> EpisodeDecision {
        let ctx = normalize_work_context(process_name, window_title);

        if let Some(active) = self.active.as_mut() {
            let idle = now_ms.saturating_sub(active.last_active_ms);
            if active.context.canonical_key == ctx.canonical_key && idle <= self.idle_split_ms {
                let resumed = self.pending_glance.take().is_some();
                active.last_active_ms = active.last_active_ms.max(now_ms);
                return EpisodeDecision::Continue {
                    episode_id: active.episode_id,
                    resumed_after_glance: resumed,
                };
            }

            if idle <= self.idle_split_ms && self.glance_grace_ms > 0 {
                match &self.pending_glance {
                    Some(g) if g.context.canonical_key == ctx.canonical_key => {
                        if now_ms.saturating_sub(g.since_ms) < self.glance_grace_ms {
                            return EpisodeDecision::HoldDuringGlance {
                                active_episode_id: active.episode_id,
                            };
                        }
                    }
                    _ => {
                        self.pending_glance = Some(PendingGlance {
                            context: ctx,
                            since_ms: now_ms,
                        });
                        return EpisodeDecision::HoldDuringGlance {
                            active_episode_id: active.episode_id,
                        };
                    }
                }
            }
        }

        // Commit genuine episode transition.
        self.pending_glance = None;
        let closed = self.active.take();
        if let Some(ref c) = closed {
            if self.completed.len() >= 64 {
                self.completed.remove(0);
            }
            self.completed.push(c.clone());
        }
        let id = self.next_episode_id;
        self.next_episode_id = self.next_episode_id.saturating_add(1);
        self.active = Some(EpisodeSnapshot {
            episode_id: id,
            context: ctx.clone(),
            started_ms: now_ms,
            last_active_ms: now_ms,
            observed_frames: 0,
            deduped_frames: 0,
            stored_frames: 0,
            visual_shifts: 0,
        });
        EpisodeDecision::Transition {
            closed,
            started_episode_id: id,
            context: ctx,
        }
    }

    pub fn note_frame(&mut self, transition: FrameTransition, now_ms: u64) {
        if let Some(active) = self.active.as_mut() {
            active.observed_frames += 1;
            active.last_active_ms = active.last_active_ms.max(now_ms);
            match transition {
                FrameTransition::StaticOrFlicker(_) | FrameTransition::RecentDuplicate { .. } => {
                    active.deduped_frames += 1;
                }
                FrameTransition::IncrementalUpdate(_) => {
                    active.stored_frames += 1;
                }
                FrameTransition::MajorVisualShift(_) => {
                    active.stored_frames += 1;
                    active.visual_shifts += 1;
                }
            }
        }
    }

    /// Returns true if a non-explicit window switch (`stop_auto`) should keep the
    /// underlying screen episode open during the brief-glance grace window.
    pub fn has_warm_episode(&self, now_ms: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| now_ms.saturating_sub(a.last_active_ms) <= self.glance_grace_ms)
    }

    pub fn flush(&mut self) -> Option<EpisodeSnapshot> {
        self.pending_glance = None;
        let closed = self.active.take();
        if let Some(ref c) = closed {
            if self.completed.len() >= 64 {
                self.completed.remove(0);
            }
            self.completed.push(c.clone());
        }
        closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_dirty_markers_unread_badges_pid_and_ide_workspace() {
        let a = normalize_work_context("Code.exe", "● desktop_screen.rs - MemoWeave - Visual Studio Code（4120）");
        let b = normalize_work_context("C:\\Programs\\Code.exe", "kb_store.rs - MemoWeave - Visual Studio Code");
        assert_eq!(a.kind, WorkContextKind::Ide);
        assert_eq!(a.canonical_key, b.canonical_key);
        assert_eq!(a.topic_stem, "MemoWeave");

        let doc1 = normalize_work_context("wps.exe", "*Q4预算评审方案.docx - WPS 文字（8842）");
        let doc2 = normalize_work_context("WPS.EXE", "Q4预算评审方案.docx - WPS 文字");
        assert_eq!(doc1.kind, WorkContextKind::OfficeDoc);
        assert_eq!(doc1.canonical_key, doc2.canonical_key);
        assert_eq!(doc1.topic_stem, "Q4预算评审方案.docx");

        let chat1 = normalize_work_context("Feishu.exe", "(12) 项目沟通群");
        let chat2 = normalize_work_context("feishu.exe", "项目沟通群");
        assert_eq!(chat1.kind, WorkContextKind::Chat);
        assert_eq!(chat1.canonical_key, chat2.canonical_key);
    }

    #[test]
    fn brief_glance_does_not_shatter_episode_while_sustained_switch_transitions() {
        let mut tracker = ScreenEpisodeTracker::new(15_000, 300_000);

        let d1 = tracker.on_window_focus("Code.exe", "main.rs - MemoWeave - Visual Studio Code", 1_000);
        let ep1 = match d1 {
            EpisodeDecision::Transition { started_episode_id, .. } => started_episode_id,
            other => panic!("expected initial transition, got {other:?}"),
        };

        // Brief 5-second glance at WeChat -> held in grace window!
        let d2 = tracker.on_window_focus("WeChat.exe", "(3) 微信", 10_000);
        assert_eq!(d2, EpisodeDecision::HoldDuringGlance { active_episode_id: ep1 });

        // Return to MemoWeave IDE at 15s -> seamlessly continues ep1!
        let d3 = tracker.on_window_focus("Code.exe", "lib.rs - MemoWeave - Visual Studio Code", 15_000);
        assert_eq!(
            d3,
            EpisodeDecision::Continue {
                episode_id: ep1,
                resumed_after_glance: true
            }
        );

        // Sustained switch to WPS Office for >15s -> closes ep1 and starts ep2!
        let d4 = tracker.on_window_focus("wps.exe", "年度总结.docx - WPS Office", 20_000);
        assert_eq!(d4, EpisodeDecision::HoldDuringGlance { active_episode_id: ep1 });
        let d5 = tracker.on_window_focus("wps.exe", "年度总结.docx - WPS Office", 36_000);
        match d5 {
            EpisodeDecision::Transition { closed, started_episode_id, context } => {
                assert_eq!(closed.unwrap().episode_id, ep1);
                assert_ne!(started_episode_id, ep1);
                assert_eq!(context.kind, WorkContextKind::OfficeDoc);
                assert_eq!(context.topic_stem, "年度总结.docx");
            }
            other => panic!("expected transition after grace period, got {other:?}"),
        }
    }
}
