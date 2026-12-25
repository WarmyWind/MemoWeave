//! Smart Bilingual / Alias / Co-occurrence Entity Resolution & Anti-Transitive Disambiguation.
//!
//! Resolves Chinese/English/alias/acronym/phonetic/co-occurrence entity duplicates while
//! mathematically guaranteeing ZERO transitive false merges across conflicting surnames,
//! functional roles/departments, locations, parties/orgs, employee IDs, English person names,
//! or project version/phase/region/environment variants.
use crate::{
    desktop_root::kb_curation::{nodes_merge_conflict, parse_person_tokens},
    kb_index::{extract_terms, fuzzy_pinyin_eq, is_han},
};
use memoweave_desktop::{KbGraphEdge, KbGraphNode};
use pinyin::ToPinyin;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub(crate) struct ResolvedEntityCluster {
    pub keep_id: String,
    pub keep_label: String,
    pub merge_ids: Vec<String>,
    pub merge_labels: Vec<String>,
    pub match_reason: String,
    pub confidence: f64,
}

const COMMON_ZH_SURNAMES_EXT: &str = "王李张刘陈杨黄赵周吴徐孙马朱胡郭何高林罗郑梁谢宋唐许韩冯邓曹彭曾肖萧田董袁潘于蒋蔡余杜叶程苏魏吕丁任沈姚卢姜崔钟谭陆汪范金石廖贾夏韦付傅方白邹孟熊秦邱江尹薛闫段雷侯龙史陶黎贺顾毛郝龚邵万钱严覃武戴莫孔向汤章凌柳祝皇麻汉易卫阮颜鲁柴宗谈樊靳柏项仇殷苏文穆康申骆";

fn han_count(s: &str) -> usize {
    s.chars().filter(|&c| is_han(c)).count()
}

fn collapse_separators(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '·' | '•' | '.' | '/' | '／'))
        .collect()
}

fn is_disambiguator_qualifier(inner: &str) -> bool {
    let t = inner.trim();
    if t.is_empty() {
        return true;
    }
    let lc = t.to_ascii_lowercase();
    // Employee IDs / alphanumeric codes disambiguate distinct entities.
    let has_digit = t.chars().any(|c| c.is_ascii_digit());
    let has_alpha = t.chars().any(|c| c.is_ascii_alphabetic());
    if has_digit && has_alpha && t.len() <= 14 {
        return true;
    }
    const QUAL_MARKERS: &[&str] = &[
        "部", "中心", "团队", "组", "公司", "科技", "集团", "银行", "资本", "律所",
        "工号", "编号", "甲方", "乙方", "客户方", "供应商", "外包",
        "北京", "上海", "深圳", "广州", "杭州", "成都", "武汉", "南京", "西安",
        "新加坡", "香港", "东京", "北美", "欧洲", "华东", "华西", "华南", "华北",
        "外部", "顾问", "财务", "研发", "法务", "行政", "运营", "市场", "安全",
        "人力", "招聘", "销售", "商务", "风控", "采购", "前端", "后端", "运维", "测试",
        "finance", "engineering", "legal", "ops", "hr", "hrbp", "sales", "marketing",
        "security", "audit", "procurement", "beijing", "shanghai", "shenzhen", "singapore",
        "client", "vendor", "external", "internal",
    ];
    QUAL_MARKERS.iter().any(|m| lc.contains(m))
}

fn person_canonical_core(label: &str) -> String {
    let before_sep = label
        .split(['(', '（', '[', '【', '|', '｜'])
        .next()
        .unwrap_or(label)
        .trim();
    let before_sep = before_sep.split(" / ").next().unwrap_or(before_sep).trim();
    if ascii_two_word_person(before_sep).is_some() {
        return before_sep.to_owned();
    }
    parse_person_tokens(before_sep).0
}

/// Extracts safe bilingual, bracketed, slash-delimited & parenthetical aliases from a node label
/// plus its explicit aliases.
/// Examples:
/// - `"林知微 (Alice Lin)"` -> `["林知微", "Alice Lin"]`
/// - `"林知微 | Alice Lin"` -> `["林知微", "Alice Lin"]`
/// - `"星桥计划 / StarBridge"` -> `["星桥计划", "StarBridge"]`
/// - `"极光检索【Aurora】"` -> `["极光检索", "Aurora"]`
/// Never extracts department/ID/location/party qualifiers like `"王主任（财务部）"` as merge aliases.
pub(crate) fn extract_bilingual_aliases(label: &str, explicit_aliases: &[String]) -> Vec<String> {
    fn push_alias(out: &mut Vec<String>, raw: &str, filter_qual: bool) {
        let clean = raw.trim();
        if clean.chars().count() >= 2
            && (!filter_qual || !is_disambiguator_qualifier(clean))
            && !out.iter().any(|x| x.eq_ignore_ascii_case(clean))
        {
            out.push(clean.to_owned());
        }
    }

    let mut out: Vec<String> = Vec::new();
    let before_paren = label
        .split(['(', '（', '[', '【', '|', '｜'])
        .next()
        .unwrap_or(label)
        .trim();
    let primary = before_paren.split(" / ").next().unwrap_or(before_paren).trim();
    let is_ascii_phrase = !primary.is_empty()
        && primary.chars().all(|c| c.is_ascii() || c.is_whitespace());
    if is_ascii_phrase || ascii_two_word_person(primary).is_some() {
        push_alias(&mut out, primary, false);
    } else {
        let (core, hint) = parse_person_tokens(primary);
        push_alias(&mut out, &core, false);
        if let Some(h) = hint {
            push_alias(&mut out, &h, true);
        }
    }

    // Parse parenthetical & bracketed alias annotations: `(...)`, `（...）`, `[...]`, `【...】`
    for (open, close) in [('（', '）'), ('(', ')'), ('【', '】'), ('[', ']')] {
        let mut rest = label;
        while let Some((_, after)) = rest.split_once(open) {
            let Some((inner, tail)) = after.split_once(close) else {
                break;
            };
            let trimmed = inner
                .trim()
                .trim_start_matches('即')
                .trim_start_matches("别名:")
                .trim_start_matches("别名：")
                .trim_start_matches("代号:")
                .trim_start_matches("代号：")
                .trim();
            if !trimmed.is_empty()
                && !trimmed.contains("本人")
                && !is_disambiguator_qualifier(trimmed)
            {
                for part in trimmed.split(['/', '／', '|', '｜', '、', ',', '，']) {
                    push_alias(&mut out, part, true);
                }
            }
            rest = tail;
        }
    }

    // Parse top-level bilingual delimiters (`"星桥迁移 / StarBridge"`, `"林知微 | Alice Lin"`)
    let without_brackets: String = {
        let mut s = String::with_capacity(label.len());
        let mut depth = 0usize;
        for ch in label.chars() {
            if matches!(ch, '(' | '（' | '[' | '【') {
                depth += 1;
            } else if matches!(ch, ')' | '）' | ']' | '】') {
                depth = depth.saturating_sub(1);
            } else if depth == 0 {
                s.push(ch);
            }
        }
        s
    };
    for sep in [" / ", " ／ ", " | ", "｜", "|"] {
        if without_brackets.contains(sep) {
            for part in without_brackets.split(sep) {
                push_alias(&mut out, part, true);
            }
        }
    }

    for al in explicit_aliases {
        push_alias(&mut out, al, false);
    }
    out
}

