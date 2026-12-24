//! Deterministic local Smart Curation (`智能梳理`) & business-date extraction for Knowledge Base.
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{KbStore, StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms, parse_occurred_ms},
};
use chrono::NaiveDate;
use memoweave_desktop::{
    KbCurateGraphResult, KbCurateTimelineResult, KbDuplicateGroup, KbGraphNode, UiError,
};
use memoweave_domain::{EntityId, SourceRef};
use memoweave_memory::EntityKind;
use memoweave_policy::{Stage, UseScope};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub(crate) struct DocBusinessMeta {
    pub title: String,
    pub occurred_date: Option<String>,
    pub occurred_time: String,
    pub projects: Vec<String>,
    pub decisions: Vec<String>,
    pub topics: Vec<String>,
    pub todos: Vec<(String, bool)>,
    pub summary: String,
}

fn short_hash(seed: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(seed.as_bytes()));
    hex[..16].to_owned()
}

fn clean_value(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '*' | '`' | '"' | '\'' | '“' | '”' | '「' | '」' | '《' | '》' | '[' | ']' | ' '
            )
        })
        .trim()
        .to_owned()
}

/// Canonical title normalization shared across folder import, smart curation, and graph projection:
/// trims whitespace, lowercases ASCII, strips leading/trailing punctuation and outer matching
/// brackets, and collapses internal whitespace into single spaces.
pub(crate) fn normalize_canonical_title(s: &str) -> String {
    let strip_punct = |c: char| -> bool {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '`'
                    | '*'
                    | '~'
                    | '#'
                    | '-'
                    | '_'
                    | '.'
                    | ','
                    | ';'
                    | ':'
                    | '!'
                    | '?'
                    | '/'
                    | '\\'
                    | '|'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '。'
                    | '，'
                    | '、'
                    | '；'
                    | '：'
                    | '！'
                    | '？'
                    | '·'
                    | '—'
                    | '…'
            )
    };
    let bracket_pairs = [
        ('[', ']'),
        ('(', ')'),
        ('{', '}'),
        ('<', '>'),
        ('「', '」'),
        ('『', '』'),
        ('《', '》'),
        ('【', '】'),
        ('（', '）'),
        ('〈', '〉'),
    ];
    let mut trimmed = s.trim();
    loop {
        let before = trimmed;
        trimmed = trimmed.trim_matches(strip_punct);
        for (open, close) in bracket_pairs {
            if let Some(inner) = trimmed
                .strip_prefix(open)
                .and_then(|rest| rest.strip_suffix(close))
            {
                let candidate = inner.trim();
                if !candidate.is_empty() {
                    trimmed = candidate;
                }
            }
        }
        if trimmed == before {
            break;
        }
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_space = false;
        }
    }
    out.trim_end().to_owned()
}

fn parse_date_in_str(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    // 1. YYYY-MM-DD or YYYY/MM/DD
    if bytes.len() >= 10 {
        for i in 0..=bytes.len() - 10 {
            let chunk = &bytes[i..i + 10];
            if chunk[0..4].iter().all(u8::is_ascii_digit)
                && matches!(chunk[4], b'-' | b'/')
                && chunk[5..7].iter().all(u8::is_ascii_digit)
                && matches!(chunk[7], b'-' | b'/')
                && chunk[8..10].iter().all(u8::is_ascii_digit)
            {
                let norm = format!(
                    "{}-{}-{}",
                    std::str::from_utf8(&chunk[0..4]).ok()?,
                    std::str::from_utf8(&chunk[5..7]).ok()?,
                    std::str::from_utf8(&chunk[8..10]).ok()?
                );
                if let Ok(d) = NaiveDate::parse_from_str(&norm, "%Y-%m-%d")
                    && (2000..=2099).contains(&d.year())
                {
                    return Some(d.format("%Y-%m-%d").to_string());
                }
            }
        }
    }
    // 2. YYYY年MM月DD日
    if let Some(y_idx) = s.find('年') {
        let prefix = &s[..y_idx];
        let y_digits: String = prefix.chars().rev().take(4).collect::<String>().chars().rev().collect();
        if y_digits.len() == 4 && y_digits.bytes().all(|b| b.is_ascii_digit()) {
            let rest = &s[y_idx + '年'.len_utf8()..];
            if let Some(m_idx) = rest.find('月') {
                let m_str = rest[..m_idx].trim();
                let rest2 = &rest[m_idx + '月'.len_utf8()..];
                let d_digits: String = rest2.chars().take_while(|c| c.is_ascii_digit()).collect();
                if let (Ok(y), Ok(m), Ok(d)) = (
                    y_digits.parse::<i32>(),
                    m_str.parse::<u32>(),
                    d_digits.parse::<u32>(),
                ) && let Some(nd) = NaiveDate::from_ymd_opt(y, m, d)
                    && (2000..=2099).contains(&nd.year())
                {
                    return Some(nd.format("%Y-%m-%d").to_string());
                }
            }
        }
    }
    // 3. Compact YYYYMMDD (e.g., 20261214 in filenames)
    if bytes.len() >= 8 {
        for i in 0..=bytes.len() - 8 {
            let chunk = &bytes[i..i + 8];
            let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            let next_digit = i + 8 < bytes.len() && bytes[i + 8].is_ascii_digit();
            if !prev_digit && !next_digit && chunk.iter().all(u8::is_ascii_digit) {
                let norm = format!(
                    "{}-{}-{}",
                    std::str::from_utf8(&chunk[0..4]).ok()?,
                    std::str::from_utf8(&chunk[4..6]).ok()?,
                    std::str::from_utf8(&chunk[6..8]).ok()?
                );
                if let Ok(d) = NaiveDate::parse_from_str(&norm, "%Y-%m-%d")
                    && (2015..=2035).contains(&d.year())
                {
                    return Some(d.format("%Y-%m-%d").to_string());
                }
            }
        }
    }
    None
}

fn parse_time_in_str(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.len() < 5 {
        return None;
    }
    for i in 0..=bytes.len() - 5 {
        let c = &bytes[i..i + 5];
        if c[0].is_ascii_digit()
            && c[1].is_ascii_digit()
            && c[2] == b':'
            && c[3].is_ascii_digit()
            && c[4].is_ascii_digit()
        {
            let h: u32 = std::str::from_utf8(&c[0..2]).ok()?.parse().ok()?;
            let m: u32 = std::str::from_utf8(&c[3..5]).ok()?.parse().ok()?;
            if h < 24 && m < 60 {
                return Some(format!("{h:02}:{m:02}"));
            }
        }
    }
    None
}

use chrono::Datelike;

fn clean_filename_stem(filename: &str) -> String {
    let leaf = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let stem = leaf
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(leaf)
        .trim();
    // Strip leading date prefix YYYY-MM-DD_ or numeric index 01_
    let stripped = if stem.len() > 11
        && stem.as_bytes()[4] == b'-'
        && stem.as_bytes()[7] == b'-'
        && matches!(stem.as_bytes()[10], b'_' | b'-' | b' ')
    {
        &stem[11..]
    } else if let Some((head, tail)) = stem.split_once('_')
        && !head.is_empty()
        && head.len() <= 3
        && head.bytes().all(|b| b.is_ascii_digit())
    {
        tail
    } else {
        stem
    };
    stripped.replace('_', " · ").trim().to_owned()
}

fn strip_heading_numbering(raw: &str) -> String {
    let s = raw.trim();
    // Strip leading "1. ", "1、", "一、", "（1）", "(1) ", "Step 1:" style prefixes
    let mut rest = s;
    for prefix in [
        "一、", "二、", "三、", "四、", "五、", "六、", "七、", "八、", "九、", "十、",
    ] {
        if let Some(after) = rest.strip_prefix(prefix) {
            rest = after.trim();
            break;
        }
    }
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len > 0 && digits_len <= 3 {
        let tail = &rest[digits_len..];
        if let Some(after) = tail
            .strip_prefix(". ")
            .or_else(|| tail.strip_prefix('.'))
            .or_else(|| tail.strip_prefix('、'))
            .or_else(|| tail.strip_prefix(')'))
            .or_else(|| tail.strip_prefix('）'))
            .or_else(|| tail.strip_prefix(':'))
            .or_else(|| tail.strip_prefix('：'))
        {
            rest = after.trim();
        }
    }
    clean_value(rest)
}

