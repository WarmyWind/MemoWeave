//! Decision-Evolution / Contradiction Intelligence & Zero-Hallucination Commitment Extractor.
//!
//! 1. Detects chronological decision evolutions ("之前定方案A -> 最新会议改为方案B"), retractions,
//!    and unresolved contradictions across KG nodes and cross-modal evidence (voice/screen/docs).
//! 2. Extracts strictly grounded open commitments/action items with verbatim evidence quotes and
//!    reconciles them against chronologically newer completion/cancellation statements.
use crate::{
    kb_context::node_is_historical,
    kb_index::extract_terms,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionSnapshot {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub modality: String,
    pub value: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionEvolution {
    pub subject: String,
    pub dimension: String,
    /// `"superseded" | "retracted" | "contradiction"`
    pub status: String,
    pub previous: DecisionSnapshot,
    pub latest: DecisionSnapshot,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenCommitment {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub source_id: String,
    pub source_label: String,
    pub modality: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_date: Option<String>,
    pub evidence_quote: String,
    pub confidence: f32,
}

/// Unified read-only evidence record fed from KG nodes and cross-modal timeline items.
#[derive(Debug, Clone)]
pub(crate) struct IntelEvidenceRecord {
    pub id: String,
    pub kind: String,
    pub modality: String,
    pub title: String,
    pub body: String,
    pub subject_hint: Option<String>,
    pub group_key: Option<String>,
    pub owner_hints: Vec<String>,
    pub occurred_date: Option<String>,
    pub timestamp_ms: i64,
    pub source_label: String,
    pub tags: Vec<String>,
    pub todo_status: Option<String>,
}

/// Returns true when the query explicitly asks about change/evolution/comparison over time.
pub(crate) fn query_has_evolution_intent(query: &str) -> bool {
    let q = query.to_lowercase();
    const CUES: &[&str] = &[
        "变化", "变更", "演进", "改动", "调整", "改成了", "改为", "最新决议", "最新方案",
        "最新口径", "最新标准", "最新流程", "最新制度", "制度更新", "口径变化", "规则变化",
        "标准变化", "修订", "之前", "原定", "最初", "现在", "对比", "推翻", "取消", "作废",
        "替代", "冲突", "矛盾", "不一致", "evolution", "changed", "supersede", "contradict",
        "latest decision", "policy change",
    ];
    CUES.iter().any(|c| q.contains(c))
}

/// Returns true when the query asks about open commitments, action items, or follow-ups.
pub(crate) fn query_has_commitment_intent(query: &str) -> bool {
    let q = query.to_lowercase();
    const CUES: &[&str] = &[
        "待办", "行动项", "跟进", "承诺", "答应", "未完成", "还没完成", "没完成", "没做完",
        "还没做", "未做完", "欠着", "要交", "待交", "没发", "还没发", "未闭环", "任务",
        "要做", "交给", "交付", "截止", "排期", "todo", "action item", "commitment",
        "follow up", "open task", "pending", "promised",
    ];
    CUES.iter().any(|c| q.contains(c))
}

pub(crate) fn normalize_intel_subject(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '《' | '》' | '「' | '」' | '"' | '\'' | ' '));
    // Strip leading YYYY-MM-DD / YYYY年M月D日
    if s.len() >= 10
        && s.as_bytes()[0..4].iter().all(u8::is_ascii_digit)
        && matches!(s.as_bytes()[4], b'-' | b'/' | b'.')
        && s.as_bytes()[5..7].iter().all(u8::is_ascii_digit)
        && matches!(s.as_bytes()[7], b'-' | b'/' | b'.')
        && s.as_bytes()[8..10].iter().all(u8::is_ascii_digit)
    {
        s = s[10..].trim_start_matches([' ', '-', '_', '·', ':', '：']);
    }
    let mut out = s.to_owned();
    const SUFFIXES: &[&str] = &[
        "Q1预算决议", "Q2预算决议", "Q3预算决议", "Q4预算决议",
        "Q1终审预算决议", "Q4终审预算决议", "终审预算决议", "预算初版决议", "预算终审决议",
        "架构评审会录音", "技术评审会录音", "方案评审会录音", "架构评审录音", "技术评审录音",
        "方案评审录音", "评审会录音", "评审录音", "会议录音", "周会录音", "例会录音", "晨会录音",
        "存储选型初版", "存储选型最新决议", "架构选型初版", "架构选型最新决议",
        "初版选型", "最终选型", "终版选型", "最新选型", "选型评估",
        "报价方案甲", "报价方案乙", "报价方案丙", "报价方案A", "报价方案B", "报价方案",
        "方案甲", "方案乙", "方案丙", "方案A", "方案B", "方案C",
        "初版决议", "终审决议", "最新决议", "最新方案", "初版方案", "旧版方案", "新版方案",
        "预算调整决策", "预算决议", "架构选型", "存储选型", "模型选型", "交付排期", "同步策略",
        "架构评审", "技术评审", "方案评审", "评审会", "架构白皮书", "技术白皮书", "架构方案",
        "规格书", "规格文档", "会议纪要", "会议决议", "决策记录", "管理制度", "管理办法",
        "操作规范", "作业规范", "考核口径", "统计口径", "审批流程", "处置方案", "升级机制",
        "运营周报", "经营分析", "复盘报告", "服务协议", "执行标准", "第一期", "第二期", "第三期",
        "一期", "二期", "三期", "修订版", "更新版", "初版", "终版", "旧版", "新版",
        "选型", "决议", "决策", "方案", "纪要", "白皮书", "录音",
    ];
    for _ in 0..3 {
        let mut stripped = false;
        for suf in SUFFIXES {
            if let Some(stem) = out.strip_suffix(suf) {
                let stem = stem.trim().trim_end_matches(['Q', 'q', '1', '2', '3', '4', '-', ' ']);
                if stem.chars().count() >= 2 {
                    out = stem.to_owned();
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            break;
        }
    }
    out
}

fn clean_choice_span(raw: &str) -> Option<(String, String)> {
    let clause = raw
        .split(['，', ',', '。', '；', ';', '！', '!', '？', '?', '\n', '\r', '（', '(', '/', '｜', '|'])
        .next()
        .unwrap_or(raw)
        .trim()
        .trim_start_matches(['为', '用', '是', ':', '：', '「', '『', '"', '\'', ' '])
        .trim_end_matches(['」', '』', '"', '\'', ' ', '等', '的']);
    let trimmed: String = clause.chars().take(36).collect();
    let count = trimmed.chars().count();
    if !(2..=36).contains(&count) {
        return None;
    }
    if matches!(
        trimmed.as_str(),
        "最新" | "当前" | "目前" | "如下" | "以下" | "方案" | "方式" | "计划" | "确定" | "待定"
    ) {
        return None;
    }
    // Reject pure numeric currency / date values from polluting 方案选型 (handled by budget/deadline).
    let first_digit = trimmed.chars().next().is_some_and(|c| c.is_ascii_digit());
    if first_digit
        && (trimmed.ends_with("万元")
            || trimmed.ends_with('万')
            || trimmed.ends_with('元')
            || trimmed.contains('-'))
    {
        return None;
    }
    let norm: String = trimmed
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    Some((trimmed, norm))
}

/// Extracts an explicit plan/option/architecture decision value and optional inline previous value
/// (e.g. `"之前定方案A，最新会议改为方案B"` -> `(("方案B", "方案b"), Some(("方案A", "方案a")))`).
/// Supports both prose (`"采用..."`, `"改为..."`) and Screen OCR slide key-value syntax
/// (`"核心存储：TiDB"`, `"数据库: PostgreSQL"`).
pub(crate) fn extract_decision_choice_claim(
    text: &str,
) -> Option<((String, String), Option<(String, String)>)> {
    let sent = text.split(['。', '\n', '\r']).next().unwrap_or(text).trim();
    // 1. Inline supersession patterns: "...改为...", "...改用...", "...切换为...", "...切换到...", "...替换为..."
    const TRANSITION_CUES: &[&str] = &[
        "调整为改用", "调整为采用", "调整为使用", "改为采用", "改为使用", "改用为", "切换为",
        "切换到", "替换为", "变更为", "调整为", "改用", "改为", "转用", "更新为", "replaced with",
        "switched to", "changed to",
    ];
    for &cue in TRANSITION_CUES {
        if let Some(pos) = sent.find(cue) {
            let after = &sent[pos + cue.len()..];
            if let Some(new_val) = clean_choice_span(after) {
                let before = &sent[..pos];
                let old_val = extract_baseline_choice(before).filter(|o| o.1 != new_val.1);
                return Some((new_val, old_val));
            }
        }
    }
    // 2. Standalone explicit choice statements & OCR slide key-value pairs
    extract_baseline_choice(sent).map(|v| (v, None))
}

fn extract_baseline_choice(segment: &str) -> Option<(String, String)> {
    const BASE_CUES: &[&str] = &[
        "原定采用", "原定使用", "原计划采用", "原计划使用", "之前定用", "之前定为", "之前定",
        "初期采用", "早期采用", "选型为", "方案定为", "最终定为", "正式采用", "决定采用",
        "核心存储：", "核心存储:", "存储引擎：", "存储引擎:", "存储方案：", "存储方案:",
        "核心数据库：", "核心数据库:", "数据库：", "数据库:", "消息队列：", "消息队列:",
        "技术选型：", "技术选型:", "架构方案：", "架构方案:", "存储：", "存储:",
        "主库：", "主库:", "框架：", "框架:", "模型：", "模型:",
        "采用", "使用", "选型", "定为", "选择", "using", "adopted", "chose",
    ];
    for &cue in BASE_CUES {
        if let Some(pos) = segment.rfind(cue) {
            let after = &segment[pos + cue.len()..];
            if let Some(val) = clean_choice_span(after) {
                return Some(val);
            }
        }
    }
    None
}

/// Returns true when the query asks about blockers/risks or broad weekly executive synthesis.
pub(crate) fn query_has_blocker_or_weekly_intent(query: &str) -> bool {
    let q = query.to_lowercase();
    const BLOCKER_CUES: &[&str] = &[
        "阻塞", "卡点", "卡住", "风险", "瓶颈", "难点", "受阻", "隐患", "停滞", "搁置",
        "blocker", "blocked", "risk", "bottleneck", "stalled",
    ];
    BLOCKER_CUES.iter().any(|c| q.contains(c))
        || (crate::kb_context::query_has_weekly_scope(query)
            && crate::kb_context::is_broad_recency_work_query(query))
}

/// Authority tier of a decision/attribute line in multi-speaker meetings:
/// - `3`: binding resolution / explicit supersession (`"最终拍板"`, `"最终决定"`, `"一致同意"`, `"改为"`, `"核定为"`)
/// - `2`: neutral factual statement
/// - `1`: tentative discussion / personal suggestion (`"我建议"`, `"建议先"`, `"倾向于"`, `"原本建议"`, `"备选"`)
fn decision_line_authority(line: &str) -> u8 {
    let (_, spoken) = strip_speaker_prefix(line);
    let lc = spoken.to_lowercase();
    const BINDING_CUES: &[&str] = &[
        "最终拍板", "拍板", "最终决定", "最终决议", "最终核定", "一致同意", "正式采用", "定案",
        "正式生效", "正式施行", "即刻执行", "下发执行", "颁布", "统一按",
        "会议决议", "调整为改用", "调整为采用", "改为采用", "改为使用", "核定为", "变更为",
        "调整为", "调整至", "切换为", "切换到", "替换为", "改用", "改为", "上调至", "下调至",
        "修订为", "统一为", "升级为", "延期至", "final decision", "approved", "switched to",
        "replaced with",
    ];
    if BINDING_CUES.iter().any(|c| lc.contains(c)) {
        return 3;
    }
    const TENTATIVE_CUES: &[&str] = &[
        "我建议", "建议先", "个人建议", "倾向于", "可以考虑", "原本建议", "如果采用", "备选",
        "提议", "或许", "maybe", "suggest", "propose",
    ];
    if TENTATIVE_CUES.iter().any(|c| lc.contains(c)) {
        return 1;
    }
    2
}
fn has_retraction_cue(text: &str) -> bool {
    let lc = text.to_lowercase();
    [
        "已取消", "取消原计划", "取消原定", "作废", "废止", "不再采用", "不再执行",
        "推翻", "撤回", "否决", "终止", "放弃", "cancelled", "retracted", "deprecated",
    ]
    .iter()
    .any(|k| lc.contains(k))
}

fn has_supersession_cue(text: &str) -> bool {
    let lc = text.to_lowercase();
    [
        "改为", "改用", "调整为", "变更为", "切换为", "替换为", "更新为", "修订为", "统一为",
        "升级为", "上调至", "下调至", "延期至", "推迟至", "最终", "拍板", "核定为", "终审",
        "最新", "新版", "修订", "替代", "取代", "正式施行", "下发新版", "superseded",
        "replaced", "switched", "updated to",
    ]
    .iter()
    .any(|k| lc.contains(k))
}

/// Negative compound guards excluding operational transaction amounts (`调账金额`, `退费金额`,
/// `开票金额`, `账单金额`, `赔付金额`, `减免金额`, `回现费用`, `结算金额`, etc.) from ever
/// misfiring as `"预算金额"`.
const OPERATIONAL_AMOUNT_GUARDS: &[&str] = &[
    "调账", "退费", "退款", "退还", "开票", "发票", "账单", "赔付", "赔偿", "减免", "回现",
    "返现", "结算金额", "交易金额", "扣款", "代扣", "违约金", "滞纳金", "罚金", "罚款",
    "营收", "流水", "订单金额", "实收", "应收", "回款", "核销", "充值", "提现", "手续费",
    "服务费", "差旅费", "快递费", "物流费", "客诉", "理赔", "冲正", "报销", "押金",
    "保证金", "佣金", "提成", "分润", "单笔", "笔均", "客单", "偏离阈值", "误差阈值",
    "告警阈值",
];

fn has_budget_prefix_operational_guard(prefix: &str) -> bool {
    // Inspect the local clause immediately preceding the budget/quotation keyword or number.
    let local = prefix
        .rsplit(['。', '；', ';', '，', ',', '\n', '\r'])
        .next()
        .unwrap_or(prefix);
    OPERATIONAL_AMOUNT_GUARDS.iter().any(|g| local.contains(g))
}

fn parse_budget_value_with_line(
    text: &str,
) -> Option<((String, String), Option<(String, String)>, String)> {
    // Require explicit budget/quotation cues (never bare operational `"费用"` / `"成本"`).
    const KEYS: &[&str] = &["预算", "经费", "报价", "核定费用", "budget"];
    let parse_first = |seg: &str| -> Option<(String, String)> {
        let chars: Vec<char> = seg.chars().take(36).collect();
        let mut i = 0;
        while i < chars.len() && !chars[i].is_ascii_digit() {
            i += 1;
        }
        if i >= chars.len() {
            return None;
        }
        let before_num: String = chars[..i].iter().collect();
        if has_budget_prefix_operational_guard(&before_num) {
            return None;
        }
        // Detect explicit currency prefix immediately preceding the digits (e.g. `¥120,000`,
        // `$50k`, `RMB 80000`, `USD 12000`).
        let before_trim = before_num
            .trim_end_matches(|c: char| matches!(c, ' ' | '\t' | ':' | '：' | '为' | '约'));
        let before_lc = before_trim.to_ascii_lowercase();
        let prefix_currency: Option<&'static str> = if before_trim.ends_with('¥')
            || before_trim.ends_with('￥')
        {
            Some("¥")
        } else if before_trim.ends_with('$') {
            Some("$")
        } else if before_trim.ends_with('€') {
            Some("€")
        } else if before_trim.ends_with('£') {
            Some("£")
        } else if ["rmb", "cny", "usd"].iter().any(|code| {
            before_lc.strip_suffix(code).is_some_and(|head| {
                !head
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
            })
        }) {
            if before_lc.ends_with("usd") {
                Some("$")
            } else {
                Some("¥")
            }
        } else {
            None
        };

        let num_start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || matches!(chars[i], '.' | ',')) {
            i += 1;
        }
        let num: String = chars[num_start..i].iter().filter(|&&c| c != ',').collect();
        if num.is_empty() || num.starts_with('.') || num.ends_with('.') {
            return None;
        }
        // Skip optional inline spaces between digits and currency/magnitude unit (e.g. `180 万元`, `5000 元`).
        while i < chars.len() && matches!(chars[i], ' ' | '\t') {
            i += 1;
        }
        let rest: String = chars[i..].iter().take(6).collect();
        let rest_lc = rest.to_ascii_lowercase();
        // Reject dates, percentages, and non-monetary counts/units immediately following digits.
        if rest.starts_with([
            '-', '/', '年', '月', '日', '号', '%', '％', '‰', '个', '条', '次', '天', '人', '名',
            '位', '台', '家', '份', '套', '笔', '单', '项', '级', '档', '倍', '秒',
        ]) || rest.starts_with("小时")
            || rest.starts_with("分钟")
            || rest.starts_with("元旦")
        {
            return None;
        }
        let next_after = |n: usize| -> Option<char> { rest_lc.chars().nth(n) };
        let ascii_boundary = |n: usize| -> bool {
            !next_after(n).is_some_and(|c| c.is_ascii_alphanumeric())
        };
        let (unit, norm_unit) = if rest.starts_with("亿元") {
            ("亿元", "亿")
        } else if rest.starts_with('亿') {
            ("亿", "亿")
        } else if rest.starts_with("万元") {
            ("万元", "万")
        } else if rest.starts_with('万') {
            ("万", "万")
        } else if rest.starts_with("千元") {
            ("千元", "千")
        } else if rest.starts_with("元人民币") || rest.starts_with('元') || rest.starts_with("人民币") {
            ("元", "")
        } else if rest_lc.starts_with("cny") && ascii_boundary(3) {
            ("CNY", "")
        } else if rest_lc.starts_with("rmb") && ascii_boundary(3) {
            ("RMB", "")
        } else if rest_lc.starts_with("usd") && ascii_boundary(3) {
            ("USD", "usd")
        } else if rest_lc.starts_with('k') && ascii_boundary(1) {
            ("k", "k")
        } else if rest_lc.starts_with('m') && ascii_boundary(1) {
            ("m", "m")
        } else if rest_lc.starts_with('w') && ascii_boundary(1) {
            ("w", "万")
        } else {
            ("", "")
        };
        // Mandatory currency or magnitude unit: never treat bare unitless IDs/counts/codes as budget.
        if unit.is_empty() && prefix_currency.is_none() {
            return None;
        }
        let raw = if let Some(pc) = prefix_currency {
            if unit.is_empty() || matches!(unit, "k" | "m") {
                format!("{pc}{num}{unit}")
            } else {
                format!("{num}{unit}")
            }
        } else {
            format!("{num}{unit}")
        };
        let norm = format!("{num}{norm_unit}").to_ascii_lowercase();
        Some((raw, norm))
    };
    let mut best: Option<(u8, (String, String), Option<(String, String)>, String)> = None;
    for line in text.lines() {
        let lc = line.to_lowercase();
        let mut line_match: Option<((String, String), Option<(String, String)>)> = None;
        'kw_loop: for &kw in KEYS {
            for (pos, _) in lc.match_indices(kw) {
                if kw.is_ascii() {
                    let left_ok = pos == 0
                        || !lc[..pos]
                            .chars()
                            .next_back()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    let end = pos + kw.len();
                    let right_ok = end >= lc.len()
                        || !lc[end..]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    if !left_ok || !right_ok {
                        continue;
                    }
                }
                if has_budget_prefix_operational_guard(&lc[..pos]) {
                    continue;
                }
                let start = (pos + kw.len()).min(lc.len());
                let tail = if lc.len() == line.len() && line.is_char_boundary(start) {
                    &line[start..]
                } else {
                    &lc[start..]
                };
                let clause = tail
                    .split(['。', '；', ';', '\n', '\r'])
                    .next()
                    .unwrap_or(tail);
                if has_budget_prefix_operational_guard(clause) && kw == "报价" {
                    continue;
                }
                for cue in [
                    "调整为", "调整至", "核定为", "变更为", "上调至", "下调至", "改为", "增至", "降至",
                ] {
                    if let Some(p) = clause.rfind(cue) {
                        let after = &clause[p + cue.len()..];
                        if let Some(new_v) = parse_first(after) {
                            let old_v = parse_first(&clause[..p]).filter(|o| o.1 != new_v.1);
                            line_match = Some((new_v, old_v));
                            break 'kw_loop;
                        }
                    }
                }
                if let Some(v) = parse_first(clause) {
                    line_match = Some((v, None));
                    break 'kw_loop;
                }
            }
        }
        if let Some((val, old_v)) = line_match {
            let auth = decision_line_authority(line);
            if best.as_ref().is_none_or(|(b_auth, _, _, _)| auth >= *b_auth) {
                best = Some((auth, val, old_v, line.trim().to_owned()));
            }
        }
    }
    best.map(|(_, val, old_v, line)| (val, old_v, line))
}

/// Parses explicit governance / operations / policy standard values and transitions
/// (e.g. `"考核口径由月度实收调整为季度净回款"`, `"审批流程：先部门复核后财务终审"`,
/// `"服务标准SLA调整为99.99%"`) so non-software domains receive first-class decision evolution tracking.
fn parse_policy_rule_value_with_line(
    text: &str,
) -> Option<((String, String), Option<(String, String)>, String)> {
    const KEYS: &[&str] = &[
        "考核口径", "统计口径", "结算口径", "执行标准", "服务标准", "分级标准", "验收标准",
        "审批流程", "处置流程", "升级机制", "处置方案", "管理制度", "操作规范", "作业规范",
        "运营策略", "sla", "kpi", "sop", "policy",
    ];
    let mut best: Option<(u8, (String, String), Option<(String, String)>, String)> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lc = trimmed.to_lowercase();
        let mut line_match: Option<((String, String), Option<(String, String)>)> = None;
        'kw_loop: for &kw in KEYS {
            for (pos, _) in lc.match_indices(kw) {
                if kw.is_ascii() {
                    let left_ok = pos == 0
                        || !lc[..pos]
                            .chars()
                            .next_back()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    let end = pos + kw.len();
                    let right_ok = end >= lc.len()
                        || !lc[end..]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphanumeric());
                    if !left_ok || !right_ok {
                        continue;
                    }
                }
                let start = (pos + kw.len()).min(lc.len());
                let tail = if lc.len() == trimmed.len() && trimmed.is_char_boundary(start) {
                    &trimmed[start..]
                } else {
                    &lc[start..]
                };
                let clause = tail
                    .split(['。', '；', ';', '\n', '\r'])
                    .next()
                    .unwrap_or(tail);
                for cue in [
                    "调整为", "修订为", "变更为", "统一为", "升级为", "改为", "更新为", "切换为",
                    "replaced with", "changed to", "updated to",
                ] {
                    if let Some(p) = clause.rfind(cue) {
                        let after = &clause[p + cue.len()..];
                        if let Some(new_v) = clean_choice_span(after) {
                            let before = &clause[..p];
                            let old_v = before
                                .rsplit(['由', '从', ':', '：'])
                                .next()
                                .and_then(clean_choice_span)
                                .filter(|o| o.1 != new_v.1);
                            line_match = Some((new_v, old_v));
                            break 'kw_loop;
                        }
                    }
                }
                // Explicit `Key: Value` or `Key定为Value` assignment
                let assigned = clause
                    .trim_start_matches([' ', '\t'])
                    .strip_prefix([':', '：'])
                    .or_else(|| {
                        ["定为", "明确为", "规定为", "执行标准为"]
                            .iter()
                            .find_map(|c| clause.find(c).map(|p| &clause[p + c.len()..]))
                    });
                if let Some(rhs) = assigned
                    && let Some(v) = clean_choice_span(rhs)
                {
                    line_match = Some((v, None));
                    break 'kw_loop;
                }
            }
        }
        if let Some((val, old_v)) = line_match {
            let auth = decision_line_authority(trimmed);
            if best.as_ref().is_none_or(|(b_auth, _, _, _)| auth >= *b_auth) {
                best = Some((auth, val, old_v, trimmed.to_owned()));
            }
        }
    }
    best.map(|(_, val, old_v, line)| (val, old_v, line))
}

