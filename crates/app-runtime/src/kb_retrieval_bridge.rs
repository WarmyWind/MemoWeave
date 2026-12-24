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

fn parse_source_ref_key(sid: &str) -> Option<SourceRef> {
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

struct BridgeState {
    cfg: RetrievalBridgeConfig,
    token: Zeroizing<String>,
    listen_port: u16,
    stop: Arc<AtomicBool>,
    calls_used: Arc<AtomicUsize>,
    max_calls: usize,
    active_conns: Arc<AtomicUsize>,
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
        listener.set_nonblocking(true).ok()?;
        let url = format!("http://127.0.0.1:{}", addr.port());
        let token = mint_token();
        let stop = Arc::new(AtomicBool::new(false));
        let calls_used = Arc::new(AtomicUsize::new(0));
        let active_conns = Arc::new(AtomicUsize::new(0));
        let max_calls = if config.max_calls == 0 { DEFAULT_MAX_CALLS } else { config.max_calls };
        let state = Arc::new(BridgeState {
            cfg: config,
            token: token.clone(),
            listen_port: addr.port(),
            stop: stop.clone(),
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
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(50));
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        let wait_deadline = Instant::now() + Duration::from_millis(500);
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
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(bytes);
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
    while !state.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if state.stop.load(Ordering::Acquire) {
                    break;
                }
                let _ = stream.set_nonblocking(false);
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
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(8));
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
                if let Some(rest) = raw
                    .strip_prefix("Bearer ")
                    .or_else(|| raw.strip_prefix("bearer "))
                {
                    got_token = Some(rest.trim().to_owned());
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
    if !is_tools_list && method != "POST" {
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
    let outcome = crate::app_control_registry::AppControlRegistry::execute_from_bridge(
        &root,
        name,
        &args,
        cfg.allow_high_risk,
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
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.trim().to_owned();
    }
    let (bigrams, ascii) = extract_terms(query_lc);
    let low = text.to_lowercase();
    let mut best_byte = 0usize;
    for term in ascii.iter().chain(bigrams.iter()) {
        if let Some(pos) = low.find(term.as_str()) {
            best_byte = pos;
            break;
        }
    }
    let char_pos = text[..best_byte.min(text.len())].chars().count();
    let start = char_pos.saturating_sub(max_chars / 3);
    let end = (start + max_chars).min(chars.len());
    chars[start..end].iter().collect::<String>().trim().to_owned()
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
        let sid = e
            .source_ref
            .as_ref()
            .map(|s| s.idempotency_key())
            .unwrap_or_else(|| format!("timeline:{}", e.id));
        if let Some(allow) = &cfg.allowed_source_ids
            && !allow.contains(&sid)
        {
            continue;
        }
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
    let hops = req.hops.unwrap_or(2).clamp(1, 2);
    let limit = req.limit.unwrap_or(10).clamp(1, 10);
    let recency_intent = crate::kb_context::query_has_recency_intent(q);
    let sub = cfg
        .kb
        .as_ref()
        .and_then(|kb| crate::kb_context::query_kb_context(kb, q, hops, limit, 24))
        .unwrap_or_default();
    let mut mem_entities: Vec<Value> = Vec::new();
    if let Some(mem) = &cfg.memory
        && let Ok(all) = mem.list_entities(256)
    {
        let overrides = cfg
            .kb
            .as_ref()
            .and_then(|kb| kb.list_overrides().ok())
            .unwrap_or_default();
        let archives = cfg
            .kb
            .as_ref()
            .and_then(|kb| kb.list_archives().ok())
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
            if archives
                .get(&("node".into(), nid.clone()))
                .is_some_and(|a| a.archived)
                || KbStore::resolve_merge_target(&merges, &nid) != nid
            {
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
            if e.deleted || e.entry_type == "tombstone"
                || archives.get(&("timeline".into(), e.id.to_string())).is_some_and(|a| a.archived)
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
}

#[cfg(test)]
#[path = "kb_retrieval_bridge_tests.rs"]
mod hybrid_tests;
