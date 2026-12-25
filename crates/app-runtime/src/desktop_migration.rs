//! Hold desktop services or the migration workflow under the same dispatch lock.
use crate::profile::{
    ProfileError,
    migration::{MigrationSourceError, PrimaryExchange, PrimaryExchangeError},
};
use memoweave_desktop::{
    AdapterMode, DesktopAction, DesktopCore, DesktopStatus, DesktopView, IpcRequest,
    PrimaryExchangeStep, PrimaryMigrationCommand, PrimaryMigrationView, PrimaryTransferCode,
    UiError, error,
};
use memoweave_model_gateway::{LocalProvider, config_for_install};
use memoweave_sync::primary_migration::MigrationCheckError;
use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
};

type Foreground = Arc<dyn Fn() + Send + Sync>;
type JsonCallback = Arc<dyn Fn(serde_json::Value) + Send + Sync>;
type FolderPicker = Arc<dyn Fn(&'static str) -> Result<Option<PathBuf>, UiError> + Send + Sync>;
type StartDesktop = Arc<dyn Fn() -> Arc<dyn DesktopCore> + Send + Sync>;
type TopicsCallback = Arc<dyn Fn(&'static [&'static str]) + Send + Sync>;
type ShortcutsCallback =
    Arc<dyn Fn(memoweave_desktop::SystemErgonomicsSettings) -> Vec<String> + Send + Sync>;

struct Session {
    desktop: Option<Arc<dyn DesktopCore>>,
    exchange: Option<PrimaryExchange>,
    foreground: Option<Foreground>,
    agent_state_changed: Option<Foreground>,
    control_state_changed: Option<Foreground>,
    chat_stream_event: Option<JsonCallback>,
    mobile_command: Option<JsonCallback>,
    topics_changed: Option<TopicsCallback>,
    workspace_navigate: Option<JsonCallback>,
    audio_level: Option<JsonCallback>,
    audio_activity: Option<JsonCallback>,
    kb_weave_progress: Option<JsonCallback>,
    shortcuts_changed: Option<ShortcutsCallback>,
}

/// The folder picker is a native callback. File paths never enter WebView IPC.
pub struct MigrationDesktop {
    profile: PathBuf,
    embedding: Option<(PathBuf, PathBuf)>,
    picker: FolderPicker,
    start: StartDesktop,
    state: RwLock<Session>,
}

impl MigrationDesktop {
    pub fn new(
        desktop: Arc<dyn DesktopCore>,
        profile: PathBuf,
        embedding: Option<(PathBuf, PathBuf)>,
        start: StartDesktop,
        picker: FolderPicker,
    ) -> Self {
        Self {
            profile,
            embedding,
            picker,
            start,
            state: RwLock::new(Session {
                desktop: Some(desktop),
                exchange: None,
                foreground: None,
                agent_state_changed: None,
                control_state_changed: None,
                chat_stream_event: None,
                mobile_command: None,
                topics_changed: None,
                workspace_navigate: None,
                audio_level: None,
                audio_activity: None,
                kb_weave_progress: None,
                shortcuts_changed: None,
            }),
        }
    }

    fn model(&self) -> Result<Arc<LocalProvider>, UiError> {
        let unavailable = || {
            error(
                "migration_model_unavailable",
                "请先核对接收电脑的本机语义检索组件。",
            )
        };
        let (root, python) = self.embedding.as_ref().ok_or_else(unavailable)?;
        LocalProvider::open(config_for_install(root, python.clone(), "embedding"))
            .map(Arc::new)
            .map_err(|_| unavailable())
    }