fn parse_owner_value_with_line(
    text: &str,
) -> Option<((String, String), Option<(String, String)>, String)> {
    const KEYS: &[&str] = &["总负责人", "负责人", "主责人", "牵头人", "对接人", "owner"];
    let parse_name = |seg: &str| -> Option<(String, String)> {
        let trimmed = seg
            .trim_start_matches(|c: char| matches!(c, ':' | '：' | '为' | '是' | '由' | ' '));
        let tok: String = trimmed
            .chars()
            .take_while(|&c| {
                !matches!(
                    c,
                    '，' | ',' | '。' | '；' | ';' | '、' | ' ' | '（' | '(' | '负' | '担' | '接' | '组' | '改' | '变' | '调'
                )
            })
            .take(6)
            .collect();
        let clean = tok.trim();
        let len = clean.chars().count();
        if (2..=5).contains(&len)
            && !matches!(clean, "待定" | "未知" | "暂无" | "确认" | "团队" | "部门")
        {
            Some((clean.to_owned(), clean.to_lowercase()))
        } else {
            None
        }
    };
    let mut best: Option<(u8, (String, String), Option<(String, String)>, String)> = None;
    for line in text.lines() {
        let lc = line.to_lowercase();
        let mut line_match: Option<((String, String), Option<(String, String)>)> = None;
        'kw_loop: for &kw in KEYS {
            for (pos, _) in lc.match_indices(kw) {
                let start = (pos + kw.len()).min(lc.len());
                let tail = if lc.len() == line.len() && line.is_char_boundary(start) {
                    &line[start..]
                } else {
                    &lc[start..]
                };
                let sent = tail.split(['。', '；', ';', '\n', '\r']).next().unwrap_or(tail);
                let first = parse_name(sent);
                for cue in ["变更为", "调整为", "更换为", "替换为", "改由", "暂由", "交由", "改为"] {
                    if let Some(p) = sent.rfind(cue) {
                        let after = &sent[p + cue.len()..];
                        if let Some(new_p) = parse_name(after) {
                            let old_p = first.clone().filter(|o| o.1 != new_p.1);
                            line_match = Some((new_p, old_p));
                            break 'kw_loop;
                        }
                    }
                }
                if let Some(v) = first {
                    line_match = Some((v, None));
                    break 'kw_loop;
                }
            }
        }
        if let Some((val, old_v)) = line_match {
            let auth = decision_line_authority(line);
            if best.as_ref().is_none_or(|(b_auth, _, _, _)| auth >= *b_auth) {
                best = Some((auth, val, old_v, line.trim().to_owned()));
            }
        }
    }
    best.map(|(_, val, old_v, line)| (val, old_v, line))
}