/// Reject generic structural Markdown section headings so they NEVER pollute the Graph as
/// bogus `项目` or `主题` nodes (`GTFUNC-R17-08` & `GTUI-R17-02`).
pub(crate) fn is_boilerplate_heading(raw: &str) -> bool {
    let h = strip_heading_numbering(raw);
    if h.chars().count() < 2 {
        return true;
    }
    let exact_stop = [
        "项目摘要",
        "项目概览",
        "项目背景",
        "项目目标",
        "项目进展",
        "项目总结",
        "项目风险",
        "项目计划",
        "项目成员",
        "项目信息",
        "项目里程碑",
        "项目介绍",
        "项目说明",
        "项目现状",
        "项目回顾",
        "项目清单",
        "跨项目周会",
        "跨项目同步",
        "跨项目进展",
        "背景",
        "背景与目标",
        "目标",
        "核心目标",
        "核心功能规划",
        "功能规划",
        "规划",
        "核心结论",
        "核心决策",
        "关键决策",
        "决策记录",
        "决策",
        "结论",
        "历史遗留结论",
        "遗留问题",
        "总结",
        "复盘总结",
        "概览",
        "概述",
        "摘要",
        "引言",
        "简介",
        "前言",
        "目录",
        "备注",
        "附录",
        "参考",
        "参考资料",
        "基本信息",
        "文档信息",
        "会议信息",
        "会议纪要",
        "会议议程",
        "议程",
        "讨论内容",
        "讨论要点",
        "视觉与交互讨论要点",
        "选型讨论",
        "参与人员",
        "参会人员",
        "参会人",
        "待办",
        "待办事项",
        "待办清单",
        "后续待办",
        "待确认事项",
        "行动项",
        "下一步",
        "后续计划",
        "下周计划",
        "本周完成",
        "本周进展",
        "试点进展",
        "进展同步",
        "里程碑",
        "排期",
        "排期计划",
        "交付安排",
        "时间线",
        "风险",
        "风险与问题",
        "风险评估",
        "风险清单",
        "风险与决策",
        "问题与风险",
        "排查记录",
        "验证结果",
        "验收细则",
        "验收标准",
        "规范细则",
        "演示流程",
        "设计重点",
        "竞品对标结论",
        "主要内容",
        "核心议题",
        "更新日志",
        "变更记录",
        "overview",
        "summary",
        "background",
        "goals",
        "agenda",
        "todo",
        "todos",
        "action items",
        "next steps",
        "notes",
        "risks",
        "milestones",
        "conclusion",
        "references",
    ];
    let lower = h.to_ascii_lowercase();
    if exact_stop.iter().any(|s| *s == h || *s == lower) {
        return true;
    }
    let boilerplate_suffixes = [
        "摘要",
        "概览",
        "概述",
        "背景",
        "与目标",
        "核心目标",
        "总结",
        "清单",
        "细则",
        "排查记录",
        "变更记录",
        "决策记录",
        "计划",
        "安排",
        "待办",
        "事项",
        "进展",
        "流程",
        "结论",
        "决策",
        "讨论",
        "要点",
        "功能规划",
        "说明",
        "备注",
        "目录",
        "人员",
        "基本信息",
        "风险评估",
        "验证结果",
        "里程碑",
        "纪要",
    ];
    boilerplate_suffixes.iter().any(|suf| h.ends_with(suf))
}

/// Split compound project expressions on `&`, `＆`, `、`, `,`, `，`, `;`, `；`, `|`, `/`, `+`, `＋`,
/// and Chinese `和` / `与` (`"Q4商业化 & 织记知识库"` -> `["Q4商业化", "织记知识库"]`).
pub(crate) fn split_compound_projects(tail: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    for raw in tail.split(['&', '＆', '+', '＋', '、', ',', '，', ';', '；', '|', '/']) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Also split on explicit conjunctions (" 和 ", " 与 ", or Chinese "和" between two >=2-char tokens)
        let mut sub_parts: Vec<&str> = Vec::new();
        if trimmed.contains(" 和 ") {
            sub_parts.extend(trimmed.split(" 和 "));
        } else if trimmed.contains(" 与 ") {
            sub_parts.extend(trimmed.split(" 与 "));
        } else if let Some((lhs, rhs)) = trimmed.split_once('和')
            && lhs.trim().chars().count() >= 2
            && rhs.trim().chars().count() >= 2
        {
            sub_parts.push(lhs);
            sub_parts.push(rhs);
        } else {
            sub_parts.push(trimmed);
        }
        for part in sub_parts {
            let clean = part.split(['（', '(', '—', '·']).next().unwrap_or(part);
            let clean = clean_value(clean);
            if clean.chars().count() >= 2
                && clean.chars().count() <= 36
                && !is_boilerplate_heading(&clean)
                && !clean.contains("跨项目")
            {
                pieces.push(clean);
            }
        }
    }
    pieces
}

fn push_unique(list: &mut Vec<String>, item: String, max_len: usize) {
    let clean = clean_value(&item);
    if clean.chars().count() < 2 || clean.chars().count() > max_len {
        return;
    }
    if !list.iter().any(|existing| existing.eq_ignore_ascii_case(&clean)) {
        list.push(clean);
    }
}

