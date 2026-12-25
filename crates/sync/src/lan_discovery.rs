//! Track 19: LAN auto-discovery UDP responder (`memoweave-lan-discovery-v1`).
//!
//! Listens on UDP port `43918` while Desktop PhoneSync is active and replies via
//! unicast with non-secret host metadata (`host_device_id`, `host_name`, `sync_port`,
//! `protocol_version`, `features`). Zero secrets or credentials ever leave this responder.

use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    io::ErrorKind,
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const LAN_DISCOVERY_PORT: u16 = 43918;
pub const LAN_DISCOVERY_PROTOCOL_VERSION: u32 = 1;
pub const DISCOVER_KIND: &str = "memoweave_discover_v1";
pub const ANNOUNCE_KIND: &str = "memoweave_announce_v1";
pub const MAX_DISCOVERY_PACKET_BYTES: usize = 512;
const DISCOVERY_PER_IP_COOLDOWN: Duration = Duration::from_millis(250);
const DISCOVERY_GLOBAL_WINDOW: Duration = Duration::from_secs(1);
const DISCOVERY_GLOBAL_MAX_REPLIES: usize = 20;
const DISCOVERY_MAX_TRACKED_PEERS: usize = 64;
type DiscoveryPeerFilter = Arc<dyn Fn(IpAddr) -> bool + Send + Sync>;
pub const DEFAULT_LAN_FEATURES: &[&str] = &[
    "mobile-schedule-v1",
    "mobile-hotwords-v1",
    "mobile-speaker-claim-v1",
    "mobile-kb-delta-v1",
];

pub type PairingActiveProvider = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Clone)]
pub struct LanDiscoveryInfo {
    pub host_device_id: String,
    pub host_name: String,
    pub sync_port: u16,
    pub features: Vec<String>,
    pub certificate_der: Option<String>,
    pub certificate_sha256: Option<String>,
    pub pairing_active: Option<PairingActiveProvider>,
}

impl std::fmt::Debug for LanDiscoveryInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanDiscoveryInfo")
            .field("host_device_id", &self.host_device_id)
            .field("host_name", &self.host_name)
            .field("sync_port", &self.sync_port)
            .field("features", &self.features)
            .field("has_certificate_der", &self.certificate_der.is_some())
            .field("certificate_sha256", &self.certificate_sha256)
            .field("has_pairing_active_provider", &self.pairing_active.is_some())
            .finish()
    }
}

impl LanDiscoveryInfo {
    pub fn with_default_features(host_device_id: String, host_name: String, sync_port: u16) -> Self {
        let clean_name: String = host_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        Self {
            host_device_id,
            host_name: if clean_name.is_empty() {
                "MemoWeave-PC".to_owned()
            } else {
                clean_name
            },
            sync_port,
            features: DEFAULT_LAN_FEATURES.iter().map(|s| (*s).to_owned()).collect(),
            certificate_der: None,
            certificate_sha256: None,
            pairing_active: None,
        }
    }

    pub fn with_certificate(
        mut self,
        certificate_der: String,
        certificate_sha256: String,
    ) -> Self {
        self.certificate_der = Some(certificate_der);
        self.certificate_sha256 = Some(certificate_sha256);
        self
    }

    pub fn with_pairing_active_provider(mut self, provider: PairingActiveProvider) -> Self {
        self.pairing_active = Some(provider);
        self
    }
}

