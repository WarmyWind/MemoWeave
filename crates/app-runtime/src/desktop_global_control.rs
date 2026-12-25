//! Root stop preference and fast admission latch. Native owners supply ACKs.
use crate::profile::LocalProfile;
use memoweave_desktop::{AudioStopReceipt, UiError, error};
use memoweave_policy::{GlobalStopPreference, control_fanout::*};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

pub(crate) struct DesktopGlobalControl {
    pub signal: Arc<AtomicBool>,
    book: Mutex<ControlFanout>,
    profile: Arc<LocalProfile>,
    recovery_required: bool,
    save_on_open: bool,
    writer: Mutex<()>,
    saving: AtomicBool,
    saved: AtomicU64,
    failed: AtomicBool,
    view_revision: AtomicU64,
}
fn unavailable() -> UiError {
    error(
        "global_control_unavailable",
        "停止状态暂时无法核对，新工作保持阻止。",
    )
}
/// A closed native command allowlist. Future actions default to blocked until
/// their admission and cancellation semantics are reviewed.
pub(crate) fn allowed_while_stopped(action: &memoweave_desktop::DesktopAction) -> bool {
    let Ok(value) = serde_json::to_value(action) else {
        return false;
    };
    matches!(
        value.get("kind").and_then(|v| v.as_str()),
        Some(
            "get_status"
                | "get_capability_snapshot"
                | "get_notifications"
                | "get_native_drops"
                | "get_onboarding_progress"
                | "get_agent_selection"
                | "get_external_agents"
                | "get_builtin_agent_status"
                | "get_builtin_session"
                | "get_llm_settings"
                | "get_builtin_memory_consent"
                | "get_import_memory_settings"
                | "get_import_memory_progress"
                | "get_import_batch"
                | "get_import_batches"
                | "get_import_batch_progress"
                | "get_import_analysis"
                | "get_document_versions"
                | "get_memory_graph"
                | "get_memory_neighborhood"
                | "read_graph_node"
                | "read_graph_edge"
                | "read_graph_source_media"
                | "kb_list_graph"
                | "kb_build_nodes_chat_context"
                | "kb_query_timeline"
                | "kb_suggest_smart_archive"
                | "kb_export_knowledge"
                | "get_system_reminders"
                | "get_work_task"
                | "list_work_observations"
                | "read_work_observation"
                | "get_screen_capture_status"
                | "get_audio_capture_status"
                | "get_perception_policy"
                | "get_perception_status"
                | "list_running_windows"
                | "get_window_watch_presets"
                | "read_event_keyframe"
                | "snooze_perception_today"
                | "get_work_queue"
                | "list_work_reports"
                | "read_work_report"
                | "get_memory_settings"
                | "get_owner_profile"
                | "get_work_understanding_status"
                | "get_semantic_status"
                | "get_agent_settings"
                | "update_agent_budget"
                | "reset_agent_budget"
                | "get_import_status"
                | "read_source_media"
                | "cancel_external_agent_scan"
                | "cancel_builtin_session"
                | "close_builtin_session"
                | "cancel_llm_probe"
                | "cancel_import_batch"
                | "cancel_work_source_analysis"
                | "cancel_semantic_rebuild"
                | "cancel_imported_work"
                | "cancel_import_file"
                | "close_temporary_import"
                | "stop_audio_input"
                | "pause_audio_input"
                | "pause_screen_capture"
                | "get_capture_control"
                | "get_phone_sync_settings"
                | "start_phone_sync"
                | "stop_phone_sync"
                | "revoke_phone_pairing"
                | "pause_phone_capture"
                | "pause_all_capture"
                | "get_data_settings"
                | "preview_data_deletion"
                | "preview_work_retention"
                | "apply_data_change"
                | "get_data_change"
                | "retry_data_cleanup"
                | "discard_data_preview"
                | "stop_screen_capture"
                | "acknowledge_notification"
                | "dismiss_notification"
                | "timeline_page"
                | "calendar_overview"
                | "timeline_changes"
                | "locate_event"
                | "event_detail"
                | "search_projects"
                | "get_builtin_methods"
                | "chat_read"
                | "chat_close"
                | "list_chat_sessions"
                | "save_chat_session"
                | "delete_chat_session"
                | "get_llm_probe_status"
                | "open_builtin_artifact"
                | "create_encrypted_backup"
                | "verify_encrypted_backup"
                | "restore_encrypted_backup"
                | "get_db_health"
                | "dismiss_restore_notice"
                | "run_db_maintenance"
                | "get_remote_backup_config"
                | "save_remote_backup_config"
                | "test_remote_backup_connection"
                | "upload_encrypted_backup_remote"
                | "list_remote_backups"
                | "download_remote_backup"
                | "get_runtime_distribution_status"
                | "hydrate_runtime_component"
                | "download_and_hydrate_runtime_component"
                | "get_runtime_hydration_progress"
                | "cancel_runtime_hydration"
                | "check_app_update"
                | "download_and_install_update"
                | "get_download_mirror_status"
                | "save_download_mirror_config"
                | "get_system_ergonomics"
                | "save_system_ergonomics"
                | "list_post_meeting_summaries"
                | "dismiss_post_meeting_summary"
                | "get_user_memory_profile"
                | "get_briefing_settings"
                | "list_work_briefings"
                | "dismiss_work_briefing"
                | "get_kb_undo_state"
                | "get_pending_audio_attributions"
                | "get_ui_preferences"
                | "save_ui_preferences"
                | "get_local_mcp_status"
                | "kb_get_node_backlinks"
                | "kb_get_health_report"
                | "list_watched_folders"
                | "get_audio_live_level"
                | "list_voice_bookmarks"
                | "open_local_source_file"
                | "kb_estimate_weave_cost"
                | "kb_get_weave_status"
                | "kb_pause_or_cancel_weave_run"
                | "kb_list_workstreams"
                | "kb_list_weave_insights"
        )
    )
}
pub(crate) fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
pub(crate) struct CaptureStopObservation {
    pub input_stopped: bool,
    pub cleanup_finished: bool,
    pub last_sequence: Option<u64>,
    pub audio_stop_receipt: Option<AudioStopReceipt>,
}
impl DesktopGlobalControl {
    pub fn open(profile: Arc<LocalProfile>) -> Result<Arc<Self>, UiError> {
        let policy = profile.policy();
        let mut migrate_legacy = false;
        let initial = if let Some(preference) = policy.global_stop().map_err(|_| unavailable())? {
            Some(preference)
        } else {
            let legacy = profile
                .protected_document("global-control.aead", "root-global-control-v1")
                .map_err(|_| unavailable())?;
            match legacy.read() {
                Ok(None) => Some(GlobalStopPreference {
                    version: 0,
                    blocked: false,
                }),
                Ok(Some(raw)) => {
                    let preference = serde_json::from_slice::<GlobalStopPreference>(&raw)
                        .ok()
                        .filter(|value| value.is_valid());
                    migrate_legacy = preference.is_some();
                    preference
                }
                Err(_) => None,
            }
        };
        let recovery_required = initial.is_none();
        let saved = initial.unwrap_or(GlobalStopPreference {
            version: 0,
            blocked: true,
        });
        let mut book = ControlFanout::new(saved.version).map_err(|_| unavailable())?;
        if saved.blocked {
            book.stop(now_ms()).map_err(|_| unavailable())?;
        }
        Ok(Arc::new(Self {
            signal: Arc::new(AtomicBool::new(saved.blocked)),
            book: Mutex::new(book),
            profile,
            recovery_required,
            save_on_open: migrate_legacy || saved.blocked,
            writer: Mutex::new(()),
            saving: AtomicBool::new(false),
            saved: AtomicU64::new(saved.version),
            failed: AtomicBool::new(false),
            view_revision: AtomicU64::new(0),
        }))
    }

