//! Conservative, pure-Rust ASR hotword phonetic/homophone corrector (`热词纠偏`).
//!
//! Three strictly ordered, non-overlapping passes against original char spans:
//! 1. Explicit aliases (`wrong=>correct` / `wrong->correct`), longest first.
//! 2. ASCII/alphanumeric hotword casing (and single-space split like `Q 4` -> `Q4`).
//! 3. CJK toneless polyphonic pinyin & optional conservative fuzzy Mandarin matching.
//!
//! Never mutates already-locked spans, SenseVoice `<|...|>` tags, 1-char CJK terms,
//! common everyday stopwords, or ambiguous tied candidates.

pub use memoweave_desktop::HotwordReplacement;
use memoweave_ingestion::RepresentationView;
use pinyin::ToPinyinMulti;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::OnceLock,
};

const MIN_CJK_LEN: usize = 2;
const MAX_CJK_LEN: usize = 12;
const MIN_ASCII_LEN: usize = 2;
const MAX_ASCII_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordAlias {
    pub wrong: String,
    pub correct: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HotwordCorrectorConfig {
    pub enabled: bool,
    pub fuzzy_pinyin: bool,
    pub explicit_hotwords: Vec<String>,
    pub kb_hotwords: Vec<String>,
    pub aliases: Vec<HotwordAlias>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotwordCorrectionResult {
    pub text: String,
    pub replacements: Vec<HotwordReplacement>,
    pub changed: bool,
}

struct PendingEdit {
    start: usize,
    end: usize,
    to: String,
    reason: &'static str,
}

/// Splits raw hotword entries into `(explicit_hotwords, aliases)`.
/// Entries containing `=>` or `->` become aliases and also register `correct` as an explicit hotword.
pub fn parse_hotword_entries(raw: &[String]) -> (Vec<String>, Vec<HotwordAlias>) {
    let mut terms = Vec::new();
    let mut seen_terms = BTreeSet::new();
    let mut aliases = Vec::new();
    let mut seen_aliases = BTreeSet::new();
    let mut push_term = |s: &str| {
        let t = s.trim();
        if !t.is_empty() && seen_terms.insert(t.to_lowercase()) {
            terms.push(t.to_owned());
        }
    };
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let split = trimmed.split_once("=>").or_else(|| trimmed.split_once("->"));
        if let Some((w, c)) = split {
            let wrong = w.trim();
            let correct = c.trim();
            if wrong.is_empty() || correct.is_empty() {
                continue;
            }
            push_term(correct);
            if wrong != correct && seen_aliases.insert(wrong.to_lowercase()) {
                aliases.push(HotwordAlias {
                    wrong: wrong.to_owned(),
                    correct: correct.to_owned(),
                });
            }
        } else {
            push_term(trimmed);
        }
    }
    (terms, aliases)
}

pub fn build_config(
    raw_hotwords: &[String],
    kb_hotwords: Vec<String>,
    enabled: bool,
    fuzzy_pinyin: bool,
) -> HotwordCorrectorConfig {
    let (explicit_hotwords, aliases) = parse_hotword_entries(raw_hotwords);
    HotwordCorrectorConfig {
        enabled,
        fuzzy_pinyin,
        explicit_hotwords,
        kb_hotwords,
        aliases,
    }
}

pub fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}

pub fn is_valid_kb_hotword(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty()
        || s.contains('@')
        || s.contains("://")
        || s.contains("=>")
        || s.contains("->")
        || s.chars().any(char::is_control)
    {
        return false;
    }
    if s.is_ascii() {
        return (MIN_ASCII_LEN..=MAX_ASCII_LEN).contains(&s.len())
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && s.bytes().any(|b| b.is_ascii_alphabetic());
    }
    let count = s.chars().count();
    (MIN_CJK_LEN..=MAX_CJK_LEN).contains(&count) && s.chars().all(is_cjk)
}