pub(crate) fn extract_doc_business_meta(filename: &str, text: &str) -> DocBusinessMeta {
    let mut title = String::new();
    let mut occurred_date: Option<String> = None;
    let mut occurred_time = "10:00".to_owned();
    let mut projects = Vec::new();
    let mut decisions = Vec::new();
    let mut topics = Vec::new();
    let mut todos = Vec::new();
    let mut summary_lines = Vec::new();

    // Check filename segments for project hint (e.g., 01_阿波罗重构_架构评审.md)
    let leaf = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let stem = leaf.rsplit_once('.').map(|(s, _)| s).unwrap_or(leaf);
    let parts: Vec<&str> = stem.split('_').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 3 && parts[0].len() <= 3 && parts[0].bytes().all(|b| b.is_ascii_digit()) {
        let cand = parts[1].trim();
        if cand.chars().count() >= 2
            && !cand.contains("跨项目")
            && !cand.contains("周会")
            && !cand.contains("备忘")
            && !cand.contains("通用")
        {
            push_unique(&mut projects, cand.to_owned(), 48);
        }
    }

    let lines: Vec<&str> = text.lines().collect();
    for (idx, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line == "---" {
            continue;
        }
        if title.is_empty() && line.starts_with("# ") {
            title = clean_value(line.trim_start_matches("# "));
        }
        // Date extraction priority: explicit metadata lines first, then first 20 lines
        let lower = line.to_ascii_lowercase();
        let is_date_field = lower.starts_with("date:")
            || line.starts_with("日期：")
            || line.starts_with("日期:")
            || line.starts_with("时间：")
            || line.starts_with("时间:")
            || line.starts_with("结项日期：")
            || line.starts_with("会议日期：")
            || line.contains("日期：")
            || line.contains("时间：");
        if is_date_field {
            if occurred_date.is_none() {
                occurred_date = parse_date_in_str(line);
            }
            if let Some(t) = parse_time_in_str(line) {
                occurred_time = t;
            }
        } else if occurred_date.is_none() && idx < 18 {
            if let Some(d) = parse_date_in_str(line) {
                occurred_date = Some(d);
            }
            if let Some(t) = parse_time_in_str(line) {
                occurred_time = t;
            }
        }

        // Project extraction (with compound project splitting: `&`, `、`, `/`, `和`, `+`)
        for marker in [
            "所属项目：",
            "所属项目:",
            "项目名称：",
            "项目名称:",
            "关联项目：",
            "关联项目:",
            "项目：",
            "项目:",
            "project:",
        ] {
            if let Some(pos) = line.find(marker) {
                let tail = &line[pos + marker.len()..];
                for clean in split_compound_projects(tail) {
                    push_unique(&mut projects, clean, 36);
                }
            }
        }
        if line.starts_with("### ") || line.starts_with("## ") {
            let heading = strip_heading_numbering(line.trim_start_matches('#'));
            // NEVER promote generic boilerplate Markdown headings (e.g., `## 项目摘要`, `## 背景与目标`)
            // into Project or Topic graph nodes!
            if !is_boilerplate_heading(&heading)
                && heading.chars().count() >= 2
                && heading.chars().count() <= 32
                && !heading.contains("项目")
            {
                push_unique(&mut topics, heading, 36);
            }
        }

        // Decision extraction
        let clean_bullet = line
            .trim_start_matches(['-', '*', '•', ' '])
            .trim_start_matches("**")
            .trim();
        let is_decision = clean_bullet.starts_with("决策")
            || clean_bullet.starts_with("决定：")
            || clean_bullet.starts_with("决定:")
            || clean_bullet.starts_with("结论：")
            || clean_bullet.starts_with("结论:")
            || clean_bullet.starts_with("拍板：")
            || clean_bullet.starts_with("决议：");
        if is_decision && clean_bullet.chars().count() >= 4 {
            let clean = clean_bullet.replace("**", "");
            push_unique(&mut decisions, clean.chars().take(120).collect(), 120);
        }

        // Topic explicit markers
        for marker in ["主题：", "主题:", "议题：", "议题:"] {
            if let Some(pos) = line.find(marker) {
                let val = clean_value(&line[pos + marker.len()..]);
                if !is_boilerplate_heading(&val) {
                    push_unique(&mut topics, val.chars().take(48).collect(), 48);
                }
            }
        }

        // Todo extraction
        if let Some(rest) = line
            .strip_prefix("- [ ] ")
            .or_else(|| line.strip_prefix("* [ ] "))
            .or_else(|| line.strip_prefix("[ ] "))
        {
            let clean = clean_value(rest);
            if clean.chars().count() >= 3 {
                todos.push((clean.chars().take(160).collect(), false));
            }
        } else if let Some(rest) = line
            .strip_prefix("- [x] ")
            .or_else(|| line.strip_prefix("- [X] "))
            .or_else(|| line.strip_prefix("* [x] "))
        {
            let clean = clean_value(rest);
            if clean.chars().count() >= 3 {
                todos.push((clean.chars().take(160).collect(), true));
            }
        } else if clean_bullet.starts_with("待办：")
            || clean_bullet.starts_with("待办:")
            || clean_bullet.starts_with("TODO:")
            || clean_bullet.starts_with("TODO：")
        {
            let rest = clean_bullet
                .trim_start_matches("待办：")
                .trim_start_matches("待办:")
                .trim_start_matches("TODO:")
                .trim_start_matches("TODO：");
            let clean = clean_value(rest);
            if clean.chars().count() >= 3 {
                todos.push((clean.chars().take(160).collect(), false));
            }
        }

        if summary_lines.len() < 3
            && !line.starts_with('#')
            && !is_date_field
            && line.chars().count() >= 6
        {
            summary_lines.push(line.replace("**", ""));
        }
    }

    if occurred_date.is_none() {
        occurred_date = parse_date_in_str(leaf);
    }
    if title.is_empty() {
        title = clean_filename_stem(filename);
    }
    let summary = if summary_lines.is_empty() {
        text.trim().chars().take(240).collect()
    } else {
        summary_lines.join(" ").chars().take(280).collect()
    };

    DocBusinessMeta {
        title,
        occurred_date,
        occurred_time,
        projects,
        decisions,
        topics,
        todos,
        summary,
    }
}

/// Normalize a Chinese/English person label into `(canonical_core, explicit_alias_hint)`.
pub(crate) fn parse_person_tokens(label: &str) -> (String, Option<String>) {
    let trimmed = label.trim();
    // Look for "即林知微" / "(即林知微)" / "（即林知微）"
    if let Some(pos) = trimmed.find('即') {
        let after = trimmed[pos + '即'.len_utf8()..]
            .trim()
            .trim_end_matches(|c: char| matches!(c, ')' | '）' | ']' | ' '));
        let core = trimmed[..pos]
            .trim()
            .trim_end_matches(|c: char| matches!(c, '(' | '（' | ' ' | '·' | '-'));
        if after.chars().count() >= 2 && after.chars().count() <= 16 {
            return (core.to_owned(), Some(after.to_owned()));
        }
    }
    // Strip parenthetical or space-separated role suffix ("知微 主持人", "林知微 (本人档案)")
    let core = trimmed
        .split(['(', '（', ' ', '·'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    (core.to_owned(), None)
}

fn is_chinese_word(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| matches!(c as u32, 0x4E00..=0x9FFF))
}

fn norm_qualifier(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(*c as u32, 0x4E00..=0x9FFF))
        .collect()
}

fn label_paren_qualifier(label: &str) -> Option<String> {
    let inner = label
        .split_once('（')
        .and_then(|(_, r)| r.split('）').next())
        .or_else(|| label.split_once('(').and_then(|(_, r)| r.split(')').next()))?
        .trim();
    if inner.is_empty()
        || inner.starts_with('即')
        || inner.contains("本人")
        || inner.contains("别名")
    {
        return None;
    }
    Some(inner.to_owned())
}

fn extract_code_tokens(text: &str, out: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let alpha_len = i - start;
            let sep_start = i;
            if i < bytes.len() && matches!(bytes[i], b'-' | b'_' | b'#') {
                i += 1;
            }
            let dig_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let dig_len = i - dig_start;
            let prev_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
            let next_ok = i == bytes.len() || !bytes[i].is_ascii_alphanumeric();
            if prev_ok && next_ok && (2..=6).contains(&alpha_len) && (2..=6).contains(&dig_len) {
                let raw = &text[start..i];
                if sep_start < dig_start || alpha_len <= 4 {
                    out.insert(raw.to_ascii_lowercase());
                }
            }
        } else {
            i += 1;
        }
    }
}

fn extract_explicit_emp_ids(text: &str, out: &mut BTreeSet<String>) {
    for kw in ["工号", "员工编号", "人员编号"] {
        let mut rest = text;
        while let Some(pos) = rest.find(kw) {
            let after = rest[pos + kw.len()..]
                .trim_start_matches(|c: char| matches!(c, ':' | '：' | ' ' | '#'));
            let tok: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .collect();
            if tok.len() >= 2 && tok.chars().any(|c| c.is_ascii_digit()) {
                out.insert(tok.to_ascii_lowercase());
            }
            rest = &rest[pos + kw.len()..];
        }
    }
}

fn extract_dept_tokens(text: &str, out: &mut BTreeSet<String>) {
    const STOP: &[&str] = &[
        "全部", "内部", "外部", "部分", "总部", "局部", "大部", "顶部", "底部", "中部",
        "北部", "南部", "东部", "西部", "本部", "干部", "首部", "尾部", "背部", "腹部",
        "头部", "手部", "脸部", "眼部", "胸部", "腿部", "足部", "中心",
    ];
    let is_break = |c: char| {
        matches!(
            c,
            '于' | '在' | '的' | '由' | '为' | '与' | '和' | '归' | '属' | '自' | '从'
                | '到' | '向' | '对' | '把' | '被' | '给' | '让' | '是' | '任' | '兼' | '原' | '现'
        )
    };
    let chars: Vec<char> = text.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '部' {
            let mut s = idx;
            while s > 0
                && idx - s < 4
                && matches!(chars[s - 1] as u32, 0x4E00..=0x9FFF)
                && !is_break(chars[s - 1])
            {
                s -= 1;
            }
            let len = idx + 1 - s;
            if (2..=5).contains(&len) {
                let cand: String = chars[s..=idx].iter().collect();
                if !STOP.contains(&cand.as_str()) {
                    out.insert(cand);
                }
            }
        } else if ch == '心' && idx >= 2 && chars[idx - 1] == '中' {
            let mut s = idx - 1;
            while s > 0
                && (idx - 1) - s < 3
                && matches!(chars[s - 1] as u32, 0x4E00..=0x9FFF)
                && !is_break(chars[s - 1])
            {
                s -= 1;
            }
            if idx + 1 - s >= 4 {
                let cand: String = chars[s..=idx].iter().collect();
                if !STOP.contains(&cand.as_str()) {
                    out.insert(cand);
                }
            }
        }
    }
}

