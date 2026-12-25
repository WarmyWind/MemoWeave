//! Deliverable 5: Compile-time Exhaustive `DesktopAction` Coverage Guard,
//! Function Calling vs MCP Schema Parity Verification, and End-to-End AppControl Tests.
//!
//! ENGINEERING RULE (enforced at compile time):
//! `classify_desktop_action` matches EVERY variant of `memoweave_desktop::DesktopAction`
//! WITHOUT a wildcard `_ =>` arm. Adding any new `DesktopAction` variant will fail
//! compilation here until it is either:
//!   1. Registered in `AppControlRegistry` (`CoveredByTool("memoweave_...")`), OR
//!   2. Explicitly justified as non-AI / internal UI plumbing (`InternalOrNonAi("...")`).
use crate::{
    app_control_registry::{AppControlRegistry, RiskTier, app_control_resource},
    desktop_migration::MigrationDesktop,
    desktop_root::DesktopRoot,
    kb_retrieval_bridge::RetrievalBridgeHandle,
    kb_scoped_export::clean_display_path,
    kb_store::{StoredKbEdge, StoredKbNode, StoredTimelineEntry},
    local_mcp_server::LOCAL_MCP_DISCOVERY_FILE,
    ui_preferences::UI_PREFERENCES_FILE,
};
use memoweave_agent_host::ToolBroker;
use memoweave_desktop::{
    DesktopAction, DesktopCore, DesktopView, IpcRequest, PrimaryMigrationCommand, UiPreferences,
};
use memoweave_domain::{EntityId, RunId};
use memoweave_policy::session_permissions::{BackendToolControl, SessionMode};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActionControlMapping {
    CoveredByTool(&'static str),
    InternalOrNonAi(&'static str),
}

/// Compile-time exhaustive guard over ALL `DesktopAction` variants (NO `_ =>` wildcard!).
#[allow(dead_code)]
fn classify_desktop_action(action: &DesktopAction) -> ActionControlMapping {
    use ActionControlMapping::*;
    match action {
        // ---- UI Preferences & Appearance ----
        DesktopAction::GetUiPreferences {} | DesktopAction::SaveUiPreferences { .. } => {
            CoveredByTool("memoweave_ui_preferences")
        }

        // ---- Knowledge Export ----
        DesktopAction::KbExportKnowledge { .. } | DesktopAction::ExportKbMarkdownVault { .. } => {
            CoveredByTool("memoweave_export_knowledge")
        }

        // ---- Knowledge Base Query (ReadOnly) ----
        DesktopAction::KbListGraph { .. }
        | DesktopAction::KbQueryTimeline { .. }
        | DesktopAction::KbBuildNodesChatContext { .. }
        | DesktopAction::QuickSearch { .. }
        | DesktopAction::GetMemoryGraph { .. }
        | DesktopAction::GetMemoryNeighborhood { .. }
        | DesktopAction::ReadGraphNode { .. }
        | DesktopAction::ReadGraphEdge { .. }
        | DesktopAction::ListPeople { .. }
        | DesktopAction::TimelinePage { .. }
        | DesktopAction::CalendarOverview { .. }
        | DesktopAction::LocateEvent { .. }
        | DesktopAction::EventDetail { .. }
        | DesktopAction::SearchProjects { .. }
        | DesktopAction::ListWorkObservations { .. }
        | DesktopAction::ReadWorkObservation { .. }
        | DesktopAction::ReadObservationSources { .. }
        | DesktopAction::KbGetNodeBacklinks { .. }
        | DesktopAction::KbGetHealthReport {}
        | DesktopAction::ListWatchedFolders {}
        | DesktopAction::ListVoiceBookmarks { .. }
        | DesktopAction::KbGetDailyDigest { .. }
        | DesktopAction::KbListOpenCommitments { .. }
        | DesktopAction::KbEstimateWeaveCost { .. }
        | DesktopAction::KbGetWeaveStatus { .. }
        | DesktopAction::KbListWorkstreams { .. }
        | DesktopAction::KbListWeaveInsights { .. } => CoveredByTool("memoweave_kb_query"),

        // ---- Knowledge Base Management (ReversibleLocal + kb_undo) ----
        DesktopAction::KbCreateNode { .. }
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
        | DesktopAction::KbCreateTimelineEntry { .. }
        | DesktopAction::KbUpdateTimelineEntry { .. }
        | DesktopAction::KbDeleteTimelineEntry { .. }
        | DesktopAction::KbRestoreTimelineEntry { .. }
        | DesktopAction::KbCompleteCommitment { .. }
        | DesktopAction::KbSmartCurateGraph {}
        | DesktopAction::KbSmartCurateTimeline { .. }
        | DesktopAction::KbArchiveItems { .. }
        | DesktopAction::KbUnarchiveItems { .. }
        | DesktopAction::KbSuggestSmartArchive {}
        | DesktopAction::KbApplySmartArchive { .. }
        | DesktopAction::ListKbGroomProposals { .. }
        | DesktopAction::RunKbGrooming { .. }
        | DesktopAction::ResolveKbGroomProposal { .. }
        | DesktopAction::GetKbUndoState {}
        | DesktopAction::UndoKbAction {}
        | DesktopAction::RedoKbAction {}
        | DesktopAction::RunAutoArchiveNow {}
        | DesktopAction::ConfirmPersonCandidate { .. }
        | DesktopAction::KbLinkMention { .. }
        | DesktopAction::ReassignAudioProject { .. }
        | DesktopAction::KbStartWeaveRun { .. }
        | DesktopAction::KbResumeWeaveRun { .. }
        | DesktopAction::KbPauseOrCancelWeaveRun { .. }
        | DesktopAction::KbResolveWeaveInsight { .. } => CoveredByTool("memoweave_kb_manage"),

        // ---- Tasks & Notifications ----
        DesktopAction::GetWorkQueue { .. }
        | DesktopAction::GetWorkTask { .. }
        | DesktopAction::GetNotifications {}
        | DesktopAction::AcknowledgeNotification { .. }
        | DesktopAction::GetSystemReminders { .. }
        | DesktopAction::SetSystemReminders { .. }
        | DesktopAction::DismissSystemReminder { .. }
        | DesktopAction::OpenSystemReminder { .. } => CoveredByTool("memoweave_tasks_and_notices"),

        // ---- Capture & Perception ----
        DesktopAction::GetCaptureControl {}
        | DesktopAction::PauseAllCapture {}
        | DesktopAction::ResumePausedCapture { .. }
        | DesktopAction::GetPerceptionPolicy {}
        | DesktopAction::SavePerceptionPolicy { .. }
        | DesktopAction::GetPerceptionStatus {}
        | DesktopAction::ListRunningWindows {}
        | DesktopAction::GetWindowWatchPresets {}
        | DesktopAction::SnoozePerceptionToday {}
        | DesktopAction::ClearPerceptionSnooze {}
        | DesktopAction::ListScreenWindows {}
        | DesktopAction::GetScreenCaptureStatus {}
        | DesktopAction::StartScreenWindow { .. }
        | DesktopAction::StopScreenCapture {}
        | DesktopAction::PauseScreenCapture {}
        | DesktopAction::ResumeScreenCapture { .. }
        | DesktopAction::ListAudioInputs {}
        | DesktopAction::GetAudioCaptureStatus {}
        | DesktopAction::StartAudioInput { .. }
        | DesktopAction::StartIsolatedVoiceInput { .. }
        | DesktopAction::StopAudioInput { .. }
        | DesktopAction::PauseAudioInput { .. }
        | DesktopAction::ResumeAudioInput { .. }
        | DesktopAction::SetProactiveAudio { .. }
        | DesktopAction::PreviewHotwordCorrection { .. }
        | DesktopAction::ListHotwordSuggestions {}
        | DesktopAction::AcceptHotwordSuggestion { .. }
        | DesktopAction::DismissHotwordSuggestion { .. }
        | DesktopAction::ReapplyHotwordsRecent { .. }
        | DesktopAction::CleanupShortNoiseAudio {}
        | DesktopAction::GetPendingAudioAttributions {}
        | DesktopAction::ResolveAudioAttribution { .. }
        | DesktopAction::GetAudioLiveLevel {}
        | DesktopAction::RunMicSelfCheck { .. }
        | DesktopAction::AddVoiceBookmark { .. }
        | DesktopAction::DeleteVoiceBookmark { .. } => {
            CoveredByTool("memoweave_capture_and_perception")
        }

        // ---- App Settings, Profile, Briefings, Retention, Semantic & Folder Analysis ----
        DesktopAction::GetOwnerProfile {}
        | DesktopAction::SetOwnerProfile { .. }
        | DesktopAction::GetSystemErgonomics {}
        | DesktopAction::SaveSystemErgonomics { .. }
        | DesktopAction::GetUserMemoryProfile {}
        | DesktopAction::SaveUserMemoryProfile { .. }
        | DesktopAction::GetBriefingSettings {}
        | DesktopAction::SaveBriefingSettings { .. }
        | DesktopAction::ListWorkBriefings { .. }
        | DesktopAction::GenerateWorkBriefing { .. }
        | DesktopAction::RefineWorkBriefing { .. }
        | DesktopAction::DismissWorkBriefing { .. }
        | DesktopAction::GetDataSettings { .. }
        | DesktopAction::SetRetentionDays { .. }
        | DesktopAction::GetSemanticStatus {}
        | DesktopAction::RebuildSemanticIndex { .. }
        | DesktopAction::CancelSemanticRebuild {}
        | DesktopAction::RetryImportItem { .. }
        | DesktopAction::AnalyzeFolderForImport { .. }
        | DesktopAction::AddWatchedFolder { .. }
        | DesktopAction::RemoveWatchedFolder { .. }
        | DesktopAction::ScanWatchedFolder { .. } => CoveredByTool("memoweave_app_settings"),

        // ---- Agents, Models, Telemetry, Budget & Local MCP ----
        DesktopAction::GetAgentSelection {}
        | DesktopAction::GetExternalAgents {}
        | DesktopAction::ScanExternalAgents {}
        | DesktopAction::CancelExternalAgentScan {}
        | DesktopAction::GetLlmSettings {}
        | DesktopAction::GetLlmProbeStatus {}
        | DesktopAction::GetUsageTelemetry { .. }
        | DesktopAction::GetAgentSettings {}
        | DesktopAction::UpdateAgentBudget { .. }
        | DesktopAction::ResetAgentBudget { .. }
        | DesktopAction::GetLocalMcpStatus {}
        | DesktopAction::SetLocalMcpEnabled { .. }
        | DesktopAction::GetBuiltinAgentStatus {} => CoveredByTool("memoweave_agent_and_models"),

        // ---- Phone Sync ----
        DesktopAction::GetPhoneSyncSettings {}
        | DesktopAction::StartPhoneSync { .. }
        | DesktopAction::StopPhoneSync {}
        | DesktopAction::CreatePhonePairCode {}
        | DesktopAction::GrantPhoneCapture { .. }
        | DesktopAction::PausePhoneCapture { .. } => CoveredByTool("memoweave_phone_sync"),

        // ---- Workspace Routing ----
        DesktopAction::RunWorkspaceCommand { .. } => CoveredByTool("memoweave_workspace_navigate"),

        // ---- Internal / Non-AI Plumbing & Human-Only Security Boundaries ----
        // 1. UI boot, onboarding wizard, health polling, and timeline incremental polling
        DesktopAction::GetStatus {}
        | DesktopAction::GetCapabilitySnapshot {}
        | DesktopAction::GetOnboardingProgress {}
        | DesktopAction::SaveOnboardingProgress { .. }
        | DesktopAction::TimelineChanges { .. }
        | DesktopAction::TakeSystemNotificationActivation {}
        | DesktopAction::ProbeSystemNotifications {} => {
            InternalOrNonAi("UI shell lifecycle, onboarding wizard, and polling heartbeat")
        }

        // 2. Active chat transport, session CRUD, streaming & built-in Pi session loop (AI cannot recursively drive its own turn loop)
        DesktopAction::ChatSend { .. }
        | DesktopAction::ChatSendWithInputs { .. }
        | DesktopAction::ChatSendWithHistory { .. }
        | DesktopAction::ChatRead { .. }
        | DesktopAction::ChatClose { .. }
        | DesktopAction::ChatRequery { .. }
        | DesktopAction::ListChatSessions {}
        | DesktopAction::SaveChatSession { .. }
        | DesktopAction::DeleteChatSession { .. }
        | DesktopAction::DecideCodexApproval { .. }
        | DesktopAction::OpenBuiltinSession {}
        | DesktopAction::GetBuiltinSession { .. }
        | DesktopAction::SendBuiltinMessage { .. }
        | DesktopAction::SendScopedBuiltinMessage { .. }
        | DesktopAction::SendBuiltinMethod { .. }
        | DesktopAction::RequeryBuiltinMessage { .. }
        | DesktopAction::RetryBuiltinPreparation { .. }
        | DesktopAction::SetBuiltinSessionMode { .. }
        | DesktopAction::CancelBuiltinSession { .. }
        | DesktopAction::CloseBuiltinSession { .. }
        | DesktopAction::DecideBuiltinTool { .. }
        | DesktopAction::ChooseBuiltinVersions { .. }
        | DesktopAction::ChooseRelatedProcessing { .. }
        | DesktopAction::OpenBuiltinArtifact { .. } => {
            InternalOrNonAi("Interactive chat turn/approval transport (human-driven, non-recursive)")
        }

        // 3. Native OS file/folder pickers, drag-and-drop staging & raw base64/binary media chunk streaming
        DesktopAction::GetNativeDrops {}
        | DesktopAction::ClaimBuiltinDrop { .. }
        | DesktopAction::ClaimChatDrop { .. }
        | DesktopAction::AttachDroppedFile { .. }
        | DesktopAction::AttachBuiltinDroppedFile { .. }
        | DesktopAction::DiscardNativeDrop { .. }
        | DesktopAction::ChooseBuiltinDocument { .. }
        | DesktopAction::AdoptBuiltinDocument { .. }
        | DesktopAction::RemoveBuiltinDocument { .. }
        | DesktopAction::ListBuiltinWindows { .. }
        | DesktopAction::SelectBuiltinWindow { .. }
        | DesktopAction::WithdrawBuiltinWindow { .. }
        | DesktopAction::ChooseImportFile {}
        | DesktopAction::GetImportStatus {}
        | DesktopAction::AdoptImportFile { .. }
        | DesktopAction::CancelImportFile { .. }
        | DesktopAction::CloseTemporaryImport { .. }
        | DesktopAction::DiscardImportFile { .. }
        | DesktopAction::ChooseImportBatch { .. }
        | DesktopAction::GetImportBatch { .. }
        | DesktopAction::DiscardImportBatch { .. }
        | DesktopAction::AdoptImportBatch { .. }
        | DesktopAction::GetImportBatches {}
        | DesktopAction::GetImportBatchProgress { .. }
        | DesktopAction::GetImportAnalysis { .. }
        | DesktopAction::GetDocumentVersions { .. }
        | DesktopAction::RetryImportAnalysis { .. }
        | DesktopAction::CancelImportBatch { .. }
        | DesktopAction::RetryImportBatch { .. }
        | DesktopAction::GetImportMemoryProgress { .. }
        | DesktopAction::RetryImportMemory { .. }
        | DesktopAction::ChooseCodexWorkspace {}
        | DesktopAction::ClearCodexWorkspace {}
        | DesktopAction::PickLocalFolder { .. }
        | DesktopAction::ChooseFolderForImport { .. }
        | DesktopAction::ExecuteFolderImportPlan { .. }
        | DesktopAction::ImportKbMarkdownVault { .. }
        | DesktopAction::ReadSourceMedia { .. }
        | DesktopAction::ReadSourceMediaChunk { .. }
        | DesktopAction::ReadGraphSourceMedia { .. }
        | DesktopAction::ReadEventKeyframe { .. }
        | DesktopAction::AnalyzeEventImageNow { .. } => {
            InternalOrNonAi("Native OS file dialog, drag-drop staging, or raw binary media streaming")
        }

        // 4. Interactive OAuth browser dances, API key secrets, external URL launch & agent binary binding
        DesktopAction::SelectAgent { .. }
        | DesktopAction::SaveLlmSettings { .. }
        | DesktopAction::ProbeLlmConnection { .. }
        | DesktopAction::CancelLlmProbe {}
        | DesktopAction::ListPiProviders {}
        | DesktopAction::DetectPiLocalAuth {}
        | DesktopAction::ImportPiCliAuth {}
        | DesktopAction::StartPiOauthLogin { .. }
        | DesktopAction::GetPiOauthStatus {}
        | DesktopAction::SubmitPiOauthInput { .. }
        | DesktopAction::CancelPiOauthLogin { .. }
        | DesktopAction::LogoutPiProvider { .. }
        | DesktopAction::LaunchExternalAgentReauth { .. }
        | DesktopAction::OpenExternalUrl { .. }
        | DesktopAction::OpenLocalSourceFile { .. }
        | DesktopAction::SetCodexExecutionMode { .. }
        | DesktopAction::SetAgentSettings { .. }
        | DesktopAction::SetAgentBackground { .. }
        | DesktopAction::GetBuiltinMemoryConsent {}
        | DesktopAction::SetBuiltinMemoryConsent { .. }
        | DesktopAction::GetImportMemorySettings {}
        | DesktopAction::SetImportMemorySettings { .. }
        | DesktopAction::GetMemorySettings {}
        | DesktopAction::SetMemorySettings { .. } => {
            InternalOrNonAi("Human-only credential, OAuth login, or global egress/memory trust boundary")
        }

        // 5. Global Emergency Stop, destructive data wipe tokens, encrypted backups, migration & self-updater
        DesktopAction::GetGlobalControl {}
        | DesktopAction::EmergencyStop {}
        | DesktopAction::ResumeGlobalWork { .. }
        | DesktopAction::DecidePhonePairing { .. }
        | DesktopAction::RevokePhonePairing { .. }
        | DesktopAction::PreviewDataDeletion { .. }
        | DesktopAction::PreviewWorkRetention { .. }
        | DesktopAction::PreviewManagedBackup { .. }
        | DesktopAction::ReviewManagedBackup { .. }
        | DesktopAction::PrimaryMigration { .. }
        | DesktopAction::ApplyDataChange { .. }
        | DesktopAction::GetDataChange { .. }
        | DesktopAction::RetryDataCleanup { .. }
        | DesktopAction::DiscardDataPreview { .. }
        | DesktopAction::CreateEncryptedBackup { .. }
        | DesktopAction::VerifyEncryptedBackup { .. }
        | DesktopAction::RestoreEncryptedBackup { .. }
        | DesktopAction::GetDbHealth {}
        | DesktopAction::DismissRestoreNotice {}
        | DesktopAction::RunDbMaintenance {}
        | DesktopAction::GetRemoteBackupConfig {}
        | DesktopAction::SaveRemoteBackupConfig { .. }
        | DesktopAction::TestRemoteBackupConnection {}
        | DesktopAction::UploadEncryptedBackupRemote { .. }
        | DesktopAction::ListRemoteBackups {}
        | DesktopAction::DownloadRemoteBackup { .. }
        | DesktopAction::GetRuntimeDistributionStatus {}
        | DesktopAction::HydrateRuntimeComponent { .. }
        | DesktopAction::DownloadAndHydrateRuntimeComponent { .. }
        | DesktopAction::GetRuntimeHydrationProgress {}
        | DesktopAction::CancelRuntimeHydration {}
        | DesktopAction::CheckAppUpdate { .. }
        | DesktopAction::DownloadAndInstallUpdate { .. }
        | DesktopAction::GetDownloadMirrorStatus { .. }
        | DesktopAction::SaveDownloadMirrorConfig { .. } => {
            InternalOrNonAi("Human-only emergency kill-switch, destructive wipe token, backup key, or binary updater")
        }

        // 6. Two-phase interactive review/preview workflows, voiceprint biometrics, work methods, reports & post-meeting cards
        DesktopAction::GetBuiltinMethods { .. }
        | DesktopAction::GetPreparationExamples { .. }
        | DesktopAction::ExtractBuiltinMethod { .. }
        | DesktopAction::RecordPreparationExample { .. }
        | DesktopAction::RecordPreparationException { .. }
        | DesktopAction::SaveBuiltinMethod { .. }
        | DesktopAction::ReviewBuiltinMethod { .. }
        | DesktopAction::ListWorkReports { .. }
        | DesktopAction::ReadWorkReport { .. }
        | DesktopAction::CreatePreviousMonthReport { .. }
        | DesktopAction::CreateScopedWorkReport { .. }
        | DesktopAction::RefreshReportBasis { .. }
        | DesktopAction::ApplyReportBasis { .. }
        | DesktopAction::EditReportText { .. }
        | DesktopAction::ExportWorkReport { .. }
        | DesktopAction::DeleteWorkReport { .. }
        | DesktopAction::ArchiveWorkReport { .. }
        | DesktopAction::PreviewTaskCandidate { .. }
        | DesktopAction::ApplyTaskCandidate { .. }
        | DesktopAction::ControlWorkTask { .. }
        | DesktopAction::SetWorkTaskDeadline { .. }
        | DesktopAction::ProcessWorkSource { .. }
        | DesktopAction::CancelWorkSourceAnalysis { .. }
        | DesktopAction::GetWorkUnderstandingStatus {}
        | DesktopAction::CancelImportedWork { .. }
        | DesktopAction::ProcessImportedWork { .. }
        | DesktopAction::PreviewProjectReview { .. }
        | DesktopAction::ApplyProjectReview { .. }
        | DesktopAction::SearchSpeakerPeople { .. }
        | DesktopAction::CreateSpeakerPerson { .. }
        | DesktopAction::PreviewSpeakerReview { .. }
        | DesktopAction::ApplySpeakerReview { .. }
        | DesktopAction::PreviewVoiceEnrollment { .. }
        | DesktopAction::ApplyVoiceEnrollment { .. }
        | DesktopAction::SuggestVoicePerson { .. }
        | DesktopAction::GetVoiceProfiles { .. }
        | DesktopAction::RevokeVoiceProfile { .. }
        | DesktopAction::ClaimAudioSpeaker { .. }
        | DesktopAction::UpdateAudioTranscriptUnit { .. }
        | DesktopAction::ListPostMeetingSummaries {}
        | DesktopAction::DismissPostMeetingSummary { .. }
        | DesktopAction::MaterializePostMeetingSummary { .. }
        | DesktopAction::RefinePostMeetingSummary { .. } => {
            InternalOrNonAi("Human-verified two-phase review token, biometric voiceprint consent, or direct UI editor flow")
        }
    }
}

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, memoweave_desktop::UiError> {
    ask_core(root, action)
}

fn ask_core(
    core: &dyn DesktopCore,
    action: DesktopAction,
) -> Result<DesktopView, memoweave_desktop::UiError> {
    core.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}

fn open_enabled_root() -> (tempfile::TempDir, Arc<DesktopRoot>) {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else {
        panic!("expected MemorySettings");
    };
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();
    (dir, root)
}

fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    bearer_token: Option<&str>,
    body: Option<&str>,
) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let auth_hdr = bearer_token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let body_bytes = body.unwrap_or("").as_bytes();
    let req = if method == "GET" {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_hdr}\r\n")
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{auth_hdr}Content-Length: {}\r\n\r\n{}",
            body_bytes.len(),
            body.unwrap_or("")
        )
    };
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    let raw = out.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("{}");
    (
        status,
        serde_json::from_str(raw).unwrap_or_else(|_| json!({ "raw": raw })),
    )
}