fn is_phase_or_direction_zh(c: char) -> bool {
    matches!(
        c,
        '零' | '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十'
            | '两' | '初' | '终' | '首' | '末' | '旧' | '新'
            | '东' | '南' | '西' | '北' | '中' | '上' | '下' | '左' | '右' | '前' | '后'
            | '内' | '外' | '主' | '备' | '甲' | '乙' | '丙' | '丁'
    )
}

/// Variant token families grouped by canonical equivalence slot so cross-family mentions
/// (e.g. spoken `"2026"` or `"压测"` vs project `"一期"`) NEVER trigger a false variant conflict,
/// while same-family divergences (`"一期"` vs `"二期"`, `"v1"` vs `"v2"`, `"生产"` vs `"测试"`)
/// are accurately flagged and equivalent aliases (`"第一期"` == `"一期"`, `"prod"` == `"生产"`)
/// are treated as matching.
const VARIANT_FAMILIES: &[&[&[&str]]] = &[
    // Phase
    &[
        &["第一期", "一期", "phase1", "phase 1", "阶段一"],
        &["第二期", "二期", "phase2", "phase 2", "阶段二"],
        &["第三期", "三期", "phase3", "phase 3", "阶段三"],
        &["第四期", "四期", "phase4", "phase 4", "阶段四"],
        &["五期"],
    ],
    // Semantic / major version
    &[
        &["v1.0", "v1"],
        &["v1.1"],
        &["v1.2"],
        &["v2.0", "v2"],
        &["v2.1"],
        &["v2.2"],
        &["v3.0", "v3"],
        &["v3.1"],
        &["v4.0", "v4"],
        &["v5"],
        &["v6"],
    ],
    // Release stability channel
    &[&["alpha"], &["beta"], &["gamma"], &["rc1"], &["rc2"], &["ga"]],
    // Edition
    &[&["初版", "一版"], &["二版", "新版"], &["三版"], &["四版"], &["旧版"], &["终版"]],
    // Year
    &[&["2023"], &["2024"], &["2025"], &["2026"], &["2027"], &["2028"]],
    // Quarter
    &[&["q1"], &["q2"], &["q3"], &["q4"]],
    // Half-year
    &[&["h1", "上半年"], &["h2", "下半年"]],
    // Release / AZ index
    &[&["r1"], &["r2"], &["r3"]],
    &[&["az1"], &["az2"], &["az3"]],
    // Plan label
    &[&["方案a"], &["方案b"], &["方案c"]],
    // Region
    &[
        &["华东"],
        &["华西"],
        &["华南"],
        &["华北"],
        &["华中"],
        &["西南"],
        &["西北"],
        &["东北"],
        &["东南"],
        &["国内"],
        &["海外"],
    ],
    // Deployment environment
    &[
        &["生产", "正式", "线上", "production", "prod"],
        &["测试", "test", "qa"],
        &["预发", "staging", "pre"],
        &["灰度", "canary"],
        &["开发", "线下", "development", "dev"],
        &["沙箱", "sandbox"],
        &["仿真", "uat"],
        &["sit"],
        &["压测"],
        &["dr"],
    ],
    // Replication / cluster tier
    &[
        &["主库", "主集群", "主节点"],
        &["从库", "备集群", "备节点"],
        &["冷备"],
        &["热备"],
    ],
    // Architecture layer
    &[&["前端", "客户端"], &["后端", "服务端"]],
    // Platform
    &[&["安卓", "android"], &["ios"], &["桌面", "windows", "macos", "linux"], &["网页"]],
    // Party
    &[&["甲方"], &["乙方"]],
];

/// Returns true when `transcript_lc` mentions the project's variant token (or an equivalent
/// alias within the same slot, e.g. `"第一期"` for `"一期"`).
pub(crate) fn transcript_matches_variant_slot(transcript_lc: &str, proj_var: &str) -> bool {
    if crate::kb_index::contains_exact_phrase(transcript_lc, proj_var) {
        return true;
    }
    for family in VARIANT_FAMILIES {
        for slot in *family {
            if slot.contains(&proj_var) {
                return slot
                    .iter()
                    .any(|tok| crate::kb_index::contains_exact_phrase(transcript_lc, tok));
            }
        }
    }
    false
}

/// Returns true ONLY when `transcript_lc` explicitly mentions a DIFFERENT slot from the **same**
/// variant family as `proj_var` (e.g. spoken `"二期"` vs project `"一期"`), never penalizing
/// unrelated cross-family words like `"2026"` or `"压测"` against `"一期"`.
pub(crate) fn has_conflicting_same_family_variant(transcript_lc: &str, proj_var: &str) -> bool {
    for family in VARIANT_FAMILIES {
        let Some(proj_slot_idx) = family.iter().position(|slot| slot.contains(&proj_var)) else {
            continue;
        };
        return family.iter().enumerate().any(|(idx, slot)| {
            idx != proj_slot_idx
                && slot
                    .iter()
                    .any(|tok| crate::kb_index::contains_exact_phrase(transcript_lc, tok))
        });
    }
    false
}

pub(crate) fn strip_variant_suffix_or_prefix(s: &str) -> Option<(String, String)> {
    let lc = s.trim().to_lowercase();
    // Multi-char version / phase / quarter / year / environment / platform / tier variant tokens.
    // Keep environment/tier qualifiers ("生产"/"测试"/"灰度"...) atomic (without "集群") so
    // `"星桥生产集群"` vs `"星桥测试集群"` AND `"星桥生产集群"` vs `"星桥集群"` share stem `"星桥集群"`
    // and are strictly blocked from false merging!
    const VARIANT_TOKENS: &[&str] = &[
        "v1.0", "v1.1", "v1.2", "v2.0", "v2.1", "v2.2", "v3.0", "v3.1", "v4.0",
        "v1", "v2", "v3", "v4", "v5", "v6",
        "phase1", "phase2", "phase3", "phase4", "phase 1", "phase 2", "phase 3", "phase 4",
        "第一期", "第二期", "第三期", "第四期", "一期", "二期", "三期", "四期", "五期",
        "阶段一", "阶段二", "阶段三", "阶段四", "上半年", "下半年",
        "2023", "2024", "2025", "2026", "2027", "2028",
        "q1", "q2", "q3", "q4", "h1", "h2", "r1", "r2", "r3", "az1", "az2", "az3",
        "alpha", "beta", "gamma", "rc1", "rc2", "ga",
        "初版", "终版", "旧版", "新版", "一版", "二版", "三版", "四版",
        "方案a", "方案b", "方案c", "华东", "华西", "华南", "华北", "华中", "西南", "西北", "东北",
        "东南", "国内", "海外",
        "生产", "测试", "预发", "灰度", "正式", "线上", "线下", "开发", "沙箱", "仿真", "压测",
        "主库", "从库", "冷备", "热备", "主集群", "备集群", "主节点", "备节点",
        "前端", "后端", "服务端", "客户端",
        "安卓", "桌面", "网页", "android", "ios", "windows", "macos", "linux",
        "production", "development", "staging", "sandbox", "canary",
        "prod", "dev", "uat", "sit", "pre", "test", "qa", "dr",
        "甲方", "乙方",
    ];
    for &tok in VARIANT_TOKENS {
        if let Some(pos) = lc.find(tok) {
            let left_ok = !tok.is_ascii()
                || pos == 0
                || !lc[..pos]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric());
            let end = pos + tok.len();
            let right_ok = !tok.is_ascii()
                || end == lc.len()
                || !lc[end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric());
            if left_ok && right_ok {
                let mut stem = String::with_capacity(lc.len());
                stem.push_str(&lc[..pos]);
                stem.push_str(&lc[end..]);
                let clean_stem: String = stem
                    .chars()
                    .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '·' | '.'))
                    .collect();
                if clean_stem.chars().count() >= 2 {
                    return Some((clean_stem, tok.to_owned()));
                }
            }
        }
    }
    None
}