    fn view(
        &self,
        state: &Session,
        code: Option<PrimaryTransferCode>,
    ) -> Result<DesktopView, UiError> {
        let active = state.desktop.is_none();
        let progress = state
            .exchange
            .as_ref()
            .map(|exchange| exchange.progress(&self.profile))
            .transpose()
            .map_err(migration_error)?;
        let backups = if active && state.exchange.is_none() {
            PrimaryExchange::available_backups(&self.profile).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(DesktopView::PrimaryMigration {
            migration: PrimaryMigrationView {
                active,
                backups,
                progress,
                code,
                folder_name: state.exchange.as_ref().map(PrimaryExchange::folder_name),
            },
        })
    }

    fn migration(&self, command: &PrimaryMigrationCommand) -> Result<DesktopView, UiError> {
        use PrimaryMigrationCommand::*;
        if matches!(command, Status) {
            let state = self.state.try_read().map_err(|_| busy())?;
            return self.view(&state, None);
        }
        let mut state = self.state.try_write().map_err(|_| busy())?;
        match command {
            Enter => {
                if let Some(desktop) = state.desktop.as_ref() {
                    desktop.native_stop_before_exit()?;
                    state.desktop = None;
                }
                return self.view(&state, None);
            }
            Leave => {
                if state.desktop.is_none() {
                    let desktop = (self.start)();
                    if let Some(foreground) = state.foreground.clone() {
                        desktop.native_notification_foreground(foreground);
                    }
                    if let Some(agent_changed) = state.agent_state_changed.clone() {
                        desktop.native_agent_state_changed(agent_changed);
                    }
                    if let Some(control_changed) = state.control_state_changed.clone() {
                        desktop.native_control_state_changed(control_changed);
                    }
                    if let Some(chat_stream) = state.chat_stream_event.clone() {
                        desktop.native_chat_stream_event(chat_stream);
                    }
                    if let Some(mobile_cmd) = state.mobile_command.clone() {
                        desktop.native_mobile_command(mobile_cmd);
                    }
                    if let Some(topics_cb) = state.topics_changed.clone() {
                        desktop.native_topics_changed(topics_cb);
                    }
                    if let Some(workspace_nav) = state.workspace_navigate.clone() {
                        desktop.native_workspace_navigate(workspace_nav);
                    }
                    if let Some(audio_lvl) = state.audio_level.clone() {
                        desktop.native_audio_level(audio_lvl);
                    }
                    if let Some(audio_act) = state.audio_activity.clone() {
                        desktop.native_audio_activity(audio_act);
                    }
                    if let Some(weave_prog) = state.kb_weave_progress.clone() {
                        desktop.native_kb_weave_progress(weave_prog);
                    }
                    if let Some(shortcuts_cb) = state.shortcuts_changed.clone() {
                        desktop.native_shortcuts_changed(shortcuts_cb);
                    }
                    state.desktop = Some(desktop);
                    state.exchange = None;
                }
                return self.view(&state, None);
            }
            _ if state.desktop.is_some() => return Err(migration_required()),
            _ => {}
        }
        let mut shown_code = None;
        match command {
            Create { backup_id } => {
                if let Some(parent) = (self.picker)("选择保存加密交接目录的位置")? {
                    let (exchange, code) =
                        PrimaryExchange::create(&self.profile, *backup_id, &parent)
                            .map_err(migration_error)?;
                    shown_code = Some(PrimaryTransferCode(code.to_string()));
                    state.exchange = Some(exchange);
                }
            }
            Open { code } => {
                if let Some(folder) = (self.picker)("选择加密交接目录")? {
                    let exchange =
                        PrimaryExchange::open(&folder, &code.0).map_err(migration_error)?;
                    exchange.progress(&self.profile).map_err(migration_error)?;
                    state.exchange = Some(exchange);
                }
            }
            Advance { step } => {
                use PrimaryExchangeStep::*;
                let exchange = state.exchange.as_ref().ok_or_else(migration_required)?;
                let current = exchange
                    .progress(&self.profile)
                    .map_err(migration_error)?
                    .step;
                let preparing_again = current == PublishReceiver && *step == PrepareReceiver;
                if current != *step && !preparing_again {
                    return Err(migration_error(PrimaryExchangeError::WrongStep));
                }
                match step {
                    RequestControls => exchange
                        .request_controls(&self.profile)
                        .map_err(migration_error)?,
                    WriteControls => exchange
                        .write_controls(&self.profile)
                        .map_err(migration_error)?,
                    ConfirmReceiver => {
                        self.model()?;
                        exchange
                            .confirm_receiver(&self.profile)
                            .map_err(migration_error)?;
                    }
                    StopSource => exchange
                        .retire_source(&self.profile)
                        .map_err(migration_error)?,
                    PrepareReceiver => {
                        exchange
                            .prepare_receiver(&self.profile, self.model()?)
                            .map_err(migration_error)?;
                    }
                    PublishReceiver => {
                        exchange
                            .publish_receiver(&self.profile)
                            .map_err(migration_error)?;
                    }
                    _ => return Err(migration_error(PrimaryExchangeError::WrongStep)),
                }
            }
            Status | Enter | Leave => unreachable!("handled before using the exchange"),
        }
        self.view(&state, shown_code)
    }
}

impl DesktopCore for MigrationDesktop {
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
        if let DesktopAction::PrimaryMigration { command } = &request.action {
            return self.migration(command);
        }
        let state = self.state.try_read().map_err(|_| busy())?;
        if let Some(desktop) = &state.desktop {
            return desktop.handle(request);
        }
        if matches!(request.action, DesktopAction::GetStatus {}) {
            return Ok(DesktopView::Status {
                status: DesktopStatus {
                    mode: AdapterMode::Local,
                    today: chrono::Utc::now()
                        .with_timezone(&chrono_tz::Asia::Shanghai)
                        .date_naive()
                        .to_string(),
                    timezone: "Asia/Shanghai".into(),
                    core_ready: false,
                    memory_ready: false,
                    global_stopped: false,
                    chat_ready: false,
                    detail: "正在接管资料库。".into(),
                    sources: Vec::new(),
                    initial_event: None,
                },
            });
        }
        Err(migration_required())
    }