fn collect_node_qualifiers(node: &KbGraphNode, include_summary_codes: bool) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut ids = BTreeSet::new();
    let mut depts = BTreeSet::new();
    for s in [
        node.identity.as_deref(),
        node.role.as_deref(),
        label_paren_qualifier(&node.label).as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        extract_code_tokens(s, &mut ids);
        extract_explicit_emp_ids(s, &mut ids);
        extract_dept_tokens(s, &mut depts);
    }
    for t in &node.tags {
        extract_code_tokens(t, &mut ids);
        extract_explicit_emp_ids(t, &mut ids);
        extract_dept_tokens(t, &mut depts);
    }
    extract_explicit_emp_ids(&node.summary, &mut ids);
    if include_summary_codes {
        extract_code_tokens(&node.summary, &mut ids);
        extract_dept_tokens(&node.summary, &mut depts);
    }
    (ids, depts)
}

/// Returns true when two nodes carry explicit incompatible qualifiers (identity, employee ID,
/// department, parenthetical disambiguator, or distinct `person-mention:` homonym variants)
/// proving they represent distinct entities and MUST NOT be merged as duplicates.
pub(crate) fn nodes_explicitly_disambiguated(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    let (core_a, hint_a) = parse_person_tokens(&a.label);
    let (core_b, hint_b) = parse_person_tokens(&b.label);
    let same_core = !core_a.is_empty() && core_a.eq_ignore_ascii_case(&core_b);
    if let (Some(ia), Some(ib)) = (a.identity.as_deref(), b.identity.as_deref()) {
        let na = norm_qualifier(ia);
        let nb = norm_qualifier(ib);
        if !na.is_empty() && !nb.is_empty() && na != nb && !na.contains(&nb) && !nb.contains(&na) {
            return true;
        }
    }
    let (ids_a, depts_a) = collect_node_qualifiers(a, same_core);
    let (ids_b, depts_b) = collect_node_qualifiers(b, same_core);
    if !ids_a.is_empty() && !ids_b.is_empty() && ids_a.is_disjoint(&ids_b) {
        return true;
    }
    if !depts_a.is_empty() && !depts_b.is_empty() && depts_a.is_disjoint(&depts_b) {
        return true;
    }
    if same_core
        && let (Some(pa), Some(pb)) = (label_paren_qualifier(&a.label), label_paren_qualifier(&b.label))
    {
        let na = norm_qualifier(&pa);
        let nb = norm_qualifier(&pb);
        if !na.is_empty() && !nb.is_empty() && na != nb && !na.contains(&nb) && !nb.contains(&na) {
            return true;
        }
    }
    if a.kind == "person"
        && b.kind == "person"
        && same_core
        && hint_a.is_none()
        && hint_b.is_none()
        && a.id.starts_with("person-mention:")
        && b.id.starts_with("person-mention:")
        && a.id != b.id
    {
        return true;
    }
    false
}

const COMMON_ZH_SURNAMES: &str = "王李张刘陈杨黄赵周吴徐孙马朱胡郭何高林罗郑梁谢宋唐许韩冯邓曹彭曾肖田董袁潘于蒋蔡余杜叶程苏魏吕丁任沈姚卢姜崔钟谭陆汪范金石廖贾夏韦付方白邹孟熊秦邱江尹薛闫段雷侯龙史陶黎贺顾毛郝龚邵万钱严覃武戴莫孔向汤";

/// Returns true when two person nodes carry 3-char Chinese full names with DIFFERENT surnames
/// (e.g. `王小明` vs `李小明`) and neither explicitly lists the other's full name as an alias/hint.
pub(crate) fn persons_conflict_by_surname(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    if a.kind != "person" || b.kind != "person" {
        return false;
    }
    let (core_a, hint_a) = parse_person_tokens(&a.label);
    let (core_b, hint_b) = parse_person_tokens(&b.label);
    if !is_chinese_word(&core_a) || !is_chinese_word(&core_b) {
        return false;
    }
    let ca: Vec<char> = core_a.chars().collect();
    let cb: Vec<char> = core_b.chars().collect();
    if ca.len() == 3 && cb.len() == 3 && ca[0] != cb[0] {
        let explicit_alias = hint_a.as_deref().is_some_and(|h| h == core_b)
            || hint_b.as_deref().is_some_and(|h| h == core_a)
            || a.aliases.iter().any(|x| x.trim() == core_b)
            || b.aliases.iter().any(|x| x.trim() == core_a);
        return !explicit_alias;
    }
    false
}

/// Unified pairwise merge-conflict predicate used by conflict-checked component clustering.
pub(crate) fn nodes_merge_conflict(a: &KbGraphNode, b: &KbGraphNode) -> bool {
    nodes_explicitly_disambiguated(a, b) || persons_conflict_by_surname(a, b)
}

fn has_nickname_match_context(
    short_node: &KbGraphNode,
    short_core: &str,
    short_hint: Option<&str>,
    full_node: &KbGraphNode,
    full_core: &str,
) -> bool {
    let Some(first_ch) = short_core.chars().next() else {
        return false;
    };
    // Explicit nickname prefixes (`小`/`老`/`阿`/`大`) or non-surname leading chars (e.g. `知微`)
    // are strong given-name/nickname signals.
    if matches!(first_ch, '小' | '老' | '阿' | '大') || !COMMON_ZH_SURNAMES.contains(first_ch) {
        return true;
    }
    // Otherwise `short_core` starts with a common Chinese family surname (e.g. `张伟` vs `李张伟`):
    // require explicit nickname/co-occurrence context before treating it as a short alias!
    short_hint.is_some()
        || !short_node.verified
        || (short_node.project_id.is_some() && short_node.project_id == full_node.project_id)
        || short_node.summary.contains(full_core)
        || full_node.summary.contains(short_core)
}

