//! Live background enforcement of PerceptionPolicy (schedules, snooze,
//! foreground-window watchlist, and periodic auto-archive).
//! Zero-tokio: single `std::thread` using `Condvar::wait_timeout(1.5s)`.
use crate::{
    desktop_audio::DesktopAudio,
    desktop_capture_admission::CaptureAdmission,
    desktop_llm::DesktopLlm,
    desktop_screen::DesktopScreen,
    kb_store::KbStore,
    perception_coalescer::{AutoCaptureContext, run_auto_archive_at},
    perception_policy::{
        PerceptionChannel, PerceptionStore, REDACTED_WINDOW_TITLE, evaluate_schedule,
        foreground_window, is_window_denied, match_window_rule,
    },
    profile::LocalProfile,
};
use memoweave_desktop::PerceptionStatus;
use memoweave_policy::Stage;
use std::{
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

const TICK_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Default, Clone)]
struct LiveState {
    audio_slept_by_policy: bool,
    screen_slept_by_policy: bool,
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    foreground_process: Option<String>,
    foreground_title: Option<String>,
    last_auto_archive_day: Option<String>,
    last_audio_state: String,
    last_screen_state: String,
    last_matched_id: Option<String>,
    last_dual_track: memoweave_desktop::MeetingDualTrackStatus,
}

pub(crate) struct WatcherDeps {
    pub profile: Arc<LocalProfile>,
    pub admission: Arc<CaptureAdmission>,
    pub perception: Arc<PerceptionStore>,
    pub audio: Arc<DesktopAudio>,
    pub screen: Arc<DesktopScreen>,
    pub llm: Arc<DesktopLlm>,
    pub kb: Arc<KbStore>,
    pub on_change: Arc<dyn Fn() + Send + Sync>,
    pub on_meeting_ended: Arc<dyn Fn(crate::system_ergonomics::FinishedMeetingSession) + Send + Sync>,
}