#[derive(Debug, Deserialize)]
struct DiscoverPacket {
    kind: String,
    nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LanDiscoveryAnnounce {
    pub kind: String,
    pub nonce: String,
    pub host_device_id: String,
    pub host_name: String,
    pub sync_port: u16,
    pub protocol_version: u32,
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_der: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_sha256: Option<String>,
    #[serde(default)]
    pub pairing_active: bool,
}

fn parse_discover_nonce(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_DISCOVERY_PACKET_BYTES {
        return None;
    }
    let pkt: DiscoverPacket = serde_json::from_slice(bytes).ok()?;
    if pkt.kind != DISCOVER_KIND {
        return None;
    }
    let nonce = pkt.nonce.as_str();
    if nonce.is_empty()
        || nonce.len() > 64
        || !nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(pkt.nonce)
}

pub struct LanDiscoveryResponder {
    local_addr: SocketAddr,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

const FATAL_ERRORS_BEFORE_REBIND: u32 = 5;
const REBIND_BACKOFF_INITIAL_MS: u64 = 200;
const REBIND_BACKOFF_MAX_MS: u64 = 2_000;
const SHORT_ERROR_SLEEP_MS: u64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UdpErrorAction {
    ShortSleep(Duration),
    RebindAfter(Duration),
}

#[derive(Debug, Default)]
struct UdpErrorRecoveryState {
    consecutive_fatal_errors: u32,
    rebind_attempts: u32,
}

impl UdpErrorRecoveryState {
    fn record_success(&mut self) {
        self.consecutive_fatal_errors = 0;
        self.rebind_attempts = 0;
    }

    fn record_fatal_error(&mut self) -> UdpErrorAction {
        self.consecutive_fatal_errors = self.consecutive_fatal_errors.saturating_add(1);
        if self.consecutive_fatal_errors < FATAL_ERRORS_BEFORE_REBIND {
            UdpErrorAction::ShortSleep(Duration::from_millis(SHORT_ERROR_SLEEP_MS))
        } else {
            self.consecutive_fatal_errors = 0;
            UdpErrorAction::RebindAfter(self.next_rebind_backoff())
        }
    }

    fn next_rebind_backoff(&mut self) -> Duration {
        let shift = self.rebind_attempts.min(4);
        let ms = REBIND_BACKOFF_INITIAL_MS
            .saturating_mul(1u64 << shift)
            .min(REBIND_BACKOFF_MAX_MS);
        self.rebind_attempts = self.rebind_attempts.saturating_add(1);
        Duration::from_millis(ms)
    }
}

fn bind_discovery_socket(bind_addr: SocketAddr) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind(bind_addr)?;
    let _ = socket.set_broadcast(true);
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    Ok(socket)
}

fn sleep_interruptible(duration: Duration, stop_flag: &AtomicBool) -> bool {
    let deadline = std::time::Instant::now() + duration;
    while !stop_flag.load(Ordering::Acquire) {
        let now = std::time::Instant::now();
        if now >= deadline {
            return true;
        }
        let step = (deadline - now).min(Duration::from_millis(50));
        thread::sleep(step);
    }
    false
}

#[derive(Debug)]
struct DiscoveryRateLimiter {
    per_ip_cooldown: Duration,
    global_window: Duration,
    global_max_replies: usize,
    last_reply_by_ip: HashMap<IpAddr, Instant>,
    global_replies: VecDeque<Instant>,
}

impl Default for DiscoveryRateLimiter {
    fn default() -> Self {
        Self::new(
            DISCOVERY_PER_IP_COOLDOWN,
            DISCOVERY_GLOBAL_WINDOW,
            DISCOVERY_GLOBAL_MAX_REPLIES,
        )
    }
}

impl DiscoveryRateLimiter {
    fn new(per_ip_cooldown: Duration, global_window: Duration, global_max_replies: usize) -> Self {
        Self {
            per_ip_cooldown,
            global_window,
            global_max_replies,
            last_reply_by_ip: HashMap::new(),
            global_replies: VecDeque::with_capacity(global_max_replies),
        }
    }