fn is_stopword(word: &str) -> bool {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    let set = SET.get_or_init(|| {
        const WORDS: &[&str] = &[
            "我们", "你们", "他们", "她们", "它们", "自己", "大家", "知道", "可以", "因为",
            "所以", "如果", "但是", "不过", "而且", "然后", "现在", "已经", "没有", "不是",
            "就是", "今天", "明天", "昨天", "上午", "下午", "晚上", "问题", "时间", "工作",
            "需要", "应该", "必须", "确认", "预算", "计划", "进度", "项目", "负责", "万元",
            "以内", "以上", "一下", "一个", "一些", "一直", "一起", "一般", "重要", "主要",
            "开始", "结束", "完成", "继续", "进行", "处理", "修改", "查看", "检查", "测试",
            "发布", "更新", "同步", "记录", "保存", "删除", "打开", "关闭", "开启", "使用",
            "可能", "觉得", "认为", "希望", "感谢", "谢谢", "抱歉", "您好", "你好", "请问",
            "关于", "方面", "情况", "结果", "原因", "方案", "意见", "建议", "会议", "讨论",
            "决定", "安排", "通知", "联系", "配合", "支持", "推进", "跟进", "汇报", "总结",
            "内容", "资料", "文件", "图片", "语音", "窗口", "系统", "功能", "界面", "数据",
            "模型", "设置", "状态", "方式", "方法", "标准", "要求", "目标", "效果", "效率",
            "质量", "安全", "隐私", "权限", "正常", "异常", "失败", "成功", "通过", "返回",
            "进入", "退出", "显示", "隐藏", "提示", "说明", "描述", "备注", "其他", "所有",
            "全部", "部分", "相关", "具体", "详细", "简单", "复杂", "明显", "直接", "自动",
            "手动", "本地", "远程", "手机", "电脑", "桌面", "客户", "用户", "团队", "公司",
            "部门", "领导", "同事", "老师", "先生", "女士", "主任", "经理", "总监", "本周",
            "上周", "下周", "本月", "今年", "去年", "明年", "目前", "之前", "之后", "以后",
            "以前", "最近", "马上", "立刻", "稍后", "暂时", "大概", "左右", "非常", "比较",
            "特别", "完全", "基本", "确实", "其实", "当然", "还是", "或者", "以及", "包括",
            "比如", "例如", "另外", "此外", "同时", "因此", "总之", "最后", "首先", "其次",
            "第一", "第二", "第三",
        ];
        WORDS.iter().copied().collect()
    });
    set.contains(word)
}

fn plain_readings(c: char) -> Vec<String> {
    let Some(multi) = c.to_pinyin_multi() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for py in multi {
        let raw = py.plain();
        if raw.is_empty() {
            continue;
        }
        let norm = if raw.contains('ü') {
            raw.replace('ü', "v")
        } else {
            raw.to_owned()
        };
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    out
}

fn fuzzy_key(syl: &str, merge_fh: bool) -> String {
    let mut s = if let Some(rest) = syl.strip_prefix("zh") {
        format!("z{rest}")
    } else if let Some(rest) = syl.strip_prefix("ch") {
        format!("c{rest}")
    } else if let Some(rest) = syl.strip_prefix("sh") {
        format!("s{rest}")
    } else if let Some(rest) = syl.strip_prefix('l') {
        format!("n{rest}")
    } else {
        syl.to_owned()
    };
    if merge_fh && let Some(rest) = s.strip_prefix('f') {
        s = format!("h{rest}");
    }
    if let Some(stem) = s.strip_suffix("ing") {
        s = format!("{stem}in");
    } else if let Some(stem) = s.strip_suffix("eng") {
        s = format!("{stem}en");
    } else if let Some(stem) = s.strip_suffix("ang") {
        s = format!("{stem}an");
    }
    s
}

fn readings_exact_match(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| b.iter().any(|y| x == y))
}

