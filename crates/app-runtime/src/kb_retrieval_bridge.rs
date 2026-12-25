//! Ephemeral per-turn loopback HTTP/1.1 read-only retrieval server for external harnesses (`work_mode` only).
use crate::{
    kb_index::{compute_query_vector, contains_ascii_word, cosine_similarity, compute_node_vector, extract_terms, match_synonym_groups},
    kb_store::KbStore,
};
use memoweave_domain::{DeviceId, Epochs, OccurrenceTime, RunId, SourceKind, SourceRef, StreamId};
use memoweave_execution::RetrievalBridgeSpec;
use memoweave_ingestion::{SourceRecord, SourceStore};
use memoweave_memory::MemoryRepository;
use memoweave_policy::UseScope;
use memoweave_retrieval::{
    FulltextIndex, QuerySpec,
    fulltext::FulltextQuery,
    semantic::{SemanticHit, SemanticIndex},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_TOOL_CALL_BODY_BYTES: usize = 64 * 1024;
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_ITEMS: usize = 12;
const MAX_RESPONSE_CHARS: usize = 4_500;
const MAX_SLICE_CHARS: usize = 3_000;
const DEFAULT_MAX_CALLS: usize = 8;
const MAX_CONCURRENT_CONNS: usize = 4;
const REQUEST_DEADLINE: Duration = Duration::from_secs(3);
const READ_POLL_SLICE: Duration = Duration::from_millis(150);

pub type PermitSourceFn = Arc<dyn Fn(&SourceRecord) -> bool + Send + Sync>;
pub type BridgeSemanticSearchFn = Arc<dyn Fn(&str, usize) -> Vec<SemanticHit> + Send + Sync>;

#[derive(Clone)]
pub struct RetrievalBridgeConfig {
    pub sources: Arc<SourceStore>,
    pub memory: Option<Arc<MemoryRepository>>,
    pub kb: Option<Arc<KbStore>>,
    pub fulltext: Option<Arc<FulltextIndex>>,
    pub semantic: Option<Arc<SemanticIndex>>,
    pub semantic_search: Option<BridgeSemanticSearchFn>,
    pub processing_epochs: Option<Epochs>,
    pub retrieval_scope: UseScope,
    pub permit_source: PermitSourceFn,
    pub allowed_source_ids: Option<BTreeSet<String>>,
    pub max_calls: usize,
    pub allow_visual_chat_context: bool,
    pub perception: Option<Arc<crate::perception_policy::PerceptionStore>>,
    pub turn_visuals: Option<Arc<std::sync::Mutex<crate::visual_context::TurnVisualsDir>>>,
    pub app_control_root: Option<std::sync::Weak<crate::desktop_root::DesktopRoot>>,
    pub allow_high_risk: bool,
}

pub struct RetrievalBridgeHandle {
    url: String,
    token: Zeroizing<String>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    worker_exited: Arc<AtomicBool>,
    active_conns: Arc<AtomicUsize>,
    #[cfg(test)]
    calls_used: Arc<AtomicUsize>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for RetrievalBridgeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetrievalBridgeHandle")
            .field("url", &self.url)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

fn mint_token() -> Zeroizing<String> {
    let mut h = Sha256::new();
    for _ in 0..3 {
        h.update(uuid::Uuid::new_v4().as_bytes());
    }
    Zeroizing::new(format!("{:x}", h.finalize()))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn record_timestamp_ms(sources: &SourceStore, record: &SourceRecord) -> i64 {
    match &record.time.occurred {
        OccurrenceTime::Known { at } => at.utc.timestamp_millis(),
        OccurrenceTime::Interval { range } => range.start.utc.timestamp_millis(),
        OccurrenceTime::Unknown { .. } => {
            let now_ms = chrono::Utc::now().timestamp_millis();
            let mtime_raw = sources
                .imported_modified_at(&record.source)
                .map(|t| t.utc.timestamp_millis());
            crate::folder_organizer::effective_file_work_ms(
                mtime_raw,
                &record.display_name,
                &record.display_name,
                now_ms,
            )
            .unwrap_or_else(|| record.time.captured_at.utc.timestamp_millis())
        }
    }
}

fn recency_multiplier(ts_ms: Option<i64>, ref_ms: i64) -> f64 {
    let Some(ts) = ts_ms else {
        return 1.0;
    };
    let age_days = ((ref_ms - ts).max(0) as f64) / 86_400_000.0;
    1.0 + 0.15 * (-age_days / 180.0).exp()
}

pub(crate) fn parse_source_ref_key(sid: &str) -> Option<SourceRef> {
    let mut parts = sid.split(':');
    let dev = parts.next()?.parse::<uuid::Uuid>().ok()?;
    let stream = parts.next()?.parse::<uuid::Uuid>().ok()?;
    let seq = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SourceRef {
        device_id: DeviceId::try_from(dev).ok()?,
        stream_id: StreamId::try_from(stream).ok()?,
        sequence: seq,
    })
}

fn format_recorded_at(sources: &SourceStore, record: &SourceRecord) -> Option<String> {
    let ts_ms = record_timestamp_ms(sources, record);
    chrono::DateTime::from_timestamp_millis(ts_ms).map(|t| {
        t.with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
}

fn source_kind_str(kind: &SourceKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

fn source_permitted(cfg: &RetrievalBridgeConfig, record: &SourceRecord) -> bool {
    if record.use_scope != UseScope::LongTerm {
        return false;
    }
    if !(cfg.permit_source)(record) {
        return false;
    }
    if let Some(allow) = &cfg.allowed_source_ids {
        let key = record.source.idempotency_key();
        if !allow.contains(&key) {
            return false;
        }
    }
    true
}

/// Strict source-policy & allowlist gate for `StoredTimelineEntry` across both
/// `POST /v1/search_memory` and `POST /v1/query_kg`: requires ALL attached `SourceRef`s
/// (`source_ref` + `extra_source_refs`) to satisfy both `allowed_source_ids` and `permit_source`.
fn timeline_entry_permitted(
    cfg: &RetrievalBridgeConfig,
    entry: &crate::kb_store::StoredTimelineEntry,
) -> bool {
    let refs: Vec<&SourceRef> = entry
        .source_ref
        .iter()
        .chain(entry.extra_source_refs.iter())
        .collect();
    if !refs.is_empty() {
        return refs.iter().all(|r| {
            if let Some(allow) = &cfg.allowed_source_ids
                && !allow.contains(&r.idempotency_key())
            {
                return false;
            }
            match cfg.sources.current(r, &UseScope::LongTerm) {
                Ok(rec) => source_permitted(cfg, &rec),
                Err(_) => false,
            }
        });
    }
    if let Some(allow) = &cfg.allowed_source_ids {
        return allow.contains(&format!("timeline:{}", entry.id));
    }
    true
}

/// Strict fail-closed source-policy & allowlist gate for `kbg_audio_bookmarks` in `POST /v1/query_kg`.
fn bookmark_permitted(
    cfg: &RetrievalBridgeConfig,
    kb: &KbStore,
    source_id: Option<&str>,
    timeline_entry_id: Option<&str>,
    allowed_timeline_ids: &BTreeSet<String>,
) -> bool {
    if let Some(sid) = source_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(allow) = &cfg.allowed_source_ids
            && !allow.contains(sid)
        {
            return false;
        }
        let Some(sref) = parse_source_ref_key(sid) else {
            return false;
        };
        match cfg.sources.current(&sref, &UseScope::LongTerm) {
            Ok(rec) => {
                if !source_permitted(cfg, &rec) {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    if let Some(tid) = timeline_entry_id.map(str::trim).filter(|s| !s.is_empty()) {
        if !allowed_timeline_ids.contains(tid) {
            let Some(eid) = uuid::Uuid::parse_str(tid)
                .ok()
                .and_then(|u| memoweave_domain::EntityId::try_from(u).ok())
            else {
                return false;
            };
            let Ok(Some(entry)) = kb.get_timeline_entry(eid) else {
                return false;
            };
            let archived = kb
                .list_archives()
                .ok()
                .and_then(|a| a.get(&("timeline".into(), tid.to_owned())).map(|v| v.archived))
                .unwrap_or(false);
            if entry.deleted
                || entry.entry_type == "tombstone"
                || archived
                || !timeline_entry_permitted(cfg, &entry)
            {
                return false;
            }
        }
        return true;
    }
    if cfg.allowed_source_ids.is_some() {
        return source_id.map(str::trim).is_some_and(|s| !s.is_empty());
    }
    true
}

struct BridgeState {
    cfg: RetrievalBridgeConfig,
    token: Zeroizing<String>,
    listen_port: u16,
    stop: Arc<AtomicBool>,
    worker_exited: Arc<AtomicBool>,
    calls_used: Arc<AtomicUsize>,
    max_calls: usize,
    active_conns: Arc<AtomicUsize>,
}

struct WorkerExitGuard(Arc<AtomicBool>);
impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

struct ActiveConnGuard(Arc<AtomicUsize>);
impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_conn(counter: &Arc<AtomicUsize>) -> Option<ActiveConnGuard> {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= MAX_CONCURRENT_CONNS {
            return None;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(ActiveConnGuard(counter.clone())),
            Err(actual) => cur = actual,
        }
    }
}

fn is_allowed_host(raw: &str, listen_port: u16) -> bool {
    let host = raw.trim();
    if host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let expected_ip = format!("127.0.0.1:{listen_port}");
    let expected_local = format!("localhost:{listen_port}");
    host.eq_ignore_ascii_case(&expected_ip) || host.eq_ignore_ascii_case(&expected_local)
}

enum ReadStep {
    Bytes(usize),
    Eof,
    TimedOut,
    Stopped,
    IoError,
}

fn read_with_deadline(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> ReadStep {
    loop {
        if stop.load(Ordering::Acquire) {
            return ReadStep::Stopped;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return ReadStep::TimedOut;
        };
        let _ = stream.set_read_timeout(Some(remaining.min(READ_POLL_SLICE)));
        match stream.read(buf) {
            Ok(0) => return ReadStep::Eof,
            Ok(n) => return ReadStep::Bytes(n),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => return ReadStep::IoError,
        }
    }
}

impl RetrievalBridgeHandle {
    pub fn start(config: RetrievalBridgeConfig) -> Option<Self> {
        if config.retrieval_scope != UseScope::LongTerm && config.app_control_root.is_none() {
            return None;
        }
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let addr = listener.local_addr().ok()?;
        let url = format!("http://127.0.0.1:{}", addr.port());
        let token = mint_token();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_exited = Arc::new(AtomicBool::new(false));
        let calls_used = Arc::new(AtomicUsize::new(0));
        let active_conns = Arc::new(AtomicUsize::new(0));
        let max_calls = if config.max_calls == 0 { DEFAULT_MAX_CALLS } else { config.max_calls };
        let state = Arc::new(BridgeState {
            cfg: config,
            token: token.clone(),
            listen_port: addr.port(),
            stop: stop.clone(),
            worker_exited: worker_exited.clone(),
            calls_used: calls_used.clone(),
            max_calls,
            active_conns: active_conns.clone(),
        });
        let worker = std::thread::Builder::new()
            .name("memoweave-retrieval-bridge".into())
            .spawn(move || {
                serve_loop(listener, state);
            })
            .ok()?;
        Some(Self {
            url,
            token,
            addr,
            stop,
            worker_exited,
            active_conns,
            #[cfg(test)]
            calls_used,
            worker: Some(worker),
        })
    }

    pub fn spec(&self) -> RetrievalBridgeSpec {
        RetrievalBridgeSpec {
            url: self.url.clone(),
            token: self.token.clone(),
        }
    }

    #[cfg(test)]
    pub fn calls_used(&self) -> usize {
        self.calls_used.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for RetrievalBridgeHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Bounded wake-up retry loop so blocking `listener.accept()` ALWAYS exits cleanly within
        // <1.5s even under shutdown CPU/backlog contention (zero indefinite join deadlock!).
        let wake_deadline = Instant::now() + Duration::from_millis(1500);
        while !self.worker_exited.load(Ordering::Acquire) && Instant::now() < wake_deadline {
            let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(150));
            let spin_end = (Instant::now() + Duration::from_millis(25)).min(wake_deadline);
            while !self.worker_exited.load(Ordering::Acquire) && Instant::now() < spin_end {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if self.worker_exited.load(Ordering::Acquire)
            && let Some(w) = self.worker.take()
        {
            let _ = w.join();
        }
        let wait_deadline = Instant::now() + Duration::from_millis(400);
        while self.active_conns.load(Ordering::Acquire) > 0 && Instant::now() < wait_deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn write_response(stream: &mut TcpStream, status: u16, reason: &str, body: &Value) {
    write_response_with_cap(stream, status, reason, body, Some(MAX_RESPONSE_CHARS));
}

fn write_response_with_cap(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    body: &Value,
    char_cap: Option<usize>,
) {
    let mut text = serde_json::to_string(body).unwrap_or_else(|_| "{}".into());
    if let Some(cap) = char_cap
        && text.chars().count() > cap
    {
        let mut trimmed = body.clone();
        trim_json_to_char_cap(&mut trimmed, cap);
        text = serde_json::to_string(&trimmed).unwrap_or_else(|_| "{}".into());
    }
    let bytes = text.as_bytes();
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        bytes.len()
    );
    let mut frame = Vec::with_capacity(header.len() + bytes.len());
    frame.extend_from_slice(header.as_bytes());
    frame.extend_from_slice(bytes);
    let _ = stream.write_all(&frame);
    let _ = stream.flush();
}

fn trim_json_to_char_cap(val: &mut Value, cap: usize) {
    if let Some(obj) = val.as_object_mut() {
        for key in ["items", "nodes", "edges", "memory_entities"] {
            if let Some(arr) = obj.get_mut(key).and_then(Value::as_array_mut) {
                while arr.len() > MAX_ITEMS {
                    arr.pop();
                }
            }
        }
        while serde_json::to_string(&*obj).is_ok_and(|s| s.chars().count() > cap) {
            let mut shrank = false;
            for key in ["items", "edges", "memory_entities", "nodes"] {
                if let Some(arr) = obj.get_mut(key).and_then(Value::as_array_mut)
                    && arr.len() > 1
                {
                    arr.pop();
                    shrank = true;
                    break;
                }
            }
            if !shrank {
                if let Some(Value::String(t)) = obj.get_mut("text")
                    && t.chars().count() > 256
                {
                    *t = t.chars().take(t.chars().count() / 2).collect();
                    continue;
                }
                break;
            }
        }
    }
}

fn serve_loop(listener: TcpListener, state: Arc<BridgeState>) {
    let _exit_guard = WorkerExitGuard(state.worker_exited.clone());
    while !state.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if state.stop.load(Ordering::Acquire) {
                    break;
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let Some(guard) = try_acquire_conn(&state.active_conns) else {
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                    write_response(
                        &mut stream,
                        503,
                        "Service Unavailable",
                        &json!({"error": "bridge_busy"}),
                    );
                    continue;
                };
                let conn_state = state.clone();
                if std::thread::Builder::new()
                    .name("memoweave-bridge-conn".into())
                    .spawn(move || {
                        let _guard = guard;
                        handle_conn(&mut stream, &conn_state);
                    })
                    .is_err()
                {
                    // Guard drops cleanly when spawn fails; nothing else needed.
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(_) => break,
        }
    }
}

fn handle_conn(stream: &mut TcpStream, state: &BridgeState) {
    let cfg = &state.cfg;
    let expected_token = state.token.as_str();
    let calls_used = &state.calls_used;
    let max_calls = state.max_calls;
    let deadline = Instant::now() + REQUEST_DEADLINE;

    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        match read_with_deadline(stream, &mut chunk, deadline, &state.stop) {
            ReadStep::Bytes(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                if buf.len() > MAX_HEADER_BYTES {
                    write_response(
                        stream,
                        431,
                        "Header Too Large",
                        &json!({"error": "header_too_large"}),
                    );
                    return;
                }
            }
            ReadStep::TimedOut => {
                write_response(
                    stream,
                    408,
                    "Request Timeout",
                    &json!({"error": "request_timeout"}),
                );
                return;
            }
            ReadStep::Eof | ReadStep::Stopped | ReadStep::IoError => return,
        }
    };
    let head_str = match std::str::from_utf8(&buf[..header_end]) {
        Ok(s) => s,
        Err(_) => {
            write_response(stream, 400, "Bad Request", &json!({"error": "invalid_http"}));
            return;
        }
    };
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("").split('?').next().unwrap_or("").to_owned();
    let mut content_len: usize = 0;
    let mut got_token: Option<String> = None;
    let mut host_count: usize = 0;
    let mut host_forbidden = false;
    let mut origin_forbidden = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("host") {
                host_count += 1;
                if host_count > 1 || !is_allowed_host(v, state.listen_port) {
                    host_forbidden = true;
                }
            } else if k.eq_ignore_ascii_case("origin") {
                if !v.trim().is_empty() {
                    origin_forbidden = true;
                }
            } else if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(usize::MAX);
            } else if k.eq_ignore_ascii_case("x-memoweave-token") {
                got_token = Some(v.trim().to_owned());
            } else if k.eq_ignore_ascii_case("authorization") {
                let raw = v.trim();
                if raw.len() > 7 && raw.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ") {
                    got_token = Some(raw[7..].trim().to_owned());
                }
            }
        }
    }
    if host_forbidden {
        write_response(stream, 403, "Forbidden", &json!({"error": "forbidden_host"}));
        return;
    }
    if origin_forbidden {
        write_response(stream, 403, "Forbidden", &json!({"error": "forbidden_origin"}));
        return;
    }
    let is_tools_list = method == "GET" && path == "/v1/tools/list";
    let is_health = method == "GET" && path == "/v1/health";
    if !is_tools_list && !is_health && method != "POST" {
        write_response(stream, 405, "Method Not Allowed", &json!({"error": "method_not_allowed"}));
        return;
    }
    let Some(tok) = got_token else {
        write_response(stream, 401, "Unauthorized", &json!({"error": "unauthorized"}));
        return;
    };
    if !constant_time_eq(tok.as_bytes(), expected_token.as_bytes()) {
        write_response(stream, 401, "Unauthorized", &json!({"error": "unauthorized"}));
        return;
    }
    if is_health {
        let root_opt = cfg.app_control_root.as_ref().and_then(|w| w.upgrade());
        let payload = crate::app_control_registry::AppControlRegistry::bridge_diagnostics_payload(
            root_opt.as_deref(),
            calls_used.load(Ordering::Acquire),
            max_calls,
            cfg.retrieval_scope == UseScope::LongTerm,
            cfg.allow_high_risk,
            state.active_conns.load(Ordering::Acquire),
            MAX_CONCURRENT_CONNS,
        );
        write_response_with_cap(stream, 200, "OK", &payload, None);
        return;
    }
    if is_tools_list {
        let payload = crate::app_control_registry::AppControlRegistry::list_mcp_tools();
        write_response_with_cap(stream, 200, "OK", &payload, None);
        return;
    }
    let max_body = if path == "/v1/tools/call" {
        MAX_TOOL_CALL_BODY_BYTES
    } else {
        MAX_BODY_BYTES
    };
    if content_len > max_body {
        write_response(stream, 413, "Payload Too Large", &json!({"error": "payload_too_large"}));
        return;
    }
    let body_start = header_end + 4;
    while buf.len() < body_start + content_len {
        match read_with_deadline(stream, &mut chunk, deadline, &state.stop) {
            ReadStep::Bytes(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > body_start + max_body {
                    write_response(
                        stream,
                        413,
                        "Payload Too Large",
                        &json!({"error": "payload_too_large"}),
                    );
                    return;
                }
            }
            ReadStep::Eof => break,
            ReadStep::TimedOut => {
                write_response(
                    stream,
                    408,
                    "Request Timeout",
                    &json!({"error": "request_timeout"}),
                );
                return;
            }
            ReadStep::Stopped | ReadStep::IoError => return,
        }
    }
    let body_slice = &buf[body_start..buf.len().min(body_start + content_len)];
    let remaining = if max_calls == usize::MAX {
        usize::MAX
    } else {
        let used = calls_used.fetch_add(1, Ordering::AcqRel) + 1;
        if used > max_calls {
            calls_used.store(max_calls, Ordering::Release);
            write_response(stream, 429, "Too Many Requests", &json!({"error": "call_limit_exceeded", "calls_remaining": 0}));
            return;
        }
        max_calls.saturating_sub(used)
    };
    if path == "/v1/tools/call" {
        let (status, reason, resp) = handle_tools_call(cfg, body_slice, remaining);
        write_response_with_cap(stream, status, reason, &resp, None);
        return;
    }
    if cfg.retrieval_scope != UseScope::LongTerm {
        write_response(
            stream,
            403,
            "Forbidden",
            &json!({"error": "memory_scope_not_authorized", "calls_remaining": remaining}),
        );
        return;
    }
    let (status, reason, resp) = match path.as_str() {
        "/v1/search_memory" => handle_search_memory(cfg, body_slice, remaining),
        "/v1/query_kg" => handle_query_kg(cfg, body_slice, remaining),
        "/v1/filter_timeline" => handle_filter_timeline(cfg, body_slice, remaining),
        "/v1/get_source_slice" => handle_get_source_slice(cfg, body_slice, remaining),
        "/v1/list_visual_sources" => handle_list_visual_sources(cfg, body_slice, remaining),
        _ => (404, "Not Found", json!({"error": "not_found"})),
    };
    write_response(stream, status, reason, &resp);
}

#[derive(Deserialize)]
struct ToolCallReq {
    name: String,
    #[serde(default)]
    arguments: Value,
}

fn handle_tools_call(
    cfg: &RetrievalBridgeConfig,
    body: &[u8],
    remaining: usize,
) -> (u16, &'static str, Value) {
    let Ok(req) = serde_json::from_slice::<ToolCallReq>(body) else {
        return (
            400,
            "Bad Request",
            json!({
                "ok": false,
                "result": null,
                "error": { "code": "invalid_json", "message": "工具调用请求体不是合法 JSON。" },
                "approval_required": false,
            }),
        );
    };
    let name = req.name.trim();
    let args = if req.arguments.is_null() {
        json!({})
    } else {
        req.arguments
    };
    // Back-compat alias routing if a client sends legacy 5 tool names to /v1/tools/call
    if matches!(
        name,
        "memoweave_search_memory"
            | "memoweave_query_kg"
            | "memoweave_filter_timeline"
            | "memoweave_get_source_slice"
            | "memoweave_list_visual_sources"
    ) {
        if cfg.retrieval_scope != UseScope::LongTerm {
            return (
                403,
                "Forbidden",
                json!({
                    "ok": false,
                    "result": null,
                    "error": { "code": "memory_scope_not_authorized", "message": "当前对话未授权读取长期工作记忆。" },
                    "approval_required": false,
                }),
            );
        }
        let raw = serde_json::to_vec(&args).unwrap_or_else(|_| b"{}".to_vec());
        let (st, _, val) = match name {
            "memoweave_search_memory" => handle_search_memory(cfg, &raw, remaining),
            "memoweave_query_kg" => handle_query_kg(cfg, &raw, remaining),
            "memoweave_filter_timeline" => handle_filter_timeline(cfg, &raw, remaining),
            "memoweave_get_source_slice" => handle_get_source_slice(cfg, &raw, remaining),
            _ => handle_list_visual_sources(cfg, &raw, remaining),
        };
        if st >= 400 {
            return (
                st,
                "Error",
                json!({
                    "ok": false,
                    "result": null,
                    "error": { "code": val["error"].as_str().unwrap_or("tool_failed"), "message": "检索工具执行失败。" },
                    "approval_required": false,
                }),
            );
        }
        return (
            200,
            "OK",
            json!({
                "ok": true,
                "result": val,
                "error": null,
                "approval_required": false,
            }),
        );
    }
    if crate::app_control_registry::AppControlRegistry::is_memory_scoped_tool(name)
        && cfg.retrieval_scope != UseScope::LongTerm
    {
        return (
            403,
            "Forbidden",
            json!({
                "ok": false,
                "result": null,
                "error": { "code": "memory_scope_not_authorized", "message": "当前对话未授权读取或修改长期工作记忆。" },
                "approval_required": false,
            }),
        );
    }
    let Some(root) = cfg.app_control_root.as_ref().and_then(|w| w.upgrade()) else {
        return (
            503,
            "Service Unavailable",
            json!({
                "ok": false,
                "result": null,
                "error": { "code": "app_control_unavailable", "message": "织记核心控制服务当前不可用。" },
                "approval_required": false,
            }),
        );
    };
    let outcome = crate::app_control_registry::AppControlRegistry::execute_from_bridge_scoped(
        &root,
        name,
        &args,
        cfg,
    );
    (
        200,
        "OK",
        serde_json::to_value(outcome).unwrap_or_else(|_| json!({"ok": false})),
    )
}

#[derive(Deserialize)]
struct SearchMemoryReq {
    query: String,
    limit: Option<usize>,
    source_kind: Option<String>,
}

#[derive(Deserialize)]
struct QueryKgReq {
    query: String,
    hops: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct FilterTimelineReq {
    date_from: Option<String>,
    date_to: Option<String>,
    query: Option<String>,
    source_kind: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct SourceSliceReq {
    source_id: String,
    offset_chars: Option<usize>,
    max_chars: Option<usize>,
}

#[derive(Deserialize, Default)]
struct ListVisualSourcesReq {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn score_text_match(query_lc: &str, label: &str, text: &str) -> f64 {
    let query_lc = query_lc.trim();
    if query_lc.is_empty() {
        return 0.0;
    }
    let lbl_lc = label.to_lowercase();
    let txt_lc = text.to_lowercase();
    let (bigrams, ascii) = extract_terms(query_lc);
    let q_syns = match_synonym_groups(query_lc);
    let mut score = 0.0f64;
    if lbl_lc == query_lc || (query_lc.chars().count() >= 2 && lbl_lc.contains(query_lc)) {
        score += 12.0;
    } else if query_lc.chars().count() >= 2 && txt_lc.contains(query_lc) {
        score += 10.0;
    }
    if bigrams.is_empty() && ascii.is_empty() && q_syns.is_empty() {
        return score;
    }
    for bg in &bigrams {
        if lbl_lc.contains(bg.as_str()) {
            score += 3.5;
        } else if txt_lc.contains(bg.as_str()) {
            score += 2.0;
        }
    }
    for w in &ascii {
        if contains_ascii_word(&lbl_lc, w) {
            score += 4.0;
        } else if contains_ascii_word(&txt_lc, w) {
            score += 2.5;
        }
    }
    if !q_syns.is_empty() {
        let hits = q_syns.intersection(&match_synonym_groups(&format!("{lbl_lc} {txt_lc}"))).count();
        score += hits as f64 * 1.8;
    }
    if score > 0.0 {
        let qv = compute_query_vector(query_lc);
        let dv = compute_node_vector(label, &[], &[], &text.chars().take(1200).collect::<String>());
        score += (cosine_similarity(&qv, &dv).max(0.0) as f64) * 3.0;
    }
    score
}

fn best_excerpt(text: &str, query_lc: &str, max_chars: usize) -> String {
    crate::kb_context::query_centered_summary(text, query_lc, max_chars)
        .trim()
        .to_owned()
}

struct MemoryCandidate {
    source_id: String,
    label: String,
    source_kind: String,
    recorded_at: Option<String>,
    timestamp_ms: Option<i64>,
    tags: Vec<String>,
    excerpt: String,
    fts_rank: Option<usize>,
    sem_rank: Option<usize>,
    tl_rank: Option<usize>,
    screen_rank: Option<usize>,
}

fn collect_fts_candidates(
    cfg: &RetrievalBridgeConfig,
    fts: &FulltextIndex,
    query_raw: &str,
    q_lc: &str,
    kind_filter: Option<&str>,
    out: &mut BTreeMap<String, MemoryCandidate>,
) {
    let epochs = cfg
        .processing_epochs
        .clone()
        .unwrap_or(Epochs { policy: 1, deletion: 1 });
    let fq = FulltextQuery {
        query: QuerySpec {
            schema_version: 1,
            query_id: RunId::new(),
            revision: 1,
            text: query_raw.to_owned(),
            event_refs: vec![],
            project_hint: None,
            period: None,
            known_at: None,
            use_scope: UseScope::LongTerm,
        },
        processing_epochs: epochs,
        limit: 64,
    };
    let Ok(res) = fts.search(&fq) else {
        return;
    };
    let mut seen = BTreeSet::new();
    let mut rank = 0usize;
    let mut prev_score: Option<f64> = None;
    for hit in res.hits {
        let sid = hit.reference.source.idempotency_key();
        if !seen.insert(sid.clone()) {
            continue;
        }
        let Ok(rec) = cfg.sources.current(&hit.reference.source, &UseScope::LongTerm) else {
            continue;
        };
        if !source_permitted(cfg, &rec) {
            continue;
        }
        let sk = source_kind_str(&rec.kind);
        if kind_filter.is_some_and(|f| sk != f) {
            continue;
        }
        if prev_score.is_none_or(|p| (hit.rank - p).abs() > 1e-6) {
            rank += 1;
            prev_score = Some(hit.rank);
        }
        out.insert(
            sid.clone(),
            MemoryCandidate {
                source_id: sid,
                label: rec.display_name.clone(),
                source_kind: sk,
                recorded_at: format_recorded_at(&cfg.sources, &rec),
                timestamp_ms: Some(record_timestamp_ms(&cfg.sources, &rec)),
                tags: Vec::new(),
                excerpt: best_excerpt(&hit.exact_text, q_lc, 280),
                fts_rank: Some(rank),
                sem_rank: None,
                tl_rank: None,
                screen_rank: None,
            },
        );
    }
}

fn collect_semantic_candidates(
    cfg: &RetrievalBridgeConfig,
    query_raw: &str,
    q_lc: &str,
    kind_filter: Option<&str>,
    out: &mut BTreeMap<String, MemoryCandidate>,
) {
    let Some(sem_fn) = &cfg.semantic_search else {
        return;
    };
    if let Some(sem_idx) = &cfg.semantic
        && !sem_idx.has_vectors(&UseScope::LongTerm).unwrap_or(false)
    {
        return;
    }
    let hits = sem_fn(query_raw, 48);
    let mut seen = BTreeSet::new();
    let mut rank = 0usize;
    let mut prev_score: Option<f64> = None;
    for hit in hits {
        if hit.score < 0.18 {
            continue;
        }
        let sid = hit.reference.source.idempotency_key();
        if !seen.insert(sid.clone()) {
            continue;
        }
        let Ok(rec) = cfg.sources.current(&hit.reference.source, &UseScope::LongTerm) else {
            continue;
        };
        if !source_permitted(cfg, &rec) {
            continue;
        }
        let sk = source_kind_str(&rec.kind);
        if kind_filter.is_some_and(|f| sk != f) {
            continue;
        }
        if prev_score.is_none_or(|p| (p - hit.score).abs() > 1e-6) {
            rank += 1;
            prev_score = Some(hit.score);
        }
        out.entry(sid.clone())
            .and_modify(|c| {
                c.sem_rank = Some(c.sem_rank.map_or(rank, |old| old.min(rank)));
            })
            .or_insert_with(|| MemoryCandidate {
                source_id: sid,
                label: rec.display_name.clone(),
                source_kind: sk,
                recorded_at: format_recorded_at(&cfg.sources, &rec),
                timestamp_ms: Some(record_timestamp_ms(&cfg.sources, &rec)),
                tags: Vec::new(),
                excerpt: best_excerpt(&hit.exact_text, q_lc, 280),
                fts_rank: None,
                sem_rank: Some(rank),
                tl_rank: None,
                screen_rank: None,
            });
    }
}

fn collect_catalog_fallback_candidates(
    cfg: &RetrievalBridgeConfig,
    q_lc: &str,
    kind_filter: Option<&str>,
    out: &mut BTreeMap<String, MemoryCandidate>,
) {
    let Ok(cat) = cfg.sources.long_term_text_catalog(256, 2048, 8 << 20, || true) else {
        return;
    };
    let mut seen = BTreeSet::new();
    let mut hits: Vec<(f64, MemoryCandidate)> = Vec::new();
    for r in cat.references {
        let sid = r.source.idempotency_key();
        if !seen.insert(sid.clone()) {
            continue;
        }
        let Ok(rec) = cfg.sources.current(&r.source, &UseScope::LongTerm) else {
            continue;
        };
        if !source_permitted(cfg, &rec) {
            continue;
        }
        let sk = source_kind_str(&rec.kind);
        if kind_filter.is_some_and(|f| sk != f) {
            continue;
        }
        let Ok(view) = cfg.sources.view(&r.source, &UseScope::LongTerm) else {
            continue;
        };
        let text: String = view.units.iter().map(|u| u.text.as_str()).collect::<Vec<_>>().join("\n");
        let sc = score_text_match(q_lc, &rec.display_name, &text);
        if sc >= 2.0 {
            hits.push((
                sc,
                MemoryCandidate {
                    source_id: sid,
                    label: rec.display_name.clone(),
                    source_kind: sk,
                    recorded_at: format_recorded_at(&cfg.sources, &rec),
                    timestamp_ms: Some(record_timestamp_ms(&cfg.sources, &rec)),
                    tags: Vec::new(),
                    excerpt: best_excerpt(&text, q_lc, 280),
                    fts_rank: None,
                    sem_rank: None,
                    tl_rank: None,
                    screen_rank: None,
                },
            ));
        }
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut rank = 0usize;
    let mut prev: Option<f64> = None;
    for (sc, mut cand) in hits {
        if prev.is_none_or(|p| (p - sc).abs() > 1e-6) {
            rank += 1;
            prev = Some(sc);
        }
        cand.fts_rank = Some(rank);
        out.insert(cand.source_id.clone(), cand);
    }
}

fn collect_timeline_candidates(
    cfg: &RetrievalBridgeConfig,
    q_lc: &str,
    kind_filter: Option<&str>,
    broad_recency: bool,
    now_ms: i64,
    out: &mut BTreeMap<String, MemoryCandidate>,
) {
    let Some(kb) = &cfg.kb else { return };
    if !kb.is_readable() {
        return;
    }
    let Ok(entries) = kb.list_timeline_entries(false) else {
        return;
    };
    let archives = kb.list_archives().unwrap_or_default();
    let mut hits: Vec<(f64, MemoryCandidate)> = Vec::new();
    for e in entries {
        if e.deleted
            || e.entry_type == "tombstone"
            || archives.get(&("timeline".into(), e.id.to_string())).is_some_and(|a| a.archived)
        {
            continue;
        }
        if kind_filter.is_some_and(|f| e.source_type.to_lowercase() != f) {
            continue;
        }
        if !timeline_entry_permitted(cfg, &e) {
            continue;
        }
        let sid = e
            .source_ref
            .as_ref()
            .map(|s| s.idempotency_key())
            .unwrap_or_else(|| format!("timeline:{}", e.id));
        let is_recent_active = e.occurred_ms >= crate::kb_context::MIN_VALID_WORK_MS
            && now_ms.saturating_sub(e.occurred_ms) <= crate::kb_context::RECENT_WINDOW_MS
            && !crate::kb_context::node_is_historical(&e.tags, e.occurred_ms, now_ms);
        let sc = score_text_match(q_lc, &e.title, &e.body);
        if sc >= 2.5 || (broad_recency && is_recent_active) {
            let eff_score = if sc >= 2.5 {
                sc
            } else {
                // Recent active timeline items rank by freshness for broad recency queries.
                let age_days = (now_ms.saturating_sub(e.occurred_ms).max(0) as f64) / 86_400_000.0;
                3.0 + (-age_days / 14.0).exp()
            };
            hits.push((
                eff_score,
                MemoryCandidate {
                    source_id: sid,
                    label: e.title,
                    source_kind: e.source_type,
                    recorded_at: Some(format!("{} {}", e.occurred_date, e.occurred_time).trim().to_owned()),
                    timestamp_ms: Some(e.occurred_ms),
                    tags: e.tags,
                    excerpt: best_excerpt(&e.body, q_lc, 260),
                    fts_rank: None,
                    sem_rank: None,
                    tl_rank: None,
                    screen_rank: None,
                },
            ));
        }
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut rank = 0usize;
    let mut prev: Option<f64> = None;
    for (sc, mut cand) in hits {
        if prev.is_none_or(|p| (p - sc).abs() > 1e-6) {
            rank += 1;
            prev = Some(sc);
        }
        cand.tl_rank = Some(rank);
        out.entry(cand.source_id.clone())
            .and_modify(|existing| {
                existing.tl_rank = Some(existing.tl_rank.map_or(rank, |old| old.min(rank)));
                if existing.tags.is_empty() && !cand.tags.is_empty() {
                    existing.tags = cand.tags.clone();
                }
            })
            .or_insert(cand);
    }
}

fn collect_screen_visual_candidates(
    cfg: &RetrievalBridgeConfig,
    q_lc: &str,
    kind_filter: Option<&str>,
    out: &mut BTreeMap<String, MemoryCandidate>,
) {
    if cfg.allowed_source_ids.is_some() {
        return;
    }
    if kind_filter.is_some_and(|f| f != "screen" && f != "visual") {
        return;
    }
    let Some(pcp) = &cfg.perception else {
        return;
    };
    let Ok(visuals) = pcp.list_event_visuals() else {
        return;
    };
    let mut hits: Vec<(f64, MemoryCandidate)> = Vec::new();
    for (_, v) in visuals {
        let summary = v.visual_summary.unwrap_or_default();
        let label = v.window_label.unwrap_or_else(|| "屏幕画面".into());
        if summary.trim().is_empty() && label.trim().is_empty() {
            continue;
        }
        let sc = score_text_match(q_lc, &label, &summary);
        if sc >= 2.2 {
            let rec_at = chrono::DateTime::from_timestamp_millis(v.updated_ms).map(|t| {
                t.with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            });
            hits.push((
                sc,
                MemoryCandidate {
                    source_id: format!("screen:{}", v.event_id),
                    label,
                    source_kind: "screen".into(),
                    recorded_at: rec_at,
                    timestamp_ms: Some(v.updated_ms),
                    tags: vec!["屏幕OCR".into()],
                    excerpt: best_excerpt(&summary, q_lc, 260),
                    fts_rank: None,
                    sem_rank: None,
                    tl_rank: None,
                    screen_rank: None,
                },
            ));
        }
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut rank = 0usize;
    let mut prev: Option<f64> = None;
    for (sc, mut cand) in hits {
        if prev.is_none_or(|p| (p - sc).abs() > 1e-6) {
            rank += 1;
            prev = Some(sc);
        }
        cand.screen_rank = Some(rank);
        out.entry(cand.source_id.clone())
            .and_modify(|existing| {
                existing.screen_rank = Some(existing.screen_rank.map_or(rank, |old| old.min(rank)));
            })
            .or_insert(cand);
    }
}

fn candidate_modality(source_kind: &str) -> &'static str {
    match source_kind.to_ascii_lowercase().as_str() {
        "audio" | "voice" | "mobile" | "meeting" => "voice",
        "screen" | "visual" | "ocr" => "screen",
        _ => "document",
    }
}

fn handle_search_memory(cfg: &RetrievalBridgeConfig, body: &[u8], remaining: usize) -> (u16, &'static str, Value) {
    let Ok(req) = serde_json::from_slice::<SearchMemoryReq>(body) else {
        return (400, "Bad Request", json!({"error": "invalid_json"}));
    };
    let query_raw = req.query.trim();
    let q_lc = query_raw.to_lowercase();
    if q_lc.is_empty() {
        return (400, "Bad Request", json!({"error": "empty_query"}));
    }
    let limit = req.limit.unwrap_or(8).clamp(1, MAX_ITEMS);
    let kind_filter = req.source_kind.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let now_ms = chrono::Utc::now().timestamp_millis();
    let recency_intent = crate::kb_context::query_has_recency_intent(query_raw);
    let broad_recency = recency_intent && crate::kb_context::is_broad_recency_work_query(query_raw);
    let mut candidates: BTreeMap<String, MemoryCandidate> = BTreeMap::new();
    if let Some(fts) = &cfg.fulltext {
        collect_fts_candidates(cfg, fts, query_raw, &q_lc, kind_filter.as_deref(), &mut candidates);
    } else {
        collect_catalog_fallback_candidates(cfg, &q_lc, kind_filter.as_deref(), &mut candidates);
    }
    collect_semantic_candidates(cfg, query_raw, &q_lc, kind_filter.as_deref(), &mut candidates);
    collect_timeline_candidates(
        cfg,
        &q_lc,
        kind_filter.as_deref(),
        broad_recency,
        now_ms,
        &mut candidates,
    );
    collect_screen_visual_candidates(cfg, &q_lc, kind_filter.as_deref(), &mut candidates);

    let cand_snap: Vec<(String, &'static str, Option<i64>)> = candidates
        .values()
        .map(|c| (c.source_id.clone(), candidate_modality(&c.source_kind), c.timestamp_ms))
        .collect();
    let mut corroborated_ids: BTreeSet<String> = BTreeSet::new();
    let mut cross_modal_links: Vec<Value> = Vec::new();
    for i in 0..cand_snap.len() {
        let (ref id_a, mod_a, ts_a) = cand_snap[i];
        let Some(ta) = ts_a.filter(|&t| t >= crate::kb_context::MIN_VALID_WORK_MS) else {
            continue;
        };
        for (id_b, mod_b, ts_b) in cand_snap.iter().skip(i + 1) {
            if mod_a == *mod_b {
                continue;
            }
            let Some(tb) = ts_b.filter(|&t| t >= crate::kb_context::MIN_VALID_WORK_MS) else {
                continue;
            };
            let delta = (ta - tb).abs();
            if delta <= crate::kb_context::cross_modal::CROSS_MODAL_WINDOW_MS {
                corroborated_ids.insert(id_a.clone());
                corroborated_ids.insert(id_b.clone());
                if cross_modal_links.len() < 6 {
                    cross_modal_links.push(json!({
                        "modality_a": mod_a,
                        "source_a": id_a,
                        "modality_b": mod_b,
                        "source_b": id_b,
                        "time_delta_minutes": delta / 60_000,
                    }));
                }
            }
        }
    }

    let newest_ms = candidates.values().filter_map(|c| c.timestamp_ms).max().unwrap_or(now_ms);
    let ref_ms = now_ms.max(newest_ms);
    let has_recent_candidate = candidates.values().any(|c| {
        let ts = c.timestamp_ms.unwrap_or(0);
        !crate::kb_context::node_is_historical(&c.tags, ts, now_ms)
    });
    let mut scored: Vec<(f64, i64, String, Value, bool)> = candidates
        .into_values()
        .filter_map(|c| {
            let ts = c.timestamp_ms.unwrap_or(0);
            let is_hist = crate::kb_context::node_is_historical(&c.tags, ts, now_ms);
            if broad_recency && has_recent_candidate && is_hist {
                return None;
            }
            let mut rrf = 0.0f64;
            if let Some(r) = c.fts_rank { rrf += 1.0 / (60.0 + r as f64); }
            if let Some(r) = c.sem_rank { rrf += 1.0 / (60.0 + r as f64); }
            if let Some(r) = c.tl_rank { rrf += 1.0 / (60.0 + r as f64); }
            if let Some(r) = c.screen_rank { rrf += 0.95 / (60.0 + r as f64); }
            if corroborated_ids.contains(&c.source_id) {
                rrf *= 1.12;
            }
            let mut final_score = rrf * recency_multiplier(c.timestamp_ms, ref_ms);
            if recency_intent && is_hist {
                final_score *= 0.08;
            }
            let work_date = crate::kb_context::format_work_date(ts);
            let recency_status = crate::kb_context::compute_recency_status(&c.tags, ts, now_ms);
            let sid = c.source_id.clone();
            let mut item = json!({
                "source_id": c.source_id,
                "label": c.label,
                "source_kind": c.source_kind,
                "modality": candidate_modality(&c.source_kind),
                "recorded_at": c.recorded_at,
                "excerpt": c.excerpt,
            });
            if let Some(wd) = work_date {
                item["work_date"] = json!(wd);
            }
            if let Some(rs) = recency_status {
                item["recency_status"] = json!(rs);
            }
            Some((final_score, ts, sid, item, !is_hist))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let total_matched = scored.len();
    let has_recent_returned = scored.iter().take(limit).any(|x| x.4);
    let items: Vec<Value> = scored.into_iter().take(limit).map(|(_, _, _, v, _)| v).collect();
    let mut payload = json!({
        "items": items,
        "total_matched": total_matched,
        "calls_remaining": remaining,
    });
    if !cross_modal_links.is_empty() {
        payload["cross_modal_links"] = json!(cross_modal_links);
    }
    if recency_intent {
        let current_date = crate::kb_context::current_shanghai_date();
        let guidance = crate::kb_context::temporal_guidance_for_recency(
            &current_date,
            has_recent_returned,
        );
        payload["current_date"] = json!(current_date);
        payload["temporal_guidance"] = json!(guidance);
    }
    (200, "OK", payload)
}

fn handle_query_kg(cfg: &RetrievalBridgeConfig, body: &[u8], remaining: usize) -> (u16, &'static str, Value) {
    let Ok(req) = serde_json::from_slice::<QueryKgReq>(body) else {
        return (400, "Bad Request", json!({"error": "invalid_json"}));
    };
    let q = req.query.trim();
    if q.is_empty() {
        return (400, "Bad Request", json!({"error": "empty_query"}));
    }
    let hops = req.hops.unwrap_or(2).clamp(1, 3);
    let limit = req.limit.unwrap_or(10).clamp(1, 10);
    let recency_intent = crate::kb_context::query_has_recency_intent(q);
    let sub = cfg
        .kb
        .as_ref()
        .and_then(|kb| {
            let emb = kb.active_embedder();
            let allow_tl =
                |entry: &crate::kb_store::StoredTimelineEntry| timeline_entry_permitted(cfg, entry);
            let allow_bm = |sid: Option<&str>, tid: Option<&str>, allowed_tls: &BTreeSet<String>| {
                bookmark_permitted(cfg, kb, sid, tid, allowed_tls)
            };
            let cm_scope = crate::kb_context::cross_modal::CrossModalScope {
                allow_screen_visuals: cfg.allowed_source_ids.is_none() && cfg.perception.is_some(),
                allow_sqlite_screen_fallback: false,
                allow_timeline: Some(&allow_tl),
                allow_bookmark: Some(&allow_bm),
            };
            let pcp_for_scope = if cm_scope.allow_screen_visuals {
                cfg.perception.as_deref()
            } else {
                None
            };
            let allow_visual_weave_refs =
                cfg.allow_visual_chat_context && cfg.allowed_source_ids.is_none();
            crate::kb_context::query_kb_context_scoped_with_visual_weave(
                kb,
                pcp_for_scope,
                Some(&cm_scope),
                allow_visual_weave_refs,
                q,
                hops,
                limit,
                24,
                emb.as_deref(),
            )
        })
        .unwrap_or_default();
    let mut mem_entities: Vec<Value> = Vec::new();
    if let Some(mem) = &cfg.memory
        && let Ok(all) = mem.list_entities(256)
        && !all.is_empty()
    {
        let entity_ids: Vec<String> = all.iter().map(|rev| format!("entity:{}", rev.entity.id)).collect();
        let overrides = cfg
            .kb
            .as_ref()
            .and_then(|kb| kb.get_overrides_by_ids(&entity_ids).ok())
            .unwrap_or_default();
        let archived = cfg
            .kb
            .as_ref()
            .and_then(|kb| kb.list_archived_node_ids(&entity_ids).ok())
            .unwrap_or_default();
        let merges = cfg
            .kb
            .as_ref()
            .and_then(|kb| kb.list_merges().ok())
            .unwrap_or_default();
        let q_lc = q.to_lowercase();
        let mut hits: Vec<(f64, Value)> = Vec::new();
        for rev in all {
            let e = rev.entity;
            let nid = format!("entity:{}", e.id);
            if archived.contains(&nid) || KbStore::resolve_merge_target(&merges, &nid) != nid {
                continue;
            }
            let ov = overrides.get(&nid);
            if ov.is_some_and(|o| o.deleted) {
                continue;
            }
            let name = ov
                .and_then(|o| o.title.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or(e.name);
            let mut aliases = e.aliases;
            if let Some(ov_al) = ov.and_then(|o| o.aliases.as_ref()) {
                for a in ov_al {
                    let clean = a.trim();
                    if !clean.is_empty()
                        && !aliases.iter().any(|x| x.trim().eq_ignore_ascii_case(clean))
                    {
                        aliases.push(clean.to_owned());
                    }
                }
            }
            let summary = ov.and_then(|o| o.summary.as_deref()).unwrap_or("");
            let tags = ov
                .and_then(|o| o.tags.as_deref())
                .unwrap_or(&[])
                .join(" ");
            let hay = format!("{} {} {} {}", name, aliases.join(" "), tags, summary);
            let sc = score_text_match(&q_lc, &name, &hay);
            if sc >= 2.0 {
                let mut item = json!({
                    "entity_id": e.id.to_string(),
                    "node_id": nid,
                    "kind": ov
                        .and_then(|o| o.kind.clone())
                        .unwrap_or_else(|| format!("{:?}", e.kind).to_lowercase()),
                    "name": name,
                    "aliases": aliases,
                });
                if !summary.trim().is_empty() {
                    item["summary"] = json!(summary.chars().take(400).collect::<String>());
                }
                hits.push((sc, item));
            }
        }
        hits.sort_by(|a, b| b.0.total_cmp(&a.0));
        mem_entities = hits.into_iter().take(limit.min(6)).map(|(_, v)| v).collect();
    }
    let mut payload = json!({
        "nodes": sub.nodes,
        "edges": sub.edges,
        "memory_entities": mem_entities,
        "calls_remaining": remaining,
    });
    if !sub.cross_modal_evidence.is_empty() {
        payload["cross_modal_evidence"] = json!(sub.cross_modal_evidence);
    }
    if !sub.cross_modal_links.is_empty() {
        payload["cross_modal_links"] = json!(sub.cross_modal_links);
    }
    if !sub.decision_evolutions.is_empty() {
        payload["decision_evolutions"] = json!(sub.decision_evolutions);
    }
    if !sub.open_commitments.is_empty() {
        payload["open_commitments"] = json!(sub.open_commitments);
    }
    if !sub.workstreams.is_empty() {
        payload["workstreams"] = json!(sub.workstreams);
    }
    if !sub.weave_insights.is_empty() {
        payload["weave_insights"] = json!(sub.weave_insights);
    }
    if recency_intent {
        let current_date = crate::kb_context::current_shanghai_date();
        let has_recent = sub
            .nodes
            .iter()
            .any(|n| n.recency_status.as_deref() == Some("近期活跃"));
        let guidance = crate::kb_context::temporal_guidance_for_recency(&current_date, has_recent);
        payload["current_date"] = json!(current_date);
        payload["temporal_guidance"] = json!(guidance);
    }
    (200, "OK", payload)
}

fn handle_filter_timeline(cfg: &RetrievalBridgeConfig, body: &[u8], remaining: usize) -> (u16, &'static str, Value) {
    let Ok(req) = serde_json::from_slice::<FilterTimelineReq>(body) else {
        return (400, "Bad Request", json!({"error": "invalid_json"}));
    };
    let limit = req.limit.unwrap_or(10).clamp(1, MAX_ITEMS);
    let d_from = req.date_from.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let d_to = req.date_to.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let q_lc = req.query.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let sk_f = req.source_kind.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let mut rows: Vec<(String, Value)> = Vec::new();
    if let Some(kb) = &cfg.kb
        && kb.is_readable()
        && let Ok(entries) = kb.list_timeline_entries(false)
    {
        let archives = kb.list_archives().unwrap_or_default();
        for e in entries {
            if e.deleted
                || e.entry_type == "tombstone"
                || archives
                    .get(&("timeline".into(), e.id.to_string()))
                    .is_some_and(|a| a.archived)
                || !timeline_entry_permitted(cfg, &e)
            {
                continue;
            }
            if let Some(f) = d_from
                && e.occurred_date.as_str() < f
            {
                continue;
            }
            if let Some(t) = d_to
                && e.occurred_date.as_str() > t
            {
                continue;
            }
            if let Some(ref k) = sk_f
                && e.source_type.to_lowercase() != *k
            {
                continue;
            }
            if let Some(ref ql) = q_lc
                && score_text_match(ql, &e.title, &e.body) < 2.0
            {
                continue;
            }
            let sort_key = format!("{} {}", e.occurred_date, e.occurred_time);
            rows.push((
                sort_key,
                json!({
                    "id": e.id.to_string(),
                    "source_id": e.source_ref.as_ref().map(|s| s.idempotency_key()),
                    "title": e.title,
                    "entry_type": e.entry_type,
                    "source_kind": e.source_type,
                    "occurred_date": e.occurred_date,
                    "occurred_time": e.occurred_time,
                    "excerpt": e.body.chars().take(240).collect::<String>(),
                }),
            ));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let items: Vec<Value> = rows.into_iter().take(limit).map(|(_, v)| v).collect();
    (200, "OK", json!({"items": items, "calls_remaining": remaining}))
}

fn handle_get_source_slice(cfg: &RetrievalBridgeConfig, body: &[u8], remaining: usize) -> (u16, &'static str, Value) {
    let Ok(req) = serde_json::from_slice::<SourceSliceReq>(body) else {
        return (400, "Bad Request", json!({"error": "invalid_json"}));
    };
    let sid = req.source_id.trim();
    if sid.is_empty() || sid.len() > 256 {
        return (400, "Bad Request", json!({"error": "invalid_source_id"}));
    }
    let offset = req.offset_chars.unwrap_or(0);
    let max_chars = req.max_chars.unwrap_or(2000).clamp(1, MAX_SLICE_CHARS);
    let direct_ref = parse_source_ref_key(sid);
    let found_ref = if let Some(sr) = direct_ref
        && cfg.sources.current(&sr, &UseScope::LongTerm).is_ok()
    {
        Some(sr)
    } else if let Ok(cat) = cfg.sources.long_term_text_catalog(512, 4096, 16 << 20, || true) {
        cat.references
            .into_iter()
            .find(|r| r.source.idempotency_key() == sid)
            .map(|r| r.source)
    } else {
        None
    };
    if let Some(sr) = found_ref
        && let Ok(rec) = cfg.sources.current(&sr, &UseScope::LongTerm)
    {
        if !source_permitted(cfg, &rec) {
            return (403, "Forbidden", json!({"error": "source_not_authorized", "calls_remaining": remaining}));
        }
        if let Ok(view) = cfg.sources.view(&sr, &UseScope::LongTerm) {
            let full: String = view.units.iter().map(|u| u.text.as_str()).collect::<Vec<_>>().join("\n");
            let chars: Vec<char> = full.chars().collect();
            let total_chars = chars.len();
            let start = offset.min(total_chars);
            let end = (start + max_chars).min(total_chars);
            let slice: String = chars[start..end].iter().collect();
            return (
                200,
                "OK",
                json!({
                    "source_id": sid,
                    "label": rec.display_name,
                    "source_kind": source_kind_str(&rec.kind),
                    "recorded_at": format_recorded_at(&cfg.sources, &rec),
                    "offset_chars": start,
                    "total_chars": total_chars,
                    "has_more": end < total_chars,
                    "text": slice,
                    "calls_remaining": remaining,
                }),
            );
        }
    }
    (404, "Not Found", json!({"error": "source_not_found", "calls_remaining": remaining}))
}

fn handle_list_visual_sources(
    cfg: &RetrievalBridgeConfig,
    body: &[u8],
    remaining: usize,
) -> (u16, &'static str, Value) {
    let req: ListVisualSourcesReq = if body.iter().all(|b| b.is_ascii_whitespace()) {
        ListVisualSourcesReq::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(r) => r,
            Err(_) => return (400, "Bad Request", json!({"error": "invalid_json"})),
        }
    };
    if !cfg.allow_visual_chat_context || cfg.retrieval_scope != UseScope::LongTerm {
        return (
            200,
            "OK",
            json!({"enabled": false, "items": [], "calls_remaining": remaining}),
        );
    }
    let limit = req.limit.unwrap_or(crate::visual_context::MAX_VISUAL_ATTACHMENTS).clamp(1, crate::visual_context::MAX_VISUAL_ATTACHMENTS);
    let q_lc = req.query.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let Some(ref visuals_slot) = cfg.turn_visuals else {
        return (
            200,
            "OK",
            json!({"enabled": true, "items": [], "calls_remaining": remaining}),
        );
    };
    struct Cand {
        score: f64,
        ts: i64,
        sid: String,
        label: String,
        recorded_at: Option<String>,
        ocr: String,
        bytes: Vec<u8>,
    }
    let mut cands: Vec<Cand> = Vec::new();
    if let Ok(refs) = cfg.sources.list_recent_visual_sources(&UseScope::LongTerm, 64) {
        for sr in refs {
            let Ok(rec) = cfg.sources.current(&sr, &UseScope::LongTerm) else { continue; };
            if !source_permitted(cfg, &rec) { continue; }
            let Some(bytes) = crate::visual_context::read_visual_source_bytes(&cfg.sources, &sr, &UseScope::LongTerm) else { continue; };
            let ocr = crate::visual_context::extract_visual_ocr_excerpt(&cfg.sources, &sr, &UseScope::LongTerm, None);
            let sc = q_lc.as_deref().map_or(1.0, |q| score_text_match(q, &rec.display_name, &ocr));
            if q_lc.is_some() && sc <= 0.0 { continue; }
            cands.push(Cand {
                score: sc,
                ts: record_timestamp_ms(&cfg.sources, &rec),
                sid: sr.idempotency_key(),
                label: rec.display_name.clone(),
                recorded_at: format_recorded_at(&cfg.sources, &rec),
                ocr,
                bytes,
            });
        }
    }
    if cfg.allowed_source_ids.is_none()
        && let Some(ref pcp) = cfg.perception
        && let Ok(visuals) = pcp.list_event_visuals()
    {
        for (_, v) in visuals {
            let Ok(eid) = v.event_id.parse::<uuid::Uuid>().ok().and_then(|u| memoweave_domain::EntityId::try_from(u).ok()).ok_or(()) else { continue; };
            let Ok((path, _, _, rec)) = pcp.resolve_event_keyframe(eid) else { continue; };
            let Ok(bytes) = std::fs::read(&path) else { continue; };
            if crate::visual_context::detect_image_mime_and_ext(&bytes).is_none() { continue; }
            let label = rec.window_label.clone().unwrap_or_else(|| "屏幕关键帧".into());
            let ocr = rec.visual_summary.clone().unwrap_or_default();
            let sc = q_lc.as_deref().map_or(0.5, |q| score_text_match(q, &label, &ocr));
            if q_lc.is_some() && sc <= 0.0 { continue; }
            let rec_at = chrono::DateTime::from_timestamp_millis(rec.updated_ms)
                .map(|t| t.with_timezone(&chrono_tz::Asia::Shanghai).format("%Y-%m-%d %H:%M").to_string());
            cands.push(Cand {
                score: sc,
                ts: rec.updated_ms,
                sid: format!("keyframe:{}", rec.event_id),
                label,
                recorded_at: rec_at,
                ocr,
                bytes,
            });
        }
    }
    cands.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.ts.cmp(&a.ts)));
    let mut items = Vec::new();
    if let Ok(mut guard) = visuals_slot.lock() {
        for c in cands {
            if items.len() >= limit { break; }
            if let Some(att) = guard.materialize_image(&c.sid, &c.label, c.recorded_at, &c.ocr, &c.bytes) {
                items.push(att);
            }
        }
    }
    (200, "OK", json!({"enabled": true, "items": items, "calls_remaining": remaining}))
}

pub(crate) fn run_search_memory(
    cfg: &RetrievalBridgeConfig,
    body: &[u8],
    remaining: usize,
) -> (u16, &'static str, Value) {
    handle_search_memory(cfg, body, remaining)
}

pub(crate) fn run_query_kg(
    cfg: &RetrievalBridgeConfig,
    body: &[u8],
    remaining: usize,
) -> (u16, &'static str, Value) {
    handle_query_kg(cfg, body, remaining)
}

pub(crate) fn run_filter_timeline(
    cfg: &RetrievalBridgeConfig,
    body: &[u8],
    remaining: usize,
) -> (u16, &'static str, Value) {
    handle_filter_timeline(cfg, body, remaining)
}

pub(crate) fn run_get_source_slice(
    cfg: &RetrievalBridgeConfig,
    body: &[u8],
    remaining: usize,
) -> (u16, &'static str, Value) {
    handle_get_source_slice(cfg, body, remaining)
}

pub(crate) fn run_list_visual_sources(
    cfg: &RetrievalBridgeConfig,
    body: &[u8],
    remaining: usize,
) -> (u16, &'static str, Value) {
    handle_list_visual_sources(cfg, body, remaining)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kb_store::{StoredKbEdge, StoredKbNode, StoredTimelineEntry};
    use crate::profile::LocalProfile;
    use memoweave_domain::*;
    use memoweave_ingestion::{
        Availability, DocumentUnit, ImportPurpose, ParsedUnit, ProcessingState, RepresentationView,
        SourceAvailability, SourceLifecycle, UnavailableReason,
    };
    use memoweave_policy::{Channel, Grant, Permission, Resource};
    use sha2::{Digest, Sha256};

    fn http_raw(addr: SocketAddr, req: &str) -> (u16, String) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        let status = out.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
        let body = out.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
        (status, body)
    }

    fn http_post(addr: SocketAddr, path: &str, token: Option<&str>, body: &str) -> (u16, Value) {
        let tok_hdr = token.map(|t| format!("X-MemoWeave-Token: {t}\r\n")).unwrap_or_default();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{tok_hdr}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let (code, raw) = http_raw(addr, &req);
        (code, serde_json::from_str(&raw).unwrap_or_else(|_| json!({"raw": raw})))
    }

    #[test]
    fn retrieval_bridge_enforces_security_caps_endpoints_and_clean_drop() {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let snap = profile.policy().snapshot().unwrap();
        let res_ok = Resource { channel: Channel::File, id: "ok-doc".into() };
        let res_deny = Resource { channel: Channel::File, id: "secret-doc".into() };
        let mut grants = snap.grants;
        let mem_res = crate::profile::memory_resource();
        for res in [&res_ok, &res_deny, &mem_res] {
            grants.push(Grant {
                id: GrantId::new(), permission: Permission::Memory,
                resources: [res.clone()].into_iter().collect(),
                purposes: ["work_memory".into()].into_iter().collect(),
                use_scope: UseScope::LongTerm, external_providers: Default::default(),
                expires_at: None, revoked: false,
            });
        }
        profile.policy().replace_grants(snap.epochs.policy, grants, "bridge-test").unwrap();
        let sources = Arc::new(SourceStore::new(
            profile.storage().module_writer("ING").unwrap(),
            profile.storage().read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(|_, _| true),
        ));
        let kb = KbStore::new(profile.clone()).unwrap();
        let epochs = profile.policy().cache_stamp().unwrap().epochs;
        let now = TimeMark { utc: chrono::Utc::now(), original_timezone: "Asia/Shanghai".into(), uncertainty_ms: 0 };
        let unavailable = Availability::Unavailable { reason: UnavailableReason::Pending };
        let seed_doc = |res: Resource, name: &str, text: &str| -> String {
            let sr = SourceRef { device_id: profile.identity().device, stream_id: StreamId::new(), sequence: 1 };
            let rev = RevisionRef { entity_id: EntityId::new(), revision_id: RevisionId::new(), number: 1 };
            let rec = SourceRecord {
                schema_version: 1, source: sr.clone(), revision: rev.clone(),
                kind: SourceKind::ImportedDocument, resource: res, display_name: name.into(),
                mime_type: "text/markdown".into(), content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
                content_bytes: text.len() as u64,
                time: TemporalContext {
                    occurred: OccurrenceTime::Known { at: now.clone() },
                    captured_at: now.clone(), received_at: now.clone(), recorded_at: now.clone(),
                    valid: None, monotonic: None,
                },
                provenance: None, purpose: ImportPurpose::Background, use_scope: UseScope::LongTerm,
                availability: SourceAvailability {
                    raw: Availability::Available, excerpt: unavailable.clone(),
                    transcript: unavailable.clone(), image: unavailable.clone(),
                },
                processing: ProcessingState::Received, lifecycle: SourceLifecycle::Active,
                epochs: epochs.clone(),
            };
            let accepted = sources.accept(rec, text.as_bytes()).unwrap();
            sources.publish_representation(
                &sr,
                &accepted.revision,
                RepresentationView {
                    source: sr.clone(), revision: accepted.revision.clone(),
                    units: vec![ParsedUnit { unit: DocumentUnit::Text, text: text.into(), audio_range: None }],
                    gaps: vec![], audio_layout: None, image_layout: None, extensions: vec![],
                },
                false,
            ).unwrap();
            sr.idempotency_key()
        };
        let ok_id = seed_doc(res_ok.clone(), "星桥方案.md", "星桥迁移方案预算180万，玄武冷备集群负责异地容灾。");
        let deny_id = seed_doc(res_deny.clone(), "绝密薪酬.md", "机密薪酬数据，禁止访问。");
        kb.upsert_node(&StoredKbNode {
            id: "n-1".into(), kind: "project".into(), title: "星桥迁移方案".into(),
            summary: "停机窗口15分钟".into(), tags: vec![], aliases: vec![],
            project_id: None, role: None, identity: None, verified: true, origin: "manual".into(),
            evidence_ids: vec![], created_ms: 100, updated_ms: 100, deleted: false,
        }).unwrap();
        kb.upsert_node(&StoredKbNode {
            id: "n-2".into(), kind: "person".into(), title: "何志远".into(),
            summary: "星桥回滚负责人".into(), tags: vec![], aliases: vec![],
            project_id: None, role: None, identity: None, verified: true, origin: "manual".into(),
            evidence_ids: vec![], created_ms: 100, updated_ms: 100, deleted: false,
        }).unwrap();
        kb.upsert_edge(&StoredKbEdge {
            id: "e-1".into(), from_id: "n-2".into(), to_id: "n-1".into(),
            relation: "owner".into(), relation_label: "负责".into(), note: None,
            origin: "manual".into(), evidence_ids: vec![], created_ms: 100, updated_ms: 100, deleted: false,
        }).unwrap();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: EntityId::new(), entry_type: "decision".into(), source_type: "manual".into(),
            title: "星桥方案评审".into(), body: "确认预算调整为180万".into(),
            occurred_date: "2026-11-15".into(), occurred_time: "14:00".into(),
            occurred_ms: 1794722400000, tags: vec![], project_id: None, person_ids: vec![],
            todo_status: None, source_ref: None, extra_source_refs: vec![],
            source_label: None, dedupe_key: None, created_ms: 100, updated_ms: 100, deleted: false,
        }).unwrap();
        // RunOnly scope MUST refuse to start
        assert!(RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources: sources.clone(), memory: None, kb: Some(kb.clone()),
            fulltext: None, semantic: None, semantic_search: None, processing_epochs: None,
            retrieval_scope: UseScope::RunOnly { run_id: RunId::new() },
            permit_source: Arc::new(|_| true), allowed_source_ids: None, max_calls: 8,
            allow_visual_chat_context: false, perception: None, turn_visuals: None,
            app_control_root: None, allow_high_risk: false,
        }).is_none());
        let handle = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources: sources.clone(), memory: None, kb: Some(kb.clone()),
            fulltext: None, semantic: None, semantic_search: None, processing_epochs: None,
            retrieval_scope: UseScope::LongTerm,
            permit_source: Arc::new(move |r| r.resource.id != "secret-doc"),
            allowed_source_ids: None, max_calls: 8,
            allow_visual_chat_context: false, perception: None, turn_visuals: None,
            app_control_root: None, allow_high_risk: false,
        }).unwrap();
        let addr = handle.addr;
        let tok = handle.spec().token;
        // GET -> 405, wrong token -> 401, oversized body -> 413 (none count against 8-call cap)
        assert_eq!(http_raw(addr, "GET /v1/query_kg HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").0, 405);
        assert_eq!(http_post(addr, "/v1/query_kg", Some("deadbeef"), r#"{"query":"星桥"}"#).0, 401);
        let big = format!(r#"{{"query":"{}"}}"#, "a".repeat(17000));
        assert_eq!(http_post(addr, "/v1/query_kg", Some(&tok), &big).0, 413);
        // 1. search_memory
        let (c1, v1) = http_post(addr, "/v1/search_memory", Some(&tok), r#"{"query":"星桥容灾"}"#);
        assert_eq!(c1, 200);
        assert!(v1["items"].as_array().unwrap().iter().any(|i| i["source_id"] == ok_id));
        assert!(!v1.to_string().contains("绝密薪酬"));
        // 2. query_kg
        let (c2, v2) = http_post(addr, "/v1/query_kg", Some(&tok), r#"{"query":"星桥迁移方案","hops":2}"#);
        assert_eq!(c2, 200);
        assert_eq!(v2["nodes"].as_array().unwrap().len(), 2);
        // 3. filter_timeline
        let (c3, v3) = http_post(addr, "/v1/filter_timeline", Some(&tok), r#"{"date_from":"2026-11-01","date_to":"2026-11-30"}"#);
        assert_eq!(c3, 200);
        assert_eq!(v3["items"].as_array().unwrap().len(), 1);
        // 4. get_source_slice (authorized vs denied)
        let (c4, v4) = http_post(addr, "/v1/get_source_slice", Some(&tok), &json!({"source_id": ok_id, "max_chars": 20}).to_string());
        assert_eq!(c4, 200);
        assert_eq!(v4["has_more"], true);
        let (c5, _) = http_post(addr, "/v1/get_source_slice", Some(&tok), &json!({"source_id": deny_id}).to_string());
        assert_eq!(c5, 403);
        // Exhaust remaining 3 calls (6, 7, 8) -> 9th returns 429
        for _ in 0..3 {
            assert_eq!(http_post(addr, "/v1/query_kg", Some(&tok), r#"{"query":"何志远"}"#).0, 200);
        }
        assert_eq!(http_post(addr, "/v1/query_kg", Some(&tok), r#"{"query":"何志远"}"#).0, 429);
        assert_eq!(handle.calls_used(), 8);
        drop(handle);
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_err());
    }

    #[test]
    fn p2_01_bridge_hardening_blocks_dns_rebinding_origin_csrf_and_slowloris_without_stall() {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let sources = Arc::new(SourceStore::new(
            profile.storage().module_writer("ING").unwrap(),
            profile.storage().read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(|_, _| true),
        ));
        let kb = KbStore::new(profile).unwrap();
        let handle = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources,
            memory: None,
            kb: Some(kb),
            fulltext: None,
            semantic: None,
            semantic_search: None,
            processing_epochs: None,
            retrieval_scope: UseScope::LongTerm,
            permit_source: Arc::new(|_| true),
            allowed_source_ids: None,
            max_calls: 32,
            allow_visual_chat_context: false,
            perception: None,
            turn_visuals: None,
            app_control_root: None,
            allow_high_risk: false,
        })
        .unwrap();
        let addr = handle.addr;
        let port = addr.port();
        let tok_buf = handle.spec().token;
        let tok = tok_buf.as_str();
        let body = r#"{"query":"test"}"#;

        // 1. DNS Rebinding: bad Host header -> 403 Forbidden
        let bad_host_req = format!(
            "POST /v1/query_kg HTTP/1.1\r\nHost: evil.com\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(http_raw(addr, &bad_host_req).0, 403);

        // Wrong port on loopback Host -> 403 Forbidden
        let wrong_port_req = format!(
            "POST /v1/query_kg HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            port.wrapping_add(1).max(1),
            body.len()
        );
        assert_eq!(http_raw(addr, &wrong_port_req).0, 403);

        // 2. Browser CSRF: non-empty Origin header -> 403 Forbidden
        let origin_req = format!(
            "POST /v1/query_kg HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.com\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(http_raw(addr, &origin_req).0, 403);

        // 3. Valid Host: 127.0.0.1:<port> & localhost:<port> + Bearer token -> 200 OK
        for valid_host in [format!("127.0.0.1:{port}"), format!("LOCALHOST:{port}")] {
            let ok_req = format!(
                "POST /v1/query_kg HTTP/1.1\r\nHost: {valid_host}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            assert_eq!(http_raw(addr, &ok_req).0, 200, "valid Host {valid_host} must pass");
        }

        // 4. Slowloris client dripping bytes slowly must NOT block a concurrent request,
        //    and must be forcefully timed out after REQUEST_DEADLINE!
        let mut slow = TcpStream::connect(addr).unwrap();
        slow.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        slow.write_all(b"POST /v1/query_kg HTTP/1.1\r\nH").unwrap();
        slow.flush().unwrap();

        // While slowloris holds slot 1, a normal request on another socket returns 200 immediately.
        let t_ok = Instant::now();
        let ok_req = format!(
            "POST /v1/query_kg HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        assert_eq!(http_raw(addr, &ok_req).0, 200);
        assert!(
            t_ok.elapsed() < Duration::from_secs(1),
            "concurrent valid request must not stall behind slowloris"
        );

        // Drip one more byte mid-way; server must STILL enforce total REQUEST_DEADLINE and send 408.
        std::thread::sleep(Duration::from_millis(1200));
        let _ = slow.write_all(b"o");
        let _ = slow.flush();
        let mut slow_resp = String::new();
        let _ = slow.read_to_string(&mut slow_resp);
        assert!(
            slow_resp.starts_with("HTTP/1.1 408 "),
            "slowloris connection must be terminated with 408 after deadline, got: {slow_resp:?}"
        );
        drop(slow);

        // 5. Connection cap: 4 stalled slots -> 5th immediately returns 503 Service Unavailable,
        //    and Drop terminates cleanly without hanging!
        let mut stalls = Vec::new();
        for _ in 0..MAX_CONCURRENT_CONNS {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(b"P").unwrap();
            stalls.push(s);
        }
        // Give accept loop a moment to register all 4 active connections.
        let cap_deadline = Instant::now() + Duration::from_secs(1);
        while handle.active_conns.load(Ordering::Acquire) < MAX_CONCURRENT_CONNS
            && Instant::now() < cap_deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(http_raw(addr, &ok_req).0, 503);

        let drop_start = Instant::now();
        drop(handle);
        assert!(
            drop_start.elapsed() < Duration::from_secs(1),
            "Drop must never hang on active slowloris sockets"
        );
        drop(stalls);
    }

    #[test]
    fn r70_bridge_enforces_rfc7235_bearer_runonly_tool_scope_health_and_screen_ocr_fusion() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let profile = root.profile().clone();
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [crate::profile::memory_resource()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        profile
            .policy()
            .replace_grants(snap.epochs.policy, grants, "r70-bridge")
            .unwrap();

        let kb = root.kb_store_for_test().clone();
        let pcp = root.perception_store_for_test().clone();
        let now_ts = chrono::Utc::now().timestamp_millis();
        let voice_ts = now_ts - 15 * 60_000;
        let screen_ts = voice_ts + 5 * 60_000;
        let scr_eid = EntityId::new();
        pcp.upsert_event_visual(&crate::perception_policy::EventVisualRecord {
            event_id: scr_eid.to_string(),
            keyframe_rel: None,
            visual_summary: Some("星云边缘网关屏幕OCR：P99延迟11.5ms，CPU占用38%".into()),
            visual_model: Some("test-vlm".into()),
            visual_status: "ready".into(),
            window_label: Some("星云仪表盘 · Chrome".into()),
            updated_ms: screen_ts,
        })
        .unwrap();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: EntityId::new(),
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "星云边缘网关评审录音".into(),
            body: "星云边缘网关压测讨论确认达标".into(),
            occurred_date: "2026-12-24".into(),
            occurred_time: "14:00".into(),
            occurred_ms: voice_ts,
            tags: vec!["语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: Some("会议录音".into()),
            dedupe_key: Some("r70-bridge-voice".into()),
            created_ms: voice_ts,
            updated_ms: screen_ts,
            deleted: false,
        })
        .unwrap();

        // 1. RunOnly scope MUST reject memory-scoped tools on POST /v1/tools/call (403)
        let run_only = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources: root.modules_for_test().sources.clone(),
            memory: Some(root.modules_for_test().memory.clone()),
            kb: Some(kb.clone()),
            fulltext: None,
            semantic: None,
            semantic_search: None,
            processing_epochs: None,
            retrieval_scope: UseScope::RunOnly { run_id: RunId::new() },
            permit_source: Arc::new(|_| true),
            allowed_source_ids: None,
            max_calls: 16,
            allow_visual_chat_context: false,
            perception: Some(pcp.clone()),
            turn_visuals: None,
            app_control_root: Some(Arc::downgrade(&root)),
            allow_high_risk: false,
        })
        .unwrap();
        let ro_tok = run_only.spec().token;
        let ro_port = run_only.addr.port();
        for tool in ["memoweave_kb_query", "memoweave_kb_manage", "memoweave_export_knowledge"] {
            let body = json!({"name": tool, "arguments": {"query": "星云"}}).to_string();
            let req = format!(
                "POST /v1/tools/call HTTP/1.1\r\nHost: 127.0.0.1:{ro_port}\r\nAuthorization: BEARER {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                ro_tok.as_str(),
                body.len()
            );
            let (st, raw) = http_raw(run_only.addr, &req);
            assert_eq!(st, 403, "RunOnly must block {tool}: {raw}");
            assert!(raw.contains("memory_scope_not_authorized"), "{raw}");
        }
        // RFC 7235 case-insensitive `BEARER ` + GET /v1/health succeeds without charging call cap!
        let health_req = format!(
            "GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{ro_port}\r\nAuthorization: BeArEr {}\r\n\r\n",
            ro_tok.as_str()
        );
        let (hst, hraw) = http_raw(run_only.addr, &health_req);
        assert_eq!(hst, 200, "GET /v1/health must accept mixed-case Bearer: {hraw}");
        let hval: Value = serde_json::from_str(&hraw).unwrap();
        assert_eq!(hval["memory_scope_authorized"], false);
        drop(run_only);

        // 2. LongTerm bridge searches screen OCR visuals AND emits cross_modal_links with voice!
        let lt = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources: root.modules_for_test().sources.clone(),
            memory: Some(root.modules_for_test().memory.clone()),
            kb: Some(kb),
            fulltext: None,
            semantic: None,
            semantic_search: None,
            processing_epochs: None,
            retrieval_scope: UseScope::LongTerm,
            permit_source: Arc::new(|_| true),
            allowed_source_ids: None,
            max_calls: 16,
            allow_visual_chat_context: false,
            perception: Some(pcp),
            turn_visuals: None,
            app_control_root: Some(Arc::downgrade(&root)),
            allow_high_risk: false,
        })
        .unwrap();
        let lt_tok = lt.spec().token;
        let lt_port = lt.addr.port();
        let qbody = r#"{"query":"星云边缘网关"}"#;
        let sreq = format!(
            "POST /v1/search_memory HTTP/1.1\r\nHost: 127.0.0.1:{lt_port}\r\nAuthorization: BEARER {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{qbody}",
            lt_tok.as_str(),
            qbody.len()
        );
        let (sst, sraw) = http_raw(lt.addr, &sreq);
        assert_eq!(sst, 200, "{sraw}");
        let sval: Value = serde_json::from_str(&sraw).unwrap();
        let items = sval["items"].as_array().unwrap();
        assert!(
            items.iter().any(|i| i["modality"] == "screen" && i["excerpt"].as_str().unwrap_or("").contains("11.5ms")),
            "search_memory must surface screen OCR visual candidate: {sval}"
        );
        assert!(
            items.iter().any(|i| i["modality"] == "voice"),
            "search_memory must surface voice timeline candidate: {sval}"
        );
        assert!(
            sval["cross_modal_links"].as_array().is_some_and(|a| !a.is_empty()),
            "search_memory must emit cross_modal_links for voice + screen within 45 min: {sval}"
        );
        drop(lt);
    }

    #[test]
    fn r70_query_kg_enforces_allowed_source_ids_permit_source_and_blocks_screen_bookmark_leaks() {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let profile = root.profile().clone();
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [crate::profile::memory_resource()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        profile
            .policy()
            .replace_grants(snap.epochs.policy, grants, "r70-kg-scope")
            .unwrap();

        let sources = Arc::new(SourceStore::new(
            profile.storage().module_writer("ING").unwrap(),
            profile.storage().read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(|_, _| true),
        ));
        let kb = root.kb_store_for_test().clone();
        let pcp = root.perception_store_for_test().clone();
        let dev = profile.identity().device;
        let epochs = profile.policy().cache_stamp().unwrap().epochs;
        let now_dt = chrono::Utc::now();
        let now_ts = now_dt.timestamp_millis();
        let now_mark = TimeMark {
            utc: now_dt,
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let unavailable = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };

        let seed_source = |res_id: &str, name: &str, text: &str| -> SourceRef {
            let sr = SourceRef {
                device_id: dev,
                stream_id: StreamId::new(),
                sequence: 1,
            };
            let rev = RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            };
            let rec = SourceRecord {
                schema_version: 1,
                source: sr.clone(),
                revision: rev,
                kind: SourceKind::ImportedDocument,
                resource: Resource {
                    channel: Channel::File,
                    id: res_id.into(),
                },
                display_name: name.into(),
                mime_type: "text/markdown".into(),
                content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
                content_bytes: text.len() as u64,
                time: TemporalContext {
                    occurred: OccurrenceTime::Known {
                        at: now_mark.clone(),
                    },
                    captured_at: now_mark.clone(),
                    received_at: now_mark.clone(),
                    recorded_at: now_mark.clone(),
                    valid: None,
                    monotonic: None,
                },
                provenance: None,
                purpose: ImportPurpose::Background,
                use_scope: UseScope::LongTerm,
                availability: SourceAvailability {
                    raw: Availability::Available,
                    excerpt: unavailable.clone(),
                    transcript: unavailable.clone(),
                    image: unavailable.clone(),
                },
                processing: ProcessingState::Received,
                lifecycle: SourceLifecycle::Active,
                epochs: epochs.clone(),
            };
            let accepted = sources.accept(rec, text.as_bytes()).unwrap();
            sources
                .publish_representation(
                    &sr,
                    &accepted.revision,
                    RepresentationView {
                        source: sr.clone(),
                        revision: accepted.revision.clone(),
                        units: vec![ParsedUnit {
                            unit: DocumentUnit::Text,
                            text: text.into(),
                            audio_range: None,
                        }],
                        gaps: vec![],
                        audio_layout: None,
                        image_layout: None,
                        extensions: vec![],
                    },
                    false,
                )
                .unwrap();
            sr
        };

        let ref_ok = seed_source("pub-doc", "星云公开文档.md", "星云架构公开预算为100万。");
        let ref_deny = seed_source("secret-doc", "星云机密审计.md", "星云机密预算调整为999万，禁止外泄。");
        let ref_other = seed_source("other-doc", "星云未授权文档.md", "星云未授权补充方案采用SQLite。");

        kb.upsert_node(&StoredKbNode {
            id: "kg-nebula".into(),
            kind: "project".into(),
            title: "星云架构项目".into(),
            summary: "星云架构主节点，推进公开方案。".into(),
            tags: vec!["推进项目".into()],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: now_ts,
            updated_ms: now_ts,
            deleted: false,
        })
        .unwrap();

        let tl_ok_id = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: tl_ok_id,
            entry_type: "document".into(),
            source_type: "document".into(),
            title: "星云架构项目公开评审".into(),
            body: "星云架构公开预算为100万，由林知微跟进公开排期。".into(),
            occurred_date: "2026-12-24".into(),
            occurred_time: "10:00".into(),
            occurred_ms: now_ts - 60 * 60_000,
            tags: vec![],
            project_id: Some("kg-nebula".into()),
            person_ids: vec![],
            todo_status: None,
            source_ref: Some(ref_ok.clone()),
            extra_source_refs: vec![],
            source_label: Some("公开文档".into()),
            dedupe_key: Some("r70-scope-ok".into()),
            created_ms: now_ts - 60 * 60_000,
            updated_ms: now_ts - 60 * 60_000,
            deleted: false,
        })
        .unwrap();

        let tl_deny_id = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: tl_deny_id,
            entry_type: "decision".into(),
            source_type: "document".into(),
            title: "星云架构项目机密变更".into(),
            body: "星云架构预算调整为999万，机密待办：明天前务必发送秘密薪酬表给董事会。".into(),
            occurred_date: "2026-12-24".into(),
            occurred_time: "11:00".into(),
            occurred_ms: now_ts - 30 * 60_000,
            tags: vec![],
            project_id: Some("kg-nebula".into()),
            person_ids: vec![],
            todo_status: Some("open".into()),
            source_ref: Some(ref_deny.clone()),
            extra_source_refs: vec![],
            source_label: Some("机密文档".into()),
            dedupe_key: Some("r70-scope-deny".into()),
            created_ms: now_ts - 30 * 60_000,
            updated_ms: now_ts - 30 * 60_000,
            deleted: false,
        })
        .unwrap();

        // Multi-ref entry: primary ref is allowed, extra ref is DENIED -> MUST be rejected!
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: EntityId::new(),
            entry_type: "document".into(),
            source_type: "document".into(),
            title: "星云架构项目混合附件".into(),
            body: "混合附件含秘密代号HYBRID_LEAK_TOKEN，待办：下周五前提交绝密评估。".into(),
            occurred_date: "2026-12-24".into(),
            occurred_time: "11:30".into(),
            occurred_ms: now_ts - 20 * 60_000,
            tags: vec![],
            project_id: Some("kg-nebula".into()),
            person_ids: vec![],
            todo_status: Some("open".into()),
            source_ref: Some(ref_ok.clone()),
            extra_source_refs: vec![ref_deny.clone()],
            source_label: Some("混合文档".into()),
            dedupe_key: Some("r70-scope-mixed".into()),
            created_ms: now_ts - 20 * 60_000,
            updated_ms: now_ts - 20 * 60_000,
            deleted: false,
        })
        .unwrap();

        // Unallowed source entry (permitted by permit_source, excluded by allowed_source_ids)
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: EntityId::new(),
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "星云架构项目未授权录音".into(),
            body: "星云未授权语音内容OUT_OF_ALLOWLIST_TOKEN。".into(),
            occurred_date: "2026-12-24".into(),
            occurred_time: "11:45".into(),
            occurred_ms: now_ts - 15 * 60_000,
            tags: vec![],
            project_id: Some("kg-nebula".into()),
            person_ids: vec![],
            todo_status: None,
            source_ref: Some(ref_other.clone()),
            extra_source_refs: vec![],
            source_label: Some("未授权录音".into()),
            dedupe_key: Some("r70-scope-other".into()),
            created_ms: now_ts - 15 * 60_000,
            updated_ms: now_ts - 15 * 60_000,
            deleted: false,
        })
        .unwrap();

        // Bookmark pointing to the denied source & timeline entry
        kb.commit_kbg("r70_seed_secret_bm", &"bm-secret", |tx| {
            tx.execute(
                "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
                 VALUES('bm-secret',?1,?2,15000,'星云机密书签SECRET_BM_TOKEN','decision','绝密口头承诺',?3)",
                memoweave_storage::rusqlite::params![
                    ref_deny.idempotency_key(),
                    tl_deny_id.to_string(),
                    now_ts - 25 * 60_000
                ],
            )?;
            Ok(serde_json::json!({"ok": true}))
        })
        .unwrap();

        // Screen visual stored in BOTH PerceptionStore AND SQLite pcp_event_visuals!
        let scr_eid = EntityId::new();
        pcp.upsert_event_visual(&crate::perception_policy::EventVisualRecord {
            event_id: scr_eid.to_string(),
            keyframe_rel: None,
            visual_summary: Some("星云架构屏幕敏感截图SCREEN_OCR_LEAK_TOKEN".into()),
            visual_model: Some("test-vlm".into()),
            visual_status: "ready".into(),
            window_label: Some("星云内部后台".into()),
            updated_ms: now_ts - 10 * 60_000,
        })
        .unwrap();

        // Case A: allowed_source_ids restricted to ref_ok ONLY (even with perception: Some(pcp))
        let mut allow = BTreeSet::new();
        allow.insert(ref_ok.idempotency_key());
        let scoped_h = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources: sources.clone(),
            memory: None,
            kb: Some(kb.clone()),
            fulltext: None,
            semantic: None,
            semantic_search: None,
            processing_epochs: None,
            retrieval_scope: UseScope::LongTerm,
            permit_source: Arc::new(|r| r.resource.id != "secret-doc"),
            allowed_source_ids: Some(allow),
            max_calls: 16,
            allow_visual_chat_context: false,
            perception: Some(pcp.clone()),
            turn_visuals: None,
            app_control_root: None,
            allow_high_risk: false,
        })
        .unwrap();
        let (st_a, val_a) = http_post(
            scoped_h.addr,
            "/v1/query_kg",
            Some(scoped_h.spec().token.as_str()),
            r#"{"query":"星云架构项目预算和屏幕截图"}"#,
        );
        let raw_a = val_a.to_string();
        assert_eq!(st_a, 200, "{raw_a}");
        assert!(raw_a.contains("公开预算为100万"), "allowed timeline must be retained: {raw_a}");
        assert!(!raw_a.contains("999万"), "denied permit_source timeline leaked via query_kg: {raw_a}");
        assert!(!raw_a.contains("秘密薪酬表"), "denied commitment leaked via query_kg: {raw_a}");
        assert!(!raw_a.contains("HYBRID_LEAK_TOKEN"), "multi-ref entry with denied extra ref leaked: {raw_a}");
        assert!(!raw_a.contains("OUT_OF_ALLOWLIST_TOKEN"), "unallowed source_id leaked via query_kg: {raw_a}");
        assert!(!raw_a.contains("SECRET_BM_TOKEN"), "denied bookmark leaked via query_kg: {raw_a}");
        assert!(!raw_a.contains("SCREEN_OCR_LEAK_TOKEN"), "screen visual leaked when allowed_source_ids is active: {raw_a}");
        let (st_fa, val_fa) = http_post(
            scoped_h.addr,
            "/v1/filter_timeline",
            Some(scoped_h.spec().token.as_str()),
            r#"{"date_from":"2026-12-01","date_to":"2026-12-31","limit":10}"#,
        );
        let raw_fa = val_fa.to_string();
        assert_eq!(st_fa, 200, "{raw_fa}");
        assert!(raw_fa.contains("公开预算为100万"), "filter_timeline must retain allowed entry: {raw_fa}");
        assert!(!raw_fa.contains("999万"), "filter_timeline leaked permit_source-denied entry: {raw_fa}");
        assert!(!raw_fa.contains("HYBRID_LEAK_TOKEN"), "filter_timeline leaked multi-ref denied entry: {raw_fa}");
        assert!(!raw_fa.contains("OUT_OF_ALLOWLIST_TOKEN"), "filter_timeline leaked out-of-allowlist entry: {raw_fa}");
        let exited_a = scoped_h.worker_exited.clone();
        let drop_t0 = Instant::now();
        drop(scoped_h);
        assert!(exited_a.load(Ordering::Acquire), "bridge worker must mark worker_exited on drop");
        assert!(drop_t0.elapsed() < Duration::from_secs(2), "bridge drop exceeded 2s budget");

        // Case B: allowed_source_ids = None, perception = None -> must STILL enforce permit_source
        // AND must NOT fall back to reading SQLite pcp_event_visuals!
        let nopcp_h = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources,
            memory: None,
            kb: Some(kb),
            fulltext: None,
            semantic: None,
            semantic_search: None,
            processing_epochs: None,
            retrieval_scope: UseScope::LongTerm,
            permit_source: Arc::new(|r| r.resource.id != "secret-doc"),
            allowed_source_ids: None,
            max_calls: 16,
            allow_visual_chat_context: false,
            perception: None,
            turn_visuals: None,
            app_control_root: None,
            allow_high_risk: false,
        })
        .unwrap();
        let (st_b, val_b) = http_post(
            nopcp_h.addr,
            "/v1/query_kg",
            Some(nopcp_h.spec().token.as_str()),
            r#"{"query":"星云架构项目预算和屏幕截图"}"#,
        );
        let raw_b = val_b.to_string();
        assert_eq!(st_b, 200, "{raw_b}");
        assert!(!raw_b.contains("999万"), "permit_source denied entry leaked without allowlist: {raw_b}");
        assert!(!raw_b.contains("HYBRID_LEAK_TOKEN"), "multi-ref denied entry leaked without allowlist: {raw_b}");
        assert!(!raw_b.contains("SECRET_BM_TOKEN"), "denied bookmark leaked without allowlist: {raw_b}");
        assert!(!raw_b.contains("SCREEN_OCR_LEAK_TOKEN"), "SQLite pcp_event_visuals fallback leaked when perception=None: {raw_b}");
        let (st_fb, val_fb) = http_post(
            nopcp_h.addr,
            "/v1/filter_timeline",
            Some(nopcp_h.spec().token.as_str()),
            r#"{"date_from":"2026-12-01","date_to":"2026-12-31","limit":10}"#,
        );
        let raw_fb = val_fb.to_string();
        assert_eq!(st_fb, 200, "{raw_fb}");
        assert!(raw_fb.contains("公开预算为100万"), "filter_timeline (Case B) must retain allowed entry: {raw_fb}");
        assert!(raw_fb.contains("OUT_OF_ALLOWLIST_TOKEN"), "filter_timeline (Case B) must allow other permitted source when allowlist=None: {raw_fb}");
        assert!(!raw_fb.contains("999万"), "filter_timeline (Case B) leaked permit_source-denied entry: {raw_fb}");
        assert!(!raw_fb.contains("HYBRID_LEAK_TOKEN"), "filter_timeline (Case B) leaked multi-ref denied entry: {raw_fb}");
        drop(nopcp_h);
    }

    #[test]
    fn phase6_query_kg_workstreams_and_weave_insights_fail_closed_privacy() {
        use crate::kb_store::{StoredKbNode, StoredWeaveInsight, StoredWorkstream};

        let dir = tempfile::tempdir().unwrap();
        let root = crate::desktop_root::DesktopRoot::open(dir.path(), None).unwrap();
        let profile = root.profile().clone();
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [crate::profile::memory_resource()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        profile
            .policy()
            .replace_grants(snap.epochs.policy, grants, "phase6-weave-scope")
            .unwrap();

        let sources = Arc::new(SourceStore::new(
            profile.storage().module_writer("ING").unwrap(),
            profile.storage().read_view(),
            Arc::new(profile.blobs().unwrap()),
            Arc::new(|_, _| true),
        ));
        let kb = root.kb_store_for_test().clone();
        let pcp = root.perception_store_for_test().clone();
        let dev = profile.identity().device;
        let epochs = profile.policy().cache_stamp().unwrap().epochs;
        let now_dt = chrono::Utc::now();
        let now_ts = now_dt.timestamp_millis();
        let now_mark = TimeMark {
            utc: now_dt,
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let unavailable = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };

        let seed_source = |res_id: &str, name: &str, text: &str| -> SourceRef {
            let sr = SourceRef {
                device_id: dev,
                stream_id: StreamId::new(),
                sequence: 1,
            };
            let rev = RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            };
            let rec = SourceRecord {
                schema_version: 1,
                source: sr.clone(),
                revision: rev,
                kind: SourceKind::ImportedDocument,
                resource: Resource {
                    channel: Channel::File,
                    id: res_id.into(),
                },
                display_name: name.into(),
                mime_type: "text/markdown".into(),
                content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
                content_bytes: text.len() as u64,
                time: TemporalContext {
                    occurred: OccurrenceTime::Known {
                        at: now_mark.clone(),
                    },
                    captured_at: now_mark.clone(),
                    received_at: now_mark.clone(),
                    recorded_at: now_mark.clone(),
                    valid: None,
                    monotonic: None,
                },
                provenance: None,
                purpose: ImportPurpose::Background,
                use_scope: UseScope::LongTerm,
                availability: SourceAvailability {
                    raw: Availability::Available,
                    excerpt: unavailable.clone(),
                    transcript: unavailable.clone(),
                    image: unavailable.clone(),
                },
                processing: ProcessingState::Received,
                lifecycle: SourceLifecycle::Active,
                epochs: epochs.clone(),
            };
            let accepted = sources.accept(rec, text.as_bytes()).unwrap();
            sources
                .publish_representation(
                    &sr,
                    &accepted.revision,
                    RepresentationView {
                        source: sr.clone(),
                        revision: accepted.revision.clone(),
                        units: vec![ParsedUnit {
                            unit: DocumentUnit::Text,
                            text: text.into(),
                            audio_range: None,
                        }],
                        gaps: vec![],
                        audio_layout: None,
                        image_layout: None,
                        extensions: vec![],
                    },
                    false,
                )
                .unwrap();
            sr
        };

        let ref_ok = seed_source("pub-ws", "凌云主线公开周报.md", "凌云网关主线公开排期正常。");
        let ref_deny = seed_source("secret-ws", "凌云机密风控报告.md", "凌云机密补偿金细节。");
        let ref_other = seed_source("other-ws", "凌云非白名单文档.md", "凌云额外协作说明。");
        let ok_key = ref_ok.idempotency_key();
        let deny_key = ref_deny.idempotency_key();
        let other_key = ref_other.idempotency_key();

        let tl_ok_ev = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: tl_ok_ev,
            entry_type: "meeting".into(),
            source_type: "audio".into(),
            title: "凌云公开例会".into(),
            body: "凌云公开排期同步。".into(),
            occurred_date: "2026-12-25".into(),
            occurred_time: "10:00".into(),
            occurred_ms: now_ts - 60_000,
            tags: vec![],
            project_id: Some("kg-lingyun".into()),
            person_ids: vec![],
            todo_status: None,
            source_ref: Some(ref_ok.clone()),
            extra_source_refs: vec![],
            source_label: Some("公开例会".into()),
            dedupe_key: Some("p6-priv-tl-ok".into()),
            created_ms: now_ts - 60_000,
            updated_ms: now_ts - 60_000,
            deleted: false,
        })
        .unwrap();

        kb.upsert_node(&StoredKbNode {
            id: "kg-lingyun".into(),
            kind: "project".into(),
            title: "凌云网关项目".into(),
            summary: "凌云网关核心升级主线。".into(),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![ok_key.clone()],
            created_ms: now_ts,
            updated_ms: now_ts,
            deleted: false,
        })
        .unwrap();
        kb.upsert_node(&StoredKbNode {
            id: "kg-secret-node".into(),
            kind: "topic".into(),
            title: "机密审计节点".into(),
            summary: "内部机密审计。".into(),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![deny_key.clone()],
            created_ms: now_ts,
            updated_ms: now_ts,
            deleted: false,
        })
        .unwrap();

        let mk_ws = |id: &str, title: &str, summary: &str, refs: Vec<String>| StoredWorkstream {
            id: id.into(),
            title: title.into(),
            workstream_kind: "project".into(),
            cadence: "weekly".into(),
            health_status: "at_risk".into(),
            summary_md: summary.into(),
            current_state: "推进中".into(),
            milestones_json: "[]".into(),
            member_node_ids: vec!["kg-lingyun".into()],
            key_people_ids: vec![],
            evidence_refs: refs,
            valid_from_ms: Some(now_ts - 86_400_000),
            valid_until_ms: None,
            last_activity_ms: now_ts,
            origin: "deep_weave".into(),
            user_pinned: false,
            archived: false,
            run_id: Some("run-priv".into()),
            created_ms: now_ts,
            updated_ms: now_ts,
        };
        kb.upsert_workstreams_batch(
            &[
                mk_ws("ws-ok", "凌云公开主线", "WS_OK_TOKEN", vec![ok_key.clone()]),
                mk_ws("ws-deny", "凌云机密主线", "WS_DENY_TOKEN", vec![deny_key.clone()]),
                mk_ws("ws-mixed", "凌云混合主线", "WS_MIXED_TOKEN", vec![ok_key.clone(), deny_key.clone()]),
                mk_ws("ws-other", "凌云白名单外主线", "WS_OTHER_TOKEN", vec![other_key.clone()]),
            ],
            false,
        )
        .unwrap();

        let mk_ins = |id: &str, title: &str, summary: &str, refs: Vec<String>| StoredWeaveInsight {
            id: id.into(),
            fingerprint: format!("fp-{id}"),
            kind: "blocker".into(),
            severity: "high".into(),
            confidence: 0.92,
            title: title.into(),
            summary: summary.into(),
            action_suggestion: String::new(),
            workstream_ids: vec!["ws-ok".into()],
            related_node_ids: vec!["kg-lingyun".into()],
            evidence_refs: refs,
            status: "active".into(),
            resolution_note: None,
            valid_from_ms: Some(now_ts - 86_400_000),
            valid_until_ms: None,
            run_id: Some("run-priv".into()),
            created_ms: now_ts,
            updated_ms: now_ts,
            resolved_ms: None,
        };
        kb.upsert_weave_insights_batch(
            &[
                mk_ins("ins-ok", "凌云公开卡点", "INS_OK_TOKEN", vec![ok_key.clone()]),
                mk_ins("ins-event-ok", "凌云会议事件卡点", "INS_EVENT_OK_TOKEN", vec![format!("event:{tl_ok_ev}")]),
                mk_ins("ins-deny", "凌云机密卡点", "INS_DENY_TOKEN", vec![deny_key.clone()]),
                mk_ins("ins-mixed", "凌云混合卡点", "INS_MIXED_TOKEN", vec![ok_key.clone(), deny_key.clone()]),
                mk_ins("ins-other", "凌云白名单外卡点", "INS_OTHER_TOKEN", vec![other_key.clone()]),
                mk_ins("ins-visual", "凌云屏幕卡点", "INS_VISUAL_TOKEN", vec!["visual:evt-1".into()]),
                mk_ins("ins-empty", "凌云无源卡点", "INS_EMPTY_TOKEN", vec![]),
            ],
            false,
        )
        .unwrap();
        // Insight whose `related_node_ids` carries `"node:<denied_node_id>"` MUST be blocked even when `allowed_source_ids = None`!
        kb.upsert_weave_insight(
            &StoredWeaveInsight {
                id: "ins-node-prefix-deny".into(),
                fingerprint: "fp-ins-node-prefix-deny".into(),
                kind: "recurring_bottleneck".into(),
                severity: "high".into(),
                confidence: 0.96,
                title: "带前缀机密节点卡点".into(),
                summary: "INS_NODE_PREFIX_DENY_TOKEN".into(),
                action_suggestion: String::new(),
                workstream_ids: vec!["ws-ok".into()],
                related_node_ids: vec!["node:kg-lingyun".into(), "node:kg-secret-node".into()],
                evidence_refs: vec![ok_key.clone()],
                status: "active".into(),
                resolution_note: None,
                valid_from_ms: Some(now_ts - 86_400_000),
                valid_until_ms: None,
                run_id: Some("run-priv".into()),
                created_ms: now_ts,
                updated_ms: now_ts,
                resolved_ms: None,
            },
            false,
        )
        .unwrap();
        // Make ins-empty have empty related_node_ids too so it has ZERO verified sources under strict allowlist
        kb.upsert_weave_insight(
            &StoredWeaveInsight {
                id: "ins-ungrounded".into(),
                fingerprint: "fp-ins-ungrounded".into(),
                kind: "blocker".into(),
                severity: "high".into(),
                confidence: 0.95,
                title: "无归属卡点".into(),
                summary: "INS_UNGROUNDED_TOKEN".into(),
                action_suggestion: String::new(),
                workstream_ids: vec![],
                related_node_ids: vec![],
                evidence_refs: vec![],
                status: "active".into(),
                resolution_note: None,
                valid_from_ms: Some(now_ts - 86_400_000),
                valid_until_ms: None,
                run_id: Some("run-priv".into()),
                created_ms: now_ts,
                updated_ms: now_ts,
                resolved_ms: None,
            },
            false,
        )
        .unwrap();

        // Case A: strict allowed_source_ids = {ok_key} + permit_source denies "secret-ws"
        let mut allow = BTreeSet::new();
        allow.insert(ok_key.clone());
        let pcp_case_b = pcp.clone();
        let scoped_h = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources: sources.clone(),
            memory: None,
            kb: Some(kb.clone()),
            fulltext: None,
            semantic: None,
            semantic_search: None,
            processing_epochs: None,
            retrieval_scope: UseScope::LongTerm,
            permit_source: Arc::new(|r| r.resource.id != "secret-ws"),
            allowed_source_ids: Some(allow),
            max_calls: 16,
            allow_visual_chat_context: false,
            perception: Some(pcp),
            turn_visuals: None,
            app_control_root: None,
            allow_high_risk: false,
        })
        .unwrap();

        let (st_a, val_a) = http_post(
            scoped_h.addr,
            "/v1/query_kg",
            Some(scoped_h.spec().token.as_str()),
            r#"{"query":"凌云网关项目最近有哪些卡点？"}"#,
        );
        let raw_a = val_a.to_string();
        assert_eq!(st_a, 200, "{raw_a}");
        assert!(raw_a.contains("WS_OK_TOKEN"), "permitted workstream must surface: {raw_a}");
        assert!(raw_a.contains("INS_OK_TOKEN"), "permitted active insight must surface: {raw_a}");
        assert!(raw_a.contains("INS_EVENT_OK_TOKEN"), "permitted event:<uuid> insight must surface: {raw_a}");
        assert!(!raw_a.contains("WS_DENY_TOKEN"), "denied workstream leaked: {raw_a}");
        assert!(!raw_a.contains("WS_MIXED_TOKEN"), "mixed-source workstream leaked: {raw_a}");
        assert!(!raw_a.contains("WS_OTHER_TOKEN"), "out-of-allowlist workstream leaked: {raw_a}");
        assert!(!raw_a.contains("INS_DENY_TOKEN"), "denied insight leaked: {raw_a}");
        assert!(!raw_a.contains("INS_MIXED_TOKEN"), "mixed-source insight leaked: {raw_a}");
        assert!(!raw_a.contains("INS_OTHER_TOKEN"), "out-of-allowlist insight leaked: {raw_a}");
        assert!(!raw_a.contains("INS_VISUAL_TOKEN"), "visual insight leaked under strict allowlist: {raw_a}");
        assert!(!raw_a.contains("INS_NODE_PREFIX_DENY_TOKEN"), "node:<denied> insight leaked under strict allowlist: {raw_a}");
        assert!(!raw_a.contains("INS_UNGROUNDED_TOKEN"), "ungrounded empty-ref insight leaked under strict allowlist: {raw_a}");

        // Also test broad strategic query under strict allowlist
        let (st_s, val_s) = http_post(
            scoped_h.addr,
            "/v1/query_kg",
            Some(scoped_h.spec().token.as_str()),
            r#"{"query":"最近有哪些卡点、隐性依赖，下周最该优先做什么？"}"#,
        );
        let raw_s = val_s.to_string();
        assert_eq!(st_s, 200, "{raw_s}");
        assert!(raw_s.contains("WS_OK_TOKEN"), "strategic query must retain permitted workstream: {raw_s}");
        assert!(raw_s.contains("INS_OK_TOKEN"), "strategic query must retain permitted insight: {raw_s}");
        assert!(!raw_s.contains("INS_UNGROUNDED_TOKEN"), "strategic query leaked ungrounded insight under strict allowlist: {raw_s}");
        assert!(!raw_s.contains("INS_DENY_TOKEN"), "strategic query leaked denied insight: {raw_s}");
        drop(scoped_h);

        // Case B: allowed_source_ids = None, perception = Some(pcp), allow_visual_chat_context = false
        // -> permit_source & allow_visual_chat_context gate MUST STILL fail closed on visual:* weave refs!
        let nopcp_h = RetrievalBridgeHandle::start(RetrievalBridgeConfig {
            sources,
            memory: None,
            kb: Some(kb),
            fulltext: None,
            semantic: None,
            semantic_search: None,
            processing_epochs: None,
            retrieval_scope: UseScope::LongTerm,
            permit_source: Arc::new(|r| r.resource.id != "secret-ws"),
            allowed_source_ids: None,
            max_calls: 16,
            allow_visual_chat_context: false,
            perception: Some(pcp_case_b),
            turn_visuals: None,
            app_control_root: None,
            allow_high_risk: false,
        })
        .unwrap();
        let (st_b, val_b) = http_post(
            nopcp_h.addr,
            "/v1/query_kg",
            Some(nopcp_h.spec().token.as_str()),
            r#"{"query":"凌云网关项目最近有哪些卡点？"}"#,
        );
        let raw_b = val_b.to_string();
        assert_eq!(st_b, 200, "{raw_b}");
        assert!(raw_b.contains("WS_OK_TOKEN"), "Case B must retain permitted workstream: {raw_b}");
        assert!(raw_b.contains("WS_OTHER_TOKEN"), "Case B without allowlist must include other permitted workstream: {raw_b}");
        assert!(!raw_b.contains("WS_DENY_TOKEN"), "Case B leaked permit_source-denied workstream: {raw_b}");
        assert!(!raw_b.contains("WS_MIXED_TOKEN"), "Case B leaked mixed-source workstream: {raw_b}");
        assert!(!raw_b.contains("INS_DENY_TOKEN"), "Case B leaked permit_source-denied insight: {raw_b}");
        assert!(!raw_b.contains("INS_MIXED_TOKEN"), "Case B leaked mixed-source insight: {raw_b}");
        assert!(!raw_b.contains("INS_VISUAL_TOKEN"), "Case B leaked visual insight when perception=None: {raw_b}");
        assert!(!raw_b.contains("INS_NODE_PREFIX_DENY_TOKEN"), "Case B leaked node:<denied> insight when allowlist=None: {raw_b}");
        drop(nopcp_h);
    }
}

#[cfg(test)]
#[path = "kb_retrieval_bridge_tests.rs"]
mod hybrid_tests;