fn http_post(addr: SocketAddr, path: &str, bearer_token: &str, body: Value) -> (u16, Value) {
    let raw = body.to_string();
    http_request(addr, "POST", path, Some(bearer_token), Some(&raw))
}

#[test]
fn app_control_registry_has_10_valid_tools_and_exhaustive_action_coverage() {
    let tools = AppControlRegistry::all_tools();
    assert_eq!(tools.len(), 10, "expected exactly 10 cohesive domain tools");
    let tool_names: BTreeSet<&str> = tools.iter().map(|t| t.name).collect();
    assert_eq!(tool_names.len(), 10, "tool names must be unique");
    for t in &tools {
        assert!(t.name.starts_with("memoweave_"));
        assert!(t.name.len() <= 64);
        assert!(!t.description.trim().is_empty() && t.description.len() <= 2048);
        assert_eq!(t.input_schema["type"], "object");
        assert!(t.input_schema["properties"].is_object());
    }
    // Verify representative actions across every registered tool map cleanly to real tools
    let samples = [
        DesktopAction::GetUiPreferences {},
        DesktopAction::KbExportKnowledge {
            scope: "all".into(),
            format: "markdown".into(),
            archive_mode: Default::default(),
            project_id: None,
            target_path: None,
        },
        DesktopAction::KbListGraph {
            query: Default::default(),
        },
        DesktopAction::UndoKbAction {},
        DesktopAction::GetNotifications {},
        DesktopAction::PauseAllCapture {},
        DesktopAction::GetOwnerProfile {},
        DesktopAction::GetLocalMcpStatus {},
        DesktopAction::GetPhoneSyncSettings {},
        DesktopAction::RunWorkspaceCommand {
            text: "open settings".into(),
            event: None,
        },
        DesktopAction::EmergencyStop {},
    ];
    let mut covered_tools = BTreeSet::new();
    for action in &samples {
        match classify_desktop_action(action) {
            ActionControlMapping::CoveredByTool(name) => {
                assert!(
                    tool_names.contains(name),
                    "DesktopAction mapped to unregistered tool: {name}"
                );
                covered_tools.insert(name);
            }
            ActionControlMapping::InternalOrNonAi(reason) => {
                assert!(!reason.trim().is_empty());
            }
        }
    }
    assert_eq!(
        covered_tools, tool_names,
        "every registered AppControl tool must be covered by DesktopAction mapping"
    );
}

#[test]
fn fc_tool_broker_and_mcp_http_tools_list_have_100_percent_schema_parity() {
    let (_dir, root) = open_enabled_root();
    let weak = Arc::downgrade(&root);
    let (regs, resolvers) = AppControlRegistry::build_tool_registrations(weak.clone());
    let profile = root.profile().clone();
    let mut broker = ToolBroker::new(
        regs,
        Arc::new(move || profile.policy().cache_stamp().ok().map(|s| s.epochs)),
    )
    .unwrap();
    for (name, resolver) in resolvers {
        broker = broker.with_impact_resolver(name, resolver);
    }

    // Start real HTTP bridge wired to DesktopRoot
    let mut cfg = root.build_app_control_retrieval_config();
    cfg.app_control_root = Some(weak);
    let bridge = RetrievalBridgeHandle::start(cfg).unwrap();
    let tok = bridge.spec().token;

    // 1. Unauthorized GET /v1/tools/list -> 401
    let (unauth_code, _) = http_request(bridge.addr(), "GET", "/v1/tools/list", None, None);
    assert_eq!(unauth_code, 401);

    // 2. Bearer-authorized GET /v1/tools/list -> 200
    let (code, mcp_payload) = http_request(bridge.addr(), "GET", "/v1/tools/list", Some(&tok), None);
    assert_eq!(code, 200);
    let mcp_tools = mcp_payload["tools"].as_array().unwrap();
    assert_eq!(mcp_tools.len(), 10);

    // 3. Compare FC ToolBroker descriptors vs MCP /v1/tools/list 1-for-1
    let fc_descriptors = broker.descriptors();
    let fc_tools = fc_descriptors.as_array().unwrap();
    assert_eq!(fc_tools.len(), 10);

    let fc_map: BTreeMap<String, (&str, &Value)> = fc_tools
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap().to_owned(),
                (t["description"].as_str().unwrap(), &t["parameters"]),
            )
        })
        .collect();
    let mcp_map: BTreeMap<String, (&str, &Value)> = mcp_tools
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap().to_owned(),
                (t["description"].as_str().unwrap(), &t["inputSchema"]),
            )
        })
        .collect();

    assert_eq!(
        fc_map.keys().collect::<Vec<_>>(),
        mcp_map.keys().collect::<Vec<_>>(),
        "FC and MCP tool name sets MUST match identically"
    );
    for (name, (fc_desc, fc_schema)) in &fc_map {
        let (mcp_desc, mcp_schema) = mcp_map.get(name).unwrap();
        assert_eq!(fc_desc, mcp_desc, "description mismatch for {name}");
        assert_eq!(
            fc_schema, mcp_schema,
            "JSON Schema mismatch between FC ToolBroker and MCP /v1/tools/list for {name}"
        );
    }
}

#[test]
fn app_control_e2e_ui_preferences_export_navigate_emergency_stop_and_approval() {
    let (dir, root) = open_enabled_root();
    let topics_log: Arc<Mutex<Vec<Vec<&'static str>>>> = Arc::new(Mutex::new(Vec::new()));
    let tl = topics_log.clone();
    root.native_topics_changed(Arc::new(move |topics| {
        tl.lock().unwrap().push(topics.to_vec());
    }));
    let nav_log: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let nl = nav_log.clone();
    root.native_workspace_navigate(Arc::new(move |payload| {
        nl.lock().unwrap().push(payload);
    }));

    // Seed KG projects, neighbor person, edge, and timeline entry for scoped export testing
    let kb = root.kb_store_for_test();
    kb.upsert_node(&StoredKbNode {
        id: "proj-xuanwu".into(),
        kind: "project".into(),
        title: "玄武容灾体系".into(),
        summary: "异地冷备与秒级故障切换方案".into(),
        tags: vec!["容灾".into()],
        aliases: vec!["玄武项目".into()],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: 100,
        updated_ms: 100,
        deleted: false,
    })
    .unwrap();
    kb.upsert_node(&StoredKbNode {
        id: "person-he".into(),
        kind: "person".into(),
        title: "何志远".into(),
        summary: "容灾演练负责人".into(),
        tags: vec![],
        aliases: vec![],
        project_id: Some("proj-xuanwu".into()),
        role: Some("架构师".into()),
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: 100,
        updated_ms: 100,
        deleted: false,
    })
    .unwrap();
    kb.upsert_edge(&StoredKbEdge {
        id: "edge-he-xuanwu".into(),
        from_id: "person-he".into(),
        to_id: "proj-xuanwu".into(),
        relation: "owner".into(),
        relation_label: "负责".into(),
        note: Some("一期核心架构".into()),
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: 100,
        updated_ms: 100,
        deleted: false,
    })
    .unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "decision".into(),
        source_type: "manual".into(),
        title: "玄武容灾演练验收".into(),
        body: "冷备切换压降至 42 秒通过验收。".into(),
        occurred_date: "2026-12-10".into(),
        occurred_time: "15:00".into(),
        occurred_ms: 1796886000000,
        tags: vec![],
        project_id: Some("proj-xuanwu".into()),
        person_ids: vec!["person-he".into()],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: None,
        dedupe_key: None,
        created_ms: 100,
        updated_ms: 100,
        deleted: false,
    })
    .unwrap();
    // Seed 2 closely named projects to test ambiguity detection
    for (id, title) in [
        ("proj-star-1", "星桥迁移方案"),
        ("proj-star-2", "星桥二期扩容"),
    ] {
        kb.upsert_node(&StoredKbNode {
            id: id.into(),
            kind: "project".into(),
            title: title.into(),
            summary: format!("{title}摘要"),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: 100,
            updated_ms: 100,
            deleted: false,
        })
        .unwrap();
    }

    let mut cfg = root.build_app_control_retrieval_config();
    cfg.max_calls = 32;
    let bridge = RetrievalBridgeHandle::start(cfg).unwrap();
    let tok = bridge.spec().token;

    // 1. memoweave_ui_preferences: set font_size_px = 18 & mode = "dark" via HTTP /v1/tools/call
    let (c, v) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_ui_preferences",
            "arguments": { "action": "set", "font_size_px": 18, "mode": "dark" }
        }),
    );
    assert_eq!(c, 200);
    assert_eq!(v["ok"], true);
    assert_eq!(v["result"]["previous"]["font_size_px"], 14);
    assert_eq!(v["result"]["current"]["font_size_px"], 18);
    assert_eq!(v["result"]["current"]["mode"], "dark");
    assert_eq!(v["result"]["undo_available"], true);
    // Persisted to <profile_root>/ui-preferences.json
    let prefs_file = dir.path().join(UI_PREFERENCES_FILE);
    assert!(prefs_file.is_file());
    let persisted: UiPreferences =
        serde_json::from_str(&std::fs::read_to_string(&prefs_file).unwrap()).unwrap();
    assert_eq!(persisted.font_size_px, 18);
    assert_eq!(persisted.mode, "dark");
    assert!(
        topics_log
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.contains(&"appearance")),
        "setting UI preferences must emit appearance topic"
    );

    // 2. memoweave_export_knowledge: clear fuzzy match -> Markdown file under exports/
    let (c_exp, v_exp) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_export_knowledge",
            "arguments": { "query_or_project": "玄武", "scope": "project", "hops": 1, "format": "markdown" }
        }),
    );
    assert_eq!(c_exp, 200);
    assert_eq!(v_exp["ok"], true);
    assert_eq!(v_exp["result"]["status"], "exported");
    assert_eq!(v_exp["result"]["matched_node_title"], "玄武容灾体系");
    assert_eq!(v_exp["result"]["node_count"], 2);
    assert_eq!(v_exp["result"]["edge_count"], 1);
    assert_eq!(v_exp["result"]["timeline_count"], 1);
    let out_md = Path::new(v_exp["result"]["output_path"].as_str().unwrap());
    assert!(out_md.is_file());
    let md_text = std::fs::read_to_string(out_md).unwrap();
    assert!(md_text.contains("玄武容灾体系"));
    assert!(md_text.contains("何志远"));
    assert!(md_text.contains("42 秒"));

    // 2b. Obsidian Vault & JSON export formats
    let (_, v_vault) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_export_knowledge",
            "arguments": { "query_or_project": "玄武容灾体系", "format": "obsidian_vault" }
        }),
    );
    assert_eq!(v_vault["result"]["status"], "exported");
    let vault_path = Path::new(v_vault["result"]["output_path"].as_str().unwrap());
    assert!(vault_path.join("README.md").is_file());
    assert!(vault_path.join("timeline.md").is_file());
    assert!(vault_path.join("nodes").is_dir());

    // 2c. Ambiguous fuzzy match ("星桥") -> returns structured candidates, writes NO file!
    let (_, v_amb) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_export_knowledge",
            "arguments": { "query_or_project": "星桥", "scope": "project", "format": "markdown" }
        }),
    );
    assert_eq!(v_amb["ok"], true);
    assert_eq!(v_amb["result"]["status"], "ambiguous");
    assert_eq!(v_amb["result"]["candidates"].as_array().unwrap().len(), 2);
    assert!(v_amb["result"]["output_path"].is_null());

    // 2d. Missing query -> status == "not_found" with Chinese message
    let (_, v_nf) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_export_knowledge",
            "arguments": { "query_or_project": "完全不存在的项目XYZ" }
        }),
    );
    assert_eq!(v_nf["ok"], true);
    assert_eq!(v_nf["result"]["status"], "not_found");
    assert!(v_nf["result"]["message"].as_str().unwrap().contains("未在知识图谱中找到"));

    // 2e. output_dir outside managed exports/ -> ApprovalRequired gate!
    let outside_dir = tempfile::tempdir().unwrap();
    let (_, v_out) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_export_knowledge",
            "arguments": {
                "query_or_project": "玄武",
                "output_dir": outside_dir.path().to_string_lossy().as_ref()
            }
        }),
    );
    assert_eq!(v_out["ok"], false);
    assert_eq!(v_out["approval_required"], true);
    assert_eq!(v_out["result"]["status"], "approval_required");
    assert_eq!(v_out["result"]["requires_user_confirmation"], true);

    // 3. memoweave_workspace_navigate -> emits native workspace navigate callback
    let (_, v_nav) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_workspace_navigate",
            "arguments": { "action": "navigate", "page": "settings", "settings_target": "appearance" }
        }),
    );
    assert_eq!(v_nav["ok"], true);
    assert_eq!(nav_log.lock().unwrap().len(), 1);
    assert_eq!(nav_log.lock().unwrap()[0]["page"], "settings");
    assert_eq!(nav_log.lock().unwrap()[0]["settings_target"], "appearance");

    // 3b. memoweave_kb_manage create_node -> memoweave_kb_query -> undo
    let (_, v_created) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_manage",
            "arguments": { "action": "create_node", "kind": "topic", "title": "麒麟演练复盘", "summary": "压测目标 40 秒" }
        }),
    );
    assert_eq!(v_created["ok"], true);
    assert_eq!(v_created["result"]["undo_available"], true);
    let (_, v_queried) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_query",
            "arguments": { "action": "query_kg", "query": "麒麟演练复盘", "hops": 1 }
        }),
    );
    assert_eq!(v_queried["ok"], true);
    assert!(!v_queried["result"]["nodes"].as_array().unwrap().is_empty());
    let (_, v_undone) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_manage",
            "arguments": { "action": "undo" }
        }),
    );
    assert_eq!(v_undone["ok"], true);
    assert_eq!(v_undone["result"]["direction"], "undo");

    // 4. ApprovalRequired gates across domains (HTTP bridge & ToolBroker)
    for (tool, args) in [
        ("memoweave_capture_and_perception", json!({"action": "start_audio"})),
        ("memoweave_capture_and_perception", json!({"action": "mic_self_check"})),
        ("memoweave_capture_and_perception", json!({"action": "start_screen"})),
        ("memoweave_app_settings", json!({"action": "update_retention", "work_days": 30})),
        ("memoweave_agent_and_models", json!({"action": "set_local_mcp_enabled", "enabled": true})),
        ("memoweave_phone_sync", json!({"action": "grant_capture", "device_id": "00000000-0000-0000-0000-000000000001"})),
    ] {
        assert_eq!(
            AppControlRegistry::effective_risk_tier(Some(&root), tool, &args),
            Some(RiskTier::ApprovalRequired),
            "{tool} {args} must be ApprovalRequired"
        );
        let (_, resp) = http_post(
            bridge.addr(),
            "/v1/tools/call",
            &tok,
            json!({"name": tool, "arguments": args}),
        );
        assert_eq!(resp["ok"], false);
        assert_eq!(resp["approval_required"], true);
        assert_eq!(resp["result"]["requires_user_confirmation"], true);
    }

    // Verify in-process ToolBroker enforces per-action ApprovalRequired vs direct execution
    let (regs, resolvers) = AppControlRegistry::build_tool_registrations(Arc::downgrade(&root));
    let prof = root.profile().clone();
    let mut broker = ToolBroker::new(
        regs,
        Arc::new(move || prof.policy().cache_stamp().ok().map(|s| s.epochs)),
    )
    .unwrap();
    for (n, r) in resolvers {
        broker = broker.with_impact_resolver(n, r);
    }
    let sid = RunId::new();
    broker
        .open_session(
            sid,
            BTreeSet::from([app_control_resource()]),
            BackendToolControl::CoreMediated,
        )
        .unwrap();
    broker
        .change_mode(sid, 1, SessionMode::RequestApproval, true)
        .unwrap();
    // Low-risk action in RequestApproval executes directly without approval prompt
    let prep_ui = broker
        .prepare(
            sid,
            RunId::new(),
            "memoweave_ui_preferences",
            json!({"action": "set", "font_preset": "large"}),
            100,
        )
        .unwrap();
    assert!(!prep_ui.needs_approval);
    let exec_ui = broker
        .execute(sid, prep_ui.ticket, 101, &|| false)
        .unwrap();
    assert_eq!(exec_ui["current"]["font_size_px"], 18);
    // High-risk action in RequestApproval MUST require approval ticket!
    let prep_audio = broker
        .prepare(
            sid,
            RunId::new(),
            "memoweave_capture_and_perception",
            json!({"action": "start_audio"}),
            102,
        )
        .unwrap();
    assert!(prep_audio.needs_approval);

    // 5. Emergency Stop blocks ReversibleLocal mutations while ReadOnly still works!
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let (_, v_get_stopped) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({"name": "memoweave_ui_preferences", "arguments": {"action": "get"}}),
    );
    assert_eq!(v_get_stopped["ok"], true, "ReadOnly tool must work during EmergencyStop");
    let (_, v_set_stopped) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({"name": "memoweave_ui_preferences", "arguments": {"action": "set", "font_size_px": 20}}),
    );
    assert_eq!(v_set_stopped["ok"], false, "ReversibleLocal tool must be blocked during EmergencyStop");
    assert_eq!(v_set_stopped["error"]["code"], "global_work_stopped");
}

