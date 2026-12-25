//! Indexed FTS5 + local semantic vector + 3-channel RRF fusion + 2-hop Spreading Activation
//! (Typed Personalized PageRank) + Cross-Modal Evidence Fusion + Decision-Evolution & Commitment
//! Intelligence for KBG.
#[path = "kb_retrieval_spreading.rs"]
pub(crate) mod spreading;
#[path = "kb_retrieval_cross_modal.rs"]
pub(crate) mod cross_modal;
#[path = "kb_retrieval_intel.rs"]
pub(crate) mod intel;
#[path = "kb_dedup_resolver.rs"]
pub(crate) mod dedup_resolver;

pub use cross_modal::{CrossModalEvidenceItem, CrossModalLink};
pub use intel::{DecisionEvolution, OpenCommitment};

use crate::{
    kb_index::{
        KbTextEmbedder, SYNONYM_GROUPS, build_query_fts_expr, compute_node_vector,
        compute_query_vector, contains_ascii_word, contains_ascii_word_or_camel,
        contains_exact_phrase, cosine_similarity, count_matching_synonym_groups,
        decompose_comparative_query, extract_distinctive_terms, extract_terms, fast_lowercase,
        han_pinyin_runs, han_pinyin_runs_for_query, l2_normalize_vec, match_synonym_groups,
        phonetic_score_precomputed_runs, phonetic_syllable_bucket,
        phonetic_title_match_score_with_runs, strip_asr_spoken_fillers,
    },
    kb_store::{
        BiTemporalEdgeMeta, KbStore, StoredArchive, StoredKbEdge, StoredKbNode,
        StoredNodeOverride, StoredWeaveInsight, StoredWorkstream, now_ms,
    },
    perception_policy::PerceptionStore,
};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, OnceLock},
};

pub(crate) const MIN_VALID_WORK_MS: i64 = crate::folder_organizer::MIN_VALID_WORK_MS;
pub(crate) const WEEKLY_WINDOW_MS: i64 = 8 * 86_400_000;
pub(crate) const RECENT_WINDOW_MS: i64 = 35 * 86_400_000;
pub(crate) const HISTORICAL_STATUS_MS: i64 = 45 * 86_400_000;
pub(crate) const HISTORICAL_CUTOFF_MS: i64 = 60 * 86_400_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbContextNode {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    pub origin: String,
    pub source_label: String,
    pub hop: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recency_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_bridge: Option<bool>,
}

pub fn format_work_date(ts_ms: i64) -> Option<String> {
    if ts_ms < MIN_VALID_WORK_MS {
        return None;
    }
    chrono::DateTime::from_timestamp_millis(ts_ms).map(|dt| {
        dt.with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d")
            .to_string()
    })
}

pub fn format_work_period_zh(ts_ms: i64) -> Option<String> {
    if ts_ms < MIN_VALID_WORK_MS {
        return None;
    }
    chrono::DateTime::from_timestamp_millis(ts_ms).map(|dt| {
        let local = dt.with_timezone(&chrono_tz::Asia::Shanghai);
        format!("{}年{}月", local.year(), local.month())
    })
}

pub fn current_shanghai_date() -> String {
    chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d")
        .to_string()
}

pub fn is_historical_tag(tag: &str) -> bool {
    let t = tag.trim();
    t == "历史阶段资料" || t == "历史阶段项目" || t.contains("历史阶段")
}

pub fn node_is_historical(tags: &[String], updated_ms: i64, ref_now_ms: i64) -> bool {
    if tags.iter().any(|t| is_historical_tag(t)) {
        return true;
    }
    updated_ms >= MIN_VALID_WORK_MS && ref_now_ms.saturating_sub(updated_ms) > HISTORICAL_CUTOFF_MS
}

pub fn compute_recency_status(tags: &[String], updated_ms: i64, ref_now_ms: i64) -> Option<String> {
    let tagged_hist = tags.iter().any(|t| is_historical_tag(t));
    if updated_ms < MIN_VALID_WORK_MS {
        return tagged_hist.then(|| "历史阶段".to_owned());
    }
    let age_ms = ref_now_ms.saturating_sub(updated_ms);
    let period = format_work_period_zh(updated_ms).unwrap_or_default();
    if tagged_hist || age_ms > HISTORICAL_STATUS_MS {
        if period.is_empty() {
            Some("历史阶段".into())
        } else {
            Some(format!("历史阶段（{period}）"))
        }
    } else if age_ms <= RECENT_WINDOW_MS {
        Some("近期活跃".into())
    } else if period.is_empty() {
        Some("阶段记录".into())
    } else {
        Some(format!("阶段记录（{period}）"))
    }
}

pub fn temporal_guidance_for_recency(current_date: &str, has_recent: bool) -> String {
    if has_recent {
        format!(
            "当前日期为 {current_date}。请注意区分「工作/文件最后修改时间（work_date）」与「导入时间」；回答「近期正在推进的工作」时仅以近期活跃记录为准，不要把数月前修改的历史导入资料当成近期正在推进的工作。"
        )
    } else {
        format!(
            "当前日期为 {current_date}。当前未检索到近 35 天内的活跃工作记录，仅有数月前的历史阶段资料（详见各条目的 work_date 与 recency_status）。请如实告知用户近期暂无活跃记录，切勿将历史导入资料说成近期正在推进的工作。"
        )
    }
}

fn preceded_by_identifier_marker(chars: &[char], run_start: usize) -> bool {
    let mut k = run_start;
    while k > 0 && matches!(chars[k - 1], ' ' | '\t' | ':' | '：' | '-' | '_' | '.' | '·') {
        k -= 1;
    }
    if k == 0 {
        return false;
    }
    if matches!(chars[k - 1], '#' | '№') {
        return true;
    }
    let prefix: String = chars[..k].iter().collect();
    let lower = prefix.to_ascii_lowercase();
    for m in ["单号", "编号", "订单", "工单", "发票"] {
        if prefix.ends_with(m) {
            return true;
        }
    }
    for m in ["id", "no", "sn"] {
        if let Some(before) = lower.strip_suffix(m)
            && !before
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric())
        {
            return true;
        }
    }
    false
}

fn is_relative_or_duration_month(chars: &[char], match_start: usize, match_end: usize) -> bool {
    let mut pre = match_start;
    while pre > 0 && chars[pre - 1].is_whitespace() {
        pre -= 1;
    }
    if pre > 0 {
        let prev_ch = chars[pre - 1];
        if matches!(
            prev_ch,
            '近' | '前' | '后' | '这' | '每' | '满' | '超' | '约' | '整' | '个' | '半'
        ) {
            return true;
        }
        let pre_str: String = chars[..pre].iter().collect();
        for kw in ["最近", "过去", "连续", "超过", "将近", "大约", "大概"] {
            if pre_str.ends_with(kw) {
                return true;
            }
        }
    }
    let mut suf = match_end;
    while suf < chars.len() && chars[suf].is_whitespace() {
        suf += 1;
    }
    if suf < chars.len() {
        let suf_str: String = chars[suf..].iter().collect();
        for kw in ["以内", "之内", "以来", "左右", "时间", "内", "来"] {
            if suf_str.starts_with(kw) {
                return true;
            }
        }
    }
    false
}

