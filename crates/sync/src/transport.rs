//! TLS 1.3 server authentication plus connection-specific Ed25519 device proof.
//! Pairing discovery is deliberately outside this authority boundary.
use crate::{
    device_trust::{DeviceTrust, EnableGate, Result, TrustError},
    pairing::{PairingMode, PairingWindow},
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use memoweave_domain::{DeviceId, Epochs};
use memoweave_storage::{CommandSpec, ModuleWriter, ReadView};
use rand::{RngCore, rngs::OsRng};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const AUTH_LIMIT: usize = 16 * 1024;
pub const FRAME_LIMIT: usize = 320 * 1024;
const FRAME_IO_TIMEOUT: Duration = Duration::from_secs(5);
const SERVER_IO_POLL: Duration = Duration::from_millis(80);
const NAME: &str = "memoweave.local";
const CACHE_RECEIPT_ALPN: &[u8] = b"memoweave-cache-receipts/1";
const PROOF_DOMAIN: &[u8] = b"MemoWeave/SYN/device-proof/v1\0";
const HTTP_OPEN: &[u8] =
    b"CONNECT /v1/sync HTTP/1.1\r\nHost: memoweave.local\r\nContent-Length: 0\r\n\r\n";
const HTTP_OK: &[u8] = b"HTTP/1.1 200 Connection Established\r\n\r\n";
pub type PairApproval = Arc<dyn Fn(DeviceId, [u8; 32]) -> bool + Send + Sync>;
pub type ContextPairApproval =
    Arc<dyn Fn(DeviceId, [u8; 32], PairingMode, &str) -> bool + Send + Sync>;
pub type OnPairedHook = Arc<dyn Fn(DeviceId, u64) + Send + Sync>;

pub struct HostIdentity {
    certificate: Vec<u8>,
    private_key: Zeroizing<Vec<u8>>,
}
impl HostIdentity {
    pub fn load_or_create(writer: &ModuleWriter, reader: &ReadView) -> Result<Self> {
        if let Some(identity) = Self::load(reader)? {
            return Ok(identity);
        }
        let key = rcgen::generate_simple_self_signed(vec![NAME.into()])
            .map_err(|_| TrustError::Transport)?;
        let certificate = key.cert.der().to_vec();
        let private_key = Zeroizing::new(key.signing_key.serialize_der());
        let spec = CommandSpec {
            idempotency_key: "syn:host-identity:v1".into(),
            input_hash: format!("{:x}", Sha256::digest(b"syn:host-identity:v1")),
            epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            compare_and_swap: vec![],
        };
        writer
            .command(
                &spec,
                || Ok(()),
                |tx| {
                    tx.execute(
                        "INSERT OR IGNORE INTO syn_identity VALUES(1,?1,?2)",
                        rusqlite::params![certificate, private_key.as_slice()],
                    )?;
                    Ok(serde_json::json!({"created":true}))
                },
            )
            .map_err(|_| TrustError::Storage)?;
        Self::load(reader)?.ok_or(TrustError::Storage)
    }
    fn load(reader: &ReadView) -> Result<Option<Self>> {
        let rows = reader
            .query(|c| {
                c.query_map(
                    "SELECT certificate,private_key FROM syn_identity WHERE singleton=1",
                    [],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
            })
            .map_err(|_| TrustError::Storage)?;
        Ok(rows.into_iter().next().map(|(certificate, key)| Self {
            certificate,
            private_key: Zeroizing::new(key),
        }))
    }
    pub fn certificate(&self) -> &[u8] {
        &self.certificate
    }
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.certificate)
    }
    fn config(&self) -> Result<Arc<ServerConfig>> {
        let mut config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|_| TrustError::Transport)?
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(self.certificate.clone())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.private_key.to_vec())),
                )
                .map_err(|_| TrustError::Transport)?;
        config.alpn_protocols = vec![CACHE_RECEIPT_ALPN.to_vec(), b"http/1.1".to_vec()];
        config.max_early_data_size = 0;
        config.send_tls13_tickets = 0;
        Ok(Arc::new(config))
    }
}
pub fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    schema_version: u32,
    nonce: [u8; 32],
    host_fingerprint: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthRequest {
    device_id: DeviceId,
    public_key: [u8; 32],
    signature: Vec<u8>,
    pairing_token: Option<String>,
}
impl Drop for AuthRequest {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Some(token) = &mut self.pairing_token {
            token.zeroize();
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthAck {
    generation: u64,
}

fn proof(challenge: &Challenge, device: DeviceId) -> Vec<u8> {
    let mut bytes = PROOF_DOMAIN.to_vec();
    bytes.extend_from_slice(&challenge.nonce);
    bytes.extend_from_slice(challenge.host_fingerprint.as_bytes());
    bytes.extend_from_slice(device.to_string().as_bytes());
    bytes
}
fn write_frame(stream: &mut impl Write, bytes: &[u8], limit: usize) -> Result<()> {
    if bytes.is_empty() || bytes.len() > limit {
        return Err(TrustError::Rejected);
    }
    stream
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .and_then(|_| stream.write_all(bytes))
        .and_then(|_| stream.flush())
        .map_err(|_| TrustError::Transport)
}
fn read_frame(stream: &mut impl Read, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut size = [0u8; 4];
    stream
        .read_exact(&mut size)
        .map_err(|_| TrustError::Transport)?;
    let size = u32::from_be_bytes(size) as usize;
    if size == 0 || size > limit {
        return Err(TrustError::Rejected);
    }
    let mut bytes = Zeroizing::new(vec![0; size]);
    stream
        .read_exact(&mut bytes)
        .map_err(|_| TrustError::Transport)?;
    Ok(bytes)
}
fn socket(stream: &TcpStream) -> Result<()> {
    // Accepted sockets inherit the listener's nonblocking mode on Windows.
    stream
        .set_nonblocking(false)
        .map_err(|_| TrustError::Transport)?;
    stream
        .set_read_timeout(Some(FRAME_IO_TIMEOUT))
        .map_err(|_| TrustError::Transport)?;
    stream
        .set_write_timeout(Some(FRAME_IO_TIMEOUT))
        .map_err(|_| TrustError::Transport)?;
    stream.set_nodelay(true).map_err(|_| TrustError::Transport)
}

/// Creating the identity/window does not listen. Binding requires current explicit enable authority.
pub struct EnabledEndpoint {
    listener: Mutex<Option<TcpListener>>,
    identity: Arc<HostIdentity>,
    trust: Arc<DeviceTrust>,
    pairing: Arc<PairingWindow>,
    gate: EnableGate,
    active: Arc<AtomicBool>,
    approval: PairApproval,
    context_approval: Option<ContextPairApproval>,
    on_paired: Option<OnPairedHook>,
}
impl EnabledEndpoint {
    pub fn bind(
        address: SocketAddr,
        identity: Arc<HostIdentity>,
        trust: Arc<DeviceTrust>,
        pairing: Arc<PairingWindow>,
        gate: EnableGate,
        approval: PairApproval,
    ) -> Result<Self> {
        if !(gate)() {
            return Err(TrustError::Rejected);
        }
        let listener = TcpListener::bind(address).map_err(|_| TrustError::Transport)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| TrustError::Transport)?;
        Ok(Self {
            listener: Mutex::new(Some(listener)),
            identity,
            trust,
            pairing,
            gate,
            active: Arc::new(AtomicBool::new(true)),
            approval,
            context_approval: None,
            on_paired: None,
        })
    }
    pub fn with_context_approval(mut self, approval: ContextPairApproval) -> Self {
        self.context_approval = Some(approval);
        self
    }
    pub fn with_on_paired(mut self, hook: OnPairedHook) -> Self {
        self.on_paired = Some(hook);
        self
    }
    pub fn local_addr(&self) -> Result<SocketAddr> {
        self.listener
            .lock()
            .map_err(|_| TrustError::Transport)?
            .as_ref()
            .ok_or(TrustError::Rejected)?
            .local_addr()
            .map_err(|_| TrustError::Transport)
    }
    pub fn disable(&self) {
        self.active.store(false, Ordering::Release);
        self.pairing.close();
        if let Ok(mut listener) = self.listener.lock() {
            *listener = None;
        }
    }
    /// Caller owns accept scheduling/concurrency. No business data is read before successful device proof.
    pub fn accept(&self) -> Result<AuthenticatedChannel> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            if !(self.gate)() || !self.active.load(Ordering::Acquire) {
                self.disable();
                return Err(TrustError::Rejected);
            }
            let result = self
                .listener
                .lock()
                .map_err(|_| TrustError::Transport)?
                .as_ref()
                .ok_or(TrustError::Rejected)?
                .accept();
            match result {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(_) => return Err(TrustError::Transport),
            }
        };
        socket(&stream)?;
        self.authenticate(stream)
    }
    fn authenticate(&self, stream: TcpStream) -> Result<AuthenticatedChannel> {
        let stream = ServerIo::new(stream, self.active.clone(), self.gate.clone())?;
        let mut conn =
            ServerConnection::new(self.identity.config()?).map_err(|_| TrustError::Transport)?;
        conn.set_buffer_limit(Some(FRAME_LIMIT));
        let mut tls = StreamOwned::new(conn, stream);
        while tls.conn.is_handshaking() {
            tls.conn
                .complete_io(&mut tls.sock)
                .map_err(|_| TrustError::Transport)?;
        }
        let alpn = tls.conn.alpn_protocol();
        if tls.conn.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3)
            || (alpn != Some(b"http/1.1") && alpn != Some(CACHE_RECEIPT_ALPN))
        {
            return Err(TrustError::Rejected);
        }
        let mut header = vec![0; HTTP_OPEN.len()];
        tls.read_exact(&mut header)
            .map_err(|_| TrustError::Transport)?;
        if header != HTTP_OPEN {
            return Err(TrustError::Rejected);
        }
        tls.write_all(HTTP_OK)
            .and_then(|_| tls.flush())
            .map_err(|_| TrustError::Transport)?;
        let mut nonce = [0; 32];
        OsRng.fill_bytes(&mut nonce);
        let challenge = Challenge {
            schema_version: 1,
            nonce,
            host_fingerprint: self.identity.fingerprint(),
        };
        write_frame(
            &mut tls,
            &serde_json::to_vec(&challenge).map_err(|_| TrustError::Rejected)?,
            AUTH_LIMIT,
        )?;
        let raw = read_frame(&mut tls, AUTH_LIMIT)?;
        let request: AuthRequest =
            serde_json::from_slice(&raw).map_err(|_| TrustError::Rejected)?;
        let key =
            VerifyingKey::from_bytes(&request.public_key).map_err(|_| TrustError::Rejected)?;
        let signature =
            Signature::from_slice(&request.signature).map_err(|_| TrustError::Rejected)?;
        key.verify_strict(&proof(&challenge, request.device_id), &signature)
            .map_err(|_| TrustError::Rejected)?;
        if !(self.gate)() || !self.active.load(Ordering::Acquire) {
            return Err(TrustError::Rejected);
        }
        let record = if let Some(token) = &request.pairing_token {
            let mode = self.pairing.consume_with_mode(token)?;
            let approved = if let Some(ctx_approval) = &self.context_approval {
                ctx_approval(request.device_id, request.public_key, mode, token)
            } else {
                (self.approval)(request.device_id, request.public_key)
            };
            if !approved {
                return Err(TrustError::Rejected);
            }
            if !(self.gate)() || !self.active.load(Ordering::Acquire) {
                return Err(TrustError::Rejected);
            }
            let paired = self.trust.pair(request.device_id, request.public_key)?;
            if let Some(hook) = &self.on_paired {
                hook(paired.device_id, paired.generation);
            }
            paired
        } else {
            let record = self.trust.current(request.device_id)?;
            if record.public_key != request.public_key {
                return Err(TrustError::Rejected);
            }
            record
        };
        self.trust.check(record.device_id, record.generation)?;
        write_frame(
            &mut tls,
            &serde_json::to_vec(&AuthAck {
                generation: record.generation,
            })
            .map_err(|_| TrustError::Rejected)?,
            AUTH_LIMIT,
        )?;
        Ok(AuthenticatedChannel {
            tls,
            device_id: record.device_id,
            generation: record.generation,
            trust: self.trust.clone(),
            gate: self.gate.clone(),
            active: self.active.clone(),
        })
    }
}

