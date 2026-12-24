//! Rerank already authorized passages using query coverage and retrieval priors.
use crate::tokenizer::{TextToken, TokenKind, tokenize};
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::Hash;

pub struct Passage<'a> {
    pub text: &'a str,
    pub group: &'a str,
    /// Reciprocal-rank prior from the candidate generator.
    pub prior: f64,
    pub explicit: bool,
}

fn term(value: &str) -> &str {
    if value.len() > 5 && value.bytes().all(|c| c.is_ascii_lowercase()) {
        for suffix in ["ing", "ed", "s"] {
            if let Some(stem) = value.strip_suffix(suffix).filter(|stem| stem.len() >= 4) {
                return stem;
            }
        }
    }
    value
}

fn informative(word: &str) -> bool {
    !matches!(
        word,
        "a" | "an"
            | "the"
            | "i"
            | "me"
            | "my"
            | "he"
            | "she"
            | "they"
            | "their"
            | "it"
            | "her"
            | "his"
            | "you"
            | "your"
            | "is"
            | "was"
            | "were"
            | "be"
            | "been"
            | "are"
            | "do"
            | "did"
            | "does"
            | "in"
            | "of"
            | "to"
            | "at"
            | "for"
            | "on"
            | "and"
            | "or"
            | "with"
            | "by"
            | "from"
            | "what"
            | "which"
            | "when"
            | "where"
            | "who"
            | "why"
            | "how"
            | "about"
            | "that"
            | "this"
            | "请问"
            | "什么"
            | "是否"
            | "如何"
            | "怎么"
            | "哪些"
            | "哪个"
            | "能够"
            | "可以"
            | "一下"
            | "了吗"
            | "有没有"
            | "什么时"
            | "时候"
            | "是什"
            | "么时"
    )
}

fn terms(text: &str) -> BTreeSet<String> {
    // Passage extraction already limits size. The bound also applies to callers
    // that supply longer public evaluation passages.
    let input: String = text.chars().take(4096).collect();
    tokenize(&input, &[])
        .into_iter()
        .flatten()
        .filter(|token| token.kind != TokenKind::ShortFallback && informative(&token.term))
        .map(|token| term(&token.term).to_owned())
        .collect()
}

pub(crate) fn literal_anchor<'a>(
    document: &'a [TextToken],
    query: &[TextToken],
    literal: &str,
) -> Option<&'a TextToken> {
    let terms: BTreeSet<_> = query
        .iter()
        .filter(|token| token.kind != TokenKind::ShortFallback)
        .map(|token| token.term.as_str())
        .collect();
    let mut choices: Vec<_> = document
        .iter()
        .filter(|token| token.term == literal || terms.contains(token.term.as_str()))
        .collect();
    if choices.len() < 2 {
        return choices.pop();
    }
    let mut counts = BTreeMap::<&str, u32>::new();
    for token in &choices {
        *counts.entry(&token.term).or_default() += 1;
    }
    choices.into_iter().max_by_key(|token| {
        let weight = if token.term == literal {
            4
        } else if informative(&token.term) {
            2
        } else {
            0
        };
        (
            weight,
            std::cmp::Reverse(counts[token.term.as_str()]),
            std::cmp::Reverse(token.start_char),
        )
    })
}

