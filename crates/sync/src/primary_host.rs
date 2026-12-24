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
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const WORKERS: usize = 2;
const MAX_SESSION_FRAMES: u32 = 2000;
const MAX_LAN_RELAY_CONNS: usize = 8;
const RELAY_IO_POLL: Duration = Duration::from_millis(80);
pub type PhoneControlObserver = Arc<dyn Fn(AppliedPhoneControl) + Send + Sync>;
type PeerFilter = Arc<dyn Fn(IpAddr) -> bool + Send + Sync>;

pub struct PrimaryHost {
    address: SocketAddr,
    endpoint: Arc<EnabledEndpoint>,
    wildcard_listener: Arc<Mutex<Option<TcpListener>>>,
    active_relays: Arc<AtomicUsize>,
    identity: Arc<HostIdentity>,
    pairing: Arc<PairingWindow>,
    approvals: Arc<HostPairApprovals>,
    gate: EnableGate,
    running: Arc<AtomicBool>,
    pairing_edits: Mutex<()>,
    workers: Vec<JoinHandle<()>>,
}

struct RelaySlotGuard(Arc<AtomicUsize>);
impl Drop for RelaySlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_relay_slot(counter: &Arc<AtomicUsize>) -> Option<RelaySlotGuard> {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= MAX_LAN_RELAY_CONNS {
            return None;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(RelaySlotGuard(counter.clone())),
            Err(actual) => cur = actual,
        }
    }
}

fn local_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                v4.is_private() || v4.is_link_local() || v4.is_loopback()
            } else {
                ip.is_unique_local() || ip.is_loopback() || ip.is_unicast_link_local()
            }
        }
    }
}

fn configure_relay_socket(stream: &TcpStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(RELAY_IO_POLL))?;
    stream.set_write_timeout(Some(RELAY_IO_POLL))?;
    Ok(())
}

