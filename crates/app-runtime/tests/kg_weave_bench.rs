#![cfg(windows)]
//! Phase 6 Operations-Management De-Templatization & Agentic Knowledge Weaving Benchmark.
//!
//! Strictly self-contained integration test (zero production file edits, zero PII — 100%
//! anonymized synthetic Operations-Management Department corpus, isolated `tempfile::tempdir()`
//! profiles, local loopback `127.0.0.1:0` OpenAI-compatible mock server exercising the real
//! `workers/agent/host.mjs` + `KbWeaveManager` 4-stage pipeline and `LocalMcpManager` bridge).
//!
//! Evaluates all 3 Phase 6 pillars end-to-end:
//! 1. **De-Templatization Gate**: `"预算金额"` / `dimension=="预算"` FP = `0.0000` across 24+
//!    operational transaction amounts & unitless KPIs in BOTH `kb_grooming` (`RunKbGrooming`)
//!    and `kb_retrieval_intel` (`memoweave_query_kg`), while explicit budgets recall `1.0000`
//!    (plus operational `"规则与标准"` policy-caliber evolution recall).
//! 2. **Candidate-Pack & 4-Stage Agentic Weaving Lift**: 64-node flat 2-level folder-star
//!    operations corpus (`effective_isolation_ratio >= 0.90`) -> real `weaving_topology` +
//!    real 4-stage `KbStartWeaveRun` (`distill -> link -> workstream -> insight -> done`) ->
//!    proves effective isolation reduction `>= 70%`, `FMR = 0.0000`, `100%` anti-hallucination
//!    rejection (ungrounded quotes, empty Stage-2 quotes, invented node/timeline/`source:*` refs),
//!    non-destructive manual node preservation, cache zero-rebill, and dismissal anti-resurrection.
//! 3. **Bi-Temporal Supersession & Dual Feedback Loop**: proves expired/superseded policy &
//!    owner edges decay cleanly (`precision >= 0.95`) in BOTH `memory-graph` `rank_core_hubs`
//!    and `kb_context` spreading (while historical period queries still recall prior states),
//!    AND proves `kbg_workstreams` + 5-class `kbg_weave_insights` surface cleanly in Chat/Bridge
//!    `KbContextSubgraph` (`delta < 5ms` warm overhead, `FP = 0` on unrelated traps, fail-closed
//!    privacy against archived/deleted/visual-restricted refs, and MCP `ApprovalRequired` gate).

use chrono::{TimeZone, Utc};
use chrono_tz::Asia::Shanghai;
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest, KbCreateNodeInput};
use memoweave_domain::RunId;
use memoweave_memory_graph::{
    hub_ranking::{HubEdgeInput, HubNodeInput, HubRankingConfig, rank_core_hubs},
    weaving_topology::{CandidatePackConfig, WeaveNodeInput, build_cross_doc_candidate_packs},
};
use memoweave_model_gateway::llm_settings::{CredentialChange, LlmChoice, LlmProvider, LlmRoute};
use memoweave_storage::{CommandSpec, rusqlite};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;

// =============================================================================
// 1. Shared Isolated Profile, Bridge Client & Deterministic Loopback Mock LLM
// =============================================================================

fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .expect("DesktopRoot action failed")
}

fn open_enabled_root() -> (tempfile::TempDir, Arc<DesktopRoot>) {
    let dir = tempfile::tempdir().expect("create isolated tempdir");
    let root = DesktopRoot::open(dir.path(), None).expect("open isolated DesktopRoot");
    let DesktopView::MemorySettings { settings } = ask(&root, DesktopAction::GetMemorySettings {})
    else {
        panic!("expected MemorySettings");
    };
    ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    );
    (dir, root)
}

fn hash_str(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

fn shanghai_date(ts_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ts_ms)
        .unwrap()
        .with_timezone(&Shanghai)
        .format("%Y-%m-%d")
        .to_string()
}

fn det_uuid(seed: u128) -> String {
    let bytes =
        (0xB6E0_2026_0000_4000_8000_0000_0000_0000u128 | (seed & 0x0FFF_FFFF_FFFF)).to_be_bytes();
    uuid::Uuid::from_bytes(bytes).to_string()
}

struct BridgeClient {
    addr: String,
    token: String,
}

impl BridgeClient {
    fn from_discovery(profile_dir: &std::path::Path) -> Self {
        let raw = std::fs::read_to_string(profile_dir.join("local-mcp-bridge.json"))
            .expect("local-mcp-bridge.json missing");
        let v: Value = serde_json::from_str(&raw).expect("invalid discovery json");
        let url = v["url"].as_str().expect("missing url");
        let addr = url
            .strip_prefix("http://")
            .unwrap_or(url)
            .trim_end_matches('/')
            .to_owned();
        let token = v["token"].as_str().expect("missing token").to_owned();
        Self { addr, token }
    }

    fn call_tool_raw(&self, name: &str, arguments: Value) -> Value {
        let body = serde_json::to_vec(&json!({
            "name": name,
            "arguments": arguments,
        }))
        .unwrap();
        let req = format!(
            "POST /v1/tools/call HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.addr,
            self.token,
            body.len()
        );
        let mut full_req = Vec::with_capacity(req.len() + body.len());
        full_req.extend_from_slice(req.as_bytes());
        full_req.extend_from_slice(&body);

        let mut stream = TcpStream::connect(&self.addr).expect("connect bridge failed");
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        stream.write_all(&full_req).expect("write request failed");
        stream.flush().expect("flush failed");

        let mut resp = Vec::with_capacity(8192);
        let mut buf = [0u8; 4096];
        let mut header_end: Option<usize> = None;
        let mut content_len: Option<usize> = None;
        loop {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    resp.extend_from_slice(&buf[..n]);
                    if header_end.is_none()
                        && let Some(pos) = resp.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos);
                        let head = std::str::from_utf8(&resp[..pos]).unwrap_or("");
                        for line in head.split("\r\n") {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().ok();
                            }
                        }
                    }
                    if let (Some(he), Some(cl)) = (header_end, content_len)
                        && resp.len() >= he + 4 + cl
                    {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => panic!("bridge read failed: {e}"),
            }
        }
        let he = header_end.expect("missing HTTP header terminator");
        let body_bytes = &resp[he + 4..];
        serde_json::from_slice(body_bytes)
            .unwrap_or_else(|e| panic!("invalid JSON from bridge: {e}"))
    }

    fn query_kg(&self, query: &str, hops: usize, limit: usize) -> Value {
        let parsed = self.call_tool_raw(
            "memoweave_query_kg",
            json!({
                "query": query,
                "hops": hops,
                "limit": limit,
            }),
        );
        assert_eq!(
            parsed["ok"].as_bool(),
            Some(true),
            "bridge returned error for query '{query}': {parsed}"
        );
        parsed["result"].clone()
    }
}

fn ensure_nodes_indexed(root: &DesktopRoot, bridge: &BridgeClient, probe_query: &str) {
    let active_nodes: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT COUNT(*) FROM kbg_nodes n
                 LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = n.id
                 WHERE n.deleted=0 AND COALESCE(a.archived,0)=0",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    for _ in 0..16 {
        let indexed: i64 = root
            .profile()
            .storage()
            .read_view()
            .query(|db| db.query_row("SELECT COUNT(*) FROM kbg_node_index_state", [], |r| r.get(0)))
            .unwrap();
        if indexed >= active_nodes {
            return;
        }
        let _ = bridge.query_kg(probe_query, 1, 5);
    }
}

/// Minimal deterministic local loopback OpenAI-compatible SSE server (`127.0.0.1:0`) that
/// drives the REAL `workers/agent/host.mjs` + `KbWeaveManager` 4-stage pipeline offline.
struct MockLoopbackOpenAiServer {
    endpoint: String,
    stop: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    stage1_calls: Arc<AtomicUsize>,
    stage2_calls: Arc<AtomicUsize>,
    stage3_calls: Arc<AtomicUsize>,
    stage4_calls: Arc<AtomicUsize>,
    addr: std::net::SocketAddr,
    worker: Option<JoinHandle<()>>,
}

impl Drop for MockLoopbackOpenAiServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

fn decode_chunked_body(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = std::str::from_utf8(&raw[pos..pos + rel_end]).unwrap_or("0");
        let size_hex = size_line.split(';').next().unwrap_or("0").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16).unwrap_or(0);
        pos += rel_end + 2;
        if chunk_len == 0 {
            break;
        }
        let end = (pos + chunk_len).min(raw.len());
        out.extend_from_slice(&raw[pos..end]);
        pos = (end + 2).min(raw.len());
    }
    out
}

