//! Explicit UI-only input; the production launcher never enables this adapter.
#[cfg(windows)]
mod fixture {
    use memoweave_desktop::*;
    use memoweave_domain::*;
    use memoweave_notifications::{Action, Category, Center, State, Title};
    use serde::Deserialize;
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Control {
        mode: String,
        revision: u64,
    }
    struct Core {
        control: PathBuf,
        notices: Mutex<(Center, u64)>,
    }
    fn task(i: usize) -> RunId {
        serde_json::from_value(serde_json::json!(format!(
            "71111111-1111-4111-8111-{i:012}"
        )))
        .unwrap()
    }
    impl Core {
        fn control(&self) -> Result<Control, UiError> {
            let bytes = std::fs::read(&self.control).map_err(|_| unavailable())?;
            if bytes.len() > 1024 {
                return Err(unavailable());
            }
            let state: Control = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            if state.revision == 0
                || !["full", "retry", "retry_failed", "read_error"].contains(&state.mode.as_str())
            {
                return Err(unavailable());
            }
            Ok(state)
        }
        fn update(
            &self,
            state: &Control,
            center: &mut Center,
            seen: &mut u64,
        ) -> Result<(), UiError> {
            if state.revision <= *seen {
                return Ok(());
            }
            if state.mode == "retry" || state.mode == "retry_failed" {
                center
                    .update(
                        task(99),
                        Category::System,
                        Title::ModelUnavailable,
                        if state.mode == "retry" {
                            State::Running
                        } else {
                            State::Failed
                        },
                        Some(Action::OpenSettings),
                    )
                    .map_err(|_| unavailable())?;
            }
            *seen = state.revision;
            Ok(())
        }
    }
    fn unavailable() -> UiError {
        error(
            "ui_notice_contract_unavailable",
            "明确编写的通知读取故障；未连接真实业务。",
        )
    }
    impl DesktopCore for Core {
        fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
            let state = self.control()?;
            let mut owner = self.notices.lock().map_err(|_| unavailable())?;
            let (center, seen) = &mut *owner;
            self.update(&state, center, seen)?;
            match &request.action {
                DesktopAction::GetStatus {} => Ok(DesktopView::Status {
                    status: DesktopStatus {
                        mode: AdapterMode::UiContract,
                        today: chrono::Local::now().date_naive().to_string(),
                        timezone: "Asia/Shanghai".into(),
                        core_ready: true,
                        memory_ready: false,
                        global_stopped: false,
                        chat_ready: false,
                        initial_event: None,
                        sources: vec![],
                        detail: "通知界面测试 · 100条明确编写通知；未连接真实工作资料、采集或模型"
                            .into(),
                    },
                }),
                DesktopAction::GetNotifications {} => {
                    if state.mode == "read_error" {
                        return Err(unavailable());
                    }
                    Ok(DesktopView::Notifications {
                        snapshot: center.snapshot(),
                    })
                }
                DesktopAction::AcknowledgeNotification { id, dismiss } => {
                    center
                        .acknowledge(*id, *dismiss)
                        .map_err(|_| unavailable())?;
                    Ok(DesktopView::Notifications {
                        snapshot: center.snapshot(),
                    })
                }
                _ => Err(error("ui_contract_only", "独立通知界面契约未连接此功能。")),
            }
        }
    }
    pub fn run() {
        let control = std::env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .expect("explicit UI control JSON required");
        let mut center = Center::new(100).unwrap();
        for i in 0..100 {
            let (category, title, state, action) = if i == 99 {
                (
                    Category::System,
                    Title::ModelUnavailable,
                    State::Failed,
                    Action::OpenSettings,
                )
            } else {
                let (category, title, action) = [
                    (
                        Category::Import,
                        Title::ImportProcessing,
                        Action::OpenImports,
                    ),
                    (
                        Category::Transcription,
                        Title::Transcribing,
                        Action::OpenImports,
                    ),
                    (
                        Category::Memory,
                        Title::OrganizingMemory,
                        Action::OpenImports,
                    ),
                    (
                        Category::Agent,
                        Title::AgentWorking,
                        Action::OpenConversation,
                    ),
                ][i % 4];
                let state = [
                    State::Running,
                    State::Completed,
                    State::PartialFailure,
                    State::WaitingApproval,
                ][i % 4];
                (category, title, state, action)
            };
            center
                .update(task(i), category, title, state, Some(action))
                .unwrap();
        }
        let core = Arc::new(Core {
            control,
            notices: Mutex::new((center, 0)),
        });
        core.control()
            .expect("valid explicit notification UI control");
        memoweave_desktop::run(core);
    }
}
#[cfg(windows)]
fn main() {
    fixture::run()
}
#[cfg(not(windows))]
fn main() {}