#[test]
fn local_mcp_server_is_default_off_opt_in_atomic_and_cleans_up_on_disable_and_drop() {
    let (dir, root) = open_enabled_root();
    let discovery_file = dir.path().join(LOCAL_MCP_DISCOVERY_FILE);

    // 1. Default OFF
    let DesktopView::LocalMcpStatus {
        enabled,
        running,
        bind_url,
        token_hint,
        capabilities,
        ..
    } = ask(&root, DesktopAction::GetLocalMcpStatus {}).unwrap()
    else {
        panic!("expected LocalMcpStatus");
    };
    assert!(!enabled);
    assert!(!running);
    assert!(bind_url.is_none());
    assert!(token_hint.is_none());
    assert!(!discovery_file.exists());
    assert_eq!(capabilities, vec!["tools", "resources", "prompts", "health"]);

    // 2. Opt-in ON -> starts loopback server & writes local-mcp-bridge.json
    let DesktopView::LocalMcpStatus {
        enabled,
        running,
        bind_url,
        token_hint,
        ..
    } = ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: true }).unwrap()
    else {
        panic!("expected LocalMcpStatus");
    };
    assert!(enabled);
    assert!(running);
    let url = bind_url.unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    let hint = token_hint.unwrap();
    assert!(discovery_file.is_file());
    let disc: Value =
        serde_json::from_str(&std::fs::read_to_string(&discovery_file).unwrap()).unwrap();
    let raw_token = disc["token"].as_str().unwrap();
    assert_eq!(raw_token.len(), 64);
    assert_eq!(disc["url"].as_str().unwrap(), url);
    assert!(disc["pid"].as_u64().unwrap() > 0);
    // Token hint NEVER leaks the raw Bearer token
    assert_ne!(hint, raw_token);
    assert!(hint.contains("••••"));

    // 3. Real HTTP GET /v1/tools/list & POST /v1/tools/call against persistent LocalMcpServer
    let addr: SocketAddr = url.strip_prefix("http://").unwrap().parse().unwrap();
    let (c_list, v_list) = http_request(addr, "GET", "/v1/tools/list", Some(raw_token), None);
    assert_eq!(c_list, 200);
    assert_eq!(v_list["tools"].as_array().unwrap().len(), 10);
    let (c_call, v_call) = http_post(
        addr,
        "/v1/tools/call",
        raw_token,
        json!({"name": "memoweave_ui_preferences", "arguments": {"action": "get"}}),
    );
    assert_eq!(c_call, 200);
    assert_eq!(v_call["ok"], true);
    // High-risk calls still blocked with approval_required on persistent local MCP
    let (_, v_hr) = http_post(
        addr,
        "/v1/tools/call",
        raw_token,
        json!({"name": "memoweave_capture_and_perception", "arguments": {"action": "start_audio"}}),
    );
    assert_eq!(v_hr["ok"], false);
    assert_eq!(v_hr["approval_required"], true);

    // 4. Disable -> stops server and removes local-mcp-bridge.json
    let DesktopView::LocalMcpStatus {
        enabled,
        running,
        bind_url,
        ..
    } = ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: false }).unwrap()
    else {
        panic!("expected LocalMcpStatus");
    };
    assert!(!enabled);
    assert!(!running);
    assert!(bind_url.is_none());
    assert!(!discovery_file.exists());
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_err());

    // 5. Re-enable and verify Drop cleans up discovery file automatically!
    ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: true }).unwrap();
    assert!(discovery_file.is_file());
    drop(root);
    assert!(
        !discovery_file.exists(),
        "local-mcp-bridge.json must be removed on DesktopRoot Drop"
    );
}

#[test]
fn all_10_app_control_domain_tools_execute_cleanly_over_bridge_and_persist_ui_prefs_across_reopen() {
    let (dir, root) = open_enabled_root();
    // 1. Direct IPC GetUiPreferences / SaveUiPreferences persistence across reopen
    let DesktopView::UiPreferences { preferences: init } =
        ask(&root, DesktopAction::GetUiPreferences {}).unwrap()
    else {
        panic!("expected UiPreferences");
    };
    assert_eq!(init.font_size_px, 14);
    assert_eq!(init.mode, "light");
    assert_eq!(init.shape, "stacked");
    let DesktopView::UiPreferences { preferences: saved } = ask(
        &root,
        DesktopAction::SaveUiPreferences {
            preferences: UiPreferences {
                mode: "system".into(),
                shape: "round".into(),
                primary: "#0F7B6C".into(),
                secondary: "#2383E2".into(),
                font_size_px: 16,
            },
        },
    )
    .unwrap()
    else {
        panic!("expected UiPreferences");
    };
    assert_eq!(saved.font_size_px, 16);
    assert_eq!(saved.shape, "round");

    // 2. Exercise operational domain tools via HTTP /v1/tools/call
    let mut cfg = root.build_app_control_retrieval_config();
    cfg.max_calls = 32;
    let bridge = RetrievalBridgeHandle::start(cfg).unwrap();
    let tok = bridge.spec().token;

    // Export JSON format
    let (c_json, v_json) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_export_knowledge",
            "arguments": { "scope": "all", "format": "json" }
        }),
    );
    assert_eq!(c_json, 200);
    assert_eq!(v_json["ok"], true);
    assert_eq!(v_json["result"]["status"], "exported");
    let json_path_str = v_json["result"]["output_path"].as_str().unwrap();
    assert!(
        !json_path_str.starts_with(r"\\?\"),
        "export output_path must not expose Windows verbatim prefix: {json_path_str}"
    );
    let json_path = Path::new(json_path_str);
    assert!(json_path.is_file());
    let parsed_json: Value =
        serde_json::from_str(&std::fs::read_to_string(json_path).unwrap()).unwrap();
    assert_eq!(parsed_json["schema_version"], 1);
    assert!(parsed_json["nodes"].is_array());

    // Tasks & notices
    let (_, v_notices) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_tasks_and_notices", "arguments": { "action": "list_notices" } }),
    );
    assert_eq!(v_notices["ok"], true);

    // Capture & perception: status + hotword update + pause/resume
    let (_, v_cap) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_capture_and_perception", "arguments": { "action": "get_status" } }),
    );
    assert_eq!(v_cap["ok"], true);
    let (_, v_hw) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_capture_and_perception", "arguments": { "action": "update_hotwords", "add_hotwords": ["织记=>织记"] } }),
    );
    assert_eq!(v_hw["ok"], true);
    assert_eq!(v_hw["result"]["undo_available"], true);
    let (_, v_pause) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_capture_and_perception", "arguments": { "action": "pause_all" } }),
    );
    assert_eq!(v_pause["ok"], true);
    // resume_all requires explicit approval (P1-02); unapproved HTTP bridge must gate it
    let (_, v_resume_gated) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_capture_and_perception", "arguments": { "action": "resume_all" } }),
    );
    assert_eq!(v_resume_gated["ok"], false);
    assert_eq!(v_resume_gated["approval_required"], true);
    let resume_approved = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_capture_and_perception",
        &json!({ "action": "resume_all" }),
        true,
    );
    assert!(resume_approved.ok, "approved resume_all succeeds: {:?}", resume_approved.error);

    // App settings: ergonomics + user profile + retention read
    let (_, v_erg) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_app_settings", "arguments": { "action": "get_ergonomics" } }),
    );
    assert_eq!(v_erg["ok"], true);
    let (_, v_prof) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_app_settings",
            "arguments": { "action": "update_user_profile", "display_role": "架构师", "reporting_style": "结论先行" }
        }),
    );
    assert_eq!(v_prof["ok"], true);
    assert_eq!(v_prof["result"]["current"]["display_role"], "架构师");
    let (_, v_ret) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_app_settings", "arguments": { "action": "get_retention" } }),
    );
    assert_eq!(v_ret["ok"], true);

    // Agent & models: selection + budget + local MCP status
    let (_, v_sel) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_agent_and_models", "arguments": { "action": "get_selection" } }),
    );
    assert_eq!(v_sel["ok"], true);
    let (_, v_bgt) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_agent_and_models", "arguments": { "action": "get_agent_budget" } }),
    );
    assert_eq!(v_bgt["ok"], true);
    let (_, v_mcp) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_agent_and_models", "arguments": { "action": "get_local_mcp_status" } }),
    );
    assert_eq!(v_mcp["ok"], true);

    // Phone sync: status
    let (_, v_phone) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({ "name": "memoweave_phone_sync", "arguments": { "action": "get_status" } }),
    );
    assert_eq!(v_phone["ok"], true);

    drop(bridge);
    drop(root);

    // 3. Reopen DesktopRoot from disk and confirm UiPreferences persisted!
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::UiPreferences { preferences: after } =
        ask(&reopened, DesktopAction::GetUiPreferences {}).unwrap()
    else {
        panic!("expected UiPreferences after reopen");
    };
    assert_eq!(after.font_size_px, 16);
    assert_eq!(after.mode, "system");
    assert_eq!(after.shape, "round");
    assert_eq!(after.primary, "#0F7B6C");
}

#[test]
fn r46_01_migration_desktop_forwards_and_reattaches_native_workspace_navigate() {
    let (dir, root) = open_enabled_root();
    let profile_dir = dir.path().to_path_buf();
    let restart_dir = profile_dir.clone();
    let migration = MigrationDesktop::new(
        root.clone(),
        profile_dir.clone(),
        None,
        Arc::new(move || {
            DesktopRoot::open(&restart_dir, None).expect("reopen DesktopRoot on Leave")
        }),
        Arc::new(|_| Ok(None)),
    );

    let nav_events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let nav_sink = nav_events.clone();
    migration.native_workspace_navigate(Arc::new(move |payload| {
        nav_sink.lock().unwrap().push(payload);
    }));

    // 1. Direct AppControlRegistry execution on wrapped DesktopRoot fires callback registered on MigrationDesktop
    let outcome = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_workspace_navigate",
        &json!({ "action": "navigate", "page": "graph", "node_id": "node-alpha" }),
        false,
    );
    assert!(outcome.ok, "workspace_navigate succeeds: {:?}", outcome.error);
    assert_eq!(outcome.result.as_ref().unwrap()["navigated"], true);
    assert_eq!(nav_events.lock().unwrap().len(), 1);
    assert_eq!(nav_events.lock().unwrap()[0]["page"], "graph");
    assert_eq!(nav_events.lock().unwrap()[0]["node_id"], "node-alpha");

    // 2. Also verify over persistent Local MCP bridge enabled through MigrationDesktop
    let DesktopView::LocalMcpStatus {
        running, bind_url, ..
    } = ask_core(&migration, DesktopAction::SetLocalMcpEnabled { enabled: true }).unwrap()
    else {
        panic!("expected LocalMcpStatus");
    };
    assert!(running);
    let discovery_file = profile_dir.join(LOCAL_MCP_DISCOVERY_FILE);
    let disc: Value =
        serde_json::from_str(&std::fs::read_to_string(&discovery_file).unwrap()).unwrap();
    let addr: SocketAddr = bind_url
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .parse()
        .unwrap();
    let (code, body) = http_post(
        addr,
        "/v1/tools/call",
        disc["token"].as_str().unwrap(),
        json!({
            "name": "memoweave_workspace_navigate",
            "arguments": { "action": "navigate", "page": "graph", "node_id": "node-mcp-1" }
        }),
    );
    assert_eq!(code, 200);
    assert_eq!(body["ok"], true);
    assert_eq!(nav_events.lock().unwrap().len(), 2);
    assert_eq!(nav_events.lock().unwrap()[1]["page"], "graph");
    assert_eq!(nav_events.lock().unwrap()[1]["node_id"], "node-mcp-1");

    // 3. Enter -> Leave migration recreates DesktopRoot and MUST re-attach workspace_navigate!
    drop(root);
    ask_core(
        &migration,
        DesktopAction::PrimaryMigration {
            command: PrimaryMigrationCommand::Enter,
        },
    )
    .expect("enter migration");
    assert!(
        !discovery_file.exists(),
        "entering migration stops DesktopRoot and cleans local-mcp-bridge.json"
    );
    ask_core(
        &migration,
        DesktopAction::PrimaryMigration {
            command: PrimaryMigrationCommand::Leave,
        },
    )
    .expect("leave migration");
    assert!(
        discovery_file.is_file(),
        "leaving migration reopens DesktopRoot and restores opt-in LocalMcpServer"
    );
    let disc_after: Value =
        serde_json::from_str(&std::fs::read_to_string(&discovery_file).unwrap()).unwrap();
    let addr_after: SocketAddr = disc_after["url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .parse()
        .unwrap();
    let (code2, body2) = http_post(
        addr_after,
        "/v1/tools/call",
        disc_after["token"].as_str().unwrap(),
        json!({
            "name": "memoweave_workspace_navigate",
            "arguments": { "action": "navigate", "page": "graph", "node_id": "node-after-leave" }
        }),
    );
    assert_eq!(code2, 200);
    assert_eq!(body2["ok"], true);
    assert_eq!(nav_events.lock().unwrap().len(), 3);
    assert_eq!(nav_events.lock().unwrap()[2]["page"], "graph");
    assert_eq!(nav_events.lock().unwrap()[2]["node_id"], "node-after-leave");

    migration
        .native_stop_before_exit()
        .expect("clean stop on MigrationDesktop");
    assert!(!discovery_file.exists());
}

#[test]
fn r46_02_native_stop_before_exit_stops_local_mcp_and_deletes_discovery_file() {
    let (dir, root) = open_enabled_root();
    let discovery_file = dir.path().join(LOCAL_MCP_DISCOVERY_FILE);

    let DesktopView::LocalMcpStatus {
        enabled,
        running,
        bind_url,
        ..
    } = ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: true }).unwrap()
    else {
        panic!("expected LocalMcpStatus");
    };
    assert!(enabled);
    assert!(running);
    assert!(discovery_file.is_file());
    let addr: SocketAddr = bind_url
        .unwrap()
        .strip_prefix("http://")
        .unwrap()
        .parse()
        .unwrap();
    let disc: Value =
        serde_json::from_str(&std::fs::read_to_string(&discovery_file).unwrap()).unwrap();
    let (status_code, _) = http_request(
        addr,
        "GET",
        "/v1/tools/list",
        Some(disc["token"].as_str().unwrap()),
        None,
    );
    assert_eq!(status_code, 200);

    // Idle exit invokes native_stop_before_exit() BEFORE DesktopRoot is dropped.
    root.native_stop_before_exit()
        .expect("native_stop_before_exit succeeds when idle");
    assert!(
        !discovery_file.exists(),
        "local-mcp-bridge.json MUST be deleted by native_stop_before_exit()"
    );
    assert!(
        TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_err(),
        "LocalMcpManager loopback listener MUST be closed by native_stop_before_exit()"
    );
    let DesktopView::LocalMcpStatus {
        running: running_after,
        bind_url: url_after,
        ..
    } = ask(&root, DesktopAction::GetLocalMcpStatus {}).unwrap()
    else {
        panic!("expected LocalMcpStatus");
    };
    assert!(!running_after);
    assert!(url_after.is_none());

    // Calling native_stop_before_exit() again (e.g. RunEvent::Exit after close_requested) is idempotent.
    root.native_stop_before_exit()
        .expect("repeated native_stop_before_exit must remain idempotent");
    assert!(!discovery_file.exists());
}

