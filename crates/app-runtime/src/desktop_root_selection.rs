use super::*;
use memoweave_model_gateway::agent_selection::*;
impl DesktopRoot {
    pub(super) fn choice_store(&self) -> Result<&Arc<AgentSelectionStore>, UiError> {
        self.agent_choice.as_ref().ok_or_else(|| {
            error(
                "agent_selection_unavailable",
                "代理选择设置未能读取，请核对本机配置。",
            )
        })
    }
    pub(super) fn ensure_agent_choice(&self, pi: bool) -> Result<(), UiError> {
        if self.agent_switch.try_lock().is_err() {
            // If startup restore is finishing its brief install step, wait briefly before reporting busy.
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            while self.agent_switch.try_lock().is_err() {
                let checking = self
                    .agent_configuration
                    .lock()
                    .is_ok_and(|s| *s == "checking");
                if !checking || std::time::Instant::now() >= deadline {
                    return Err(error("agent_switch_busy", "正在切换代理，请稍后再发送。"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let state = self.choice_store()?.snapshot().map_err(|_| unavailable())?;
        if state.choice.is_pi() != pi {
            return Err(error(
                "agent_not_selected",
                "这不是当前选择的代理，请刷新会话。",
            ));
        }
        Ok(())
    }
    pub(super) fn load_harness_tuning_prefs(
        &self,
    ) -> std::collections::BTreeMap<String, HarnessTuningPref> {
        let Ok(doc) = self
            .profile
            .protected_document("external-harness-prefs.aead", "desktop-harness-prefs-v1")
        else {
            return Default::default();
        };
        match doc.read() {
            Ok(Some(bytes)) => serde_json::from_slice(&bytes).unwrap_or_default(),
            _ => Default::default(),
        }
    }
    pub(super) fn save_harness_tuning_pref(&self, harness_id: &str, binding: &CodexBinding) {
        let mut map = self.load_harness_tuning_prefs();
        map.insert(
            harness_id.to_owned(),
            HarnessTuningPref {
                provider: Some(binding.provider.clone()).filter(|s| !s.is_empty()),
                model: Some(binding.model.clone()).filter(|s| !s.is_empty()),
                reasoning: binding.reasoning.clone().filter(|s| !s.is_empty()),
            },
        );
        if let Ok(doc) = self
            .profile
            .protected_document("external-harness-prefs.aead", "desktop-harness-prefs-v1")
            && let Ok(bytes) = serde_json::to_vec(&map)
        {
            let _ = doc.write(&bytes);
        }
    }
    pub(super) fn agent_selection(&self) -> Result<DesktopView, UiError> {
        let selection = self.choice_store()?.snapshot().map_err(|_| unavailable())?;
        let switching = self.agent_switch.try_lock().is_err();
        let ready = if selection.choice.is_pi() {
            matches!(
                self.pi.status(),
                Ok(DesktopView::BuiltinAgentStatus { ready: true, .. })
            )
        } else {
            self.agent
                .lock()
                .map_err(|_| unavailable())?
                .as_ref()
                .is_some_and(|r| {
                    selection
                        .choice
                        .external_binding()
                        .is_some_and(|(h, binding)| h == r.harness_id && binding == &r.binding)
                        && crate::desktop_agent::allowed(&self.profile, &r.backend.model_provider)
                })
        };
        Ok(DesktopView::AgentSelection {
            selection,
            ready: ready && !switching,
            switching,
            configuration_state: self
                .agent_configuration
                .lock()
                .map_err(|_| unavailable())?
                .to_string(),
            harness_prefs: self.load_harness_tuning_prefs(),
        })
    }
    pub(super) fn select_agent(
        &self,
        expected: u64,
        backend: &str,
        digest: Option<&str>,
        reasoning: Option<&str>,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        let _switch = self
            .agent_switch
            .try_lock()
            .map_err(|_| error("agent_switch_busy", "已有代理切换在处理。"))?;
        let norm_opt = |v: Option<&str>| -> Result<Option<String>, UiError> {
            match v.map(str::trim) {
                None | Some("") => Ok(None),
                Some(s) if s.len() <= 256 && !s.chars().any(char::is_control) => {
                    Ok(Some(s.to_owned()))
                }
                _ => Err(error("invalid_request", "代理参数格式无效。")),
            }
        };
        let reasoning = norm_opt(reasoning)?.map(|s| s.to_ascii_lowercase());
        if let Some(r) = reasoning.as_deref()
            && !valid_reasoning_level(r)
        {
            return Err(error("invalid_request", "不支持的思考深度等级。"));
        }
        let provider_override = norm_opt(provider)?;
        let model_override = norm_opt(model)?;
        let has_override =
            reasoning.is_some() || provider_override.is_some() || model_override.is_some();
        let before = self.choice_store()?.snapshot().map_err(|_| unavailable())?;
        if before.revision != expected {
            return Err(error(
                "agent_selection_changed",
                "代理选择已变化，请刷新后重试。",
            ));
        }
        let choice = match backend {
            "builtin_pi" if digest.is_none() && !has_override => AgentChoice::BuiltinPi {},
            "codex" | "agy" | "pi" | "hermes" => {
                let (harness_id, label) = match backend {
                    "agy" => ("agy", "Antigravity CLI"),
                    "pi" => ("pi", "Pi CLI"),
                    "hermes" => ("hermes", "Hermes Agent"),
                    _ => ("codex", "Codex"),
                };
                let is_tunable = matches!(harness_id, "pi" | "hermes");
                if !is_tunable && has_override {
                    return Err(error("invalid_request", "该代理不支持思考深度或模型覆盖参数。"));
                }
                let sha = digest.ok_or_else(|| {
                    error("agent_candidate_required", &format!("请先检测并核对本机 {label}。"))
                })?;
                let base_binding = match self.discovery.external_candidate(harness_id, sha) {
                    Ok(b) => b,
                    Err(err) => {
                        if let Some((prev_h, prev_b)) = before.choice.external_binding()
                            && prev_h == harness_id
                            && prev_b.executable_sha256 == sha
                            && Path::new(&prev_b.executable).is_file()
                        {
                            prev_b.clone()
                        } else {
                            return Err(err);
                        }
                    }
                };
                let mut binding = base_binding;
                let mut allow_recomputed = false;
                if is_tunable {
                    let switching_from_other = before.choice.harness_id() != Some(harness_id);
                    let saved_pref = if switching_from_other {
                        self.load_harness_tuning_prefs().remove(harness_id)
                    } else {
                        None
                    };
                    let eff_provider = provider_override.as_ref().or_else(|| saved_pref.as_ref().and_then(|p| p.provider.as_ref()));
                    let eff_model = model_override.as_ref().or_else(|| saved_pref.as_ref().and_then(|p| p.model.as_ref()));
                    let eff_reasoning = reasoning.or_else(|| saved_pref.as_ref().and_then(|p| p.reasoning.clone()));
                    if let Some(p) = eff_provider
                        && *p != binding.provider
                    {
                        binding.provider = p.clone();
                        allow_recomputed = true;
                    }
                    if let Some(m) = eff_model
                        && *m != binding.model
                    {
                        binding.model = m.clone();
                        allow_recomputed = true;
                    }
                    if eff_reasoning != binding.reasoning {
                        binding.reasoning = eff_reasoning;
                        allow_recomputed = true;
                    }
                    binding.validate_for(harness_id).map_err(|_| unavailable())?;
                }
                let (root, python) = self.discovery.runtime_paths()?;
                let reuse_binding = self
                    .agent
                    .lock()
                    .map_err(|_| unavailable())?
                    .as_ref()
                    .filter(|r| {
                        r.harness_id == harness_id
                            && r.binding.executable == binding.executable
                            && r.binding.executable_sha256 == binding.executable_sha256
                            && r.binding.harness_version == binding.harness_version
                            && r.binding.protocol_sha256 == binding.protocol_sha256
                            && r.binding.provider == binding.provider
                            && r.binding.model == binding.model
                            && r.binding.reasoning == binding.reasoning
                            && (allow_recomputed
                                || r.binding.configuration_sha256 == binding.configuration_sha256)
                    })
                    .map(|r| r.binding.clone());
                let final_binding = if let Some(reused) = reuse_binding {
                    crate::desktop_agent::DesktopAgent::verify_binding(
                        &root,
                        &python,
                        harness_id,
                        &reused,
                    )?;
                    reused
                } else {
                    let runtime =
                        crate::desktop_agent::DesktopAgent::open_bound_harness_with_retry_opts(
                            &self.profile,
                            self.modules.sources.clone(),
                            &root,
                            python,
                            harness_id,
                            Some(&binding),
                            allow_recomputed,
                        )?;
                    let saved_binding = runtime.binding.clone();
                    // Restore any previously user-approved background consent for the target
                    // provider BEFORE exposing `runtime` via `install_agent` so an active deep
                    // weave never observes a transient unauthorized window mid-switch.
                    self.restore_saved_harness_background_if_eligible(
                        &runtime.backend.model_provider,
                    );
                    self.invalidate_chat()?;
                    self.install_agent(runtime)?;
                    saved_binding
                };
                AgentChoice::from_external(harness_id, final_binding).ok_or_else(unavailable)?
            }
            _ => {
                return Err(error(
                    "agent_adapter_unavailable",
                    "该代理适配器尚未验证，暂不可选择。",
                ));
            }
        };
        if let Some((prev_h, prev_b)) = before.choice.external_binding()
            && matches!(prev_h, "pi" | "hermes")
        {
            self.save_harness_tuning_pref(prev_h, prev_b);
        }
        let saved_view = self.choice_store()?.save(expected, choice).map_err(|_| {
            error(
                "agent_selection_changed",
                "代理选择未能保存，请刷新后核对。",
            )
        })?;
        if let Some((next_h, next_b)) = saved_view.choice.external_binding()
            && matches!(next_h, "pi" | "hermes")
        {
            self.save_harness_tuning_pref(next_h, next_b);
        }
        // Restore previously user-approved background memory consent for the newly selected harness
        // if that exact provider already has active dialog permission and prior explicit consent.
        if backend != "builtin_pi" {
            let active_provider = self
                .agent
                .lock()
                .ok()
                .and_then(|a| a.as_ref().map(|r| r.backend.model_provider.clone()));
            if let Some(prov) = active_provider {
                self.restore_saved_harness_background_if_eligible(&prov);
            }
        }
        if backend == "builtin_pi"
            && let Ok(mut state) = self.agent_configuration.lock()
            && *state == "failed"
        {
            *state = "not_configured";
        }
        self.invalidate_chat()?;
        self.context_builder
            .invalidate()
            .map_err(|_| unavailable())?;
        drop(_switch);
        self.notify_agent_state_changed();
        // Notify any active AI Deep Weave worker so it immediately hands off from the
        // previous agent onto the newly selected backend instead of stalling on the old call.
        self.kb_weave.signal_backend_switched();
        self.agent_selection()
    }

    pub(crate) fn restore_saved_harness_background_if_eligible(&self, provider: &str) -> bool {
        let Some(&(_, wants_bg)) = self.load_harness_auth_prefs().get(provider) else {
            return false;
        };
        if !wants_bg
            || !self.profile.memory_allowed(Stage::QueryDisplay)
            || !crate::desktop_agent::allowed(&self.profile, provider)
            || crate::agent_background::allowed(&self.profile, provider)
        {
            return false;
        }
        let Ok(snapshot) = self.profile.policy().snapshot() else {
            return false;
        };
        let Ok(grants) = crate::agent_background::grants(snapshot.clone(), Some(provider)) else {
            return false;
        };
        self.profile
            .policy()
            .replace_grants(
                snapshot.epochs.policy,
                grants,
                "restore-previously-authorized-harness-background",
            )
            .is_ok()
    }
}
