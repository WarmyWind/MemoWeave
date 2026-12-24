//! Control intent and observation are separate. This path never takes a model or database lock.
use memoweave_domain::{BootId, MAX_WIRE_INTEGER, RunId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesiredState {
    Active,
    Paused,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ObservedState {
    Active,
    Paused,
    Stopped,
    Unavailable,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ControlIntent {
    pub controller_boot: BootId,
    pub operation_id: RunId,
    pub source_id: String,
    pub version: u64,
    pub desired: DesiredState,
    pub issued_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ControlAck {
    pub controller_boot: BootId,
    pub source_id: String,
    pub version: u64,
    pub observed: ObservedState,
    pub error_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SourceState {
    pub controller_boot: BootId,
    pub source_id: String,
    pub local: bool,
    pub control_version: u64,
    pub desired: DesiredState,
    pub observed: ObservedState,
    pub acknowledged_version: Option<u64>,
    pub last_received_at_ms: Option<u64>,
    pub error_key: Option<String>,
}

impl SourceState {
    pub fn pending(&self) -> bool {
        self.acknowledged_version != Some(self.control_version)
    }
    pub fn effective_observation(&self, now_ms: u64, timeout_ms: u64) -> ObservedState {
        if self
            .last_received_at_ms
            .is_none_or(|last| now_ms.saturating_sub(last) > timeout_ms)
        {
            ObservedState::Unknown
        } else {
            self.observed
        }
    }
    pub fn confirmed_active(&self, now_ms: u64) -> bool {
        self.desired == DesiredState::Active
            && !self.pending()
            && self.error_key.is_none()
            && self.effective_observation(now_ms, 15_000) == ObservedState::Active
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error("unknown source")]
    UnknownSource,
    #[error("control version exhausted")]
    Exhausted,
    #[error("duplicate source registration")]
    DuplicateSource,
    #[error("invalid source identity")]
    InvalidSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GlobalControl {
    PauseCapture,
    ResumeCapture,
    StopExecution { run_id: RunId },
    EmergencyStop,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ControlEffects {
    pub capture_intents: Vec<ControlIntent>,
    pub stop_run: Option<RunId>,
    pub stop_all_execution: bool,
    pub block_new_processing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ControlContract {
    pub state: SourceState,
    pub intent: ControlIntent,
    pub acknowledgement: ControlAck,
    pub global: GlobalControl,
    pub effects: ControlEffects,
}

#[derive(Default)]
pub struct ControlBook {
    sources: BTreeMap<String, SourceState>,
    ignored_acks: u64,
    controller_boot: BootId,
}
impl ControlBook {
    pub fn register(&mut self, id: &str, local: bool) -> Result<(), ControlError> {
        if id.is_empty() || id.len() > 256 {
            return Err(ControlError::InvalidSource);
        }
        if self.sources.contains_key(id) {
            return Err(ControlError::DuplicateSource);
        }
        self.sources.insert(
            id.into(),
            SourceState {
                controller_boot: self.controller_boot,
                source_id: id.into(),
                local,
                control_version: 1,
                desired: DesiredState::Stopped,
                observed: ObservedState::Unknown,
                acknowledged_version: None,
                last_received_at_ms: None,
                error_key: None,
            },
        );
        Ok(())
    }
    pub fn issue(
        &mut self,
        id: &str,
        desired: DesiredState,
        now_ms: u64,
    ) -> Result<ControlIntent, ControlError> {
        let state = self
            .sources
            .get_mut(id)
            .ok_or(ControlError::UnknownSource)?;
        if state.control_version >= MAX_WIRE_INTEGER {
            return Err(ControlError::Exhausted);
        }
        state.control_version += 1;
        state.desired = desired;
        state.error_key = None;
        // Do not rewrite observed state or invent an ACK when a user clicks.
        Ok(ControlIntent {
            controller_boot: self.controller_boot,
            operation_id: RunId::new(),
            source_id: id.into(),
            version: state.control_version,
            desired,
            issued_at_ms: now_ms,
        })
    }
    pub fn acknowledge(&mut self, ack: ControlAck, received_ms: u64) -> Result<bool, ControlError> {
        let state = self
            .sources
            .get_mut(&ack.source_id)
            .ok_or(ControlError::UnknownSource)?;
        if ack.controller_boot != self.controller_boot
            || ack.version != state.control_version
            || state
                .last_received_at_ms
                .is_some_and(|last| received_ms < last)
        {
            self.ignored_acks += 1;
            return Ok(false);
        }
        state.acknowledged_version = Some(ack.version);
        state.observed = ack.observed;
        state.last_received_at_ms = Some(received_ms);
        state.error_key = ack.error_key;
        Ok(true)
    }
    pub fn source(&self, id: &str) -> Option<&SourceState> {
        self.sources.get(id)
    }
    pub fn all_sources(&self) -> impl Iterator<Item = &SourceState> {
        self.sources.values()
    }
    pub fn ignored_acks(&self) -> u64 {
        self.ignored_acks
    }
    pub fn pause_all(&mut self, now_ms: u64) -> Result<Vec<ControlIntent>, ControlError> {
        let ids: Vec<_> = self
            .sources
            .values()
            .filter(|s| s.desired == DesiredState::Active)
            .map(|s| s.source_id.clone())
            .collect();
        ids.into_iter()
            .map(|id| self.issue(&id, DesiredState::Paused, now_ms))
            .collect()
    }
    pub fn resume_paused(&mut self, now_ms: u64) -> Result<Vec<ControlIntent>, ControlError> {
        let ids: Vec<_> = self
            .sources
            .values()
            .filter(|s| s.desired == DesiredState::Paused)
            .map(|s| s.source_id.clone())
            .collect();
        ids.into_iter()
            .map(|id| self.issue(&id, DesiredState::Active, now_ms))
            .collect()
    }
    pub fn global(
        &mut self,
        command: GlobalControl,
        now_ms: u64,
    ) -> Result<ControlEffects, ControlError> {
        let mut effects = ControlEffects {
            capture_intents: vec![],
            stop_run: None,
            stop_all_execution: false,
            block_new_processing: false,
        };
        match command {
            GlobalControl::PauseCapture => effects.capture_intents = self.pause_all(now_ms)?,
            GlobalControl::ResumeCapture => effects.capture_intents = self.resume_paused(now_ms)?,
            GlobalControl::StopExecution { run_id } => effects.stop_run = Some(run_id),
            GlobalControl::EmergencyStop => {
                let ids: Vec<_> = self.sources.keys().cloned().collect();
                for id in ids {
                    effects
                        .capture_intents
                        .push(self.issue(&id, DesiredState::Stopped, now_ms)?);
                }
                effects.stop_all_execution = true;
                effects.block_new_processing = true;
            }
        }
        Ok(effects)
    }
    /// Restored preferences retain target intent, but every source must be re-observed after restart.
    pub fn restore(states: Vec<SourceState>) -> Self {
        let boot = BootId::new();
        Self {
            sources: states
                .into_iter()
                .map(|mut s| {
                    s.controller_boot = boot;
                    s.observed = ObservedState::Unknown;
                    s.acknowledged_version = None;
                    s.last_received_at_ms = None;
                    (s.source_id.clone(), s)
                })
                .collect(),
            ignored_acks: 0,
            controller_boot: boot,
        }
    }
}
