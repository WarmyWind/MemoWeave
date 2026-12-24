//! Readiness of the native owners using the same gates as their entry points.
use super::*;
use CapabilityState::*;

fn component(state: &str) -> CapabilityState {
    match state {
        "ready" => Ready,
        "checking" | "loading" => Checking,
        "not_configured" => NeedsSetup,
        _ => Unavailable,
    }
}

fn capture(source: Readiness) -> CapabilityState {
    match source {
        Readiness::Ready => Ready,
        Readiness::NotReady => Inactive,
        Readiness::Paused => Paused,
        Readiness::WaitingAck => Checking,
        Readiness::Failed => Unavailable,
    }
}

impl DesktopRoot {
    pub(super) fn capability_snapshot(&self) -> Result<DesktopView, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        let epoch_ready = stamp.epochs.deletion == self.lifecycle.deletion_epoch();
        let memory_read = epoch_ready && self.profile.memory_allowed(Stage::QueryDisplay);
        let memory_write = memory_read && self.profile.memory_allowed(Stage::Persist);
        let global_paused = self.controls.blocked();
        let recovery_pending = self.startup_cleanup_pending();
        let draining = self.works.is_draining().map_err(|_| unavailable())?;
        let paused = global_paused || recovery_pending || draining;
        let mut items = Vec::new();
        let mut add = |id: &str, state| {
            items.push(CapabilityStatus {
                id: id.into(),
                state,
            })
        };

        add("local_profile", Ready);
        add(
            "startup_cleanup",
            if recovery_pending { Paused } else { Ready },
        );
        add(
            "managed_lifecycle",
            if self.lifecycle_ready() && epoch_ready {
                Ready
            } else {
                Unavailable
            },
        );
        add(
            "work_memory_read",
            if !epoch_ready {
                Unavailable
            } else if memory_read {
                Ready
            } else {
                NeedsPermission
            },
        );
        let write = if !epoch_ready {
            Unavailable
        } else if paused {
            Paused
        } else if memory_write {
            Ready
        } else {
            NeedsPermission
        };
        add("work_memory_write", write);
        add("report_export", write);
        add(
            "document_parser",
            if paused {
                Paused
            } else if self.imports.ready() {
                Ready
            } else {
                NeedsSetup
            },
        );
        add(
            "local_ocr",
            self.imports
                .image_text_state()
                .map_or(Unavailable, |state| component(&state)),
        );
        add(
            "local_speech_model",
            self.imports
                .speech
                .state()
                .map_or(Unavailable, |state| component(&state)),
        );
        add(
            "active_windows_audio",
            self.audio
                .source_status()
                .map_or(Unavailable, |source| capture(source.state)),
        );
        add(
            "active_window_observation",
            self.screen
                .source_status()
                .map_or(Unavailable, |source| capture(source.state)),
        );

        let phone = match self.phone_sync.settings() {
            Ok(DesktopView::PhoneSyncSettings { settings }) if settings.listener.is_some() => Ready,
            Ok(DesktopView::PhoneSyncSettings { .. }) => Inactive,
            _ => Unavailable,
        };
        add("phone_listener", phone);

        let semantic = match self.semantic.status() {
            Ok(DesktopView::SemanticStatus {
                model_state,
                indexed,
                building,
                ..
            }) if component(&model_state) == Ready => {
                if !memory_read {
                    NeedsPermission
                } else if building {
                    Checking
                } else if indexed {
                    Ready
                } else {
                    Inactive
                }
            }
            Ok(DesktopView::SemanticStatus { model_state, .. }) => component(&model_state),
            _ => Unavailable,
        };
        add("semantic_search", semantic);

        let agent = match self.agent_selection() {
            Ok(DesktopView::AgentSelection {
                switching: true, ..
            }) => Checking,
            Ok(DesktopView::AgentSelection { ready: true, .. }) if paused => Paused,
            Ok(DesktopView::AgentSelection { ready: true, .. }) => Ready,
            Ok(DesktopView::AgentSelection {
                selection,
                configuration_state,
                ..
            }) if selection.choice.is_pi() => match self.llm.snapshot() {
                Ok((settings, runtime, _)) => {
                    if runtime && settings.choice.is_some() {
                        Unavailable
                    } else {
                        NeedsSetup
                    }
                }
                Err(_) => {
                    if configuration_state == "checking" {
                        Checking
                    } else {
                        Unavailable
                    }
                }
            },
            Ok(DesktopView::AgentSelection {
                configuration_state,
                ..
            }) => {
                let component = component(&configuration_state);
                if component == Ready {
                    NeedsPermission
                } else {
                    component
                }
            }
            _ => Unavailable,
        };
        add("selected_agent", agent);

        let task_processing = match self.work.status() {
            Ok(DesktopView::WorkUnderstandingStatus {
                can_process: true, ..
            }) if paused => Paused,
            Ok(DesktopView::WorkUnderstandingStatus {
                can_process: true, ..
            }) => Ready,
            Ok(DesktopView::WorkUnderstandingStatus {
                model_state,
                owner_ready,
                ..
            }) if model_state == "ready" => {
                if paused {
                    Paused
                } else if !owner_ready || !memory_write {
                    NeedsPermission
                } else {
                    Inactive
                }
            }
            Ok(DesktopView::WorkUnderstandingStatus { model_state, .. }) => match model_state.as_str() {
                "needs_permission" => NeedsPermission,
                _ => component(&model_state),
            },
            _ => Unavailable,
        };
        add("local_assignment_analysis", task_processing);