    fn allow(&mut self, peer_ip: IpAddr, now: Instant) -> bool {
        let norm_ip = crate::primary_host::normalize_peer_ip(peer_ip);
        while let Some(&oldest) = self.global_replies.front() {
            if now.saturating_duration_since(oldest) >= self.global_window {
                self.global_replies.pop_front();
            } else {
                break;
            }
        }
        if self.global_replies.len() >= self.global_max_replies {
            return false;
        }
        if let Some(&last) = self.last_reply_by_ip.get(&norm_ip) {
            if now.saturating_duration_since(last) < self.per_ip_cooldown {
                return false;
            }
        }
        if self.last_reply_by_ip.len() >= DISCOVERY_MAX_TRACKED_PEERS
            && !self.last_reply_by_ip.contains_key(&norm_ip)
        {
            self.last_reply_by_ip
                .retain(|_, ts| now.saturating_duration_since(*ts) < self.per_ip_cooldown);
            if self.last_reply_by_ip.len() >= DISCOVERY_MAX_TRACKED_PEERS {
                return false;
            }
        }
        self.last_reply_by_ip.insert(norm_ip, now);
        self.global_replies.push_back(now);
        true
    }
}

impl LanDiscoveryResponder {
    /// Start responder on `0.0.0.0:43918`. Returns `None` gracefully if port is busy
    /// so PhoneSync TLS listener startup is never blocked.
    pub fn try_start(info: LanDiscoveryInfo) -> Option<Self> {
        let addr = SocketAddr::from(([0, 0, 0, 0], LAN_DISCOVERY_PORT));
        Self::start_on(addr, info).ok()
    }

    pub fn start_on(bind_addr: SocketAddr, info: LanDiscoveryInfo) -> std::io::Result<Self> {
        Self::start_on_with_filter(bind_addr, info, Arc::new(crate::primary_host::local_address))
    }