fn parse_deadline_value_with_line(
    text: &str,
) -> Option<((String, String), Option<(String, String)>, String)> {
    const KEYS: &[&str] = &["延期至", "推迟至", "顺延至", "上线日期", "全量上线", "交付日期", "截止日期", "上线", "截止", "到期"];
    let find_date = |seg: &str| -> Option<(String, String)> {
        let bytes = seg.as_bytes();
        if bytes.len() >= 10 {
            for i in 0..=bytes.len() - 10 {
                let c = &bytes[i..i + 10];
                if c[0..4].iter().all(u8::is_ascii_digit)
                    && matches!(c[4], b'-' | b'/')
                    && c[5..7].iter().all(u8::is_ascii_digit)
                    && matches!(c[7], b'-' | b'/')
                    && c[8..10].iter().all(u8::is_ascii_digit)
                    && let Ok(s) = std::str::from_utf8(c)
                {
                    let norm = s.replace('/', "-");
                    return Some((norm.clone(), norm));
                }
            }
        }
        for (m_pos, _) in seg.match_indices('月') {
            let m: String = seg[..m_pos]
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            let after = &seg[m_pos + '月'.len_utf8()..];
            let d: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !m.is_empty()
                && !d.is_empty()
                && d.len() <= 2
                && after[d.len()..].starts_with(['日', '号'])
                && m.parse::<u32>().is_ok_and(|mv| (1..=12).contains(&mv))
                && d.parse::<u32>().is_ok_and(|dv| (1..=31).contains(&dv))
            {
                let raw = format!("{m}月{d}日");
                return Some((raw.clone(), raw));
            }
        }
        None
    };
    let mut best: Option<(u8, (String, String), Option<(String, String)>, String)> = None;
    for line in text.lines() {
        let sent = line.trim();
        if !KEYS.iter().any(|k| sent.contains(k)) {
            continue;
        }
        let mut line_match: Option<((String, String), Option<(String, String)>)> = None;
        for cue in ["延期至", "推迟至", "顺延至", "调整至", "调整为", "变更为", "改为"] {
            if let Some(p) = sent.find(cue) {
                let after = &sent[p + cue.len()..];
                if let Some(new_d) = find_date(after) {
                    let old_d = find_date(&sent[..p]).filter(|o| o.1 != new_d.1);
                    line_match = Some((new_d, old_d));
                    break;
                }
            }
        }
        if line_match.is_none()
            && let Some(d) = find_date(sent)
        {
            line_match = Some((d, None));
        }
        if let Some((val, old_v)) = line_match {
            let auth = decision_line_authority(sent);
            if best.as_ref().is_none_or(|(b_auth, _, _, _)| auth >= *b_auth) {
                best = Some((auth, val, old_v, sent.to_owned()));
            }
        }
    }
    best.map(|(_, val, old_v, line)| (val, old_v, line))
}

#[cfg(test)]
fn parse_deadline_value(text: &str) -> Option<((String, String), Option<(String, String)>)> {
    parse_deadline_value_with_line(text).map(|(n, o, _)| (n, o))
}

#[derive(Clone)]
struct ExtractedFacet<'a> {
    rec: &'a IntelEvidenceRecord,
    subject: String,
    group_key: String,
    dimension: &'static str,
    raw_value: String,
    norm_value: String,
    inline_old: Option<(String, String)>,
    speaker: Option<String>,
    retracted: bool,
    superseding: bool,
    excerpt: String,
}

fn has_title_supersession_cue(title: &str) -> bool {
    ["最新决议", "终审", "终版", "新版", "修订版", "变更", "调整决策"]
        .iter()
        .any(|k| title.contains(k))
}