fn extract_query_explicit_years(query: &str) -> Vec<i32> {
    let chars: Vec<char> = query.chars().collect();
    let len = chars.len();
    let mut years = Vec::new();
    let mut i = 0usize;
    while i < len {
        if !chars[i].is_ascii_digit() || (i > 0 && chars[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let mut run_end = i;
        while run_end < len && chars[run_end].is_ascii_digit() {
            run_end += 1;
        }
        if run_end - i == 4 && !preceded_by_identifier_marker(&chars, i) {
            let mut val = 0u32;
            for &ch in &chars[i..run_end] {
                val = val * 10 + (ch as u32 - '0' as u32);
            }
            if (2000..=2099).contains(&val) {
                let left_ok = i == 0 || !chars[i - 1].is_ascii_alphabetic();
                let right_ok = run_end == len
                    || !chars[run_end].is_ascii_alphabetic()
                    || matches!(chars[run_end], '年' | '-' | '/' | '.');
                if left_ok && right_ok {
                    let y = val as i32;
                    if !years.contains(&y) {
                        years.push(y);
                    }
                }
            }
        }
        i = run_end;
    }
    years
}

/// Extracts an explicit target month `(Option<year>, month)` from a query
/// (e.g. `2026年3月` -> `(Some(2026), 3)`, `2026-03` -> `(Some(2026), 3)`,
/// `3月项目` / `三月工作` -> `(None, 3)`).
pub fn extract_query_target_period(query: &str) -> Option<(Option<i32>, u32)> {
    let chars: Vec<char> = query.chars().collect();
    let len = chars.len();
    let parse_digits = |start: usize, max_len: usize| -> (u32, usize) {
        let mut val = 0u32;
        let mut cnt = 0usize;
        while start + cnt < len && cnt < max_len && chars[start + cnt].is_ascii_digit() {
            val = val * 10 + (chars[start + cnt] as u32 - '0' as u32);
            cnt += 1;
        }
        (val, cnt)
    };

    // Pass 1: Explicit year + month (`2026年3月`, `26年3月`, `2026-03`, `2026/03`, `2026.03`, `202603`)
    let mut i = 0usize;
    while i < len {
        if !chars[i].is_ascii_digit() || (i > 0 && chars[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let mut run_end = i;
        while run_end < len && chars[run_end].is_ascii_digit() {
            run_end += 1;
        }
        let run_len = run_end - i;
        if (run_len == 6 || run_len == 8) && !preceded_by_identifier_marker(&chars, i) {
            let (y, _) = parse_digits(i, 4);
            let (m, _) = parse_digits(i + 4, 2);
            if (2000..=2099).contains(&y) && (1..=12).contains(&m) {
                if run_len == 8 {
                    let (d, _) = parse_digits(i + 6, 2);
                    if chrono::NaiveDate::from_ymd_opt(y as i32, m, d).is_some() {
                        return Some((Some(y as i32), m));
                    }
                } else {
                    return Some((Some(y as i32), m));
                }
            }
        } else if run_len == 4 {
            let (y, _) = parse_digits(i, 4);
            if (2000..=2099).contains(&y) && run_end < len {
                let sep = chars[run_end];
                if sep == '年' {
                    let (m, m_len) = parse_digits(run_end + 1, 2);
                    if m_len > 0
                        && (1..=12).contains(&m)
                        && run_end + 1 + m_len < len
                        && chars[run_end + 1 + m_len] == '月'
                    {
                        return Some((Some(y as i32), m));
                    }
                } else if matches!(sep, '-' | '/' | '.') {
                    let (m, m_len) = parse_digits(run_end + 1, 2);
                    if m_len > 0
                        && (1..=12).contains(&m)
                        && (run_end + 1 + m_len == len
                            || !chars[run_end + 1 + m_len].is_ascii_digit())
                    {
                        return Some((Some(y as i32), m));
                    }
                }
            }
        } else if run_len == 2 && run_end < len && chars[run_end] == '年' {
            let (yy, _) = parse_digits(i, 2);
            if (20..=39).contains(&yy) {
                let (m, m_len) = parse_digits(run_end + 1, 2);
                if m_len > 0
                    && (1..=12).contains(&m)
                    && run_end + 1 + m_len < len
                    && chars[run_end + 1 + m_len] == '月'
                {
                    return Some((Some(2000 + yy as i32), m));
                }
            }
        }
        i = run_end;
    }

    // Pass 2: Standalone numeric month (`1月`..`12月`), rejecting relative/duration spans.
    let mut j = 0usize;
    while j < len {
        if chars[j].is_ascii_digit() && (j == 0 || !chars[j - 1].is_ascii_digit()) {
            let mut end = j;
            while end < len && chars[end].is_ascii_digit() {
                end += 1;
            }
            let dlen = end - j;
            if (1..=2).contains(&dlen) && end < len && chars[end] == '月' {
                let (m, _) = parse_digits(j, dlen);
                if (1..=12).contains(&m) && !is_relative_or_duration_month(&chars, j, end + 1) {
                    return Some((None, m));
                }
            }
            j = end;
        } else {
            j += 1;
        }
    }

    // Pass 3: Chinese month names (`十二月`..`一月`), rejecting relative/duration spans.
    const ZH_MONTHS: &[(&[char], u32)] = &[
        (&['十', '二', '月'], 12),
        (&['十', '一', '月'], 11),
        (&['十', '月'], 10),
        (&['九', '月'], 9),
        (&['八', '月'], 8),
        (&['七', '月'], 7),
        (&['六', '月'], 6),
        (&['五', '月'], 5),
        (&['四', '月'], 4),
        (&['三', '月'], 3),
        (&['二', '月'], 2),
        (&['一', '月'], 1),
    ];
    for &(tok, m) in ZH_MONTHS {
        let tlen = tok.len();
        if tlen > len {
            continue;
        }
        for pos in 0..=(len - tlen) {
            if &chars[pos..pos + tlen] != tok {
                continue;
            }
            // Prevent rejected `近十一月` / `近十二月` from falling through to `一月` / `二月`.
            if tlen == 2
                && matches!(m, 1 | 2)
                && pos > 0
                && chars[pos - 1] == '十'
            {
                continue;
            }
            if !is_relative_or_duration_month(&chars, pos, pos + tlen) {
                return Some((None, m));
            }
        }
    }
    None
}

fn query_has_explicit_historical_hint(query: &str) -> bool {
    if extract_query_target_period(query).is_some() {
        return true;
    }
    let q_lc = query.to_lowercase();
    const HIST_PHRASES: &[&str] = &[
        "去年", "前年", "上个月", "上月", "前几个月", "之前", "以前", "曾经", "历史上",
        "历史阶段", "旧版", "早期", "过往", "往期", "存档", "归档", "上半年", "下半年",
        "第一季度", "第二季度", "第三季度", "第四季度", "last year", "last month",
        "historical", "archived",
    ];
    if HIST_PHRASES.iter().any(|p| q_lc.contains(p)) {
        return true;
    }
    for qtok in ["q1", "q2", "q3", "q4"] {
        if contains_ascii_word(&q_lc, qtok) {
            return true;
        }
    }
    false
}

/// Returns `true` when the user query asks about recent / currently ongoing work,
/// and does NOT explicitly reference a specific historical month/year/period.
pub fn query_has_recency_intent(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() || query_has_explicit_historical_hint(trimmed) {
        return false;
    }
    let q_lc = trimmed.to_lowercase();
    const RECENCY_PHRASES: &[&str] = &[
        "近期",
        "最近",
        "本周",
        "这周",
        "本月",
        "这个月",
        "近两周",
        "近一周",
        "近7天",
        "近七天",
        "过去一周",
        "过去7天",
        "周报",
        "近一个月",
        "近一月",
        "近1个月",
        "近1月",
        "近两个月",
        "近两月",
        "近二个月",
        "近二月",
        "近2个月",
        "近2月",
        "近三个月",
        "近三月",
        "近3个月",
        "近3月",
        "过去一个月",
        "过去一月",
        "过去1个月",
        "过去1月",
        "过去两个月",
        "过去两月",
        "过去2个月",
        "过去2月",
        "过去三个月",
        "过去三月",
        "过去3个月",
        "过去3月",
        "这几天",
        "这段时间",
        "正在推进",
        "当前推进",
        "目前推进",
        "目前在做",
        "最近在做",
        "近期工作",
        "最近的工作",
        "当前工作",
        "当前阶段",
        "眼下",
        "现阶段",
        "目前进展",
        "最新进展",
        "recent work",
        "recently",
        "currently working",
        "working on",
        "this week",
        "weekly",
        "past week",
        "past 7 days",
        "last 7 days",
        "this month",
        "active projects",
        "current projects",
        "ongoing work",
        "上周",
        "这星期",
        "本星期",
        "过去七天",
        "最近7天",
        "最近七天",
    ];
    RECENCY_PHRASES.iter().any(|p| q_lc.contains(p))
}

/// Returns `true` when a recency query specifically focuses on the current/past week
/// (`"本周"`, `"这周"`, `"近7天"`, `"过去一周"`, `"周报"`, `"this week"`, `"weekly"`).
pub fn query_has_weekly_scope(query: &str) -> bool {
    if !query_has_recency_intent(query) {
        return false;
    }
    let q_lc = query.trim().to_lowercase();
    const WEEKLY_CUES: &[&str] = &[
        "本周", "这周", "上周", "这星期", "本星期", "近一周", "近7天", "近七天", "过去一周",
        "过去7天", "过去七天", "最近7天", "最近七天", "这几天", "周报", "this week", "weekly",
        "past week", "past 7 days", "last 7 days",
    ];
    WEEKLY_CUES.iter().any(|c| q_lc.contains(c))
}

/// Returns `true` when the query explicitly references cross-modal sources (screen OCR slides,
/// voice recordings, meetings, or audio bookmarks).
pub(crate) fn query_has_cross_modal_cue(query: &str) -> bool {
    let q = query.to_lowercase();
    const CUES: &[&str] = &[
        "屏幕", "截图", "录屏", "看板", "幻灯片", "白板", "语音", "录音", "会议", "评审会",
        "晨会", "周会", "书签", "ppt", "ocr", "screen", "slide", "voice", "audio", "meeting",
        "transcript", "bookmark",
    ];
    CUES.iter().any(|c| q.contains(c))
}

/// Returns `true` for open-ended recency work queries like `"近期正在推进哪些工作"`,
/// `"最近在做什么项目"`, or `"本周我推进了哪些核心项目和关键决策"` that do not name a specific
/// topic/entity.
pub fn is_broad_recency_work_query(query: &str) -> bool {
    if !query_has_recency_intent(query) {
        return false;
    }
    let mut s = query.to_lowercase();
    const STRIP_TOKENS: &[&str] = &[
        "currently working on",
        "working on",
        "active projects",
        "current projects",
        "ongoing work",
        "recent work",
        "this month",
        "this week",
        "past week",
        "past 7 days",
        "last 7 days",
        "weekly",
        "recently",
        "recent",
        "currently",
        "milestones",
        "milestone",
        "accomplished",
        "decisions",
        "decision",
        "outcomes",
        "changes",
        "shipped",
        "projects",
        "project",
        "blockers",
        "blocker",
        "highlights",
        "summary",
        "review",
        "recap",
        "risks",
        "risk",
        "tasks",
        "task",
        "work",
        "core",
        "key",
        "done",
        "what",
        "which",
        "are",
        "we",
        "i",
        "am",
        "is",
        "the",
        "in",
        "and",
        "progress",
        "正在推进",
        "当前推进",
        "目前推进",
        "目前在做",
        "最近在做",
        "近期工作",
        "最近的工作",
        "当前工作",
        "目前进展",
        "最新进展",
        "这段时间",
        "最近三个月",
        "最近三月",
        "最近3个月",
        "最近3月",
        "最近两个月",
        "最近两月",
        "最近2个月",
        "最近2月",
        "最近一个月",
        "最近一月",
        "最近1个月",
        "最近1月",
        "近三个月",
        "近三月",
        "近3个月",
        "近3月",
        "过去三个月",
        "过去三月",
        "过去3个月",
        "过去3月",
        "过去两个月",
        "过去两月",
        "过去2个月",
        "过去2月",
        "过去一个月",
        "过去一月",
        "过去1个月",
        "过去1月",
        "过去一周",
        "过去7天",
        "近两个月",
        "近两月",
        "近二个月",
        "近二月",
        "近2个月",
        "近2月",
        "近一个月",
        "近两周",
        "近一周",
        "近7天",
        "近七天",
        "近一月",
        "近1个月",
        "近1月",
        "这几天",
        "这个月",
        "本周内",
        "这周内",
        "当前阶段",
        "现阶段",
        "阶段",
        "整体",
        "排障",
        "关键决策",
        "核心决策",
        "重要决策",
        "近期",
        "最近",
        "本周",
        "这周",
        "上周",
        "这星期",
        "本星期",
        "本月",
        "周报",
        "简报",
        "眼下",
        "目前",
        "当前",
        "现在",
        "正在",
        "推进",
        "推动",
        "开展",
        "进行",
        "处理",
        "负责",
        "跟进",
        "完成",
        "做了",
        "在做",
        "做的",
        "工作",
        "项目",
        "工程",
        "专项",
        "任务",
        "事项",
        "进展",
        "进度",
        "状况",
        "概况",
        "总览",
        "动态",
        "安排",
        "计划",
        "最重要",
        "最核心",
        "最关键",
        "重点",
        "主要",
        "核心",
        "关键",
        "重要",
        "里程碑",
        "决策",
        "决定",
        "决议",
        "拍板",
        "变更",
        "风险",
        "阻塞",
        "卡点",
        "瓶颈",
        "难点",
        "问题",
        "待办",
        "行动项",
        "承诺",
        "成果",
        "产出",
        "结论",
        "汇报",
        "汇总",
        "盘点",
        "回顾",
        "复盘",
        "清单",
        "列表",
        "都有哪些",
        "有哪些",
        "有什么",
        "哪些",
        "什么",
        "我们",
        "咱们",
        "团队",
        "部门",
        "请问",
        "帮我",
        "看看",
        "查一下",
        "查查",
        "列一下",
        "列出",
        "总结",
        "梳理",
        "一下",
        "还有",
        "最",
        "有",
        "在",
        "做",
        "的",
        "了",
        "吗",
        "呢",
        "啊",
        "吧",
        "和",
        "与",
        "或",
        "我",
    ];
    for tok in STRIP_TOKENS {
        s = s.replace(tok, " ");
    }
    let remaining: String = s
        .chars()
        .filter(|c| c.is_alphanumeric() && !c.is_whitespace())
        .collect();
    remaining.chars().count() < 2
}

/// Returns `true` when an explicit period query asks broadly about that period
/// (e.g. `"2026年3月做了什么工作"`, `"3月项目"`) without naming a specific unrelated entity.
pub fn is_period_focused_query(query: &str) -> bool {
    if extract_query_target_period(query).is_none() {
        return false;
    }
    let mut s = query.to_lowercase();
    const PERIOD_STRIP: &[&str] = &[
        "十二月", "十一月", "十月", "九月", "八月", "七月", "六月", "五月", "四月", "三月",
        "二月", "一月", "做了", "做过", "开展", "推进", "进行", "完成", "哪些", "什么", "有哪些",
        "有什么", "工作", "项目", "专项", "任务", "资料", "文档", "记录", "会议", "内容", "事项",
        "进展", "主要", "重点", "汇总", "总结", "回顾", "查一下", "看看", "帮我", "请问", "我们",
        "我", "有", "的", "了", "吗", "呢", "在", "年", "月", "日", "号", "份", "份的", "里",
        "中", "期间", "阶段",
    ];
    for tok in PERIOD_STRIP {
        s = s.replace(tok, " ");
    }
    let remaining: String = s
        .chars()
        .filter(|c| c.is_alphabetic() && !c.is_whitespace())
        .collect();
    remaining.chars().count() < 2
}

fn node_matches_period(n: &ResolvedNode, year: Option<i32>, month: u32) -> bool {
    if let Some((ny, nm, _, _, _)) = crate::folder_organizer::shanghai_ymd_hm(n.updated_ms) {
        if nm == month && year.is_none_or(|y| y == ny) {
            return true;
        }
    }
    for tag in &n.tags {
        if let Some(y) = year {
            if tag == &format!("{y:04}-{month:02}") || tag == &format!("{y}年{month}月") {
                return true;
            }
        } else if tag.ends_with(&format!("-{month:02}"))
            || tag.ends_with(&format!("年{month}月"))
            || tag == &format!("{month}月")
        {
            return true;
        }
    }
    false
}

fn recency_kind_priority(n: &ResolvedNode) -> u8 {
    let is_workspace_root = n.tags.iter().any(|t| t == "工作区");
    if is_workspace_root {
        return 5;
    }
    match n.kind.as_str() {
        "project" => 0,
        "task" => 1,
        "event" => 2,
        "decision" => 3,
        "topic" => 4,
        _ => 6,
    }
}

/// Applies recency-aware and explicit-period ranking/filtering cleanly while keeping
/// non-recency / non-period queries 100% identical to baseline hybrid RRF.
/// Returns `(adjusted_ranked, exclude_historical_in_bfs)`.
fn apply_temporal_ranking(
    node_map: &BTreeMap<String, ResolvedNode>,
    query: &str,
    mut ranked: Vec<(String, f64)>,
    ref_now_ms: i64,
) -> (Vec<(String, f64)>, bool) {
    let recency_intent = query_has_recency_intent(query);
    if recency_intent {
        let broad = is_broad_recency_work_query(query);
        let mut fresh_ranked: Vec<(String, f64)> = Vec::new();
        let mut hist_ranked: Vec<(String, f64)> = Vec::new();
        for (id, sc) in ranked {
            let Some(n) = node_map.get(&id) else {
                continue;
            };
            if node_is_historical(&n.tags, n.updated_ms, ref_now_ms) {
                hist_ranked.push((id, sc));
            } else {
                fresh_ranked.push((id, sc));
            }
        }
        if broad {
            let mut recent_active: Vec<&ResolvedNode> = node_map
                .values()
                .filter(|n| {
                    n.updated_ms >= MIN_VALID_WORK_MS
                        && ref_now_ms.saturating_sub(n.updated_ms) <= RECENT_WINDOW_MS
                        && !node_is_historical(&n.tags, n.updated_ms, ref_now_ms)
                        && matches!(
                            n.kind.as_str(),
                            "project" | "task" | "event" | "decision" | "topic"
                        )
                })
                .collect();
            let has_specific = recent_active
                .iter()
                .any(|n| !n.tags.iter().any(|t| t == "工作区"));
            if has_specific {
                recent_active.retain(|n| !n.tags.iter().any(|t| t == "工作区"));
            }
            let weekly_scope = query_has_weekly_scope(query);
            let q_lc = query.to_lowercase();
            let wants_decisions = ["决策", "决议", "拍板", "decision"]
                .iter()
                .any(|k| q_lc.contains(k));
            let wants_tasks_or_risks = ["待办", "任务", "风险", "阻塞", "卡点", "blocker", "risk"]
                .iter()
                .any(|k| q_lc.contains(k));
            fn sort_tier<'a>(
                mut items: Vec<&'a ResolvedNode>,
                wants_decisions: bool,
                wants_tasks_or_risks: bool,
            ) -> Vec<&'a ResolvedNode> {
                if !wants_decisions && !wants_tasks_or_risks {
                    items.sort_by(|a, b| {
                        recency_kind_priority(a)
                            .cmp(&recency_kind_priority(b))
                            .then_with(|| b.updated_ms.cmp(&a.updated_ms))
                            .then_with(|| a.title.cmp(&b.title))
                    });
                    return items;
                }
                // Executive balanced kind interleaving so `"本周我推进了哪些核心项目和关键决策"`
                // surfaces BOTH active projects AND key decisions/tasks in Top-K instead of
                // letting N projects starve out recent decisions.
                let mut projects: Vec<&'a ResolvedNode> = Vec::new();
                let mut decisions: Vec<&'a ResolvedNode> = Vec::new();
                let mut tasks: Vec<&'a ResolvedNode> = Vec::new();
                let mut others: Vec<&'a ResolvedNode> = Vec::new();
                for n in items {
                    match n.kind.as_str() {
                        "project" => projects.push(n),
                        "decision" => decisions.push(n),
                        "task" | "todo" => tasks.push(n),
                        _ => others.push(n),
                    }
                }
                for bucket in [&mut projects, &mut decisions, &mut tasks, &mut others] {
                    bucket.sort_by(|a, b| {
                        b.updated_ms
                            .cmp(&a.updated_ms)
                            .then_with(|| a.title.cmp(&b.title))
                    });
                }
                let mut ordered: Vec<&'a ResolvedNode> = Vec::new();
                let mut buckets: Vec<Vec<&'a ResolvedNode>> = Vec::new();
                let mut deferred: Vec<&'a ResolvedNode> = Vec::new();
                if !projects.is_empty() {
                    buckets.push(projects);
                }
                if wants_decisions {
                    if !decisions.is_empty() {
                        buckets.push(decisions);
                    }
                } else {
                    deferred.extend(decisions);
                }
                if wants_tasks_or_risks {
                    if !tasks.is_empty() {
                        buckets.push(tasks);
                    }
                } else {
                    deferred.extend(tasks);
                }
                let mut round = 0usize;
                loop {
                    let mut pushed = false;
                    for b in &buckets {
                        if let Some(&n) = b.get(round) {
                            ordered.push(n);
                            pushed = true;
                        }
                    }
                    if !pushed {
                        break;
                    }
                    round += 1;
                }
                // Append any remaining non-prioritized buckets cleanly at the end.
                ordered.extend(deferred);
                ordered.extend(others);
                ordered
            }
            let ordered_recent: Vec<&ResolvedNode> = if weekly_scope {
                let (in_week, older_recent): (Vec<&ResolvedNode>, Vec<&ResolvedNode>) =
                    recent_active
                        .into_iter()
                        .partition(|n| ref_now_ms.saturating_sub(n.updated_ms) <= WEEKLY_WINDOW_MS);
                let mut merged = sort_tier(in_week, wants_decisions, wants_tasks_or_risks);
                merged.extend(sort_tier(
                    older_recent,
                    wants_decisions,
                    wants_tasks_or_risks,
                ));
                merged
            } else {
                sort_tier(recent_active, wants_decisions, wants_tasks_or_risks)
            };
            if !ordered_recent.is_empty() {
                let mut seen = BTreeSet::new();
                let mut out: Vec<(String, f64)> = Vec::new();
                for (pos, n) in ordered_recent.into_iter().enumerate() {
                    if seen.insert(n.id.clone()) {
                        out.push((n.id.clone(), 1.0 - (pos as f64) * 0.01));
                    }
                }
                for (id, sc) in fresh_ranked {
                    if let Some(n) = node_map.get(&id)
                        && n.updated_ms >= MIN_VALID_WORK_MS
                        && ref_now_ms.saturating_sub(n.updated_ms) <= RECENT_WINDOW_MS
                        && seen.insert(id.clone())
                    {
                        out.push((id, sc));
                    }
                }
                return (out, true);
            }
            if !fresh_ranked.is_empty() {
                return (fresh_ranked, true);
            }
            // Zero recent active nodes exist in the KB: surface at most 3 top historical nodes
            // clearly marked with `recency_status = "历史阶段（...）"` so the assistant informs
            // the user there is no recent active work instead of guessing.
            let mut hist_nodes: Vec<&ResolvedNode> = node_map
                .values()
                .filter(|n| {
                    n.updated_ms >= MIN_VALID_WORK_MS
                        && matches!(n.kind.as_str(), "project" | "topic" | "event")
                        && !n.tags.iter().any(|t| t == "工作区")
                })
                .collect();
            hist_nodes.sort_by(|a, b| {
                recency_kind_priority(a)
                    .cmp(&recency_kind_priority(b))
                    .then_with(|| b.updated_ms.cmp(&a.updated_ms))
            });
            let out: Vec<(String, f64)> = hist_nodes
                .into_iter()
                .take(3)
                .enumerate()
                .map(|(i, n)| (n.id.clone(), 0.20 - (i as f64) * 0.01))
                .collect();
            if !out.is_empty() {
                return (out, false);
            }
            return (hist_ranked.into_iter().take(3).collect(), false);
        }
        // Targeted recency query (e.g. "近期订单接口有哪些破坏性改动？"):
        // Prefer non-historical nodes whenever any exist; preserve synthetic-timestamp nodes identically!
        if !fresh_ranked.is_empty() {
            return (fresh_ranked, true);
        }
        return (hist_ranked, false);
    }

    // Explicit historical/calendar period query (e.g. "2026年3月做了什么工作" or "3月项目")
    if let Some((year_opt, month)) = extract_query_target_period(query) {
        let mut period_nodes: Vec<&ResolvedNode> = node_map
            .values()
            .filter(|n| node_matches_period(n, year_opt, month))
            .collect();
        if !period_nodes.is_empty() {
            let period_ids: BTreeSet<String> = period_nodes.iter().map(|n| n.id.clone()).collect();
            if is_period_focused_query(query) {
                let has_specific = period_nodes
                    .iter()
                    .any(|n| !n.tags.iter().any(|t| t == "工作区"));
                if has_specific {
                    period_nodes.retain(|n| !n.tags.iter().any(|t| t == "工作区"));
                }
                period_nodes.sort_by(|a, b| {
                    recency_kind_priority(a)
                        .cmp(&recency_kind_priority(b))
                        .then_with(|| b.updated_ms.cmp(&a.updated_ms))
                        .then_with(|| a.title.cmp(&b.title))
                });
                let out: Vec<(String, f64)> = period_nodes
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| (n.id.clone(), 1.0 - (i as f64) * 0.01))
                    .collect();
                return (out, false);
            }
            // Topic + period query: boost period-matching hits without dropping non-period hits.
            for (id, sc) in &mut ranked {
                if period_ids.contains(id) {
                    *sc += 0.08;
                }
            }
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        }
    }

    (ranked, false)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbContextEdge {
    pub from: String,
    pub from_title: String,
    pub to: String,
    pub to_title: String,
    pub relation: String,
    pub relation_label: String,
    pub triple: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub origin: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbContextWorkstream {
    pub id: String,
    pub title: String,
    pub workstream_kind: String,
    pub cadence: String,
    pub health_status: String,
    pub current_state: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_node_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KbContextInsight {
    pub id: String,
    pub kind: String,
    pub severity: String,
    pub confidence: f64,
    pub title: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action_suggestion: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workstream_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_node_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KbContextSubgraph {
    pub nodes: Vec<KbContextNode>,
    pub edges: Vec<KbContextEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_modal_evidence: Vec<CrossModalEvidenceItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cross_modal_links: Vec<CrossModalLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decision_evolutions: Vec<DecisionEvolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_commitments: Vec<OpenCommitment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workstreams: Vec<KbContextWorkstream>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weave_insights: Vec<KbContextInsight>,
}

#[derive(Clone)]
struct ResolvedNode {
    id: String,
    kind: String,
    title: String,
    summary: String,
    tags: Vec<String>,
    aliases: Vec<String>,
    role: Option<String>,
    identity: Option<String>,
    origin: String,
    updated_ms: i64,
}

fn resolve_node(n: &StoredKbNode, ov: Option<&StoredNodeOverride>) -> Option<ResolvedNode> {
    if n.deleted || ov.is_some_and(|o| o.deleted) {
        return None;
    }
    Some(ResolvedNode {
        id: n.id.clone(),
        kind: ov.and_then(|o| o.kind.clone()).unwrap_or_else(|| n.kind.clone()),
        title: ov.and_then(|o| o.title.clone()).unwrap_or_else(|| n.title.clone()),
        summary: ov.and_then(|o| o.summary.clone()).unwrap_or_else(|| n.summary.clone()),
        tags: ov.and_then(|o| o.tags.clone()).unwrap_or_else(|| n.tags.clone()),
        aliases: ov.and_then(|o| o.aliases.clone()).unwrap_or_else(|| n.aliases.clone()),
        role: ov.and_then(|o| o.role.clone()).or_else(|| n.role.clone()),
        identity: ov.and_then(|o| o.identity.clone()).or_else(|| n.identity.clone()),
        origin: n.origin.clone(),
        updated_ms: n.updated_ms,
    })
}

struct CandidateEval {
    id: String,
    lex_score: f64,
    cosine: f32,
    neural_cosine: Option<f32>,
    exact_bonus: f64,
    manual: bool,
    updated_ms: i64,
}

fn eval_candidates(
    node_map: &BTreeMap<String, ResolvedNode>,
    query: &str,
    fts_ranks: Option<&BTreeMap<String, usize>>,
    cached_vecs: Option<&BTreeMap<String, Vec<f32>>>,
    neural_scores: Option<&BTreeMap<String, f32>>,
) -> Vec<(String, f64)> {
    let q_lc = query.trim().to_lowercase();
    if q_lc.is_empty() || node_map.is_empty() {
        return vec![];
    }
    let (bigrams, ascii) = extract_terms(&q_lc);
    let q_syns = match_synonym_groups(&q_lc);
    let q_vec = compute_query_vector(&q_lc);
    let (dist_bg, dist_asc) = extract_distinctive_terms(&q_lc);
    let q_years = extract_query_explicit_years(query);
    let has_explicit_period = extract_query_target_period(query).is_some();
    let has_cross_modal_cue = query_has_cross_modal_cue(query);
    let rel_intent = spreading::detect_relational_query_intent(query);
    let is_relational_q = rel_intent.bridge_intent || !rel_intent.target_relations.is_empty();
    let skip_cjk_attr_trap_check = is_broad_recency_work_query(query)
        || has_explicit_period
        || has_cross_modal_cue
        || intel::query_has_commitment_intent(query)
        || intel::query_has_blocker_or_weekly_intent(query)
        || intel::query_has_evolution_intent(query)
        || is_relational_q
        || rel_intent.commitment_intent
        || !decompose_comparative_query(query).is_empty();
    // Precompute post-'的' distinctive CJK attribute clause once per query so near-miss pure-CJK
    // attribute traps (e.g. "<Project>的卫星链路带宽规格") reject BOTH direct exact-title nodes
    // AND summary-mentioning related nodes (e.g. a person node mentioning `<Project>`) when the
    // candidate has ZERO lexical or synonym hits on the queried attribute clause.
    let post_de_cjk_attr: Option<(BTreeSet<String>, BTreeSet<usize>)> = if !skip_cjk_attr_trap_check
        && let Some((lhs, rhs)) = q_lc.rsplit_once('的')
        && lhs.trim().chars().count() >= 2
    {
        let (rhs_bg, _) = extract_distinctive_terms(rhs);
        if rhs_bg.len() >= 3 {
            let rhs_syns = match_synonym_groups(rhs);
            Some((rhs_bg, rhs_syns))
        } else {
            None
        }
    } else {
        None
    };
    let summary_needs_lc = !ascii.is_empty();
    let max_valid_updated_ms = node_map
        .values()
        .map(|n| n.updated_ms)
        .filter(|&ms| ms >= MIN_VALID_WORK_MS)
        .max()
        .unwrap_or(0);
    let total_dist = dist_bg.len() + dist_asc.len();
    let total_terms = (bigrams.len() + ascii.len()).max(1);
    let q_py_runs = if query.chars().filter(|&c| crate::kb_index::is_han(c)).take(3).count() >= 3 {
        han_pinyin_runs_for_query(query)
    } else {
        Vec::new()
    };
    let mut evals: Vec<CandidateEval> = Vec::new();
    for n in node_map.values() {
        let title_trim = n.title.trim();
        let title_lc = fast_lowercase(title_trim);
        let sum_lc: Cow<'_, str> = if !summary_needs_lc
            && (n.summary.len() > 2048 || !n.summary.bytes().any(|b| b.is_ascii_uppercase()))
        {
            Cow::Borrowed(n.summary.as_str())
        } else {
            Cow::Owned(fast_lowercase(&n.summary))
        };
        let mut head_orig = title_trim.to_owned();
        let mut head = title_lc.clone();
        for a in &n.aliases {
            head_orig.push(' ');
            head_orig.push_str(a);
            head.push(' ');
            head.push_str(&fast_lowercase(a));
        }
        for t in &n.tags {
            head_orig.push(' ');
            head_orig.push_str(t);
            head.push(' ');
            head.push_str(&fast_lowercase(t));
        }
        let exact_title = !title_lc.is_empty()
            && (title_lc == q_lc
                || contains_exact_phrase(&q_lc, &title_lc)
                || contains_exact_phrase(&title_lc, &q_lc));
        let has_paren_alias = n.title.contains('(') || n.title.contains('（') || n.title.contains('即');
        let bilingual_aliases = if has_paren_alias {
            dedup_resolver::extract_bilingual_aliases(&n.title, &n.aliases)
        } else {
            Vec::new()
        };
        let alias_slice: &[String] = if has_paren_alias {
            &bilingual_aliases
        } else {
            &n.aliases
        };
        let matched_alias_lc: Option<String> = alias_slice.iter().find_map(|a| {
            let al = a.trim().to_lowercase();
            (!al.is_empty()
                && al != title_lc
                && (al == q_lc || contains_exact_phrase(&q_lc, &al)))
            .then_some(al)
        });
        let exact_alias = matched_alias_lc.is_some();
        if !q_years.is_empty() {
            let node_year = crate::folder_organizer::shanghai_ymd_hm(n.updated_ms).map(|(y, _, _, _, _)| y);
            let year_hit = q_years.iter().any(|&y| {
                let ys = y.to_string();
                node_year == Some(y) || head.contains(&ys) || sum_lc.contains(&ys)
            });
            // For point-in-time historical relational queries (e.g. `"2025年8月华东退费审批线由谁负责？"`),
            // allow an exact-title/alias long-running anchor through so 1-hop bi-temporal edge
            // traversal can inspect historical edges/neighbors; post-spreading verifies year grounding
            // fail-closed so wrong-year traps still abstain (`FP = 0`).
            if !year_hit && !(is_relational_q && (exact_title || exact_alias)) {
                continue;
            }
        }
        let tag_hit = n.tags.iter().any(|t| {
            let tl = t.trim().to_lowercase();
            tl.chars().count() >= 2 && contains_exact_phrase(&q_lc, &tl)
        });
        let (mut lex, mut lit_head, mut lit_hits, mut dist_hits, mut dist_head, mut dist_asc_hits) =
            (0.0f64, 0usize, 0usize, 0usize, 0usize, 0usize);
        if exact_title { lex += 14.0; }
        if exact_alias { lex += 11.0; }
        if tag_hit { lex += 6.0; }
        for bg in &bigrams {
            let is_dist = dist_bg.contains(bg);
            if head.contains(bg.as_str()) {
                lex += if is_dist { 4.2 } else { 2.4 };
                lit_head += 1;
                lit_hits += 1;
                if is_dist { dist_hits += 1; dist_head += 1; }
            } else if sum_lc.contains(bg.as_str()) {
                lex += if is_dist { 2.8 } else { 1.5 };
                lit_hits += 1;
                if is_dist { dist_hits += 1; }
            }
        }
        for w in &ascii {
            let is_dist = dist_asc.contains(w);
            let in_head = contains_ascii_word_or_camel(&head_orig, &head, w);
            if in_head || contains_ascii_word_or_camel(&n.summary, &sum_lc, w) {
                let wt = if w.len() >= 3 { 4.5 } else { 2.5 };
                lex += if in_head { wt * 1.25 } else { wt };
                if in_head { lit_head += 1; }
                lit_hits += 1;
                if is_dist {
                    dist_hits += 1;
                    dist_asc_hits += 1;
                    if in_head { dist_head += 1; }
                }
            }
        }
        let syn_hits = count_matching_synonym_groups(&head, &sum_lc, &q_syns);
        lex += (syn_hits as f64) * 2.2;
        if let Some(rank) = fts_ranks.and_then(|m| m.get(&n.id)) {
            lex += 6.0 / (1.0 + *rank as f64);
        }
        let cosine = if let Some(v) = cached_vecs.and_then(|m| m.get(&n.id)) {
            if v.len() == q_vec.len() { cosine_similarity(&q_vec, v) } else { 0.0 }
        } else {
            let v = compute_node_vector(&n.title, &n.aliases, &n.tags, &n.summary);
            cosine_similarity(&q_vec, &v)
        };
        let neural_cosine = neural_scores.and_then(|m| m.get(&n.id).copied());
        let cov = lit_hits as f64 / total_terms as f64;
        let dist_cov = if total_dist > 0 { dist_hits as f64 / total_dist as f64 } else { 0.0 };
        // Reject near-miss traps where query asks for a concrete technical ASCII token (e.g. "GPU")
        // that never appears in the candidate node (even if a short Chinese title like "青鸾风控"
        // is a substring of the query!), while permitting exact full-query matches, cross-modal
        // anchor queries (verified post-fusion against screen/voice hits!), cross-lingual synonym
        // matches ("K8s" -> "容器编排"), and high-confidence neural semantic matches.
        let exact_full_query_match = title_lc == q_lc
            || alias_slice
                .iter()
                .any(|a| a.trim().eq_ignore_ascii_case(&q_lc));
        let allow_cross_modal_anchor_ascii = (exact_title || exact_alias) && has_cross_modal_cue;
        let all_dist_asc_are_query_years = !q_years.is_empty()
            && dist_asc
                .iter()
                .all(|w| w.parse::<i32>().ok().is_some_and(|y| q_years.contains(&y)));
        let allow_bitemporal_anchor_year =
            (exact_title || exact_alias) && is_relational_q && all_dist_asc_are_query_years;
        let unmatched_concrete_ascii = !dist_asc.is_empty()
            && dist_asc_hits == 0
            && !exact_full_query_match
            && !allow_cross_modal_anchor_ascii
            && !allow_bitemporal_anchor_year
            && !neural_cosine.is_some_and(|nc| nc >= 0.66);
        if unmatched_concrete_ascii {
            continue;
        }
        // Reject near-miss pure-CJK attribute traps across ALL candidates (including summary-
        // mentioning related nodes like a person node mentioning `<Project>`!):
        // (a) Post-'的' attribute clause with >= 3 distinctive non-synonym CJK bigrams and 0 hits;
        // (b) Exact-title/alias match with >= 3 remaining distinctive CJK bigrams outside the title
        //     and 0 hits in candidate.
        if !exact_full_query_match
            && !skip_cjk_attr_trap_check
            && !neural_cosine.is_some_and(|nc| nc >= 0.66)
        {
            if let Some((rhs_bg, rhs_syns)) = post_de_cjk_attr.as_ref() {
                let rhs_bg_hits = rhs_bg
                    .iter()
                    .filter(|bg| head.contains(bg.as_str()) || sum_lc.contains(bg.as_str()))
                    .count();
                let rhs_syn_hit = !rhs_syns.is_empty()
                    && count_matching_synonym_groups(&head, &sum_lc, rhs_syns) > 0;
                let attr_enough = if rhs_bg.len() >= 5 {
                    rhs_bg_hits >= 2
                        || (rhs_bg_hits as f64 / rhs_bg.len() as f64) >= 0.25
                        || (rhs_bg_hits >= 1 && rhs_syn_hit)
                } else {
                    rhs_bg_hits >= 1 || rhs_syn_hit
                };
                if !attr_enough {
                    continue;
                }
            }
            if exact_title || exact_alias {
                let matched_phrase = if exact_title {
                    title_lc.as_str()
                } else {
                    matched_alias_lc.as_deref().unwrap_or("")
                };
                let mut rem_dist_total = 0usize;
                let mut rem_dist_hits = 0usize;
                for bg in &dist_bg {
                    if !matched_phrase.contains(bg.as_str()) {
                        rem_dist_total += 1;
                        if head.contains(bg.as_str()) || sum_lc.contains(bg.as_str()) {
                            rem_dist_hits += 1;
                        }
                    }
                }
                if rem_dist_total >= 3 && rem_dist_hits == 0 {
                    continue;
                }
            }
        }
        // Strict distinctive-entity & relevance floor to reject unrelated/unanswerable distractors.
        let neural_grounded = neural_cosine.is_some_and(|nc| nc >= 0.56);
        let phonetic_score = if !exact_title
            && !exact_alias
            && !neural_grounded
            && dist_cov < 0.85
            && !q_py_runs.is_empty()
        {
            phonetic_title_match_score_with_runs(&q_py_runs, &n.title, alias_slice)
        } else {
            0.0
        };
        let phonetic_grounded = phonetic_score >= 0.68;
        if phonetic_grounded {
            lex += phonetic_score * 10.5;
        }
        let grounded = if exact_title || exact_alias || neural_grounded || phonetic_grounded {
            true
        } else if total_dist >= 2 && dist_hits == 0 {
            false
        } else if dist_hits >= 2 {
            if total_dist >= 5 {
                dist_cov >= 0.28 || (dist_head >= 2 && dist_cov >= 0.22)
            } else {
                lit_head >= 1 || dist_cov >= 0.25 || cov >= 0.25 || cosine >= 0.22
            }
        } else if dist_hits == 1 {
            if total_dist >= 4 {
                // On long queries with many distinctive terms (after synonym/generic masking),
                // a single distinctive hit must land in title/alias/tag, cover >=25% of
                // distinctive terms, AND be corroborated by synonyms or vector agreement.
                dist_head >= 1 && dist_cov >= 0.25 && (syn_hits >= 1 || cosine >= 0.35)
            } else {
                tag_hit || lit_head >= 1 || syn_hits >= 1 || total_terms <= 2 || cosine >= 0.24
            }
        } else {
            // Query consists primarily of concept/synonym terms (e.g. "停机窗口目标是不超过多久？")
            (lit_hits >= 2 && (lit_head >= 1 || cov >= 0.28 || cosine >= 0.22))
                || (syn_hits >= 2 && cosine >= 0.28)
                || (lit_hits >= 1 && syn_hits >= 1 && cosine >= 0.22)
                || (syn_hits >= 1 && !q_syns.is_empty() && total_dist == 0 && (lit_head >= 1 || cosine >= 0.16))
        };
        if !grounded {
            continue;
        }
        let mut exact_bonus = 0.0f64;
        if exact_title { exact_bonus += 0.040; }
        if exact_alias { exact_bonus += 0.032; }
        if tag_hit { exact_bonus += 0.015; }
        if phonetic_grounded { exact_bonus += 0.032 * phonetic_score; }
        exact_bonus += 0.018 * cov.min(1.0);
        if dist_hits > 0 && total_dist > 0 {
            exact_bonus += 0.016 * (dist_hits as f64 / total_dist as f64);
        }
        if let Some(nc) = neural_cosine
            && nc >= 0.52
        {
            exact_bonus += 0.032 * ((nc - 0.50) as f64);
        }
        // Calibrated freshness tie-breaker for active unarchived temporal supersession on real dates.
        if !has_explicit_period
            && max_valid_updated_ms >= MIN_VALID_WORK_MS
            && n.updated_ms >= MIN_VALID_WORK_MS
        {
            let age_days = (max_valid_updated_ms.saturating_sub(n.updated_ms) as f64) / 86_400_000.0;
            exact_bonus += 0.014 * (-age_days / 120.0).exp();
        }
        evals.push(CandidateEval {
            id: n.id.clone(),
            lex_score: lex,
            cosine,
            neural_cosine,
            exact_bonus,
            manual: n.origin == "manual",
            updated_ms: n.updated_ms,
        });
    }
    if evals.is_empty() {
        return vec![];
    }
    let mut lex_order: Vec<usize> = (0..evals.len()).collect();
    lex_order.sort_by(|&a, &b| {
        evals[b].lex_score.total_cmp(&evals[a].lex_score)
            .then(evals[b].manual.cmp(&evals[a].manual))
            .then(evals[b].updated_ms.cmp(&evals[a].updated_ms))
            .then(evals[a].id.cmp(&evals[b].id))
    });
    let mut lex_rank = vec![0usize; evals.len()];
    let mut prev_lex: Option<f64> = None;
    let mut cur_lex_rank = 0usize;
    for (pos, idx) in lex_order.into_iter().enumerate() {
        let sc = evals[idx].lex_score;
        if prev_lex.is_none_or(|p| (p - sc).abs() > 1e-9) {
            cur_lex_rank = pos + 1;
            prev_lex = Some(sc);
        }
        lex_rank[idx] = cur_lex_rank;
    }
    let has_neural = neural_scores.is_some_and(|m| !m.is_empty());
    let mut sem_order: Vec<usize> = if has_neural {
        (0..evals.len())
            .filter(|&i| evals[i].neural_cosine.is_some_and(|c| c >= 0.45))
            .collect()
    } else {
        (0..evals.len()).filter(|&i| evals[i].cosine >= 0.18).collect()
    };
    sem_order.sort_by(|&a, &b| {
        let sa = if has_neural { evals[a].neural_cosine.unwrap_or(0.0) } else { evals[a].cosine };
        let sb = if has_neural { evals[b].neural_cosine.unwrap_or(0.0) } else { evals[b].cosine };
        sb.total_cmp(&sa)
            .then_with(|| evals[b].lex_score.total_cmp(&evals[a].lex_score))
            .then_with(|| evals[b].cosine.total_cmp(&evals[a].cosine))
            .then(evals[b].manual.cmp(&evals[a].manual))
            .then(evals[b].updated_ms.cmp(&evals[a].updated_ms))
            .then(evals[a].id.cmp(&evals[b].id))
    });
    let mut sem_rank = vec![0usize; evals.len()];
    let mut prev_sem: Option<f32> = None;
    let mut cur_sem_rank = 0usize;
    for (pos, idx) in sem_order.into_iter().enumerate() {
        let sc = if has_neural {
            evals[idx].neural_cosine.unwrap_or(0.0)
        } else {
            evals[idx].cosine
        };
        if prev_sem.is_none_or(|p| (p - sc).abs() > 1e-6) {
            cur_sem_rank = pos + 1;
            prev_sem = Some(sc);
        }
        sem_rank[idx] = cur_sem_rank;
    }
    const K: f64 = 60.0;
    let sem_weight = if has_neural { 1.15 } else { 0.75 };
    let mut fused: Vec<(String, f64, bool, i64)> = evals
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let r_lex = if e.lex_score > 0.0 || !has_neural {
                1.0 / (K + lex_rank[i] as f64)
            } else {
                0.0
            };
            let r_sem = if sem_rank[i] > 0 { sem_weight / (K + sem_rank[i] as f64) } else { 0.0 };
            (e.id.clone(), r_lex + r_sem + e.exact_bonus, e.manual, e.updated_ms)
        })
        .collect();
    fused.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then(b.2.cmp(&a.2))
            .then(b.3.cmp(&a.3))
            .then(a.0.cmp(&b.0))
    });
    fused.into_iter().map(|(id, sc, _, _)| (id, sc)).collect()
}

fn select_seed_ids(ranked: &[(String, f64)], max_nodes: usize) -> Vec<String> {
    let seed_cap = (max_nodes / 2).max(3).min(max_nodes);
    let Some((_, top)) = ranked.first() else {
        return vec![];
    };
    let floor = if *top >= 0.065 { top * 0.72 } else { top * 0.60 };
    ranked
        .iter()
        .take(seed_cap)
        .enumerate()
        .filter(|(i, (_, sc))| *i == 0 || *sc >= floor)
        .map(|(_, (id, _))| id.clone())
        .collect()
}

fn collect_ascii_word_positions(
    hay: &str,
    word: &str,
    map_byte: &dyn Fn(usize) -> Option<usize>,
) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(pos) = hay[from..].find(word) {
        let abs = from + pos;
        let left_ok = abs == 0
            || !hay[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let end = abs + word.len();
        let right_ok = end == hay.len()
            || !hay[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        if left_ok && right_ok && let Some(ci) = map_byte(abs) {
            out.push(ci);
        }
        from = abs + word.len().max(1);
    }
    out
}

/// Produces a UTF-8 char-boundary-safe summary within `max_chars` that centers on the
/// highest-scoring query match window when the relevant facts lie past the head of a long document.
pub(crate) fn query_centered_summary(summary: &str, query: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    // Fast byte-length short-circuit: a UTF-8 string with <= max_chars bytes has <= max_chars chars.
    if summary.len() <= max_chars {
        return summary.to_owned();
    }
    let chars: Vec<char> = summary.chars().collect();
    if chars.len() <= max_chars {
        return summary.to_owned();
    }
    let q_lc = fast_lowercase(query.trim());
    if q_lc.is_empty() {
        return chars[..max_chars].iter().collect();
    }

    let (bigrams, ascii) = extract_terms(&q_lc);
    let (dist_bg, dist_asc) = extract_distinctive_terms(&q_lc);
    let q_syns = match_synonym_groups(&q_lc);
    if bigrams.is_empty() && ascii.is_empty() && q_syns.is_empty() {
        return chars[..max_chars].iter().collect();
    }

    // Fast path for CJK+ASCII text (`sum_lc.len() == summary.len()`): store 1 byte offset per
    // char and binary-search hit offsets (zero 45KB byte_to_char expansion!); fall back to exact
    // Unicode per-byte map only if case folding changed byte length (e.g. Turkish İ).
    let fast_lc = fast_lowercase(summary);
    let mut sum_lc = String::new();
    let mut char_byte_starts: Vec<usize> = Vec::new();
    let mut byte_to_char: Vec<usize> = Vec::new();
    let use_fast_map = fast_lc.len() == summary.len();
    if use_fast_map {
        sum_lc = fast_lc;
        char_byte_starts.reserve(chars.len());
        let mut off = 0usize;
        for &ch in &chars {
            char_byte_starts.push(off);
            off += ch.len_utf8();
        }
    } else {
        sum_lc.reserve(summary.len());
        byte_to_char.reserve(summary.len());
        for (ci, ch) in chars.iter().enumerate() {
            for lc in ch.to_lowercase() {
                let mut buf = [0u8; 4];
                let encoded = lc.encode_utf8(&mut buf);
                for _ in 0..encoded.len() {
                    byte_to_char.push(ci);
                }
                sum_lc.push_str(encoded);
            }
        }
    }
    let map_byte = |b: usize| -> Option<usize> {
        if use_fast_map {
            match char_byte_starts.binary_search(&b) {
                Ok(ci) => Some(ci),
                Err(ins) => ins.checked_sub(1),
            }
        } else {
            byte_to_char.get(b).copied()
        }
    };

    let mut term_count = 0usize;
    let mut hits: Vec<(usize, usize, f64)> = Vec::new();

    for bg in &bigrams {
        let mut positions: Vec<usize> = sum_lc
            .match_indices(bg.as_str())
            .filter_map(|(b, _)| map_byte(b))
            .collect();
        positions.dedup();
        if !positions.is_empty() {
            let base = if dist_bg.contains(bg) { 3.5 } else { 1.6 };
            let idf = 1.0 / (1.0 + (positions.len() as f64).ln());
            let w = base * idf;
            let tid = term_count;
            term_count += 1;
            for pos in positions {
                hits.push((pos, tid, w));
            }
        }
    }
    for word in &ascii {
        let mut positions = collect_ascii_word_positions(&sum_lc, word, &map_byte);
        positions.dedup();
        if !positions.is_empty() {
            let base = if dist_asc.contains(word) { 4.5 } else { 2.2 };
            let idf = 1.0 / (1.0 + (positions.len() as f64).ln());
            let w = base * idf;
            let tid = term_count;
            term_count += 1;
            for pos in positions {
                hits.push((pos, tid, w));
            }
        }
    }
    for gid in &q_syns {
        let mut positions = Vec::new();
        for &syn_term in SYNONYM_GROUPS[*gid] {
            if syn_term.is_ascii() {
                positions.extend(collect_ascii_word_positions(&sum_lc, syn_term, &map_byte));
            } else {
                positions.extend(
                    sum_lc
                        .match_indices(syn_term)
                        .filter_map(|(b, _)| map_byte(b)),
                );
            }
        }
        positions.sort_unstable();
        positions.dedup();
        if !positions.is_empty() {
            let idf = 1.0 / (1.0 + (positions.len() as f64).ln());
            let w = 2.4 * idf;
            let tid = term_count;
            term_count += 1;
            for pos in positions {
                hits.push((pos, tid, w));
            }
        }
    }

    if hits.is_empty() {
        return chars[..max_chars].iter().collect();
    }
    hits.sort_unstable_by_key(|&(pos, tid, _)| (pos, tid));

    const SEP: &str = " … ";
    const SEP_CHARS: usize = 3;
    let head_len = (max_chars * 3 / 10).min(180);
    let win_budget = max_chars.saturating_sub(head_len + SEP_CHARS);
    if win_budget < 80 {
        return chars[..max_chars].iter().collect();
    }

    // Mark terms already covered in the preserved title/header prefix `[0, head_len)` so the
    // body sliding window optimizes strictly for NEW needle information past `head_len` instead
    // of early-returning header-only boilerplate on 15k–17k char long documents.
    let mut head_prefix_covered = vec![false; term_count];
    for &(pos, tid, _) in &hits {
        if pos >= head_len {
            break;
        }
        head_prefix_covered[tid] = true;
    }

    let body_hits: Vec<(usize, usize, f64)> = hits
        .iter()
        .copied()
        .filter(|&(pos, _, _)| pos >= head_len)
        .collect();
    if body_hits.is_empty() {
        return chars[..max_chars].iter().collect();
    }

    // Two-pointer sliding window over `body_hits` (`pos >= head_len`), weighting terms NOT already
    // covered in `[0, head_len)` at 1.0x and repeated header terms at 0.15x.
    let mut counts = vec![0usize; term_count];
    let mut cur_score = 0.0f64;
    let mut cur_uncov = 0.0f64;
    let mut left = 0usize;
    let mut best_score = 0.0f64;
    let mut best_uncov = 0.0f64;
    let mut best_first = 0usize;
    let mut best_last = 0usize;

    for right in 0..body_hits.len() {
        let (r_pos, r_tid, r_w) = body_hits[right];
        let eff_w = if head_prefix_covered[r_tid] { r_w * 0.15 } else { r_w };
        if counts[r_tid] == 0 {
            cur_score += eff_w;
            if !head_prefix_covered[r_tid] {
                cur_uncov += r_w;
            }
        }
        counts[r_tid] += 1;
        while body_hits[right].0.saturating_sub(body_hits[left].0) >= win_budget {
            let (_, l_tid, l_w) = body_hits[left];
            counts[l_tid] -= 1;
            if counts[l_tid] == 0 {
                let l_eff = if head_prefix_covered[l_tid] { l_w * 0.15 } else { l_w };
                cur_score -= l_eff;
                if !head_prefix_covered[l_tid] {
                    cur_uncov -= l_w;
                }
            }
            left += 1;
        }
        let span = r_pos.saturating_sub(body_hits[left].0);
        let better = cur_score > best_score + 1e-9
            || ((cur_score - best_score).abs() <= 1e-9
                && span < best_last.saturating_sub(best_first));
        if better {
            best_score = cur_score;
            best_uncov = cur_uncov;
            best_first = body_hits[left].0;
            best_last = r_pos;
        }
    }

    if best_last < max_chars || (best_uncov < 0.8 && best_score < 1.0) {
        return chars[..max_chars].iter().collect();
    }

    let cluster_span = best_last.saturating_sub(best_first);
    let lead_pad = (win_budget.saturating_sub(cluster_span) / 2).min(100);
    let mut win_start = best_first.saturating_sub(lead_pad);

    // Prefer snapping cleanly to a line/sentence start just before the matched cluster
    // so markers like "核心决议与关键事实：" remain intact at the start of the snippet.
    let snap_floor = best_first.saturating_sub(80);
    if let Some(nl_offset) = chars[snap_floor..=best_first]
        .iter()
        .rposition(|&c| c == '\n')
    {
        let candidate = snap_floor + nl_offset + 1;
        if best_last.saturating_add(32) <= candidate.saturating_add(win_budget) {
            win_start = candidate;
        }
    }

    let max_start = chars.len().saturating_sub(win_budget);
    win_start = win_start.min(max_start);
    if win_start <= head_len {
        return chars[..max_chars].iter().collect();
    }

    let mid_end = (win_start + win_budget).min(chars.len());

    // Dual-needle packing for long multi-section documents (e.g. 15k–17k char specs with two
    // distant facts): if uncovered distinctive query terms exist outside `[0..head_len)` and
    // Span 1, split the budget cleanly into `head … span1 … span2` (strictly `<= max_chars`).
    if max_chars >= 400 && chars.len() > max_chars * 2 {
        let mut covered = vec![false; term_count];
        for &(pos, tid, _) in &hits {
            if pos < head_len || (pos >= win_start && pos < mid_end) {
                covered[tid] = true;
            }
        }
        let uncov_hits: Vec<(usize, usize, f64)> = hits
            .iter()
            .copied()
            .filter(|&(pos, tid, _)| !covered[tid] && pos >= head_len)
            .collect();
        if !uncov_hits.is_empty() {
            let head2_len = (max_chars / 5).min(110);
            let span_budget = max_chars
                .saturating_sub(head2_len + SEP_CHARS * 2)
                / 2;
            if span_budget >= 140 {
                let mut u_counts = vec![0usize; term_count];
                let mut u_cur = 0.0f64;
                let mut u_left = 0usize;
                let mut u_best = 0.0f64;
                let mut u_first = 0usize;
                let mut u_last = 0usize;
                for r in 0..uncov_hits.len() {
                    let (rp, rt, rw) = uncov_hits[r];
                    if u_counts[rt] == 0 {
                        u_cur += rw;
                    }
                    u_counts[rt] += 1;
                    while uncov_hits[r].0.saturating_sub(uncov_hits[u_left].0) >= span_budget {
                        let (_, lt, lw) = uncov_hits[u_left];
                        u_counts[lt] -= 1;
                        if u_counts[lt] == 0 {
                            u_cur -= lw;
                        }
                        u_left += 1;
                    }
                    let sp = rp.saturating_sub(uncov_hits[u_left].0);
                    if u_cur > u_best + 1e-9
                        || ((u_cur - u_best).abs() <= 1e-9 && sp < u_last.saturating_sub(u_first))
                    {
                        u_best = u_cur;
                        u_first = uncov_hits[u_left].0;
                        u_last = rp;
                    }
                }
                if u_best >= 1.8 {
                    let make_snapped = |first: usize, last: usize| -> (usize, usize) {
                        let cspan = last.saturating_sub(first);
                        let pad = (span_budget.saturating_sub(cspan) / 2).min(60);
                        let mut s = first.saturating_sub(pad);
                        let floor = first.saturating_sub(64);
                        if let Some(nl_off) =
                            chars[floor..=first].iter().rposition(|&c| c == '\n')
                        {
                            let cand = floor + nl_off + 1;
                            if last.saturating_add(24) <= cand.saturating_add(span_budget) {
                                s = cand;
                            }
                        }
                        s = s.clamp(head2_len, chars.len().saturating_sub(span_budget));
                        (s, (s + span_budget).min(chars.len()))
                    };
                    let s1 = make_snapped(best_first, best_last);
                    let s2 = make_snapped(u_first, u_last);
                    let (a, b) = if s1.0 <= s2.0 { (s1, s2) } else { (s2, s1) };
                    if a.1 <= b.0 {
                        let head: String = chars[..head2_len].iter().collect();
                        let part_a: String = chars[a.0..a.1].iter().collect();
                        let part_b: String = chars[b.0..b.1].iter().collect();
                        return format!("{head}{SEP}{part_a}{SEP}{part_b}");
                    } else {
                        let merged_s = a.0.clamp(head2_len, chars.len().saturating_sub(win_budget));
                        let merged_e = (merged_s + win_budget).min(chars.len());
                        let head: String = chars[..head_len].iter().collect();
                        let mid: String = chars[merged_s..merged_e].iter().collect();
                        return format!("{head}{SEP}{mid}");
                    }
                }
            }
        }
    }

    let head: String = chars[..head_len].iter().collect();
    let mid: String = chars[win_start..mid_end].iter().collect();
    format!("{head}{SEP}{mid}")
}

#[allow(clippy::too_many_arguments)]
fn finalize_subgraph(
    node_map: &BTreeMap<String, ResolvedNode>,
    overrides: &BTreeMap<String, StoredNodeOverride>,
    visited: &BTreeMap<String, usize>,
    rank_pos: &BTreeMap<String, usize>,
    neighbor_order: &BTreeMap<String, usize>,
    promoted_targets: &BTreeMap<String, f64>,
    bridge_nodes: &BTreeSet<String>,
    superseded_map: &BTreeMap<String, String>,
    picked_edges: Vec<StoredKbEdge>,
    cross_modal_evidence: Vec<CrossModalEvidenceItem>,
    cross_modal_links: Vec<CrossModalLink>,
    decision_evolutions: Vec<DecisionEvolution>,
    open_commitments: Vec<OpenCommitment>,
    workstreams: Vec<KbContextWorkstream>,
    weave_insights: Vec<KbContextInsight>,
    query: &str,
    max_bytes: usize,
    ref_now_ms: i64,
) -> KbContextSubgraph {
    let title_of = |id: &str| -> String {
        node_map
            .get(id)
            .map(|n| n.title.clone())
            .or_else(|| overrides.get(id).and_then(|o| o.title.clone()))
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| id.to_owned())
    };
    let mut out_nodes: Vec<KbContextNode> = visited
        .iter()
        .filter_map(|(id, &hop)| {
            let n = node_map.get(id)?;
            Some(KbContextNode {
                id: n.id.clone(),
                title: n.title.clone(),
                kind: n.kind.clone(),
                summary: query_centered_summary(&n.summary, query, 600),
                tags: n.tags.clone(),
                aliases: n.aliases.clone(),
                role: n.role.clone(),
                identity: n.identity.clone(),
                source_label: if n.origin == "manual" { "手动图谱节点" } else { "图谱节点" }.into(),
                origin: n.origin.clone(),
                hop,
                work_date: format_work_date(n.updated_ms),
                recency_status: compute_recency_status(&n.tags, n.updated_ms, ref_now_ms),
                superseded_by: superseded_map.get(&n.id).cloned(),
                graph_bridge: bridge_nodes.contains(&n.id).then_some(true),
            })
        })
        .collect();
    out_nodes.sort_by(|a, b| {
        let a_prom = promoted_targets.get(&a.id).copied();
        let b_prom = promoted_targets.get(&b.id).copied();
        let prom_ord = match (b_prom, a_prom) {
            (Some(bp), Some(ap)) => bp.total_cmp(&ap),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (None, None) => std::cmp::Ordering::Equal,
        };
        let a_seed = a.hop == 0;
        let b_seed = b.hop == 0;
        prom_ord
            .then_with(|| b_seed.cmp(&a_seed))
            .then_with(|| {
                if a_seed && b_seed {
                    rank_pos
                        .get(&a.id)
                        .copied()
                        .unwrap_or(usize::MAX)
                        .cmp(&rank_pos.get(&b.id).copied().unwrap_or(usize::MAX))
                } else {
                    neighbor_order
                        .get(&a.id)
                        .copied()
                        .unwrap_or(usize::MAX)
                        .cmp(&neighbor_order.get(&b.id).copied().unwrap_or(usize::MAX))
                        .then_with(|| a.hop.cmp(&b.hop))
                }
            })
            .then(a.title.cmp(&b.title))
    });
    let out_edges: Vec<KbContextEdge> = picked_edges
        .into_iter()
        .map(|e| {
            let ft = title_of(&e.from_id);
            let tt = title_of(&e.to_id);
            let lbl = if e.relation_label.trim().is_empty() {
                e.relation.as_str()
            } else {
                e.relation_label.as_str()
            };
            KbContextEdge {
                from: e.from_id.clone(),
                from_title: ft.clone(),
                to: e.to_id.clone(),
                to_title: tt.clone(),
                relation: e.relation.clone(),
                relation_label: lbl.to_owned(),
                triple: format!("{ft} --[{lbl}]--> {tt}"),
                note: e.note.clone().map(|s| s.chars().take(240).collect()),
                origin: e.origin.clone(),
            }
        })
        .collect();
    let mut sub = KbContextSubgraph {
        nodes: out_nodes,
        edges: out_edges,
        cross_modal_evidence,
        cross_modal_links,
        decision_evolutions,
        open_commitments,
        workstreams,
        weave_insights,
    };
    while max_bytes > 0
        && serde_json::to_vec(&sub).is_ok_and(|b| b.len() > max_bytes)
    {
        if sub.cross_modal_links.len() > 2 {
            sub.cross_modal_links.pop();
        } else if sub.weave_insights.len() > 2 {
            sub.weave_insights.pop();
        } else if sub.workstreams.len() > 1 {
            sub.workstreams.pop();
        } else if sub.open_commitments.len() > 2 {
            sub.open_commitments.pop();
        } else if sub.cross_modal_evidence.len() > 2 {
            sub.cross_modal_evidence.pop();
        } else if sub.nodes.len() > 1 {
            let dropped = sub.nodes.pop().unwrap();
            sub.edges.retain(|e| e.from != dropped.id && e.to != dropped.id);
        } else if !sub.edges.is_empty() {
            sub.edges.pop();
        } else if !sub.cross_modal_evidence.is_empty() {
            sub.cross_modal_evidence.pop();
        } else if !sub.open_commitments.is_empty() {
            sub.open_commitments.pop();
        } else if !sub.weave_insights.is_empty() {
            sub.weave_insights.pop();
        } else if !sub.workstreams.is_empty() {
            sub.workstreams.pop();
        } else if !sub.decision_evolutions.is_empty() {
            sub.decision_evolutions.pop();
        } else {
            break;
        }
    }
    sub
}

fn resolve_supersession_boost(
    node_map: &BTreeMap<String, ResolvedNode>,
    query: &str,
    ranked: &mut [(String, f64)],
) -> BTreeMap<String, String> {
    if ranked.len() < 2 {
        return BTreeMap::new();
    }
    let recs: Vec<intel::IntelEvidenceRecord> = ranked
        .iter()
        .take(16)
        .filter_map(|(id, _)| {
            let n = node_map.get(id)?;
            Some(intel::IntelEvidenceRecord {
                id: n.id.clone(),
                kind: n.kind.clone(),
                modality: "document".into(),
                title: n.title.clone(),
                body: n.summary.clone(),
                subject_hint: None,
                group_key: None,
                owner_hints: Vec::new(),
                occurred_date: format_work_date(n.updated_ms),
                timestamp_ms: n.updated_ms,
                source_label: if n.origin == "manual" { "手动图谱节点" } else { "图谱节点" }.into(),
                tags: n.tags.clone(),
                todo_status: None,
            })
        })
        .collect();
    let (_, superseded_map) = intel::detect_decision_evolutions(&recs);
    if !superseded_map.is_empty() && extract_query_target_period(query).is_none() {
        let mut score_by_id: BTreeMap<String, f64> = ranked.iter().cloned().collect();
        for (old_id, new_id) in &superseded_map {
            if let (Some(&old_sc), Some(&new_sc)) = (score_by_id.get(old_id), score_by_id.get(new_id)) {
                let target_new = new_sc.max(old_sc + 0.015);
                score_by_id.insert(new_id.clone(), target_new);
                score_by_id.insert(old_id.clone(), (old_sc - 0.008).max(0.001));
            }
        }
        for (id, sc) in ranked.iter_mut() {
            if let Some(&updated) = score_by_id.get(id) {
                *sc = updated;
            }
        }
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    }
    superseded_map
}

#[allow(clippy::too_many_arguments, dead_code)]
pub fn select_kb_context_subgraph(
    nodes: &[StoredKbNode],
    edges: &[StoredKbEdge],
    overrides: &BTreeMap<String, StoredNodeOverride>,
    deleted_edges: &BTreeSet<String>,
    archives: &BTreeMap<(String, String), StoredArchive>,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
    max_bytes: usize,
) -> KbContextSubgraph {
    if query.trim().is_empty() || max_nodes == 0 {
        return KbContextSubgraph::default();
    }
    let mut node_map: BTreeMap<String, ResolvedNode> = BTreeMap::new();
    for n in nodes {
        if archives.get(&("node".into(), n.id.clone())).is_some_and(|a| a.archived) {
            continue;
        }
        if let Some(res) = resolve_node(n, overrides.get(&n.id)) {
            node_map.insert(res.id.clone(), res);
        }
    }
    let ref_now_ms = now_ms();
    let base_ranked = eval_candidates(&node_map, query, None, None, None);
    let (mut ranked, mut exclude_historical_in_bfs) =
        apply_temporal_ranking(&node_map, query, base_ranked, ref_now_ms);
    if ranked.is_empty() {
        return KbContextSubgraph::default();
    }
    let evolution_intent = intel::query_has_evolution_intent(query);
    if evolution_intent && !is_broad_recency_work_query(query) {
        // Evolution / comparison queries ("之前和现在有哪些变化？") should retain historical
        // predecessor nodes in BFS & cross-modal fusion so decision transitions are visible.
        exclude_historical_in_bfs = false;
    }
    let superseded_map = resolve_supersession_boost(&node_map, query, &mut ranked);
    let live_edges: Vec<StoredKbEdge> = edges
        .iter()
        .filter(|e| !e.deleted && !deleted_edges.contains(&e.id))
        .cloned()
        .collect();

    let seed_ids_vec = select_seed_ids(&ranked, max_nodes);
    let seed_pairs: Vec<(String, f64)> = seed_ids_vec
        .iter()
        .filter_map(|id| {
            ranked
                .iter()
                .find(|(rid, _)| rid == id)
                .map(|(rid, sc)| (rid.clone(), *sc))
        })
        .collect();
    let sp_nodes: BTreeMap<String, spreading::SpreadingNodeView<'_>> = node_map
        .iter()
        .map(|(id, n)| {
            (
                id.clone(),
                spreading::SpreadingNodeView {
                    kind: &n.kind,
                    title: &n.title,
                    summary: &n.summary,
                    tags: &n.tags,
                    aliases: &n.aliases,
                    updated_ms: n.updated_ms,
                },
            )
        })
        .collect();
    let query_period_ms = query_point_in_time_window_ms(query, extract_query_target_period(query));
    let sp_cfg = spreading::SpreadingConfig {
        exclude_historical: exclude_historical_in_bfs,
        ref_now_ms,
        explicit_period: extract_query_target_period(query).is_some() || query_period_ms.is_some(),
        query_period_ms,
        ..Default::default()
    };
    let sp_out = spreading::compute_spreading_activation(
        &seed_pairs,
        &live_edges,
        None,
        &sp_nodes,
        None,
        query,
        max_hops.min(3),
        &sp_cfg,
    );
    if !is_broad_recency_work_query(query) && !is_period_focused_query(query) {
        spreading::apply_graph_rrf_reinforcement(&mut ranked, &sp_out);
    }
    let rank_pos: BTreeMap<String, usize> =
        ranked.iter().enumerate().map(|(i, (id, _))| (id.clone(), i)).collect();

    let mut visited: BTreeMap<String, usize> = BTreeMap::new();
    let mut seed_set: BTreeSet<String> = BTreeSet::new();
    for id in seed_ids_vec {
        visited.insert(id.clone(), 0);
        seed_set.insert(id);
    }
    let allowed_ids: BTreeSet<String> = node_map
        .iter()
        .filter(|(_, n)| !exclude_historical_in_bfs || !node_is_historical(&n.tags, n.updated_ms, ref_now_ms))
        .map(|(id, _)| id.clone())
        .collect();
    let neighbor_budget = max_nodes.saturating_sub(visited.len());
    let picked_nbrs =
        spreading::select_prioritized_neighbors(&sp_out, &seed_set, &allowed_ids, neighbor_budget);
    let mut neighbor_order: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, (nid, hop, _)) in picked_nbrs.into_iter().enumerate() {
        visited.insert(nid.clone(), hop);
        neighbor_order.insert(nid, idx);
    }

    let mut cand_edges: Vec<StoredKbEdge> = Vec::new();
    let mut seen_eids: BTreeSet<String> = BTreeSet::new();
    for e in &live_edges {
        if visited.contains_key(&e.from_id)
            && visited.contains_key(&e.to_id)
            && seen_eids.insert(e.id.clone())
        {
            cand_edges.push(e.clone());
        }
    }
    let mut picked_edges = spreading::prioritize_edges(
        cand_edges,
        None,
        &sp_out,
        ref_now_ms,
        sp_cfg.explicit_period,
        sp_cfg.query_period_ms,
        max_edges,
    );
    if picked_edges.len() < max_edges {
        for e in &live_edges {
            if picked_edges.len() >= max_edges {
                break;
            }
            let from_in = visited.get(&e.from_id).is_some_and(|&d| d < max_hops);
            let to_in = visited.get(&e.to_id).is_some_and(|&d| d < max_hops);
            if from_in ^ to_in {
                let ext_id = if from_in { &e.to_id } else { &e.from_id };
                let ext_blocked = exclude_historical_in_bfs
                    && node_map
                        .get(ext_id)
                        .is_some_and(|pn| node_is_historical(&pn.tags, pn.updated_ms, ref_now_ms));
                if !ext_blocked && seen_eids.insert(e.id.clone()) {
                    picked_edges.push(e.clone());
                }
            }
        }
    }

    let intel_records: Vec<intel::IntelEvidenceRecord> = visited
        .keys()
        .filter_map(|id| {
            let n = node_map.get(id)?;
            Some(intel::IntelEvidenceRecord {
                id: n.id.clone(),
                kind: n.kind.clone(),
                modality: "document".into(),
                title: n.title.clone(),
                body: n.summary.clone(),
                subject_hint: None,
                group_key: None,
                owner_hints: Vec::new(),
                occurred_date: format_work_date(n.updated_ms),
                timestamp_ms: n.updated_ms,
                source_label: if n.origin == "manual" { "手动图谱节点" } else { "图谱节点" }.into(),
                tags: n.tags.clone(),
                todo_status: None,
            })
        })
        .collect();
    let (evolutions, evo_sup) = intel::detect_decision_evolutions(&intel_records);
    let mut final_sup = superseded_map;
    for (k, v) in evo_sup {
        final_sup.entry(k).or_insert(v);
    }
    let (known_people_owned, target_person_aliases) =
        collect_known_and_target_people(&visited, &node_map, query);
    let known_people_refs: Vec<&str> = known_people_owned.iter().map(String::as_str).collect();
    let include_blockers = intel::query_has_blocker_or_weekly_intent(query);
    let open_commitments = intel::extract_open_commitments_scoped(
        &intel_records,
        &[],
        &known_people_refs,
        target_person_aliases.as_deref(),
        include_blockers,
        exclude_historical_in_bfs,
        ref_now_ms,
        6,
    );

    let q_years_chk = extract_query_explicit_years(query);
    let ri_chk = spreading::detect_relational_query_intent(query);
    if !q_years_chk.is_empty()
        && (ri_chk.bridge_intent || !ri_chk.target_relations.is_empty())
        && !subgraph_grounded_in_query_years(
            &visited,
            &node_map,
            &picked_edges,
            None,
            &q_years_chk,
            sp_cfg.query_period_ms,
        )
    {
        return KbContextSubgraph::default();
    }

    let promoted_targets = spreading::compute_relational_target_promotions(
        query,
        &visited,
        &picked_edges,
        None,
        &sp_nodes,
        &sp_out,
        ref_now_ms,
        sp_cfg.explicit_period,
        sp_cfg.query_period_ms,
    );

    finalize_subgraph(
        &node_map,
        overrides,
        &visited,
        &rank_pos,
        &neighbor_order,
        &promoted_targets,
        &sp_out.bridge_nodes,
        &final_sup,
        picked_edges,
        Vec::new(),
        Vec::new(),
        evolutions,
        open_commitments,
        Vec::new(),
        Vec::new(),
        query,
        max_bytes,
        ref_now_ms,
    )
}

