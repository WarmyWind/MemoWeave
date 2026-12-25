//! DesktopView IPC response enum.
use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DesktopView {
    WorkspaceRoute { route: WorkspaceRoute },
    PersonDirectory { items: Vec<PersonDirectoryEntry>, next: Option<EntityId>, truncated: bool },
    CapabilitySnapshot {
        schema_version: u32,
        items: Vec<CapabilityStatus>,
    },
    OnboardingProgress { progress: OnboardingProgress },
    NativeDrops {snapshot:NativeDropSnapshot},
    BuiltinDocumentSelected {
        session: RunId,
        selection: Option<ImportSelection>,
        purpose: ImportUse,
        policy_revision: u64,
        model_revision: u64,
        model: String,
        requires_external_consent: bool,
    },
    BuiltinAgentStatus {
        ready: bool,
        model: Option<String>,
        local_only: bool,
        provider: Option<memoweave_model_gateway::llm_settings::LlmProvider>,
        memory_query_allowed: bool,
    },
    BuiltinSession {
        session: BuiltinSession,
    },
    BuiltinMethodLibrary {
        methods: Vec<BuiltinMethodEntry>,
        next: Option<EntityId>,
        memory_enabled: bool,
        policy_revision: u64,
    },
    BuiltinMethodChanged {
        method: Box<BuiltinMethodEntry>,
        policy_revision: u64,
    },
    PreparationExampleRecorded { example: EntityId },
    PreparationExampleLibrary {
        examples: Vec<BuiltinPreparationExample>,
        next: Option<EntityId>,
        model: Option<BuiltinMethodModel>,
        policy_revision: u64,
    },
    BuiltinWindows {
        session: RunId,
        revision: u64,
        model_revision: u64,
        requires_external_consent: bool,
        model: String,
        options: Vec<ScreenWindowOption>,
    },
    BuiltinSessionClosed {
        session: RunId,
    },
    BuiltinArtifactOpened {
        artifact: RunId,
    },
    LlmSettings {
        settings: memoweave_model_gateway::llm_settings::LlmSettings,
        runtime_ready: bool,
        probing: bool,
    },
    LlmConnectionProbe {
        result: memoweave_model_gateway::pi_probe::LlmProbeResult,
        elapsed_ms: u64,
        configuration_revision: u64,
    },
    LlmProbeCancellation {
        requested: bool,
    },
    LlmProbeStatus {
        configuration_revision: u64,
        result: Option<memoweave_model_gateway::pi_probe::LlmProbeResult>,
    },
    PiProviders {
        catalog: serde_json::Value,
    },
    PiLocalAuth {
        auth: serde_json::Value,
    },
    PiCliAuthImported {
        result: memoweave_model_gateway::pi_probe::PiCliAuthImportResult,
    },
    PiOauthStatus {
        status: memoweave_model_gateway::pi_oauth::PiOauthStatus,
    },
    ExternalUrlOpened {
        opened: bool,
    },
    PerceptionPolicy {
        policy: PerceptionPolicy,
    },
    PerceptionStatus {
        status: PerceptionStatus,
    },
    RunningWindows {
        windows: Vec<RunningWindowInfo>,
    },
    WindowWatchPresets {
        presets: Vec<WindowWatchPreset>,
    },
    AutoArchiveCompleted {
        result: AutoArchiveResult,
    },
    EventKeyframe {
        keyframe: EventKeyframeData,
    },
    EventImageAnalyzed {
        result: EventImageAnalysisResult,
    },
    HotwordCorrectionPreview {
        preview: HotwordCorrectionPreview,
    },
    HotwordSuggestions {
        suggestions: Vec<HotwordSuggestion>,
    },
    HotwordSuggestionUpdated {
        suggestion: HotwordSuggestion,
        policy: PerceptionPolicy,
        pending_count: u32,
    },
    AudioSpeakerClaimed {
        source_id: String,
        updated_units: u32,
        speaker_label: String,
        person_id: String,
        enrolled_voiceprint: bool,
    },
    AudioTranscriptUnitUpdated {
        source_id: String,
        source_revision: String,
        unit_index: u32,
        text: String,
        suggestions_added: u32,
    },
    HotwordsReapplied {
        scanned_sources: u32,
        updated_sources: u32,
        total_replacements: u32,
        summary: String,
    },
    ChatSessions {
        sessions: Vec<SavedChatSession>,
    },
    PersonConfirmed {
        person: EntityId,
        name: String,
    },
    ExternalAgents {
        runtime_ready: bool,
        scanning: bool,
        snapshot: Option<memoweave_model_gateway::agent_discovery::AgentDiscovery>,
    },
    ExternalAgentScanCancellation {
        requested: bool,
    },
    ExternalAgentReauthLaunched {
        agent_id: String,
        command: String,
        launched: bool,
        message: String,
    },
    UsageTelemetry {
        summary: UsageTelemetrySummary,
    },
    AgentSelection {
        selection: memoweave_model_gateway::agent_selection::AgentSelection,
        ready: bool,
        switching: bool,
        configuration_state: String,
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        harness_prefs: std::collections::BTreeMap<String, HarnessTuningPref>,
    },
    ImportBatchSelected {
        selection: Option<BatchSelection>,
    },
    ImportBatchDiscarded {
        batch: RunId,
    },
    ImportBatchProgress {
        batch: memoweave_ingestion::batch_jobs::ImportBatch,
    },
    ImportAnalysis {
        batch: RunId,
        items: Vec<memoweave_understanding::import_analysis::ImportAnalysis>,
    },
    DocumentVersions {
        snapshot: memoweave_ingestion::document_versions::VersionSnapshot,
    },
    BuiltinMemoryConsent {
        enabled: bool,
        requires_external: bool,
        provider: Option<String>,
    },
    ImportMemorySettings {
        enabled: bool,
        requires_external: bool,
        model_revision: u64,
    },
    ImportMemoryProgress {
        batch: RunId,
        items: Vec<memoweave_memory::import_jobs::ImportMemoryJob>,
    },
    ImportBatches {
        batches: Vec<memoweave_ingestion::batch_jobs::BatchOverview>,
    },
    MemoryGraph {
        graph: memoweave_memory_graph::GraphSlice,
    },
    GraphNodeDetail {
        detail: Box<GraphNodeDetail>,
    },
    GraphEdgeDetail {
        detail: Box<GraphEdgeDetail>,
    },
    Notifications {
        snapshot: memoweave_notifications::Snapshot,
    },
    SystemReminders { status:SystemReminderStatus, items:Vec<SystemReminderItem> },
    SystemReminderActivation { token:Option<RunId>, open_settings:bool },
    WorkTask { task:WorkTaskView },
    WorkReports { reports: Vec<ReportRow>, next: Option<EntityId>, policy_revision: u64 },
    WorkReport { report: Box<ReportReaderView> },
    WorkReportExported { report: Box<ReportReaderView>, filename: String },
    WorkReportMutated { report: EntityId, deleted: bool, archived: bool },
    KbGraph { snapshot: KbGraphSnapshot },
    KbNodeSaved { node: KbGraphNode },
    KbNodeDeleted { result: KbDeleteResult },
    KbEdgeSaved { edge: KbGraphEdge },
    KbEdgeDeleted { edge_id: String },
    KbNodesMerged { result: KbMergeNodesResult },
    KbBatchMutation {
        affected_nodes: u32,
        affected_edges: u32,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_title: Option<String>,
    },
    KbReorganizeResult {
        mode: String,
        merged_nodes: u32,
        updated_nodes: u32,
        created_edges: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_title: Option<String>,
        summary: String,
    },
    KbNodesChatContext {
        context: KbNodesChatContextPayload,
    },
    KbTimeline { snapshot: KbTimelineSnapshot },
    KbTimelineEntrySaved { entry: KbTimelineEntry },
    KbTimelineEntryDeleted { result: KbDeleteResult },
    KbGraphCurated { result: KbCurateGraphResult },
    KbTimelineCurated { result: KbCurateTimelineResult },
    KbArchiveSuggestions { suggestions: Vec<KbArchiveSuggestion> },
    KbArchiveUpdated { result: KbArchiveMutationResult },
    KbExported { result: KbExportResult },
    KbGroomProposals { snapshot: KbGroomSnapshot },
    KbGroomRunResult { result: KbGroomRunResult },
    KbGroomProposalResolved { proposal: KbGroomProposal, pending_count: u32 },
    WorkObservations {
        items: Vec<WorkObservationItem>,
        next: Option<EntityId>,
    },
    WorkObservationDetail {
        episode: EntityId,
        units: Vec<WorkObservationUnit>,
        truncated: bool,
    },
    ScreenWindows {
        options: Vec<ScreenWindowOption>,
        policy_revision: u64,
    },
    ScreenCaptureStatus {
        model_state: String,
        worker_ready: bool,
        input: Option<ScreenCaptureState>,
    },
    AudioInputs {
        options: Vec<AudioInputOption>,
        policy_revision: u64,
    },
    AudioCaptureStatus {
        model_state: String,
        inputs: Vec<AudioCaptureState>,
        #[serde(default)]
        proactive_enabled: bool,
        #[serde(default)]
        proactive_phase: String,
        #[serde(default)]
        preferred_microphone: Option<String>,
        #[serde(default)]
        meeting_dual_track: MeetingDualTrackStatus,
        #[serde(default)]
        processing_stage: String,
        #[serde(default)]
        recent_activities: Vec<AudioKnowledgeActivity>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_activity_at_ms: Option<i64>,
    },
    WorkQueue {
        tasks: Vec<WorkTaskView>,
        candidates: Vec<ReviewCandidateView>,
        next_task: Option<EntityId>,
        next_candidate: Option<EntityId>,
        policy_revision: u64,
    },
    TaskCandidatePreview {
        token: RunId,
        title: String,
        quote: String,
        source_label: String,
        decision: TaskReviewChoice,
        impacts: Vec<String>,
    },
    TaskCandidateApplied {
        candidate: EntityId,
        task: Option<RevisionRef>,
        decision: TaskReviewChoice,
    },
    WorkTaskChanged {
        task: WorkTaskView,
    },
    SemanticStatus {
        model_state: String,
        indexed: bool,
        building: bool,
        can_rebuild: bool,
    },
    QuickSearchResults {
        results: QuickSearchResults,
    },
    SemanticRebuilt {
        receipt: SemanticBuildReceipt,
    },
    SemanticRebuildCancelled {
        cleanup_pending: bool,
    },
    WorkCancelled {
        cleanup_pending: bool,
    },
    WorkUnderstandingStatus {
        model_state: String,
        owner_ready: bool,
        #[serde(default)]
        memory_enabled: bool,
        can_process: bool,
        model: Option<String>,
        external: bool,
    },
    WorkProcessed {
        receipt: WorkProcessingReceipt,
        candidates: Vec<WorkCandidatePreview>,
    },
    OwnerProfile {
        profile: OwnerProfile,
    },
    AgentSettings {
        settings: AgentSettings,
    },
    ImportStatus {
        parser_ready: bool,
        temporary_ready: bool,
        image_text_state: String,
        speech_state: String,
    },
    ImportAdopted {
        adoption: ImportAdoption,
    },
    ImportCancelled {
        id: RunId,
    },
    TemporaryImportClosed {
        id: RunId,
        cleanup_pending: bool,
    },
    ImportFileSelected {
        selection: Option<ImportSelection>,
    },
    ImportFileDiscarded {
        id: RunId,
    },
    MemorySettings {
        settings: MemorySettings,
    },
    Status {
        status: DesktopStatus,
    },
    GlobalControl { control:GlobalControlStatus },
    CaptureControl { control:CaptureControlStatus },
    PhoneSyncSettings { settings: PhoneSyncSettings },
    PhonePairCode { pairing: PhonePairCode },
    DataSettings { settings:DataControlSettings },
    DataPreview { preview:DataImpactPreview },
    ManagedBackup { backup:DataManagedBackup },
    BackupRecoveryReview {
        backup_id: RunId,
        archive_epochs: Epochs,
        staged_objects: u64,
        staged_originals: u64,
        status: BackupRecoveryStatus,
    },
    PrimaryMigration { migration: PrimaryMigrationView },
    DataProgress { progress:DataChangeProgress },
    DataPreviewDiscarded { token:RunId },
    Timeline {
        date: String,
        items: Vec<TimelineItem>,
        next_cursor: Option<String>,
        coverage: String,
        #[serde(default)]
        snapshot_id: Option<RunId>,
        #[serde(default)]
        snapshot_watermark: u64,
    },
    Calendar {
        year: i32,
        month: Option<u8>,
        days: Vec<CalendarDay>,
        watermark: u64,
    },
    TimelineDelta {
        date: String,
        snapshot_id: RunId,
        new_count: u32,
        unavailable_ids: Vec<EntityId>,
    },
    Located {
        event_id: EntityId,
        date: String,
        #[serde(default)]
        cursor: Option<String>,
    },
    ChatAccepted {
        run_id: RunId,
    },
    ChatMessage {
        message: ChatMessage,
    },
    ChatClosed {
        id: RunId,
        cleanup_pending: bool,
    },
    EventDetail {
        detail: Box<EventDetail>,
    },
    SourceMedia {
        handle: RunId,
        mime_type: String,
        base64: String,
        source_revision: String,
    },
    SourceMediaChunk {
        handle: String,
        source_revision: String,
        mime_type: String,
        total_bytes: u64,
        offset_bytes: u64,
        next_offset: u64,
        done: bool,
        base64: String,
    },
    ProjectOptions {
        options: Vec<DetailPerson>,
    },
    ProjectReviewPreview {
        token: RunId,
        event_id: EntityId,
        before: String,
        after: String,
        impacts: Vec<String>,
    },
    ProjectReviewApplied {
        event_id: EntityId,
        revision: RevisionRef,
        requires_reassessment: bool,
    },
    SpeakerPeople {
        options: Vec<DetailPerson>,
    },
    SpeakerReviewPreview {
        token: RunId,
        record_id: EntityId,
        before: String,
        after: String,
        impacts: Vec<String>,
    },
    SpeakerReviewApplied {
        record_id: EntityId,
        revision: RevisionRef,
        requires_reassessment: bool,
    },
    VoiceEnrollmentPreview {
        token: RunId,
        record_id: EntityId,
        person: String,
        duration_ms: u64,
    },
    VoiceEnrolled {
        record_id: EntityId,
        sample_count: usize,
        independent_recordings: usize,
        voiced_ms: u64,
    },
    VoicePersonSuggestion {
        record_id: EntityId,
        candidate: Option<DetailPerson>,
    },
    VoiceProfiles {
        items: Vec<DesktopVoiceProfile>,
        next: Option<EntityId>,
    },
    VoiceProfileRevoked {
        profile: EntityId,
    },
    EncryptedBackupCreated {
        backup: EncryptedBackupReceipt,
    },
    EncryptedBackupVerified {
        verification: EncryptedBackupVerification,
    },
    EncryptedBackupRestored {
        restore: EncryptedBackupRestoreResult,
    },
    DbHealth {
        health: DbHealthStatus,
    },
    RestoreNoticeDismissed {
        dismissed: bool,
    },
    DbMaintenanceCompleted {
        result: DbMaintenanceResult,
    },
    RemoteBackupConfig {
        config: RemoteBackupConfig,
    },
    RemoteBackupConnectionTested {
        result: RemoteBackupTestResult,
    },
    RemoteBackupUploaded {
        upload: RemoteBackupUploadResult,
    },
    RemoteBackupsListed {
        items: Vec<RemoteBackupItem>,
    },
    RemoteBackupDownloaded {
        local_path: String,
        remote_path: String,
        bytes: u64,
        sha256: String,
    },
    RuntimeDistributionStatus {
        status: RuntimeDistributionStatus,
    },
    RuntimeComponentHydrated {
        component: RuntimeComponentStatus,
    },
    RuntimeHydrationProgress {
        progress: RuntimeHydrationProgress,
    },
    AppUpdateChecked {
        result: AppUpdateCheckResult,
    },
    AppUpdateInstalled {
        result: AppUpdateInstallResult,
    },
    DownloadMirrorStatus {
        status: DownloadMirrorStatus,
    },
    SystemErgonomics {
        settings: SystemErgonomicsSettings,
        autostart_registered: bool,
        shortcut_warnings: Vec<String>,
    },
    PostMeetingSummaries {
        summaries: Vec<PostMeetingSummary>,
    },
    PostMeetingSummaryDismissed {
        id: String,
        pending_count: u32,
    },
    PostMeetingSummaryMaterialized {
        summary: PostMeetingSummary,
        timeline_entry_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        graph_node_id: Option<String>,
        message: String,
    },
    PostMeetingSummaryRefined {
        summary: PostMeetingSummary,
        used_ai: bool,
        note: String,
    },
    UserMemoryProfile {
        profile: UserMemoryProfile,
    },
    BriefingSettings {
        settings: BriefingSettings,
    },
    WorkBriefings {
        briefings: Vec<WorkBriefing>,
    },
    WorkBriefingGenerated {
        briefing: WorkBriefing,
        created: bool,
    },
    WorkBriefingRefined {
        briefing: WorkBriefing,
        used_ai: bool,
        note: String,
    },
    WorkBriefingDismissed {
        id: String,
        pending_count: u32,
    },
    KbVaultExported {
        output_dir: String,
        exported_nodes: u32,
        exported_edges: u32,
        written_files: u32,
        skipped_unchanged: u32,
        summary: String,
    },
    KbVaultImported {
        input_dir: String,
        scanned_files: u32,
        created_nodes: u32,
        updated_nodes: u32,
        created_edges: u32,
        skipped_unchanged: u32,
        summary: String,
    },
    KbUndoState {
        state: KbUndoState,
    },
    KbUndoApplied {
        direction: String,
        label: String,
        state: KbUndoState,
    },
    ShortNoiseAudioCleaned {
        removed_count: u32,
        scanned_count: u32,
    },
    PendingAudioAttributions {
        items: Vec<PendingAudioAttribution>,
        pending_count: u32,
    },
    AudioAttributionResolved {
        result: AudioAttributionResolution,
    },
    LocalFolderPicked {
        path: Option<String>,
    },
    FolderImportPlan {
        plan: Box<FolderImportPlan>,
    },
    FolderImportPicked {
        plan: Option<Box<FolderImportPlan>>,
    },
    FolderImportExecuted {
        result: Box<FolderImportExecutionResult>,
    },
    UiPreferences {
        preferences: UiPreferences,
    },
    LocalMcpStatus {
        enabled: bool,
        running: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bind_url: Option<String>,
        discovery_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_hint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        python_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp_script_path: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        capabilities: Vec<String>,
    },
    KbNodeBacklinks {
        node_id: String,
        backlinks: Vec<KbBacklinkItem>,
        unlinked_mentions: Vec<KbUnlinkedMentionItem>,
    },
    KbHealthReport {
        report: KbHealthReport,
    },
    WatchedFolders {
        folders: Vec<WatchedFolderItem>,
    },
    WatchedFolderScanResult {
        results: Vec<WatchedFolderScanSummary>,
    },
    AudioLiveLevel {
        level: AudioLiveLevel,
    },
    MicSelfCheckResult {
        result: MicSelfCheckResult,
    },
    VoiceBookmark {
        bookmark: VoiceBookmarkItem,
    },
    VoiceBookmarks {
        bookmarks: Vec<VoiceBookmarkItem>,
    },
    LocalSourceFileOpened {
        opened: bool,
        resolved_path: String,
        from_archive: bool,
        message: String,
    },
    KbDailyDigest {
        digest: KbDailyDigestView,
    },
    KbOpenCommitments {
        result: KbOpenCommitmentsView,
    },
    KbCommitmentCompleted {
        result: KbCommitmentCompletedView,
    },
    KbWeaveCostEstimate {
        estimate: KbWeaveCostEstimate,
    },
    KbWeaveStatus {
        run: Option<KbWeaveRunStatusView>,
    },
    KbWorkstreams {
        result: KbWorkstreamsView,
    },
    KbWeaveInsights {
        result: KbWeaveInsightsView,
    },
    KbWeaveInsightResolved {
        insight: KbWeaveInsightItem,
        active_count: u32,
    },
}
