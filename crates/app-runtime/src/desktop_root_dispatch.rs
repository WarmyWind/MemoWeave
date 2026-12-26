//! DesktopCore trait implementation and IPC action dispatch routing.
use super::*;

impl DesktopCore for DesktopRoot {
    fn native_notification_foreground(&self,callback:Arc<dyn Fn()+Send+Sync>){if let Some(reminders)=&self.reminders {reminders.set_foreground(callback);}}
    fn native_agent_state_changed(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.agent_state_changed.lock() {
            *slot = Some(callback.clone());
        }
        self.llm.set_oauth_change_handler(callback.clone());
        if self
            .agent_configuration
            .lock()
            .is_ok_and(|state| matches!(*state, "ready" | "failed"))
        {
            callback();
        }
    }
    fn native_control_state_changed(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.control_state_changed.lock() {
            *slot = Some(callback.clone());
        }
        self.phone_sync.set_state_changed(callback);
    }
    fn native_chat_stream_event(&self, callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>) {
        if let Ok(mut slot) = self.chat_stream_event.lock() {
            *slot = Some(callback.clone());
        }
        self.pi.set_stream_event(callback);
    }
    fn native_mobile_command(&self, callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>) {
        if let Ok(mut slot) = self.mobile_command.lock() {
            *slot = Some(callback);
        }
    }
    fn native_topics_changed(&self, callback: Arc<dyn Fn(&'static [&'static str]) + Send + Sync>) {
        if let Ok(mut slot) = self.topics_changed.lock() {
            *slot = Some(callback.clone());
        }
        self.audio.set_topics_callback(callback);
    }
    fn native_workspace_navigate(&self, callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>) {
        if let Ok(mut slot) = self.workspace_navigate.lock() {
            *slot = Some(callback);
        }
    }
    fn native_audio_level(&self, callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>) {
        if let Ok(mut slot) = self.audio_level.lock() {
            *slot = Some(callback.clone());
        }
        self.audio.set_level_callback(callback);
    }
    fn native_audio_activity(&self, callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>) {
        if let Ok(mut slot) = self.audio_activity.lock() {
            *slot = Some(callback.clone());
        }
        self.audio.set_activity_callback(callback);
    }
    fn native_kb_weave_progress(&self, callback: Arc<dyn Fn(serde_json::Value) + Send + Sync>) {
        self.kb_weave.set_progress_callback(callback);
    }
    fn native_shortcuts_changed(
        &self,
        callback: Arc<dyn Fn(SystemErgonomicsSettings) -> Vec<String> + Send + Sync>,
    ) {
        if let Ok(mut slot) = self.shortcuts_changed.lock() {
            *slot = Some(callback.clone());
        }
        let warnings = callback(self.ergonomics.settings());
        self.ergonomics.set_shortcut_warnings(warnings);
    }
    fn native_perception_paused(&self) -> bool {
        self.capture_admission.capture_paused()
            || self
                .perception
                .policy()
                .snooze_until_ms
                .is_some_and(|u| u > chrono::Utc::now().timestamp_millis())
    }
    fn native_window_work_active(&self) -> bool {
        !self.local_owners_quiescent() || self.phone_sync.listening()
    }
    fn native_window_close_behavior(&self) -> memoweave_desktop::WindowCloseBehavior {
        self.ergonomics.settings().close_behavior
    }
    fn native_set_window_close_behavior(
        &self,
        behavior: memoweave_desktop::WindowCloseBehavior,
    ) -> Result<(), UiError> {
        self.set_window_close_behavior_impl(behavior)
    }
    fn native_stop_before_exit(&self) -> Result<(), UiError> {
        self.restrict_local_before_exit();
        let expires = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            self.audio.restrict();
            self.screen.restrict();
            self.pi.request_global_stop();
            self.llm.request_global_stop();
            self.kb_weave.signal_stop_nonblocking();
            self.imports.request_global_stop();
            if self.local_owners_quiescent() && self.import_workers_stopped() && !self.phone_sync.listening() {
                return Ok(());
            }
            if std::time::Instant::now() >= expires {
                return Err(error("native_exit_pending", "本机工作仍在收尾，请再次核对或继续等待。"));
            }
            std::thread::sleep(Duration::from_millis(35));
        }
    }
    fn native_file_drop(&self,paths:&[PathBuf])->Result<(),UiError>{self.drops.stage(paths)}
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
        if self.startup_cleanup_pending()
            && (matches!(request.action, DesktopAction::StartPhoneSync { .. } | DesktopAction::ResumeGlobalWork { .. } | DesktopAction::ResumePausedCapture { .. })
                || !crate::desktop_global_control::allowed_while_stopped(&request.action))
        {
            return Err(error("startup_cleanup_pending", "本机资料仍在恢复，请在数据设置中核对待完成的清理。"));
        }
        match &request.action{
            DesktopAction::EmergencyStop{}=>return self.emergency_stop(),
            DesktopAction::GetGlobalControl{}=>return self.global_control_status(),
            DesktopAction::ResumeGlobalWork{expected_version}=>return self.resume_global_work(*expected_version),
            DesktopAction::GetCaptureControl{}=>return self.capture_control_status(),
            DesktopAction::PauseAllCapture{}=>return self.pause_all_capture(),
            DesktopAction::ResumePausedCapture{expected_version}=>return self.resume_paused_capture(*expected_version),
            _=>{}
        }
        if self.controls.blocked()&&!crate::desktop_global_control::allowed_while_stopped(&request.action){return Err(error("global_work_stopped","新工作已暂停。请先核对停止状态并恢复工作。"))}
        let _capture_command=if matches!(&request.action,
            DesktopAction::StartAudioInput{..}|DesktopAction::StartIsolatedVoiceInput{..}|DesktopAction::StopAudioInput{..}|DesktopAction::PauseAudioInput{..}|DesktopAction::ResumeAudioInput{..}|DesktopAction::SetProactiveAudio{..}|
            DesktopAction::StartScreenWindow{..}|DesktopAction::StopScreenCapture{}|DesktopAction::PauseScreenCapture{}|DesktopAction::ResumeScreenCapture{..}){
            let command=self.capture_commands.try_lock().map_err(|_|error("capture_control_busy","来源控制正在处理，请稍后核对。"))?;
            if self.capture_admission.capture_paused()&&matches!(&request.action,DesktopAction::StartAudioInput{..}|DesktopAction::StartIsolatedVoiceInput{..}|DesktopAction::ResumeAudioInput{..}|DesktopAction::SetProactiveAudio{enabled:true,..}|DesktopAction::StartScreenWindow{..}|DesktopAction::ResumeScreenCapture{..}){return Err(error("capture_paused","统一采集已暂停，请先核对并恢复采集。"))}
            Some(command)
        }else{None};
        match &request.action {
            DesktopAction::GetCapabilitySnapshot {} => return self.capability_snapshot(),
            DesktopAction::GetPhoneSyncSettings {} => return self.phone_sync.settings(),
            DesktopAction::StartPhoneSync { address } => return self.phone_sync.start(address),
            DesktopAction::StopPhoneSync {} => {
                self.phone_sync.stop_by_user();
                return self.phone_sync.settings();
            }
            DesktopAction::CreatePhonePairCode {} => return self.phone_sync.create_code(),
            DesktopAction::DecidePhonePairing { request, approved } => return self.phone_sync.decide(*request, *approved),
            DesktopAction::RevokePhonePairing { device, expected_generation } => return self.phone_sync.revoke(*device, *expected_generation),
            DesktopAction::GrantPhoneCapture { device, expected_generation, expected_policy, minutes, persistent } => return self.phone_sync.attach_capture(*device, *expected_generation, *expected_policy, *minutes, persistent.unwrap_or(false)),
            DesktopAction::PausePhoneCapture { device, expected_generation } => return self.phone_sync.pause_capture(*device, *expected_generation),
            DesktopAction::GetDataSettings { after } => return self.data_settings(after.as_ref()),
            DesktopAction::SetRetentionDays {
                audio_days,
                work_days,
                execution_days,
                diagnostic_days,
            } => {
                return self.set_retention_days(
                    *audio_days,
                    *work_days,
                    *execution_days,
                    *diagnostic_days,
                );
            }
            DesktopAction::PreviewDataDeletion { selection } => return self.preview_data_deletion(selection),
            DesktopAction::PreviewWorkRetention { work_days } => return self.preview_work_retention(*work_days),
            DesktopAction::PreviewManagedBackup { include_originals } => return self.preview_managed_backup(*include_originals),
            DesktopAction::ReviewManagedBackup { backup_id } => return self.review_managed_backup(*backup_id),
            DesktopAction::ApplyDataChange { token } => {
                let res = self.apply_data_change(*token);
                if res.is_ok() {
                    self.prune_deleted_keyframes();
                }
                return res;
            }
            DesktopAction::GetDataChange { token } => return self.data_change_status(*token),
            DesktopAction::RetryDataCleanup { token } => return self.retry_data_cleanup(*token),
            DesktopAction::DiscardDataPreview { token } => return self.discard_data_preview(*token),
            DesktopAction::CreateEncryptedBackup {
                output_path,
                recovery_key,
            } => {
                let backup = self.create_encrypted_backup_impl(output_path, recovery_key.as_deref())?;
                return Ok(DesktopView::EncryptedBackupCreated { backup });
            }
            DesktopAction::VerifyEncryptedBackup { path, recovery_key } => {
                let verification = self.verify_encrypted_backup_impl(path, recovery_key)?;
                return Ok(DesktopView::EncryptedBackupVerified { verification });
            }
            DesktopAction::RestoreEncryptedBackup {
                path,
                recovery_key,
                target_profile_dir,
            } => {
                let restore = self.restore_encrypted_backup_impl(
                    path,
                    recovery_key,
                    target_profile_dir.as_deref(),
                )?;
                return Ok(DesktopView::EncryptedBackupRestored { restore });
            }
            DesktopAction::GetDbHealth {} => {
                return Ok(DesktopView::DbHealth {
                    health: self.get_db_health_impl()?,
                });
            }
            DesktopAction::DismissRestoreNotice {} => {
                return Ok(DesktopView::RestoreNoticeDismissed {
                    dismissed: self.dismiss_restore_notice_impl()?,
                });
            }
            DesktopAction::RunDbMaintenance {} => {
                return Ok(DesktopView::DbMaintenanceCompleted {
                    result: self.run_db_maintenance_impl()?,
                });
            }
            DesktopAction::GetRemoteBackupConfig {} => {
                return Ok(DesktopView::RemoteBackupConfig {
                    config: self.get_remote_backup_config_impl()?,
                });
            }
            DesktopAction::SaveRemoteBackupConfig {
                enabled,
                provider_kind,
                endpoint_url,
                username,
                secret,
                clear_secret,
                path_prefix,
                region,
                bucket,
                backup_passphrase,
                clear_backup_passphrase,
                auto_interval_hours,
            } => {
                let config = self.save_remote_backup_config_impl(
                    *enabled,
                    provider_kind,
                    endpoint_url,
                    username.as_deref(),
                    secret.as_deref(),
                    *clear_secret,
                    path_prefix.as_deref(),
                    region.as_deref(),
                    bucket.as_deref(),
                    backup_passphrase.as_deref(),
                    *clear_backup_passphrase,
                    *auto_interval_hours,
                )?;
                return Ok(DesktopView::RemoteBackupConfig { config });
            }
            DesktopAction::TestRemoteBackupConnection {} => {
                return Ok(DesktopView::RemoteBackupConnectionTested {
                    result: self.test_remote_backup_connection_impl()?,
                });
            }
            DesktopAction::UploadEncryptedBackupRemote { recovery_key } => {
                let upload = self.upload_encrypted_backup_remote_impl(recovery_key.as_deref())?;
                return Ok(DesktopView::RemoteBackupUploaded { upload });
            }
            DesktopAction::ListRemoteBackups {} => {
                let items = self.list_remote_backups_impl()?;
                return Ok(DesktopView::RemoteBackupsListed { items });
            }
            DesktopAction::DownloadRemoteBackup {
                remote_path,
                output_path,
            } => {
                let (local_path, remote_path, bytes, sha256) =
                    self.download_remote_backup_impl(remote_path, output_path)?;
                return Ok(DesktopView::RemoteBackupDownloaded {
                    local_path,
                    remote_path,
                    bytes,
                    sha256,
                });
            }
            DesktopAction::GetRuntimeDistributionStatus {} => {
                return Ok(DesktopView::RuntimeDistributionStatus {
                    status: self.get_runtime_distribution_status_impl()?,
                });
            }
            DesktopAction::HydrateRuntimeComponent {
                component_id,
                archive_path,
                expected_sha256,
            } => {
                let install_dir = crate::runtime_distribution::default_install_dir();
                let pinned_sha =
                    crate::runtime_distribution::validate_production_component_local_hydrate(
                        &install_dir,
                        component_id,
                        expected_sha256,
                    )?;
                let component =
                    self.hydrate_runtime_component_impl(component_id, archive_path, &pinned_sha)?;
                return Ok(DesktopView::RuntimeComponentHydrated { component });
            }
            DesktopAction::DownloadAndHydrateRuntimeComponent {
                component_id,
                download_url,
                expected_sha256,
            } => {
                let install_dir = crate::runtime_distribution::default_install_dir();
                let approved_prefixes =
                    crate::download_mirrors::trusted_mirror_prefixes(&install_dir);
                let (validated_url, pinned_sha) =
                    crate::runtime_distribution::validate_production_component_download(
                        &install_dir,
                        component_id,
                        download_url,
                        expected_sha256,
                        &approved_prefixes,
                    )?;
                let component = self.download_and_hydrate_runtime_component_impl(
                    component_id,
                    &validated_url,
                    &pinned_sha,
                )?;
                return Ok(DesktopView::RuntimeComponentHydrated { component });
            }
            DesktopAction::GetRuntimeHydrationProgress {} => {
                return Ok(DesktopView::RuntimeHydrationProgress {
                    progress: self.get_runtime_hydration_progress_impl()?,
                });
            }
            DesktopAction::CancelRuntimeHydration {} => {
                return Ok(DesktopView::RuntimeHydrationProgress {
                    progress: self.cancel_runtime_hydration_impl()?,
                });
            }
            DesktopAction::CheckAppUpdate { feed_url } => {
                let result = match self.check_app_update_impl(feed_url.as_deref()) {
                    Ok(res) => {
                        self.sync_verified_update_from_check(&res);
                        res
                    }
                    Err(err) => {
                        if err.code == "invalid_update_signature" {
                            self.record_verified_update(None);
                        }
                        return Err(err);
                    }
                };
                return Ok(DesktopView::AppUpdateChecked { result });
            }
            DesktopAction::DownloadAndInstallUpdate {
                download_url,
                expected_sha256,
                launch_installer,
            } => {
                let launch = launch_installer.unwrap_or(false);
                let pinned = self.verified_update_candidate();
                crate::app_updater::validate_production_update_install(
                    pinned.as_ref(),
                    download_url,
                    expected_sha256,
                    launch,
                )?;
                return Ok(DesktopView::AppUpdateInstalled {
                    result: self.download_and_install_update_impl(
                        download_url,
                        expected_sha256,
                        launch,
                    )?,
                });
            }
            DesktopAction::GetDownloadMirrorStatus { probe_now } => {
                return Ok(DesktopView::DownloadMirrorStatus {
                    status: self.get_download_mirror_status_impl(probe_now.unwrap_or(false))?,
                });
            }
            DesktopAction::SaveDownloadMirrorConfig {
                mode,
                custom_prefix,
                probe_now,
            } => {
                return Ok(DesktopView::DownloadMirrorStatus {
                    status: self.save_download_mirror_config_impl(
                        mode,
                        custom_prefix.as_deref(),
                        probe_now.unwrap_or(false),
                    )?,
                });
            }
            DesktopAction::GetSystemErgonomics {} => return self.get_system_ergonomics_impl(),
            DesktopAction::SaveSystemErgonomics {
                launch_at_login,
                shortcuts_enabled,
                quick_search_shortcut,
                toggle_perception_shortcut,
                post_meeting_summary_enabled,
                close_behavior,
            } => {
                let resolved_close =
                    close_behavior.unwrap_or_else(|| self.ergonomics.settings().close_behavior);
                return self.save_system_ergonomics_impl(SystemErgonomicsSettings {
                    launch_at_login: *launch_at_login,
                    shortcuts_enabled: *shortcuts_enabled,
                    quick_search_shortcut: quick_search_shortcut.clone(),
                    toggle_perception_shortcut: toggle_perception_shortcut.clone(),
                    post_meeting_summary_enabled: *post_meeting_summary_enabled,
                    close_behavior: resolved_close,
                });
            }
            DesktopAction::ListPostMeetingSummaries {} => {
                return Ok(DesktopView::PostMeetingSummaries {
                    summaries: self.list_post_meeting_summaries_impl()?,
                });
            }
            DesktopAction::DismissPostMeetingSummary { id } => {
                let pending_count = self.dismiss_post_meeting_summary_impl(id)?;
                return Ok(DesktopView::PostMeetingSummaryDismissed {
                    id: id.trim().to_owned(),
                    pending_count,
                });
            }
            DesktopAction::MaterializePostMeetingSummary {
                id,
                create_graph_node,
            } => {
                return self.materialize_post_meeting_summary_impl(
                    id,
                    create_graph_node.unwrap_or(false),
                );
            }
            DesktopAction::RefinePostMeetingSummary { id } => {
                return self.refine_post_meeting_summary_impl(id);
            }
            DesktopAction::GetUserMemoryProfile {} => {
                return Ok(DesktopView::UserMemoryProfile {
                    profile: self.get_user_memory_profile_impl()?,
                });
            }
            DesktopAction::SaveUserMemoryProfile {
                enabled,
                display_role,
                reporting_style,
                focus_projects,
                domain_glossary,
                custom_preferences,
            } => {
                let profile = self.save_user_memory_profile_impl(UserMemoryProfile {
                    enabled: *enabled,
                    display_role: display_role.clone(),
                    reporting_style: reporting_style.clone(),
                    focus_projects: focus_projects.clone(),
                    domain_glossary: domain_glossary.clone(),
                    custom_preferences: custom_preferences.clone(),
                    updated_at_ms: 0,
                })?;
                return Ok(DesktopView::UserMemoryProfile { profile });
            }
            DesktopAction::GetBriefingSettings {} => {
                return Ok(DesktopView::BriefingSettings {
                    settings: self.get_briefing_settings_impl()?,
                });
            }
            DesktopAction::SaveBriefingSettings {
                daily_enabled,
                daily_hm,
                weekly_enabled,
                weekly_weekday,
                weekly_hm,
            } => {
                let settings = self.save_briefing_settings_impl(BriefingSettings {
                    daily_enabled: *daily_enabled,
                    daily_hm: daily_hm.clone(),
                    weekly_enabled: *weekly_enabled,
                    weekly_weekday: *weekly_weekday,
                    weekly_hm: weekly_hm.clone(),
                    updated_at_ms: 0,
                })?;
                return Ok(DesktopView::BriefingSettings { settings });
            }
            DesktopAction::ListWorkBriefings { include_dismissed } => {
                return Ok(DesktopView::WorkBriefings {
                    briefings: self.list_work_briefings_impl(include_dismissed.unwrap_or(false))?,
                });
            }
            DesktopAction::GenerateWorkBriefing { briefing_kind } => {
                let (briefing, created) = self.generate_work_briefing_impl(briefing_kind)?;
                return Ok(DesktopView::WorkBriefingGenerated { briefing, created });
            }
            DesktopAction::RefineWorkBriefing { id } => {
                return self.refine_work_briefing_impl(id);
            }
            DesktopAction::DismissWorkBriefing { id } => {
                let pending_count = self.dismiss_work_briefing_impl(id)?;
                return Ok(DesktopView::WorkBriefingDismissed {
                    id: id.trim().to_owned(),
                    pending_count,
                });
            }
            DesktopAction::ExportKbMarkdownVault {
                output_dir,
                include_archived,
            } => {
                return self.export_kb_markdown_vault_impl(
                    output_dir,
                    include_archived.unwrap_or(false),
                );
            }
            DesktopAction::ImportKbMarkdownVault { input_dir } => {
                return self.import_kb_markdown_vault_impl(input_dir);
            }
            DesktopAction::GetKbUndoState {} => {
                return Ok(DesktopView::KbUndoState {
                    state: self.get_kb_undo_state_impl()?,
                });
            }
            DesktopAction::UndoKbAction {} => {
                return self.undo_kb_action_impl();
            }
            DesktopAction::RedoKbAction {} => {
                return self.redo_kb_action_impl();
            }
            DesktopAction::GetOnboardingProgress {} => {
                return Ok(DesktopView::OnboardingProgress { progress: self.onboarding.as_ref()
                    .ok_or_else(|| error("onboarding_unavailable", "引导进度暂时无法读取，可先跳过。"))?.read()? });
            }
            DesktopAction::SaveOnboardingProgress { expected_revision, step, steps, dismissed } => {
                return Ok(DesktopView::OnboardingProgress { progress: self.onboarding.as_ref()
                    .ok_or_else(|| error("onboarding_unavailable", "引导进度暂时无法保存，可先跳过。"))?
                    .save(*expected_revision, *step, *steps, *dismissed)? });
            }
            DesktopAction::ChooseImportBatch { folder } => {
                return Ok(DesktopView::ImportBatchSelected {
                    selection: self.batch_staging.choose(*folder)?,
                });
            }
            DesktopAction::GetLlmProbeStatus {} => {
                let (settings, _, _) = self.llm.snapshot()?;
                return Ok(DesktopView::LlmProbeStatus {
                    configuration_revision: settings.revision,
                    result: self.llm.last_probe_for(settings.revision),
                });
            }
            DesktopAction::ListChatSessions {} => return self.list_chat_sessions(),
            DesktopAction::SaveChatSession { session } => return self.save_chat_session(session),
            DesktopAction::DeleteChatSession { session_id } => {
                return self.delete_chat_session(session_id);
            }
            DesktopAction::ConfirmPersonCandidate {
                name,
                identity,
                project_role,
                aliases,
                expected_policy,
            } => {
                return self.confirm_person_candidate(
                    name,
                    identity.as_deref(),
                    project_role.as_deref(),
                    aliases,
                    *expected_policy,
                );
            }
            DesktopAction::GetLlmSettings {} => {
                let (settings, runtime_ready, probing) = self.llm.snapshot()?;
                return Ok(DesktopView::LlmSettings {
                    settings,
                    runtime_ready,
                    probing,
                });
            }
            DesktopAction::GetExternalAgents {} => return self.discovery.view(),
            DesktopAction::GetAgentSelection {} => return self.agent_selection(),
            DesktopAction::SelectAgent {
                expected_revision,
                backend,
                candidate_sha256,
                reasoning,
                provider,
                model,
            } => {
                return self.select_agent(
                    *expected_revision,
                    backend,
                    candidate_sha256.as_deref(),
                    reasoning.as_deref(),
                    provider.as_deref(),
                    model.as_deref(),
                );
            }
            DesktopAction::ScanExternalAgents {} => return self.scan_external_agents(),
            DesktopAction::CancelExternalAgentScan {} => {
                return Ok(DesktopView::ExternalAgentScanCancellation {
                    requested: self.discovery.cancel(),
                });
            }
            DesktopAction::GetBuiltinAgentStatus {} => return self.pi.status(),
            DesktopAction::GetNativeDrops {}=>return Ok(DesktopView::NativeDrops{snapshot:self.drops.snapshot()?}),
            DesktopAction::DiscardNativeDrop{id}=>{self.drops.discard(*id)?;return Ok(DesktopView::NativeDrops{snapshot:self.drops.snapshot()?})},
            DesktopAction::ClaimBuiltinDrop{session,id}=>{
                let DesktopView::BuiltinSession{session:target}=self.pi.read(*session)? else{return Err(unavailable())};
                if target.busy{return Err(error("builtin_session_busy","请先停止当前回答，再确认拖入资料。"))}
                let selection=self.drops.take(*id)?;
                let result=self.pi.register_dropped_document(*session,selection);
                if result.is_err(){let _=self.imports.staging().discard(*id);}
                return result;
            }
            DesktopAction::ClaimChatDrop { id, expected_policy } => {
                let selection = self.drops.take(*id)?;
                let adoption = self.imports.adopt(selection.id, ImportUse::ThisQuestion, *expected_policy)?;
                return Ok(DesktopView::ImportAdopted { adoption });
            }
            DesktopAction::AttachDroppedFile { name, bytes_base64, expected_policy } => {
                use base64::Engine;
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(bytes_base64.trim())
                    .map_err(|_| error("import_read_failed", "无法读取拖入文件内容。"))?;
                let file = crate::native_import::SelectedImport::from_dropped_bytes(name, raw)?;
                let selection = self.imports.staging().stage(file)?;
                let adoption = self.imports.adopt(selection.id, ImportUse::ThisQuestion, *expected_policy)?;
                return Ok(DesktopView::ImportAdopted { adoption });
            }
            DesktopAction::AttachBuiltinDroppedFile { session, name, bytes_base64 } => {
                use base64::Engine;
                let DesktopView::BuiltinSession { session: target } = self.pi.read(*session)? else {
                    return Err(unavailable());
                };
                if target.busy {
                    return Err(error("builtin_session_busy", "请先停止当前回答，再确认拖入资料。"));
                }
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(bytes_base64.trim())
                    .map_err(|_| error("import_read_failed", "无法读取拖入文件内容。"))?;
                let file = crate::native_import::SelectedImport::from_dropped_bytes(name, raw)?;
                let selection = self.imports.staging().stage(file)?;
                let result = self.pi.register_dropped_document(*session, selection.clone());
                if result.is_err() {
                    let _ = self.imports.staging().discard(selection.id);
                }
                return result;
            }
            DesktopAction::OpenBuiltinSession {} => {
                self.ensure_agent_choice(true)?;
                return self.pi.open();
            }
            DesktopAction::GetBuiltinSession { session } => return self.pi.read(*session),
            DesktopAction::ChooseRelatedProcessing {session,ticket,decision}=>return self.pi.choose_processing(*session,*ticket,*decision),
            DesktopAction::ChooseBuiltinDocument { session } => return self.pi.choose_document(*session),
            DesktopAction::AdoptBuiltinDocument { session, id, expected_policy, expected_model_revision, allow_external } => return self.pi.adopt_document(*session,*id,*expected_policy,*expected_model_revision,*allow_external),
            DesktopAction::RemoveBuiltinDocument { session, id } => return self.pi.remove_document(*session,*id),
            DesktopAction::ListBuiltinWindows { session } => return self.pi.list_windows(*session),
            DesktopAction::SelectBuiltinWindow { session, selection, expected_revision, expected_model_revision, allow_external,allow_control } => return self.pi.select_window(*session,*selection,*expected_revision,*expected_model_revision,*allow_external,*allow_control),
            DesktopAction::WithdrawBuiltinWindow { session, expected_revision } => return self.pi.withdraw_window(*session,*expected_revision),
            DesktopAction::GetBuiltinMemoryConsent {} => return self.pi.memory_consent(),
            DesktopAction::GetImportMemorySettings {} => {
                return crate::import_memory_policy::view(&self.profile, &self.llm);
            }
            DesktopAction::SetImportMemorySettings {
                enabled,
                expected_policy,
                expected_model_revision,
            } => {
                return crate::import_memory_policy::set(
                    &self.profile,
                    &self.llm,
                    *enabled,
                    *expected_policy,
                    *expected_model_revision,
                );
            }
            DesktopAction::GetImportMemoryProgress { batch } => {
                return Ok(DesktopView::ImportMemoryProgress {
                    batch: *batch,
                    items: self.import_memory.snapshot(*batch)?,
                });
            }
            DesktopAction::RetryImportMemory { batch } => {
                self.import_memory.retry(*batch)?;
                return Ok(DesktopView::ImportMemoryProgress {
                    batch: *batch,
                    items: self.import_memory.snapshot(*batch)?,
                });
            }
            DesktopAction::SetBuiltinMemoryConsent {
                enabled,
                expected_policy,
                expected_model_revision,
            } => {
                return self.pi.set_memory_consent(
                    *enabled,
                    *expected_policy,
                    *expected_model_revision,
                );
            }
            DesktopAction::ChooseBuiltinVersions {
                session,
                ticket,
                snapshot_sha256,
                sources,
                compare_separately,
            } => {
                return self.pi.choose_versions(
                    *session,
                    *ticket,
                    snapshot_sha256,
                    sources,
                    *compare_separately,
                );
            }
            DesktopAction::SendBuiltinMessage { session, text } => {
                self.ensure_agent_choice(true)?;
                return self.pi.send(*session, text);
            }
            DesktopAction::SendScopedBuiltinMessage{session,text,event_refs}=>{
                self.ensure_agent_choice(true)?;
                return self.pi.send_scoped(*session,text,event_refs);
            }
            DesktopAction::SendBuiltinMethod { session, text, input } => {
                self.ensure_agent_choice(true)?;
                return self.pi.send_method(*session, text, input);
            }
            DesktopAction::GetBuiltinMethods { after } => return self.builtin_methods(*after),
            DesktopAction::GetPreparationExamples { after } => return self.preparation_examples(*after),
            DesktopAction::ExtractBuiltinMethod { input } => return self.extract_builtin_method(input),
            DesktopAction::RecordPreparationExample { event } => return self.record_preparation_example(*event),
            DesktopAction::RecordPreparationException { session, turn } => {
                return self.record_preparation_exception(*session, *turn);
            }
            DesktopAction::SaveBuiltinMethod { operation, expected, expected_policy, definition } => {
                return self.save_builtin_method(*operation, expected.clone(), *expected_policy, definition);
            }
            DesktopAction::ReviewBuiltinMethod { expected, expected_policy, review } => {
                return self.review_builtin_method(expected, *expected_policy, *review);
            }
            DesktopAction::RequeryBuiltinMessage{session,turn,expected_revision,scope}=>{
                self.ensure_agent_choice(true)?;
                return self.pi.requery(*session,*turn,*expected_revision,scope.clone());
            }
            DesktopAction::RetryBuiltinPreparation { session, expected } => {
                self.ensure_agent_choice(true)?;
                return self.pi.retry_preparation(*session, *expected);
            }
            DesktopAction::SetBuiltinSessionMode {
                session,
                expected_revision,
                mode,
            } => return self.pi.mode(*session, *expected_revision, mode),
            DesktopAction::CancelBuiltinSession { session, expected } => return self.pi.cancel(*session, *expected),
            DesktopAction::CloseBuiltinSession { session } => return self.pi.close(*session),
            DesktopAction::DecideBuiltinTool {
                session,
                ticket,
                approve,
            } => return self.pi.decide(*session, *ticket, *approve),
            DesktopAction::OpenBuiltinArtifact { session, artifact } => {
                return self.pi.open_artifact(*session, *artifact);
            }
            DesktopAction::SaveLlmSettings {
                expected_revision,
                choice,
                credential,
                secrets,
            } => {
                self.llm.save_with_secrets(
                    *expected_revision,
                    choice.clone(),
                    credential.clone(),
                    secrets.clone(),
                )?;
                self.pi.invalidate();
                self.pi.clear_model_unavailable_notice();
                let (settings, runtime_ready, probing) = self.llm.snapshot()?;
                return Ok(DesktopView::LlmSettings {
                    settings,
                    runtime_ready,
                    probing,
                });
            }
            DesktopAction::ProbeLlmConnection { expected_revision } => {
                let (result, elapsed_ms) = self.llm.probe(*expected_revision)?;
                return Ok(DesktopView::LlmConnectionProbe {
                    result,
                    elapsed_ms,
                    configuration_revision: *expected_revision,
                });
            }
            DesktopAction::CancelLlmProbe {} => {
                return Ok(DesktopView::LlmProbeCancellation {
                    requested: self.llm.cancel(),
                });
            }
            DesktopAction::ListPiProviders {} => {
                return Ok(DesktopView::PiProviders {
                    catalog: self.llm.list_providers()?,
                });
            }
            DesktopAction::DetectPiLocalAuth {} => {
                return Ok(DesktopView::PiLocalAuth {
                    auth: self.llm.detect_local_auth()?,
                });
            }
            DesktopAction::ImportPiCliAuth {} => {
                let result = self.llm.import_pi_cli_auth()?;
                self.pi.invalidate();
                self.pi.clear_model_unavailable_notice();
                return Ok(DesktopView::PiCliAuthImported { result });
            }
            DesktopAction::StartPiOauthLogin { provider, options } => {
                let status = self.llm.start_oauth_login(provider, options.clone())?;
                return Ok(DesktopView::PiOauthStatus { status });
            }
            DesktopAction::GetPiOauthStatus {} => {
                return Ok(DesktopView::PiOauthStatus {
                    status: self.llm.oauth_status(),
                });
            }
            DesktopAction::SubmitPiOauthInput { session_id, value } => {
                let status = self.llm.submit_oauth_input(session_id, &value.0)?;
                return Ok(DesktopView::PiOauthStatus { status });
            }
            DesktopAction::CancelPiOauthLogin { session_id } => {
                let status = self.llm.cancel_oauth_login(session_id.as_deref());
                return Ok(DesktopView::PiOauthStatus { status });
            }
            DesktopAction::LogoutPiProvider { provider } => {
                self.llm.logout_provider(provider)?;
                self.pi.invalidate();
                self.pi.clear_model_unavailable_notice();
                let (settings, runtime_ready, probing) = self.llm.snapshot()?;
                return Ok(DesktopView::LlmSettings {
                    settings,
                    runtime_ready,
                    probing,
                });
            }
            DesktopAction::OpenExternalUrl { url } => {
                return Ok(DesktopView::ExternalUrlOpened {
                    opened: crate::desktop_llm::open_external_url(url)?,
                });
            }
            DesktopAction::OpenLocalSourceFile { path, reveal_only } => {
                let outcome = crate::local_file_open::open_local_source_file(
                    &self.kb,
                    &self.modules.sources,
                    self.profile.directory(),
                    path,
                    reveal_only.unwrap_or(false),
                )?;
                return Ok(DesktopView::LocalSourceFileOpened {
                    opened: outcome.opened,
                    resolved_path: outcome.resolved_path,
                    from_archive: outcome.from_archive,
                    message: outcome.message,
                });
            }
            DesktopAction::GetPerceptionPolicy {} => {
                return Ok(DesktopView::PerceptionPolicy {
                    policy: self.perception.policy(),
                });
            }
            DesktopAction::SavePerceptionPolicy {
                expected_revision,
                policy,
            } => {
                let saved = self.perception.save_policy(*expected_revision, policy.clone())?;
                self.perception_watcher.wake();
                self.notify_control_state_changed();
                return Ok(DesktopView::PerceptionPolicy { policy: saved });
            }
            DesktopAction::GetPerceptionStatus {} => {
                return Ok(DesktopView::PerceptionStatus {
                    status: self.perception_watcher.status_snapshot(),
                });
            }
            DesktopAction::ListRunningWindows {} => {
                let policy = self.perception.policy();
                return Ok(DesktopView::RunningWindows {
                    windows: crate::perception_policy::list_running_windows(&policy),
                });
            }
            DesktopAction::GetWindowWatchPresets {} => {
                return Ok(DesktopView::WindowWatchPresets {
                    presets: crate::perception_policy::window_watch_presets(),
                });
            }
            DesktopAction::SnoozePerceptionToday {} => {
                let saved = self.perception.snooze_today()?;
                self.perception_watcher.wake();
                self.notify_control_state_changed();
                return Ok(DesktopView::PerceptionPolicy { policy: saved });
            }
            DesktopAction::ClearPerceptionSnooze {} => {
                let saved = self.perception.clear_snooze()?;
                self.perception_watcher.wake();
                self.notify_control_state_changed();
                return Ok(DesktopView::PerceptionPolicy { policy: saved });
            }
            DesktopAction::RunAutoArchiveNow {} => {
                if !self.profile.memory_allowed(Stage::Persist) {
                    return Err(error("memory_disabled", "请先开启本机工作记忆后再执行归档。"));
                }
                let days = self.perception.policy().auto_archive_after_days;
                let result = crate::perception_coalescer::run_auto_archive_at(
                    &self.kb,
                    days,
                    chrono::Utc::now().timestamp_millis(),
                )?;
                return Ok(DesktopView::AutoArchiveCompleted { result });
            }
            DesktopAction::ReadEventKeyframe { event_id } => {
                return Ok(DesktopView::EventKeyframe {
                    keyframe: self.read_event_keyframe_impl(*event_id)?,
                });
            }
            DesktopAction::AnalyzeEventImageNow { event_id } => {
                return Ok(DesktopView::EventImageAnalyzed {
                    result: self.analyze_event_image_now_impl(*event_id)?,
                });
            }
            DesktopAction::PreviewHotwordCorrection {
                text,
                hotwords,
                hotword_use_kb_names,
                hotword_fuzzy_pinyin,
            } => {
                let policy = self.perception.policy();
                let use_kb = hotword_use_kb_names.unwrap_or(policy.hotword_use_kb_names);
                let fuzzy = hotword_fuzzy_pinyin.unwrap_or(policy.hotword_fuzzy_pinyin);
                let kb_terms = if use_kb {
                    self.perception_coalescer.kb_hotword_terms()
                } else {
                    Vec::new()
                };
                let kb_term_count = kb_terms.len();
                let raw = hotwords.as_deref().unwrap_or(&policy.hotwords);
                let cfg = crate::hotword_corrector::build_config(raw, kb_terms, true, fuzzy);
                let res = crate::hotword_corrector::correct_hotwords(text, &cfg);
                return Ok(DesktopView::HotwordCorrectionPreview {
                    preview: memoweave_desktop::HotwordCorrectionPreview {
                        text: res.text,
                        replacements: res.replacements,
                        changed: res.changed,
                        kb_term_count,
                    },
                });
            }
            DesktopAction::ListHotwordSuggestions {} => {
                return Ok(DesktopView::HotwordSuggestions {
                    suggestions: self.list_hotword_suggestions_impl()?,
                });
            }
            DesktopAction::AcceptHotwordSuggestion { id } => {
                return self.accept_hotword_suggestion_impl(id);
            }
            DesktopAction::DismissHotwordSuggestion { id } => {
                return self.dismiss_hotword_suggestion_impl(id);
            }
            DesktopAction::ClaimAudioSpeaker {
                source_id,
                unit_index,
                speaker_cluster_id,
                person_name,
                person_id,
                enroll_voiceprint,
            } => {
                return self.claim_audio_speaker_impl(
                    source_id,
                    *unit_index,
                    speaker_cluster_id.as_deref(),
                    person_name,
                    person_id.as_deref(),
                    *enroll_voiceprint,
                );
            }
            DesktopAction::GetImportBatch { batch } => {
                return Ok(DesktopView::ImportBatchSelected {
                    selection: Some(self.batch_staging.preview(*batch)?),
                });
            }
            DesktopAction::DiscardImportBatch { batch } => {
                self.batch_staging.discard(*batch)?;
                return Ok(DesktopView::ImportBatchDiscarded { batch: *batch });
            }
            DesktopAction::AdoptImportBatch {
                batch,
                purpose,
                expected_policy,
            } => {
                let result = self.imports.adopt_batch(
                    &self.batch_staging,
                    *batch,
                    *purpose,
                    *expected_policy,
                )?;
                return Ok(DesktopView::ImportBatchProgress {
                    batch: self.imports.display_batch(result.id)?,
                });
            }
            DesktopAction::GetImportBatches {} => {
                let batches = self.imports.batches()?;
                return Ok(DesktopView::ImportBatches { batches });
            }
            DesktopAction::GetImportBatchProgress { batch } => {
                return Ok(DesktopView::ImportBatchProgress {
                    batch: self.imports.display_batch(*batch)?,
                });
            }
            DesktopAction::GetImportAnalysis { batch } => {
                return Ok(DesktopView::ImportAnalysis {
                    batch: *batch,
                    items: self.import_analysis.snapshot(*batch)?,
                });
            }
            DesktopAction::GetDocumentVersions { sources } => {
                return Ok(DesktopView::DocumentVersions {
                    snapshot: self.imports.document_versions(sources)?,
                });
            }
            DesktopAction::RetryImportAnalysis { batch } => {
                self.import_analysis.retry(*batch)?;
                return Ok(DesktopView::ImportAnalysis {
                    batch: *batch,
                    items: self.import_analysis.snapshot(*batch)?,
                });
            }
            DesktopAction::CancelImportBatch { batch } => {
                let batch = self.imports.cancel_batch(*batch)?;
                return Ok(DesktopView::ImportBatchProgress {
                    batch: self.imports.display_batch(batch.id)?,
                });
            }
            DesktopAction::RetryImportBatch { batch } => {
                let batch = self.imports.retry_batch(*batch)?;
                return Ok(DesktopView::ImportBatchProgress {
                    batch: self.imports.display_batch(batch.id)?,
                });
            }
            DesktopAction::RetryImportItem { batch, source } => {
                let updated = self.imports.retry_item(*batch, source.clone())?;
                self.notify_topics_changed(&["data"]);
                return Ok(DesktopView::ImportBatchProgress {
                    batch: self.imports.display_batch(updated.id)?,
                });
            }
            DesktopAction::GetMemoryGraph { event, after } => {
                return self.memory_graph(*event, *after);
            }
            DesktopAction::GetMemoryNeighborhood {
                event,
                after,
                node,
                hops,
            } => {
                return self.memory_neighborhood(*event, *after, node, *hops);
            }
            DesktopAction::ReadGraphNode { event, after, node, focus } => {
                return self.read_graph_node(*event, *after, node, focus.as_ref());
            }
            DesktopAction::ReadGraphEdge { event, after, focus, edge } => {
                return self.read_graph_edge(*event, *after, focus.as_ref(), edge);
            }
            DesktopAction::ReadGraphSourceMedia { handle } => {
                return self.read_graph_media(*handle);
            }
            DesktopAction::SearchProjects{name}=>{
                if !self.profile.memory_allowed(Stage::QueryDisplay){return Err(unavailable())}
                let options=self.modules.memory.find_entities(name.trim(),None).map_err(|_|unavailable())?.into_iter().filter(|e|e.entity.kind==memoweave_memory::EntityKind::Project).take(32).map(|e|memoweave_desktop::DetailPerson{id:e.entity.id,name:e.entity.name,status:"current".into()}).collect();
                return Ok(DesktopView::ProjectOptions{options});
            }
            DesktopAction::EventDetail { event_id } => {
                if let Some(mut detail) = self.kb_event_detail(*event_id)? {
                    self.attach_visual_to_detail(&mut detail);
                    return Ok(DesktopView::EventDetail {
                        detail: Box::new(detail),
                    });
                }
                if let Some(mut detail) = self.import_activities.detail(*event_id)? {
                    self.attach_visual_to_detail(&mut detail);
                    return Ok(DesktopView::EventDetail {
                        detail: Box::new(detail),
                    });
                }
                let mut detail = self.event_details.detail(*event_id)?;
                detail.review_available = true;
                self.attach_visual_to_detail(&mut detail);
                return Ok(DesktopView::EventDetail { detail: Box::new(detail) });
            }
            DesktopAction::ReadSourceMedia { handle } => return self.event_details.media(*handle),
            DesktopAction::PreviewProjectReview { event_id, version, project } => {
                return self.project_feedback.preview(*event_id, version, *project);
            }
            DesktopAction::ApplyProjectReview { token } => {
                return self.project_feedback.apply(*token);
            }
            DesktopAction::SearchSpeakerPeople { name } => return self.speaker_feedback.search(name),
            DesktopAction::CreateSpeakerPerson { context, record_id, version, segment_key, name } => {
                return self.speaker_feedback.create_person(*context, *record_id, version, segment_key, name, request.request_id);
            }
            DesktopAction::PreviewSpeakerReview { context, record_id, version, segment_key, person } => {
                return self.speaker_feedback.preview(*context, *record_id, version, segment_key, *person);
            }
            DesktopAction::ApplySpeakerReview { token } => return self.speaker_feedback.apply(*token),
            DesktopAction::PreviewVoiceEnrollment { context, record_id, version, segment_key } => {
                return self.speaker_voice.preview(*context, *record_id, version, segment_key);
            }
            DesktopAction::ApplyVoiceEnrollment { token, authorized_single_speaker } => {
                return self.speaker_voice.apply(*token, *authorized_single_speaker);
            }
            DesktopAction::SuggestVoicePerson { context, record_id, version, segment_key, single_speaker_reviewed } => {
                return self.speaker_voice.suggest(*context, *record_id, version, segment_key, *single_speaker_reviewed);
            }
            DesktopAction::GetVoiceProfiles { after } => return self.speaker_voice.profiles(*after),
            DesktopAction::RevokeVoiceProfile { expected_revision } => return self.speaker_voice.revoke(expected_revision),
            DesktopAction::GetNotifications {} => return self.notification_snapshot(),
            DesktopAction::GetSystemReminders {list}=>return self.reminders.as_ref().ok_or_else(unavailable)?.snapshot(*list),
            DesktopAction::TakeSystemNotificationActivation {}=>return self.reminders.as_ref().ok_or_else(unavailable)?.take_activation(),
            DesktopAction::SetSystemReminders {enabled,expected_revision}=>return self.reminders.as_ref().ok_or_else(unavailable)?.set(*expected_revision,*enabled),
            DesktopAction::ProbeSystemNotifications {}=>return self.reminders.as_ref().ok_or_else(unavailable)?.probe(),
            DesktopAction::DismissSystemReminder {token}=>return self.reminders.as_ref().ok_or_else(unavailable)?.dismiss(*token),
            DesktopAction::OpenSystemReminder {token}=>{
                let target=self.reminders.as_ref().ok_or_else(unavailable)?.target(*token)?;
                let view=self.work_task(target.entity_id)?;
                if !matches!(&view,DesktopView::WorkTask {task} if task.revision==target){return Err(error("reminder_target_unavailable","这条提醒指向的记录已变化，请从当前待办核对。"))}
                return Ok(view);
            }
            DesktopAction::GetWorkTask {id}=>return self.work_task(*id),
            DesktopAction::AcknowledgeNotification { id, dismiss } => {
                return self.acknowledge_notification(*id, *dismiss);
            }
            DesktopAction::ListWorkObservations { after } => return self.list_observations(*after),
            DesktopAction::ReadWorkObservation { episode } => {
                return self.read_observation(*episode);
            }
            DesktopAction::ReadObservationSources { episode } => {
                let detail = self.event_details.context_detail(DetailContext::Observation, *episode)?;
                return Ok(DesktopView::EventDetail { detail: Box::new(detail) });
            }
            DesktopAction::ListScreenWindows {} => return self.screen.list(),
            DesktopAction::GetScreenCaptureStatus {} => return self.screen.status(),
            DesktopAction::StartScreenWindow {
                selection,
                expected_policy,
            } => return self.screen.start(*selection, *expected_policy),
            DesktopAction::StopScreenCapture {} => return self.screen.stop(),
            DesktopAction::PauseScreenCapture {} => return self.screen.pause(),
            DesktopAction::ResumeScreenCapture {expected_policy} => return self.screen.resume(*expected_policy),
            DesktopAction::ListAudioInputs {} => return self.audio.list(),
            DesktopAction::GetAudioCaptureStatus {} => return self.audio.status(),
            DesktopAction::StartAudioInput {
                selection,
                expected_policy,
            } => return self.audio.start(*selection, *expected_policy, false),
            DesktopAction::StartIsolatedVoiceInput {
                selection,
                expected_policy,
            } => return self.audio.start(*selection, *expected_policy, true),
            DesktopAction::StopAudioInput { input } => return self.audio.stop(*input),
            DesktopAction::PauseAudioInput{input}=>return self.audio.pause(*input),
            DesktopAction::ResumeAudioInput{input,expected_policy}=>return self.audio.resume(*input,*expected_policy),
            DesktopAction::SetProactiveAudio {
                enabled,
                preferred_label,
                expected_policy,
            } => {
                let view = self.audio.set_proactive_audio(
                    *enabled,
                    preferred_label.clone(),
                    *expected_policy,
                )?;
                self.perception_watcher.wake();
                self.notify_control_state_changed();
                return Ok(view);
            }
            DesktopAction::GetWorkQueue {
                task_after,
                candidate_after,
            } => return self.work_queue(*task_after, *candidate_after),
            DesktopAction::ListWorkReports { after } => return self.work_reports(*after),
            DesktopAction::ListPeople { event, after, query } => return self.list_people(*event, *after, query),
            DesktopAction::RunWorkspaceCommand { text, event } => {
                return self.run_workspace_command(request.request_id, text, *event);
            }
            DesktopAction::ReadWorkReport { report } => return self.work_report(*report),
            DesktopAction::CreatePreviousMonthReport { expected_policy } => {
                return self.create_work_report(request.request_id, *expected_policy);
            }
            DesktopAction::CreateScopedWorkReport { start, end, project, expected_policy } => {
                return self.create_scoped_work_report(request.request_id, *expected_policy, start, end, *project);
            }
            DesktopAction::RefreshReportBasis { report, expected_policy } => {
                return self.refresh_work_report(request.request_id, *report, *expected_policy);
            }
            DesktopAction::ApplyReportBasis { body, basis, expected_policy } => {
                return self.apply_work_report_basis(request.request_id, body, basis, *expected_policy);
            }
            DesktopAction::EditReportText { body, block, text, expected_policy } => {
                return self.edit_report_text(request.request_id, body, *block, text, *expected_policy);
            }
            DesktopAction::ExportWorkReport { body, format, expected_policy } => {
                return self.export_work_report(body, *format, *expected_policy);
            }
            DesktopAction::DeleteWorkReport { report } => {
                return self.delete_work_report(*report);
            }
            DesktopAction::ArchiveWorkReport { report, archived } => {
                return self.archive_work_report(*report, *archived);
            }
            DesktopAction::KbListGraph { query } => {
                return Ok(DesktopView::KbGraph {
                    snapshot: self.kb_list_graph_impl(query)?,
                });
            }
            DesktopAction::KbCreateNode { input } => {
                return Ok(DesktopView::KbNodeSaved {
                    node: self.kb_create_node_impl(input)?,
                });
            }
            DesktopAction::KbUpdateNode { input } => {
                return Ok(DesktopView::KbNodeSaved {
                    node: self.kb_update_node_impl(input)?,
                });
            }
            DesktopAction::KbDeleteNode { node_id } => {
                return Ok(DesktopView::KbNodeDeleted {
                    result: self.kb_delete_node_impl(node_id)?,
                });
            }
            DesktopAction::KbRestoreNode { restore_token } => {
                return Ok(DesktopView::KbNodeSaved {
                    node: self.kb_restore_node_impl(restore_token)?,
                });
            }
            DesktopAction::KbCreateEdge { input } => {
                return Ok(DesktopView::KbEdgeSaved {
                    edge: self.kb_create_edge_impl(input)?,
                });
            }
            DesktopAction::KbUpdateEdge { input } => {
                return Ok(DesktopView::KbEdgeSaved {
                    edge: self.kb_update_edge_impl(input)?,
                });
            }
            DesktopAction::KbDeleteEdge { edge_id } => {
                return Ok(DesktopView::KbEdgeDeleted {
                    edge_id: self.kb_delete_edge_impl(edge_id)?,
                });
            }
            DesktopAction::KbMergeNodes { keep_id, merge_ids } => {
                return Ok(DesktopView::KbNodesMerged {
                    result: self.kb_merge_nodes_impl(keep_id, merge_ids)?,
                });
            }
            DesktopAction::KbBatchDeleteNodes { ids } => {
                return self.kb_batch_delete_nodes_impl(ids);
            }
            DesktopAction::KbBatchGroupProject {
                node_ids,
                project_id,
                new_project_title,
            } => {
                return self.kb_batch_group_project_impl(
                    node_ids,
                    project_id.as_deref(),
                    new_project_title.as_deref(),
                );
            }
            DesktopAction::KbReorganizeSelection {
                node_ids,
                mode,
                target_kind,
                target_project_id,
                new_project_title,
            } => {
                return self.kb_reorganize_selection_impl(
                    node_ids,
                    mode,
                    target_kind.as_deref(),
                    target_project_id.as_deref(),
                    new_project_title.as_deref(),
                );
            }
            DesktopAction::KbBuildNodesChatContext { node_ids } => {
                return self.kb_build_nodes_chat_context_impl(node_ids);
            }
            DesktopAction::KbQueryTimeline { query } => {
                return Ok(DesktopView::KbTimeline {
                    snapshot: self.kb_query_timeline_impl(query)?,
                });
            }
            DesktopAction::KbCreateTimelineEntry { input } => {
                return Ok(DesktopView::KbTimelineEntrySaved {
                    entry: self.kb_create_timeline_entry_impl(input)?,
                });
            }
            DesktopAction::KbUpdateTimelineEntry { input } => {
                return Ok(DesktopView::KbTimelineEntrySaved {
                    entry: self.kb_update_timeline_entry_impl(input)?,
                });
            }
            DesktopAction::KbDeleteTimelineEntry { entry_id } => {
                return Ok(DesktopView::KbTimelineEntryDeleted {
                    result: self.kb_delete_timeline_entry_impl(*entry_id)?,
                });
            }
            DesktopAction::KbRestoreTimelineEntry { restore_token } => {
                return Ok(DesktopView::KbTimelineEntrySaved {
                    entry: self.kb_restore_timeline_entry_impl(restore_token)?,
                });
            }
            DesktopAction::KbSmartCurateGraph {} => {
                return Ok(DesktopView::KbGraphCurated {
                    result: self.kb_smart_curate_graph_impl()?,
                });
            }
            DesktopAction::KbSmartCurateTimeline { date } => {
                return Ok(DesktopView::KbTimelineCurated {
                    result: self.kb_smart_curate_timeline_impl(date.as_deref())?,
                });
            }
            DesktopAction::KbArchiveItems {
                targets,
                archive_bucket,
                archive_reason,
            } => {
                return Ok(DesktopView::KbArchiveUpdated {
                    result: self.kb_archive_items_impl(
                        targets,
                        archive_bucket.as_deref(),
                        archive_reason.as_deref(),
                    )?,
                });
            }
            DesktopAction::KbUnarchiveItems { targets } => {
                return Ok(DesktopView::KbArchiveUpdated {
                    result: self.kb_unarchive_items_impl(targets)?,
                });
            }
            DesktopAction::KbSuggestSmartArchive {} => {
                return Ok(DesktopView::KbArchiveSuggestions {
                    suggestions: self.kb_suggest_smart_archive_impl()?,
                });
            }
            DesktopAction::KbApplySmartArchive {
                targets,
                archive_bucket,
                archive_reason,
            } => {
                return Ok(DesktopView::KbArchiveUpdated {
                    result: self.kb_apply_smart_archive_impl(
                        targets,
                        archive_bucket.as_deref(),
                        archive_reason.as_deref(),
                    )?,
                });
            }
            DesktopAction::KbExportKnowledge {
                scope,
                format,
                archive_mode,
                project_id,
                target_path,
            } => {
                return Ok(DesktopView::KbExported {
                    result: self.kb_export_knowledge_impl(
                        scope,
                        format,
                        *archive_mode,
                        project_id.as_deref(),
                        target_path.as_deref(),
                    )?,
                });
            }
            DesktopAction::ListKbGroomProposals { include_resolved } => {
                return Ok(DesktopView::KbGroomProposals {
                    snapshot: self.list_kb_groom_proposals_impl(*include_resolved)?,
                });
            }
            DesktopAction::RunKbGrooming { deep, force } => {
                return Ok(DesktopView::KbGroomRunResult {
                    result: self.run_kb_grooming_impl(*deep, *force)?,
                });
            }
            DesktopAction::ResolveKbGroomProposal { proposal_id, action } => {
                let (proposal, pending_count) =
                    self.resolve_kb_groom_proposal_impl(proposal_id, action)?;
                return Ok(DesktopView::KbGroomProposalResolved {
                    proposal,
                    pending_count,
                });
            }
            DesktopAction::PreviewTaskCandidate {
                candidate,
                decision,
            } => return self.preview_task_candidate(*candidate, decision.clone()),
            DesktopAction::ApplyTaskCandidate { token } => {
                return self.apply_task_candidate(*token);
            }
            DesktopAction::SetWorkTaskDeadline {
                task,
                date,
                time,
                expected_policy,
            } => {
                return self.set_work_task_deadline(
                    request.request_id,
                    task,
                    date,
                    time.as_deref(),
                    *expected_policy,
                );
            }
            DesktopAction::ControlWorkTask {
                task,
                control,
                expected_policy,
            } => {
                return self.control_work_task(request.request_id, task, control, *expected_policy);
            }
            DesktopAction::ChooseImportFile {} => {
                return Ok(DesktopView::ImportFileSelected {
                    selection: self.imports.staging().choose()?,
                });
            }
            DesktopAction::DiscardImportFile { id } => {
                self.imports.staging().discard(*id)?;
                return Ok(DesktopView::ImportFileDiscarded { id: *id });
            }
            DesktopAction::GetImportStatus {} => {
                return Ok(DesktopView::ImportStatus {
                    parser_ready: self.imports.ready(),
                    temporary_ready: self.imports.ready(),
                    image_text_state: self.imports.image_text_state()?,
                    speech_state: self.imports.speech.state()?,
                });
            }
            DesktopAction::AdoptImportFile {
                id,
                purpose,
                expected_policy,
            } => {
                use memoweave_notifications::{Action, Category, State, Title};
                let was_memory_enabled = self.profile.memory_allowed(Stage::Persist);
                self.notify(
                    *id,
                    Category::Import,
                    Title::ImportProcessing,
                    State::Running,
                    Some(Action::OpenImports),
                );
                let result = self.imports.adopt(*id, *purpose, *expected_policy);
                self.notify(
                    *id,
                    Category::Import,
                    Title::ImportProcessing,
                    match &result {
                        Ok(v)
                            if memoweave_ingestion::has_warning_gaps(
                                v.units,
                                v.gaps,
                                &v.gap_reasons,
                            ) =>
                        {
                            State::PartialFailure
                        }
                        Ok(_) => State::Completed,
                        Err(_) if self.notice_stopping(*id) => State::Cancelled,
                        Err(_)
                            if was_memory_enabled
                                && !self.profile.memory_allowed(Stage::Persist) =>
                        {
                            State::Cancelled
                        }
                        Err(_) => State::Failed,
                    },
                    Some(Action::OpenImports),
                );
                return result.map(|adoption| DesktopView::ImportAdopted { adoption });
            }
            DesktopAction::CancelImportFile { id } => {
                self.imports.cancel(*id)?;
                self.stop_notice(*id, true);
                return Ok(DesktopView::ImportCancelled { id: *id });
            }
            DesktopAction::CloseTemporaryImport { id } => {
                return Ok(DesktopView::TemporaryImportClosed {
                    id: *id,
                    cleanup_pending: !self.imports.close_temporary(*id)?,
                });
            }
            DesktopAction::GetMemorySettings {} => return self.memory_settings(),
            DesktopAction::GetOwnerProfile {} => return self.owner_profile(),
            DesktopAction::GetWorkUnderstandingStatus {} => return self.work.status(),
            DesktopAction::GetSemanticStatus {} => return self.semantic.status(),
            DesktopAction::QuickSearch { query, limit } => {
                return self.quick_search(query, limit.unwrap_or(15));
            }
            DesktopAction::RebuildSemanticIndex { expected_policy } => {
                return self.semantic.rebuild(request.request_id, *expected_policy);
            }
            DesktopAction::CancelSemanticRebuild {} => {
                return Ok(DesktopView::SemanticRebuildCancelled {
                    cleanup_pending: self.semantic.cancel()?,
                });
            }
            DesktopAction::CancelImportedWork {
                source,
                expected_revision,
            }
            | DesktopAction::CancelWorkSourceAnalysis {
                source,
                expected_revision,
            } => {
                let cleanup_pending = self.work.cancel(source, expected_revision)?;
                self.stop_notice(
                    self.work_notice_id(source, expected_revision),
                    cleanup_pending,
                );
                return Ok(DesktopView::WorkCancelled { cleanup_pending });
            }
            DesktopAction::ProcessImportedWork {
                source,
                expected_revision,
                expected_policy,
            }
            | DesktopAction::ProcessWorkSource {
                source,
                expected_revision,
                expected_policy,
            } => {
                use memoweave_notifications::{Action, Category, State, Title};
                let notice_id = self.work_notice_id(source, expected_revision);
                let was_memory_enabled = self.profile.memory_allowed(Stage::Persist);
                self.notify(
                    notice_id,
                    Category::Memory,
                    Title::AnalyzingImports,
                    State::Running,
                    Some(Action::OpenTasks),
                );
                let result = self.work.process(
                    request.request_id,
                    source,
                    expected_revision,
                    *expected_policy,
                );
                self.notify(
                    notice_id,
                    Category::Memory,
                    Title::AnalyzingImports,
                    match &result {
                        Ok(DesktopView::WorkProcessed { receipt, .. }) if !receipt.complete => {
                            State::PartialFailure
                        }
                        Ok(_) => State::Completed,
                        Err(_)
                            if self.notice_stopping(notice_id)
                                || (was_memory_enabled
                                    && !self.profile.memory_allowed(Stage::Persist)) =>
                        {
                            State::Cancelled
                        }
                        Err(_) => State::Failed,
                    },
                    Some(if result.is_err() {
                        Action::OpenSettings
                    } else {
                        Action::OpenTasks
                    }),
                );
                return result;
            }
            DesktopAction::SetOwnerProfile {
                display_name,
                expected_revision,
                expected_policy,
            } => {
                return self.set_owner_profile(
                    display_name,
                    expected_revision.as_ref(),
                    *expected_policy,
                );
            }
            DesktopAction::GetAgentSettings {} => return self.agent_settings(),
            DesktopAction::SetAgentBackground {
                enabled,
                expected_policy,
            } => return self.set_agent_background(*enabled, *expected_policy),
            DesktopAction::SetAgentSettings {
                enabled,
                expected_policy,
            } => return self.set_agent_settings(*enabled, *expected_policy),
            DesktopAction::UpdateAgentBudget {
                harness_id,
                limit_tokens,
                unlimited,
                reset_period,
            } => {
                return self.update_agent_budget(
                    harness_id.as_deref(),
                    *limit_tokens,
                    *unlimited,
                    reset_period.as_deref(),
                );
            }
            DesktopAction::ResetAgentBudget { harness_id } => {
                return self.reset_agent_budget(harness_id.as_deref());
            }
            DesktopAction::ChatSend { text, event_refs } => {
                self.ensure_agent_choice(false)?;
                return self
                    .chat_service_for_send()?
                    .send(request.request_id, text, event_refs);
            }
            DesktopAction::ChatSendWithInputs {
                text,
                event_refs,
                input_ids,
            } => {
                self.ensure_agent_choice(false)?;
                return self.chat_service_for_send()?.send_with_inputs(
                    request.request_id,
                    text,
                    event_refs,
                    input_ids,
                );
            }
            DesktopAction::ChatSendWithHistory {
                text,
                event_refs,
                input_ids,
                history,
                session_id,
            } => {
                self.ensure_agent_choice(false)?;
                return self
                    .chat_service_for_send()?
                    .send_with_inputs_history_and_session(
                        request.request_id,
                        text,
                        event_refs,
                        input_ids,
                        history,
                        session_id.as_deref(),
                    );
            }
            DesktopAction::ChatRead { id } => return self.chat_service()?.read(*id),
            DesktopAction::ChatClose { id } => return self.chat_service()?.close(*id),
            DesktopAction::ChatRequery {
                id,
                expected_revision,
                project,
            } => {
                self.ensure_agent_choice(false)?;
                return self
                    .chat_service_for_send()?
                    .requery(*id, *expected_revision, *project);
            }
            DesktopAction::SetCodexExecutionMode { mode } => {
                return self.set_codex_execution_mode(*mode);
            }
            DesktopAction::ChooseCodexWorkspace {} => {
                return self.choose_codex_workspace();
            }
            DesktopAction::ClearCodexWorkspace {} => {
                return self.clear_codex_workspace();
            }
            DesktopAction::DecideCodexApproval {
                id,
                request_id,
                approve,
            } => {
                self.ensure_agent_choice(false)?;
                return self
                    .chat_service()?
                    .decide_approval(*id, request_id, *approve);
            }
            DesktopAction::SetMemorySettings {
                enabled,
                expected_policy,
            } => return self.set_memory_settings(*enabled, *expected_policy),
            DesktopAction::LaunchExternalAgentReauth { agent_id } => {
                return self.launch_external_agent_reauth(agent_id);
            }
            DesktopAction::GetUsageTelemetry { days } => {
                return Ok(DesktopView::UsageTelemetry {
                    summary: self.kb.query_usage_telemetry(*days, None)?,
                });
            }
            DesktopAction::ReadSourceMediaChunk {
                handle,
                offset_bytes,
                max_bytes,
            } => {
                return self.read_source_media_chunk_impl(handle, *offset_bytes, *max_bytes);
            }
            DesktopAction::UpdateAudioTranscriptUnit {
                source_id,
                unit_index,
                text,
            } => {
                return self.update_audio_transcript_unit_impl(source_id, *unit_index, text);
            }
            DesktopAction::ReapplyHotwordsRecent { days } => {
                return self.reapply_hotwords_recent_impl(*days);
            }
            DesktopAction::CleanupShortNoiseAudio {} => {
                let (removed_count, scanned_count) =
                    crate::audio_project_filing::cleanup_short_noise_audio(
                        &self.kb,
                        &self.modules.sources,
                    )?;
                return Ok(DesktopView::ShortNoiseAudioCleaned {
                    removed_count,
                    scanned_count,
                });
            }
            DesktopAction::GetPendingAudioAttributions {} => {
                let items = crate::audio_project_filing::list_pending_attributions(&self.kb)?;
                let pending_count = items.len() as u32;
                return Ok(DesktopView::PendingAudioAttributions {
                    items,
                    pending_count,
                });
            }
            DesktopAction::ResolveAudioAttribution {
                attribution_id,
                decision,
                project_id,
                new_project_title,
            } => {
                let result = crate::audio_project_filing::resolve_attribution(
                    &self.kb,
                    attribution_id,
                    decision,
                    project_id.as_deref(),
                    new_project_title.as_deref(),
                )?;
                return Ok(DesktopView::AudioAttributionResolved { result });
            }
            DesktopAction::PickLocalFolder { title } => {
                let prompt = title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("选择要智能整理的资料文件夹");
                let chosen = crate::native_batch::choose_local_directory(prompt)?;
                return Ok(DesktopView::LocalFolderPicked {
                    path: chosen.map(|p| crate::kb_scoped_export::clean_display_path(&p)),
                });
            }
            DesktopAction::ChooseFolderForImport {
                large_file_threshold_mb,
            } => {
                let Some(chosen) =
                    crate::native_batch::choose_local_directory("选择要智能整理的资料文件夹")?
                else {
                    return Ok(DesktopView::FolderImportPicked { plan: None });
                };
                let stored = crate::folder_organizer::analyze_folder_readonly(
                    &chosen,
                    *large_file_threshold_mb,
                )?;
                let plan = stored.plan.clone();
                crate::folder_organizer::persist_folder_plan(&self.kb, &stored);
                self.folder_organizer.insert(stored);
                return Ok(DesktopView::FolderImportPicked {
                    plan: Some(Box::new(plan)),
                });
            }
            DesktopAction::AnalyzeFolderForImport {
                path,
                large_file_threshold_mb,
            } => {
                let stored = crate::folder_organizer::analyze_folder_readonly(
                    Path::new(path),
                    *large_file_threshold_mb,
                )?;
                let plan = stored.plan.clone();
                crate::folder_organizer::persist_folder_plan(&self.kb, &stored);
                self.folder_organizer.insert(stored);
                return Ok(DesktopView::FolderImportPlan {
                    plan: Box::new(plan),
                });
            }
            DesktopAction::ExecuteFolderImportPlan {
                plan_id,
                answers,
                group_overrides,
                session_id,
            } => {
                let result = crate::folder_organizer::execute_folder_plan(
                    &self.folder_organizer,
                    &self.profile,
                    &self.kb,
                    &self.batch_staging,
                    &self.imports,
                    plan_id,
                    answers,
                    group_overrides.as_deref(),
                    session_id.as_deref(),
                )?;
                return Ok(DesktopView::FolderImportExecuted {
                    result: Box::new(result),
                });
            }
            DesktopAction::GetUiPreferences {} => {
                return Ok(self.get_ui_preferences_impl());
            }
            DesktopAction::SaveUiPreferences { preferences } => {
                let (_, current) = self.save_ui_preferences_impl(preferences.clone())?;
                return Ok(DesktopView::UiPreferences {
                    preferences: current,
                });
            }
            DesktopAction::GetLocalMcpStatus {} => {
                return Ok(self.get_local_mcp_status_impl());
            }
            DesktopAction::SetLocalMcpEnabled { enabled } => {
                return self.set_local_mcp_enabled_impl(*enabled);
            }
            DesktopAction::KbGetNodeBacklinks { node_id } => {
                return self.kb_get_node_backlinks_impl(node_id);
            }
            DesktopAction::KbLinkMention {
                node_id,
                target_kind,
                target_id,
                relation,
            } => {
                return self.kb_link_mention_impl(
                    node_id,
                    target_kind,
                    target_id,
                    relation.as_deref(),
                );
            }
            DesktopAction::KbGetHealthReport {} => {
                return self.kb_get_health_report_impl();
            }
            DesktopAction::ListWatchedFolders {} => {
                return self.list_watched_folders_impl();
            }
            DesktopAction::AddWatchedFolder {
                path,
                auto_parse_new,
                large_file_threshold_mb,
            } => {
                return self.add_watched_folder_impl(
                    path,
                    *auto_parse_new,
                    *large_file_threshold_mb,
                );
            }
            DesktopAction::RemoveWatchedFolder { id } => {
                return self.remove_watched_folder_impl(id);
            }
            DesktopAction::ScanWatchedFolder { id } => {
                return self.scan_watched_folder_impl(id.as_deref());
            }
            DesktopAction::GetAudioLiveLevel {} => {
                return Ok(DesktopView::AudioLiveLevel {
                    level: self.audio.get_audio_live_level(),
                });
            }
            DesktopAction::RunMicSelfCheck { duration_ms } => {
                return Ok(DesktopView::MicSelfCheckResult {
                    result: self.audio.run_mic_self_check(*duration_ms),
                });
            }
            DesktopAction::AddVoiceBookmark {
                source_id,
                timeline_entry_id,
                offset_ms,
                label,
                category,
                note,
            } => {
                return self.add_voice_bookmark_impl(
                    source_id.as_deref(),
                    timeline_entry_id.as_deref(),
                    *offset_ms,
                    label.as_deref(),
                    category.as_deref(),
                    note.as_deref(),
                );
            }
            DesktopAction::ListVoiceBookmarks {
                source_id,
                timeline_entry_id,
            } => {
                return self.list_voice_bookmarks_impl(
                    source_id.as_deref(),
                    timeline_entry_id.as_deref(),
                );
            }
            DesktopAction::DeleteVoiceBookmark { id } => {
                return self.delete_voice_bookmark_impl(id);
            }
            DesktopAction::ReassignAudioProject {
                timeline_entry_id,
                project_id,
                new_project_title,
            } => {
                return self.reassign_audio_project_impl(
                    timeline_entry_id,
                    project_id.as_deref(),
                    new_project_title.as_deref(),
                );
            }
            DesktopAction::KbGetDailyDigest { date, days, limit } => {
                return crate::app_control_tools_kb::kb_get_daily_digest_ipc(
                    self,
                    date.as_deref(),
                    *days,
                    *limit,
                );
            }
            DesktopAction::KbListOpenCommitments {
                status,
                query,
                project_id,
                date_from,
                date_to,
                limit,
            } => {
                return crate::app_control_tools_kb::kb_list_open_commitments_ipc(
                    self,
                    status.as_deref(),
                    query.as_deref(),
                    project_id.as_deref(),
                    date_from.as_deref(),
                    date_to.as_deref(),
                    *limit,
                );
            }
            DesktopAction::KbCompleteCommitment {
                entry_id,
                todo_status,
                note,
            } => {
                return crate::app_control_tools_kb::kb_complete_commitment_ipc(
                    self,
                    *entry_id,
                    todo_status,
                    note.as_deref(),
                );
            }
            DesktopAction::KbEstimateWeaveCost { scope } => {
                let estimate = self.kb_estimate_weave_cost_impl(scope.as_deref())?;
                return Ok(DesktopView::KbWeaveCostEstimate { estimate });
            }
            DesktopAction::KbGetWeaveStatus { run_id } => {
                let run = self.kb_get_weave_status_impl(run_id.as_deref())?;
                return Ok(DesktopView::KbWeaveStatus { run });
            }
            DesktopAction::KbStartWeaveRun {
                scope,
                confirmed_token_estimate,
                max_token_budget,
                engine_override,
            } => {
                let run = self.kb_start_weave_run_impl(
                    scope.as_deref(),
                    *confirmed_token_estimate,
                    *max_token_budget,
                    engine_override.as_deref(),
                )?;
                return Ok(DesktopView::KbWeaveStatus { run: Some(run) });
            }
            DesktopAction::KbResumeWeaveRun {
                run_id,
                max_token_budget,
            } => {
                let run = self.kb_resume_weave_run_impl(run_id, *max_token_budget)?;
                return Ok(DesktopView::KbWeaveStatus { run: Some(run) });
            }
            DesktopAction::KbPauseOrCancelWeaveRun { run_id, cancel } => {
                let run = self.kb_pause_or_cancel_weave_run_impl(run_id, *cancel)?;
                return Ok(DesktopView::KbWeaveStatus { run });
            }
            DesktopAction::KbListWorkstreams {
                include_archived,
                limit,
            } => {
                let result = self.kb_list_workstreams_impl(
                    include_archived.unwrap_or(false),
                    limit.unwrap_or(24) as usize,
                )?;
                return Ok(DesktopView::KbWorkstreams { result });
            }
            DesktopAction::KbListWeaveInsights {
                status,
                kind_filter,
                workstream_id,
                limit,
            } => {
                let result = self.kb_list_weave_insights_impl(
                    status.as_deref(),
                    kind_filter.as_deref(),
                    workstream_id.as_deref(),
                    limit.unwrap_or(40) as usize,
                )?;
                return Ok(DesktopView::KbWeaveInsights { result });
            }
            DesktopAction::KbResolveWeaveInsight {
                insight_id,
                status,
                note,
            } => {
                let (insight, active_count) =
                    self.kb_resolve_weave_insight_impl(insight_id, status, note.as_deref())?;
                return Ok(DesktopView::KbWeaveInsightResolved {
                    insight,
                    active_count,
                });
            }
            _ => {}
        }
        if matches!(request.action, DesktopAction::GetStatus {}) {
            let readable = self.profile.memory_allowed(Stage::QueryDisplay);
            let consistent = self
                .profile
                .policy()
                .cache_stamp()
                .is_ok_and(|s| s.epochs.deletion == self.lifecycle.deletion_epoch());
            let chat_ready = self
                .chat
                .lock()
                .is_ok_and(|c| c.as_ref().is_some_and(|s| s.ready()));
            let audio_status = self.audio.source_status()?;
            let screen_status = self.screen.source_status()?;
            let phone_status = self.phone_sync.source_status()?;
            let detail = if self.startup_cleanup_pending() {
                "本机资料恢复仍待完成。可以在数据设置中核对清理状态。"
            } else if !consistent {
                "资料状态需要恢复，暂时不能读取工作记录。"
            } else if chat_ready {
                "可就获准内容使用 Codex 只读问答；音频、窗口与手机分别设置。"
            } else if readable {
                "本机工作记忆已开启；音频、窗口、手机与 Agent 分别设置。"
            } else {
                "已打开本机资料。长期记忆尚未开启；采集、手机与对话助手待配置。"
            };
            return Ok(DesktopView::Status {
                status: DesktopStatus {
                    mode: AdapterMode::Local,
                    today: chrono::Utc::now()
                        .with_timezone(&chrono_tz::Asia::Shanghai)
                        .date_naive()
                        .to_string(),
                    timezone: "Asia/Shanghai".into(),
                    core_ready: true,
                    memory_ready: readable && consistent,
                    global_stopped: self.controls.blocked(),
                    chat_ready,
                    detail: detail.into(),
                    sources: vec![audio_status, screen_status, phone_status],
                    initial_event: self.reader.initial_event,
                },
            });
        }
        if matches!(
            request.action,
            DesktopAction::TimelinePage { .. } | DesktopAction::CalendarOverview { .. }
        ) {
            self.sync_imported_doc_timeline_entries();
        }
        let mut view = self.reader.handle(request)?;
        if let DesktopView::Timeline { items, .. } = &mut view
            && let Ok(visuals) = self.perception.list_event_visuals()
        {
            for item in items.iter_mut() {
                if let Some(v) = visuals.get(&item.id.to_string()) {
                    item.keyframe_path = v.keyframe_rel.clone();
                    item.visual_summary = v.visual_summary.clone();
                    item.visual_status = Some(v.visual_status.clone());
                    item.visual_model = v.visual_model.clone();
                }
            }
        }
        Ok(view)
    }
}