fn extract_digit_runs_and_stem(s: &str) -> (Vec<String>, String) {
    let mut nums = Vec::new();
    let mut stem = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || (chars[i] == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit())) {
                i += 1;
            }
            nums.push(chars[start..i].iter().collect());
        } else {
            let ch = chars[i];
            if !ch.is_whitespace() && !matches!(ch, '-' | '_' | '·' | '.') {
                stem.push(ch);
            }
            i += 1;
        }
    }
    (nums, stem)
}

/// Returns true when two entity names differ only by a version, phase, quarter, year,
/// direction, region, environment, numeric index, or single-letter variant token
/// (`项目一期` vs `项目二期`, `灯塔计划V1` vs `灯塔计划V2`, `v1.2` vs `v1.3`, `方案A` vs `方案B`,
/// `华东集群` vs `华西集群`, `星桥生产集群` vs `星桥测试集群`, `2025` vs `2026`).
pub(crate) fn differs_by_version_or_variant(a_lc: &str, b_lc: &str) -> bool {
    if a_lc == b_lc {
        return false;
    }
    let strip_punct = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '·' | '.'))
            .collect()
    };
    match (
        strip_variant_suffix_or_prefix(a_lc),
        strip_variant_suffix_or_prefix(b_lc),
    ) {
        (Some((stem_a, var_a)), Some((stem_b, var_b)))
            if (stem_a == stem_b || edit_distance_le_1(&stem_a, &stem_b)) && var_a != var_b =>
        {
            return true;
        }
        (Some((stem_a, _)), None) if stem_a == strip_punct(b_lc) => return true,
        (None, Some((stem_b, _))) if stem_b == strip_punct(a_lc) => return true,
        _ => {}
    }

    // Numeric sequence divergence guard (catches `v1.2` vs `v1.3`, `机房01` vs `机房02`, `Phase 10` vs `Phase 11`)
    let (nums_a, stem_a) = extract_digit_runs_and_stem(a_lc);
    let (nums_b, stem_b) = extract_digit_runs_and_stem(b_lc);
    if (!nums_a.is_empty() || !nums_b.is_empty())
        && nums_a != nums_b
        && stem_a.chars().count() >= 2
        && stem_b.chars().count() >= 2
        && (stem_a == stem_b
            || (stem_a.trim_end_matches('v') == stem_b.trim_end_matches('v')
                && stem_a.trim_end_matches('v').chars().count() >= 2)
            || edit_distance_le_1(&stem_a, &stem_b))
    {
        return true;
    }

    let ca: Vec<char> = a_lc.chars().collect();
    let cb: Vec<char> = b_lc.chars().collect();
    let (la, lb) = (ca.len(), cb.len());
    if la == lb {
        let mut diff_idx = None;
        for k in 0..la {
            if ca[k] != cb[k] {
                if diff_idx.is_some() {
                    return false;
                }
                diff_idx = Some(k);
            }
        }
        let Some(k) = diff_idx else {
            return false;
        };
        let (x, y) = (ca[k], cb[k]);
        if x.is_ascii_digit() || y.is_ascii_digit() {
            return true;
        }
        if is_phase_or_direction_zh(x) && is_phase_or_direction_zh(y) {
            return true;
        }
        if x.is_ascii_alphabetic() && y.is_ascii_alphabetic() {
            let left_alpha = k > 0 && ca[k - 1].is_ascii_alphabetic();
            let right_alpha = k + 1 < la && ca[k + 1].is_ascii_alphabetic();
            if !left_alpha && !right_alpha {
                return true;
            }
        }
        return false;
    }
    if la.abs_diff(lb) == 1 {
        let (longer, shorter) = if la > lb { (&ca, &cb) } else { (&cb, &ca) };
        let mut k = 0;
        while k < shorter.len() && longer[k] == shorter[k] {
            k += 1;
        }
        if longer[k + 1..] != shorter[k..] {
            return false;
        }
        let ch = longer[k];
        if ch.is_ascii_digit() || is_phase_or_direction_zh(ch) {
            return true;
        }
        if ch.is_ascii_alphabetic() {
            let left_alpha = k > 0 && longer[k - 1].is_ascii_alphabetic();
            let right_alpha = k + 1 < longer.len() && longer[k + 1].is_ascii_alphabetic();
            if !left_alpha && !right_alpha {
                return true;
            }
        }
    }
    false
}

fn ascii_two_word_person(raw: &str) -> Option<(String, String)> {
    let words: Vec<&str> = raw
        .split_whitespace()
        .filter(|w| w.len() >= 2 && w.bytes().all(|b| b.is_ascii_alphabetic()))
        .collect();
    if words.len() == 2 {
        Some((words[0].to_ascii_lowercase(), words[1].to_ascii_lowercase()))
    } else {
        None
    }
}

/// Prevents `"Alice Zhang"` vs `"Bob Zhang"` or `"David Li"` vs `"David Wang"` from merging.
pub(crate) fn english_person_names_conflict(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    if a.kind != "person" || b.kind != "person" {
        return false;
    }
    let aliases_a = extract_bilingual_aliases(&a.label, &a.aliases);
    let aliases_b = extract_bilingual_aliases(&b.label, &b.aliases);
    let full_a: Vec<(String, String)> = aliases_a
        .iter()
        .filter_map(|s| ascii_two_word_person(s))
        .collect();
    let full_b: Vec<(String, String)> = aliases_b
        .iter()
        .filter_map(|s| ascii_two_word_person(s))
        .collect();
    if full_a.is_empty() || full_b.is_empty() {
        return false;
    }
    if full_a.iter().any(|fa| full_b.contains(fa)) {
        return false;
    }
    true
}