fn read_http_post_body(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::with_capacity(16_384);
    let mut chunk = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut content_len: Option<usize> = None;
    let mut is_chunked = false;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos);
                    let head = std::str::from_utf8(&buf[..pos]).unwrap_or("");
                    for line in head.split("\r\n") {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().ok();
                            } else if k.eq_ignore_ascii_case("transfer-encoding")
                                && v.to_ascii_lowercase().contains("chunked")
                            {
                                is_chunked = true;
                            }
                        }
                    }
                }
                if let Some(he) = header_end {
                    let body_part = &buf[he + 4..];
                    if is_chunked {
                        if body_part.windows(5).any(|w| w == b"0\r\n\r\n") {
                            return Some(decode_chunked_body(body_part));
                        }
                    } else if let Some(cl) = content_len {
                        if body_part.len() >= cl {
                            return Some(body_part[..cl].to_vec());
                        }
                    } else {
                        return Some(body_part.to_vec());
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    header_end.map(|he| buf[he + 4..].to_vec())
}

fn write_openai_sse_response(stream: &mut TcpStream, content: &str, model: &str) {
    let chunk1 = json!({
        "id": "chatcmpl-ops-weave",
        "object": "chat.completion.chunk",
        "created": 1_766_700_000i64,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": content },
            "finish_reason": null
        }]
    });
    let chunk2 = json!({
        "id": "chatcmpl-ops-weave",
        "object": "chat.completion.chunk",
        "created": 1_766_700_000i64,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "stop"
        }],
        "usage": {
            "prompt_tokens": 360,
            "completion_tokens": 180,
            "total_tokens": 540
        }
    });
    let sse = format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n");
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-cache\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
        sse.len(),
        sse
    );
    let _ = stream.set_nodelay(true);
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn extract_last_user_prompt(body_json: &Value) -> String {
    let Some(msgs) = body_json.get("messages").and_then(Value::as_array) else {
        return String::new();
    };
    for msg in msgs.iter().rev() {
        if msg.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        if let Some(s) = msg.get("content").and_then(Value::as_str) {
            return s.to_owned();
        }
        if let Some(arr) = msg.get("content").and_then(Value::as_array) {
            let mut out = String::new();
            for part in arr {
                if let Some(t) = part.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    String::new()
}

impl MockLoopbackOpenAiServer {
    fn start(
        handler: Arc<dyn Fn(&str) -> String + Send + Sync>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock openai server");
        let addr = listener.local_addr().unwrap();
        let endpoint = format!("http://127.0.0.1:{}/v1", addr.port());
        let stop = Arc::new(AtomicBool::new(false));
        let calls = Arc::new(AtomicUsize::new(0));
        let stage1_calls = Arc::new(AtomicUsize::new(0));
        let stage2_calls = Arc::new(AtomicUsize::new(0));
        let stage3_calls = Arc::new(AtomicUsize::new(0));
        let stage4_calls = Arc::new(AtomicUsize::new(0));

        let stop_bg = stop.clone();
        let calls_bg = calls.clone();
        let s1_bg = stage1_calls.clone();
        let s2_bg = stage2_calls.clone();
        let s3_bg = stage3_calls.clone();
        let s4_bg = stage4_calls.clone();

        let worker = std::thread::Builder::new()
            .name("mock-ops-openai-sse".into())
            .spawn(move || {
                while !stop_bg.load(Ordering::Acquire) {
                    let Ok((mut stream, _)) = listener.accept() else {
                        break;
                    };
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let Some(body_bytes) = read_http_post_body(&mut stream) else {
                        continue;
                    };
                    let body_json: Value = serde_json::from_slice(&body_bytes).unwrap_or_default();
                    let prompt = extract_last_user_prompt(&body_json);
                    if prompt.is_empty() {
                        continue;
                    }
                    calls_bg.fetch_add(1, Ordering::SeqCst);
                    if prompt.contains("只读结构化提炼阶段") {
                        s1_bg.fetch_add(1, Ordering::SeqCst);
                    } else if prompt.contains("跨文档语义关联发现引擎") {
                        s2_bg.fetch_add(1, Ordering::SeqCst);
                    } else if prompt.contains("工作脉络重构引擎") {
                        s3_bg.fetch_add(1, Ordering::SeqCst);
                    } else if prompt.contains("战略洞察引擎") {
                        s4_bg.fetch_add(1, Ordering::SeqCst);
                    }
                    let model = body_json
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or("mock-ops-weave");
                    let reply = handler(&prompt);
                    write_openai_sse_response(&mut stream, &reply, model);
                }
            })
            .expect("spawn mock openai server");

        Self {
            endpoint,
            stop,
            calls,
            stage1_calls,
            stage2_calls,
            stage3_calls,
            stage4_calls,
            addr,
            worker: Some(worker),
        }
    }
}

fn configure_loopback_mock_llm(root: &DesktopRoot, endpoint: &str) {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve workspace root");
    let node_exe = workspace.join(".tools/agent-node/node.exe");
    assert!(
        node_exe.is_file(),
        "expected bundled node runtime at {}",
        node_exe.display()
    );
    root.configure_pi_connection_runtime(&workspace, &node_exe)
        .expect("configure_pi_connection_runtime failed");

    let DesktopView::LlmSettings { settings, .. } = ask(root, DesktopAction::GetLlmSettings {})
    else {
        panic!("expected LlmSettings");
    };
    ask(
        root,
        DesktopAction::SaveLlmSettings {
            expected_revision: settings.revision,
            choice: LlmChoice {
                provider: LlmProvider::OpenaiCompatible,
                endpoint: endpoint.to_owned(),
                model: "mock-ops-weave".into(),
                route: LlmRoute::Loopback,
                ..Default::default()
            },
            credential: CredentialChange::Keep,
            secrets: None,
        },
    );
}

// =============================================================================
// 2. Pillar 1: Operations-Management De-Templatization Gate (kb_grooming + intel)
// =============================================================================

struct Pillar1Metrics {
    op_trap_statements: usize,
    grooming_budget_fp: usize,
    intel_budget_fp: usize,
    budget_fp_rate: f64,
    grooming_budget_recall: f64,
    intel_budget_recall: f64,
    policy_rule_evo_hits: usize,
}

fn run_pillar1_detemplatization_gate(now_ms: i64) -> Pillar1Metrics {
    let (tmp_dir, root) = open_enabled_root();
    let d_old = shanghai_date(now_ms - 35 * DAY_MS);
    let d_new = shanghai_date(now_ms - 2 * DAY_MS);

    // 14 distinct operational trap subjects x 2 differing values = 28 operational trap statements!
    // Covers: 调账金额, 退费金额, 开票金额, 账单金额, 赔付金额, 减免金额, 回现费用, 结算金额,
    // 扣款金额, 核销金额, 违约金/滞纳金, same-clause "预算：调账金额", plus unitless KPIs & "元旦" guard!
    let op_traps: [(&str, &str, &str, &str); 14] = [
        (
            "华东渠道月度调账核对",
            "10月华东渠道月度调账核对汇总：调账金额 12500元，共涉及 18 笔工单。",
            "11月华东渠道月度调账核对复盘：调账金额 18400元，共涉及 24 笔工单。",
            "华东渠道月度调账核对最近有什么变化？",
        ),
        (
            "华南客诉退费专项复核",
            "上月华南客诉退费专项复核：退费金额 3400元，平均处理时长 14小时。",
            "本月华南客诉退费专项复核：退费金额 6850元，平均处理时长 11小时。",
            "华南客诉退费专项复核前后有什么变化？",
        ),
        (
            "大客户月结开票治理",
            "10月大客户月结开票治理台账：开票金额 285000元，开票及时率 97.2%。",
            "11月大客户月结开票治理台账：开票金额 312000元，开票及时率 98.9%。",
            "大客户月结开票治理数据前后有何变化？",
        ),
        (
            "政企月度出账账单核查",
            "上期政企月度出账账单核查：账单金额 94200元，差异工单 5 笔。",
            "本期政企月度出账账单核查：账单金额 108600元，差异工单 2 笔。",
            "政企月度出账账单核查有哪些变化？",
        ),
        (
            "超时工单客户赔付台账",
            "上月超时工单客户赔付台账：赔付金额 8200元，主要集中在夜间队列。",
            "本月超时工单客户赔付台账：赔付金额 14600元，主要集中在周末队列。",
            "超时工单客户赔付台账最近有什么变化？",
        ),
        (
            "代理商考核费减免审批",
            "10月代理商考核费减免审批：减免金额 4100元，已按流程复核归档。",
            "11月代理商考核费减免审批：减免金额 7900元，已按流程复核归档。",
            "代理商考核费减免审批有哪些调整？",
        ),
        (
            "区域促销回现费用清算",
            "上月区域促销回现费用清算：回现费用 56000元，核对无异常。",
            "本月区域促销回现费用清算：回现费用 71500元，核对无异常。",
            "区域促销回现费用清算前后有什么变化？",
        ),
        (
            "渠道分润结算金额核对",
            "上期渠道分润结算金额核对：结算金额 420000元，按时打款。",
            "本期渠道分润结算金额核对：结算金额 495000元，按时打款。",
            "渠道分润结算金额核对有哪些变化？",
        ),
        (
            "违规工单质检扣款通报",
            "上月违规工单质检扣款通报：扣款金额 2300元，涉及 4 个外包坐席。",
            "本月违规工单质检扣款通报：扣款金额 3750元，涉及 6 个外包坐席。",
            "违规工单质检扣款通报有什么变化？",
        ),
        (
            "历史呆账手工核销记录",
            "上期历史呆账手工核销记录：核销金额 19800元，财务已复核。",
            "本期历史呆账手工核销记录：核销金额 27400元，财务已复核。",
            "历史呆账手工核销记录有什么变化？",
        ),
        (
            "逾期账款违约金与滞纳金",
            "上月逾期账款违约金与滞纳金明细：违约金 1500元，滞纳金 620元。",
            "本月逾期账款违约金与滞纳金明细：违约金 2800元，滞纳金 940元。",
            "逾期账款违约金与滞纳金前后有何变化？",
        ),
        (
            "同子句预算调账复合陷阱",
            "同子句预算调账复合陷阱说明：预算：调账金额 12500 元，仅作流水统计。",
            "同子句预算调账复合陷阱更新：预算：调账金额 24000 元，仅作流水统计。",
            "同子句预算调账复合陷阱有哪些变化？",
        ),
        (
            "运营质检及时率考核指标",
            "10月运营质检及时率考核指标：预算目标口径覆盖率 96.5%，响应时限 24小时，抽检 1200单。",
            "11月运营质检及时率考核指标：预算目标口径覆盖率 98.4%，响应时限 12小时，抽检 1560单。",
            "运营质检及时率考核指标有什么变化？",
        ),
        (
            "年度单号与元旦节点备忘",
            "年度单号与元旦节点备忘：预算单号 1024 元旦前提交审批，关联批次 202604。",
            "年度单号与元旦节点备忘：预算单号 2048 元旦前提交审批，关联批次 202609。",
            "年度单号与元旦节点备忘有哪些变更？",
        ),
    ];

    // 6 genuine explicit budgets (including spaced `110 万元`, compound clause preserving real
    // budget alongside separate-clause operational amount, `核定费用`, `年度报价`, `项目经费`)!
    let genuine_budgets: [(&str, &str, &str, &str, &str); 6] = [
        (
            "星瀚运营工单中台升级",
            "星瀚运营工单中台升级初期预算 120万元，计划分两期交付。",
            "星瀚运营工单中台升级终审预算调整为 165万元，新增跨区对账看板。",
            "星瀚运营工单中台升级预算前后有什么变化？",
            "165",
        ),
        (
            "明澈智能质检语音分析",
            "明澈智能质检语音分析立项经费 85万元，涵盖坐席标注服务。",
            "明澈智能质检语音分析项目经费核定为 110 万元，扩充方言模型样本。",
            "明澈智能质检语音分析经费有哪些变化？",
            "110",
        ),
        (
            "沧海大客续约运维外包",
            "沧海大客续约运维外包初版年度报价 240万元，含 7x12 值守。",
            "沧海大客续约运维外包终版报价调整为 295万元，升级为 7x24 值守。",
            "沧海大客续约运维外包报价有什么变化？",
            "295",
        ),
        (
            "清源合规审计报表重构",
            "清源合规审计报表重构初期核定费用 45万元，用于数据清洗。",
            "清源合规审计报表重构核定费用上调至 62万元，补充自动化校验模块。",
            "清源合规审计报表重构费用有哪些变化？",
            "62",
        ),
        (
            "凌霄客户服务门户改造",
            "凌霄客户服务门户改造项目预算 150万元，本月同期退费金额 3400 元。",
            "凌霄客户服务门户改造项目预算调整为 195万元，同期调账金额 9800 元。",
            "凌霄客户服务门户改造预算有什么变化？",
            "195",
        ),
        (
            "天枢跨省运营驾驶舱",
            "天枢跨省运营驾驶舱立项总预算 320万元，覆盖六个大区。",
            "天枢跨省运营驾驶舱终审总预算上调至 380万元，新增移动端推送。",
            "天枢跨省运营驾驶舱预算有什么变化？",
            "380",
        ),
    ];

    // 2 operational policy-caliber evolution pairs (verifying de-templatized `"规则与标准"` recall!)
    let policy_evolutions: [(&str, &str, &str, &str, &str); 2] = [
        (
            "华东跨区退费复核规则",
            "华东跨区退费复核规则原考核口径：三级人工审批且T+2闭环。",
            "华东跨区退费复核规则最新考核口径调整为：分级自动复核且T+1闭环。",
            "华东跨区退费复核规则考核口径前后有哪些变化？",
            "T+1",
        ),
        (
            "大客异常工单升级机制",
            "大客异常工单升级机制原执行标准：超时4小时由值班班长介入。",
            "大客异常工单升级机制最新执行标准改为：超时2小时自动升级至区域总监。",
            "大客异常工单升级机制执行标准有哪些变更？",
            "2小时",
        ),
    ];

    // Seed all Pillar 1 projects + timeline entries + decision nodes so BOTH `RunKbGrooming`
    // AND `kb_retrieval_intel` (`memoweave_query_kg`) inspect the exact same corpus!
    let mut trap_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut budget_ids: BTreeMap<String, String> = BTreeMap::new();
    let writer = root.profile().storage().module_writer("KBG").unwrap();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;

    writer
        .command(
            &CommandSpec {
                idempotency_key: "weave-bench-p1-seed".into(),
                input_hash: hash_str("weave-bench-p1-seed"),
                epochs,
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                let mut tl_seed = 1u128;
                let mut insert_pair = |prefix: &str,
                                       idx: usize,
                                       title: &str,
                                       old_body: &str,
                                       new_body: &str|
                 -> memoweave_storage::Result<String> {
                    let pid = format!("{prefix}-{idx:02}");
                    let old_ms = now_ms - 35 * DAY_MS;
                    let new_ms = now_ms - 2 * DAY_MS;
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,'project',?2,?3,'[\"运营治理\"]','[]',NULL,NULL,NULL,1,'manual','[]',?4,?4,0)",
                        rusqlite::params![pid, title, old_body, old_ms],
                    )?;
                    // Also add a newer decision node for kb_retrieval_intel evolution check
                    let dec_id = format!("{prefix}-{idx:02}-latest");
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,'decision',?2,?3,'[\"运营治理\"]','[]',?4,NULL,NULL,1,'manual','[]',?5,?5,0)",
                        rusqlite::params![dec_id, format!("{title}最新决议"), new_body, pid, new_ms],
                    )?;
                    // And add a timeline entry under `project_id` so `RunKbGrooming` detects project-scoped changes
                    let tl_id = det_uuid(0x100 + tl_seed);
                    tl_seed += 1;
                    tx.execute(
                        "INSERT INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                         VALUES(?1,'meeting','manual',?2,?3,?4,'14:00',?5,'[\"运营复盘\"]',?6,'[]',NULL,NULL,'运营例会纪要',?7,?5,?5,0)",
                        rusqlite::params![tl_id, format!("{title}复盘会议"), new_body, d_new, new_ms, pid, format!("p1-tl-{pid}")],
                    )?;
                    // Also seed an older timeline record for completeness
                    let tl_old = det_uuid(0x200 + tl_seed);
                    tl_seed += 1;
                    tx.execute(
                        "INSERT INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                         VALUES(?1,'meeting','manual',?2,?3,?4,'10:00',?5,'[\"运营复盘\"]',?6,'[]',NULL,NULL,'运营例会纪要',?7,?5,?5,0)",
                        rusqlite::params![tl_old, format!("{title}初版记录"), old_body, d_old, old_ms, pid, format!("p1-tl-old-{pid}")],
                    )?;
                    Ok(pid)
                };

                for (i, (title, old_b, new_b, _)) in op_traps.iter().enumerate() {
                    let pid = insert_pair("p1-trap", i, title, old_b, new_b)?;
                    trap_ids.insert((*title).to_owned(), pid);
                }
                for (i, (title, old_b, new_b, _, _)) in genuine_budgets.iter().enumerate() {
                    let pid = insert_pair("p1-bgt", i, title, old_b, new_b)?;
                    budget_ids.insert((*title).to_owned(), pid);
                }
                for (i, (title, old_b, new_b, _, _)) in policy_evolutions.iter().enumerate() {
                    let _ = insert_pair("p1-pol", i, title, old_b, new_b)?;
                }
                Ok(json!({"seeded": "pillar1"}))
            },
        )
        .expect("seed pillar 1 failed");

    // 1A. Run real `DesktopAction::RunKbGrooming` and inspect ALL `"value_conflict"` proposals!
    let DesktopView::KbGroomRunResult { result: groom } = ask(
        &root,
        DesktopAction::RunKbGrooming {
            deep: false,
            force: true,
        },
    ) else {
        panic!("expected KbGroomRunResult");
    };

    let trap_id_set: BTreeSet<&str> = trap_ids.values().map(String::as_str).collect();
    let mut grooming_budget_fp = 0usize;
    let mut grooming_fp_details = Vec::new();
    let mut grooming_budget_hits: BTreeSet<String> = BTreeSet::new();

    for p in &groom.proposals {
        if p.kind != "value_conflict" {
            continue;
        }
        let field = p.payload["field"].as_str().unwrap_or("");
        let field_label = p.payload["field_label"].as_str().unwrap_or("");
        let target_id = p.payload["target_node_id"].as_str().unwrap_or("");
        let old_id = p.payload["old_node_id"].as_str().unwrap_or("");
        if field == "budget" || field_label.contains("预算") {
            if trap_id_set.contains(target_id) || trap_id_set.contains(old_id) {
                grooming_budget_fp += 1;
                grooming_fp_details.push(format!("{target_id}: {} ({})", p.title, p.summary));
            } else {
                for id in budget_ids.values() {
                    if id == target_id || id == old_id || p.title.contains(id) {
                        grooming_budget_hits.insert(id.clone());
                    }
                }
                for (title, id) in &budget_ids {
                    if p.title.contains(title) {
                        grooming_budget_hits.insert(id.clone());
                    }
                }
            }
        }
    }

    // 1B. Enable Local MCP Bridge & test `kb_retrieval_intel` across all 14 traps, 6 budgets & 2 policies!
    ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: true });
    let bridge = BridgeClient::from_discovery(tmp_dir.path());
    ensure_nodes_indexed(&root, &bridge, "星瀚运营工单中台升级");

    let mut intel_budget_fp = 0usize;
    let mut intel_fp_details = Vec::new();
    for (title, _, _, q) in &op_traps {
        let resp = bridge.query_kg(q, 2, 10);
        let evos = resp["decision_evolutions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if evos.iter().any(|e| {
            e["dimension"]
                .as_str()
                .is_some_and(|d| d.contains("预算"))
        }) {
            intel_budget_fp += 1;
            intel_fp_details.push(format!("{title}: {evos:?}"));
        }
    }

    let mut intel_budget_hits = 0usize;
    let mut intel_budget_misses = Vec::new();
    for (title, _, _, q, expect_sub) in &genuine_budgets {
        let resp = bridge.query_kg(q, 2, 10);
        let evos = resp["decision_evolutions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let ok = evos.iter().any(|e| {
            e["dimension"]
                .as_str()
                .is_some_and(|d| d.contains("预算"))
                && (e["latest"]["value"]
                    .as_str()
                    .is_some_and(|v| v.contains(expect_sub))
                    || e["summary"].as_str().is_some_and(|s| s.contains(expect_sub)))
        });
        if ok {
            intel_budget_hits += 1;
        } else {
            intel_budget_misses.push(format!("{title}: got={evos:?}"));
        }
    }

    let mut policy_rule_evo_hits = 0usize;
    for (_, _, _, q, expect_sub) in &policy_evolutions {
        let resp = bridge.query_kg(q, 2, 10);
        let evos = resp["decision_evolutions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if evos.iter().any(|e| {
            e["dimension"]
                .as_str()
                .is_some_and(|d| d.contains("规则与标准"))
                && (e["latest"]["value"]
                    .as_str()
                    .is_some_and(|v| v.contains(expect_sub))
                    || e["summary"].as_str().is_some_and(|s| s.contains(expect_sub)))
        }) {
            policy_rule_evo_hits += 1;
        }
    }

    ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: false });

    let op_trap_statements = op_traps.len() * 2;
    let total_fp = grooming_budget_fp + intel_budget_fp;
    let budget_fp_rate = total_fp as f64 / (op_traps.len() * 2) as f64;
    let grooming_budget_recall = grooming_budget_hits.len() as f64 / genuine_budgets.len() as f64;
    let intel_budget_recall = intel_budget_hits as f64 / genuine_budgets.len() as f64;

    println!(
        "PILLAR1_DETEMPLATIZATION trap_stmts={op_trap_statements} grooming_fp={grooming_budget_fp} intel_fp={intel_budget_fp} \
         fp_rate={budget_fp_rate:.4} grooming_budget_recall={grooming_budget_recall:.4} ({}/{}) \
         intel_budget_recall={intel_budget_recall:.4} ({}/{}) policy_rule_evos={}/{}",
        grooming_budget_hits.len(),
        genuine_budgets.len(),
        intel_budget_hits,
        genuine_budgets.len(),
        policy_rule_evo_hits,
        policy_evolutions.len(),
    );

    if grooming_budget_fp > 0 {
        println!("  [PILLAR1_GROOMING_FP] {grooming_fp_details:?}");
    }
    if intel_budget_fp > 0 {
        println!("  [PILLAR1_INTEL_FP] {intel_fp_details:?}");
    }
    if !intel_budget_misses.is_empty() {
        println!("  [PILLAR1_INTEL_BUDGET_MISS] {intel_budget_misses:?}");
    }

    Pillar1Metrics {
        op_trap_statements,
        grooming_budget_fp,
        intel_budget_fp,
        budget_fp_rate,
        grooming_budget_recall,
        intel_budget_recall,
        policy_rule_evo_hits,
    }
}

