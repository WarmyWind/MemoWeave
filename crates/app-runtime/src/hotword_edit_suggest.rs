//! Conservative edit-derived hotword suggestion extractor.
use super::{is_cjk, is_stopword, parse_hotword_entries, plain_readings, readings_fuzzy_match};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordSuggestionCandidate {
    pub entry: String,
    pub term: String,
    pub wrong_form: Option<String>,
    pub reason: String,
}

fn strip_punct_ws(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !c.is_ascii_punctuation()
                && !"。，、；：？！「」『』（）【】《》—…·～“”‘’〈〉".contains(*c)
        })
        .collect()
}

fn is_cjk_boundary_char(c: char) -> bool {
    matches!(
        c,
        '的' | '地' | '得' | '了' | '着' | '过' | '在' | '是' | '为' | '有' | '和' | '与' | '及'
            | '或' | '把' | '将' | '对' | '由' | '向' | '给' | '从' | '到' | '请' | '让' | '使'
            | '被' | '也' | '都' | '就' | '还' | '再' | '已' | '要' | '会' | '能' | '可' | '不'
            | '没' | '这' | '那' | '该' | '本' | '此' | '各' | '每' | '某'
    )
}

fn is_boundary_verb_pair(chars: &[char], idx: usize) -> bool {
    if idx + 2 > chars.len() {
        return false;
    }
    let pair: String = chars[idx..idx + 2].iter().collect();
    matches!(
        pair.as_str(),
        "负责" | "确认" | "提交" | "完成" | "推进" | "跟进" | "汇报" | "讨论" | "决定" | "安排"
            | "沟通" | "评审" | "审计" | "处理" | "修改" | "接入" | "采用" | "使用" | "更新"
            | "优化" | "部署" | "上线" | "需要" | "应该" | "已经" | "我们" | "你们" | "他们"
    )
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

fn valid_candidate_term(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty()
        || t.contains('@')
        || t.contains("://")
        || t.contains("=>")
        || t.contains("->")
        || t.chars().any(char::is_control)
        || is_stopword(t)
    {
        return false;
    }
    if t.is_ascii() {
        return (2..=32).contains(&t.len())
            && t.chars().all(is_ascii_word)
            && t.bytes().any(|b| b.is_ascii_alphabetic());
    }
    let cnt = t.chars().count();
    let cjk_cnt = t.chars().filter(|&c| is_cjk(c)).count();
    let has_alpha = t.bytes().any(|b| b.is_ascii_alphabetic());
    (2..=12).contains(&cnt)
        && t.chars().all(|c| is_cjk(c) || is_ascii_word(c))
        && (cjk_cnt >= 2 || (cjk_cnt >= 1 && has_alpha))
}

fn cjk_related(a: &str, b: &str) -> bool {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.len().abs_diff(bc.len()) > 2 {
        return false;
    }
    if ac.iter().any(|c| bc.contains(c)) {
        return true;
    }
    let ar: Vec<Vec<String>> = ac.iter().map(|&c| plain_readings(c)).collect();
    let br: Vec<Vec<String>> = bc.iter().map(|&c| plain_readings(c)).collect();
    ar.iter()
        .zip(br.iter())
        .any(|(x, y)| !x.is_empty() && !y.is_empty() && readings_fuzzy_match(x, y, true))
        || (ac.len() <= 4 && bc.len() <= 4)
}

fn extract_clause_candidate(
    before: &str,
    after: &str,
) -> Option<HotwordSuggestionCandidate> {
    let b = before.trim();
    let a = after.trim();
    if b == a || a.is_empty() || strip_punct_ws(b) == strip_punct_ws(a) {
        return None;
    }
    let bc: Vec<char> = b.chars().collect();
    let ac: Vec<char> = a.chars().collect();
    let min_len = bc.len().min(ac.len());
    let mut p = 0usize;
    while p < min_len && bc[p] == ac[p] {
        p += 1;
    }
    let mut s = 0usize;
    while s < min_len.saturating_sub(p) && bc[bc.len() - 1 - s] == ac[ac.len() - 1 - s] {
        s += 1;
    }
    let mut left = p;
    let mut b_right = bc.len() - s;
    let mut a_right = ac.len() - s;

    let diff_has_cjk = bc[p..b_right].iter().chain(&ac[p..a_right]).any(|&c| is_cjk(c));
    while left > 0 && a_right - left < 10 {
        let ch = bc[left - 1];
        if diff_has_cjk {
            if !is_cjk(ch) || is_cjk_boundary_char(ch) {
                break;
            }
            if left >= 2 && is_boundary_verb_pair(&bc, left - 2) {
                break;
            }
            left -= 1;
        } else if is_ascii_word(ch) {
            left -= 1;
        } else {
            break;
        }
    }
    while b_right < bc.len() && a_right < ac.len() && a_right - left < 10 {
        let ch = bc[b_right];
        if diff_has_cjk {
            if !is_cjk(ch) || is_cjk_boundary_char(ch) || is_boundary_verb_pair(&bc, b_right) {
                break;
            }
            b_right += 1;
            a_right += 1;
        } else if is_ascii_word(ch) {
            b_right += 1;
            a_right += 1;
        } else {
            break;
        }
    }

    let b_span: String = bc[left..b_right].iter().collect();
    let a_span: String = ac[left..a_right].iter().collect();
    let b_trim = b_span.trim().trim_matches(is_cjk_boundary_char).trim();
    let a_trim = a_span.trim().trim_matches(is_cjk_boundary_char).trim();
    if b_trim == a_trim || !valid_candidate_term(a_trim) {
        return None;
    }
    if b_trim.is_empty() || a_trim.contains(b_trim) {
        let delta = a_trim.chars().count().saturating_sub(b_trim.chars().count());
        if delta == 0 || (delta == 1 && !b_trim.is_empty() && a_trim.chars().last().is_some_and(is_cjk_boundary_char)) {
            return None;
        }
        return Some(HotwordSuggestionCandidate {
            entry: a_trim.to_owned(),
            term: a_trim.to_owned(),
            wrong_form: None,
            reason: format!("来自你的手动编辑新增专词：{a_trim}"),
        });
    }
    if b_trim.contains(a_trim) || !valid_candidate_term(b_trim) {
        return None;
    }
    if !a_trim.is_ascii() && !b_trim.is_ascii() && !cjk_related(b_trim, a_trim) {
        return None;
    }
    if a_trim.is_ascii() && b_trim.is_ascii() && a_trim.len().abs_diff(b_trim.len()) > 6 {
        return None;
    }
    Some(HotwordSuggestionCandidate {
        entry: format!("{b_trim} => {a_trim}"),
        term: a_trim.to_owned(),
        wrong_form: Some(b_trim.to_owned()),
        reason: format!("识别纠偏建议：{b_trim} → {a_trim}"),
    })
}

/// Extracts up to 3 conservative hotword/alias suggestions from a user's manual title/summary edit.
pub fn extract_edit_hotword_candidates(
    before: &str,
    after: &str,
    existing_hotwords: &[String],
) -> Vec<HotwordSuggestionCandidate> {
    let b_norm = before.trim();
    let a_norm = after.trim();
    if b_norm == a_norm || a_norm.is_empty() || strip_punct_ws(b_norm) == strip_punct_ws(a_norm) {
        return Vec::new();
    }
    let (existing_terms, existing_aliases) = parse_hotword_entries(existing_hotwords);
    let term_set: BTreeSet<String> = existing_terms.into_iter().map(|s| s.to_lowercase()).collect();
    let alias_set: BTreeSet<(String, String)> = existing_aliases
        .into_iter()
        .map(|a| (a.wrong.to_lowercase(), a.correct.to_lowercase()))
        .collect();
    let raw_set: BTreeSet<String> = existing_hotwords
        .iter()
        .map(|s| s.trim().to_lowercase())
        .collect();

    let sep = |c: char| matches!(c, '\n' | '\r' | '。' | '；' | ';' | '！' | '!' | '？' | '?' | '，' | ',' | '：' | ':');
    let b_clauses: Vec<&str> = b_norm.split(sep).filter(|s| !s.trim().is_empty()).collect();
    let a_clauses: Vec<&str> = a_norm.split(sep).filter(|s| !s.trim().is_empty()).collect();
    let pairs: Vec<(&str, &str)> = if b_clauses.len() == a_clauses.len() && !b_clauses.is_empty() {
        b_clauses.into_iter().zip(a_clauses).collect()
    } else {
        vec![(b_norm, a_norm)]
    };

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (bc, ac) in pairs {
        let Some(cand) = extract_clause_candidate(bc, ac) else {
            continue;
        };
        let entry_lc = cand.entry.to_lowercase();
        if raw_set.contains(&entry_lc) {
            continue;
        }
        let already = match &cand.wrong_form {
            Some(w) => alias_set.contains(&(w.to_lowercase(), cand.term.to_lowercase())),
            None => term_set.contains(&cand.term.to_lowercase()),
        };
        if !already && seen.insert(entry_lc) {
            out.push(cand);
            if out.len() >= 3 {
                break;
            }
        }
    }
    out
}