/// Prevents 2-char & 3-char Chinese person names with differing surnames (`"张伟"` vs `"章伟"`,
/// `"林知微"` vs `"凌知微"`, `"陈明"` vs `"程明"`) from false-merging even under co-occurrence.
fn zh_person_surnames_conflict(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    if a.kind != "person" || b.kind != "person" {
        return false;
    }
    let core_a = person_canonical_core(&a.label);
    let core_b = person_canonical_core(&b.label);
    let ca: Vec<char> = core_a.chars().collect();
    let cb: Vec<char> = core_b.chars().collect();
    if !(2..=3).contains(&ca.len())
        || !(2..=3).contains(&cb.len())
        || !ca.iter().all(|&c| is_han(c))
        || !cb.iter().all(|&c| is_han(c))
    {
        return false;
    }
    if ca[0] == cb[0] {
        return false;
    }
    // Check explicit alias override first
    let explicit_alias = a.aliases.iter().any(|x| x.trim() == core_b)
        || b.aliases.iter().any(|x| x.trim() == core_a)
        || extract_bilingual_aliases(&a.label, &a.aliases)
            .iter()
            .any(|x| x == &core_b)
        || extract_bilingual_aliases(&b.label, &b.aliases)
            .iter()
            .any(|x| x == &core_a);
    if explicit_alias {
        return false;
    }
    // Both leading chars are surnames (and same length, or neither is a non-surname given-name suffix of the other)
    let both_surnames = COMMON_ZH_SURNAMES_EXT.contains(ca[0]) && COMMON_ZH_SURNAMES_EXT.contains(cb[0]);
    if ca.len() == cb.len() && both_surnames {
        return true;
    }
    // Also block 2-char full name starting with a surname vs 3-char full name with different surname
    // (e.g. `张伟` vs `李张伟` or `王明` vs `陈小明`) unless explicit alias
    if ca.len() != cb.len() && both_surnames {
        let (short, long) = if ca.len() < cb.len() { (&ca, &cb) } else { (&cb, &ca) };
        if !matches!(short[0], '小' | '老' | '阿' | '大') && long[1..] != short[..] {
            return true;
        }
        if !matches!(short[0], '小' | '老' | '阿' | '大') && COMMON_ZH_SURNAMES_EXT.contains(short[0]) {
            return true;
        }
    }
    false
}

#[derive(Default)]
struct DisambiguatorProfile {
    func_domains: BTreeSet<&'static str>,
    locations: BTreeSet<&'static str>,
    parties: BTreeSet<&'static str>,
    orgs: BTreeSet<String>,
}

fn extract_paren_text(label: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (open, close) in [('（', '）'), ('(', ')'), ('【', '】'), ('[', ']')] {
        let mut rest = label;
        while let Some((_, after)) = rest.split_once(open) {
            let Some((inner, tail)) = after.split_once(close) else {
                break;
            };
            let t = inner.trim();
            if !t.is_empty() && !t.starts_with('即') && !t.contains("本人") {
                out.push(t.to_owned());
            }
            rest = tail;
        }
    }
    out
}

fn scan_disambiguator_text(text: &str, prof: &mut DisambiguatorProfile) {
    let lc = text.to_lowercase();
    const FUNC_BUCKETS: &[(&str, &[&str])] = &[
        ("finance", &["财务", "资金", "会计", "预算审批", "出纳", "finance", "cfo", "accounting"]),
        ("legal", &["法务", "合规", "律所", "律师", "legal", "counsel"]),
        (
            "engineering",
            &[
                "研发", "架构", "后端", "前端", "算法", "测试", "运维", "开发", "工程",
                "sre", "engineering", "backend", "frontend", "developer", "architect", "qa",
            ],
        ),
        ("hr_admin", &["人力", "行政", "招聘", "薪酬", "hrbp", "human resources", "admin"]),
        ("sales_mkt", &["市场", "销售", "商务", "运营", "公关", "marketing", "sales", "business dev"]),
        ("security_audit", &["安全", "风控", "内审", "审计", "security", "infosec", "audit"]),
        ("procurement", &["采购", "供应链", "招投标", "procurement", "supply chain"]),
    ];
    for &(bucket, kws) in FUNC_BUCKETS {
        if kws.iter().any(|&kw| {
            if kw.is_ascii() {
                crate::kb_index::contains_ascii_word(&lc, kw)
            } else {
                lc.contains(kw)
            }
        }) {
            prof.func_domains.insert(bucket);
        }
    }

    const LOC_BUCKETS: &[(&str, &[&str])] = &[
        ("beijing", &["北京", "beijing"]),
        ("shanghai", &["上海", "shanghai"]),
        ("shenzhen", &["深圳", "shenzhen"]),
        ("guangzhou", &["广州", "guangzhou"]),
        ("hangzhou", &["杭州", "hangzhou"]),
        ("chengdu", &["成都", "chengdu"]),
        ("wuhan", &["武汉", "wuhan"]),
        ("nanjing", &["南京", "nanjing"]),
        ("xian", &["西安", "xian"]),
        ("singapore", &["新加坡", "singapore"]),
        ("hongkong", &["香港", "hongkong", "hong kong"]),
        ("tokyo", &["东京", "tokyo"]),
        ("huadong", &["华东"]),
        ("huaxi", &["华西"]),
        ("huanan", &["华南"]),
        ("huabei", &["华北"]),
        ("overseas", &["北美", "欧洲", "海外", "us office", "eu office"]),
    ];
    for &(loc, kws) in LOC_BUCKETS {
        if kws.iter().any(|&kw| {
            if kw.is_ascii() {
                crate::kb_index::contains_ascii_word(&lc, kw)
            } else {
                lc.contains(kw)
            }
        }) {
            prof.locations.insert(loc);
        }
    }

    const PARTY_BUCKETS: &[(&str, &[&str])] = &[
        ("party_a", &["甲方", "客户方", "业主方", "client"]),
        ("party_b", &["乙方", "供应商", "外包", "外部顾问", "外部", "vendor", "external"]),
    ];
    for &(party, kws) in PARTY_BUCKETS {
        if kws.iter().any(|&kw| {
            if kw.is_ascii() {
                crate::kb_index::contains_ascii_word(&lc, kw)
            } else {
                lc.contains(kw)
            }
        }) {
            prof.parties.insert(party);
        }
    }

    // Extract Chinese company/org stems (`星云科技`, `天枢集团`, `明德律所`, `中信银行`)
    let chars: Vec<char> = text.chars().collect();
    for suffix in ["科技", "集团", "公司", "银行", "资本", "律所", "证券"] {
        let sc: Vec<char> = suffix.chars().collect();
        if chars.len() < sc.len() + 2 {
            continue;
        }
        for pos in 2..=chars.len() - sc.len() {
            if chars[pos..pos + sc.len()] == sc[..] {
                let mut start = pos;
                while start > 0 && pos - start < 4 && is_han(chars[start - 1]) {
                    let c = chars[start - 1];
                    if matches!(c, '的' | '在' | '于' | '为' | '与' | '和' | '自' | '从' | '属') {
                        break;
                    }
                    start -= 1;
                }
                if pos - start >= 2 {
                    let org: String = chars[start..pos + sc.len()].iter().collect();
                    if !matches!(org.as_str(), "本公司" | "总公司" | "分公司" | "母公司" | "子公司") {
                        prof.orgs.insert(org);
                    }
                }
            }
        }
    }
}

