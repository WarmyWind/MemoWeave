//! Default Root translates actual native owner quiescence into POL receipts.
use super::*;
use memoweave_policy::control_fanout::StopEndpoint;
impl DesktopRoot {
    fn signal_global_stop(&self) -> Result<(), UiError> {
        self.works.suspend().map_err(|_| unavailable())?;
        self.audio.restrict();
        self.screen.restrict();
        self.pi.request_global_stop();
        self.llm.request_global_stop();
        self.kb_weave.signal_stop_nonblocking();
        self.imports.request_global_stop();
        self.phone_sync.cancel_pairing();
        self.phone_sync.restrict_capture();
        Ok(())
    }
    pub(super) fn emergency_stop(&self) -> Result<DesktopView, UiError> {
        let _command = self
            .control_commands
            .try_lock()
            .map_err(|_| error("global_control_busy", "停止或恢复请求正在处理。"))?;
        let request = self.controls.stop();
        if let Ok(tickets) = &request
            && let Some(phone) = tickets
                .iter()
                .find(|ticket| ticket.endpoint == StopEndpoint::Phone)
        {
            self.phone_sync.expect_global_stop(phone.operation);
        }
        self.audio.disarm_proactive();
        self.signal_global_stop()?;
        request?;
        if let Ok((snapshot, _, _)) = self.controls.snapshot() {
            self.clear_capture_pause_for_emergency(snapshot.version);
        } else {
            self.capture_admission.set_capture_paused(false);
        }
        self.notify_control_state_changed();
        self.global_control_status()
    }
    pub(super) fn global_control_status(&self) -> Result<DesktopView, UiError> {
        let mut capture_states = std::collections::BTreeMap::new();
        if self.controls.blocked() {
            // Repeat only cancellation signals which may have encountered a
            // briefly busy owner lock; no native join or model lock is awaited.
            self.controls.while_stopped(|| {
                if self.audio.has_active_stop_targets() {
                    self.audio.restrict();
                }
                if self.screen.has_active_stop_targets() {
                    self.screen.restrict();
                }
                self.pi.request_global_stop();
                self.llm.request_global_stop();
                self.kb_weave.signal_stop_nonblocking();
                self.imports.request_global_stop();
            })?;
            for ticket in self.controls.tickets()? {
                let observation = match ticket.endpoint {
                    StopEndpoint::Microphone | StopEndpoint::ComputerAudio => {
                        let kind = if ticket.endpoint == StopEndpoint::Microphone {
                            AudioInputKind::Microphone
                        } else {
                            AudioInputKind::Computer
                        };
                        self.audio.control_observation(kind).and_then(|o| {
                            capture_states
                                .insert(ticket.endpoint, (ticket.operation, o.input_stopped));
                            o.cleanup_finished.then_some(o.last_sequence)
                        })
                    }
                    StopEndpoint::Screen => self.screen.control_observation(),
                    StopEndpoint::Phone => self.phone_sync.observed_global_stop(ticket.operation),
                    StopEndpoint::Processing => (self
                        .works
                        .active_kind_count(crate::work_registry::WorkKind::Processing)
                        .ok()
                        == Some(0)
                        && self.llm.control_quiescent()
                        && self.imports.control_quiescent())
                    .then_some(None),
                    StopEndpoint::Agent => (self
                        .works
                        .active_kind_count(crate::work_registry::WorkKind::Agent)
                        .ok()
                        == Some(0)
                        && self.pi.control_quiescent())
                    .then_some(None),
                };
                if let Some(sequence) = observation {
                    self.controls.observe(&ticket, sequence)?;
                }
            }
        }
        let (s, persistence, snapshot_revision) = self.controls.snapshot()?;
        Ok(DesktopView::GlobalControl {
            control: GlobalControlStatus {
                snapshot_revision,
                version: s.version,
                requested: s.operation.is_some(),
                blocked: s.blocked,
                local_confirmed: s.local_confirmed,
                persistence: persistence.into(),
                recovery_required: self.controls.recovery_required(),
                phone_paired: self.phone_sync.has_paired_devices(),
                endpoints: s
                    .endpoints
                    .into_iter()
                    .map(|e| GlobalControlEndpoint {
                        id: e.endpoint.id().into(),
                        confirmed: e.confirmed,
                        last_sequence: e.last_sequence,
                        capture_stopped: capture_states
                            .get(&e.endpoint)
                            .filter(|(operation, _)| Some(*operation) == s.operation)
                            .map(|(_, stopped)| *stopped)
                            .or_else(|| {
                                (e.confirmed
                                    && matches!(
                                        e.endpoint,
                                        StopEndpoint::Microphone
                                            | StopEndpoint::ComputerAudio
                                            | StopEndpoint::Screen
                                            | StopEndpoint::Phone
                                    ))
                                .then_some(true)
                            }),
                    })
                    .collect(),
            },
        })
    }
    pub(super) fn resume_global_work(&self, expected: u64) -> Result<DesktopView, UiError> {
        let _command = self
            .control_commands
            .try_lock()
            .map_err(|_| error("global_control_busy", "停止或恢复请求正在处理。"))?;
        if self.controls.recovery_required() {
            return Err(error(
                "global_control_recovery_required",
                "当前停止控制记录需要恢复，新工作保持暂停。",
            ));
        }
        self.global_control_status()?;
        let (current, persistence, _) = self.controls.snapshot()?;
        if current.version != expected
            || persistence != "saved"
            || (!current.local_confirmed && current.blocked)
        {
            return Err(error(
                "global_stop_unconfirmed",
                "控制状态已变化或尚未确认，请核对后重试。",
            ));
        }
        if !current.blocked {
            return self.global_control_status();
        }
        // The capture/IPC latch remains closed until persistence completes.
        // Old permits remain cancelled; no capture route or grant is created.
        self.works
            .resume()
            .map_err(|_| error("global_stop_unconfirmed", "仍有本机工作正在收尾。"))?;
        if !self.controls.resume(expected)? {
            self.works.suspend().map_err(|_| unavailable())?;
            return Err(error(
                "global_stop_unconfirmed",
                "仍有本机工作或停止状态未确认，请稍后再核对。",
            ));
        }
        self.notify_control_state_changed();
        self.global_control_status()
    }
}