pub(crate) fn detect_duplicate_groups(nodes: &[KbGraphNode]) -> Vec<KbDuplicateGroup> {
    let active: Vec<&KbGraphNode> = nodes
        .iter()
        .filter(|n| !n.archived && matches!(n.kind.as_str(), "person" | "project" | "topic"))
        .collect();
    if active.len() < 2 {
        return vec![];
    }

    // Pre-index distinct 3-char Chinese person full names by their 2-char suffix so an ambiguous
    // 2-char nickname/given-name (e.g. `小明` matching BOTH `王小明` and `李小明`) is never blindly merged.
    let mut three_char_by_suffix: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for node in &active {
        if node.kind == "person" {
            let (core, _) = parse_person_tokens(&node.label);
            if is_chinese_word(&core) && core.chars().count() == 3 {
                let suf: String = core.chars().skip(1).collect();
                three_char_by_suffix.entry(suf).or_default().insert(core);
            }
        }
    }

    let n = active.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        if p[x] == x {
            return x;
        }
        p[x] = find(p, p[x]);
        p[x]
    }

    // Collect candidate merge edges with priority tier (lower = stronger evidence):
    // 0: explicit hint/alias match, 1: exact same core name, 2: unambiguous 2-char suffix match.
    let mut candidates: Vec<(u8, usize, usize, String)> = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            if active[i].kind != active[j].kind {
                continue;
            }
            if nodes_merge_conflict(active[i], active[j]) {
                continue;
            }
            let (core_i, hint_i) = parse_person_tokens(&active[i].label);
            let (core_j, hint_j) = parse_person_tokens(&active[j].label);
            let li = core_i.to_lowercase();
            let lj = core_j.to_lowercase();

            if !li.is_empty() && li == lj {
                candidates.push((1, i, j, format!("同名实体重复（{}）", core_i)));
            } else if hint_i.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&core_j) || h == active[j].label)
                || hint_j.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&core_i) || h == active[i].label)
            {
                candidates.push((0, i, j, "原文明确标注为同一人别名".into()));
            } else if active[i]
                .aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&core_j) || a.eq_ignore_ascii_case(&active[j].label))
                || active[j]
                    .aliases
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&core_i) || a.eq_ignore_ascii_case(&active[i].label))
            {
                candidates.push((0, i, j, "别名匹配同一实体".into()));
            } else if active[i].kind == "person"
                && is_chinese_word(&core_i)
                && is_chinese_word(&core_j)
            {
                let ci = core_i.chars().count();
                let cj = core_j.chars().count();
                let suffix_pair = if ci == 2 && cj == 3 && core_j.ends_with(&core_i) {
                    Some((active[i], core_i.as_str(), hint_i.as_deref(), active[j], core_j.as_str()))
                } else if cj == 2 && ci == 3 && core_i.ends_with(&core_j) {
                    Some((active[j], core_j.as_str(), hint_j.as_deref(), active[i], core_i.as_str()))
                } else {
                    None
                };
                if let Some((short_n, short_core, short_hint, full_n, full_core)) = suffix_pair {
                    let ambiguous_suffix = three_char_by_suffix
                        .get(short_core)
                        .is_some_and(|s| s.len() > 1);
                    if !ambiguous_suffix
                        && has_nickname_match_context(short_n, short_core, short_hint, full_n, full_core)
                    {
                        candidates.push((
                            2,
                            i,
                            j,
                            format!("简称与全名高度疑似同一人（{} / {}）", core_i, core_j),
                        ));
                    }
                }
            }
        }
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut reasons: BTreeMap<(usize, usize), String> = BTreeMap::new();
    for (_, i, j, reason) in candidates {
        let ri = find(&mut parent, i);
        let rj = find(&mut parent, j);
        if ri == rj {
            reasons.entry((i, j)).or_insert(reason);
            continue;
        }
        // Conflict-checked component merge: refuse to union R1 and R2 if ANY cross-component pair conflicts!
        let comp_i: Vec<usize> = (0..n).filter(|&k| find(&mut parent, k) == ri).collect();
        let comp_j: Vec<usize> = (0..n).filter(|&k| find(&mut parent, k) == rj).collect();
        let has_conflict = comp_i
            .iter()
            .any(|&u| comp_j.iter().any(|&v| nodes_merge_conflict(active[u], active[v])));
        if !has_conflict {
            parent[rj] = ri;
            reasons.insert((i, j), reason);
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        groups.entry(root).or_default().push(i);
    }

    let mut out = Vec::new();
    for members in groups.into_values() {
        if members.len() < 2 {
            continue;
        }
        // Choose canonical keep node: prefer verified, entity-backed, clean full name (longer core without spaces/parens)
        let best_idx = *members
            .iter()
            .max_by_key(|&&idx| {
                let node = active[idx];
                let (core, hint) = parse_person_tokens(&node.label);
                let clean_full = hint.is_none() && !node.label.contains(' ') && !node.label.contains('(') && !node.label.contains('（');
                (
                    i32::from(node.verified),
                    i32::from(node.entity.is_some()),
                    i32::from(clean_full),
                    core.chars().count(),
                    node.evidence_count,
                )
            })
            .unwrap();
        let keep = active[best_idx];
        let mut reason = "检测到重复或简称实体，建议合并去重".to_owned();
        for &a in &members {
            for &b in &members {
                if let Some(r) = reasons.get(&(a, b)) {
                    reason = r.clone();
                    break;
                }
            }
        }
        out.push(KbDuplicateGroup {
            suggested_keep_id: keep.id.clone(),
            suggested_keep_label: keep.label.clone(),
            member_ids: members.iter().map(|&i| active[i].id.clone()).collect(),
            member_labels: members.iter().map(|&i| active[i].label.clone()).collect(),
            reason,
        });
    }
    out
}

impl DesktopRoot {
    /// Resolves an existing active, non-deleted canonical node ID matching
    /// `(kind, normalize_canonical_title(title))` across canonical `mem_entities`,
    /// active `kbg_nodes`, and optional projected graph nodes (`entity:` / `source:`).
    pub(crate) fn find_canonical_active_node_id(
        &self,
        kind: &str,
        title: &str,
        projected_nodes: Option<&[KbGraphNode]>,
    ) -> Option<String> {
        let target_norm = normalize_canonical_title(title);
        if target_norm.is_empty() {
            return None;
        }
        let merges = self.kb.list_merges().unwrap_or_default();
        let overrides = self.kb.list_overrides().unwrap_or_default();

        // 1. Canonical MemoryRepository entities (`entity:<uuid>`) for project / person
        if matches!(kind, "project" | "person") {
            let expected_kind = if kind == "project" {
                EntityKind::Project
            } else {
                EntityKind::Person
            };
            let mut best_ent: Option<String> = None;
            for entry in self.modules.memory.list_entities(1000).unwrap_or_default() {
                if entry.entity.kind != expected_kind || entry.entity.redirected_to.is_some() {
                    continue;
                }
                let raw_id = format!("entity:{}", entry.entity.id);
                let resolved = KbStore::resolve_merge_target(&merges, &raw_id);
                if overrides.get(&raw_id).is_some_and(|o| o.deleted)
                    || overrides.get(&resolved).is_some_and(|o| o.deleted)
                {
                    continue;
                }
                let effective_title = overrides
                    .get(&resolved)
                    .and_then(|o| o.title.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&entry.entity.name);
                if normalize_canonical_title(effective_title) == target_norm
                    && best_ent.as_ref().is_none_or(|b| &resolved < b)
                {
                    best_ent = Some(resolved);
                }
            }
            if let Some(id) = best_ent {
                return Some(id);
            }
        }

        // 2. Active non-deleted `kbg_nodes` (manual > folder-imported > curated)
        if let Some(id) =
            crate::folder_organizer::find_existing_active_kb_node_id(&self.kb, kind, title)
        {
            return Some(id);
        }

        // 3. Projected system-backed nodes (`entity:` / `source:`) if provided
        if let Some(nodes) = projected_nodes {
            let mut best_proj: Option<(u8, String)> = None;
            for node in nodes {
                if node.archived || node.kind != kind {
                    continue;
                }
                if !node.id.starts_with("entity:") && !node.id.starts_with("source:") {
                    continue;
                }
                if normalize_canonical_title(&node.label) != target_norm {
                    continue;
                }
                let rank: u8 = if node.id.starts_with("entity:") { 0 } else { 1 };
                if best_proj
                    .as_ref()
                    .is_none_or(|(br, bid)| (rank, &node.id) < (*br, bid))
                {
                    best_proj = Some((rank, node.id.clone()));
                }
            }
            if let Some((_, id)) = best_proj {
                return Some(id);
            }
        }

        None
    }