#[test]
fn r46_03_export_knowledge_strips_windows_verbatim_prefix() {
    assert_eq!(
        clean_display_path(Path::new(r"\\?\D:\Projects\MemoWeave\exports\report.md")),
        r"D:\Projects\MemoWeave\exports\report.md"
    );
    assert_eq!(
        clean_display_path(Path::new(r"\\?\UNC\fileserver\share\exports\report.md")),
        r"\\fileserver\share\exports\report.md"
    );
    assert_eq!(
        clean_display_path(Path::new(r"D:\Projects\MemoWeave\exports\report.md")),
        r"D:\Projects\MemoWeave\exports\report.md"
    );

    let (_dir, root) = open_enabled_root();
    for fmt in ["markdown", "json", "obsidian_vault"] {
        let outcome = AppControlRegistry::execute_from_bridge(
            &root,
            "memoweave_export_knowledge",
            &json!({ "scope": "all", "format": fmt }),
            false,
        );
        assert!(outcome.ok, "format={fmt} export succeeds: {:?}", outcome.error);
        let res = outcome.result.as_ref().expect("export result present");
        assert_eq!(res["status"], "exported");
        let output_path = res["output_path"].as_str().expect("output_path present");
        let message = res["message"].as_str().expect("message present");
        assert!(
            !output_path.starts_with(r"\\?\"),
            "format={fmt}: output_path must not start with \\\\?\\: {output_path}"
        );
        assert!(
            !message.contains(r"\\?\"),
            "format={fmt}: message must not contain \\\\?\\: {message}"
        );
        assert!(
            Path::new(output_path).exists(),
            "format={fmt}: cleaned output_path must exist on disk: {output_path}"
        );
    }
}

#[test]
fn r48a_app_control_fc_and_mcp_new_kb_watched_folders_and_audio_actions() {
    let (_dir, root) = open_enabled_root();
    let watch_tmp = tempfile::tempdir().unwrap();
    let watch_dir = watch_tmp.path().join("星火专项资料");
    std::fs::create_dir_all(watch_dir.join("交付专项")).unwrap();
    std::fs::write(watch_dir.join("交付专项\\方案.md"), "星火专项交付设计").unwrap();

    // Seed KG node + unlinked voice timeline entry
    let kb = root.kb_store_for_test();
    kb.upsert_node(&StoredKbNode {
        id: "proj-xinghuo".into(),
        kind: "project".into(),
        title: "星火算力项目".into(),
        summary: "异构算力调度与监控".into(),
        tags: vec!["推进项目".into()],
        aliases: vec!["星火项目".into()],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: 1000,
        updated_ms: 1000,
        deleted: false,
    })
    .unwrap();
    let audio_eid = EntityId::new();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: audio_eid,
        entry_type: "voice".into(),
        source_type: "audio".into(),
        title: "午间讨论录音".into(),
        body: "今天明确了星火项目的上线排期。".into(),
        occurred_date: "2026-12-21".into(),
        occurred_time: "13:15".into(),
        occurred_ms: 1_797_830_100_000,
        tags: vec!["语音".into()],
        project_id: None,
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("麦克风".into()),
        dedupe_key: None,
        created_ms: 1000,
        updated_ms: 1000,
        deleted: false,
    })
    .unwrap();

    let topics_log: Arc<Mutex<Vec<Vec<&'static str>>>> = Arc::new(Mutex::new(Vec::new()));
    let tl = topics_log.clone();
    root.native_topics_changed(Arc::new(move |topics| {
        tl.lock().unwrap().push(topics.to_vec());
    }));

    // Build BOTH in-process FC ToolBroker AND HTTP MCP bridge
    let weak = Arc::downgrade(&root);
    let (regs, resolvers) = AppControlRegistry::build_tool_registrations(weak.clone());
    let profile = root.profile().clone();
    let mut broker = ToolBroker::new(
        regs,
        Arc::new(move || profile.policy().cache_stamp().ok().map(|s| s.epochs)),
    )
    .unwrap();
    for (name, resolver) in resolvers {
        broker = broker.with_impact_resolver(name, resolver);
    }
    let mut cfg = root.build_app_control_retrieval_config();
    cfg.max_calls = 64;
    let bridge = RetrievalBridgeHandle::start(cfg).unwrap();
    let tok = bridge.spec().token;

    // 1. FC ToolBroker: memoweave_kb_query -> backlinks & health_report
    let sid = RunId::new();
    broker
        .open_session(
            sid,
            BTreeSet::from([app_control_resource()]),
            BackendToolControl::CoreMediated,
        )
        .unwrap();
    broker
        .change_mode(sid, 1, SessionMode::RequestApproval, true)
        .unwrap();
    let prep_bl = broker
        .prepare(
            sid,
            RunId::new(),
            "memoweave_kb_query",
            json!({ "action": "backlinks", "node_id": "proj-xinghuo" }),
            100,
        )
        .unwrap();
    assert!(!prep_bl.needs_approval);
    let fc_bl = broker.execute(sid, prep_bl.ticket, 101, &|| false).unwrap();
    assert_eq!(fc_bl["unlinked_mentions"].as_array().unwrap().len(), 1);
    assert_eq!(fc_bl["unlinked_mentions"][0]["matched_term"], "星火项目");

    let prep_health = broker
        .prepare(
            sid,
            RunId::new(),
            "memoweave_kb_query",
            json!({ "action": "health_report" }),
            102,
        )
        .unwrap();
    assert!(!prep_health.needs_approval);
    let fc_health = broker
        .execute(sid, prep_health.ticket, 103, &|| false)
        .unwrap();
    assert_eq!(fc_health["report"]["total_projects"], 1);
    assert_eq!(fc_health["report"]["total_audio_records"], 1);

    // 2. HTTP MCP: memoweave_kb_manage -> link_mention + undo, and reassign_audio_project
    let (c1, v1) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_manage",
            "arguments": {
                "action": "link_mention",
                "node_id": "proj-xinghuo",
                "target_kind": "timeline",
                "target_id": audio_eid.to_string(),
                "relation": "mentioned_in"
            }
        }),
    );
    assert_eq!(c1, 200);
    assert_eq!(v1["ok"], true);
    assert_eq!(v1["result"]["undo_available"], true);

    let (_, v_undo) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_manage",
            "arguments": { "action": "undo" }
        }),
    );
    assert_eq!(v_undo["ok"], true);

    let (_, v_reassign) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_manage",
            "arguments": {
                "action": "reassign_audio_project",
                "timeline_entry_id": audio_eid.to_string(),
                "project_id": "proj-xinghuo"
            }
        }),
    );
    assert_eq!(v_reassign["ok"], true);
    assert_eq!(v_reassign["result"]["result"]["project_id"], "proj-xinghuo");

    // 3. HTTP MCP: memoweave_capture_and_perception -> audio_live_level, update_policy(audio_sensitivity), voice bookmarks
    let (_, v_lvl) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_capture_and_perception",
            "arguments": { "action": "audio_live_level" }
        }),
    );
    assert_eq!(v_lvl["ok"], true);
    assert_eq!(v_lvl["result"]["level"]["active"], false);
    assert_eq!(v_lvl["result"]["level"]["sensitivity"], "balanced");

    let (_, v_sens) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_capture_and_perception",
            "arguments": { "action": "update_policy", "audio_sensitivity": "noisy_office" }
        }),
    );
    assert_eq!(v_sens["ok"], true);
    assert_eq!(
        v_sens["result"]["result"]["policy"]["audio_sensitivity"],
        "noisy_office"
    );

    let (_, v_bm_add) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_capture_and_perception",
            "arguments": {
                "action": "add_voice_bookmark",
                "timeline_entry_id": audio_eid.to_string(),
                "offset_ms": 8000,
                "label": "确认上线窗口",
                "category": "decision"
            }
        }),
    );
    assert_eq!(v_bm_add["ok"], true);
    let bm_id = v_bm_add["result"]["bookmark"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, v_bm_list) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_query",
            "arguments": {
                "action": "list_voice_bookmarks",
                "timeline_entry_id": audio_eid.to_string()
            }
        }),
    );
    assert_eq!(v_bm_list["ok"], true);
    assert_eq!(v_bm_list["result"]["bookmarks"].as_array().unwrap().len(), 1);

    let (_, v_bm_del) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_capture_and_perception",
            "arguments": { "action": "delete_voice_bookmark", "bookmark_id": bm_id }
        }),
    );
    assert_eq!(v_bm_del["ok"], true);
    assert_eq!(v_bm_del["result"]["bookmarks"].as_array().unwrap().len(), 0);

    // 4. HTTP MCP: memoweave_app_settings -> watched folders add/scan require approval (P1-02), list/remove work directly
    let add_wf_args = json!({
        "action": "add_watched_folder",
        "path": watch_dir.to_string_lossy().into_owned(),
        "auto_parse_new": false
    });
    let (_, v_wf_add_gated) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_app_settings",
            "arguments": add_wf_args
        }),
    );
    assert_eq!(v_wf_add_gated["ok"], false);
    assert_eq!(v_wf_add_gated["approval_required"], true);
    let wf_add_approved = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_app_settings",
        &add_wf_args,
        true,
    );
    assert!(wf_add_approved.ok, "approved add_watched_folder succeeds: {:?}", wf_add_approved.error);
    let wf_id = wf_add_approved.result.unwrap()["folders"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, v_wf_list) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_kb_query",
            "arguments": { "action": "list_watched_folders" }
        }),
    );
    assert_eq!(v_wf_list["ok"], true);
    assert_eq!(v_wf_list["result"]["folders"].as_array().unwrap().len(), 1);

    std::fs::write(watch_dir.join("交付专项\\补充.md"), "补充说明").unwrap();
    let scan_wf_args = json!({ "action": "scan_watched_folder", "folder_id": wf_id });
    let (_, v_wf_scan_gated) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_app_settings",
            "arguments": scan_wf_args
        }),
    );
    assert_eq!(v_wf_scan_gated["ok"], false);
    assert_eq!(v_wf_scan_gated["approval_required"], true);
    let wf_scan_approved = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_app_settings",
        &scan_wf_args,
        true,
    );
    assert!(wf_scan_approved.ok, "approved scan_watched_folder succeeds: {:?}", wf_scan_approved.error);
    assert_eq!(wf_scan_approved.result.unwrap()["results"][0]["added"], 1);

    let (_, v_wf_rm) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_app_settings",
            "arguments": { "action": "remove_watched_folder", "folder_id": wf_id }
        }),
    );
    assert_eq!(v_wf_rm["ok"], true);
    assert_eq!(v_wf_rm["result"]["folders"].as_array().unwrap().len(), 0);

    // 5. Verify MigrationDesktop forwards and re-attaches native_audio_level cleanly (R46-01)
    let mig_dir = tempfile::tempdir().unwrap();
    let mig_root = DesktopRoot::open(mig_dir.path(), None).unwrap();
    let restart_path = mig_dir.path().to_path_buf();
    let migration = MigrationDesktop::new(
        mig_root,
        mig_dir.path().to_path_buf(),
        None,
        Arc::new(move || DesktopRoot::open(&restart_path, None).expect("reopen")),
        Arc::new(|_| Ok(None)),
    );
    let lvl_events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_lvl = lvl_events.clone();
    migration.native_audio_level(Arc::new(move |payload| {
        sink_lvl.lock().unwrap().push(payload);
    }));
    ask_core(
        &migration,
        DesktopAction::PrimaryMigration {
            command: PrimaryMigrationCommand::Enter,
        },
    )
    .unwrap();
    ask_core(
        &migration,
        DesktopAction::PrimaryMigration {
            command: PrimaryMigrationCommand::Leave,
        },
    )
    .unwrap();
    let DesktopView::AudioLiveLevel { level } =
        ask_core(&migration, DesktopAction::GetAudioLiveLevel {}).unwrap()
    else {
        panic!("expected AudioLiveLevel after Leave");
    };
    assert!(!level.active);
    migration.native_stop_before_exit().unwrap();
}

#[test]
fn r51_audio_knowledge_activity_saved_audio_only_topics_hydration_and_migration() {
    use crate::{
        audio_project_filing::{AudioFilingOutcome, evaluate_and_file_audio},
        desktop_audio_processing::{
            AudioProgress, MAX_RECENT_AUDIO_ACTIVITIES, build_filed_audio_activity,
        },
    };
    use memoweave_capture_audio_windows::{
        AudioPacket, AudioRoute, OriginalAudioFormat, buffer::PacketBuffer,
        ingest::{CaptureIdentity, ClockAnchor},
    };
    use memoweave_desktop::AudioKnowledgeActivity;
    use memoweave_domain::{BootId, GrantId, StreamId, TimeMark};
    use memoweave_policy::{Channel, Grant, Permission, Resource, UseScope};

    let dir = tempfile::tempdir().unwrap();
    let profile_path = dir.path().to_path_buf();
    {
    let root = DesktopRoot::open(&profile_path, None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else {
        panic!("expected MemorySettings");
    };
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    )
    .unwrap();

    // Verify PickLocalFolder is explicitly classified as InternalOrNonAi alongside ChooseFolderForImport.
    assert!(matches!(
        classify_desktop_action(&DesktopAction::PickLocalFolder {
            title: Some("选择资料文件夹".into())
        }),
        ActionControlMapping::InternalOrNonAi(_)
    ));

    let activity_events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let act_sink = activity_events.clone();
    root.native_audio_activity(Arc::new(move |payload| {
        act_sink.lock().unwrap().push(payload);
    }));
    let topics_log: Arc<Mutex<Vec<Vec<&'static str>>>> = Arc::new(Mutex::new(Vec::new()));
    let top_sink = topics_log.clone();
    root.native_topics_changed(Arc::new(move |topics| {
        top_sink.lock().unwrap().push(topics.to_vec());
    }));

    // 1. AudioSink::process when speech model is NOT configured must still persist WAV,
    //    record a fallback timeline entry, emit saved_audio_only activity, and fire topics_changed(["data"]).
    let resource = Resource {
        channel: Channel::Microphone,
        id: format!("root-audio:{}", RunId::new()),
    };
    let snap = root.profile().policy().snapshot().unwrap();
    let mut grants = snap.grants;
    for permission in [Permission::Perception, Permission::Memory] {
        grants.push(Grant {
            id: GrantId::new(),
            permission,
            resources: BTreeSet::from([resource.clone()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        });
    }
    let epochs = root
        .profile()
        .policy()
        .replace_grants(snap.epochs.policy, grants, "r51-test-audio-sink")
        .unwrap();

    let fmt = OriginalAudioFormat {
        sample_rate: 16_000,
        channels: 1,
        bits_per_sample: 32,
        floating_point: true,
    };
    let route = AudioRoute::Microphone {
        endpoint_id: "r51-test-mic".into(),
    };
    let mut buf = PacketBuffer::for_route(fmt.clone(), &route).unwrap();
    let _ = buf
        .push(AudioPacket {
            format: fmt,
            samples: zeroize::Zeroizing::new(vec![0.08; 16_000]),
            frames: 16_000,
            device_position: 0,
            qpc_100ns: Some(10_000_000),
            silent: false,
            discontinuity: false,
            clipped_samples: 0,
        })
        .unwrap();
    let block = buf.finish().expect("1s test audio block");
    let clock = ClockAnchor {
        qpc_100ns: 10_000_000,
        at: TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        },
        elapsed_ms: 1000,
        device_id: root.profile().identity().device,
        boot_id: BootId::new(),
    };
    let identity = CaptureIdentity {
        stream_id: StreamId::new(),
        route,
        resource_id: resource.id.clone(),
        scope: UseScope::LongTerm,
        epochs,
        clock,
    };
    let progress = Arc::new(AudioProgress::default());
    let sink = root.audio_for_test().capture_sink(false, progress.clone());
    let (src_ref, units) = sink
        .process(&identity, &block, "测试麦克风", Arc::new(|| true))
        .expect("saved_audio_only fallback must succeed without failing capture");
    assert_eq!(units, 0);
    assert_eq!(
        progress.stored.load(std::sync::atomic::Ordering::Acquire),
        1
    );
    assert!(
        root.imported_source(&src_ref).is_ok(),
        "raw WAV source must be persisted in SourceStore"
    );
    assert!(
        activity_events
            .lock()
            .unwrap()
            .iter()
            .any(|v| v["stage"] == "saved_audio_only" && v["timeline_entry_id"].is_string()),
        "saved_audio_only activity must be emitted live"
    );
    assert!(
        topics_log
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.as_slice() == ["data"]),
        "saved_audio_only must fire topics_changed([\"data\"])"
    );

    // 2. Verify processing_stage transitions, in-place upsert of persisted_transcribing -> filed_project,
    //    and memoweave_capture_and_perception get_status exposure.
    let kb = root.kb_store_for_test();
    kb.upsert_node(&StoredKbNode {
        id: "proj-qilin".into(),
        kind: "project".into(),
        title: "麒麟语音专项".into(),
        summary: "实时语音知识沉淀与归档".into(),
        tags: vec!["推进项目".into()],
        aliases: vec!["麒麟专项".into()],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: 100,
        updated_ms: 100,
        deleted: false,
    })
    .unwrap();
    let tracker = root.audio_for_test().activity_tracker();
    let t_guard = tracker.begin_transcribing();
    let DesktopView::AudioCaptureStatus {
        processing_stage, ..
    } = ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("expected AudioCaptureStatus");
    };
    assert_eq!(processing_stage, "transcribing");
    let f_guard = tracker.begin_filing();
    let DesktopView::AudioCaptureStatus {
        processing_stage: filing_stage,
        ..
    } = ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("expected AudioCaptureStatus");
    };
    assert_eq!(filing_stage, "filing");
    drop(f_guard);
    drop(t_guard);

    let act_id = "aud-act-upsert-test".to_owned();
    let anchor = chrono::Utc::now().timestamp_millis();
    tracker.record(AudioKnowledgeActivity {
        id: act_id.clone(),
        recorded_at_ms: anchor,
        duration_ms: 4_800,
        source_label: "麦克风 · 测试".into(),
        stage: "persisted_transcribing".into(),
        transcript_excerpt: String::new(),
        project_id: None,
        project_title: None,
        timeline_entry_id: None,
        entities_extracted: 0,
        detail: "原音已自动落盘，正在本机转写并整理为知识…".into(),
    });
    let transcript = "林知微负责麒麟语音专项；预算：50万元；麒麟计划推进正常";
    let seg = root
        .perception_coalescer_for_test()
        .record_audio_segment_detailed("麦克风 · 测试", transcript, None, anchor)
        .expect("audio segment recorded");
    assert!(seg.entities_extracted >= 2, "expected extracted facts/topics/people");
    let filing = evaluate_and_file_audio(
        kb,
        &root.modules_for_test().memory,
        "test-src-qilin",
        Some(seg.entry_id),
        transcript,
        anchor,
    )
    .unwrap();
    assert!(matches!(filing, AudioFilingOutcome::AutoLinked { .. }));
    tracker.record(build_filed_audio_activity(
        act_id.clone(),
        anchor,
        4_800,
        "麦克风 · 测试",
        transcript,
        Some(seg.entry_id),
        seg.entities_extracted,
        Some(&filing),
    ));
    tracker.emit_topics(&["data", "notifications"]);

    let DesktopView::AudioCaptureStatus {
        processing_stage: idle_stage,
        recent_activities,
        last_activity_at_ms,
        ..
    } = ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("expected AudioCaptureStatus");
    };
    assert_eq!(idle_stage, "idle");
    assert!(last_activity_at_ms.is_some());
    assert_eq!(
        recent_activities
            .iter()
            .filter(|a| a.id == act_id)
            .count(),
        1,
        "upserting the same activity id must not leave duplicate cards"
    );
    assert_eq!(recent_activities[0].stage, "filed_project");
    assert_eq!(
        recent_activities[0].project_title.as_deref(),
        Some("麒麟语音专项")
    );
    assert!(
        topics_log
            .lock()
            .unwrap()
            .iter()
            .any(|t| t.as_slice() == ["data", "notifications"]),
        "filed audio must emit data + notifications topics"
    );

    // 3. Verify memoweave_capture_and_perception::get_status includes processing_stage & recent_activities.
    let mut cfg = root.build_app_control_retrieval_config();
    cfg.max_calls = 16;
    let bridge = RetrievalBridgeHandle::start(cfg).unwrap();
    let tok = bridge.spec().token;
    let (status_code, status_resp) = http_post(
        bridge.addr(),
        "/v1/tools/call",
        &tok,
        json!({
            "name": "memoweave_capture_and_perception",
            "arguments": { "action": "get_status" }
        }),
    );
    assert_eq!(status_code, 200);
    assert_eq!(status_resp["ok"], true);
    assert_eq!(status_resp["result"]["processing_stage"], "idle");
    assert!(
        status_resp["result"]["recent_activities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["stage"] == "filed_project" && a["project_title"] == "麒麟语音专项")
    );
    assert_eq!(
        status_resp["result"]["audio_status"]["processing_stage"],
        "idle"
    );

    // Bounded ring <= 12 items.
    for i in 0..20 {
        tracker.record(AudioKnowledgeActivity {
            id: format!("bulk-{i}"),
            recorded_at_ms: anchor + i as i64,
            duration_ms: 1_500,
            source_label: "麦克风".into(),
            stage: "filtered_noise".into(),
            transcript_excerpt: String::new(),
            project_id: None,
            project_title: None,
            timeline_entry_id: None,
            entities_extracted: 0,
            detail: "已过滤短噪音/静音片段，未写入知识库".into(),
        });
    }
    let DesktopView::AudioCaptureStatus {
        recent_activities: bounded,
        ..
    } = ask(&root, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("expected AudioCaptureStatus");
    };
    assert_eq!(bounded.len(), MAX_RECENT_AUDIO_ACTIVITIES);

    // 4. Cold-restart hydration: reopen same profile and verify recent_activities hydrates from KB.
    drop(bridge);
    root.native_stop_before_exit().unwrap();
    }
    let reopened = DesktopRoot::open(&profile_path, None).unwrap();
    let DesktopView::AudioCaptureStatus {
        recent_activities: hydrated,
        last_activity_at_ms: hydrated_last,
        ..
    } = ask(&reopened, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("expected AudioCaptureStatus after reopen");
    };
    assert!(
        hydrated
            .iter()
            .any(|a| a.stage == "filed_project" && a.project_title.as_deref() == Some("麒麟语音专项")),
        "cold restart must hydrate recent filed voice activities from KB: {hydrated:?}"
    );
    assert!(
        hydrated.iter().any(|a| a.stage == "saved_audio_only"),
        "cold restart must hydrate saved_audio_only fallback entries from KB"
    );
    assert!(hydrated_last.is_some());

    // 5. Verify MigrationDesktop forwards and re-attaches native_audio_activity across Enter/Leave.
    reopened.native_stop_before_exit().unwrap();
    drop(reopened);
    let mig_dir = tempfile::tempdir().unwrap();
    let mig_root = DesktopRoot::open(mig_dir.path(), None).unwrap();
    let restart_path = mig_dir.path().to_path_buf();
    let migration = MigrationDesktop::new(
        mig_root,
        mig_dir.path().to_path_buf(),
        None,
        Arc::new(move || DesktopRoot::open(&restart_path, None).expect("reopen")),
        Arc::new(|_| Ok(None)),
    );
    let mig_events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mig_sink = mig_events.clone();
    migration.native_audio_activity(Arc::new(move |payload| {
        mig_sink.lock().unwrap().push(payload);
    }));
    ask_core(
        &migration,
        DesktopAction::PrimaryMigration {
            command: PrimaryMigrationCommand::Enter,
        },
    )
    .unwrap();
    ask_core(
        &migration,
        DesktopAction::PrimaryMigration {
            command: PrimaryMigrationCommand::Leave,
        },
    )
    .unwrap();
    let DesktopView::AudioCaptureStatus {
        processing_stage: mig_stage,
        ..
    } = ask_core(&migration, DesktopAction::GetAudioCaptureStatus {}).unwrap()
    else {
        panic!("expected AudioCaptureStatus after Migration Leave");
    };
    assert_eq!(mig_stage, "idle");
    migration.native_stop_before_exit().unwrap();
}

