//! Versioned Unicode-scalar offsets; FTS sees encoded terms, never query syntax.
use crate::RetrievalError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub const TOKENIZER_ID: &str = "memoweave-cjk2-latin-identifiers-v1";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenKind {
    Word,
    HanBigram,
    ShortFallback,
    EntityAlias,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextToken {
    pub term: String,
    pub start_char: u32,
    pub end_char: u32,
    pub kind: TokenKind,
}
pub fn normalized(text: &str) -> String {
    text.to_lowercase()
}
/// Literal OR recall for structured task titles, like lexical candidates.
/// Matching a term is not task selection, evidence strength or permission.
pub(crate) fn task_title_matches(title: &str, normalized_query: &str) -> bool {
    let title = normalized(title);
    let query = normalized_query.trim();
    if query.is_empty() {
        return false;
    }
    title.contains(query)
        || query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|part| part.chars().count() >= 2)
            .take(32)
            .any(|part| title.contains(part))
}
/// Natural-language matching for structured facts and tasks when exact substring
/// matching fails due to question framing or particle words.
pub(crate) fn structured_content_matches(haystack: &str, normalized_query: &str) -> bool {
    let hay = normalized(haystack);
    let query = normalized_query.trim();
    if query.is_empty() {
        return false;
    }
    if hay.contains(query) {
        return true;
    }
    const STOP: &[&str] = &[
        "请问", "一下", "什么", "哪些", "多少", "怎么", "如何", "是否", "有没有", "吗", "呢", "啊",
        "的", "了", "在", "是", "有", "和", "与", "或", "我", "我们", "你", "你们", "他", "她",
        "当前", "现在", "目前", "最近", "情况", "进展", "状态", "通过", "完成",
    ];
    let mut terms = BTreeSet::new();
    for part in query.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()) {
        if part.chars().all(|c| !han(c)) {
            if part.chars().count() >= 2 && !STOP.contains(&part) {
                terms.insert(part.to_string());
            }
            continue;
        }
        let mut clean = part.to_string();
        for s in [
            "有没有", "请问", "一下", "什么", "哪些", "多少", "怎么", "如何", "是否", "吗", "呢", "了", "的", "是", "有",
        ] {
            clean = clean.replace(s, " ");
        }
        for seg in clean.split_whitespace() {
            let chars: Vec<char> = seg.chars().collect();
            if chars.len() >= 2 && !STOP.contains(&seg) {
                for w in chars.windows(2) {
                    let bg: String = w.iter().collect();
                    if !STOP.contains(&bg.as_str()) {
                        terms.insert(bg);
                    }
                }
            }
        }
    }
    if terms.is_empty() {
        return false;
    }
    let matched = terms.iter().filter(|t| hay.contains(t.as_str())).count();
    let required = if terms.len() == 1 { 1 } else { 2.min(terms.len()) };
    matched >= required
}
/// Literal four-character Han phrases for word-order variation in task titles.
/// Prefer the existing complete term matches before using these phrases.
pub(crate) fn han_task_title_phrases(query: &str) -> BTreeSet<&str> {
    let mut phrases = BTreeSet::new();
    for run in query.split(|c| !han(c)).filter(|run| !run.is_empty()) {
        let boundaries = run
            .char_indices()
            .map(|(offset, _)| offset)
            .chain(std::iter::once(run.len()))
            .collect::<Vec<_>>();
        for window in boundaries.windows(5) {
            phrases.insert(&run[window[0]..window[4]]);
        }
    }
    phrases
}
pub fn fts_term(term: &str) -> String {
    let mut encoded = String::from("t");
    for b in term.as_bytes() {
        use std::fmt::Write;
        write!(&mut encoded, "{b:02x}").unwrap();
    }
    encoded
}
fn han(c: char) -> bool {
    matches!(c as u32,0x3400..=0x4dbf|0x4e00..=0x9fff|0xf900..=0xfaff|0x20000..=0x2fa1f)
}
pub fn tokenize(text: &str, aliases: &[String]) -> Result<Vec<TextToken>, RetrievalError> {
    let chars = text.chars().collect::<Vec<_>>();
    if chars.len() > 4096 || aliases.len() > 512 {
        return Err(RetrievalError::Invalid);
    }
    let mut tokens = vec![];
    let mut i = 0;
    while i < chars.len() {
        if han(chars[i]) {
            let start = i;
            while i < chars.len() && han(chars[i]) {
                i += 1;
            }
            for at in start..i {
                tokens.push(TextToken {
                    term: chars[at].to_string(),
                    start_char: at as u32,
                    end_char: at as u32 + 1,
                    kind: TokenKind::ShortFallback,
                });
                if at + 1 < i {
                    tokens.push(TextToken {
                        term: chars[at..at + 2].iter().collect(),
                        start_char: at as u32,
                        end_char: at as u32 + 2,
                        kind: TokenKind::HanBigram,
                    });
                }
            }
        } else if chars[i].is_alphanumeric() {
            let start = i;
            while i < chars.len()
                && !han(chars[i])
                && (chars[i].is_alphanumeric()
                    || matches!(chars[i], '_' | '+' | '#' | '-' | '.' | '/'))
            {
                i += 1;
            }
            if i - start <= 128 {
                let word = chars[start..i].iter().collect::<String>();
                tokens.push(TextToken {
                    term: normalized(&word),
                    start_char: start as u32,
                    end_char: i as u32,
                    kind: TokenKind::Word,
                });
                let mut part = start;
                for at in start..=i {
                    if at == i || !chars[at].is_alphanumeric() {
                        if at > part && at - part < i - start {
                            tokens.push(TextToken {
                                term: normalized(&chars[part..at].iter().collect::<String>()),
                                start_char: part as u32,
                                end_char: at as u32,
                                kind: TokenKind::Word,
                            });
                        }
                        part = at + 1;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    for alias in aliases {
        if alias.trim().is_empty() || alias.chars().count() > 64 {
            continue;
        }
        let needle = alias.chars().collect::<Vec<_>>();
        for start in 0..=chars.len().saturating_sub(needle.len()) {
            if start + needle.len() <= chars.len()
                && normalized(
                    &chars[start..start + needle.len()]
                        .iter()
                        .collect::<String>(),
                ) == normalized(alias)
            {
                tokens.push(TextToken {
                    term: normalized(alias),
                    start_char: start as u32,
                    end_char: (start + needle.len()) as u32,
                    kind: TokenKind::EntityAlias,
                });
            }
        }
    }
    if tokens.len() > 16384 {
        return Err(RetrievalError::Invalid);
    }
    Ok(tokens)
}
const FTS_STOPWORDS: &[&str] = &[
    "的", "了", "是", "在", "有", "和", "与", "或", "我", "我们", "你", "你们", "他", "她",
    "请问", "一下", "什么", "哪些", "多少", "怎么", "如何", "是否", "有没有", "可以", "这个",
    "那个", "的是", "了吗", "目前", "现在", "当前", "关于", "帮我", "查看", "吗", "呢", "啊",
    "工作", "进展", "情况", "状态", "怎样", "么样", "样了", "近期", "最近", "总结", "整理",
    "告诉", "还有", "已经", "正在", "怎么样", "刚才", "前面",
    "or", "and", "not", "the", "is", "in", "of", "to", "for", "on", "at", "by", "as", "an",
    "be", "it", "this", "that", "a", "are", "was", "were",
];

fn han_particle_or_delimiter(c: char) -> bool {
    !c.is_alphanumeric()
        || matches!(
            c,
            '与' | '和' | '或' | '的' | '了' | '吗' | '呢' | '啊' | '是' | '在' | '有'
                | '把' | '被' | '对' | '向' | '从' | '中' | '里' | '上' | '下'
        )
}

/// Extract clean informative terms (splitting on CJK particles and removing
/// conversational filler) for high-recall query matching and folder/filename scoring.
pub fn query_informative_terms(text: &str) -> Vec<String> {
    const PHRASE_STOPWORDS: &[&str] = &[
        "怎么样", "什么样", "有没有", "请问", "一下", "什么", "哪些", "多少", "怎么", "如何",
        "是否", "可以", "这个", "那个", "目前", "现在", "当前", "关于", "帮我", "查看", "工作",
        "进展", "情况", "状态", "怎样", "近期", "最近", "总结", "整理", "告诉", "还有", "已经",
        "正在",
    ];
    let mut cleaned = normalized(text);
    for filler in PHRASE_STOPWORDS {
        cleaned = cleaned.replace(filler, " ");
    }
    let mut raw_terms = BTreeSet::new();
    for segment in cleaned
        .split(han_particle_or_delimiter)
        .filter(|s| !s.is_empty())
    {
        if let Ok(tokens) = tokenize(segment, &[]) {
            for token in tokens {
                if token.kind != TokenKind::ShortFallback {
                    raw_terms.insert(token.term);
                }
            }
        }
    }
    let filtered: Vec<String> = raw_terms
        .iter()
        .filter(|term| {
            !FTS_STOPWORDS.contains(&term.as_str())
                && !(term.is_ascii() && term.len() < 2)
        })
        .cloned()
        .collect();
    if filtered.is_empty() {
        raw_terms
            .into_iter()
            .filter(|term| !(term.is_ascii() && term.len() < 2))
            .collect()
    } else {
        filtered
    }
}

pub fn literal_fts_expression(tokens: &[TextToken]) -> String {
    tokens
        .iter()
        .filter(|t| t.kind != TokenKind::ShortFallback)
        .map(|t| format!("\"{}\"", fts_term(&t.term)))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(128)
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Build an optional strict `AND` expression (filtering common stopwords) plus an `OR` fallback.
pub(crate) fn query_fts_expressions(tokens: &[TextToken]) -> (Option<String>, String) {
    let mut all_terms = BTreeSet::new();
    for token in tokens {
        if token.kind != TokenKind::ShortFallback && !(token.term.is_ascii() && token.term.len() < 2) {
            all_terms.insert(token.term.as_str());
        }
    }
    if all_terms.is_empty() {
        return (None, String::new());
    }
    let filtered: Vec<&str> = all_terms
        .iter()
        .copied()
        .filter(|term| !FTS_STOPWORDS.contains(term))
        .collect();
    let chosen: Vec<&str> = if filtered.is_empty() {
        all_terms.into_iter().collect()
    } else {
        filtered
    };
    let encoded: Vec<String> = chosen
        .into_iter()
        .take(128)
        .map(|term| format!("\"{}\"", fts_term(term)))
        .collect();
    let or_expr = encoded.join(" OR ");
    let and_expr = if (2..=8).contains(&encoded.len()) {
        Some(encoded.iter().take(6).cloned().collect::<Vec<_>>().join(" AND "))
    } else {
        None
    };
    (and_expr, or_expr)
}

/// Build `AND` + `OR` FTS expressions directly from natural-language query text,
/// splitting on CJK particles before bigram generation so reordered terms recall cleanly.
pub(crate) fn query_fts_expressions_for_text(
    text: &str,
    tokens: &[TextToken],
) -> (Option<String>, String) {
    let clean = query_informative_terms(text);
    if clean.is_empty() {
        return query_fts_expressions(tokens);
    }
    let encoded: Vec<String> = clean
        .iter()
        .take(128)
        .map(|term| format!("\"{}\"", fts_term(term)))
        .collect();
    let or_expr = encoded.join(" OR ");
    let and_expr = if (2..=8).contains(&encoded.len()) {
        Some(encoded.iter().take(6).cloned().collect::<Vec<_>>().join(" AND "))
    } else {
        None
    };
    (and_expr, or_expr)
}

#[cfg(test)]
mod structured_query_tests {
    use super::*;
    #[test]
    fn multi_term_task_queries_preserve_literal_terms_without_single_character_noise(){
        for query in ["灯塔","灯塔 说明 初稿","灯塔说明初稿 项目 背景","灯塔，初稿"]{assert!(task_title_matches("准备灯塔说明初稿",query),"{query}");}
        assert!(task_title_matches("Prepare AlphaBeta Draft","alphabeta background"));
        for query in ["银河 月报","备 东","   "]{assert!(!task_title_matches("准备灯塔说明初稿",query),"{query}");}
    }

    #[test]
    fn han_title_phrases_match_reordered_words_without_bridging_separators() {
        let phrases = han_task_title_phrases("报销凭证核对，项目 A");
        assert!(phrases.iter().any(|term| "查对这批报销凭证交给财务".contains(term)));
        assert!(!phrases.iter().any(|term| "发送项目凭证".contains(term)));
        assert!(han_task_title_phrases("报销、凭证").is_empty());
    }

    #[test]
    fn natural_language_queries_match_structured_facts_and_tasks() {
        assert!(structured_content_matches("北岸报价 82400 元 · 合同审批待签", "北岸报价审批通过了吗？"));
        assert!(structured_content_matches("河桥临时权限二十分钟 scope tag", "请问河桥权限的有效期是多少"));
        assert!(!structured_content_matches("灯塔内部灰度完成", "银河项目预算多少"));
    }

    #[test]
    fn query_fts_expressions_filters_stopwords_and_builds_and_tier() {
        let tokens = tokenize("请问 北岸 报价 的 审批", &[]).unwrap();
        let (and_expr, or_expr) = query_fts_expressions(&tokens);
        let and_str = and_expr.expect("expected AND tier for multi-term query");
        assert!(and_str.contains(&fts_term("北岸")));
        assert!(and_str.contains(&fts_term("报价")));
        assert!(and_str.contains(&fts_term("审批")));
        assert!(!and_str.contains(&fts_term("请问")));
        assert!(and_str.contains(" AND "));
        assert!(or_expr.contains(" OR "));

        let stop_only = tokenize("请问 可以", &[]).unwrap();
        let (stop_and, stop_or) = query_fts_expressions(&stop_only);
        assert!(stop_and.is_some());
        assert!(!stop_or.is_empty());
    }

    #[test]
    fn query_informative_terms_splits_particles_and_noise_for_chinese_questions() {
        let terms = query_informative_terms("权限穿测与梳理工作目前进展的怎么样了？");
        for expected in ["权限", "穿测", "梳理"] {
            assert!(
                terms.iter().any(|t| t == expected),
                "missing {expected} in {terms:?}"
            );
        }
        for noise in ["测与", "与梳", "理工", "作目", "前进", "展的", "的怎", "样了"] {
            assert!(
                !terms.iter().any(|t| t == noise),
                "unexpected noise {noise} in {terms:?}"
            );
        }
    }
}
