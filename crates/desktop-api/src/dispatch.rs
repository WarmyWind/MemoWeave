//! Origin/link validation, IPC request guardrails, and DisconnectedCore fallback.
use crate::*;

pub fn valid_origin(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let embedded = matches!(
        (url.scheme(), url.host_str()),
        ("http", Some("tauri.localhost")) | ("tauri", Some("localhost"))
    ) && url.port().is_none();
    let development = cfg!(debug_assertions)
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port() == Some(1420);
    embedded || development
}
pub fn valid_external_https_url(value: &str) -> bool {
    if value.len() > 4096 || value.chars().any(char::is_control) {
        return false;
    }
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str().is_some_and(|h| !h.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.port() != Some(0)
}
pub fn parse_deep_link(value: &str) -> Result<EntityId, UiError> {
    let url =
        url::Url::parse(value).map_err(|_| error("invalid_link", "无法识别这条通知链接。"))?;
    if url.scheme() != "memoweave"
        || url.host_str() != Some("event")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(error("invalid_link", "无法识别这条通知链接。"));
    }
    let id = url
        .path()
        .strip_prefix('/')
        .ok_or_else(|| error("invalid_link", "通知目标缺失。"))?;
    serde_json::from_value(serde_json::Value::String(id.into()))
        .map_err(|_| error("invalid_link", "通知目标无效。"))
}
pub fn dispatch(
    core: &dyn DesktopCore,
    window: &str,
    origin: &str,
    request: &IpcRequest,
) -> Result<DesktopView, UiError> {
    if window != "main" || !valid_origin(origin) {
        return Err(error("forbidden_origin", "此页面不能访问本机工作记录。"));
    }
    let max_bytes = match &request.action {
        DesktopAction::AttachDroppedFile { .. } | DesktopAction::AttachBuiltinDroppedFile { .. } => {
            16 * 1024 * 1024
        }
        DesktopAction::SaveChatSession { .. } => 524_288,
        _ => 65_536,
    };
    if request.schema_version != 1
        || serde_json::to_vec(request).map_or(true, |b| b.len() > max_bytes)
    {
        return Err(error("invalid_request", "请求版本或大小不受支持。"));
    }
    match &request.action {
        DesktopAction::RunWorkspaceCommand { text, .. }
            if text.trim().is_empty() || text.chars().count() > 4000 => {
            return Err(error("invalid_request", "请输入可核对的工作台请求。"));
        }
        DesktopAction::ListPeople { query, .. } if query.chars().count() > 120 => {
            return Err(error("invalid_request", "请缩短人物搜索条件。"));
        }
        DesktopAction::CreateScopedWorkReport { start, end, .. }
            if start.len() != 10 || end.len() != 10 => {
            return Err(error("invalid_request", "请填写汇报起止日期。"));
        }
        DesktopAction::StartPhoneSync { address }
            if address.len() > 64 || address.parse::<std::net::SocketAddr>().is_err() => {
            return Err(error("phone_address_invalid", "请输入本机 IP 地址和端口。"));
        }
        DesktopAction::RevokePhonePairing { expected_generation, .. }
        | DesktopAction::GrantPhoneCapture { expected_generation, .. }
        | DesktopAction::PausePhoneCapture { expected_generation, .. }
            if !(1..=MAX_WIRE_INTEGER).contains(expected_generation) => {
            return Err(error("phone_pairing_changed", "设备信任版本无效，请刷新设备。"));
        }
        DesktopAction::GrantPhoneCapture { expected_policy, minutes, .. }
            if !(1..=MAX_WIRE_INTEGER).contains(expected_policy) || *minutes > 1440 => {
            return Err(error("phone_capture_invalid", "设备授权期限或策略版本无效，请刷新设备。"));
        }
        DesktopAction::GetDataSettings { after:Some(source) }
        | DesktopAction::PreviewDataDeletion { selection:DataDeletionSelection::Source{source,..} }
            if source.validate().is_err() => {
            return Err(error("invalid_request","来源选择无效，请刷新后重试。"));
        }
        DesktopAction::PreviewWorkRetention { work_days } if !(1..=3650).contains(work_days) => {
            return Err(error("invalid_request","请输入有效的保留天数。"));
        }
        DesktopAction::ResumeGlobalWork {expected_version}
        | DesktopAction::ResumePausedCapture {expected_version}
            if *expected_version==0 || *expected_version>MAX_WIRE_INTEGER => {
            return Err(error("invalid_request","控制版本无效，请刷新后重试。"));
        }
        DesktopAction::SetSystemReminders {expected_revision,..}
            if *expected_revision==0 || *expected_revision>=MAX_WIRE_INTEGER => {
            return Err(error("invalid_request","提醒设置版本无效，请刷新后重试。"));
        }
        DesktopAction::SaveOnboardingProgress { expected_revision, step, .. }
            if *expected_revision == 0 || *expected_revision >= MAX_WIRE_INTEGER || step.is_some_and(|n| n >= 4) => {
            return Err(error("invalid_request", "引导进度无效，请重新打开引导。"));
        }
        DesktopAction::SetMemorySettings {
            expected_policy, ..
        }
        | DesktopAction::SetOwnerProfile {
            expected_policy, ..
        }
        | DesktopAction::ProcessImportedWork {
            expected_policy, ..
        }
        | DesktopAction::ProcessWorkSource {
            expected_policy, ..
        }
        | DesktopAction::RebuildSemanticIndex { expected_policy }
        | DesktopAction::CreatePreviousMonthReport { expected_policy }
        | DesktopAction::CreateScopedWorkReport { expected_policy, .. }
        | DesktopAction::RefreshReportBasis { expected_policy, .. }
        | DesktopAction::ApplyReportBasis { expected_policy, .. }
        | DesktopAction::EditReportText { expected_policy, .. }
        | DesktopAction::ExportWorkReport { expected_policy, .. }
        | DesktopAction::ControlWorkTask {
            expected_policy, ..
        }
        | DesktopAction::SetWorkTaskDeadline {
            expected_policy, ..
        }
        | DesktopAction::StartAudioInput {
            expected_policy, ..
        }
        | DesktopAction::StartIsolatedVoiceInput {
            expected_policy, ..
        }
        | DesktopAction::StartScreenWindow {
            expected_policy, ..
        }
        | DesktopAction::ResumeScreenCapture { expected_policy }
        | DesktopAction::ResumeAudioInput { expected_policy, .. }
        | DesktopAction::SetProactiveAudio { expected_policy, .. }
        | DesktopAction::SetAgentSettings {
            expected_policy, ..
        }
        | DesktopAction::SetAgentBackground {
            expected_policy, ..
        }
        | DesktopAction::AdoptImportFile {
            expected_policy, ..
        } if *expected_policy == 0 || *expected_policy > MAX_WIRE_INTEGER => {
            return Err(error("invalid_request", "设置版本无效，请刷新后重试。"));
        }
        DesktopAction::ChatRequery {
            expected_revision, ..
        } if *expected_revision == 0 => {
            return Err(error("invalid_request", "问题版本无效，请刷新后重试。"));
        }
        DesktopAction::SetOwnerProfile {
            display_name,
            expected_revision,
            ..
        } if !valid_owner_name(display_name)
            || expected_revision
                .as_ref()
                .is_some_and(|r| r.number == 0 || r.number > MAX_WIRE_INTEGER) =>
        {
            return Err(error(
                "invalid_request",
                "请输入1至80个字符的称呼，并刷新资料版本。",
            ));
        }
        DesktopAction::SearchProjects { name } if name.trim().is_empty() || name.len() > 256 => {
            return Err(error("invalid_request", "请输入有效的项目名称。"));
        }
        DesktopAction::SearchSpeakerPeople { name }
            if name.trim().is_empty() || name.len() > 256 =>
        {
            return Err(error("invalid_request", "请输入有效的人物称呼。"));
        }
        DesktopAction::CreateSpeakerPerson { name, .. }
            if name.trim().is_empty()
                || name.len() > 256
                || name.chars().count() > 80
                || name.chars().any(char::is_control) =>
        {
            return Err(error("invalid_person", "请输入 1 至 80 个字符的人物称呼。"));
        }
        DesktopAction::PreviewSpeakerReview {
            version,
            segment_key,
            ..
        } | DesktopAction::PreviewVoiceEnrollment {
            version, segment_key, ..
        } | DesktopAction::CreateSpeakerPerson {
            version, segment_key, ..
        } | DesktopAction::SuggestVoicePerson {
            version, segment_key, ..
        } if [version, segment_key]
            .into_iter()
            .any(|value| value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit())) =>
        {
            return Err(error(
                "invalid_request",
                "语音片段或记录版本已变化，请刷新。",
            ));
        }
        DesktopAction::PreviewProjectReview { version, .. }
            if version.len() != 64 || !version.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            return Err(error("invalid_request", "记录版本已变化，请刷新。"));
        }
        DesktopAction::CalendarOverview { year, month }
            if !(1900..=9999).contains(year) || month.is_some_and(|m| !(1..=12).contains(&m)) =>
        {
            return Err(error("invalid_request", "日历范围无效。"));
        }
        DesktopAction::TimelineChanges { date, .. }
            if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .ok()
                .is_none_or(|d| d.format("%Y-%m-%d").to_string() != *date) =>
        {
            return Err(error("invalid_request", "日期无效。"));
        }
        DesktopAction::TimelinePage { date, cursor } => {
            if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .ok()
                .is_none_or(|d| d.format("%Y-%m-%d").to_string() != *date)
                || cursor.as_ref().is_some_and(|c| c.len() > 512)
            {
                return Err(error("invalid_request", "日期或翻页标记无效。"));
            }
        }
        DesktopAction::QuickSearch { query, limit }
            if query.trim().is_empty()
                || query.chars().count() > 512
                || limit.is_some_and(|n| n == 0 || n > 50) =>
        {
            return Err(error("invalid_request", "请输入有效的搜索关键词。"));
        }
        DesktopAction::ChatSend { text, event_refs }
            if text.trim().is_empty() || text.len() > 32768 || event_refs.len() > 50 =>
        {
            return Err(error("invalid_request", "请输入有效问题，或减少附件引用。"));
        }
        DesktopAction::DecideCodexApproval { request_id, .. }
            if request_id.trim().is_empty() || request_id.len() > 128 =>
        {
            return Err(error("invalid_request", "审批请求标识无效，请重试。"));
        }
        DesktopAction::ChatSendWithHistory {
            session_id: Some(sid),
            ..
        } if sid.trim().is_empty() || sid.len() > 128 || sid.chars().any(char::is_control) => {
            return Err(error("invalid_request", "会话标识无效。"));
        }
        DesktopAction::ChatSendWithInputs {
            text,
            event_refs,
            input_ids,
        }
        | DesktopAction::ChatSendWithHistory {
            text,
            event_refs,
            input_ids,
            ..
        } if text.trim().is_empty()
            || text.len() > 16384
            || event_refs.len() > 20
            || input_ids.len() > 8
            || input_ids
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != input_ids.len() =>
        {
            return Err(error("invalid_request", "请输入有效问题，或减少附件引用。"));
        }
        DesktopAction::OpenExternalUrl { url } if !valid_external_https_url(url) => {
            return Err(error("invalid_url", "仅允许打开安全的 HTTPS 外部链接。"));
        }
        DesktopAction::OpenLocalSourceFile { path, .. }
            if path.trim().is_empty()
                || path.len() > 4096
                || path.chars().any(char::is_control) =>
        {
            return Err(error("invalid_path", "文件路径无效。"));
        }
        DesktopAction::StartPiOauthLogin { provider, .. }
        | DesktopAction::LogoutPiProvider { provider }
            if provider.trim().is_empty() || provider.len() > 64 =>
        {
            return Err(error("invalid_request", "提供方标识无效。"));
        }
        DesktopAction::SubmitPiOauthInput { session_id, value }
            if session_id.trim().is_empty() || session_id.len() > 128 || value.0.len() > 8192 =>
        {
            return Err(error("invalid_request", "登录会话或输入内容无效。"));
        }
        DesktopAction::SavePerceptionPolicy { policy, .. }
            if policy.schedules.len() > 64
                || policy.watchlist.len() > 128
                || policy.denied_process_names.len() > 256
                || policy.denied_title_keywords.len() > 256
                || policy.hotwords.len() > 512
                || policy.meeting_apps.len() > 32
                || policy.auto_archive_after_days == 0
                || policy.auto_archive_after_days > 3650 =>
        {
            return Err(error("invalid_request", "感知策略规则数量或归档天数超出限制。"));
        }
        DesktopAction::PreviewHotwordCorrection { text, hotwords, .. }
            if text.len() > 8192 || hotwords.as_ref().is_some_and(|w| w.len() > 512) =>
        {
            return Err(error("invalid_request", "热词试测文本或词条数量超出限制。"));
        }
        DesktopAction::AcceptHotwordSuggestion { id }
        | DesktopAction::DismissHotwordSuggestion { id }
            if id.trim().is_empty() || id.len() > 128 =>
        {
            return Err(error("invalid_request", "热词建议标识无效。"));
        }
        DesktopAction::ClaimAudioSpeaker {
            source_id,
            person_name,
            speaker_cluster_id,
            person_id,
            ..
        } if source_id.trim().is_empty()
            || source_id.len() > 256
            || !valid_owner_name(person_name)
            || speaker_cluster_id.as_ref().is_some_and(|s| s.len() > 128)
            || person_id.as_ref().is_some_and(|s| s.len() > 128) =>
        {
            return Err(error("invalid_request", "请填写有效的发言人姓名（1 至 80 个字符）。"));
        }
        DesktopAction::CreateEncryptedBackup {
            output_path,
            recovery_key,
        } if output_path.trim().is_empty()
            || output_path.len() > 1024
            || recovery_key.as_ref().is_some_and(|k| k.len() > 512) =>
        {
            return Err(error("invalid_request", "备份输出路径或恢复密钥参数无效。"));
        }
        DesktopAction::VerifyEncryptedBackup { path, recovery_key }
            if path.trim().is_empty()
                || path.len() > 1024
                || recovery_key.trim().is_empty()
                || recovery_key.len() > 512 =>
        {
            return Err(error("invalid_request", "请提供有效的备份文件路径与恢复密钥。"));
        }
        DesktopAction::RestoreEncryptedBackup {
            path,
            recovery_key,
            target_profile_dir,
        } if path.trim().is_empty()
            || path.len() > 1024
            || recovery_key.trim().is_empty()
            || recovery_key.len() > 512
            || target_profile_dir.as_ref().is_some_and(|d| d.len() > 1024) =>
        {
            return Err(error("invalid_request", "恢复参数无效，请检查路径与恢复密钥。"));
        }
        DesktopAction::SaveRemoteBackupConfig {
            provider_kind,
            endpoint_url,
            username,
            secret,
            path_prefix,
            region,
            bucket,
            backup_passphrase,
            auto_interval_hours,
            ..
        } if !matches!(provider_kind.as_str(), "webdav" | "s3_compatible")
            || endpoint_url.len() > 1024
            || username.as_ref().is_some_and(|u| u.len() > 256)
            || secret.as_ref().is_some_and(|s| s.len() > 512)
            || path_prefix.as_ref().is_some_and(|p| p.len() > 256)
            || region.as_ref().is_some_and(|r| r.len() > 64)
            || bucket.as_ref().is_some_and(|b| b.len() > 128)
            || backup_passphrase.as_ref().is_some_and(|p| p.len() > 512)
            || *auto_interval_hours > 24 * 365 =>
        {
            return Err(error("invalid_request", "远程备份配置参数无效。"));
        }
        DesktopAction::DownloadRemoteBackup {
            remote_path,
            output_path,
        } if remote_path.trim().is_empty()
            || remote_path.len() > 1024
            || remote_path.contains("..")
            || remote_path.chars().any(char::is_control)
            || output_path.trim().is_empty()
            || output_path.len() > 1024 =>
        {
            return Err(error("invalid_request", "远程备份下载路径参数无效。"));
        }
        DesktopAction::HydrateRuntimeComponent {
            component_id,
            archive_path,
            expected_sha256,
        } if !matches!(component_id.as_str(), "local-runtime" | "pi-runtime")
            || archive_path.trim().is_empty()
            || archive_path.len() > 1024
            || expected_sha256.trim().len() != 64
            || !expected_sha256.trim().bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            return Err(error("invalid_request", "运行时组件标识、归档路径或 SHA-256 校验值无效。"));
        }
        DesktopAction::DownloadAndHydrateRuntimeComponent {
            component_id,
            download_url,
            expected_sha256,
        } if !matches!(component_id.as_str(), "local-runtime" | "pi-runtime")
            || download_url.trim().is_empty()
            || download_url.len() > 1024
            || download_url.chars().any(char::is_control)
            || expected_sha256.trim().len() != 64
            || !expected_sha256.trim().bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            return Err(error("invalid_request", "在线扩展组件地址、标识或 SHA-256 校验值无效。"));
        }
        DesktopAction::CheckAppUpdate { feed_url }
            if feed_url
                .as_deref()
                .is_some_and(|u| u.len() > 1024 || u.chars().any(char::is_control)) =>
        {
            return Err(error("invalid_request", "更新源地址格式无效。"));
        }
        DesktopAction::DownloadAndInstallUpdate {
            download_url,
            expected_sha256,
            ..
        } if download_url.trim().is_empty()
            || download_url.len() > 1024
            || download_url.chars().any(char::is_control)
            || expected_sha256.trim().len() != 64
            || !expected_sha256.trim().bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            return Err(error("invalid_request", "更新包下载地址或 SHA-256 校验值无效。"));
        }
        DesktopAction::SaveDownloadMirrorConfig {
            mode,
            custom_prefix,
            ..
        } if {
            let m = mode.trim();
            let valid_mode = m == "auto"
                || m == "direct"
                || m == "custom"
                || (m.starts_with("node:") && m.len() > 5 && m.len() <= 64);
            let bad_prefix = if m == "custom" {
                let p = custom_prefix.as_deref().unwrap_or("").trim();
                !p.starts_with("https://") || p.len() < 12 || p.len() > 256 || p.chars().any(char::is_control)
            } else {
                custom_prefix
                    .as_deref()
                    .is_some_and(|p| p.len() > 256 || p.chars().any(char::is_control))
            };
            !valid_mode || bad_prefix
        } =>
        {
            return Err(error(
                "invalid_request",
                "下载加速节点配置无效（自定义镜像前缀必须以 https:// 开头）。",
            ));
        }
        DesktopAction::SaveSystemErgonomics {
            quick_search_shortcut,
            toggle_perception_shortcut,
            ..
        } if quick_search_shortcut.len() > 64
            || toggle_perception_shortcut.len() > 64
            || quick_search_shortcut.chars().any(char::is_control)
            || toggle_perception_shortcut.chars().any(char::is_control) =>
        {
            return Err(error("invalid_request", "快捷键配置格式无效。"));
        }
        DesktopAction::DismissPostMeetingSummary { id }
        | DesktopAction::MaterializePostMeetingSummary { id, .. }
        | DesktopAction::RefinePostMeetingSummary { id }
            if id.trim().is_empty() || id.len() > 128 || id.chars().any(char::is_control) =>
        {
            return Err(error("invalid_request", "会后摘要卡片标识无效。"));
        }
        DesktopAction::SaveUserMemoryProfile {
            display_role,
            reporting_style,
            focus_projects,
            domain_glossary,
            custom_preferences,
            ..
        } if display_role.chars().count() > 256
            || reporting_style.chars().count() > 1024
            || focus_projects.len() > 48
            || domain_glossary.len() > 128
            || custom_preferences.chars().count() > 4000 =>
        {
            return Err(error("invalid_request", "个人记忆画像内容超出长度限制。"));
        }
        DesktopAction::SaveBriefingSettings {
            daily_hm,
            weekly_weekday,
            weekly_hm,
            ..
        } if daily_hm.len() != 5
            || weekly_hm.len() != 5
            || !(1..=7).contains(weekly_weekday) =>
        {
            return Err(error("invalid_request", "工作简报计划时间或星期设置无效。"));
        }
        DesktopAction::GenerateWorkBriefing { briefing_kind }
            if !matches!(briefing_kind.as_str(), "daily" | "weekly") =>
        {
            return Err(error("invalid_request", "仅支持生成日报（daily）或周报（weekly）。"));
        }
        DesktopAction::RefineWorkBriefing { id } | DesktopAction::DismissWorkBriefing { id }
            if id.trim().is_empty() || id.len() > 128 || id.chars().any(char::is_control) =>
        {
            return Err(error("invalid_request", "工作简报标识无效。"));
        }
        DesktopAction::ExportKbMarkdownVault { output_dir, .. }
        | DesktopAction::ImportKbMarkdownVault { input_dir: output_dir }
            if output_dir.trim().is_empty()
                || output_dir.len() > 1024
                || output_dir.chars().any(char::is_control) =>
        {
            return Err(error("invalid_request", "知识库 Markdown 目录路径无效。"));
        }
        DesktopAction::LaunchExternalAgentReauth { agent_id }
            if !matches!(agent_id.as_str(), "pi" | "hermes" | "codex" | "agy") =>
        {
            return Err(error(
                "invalid_agent_id",
                "仅支持对已验证的外部代理（pi / hermes / codex / agy）发起重新登录。",
            ));
        }
        DesktopAction::UpdateAgentBudget {
            harness_id,
            limit_tokens,
            unlimited,
            reset_period,
        } => {
            if harness_id
                .as_deref()
                .is_some_and(|h| !matches!(h, "codex" | "agy" | "pi" | "hermes"))
            {
                return Err(error(
                    "invalid_harness_id",
                    "仅支持为外部代理（codex / agy / pi / hermes）配置本机调用额度。",
                ));
            }
            if limit_tokens.is_none() && unlimited.is_none() && reset_period.is_none() {
                return Err(error("invalid_request", "请至少指定一项额度设置变更。"));
            }
            if let Some(limit) = limit_tokens
                && (*limit < 1_000 || *limit > MAX_WIRE_INTEGER)
            {
                return Err(error(
                    "invalid_budget_limit",
                    "本机调用额度上限需在 1,000 至 9,007,199,254,740,991 tokens 之间。",
                ));
            }
            if reset_period
                .as_deref()
                .is_some_and(|p| !matches!(p, "manual" | "daily" | "monthly"))
            {
                return Err(error(
                    "invalid_reset_period",
                    "重置周期仅支持手动清零（manual）、按日（daily）或按月（monthly）。",
                ));
            }
        }
        DesktopAction::ResetAgentBudget { harness_id }
            if harness_id
                .as_deref()
                .is_some_and(|h| !matches!(h, "codex" | "agy" | "pi" | "hermes")) =>
        {
            return Err(error(
                "invalid_harness_id",
                "仅支持为外部代理（codex / agy / pi / hermes）清零本机调用额度计数。",
            ));
        }
        DesktopAction::GetUsageTelemetry { days }
            if days.is_some_and(|d| d == 0 || d > 365) =>
        {
            return Err(error("invalid_request", "统计天数需在有效范围内。"));
        }
        DesktopAction::ReadSourceMediaChunk { handle, max_bytes, .. }
            if handle.trim().is_empty()
                || handle.len() > 64
                || handle.chars().any(char::is_control)
                || max_bytes.is_some_and(|n| n == 0) =>
        {
            return Err(error("invalid_request", "媒体分片句柄或分片大小无效。"));
        }
        DesktopAction::UpdateAudioTranscriptUnit { source_id, text, .. }
            if source_id.trim().is_empty()
                || source_id.len() > 256
                || text.trim().is_empty()
                || text.chars().count() > 4000 =>
        {
            return Err(error(
                "invalid_request",
                "转写片段内容不能为空，且长度不得超过 4,000 个字符。",
            ));
        }
        DesktopAction::ReapplyHotwordsRecent { days }
            if days.is_some_and(|d| d == 0 || d > 365) =>
        {
            return Err(error("invalid_request", "热词重应用天数需在有效范围内。"));
        }
        DesktopAction::SelectAgent {
            backend,
            candidate_sha256,
            reasoning,
            provider,
            model,
            ..
        } if backend.len() > 32
            || candidate_sha256.as_ref().is_some_and(|s| s.len() > 128)
            || reasoning.as_ref().is_some_and(|s| s.len() > 32)
            || provider.as_ref().is_some_and(|s| s.len() > 256)
            || model.as_ref().is_some_and(|s| s.len() > 256) =>
        {
            return Err(error("invalid_request", "代理选择参数超出限制。"));
        }
        DesktopAction::ResolveAudioAttribution {
            attribution_id,
            decision,
            project_id,
            new_project_title,
        } if attribution_id.trim().is_empty()
            || attribution_id.len() > 128
            || !matches!(
                decision.as_str(),
                "link_project" | "standalone" | "create_project" | "dismiss"
            )
            || project_id.as_ref().is_some_and(|s| s.len() > 128)
            || new_project_title
                .as_ref()
                .is_some_and(|s| s.chars().count() > 120 || s.chars().any(char::is_control)) =>
        {
            return Err(error("invalid_request", "音频归属确认参数无效。"));
        }
        DesktopAction::AnalyzeFolderForImport {
            path,
            large_file_threshold_mb,
        } if path.trim().is_empty()
            || path.len() > 1024
            || path.chars().any(char::is_control)
            || large_file_threshold_mb.is_some_and(|mb| mb == 0 || mb > 102_400) =>
        {
            return Err(error("invalid_request", "目录路径或大文件阈值参数无效。"));
        }
        DesktopAction::PickLocalFolder { title }
            if title
                .as_deref()
                .is_some_and(|t| t.chars().count() > 120 || t.chars().any(char::is_control)) =>
        {
            return Err(error("invalid_request", "目录选择窗口标题参数无效。"));
        }
        DesktopAction::ChooseFolderForImport {
            large_file_threshold_mb,
        } if large_file_threshold_mb.is_some_and(|mb| mb == 0 || mb > 102_400) => {
            return Err(error("invalid_request", "大文件阈值参数无效。"));
        }
        DesktopAction::ExecuteFolderImportPlan {
            plan_id,
            answers,
            group_overrides,
            session_id,
        } if plan_id.trim().is_empty()
            || plan_id.len() > 128
            || answers.len() > 64
            || group_overrides.as_ref().is_some_and(|g| g.len() > 512)
            || session_id.as_ref().is_some_and(|s| s.len() > 128) =>
        {
            return Err(error("invalid_request", "目录整理执行参数无效。"));
        }
        DesktopAction::RetryImportItem { source, .. } if source.validate().is_err() => {
            return Err(error("invalid_request", "来源标识无效，请刷新后重试。"));
        }
        DesktopAction::KbBatchDeleteNodes { ids }
            if ids.is_empty()
                || ids.len() > 200
                || ids
                    .iter()
                    .any(|id| id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control)) =>
        {
            return Err(error(
                "invalid_request",
                "请选择 1 至 200 个有效的图谱节点后再执行批量删除。",
            ));
        }
        DesktopAction::KbBatchGroupProject {
            node_ids,
            project_id,
            new_project_title,
        } => {
            if node_ids.is_empty()
                || node_ids.len() > 200
                || node_ids
                    .iter()
                    .any(|id| id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control))
            {
                return Err(error(
                    "invalid_request",
                    "请选择 1 至 200 个有效的图谱节点后再归入项目。",
                ));
            }
            let has_pid = project_id.as_deref().is_some_and(|s| !s.trim().is_empty());
            let has_title = new_project_title
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            if !has_pid && !has_title {
                return Err(error(
                    "invalid_request",
                    "请选择目标项目或填写新项目名称。",
                ));
            }
            if project_id
                .as_deref()
                .is_some_and(|s| s.len() > 256 || s.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "目标项目标识无效。"));
            }
            if new_project_title
                .as_deref()
                .is_some_and(|s| s.chars().count() > 160 || s.chars().any(char::is_control))
            {
                return Err(error(
                    "invalid_request",
                    "新项目名称不能超过 160 个字符且不能包含控制字符。",
                ));
            }
        }
        DesktopAction::KbReorganizeSelection {
            node_ids,
            mode,
            target_kind,
            target_project_id,
            new_project_title,
        } => {
            if node_ids.is_empty()
                || node_ids.len() > 200
                || node_ids
                    .iter()
                    .any(|id| id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control))
            {
                return Err(error(
                    "invalid_request",
                    "请选择 1 至 200 个有效的图谱节点后再执行整理。",
                ));
            }
            let norm_mode = mode.trim().to_ascii_lowercase();
            if !norm_mode.is_empty()
                && !matches!(
                    norm_mode.as_str(),
                    "auto_organize" | "reclassify" | "group_project"
                )
            {
                return Err(error(
                    "invalid_request",
                    "不支持的图谱整理模式（仅支持 auto_organize / reclassify / group_project）。",
                ));
            }
            if target_kind
                .as_deref()
                .is_some_and(|k| k.len() > 32 || k.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "目标节点类型参数无效。"));
            }
            if target_project_id
                .as_deref()
                .is_some_and(|s| s.len() > 256 || s.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "目标项目标识无效。"));
            }
            if new_project_title
                .as_deref()
                .is_some_and(|s| s.chars().count() > 160 || s.chars().any(char::is_control))
            {
                return Err(error(
                    "invalid_request",
                    "新项目名称不能超过 160 个字符且不能包含控制字符。",
                ));
            }
        }
        DesktopAction::KbBuildNodesChatContext { node_ids }
            if node_ids.is_empty()
                || node_ids.len() > 200
                || node_ids
                    .iter()
                    .any(|id| id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control)) =>
        {
            return Err(error(
                "invalid_request",
                "请先选择至少 1 个有效的图谱节点，再发起专题对话。",
            ));
        }
        DesktopAction::SaveUiPreferences { preferences } => {
            preferences.normalized()?;
        }
        DesktopAction::KbGetDailyDigest { date, days, limit } => {
            if date
                .as_deref()
                .is_some_and(|d| d.len() > 16 || d.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "日报锚点日期格式无效。"));
            }
            if days.is_some_and(|d| d == 0 || d > 14) {
                return Err(error("invalid_request", "日报回看天数需在 1 至 14 天之间。"));
            }
            if limit.is_some_and(|n| n == 0 || n > 50) {
                return Err(error("invalid_request", "日报条数上限需在 1 至 50 之间。"));
            }
        }
        DesktopAction::KbListOpenCommitments {
            status,
            query,
            project_id,
            date_from,
            date_to,
            limit,
        } => {
            if status.as_deref().is_some_and(|s| {
                let norm = s.trim().to_ascii_lowercase();
                !norm.is_empty() && !matches!(norm.as_str(), "open" | "done" | "all")
            }) {
                return Err(error(
                    "invalid_request",
                    "待办状态筛选仅支持 open、done 或 all。",
                ));
            }
            if query
                .as_deref()
                .is_some_and(|q| q.chars().count() > 256 || q.chars().any(char::is_control))
                || project_id
                    .as_deref()
                    .is_some_and(|p| p.len() > 256 || p.chars().any(char::is_control))
                || date_from
                    .as_deref()
                    .is_some_and(|d| d.len() > 16 || d.chars().any(char::is_control))
                || date_to
                    .as_deref()
                    .is_some_and(|d| d.len() > 16 || d.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "待办筛选参数超出限制或包含非法字符。"));
            }
            if limit.is_some_and(|n| n == 0 || n > 50) {
                return Err(error("invalid_request", "待办条数上限需在 1 至 50 之间。"));
            }
        }
        DesktopAction::KbCompleteCommitment {
            todo_status, note, ..
        } => {
            let norm = todo_status.trim().to_ascii_lowercase();
            if !matches!(norm.as_str(), "done" | "open" | "cancelled") {
                return Err(error(
                    "invalid_request",
                    "待办完成状态仅支持 done、open 或 cancelled。",
                ));
            }
            if note
                .as_deref()
                .is_some_and(|n| n.chars().count() > 1000 || n.chars().any(|c| c.is_control() && c != '\n'))
            {
                return Err(error("invalid_request", "完成备注长度超出限制或包含非法字符。"));
            }
        }
        DesktopAction::KbEstimateWeaveCost { scope } => {
            if scope.as_deref().is_some_and(|s| {
                let norm = s.trim().to_ascii_lowercase();
                !norm.is_empty()
                    && !matches!(
                        norm.as_str(),
                        "recent_7d" | "recent_30d" | "all" | "incremental"
                    )
            }) {
                return Err(error(
                    "invalid_request",
                    "深度梳理范围仅支持 recent_7d、recent_30d、all 或 incremental。",
                ));
            }
        }
        DesktopAction::KbGetWeaveStatus { run_id } => {
            if run_id
                .as_deref()
                .is_some_and(|id| id.len() > 128 || id.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "深度梳理任务标识格式无效。"));
            }
        }
        DesktopAction::KbStartWeaveRun {
            scope,
            max_token_budget,
            engine_override,
            ..
        } => {
            if scope.as_deref().is_some_and(|s| {
                let norm = s.trim().to_ascii_lowercase();
                !norm.is_empty()
                    && !matches!(
                        norm.as_str(),
                        "recent_7d" | "recent_30d" | "all" | "incremental"
                    )
            }) {
                return Err(error(
                    "invalid_request",
                    "深度梳理范围仅支持 recent_7d、recent_30d、all 或 incremental。",
                ));
            }
            if max_token_budget.is_some_and(|b| b > 10_000_000) {
                return Err(error(
                    "invalid_request",
                    "单次深度梳理 Token 上限不可超过 10,000,000。",
                ));
            }
            if engine_override
                .as_deref()
                .is_some_and(|e| e.len() > 64 || e.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "引擎覆盖参数格式无效。"));
            }
        }
        DesktopAction::KbResumeWeaveRun {
            run_id,
            max_token_budget,
        } => {
            if run_id.trim().is_empty()
                || run_id.len() > 128
                || run_id.chars().any(char::is_control)
            {
                return Err(error("invalid_request", "恢复深度梳理任务需要有效的任务标识。"));
            }
            if max_token_budget.is_some_and(|b| b > 10_000_000) {
                return Err(error(
                    "invalid_request",
                    "单次深度梳理 Token 上限不可超过 10,000,000。",
                ));
            }
        }
        DesktopAction::KbPauseOrCancelWeaveRun { run_id, .. } => {
            if run_id.trim().is_empty()
                || run_id.len() > 128
                || run_id.chars().any(char::is_control)
            {
                return Err(error("invalid_request", "暂停或停止深度梳理任务需要有效的任务标识。"));
            }
        }
        DesktopAction::KbListWorkstreams { limit, .. } => {
            if limit.is_some_and(|n| n == 0 || n > 100) {
                return Err(error("invalid_request", "工作脉络条数上限需在 1 至 100 之间。"));
            }
        }
        DesktopAction::KbListWeaveInsights {
            status,
            kind_filter,
            workstream_id,
            limit,
        } => {
            if status.as_deref().is_some_and(|s| {
                let norm = s.trim().to_ascii_lowercase();
                !norm.is_empty()
                    && !matches!(
                        norm.as_str(),
                        "all" | "active" | "accepted" | "resolved" | "dismissed"
                    )
            }) {
                return Err(error(
                    "invalid_request",
                    "洞察状态筛选仅支持 all、active、accepted、resolved 或 dismissed。",
                ));
            }
            if kind_filter.as_deref().is_some_and(|k| {
                k.len() > 64 || k.chars().any(char::is_control)
            }) || workstream_id
                .as_deref()
                .is_some_and(|w| w.len() > 128 || w.chars().any(char::is_control))
            {
                return Err(error("invalid_request", "洞察筛选参数格式无效。"));
            }
            if limit.is_some_and(|n| n == 0 || n > 100) {
                return Err(error("invalid_request", "洞察条数上限需在 1 至 100 之间。"));
            }
        }
        DesktopAction::KbResolveWeaveInsight {
            insight_id,
            status,
            note,
        } => {
            if insight_id.trim().is_empty()
                || insight_id.len() > 128
                || insight_id.chars().any(char::is_control)
            {
                return Err(error("invalid_request", "洞察标识格式无效。"));
            }
            let norm = status.trim().to_ascii_lowercase();
            if !matches!(norm.as_str(), "active" | "accepted" | "dismissed" | "resolved") {
                return Err(error(
                    "invalid_request",
                    "洞察状态仅支持 active、accepted、dismissed 或 resolved。",
                ));
            }
            if note.as_deref().is_some_and(|n| {
                n.chars().count() > 1000 || n.chars().any(|c| c.is_control() && c != '\n')
            }) {
                return Err(error("invalid_request", "洞察备注长度超出限制或包含非法字符。"));
            }
        }
        _ => {}
    }
    core.handle(request)
}
pub struct DisconnectedCore {
    initial_event: Option<EntityId>,
}
impl DisconnectedCore {
    pub fn new(initial_event: Option<EntityId>) -> Self {
        Self { initial_event }
    }
}
impl DesktopCore for DisconnectedCore {
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
        if !matches!(request.action, DesktopAction::GetStatus {}) {
            return Err(error(
                "core_not_ready",
                "工作服务尚未就绪，暂时无法读取记录或启动准备。",
            ));
        }
        Ok(DesktopView::Status {
            status: DesktopStatus {
                mode: AdapterMode::Disconnected,
                today: chrono::Local::now().date_naive().to_string(),
                timezone: chrono::Local::now().offset().to_string(),
                core_ready: false,
                memory_ready: false,
                global_stopped: false,
                chat_ready: false,
                detail: "工作服务尚未就绪，采集与Agent均未启用。".into(),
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
                    detail: "尚未连接服务".into(),
                })
                .collect(),
                initial_event: self.initial_event,
            },
        })
    }
}

