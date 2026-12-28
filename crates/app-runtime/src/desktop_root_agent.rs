use super::*;
use crate::{chat::*, desktop_agent::*};
use memoweave_model_gateway::*;
use std::collections::BTreeSet;
#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedCodexWorkspace {
    schema_version: u32,
    mode: CodexExecutionMode,
    workspace_path: Option<String>,
}
fn codex_workspace_file(profile: &LocalProfile) -> PathBuf {
    profile.directory().join("codex_workspace.json")
}
impl DesktopRoot {
    pub(super) fn load_codex_workspace(
        profile: &LocalProfile,
    ) -> (CodexExecutionMode, Option<PathBuf>) {
        let Ok(raw) = std::fs::read(codex_workspace_file(profile)) else {
            return (CodexExecutionMode::RequestApproval, None);
        };
        let Ok(parsed) = serde_json::from_slice::<PersistedCodexWorkspace>(&raw) else {
            return (CodexExecutionMode::RequestApproval, None);
        };
        let path = parsed
            .workspace_path
            .as_deref()
            .and_then(|s| crate::native_batch::validate_local_directory(Path::new(s)).ok());
        (parsed.mode, path)
    }
    fn save_codex_workspace(
        &self,
        mode: CodexExecutionMode,
        path: Option<&Path>,
    ) -> Result<(), UiError> {
        let payload = PersistedCodexWorkspace {
            schema_version: 1,
            mode,
            workspace_path: path.map(|p| p.to_string_lossy().into_owned()),
        };
        let bytes = serde_json::to_vec_pretty(&payload).map_err(|_| unavailable())?;
        std::fs::write(codex_workspace_file(&self.profile), bytes).map_err(|_| unavailable())
    }
    pub(super) fn set_codex_execution_mode(
        &self,
        mode: CodexExecutionMode,
    ) -> Result<DesktopView, UiError> {
        let path = {
            let mut ws = self.codex_workspace.lock().map_err(|_| unavailable())?;
            ws.0 = mode;
            ws.1.clone()
        };
        self.save_codex_workspace(mode, path.as_deref())?;
        self.agent_settings()
    }
    pub(super) fn choose_codex_workspace(&self) -> Result<DesktopView, UiError> {
        if let Some(chosen) =
            crate::native_batch::choose_local_directory("选择外部代理的本地工作目录")?
        {
            let mode = {
                let mut ws = self.codex_workspace.lock().map_err(|_| unavailable())?;
                ws.1 = Some(chosen.clone());
                ws.0
            };
            self.save_codex_workspace(mode, Some(&chosen))?;
        }
        self.agent_settings()
    }
    pub(super) fn clear_codex_workspace(&self) -> Result<DesktopView, UiError> {
        let mode = {
            let mut ws = self.codex_workspace.lock().map_err(|_| unavailable())?;
            ws.1 = None;
            ws.0
        };
        self.save_codex_workspace(mode, None)?;
        self.agent_settings()
    }
    pub(super) fn signal_agent_state(&self) {
        if let Ok(mut seq) = self.agent_state_signal.0.lock() {
            *seq = seq.wrapping_add(1);
            self.agent_state_signal.1.notify_all();
        }
    }
    pub(super) fn notify_agent_state_changed(&self) {
        self.signal_agent_state();
        let callback = self
            .agent_state_changed
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(cb) = callback {
            cb();
        }
    }
    pub fn configure_agent_discovery(
        self: &Arc<Self>,
        root: &Path,
        python: &Path,
    ) -> Result<(), UiError> {
        self.discovery.configure(root, python)?;
        if let Some(store) = &self.agent_choice
            && let Ok(saved) = store.snapshot()
            && let Some((harness_id, binding)) = saved
                .choice
                .external_binding()
                .map(|(h, b)| (h, b.clone()))
        {
            self.begin_configuration()?;
            let selected_revision = saved.revision;
            let owner = Arc::downgrade(self);
            let profile = self.profile.clone();
            let sources = self.modules.sources.clone();
            let root = root.to_path_buf();
            let python = python.to_path_buf();
            std::thread::Builder::new()
                .name("selected-agent-restore".into())
                .spawn(move || {
                    let can_retry = python.is_file() && Path::new(&binding.executable).is_file();
                    let backoffs_ms: &[u64] = if can_retry { &[0, 400, 1200] } else { &[0] };
                    let mut last_result = Err(unavailable());
                    for (attempt_idx, &delay_ms) in backoffs_ms.iter().enumerate() {
                        if delay_ms > 0 {
                            let steps = (delay_ms / 50).max(1);
                            for _ in 0..steps {
                                let Some(live_owner) = owner.upgrade() else {
                                    return;
                                };
                                if live_owner.controls.blocked()
                                    || !live_owner
                                        .agent_choice
                                        .as_ref()
                                        .is_some_and(|s| s.is_current(selected_revision))
                                    || live_owner.agent.lock().is_ok_and(|a| a.is_some())
                                {
                                    return;
                                }
                                std::thread::sleep(Duration::from_millis(50));
                            }
                        }
                        if let Some(live_owner) = owner.upgrade()
                            && (live_owner.controls.blocked()
                                || !live_owner
                                    .agent_choice
                                    .as_ref()
                                    .is_some_and(|s| s.is_current(selected_revision))
                                || live_owner.agent.lock().is_ok_and(|a| a.is_some()))
                        {
                            return;
                        }
                        match DesktopAgent::open_bound_harness(
                            &profile,
                            sources.clone(),
                            &root,
                            python.clone(),
                            harness_id,
                            Some(&binding),
                        ) {
                            Ok(runtime) => {
                                last_result = Ok(runtime);
                                break;
                            }
                            Err(err) => {
                                eprintln!(
                                    "memoweave: selected-agent-restore attempt {} failed: {}",
                                    attempt_idx + 1,
                                    err.code
                                );
                                let stop_early =
                                    err.code == "agent_binding_changed" && attempt_idx >= 1;
                                last_result = Err(err);
                                if stop_early {
                                    break;
                                }
                            }
                        }
                    }
                    if let Some(owner) = owner.upgrade() {
                        let mut should_notify = false;
                        if let Ok(_switch) = owner.agent_switch.lock() {
                            if !owner
                                .agent_choice
                                .as_ref()
                                .is_some_and(|s| s.is_current(selected_revision))
                            {
                                if let Ok(mut state) = owner.agent_configuration.lock()
                                    && *state == "checking"
                                    && owner.agent.lock().is_ok_and(|a| a.is_none())
                                {
                                    *state = "not_configured";
                                    should_notify = true;
                                }
                            } else if owner.agent.lock().is_ok_and(|a| a.is_some()) {
                                if let Ok(mut state) = owner.agent_configuration.lock()
                                    && *state != "ready"
                                {
                                    *state = "ready";
                                    should_notify = true;
                                }
                            } else {
                                let installed = last_result.and_then(|r| {
                                    let migrated_choice = (r.binding != binding)
                                        .then(|| {
                                            memoweave_model_gateway::agent_selection::AgentChoice::from_external(
                                                harness_id,
                                                r.binding.clone(),
                                            )
                                        })
                                        .flatten();
                                    owner.install_agent(r)?;
                                    if let Some(updated_choice) = migrated_choice
                                        && let Some(store) = &owner.agent_choice
                                    {
                                        let _ = store.save(selected_revision, updated_choice);
                                    }
                                    Ok(())
                                });
                                if installed.is_ok() {
                                    should_notify = true;
                                } else if let Ok(mut state) = owner.agent_configuration.lock() {
                                    *state = "failed";
                                    should_notify = true;
                                }
                            }
                        }
                        if should_notify {
                            owner.notify_agent_state_changed();
                        }
                    }
                })
                .map_err(|_| unavailable())?;
        }
        Ok(())
    }
    /// Native installation configuration. No runtime paths are accepted over IPC.
    pub fn configure_agent(self: &Arc<Self>, root: &Path, python: PathBuf) -> Result<(), UiError> {
        self.begin_configuration()?;
        let result = DesktopAgent::open(&self.profile, self.modules.sources.clone(), root, python)
            .and_then(|runtime| self.install_agent(runtime));
        if result.is_err() {
            *self.agent_configuration.lock().map_err(|_| unavailable())? = "failed";
        }
        result
    }
    fn begin_configuration(&self) -> Result<(), UiError> {
        let mut state = self.agent_configuration.lock().map_err(|_| unavailable())?;
        if *state != "not_configured" {
            return Err(error(
                "agent_already_configured",
                "Agent 已配置，请重新启动后更换组件。",
            ));
        }
        *state = "checking";
        Ok(())
    }
    pub(super) fn start_agent_configuration(
        self: &Arc<Self>,
        root: PathBuf,
        python: PathBuf,
    ) -> Result<(), UiError> {
        if !root.is_absolute() || !python.is_absolute() {
            return Err(error(
                "invalid_arguments",
                "Agent 组件与本地运行环境需使用本地绝对位置。",
            ));
        }
        self.begin_configuration()?;
        let profile = self.profile.clone();
        let sources = self.modules.sources.clone();
        let target = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("agent-component-validation".into())
            .spawn(move || {
                let runtime = DesktopAgent::open(&profile, sources, &root, python);
                let Some(owner) = target.upgrade() else {
                    return;
                };
                let result = runtime.and_then(|r| owner.install_agent(r));
                if result.is_err()
                    && let Ok(mut state) = owner.agent_configuration.lock()
                {
                    *state = "failed";
                }
                owner.notify_agent_state_changed();
            })
            .is_err()
        {
            *self.agent_configuration.lock().map_err(|_| unavailable())? = "failed";
            return Err(unavailable());
        }
        Ok(())
    }
    pub(super) fn install_agent(&self, mut runtime: DesktopAgent) -> Result<(), UiError> {
        let mut installed = self.agent.lock().map_err(|_| unavailable())?;
        let profile = self.profile.clone();
        let life = self.lifecycle.clone();
        let provider = runtime.backend.model_provider.clone();
        let chat_works = self.works.clone();
        let open = self.imports.clone();
        let end = self.imports.clone();
        let deny = self.temporary.clone();
        let live = self.temporary.clone();
        let admit = self.temporary.clone();
        let inputs = self.imports.clone();
        let input_provider = runtime.backend.model_provider.clone();
        let semantic = self.semantic.clone();
        let meter_profile = self.profile.clone();
        let meter_life = self.lifecycle.clone();
        let meter_temp = self.temporary.clone();
        let meter_sources = self.modules.sources.clone();
        let meter_works = self.works.clone();
        let selection = self.agent_choice.clone();
        let harness_id = runtime.harness_id;
        let binding = runtime.binding.clone();
        let meter_gate: ModelJobGate = Arc::new(move |permit| {
            let UseScope::RunOnly { run_id } = permit.use_scope else {
                return false;
            };
            meter_temp.allows(run_id)
                && meter_works.allows_run(run_id)
                && meter_profile.policy().cache_stamp().is_ok_and(|s| {
                    s.epochs == permit.epochs && s.epochs.deletion == meter_life.deletion_epoch()
                })
                && permit.inputs.iter().all(|i| {
                    meter_sources
                        .lifecycle_identity(&i.source)
                        .is_ok_and(|identity| {
                            (identity.use_scope == UseScope::LongTerm
                                || identity.use_scope == permit.use_scope)
                                && meter_sources
                                    .current(&i.source, &identity.use_scope)
                                    .is_ok_and(|r| r.revision == i.revision)
                        })
                })
        });
        let counter = Arc::new(
            LocalTokenCounter::new(
                runtime.local_meter.clone(),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
                meter_gate,
            )
            .map_err(|_| unavailable())?,
        );
        let default_workspace = self.profile.directory().join("exports");
        let _ = std::fs::create_dir_all(&default_workspace);
        let default_workspace =
            crate::native_batch::validate_local_directory(&default_workspace).unwrap_or(default_workspace);
        let workspace_state = self.codex_workspace.clone();
        let stream_sink_slot = self.chat_stream_event.clone();
        let chat = RootChatService::new(
            self.modules.sources.clone(),
            self.context_builder.clone(),
            runtime.transport.clone(),
            runtime.gateway.clone(),
            ChatConfig {
                authority: Arc::new(move || {
                    let stamp = profile.policy().cache_stamp();
                    let epochs = stamp.as_ref().map(|s| s.epochs.clone()).unwrap_or(Epochs {
                        policy: 0,
                        deletion: 0,
                    });
                    ChatAuthority {
                        allowed: stamp.is_ok()
                            && selection.as_ref().is_some_and(|s| s.snapshot().is_ok_and(|s| {
                                s.choice
                                    .external_binding()
                                    .is_some_and(|(h, b)| h == harness_id && b == &binding)
                            }))
                            && !chat_works.is_draining().unwrap_or(true)
                            && epochs.deletion == life.deletion_epoch()
                            && allowed(&profile, &provider),
                        context: memoweave_retrieval::context_builder::ContextState {
                            epochs,
                            foreground_generation: 0,
                            memory_seq: profile.storage().memory_seq().unwrap_or(0),
                            now: now(),
                        },
                        retrieval_scope: if profile.memory_allowed(Stage::QueryDisplay)
                            && crate::agent_background::allowed(&profile, &provider)
                        {
                            Some(UseScope::LongTerm)
                        } else {
                            None
                        },
                        project: None,
                        foreground: None,
                    }
                }),
                begin_run: Arc::new(move |ids| open.begin_question(ids, &input_provider)),
                end_run: Arc::new(move |run| {
                    if end.close_question(run).is_ok_and(|complete| complete) {
                        Ok(())
                    } else {
                        Err(error("cleanup_pending", "临时范围仍在清理。"))
                    }
                }),
                invalidate_run: Arc::new(move |run| {
                    deny.invalidate(run).map_err(|_| unavailable())
                }),
                run_live: Arc::new(move |run| live.allows(run)),
                admit_source: Arc::new(move |record| {
                    admit.admit_source(record).map_err(|_| unavailable())
                }),
                resolve_inputs: Arc::new(move |run, ids, epochs| {
                    inputs.resolve_question(run, ids, epochs)
                }),
                work_registry: Some(self.works.clone()),
                device: self.profile.identity().device,
                question_resource: question_resource(),
                counter,
                semantic_provider: Arc::new(move |request, cancel, owned| {
                    semantic.query_provider(request, cancel, owned)
                }),
                default_workspace,
                workspace_state,
                on_stream: Some(Arc::new(move |ev| {
                    if let Ok(slot) = stream_sink_slot.lock()
                        && let Some(cb) = slot.as_ref()
                    {
                        cb(ev);
                    }
                })),
            },
        )?;
        chat.observe_notifications(self.notifications.clone());
        chat.observe_kb(self.kb.clone());
        chat.observe_memory(self.modules.memory.clone());
        chat.observe_perception(self.perception.clone(), self.profile.directory().to_path_buf());
        if let Some(weak_root) = self.self_weak_ref() {
            chat.observe_app_control(weak_root);
        }
        chat.observe_retrieval(
            self.modules.lexical.clone(),
            self.modules.semantic.clone(),
            self.semantic.clone(),
        );
        {
            let discovery = self.discovery.clone();
            let signal = self.agent_state_signal.clone();
            let changed_slot = self.agent_state_changed.clone();
            let h_id = harness_id.to_owned();
            chat.observe_harness_auth(
                harness_id,
                Arc::new(move |succeeded, code, detail| {
                    let updated = if succeeded {
                        discovery.clear_runtime_auth_override(&h_id)
                    } else {
                        discovery.mark_runtime_auth_failure(&h_id, code, detail)
                    };
                    if updated {
                        if let Ok(mut seq) = signal.0.lock() {
                            *seq = seq.wrapping_add(1);
                            signal.1.notify_all();
                        }
                        if let Ok(slot) = changed_slot.lock()
                            && let Some(cb) = slot.as_ref()
                        {
                            cb();
                        }
                    }
                }),
            );
        }
        if allowed(&self.profile, &runtime.backend.model_provider)
            && let Ok(stamp) = self.profile.policy().cache_stamp()
        {
            let _ = runtime.initialize_budget(stamp.epochs);
        }
        runtime.start_sweep(&chat)?;
        *self.chat.lock().map_err(|_| unavailable())? = Some(chat);
        *installed = Some(runtime);
        *self.agent_configuration.lock().map_err(|_| unavailable())? = "ready";
        drop(installed);
        self.signal_agent_state();
        Ok(())
    }
    pub(super) fn scan_external_agents(&self) -> Result<DesktopView, UiError> {
        let view = self.discovery.scan()?;
        self.recover_selected_agent_after_scan(&view);
        Ok(view)
    }
    fn recover_selected_agent_after_scan(&self, view: &DesktopView) {
        let DesktopView::ExternalAgents {
            snapshot: Some(snapshot),
            ..
        } = view
        else {
            return;
        };
        let Some(store) = &self.agent_choice else {
            return;
        };
        let Ok(saved) = store.snapshot() else {
            return;
        };
        let Some((harness_id, saved_binding)) = saved
            .choice
            .external_binding()
            .map(|(h, b)| (h, b.clone()))
        else {
            return;
        };
        let already_healthy = self.agent.lock().is_ok_and(|a| {
            a.as_ref()
                .is_some_and(|r| r.harness_id == harness_id && r.binding == saved_binding)
        }) && self
            .agent_configuration
            .lock()
            .is_ok_and(|s| *s == "ready");
        if already_healthy {
            return;
        }
        let has_matching_candidate = snapshot.agents.iter().any(|c| {
            c.id == harness_id
                && c.installed
                && c.readonly_query
                && c.executable_sha256.as_deref() == Some(saved_binding.executable_sha256.as_str())
        });
        if !has_matching_candidate {
            return;
        }
        let Ok(mut scanned_binding) = self
            .discovery
            .external_candidate(harness_id, &saved_binding.executable_sha256)
        else {
            return;
        };
        let allow_recomputed = matches!(harness_id, "pi" | "hermes") && saved_binding.reasoning.is_some();
        if allow_recomputed {
            scanned_binding.reasoning = saved_binding.reasoning.clone();
        }
        // Only auto-recover the user's already-selected harness when exact binary, provider,
        // and model match; a binary/provider/model change still requires explicit selection.
        let same_identity = scanned_binding.executable == saved_binding.executable
            && scanned_binding.executable_sha256 == saved_binding.executable_sha256
            && scanned_binding.provider == saved_binding.provider
            && scanned_binding.model == saved_binding.model;
        if !same_identity {
            return;
        }
        let Ok((root, python)) = self.discovery.runtime_paths() else {
            return;
        };
        let Ok(runtime) = DesktopAgent::open_bound_harness_with_retry_opts(
            &self.profile,
            self.modules.sources.clone(),
            &root,
            python,
            harness_id,
            Some(&scanned_binding),
            allow_recomputed,
        ) else {
            return;
        };
        let scanned_binding = runtime.binding.clone();
        let mut recovered = false;
        if let Ok(_switch) = self.agent_switch.try_lock()
            && store.is_current(saved.revision)
        {
            let still_needs_install = self.agent.lock().is_ok_and(|a| {
                !a.as_ref()
                    .is_some_and(|r| r.harness_id == harness_id && r.binding == scanned_binding)
            }) || self
                .agent_configuration
                .lock()
                .is_ok_and(|s| *s != "ready");
            if still_needs_install
                && self.invalidate_chat().is_ok()
                && self.install_agent(runtime).is_ok()
            {
                if scanned_binding != saved_binding
                    && let Some(updated_choice) =
                        memoweave_model_gateway::agent_selection::AgentChoice::from_external(
                            harness_id,
                            scanned_binding,
                        )
                {
                    let _ = store.save(saved.revision, updated_choice);
                }
                let _ = self.context_builder.invalidate();
                recovered = true;
            }
        }
        if recovered {
            self.notify_agent_state_changed();
        }
    }
    pub(super) fn chat_service(&self) -> Result<Arc<RootChatService>, UiError> {
        self.chat
            .lock()
            .map_err(|_| unavailable())?
            .clone()
            .ok_or_else(|| error("chat_not_ready", "请先在设置中连接外部代理。"))
    }
    pub(super) fn chat_service_for_send(&self) -> Result<Arc<RootChatService>, UiError> {
        if let Some(chat) = self.chat.lock().map_err(|_| unavailable())?.clone() {
            return Ok(chat);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(chat) = self.chat.lock().map_err(|_| unavailable())?.clone() {
                return Ok(chat);
            }
            let checking = self
                .agent_configuration
                .lock()
                .is_ok_and(|state| *state == "checking");
            if !checking || self.controls.blocked() {
                return Err(error("chat_not_ready", "请先在设置中连接外部代理。"));
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(error("chat_not_ready", "外部代理正在核对连接，请稍后重试。"));
            }
            let Ok(guard) = self.agent_state_signal.0.lock() else {
                return Err(unavailable());
            };
            let _ = self
                .agent_state_signal
                .1
                .wait_timeout(guard, remaining.min(Duration::from_millis(250)));
        }
    }
    pub(super) fn invalidate_chat(&self) -> Result<(), UiError> {
        self.pi.invalidate();
        if let Some(chat) = self.chat.lock().map_err(|_| unavailable())?.as_ref() {
            chat.invalidate_all()?;
        }
        Ok(())
    }
    fn budget_ledger(&self) -> Result<memoweave_model_gateway::budget::BudgetLedger, UiError> {
        let db = self.profile.storage();
        Ok(memoweave_model_gateway::budget::BudgetLedger::new(
            db.module_writer("MDL").map_err(|_| unavailable())?,
            db.read_view(),
        ))
    }
    fn selected_external_harness_id(&self) -> Option<&'static str> {
        self.agent_choice
            .as_ref()
            .and_then(|store| store.snapshot().ok())
            .and_then(|saved| saved.choice.harness_id())
    }
    fn resolve_budget_harness(
        &self,
        explicit: Option<&str>,
        active_runtime_harness: Option<&'static str>,
    ) -> Result<(&'static str, &'static str), UiError> {
        if let Some(h) = explicit {
            return budget_account_for_harness(h);
        }
        if let Some(h) = active_runtime_harness {
            return budget_account_for_harness(h);
        }
        if let Some(h) = self.selected_external_harness_id() {
            return budget_account_for_harness(h);
        }
        Ok(("codex", ACCOUNT))
    }
    fn budget_view_from_status(
        harness_id: &str,
        status: memoweave_model_gateway::budget::BudgetAccountStatus,
    ) -> AgentBudgetView {
        AgentBudgetView {
            account: status.account,
            harness_id: harness_id.to_owned(),
            spent: status.spent,
            reserved: status.reserved,
            limit: status.limit,
            remaining: status.remaining,
            unlimited: status.unlimited,
            reset_period: status.reset_period.as_str().to_owned(),
            last_reset_at: status.last_reset_at,
        }
    }
    pub(super) fn update_agent_budget(
        &self,
        harness_id: Option<&str>,
        limit_tokens: Option<u64>,
        unlimited: Option<bool>,
        reset_period: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        let active_harness = self
            .agent
            .lock()
            .map_err(|_| unavailable())?
            .as_ref()
            .map(|r| r.harness_id);
        let (_, account) = self.resolve_budget_harness(harness_id, active_harness)?;
        let parsed_period = match reset_period {
            Some(p) => Some(
                memoweave_model_gateway::budget::BudgetResetPeriod::parse(p).map_err(|_| {
                    error(
                        "invalid_reset_period",
                        "重置周期仅支持手动清零（manual）、按日（daily）或按月（monthly）。",
                    )
                })?,
            ),
            None => None,
        };
        if let Some(limit) = limit_tokens
            && !(memoweave_model_gateway::budget::MIN_BUDGET_LIMIT..=MAX_WIRE_INTEGER)
                .contains(&limit)
        {
            return Err(error(
                "invalid_budget_limit",
                "本机调用额度上限需在 1,000 至 9,007,199,254,740,991 tokens 之间。",
            ));
        }
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let ledger = self.budget_ledger()?;
        ledger
            .update_policy(
                account,
                memoweave_model_gateway::budget::BudgetUnit::Tokens,
                LIMIT,
                limit_tokens,
                unlimited,
                parsed_period,
                stamp.epochs,
                chrono::Utc::now(),
            )
            .map_err(|err| match err {
                memoweave_model_gateway::budget::BudgetError::Invalid => {
                    error("invalid_request", "额度策略参数无效，请核对后重试。")
                }
                _ => error("budget_update_failed", "本机调用额度策略未能保存，请重试。"),
            })?;
        self.notify_topics_changed(&["agent", "control"]);
        self.agent_settings()
    }
    pub(super) fn reset_agent_budget(
        &self,
        harness_id: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        let active_harness = self
            .agent
            .lock()
            .map_err(|_| unavailable())?
            .as_ref()
            .map(|r| r.harness_id);
        let (_, account) = self.resolve_budget_harness(harness_id, active_harness)?;
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let ledger = self.budget_ledger()?;
        ledger
            .reset_spent(
                account,
                memoweave_model_gateway::budget::BudgetUnit::Tokens,
                LIMIT,
                stamp.epochs,
                chrono::Utc::now(),
            )
            .map_err(|_| error("budget_reset_failed", "清零本机调用额度计数失败，请重试。"))?;
        self.notify_topics_changed(&["agent", "control"]);
        self.agent_settings()
    }
    pub(super) fn agent_settings(&self) -> Result<DesktopView, UiError> {
        let runtime = self.agent.lock().map_err(|_| unavailable())?;
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let active_runtime_harness = runtime.as_ref().map(|r| r.harness_id);
        let (budget_harness, _budget_account) =
            self.resolve_budget_harness(None, active_runtime_harness)?;
        let ledger = self.budget_ledger()?;
        let now_utc = chrono::Utc::now();
        let mut harness_budgets = Vec::with_capacity(ALL_EXTERNAL_HARNESSES.len());
        for h in ALL_EXTERNAL_HARNESSES {
            if let Ok((_, acct)) = budget_account_for_harness(h) {
                if let Ok(st) = ledger.status_or_default(
                    acct,
                    memoweave_model_gateway::budget::BudgetUnit::Tokens,
                    LIMIT,
                    now_utc,
                ) {
                    if st.period_rolled_over {
                        let _ = ledger.rollover_if_due(acct, stamp.epochs.clone(), now_utc);
                    }
                    harness_budgets.push(Self::budget_view_from_status(h, st));
                }
            }
        }
        let active_budget = harness_budgets
            .iter()
            .find(|b| b.harness_id == budget_harness)
            .cloned();
        let snapshot = self
            .profile
            .policy()
            .snapshot()
            .map_err(|_| unavailable())?;
        if snapshot.epochs != stamp.epochs {
            return Err(unavailable());
        }
        let background_provider = crate::agent_background::consented_provider(&snapshot);
        let background_enabled = is_background_enabled(
            background_provider.as_deref(),
            runtime.as_ref().map(|r| r.backend.model_provider.as_str()),
        );
        let memory_enabled = self.profile.memory_allowed(Stage::QueryDisplay);
        let (execution_mode, custom_ws) = self
            .codex_workspace
            .lock()
            .map(|ws| ws.clone())
            .unwrap_or_default();
        let workspace_custom = custom_ws.is_some();
        let workspace_label = custom_ws
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "默认工作区 (exports)".into());
        let reported_harness_id = active_runtime_harness
            .or_else(|| self.selected_external_harness_id())
            .map(str::to_owned);
        let token_limit = active_budget.as_ref().map_or(LIMIT, |b| b.limit);
        let spent = active_budget.as_ref().map_or(0, |b| b.spent);
        let reserved = active_budget.as_ref().map_or(0, |b| b.reserved);
        Ok(DesktopView::AgentSettings {
            settings: AgentSettings {
                background_enabled,
                background_provider,
                memory_enabled,
                execution_mode,
                workspace_label,
                workspace_custom,
                configuration_state: self
                    .agent_configuration
                    .lock()
                    .map_err(|_| unavailable())?
                    .to_string(),
                configured: runtime.is_some(),
                enabled: runtime.as_ref().is_some_and(|r| {
                    stamp.epochs.deletion == self.lifecycle.deletion_epoch()
                        && allowed(&self.profile, &r.backend.model_provider)
                }),
                provider: runtime.as_ref().map(|r| r.backend.model_provider.clone()),
                model: runtime.as_ref().map(|r| r.backend.model.clone()),
                available_models: runtime
                    .as_ref()
                    .map(|r| {
                        if !r.available_models.is_empty() {
                            r.available_models.clone()
                        } else {
                            self.discovery.models_for_harness(r.harness_id)
                        }
                    })
                    .unwrap_or_default(),
                policy_revision: stamp.epochs.policy,
                cleanup_pending: self.works.is_draining().map_err(|_| unavailable())?,
                token_limit,
                spent,
                reserved,
                harness_id: reported_harness_id,
                budget: active_budget,
                harness_budgets,
                auth_status: runtime
                    .as_ref()
                    .and_then(|r| self.discovery.auth_state_for(r.harness_id).0),
                auth_hint: runtime
                    .as_ref()
                    .and_then(|r| self.discovery.auth_state_for(r.harness_id).1),
                reauth_command: runtime
                    .as_ref()
                    .and_then(|r| self.discovery.auth_state_for(r.harness_id).2),
            },
        })
    }
    pub(super) fn load_harness_auth_prefs(
        &self,
    ) -> std::collections::BTreeMap<String, (bool, bool)> {
        let Ok(doc) = self
            .profile
            .protected_document("external-harness-auth.aead", "desktop-harness-auth-v1")
        else {
            return Default::default();
        };
        match doc.read() {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes).unwrap_or_default(),
            _ => Default::default(),
        }
    }

    pub(crate) fn save_harness_auth_pref(
        &self,
        provider: &str,
        dialog: Option<bool>,
        background: Option<bool>,
    ) {
        let mut map = self.load_harness_auth_prefs();
        let entry = map.entry(provider.to_owned()).or_insert((false, false));
        if let Some(d) = dialog {
            entry.0 = d;
        }
        if let Some(b) = background {
            entry.1 = b;
        }
        if let Ok(doc) = self
            .profile
            .protected_document("external-harness-auth.aead", "desktop-harness-auth-v1")
            && let Ok(bytes) = serde_json::to_vec(&map)
        {
            let _ = doc.write(&bytes);
        }
    }

    pub(super) fn set_agent_background(
        &self,
        enabled: bool,
        expected: u64,
    ) -> Result<DesktopView, UiError> {
        let runtime = self.agent.lock().map_err(|_| unavailable())?;
        let active_provider = runtime.as_ref().map(|r| r.backend.model_provider.clone());
        if enabled
            && (!self.profile.memory_allowed(Stage::QueryDisplay)
                || runtime
                    .as_ref()
                    .is_none_or(|r| !allowed(&self.profile, &r.backend.model_provider)))
        {
            return Err(error(
                "background_not_ready",
                "请先开启长期记忆与外部代理问答，再允许使用相关背景。",
            ));
        }
        let snapshot = self
            .profile
            .policy()
            .snapshot()
            .map_err(|_| unavailable())?;
        if snapshot.epochs.policy != expected
            || snapshot.epochs.deletion != self.lifecycle.deletion_epoch()
        {
            return Err(error("settings_changed", "设置已变化，请刷新后重试。"));
        }
        let provider = if enabled {
            runtime.as_ref().map(|r| r.backend.model_provider.as_str())
        } else {
            None
        };
        let grants = crate::agent_background::grants(snapshot, provider)?;
        let change = self.profile.policy().replace_grants(
            expected,
            grants,
            if enabled {
                "user-allow-related-background-excerpts"
            } else {
                "user-disable-related-background-excerpts"
            },
        );
        drop(runtime);
        self.invalidate_chat()?;
        self.context_builder
            .invalidate()
            .map_err(|_| unavailable())?;
        match self.works.cancel_all_and_wait(Duration::from_millis(500)) {
            Ok(()) | Err(crate::work_registry::WorkError::Pending) => {}
            Err(_) => return Err(unavailable()),
        }
        change.map_err(|_| {
            error(
                "settings_changed",
                "背景授权未能完成，请刷新并核对当前状态。",
            )
        })?;
        if let Some(prov) = active_provider.as_deref() {
            self.save_harness_auth_pref(prov, None, Some(enabled));
        }
        self.kb_weave.signal_backend_switched();
        self.agent_settings()
    }
    pub(super) fn set_agent_settings(
        &self,
        enabled: bool,
        expected: u64,
    ) -> Result<DesktopView, UiError> {
        let runtime = self.agent.lock().map_err(|_| unavailable())?;
        let current = runtime.as_ref();
        let selected_binding = current.map(|r| (r.harness_id, r.binding.clone()));
        let active_provider = current.map(|r| r.backend.model_provider.clone());
        if enabled && current.is_none() {
            return Err(error("agent_not_configured", "本机外部代理组件尚未配置。"));
        }
        let snapshot = self
            .profile
            .policy()
            .snapshot()
            .map_err(|_| unavailable())?;
        if snapshot.epochs.policy != expected
            || snapshot.epochs.deletion != self.lifecycle.deletion_epoch()
        {
            return Err(error("settings_changed", "设置已变化，请刷新后重试。"));
        }
        let mut grants = snapshot.grants;
        // Only remove grants for the active provider so switching harnesses preserves
        // previously authorized providers' permissions!
        for g in &mut grants {
            let targets_active = active_provider
                .as_deref()
                .is_none_or(|p| g.external_providers.contains(p));
            if targets_active
                && g.use_scope == UseScope::LongTerm
                && matches!(
                    g.permission,
                    Permission::Memory | Permission::Execution | Permission::Cloud
                )
            {
                g.resources.remove(&agent_resource());
                g.resources.remove(&question_resource());
            }
        }
        grants.retain(|g| !g.resources.is_empty());
        if enabled {
            let runtime = current.ok_or_else(unavailable)?;
            runtime.initialize_budget(snapshot.epochs.clone())?;
            for (resource, permission) in [
                (agent_resource(), Permission::Execution),
                (agent_resource(), Permission::Cloud),
                (question_resource(), Permission::Memory),
                (question_resource(), Permission::Cloud),
            ] {
                grants.push(Grant {
                    id: GrantId::new(),
                    permission,
                    resources: BTreeSet::from([resource]),
                    purposes: BTreeSet::from(["work_question".into()]),
                    use_scope: UseScope::LongTerm,
                    external_providers: BTreeSet::from([runtime.backend.model_provider.clone()]),
                    expires_at: None,
                    revoked: false,
                });
            }
        }
        let result = self.profile.policy().replace_grants(
            expected,
            grants,
            if enabled {
                "user-enable-installed-codex-questions"
            } else {
                "user-disable-installed-codex-questions"
            },
        );
        drop(runtime);
        self.invalidate_chat()?;
        self.context_builder
            .invalidate()
            .map_err(|_| unavailable())?;
        match self.works.cancel_all_and_wait(Duration::from_millis(500)) {
            Ok(()) | Err(crate::work_registry::WorkError::Pending) => {}
            Err(_) => return Err(unavailable()),
        }
        result.map_err(|_| error("settings_changed", "设置未能完成，请刷新并核对当前状态。"))?;
        if let Some(prov) = active_provider.as_deref() {
            self.save_harness_auth_pref(prov, Some(enabled), None);
            if enabled {
                self.restore_saved_harness_background_if_eligible(prov);
            }
        }
        if enabled {
            let store = self.choice_store()?;
            let before = store.snapshot().map_err(|_| unavailable())?;
            let (harness_id, binding) = selected_binding.ok_or_else(unavailable)?;
            let choice = memoweave_model_gateway::agent_selection::AgentChoice::from_external(
                harness_id,
                binding,
            )
            .ok_or_else(unavailable)?;
            if before.choice != choice {
                store
                    .save(before.revision, choice)
                    .map_err(|_| unavailable())?;
            }
        }
        self.kb_weave.signal_backend_switched();
        self.agent_settings()
    }
    fn resolve_bundled_pi_node_dir(&self) -> Option<PathBuf> {
        let mut cands = Vec::with_capacity(10);
        if let Some(env_node) = std::env::var_os("MEMOWEAVE_NODE_EXE")
            && !env_node.is_empty()
        {
            cands.push(PathBuf::from(env_node));
        }
        if let Ok((root, _)) = self.discovery.runtime_paths() {
            if let Some(parent) = root.parent() {
                cands.push(parent.join("pi-runtime").join("node.exe"));
                cands.push(parent.join("pi-runtime").join("node").join("node.exe"));
                cands.push(parent.join("pi").join("node.exe"));
                cands.push(parent.join("pi").join("node").join("node.exe"));
            }
            cands.push(root.join("pi-runtime").join("node.exe"));
            cands.push(root.join("runtime").join("pi").join("node.exe"));
            cands.push(root.join(".tools").join("agent-node").join("node.exe"));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            cands.push(dir.join("pi-runtime").join("node.exe"));
            cands.push(dir.join("pi-runtime").join("node").join("node.exe"));
            cands.push(dir.join("runtime").join("pi").join("node.exe"));
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            let mw = PathBuf::from(local_app_data).join("MemoWeave");
            cands.push(mw.join("runtime").join("pi").join("node.exe"));
            cands.push(mw.join("runtime").join("pi").join("node").join("node.exe"));
        }
        cands.into_iter().find_map(|p| {
            let s = p.to_string_lossy();
            let clean = match s.strip_prefix("\\\\?\\") {
                Some(rest) if !rest.to_ascii_uppercase().starts_with("UNC\\") => {
                    PathBuf::from(rest)
                }
                _ => p,
            };
            (clean.is_absolute() && !clean.to_string_lossy().starts_with("\\\\") && clean.is_file())
                .then(|| clean.parent().map(Path::to_path_buf))
                .flatten()
        })
    }
    pub(super) fn launch_external_agent_reauth(
        &self,
        agent_id: &str,
    ) -> Result<DesktopView, UiError> {
        let node_dir = if agent_id == "pi" {
            self.resolve_bundled_pi_node_dir()
        } else {
            None
        };
        let spec = build_reauth_launch_spec(agent_id, node_dir.as_deref())?;
        let mut cmd = std::process::Command::new("powershell.exe");
        cmd.args(&spec.powershell_args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
            cmd.creation_flags(CREATE_NEW_CONSOLE);
        }
        cmd.spawn().map_err(|_| {
            error(
                "reauth_launch_failed",
                "无法打开本机终端，请手动打开 PowerShell 执行登录命令。",
            )
        })?;
        Ok(DesktopView::ExternalAgentReauthLaunched {
            agent_id: spec.agent_id.to_owned(),
            command: spec.command.to_owned(),
            launched: true,
            message: format!(
                "已打开终端窗口执行 `{}`，完成登录后请回到设置点击“重新检测”。",
                spec.command
            ),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReauthLaunchSpec {
    pub agent_id: &'static str,
    pub command: &'static str,
    pub powershell_args: Vec<String>,
}

pub(crate) fn build_reauth_launch_spec(
    agent_id: &str,
    pi_node_dir: Option<&Path>,
) -> Result<ReauthLaunchSpec, UiError> {
    let (canonical_id, command) = match agent_id {
        "pi" => ("pi", "pi auth login google-ai-ultra"),
        "hermes" => ("hermes", "hermes login"),
        "codex" => ("codex", "codex login"),
        "agy" => ("agy", "agy login"),
        _ => {
            return Err(error(
                "invalid_agent_id",
                "仅支持为已认证的外部代理（pi / hermes / codex / agy）启动重新登录。",
            ));
        }
    };
    let ps_cmd = if canonical_id == "pi"
        && let Some(dir) = pi_node_dir
        && dir.is_absolute()
    {
        let dir_str = dir.to_string_lossy();
        let safe = !dir_str.is_empty()
            && !dir_str.starts_with("\\\\")
            && !dir_str.chars().any(|c| {
                c.is_control()
                    || matches!(
                        c,
                        '\'' | '"' | ';' | '`' | '$' | '|' | '\u{2018}'..='\u{201F}'
                    )
            });
        if safe {
            format!("$env:PATH = '{dir_str};' + $env:PATH; {command}")
        } else {
            command.to_owned()
        }
    } else {
        command.to_owned()
    };
    Ok(ReauthLaunchSpec {
        agent_id: canonical_id,
        command,
        powershell_args: vec!["-NoExit".into(), "-Command".into(), ps_cmd],
    })
}

fn is_background_enabled(background_provider: Option<&str>, active_provider: Option<&str>) -> bool {
    active_provider.map_or_else(
        || background_provider.is_some(),
        |active| background_provider == Some(active),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn background_enabled_reflects_cold_grant_and_active_provider_match() {
        assert!(is_background_enabled(Some("codex:main"), None));
        assert!(!is_background_enabled(None, None));
        assert!(!is_background_enabled(
            Some("pi-api:other"),
            Some("codex:main")
        ));
        assert!(is_background_enabled(
            Some("codex:main"),
            Some("codex:main")
        ));
    }

    #[test]
    fn chat_service_for_send_waits_for_checking_transition_and_fires_state_callback() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = hits.clone();
        root.native_agent_state_changed(Arc::new(move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        }));
        *root.agent_configuration.lock().unwrap() = "checking";

        let worker_root = Arc::clone(&root);
        let handle = std::thread::spawn(move || worker_root.chat_service_for_send());

        std::thread::sleep(Duration::from_millis(80));
        assert!(!handle.is_finished(), "should wait while configuration_state == checking");

        *root.agent_configuration.lock().unwrap() = "failed";
        root.notify_agent_state_changed();

        let err = handle.join().unwrap().err().expect("failed state must unblock with error");
        assert_eq!(err.code, "chat_not_ready");
        assert!(hits.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn reauth_launch_spec_allowlists_four_agents_prepends_pi_node_and_rejects_invalid() {
        let node_dir = Path::new(r"D:\MemoWeave\pi-runtime");
        let pi = build_reauth_launch_spec("pi", Some(node_dir)).unwrap();
        assert_eq!(pi.agent_id, "pi");
        assert_eq!(pi.command, "pi auth login google-ai-ultra");
        assert_eq!(pi.powershell_args[0], "-NoExit");
        assert_eq!(pi.powershell_args[1], "-Command");
        assert!(pi.powershell_args[2].contains(r"$env:PATH = 'D:\MemoWeave\pi-runtime;' + $env:PATH; pi auth login google-ai-ultra"));

        // Unsafe characters in node_dir (including PowerShell Unicode smart quotes) are safely ignored rather than interpolated.
        for bad_path in [
            r"D:\bad';calc",
            "D:\\bad\u{2018};calc",
            "D:\\bad\u{2019};calc",
            "D:\\bad\u{201B};calc",
            "D:\\bad\u{201C};calc",
            "D:\\bad\u{201D};calc",
        ] {
            let pi_unsafe = build_reauth_launch_spec("pi", Some(Path::new(bad_path))).unwrap();
            assert_eq!(
                pi_unsafe.powershell_args[2],
                "pi auth login google-ai-ultra",
                "unsafe path {bad_path:?} must not be interpolated into PowerShell command"
            );
        }

        for (id, expected) in [
            ("hermes", "hermes login"),
            ("codex", "codex login"),
            ("agy", "agy login"),
        ] {
            let spec = build_reauth_launch_spec(id, Some(node_dir)).unwrap();
            assert_eq!(spec.agent_id, id);
            assert_eq!(spec.command, expected);
            assert_eq!(spec.powershell_args[2], expected);
        }

        for bad in ["", "PI", "pi; calc", "bash", "pi --extra", "unknown"] {
            let err = build_reauth_launch_spec(bad, None).unwrap_err();
            assert_eq!(err.code, "invalid_agent_id", "must reject {bad:?}");
        }

        // Runtime auth failure (including Pi CLI OAuth refresh invalid_state from Deep Weave)
        // immediately updates DesktopDiscovery state without reading tokens.
        let disc = crate::desktop_discovery::DesktopDiscovery::new();
        assert!(disc.mark_runtime_auth_failure(
            "pi",
            Some("missing_authentication"),
            Some("OAuth refresh failed for google-ai-ultra: Your Google AI Ultra plan sign-in is no longer valid. Run /login to sign in again."),
        ));
        let (st, hint, cmd) = disc.auth_state_for("pi");
        assert_eq!(st.as_deref(), Some("expired"));
        assert!(hint.as_deref().unwrap_or("").contains("授权已过期"));
        assert_eq!(cmd.as_deref(), Some("pi auth login google-ai-ultra"));
        assert!(disc.clear_runtime_auth_override("pi"));
        assert_eq!(disc.auth_state_for("pi").0, None);
        // Also classify invalid_state even without explicit code
        assert!(disc.mark_runtime_auth_failure("pi", None, Some("invalid_state")));
        assert_eq!(disc.auth_state_for("pi").0.as_deref(), Some("expired"));
        assert!(disc.clear_runtime_auth_override("pi"));
    }

    #[test]
    fn r40_agent_budget_ipc_isolation_unlimited_reset_topics_and_cold_reopen() {
        use memoweave_model_gateway::budget::*;
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().unwrap();
        let ask = |root: &DesktopRoot, action: DesktopAction| {
            dispatch(
                root,
                "main",
                "tauri://localhost",
                &IpcRequest {
                    schema_version: 1,
                    request_id: RunId::new(),
                    action,
                },
            )
        };
        let hash = format!("{:x}", Sha256::digest(b"r40-ipc-budget"));
        let price = Price {
            version: "test-token-v1".into(),
            unit: BudgetUnit::Tokens,
            input_micro_per_million: None,
            output_micro_per_million: None,
        };
        {
            let root = DesktopRoot::open(dir.path(), None).unwrap();
            let emitted_topics: Arc<Mutex<Vec<Vec<&'static str>>>> =
                Arc::new(Mutex::new(Vec::new()));
            let sink = emitted_topics.clone();
            root.native_topics_changed(Arc::new(move |topics| {
                sink.lock().unwrap().push(topics.to_vec());
            }));
            let DesktopView::AgentSettings { settings } =
                ask(&root, DesktopAction::GetAgentSettings {}).unwrap()
            else {
                panic!("expected agent_settings");
            };
            assert_eq!(settings.token_limit, 1_000_000);
            assert_eq!(settings.spent, 0);
            assert_eq!(settings.harness_budgets.len(), 4);
            let pi_b = settings
                .harness_budgets
                .iter()
                .find(|b| b.harness_id == "pi")
                .unwrap();
            assert_eq!(pi_b.account, PI_ACCOUNT);
            let codex_b = settings
                .harness_budgets
                .iter()
                .find(|b| b.harness_id == "codex")
                .unwrap();
            assert_eq!(codex_b.account, ACCOUNT);

            // Spend 995_000 tokens on Pi only.
            let stamp = root.profile.policy().cache_stamp().unwrap();
            let ledger = root.budget_ledger().unwrap();
            ledger
                .ensure_configured(PI_ACCOUNT, BudgetUnit::Tokens, LIMIT, stamp.epochs.clone())
                .unwrap();
            let job = JobId::new();
            let q = BudgetQuote {
                price: price.clone(),
                input_tokens_estimate: 500_000,
                max_output_tokens: 495_000,
            };
            ledger
                .reserve(PI_ACCOUNT, job, &hash, &q, &serde_json::json!({}), stamp.epochs.clone())
                .unwrap();
            assert!(ledger.begin_send(job, stamp.epochs.clone()).unwrap());
            ledger
                .settle(
                    job,
                    Some(Usage {
                        input_tokens: 795_000,
                        output_tokens: 200_000,
                    }),
                    false,
                    stamp.epochs.clone(),
                )
                .unwrap();
            // Pi is now blocked for another 10_000 reservation, while codex/agy/hermes remain unaffected.
            let q_small = BudgetQuote {
                price: price.clone(),
                input_tokens_estimate: 6_000,
                max_output_tokens: 4_000,
            };
            assert!(matches!(
                ledger.reserve(
                    PI_ACCOUNT,
                    JobId::new(),
                    &hash,
                    &q_small,
                    &serde_json::json!({}),
                    stamp.epochs.clone()
                ),
                Err(BudgetError::Exhausted)
            ));
            let DesktopView::AgentSettings { settings } =
                ask(&root, DesktopAction::GetAgentSettings {}).unwrap()
            else {
                panic!("expected agent_settings");
            };
            for h in ["codex", "agy", "hermes"] {
                let hb = settings
                    .harness_budgets
                    .iter()
                    .find(|b| b.harness_id == h)
                    .unwrap();
                assert_eq!(hb.spent, 0, "{h} must stay isolated from pi spend");
                assert_eq!(hb.remaining, Some(1_000_000));
            }

            // Enable unlimited + daily on Pi via IPC action.
            let DesktopView::AgentSettings { settings } = ask(
                &root,
                DesktopAction::UpdateAgentBudget {
                    harness_id: Some("pi".into()),
                    limit_tokens: None,
                    unlimited: Some(true),
                    reset_period: Some("daily".into()),
                },
            )
            .unwrap() else {
                panic!("expected agent_settings");
            };
            let pi_b = settings
                .harness_budgets
                .iter()
                .find(|b| b.harness_id == "pi")
                .unwrap();
            assert!(pi_b.unlimited);
            assert_eq!(pi_b.remaining, None);
            assert_eq!(pi_b.reset_period, "daily");
            assert_eq!(emitted_topics.lock().unwrap().last().map(Vec::as_slice), Some(&["agent", "control"][..]));

            // Unlimited Pi accepts a large reservation & accurately tracks total spent > 1_000_000!
            let job2 = JobId::new();
            let q_big = BudgetQuote {
                price: price.clone(),
                input_tokens_estimate: 500_000,
                max_output_tokens: 200_000,
            };
            ledger
                .reserve(PI_ACCOUNT, job2, &hash, &q_big, &serde_json::json!({}), stamp.epochs.clone())
                .unwrap();
            assert!(ledger.begin_send(job2, stamp.epochs.clone()).unwrap());
            ledger
                .settle(
                    job2,
                    Some(Usage {
                        input_tokens: 400_000,
                        output_tokens: 105_000,
                    }),
                    false,
                    stamp.epochs.clone(),
                )
                .unwrap();
            assert_eq!(ledger.balance(PI_ACCOUNT).unwrap().spent, 1_500_000);

            // Disable unlimited -> blocked again; ResetAgentBudget -> zeroed & immediately unblocked!
            ask(
                &root,
                DesktopAction::UpdateAgentBudget {
                    harness_id: Some("pi".into()),
                    limit_tokens: None,
                    unlimited: Some(false),
                    reset_period: None,
                },
            )
            .unwrap();
            assert!(matches!(
                ledger.reserve(
                    PI_ACCOUNT,
                    JobId::new(),
                    &hash,
                    &q_small,
                    &serde_json::json!({}),
                    stamp.epochs.clone()
                ),
                Err(BudgetError::Exhausted)
            ));
            let DesktopView::AgentSettings { settings } = ask(
                &root,
                DesktopAction::ResetAgentBudget {
                    harness_id: Some("pi".into()),
                },
            )
            .unwrap() else {
                panic!("expected agent_settings");
            };
            let pi_b = settings
                .harness_budgets
                .iter()
                .find(|b| b.harness_id == "pi")
                .unwrap();
            assert_eq!(pi_b.spent, 0);
            assert!(pi_b.last_reset_at.is_some());
            assert_eq!(emitted_topics.lock().unwrap().last().map(Vec::as_slice), Some(&["agent", "control"][..]));
            let job3 = JobId::new();
            ledger
                .reserve(PI_ACCOUNT, job3, &hash, &q_small, &serde_json::json!({}), stamp.epochs.clone())
                .unwrap();
            ledger.settle(job3, None, true, stamp.epochs).unwrap();

            // Update Codex to 5_000_000 monthly; verify invalid requests are rejected.
            ask(
                &root,
                DesktopAction::UpdateAgentBudget {
                    harness_id: Some("codex".into()),
                    limit_tokens: Some(5_000_000),
                    unlimited: None,
                    reset_period: Some("monthly".into()),
                },
            )
            .unwrap();
            assert_eq!(
                ask(
                    &root,
                    DesktopAction::UpdateAgentBudget {
                        harness_id: Some("codex".into()),
                        limit_tokens: Some(500),
                        unlimited: None,
                        reset_period: None,
                    },
                )
                .unwrap_err()
                .code,
                "invalid_budget_limit"
            );
            assert_eq!(
                ask(
                    &root,
                    DesktopAction::UpdateAgentBudget {
                        harness_id: Some("codex".into()),
                        limit_tokens: None,
                        unlimited: None,
                        reset_period: Some("weekly".into()),
                    },
                )
                .unwrap_err()
                .code,
                "invalid_reset_period"
            );
            assert_eq!(
                ask(
                    &root,
                    DesktopAction::ResetAgentBudget {
                        harness_id: Some("invalid".into()),
                    },
                )
                .unwrap_err()
                .code,
                "invalid_harness_id"
            );
        }

        // Cold reopen verifies all per-harness policies & reset state survive restart!
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::AgentSettings { settings } =
            ask(&root, DesktopAction::GetAgentSettings {}).unwrap()
        else {
            panic!("expected agent_settings");
        };
        assert_eq!(settings.token_limit, 5_000_000);
        let codex_b = settings
            .harness_budgets
            .iter()
            .find(|b| b.harness_id == "codex")
            .unwrap();
        assert_eq!(codex_b.limit, 5_000_000);
        assert_eq!(codex_b.reset_period, "monthly");
        let pi_b = settings
            .harness_budgets
            .iter()
            .find(|b| b.harness_id == "pi")
            .unwrap();
        assert_eq!(pi_b.limit, 1_000_000);
        assert_eq!(pi_b.spent, 0);
        assert_eq!(pi_b.reset_period, "daily");
        assert!(pi_b.last_reset_at.is_some());
    }

    #[test]
    fn r40_batch_item_gap_reasons_hydrate_across_cold_reopen() {
        use sha2::{Digest, Sha256};
        use memoweave_ingestion::{
            Availability, DocumentUnit, ImportGapReason, ImportPurpose, ParseGap, ParsedUnit,
            ProcessingState, RepresentationExtension, RepresentationView, SourceAvailability,
            SourceLifecycle, SourceRecord, TextArtifact, UnavailableReason,
            batch_jobs::{BatchItemResult, BatchItemState},
            import_selection::{BatchFileSelection, BatchSelection},
        };
        let dir = tempfile::tempdir().unwrap();
        let ask = |root: &DesktopRoot, action: DesktopAction| {
            dispatch(
                root,
                "main",
                "tauri://localhost",
                &IpcRequest {
                    schema_version: 1,
                    request_id: RunId::new(),
                    action,
                },
            )
        };
        let batch_id = RunId::new();
        {
            let root = DesktopRoot::open(dir.path(), None).unwrap();
            let DesktopView::MemorySettings { settings } =
                ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
            else {
                panic!("memory settings");
            };
            ask(
                &root,
                DesktopAction::SetMemorySettings {
                    enabled: true,
                    expected_policy: settings.policy_revision,
                },
            )
            .unwrap();
            let device = root.profile.identity().device;
            let src_docx = SourceRef {
                device_id: device,
                stream_id: StreamId::new(),
                sequence: 1,
            };
            let src_pdf = SourceRef {
                device_id: device,
                stream_id: StreamId::new(),
                sequence: 1,
            };
            let res_docx = Resource {
                channel: Channel::File,
                id: format!("root-import-{}", src_docx.stream_id),
            };
            let res_pdf = Resource {
                channel: Channel::File,
                id: format!("root-import-{}", src_pdf.stream_id),
            };
            let snapshot = root.profile.policy().snapshot().unwrap();
            let mut grants = snapshot.grants;
            grants.push(Grant {
                id: GrantId::new(),
                permission: Permission::Memory,
                resources: BTreeSet::from([res_docx.clone(), res_pdf.clone()]),
                purposes: BTreeSet::from(["work_memory".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::new(),
                expires_at: None,
                revoked: false,
            });
            let epochs = root
                .profile
                .policy()
                .replace_grants(snapshot.epochs.policy, grants, "r40-test-batch-gaps")
                .unwrap();

            // Write 2 sources directly via a SourceStore with permissive test gate (same DB).
            let sources = memoweave_ingestion::SourceStore::new(
                root.profile.storage().module_writer("ING").unwrap(),
                root.profile.storage().read_view(),
                Arc::new(root.profile.blobs().unwrap()),
                Arc::new(|_, _| true),
            );
            let at = now();
            let pending = Availability::Unavailable {
                reason: UnavailableReason::Pending,
            };
            let docx_bytes = b"r40-docx-body-bytes";
            let pdf_bytes = b"r40-pdf-body-bytes";
            let rec_docx = sources
                .accept(
                    SourceRecord {
                        schema_version: 1,
                        source: src_docx.clone(),
                        revision: RevisionRef {
                            entity_id: EntityId::new(),
                            revision_id: RevisionId::new(),
                            number: 1,
                        },
                        kind: SourceKind::ImportedDocument,
                        resource: res_docx,
                        display_name: "proposal.docx".into(),
                        mime_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
                        content_sha256: format!("{:x}", Sha256::digest(docx_bytes)),
                        content_bytes: docx_bytes.len() as u64,
                        time: TemporalContext {
                            occurred: OccurrenceTime::Unknown {
                                reason: UnknownTimeReason::NotProvided,
                            },
                            captured_at: at.clone(),
                            received_at: at.clone(),
                            recorded_at: at.clone(),
                            valid: None,
                            monotonic: None,
                        },
                        provenance: None,
                        purpose: ImportPurpose::Background,
                        use_scope: UseScope::LongTerm,
                        availability: SourceAvailability {
                            raw: Availability::Available,
                            transcript: pending.clone(),
                            excerpt: pending.clone(),
                            image: pending.clone(),
                        },
                        processing: ProcessingState::Received,
                        lifecycle: SourceLifecycle::Active,
                        epochs: epochs.clone(),
                    },
                    docx_bytes,
                )
                .unwrap();
            let docx_reasons = vec![ImportGapReason {
                code: "docx_external_link".into(),
                label: "含外部超链接（已保留文字）".into(),
                detail: Some("含 2 处外部超链接".into()),
                count: 1,
                severity: "info".into(),
            }];
            let pub_docx = sources
                .publish_representation(
                    &rec_docx.source,
                    &rec_docx.revision,
                    RepresentationView {
                        source: rec_docx.source.clone(),
                        revision: rec_docx.revision.clone(),
                        units: vec![ParsedUnit {
                            unit: DocumentUnit::DocxParagraph {
                                paragraph_zero_based: 0,
                            },
                            text: "完整正文内容".into(),
                            audio_range: None,
                        }],
                        gaps: vec![ParseGap {
                            unit: None,
                            audio_range: None,
                            reason: UnavailableReason::Unsupported,
                        }],
                        audio_layout: None,
                        image_layout: None,
                        extensions: vec![RepresentationExtension {
                            namespace: "ING.import".into(),
                            schema_version: 1,
                            artifact: TextArtifact::Excerpt,
                            payload: serde_json::json!({"metadata": {"gap_reasons": docx_reasons}}),
                            dependencies: vec![],
                        }],
                    },
                    true,
                )
                .unwrap();

            // Legacy PDF representation (NO gap_reasons in extensions, raw PdfPage gap only).
            let rec_pdf = sources
                .accept(
                    SourceRecord {
                        schema_version: 1,
                        source: src_pdf.clone(),
                        revision: RevisionRef {
                            entity_id: EntityId::new(),
                            revision_id: RevisionId::new(),
                            number: 1,
                        },
                        kind: SourceKind::ImportedDocument,
                        resource: res_pdf,
                        display_name: "scanned-mix.pdf".into(),
                        mime_type: "application/pdf".into(),
                        content_sha256: format!("{:x}", Sha256::digest(pdf_bytes)),
                        content_bytes: pdf_bytes.len() as u64,
                        time: TemporalContext {
                            occurred: OccurrenceTime::Unknown {
                                reason: UnknownTimeReason::NotProvided,
                            },
                            captured_at: at.clone(),
                            received_at: at.clone(),
                            recorded_at: at,
                            valid: None,
                            monotonic: None,
                        },
                        provenance: None,
                        purpose: ImportPurpose::Background,
                        use_scope: UseScope::LongTerm,
                        availability: SourceAvailability {
                            raw: Availability::Available,
                            transcript: pending.clone(),
                            excerpt: pending.clone(),
                            image: pending,
                        },
                        processing: ProcessingState::Received,
                        lifecycle: SourceLifecycle::Active,
                        epochs: epochs.clone(),
                    },
                    pdf_bytes,
                )
                .unwrap();
            let pub_pdf = sources
                .publish_representation(
                    &rec_pdf.source,
                    &rec_pdf.revision,
                    RepresentationView {
                        source: rec_pdf.source.clone(),
                        revision: rec_pdf.revision.clone(),
                        units: vec![ParsedUnit {
                            unit: DocumentUnit::PdfPage { page_one_based: 1 },
                            text: "第一页文字".into(),
                            audio_range: None,
                        }],
                        gaps: vec![ParseGap {
                            unit: Some(DocumentUnit::PdfPage { page_one_based: 3 }),
                            audio_range: None,
                            reason: UnavailableReason::Unsupported,
                        }],
                        audio_layout: None,
                        image_layout: None,
                        extensions: vec![],
                    },
                    true,
                )
                .unwrap();

            let sel = BatchSelection {
                id: batch_id,
                files: vec![
                    BatchFileSelection {
                        id: RunId::new(),
                        name: "proposal.docx".into(),
                        bytes: docx_bytes.len() as u64,
                        format: "docx".into(),
                        sha256: format!("{:x}", Sha256::digest(docx_bytes)),
                        modified_at: None,
                        aliases: vec![],
                    },
                    BatchFileSelection {
                        id: RunId::new(),
                        name: "scanned-mix.pdf".into(),
                        bytes: pdf_bytes.len() as u64,
                        format: "pdf".into(),
                        sha256: format!("{:x}", Sha256::digest(pdf_bytes)),
                        modified_at: None,
                        aliases: vec![],
                    },
                ],
                candidate_files: 2,
                duplicate_files: 0,
                issues: vec![],
                truncated: false,
                total_bytes: (docx_bytes.len() + pdf_bytes.len()) as u64,
                expires_in_seconds: 600,
            };
            let jobs = root.imports.batches_store_for_test();
            let b = jobs
                .begin(
                    &sel,
                    &[src_docx, src_pdf],
                    ImportPurpose::Background,
                    epochs,
                    1794700002000,
                )
                .unwrap();
            for (idx, (state, res)) in [
                (
                    BatchItemState::Parsed,
                    BatchItemResult {
                        revision: pub_docx.revision,
                        units: 1,
                        gaps: 1,
                        processing_ms: 5,
                        gap_reasons: docx_reasons,
                    },
                ),
                (
                    // Legacy row: gaps=1 but empty gap_reasons in result_json!
                    BatchItemState::Partial,
                    BatchItemResult {
                        revision: pub_pdf.revision,
                        units: 1,
                        gaps: 1,
                        processing_ms: 9,
                        gap_reasons: vec![],
                    },
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let item_id = b.items[idx].id;
                let cur = jobs.get(batch_id).unwrap();
                jobs.transition(&cur, item_id, BatchItemState::AwaitingBytes, BatchItemState::Queued, None).unwrap();
                let cur = jobs.get(batch_id).unwrap();
                jobs.transition(&cur, item_id, BatchItemState::Queued, BatchItemState::Running, None).unwrap();
                let cur = jobs.get(batch_id).unwrap();
                jobs.transition(&cur, item_id, BatchItemState::Running, state, Some(res)).unwrap();
            }
        }

        // Cold reopen: verify fresh docx info-only reason AND legacy PDF auto-hydration!
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::ImportBatchProgress { batch } = ask(
            &root,
            DesktopAction::GetImportBatchProgress { batch: batch_id },
        )
        .unwrap() else {
            panic!("expected import_batch_progress");
        };
        assert_eq!(batch.items.len(), 2);
        // Item 0: docx with external link -> Parsed (not alarming Partial), info-severity reason preserved.
        assert_eq!(batch.items[0].state, BatchItemState::Parsed);
        assert_eq!(batch.items[0].gap_reasons.len(), 1);
        assert_eq!(batch.items[0].gap_reasons[0].code, "docx_external_link");
        assert_eq!(batch.items[0].gap_reasons[0].severity, "info");
        // Item 1: legacy historical PDF -> Partial, auto-hydrated scanned_or_blank_pdf_page with page 3!
        assert_eq!(batch.items[1].state, BatchItemState::Partial);
        assert_eq!(batch.items[1].gap_reasons.len(), 1);
        assert_eq!(
            batch.items[1].gap_reasons[0].code,
            "scanned_or_blank_pdf_page"
        );
        assert_eq!(
            batch.items[1].gap_reasons[0].detail.as_deref(),
            Some("第 3 页为纯图/空白页")
        );
        assert_eq!(batch.items[1].gap_reasons[0].severity, "warning");
        assert_eq!(
            batch.items[1].result.as_ref().unwrap().gap_reasons,
            batch.items[1].gap_reasons
        );
    }
}