fn relay_one_way(
    mut src: TcpStream,
    mut dst: TcpStream,
    gate: EnableGate,
    closed: Arc<AtomicBool>,
    close_both_on_eof: bool,
) {
    let mut buf = [0u8; 16 * 1024];
    while gate() && !closed.load(Ordering::Acquire) {
        match src.read(&mut buf) {
            Ok(0) => {
                if close_both_on_eof {
                    closed.store(true, Ordering::Release);
                    let _ = dst.shutdown(Shutdown::Both);
                    let _ = src.shutdown(Shutdown::Both);
                } else {
                    let _ = dst.shutdown(Shutdown::Write);
                }
                return;
            }
            Ok(n) => {
                let mut written = 0;
                while written < n {
                    if !gate() || closed.load(Ordering::Acquire) {
                        closed.store(true, Ordering::Release);
                        let _ = dst.shutdown(Shutdown::Both);
                        let _ = src.shutdown(Shutdown::Both);
                        return;
                    }
                    match dst.write(&buf[written..n]) {
                        Ok(0) => {
                            closed.store(true, Ordering::Release);
                            let _ = dst.shutdown(Shutdown::Both);
                            let _ = src.shutdown(Shutdown::Both);
                            return;
                        }
                        Ok(w) => written += w,
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::WouldBlock
                                    | io::ErrorKind::TimedOut
                                    | io::ErrorKind::Interrupted
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => {
                            closed.store(true, Ordering::Release);
                            let _ = dst.shutdown(Shutdown::Both);
                            let _ = src.shutdown(Shutdown::Both);
                            return;
                        }
                    }
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => {
                closed.store(true, Ordering::Release);
                let _ = dst.shutdown(Shutdown::Both);
                let _ = src.shutdown(Shutdown::Both);
                return;
            }
        }
    }
    closed.store(true, Ordering::Release);
    let _ = dst.shutdown(Shutdown::Both);
    let _ = src.shutdown(Shutdown::Both);
}

fn spawn_lan_relay(
    client: TcpStream,
    backend_addr: SocketAddr,
    gate: EnableGate,
    slot: RelaySlotGuard,
) {
    let _ = std::thread::Builder::new()
        .name("phone-sync-lan-relay".into())
        .spawn(move || {
            let _slot = slot;
            if configure_relay_socket(&client).is_err() {
                let _ = client.shutdown(Shutdown::Both);
                return;
            }
            let Ok(backend) = TcpStream::connect_timeout(&backend_addr, Duration::from_secs(2))
            else {
                let _ = client.shutdown(Shutdown::Both);
                return;
            };
            if configure_relay_socket(&backend).is_err() {
                let _ = client.shutdown(Shutdown::Both);
                let _ = backend.shutdown(Shutdown::Both);
                return;
            }
            let Ok(client_writer) = client.try_clone() else {
                let _ = client.shutdown(Shutdown::Both);
                let _ = backend.shutdown(Shutdown::Both);
                return;
            };
            let Ok(backend_reader) = backend.try_clone() else {
                let _ = client.shutdown(Shutdown::Both);
                let _ = backend.shutdown(Shutdown::Both);
                return;
            };
            let closed = Arc::new(AtomicBool::new(false));
            let c2b_gate = gate.clone();
            let c2b_closed = closed.clone();
            let c2b = std::thread::Builder::new()
                .name("phone-sync-lan-c2b".into())
                .spawn(move || relay_one_way(client, backend, c2b_gate, c2b_closed, false));
            match c2b {
                Ok(handle) => {
                    relay_one_way(backend_reader, client_writer, gate, closed, true);
                    let _ = handle.join();
                }
                Err(_) => {
                    let _ = client_writer.shutdown(Shutdown::Both);
                    let _ = backend_reader.shutdown(Shutdown::Both);
                }
            }
        });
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
        Self::start_inner(
            address,
            identity,
            trust,
            session,
            enabled,
            observe,
            false,
            false,
            None,
            Arc::new(local_address),
        )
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
        Self::start_inner(
            address,
            identity,
            trust,
            session,
            enabled,
            observe,
            true,
            false,
            on_paired,
            Arc::new(local_address),
        )
    }

    /// Opt-in wildcard LAN listener (`0.0.0.0:<port>`) that survives live DHCP / Wi-Fi IP changes
    /// while strictly rejecting every non-private / non-link-local / non-loopback peer IP at TCP accept.
    pub fn start_lan_wildcard(
        port: u16,
        identity: Arc<HostIdentity>,
        trust: Arc<DeviceTrust>,
        session: Arc<PrimarySession>,
        enabled: EnableGate,
        observe: PhoneControlObserver,
    ) -> Result<Self> {
        Self::start_inner(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port),
            identity,
            trust,
            session,
            enabled,
            observe,
            false,
            true,
            None,
            Arc::new(local_address),
        )
    }

    /// Opt-in auto-approve wildcard LAN listener (`0.0.0.0:<port>`) with strict LAN-only peer IP filtering.
    #[allow(clippy::too_many_arguments)]
    pub fn start_auto_approve_lan_wildcard(
        port: u16,
        identity: Arc<HostIdentity>,
        trust: Arc<DeviceTrust>,
        session: Arc<PrimarySession>,
        enabled: EnableGate,
        observe: PhoneControlObserver,
        on_paired: Option<OnPairedHook>,
    ) -> Result<Self> {
        Self::start_inner(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port),
            identity,
            trust,
            session,
            enabled,
            observe,
            true,
            true,
            on_paired,
            Arc::new(local_address),
        )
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
        allow_wildcard: bool,
        on_paired: Option<OnPairedHook>,
        peer_filter: PeerFilter,
    ) -> Result<Self> {
        let is_ipv4_wildcard = address.ip() == IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        let addr_ok = local_address(address.ip()) || (allow_wildcard && is_ipv4_wildcard);
        if !addr_ok || identity.fingerprint() != session.certificate_sha256 || !enabled() {
            return Err(TrustError::Rejected);
        }
        let running = Arc::new(AtomicBool::new(true));
        let signal = running.clone();
        let gate: EnableGate = Arc::new(move || signal.load(Ordering::Acquire) && enabled());
        let approvals = HostPairApprovals::new(Duration::from_secs(40))?;
        let pairing = Arc::new(PairingWindow::new(gate.clone()));
        let approval_cb: PairApproval = approvals.callback();
        let context_approval = approvals.callback_with_sas(identity.fingerprint(), auto_approve);

        let (public_listener, bind_addr) = if allow_wildcard && is_ipv4_wildcard {
            let listener = TcpListener::bind(address).map_err(|_| TrustError::Transport)?;
            listener
                .set_nonblocking(true)
                .map_err(|_| TrustError::Transport)?;
            let pub_addr = listener.local_addr().map_err(|_| TrustError::Transport)?;
            (
                Some((listener, pub_addr)),
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            )
        } else {
            (None, address)
        };

        let mut bound = EnabledEndpoint::bind(
            bind_addr,
            identity.clone(),
            trust,
            pairing.clone(),
            gate.clone(),
            approval_cb,
        )?
        .with_context_approval(context_approval);
        if let Some(hook) = on_paired {
            bound = bound.with_on_paired(hook);
        }
        let endpoint = Arc::new(bound);
        let backend_addr = endpoint.local_addr()?;
        let (address, wildcard_listener) = match public_listener {
            Some((listener, pub_addr)) => (pub_addr, Arc::new(Mutex::new(Some(listener)))),
            None => (backend_addr, Arc::new(Mutex::new(None))),
        };
        let active_relays = Arc::new(AtomicUsize::new(0));
        let mut host = Self {
            address,
            endpoint,
            wildcard_listener: wildcard_listener.clone(),
            active_relays: active_relays.clone(),
            identity,
            pairing,
            approvals,
            gate,
            running,
            pairing_edits: Mutex::new(()),
            workers: Vec::with_capacity(WORKERS + 1),
        };
        if allow_wildcard && is_ipv4_wildcard {
            let gate = host.gate.clone();
            let accept_worker = std::thread::Builder::new()
                .name("phone-sync-lan-accept".into())
                .spawn(move || {
                    while gate() {
                        let accepted = {
                            let Ok(guard) = wildcard_listener.lock() else {
                                break;
                            };
                            let Some(listener) = guard.as_ref() else {
                                break;
                            };
                            listener.accept()
                        };
                        match accepted {
                            Ok((stream, peer)) => {
                                if !peer_filter(peer.ip()) {
                                    let _ = stream.shutdown(Shutdown::Both);
                                    drop(stream);
                                    continue;
                                }
                                if let Some(slot) = try_acquire_relay_slot(&active_relays) {
                                    spawn_lan_relay(stream, backend_addr, gate.clone(), slot);
                                } else {
                                    let _ = stream.shutdown(Shutdown::Both);
                                    drop(stream);
                                }
                            }
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Err(_) => break,
                        }
                    }
                })
                .map_err(|_| TrustError::Transport)?;
            host.workers.push(accept_worker);
        }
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
    pub fn set_on_pending_approval(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        self.approvals.set_on_pending(callback);
    }
    pub fn is_pairing_active(&self) -> bool {
        self.pairing.is_active()
    }
    pub fn pairing_active_probe(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let pairing = self.pairing.clone();
        Arc::new(move || pairing.is_short_code_active())
    }
    /// Called by the native user action. Any older pending approval is retired.
    pub fn issue_pairing(&self) -> Result<PairingQr> {
        self.issue_pairing_for_endpoint(self.address.to_string())
    }
    /// Issue a pairing QR carrying an explicit advertised endpoint (e.g. live active LAN IPv4
    /// + wildcard-bound port) so live DHCP/Wi-Fi changes advertise the reachable address.
    pub fn issue_pairing_for_endpoint(&self, endpoint: String) -> Result<PairingQr> {
        let _edit = self.pairing_edits.lock().map_err(|_| TrustError::Storage)?;
        if !(self.gate)() {
            return Err(TrustError::Rejected);
        }
        self.approvals.cancel_pending();
        self.pairing.issue(endpoint, self.identity.certificate())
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
        if let Ok(mut listener) = self.wildcard_listener.lock() {
            *listener = None;
        }
        self.endpoint.disable();
    }
}
impl Drop for PrimaryHost {
    fn drop(&mut self) {
        self.stop();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        while self.active_relays.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        transfers::{TransferError, TransferStore},
        transport::{PhoneChannel, PhoneIdentity},
    };
    use memoweave_domain::{BootId, DeviceId};
    use memoweave_ingestion::SourceStore;
    use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
    use std::net::Ipv6Addr;