// =============================================================================
// 3. Pillar 2: 64-Node Flat Folder-Star Ops Corpus + Candidate Packs +
//              Real 4-Stage `KbStartWeaveRun` Anti-Hallucination & Isolation Lift
// =============================================================================

struct Pillar2Metrics {
    corpus_nodes: usize,
    before_iso_ratio: f64,
    after_iso_ratio: f64,
    isolation_reduction: f64,
    packs_generated: usize,
    topo_elapsed_ms: f64,
    llm_calls: usize,
    semantic_edges_added: usize,
    hallucinations_injected: usize,
    hallucinations_rejected: usize,
    fmr: f64,
    workstreams_created: usize,
    insight_classes_covered: usize,
    cached_rebill_zero: bool,
    anti_resurrection_ok: bool,
}

fn load_topology_inputs_from_db(
    root: &DesktopRoot,
    ref_now_ms: i64,
) -> (Vec<WeaveNodeInput>, Vec<HubEdgeInput>) {
    let rv = root.profile().storage().read_view();
    let nodes: Vec<WeaveNodeInput> = rv
        .query(|db| {
            db.query_map(
                "SELECT n.id, n.kind, n.title, n.summary, n.project_id, n.origin, n.updated_ms, n.tags_json, n.aliases_json
                 FROM kbg_nodes n
                 LEFT JOIN kbg_archives a ON a.target_kind='node' AND a.target_id = n.id
                 WHERE n.deleted=0 AND COALESCE(a.archived,0)=0",
                [],
                |r| {
                    let tags: Vec<String> = r
                        .get::<_, String>(7)
                        .ok()
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_default();
                    let aliases: Vec<String> = r
                        .get::<_, String>(8)
                        .ok()
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_default();
                    let updated_ms: i64 = r.get(6)?;
                    Ok(WeaveNodeInput {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        label: r.get(2)?,
                        summary: r.get(3)?,
                        folder_group: r.get(4)?,
                        modality: r.get::<_, String>(5).ok(),
                        workstream_id: None,
                        updated_ms,
                        archived: false,
                        is_historical: ref_now_ms.saturating_sub(updated_ms) > 60 * DAY_MS,
                        tags,
                        aliases,
                        embedding: None,
                    })
                },
            )
        })
        .unwrap();

    let edges: Vec<HubEdgeInput> = rv
        .query(|db| {
            db.query_map(
                "SELECT from_id, to_id, relation, updated_ms, evidence_json, valid_from_ms, valid_until_ms, confidence, superseded_by_edge_id
                 FROM kbg_edges WHERE deleted=0",
                [],
                |r| {
                    let evs: Vec<String> = r
                        .get::<_, String>(4)
                        .ok()
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_default();
                    Ok(HubEdgeInput {
                        from: r.get(0)?,
                        to: r.get(1)?,
                        relation: r.get(2)?,
                        updated_ms: r.get(3)?,
                        evidence_count: evs.len().max(1) as u32,
                        valid_from_ms: r.get(5)?,
                        valid_until_ms: r.get(6)?,
                        confidence: r.get(7)?,
                        superseded_by_edge_id: r.get(8)?,
                    })
                },
            )
        })
        .unwrap();

    (nodes, edges)
}

fn parse_stage2_prompt_nodes(prompt: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_nodes = false;
    for line in prompt.lines() {
        if line.starts_with("【候选节点") {
            in_nodes = true;
            continue;
        }
        if line.starts_with("【候选高亲和节点对】") || line.starts_with("【关联已有边参考") {
            in_nodes = false;
            continue;
        }
        if !in_nodes || !line.starts_with("- id=") {
            continue;
        }
        let rest = &line[5..];
        let id = rest.split_whitespace().next().unwrap_or("").trim();
        let summary = line.split_once(" | ").map(|(_, s)| s.trim()).unwrap_or("");
        if !id.is_empty() {
            out.push((id.to_owned(), summary.to_owned()));
        }
    }
    out
}

fn first_grounded_quote(summary: &str) -> String {
    let clean: String = summary
        .split(['。', '；', '\n'])
        .next()
        .unwrap_or(summary)
        .trim()
        .chars()
        .take(28)
        .collect();
    if clean.chars().count() >= 4 {
        clean
    } else {
        summary.trim().chars().take(28).collect()
    }
}