// On Windows a blocked read can hold up host shutdown even after another
// socket handle calls shutdown. Poll the owned socket with the same overall
// read/write budget, so closing the native listener cancels in-flight TLS IO.
struct ServerIo {
    stream: TcpStream,
    active: Arc<AtomicBool>,
    gate: EnableGate,
}
impl ServerIo {
    fn new(stream: TcpStream, active: Arc<AtomicBool>, gate: EnableGate) -> Result<Self> {
        stream
            .set_read_timeout(Some(SERVER_IO_POLL))
            .map_err(|_| TrustError::Transport)?;
        stream
            .set_write_timeout(Some(SERVER_IO_POLL))
            .map_err(|_| TrustError::Transport)?;
        Ok(Self {
            stream,
            active,
            gate,
        })
    }
    fn io(
        &mut self,
        mut operation: impl FnMut(&mut TcpStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let deadline = Instant::now() + FRAME_IO_TIMEOUT;
        loop {
            if !self.active.load(Ordering::Acquire) || !(self.gate)() {
                return Err(io::ErrorKind::NotConnected.into());
            }
            match operation(&mut self.stream) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) && Instant::now() < deadline =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
}
impl Read for ServerIo {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.io(|stream| stream.read(buffer))
    }
}
impl Write for ServerIo {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.io(|stream| stream.write(buffer))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub struct AuthenticatedChannel {
    tls: StreamOwned<ServerConnection, ServerIo>,
    device_id: DeviceId,
    generation: u64,
    trust: Arc<DeviceTrust>,
    gate: EnableGate,
    active: Arc<AtomicBool>,
}
impl AuthenticatedChannel {
    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }
    pub fn trust_generation(&self) -> u64 {
        self.generation
    }
    pub(crate) fn supports_cache_receipts(&self) -> bool {
        self.tls.conn.alpn_protocol() == Some(CACHE_RECEIPT_ALPN)
    }
    pub(crate) fn transfer_permit(&self) -> EnableGate {
        let active = self.active.clone();
        let gate = self.gate.clone();
        let trust = self.trust.clone();
        let device = self.device_id;
        let generation = self.generation;
        Arc::new(move || {
            active.load(Ordering::Acquire) && gate() && trust.check(device, generation).is_ok()
        })
    }
    pub fn check_current(&self) -> Result<()> {
        if !(self.gate)() || !self.active.load(Ordering::Acquire) {
            return Err(TrustError::Rejected);
        }
        self.trust.check(self.device_id, self.generation)
    }
    pub fn receive(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        self.check_current()?;
        let bytes = read_frame(&mut self.tls, FRAME_LIMIT)?;
        self.check_current()?;
        Ok(bytes)
    }
    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.check_current()?;
        write_frame(&mut self.tls, bytes, FRAME_LIMIT)?;
        self.check_current()
    }
}