    fn native_notification_foreground(&self, callback: Foreground) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_notification_foreground(callback.clone());
            }
            state.foreground = Some(callback);
        }
    }

    fn native_agent_state_changed(&self, callback: Foreground) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_agent_state_changed(callback.clone());
            }
            state.agent_state_changed = Some(callback);
        }
    }

    fn native_control_state_changed(&self, callback: Foreground) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_control_state_changed(callback.clone());
            }
            state.control_state_changed = Some(callback);
        }
    }

    fn native_chat_stream_event(&self, callback: JsonCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_chat_stream_event(callback.clone());
            }
            state.chat_stream_event = Some(callback);
        }
    }

    fn native_mobile_command(&self, callback: JsonCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_mobile_command(callback.clone());
            }
            state.mobile_command = Some(callback);
        }
    }

    fn native_topics_changed(&self, callback: TopicsCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_topics_changed(callback.clone());
            }
            state.topics_changed = Some(callback);
        }
    }

    fn native_workspace_navigate(&self, callback: JsonCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_workspace_navigate(callback.clone());
            }
            state.workspace_navigate = Some(callback);
        }
    }

    fn native_audio_level(&self, callback: JsonCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_audio_level(callback.clone());
            }
            state.audio_level = Some(callback);
        }
    }

    fn native_audio_activity(&self, callback: JsonCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_audio_activity(callback.clone());
            }
            state.audio_activity = Some(callback);
        }
    }

    fn native_kb_weave_progress(&self, callback: JsonCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_kb_weave_progress(callback.clone());
            }
            state.kb_weave_progress = Some(callback);
        }
    }

    fn native_shortcuts_changed(&self, callback: ShortcutsCallback) {
        if let Ok(mut state) = self.state.write() {
            if let Some(desktop) = &state.desktop {
                desktop.native_shortcuts_changed(callback.clone());
            }
            state.shortcuts_changed = Some(callback);
        }
    }

    fn native_perception_paused(&self) -> bool {
        self.state.try_read().is_ok_and(|state| {
            state
                .desktop
                .as_ref()
                .is_some_and(|desktop| desktop.native_perception_paused())
        })
    }

    fn native_window_work_active(&self) -> bool {
        self.state.try_read().map_or(true, |state| {
            state
                .desktop
                .as_ref()
                .is_some_and(|desktop| desktop.native_window_work_active())
        })
    }

    fn native_window_close_behavior(&self) -> memoweave_desktop::WindowCloseBehavior {
        self.state.try_read().map_or(
            memoweave_desktop::WindowCloseBehavior::Ask,
            |state| {
                state
                    .desktop
                    .as_ref()
                    .map_or(memoweave_desktop::WindowCloseBehavior::Ask, |desktop| {
                        desktop.native_window_close_behavior()
                    })
            },
        )
    }

    fn native_set_window_close_behavior(
        &self,
        behavior: memoweave_desktop::WindowCloseBehavior,
    ) -> Result<(), UiError> {
        let state = self.state.try_read().map_err(|_| busy())?;
        if let Some(desktop) = &state.desktop {
            desktop.native_set_window_close_behavior(behavior)?;
        }
        Ok(())
    }

    fn native_stop_before_exit(&self) -> Result<(), UiError> {
        let state = self.state.try_read().map_err(|_| busy())?;
        if let Some(desktop) = &state.desktop {
            desktop.native_stop_before_exit()?;
        }
        Ok(())
    }

    fn native_file_drop(&self, paths: &[PathBuf]) -> Result<(), UiError> {
        let state = self.state.try_read().map_err(|_| busy())?;
        state
            .desktop
            .as_ref()
            .ok_or_else(migration_required)?
            .native_file_drop(paths)
    }
}

fn busy() -> UiError {
    error("migration_busy", "本机工作正在收尾，请稍后重试。")
}

fn migration_required() -> UiError {
    error(
        "migration_mode_required",
        "请在设置中进入接管流程，结束后返回工作区。",
    )
}

fn migration_error(failure: PrimaryExchangeError) -> UiError {
    match failure {
        PrimaryExchangeError::ReceiverMemoryRequired => error(
            "migration_memory_required",
            "请先在接收电脑开启工作记忆并恢复本机工作。",
        ),
        PrimaryExchangeError::WrongStep => error(
            "migration_step_changed",
            "请刷新并核对同一交接目录与当前步骤。",
        ),
        PrimaryExchangeError::Profile(ProfileError::AlreadyOpen)
        | PrimaryExchangeError::Source(MigrationSourceError::Profile(ProfileError::AlreadyOpen)) => {
            error(
                "migration_profile_in_use",
                "资料库仍在其他窗口使用，请关闭后重试。",
            )
        }
        PrimaryExchangeError::Source(MigrationSourceError::Check(MigrationCheckError::Stale)) => {
            error(
                "migration_source_changed",
                "旧主的授权或资料已变化。请在旧主重新进入接管流程并生成新的交接目录。",
            )
        }
        PrimaryExchangeError::InvalidExchange
        | PrimaryExchangeError::Storage(memoweave_storage::StorageError::Authentication) => error(
            "migration_exchange_invalid",
            "交接目录未能认证，请核对交接码和所选目录。",
        ),
        _ => error(
            "migration_unavailable",
            "暂时无法完成这一步。请核对交接目录、资料授权与当前控制记录。",
        ),
    }
}
