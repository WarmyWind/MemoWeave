//! Track 19: LAN auto-discovery UDP responder (`memoweave-lan-discovery-v1`).
//!
//! Listens on UDP port `43918` while Desktop PhoneSync is active and replies via
//! unicast with non-secret host metadata (`host_device_id`, `host_name`, `sync_port`,
//! `protocol_version`, `features`). Zero secrets or credentials ever leave this responder.

use serde::{Deserialize, Serialize};
use std::{
    io::ErrorKind,
    net::{SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub const LAN_DISCOVERY_PORT: u16 = 43918;
pub const LAN_DISCOVERY_PROTOCOL_VERSION: u32 = 1;
pub const DISCOVER_KIND: &str = "memoweave_discover_v1";
pub const ANNOUNCE_KIND: &str = "memoweave_announce_v1";
pub const MAX_DISCOVERY_PACKET_BYTES: usize = 512;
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

impl LanDiscoveryResponder {
    /// Start responder on `0.0.0.0:43918`. Returns `None` gracefully if port is busy
    /// so PhoneSync TLS listener startup is never blocked.
    pub fn try_start(info: LanDiscoveryInfo) -> Option<Self> {
        let addr = SocketAddr::from(([0, 0, 0, 0], LAN_DISCOVERY_PORT));
        Self::start_on(addr, info).ok()
    }

    pub fn start_on(bind_addr: SocketAddr, info: LanDiscoveryInfo) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(bind_addr)?;
        let _ = socket.set_broadcast(true);
        socket.set_read_timeout(Some(Duration::from_millis(250)))?;
        let local_addr = socket.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let worker = thread::Builder::new()
            .name("lan-discovery-v1".into())
            .spawn(move || {
                let mut buf = [0u8; MAX_DISCOVERY_PACKET_BYTES + 1];
                while !stop_flag.load(Ordering::Acquire) {
                    match socket.recv_from(&mut buf) {
                        Ok((len, peer)) => {
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            if len > MAX_DISCOVERY_PACKET_BYTES {
                                continue;
                            }
                            if let Some(nonce) = parse_discover_nonce(&buf[..len]) {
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
                                    let _ = socket.send_to(&payload, peer);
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
                            continue;
                        }
                        Err(_) => {
                            if stop_flag.load(Ordering::Acquire) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(20));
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

        active.store(true, Ordering::Release);
        let second = query("nonce2");
        assert!(second.pairing_active);

        active.store(false, Ordering::Release);
        let third = query("nonce3");
        assert!(!third.pairing_active);
    }
}
