#![cfg(windows)]
//! Large-Scale Out-of-Distribution (OOD) 1-Year Office Second Brain Recall & 5-Way Ablation Lab.
//!
//! Strictly zero-leakage (100% fresh entities/people/projects/acronyms distinct from EVAL50 &
//! EVAL-Hard), isolated temporary profile (never touches live user data), and zero production
//! modifications: exercises the exact production `query_kb_context_scoped` retrieval pipeline via
//! the real `LocalMcpManager` loopback bridge (`POST /v1/tools/call` -> `memoweave_query_kg`,
//! untruncated full `KbContextSubgraph` JSON) alongside direct SQLite `FTS-Only` and `Dense-Only`
//! ablations on the exact same 1,600+ node / 3,800+ edge / 660+ cross-modal corpus.

use chrono::{DateTime, Datelike, TimeZone};
use chrono_tz::Asia::Shanghai;
use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};
use memoweave_domain::RunId;
use memoweave_storage::{CommandSpec, rusqlite};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
const MIN_MS: i64 = 60_000;

// =============================================================================
// 1. Minimal Isolated Profile & Loopback Bridge Client Helpers
// =============================================================================

fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .expect("DesktopRoot action failed")
}

fn enable_memory(root: &DesktopRoot) {
    let DesktopView::MemorySettings { settings } = ask(root, DesktopAction::GetMemorySettings {})
    else {
        panic!("expected MemorySettings");
    };
    ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    );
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

    fn query_kg(&self, query: &str, hops: usize, limit: usize) -> Value {
        let body = serde_json::to_vec(&json!({
            "name": "memoweave_query_kg",
            "arguments": {
                "query": query,
                "hops": hops,
                "limit": limit,
            }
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
        let parsed: Value = serde_json::from_slice(body_bytes)
            .unwrap_or_else(|e| panic!("invalid JSON from bridge: {e}"));
        assert_eq!(
            parsed["ok"].as_bool(),
            Some(true),
            "bridge returned error for query '{query}': {parsed}"
        );
        parsed["result"].clone()
    }
}

fn shanghai_parts(ts_ms: i64) -> (i32, u32, u32, String, String) {
    let dt = DateTime::from_timestamp_millis(ts_ms)
        .unwrap()
        .with_timezone(&Shanghai);
    (
        dt.year(),
        dt.month(),
        dt.day(),
        dt.format("%Y-%m-%d").to_string(),
        dt.format("%H:%M").to_string(),
    )
}

fn det_uuid(seed: u128) -> String {
    let bytes = (0xA1B2_C3D4_0000_4000_8000_0000_0000_0000u128 | (seed & 0x0FFF_FFFF_FFFF)).to_be_bytes();
    uuid::Uuid::from_bytes(bytes).to_string()
}

// =============================================================================
// 2. Read-Only FTS-Only & Dense-Only Baseline Scorers (Mirrors kb_index.rs)
// =============================================================================

const HASH_VEC_DIMS: usize = 128;

const ABLATION_SYNONYM_GROUPS: &[&[&str]] = &[
    &["容灾", "灾备", "冷备", "热备", "双活", "多活", "备集群", "异地容灾", "failover", "disaster"],
    &["停机", "中断", "割接", "切换窗口", "维护窗口", "停服", "downtime", "cutover"],
    &["回滚", "回退", "降级", "降级演练", "回滚演练", "rollback", "fallback"],
    &["预算", "经费", "费用", "成本", "报价", "开支", "budget", "cost"],
    &["负责人", "owner", "主导", "牵头", "主责", "责任人", "lead"],
    &["到期", "续签", "有效期", "截止", "过期", "deadline", "expiry", "renewal"],
    &["架构", "方案", "设计", "蓝图", "选型", "architecture", "design", "proposal"],
    &["迁移", "切换", "升级", "改造", "搬迁", "migration", "upgrade"],
    &["审批", "批准", "核准", "签批", "立项", "过会", "approval", "signoff"],
    &["客户", "供应商", "对接人", "甲方", "乙方", "合作方", "vendor", "client", "partner"],
    &["告警", "监控", "巡检", "故障", "排障", "alert", "incident", "monitoring"],
    &["合规", "审计", "风控", "安全", "权限", "compliance", "audit", "security"],
    &["排期", "里程碑", "进度", "上线", "发布", "milestone", "release", "schedule"],
    &["合同", "协议", "采购", "招投标", "contract", "agreement", "procurement"],
    &["复盘", "总结", "回顾", "反思", "postmortem", "retrospective"],
    &["容器", "容器编排", "集群编排", "k8s", "kubernetes", "docker", "helm"],
    &["大模型", "语言模型", "检索增强", "向量检索", "嵌入模型", "llm", "rag", "embedding", "vector"],
    &["接口", "契约", "网关", "微服务", "api", "openapi", "rest", "grpc", "endpoint", "gateway"],
    &["数据库", "存储", "缓存", "分片", "db", "database", "sql", "mysql", "postgres", "postgresql", "redis", "cache"],
    &["性能", "延迟", "延时", "压测", "吞吐", "抖动", "耗时", "latency", "p99", "mttr", "qps", "tps", "throughput", "benchmark"],
    &["会议", "例会", "周会", "评审会", "对齐会", "同步会", "纪要", "meeting", "review", "standup", "minutes"],
    &["待办", "行动项", "跟进项", "承诺", "交付物", "todo", "action", "followup", "commitment", "deliverable"],
    &["单点登录", "身份认证", "鉴权", "权限管控", "sso", "rbac", "oauth", "mtls", "jwt"],
    &["灰度", "切流", "回归测试", "联调", "canary", "rollout", "regression", "verification"],
    &["语音", "录音", "转写", "听写", "transcript", "audio", "voice", "recording"],
    &["屏幕", "截图", "录屏", "看板", "screen", "screenshot", "ocr", "dashboard"],
];

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2fa1f)
}

fn is_stop(tok: &str) -> bool {
    matches!(
        tok,
        "请问" | "一下" | "什么" | "哪些" | "哪个" | "哪位" | "哪里" | "多少" | "多久" | "怎么"
            | "如何" | "为何" | "是否" | "有没有" | "有关" | "关于" | "目前" | "当前" | "现在"
            | "最近" | "已经" | "可以" | "能够" | "需要" | "通过" | "完成" | "进行" | "提供"
            | "使用" | "采用" | "没有" | "不是" | "还是" | "或者" | "以及" | "之间" | "相关"
            | "情况" | "问题" | "内容" | "信息" | "目标" | "方式" | "关系" | "节点" | "记录"
            | "资料" | "超过" | "我们" | "你们" | "他们" | "这个" | "那个" | "什么样" | "是谁"
            | "the" | "and" | "for" | "with" | "from" | "that" | "this" | "what" | "who"
            | "when" | "where" | "how" | "why" | "are" | "was" | "were" | "does" | "did"
    )
}