#[test]
fn r51_nsis_uninstall_hooks_and_windows_bundle_cover_full_and_slim_cleanly() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let cleanup_nsh = workspace_root.join("packaging/windows-uninstall-cleanup.nsh");
    let worker_nsh = workspace_root.join("packaging/windows-worker-runtime.nsh");
    let bundle_py = workspace_root.join("tools/release/windows_bundle.py");

    let cleanup = std::fs::read_to_string(&cleanup_nsh).expect("read windows-uninstall-cleanup.nsh");
    for required in [
        "!macro NSIS_HOOK_PREUNINSTALL",
        "taskkill /F /T /IM memoweave-desktop.exe",
        "taskkill /F /T /IM screen-worker.exe",
        "taskkill /F /T /IM window-control-worker.exe",
        "Sleep 350",
        "!macro NSIS_HOOK_POSTUNINSTALL",
        r#"DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "MemoWeave""#,
        r#"RMDir /r "$INSTDIR\local-runtime""#,
        r#"RMDir /r "$INSTDIR\pi-runtime""#,
        r#"RMDir /r "$INSTDIR\native-workers""#,
        r#"RMDir "$INSTDIR""#,
        "$DeleteAppDataCheckboxState = 1",
        r#"RMDir /r "$LOCALAPPDATA\MemoWeave""#,
        r#"RMDir /r "$APPDATA\MemoWeave""#,
        r#"RMDir /r "$LOCALAPPDATA\${BUNDLEID}""#,
        r#"RMDir /r "$APPDATA\${BUNDLEID}""#,
        r#"RMDir /r "$LOCALAPPDATA\织记.exe.WebView2""#,
        r#"RMDir /r "$LOCALAPPDATA\memoweave-desktop.exe.WebView2""#,
        r#"DeleteRegKey HKCU "Software\MemoWeave""#,
        "Sleep 450",
    ] {
        assert!(
            cleanup.contains(required),
            "windows-uninstall-cleanup.nsh missing required clause: {required}"
        );
    }

    let worker = std::fs::read_to_string(&worker_nsh).expect("read windows-worker-runtime.nsh");
    assert!(
        worker.contains(r#"!include "${__FILEDIR__}\windows-uninstall-cleanup.nsh""#),
        "windows-worker-runtime.nsh must include windows-uninstall-cleanup.nsh"
    );

    let bundle = std::fs::read_to_string(&bundle_py).expect("read windows_bundle.py");
    assert!(
        bundle.contains("windows-uninstall-cleanup.nsh")
            && bundle.contains("windows-worker-runtime.nsh")
            && bundle.contains("resolve_installer_hooks(bool(args.worker_runtime))"),
        "windows_bundle.py must attach uninstall cleanup hooks for both --slim and --worker-runtime"
    );

    for spawner_rel in [
        "crates/app-runtime/src/desktop_agent.rs",
        "crates/execution/src/adapters/codex.rs",
        "crates/ingestion/src/importers.rs",
        "crates/model-gateway/src/agent_discovery.rs",
        "crates/model-gateway/src/local_provider.rs",
    ] {
        let src = std::fs::read_to_string(workspace_root.join(spawner_rel))
            .unwrap_or_else(|e| panic!("read {spawner_rel}: {e}"));
        assert!(
            src.contains("PYTHONDONTWRITEBYTECODE"),
            "{spawner_rel} must set PYTHONDONTWRITEBYTECODE=1 to prevent runtime .pyc accumulation"
        );
    }
}

#[test]
fn p1_01_export_knowledge_blocks_windows_partial_path_approval_bypass() {
    let (_dir, root) = open_enabled_root();
    for bad_dir in [
        r"\Users\Public",
        "/Windows/Temp",
        "D:escape",
        "C:escape",
        r"\\server\share",
        "//server/share",
    ] {
        let args = json!({ "scope": "all", "format": "markdown", "output_dir": bad_dir });
        assert_eq!(
            AppControlRegistry::effective_risk_tier(Some(&root), "memoweave_export_knowledge", &args),
            Some(RiskTier::ApprovalRequired),
            "partial/UNC output_dir {bad_dir:?} MUST NOT bypass ApprovalRequired"
        );
        let unapproved =
            AppControlRegistry::execute_from_bridge(&root, "memoweave_export_knowledge", &args, false);
        assert!(!unapproved.ok);
        assert!(unapproved.approval_required);
        let approved =
            AppControlRegistry::execute_from_bridge(&root, "memoweave_export_knowledge", &args, true);
        assert!(!approved.ok, "even with approval, traversal/partial/UNC path {bad_dir:?} MUST fail");
        assert_eq!(
            approved.error.as_ref().map(|e| e.code.as_str()),
            Some("invalid_export_path")
        );
    }
}

#[test]
fn p1_02_hardened_risk_tiers_and_emergency_stop_guards() {
    let (_dir, root) = open_enabled_root();

    // Seed initial perception denylist so relaxation vs tightening can be tested accurately.
    let DesktopView::PerceptionPolicy { mut policy } =
        ask(&root, DesktopAction::GetPerceptionPolicy {}).unwrap()
    else {
        panic!("expected PerceptionPolicy");
    };
    policy.denied_process_names = vec!["keepass.exe".into(), "secretapp.exe".into()];
    policy.denied_title_keywords = vec!["薪资".into(), "机密".into()];
    policy.watchlist_mode = "watchlist_only".into();
    ask(
        &root,
        DesktopAction::SavePerceptionPolicy {
            expected_revision: Some(policy.revision),
            policy,
        },
    )
    .unwrap();

    // 1. Every hardened ApprovalRequired action across phone_sync, capture_and_perception, and app_settings
    let must_require_approval: &[(&str, Value)] = &[
        ("memoweave_phone_sync", json!({"action": "start_listener"})),
        ("memoweave_phone_sync", json!({"action": "create_pair_code"})),
        (
            "memoweave_phone_sync",
            json!({"action": "grant_capture", "device_id": "00000000-0000-0000-0000-000000000001"}),
        ),
        ("memoweave_capture_and_perception", json!({"action": "start_audio"})),
        ("memoweave_capture_and_perception", json!({"action": "mic_self_check"})),
        ("memoweave_capture_and_perception", json!({"action": "start_screen"})),
        ("memoweave_capture_and_perception", json!({"action": "resume_all"})),
        (
            "memoweave_capture_and_perception",
            json!({"action": "snooze_today", "clear": true}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "image_vision_enabled": true}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "allow_visual_chat_context": true}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "watchlist_mode": "all_except_denied"}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "denied_process_names": ["keepass.exe"]}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "denied_title_keywords": ["薪资"]}),
        ),
        (
            "memoweave_app_settings",
            json!({"action": "update_retention", "work_days": 30}),
        ),
        (
            "memoweave_app_settings",
            json!({"action": "analyze_folder_for_import", "path": "C:\\Temp"}),
        ),
        (
            "memoweave_app_settings",
            json!({"action": "add_watched_folder", "path": "C:\\Temp"}),
        ),
        (
            "memoweave_app_settings",
            json!({"action": "scan_watched_folder"}),
        ),
        (
            "memoweave_app_settings",
            json!({"action": "set_ergonomics", "launch_at_login": true}),
        ),
        (
            "memoweave_kb_manage",
            json!({"action": "start_deep_weave", "scope": "recent_7d"}),
        ),
        (
            "memoweave_kb_manage",
            json!({"action": "resume_deep_weave", "run_id": "weave-demo"}),
        ),
    ];

    let (regs, resolvers) = AppControlRegistry::build_tool_registrations(Arc::downgrade(&root));
    let prof = root.profile().clone();
    let mut broker = ToolBroker::new(
        regs,
        Arc::new(move || prof.policy().cache_stamp().ok().map(|s| s.epochs)),
    )
    .unwrap();
    for (n, r) in resolvers {
        broker = broker.with_impact_resolver(n, r);
    }
    let sid = RunId::new();
    broker
        .open_session(
            sid,
            BTreeSet::from([app_control_resource()]),
            BackendToolControl::CoreMediated,
        )
        .unwrap();
    broker
        .change_mode(sid, 1, SessionMode::RequestApproval, true)
        .unwrap();

    for (idx, (tool, args)) in must_require_approval.iter().enumerate() {
        assert_eq!(
            AppControlRegistry::effective_risk_tier(Some(&root), tool, args),
            Some(RiskTier::ApprovalRequired),
            "expected ApprovalRequired for {tool} {args}"
        );
        let outcome = AppControlRegistry::execute_from_bridge(&root, tool, args, false);
        assert!(!outcome.ok, "bridge without approval must refuse {tool} {args}");
        assert!(
            outcome.approval_required,
            "bridge must set approval_required=true for {tool} {args}"
        );
        let prep = broker
            .prepare(sid, RunId::new(), tool, args.clone(), 500 + idx as u64)
            .expect(&format!("ToolBroker prepare failed for {tool} {args}"));
        assert!(
            prep.needs_approval,
            "FC ToolBroker MUST set needs_approval=true for {tool} {args}"
        );
    }

    // 2. Non-relaxing / privacy-tightening / safe actions remain ReversibleLocal
    let reversible_cases: &[(&str, Value)] = &[
        ("memoweave_phone_sync", json!({"action": "stop_listener"})),
        ("memoweave_capture_and_perception", json!({"action": "pause_all"})),
        ("memoweave_capture_and_perception", json!({"action": "snooze_today"})),
        (
            "memoweave_capture_and_perception",
            json!({"action": "snooze_today", "clear": false}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "image_vision_enabled": false, "allow_visual_chat_context": false}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "watchlist_mode": "watchlist_only"}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "denied_process_names": ["keepass.exe", "secretapp.exe", "extra.exe"]}),
        ),
        (
            "memoweave_capture_and_perception",
            json!({"action": "update_policy", "denied_title_keywords": ["薪资", "机密", "私密"]}),
        ),
        (
            "memoweave_app_settings",
            json!({"action": "set_ergonomics", "launch_at_login": false}),
        ),
        (
            "memoweave_app_settings",
            json!({"action": "set_ergonomics", "shortcuts_enabled": true}),
        ),
    ];
    for (tool, args) in reversible_cases {
        assert_eq!(
            AppControlRegistry::effective_risk_tier(Some(&root), tool, args),
            Some(RiskTier::ReversibleLocal),
            "expected ReversibleLocal for {tool} {args}"
        );
    }

    // 3. Static classifier (root=None) conservatively classifies denylist updates as ApprovalRequired
    assert_eq!(
        AppControlRegistry::effective_risk_tier(
            None,
            "memoweave_capture_and_perception",
            &json!({"action": "update_policy", "denied_process_names": ["a.exe"]})
        ),
        Some(RiskTier::ApprovalRequired)
    );
    assert_ne!(
        AppControlRegistry::effective_risk_tier(
            None,
            "memoweave_app_settings",
            &json!({"action": "analyze_folder_for_import", "path": "C:\\Temp"})
        ),
        Some(RiskTier::ReadOnly),
        "analyze_folder_for_import must NEVER be ReadOnly"
    );

    // 4. Emergency Stop MUST strictly block analyze_folder_for_import (both unapproved & approved)
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let analyze_args = json!({"action": "analyze_folder_for_import", "path": "C:\\Temp"});
    for allow_high_risk in [false, true] {
        let stopped = AppControlRegistry::execute_from_bridge(
            &root,
            "memoweave_app_settings",
            &analyze_args,
            allow_high_risk,
        );
        assert!(!stopped.ok);
        assert_eq!(
            stopped.error.as_ref().map(|e| e.code.as_str()),
            Some("global_work_stopped"),
            "Emergency Stop must block analyze_folder_for_import (allow_high_risk={allow_high_risk})"
        );
    }
}

#[test]
fn p1_10_fixed_tool_schemas_grooming_phone_sync_and_settings_targets() {
    let (_dir, root) = open_enabled_root();

    // 1. memoweave_kb_manage: decision enum == ["accept", "dismiss", "merge", "supersede"], legacy "reject" maps to "dismiss"
    let kb_manage_spec = AppControlRegistry::tool_spec("memoweave_kb_manage").unwrap();
    let decision_enum: Vec<&str> = kb_manage_spec.input_schema["properties"]["decision"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        decision_enum,
        vec!["accept", "dismiss", "merge", "supersede"]
    );

    let kb = root.kb_store_for_test();
    for (pid, fp) in [("prop-dismiss", "fp-dismiss"), ("prop-reject", "fp-reject")] {
        kb.commit_kbg("seed_groom_test", &pid, |tx| {
            tx.execute(
                "INSERT INTO kbg_groom_proposals(id, kind, status, title, summary, payload_json, fingerprint, created_ms, updated_ms, resolved_ms)
                 VALUES(?1, 'value_conflict', 'pending', '测试建议', '摘要', '{}', ?2, 100, 100, NULL)",
                memoweave_storage::rusqlite::params![pid, fp],
            )?;
            Ok(json!({ "id": pid }))
        })
        .unwrap();
    }
    let out_dismiss = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_manage",
        &json!({ "action": "apply_grooming", "proposal_id": "prop-dismiss", "decision": "dismiss" }),
        false,
    );
    assert!(out_dismiss.ok, "apply_grooming dismiss failed: {:?}", out_dismiss.error);
    assert_eq!(out_dismiss.result.unwrap()["proposal"]["status"], "dismissed");

    let out_legacy_reject = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_manage",
        &json!({ "action": "apply_grooming", "proposal_id": "prop-reject", "decision": "reject" }),
        false,
    );
    assert!(
        out_legacy_reject.ok,
        "apply_grooming legacy reject->dismiss mapping failed: {:?}",
        out_legacy_reject.error
    );
    assert_eq!(
        out_legacy_reject.result.unwrap()["proposal"]["status"],
        "dismissed"
    );

    // 2. memoweave_phone_sync: schema drops invalid 0.0.0.0:38443 default & omitted address binds real LAN/loopback
    let phone_spec = AppControlRegistry::tool_spec("memoweave_phone_sync").unwrap();
    let addr_desc = phone_spec.input_schema["properties"]["address"]["description"]
        .as_str()
        .unwrap();
    assert!(
        !addr_desc.contains("38443"),
        "address schema description must not reference broken port 38443: {addr_desc}"
    );
    assert!(
        addr_desc.contains("37277"),
        "address schema description should document canonical port 37277: {addr_desc}"
    );
    let started = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_phone_sync",
        &json!({ "action": "start_listener" }),
        true,
    );
    // Note: if port 37277 is already bound by another local instance, the error must NOT be an invalid 0.0.0.0 address error.
    if started.ok {
        let stop = AppControlRegistry::execute_from_bridge(
            &root,
            "memoweave_phone_sync",
            &json!({ "action": "stop_listener" }),
            false,
        );
        assert!(stop.ok);
    } else {
        let err = started.error.as_ref().unwrap();
        assert!(
            !err.message.contains("0.0.0.0") && err.code != "invalid_address",
            "omitted address must NOT fail with invalid 0.0.0.0 address: {err:?}"
        );
    }

    // 3. memoweave_workspace_navigate: settings_target enum matches apps/windows/src/features/settings/settingsMeta.tsx 1-for-1
    let nav_spec = AppControlRegistry::tool_spec("memoweave_workspace_navigate").unwrap();
    let schema_targets: Vec<String> = nav_spec.input_schema["properties"]["settings_target"]["enum"]
        .as_array()
        .expect("settings_target must declare an enum")
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let settings_meta_path = manifest_dir
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("apps/windows/src/features/settings/settingsMeta.tsx");
    let settings_meta = std::fs::read_to_string(&settings_meta_path).expect("read settingsMeta.tsx");
    let start = settings_meta
        .find("export const settingsTargets = {")
        .expect("find settingsTargets");
    let block = &settings_meta[start..];
    let end = block.find("} as const;").expect("find end of settingsTargets");
    let ts_keys: Vec<String> = block[..end]
        .lines()
        .skip(1)
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("//") {
                return None;
            }
            trimmed.split_once(':').map(|(k, _)| k.trim().to_owned())
        })
        .collect();
    assert_eq!(
        schema_targets, ts_keys,
        "memoweave_workspace_navigate settings_target enum MUST match settingsMeta.tsx settingsTargets verbatim"
    );
    for legacy_invalid in ["llm", "data", "phone_sync"] {
        assert!(
            !schema_targets.iter().any(|k| k == legacy_invalid),
            "non-existent target {legacy_invalid:?} must not appear in settings_target enum"
        );
        let bad_nav = AppControlRegistry::execute_from_bridge(
            &root,
            "memoweave_workspace_navigate",
            &json!({ "action": "navigate", "page": "settings", "settings_target": legacy_invalid }),
            false,
        );
        assert!(!bad_nav.ok, "invalid settings_target {legacy_invalid:?} must be rejected");
        assert_eq!(
            bad_nav.error.as_ref().map(|e| e.code.as_str()),
            Some("invalid_arguments")
        );
    }
    for valid_target in ["builtin_llm", "retention", "phone", "watched_folders", "local_mcp"] {
        let ok_nav = AppControlRegistry::execute_from_bridge(
            &root,
            "memoweave_workspace_navigate",
            &json!({ "action": "navigate", "page": "settings", "settings_target": valid_target }),
            false,
        );
        assert!(
            ok_nav.ok,
            "valid settings_target {valid_target:?} must succeed: {:?}",
            ok_nav.error
        );
    }
}