#[allow(dead_code)]
pub(crate) fn query_kb_context(
    kb: &KbStore,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
) -> Option<KbContextSubgraph> {
    let active = kb.active_embedder();
    query_kb_context_enriched(kb, None, query, max_hops, max_nodes, max_edges, active.as_deref())
}

fn resolve_entity_override_node(
    kb: &KbStore,
    id: &str,
    ov: &StoredNodeOverride,
) -> Option<ResolvedNode> {
    if ov.deleted || !id.starts_with("entity:") {
        return None;
    }
    let base = kb.get_memory_entity_base(id);
    let (base_kind, base_title, mut aliases) =
        base.unwrap_or_else(|| ("topic".into(), String::new(), Vec::new()));
    let title = ov
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(base_title);
    let summary = ov.summary.clone().unwrap_or_default();
    let tags = ov.tags.clone().unwrap_or_default();
    if let Some(ov_al) = &ov.aliases {
        for a in ov_al {
            let clean = a.trim();
            if !clean.is_empty() && !aliases.iter().any(|x| x.trim().eq_ignore_ascii_case(clean)) {
                aliases.push(clean.to_owned());
            }
        }
    }
    if title.is_empty() && summary.is_empty() && aliases.is_empty() && tags.is_empty() {
        return None;
    }
    Some(ResolvedNode {
        id: id.to_owned(),
        kind: ov.kind.clone().unwrap_or(base_kind),
        title,
        summary,
        tags,
        aliases,
        role: ov.role.clone(),
        identity: ov.identity.clone(),
        origin: "system".into(),
        updated_ms: ov.updated_ms,
    })
}