    /// Collect all readable imported document sources with their full combined text.
    pub(crate) fn readable_imported_docs(&self) -> Vec<(SourceRef, String, String)> {
        let mut seen = BTreeSet::new();
        let mut docs = Vec::new();
        let Ok(overviews) = self.imports.batches() else {
            return docs;
        };
        for ov in overviews {
            let Ok(batch) = self.imports.display_batch(ov.id) else {
                continue;
            };
            if batch.cancelled {
                continue;
            }
            for item in batch.items {
                if item.metadata.is_none() || !seen.insert(item.source.idempotency_key()) {
                    continue;
                }
                let Ok(rec) = self.modules.sources.current(&item.source, &UseScope::LongTerm) else {
                    continue;
                };
                let Ok(view) = self.modules.sources.view(&item.source, &UseScope::LongTerm) else {
                    continue;
                };
                let body = view
                    .units
                    .iter()
                    .map(|u| u.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if !body.trim().is_empty() {
                    docs.push((rec.source, rec.display_name, body));
                }
            }
        }
        docs
    }

    /// Materialize real business-dated timeline entries for imported Markdown/text docs.
    pub(crate) fn sync_imported_doc_timeline_entries(&self) {
        if !self.profile.memory_allowed(Stage::Persist) {
            return;
        }
        let docs = self.readable_imported_docs();
        let live_keys: BTreeSet<String> = docs
            .iter()
            .map(|(src, _, _)| format!("doc:{}", src.idempotency_key()))
            .collect();
        // Remove stale doc entries whose source was deleted (never touch folder-import entries!)
        if let Ok(existing) = self.kb.list_timeline_entries(false) {
            for entry in existing {
                if entry.entry_type == "import_doc"
                    && let Some(dk) = &entry.dedupe_key
                    && dk.starts_with("doc:")
                    && !live_keys.contains(dk)
                {
                    let mut dead = entry;
                    dead.deleted = true;
                    dead.updated_ms = now_ms();
                    let _ = self.kb.upsert_timeline_entry(&dead);
                }
            }
        }
        let ts = now_ms();
        for (source, display_name, body) in docs {
            let dedupe_key = format!("doc:{}", source.idempotency_key());
            if self.kb.find_timeline_by_dedupe(&dedupe_key).ok().flatten().is_some() {
                continue;
            }
            let meta = extract_doc_business_meta(&display_name, &body);
            let (date, occurred_time, occurred_ms) = if let Some(date) = meta.occurred_date {
                let Ok(ms) = parse_occurred_ms(&date, &meta.occurred_time) else {
                    continue;
                };
                (date, meta.occurred_time, ms)
            } else {
                // Fallback for undated single/batch imported files whose real filesystem mtime
                // is strictly older (> 7 days) than capture/import time (e.g. a March 2026 doc
                // imported today) so it anchors to its true work date instead of polluting Today.
                let captured_ms = self
                    .modules
                    .sources
                    .current(&source, &UseScope::LongTerm)
                    .map(|r| r.time.captured_at.utc.timestamp_millis())
                    .unwrap_or(ts);
                let mtime_raw = self
                    .modules
                    .sources
                    .imported_modified_at(&source)
                    .map(|m| m.utc.timestamp_millis());
                let Some(work_ms) = crate::folder_organizer::effective_file_work_ms(
                    mtime_raw,
                    &display_name,
                    &display_name,
                    ts,
                ) else {
                    continue;
                };
                if captured_ms.saturating_sub(work_ms) <= 7 * 86_400_000 {
                    continue;
                }
                let Some((_, _, _, d, hm)) = crate::folder_organizer::shanghai_ymd_hm(work_ms) else {
                    continue;
                };
                (d, hm, work_ms)
            };
            let mut tags = vec!["资料文档".into()];
            if let Some((y, m, _, _, _)) = crate::folder_organizer::shanghai_ymd_hm(occurred_ms) {
                tags.push(format!("{y:04}-{m:02}"));
                tags.push(format!("{y}年{m}月"));
            }
            if ts.saturating_sub(occurred_ms) > crate::folder_organizer::HISTORICAL_AGE_MS {
                tags.push("历史阶段资料".into());
            }
            for p in meta.projects.iter().take(2) {
                if !tags.contains(p) {
                    tags.push(p.clone());
                }
            }
            let entry = StoredTimelineEntry {
                id: EntityId::new(),
                entry_type: "import_doc".into(),
                source_type: "import".into(),
                title: meta.title,
                body: meta.summary,
                occurred_date: date,
                occurred_time,
                occurred_ms,
                tags,
                project_id: meta.projects.first().map(|p| {
                    self.find_canonical_active_node_id("project", p, None)
                        .unwrap_or_else(|| format!("kb-project:{}", short_hash(p)))
                }),
                person_ids: vec![],
                todo_status: None,
                source_ref: Some(source),
                extra_source_refs: Vec::new(),
                source_label: Some(display_name),
                dedupe_key: Some(dedupe_key),
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            };
            let _ = self.kb.upsert_timeline_entry(&entry);
        }
    }

    pub(crate) fn kb_smart_curate_graph_impl(&self) -> Result<KbCurateGraphResult, UiError> {
        self.sync_imported_doc_timeline_entries();
        // Clean up any stale auto-curated boilerplate topic/project nodes or unsplit compound projects
        if let Ok(existing_curated) = self.kb.list_nodes(false) {
            for mut sn in existing_curated {
                if sn.origin != "curated" {
                    continue;
                }
                let is_stale_compound_proj = sn.kind == "project"
                    && (sn.title.contains('&')
                        || sn.title.contains('＆')
                        || sn.title.contains('、')
                        || sn.title.contains('+'));
                let is_stale_boilerplate =
                    matches!(sn.kind.as_str(), "project" | "topic") && is_boilerplate_heading(&sn.title);
                if is_stale_compound_proj || is_stale_boilerplate {
                    sn.deleted = true;
                    sn.updated_ms = now_ms();
                    let _ = self.kb.upsert_node(&sn);
                }
            }
        }
        let docs = self.readable_imported_docs();
        let manual_entries = self.kb.list_timeline_entries(false)?;
        let ts = now_ms();
        let mut created_nodes: Vec<KbGraphNode> = Vec::new();
        let mut created_edges = 0u32;
        let mut created_todos = 0u32;

        // Collect existing graph people so we can link them on co-occurrence
        let current_snap = self.kb_list_graph_impl(&memoweave_desktop::KbGraphQuery {
            archive_mode: memoweave_desktop::KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let people_nodes: Vec<(String, String, Vec<String>)> = current_snap
            .nodes
            .iter()
            .filter(|n| n.kind == "person")
            .map(|n| (n.id.clone(), n.label.clone(), n.aliases.clone()))
            .collect();
        let existing_node_ids: BTreeSet<String> =
            current_snap.nodes.iter().map(|n| n.id.clone()).collect();
        let mut created_ids: BTreeSet<String> = BTreeSet::new();
        let mut curated_id_by_key: BTreeMap<(String, String), String> = BTreeMap::new();

        let mut ensure_node = |default_id: &str,
                               kind: &str,
                               title: &str,
                               summary: &str,
                               mut tags: Vec<String>,
                               project_id: Option<String>,
                               evidence_ids: Vec<String>,
                               doc_work_ms: Option<i64>,
                               created_nodes: &mut Vec<KbGraphNode>,
                               created_ids: &mut BTreeSet<String>|
         -> Result<String, UiError> {
            let norm = normalize_canonical_title(title);
            let dedupe_kind = matches!(kind, "project" | "topic" | "person" | "document");
            let id = if dedupe_kind && !norm.is_empty() {
                let key = (kind.to_owned(), norm.clone());
                if let Some(prev_id) = curated_id_by_key.get(&key) {
                    prev_id.clone()
                } else {
                    let resolved = self
                        .find_canonical_active_node_id(kind, title, Some(&current_snap.nodes))
                        .unwrap_or_else(|| default_id.to_owned());
                    curated_id_by_key.insert(key, resolved.clone());
                    resolved
                }
            } else {
                default_id.to_owned()
            };

            // System-backed canonical nodes (`entity:` / `source:`) live in MemoryRepository / SourceStore:
            // reuse their ID directly for edges without writing a shadow duplicate row into `kbg_nodes`.
            if id.starts_with("entity:") || id.starts_with("source:") {
                return Ok(id);
            }

            let is_new = !existing_node_ids.contains(&id) && created_ids.insert(id.clone());
            if let Some(mut old) = self.kb.get_node(&id)?
                && !old.deleted
            {
                for ev in &evidence_ids {
                    if !old.evidence_ids.contains(ev) {
                        old.evidence_ids.push(ev.clone());
                    }
                }
                if old.summary.trim().is_empty() && !summary.trim().is_empty() {
                    old.summary = summary.to_owned();
                }
                // Preserve real historical `updated_ms` — never clobber an older node to `now_ms()`!
                if let Some(w) = doc_work_ms
                    && w >= crate::folder_organizer::MIN_VALID_WORK_MS
                {
                    if old.updated_ms >= crate::folder_organizer::MIN_VALID_WORK_MS {
                        old.updated_ms = old.updated_ms.max(w);
                    } else {
                        old.updated_ms = w;
                    }
                } else if old.updated_ms < crate::folder_organizer::MIN_VALID_WORK_MS {
                    old.updated_ms = ts;
                }
                if let Some(w) = doc_work_ms
                    && let Some((y, m, _, _, _)) = crate::folder_organizer::shanghai_ymd_hm(w)
                {
                    let ym = format!("{y:04}-{m:02}");
                    let zh = format!("{y}年{m}月");
                    if !tags.iter().any(|x| x == &ym) {
                        tags.push(ym);
                    }
                    if !tags.iter().any(|x| x == &zh) {
                        tags.push(zh);
                    }
                }
                if old.updated_ms >= crate::folder_organizer::MIN_VALID_WORK_MS
                    && ts.saturating_sub(old.updated_ms) > crate::folder_organizer::HISTORICAL_AGE_MS
                {
                    if !tags.iter().any(|x| x == "历史阶段资料") {
                        tags.push("历史阶段资料".into());
                    }
                } else {
                    // Active newer doc updated this node into the recent window: don't attach historical tag.
                    tags.retain(|x| !crate::kb_context::is_historical_tag(x));
                }
                for t in &tags {
                    if !old.tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                        old.tags.push(t.clone());
                    }
                }
                self.kb.upsert_node(&old)?;
                return Ok(id);
            }

            let node_ts = doc_work_ms
                .filter(|&w| w >= crate::folder_organizer::MIN_VALID_WORK_MS)
                .unwrap_or(ts);
            if doc_work_ms.is_some()
                && let Some((y, m, _, _, _)) = crate::folder_organizer::shanghai_ymd_hm(node_ts)
            {
                let ym = format!("{y:04}-{m:02}");
                let zh = format!("{y}年{m}月");
                if !tags.iter().any(|x| x == &ym) {
                    tags.push(ym);
                }
                if !tags.iter().any(|x| x == &zh) {
                    tags.push(zh);
                }
            }
            if doc_work_ms.is_some()
                && ts.saturating_sub(node_ts) > crate::folder_organizer::HISTORICAL_AGE_MS
                && !tags.iter().any(|x| x == "历史阶段资料")
            {
                tags.push("历史阶段资料".into());
            }

            let stored = StoredKbNode {
                id: id.clone(),
                kind: kind.to_owned(),
                title: title.to_owned(),
                summary: summary.to_owned(),
                tags: tags.clone(),
                aliases: vec![],
                project_id: project_id.clone(),
                role: None,
                identity: None,
                verified: true,
                origin: "curated".into(),
                evidence_ids: evidence_ids.clone(),
                created_ms: node_ts,
                updated_ms: node_ts,
                deleted: false,
            };
            self.kb.upsert_node(&stored)?;
            if is_new {
                created_nodes.push(KbGraphNode {
                    id: id.clone(),
                    kind: kind.to_owned(),
                    label: title.to_owned(),
                    summary: summary.to_owned(),
                    tags,
                    aliases: vec![],
                    project_id,
                    role: None,
                    identity: None,
                    verified: true,
                    archived: false,
                    archived_at: None,
                    archive_bucket: None,
                    archive_reason: None,
                    origin: "curated".into(),
                    source: None,
                    entity: None,
                    time_label: None,
                    availability: "available".into(),
                    evidence_count: evidence_ids.len() as u32,
                    matched: false,
                });
            }
            Ok(id)
        };

        let mut ensure_edge = |from: &str,
                               to: &str,
                               relation: &str,
                               label: &str,
                               ev_id: &str|
         -> Result<(), UiError> {
            if from == to {
                return Ok(());
            }
            let eid = format!("kb-edge:{}", short_hash(&format!("{from}|{to}|{relation}")));
            let edge = StoredKbEdge {
                id: eid,
                from_id: from.to_owned(),
                to_id: to.to_owned(),
                relation: relation.to_owned(),
                relation_label: label.to_owned(),
                note: None,
                origin: "curated".into(),
                evidence_ids: if ev_id.is_empty() { vec![] } else { vec![ev_id.to_owned()] },
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            };
            self.kb.upsert_edge(&edge)?;
            created_edges += 1;
            Ok(())
        };

        for (source, display_name, body) in &docs {
            let source_node_id = format!("source:{}", source.idempotency_key());
            let meta = extract_doc_business_meta(display_name, body);
            let doc_work_ms: Option<i64> = meta
                .occurred_date
                .as_deref()
                .and_then(|d| parse_occurred_ms(d, &meta.occurred_time).ok())
                .filter(|&w| w >= crate::folder_organizer::MIN_VALID_WORK_MS)
                .or_else(|| {
                    let mtime_raw = self
                        .modules
                        .sources
                        .imported_modified_at(source)
                        .map(|m| m.utc.timestamp_millis());
                    crate::folder_organizer::effective_file_work_ms(
                        mtime_raw,
                        display_name,
                        display_name,
                        ts,
                    )
                })
                .or_else(|| {
                    self.modules
                        .sources
                        .current(source, &UseScope::LongTerm)
                        .ok()
                        .and_then(|rec| match rec.time.occurred {
                            memoweave_domain::OccurrenceTime::Known { at } => {
                                Some(at.utc.timestamp_millis())
                            }
                            memoweave_domain::OccurrenceTime::Interval { range } => {
                                Some(range.start.utc.timestamp_millis())
                            }
                            memoweave_domain::OccurrenceTime::Unknown { .. } => None,
                        })
                        .filter(|&w| w >= crate::folder_organizer::MIN_VALID_WORK_MS)
                });
            let mut doc_project_ids = Vec::new();
            for proj in &meta.projects {
                let default_pid = format!("kb-project:{}", short_hash(proj));
                let pid = ensure_node(
                    &default_pid,
                    "project",
                    proj,
                    &format!("从工作资料《{}》中智能梳理识别的项目", meta.title),
                    vec!["智能梳理".into(), "项目".into()],
                    None,
                    vec![source_node_id.clone()],
                    doc_work_ms,
                    &mut created_nodes,
                    &mut created_ids,
                )?;
                ensure_edge(&source_node_id, &pid, "project", "属于项目", &source_node_id)?;
                if !doc_project_ids.contains(&pid) {
                    doc_project_ids.push(pid);
                }
            }
            let primary_proj = doc_project_ids.first().cloned();
            for dec in meta.decisions.iter().take(6) {
                let default_did = format!("kb-decision:{}", short_hash(dec));
                let did = ensure_node(
                    &default_did,
                    "decision",
                    dec,
                    &format!("来源：{}", display_name),
                    vec!["决策".into()],
                    primary_proj.clone(),
                    vec![source_node_id.clone()],
                    doc_work_ms,
                    &mut created_nodes,
                    &mut created_ids,
                )?;
                ensure_edge(&did, &source_node_id, "evidence", "依据来源", &source_node_id)?;
                if let Some(pid) = &primary_proj {
                    ensure_edge(&did, pid, "project", "项目决策", &source_node_id)?;
                }
            }
            for topic in meta.topics.iter().take(2) {
                let default_tid = format!("kb-topic:{}", short_hash(topic));
                let tid = ensure_node(
                    &default_tid,
                    "topic",
                    topic,
                    &format!("提炼自《{}》的核心主题", meta.title),
                    vec!["主题".into()],
                    primary_proj.clone(),
                    vec![source_node_id.clone()],
                    doc_work_ms,
                    &mut created_nodes,
                    &mut created_ids,
                )?;
                ensure_edge(&source_node_id, &tid, "subject", "讨论主题", &source_node_id)?;
                if let Some(pid) = &primary_proj {
                    ensure_edge(&tid, pid, "project", "关联项目", &source_node_id)?;
                }
            }
            // Auto-link people mentioned in this document to its projects & document!
            for (person_id, person_label, aliases) in &people_nodes {
                let (core, _) = parse_person_tokens(person_label);
                let mentioned = (!core.is_empty() && body.contains(&core))
                    || aliases.iter().any(|a| !a.is_empty() && body.contains(a.as_str()));
                if mentioned {
                    ensure_edge(person_id, &source_node_id, "mentioned_in", "提及", &source_node_id)?;
                    for pid in &doc_project_ids {
                        ensure_edge(person_id, pid, "participant", "参与项目", &source_node_id)?;
                    }
                }
            }
            // Materialize extracted todos into KB timeline anchored to the source's real work date
            let (todo_date, todo_occurred_ms) = if let Some(ref d) = meta.occurred_date {
                (d.clone(), parse_occurred_ms(d, "10:00").unwrap_or(ts))
            } else if let Some(w) = doc_work_ms
                && let Some((_, _, _, d, _)) = crate::folder_organizer::shanghai_ymd_hm(w)
            {
                let ms = parse_occurred_ms(&d, "10:00").unwrap_or(w);
                (d, ms)
            } else {
                let d = chrono::Utc::now()
                    .with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d")
                    .to_string();
                let ms = parse_occurred_ms(&d, "10:00").unwrap_or(ts);
                (d, ms)
            };
            let todo_is_historical =
                ts.saturating_sub(todo_occurred_ms) > crate::folder_organizer::HISTORICAL_AGE_MS;
            for (todo_text, done) in meta.todos.iter().take(8) {
                let dk = format!("todo:{}:{}", source.idempotency_key(), short_hash(todo_text));
                if self.kb.find_timeline_by_dedupe(&dk)?.is_none() {
                    let mut todo_tags = vec!["待办".into(), "智能梳理".into()];
                    if todo_is_historical {
                        if let Some((y, m, _, _, _)) =
                            crate::folder_organizer::shanghai_ymd_hm(todo_occurred_ms)
                        {
                            todo_tags.push(format!("{y:04}-{m:02}"));
                            todo_tags.push(format!("{y}年{m}月"));
                        }
                        todo_tags.push("历史阶段资料".into());
                    }
                    let entry = StoredTimelineEntry {
                        id: EntityId::new(),
                        entry_type: "todo".into(),
                        source_type: "curated".into(),
                        title: todo_text.clone(),
                        body: format!("智能梳理自资料《{}》", meta.title),
                        occurred_date: todo_date.clone(),
                        occurred_time: "10:00".into(),
                        occurred_ms: todo_occurred_ms,
                        tags: todo_tags,
                        project_id: primary_proj.clone(),
                        person_ids: people_nodes
                            .iter()
                            .filter(|(_, lbl, _)| {
                                let (c, _) = parse_person_tokens(lbl);
                                !c.is_empty() && todo_text.contains(&c)
                            })
                            .map(|(id, _, _)| id.clone())
                            .collect(),
                        todo_status: Some(if *done { "done" } else { "open" }.into()),
                        source_ref: Some(source.clone()),
                        extra_source_refs: Vec::new(),
                        source_label: Some(display_name.clone()),
                        dedupe_key: Some(dk),
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    };
                    self.kb.upsert_timeline_entry(&entry)?;
                    created_todos += 1;
                }
            }
        }

        // Also link manual entries that reference a project & people
        for entry in &manual_entries {
            if let Some(pid) = &entry.project_id {
                for person_id in &entry.person_ids {
                    let _ = ensure_edge(person_id, pid, "participant", "参与项目", "");
                }
            }
        }

        // Recompute graph after curation to detect duplicate groups & count linked islands
        let after_snap = self.kb_list_graph_impl(&memoweave_desktop::KbGraphQuery {
            archive_mode: memoweave_desktop::KbArchiveMode::Active,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let duplicate_groups = detect_duplicate_groups(&after_snap.nodes);
        let linked_islands = people_nodes
            .iter()
            .filter(|(pid, _, _)| {
                let had_edge = current_snap
                    .edges
                    .iter()
                    .any(|e| e.from == *pid || e.to == *pid);
                let has_edge = after_snap
                    .edges
                    .iter()
                    .any(|e| e.from == *pid || e.to == *pid);
                !had_edge && has_edge
            })
            .count() as u32;

        let summary = format!(
            "已完成智能梳理：提炼 {} 个新知识节点、建立 {} 条关联关系、识别 {} 条待办，发现 {} 组疑似重复实体可一键合并。",
            created_nodes.len(),
            created_edges,
            created_todos,
            duplicate_groups.len()
        );
        Ok(KbCurateGraphResult {
            created_nodes,
            created_edges,
            linked_islands,
            duplicate_groups,
            summary,
        })
    }

    pub(crate) fn kb_smart_curate_timeline_impl(
        &self,
        date: Option<&str>,
    ) -> Result<KbCurateTimelineResult, UiError> {
        self.sync_imported_doc_timeline_entries();
        let target_date = date
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                chrono::Utc::now()
                    .with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d")
                    .to_string()
            });
        let snap = self.kb_query_timeline_impl(&memoweave_desktop::KbTimelineQuery {
            date: date.map(str::to_owned),
            archive_mode: memoweave_desktop::KbArchiveMode::Active,
            ..Default::default()
        })?;
        let docs = self.readable_imported_docs();
        let mut projects = Vec::new();
        let mut decisions = Vec::new();
        let mut todos = Vec::new();
        for (_, name, body) in &docs {
            let meta = extract_doc_business_meta(name, body);
            if date.is_none() || meta.occurred_date.as_deref() == Some(target_date.as_str()) {
                for p in meta.projects {
                    push_unique(&mut projects, p, 40);
                }
                for d in meta.decisions {
                    push_unique(&mut decisions, d, 120);
                }
                for (t, done) in meta.todos {
                    if !done {
                        push_unique(&mut todos, t, 140);
                    }
                }
            }
        }
        let clustered_count = snap.items.len().max(docs.len()) as u32;
        let mut sections = Vec::new();
        if !projects.is_empty() {
            sections.push(format!("涉及项目：{}", projects.join("、")));
        }
        if !decisions.is_empty() {
            let list = decisions
                .iter()
                .take(6)
                .map(|d| format!("- {d}"))
                .collect::<Vec<_>>()
                .join("\n");
            sections.push(format!("关键决策（{} 项）：\n{list}", decisions.len()));
        }
        if !todos.is_empty() {
            let list = todos
                .iter()
                .take(6)
                .map(|t| format!("- [ ] {t}"))
                .collect::<Vec<_>>()
                .join("\n");
            sections.push(format!("待办行动项（{} 项）：\n{list}", todos.len()));
        }
        if sections.is_empty() {
            let titles: Vec<String> = snap
                .items
                .iter()
                .take(6)
                .map(|i| format!("- {}", i.title))
                .collect();
            if titles.is_empty() {
                sections.push("已梳理本周期工作记录，当前暂无新的关键决策或待办。".into());
            } else {
                sections.push(format!("聚合记录（{} 条）：\n{}", snap.items.len(), titles.join("\n")));
            }
        }
        let ts = now_ms();
        let dedupe_key = format!("curated-digest:{target_date}");
        let existing = self.kb.find_timeline_by_dedupe(&dedupe_key)?;
        let id = existing.as_ref().map(|e| e.id).unwrap_or_else(EntityId::new);
        let occurred_ms = parse_occurred_ms(&target_date, "18:00").unwrap_or(ts);
        let stored = StoredTimelineEntry {
            id,
            entry_type: "curated_digest".into(),
            source_type: "curated".into(),
            title: format!("智能梳理摘要 · {target_date}"),
            body: sections.join("\n\n"),
            occurred_date: target_date.clone(),
            occurred_time: "18:00".into(),
            occurred_ms,
            tags: {
                let mut t = vec!["智能梳理".into()];
                t.extend(projects.iter().take(3).cloned());
                t
            },
            project_id: projects.first().map(|p| {
                self.find_canonical_active_node_id("project", p, None)
                    .unwrap_or_else(|| format!("kb-project:{}", short_hash(p)))
            }),
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: Vec::new(),
            source_label: Some("智能梳理".into()),
            dedupe_key: Some(dedupe_key),
            created_ms: existing.as_ref().map(|e| e.created_ms).unwrap_or(ts),
            updated_ms: ts,
            deleted: false,
        };
        self.kb.upsert_timeline_entry(&stored)?;
        let digest_entry = self.kb_stored_to_timeline_entry(&stored, &BTreeMap::new(), &BTreeMap::new());
        let summary = format!(
            "已生成「智能梳理摘要 · {target_date}」，聚合 {clustered_count} 条记录，提炼 {} 条决策与 {} 条待办。",
            decisions.len(),
            todos.len()
        );
        Ok(KbCurateTimelineResult {
            digest_entry,
            clustered_count,
            extracted_decisions: decisions.len() as u32,
            extracted_todos: todos.len() as u32,
            summary,
        })
    }
}