#[test]
fn nextgen_second_brain_kb_tools_neighborhood_commitments_digest_and_quick_capture() {
    let (_dir, root) = open_enabled_root();
    let today = crate::kb_context::current_shanghai_date();
    let now = crate::kb_store::now_ms();
    let kb = root.kb_store_for_test();

    // Seed a 2-hop graph: Project "星桥二期" <- Edge -> Person "林澈" <- Edge -> Topic "异地容灾"
    let proj_node = StoredKbNode {
        id: "proj-starbridge".into(),
        kind: "project".into(),
        title: "星桥二期".into(),
        summary: "核心分布式同步与架构演进项目".into(),
        tags: vec!["重点项目".into()],
        aliases: vec!["StarBridge V2".into()],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "user".into(),
        evidence_ids: vec!["ev-starbridge-1".into()],
        created_ms: now - 3_600_000,
        updated_ms: now - 1_800_000,
        deleted: false,
    };
    let person_node = StoredKbNode {
        id: "person-linche".into(),
        kind: "person".into(),
        title: "林澈".into(),
        summary: "架构负责人".into(),
        tags: vec![],
        aliases: vec!["Lin".into()],
        project_id: Some("proj-starbridge".into()),
        role: Some("主架构师".into()),
        identity: None,
        verified: true,
        origin: "user".into(),
        evidence_ids: vec!["ev-lin-1".into()],
        created_ms: now - 3_600_000,
        updated_ms: now - 900_000,
        deleted: false,
    };
    let topic_node = StoredKbNode {
        id: "topic-dr".into(),
        kind: "topic".into(),
        title: "异地容灾演练".into(),
        summary: "Q4 双活切换方案".into(),
        tags: vec!["稳定性".into()],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: false,
        origin: "user".into(),
        evidence_ids: vec!["ev-dr-1".into()],
        created_ms: now - 3_600_000,
        updated_ms: now - 600_000,
        deleted: false,
    };
    for n in [&proj_node, &person_node, &topic_node] {
        kb.upsert_node(n).unwrap();
    }
    kb.upsert_edge(&StoredKbEdge {
        id: "e-proj-person".into(),
        from_id: "proj-starbridge".into(),
        to_id: "person-linche".into(),
        relation: "owned_by".into(),
        relation_label: "负责人".into(),
        note: Some("一期延续".into()),
        origin: "user".into(),
        evidence_ids: vec![],
        created_ms: now,
        updated_ms: now,
        deleted: false,
    })
    .unwrap();
    kb.upsert_edge(&StoredKbEdge {
        id: "e-person-topic".into(),
        from_id: "person-linche".into(),
        to_id: "topic-dr".into(),
        relation: "related".into(),
        relation_label: "牵头".into(),
        note: None,
        origin: "user".into(),
        evidence_ids: vec![],
        created_ms: now,
        updated_ms: now,
        deleted: false,
    })
    .unwrap();

    // 1. quick_capture_note (todo + decision with KG node creation)
    let cap_todo = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_manage",
        &json!({
            "action": "quick_capture_note",
            "entry_type": "todo",
            "title": "周五前提交星桥二期容灾压测报告",
            "body": "需要包含 RTO/RPO 实测数据",
            "project_id": "proj-starbridge",
            "occurred_date": "2026-01-05",
            "tags": ["容灾"]
        }),
        false,
    );
    assert!(cap_todo.ok, "quick_capture_note todo failed: {:?}", cap_todo.error);
    let todo_res = cap_todo.result.unwrap();
    assert_eq!(todo_res["undo_available"], true);
    assert_eq!(todo_res["entry"]["todo_status"], "open");
    let todo_entry_id = todo_res["entry"]["id"].as_str().unwrap().to_owned();

    let cap_dec = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_manage",
        &json!({
            "action": "quick_capture_note",
            "entry_type": "decision",
            "title": "星桥二期切换采用蓝绿发布",
            "body": "评审会全票通过",
            "project_id": "proj-starbridge",
            "occurred_date": today
        }),
        false,
    );
    assert!(cap_dec.ok, "quick_capture_note decision failed: {:?}", cap_dec.error);
    let dec_res = cap_dec.result.unwrap();
    assert_eq!(dec_res["node"]["kind"], "decision");

    // 2. get_node_neighborhood (2 hops via alias query)
    let neigh = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_query",
        &json!({
            "action": "get_node_neighborhood",
            "query": "StarBridge V2",
            "hops": 2,
            "include_timeline": true
        }),
        false,
    );
    assert!(neigh.ok, "get_node_neighborhood failed: {:?}", neigh.error);
    let neigh_val = neigh.result.unwrap();
    assert_eq!(neigh_val["status"], "ok");
    assert_eq!(neigh_val["focal_node"]["id"], "proj-starbridge");
    let neighbor_ids: BTreeSet<&str> = neigh_val["neighbors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["id"].as_str())
        .collect();
    assert!(neighbor_ids.contains("person-linche"), "1-hop neighbor missing");
    assert!(neighbor_ids.contains("topic-dr"), "2-hop neighbor missing");
    assert!(
        neigh_val["citations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["evidence_id"] == "ev-starbridge-1")
    );
    assert!(
        !neigh_val["linked_timeline"].as_array().unwrap().is_empty(),
        "linked timeline entries must appear in neighborhood"
    );

    // 3. list_open_commitments detects overdue open todo
    let comm = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_query",
        &json!({
            "action": "list_open_commitments",
            "project_id": "proj-starbridge",
            "status": "open"
        }),
        false,
    );
    assert!(comm.ok, "list_open_commitments failed: {:?}", comm.error);
    let comm_val = comm.result.unwrap();
    assert_eq!(comm_val["total_matched"], 1);
    assert_eq!(comm_val["overdue_count"], 1);
    assert_eq!(comm_val["commitments"][0]["id"], todo_entry_id);
    assert_eq!(comm_val["commitments"][0]["overdue"], true);

    // 4. complete_commitment marks todo done & appends audit note
    let done = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_manage",
        &json!({
            "action": "complete_commitment",
            "entry_id": todo_entry_id,
            "todo_status": "done",
            "note": "已归档至评审目录"
        }),
        false,
    );
    assert!(done.ok, "complete_commitment failed: {:?}", done.error);
    let done_val = done.result.unwrap();
    assert_eq!(done_val["previous_status"], "open");
    assert_eq!(done_val["current_status"], "done");
    assert_eq!(done_val["undo_available"], true);
    assert!(done_val["entry"]["body"].as_str().unwrap().contains("已归档至评审目录"));

    let comm_after = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_query",
        &json!({
            "action": "list_open_commitments",
            "project_id": "proj-starbridge",
            "status": "open"
        }),
        false,
    );
    assert_eq!(comm_after.result.unwrap()["total_matched"], 0);

    // 5. get_daily_digest aggregates today's timeline entries & active nodes
    let digest = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_query",
        &json!({
            "action": "get_daily_digest",
            "date": today,
            "days": 1
        }),
        false,
    );
    assert!(digest.ok, "get_daily_digest failed: {:?}", digest.error);
    let d_val = digest.result.unwrap();
    assert!(d_val["stats"]["timeline_count"].as_u64().unwrap() >= 1);
    assert!(d_val["stats"]["active_node_count"].as_u64().unwrap() >= 3);
}

#[test]
fn p1_scope_and_memory_consent_enforced_across_kb_manage_export_and_scoped_bridge() {
    // 1. Memory OFF (default fresh profile) blocks memoweave_kb_query, memoweave_kb_manage AND memoweave_export_knowledge
    let dir_off = tempfile::tempdir().unwrap();
    let root_off = DesktopRoot::open(dir_off.path(), None).unwrap();
    for (tool, args) in [
        ("memoweave_kb_query", json!({ "action": "health_report" })),
        (
            "memoweave_kb_manage",
            json!({ "action": "quick_capture_note", "title": "不应写入" }),
        ),
        (
            "memoweave_export_knowledge",
            json!({ "scope": "all", "format": "markdown" }),
        ),
    ] {
        let out = AppControlRegistry::execute_from_bridge(&root_off, tool, &args, false);
        assert!(!out.ok, "{tool} must fail when work memory is disabled");
        assert_eq!(
            out.error.as_ref().map(|e| e.code.as_str()),
            Some("memory_disabled"),
            "{tool} expected memory_disabled"
        );
    }

    // 2. Memory ON, but bridge config has UseScope::RunOnly -> blocks KB query/manage/export while allowing UI preferences!
    let (_dir_on, root_on) = open_enabled_root();
    let mut cfg = root_on.build_app_control_retrieval_config();
    cfg.retrieval_scope = memoweave_policy::UseScope::RunOnly {
        run_id: RunId::new(),
    };

    for (tool, args) in [
        ("memoweave_kb_query", json!({ "action": "list_open_commitments" })),
        (
            "memoweave_kb_manage",
            json!({ "action": "quick_capture_note", "title": "RunOnly 拦截" }),
        ),
        (
            "memoweave_export_knowledge",
            json!({ "scope": "all", "format": "markdown" }),
        ),
    ] {
        let out = AppControlRegistry::execute_from_bridge_scoped(&root_on, tool, &args, &cfg);
        assert!(!out.ok, "{tool} must be blocked under RunOnly bridge scope");
        assert_eq!(
            out.error.as_ref().map(|e| e.code.as_str()),
            Some("memory_scope_not_authorized"),
            "{tool} expected memory_scope_not_authorized"
        );
    }
    let ui_ok = AppControlRegistry::execute_from_bridge_scoped(
        &root_on,
        "memoweave_ui_preferences",
        &json!({ "action": "set", "font_size_px": 17 }),
        &cfg,
    );
    assert!(
        ui_ok.ok,
        "non-memory UI tool must still work under RunOnly scope: {:?}",
        ui_ok.error
    );

    // 3. Bridge diagnostics payload reports accurate state with zero token leakage
    let diag = AppControlRegistry::bridge_diagnostics_payload(Some(&root_on), 2, 8, false, false, 1, 4);
    assert_eq!(diag["ok"], true);
    assert_eq!(diag["tool_count"], 10);
    assert_eq!(diag["calls_used"], 2);
    assert_eq!(diag["calls_remaining"], 6);
    assert_eq!(diag["memory_scope_authorized"], false);
    assert_eq!(diag["globally_stopped"], false);
    assert_eq!(diag["memory_enabled"], true);
    assert!(!diag.to_string().contains("token"));
}