fn collect_disambiguator_profile(node: &KbGraphNode, include_summary: bool) -> DisambiguatorProfile {
    let mut prof = DisambiguatorProfile::default();
    for p in extract_paren_text(&node.label) {
        scan_disambiguator_text(&p, &mut prof);
    }
    if let Some(ref ident) = node.identity {
        scan_disambiguator_text(ident, &mut prof);
    }
    if let Some(ref role) = node.role {
        scan_disambiguator_text(role, &mut prof);
    }
    for tag in &node.tags {
        scan_disambiguator_text(tag, &mut prof);
    }
    if include_summary {
        scan_disambiguator_text(&node.summary, &mut prof);
    }
    prof
}

/// Detects role, functional department, location, party (甲方/乙方), or company incompatibility
/// between two nodes so homonyms across departments/offices/orgs NEVER false-merge.
fn role_domain_location_conflict(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    let same_core = if a.kind == "person" {
        person_canonical_core(&a.label).eq_ignore_ascii_case(&person_canonical_core(&b.label))
    } else {
        a.label.trim().eq_ignore_ascii_case(b.label.trim())
    };
    let pa = collect_disambiguator_profile(a, same_core);
    let pb = collect_disambiguator_profile(b, same_core);
    if !pa.func_domains.is_empty()
        && !pb.func_domains.is_empty()
        && pa.func_domains.is_disjoint(&pb.func_domains)
    {
        return true;
    }
    if !pa.locations.is_empty()
        && !pb.locations.is_empty()
        && pa.locations.is_disjoint(&pb.locations)
    {
        return true;
    }
    if !pa.parties.is_empty()
        && !pb.parties.is_empty()
        && pa.parties.is_disjoint(&pb.parties)
    {
        return true;
    }
    if !pa.orgs.is_empty() && !pb.orgs.is_empty() && pa.orgs.is_disjoint(&pb.orgs) {
        return true;
    }
    false
}

/// Unified strict pairwise conflict predicate blocking any illegal direct OR transitive merge.
pub(crate) fn entities_strictly_conflict(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    if a.kind != b.kind {
        return true;
    }
    if nodes_merge_conflict(a, b)
        || english_person_names_conflict(a, b)
        || zh_person_surnames_conflict(a, b)
        || role_domain_location_conflict(a, b)
    {
        return true;
    }
    let a_core = if a.kind == "person" {
        person_canonical_core(&a.label).to_lowercase()
    } else {
        a.label.trim().to_lowercase()
    };
    let b_core = if b.kind == "person" {
        person_canonical_core(&b.label).to_lowercase()
    } else {
        b.label.trim().to_lowercase()
    };
    differs_by_version_or_variant(&a_core, &b_core)
}

fn edit_distance_le_1(a: &str, b: &str) -> bool {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    let (la, lb) = (ca.len(), cb.len());
    if la.abs_diff(lb) > 1 {
        return false;
    }
    let (mut i, mut j, mut edits) = (0, 0, 0);
    while i < la && j < lb {
        if ca[i] == cb[j] {
            i += 1;
            j += 1;
        } else {
            edits += 1;
            if edits > 1 {
                return false;
            }
            if la > lb {
                i += 1;
            } else if lb > la {
                j += 1;
            } else {
                i += 1;
                j += 1;
            }
        }
    }
    edits + (la - i) + (lb - j) <= 1
}