pub(crate) struct PerceptionWatcher {
    deps: Arc<WatcherDeps>,
    live: Arc<Mutex<LiveState>>,
    stop: Arc<AtomicBool>,
    signal: Arc<(Mutex<u64>, Condvar)>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl PerceptionWatcher {
    pub fn start(deps: WatcherDeps) -> Arc<Self> {
        let deps = Arc::new(deps);
        let live = Arc::new(Mutex::new(LiveState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let signal = Arc::new((Mutex::new(0u64), Condvar::new()));
        // Apply initial schedule flags synchronously before background ticks begin.
        Self::sync_schedule_flags(&deps);
        let watcher = Arc::new(Self {
            deps,
            live,
            stop,
            signal,
            thread: Mutex::new(None),
        });
        let weak: Weak<Self> = Arc::downgrade(&watcher);
        let handle = std::thread::Builder::new()
            .name("perception-policy-watcher".into())
            .spawn(move || {
                let mut seen_gen = 0u64;
                loop {
                    let Some(this) = weak.upgrade() else { break };
                    if this.stop.load(Ordering::Acquire) {
                        break;
                    }
                    this.tick();
                    let (lock, cv) = &*this.signal;
                    let guard = match lock.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    if *guard == seen_gen && !this.stop.load(Ordering::Acquire) {
                        let (next_g, _) = match cv.wait_timeout(guard, TICK_INTERVAL) {
                            Ok(v) => v,
                            Err(e) => e.into_inner(),
                        };
                        seen_gen = *next_g;
                    } else {
                        seen_gen = *guard;
                    }
                }
            })
            .ok();
        if let Ok(mut slot) = watcher.thread.lock() {
            *slot = handle;
        }
        watcher
    }

    pub fn wake(&self) {
        Self::sync_schedule_flags(&self.deps);
        let (lock, cv) = &*self.signal;
        if let Ok(mut g) = lock.lock() {
            *g = g.wrapping_add(1);
            cv.notify_all();
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let (lock, cv) = &*self.signal;
        if let Ok(mut g) = lock.lock() {
            *g = g.wrapping_add(1);
            cv.notify_all();
        }
        if let Ok(mut slot) = self.thread.lock()
            && let Some(handle) = slot.take()
        {
            let _ = handle.join();
        }
    }

    fn sync_schedule_flags(deps: &WatcherDeps) {
        let policy = deps.perception.policy();
        let now = chrono::Local::now();
        let a = evaluate_schedule(&policy, now, PerceptionChannel::Audio);
        let s = evaluate_schedule(&policy, now, PerceptionChannel::Screen);
        deps.audio.set_schedule_allowed(a.active);
        deps.screen.set_schedule_allowed(s.active);
    }

    pub fn tick(&self) {
        let d = &self.deps;
        let policy = d.perception.policy();
        let now = chrono::Local::now();
        let memory_ok = d.profile.memory_allowed(Stage::Persist)
            && d.profile.memory_allowed(Stage::QueryDisplay);
        let capture_ok = d.admission.capture_allowed();

        let audio_eval = evaluate_schedule(&policy, now, PerceptionChannel::Audio);
        let screen_eval = evaluate_schedule(&policy, now, PerceptionChannel::Screen);
        d.audio.set_schedule_allowed(audio_eval.active);
        d.screen.set_schedule_allowed(screen_eval.active);

        let mut slept_audio = self.live.lock().map(|l| l.audio_slept_by_policy).unwrap_or(false);
        if !audio_eval.active {
            if d.audio.pause_proactive_for_policy() {
                slept_audio = true;
            }
        } else if memory_ok && capture_ok {
            if slept_audio {
                slept_audio = false;
                d.audio.resume_proactive_for_policy();
            } else if d.audio.is_proactive_enabled()
                && !d.audio.is_any_active()
                && !d.audio.is_manually_paused()
                && !d.audio.is_proactive_disarmed()
            {
                d.audio.try_auto_arm_proactive();
            }
        }
        if let Some(finished) = d
            .audio
            .sync_meeting_dual_track(&policy, memory_ok && capture_ok && audio_eval.active)
        {
            (d.on_meeting_ended)(finished);
        }

        let mut slept_screen = self.live.lock().map(|l| l.screen_slept_by_policy).unwrap_or(false);
        let mut matched_id = None;
        let mut matched_label = None;
        let mut fg_proc = None;
        let mut fg_title = None;

        if !screen_eval.active || !memory_ok || !capture_ok {
            let _ = d.screen.stop_auto();
            if !screen_eval.active && d.screen.pause_for_policy() {
                slept_screen = true;
            }
        } else {
            if slept_screen {
                slept_screen = false;
                d.screen.resume_for_policy();
            }
            if policy.watchlist_enabled {
                if let Some(fg) = foreground_window() {
                    let denied = fg.is_self || is_window_denied(&policy, &fg.process_name, &fg.title);
                    fg_proc = Some(fg.process_name.clone());
                    fg_title = Some(if denied {
                        REDACTED_WINDOW_TITLE.to_owned()
                    } else {
                        fg.title.clone()
                    });
                    if !denied
                        && let Some(m) = match_window_rule(&policy, &fg.process_name, &fg.title)
                    {
                        matched_id = Some(m.rule_id.clone());
                        matched_label = Some(m.rule_label.clone());
                        if !d.screen.is_manual_running() && !d.screen.is_auto_running_hwnd(fg.hwnd) {
                            let _ = d.screen.start_auto_window(
                                fg.hwnd,
                                AutoCaptureContext {
                                    rule_id: m.rule_id,
                                    rule_label: m.rule_label,
                                    process_name: fg.process_name,
                                    window_title: fg.title,
                                    capture_text: m.capture_text,
                                    capture_images: m.capture_images,
                                    auto_project_id: m.auto_project_id,
                                },
                            );
                        }
                    } else {
                        let _ = d.screen.stop_auto();
                    }
                } else {
                    let _ = d.screen.stop_auto();
                }
            } else {
                let _ = d.screen.stop_auto();
            }
        }

        if policy.auto_archive_enabled && memory_ok {
            let today = now.format("%Y-%m-%d").to_string();
            let already = self
                .live
                .lock()
                .ok()
                .is_some_and(|l| l.last_auto_archive_day.as_deref() == Some(today.as_str()));
            if !already {
                let _ = run_auto_archive_at(
                    &d.kb,
                    policy.auto_archive_after_days,
                    now.to_utc().timestamp_millis(),
                );
                if let Ok(mut l) = self.live.lock() {
                    l.last_auto_archive_day = Some(today);
                }
            }
        }

        if let Ok(mut l) = self.live.lock() {
            l.audio_slept_by_policy = slept_audio;
            l.screen_slept_by_policy = slept_screen;
            l.matched_rule_id = matched_id;
            l.matched_rule_label = matched_label;
            l.foreground_process = fg_proc;
            l.foreground_title = fg_title;
        }
        let snap = self.status_snapshot();
        let changed = self.live.lock().is_ok_and(|mut l| {
            let diff = l.last_audio_state != snap.audio_state
                || l.last_screen_state != snap.screen_state
                || l.last_matched_id != snap.matched_window_rule_id
                || l.last_dual_track != snap.meeting_dual_track;
            if diff {
                l.last_audio_state = snap.audio_state.clone();
                l.last_screen_state = snap.screen_state.clone();
                l.last_matched_id = snap.matched_window_rule_id.clone();
                l.last_dual_track = snap.meeting_dual_track.clone();
            }
            diff
        });
        if changed {
            (d.on_change)();
        }
    }

    pub fn status_snapshot(&self) -> PerceptionStatus {
        let d = &self.deps;
        let policy = d.perception.policy();
        let now = chrono::Local::now();
        let now_ms = now.to_utc().timestamp_millis();
        let memory_ok = d.profile.memory_allowed(Stage::Persist)
            && d.profile.memory_allowed(Stage::QueryDisplay);
        let capture_ok = d.admission.capture_allowed();
        let audio_eval = evaluate_schedule(&policy, now, PerceptionChannel::Audio);
        let screen_eval = evaluate_schedule(&policy, now, PerceptionChannel::Screen);
        let snoozed = policy.snooze_until_ms.is_some_and(|u| now_ms < u);
        let live = self.live.lock().map(|l| l.clone()).unwrap_or_default();

        let audio_state = if !memory_ok {
            "off"
        } else if snoozed {
            "snoozed"
        } else if !audio_eval.active {
            "sleeping_schedule"
        } else if !capture_ok {
            "paused"
        } else if d.audio.is_any_active() {
            "active"
        } else if d.audio.is_manually_paused() {
            "paused"
        } else {
            "off"
        };

        let screen_state = if !memory_ok {
            "off"
        } else if snoozed {
            "snoozed"
        } else if !screen_eval.active {
            "sleeping_schedule"
        } else if !capture_ok {
            "paused"
        } else if d.screen.is_any_running() {
            "active"
        } else if d.screen.is_paused() {
            "paused"
        } else if policy.watchlist_enabled {
            "waiting_window"
        } else {
            "off"
        };

        let audio_next_transition_ms = audio_eval.next_transition_ms;
        let screen_next_transition_ms = screen_eval.next_transition_ms;
        let next_transition_ms = match (audio_next_transition_ms, screen_next_transition_ms) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let audio_active_schedule_label = audio_eval.active_rule_label;
        let screen_active_schedule_label = screen_eval.active_rule_label;
        let active_schedule_label = audio_active_schedule_label
            .clone()
            .or_else(|| screen_active_schedule_label.clone());

        PerceptionStatus {
            audio_state: audio_state.into(),
            screen_state: screen_state.into(),
            active_schedule_label,
            next_transition_ms,
            audio_next_transition_ms,
            screen_next_transition_ms,
            audio_active_schedule_label,
            screen_active_schedule_label,
            matched_window_rule_id: live.matched_rule_id,
            matched_window_rule_label: live.matched_rule_label,
            foreground_process: live.foreground_process,
            foreground_title: live.foreground_title,
            snooze_until_ms: policy.snooze_until_ms.filter(|u| now_ms < *u),
            vision_ready: d.llm.vision_ready(),
            meeting_dual_track: d.audio.meeting_dual_track_status(),
        }
    }
}

impl Drop for PerceptionWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}
