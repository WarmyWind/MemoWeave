//! Default native composition starts a real profile and gated reader. Capture,
//! model services and the phone listener require their own setup.
use crate::{
    desktop_adapter::TimelineDesktopAdapter,
    lifecycle_authority::RootLifecycleAuthority,
    lifecycle_registry::{LifecycleAuthority, LifecycleModules, RegisteredLifecycle},
    profile::*,
    timeline::*,
    work_registry::RootWorkRegistry,
};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_lifecycle::*;
use memoweave_memory::MemoryRepository;
use memoweave_policy::*;
use memoweave_understanding::{outcomes::OutcomeStore, work_threads::EpisodeStore};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
#[path = "desktop_root_agent.rs"]
mod agent;
#[path = "desktop_root_control.rs"]
mod control;
#[path = "desktop_root_capture_control.rs"]
mod capture_control;
#[path="desktop_root_data_control.rs"]
mod data_control;
#[path = "desktop_root_graph.rs"]
mod graph;
#[path = "desktop_graph_memory.rs"]
mod graph_memory;
#[path = "desktop_graph_reader.rs"]
mod graph_reader;
#[path = "desktop_graph_evidence.rs"]
mod graph_evidence;
#[path = "desktop_graph_neighbors.rs"]
mod graph_neighbors;
#[path = "desktop_root_notifications.rs"]
mod notifications;
#[path = "desktop_root_observations.rs"]
mod observations;
#[path = "desktop_root_owner.rs"]
mod owner;
#[path = "desktop_root_selection.rs"]
mod selection;
#[path = "desktop_root_tasks.rs"]
mod tasks;
#[path = "desktop_root_methods.rs"]
mod methods;
#[path = "desktop_root_reports.rs"]
mod reports;
#[path = "desktop_workspace.rs"]
mod workspace;
#[path = "desktop_people.rs"]
pub(crate) mod people;
#[path = "desktop_root_capabilities.rs"]
mod capabilities;
#[path = "speaker_claim_ops.rs"]
mod speaker_claim_ops;
#[path = "hotword_reapply.rs"]
mod hotword_reapply;
#[path = "desktop_mobile_companion.rs"]
mod mobile_companion;
#[path = "kb_curation.rs"]
pub(crate) mod kb_curation;
#[path = "kb_archive.rs"]
mod kb_archive;
#[path = "kb_graph_ops.rs"]
pub(crate) mod kb_graph_ops;
#[path = "kb_batch_ops.rs"]
mod kb_batch_ops;
#[path = "kb_timeline_ops.rs"]
mod kb_timeline_ops;
#[path = "kb_grooming.rs"]
pub(crate) mod kb_grooming;
#[path = "installed_worker_runtime.rs"]
mod installed_worker_runtime;
#[path = "desktop_root_init.rs"]
mod init;
#[path = "desktop_root_dispatch.rs"]
mod dispatch;
#[path = "desktop_root_search.rs"]
mod search;
#[path = "desktop_root_media.rs"]
mod media;
#[path = "desktop_root_startup.rs"]
mod startup;
pub use startup::{StartupFailure, startup};
#[cfg(test)]
use startup::startup_arguments;