/// Rust reference client; Android implements the same bounded framing and signature transcript.
pub struct PhoneIdentity {
    pub device_id: DeviceId,
    signing_key: SigningKey,
}
impl PhoneIdentity {
    pub fn generate(device_id: DeviceId) -> Self {
        Self {
            device_id,
            signing_key: SigningKey::generate(&mut OsRng),
        }
    }
    pub fn from_secret(device_id: DeviceId, secret: [u8; 32]) -> Self {
        Self {
            device_id,
            signing_key: SigningKey::from_bytes(&secret),
        }
    }
    pub fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }
}
pub struct PhoneChannel {
    tls: StreamOwned<ClientConnection, TcpStream>,
    pub generation: u64,
}
impl PhoneChannel {
    pub fn connect(
        address: SocketAddr,
        certificate: &[u8],
        expected_fingerprint: &str,
        identity: &PhoneIdentity,
        token: Option<&str>,
    ) -> Result<Self> {
        if fingerprint(certificate) != expected_fingerprint {
            return Err(TrustError::Rejected);
        }
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(certificate.to_vec()))
            .map_err(|_| TrustError::Rejected)?;
        let mut config =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|_| TrustError::Transport)?
                .with_root_certificates(roots)
                .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        config.enable_early_data = false;
        let mut conn = ClientConnection::new(
            Arc::new(config),
            ServerName::try_from(NAME.to_string()).map_err(|_| TrustError::Rejected)?,
        )
        .map_err(|_| TrustError::Transport)?;
        conn.set_buffer_limit(Some(FRAME_LIMIT));
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))
            .map_err(|_| TrustError::Transport)?;
        socket(&stream)?;
        let mut tls = StreamOwned::new(conn, stream);
        tls.write_all(HTTP_OPEN)
            .and_then(|_| tls.flush())
            .map_err(|_| TrustError::Transport)?;
        let mut header = vec![0; HTTP_OK.len()];
        tls.read_exact(&mut header)
            .map_err(|_| TrustError::Transport)?;
        if header != HTTP_OK {
            return Err(TrustError::Rejected);
        }
        let raw = read_frame(&mut tls, AUTH_LIMIT)?;
        if tls.conn.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3)
            || tls.conn.alpn_protocol() != Some(b"http/1.1")
        {
            return Err(TrustError::Rejected);
        }
        let challenge: Challenge =
            serde_json::from_slice(&raw).map_err(|_| TrustError::Rejected)?;
        if challenge.schema_version != 1 || challenge.host_fingerprint != expected_fingerprint {
            return Err(TrustError::Rejected);
        }
        let request = AuthRequest {
            device_id: identity.device_id,
            public_key: identity.public_key(),
            signature: identity
                .signing_key
                .sign(&proof(&challenge, identity.device_id))
                .to_bytes()
                .to_vec(),
            pairing_token: token.map(str::to_owned),
        };
        let bytes = Zeroizing::new(serde_json::to_vec(&request).map_err(|_| TrustError::Rejected)?);
        write_frame(&mut tls, &bytes, AUTH_LIMIT)?;
        if token.is_some() {
            tls.sock
                .set_read_timeout(Some(Duration::from_secs(60)))
                .map_err(|_| TrustError::Transport)?;
        }
        let raw = read_frame(&mut tls, AUTH_LIMIT)?;
        tls.sock
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|_| TrustError::Transport)?;
        let ack: AuthAck = serde_json::from_slice(&raw).map_err(|_| TrustError::Rejected)?;
        if ack.generation == 0 {
            return Err(TrustError::Rejected);
        }
        Ok(Self {
            tls,
            generation: ack.generation,
        })
    }
    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        write_frame(&mut self.tls, bytes, FRAME_LIMIT)
    }
    pub fn receive(&mut self) -> Result<Zeroizing<Vec<u8>>> {
        read_frame(&mut self.tls, FRAME_LIMIT)
    }
}
