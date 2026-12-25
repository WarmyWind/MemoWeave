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
        "之前", "原定", "最初", "现在", "对比", "推翻", "取消", "作废", "替代", "冲突",
        "矛盾", "不一致", "evolution", "changed", "supersede", "contradict", "latest decision",
    ];
    CUES.iter().any(|c| q.contains(c))
}

/// Returns true when the query asks about open commitments, action items, or follow-ups.
pub(crate) fn query_has_commitment_intent(query: &str) -> bool {
    let q = query.to_lowercase();
    const CUES: &[&str] = &[
        "待办", "行动项", "跟进", "承诺", "未完成", "任务", "要做", "负责什么", "交给",
        "交付", "截止", "排期", "todo", "action item", "commitment", "follow up", "open task",
    ];
    CUES.iter().any(|c| q.contains(c))
}

fn normalize_intel_subject(raw: &str) -> String {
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
        "存储选型初版", "存储选型最新决议", "架构选型初版", "架构选型最新决议",
        "报价方案甲", "报价方案乙", "报价方案丙", "报价方案A", "报价方案B", "报价方案",
        "方案甲", "方案乙", "方案丙", "方案A", "方案B", "方案C",
        "初版决议", "终审决议", "最新决议", "最新方案", "初版方案", "旧版方案", "新版方案",
        "预算调整决策", "预算决议", "架构选型", "存储选型", "模型选型", "交付排期", "同步策略",
        "方案评审", "会议纪要", "会议决议", "决策记录", "第一期", "第二期", "第三期",
        "一期", "二期", "三期", "修订版", "更新版", "初版", "终版", "旧版", "新版",
        "决议", "决策", "方案", "纪要", "白皮书",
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
        .split(['，', ',', '。', '；', ';', '！', '!', '？', '?', '\n', '\r', '（', '('])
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
        "最新" | "当前" | "目前" | "如下" | "以下" | "方案" | "方式" | "计划" | "确定"
    ) {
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
pub(crate) fn extract_decision_choice_claim(
    text: &str,
) -> Option<((String, String), Option<(String, String)>)> {
    let sent = text.split(['。', '\n', '\r']).next().unwrap_or(text).trim();
    // 1. Inline supersession patterns: "...改为...", "...改用...", "...切换为...", "...替换为...", "...变更为..."
    const TRANSITION_CUES: &[&str] = &[
        "调整为改用", "调整为采用", "调整为使用", "改为采用", "改为使用", "改用为", "切换为",
        "替换为", "变更为", "调整为", "改用", "改为", "转用", "更新为", "replaced with",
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
    // 2. Standalone explicit choice statements: "采用...", "选型为...", "定为...", "使用..."
    extract_baseline_choice(sent).map(|v| (v, None))
}

fn extract_baseline_choice(segment: &str) -> Option<(String, String)> {
    const BASE_CUES: &[&str] = &[
        "原定采用", "原定使用", "原计划采用", "原计划使用", "之前定用", "之前定为", "之前定",
        "初期采用", "早期采用", "选型为", "方案定为", "最终定为", "正式采用", "决定采用",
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
        "改为", "改用", "调整为", "变更为", "切换为", "替换为", "更新为", "上调至", "下调至",
        "延期至", "推迟至", "最终", "终审", "最新", "新版", "修订", "替代", "取代",
        "superseded", "replaced", "switched", "updated to",
    ]
    .iter()
    .any(|k| lc.contains(k))
}

fn parse_budget_value(text: &str) -> Option<((String, String), Option<(String, String)>)> {
    const KEYS: &[&str] = &["预算", "经费", "报价", "费用", "成本", "budget"];
    let parse_first = |seg: &str| -> Option<(String, String)> {
        let chars: Vec<char> = seg.chars().take(28).collect();
        let mut i = 0;
        while i < chars.len() && !chars[i].is_ascii_digit() {
            i += 1;
        }
        if i >= chars.len() {
            return None;
        }
        let num_start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || matches!(chars[i], '.' | ',')) {
            i += 1;
        }
        let num: String = chars[num_start..i].iter().filter(|&&c| c != ',').collect();
        if num.is_empty() {
            return None;
        }
        let rest: String = chars[i..].iter().take(3).collect();
        if rest.starts_with('-') || rest.starts_with('/') || rest.starts_with('年') {
            return None;
        }
        let unit = if rest.starts_with("万元") {
            "万元"
        } else if rest.starts_with('万') {
            "万"
        } else if rest.starts_with("亿元") {
            "亿元"
        } else if rest.starts_with('元') {
            "元"
        } else if rest.to_ascii_lowercase().starts_with('k') {
            "k"
        } else if rest.to_ascii_lowercase().starts_with('m') {
            "m"
        } else {
            ""
        };
        if unit.is_empty() && num.len() < 3 {
            return None;
        }
        let raw = format!("{num}{unit}");
        let norm = format!("{num}{}", unit.trim_end_matches('元')).to_ascii_lowercase();
        Some((raw, norm))
    };
    for line in text.lines() {
        let lc = line.to_lowercase();
        for &kw in KEYS {
            for (pos, _) in lc.match_indices(kw) {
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
                for cue in [
                    "调整为", "调整至", "核定为", "变更为", "上调至", "下调至", "改为", "增至", "降至",
                ] {
                    if let Some(p) = clause.rfind(cue) {
                        let after = &clause[p + cue.len()..];
                        if let Some(new_v) = parse_first(after) {
                            let old_v = parse_first(&clause[..p]).filter(|o| o.1 != new_v.1);
                            return Some((new_v, old_v));
                        }
                    }
                }
                if let Some(v) = parse_first(clause) {
                    return Some((v, None));
                }
            }
        }
    }
    None
}

fn parse_owner_value(text: &str) -> Option<((String, String), Option<(String, String)>)> {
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
    for line in text.lines() {
        let lc = line.to_lowercase();
        for &kw in KEYS {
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
                            return Some((new_p, old_p));
                        }
                    }
                }
                if let Some(v) = first {
                    return Some((v, None));
                }
            }
        }
    }
    None
}

