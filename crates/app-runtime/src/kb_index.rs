//! Tokenizer, domain-synonym expansion, FTS5 term encoding, and feature-hashed dense vectors for KBG.
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const HASH_VEC_DIMS: usize = 128;

pub(crate) const SYNONYM_GROUPS: &[&[&str]] = &[
    &["容灾", "灾备", "冷备", "热备", "双活", "多活", "备集群", "异地容灾", "failover", "disaster"],
    &["停机", "中断", "割接", "切换窗口", "维护窗口", "停服", "downtime", "cutover"],
    &["回滚", "回退", "降级", "降级演练", "回滚演练", "rollback", "fallback"],
    &["预算", "经费", "费用", "成本", "报价", "开支", "budget", "cost"],
    &["负责人", "owner", "主导", "牵头", "主责", "责任人", "lead"],
    &["到期", "续签", "有效期", "截止", "过期", "deadline", "expiry", "renewal"],
    &["架构", "方案", "设计", "蓝图", "选型", "architecture", "design", "proposal"],
    &["迁移", "切换", "升级", "改造", "搬迁", "migration", "upgrade"],
    &["审批", "批准", "核准", "签批", "立项", "过会", "approval", "signoff"],
    &["客户", "供应商", "对接人", "甲方", "乙方", "合作方", "vendor", "client", "partner"],
    &["告警", "监控", "巡检", "故障", "排障", "alert", "incident", "monitoring"],
    &["合规", "审计", "风控", "安全", "权限", "compliance", "audit", "security"],
    &["排期", "里程碑", "进度", "上线", "发布", "milestone", "release", "schedule"],
    &["合同", "协议", "采购", "招投标", "contract", "agreement", "procurement"],
    &["复盘", "总结", "回顾", "反思", "postmortem", "retrospective"],
];

pub(crate) fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2fa1f)
}

pub(crate) fn is_stop(tok: &str) -> bool {
    matches!(
        tok,
        "请问" | "一下" | "什么" | "哪些" | "哪个" | "哪位" | "哪里" | "多少" | "多久" | "怎么"
            | "如何" | "为何" | "是否" | "有没有" | "有关" | "关于" | "目前" | "当前" | "现在"
            | "最近" | "已经" | "可以" | "能够" | "需要" | "通过" | "完成" | "进行" | "提供"
            | "使用" | "采用" | "没有" | "不是" | "还是" | "或者" | "以及" | "之间" | "相关"
            | "情况" | "问题" | "内容" | "信息" | "目标" | "方式" | "关系" | "节点" | "记录"
            | "资料" | "超过" | "我们" | "你们" | "他们" | "这个" | "那个" | "什么样" | "是谁"
            | "the" | "and" | "for" | "with" | "from" | "that" | "this" | "what" | "who"
            | "when" | "where" | "how" | "why" | "are" | "was" | "were" | "does" | "did"
    )
}

