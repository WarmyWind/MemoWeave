//! Own the explicitly enabled local listener and its bounded protocol workers.
use crate::{
    device_trust::{DeviceTrust, EnableGate, Result, TrustError},
    host_approval::{HostPairApprovals, PendingHostApproval},
    pairing::{PairingQr, PairingWindow},
    primary_session::{AppliedPhoneControl, PrimarySession},
    transport::{EnabledEndpoint, HostIdentity, OnPairedHook, PairApproval},
};
use memoweave_domain::RunId;
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

const WORKERS: usize = 2;
const MAX_SESSION_FRAMES: u32 = 2000;
pub type PhoneControlObserver = Arc<dyn Fn(AppliedPhoneControl) + Send + Sync>;

pub struct PrimaryHost {
    address: SocketAddr,
    endpoint: Arc<EnabledEndpoint>,
    identity: Arc<HostIdentity>,
    pairing: Arc<PairingWindow>,
    approvals: Arc<HostPairApprovals>,
    gate: EnableGate,
    running: Arc<AtomicBool>,
    pairing_edits: Mutex<()>,
    workers: Vec<JoinHandle<()>>,
}

fn local_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_loopback(),
    }
}

impl PrimaryHost {
    pub fn start(
        address: SocketAddr,
        identity: Arc<HostIdentity>,
        trust: Arc<DeviceTrust>,
        session: Arc<PrimarySession>,
        enabled: EnableGate,
        observe: PhoneControlObserver,
    ) -> Result<Self> {
        Self::start_inner(address, identity, trust, session, enabled, observe, false, None)
    }

    pub fn start_auto_approve(
        address: SocketAddr,
        identity: Arc<HostIdentity>,
        trust: Arc<DeviceTrust>,
        session: Arc<PrimarySession>,
        enabled: EnableGate,
        observe: PhoneControlObserver,
        on_paired: Option<OnPairedHook>,
    ) -> Result<Self> {
        Self::start_inner(address, identity, trust, session, enabled, observe, true, on_paired)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_inner(
        address: SocketAddr,
        identity: Arc<HostIdentity>,
        trust: Arc<DeviceTrust>,
        session: Arc<PrimarySession>,
        enabled: EnableGate,
        observe: PhoneControlObserver,
        auto_approve: bool,
        on_paired: Option<OnPairedHook>,
    ) -> Result<Self> {
        if !local_address(address.ip())
            || identity.fingerprint() != session.certificate_sha256
            || !enabled()
        {
            return Err(TrustError::Rejected);
        }
        let running = Arc::new(AtomicBool::new(true));
        let signal = running.clone();
        let gate: EnableGate = Arc::new(move || signal.load(Ordering::Acquire) && enabled());
        let approvals = HostPairApprovals::new(Duration::from_secs(40))?;
        let pairing = Arc::new(PairingWindow::new(gate.clone()));
        let approval_cb: PairApproval = if auto_approve {
            Arc::new(|_, _| true)
        } else {
            approvals.callback()
        };
        let mut bound = EnabledEndpoint::bind(
            address,
            identity.clone(),
            trust,
            pairing.clone(),
            gate.clone(),
            approval_cb,
        )?;
        if let Some(hook) = on_paired {
            bound = bound.with_on_paired(hook);
        }
        let endpoint = Arc::new(bound);
        let address = endpoint.local_addr()?;
        let mut host = Self {
            address,
            endpoint,
            identity,
            pairing,
            approvals,
            gate,
            running,
            pairing_edits: Mutex::new(()),
            workers: Vec::with_capacity(WORKERS),
        };
        for index in 0..WORKERS {
            let endpoint = host.endpoint.clone();
            let gate = host.gate.clone();
            let session = session.clone();
            let observe = observe.clone();
            let worker = std::thread::Builder::new()
                .name(format!("phone-sync-{index}"))
                .spawn(move || {
                    while gate() {
                        if let Ok(channel) = endpoint.accept() {
                            let _ = session.serve_observed(
                                channel,
                                MAX_SESSION_FRAMES,
                                observe.as_ref(),
                            );
                        }
                    }
                })
                .map_err(|_| TrustError::Transport)?;
            host.workers.push(worker);
        }
        Ok(host)
    }
    pub fn address(&self) -> SocketAddr {
        self.address
    }
    pub fn certificate_sha256(&self) -> String {
        self.identity.fingerprint()
    }
    pub fn is_pairing_active(&self) -> bool {
        self.pairing.is_active()
    }
    pub fn pairing_active_probe(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let pairing = self.pairing.clone();
        Arc::new(move || pairing.is_active())
    }
    /// Called by the native user action. Any older pending approval is retired.
    pub fn issue_pairing(&self) -> Result<PairingQr> {
        let _edit = self.pairing_edits.lock().map_err(|_| TrustError::Storage)?;
        if !(self.gate)() {
            return Err(TrustError::Rejected);
        }
        self.approvals.cancel_pending();
        self.pairing
            .issue(self.address.to_string(), self.identity.certificate())
    }
    pub fn pending_approval(&self) -> Result<Option<PendingHostApproval>> {
        if !(self.gate)() {
            return Ok(None);
        }
        self.approvals.pending()
    }
    pub fn decide_pairing(&self, request: RunId, approved: bool) -> Result<()> {
        let _edit = self.pairing_edits.lock().map_err(|_| TrustError::Storage)?;
        if !(self.gate)() {
            return Err(TrustError::Rejected);
        }
        self.approvals.decide(request, approved)
    }
    pub fn cancel_pairing(&self) {
        if let Ok(_edit) = self.pairing_edits.lock() {
            self.pairing.close();
            self.approvals.cancel_pending();
        }
    }
    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        self.approvals.close();
        self.endpoint.disable();
    }
}
impl Drop for PrimaryHost {
    fn drop(&mut self) {
        self.stop();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}
