//! One native stop operation with independent, versioned owner observations.
//! This coordinator neither grants permission nor treats dispatch as an ACK.
use crate::{ControlAck, ControlBook, ControlError, ControlIntent, GlobalControl, ObservedState};
use memoweave_domain::{MAX_WIRE_INTEGER, RunId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopEndpoint {
    Microphone,
    ComputerAudio,
    Screen,
    Phone,
    Processing,
    Agent,
}
impl StopEndpoint {
    pub const ALL: [Self; 6] = [
        Self::Microphone,
        Self::ComputerAudio,
        Self::Screen,
        Self::Phone,
        Self::Processing,
        Self::Agent,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Microphone => "pc-microphone",
            Self::ComputerAudio => "pc-computer-audio",
            Self::Screen => "pc-screen",
            Self::Phone => "phone-capture",
            Self::Processing => "local-processing",
            Self::Agent => "agent-execution",
        }
    }
    pub fn local(self) -> bool {
        self != Self::Phone
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopTicket {
    pub operation: RunId,
    pub endpoint: StopEndpoint,
    pub intent: ControlIntent,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopEndpointState {
    pub endpoint: StopEndpoint,
    pub observed: ObservedState,
    pub confirmed: bool,
    pub last_sequence: Option<u64>,
    pub observed_at_ms: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StopSnapshot {
    pub version: u64,
    pub operation: Option<RunId>,
    pub blocked: bool,
    pub requested_at_ms: Option<u64>,
    pub local_confirmed: bool,
    pub endpoints: Vec<StopEndpointState>,
}
pub struct ControlFanout {
    book: ControlBook,
    version: u64,
    operation: Option<RunId>,
    blocked: bool,
    requested_at_ms: Option<u64>,
    tickets: Vec<StopTicket>,
    sequences: BTreeMap<StopEndpoint, Option<u64>>,
}
impl ControlFanout {
    pub fn new(version: u64) -> Result<Self, ControlError> {
        if version > MAX_WIRE_INTEGER {
            return Err(ControlError::Exhausted);
        }
        let mut book = ControlBook::default();
        for endpoint in StopEndpoint::ALL {
            book.register(endpoint.id(), endpoint.local())?;
        }
        Ok(Self {
            book,
            version,
            operation: None,
            blocked: false,
            requested_at_ms: None,
            tickets: vec![],
            sequences: BTreeMap::new(),
        })
    }
    pub fn stop(&mut self, now_ms: u64) -> Result<Vec<StopTicket>, ControlError> {
        if self.blocked {
            return Ok(self.tickets.clone());
        }
        if self.version >= MAX_WIRE_INTEGER {
            return Err(ControlError::Exhausted);
        }
        let effects = self.book.global(GlobalControl::EmergencyStop, now_ms)?;
        let operation = RunId::new();
        self.version += 1;
        self.operation = Some(operation);
        self.blocked = true;
        self.requested_at_ms = Some(now_ms);
        self.sequences.clear();
        self.tickets = effects
            .capture_intents
            .into_iter()
            .map(|intent| StopTicket {
                operation,
                endpoint: StopEndpoint::ALL
                    .into_iter()
                    .find(|e| e.id() == intent.source_id)
                    .expect("closed native endpoint catalog"),
                intent,
            })
            .collect();
        Ok(self.tickets.clone())
    }
    pub fn observe(
        &mut self,
        ticket: &StopTicket,
        observed: ObservedState,
        last_sequence: Option<u64>,
        now_ms: u64,
    ) -> Result<bool, ControlError> {
        if !self.blocked
            || Some(ticket.operation) != self.operation
            || ticket.endpoint.id() != ticket.intent.source_id
            || !self.tickets.iter().any(|t| {
                t.endpoint == ticket.endpoint && t.intent.operation_id == ticket.intent.operation_id
            })
            || !matches!(
                observed,
                ObservedState::Stopped | ObservedState::Unknown | ObservedState::Unavailable
            )
        {
            return Ok(false);
        }
        let accepted = self.book.acknowledge(
            ControlAck {
                controller_boot: ticket.intent.controller_boot,
                source_id: ticket.intent.source_id.clone(),
                version: ticket.intent.version,
                observed,
                error_key: None,
            },
            now_ms,
        )?;
        if accepted {
            self.sequences.insert(ticket.endpoint, last_sequence);
        }
        Ok(accepted)
    }
    pub fn snapshot(&self) -> StopSnapshot {
        let endpoints = StopEndpoint::ALL
            .into_iter()
            .map(|endpoint| {
                let s = self
                    .book
                    .source(endpoint.id())
                    .expect("closed native endpoint catalog");
                let observed = if s.pending() {
                    ObservedState::Unknown
                } else {
                    s.observed
                };
                StopEndpointState {
                    endpoint,
                    observed,
                    confirmed: !s.pending() && observed == ObservedState::Stopped,
                    last_sequence: self.sequences.get(&endpoint).copied().flatten(),
                    observed_at_ms: s.last_received_at_ms,
                }
            })
            .collect::<Vec<_>>();
        StopSnapshot {
            version: self.version,
            operation: self.operation,
            blocked: self.blocked,
            requested_at_ms: self.requested_at_ms,
            local_confirmed: endpoints
                .iter()
                .filter(|e| e.endpoint.local())
                .all(|e| e.confirmed),
            endpoints,
        }
    }
    /// Reopening admission does not start any source, change a grant, or replay
    /// a stopped run. Unknown remote capture remains explicitly unconfirmed.
    pub fn resume(&mut self, expected_version: u64) -> Result<bool, ControlError> {
        if expected_version != self.version || !self.snapshot().local_confirmed {
            return Ok(false);
        }
        if !self.blocked {
            return Ok(true);
        }
        if self.version >= MAX_WIRE_INTEGER {
            return Err(ControlError::Exhausted);
        }
        self.version += 1;
        self.blocked = false;
        Ok(true)
    }
}