#[allow(dead_code)]
pub(crate) fn query_kb_context_with_embedder(
    kb: &KbStore,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
    embedder: Option<&dyn KbTextEmbedder>,
) -> Option<KbContextSubgraph> {
    query_kb_context_enriched(kb, None, query, max_hops, max_nodes, max_edges, embedder)
}

/// Full flagship retrieval pipeline:
/// 1. Hybrid FTS5/BM25 + dense neural/hash vector + corroborated phonetic ASR candidate recall
/// 2. Temporal decay, recency-vs-historical intent routing & active supersession awareness
/// 3. 1-2 hop hub-damped Typed Personalized PageRank (Spreading Activation) & entity-bridge boost
/// 4. Cross-Modal Evidence Fusion (documents + voice transcripts + screen OCR + audio bookmarks)
/// 5. Decision-Evolution / Contradiction detection & zero-hallucination Open Commitment intelligence
#[allow(clippy::too_many_arguments, dead_code)]
pub(crate) fn query_kb_context_enriched(
    kb: &KbStore,
    perception: Option<&PerceptionStore>,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
    embedder: Option<&dyn KbTextEmbedder>,
) -> Option<KbContextSubgraph> {
    query_kb_context_scoped(kb, perception, None, query, max_hops, max_nodes, max_edges, embedder)
}

/// Returns true when any of the top-3 `ranked` candidates already directly matches the query's
/// entity title, alias, or distinctive terms in its head — avoiding unnecessary phonetic scans on
/// exact/direct queries while triggering phonetic ASR rescue when distractors only matched generic
/// terms (e.g. `"林资微负责的预算"` hitting an unrelated budget node).
fn top_candidates_have_direct_entity_hit(
    ranked: &[(String, f64)],
    node_map: &BTreeMap<String, ResolvedNode>,
    neural_scores: &BTreeMap<String, f32>,
    query: &str,
) -> bool {
    if let Some((top_id, top_sc)) = ranked.first()
        && (*top_sc >= 0.060 || neural_scores.get(top_id).is_some_and(|&nc| nc >= 0.56))
    {
        return true;
    }
    let q_lc = query.trim().to_lowercase();
    let (dist_bg, dist_asc) = extract_distinctive_terms(&q_lc);
    let has_dist = !dist_bg.is_empty() || !dist_asc.is_empty();
    for (id, _) in ranked.iter().take(3) {
        let Some(n) = node_map.get(id) else {
            continue;
        };
        let title_lc = n.title.trim().to_lowercase();
        if !title_lc.is_empty()
            && (title_lc == q_lc
                || contains_exact_phrase(&q_lc, &title_lc)
                || contains_exact_phrase(&title_lc, &q_lc))
        {
            return true;
        }
        let has_paren = n.title.contains('(') || n.title.contains('（') || n.title.contains('即');
        let bilingual = if has_paren {
            dedup_resolver::extract_bilingual_aliases(&n.title, &n.aliases)
        } else {
            Vec::new()
        };
        let alias_slice: &[String] = if has_paren { &bilingual } else { &n.aliases };
        if alias_slice.iter().any(|a| {
            let al = a.trim().to_lowercase();
            !al.is_empty() && (al == q_lc || contains_exact_phrase(&q_lc, &al))
        }) {
            return true;
        }
        if has_dist {
            let mut head = title_lc;
            for a in alias_slice {
                head.push(' ');
                head.push_str(&a.to_lowercase());
            }
            for t in &n.tags {
                head.push(' ');
                head.push_str(&t.to_lowercase());
            }
            let bg_hits = dist_bg.iter().filter(|bg| head.contains(bg.as_str())).count();
            let bg_enough = if dist_bg.len() <= 1 {
                bg_hits >= 1
            } else {
                bg_hits >= 2
            };
            if bg_enough || dist_asc.iter().any(|w| contains_ascii_word(&head, w)) {
                return true;
            }
        }
    }
    !has_dist
}

type KbCacheKey = (String, u64, u64, i64, i64, String);

fn kb_cache_key(kb: &KbStore) -> Option<KbCacheKey> {
    let (db_file, node_cnt, max_upd, last_cmd) = kb
        .storage_reader()
        .query(|db| {
            let file: String = db.query_row("PRAGMA database_list", [], |r| r.get(2))?;
            if file.is_empty() {
                return Ok((file, 0i64, 0i64, String::new()));
            }
            let (cnt, max_u, cmd): (i64, i64, String) = db.query_row(
                "SELECT
                    (SELECT COUNT(*) FROM kbg_nodes),
                    (SELECT COALESCE(MAX(updated_ms), 0) FROM kbg_nodes),
                    COALESCE((SELECT command_key FROM sto_commands ORDER BY memory_seq DESC LIMIT 1), '')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            Ok((file, cnt, max_u, cmd))
        })
        .ok()?;
    if db_file.is_empty() {
        return None;
    }
    Some((
        db_file,
        kb.storage_memory_seq(),
        kb.mutation_generation(),
        node_cnt,
        max_upd,
        last_cmd,
    ))
}

fn ensure_index_synced_cached(kb: &KbStore, key_opt: Option<&KbCacheKey>) {
    static SYNCED_CACHE: OnceLock<Mutex<Vec<KbCacheKey>>> = OnceLock::new();
    let cache = SYNCED_CACHE.get_or_init(|| Mutex::new(Vec::with_capacity(16)));
    if let Some(key) = key_opt {
        if let Ok(guard) = cache.lock()
            && guard.iter().any(|k| k == key)
        {
            return;
        }
        if let Ok(0) = kb.ensure_index_synced(256) {
            let has_unindexed = kb
                .storage_reader()
                .query(|db| {
                    db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM kbg_nodes WHERE deleted=0 LIMIT 1)
                                AND NOT EXISTS(SELECT 1 FROM kbg_node_index_state LIMIT 1)",
                        [],
                        |r| r.get::<_, i64>(0),
                    )
                })
                .unwrap_or(1)
                != 0;
            if !has_unindexed
                && let Some(post_key) = kb_cache_key(kb)
                && let Ok(mut guard) = cache.lock()
            {
                if !guard.iter().any(|k| k == &post_key) {
                    if guard.len() >= 16 {
                        guard.remove(0);
                    }
                    guard.push(post_key);
                }
            }
        }
    } else {
        let _ = kb.ensure_index_synced(256);
    }
}