    pub fn finish_open(self: &Arc<Self>) {
        if self.save_on_open {
            self.persist();
        }
    }
    pub fn blocked(&self) -> bool {
        self.signal.load(Ordering::Acquire)
    }
    pub fn recovery_required(&self) -> bool {
        self.recovery_required
    }
    pub fn applied_stop_operation(&self) -> Result<Option<memoweave_domain::RunId>, UiError> {
        if !self.blocked() {
            return Ok(None);
        }
        let current = self.book.lock().map_err(|_| unavailable())?.snapshot();
        current.operation.map(Some).ok_or_else(unavailable)
    }
    pub fn tickets(&self) -> Result<Vec<StopTicket>, UiError> {
        let mut b = self.book.lock().map_err(|_| unavailable())?;
        if !b.snapshot().blocked {
            return Ok(vec![]);
        }
        b.stop(now_ms()).map_err(|_| unavailable())
    }
    pub fn stop(self: &Arc<Self>) -> Result<Vec<StopTicket>, UiError> {
        self.signal.store(true, Ordering::Release);
        let tickets = {
            let mut book = self.book.lock().map_err(|_| unavailable())?;
            let tickets = book.stop(now_ms()).map_err(|_| unavailable())?;
            self.signal.store(true, Ordering::Release);
            tickets
        };
        self.persist();
        Ok(tickets)
    }
    pub fn observe(&self, ticket: &StopTicket, sequence: Option<u64>) -> Result<(), UiError> {
        self.book
            .lock()
            .map_err(|_| unavailable())?
            .observe(
                ticket,
                memoweave_policy::ObservedState::Stopped,
                sequence,
                now_ms(),
            )
            .map_err(|_| unavailable())?;
        Ok(())
    }
    pub fn while_stopped(&self, signal: impl FnOnce()) -> Result<(), UiError> {
        let book = self.book.lock().map_err(|_| unavailable())?;
        if book.snapshot().blocked && self.blocked() {
            signal();
        }
        Ok(())
    }
    pub fn snapshot(&self) -> Result<(StopSnapshot, &'static str, u64), UiError> {
        let book = self.book.lock().map_err(|_| unavailable())?;
        let mut snapshot = book.snapshot();
        snapshot.blocked = self.blocked();
        let state = if self.recovery_required || self.failed.load(Ordering::Acquire) {
            "failed"
        } else if self.saved.load(Ordering::Acquire) != snapshot.version {
            "saving"
        } else {
            "saved"
        };
        // The book guard serializes both snapshot and sequence allocation.
        // Keep this inside that guard; the UI rejects older observations.
        let revision = self
            .view_revision
            .load(Ordering::Relaxed)
            .checked_add(1)
            .filter(|v| *v <= memoweave_domain::MAX_WIRE_INTEGER)
            .ok_or_else(unavailable)?;
        self.view_revision.store(revision, Ordering::Release);
        Ok((snapshot, state, revision))
    }
    pub fn resume(self: &Arc<Self>, expected: u64) -> Result<bool, UiError> {
        let mut book = self.book.lock().map_err(|_| unavailable())?;
        if self.recovery_required
            || self.saved.load(Ordering::Acquire) != book.snapshot().version
            || self.failed.load(Ordering::Acquire)
        {
            return Ok(false);
        }
        if !book.resume(expected).map_err(|_| unavailable())? {
            return Ok(false);
        }
        // Keep the fast latch closed until the new preference is durable.
        drop(book);
        self.persist();
        Ok(true)
    }
    fn persist(self: &Arc<Self>) {
        if self.recovery_required || self.saving.swap(true, Ordering::AcqRel) {
            return;
        }
        let owner = self.clone();
        let started = std::thread::Builder::new()
            .name("global-control-save".into())
            .spawn(move || {
                let result = (|| {
                    let _writer = owner.writer.lock().map_err(|_| ())?;
                    loop {
                        let s = owner.book.lock().map_err(|_| ())?.snapshot();
                        owner
                            .profile
                            .policy()
                            .persist_global_stop(GlobalStopPreference {
                                version: s.version,
                                blocked: s.blocked,
                            })
                            .map_err(|_| ())?;
                        owner.saved.store(s.version, Ordering::Release);
                        let book = owner.book.lock().map_err(|_| ())?;
                        if book.snapshot().version == s.version {
                            owner.signal.store(s.blocked, Ordering::Release);
                            owner.failed.store(false, Ordering::Release);
                            owner.saving.store(false, Ordering::Release);
                            return Ok::<(), ()>(());
                        }
                    }
                })();
                if result.is_err() {
                    owner.failed.store(true, Ordering::Release);
                    owner.saving.store(false, Ordering::Release);
                }
            });
        if started.is_err() {
            self.failed.store(true, Ordering::Release);
            self.saving.store(false, Ordering::Release);
        }
    }
}