    fn test_host_deps() -> (
        tempfile::TempDir,
        Arc<HostIdentity>,
        Arc<DeviceTrust>,
        Arc<PrimarySession>,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let mut migrations = MigrationRegistry::default();
        for migration in [
            crate::device_trust::migration(),
            crate::transfers::migration(),
            memoweave_ingestion::migration(),
        ] {
            migrations.register(migration).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [0x5a; 32]);
        let db = Storage::open(
            temp.path().join("main.db"),
            key.database_key().unwrap(),
            &migrations,
        )
        .unwrap();
        let writer = db.module_writer("SYN").unwrap();
        let identity = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
        let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
            Arc::new(|_, _| false),
        ));
        let session = Arc::new(PrimarySession {
            device_id: DeviceId::new(),
            boot_id: BootId::new(),
            certificate_sha256: identity.fingerprint(),
            controls: Arc::new(|_| Err(TransferError::Denied)),
            work_view: None,
            timeline: None,
            mobile_companion: None,
            transfers: Arc::new(TransferStore::new(
                writer,
                db.read_view(),
                sources,
                Arc::new(|_| false),
            )),
        });
        (temp, identity, trust, session)
    }

    #[test]
    fn local_address_accepts_only_lan_link_local_and_loopback() {
        assert!(local_address(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))));
        assert!(local_address(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))));
        assert!(local_address(IpAddr::V4(Ipv4Addr::new(172, 16, 4, 8))));
        assert!(local_address(IpAddr::V4(Ipv4Addr::new(169, 254, 10, 2))));
        assert!(local_address(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(local_address(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(local_address(IpAddr::V6("fc00::1".parse().unwrap())));
        assert!(local_address(IpAddr::V6("fe80::1".parse().unwrap())));
        assert!(local_address(IpAddr::V6(
            "::ffff:192.168.1.20".parse().unwrap()
        )));

        assert!(!local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
        assert!(!local_address(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
        assert!(!local_address(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5))));
        assert!(!local_address(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
        assert!(!local_address(IpAddr::V6("2001:db8::1".parse().unwrap())));
        assert!(!local_address(IpAddr::V6(
            "::ffff:8.8.8.8".parse().unwrap()
        )));
    }

    #[test]
    fn lan_wildcard_binds_zero_ip_serves_local_tls_and_rejects_disallowed_peers() {
        let (_dir, identity, trust, session) = test_host_deps();

        // Standard PrimaryHost::start STILL rejects 0.0.0.0.
        assert!(
            PrimaryHost::start(
                "0.0.0.0:0".parse().unwrap(),
                identity.clone(),
                trust.clone(),
                session.clone(),
                Arc::new(|| true),
                Arc::new(|_| ()),
            )
            .is_err()
        );

        // Opt-in LAN wildcard binds 0.0.0.0:<port> and accepts local/private TLS pairing!
        let host = PrimaryHost::start_auto_approve_lan_wildcard(
            0,
            identity.clone(),
            trust.clone(),
            session.clone(),
            Arc::new(|| true),
            Arc::new(|_| ()),
            None,
        )
        .unwrap();
        assert_eq!(host.address().ip(), IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        let port = host.address().port();
        assert_ne!(port, 0);

        let advertised = format!("127.0.0.1:{port}");
        let qr = host.issue_pairing_for_endpoint(advertised.clone()).unwrap();
        assert_eq!(qr.endpoint, advertised);

        let phone_id = DeviceId::new();
        let phone = PhoneIdentity::generate(phone_id);
        let ch = PhoneChannel::connect(
            advertised.parse().unwrap(),
            identity.certificate(),
            &identity.fingerprint(),
            &phone,
            Some(&qr.token),
        )
        .expect("private/loopback phone must connect through wildcard listener");
        assert_eq!(ch.generation, 1);
        drop(ch);

        host.stop();
        assert!(
            TcpStream::connect_timeout(&advertised.parse().unwrap(), Duration::from_millis(200))
                .is_err(),
            "wildcard listener must release port immediately on stop()"
        );
        drop(host);

        // Verify peer_filter rejects non-LAN peers immediately at TCP accept BEFORE TLS handshake.
        let rejected_host = PrimaryHost::start_inner(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
            identity.clone(),
            trust,
            session,
            Arc::new(|| true),
            Arc::new(|_| ()),
            true,
            true,
            None,
            Arc::new(|_| false),
        )
        .unwrap();
        let rej_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), rejected_host.address().port());
        let rej_qr = rejected_host
            .issue_pairing_for_endpoint(rej_addr.to_string())
            .unwrap();
        assert!(
            PhoneChannel::connect(
                rej_addr,
                identity.certificate(),
                &identity.fingerprint(),
                &phone,
                Some(&rej_qr.token),
            )
            .is_err(),
            "non-LAN peer rejected by peer_filter must be closed before TLS handshake"
        );
        drop(rejected_host);
    }
}