fn list_merges_cached(kb: &KbStore, key_opt: Option<&KbCacheKey>) -> Arc<BTreeMap<String, String>> {
    static MERGE_CACHE: OnceLock<Mutex<Vec<(KbCacheKey, Arc<BTreeMap<String, String>>)>>> =
        OnceLock::new();
    let cache = MERGE_CACHE.get_or_init(|| Mutex::new(Vec::with_capacity(8)));
    if let Some(key) = key_opt {
        if let Ok(guard) = cache.lock()
            && let Some((_, val)) = guard.iter().find(|(k, _)| k == key)
        {
            return Arc::clone(val);
        }
        let val = Arc::new(kb.list_merges().unwrap_or_default());
        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= 8 {
                guard.remove(0);
            }
            guard.push((key.clone(), Arc::clone(&val)));
        }
        val
    } else {
        Arc::new(kb.list_merges().unwrap_or_default())
    }
}

fn list_edge_temporal_meta_cached(
    kb: &KbStore,
    key_opt: Option<&KbCacheKey>,
) -> Arc<BTreeMap<String, BiTemporalEdgeMeta>> {
    static META_CACHE: OnceLock<Mutex<Vec<(KbCacheKey, Arc<BTreeMap<String, BiTemporalEdgeMeta>>)>>> =
        OnceLock::new();
    let cache = META_CACHE.get_or_init(|| Mutex::new(Vec::with_capacity(8)));
    if let Some(key) = key_opt {
        if let Ok(guard) = cache.lock()
            && let Some((_, val)) = guard.iter().find(|(k, _)| k == key)
        {
            return Arc::clone(val);
        }
        let val = Arc::new(kb.list_edge_temporal_meta().unwrap_or_default());
        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= 8 {
                guard.remove(0);
            }
            guard.push((key.clone(), Arc::clone(&val)));
        }
        val
    } else {
        Arc::new(kb.list_edge_temporal_meta().unwrap_or_default())
    }
}

type WeaveFeedbackSnapshot = (Vec<StoredWorkstream>, Vec<StoredWeaveInsight>);

fn list_weave_feedback_cached(
    kb: &KbStore,
    key_opt: Option<&KbCacheKey>,
) -> Arc<WeaveFeedbackSnapshot> {
    static WEAVE_CACHE: OnceLock<Mutex<Vec<(KbCacheKey, Arc<WeaveFeedbackSnapshot>)>>> =
        OnceLock::new();
    let cache = WEAVE_CACHE.get_or_init(|| Mutex::new(Vec::with_capacity(8)));
    if let Some(key) = key_opt {
        if let Ok(guard) = cache.lock()
            && let Some((_, val)) = guard.iter().find(|(k, _)| k == key)
        {
            return Arc::clone(val);
        }
        let ws = kb.list_workstreams(false, 64).unwrap_or_default();
        let ins = kb
            .list_weave_insights(Some("active"), None, None, 64)
            .unwrap_or_default();
        let val = Arc::new((ws, ins));
        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= 8 {
                guard.remove(0);
            }
            guard.push((key.clone(), Arc::clone(&val)));
        }
        val
    } else {
        Arc::new((
            kb.list_workstreams(false, 64).unwrap_or_default(),
            kb.list_weave_insights(Some("active"), None, None, 64)
                .unwrap_or_default(),
        ))
    }
}

pub(crate) fn query_has_strategic_workstream_intent(query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return false;
    }
    const STRATEGIC_CUES: &[&str] = &[
        "卡点", "瓶颈", "阻塞", "隐性依赖", "潜在依赖", "跨项目依赖", "风险隐患", "最大风险",
        "下周最该", "最该优先", "优先做什么", "优先推进", "优先级", "工作主线", "工作流",
        "主线进展", "项目健康", "停滞", "搁置", "滞后", "预警", "需要关注", "重点关注",
        "全局视角", "战略复盘", "周报总结", "下周计划", "next priority", "what should i prioritize",
        "hidden dependenc", "workstream", "bottleneck", "at risk", "stalled",
    ];
    STRATEGIC_CUES.iter().any(|c| q.contains(c))
        || (query_has_recency_intent(query) && is_broad_recency_work_query(query))
}

fn is_broad_strategic_query(query: &str) -> bool {
    if !query_has_strategic_workstream_intent(query) {
        return false;
    }
    if is_broad_recency_work_query(query) {
        return true;
    }
    let mut s = query.to_lowercase();
    const STRIP: &[&str] = &[
        "what should i prioritize", "hidden dependencies", "hidden dependency", "next priority",
        "next week", "workstreams", "workstream", "bottlenecks", "bottleneck", "prioritize",
        "priority", "blockers", "blocker", "stalled", "at risk", "recent", "current", "active",
        "risks", "risk", "focus", "what", "which", "should", "are", "the", "top", "key", "my",
        "our", "to", "do", "on", "in", "and", "or", "i",
        "跨项目依赖", "隐性依赖", "潜在依赖", "风险隐患", "最大风险", "下周最该", "最该优先",
        "优先做什么", "优先推进", "工作主线", "主线进展", "项目健康", "健康度", "需要关注",
        "重点关注", "全局视角", "战略复盘", "周报总结", "下周计划", "优先级", "工作流",
        "最近", "近期", "本周", "下周", "当前", "目前", "有哪些", "有什么", "最该", "应该",
        "优先", "做什么", "推进", "卡点", "瓶颈", "阻塞", "依赖", "风险", "隐患", "工作",
        "项目", "事项", "进展", "健康", "状态", "情况", "问题", "停滞", "搁置", "滞后",
        "预警", "需要", "重点", "关注", "全局", "战略", "复盘", "总结", "梳理", "一下",
        "帮我", "看看", "请问", "列出", "计划", "安排", "我们", "咱们", "团队", "部门",
        "我", "的", "和", "与", "及", "或", "吗", "呢", "最", "该", "做", "什么", "哪些",
        "有", "在", "了", "啊", "吧",
    ];
    for tok in STRIP {
        s = s.replace(tok, " ");
    }
    let remaining: String = s
        .chars()
        .filter(|c| c.is_alphanumeric() && !c.is_whitespace())
        .collect();
    remaining.chars().count() < 2
}

fn query_point_in_time_window_ms(
    query: &str,
    target_period: Option<(Option<i32>, u32)>,
) -> Option<(i64, i64)> {
    use chrono::TimeZone;
    if let Some((Some(year), month)) = target_period
        && (1..=12).contains(&month)
    {
        let start = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(year, month, 1, 0, 0, 0)
            .single()?
            .to_utc()
            .timestamp_millis();
        let (ny, nm) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
        let end = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(ny, nm, 1, 0, 0, 0)
            .single()?
            .to_utc()
            .timestamp_millis();
        return Some((start, end));
    }
    let years = extract_query_explicit_years(query);
    if years.len() == 1 {
        let y = years[0];
        let start = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(y, 1, 1, 0, 0, 0)
            .single()?
            .to_utc()
            .timestamp_millis();
        let end = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(y + 1, 1, 1, 0, 0, 0)
            .single()?
            .to_utc()
            .timestamp_millis();
        return Some((start, end));
    }
    None
}

/// Fail-closed post-spreading check for relational queries carrying explicit years
/// (e.g. `"2025年8月华东退费审批线由谁负责？"` vs wrong-year trap `"2021年华东退费审批线由谁负责？"`):
/// requires at least one retrieved node OR bi-temporal edge interval to match `q_years`.
fn subgraph_grounded_in_query_years(
    visited: &BTreeMap<String, usize>,
    node_map: &BTreeMap<String, ResolvedNode>,
    edges: &[StoredKbEdge],
    edge_meta: Option<&BTreeMap<String, BiTemporalEdgeMeta>>,
    q_years: &[i32],
    query_period_ms: Option<(i64, i64)>,
) -> bool {
    if q_years.is_empty() {
        return true;
    }
    for id in visited.keys() {
        if let Some(n) = node_map.get(id) {
            let ny = crate::folder_organizer::shanghai_ymd_hm(n.updated_ms).map(|(y, _, _, _, _)| y);
            let hit = q_years.iter().any(|&y| {
                let ys = y.to_string();
                ny == Some(y)
                    || n.title.contains(&ys)
                    || n.summary.contains(&ys)
                    || n.tags.iter().any(|t| t.contains(&ys))
                    || n.aliases.iter().any(|a| a.contains(&ys))
            });
            if hit {
                return true;
            }
        }
    }
    if let Some((p_start, p_end)) = query_period_ms
        && let Some(meta_map) = edge_meta
    {
        for e in edges {
            if !visited.contains_key(&e.from_id) || !visited.contains_key(&e.to_id) {
                continue;
            }
            if let Some(m) = meta_map.get(&e.id) {
                let has_vf = m.valid_from_ms.is_some_and(|vf| vf >= MIN_VALID_WORK_MS);
                let has_vu = m.valid_until_ms.is_some_and(|vu| vu >= MIN_VALID_WORK_MS);
                if (has_vf || has_vu)
                    && !m.valid_from_ms.is_some_and(|vf| vf >= MIN_VALID_WORK_MS && vf >= p_end)
                    && !m.valid_until_ms.is_some_and(|vu| vu >= MIN_VALID_WORK_MS && vu < p_start)
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Fail-closed privacy & bi-temporal feedback selector for Phase 6 Deep-Weave workstreams
/// (top 1–3) and active weave insights (top 1–4). Runs in <1ms over cached SQLite snapshots
/// with zero query-time LLM cost, and strictly excludes any item citing a denied or
/// out-of-allowlist source under `cross_modal_scope`.
#[allow(clippy::too_many_arguments)]
fn select_weave_context_feedback(
    kb: &KbStore,
    cache_key: Option<&KbCacheKey>,
    cross_modal_scope: Option<&cross_modal::CrossModalScope<'_>>,
    allow_visual_weave_refs: bool,
    merges: &BTreeMap<String, String>,
    visited: &BTreeMap<String, usize>,
    query: &str,
    ref_now_ms: i64,
    explicit_period: bool,
) -> (Vec<KbContextWorkstream>, Vec<KbContextInsight>) {
    let snap = list_weave_feedback_cached(kb, cache_key);
    let (all_ws, all_ins) = (&snap.0, &snap.1);
    if all_ws.is_empty() && all_ins.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let broad_strategic = is_broad_strategic_query(query);
    let strategic_intent = query_has_strategic_workstream_intent(query);
    let q_lc = query.trim().to_lowercase();
    let (q_dist_bg, q_dist_asc) = extract_distinctive_terms(&q_lc);
    let total_q_dist = q_dist_bg.len() + q_dist_asc.len();
    let visited_canon: BTreeSet<String> = visited
        .keys()
        .map(|id| KbStore::resolve_merge_target(merges, id))
        .collect();

    // Batch-load any KG nodes referenced by workstreams/insights when a privacy scope is active
    // so fail-closed source verification executes in a single SQLite round-trip.
    let (strict_allowlist, ref_nodes, ref_archived, ref_overrides) =
        if let Some(scope) = cross_modal_scope {
            let empty_tls = BTreeSet::new();
            let strict = scope
                .allow_bookmark
                .is_some_and(|f| !f(None, None, &empty_tls));
            let mut node_ref_ids: BTreeSet<String> = BTreeSet::new();
            let collect_node_id = |r: &str, out: &mut BTreeSet<String>| {
                let t = r.trim();
                if t.is_empty()
                    || t.starts_with("visual:")
                    || t.starts_with("screen:")
                    || t.starts_with("timeline:")
                    || t.starts_with("event:")
                    || t.starts_with("source:")
                    || crate::kb_retrieval_bridge::parse_source_ref_key(t).is_some()
                    || uuid::Uuid::parse_str(t).is_ok()
                {
                    return;
                }
                let nid = t.strip_prefix("node:").unwrap_or(t);
                if !nid.is_empty() {
                    out.insert(KbStore::resolve_merge_target(merges, nid));
                }
            };
            for ws in all_ws {
                for r in &ws.evidence_refs {
                    collect_node_id(r, &mut node_ref_ids);
                }
                for nid in ws.member_node_ids.iter().chain(ws.key_people_ids.iter()) {
                    collect_node_id(nid, &mut node_ref_ids);
                }
            }
            for ins in all_ins {
                for r in &ins.evidence_refs {
                    collect_node_id(r, &mut node_ref_ids);
                }
                for nid in &ins.related_node_ids {
                    collect_node_id(nid, &mut node_ref_ids);
                }
            }
            if node_ref_ids.is_empty() {
                (strict, BTreeMap::new(), BTreeSet::new(), BTreeMap::new())
            } else {
                let ids: Vec<String> = node_ref_ids.into_iter().collect();
                let nodes_map: BTreeMap<String, StoredKbNode> = kb
                    .get_nodes_by_ids(&ids)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|n| (n.id.clone(), n))
                    .collect();
                let arch = kb.list_archived_node_ids(&ids).unwrap_or_default();
                let ov = kb.get_overrides_by_ids(&ids).unwrap_or_default();
                (strict, nodes_map, arch, ov)
            }
        } else {
            (false, BTreeMap::new(), BTreeSet::new(), BTreeMap::new())
        };

    let empty_tls = BTreeSet::new();
    // Returns `(is_recognized_atomic_ref, permitted)`.
    let check_atomic_ref = |raw: &str, scope: &cross_modal::CrossModalScope<'_>| -> (bool, bool) {
        let r = raw.trim();
        if r.is_empty() {
            return (false, true);
        }
        if r.starts_with("visual:") || r.starts_with("screen:") {
            return (true, allow_visual_weave_refs && scope.allow_screen_visuals);
        }
        if let Some(tid) = r.strip_prefix("timeline:").or_else(|| r.strip_prefix("event:")) {
            let ok = scope.allow_bookmark.is_none_or(|f| f(None, Some(tid), &empty_tls));
            return (true, ok);
        }
        if let Some(sid) = r.strip_prefix("source:") {
            let ok = scope.allow_bookmark.is_none_or(|f| f(Some(sid), None, &empty_tls));
            return (true, ok);
        }
        if crate::kb_retrieval_bridge::parse_source_ref_key(r).is_some() {
            let ok = scope.allow_bookmark.is_none_or(|f| f(Some(r), None, &empty_tls));
            return (true, ok);
        }
        if uuid::Uuid::parse_str(r).is_ok() {
            let ok = scope.allow_bookmark.is_none_or(|f| f(None, Some(r), &empty_tls));
            return (true, ok);
        }
        (false, false)
    };

    // Returns `true` iff every evidence ref and backing node source is permitted under `scope`.
    let item_permitted = |evidence_refs: &[String], linked_nodes: &[String]| -> bool {
        let Some(scope) = cross_modal_scope else {
            return true;
        };
        let mut verified_source_count = 0usize;
        for raw in evidence_refs {
            let r = raw.trim();
            if r.is_empty() {
                continue;
            }
            let (is_atomic, atomic_ok) = check_atomic_ref(r, scope);
            if is_atomic {
                if !atomic_ok {
                    return false;
                }
                verified_source_count += 1;
                continue;
            }
            // Treat as KG node reference: fail closed if deleted/archived/missing or any
            // backing `evidence_ids` source is denied.
            let nid = KbStore::resolve_merge_target(merges, r.strip_prefix("node:").unwrap_or(r));
            if ref_archived.contains(&nid) || ref_overrides.get(&nid).is_some_and(|o| o.deleted) {
                return false;
            }
            let Some(node) = ref_nodes.get(&nid) else {
                return false;
            };
            if node.deleted {
                return false;
            }
            if node.evidence_ids.is_empty() {
                if strict_allowlist {
                    return false;
                }
            } else {
                for eid in &node.evidence_ids {
                    let (eid_atomic, eid_ok) = check_atomic_ref(eid, scope);
                    if eid_atomic {
                        if !eid_ok {
                            return false;
                        }
                        verified_source_count += 1;
                    }
                }
            }
        }
        for raw_nid in linked_nodes {
            let trimmed = raw_nid.trim();
            let stripped = trimmed.strip_prefix("node:").unwrap_or(trimmed);
            let nid = KbStore::resolve_merge_target(merges, stripped);
            if let Some(node) = ref_nodes.get(&nid) {
                if node.deleted
                    || ref_archived.contains(&nid)
                    || ref_overrides.get(&nid).is_some_and(|o| o.deleted)
                {
                    continue;
                }
                for eid in &node.evidence_ids {
                    let (eid_atomic, eid_ok) = check_atomic_ref(eid, scope);
                    if eid_atomic {
                        if !eid_ok {
                            return false;
                        }
                        verified_source_count += 1;
                    }
                }
            }
        }
        if strict_allowlist && verified_source_count == 0 {
            return false;
        }
        true
    };

    let lexical_match_score = |title: &str, body: &str| -> f64 {
        let t_lc = title.trim().to_lowercase();
        if t_lc.chars().count() >= 2 && contains_exact_phrase(&q_lc, &t_lc) {
            return 2.5;
        }
        if total_q_dist == 0 {
            return 0.0;
        }
        let b_lc = body.chars().take(480).collect::<String>().to_lowercase();
        let mut hits = 0usize;
        for bg in &q_dist_bg {
            if t_lc.contains(bg.as_str()) || b_lc.contains(bg.as_str()) {
                hits += 1;
            }
        }
        for w in &q_dist_asc {
            if contains_ascii_word(&t_lc, w) || contains_ascii_word(&b_lc, w) {
                hits += 1;
            }
        }
        let cov = hits as f64 / total_q_dist as f64;
        if hits >= 2 && cov >= 0.5 {
            1.0 + cov
        } else {
            0.0
        }
    };

    let health_urgency = |status: &str| -> f64 {
        match status.trim().to_ascii_lowercase().as_str() {
            "at_risk" | "blocked" => 1.2,
            "stalled" | "delayed" => 0.9,
            "active" | "on_track" => 0.4,
            _ => 0.1,
        }
    };
    let severity_weight = |sev: &str| -> f64 {
        match sev.trim().to_ascii_lowercase().as_str() {
            "high" | "critical" => 1.2,
            "medium" | "warning" => 0.75,
            _ => 0.35,
        }
    };

    // 1. Score & select top 1–3 overlapping or strategically relevant workstreams.
    let mut scored_ws: Vec<(f64, &StoredWorkstream)> = Vec::new();
    for ws in all_ws {
        if ws.archived {
            continue;
        }
        if !explicit_period
            && ref_now_ms >= MIN_VALID_WORK_MS
            && ws
                .valid_until_ms
                .is_some_and(|u| u >= MIN_VALID_WORK_MS && u < ref_now_ms)
        {
            continue;
        }
        let linked_all: Vec<String> = ws
            .member_node_ids
            .iter()
            .chain(ws.key_people_ids.iter())
            .cloned()
            .collect();
        if !item_permitted(&ws.evidence_refs, &linked_all) {
            continue;
        }
        let overlap = linked_all
            .iter()
            .filter(|id| {
                let raw = id.trim();
                let stripped = raw.strip_prefix("node:").unwrap_or(raw);
                visited_canon.contains(&KbStore::resolve_merge_target(merges, stripped))
            })
            .count();
        let lex = lexical_match_score(&ws.title, &format!("{} {}", ws.current_state, ws.summary_md));
        if overlap == 0 && lex <= 0.0 && !broad_strategic {
            continue;
        }
        let mut sc = (overlap as f64) * 1.35 + lex;
        if strategic_intent {
            sc += health_urgency(&ws.health_status);
        }
        if ws.user_pinned {
            sc += 0.25;
        }
        if ws.last_activity_ms >= MIN_VALID_WORK_MS && ref_now_ms >= MIN_VALID_WORK_MS {
            let age_days = (ref_now_ms.saturating_sub(ws.last_activity_ms) as f64) / 86_400_000.0;
            sc += 0.20 * (-age_days / 60.0).exp();
        }
        scored_ws.push((sc, ws));
    }
    scored_ws.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.last_activity_ms.cmp(&a.1.last_activity_ms))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
    let out_workstreams: Vec<KbContextWorkstream> = scored_ws
        .into_iter()
        .take(3)
        .map(|(_, ws)| KbContextWorkstream {
            id: ws.id.clone(),
            title: ws.title.clone(),
            workstream_kind: ws.workstream_kind.clone(),
            cadence: ws.cadence.clone(),
            health_status: ws.health_status.clone(),
            current_state: ws.current_state.chars().take(160).collect(),
            summary: ws.summary_md.chars().take(320).collect(),
            member_node_ids: ws.member_node_ids.iter().take(12).cloned().collect(),
            last_activity_date: format_work_date(ws.last_activity_ms),
        })
        .collect();
    let selected_ws_ids: BTreeSet<&str> = out_workstreams.iter().map(|w| w.id.as_str()).collect();

    // 2. Score & select top 1–4 policy-filtered `status == "active"` weave insights.
    let mut scored_ins: Vec<(f64, &StoredWeaveInsight)> = Vec::new();
    for ins in all_ins {
        if ins.status != "active" {
            continue;
        }
        if !explicit_period
            && ref_now_ms >= MIN_VALID_WORK_MS
            && ins
                .valid_until_ms
                .is_some_and(|u| u >= MIN_VALID_WORK_MS && u < ref_now_ms)
        {
            continue;
        }
        if !item_permitted(&ins.evidence_refs, &ins.related_node_ids) {
            continue;
        }
        let node_overlap = ins
            .related_node_ids
            .iter()
            .filter(|id| {
                let raw = id.trim();
                let stripped = raw.strip_prefix("node:").unwrap_or(raw);
                visited_canon.contains(&KbStore::resolve_merge_target(merges, stripped))
            })
            .count();
        let ws_overlap = ins
            .workstream_ids
            .iter()
            .filter(|wid| selected_ws_ids.contains(wid.as_str()))
            .count();
        let lex = lexical_match_score(
            &ins.title,
            &format!("{} {}", ins.summary, ins.action_suggestion),
        );
        if node_overlap == 0 && ws_overlap == 0 && lex <= 0.0 && !broad_strategic {
            continue;
        }
        let kind_lc = ins.kind.trim().to_ascii_lowercase();
        let is_bottleneck_kind = kind_lc.contains("bottleneck")
            || kind_lc.contains("blocker")
            || matches!(kind_lc.as_str(), "risk" | "stalled");
        let is_drift_or_commit_kind = kind_lc.contains("orphan")
            || kind_lc.contains("commitment")
            || kind_lc.contains("drift");
        let kind_bonus = if (q_lc.contains("隐性依赖") || q_lc.contains("潜在依赖") || q_lc.contains("hidden dependenc"))
            && kind_lc.contains("depend")
        {
            0.9
        } else if (q_lc.contains("卡点") || q_lc.contains("阻塞") || q_lc.contains("瓶颈") || q_lc.contains("blocker") || q_lc.contains("bottleneck"))
            && is_bottleneck_kind
        {
            0.9
        } else if (q_lc.contains("承诺") || q_lc.contains("搁置") || q_lc.contains("滞后") || q_lc.contains("待跟进") || q_lc.contains("停滞") || q_lc.contains("drift") || q_lc.contains("commitment"))
            && is_drift_or_commit_kind
        {
            0.9
        } else if (q_lc.contains("优先") || q_lc.contains("下一步") || q_lc.contains("priorit"))
            && (kind_lc.contains("priorit") || is_bottleneck_kind)
        {
            0.8
        } else if (q_lc.contains("冲突") || q_lc.contains("矛盾") || q_lc.contains("contradict"))
            && (kind_lc.contains("contradict") || kind_lc.contains("drift"))
        {
            0.9
        } else {
            0.0
        };
        let sc = (node_overlap as f64) * 1.25
            + (ws_overlap as f64) * 0.90
            + lex
            + severity_weight(&ins.severity)
            + ins.confidence.clamp(0.0, 1.0) * 0.35
            + kind_bonus;
        scored_ins.push((sc, ins));
    }
    scored_ins.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.updated_ms.cmp(&a.1.updated_ms))
            .then_with(|| a.1.id.cmp(&b.1.id))
    });
    let out_insights: Vec<KbContextInsight> = scored_ins
        .into_iter()
        .take(4)
        .map(|(_, ins)| KbContextInsight {
            id: ins.id.clone(),
            kind: ins.kind.clone(),
            severity: ins.severity.clone(),
            confidence: ins.confidence,
            title: ins.title.clone(),
            summary: ins.summary.chars().take(280).collect(),
            action_suggestion: ins.action_suggestion.chars().take(180).collect(),
            workstream_ids: ins.workstream_ids.clone(),
            related_node_ids: ins.related_node_ids.iter().take(10).cloned().collect(),
            evidence_refs: ins.evidence_refs.iter().take(8).cloned().collect(),
        })
        .collect();

    (out_workstreams, out_insights)
}