fn parse_deadline_value(text: &str) -> Option<((String, String), Option<(String, String)>)> {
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
    for line in text.lines() {
        let sent = line.trim();
        if !KEYS.iter().any(|k| sent.contains(k)) {
            continue;
        }
        for cue in ["延期至", "推迟至", "顺延至", "调整至", "调整为", "变更为", "改为"] {
            if let Some(p) = sent.find(cue) {
                let after = &sent[p + cue.len()..];
                if let Some(new_d) = find_date(after) {
                    let old_d = find_date(&sent[..p]).filter(|o| o.1 != new_d.1);
                    return Some((new_d, old_d));
                }
            }
        }
        if let Some(d) = find_date(sent) {
            return Some((d, None));
        }
    }
    None
}

#[derive(Clone)]
struct ExtractedFacet<'a> {
    rec: &'a IntelEvidenceRecord,
    subject: String,
    subject_lc: String,
    dimension: &'static str,
    raw_value: String,
    norm_value: String,
    inline_old: Option<(String, String)>,
    retracted: bool,
    superseding: bool,
    excerpt: String,
}

/// Detects chronological decision evolutions, retractions, and contradictions across retrieved
/// KG nodes and cross-modal evidence. Returns `(evolutions, superseded_old_to_new_id)`.
pub(crate) fn detect_decision_evolutions(
    records: &[IntelEvidenceRecord],
) -> (Vec<DecisionEvolution>, BTreeMap<String, String>) {
    // Pre-compute canonical subjects and count group sizes so unrelated single-doc long notes
    // without any inline transition/retraction cue skip expensive multi-facet parsing.
    let mut resolved: Vec<(&IntelEvidenceRecord, String, String)> = Vec::with_capacity(records.len());
    let mut subject_counts: BTreeMap<String, usize> = BTreeMap::new();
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
        let subject_lc = subject.to_lowercase();
        *subject_counts.entry(subject_lc.clone()).or_default() += 1;
        resolved.push((rec, subject, subject_lc));
    }

    let mut facets: Vec<ExtractedFacet<'_>> = Vec::new();
    for (rec, subject, subject_lc) in resolved {
        let body_clipped: String = rec.body.chars().take(1200).collect();
        let combined = format!("{}\n{}", rec.title, body_clipped);
        let multi_rec = subject_counts.get(&subject_lc).copied().unwrap_or(0) >= 2;
        let retracted = has_retraction_cue(&combined);
        let superseding = has_supersession_cue(&combined);
        if !multi_rec && !superseding && !retracted {
            continue;
        }
        let excerpt: String = body_clipped.trim().chars().take(180).collect();

        if let Some(((raw, norm), inline_old)) = parse_budget_value(&combined) {
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                subject_lc: subject_lc.clone(),
                dimension: "预算金额",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                retracted,
                superseding,
                excerpt: excerpt.clone(),
            });
        }
        if let Some(((raw, norm), inline_old)) = parse_owner_value(&combined) {
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                subject_lc: subject_lc.clone(),
                dimension: "负责人",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                retracted,
                superseding,
                excerpt: excerpt.clone(),
            });
        }
        if let Some(((raw, norm), inline_old)) = parse_deadline_value(&combined) {
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                subject_lc: subject_lc.clone(),
                dimension: "交付排期",
                raw_value: raw,
                norm_value: norm,
                inline_old,
                retracted,
                superseding,
                excerpt: excerpt.clone(),
            });
        }
        for line in rec.body.lines().chain(std::iter::once(rec.title.as_str())) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(((raw, norm), inline_old)) = extract_decision_choice_claim(trimmed) {
                facets.push(ExtractedFacet {
                    rec,
                    subject: subject.clone(),
                    subject_lc: subject_lc.clone(),
                    dimension: "方案选型",
                    raw_value: raw,
                    norm_value: norm,
                    inline_old,
                    retracted: has_retraction_cue(trimmed) || retracted,
                    superseding: has_supersession_cue(trimmed) || superseding,
                    excerpt: trimmed.chars().take(180).collect(),
                });
                break;
            }
        }
        // Pure retraction record without a replacement choice (e.g. "已取消原定XX计划")
        if retracted
            && !facets
                .iter()
                .any(|f| f.rec.id == rec.id && f.dimension == "方案选型")
        {
            facets.push(ExtractedFacet {
                rec,
                subject: subject.clone(),
                subject_lc: subject_lc.clone(),
                dimension: "方案选型",
                raw_value: "已取消/撤回".into(),
                norm_value: "__retracted__".into(),
                inline_old: None,
                retracted: true,
                superseding: true,
                excerpt,
            });
        }
    }

    let mut groups: BTreeMap<(String, &'static str), Vec<ExtractedFacet<'_>>> = BTreeMap::new();
    for f in facets {
        groups
            .entry((f.subject_lc.clone(), f.dimension))
            .or_default()
            .push(f);
    }

    let mut evolutions: Vec<DecisionEvolution> = Vec::new();
    let mut superseded_map: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_keys: BTreeSet<(String, String, String)> = BTreeSet::new();

    for ((_, dimension), mut list) in groups {
        list.sort_by(|a, b| {
            a.rec
                .timestamp_ms
                .cmp(&b.rec.timestamp_ms)
                .then_with(|| a.rec.occurred_date.cmp(&b.rec.occurred_date))
                .then_with(|| a.superseding.cmp(&b.superseding))
                .then_with(|| a.rec.id.cmp(&b.rec.id))
        });

        let newest = list.last().unwrap();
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
                newest.subject_lc.clone(),
                dimension.to_owned(),
                newest.norm_value.clone(),
            );
            if !seen_keys.insert(dedup_key) {
                continue;
            }
            let old_date_s = older.rec.occurred_date.as_deref().unwrap_or("早期记录");
            let new_date_s = newest.rec.occurred_date.as_deref().unwrap_or("最新记录");
            let summary = match status {
                "retracted" => format!(
                    "「{}」{}已撤回/取消：{} 原定「{}」，{} 更新为「{}」（以最新记录为准）。",
                    newest.subject, dimension, old_date_s, older.raw_value, new_date_s, newest.raw_value
                ),
                "superseded" => format!(
                    "「{}」{}发生演进：{} 为「{}」，{} 更新为「{}」（以最新记录为准）。",
                    newest.subject, dimension, old_date_s, older.raw_value, new_date_s, newest.raw_value
                ),
                _ => format!(
                    "「{}」{}存在多源冲突：「{}」与「{}」（时间相近，请核实以哪份为准）。",
                    newest.subject, dimension, older.raw_value, newest.raw_value
                ),
            };
            evolutions.push(DecisionEvolution {
                subject: newest.subject.clone(),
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
                newest.subject_lc.clone(),
                dimension.to_owned(),
                newest.norm_value.clone(),
            );
            if !seen_keys.insert(dedup_key) {
                continue;
            }
            let new_date_s = newest.rec.occurred_date.as_deref().unwrap_or("最新记录");
            evolutions.push(DecisionEvolution {
                subject: newest.subject.clone(),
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
                    newest.subject, dimension, old_raw, new_date_s, newest.raw_value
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

fn extract_commitment_owner(sentence: &str) -> Option<String> {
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
    // Pattern 2: "由XXX负责" / "XXX负责" / "XXX承诺" / "XXX需要"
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
                if ["负责", "跟进", "提交", "发送", "完成", "确认", "牵头", "输出", "整理"]
                    .iter()
                    .any(|v| rest.starts_with(v))
                {
                    return Some(cand);
                }
            }
        }
    }
    for cue in ["负责", "承诺", "答应", "将在"] {
        if let Some(pos) = sentence.find(cue) {
            let before = &sentence[..pos];
            let seg = before
                .rsplit(['，', ',', '。', '；', ';', '：', ':', ' ', '\t', '、'])
                .next()
                .unwrap_or("")
                .trim();
            let chars: Vec<char> = seg.chars().collect();
            if (2..=3).contains(&chars.len())
                && chars.iter().all(|&c| crate::kb_index::is_han(c))
                && !matches!(
                    seg,
                    "项目" | "系统" | "团队" | "部门" | "我们" | "后续" | "相关" | "需要" | "目前"
                )
            {
                return Some(seg.to_owned());
            }
        }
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
        "已完成", "已经完成", "已发送", "已经发了", "已提交", "已交付", "已关闭", "已解决",
        "已签字验收", "已通过", "已确认完成", "已取消", "不再需要", "不需要", "无需", "不用",
        "作废", "completed", "already sent", "already done", "cancelled", "no longer needed",
    ];
    if DONE_OR_CANCEL.iter().any(|k| lc.contains(k)) {
        return true;
    }
    const HYPOTHETICAL: &[&str] = &["如果", "假如", "万一", "假设", "倘若", "maybe", "if we"];
    HYPOTHETICAL.iter().any(|k| lc.contains(k))
}

fn is_completion_or_cancel_statement(sent: &str) -> bool {
    let lc = sent.to_lowercase();
    [
        "已完成", "已经完成", "已发送", "已经发给", "已经发送", "已提交", "已交付", "已关闭",
        "已签字验收", "已验收通过", "已确认完", "已取消", "不再需要", "completed", "done",
        "delivered", "already sent", "cancelled",
    ]
    .iter()
    .any(|k| lc.contains(k))
}

fn extract_sentence_commitments(rec: &IntelEvidenceRecord) -> Vec<(String, String, f32)> {
    let mut found = Vec::new();
    // Tier 1: Structured open todo entry
    if rec.kind == "todo" {
        if rec.todo_status.as_deref() != Some("done") && !is_rejected_non_commitment(&rec.title) {
            let quote = if rec.body.trim().is_empty() {
                rec.title.clone()
            } else {
                format!("{} — {}", rec.title, rec.body.chars().take(120).collect::<String>())
            };
            found.push((rec.title.clone(), quote, 0.98));
        }
        return found;
    }

    const EXPLICIT_MARKERS: &[&str] = &[
        "- [ ] ", "* [ ] ", "[ ] ", "待办：", "待办:", "待跟进：", "待跟进:", "行动项：",
        "行动项:", "TODO:", "TODO：", "Action:", "Action：", "Follow-up:",
    ];
    const VERBAL_CUES: &[&str] = &[
        "前完成", "前提交", "前发送", "前发给", "前确认", "前输出", "前交付", "前对齐",
        "前同步", "前给到", "前整理", "前补齐", "负责跟进", "承诺", "答应", "待确认",
        "待审批", "需要尽快", "需尽快", "必须完成", "will send", "will deliver",
        "need to complete", "needs to finalize", "action item",
    ];

    let mut seen_lines: BTreeSet<&str> = BTreeSet::new();
    for line in rec.body.lines() {
        let trimmed = line.trim();
        if trimmed.chars().count() < 5 || !seen_lines.insert(trimmed) {
            continue;
        }
        // Tier 2: Explicit checklist / action markers (strip marker, check not done)
        let mut matched_marker = false;
        for &m in EXPLICIT_MARKERS {
            if let Some(rest) = trimmed.strip_prefix(m) {
                let clean = rest.trim();
                if clean.chars().count() >= 4 && !is_rejected_non_commitment(clean) {
                    found.push((
                        clean.chars().take(140).collect(),
                        trimmed.chars().take(180).collect(),
                        0.92,
                    ));
                }
                matched_marker = true;
                break;
            }
        }
        if matched_marker {
            continue;
        }
        // Tier 3: Split into sentences and match high-precision verbal/written commitment cues
        for sent in trimmed.split(['。', '；', ';', '！', '!']) {
            let s = sent.trim();
            if s.chars().count() < 6 || is_rejected_non_commitment(s) {
                continue;
            }
            let s_lc = s.to_lowercase();
            if VERBAL_CUES.iter().any(|c| s_lc.contains(c)) {
                found.push((
                    s.chars().take(140).collect(),
                    s.chars().take(180).collect(),
                    0.82,
                ));
            }
        }
    }
    found
}

/// Extracts strictly grounded open commitments from retrieved records and reconciles them against
/// newer completion/cancellation statements across records (zero hallucination).
pub(crate) fn extract_open_commitments(
    records: &[IntelEvidenceRecord],
    exclude_historical: bool,
    ref_now_ms: i64,
    max_items: usize,
) -> Vec<OpenCommitment> {
    if records.is_empty() || max_items == 0 {
        return Vec::new();
    }

    // Collect completion/cancellation statements with their timestamps & dates for closure reconciliation.
    let mut closures: Vec<(i64, Option<String>, BTreeSet<String>)> = Vec::new();
    for rec in records {
        for line in rec.body.lines().chain(std::iter::once(rec.title.as_str())) {
            for sent in line.split(['。', '；', ';', '！', '!']) {
                if is_completion_or_cancel_statement(sent) {
                    let (bg, asc) = extract_terms(sent);
                    let mut terms = bg;
                    terms.extend(asc);
                    if !terms.is_empty() {
                        closures.push((rec.timestamp_ms, rec.occurred_date.clone(), terms));
                    }
                }
            }
        }
    }

    let mut out: Vec<OpenCommitment> = Vec::new();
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

        for (idx, (text, quote, conf)) in extract_sentence_commitments(rec).into_iter().enumerate()
        {
            // Closure reconciliation: check if a chronologically newer record closed this item.
            let (c_bg, c_asc) = extract_terms(&text);
            let mut c_terms = c_bg;
            c_terms.extend(c_asc);
            let closed = !c_terms.is_empty()
                && closures.iter().any(|(close_ms, close_date, close_terms)| {
                    let is_later = *close_ms > rec.timestamp_ms
                        || (close_date.is_some()
                            && rec.occurred_date.is_some()
                            && close_date > &rec.occurred_date);
                    is_later && {
                        let overlap = c_terms.intersection(close_terms).count();
                        overlap >= 2 && overlap * 2 >= c_terms.len().min(6)
                    }
                });
            if closed {
                continue;
            }

            let norm_key: String = text
                .to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric() || crate::kb_index::is_han(*c))
                .take(36)
                .collect();
            if norm_key.is_empty() || !seen_norm.insert(norm_key) {
                continue;
            }

            let owner = extract_commitment_owner(&text);
            let due_hint = extract_due_hint(&text);
            out.push(OpenCommitment {
                id: format!("commit:{}:{idx}", rec.id),
                text,
                owner,
                due_hint,
                subject: subject.clone(),
                source_id: rec.id.clone(),
                source_label: rec.source_label.clone(),
                modality: rec.modality.clone(),
                occurred_date: rec.occurred_date.clone(),
                evidence_quote: quote,
                confidence: conf,
            });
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
}