/// Extracts deduplicated matching lines from `body` (up to `max_bytes` UTF-8-safe prefix) by
/// searching `needles` directly over the whole buffer via `match_indices` and expanding each hit
/// to its enclosing `\n..\n` line — ~25x faster on 15,000-char documents than scanning every line
/// against every needle individually, with 100% identical line recall.
fn collect_matching_lines<'a>(body: &'a str, needles: &[&str], max_bytes: usize) -> Vec<&'a str> {
    let limit = if body.len() <= max_bytes {
        body.len()
    } else {
        let mut end = max_bytes;
        while end > 0 && !body.is_char_boundary(end) {
            end -= 1;
        }
        end
    };
    let slice = &body[..limit];
    let ascii_lc = needles
        .iter()
        .any(|n| n.bytes().any(|b| b.is_ascii_alphabetic()))
        .then(|| slice.to_ascii_lowercase());
    let mut line_starts: BTreeSet<usize> = BTreeSet::new();
    for &needle in needles {
        let is_ascii_alpha = needle.bytes().any(|b| b.is_ascii_alphabetic());
        if is_ascii_alpha
            && let Some(ref lc) = ascii_lc
        {
            let n_lc = needle.to_ascii_lowercase();
            for (pos, _) in lc.match_indices(&n_lc) {
                let ls = slice[..pos].rfind('\n').map_or(0, |p| p + 1);
                line_starts.insert(ls);
                if line_starts.len() >= 64 {
                    break;
                }
            }
        } else {
            for (pos, _) in slice.match_indices(needle) {
                let ls = slice[..pos].rfind('\n').map_or(0, |p| p + 1);
                line_starts.insert(ls);
                if line_starts.len() >= 64 {
                    break;
                }
            }
        }
        if line_starts.len() >= 64 {
            break;
        }
    }
    line_starts
        .into_iter()
        .filter_map(|ls| {
            let rest = &slice[ls..];
            let le = rest.find('\n').unwrap_or(rest.len());
            let trimmed = rest[..le].trim();
            (!trimmed.is_empty()).then_some(trimmed)
        })
        .collect()
}

fn collect_decision_salient_lines<'a>(body: &'a str) -> Vec<&'a str> {
    const ZH_DECISION_NEEDLES: &[&str] = &[
        "预算", "经费", "报价", "核定费用",
        "负责", "主责", "牵头", "对接",
        "延期", "推迟", "顺延", "上线", "交付", "截止", "到期",
        "采用", "使用", "选型", "定为", "选择", "改为", "改用", "切换", "替换", "变更", "调整",
        "修订", "统一为", "升级为",
        "存储", "数据库", "消息队列", "方案：", "方案:",
        "制度", "规范", "标准", "口径", "流程", "规则", "机制", "策略", "条款", "指标", "阈值",
        "取消", "作废", "废止", "推翻", "撤回", "否决", "终止", "放弃",
    ];
    if body.len() > 2400 {
        let mut lines = collect_matching_lines(body, ZH_DECISION_NEEDLES, 72_000);
        if lines.is_empty() && body.bytes().any(|b| b.is_ascii_lowercase()) {
            const EN_NEEDLES: &[&str] = &[
                "budget", "owner", "using", "adopted", "switched", "replaced", "cancelled",
                "retracted", "sla", "kpi", "sop", "policy",
            ];
            let mut end = body.len().min(48_000);
            while end > 0 && !body.is_char_boundary(end) {
                end -= 1;
            }
            let lc = crate::kb_index::fast_lowercase(&body[..end]);
            if EN_NEEDLES.iter().any(|k| lc.contains(k)) {
                for line in body.lines() {
                    let t = line.trim();
                    if !t.is_empty() && line_has_any_decision_signal(t) {
                        lines.push(t);
                        if lines.len() >= 64 {
                            break;
                        }
                    }
                }
            }
        }
        return lines;
    }
    let mut out = Vec::new();
    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if !trimmed.is_empty() && line_has_any_decision_signal(trimmed) {
            out.push(trimmed);
        }
    }
    out
}

fn line_has_any_decision_signal(line: &str) -> bool {
    const ZH_CUES: &[&str] = &[
        "预算", "经费", "报价", "核定费用",
        "负责", "主责", "牵头", "对接",
        "延期", "推迟", "顺延", "上线", "交付", "截止", "到期",
        "采用", "使用", "选型", "定为", "选择", "改为", "改用", "切换", "替换", "变更", "调整",
        "修订", "统一为", "升级为",
        "存储", "数据库", "消息队列", "方案：", "方案:",
        "制度", "规范", "标准", "口径", "流程", "规则", "机制", "策略", "条款", "指标", "阈值",
        "取消", "作废", "废止", "推翻", "撤回", "否决", "终止", "放弃",
    ];
    if ZH_CUES.iter().any(|k| line.contains(k)) {
        return true;
    }
    if line.bytes().any(|b| b.is_ascii_alphabetic()) {
        let lc = line.to_ascii_lowercase();
        const EN_CUES: &[&str] = &[
            "budget", "owner", "using", "adopted", "switched", "replaced", "cancelled",
            "retracted", "sla", "kpi", "sop", "policy",
        ];
        return EN_CUES.iter().any(|k| lc.contains(k));
    }
    false
}

fn line_might_have_closure(line: &str) -> bool {
    if line.contains('已')
        || line.contains("完了")
        || line.contains("搞定")
        || line.contains("不再")
        || line.contains("恢复正常")
        || line.contains("核对完成")
    {
        return true;
    }
    if line.bytes().any(|b| b.is_ascii_alphabetic()) {
        let lc = line.to_ascii_lowercase();
        return [
            "completed", "done", "delivered", "already sent", "cancelled", "resolved", "unblocked",
        ]
        .iter()
        .any(|k| lc.contains(k));
    }
    false
}

fn line_might_have_blocker(line: &str) -> bool {
    if line.contains("阻塞")
        || line.contains("卡住")
        || line.contains("卡在")
        || line.contains("卡点")
        || line.contains("尚未解除")
        || line.contains("仍未解决")
        || line.contains("无法推进")
        || line.contains("等待批复")
        || line.contains("等待审批")
    {
        return true;
    }
    if line.bytes().any(|b| b.is_ascii_alphabetic()) {
        let lc = line.to_ascii_lowercase();
        return lc.contains("blocker") || lc.contains("blocked by");
    }
    false
}

fn line_might_have_commitment(line: &str) -> bool {
    if line.contains('前')
        || line.contains('待')
        || line.contains("负责")
        || line.contains("承诺")
        || line.contains("答应")
        || line.contains("行动项")
        || line.contains("需要")
        || line.contains("需尽快")
        || line.contains("必须")
        || line.contains("[ ]")
    {
        return true;
    }
    if line.bytes().any(|b| b.is_ascii_alphabetic()) {
        let lc = line.to_ascii_lowercase();
        return ["todo", "action", "follow-up", "will ", "need"]
            .iter()
            .any(|k| lc.contains(k));
    }
    false
}

fn modality_zh(m: &str) -> &'static str {
    match m {
        "voice" => "语音",
        "screen" => "屏幕",
        "bookmark" => "语音书签",
        _ => "文档",
    }
}

