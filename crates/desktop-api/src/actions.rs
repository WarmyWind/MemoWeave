//! IPC request envelope, onboarding progress, and DesktopAction variants.
use crate::*;
use serde::{Deserialize, Serialize};

fn default_reorganize_mode() -> String {
    "auto_organize".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IpcRequest {
    pub schema_version: u32,
    pub request_id: RunId,
    pub action: DesktopAction,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingStepState { Pending, Read, Skipped }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnboardingProgress {
    pub revision: u64,
    pub step: Option<u8>,
    pub steps: [OnboardingStepState; 4],
    pub dismissed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesktopAction {
    GetOnboardingProgress {},
    SaveOnboardingProgress {
        expected_revision: u64,
        step: Option<u8>,
        steps: [OnboardingStepState; 4],
        dismissed: bool,
    },
    GetAgentSelection {},
    SelectAgent {
        expected_revision: u64,
        backend: String,
        candidate_sha256: Option<String>,
        #[serde(default)]
        reasoning: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
    },
    GetExternalAgents {},
    ScanExternalAgents {},
    CancelExternalAgentScan {},
    LaunchExternalAgentReauth {
        agent_id: String,
    },
    GetUsageTelemetry {
        #[serde(default)]
        days: Option<u32>,
    },
    GetBuiltinAgentStatus {},
    GetNativeDrops {},
    ClaimBuiltinDrop {session:RunId,id:RunId},
    ClaimChatDrop {id:RunId,expected_policy:u64},
    AttachDroppedFile {name:String,bytes_base64:String,expected_policy:u64},
    AttachBuiltinDroppedFile {session:RunId,name:String,bytes_base64:String},
    DiscardNativeDrop {id:RunId},
    OpenBuiltinSession {},
    ChooseRelatedProcessing {session:RunId,ticket:RunId,decision:ProcessingDecision},
    ChooseBuiltinDocument {
        session: RunId,
    },
    AdoptBuiltinDocument {
        session: RunId,
        id: RunId,
        expected_policy: u64,
        expected_model_revision: u64,
        allow_external: bool,
    },
    RemoveBuiltinDocument {
        session: RunId,
        id: RunId,
    },
    ListBuiltinWindows {
        session: RunId,
    },
    SelectBuiltinWindow {
        session: RunId,
        selection: RunId,
        expected_revision: u64,
        expected_model_revision: u64,
        allow_external: bool,
        #[serde(default)]
        allow_control: bool,
    },
    WithdrawBuiltinWindow {
        session: RunId,
        expected_revision: u64,
    },
    GetBuiltinSession {
        session: RunId,
    },
    SendBuiltinMessage {
        session: RunId,
        text: String,
    },
    SendScopedBuiltinMessage {
        session: RunId,
        text: String,
        event_refs: Vec<EntityId>,
    },
    SendBuiltinMethod {
        session: RunId,
        text: String,
        input: Box<BuiltinMethodInput>,
    },
    GetBuiltinMethods { after: Option<EntityId> },
    GetPreparationExamples { after: Option<EntityId> },
    ExtractBuiltinMethod { input: Box<BuiltinMethodExtraction> },
    RecordPreparationExample { event: EntityId },
    RecordPreparationException { session: RunId, turn: RunId },
    SaveBuiltinMethod {
        operation: JobId,
        expected: Option<RevisionRef>,
        expected_policy: u64,
        definition: Box<BuiltinMethodDefinition>,
    },
    ReviewBuiltinMethod {
        expected: RevisionRef,
        expected_policy: u64,
        review: BuiltinMethodReview,
    },
    RequeryBuiltinMessage {
        session: RunId,
        turn: RunId,
        expected_revision: u64,
        scope: BuiltinScopeChoice,
    },
    RetryBuiltinPreparation {
        session: RunId,
        expected: BuiltinTurnTarget,
    },
    SetBuiltinSessionMode {
        session: RunId,
        expected_revision: u64,
        mode: String,
    },
    CancelBuiltinSession {
        session: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<BuiltinTurnTarget>,
    },
    CloseBuiltinSession {
        session: RunId,
    },
    DecideBuiltinTool {
        session: RunId,
        ticket: RunId,
        approve: bool,
    },
    ChooseBuiltinVersions {
        session: RunId,
        ticket: RunId,
        snapshot_sha256: String,
        sources: Vec<SourceRef>,
        compare_separately: bool,
    },
    OpenBuiltinArtifact {
        session: RunId,
        artifact: RunId,
    },
    GetLlmSettings {},
    GetBuiltinMemoryConsent {},
    GetImportMemorySettings {},
    SetImportMemorySettings {
        enabled: bool,
        expected_policy: u64,
        expected_model_revision: u64,
    },
    GetImportMemoryProgress {
        batch: RunId,
    },
    RetryImportMemory {
        batch: RunId,
    },
    SetBuiltinMemoryConsent {
        enabled: bool,
        expected_policy: u64,
        expected_model_revision: u64,
    },
    SaveLlmSettings {
        expected_revision: u64,
        choice: memoweave_model_gateway::llm_settings::LlmChoice,
        #[serde(default)]
        credential: memoweave_model_gateway::llm_settings::CredentialChange,
        #[serde(default)]
        secrets: Option<memoweave_model_gateway::llm_settings::ProviderSecretChanges>,
    },
    #[serde(alias = "probe_llm_settings")]
    ProbeLlmConnection {
        expected_revision: u64,
    },
    CancelLlmProbe {},
    ListPiProviders {},
    DetectPiLocalAuth {},
    ImportPiCliAuth {},
    StartPiOauthLogin {
        provider: String,
        #[serde(default)]
        options: memoweave_model_gateway::pi_oauth::PiOauthStartOptions,
    },
    GetPiOauthStatus {},
    SubmitPiOauthInput {
        session_id: String,
        value: memoweave_model_gateway::pi_oauth::PiOauthInput,
    },
    CancelPiOauthLogin {
        #[serde(default)]
        session_id: Option<String>,
    },
    LogoutPiProvider {
        provider: String,
    },
    OpenExternalUrl {
        url: String,
    },
    OpenLocalSourceFile {
        path: String,
        #[serde(default)]
        reveal_only: Option<bool>,
    },
    GetPerceptionPolicy {},
    SavePerceptionPolicy {
        #[serde(default)]
        expected_revision: Option<u64>,
        policy: PerceptionPolicy,
    },
    GetPerceptionStatus {},
    ListRunningWindows {},
    GetWindowWatchPresets {},
    SnoozePerceptionToday {},
    ClearPerceptionSnooze {},
    RunAutoArchiveNow {},
    ReadEventKeyframe {
        event_id: EntityId,
    },
    AnalyzeEventImageNow {
        event_id: EntityId,
    },
    PreviewHotwordCorrection {
        text: String,
        #[serde(default)]
        hotwords: Option<Vec<String>>,
        #[serde(default)]
        hotword_use_kb_names: Option<bool>,
        #[serde(default)]
        hotword_fuzzy_pinyin: Option<bool>,
    },
    ListHotwordSuggestions {},
    AcceptHotwordSuggestion {
        id: String,
    },
    DismissHotwordSuggestion {
        id: String,
    },
    ClaimAudioSpeaker {
        source_id: String,
        #[serde(default)]
        unit_index: Option<u32>,
        #[serde(default)]
        speaker_cluster_id: Option<String>,
        person_name: String,
        #[serde(default)]
        person_id: Option<String>,
        #[serde(default)]
        enroll_voiceprint: Option<bool>,
    },
    UpdateAudioTranscriptUnit {
        source_id: String,
        unit_index: u32,
        text: String,
    },
    ReapplyHotwordsRecent {
        #[serde(default)]
        days: Option<u32>,
    },
    ChooseImportBatch {
        folder: bool,
    },
    GetImportBatch {
        batch: RunId,
    },
    DiscardImportBatch {
        batch: RunId,
    },
    AdoptImportBatch {
        batch: RunId,
        purpose: ImportUse,
        expected_policy: u64,
    },
    GetImportBatches {},
    GetImportBatchProgress {
        batch: RunId,
    },
    GetImportAnalysis {
        batch: RunId,
    },
    GetDocumentVersions {
        sources: Vec<SourceRef>,
    },
    RetryImportAnalysis {
        batch: RunId,
    },
    CancelImportBatch {
        batch: RunId,
    },
    RetryImportBatch {
        batch: RunId,
    },
    RetryImportItem {
        batch: RunId,
        source: SourceRef,
    },
    GetMemoryGraph {
        event: Option<EntityId>,
        after: Option<EntityId>,
    },
    GetMemoryNeighborhood {
        event: Option<EntityId>,
        after: Option<EntityId>,
        node: String,
        hops: u8,
    },
    ReadGraphNode {
        event: Option<EntityId>,
        after: Option<EntityId>,
        node: String,
        #[serde(default)]
        focus: Option<GraphFocus>,
    },
    ReadGraphEdge {
        event: Option<EntityId>,
        after: Option<EntityId>,
        #[serde(default)]
        focus: Option<GraphFocus>,
        edge: memoweave_memory_graph::EvidenceEdge,
    },
    RunWorkspaceCommand {
        text: String,
        event: Option<EntityId>,
    },
    ListPeople {
        event: Option<EntityId>,
        after: Option<EntityId>,
        query: String,
    },
    ReadGraphSourceMedia {
        handle: RunId,
    },
    GetNotifications {},
    GetSystemReminders { list:bool },
    TakeSystemNotificationActivation {},
    SetSystemReminders { enabled:bool, expected_revision:u64 },
    ProbeSystemNotifications {},
    OpenSystemReminder { token:RunId },
    DismissSystemReminder { token:RunId },
    GetWorkTask { id:EntityId },
    ListWorkReports { after: Option<EntityId> },
    ReadWorkReport { report: EntityId },
    CreatePreviousMonthReport { expected_policy: u64 },
    CreateScopedWorkReport { start: String, end: String, project: Option<EntityId>, expected_policy: u64 },
    RefreshReportBasis { report: EntityId, expected_policy: u64 },
    ApplyReportBasis { body: RevisionRef, basis: RevisionRef, expected_policy: u64 },
    EditReportText { body: RevisionRef, block: u32, text: String, expected_policy: u64 },
    ExportWorkReport { body: RevisionRef, format: ReportExportFormat, expected_policy: u64 },
    DeleteWorkReport { report: EntityId },
    ArchiveWorkReport { report: EntityId, archived: bool },
    KbListGraph {
        #[serde(default)]
        query: KbGraphQuery,
    },
    KbCreateNode {
        input: KbCreateNodeInput,
    },
    KbUpdateNode {
        input: KbUpdateNodeInput,
    },
    KbDeleteNode {
        node_id: String,
    },
    KbRestoreNode {
        restore_token: String,
    },
    KbCreateEdge {
        input: KbCreateEdgeInput,
    },
    KbUpdateEdge {
        input: KbUpdateEdgeInput,
    },
    KbDeleteEdge {
        edge_id: String,
    },
    KbMergeNodes {
        keep_id: String,
        merge_ids: Vec<String>,
    },
    KbBatchDeleteNodes {
        ids: Vec<String>,
    },
    KbBatchGroupProject {
        node_ids: Vec<String>,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        new_project_title: Option<String>,
    },
    KbReorganizeSelection {
        node_ids: Vec<String>,
        #[serde(default = "default_reorganize_mode")]
        mode: String,
        #[serde(default)]
        target_kind: Option<String>,
        #[serde(default)]
        target_project_id: Option<String>,
        #[serde(default)]
        new_project_title: Option<String>,
    },
    KbBuildNodesChatContext {
        node_ids: Vec<String>,
    },
    KbQueryTimeline {
        #[serde(default)]
        query: KbTimelineQuery,
    },
    KbCreateTimelineEntry {
        input: KbCreateTimelineEntryInput,
    },
    KbUpdateTimelineEntry {
        input: KbUpdateTimelineEntryInput,
    },
    KbDeleteTimelineEntry {
        entry_id: EntityId,
    },
    KbRestoreTimelineEntry {
        restore_token: String,
    },
    KbSmartCurateGraph {},
    KbSmartCurateTimeline {
        #[serde(default)]
        date: Option<String>,
    },
    KbArchiveItems {
        targets: Vec<KbArchiveTarget>,
        #[serde(default)]
        archive_bucket: Option<String>,
        #[serde(default)]
        archive_reason: Option<String>,
    },
    KbUnarchiveItems {
        targets: Vec<KbArchiveTarget>,
    },
    KbSuggestSmartArchive {},
    KbApplySmartArchive {
        targets: Vec<KbArchiveTarget>,
        #[serde(default)]
        archive_bucket: Option<String>,
        #[serde(default)]
        archive_reason: Option<String>,
    },
    KbExportKnowledge {
        scope: String,
        format: String,
        #[serde(default)]
        archive_mode: KbArchiveMode,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        target_path: Option<String>,
    },
    ListKbGroomProposals {
        #[serde(default)]
        include_resolved: bool,
    },
    RunKbGrooming {
        #[serde(default)]
        deep: bool,
        #[serde(default)]
        force: bool,
    },
    ResolveKbGroomProposal {
        proposal_id: String,
        action: String,
    },
    AcknowledgeNotification {
        id: RunId,
        dismiss: bool,
    },
    SetWorkTaskDeadline {
        task: RevisionRef,
        date: String,
        time: Option<String>,
        expected_policy: u64,
    },
    ProcessWorkSource {
        source: SourceRef,
        expected_revision: RevisionRef,
        expected_policy: u64,
    },
    CancelWorkSourceAnalysis {
        source: SourceRef,
        expected_revision: RevisionRef,
    },
    ListWorkObservations {
        after: Option<EntityId>,
    },
    ReadWorkObservation {
        episode: EntityId,
    },
    ReadObservationSources {
        episode: EntityId,
    },
    ListScreenWindows {},
    GetScreenCaptureStatus {},
    StartScreenWindow {
        selection: RunId,
        expected_policy: u64,
    },
    StopScreenCapture {},
    PauseScreenCapture {},
    ResumeScreenCapture { expected_policy: u64 },
    ListAudioInputs {},
    GetAudioCaptureStatus {},
    StartAudioInput {
        selection: RunId,
        expected_policy: u64,
    },
    StartIsolatedVoiceInput {
        selection: RunId,
        expected_policy: u64,
    },
    StopAudioInput {
        input: AudioInputKind,
    },
    PauseAudioInput { input:AudioInputKind },
    ResumeAudioInput { input:AudioInputKind, expected_policy:u64 },
    SetProactiveAudio {
        enabled: bool,
        #[serde(default)]
        preferred_label: Option<String>,
        expected_policy: u64,
    },
    GetWorkQueue {
        task_after: Option<EntityId>,
        candidate_after: Option<EntityId>,
    },
    PreviewTaskCandidate {
        candidate: EntityId,
        decision: TaskReviewChoice,
    },
    ApplyTaskCandidate {
        token: RunId,
    },
    ControlWorkTask {
        task: RevisionRef,
        control: TaskControl,
        expected_policy: u64,
    },
    GetStatus {},
    GetCapabilitySnapshot {},
    GetGlobalControl {},
    GetPhoneSyncSettings {},
    StartPhoneSync { address: String },
    StopPhoneSync {},
    CreatePhonePairCode {},
    DecidePhonePairing { request: RunId, approved: bool },
    RevokePhonePairing { device: DeviceId, expected_generation: u64 },
    GrantPhoneCapture {
        device: DeviceId,
        expected_generation: u64,
        expected_policy: u64,
        minutes: u32,
        #[serde(default)]
        persistent: Option<bool>,
    },
    PausePhoneCapture { device: DeviceId, expected_generation: u64 },
    GetCaptureControl {},
    PauseAllCapture {},
    ResumePausedCapture { expected_version:u64 },
    EmergencyStop {},
    ResumeGlobalWork { expected_version:u64 },
    GetMemorySettings {},
    GetDataSettings { after:Option<SourceRef> },
    PreviewDataDeletion { selection:DataDeletionSelection },
    PreviewWorkRetention { work_days:u32 },
    SetRetentionDays {
        #[serde(default)]
        audio_days: Option<u32>,
        #[serde(default)]
        work_days: Option<u32>,
        #[serde(default)]
        execution_days: Option<u32>,
        #[serde(default)]
        diagnostic_days: Option<u32>,
    },
    PreviewManagedBackup { include_originals:bool },
    ReviewManagedBackup { backup_id: RunId },
    PrimaryMigration { command: PrimaryMigrationCommand },
    ApplyDataChange { token:RunId },
    GetDataChange { token:RunId },
    RetryDataCleanup { token:RunId },
    DiscardDataPreview { token:RunId },
    GetOwnerProfile {},
    GetWorkUnderstandingStatus {},
    GetSemanticStatus {},
    QuickSearch {
        query: String,
        #[serde(default)]
        limit: Option<u32>,
    },
    RebuildSemanticIndex {
        expected_policy: u64,
    },
    CancelSemanticRebuild {},
    CancelImportedWork {
        source: SourceRef,
        expected_revision: RevisionRef,
    },
    ProcessImportedWork {
        source: SourceRef,
        expected_revision: RevisionRef,
        expected_policy: u64,
    },
    SetOwnerProfile {
        display_name: String,
        expected_revision: Option<RevisionRef>,
        expected_policy: u64,
    },
    GetAgentSettings {},
    SetAgentBackground {
        enabled: bool,
        expected_policy: u64,
    },
    SetAgentSettings {
        enabled: bool,
        expected_policy: u64,
    },
    UpdateAgentBudget {
        #[serde(default)]
        harness_id: Option<String>,
        #[serde(default)]
        limit_tokens: Option<u64>,
        #[serde(default)]
        unlimited: Option<bool>,
        #[serde(default)]
        reset_period: Option<String>,
    },
    ResetAgentBudget {
        #[serde(default)]
        harness_id: Option<String>,
    },
    ChooseImportFile {},
    GetImportStatus {},
    AdoptImportFile {
        id: RunId,
        purpose: ImportUse,
        expected_policy: u64,
    },
    CancelImportFile {
        id: RunId,
    },
    CloseTemporaryImport {
        id: RunId,
    },
    DiscardImportFile {
        id: RunId,
    },
    SetMemorySettings {
        enabled: bool,
        expected_policy: u64,
    },
    TimelinePage {
        date: String,
        cursor: Option<String>,
    },
    CalendarOverview {
        year: i32,
        month: Option<u8>,
    },
    TimelineChanges {
        date: String,
        snapshot_id: RunId,
    },
    LocateEvent {
        event_id: EntityId,
    },
    EventDetail {
        event_id: EntityId,
    },
    ReadSourceMedia {
        handle: RunId,
    },
    ReadSourceMediaChunk {
        handle: String,
        offset_bytes: u64,
        #[serde(default)]
        max_bytes: Option<u32>,
    },
    SearchProjects {
        name: String,
    },
    PreviewProjectReview {
        event_id: EntityId,
        version: String,
        project: Option<EntityId>,
    },
    ApplyProjectReview {
        token: RunId,
    },
    SearchSpeakerPeople {
        name: String,
    },
    CreateSpeakerPerson {
        context: DetailContext,
        record_id: EntityId,
        version: String,
        segment_key: String,
        name: String,
    },
    PreviewSpeakerReview {
        context: DetailContext,
        record_id: EntityId,
        version: String,
        segment_key: String,
        person: EntityId,
    },
    ApplySpeakerReview {
        token: RunId,
    },
    PreviewVoiceEnrollment {
        context: DetailContext,
        record_id: EntityId,
        version: String,
        segment_key: String,
    },
    ApplyVoiceEnrollment {
        token: RunId,
        authorized_single_speaker: bool,
    },
    SuggestVoicePerson {
        context: DetailContext,
        record_id: EntityId,
        version: String,
        segment_key: String,
        single_speaker_reviewed: bool,
    },
    GetVoiceProfiles {
        after: Option<EntityId>,
    },
    RevokeVoiceProfile {
        expected_revision: RevisionRef,
    },
    ChatSend {
        text: String,
        event_refs: Vec<EntityId>,
    },
    ChatSendWithInputs {
        text: String,
        event_refs: Vec<EntityId>,
        input_ids: Vec<RunId>,
    },
    ChatSendWithHistory {
        text: String,
        event_refs: Vec<EntityId>,
        #[serde(default)]
        input_ids: Vec<RunId>,
        #[serde(default)]
        history: Vec<ChatHistoryTurn>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    ListChatSessions {},
    SaveChatSession {
        session: SavedChatSession,
    },
    DeleteChatSession {
        session_id: String,
    },
    GetLlmProbeStatus {},
    ConfirmPersonCandidate {
        name: String,
        #[serde(default)]
        identity: Option<String>,
        #[serde(default)]
        project_role: Option<String>,
        #[serde(default)]
        aliases: Vec<String>,
        #[serde(default)]
        expected_policy: Option<u64>,
    },
    ChatRead {
        id: RunId,
    },
    ChatClose {
        id: RunId,
    },
    ChatRequery {
        id: RunId,
        expected_revision: u32,
        project: Option<EntityId>,
    },
    SetCodexExecutionMode {
        mode: CodexExecutionMode,
    },
    ChooseCodexWorkspace {},
    ClearCodexWorkspace {},
    DecideCodexApproval {
        id: RunId,
        request_id: String,
        approve: bool,
    },
    CreateEncryptedBackup {
        output_path: String,
        #[serde(default)]
        recovery_key: Option<String>,
    },
    VerifyEncryptedBackup {
        path: String,
        recovery_key: String,
    },
    RestoreEncryptedBackup {
        path: String,
        recovery_key: String,
        #[serde(default)]
        target_profile_dir: Option<String>,
    },
    GetDbHealth {},
    DismissRestoreNotice {},
    RunDbMaintenance {},
    GetRemoteBackupConfig {},
    SaveRemoteBackupConfig {
        enabled: bool,
        provider_kind: String,
        endpoint_url: String,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        secret: Option<String>,
        #[serde(default)]
        clear_secret: Option<bool>,
        #[serde(default)]
        path_prefix: Option<String>,
        #[serde(default)]
        region: Option<String>,
        #[serde(default)]
        bucket: Option<String>,
        #[serde(default)]
        backup_passphrase: Option<String>,
        #[serde(default)]
        clear_backup_passphrase: Option<bool>,
        #[serde(default)]
        auto_interval_hours: u32,
    },
    TestRemoteBackupConnection {},
    UploadEncryptedBackupRemote {
        #[serde(default)]
        recovery_key: Option<String>,
    },
    ListRemoteBackups {},
    DownloadRemoteBackup {
        remote_path: String,
        output_path: String,
    },
    GetRuntimeDistributionStatus {},
    HydrateRuntimeComponent {
        component_id: String,
        archive_path: String,
        expected_sha256: String,
    },
    DownloadAndHydrateRuntimeComponent {
        component_id: String,
        download_url: String,
        expected_sha256: String,
    },
    GetRuntimeHydrationProgress {},
    CancelRuntimeHydration {},
    CheckAppUpdate {
        #[serde(default)]
        feed_url: Option<String>,
    },
    DownloadAndInstallUpdate {
        download_url: String,
        expected_sha256: String,
        #[serde(default)]
        launch_installer: Option<bool>,
    },
    GetDownloadMirrorStatus {
        #[serde(default)]
        probe_now: Option<bool>,
    },
    SaveDownloadMirrorConfig {
        mode: String,
        #[serde(default)]
        custom_prefix: Option<String>,
        #[serde(default)]
        probe_now: Option<bool>,
    },
    GetSystemErgonomics {},
    SaveSystemErgonomics {
        launch_at_login: bool,
        shortcuts_enabled: bool,
        quick_search_shortcut: String,
        toggle_perception_shortcut: String,
        post_meeting_summary_enabled: bool,
        #[serde(default)]
        close_behavior: Option<WindowCloseBehavior>,
    },
    ListPostMeetingSummaries {},
    DismissPostMeetingSummary {
        id: String,
    },
    MaterializePostMeetingSummary {
        id: String,
        #[serde(default)]
        create_graph_node: Option<bool>,
    },
    RefinePostMeetingSummary {
        id: String,
    },
    GetUserMemoryProfile {},
    SaveUserMemoryProfile {
        enabled: bool,
        #[serde(default)]
        display_role: String,
        #[serde(default)]
        reporting_style: String,
        #[serde(default)]
        focus_projects: Vec<String>,
        #[serde(default)]
        domain_glossary: Vec<String>,
        #[serde(default)]
        custom_preferences: String,
    },
    GetBriefingSettings {},
    SaveBriefingSettings {
        daily_enabled: bool,
        daily_hm: String,
        weekly_enabled: bool,
        weekly_weekday: u8,
        weekly_hm: String,
    },
    ListWorkBriefings {
        #[serde(default)]
        include_dismissed: Option<bool>,
    },
    GenerateWorkBriefing {
        briefing_kind: String,
    },
    RefineWorkBriefing {
        id: String,
    },
    DismissWorkBriefing {
        id: String,
    },
    ExportKbMarkdownVault {
        output_dir: String,
        #[serde(default)]
        include_archived: Option<bool>,
    },
    ImportKbMarkdownVault {
        input_dir: String,
    },
    GetKbUndoState {},
    UndoKbAction {},
    RedoKbAction {},
    CleanupShortNoiseAudio {},
    GetPendingAudioAttributions {},
    ResolveAudioAttribution {
        attribution_id: String,
        decision: String,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        new_project_title: Option<String>,
    },
    PickLocalFolder {
        #[serde(default)]
        title: Option<String>,
    },
    ChooseFolderForImport {
        #[serde(default)]
        large_file_threshold_mb: Option<u64>,
    },
    AnalyzeFolderForImport {
        path: String,
        #[serde(default)]
        large_file_threshold_mb: Option<u64>,
    },
    ExecuteFolderImportPlan {
        plan_id: String,
        #[serde(default)]
        answers: std::collections::BTreeMap<String, String>,
        #[serde(default)]
        group_overrides: Option<Vec<FolderGroupOverride>>,
        #[serde(default)]
        session_id: Option<String>,
    },
    GetUiPreferences {},
    SaveUiPreferences {
        preferences: UiPreferences,
    },
    GetLocalMcpStatus {},
    SetLocalMcpEnabled {
        enabled: bool,
    },
    KbGetNodeBacklinks {
        node_id: String,
    },
    KbLinkMention {
        node_id: String,
        target_kind: String,
        target_id: String,
        #[serde(default)]
        relation: Option<String>,
    },
    KbGetHealthReport {},
    ListWatchedFolders {},
    AddWatchedFolder {
        path: String,
        #[serde(default)]
        auto_parse_new: Option<bool>,
        #[serde(default)]
        large_file_threshold_mb: Option<u64>,
    },
    RemoveWatchedFolder {
        id: String,
    },
    ScanWatchedFolder {
        #[serde(default)]
        id: Option<String>,
    },
    GetAudioLiveLevel {},
    RunMicSelfCheck {
        #[serde(default)]
        duration_ms: Option<u64>,
    },
    AddVoiceBookmark {
        #[serde(default)]
        source_id: Option<String>,
        #[serde(default)]
        timeline_entry_id: Option<String>,
        #[serde(default)]
        offset_ms: Option<u64>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        category: Option<String>,
        #[serde(default)]
        note: Option<String>,
    },
    ListVoiceBookmarks {
        #[serde(default)]
        source_id: Option<String>,
        #[serde(default)]
        timeline_entry_id: Option<String>,
    },
    DeleteVoiceBookmark {
        id: String,
    },
    ReassignAudioProject {
        timeline_entry_id: String,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        new_project_title: Option<String>,
    },
    KbGetDailyDigest {
        #[serde(default)]
        date: Option<String>,
        #[serde(default)]
        days: Option<u8>,
        #[serde(default)]
        limit: Option<u32>,
    },
    KbListOpenCommitments {
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        date_from: Option<String>,
        #[serde(default)]
        date_to: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    KbCompleteCommitment {
        entry_id: EntityId,
        todo_status: String,
        #[serde(default)]
        note: Option<String>,
    },
    KbEstimateWeaveCost {
        #[serde(default)]
        scope: Option<String>,
    },
    KbGetWeaveStatus {
        #[serde(default)]
        run_id: Option<String>,
    },
    KbStartWeaveRun {
        #[serde(default)]
        scope: Option<String>,
        #[serde(default)]
        confirmed_token_estimate: Option<u64>,
        #[serde(default)]
        max_token_budget: Option<u64>,
        #[serde(default)]
        engine_override: Option<String>,
    },
    KbResumeWeaveRun {
        run_id: String,
        #[serde(default)]
        max_token_budget: Option<u64>,
    },
    KbPauseOrCancelWeaveRun {
        run_id: String,
        cancel: bool,
    },
    KbListWorkstreams {
        #[serde(default)]
        include_archived: Option<bool>,
        #[serde(default)]
        limit: Option<u32>,
    },
    KbListWeaveInsights {
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        kind_filter: Option<String>,
        #[serde(default)]
        workstream_id: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    KbResolveWeaveInsight {
        insight_id: String,
        status: String,
        #[serde(default)]
        note: Option<String>,
    },
}
