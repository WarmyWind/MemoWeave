//! Indexed FTS5 + local semantic vector + RRF fusion + 2-hop BFS subgraph retrieval for KBG.
use crate::{
    kb_index::{
        KbTextEmbedder, SYNONYM_GROUPS, build_query_fts_expr, compute_node_vector,
        compute_query_vector, contains_ascii_word, cosine_similarity, extract_distinctive_terms,
        extract_terms, l2_normalize_vec, match_synonym_groups,
    },
    kb_store::{KbStore, StoredArchive, StoredKbEdge, StoredKbNode, StoredNodeOverride, now_ms},
};
use chrono::Datelike;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(crate) const MIN_VALID_WORK_MS: i64 = crate::folder_organizer::MIN_VALID_WORK_MS;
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
        "眼下",
        "现阶段",
        "目前进展",
        "最新进展",
        "recent work",
        "recently",
        "currently working",
        "working on",
        "this week",
        "this month",
        "active projects",
        "current projects",
        "ongoing work",
    ];
    RECENCY_PHRASES.iter().any(|p| q_lc.contains(p))
}

/// Returns `true` for open-ended recency work queries like `"近期正在推进哪些工作"` or
/// `"最近在做什么项目"` that do not name a specific topic/entity.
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
        "recently",
        "recent",
        "currently",
        "projects",
        "project",
        "tasks",
        "task",
        "work",
        "what",
        "which",
        "are",
        "we",
        "i",
        "am",
        "is",
        "the",
        "in",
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
        "近两个月",
        "近两月",
        "近二个月",
        "近二月",
        "近2个月",
        "近2月",
        "近一个月",
        "近两周",
        "近一周",
        "近一月",
        "近1个月",
        "近1月",
        "这几天",
        "这个月",
        "现阶段",
        "近期",
        "最近",
        "本周",
        "这周",
        "本月",
        "眼下",
        "目前",
        "当前",
        "现在",
        "正在",
        "推进",
        "开展",
        "进行",
        "处理",
        "负责",
        "跟进",
        "在做",
        "做的",
        "工作",
        "项目",
        "专项",
        "任务",
        "事项",
        "进展",
        "动态",
        "安排",
        "计划",
        "重点",
        "主要",
        "核心",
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
            recent_active.sort_by(|a, b| {
                recency_kind_priority(a)
                    .cmp(&recency_kind_priority(b))
                    .then_with(|| b.updated_ms.cmp(&a.updated_ms))
                    .then_with(|| a.title.cmp(&b.title))
            });
            if !recent_active.is_empty() {
                let mut seen = BTreeSet::new();
                let mut out: Vec<(String, f64)> = Vec::new();
                for (pos, n) in recent_active.into_iter().enumerate() {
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KbContextSubgraph {
    pub nodes: Vec<KbContextNode>,
    pub edges: Vec<KbContextEdge>,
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
    let max_valid_updated_ms = node_map
        .values()
        .map(|n| n.updated_ms)
        .filter(|&ms| ms >= MIN_VALID_WORK_MS)
        .max()
        .unwrap_or(0);
    let total_dist = dist_bg.len() + dist_asc.len();
    let total_terms = (bigrams.len() + ascii.len()).max(1);
    let mut evals: Vec<CandidateEval> = Vec::new();
    for n in node_map.values() {
        let title_lc = n.title.trim().to_lowercase();
        let sum_lc = n.summary.to_lowercase();
        let mut head = title_lc.clone();
        for a in &n.aliases {
            head.push(' ');
            head.push_str(&a.to_lowercase());
        }
        for t in &n.tags {
            head.push(' ');
            head.push_str(&t.to_lowercase());
        }
        if !q_years.is_empty() {
            let node_year = crate::folder_organizer::shanghai_ymd_hm(n.updated_ms).map(|(y, _, _, _, _)| y);
            let year_hit = q_years.iter().any(|&y| {
                let ys = y.to_string();
                node_year == Some(y) || head.contains(&ys) || sum_lc.contains(&ys)
            });
            if !year_hit {
                continue;
            }
        }
        let exact_title = !title_lc.is_empty()
            && (title_lc == q_lc
                || (title_lc.chars().count() >= 2 && q_lc.contains(&title_lc))
                || (q_lc.chars().count() >= 2 && title_lc.contains(&q_lc)));
        let exact_alias = n.aliases.iter().any(|a| {
            let al = a.trim().to_lowercase();
            !al.is_empty() && (al == q_lc || (al.chars().count() >= 2 && q_lc.contains(&al)))
        });
        let tag_hit = n.tags.iter().any(|t| {
            let tl = t.trim().to_lowercase();
            tl.chars().count() >= 2 && q_lc.contains(&tl)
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
            let in_head = contains_ascii_word(&head, w);
            if in_head || contains_ascii_word(&sum_lc, w) {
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
        let syn_hits = if q_syns.is_empty() {
            0
        } else {
            let combined = format!("{head} {sum_lc}");
            let n_syns = match_synonym_groups(&combined);
            q_syns.intersection(&n_syns).count()
        };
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
        // that never appears in the candidate node.
        let unmatched_concrete_ascii = !dist_asc.is_empty()
            && dist_asc_hits == 0
            && !exact_title
            && !exact_alias
            && !neural_cosine.is_some_and(|nc| nc >= 0.78);
        if unmatched_concrete_ascii {
            continue;
        }
        // Strict distinctive-entity & relevance floor to reject unrelated/unanswerable distractors.
        let neural_grounded = neural_cosine.is_some_and(|nc| nc >= 0.56);
        let grounded = if exact_title || exact_alias || neural_grounded {
            true
        } else if total_dist >= 2 && dist_hits == 0 {
            false
        } else if dist_hits >= 2 {
            lit_head >= 1 || dist_cov >= 0.25 || cov >= 0.25 || cosine >= 0.22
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
        };
        if !grounded {
            continue;
        }
        let mut exact_bonus = 0.0f64;
        if exact_title { exact_bonus += 0.040; }
        if exact_alias { exact_bonus += 0.032; }
        if tag_hit { exact_bonus += 0.015; }
        exact_bonus += 0.018 * cov.min(1.0);
        if dist_hits > 0 && total_dist > 0 {
            exact_bonus += 0.016 * (dist_hits as f64 / total_dist as f64);
        }
        if let Some(nc) = neural_cosine
            && nc >= 0.52
        {
            exact_bonus += 0.032 * ((nc - 0.50) as f64);
        }
        // Mild bounded freshness tie-breaker for active unarchived temporal supersession on real dates.
        if !has_explicit_period
            && max_valid_updated_ms >= MIN_VALID_WORK_MS
            && n.updated_ms >= MIN_VALID_WORK_MS
        {
            let age_days = (max_valid_updated_ms.saturating_sub(n.updated_ms) as f64) / 86_400_000.0;
            exact_bonus += 0.008 * (-age_days / 120.0).exp();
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

fn collect_ascii_word_positions(hay: &str, word: &str, byte_to_char: &[usize]) -> Vec<usize> {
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
        if left_ok && right_ok && let Some(&ci) = byte_to_char.get(abs) {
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
    let chars: Vec<char> = summary.chars().collect();
    if chars.len() <= max_chars {
        return summary.to_owned();
    }
    let q_lc = query.trim().to_lowercase();
    if q_lc.is_empty() {
        return chars[..max_chars].iter().collect();
    }

    let (bigrams, ascii) = extract_terms(&q_lc);
    let (dist_bg, dist_asc) = extract_distinctive_terms(&q_lc);
    let q_syns = match_synonym_groups(&q_lc);
    if bigrams.is_empty() && ascii.is_empty() && q_syns.is_empty() {
        return chars[..max_chars].iter().collect();
    }

    // Build lowercase view with an exact lowercase-byte -> original-char-index map so Unicode
    // case expansions can never violate char boundaries or misalign indices.
    let mut sum_lc = String::with_capacity(summary.len());
    let mut byte_to_char: Vec<usize> = Vec::with_capacity(summary.len());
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

    let mut term_count = 0usize;
    let mut hits: Vec<(usize, usize, f64)> = Vec::new();

    for bg in &bigrams {
        let mut positions: Vec<usize> = sum_lc
            .match_indices(bg.as_str())
            .filter_map(|(b, _)| byte_to_char.get(b).copied())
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
        let mut positions = collect_ascii_word_positions(&sum_lc, word, &byte_to_char);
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
                positions.extend(collect_ascii_word_positions(&sum_lc, syn_term, &byte_to_char));
            } else {
                positions.extend(
                    sum_lc
                        .match_indices(syn_term)
                        .filter_map(|(b, _)| byte_to_char.get(b).copied()),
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

    // Score the head window [0, max_chars) as baseline.
    let mut head_seen = vec![false; term_count];
    let mut head_score = 0.0f64;
    for &(pos, tid, w) in &hits {
        if pos >= max_chars.saturating_sub(16) {
            break;
        }
        if !head_seen[tid] {
            head_seen[tid] = true;
            head_score += w;
        }
    }

    // Two-pointer sliding window maximizing distinct IDF-weighted query terms inside `win_budget`.
    let mut counts = vec![0usize; term_count];
    let mut cur_score = 0.0f64;
    let mut left = 0usize;
    let mut best_score = 0.0f64;
    let mut best_first = 0usize;
    let mut best_last = 0usize;

    for right in 0..hits.len() {
        let (r_pos, r_tid, r_w) = hits[right];
        if counts[r_tid] == 0 {
            cur_score += r_w;
        }
        counts[r_tid] += 1;
        while hits[right].0.saturating_sub(hits[left].0) >= win_budget {
            let (_, l_tid, l_w) = hits[left];
            counts[l_tid] -= 1;
            if counts[l_tid] == 0 {
                cur_score -= l_w;
            }
            left += 1;
        }
        let span = r_pos.saturating_sub(hits[left].0);
        let better = cur_score > best_score + 1e-9
            || ((cur_score - best_score).abs() <= 1e-9
                && span < best_last.saturating_sub(best_first));
        if better {
            best_score = cur_score;
            best_first = hits[left].0;
            best_last = r_pos;
        }
    }

    if best_last < max_chars && head_score >= best_score * 0.98 {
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

    let head: String = chars[..head_len].iter().collect();
    let mid_end = (win_start + win_budget).min(chars.len());
    let mid: String = chars[win_start..mid_end].iter().collect();
    format!("{head}{SEP}{mid}")
}

#[allow(clippy::too_many_arguments)]
fn finalize_subgraph(
    node_map: &BTreeMap<String, ResolvedNode>,
    overrides: &BTreeMap<String, StoredNodeOverride>,
    visited: &BTreeMap<String, usize>,
    rank_pos: &BTreeMap<String, usize>,
    picked_edges: Vec<StoredKbEdge>,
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
            })
        })
        .collect();
    out_nodes.sort_by(|a, b| {
        a.hop
            .cmp(&b.hop)
            .then_with(|| {
                rank_pos
                    .get(&a.id)
                    .copied()
                    .unwrap_or(usize::MAX)
                    .cmp(&rank_pos.get(&b.id).copied().unwrap_or(usize::MAX))
            })
            .then(a.title.cmp(&b.title))
    });
    let mut out_edges: Vec<KbContextEdge> = picked_edges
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
    while max_bytes > 0
        && serde_json::to_vec(&json!({"nodes": &out_nodes, "edges": &out_edges}))
            .is_ok_and(|b| b.len() > max_bytes)
    {
        if out_nodes.len() > 1 {
            let dropped = out_nodes.pop().unwrap();
            out_edges.retain(|e| e.from != dropped.id && e.to != dropped.id);
        } else if !out_edges.is_empty() {
            out_edges.pop();
        } else {
            break;
        }
    }
    KbContextSubgraph { nodes: out_nodes, edges: out_edges }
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
    let (ranked, exclude_historical_in_bfs) =
        apply_temporal_ranking(&node_map, query, base_ranked, ref_now_ms);
    if ranked.is_empty() {
        return KbContextSubgraph::default();
    }
    let rank_pos: BTreeMap<String, usize> =
        ranked.iter().enumerate().map(|(i, (id, _))| (id.clone(), i)).collect();
    let live_edges: Vec<&StoredKbEdge> =
        edges.iter().filter(|e| !e.deleted && !deleted_edges.contains(&e.id)).collect();
    let mut visited: BTreeMap<String, usize> = BTreeMap::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    for id in select_seed_ids(&ranked, max_nodes) {
        if visited.insert(id.clone(), 0).is_none() {
            queue.push_back((id, 0));
        }
    }
    let mut picked_ids: BTreeSet<String> = BTreeSet::new();
    let mut picked_edges: Vec<StoredKbEdge> = Vec::new();
    while let Some((cur, depth)) = queue.pop_front() {
        for e in &live_edges {
            let peer = if e.from_id == cur { &e.to_id } else if e.to_id == cur { &e.from_id } else { continue };
            let peer_allowed = node_map.get(peer).is_some_and(|pn| {
                !exclude_historical_in_bfs || !node_is_historical(&pn.tags, pn.updated_ms, ref_now_ms)
            });
            if depth < max_hops
                && !visited.contains_key(peer)
                && visited.len() < max_nodes
                && peer_allowed
            {
                visited.insert(peer.clone(), depth + 1);
                queue.push_back((peer.clone(), depth + 1));
            }
            if visited.contains_key(&e.from_id)
                && visited.contains_key(&e.to_id)
                && picked_edges.len() < max_edges
                && picked_ids.insert(e.id.clone())
            {
                picked_edges.push((*e).clone());
            }
        }
    }
    for e in &live_edges {
        if picked_edges.len() >= max_edges { break; }
        let from_in = visited.get(&e.from_id).is_some_and(|&d| d < max_hops);
        let to_in = visited.get(&e.to_id).is_some_and(|&d| d < max_hops);
        if from_in ^ to_in {
            let ext_id = if from_in { &e.to_id } else { &e.from_id };
            let ext_blocked = exclude_historical_in_bfs
                && node_map
                    .get(ext_id)
                    .is_some_and(|pn| node_is_historical(&pn.tags, pn.updated_ms, ref_now_ms));
            if !ext_blocked && picked_ids.insert(e.id.clone()) {
                picked_edges.push((*e).clone());
            }
        }
    }
    finalize_subgraph(
        &node_map,
        overrides,
        &visited,
        &rank_pos,
        picked_edges,
        query,
        max_bytes,
        ref_now_ms,
    )
}

pub(crate) fn query_kb_context(
    kb: &KbStore,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
) -> Option<KbContextSubgraph> {
    let active = kb.active_embedder();
    query_kb_context_with_embedder(kb, query, max_hops, max_nodes, max_edges, active.as_deref())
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

pub(crate) fn query_kb_context_with_embedder(
    kb: &KbStore,
    query: &str,
    max_hops: usize,
    max_nodes: usize,
    max_edges: usize,
    embedder: Option<&dyn KbTextEmbedder>,
) -> Option<KbContextSubgraph> {
    if !kb.is_readable() || query.trim().is_empty() || max_nodes == 0 {
        return None;
    }
    let _ = kb.ensure_index_synced(256);
    let merges = kb.list_merges().unwrap_or_default();
    let ref_now_ms = now_ms();
    let recency_intent = query_has_recency_intent(query);
    let broad_recency = recency_intent && is_broad_recency_work_query(query);
    let target_period = (!recency_intent)
        .then(|| extract_query_target_period(query))
        .flatten();
    let fts_expr = build_query_fts_expr(query);
    let fts_hits = if fts_expr.is_empty() {
        vec![]
    } else {
        kb.search_fts_candidates(&fts_expr, 72).unwrap_or_default()
    };
    let mut neural_scores: BTreeMap<String, f32> = BTreeMap::new();
    if let Some(emb) = embedder {
        let _ = kb.sync_neural_vectors(emb, 96);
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
            // Only fetch historical fallback candidates if there are zero recent active nodes.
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
    if cand_set.is_empty() {
        return None;
    }
    let cand_ids: Vec<String> = cand_set.into_iter().collect();
    let nodes = kb.get_nodes_by_ids(&cand_ids).ok()?;
    let mut overrides = kb.get_overrides_by_ids(&cand_ids).unwrap_or_default();
    let archived = kb.list_archived_node_ids(&cand_ids).unwrap_or_default();
    let vectors = kb.get_node_vectors_by_ids(&cand_ids).unwrap_or_default();
    let mut node_map: BTreeMap<String, ResolvedNode> = BTreeMap::new();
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
    let base_ranked = eval_candidates(&node_map, query, Some(&fts_ranks), Some(&vectors), neural_ref);
    let (ranked, exclude_historical_in_bfs) =
        apply_temporal_ranking(&node_map, query, base_ranked, ref_now_ms);
    if ranked.is_empty() {
        return None;
    }
    let rank_pos: BTreeMap<String, usize> =
        ranked.iter().enumerate().map(|(i, (id, _))| (id.clone(), i)).collect();
    let mut visited: BTreeMap<String, usize> = BTreeMap::new();
    let mut frontier: Vec<String> = Vec::new();
    for id in select_seed_ids(&ranked, max_nodes) {
        if visited.insert(id.clone(), 0).is_none() {
            frontier.push(id);
        }
    }
    let mut picked_ids: BTreeSet<String> = BTreeSet::new();
    let mut picked_edges: Vec<StoredKbEdge> = Vec::new();
    let mut external_edges: Vec<StoredKbEdge> = Vec::new();
    for depth in 0..max_hops.min(2) {
        if frontier.is_empty() {
            break;
        }
        let raw_hop_edges = kb.list_edges_for_nodes(&frontier).unwrap_or_default();
        let mut hop_edges = Vec::with_capacity(raw_hop_edges.len());
        for mut e in raw_hop_edges {
            e.from_id = KbStore::resolve_merge_target(&merges, &e.from_id);
            e.to_id = KbStore::resolve_merge_target(&merges, &e.to_id);
            if e.from_id != e.to_id {
                hop_edges.push(e);
            }
        }
        let mut peer_ids = BTreeSet::new();
        for e in &hop_edges {
            if !visited.contains_key(&e.from_id) {
                peer_ids.insert(e.from_id.clone());
            }
            if !visited.contains_key(&e.to_id) {
                peer_ids.insert(e.to_id.clone());
            }
        }
        let missing: Vec<String> =
            peer_ids.iter().filter(|id| !node_map.contains_key(*id)).cloned().collect();
        if !missing.is_empty() {
            let fetched = kb.get_nodes_by_ids(&missing).unwrap_or_default();
            let f_ov = kb.get_overrides_by_ids(&missing).unwrap_or_default();
            let f_arch = kb.list_archived_node_ids(&missing).unwrap_or_default();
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
        }
        let mut next_frontier = Vec::new();
        for e in &hop_edges {
            let cur_in = visited.get(&e.from_id).copied();
            let peer_in = visited.get(&e.to_id).copied();
            let cand_peer = match (cur_in, peer_in) {
                (Some(d), None) if d == depth => Some(&e.to_id),
                (None, Some(d)) if d == depth => Some(&e.from_id),
                _ => None,
            };
            if let Some(peer) = cand_peer {
                let peer_is_hist = exclude_historical_in_bfs
                    && node_map
                        .get(peer)
                        .is_some_and(|pn| node_is_historical(&pn.tags, pn.updated_ms, ref_now_ms));
                if peer_is_hist {
                    continue;
                }
                if visited.len() < max_nodes && node_map.contains_key(peer) {
                    visited.insert(peer.clone(), depth + 1);
                    next_frontier.push(peer.clone());
                } else if !node_map.contains_key(peer) {
                    external_edges.push(e.clone());
                }
            }
        }
        for e in hop_edges {
            if visited.contains_key(&e.from_id)
                && visited.contains_key(&e.to_id)
                && picked_edges.len() < max_edges
                && picked_ids.insert(e.id.clone())
            {
                picked_edges.push(e);
            }
        }
        frontier = next_frontier;
    }
    for e in external_edges {
        if picked_edges.len() >= max_edges { break; }
        if picked_ids.insert(e.id.clone()) {
            picked_edges.push(e);
        }
    }
    let sub = finalize_subgraph(
        &node_map,
        &overrides,
        &visited,
        &rank_pos,
        picked_edges,
        query,
        6000,
        ref_now_ms,
    );
    if sub.nodes.is_empty() { None } else { Some(sub) }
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