    fn start_on_with_filter(
        bind_addr: SocketAddr,
        info: LanDiscoveryInfo,
        peer_filter: DiscoveryPeerFilter,
    ) -> std::io::Result<Self> {
        let initial_socket = bind_discovery_socket(bind_addr)?;
        let local_addr = initial_socket.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let worker = thread::Builder::new()
            .name("lan-discovery-v1".into())
            .spawn(move || {
                let mut socket = Some(initial_socket);
                let mut recovery = UdpErrorRecoveryState::default();
                let mut rate_limiter = DiscoveryRateLimiter::default();
                let mut buf = [0u8; MAX_DISCOVERY_PACKET_BYTES + 1];
                while !stop_flag.load(Ordering::Acquire) {
                    let Some(active_socket) = socket.as_ref() else {
                        match bind_discovery_socket(local_addr) {
                            Ok(rebound) => {
                                socket = Some(rebound);
                                recovery.record_success();
                            }
                            Err(_) => {
                                let backoff = recovery.next_rebind_backoff();
                                if !sleep_interruptible(backoff, &stop_flag) {
                                    break;
                                }
                            }
                        }
                        continue;
                    };

                    match active_socket.recv_from(&mut buf) {
                        Ok((len, peer)) => {
                            recovery.record_success();
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            if !peer_filter(peer.ip()) || peer.port() == 0 {
                                continue;
                            }
                            if len > MAX_DISCOVERY_PACKET_BYTES {
                                continue;
                            }
                            if let Some(nonce) = parse_discover_nonce(&buf[..len]) {
                                if !rate_limiter.allow(peer.ip(), Instant::now()) {
                                    continue;
                                }
                                let pairing_active = info
                                    .pairing_active
                                    .as_ref()
                                    .is_some_and(|probe| probe());
                                let reply = LanDiscoveryAnnounce {
                                    kind: ANNOUNCE_KIND.to_owned(),
                                    nonce,
                                    host_device_id: info.host_device_id.clone(),
                                    host_name: info.host_name.clone(),
                                    sync_port: info.sync_port,
                                    protocol_version: LAN_DISCOVERY_PROTOCOL_VERSION,
                                    features: info.features.clone(),
                                    certificate_der: info.certificate_der.clone(),
                                    certificate_sha256: info.certificate_sha256.clone(),
                                    pairing_active,
                                };
                                if let Ok(payload) = serde_json::to_vec(&reply) {
                                    let _ = active_socket.send_to(&payload, peer);
                                }
                            }
                        }
                        Err(err)
                            if matches!(
                                err.kind(),
                                ErrorKind::WouldBlock
                                    | ErrorKind::TimedOut
                                    | ErrorKind::Interrupted
                                    | ErrorKind::ConnectionReset
                            ) =>
                        {
                            recovery.record_success();
                            continue;
                        }
                        Err(_) => {
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            match recovery.record_fatal_error() {
                                UdpErrorAction::ShortSleep(delay) => {
                                    if !sleep_interruptible(delay, &stop_flag) {
                                        break;
                                    }
                                }
                                UdpErrorAction::RebindAfter(delay) => {
                                    // Drop dead OS handle first so rebinding the exact same UDP port
                                    // after Windows sleep/wake or NIC reset succeeds cleanly.
                                    socket = None;
                                    if !sleep_interruptible(delay, &stop_flag) {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            local_addr,
            stop,
            worker: Some(worker),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        let wake_target = if self.local_addr.is_ipv4() {
            SocketAddr::from(([127, 0, 0, 1], self.local_addr.port()))
        } else {
            SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], self.local_addr.port()))
        };
        if let Ok(sock) = UdpSocket::bind(if self.local_addr.is_ipv4() {
            "127.0.0.1:0"
        } else {
            "[::1]:0"
        }) {
            let _ = sock.send_to(b"", wake_target);
        }
    }
}

impl Drop for LanDiscoveryResponder {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_udp_probe_receives_exact_announce_and_ignores_invalid_packets() {
        assert_eq!(LAN_DISCOVERY_PORT, 43918);
        let info = LanDiscoveryInfo::with_default_features(
            "dev-host-36a".into(),
            "Workstation-01".into(),
            37277,
        );
        let responder =
            LanDiscoveryResponder::start_on("127.0.0.1:0".parse().unwrap(), info).unwrap();
        let target = responder.local_addr();

        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();

        // 1. Valid probe receives exact announce JSON with echoed nonce and features.
        let probe = r#"{"kind":"memoweave_discover_v1","nonce":"a1b2c3d4e5f6"}"#;
        client.send_to(probe.as_bytes(), target).unwrap();
        let mut buf = [0u8; 1024];
        let (n, _) = client.recv_from(&mut buf).unwrap();
        let announce: LanDiscoveryAnnounce = serde_json::from_slice(&buf[..n]).unwrap();
        assert_eq!(announce.kind, "memoweave_announce_v1");
        assert_eq!(announce.nonce, "a1b2c3d4e5f6");
        assert_eq!(announce.host_device_id, "dev-host-36a");
        assert_eq!(announce.host_name, "Workstation-01");
        assert_eq!(announce.sync_port, 37277);
        assert_eq!(announce.protocol_version, 1);
        assert_eq!(
            announce.features,
            vec![
                "mobile-schedule-v1".to_owned(),
                "mobile-hotwords-v1".to_owned(),
                "mobile-speaker-claim-v1".to_owned(),
                "mobile-kb-delta-v1".to_owned(),
            ]
        );

        // 2. Malformed / wrong-kind / invalid-nonce packets are ignored (no reply).
        client
            .set_read_timeout(Some(Duration::from_millis(120)))
            .unwrap();
        for bad in [
            r#"{"kind":"wrong_kind","nonce":"abc"}"#,
            r#"{"kind":"memoweave_discover_v1","nonce":""}"#,
            r#"{"kind":"memoweave_discover_v1","nonce":"bad nonce!"}"#,
            "not-json",
        ] {
            client.send_to(bad.as_bytes(), target).unwrap();
            assert!(client.recv_from(&mut buf).is_err());
        }

        // 3. Drop joins cleanly without leaking threads or hanging.
        let started_drop = std::time::Instant::now();
        drop(responder);
        assert!(started_drop.elapsed() < Duration::from_millis(400));
    }

    #[test]
    fn busy_port_bind_fails_gracefully() {
        let holder = UdpSocket::bind("127.0.0.1:0").unwrap();
        let busy_addr = holder.local_addr().unwrap();
        let info = LanDiscoveryInfo::with_default_features("dev".into(), "pc".into(), 37277);
        assert!(LanDiscoveryResponder::start_on(busy_addr, info).is_err());
    }

    #[test]
    fn announce_carries_certificate_and_live_pairing_active_state() {
        let active = Arc::new(AtomicBool::new(false));
        let probe_flag = active.clone();
        let info = LanDiscoveryInfo::with_default_features(
            "dev-host-41a".into(),
            "Workstation-41A".into(),
            37277,
        )
        .with_certificate("Y2VydC1kZXItYnl0ZXM".into(), "a".repeat(64))
        .with_pairing_active_provider(Arc::new(move || probe_flag.load(Ordering::Acquire)));

        let responder =
            LanDiscoveryResponder::start_on("127.0.0.1:0".parse().unwrap(), info).unwrap();
        let target = responder.local_addr();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();

        let query = |nonce: &str| -> LanDiscoveryAnnounce {
            let probe = format!(r#"{{"kind":"memoweave_discover_v1","nonce":"{nonce}"}}"#);
            client.send_to(probe.as_bytes(), target).unwrap();
            let mut buf = [0u8; 2048];
            let (n, _) = client.recv_from(&mut buf).unwrap();
            serde_json::from_slice(&buf[..n]).unwrap()
        };

        let first = query("nonce1");
        assert_eq!(first.certificate_der.as_deref(), Some("Y2VydC1kZXItYnl0ZXM"));
        assert_eq!(first.certificate_sha256.as_deref(), Some("a".repeat(64).as_str()));
        assert!(!first.pairing_active);

        thread::sleep(Duration::from_millis(265));
        active.store(true, Ordering::Release);
        let second = query("nonce2");
        assert!(second.pairing_active);

        thread::sleep(Duration::from_millis(265));
        active.store(false, Ordering::Release);
        let third = query("nonce3");
        assert!(!third.pairing_active);
    }

    #[test]
    fn discovery_rate_limiter_enforces_per_ip_cooldown_and_global_cap() {
        let mut limiter = DiscoveryRateLimiter::default();
        let base = Instant::now();
        let ip_a: IpAddr = "192.168.10.21".parse().unwrap();
        let ip_a_mapped: IpAddr = "::ffff:192.168.10.21".parse().unwrap();

        // 1. Per-IP 250ms cooldown blocks rapid repeats and IPv4-mapped IPv6 aliases.
        assert!(limiter.allow(ip_a, base));
        assert!(!limiter.allow(ip_a, base + Duration::from_millis(10)));
        assert!(!limiter.allow(ip_a_mapped, base + Duration::from_millis(249)));
        assert!(limiter.allow(ip_a, base + Duration::from_millis(250)));

        // 2. Global 20/s cap blocks amplification across distinct LAN peers once budget is exhausted.
        let mut fresh = DiscoveryRateLimiter::default();
        for host in 1u8..=20u8 {
            let peer: IpAddr = format!("192.168.10.{host}").parse().unwrap();
            assert!(
                fresh.allow(peer, base + Duration::from_millis(u64::from(host))),
                "first 20 distinct peers within 1s must be allowed"
            );
        }
        let peer21: IpAddr = "192.168.10.21".parse().unwrap();
        assert!(
            !fresh.allow(peer21, base + Duration::from_millis(100)),
            "21st reply within 1s must be dropped by global rate limit"
        );

        // 3. Budget recovers cleanly once the oldest entry exits the 1s sliding window.
        assert!(
            fresh.allow(peer21, base + Duration::from_millis(1005)),
            "reply must succeed after global 1s window advances"
        );
    }

    #[test]
    fn discovery_rejects_non_local_peers_and_throttles_live_udp_burst() {
        // 1. Live UDP burst from a single local peer gets throttled to 1 reply per 250ms cooldown.
        let info = LanDiscoveryInfo::with_default_features(
            "dev-host-rl".into(),
            "Workstation-RL".into(),
            37277,
        );
        let responder =
            LanDiscoveryResponder::start_on("127.0.0.1:0".parse().unwrap(), info.clone()).unwrap();
        let target = responder.local_addr();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        client
            .set_read_timeout(Some(Duration::from_millis(140)))
            .unwrap();

        let mut buf = [0u8; 2048];
        for i in 0..5 {
            let probe = format!(r#"{{"kind":"memoweave_discover_v1","nonce":"burst{i}"}}"#);
            client.send_to(probe.as_bytes(), target).unwrap();
        }
        let mut replies = 0usize;
        while client.recv_from(&mut buf).is_ok() {
            replies += 1;
        }
        assert_eq!(
            replies, 1,
            "rapid 5-packet burst from one peer must produce strictly 1 reply"
        );

        // After per-IP cooldown elapses, the next valid probe succeeds cleanly.
        thread::sleep(Duration::from_millis(265));
        let probe_after = r#"{"kind":"memoweave_discover_v1","nonce":"aftercooldown"}"#;
        client.send_to(probe_after.as_bytes(), target).unwrap();
        let (n, _) = client
            .recv_from(&mut buf)
            .expect("probe after 250ms cooldown must receive reply");
        let announce: LanDiscoveryAnnounce = serde_json::from_slice(&buf[..n]).unwrap();
        assert_eq!(announce.nonce, "aftercooldown");
        drop(responder);

        // 2. Non-local peers rejected by peer_filter receive zero UDP replies.
        let filtered = LanDiscoveryResponder::start_on_with_filter(
            "127.0.0.1:0".parse().unwrap(),
            info,
            Arc::new(|_| false),
        )
        .unwrap();
        client
            .send_to(probe_after.as_bytes(), filtered.local_addr())
            .unwrap();
        assert!(
            client.recv_from(&mut buf).is_err(),
            "peer rejected by local_address filter must receive no discovery announce"
        );
    }

    #[test]
    fn udp_error_recovery_rebinds_with_bounded_backoff_and_interruptible_sleep() {
        let mut recovery = UdpErrorRecoveryState::default();
        for _ in 0..(FATAL_ERRORS_BEFORE_REBIND - 1) {
            assert_eq!(
                recovery.record_fatal_error(),
                UdpErrorAction::ShortSleep(Duration::from_millis(SHORT_ERROR_SLEEP_MS))
            );
        }
        assert_eq!(
            recovery.record_fatal_error(),
            UdpErrorAction::RebindAfter(Duration::from_millis(200))
        );
        assert_eq!(recovery.next_rebind_backoff(), Duration::from_millis(400));
        assert_eq!(recovery.next_rebind_backoff(), Duration::from_millis(800));
        assert_eq!(recovery.next_rebind_backoff(), Duration::from_millis(1600));
        assert_eq!(recovery.next_rebind_backoff(), Duration::from_millis(2000));
        assert_eq!(recovery.next_rebind_backoff(), Duration::from_millis(2000));

        recovery.record_success();
        assert_eq!(
            recovery.record_fatal_error(),
            UdpErrorAction::ShortSleep(Duration::from_millis(SHORT_ERROR_SLEEP_MS))
        );

        // Verify dropping and rebinding an explicit fixed UDP port (matching production port 43918)
        // succeeds cleanly after Windows AFD/WFP async socket teardown finishes.
        let mut chosen_addr = None;
        for port in 43921u16..43980u16 {
            let candidate = SocketAddr::from(([127, 0, 0, 1], port));
            if let Ok(sock) = bind_discovery_socket(candidate) {
                assert_eq!(sock.local_addr().unwrap(), candidate);
                drop(sock);
                chosen_addr = Some(candidate);
                break;
            }
        }
        let addr = chosen_addr.expect("expected a free loopback test port in 43921..43980");
        let mut rebound = None;
        for _ in 0..25 {
            match bind_discovery_socket(addr) {
                Ok(sock) => {
                    rebound = Some(sock);
                    break;
                }
                Err(err) if err.kind() == ErrorKind::AddrInUse => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("unexpected UDP rebind error: {err}"),
            }
        }
        let rebound = rebound.expect("expected clean UDP socket rebind after Windows AFD teardown");
        assert_eq!(rebound.local_addr().unwrap(), addr);
        assert_eq!(
            rebound.read_timeout().unwrap(),
            Some(Duration::from_millis(250))
        );
        drop(rebound);

        // Verify sleep_interruptible exits immediately when stop_flag is raised.
        let stop = Arc::new(AtomicBool::new(true));
        let t0 = std::time::Instant::now();
        assert!(!sleep_interruptible(Duration::from_secs(5), &stop));
        assert!(t0.elapsed() < Duration::from_millis(100));
    }
}