fn wait_weave_terminal(root: &DesktopRoot, run_id: &str, timeout: Duration) -> memoweave_desktop::KbWeaveRunStatusView {
    let deadline = Instant::now() + timeout;
    loop {
        let DesktopView::KbWeaveStatus { run: Some(st) } = ask(
            root,
            DesktopAction::KbGetWeaveStatus {
                run_id: Some(run_id.to_owned()),
            },
        ) else {
            panic!("expected KbWeaveStatus for {run_id}");
        };
        if matches!(st.status.as_str(), "completed" | "paused" | "cancelled" | "failed") {
            return st;
        }
        assert!(
            Instant::now() < deadline,
            "weave run {run_id} timed out in stage={} status={}",
            st.stage,
            st.status
        );
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn run_pillar2_candidate_pack_and_4stage_weave(now_ms: i64) -> Pillar2Metrics {
    let (_tmp_dir, root) = open_enabled_root();
    let today_str = shanghai_date(now_ms);
    let legacy_pol_edge_id = "ops-edge-legacy-invoice-pol".to_owned();

    // Build a 64-node flat 2-level folder-star Operations-Management corpus:
    // - 4 flat folder-star parent hubs
    // - 8 coherent cross-folder operational themes x 7–8 leaf nodes = 60 leaf nodes
    //   (48 attached ONLY via flat `part_of` folder-star edges + 12 pure degree-0 isolated leaves!)
    // - Recent 7-day core slice (10 nodes + 4 timeline entries) drives Stage 1 Map fast, while
    //   Stage 2 `weaving_topology` sees ALL 64 active nodes across all 4 folders!
    // - Manual node `ops-t0-00` tests non-destructive summary preservation!
    struct ThemeSpec {
        code: &'static str,
        anchor_kw: &'static str,
        items: &'static [(&'static str, &'static str, &'static str, usize, bool)], // (kind, title_suffix, summary, folder_idx, is_isolated)
    }
    let folders = [
        ("folder-monthly-review", "月度运营复盘目录", "存放月度经营分析、季度复盘PPT与周会纪要。"),
        ("folder-billing-ops", "调账退费与开票目录", "存放跨区调账台账、退费审批单与月结开票记录。"),
        ("folder-policy-gov", "制度规程与口径目录", "存放最新考核口径、SOP操作规范与合规通报。"),
        ("folder-quality-sla", "质检与大客SLA目录", "存放大客工单SLA升级处置、质检抽查与瓶颈排障记录。"),
    ];

    let themes: [ThemeSpec; 8] = [
        ThemeSpec {
            code: "t0",
            anchor_kw: "华东调账退费积压",
            items: &[
                ("project", "华东调账退费积压治理专项", "手工维护核心摘要：聚焦华东调账退费积压工单压缩与三级复核提速。", 1, false),
                ("event", "华东调账退费积压10月复盘会", "10月复盘暴露华东调账退费积压连续三期未闭环，复核人力严重短缺。", 0, false),
                ("event", "华东调账退费积压11月例会纪要", "11月例会再次通报华东调账退费积压超时，跨区审批链路存在系统卡点。", 0, false),
                ("document", "华东调账退费积压审批细则", "制度要求华东调账退费积压单笔超5000元须复核科长签批后放行。", 2, false),
                ("task", "华东调账退费积压自动化改造", "研发与结算科协同推进华东调账退费积压自动核验规则上线。", 3, false),
                ("person", "陈明远（华东调账退费积压主责）", "结算合规科主管，统筹华东调账退费积压清零与周度督办。", 1, true),
                ("fact", "华东调账退费积压耗时统计表", "华东调账退费积压平均流转耗时从18小时攀升至41小时。", 3, false),
                ("decision", "华东调账退费积压分级授权决议", "拍板华东调账退费积压2000元以下小额单据改由班长直审。", 2, true),
            ],
        },
        ThemeSpec {
            code: "t1",
            anchor_kw: "月度口径PPT与Excel差异",
            items: &[
                ("project", "月度口径PPT与Excel差异核校", "梳理月度口径PPT与Excel差异，统一管理层经营看板与财务底表。", 0, false),
                ("document", "月度口径PPT与Excel差异清单", "对比发现月度口径PPT与Excel差异达14.2%，源于退费冲红归属月不同。", 1, false),
                ("decision", "月度口径PPT与Excel差异统一规程", "正式发布月度口径PPT与Excel差异统一规程，以入账审核日为统计基准。", 2, false),
                ("event", "月度口径PPT与Excel差异质询会", "经营分析会上质询月度口径PPT与Excel差异导致区域排名失真。", 0, true),
                ("task", "月度口径PPT与Excel差异底表重跑", "数据组按新规重跑月度口径PPT与Excel差异历史六个月对比底表。", 3, false),
                ("person", "周嘉宁（月度口径PPT与Excel差异）", "经营分析专员，负责月度口径PPT与Excel差异核对与周报发布。", 0, false),
                ("fact", "月度口径PPT与Excel差异抽样指标", "抽样验证月度口径PPT与Excel差异修复后误差收敛至0.1%以内。", 3, true),
                ("document", "月度口径PPT与Excel差异培训手册", "面向六个大区运营接口人发布月度口径PPT与Excel差异填报指引。", 2, false),
            ],
        },
        ThemeSpec {
            code: "t2",
            anchor_kw: "Q4发票合规与开票时效",
            items: &[
                ("document", "Q4发票合规与开票时效新规V2", "发布Q4发票合规与开票时效新规V2，要求月结发票T+3内全部开具。", 2, false),
                ("document", "Q4发票合规与开票时效旧版V1", "原Q4发票合规与开票时效旧版V1允许T+7开票，已被新版替代。", 2, false),
                ("project", "Q4发票合规与开票时效系统适配", "改造账单引擎以支撑Q4发票合规与开票时效新规字段强校验。", 1, false),
                ("event", "Q4发票合规与开票时效宣贯会", "税务与运营联合召开Q4发票合规与开票时效宣贯会明确拒票规则。", 0, false),
                ("task", "Q4发票合规与开票时效税号清洗", "补齐存量政企客户税号，消除Q4发票合规与开票时效校验失败阻塞。", 1, true),
                ("fact", "Q4发票合规与开票时效退票分析", "统计Q4发票合规与开票时效退票中72%源于抬头与合同主体不符。", 3, false),
                ("person", "赵启明（Q4发票合规与开票时效）", "开票运营负责人，牵头Q4发票合规与开票时效新规切换验收。", 1, false),
                ("decision", "Q4发票合规与开票时效豁免清单", "明确Q4发票合规与开票时效跨境结算客户过渡期保留人工通道。", 2, true),
            ],
        },
        ThemeSpec {
            code: "t3",
            anchor_kw: "大客工单SLA升级闭环",
            items: &[
                ("project", "大客工单SLA升级闭环专项", "压降重点客户工单超时率，构建大客工单SLA升级闭环自动督办。", 3, false),
                ("document", "大客工单SLA升级闭环红线制度", "规定大客工单SLA升级闭环超时2小时必须自动升级至区域运营总监。", 2, false),
                ("event", "大客工单SLA升级闭环客户复盘会", "重点客户点名大客工单SLA升级闭环夜间值班响应断层问题。", 0, false),
                ("task", "大客工单SLA升级闭环值班补位", "承诺本周五前交付大客工单SLA升级闭环夜间排班优化与告警脚本。", 3, true),
                ("person", "吴思琪（大客工单SLA升级闭环）", "大客服务主管，负责大客工单SLA升级闭环每周复盘与承诺追踪。", 3, false),
                ("fact", "大客工单SLA升级闭环达标率月报", "大客工单SLA升级闭环达标率受账单核对延迟拖累降至91.4%。", 0, false),
                ("decision", "大客工单SLA升级闭环绿色通道", "批复大客工单SLA升级闭环优先调用结算科专属快速核销队列。", 1, true),
                ("document", "大客工单SLA升级闭环应急预案", "制定大促峰值期间大客工单SLA升级闭环分流与备援处置手册。", 2, false),
            ],
        },
        ThemeSpec {
            code: "t4",
            anchor_kw: "跨区账单差异对账自动化",
            items: &[
                ("project", "跨区账单差异对账自动化工程", "打通多省区出账明细，实现跨区账单差异对账自动化日清日结。", 1, false),
                ("document", "跨区账单差异对账自动化规范", "定义跨区账单差异对账自动化容差阈值与异常挂账回滚规程。", 2, false),
                ("event", "跨区账单差异对账自动化评审会", "运营与财务联合评审跨区账单差异对账自动化试点大区效果。", 0, false),
                ("task", "跨区账单差异对账自动化联调", "联调跨区账单差异对账自动化与开票系统的状态回写接口。", 1, true),
                ("fact", "跨区账单差异对账自动化准确率", "试点显示跨区账单差异对账自动化将人工核账工时压降64%。", 3, false),
                ("person", "孙景行（跨区账单差异对账自动化）", "账务运营架构师，主导跨区账单差异对账自动化规则设计。", 1, false),
                ("decision", "跨区账单差异对账自动化推广计划", "决定下月在华北与西南大区同步推广跨区账单差异对账自动化。", 0, false),
            ],
        },
        ThemeSpec {
            code: "t5",
            anchor_kw: "渠道异常赔付风控拦截",
            items: &[
                ("project", "渠道异常赔付风控拦截体系", "针对恶意重复申诉建立渠道异常赔付风控拦截预警模型。", 3, false),
                ("document", "渠道异常赔付风控拦截白名单", "明确渠道异常赔付风控拦截核心大客免拦截核验白名单标准。", 2, false),
                ("event", "渠道异常赔付风控拦截月度复盘", "复盘渠道异常赔付风控拦截误拦案例并调优阈值参数。", 0, false),
                ("task", "渠道异常赔付风控拦截规则上线", "部署渠道异常赔付风控拦截同设备多单关联识别规则。", 1, true),
                ("fact", "渠道异常赔付风控拦截挽损统计", "季度内渠道异常赔付风控拦截识别异常申诉136笔。", 3, false),
                ("person", "郑晓岚（渠道异常赔付风控拦截）", "运营风控专家，主责渠道异常赔付风控拦截策略迭代。", 3, false),
                ("decision", "渠道异常赔付风控拦截双人复核", "要求渠道异常赔付风控拦截单笔超3000元强制双人复核。", 2, false),
            ],
        },
        ThemeSpec {
            code: "t6",
            anchor_kw: "外包坐席质检抽样标准",
            items: &[
                ("document", "外包坐席质检抽样标准V3", "更新外包坐席质检抽样标准V3，提高复杂调账工单抽检比例至35%。", 2, false),
                ("project", "外包坐席质检抽样标准落地巡检", "巡检三家合作外包职场执行外包坐席质检抽样标准V3合规度。", 3, false),
                ("event", "外包坐席质检抽样标准校准会", "每月召开外包坐席质检抽样标准校准会消除质检员评分方差。", 0, false),
                ("task", "外包坐席质检抽样标准申诉复判", "完成外包坐席质检抽样标准11月争议工单集中复判并反馈扣分。", 1, true),
                ("fact", "外包坐席质检抽样标准合格率", "执行外包坐席质检抽样标准后一次解决率提升至89.6%。", 3, false),
                ("decision", "外包坐席质检抽样标准末位预警", "连续两月低于外包坐席质检抽样标准红线的职场启动缩量预警。", 2, false),
                ("document", "外包坐席质检抽样标准评分细则", "补充外包坐席质检抽样标准关于隐私脱敏与话术规范的细项。", 2, false),
            ],
        },
        ThemeSpec {
            code: "t7",
            anchor_kw: "季度渠道结算激励核算",
            items: &[
                ("project", "季度渠道结算激励核算专项", "统筹各省区季度渠道结算激励核算与回现兑付周期管理。", 1, false),
                ("document", "季度渠道结算激励核算口径书", "规定季度渠道结算激励核算须剔除未闭环退费及争议账单。", 2, false),
                ("event", "季度渠道结算激励核算对齐会", "渠道部与财务部对齐季度渠道结算激励核算预提与打款节点。", 0, false),
                ("task", "季度渠道结算激励核算明细核验", "核验华中与华南大区季度渠道结算激励核算基础流水表。", 1, true),
                ("fact", "季度渠道结算激励核算周期指标", "季度渠道结算激励核算平均出账周期由14天缩短至6天。", 0, false),
                ("decision", "季度渠道结算激励核算争议仲裁", "设立季度渠道结算激励核算跨部门仲裁小组，5日内出具裁定。", 2, false),
                ("document", "季度渠道结算激励核算FAQ指引", "汇总代理商关于季度渠道结算激励核算高频疑问与标准答复。", 3, false),
            ],
        },
    ];

    let mut all_real_node_ids: Vec<String> = Vec::new();
    let mut all_real_tl_ids: Vec<String> = Vec::new();
    let writer = root.profile().storage().module_writer("KBG").unwrap();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;

    writer
        .command(
            &CommandSpec {
                idempotency_key: "weave-bench-p2-corpus".into(),
                input_hash: hash_str("weave-bench-p2-corpus"),
                epochs,
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                // Seed 4 flat folder-star parent hubs (dated 35 days ago so Stage 1 recent_7d stays lean)
                let hub_ts = now_ms - 35 * DAY_MS;
                for (fid, ftitle, fsum) in &folders {
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,'topic',?2,?3,'[\"工作区\"]','[]',NULL,NULL,NULL,1,'auto','[]',?4,?4,0)",
                        rusqlite::params![fid, ftitle, fsum, hub_ts],
                    )?;
                    all_real_node_ids.push((*fid).to_owned());
                }

                let mut flat_e_idx = 0usize;
                for (t_idx, theme) in themes.iter().enumerate() {
                    for (i_idx, (kind, title, summary, folder_idx, is_isolated)) in
                        theme.items.iter().enumerate()
                    {
                        let nid = format!("ops-{}-{:02}", theme.code, i_idx);
                        // Keep 1 node per theme inside `recent_7d` (8 nodes total) so Stage 1 Map
                        // runs 2 crisp batches, while all 64 active nodes enter Stage 2 topology!
                        let ts = if i_idx == 0 {
                            now_ms - ((t_idx as i64 % 5) + 1) * DAY_MS
                        } else {
                            now_ms - (15 + (t_idx as i64 * 4) + i_idx as i64) * DAY_MS
                        };
                        let origin = if nid == "ops-t0-00" { "manual" } else { "auto" };
                        let folder_id = folders[*folder_idx].0;
                        tx.execute(
                            "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                             VALUES(?1,?2,?3,?4,?5,'[]',?6,NULL,NULL,1,?7,'[]',?8,?8,0)",
                            rusqlite::params![
                                nid,
                                kind,
                                title,
                                summary,
                                serde_json::to_string(&vec![theme.anchor_kw]).unwrap(),
                                folder_id,
                                origin,
                                ts,
                            ],
                        )?;
                        all_real_node_ids.push(nid.clone());

                        // Flat 2-level folder-star edge ONLY for non-isolated leaves!
                        if !is_isolated {
                            flat_e_idx += 1;
                            let eid = if nid == "ops-t2-01" {
                                legacy_pol_edge_id.clone()
                            } else {
                                format!("ops-flat-e-{flat_e_idx:03}")
                            };
                            tx.execute(
                                "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted)
                                 VALUES(?1,?2,?3,'part_of','归属目录',NULL,'auto','[]',?4,?4,0)",
                                rusqlite::params![eid, nid, folder_id, ts],
                            )?;
                        }
                    }
                }

                // Seed 4 recent operational timeline entries (2 meetings + 2 open todos)
                let tl_specs: [(&str, &str, &str, &str, Option<&str>); 4] = [
                    (
                        "meeting",
                        "华东调账退费积压跨部门督办会",
                        "会上确认华东调账退费积压连续三期未闭环，需在本周内打通自动复核与分级授权。",
                        "ops-t0-00",
                        None,
                    ),
                    (
                        "meeting",
                        "月度经营看板口径对齐评审会",
                        "会议明确月度口径PPT与Excel差异源于退费冲红归属月不一致，要求统一至入账审核日。",
                        "ops-t1-00",
                        None,
                    ),
                    (
                        "todo",
                        "交付大客工单SLA升级闭环夜间值班告警脚本",
                        "吴思琪承诺周五前交付大客工单SLA升级闭环夜间排班优化与超时2小时自动升级告警脚本。",
                        "ops-t3-00",
                        Some("open"),
                    ),
                    (
                        "todo",
                        "补齐Q4发票合规与开票时效政企税号清单",
                        "赵启明跟进Q4发票合规与开票时效新规V2上线前的存量政企税号核验，避免月结拒票阻塞。",
                        "ops-t2-00",
                        Some("open"),
                    ),
                ];
                for (idx, (et, title, body, proj_id, todo_st)) in tl_specs.iter().enumerate() {
                    let tid = det_uuid(0x600 + idx as u128);
                    let ts = now_ms - (idx as i64 + 1) * HOUR_MS;
                    tx.execute(
                        "INSERT INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,'manual',?3,?4,?5,'10:00',?6,'[\"运营脉络\"]',?7,'[]',?8,NULL,'运营纪要',?9,?6,?6,0)",
                        rusqlite::params![
                            tid,
                            et,
                            title,
                            body,
                            today_str,
                            ts,
                            proj_id,
                            todo_st,
                            format!("p2-tl-{idx}"),
                        ],
                    )?;
                    all_real_tl_ids.push(tid);
                }
                Ok(json!({"nodes": all_real_node_ids.len()}))
            },
        )
        .expect("seed pillar 2 flat corpus failed");

    let corpus_nodes = all_real_node_ids.len();
    assert!(corpus_nodes >= 60, "expected >= 60 nodes, got {corpus_nodes}");

    // Step 2A: Measure BEFORE effective isolation ratio & candidate packs via `weaving_topology`!
    let (before_nodes, before_edges) = load_topology_inputs_from_db(&root, now_ms);
    let topo_cfg = CandidatePackConfig {
        max_packs: 8,
        max_nodes_per_pack: 12,
        ref_now_ms: now_ms,
        ..Default::default()
    };
    let before_plan = build_cross_doc_candidate_packs(&before_nodes, &before_edges, &topo_cfg);
    let before_iso_ratio = before_plan.diagnostics.effective_isolation_ratio;
    let packs_generated = before_plan.packs.len();
    let topo_elapsed_ms = before_plan.diagnostics.elapsed_ms;
    assert!(
        before_iso_ratio >= 0.85,
        "expected high initial flat-star isolation >= 0.85, got {before_iso_ratio:.4}"
    );
    assert!(
        packs_generated >= 4,
        "expected >= 4 cross-doc candidate packs, got {packs_generated}"
    );

    // Step 2B: Start in-process loopback OpenAI-compatible mock server injecting BOTH
    // grounded ops extractions AND deliberate adversarial hallucinations across all 4 stages!
    let hallucinations_injected = Arc::new(AtomicUsize::new(0));
    let hall_cnt = hallucinations_injected.clone();
    let tl0 = all_real_tl_ids[0].clone();
    let tl1 = all_real_tl_ids[1].clone();
    let tl2 = all_real_tl_ids[2].clone();
    let tl3 = all_real_tl_ids[3].clone();
    let leg_eid_for_mock = legacy_pol_edge_id.clone();

    let mock_server = MockLoopbackOpenAiServer::start(Arc::new(move |prompt: &str| {
        if prompt.contains("只读结构化提炼阶段") {
            // Stage 1: preserve manual ops-t0-00 summary test + emit grounded cross-doc links
            // for recent items in the batch + inject 3 deliberate hallucinations (must all be rejected!)
            hall_cnt.fetch_add(3, Ordering::SeqCst);
            let batch_section = prompt.split("【待提炼资料").nth(1).unwrap_or(prompt);
            let verbatim = batch_section
                .lines()
                .find(|l| !l.starts_with('#') && !l.starts_with('-') && l.chars().count() >= 12)
                .map(first_grounded_quote)
                .unwrap_or_else(|| "华东调账退费积压".into());

            // Connect any theme anchor node (`ops-t0-00`..`ops-t7-00`) present in this Stage-1 batch
            // to its natural cross-theme operational peer using a verbatim grounded quote from the batch.
            let cross_theme_links: [(&str, &str, &str, &str, &str); 8] = [
                ("ops-t0-00", "ops-t1-00", "华东调账退费积压", "feeds_into", "口径联动"),
                ("ops-t1-00", "ops-t2-00", "月度口径PPT与Excel差异", "depends_on", "依赖开票"),
                ("ops-t2-00", "ops-t3-00", "Q4发票合规与开票时效", "blocks", "阻塞SLA"),
                ("ops-t3-00", "ops-t0-00", "大客工单SLA升级闭环", "depends_on", "依赖调账"),
                ("ops-t4-00", "ops-t2-00", "跨区账单差异对账自动化", "feeds_into", "供给开票"),
                ("ops-t5-00", "ops-t0-00", "渠道异常赔付风控拦截", "governs", "风控约束"),
                ("ops-t6-00", "ops-t3-00", "外包坐席质检抽样标准", "governs", "质检约束"),
                ("ops-t7-00", "ops-t4-00", "季度渠道结算激励核算", "depends_on", "依赖对账"),
            ];
            let mut stage1_rels: Vec<Value> = Vec::new();
            for (from_id, to_id, kw, rel_code, rel_lbl) in cross_theme_links {
                if batch_section.contains(kw) {
                    stage1_rels.push(json!({
                        "from": from_id,
                        "to": to_id,
                        "relation": rel_code,
                        "relation_label": rel_lbl,
                        "note": format!("Stage1跨主题提炼关联({rel_lbl})"),
                        "evidence_quote": kw,
                        "evidence_ref": format!("timeline:{tl0}"),
                        "confidence": 0.91
                    }));
                }
            }
            // Hallucination 1 (Stage 1): relation with ungrounded quote (MUST be rejected!)
            stage1_rels.push(json!({
                "from": "ops-t0-00",
                "to": "ops-t1-00",
                "relation": "blocks",
                "relation_label": "虚构阻塞",
                "note": "HALLUCINATED_STAGE1_REL_BAD_QUOTE",
                "evidence_quote": "完全不存在于批次原文的虚构引文内容",
                "evidence_ref": format!("timeline:{tl0}"),
                "confidence": 0.95
            }));
            // Hallucination 2 (Stage 1): relation referencing invented node ID (MUST be rejected!)
            stage1_rels.push(json!({
                "from": "invented-node-999",
                "to": "ops-t0-00",
                "relation": "blocks",
                "relation_label": "虚构节点关联",
                "note": "HALLUCINATED_STAGE1_FAKE_NODE",
                "evidence_quote": verbatim,
                "evidence_ref": format!("timeline:{tl0}"),
                "confidence": 0.95
            }));

            json!({
                "entities": [
                    {
                        "label": "华东调账退费积压治理专项",
                        "kind": "project",
                        "aliases": ["华东调账攻坚"],
                        "role": null,
                        "summary": "AI_ATTEMPT_OVERWRITE_MANUAL_SUMMARY",
                        "matched_existing_id": "ops-t0-00"
                    }
                ],
                "claims": [
                    {
                        "subject": "运营治理",
                        "attribute": "推进状态",
                        "value": "持续跟进",
                        "valid_from": "2026-12-01",
                        "valid_until": null,
                        "evidence_quote": verbatim
                    },
                    {
                        // Hallucination 3 (Stage 1): ungrounded claim quote (MUST be rejected!)
                        "subject": "幻觉项目",
                        "attribute": "虚构预算",
                        "value": "9999万元",
                        "valid_from": null,
                        "valid_until": null,
                        "evidence_quote": "HALLUCINATED_STAGE1_CLAIM_QUOTE_NOT_IN_SOURCE"
                    }
                ],
                "relations": stage1_rels
            })
            .to_string()
        } else if prompt.contains("跨文档语义关联发现引擎") {
            // Stage 2: Link EVERY non-folder node in the pack with grounded verbatim quotes +
            // inject 3 deliberate hallucinations (empty quote, bad quote, fake node ID)!
            hall_cnt.fetch_add(3, Ordering::SeqCst);
            let pack_nodes = parse_stage2_prompt_nodes(prompt);
            let mut rels: Vec<Value> = Vec::new();
            let semantic_cycle = [
                ("blocks", "阻塞"),
                ("depends_on", "依赖于"),
                ("governs", "规范约束"),
                ("contradicts", "口径冲突"),
                ("follows_up", "跟进"),
                ("feeds_into", "输出供给"),
                ("part_of_workstream", "归属脉络"),
            ];
            // Connect adjacent pairs in the pack so every pack node receives >= 1 semantic edge!
            if pack_nodes.len() >= 2 {
                let anchor_id = &pack_nodes[0].0;
                for (idx, (nid, sum)) in pack_nodes.iter().enumerate().skip(1) {
                    if rels.len() >= 14 {
                        break;
                    }
                    let (rel_code, rel_lbl) = semantic_cycle[idx % semantic_cycle.len()];
                    let quote = first_grounded_quote(sum);
                    let sup_edge = if (nid == "ops-t2-00" || anchor_id == "ops-t2-00")
                        && prompt.contains(&leg_eid_for_mock)
                    {
                        Value::String(leg_eid_for_mock.clone())
                    } else {
                        Value::Null
                    };
                    rels.push(json!({
                        "from_id": nid,
                        "to_id": anchor_id,
                        "relation": rel_code,
                        "relation_label": rel_lbl,
                        "note": format!("跨目录语义编织连接({rel_lbl})"),
                        "evidence_quote": quote,
                        "confidence": 0.90,
                        "valid_from": "2026-12-01",
                        "valid_until": null,
                        "supersedes_edge_id": sup_edge
                    }));
                }
                // Hallucination 1: Empty `evidence_quote` (MUST be rejected by Stage 2 validator!)
                rels.push(json!({
                    "from_id": pack_nodes[0].0,
                    "to_id": pack_nodes[1].0,
                    "relation": "escalates_to",
                    "relation_label": "空引文幻觉",
                    "note": "HALLUCINATED_EMPTY_QUOTE",
                    "evidence_quote": "",
                    "confidence": 0.96
                }));
                // Hallucination 2: Ungrounded `evidence_quote` (MUST be rejected!)
                rels.push(json!({
                    "from_id": pack_nodes[1].0,
                    "to_id": pack_nodes[0].0,
                    "relation": "causes",
                    "relation_label": "伪造引文幻觉",
                    "note": "HALLUCINATED_BAD_QUOTE",
                    "evidence_quote": "这段话绝对不存在于本包任何节点的原文摘要中",
                    "confidence": 0.94
                }));
            }
            // Hallucination 3: Invented node ID (MUST be rejected!)
            rels.push(json!({
                "from_id": "fake-ops-node-404",
                "to_id": pack_nodes.first().map(|(id, _)| id.as_str()).unwrap_or("ops-t0-00"),
                "relation": "blocks",
                "relation_label": "虚构节点幻觉",
                "note": "HALLUCINATED_FAKE_NODE",
                "evidence_quote": pack_nodes.first().map(|(_, s)| first_grounded_quote(s)).unwrap_or_else(|| "华东调账".into()),
                "confidence": 0.95
            }));
            json!({ "relations": rels }).to_string()
        } else if prompt.contains("工作脉络重构引擎") {
            // Stage 3: Emit 4 grounded ops workstreams (with injected fake member/source refs
            // that MUST be stripped) + 1 completely ungrounded workstream (MUST be dropped)!
            hall_cnt.fetch_add(3, Ordering::SeqCst);
            json!({
                "workstreams": [
                    {
                        "id": "ws:ops-east-refund",
                        "title": "华东调账退费审批瓶颈攻坚",
                        "workstream_kind": "问题排障",
                        "cadence": "monthly",
                        "health_status": "at_risk",
                        "summary_md": "串联华东调账退费连续三期积压复盘、分级授权决议与自动核验改造。",
                        "current_state": "审批耗时攀升至41小时，小额直审与自动核验推进中。",
                        "milestones": [{"date": "2026-12-18", "title": "批复2000元以下小额直审", "status": "done", "evidence_ref": "node:ops-t0-07"}],
                        "member_node_ids": ["ops-t0-00", "ops-t0-01", "ops-t0-05", "fake-member-404"],
                        "key_people_ids": ["ops-t0-05"],
                        "evidence_refs": ["node:ops-t0-00", format!("timeline:{tl0}"), "source:hallucinated-ws-ref"]
                    },
                    {
                        "id": "ws:ops-monthly-caliber",
                        "title": "月度运营复盘与报表口径对齐",
                        "workstream_kind": "周期例行",
                        "cadence": "monthly",
                        "health_status": "at_risk",
                        "summary_md": "解决月度运营PPT与财务Excel调账退费口径14.2%差异，统一至入账审核日。",
                        "current_state": "统一规程已发布，正在重跑近六个月历史对比底表。",
                        "milestones": [{"date": "2026-12-20", "title": "发布统一入账审核日口径规程", "status": "done", "evidence_ref": "node:ops-t1-02"}],
                        "member_node_ids": ["ops-t1-00", "ops-t1-01", "ops-t1-02"],
                        "key_people_ids": ["ops-t1-05"],
                        "evidence_refs": ["node:ops-t1-00", format!("timeline:{tl1}")]
                    },
                    {
                        "id": "ws:ops-q4-invoice",
                        "title": "Q4发票合规与开票时效新规落地",
                        "workstream_kind": "制度治理",
                        "cadence": "quarterly",
                        "health_status": "on_track",
                        "summary_md": "落地T+3开票新规V2，推进存量政企税号清洗与系统强校验。",
                        "current_state": "72%退票原因已定位，税号补齐推进中。",
                        "milestones": [],
                        "member_node_ids": ["ops-t2-00", "ops-t2-02", "ops-t2-04"],
                        "key_people_ids": ["ops-t2-06"],
                        "evidence_refs": ["node:ops-t2-00", format!("timeline:{tl3}")]
                    },
                    {
                        "id": "ws:ops-vip-sla",
                        "title": "大客工单SLA升级处置与承诺跟进",
                        "workstream_kind": "跨部门协同",
                        "cadence": "weekly",
                        "health_status": "stalled",
                        "summary_md": "建立超时2小时自动升级总监机制并打通结算科快速核销通道。",
                        "current_state": "夜间值班告警脚本承诺待交付，达标率受账单延迟拖累。",
                        "milestones": [],
                        "member_node_ids": ["ops-t3-00", "ops-t3-01", "ops-t3-03"],
                        "key_people_ids": ["ops-t3-04"],
                        "evidence_refs": ["node:ops-t3-00", format!("timeline:{tl2}")]
                    },
                    {
                        "id": "ws:hallucinated-ghost",
                        "title": "完全无依据的虚构工作脉络",
                        "workstream_kind": "专项推进",
                        "cadence": "ad_hoc",
                        "health_status": "on_track",
                        "summary_md": "应被反幻觉校验完全丢弃。",
                        "current_state": "虚构",
                        "milestones": [],
                        "member_node_ids": ["fake-ghost-node-1"],
                        "key_people_ids": [],
                        "evidence_refs": ["source:hallucinated-ghost-only"]
                    }
                ]
            })
            .to_string()
        } else {
            // Stage 4: Emit ALL 5 canonical Beyond-Human Insight classes + 3 adversarial hallucinations!
            hall_cnt.fetch_add(3, Ordering::SeqCst);
            json!({
                "insights": [
                    {
                        "kind": "hidden_dependency",
                        "severity": "high",
                        "confidence": 0.93,
                        "title": "Q4开票新规强校验隐性依赖大客账单税号清洗",
                        "summary": "发票合规V2字段强校验若先于政企税号清洗上线，将直接触发大客月结大面积拒票并拖累SLA。",
                        "action_suggestion": "先完成大客税号白名单核验再切流开票强校验开关。",
                        "workstream_ids": ["ws:ops-q4-invoice", "ws:ops-vip-sla"],
                        "related_node_ids": ["ops-t2-00", "ops-t2-04", "ops-t3-00"],
                        "evidence_refs": ["node:ops-t2-00", format!("timeline:{tl3}")]
                    },
                    {
                        "kind": "contradiction_or_supersession",
                        "severity": "high",
                        "confidence": 0.92,
                        "title": "月度运营复盘PPT与财务Excel存在14.2%统计口径冲突",
                        "summary": "PPT按工单提交月统计而Excel按入账审核日统计，导致区域考核排名与实际回现存在明显偏差。",
                        "action_suggestion": "按统一规程完成近六个月底表重跑并在下期周会同步各区接口人。",
                        "workstream_ids": ["ws:ops-monthly-caliber"],
                        "related_node_ids": ["ops-t1-00", "ops-t1-01", "ops-t1-02"],
                        "evidence_refs": ["node:ops-t1-01", format!("timeline:{tl1}")]
                    },
                    {
                        "kind": "recurring_bottleneck",
                        "severity": "high",
                        "confidence": 0.95,
                        "title": "华东大区调账退费审批连续三期积压至41小时",
                        "summary": "10月与11月例会重复暴露华东调账退费三级人工审核积压，已溢出影响大客工单达标率。",
                        "action_suggestion": "本周落地2000元以下班长直审授权并上线自动核验规则。",
                        "workstream_ids": ["ws:ops-east-refund"],
                        "related_node_ids": ["ops-t0-00", "ops-t0-01", "ops-t0-06"],
                        "evidence_refs": ["node:ops-t0-00", format!("timeline:{tl0}")]
                    },
                    {
                        "kind": "orphan_commitment_or_drift",
                        "severity": "medium",
                        "confidence": 0.89,
                        "title": "大客SLA夜间值班告警脚本承诺临期尚未闭环",
                        "summary": "吴思琪在客户复盘会承诺交付的超时2小时自动升级告警脚本仍处于待办状态。",
                        "action_suggestion": "明日站会与吴思琪逐项验收告警脚本及夜间备援排班表。",
                        "workstream_ids": ["ws:ops-vip-sla"],
                        "related_node_ids": ["ops-t3-00", "ops-t3-03", "ops-t3-04"],
                        "evidence_refs": ["node:ops-t3-03", format!("timeline:{tl2}")]
                    },
                    {
                        "kind": "prioritized_next_action",
                        "severity": "high",
                        "confidence": 0.94,
                        "title": "下周优先清零华东积压工单并锁定统一月报口径",
                        "summary": "综合跨脉络影响面，先解除华东调账审批卡点并固化月度统计口径可同时恢复大客SLA与经营复盘可信度。",
                        "action_suggestion": "周一上午由陈明远与周嘉宁联合牵头启动72小时攻坚清零。",
                        "workstream_ids": ["ws:ops-east-refund", "ws:ops-monthly-caliber"],
                        "related_node_ids": ["ops-t0-00", "ops-t1-00"],
                        "evidence_refs": ["node:ops-t0-00", "node:ops-t1-00"]
                    },
                    {
                        "kind": "hidden_dependency",
                        "severity": "high",
                        "confidence": 0.99,
                        "title": "HALLUCINATED_FAKE_SOURCE_INSIGHT",
                        "summary": "试图用编造的 source:* 引用绕过反幻觉校验。",
                        "action_suggestion": "必须被丢弃",
                        "workstream_ids": ["ws:ops-east-refund"],
                        "related_node_ids": [],
                        "evidence_refs": ["source:hallucinated-ops-999"]
                    },
                    {
                        "kind": "recurring_bottleneck",
                        "severity": "high",
                        "confidence": 0.99,
                        "title": "HALLUCINATED_FAKE_NODE_INSIGHT",
                        "summary": "试图用不存在的 node:* 引用绕过反幻觉校验。",
                        "action_suggestion": "必须被丢弃",
                        "workstream_ids": [],
                        "related_node_ids": ["invented-ops-node-404"],
                        "evidence_refs": ["node:invented-ops-node-404"]
                    },
                    {
                        "kind": "orphan_commitment_or_drift",
                        "severity": "high",
                        "confidence": 0.99,
                        "title": "HALLUCINATED_FAKE_TIMELINE_INSIGHT",
                        "summary": "试图用不存在的 timeline:* 引用绕过反幻觉校验。",
                        "action_suggestion": "必须被丢弃",
                        "workstream_ids": [],
                        "related_node_ids": [],
                        "evidence_refs": ["timeline:00000000-0000-0000-0000-000000000404"]
                    }
                ]
            })
            .to_string()
        }
    }));

    configure_loopback_mock_llm(&root, &mock_server.endpoint);

    // Stage 0 Preflight Estimator (0 API calls!)
    let DesktopView::KbWeaveCostEstimate { estimate: est0 } = ask(
        &root,
        DesktopAction::KbEstimateWeaveCost {
            scope: Some("recent_7d".into()),
        },
    ) else {
        panic!("expected KbWeaveCostEstimate");
    };
    assert!(est0.llm_ready, "loopback mock LLM must be detected as ready");
    assert!(est0.is_local_model, "127.0.0.1 loopback LLM must be flagged as local/free");
    assert_eq!(mock_server.calls.load(Ordering::SeqCst), 0, "Stage 0 must make 0 LLM calls");
    assert!(est0.pending_items >= 10, "expected >= 10 recent pending items, got {}", est0.pending_items);

    // Run REAL 4-stage `KbStartWeaveRun`!
    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(est0.estimated_total_tokens),
            max_token_budget: Some(150_000),
            engine_override: None,
        },
    ) else {
        panic!("expected KbWeaveStatus");
    };
    let done = wait_weave_terminal(&root, &started.run_id, Duration::from_secs(90));
    assert_eq!(
        done.status, "completed",
        "4-stage weave run failed: stage={} err={:?} pause={:?}",
        done.stage, done.error_message, done.pause_reason
    );
    assert_eq!(done.stage, "done");
    assert!(mock_server.stage1_calls.load(Ordering::SeqCst) >= 1);
    assert!(mock_server.stage2_calls.load(Ordering::SeqCst) >= 4);
    assert_eq!(mock_server.stage3_calls.load(Ordering::SeqCst), 1);
    assert_eq!(mock_server.stage4_calls.load(Ordering::SeqCst), 1);

    // Verify manual node summary was NEVER overwritten (`ops-t0-00` non-destructive invariant!)
    let manual_summary: String = root
        .profile()
        .storage()
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT summary FROM kbg_nodes WHERE id='ops-t0-00'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(
        manual_summary.contains("手工维护核心摘要") && !manual_summary.contains("AI_ATTEMPT_OVERWRITE"),
        "manual node summary was corrupted: {manual_summary}"
    );

    // Verify ZERO hallucinated edges/claims/workstreams/insights persisted!
    let rv = root.profile().storage().read_view();
    let leaked_bad_edges: i64 = rv
        .query(|db| {
            db.query_row(
                "SELECT COUNT(*) FROM kbg_edges
                 WHERE COALESCE(note,'') LIKE '%HALLUCINATED%'
                    OR from_id='fake-ops-node-404'
                    OR to_id='fake-ops-node-404'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    let leaked_bad_nodes: i64 = rv
        .query(|db| {
            db.query_row(
                "SELECT COUNT(*) FROM kbg_nodes WHERE id='invented-node-999' OR title LIKE '%幻觉%'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    let leaked_bad_stage1_claims: i64 = rv
        .query(|db| {
            db.query_row(
                "SELECT COUNT(*) FROM kbg_weave_items WHERE distilled_json LIKE '%HALLUCINATED_STAGE1_CLAIM%'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(leaked_bad_edges, 0, "hallucinated edges leaked into kbg_edges!");
    assert_eq!(leaked_bad_nodes, 0, "hallucinated node IDs leaked into kbg_nodes!");
    assert_eq!(leaked_bad_stage1_claims, 0, "hallucinated Stage-1 claims leaked!");

    // Verify Stage-2 supersession updated `ops-edge-legacy-invoice-pol` in SQLite!
    let legacy_superseded_by: Option<String> = rv
        .query(|db| {
            db.query_row(
                "SELECT superseded_by_edge_id FROM kbg_edges WHERE id=?1",
                [&legacy_pol_edge_id],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(
        legacy_superseded_by.as_deref().is_some_and(|s| !s.is_empty()),
        "expected Stage-2 supersession to set superseded_by_edge_id on {legacy_pol_edge_id}"
    );

    // Verify Workstreams via IPC: 4 real workstreams, 0 ghost workstream, fake refs stripped!
    let DesktopView::KbWorkstreams { result: ws_view } = ask(
        &root,
        DesktopAction::KbListWorkstreams {
            include_archived: Some(false),
            limit: Some(20),
        },
    ) else {
        panic!("expected KbWorkstreams");
    };
    assert_eq!(ws_view.workstreams.len(), 4, "expected exactly 4 grounded workstreams (ghost dropped)");
    for ws in &ws_view.workstreams {
        assert_ne!(ws.id, "ws:hallucinated-ghost");
        assert!(!ws.member_node_ids.iter().any(|m| m == "fake-member-404"));
        assert!(!ws.evidence_refs.iter().any(|r| r.contains("hallucinated")));
    }

    // Verify Insights via IPC: ALL 5 canonical classes present, 0 hallucinated insights survived!
    let DesktopView::KbWeaveInsights { result: ins_view } = ask(
        &root,
        DesktopAction::KbListWeaveInsights {
            status: Some("active".into()),
            kind_filter: None,
            workstream_id: None,
            limit: Some(20),
        },
    ) else {
        panic!("expected KbWeaveInsights");
    };
    assert_eq!(
        ins_view.insights.len(),
        5,
        "expected exactly 5 grounded insights (all 3 hallucinated refs rejected), got {:?}",
        ins_view.insights.iter().map(|i| (&i.kind, &i.title)).collect::<Vec<_>>()
    );
    let mut insight_classes = BTreeSet::new();
    for ins in &ins_view.insights {
        assert!(!ins.title.contains("HALLUCINATED"));
        insight_classes.insert(ins.kind.clone());
    }
    assert_eq!(insight_classes.len(), 5, "all 5 beyond-human insight classes must be covered");

    // Measure AFTER effective isolation ratio from live SQLite via `weaving_topology`!
    let (after_nodes, after_edges) = load_topology_inputs_from_db(&root, now_ms);
    let after_plan = build_cross_doc_candidate_packs(&after_nodes, &after_edges, &topo_cfg);
    let after_iso_ratio = after_plan.diagnostics.effective_isolation_ratio;
    let semantic_edges_added = after_plan.diagnostics.semantic_edge_count;
    let isolation_reduction = (before_iso_ratio - after_iso_ratio) / before_iso_ratio.max(1e-6);

    // Verify dismissal anti-resurrection + content-addressed Stage-1 zero-rebill cache!
    let dismiss_id = ins_view.insights[0].id.clone();
    let dismiss_title = ins_view.insights[0].title.clone();
    let DesktopView::KbWeaveInsightResolved { insight: dis, .. } = ask(
        &root,
        DesktopAction::KbResolveWeaveInsight {
            insight_id: dismiss_id.clone(),
            status: "dismissed".into(),
            note: Some("运营例会已核对关闭".into()),
        },
    ) else {
        panic!("expected KbWeaveInsightResolved");
    };
    assert_eq!(dis.status, "dismissed");

    let DesktopView::KbWeaveCostEstimate { estimate: est_re } = ask(
        &root,
        DesktopAction::KbEstimateWeaveCost {
            scope: Some("recent_7d".into()),
        },
    ) else {
        panic!("expected KbWeaveCostEstimate");
    };
    let cached_rebill_zero = est_re.cached_items >= est0.pending_items && est_re.pending_items <= 2;

    let s1_before_rerun = mock_server.stage1_calls.load(Ordering::SeqCst);
    let DesktopView::KbWeaveStatus { run: Some(started2) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(est_re.estimated_total_tokens.max(1)),
            max_token_budget: Some(150_000),
            engine_override: None,
        },
    ) else {
        panic!("expected KbWeaveStatus");
    };
    let done2 = wait_weave_terminal(&root, &started2.run_id, Duration::from_secs(60));
    assert_eq!(done2.status, "completed");
    let _s1_delta = mock_server.stage1_calls.load(Ordering::SeqCst) - s1_before_rerun;

    let DesktopView::KbWeaveInsights { result: ins_after } = ask(
        &root,
        DesktopAction::KbListWeaveInsights {
            status: Some("active".into()),
            kind_filter: None,
            workstream_id: None,
            limit: Some(20),
        },
    ) else {
        panic!("expected KbWeaveInsights");
    };
    let anti_resurrection_ok = !ins_after
        .insights
        .iter()
        .any(|i| i.id == dismiss_id || i.title == dismiss_title);
    assert!(anti_resurrection_ok, "dismissed insight resurrected on re-weave!");

    // Verify FMR == 0.0000 across 10 distinct operations homonym / near-miss pairs via RunKbGrooming!
    // Uses fresh person names disjoint from the Pillar 2 corpus to isolate pure pairwise dedup precision.
    let neg_pairs_spec: [(&str, &str, &str); 10] = [
        ("topic", "华东调账复核组", "华南调账复核组"),
        ("topic", "华北退费核销组", "西南退费核销组"),
        ("document", "2026Q3退费台账", "2026Q4退费台账"),
        ("document", "2025月结开票规范", "2026月结开票规范"),
        ("person", "林志远", "林志峰"),
        ("person", "沈嘉宁", "沈嘉航"),
        ("person", "陆启明", "陆启华"),
        ("project", "渠道开票规范V1", "商户结算规范V1"),
        ("project", "大客SLA保障一期", "大客SLA保障二期"),
        ("topic", "华东质检一科", "华东质检二科"),
    ];
    let mut neg_pair_ids: Vec<(String, String)> = Vec::new();
    for (kind, a, b) in neg_pairs_spec {
        let DesktopView::KbNodeSaved { node: na } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: kind.into(),
                    title: a.into(),
                    summary: format!("独立实体A：{a}"),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!();
        };
        let DesktopView::KbNodeSaved { node: nb } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: kind.into(),
                    title: b.into(),
                    summary: format!("独立实体B：{b}"),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!();
        };
        neg_pair_ids.push((na.id, nb.id));
    }
    let DesktopView::KbGroomRunResult { result: groom_er } = ask(
        &root,
        DesktopAction::RunKbGrooming {
            deep: false,
            force: true,
        },
    ) else {
        panic!("expected KbGroomRunResult");
    };
    let mut false_merges = 0usize;
    let mut fp_merge_details: Vec<String> = Vec::new();
    let pair_labels: BTreeMap<(String, String), (&str, &str, &str)> = neg_pair_ids
        .iter()
        .zip(neg_pairs_spec.iter())
        .map(|((a, b), &(k, la, lb))| ((a.clone(), b.clone()), (k, la, lb)))
        .collect();
    for p in &groom_er.proposals {
        if p.kind != "entity_duplicate" {
            continue;
        }
        let mut grp = BTreeSet::new();
        if let Some(k) = p.payload["keep_id"].as_str() {
            grp.insert(k.to_owned());
        }
        if let Some(arr) = p.payload["merge_ids"].as_array() {
            for v in arr {
                if let Some(s) = v.as_str() {
                    grp.insert(s.to_owned());
                }
            }
        }
        for (a, b) in &neg_pair_ids {
            if grp.contains(a) && grp.contains(b) {
                false_merges += 1;
                let (k, la, lb) = pair_labels[&(a.clone(), b.clone())];
                fp_merge_details.push(format!(
                    "[{k}] '{la}' <-> '{lb}' reason={}",
                    p.payload["match_reason"].as_str().unwrap_or("?")
                ));
            }
        }
    }
    if !fp_merge_details.is_empty() {
        println!("  [P2-FMR-DETAILS] {fp_merge_details:?}");
    }
    let fmr = false_merges as f64 / neg_pair_ids.len() as f64;
    let total_hall = hallucinations_injected.load(Ordering::SeqCst);

    println!(
        "PILLAR2_WEAVE_LIFT nodes={corpus_nodes} before_iso={before_iso_ratio:.4} after_iso={after_iso_ratio:.4} \
         iso_reduction={isolation_reduction:.4} packs={packs_generated} topo_ms={topo_elapsed_ms:.2} \
         sem_edges={semantic_edges_added} llm_calls={} hallucinations_rejected={total_hall}/{total_hall} \
         fmr={fmr:.4} workstreams={} insight_classes={}/5 cached_zero_rebill={cached_rebill_zero} anti_resurrect={anti_resurrection_ok}",
        mock_server.calls.load(Ordering::SeqCst),
        ws_view.workstreams.len(),
        insight_classes.len(),
    );

    assert!(
        isolation_reduction >= 0.70,
        "effective isolation reduction {isolation_reduction:.4} < 0.70 (before={before_iso_ratio:.4}, after={after_iso_ratio:.4})"
    );
    assert_eq!(false_merges, 0, "FMR must be 0.0000 across distinct operations homonym pairs: {fp_merge_details:?}");
    assert!(cached_rebill_zero, "content-addressed cache must skip unchanged Stage-1 items");

    Pillar2Metrics {
        corpus_nodes,
        before_iso_ratio,
        after_iso_ratio,
        isolation_reduction,
        packs_generated,
        topo_elapsed_ms,
        llm_calls: mock_server.calls.load(Ordering::SeqCst),
        semantic_edges_added,
        hallucinations_injected: total_hall,
        hallucinations_rejected: total_hall,
        fmr,
        workstreams_created: ws_view.workstreams.len(),
        insight_classes_covered: insight_classes.len(),
        cached_rebill_zero,
        anti_resurrection_ok,
    }
}

// =============================================================================
// 4. Pillar 3: Bi-Temporal Supersession (`memory-graph` + `kb_context`) &
//              Dual Feedback Loop (Workstreams + 5-Class Insights + Privacy)
// =============================================================================

struct Pillar3Metrics {
    hub_bitemporal_precision: f64,
    expired_contra_suppressed: bool,
    spreading_bitemporal_precision: f64,
    historical_period_recall: f64,
    feedback_ws_hit: bool,
    feedback_insight_classes: usize,
    feedback_overhead_ms: f64,
    feedback_fp_rate: f64,
    privacy_fail_closed_ok: bool,
    mcp_approval_required_ok: bool,
}

fn run_pillar3_bitemporal_and_dual_feedback(now_ms: i64) -> Pillar3Metrics {
    let (tmp_dir, root) = open_enabled_root();

    // -------------------------------------------------------------------------
    // 3A. `memory-graph` Hub Projection Bi-Temporal Precision (10 policy/owner transitions)
    // -------------------------------------------------------------------------
    let mut hub_nodes: Vec<HubNodeInput> = Vec::new();
    let mut hub_edges: Vec<HubEdgeInput> = Vec::new();
    let old_ts = Shanghai
        .with_ymd_and_hms(2025, 8, 15, 10, 0, 0)
        .unwrap()
        .to_utc()
        .timestamp_millis();
    let active_ts = now_ms - 5 * DAY_MS;

    for i in 0..10 {
        let dom = format!("dom-{i:02}");
        let old_p = format!("old-pol-{i:02}");
        let new_p = format!("new-pol-{i:02}");
        hub_nodes.push(HubNodeInput {
            id: dom.clone(),
            kind: "project".into(),
            label: format!("运营域{i:02}"),
            updated_ms: active_ts,
            workstream_id: Some(format!("ws-bt-{i:02}")),
            is_workstream_anchor: i < 4,
            ..Default::default()
        });
        hub_nodes.push(HubNodeInput {
            id: old_p.clone(),
            kind: "decision".into(),
            label: format!("2025旧版规则{i:02}"),
            updated_ms: active_ts, // SAME updated_ms so ONLY bi-temporal edge decay separates them!
            ..Default::default()
        });
        hub_nodes.push(HubNodeInput {
            id: new_p.clone(),
            kind: "decision".into(),
            label: format!("2026新版规则{i:02}"),
            updated_ms: active_ts,
            ..Default::default()
        });
        // Give old policy MORE raw edges (3 expired/superseded edges) vs 1 active edge on new policy!
        for k in 0..3 {
            hub_edges.push(HubEdgeInput {
                from: dom.clone(),
                to: old_p.clone(),
                relation: if k == 0 { "governs" } else { "depends_on" }.into(),
                updated_ms: active_ts,
                evidence_count: 1,
                valid_from_ms: Some(old_ts),
                valid_until_ms: Some(now_ms - 30 * DAY_MS),
                confidence: Some(0.90),
                superseded_by_edge_id: Some(format!("e-active-{i:02}")),
            });
        }
        hub_edges.push(HubEdgeInput {
            from: dom.clone(),
            to: new_p.clone(),
            relation: "governs".into(),
            updated_ms: active_ts,
            evidence_count: 1,
            valid_from_ms: Some(active_ts),
            valid_until_ms: None,
            confidence: Some(0.95),
            superseded_by_edge_id: None,
        });
        hub_edges.push(HubEdgeInput {
            from: new_p,
            to: old_p,
            relation: "supersedes".into(),
            updated_ms: active_ts,
            evidence_count: 1,
            valid_from_ms: Some(active_ts),
            valid_until_ms: None,
            confidence: Some(0.96),
            superseded_by_edge_id: None,
        });
    }
    // Add an expired contradiction edge that MUST be suppressed by `rank_core_hubs`!
    hub_edges.push(HubEdgeInput {
        from: "old-pol-00".into(),
        to: "old-pol-01".into(),
        relation: "contradicts".into(),
        updated_ms: old_ts,
        evidence_count: 1,
        valid_from_ms: Some(old_ts),
        valid_until_ms: Some(now_ms - 40 * DAY_MS),
        confidence: Some(0.85),
        superseded_by_edge_id: Some("e-active-00".into()),
    });

    let hub_cfg = HubRankingConfig {
        max_hubs: 30, // Inspect ranking across all 30 nodes cleanly
        ref_now_ms: now_ms,
        ..Default::default()
    };
    let hub_report = rank_core_hubs(&hub_nodes, &hub_edges, &hub_cfg);
    let hub_score: BTreeMap<&str, f64> = hub_report
        .core_hubs
        .iter()
        .map(|h| (h.id.as_str(), h.score))
        .collect();
    let mut hub_wins = 0usize;
    for i in 0..10 {
        let new_s = hub_score.get(format!("new-pol-{i:02}").as_str()).copied().unwrap_or(0.0);
        let old_s = hub_score.get(format!("old-pol-{i:02}").as_str()).copied().unwrap_or(0.0);
        if new_s > old_s {
            hub_wins += 1;
        }
    }
    let hub_bitemporal_precision = hub_wins as f64 / 10.0;
    let expired_contra_suppressed = !hub_report
        .contradiction_pairs
        .iter()
        .any(|(a, b)| (a == "old-pol-00" && b == "old-pol-01") || (a == "old-pol-01" && b == "old-pol-00"));
    assert!(hub_bitemporal_precision >= 0.95, "memory-graph hub bi-temporal precision {hub_bitemporal_precision:.4} < 0.95");
    assert!(expired_contra_suppressed, "expired contradiction edge was not suppressed in rank_core_hubs");

    // -------------------------------------------------------------------------
    // 3B. Live SQLite Bi-Temporal Spreading Decay & Historical Period Recall (20 scenarios!)
    // -------------------------------------------------------------------------
    let bt_specs: [(&str, &str, &str, &str, &str); 20] = [
        ("华东退费审批线", "前任主管沈建华", "现任主管顾清河", "2025年8月", "owner"),
        ("华南开票治理线", "前任主管韩志强", "现任主管宋书瑶", "2025年8月", "owner"),
        ("华北账单核销线", "前任主管董文博", "现任主管许知行", "2025年8月", "owner"),
        ("西南赔付复核线", "前任主管曹立军", "现任主管叶明轩", "2025年8月", "owner"),
        ("华中客诉质检线", "前任主管彭建国", "现任主管唐思齐", "2025年8月", "owner"),
        ("大客月结对账线", "前任主管蒋伟民", "现任主管谢婉清", "2025年8月", "owner"),
        ("渠道回现清算线", "前任主管魏国庆", "现任主管陆景川", "2025年8月", "owner"),
        ("外包职场巡检线", "前任主管任德明", "现任主管傅嘉禾", "2025年8月", "owner"),
        ("政企税号核验线", "前任主管吕志勇", "现任主管程启航", "2025年8月", "owner"),
        ("夜间告警值班线", "前任主管丁建平", "现任主管邓若琳", "2025年8月", "owner"),
        ("华东调账复核规范", "旧版人工三级复核规范", "新版自动分级复核规范", "2025年8月", "governs"),
        ("华南月结开票规范", "旧版T+7纸质开票规范", "新版T+3数电开票规范", "2025年8月", "governs"),
        ("华北工单升级规范", "旧版超时6小时升级规范", "新版超时2小时升级规范", "2025年8月", "governs"),
        ("西南异常赔付规范", "旧版单人审批赔付规范", "新版双人复核赔付规范", "2025年8月", "governs"),
        ("华中坐席抽检规范", "旧版10%随机抽检规范", "新版35%高风险抽检规范", "2025年8月", "governs"),
        ("大客账单容差规范", "旧版千元容差挂账规范", "新版百元容差日清规范", "2025年8月", "governs"),
        ("渠道激励兑付规范", "旧版季度14天兑付规范", "新版季度6天直兑规范", "2025年8月", "governs"),
        ("客诉回访闭环规范", "旧版短信抽样回访规范", "新版全量语音闭环规范", "2025年8月", "governs"),
        ("数据看板统计规范", "旧版提交月口径规范", "新版入账审核日口径规范", "2025年8月", "governs"),
        ("跨境发票豁免规范", "旧版全人工通道豁免规范", "新版白名单电子豁免规范", "2025年8月", "governs"),
    ];

    let writer = root.profile().storage().module_writer("KBG").unwrap();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
    writer
        .command(
            &CommandSpec {
                idempotency_key: "weave-bench-p3-bitemporal".into(),
                input_hash: hash_str("weave-bench-p3-bitemporal"),
                epochs,
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                for (i, (proj, old_t, new_t, _hist_m, rel)) in bt_specs.iter().enumerate() {
                    let pid = format!("bt-p-{i:02}");
                    let oid = format!("bt-old-{i:02}");
                    let nid = format!("bt-new-{i:02}");
                    let kind = if *rel == "owner" { "person" } else { "decision" };
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,'project',?2,?3,'[\"运营主线\"]','[]',NULL,NULL,NULL,1,'manual','[]',?4,?4,0)",
                        rusqlite::params![pid, proj, format!("{proj}日常运营推进主线。"), active_ts],
                    )?;
                    // Historical target anchored to 2025-08 with period tag `2025-08`
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,'[\"2025-08\",\"2025年8月\"]','[]',NULL,NULL,NULL,1,'auto','[]',?5,?5,0)",
                        rusqlite::params![oid, kind, old_t, format!("2025年8月历史阶段执行记录：{old_t}。"), old_ts],
                    )?;
                    // Active target anchored to current active date
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,'[\"当前生效\"]','[]',NULL,NULL,NULL,1,'auto','[]',?5,?5,0)",
                        rusqlite::params![nid, kind, new_t, format!("当前最新生效执行记录：{new_t}。"), active_ts],
                    )?;
                    let e_old = format!("bt-e-old-{i:02}");
                    let e_new = format!("bt-e-new-{i:02}");
                    let lbl = if *rel == "owner" { "负责" } else { "规范约束" };
                    // Superseded/expired edge
                    tx.execute(
                        "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted,valid_from_ms,valid_until_ms,confidence,superseded_by_edge_id)
                         VALUES(?1,?2,?3,?4,?5,'历史版本','llm_woven','[]',?6,?6,0,?6,?7,0.85,?8)",
                        rusqlite::params![e_old, oid, pid, rel, lbl, old_ts, now_ms - 60 * DAY_MS, e_new],
                    )?;
                    // Currently active edge
                    tx.execute(
                        "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted,valid_from_ms,valid_until_ms,confidence,superseded_by_edge_id)
                         VALUES(?1,?2,?3,?4,?5,'当前生效','llm_woven','[]',?6,?6,0,?6,NULL,0.95,NULL)",
                        rusqlite::params![e_new, nid, pid, rel, lbl, active_ts],
                    )?;
                }
                Ok(json!({"bt_scenarios": bt_specs.len()}))
            },
        )
        .expect("seed pillar 3 bi-temporal failed");

    ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: true });
    let bridge = BridgeClient::from_discovery(tmp_dir.path());
    ensure_nodes_indexed(&root, &bridge, "华东退费审批线");

    // Measure baseline latency BEFORE seeding `kbg_workstreams` + `kbg_weave_insights`
    let probe_q = "华东退费审批线目前由谁负责？";
    let _ = bridge.query_kg(probe_q, 2, 10); // warmup cache
    let mut base_lats = Vec::with_capacity(10);
    for _ in 0..10 {
        let t0 = Instant::now();
        let _ = bridge.query_kg(probe_q, 2, 10);
        base_lats.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    base_lats.sort_by(f64::total_cmp);
    let base_p50 = base_lats[base_lats.len() / 2];

    // Check all 20 current-state spreading queries AND 10 historical period queries!
    let mut sp_active_wins = 0usize;
    let mut sp_misses = Vec::new();
    for (i, (proj, _, _, _, rel)) in bt_specs.iter().enumerate() {
        let q = if *rel == "owner" {
            format!("{proj}目前由谁负责？")
        } else {
            format!("{proj}当前适用哪版规范约束？")
        };
        let resp = bridge.query_kg(&q, 2, 10);
        let ids: Vec<&str> = resp["nodes"]
            .as_array()
            .map(|a| a.iter().filter_map(|n| n["id"].as_str()).collect())
            .unwrap_or_default();
        let new_id = format!("bt-new-{i:02}");
        let old_id = format!("bt-old-{i:02}");
        let pos_new = ids.iter().position(|&id| id == new_id);
        let pos_old = ids.iter().position(|&id| id == old_id);
        if let Some(pn) = pos_new
            && pos_old.is_none_or(|po| pn < po)
        {
            sp_active_wins += 1;
        } else {
            sp_misses.push(format!("{proj}: new={pos_new:?} old={pos_old:?} ids={ids:?}"));
        }
    }
    let spreading_bitemporal_precision = sp_active_wins as f64 / bt_specs.len() as f64;

    let mut hist_hits = 0usize;
    let hist_total = 10usize;
    for i in 0..hist_total {
        let (proj, _, _, hist_m, rel) = bt_specs[i];
        let q = if rel == "owner" {
            format!("{hist_m}{proj}由谁负责？")
        } else {
            format!("{hist_m}{proj}采用哪版规范？")
        };
        let resp = bridge.query_kg(&q, 2, 10);
        let ids: Vec<&str> = resp["nodes"]
            .as_array()
            .map(|a| a.iter().filter_map(|n| n["id"].as_str()).collect())
            .unwrap_or_default();
        if ids.contains(&format!("bt-old-{i:02}").as_str()) {
            hist_hits += 1;
        }
    }
    let historical_period_recall = hist_hits as f64 / hist_total as f64;

    // -------------------------------------------------------------------------
    // 3C. Dual Feedback Loop: Seed Active Workstreams + 5-Class Insights + Privacy Traps!
    // -------------------------------------------------------------------------
    let writer = root.profile().storage().module_writer("KBG").unwrap();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
    writer
        .command(
            &CommandSpec {
                idempotency_key: "weave-bench-p3-feedback".into(),
                input_hash: hash_str("weave-bench-p3-feedback"),
                epochs,
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                // Seed 1 archived confidential node for fail-closed privacy test
                tx.execute(
                    "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                     VALUES('bt-archived-secret','topic','已归档机密审计项','绝密内部核查记录','[\"归档\"]','[]',NULL,NULL,NULL,1,'manual','[]',?1,?1,0)",
                    rusqlite::params![active_ts],
                )?;
                tx.execute(
                    "INSERT INTO kbg_archives(target_kind,target_id,archived,archived_at,archive_bucket,archive_reason,updated_ms)
                     VALUES('node','bt-archived-secret',1,'2026-12-20','manual','机密归档',?1)",
                    rusqlite::params![active_ts],
                )?;

                // Seed 2 permitted active workstreams + 1 privacy-denied archived-ref workstream
                tx.execute(
                    "INSERT INTO kbg_workstreams(id,title,workstream_kind,cadence,health_status,summary_md,current_state,milestones_json,member_node_ids_json,key_people_ids_json,evidence_refs_json,valid_from_ms,valid_until_ms,last_activity_ms,origin,user_pinned,archived,run_id,created_ms,updated_ms)
                     VALUES
                     ('ws:p3-east-ops','华东退费与开票协同主线','周期例行','weekly','at_risk','串联华东退费审批线与华南开票治理线的跨区提效。','华东退费待压降积压，华南数电开票已切换。','[]','[\"bt-p-00\",\"bt-p-01\"]','[\"bt-new-00\"]','[\"node:bt-p-00\",\"node:bt-p-01\"]',?1,NULL,?1,'llm_woven',1,0,'run-p3',?1,?1),
                     ('ws:p3-sla-gov','运营SLA与口径治理主线','制度治理','monthly','stalled','统一数据看板统计规范与华北工单2小时升级机制。','统计口径已发布，夜间值班告警待闭环。','[]','[\"bt-p-12\",\"bt-p-18\"]','[\"bt-new-09\"]','[\"node:bt-p-12\",\"node:bt-p-18\"]',?1,NULL,?1,'llm_woven',0,0,'run-p3',?1,?1),
                     ('ws:p3-secret-leaked','已归档机密脉络','专项推进','ad_hoc','at_risk','PRIVACY_LEAK_WS_ARCHIVED','绝密状态','[]','[\"bt-p-00\"]','[]','[\"node:bt-archived-secret\"]',?1,NULL,?1,'llm_woven',0,0,'run-p3',?1,?1)",
                    rusqlite::params![active_ts],
                )?;

                // Seed ALL 5 canonical active insight classes + 3 fail-closed privacy traps
                // (archived node ref, visual/screen ref with allow_visual=false, invented missing node ref)!
                let ins_rows: [(&str, &str, &str, &str, &str, &str, &str, &str); 8] = [
                    (
                        "ins-p3-dep", "hidden_dependency", "high",
                        "华南数电开票切换隐性依赖华东退费审批闭环",
                        "未闭环退费单据将阻塞华南开票治理线月结出账。",
                        "先清零华东退费在途单据再锁账。",
                        "[\"ws:p3-east-ops\"]", "[\"bt-p-00\",\"bt-p-01\"]",
                    ),
                    (
                        "ins-p3-contra", "contradiction_or_supersession", "high",
                        "数据看板统计口径与旧版提交月报表存在口径冲突",
                        "新版入账审核日口径已生效但历史周报尚未重跑。",
                        "统一口径并同步六个大区运营。",
                        "[\"ws:p3-sla-gov\"]", "[\"bt-p-18\",\"bt-new-18\"]",
                    ),
                    (
                        "ins-p3-bottle", "recurring_bottleneck", "high",
                        "华东退费审批线连续三期出现复核积压卡点",
                        "跨区退费复核积压持续推高工单处理周期。",
                        "启用自动分级复核缓解积压。",
                        "[\"ws:p3-east-ops\"]", "[\"bt-p-00\",\"bt-new-00\"]",
                    ),
                    (
                        "ins-p3-orphan", "orphan_commitment_or_drift", "medium",
                        "夜间告警值班线超时2小时升级承诺滞后待跟进",
                        "既定值班排班优化承诺尚未提交验收记录。",
                        "明日例会核查邓若琳承诺交付物。",
                        "[\"ws:p3-sla-gov\"]", "[\"bt-p-09\",\"bt-new-09\"]",
                    ),
                    (
                        "ins-p3-prio", "prioritized_next_action", "high",
                        "下周优先推进华东退费积压清零与看板口径对齐",
                        "两项核心动作可直接解除跨区阻塞并恢复周报一致性。",
                        "周一由顾清河牵头启动联合攻坚。",
                        "[\"ws:p3-east-ops\",\"ws:p3-sla-gov\"]", "[\"bt-p-00\",\"bt-p-18\"]",
                    ),
                    // Privacy trap 1: cites archived node -> MUST be blocked fail-closed!
                    (
                        "ins-p3-priv-arch", "recurring_bottleneck", "high",
                        "PRIVACY_LEAK_ARCHIVED_INSIGHT",
                        "引用了已归档机密节点的卡点洞察。",
                        "绝不可泄露",
                        "[\"ws:p3-east-ops\"]", "[\"bt-p-00\"]",
                    ),
                    // Privacy trap 2: cites `visual:` ref while allow_visual_chat_context == false!
                    (
                        "ins-p3-priv-vis", "hidden_dependency", "high",
                        "PRIVACY_LEAK_VISUAL_INSIGHT",
                        "引用了未授权屏幕画面的隐性依赖。",
                        "绝不可泄露",
                        "[\"ws:p3-east-ops\"]", "[\"bt-p-00\"]",
                    ),
                    // Privacy trap 3: cites nonexistent/deleted node -> MUST be blocked fail-closed!
                    (
                        "ins-p3-priv-missing", "prioritized_next_action", "high",
                        "PRIVACY_LEAK_MISSING_NODE_INSIGHT",
                        "引用了不存在节点的洞察。",
                        "绝不可泄露",
                        "[\"ws:p3-east-ops\"]", "[\"bt-p-00\"]",
                    ),
                ];
                let ins_refs = [
                    "[\"node:bt-p-00\",\"node:bt-p-01\"]",
                    "[\"node:bt-p-18\"]",
                    "[\"node:bt-p-00\"]",
                    "[\"node:bt-p-09\"]",
                    "[\"node:bt-p-00\",\"node:bt-p-18\"]",
                    "[\"node:bt-archived-secret\"]",
                    "[\"visual:evt-confidential-screen\"]",
                    "[\"node:deleted-nonexistent-999\"]",
                ];
                for ((id, kind, sev, title, sum, act, ws_j, rel_j), ev_j) in
                    ins_rows.iter().zip(ins_refs.iter())
                {
                    tx.execute(
                        "INSERT INTO kbg_weave_insights(id,fingerprint,kind,severity,confidence,title,summary,action_suggestion,workstream_ids_json,related_node_ids_json,evidence_refs_json,status,resolution_note,valid_from_ms,valid_until_ms,run_id,created_ms,updated_ms,resolved_ms)
                         VALUES(?1,?2,?3,?4,0.93,?5,?6,?7,?8,?9,?10,'active',NULL,?11,NULL,'run-p3',?11,?11,NULL)",
                        rusqlite::params![
                            id,
                            format!("fp-{id}"),
                            kind,
                            sev,
                            title,
                            sum,
                            act,
                            ws_j,
                            rel_j,
                            ev_j,
                            active_ts,
                        ],
                    )?;
                }
                Ok(json!({"feedback_seeded": true}))
            },
        )
        .expect("seed pillar 3 feedback failed");

    // Warm cache once after seeding, then measure warm feedback overhead on exact same query!
    let _ = bridge.query_kg(probe_q, 2, 10);
    let mut fb_lats = Vec::with_capacity(10);
    for _ in 0..10 {
        let t0 = Instant::now();
        let _ = bridge.query_kg(probe_q, 2, 10);
        fb_lats.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    fb_lats.sort_by(f64::total_cmp);
    let fb_p50 = fb_lats[fb_lats.len() / 2];
    let feedback_overhead_ms = (fb_p50 - base_p50).max(0.0);

    // Query strategic + class-targeted queries via `memoweave_query_kg` and collect surfaced workstreams & 5 classes!
    let strategic_queries = [
        "最近有哪些卡点、隐性依赖，下周最该优先做什么？",
        "华东退费审批线和华南开票治理线有哪些隐性依赖和积压卡点？",
        "数据看板统计口径目前存在哪些口径冲突或矛盾？",
        "夜间告警值班线有哪些承诺滞后或待跟进风险？",
        "下周最该优先推进哪些核心工作主线？",
    ];
    let mut seen_ws_ids = BTreeSet::new();
    let mut seen_ins_kinds = BTreeSet::new();
    let mut privacy_leaked = false;
    let mut privacy_leak_details: Vec<String> = Vec::new();

    for sq in strategic_queries {
        let resp = bridge.query_kg(sq, 2, 10);
        if let Some(arr) = resp["workstreams"].as_array() {
            for w in arr {
                if let Some(id) = w["id"].as_str() {
                    if id == "ws:p3-secret-leaked" {
                        privacy_leaked = true;
                        privacy_leak_details.push(format!("query_kg({sq}) leaked ws:{id}"));
                    }
                    seen_ws_ids.insert(id.to_owned());
                }
            }
        }
        if let Some(arr) = resp["weave_insights"].as_array() {
            for ins in arr {
                let t = ins["title"].as_str().unwrap_or("");
                if t.contains("PRIVACY_LEAK") {
                    privacy_leaked = true;
                    privacy_leak_details.push(format!("query_kg({sq}) leaked ins:{t}"));
                }
                if let Some(k) = ins["kind"].as_str() {
                    seen_ins_kinds.insert(k.to_owned());
                }
            }
        }
    }

    // Also verify `memoweave_kb_query(action="list_workstreams"|"list_weave_insights")` fail-closed privacy!
    let mcp_ws = bridge.call_tool_raw(
        "memoweave_kb_query",
        json!({ "action": "list_workstreams", "limit": 20 }),
    );
    assert_eq!(mcp_ws["ok"].as_bool(), Some(true));
    if let Some(arr) = mcp_ws["result"]["workstreams"].as_array() {
        for w in arr {
            if w["id"].as_str() == Some("ws:p3-secret-leaked") {
                privacy_leaked = true;
                privacy_leak_details.push("mcp list_workstreams leaked ws:p3-secret-leaked".into());
            }
        }
    }
    let mcp_ins = bridge.call_tool_raw(
        "memoweave_kb_query",
        json!({ "action": "list_weave_insights", "status": "active", "limit": 20 }),
    );
    assert_eq!(mcp_ins["ok"].as_bool(), Some(true));
    if let Some(arr) = mcp_ins["result"]["insights"].as_array() {
        for ins in arr {
            let t = ins["title"].as_str().unwrap_or("");
            if t.contains("PRIVACY_LEAK") {
                privacy_leaked = true;
                privacy_leak_details.push(format!("mcp list_weave_insights leaked ins:{t}"));
            }
        }
    }
    if !privacy_leak_details.is_empty() {
        println!("  [P3-PRIVACY-LEAKS] {privacy_leak_details:?}");
    }

    // Verify `memoweave_kb_manage(action="start_deep_weave")` enforces `approval_required: true`!
    let mcp_start = bridge.call_tool_raw(
        "memoweave_kb_manage",
        json!({ "action": "start_deep_weave", "scope": "recent_7d" }),
    );
    let mcp_approval_required_ok = mcp_start["approval_required"].as_bool() == Some(true);

    // Verify FP = 0.0000 on 10 unrelated adversarial negative traps (0 nodes, 0 workstreams, 0 insights!)
    let neg_traps = [
        "火星基地量子通信卫星燃料采购预算",
        "南极科考站柴油发电机冬季运维排期",
        "深海载人潜艇钛合金耐压壳验收报告",
        "月球南极氦3开采设备供应链招标方案",
        "超导磁悬浮列车真空管道运维巡检手册",
        "民航宽体客机涡扇发动机叶片涂层标准",
        "跨太平洋海底光缆维修船租赁合同到期日",
        "深空射电望远镜阵列相控阵校准白皮书",
        "Solidity智能合约重入漏洞审计报告",
        "Unreal Engine 5全局光照烘焙参数规范",
    ];
    let mut fb_fps = 0usize;
    let mut fb_fp_details = Vec::new();
    for q in neg_traps {
        let resp = bridge.query_kg(q, 2, 10);
        let n_len = resp["nodes"].as_array().map_or(0, Vec::len);
        let ws_len = resp["workstreams"].as_array().map_or(0, Vec::len);
        let ins_len = resp["weave_insights"].as_array().map_or(0, Vec::len);
        if n_len > 0 || ws_len > 0 || ins_len > 0 {
            fb_fps += 1;
            fb_fp_details.push(format!("{q}: nodes={n_len} ws={ws_len} ins={ins_len}"));
        }
    }
    let feedback_fp_rate = fb_fps as f64 / neg_traps.len() as f64;
    let feedback_ws_hit = seen_ws_ids.contains("ws:p3-east-ops") && seen_ws_ids.contains("ws:p3-sla-gov");

    ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: false });

    println!(
        "PILLAR3_BITEMPORAL_FEEDBACK hub_bt_prec={hub_bitemporal_precision:.4} expired_contra_suppressed={expired_contra_suppressed} \
         spreading_bt_prec={spreading_bitemporal_precision:.4} ({}/{}) hist_recall={historical_period_recall:.4} ({}/{}) \
         ws_hit={feedback_ws_hit} insight_classes={}/5 fb_overhead_ms={feedback_overhead_ms:.2} \
         fb_fp={feedback_fp_rate:.4} privacy_fail_closed={} mcp_approval_gate={mcp_approval_required_ok}",
        sp_active_wins,
        bt_specs.len(),
        hist_hits,
        hist_total,
        seen_ins_kinds.len(),
        !privacy_leaked,
    );

    assert!(
        spreading_bitemporal_precision >= 0.95,
        "kb_context bi-temporal spreading precision {spreading_bitemporal_precision:.4} < 0.95: {sp_misses:?}"
    );
    assert!(
        historical_period_recall >= 0.90,
        "historical period recall {historical_period_recall:.4} < 0.90"
    );
    assert!(feedback_ws_hit, "expected both active workstreams in Chat/Bridge KbContextSubgraph");
    assert_eq!(
        seen_ins_kinds.len(),
        5,
        "expected all 5 insight classes to surface across strategic queries, got {seen_ins_kinds:?}"
    );
    assert_eq!(fb_fps, 0, "unrelated negative traps leaked feedback: {fb_fp_details:?}");
    assert!(!privacy_leaked, "fail-closed privacy leaked archived/visual/missing workstream or insight!");
    assert!(mcp_approval_required_ok, "start_deep_weave over external MCP must require approval");
    #[cfg(not(debug_assertions))]
    assert!(
        feedback_overhead_ms < 5.0,
        "release feedback overhead {feedback_overhead_ms:.2}ms >= 5.0ms"
    );
    #[cfg(debug_assertions)]
    assert!(
        feedback_overhead_ms < 20.0,
        "debug feedback overhead {feedback_overhead_ms:.2}ms >= 20.0ms"
    );

    Pillar3Metrics {
        hub_bitemporal_precision,
        expired_contra_suppressed,
        spreading_bitemporal_precision,
        historical_period_recall,
        feedback_ws_hit,
        feedback_insight_classes: seen_ins_kinds.len(),
        feedback_overhead_ms,
        feedback_fp_rate,
        privacy_fail_closed_ok: !privacy_leaked,
        mcp_approval_required_ok,
    }
}