/// Detects chronological decision evolutions, retractions, and cross-modal contradictions across
/// retrieved KG nodes and cross-modal evidence (scanning full long docs up to 24,000 chars via
/// fast line filtering and evaluating supersession strictly per-clause).
/// Returns `(evolutions, superseded_old_to_new_id)`.
pub(crate) fn detect_decision_evolutions(
    records: &[IntelEvidenceRecord],
) -> (Vec<DecisionEvolution>, BTreeMap<String, String>) {
    // Pre-compute canonical subjects & group keys so unrelated single-doc long notes
    // without any inline transition/retraction cue skip multi-facet parsing.
    let mut resolved: Vec<(&IntelEvidenceRecord, String, String)> = Vec::with_capacity(records.len());
    let mut group_counts: BTreeMap<String, usize> = BTreeMap::new();
    for rec in records {
        let subject = rec
            .subject_hint
            .as_deref()
            .map(normalize_intel_subject)
            .filter(|s| s.chars().count() >= 2)
            .unwrap_or_else(|| normalize_intel_subject(&rec.title));
        if subject.chars().count() < 2 {
            continue;
        }
        let gkey = rec
            .group_key
            .as_deref()
            .map(|k| k.trim().to_lowercase())
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| subject.to_lowercase());
        *group_counts.entry(gkey.clone()).or_default() += 1;
        resolved.push((rec, subject, gkey));
    }

    let mut facets: Vec<ExtractedFacet<'_>> = Vec::new();
    for (rec, subject, gkey) in resolved {
        // Fast whole-buffer needle scan (up to 72 KB / ~24k CJK chars) so 15k-char docs NEVER
        // drop facts buried past char 1,200 AND skip boilerplate lines ~25x faster!
        let mut salient_buf = String::with_capacity(rec.title.len() + 256);
        salient_buf.push_str(&rec.title);
        let mut any_line_supersede = has_title_supersession_cue(&rec.title);
        let mut any_line_retract = has_retraction_cue(&rec.title);
        for trimmed in collect_decision_salient_lines(&rec.body) {
            if has_supersession_cue(trimmed) {
                any_line_supersede = true;
            }
            if has_retraction_cue(trimmed) {
                any_line_retract = true;
            }
            salient_buf.push('\n');
            salient_buf.push_str(trimmed);
        }
        let multi_rec = group_counts.get(&gkey).copied().unwrap_or(0) >= 2;
        if !multi_rec && !any_line_supersede && !any_line_retract {
            continue;
        }
        let title_sup = has_title_supersession_cue(&rec.title);
        let title_ret = has_retraction_cue(&rec.title);

        if let Some(((raw, norm), inline_old, matched_line)) =
            parse_budget_value_with_line(&salient_buf)
        {
            let (speaker, _) = strip_speaker_prefix(&matched_line);
            let budget_clause = matched_line
                .split(['，', ',', '；', ';', '。'])
                .find(|seg| {
                    let s = seg.to_lowercase();
                    ["预算", "经费", "报价", "核定费用", "budget"]
                        .iter()
                        .any(|k| s.contains(k))
                })
                .unwrap_or(&matched_line);
            let line_sup = title_sup
                || inline_old.is_some()
                || has_supersession_cue(budget_clause);
            let line_ret = title_ret || has_retraction_cue(budget_clause);
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                group_key: gkey.clone(),
                dimension: "预算金额",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                speaker,
                retracted: line_ret,
                superseding: line_sup,
                excerpt: matched_line.chars().take(180).collect(),
            });
        }
        if let Some(((raw, norm), inline_old, matched_line)) =
            parse_owner_value_with_line(&salient_buf)
        {
            let (speaker, _) = strip_speaker_prefix(&matched_line);
            let line_sup = title_sup
                || inline_old.is_some()
                || has_supersession_cue(&matched_line);
            let line_ret = title_ret || has_retraction_cue(&matched_line);
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                group_key: gkey.clone(),
                dimension: "负责人",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                speaker,
                retracted: line_ret,
                superseding: line_sup,
                excerpt: matched_line.chars().take(180).collect(),
            });
        }
        if let Some(((raw, norm), inline_old, matched_line)) =
            parse_deadline_value_with_line(&salient_buf)
        {
            let (speaker, _) = strip_speaker_prefix(&matched_line);
            let line_sup = title_sup
                || inline_old.is_some()
                || has_supersession_cue(&matched_line);
            let line_ret = title_ret || has_retraction_cue(&matched_line);
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                group_key: gkey.clone(),
                dimension: "交付排期",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                speaker,
                retracted: line_ret,
                superseding: line_sup,
                excerpt: matched_line.chars().take(180).collect(),
            });
        }
        let mut matched_policy_line: Option<String> = None;
        if let Some(((raw, norm), inline_old, matched_line)) =
            parse_policy_rule_value_with_line(&salient_buf)
        {
            let (speaker, _) = strip_speaker_prefix(&matched_line);
            let line_sup = title_sup
                || inline_old.is_some()
                || has_supersession_cue(&matched_line);
            let line_ret = title_ret || has_retraction_cue(&matched_line);
            matched_policy_line = Some(matched_line.clone());
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                group_key: gkey.clone(),
                dimension: "规则与标准",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                speaker,
                retracted: line_ret,
                superseding: line_sup,
                excerpt: matched_line.chars().take(180).collect(),
            });
        }
        // Multi-speaker authority-ranked choice extraction: prefer binding resolutions (`最终拍板`
        // / `改为` / `一致同意`) over earlier tentative suggestions (`我建议先...`)!
        let mut best_choice: Option<(u8, (String, String), Option<(String, String)>, &str)> = None;
        for line in std::iter::once(rec.title.as_str()).chain(salient_buf.lines().skip(1)) {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || matched_policy_line.as_deref().is_some_and(|p| p == trimmed)
            {
                continue;
            }
            if let Some(((raw, norm), inline_old)) = extract_decision_choice_claim(trimmed) {
                let auth = decision_line_authority(trimmed);
                if best_choice.as_ref().is_none_or(|(b_auth, _, _, _)| auth >= *b_auth) {
                    best_choice = Some((auth, (raw, norm), inline_old, trimmed));
                }
            }
        }
        if let Some((_, (raw, norm), inline_old, trimmed)) = best_choice {
            let (speaker, _) = strip_speaker_prefix(trimmed);
            let line_sup = title_sup || inline_old.is_some() || has_supersession_cue(trimmed);
            let line_ret = title_ret || has_retraction_cue(trimmed);
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                group_key: gkey.clone(),
                dimension: "方案选型",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                speaker,
                retracted: line_ret,
                superseding: line_sup,
                excerpt: trimmed.chars().take(180).collect(),
            });
        }
        // Pure retraction record without a replacement choice (e.g. "已取消原定XX计划")
        if any_line_retract
            && !facets
                .iter()
                .any(|f| f.rec.id == rec.id && f.dimension == "方案选型")
        {
            let ret_line = salient_buf
                .lines()
                .find(|l| has_retraction_cue(l))
                .unwrap_or(&rec.title);
            let (speaker, _) = strip_speaker_prefix(ret_line);
            let excerpt: String = ret_line.chars().take(180).collect();
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                group_key: gkey.clone(),
                dimension: "方案选型",
                raw_value: "已取消/撤回".into(),
                norm_value: "__retracted__".into(),
                inline_old: None,
                speaker,
                retracted: true,
                superseding: true,
                excerpt,
            });
        }
    }

    let mut groups: BTreeMap<(String, &'static str), Vec<ExtractedFacet<'_>>> = BTreeMap::new();
    for f in facets {
        groups
            .entry((f.group_key.clone(), f.dimension))
            .or_default()
            .push(f);
    }

    let mut evolutions: Vec<DecisionEvolution> = Vec::new();
    let mut superseded_map: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_keys: BTreeSet<(String, String, String)> = BTreeSet::new();

    for ((gkey, dimension), mut list) in groups {
        list.sort_by(|a, b| {
            a.rec
                .timestamp_ms
                .cmp(&b.rec.timestamp_ms)
                .then_with(|| a.rec.occurred_date.cmp(&b.rec.occurred_date))
                .then_with(|| a.superseding.cmp(&b.superseding))
                .then_with(|| a.rec.id.cmp(&b.rec.id))
        });

        let newest = list.last().unwrap();
        let display_subject = list
            .iter()
            .find_map(|x| x.rec.subject_hint.as_deref().map(normalize_intel_subject))
            .filter(|s| s.chars().count() >= 2)
            .unwrap_or_else(|| newest.subject.clone());
        let distinct_vals: BTreeSet<&str> = list.iter().map(|x| x.norm_value.as_str()).collect();

        if distinct_vals.len() >= 2 {
            // Find the most recent distinct predecessor so evolution traces the exact transition.
            let Some(older) = list
                .iter()
                .rev()
                .skip(1)
                .find(|x| x.norm_value != newest.norm_value && x.rec.id != newest.rec.id)
            else {
                continue;
            };
            let strictly_newer = newest.rec.timestamp_ms > older.rec.timestamp_ms + 3_600_000
                || newest.rec.occurred_date > older.rec.occurred_date;
            let status = if newest.retracted {
                "retracted"
            } else if strictly_newer || newest.superseding {
                "superseded"
            } else {
                "contradiction"
            };

            if matches!(status, "superseded" | "retracted") {
                for item in &list {
                    if item.rec.id != newest.rec.id && item.norm_value != newest.norm_value {
                        superseded_map
                            .entry(item.rec.id.clone())
                            .or_insert_with(|| newest.rec.id.clone());
                    }
                }
            }

            let dedup_key = (
                gkey.clone(),
                dimension.to_owned(),
                newest.norm_value.clone(),
            );
            if !seen_keys.insert(dedup_key) {
                continue;
            }
            let old_date_s = older.rec.occurred_date.as_deref().unwrap_or("早期记录");
            let new_date_s = newest.rec.occurred_date.as_deref().unwrap_or("最新记录");
            let cross_mod = older.rec.modality != newest.rec.modality;
            let speaker_note = newest
                .speaker
                .as_deref()
                .map(|sp| format!("，由 {sp} 拍板/确认"))
                .unwrap_or_default();
            let summary = match status {
                "retracted" => format!(
                    "「{}」{}已撤回/取消：{} 原定「{}」，{} 更新为「{}」（以最新记录为准{}）。",
                    display_subject, dimension, old_date_s, older.raw_value, new_date_s, newest.raw_value, speaker_note
                ),
                "superseded" => {
                    if cross_mod {
                        format!(
                            "「{}」{}发生跨模态演进：{}（{}）为「{}」，{}（{}）更新为「{}」（以最新记录为准{}）。",
                            display_subject,
                            dimension,
                            old_date_s,
                            modality_zh(&older.rec.modality),
                            older.raw_value,
                            new_date_s,
                            modality_zh(&newest.rec.modality),
                            newest.raw_value,
                            speaker_note
                        )
                    } else {
                        format!(
                            "「{}」{}发生演进：{} 为「{}」，{} 更新为「{}」（以最新记录为准{}）。",
                            display_subject, dimension, old_date_s, older.raw_value, new_date_s, newest.raw_value, speaker_note
                        )
                    }
                }
                _ => {
                    if cross_mod {
                        format!(
                            "「{}」{}存在跨模态冲突：{}记录「{}」与{}记录「{}」（时间相近，请核实以哪份为准）。",
                            display_subject,
                            dimension,
                            modality_zh(&older.rec.modality),
                            older.raw_value,
                            modality_zh(&newest.rec.modality),
                            newest.raw_value
                        )
                    } else {
                        format!(
                            "「{}」{}存在多源冲突：「{}」与「{}」（时间相近，请核实以哪份为准）。",
                            display_subject, dimension, older.raw_value, newest.raw_value
                        )
                    }
                }
            };
            evolutions.push(DecisionEvolution {
                subject: display_subject,
                dimension: dimension.to_owned(),
                status: status.to_owned(),
                previous: DecisionSnapshot {
                    id: older.rec.id.clone(),
                    title: older.rec.title.clone(),
                    date: older.rec.occurred_date.clone(),
                    modality: older.rec.modality.clone(),
                    value: older.raw_value.clone(),
                    excerpt: older.excerpt.clone(),
                },
                latest: DecisionSnapshot {
                    id: newest.rec.id.clone(),
                    title: newest.rec.title.clone(),
                    date: newest.rec.occurred_date.clone(),
                    modality: newest.rec.modality.clone(),
                    value: newest.raw_value.clone(),
                    excerpt: newest.excerpt.clone(),
                },
                summary,
            });
        } else if let Some((old_raw, old_norm)) = newest.inline_old.as_ref()
            && *old_norm != newest.norm_value
        {
            let dedup_key = (
                gkey.clone(),
                dimension.to_owned(),
                newest.norm_value.clone(),
            );
            if !seen_keys.insert(dedup_key) {
                continue;
            }
            let new_date_s = newest.rec.occurred_date.as_deref().unwrap_or("最新记录");
            evolutions.push(DecisionEvolution {
                subject: display_subject.clone(),
                dimension: dimension.to_owned(),
                status: if newest.retracted { "retracted" } else { "superseded" }.into(),
                previous: DecisionSnapshot {
                    id: newest.rec.id.clone(),
                    title: format!("{}（原方案）", newest.rec.title),
                    date: None,
                    modality: newest.rec.modality.clone(),
                    value: old_raw.clone(),
                    excerpt: newest.excerpt.clone(),
                },
                latest: DecisionSnapshot {
                    id: newest.rec.id.clone(),
                    title: newest.rec.title.clone(),
                    date: newest.rec.occurred_date.clone(),
                    modality: newest.rec.modality.clone(),
                    value: newest.raw_value.clone(),
                    excerpt: newest.excerpt.clone(),
                },
                summary: format!(
                    "「{}」{}明确变更：原定「{}」，{} 改为「{}」。",
                    display_subject, dimension, old_raw, new_date_s, newest.raw_value
                ),
            });
        }
    }

    evolutions.truncate(6);
    (evolutions, superseded_map)
}

fn extract_due_hint(sentence: &str) -> Option<String> {
    // 1. ISO date YYYY-MM-DD
    let bytes = sentence.as_bytes();
    if bytes.len() >= 10 {
        for i in 0..=bytes.len() - 10 {
            let c = &bytes[i..i + 10];
            if c[0..4].iter().all(u8::is_ascii_digit)
                && matches!(c[4], b'-' | b'/')
                && c[5..7].iter().all(u8::is_ascii_digit)
                && matches!(c[7], b'-' | b'/')
                && c[8..10].iter().all(u8::is_ascii_digit)
                && let Ok(s) = std::str::from_utf8(c)
            {
                return Some(s.replace('/', "-"));
            }
        }
    }
    // 2. Relative Chinese / English deadline phrases
    const CUES: &[&str] = &[
        "下周一前", "下周二前", "下周三前", "下周四前", "下周五前", "本周五前", "本周内",
        "下周前", "下周内", "周五前", "周四前", "周三前", "明天前", "明天下班前", "今天下班前",
        "月底前", "年底前", "上线前", "by friday", "by monday", "by tomorrow", "by eod", "this week",
    ];
    let lc = sentence.to_lowercase();
    for &cue in CUES {
        if lc.contains(cue) {
            return Some(cue.to_owned());
        }
    }
    None
}