pub(crate) fn extract_terms(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut bigrams = BTreeSet::new();
    let mut ascii = BTreeSet::new();
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if is_han(chars[i]) {
            let start = i;
            while i < chars.len() && is_han(chars[i]) {
                i += 1;
            }
            let mut seg = String::new();
            for &ch in &chars[start..i] {
                if matches!(
                    ch,
                    '的' | '了' | '在' | '是' | '有' | '由' | '谁' | '吗' | '呢' | '啊' | '吧'
                        | '和' | '与' | '或' | '及' | '等' | '把' | '被' | '将' | '给' | '向'
                        | '从' | '为' | '以' | '于' | '之' | '不' | '中'
                ) {
                    seg.push(' ');
                } else {
                    seg.push(ch);
                }
            }
            for part in seg.split_whitespace() {
                let pc: Vec<char> = part.chars().collect();
                if pc.len() >= 2 && !is_stop(part) {
                    for w in pc.windows(2) {
                        let bg: String = w.iter().collect();
                        if !is_stop(&bg) {
                            bigrams.insert(bg);
                        }
                    }
                }
            }
        } else if chars[i].is_ascii_alphanumeric()
            || (chars[i] == '.'
                && i + 1 < chars.len()
                && chars[i + 1].is_ascii_alphabetic()
                && (i == 0 || !chars[i - 1].is_ascii_alphanumeric()))
        {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric()
                    || matches!(chars[i], '-' | '_' | '.' | '+' | '#'))
            {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let word = raw
                .trim_start_matches(['-', '_'])
                .trim_end_matches(['-', '_', '.']);
            let word = if word.starts_with('.')
                && !word.as_bytes().get(1).is_some_and(|b| b.is_ascii_alphabetic())
            {
                word.trim_start_matches('.')
            } else {
                word
            };
            if word.len() >= 2 && !is_stop(word) {
                ascii.insert(word.to_owned());
                if let Some(stripped) = word.strip_prefix('.')
                    && stripped.len() >= 2
                    && !is_stop(stripped)
                {
                    ascii.insert(stripped.to_owned());
                }
                if word.contains(['+', '#']) {
                    for part in word.split(['+', '#']) {
                        let p = part.trim_matches(['-', '_', '.']);
                        if p.len() >= 2 && !is_stop(p) {
                            ascii.insert(p.to_owned());
                        }
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    (bigrams, ascii)
}

pub(crate) fn contains_ascii_word(hay: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(pos) = hay[from..].find(word) {
        let abs = from + pos;
        let left_ok = abs == 0
            || !hay[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let end = abs + word.len();
        let next_ch = hay[end..].chars().next();
        let right_ok = match next_ch {
            None => true,
            Some(c) => {
                !c.is_ascii_alphanumeric()
                    && !(word.ends_with('+') && c == '+')
                    && !(word.ends_with('#') && c == '#')
            }
        };
        if left_ok && right_ok {
            return true;
        }
        let step = hay[abs..].chars().next().map_or(1, char::len_utf8);
        from = abs + step;
    }
    false
}

pub(crate) fn match_synonym_groups(text_lc: &str) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    for (idx, group) in SYNONYM_GROUPS.iter().enumerate() {
        for &term in *group {
            let hit = if term.is_ascii() {
                contains_ascii_word(text_lc, term)
            } else {
                text_lc.contains(term)
            };
            if hit {
                out.insert(idx);
                break;
            }
        }
    }
    out
}

pub(crate) fn is_synonym_term(tok: &str) -> bool {
    for group in SYNONYM_GROUPS {
        for &term in *group {
            if term == tok || (!term.is_ascii() && term.contains(tok)) {
                return true;
            }
        }
    }
    false
}

const GENERIC_WORK_NOUNS: &[&str] = &[
    "工程", "系统", "项目", "计划", "平台", "流程", "报告", "中心", "组件", "模块", "引擎",
    "体系", "服务", "管理", "工作", "人员", "部门", "公司", "团队", "演练", "窗口", "方案",
    "设计", "架构", "改造", "升级", "建设", "控制", "核查", "验收", "数据", "中台", "标准",
    "机制", "策略", "任务", "清单", "明细", "纪要", "备忘", "规范", "细则", "办法", "手册",
    "参数",
];

/// Mask domain synonyms and generic work nouns before extracting distinctive entity terms,
/// eliminating cross-word boundary bigrams (e.g. "规审" inside "合规审计").
pub(crate) fn extract_distinctive_terms(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut masked = text.to_lowercase();
    let mut phrases: Vec<&str> = Vec::new();
    for group in SYNONYM_GROUPS {
        for &term in *group {
            phrases.push(term);
        }
    }
    phrases.extend_from_slice(GENERIC_WORK_NOUNS);
    phrases.sort_by(|a, b| b.len().cmp(&a.len()));
    for phrase in phrases {
        if phrase.is_ascii() {
            if contains_ascii_word(&masked, phrase) {
                masked = masked.replace(phrase, " ");
            }
        } else if masked.contains(phrase) {
            masked = masked.replace(phrase, " ");
        }
    }
    let (bg, asc) = extract_terms(&masked);
    let bg = bg
        .into_iter()
        .filter(|b| !is_synonym_term(b) && !GENERIC_WORK_NOUNS.contains(&b.as_str()))
        .collect();
    let asc = asc.into_iter().filter(|w| !is_synonym_term(w)).collect();
    (bg, asc)
}

pub(crate) fn fts_encode_token(tok: &str) -> String {
    if tok.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        format!("a_{}", tok.to_ascii_lowercase())
    } else {
        let mut s = String::with_capacity(1 + tok.len() * 2);
        s.push('h');
        for b in tok.as_bytes() {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    }
}

fn push_text_fts_tokens(text: &str, out: &mut Vec<String>) {
    let lc = text.to_lowercase();
    let (bigrams, ascii) = extract_terms(&lc);
    for bg in bigrams {
        out.push(fts_encode_token(&bg));
    }
    for w in ascii {
        out.push(fts_encode_token(&w));
    }
    for gid in match_synonym_groups(&lc) {
        out.push(format!("s_{gid}"));
    }
}

pub(crate) fn build_node_fts_columns(
    title: &str,
    aliases: &[String],
    tags: &[String],
    summary: &str,
) -> (String, String) {
    let mut head = Vec::new();
    push_text_fts_tokens(title, &mut head);
    for a in aliases {
        push_text_fts_tokens(a, &mut head);
    }
    for t in tags {
        push_text_fts_tokens(t, &mut head);
    }
    let mut body = Vec::new();
    push_text_fts_tokens(summary, &mut body);
    (head.join(" "), body.join(" "))
}

pub(crate) fn build_query_fts_expr(query: &str) -> String {
    let lc = query.trim().to_lowercase();
    let (bigrams, ascii) = extract_terms(&lc);
    let syns = match_synonym_groups(&lc);
    let mut toks = BTreeSet::new();
    for bg in &bigrams {
        toks.insert(fts_encode_token(bg));
    }
    for w in &ascii {
        toks.insert(fts_encode_token(w));
    }
    for g in &syns {
        toks.insert(format!("s_{g}"));
    }
    toks.into_iter().take(48).collect::<Vec<_>>().join(" OR ")
}

pub(crate) fn node_content_hash(
    kind: &str,
    title: &str,
    summary: &str,
    tags: &[String],
    aliases: &[String],
) -> String {
    let mut h = Sha256::new();
    h.update(b"kbg-idx-v2:");
    h.update(kind.as_bytes());
    h.update(b"\0");
    h.update(title.as_bytes());
    h.update(b"\0");
    h.update(summary.as_bytes());
    h.update(b"\0");
    for t in tags {
        h.update(t.as_bytes());
        h.update(b",");
    }
    h.update(b"\0");
    for a in aliases {
        h.update(a.as_bytes());
        h.update(b",");
    }
    format!("{:x}", h.finalize())
}

fn fnv64(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64 ^ seed;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn add_feature(vec: &mut [f32; HASH_VEC_DIMS], key: &str, weight: f32) {
    let b = key.as_bytes();
    let h1 = fnv64(0x9e3779b97f4a7c15, b);
    let h2 = fnv64(0xbf58476d1ce4e5b9, b);
    let idx = (h1 as usize) % HASH_VEC_DIMS;
    let sign = if (h2 & 1) == 0 { 1.0f32 } else { -1.0f32 };
    vec[idx] += sign * weight;
}

fn accumulate_text(vec: &mut [f32; HASH_VEC_DIMS], text: &str, scale: f32) {
    let lc = text.trim().to_lowercase();
    if lc.is_empty() {
        return;
    }
    let (bigrams, ascii) = extract_terms(&lc);
    for bg in &bigrams {
        let w = if is_synonym_term(bg) { 0.85 } else { 1.4 };
        add_feature(vec, bg, w * scale);
    }
    for w in &ascii {
        let wt = if is_synonym_term(w) { 1.0 } else { 1.6 };
        add_feature(vec, w, wt * scale);
    }
    for gid in match_synonym_groups(&lc) {
        add_feature(vec, &format!("syn:{gid}"), 1.4 * scale);
    }
    // Lightweight Han character unigrams for subtle paraphrase overlap
    let mut seen_ch = BTreeSet::new();
    for ch in lc.chars().filter(|&c| is_han(c)) {
        if seen_ch.insert(ch) {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            add_feature(vec, s, 0.22 * scale);
        }
    }
}

fn l2_normalize(vec: &mut [f32; HASH_VEC_DIMS]) {
    let norm = vec.iter().map(|&x| x * x).sum::<f32>().sqrt();
    if norm > 1e-6 {
        for x in vec.iter_mut() {
            *x /= norm;
        }
    }
}

pub(crate) fn compute_node_vector(
    title: &str,
    aliases: &[String],
    tags: &[String],
    summary: &str,
) -> [f32; HASH_VEC_DIMS] {
    let mut vec = [0.0f32; HASH_VEC_DIMS];
    accumulate_text(&mut vec, title, 2.2);
    for a in aliases {
        accumulate_text(&mut vec, a, 1.8);
    }
    for t in tags {
        accumulate_text(&mut vec, t, 1.4);
    }
    accumulate_text(&mut vec, summary, 1.0);
    l2_normalize(&mut vec);
    vec
}

pub(crate) fn compute_query_vector(query: &str) -> [f32; HASH_VEC_DIMS] {
    let mut vec = [0.0f32; HASH_VEC_DIMS];
    accumulate_text(&mut vec, query, 1.5);
    l2_normalize(&mut vec);
    vec
}

pub(crate) fn encode_vector(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for &f in vec {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

pub(crate) fn decode_vector(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Some(out)
}

pub(crate) fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum::<f32>()
}

pub(crate) fn l2_normalize_vec(vec: &mut [f32]) {
    let norm = vec.iter().map(|&x| x * x).sum::<f32>().sqrt();
    if norm > 1e-6 {
        for x in vec.iter_mut() {
            *x /= norm;
        }
    }
}

const EMBED_SUMMARY_SHORT_LIMIT: usize = 900;
const EMBED_HEAD_CHARS: usize = 420;
const EMBED_MID_CHARS: usize = 580;
const EMBED_TAIL_CHARS: usize = 300;
const EMBED_TOTAL_MAX_CHARS: usize = 1550;

const HIGH_SALIENCE_MARKERS: &[&str] = &[
    "核心决议", "关键事实", "最终核准", "结论", "决议", "决定", "验收", "核准", "签字",
    "decision", "conclusion",
];

const STD_SALIENCE_MARKERS: &[&str] = &[
    "核心", "风险", "方案", "负责人", "预算", "经费", "截至", "截止", "有效期", "排期",
    "里程碑", "回滚", "停机", "切换", "折扣", "成本", "owner", "budget", "deadline", "risk",
];

fn score_salient_span(text: &str, line_freq: usize) -> f64 {
    let lc = text.to_lowercase();
    let mut score = 0.0f64;
    for marker in HIGH_SALIENCE_MARKERS {
        if lc.contains(marker) {
            score += 4.0;
        }
    }
    for marker in STD_SALIENCE_MARKERS {
        if lc.contains(marker) {
            score += 2.0;
        }
    }
    if score > 0.0 && lc.chars().any(|c| c.is_ascii_digit()) {
        score += 1.5;
    }
    if line_freq > 1 {
        score /= (line_freq as f64) * 2.0;
    }
    score
}

/// Builds a balanced multi-span summary for neural embedding when `summary` exceeds 900 chars:
/// preserves head (~420 chars) + highest-salience/middle span (~580 chars) + tail (~300 chars)
/// using char-indexed slices so UTF-8 boundaries are always valid.
pub(crate) fn extract_balanced_embed_summary(summary: &str) -> String {
    let trimmed = summary.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= EMBED_SUMMARY_SHORT_LIMIT {
        return trimmed.to_owned();
    }

    let head_end = EMBED_HEAD_CHARS.min(chars.len());
    let tail_start = chars.len().saturating_sub(EMBED_TAIL_CHARS).max(head_end);
    if tail_start <= head_end {
        return chars.into_iter().take(EMBED_TOTAL_MAX_CHARS).collect();
    }

    // Split into line spans with char indices and count line repetition frequency
    // so repeated boilerplate headers/footers do not outscore unique fact paragraphs.
    let mut lines: Vec<(usize, usize, String)> = Vec::new();
    let mut line_counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut cursor = 0usize;
    while cursor < chars.len() {
        let mut end = cursor;
        while end < chars.len() && chars[end] != '\n' {
            end += 1;
        }
        let line: String = chars[cursor..end].iter().collect();
        let norm = line.trim().to_owned();
        if !norm.is_empty() {
            *line_counts.entry(norm.clone()).or_default() += 1;
            lines.push((cursor, end, norm));
        }
        cursor = end + 1;
    }

    let mut best: Option<(f64, usize, usize)> = None;
    for (ls, le, norm) in &lines {
        if *le <= head_end || *ls >= tail_start {
            continue;
        }
        let freq = line_counts.get(norm).copied().unwrap_or(1);
        let seg_start = (*ls).max(head_end);
        let seg_end = (*le).min(tail_start);
        let seg_len = seg_end.saturating_sub(seg_start);
        if seg_len <= EMBED_MID_CHARS {
            let text: String = chars[seg_start..seg_end].iter().collect();
            let sc = score_salient_span(&text, freq);
            if sc > 0.0 && best.is_none_or(|(b_sc, _, _)| sc > b_sc) {
                best = Some((sc, seg_start, seg_end));
            }
        } else {
            // Long single-paragraph document without newlines: scan sliding 240-char windows.
            const WIN: usize = 240;
            const STEP: usize = 120;
            let mut pos = seg_start;
            while pos < seg_end {
                let wend = (pos + WIN).min(seg_end);
                let text: String = chars[pos..wend].iter().collect();
                let sc = score_salient_span(&text, freq);
                if sc > 0.0 && best.is_none_or(|(b_sc, _, _)| sc > b_sc) {
                    best = Some((sc, pos, wend));
                }
                if wend == seg_end {
                    break;
                }
                pos += STEP;
            }
        }
    }

    let (mid_start, mid_end) = if let Some((_, bs, be)) = best {
        let span = be.saturating_sub(bs);
        let lead = EMBED_MID_CHARS.saturating_sub(span) / 4;
        let max_start = tail_start.saturating_sub(EMBED_MID_CHARS).max(head_end);
        let ms = bs.saturating_sub(lead).clamp(head_end, max_start);
        let me = (ms + EMBED_MID_CHARS).min(tail_start);
        (ms, me)
    } else {
        // Fallback: balanced middle third of the document.
        let center = chars.len() / 2;
        let max_start = tail_start.saturating_sub(EMBED_MID_CHARS).max(head_end);
        let ms = center
            .saturating_sub(EMBED_MID_CHARS / 2)
            .clamp(head_end, max_start);
        let me = (ms + EMBED_MID_CHARS).min(tail_start);
        (ms, me)
    };

    let head: String = chars[..head_end].iter().collect();
    let mid: String = chars[mid_start..mid_end].iter().collect();
    let tail: String = chars[tail_start..].iter().collect();
    let mut out = String::with_capacity(head.len() + mid.len() + tail.len() + 12);
    out.push_str(head.trim_end());
    if !mid.trim().is_empty() {
        out.push_str(" … ");
        out.push_str(mid.trim());
    }
    if !tail.trim().is_empty() {
        out.push_str(" … ");
        out.push_str(tail.trim_start());
    }
    out
}

pub(crate) fn format_node_embed_text(
    title: &str,
    aliases: &[String],
    tags: &[String],
    summary: &str,
) -> String {
    let mut parts = Vec::with_capacity(4);
    if !title.trim().is_empty() {
        parts.push(title.trim().to_owned());
    }
    if !aliases.is_empty() {
        parts.push(format!("别名：{}", aliases.join("、")));
    }
    if !tags.is_empty() {
        parts.push(format!("标签：{}", tags.join("、")));
    }
    if !summary.trim().is_empty() {
        parts.push(extract_balanced_embed_summary(summary));
    }
    parts.join("；").chars().take(EMBED_TOTAL_MAX_CHARS).collect()
}

pub(crate) trait KbTextEmbedder: Send + Sync {
    fn model_id(&self) -> &str;
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String>;
    fn embed_query(&self, query: &str) -> Result<Vec<f32>, String> {
        let batch = vec![query.to_owned()];
        self.embed_batch(&batch)?
            .into_iter()
            .next()
            .ok_or_else(|| "empty_query_embedding".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p0_08_format_node_embed_text_preserves_head_salient_middle_and_tail_on_long_docs() {
        let short = "短文档摘要内容，长度不足900字符。";
        assert_eq!(extract_balanced_embed_summary(short), short);

        let pre = "【背景说明】例行巡检与会议室排班记录，常规行政模板说明，不构成最终预算签批或正式合同变更依据。\n";
        let post = "【附录备忘】每周三上午十点例会，投影仪由行政维护，文档编号 WIKI-001。\n";
        let mut long_doc = String::new();
        for _ in 0..24 {
            long_doc.push_str(pre);
        }
        long_doc.push_str("核心决议与关键事实：停机窗口严格控制在12分钟以内，回滚演练由何志远签字验收。\n");
        for _ in 0..20 {
            long_doc.push_str(post);
        }
        long_doc.push_str("尾部归档签收编号 END-MARKER-9981。");
        assert!(long_doc.chars().count() > 2000);

        let embed = format_node_embed_text(
            "星桥数据库迁移白皮书",
            &["星桥方案".into()],
            &["迁移".into()],
            &long_doc,
        );
        assert!(embed.chars().count() <= EMBED_TOTAL_MAX_CHARS);
        assert!(embed.contains("星桥数据库迁移白皮书"));
        assert!(embed.contains("【背景说明】"));
        assert!(
            embed.contains("核心决议与关键事实：停机窗口严格控制在12分钟以内"),
            "embed text lost middle core fact: {embed}"
        );
        assert!(embed.contains("END-MARKER-9981"));

        // Single-line Unicode/emoji document without newlines must also stay UTF-8 safe & capture middle fact.
        let mut no_nl = "🚀常规背景段落描述".repeat(120);
        no_nl.push_str("最终核准预算金额为260万元，负责人林知微。");
        no_nl.push_str(&"📌尾部附加说明信息".repeat(100));
        let embed_no_nl = format_node_embed_text("无换行长文", &[], &[], &no_nl);
        assert!(embed_no_nl.chars().count() <= EMBED_TOTAL_MAX_CHARS);
        assert!(embed_no_nl.contains("260万元"));
        assert!(embed_no_nl.contains("林知微"));
    }

    #[test]
    fn p2_09_extract_terms_and_fts_preserve_symbol_tokens() {
        let (_, asc) = extract_terms("后端采用 C++ / C# 与 F# 和 .NET 混合架构");
        assert!(asc.contains("c++"), "missing c++ in {asc:?}");
        assert!(asc.contains("c#"), "missing c# in {asc:?}");
        assert!(asc.contains("f#"), "missing f# in {asc:?}");
        assert!(asc.contains(".net"), "missing .net in {asc:?}");

        assert!(contains_ascii_word("后端使用c++开发", "c++"));
        assert!(contains_ascii_word("采用 c#/.net 框架", "c#"));
        assert!(contains_ascii_word("采用 c#/.net 框架", ".net"));
        assert!(!contains_ascii_word("abc# 标记", "c#"));

        let expr = build_query_fts_expr("C++ 与 C#");
        assert!(expr.contains(&fts_encode_token("c++")));
        assert!(expr.contains(&fts_encode_token("c#")));
    }
}