fn sync_neural_vectors_cached(
    kb: &KbStore,
    emb: &dyn KbTextEmbedder,
    key_opt: Option<&KbCacheKey>,
) {
    static NEURAL_CACHE: OnceLock<Mutex<Vec<(String, KbCacheKey)>>> = OnceLock::new();
    let cache = NEURAL_CACHE.get_or_init(|| Mutex::new(Vec::with_capacity(16)));
    let model = emb.model_id().to_owned();
    if let Some(key) = key_opt {
        if let Ok(guard) = cache.lock()
            && guard.iter().any(|(m, k)| m == &model && k == key)
        {
            return;
        }
        if let Ok(0) = kb.sync_neural_vectors(emb, 96)
            && let Some(post_key) = kb_cache_key(kb)
            && let Ok(mut guard) = cache.lock()
        {
            if !guard.iter().any(|(m, k)| m == &model && k == &post_key) {
                if guard.len() >= 16 {
                    guard.remove(0);
                }
                guard.push((model, post_key));
            }
        }
    } else {
        let _ = kb.sync_neural_vectors(emb, 96);
    }
}

struct PhoneticTitleEntry {
    id: String,
    runs: Vec<(Vec<char>, Vec<&'static str>)>,
}

struct PrecomputedPhoneticIndex {
    entries: Vec<PhoneticTitleEntry>,
    /// Lossless 26-bucket index by first ASCII letter of each title/alias run's leading syllable.
    buckets: [Vec<usize>; 26],
}

fn precomputed_phonetic_index_cached(
    kb: &KbStore,
    key_opt: Option<&KbCacheKey>,
) -> Arc<PrecomputedPhoneticIndex> {
    static PHONETIC_CACHE: OnceLock<Mutex<Vec<(KbCacheKey, Arc<PrecomputedPhoneticIndex>)>>> =
        OnceLock::new();
    let cache = PHONETIC_CACHE.get_or_init(|| Mutex::new(Vec::with_capacity(8)));
    if let Some(key) = key_opt
        && let Ok(guard) = cache.lock()
        && let Some((_, idx)) = guard.iter().find(|(k, _)| k == key)
    {
        return Arc::clone(idx);
    }
    let raw_rows: Vec<(String, String, Vec<String>)> = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT id, title, aliases_json FROM kbg_nodes
                 WHERE deleted=0
                 ORDER BY CASE WHEN kind IN ('person','project','decision') THEN 0 ELSE 1 END, updated_ms DESC
                 LIMIT 1024",
                [],
                |r| {
                    let aliases: Vec<String> = r
                        .get::<_, String>(2)
                        .ok()
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_default();
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, aliases))
                },
            )
        })
        .unwrap_or_default();
    let mut entries: Vec<PhoneticTitleEntry> = Vec::with_capacity(raw_rows.len());
    let mut buckets: [Vec<usize>; 26] = std::array::from_fn(|_| Vec::new());
    for (id, title, aliases) in raw_rows {
        let has_paren = title.contains('(') || title.contains('（') || title.contains('即');
        let bilingual = if has_paren {
            dedup_resolver::extract_bilingual_aliases(&title, &aliases)
        } else {
            Vec::new()
        };
        let alias_slice: &[String] = if has_paren { &bilingual } else { &aliases };
        let mut runs: Vec<(Vec<char>, Vec<&'static str>)> = Vec::new();
        let mut entry_buckets = [false; 26];
        for cand in std::iter::once(title.as_str()).chain(alias_slice.iter().map(String::as_str)) {
            if cand.chars().filter(|&c| crate::kb_index::is_han(c)).take(3).count() < 3 {
                continue;
            }
            for (chars, pys) in han_pinyin_runs(cand) {
                if pys.len() >= 3 {
                    if let Some(b) = phonetic_syllable_bucket(pys[0]) {
                        entry_buckets[b] = true;
                    }
                    runs.push((chars, pys));
                }
            }
        }
        if !runs.is_empty() {
            let e_idx = entries.len();
            entries.push(PhoneticTitleEntry { id, runs });
            for (b, &present) in entry_buckets.iter().enumerate() {
                if present {
                    buckets[b].push(e_idx);
                }
            }
        }
    }
    let idx = Arc::new(PrecomputedPhoneticIndex { entries, buckets });
    if let Some(key) = key_opt
        && let Ok(mut guard) = cache.lock()
    {
        if guard.len() >= 8 {
            guard.remove(0);
        }
        guard.push((key.clone(), Arc::clone(&idx)));
    }
    idx
}