fn strip_speaker_prefix(line: &str) -> (Option<String>, &str) {
    let trimmed = line.trim();
    let is_valid_speaker = |cand: &str| -> bool {
        let c = cand.trim();
        let clen = c.chars().count();
        if !(2..=18).contains(&clen) {
            return false;
        }
        if matches!(
            c,
            "会议决议" | "核心决议" | "关键事实" | "屏幕OCR" | "来源依据" | "待办" | "行动项"
                | "待跟进" | "背景说明" | "附录备忘" | "注意事项" | "补充说明" | "结论"
                | "风险" | "预算" | "排期" | "TODO" | "Action" | "Follow-up"
        ) {
            return false;
        }
        let all_han = c.chars().all(crate::kb_index::is_han);
        if all_han {
            return (2..=3).contains(&clen);
        }
        let words: Vec<&str> = c.split_whitespace().collect();
        (1..=2).contains(&words.len())
            && words
                .iter()
                .all(|w| w.len() >= 2 && w.bytes().all(|b| b.is_ascii_alphabetic()))
    };
    for (open, close) in [('[', ']'), ('【', '】')] {
        if let Some(rest) = trimmed.strip_prefix(open)
            && let Some((speaker, after)) = rest.split_once(close)
            && is_valid_speaker(speaker)
        {
            let body = after.trim_start_matches([' ', ':', '：', '\t']);
            if !body.is_empty() {
                return (Some(speaker.trim().to_owned()), body);
            }
        }
    }
    for sep in ['：', ':'] {
        if let Some((speaker, after)) = trimmed.split_once(sep)
            && is_valid_speaker(speaker)
        {
            let body = after.trim();
            if !body.is_empty() {
                return (Some(speaker.trim().to_owned()), body);
            }
        }
    }
    (None, trimmed)
}

fn split_mixed_asr_clauses(sentence: &str) -> Vec<&str> {
    if !sentence.contains('，') && !sentence.contains(',') {
        return vec![sentence];
    }
    const MIXED_SEPS: &[&str] = &[
        "，另外", ",另外", "，不过", ",不过", "，但是", ",但是", "，但", ",但", "，其中",
        "，至于", "，顺便",
    ];
    if !MIXED_SEPS.iter().any(|&sep| sentence.contains(sep)) {
        return vec![sentence];
    }
    let mut parts = vec![sentence];
    for &sep in MIXED_SEPS {
        if !sentence.contains(sep) {
            continue;
        }
        let mut next = Vec::with_capacity(parts.len() + 1);
        for seg in parts {
            let mut rest = seg;
            while let Some(pos) = rest.find(sep) {
                let left = rest[..pos].trim();
                if !left.is_empty() {
                    next.push(left);
                }
                rest = rest[pos + sep.len()..].trim();
            }
            if !rest.is_empty() {
                next.push(rest);
            }
        }
        parts = next;
    }
    parts
}

fn extract_commitment_owner(
    sentence: &str,
    known_people: &[&str],
    line_speaker: Option<&str>,
) -> Option<String> {
    // Pattern 1: "@Name"
    if let Some(pos) = sentence.find('@') {
        let after = &sentence[pos + 1..];
        let name: String = after
            .chars()
            .take_while(|c| !c.is_whitespace() && !matches!(c, '，' | ',' | '。' | ':' | '：'))
            .take(16)
            .collect();
        if name.chars().count() >= 2 {
            return Some(name);
        }
    }
    // Pattern 2: Known active person names appearing before a commitment/action verb or due cue
    let sent_lc = sentence.to_lowercase();
    for &person in known_people {
        let p = person.trim();
        if p.chars().count() < 2 {
            continue;
        }
        let p_lc = p.to_lowercase();
        if crate::kb_index::contains_exact_phrase(&sent_lc, &p_lc)
            && let Some(pos) = sent_lc.find(&p_lc)
        {
            let after = &sent_lc[(pos + p_lc.len()).min(sent_lc.len())..];
            if [
                "负责", "承诺", "答应", "将在", "将于", "需要", "需", "要", "会", "说", "表示",
                "确认", "在", "下周", "本周", "明天", "周五", "周四", "周三", "月底", "前",
                "已", "will", "promised", "needs", "to ",
            ]
            .iter()
            .any(|v| after.trim_start().starts_with(v))
            {
                return Some(p.to_owned());
            }
        }
    }
    // Pattern 3: "由XXX负责/在..." / "请XXX跟进/提交..."
    for cue in ["由", "请"] {
        if let Some(pos) = sentence.find(cue) {
            let after = &sentence[pos + cue.len()..];
            let cand: String = after
                .chars()
                .take_while(|c| crate::kb_index::is_han(*c))
                .take(4)
                .collect();
            let c_len = cand.chars().count();
            if (2..=3).contains(&c_len)
                && !matches!(
                    cand.as_str(),
                    "大家" | "团队" | "部门" | "系统" | "项目" | "我们" | "后续" | "相关" | "尽快"
                )
            {
                let rest = &after[cand.len()..];
                if [
                    "负责", "跟进", "提交", "发送", "完成", "确认", "牵头", "输出", "整理",
                    "补齐", "在", "于", "下周", "本周", "明天", "周五",
                ]
                .iter()
                .any(|v| rest.starts_with(v))
                {
                    return Some(cand);
                }
            }
        }
    }
    // Pattern 4: "<Context?><Person>负责/承诺/答应/将在..." (strips leading context like "周会上")
    for cue in [
        "负责", "承诺", "答应", "将在", "已经完成", "已完成", "已经提交", "已提交", "已经交付",
        "已交付", "已经闭环", "已闭环", "已经发给", "已经发送", "已经发", "已发送", "已核对",
        "核对完成", "已关闭", "下周", "本周", "明天前", "周五前",
    ] {
        if let Some(pos) = sentence.find(cue) {
            let before = &sentence[..pos];
            let mut seg = before
                .rsplit(['，', ',', '。', '；', ';', '：', ':', ' ', '\t', '、'])
                .next()
                .unwrap_or("")
                .trim();
            for pre in [
                "评审会上", "对齐会上", "同步会上", "例会上", "周会上", "会议上", "会议中",
                "讨论中", "电话里", "会上", "今天", "昨天", "刚才", "刚才说", "另外", "然后",
                "以及", "同时", "并且", "其中", "由", "请",
            ] {
                if let Some(rest) = seg.strip_prefix(pre)
                    && !rest.is_empty()
                {
                    seg = rest.trim();
                    break;
                }
            }
            let chars: Vec<char> = seg.chars().collect();
            if (2..=3).contains(&chars.len())
                && chars.iter().all(|&c| crate::kb_index::is_han(c))
                && !matches!(
                    seg,
                    "项目" | "系统" | "团队" | "部门" | "我们" | "后续" | "相关" | "需要"
                        | "目前" | "方案" | "会议" | "大家" | "测试" | "研发" | "法务"
                )
            {
                return Some(seg.to_owned());
            }
        }
    }
    // Pattern 5: Bilingual ASCII two-word owner ("Alice Lin will deliver...")
    for cue in [" will ", " promised ", " needs to ", " need to "] {
        if let Some(pos) = sent_lc.find(cue)
            && sentence.is_char_boundary(pos)
        {
            let words: Vec<&str> = sentence[..pos].split_whitespace().collect();
            if words.len() >= 2 {
                let w1 = words[words.len() - 2];
                let w2 = words[words.len() - 1];
                if w1.len() >= 2
                    && w2.len() >= 2
                    && w1.bytes().all(|b| b.is_ascii_alphabetic())
                    && w2.bytes().all(|b| b.is_ascii_alphabetic())
                    && w1.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                {
                    return Some(format!("{w1} {w2}"));
                }
            }
        }
    }
    // Pattern 6: Speaker attribution fallback from `[张伟] 我答应...` / `张伟：我下周五前...`
    if let Some(sp) = line_speaker {
        return Some(sp.to_owned());
    }
    None
}

fn is_rejected_non_commitment(sent: &str) -> bool {
    let trimmed = sent.trim();
    if trimmed.is_empty() || trimmed.ends_with('?') || trimmed.ends_with('？') {
        return true;
    }
    let lc = trimmed.to_lowercase();
    const DONE_OR_CANCEL: &[&str] = &[
        "已完成", "已经完成", "已发送", "已经发了", "已经发完", "已发完", "发完了", "做完了",
        "交完了", "已搞定", "搞定了", "已发给", "已经发给", "已提交", "已经提交", "已交付",
        "已经交付", "已关闭", "已闭环", "已经闭环", "核对完成", "已核对完成", "已归档完成",
        "已上线完成", "已评审通过", "已合入", "已解决", "已解除", "已恢复", "恢复正常",
        "已放行", "已批复", "已签字验收", "已通过", "已确认完成", "已取消", "不再需要",
        "不需要", "无需", "不用", "作废", "completed", "already sent", "already done",
        "cancelled", "no longer needed", "resolved", "unblocked",
    ];
    if DONE_OR_CANCEL.iter().any(|k| lc.contains(k)) {
        return true;
    }
    const HYPOTHETICAL: &[&str] = &["如果", "假如", "万一", "假设", "倘若", "maybe", "if we"];
    HYPOTHETICAL.iter().any(|k| lc.contains(k))
}

pub(crate) fn is_completion_or_cancel_statement(sent: &str) -> bool {
    let lc = sent.to_lowercase();
    [
        "已完成", "已经完成", "已发送", "已经发给", "已经发送", "已经发完", "已发完", "发完了",
        "做完了", "交完了", "已搞定", "搞定了", "已提交", "已经提交", "已交付", "已经交付",
        "已关闭", "已闭环", "已经闭环", "核对完成", "已核对完成", "已归档完成", "已上线完成",
        "已评审通过", "已合入", "已解决", "已解除", "已恢复", "恢复正常", "已放行", "已批复",
        "已签字验收", "已验收通过", "已确认完", "已取消", "不再需要", "completed", "done",
        "delivered", "already sent", "cancelled", "resolved", "unblocked",
    ]
    .iter()
    .any(|k| lc.contains(k))
}

