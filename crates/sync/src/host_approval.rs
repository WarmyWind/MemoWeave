//! One explicit local decision for a device that already passed the TLS and
//! Ed25519 pairing challenge. A UI callback is never an implicit approval.
use crate::{
    device_trust::{Result, TrustError},
    pairing::{PairingMode, compute_sas_code},
    transport::{ContextPairApproval, PairApproval},
};
use memoweave_domain::{DeviceId, RunId};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHostApproval {
    pub request: RunId,
    pub device: DeviceId,
    pub public_key_sha256: String,
    pub sas_code: Option<String>,
}

struct Pending {
    view: PendingHostApproval,
    deadline: Instant,
    approved: Option<bool>,
}

#[derive(Default)]
struct State {
    closed: bool,
    pending: Option<Pending>,
}

pub struct HostPairApprovals {
    decision_timeout: Duration,
    state: Mutex<State>,
    changed: Condvar,
    on_pending: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl HostPairApprovals {
    pub fn new(decision_timeout: Duration) -> Result<Arc<Self>> {
        // Leave room for the trust commit and ACK inside the existing 60s
        // client read budget during initial pairing.
        if decision_timeout.is_zero() || decision_timeout > Duration::from_secs(45) {
            return Err(TrustError::Rejected);
        }
        Ok(Arc::new(Self {
            decision_timeout,
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            on_pending: Mutex::new(None),
        }))
    }

    pub fn set_on_pending(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.on_pending.lock() {
            *slot = Some(callback);
        }
    }

    fn notify_pending(&self) {
        let cb = self.on_pending.lock().ok().and_then(|slot| slot.clone());
        if let Some(cb) = cb {
            cb();
        }
    }

    pub fn callback(self: &Arc<Self>) -> PairApproval {
        let owner = self.clone();
        Arc::new(move |device, key| owner.wait_for_decision(device, key))
    }

    /// Context-aware approval callback:
    /// - When `auto_approve_qr` is `true`, out-of-band 43-char QR tokens (`PairingMode::QrToken`)
    ///   are approved smoothly in 1 step because the peer authenticated the host cert via QR.
    /// - 6-digit LAN discovery short codes (`PairingMode::ShortCode`) ALWAYS require explicit
    ///   host approval with a deterministic 6-digit SAS code so UDP MITM cannot bind a rogue device.
    pub fn callback_with_sas(
        self: &Arc<Self>,
        host_cert_sha256: String,
        auto_approve_qr: bool,
    ) -> ContextPairApproval {
        let owner = self.clone();
        Arc::new(move |device, key, mode, token| {
            if auto_approve_qr && mode == PairingMode::QrToken {
                return true;
            }
            let sas = compute_sas_code(&host_cert_sha256, &key, token);
            owner.wait_for_decision_with_sas(device, key, Some(sas))
        })
    }

    pub fn pending(&self) -> Result<Option<PendingHostApproval>> {
        let current = self.state.lock().map_err(|_| TrustError::Storage)?;
        Ok(current
            .pending
            .as_ref()
            .filter(|p| p.approved.is_none() && Instant::now() < p.deadline)
            .map(|p| p.view.clone()))
    }

    pub fn decide(&self, request: RunId, approved: bool) -> Result<()> {
        let mut current = self.state.lock().map_err(|_| TrustError::Storage)?;
        let pending = current
            .pending
            .as_mut()
            .filter(|p| {
                p.view.request == request && p.approved.is_none() && Instant::now() < p.deadline
            })
            .ok_or(TrustError::Rejected)?;
        pending.approved = Some(approved);
        self.changed.notify_all();
        Ok(())
    }

    pub fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
            state.pending = None;
            self.changed.notify_all();
        }
    }

    pub fn cancel_pending(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.pending = None;
            self.changed.notify_all();
        }
    }

    fn wait_for_decision(&self, device: DeviceId, key: [u8; 32]) -> bool {
        self.wait_for_decision_with_sas(device, key, None)
    }

    pub fn wait_for_decision_with_sas(
        &self,
        device: DeviceId,
        key: [u8; 32],
        sas_code: Option<String>,
    ) -> bool {
        let request = RunId::new();
        let deadline = Instant::now() + self.decision_timeout;
        {
            let Ok(mut state) = self.state.lock() else {
                return false;
            };
            if state.closed || state.pending.is_some() {
                return false;
            }
            state.pending = Some(Pending {
                view: PendingHostApproval {
                    request,
                    device,
                    public_key_sha256: format!("{:x}", Sha256::digest(key)),
                    sas_code,
                },
                deadline,
                approved: None,
            });
        }
        // Notify outside the state mutex to avoid any lock-order inversion with UI callbacks.
        self.notify_pending();
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        loop {
            let Some(pending) = state.pending.as_ref() else {
                return false;
            };
            if pending.view.request != request {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() || pending.approved.is_some() {
                let approved = !remaining.is_zero() && pending.approved == Some(true);
                state.pending = None;
                return approved;
            }
            let Ok((next, _)) = self.changed.wait_timeout(state, remaining) else {
                return false;
            };
            state = next;
        }
    }
}