#[test]
fn p1_p2_verifier_guards_source_policy_multiref_bookmarks_merges_and_ascii_boundaries() {
    use memoweave_domain::{GrantId, OccurrenceTime, RevisionId, RevisionRef, SourceKind, SourceRef, StreamId, TemporalContext, TimeMark};
    use memoweave_ingestion::{
        Availability, ImportPurpose, ProcessingState, SourceAvailability, SourceLifecycle,
        SourceRecord, UnavailableReason,
    };
    use memoweave_policy::{Channel, Grant, Permission, Resource, UseScope};
    use memoweave_storage::rusqlite;
    use sha2::{Digest, Sha256};

    let (_dir, root) = open_enabled_root();
    let profile = root.profile().clone();
    let snap = profile.policy().snapshot().unwrap();
    let res_ok = Resource { channel: Channel::File, id: "ok-policy-doc".into() };
    let res_secret = Resource { channel: Channel::File, id: "secret-policy-doc".into() };
    let mut grants = snap.grants;
    for res in [&res_ok, &res_secret] {
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [res.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
    }
    profile
        .policy()
        .replace_grants(snap.epochs.policy, grants, "verifier-source-policy-test")
        .unwrap();

    let producer_sources = Arc::new(memoweave_ingestion::SourceStore::new(
        profile.storage().module_writer("ING").unwrap(),
        profile.storage().read_view(),
        Arc::new(profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    ));
    let epochs = profile.policy().cache_stamp().unwrap().epochs;
    let now_tm = TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let unavailable = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let seed_source = |res: Resource, name: &str, text: &str| -> SourceRef {
        let sr = SourceRef {
            device_id: profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let rev = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let rec = SourceRecord {
            schema_version: 1,
            source: sr.clone(),
            revision: rev,
            kind: SourceKind::ImportedDocument,
            resource: res,
            display_name: name.into(),
            mime_type: "text/markdown".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: now_tm.clone() },
                captured_at: now_tm.clone(),
                received_at: now_tm.clone(),
                recorded_at: now_tm.clone(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                excerpt: unavailable.clone(),
                transcript: unavailable.clone(),
                image: unavailable.clone(),
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        producer_sources.accept(rec, text.as_bytes()).unwrap();
        sr
    };
    let sr_ok = seed_source(res_ok, "public.md", "公开项目资料");
    let sr_secret = seed_source(res_secret, "secret.md", "受限机密资料");

    let kb = root.kb_store_for_test();
    let now = crate::kb_store::now_ms();
    let today = crate::kb_context::current_shanghai_date();

    // Seed short ASCII node "AI" + merged project pair ("proj-old" -> "proj-canon")
    for (id, kind, title) in [
        ("node-ai", "topic", "AI"),
        ("proj-canon", "project", "星河主项目"),
        ("proj-old", "project", "星河旧称"),
    ] {
        kb.upsert_node(&crate::kb_store::StoredKbNode {
            id: id.into(),
            kind: kind.into(),
            title: title.into(),
            summary: format!("{title} 摘要"),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: now,
            updated_ms: now,
            deleted: false,
        })
        .unwrap();
    }
    kb.record_merges("proj-canon", &[("proj-old".into(), "星河旧称".into())])
        .unwrap();
    // Simulate a non-deleted stale row for the merged-away node ID to prove resolve_merge_target excludes it.
    kb.upsert_node(&crate::kb_store::StoredKbNode {
        id: "proj-old".into(),
        kind: "project".into(),
        title: "星河旧称".into(),
        summary: "已合并旧节点".into(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: now,
        updated_ms: now,
        deleted: false,
    })
    .unwrap();

    // Seed timeline entries:
    // 1) Permitted single-ref todo (uses legacy merged project_id "proj-old" + real "AI" token)
    let eid_ok = EntityId::new();
    // 2) Denied single-ref todo (linked to sr_secret)
    let eid_secret = EntityId::new();
    // 3) Multi-ref todo (has sr_ok AND sr_secret -> MUST be blocked by refs.iter().all)
    let eid_mixed = EntityId::new();
    // 4) Permitted entry containing "email" (must NOT match ASCII node "AI"!)
    let eid_email = EntityId::new();
    for (id, title, body, proj, sref, extras, todo_st) in [
        (
            eid_ok,
            "讨论 AI 架构评审",
            "跟进星河旧称下的 AI 方案",
            Some("proj-old"),
            Some(sr_ok.clone()),
            vec![],
            Some("open"),
        ),
        (
            eid_secret,
            "绝密 AI 薪资待办",
            "绝密内容不应泄露",
            Some("proj-canon"),
            Some(sr_secret.clone()),
            vec![],
            Some("open"),
        ),
        (
            eid_mixed,
            "混合来源 AI 汇总待办",
            "同时挂接公开与受限来源",
            Some("proj-canon"),
            Some(sr_ok.clone()),
            vec![sr_secret.clone()],
            Some("open"),
        ),
        (
            eid_email,
            "Reply to email about weekly sync",
            "Check email inbox and good morning notes",
            None,
            Some(sr_ok.clone()),
            vec![],
            None,
        ),
    ] {
        kb.upsert_timeline_entry(&crate::kb_store::StoredTimelineEntry {
            id,
            entry_type: if todo_st.is_some() { "todo" } else { "note" }.into(),
            source_type: "manual".into(),
            title: title.into(),
            body: body.into(),
            occurred_date: today.clone(),
            occurred_time: "10:00".into(),
            occurred_ms: now,
            tags: vec![],
            project_id: proj.map(str::to_owned),
            person_ids: vec![],
            todo_status: todo_st.map(str::to_owned),
            source_ref: sref,
            extra_source_refs: extras,
            source_label: None,
            dedupe_key: None,
            created_ms: now,
            updated_ms: now,
            deleted: false,
        })
        .unwrap();
    }

    // Seed 3 voice bookmarks dated today: allowed, denied-by-source, pending-unlinked
    kb.commit_kbg("seed_verifier_bookmarks", "test", |tx| {
        for (bid, sid, tid, label) in [
            ("bm-ok", Some(sr_ok.idempotency_key()), Some(eid_ok.to_string()), "公开录音重点"),
            ("bm-secret", Some(sr_secret.idempotency_key()), Some(eid_secret.to_string()), "受限录音重点"),
            ("bm-pending", Some(format!("mobile-bm-pending:{now}")), None, "待关联手机标记"),
        ] {
            tx.execute(
                "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at) VALUES(?1,?2,?3,1200,?4,'highlight','',?5)",
                rusqlite::params![bid, sid, tid, label, now],
            )?;
        }
        Ok(json!({"seeded": 3}))
    })
    .unwrap();

    // Config A: allowed_source_ids = None, permit_source denies "secret-policy-doc"
    let mut cfg_policy = root.build_app_control_retrieval_config();
    cfg_policy.sources = producer_sources.clone();
    cfg_policy.allowed_source_ids = None;
    cfg_policy.permit_source = Arc::new(|rec| rec.resource.id != "secret-policy-doc");

    // 1. P1 permit_source + multi-ref all() + P2 ASCII word-boundary in get_node_neighborhood
    let neigh = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "get_node_neighborhood", "node_id": "node-ai", "include_timeline": true }),
        &cfg_policy,
    );
    assert!(neigh.ok, "get_node_neighborhood failed: {:?}", neigh.error);
    let neigh_tl_ids: BTreeSet<String> = neigh.result.unwrap()["linked_timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["id"].as_str().map(str::to_owned))
        .collect();
    assert!(neigh_tl_ids.contains(&eid_ok.to_string()), "permitted 'AI' entry must appear");
    assert!(!neigh_tl_ids.contains(&eid_secret.to_string()), "permit_source-denied entry must NOT leak");
    assert!(!neigh_tl_ids.contains(&eid_mixed.to_string()), "multi-ref entry with one denied ref must NOT leak");
    assert!(!neigh_tl_ids.contains(&eid_email.to_string()), "'email' must NOT false-match ASCII node 'AI'");

    // 2. P1 permit_source + multi-ref + P2 merged project_id resolution in list_open_commitments
    for query_pid in ["proj-canon", "proj-old"] {
        let comm = AppControlRegistry::execute_from_bridge_scoped(
            &root,
            "memoweave_kb_query",
            &json!({ "action": "list_open_commitments", "project_id": query_pid, "status": "open" }),
            &cfg_policy,
        );
        assert!(comm.ok, "list_open_commitments({query_pid}) failed: {:?}", comm.error);
        let comm_ids: BTreeSet<String> = comm.result.unwrap()["commitments"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["id"].as_str().map(str::to_owned))
            .collect();
        assert!(
            comm_ids.contains(&eid_ok.to_string()),
            "merged project_id filter '{query_pid}' must resolve 'proj-old' -> 'proj-canon'"
        );
        assert!(!comm_ids.contains(&eid_secret.to_string()), "denied entry must be excluded");
        assert!(!comm_ids.contains(&eid_mixed.to_string()), "mixed-ref entry must be excluded");
    }

    // 3. P1 get_daily_digest: filters timeline, filters voice_bookmarks (permit_source & allowlist), excludes merged-away active_nodes
    let dig = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "get_daily_digest", "date": today, "days": 1 }),
        &cfg_policy,
    );
    assert!(dig.ok, "get_daily_digest failed: {:?}", dig.error);
    let dig_val = dig.result.unwrap();
    let dig_tl_ids: BTreeSet<String> = dig_val["timeline_entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["id"].as_str().map(str::to_owned))
        .collect();
    assert!(dig_tl_ids.contains(&eid_ok.to_string()));
    assert!(!dig_tl_ids.contains(&eid_secret.to_string()));
    assert!(!dig_tl_ids.contains(&eid_mixed.to_string()));

    let dig_node_ids: BTreeSet<String> = dig_val["active_nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["id"].as_str().map(str::to_owned))
        .collect();
    assert!(dig_node_ids.contains("proj-canon"), "canonical merged target must appear");
    assert!(!dig_node_ids.contains("proj-old"), "merged-away duplicate node must NOT appear in active_nodes");

    let dig_bm_ids: BTreeSet<String> = dig_val["voice_bookmarks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str().map(str::to_owned))
        .collect();
    assert!(dig_bm_ids.contains("bm-ok"), "permitted bookmark must appear");
    assert!(!dig_bm_ids.contains("bm-secret"), "bookmark backed by denied source must NOT leak");

    // Config B: strict allowed_source_ids allowlist also filters out unlinked pending bookmarks
    let mut cfg_allowlist = root.build_app_control_retrieval_config();
    cfg_allowlist.sources = producer_sources;
    cfg_allowlist.allowed_source_ids = Some(BTreeSet::from([sr_ok.idempotency_key()]));
    let dig_allow = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "get_daily_digest", "date": today, "days": 1 }),
        &cfg_allowlist,
    );
    assert!(dig_allow.ok);
    let allow_bm_ids: BTreeSet<String> = dig_allow.result.unwrap()["voice_bookmarks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str().map(str::to_owned))
        .collect();
    assert!(allow_bm_ids.contains("bm-ok"));
    assert!(!allow_bm_ids.contains("bm-secret"));
    assert!(!allow_bm_ids.contains("bm-pending"), "pending unlinked bookmark must be excluded under restricted allowlist");
}

#[test]
fn phase2_typed_ipc_daily_digest_commitments_and_builtin_pi_insights_roundtrip() {
    let (_dir, root) = open_enabled_root();
    let kb = root.kb_store_for_test();
    let now = crate::kb_store::now_ms();
    let today = crate::kb_context::current_shanghai_date();

    kb.upsert_node(&crate::kb_store::StoredKbNode {
        id: "proj-p2".into(),
        kind: "project".into(),
        title: "织记二期协同".into(),
        summary: "桌面端与内置助手实时洞察协同".into(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: now,
        updated_ms: now,
        deleted: false,
    })
    .unwrap();

    let created = root
        .kb_create_timeline_entry_impl(&memoweave_desktop::KbCreateTimelineEntryInput {
            entry_type: "todo".into(),
            title: "联调桌面端 DailyPulse 与待办完成接口".into(),
            body: "确认撤销支持与紧急停止拦截".into(),
            occurred_date: "2026-01-10".into(),
            occurred_time: "09:30".into(),
            tags: vec!["二期".into()],
            project_id: Some("proj-p2".into()),
            person_ids: vec![],
            todo_status: Some("open".into()),
        })
        .unwrap();

    // 1. DesktopAction::KbListOpenCommitments returns typed KbOpenCommitmentsView
    let DesktopView::KbOpenCommitments { result: open_res } = ask(
        &root,
        DesktopAction::KbListOpenCommitments {
            status: Some("open".into()),
            query: None,
            project_id: Some("proj-p2".into()),
            date_from: None,
            date_to: None,
            limit: Some(20),
        },
    )
    .unwrap() else {
        panic!("expected DesktopView::KbOpenCommitments");
    };
    assert_eq!(open_res.total_matched, 1);
    assert_eq!(open_res.overdue_count, 1);
    assert_eq!(open_res.commitments[0].id, created.id);
    assert_eq!(open_res.commitments[0].overdue, true);

    // 2. DesktopAction::KbGetDailyDigest returns typed KbDailyDigestView
    let DesktopView::KbDailyDigest { digest } = ask(
        &root,
        DesktopAction::KbGetDailyDigest {
            date: Some(today.clone()),
            days: Some(1),
            limit: Some(20),
        },
    )
    .unwrap() else {
        panic!("expected DesktopView::KbDailyDigest");
    };
    assert_eq!(digest.current_date, today);
    assert_eq!(digest.days, 1);
    assert!(digest.active_nodes.iter().any(|n| n.id == "proj-p2"));
    assert!(digest.open_commitments.iter().any(|c| c.id == created.id));

    // 3. DesktopAction::KbCompleteCommitment marks done, returns previous_status & undo_available
    let DesktopView::KbCommitmentCompleted { result: comp } = ask(
        &root,
        DesktopAction::KbCompleteCommitment {
            entry_id: created.id,
            todo_status: "done".into(),
            note: Some("已通过联调测试".into()),
        },
    )
    .unwrap() else {
        panic!("expected DesktopView::KbCommitmentCompleted");
    };
    assert_eq!(comp.previous_status.as_deref(), Some("open"));
    assert_eq!(comp.current_status, "done");
    assert!(comp.undo_available);
    assert!(comp.entry.body.contains("已通过联调测试"));

    // Confirm open list is now empty
    let DesktopView::KbOpenCommitments { result: open_after } = ask(
        &root,
        DesktopAction::KbListOpenCommitments {
            status: Some("open".into()),
            query: None,
            project_id: Some("proj-p2".into()),
            date_from: None,
            date_to: None,
            limit: Some(20),
        },
    )
    .unwrap() else {
        panic!("expected DesktopView::KbOpenCommitments");
    };
    assert_eq!(open_after.total_matched, 0);

    // 4. MCP/FC complete_commitment accepts live "timeline:<uuid>" prefix & rejects non-timeline prefixes
    let reopen_res = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_manage",
        &json!({
            "action": "complete_commitment",
            "entry_id": format!("timeline:{}", created.id),
            "todo_status": "open",
        }),
        false,
    );
    assert!(
        reopen_res.ok,
        "timeline:<uuid> prefix must succeed: {:?}",
        reopen_res.error
    );
    let reopen_val = reopen_res.result.unwrap();
    assert_eq!(reopen_val["current_status"], "open");
    assert_eq!(reopen_val["previous_status"], "done");
    let bad_prefix = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_manage",
        &json!({
            "action": "complete_commitment",
            "entry_id": format!("bookmark:{}", created.id),
            "todo_status": "done",
        }),
        false,
    );
    assert!(!bad_prefix.ok, "bookmark:<uuid> must be rejected");
    assert_eq!(
        bad_prefix.error.as_ref().map(|e| e.code.as_str()),
        Some("invalid_arguments")
    );

    // 5. Built-in Pi fail-closed bookmark permission guard + TurnInsights dedup/merge/zeroize
    let deleted_tl = root
        .kb_create_timeline_entry_impl(&memoweave_desktop::KbCreateTimelineEntryInput {
            entry_type: "note".into(),
            title: "将被删除的时间线记录".into(),
            body: "敏感内容".into(),
            occurred_date: today.clone(),
            occurred_time: "10:00".into(),
            tags: vec![],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
        })
        .unwrap();
    root.kb_delete_timeline_entry_impl(deleted_tl.id).unwrap();
    let empty_allowed = std::collections::BTreeSet::new();
    let sources = root.build_app_control_retrieval_config().sources;
    assert!(
        !crate::desktop_pi::pi_bookmark_permitted(
            kb,
            &sources,
            &|_| true,
            &|_| true,
            Some("malformed-non-sourceref-id"),
            None,
            &empty_allowed,
        ),
        "unparseable non-empty source_id must fail closed"
    );
    assert!(
        !crate::desktop_pi::pi_bookmark_permitted(
            kb,
            &sources,
            &|_| true,
            &|_| true,
            None,
            Some(&deleted_tl.id.to_string()),
            &empty_allowed,
        ),
        "bookmark pointing to deleted timeline entry must fail closed"
    );
    assert!(
        !crate::desktop_pi::pi_bookmark_permitted(
            kb,
            &sources,
            &|_| true,
            &|_| false,
            None,
            Some(&created.id.to_string()),
            &empty_allowed,
        ),
        "bookmark pointing to denied timeline entry outside allowed_tls must fail closed"
    );
    assert!(
        crate::desktop_pi::pi_bookmark_permitted(
            kb,
            &sources,
            &|_| true,
            &|_| true,
            None,
            Some(&created.id.to_string()),
            &empty_allowed,
        ),
        "bookmark pointing to active permitted timeline entry must pass"
    );

    // 6. Emergency Stop immediately blocks DesktopAction::KbCompleteCommitment
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let blocked = ask(
        &root,
        DesktopAction::KbCompleteCommitment {
            entry_id: created.id,
            todo_status: "open".into(),
            note: None,
        },
    )
    .unwrap_err();
    assert_eq!(blocked.code, "global_work_stopped");

    let sub = crate::kb_context::KbContextSubgraph {
        cross_modal_evidence: vec![crate::kb_context::CrossModalEvidenceItem {
            id: "cm-1".into(),
            modality: "voice".into(),
            title: "评审录音".into(),
            excerpt: "确认上线日期".into(),
            occurred_date: Some(today.clone()),
            occurred_time: Some("11:00".into()),
            occurred_ms: Some(now),
            source_label: "麦克风".into(),
            citation_tag: format!("[语音 · {today} 11:00]"),
            linked_node_ids: vec!["proj-p2".into()],
            correlation_reasons: vec!["同项目关联".into()],
            relevance_score: 0.95,
        }],
        ..Default::default()
    };
    let mut acc = crate::desktop_pi::TurnInsights::default();
    acc.merge_from(crate::desktop_pi::map_kb_subgraph_insights(&sub));
    acc.merge_from(crate::desktop_pi::map_kb_subgraph_insights(&sub));
    assert_eq!(acc.cross_modal_evidence.len(), 1, "duplicate evidence id must dedupe");
    assert_eq!(acc.cross_modal_evidence[0].modality, "voice");
    acc.clear();
    assert!(acc.is_empty());
}

#[test]
fn phase4_14day_daily_digest_project_and_bookmark_rollups_and_schema_parity() {
    let (_dir, root) = open_enabled_root();
    let kb = root.kb_store_for_test();
    let now = crate::kb_store::now_ms();
    let today_str = crate::kb_context::current_shanghai_date();
    let today = chrono::NaiveDate::parse_from_str(&today_str, "%Y-%m-%d").unwrap();
    let ten_days_ago = (today - chrono::Duration::days(10))
        .format("%Y-%m-%d")
        .to_string();
    let twenty_days_ago = (today - chrono::Duration::days(20))
        .format("%Y-%m-%d")
        .to_string();

    // Seed canonical project + legacy merged project alias
    kb.upsert_node(&StoredKbNode {
        id: "proj-star-canon".into(),
        kind: "project".into(),
        title: "星桥三期交付".into(),
        summary: "核心主项目".into(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: now,
        updated_ms: now,
        deleted: false,
    })
    .unwrap();
    kb.upsert_node(&StoredKbNode {
        id: "proj-star-legacy".into(),
        kind: "project".into(),
        title: "星桥旧称".into(),
        summary: "已合并旧称".into(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: false,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: now,
        updated_ms: now,
        deleted: false,
    })
    .unwrap();
    kb.record_merges(
        "proj-star-canon",
        &[("proj-star-legacy".into(), "星桥旧称".into())],
    )
    .unwrap();

    // 1) Entry 10 days ago (inside 14-day window, outside 7-day window) linked to legacy merged project ID
    let tl_10d = root
        .kb_create_timeline_entry_impl(&memoweave_desktop::KbCreateTimelineEntryInput {
            entry_type: "meeting".into(),
            title: "星桥三期里程碑评审".into(),
            body: "确认十日前架构方案".into(),
            occurred_date: ten_days_ago.clone(),
            occurred_time: "10:00".into(),
            tags: vec![],
            project_id: Some("proj-star-legacy".into()),
            person_ids: vec![],
            todo_status: None,
        })
        .unwrap();

    // 2) Overdue open commitment on canonical project
    let _todo_overdue = root
        .kb_create_timeline_entry_impl(&memoweave_desktop::KbCreateTimelineEntryInput {
            entry_type: "todo".into(),
            title: "补交星桥压测报告".into(),
            body: "需周五前提交".into(),
            occurred_date: ten_days_ago.clone(),
            occurred_time: "15:00".into(),
            tags: vec![],
            project_id: Some("proj-star-canon".into()),
            person_ids: vec![],
            todo_status: Some("open".into()),
        })
        .unwrap();

    // 3) Out-of-window entry 20 days ago (must NOT enter 14-day timeline_entries)
    let _tl_20d = root
        .kb_create_timeline_entry_impl(&memoweave_desktop::KbCreateTimelineEntryInput {
            entry_type: "note".into(),
            title: "二十天前草稿".into(),
            body: "超出14天窗口".into(),
            occurred_date: twenty_days_ago,
            occurred_time: "09:00".into(),
            tags: vec![],
            project_id: Some("proj-star-canon".into()),
            person_ids: vec![],
            todo_status: None,
        })
        .unwrap();

    // 4) Two voice bookmarks in window: one decision linked to tl_10d (rolls into proj-star-canon), one unlinked action
    ask(
        &root,
        DesktopAction::AddVoiceBookmark {
            source_id: None,
            timeline_entry_id: Some(tl_10d.id.to_string()),
            offset_ms: Some(42_000),
            label: Some("确定蓝绿发布窗口".into()),
            category: Some("decision".into()),
            note: Some("全票通过".into()),
        },
    )
    .unwrap();
    ask(
        &root,
        DesktopAction::AddVoiceBookmark {
            source_id: None,
            timeline_entry_id: None,
            offset_ms: Some(85_000),
            label: Some("整理客户回访清单".into()),
            category: Some("action".into()),
            note: Some("独立行动项".into()),
        },
    )
    .unwrap();

    // Verify DesktopAction::KbGetDailyDigest with days=14
    let DesktopView::KbDailyDigest { digest } = ask(
        &root,
        DesktopAction::KbGetDailyDigest {
            date: Some(today_str.clone()),
            days: Some(14),
            limit: Some(30),
        },
    )
    .unwrap() else {
        panic!("expected DesktopView::KbDailyDigest");
    };
    assert_eq!(digest.days, 14);
    assert_eq!(digest.date_to, today_str);
    assert_eq!(digest.timeline_entries.len(), 2, "only entries inside 14-day window");
    assert_eq!(digest.voice_bookmarks.len(), 2);
    assert_eq!(digest.voice_bookmark_rollup.get("decision"), Some(&1));
    assert_eq!(digest.voice_bookmark_rollup.get("action"), Some(&1));

    let star = digest
        .project_rollups
        .iter()
        .find(|r| r.project_id.as_deref() == Some("proj-star-canon"))
        .expect("canonical project rollup must merge legacy project_id");
    assert_eq!(star.project_title, "星桥三期交付");
    assert_eq!(star.timeline_count, 2);
    assert_eq!(star.open_commitment_count, 1);
    assert_eq!(star.overdue_commitment_count, 1);
    assert_eq!(star.voice_bookmark_count, 1);
    assert!(star.recent_titles.iter().any(|t| t == "星桥三期里程碑评审"));

    let ungrouped = digest
        .project_rollups
        .iter()
        .find(|r| r.project_id.is_none())
        .expect("unlinked bookmark should roll into ungrouped bucket");
    assert_eq!(ungrouped.project_title, "未归属项目");
    assert_eq!(ungrouped.voice_bookmark_count, 1);

    // Verify MCP/FC schema parity exposes days.maximum == 14 and returns identical rollup data
    let kb_spec = AppControlRegistry::all_tools()
        .into_iter()
        .find(|t| t.name == "memoweave_kb_query")
        .unwrap();
    assert_eq!(kb_spec.input_schema["properties"]["days"]["maximum"], 14);
    let mcp_out = AppControlRegistry::execute_from_bridge(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "get_daily_digest", "date": today_str, "days": 14, "limit": 30 }),
        false,
    );
    assert!(mcp_out.ok, "14-day MCP get_daily_digest failed: {:?}", mcp_out.error);
    let mcp_val = mcp_out.result.unwrap();
    assert_eq!(mcp_val["days"], 14);
    assert_eq!(mcp_val["voice_bookmark_rollup"]["decision"], 1);
    assert!(mcp_val["project_rollups"].as_array().unwrap().len() >= 2);
}

