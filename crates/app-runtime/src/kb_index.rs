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
        } else if chars[i].is_ascii_alphanumeric() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '-' | '_' | '.'))
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let word = word.trim_matches(['-', '_', '.']);
            if word.len() >= 2 && !is_stop(word) {
                ascii.insert(word.to_owned());
            }
        } else {
            i += 1;
        }
    }
    (bigrams, ascii)
}

pub(crate) fn contains_ascii_word(hay: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(pos) = hay[from..].find(word) {
        let abs = from + pos;
        let left_ok =
            abs == 0 || !hay[..abs].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric());
        let end = abs + word.len();
        let right_ok =
            end == hay.len() || !hay[end..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
        if left_ok && right_ok {
            return true;
        }
        from = abs + 1;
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
        parts.push(summary.trim().chars().take(900).collect());
    }
    parts.join("；").chars().take(1200).collect()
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