#[cfg(test)]
mod r44_action_tests {
    use super::*;

    struct EchoCore;
    impl DesktopCore for EchoCore {
        fn handle(&self, _request: &IpcRequest) -> Result<DesktopView, UiError> {
            Ok(DesktopView::KbBatchMutation {
                affected_nodes: 1,
                affected_edges: 0,
                message: "ok".into(),
                project_id: None,
                project_title: None,
            })
        }
    }

    #[test]
    fn r44_actions_serialize_and_validate_cleanly() {
        let req_retry: DesktopAction = serde_json::from_value(serde_json::json!({
            "kind": "retry_import_item",
            "batch": RunId::new(),
            "source": {
                "device_id": DeviceId::new(),
                "stream_id": StreamId::new(),
                "sequence": 1
            }
        }))
        .unwrap();
        assert!(matches!(req_retry, DesktopAction::RetryImportItem { .. }));

        let req_reorg: DesktopAction = serde_json::from_value(serde_json::json!({
            "kind": "kb_reorganize_selection",
            "node_ids": ["kb-node:1", "kb-node:2"]
        }))
        .unwrap();
        match req_reorg {
            DesktopAction::KbReorganizeSelection { mode, .. } => {
                assert_eq!(mode, "auto_organize");
            }
            _ => panic!("expected KbReorganizeSelection"),
        }

        let core = EchoCore;
        let bad_del = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::KbBatchDeleteNodes { ids: vec![] },
            },
        );
        assert!(bad_del.is_err());

        let bad_group = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::KbBatchGroupProject {
                    node_ids: vec!["kb-node:1".into()],
                    project_id: None,
                    new_project_title: Some("   ".into()),
                },
            },
        );
        assert!(bad_group.is_err());

        let bad_mode = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::KbReorganizeSelection {
                    node_ids: vec!["kb-node:1".into()],
                    mode: "invalid_mode".into(),
                    target_kind: None,
                    target_project_id: None,
                    new_project_title: None,
                },
            },
        );
        assert!(bad_mode.is_err());

        let ok_ctx = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::KbBuildNodesChatContext {
                    node_ids: vec!["kb-node:1".into()],
                },
            },
        );
        assert!(ok_ctx.is_ok());

        let ok_prefs = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::SaveUiPreferences {
                    preferences: UiPreferences {
                        mode: "dark".into(),
                        shape: "round".into(),
                        primary: "#0f7b6c".into(),
                        secondary: "#2383e2".into(),
                        font_size_px: 18,
                    },
                },
            },
        );
        assert!(ok_prefs.is_ok());

        let bad_prefs = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::SaveUiPreferences {
                    preferences: UiPreferences {
                        mode: "neon".into(),
                        ..Default::default()
                    },
                },
            },
        );
        assert!(bad_prefs.is_err());

        let norm = UiPreferences {
            mode: "DARK".into(),
            shape: "ROUND".into(),
            primary: "#abc".into(),
            secondary: "0f7b6c".into(),
            font_size_px: 30,
        }
        .normalized()
        .unwrap();
        assert_eq!(norm.mode, "dark");
        assert_eq!(norm.shape, "round");
        assert_eq!(norm.primary, "#AABBCC");
        assert_eq!(norm.secondary, "#0F7B6C");
        assert_eq!(norm.font_size_px, UI_FONT_SIZE_MAX_PX);
    }

    #[test]
    fn r51_pick_local_folder_and_audio_activity_contracts_validate() {
        let parsed: DesktopAction = serde_json::from_value(serde_json::json!({
            "kind": "pick_local_folder"
        }))
        .unwrap();
        assert!(matches!(
            parsed,
            DesktopAction::PickLocalFolder { title: None }
        ));

        let parsed_with_title: DesktopAction = serde_json::from_value(serde_json::json!({
            "kind": "pick_local_folder",
            "title": "选择资料文件夹"
        }))
        .unwrap();
        assert!(matches!(
            parsed_with_title,
            DesktopAction::PickLocalFolder {
                title: Some(ref t)
            } if t == "选择资料文件夹"
        ));

        let core = EchoCore;
        let ok_pick = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::PickLocalFolder {
                    title: Some("选择工作目录".into()),
                },
            },
        );
        assert!(ok_pick.is_ok());

        let bad_pick = dispatch(
            &core,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::PickLocalFolder {
                    title: Some("bad\ntitle".into()),
                },
            },
        );
        assert!(bad_pick.is_err());

        let picked_json = serde_json::to_value(DesktopView::LocalFolderPicked {
            path: Some(r"D:\Docs".into()),
        })
        .unwrap();
        assert_eq!(picked_json["kind"], "local_folder_picked");
        assert_eq!(picked_json["path"], r"D:\Docs");

        // Backward-compatible AudioCaptureStatus deserialization without new fields.
        let legacy_status: DesktopView = serde_json::from_value(serde_json::json!({
            "kind": "audio_capture_status",
            "model_state": "ready",
            "inputs": []
        }))
        .unwrap();
        match legacy_status {
            DesktopView::AudioCaptureStatus {
                processing_stage,
                recent_activities,
                last_activity_at_ms,
                ..
            } => {
                assert!(processing_stage.is_empty());
                assert!(recent_activities.is_empty());
                assert!(last_activity_at_ms.is_none());
            }
            _ => panic!("expected AudioCaptureStatus"),
        }

        let act = AudioKnowledgeActivity {
            id: "act-1".into(),
            recorded_at_ms: 1_700_000_000_000,
            duration_ms: 4_200,
            source_label: "麦克风".into(),
            stage: "filed_project".into(),
            transcript_excerpt: "今天对齐了发布计划".into(),
            project_id: Some("proj-1".into()),
            project_title: Some("发布专项".into()),
            timeline_entry_id: Some("entry-1".into()),
            entities_extracted: 2,
            detail: "已自动落盘、转写并归入项目「发布专项」".into(),
        };
        let act_json = serde_json::to_value(&act).unwrap();
        let roundtrip: AudioKnowledgeActivity = serde_json::from_value(act_json).unwrap();
        assert_eq!(roundtrip, act);
    }
}
