//! Actual timeline port. Full app composition adds capture/chat/settings; this adapter never reports them ready.
use crate::timeline::*;
use memoweave_desktop::*;
use memoweave_domain::*;
use std::sync::Arc;
pub struct TimelineDesktopAdapter {
    pub timeline: Arc<TimelineService>,
    pub initial_event: Option<EntityId>,
    pub mode: AdapterMode,
}
fn failure(error: TimelineError) -> UiError {
    match error {
        TimelineError::Invalid => {
            memoweave_desktop::error("invalid_date", "请选择有效的历史日期。")
        }
        TimelineError::Expired => {
            memoweave_desktop::error("snapshot_expired", "这份浏览快照已失效，请刷新这一天。")
        }
        TimelineError::Unavailable => {
            memoweave_desktop::error("scope_unavailable", "当前记录范围不可读取。")
        }
    }
}
fn stage(value: &str) -> &str {
    match value {
        "saved_copy" => "草稿已保存",
        "delivered" => "已有交付回执",
        "accepted" => "已验收",
        "editing" => "正在编辑",
        "viewed" => "查看记录",
        "planned" => "工作计划",
        "submission_failed" => "提交未成功",
        "mentioned" => "工作提及",
        "import_started" => "发起资料导入",
        "import_receipt_recovered" => "恢复资料接收回执",
        "mobile_memo" => "手机同步备忘",
        "manual_note" => "工作笔记",
        "decision" => "决策记录",
        "milestone" => "里程碑",
        "meeting" => "会议纪要",
        "todo" => "待办事项",
        "curated_digest" => "智能梳理摘要",
        "import_doc" => "资料文档",
        "work_event" => "工作记录",
        _ => "工作进展",
    }
}
impl DesktopCore for TimelineDesktopAdapter {
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
        match &request.action {
            DesktopAction::GetPhoneSyncSettings {}
            | DesktopAction::StartPhoneSync { .. }
            | DesktopAction::StopPhoneSync {}
            | DesktopAction::CreatePhonePairCode {}
            | DesktopAction::DecidePhonePairing { .. }
            | DesktopAction::RevokePhonePairing { .. }
            | DesktopAction::GrantPhoneCapture { .. }
            | DesktopAction::PausePhoneCapture { .. } => Err(error("phone_sync_unavailable", "此运行模式尚未接入手机同步。")),
            DesktopAction::GetGlobalControl{}|DesktopAction::EmergencyStop{}|DesktopAction::ResumeGlobalWork{..}|DesktopAction::GetCaptureControl{}|DesktopAction::PauseAllCapture{}|DesktopAction::ResumePausedCapture{..}=>Err(error("global_control_unavailable","此运行模式尚未接入全局控制。")),
            DesktopAction::GetOnboardingProgress { .. }
            | DesktopAction::SaveOnboardingProgress { .. }
            | DesktopAction::ListWorkObservations { .. }
            | DesktopAction::GetAgentSelection { .. }
            | DesktopAction::SelectAgent { .. }
            | DesktopAction::GetExternalAgents { .. }
            | DesktopAction::ScanExternalAgents { .. }
            | DesktopAction::CancelExternalAgentScan { .. }
            | DesktopAction::ChooseImportBatch { .. }
            | DesktopAction::GetLlmSettings { .. }
            | DesktopAction::GetLlmProbeStatus {}
            | DesktopAction::ListChatSessions {}
            | DesktopAction::SaveChatSession { .. }
            | DesktopAction::DeleteChatSession { .. }
            | DesktopAction::ConfirmPersonCandidate { .. }
            | DesktopAction::GetBuiltinMemoryConsent { .. }
            | DesktopAction::GetImportMemorySettings { .. }
            | DesktopAction::SetImportMemorySettings { .. }
            | DesktopAction::GetImportMemoryProgress { .. }
            | DesktopAction::RetryImportMemory { .. }
            | DesktopAction::SetBuiltinMemoryConsent { .. }
            | DesktopAction::GetBuiltinAgentStatus { .. }
            | DesktopAction::GetNativeDrops { .. }
            | DesktopAction::ClaimBuiltinDrop { .. }
            | DesktopAction::ClaimChatDrop { .. }
            | DesktopAction::AttachDroppedFile { .. }
            | DesktopAction::AttachBuiltinDroppedFile { .. }
            | DesktopAction::SetRetentionDays { .. }
            | DesktopAction::DiscardNativeDrop { .. }
            | DesktopAction::OpenBuiltinSession { .. }
            | DesktopAction::ChooseRelatedProcessing { .. }
            | DesktopAction::ChooseBuiltinDocument { .. }
            | DesktopAction::AdoptBuiltinDocument { .. }
            | DesktopAction::RemoveBuiltinDocument { .. }
            | DesktopAction::ListBuiltinWindows { .. }
            | DesktopAction::SelectBuiltinWindow { .. }
            | DesktopAction::WithdrawBuiltinWindow { .. }
            | DesktopAction::GetBuiltinSession { .. }
            | DesktopAction::ChooseBuiltinVersions { .. }
            | DesktopAction::SendBuiltinMessage { .. }
            | DesktopAction::SendScopedBuiltinMessage { .. }
            | DesktopAction::SendBuiltinMethod { .. }
            | DesktopAction::GetBuiltinMethods { .. }
            | DesktopAction::GetPreparationExamples { .. }
            | DesktopAction::ExtractBuiltinMethod { .. }
            | DesktopAction::RecordPreparationExample { .. }
            | DesktopAction::RecordPreparationException { .. }
            | DesktopAction::SaveBuiltinMethod { .. }
            | DesktopAction::ReviewBuiltinMethod { .. }
            | DesktopAction::RequeryBuiltinMessage { .. }
            | DesktopAction::RetryBuiltinPreparation { .. }
            | DesktopAction::SetBuiltinSessionMode { .. }
            | DesktopAction::CancelBuiltinSession { .. }
            | DesktopAction::CloseBuiltinSession { .. }
            | DesktopAction::DecideBuiltinTool { .. }
            | DesktopAction::OpenBuiltinArtifact { .. }
            | DesktopAction::SaveLlmSettings { .. }
            | DesktopAction::ProbeLlmConnection { .. }
            | DesktopAction::CancelLlmProbe { .. }
            | DesktopAction::ListPiProviders { .. }
            | DesktopAction::DetectPiLocalAuth { .. }
            | DesktopAction::ImportPiCliAuth { .. }
            | DesktopAction::StartPiOauthLogin { .. }
            | DesktopAction::GetPiOauthStatus { .. }
            | DesktopAction::SubmitPiOauthInput { .. }
            | DesktopAction::CancelPiOauthLogin { .. }
            | DesktopAction::LogoutPiProvider { .. }
            | DesktopAction::OpenExternalUrl { .. }
            | DesktopAction::OpenLocalSourceFile { .. }
            | DesktopAction::GetPerceptionPolicy {}
            | DesktopAction::SavePerceptionPolicy { .. }
            | DesktopAction::GetPerceptionStatus {}
            | DesktopAction::ListRunningWindows {}
            | DesktopAction::GetWindowWatchPresets {}
            | DesktopAction::SnoozePerceptionToday {}
            | DesktopAction::ClearPerceptionSnooze {}
            | DesktopAction::RunAutoArchiveNow {}
            | DesktopAction::ReadEventKeyframe { .. }
            | DesktopAction::AnalyzeEventImageNow { .. }
            | DesktopAction::PreviewHotwordCorrection { .. }
            | DesktopAction::ListHotwordSuggestions {}
            | DesktopAction::AcceptHotwordSuggestion { .. }
            | DesktopAction::DismissHotwordSuggestion { .. }
            | DesktopAction::ClaimAudioSpeaker { .. }
            | DesktopAction::GetImportBatch { .. }
            | DesktopAction::DiscardImportBatch { .. }
            | DesktopAction::AdoptImportBatch { .. }
            | DesktopAction::GetImportBatches { .. }
            | DesktopAction::GetImportBatchProgress { .. }
            | DesktopAction::GetImportAnalysis { .. }
            | DesktopAction::GetDocumentVersions { .. }
            | DesktopAction::RetryImportAnalysis { .. }
            | DesktopAction::CancelImportBatch { .. }
            | DesktopAction::RetryImportBatch { .. }
            | DesktopAction::RetryImportItem { .. }
            | DesktopAction::GetMemoryGraph { .. }
            | DesktopAction::GetMemoryNeighborhood { .. }
            | DesktopAction::ReadGraphNode { .. }
            | DesktopAction::ReadGraphEdge { .. }
            | DesktopAction::ReadGraphSourceMedia { .. }
            | DesktopAction::GetNotifications {}
            | DesktopAction::GetSystemReminders { .. }
            | DesktopAction::TakeSystemNotificationActivation {}
            | DesktopAction::SetSystemReminders { .. }
            | DesktopAction::ProbeSystemNotifications {}
            | DesktopAction::OpenSystemReminder { .. }
            | DesktopAction::DismissSystemReminder { .. }
            | DesktopAction::GetWorkTask { .. }
            | DesktopAction::AcknowledgeNotification { .. }
            | DesktopAction::SetWorkTaskDeadline { .. }
            | DesktopAction::ProcessWorkSource { .. }
            | DesktopAction::CancelWorkSourceAnalysis { .. }
            | DesktopAction::ReadWorkObservation { .. }
            | DesktopAction::ReadObservationSources { .. }
            | DesktopAction::RunWorkspaceCommand { .. }
            | DesktopAction::CreateScopedWorkReport { .. }
            | DesktopAction::ListPeople { .. }
            | DesktopAction::ListScreenWindows {}
            | DesktopAction::GetScreenCaptureStatus {}
            | DesktopAction::StartScreenWindow { .. }
            | DesktopAction::StopScreenCapture {}
            | DesktopAction::PauseScreenCapture {}
            | DesktopAction::ResumeScreenCapture {..}
            | DesktopAction::ChooseImportFile {}
            | DesktopAction::DiscardImportFile { .. }
            | DesktopAction::GetImportStatus {}
            | DesktopAction::AdoptImportFile { .. }
            | DesktopAction::CancelImportFile { .. }
            | DesktopAction::CloseTemporaryImport { .. } => Err(memoweave_desktop::error(
                "import_not_ready",
                "资料导入服务尚未连接。",
            )),
            DesktopAction::GetMemorySettings {}
            | DesktopAction::GetCapabilitySnapshot {}
            | DesktopAction::GetVoiceProfiles { .. }
            | DesktopAction::PreviewVoiceEnrollment { .. }
            | DesktopAction::ApplyVoiceEnrollment { .. }
            | DesktopAction::SuggestVoicePerson { .. }
            | DesktopAction::StartIsolatedVoiceInput { .. }
            | DesktopAction::RevokeVoiceProfile { .. }
            | DesktopAction::GetDataSettings{..}
            | DesktopAction::PrimaryMigration{..}
            | DesktopAction::PreviewDataDeletion{..}
            | DesktopAction::PreviewWorkRetention{..}
            | DesktopAction::PreviewManagedBackup{..}
            | DesktopAction::ReviewManagedBackup{..}
            | DesktopAction::ApplyDataChange{..}
            | DesktopAction::GetDataChange{..}
            | DesktopAction::RetryDataCleanup{..}
            | DesktopAction::DiscardDataPreview{..}
            | DesktopAction::ListAudioInputs {}
            | DesktopAction::GetAudioCaptureStatus {}
            | DesktopAction::StartAudioInput { .. }
            | DesktopAction::StopAudioInput { .. }
            | DesktopAction::PauseAudioInput{..}
            | DesktopAction::ResumeAudioInput{..}
            | DesktopAction::SetProactiveAudio{..}
            | DesktopAction::GetWorkQueue { .. }
            | DesktopAction::ListWorkReports { .. }
            | DesktopAction::ReadWorkReport { .. }
            | DesktopAction::CreatePreviousMonthReport { .. }
            | DesktopAction::RefreshReportBasis { .. }
            | DesktopAction::ApplyReportBasis { .. }
            | DesktopAction::EditReportText { .. }
            | DesktopAction::ExportWorkReport { .. }
            | DesktopAction::DeleteWorkReport { .. }
            | DesktopAction::ArchiveWorkReport { .. }
            | DesktopAction::KbListGraph { .. }
            | DesktopAction::KbCreateNode { .. }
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
            | DesktopAction::KbBuildNodesChatContext { .. }
            | DesktopAction::KbQueryTimeline { .. }
            | DesktopAction::KbCreateTimelineEntry { .. }
            | DesktopAction::KbUpdateTimelineEntry { .. }
            | DesktopAction::KbDeleteTimelineEntry { .. }
            | DesktopAction::KbRestoreTimelineEntry { .. }
            | DesktopAction::KbSmartCurateGraph {}
            | DesktopAction::KbSmartCurateTimeline { .. }
            | DesktopAction::KbArchiveItems { .. }
            | DesktopAction::KbUnarchiveItems { .. }
            | DesktopAction::KbSuggestSmartArchive {}
            | DesktopAction::KbApplySmartArchive { .. }
            | DesktopAction::KbExportKnowledge { .. }
            | DesktopAction::ListKbGroomProposals { .. }
            | DesktopAction::RunKbGrooming { .. }
            | DesktopAction::ResolveKbGroomProposal { .. }
            | DesktopAction::PreviewTaskCandidate { .. }
            | DesktopAction::ApplyTaskCandidate { .. }
            | DesktopAction::ControlWorkTask { .. }
            | DesktopAction::GetWorkUnderstandingStatus {}
            | DesktopAction::GetSemanticStatus {}
            | DesktopAction::QuickSearch { .. }
            | DesktopAction::RebuildSemanticIndex { .. }
            | DesktopAction::CancelSemanticRebuild {}
            | DesktopAction::CancelImportedWork { .. }
            | DesktopAction::ProcessImportedWork { .. }
            | DesktopAction::GetOwnerProfile {}
            | DesktopAction::SetOwnerProfile { .. }
            | DesktopAction::SetMemorySettings { .. }
            | DesktopAction::GetAgentSettings {}
            | DesktopAction::SetAgentSettings { .. }
            | DesktopAction::SetAgentBackground { .. }
            | DesktopAction::UpdateAgentBudget { .. }
            | DesktopAction::ResetAgentBudget { .. }
            | DesktopAction::SetCodexExecutionMode { .. }
            | DesktopAction::ChooseCodexWorkspace {}
            | DesktopAction::ClearCodexWorkspace {}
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
            | DesktopAction::SaveDownloadMirrorConfig { .. }
            | DesktopAction::GetSystemErgonomics {}
            | DesktopAction::SaveSystemErgonomics { .. }
            | DesktopAction::ListPostMeetingSummaries {}
            | DesktopAction::DismissPostMeetingSummary { .. }
            | DesktopAction::MaterializePostMeetingSummary { .. }
            | DesktopAction::RefinePostMeetingSummary { .. }
            | DesktopAction::LaunchExternalAgentReauth { .. }
            | DesktopAction::GetUsageTelemetry { .. }
            | DesktopAction::ReadSourceMediaChunk { .. }
            | DesktopAction::UpdateAudioTranscriptUnit { .. }
            | DesktopAction::ReapplyHotwordsRecent { .. }
            | DesktopAction::GetUserMemoryProfile {}
            | DesktopAction::SaveUserMemoryProfile { .. }
            | DesktopAction::GetBriefingSettings {}
            | DesktopAction::SaveBriefingSettings { .. }
            | DesktopAction::ListWorkBriefings { .. }
            | DesktopAction::GenerateWorkBriefing { .. }
            | DesktopAction::RefineWorkBriefing { .. }
            | DesktopAction::DismissWorkBriefing { .. }
            | DesktopAction::ExportKbMarkdownVault { .. }
            | DesktopAction::ImportKbMarkdownVault { .. }
            | DesktopAction::GetKbUndoState {}
            | DesktopAction::UndoKbAction {}
            | DesktopAction::RedoKbAction {}
            | DesktopAction::CleanupShortNoiseAudio {}
            | DesktopAction::GetPendingAudioAttributions {}
            | DesktopAction::ResolveAudioAttribution { .. }
            | DesktopAction::PickLocalFolder { .. }
            | DesktopAction::ChooseFolderForImport { .. }
            | DesktopAction::AnalyzeFolderForImport { .. }
            | DesktopAction::ExecuteFolderImportPlan { .. }
            | DesktopAction::GetUiPreferences {}
            | DesktopAction::SaveUiPreferences { .. }
            | DesktopAction::GetLocalMcpStatus {}
            | DesktopAction::SetLocalMcpEnabled { .. }
            | DesktopAction::KbGetNodeBacklinks { .. }
            | DesktopAction::KbLinkMention { .. }
            | DesktopAction::KbGetHealthReport {}
            | DesktopAction::ListWatchedFolders {}
            | DesktopAction::AddWatchedFolder { .. }
            | DesktopAction::RemoveWatchedFolder { .. }
            | DesktopAction::ScanWatchedFolder { .. }
            | DesktopAction::GetAudioLiveLevel {}
            | DesktopAction::RunMicSelfCheck { .. }
            | DesktopAction::AddVoiceBookmark { .. }
            | DesktopAction::ListVoiceBookmarks { .. }
            | DesktopAction::DeleteVoiceBookmark { .. }
            | DesktopAction::ReassignAudioProject { .. }
            | DesktopAction::KbGetDailyDigest { .. }
            | DesktopAction::KbListOpenCommitments { .. }
            | DesktopAction::KbCompleteCommitment { .. }
            | DesktopAction::KbEstimateWeaveCost { .. }
            | DesktopAction::KbGetWeaveStatus { .. }
            | DesktopAction::KbStartWeaveRun { .. }
            | DesktopAction::KbResumeWeaveRun { .. }
            | DesktopAction::KbPauseOrCancelWeaveRun { .. }
            | DesktopAction::KbListWorkstreams { .. }
            | DesktopAction::KbListWeaveInsights { .. }
            | DesktopAction::KbResolveWeaveInsight { .. } => Err(memoweave_desktop::error(
                "settings_not_ready",
                "资料设置服务尚未连接。",
            )),
            DesktopAction::GetStatus {} => Ok(DesktopView::Status {
                status: DesktopStatus {
                    mode: self.mode.clone(),
                    today: self.timeline.today().map_err(failure)?,
                    timezone: self.timeline.timezone(),
                    core_ready: true,
                    memory_ready: true,
                    global_stopped: false,
                    chat_ready: false,
                    detail: "可浏览已获准的工作记录。音源、手机与Agent尚未配置。".into(),
                    sources: [
                        ("microphone", "麦克风"),
                        ("screen", "窗口"),
                        ("phone", "手机"),
                    ]
                    .into_iter()
                    .map(|(id, label)| SourceStatus {
                        id: id.into(),
                        label: label.into(),
                        state: Readiness::NotReady,
                        detail: "尚未配置".into(),
                    })
                    .collect(),
                    initial_event: self.initial_event,
                },
            }),
            DesktopAction::TimelinePage { date, cursor } => {
                let page = self
                    .timeline
                    .page(date, cursor.as_deref())
                    .map_err(failure)?;
                let items = page
                    .items
                    .into_iter()
                    .map(|item| {
                        let occurred_at = match item.occurred {
                            OccurrenceTime::Known { at } => at,
                            OccurrenceTime::Interval { range } => range.start,
                            OccurrenceTime::Unknown { .. } => {
                                unreachable!("unknown-time records are not assigned to a day")
                            }
                        };
                        let title = match item.stage.as_str() {
                            "import_started" | "import_receipt_recovered" => {
                                let head = item.extent.split('\n').next().unwrap_or("").trim();
                                let clean = head.split('（').next().unwrap_or(head).trim();
                                if !clean.is_empty() {
                                    clean.to_owned()
                                } else {
                                    stage(&item.stage).into()
                                }
                            }
                            "mobile_memo" | "manual_note" | "decision" | "milestone"
                            | "meeting" | "todo" | "curated_digest" | "import_doc"
                            | "work_event" => {
                                let head = item.extent.split('\n').next().unwrap_or("").trim();
                                if !head.is_empty() {
                                    head.to_owned()
                                } else {
                                    stage(&item.stage).into()
                                }
                            }
                            _ => stage(&item.stage).into(),
                        };
                        TimelineItem {
                            id: item.id,
                            occurred_at,
                            title,
                            detail: item.extent,
                            source_label: match item.stage.as_str() {
                                "import_started" => "资料导入",
                                "import_receipt_recovered" => "资料接收回执",
                                "mobile_memo" => "手机同步",
                                "curated_digest" => "智能梳理",
                                "import_doc" => "导入资料",
                                "manual_note" | "decision" | "milestone" | "meeting" | "todo" => "知识库记录",
                                _ => "已关联工作来源",
                            }
                            .into(),
                            keyframe_path: None,
                            visual_summary: None,
                            visual_status: None,
                            visual_model: None,
                        }
                    })
                    .collect();
                Ok(DesktopView::Timeline {
                    date: page.date,
                    items,
                    next_cursor: page.next_cursor,
                    coverage: format!(
                        "覆盖未知 · {}条本页记录暂不可读 · {}条记录的发生时间未知",
                        page.unavailable_count, page.unknown_time_count
                    ),
                    snapshot_id: Some(page.snapshot_id),
                    snapshot_watermark: page.snapshot_watermark,
                })
            }
            DesktopAction::CalendarOverview { year, month } => {
                let snapshot = self
                    .timeline
                    .calendar_snapshot(*year, month.map(u32::from))
                    .map_err(failure)?;
                Ok(DesktopView::Calendar {
                    year: *year,
                    month: *month,
                    days: snapshot
                        .days
                        .into_iter()
                        .map(|d| CalendarDay {
                            date: d.date,
                            records: d.records,
                            coverage_known: d.coverage_known,
                        })
                        .collect(),
                    watermark: snapshot.watermark,
                })
            }
            DesktopAction::TimelineChanges { date, snapshot_id } => {
                let changes = self.timeline.changes(date, *snapshot_id).map_err(failure)?;
                Ok(DesktopView::TimelineDelta {
                    date: date.clone(),
                    snapshot_id: *snapshot_id,
                    new_count: changes.new_count,
                    unavailable_ids: changes.unavailable_ids,
                })
            }
            DesktopAction::LocateEvent { event_id } => {
                let (date, cursor) = self.timeline.locate(*event_id).map_err(failure)?;
                Ok(DesktopView::Located {
                    event_id: *event_id,
                    date,
                    cursor: Some(cursor),
                })
            }
            DesktopAction::ChatSend { .. }
            | DesktopAction::ChatSendWithInputs { .. }
            | DesktopAction::ChatSendWithHistory { .. }
            | DesktopAction::ChatRead { .. }
            | DesktopAction::ChatRequery { .. }
            | DesktopAction::ChatClose { .. }
            | DesktopAction::DecideCodexApproval { .. } => Err(memoweave_desktop::error(
                "chat_not_ready",
                "Agent尚未配置。",
            )),
            DesktopAction::EventDetail { .. } | DesktopAction::ReadSourceMedia { .. } => Err(
                memoweave_desktop::error("detail_not_ready", "事件详情服务尚未连接。"),
            ),
            DesktopAction::SearchProjects { .. }
            | DesktopAction::PreviewProjectReview { .. }
            | DesktopAction::ApplyProjectReview { .. }
            | DesktopAction::SearchSpeakerPeople { .. }
            | DesktopAction::CreateSpeakerPerson { .. }
            | DesktopAction::PreviewSpeakerReview { .. }
            | DesktopAction::ApplySpeakerReview { .. } => Err(memoweave_desktop::error(
                "feedback_not_ready",
                "项目纠正服务尚未连接。",
            )),
        }
    }
}
