//! Smart Bilingual / Alias / Co-occurrence Entity Resolution & Anti-Transitive Disambiguation.
//!
//! Resolves Chinese/English/alias/phonetic/co-occurrence entity duplicates while mathematically
//! guaranteeing ZERO transitive false merges across conflicting surnames, departments, employee
//! IDs, English person names, or project version/phase/region variants.
use crate::{
    desktop_root::kb_curation::{nodes_merge_conflict, parse_person_tokens},
    kb_index::{extract_terms, is_han},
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

fn pinyin_plain(s: &str) -> String {
    let mut out = String::new();
    for ch in s.trim().chars() {
        if let Some(py) = ch.to_pinyin() {
            out.push_str(py.plain());
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

fn han_count(s: &str) -> usize {
    s.chars().filter(|&c| is_han(c)).count()
}

fn is_disambiguator_qualifier(inner: &str) -> bool {
    let t = inner.trim();
    if t.is_empty() {
        return true;
    }
    let lc = t.to_ascii_lowercase();
    // Department, employee ID, org, location, or role qualifiers disambiguate distinct entities!
    let has_digit = t.chars().any(|c| c.is_ascii_digit());
    let has_alpha = t.chars().any(|c| c.is_ascii_alphabetic());
    if has_digit && has_alpha && t.len() <= 12 {
        return true;
    }
    const QUAL_MARKERS: &[&str] = &[
        "部", "中心", "团队", "组", "公司", "科技", "集团", "工号", "编号", "甲方", "乙方",
        "北京", "上海", "深圳", "广州", "杭州", "成都", "新加坡", "华东", "华西", "华南", "华北",
        "外部", "顾问", "财务", "研发", "法务", "行政", "运营", "市场", "安全", "finance",
        "engineering", "legal", "ops",
    ];
    QUAL_MARKERS.iter().any(|m| lc.contains(m))
}

fn person_canonical_core(label: &str) -> String {
    let before_paren = label.split(['(', '（']).next().unwrap_or(label).trim();
    if ascii_two_word_person(before_paren).is_some() {
        return before_paren.to_owned();
    }
    parse_person_tokens(label).0
}

/// Extracts safe bilingual & parenthetical aliases from a node label plus its explicit aliases.
/// For example: `"林知微 (Alice Lin)"` -> `["林知微", "Alice Lin"]`,
/// `"Alice Lin"` -> `["Alice Lin"]` (preserving full surname!),
/// `"星桥计划（StarBridge）"` -> `["星桥计划", "StarBridge"]`.
/// Never extracts department/ID/location qualifiers like `"王主任（财务部）"` as merge aliases.
pub(crate) fn extract_bilingual_aliases(label: &str, explicit_aliases: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |raw: &str| {
        let clean = raw.trim();
        if clean.chars().count() >= 2
            && !out.iter().any(|x| x.eq_ignore_ascii_case(clean))
        {
            out.push(clean.to_owned());
        }
    };
    let before_paren = label.split(['(', '（']).next().unwrap_or(label).trim();
    if ascii_two_word_person(before_paren).is_some() {
        push(before_paren);
    } else {
        let (core, hint) = parse_person_tokens(label);
        push(&core);
        if let Some(h) = hint {
            push(&h);
        }
    }
    for (open, close) in [('（', '）'), ('(', ')')] {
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
                .trim();
            if !trimmed.is_empty()
                && !trimmed.contains("本人")
                && !is_disambiguator_qualifier(trimmed)
            {
                for part in trimmed.split(['/', '／', '|', '、', ',', '，']) {
                    push(part);
                }
            }
            rest = tail;
        }
    }
    for al in explicit_aliases {
        push(al);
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

fn strip_variant_suffix_or_prefix(s: &str) -> Option<(String, String)> {
    let lc = s.trim().to_lowercase();
    // Multi-char version / phase / quarter / year / tier variant tokens
    const VARIANT_TOKENS: &[&str] = &[
        "v1.0", "v2.0", "v3.0", "v4.0", "v1", "v2", "v3", "v4", "v5",
        "phase1", "phase2", "phase3", "phase 1", "phase 2", "phase 3",
        "第一期", "第二期", "第三期", "一期", "二期", "三期", "四期",
        "阶段一", "阶段二", "阶段三", "上半年", "下半年",
        "2023", "2024", "2025", "2026", "2027", "2028",
        "q1", "q2", "q3", "q4",
        "alpha", "beta", "gamma", "rc1", "rc2", "ga",
        "初版", "终版", "旧版", "新版", "一版", "二版",
        "方案a", "方案b", "方案c", "华东", "华西", "华南", "华北", "国内", "海外",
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

/// Returns true when two entity names differ only by a version, phase, quarter, year,
/// direction, region, or single-letter variant token (`项目一期` vs `项目二期`, `灯塔计划V1` vs
/// `灯塔计划V2`, `v1.0` vs `v2.0`, `方案A` vs `方案B`, `华东集群` vs `华西集群`, `2025` vs `2026`).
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
        (Some((stem_a, var_a)), Some((stem_b, var_b))) if stem_a == stem_b && var_a != var_b => {
            return true;
        }
        (Some((stem_a, _)), None) if stem_a == strip_punct(b_lc) => return true,
        (None, Some((stem_b, _))) if stem_b == strip_punct(a_lc) => return true,
        _ => {}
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
    // If ANY full two-word English name matches identically, no conflict.
    if full_a.iter().any(|fa| full_b.contains(fa)) {
        return false;
    }
    // Otherwise two distinct full English names (e.g. Alice Zhang vs Bob Zhang, or David Li vs David Wang) conflict!
    true
}

/// Unified strict pairwise conflict predicate blocking any illegal direct OR transitive merge.
pub(crate) fn entities_strictly_conflict(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    if a.kind != b.kind {
        return true;
    }
    if nodes_merge_conflict(a, b) || english_person_names_conflict(a, b) {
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
/// 1. Bilingual & explicit alias equivalence (`"林知微 (Alice Lin)"` <-> `"Alice Lin"`)
/// 2. Exact normalized name equivalence
/// 3. Corroborated phonetic homophone matching (`"林知微"` <-> `"林芝威"`)
/// 4. Graph neighborhood co-occurrence + partial lexical containment (`>= 2` shared neighbors)
/// 5. Safe 1-edit typo matching (strictly blocking version/phase/direction variants)
///
/// Enforces BOTH ambiguous-bridge exclusion (`小明` with both `王小明`/`李小明`, or `David` with
/// both `David Li`/`David Wang`) AND full clique-wide conflict checking before every cluster union,
/// guaranteeing ZERO transitive false merges.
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

    // Detect ambiguous short person tokens (e.g. `小明` when both `王小明` & `李小明` exist,
    // or `David` when both `David Li` & `David Wang` exist).
    let mut zh_suffix_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut en_first_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (idx, node) in active.iter().enumerate() {
        if node.kind != "person" {
            continue;
        }
        for al in &alias_sets[idx] {
            let chars: Vec<char> = al.chars().collect();
            if chars.len() == 3 && chars.iter().all(|&c| is_han(c)) {
                let suf: String = chars[1..].iter().collect();
                zh_suffix_owners.entry(suf).or_default().insert(al.clone());
            }
            if let Some((first, last)) = ascii_two_word_person(al) {
                en_first_owners
                    .entry(first)
                    .or_default()
                    .insert(last);
            }
        }
    }

    // Precompute canonical cores & identify unqualified nodes whose core has >= 2 mutually
    // conflicting homonyms (e.g. bare `"陈总监"` when both `"陈总监（财务部 FIN-101）"` and
    // `"陈总监（研发部 RD-202）"` exist) so bare bridges NEVER arbitrarily merge into one side!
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
        for (open, close) in [('（', '）'), ('(', ')')] {
            if let Some((_, after)) = node.label.split_once(open)
                && let Some((inner, _)) = after.split_once(close)
                && is_disambiguator_qualifier(inner)
            {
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

    // Score candidate merge edges: (confidence, i, j, reason)
    let mut candidates: Vec<(f64, usize, usize, &'static str)> = Vec::new();
    for i in 0..n {
        let a = active[i];
        let a_core = if a.kind == "person" {
            person_canonical_core(&a.label)
        } else {
            a.label.trim().to_owned()
        };
        let a_lc = a_core.to_lowercase();
        if a_lc.chars().count() < 2 {
            continue;
        }
        let a_py = pinyin_plain(&a_core);
        let a_ambig = is_ambiguous_short_person(i);

        for j in (i + 1)..n {
            let b = active[j];
            if entities_strictly_conflict(a, b) {
                continue;
            }
            let b_core = if b.kind == "person" {
                person_canonical_core(&b.label)
            } else {
                b.label.trim().to_owned()
            };
            let b_lc = b_core.to_lowercase();
            if b_lc.chars().count() < 2 {
                continue;
            }
            let b_ambig = is_ambiguous_short_person(j);
            if a_ambig || b_ambig {
                continue;
            }

            let shared_nbr_count = neighbors
                .get(a.id.as_str())
                .zip(neighbors.get(b.id.as_str()))
                .map_or(0, |(na, nb)| na.intersection(nb).count());
            let shared_cooccurrence = (a.project_id.is_some() && a.project_id == b.project_id)
                || (a.source.is_some() && a.source == b.source)
                || shared_nbr_count >= 1;

            // 1. Bilingual / explicit alias overlap (e.g. `"林知微 (Alice Lin)"` <-> `"Alice Lin"`)
            let alias_overlap = !alias_lc_sets[i].is_disjoint(&alias_lc_sets[j]);
            if alias_overlap && a_lc != b_lc {
                candidates.push((0.96, i, j, "双语名称或别名重叠，疑似同一实体"));
                continue;
            }
            if a_lc == b_lc {
                candidates.push((0.95, i, j, "规范化实体名称完全一致，疑似重复节点"));
                continue;
            }

            // 2. Single-word English first-name match against unique bilingual two-word person
            //    with co-occurrence corroboration (e.g. `"Alice"` <-> `"林知微 (Alice Lin)"`)
            if a.kind == "person" && shared_cooccurrence {
                let single_to_full = alias_sets[i].iter().any(|sa| {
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
                if single_to_full {
                    candidates.push((0.90, i, j, "英文简称与双语全名一致且存在共现，疑似同一人物"));
                    continue;
                }
            }

            // 3. Corroborated Chinese phonetic homophone match
            let b_py = pinyin_plain(&b_core);
            let ca: Vec<char> = a_core.chars().collect();
            let cb: Vec<char> = b_core.chars().collect();
            let same_first_char = !ca.is_empty() && !cb.is_empty() && ca[0] == cb[0];
            let shared_han = ca
                .iter()
                .filter(|c| is_han(**c) && cb.contains(c))
                .count();
            let max_len = ca.len().max(cb.len());
            let phonetic_corroborated = if a.kind == "person" {
                shared_cooccurrence
                    || (same_first_char
                        && (shared_han >= 2 || (ca.len() >= 3 && cb.len() >= 3 && shared_han >= 1)))
            } else {
                shared_cooccurrence
                    || (same_first_char && max_len >= 3 && shared_han * 3 >= max_len * 2)
            };
            let phonetic_match = han_count(&a_core) >= 2
                && han_count(&b_core) >= 2
                && !a_py.is_empty()
                && a_py == b_py
                && phonetic_corroborated;
            if phonetic_match {
                candidates.push((0.92, i, j, "中文拼音完全一致，疑似同音错字重复实体"));
                continue;
            }

            // 4. Graph co-occurrence (>= 2 shared neighbors) + strong lexical/prefix containment
            if shared_nbr_count >= 2 && a.kind != "person" {
                let (bg_a, asc_a) = extract_terms(&a_lc);
                let (bg_b, asc_b) = extract_terms(&b_lc);
                let mut ta = bg_a;
                ta.extend(asc_a);
                let mut tb = bg_b;
                tb.extend(asc_b);
                let min_t = ta.len().min(tb.len());
                let shared_t = ta.intersection(&tb).count();
                let contained = a_lc.contains(&b_lc) || b_lc.contains(&a_lc);
                if contained || (min_t >= 2 && shared_t * 3 >= min_t * 2) {
                    candidates.push((0.88, i, j, "图谱共现邻居高度重合且名称包含，疑似同一项目/主题"));
                    continue;
                }
            }

            // 5. Safe 1-edit typo match (same leading char, >= 3 chars, non-variant)
            if a_lc.chars().count() >= 3
                && b_lc.chars().count() >= 3
                && edit_distance_le_1(&a_lc, &b_lc)
                && a_lc.chars().next() == b_lc.chars().next()
            {
                candidates.push((0.85, i, j, "实体名称高度相似，疑似重复节点"));
            }
        }
    }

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
            cluster_meta
                .entry(ri)
                .and_modify(|(r, c)| {
                    if conf > *c {
                        *r = reason;
                        *c = conf;
                    }
                })
                .or_insert((reason, conf));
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