fn readings_fuzzy_match(a: &[String], b: &[String], merge_fh: bool) -> bool {
    // Use only the source character's primary reading for fuzzy matching so rare archaic
    // heteronyms (e.g. "次" -> archaic "zi") never trigger false-positive fuzzy rewrites.
    let Some(primary) = a.first() else {
        return false;
    };
    let fx = fuzzy_key(primary, merge_fh);
    b.iter().any(|y| fx == fuzzy_key(y, merge_fh))
}

fn span_unlocked(locked: &[bool], start: usize, end: usize) -> bool {
    !locked[start..end].iter().any(|&v| v)
}

fn is_ascii_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn ascii_boundary_ok(chars: &[char], start: usize, end: usize) -> bool {
    let left_ok = start == 0 || !is_ascii_word_char(chars[start - 1]);
    let right_ok = end == chars.len() || !is_ascii_word_char(chars[end]);
    left_ok && right_ok
}

fn lock_sensevoice_tags(chars: &[char], locked: &mut [bool]) {
    let n = chars.len();
    let mut i = 0;
    while i + 3 < n {
        if chars[i] == '<' && chars[i + 1] == '|' {
            let max_end = (i + 34).min(n.saturating_sub(1));
            let mut j = i + 2;
            while j < max_end {
                if chars[j] == '|' && chars[j + 1] == '>' {
                    locked[i..=j + 1].fill(true);
                    i = j + 1;
                    break;
                }
                if chars[j] == '<' || chars[j] == '>' {
                    break;
                }
                j += 1;
            }
        }
        i += 1;
    }
}

fn apply_alias_pass(
    chars: &[char],
    locked: &mut [bool],
    aliases: &[HotwordAlias],
    edits: &mut Vec<PendingEdit>,
) {
    let mut ordered: Vec<(Vec<char>, &str, bool)> = aliases
        .iter()
        .filter_map(|a| {
            let w = a.wrong.trim();
            let c = a.correct.trim();
            if w.is_empty() || c.is_empty() || w == c {
                return None;
            }
            Some((w.chars().collect::<Vec<_>>(), c, w.is_ascii()))
        })
        .collect();
    ordered.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

    let n = chars.len();
    for (w_chars, correct, ascii_only) in ordered {
        let len = w_chars.len();
        if len == 0 || len > n {
            continue;
        }
        let mut i = 0;
        while i + len <= n {
            if span_unlocked(locked, i, i + len) {
                let matched = if ascii_only {
                    ascii_boundary_ok(chars, i, i + len)
                        && chars[i..i + len]
                            .iter()
                            .zip(w_chars.iter())
                            .all(|(a, b)| a.eq_ignore_ascii_case(b))
                } else {
                    chars[i..i + len] == w_chars[..]
                };
                if matched {
                    locked[i..i + len].fill(true);
                    let src: String = chars[i..i + len].iter().collect();
                    if src != correct {
                        edits.push(PendingEdit {
                            start: i,
                            end: i + len,
                            to: correct.to_owned(),
                            reason: "alias",
                        });
                    }
                    i += len;
                    continue;
                }
            }
            i += 1;
        }
    }
}

fn short_letter_digit_split(term: &str) -> Option<usize> {
    let bytes = term.as_bytes();
    if !(2..=4).contains(&bytes.len()) || !bytes.iter().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let split = bytes.iter().position(|b| b.is_ascii_digit())?;
    if (1..=2).contains(&split) && bytes[..split].iter().all(|b| b.is_ascii_alphabetic()) {
        Some(split)
    } else {
        None
    }
}