        if !self.profile.policy().cache_is_current(&stamp)
            || epoch_ready != (stamp.epochs.deletion == self.lifecycle.deletion_epoch())
            || global_paused != self.controls.blocked()
            || recovery_pending != self.startup_cleanup_pending()
            || draining != self.works.is_draining().map_err(|_| unavailable())?
        {
            return Err(error(
                "capability_snapshot_changed",
                "本机能力状态已变化，请刷新后核对。",
            ));
        }
        Ok(DesktopView::CapabilitySnapshot {
            schema_version: 1,
            items,
        })
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, sync::mpsc};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        memoweave_desktop::dispatch(
            root,
            "main",
            "tauri://localhost",
            &IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action,
            },
        )
    }

    fn snapshot(root: &DesktopRoot) -> BTreeMap<String, CapabilityState> {
        let DesktopView::CapabilitySnapshot {
            schema_version: 1,
            items,
        } = ask(root, DesktopAction::GetCapabilitySnapshot {}).unwrap()
        else {
            panic!("missing capability snapshot")
        };
        items
            .into_iter()
            .map(|item| (item.id, item.state))
            .collect()
    }

    #[test]
    fn default_root_matches_capability_manifest_and_keeps_unconfigured_routes_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let actual = snapshot(&root);
        let contract: serde_json::Value = serde_json::from_str(include_str!(
            "../../../specs/operations/capability-registry.json"
        ))
        .unwrap();
        let expected: std::collections::BTreeSet<_> = contract["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(expected, actual.keys().map(String::as_str).collect());
        assert_eq!(actual["managed_lifecycle"], Ready);
        assert_eq!(actual["startup_cleanup"], Ready);
        assert_eq!(actual["work_memory_read"], NeedsPermission);
        assert_eq!(actual["document_parser"], NeedsSetup);
        assert_eq!(actual["local_speech_model"], NeedsSetup);
        assert_eq!(actual["selected_agent"], NeedsSetup);
        assert_eq!(actual["phone_listener"], Inactive);
        assert!(ask(&root, DesktopAction::OpenBuiltinSession {}).is_err());
        println!(
            "OPS_CAPABILITIES actual_root=true registered_items={} cold_ports=9 inactive_phone=true agent_unconfigured=true",
            actual.len()
        );
    }

    #[test]
    fn unchecked_model_worker_files_do_not_provide_a_ready_agent() {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(&dir.path().join("profile"), None).unwrap();
        let supplied_runtime = dir.path().join("unchecked-worker");
        std::fs::create_dir(&supplied_runtime).unwrap();
        let supplied_executable = supplied_runtime.join("node.exe");
        std::fs::write(
            &supplied_executable,
            b"evaluation bytes without a validated runtime",
        )
        .unwrap();
        assert!(
            root.configure_pi_connection_runtime(&supplied_runtime, &supplied_executable)
                .is_err()
        );
        let capability = snapshot(&root);
        assert_eq!(capability["selected_agent"], NeedsSetup);
        assert_eq!(capability["managed_lifecycle"], Ready);
        assert!(ask(&root, DesktopAction::OpenBuiltinSession {}).is_err());
        println!(
            "OPS_UNCHECKED_MODEL unverified_raw_files_rejected=true no_agent_session=true managed_lifecycle_still_available=true"
        );
    }

    #[test]
    fn incomplete_durable_cleanup_is_resumed_on_cold_start_before_new_work_and_sync() {
        let directory = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(directory.path(), None).unwrap();
        let before = root.profile.policy().cache_stamp().unwrap().epochs.policy;
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: before,
            },
        )
        .unwrap();
        let at = root.profile.policy().cache_stamp().unwrap().epochs.policy;
        let (evidence, _) = root
            .user_inputs
            .publish("启动恢复验证", at, |_| "受控验证内容".into())
            .unwrap();
        let (entered, active) = mpsc::channel();
        let (release, hold) = mpsc::channel();
        let registry = root.works.clone();
        let work = std::thread::spawn(move || {
            registry.execute(UseScope::LongTerm, Arc::new(|| true), |_| {
                entered.send(()).unwrap();
                hold.recv_timeout(Duration::from_secs(10)).unwrap();
            })
        });
        active.recv_timeout(Duration::from_secs(3)).unwrap();
        let progress = root.delete_source(&evidence.source).unwrap();
        assert!(progress.durable_tombstone && !progress.local_complete);
        assert!(
            root.modules
                .sources
                .resolve(&evidence, &UseScope::LongTerm)
                .is_err()
        );
        release.send(()).unwrap();
        assert!(work.join().unwrap().is_err());
        assert!(
            !root
                .lifecycle
                .progress(progress.operation_id)
                .unwrap()
                .unwrap()
                .local_complete
        );
        drop(root);

        let cold = DesktopRoot::open(directory.path(), None).unwrap();
        let repaired = cold
            .lifecycle
            .progress(progress.operation_id)
            .unwrap()
            .unwrap();
        assert!(repaired.local_complete && repaired.runtime_invalidated);
        assert_eq!(repaired.receipts.len(), 9);
        assert!(
            cold.modules
                .sources
                .resolve(&evidence, &UseScope::LongTerm)
                .is_err()
        );
        let actual = snapshot(&cold);
        assert_eq!(actual["startup_cleanup"], Ready);
        assert_eq!(actual["work_memory_write"], Ready);
        assert_eq!(actual["phone_listener"], Inactive);
        assert!(
            cold.works
                .execute(UseScope::LongTerm, Arc::new(|| true), |_| true)
                .unwrap()
        );
        println!(
            "OPS_COLD_RECOVERY durable_before_exit=true receipts_after_reopen=9 phone_listener_closed_until_explicit_start=true old_source_visible=false new_work_after_cleanup=true"
        );
    }
}