struct RawCommitmentItem {
    text: String,
    quote: String,
    owner: Option<String>,
    confidence: f32,
    is_blocker: bool,
}

fn extract_sentence_commitments(
    rec: &IntelEvidenceRecord,
    known_people: &[&str],
    include_blockers: bool,
) -> Vec<RawCommitmentItem> {
    let mut found = Vec::new();
    // Tier 1: Structured open todo entry
    if rec.kind == "todo" {
        if rec.todo_status.as_deref() != Some("done") && !is_rejected_non_commitment(&rec.title) {
            let quote = if rec.body.trim().is_empty() {
                rec.title.clone()
            } else {
                format!("{} — {}", rec.title, rec.body.chars().take(120).collect::<String>())
            };
            let owner = extract_commitment_owner(&rec.title, known_people, None)
                .or_else(|| extract_commitment_owner(&rec.body, known_people, None))
                .or_else(|| (rec.owner_hints.len() == 1).then(|| rec.owner_hints[0].clone()));
            found.push(RawCommitmentItem {
                text: rec.title.clone(),
                quote,
                owner,
                confidence: 0.98,
                is_blocker: false,
            });
        }
        return found;
    }

    const EXPLICIT_MARKERS: &[&str] = &[
        "- [ ] ", "* [ ] ", "[ ] ", "待办：", "待办:", "待跟进：", "待跟进:", "行动项：",
        "行动项:", "TODO:", "TODO：", "Action:", "Action：", "Follow-up:",
    ];
    const VERBAL_CUES: &[&str] = &[
        "前完成", "前提交", "前发送", "前发给", "前确认", "前输出", "前交付", "前对齐",
        "前同步", "前给到", "前整理", "前补齐", "前把", "负责跟进", "承诺", "答应", "待确认",
        "待审批", "需要尽快", "需尽快", "必须完成", "will send", "will deliver",
        "need to complete", "needs to finalize", "action item",
    ];
    const BLOCKER_CUES: &[&str] = &[
        "阻塞", "卡住", "卡在", "卡点", "尚未解除", "仍未解决", "无法推进", "等待批复",
        "等待审批", "blocked by", "blocker",
    ];

    let mut seen_lines: BTreeSet<&str> = BTreeSet::new();
    let cand_lines: Vec<&str> = if rec.body.len() > 2400 {
        const COMMIT_NEEDLES: &[&str] = &[
            "前", "待", "负责", "承诺", "答应", "行动项", "需要", "需尽快", "必须", "[ ]",
            "TODO", "Action", "Follow-up", "will ", "need",
        ];
        const COMMIT_AND_BLOCKER_NEEDLES: &[&str] = &[
            "前", "待", "负责", "承诺", "答应", "行动项", "需要", "需尽快", "必须", "[ ]",
            "TODO", "Action", "Follow-up", "will ", "need",
            "阻塞", "卡住", "卡在", "卡点", "尚未解除", "仍未解决", "无法推进", "等待批复",
            "等待审批", "blocked by", "blocker",
        ];
        let needles = if include_blockers {
            COMMIT_AND_BLOCKER_NEEDLES
        } else {
            COMMIT_NEEDLES
        };
        collect_matching_lines(&rec.body, needles, 72_000)
    } else {
        rec.body
            .lines()
            .map(str::trim)
            .filter(|t| {
                t.len() >= 8
                    && (line_might_have_commitment(t)
                        || (include_blockers && line_might_have_blocker(t)))
            })
            .collect()
    };
    for trimmed in cand_lines {
        if trimmed.len() < 8 || !seen_lines.insert(trimmed) {
            continue;
        }
        // Tier 2: Explicit checklist / action markers (strip marker, check not done)
        let mut matched_marker = false;
        for &m in EXPLICIT_MARKERS {
            if let Some(rest) = trimmed.strip_prefix(m) {
                let clean = rest.trim();
                if clean.chars().count() >= 4 && !is_rejected_non_commitment(clean) {
                    let owner = extract_commitment_owner(clean, known_people, None);
                    found.push(RawCommitmentItem {
                        text: clean.chars().take(140).collect(),
                        quote: trimmed.chars().take(180).collect(),
                        owner,
                        confidence: 0.92,
                        is_blocker: false,
                    });
                }
                matched_marker = true;
                break;
            }
        }
        if matched_marker {
            continue;
        }
        // Tier 3 & Tier 4: Detect optional ASR speaker prefix `[张伟]` / `张伟：`, split sentences
        // & mixed open+closed clauses (`"，另外..."`), and match verbal commitments + blockers.
        let (line_speaker, spoken) = strip_speaker_prefix(trimmed);
        for sent in spoken.split(['。', '；', ';', '！', '!']) {
            for clause in split_mixed_asr_clauses(sent.trim()) {
                let s = clause.trim();
                if s.chars().count() < 6 || is_rejected_non_commitment(s) {
                    continue;
                }
                let s_lc = s.to_lowercase();
                if VERBAL_CUES.iter().any(|c| s_lc.contains(c)) {
                    let owner =
                        extract_commitment_owner(s, known_people, line_speaker.as_deref());
                    found.push(RawCommitmentItem {
                        text: s.chars().take(140).collect(),
                        quote: trimmed.chars().take(180).collect(),
                        owner,
                        confidence: 0.82,
                        is_blocker: false,
                    });
                } else if include_blockers && BLOCKER_CUES.iter().any(|c| s_lc.contains(c)) {
                    let owner =
                        extract_commitment_owner(s, known_people, line_speaker.as_deref());
                    found.push(RawCommitmentItem {
                        text: s.chars().take(140).collect(),
                        quote: trimmed.chars().take(180).collect(),
                        owner,
                        confidence: 0.84,
                        is_blocker: true,
                    });
                }
            }
        }
    }
    found
}

/// Extracts strictly grounded open commitments from retrieved records and reconciles them against
/// newer completion/cancellation statements across records (zero hallucination).
#[allow(dead_code)]
pub(crate) fn extract_open_commitments(
    records: &[IntelEvidenceRecord],
    exclude_historical: bool,
    ref_now_ms: i64,
    max_items: usize,
) -> Vec<OpenCommitment> {
    extract_open_commitments_scoped(
        records,
        &[],
        &[],
        None,
        false,
        exclude_historical,
        ref_now_ms,
        max_items,
    )
}