fn apply_ascii_pass(
    chars: &[char],
    locked: &mut [bool],
    config: &HotwordCorrectorConfig,
    edits: &mut Vec<PendingEdit>,
) {
    let mut seen = BTreeSet::new();
    let mut terms: Vec<(&str, Vec<char>, Option<usize>)> = Vec::new();
    for raw in config.explicit_hotwords.iter().chain(config.kb_hotwords.iter()) {
        let t = raw.trim();
        if !(MIN_ASCII_LEN..=MAX_ASCII_LEN).contains(&t.len())
            || !t.is_ascii()
            || !t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !t.bytes().any(|b| b.is_ascii_alphabetic())
        {
            continue;
        }
        if seen.insert(t.to_ascii_lowercase()) {
            terms.push((t, t.chars().collect(), short_letter_digit_split(t)));
        }
    }
    terms.sort_by(|a, b| b.1.len().cmp(&a.1.len()));

    let n = chars.len();
    for (term, t_chars, split_opt) in terms {
        let len = t_chars.len();
        let mut i = 0;
        while i < n {
            if i + len <= n
                && span_unlocked(locked, i, i + len)
                && ascii_boundary_ok(chars, i, i + len)
                && chars[i..i + len]
                    .iter()
                    .zip(t_chars.iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                locked[i..i + len].fill(true);
                if chars[i..i + len] != t_chars[..] {
                    edits.push(PendingEdit {
                        start: i,
                        end: i + len,
                        to: term.to_owned(),
                        reason: "ascii_case",
                    });
                }
                i += len;
                continue;
            }
            if let Some(k) = split_opt
                && i + len + 1 <= n
                && span_unlocked(locked, i, i + len + 1)
                && ascii_boundary_ok(chars, i, i + len + 1)
                && chars[i + k] == ' '
                && chars[i..i + k]
                    .iter()
                    .zip(t_chars[..k].iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
                && chars[i + k + 1..i + len + 1]
                    .iter()
                    .zip(t_chars[k..].iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
            {
                locked[i..i + len + 1].fill(true);
                edits.push(PendingEdit {
                    start: i,
                    end: i + len + 1,
                    to: term.to_owned(),
                    reason: "ascii_case",
                });
                i += len + 1;
                continue;
            }
            i += 1;
        }
    }
}

struct CompiledCjk {
    text: String,
    chars: Vec<char>,
    readings: Vec<Vec<String>>,
    is_explicit: bool,
}

fn compile_cjk_candidates(config: &HotwordCorrectorConfig) -> Vec<Vec<CompiledCjk>> {
    let mut merged: BTreeMap<String, bool> = BTreeMap::new();
    for raw in &config.kb_hotwords {
        let t = raw.trim();
        if !t.is_empty() {
            merged.entry(t.to_owned()).or_insert(false);
        }
    }
    for raw in &config.explicit_hotwords {
        let t = raw.trim();
        if !t.is_empty() {
            merged.insert(t.to_owned(), true);
        }
    }
    let mut by_len: Vec<Vec<CompiledCjk>> = (0..=MAX_CJK_LEN).map(|_| Vec::new()).collect();
    for (text, is_explicit) in merged {
        let chars: Vec<char> = text.chars().collect();
        let len = chars.len();
        if !(MIN_CJK_LEN..=MAX_CJK_LEN).contains(&len)
            || !chars.iter().all(|&c| is_cjk(c))
            || is_stopword(&text)
        {
            continue;
        }
        let readings: Vec<Vec<String>> = chars.iter().map(|&c| plain_readings(c)).collect();
        if readings.iter().any(Vec::is_empty) {
            continue;
        }
        by_len[len].push(CompiledCjk {
            text,
            chars,
            readings,
            is_explicit,
        });
    }
    by_len
}

fn score_cjk_candidate(
    window: &[char],
    win_readings: &[Vec<String>],
    cand: &CompiledCjk,
    fuzzy_enabled: bool,
) -> Option<((bool, bool, usize), &'static str)> {
    let len = window.len();
    let exact_chars = window
        .iter()
        .zip(cand.chars.iter())
        .filter(|(a, b)| a == b)
        .count();
    let exact_all = (0..len).all(|k| readings_exact_match(&win_readings[k], &cand.readings[k]));
    if exact_all {
        return Some(((true, cand.is_explicit, exact_chars), "exact_pinyin"));
    }
    if !fuzzy_enabled {
        return None;
    }
    let merge_fh = len >= 3 || exact_chars >= 1;
    let mut exact_syl = 0usize;
    let mut fuzzy_only = 0usize;
    for k in 0..len {
        if readings_exact_match(&win_readings[k], &cand.readings[k]) {
            exact_syl += 1;
        } else if readings_fuzzy_match(&win_readings[k], &cand.readings[k], merge_fh) {
            fuzzy_only += 1;
        } else {
            return None;
        }
    }
    if exact_syl >= 1 && fuzzy_only <= len / 2 + 1 {
        Some(((false, cand.is_explicit, exact_chars), "fuzzy_pinyin"))
    } else {
        None
    }
}

fn apply_cjk_pass(
    chars: &[char],
    locked: &mut [bool],
    config: &HotwordCorrectorConfig,
    edits: &mut Vec<PendingEdit>,
) {
    let by_len = compile_cjk_candidates(config);
    let max_len = by_len
        .iter()
        .enumerate()
        .rev()
        .find_map(|(l, v)| (!v.is_empty()).then_some(l))
        .unwrap_or(0);
    if max_len < MIN_CJK_LEN {
        return;
    }
    let n = chars.len();
    let mut run_start = 0;
    while run_start < n {
        if locked[run_start] || !is_cjk(chars[run_start]) {
            run_start += 1;
            continue;
        }
        let mut run_end = run_start + 1;
        while run_end < n && !locked[run_end] && is_cjk(chars[run_end]) {
            run_end += 1;
        }
        if run_end - run_start < MIN_CJK_LEN {
            run_start = run_end;
            continue;
        }
        let run_readings: Vec<Vec<String>> =
            chars[run_start..run_end].iter().map(|&c| plain_readings(c)).collect();
        let mut pos = run_start;
        while pos + MIN_CJK_LEN <= run_end {
            let limit = (run_end - pos).min(max_len);
            let mut advance = 1usize;
            for len in (MIN_CJK_LEN..=limit).rev() {
                let cands = &by_len[len];
                if cands.is_empty() {
                    continue;
                }
                let window = &chars[pos..pos + len];
                if cands.iter().any(|c| c.chars == window) {
                    locked[pos..pos + len].fill(true);
                    advance = len;
                    break;
                }
                let win_str: String = window.iter().collect();
                if is_stopword(&win_str) {
                    continue;
                }
                let rel = pos - run_start;
                let win_py = &run_readings[rel..rel + len];
                let mut best: Option<((bool, bool, usize), &CompiledCjk, &'static str)> = None;
                let mut tied = false;
                for cand in cands {
                    let Some((score, reason)) =
                        score_cjk_candidate(window, win_py, cand, config.fuzzy_pinyin)
                    else {
                        continue;
                    };
                    match best {
                        None => best = Some((score, cand, reason)),
                        Some((bs, _, _)) if score > bs => {
                            best = Some((score, cand, reason));
                            tied = false;
                        }
                        Some((bs, _, _)) if score == bs => tied = true,
                        _ => {}
                    }
                }
                if let Some((_, cand, reason)) = best {
                    locked[pos..pos + len].fill(true);
                    if !tied {
                        edits.push(PendingEdit {
                            start: pos,
                            end: pos + len,
                            to: cand.text.clone(),
                            reason,
                        });
                    }
                    advance = len;
                    break;
                }
            }
            pos += advance;
        }
        run_start = run_end;
    }
}

/// Applies conservative hotword correction to `text`.
/// All `start_char..end_char` spans reference character indices in the original `text`.
pub fn correct_hotwords(text: &str, config: &HotwordCorrectorConfig) -> HotwordCorrectionResult {
    let unchanged = || HotwordCorrectionResult {
        text: text.to_owned(),
        replacements: Vec::new(),
        changed: false,
    };
    if !config.enabled
        || text.is_empty()
        || (config.explicit_hotwords.is_empty()
            && config.kb_hotwords.is_empty()
            && config.aliases.is_empty())
    {
        return unchanged();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut locked = vec![false; chars.len()];
    let mut edits = Vec::new();
    lock_sensevoice_tags(&chars, &mut locked);
    apply_alias_pass(&chars, &mut locked, &config.aliases, &mut edits);
    apply_ascii_pass(&chars, &mut locked, config, &mut edits);
    apply_cjk_pass(&chars, &mut locked, config, &mut edits);
    if edits.is_empty() {
        return unchanged();
    }
    edits.sort_by_key(|e| e.start);
    let mut out = String::with_capacity(text.len());
    let mut replacements = Vec::with_capacity(edits.len());
    let mut cursor = 0usize;
    for edit in edits {
        for &c in &chars[cursor..edit.start] {
            out.push(c);
        }
        let from: String = chars[edit.start..edit.end].iter().collect();
        out.push_str(&edit.to);
        replacements.push(HotwordReplacement {
            from,
            to: edit.to,
            start_char: edit.start,
            end_char: edit.end,
            reason: edit.reason.to_owned(),
        });
        cursor = edit.end;
    }
    for &c in &chars[cursor..] {
        out.push(c);
    }
    let changed = out != text;
    HotwordCorrectionResult {
        text: out,
        replacements,
        changed,
    }
}

/// Applies hotword correction once to `view.units` in place and records unmodified
/// `raw_asr_text` + `hotword_replacements` provenance inside `namespace`'s `metadata`.
/// Returns `true` only if at least one unit actually changed (caller must republish `view`).
pub(crate) fn apply_to_representation_view(
    view: &mut RepresentationView,
    namespace: &str,
    config: &HotwordCorrectorConfig,
) -> bool {
    if !config.enabled || view.units.is_empty() {
        return false;
    }
    if view
        .extensions
        .iter()
        .find(|e| e.namespace == namespace)
        .and_then(|e| e.payload.get("metadata"))
        .and_then(|m| m.get("raw_asr_text"))
        .is_some()
    {
        return false;
    }
    let raw_units: Vec<String> = view.units.iter().map(|u| u.text.clone()).collect();
    let mut any_changed = false;
    let mut all_reps = Vec::new();
    for (idx, unit) in view.units.iter_mut().enumerate() {
        let res = correct_hotwords(&unit.text, config);
        if res.changed {
            any_changed = true;
            unit.text = res.text;
            for rep in res.replacements {
                all_reps.push(serde_json::json!({
                    "unit_index": idx,
                    "from": rep.from,
                    "to": rep.to,
                    "start_char": rep.start_char,
                    "end_char": rep.end_char,
                    "reason": rep.reason,
                }));
            }
        }
    }
    if !any_changed {
        return false;
    }
    let raw_asr_text = raw_units
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(ext) = view.extensions.iter_mut().find(|e| e.namespace == namespace) {
        if !ext.payload.is_object() {
            ext.payload = serde_json::json!({});
        }
        if !ext.payload["metadata"].is_object() {
            ext.payload["metadata"] = serde_json::json!({});
        }
        ext.payload["metadata"]["raw_asr_text"] = serde_json::Value::String(raw_asr_text);
        ext.payload["metadata"]["hotword_replacements"] = serde_json::Value::Array(all_reps);
        if raw_units.len() > 1 {
            ext.payload["metadata"]["raw_asr_units"] = serde_json::json!(raw_units);
        }
    }
    true
}

/// Ensures `raw_asr_text` (and `raw_asr_units` when >1 unit) is recorded once on the target
/// extension namespace without overwriting an already captured original ASR transcript.
pub(crate) fn ensure_raw_asr_text_metadata(
    view: &mut RepresentationView,
    namespace: &str,
    raw_units: &[String],
) {
    let raw_asr_text = raw_units
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if raw_asr_text.is_empty() {
        return;
    }
    let ext = if let Some(existing) = view.extensions.iter_mut().find(|e| e.namespace == namespace) {
        existing
    } else {
        view.extensions.push(memoweave_ingestion::RepresentationExtension {
            namespace: namespace.to_owned(),
            schema_version: 1,
            artifact: memoweave_ingestion::TextArtifact::Transcript,
            payload: serde_json::json!({ "metadata": {} }),
            dependencies: vec![],
        });
        view.extensions.last_mut().expect("just pushed")
    };
    if !ext.payload.is_object() {
        ext.payload = serde_json::json!({});
    }
    if !ext.payload["metadata"].is_object() {
        ext.payload["metadata"] = serde_json::json!({});
    }
    if ext.payload["metadata"].get("raw_asr_text").is_none() {
        ext.payload["metadata"]["raw_asr_text"] = serde_json::Value::String(raw_asr_text);
        if raw_units.len() > 1 {
            ext.payload["metadata"]["raw_asr_units"] = serde_json::json!(raw_units);
        }
    }
}

/// Retroactively applies current hotword rules to `view.units`, preserving any previously
/// stored `raw_asr_text` and appending new replacement entries. Returns exact replacement count.
pub(crate) fn reapply_to_representation_view(
    view: &mut RepresentationView,
    namespace: &str,
    config: &HotwordCorrectorConfig,
) -> usize {
    if !config.enabled || view.units.is_empty() {
        return 0;
    }
    let raw_units: Vec<String> = view.units.iter().map(|u| u.text.clone()).collect();
    let mut new_reps = Vec::new();
    for (idx, unit) in view.units.iter_mut().enumerate() {
        let res = correct_hotwords(&unit.text, config);
        if res.changed {
            unit.text = res.text;
            for rep in res.replacements {
                new_reps.push(serde_json::json!({
                    "unit_index": idx,
                    "from": rep.from,
                    "to": rep.to,
                    "start_char": rep.start_char,
                    "end_char": rep.end_char,
                    "reason": rep.reason,
                }));
            }
        }
    }
    if new_reps.is_empty() {
        return 0;
    }
    let count = new_reps.len();
    ensure_raw_asr_text_metadata(view, namespace, &raw_units);
    if let Some(ext) = view.extensions.iter_mut().find(|e| e.namespace == namespace) {
        let arr = ext.payload["metadata"]["hotword_replacements"]
            .as_array_mut()
            .cloned()
            .unwrap_or_default();
        let mut combined = arr;
        combined.extend(new_reps);
        ext.payload["metadata"]["hotword_replacements"] = serde_json::Value::Array(combined);
    }
    count
}

/// Extracts persisted `raw_asr_text` and `hotword_replacements` provenance from a representation view.
pub(crate) fn extract_hotword_provenance(
    view: Option<&RepresentationView>,
) -> (Option<String>, Vec<memoweave_desktop::HotwordReplacementProvenance>) {
    let Some(view) = view else {
        return (None, vec![]);
    };
    for ext in &view.extensions {
        let Some(meta) = ext.payload.get("metadata") else {
            continue;
        };
        let raw = meta
            .get("raw_asr_text")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(16_000).collect::<String>());
        let reps: Vec<memoweave_desktop::HotwordReplacementProvenance> = meta
            .get("hotword_replacements")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        if raw.is_some() || !reps.is_empty() {
            return (raw, reps);
        }
    }
    (None, vec![])
}

#[path = "hotword_edit_suggest.rs"]
mod edit_suggest;
pub use edit_suggest::{HotwordSuggestionCandidate, extract_edit_hotword_candidates};

#[cfg(test)]
#[path = "hotword_corrector_tests.rs"]
mod tests;