fn ab_extract_terms(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut bigrams = BTreeSet::new();
    let mut ascii = BTreeSet::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if is_han(chars[i]) {
            let start = i;
            while i < chars.len() && is_han(chars[i]) {
                i += 1;
            }
            let mut seg = String::new();
            for &ch in &chars[start..i] {
                if matches!(
                    ch,
                    '的' | '了' | '在' | '是' | '有' | '由' | '谁' | '吗' | '呢' | '啊' | '吧'
                        | '和' | '与' | '或' | '及' | '等' | '把' | '被' | '将' | '给' | '向'
                        | '从' | '为' | '以' | '于' | '之' | '不' | '中'
                ) {
                    seg.push(' ');
                } else {
                    seg.push(ch);
                }
            }
            for part in seg.split_whitespace() {
                let pc: Vec<char> = part.chars().collect();
                if pc.len() >= 2 && !is_stop(part) {
                    for w in pc.windows(2) {
                        let bg: String = w.iter().collect();
                        if !is_stop(&bg) {
                            bigrams.insert(bg);
                        }
                    }
                }
            }
        } else if chars[i].is_ascii_alphanumeric() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || matches!(chars[i], '-' | '_' | '.' | '+' | '#'))
            {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let lc = raw.to_ascii_lowercase();
            let w = lc.trim_matches(['-', '_', '.']);
            if w.len() >= 2 && !is_stop(w) {
                ascii.insert(w.to_owned());
                for part in w.split(['-', '_', '.', '+', '#']) {
                    if part.len() >= 2 && !is_stop(part) {
                        ascii.insert(part.to_owned());
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    (bigrams, ascii)
}

fn ab_fts_encode(tok: &str) -> String {
    if tok.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        format!("a_{}", tok.to_ascii_lowercase())
    } else {
        let mut s = String::with_capacity(1 + tok.len() * 2);
        s.push('h');
        for b in tok.as_bytes() {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }
}

fn ab_match_syns(lc: &str) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for (idx, group) in ABLATION_SYNONYM_GROUPS.iter().enumerate() {
        if group.iter().any(|&t| lc.contains(t)) {
            out.insert(idx);
        }
    }
    out
}

fn ab_build_fts_expr(query: &str) -> String {
    let lc = query.trim().to_lowercase();
    let (bgs, asc) = ab_extract_terms(&lc);
    let syns = ab_match_syns(&lc);
    let mut toks = BTreeSet::new();
    for bg in &bgs {
        toks.insert(ab_fts_encode(bg));
    }
    for w in &asc {
        toks.insert(ab_fts_encode(w));
    }
    for g in &syns {
        toks.insert(format!("s_{g}"));
    }
    toks.into_iter().take(48).collect::<Vec<_>>().join(" OR ")
}

fn ab_fnv64(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64 ^ seed;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn ab_add_feat(vec: &mut [f32; HASH_VEC_DIMS], key: &str, weight: f32) {
    let b = key.as_bytes();
    let h1 = ab_fnv64(0x9e3779b97f4a7c15, b);
    let h2 = ab_fnv64(0xbf58476d1ce4e5b9, b);
    let idx = (h1 as usize) % HASH_VEC_DIMS;
    let sign = if (h2 & 1) == 0 { 1.0f32 } else { -1.0f32 };
    vec[idx] += sign * weight;
}

fn ab_query_vec(query: &str) -> [f32; HASH_VEC_DIMS] {
    let mut vec = [0.0f32; HASH_VEC_DIMS];
    let lc = query.trim().to_lowercase();
    let (bgs, asc) = ab_extract_terms(&lc);
    for bg in &bgs {
        ab_add_feat(&mut vec, bg, 1.4 * 1.5);
    }
    for w in &asc {
        ab_add_feat(&mut vec, w, 1.6 * 1.5);
    }
    for g in ab_match_syns(&lc) {
        ab_add_feat(&mut vec, &format!("syn:{g}"), 1.4 * 1.5);
    }
    let mut seen_ch = BTreeSet::new();
    for ch in lc.chars().filter(|&c| is_han(c)) {
        if seen_ch.insert(ch) {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            ab_add_feat(&mut vec, s, 0.22 * 1.5);
        }
    }
    let norm = vec.iter().map(|&x| x * x).sum::<f32>().sqrt();
    if norm > 1e-6 {
        for x in &mut vec {
            *x /= norm;
        }
    }
    vec
}

// =============================================================================
// 3. Corpus Data Structures & Deterministic 1-Year Office Second Brain Builder
// =============================================================================

struct SeedNode {
    id: String,
    kind: String,
    title: String,
    summary: String,
    tags: Vec<String>,
    aliases: Vec<String>,
    project_id: Option<String>,
    role: Option<String>,
    identity: Option<String>,
    origin: String,
    updated_ms: i64,
    archived: bool,
}

struct SeedEdge {
    id: String,
    from_id: String,
    to_id: String,
    relation: String,
    relation_label: String,
    updated_ms: i64,
}

struct SeedTimeline {
    id: String,
    entry_type: String,
    source_type: String,
    title: String,
    body: String,
    occurred_ms: i64,
    tags: Vec<String>,
    project_id: Option<String>,
    person_ids: Vec<String>,
    todo_status: Option<String>,
    source_label: String,
}

struct SeedVisual {
    event_id: String,
    window_label: String,
    visual_summary: String,
    updated_ms: i64,
}

struct SeedBookmark {
    id: String,
    timeline_entry_id: String,
    offset_ms: i64,
    label: String,
    category: String,
    note: String,
    created_at: i64,
}

struct CorpusData {
    nodes: Vec<SeedNode>,
    edges: Vec<SeedEdge>,
    timelines: Vec<SeedTimeline>,
    visuals: Vec<SeedVisual>,
    bookmarks: Vec<SeedBookmark>,
    // Anchored calendar metadata for dynamic OOD period queries
    hist_m1: (i32, u32),
    hist_m2: (i32, u32),
    hist_m3: (i32, u32),
    prev_year: i32,
}

fn mk_seed_node(
    id: &str,
    kind: &str,
    title: &str,
    summary: &str,
    updated_ms: i64,
) -> SeedNode {
    SeedNode {
        id: id.into(),
        kind: kind.into(),
        title: title.into(),
        summary: summary.into(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        origin: "manual".into(),
        updated_ms,
        archived: false,
    }
}

fn mk_seed_edge(
    id: &str,
    from_id: &str,
    to_id: &str,
    relation: &str,
    relation_label: &str,
    updated_ms: i64,
) -> SeedEdge {
    SeedEdge {
        id: id.into(),
        from_id: from_id.into(),
        to_id: to_id.into(),
        relation: relation.into(),
        relation_label: relation_label.into(),
        updated_ms,
    }
}

/// Builds a realistic 16,500–19,500 char multi-section engineering RFC / contract with two distant
/// unique facts buried at ~char 4,800 (Needle A) and ~char 14,500 (Needle B) amidst varied office prose.
fn build_17k_long_spec(
    doc_code: &str,
    title: &str,
    needle_a: &str,
    needle_b: &str,
    seed: usize,
) -> String {
    let topics = [
        "跨机房网络链路例行巡检状态与路由收敛观测记录",
        "每周例行变更窗口排班表与值班轮转交接检查清单",
        "内网协作看板字段归档规范与周报格式统一指引",
        "办公区测试设备资产盘点台账与外设借用登记流水",
        "研发测试环境镜像清理策略与常规日志轮转周期说明",
        "历史版本灰度回放样本索引及归档目录校验摘要",
    ];
    let mut out = String::with_capacity(20_000);
    out.push_str(&format!(
        "【技术规格与交付白皮书 · {doc_code}】{title}。\n\
         本文档涵盖系统背景、目录总览、常规运维交接模板及多部门协同须知，仅供内部项目组评审参考。\n"
    ));
    // ~4,800 chars of varied pre-filler prose before Needle A
    for i in 0..85 {
        let t = topics[(i + seed) % topics.len()];
        out.push_str(&format!(
            "第{}节·常规备忘（{}）：{t}，常规例会同步编号 REG-{seed:02}-{i:03}，无新增架构或资金变更事项。\n",
            (i % 12) + 1,
            doc_code
        ));
    }
    out.push_str(&format!("\n【核心性能与架构条款】{needle_a}\n\n"));
    // ~9,500 chars of varied mid-filler prose between Needle A and Needle B
    for i in 85..255 {
        let t = topics[(i * 3 + seed) % topics.len()];
        out.push_str(&format!(
            "附录段-{i:03}（{doc_code}）：{t}，按季度归档模板留存，例行巡检复核序号 CHK-{seed:02}-{i:03}。\n"
        ));
    }
    out.push_str(&format!("\n【终审商务与验收决议】{needle_b}\n\n"));
    // ~2,500 chars of tail filler prose
    for i in 255..300 {
        let t = topics[(i * 5 + seed) % topics.len()];
        out.push_str(&format!(
            "归档尾注-{i:03}（{doc_code}）：{t}，纸质签收索引编号 ARC-{seed:02}-{i:03}，按档案制度保存。\n"
        ));
    }
    let ch_len = out.chars().count();
    assert!(
        (15_000..=22_000).contains(&ch_len),
        "long spec {doc_code} length {ch_len} out of 15k..22k range"
    );
    out
}

fn build_one_year_office_corpus(now_ms: i64) -> CorpusData {
    let mut nodes: Vec<SeedNode> = Vec::with_capacity(1700);
    let mut edges: Vec<SeedEdge> = Vec::with_capacity(4000);
    let mut timelines: Vec<SeedTimeline> = Vec::with_capacity(500);
    let mut visuals: Vec<SeedVisual> = Vec::with_capacity(140);
    let mut bookmarks: Vec<SeedBookmark> = Vec::with_capacity(100);

    let (cur_year, _, _, _, _) = shanghai_parts(now_ms);
    let prev_year = cur_year - 1;
    let hist_m1_ts = now_ms - 110 * DAY_MS;
    let hist_m2_ts = now_ms - 200 * DAY_MS;
    let hist_m3_ts = now_ms - 290 * DAY_MS;
    let (y1, m1, _, _, _) = shanghai_parts(hist_m1_ts);
    let (y2, m2, _, _, _) = shanghai_parts(hist_m2_ts);
    let (y3, m3, _, _, _) = shanghai_parts(hist_m3_ts);

    let mut edge_seq = 0usize;
    let mut next_eid = |prefix: &str| {
        edge_seq += 1;
        format!("{prefix}-{edge_seq:05}")
    };

    // =========================================================================
    // A. 20 Flagship Projects + 20 Owners + 20 Infra Topics (10 recent + 10 older!)
    // =========================================================================
    struct FlagshipSpec {
        p_id: &'static str,
        p_title: &'static str,
        p_aliases: &'static [&'static str],
        p_summary: &'static str,
        o_id: &'static str,
        o_title: &'static str,
        o_aliases: &'static [&'static str],
        o_summary: &'static str,
        i_id: &'static str,
        i_title: &'static str,
        i_summary: &'static str,
        days_ago: i64,
    }

    let flagships: Vec<FlagshipSpec> = vec![
        FlagshipSpec {
            p_id: "p-00",
            p_title: "沧澜跨境清算引擎 (Meridian)",
            p_aliases: &["Meridian", "沧澜清算"],
            p_summary: "核心模块 ClearingLedger 实现多币种实时清算，日均结算峰值 420万笔，核定年度经费 380万元，对接新加坡清算银行，维护停机窗口上限 8分钟。",
            o_id: "per-00",
            o_title: "陆景川 (Marcus Lu)",
            o_aliases: &["Marcus Lu", "陆总架构"],
            o_summary: "沧澜跨境清算引擎主责架构师，主导 ClearingLedger 双活切换演练与海外清算银行接口联调。",
            i_id: "inf-00",
            i_title: "钱塘金融专线",
            i_summary: "杭州至新加坡低抖动跨境加密物理专线，端到端 RTT 稳定在 58ms，支持双路由自动切换。",
            days_ago: 2,
        },
        FlagshipSpec {
            p_id: "p-01",
            p_title: "扶桑实时推荐中台 (Kestrel)",
            p_aliases: &["Kestrel", "扶桑推荐"],
            p_summary: "核心服务 StreamAggregator 结合 HNSW 近似最近邻索引和 vLLM 重排，在线推理 P99 延迟 28ms，年度算力预算 295万元，支持每秒 14万次召回请求。",
            o_id: "per-01",
            o_title: "谢清岚 (Clara Xie)",
            o_aliases: &["Clara Xie"],
            o_summary: "扶桑实时推荐中台负责人，负责 HNSW 索引冷热分层、A/B 流量实验和算法压测签字。",
            i_id: "inf-01",
            i_title: "松江特征向量集群",
            i_summary: "64节点 NVMe 内存增强型向量检索集群，承载 12亿商品特征向量实时更新。",
            days_ago: 3,
        },
        FlagshipSpec {
            p_id: "p-02",
            p_title: "紫微工业物联网底座 (Valence)",
            p_aliases: &["Valence", "紫微物联"],
            p_summary: "采用 telemetry_ingest_svc 与 edge-sync-daemon 采集厂区传感器遥测流，QUIC 弱网重传丢包率低于 0.02%，签约供应商为恒岳传感科技，维保有效期至 2027-06-30。",
            o_id: "per-02",
            o_title: "唐逸飞 (Evan Tang)",
            o_aliases: &["Evan Tang"],
            o_summary: "紫微工业物联网底座牵头人，统筹 edge-sync-daemon 固件灰度与恒岳传感科技商务验收。",
            i_id: "inf-02",
            i_title: "太湖边缘网关群",
            i_summary: "覆盖华东18座智能工厂的工业级边缘网关集群，单网关并发接入 8000台 PLC 设备。",
            days_ago: 4,
        },
        FlagshipSpec {
            p_id: "p-03",
            p_title: "青冥零信任身份中枢 (AegisIAM)",
            p_aliases: &["AegisIAM", "青冥身份"],
            p_summary: "核心组件 token-broker 统一接入 OIDC、SAML 2.0 与细粒度 RBAC 策略，单点登录鉴权耗时低于 11ms，年审合规等级为等保三级，总预算 175万元。",
            o_id: "per-03",
            o_title: "宋婉清 (Grace Song)",
            o_aliases: &["Grace Song"],
            o_summary: "青冥零信任身份中枢负责人，主责 OIDC/SAML 联邦认证及密钥轮换合规审计。",
            i_id: "inf-03",
            i_title: "华山国密硬件集群",
            i_summary: "支持 SM2/SM4 硬件加解密的 HSM 密钥托管集群，部署于双活机房。",
            days_ago: 5,
        },
        FlagshipSpec {
            p_id: "p-04",
            p_title: "云汐智能履约调度 (Boreal)",
            p_aliases: &["Boreal", "云汐履约"],
            p_summary: "波次合单引擎采用 WASM 沙箱动态加载路径规划规则，大促分拣履约时效压缩至 2.4小时，合作物流承运商为顺捷快运，年度调优预算 210万元。",
            o_id: "per-04",
            o_title: "叶知秋 (Owen Ye)",
            o_aliases: &["Owen Ye"],
            o_summary: "云汐智能履约调度系统负责人，主导大促波次算法压测及顺捷快运接口对接。",
            i_id: "inf-04",
            i_title: "嘉兴分拨算力节点",
            i_summary: "华东仓配枢纽本地求解器算力节点，支持断网自治履约调度。",
            days_ago: 6,
        },
        FlagshipSpec {
            p_id: "p-05",
            p_title: "太阿多云成本治理 (Cobalt)",
            p_aliases: &["Cobalt", "太阿成本"],
            p_summary: "依托 quota_enforcer 与 BillingHook 监控跨云资源利用率，将闲置计算实例浪费率从 31% 降至 9%，年度节省云开支 460万元。",
            o_id: "per-05",
            o_title: "许嘉禾 (Hannah Xu)",
            o_aliases: &["Hannah Xu"],
            o_summary: "太阿多云成本治理专项主责人，负责 FinOps 预算告警策略与云厂商预留实例谈判。",
            i_id: "inf-05",
            i_title: "账单明细数仓",
            i_summary: "按小时粒度汇聚三家公有云原始账单的列式分析仓库，支持部门级成本分摊。",
            days_ago: 9,
        },
        FlagshipSpec {
            p_id: "p-06",
            p_title: "白泽智能客服工作台 (Solstice)",
            p_aliases: &["Solstice", "白泽客服"],
            p_summary: "集成多轮工单摘要与 GraphQL 统一业务视图，VIP 客户工单首响 SLA 控制在 90秒以内，知识库检索命中率达到 94.5%。",
            o_id: "per-06",
            o_title: "傅明远 (Victor Fu)",
            o_aliases: &["Victor Fu"],
            o_summary: "白泽智能客服工作台研发负责人，推进坐席辅助提示与工单流转自动化。",
            i_id: "inf-06",
            i_title: "坐席意图推理节点",
            i_summary: "本地量化部署的小参数意图识别与槽位抽取推理集群。",
            days_ago: 12,
        },
        FlagshipSpec {
            p_id: "p-07",
            p_title: "玄穹实时风控决策树 (Vanguard)",
            p_aliases: &["Vanguard", "玄穹风控"],
            p_summary: "风控核心服务 risk-scorer-v3 基于 Flink 实时计算交易特征窗口，欺诈拦截召回率 97.2%，误杀率低于 0.08%，单笔评分耗时 16ms。",
            o_id: "per-07",
            o_title: "程思瑶 (Chloe Cheng)",
            o_aliases: &["Chloe Cheng"],
            o_summary: "玄穹实时风控决策树主责人，管理 Flink 规则热发布和黑产攻防演练。",
            i_id: "inf-07",
            i_title: "低延时规则执行引擎",
            i_summary: "基于内存规则字节码编译的毫秒级实时决策执行集群。",
            days_ago: 15,
        },
        FlagshipSpec {
            p_id: "p-08",
            p_title: "灵犀文档协同引擎 (Zephyr)",
            p_aliases: &["Zephyr", "灵犀协同"],
            p_summary: "支持 500人同时在线编辑表格与文档，离线冲突自动合并，前端核心采用 Rust 编译 WASM CRDT 内核，同步抖动低于 35ms。",
            o_id: "per-08",
            o_title: "邓启航 (Derek Deng)",
            o_aliases: &["Derek Deng"],
            o_summary: "灵犀文档协同引擎架构师，主攻 WASM CRDT 内存压缩与断网重连一致性。",
            i_id: "inf-08",
            i_title: "CRDT状态同步集群",
            i_summary: "基于 WebSocket 长连接分片的有状态协同广播集群。",
            days_ago: 19,
        },
        FlagshipSpec {
            p_id: "p-09",
            p_title: "瀚海全球库存账本 (Helios)",
            p_aliases: &["Helios", "瀚海库存"],
            p_summary: "核心对账组件 InvoiceReconciler 保障全球 14个海外仓的库存强一致扣减，超卖率为零，支持每分钟 32万次库存预占。",
            o_id: "per-09",
            o_title: "韩书瑶 (Nora Han)",
            o_aliases: &["Nora Han"],
            o_summary: "瀚海全球库存账本负责人，统筹跨境仓日终盘点对账和分布式事务优化。",
            i_id: "inf-09",
            i_title: "多区强一致事务库",
            i_summary: "采用 Raft 多副本协议的跨区域金融级分布式关系型数据库集群。",
            days_ago: 23,
        },
        // --- Projects 10..19: OLDER active operational projects (75..255 days ago, rank > 450!) ---
        FlagshipSpec {
            p_id: "p-10",
            p_title: "凌波低延迟音视频网关 (RippleRTC)",
            p_aliases: &["RippleRTC", "凌波音视频"],
            p_summary: "自研 WebRTC 级联媒体转发引擎，支持 1080p60 屏幕共享与弱网 30% 抗丢包，端到端媒体延迟低于 140ms，采用 C++20 与 SIMD 编解码加速。",
            o_id: "per-10",
            o_title: "曹振宇 (Lucas Cao)",
            o_aliases: &["Lucas Cao"],
            o_summary: "凌波低延迟音视频网关主责工程师，负责 WebRTC 拥塞控制和回声消除算法。",
            i_id: "inf-10",
            i_title: "WebRTC媒体转发集群",
            i_summary: "分布于 24个边缘机房的 SFU 实时音视频媒体转发集群。",
            days_ago: 78,
        },
        FlagshipSpec {
            p_id: "p-11",
            p_title: "墨轩合同智能审校 (QuillCheck)",
            p_aliases: &["QuillCheck", "墨轩审校"],
            p_summary: "自动比对采购框架协议与法务红线条款，风险条款召回率 96.4%，平均审阅耗时从 4小时缩短至 18分钟，法务合作律所为锦澄律师事务所。",
            o_id: "per-11",
            o_title: "彭若琳 (Iris Peng)",
            o_aliases: &["Iris Peng"],
            o_summary: "墨轩合同智能审校项目负责人，协调法务合规条款标注及锦澄律所复核流程。",
            i_id: "inf-11",
            i_title: "法务条款知识图谱",
            i_summary: "结构化沉淀 1.8万条历史违约责任与知识产权条款的合规规则库。",
            days_ago: 96,
        },
        FlagshipSpec {
            p_id: "p-12",
            p_title: "瑶光研发效能度量 (LumenOps)",
            p_aliases: &["LumenOps", "瑶光效能"],
            p_summary: "统一采集 Git 合并耗时、CI 构建成功率与线上变更故障率 DORA 四大指标，将平均发布前置时间缩短 42%。",
            o_id: "per-12",
            o_title: "蒋承泽 (Nathan Jiang)",
            o_aliases: &["Nathan Jiang"],
            o_summary: "瑶光研发效能度量平台负责人，推动流水线缓存优化与代码评审自动化。",
            i_id: "inf-12",
            i_title: "CI流水线指标库",
            i_summary: "记录全公司 600个代码仓构建与部署事件的时序度量库。",
            days_ago: 118,
        },
        FlagshipSpec {
            p_id: "p-13",
            p_title: "惊蛰自动化压测平台 (SurgeLab)",
            p_aliases: &["SurgeLab", "惊蛰压测"],
            p_summary: "生产全链路影子流量回放平台，支持一键注入 200万 QPS 仿真大促流量，压测演练核准预算 145万元。",
            o_id: "per-13",
            o_title: "魏安澜 (Sophia Wei)",
            o_aliases: &["Sophia Wei"],
            o_summary: "惊蛰自动化压测平台主责人，主导双十一全链路稳定性混沌工程演练。",
            i_id: "inf-13",
            i_title: "百万并发施压集群",
            i_summary: "弹性扩缩容的分布式流量发压与瓶颈火焰图采集集群。",
            days_ago: 138,
        },
        FlagshipSpec {
            p_id: "p-14",
            p_title: "栖霞医疗影像脱敏 (Sanctuary)",
            p_aliases: &["Sanctuary", "栖霞脱敏"],
            p_summary: "通过 ConsentVault 管控医院影像脱敏授权，自动擦除 DICOM 元数据与烧录患者姓名，脱敏准确率 99.98%，通过三甲医院隐私验收。",
            o_id: "per-14",
            o_title: "任鸿飞 (Leo Ren)",
            o_aliases: &["Leo Ren"],
            o_summary: "栖霞医疗影像脱敏项目负责人，负责 ConsentVault 权限审计与 DICOM 像素擦除算法。",
            i_id: "inf-14",
            i_title: "DICOM隐私清洗引擎",
            i_summary: "本地私有化部署的医疗影像 OCR 与元数据自动化脱敏计算节点。",
            days_ago: 158,
        },
        FlagshipSpec {
            p_id: "p-15",
            p_title: "御风跨境税务合规 (TradeShield)",
            p_aliases: &["TradeShield", "御风税务"],
            p_summary: "自动校验欧盟 VAT 与英国清关关税申报单，季度申报差错率低于 0.05%，合作税务顾问机构为瑞华国际税务。",
            o_id: "per-15",
            o_title: "卢明月 (Maya Lu)",
            o_aliases: &["Maya Lu"],
            o_summary: "御风跨境税务合规负责人，对接瑞华国际税务完成欧盟 OSS 申报接口升级。",
            i_id: "inf-15",
            i_title: "欧盟VAT清关规则库",
            i_summary: "实时同步 27个欧盟成员国税率与海关编码映射的规则引擎库。",
            days_ago: 178,
        },
        FlagshipSpec {
            p_id: "p-16",
            p_title: "观澜数据血缘图谱 (LineageMap)",
            p_aliases: &["LineageMap", "观澜血缘"],
            p_summary: "基于 CDC 日志与 SQL AST 解析实现字段级上下游影响分析，覆盖 4.5万张数仓表，变更影响评估耗时从 2天降至 3分钟。",
            o_id: "per-16",
            o_title: "范子谦 (Ethan Fan)",
            o_aliases: &["Ethan Fan"],
            o_summary: "观澜数据血缘图谱研发主责人，主导字段血缘解析引擎和下游告警订阅。",
            i_id: "inf-16",
            i_title: "元数据CDC采集总线",
            i_summary: "低入侵捕获 Hive/Iceberg/Postgres 表结构变更的 Kafka-Connect 采集总线。",
            days_ago: 198,
        },
        FlagshipSpec {
            p_id: "p-17",
            p_title: "听涛边缘算力调度 (TideGrid)",
            p_aliases: &["TideGrid", "听涛算力"],
            p_summary: "面向门店和园区边缘盒子的弹性推理容器编排平台，使用 K8s 轻量发行版与 LoRA 模型热切换，单节点闲时功耗降至 45瓦。",
            o_id: "per-17",
            o_title: "姜语桐 (Zoe Jiang)",
            o_aliases: &["Zoe Jiang"],
            o_summary: "听涛边缘算力调度主责人，管理 3200台门店边缘节点的远程 OTA 与 LoRA 权重分发。",
            i_id: "inf-17",
            i_title: "异构推理调度池",
            i_summary: "统一纳管 ARM/x86 边缘推理设备的容器编排调度池。",
            days_ago: 218,
        },
        FlagshipSpec {
            p_id: "p-18",
            p_title: "问鼎核心账务重塑 (CrownLedger)",
            p_aliases: &["CrownLedger", "问鼎账务"],
            p_summary: "重构总分账核算引擎并引入 gRPC 双向流式对账协议，日终批量轧账时间从 95分钟缩短至 14分钟，年度改造经费 310万元。",
            o_id: "per-18",
            o_title: "谭景行 (Felix Tan)",
            o_aliases: &["Felix Tan"],
            o_summary: "问鼎核心账务重塑总负责人，统筹账务分片迁移与财务日终对账验收。",
            i_id: "inf-18",
            i_title: "双活账务分片引擎",
            i_summary: "按商户维度水平分片的双活核心账务存储引擎。",
            days_ago: 238,
        },
        FlagshipSpec {
            p_id: "p-19",
            p_title: "朝露隐私合规审计 (DewAudit)",
            p_aliases: &["DewAudit", "朝露审计"],
            p_summary: "自动化追踪 GDPR 与个人信息保护法删除请求履约链路，全链路删除回执 SLA 24小时内闭环，第三方审计机构为德信安全评估。",
            o_id: "per-19",
            o_title: "严若溪 (Elena Yan)",
            o_aliases: &["Elena Yan"],
            o_summary: "朝露隐私合规审计负责人，主导数据留存期限核查及德信安全评估年度复审。",
            i_id: "inf-19",
            i_title: "不可篡改审计账本",
            i_summary: "基于哈希链防篡改日志的合规操作存证库。",
            days_ago: 258,
        },
    ];

    for f in &flagships {
        let ts = now_ms - f.days_ago * DAY_MS;
        let mut pn = mk_seed_node(f.p_id, "project", f.p_title, f.p_summary, ts);
        pn.aliases = f.p_aliases.iter().map(|s| (*s).to_owned()).collect();
        pn.tags = vec![if f.days_ago <= 30 { "核心推进".into() } else { "稳定运行".into() }];
        nodes.push(pn);

        let mut on = mk_seed_node(f.o_id, "person", f.o_title, f.o_summary, ts);
        on.aliases = f.o_aliases.iter().map(|s| (*s).to_owned()).collect();
        on.role = Some("负责人".into());
        nodes.push(on);

        let mut inf = mk_seed_node(f.i_id, "topic", f.i_title, f.i_summary, ts);
        inf.tags = vec!["基础设施".into()];
        nodes.push(inf);

        edges.push(mk_seed_edge(&next_eid("flg-own"), f.o_id, f.p_id, "owner", "负责", ts));
        edges.push(mk_seed_edge(&next_eid("flg-dep"), f.p_id, f.i_id, "depends_on", "依赖", ts));
    }

    // =========================================================================
    // B. 3-Hop Relational Chains (4 chains x 4 nodes = 16 nodes, 12 typed edges)
    // =========================================================================
    let hop3_specs: [(&str, &str, &str, &str, &str, &str, &str, &str); 4] = [
        ("hp3-0", "高明远", "天工供应链协同平台", "OrderRouter中间件", "华南裸金属容灾池",
         "负责天工供应链顶层架构治理。", "承担全国门店补货订单分发路由。", "部署于广州的裸金属异地容灾算力池。"),
        ("hp3-1", "林书瑶", "经纬全球结算总线", "FxRateCache服务", "法兰克福低延时专线",
         "负责经纬全球结算总线整体交付。", "提供毫秒级外汇牌价内存缓存服务。", "直连欧洲清算中心的法兰克福光纤专线。"),
        ("hp3-2", "赵启明", "穹顶安全态势平台", "PacketFilter探针", "eBPF内核旁路网卡群",
         "负责穹顶安全态势平台攻防体系。", "采集东西向零拷贝异常流量指纹。", "基于 eBPF XDP 的高速旁路抓包网卡集群。"),
        ("hp3-3", "夏知宁", "方舟多模态知识库", "ChunkEmbedder服务", "华北异构向量算力池",
         "负责方舟多模态知识库检索底座。", "执行文档切块与多模态语义向量化。", "托管于张家口的低功耗异构向量计算集群。"),
    ];
    for (i, (pfx, owner, prog, svc, bm, o_sum, s_sum, b_sum)) in hop3_specs.iter().enumerate() {
        let ts = now_ms - (5 + i as i64 * 3) * DAY_MS;
        let oid = format!("{pfx}-per");
        let pid = format!("{pfx}-prog");
        let sid = format!("{pfx}-svc");
        let bid = format!("{pfx}-bm");
        nodes.push(mk_seed_node(&oid, "person", owner, o_sum, ts));
        nodes.push(mk_seed_node(&pid, "project", prog, &format!("{prog}核心业务工程。"), ts));
        nodes.push(mk_seed_node(&sid, "topic", svc, s_sum, ts));
        nodes.push(mk_seed_node(&bid, "topic", bm, b_sum, ts));
        edges.push(mk_seed_edge(&next_eid("h3-1"), &oid, &pid, "owner", "负责", ts));
        edges.push(mk_seed_edge(&next_eid("h3-2"), &pid, &sid, "depends_on", "依赖", ts));
        edges.push(mk_seed_edge(&next_eid("h3-3"), &sid, &bid, "depends_on", "依赖", ts));
    }

    // =========================================================================
    // C. 10 Multi-Seed Entity Bridge Topologies (Cat 05a)
    // =========================================================================
    let bridge_specs: [(&str, &str, &str, &str); 10] = [
        ("孟子恒", "长风高频撮合核心", "苏州超算冷备站", "极低延迟订单撮合引擎工程"),
        ("乔婉如", "南溟远洋航运跟踪", "北斗海事卫星网关", "全球集装箱轨迹实时回传系统"),
        ("袁志豪", "青松碳排放核算台", "国家电网能耗接口", "工厂绿色能源碳足迹自动审计平台"),
        ("杜若兰", "星澜临床试验招募", "协和脱敏病历总线", "多中心药物临床受试者筛选系统"),
        ("方景澄", "凌云无人机巡检网", "高精三维实景底座", "高压输电线路自主巡检调度平台"),
        ("石明轩", "赤霞光伏预测中台", "气象雷达格点服务", "新能源电站发电功率分钟级预测系统"),
        ("贺清音", "沧溟冷链温控链路", "蓝牙低温探头集群", "医药冷链全程温度合规追踪系统"),
        ("白承安", "玉泉水利防汛大脑", "流域水文监测站网", "水库联合调度与洪峰演进仿真平台"),
        ("雷振邦", "飞鸿低空物流调度", "城市空域微气象网", "城际即时无人机配送航路规划系统"),
        ("温知夏", "金穗智慧农田平台", "多光谱遥感卫星池", "作物长势监测与变量施肥处方系统"),
    ];
    for (i, (seed_a, bridge_proj, seed_b, desc)) in bridge_specs.iter().enumerate() {
        let ts = now_ms - (4 + i as i64 * 4) * DAY_MS;
        let aid = format!("br-a-{i}");
        let bid = format!("br-p-{i}");
        let cid = format!("br-b-{i}");
        nodes.push(mk_seed_node(&aid, "person", seed_a, &format!("{seed_a}担任核心专项牵头人。"), ts));
        nodes.push(mk_seed_node(&bid, "project", bridge_proj, desc, ts));
        nodes.push(mk_seed_node(&cid, "topic", seed_b, &format!("{seed_b}专用外部基础设施。"), ts));
        edges.push(mk_seed_edge(&next_eid("br-e1"), &aid, &bid, "owner", "负责", ts));
        edges.push(mk_seed_edge(&next_eid("br-e2"), &bid, &cid, "depends_on", "依赖", ts));
    }

    // =========================================================================
    // D. 10 Asymmetric Comparative Pairs (Verbose ~2,600 chars vs Concise ~70 chars, Cat 05b)
    // =========================================================================
    let comp_pairs: [(&str, &str, &str, &str); 10] = [
        ("华东冷链调度系统", "华南冷链调度系统", "采用集中式路径规划，年度预算 220万元。", "采用分布式边缘调度，年度预算 135万元。"),
        ("极速广告竞价引擎", "稳健品牌投放引擎", "RTB 毫秒竞价架构，单日峰值 8亿次曝光，预算 410万元。", "保量合约投放架构，支持跨屏频控，预算 180万元。"),
        ("星耀车载语音助手", "皓月座舱视觉交互", "端云协同离线语音唤醒，延迟 190ms，预算 260万元。", "多目手势与DMS疲劳监测，预算 150万元。"),
        ("磐石自研对象存储", "清风多云归档网关", "纠删码三机房持久化存储，单位成本降低 38%，预算 340万元。", "跨云冰归档透明代理层，预算 95万元。"),
        ("天鹰实时反作弊平台", "猎隼离线归因分析", "流式设备指纹拦截黑产，预算 280万元。", "T+1 转化渠道归因建模，预算 115万元。"),
        ("云梯自研配置中心", "轻舟灰度发布网关", "长轮询毫秒推送配置，支持多环境隔离，预算 140万元。", "按用户标签分批切流，预算 88万元。"),
        ("苍穹工业数字孪生", "灵境车间能耗看板", "全厂3D产线实时仿真建模，预算 520万元。", "轻量级电表实时曲线监控，预算 75万元。"),
        ("明镜代码安全扫描", "止水依赖供应链审计", "静态污点分析拦截高危注入，预算 165万元。", "SBOM 开源许可证与 CVE 漏洞巡检，预算 92万元。"),
        ("飞燕智能排班引擎", "雨燕门店巡检助手", "整数规划自动生成万人班表，预算 190万元。", "移动端拍照打卡与整改闭环，预算 68万元。"),
        ("星链跨境支付通道", "海桥本地钱包清分", "Visa/Mastercard 国际收单网关，费率 1.8%，预算 310万元。", "东南亚本地电子钱包直连清分，费率 0.9%，预算 145万元。"),
    ];
    for (i, (v_title, c_title, v_fact, c_fact)) in comp_pairs.iter().enumerate() {
        let ts = now_ms - (7 + i as i64 * 2) * DAY_MS;
        let mut verbose = format!("【{v_title}深度架构与预算评审白皮书】{v_fact}\n");
        for k in 0..38 {
            verbose.push_str(&format!(
                "架构细节段-{k:02}：{v_title}在架构选型、容量规划、预算核算与多区容灾方案上完成评审备案，持续优化性能与成本差异。\n"
            ));
        }
        nodes.push(mk_seed_node(&format!("cmp-v-{i}"), "project", v_title, &verbose, ts));
        nodes.push(mk_seed_node(&format!("cmp-c-{i}"), "project", c_title, c_fact, ts));
    }

    // =========================================================================
    // E. 15 Very Long Documents (16k–20k chars, Dual Distant Needles, Cat 06)
    // =========================================================================
    let long17k_specs: [(&str, &str, &str, &str); 15] = [
        ("RFC-101", "北辰图计算引擎白皮书", "北辰图计算峰值吞吐 7.4万QPS，千亿边子图查询熔断阈值为 65ms。", "北辰图计算终审预算核定 430万元，由首席架构师周明远签字验收。"),
        ("RFC-102", "瑶池时序数据库升级方案", "瑶池时序库采用 Gorilla-Zstd 混合压缩，磁盘空间节省 73%，写入延迟 19ms。", "瑶池升级维护窗口定在凌晨 02:30，回滚预案责任人为沈思齐。"),
        ("RFC-103", "玄铁硬件加密卡接入规范", "玄铁加密卡单卡吞吐 12Gbps，国密 SM4 握手延迟低于 0.8ms。", "玄铁首批采购数量 48张，供应商为华芯微电子科技。"),
        ("RFC-104", "沧溟跨洋专线容灾手册", "沧溟专线美西至东京光缆自动切换时间 4.2秒，丢包门限 0.5%。", "沧溟年度线路租用合同到期日为 2027-03-15，续签折扣锁定七八折。"),
        ("RFC-105", "青鸾实时特征商店设计书", "青鸾特征商店支持 3500个在线特征字段，Redis-Cluster 分片缓存命中率 99.1%。", "青鸾特征回填任务每日 03:15 自动触发，值班维护人为郭嘉诚。"),
        ("RFC-106", "飞星大模型推理网关规格", "飞星推理网关支持 PagedAttention 连续批处理，首字延迟 TTFT 压缩至 180ms。", "飞星算力集群最终核准经费 680万元，合规评审通过编号 SEC-8842。"),
        ("RFC-107", "玉衡金融级消息队列白皮书", "玉衡消息队列端到端复制延迟 9ms，单分区顺序写吞吐 16万TPS。", "玉衡灰度切流上线日期为 2026-10-18，验收负责人为马骏驰。"),
        ("RFC-108", "惊鸿移动端离线同步协议", "惊鸿同步协议采用 Delta-CRDT 增量帧，单次同步流量下降 84%。", "惊鸿安全加密采用 X25519 密钥交换，审计报告签发方为安恒测评中心。"),
        ("RFC-109", "长空低代码表单引擎手册", "长空引擎支持单表 500万行异步索引检索，沙箱脚本执行超时上限 300ms。", "长空商业化年度授权报价 128万元，对接大客户为华泰制造集团。"),
        ("RFC-110", "凌绝实时视频质检系统方案", "凌绝质检系统单路推理帧率 30fps，表面划痕缺陷检出率 99.4%。", "凌绝一期产线部署覆盖 12条流水线，现场交付经理为罗文涛。"),
        ("RFC-111", "灵雀企业邮箱防钓鱼网关", "灵雀网关日均过滤恶意邮件 92万封，零日附件沙箱引爆耗时 14秒。", "灵雀邮件归档法定留存周期为 7年，合规签批人为法务总监秦书瑶。"),
        ("RFC-112", "踏雪分布式任务调度白皮书", "踏雪调度器支持 80万定时任务并发触发，时钟漂移容忍上限 25ms。", "踏雪灾备冷切演练每季度第二个周六执行，总指挥为梁浩宇。"),
        ("RFC-113", "问月生物信息比对流水线", "问月全基因组比对耗时缩短至 22分钟，SIMD 向量化加速比 6.8倍。", "问月超算机时采购经费 275万元，合作科研机构为沪江生命科学所。"),
        ("RFC-114", "听雨智能客服质检规范", "听雨语音情绪识别准确率 93.8%，高风险客诉自动升级时限 5分钟。", "听雨质检规则库每月 1号例行更新，主责运营经理为林宛如。"),
        ("RFC-115", "御宸研发密钥托管平台手册", "御宸密钥平台强制临时凭证有效期 15分钟，异常拉取自动吊销延迟 1.2秒。", "御宸年度安全渗透复测费用 85万元，由白帽团队星盾实验室承接。"),
    ];
    for (i, (code, title, na, nb)) in long17k_specs.iter().enumerate() {
        let ts = now_ms - (10 + i as i64 * 8) * DAY_MS;
        let body = build_17k_long_spec(code, title, na, nb, i + 1);
        nodes.push(mk_seed_node(&format!("ld15-{i:02}"), "note", title, &body, ts));
    }

    // =========================================================================
    // F. 15 Cross-Modal Episodes (10 recent + 5 OLDER past 256th timeline row! Cat 07)
    // =========================================================================
    struct CrossModalSpec {
        idx: usize,
        proj_title: &'static str,
        doc_summary: &'static str,
        voice_title: &'static str,
        voice_body: &'static str,
        screen_window: &'static str,
        screen_ocr: &'static str, // intentionally does NOT repeat full project name!
        bm_label: &'static str,
        bm_note: &'static str,
        days_ago: i64,
    }
    let cm_specs: Vec<CrossModalSpec> = vec![
        CrossModalSpec {
            idx: 0, proj_title: "银汉边缘加速网络",
            doc_summary: "银汉边缘加速网络项目立项方案，覆盖东南亚32个POP节点。",
            voice_title: "银汉架构对齐会录音",
            voice_body: "会议拍板银汉边缘加速网络采用 Anycast BGP 路由，负责人确认本周完成香港节点联调。",
            screen_window: "Grafana 延迟大盘 · Chrome",
            screen_ocr: "实测首包延迟 18.6ms / 回源带宽节省 61% / 月度线路报价 142万元",
            bm_label: "Anycast BGP 拍板", bm_note: "确认切换 Anycast BGP 路由架构",
            days_ago: 2,
        },
        CrossModalSpec {
            idx: 1, proj_title: "苍狼日志安全分析台",
            doc_summary: "苍狼日志安全分析台负责实时关联入侵告警与主机行为轨迹。",
            voice_title: "苍狼安全复盘语音纪要",
            voice_body: "语音同步苍狼日志安全分析台新增横向移动检测规则，误报率需压降到 1% 以下。",
            screen_window: "告警统计报表 · Excel",
            screen_ocr: "本周拦截高危扫描 4820次 / 规则命中耗时 7.3ms / 存储压缩比 8.4x",
            bm_label: "误报率目标1%", bm_note: "要求横向移动检测误报率低于1%",
            days_ago: 3,
        },
        CrossModalSpec {
            idx: 2, proj_title: "素问智能审方引擎",
            doc_summary: "素问智能审方引擎校验处方配伍禁忌与剂量超标风险。",
            voice_title: "素问临床评审会录音",
            voice_body: "临床药师确认素问智能审方引擎拦截规则覆盖儿科体重折算逻辑。",
            screen_window: "审方指标看板 · Edge",
            screen_ocr: "处方拦截灵敏度 99.3% / 平均审方耗时 41ms / 试点医院 16家",
            bm_label: "儿科体重折算", bm_note: "补充儿科按体重折算剂量规则",
            days_ago: 5,
        },
        CrossModalSpec {
            idx: 3, proj_title: "赤骥车联网远程诊断",
            doc_summary: "赤骥车联网远程诊断系统实时采集新能源电池包热失控预警信号。",
            voice_title: "赤骥电池安全对齐录音",
            voice_body: "技术评审确定赤骥车联网远程诊断采用分级告警策略，一级热预警 3秒内推送车端。",
            screen_window: "BMS 监控曲线 · Chrome",
            screen_ocr: "电芯压差告警阈值 45mV / 在线车辆 28.5万辆 / 预警提前量 19分钟",
            bm_label: "一级预警3秒推送", bm_note: "明确车端一级热预警3秒触达",
            days_ago: 7,
        },
        CrossModalSpec {
            idx: 4, proj_title: "青禾农业气象险定价",
            doc_summary: "青禾农业气象险定价模型结合历史降雨与卫星墒情数据精算赔付率。",
            voice_title: "气象险精算沟通录音",
            voice_body: "精算组同步青禾农业气象险定价方案已通过再保险公司预审，下月在苏北试点。",
            screen_window: "赔付率测算表 · WPS表格",
            screen_ocr: "综合赔付率 64.2% / 触发降水量阈值 180毫米 / 保障亩数 42万亩",
            bm_label: "苏北试点拍板", bm_note: "再保险预审通过并定于苏北试点",
            days_ago: 9,
        },
        CrossModalSpec {
            idx: 5, proj_title: "星穹卫星遥感解译平台",
            doc_summary: "星穹卫星遥感解译平台自动提取耕地变化与违建图斑。",
            voice_title: "遥感算法周会录音",
            voice_body: "算法组说明星穹卫星遥感解译平台引入多时相变化检测，显著降低云雾遮挡误判。",
            screen_window: "图斑精度评估 · PowerPoint",
            screen_ocr: "图斑IoU精度 88.7% / 单景解译耗时 3.4秒 / 覆盖面积 12万平方公里",
            bm_label: "多时相去云方案", bm_note: "采用多时相检测降低云雾误判",
            days_ago: 11,
        },
        CrossModalSpec {
            idx: 6, proj_title: "瀚文企业知识问答助手",
            doc_summary: "瀚文企业知识问答助手打通内部制度库与技术文档实现带引用问答。",
            voice_title: "瀚文评测评审录音",
            voice_body: "产品评审确认瀚文企业知识问答助手强制输出原文页码引用，无证据时直接拒答。",
            screen_window: "RAG 离线评测面板 · Chrome",
            screen_ocr: "引用忠实度 97.6% / 幻觉率 0.4% / 端到端首字 620ms",
            bm_label: "无证据强制拒答", bm_note: "拍板零幻觉引用门控规则",
            days_ago: 13,
        },
        CrossModalSpec {
            idx: 7, proj_title: "惊澜海上风电运维平台",
            doc_summary: "惊澜海上风电运维平台统筹风机故障预测与运维船出海排班。",
            voice_title: "风电运维调度录音",
            voice_body: "现场经理提出惊澜海上风电运维平台需接入浪高预报，风速超 12米每秒禁止登塔。",
            screen_window: "风机振动频谱 · Chrome",
            screen_ocr: "齿轮箱轴承异常预警准确率 94.1% / 单台风机年增发电 38万度 / 运维船 6艘",
            bm_label: "风速12m/s禁登塔", bm_note: "安全红线写入自动排班引擎",
            days_ago: 15,
        },
        CrossModalSpec {
            idx: 8, proj_title: "玄鹿智能招采评标助手",
            doc_summary: "玄鹿智能招采评标助手辅助比对投标书商务报价与围标串标异常特征。",
            voice_title: "招采合规评审录音",
            voice_body: "采购办要求玄鹿智能招采评标助手自动标红关联股权冲突和异常报价偏离项。",
            screen_window: "评标比价矩阵 · Excel",
            screen_ocr: "标书解析完整度 99.1% / 异常报价偏离阈值 18% / 复核提速 5.2倍",
            bm_label: "标红股权冲突", bm_note: "新增关联股权围标串标检测",
            days_ago: 17,
        },
        CrossModalSpec {
            idx: 9, proj_title: "玉兔仓库AGV集群调度",
            doc_summary: "玉兔仓库AGV集群调度系统负责高峰期千台潜伏式机器人防死锁路径规划。",
            voice_title: "AGV 仿真压测会录音",
            voice_body: "控制组报告玉兔仓库AGV集群调度升级时空预约算法后，十字路口拥堵下降 67%。",
            screen_window: "仿真热力图 · Chrome",
            screen_ocr: "同场调度小车 1050台 / 每小时拣选 18400件 / 充电桩利用率 89%",
            bm_label: "时空预约防死锁", bm_note: "确认切换时空预约路径规划算法",
            days_ago: 19,
        },
        // --- 5 OLDER cross-modal episodes (125..245 days ago -> beyond 256 newest timeline entries!) ---
        CrossModalSpec {
            idx: 10, proj_title: "长河电力现货交易辅助",
            doc_summary: "长河电力现货交易辅助平台预测次日节点电价并生成申报曲线。",
            voice_title: "电力交易复盘录音",
            voice_body: "交易员确认长河电力现货交易辅助采用分位数梯度提升模型输出报价区间。",
            screen_window: "节点电价预测 · Chrome",
            screen_ocr: "日前电价MAPE误差 5.8% / 季度增厚收益 830万元 / 覆盖机组 14台",
            bm_label: "分位数报价区间", bm_note: "拍板日前市场报价风控边界",
            days_ago: 125,
        },
        CrossModalSpec {
            idx: 11, proj_title: "听泉城市供水管网漏损",
            doc_summary: "听泉城市供水管网漏损监测平台结合夜间最小流量与声学传感定位暗漏。",
            voice_title: "水务项目验收会录音",
            voice_body: "水务局专家评审通过听泉城市供水管网漏损系统，要求暗漏定位精度在 30米内。",
            screen_window: "DMA分区漏损大屏 · Edge",
            screen_ocr: "管网产销差率降至 8.9% / 年节水量 310万吨 / 声学探头 620个",
            bm_label: "暗漏定位30米内", bm_note: "确认验收定位精度指标",
            days_ago: 155,
        },
        CrossModalSpec {
            idx: 12, proj_title: "丹青纺织布匹AI验布机",
            doc_summary: "丹青纺织布匹AI验布机在高速走布产线上实时检测断经、污渍与色差。",
            voice_title: "产线联调语音记录",
            voice_body: "厂长确认丹青纺织布匹AI验布机已完成三班倒连续 72小时拷机验证。",
            screen_window: "缺陷检出看板 · Chrome",
            screen_ocr: "走布速度 85米每分钟 / 漏检率 0.15% / 单台替代人工 3.5人",
            bm_label: "72小时拷机通过", bm_note: "三班倒连续运行验收通过",
            days_ago: 185,
        },
        CrossModalSpec {
            idx: 13, proj_title: "凌雪冷链医药GSP追溯",
            doc_summary: "凌雪冷链医药GSP追溯系统记录疫苗和生物制剂出库至医院的全程温湿度存证。",
            voice_title: "药监飞检准备会录音",
            voice_body: "质量负责人确认凌雪冷链医药GSP追溯报表支持一键导出药监局标准 XML 格式。",
            screen_window: "温湿度合规汇总 · Excel",
            screen_ocr: "超温报警响应 28秒 / 合规批次率 99.96% / 联网冷藏车 140辆",
            bm_label: "一键导出药监XML", bm_note: "满足药监飞检即时导出要求",
            days_ago: 215,
        },
        CrossModalSpec {
            idx: 14, proj_title: "飞羽航空货运舱位优化",
            doc_summary: "飞羽航空货运舱位优化引擎按体积重量比和航线收益动态匹配货单装载方案。",
            voice_title: "航运收益管理会录音",
            voice_body: "运控部拍板飞羽航空货运舱位优化优先保障冷链高值急件舱位锁定。",
            screen_window: "货机载重平衡表 · PowerPoint",
            screen_ocr: "平均载运率提升 6.4% / 单班收益增加 9.2万元 / 适配全货机 18架",
            bm_label: "高值急件优先锁舱", bm_note: "确认高值冷链优先分配规则",
            days_ago: 245,
        },
    ];

    for c in &cm_specs {
        let proj_id = format!("cm-proj-{:02}", c.idx);
        let base_ms = now_ms - c.days_ago * DAY_MS;
        let voice_ms = base_ms + 10 * HOUR_MS;
        let screen_ms = voice_ms + 8 * MIN_MS; // 8 min apart -> within +/-45 min window!
        let bm_ms = voice_ms + 3 * MIN_MS;

        let mut pn = mk_seed_node(&proj_id, "project", c.proj_title, c.doc_summary, base_ms);
        pn.tags = vec!["跨模态项目".into()];
        nodes.push(pn);

        let voice_tl_id = det_uuid(0x1000 + c.idx as u128);
        timelines.push(SeedTimeline {
            id: voice_tl_id.clone(),
            entry_type: "meeting".into(),
            source_type: "audio".into(),
            title: c.voice_title.into(),
            body: c.voice_body.into(),
            occurred_ms: voice_ms,
            tags: vec!["语音".into()],
            project_id: Some(proj_id.clone()),
            person_ids: vec![],
            todo_status: None,
            source_label: "会议录音转写".into(),
        });
        visuals.push(SeedVisual {
            event_id: format!("cm-vis-{:02}", c.idx),
            window_label: c.screen_window.into(),
            visual_summary: c.screen_ocr.into(),
            updated_ms: screen_ms,
        });
        bookmarks.push(SeedBookmark {
            id: format!("cm-bm-{:02}", c.idx),
            timeline_entry_id: voice_tl_id,
            offset_ms: 180_000,
            label: c.bm_label.into(),
            category: "decision".into(),
            note: c.bm_note.into(),
            created_at: bm_ms,
        });
    }

    // =========================================================================
    // G. Temporal Disambiguation Nodes (Recent Active vs Explicit Historical, Cat 08)
    // =========================================================================
    let mut rec_ticket = mk_seed_node(
        "tmp-ticket-20250418",
        "task",
        "工单 20250418 连接池泄漏紧急修复",
        "本周高优工单 20250418 已定位异步连接池泄漏根因，热修补丁今天合入灰度集群验证。",
        now_ms - 1 * DAY_MS,
    );
    rec_ticket.tags = vec!["高优排障".into()];
    nodes.push(rec_ticket);

    let mut rec_drill = mk_seed_node(
        "tmp-rec-drill",
        "project",
        "本周异地双活切流演练专项",
        "本周三晚间推进华东至华北异地双活全链路切流实战演练，已通过前置巡检。",
        now_ms - 2 * DAY_MS,
    );
    rec_drill.tags = vec!["核心推进".into()];
    nodes.push(rec_drill);

    let mut rec_gateway_dec = mk_seed_node(
        "tmp-rec-dec",
        "decision",
        "本周核心网关自适应限流架构决议",
        "本周架构委员会拍板将核心网关静态限流升级为令牌桶加延迟感知自适应熔断方案。",
        now_ms - 1 * DAY_MS,
    );
    rec_gateway_dec.tags = vec!["关键决策".into()];
    nodes.push(rec_gateway_dec);

    // Explicit historical month nodes (hist_m1, hist_m2, hist_m3, and prev_year Q3!)
    let hist_period_specs: [(&str, &str, &str, i64, Vec<String>); 8] = [
        (
            "hist-m1-a",
            &format!("{y1}年{m1}月旧版缓存集群下线专项"),
            &format!("{y1}年{m1}月完成旧版 Memcached 集群整体下线与业务平滑迁移，已归档结项。"),
            hist_m1_ts,
            vec![format!("{y1:04}-{m1:02}"), format!("{y1}年{m1}月"), "历史阶段资料".into()],
        ),
        (
            "hist-m1-b",
            &format!("{y1}年{m1}月渠道结算对账重构调研"),
            &format!("{y1}年{m1}月输出渠道手续费对账重构可行性调研报告，已归档。"),
            hist_m1_ts + HOUR_MS,
            vec![format!("{y1:04}-{m1:02}"), format!("{y1}年{m1}月"), "历史阶段资料".into()],
        ),
        (
            "hist-m2-a",
            &format!("{y2}年{m2}月沧澜清算初版方案调研"),
            &format!("{y2}年{m2}月完成沧澜跨境清算引擎初版单体架构预研，后续已升级演进。"),
            hist_m2_ts,
            vec![format!("{y2:04}-{m2:02}"), format!("{y2}年{m2}月"), "历史阶段资料".into()],
        ),
        (
            "hist-m2-b",
            &format!("{y2}年{m2}月办公网零信任接入试点"),
            &format!("{y2}年{m2}月在研发中心完成首批 200台终端零信任隧道接入试点并归档总结。"),
            hist_m2_ts + HOUR_MS,
            vec![format!("{y2:04}-{m2:02}"), format!("{y2}年{m2}月"), "历史阶段资料".into()],
        ),
        (
            "hist-m3-a",
            &format!("{y3}年{m3}月老旧机房搬迁复盘"),
            &format!("{y3}年{m3}月顺利完成老旧B2机房 120台物理机搬迁下架并完成资产核销。"),
            hist_m3_ts,
            vec![format!("{y3:04}-{m3:02}"), format!("{y3}年{m3}月"), "历史阶段资料".into()],
        ),
        (
            "hist-m3-b",
            &format!("{y3}年{m3}月第三方短信通道比价采购"),
            &format!("{y3}年{m3}月完成三家短信通道供应商压测比价并签定历史年度备选协议。"),
            hist_m3_ts + HOUR_MS,
            vec![format!("{y3:04}-{m3:02}"), format!("{y3}年{m3}月"), "历史阶段资料".into()],
        ),
        (
            "hist-prev-q3-a",
            &format!("{prev_year}年Q3海外合规落地方案归档"),
            &format!("{prev_year}年第三季度（8月）完成新加坡与欧洲数据本地化合规评估并正式归档。"),
            Shanghai.with_ymd_and_hms(prev_year, 8, 18, 14, 0, 0).unwrap().to_utc().timestamp_millis(),
            vec![format!("{prev_year}-08"), format!("{prev_year}年8月"), "Q3".into(), "历史阶段资料".into()],
        ),
        (
            "hist-prev-q3-b",
            &format!("{prev_year}年Q3数据库分库分表迁移复盘"),
            &format!("{prev_year}年第三季度完成订单中心分库分表切换及历史遗留清理总结。"),
            Shanghai.with_ymd_and_hms(prev_year, 8, 25, 16, 0, 0).unwrap().to_utc().timestamp_millis(),
            vec![format!("{prev_year}-08"), format!("{prev_year}年8月"), "Q3".into(), "历史阶段资料".into()],
        ),
    ];
    for (id, title, sum, ts, tags) in hist_period_specs {
        let mut hn = mk_seed_node(id, "project", title, sum, ts);
        hn.tags = tags;
        nodes.push(hn);
    }

    // =========================================================================
    // H. Decision Evolutions (2-Stage, 3-Stage, Retraction) & Contradictions (Cat 09)
    // =========================================================================
    // 1) 3-stage budget evolution (unarchived)
    nodes.push(mk_seed_node(
        "evo-0-v1", "decision", "星盾灾备中心初版预算决议",
        "星盾灾备中心初期预算暂定 160万元，建设周期 6个月。",
        now_ms - 120 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-0-v2", "decision", "星盾灾备中心二审预算决议",
        "星盾灾备中心二审预算调整为 245万元，新增华西冷备节点。",
        now_ms - 45 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-0-v3", "decision", "星盾灾备中心终审预算决议",
        "星盾灾备中心最终预算核定为 290万元，新增双路柴油发电与专线冗余。",
        now_ms - 3 * DAY_MS,
    ));
    edges.push(mk_seed_edge(&next_eid("evo"), "evo-0-v2", "evo-0-v1", "supersedes", "替代", now_ms - 45 * DAY_MS));
    edges.push(mk_seed_edge(&next_eid("evo"), "evo-0-v3", "evo-0-v2", "supersedes", "替代", now_ms - 3 * DAY_MS));

    // 2) 3-stage architecture choice evolution (RabbitMQ -> RocketMQ -> Redpanda)
    nodes.push(mk_seed_node(
        "evo-1-v1", "decision", "疾风事件总线初版方案",
        "疾风事件总线初期采用 RabbitMQ 集群作为核心消息队列。",
        now_ms - 140 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-1-v2", "decision", "疾风事件总线中期方案",
        "疾风事件总线二期改用 RocketMQ 解决堆积延迟问题。",
        now_ms - 55 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-1-v3", "decision", "疾风事件总线最新决议",
        "疾风事件总线最终正式切换为 Redpanda 零JVM停顿流式内核。",
        now_ms - 4 * DAY_MS,
    ));
    edges.push(mk_seed_edge(&next_eid("evo"), "evo-1-v2", "evo-1-v1", "supersedes", "替代", now_ms - 55 * DAY_MS));
    edges.push(mk_seed_edge(&next_eid("evo"), "evo-1-v3", "evo-1-v2", "supersedes", "替代", now_ms - 4 * DAY_MS));

    // 3) 2-stage storage choice evolution (Elasticsearch -> OpenSearch)
    nodes.push(mk_seed_node(
        "evo-2-v1", "decision", "明眸日志分析存储选型初版",
        "明眸日志分析初版采用 Elasticsearch 7.x 集群。",
        now_ms - 100 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-2-v2", "decision", "明眸日志分析存储选型最新决议",
        "明眸日志分析因授权合规要求改为 OpenSearch 2.15 集群。",
        now_ms - 5 * DAY_MS,
    ));
    edges.push(mk_seed_edge(&next_eid("evo"), "evo-2-v2", "evo-2-v1", "supersedes", "替代", now_ms - 5 * DAY_MS));

    // 4) 2-stage owner handover (赵伟明 -> 孙语晨)
    nodes.push(mk_seed_node(
        "evo-3-v1", "decision", "青云商业化计费初版决议",
        "青云商业化计费项目总负责人为赵伟明，负责对接财务部。",
        now_ms - 90 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-3-v2", "decision", "青云商业化计费最新决议",
        "青云商业化计费项目总负责人变更为孙语晨，统筹全量上线。",
        now_ms - 4 * DAY_MS,
    ));

    // 5) 2-stage deadline evolution (2026-06-30 -> 2026-09-15)
    nodes.push(mk_seed_node(
        "evo-4-v1", "decision", "苍翠碳账本交付排期初版",
        "苍翠碳账本原定全量上线日期 2026-06-30。",
        now_ms - 110 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-4-v2", "decision", "苍翠碳账本交付排期最新决议",
        "苍翠碳账本因外部接口联调顺延，上线日期延期至 2026-09-15。",
        now_ms - 6 * DAY_MS,
    ));

    // 6) 2-stage database evolution (MySQL分库 -> OceanBase)
    nodes.push(mk_seed_node(
        "evo-5-v1", "decision", "金石对账内核存储选型初版",
        "金石对账内核早期采用 MySQL分库 方案支撑对账批次。",
        now_ms - 130 * DAY_MS,
    ));
    nodes.push(mk_seed_node(
        "evo-5-v2", "decision", "金石对账内核存储选型最新决议",
        "金石对账内核最终改用 OceanBase 分布式多活数据库。",
        now_ms - 3 * DAY_MS,
    ));

    // 7-10) 4 Explicit Retractions / Cancellations
    let ret_specs: [(&str, &str, &str, &str, &str); 4] = [
        ("ret-0", "玄甲自研硬件加密狗初版方案", "玄甲自研硬件加密狗初期采用定制USB芯片方案。",
         "玄甲自研硬件加密狗最新决议", "经成本复盘，已取消原定定制USB芯片方案，该项目方案作废不再采用。"),
        ("ret-1", "飞鸿线下扫码机初版方案", "飞鸿线下扫码机初期采用定制安卓工业平板方案。",
         "飞鸿线下扫码机最新决议", "因门店改造周期过长，已取消原计划定制安卓工业平板方案，终止采购。"),
        ("ret-2", "流光自建CDN节点初版方案", "流光自建CDN节点初期采用华北三城自建边缘机柜方案。",
         "流光自建CDN节点最新决议", "最新架构会决定废止华北三城自建边缘机柜方案，已取消不再执行。"),
        ("ret-3", "云帆语音外呼机器人初版方案", "云帆语音外呼机器人初期采用第三方SaaS外呼方案。",
         "云帆语音外呼机器人最新决议", "因合规审批未通过，已撤回并取消原定第三方SaaS外呼方案，项目作废。"),
    ];
    for (i, (pfx, old_t, old_s, new_t, new_s)) in ret_specs.iter().enumerate() {
        nodes.push(mk_seed_node(&format!("{pfx}-old"), "decision", old_t, old_s, now_ms - (80 + i as i64 * 5) * DAY_MS));
        nodes.push(mk_seed_node(&format!("{pfx}-new"), "decision", new_t, new_s, now_ms - (3 + i as i64) * DAY_MS));
        edges.push(mk_seed_edge(&next_eid("ret"), &format!("{pfx}-new"), &format!("{pfx}-old"), "supersedes", "撤回", now_ms - (3 + i as i64) * DAY_MS));
    }

    // 11-13) 3 Same-day Doc-vs-Doc Contradictions (within 15 min!)
    let con_doc_ts = now_ms - 5 * DAY_MS;
    nodes.push(mk_seed_node("con-0-a", "decision", "赤兔清分网关报价方案甲", "赤兔清分网关年度服务报价 180万元，含全天候值守。", con_doc_ts));
    nodes.push(mk_seed_node("con-0-b", "decision", "赤兔清分网关报价方案乙", "赤兔清分网关年度服务报价 235万元，含灾备演练服务。", con_doc_ts + 10 * MIN_MS));

    nodes.push(mk_seed_node("con-1-a", "decision", "碧霄数据中台交付排期方案甲", "碧霄数据中台核心模块上线日期 2026-11-10。", con_doc_ts));
    nodes.push(mk_seed_node("con-1-b", "decision", "碧霄数据中台交付排期方案乙", "碧霄数据中台核心模块上线日期 2026-12-05。", con_doc_ts + 12 * MIN_MS));

    nodes.push(mk_seed_node("con-2-a", "decision", "寒霜检索加速架构方案甲", "寒霜检索加速采用 Vespa 分布式检索引擎。", con_doc_ts));
    nodes.push(mk_seed_node("con-2-b", "decision", "寒霜检索加速架构方案乙", "寒霜检索加速采用 Milvus 独立向量引擎。", con_doc_ts + 14 * MIN_MS));

    // 14-15) 2 Same-day Cross-Modal Contradictions (Voice vs Screen Slide 6 min apart!)
    let cm_con_ts = now_ms - 4 * DAY_MS + 14 * HOUR_MS;
    nodes.push(mk_seed_node(
        "con-cm-3", "project", "天狼实时指标平台",
        "天狼实时指标平台负责监控全局微服务 SLA 与链路追踪。",
        now_ms - 40 * DAY_MS,
    ));
    timelines.push(SeedTimeline {
        id: det_uuid(0x2001),
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "天狼实时指标平台预算对齐会".into(),
        body: "会上口头同步天狼实时指标平台预算 320万元，用于扩充华东查询节点。".into(),
        occurred_ms: cm_con_ts,
        tags: vec!["语音".into()],
        project_id: Some("con-cm-3".into()),
        person_ids: vec![],
        todo_status: None,
        source_label: "会议录音".into(),
    });
    visuals.push(SeedVisual {
        event_id: "con-cm-3-vis".into(),
        window_label: "预算核算表 · Excel".into(),
        visual_summary: "当前立项预算 275万元，含硬件折旧与年度维保费用。".into(),
        updated_ms: cm_con_ts + 6 * MIN_MS,
    });

    let cm_con2_ts = now_ms - 3 * DAY_MS + 15 * HOUR_MS;
    nodes.push(mk_seed_node(
        "con-cm-4", "project", "青鸟BI分析引擎",
        "青鸟BI分析引擎面向经营管理层提供秒级多维透视报表。",
        now_ms - 42 * DAY_MS,
    ));
    timelines.push(SeedTimeline {
        id: det_uuid(0x2002),
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "青鸟BI分析引擎技术评审录音".into(),
        body: "架构师在会议中提到青鸟BI分析引擎采用 Doris 作为主查询引擎。".into(),
        occurred_ms: cm_con2_ts,
        tags: vec!["语音".into()],
        project_id: Some("con-cm-4".into()),
        person_ids: vec![],
        todo_status: None,
        source_label: "会议录音".into(),
    });
    visuals.push(SeedVisual {
        event_id: "con-cm-4-vis".into(),
        window_label: "架构选型页 · PowerPoint".into(),
        visual_summary: "核心存储：Presto 联邦查询引擎 / 目标响应 1.5秒".into(),
        updated_ms: cm_con2_ts + 7 * MIN_MS,
    });

    // =========================================================================
    // I. Person -> Open Commitments & Closure Reconciliation (15 scenarios, Cat 10)
    // =========================================================================
    struct CommitScenario {
        idx: usize,
        person_id: &'static str,
        person_name: &'static str,
        task_id: &'static str,
        task_title: &'static str,
        open_promise: &'static str,
        closed_promise: &'static str,
        closure_stmt: &'static str,
        decoy_other_person_closure: &'static str,
        hypothetical_noise: &'static str,
        days_ago: i64,
    }
    let commit_scenarios: Vec<CommitScenario> = vec![
        CommitScenario {
            idx: 0, person_id: "per-00", person_name: "陆景川",
            task_id: "tsk-00", task_title: "补齐跨境清算回滚预案文档",
            open_promise: "陆景川承诺下周五前提交跨境清算回滚预案文档给架构组评审。",
            closed_promise: "陆景川承诺周一前发送专线带宽压测截图。",
            closure_stmt: "陆景川已经发送专线带宽压测截图，已完成复核。",
            decoy_other_person_closure: "赵明已经提交跨境清算回滚预案文档草稿。", // OTHER person!
            hypothetical_noise: "如果下月有空也许考虑重构旧版对账脚本；初版接口清单已完成。",
            days_ago: 4,
        },
        CommitScenario {
            idx: 1, person_id: "per-01", person_name: "谢清岚",
            task_id: "tsk-01", task_title: "输出向量索引冷热分层方案",
            open_promise: "[谢清岚] 我承诺周四前输出向量索引冷热分层方案给运维组。",
            closed_promise: "谢清岚答应周二前补齐特征埋点校验表。",
            closure_stmt: "谢清岚已完成特征埋点校验表补齐并同步邮件。",
            decoy_other_person_closure: "王涛已输出向量索引冷热分层方案参考版。",
            hypothetical_noise: "假如算力预算充裕可以评估新增节点；旧版PPT不再需要。",
            days_ago: 5,
        },
        CommitScenario {
            idx: 2, person_id: "per-02", person_name: "唐逸飞",
            task_id: "tsk-02", task_title: "交付边缘网关弱网恢复报告",
            open_promise: "唐逸飞答应本周五前交付边缘网关弱网恢复报告。",
            closed_promise: "唐逸飞负责提交固件签名密钥申请单。",
            closure_stmt: "唐逸飞已提交固件签名密钥申请单并审批通过。",
            decoy_other_person_closure: "李强已交付边缘网关弱网恢复报告测试稿。",
            hypothetical_noise: "万一现场断电可以考虑备用电池；设备盘点已完成。",
            days_ago: 3,
        },
        CommitScenario {
            idx: 3, person_id: "per-03", person_name: "宋婉清",
            task_id: "tsk-03", task_title: "完成等保三级渗透复测整改",
            open_promise: "由宋婉清负责下周三前完成等保三级渗透复测整改。",
            closed_promise: "宋婉清承诺周二前发送SAML证书轮换通知。",
            closure_stmt: "宋婉清已经发完SAML证书轮换通知，已完成确认。",
            decoy_other_person_closure: "孙磊已完成等保三级渗透复测整改初审。",
            hypothetical_noise: "旧版密码策略无需修改；如果法务有疑问再补充。",
            days_ago: 4,
        },
        CommitScenario {
            idx: 4, person_id: "per-04", person_name: "叶知秋",
            task_id: "tsk-04", task_title: "整理顺捷快运异常件理赔清单",
            open_promise: "叶知秋承诺月底前整理顺捷快运异常件理赔清单发给财务。",
            closed_promise: "叶知秋答应昨天前同步大促波次演练排期表。",
            closure_stmt: "叶知秋已同步大促波次演练排期表，搞定了。",
            decoy_other_person_closure: "陈凯已整理顺捷快运异常件理赔清单样本。",
            hypothetical_noise: "去年冷链报表已取消不再需要。",
            days_ago: 6,
        },
        CommitScenario {
            idx: 5, person_id: "per-05", person_name: "许嘉禾",
            task_id: "tsk-05", task_title: "核对Q4云厂商预留实例账单",
            open_promise: "待办：由许嘉禾下周二前核对Q4云厂商预留实例账单。",
            closed_promise: "许嘉禾承诺周一前发出部门配额超限告警规则。",
            closure_stmt: "许嘉禾已发送部门配额超限告警规则，已完成上线。",
            decoy_other_person_closure: "周峰已核对Q4云厂商预留实例账单汇总。",
            hypothetical_noise: "假设折扣继续下浮可以续签三年。",
            days_ago: 5,
        },
        CommitScenario {
            idx: 6, person_id: "per-06", person_name: "傅明远",
            task_id: "tsk-06", task_title: "补齐VIP客服话术脱敏样本",
            open_promise: "傅明远答应本周五前补齐VIP客服话术脱敏样本给质检组。",
            closed_promise: "傅明远承诺周三前提交工单SLA超时排查总结。",
            closure_stmt: "傅明远已经提交工单SLA超时排查总结，已关闭。",
            decoy_other_person_closure: "林峰已补齐VIP客服话术脱敏样本初稿。",
            hypothetical_noise: "旧版坐席桌面不再需要维护。",
            days_ago: 4,
        },
        CommitScenario {
            idx: 7, person_id: "per-07", person_name: "程思瑶",
            task_id: "tsk-07", task_title: "发布黑产设备指纹拦截规则V4",
            open_promise: "程思瑶承诺下周一前发布黑产设备指纹拦截规则V4。",
            closed_promise: "程思瑶答应周二前对齐风控误杀申诉工单流程。",
            closure_stmt: "程思瑶已完成风控误杀申诉工单流程对齐并归档。",
            decoy_other_person_closure: "吴浩已发布黑产设备指纹拦截规则V4演示版。",
            hypothetical_noise: "如果黑产更换签名方式再评估新策略。",
            days_ago: 3,
        },
        CommitScenario {
            idx: 8, person_id: "per-08", person_name: "邓启航",
            task_id: "tsk-08", task_title: "输出WASM协同内存泄漏压测数据",
            open_promise: "[邓启航] 我承诺周四前输出WASM协同内存泄漏压测数据。",
            closed_promise: "邓启航答应周一前提交离线草稿合并单测用例。",
            closure_stmt: "邓启航已经提交离线草稿合并单测用例，验收通过。",
            decoy_other_person_closure: "郑杰已输出WASM协同内存泄漏压测数据截图。",
            hypothetical_noise: "表格导出PDF功能已经完成无需重复跟进。",
            days_ago: 5,
        },
        CommitScenario {
            idx: 9, person_id: "per-09", person_name: "韩书瑶",
            task_id: "tsk-09", task_title: "确认欧洲海外仓日终轧账口径",
            open_promise: "请韩书瑶下周五前确认欧洲海外仓日终轧账口径并回复审计。",
            closed_promise: "韩书瑶承诺周三前发送库存预占超时告警阈值。",
            closure_stmt: "韩书瑶已发送库存预占超时告警阈值，已完成配置。",
            decoy_other_person_closure: "马超已确认欧洲海外仓日终轧账口径草案。",
            hypothetical_noise: "倘若新增英国仓再调整分片策略。",
            days_ago: 4,
        },
        CommitScenario {
            idx: 10, person_id: "per-10", person_name: "曹振宇",
            task_id: "tsk-10", task_title: "交付弱网回声消除固件补丁",
            open_promise: "曹振宇答应月底前交付弱网回声消除固件补丁给终端组。",
            closed_promise: "曹振宇承诺周五前发出1080p帧率压测对比报告。",
            closure_stmt: "曹振宇已发完1080p帧率压测对比报告，已完成。",
            decoy_other_person_closure: "杨明已交付弱网回声消除固件补丁测试包。",
            hypothetical_noise: "旧版音频采集驱动已作废。",
            days_ago: 8,
        },
        CommitScenario {
            idx: 11, person_id: "per-11", person_name: "彭若琳",
            task_id: "tsk-11", task_title: "更新供应商违约责任红线模板",
            open_promise: "彭若琳承诺下周三前更新供应商违约责任红线模板给法务。",
            closed_promise: "彭若琳答应周二前核对锦澄律所季度服务结算单。",
            closure_stmt: "彭若琳已核对完成锦澄律所季度服务结算单，已闭环。",
            decoy_other_person_closure: "黄敏已更新供应商违约责任红线模板旧稿。",
            hypothetical_noise: "如果合同模板有修订再通知采购。",
            days_ago: 7,
        },
        CommitScenario {
            idx: 12, person_id: "per-12", person_name: "蒋承泽",
            task_id: "tsk-12", task_title: "补齐DORA变更故障率采集脚本",
            open_promise: "蒋承泽答应本周五前补齐DORA变更故障率采集脚本。",
            closed_promise: "蒋承泽承诺周一前发送构建缓存命中率周报。",
            closure_stmt: "蒋承泽已经发送构建缓存命中率周报，已完成。",
            decoy_other_person_closure: "刘军已补齐DORA变更故障率采集脚本原型。",
            hypothetical_noise: "代码行统计报表已取消不再需要。",
            days_ago: 6,
        },
        CommitScenario {
            idx: 13, person_id: "per-13", person_name: "魏安澜",
            task_id: "tsk-13", task_title: "提交混沌工程断网注入演练清单",
            open_promise: "魏安澜承诺下周四前提交混沌工程断网注入演练清单。",
            closed_promise: "魏安澜答应周三前确认影子库脱敏采样比例。",
            closure_stmt: "魏安澜已确认完影子库脱敏采样比例，验收通过。",
            decoy_other_person_closure: "徐勇已提交混沌工程断网注入演练清单备份。",
            hypothetical_noise: "如果压测资源不足可改至周末。",
            days_ago: 5,
        },
        CommitScenario {
            idx: 14, person_id: "per-14", person_name: "任鸿飞",
            task_id: "tsk-14", task_title: "发送三甲医院影像脱敏合规自查表",
            open_promise: "任鸿飞答应下周五前发送三甲医院影像脱敏合规自查表。",
            closed_promise: "任鸿飞承诺周二前完成DICOM字体遮罩漏检修复。",
            closure_stmt: "任鸿飞已完成DICOM字体遮罩漏检修复并交付测试。",
            decoy_other_person_closure: "胡波已发送三甲医院影像脱敏合规自查表模板。",
            hypothetical_noise: "旧版单机脱敏工具不再需要。",
            days_ago: 4,
        },
    ];

    for cs in &commit_scenarios {
        let open_ts = now_ms - cs.days_ago * DAY_MS;
        let close_ts = open_ts + 2 * DAY_MS;
        let mut tn = mk_seed_node(
            cs.task_id,
            "task",
            cs.task_title,
            &format!("{} {}", cs.open_promise, cs.hypothetical_noise),
            open_ts,
        );
        tn.tags = vec!["待跟进".into()];
        nodes.push(tn);
        edges.push(mk_seed_edge(
            &next_eid("cmt-asg"),
            cs.person_id,
            cs.task_id,
            "assigned_to",
            "负责跟进",
            open_ts,
        ));
        // Earlier meeting containing BOTH open promise and soon-to-be-closed promise
        timelines.push(SeedTimeline {
            id: det_uuid(0x3000 + cs.idx as u128 * 3),
            entry_type: "meeting".into(),
            source_type: "audio".into(),
            title: format!("{}周度行动项同步会", cs.person_name),
            body: format!("{}\n{}\n{}", cs.open_promise, cs.closed_promise, cs.hypothetical_noise),
            occurred_ms: open_ts,
            tags: vec!["语音".into()],
            project_id: Some(format!("p-{:02}", cs.idx)),
            person_ids: vec![cs.person_id.into()],
            todo_status: None,
            source_label: "例会录音".into(),
        });
        // Later closure record (closes closed_promise, PLUS decoy closure by OTHER person!)
        timelines.push(SeedTimeline {
            id: det_uuid(0x3000 + cs.idx as u128 * 3 + 1),
            entry_type: "manual_note".into(),
            source_type: "manual".into(),
            title: format!("{}进度回执更新", cs.person_name),
            body: format!("{}\n{}", cs.closure_stmt, cs.decoy_other_person_closure),
            occurred_ms: close_ts,
            tags: vec!["进度回执".into()],
            project_id: Some(format!("p-{:02}", cs.idx)),
            person_ids: vec![cs.person_id.into()],
            todo_status: None,
            source_label: "工作跟进记录".into(),
        });
    }

    // =========================================================================
    // J. Archived Historical Superseded Nodes (20 archived nodes — MUST NOT leak!)
    // =========================================================================
    for i in 0..20 {
        let mut an = mk_seed_node(
            &format!("arch-old-{i:02}"),
            "decision",
            &format!("已归档废弃方案草案-{i:02}"),
            &format!("早期废弃预算草案 {i}，已被后续终审决议替代并归档。"),
            now_ms - (180 + i as i64 * 5) * DAY_MS,
        );
        an.archived = true;
        nodes.push(an);
    }

    // =========================================================================
    // K. Homonyms + 5 Mega-Hubs + 1,380 Realistic 1-Year Background Office Nodes
    //    + Dense Hub Decoy Edges + 3,400+ Background Edges + 400+ Background Cross-Modal!
    // =========================================================================
    let mut hom1 = mk_seed_node("hom-chen-bj", "person", "陈磊（北京基础架构组）", "负责北京机房容器调度与硬件巡检。", now_ms - 12 * DAY_MS);
    hom1.identity = Some("北京基础架构组 BJ-INFRA".into());
    let mut hom2 = mk_seed_node("hom-chen-sh", "person", "陈磊（上海财务核算组）", "负责上海总部季度成本分摊与税务发票核对。", now_ms - 14 * DAY_MS);
    hom2.identity = Some("上海财务核算组 SH-FIN".into());
    nodes.push(hom1);
    nodes.push(hom2);
    nodes.push(mk_seed_node("hom-lin", "person", "林子轩", "负责客户端构建签名与打包发布。", now_ms - 16 * DAY_MS));
    nodes.push(mk_seed_node("hom-ling", "person", "凌子轩", "负责华东大客户售前演示与POC部署。", now_ms - 17 * DAY_MS));
    nodes.push(mk_seed_node("hom-zhou1", "person", "周明哲", "负责数据安全脱敏规则治理。", now_ms - 18 * DAY_MS));
    nodes.push(mk_seed_node("hom-zhou2", "person", "周明泽", "负责华南仓储硬件扫码枪运维。", now_ms - 19 * DAY_MS));

    let mega_hubs = [
        ("hub-0", "公司基础架构委员会", "每周例行基础设施变更评审组织"),
        ("hub-1", "2026全员季度规划会", "跨部门季度OKR对齐与例会汇总"),
        ("hub-2", "研发质量保障中心", "常规回归测试与发版准入跟踪中心"),
        ("hub-3", "企业信息安全合规组", "季度安全巡检与权限核查工作组"),
        ("hub-4", "企业办公效能中台", "内部行政工单与会议室资源协作平台"),
    ];
    for (hid, htitle, hsum) in mega_hubs {
        let mut hn = mk_seed_node(hid, "topic", htitle, hsum, now_ms - 8 * DAY_MS);
        hn.tags = vec!["工作区".into()];
        nodes.push(hn);
    }

    // Generate 1,380 realistic background nodes across the full 365-day year!
    // Critically: ~480 of them have updated_ms within the last 55 days so older flagship projects
    // (p-10..p-19 at days_ago 78..258) genuinely sit past row 500 in `ORDER BY updated_ms DESC`!
    let bg_depts = ["华东研发", "华北平台", "华南交付", "西南测试", "行政后勤", "财务核算", "人力招聘", "法务合规", "品牌市场", "客户成功", "采购商务", "运维值班"];
    let bg_cats = ["周例会考勤纪要", "常规环境巡检日志", "办公资产盘点清单", "季度培训签到记录", "机房温湿度日报", "内网工单流转记录", "差旅票据归档明细", "测试账号权限复核", "外部访客预约台账", "常规发版检查单"];
    let bg_count = 1380usize;
    for i in 0..bg_count {
        let dept = bg_depts[i % bg_depts.len()];
        let cat = bg_cats[(i / bg_depts.len()) % bg_cats.len()];
        let id = format!("bg-n-{i:04}");
        let kind = match i % 5 {
            0 => "note",
            1 => "topic",
            2 => "event",
            3 => "note",
            _ => "person",
        };
        // First 480 background notes sit within last 55 days (older than 36 days for most so they
        // don't drown out this week's flagship projects, EXCEPT 40 routine notes in last 10 days!)
        let days = if i < 40 {
            1 + (i as i64 % 10)
        } else if i < 480 {
            37 + ((i - 40) as i64 % 32)
        } else {
            69 + ((i - 480) as i64 * 290 / 900)
        };
        let ts = now_ms - days * DAY_MS - (i as i64 % 24) * HOUR_MS;
        let title = if kind == "person" {
            format!("{dept}协作专员-{i:04}")
        } else {
            format!("{dept}{cat}-{i:04}")
        };
        let summary = format!(
            "例行办公档案编号 OOD-{i:04}（{dept}），记录第 {} 期{cat}，无核心架构或重大预算变更。",
            (i % 52) + 1
        );
        let mut bn = mk_seed_node(&id, kind, &title, &summary, ts);
        if days > 65 {
            let (by, bm, _, _, _) = shanghai_parts(ts);
            bn.tags = vec![format!("{by:04}-{bm:02}"), "常规归档".into()];
        }
        nodes.push(bn);
    }

    // Dense Hub Stress Edges: attach 30 noisy decoy edges to flagship projects p-00..p-05
    // AND 20 noisy decoy edges to each bridge seed (br-a-*, br-b-*) AND 3-hop intermediates!
    for p_idx in 0..6 {
        let pid = format!("p-{p_idx:02}");
        for k in 0..30 {
            let decoy = format!("bg-n-{:04}", (p_idx * 40 + k) % bg_count);
            edges.push(mk_seed_edge(
                &next_eid("decoy-flg"),
                &pid,
                &decoy,
                "mentioned_in",
                "提及",
                now_ms - (3 + k as i64) * DAY_MS,
            ));
        }
    }
    for b_idx in 0..10 {
        for k in 0..18 {
            let decoy_a = format!("bg-n-{:04}", (300 + b_idx * 25 + k) % bg_count);
            let decoy_b = format!("bg-n-{:04}", (600 + b_idx * 25 + k) % bg_count);
            edges.push(mk_seed_edge(
                &next_eid("decoy-bra"),
                &format!("br-a-{b_idx}"),
                &decoy_a,
                "related_work",
                "关联",
                now_ms - (5 + k as i64) * DAY_MS,
            ));
            edges.push(mk_seed_edge(
                &next_eid("decoy-brb"),
                &format!("br-b-{b_idx}"),
                &decoy_b,
                "related_work",
                "关联",
                now_ms - (5 + k as i64) * DAY_MS,
            ));
        }
    }
    for h_idx in 0..4 {
        for k in 0..16 {
            let decoy = format!("bg-n-{:04}", (900 + h_idx * 20 + k) % bg_count);
            edges.push(mk_seed_edge(
                &next_eid("decoy-h3"),
                &format!("hp3-{h_idx}-prog"),
                &decoy,
                "mentioned_in",
                "提及",
                now_ms - (6 + k as i64) * DAY_MS,
            ));
        }
    }

    // Mega-hub star edges (5 hubs x 55 edges = 275 edges)
    for h in 0..5 {
        for k in 0..55 {
            let target = format!("bg-n-{:04}", (h * 200 + k * 3) % bg_count);
            edges.push(mk_seed_edge(
                &next_eid("hub"),
                &format!("hub-{h}"),
                &target,
                "related_work",
                "归属",
                now_ms - (10 + k as i64) * DAY_MS,
            ));
        }
    }

    // Fill remaining realistic background graph edges up to 3,850 total edges
    let mut bg_e_i = 0usize;
    while edges.len() < 3850 {
        let a = bg_e_i % bg_count;
        let b = (bg_e_i * 13 + 29) % bg_count;
        if a != b {
            let rel = match bg_e_i % 4 {
                0 => ("related_work", "关联"),
                1 => ("mentioned_in", "提及"),
                2 => ("co_participant", "共参"),
                _ => ("evidence", "依据"),
            };
            edges.push(mk_seed_edge(
                &next_eid("bge"),
                &format!("bg-n-{a:04}"),
                &format!("bg-n-{b:04}"),
                rel.0,
                rel.1,
                now_ms - ((bg_e_i % 340) as i64 + 1) * DAY_MS,
            ));
        }
        bg_e_i += 1;
    }

    // Background Cross-Modal Scale: 390 background timeline entries (300 in last 100 days so
    // older cm-proj-10..14 sit well past row 256!) + 105 background visuals + 70 background bookmarks!
    for i in 0..390 {
        let days = if i < 300 {
            1 + (i as i64 % 95)
        } else {
            100 + ((i - 300) as i64 * 2)
        };
        let ts = now_ms - days * DAY_MS - (i as i64 % 10) * HOUR_MS;
        let (et, st, lbl) = match i % 3 {
            0 => ("meeting", "audio", "例行晨会录音"),
            1 => ("manual_note", "manual", "日常工作备忘"),
            _ => ("screen", "screen", "常规看板截屏"),
        };
        timelines.push(SeedTimeline {
            id: det_uuid(0x5000 + i as u128),
            entry_type: et.into(),
            source_type: st.into(),
            title: format!("例行团队同步记录 TL-{i:03}"),
            body: format!("同步常规排班与内部环境状态 TL-{i:03}，无重大变更或未决争议。"),
            occurred_ms: ts,
            tags: vec!["常规同步".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_label: lbl.into(),
        });
    }
    for i in 0..105 {
        let ts = now_ms - (1 + (i as i64 % 90)) * DAY_MS - (i as i64 % 8) * HOUR_MS;
        visuals.push(SeedVisual {
            event_id: format!("bg-vis-{i:03}"),
            window_label: format!("日常协作窗口-{i:03} · Chrome"),
            visual_summary: format!("常规办公看板列表页面 BG-SCR-{i:03}，展示例行任务卡片状态。"),
            updated_ms: ts,
        });
    }
    for i in 0..70 {
        let ts = now_ms - (1 + (i as i64 % 85)) * DAY_MS;
        bookmarks.push(SeedBookmark {
            id: format!("bg-bm-{i:03}"),
            timeline_entry_id: det_uuid(0x5000 + (i as u128 * 3)),
            offset_ms: 60_000,
            label: format!("常规提醒书签-{i:03}"),
            category: "highlight".into(),
            note: format!("例行晨会一般性备忘记录 BM-{i:03}"),
            created_at: ts,
        });
    }

    CorpusData {
        nodes,
        edges,
        timelines,
        visuals,
        bookmarks,
        hist_m1: (y1, m1),
        hist_m2: (y2, m2),
        hist_m3: (y3, m3),
        prev_year,
    }
}

// =============================================================================
// 4. Bulk SQLite Seeding Helpers (100% Isolated Temp Profile)
// =============================================================================

fn hash_str(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

fn seed_nodes_and_archives(root: &DesktopRoot, corpus: &CorpusData) {
    let writer = root.profile().storage().module_writer("KBG").unwrap();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
    writer
        .command(
            &CommandSpec {
                idempotency_key: "bench-seed-nodes-v1".into(),
                input_hash: hash_str("bench-seed-nodes-v1"),
                epochs: epochs.clone(),
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                for n in &corpus.nodes {
                    let tags_json = serde_json::to_string(&n.tags).unwrap();
                    let aliases_json = serde_json::to_string(&n.aliases).unwrap();
                    tx.execute(
                        "INSERT INTO kbg_nodes(id,kind,title,summary,tags_json,aliases_json,project_id,role,identity,verified,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,'[]',?11,?11,0)",
                        rusqlite::params![
                            n.id, n.kind, n.title, n.summary, tags_json, aliases_json,
                            n.project_id, n.role, n.identity, n.origin, n.updated_ms
                        ],
                    )?;
                    if n.archived {
                        tx.execute(
                            "INSERT INTO kbg_archives(target_kind,target_id,archived,archived_at,archive_bucket,archive_reason,updated_ms)
                             VALUES('node',?1,1,'2026-01-01','superseded','bench_archived',?2)",
                            rusqlite::params![n.id, n.updated_ms],
                        )?;
                    }
                }
                Ok(json!({"nodes": corpus.nodes.len()}))
            },
        )
        .expect("seed nodes failed");
}

fn seed_edges(root: &DesktopRoot, corpus: &CorpusData) {
    let writer = root.profile().storage().module_writer("KBG").unwrap();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
    writer
        .command(
            &CommandSpec {
                idempotency_key: "bench-seed-edges-v1".into(),
                input_hash: hash_str("bench-seed-edges-v1"),
                epochs,
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                for e in &corpus.edges {
                    tx.execute(
                        "INSERT INTO kbg_edges(id,from_id,to_id,relation,relation_label,note,origin,evidence_json,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,?5,NULL,'manual','[]',?6,?6,0)",
                        rusqlite::params![e.id, e.from_id, e.to_id, e.relation, e.relation_label, e.updated_ms],
                    )?;
                }
                Ok(json!({"edges": corpus.edges.len()}))
            },
        )
        .expect("seed edges failed");
}

fn seed_cross_modal(root: &DesktopRoot, corpus: &CorpusData) {
    let kbg_writer = root.profile().storage().module_writer("KBG").unwrap();
    let epochs = root.profile().policy().cache_stamp().unwrap().epochs;
    kbg_writer
        .command(
            &CommandSpec {
                idempotency_key: "bench-seed-cm-kbg-v1".into(),
                input_hash: hash_str("bench-seed-cm-kbg-v1"),
                epochs: epochs.clone(),
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                for t in &corpus.timelines {
                    let (_, _, _, date_s, time_s) = shanghai_parts(t.occurred_ms);
                    let tags_json = serde_json::to_string(&t.tags).unwrap();
                    let pids_json = serde_json::to_string(&t.person_ids).unwrap();
                    tx.execute(
                        "INSERT INTO kbg_timeline_entries(id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,NULL,?13,NULL,?8,?8,0)",
                        rusqlite::params![
                            t.id, t.entry_type, t.source_type, t.title, t.body, date_s, time_s,
                            t.occurred_ms, tags_json, t.project_id, pids_json, t.todo_status, t.source_label
                        ],
                    )?;
                }
                for b in &corpus.bookmarks {
                    tx.execute(
                        "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
                         VALUES(?1,NULL,?2,?3,?4,?5,?6,?7)",
                        rusqlite::params![
                            b.id, b.timeline_entry_id, b.offset_ms, b.label, b.category, b.note, b.created_at
                        ],
                    )?;
                }
                Ok(json!({"timelines": corpus.timelines.len(), "bookmarks": corpus.bookmarks.len()}))
            },
        )
        .expect("seed cross-modal kbg failed");

    let pcp_writer = root.profile().storage().module_writer("PCP").unwrap();
    let epochs2 = root.profile().policy().cache_stamp().unwrap().epochs;
    pcp_writer
        .command(
            &CommandSpec {
                idempotency_key: "bench-seed-cm-pcp-v1".into(),
                input_hash: hash_str("bench-seed-cm-pcp-v1"),
                epochs: epochs2,
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                for v in &corpus.visuals {
                    tx.execute(
                        "INSERT INTO pcp_event_visuals(event_id,keyframe_rel,visual_summary,visual_model,visual_status,window_label,updated_ms)
                         VALUES(?1,NULL,?2,'ocr-local','ready',?3,?4)",
                        rusqlite::params![v.event_id, v.visual_summary, v.window_label, v.updated_ms],
                    )?;
                }
                Ok(json!({"visuals": corpus.visuals.len()}))
            },
        )
        .expect("seed cross-modal pcp failed");
}

fn ensure_all_nodes_indexed(root: &DesktopRoot, bridge: &BridgeClient, expected_active: usize) {
    for _ in 0..20 {
        let indexed: i64 = root
            .profile()
            .storage()
            .read_view()
            .query(|db| db.query_row("SELECT COUNT(*) FROM kbg_node_index_state", [], |r| r.get(0)))
            .unwrap();
        if indexed as usize >= expected_active {
            return;
        }
        let _ = bridge.query_kg("沧澜跨境清算引擎", 1, 5);
    }
    let final_cnt: i64 = root
        .profile()
        .storage()
        .read_view()
        .query(|db| db.query_row("SELECT COUNT(*) FROM kbg_node_index_state", [], |r| r.get(0)))
        .unwrap();
    assert_eq!(
        final_cnt as usize, expected_active,
        "index warmup did not cover all active nodes ({final_cnt} vs {expected_active})"
    );
}

// =============================================================================
// 5. 225 Zero-Leakage OOD Queries Stratified Across 12 Office Categories
// =============================================================================

#[derive(Clone)]
enum AuxCheck {
    None,
    /// Expect `nodes[rank]` (or expected target) to have `graph_bridge == true`
    ExpectBridge(String),
    /// Comparative: expect ALL listed node IDs inside Top-3
    ExpectAllInTop3(Vec<String>),
    /// Long-doc snippet fidelity: target node summary <= 600 chars AND contains ALL substrings
    ExpectSummaryContains { node_id: String, needles: Vec<String> },
    /// Cross-modal synthesis: expect required modalities & fact substring inside cross_modal_evidence
    ExpectCrossModal { modalities: Vec<String>, fact_substr: String },
    /// Temporal recency: Top-5 must NOT contain any `hist-*` node
    ExpectNoHistoricalInTop5,
    /// Decision evolution / contradiction / retraction check
    ExpectEvolution { status: String, value_substr: String },
    /// Open commitment check: expected substring present, forbidden substrings absent
    ExpectCommitment { must_contain: String, owner: String, must_not_contain: Vec<String> },
    /// Executive synthesis: Top-10 has >= 3 distinct active recent project/decision/task nodes and 0 `hist-*`
    ExpectBroadSynthesis,
}

#[derive(Clone)]
struct EvalQuery {
    id: String,
    category: &'static str,
    query: String,
    /// Empty => adversarial unanswerable negative trap (Cat 12)!
    expected_primary: Vec<String>,
    /// Optional secondary relevant IDs for graded nDCG@5 (rel=1)
    expected_secondary: Vec<String>,
    aux: AuxCheck,
    /// Whether this query tests cross-modal / graph features (for diagnostic clarity)
    #[allow(dead_code)]
    notes: &'static str,
}

fn q_pos(
    id: &str,
    cat: &'static str,
    query: impl Into<String>,
    primary: &[&str],
    secondary: &[&str],
    aux: AuxCheck,
    notes: &'static str,
) -> EvalQuery {
    EvalQuery {
        id: id.into(),
        category: cat,
        query: query.into(),
        expected_primary: primary.iter().map(|s| (*s).to_owned()).collect(),
        expected_secondary: secondary.iter().map(|s| (*s).to_owned()).collect(),
        aux,
        notes,
    }
}

fn q_neg(id: &str, query: impl Into<String>, notes: &'static str) -> EvalQuery {
    EvalQuery {
        id: id.into(),
        category: "Cat12-AdversarialTraps",
        query: query.into(),
        expected_primary: vec![],
        expected_secondary: vec![],
        aux: AuxCheck::None,
        notes,
    }
}

fn build_225_ood_queries(corpus: &CorpusData) -> Vec<EvalQuery> {
    let mut qs: Vec<EvalQuery> = Vec::with_capacity(230);
    let (y1, m1) = corpus.hist_m1;
    let (y2, m2) = corpus.hist_m2;
    let (y3, m3) = corpus.hist_m3;
    let py = corpus.prev_year;

    // -------------------------------------------------------------------------
    // Cat 01: Direct Entity & Attribute Recall (20 queries: 10 recent + 10 older!)
    // -------------------------------------------------------------------------
    let cat1 = "Cat01-DirectEntity";
    qs.push(q_pos("C01-01", cat1, "沧澜跨境清算引擎的年度经费和停机窗口上限是多少？", &["p-00"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-02", cat1, "扶桑实时推荐中台在线推理P99延迟和算力预算", &["p-01"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-03", cat1, "紫微工业物联网底座的供应商和维保有效期", &["p-02"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-04", cat1, "青冥零信任身份中枢的合规等级和总预算", &["p-03"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-05", cat1, "云汐智能履约调度合作物流承运商和履约时效", &["p-04"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-06", cat1, "太阿多云成本治理年度节省了多少云开支？", &["p-05"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-07", cat1, "白泽智能客服工作台VIP工单首响SLA是多少秒？", &["p-06"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-08", cat1, "玄穹实时风控决策树欺诈拦截召回率和单笔耗时", &["p-07"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-09", cat1, "灵犀文档协同引擎最多支持多少人同时在线编辑？", &["p-08"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-10", cat1, "瀚海全球库存账本每分钟支持多少次库存预占？", &["p-09"], &[], AuxCheck::None, "recent"));
    qs.push(q_pos("C01-11", cat1, "凌波低延迟音视频网关弱网抗丢包比例和端到端延迟", &["p-10"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-12", cat1, "墨轩合同智能审校合作的律师事务所是哪家？", &["p-11"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-13", cat1, "瑶光研发效能度量将平均发布前置时间缩短了多少？", &["p-12"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-14", cat1, "惊蛰自动化压测平台核准预算和仿真流量峰值", &["p-13"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-15", cat1, "栖霞医疗影像脱敏准确率达到了多少？", &["p-14"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-16", cat1, "御风跨境税务合规对接的税务顾问机构是谁？", &["p-15"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-17", cat1, "观澜数据血缘图谱覆盖了多少张数仓表？", &["p-16"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-18", cat1, "听涛边缘算力调度单节点闲时功耗降至多少瓦？", &["p-17"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-19", cat1, "问鼎核心账务重塑日终轧账时间和改造经费", &["p-18"], &[], AuxCheck::None, "older"));
    qs.push(q_pos("C01-20", cat1, "朝露隐私合规审计第三方审计机构是哪家？", &["p-19"], &[], AuxCheck::None, "older"));

    // -------------------------------------------------------------------------
    // Cat 02: Messy Spoken ASR Queries with Fillers & Mandarin Homophones / Fuzzy-Pinyin (20)
    // (10 recent nodes + 10 OLDER nodes ranked > 450 by updated_ms!)
    // -------------------------------------------------------------------------
    let cat2 = "Cat02-NoisyASR-Phonetic";
    qs.push(q_pos("C02-01", cat2, "嗯那个就是沧兰跨境清算引擎停机窗口怎么控制的", &["p-00"], &[], AuxCheck::None, "recent-homo"));
    qs.push(q_pos("C02-02", cat2, "呃然后呢扶商实时推荐中台的算力预算多少来着", &["p-01"], &[], AuxCheck::None, "recent-fuzzy-sh/s"));
    qs.push(q_pos("C02-03", cat2, "其实吧紫薇工业物联网底座供应商叫啥名字啊", &["p-02"], &[], AuxCheck::None, "recent-homo"));
    qs.push(q_pos("C02-04", cat2, "嗯那个青明零信任身份中枢单点登录耗时多少", &["p-03"], &[], AuxCheck::None, "recent-homo"));
    qs.push(q_pos("C02-05", cat2, "呃那个云西智能履约调度合作物流是哪家", &["p-04"], &[], AuxCheck::None, "recent-homo"));
    qs.push(q_pos("C02-06", cat2, "就是说陆景传平时负责什么核心架构工作", &["per-00"], &[], AuxCheck::None, "recent-person-homo"));
    qs.push(q_pos("C02-07", cat2, "嗯谢清兰负责哪个推荐项目的压测签字", &["per-01"], &[], AuxCheck::None, "recent-person-homo"));
    qs.push(q_pos("C02-08", cat2, "那个唐一飞统筹哪个物联网固件灰度啊", &["per-02"], &[], AuxCheck::None, "recent-person-homo"));
    qs.push(q_pos("C02-09", cat2, "呃宋晚晴主责什么联邦认证与审计", &["per-03"], &[], AuxCheck::None, "recent-person-homo"));
    qs.push(q_pos("C02-10", cat2, "就是那个玄穷实时风控决策树误杀率控制多少", &["p-07"], &[], AuxCheck::None, "recent-homo"));
    // Older nodes (days_ago 78..258 -> rank > 450 in kbg_nodes ORDER BY updated_ms DESC!)
    qs.push(q_pos("C02-11", cat2, "嗯那个凌博低延迟音视频网关抗丢包多少啊", &["p-10"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-12", cat2, "呃墨宣合同智能审校合作的律所叫什么", &["p-11"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-13", cat2, "然后呢摇光研发效能度量指标有哪些", &["p-12"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-14", cat2, "嗯那个惊哲自动化压测平台核准预算多少", &["p-13"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-15", cat2, "其实吧栖夏医疗影像脱敏通过哪家验收", &["p-14"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-16", cat2, "呃御峰跨境税务合规顾问机构是哪个", &["p-15"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-17", cat2, "就是说观兰数据血缘图谱覆盖多少表", &["p-16"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-18", cat2, "嗯听陶边缘算力调度单节点功耗多少", &["p-17"], &[], AuxCheck::None, "older-homo-gt256"));
    qs.push(q_pos("C02-19", cat2, "那个彭若林负责什么法务条款审核项目", &["per-11"], &[], AuxCheck::None, "older-person-gt256"));
    qs.push(q_pos("C02-20", cat2, "呃谭景星统筹什么核心账务分片迁移", &["per-18"], &[], AuxCheck::None, "older-person-fuzzy-gt256"));

    // -------------------------------------------------------------------------
    // Cat 03: Bilingual CN/EN Code-Switching & Tech Acronyms (20 queries)
    // -------------------------------------------------------------------------
    let cat3 = "Cat03-Bilingual-CodeSwitch";
    qs.push(q_pos("C03-01", cat3, "Meridian 的日均结算峰值和停机窗口", &["p-00"], &[], AuxCheck::None, "en-alias"));
    qs.push(q_pos("C03-02", cat3, "clearing ledger 多币种实时清算方案", &["p-00"], &[], AuxCheck::None, "camelcase-split"));
    qs.push(q_pos("C03-03", cat3, "Kestrel 中台 stream aggregator 和 HNSW 索引延迟", &["p-01"], &[], AuxCheck::None, "alias+acronym"));
    qs.push(q_pos("C03-04", cat3, "Valence 项目的 telemetry ingest 与 edge sync daemon", &["p-02"], &[], AuxCheck::None, "snake+kebab"));
    qs.push(q_pos("C03-05", cat3, "AegisIAM token broker 如何支持 OIDC 和 SAML 鉴权？", &["p-03"], &[], AuxCheck::None, "kebab+acronyms"));
    qs.push(q_pos("C03-06", cat3, "Boreal 履约调度 WASM 沙箱规则与承运商", &["p-04"], &[], AuxCheck::None, "alias+wasm"));
    qs.push(q_pos("C03-07", cat3, "Cobalt 成本治理 quota enforcer 和 billing hook 节省了多少钱？", &["p-05"], &[], AuxCheck::None, "snake+camel"));
    qs.push(q_pos("C03-08", cat3, "Solstice 客服工作台 GraphQL 视图和 SLA", &["p-06"], &[], AuxCheck::None, "alias+graphql"));
    qs.push(q_pos("C03-09", cat3, "Vanguard 风控 risk scorer v3 和 Flink 实时计算耗时", &["p-07"], &[], AuxCheck::None, "kebab+flink"));
    qs.push(q_pos("C03-10", cat3, "Zephyr 协同引擎 Rust WASM CRDT 同步抖动", &["p-08"], &[], AuxCheck::None, "alias+crdt"));
    qs.push(q_pos("C03-11", cat3, "Helios 海外仓 invoice reconciler 对账防超卖", &["p-09"], &[], AuxCheck::None, "camel-split"));
    qs.push(q_pos("C03-12", cat3, "RippleRTC 的 WebRTC 和 C++20 SIMD 编解码延迟", &["p-10"], &[], AuxCheck::None, "cpp+webrtc"));
    qs.push(q_pos("C03-13", cat3, "QuillCheck 合同审校条款召回率", &["p-11"], &[], AuxCheck::None, "en-alias-old"));
    qs.push(q_pos("C03-14", cat3, "LumenOps 采集的 DORA 指标和发布前置时间", &["p-12"], &[], AuxCheck::None, "dora-old"));
    qs.push(q_pos("C03-15", cat3, "Sanctuary 项目 consent vault 与 DICOM 脱敏准确率", &["p-14"], &[], AuxCheck::None, "camel+dicom"));
    qs.push(q_pos("C03-16", cat3, "TradeShield 欧盟 VAT 清关申报差错率", &["p-15"], &[], AuxCheck::None, "vat-old"));
    qs.push(q_pos("C03-17", cat3, "LineageMap 的 CDC 与 SQL AST 血缘影响分析", &["p-16"], &[], AuxCheck::None, "cdc+ast"));
    qs.push(q_pos("C03-18", cat3, "TideGrid 边缘容器编排 K8s 与 LoRA 模型热切换", &["p-17"], &[], AuxCheck::None, "k8s+lora"));
    qs.push(q_pos("C03-19", cat3, "Marcus Lu 负责什么核心双活演练？", &["per-00"], &["p-00"], AuxCheck::None, "en-person-alias"));
    qs.push(q_pos("C03-20", cat3, "Clara Xie 主导哪个向量索引优化项目？", &["per-01"], &["p-01"], AuxCheck::None, "en-person-alias"));

    // -------------------------------------------------------------------------
    // Cat 04: 2-Hop & 3-Hop Relational / Owner / Dependency Chains (20 queries)
    // -------------------------------------------------------------------------
    let cat4 = "Cat04-MultiHop-2&3Hop";
    // 12 two-hop queries (under 30 noisy decoy hub edges per project!)
    qs.push(q_pos("C04-01", cat4, "陆景川负责的沧澜跨境清算项目依赖什么底层基础设施？", &["inf-00"], &["p-00"], AuxCheck::None, "2hop-dep-hub"));
    qs.push(q_pos("C04-02", cat4, "钱塘金融专线关联哪位负责人？", &["per-00"], &["p-00"], AuxCheck::None, "2hop-owner-hub"));
    qs.push(q_pos("C04-03", cat4, "谢清岚负责的扶桑推荐项目依赖什么底层集群？", &["inf-01"], &["p-01"], AuxCheck::None, "2hop-dep-hub"));
    qs.push(q_pos("C04-04", cat4, "松江特征向量集群关联哪位负责人？", &["per-01"], &["p-01"], AuxCheck::None, "2hop-owner-hub"));
    qs.push(q_pos("C04-05", cat4, "唐逸飞负责的紫微物联项目依赖什么底层基础设施？", &["inf-02"], &["p-02"], AuxCheck::None, "2hop-dep-hub"));
    qs.push(q_pos("C04-06", cat4, "太湖边缘网关群关联哪位负责人？", &["per-02"], &["p-02"], AuxCheck::None, "2hop-owner-hub"));
    qs.push(q_pos("C04-07", cat4, "宋婉清负责的青冥身份中枢依赖什么底层基础设施？", &["inf-03"], &["p-03"], AuxCheck::None, "2hop-dep-hub"));
    qs.push(q_pos("C04-08", cat4, "华山国密硬件集群关联哪位负责人？", &["per-03"], &["p-03"], AuxCheck::None, "2hop-owner-hub"));
    qs.push(q_pos("C04-09", cat4, "叶知秋负责的云汐履约项目依赖什么底层基础设施？", &["inf-04"], &["p-04"], AuxCheck::None, "2hop-dep-hub"));
    qs.push(q_pos("C04-10", cat4, "嘉兴分拨算力节点关联哪位负责人？", &["per-04"], &["p-04"], AuxCheck::None, "2hop-owner-hub"));
    qs.push(q_pos("C04-11", cat4, "许嘉禾负责的太阿成本项目依赖什么底层基础设施？", &["inf-05"], &["p-05"], AuxCheck::None, "2hop-dep-hub"));
    qs.push(q_pos("C04-12", cat4, "账单明细数仓关联哪位负责人？", &["per-05"], &["p-05"], AuxCheck::None, "2hop-owner-hub"));
    // 8 true 3-hop queries (`Person -> Project -> MiddlewareService -> BareMetalCluster`)!
    qs.push(q_pos("C04-13", cat4, "高明远负责的链路最终依赖什么底层裸金属容灾池？", &["hp3-0-bm"], &["hp3-0-svc", "hp3-0-prog"], AuxCheck::None, "3hop-fwd"));
    qs.push(q_pos("C04-14", cat4, "华南裸金属容灾池向上追溯由哪位负责人主导？", &["hp3-0-per"], &["hp3-0-prog"], AuxCheck::None, "3hop-rev"));
    qs.push(q_pos("C04-15", cat4, "林书瑶负责的经纬结算链路最终依赖什么底层专线？", &["hp3-1-bm"], &["hp3-1-svc", "hp3-1-prog"], AuxCheck::None, "3hop-fwd"));
    qs.push(q_pos("C04-16", cat4, "法兰克福低延时专线向上追溯关联哪位负责人？", &["hp3-1-per"], &["hp3-1-prog"], AuxCheck::None, "3hop-rev"));
    qs.push(q_pos("C04-17", cat4, "赵启明负责的穹顶态势链路最终依赖什么底层网卡群？", &["hp3-2-bm"], &["hp3-2-svc", "hp3-2-prog"], AuxCheck::None, "3hop-fwd"));
    qs.push(q_pos("C04-18", cat4, "eBPF内核旁路网卡群向上关联哪位总负责人？", &["hp3-2-per"], &["hp3-2-prog"], AuxCheck::None, "3hop-rev"));
    qs.push(q_pos("C04-19", cat4, "夏知宁负责的方舟知识库最终依赖什么底层算力池？", &["hp3-3-bm"], &["hp3-3-svc", "hp3-3-prog"], AuxCheck::None, "3hop-fwd"));
    qs.push(q_pos("C04-20", cat4, "华北异构向量算力池向上关联哪位负责人？", &["hp3-3-per"], &["hp3-3-prog"], AuxCheck::None, "3hop-rev"));

    // -------------------------------------------------------------------------
    // Cat 05: Multi-Seed Entity Bridge & Comparative Multi-Entity (20 queries)
    // -------------------------------------------------------------------------
    let cat5 = "Cat05-Bridge&Comparative";
    let br_pairs = [
        ("孟子恒", "苏州超算冷备站", "br-p-0"),
        ("乔婉如", "北斗海事卫星网关", "br-p-1"),
        ("袁志豪", "国家电网能耗接口", "br-p-2"),
        ("杜若兰", "协和脱敏病历总线", "br-p-3"),
        ("方景澄", "高精三维实景底座", "br-p-4"),
        ("石明轩", "气象雷达格点服务", "br-p-5"),
        ("贺清音", "蓝牙低温探头集群", "br-p-6"),
        ("白承安", "流域水文监测站网", "br-p-7"),
        ("雷振邦", "城市空域微气象网", "br-p-8"),
        ("温知夏", "多光谱遥感卫星池", "br-p-9"),
    ];
    for (i, (a, b, bp)) in br_pairs.iter().enumerate() {
        qs.push(q_pos(
            &format!("C05-{:02}", i + 1),
            cat5,
            format!("{a}和{b}通过哪个核心项目关联？"),
            &[bp],
            &[],
            AuxCheck::ExpectBridge((*bp).into()),
            "entity-bridge",
        ));
    }
    let cmp_q_specs = [
        ("对比华东冷链调度系统和华南冷链调度系统的架构与预算差异", "cmp-c-0", "cmp-v-0"),
        ("对比极速广告竞价引擎和稳健品牌投放引擎的架构与预算差异", "cmp-c-1", "cmp-v-1"),
        ("对比星耀车载语音助手和皓月座舱视觉交互的功能与预算差异", "cmp-c-2", "cmp-v-2"),
        ("对比磐石自研对象存储和清风多云归档网关的成本与预算差异", "cmp-c-3", "cmp-v-3"),
        ("对比天鹰实时反作弊平台和猎隼离线归因分析的方案与预算差异", "cmp-c-4", "cmp-v-4"),
        ("对比云梯自研配置中心和轻舟灰度发布网关的能力与预算差异", "cmp-c-5", "cmp-v-5"),
        ("对比苍穹工业数字孪生和灵境车间能耗看板的架构与预算差异", "cmp-c-6", "cmp-v-6"),
        ("对比明镜代码安全扫描和止水依赖供应链审计的范围与预算差异", "cmp-c-7", "cmp-v-7"),
        ("对比飞燕智能排班引擎和雨燕门店巡检助手的功能与预算差异", "cmp-c-8", "cmp-v-8"),
        ("对比星链跨境支付通道和海桥本地钱包清分的费率与预算差异", "cmp-c-9", "cmp-v-9"),
    ];
    for (i, (q, concise_id, verbose_id)) in cmp_q_specs.iter().enumerate() {
        qs.push(q_pos(
            &format!("C05-{:02}", 11 + i),
            cat5,
            *q,
            &[verbose_id, concise_id],
            &[],
            AuxCheck::ExpectAllInTop3(vec![(*concise_id).into(), (*verbose_id).into()]),
            "comparative-dual",
        ));
    }

    // -------------------------------------------------------------------------
    // Cat 06: Long-Document (15k–20k chars) Deep-Offset & Dual-Needle Recall (15)
    // -------------------------------------------------------------------------
    let cat6 = "Cat06-LongDoc17k-Needle";
    let ld_queries: [(&str, &str, &str, Vec<&str>, &'static str); 15] = [
        ("C06-01", "北辰图计算引擎的终审预算和签字验收人是谁？", "ld15-00", vec!["430万元", "周明远"], "deep-single"),
        ("C06-02", "瑶池时序数据库升级维护窗口和回滚责任人", "ld15-01", vec!["02:30", "沈思齐"], "deep-single"),
        ("C06-03", "玄铁硬件加密卡首批采购数量和供应商是谁？", "ld15-02", vec!["48张", "华芯微电子科技"], "deep-single"),
        ("C06-04", "沧溟跨洋专线合同到期日和续签折扣是多少？", "ld15-03", vec!["2027-03-15", "七八折"], "deep-single"),
        ("C06-05", "青鸾实时特征商店每日特征回填触发时间和维护人", "ld15-04", vec!["03:15", "郭嘉诚"], "deep-single"),
        ("C06-06", "飞星大模型推理网关核准经费和合规评审编号", "ld15-05", vec!["680万元", "SEC-8842"], "deep-single"),
        ("C06-07", "玉衡金融级消息队列灰度切流上线日期和验收负责人", "ld15-06", vec!["2026-10-18", "马骏驰"], "deep-single"),
        ("C06-08", "惊鸿移动端离线同步协议的密钥交换算法和审计机构", "ld15-07", vec!["X25519", "安恒测评中心"], "deep-single"),
        // 7 Dual-Needle queries (Needle A at ~char 4,800 AND Needle B at ~char 14,500!)
        ("C06-09", "长空低代码表单引擎脚本超时上限以及年度授权报价和对接客户", "ld15-08", vec!["300ms", "128万元", "华泰制造集团"], "dual-needle"),
        ("C06-10", "凌绝实时视频质检系统缺陷检出率和现场交付经理", "ld15-09", vec!["99.4%", "罗文涛"], "dual-needle"),
        ("C06-11", "灵雀企业邮箱防钓鱼网关沙箱引爆耗时和法定归档留存周期", "ld15-10", vec!["14秒", "7年"], "dual-needle"),
        ("C06-12", "踏雪分布式任务调度时钟漂移容忍上限和灾备演练总指挥", "ld15-11", vec!["25ms", "梁浩宇"], "dual-needle"),
        ("C06-13", "问月生物信息比对流水线SIMD加速比和超算采购经费", "ld15-12", vec!["6.8倍", "275万元"], "dual-needle"),
        ("C06-14", "听雨智能客服质检情绪识别准确率和主责运营经理", "ld15-13", vec!["93.8%", "林宛如"], "dual-needle"),
        ("C06-15", "御宸研发密钥托管平台临时凭证有效期和渗透复测费用", "ld15-14", vec!["15分钟", "85万元"], "dual-needle"),
    ];
    for (qid, q, nid, needles, note) in ld_queries {
        qs.push(q_pos(
            qid,
            cat6,
            q,
            &[nid],
            &[],
            AuxCheck::ExpectSummaryContains {
                node_id: nid.into(),
                needles: needles.into_iter().map(str::to_owned).collect(),
            },
            note,
        ));
    }

    // -------------------------------------------------------------------------
    // Cat 07: Cross-Modal Voice + Screen OCR + Doc Synthesis (15: 10 recent + 5 older >256!)
    // -------------------------------------------------------------------------
    let cat7 = "Cat07-CrossModalSynthesis";
    let cm_qs: [(&str, &str, &str, &str, &'static str); 15] = [
        ("C07-01", "银汉边缘加速网络的路由拍板结论和屏幕首包延迟报价指标", "cm-proj-00", "18.6ms", "cm-recent"),
        ("C07-02", "苍狼日志安全分析台的误报率要求和屏幕拦截耗时压缩比", "cm-proj-01", "7.3ms", "cm-recent"),
        ("C07-03", "素问智能审方引擎的儿科规则结论和屏幕审方灵敏度指标", "cm-proj-02", "99.3%", "cm-recent"),
        ("C07-04", "赤骥车联网远程诊断的告警推送结论和屏幕电芯压差阈值", "cm-proj-03", "45mV", "cm-recent"),
        ("C07-05", "青禾农业气象险定价的试点计划和屏幕综合赔付率降水量阈值", "cm-proj-04", "64.2%", "cm-recent"),
        ("C07-06", "星穹卫星遥感解译平台的去云方案和屏幕图斑IoU精度指标", "cm-proj-05", "88.7%", "cm-recent"),
        ("C07-07", "瀚文企业知识问答助手的拒答规则和屏幕引用忠实度幻觉率", "cm-proj-06", "97.6%", "cm-recent"),
        ("C07-08", "惊澜海上风电运维平台的登塔安全红线和屏幕轴承预警准确率", "cm-proj-07", "94.1%", "cm-recent"),
        ("C07-09", "玄鹿智能招采评标助手的股权冲突要求和屏幕报价偏离阈值", "cm-proj-08", "18%", "cm-recent"),
        ("C07-10", "玉兔仓库AGV集群调度的防死锁算法和屏幕同场调度小车数量", "cm-proj-09", "1050台", "cm-recent"),
        // 5 OLDER cross-modal episodes (beyond 256 newest timeline entries & 96 visuals!)
        ("C07-11", "长河电力现货交易辅助的模型结论和屏幕电价MAPE误差收益", "cm-proj-10", "5.8%", "cm-older-gt256"),
        ("C07-12", "听泉城市供水管网漏损的定位精度要求和屏幕产销差率节水量", "cm-proj-11", "8.9%", "cm-older-gt256"),
        ("C07-13", "丹青纺织布匹AI验布机的拷机验证结果和屏幕走布速度漏检率", "cm-proj-12", "0.15%", "cm-older-gt256"),
        ("C07-14", "凌雪冷链医药GSP追溯的药监导出要求和屏幕超温响应合规率", "cm-proj-13", "99.96%", "cm-older-gt256"),
        ("C07-15", "飞羽航空货运舱位优化的急件规则和屏幕载运率提升单班收益", "cm-proj-14", "6.4%", "cm-older-gt256"),
    ];
    for (qid, q, pid, fact, note) in cm_qs {
        qs.push(q_pos(
            qid,
            cat7,
            q,
            &[pid],
            &[],
            AuxCheck::ExpectCrossModal {
                modalities: vec!["voice".into(), "screen".into()],
                fact_substr: fact.into(),
            },
            note,
        ));
    }

    // -------------------------------------------------------------------------
    // Cat 08: Temporal Recency vs Explicit Historical Disambiguation (15 queries)
    // -------------------------------------------------------------------------
    let cat8 = "Cat08-TemporalDisambig";
    // 6 Recency queries (must hit recent active work AND exclude hist-*!)
    qs.push(q_pos("C08-01", cat8, "近一月推进了哪些核心项目？", &["p-00", "p-01", "p-02", "tmp-rec-drill"], &[], AuxCheck::ExpectNoHistoricalInTop5, "recency-broad"));
    qs.push(q_pos("C08-02", cat8, "最近两周正在推进什么重点工作？", &["p-00", "p-01", "tmp-rec-drill", "tmp-ticket-20250418"], &[], AuxCheck::ExpectNoHistoricalInTop5, "recency-broad"));
    qs.push(q_pos("C08-03", cat8, "过去三个月内推进的核心项目进展", &["p-00", "p-01", "p-02", "tmp-rec-drill"], &[], AuxCheck::ExpectNoHistoricalInTop5, "recency-duration-3m"));
    qs.push(q_pos("C08-04", cat8, "近期工单 20250418 排障进展如何？", &["tmp-ticket-20250418"], &[], AuxCheck::ExpectNoHistoricalInTop5, "recency-ticket-id"));
    qs.push(q_pos("C08-05", cat8, "近期沧澜跨境清算引擎的最新方案是什么？", &["p-00"], &[], AuxCheck::ExpectNoHistoricalInTop5, "recency-vs-hist-same-proj"));
    qs.push(q_pos("C08-06", cat8, "本周异地双活切流演练专项安排", &["tmp-rec-drill"], &[], AuxCheck::ExpectNoHistoricalInTop5, "recency-targeted"));
    // 9 Explicit Historical period queries (broad month queries accept any real non-bg project/decision from that calendar month)
    let month_projects = |ty: i32, tm: u32| -> Vec<String> {
        corpus
            .nodes
            .iter()
            .filter(|n| {
                !n.archived
                    && !n.id.starts_with("bg-")
                    && matches!(n.kind.as_str(), "project" | "decision" | "event")
                    && {
                        let (ny, nm, _, _, _) = shanghai_parts(n.updated_ms);
                        ny == ty && nm == tm
                    }
            })
            .map(|n| n.id.clone())
            .collect()
    };
    let m1_ids = month_projects(y1, m1);
    let m1_refs: Vec<&str> = m1_ids.iter().map(String::as_str).collect();
    let m2_ids = month_projects(y2, m2);
    let m2_refs: Vec<&str> = m2_ids.iter().map(String::as_str).collect();
    let m3_ids = month_projects(y3, m3);
    let m3_refs: Vec<&str> = m3_ids.iter().map(String::as_str).collect();
    qs.push(q_pos("C08-07", cat8, format!("{y1}年{m1}月做了什么工作？"), &m1_refs, &[], AuxCheck::None, "hist-ym1"));
    qs.push(q_pos("C08-08", cat8, format!("{y1}年{m1}月旧版缓存集群下线情况"), &["hist-m1-a"], &[], AuxCheck::None, "hist-ym1-topic"));
    qs.push(q_pos("C08-09", cat8, format!("{y2}年{m2}月推进了哪些项目？"), &m2_refs, &[], AuxCheck::None, "hist-ym2"));
    qs.push(q_pos("C08-10", cat8, format!("{y2}年{m2}月沧澜清算初版方案做了什么？"), &["hist-m2-a"], &[], AuxCheck::None, "hist-ym2-same-proj"));
    qs.push(q_pos("C08-11", cat8, format!("{y3}年{m3}月完成了哪些工作？"), &m3_refs, &[], AuxCheck::None, "hist-ym3"));
    qs.push(q_pos("C08-12", cat8, format!("{y3}年{m3}月老旧机房搬迁复盘结果"), &["hist-m3-a"], &[], AuxCheck::None, "hist-ym3-topic"));
    qs.push(q_pos("C08-13", cat8, format!("{py}年8月海外合规落地方案归档内容"), &["hist-prev-q3-a"], &[], AuxCheck::None, "hist-prev-aug"));
    qs.push(q_pos("C08-14", cat8, "去年Q3海外合规落地方案归档了什么？", &["hist-prev-q3-a"], &[], AuxCheck::None, "hist-lastyear-q3"));
    qs.push(q_pos("C08-15", cat8, "去年Q3归档了哪些架构迁移和合规工作？", &["hist-prev-q3-a", "hist-prev-q3-b"], &[], AuxCheck::None, "hist-lastyear-q3-broad"));

    // -------------------------------------------------------------------------
    // Cat 09: Chronological Decision Evolution & Same-Day Contradictions (15)
    // -------------------------------------------------------------------------
    let cat9 = "Cat09-Evolution&Contra";
    qs.push(q_pos("C09-01", cat9, "星盾灾备中心现在最终预算核定多少？之前有哪些变化？", &["evo-0-v3"], &["evo-0-v2"], AuxCheck::ExpectEvolution { status: "superseded".into(), value_substr: "290".into() }, "3stage-budget"));
    qs.push(q_pos("C09-02", cat9, "疾风事件总线现在采用什么消息队列方案？之前怎么演进的？", &["evo-1-v3"], &["evo-1-v2"], AuxCheck::ExpectEvolution { status: "superseded".into(), value_substr: "Redpanda".into() }, "3stage-choice"));
    qs.push(q_pos("C09-03", cat9, "明眸日志分析最新存储选型改为了什么？之前用什么？", &["evo-2-v2"], &["evo-2-v1"], AuxCheck::ExpectEvolution { status: "superseded".into(), value_substr: "OpenSearch".into() }, "2stage-choice"));
    qs.push(q_pos("C09-04", cat9, "青云商业化计费项目现在总负责人变更为谁了？", &["evo-3-v2"], &["evo-3-v1"], AuxCheck::ExpectEvolution { status: "superseded".into(), value_substr: "孙语晨".into() }, "2stage-owner"));
    qs.push(q_pos("C09-05", cat9, "苍翠碳账本最新上线日期调整到哪天了？", &["evo-4-v2"], &["evo-4-v1"], AuxCheck::ExpectEvolution { status: "superseded".into(), value_substr: "2026-09-15".into() }, "2stage-deadline"));
    qs.push(q_pos("C09-06", cat9, "金石对账内核现在采用什么数据库方案？之前有什么调整？", &["evo-5-v2"], &["evo-5-v1"], AuxCheck::ExpectEvolution { status: "superseded".into(), value_substr: "OceanBase".into() }, "2stage-db"));
    // 4 Retractions
    qs.push(q_pos("C09-07", cat9, "玄甲自研硬件加密狗方案现在还执行吗？", &["ret-0-new"], &["ret-0-old"], AuxCheck::ExpectEvolution { status: "retracted".into(), value_substr: "".into() }, "retraction"));
    qs.push(q_pos("C09-08", cat9, "飞鸿线下扫码机定制平板方案最新决议是什么？", &["ret-1-new"], &["ret-1-old"], AuxCheck::ExpectEvolution { status: "retracted".into(), value_substr: "".into() }, "retraction"));
    qs.push(q_pos("C09-09", cat9, "流光自建CDN节点方案有没有取消或作废？", &["ret-2-new"], &["ret-2-old"], AuxCheck::ExpectEvolution { status: "retracted".into(), value_substr: "".into() }, "retraction"));
    qs.push(q_pos("C09-10", cat9, "云帆语音外呼机器人SaaS方案最新状态如何？", &["ret-3-new"], &["ret-3-old"], AuxCheck::ExpectEvolution { status: "retracted".into(), value_substr: "".into() }, "retraction"));
    // 5 Same-Day Contradictions (3 doc-doc + 2 cross-modal voice-vs-screen)
    qs.push(q_pos("C09-11", cat9, "赤兔清分网关年度服务报价是否存在冲突？", &["con-0-a", "con-0-b"], &[], AuxCheck::ExpectEvolution { status: "contradiction".into(), value_substr: "".into() }, "sameday-budget-contra"));
    qs.push(q_pos("C09-12", cat9, "碧霄数据中台核心模块上线日期有没有不一致？", &["con-1-a", "con-1-b"], &[], AuxCheck::ExpectEvolution { status: "contradiction".into(), value_substr: "".into() }, "sameday-date-contra"));
    qs.push(q_pos("C09-13", cat9, "寒霜检索加速的检索引擎选型是否存在冲突？", &["con-2-a", "con-2-b"], &[], AuxCheck::ExpectEvolution { status: "contradiction".into(), value_substr: "".into() }, "sameday-choice-contra"));
    qs.push(q_pos("C09-14", cat9, "天狼实时指标平台的预算在语音会议和表格间是否存在冲突？", &["con-cm-3"], &[], AuxCheck::ExpectEvolution { status: "contradiction".into(), value_substr: "".into() }, "crossmodal-budget-contra"));
    qs.push(q_pos("C09-15", cat9, "青鸟BI分析引擎的存储选型在会议和PPT之间是否存在冲突？", &["con-cm-4"], &[], AuxCheck::ExpectEvolution { status: "contradiction".into(), value_substr: "".into() }, "crossmodal-choice-contra"));

    // -------------------------------------------------------------------------
    // Cat 10: Person -> Open Commitment & Closure-Reconciled Action Items (15)
    // -------------------------------------------------------------------------
    let cat10 = "Cat10-OpenCommitments";
    let cmt_qs: [(&str, &str, &str, &str, &str, &str, &str, Vec<&str>); 15] = [
        ("C10-01", "陆景川答应了哪些还没完成的事？", "tsk-00", "per-00", "回滚预案文档", "陆景川", "cmt", vec!["带宽压测截图", "对账脚本", "接口清单"]),
        ("C10-02", "谢清岚还有哪些未闭环的待办承诺？", "tsk-01", "per-01", "冷热分层方案", "谢清岚", "cmt", vec!["埋点校验表", "旧版PPT"]),
        ("C10-03", "唐逸飞答应了哪些还没交付的事项？", "tsk-02", "per-02", "弱网恢复报告", "唐逸飞", "cmt", vec!["签名密钥申请单", "设备盘点"]),
        ("C10-04", "宋婉清还有哪些未完成的整改任务？", "tsk-03", "per-03", "渗透复测整改", "宋婉清", "cmt", vec!["证书轮换通知", "密码策略"]),
        ("C10-05", "叶知秋承诺了哪些还没交的清单？", "tsk-04", "per-04", "异常件理赔清单", "叶知秋", "cmt", vec!["波次演练排期表", "冷链报表"]),
        ("C10-06", "许嘉禾还有哪些待跟进的账单核对待办？", "tsk-05", "per-05", "预留实例账单", "许嘉禾", "cmt", vec!["超限告警规则"]),
        ("C10-07", "傅明远答应了哪些还没完成的事？", "tsk-06", "per-06", "话术脱敏样本", "傅明远", "cmt", vec!["超时排查总结", "坐席桌面"]),
        ("C10-08", "程思瑶还有哪些未发布的待办行动项？", "tsk-07", "per-07", "拦截规则V4", "程思瑶", "cmt", vec!["申诉工单流程"]),
        ("C10-09", "邓启航承诺了哪些还没提交的压测任务？", "tsk-08", "per-08", "内存泄漏压测数据", "邓启航", "cmt", vec!["单测用例", "导出PDF"]),
        ("C10-10", "韩书瑶还有哪些待确认的海外仓待办？", "tsk-09", "per-09", "日终轧账口径", "韩书瑶", "cmt", vec!["告警阈值"]),
        ("C10-11", "曹振宇答应了哪些还没交付的补丁？", "tsk-10", "per-10", "回声消除固件补丁", "曹振宇", "cmt", vec!["帧率压测对比报告", "音频采集驱动"]),
        ("C10-12", "彭若琳还有哪些未完成的法务模板待办？", "tsk-11", "per-11", "违约责任红线模板", "彭若琳", "cmt", vec!["服务结算单"]),
        ("C10-13", "蒋承泽答应了哪些还没补齐的脚本任务？", "tsk-12", "per-12", "故障率采集脚本", "蒋承泽", "cmt", vec!["命中率周报", "代码行统计"]),
        ("C10-14", "魏安澜承诺了哪些还没提交的演练待办？", "tsk-13", "per-13", "断网注入演练清单", "魏安澜", "cmt", vec!["脱敏采样比例"]),
        ("C10-15", "任鸿飞答应了哪些还没发出的合规表格？", "tsk-14", "per-14", "脱敏合规自查表", "任鸿飞", "cmt", vec!["字体遮罩漏检", "单机脱敏工具"]),
    ];
    for (qid, q, tid, pid, must_c, owner, note, forbid) in cmt_qs {
        qs.push(q_pos(
            qid,
            cat10,
            q,
            &[tid],
            &[pid],
            AuxCheck::ExpectCommitment {
                must_contain: must_c.into(),
                owner: owner.into(),
                must_not_contain: forbid.into_iter().map(str::to_owned).collect(),
            },
            note,
        ));
    }

    // -------------------------------------------------------------------------
    // Cat 11: Broad Executive Weekly / Quarterly Synthesis (10 queries)
    // -------------------------------------------------------------------------
    let cat11 = "Cat11-WeeklySynthesis";
    let recent_core = &[
        "p-00", "p-01", "p-02", "p-03", "p-04", "tmp-rec-drill", "tmp-rec-dec",
        "tmp-ticket-20250418", "evo-0-v3", "evo-1-v3", "evo-5-v2",
    ];
    let syn_qs = [
        ("C11-01", "本周推进了哪些核心项目和关键决策？"),
        ("C11-02", "这周团队有哪些重要工作进展和拍板决议？"),
        ("C11-03", "总结一下本周重点专项推进动态"),
        ("C11-04", "近一周正在推进的核心项目和排障进展"),
        ("C11-05", "梳理一下这几天最重要的项目决策和进度"),
        ("C11-06", "当前阶段核心推进项目整体汇总"),
        ("C11-07", "近期主要工作成果和核心里程碑有哪些？"),
        ("C11-08", "本月正在推进的重点工程和关键变更"),
        ("C11-09", "What core projects and key decisions are we currently working on this week?"),
        ("C11-10", "帮我复盘一下这周推动了哪些关键项目和重要决定"),
    ];
    for (qid, q) in syn_qs {
        qs.push(q_pos(
            qid,
            cat11,
            q,
            recent_core,
            &[],
            AuxCheck::ExpectBroadSynthesis,
            "weekly-exec-synthesis",
        ));
    }

    // -------------------------------------------------------------------------
    // Cat 12: Hard Adversarial Unanswerable Negative Traps (40 queries!)
    // -------------------------------------------------------------------------
    // Subtype 1: Near-miss real entity + unrecorded technical/business attribute (10)
    qs.push(q_neg("C12-01", "沧澜跨境清算引擎的GPU集群采购报价是多少？", "nearmiss-attr"));
    qs.push(q_neg("C12-02", "扶桑实时推荐中台的卫星链路带宽规格", "nearmiss-attr"));
    qs.push(q_neg("C12-03", "青冥零信任身份中枢的量子密钥硬件型号", "nearmiss-attr"));
    qs.push(q_neg("C12-04", "紫微工业物联网底座的区块链钱包私钥长度", "nearmiss-attr"));
    qs.push(q_neg("C12-05", "云汐智能履约调度的无人驾驶重卡采购合同", "nearmiss-attr"));
    qs.push(q_neg("C12-06", "太阿多云成本治理的FPGA加速卡功耗指标", "nearmiss-attr"));
    qs.push(q_neg("C12-07", "玄穹实时风控决策树的iOS越狱检测SDK报价", "nearmiss-attr"));
    qs.push(q_neg("C12-08", "灵犀文档协同引擎的VR头显手势适配排期", "nearmiss-attr"));
    qs.push(q_neg("C12-09", "瀚海全球库存账本的极地破冰船运费报价", "nearmiss-attr"));
    qs.push(q_neg("C12-10", "凌波低延迟音视频网关的5G毫米波基站天线增益", "nearmiss-attr"));
    // Subtype 2: Wrong-period / future-year / past-year unrecorded traps (8)
    qs.push(q_neg("C12-11", "沧澜跨境清算引擎2028年并购重组预算", "wrong-year"));
    qs.push(q_neg("C12-12", "扶桑实时推荐中台2029年IPO路演材料", "wrong-year"));
    qs.push(q_neg("C12-13", "紫微工业物联网底座2021年立项经费审计", "wrong-year"));
    qs.push(q_neg("C12-14", "青冥零信任身份中枢2030年量子迁移计划", "wrong-year"));
    qs.push(q_neg("C12-15", "云汐智能履约调度2019年华西冷库选址报告", "wrong-year"));
    qs.push(q_neg("C12-16", "瀚海全球库存账本2028年北美仓库扩建报价", "wrong-year"));
    qs.push(q_neg("C12-17", "星盾灾备中心2029年海外新机房购地合同", "wrong-year"));
    qs.push(q_neg("C12-18", "疾风事件总线2020年早期压测基准数据", "wrong-year"));
    // Subtype 3: Near-miss acronym / short-word / unrelated tech traps (8)
    qs.push(q_neg("C12-19", "Go语言调度器GMP源码剖析报告", "nearmiss-short-ascii"));
    qs.push(q_neg("C12-20", "AI漫画生成插件的海外订阅定价方案", "nearmiss-short-ascii"));
    qs.push(q_neg("C12-21", "SAP ERP财务总账科目迁移手册", "nearmiss-acronym"));
    qs.push(q_neg("C12-22", "Kubernetes Operator CRD控制器开发指南", "nearmiss-acronym"));
    qs.push(q_neg("C12-23", "Solidity智能合约重入漏洞审计报告", "nearmiss-acronym"));
    qs.push(q_neg("C12-24", "Unreal Engine 5全局光照烘焙参数规范", "nearmiss-acronym"));
    qs.push(q_neg("C12-25", "TensorRT INT4量化校准数据集清单", "nearmiss-acronym"));
    qs.push(q_neg("C12-26", "GraphDB Neo4j Cypher查询调优手册", "nearmiss-acronym"));
    // Subtype 4: Unrecorded people & 2-char phonetic trap names (6)
    qs.push(q_neg("C12-27", "章伟上周提交的差旅报销单状态", "unrecorded-person-2ch"));
    qs.push(q_neg("C12-28", "陆景明主导的Web3去中心化交易所进度", "unrecorded-near-person"));
    qs.push(q_neg("C12-29", "谢清河负责的新能源整车涂装产线预算", "unrecorded-near-person"));
    qs.push(q_neg("C12-30", "欧阳锋评审的基因编辑测序仪采购方案", "unrecorded-person"));
    qs.push(q_neg("C12-31", "司马光主持的量子退火算法立项纪要", "unrecorded-person"));
    qs.push(q_neg("C12-32", "诸葛亮签署的火星殖民地物流承运合同", "unrecorded-person"));
    // Subtype 5: Out-of-domain & comparative adversarial negative traps (8)
    qs.push(q_neg("C12-33", "对比沧澜跨境清算和青冥零信任的GPU采购清单", "comp-neg"));
    qs.push(q_neg("C12-34", "对比火星殖民基地和深海探测潜艇的年度预算差异", "comp-neg"));
    qs.push(q_neg("C12-35", "南极科考站柴油发电机冬季运维排期表", "ood-neg"));
    qs.push(q_neg("C12-36", "民航宽体客机涡扇发动机叶片热障涂层验收标准", "ood-neg"));
    qs.push(q_neg("C12-37", "跨太平洋海底光缆维修船租赁合同到期日", "ood-neg"));
    qs.push(q_neg("C12-38", "月球南极氦3开采设备供应链招标报价", "ood-neg"));
    qs.push(q_neg("C12-39", "深空射电望远镜阵列相控阵校准白皮书", "ood-neg"));
    qs.push(q_neg("C12-40", "超导磁悬浮列车真空管道运维巡检手册", "ood-neg"));

    assert_eq!(qs.len(), 225, "expected exact 225 stratified OOD queries");
    qs
}

// =============================================================================
// 6. Scoring Engine (Recall@1/3/5, MRR, nDCG@5, AuxPass, FP Rate, p50/p95/p99)
// =============================================================================

#[derive(Default)]
struct MetricAgg {
    pos_total: usize,
    r1: usize,
    r3: usize,
    r5: usize,
    mrr_sum: f64,
    ndcg5_sum: f64,
    aux_total: usize,
    aux_pass: usize,
    neg_total: usize,
    fp: usize,
    latencies_ms: Vec<f64>,
}

impl MetricAgg {
    fn pct(sorted: &[f64], p: usize) -> f64 {
        if sorted.is_empty() {
            return 0.0;
        }
        let idx = ((sorted.len().saturating_sub(1)) * p) / 100;
        sorted[idx]
    }
}

fn compute_ndcg5(returned_ids: &[String], primary: &[String], secondary: &[String]) -> f64 {
    if primary.is_empty() {
        return 0.0;
    }
    let rel_of = |id: &str| -> f64 {
        if primary.iter().any(|p| p == id) {
            2.0
        } else if secondary.iter().any(|s| s == id) {
            1.0
        } else {
            0.0
        }
    };
    let mut dcg = 0.0f64;
    let mut seen = BTreeSet::new();
    for (rank, id) in returned_ids.iter().take(5).enumerate() {
        if seen.insert(id.as_str()) {
            let rel = rel_of(id);
            if rel > 0.0 {
                dcg += (2.0f64.powf(rel) - 1.0) / ((rank as f64 + 2.0).log2());
            }
        }
    }
    // Ideal DCG@5: for single-target OR-sets (like Cat 08/11 where primary lists acceptable alternatives),
    // treat ideal count of rel=2 as 1 when `secondary.is_empty()` and primary.len() > 2, else min(primary.len(), 5).
    let ideal_p = if primary.len() > 2 && secondary.is_empty() {
        1
    } else {
        primary.len().min(5)
    };
    let ideal_s = secondary.len().min(5usize.saturating_sub(ideal_p));
    let mut idcg = 0.0f64;
    for rank in 0..ideal_p {
        idcg += (2.0f64.powf(2.0) - 1.0) / ((rank as f64 + 2.0).log2());
    }
    for rank in ideal_p..(ideal_p + ideal_s) {
        idcg += (2.0f64.powf(1.0) - 1.0) / ((rank as f64 + 2.0).log2());
    }
    if idcg > 0.0 { (dcg / idcg).min(1.0) } else { 0.0 }
}

fn evaluate_aux(check: &AuxCheck, resp: &Value) -> (bool, String) {
    let nodes = resp["nodes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let cm = resp["cross_modal_evidence"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let evos = resp["decision_evolutions"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let cmts = resp["open_commitments"].as_array().map(Vec::as_slice).unwrap_or(&[]);

    match check {
        AuxCheck::None => (true, String::new()),
        AuxCheck::ExpectBridge(bid) => {
            let ok = nodes.iter().any(|n| {
                n["id"].as_str() == Some(bid.as_str()) && n["graph_bridge"].as_bool() == Some(true)
            });
            if ok {
                (true, String::new())
            } else {
                (false, format!("missing graph_bridge=true on {bid}"))
            }
        }
        AuxCheck::ExpectAllInTop3(ids) => {
            let top3: Vec<&str> = nodes.iter().take(3).filter_map(|n| n["id"].as_str()).collect();
            let missing: Vec<&String> = ids.iter().filter(|id| !top3.contains(&id.as_str())).collect();
            if missing.is_empty() {
                (true, String::new())
            } else {
                (false, format!("missing {:?} in top3={top3:?}", missing))
            }
        }
        AuxCheck::ExpectSummaryContains { node_id, needles } => {
            let Some(n) = nodes.iter().find(|n| n["id"].as_str() == Some(node_id.as_str())) else {
                return (false, format!("node {node_id} absent"));
            };
            let sum = n["summary"].as_str().unwrap_or("");
            let len = sum.chars().count();
            if len > 600 {
                return (false, format!("summary len {len} > 600"));
            }
            let missing: Vec<&String> = needles.iter().filter(|s| !sum.contains(s.as_str())).collect();
            if missing.is_empty() {
                (true, String::new())
            } else {
                (false, format!("summary missing needles {missing:?}"))
            }
        }
        AuxCheck::ExpectCrossModal { modalities, fact_substr } => {
            let got_mods: BTreeSet<&str> = cm.iter().filter_map(|c| c["modality"].as_str()).collect();
            let miss_mods: Vec<&String> = modalities.iter().filter(|m| !got_mods.contains(m.as_str())).collect();
            let has_fact = cm.iter().any(|c| {
                c["excerpt"].as_str().is_some_and(|e| e.contains(fact_substr.as_str()))
                    || c["title"].as_str().is_some_and(|t| t.contains(fact_substr.as_str()))
            });
            if miss_mods.is_empty() && has_fact {
                (true, String::new())
            } else {
                (false, format!("cm_mods={got_mods:?} miss_mods={miss_mods:?} has_fact({fact_substr})={has_fact}"))
            }
        }
        AuxCheck::ExpectNoHistoricalInTop5 => {
            let bad: Vec<&str> = nodes
                .iter()
                .take(5)
                .filter_map(|n| n["id"].as_str())
                .filter(|id| id.starts_with("hist-"))
                .collect();
            if bad.is_empty() {
                (true, String::new())
            } else {
                (false, format!("historical leaked in top5: {bad:?}"))
            }
        }
        AuxCheck::ExpectEvolution { status, value_substr } => {
            let ok = evos.iter().any(|e| {
                let st_ok = e["status"].as_str() == Some(status.as_str());
                let val_ok = value_substr.is_empty()
                    || e["latest"]["value"].as_str().is_some_and(|v| v.contains(value_substr.as_str()))
                    || e["summary"].as_str().is_some_and(|s| s.contains(value_substr.as_str()));
                st_ok && val_ok
            });
            if ok {
                (true, String::new())
            } else {
                let got: Vec<String> = evos
                    .iter()
                    .map(|e| format!("{}:{}:{}", e["status"].as_str().unwrap_or(""), e["dimension"].as_str().unwrap_or(""), e["latest"]["value"].as_str().unwrap_or("")))
                    .collect();
                (false, format!("expected evo({status},{value_substr}) got={got:?}"))
            }
        }
        AuxCheck::ExpectCommitment { must_contain, owner, must_not_contain } => {
            let has_open = cmts.iter().any(|c| {
                c["text"].as_str().is_some_and(|t| t.contains(must_contain.as_str()))
                    && c["owner"].as_str().is_some_and(|o| o.contains(owner.as_str()))
            });
            let leaked: Vec<&String> = must_not_contain
                .iter()
                .filter(|bad| cmts.iter().any(|c| c["text"].as_str().is_some_and(|t| t.contains(bad.as_str()))))
                .collect();
            if has_open && leaked.is_empty() {
                (true, String::new())
            } else {
                let got: Vec<String> = cmts
                    .iter()
                    .map(|c| format!("{:?}:{}", c["owner"].as_str(), c["text"].as_str().unwrap_or("")))
                    .collect();
                (false, format!("has_open({owner}/{must_contain})={has_open} leaked={leaked:?} got={got:?}"))
            }
        }
        AuxCheck::ExpectBroadSynthesis => {
            let top10: Vec<(&str, &str)> = nodes
                .iter()
                .take(10)
                .filter_map(|n| Some((n["id"].as_str()?, n["kind"].as_str()?)))
                .collect();
            let has_hist = top10.iter().take(5).any(|(id, _)| id.starts_with("hist-"));
            let recent_core_cnt = top10
                .iter()
                .filter(|(id, kind)| {
                    !id.starts_with("bg-")
                        && !id.starts_with("hist-")
                        && matches!(*kind, "project" | "decision" | "task")
                })
                .count();
            if !has_hist && recent_core_cnt >= 3 {
                (true, String::new())
            } else {
                (false, format!("has_hist={has_hist} recent_core_cnt={recent_core_cnt} top10={top10:?}"))
            }
        }
    }
}

struct StageSummary {
    name: &'static str,
    overall: MetricAgg,
    by_cat: BTreeMap<&'static str, MetricAgg>,
    diagnostics: Vec<String>,
}

fn eval_ranked_ids_stage(
    name: &'static str,
    queries: &[EvalQuery],
    mut run_fn: impl FnMut(&str) -> (Vec<String>, Option<Value>),
    record_diagnostics: bool,
) -> StageSummary {
    let mut overall = MetricAgg::default();
    let mut by_cat: BTreeMap<&'static str, MetricAgg> = BTreeMap::new();
    let mut diagnostics = Vec::new();

    for q in queries {
        let t0 = Instant::now();
        let (ids, full_resp) = run_fn(&q.query);
        let lat_ms = t0.elapsed().as_secs_f64() * 1000.0;

        overall.latencies_ms.push(lat_ms);
        let cat_agg = by_cat.entry(q.category).or_default();
        cat_agg.latencies_ms.push(lat_ms);

        if q.expected_primary.is_empty() {
            // Negative trap (Cat 12)
            overall.neg_total += 1;
            cat_agg.neg_total += 1;
            let cm_non_empty = full_resp
                .as_ref()
                .and_then(|v| v["cross_modal_evidence"].as_array())
                .is_some_and(|a| !a.is_empty());
            if !ids.is_empty() || cm_non_empty {
                overall.fp += 1;
                cat_agg.fp += 1;
                if record_diagnostics {
                    let top3: Vec<&str> = ids.iter().take(3).map(String::as_str).collect();
                    diagnostics.push(format!(
                        "FP [{}|{}] q=\"{}\" got_top3={top3:?} cm_non_empty={cm_non_empty}",
                        q.id, q.notes, q.query
                    ));
                }
            }
            continue;
        }

        overall.pos_total += 1;
        cat_agg.pos_total += 1;

        let best_pos = ids
            .iter()
            .position(|id| q.expected_primary.iter().any(|exp| exp == id));
        if let Some(pos) = best_pos {
            if pos == 0 {
                overall.r1 += 1;
                cat_agg.r1 += 1;
            }
            if pos < 3 {
                overall.r3 += 1;
                cat_agg.r3 += 1;
            }
            if pos < 5 {
                overall.r5 += 1;
                cat_agg.r5 += 1;
            }
            let rr = 1.0 / (pos as f64 + 1.0);
            overall.mrr_sum += rr;
            cat_agg.mrr_sum += rr;
        }
        let ndcg = compute_ndcg5(&ids, &q.expected_primary, &q.expected_secondary);
        overall.ndcg5_sum += ndcg;
        cat_agg.ndcg5_sum += ndcg;

        let mut aux_fail_msg = String::new();
        if !matches!(q.aux, AuxCheck::None)
            && let Some(ref resp) = full_resp
        {
            overall.aux_total += 1;
            cat_agg.aux_total += 1;
            let (ok, msg) = evaluate_aux(&q.aux, resp);
            if ok {
                overall.aux_pass += 1;
                cat_agg.aux_pass += 1;
            } else {
                aux_fail_msg = msg;
            }
        }

        if record_diagnostics {
            let top5: Vec<&str> = ids.iter().take(5).map(String::as_str).collect();
            match best_pos {
                None => {
                    diagnostics.push(format!(
                        "MISS [{}|{}|{}] q=\"{}\" expected={:?} got_top5={top5:?} {}",
                        q.id, q.category, q.notes, q.query, q.expected_primary, aux_fail_msg
                    ));
                }
                Some(pos) if pos >= 5 => {
                    diagnostics.push(format!(
                        "RANK_MISS(pos={pos}) [{}|{}|{}] q=\"{}\" expected={:?} got_top5={top5:?} {}",
                        q.id, q.category, q.notes, q.query, q.expected_primary, aux_fail_msg
                    ));
                }
                Some(pos) if pos >= 1 || !aux_fail_msg.is_empty() => {
                    let tag = if !aux_fail_msg.is_empty() {
                        format!("AUX_FAIL(pos={pos})")
                    } else {
                        format!("LOW_RANK(pos={pos})")
                    };
                    diagnostics.push(format!(
                        "{tag} [{}|{}|{}] q=\"{}\" expected={:?} got_top5={top5:?} {aux_fail_msg}",
                        q.id, q.category, q.notes, q.query, q.expected_primary
                    ));
                }
                _ => {}
            }
        }
    }

    StageSummary {
        name,
        overall,
        by_cat,
        diagnostics,
    }
}

fn print_ablation_row(s: &StageSummary) {
    let o = &s.overall;
    let pt = o.pos_total.max(1) as f64;
    let nt = o.neg_total.max(1) as f64;
    let mut lats = o.latencies_ms.clone();
    lats.sort_by(|a, b| a.total_cmp(b));
    let aux_str = if o.aux_total > 0 {
        format!("{:.4} ({}/{})", o.aux_pass as f64 / o.aux_total as f64, o.aux_pass, o.aux_total)
    } else {
        "  n/a         ".into()
    };
    println!(
        "{:<32} | R@1={:.4} R@3={:.4} R@5={:.4} | MRR={:.4} nDCG@5={:.4} | Aux={:<15} | FP={:.4} ({:2}/{:2}) | p50={:5.2}ms p95={:5.2}ms p99={:5.2}ms",
        s.name,
        o.r1 as f64 / pt,
        o.r3 as f64 / pt,
        o.r5 as f64 / pt,
        o.mrr_sum / pt,
        o.ndcg5_sum / pt,
        aux_str,
        o.fp as f64 / nt,
        o.fp,
        o.neg_total,
        MetricAgg::pct(&lats, 50),
        MetricAgg::pct(&lats, 95),
        MetricAgg::pct(&lats, 99),
    );
}

fn print_category_scorecard(s: &StageSummary) {
    println!("\n=== FULL PIPELINE PER-CATEGORY SCORECARD (225 Zero-Leakage OOD Queries) ===");
    println!(
        "{:<26} | {:>3} | {:>6} {:>6} {:>6} | {:>6} {:>6} | {:<13} | {:>6} | {:>7} {:>7}",
        "Category", "N", "R@1", "R@3", "R@5", "MRR", "nDCG@5", "AuxPass", "FP", "p50ms", "p95ms"
    );
    println!("{}", "-".repeat(122));
    for (cat, a) in &s.by_cat {
        let mut lats = a.latencies_ms.clone();
        lats.sort_by(|x, y| x.total_cmp(y));
        if a.neg_total > 0 && a.pos_total == 0 {
            println!(
                "{:<26} | {:>3} |    n/a    n/a    n/a |    n/a    n/a | {:<13} | {:.4} | {:>7.2} {:>7.2}",
                cat,
                a.neg_total,
                "n/a",
                a.fp as f64 / a.neg_total as f64,
                MetricAgg::pct(&lats, 50),
                MetricAgg::pct(&lats, 95),
            );
        } else {
            let pt = a.pos_total.max(1) as f64;
            let aux_s = if a.aux_total > 0 {
                format!("{:.3}({:2}/{:2})", a.aux_pass as f64 / a.aux_total as f64, a.aux_pass, a.aux_total)
            } else {
                "-".into()
            };
            println!(
                "{:<26} | {:>3} | {:.4} {:.4} {:.4} | {:.4} {:.4} | {:<13} |    n/a | {:>7.2} {:>7.2}",
                cat,
                a.pos_total,
                a.r1 as f64 / pt,
                a.r3 as f64 / pt,
                a.r5 as f64 / pt,
                a.mrr_sum / pt,
                a.ndcg5_sum / pt,
                aux_s,
                MetricAgg::pct(&lats, 50),
                MetricAgg::pct(&lats, 95),
            );
        }
    }
}

// =============================================================================
// 7. Main 1-Year OOD Benchmark & 5-Way Ablation Test Entrypoint
// =============================================================================

#[test]
fn ood_1year_225_query_recall_and_5way_ablation_bench() {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let corpus = build_one_year_office_corpus(now_ms);
    let queries = build_225_ood_queries(&corpus);

    let active_nodes = corpus.nodes.iter().filter(|n| !n.archived).count();
    let archived_nodes = corpus.nodes.len() - active_nodes;
    println!(
        "\n=== OOD 1-YEAR SECOND BRAIN CORPUS ===\n\
         nodes={} (active={}, archived={}) edges={} timeline_entries={} screen_visuals={} audio_bookmarks={} total_cross_modal={} queries={}",
        corpus.nodes.len(),
        active_nodes,
        archived_nodes,
        corpus.edges.len(),
        corpus.timelines.len(),
        corpus.visuals.len(),
        corpus.bookmarks.len(),
        corpus.timelines.len() + corpus.visuals.len() + corpus.bookmarks.len(),
        queries.len(),
    );
    assert!(corpus.nodes.len() >= 1500, "corpus must have >= 1,500 nodes");
    assert!(corpus.edges.len() >= 3500, "corpus must have >= 3,500 edges");
    assert!(
        corpus.timelines.len() + corpus.visuals.len() + corpus.bookmarks.len() >= 600,
        "corpus must have >= 600 cross-modal records"
    );

    let tmp_dir = tempfile::tempdir().expect("create isolated tempdir");
    let root = DesktopRoot::open(tmp_dir.path(), None).expect("open isolated DesktopRoot");
    enable_memory(&root);
    ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: true });
    let bridge = BridgeClient::from_discovery(tmp_dir.path());

    // -------------------------------------------------------------------------
    // Phase 1: Seed 1,600+ Nodes ONLY & Index Warmup -> Stages 1, 2, 3
    // -------------------------------------------------------------------------
    seed_nodes_and_archives(&root, &corpus);
    ensure_all_nodes_indexed(&root, &bridge, active_nodes);

    // Stage 1: FTS-Only (pure kbg_nodes_fts BM25 over exact MemoWeave FTS5 index, no grounding filter)
    let rv = root.profile().storage().read_view();
    let stage_fts = eval_ranked_ids_stage(
        "1. FTS-Only (BM25 raw)",
        &queries,
        |q| {
            let expr = ab_build_fts_expr(q);
            if expr.is_empty() {
                return (vec![], None);
            }
            let ids: Vec<String> = rv
                .query(|db| {
                    db.query_map(
                        "SELECT s.node_id FROM kbg_nodes_fts
                         JOIN kbg_node_index_state s ON s.fts_rowid = kbg_nodes_fts.rowid
                         WHERE kbg_nodes_fts MATCH ?1
                         ORDER BY bm25(kbg_nodes_fts, 4.0, 1.0)
                         LIMIT 10",
                        rusqlite::params![expr],
                        |r| r.get::<_, String>(0),
                    )
                })
                .unwrap_or_default();
            (ids, None)
        },
        false,
    );

    // Stage 2: Dense-Only (128-dim persisted kbg_node_vectors cosine similarity, threshold >= 0.30)
    let all_vecs: Vec<(String, Vec<f32>)> = rv
        .query(|db| {
            db.query_map(
                "SELECT node_id, vector FROM kbg_node_vectors",
                [],
                |r| {
                    let id: String = r.get(0)?;
                    let blob: Vec<u8> = r.get(1)?;
                    let v: Vec<f32> = blob
                        .chunks_exact(4)
                        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                        .collect();
                    Ok((id, v))
                },
            )
        })
        .unwrap_or_default();

    let stage_dense = eval_ranked_ids_stage(
        "2. Dense-Only (128d hash>=0.30)",
        &queries,
        |q| {
            let qv = ab_query_vec(q);
            let mut scored: Vec<(f32, &str)> = all_vecs
                .iter()
                .filter_map(|(id, v)| {
                    if v.len() != qv.len() {
                        return None;
                    }
                    let c: f32 = qv.iter().zip(v.iter()).map(|(&a, &b)| a * b).sum();
                    (c >= 0.30).then_some((c, id.as_str()))
                })
                .collect();
            scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
            let ids = scored.into_iter().take(10).map(|(_, id)| id.to_owned()).collect();
            (ids, None)
        },
        false,
    );

    // Stage 3: Production Hybrid RRF (Nodes only — NO edges, NO cross-modal)
    let stage_hybrid_nograph = eval_ranked_ids_stage(
        "3. Hybrid RRF (No-Graph/No-CM)",
        &queries,
        |q| {
            let res = bridge.query_kg(q, 2, 10);
            let ids = res["nodes"]
                .as_array()
                .map(|a| a.iter().filter_map(|n| n["id"].as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            (ids, Some(res))
        },
        false,
    );

    // -------------------------------------------------------------------------
    // Phase 2: Seed 3,850 Edges -> Stage 4 (Hybrid RRF + Spreading Activation)
    // -------------------------------------------------------------------------
    seed_edges(&root, &corpus);
    let stage_spreading = eval_ranked_ids_stage(
        "4. Hybrid RRF + Spreading (NoCM)",
        &queries,
        |q| {
            let res = bridge.query_kg(q, 2, 10);
            let ids = res["nodes"]
                .as_array()
                .map(|a| a.iter().filter_map(|n| n["id"].as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            (ids, Some(res))
        },
        false,
    );

    // -------------------------------------------------------------------------
    // Phase 3: Seed 660+ Cross-Modal Evidence -> Stage 5 (Full Production Stack)
    // -------------------------------------------------------------------------
    seed_cross_modal(&root, &corpus);
    let stage_full = eval_ranked_ids_stage(
        "5. Full (+CrossModal +Intel)",
        &queries,
        |q| {
            let res = bridge.query_kg(q, 2, 10);
            let ids = res["nodes"]
                .as_array()
                .map(|a| a.iter().filter_map(|n| n["id"].as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            (ids, Some(res))
        },
        true,
    );

    // Cleanly disable local MCP bridge before assertions
    ask(&root, DesktopAction::SetLocalMcpEnabled { enabled: false });

    println!("\n=== 5-WAY ABLATION SUMMARY (Exact Same 1,620+ Nodes / 3,850 Edges / 660+ CM / 225 OOD Queries) ===");
    print_ablation_row(&stage_fts);
    print_ablation_row(&stage_dense);
    print_ablation_row(&stage_hybrid_nograph);
    print_ablation_row(&stage_spreading);
    print_ablation_row(&stage_full);

    print_category_scorecard(&stage_full);

    println!(
        "\n=== FULL ENGINE MISS / LOW-RANK / AUX-FAIL / FP DIAGNOSTICS ({} items) ===",
        stage_full.diagnostics.len()
    );
    for d in &stage_full.diagnostics {
        println!("  {d}");
    }

    // Compute final summary metrics & print explicit SOTA Target Gap line
    let o = &stage_full.overall;
    let pt = o.pos_total as f64;
    let r1 = o.r1 as f64 / pt;
    let r3 = o.r3 as f64 / pt;
    let r5 = o.r5 as f64 / pt;
    let mrr = o.mrr_sum / pt;
    let ndcg5 = o.ndcg5_sum / pt;
    let aux = o.aux_pass as f64 / o.aux_total.max(1) as f64;
    let fp = o.fp as f64 / o.neg_total as f64;
    let mut lats = o.latencies_ms.clone();
    lats.sort_by(|a, b| a.total_cmp(b));
    let p50 = MetricAgg::pct(&lats, 50);
    let p95 = MetricAgg::pct(&lats, 95);
    let p99 = MetricAgg::pct(&lats, 99);

    println!(
        "\nOOD_BENCH_RESULT R@1={r1:.4} R@3={r3:.4} R@5={r5:.4} MRR={mrr:.4} nDCG@5={ndcg5:.4} AuxPass={aux:.4} FP={fp:.4} p50={p50:.2}ms p95={p95:.2}ms p99={p99:.2}ms"
    );
    println!(
        "SOTA_TARGET_CHECK R@5>=0.96:{} MRR>=0.90:{} FP<=0.02:{} p95<40ms:{}",
        r5 >= 0.96,
        mrr >= 0.90,
        fp <= 0.02,
        p95 < 40.0,
    );

    // Permanent SOTA OOD Regression Guardrails (zero-leakage 225-query 1-year second-brain suite)
    assert!(r5 >= 0.96, "SOTA Recall@5 regression: {r5:.4} < 0.96");
    assert!(mrr >= 0.90, "SOTA MRR regression: {mrr:.4} < 0.90");
    assert!(aux >= 0.95, "SOTA AuxPass regression: {aux:.4} < 0.95");
    assert!(fp <= 0.02, "SOTA FP Rate regression: {fp:.4} > 0.02");

    // 5-Way Ablation Non-Triviality & Marginal-Lift Guardrails
    let fts_fp = stage_fts.overall.fp as f64 / stage_fts.overall.neg_total.max(1) as f64;
    let r5_nograph =
        stage_hybrid_nograph.overall.r5 as f64 / stage_hybrid_nograph.overall.pos_total.max(1) as f64;
    let r5_spread =
        stage_spreading.overall.r5 as f64 / stage_spreading.overall.pos_total.max(1) as f64;
    let aux_spread =
        stage_spreading.overall.aux_pass as f64 / stage_spreading.overall.aux_total.max(1) as f64;
    assert!(
        fts_fp >= 0.50,
        "adversarial traps should remain non-trivial for raw FTS (got FP={fts_fp:.4})"
    );
    assert!(
        r5_spread > r5_nograph + 0.10,
        "Spreading Activation must deliver >10pp Recall@5 lift over No-Graph ({r5_spread:.4} vs {r5_nograph:.4})"
    );
    assert!(
        aux > aux_spread + 0.10,
        "Cross-Modal + Intel fusion must deliver >10pp AuxPass lift ({aux:.4} vs {aux_spread:.4})"
    );

    #[cfg(not(debug_assertions))]
    assert!(
        p95 < 40.0,
        "SOTA release p95 latency regression: {p95:.2}ms >= 40.00ms"
    );
    #[cfg(debug_assertions)]
    assert!(
        p95 < 300.0,
        "catastrophic debug p95 latency regression: {p95:.2}ms >= 300.00ms"
    );
}