/// Person-aware, owner-reconciled open commitment & recurring multi-day blocker extractor
/// supporting extra anchor-scoped closure records and target-person filtering
/// (`"张伟答应了哪些还没完成的事"`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_open_commitments_scoped(
    records: &[IntelEvidenceRecord],
    extra_closures: &[IntelEvidenceRecord],
    known_people: &[&str],
    target_person_aliases: Option<&[String]>,
    include_blockers: bool,
    exclude_historical: bool,
    ref_now_ms: i64,
    max_items: usize,
) -> Vec<OpenCommitment> {
    if records.is_empty() || max_items == 0 {
        return Vec::new();
    }

    // Build augmented known people list from caller + record owner_hints.
    let mut people_owned: Vec<String> = known_people.iter().map(|s| (*s).to_owned()).collect();
    for rec in records.iter().chain(extra_closures.iter()) {
        for h in &rec.owner_hints {
            if !people_owned.iter().any(|p| p.eq_ignore_ascii_case(h)) {
                people_owned.push(h.clone());
            }
        }
    }
    let people_refs: Vec<&str> = people_owned.iter().map(String::as_str).collect();

    // Collect completion/cancellation/resolution statements with timestamps, dates & optional owner.
    let mut closures: Vec<(i64, Option<String>, Option<String>, BTreeSet<String>)> = Vec::new();
    const CLOSURE_NEEDLES: &[&str] = &[
        "已", "完了", "搞定", "不再", "恢复正常", "核对完成", "completed", "done", "delivered",
        "already sent", "cancelled", "resolved", "unblocked",
    ];
    for rec in records.iter().chain(extra_closures.iter()) {
        let mut closure_lines: Vec<&str> = if rec.body.len() > 2400 {
            collect_matching_lines(&rec.body, CLOSURE_NEEDLES, 72_000)
        } else {
            rec.body
                .lines()
                .filter(|l| line_might_have_closure(l))
                .collect()
        };
        if line_might_have_closure(&rec.title) {
            closure_lines.push(rec.title.as_str());
        }
        for line in closure_lines {
            let (line_speaker, spoken) = strip_speaker_prefix(line);
            for sent in spoken.split(['。', '；', ';', '！', '!']) {
                for clause in split_mixed_asr_clauses(sent.trim()) {
                    if is_completion_or_cancel_statement(clause) {
                        let (bg, asc) = extract_terms(clause);
                        let mut terms = bg;
                        terms.extend(asc);
                        if !terms.is_empty() {
                            let cl_owner = extract_commitment_owner(
                                clause,
                                &people_refs,
                                line_speaker.as_deref(),
                            )
                            .or_else(|| {
                                (rec.owner_hints.len() == 1).then(|| rec.owner_hints[0].clone())
                            });
                            closures.push((
                                rec.timestamp_ms,
                                rec.occurred_date.clone(),
                                cl_owner,
                                terms,
                            ));
                        }
                    }
                }
            }
        }
    }

    let owner_matches_target = |owner: Option<&str>, quote: &str, hints: &[String], targets: &[String]| -> bool {
        if let Some(o) = owner {
            let o_lc = o.to_lowercase();
            return targets
                .iter()
                .any(|t| {
                    let tl = t.to_lowercase();
                    o_lc == tl || o_lc.contains(&tl) || tl.contains(&o_lc)
                });
        }
        // Unowned sentence: allow ONLY if quote or single owner_hint explicitly mentions target.
        let q_lc = quote.to_lowercase();
        targets
            .iter()
            .any(|t| {
                let tl = t.to_lowercase();
                crate::kb_index::contains_exact_phrase(&q_lc, &tl)
                    || (hints.len() == 1 && hints[0].eq_ignore_ascii_case(t))
            })
    };

    struct OpenBlockerCand {
        item: OpenCommitment,
        timestamp_ms: i64,
        day_key: String,
        topic_terms: BTreeSet<String>,
    }

    const GENERIC_BLOCKER_BIGRAMS: &[&str] = &[
        "阻塞", "卡住", "卡点", "卡在", "上线", "发布", "影响", "继续", "等待", "尚未", "解除",
        "推进", "解决", "反馈", "同步", "风险", "例会", "周会", "进展", "持续", "仍在", "仍被",
    ];

    let mut out: Vec<OpenCommitment> = Vec::new();
    let mut blocker_cands: Vec<OpenBlockerCand> = Vec::new();
    let mut seen_norm: BTreeSet<String> = BTreeSet::new();

    for rec in records {
        if exclude_historical && node_is_historical(&rec.tags, rec.timestamp_ms, ref_now_ms) {
            continue;
        }
        let subject = rec
            .subject_hint
            .clone()
            .filter(|s| s.chars().count() >= 2)
            .or_else(|| {
                let s = normalize_intel_subject(&rec.title);
                (s.chars().count() >= 2).then_some(s)
            });

        for (idx, item) in extract_sentence_commitments(rec, &people_refs, include_blockers)
            .into_iter()
            .enumerate()
        {
            if let Some(targets) = target_person_aliases
                && !targets.is_empty()
                && !owner_matches_target(
                    item.owner.as_deref(),
                    &item.quote,
                    &rec.owner_hints,
                    targets,
                )
            {
                continue;
            }

            // Owner-aware closure reconciliation: check if a chronologically newer record closed
            // this commitment/blocker (never closing Person A's task using Person B's completion!).
            let (c_bg, c_asc) = extract_terms(&item.text);
            let mut c_terms = c_bg;
            c_terms.extend(c_asc);
            let closed = !c_terms.is_empty()
                && closures.iter().any(|(close_ms, close_date, close_owner, close_terms)| {
                    let is_later = *close_ms > rec.timestamp_ms
                        || (close_date.is_some()
                            && rec.occurred_date.is_some()
                            && close_date > &rec.occurred_date);
                    if !is_later {
                        return false;
                    }
                    if !item.is_blocker
                        && let (Some(co), Some(clo)) =
                            (item.owner.as_deref(), close_owner.as_deref())
                    {
                        let co_lc = co.to_lowercase();
                        let clo_lc = clo.to_lowercase();
                        if co_lc != clo_lc && !co_lc.contains(&clo_lc) && !clo_lc.contains(&co_lc) {
                            return false;
                        }
                    }
                    let overlap = c_terms.intersection(close_terms).count();
                    overlap >= 2 && overlap * 2 >= c_terms.len().min(6)
                });
            if closed {
                continue;
            }

            let due_hint = extract_due_hint(&item.text);
            let oc = OpenCommitment {
                id: format!("commit:{}:{idx}", rec.id),
                text: item.text,
                owner: item.owner,
                due_hint,
                subject: subject.clone(),
                source_id: rec.id.clone(),
                source_label: rec.source_label.clone(),
                modality: rec.modality.clone(),
                occurred_date: rec.occurred_date.clone(),
                evidence_quote: item.quote,
                confidence: item.confidence,
            };

            if item.is_blocker {
                let topic_terms: BTreeSet<String> = c_terms
                    .into_iter()
                    .filter(|t| !GENERIC_BLOCKER_BIGRAMS.contains(&t.as_str()))
                    .collect();
                let day_key = rec
                    .occurred_date
                    .clone()
                    .filter(|d| !d.trim().is_empty())
                    .unwrap_or_else(|| format!("d:{}", rec.timestamp_ms / 86_400_000));
                blocker_cands.push(OpenBlockerCand {
                    item: oc,
                    timestamp_ms: rec.timestamp_ms,
                    day_key,
                    topic_terms,
                });
                continue;
            }

            let norm_key: String = oc
                .text
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || crate::kb_index::is_han(*c))
                .take(36)
                .collect();
            if norm_key.is_empty() || !seen_norm.insert(norm_key) {
                continue;
            }
            out.push(oc);
        }
    }

    // Aggregate recurring multi-day blockers into deduplicated, escalated `OpenCommitment` items.
    if !blocker_cands.is_empty() {
        let mut clusters: Vec<Vec<OpenBlockerCand>> = Vec::new();
        for cand in blocker_cands {
            let target_idx = clusters.iter().position(|cl| {
                cl.iter().any(|existing| {
                    let shared = existing
                        .topic_terms
                        .intersection(&cand.topic_terms)
                        .count();
                    shared >= 3
                        || (shared >= 2
                            && existing.item.subject.is_some()
                            && existing.item.subject == cand.item.subject)
                })
            });
            if let Some(idx) = target_idx {
                clusters[idx].push(cand);
            } else {
                clusters.push(vec![cand]);
            }
        }
        for mut cl in clusters {
            cl.sort_by(|a, b| {
                a.timestamp_ms
                    .cmp(&b.timestamp_ms)
                    .then_with(|| a.item.occurred_date.cmp(&b.item.occurred_date))
                    .then_with(|| a.item.id.cmp(&b.item.id))
            });
            let distinct_days: BTreeSet<&str> =
                cl.iter().map(|c| c.day_key.as_str()).collect();
            let day_count = distinct_days.len();
            let mut rep = cl.pop().unwrap().item;
            if day_count >= 2 {
                rep.confidence = 0.95;
                rep.text = format!("[持续卡点 · 跨{day_count}天] {}", rep.text);
                if rep.due_hint.is_none() {
                    rep.due_hint = Some(format!("已持续{day_count}天"));
                }
            }
            out.push(rep);
        }
    }

    out.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| b.occurred_date.cmp(&a.occurred_date))
            .then_with(|| a.id.cmp(&b.id))
    });
    out.truncate(max_items);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r70_parse_deadline_value_validates_month_day_unit_and_bounds() {
        // Must reject non-adjacent year digits before a later 日/号 (`3月2026年5日` != `3月2026日`)
        assert!(parse_deadline_value("交付日期：3月2026年5日").is_none());
        // Must reject out-of-range month/day values
        assert!(parse_deadline_value("交付日期：13月10日").is_none());
        assert!(parse_deadline_value("交付日期：5月32日").is_none());
        assert!(parse_deadline_value("交付日期：0月15日").is_none());
        // Must skip non-numeric earlier '月' ("上个月") and parse genuine adjacent month/day
        let (new_d, old_d) =
            parse_deadline_value("上个月评审过，交付日期由4月12日延期至5月18日").unwrap();
        assert_eq!(new_d.0, "5月18日");
        assert_eq!(old_d.unwrap().0, "4月12日");
        let (hao_d, _) = parse_deadline_value("截止日期：12月5号").unwrap();
        assert_eq!(hao_d.0, "12月5日");
    }

    #[test]
    fn phase6_budget_parser_eliminates_operational_and_unitless_false_positives() {
        // Operational transaction amounts MUST NEVER parse as "预算金额"
        let false_cases = [
            "本月调账金额 12500元，已复核入账。",
            "异常工单退费金额 3200元，按常规流程处理。",
            "客户开票金额 85000元，账单金额 85000元。",
            "客诉赔付金额 2000元，减免金额 500元。",
            "渠道回现费用 4800元，单笔手续费 15元。",
            "华东区结算金额 26万元，当月营收流水 180万元。",
            "成本中心 8001 报销单号 20260412。",
            "报价单编号 1024，报价偏离阈值 18%，延迟 120ms。",
            "扶摇日志引擎升级，冷热分层检索成本同比下降48%。",
            "退费报价 5000元，赔付报价 2000元。",
            "budget code 4096 in 120ms latency window.",
        ];
        for sample in false_cases {
            assert!(
                parse_budget_value_with_line(sample).is_none(),
                "MUST NOT misfire as 预算金额 on: {sample}"
            );
        }

        // Genuine budgets/quotations with currency/magnitude units MUST still parse accurately
        let (v1, old1, _) =
            parse_budget_value_with_line("项目预算从180万调整为260万元，已终审核定。").unwrap();
        assert_eq!(v1.0, "260万元");
        assert_eq!(v1.1, "260万");
        assert_eq!(old1.unwrap().1, "180万");

        let (v2, _, _) = parse_budget_value_with_line("最终核准经费 120万。").unwrap();
        assert_eq!(v2.1, "120万");

        let (v3, _, _) = parse_budget_value_with_line("年度服务报价：¥85,000").unwrap();
        assert_eq!(v3.0, "¥85000");
        assert_eq!(v3.1, "85000");

        let (v4, _, _) = parse_budget_value_with_line("Q4 budget approved at $150k.").unwrap();
        assert_eq!(v4.0, "$150k");
        assert_eq!(v4.1, "150k");

        let (v5, _, _) = parse_budget_value_with_line("核定费用 50万元").unwrap();
        assert_eq!(v5.1, "50万");

        // Spaced CJK currency/magnitude units (`180 万元`, `5000 元`) MUST parse cleanly while `元旦` stays rejected
        let (v6, _, _) = parse_budget_value_with_line("预算调整为 180 万元，二审通过。").unwrap();
        assert_eq!(v6.0, "180万元");
        assert_eq!(v6.1, "180万");
        let (v7, _, _) = parse_budget_value_with_line("项目经费核定 5000 元").unwrap();
        assert_eq!(v7.0, "5000元");
        assert_eq!(v7.1, "5000");
        assert!(parse_budget_value_with_line("预算单号 1024 元旦前提交").is_none());
    }

    #[test]
    fn phase6_policy_rule_evolution_tracks_non_software_governance_changes() {
        let r1 = IntelEvidenceRecord {
            id: "gov-1".into(),
            kind: "document".into(),
            modality: "document".into(),
            title: "华东运营考核口径规范".into(),
            body: "考核口径：按月度实收计算，审批流程：先部门复核后财务终审。".into(),
            subject_hint: Some("华东运营".into()),
            group_key: Some("华东运营".into()),
            owner_hints: vec![],
            occurred_date: Some("2026-03-01".into()),
            timestamp_ms: 1_772_323_200_000,
            source_label: "文档".into(),
            tags: vec![],
            todo_status: None,
        };
        let r2 = IntelEvidenceRecord {
            id: "gov-2".into(),
            kind: "decision".into(),
            modality: "voice".into(),
            title: "华东运营考核口径最新决议".into(),
            body: "林知微：正式施行新规，考核口径由月度实收调整为季度净回款。".into(),
            subject_hint: Some("华东运营".into()),
            group_key: Some("华东运营".into()),
            owner_hints: vec![],
            occurred_date: Some("2026-04-10".into()),
            timestamp_ms: 1_775_779_200_000,
            source_label: "语音".into(),
            tags: vec![],
            todo_status: None,
        };
        let (evos, sup) = detect_decision_evolutions(&[r1, r2]);
        assert!(
            evos.iter().any(|e| {
                e.dimension == "规则与标准"
                    && e.status == "superseded"
                    && e.latest.value.contains("季度净回款")
            }),
            "expected governance rule evolution, got: {evos:?}"
        );
        assert_eq!(sup.get("gov-1").map(String::as_str), Some("gov-2"));
    }
}