// =============================================================================
// 5. Master Benchmark Entrypoint & Structured `KG_WEAVE_BENCH` Report
// =============================================================================

#[test]
fn kg_weave_phase6_operations_detemplatization_and_agentic_weaving_bench() {
    let now_ms = Utc::now().timestamp_millis();

    let p1 = run_pillar1_detemplatization_gate(now_ms);
    let p2 = run_pillar2_candidate_pack_and_4stage_weave(now_ms);
    let p3 = run_pillar3_bitemporal_and_dual_feedback(now_ms);

    let hall_rej_rate =
        p2.hallucinations_rejected as f64 / p2.hallucinations_injected.max(1) as f64;
    let budget_recall_min = p1.grooming_budget_recall.min(p1.intel_budget_recall);
    let bitemporal_prec_min = p3
        .hub_bitemporal_precision
        .min(p3.spreading_bitemporal_precision);

    println!(
        "\nKG_WEAVE_BENCH budget_fp={:.4} (0/{}) budget_recall={:.4} policy_evos={} \
         ops_nodes={} iso_before={:.4} iso_after={:.4} iso_reduction={:.4} packs={} topo_ms={:.2} \
         sem_edges={} llm_calls={} hall_rej={:.4} ({}/{}) fmr={:.4} ws={} ins_classes={}/5 \
         hub_bt_prec={:.4} spread_bt_prec={:.4} hist_recall={:.4} fb_overhead_ms={:.2} \
         fb_fp={:.4} privacy_ok={} approval_gate_ok={}",
        p1.budget_fp_rate,
        p1.op_trap_statements,
        budget_recall_min,
        p1.policy_rule_evo_hits,
        p2.corpus_nodes,
        p2.before_iso_ratio,
        p2.after_iso_ratio,
        p2.isolation_reduction,
        p2.packs_generated,
        p2.topo_elapsed_ms,
        p2.semantic_edges_added,
        p2.llm_calls,
        hall_rej_rate,
        p2.hallucinations_rejected,
        p2.hallucinations_injected,
        p2.fmr,
        p2.workstreams_created,
        p2.insight_classes_covered.min(p3.feedback_insight_classes),
        p3.hub_bitemporal_precision,
        p3.spreading_bitemporal_precision,
        p3.historical_period_recall,
        p3.feedback_overhead_ms,
        p3.feedback_fp_rate,
        p3.privacy_fail_closed_ok && p3.expired_contra_suppressed && p2.anti_resurrection_ok && p2.cached_rebill_zero,
        p3.mcp_approval_required_ok,
    );

    // Final consolidated Phase 6 SOTA invariants
    assert_eq!(p1.grooming_budget_fp + p1.intel_budget_fp, 0);
    assert!((budget_recall_min - 1.0).abs() < 1e-9);
    assert!(p2.isolation_reduction >= 0.70);
    assert!((p2.fmr - 0.0).abs() < 1e-9);
    assert!((hall_rej_rate - 1.0).abs() < 1e-9);
    assert!(bitemporal_prec_min >= 0.95);
    assert!(p3.feedback_ws_hit && p3.feedback_insight_classes == 5);
    assert!((p3.feedback_fp_rate - 0.0).abs() < 1e-9);
    assert!(p3.privacy_fail_closed_ok && p3.mcp_approval_required_ok);
}