pub fn rank_passages(question: &str, passages: &[Passage<'_>]) -> Vec<usize> {
    rank(question, passages, &[])
}

pub fn rank_temporal_passages(
    question: &str,
    passages: &[Passage<'_>],
    question_day: Option<NaiveDate>,
    source_days: &[Option<NaiveDate>],
) -> Vec<usize> {
    let time = crate::temporal::TemporalQuery::new(question, question_day);
    if !time.active() {
        return rank_passages(question, passages);
    }
    let mut event_terms = terms(question);
    for cue in memoweave_domain::calendar::mentions::calendar_mentions(question, question_day) {
        for word in terms(&cue.expression) {
            event_terms.remove(&word);
        }
    }
    event_terms.retain(|word| {
        !matches!(
            word.as_str(),
            "before"
                | "after"
                | "since"
                | "long"
                | "many"
                | "date"
                | "day"
                | "week"
                | "month"
                | "year"
        )
    });
    let scores: Vec<_> = passages
        .iter()
        .enumerate()
        .map(|(i, passage)| {
            time.evidence_score(
                passage.text,
                source_days.get(i).copied().flatten(),
                |clause| event_terms.is_empty() || !terms(clause).is_disjoint(&event_terms),
            )
        })
        .collect();
    rank(question, passages, &scores)
}

fn rank(question: &str, passages: &[Passage<'_>], temporal: &[f64]) -> Vec<usize> {
    let query = terms(question);
    let covered: Vec<_> = passages
        .iter()
        .map(|p| {
            terms(p.text)
                .intersection(&query)
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect();
    let mut frequency = BTreeMap::<&str, usize>::new();
    for terms in &covered {
        for token in terms {
            *frequency.entry(token).or_default() += 1;
        }
    }
    let weight = |token: &str| {
        (1.0 + passages.len() as f64 / (1.0 + frequency.get(token).copied().unwrap_or(0) as f64))
            .ln()
    };
    let total: f64 = query.iter().map(|t| weight(t)).sum();
    let scores: Vec<f64> = passages
        .iter()
        .zip(&covered)
        .enumerate()
        .map(|(i, (passage, words))| {
            let lexical: f64 = words.iter().map(|word| weight(word)).sum();
            let coverage = lexical / total.max(1.0);
            // Keep a meaningful prior for semantic matches without literal overlap.
            let prior = 16.0 * passage.prior;
            let time =
                temporal.get(i).copied().unwrap_or(0.) * (coverage + prior).clamp(0., 1.) * 0.35;
            coverage + prior + time + if passage.explicit { 1.25 } else { 0.0 }
        })
        .collect();
    let mut remaining: Vec<_> = (0..passages.len()).collect();
    let mut output = Vec::with_capacity(remaining.len());
    let mut groups = BTreeMap::<&str, usize>::new();
    let mut supplied = BTreeSet::<&str>::new();
    while !remaining.is_empty() {
        let score = |i: usize| {
            let novelty: f64 = covered[i]
                .iter()
                .filter(|w| !supplied.contains(w.as_str()))
                .map(|w| weight(w))
                .sum();
            let repeats = groups.get(passages[i].group).copied().unwrap_or(0);
            scores[i] + 0.25 * novelty / total.max(1.0) - (repeats as f64) * 0.12
        };
        let (slot, _) = remaining
            .iter()
            .enumerate()
            .min_by(|a, b| {
                let (a, b) = (*a.1, *b.1);
                score(b).total_cmp(&score(a)).then(a.cmp(&b))
            })
            .expect("remaining passages");
        let picked = remaining.swap_remove(slot);
        supplied.extend(covered[picked].iter().map(String::as_str));
        *groups.entry(passages[picked].group).or_default() += 1;
        output.push(picked);
    }
    output
}

/// Keep the strongest original-query hits, then interleave new evidence for
/// focused follow-up queries. A repeated reference consumes one slot.
pub fn interleave_facets<K: Eq + Hash>(
    lists: &[Vec<K>],
    direct_hits: usize,
    limit: usize,
) -> Vec<(usize, usize)> {
    let Some(primary) = lists.first() else {
        return vec![];
    };
    let lead = direct_hits.min(primary.len()).min(limit);
    let mut seen = HashSet::new();
    let mut selected = vec![];
    for (index, key) in primary.iter().take(lead).enumerate() {
        if seen.insert(key) {
            selected.push((0, index));
        }
    }
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    for offset in 0..longest {
        for pass in (1..lists.len()).chain(std::iter::once(0)) {
            if selected.len() == limit {
                return selected;
            }
            let index = offset + if pass == 0 { lead } else { 0 };
            if let Some(key) = lists[pass].get(index)
                && seen.insert(key)
            {
                selected.push((pass, index));
            }
        }
    }
    selected
}

/// Preserve leading original-query hits and give each focused search a chance
/// to add evidence not already covered by a delivered quote. Deferred quotes
/// stay available as fallback.
pub fn cover_facets<K: Eq + Hash>(
    lists: &[Vec<K>],
    direct_hits: usize,
    limit: usize,
    covers: impl Fn(&K, &K) -> bool,
) -> Vec<(usize, usize)> {
    if lists.len() < 2 || limit == 0 {
        return interleave_facets(lists, direct_hits, limit);
    }

    let direct = direct_hits.min(lists[0].len()).min(limit);
    let adds_evidence = |selected: &[(usize, usize)], pass: usize, index: usize| {
        let candidate = &lists[pass][index];
        selected.iter().all(|&(p, i)| {
            let prior = &lists[p][i];
            prior != candidate && !covers(prior, candidate)
        })
    };
    let mut selected = Vec::new();
    for index in 0..direct {
        if adds_evidence(&selected, 0, index) {
            selected.push((0, index));
        }
    }

    let mut cursor = vec![0; lists.len()];
    cursor[0] = direct;
    while selected.len() < limit {
        let before = selected.len();
        for pass in (1..lists.len()).chain(std::iter::once(0)) {
            while cursor[pass] < lists[pass].len() && selected.len() < limit {
                let index = cursor[pass];
                cursor[pass] += 1;
                if adds_evidence(&selected, pass, index) {
                    selected.push((pass, index));
                    break;
                }
            }
        }
        if before == selected.len() {
            break;
        }
    }

    if selected.len() < limit {
        let mut seen: HashSet<_> = selected.iter().map(|&(p, i)| &lists[p][i]).collect();
        for (pass, index) in interleave_facets(lists, direct_hits, usize::MAX) {
            if seen.insert(&lists[pass][index]) {
                selected.push((pass, index));
                if selected.len() == limit {
                    break;
                }
            }
        }
    }
    selected
}

pub fn largely_overlapping_spans(left: (u32, u32), right: (u32, u32)) -> bool {
    let shared = left.1.min(right.1).saturating_sub(left.0.max(right.0));
    let longest = left
        .1
        .saturating_sub(left.0)
        .max(right.1.saturating_sub(right.0));
    longest > 0 && 4 * u64::from(shared) >= 3 * u64::from(longest)
}

pub fn span_covers(covering: (u32, u32), candidate: (u32, u32)) -> bool {
    candidate.0 < candidate.1 && covering.0 <= candidate.0 && candidate.1 <= covering.1
}

/// Keep a complete parsed unit when it fits. For longer units, expand within
/// the budget and prefer nearby sentence boundaries.
pub fn context_span(text: &str, start: u32, end: u32, limit: u32) -> Option<(u32, u32)> {
    if start >= end || limit == 0 {
        return None;
    }
    let chars: Vec<_> = text.chars().collect();
    let (start, end, limit) = (start as usize, end as usize, limit as usize);
    if end > chars.len() || end - start >= limit {
        return None;
    }
    if chars.len() <= limit {
        return Some((0, chars.len() as u32));
    }
    let padding = limit - (end - start);
    let lower = start.saturating_sub(padding / 3);
    let upper = (lower + limit).min(chars.len());
    let lower = upper.saturating_sub(limit);
    let sentence_end = |c: char| matches!(c, '\n' | '。' | '！' | '？' | '.' | '!' | '?');
    let from = (lower..start.min(lower + 48))
        .find(|&i| sentence_end(chars[i]))
        .map_or(lower, |i| i + 1);
    let to = (end.max(upper.saturating_sub(48))..upper)
        .rev()
        .find(|&i| sentence_end(chars[i]))
        .map_or(upper, |i| i + 1);
    Some((from as u32, to as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_recall_keeps_direct_hits_and_admits_distinct_facet_evidence() {
        let lists = [vec![1, 2, 3, 4], vec![2, 10, 11], vec![20, 1, 21]];
        let selected = interleave_facets(&lists, 2, 6);
        assert_eq!(
            selected
                .iter()
                .map(|&(p, i)| lists[p][i])
                .collect::<Vec<_>>(),
            [1, 2, 20, 3, 10, 4]
        );
    }

    #[test]
    fn focused_search_can_skip_overlapping_anchors_and_supply_both_facets() {
        let lists = [vec![1, 2, 3], vec![1, 11, 4], vec![2, 12, 7]];
        let overlaps = |a: &u32, b: &u32| {
            [(*a, *b), (*b, *a)]
                .iter()
                .any(|pair| matches!(pair, (1, 11) | (2, 12)))
        };
        let selected = cover_facets(&lists, 2, 6, overlaps);
        assert_eq!(
            selected
                .iter()
                .map(|&(p, i)| lists[p][i])
                .collect::<Vec<_>>(),
            [1, 2, 4, 7, 3, 11]
        );
        assert!(cover_facets(&lists, 2, 0, overlaps).is_empty());
        assert_eq!(
            cover_facets(&lists[..1], 2, 3, overlaps),
            interleave_facets(&lists[..1], 2, 3)
        );
    }

    #[test]
    fn focused_search_preserves_the_unique_tail_of_an_overlapping_quote() {
        let direct = (0, 1200);
        let lists = [vec![direct, (400, 800)], vec![direct, (200, 1400)]];
        let selected = cover_facets(&lists, 2, 2, |&a, &b| span_covers(a, b));
        assert_eq!(selected, [(0, 0), (1, 1)]);
        assert!(span_covers(direct, (400, 800)));
        assert!(!span_covers((400, 800), direct));
    }

    #[test]
    fn short_unit_keeps_sentences_on_both_sides_of_the_search_hit() {
        let text = "草案。周一拟提交。周三取消。待通知";
        let limit = text.chars().count() as u32;
        let start = "草案。周一".chars().count() as u32;
        let end = start + "拟提交".chars().count() as u32;
        assert_eq!(context_span(text, start, end, limit), Some((0, limit)));
    }

    #[test]
    fn recall_promotes_distinct_evidence_and_preserves_unicode_positions() {
        let passages = [
            Passage {
                text: "张琳确认北岸报价",
                group: "first",
                prior: 0.02,
                explicit: false,
            },
            Passage {
                text: "张琳确认北岸报价",
                group: "first",
                prior: 0.02,
                explicit: false,
            },
            Passage {
                text: "复测报价为82400元，由张琳提交",
                group: "second",
                prior: 0.015,
                explicit: false,
            },
        ];
        let order = rank_passages("张琳提交的复测报价是多少", &passages);
        assert_eq!(order[0], 2);
        let text = "记。张琳确认✅北岸82400元。待复核。";
        let (start, end) = context_span(text, 5, 10, 14).unwrap();
        let context: String = text
            .chars()
            .skip(start as usize)
            .take((end - start) as usize)
            .collect();
        assert!(context.contains("认✅北岸8"));
        assert!(end - start <= 14);
    }
}