#[test]
fn red_team_security_guards_voice_bookmarks_sourceless_allowlist_and_mic_check() {
    use memoweave_domain::{
        GrantId, OccurrenceTime, RevisionId, RevisionRef, SourceKind, SourceRef, StreamId,
        TemporalContext, TimeMark,
    };
    use memoweave_ingestion::{
        Availability, ImportPurpose, ProcessingState, SourceAvailability, SourceLifecycle,
        SourceRecord, UnavailableReason,
    };
    use memoweave_policy::{Channel, Grant, Permission, Resource, UseScope};
    use memoweave_storage::rusqlite;
    use sha2::{Digest, Sha256};

    let (_dir, root) = open_enabled_root();
    let profile = root.profile().clone();
    let snap = profile.policy().snapshot().unwrap();
    let res_ok = Resource {
        channel: Channel::File,
        id: "rt-public-doc".into(),
    };
    let res_secret = Resource {
        channel: Channel::File,
        id: "rt-secret-doc".into(),
    };
    let mut grants = snap.grants;
    for res in [&res_ok, &res_secret] {
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [res.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
    }
    profile
        .policy()
        .replace_grants(snap.epochs.policy, grants, "red-team-security-guards-test")
        .unwrap();

    let producer_sources = Arc::new(memoweave_ingestion::SourceStore::new(
        profile.storage().module_writer("ING").unwrap(),
        profile.storage().read_view(),
        Arc::new(profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    ));
    let epochs = profile.policy().cache_stamp().unwrap().epochs;
    let now_tm = TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let unavailable = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let seed_source = |res: Resource, name: &str, text: &str| -> SourceRef {
        let sr = SourceRef {
            device_id: profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let rev = RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        };
        let rec = SourceRecord {
            schema_version: 1,
            source: sr.clone(),
            revision: rev,
            kind: SourceKind::ImportedDocument,
            resource: res,
            display_name: name.into(),
            mime_type: "text/markdown".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: now_tm.clone() },
                captured_at: now_tm.clone(),
                received_at: now_tm.clone(),
                recorded_at: now_tm.clone(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                excerpt: unavailable.clone(),
                transcript: unavailable.clone(),
                image: unavailable.clone(),
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        producer_sources.accept(rec, text.as_bytes()).unwrap();
        sr
    };
    let sr_ok = seed_source(res_ok, "rt-public.md", "公开音频与资料");
    let sr_secret = seed_source(res_secret, "rt-secret.md", "受限机密录音");

    let kb = root.kb_store_for_test();
    let now = crate::kb_store::now_ms();
    let today = crate::kb_context::current_shanghai_date();
    kb.upsert_node(&crate::kb_store::StoredKbNode {
        id: "node-rt".into(),
        kind: "topic".into(),
        title: "红队安全演练".into(),
        summary: "测试权限边界隔离".into(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: now,
        updated_ms: now,
        deleted: false,
    })
    .unwrap();

    let eid_ok = EntityId::new();
    let eid_secret = EntityId::new();
    let eid_archived = EntityId::new();
    let eid_sourceless_allowed = EntityId::new();
    let eid_sourceless_denied = EntityId::new();
    for (id, title, sref) in [
        (eid_ok, "公开红队安全演练记录", Some(sr_ok.clone())),
        (eid_secret, "机密红队安全演练记录", Some(sr_secret.clone())),
        (eid_archived, "已归档红队安全演练记录", Some(sr_ok.clone())),
        (eid_sourceless_allowed, "授权无源红队安全演练待办", None),
        (eid_sourceless_denied, "越权无源红队安全演练待办", None),
    ] {
        kb.upsert_timeline_entry(&crate::kb_store::StoredTimelineEntry {
            id,
            entry_type: "todo".into(),
            source_type: "manual".into(),
            title: title.into(),
            body: format!("{title} 详细内容"),
            occurred_date: today.clone(),
            occurred_time: "11:00".into(),
            occurred_ms: now,
            tags: vec![],
            project_id: None,
            person_ids: vec![],
            todo_status: Some("open".into()),
            source_ref: sref,
            extra_source_refs: vec![],
            source_label: None,
            dedupe_key: None,
            created_ms: now,
            updated_ms: now,
            deleted: false,
        })
        .unwrap();
    }
    kb.set_archive(
        &[memoweave_desktop::KbArchiveTarget {
            target_kind: "timeline".into(),
            target_id: eid_archived.to_string(),
        }],
        true,
        None,
        Some("归档隔离"),
    )
    .unwrap();

    kb.commit_kbg("seed_red_team_bookmarks", "test", |tx| {
        for (bid, sid, tid, label) in [
            ("rt-bm-ok", Some(sr_ok.idempotency_key()), Some(eid_ok.to_string()), "公开录音书签"),
            ("rt-bm-secret-both", Some(sr_secret.idempotency_key()), Some(eid_secret.to_string()), "机密录音书签"),
            ("rt-bm-secret-orphan", Some(sr_secret.idempotency_key()), None, "已撤销孤立书签"),
            ("rt-bm-archived", Some(sr_ok.idempotency_key()), Some(eid_archived.to_string()), "已归档时间线书签"),
            ("rt-bm-pending", Some("mobile-pending:999".into()), None, "未关联手机书签"),
            ("rt-bm-sourceless-ok", None, Some(eid_sourceless_allowed.to_string()), "授权无源书签"),
            ("rt-bm-sourceless-denied", None, Some(eid_sourceless_denied.to_string()), "越权无源书签"),
        ] {
            tx.execute(
                "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at) VALUES(?1,?2,?3,2400,?4,'decision','',?5)",
                rusqlite::params![bid, sid, tid, label, now],
            )?;
        }
        Ok(json!({"seeded": 7}))
    })
    .unwrap();

    // 1. Policy-only restriction (allowed_source_ids = None, permit_source denies rt-secret-doc):
    //    list_voice_bookmarks MUST block denied sources, orphaned revoked sources, and archived timeline entries.
    let mut cfg_policy = root.build_app_control_retrieval_config();
    cfg_policy.sources = producer_sources.clone();
    cfg_policy.allowed_source_ids = None;
    cfg_policy.permit_source = Arc::new(|rec| rec.resource.id != "rt-secret-doc");

    let bm_policy = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_voice_bookmarks" }),
        &cfg_policy,
    );
    assert!(bm_policy.ok, "list_voice_bookmarks failed: {:?}", bm_policy.error);
    let policy_bm_ids: BTreeSet<String> = bm_policy.result.unwrap()["bookmarks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str().map(str::to_owned))
        .collect();
    assert!(policy_bm_ids.contains("rt-bm-ok"));
    assert!(policy_bm_ids.contains("rt-bm-sourceless-ok"));
    assert!(!policy_bm_ids.contains("rt-bm-secret-both"), "revoked bookmark must NOT leak");
    assert!(!policy_bm_ids.contains("rt-bm-secret-orphan"), "revoked orphaned bookmark must NOT leak");
    assert!(!policy_bm_ids.contains("rt-bm-archived"), "archived timeline bookmark must NOT leak");

    // Direct targeted query for revoked source_id MUST return empty array
    let bm_direct_secret = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({
            "action": "list_voice_bookmarks",
            "source_id": sr_secret.idempotency_key(),
        }),
        &cfg_policy,
    );
    assert!(bm_direct_secret.ok);
    assert!(
        bm_direct_secret.result.unwrap()["bookmarks"]
            .as_array()
            .unwrap()
            .is_empty(),
        "targeted source_id query for revoked bookmark must return empty"
    );

    // 2. Strict allowlist restriction (P1 #2 + P2 #3):
    //    Only sr_ok and "timeline:<eid_sourceless_allowed>" are authorized.
    let mut cfg_allowlist = root.build_app_control_retrieval_config();
    cfg_allowlist.sources = producer_sources.clone();
    cfg_allowlist.allowed_source_ids = Some(BTreeSet::from([
        sr_ok.idempotency_key(),
        format!("timeline:{eid_sourceless_allowed}"),
    ]));

    let bm_allow = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_voice_bookmarks" }),
        &cfg_allowlist,
    );
    assert!(bm_allow.ok);
    let allow_bm_ids: BTreeSet<String> = bm_allow.result.unwrap()["bookmarks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["id"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        allow_bm_ids,
        BTreeSet::from(["rt-bm-ok".to_owned(), "rt-bm-sourceless-ok".to_owned()]),
        "restricted allowlist must only return explicitly authorized bookmarks"
    );

    // Sourceless entries not listed as "timeline:<id>" MUST be blocked across digest, commitments & neighborhood
    let dig_allow = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "get_daily_digest", "date": today, "days": 1 }),
        &cfg_allowlist,
    );
    assert!(dig_allow.ok);
    let dig_tl_ids: BTreeSet<String> = dig_allow.result.unwrap()["timeline_entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["id"].as_str().map(str::to_owned))
        .collect();
    assert!(dig_tl_ids.contains(&eid_ok.to_string()));
    assert!(dig_tl_ids.contains(&eid_sourceless_allowed.to_string()));
    assert!(
        !dig_tl_ids.contains(&eid_sourceless_denied.to_string()),
        "sourceless entry outside allowed_source_ids must NOT leak in get_daily_digest"
    );
    assert!(!dig_tl_ids.contains(&eid_secret.to_string()));

    let comm_allow = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_open_commitments", "status": "open" }),
        &cfg_allowlist,
    );
    assert!(comm_allow.ok);
    let comm_ids: BTreeSet<String> = comm_allow.result.unwrap()["commitments"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str().map(str::to_owned))
        .collect();
    assert!(comm_ids.contains(&eid_sourceless_allowed.to_string()));
    assert!(
        !comm_ids.contains(&eid_sourceless_denied.to_string()),
        "sourceless entry outside allowed_source_ids must NOT leak in list_open_commitments"
    );

    let neigh_allow = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "get_node_neighborhood", "node_id": "node-rt", "include_timeline": true }),
        &cfg_allowlist,
    );
    assert!(neigh_allow.ok);
    let neigh_ids: BTreeSet<String> = neigh_allow.result.unwrap()["linked_timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["id"].as_str().map(str::to_owned))
        .collect();
    assert!(neigh_ids.contains(&eid_sourceless_allowed.to_string()));
    assert!(
        !neigh_ids.contains(&eid_sourceless_denied.to_string()),
        "sourceless entry outside allowed_source_ids must NOT leak in get_node_neighborhood"
    );

    // Empty allowlist must fail closed on sourceless entries & bookmarks
    let mut cfg_empty = root.build_app_control_retrieval_config();
    cfg_empty.sources = producer_sources;
    cfg_empty.allowed_source_ids = Some(BTreeSet::new());
    let bm_empty = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_voice_bookmarks" }),
        &cfg_empty,
    );
    assert!(bm_empty.ok);
    assert!(bm_empty.result.unwrap()["bookmarks"].as_array().unwrap().is_empty());

    // 3. P2 #5: mic_self_check has dedicated approval_reason and ApprovalRequired tier
    let mic_reason = AppControlRegistry::approval_reason(
        "memoweave_capture_and_perception",
        &json!({ "action": "mic_self_check" }),
    );
    assert!(
        mic_reason.contains("麦克风自检"),
        "expected dedicated mic_self_check approval reason, got: {mic_reason}"
    );
}

#[test]
fn phase6_weave_app_control_approval_gates_and_scoped_privacy_guards() {
    use memoweave_domain::{
        GrantId, OccurrenceTime, RevisionId, RevisionRef, SourceKind, SourceRef, StreamId,
        TemporalContext, TimeMark,
    };
    use memoweave_ingestion::{
        Availability, ImportPurpose, ProcessingState, SourceAvailability, SourceLifecycle,
        SourceRecord, UnavailableReason,
    };
    use memoweave_policy::{Channel, Grant, Permission, Resource, UseScope};
    use sha2::{Digest, Sha256};

    let (_dir, root) = open_enabled_root();
    let profile = root.profile().clone();
    let snap = profile.policy().snapshot().unwrap();
    let res_ok = Resource {
        channel: Channel::File,
        id: "weave-pub".into(),
    };
    let res_secret = Resource {
        channel: Channel::File,
        id: "weave-sec".into(),
    };
    let mut grants = snap.grants;
    for res in [&res_ok, &res_secret] {
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [res.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
    }
    profile
        .policy()
        .replace_grants(snap.epochs.policy, grants, "phase6-weave-privacy-test")
        .unwrap();

    let producer_sources = Arc::new(memoweave_ingestion::SourceStore::new(
        profile.storage().module_writer("ING").unwrap(),
        profile.storage().read_view(),
        Arc::new(profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    ));
    let epochs = profile.policy().cache_stamp().unwrap().epochs;
    let now_tm = TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    };
    let unavailable = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let seed_source = |res: Resource, name: &str, text: &str| -> SourceRef {
        let sr = SourceRef {
            device_id: profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let rec = SourceRecord {
            schema_version: 1,
            source: sr.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::ImportedDocument,
            resource: res,
            display_name: name.into(),
            mime_type: "text/markdown".into(),
            content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
            content_bytes: text.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: now_tm.clone() },
                captured_at: now_tm.clone(),
                received_at: now_tm.clone(),
                recorded_at: now_tm.clone(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                excerpt: unavailable.clone(),
                transcript: unavailable.clone(),
                image: unavailable.clone(),
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        producer_sources.accept(rec, text.as_bytes()).unwrap();
        sr
    };
    let sr_ok = seed_source(res_ok, "pub.md", "公开工作流说明");
    let sr_secret = seed_source(res_secret, "sec.md", "绝密薪酬评审");

    let kb = root.kb_store_for_test();
    let ts = crate::kb_store::now_ms();
    kb.upsert_workstream(
        &crate::kb_store::StoredWorkstream {
            id: "ws:pub".into(),
            title: "公开跨部门协作脉络".into(),
            workstream_kind: "专项推进".into(),
            cadence: "weekly".into(),
            health_status: "on_track".into(),
            summary_md: "公开脉络摘要".into(),
            current_state: "推进正常".into(),
            milestones_json: "[]".into(),
            member_node_ids: vec![],
            key_people_ids: vec![],
            evidence_refs: vec![format!("source:{}", sr_ok.idempotency_key())],
            valid_from_ms: Some(ts),
            valid_until_ms: None,
            last_activity_ms: ts,
            origin: "llm_woven".into(),
            user_pinned: false,
            archived: false,
            run_id: None,
            created_ms: ts,
            updated_ms: ts,
        },
        false,
    )
    .unwrap();
    kb.upsert_workstream(
        &crate::kb_store::StoredWorkstream {
            id: "ws:sec".into(),
            title: "受限机密脉络".into(),
            workstream_kind: "专项推进".into(),
            cadence: "monthly".into(),
            health_status: "at_risk".into(),
            summary_md: "绝密摘要不应泄露".into(),
            current_state: "绝密进展".into(),
            milestones_json: "[]".into(),
            member_node_ids: vec![],
            key_people_ids: vec![],
            evidence_refs: vec![format!("source:{}", sr_secret.idempotency_key())],
            valid_from_ms: Some(ts),
            valid_until_ms: None,
            last_activity_ms: ts,
            origin: "llm_woven".into(),
            user_pinned: false,
            archived: false,
            run_id: None,
            created_ms: ts,
            updated_ms: ts,
        },
        false,
    )
    .unwrap();
    kb.upsert_weave_insight(
        &crate::kb_store::StoredWeaveInsight {
            id: "ins-pub".into(),
            fingerprint: "fp-pub".into(),
            kind: "prioritized_next_action".into(),
            severity: "high".into(),
            confidence: 0.9,
            title: "公开优先行动洞察".into(),
            summary: "公开依据".into(),
            action_suggestion: "按计划推进".into(),
            workstream_ids: vec!["ws:pub".into()],
            related_node_ids: vec![],
            evidence_refs: vec![format!("source:{}", sr_ok.idempotency_key())],
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: Some(ts),
            valid_until_ms: None,
            run_id: None,
            created_ms: ts,
            updated_ms: ts,
            resolved_ms: None,
        },
        false,
    )
    .unwrap();
    kb.upsert_weave_insight(
        &crate::kb_store::StoredWeaveInsight {
            id: "ins-sec".into(),
            fingerprint: "fp-sec".into(),
            kind: "hidden_dependency".into(),
            severity: "high".into(),
            confidence: 0.95,
            title: "绝密洞察必须隔离".into(),
            summary: "引用了被拒绝来源".into(),
            action_suggestion: "不可泄露".into(),
            workstream_ids: vec!["ws:sec".into()],
            related_node_ids: vec![],
            evidence_refs: vec![
                format!("source:{}", sr_ok.idempotency_key()),
                format!("source:{}", sr_secret.idempotency_key()),
            ],
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: Some(ts),
            valid_until_ms: None,
            run_id: None,
            created_ms: ts,
            updated_ms: ts,
            resolved_ms: None,
        },
        false,
    )
    .unwrap();

    // 1. High-token approval reasons for start_deep_weave & resume_deep_weave
    assert!(
        AppControlRegistry::approval_reason(
            "memoweave_kb_manage",
            &json!({"action": "start_deep_weave"})
        )
        .contains("Token")
    );
    assert!(
        AppControlRegistry::approval_reason(
            "memoweave_kb_manage",
            &json!({"action": "resume_deep_weave"})
        )
        .contains("Token")
    );

    // 2. Scoped MCP query blocks revoked/mixed-ref workstreams & insights (fail-closed)
    let mut cfg = root.build_app_control_retrieval_config();
    cfg.sources = producer_sources;
    cfg.allowed_source_ids = Some(BTreeSet::from([sr_ok.idempotency_key()]));
    cfg.permit_source = Arc::new(|rec| rec.resource.id != "weave-sec");

    let ws_out = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_workstreams" }),
        &cfg,
    );
    assert!(ws_out.ok);
    let ws_val = ws_out.result.unwrap();
    let ws_ids: Vec<&str> = ws_val["workstreams"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|w| w["id"].as_str())
        .collect();
    assert_eq!(ws_ids, vec!["ws:pub"]);

    let ins_out = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_weave_insights", "status": "active" }),
        &cfg,
    );
    assert!(ins_out.ok);
    let ins_val = ins_out.result.unwrap();
    let ins_ids: Vec<&str> = ins_val["insights"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert_eq!(ins_ids, vec!["ins-pub"]);
    assert_eq!(ins_val["active_count"], 1);
    assert_eq!(ins_val["high_severity_count"], 1);

    // 3. P2 #4: visual:/screen: evidence refs are gated on allow_visual_chat_context even when allowed_source_ids is None
    kb.upsert_weave_insight(
        &crate::kb_store::StoredWeaveInsight {
            id: "ins-visual".into(),
            fingerprint: "fp-visual".into(),
            kind: "recurring_bottleneck".into(),
            severity: "high".into(),
            confidence: 0.9,
            title: "仅视觉依据洞察必须受视觉开关门控".into(),
            summary: "来自屏幕截图依据".into(),
            action_suggestion: "开启视觉授权后展示".into(),
            workstream_ids: vec![],
            related_node_ids: vec![],
            evidence_refs: vec!["visual:screen-cap-001".into()],
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: Some(ts),
            valid_until_ms: None,
            run_id: None,
            created_ms: ts,
            updated_ms: ts,
            resolved_ms: None,
        },
        false,
    )
    .unwrap();
    let mut cfg_no_vis = root.build_app_control_retrieval_config();
    cfg_no_vis.allowed_source_ids = None;
    cfg_no_vis.allow_visual_chat_context = false;
    let vis_blocked = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_weave_insights", "status": "active" }),
        &cfg_no_vis,
    );
    assert!(vis_blocked.ok);
    let vis_blocked_ids: Vec<String> = vis_blocked.result.unwrap()["insights"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str().map(str::to_owned))
        .collect();
    assert!(
        !vis_blocked_ids.contains(&"ins-visual".to_owned()),
        "visual:-backed insight must NOT leak when allow_visual_chat_context=false"
    );

    cfg_no_vis.allow_visual_chat_context = true;
    let vis_allowed = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_weave_insights", "status": "active" }),
        &cfg_no_vis,
    );
    assert!(vis_allowed.ok);
    let vis_allowed_ids: Vec<String> = vis_allowed.result.unwrap()["insights"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str().map(str::to_owned))
        .collect();
    assert!(
        vis_allowed_ids.contains(&"ins-visual".to_owned()),
        "visual:-backed insight should appear when allow_visual_chat_context=true"
    );

    // 3b. Missing/deleted `node:` refs MUST fail closed even when allowed_source_ids is None
    kb.upsert_weave_insight(
        &crate::kb_store::StoredWeaveInsight {
            id: "ins-missing-node".into(),
            fingerprint: "fp-missing-node".into(),
            kind: "hidden_dependency".into(),
            severity: "high".into(),
            confidence: 0.9,
            title: "引用已删除或不存在节点的洞察必须严格隔离".into(),
            summary: "悬空 node: 依据不可泄露".into(),
            action_suggestion: "不可展示".into(),
            workstream_ids: vec![],
            related_node_ids: vec![],
            evidence_refs: vec!["node:deleted-or-missing-node-id".into()],
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: Some(ts),
            valid_until_ms: None,
            run_id: None,
            created_ms: ts,
            updated_ms: ts,
            resolved_ms: None,
        },
        false,
    )
    .unwrap();
    let missing_check = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "list_weave_insights", "status": "active" }),
        &cfg_no_vis,
    );
    assert!(missing_check.ok);
    let missing_ids: Vec<String> = missing_check.result.unwrap()["insights"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str().map(str::to_owned))
        .collect();
    assert!(
        !missing_ids.contains(&"ins-missing-node".to_owned()),
        "insight citing missing/deleted node: ref must fail closed even when allowed_source_ids=None"
    );

    // 4. estimate_weave_cost & get_weave_status work cleanly over scoped bridge
    let est_out = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "estimate_weave_cost", "scope": "recent_7d" }),
        &cfg,
    );
    assert!(est_out.ok);
    let st_out = AppControlRegistry::execute_from_bridge_scoped(
        &root,
        "memoweave_kb_query",
        &json!({ "action": "get_weave_status" }),
        &cfg,
    );
    assert!(st_out.ok);
}