pub use memoweave_lifecycle::retention::source_text_key as text_retention_key;
pub use memoweave_lifecycle::retention::source_binary_key as binary_retention_key;
pub struct DesktopRoot {
    controls:Arc<crate::desktop_global_control::DesktopGlobalControl>,
    startup_cleanup: Mutex<std::collections::BTreeSet<RunId>>,
    phone_sync:crate::desktop_phone_sync::DesktopPhoneSync,
    control_commands:Mutex<()>,
    capture_commands:Mutex<()>,
    capture_control:Mutex<capture_control::CapturePause>,
    capture_admission:Arc<crate::desktop_capture_admission::CaptureAdmission>,
    copy_publisher:Arc<crate::native_copy_publication::NativeCopyPublisher>,
    saved_proofs:Arc<crate::artifact_registration::SavedProofRegistry>,
    managed_backups:Option<Arc<memoweave_lifecycle::managed_backup::ManagedBackups>>,
    data_controls:Mutex<data_control::DataControls>,
    text_expiry:crate::desktop_text_expiry::DesktopTextExpiry,
    task_associations: crate::desktop_task_associations::DesktopTaskAssociations,
    reminders:Option<Arc<crate::desktop_reminders::DesktopReminders>>,
    onboarding: Option<crate::desktop_onboarding::OnboardingStore>,
    drops:Arc<crate::native_drop::NativeDrops>,
    agent_choice: Option<Arc<memoweave_model_gateway::agent_selection::AgentSelectionStore>>,
    agent_switch: Mutex<()>,
    discovery: Arc<crate::desktop_discovery::DesktopDiscovery>,
    llm: Arc<crate::desktop_llm::DesktopLlm>,
    pi: Arc<crate::desktop_pi::DesktopPi>,
    batch_staging: crate::native_batch::BatchStaging,
    notifications: Arc<Mutex<memoweave_notifications::Center>>,
    notice_health: Arc<crate::desktop_notice_health::NoticeHealth>,
    import_analysis: Arc<crate::desktop_import_analysis::DesktopImportAnalysis>,
    import_memory: Arc<crate::desktop_import_memory::DesktopImportMemory>,
    proof: Arc<crate::artifact_registration::SavedProofRegistry>,
    observation_admission: Arc<crate::desktop_observations::ObservationAdmission>,
    profile: Arc<LocalProfile>,
    reader: TimelineDesktopAdapter,
    lifecycle: Arc<DeletionCoordinator>,
    modules: LifecycleModules,
    registered: RegisteredLifecycle,
    works: Arc<RootWorkRegistry>,
    approvals: Arc<RootLifecycleAuthority>,
    imports: Arc<crate::desktop_imports::DesktopImports>,
    index_authority: Arc<crate::desktop_import_index::ImportIndexAuthority>,
    import_activities: Arc<crate::desktop_import_activity::ImportActivities>,
    kb: Arc<crate::kb_store::KbStore>,
    perception: Arc<crate::perception_policy::PerceptionStore>,
    perception_coalescer: Arc<crate::perception_coalescer::PerceptionCoalescer>,
    perception_watcher: Arc<crate::perception_watcher::PerceptionWatcher>,
    event_details: Arc<crate::event_details::EventDetailService>,
    project_feedback: crate::project_feedback::RootProjectFeedbackService,
    speaker_feedback: crate::speaker_feedback::RootSpeakerFeedbackService,
    speaker_voice: Arc<crate::speaker_voice::SpeakerVoice>,
    work: Arc<crate::desktop_work::DesktopWork>,
    semantic: Arc<crate::desktop_semantic::DesktopSemantic>,
    hybrid: Arc<memoweave_retrieval::hybrid::HybridSearch>,
    user_inputs: Arc<crate::native_user_input::NativeUserInputs>,
    audio: Arc<crate::desktop_audio::DesktopAudio>,
    screen: Arc<crate::desktop_screen::DesktopScreen>,
    task_reviews: Mutex<std::collections::BTreeMap<RunId, tasks::PendingReview>>,
    task_edits: Arc<Mutex<()>>,
    method_edits: Mutex<()>,
    method_extraction: Mutex<()>,
    report_engine: memoweave_reporting::ReportEngine,
    report_edits: Mutex<()>,
    graph_media: Mutex<std::collections::BTreeMap<RunId, graph_reader::GraphMedia>>,
    temporary: Arc<crate::temporary_runs::TemporaryRuns>,
    context_builder: Arc<memoweave_retrieval::context_builder::ContextBuilder>,
    chat: Mutex<Option<Arc<crate::chat::RootChatService>>>,
    codex_workspace: crate::chat::CodexWorkspaceState,
    agent: Mutex<Option<crate::desktop_agent::DesktopAgent>>,
    agent_configuration: Mutex<&'static str>,
    agent_state_signal: Arc<(Mutex<u64>, std::sync::Condvar)>,
    agent_state_changed: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
    control_state_changed: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    chat_stream_event: Arc<Mutex<Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>>>,
    mobile_command: Arc<Mutex<Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>>>,
    topics_changed: Mutex<Option<Arc<dyn Fn(&'static [&'static str]) + Send + Sync>>>,
    workspace_navigate: Mutex<Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>>,
    audio_level: Mutex<Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>>,
    audio_activity: Mutex<Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>>,
    shortcuts_changed: Mutex<Option<Arc<dyn Fn(SystemErgonomicsSettings) -> Vec<String> + Send + Sync>>>,
    hydration_progress: Arc<Mutex<RuntimeHydrationProgress>>,
    hydration_cancel: Arc<std::sync::atomic::AtomicBool>,
    verified_update: Mutex<Option<crate::app_updater::VerifiedUpdateCandidate>>,
    ergonomics: Arc<crate::system_ergonomics::SystemErgonomicsStore>,
    ui_preferences: Arc<crate::ui_preferences::UiPreferencesStore>,
    local_mcp: Arc<crate::local_mcp_server::LocalMcpManager>,
    self_weak: std::sync::OnceLock<Weak<DesktopRoot>>,
    remote_backup_scheduler: Mutex<Option<crate::backup_recovery::RemoteBackupScheduler>>,
    work_briefing_scheduler: Mutex<Option<crate::work_briefings::WorkBriefingScheduler>>,
    kb_weave: Arc<crate::kb_weave::KbWeaveManager>,
    kb_undo: Mutex<crate::kb_undo::KbUndoStack>,
    folder_organizer: crate::folder_organizer::FolderOrganizerState,
    pub(crate) chat_sessions_lock: Mutex<()>,
    pub(crate) people_meta_lock: Mutex<()>,
    #[cfg(test)]
    test_external_readonly: Mutex<Option<TestExternalReadonly>>,
}

#[cfg(test)]
pub(crate) struct TestExternalReadonly {
    pub harness_id: &'static str,
    pub model_provider: String,
    pub model: String,
    pub invoker: Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>,
}
fn unavailable() -> UiError {
    error("local_reader_unavailable", "本机工作记录服务未能启动。")
}
pub(crate) fn now() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}