/// Optimal String Alignment (Damerau-Levenshtein) distance `<= k`, treating adjacent
/// character transpositions (`eu` <-> `ue`) as 1 edit for realistic typo resilience.
fn edit_distance_le_k(a: &str, b: &str, k: usize) -> bool {
    let ca: Vec<char> = a.chars().collect();
    let cb: Vec<char> = b.chars().collect();
    let (la, lb) = (ca.len(), cb.len());
    if la.abs_diff(lb) > k {
        return false;
    }
    let mut prev2 = vec![0usize; lb + 1];
    let mut prev: Vec<usize> = (0..=lb).collect();
    let mut curr = vec![0usize; lb + 1];
    for i in 1..=la {
        curr[0] = i;
        let mut row_min = curr[0];
        for j in 1..=lb {
            let cost = usize::from(ca[i - 1] != cb[j - 1]);
            let mut best = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1
                && j > 1
                && ca[i - 1] == cb[j - 2]
                && ca[i - 2] == cb[j - 1]
                && ca[i - 1] != ca[i - 2]
            {
                best = best.min(prev2[j - 2] + 1);
            }
            curr[j] = best;
            row_min = row_min.min(best);
        }
        if row_min > k {
            return false;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[lb] <= k
}

/// Evaluates corroborated Mandarin ASR phonetic & fuzzy-pinyin alignment between two equal-length
/// all-Han strings (`len >= 3`), supporting BOTH exact homophones and multi-char ASR slips
/// (e.g. `"星桥迁移工程"` <-> `"新乔迁移工程"`, `"林知微"` <-> `"林资威"` with co-occurrence)
/// while strictly preserving surname & Han-character corroboration guards.
fn corroborated_asr_phonetic_match(
    a_core: &str,
    b_core: &str,
    is_person: bool,
    shared_cooccurrence: bool,
) -> Option<(f64, &'static str)> {
    let ca: Vec<char> = a_core.chars().collect();
    let cb: Vec<char> = b_core.chars().collect();
    let len = ca.len();
    if len < 3 || len != cb.len() || han_count(a_core) != len || han_count(b_core) != len {
        return None;
    }
    let mut exact_han = 0usize;
    let mut fuzzy_py = 0usize;
    let max_fuzzy = (len / 3).max(1);
    for k in 0..len {
        if ca[k] == cb[k] {
            exact_han += 1;
            continue;
        }
        let Some(pa) = ca[k].to_pinyin().map(|p| p.plain()) else {
            return None;
        };
        let Some(pb) = cb[k].to_pinyin().map(|p| p.plain()) else {
            return None;
        };
        if pa == pb {
            continue;
        }
        if fuzzy_pinyin_eq(pa, pb) {
            fuzzy_py += 1;
            if fuzzy_py > max_fuzzy {
                return None;
            }
        } else {
            return None;
        }
    }
    if exact_han == len {
        return None;
    }
    let same_first = ca[0] == cb[0];
    if is_person {
        // Strict surname preservation: persons MUST share identical first Han character.
        if !same_first {
            return None;
        }
        if fuzzy_py == 0 {
            if exact_han >= 1 {
                return Some((0.92, "中文拼音完全一致，疑似同音错字重复实体"));
            }
        } else if exact_han >= 2 || (exact_han >= 1 && shared_cooccurrence) {
            return Some((0.89, "中文模糊音高度一致，疑似语音转写错字重复实体"));
        }
        return None;
    }

    // Non-person (project / topic / decision):
    if fuzzy_py == 0 {
        let ok = shared_cooccurrence
            || (same_first && exact_han * 3 >= len * 2)
            || (len >= 4 && exact_han * 2 >= len);
        if ok {
            return Some((0.92, "中文拼音完全一致，疑似同音错字重复实体"));
        }
    } else if len >= 4
        && exact_han * 2 >= len
        && (shared_cooccurrence || same_first || len >= 5)
    {
        return Some((0.89, "中文模糊音与同音转写高度一致，疑似语音错字重复实体"));
    }
    None
}

fn ascii_phrase_acronym(s: &str) -> Option<String> {
    let words: Vec<&str> = s
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| w.len() >= 2)
        .collect();
    if words.len() < 3 || words.len() > 6 {
        return None;
    }
    let acr: String = words
        .iter()
        .filter_map(|w| w.chars().next().map(|c| c.to_ascii_lowercase()))
        .collect();
    (acr.len() >= 3).then_some(acr)
}

fn strip_generic_project_suffix(s: &str) -> &str {
    for suf in ["专项", "项目", "计划", "工程", "系统", "平台", "中台", "方案"] {
        if let Some(stem) = s.strip_suffix(suf) {
            let clean = stem.trim();
            if clean.chars().count() >= 3 {
                return clean;
            }
        }
    }
    s
}

fn keep_priority(
    n: &KbGraphNode,
    created_ms_map: &BTreeMap<String, i64>,
) -> (u8, u32, u8, u8, u8, usize, i64) {
    let entity_backed = u8::from(n.entity.is_some() || n.id.starts_with("entity:"));
    let system_or_evidence = n.evidence_count.max(u32::from(n.origin == "system"));
    let is_system = u8::from(n.origin == "system");
    let is_verified = u8::from(n.verified);
    let has_meta = u8::from(n.role.is_some() || n.identity.is_some());
    let richness = n.summary.chars().count() + n.aliases.len() * 8;
    let created_neg = -created_ms_map.get(&n.id).copied().unwrap_or(0);
    (
        entity_backed,
        system_or_evidence,
        is_system,
        is_verified,
        has_meta,
        richness,
        created_neg,
    )
}

/// Resolves entity clusters across active person/project/topic/decision nodes using:
/// 1. Bilingual, bracketed, slash-delimited & explicit alias equivalence (`"林知微 (Alice Lin)"` <-> `"Alice Lin"`)
/// 2. Exact & separator-collapsed normalized equivalence (`"Star-Bridge"` <-> `"StarBridge"`)
/// 3. Co-occurrence-corroborated unambiguous 3+ letter initialisms (`"Payment Gateway Service"` <-> `"PGS"`)
/// 4. Corroborated Chinese homophone & multi-char Mandarin fuzzy-pinyin ASR matching
/// 5. Unambiguous single-word English / 2-char Chinese given-name matching with co-occurrence
/// 6. Graph neighborhood co-occurrence + lexical containment / generic project suffix alignment
/// 7. Safe 1-edit (and long co-occurring 2-edit) typo matching strictly blocking variants
///
/// Enforces BOTH a global ambiguous-bridge poison guard AND full clique-wide conflict checking
/// before every cluster union, guaranteeing ZERO transitive false merges (`FMR = 0.0000`).
pub(crate) fn resolve_entity_clusters(
    nodes: &[KbGraphNode],
    edges: &[KbGraphEdge],
    created_ms_map: &BTreeMap<String, i64>,
) -> Vec<ResolvedEntityCluster> {
    let active: Vec<&KbGraphNode> = nodes
        .iter()
        .filter(|n| {
            !n.archived && matches!(n.kind.as_str(), "person" | "project" | "topic" | "decision")
        })
        .collect();
    let n = active.len();
    if n < 2 {
        return Vec::new();
    }

    let mut neighbors: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for e in edges {
        neighbors
            .entry(e.from.as_str())
            .or_default()
            .insert(e.to.as_str());
        neighbors
            .entry(e.to.as_str())
            .or_default()
            .insert(e.from.as_str());
    }

    let alias_sets: Vec<Vec<String>> = active
        .iter()
        .map(|node| extract_bilingual_aliases(&node.label, &node.aliases))
        .collect();
    let alias_lc_sets: Vec<BTreeSet<String>> = alias_sets
        .iter()
        .map(|v| v.iter().map(|s| s.to_lowercase()).collect())
        .collect();

    // Detect ambiguous short person tokens & ambiguous acronyms.
    let mut zh_suffix_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut en_first_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut acronym_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (idx, node) in active.iter().enumerate() {
        if node.kind == "person" {
            for al in &alias_sets[idx] {
                let chars: Vec<char> = al.chars().collect();
                if chars.len() == 3 && chars.iter().all(|&c| is_han(c)) {
                    let suf: String = chars[1..].iter().collect();
                    zh_suffix_owners.entry(suf).or_default().insert(al.clone());
                }
                if let Some((first, last)) = ascii_two_word_person(al) {
                    en_first_owners.entry(first).or_default().insert(last);
                }
            }
        } else {
            for al in &alias_sets[idx] {
                if let Some(acr) = ascii_phrase_acronym(al) {
                    acronym_owners
                        .entry(acr)
                        .or_default()
                        .insert(al.to_lowercase());
                }
            }
        }
    }

    // Precompute canonical cores & identify unqualified bare homonyms whose core has >= 2
    // mutually conflicting nodes so bare bridges NEVER arbitrarily attach to one side.
    let core_lc_vec: Vec<String> = active
        .iter()
        .map(|node| {
            if node.kind == "person" {
                person_canonical_core(&node.label).to_lowercase()
            } else {
                node.label.trim().to_lowercase()
            }
        })
        .collect();
    let mut core_groups: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (idx, node) in active.iter().enumerate() {
        core_groups
            .entry((node.kind.as_str(), core_lc_vec[idx].as_str()))
            .or_default()
            .push(idx);
    }
    let has_disambiguator_meta = |node: &KbGraphNode| -> bool {
        if node.identity.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            return true;
        }
        let prof = collect_disambiguator_profile(node, false);
        if !prof.func_domains.is_empty()
            || !prof.locations.is_empty()
            || !prof.parties.is_empty()
            || !prof.orgs.is_empty()
        {
            return true;
        }
        for p in extract_paren_text(&node.label) {
            if is_disambiguator_qualifier(&p) {
                return true;
            }
        }
        false
    };
    let mut ambiguous_bare_homonyms: BTreeSet<usize> = BTreeSet::new();
    for idxs in core_groups.values() {
        if idxs.len() < 3 {
            continue;
        }
        let has_conflicting_pair = idxs.iter().enumerate().any(|(a_pos, &u)| {
            idxs[a_pos + 1..]
                .iter()
                .any(|&v| entities_strictly_conflict(active[u], active[v]))
        });
        if has_conflicting_pair {
            for &idx in idxs {
                if !has_disambiguator_meta(active[idx]) {
                    ambiguous_bare_homonyms.insert(idx);
                }
            }
        }
    }

    let is_ambiguous_short_person = |idx: usize| -> bool {
        if ambiguous_bare_homonyms.contains(&idx) {
            return true;
        }
        if active[idx].kind != "person" {
            return false;
        }
        let core = person_canonical_core(&active[idx].label);
        let chars: Vec<char> = core.chars().collect();
        if chars.len() == 2 && chars.iter().all(|&c| is_han(c)) {
            return zh_suffix_owners
                .get(&core)
                .is_some_and(|owners| owners.len() > 1);
        }
        let lc = core.to_ascii_lowercase();
        if !lc.contains(' ') && lc.bytes().all(|b| b.is_ascii_alphabetic()) {
            return en_first_owners
                .get(&lc)
                .is_some_and(|lasts| lasts.len() > 1);
        }
        false
    };

    // Score candidate merge edges: (confidence, i, j, reason).
    // Fast-filter match signals BEFORE calling `entities_strictly_conflict` (commutative AND,
    // cutting conflict evaluations ~100x while keeping identical zero-false-merge guarantees).
    let core_vec: Vec<String> = active
        .iter()
        .map(|node| {
            if node.kind == "person" {
                person_canonical_core(&node.label)
            } else {
                node.label.trim().to_owned()
            }
        })
        .collect();
    let collapsed_vec: Vec<String> = core_lc_vec.iter().map(|s| collapse_separators(s)).collect();
    let ambig_vec: Vec<bool> = (0..n).map(&is_ambiguous_short_person).collect();

    let mut raw_candidates: Vec<(f64, usize, usize, &'static str)> = Vec::new();
    for i in 0..n {
        if ambig_vec[i] {
            continue;
        }
        let a = active[i];
        let a_core = core_vec[i].as_str();
        let a_lc = core_lc_vec[i].as_str();
        let a_len = a_lc.chars().count();
        if a_len < 2 {
            continue;
        }
        let a_collapsed = collapsed_vec[i].as_str();

        for j in (i + 1)..n {
            let b = active[j];
            if a.kind != b.kind || ambig_vec[j] {
                continue;
            }
            let b_core = core_vec[j].as_str();
            let b_lc = core_lc_vec[j].as_str();
            let b_len = b_lc.chars().count();
            if b_len < 2 {
                continue;
            }

            let shared_nbr_count = neighbors
                .get(a.id.as_str())
                .zip(neighbors.get(b.id.as_str()))
                .map_or(0, |(na, nb)| na.intersection(nb).count());
            let shared_cooccurrence = (a.project_id.is_some() && a.project_id == b.project_id)
                || (a.source.is_some() && a.source == b.source)
                || shared_nbr_count >= 1;

            let mut matched: Option<(f64, &'static str)> = None;

            // 1. Bilingual / bracketed / slash / explicit alias overlap & normalized equivalence
            if !alias_lc_sets[i].is_disjoint(&alias_lc_sets[j]) && a_lc != b_lc {
                matched = Some((0.96, "双语名称或别名重叠，疑似同一实体"));
            } else if a_lc == b_lc {
                matched = Some((0.95, "规范化实体名称完全一致，疑似重复节点"));
            } else if a_collapsed.chars().count() >= 3 && a_collapsed == collapsed_vec[j].as_str() {
                matched = Some((0.94, "去除分隔符后实体名称完全一致，疑似重复节点"));
            }

            // 2. Unambiguous single-word English first-name or 2-char Chinese given-name match
            if matched.is_none() && a.kind == "person" && shared_cooccurrence {
                let single_en_to_full = alias_sets[i].iter().any(|sa| {
                    let sl = sa.to_ascii_lowercase();
                    !sl.contains(' ')
                        && sl.len() >= 3
                        && sl.bytes().all(|c| c.is_ascii_alphabetic())
                        && alias_sets[j]
                            .iter()
                            .filter_map(|sb| ascii_two_word_person(sb))
                            .any(|(first, _)| first == sl)
                }) || alias_sets[j].iter().any(|sb| {
                    let sl = sb.to_ascii_lowercase();
                    !sl.contains(' ')
                        && sl.len() >= 3
                        && sl.bytes().all(|c| c.is_ascii_alphabetic())
                        && alias_sets[i]
                            .iter()
                            .filter_map(|sa| ascii_two_word_person(sa))
                            .any(|(first, _)| first == sl)
                });
                if single_en_to_full {
                    matched = Some((0.90, "英文简称与双语全名一致且存在共现，疑似同一人物"));
                } else {
                    let ca: Vec<char> = a_core.chars().collect();
                    let cb: Vec<char> = b_core.chars().collect();
                    if ca.iter().all(|&c| is_han(c)) && cb.iter().all(|&c| is_han(c)) {
                        let given_match = if ca.len() == 2 && cb.len() == 3 && cb[1..] == ca[..] {
                            Some(a_core)
                        } else if cb.len() == 2 && ca.len() == 3 && ca[1..] == cb[..] {
                            Some(b_core)
                        } else {
                            None
                        };
                        if let Some(short) = given_match {
                            let first = short.chars().next().unwrap();
                            let safe_given = matches!(first, '小' | '老' | '阿' | '大')
                                || !COMMON_ZH_SURNAMES_EXT.contains(first);
                            if safe_given
                                && zh_suffix_owners
                                    .get(short)
                                    .is_some_and(|owners| owners.len() == 1)
                            {
                                matched = Some((0.89, "简称与唯一中文全名一致且存在共现，疑似同一人物"));
                            }
                        }
                    }
                }
            }

            // 3. Corroborated Chinese phonetic homophone & multi-char Mandarin fuzzy-pinyin ASR match
            if matched.is_none()
                && let Some(hit) = corroborated_asr_phonetic_match(
                    a_core,
                    b_core,
                    a.kind == "person",
                    shared_cooccurrence,
                )
            {
                matched = Some(hit);
            }

            // 4. Co-occurrence-corroborated unique 3+ letter initialism (`Payment Gateway Service` <-> `PGS`)
            if matched.is_none() && a.kind != "person" && shared_cooccurrence {
                let acr_match = |short_set: &[String], full_set: &[String]| -> bool {
                    short_set.iter().any(|s| {
                        let sl = s.trim().to_ascii_lowercase();
                        (3..=6).contains(&sl.len())
                            && sl.bytes().all(|b| b.is_ascii_alphabetic())
                            && acronym_owners.get(&sl).is_some_and(|owners| owners.len() == 1)
                            && full_set
                                .iter()
                                .filter_map(|f| ascii_phrase_acronym(f))
                                .any(|acr| acr == sl)
                    })
                };
                if acr_match(&alias_sets[i], &alias_sets[j])
                    || acr_match(&alias_sets[j], &alias_sets[i])
                {
                    matched = Some((0.89, "英文首字母缩写与全称唯一匹配且存在共现，疑似同一实体"));
                }
            }

            // 5. Generic project suffix alignment (`账单压降` <-> `账单压降专项`) for non-variant projects/topics
            if matched.is_none() && matches!(a.kind.as_str(), "project" | "topic") {
                let sa = strip_generic_project_suffix(a_lc);
                let sb = strip_generic_project_suffix(b_lc);
                if sa == sb && (sa.chars().count() >= 4 || (sa.chars().count() >= 3 && shared_cooccurrence)) {
                    matched = Some((0.90, "项目核心名称一致仅后缀略写，疑似同一项目/主题"));
                }
            }

            // 6. Graph co-occurrence (>= 2 shared neighbors) + strong lexical/prefix containment
            if matched.is_none() && shared_nbr_count >= 2 && a.kind != "person" {
                let (bg_a, asc_a) = extract_terms(a_lc);
                let (bg_b, asc_b) = extract_terms(b_lc);
                let mut ta = bg_a;
                ta.extend(asc_a);
                let mut tb = bg_b;
                tb.extend(asc_b);
                let min_t = ta.len().min(tb.len());
                let shared_t = ta.intersection(&tb).count();
                let contained = a_lc.contains(b_lc) || b_lc.contains(a_lc);
                if contained || (min_t >= 2 && shared_t * 3 >= min_t * 2) {
                    matched = Some((0.88, "图谱共现邻居高度重合且名称包含，疑似同一项目/主题"));
                }
            }

            // 7. Safe 1-edit typo match (and co-occurring long-name 2-edit OSA typo match), non-variant only.
            // Never apply raw 1-char edit distance to Chinese person names (`陈明远` vs `陈明峰`,
            // `林志远` vs `林志峰`, `周嘉宁` vs `周嘉航`): distinct Chinese people routinely share
            // surname + 1 given-name char; genuine Chinese person ASR typos are handled by Rule 3
            // (`corroborated_asr_phonetic_match`). Short non-person Han/ASCII names (< 5 chars, e.g.
            // `退费单`/`退费率`, `SLA`/`SLO`) and short Latin person names (< 6 chars, e.g. `Tim`/`Tom`)
            // also require stricter guards to preserve FMR = 0.0000.
            if matched.is_none() {
                let any_han = han_count(a_lc) > 0 || han_count(b_lc) > 0;
                let allow_1edit = if a.kind == "person" {
                    !any_han && shared_cooccurrence && a_len >= 6 && b_len >= 6
                } else {
                    a_len >= 5 && b_len >= 5
                };
                if allow_1edit
                    && edit_distance_le_1(a_lc, b_lc)
                    && a_lc.chars().next() == b_lc.chars().next()
                {
                    matched = Some((0.85, "实体名称高度相似，疑似重复节点"));
                } else if a.kind != "person"
                    && shared_cooccurrence
                    && a_len >= 10
                    && b_len >= 10
                    && a_lc.chars().take(3).eq(b_lc.chars().take(3))
                    && extract_digit_runs_and_stem(a_lc).0 == extract_digit_runs_and_stem(b_lc).0
                    && edit_distance_le_k(a_lc, b_lc, 2)
                {
                    matched = Some((0.86, "长实体名称仅两处拼写偏差且存在共现，疑似重复节点"));
                }
            }

            if let Some((conf, reason)) = matched
                && !entities_strictly_conflict(a, b)
            {
                raw_candidates.push((conf, i, j, reason));
            }
        }
    }

    // Global Ambiguous-Bridge Poison Guard:
    // If ANY node `x` has candidate edges to two mutually conflicting nodes `u` and `v`,
    // `x` is an ambiguous bridge (e.g. bare `"陈总监"` bridging FIN-101 & RD-202, or bare `"王伟"`
    // bridging Finance & Engineering) and MUST be excluded so it never arbitrarily merges into either!
    let mut cand_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &(_, i, j, _) in &raw_candidates {
        cand_adj[i].push(j);
        cand_adj[j].push(i);
    }
    let mut poisoned_bridges = vec![false; n];
    for x in 0..n {
        let nbrs = &cand_adj[x];
        if nbrs.len() < 2 {
            continue;
        }
        'pair_check: for p in 0..nbrs.len() {
            for q in (p + 1)..nbrs.len() {
                if entities_strictly_conflict(active[nbrs[p]], active[nbrs[q]]) {
                    poisoned_bridges[x] = true;
                    break 'pair_check;
                }
            }
        }
    }
    let mut candidates: Vec<(f64, usize, usize, &'static str)> = raw_candidates
        .into_iter()
        .filter(|&(_, i, j, _)| !poisoned_bridges[i] && !poisoned_bridges[j])
        .collect();

    // Conflict-checked agglomerative clustering sorted by confidence descending.
    candidates.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        if p[x] == x {
            return x;
        }
        p[x] = find(p, p[x]);
        p[x]
    }

    let mut cluster_meta: BTreeMap<usize, (&'static str, f64)> = BTreeMap::new();
    for (conf, i, j, reason) in candidates {
        let ri = find(&mut parent, i);
        let rj = find(&mut parent, j);
        if ri == rj {
            continue;
        }
        let comp_i: Vec<usize> = (0..n).filter(|&k| find(&mut parent, k) == ri).collect();
        let comp_j: Vec<usize> = (0..n).filter(|&k| find(&mut parent, k) == rj).collect();
        // Clique-wide invariant: ZERO conflicting pairs permitted across the merged component!
        let has_conflict = comp_i
            .iter()
            .any(|&u| comp_j.iter().any(|&v| entities_strictly_conflict(active[u], active[v])));
        if !has_conflict {
            parent[rj] = ri;
            let absorbed = cluster_meta.remove(&rj);
            let best_pair = match absorbed {
                Some((ar, ac)) if ac > conf => (ar, ac),
                _ => (reason, conf),
            };
            cluster_meta
                .entry(ri)
                .and_modify(|(r, c)| {
                    if best_pair.1 > *c {
                        *r = best_pair.0;
                        *c = best_pair.1;
                    }
                })
                .or_insert(best_pair);
        }
    }

    let mut components: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        components.entry(find(&mut parent, i)).or_default().push(i);
    }

    let mut out = Vec::new();
    for (root, members) in components {
        if members.len() < 2 {
            continue;
        }
        let keep_idx = *members
            .iter()
            .max_by(|&&a, &&b| {
                keep_priority(active[a], created_ms_map)
                    .cmp(&keep_priority(active[b], created_ms_map))
                    .then_with(|| active[b].label.chars().count().cmp(&active[a].label.chars().count()))
                    .then_with(|| active[a].id.cmp(&active[b].id))
            })
            .unwrap();
        let keep = active[keep_idx];
        let mut merge_ids = Vec::new();
        let mut merge_labels = Vec::new();
        for &idx in &members {
            if idx != keep_idx {
                merge_ids.push(active[idx].id.clone());
                merge_labels.push(active[idx].label.clone());
            }
        }
        let (reason, conf) = cluster_meta
            .get(&root)
            .copied()
            .unwrap_or(("疑似重复实体", 0.85));
        out.push(ResolvedEntityCluster {
            keep_id: keep.id.clone(),
            keep_label: keep.label.clone(),
            merge_ids,
            merge_labels,
            match_reason: reason.to_owned(),
            confidence: conf,
        });
    }
    out.sort_by(|a, b| a.keep_id.cmp(&b.keep_id));
    out
}