/// Collects known active person names from the retrieved subgraph AND, when the query asks about
/// open commitments for a specific named person (`"张伟答应了哪些还没完成的事"`), returns that
/// person's canonical name + bilingual aliases for precision commitment filtering.
fn collect_known_and_target_people(
    visited: &BTreeMap<String, usize>,
    node_map: &BTreeMap<String, ResolvedNode>,
    query: &str,
) -> (Vec<String>, Option<Vec<String>>) {
    let mut known: Vec<String> = Vec::new();
    let mut target: Option<Vec<String>> = None;
    let is_commit_q = intel::query_has_commitment_intent(query);
    let q_lc = query.trim().to_lowercase();
    let q_py_runs = if is_commit_q
        && query.chars().filter(|&c| crate::kb_index::is_han(c)).take(3).count() >= 3
    {
        han_pinyin_runs_for_query(query)
    } else {
        Vec::new()
    };

    for id in visited.keys() {
        let Some(n) = node_map.get(id) else {
            continue;
        };
        if n.kind != "person" {
            continue;
        }
        let aliases = dedup_resolver::extract_bilingual_aliases(&n.title, &n.aliases);
        for al in &aliases {
            if al.chars().count() >= 2 && !known.iter().any(|k| k.eq_ignore_ascii_case(al)) {
                known.push(al.clone());
            }
        }
        if is_commit_q && target.is_none() {
            let exact_match = aliases.iter().any(|al| {
                let al_lc = al.trim().to_lowercase();
                al_lc.chars().count() >= 2 && contains_exact_phrase(&q_lc, &al_lc)
            });
            let phonetic_match = !exact_match
                && !q_py_runs.is_empty()
                && phonetic_title_match_score_with_runs(&q_py_runs, &n.title, &aliases) >= 0.68;
            if exact_match || phonetic_match {
                let mut t_list = Vec::new();
                for al in aliases {
                    if al.chars().count() >= 2
                        && !t_list.iter().any(|x: &String| x.eq_ignore_ascii_case(&al))
                    {
                        t_list.push(al);
                    }
                }
                if !t_list.is_empty() {
                    target = Some(t_list);
                }
            }
        }
    }
    (known, target)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn query_kb_context_scoped(
    kb: &KbStore,
    perception: Option<&PerceptionStore>,
    cross_modal_scope: Option<&cross_modal::CrossModalScope<'_>>,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
    embedder: Option<&dyn KbTextEmbedder>,
) -> Option<KbContextSubgraph> {
    let allow_visual_weave_refs = cross_modal_scope.is_none_or(|s| s.allow_screen_visuals);
    query_kb_context_scoped_with_visual_weave(
        kb,
        perception,
        cross_modal_scope,
        allow_visual_weave_refs,
        query,
        max_hops,
        max_nodes,
        max_edges,
        embedder,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn query_kb_context_scoped_with_visual_weave(
    kb: &KbStore,
    perception: Option<&PerceptionStore>,
    cross_modal_scope: Option<&cross_modal::CrossModalScope<'_>>,
    allow_visual_weave_refs: bool,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
    embedder: Option<&dyn KbTextEmbedder>,
) -> Option<KbContextSubgraph> {
    if !kb.is_readable() || query.trim().is_empty() || max_nodes == 0 {
        return None;
    }
    let mut cache_key = kb_cache_key(kb);
    ensure_index_synced_cached(kb, cache_key.as_ref());
    if let Some(ref k) = cache_key
        && (kb.storage_memory_seq() != k.1 || kb.mutation_generation() != k.2)
    {
        cache_key = kb_cache_key(kb);
    }
    let merges = list_merges_cached(kb, cache_key.as_ref());
    let ref_now_ms = now_ms();
    let recency_intent = query_has_recency_intent(query);
    let broad_recency = recency_intent && is_broad_recency_work_query(query);
    let target_period = (!recency_intent)
        .then(|| extract_query_target_period(query))
        .flatten();
    let fts_clean_q = strip_asr_spoken_fillers(query);
    let fts_source = if fts_clean_q.trim().chars().count() >= 2 {
        fts_clean_q.as_str()
    } else {
        query
    };
    let fts_expr = build_query_fts_expr(fts_source);
    let fts_hits = if fts_expr.is_empty() {
        vec![]
    } else {
        kb.search_fts_candidates(&fts_expr, 48).unwrap_or_default()
    };
    let comparative_facets = if !broad_recency && target_period.is_none() {
        decompose_comparative_query(query)
    } else {
        Vec::new()
    };
    let mut neural_scores: BTreeMap<String, f32> = BTreeMap::new();
    if let Some(emb) = embedder {
        sync_neural_vectors_cached(kb, emb, cache_key.as_ref());
        if let Ok(mut q_vec) = emb.embed_query(query)
            && !q_vec.is_empty()
        {
            l2_normalize_vec(&mut q_vec);
            if let Ok(all_vecs) = kb.list_neural_vectors_for_model(emb.model_id(), 8192) {
                let mut scored: Vec<(String, f32)> = all_vecs
                    .into_iter()
                    .filter_map(|(id, v)| {
                        let c = cosine_similarity(&q_vec, &v);
                        (c >= 0.45).then_some((id, c))
                    })
                    .collect();
                scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                for (id, c) in scored.into_iter().take(48) {
                    let canon = KbStore::resolve_merge_target(&merges, &id);
                    neural_scores
                        .entry(canon)
                        .and_modify(|old| *old = old.max(c))
                        .or_insert(c);
                }
            }
        }
    }
    let mut fts_ranks: BTreeMap<String, usize> = BTreeMap::new();
    let mut cand_set: BTreeSet<String> = BTreeSet::new();
    for (i, (id, _)) in fts_hits.into_iter().enumerate() {
        let canon = KbStore::resolve_merge_target(&merges, &id);
        fts_ranks
            .entry(canon.clone())
            .and_modify(|old| *old = (*old).min(i))
            .or_insert(i);
        cand_set.insert(canon);
    }
    let mut facet_cand_ids: Vec<BTreeSet<String>> = Vec::with_capacity(comparative_facets.len());
    for facet in &comparative_facets {
        let mut f_set = BTreeSet::new();
        let f_expr = build_query_fts_expr(facet);
        if !f_expr.is_empty() {
            for (i, (id, _)) in kb
                .search_fts_candidates(&f_expr, 24)
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                let canon = KbStore::resolve_merge_target(&merges, &id);
                fts_ranks
                    .entry(canon.clone())
                    .and_modify(|old| *old = (*old).min(i))
                    .or_insert(i);
                cand_set.insert(canon.clone());
                f_set.insert(canon);
            }
        }
        facet_cand_ids.push(f_set);
    }
    cand_set.extend(neural_scores.keys().cloned());

    if broad_recency {
        let since_ms = ref_now_ms.saturating_sub(RECENT_WINDOW_MS).max(MIN_VALID_WORK_MS);
        let recent_ids = kb.list_recent_active_node_ids(since_ms, 64).unwrap_or_default();
        if !recent_ids.is_empty() {
            cand_set.extend(
                recent_ids
                    .into_iter()
                    .map(|id| KbStore::resolve_merge_target(&merges, &id)),
            );
        } else {
            cand_set.extend(
                kb.list_dated_active_node_ids(16)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|id| KbStore::resolve_merge_target(&merges, &id)),
            );
        }
    } else if let Some((year_opt, month)) = target_period {
        cand_set.extend(
            kb.list_active_node_ids_by_period(year_opt, month, 48)
                .unwrap_or_default()
                .into_iter()
                .map(|id| KbStore::resolve_merge_target(&merges, &id)),
        );
    }

    let mut overrides: BTreeMap<String, StoredNodeOverride> = BTreeMap::new();
    let mut node_map: BTreeMap<String, ResolvedNode> = BTreeMap::new();
    let mut cached_vectors: BTreeMap<String, Vec<f32>> = BTreeMap::new();
    let mut ranked: Vec<(String, f64)> = Vec::new();
    let mut exclude_historical_in_bfs = recency_intent;

    if !cand_set.is_empty() {
        let cand_ids: Vec<String> = cand_set.into_iter().collect();
        let nodes = kb.get_nodes_by_ids(&cand_ids).unwrap_or_default();
        overrides = kb.get_overrides_by_ids(&cand_ids).unwrap_or_default();
        let archived = kb.list_archived_node_ids(&cand_ids).unwrap_or_default();
        cached_vectors = kb.get_node_vectors_by_ids(&cand_ids).unwrap_or_default();
        for n in &nodes {
            if archived.contains(&n.id) || KbStore::resolve_merge_target(&merges, &n.id) != n.id {
                continue;
            }
            if let Some(res) = resolve_node(n, overrides.get(&n.id)) {
                node_map.insert(res.id.clone(), res);
            }
        }
        for id in &cand_ids {
            if node_map.contains_key(id)
                || archived.contains(id)
                || KbStore::resolve_merge_target(&merges, id) != *id
            {
                continue;
            }
            if let Some(ov) = overrides.get(id)
                && let Some(res) = resolve_entity_override_node(kb, id, ov)
            {
                node_map.insert(res.id.clone(), res);
            }
        }
        let neural_ref = (!neural_scores.is_empty()).then_some(&neural_scores);
        let base_ranked =
            eval_candidates(&node_map, query, Some(&fts_ranks), Some(&cached_vectors), neural_ref);
        let (mut r, excl) = apply_temporal_ranking(&node_map, query, base_ranked, ref_now_ms);
        // Balanced Multi-Facet RRF Fusion for comparative / dual-entity bridge queries:
        // guarantees the top-1 grounded winner of EACH distinct entity facet survives truncation
        // into the top seed slots instead of being starved by a single verbose counterpart.
        if comparative_facets.len() >= 2 {
            let mut facet_winners: Vec<(String, f64)> = Vec::new();
            let mut seen_winners: BTreeSet<String> = BTreeSet::new();
            let top_overall: Vec<String> = r.iter().take(12).map(|(id, _)| id.clone()).collect();
            for (f_idx, facet) in comparative_facets.iter().enumerate() {
                // Scope each facet evaluation to its own FTS hits + top-12 overall hits (~20 nodes
                // instead of re-scoring all 100+ nodes per facet!).
                let mut sub_map: BTreeMap<String, ResolvedNode> = BTreeMap::new();
                if let Some(f_ids) = facet_cand_ids.get(f_idx) {
                    for id in f_ids {
                        if let Some(n) = node_map.get(id) {
                            sub_map.insert(id.clone(), n.clone());
                        }
                    }
                }
                for id in &top_overall {
                    if !sub_map.contains_key(id)
                        && let Some(n) = node_map.get(id)
                    {
                        sub_map.insert(id.clone(), n.clone());
                    }
                }
                let map_ref = if sub_map.is_empty() { &node_map } else { &sub_map };
                let f_base = eval_candidates(
                    map_ref,
                    facet,
                    Some(&fts_ranks),
                    Some(&cached_vectors),
                    neural_ref,
                );
                let (f_ranked, _) = apply_temporal_ranking(map_ref, facet, f_base, ref_now_ms);
                if let Some((wid, wsc)) = f_ranked.into_iter().find(|(id, _)| {
                    !seen_winners.contains(id)
                        && (!excl
                            || node_map
                                .get(id)
                                .is_none_or(|n| !node_is_historical(&n.tags, n.updated_ms, ref_now_ms)))
                }) {
                    seen_winners.insert(wid.clone());
                    facet_winners.push((wid, wsc));
                }
            }
            if facet_winners.len() >= 2 {
                let anchor_top = r.first().map(|(_, sc)| *sc).unwrap_or(0.05).max(0.05);
                let mut by_id: BTreeMap<String, f64> = r.into_iter().collect();
                for (f_idx, (wid, wsc)) in facet_winners.into_iter().enumerate() {
                    let balanced_floor =
                        (anchor_top - 0.0004 * (f_idx as f64)).max(wsc).max(0.02);
                    by_id
                        .entry(wid)
                        .and_modify(|sc| *sc = sc.max(balanced_floor))
                        .or_insert(balanced_floor);
                }
                let mut merged: Vec<(String, f64)> = by_id.into_iter().collect();
                merged.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                r = merged;
            }
        }
        ranked = r;
        exclude_historical_in_bfs = excl;
    }

    // Corroborated phonetic & Mandarin fuzzy-pinyin ASR rescue: runs when FTS5 + neural returned
    // 0 hits OR when top-3 hits lack a direct entity/distinctive-head match (e.g. noisy spoken
    // `"林资微负责的预算"` or `"新桥迁移工程停机窗口"` where generic `"预算"` hit a distractor).
    // Reads ONLY `(id, title, aliases_json)` to stay sub-millisecond!
    let needs_phonetic_rescue = !broad_recency
        && target_period.is_none()
        && (ranked.is_empty()
            || !top_candidates_have_direct_entity_hit(&ranked, &node_map, &neural_scores, query))
        && query.chars().filter(|&c| crate::kb_index::is_han(c)).count() >= 3;
    if needs_phonetic_rescue {
        let ph_index = precomputed_phonetic_index_cached(kb, cache_key.as_ref());
        let q_py_runs = han_pinyin_runs_for_query(query);
        let mut q_buckets = [false; 26];
        for (_, qpy) in &q_py_runs {
            if qpy.len() >= 3 {
                for &py in &qpy[..qpy.len().saturating_sub(2)] {
                    if let Some(b) = phonetic_syllable_bucket(py) {
                        q_buckets[b] = true;
                    }
                }
            }
        }
        let mut checked_entries = vec![false; ph_index.entries.len()];
        let mut ph_ids: Vec<String> = Vec::new();
        for (b, &active) in q_buckets.iter().enumerate() {
            if !active {
                continue;
            }
            for &e_idx in &ph_index.buckets[b] {
                if checked_entries[e_idx] {
                    continue;
                }
                checked_entries[e_idx] = true;
                let entry = &ph_index.entries[e_idx];
                if phonetic_score_precomputed_runs(&q_py_runs, &entry.runs) >= 0.68 {
                    let canon = KbStore::resolve_merge_target(&merges, &entry.id);
                    if !node_map.contains_key(&canon) && !ph_ids.contains(&canon) {
                        ph_ids.push(canon);
                    }
                }
            }
        }
        if !ph_ids.is_empty() {
            let ph_nodes = kb.get_nodes_by_ids(&ph_ids).unwrap_or_default();
            let ph_ov = kb.get_overrides_by_ids(&ph_ids).unwrap_or_default();
            let ph_arch = kb.list_archived_node_ids(&ph_ids).unwrap_or_default();
            let ph_vecs = kb.get_node_vectors_by_ids(&ph_ids).unwrap_or_default();
            for n in &ph_nodes {
                if !ph_arch.contains(&n.id)
                    && KbStore::resolve_merge_target(&merges, &n.id) == n.id
                    && let Some(res) = resolve_node(n, ph_ov.get(&n.id))
                {
                    node_map.insert(res.id.clone(), res);
                }
            }
            overrides.extend(ph_ov);
            cached_vectors.extend(ph_vecs);
            let neural_ref = (!neural_scores.is_empty()).then_some(&neural_scores);
            let base_ranked = eval_candidates(
                &node_map,
                query,
                Some(&fts_ranks),
                Some(&cached_vectors),
                neural_ref,
            );
            let (r, excl) = apply_temporal_ranking(&node_map, query, base_ranked, ref_now_ms);
            ranked = r;
            exclude_historical_in_bfs = excl;
        }
    }

    // Even when KG nodes have 0 hits, check strictly-grounded cross-modal evidence (voice + screen OCR)
    // so standalone multimodal episodes still answer cleanly while unanswerable traps abstain (FP=0).
    if ranked.is_empty() {
        let cm = cross_modal::fuse_cross_modal_evidence_scoped(
            kb,
            perception,
            cross_modal_scope,
            query,
            &[],
            &merges,
            exclude_historical_in_bfs,
            target_period,
            ref_now_ms,
            6,
        );
        let empty_visited = BTreeMap::new();
        let (workstreams, weave_insights) = select_weave_context_feedback(
            kb,
            cache_key.as_ref(),
            cross_modal_scope,
            allow_visual_weave_refs,
            &merges,
            &empty_visited,
            query,
            ref_now_ms,
            target_period.is_some(),
        );
        if cm.items.is_empty() && workstreams.is_empty() && weave_insights.is_empty() {
            return None;
        }
        let intel_recs: Vec<intel::IntelEvidenceRecord> = cm
            .items
            .iter()
            .map(|c| {
                let (kind, body, tags, todo_status) = if let Some(m) = cm.raw_intel_meta.get(&c.id)
                {
                    (
                        m.kind.clone(),
                        m.full_body.clone(),
                        m.tags.clone(),
                        m.todo_status.clone(),
                    )
                } else {
                    (c.modality.clone(), c.excerpt.clone(), Vec::new(), None)
                };
                intel::IntelEvidenceRecord {
                    id: c.id.clone(),
                    kind,
                    modality: c.modality.clone(),
                    title: c.title.clone(),
                    body,
                    subject_hint: None,
                    group_key: None,
                    owner_hints: Vec::new(),
                    occurred_date: c.occurred_date.clone(),
                    timestamp_ms: c.occurred_ms.unwrap_or(0),
                    source_label: c.source_label.clone(),
                    tags,
                    todo_status,
                }
            })
            .collect();
        let (evolutions, _) = intel::detect_decision_evolutions(&intel_recs);
        let include_blockers = intel::query_has_blocker_or_weekly_intent(query);
        let open_commitments = intel::extract_open_commitments_scoped(
            &intel_recs,
            &[],
            &[],
            None,
            include_blockers,
            exclude_historical_in_bfs,
            ref_now_ms,
            6,
        );
        return Some(KbContextSubgraph {
            nodes: Vec::new(),
            edges: Vec::new(),
            cross_modal_evidence: cm.items,
            cross_modal_links: cm.links,
            decision_evolutions: evolutions,
            open_commitments,
            workstreams,
            weave_insights,
        });
    }

    let evolution_intent = intel::query_has_evolution_intent(query);
    if evolution_intent && !broad_recency {
        // Evolution / comparison queries ("之前和现在有哪些变化？") should retain historical
        // predecessor nodes in BFS & cross-modal fusion so decision transitions are visible.
        exclude_historical_in_bfs = false;
    }
    let superseded_map = resolve_supersession_boost(&node_map, query, &mut ranked);
    let mut seed_ids_vec = select_seed_ids(&ranked, max_nodes);
    // Retain same-subject sibling nodes (e.g. `<Project>初版选型`, `<Project>Q1预算决议`)
    // that share a top seed's canonical normalized subject so an exact-title bonus on the
    // parent project node never starves its decision/spec children out of the seed set.
    let seed_cap = (max_nodes / 2).max(3).min(max_nodes);
    if seed_ids_vec.len() < seed_cap
        && let Some((_, top_sc)) = ranked.first()
    {
        let top_sc = *top_sc;
        let seed_subjects: BTreeSet<String> = seed_ids_vec
            .iter()
            .filter_map(|id| node_map.get(id))
            .map(|n| intel::normalize_intel_subject(&n.title).to_lowercase())
            .filter(|s| s.chars().count() >= 2)
            .collect();
        if !seed_subjects.is_empty() {
            let sibling_floor = top_sc * 0.45;
            for (id, sc) in ranked.iter().skip(1) {
                if seed_ids_vec.len() >= seed_cap {
                    break;
                }
                if *sc < sibling_floor || seed_ids_vec.contains(id) {
                    continue;
                }
                if let Some(n) = node_map.get(id) {
                    let subj = intel::normalize_intel_subject(&n.title).to_lowercase();
                    if seed_subjects.contains(&subj)
                        && (!exclude_historical_in_bfs
                            || !node_is_historical(&n.tags, n.updated_ms, ref_now_ms))
                    {
                        seed_ids_vec.push(id.clone());
                    }
                }
            }
        }
    }
    // On explicit period/year relational queries (e.g. `"2026年1月银河风控引擎由谁负责？"`),
    // ensure an exact-title canonical entity hub (whose bi-temporal edges carry the historical
    // answer) is never starved out of seeds by a period-boosted child/archive document.
    let rel_seed_intent = spreading::detect_relational_query_intent(query);
    if seed_ids_vec.len() < seed_cap
        && (target_period.is_some() || !extract_query_explicit_years(query).is_empty())
        && (rel_seed_intent.bridge_intent || !rel_seed_intent.target_relations.is_empty())
    {
        let q_lc_seed = query.trim().to_lowercase();
        for (id, _) in &ranked {
            if seed_ids_vec.len() >= seed_cap {
                break;
            }
            if seed_ids_vec.contains(id) {
                continue;
            }
            if let Some(n) = node_map.get(id) {
                let t_lc = n.title.trim().to_lowercase();
                if t_lc.chars().count() >= 2 && contains_exact_phrase(&q_lc_seed, &t_lc) {
                    seed_ids_vec.push(id.clone());
                }
            }
        }
    }
    if evolution_intent && !superseded_map.is_empty() {
        // When the user explicitly asks about decision changes/evolution over time, retain
        // superseded predecessor nodes of selected seeds (newest predecessors first) so
        // multi-stage chains (v1 -> v2 -> v3) are never truncated below the seed score floor.
        let evo_cap = (max_nodes / 2).max(4).min(max_nodes);
        let mut preds: Vec<(i64, String)> = superseded_map
            .iter()
            .filter(|(old_id, new_id)| {
                seed_ids_vec.contains(new_id) && !seed_ids_vec.contains(old_id)
            })
            .filter_map(|(old_id, _)| {
                let n = node_map.get(old_id)?;
                Some((n.updated_ms, old_id.clone()))
            })
            .collect();
        preds.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, old_id) in preds {
            if seed_ids_vec.len() >= evo_cap {
                break;
            }
            seed_ids_vec.push(old_id);
        }
    }
    let seed_pairs: Vec<(String, f64)> = seed_ids_vec
        .iter()
        .filter_map(|id| {
            ranked
                .iter()
                .find(|(rid, _)| rid == id)
                .map(|(rid, sc)| (rid.clone(), *sc))
        })
        .collect();

    // Load 1-3 hop neighborhood topology into memory BEFORE running Typed Personalized PageRank
    // / Spreading Activation so dense hubs NEVER evict query-relevant or multi-seed bridge
    // neighbors due to arbitrary SQL row order! When relational/bridge intent is active (or caller
    // requests 3 hops), allow a strictly bounded high-conductance 3rd hop (`top-8` hop-2 frontier).
    let rel_intent = spreading::detect_relational_query_intent(query);
    let effective_hops = if max_hops >= 3
        || (!rel_intent.target_relations.is_empty() && max_hops >= 2)
        || (rel_intent.bridge_intent && max_hops >= 2)
    {
        3
    } else {
        max_hops.min(2)
    };
    let is_high_conductance_rel = |rel: &str| -> bool {
        matches!(
            rel.trim().to_ascii_lowercase().as_str(),
            "owner"
                | "depends_on"
                | "belongs_to"
                | "project"
                | "part_of"
                | "decision"
                | "supersedes"
                | "replaces"
                | "updates"
                | "assigned_to"
                | "lead"
        )
    };

    let mut all_hop_edges: Vec<StoredKbEdge> = Vec::new();
    let mut seen_edge_ids: BTreeSet<String> = BTreeSet::new();
    let mut frontier: Vec<String> = seed_ids_vec.clone();
    let mut expanded_frontier: BTreeSet<String> = seed_ids_vec.iter().cloned().collect();
    let mut external_edges: Vec<StoredKbEdge> = Vec::new();

    for depth in 0..effective_hops {
        if frontier.is_empty() {
            break;
        }
        let raw_hop_edges = kb.list_edges_for_nodes(&frontier).unwrap_or_default();
        let mut hop_edges = Vec::with_capacity(raw_hop_edges.len());
        for mut e in raw_hop_edges {
            if depth >= 2 && !is_high_conductance_rel(&e.relation) {
                continue;
            }
            e.from_id = KbStore::resolve_merge_target(&merges, &e.from_id);
            e.to_id = KbStore::resolve_merge_target(&merges, &e.to_id);
            if e.from_id != e.to_id {
                hop_edges.push(e);
            }
        }
        let mut hi_peer_ids = BTreeSet::new();
        let mut lo_peer_ids = BTreeSet::new();
        for e in &hop_edges {
            let hi = is_high_conductance_rel(&e.relation);
            for pid in [&e.from_id, &e.to_id] {
                if !expanded_frontier.contains(pid) {
                    if hi {
                        hi_peer_ids.insert(pid.clone());
                    } else {
                        lo_peer_ids.insert(pid.clone());
                    }
                }
            }
        }
        let fetch_cap = if depth >= 2 { 16 } else { 48 };
        let missing: Vec<String> = hi_peer_ids
            .iter()
            .chain(lo_peer_ids.iter().filter(|id| !hi_peer_ids.contains(*id)))
            .filter(|id| !node_map.contains_key(*id))
            .take(fetch_cap)
            .cloned()
            .collect();
        if !missing.is_empty() {
            let fetched = kb.get_nodes_by_ids(&missing).unwrap_or_default();
            let f_ov = kb.get_overrides_by_ids(&missing).unwrap_or_default();
            let f_arch = kb.list_archived_node_ids(&missing).unwrap_or_default();
            let f_vecs = kb.get_node_vectors_by_ids(&missing).unwrap_or_default();
            for n in &fetched {
                if !f_arch.contains(&n.id)
                    && KbStore::resolve_merge_target(&merges, &n.id) == n.id
                    && let Some(res) = resolve_node(n, f_ov.get(&n.id))
                {
                    node_map.insert(res.id.clone(), res);
                }
            }
            for id in &missing {
                if node_map.contains_key(id)
                    || f_arch.contains(id)
                    || KbStore::resolve_merge_target(&merges, id) != *id
                {
                    continue;
                }
                if let Some(ov) = f_ov.get(id)
                    && let Some(res) = resolve_entity_override_node(kb, id, ov)
                {
                    node_map.insert(res.id.clone(), res);
                }
            }
            overrides.extend(f_ov);
            cached_vectors.extend(f_vecs);
        }
        let mut next_frontier_hi = Vec::new();
        let mut next_frontier_lo = Vec::new();
        let next_cap = if depth == 1 && effective_hops >= 3 { 8 } else { 32 };
        for e in hop_edges {
            let from_known = node_map.contains_key(&e.from_id);
            let to_known = node_map.contains_key(&e.to_id);
            let hi = is_high_conductance_rel(&e.relation);
            if from_known && to_known {
                if seen_edge_ids.insert(e.id.clone()) {
                    all_hop_edges.push(e.clone());
                }
                for peer in [&e.from_id, &e.to_id] {
                    if expanded_frontier.insert(peer.clone()) {
                        let peer_hist = exclude_historical_in_bfs
                            && node_map
                                .get(peer)
                                .is_some_and(|pn| node_is_historical(&pn.tags, pn.updated_ms, ref_now_ms));
                        if !peer_hist {
                            if hi {
                                next_frontier_hi.push(peer.clone());
                            } else if depth == 0 {
                                next_frontier_lo.push(peer.clone());
                            }
                        }
                    }
                }
            } else if (from_known ^ to_known) && seen_edge_ids.insert(e.id.clone()) {
                external_edges.push(e);
            }
        }
        let mut next_frontier = next_frontier_hi;
        if next_frontier.len() < next_cap {
            next_frontier.extend(
                next_frontier_lo
                    .into_iter()
                    .take(next_cap.saturating_sub(next_frontier.len())),
            );
        }
        next_frontier.truncate(next_cap);
        frontier = next_frontier;
    }

    let sp_nodes: BTreeMap<String, spreading::SpreadingNodeView<'_>> = node_map
        .iter()
        .map(|(id, n)| {
            (
                id.clone(),
                spreading::SpreadingNodeView {
                    kind: &n.kind,
                    title: &n.title,
                    summary: &n.summary,
                    tags: &n.tags,
                    aliases: &n.aliases,
                    updated_ms: n.updated_ms,
                },
            )
        })
        .collect();
    let edge_temporal_meta = list_edge_temporal_meta_cached(kb, cache_key.as_ref());
    let edge_meta_opt = (!edge_temporal_meta.is_empty()).then_some(edge_temporal_meta.as_ref());
    let query_period_ms = query_point_in_time_window_ms(query, target_period);
    let sp_cfg = spreading::SpreadingConfig {
        exclude_historical: exclude_historical_in_bfs,
        ref_now_ms,
        explicit_period: target_period.is_some() || query_period_ms.is_some(),
        query_period_ms,
        ..Default::default()
    };
    let sp_out = spreading::compute_spreading_activation(
        &seed_pairs,
        &all_hop_edges,
        edge_meta_opt,
        &sp_nodes,
        Some(&cached_vectors),
        query,
        effective_hops,
        &sp_cfg,
    );
    if !broad_recency && !is_period_focused_query(query) {
        spreading::apply_graph_rrf_reinforcement(&mut ranked, &sp_out);
    }
    let rank_pos: BTreeMap<String, usize> =
        ranked.iter().enumerate().map(|(i, (id, _))| (id.clone(), i)).collect();

    let mut visited: BTreeMap<String, usize> = BTreeMap::new();
    let mut seed_set: BTreeSet<String> = BTreeSet::new();
    for id in seed_ids_vec {
        visited.insert(id.clone(), 0);
        seed_set.insert(id);
    }
    let allowed_ids: BTreeSet<String> = node_map
        .iter()
        .filter(|(_, n)| !exclude_historical_in_bfs || !node_is_historical(&n.tags, n.updated_ms, ref_now_ms))
        .map(|(id, _)| id.clone())
        .collect();
    let neighbor_budget = max_nodes.saturating_sub(visited.len());
    let picked_nbrs =
        spreading::select_prioritized_neighbors(&sp_out, &seed_set, &allowed_ids, neighbor_budget);
    let mut neighbor_order: BTreeMap<String, usize> = BTreeMap::new();
    for (idx, (nid, hop, _)) in picked_nbrs.into_iter().enumerate() {
        visited.insert(nid.clone(), hop);
        neighbor_order.insert(nid, idx);
    }

    let internal_edges: Vec<StoredKbEdge> = all_hop_edges
        .into_iter()
        .filter(|e| visited.contains_key(&e.from_id) && visited.contains_key(&e.to_id))
        .collect();
    let mut picked_edges = spreading::prioritize_edges(
        internal_edges,
        edge_meta_opt,
        &sp_out,
        ref_now_ms,
        sp_cfg.explicit_period,
        sp_cfg.query_period_ms,
        max_edges,
    );
    if picked_edges.len() < max_edges {
        let mut picked_eids: BTreeSet<String> = picked_edges.iter().map(|e| e.id.clone()).collect();
        for e in external_edges {
            if picked_edges.len() >= max_edges {
                break;
            }
            if (visited.contains_key(&e.from_id) || visited.contains_key(&e.to_id))
                && picked_eids.insert(e.id.clone())
            {
                picked_edges.push(e);
            }
        }
    }

    // Cross-Modal Evidence Fusion (documents + voice transcripts + screen OCR + audio bookmarks)
    let anchors: Vec<cross_modal::SubgraphAnchor<'_>> = visited
        .keys()
        .filter_map(|id| {
            let n = node_map.get(id)?;
            Some(cross_modal::SubgraphAnchor {
                id: &n.id,
                kind: &n.kind,
                title: &n.title,
                aliases: &n.aliases,
            })
        })
        .collect();
    let cm = cross_modal::fuse_cross_modal_evidence_scoped(
        kb,
        perception,
        cross_modal_scope,
        query,
        &anchors,
        &merges,
        exclude_historical_in_bfs,
        target_period,
        ref_now_ms,
        6,
    );

    // Post-fusion concrete-ASCII verification for cross-modal anchor queries:
    // If `eval_candidates` admitted an exact-title anchor node despite unmatched concrete ASCII
    // tokens (e.g. "IoU" / "MAPE" expected on a Screen OCR slide), verify that at least one
    // retrieved KG node OR cross-modal evidence item actually carries the queried ASCII token
    // (preventing cross-modal near-miss traps like "<Project>会议里的FPGA成本" from leaking FP!).
    if !broad_recency && query_has_cross_modal_cue(query) {
        let q_lc_chk = query.trim().to_lowercase();
        let (_, dist_asc_chk) = extract_distinctive_terms(&q_lc_chk);
        if !dist_asc_chk.is_empty() {
            let neural_strong = visited
                .keys()
                .any(|id| neural_scores.get(id).is_some_and(|&nc| nc >= 0.66));
            let kg_hits_asc = visited.keys().any(|id| {
                let Some(n) = node_map.get(id) else {
                    return false;
                };
                let title_lc = fast_lowercase(n.title.trim());
                if title_lc == q_lc_chk {
                    return true;
                }
                let sum_lc = fast_lowercase(&n.summary);
                let mut head_orig = n.title.clone();
                let mut head_lc = title_lc;
                for a in &n.aliases {
                    head_orig.push(' ');
                    head_orig.push_str(a);
                    head_lc.push(' ');
                    head_lc.push_str(&fast_lowercase(a));
                }
                dist_asc_chk.iter().any(|w| {
                    contains_ascii_word_or_camel(&head_orig, &head_lc, w)
                        || contains_ascii_word_or_camel(&n.summary, &sum_lc, w)
                })
            });
            let cm_hits_asc = cm.items.iter().any(|item| {
                let full_body = cm
                    .raw_intel_meta
                    .get(&item.id)
                    .map(|m| m.full_body.as_str())
                    .unwrap_or(item.excerpt.as_str());
                let t_lc = fast_lowercase(&item.title);
                let b_lc = fast_lowercase(full_body);
                dist_asc_chk.iter().any(|w| {
                    contains_ascii_word_or_camel(&item.title, &t_lc, w)
                        || contains_ascii_word_or_camel(full_body, &b_lc, w)
                })
            });
            if !neural_strong && !kg_hits_asc && !cm_hits_asc {
                return None;
            }
        }
    }

    // Decision-Evolution / Contradiction & Open Commitment Intelligence across nodes + cross-modal evidence
    let mut intel_records: Vec<intel::IntelEvidenceRecord> = visited
        .keys()
        .filter_map(|id| {
            let n = node_map.get(id)?;
            Some(intel::IntelEvidenceRecord {
                id: n.id.clone(),
                kind: n.kind.clone(),
                modality: "document".into(),
                title: n.title.clone(),
                body: n.summary.clone(),
                subject_hint: None,
                group_key: None,
                owner_hints: Vec::new(),
                occurred_date: format_work_date(n.updated_ms),
                timestamp_ms: n.updated_ms,
                source_label: if n.origin == "manual" { "手动图谱节点" } else { "图谱节点" }.into(),
                tags: n.tags.clone(),
                todo_status: None,
            })
        })
        .collect();
    let resolve_person_names = |pids: &[String]| -> Vec<String> {
        let mut names = Vec::new();
        for pid in pids {
            let canon = KbStore::resolve_merge_target(&merges, pid);
            if let Some(pn) = node_map.get(&canon)
                && pn.kind == "person"
            {
                let clean = pn
                    .title
                    .split(['(', '（'])
                    .next()
                    .unwrap_or(&pn.title)
                    .trim();
                if !clean.is_empty() && !names.iter().any(|x: &String| x.eq_ignore_ascii_case(clean))
                {
                    names.push(clean.to_owned());
                }
            }
        }
        names
    };
    // Prefer `project` > `decision` > `topic` over `person` when choosing canonical cross-modal
    // subject & group_key so Document + Screen OCR + Voice linked to the same project always
    // cross-check in the same evolution/contradiction bucket!
    let anchor_subject_priority = |kind: &str| -> u8 {
        match kind {
            "project" => 0,
            "decision" => 1,
            "topic" => 2,
            "task" | "todo" => 3,
            "person" => 4,
            _ => 5,
        }
    };
    // Reuse full raw bodies already loaded by `fuse_cross_modal_evidence` (zero duplicate SQLite
    // scans!) so commitment & evolution extraction sees full verbatim text.
    let mut seen_intel_ids: BTreeSet<String> = intel_records.iter().map(|r| r.id.clone()).collect();
    for item in &cm.items {
        let best_anchor = item
            .linked_node_ids
            .iter()
            .filter_map(|nid| node_map.get(nid))
            .min_by_key(|n| anchor_subject_priority(&n.kind));
        let subject_hint = best_anchor
            .filter(|n| n.kind != "person")
            .map(|n| n.title.clone());
        let group_key = subject_hint
            .as_deref()
            .map(|t| intel::normalize_intel_subject(t).to_lowercase())
            .filter(|s| s.chars().count() >= 2);
        let (kind, body, tags, todo_status, owner_hints) =
            if let Some(m) = cm.raw_intel_meta.get(&item.id) {
                (
                    m.kind.clone(),
                    m.full_body.clone(),
                    m.tags.clone(),
                    m.todo_status.clone(),
                    resolve_person_names(&m.person_ids),
                )
            } else {
                (
                    item.modality.clone(),
                    item.excerpt.clone(),
                    Vec::new(),
                    None,
                    Vec::new(),
                )
            };
        if seen_intel_ids.insert(item.id.clone()) {
            intel_records.push(intel::IntelEvidenceRecord {
                id: item.id.clone(),
                kind,
                modality: item.modality.clone(),
                title: item.title.clone(),
                body,
                subject_hint,
                group_key,
                owner_hints,
                occurred_date: item.occurred_date.clone(),
                timestamp_ms: item.occurred_ms.unwrap_or(0),
                source_label: item.source_label.clone(),
                tags,
                todo_status,
            });
        }
    }
    let extra_closure_records: Vec<intel::IntelEvidenceRecord> = cm
        .extra_closures
        .into_iter()
        .map(|c| {
            let owner_hints = resolve_person_names(&c.person_ids);
            intel::IntelEvidenceRecord {
                id: c.id,
                kind: "closure".into(),
                modality: "document".into(),
                title: c.title,
                body: c.body,
                subject_hint: None,
                group_key: None,
                owner_hints,
                occurred_date: c.occurred_date,
                timestamp_ms: c.occurred_ms,
                source_label: String::new(),
                tags: Vec::new(),
                todo_status: None,
            }
        })
        .collect();

    let (evolutions, evo_sup) = intel::detect_decision_evolutions(&intel_records);
    let mut final_sup = superseded_map;
    for (k, v) in evo_sup {
        final_sup.entry(k).or_insert(v);
    }
    let (known_people_owned, target_person_aliases) =
        collect_known_and_target_people(&visited, &node_map, query);
    let known_people_refs: Vec<&str> = known_people_owned.iter().map(String::as_str).collect();
    let include_blockers = intel::query_has_blocker_or_weekly_intent(query);
    let commit_cap = if intel::query_has_commitment_intent(query) || include_blockers {
        8
    } else {
        4
    };
    let open_commitments = intel::extract_open_commitments_scoped(
        &intel_records,
        &extra_closure_records,
        &known_people_refs,
        target_person_aliases.as_deref(),
        include_blockers,
        exclude_historical_in_bfs,
        ref_now_ms,
        commit_cap,
    );

    let q_years_chk = extract_query_explicit_years(query);
    let ri_chk = spreading::detect_relational_query_intent(query);
    if !q_years_chk.is_empty()
        && (ri_chk.bridge_intent || !ri_chk.target_relations.is_empty())
        && !subgraph_grounded_in_query_years(
            &visited,
            &node_map,
            &picked_edges,
            edge_meta_opt,
            &q_years_chk,
            sp_cfg.query_period_ms,
        )
    {
        return None;
    }

    let promoted_targets = spreading::compute_relational_target_promotions(
        query,
        &visited,
        &picked_edges,
        edge_meta_opt,
        &sp_nodes,
        &sp_out,
        ref_now_ms,
        sp_cfg.explicit_period,
        sp_cfg.query_period_ms,
    );

    let (workstreams, weave_insights) = select_weave_context_feedback(
        kb,
        cache_key.as_ref(),
        cross_modal_scope,
        allow_visual_weave_refs,
        &merges,
        &visited,
        query,
        ref_now_ms,
        sp_cfg.explicit_period,
    );

    let has_weave = !workstreams.is_empty() || !weave_insights.is_empty();
    let has_enriched = !cm.items.is_empty()
        || !evolutions.is_empty()
        || !open_commitments.is_empty()
        || has_weave;
    let max_bytes = if has_weave {
        11_200
    } else if has_enriched {
        9600
    } else {
        6000
    };
    let sub = finalize_subgraph(
        &node_map,
        &overrides,
        &visited,
        &rank_pos,
        &neighbor_order,
        &promoted_targets,
        &sp_out.bridge_nodes,
        &final_sup,
        picked_edges,
        cm.items,
        cm.links,
        evolutions,
        open_commitments,
        workstreams,
        weave_insights,
        query,
        max_bytes,
        ref_now_ms,
    );
    if sub.nodes.is_empty()
        && sub.cross_modal_evidence.is_empty()
        && sub.workstreams.is_empty()
        && sub.weave_insights.is_empty()
    {
        None
    } else {
        Some(sub)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::LocalProfile;
    use memoweave_policy::{Grant, Permission, UseScope};
    use std::time::Instant;

    fn node(id: &str, kind: &str, title: &str, summary: &str) -> StoredKbNode {
        StoredKbNode {
            id: id.into(),
            kind: kind.into(),
            title: title.into(),
            summary: summary.into(),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: 100,
            updated_ms: 100,
            deleted: false,
        }
    }

    fn edge(id: &str, from: &str, to: &str, rel: &str, label: &str) -> StoredKbEdge {
        StoredKbEdge {
            id: id.into(),
            from_id: from.into(),
            to_id: to.into(),
            relation: rel.into(),
            relation_label: label.into(),
            note: Some("回滚演练".into()),
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: 100,
            updated_ms: 100,
            deleted: false,
        }
    }

    #[test]
    fn matches_chinese_query_expands_two_hops_and_rejects_unrelated() {
        let nodes = vec![
            node("kb-1", "project", "星桥迁移方案", "核心业务零感知迁移，停机窗口目标不超过15分钟。"),
            node("kb-2", "person", "何志远", "负责星桥迁移方案的回滚演练。"),
            node("kb-3", "topic", "玄武冷备集群", "异地冷备灾备集群。"),
        ];
        let edges = vec![
            edge("e-1", "kb-2", "kb-1", "owner", "负责"),
            edge("e-2", "kb-1", "kb-3", "depends_on", "依赖"),
        ];
        let ov = BTreeMap::new();
        let del = BTreeSet::new();
        let arch = BTreeMap::new();

        let q05 = select_kb_context_subgraph(&nodes, &edges, &ov, &del, &arch, "星桥迁移方案的回滚演练由谁负责？停机窗口目标是不超过多久？", 2, 10, 24, 6000);
        assert_eq!(q05.nodes.len(), 3);
        assert_eq!(q05.edges.len(), 2);
        assert!(q05.nodes.iter().any(|n| n.title == "星桥迁移方案" && n.source_label == "手动图谱节点"));
        assert!(q05.edges.iter().any(|e| e.triple == "何志远 --[负责]--> 星桥迁移方案"));

        let two_hop = select_kb_context_subgraph(&nodes, &edges, &ov, &del, &arch, "玄武冷备集群", 2, 10, 24, 6000);
        assert_eq!(two_hop.nodes.len(), 3);
        assert_eq!(two_hop.nodes.iter().find(|n| n.title == "何志远").unwrap().hop, 2);

        let by_summary = select_kb_context_subgraph(&nodes, &edges, &ov, &del, &arch, "停机窗口目标是不超过多久？", 1, 10, 24, 6000);
        assert!(by_summary.nodes.iter().any(|n| n.title == "星桥迁移方案"));

        let unrelated = select_kb_context_subgraph(&nodes, &edges, &ov, &del, &arch, "星云检索引擎的 GPU 显卡型号是什么？", 2, 10, 24, 6000);
        assert!(unrelated.nodes.is_empty());
        assert!(unrelated.edges.is_empty());
    }

    fn open_test_kb() -> (tempfile::TempDir, std::sync::Arc<KbStore>) {
        let dir = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(dir.path()).unwrap();
        let snap = profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.push(Grant {
            id: memoweave_domain::GrantId::new(),
            permission: Permission::Memory,
            resources: [crate::profile::memory_resource()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        profile.policy().replace_grants(snap.epochs.policy, grants, "kb-bench").unwrap();
        let kb = KbStore::new(profile).unwrap();
        assert!(kb.is_readable());
        (dir, kb)
    }

    #[test]
    fn indexed_hybrid_rrf_scales_to_1200_nodes_2400_edges_50_stratified_queries() {
        let (_dir, kb) = open_test_kb();
        let mut nodes = Vec::with_capacity(1200);
        let mut edges = Vec::with_capacity(2400);
        let prefixes = ["青龙", "白虎", "朱雀", "玄武", "北斗", "南极", "昆仑", "蓬莱", "星汉", "云帆", "凌霄", "赤壁"];
        let domains = ["交易网关", "账务核心", "清结算引擎", "风控中台", "数据湖仓", "消息总线", "身份认证", "日志检索", "计费平台", "调度集群"];
        // Seed 40 curated target chains + 1080 background nodes = 1200 total nodes, 2400 edges
        let curated_specs: [(&str, &str, &str, &str, &str); 12] = [
            ("星桥迁移工程", "异地容灾集群建设，停机窗口严格控制在15分钟以内。", "何志远", "负责星桥迁移工程的回滚演练与应急预案。", "玄武双活中心"),
            ("天枢账务升级", "年度预算总额320万元，2026-08-15完成财务审批立项。", "林知微", "天枢账务升级主导人，统筹供应商对接。", "华东合规审计库"),
            ("启明风控改造", "合同有效期至2026-11-30，需提前启动续签谈判。", "周明轩", "启明风控改造责任人，负责安全权限核查。", "零信任网关组件"),
            ("织梦数据湖仓", "采用存算分离架构设计，2026-09-20达成里程碑上线。", "陈思源", "织梦数据湖仓架构选型牵头人。", "对象存储冷备池"),
            ("长虹告警平台", "全链路监控告警与自动排障巡检体系，降低MTTR。", "赵宇航", "长虹告警平台值班负责人与故障复盘主管。", "时序指标引擎"),
            ("破晓身份系统", "统一SSO合规审计与细粒度RBAC权限管控方案。", "孙佳宁", "破晓身份系统安全合规审批对接人。", "硬件密钥模块"),
            ("沧海清结算核", "跨境清结算系统割接切换方案，支持秒级降级回退。", "吴景行", "沧海清结算核切换窗口总指挥。", "多活灾备专网"),
            ("金乌计费引擎", "高并发计费系统经费预算185万元，含第三方报价核算。", "郑欣怡", "金乌计费引擎成本核算与甲方对接人。", "发票税控通道"),
            ("玉衡调度中枢", "跨机房任务编排蓝图设计与2026-10-10灰度发布排期。", "钱浩然", "玉衡调度中枢发布进度owner。", "边缘计算节点池"),
            ("墨韵采购协议", "年度云资源采购招投标合同，2026-12-01到期续签。", "冯雅琪", "墨韵采购协议商务供应商主责人。", "法务条款知识库"),
            ("扶摇日志检索", "PB级日志实时索引迁移改造，停服维护窗口低于5分钟。", "褚文博", "扶摇日志检索回滚方案与复盘负责人。", "倒排分片存储群"),
            ("流云消息总线", "百万TPS消息中间件异地容灾与故障演练体系。", "卫子昂", "流云消息总线监控告警与容灾架构师。", "跨城专线链路"),
        ];
        for (i, (p_title, p_sum, owner, o_sum, dep)) in curated_specs.iter().enumerate() {
            let pid = format!("cur-p-{i}");
            let oid = format!("cur-o-{i}");
            let did = format!("cur-d-{i}");
            let mut pn = node(&pid, "project", p_title, p_sum);
            pn.tags = vec![format!("批次{i}")];
            let on = node(&oid, "person", owner, o_sum);
            let dn = node(&did, "topic", dep, &format!("{p_title}关联的核心基础设施：{dep}，已通过2026年验收。"));
            nodes.push(pn);
            nodes.push(on);
            nodes.push(dn);
            edges.push(edge(&format!("cur-e1-{i}"), &oid, &pid, "owner", "负责"));
            edges.push(edge(&format!("cur-e2-{i}"), &pid, &did, "depends_on", "依赖"));
        }
        let mut idx = nodes.len();
        while nodes.len() < 1200 {
            let p = prefixes[idx % prefixes.len()];
            let d = domains[(idx / prefixes.len()) % domains.len()];
            let id = format!("bg-n-{idx}");
            let mut n = node(
                &id,
                if idx % 3 == 0 { "project" } else if idx % 3 == 1 { "topic" } else { "person" },
                &format!("{p}{d}-{idx:04}"),
                &format!("常规运维档案编号 MW-{idx:04}，记录第 {} 期巡检状态与常规配置参数。", idx % 24 + 1),
            );
            n.updated_ms = 100 + idx as i64;
            nodes.push(n);
            idx += 1;
        }
        let mut eidx = 0usize;
        while edges.len() < 2400 {
            let a = format!("bg-n-{}", 36 + (eidx % 1160));
            let b = format!("bg-n-{}", 36 + ((eidx * 7 + 13) % 1160));
            if a != b {
                edges.push(edge(&format!("bg-e-{eidx}"), &a, &b, "related_work", "关联"));
            }
            eidx += 1;
        }
        assert_eq!(nodes.len(), 1200);
        assert_eq!(edges.len(), 2400);
        kb.bulk_upsert_nodes_and_edges(&nodes, &edges).unwrap();

        // 50 stratified queries: 12 exact + 12 synonym/paraphrase + 10 2-hop + 6 temporal + 10 unanswerable
        let answerable: Vec<(&str, &str)> = vec![
            // 12 exact
            ("星桥迁移工程", "cur-p-0"), ("天枢账务升级", "cur-p-1"), ("启明风控改造", "cur-p-2"),
            ("织梦数据湖仓", "cur-p-3"), ("长虹告警平台", "cur-p-4"), ("破晓身份系统", "cur-p-5"),
            ("沧海清结算核", "cur-p-6"), ("金乌计费引擎", "cur-p-7"), ("玉衡调度中枢", "cur-p-8"),
            ("墨韵采购协议", "cur-p-9"), ("扶摇日志检索", "cur-p-10"), ("流云消息总线", "cur-p-11"),
            // 12 synonym / paraphrase
            ("星桥冷备灾备割接中断控制", "cur-p-0"),
            ("天枢经费开支核准立项", "cur-p-1"),
            ("启明协议截止过期怎么续签", "cur-p-2"),
            ("织梦存算蓝图选型发布", "cur-p-3"),
            ("长虹故障监控排查体系", "cur-p-4"),
            ("破晓安全风控权限审计", "cur-p-5"),
            ("沧海维护窗口降级回退", "cur-p-6"),
            ("金乌成本费用第三方报价", "cur-p-7"),
            ("玉衡任务编排架构上线进度", "cur-p-8"),
            ("墨韵云资源招投标合同期限", "cur-p-9"),
            ("扶摇日志迁移停服窗口", "cur-p-10"),
            ("流云异地灾备failover演练", "cur-p-11"),
            // 6 2-hop relational (query hits bare owner/dep -> expects 2-hop peer at hop 2!)
            ("何志远", "cur-d-0"), ("玄武双活中心", "cur-o-0"),
            ("林知微", "cur-d-1"), ("华东合规审计库", "cur-o-1"),
            ("周明轩", "cur-d-2"), ("陈思源", "cur-d-3"),
            // 4 owner-role + synonym queries (direct owner retrieval)
            ("赵宇航 故障复盘", "cur-o-4"), ("孙佳宁 合规审批", "cur-o-5"),
            ("吴景行 切换窗口", "cur-o-6"), ("钱浩然 发布进度", "cur-o-8"),
            // 6 temporal / dated
            ("2026-08-15 财务审批立项", "cur-p-1"),
            ("2026-11-30 合同有效期", "cur-p-2"),
            ("2026-09-20 里程碑上线", "cur-p-3"),
            ("2026-10-10 灰度发布排期", "cur-p-8"),
            ("2026-12-01 到期续签协议", "cur-p-9"),
            ("星桥 15分钟停机窗口", "cur-p-0"),
        ];
        let unanswerable: [&str; 10] = [
            "火星殖民基地的燃料预算负责人是谁？",
            "超导量子芯片实验室的GPU采购审批流程",
            "南极冰川科考站的卫星通信合同到期日",
            "银河系星际航道导航系统的回滚演练",
            "深海火山地热发电站的架构设计蓝图",
            "亚特兰蒂斯古城考古项目的客户对接人",
            "火星轨道电梯工程的停机切换窗口",
            "反物质反应堆冷却塔的合规审计报告",
            "月球背面射电望远镜的里程碑排期",
            "侏罗纪生物基因复原计划的经费开支",
        ];
        assert_eq!(answerable.len() + unanswerable.len(), 50);

        let mut hits_at_5 = 0usize;
        let mut mrr_sum = 0.0f64;
        let mut latencies_ms: Vec<f64> = Vec::with_capacity(50);
        for (q, expected_id) in &answerable {
            let t0 = Instant::now();
            let sub = query_kb_context(&kb, q, 2, 10, 24);
            latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            if let Some(sub) = sub {
                if let Some(pos) = sub.nodes.iter().position(|n| n.id == *expected_id) {
                    if pos < 5 {
                        hits_at_5 += 1;
                    } else {
                        eprintln!("BENCH_RANK_MISS q={q} expected={expected_id} pos={pos}");
                    }
                    mrr_sum += 1.0 / (pos as f64 + 1.0);
                } else {
                    let got: Vec<&str> = sub.nodes.iter().map(|n| n.id.as_str()).collect();
                    eprintln!("BENCH_MISS q={q} expected={expected_id} got={got:?}");
                }
            } else {
                eprintln!("BENCH_EMPTY q={q} expected={expected_id}");
            }
        }
        let mut false_positives = 0usize;
        for q in &unanswerable {
            let t0 = Instant::now();
            let sub = query_kb_context(&kb, q, 2, 10, 24);
            latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            if let Some(s) = sub.filter(|s| !s.nodes.is_empty()) {
                let got: Vec<String> = s.nodes.iter().map(|n| format!("{}:{}", n.id, n.title)).collect();
                eprintln!("BENCH_FP q={q} got={got:?}");
                false_positives += 1;
            }
        }
        latencies_ms.sort_by(|a, b| a.total_cmp(b));
        let median_ms = latencies_ms[latencies_ms.len() / 2];
        let p95_ms = latencies_ms[(latencies_ms.len() * 95) / 100];
        let recall_at_5 = hits_at_5 as f64 / answerable.len() as f64;
        let mrr = mrr_sum / answerable.len() as f64;
        let fp_rate = false_positives as f64 / unanswerable.len() as f64;
        eprintln!(
            "KB_SCALE_BENCH nodes=1200 edges=2400 recall@5={recall_at_5:.3} mrr={mrr:.3} fp_rate={fp_rate:.3} median_ms={median_ms:.2} p95_ms={p95_ms:.2}"
        );
        assert!(recall_at_5 >= 0.95, "Recall@5 {recall_at_5:.3} < 0.95");
        assert!(mrr >= 0.85, "MRR {mrr:.3} < 0.85");
        assert!(fp_rate <= 0.05, "FP rate {fp_rate:.3} > 0.05");
        assert!(median_ms < 25.0, "median {median_ms:.2}ms >= 25ms");
        assert!(p95_ms < 50.0, "p95 {p95_ms:.2}ms >= 50ms");
    }

    struct SemanticConceptEmbedder {
        calls: std::sync::atomic::AtomicUsize,
    }

    impl SemanticConceptEmbedder {
        fn new() -> Self {
            Self { calls: std::sync::atomic::AtomicUsize::new(0) }
        }
        fn embed_one(text: &str) -> Vec<f32> {
            let lc = text.to_lowercase();
            let axes: &[&[&str]] = &[
                &["出海", "海外扩张", "东南亚", "新加坡", "国际市场"],
                &["绩效", "kpi考核", "kpi", "季度考评", "okr评分"],
                &["接口", "api变更", "openapi", "rest契约", "breaking change"],
                &["差旅", "报销", "出差补贴", "机酒票据", "财务打款"],
                &["招聘", "人才引进", "校招", "社招", "hc名额"],
                &["股权", "期权激励", "esop", "归属期", "行权价"],
                &["客服", "工单响应", "sla", "售后支持", "投诉处理"],
                &["专利", "知识产权", "发明申请", "软著", "商标保护"],
            ];
            let mut v = vec![0.0f32; 384];
            for (i, terms) in axes.iter().enumerate() {
                if terms.iter().any(|t| lc.contains(t)) {
                    let base = i * 40;
                    for d in 0..32 {
                        v[base + d] = 1.0;
                    }
                }
            }
            if v.iter().all(|&x| x == 0.0) {
                let bytes = lc.as_bytes();
                for step in 0..16usize {
                    let mut h = 0xcbf29ce484222325u64 ^ ((step as u64).wrapping_mul(0x9e3779b97f4a7c15));
                    for &b in bytes {
                        h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
                    }
                    let idx = 320 + ((h as usize) % 64);
                    let sign = if ((h >> 17) & 1) == 0 { 1.0f32 } else { -1.0f32 };
                    v[idx] += sign;
                }
            }
            l2_normalize_vec(&mut v);
            v
        }
    }

    impl KbTextEmbedder for SemanticConceptEmbedder {
        fn model_id(&self) -> &str {
            "test-neural-bge-384-v1"
        }
        fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
            self.calls.fetch_add(texts.len(), std::sync::atomic::Ordering::Relaxed);
            Ok(texts.iter().map(|t| Self::embed_one(t)).collect())
        }
    }

    #[test]
    fn neural_embeddings_hit_open_domain_paraphrases_at_rank_1_and_sync_incrementally() {
        let (_dir, kb) = open_test_kb();
        let nodes = vec![
            node("n-overseas", "project", "东南亚海外扩张路线图", "2026年Q3在新加坡设立办事处并开拓国际市场。"),
            node("n-kpi", "topic", "研发团队KPI考核细则", "季度考评权重：交付质量40%，稳定性30%，协作30%。"),
            node("n-api", "decision", "订单服务API变更公告", "v3版本REST契约废弃旧分页字段，客户端需提前适配。"),
            node("n-travel", "topic", "员工出差票据报销制度", "机酒票据须在归程7日内提交财务打款审核。"),
            node("n-noise", "topic", "办公室绿植养护清单", "每周二浇水一次，保持窗边散射光。"),
        ];
        kb.bulk_upsert_nodes_and_edges(&nodes, &[]).unwrap();

        let emb = SemanticConceptEmbedder::new();
        let cases = [
            ("今年公司出海战略怎么安排？", "n-overseas"),
            ("部门年度绩效怎么打分？", "n-kpi"),
            ("最近有哪些接口调整需要注意？", "n-api"),
            ("平时差旅费用怎么申请？", "n-travel"),
        ];
        for (q, expected_id) in cases {
            let sub = query_kb_context_with_embedder(&kb, q, 2, 10, 24, Some(&emb))
                .expect("neural paraphrase should match target node");
            assert_eq!(
                sub.nodes[0].id, expected_id,
                "query '{q}' expected Rank 1 = {expected_id}, got {:?}",
                sub.nodes.iter().map(|n| (&n.id, &n.title)).collect::<Vec<_>>()
            );
        }
        // Incremental check: 5 nodes embedded ONCE + 4 query embeds = 9 total texts (not 5*4+4 = 24!)
        let calls_after_4 = emb.calls.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(calls_after_4, 9, "nodes must be embedded incrementally once, not every query");

        // Unrelated query must still return None (zero false positives)
        assert!(
            query_kb_context_with_embedder(&kb, "火星基地燃料配比规范", 2, 10, 24, Some(&emb))
                .is_none()
        );
    }
}

#[cfg(test)]
#[path = "kb_context_eval_tests.rs"]
mod eval_tests;