impl DesktopRoot {
    pub(crate) fn is_globally_stopped(&self) -> bool {
        self.controls.blocked()
    }
    pub(crate) fn controls_signal(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.controls.signal.clone()
    }
    pub(crate) fn llm_ref(&self) -> &Arc<crate::desktop_llm::DesktopLlm> {
        &self.llm
    }
    pub(crate) fn kb_weave_ref(&self) -> &Arc<crate::kb_weave::KbWeaveManager> {
        &self.kb_weave
    }
    pub(crate) fn self_weak_arc(&self) -> Weak<DesktopRoot> {
        self.self_weak.get().cloned().unwrap_or_default()
    }
    fn weave_external_provider_allowed(&self, model_provider: &str) -> bool {
        !self.controls.blocked()
            && self.profile.memory_allowed(Stage::QueryDisplay)
            && crate::desktop_agent::allowed(&self.profile, model_provider)
            && crate::agent_background::allowed(&self.profile, model_provider)
    }
    pub(crate) fn weave_prefers_external_agent(&self) -> bool {
        self.agent_choice
            .as_ref()
            .and_then(|s| s.snapshot().ok())
            .is_some_and(|saved| saved.choice.external_binding().is_some())
    }
    pub(crate) fn weave_external_backend_status(&self) -> Option<(String, bool)> {
        let rt = self.agent.lock().ok()?;
        let r = rt.as_ref()?;
        let allowed = self.weave_external_provider_allowed(&r.backend.model_provider);
        let harness_label = match r.harness_id {
            "pi" => "Pi CLI",
            "codex" => "Codex",
            "claude" => "Claude Code",
            "agy" => "Antigravity",
            "hermes" => "Hermes",
            other => other,
        };
        let m = r.backend.model.trim();
        let label = if m.is_empty() {
            harness_label.to_owned()
        } else {
            format!("{harness_label} · {m}")
        };
        Some((label, allowed))
    }
    pub(crate) fn is_agent_switch_in_progress(&self) -> bool {
        self.agent_switch.try_lock().is_err()
    }
    pub(crate) fn weave_external_backend_auth_detail(&self) -> Option<(String, bool, bool)> {
        let rt = self.agent.lock().ok()?;
        let r = rt.as_ref()?;
        let dialog_ok = !self.controls.blocked()
            && self.profile.memory_allowed(Stage::QueryDisplay)
            && crate::desktop_agent::allowed(&self.profile, &r.backend.model_provider);
        let bg_ok =
            dialog_ok && crate::agent_background::allowed(&self.profile, &r.backend.model_provider);
        let harness_label = match r.harness_id {
            "pi" => "Pi CLI",
            "codex" => "Codex",
            "claude" => "Claude Code",
            "agy" => "Antigravity",
            "hermes" => "Hermes",
            other => other,
        };
        let m = r.backend.model.trim();
        let label = if m.is_empty() {
            harness_label.to_owned()
        } else {
            format!("{harness_label} · {m}")
        };
        Some((label, dialog_ok, bg_ok))
    }
    pub(crate) fn weave_external_backend_transport(
        &self,
    ) -> Option<(&'static str, Arc<crate::codex_dispatch::CodexTransport>, bool)> {
        let rt = self.agent.lock().ok()?;
        let r = rt.as_ref()?;
        let allowed = self.weave_external_provider_allowed(&r.backend.model_provider);
        Some((r.harness_id, r.transport.clone(), allowed))
    }
    pub(crate) fn report_external_weave_auth_result(
        &self,
        harness_id: &str,
        succeeded: bool,
        code: Option<&str>,
        detail: Option<&str>,
    ) {
        let updated = if succeeded {
            self.discovery.clear_runtime_auth_override(harness_id)
        } else {
            self.discovery
                .mark_runtime_auth_failure(harness_id, code, detail)
        };
        if updated {
            self.notify_agent_state_changed();
        }
    }
    pub(crate) fn kb_undo_lock(
        &self,
    ) -> Result<
        std::sync::MutexGuard<'_, crate::kb_undo::KbUndoStack>,
        std::sync::PoisonError<std::sync::MutexGuard<'_, crate::kb_undo::KbUndoStack>>,
    > {
        self.kb_undo.lock()
    }
    pub(crate) fn chat_sessions_lock(&self) -> &Mutex<()> {
        &self.chat_sessions_lock
    }
    pub(crate) fn people_meta_lock(&self) -> &Mutex<()> {
        &self.people_meta_lock
    }
    /// Trusted Root adapters only; never returned through WebView IPC.
    pub fn profile(&self) -> &Arc<LocalProfile> {
        &self.profile
    }
    #[cfg(test)]
    pub(crate) fn perception_store_for_test(&self) -> &Arc<crate::perception_policy::PerceptionStore> {
        &self.perception
    }
    #[cfg(test)]
    pub(crate) fn perception_coalescer_for_test(&self) -> &Arc<crate::perception_coalescer::PerceptionCoalescer> {
        &self.perception_coalescer
    }
    #[cfg(test)]
    pub(crate) fn kb_store_for_test(&self) -> &Arc<crate::kb_store::KbStore> {
        &self.kb
    }
    #[cfg(test)]
    pub(crate) fn speaker_voice_for_test(&self) -> &Arc<crate::speaker_voice::SpeakerVoice> {
        &self.speaker_voice
    }
    #[cfg(test)]
    pub(crate) fn screen_for_test(&self) -> &Arc<crate::desktop_screen::DesktopScreen> {
        &self.screen
    }
    #[cfg(test)]
    pub(crate) fn audio_for_test(&self) -> &Arc<crate::desktop_audio::DesktopAudio> {
        &self.audio
    }
    #[cfg(test)]
    pub(crate) fn pi_for_test(&self) -> &Arc<crate::desktop_pi::DesktopPi> {
        &self.pi
    }
    #[cfg(test)]
    pub(crate) fn modules_for_test(&self) -> &LifecycleModules {
        &self.modules
    }
    #[cfg(test)]
    pub(crate) fn proof_for_test(&self) -> &Arc<crate::artifact_registration::SavedProofRegistry> {
        &self.proof
    }
    #[cfg(test)]
    pub(crate) fn imports_for_test(&self) -> &Arc<crate::desktop_imports::DesktopImports> {
        &self.imports
    }
    #[cfg(test)]
    pub(crate) fn observation_admission_for_test(
        &self,
    ) -> &Arc<crate::desktop_observations::ObservationAdmission> {
        &self.observation_admission
    }
    /// Only native adapters may stage a locally selected file. No path crosses IPC.
    pub fn stage_selected_import(
        &self,
        file: crate::native_import::SelectedImport,
    ) -> Result<ImportSelection, UiError> {
        self.imports.staging().stage(file)
    }
    /// Native folder/multiselect boundary; frozen bytes alone grant no adoption.
    pub fn stage_selected_batch(
        &self,
        batch: crate::native_batch::FrozenBatch,
    ) -> Result<BatchSelection, UiError> {
        self.batch_staging.stage(batch)
    }
    pub fn configure_pi_connection_runtime(&self, root: &Path, node: &Path) -> Result<(), UiError> {
        let res = self.llm.configure(root, node);
        if res.is_ok() {
            self.pi.clear_model_unavailable_notice();
        }
        res
    }
    /// Actual gated ING reading for native consumers, with no writable owner.
    pub fn imported_source(
        &self,
        source: &SourceRef,
    ) -> Result<(SourceRecord, RepresentationView), UiError> {
        Ok((
            self.modules
                .sources
                .current(source, &UseScope::LongTerm)
                .map_err(|_| unavailable())?,
            self.modules
                .sources
                .view(source, &UseScope::LongTerm)
                .map_err(|_| unavailable())?,
        ))
    }
    /// Explicit trusted native request; it does not start automatic background
    /// work or permit the WebView to supply a prompt/model/authority callback.
    pub fn organize_imported_memory(
        &self,
        source: &SourceRef,
        revision: &RevisionRef,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<crate::imported_memory::OrganizationReceipt, UiError> {
        if !matches!(
            self.pi.status()?,
            DesktopView::BuiltinAgentStatus { ready: true, .. }
        ) {
            return Err(unavailable());
        }
        crate::imported_memory::OrganizationServices {
            profile: self.profile.clone(),
            llm: self.llm.clone(),
            sources: self.modules.sources.clone(),
            memory: self.modules.memory.clone(),
            works: self.works.clone(),
            episodes: Some(self.modules.episodes.clone()),
            outcomes: Some(self.modules.outcomes.clone()),
            observation_admission: Some(self.observation_admission.clone()),
            proofs: Some(self.proof.clone()),
        }
        .process(source, revision, cancel)
    }
    pub fn read_memory_candidate(
        &self,
        revision: &RevisionRef,
    ) -> Result<memoweave_memory::FactView, UiError> {
        self.modules
            .memory
            .read_fact(revision, &UseScope::LongTerm, false)
            .map_err(|_| unavailable())
    }
    /// Trusted local retrieval port. Source text still passes current POL/LIF,
    /// retention and exact source-revision checks inside the real RET owner.
    pub fn observed_episode(
        &self,
        id: EntityId,
    ) -> Result<memoweave_understanding::episodes::EpisodeView, UiError> {
        self.modules
            .episodes
            .episode(id, &UseScope::LongTerm)
            .map_err(|_| unavailable())
    }
    pub fn search_work_text(
        &self,
        text: &str,
    ) -> Result<memoweave_retrieval::fulltext::FulltextResult, UiError> {
        let first = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let search = |epochs| {
            self.modules.lexical.search(&memoweave_retrieval::fulltext::FulltextQuery {
                query: memoweave_retrieval::QuerySpec {
                    schema_version: 1,
                    query_id: RunId::new(),
                    revision: 1,
                    text: text.into(),
                    event_refs: vec![],
                    project_hint: None,
                    period: None,
                    known_at: None,
                    use_scope: UseScope::LongTerm,
                },
                processing_epochs: epochs,
                limit: 20,
            })
        };
        let result = search(first.epochs.clone());
        let result = if matches!(
            result,
            Err(memoweave_retrieval::RetrievalError::Stale | memoweave_retrieval::RetrievalError::Unavailable)
        ) {
            self.local_read_reissue(&first).map_or(result, |stamp| search(stamp.epochs))
        } else {
            result
        };
        result.map_err(|_| unavailable())
    }

    /// Reissue only a local read which exposed no result, through the current
    /// admission gates. Agent turns, old evidence and dependent jobs keep their
    /// original revisions.
    fn local_read_reissue(
        &self,
        first: &memoweave_policy::PolicyCacheStamp,
    ) -> Option<memoweave_policy::PolicyCacheStamp> {
        let latest = self.profile.policy().cache_stamp().ok()?;
        let next_policy = first.epochs.policy.checked_add(1)?;
        (latest.service_boot == first.service_boot
            && latest.epochs.policy == next_policy
            && latest.epochs.deletion == first.epochs.deletion
            && latest.epochs.deletion == self.lifecycle.deletion_epoch()
            && !self.controls.blocked()
            && !self.startup_cleanup_pending()
            && self.profile.memory_allowed(Stage::QueryDisplay))
            .then_some(latest)
    }
    /// R1 view belongs to the exact native selection; serialized run IDs cannot
    /// change its scope or make it available as long-term data.
    pub fn temporary_import_source(
        &self,
        id: RunId,
    ) -> Result<(SourceRecord, RepresentationView), UiError> {
        self.imports.temporary_source(id)
    }
    /// Native local component installation; no path or provider over IPC.
    pub fn configure_import_speech(&self, root: &Path, python: PathBuf) -> Result<(), UiError> {
        self.imports.speech.configure(root, python.clone())?;
        self.speaker_voice.configure(root, &python);
        Ok(())
    }
    pub fn configure_work_understanding(
        &self,
        root: &Path,
        python: PathBuf,
    ) -> Result<(), UiError> {
        self.work.configure(root, python)
    }
    pub fn configure_semantic_retrieval(
        &self,
        root: &Path,
        python: PathBuf,
    ) -> Result<(), UiError> {
        self.semantic.configure(root, python)
    }
    /// Native process selection; serialized PID values cannot mint a choice.
    pub fn stage_audio_process(&self, pid: u32) -> Result<AudioInputOption, UiError> {
        self.audio.select_process(pid)
    }
    pub fn configure_screen_capture(&self, worker: &Path) -> Result<(), UiError> {
        self.screen.configure(worker)?;
        self.pi.configure_window_reader(worker, &self.imports)
    }
    pub fn configure_window_controls(&self, worker:&Path)->Result<(),UiError>{
        self.pi.configure_window_controls(worker)
    }
    pub fn stage_screen_window(&self, hwnd: u64) -> Result<ScreenWindowOption, UiError> {
        self.screen.select_window(hwnd)
    }
    /// Local semantic retrieval; no Agent or external-route permission required.
    pub fn search_work_semantic(
        &self,
        text: &str,
        limit: u32,
    ) -> Result<memoweave_retrieval::semantic::SemanticResult, UiError> {
        let first = self.profile.policy().cache_stamp().ok();
        let result = self.semantic.search(text, limit, first.clone());
        if result.as_ref().is_err_and(|failure| failure.code == "semantic_unavailable")
            && let Some(stamp) = first.as_ref().and_then(|stamp| self.local_read_reissue(stamp))
        {
            return self.semantic.search(text, limit, Some(stamp));
        }
        result
    }
    pub fn imported_work_candidates(
        &self,
        source: &SourceRef,
        revision: &RevisionRef,
    ) -> Result<Vec<WorkCandidatePreview>, UiError> {
        self.work.read_candidates(source, revision)
    }
    /// Native local component installation; no path or provider over IPC.
    pub fn configure_image_text(&self, root: &Path, python: PathBuf) -> Result<(), UiError> {
        if !root.is_absolute() || !python.is_absolute() {
            return Err(unavailable());
        }
        let provider = memoweave_model_gateway::LocalProvider::open(
            memoweave_model_gateway::config_for_install(root, python, "ocr"),
        )
        .map_err(|_| error("image_text_unavailable", "本地图片文字识别组件未能验证。"))?;
        self.imports.install_ocr(Arc::new(provider))
    }
    /// Native Root composition only; these objects are never serialized to IPC.
    pub fn work_registry(&self) -> &Arc<RootWorkRegistry> {
        &self.works
    }
    pub fn lifecycle_authority(&self) -> &Arc<RootLifecycleAuthority> {
        &self.approvals
    }
    pub fn lifecycle_ready(&self) -> bool {
        self.registered.registry.participants().count() == 9
            && self.registered.registry.participants().all(|p| {
                let c = p.capabilities();
                c.contract_version == 2
                    && c.dependencies
                    && c.invalidate
                    && c.cleanup
                    && c.export
                    && c.reassess
            })
    }
    pub(super) fn startup_cleanup_pending(&self) -> bool {
        self.startup_cleanup.lock().map_or(true, |pending| !pending.is_empty())
    }

    pub(super) fn acknowledge_startup_cleanup(&self, progress: &DeletionProgress) -> Result<(), UiError> {
        if !progress.local_complete {
            return Ok(());
        }
        let mut pending = self.startup_cleanup.lock().map_err(|_| unavailable())?;
        if pending.contains(&progress.operation_id) && pending.len() == 1 && !self.controls.blocked() {
            self.works.resume().map_err(|_| unavailable())?;
        }
        pending.remove(&progress.operation_id);
        Ok(())
    }
    fn memory_settings(&self) -> Result<DesktopView, UiError> {
        let policy = self.profile.policy();
        let stamp = policy
            .cache_stamp()
            .map_err(|_| error("settings_unavailable", "资料状态正在恢复，请稍后重试。"))?;
        if stamp.epochs.deletion != self.lifecycle.deletion_epoch() {
            return Err(error(
                "settings_unavailable",
                "资料状态正在恢复，请稍后重试。",
            ));
        }
        let enabled = self.profile.memory_allowed(Stage::Persist)
            && self.profile.memory_allowed(Stage::QueryDisplay);
        let work_days = self
            .profile
            .retention()
            .policy()
            .map_err(|_| unavailable())?
            .work_days;
        if !policy.cache_is_current(&stamp) {
            return Err(error("settings_changed", "设置已变化，请刷新后重试。"));
        }
        Ok(DesktopView::MemorySettings {
            settings: MemorySettings {
                enabled,
                policy_revision: stamp.epochs.policy,
                cleanup_pending: self.works.is_draining().map_err(|_| unavailable())?
                    && self.works.active_count().map_err(|_| unavailable())? > 0
                    || (!self.profile.memory_allowed(Stage::QueryDisplay)
                        && (!self.audio.quiescent() || !self.screen.quiescent())),
                work_days,
            },
        })
    }
    fn set_memory_settings(&self, enabled: bool, expected: u64) -> Result<DesktopView, UiError> {
        let policy = self.profile.policy();
        let snapshot = policy.snapshot().map_err(|_| unavailable())?;
        if snapshot.epochs.policy != expected
            || snapshot.epochs.deletion != self.lifecycle.deletion_epoch()
        {
            return Err(error("settings_changed", "设置已变化，请刷新后重试。"));
        }
        if enabled
            && self.profile.memory_allowed(Stage::Persist)
            && self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return self.memory_settings();
        }
        if !enabled {
            self.audio.disarm_proactive();
            self.audio.restrict();
            self.screen.restrict();
            self.clear_capture_pause_for_memory_disable();
        }
        let mut grants = snapshot.grants;
        // Only the explicit profile-wide memory resource is managed here.
        // Preserve per-source and unrelated capture/external/Agent grants.
        for grant in &mut grants {
            if grant.permission == Permission::Memory && grant.use_scope == UseScope::LongTerm {
                grant.resources.remove(&memory_resource());
            }
        }
        grants.retain(|g| !g.resources.is_empty());
        if enabled {
            grants.push(Grant {
                id: GrantId::new(),
                permission: Permission::Memory,
                resources: std::collections::BTreeSet::from([memory_resource()]),
                purposes: std::collections::BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: std::collections::BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            crate::agent_background::extend(&mut grants, &memory_resource());
        }
        let change = policy.replace_grants(
            expected,
            grants,
            if enabled {
                "user-enable-profile-memory"
            } else {
                "user-disable-profile-memory"
            },
        );
        self.invalidate_chat()?;
        self.context_builder
            .invalidate()
            .map_err(|_| unavailable())?;
        self.modules
            .context
            .invalidate_all()
            .map_err(|_| unavailable())?;
        self.modules
            .semantic
            .invalidate_vector_cache()
            .map_err(|_| unavailable())?;
        match self.works.cancel_all_and_wait(Duration::from_millis(500)) {
            Ok(()) | Err(crate::work_registry::WorkError::Pending) => {}
            Err(_) => return Err(unavailable()),
        }
        change.map_err(|_| error("settings_changed", "设置未能完成，请刷新并核对当前状态。"))?;
        if enabled {
            self.text_expiry.wake();
            self.semantic.schedule_auto_sync();
            self.audio.try_auto_arm_proactive();
        }
        if !enabled && let Some(reminders)=&self.reminders {reminders.restrict_sources();}
        if !enabled {
            self.notify_control_state_changed();
        }
        self.perception_watcher.wake();
        self.memory_settings()
    }
    /// Trusted native privacy adapter; not an exposed WebView or Agent tool.
    /// Builds its selection from actual ING metadata, including when memory
    /// display is disabled. UI preview/copy-impact presentation is separate.
    pub fn delete_source(&self, source: &SourceRef) -> Result<DeletionProgress, UiError> {
        let _changes = self.data_controls.try_lock().map_err(|_| unavailable())?;
        let identity = self
            .modules
            .sources
            .lifecycle_identity(source)
            .map_err(|_| unavailable())?;
        let epochs = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?
            .epochs;
        let inventory = ScopeInventory {
            revision: self
                .profile
                .storage()
                .memory_seq()
                .map_err(|_| unavailable())?
                .max(1),
            epochs,
            sources: vec![SourceMembership {
                source: source.clone(),
                use_scope: Some(identity.use_scope),
                canonical_group: identity.canonical_group,
                event_ids: vec![],
            }],
            copies: self.managed_backups.as_ref().and_then(|backups| backups.copies(memoweave_domain::ports::LifecycleArtifacts::AllArtifacts).ok()).unwrap_or_default(),
        };
        let preview = inventory
            .preview(
                RunId::new(),
                LifecycleSelector::OneSource {
                    source: source.clone(),
                },
            )
            .map_err(|_| unavailable())?;
        let approval = self
            .approvals
            .approve(&preview, memoweave_domain::ports::LifecycleAction::Delete)
            .map_err(|_| unavailable())?;
        let mut progress = self
            .lifecycle
            .begin(&inventory, &preview, &approval)
            .map_err(|_| unavailable())?;
        // LIF's invalidator must never wait on STO. Synchronize POL outside that
        // callback, then retry exact durable cleanup under the current epoch.
        self.profile
            .policy()
            .adopt_deletion_epoch(self.lifecycle.deletion_epoch())
            .map_err(|_| unavailable())?;
        if !progress.local_complete {
            progress = self
                .lifecycle
                .resume(progress.operation_id)
                .map_err(|_| unavailable())?;
        }
        if progress.local_complete {
            self.sync_imported_doc_timeline_entries();
            self.semantic.refresh_after_deletion();
        }
        self.invalidate_backup_copies(&progress.copies);
        Ok(progress)
    }
    /// Scoped read for trusted Root services; this does not expose the owning
    /// repository or a catalog write command to the WebView.
    pub fn entity(
        &self,
        id: EntityId,
    ) -> Result<memoweave_memory::EntityRevision, memoweave_memory::MemoryError> {
        self.modules.memory.entity(id)
    }
    pub(super) fn notify_control_state_changed(&self) {
        let callback = self
            .control_state_changed
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(cb) = callback {
            cb();
        }
    }
    pub(super) fn emit_mobile_command(&self, payload: serde_json::Value) {
        let callback = self
            .mobile_command
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(cb) = callback {
            cb(payload);
        }
    }
    pub(crate) fn hydration_progress_slot(&self) -> &Arc<Mutex<RuntimeHydrationProgress>> {
        &self.hydration_progress
    }
    pub(crate) fn hydration_cancel_flag(&self) -> &Arc<std::sync::atomic::AtomicBool> {
        &self.hydration_cancel
    }
    pub(crate) fn record_verified_update(
        &self,
        candidate: Option<crate::app_updater::VerifiedUpdateCandidate>,
    ) {
        if let Ok(mut slot) = self.verified_update.lock() {
            *slot = candidate;
        }
    }
    pub(crate) fn verified_update_candidate(
        &self,
    ) -> Option<crate::app_updater::VerifiedUpdateCandidate> {
        self.verified_update.lock().ok().and_then(|slot| slot.clone())
    }
    pub(crate) fn ergonomics_store(&self) -> &crate::system_ergonomics::SystemErgonomicsStore {
        &self.ergonomics
    }
    pub(crate) fn ui_preferences_store(&self) -> &crate::ui_preferences::UiPreferencesStore {
        &self.ui_preferences
    }
    pub(crate) fn local_mcp_manager(&self) -> &crate::local_mcp_server::LocalMcpManager {
        &self.local_mcp
    }
    pub(crate) fn self_weak_ref(&self) -> Option<Weak<DesktopRoot>> {
        self.self_weak.get().cloned()
    }
    pub(crate) fn emit_workspace_navigate(&self, payload: serde_json::Value) {
        let callback = self
            .workspace_navigate
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(cb) = callback {
            cb(payload);
        }
    }
    pub(crate) fn build_app_control_retrieval_config(
        &self,
    ) -> crate::kb_retrieval_bridge::RetrievalBridgeConfig {
        let epochs = self
            .profile
            .policy()
            .cache_stamp()
            .ok()
            .map(|s| s.epochs);
        let ds = self.semantic.clone();
        let sem_search: crate::kb_retrieval_bridge::BridgeSemanticSearchFn =
            Arc::new(move |q: &str, lim: usize| {
                ds.search(q, lim.clamp(1, 64) as u32, None)
                    .map(|r| r.hits)
                    .unwrap_or_default()
            });
        let prof = self.profile.clone();
        let allow_visual = self.perception.policy().allow_visual_chat_context;
        let turn_visuals = allow_visual.then(|| {
            Arc::new(Mutex::new(crate::visual_context::TurnVisualsDir::new(
                self.profile.directory(),
                RunId::new(),
            )))
        });
        crate::kb_retrieval_bridge::RetrievalBridgeConfig {
            sources: self.modules.sources.clone(),
            memory: Some(self.modules.memory.clone()),
            kb: Some(self.kb.clone()),
            fulltext: Some(self.modules.lexical.clone()),
            semantic: Some(self.modules.semantic.clone()),
            semantic_search: Some(sem_search),
            processing_epochs: epochs,
            retrieval_scope: if self.profile.memory_allowed(Stage::QueryDisplay) {
                UseScope::LongTerm
            } else {
                UseScope::RunOnly { run_id: RunId::new() }
            },
            permit_source: Arc::new(move |_record| prof.memory_allowed(Stage::QueryDisplay)),
            allowed_source_ids: None,
            max_calls: 16,
            allow_visual_chat_context: allow_visual,
            perception: Some(self.perception.clone()),
            turn_visuals,
            app_control_root: self.self_weak_ref(),
            allow_high_risk: false,
        }
    }
    pub(crate) fn kb_store_ref(&self) -> &crate::kb_store::KbStore {
        &self.kb
    }
    pub(crate) fn batch_staging_ref(&self) -> &crate::native_batch::BatchStaging {
        &self.batch_staging
    }
    pub(crate) fn imports_ref(&self) -> &Arc<crate::desktop_imports::DesktopImports> {
        &self.imports
    }
    pub(crate) fn audio_active_bookmark_context(&self) -> Option<(String, u64)> {
        self.audio.active_capture_bookmark_context()
    }
    pub(crate) fn perception_coalescer_active_audio_entry_id(&self) -> Option<EntityId> {
        self.perception_coalescer.active_audio_entry_id()
    }
    pub(crate) fn import_batch_source_keys(&self, batch_entity_id: EntityId) -> Vec<String> {
        let Ok(run_id) = RunId::try_from(batch_entity_id.as_uuid()) else {
            return Vec::new();
        };
        let Ok(batch) = self.imports.display_batch(run_id) else {
            return Vec::new();
        };
        batch
            .items
            .into_iter()
            .filter(|i| i.metadata.is_some())
            .map(|i| i.source.idempotency_key())
            .collect()
    }
    pub(crate) fn outcome_timeline_items_in_window(
        &self,
        start_date: chrono::NaiveDate,
        end_date: chrono::NaiveDate,
        now_utc: chrono::DateTime<chrono::Utc>,
    ) -> Vec<(EntityId, RunId, String, String, String)> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Vec::new();
        }
        let Ok(stamp) = self.profile.policy().cache_stamp() else {
            return Vec::new();
        };
        let Some(next_day) = end_date.succ_opt() else {
            return Vec::new();
        };
        let zone = chrono_tz::Asia::Shanghai;
        let to_mark = |d: chrono::NaiveDate| -> Option<TimeMark> {
            use chrono::TimeZone;
            let dt = d.and_hms_opt(0, 0, 0)?;
            let at = zone.from_local_datetime(&dt).earliest()?;
            Some(TimeMark {
                utc: at.to_utc(),
                original_timezone: zone.to_string(),
                uncertainty_ms: 0,
            })
        };
        let (Some(start), Some(end)) = (to_mark(start_date), to_mark(next_day)) else {
            return Vec::new();
        };
        let range = TimeRange { start, end };
        let now_mark = TimeMark {
            utc: now_utc.max(chrono::Utc::now()),
            original_timezone: zone.to_string(),
            uncertainty_ms: 0,
        };
        let Ok(snap) =
            self.modules
                .outcomes
                .snapshot_event_ids(&UseScope::LongTerm, Some(&range), &now_mark)
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ptr in snap.matched {
            let Ok(ev) = self
                .modules
                .outcomes
                .event(ptr.id, &UseScope::LongTerm, &stamp.epochs)
            else {
                continue;
            };
            let occurred_utc = match &ev.occurred {
                OccurrenceTime::Known { at } => Some(at.utc),
                OccurrenceTime::Interval { range } => Some(range.start.utc),
                _ => None,
            };
            let Some(at_utc) = occurred_utc else {
                continue;
            };
            let local_date = at_utc.with_timezone(&zone).date_naive();
            if local_date < start_date || local_date > end_date {
                continue;
            }
            let title = ev.contribution.extent.trim().to_owned();
            if title.is_empty() {
                continue;
            }
            let body = ev
                .event
                .evidence
                .iter()
                .find_map(|f| f.exact_quote.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                .unwrap_or("")
                .to_owned();
            out.push((
                ev.id,
                ev.command.logical_action,
                local_date.format("%Y-%m-%d").to_string(),
                title,
                body,
            ));
        }
        out
    }
    pub(crate) fn notify_topics_changed(&self, topics: &'static [&'static str]) {
        let callback = self
            .topics_changed
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(cb) = callback {
            cb(topics);
        }
    }
    pub(crate) fn apply_native_shortcuts(&self, settings: &SystemErgonomicsSettings) -> Vec<String> {
        let callback = self
            .shortcuts_changed
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(cb) = callback {
            cb(settings.clone())
        } else {
            Vec::new()
        }
    }
    #[doc(hidden)]
    pub fn set_phone_active_receipt_ttl_for_test(&self, ttl: Duration) {
        self.phone_sync.set_active_receipt_ttl(ttl);
    }
}
impl DesktopRoot {
    fn import_workers_stopped(&self) -> bool {
        self.import_analysis.stopped() && self.import_memory.stopped()
    }
    fn local_owners_quiescent(&self) -> bool {
        self.audio.quiescent()
            && self.screen.quiescent()
            && self.works.active_count().ok() == Some(0)
            && self.pi.control_quiescent()
            && self.llm.control_quiescent()
            && self.imports.control_quiescent()
            && self.kb_weave.quiescent()
    }
    fn restrict_local_before_exit(&self) {
        // Phase 1: fire ALL non-blocking stop/cancel signals immediately so every background
        // worker, audio/screen capture, LLM session, and weave run unwinds in parallel.
        let _ = self.works.suspend();
        self.kb_weave.signal_exit_stop_nonblocking();
        self.audio.restrict();
        self.screen.restrict();
        self.pi.request_global_stop();
        self.llm.request_global_stop();
        self.imports.request_global_stop();
        self.llm.cancel();
        let _ = self.invalidate_chat();
        self.phone_sync.stop_processing();
        self.import_analysis.stop();
        self.import_memory.stop();
        self.copy_publisher.close_all();
        self.imports.stop_batches();
        self.signal_agent_state();

        // Phase 2: join blocking workers & tear down schedulers/sockets after Phase 1 signals.
        self.kb_weave.request_stop();
        let remote_sched = self
            .remote_backup_scheduler
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let briefing_sched = self
            .work_briefing_scheduler
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        drop(remote_sched);
        drop(briefing_sched);
        self.stop_local_mcp_if_running();
        self.perception_watcher.stop();
        self.task_associations.stop();
        self.phone_sync.close();
        if let Some(reminders) = &self.reminders {
            reminders.stop();
        }
        self.notice_health.stop();
    }
}
impl Drop for DesktopRoot {
    fn drop(&mut self) {
        self.restrict_local_before_exit();
        let timeout = Duration::from_millis(500);
        let expires = std::time::Instant::now() + timeout;
        let _ = self.works.cancel_all_and_wait(timeout);
        while !self.import_workers_stopped() && std::time::Instant::now() < expires {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(all(test, windows))]
#[path = "desktop_imported_memory_tests.rs"]
mod imported_memory_tests;

#[cfg(all(test, windows))]
#[path = "desktop_tool_broker_tests.rs"]
mod tool_broker_tests;
#[cfg(all(test, windows))]
#[path = "desktop_original_tests.rs"]
mod original_tests;
#[cfg(all(test, windows))]
#[path = "desktop_control_tests.rs"]
mod control_tests;
#[cfg(all(test, windows))]
#[path = "desktop_document_tests.rs"]
mod document_tests;
#[cfg(all(test, windows))]
#[path = "desktop_session_journal_tests.rs"]
mod session_journal_tests;
#[cfg(all(test, windows))]
#[path = "desktop_processing_tests.rs"]
mod processing_tests;
#[cfg(all(test, windows))]
#[path = "desktop_question_scope_tests.rs"]
mod question_scope_tests;
#[cfg(test)]
#[path = "desktop_native_drop_tests.rs"]
mod native_drop_tests;
#[cfg(test)]
#[path = "desktop_native_drop_reopen_tests.rs"]
mod native_drop_reopen_tests;
#[cfg(test)]
#[path = "desktop_related_fault_tests.rs"]
mod related_fault_tests;
#[cfg(test)]
#[path = "desktop_document_busy_tests.rs"]
mod document_busy_tests;
#[cfg(test)]
#[path = "desktop_three_modal_reopen_tests.rs"]
mod three_modal_reopen_tests;
#[cfg(test)]
#[path = "desktop_work_cancel_tests.rs"]
mod work_cancel_tests;
#[cfg(test)]
#[path = "desktop_preflight_error_tests.rs"]
mod preflight_error_tests;
#[cfg(test)]
#[path = "desktop_single_journal_tests.rs"]
mod single_journal_tests;

#[cfg(test)]
#[path = "desktop_reminder_tests.rs"]
mod reminder_tests;
#[cfg(all(test, windows))]
#[path = "desktop_phone_work_tests.rs"]
mod phone_work_tests;
#[cfg(test)]
#[path="desktop_copy_publication_tests.rs"]
mod copy_publication_tests;
#[cfg(all(test,windows))]
#[path="desktop_preparation_tests.rs"]
mod preparation_tests;
#[cfg(all(test,windows))]
#[path="desktop_global_control_tests.rs"]
mod global_control_tests;
#[cfg(test)]
#[path="desktop_capture_control_tests.rs"]
mod capture_control_tests;
#[cfg(test)]
#[path = "desktop_capture_link_tests.rs"]
mod capture_link_tests;
#[cfg(all(test, windows))]
#[path = "desktop_speaker_review_tests.rs"]
mod speaker_review_tests;
#[cfg(test)]
#[path = "kb_tests.rs"]
mod kb_tests;
#[cfg(test)]
#[path = "desktop_root_tests.rs"]
mod tests;

#[cfg(test)]
mod exit_lifecycle_tests {
    use super::*;
    use memoweave_desktop::DesktopCore;
    use std::time::{Duration, Instant};

    #[test]
    fn native_stop_before_exit_stops_background_schedulers_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();

        assert!(
            root.remote_backup_scheduler.lock().unwrap().is_some(),
            "remote_backup_scheduler must start on DesktopRoot::open"
        );
        assert!(
            root.work_briefing_scheduler.lock().unwrap().is_some(),
            "work_briefing_scheduler must start on DesktopRoot::open"
        );

        let started = Instant::now();
        root.native_stop_before_exit()
            .expect("native_stop_before_exit should cleanly stop local owners and schedulers");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "native_stop_before_exit took too long: {:?}",
            started.elapsed()
        );
        assert!(
            root.remote_backup_scheduler.lock().unwrap().is_none(),
            "remote_backup_scheduler must be taken and joined before process exit"
        );
        assert!(
            root.work_briefing_scheduler.lock().unwrap().is_none(),
            "work_briefing_scheduler must be taken and joined before process exit"
        );

        // Second call + Drop must remain idempotent and prompt.
        let second = Instant::now();
        root.native_stop_before_exit()
            .expect("repeated native_stop_before_exit must be idempotent");
        assert!(second.elapsed() < Duration::from_secs(2));
        let drop_started = Instant::now();
        drop(root);
        assert!(drop_started.elapsed() < Duration::from_secs(2));
    }
}
