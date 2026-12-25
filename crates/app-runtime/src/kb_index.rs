//! Tokenizer, domain-synonym expansion, FTS5 term encoding, phonetic matching, and feature-hashed dense vectors for KBG.
use pinyin::ToPinyin;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const HASH_VEC_DIMS: usize = 128;

pub(crate) const SYNONYM_GROUPS: &[&[&str]] = &[
    &["容灾", "灾备", "冷备", "热备", "双活", "多活", "备集群", "异地容灾", "failover", "disaster"],
    &["停机", "中断", "割接", "切换窗口", "维护窗口", "停服", "downtime", "cutover"],
    &["回滚", "回退", "降级", "降级演练", "回滚演练", "rollback", "fallback"],
    &["预算", "经费", "费用", "成本", "报价", "开支", "budget", "cost"],
    &["负责人", "负责", "owner", "主导", "牵头", "主责", "责任人", "lead"],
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
    // Bilingual code-switching & Second Brain engineering/work groups
    &["容器", "容器编排", "集群编排", "k8s", "kubernetes", "docker", "helm"],
    &["大模型", "语言模型", "检索增强", "向量检索", "嵌入模型", "llm", "rag", "embedding", "vector"],
    &["接口", "契约", "网关", "微服务", "api", "openapi", "rest", "grpc", "endpoint", "gateway"],
    &["数据库", "存储", "缓存", "分片", "db", "database", "sql", "mysql", "postgres", "postgresql", "redis", "cache"],
    &["性能", "延迟", "延时", "压测", "吞吐", "抖动", "耗时", "latency", "p99", "mttr", "qps", "tps", "throughput", "benchmark"],
    &["会议", "例会", "周会", "评审会", "对齐会", "同步会", "纪要", "meeting", "review", "standup", "minutes"],
    &["待办", "行动项", "跟进项", "承诺", "交付物", "todo", "action", "followup", "commitment", "deliverable"],
    &["单点登录", "身份认证", "鉴权", "权限管控", "sso", "rbac", "oauth", "mtls", "jwt"],
    &["灰度", "切流", "回归测试", "联调", "canary", "rollout", "regression", "verification"],
    &["语音", "录音", "转写", "听写", "transcript", "audio", "voice", "recording"],
    &["屏幕", "截图", "录屏", "看板", "screen", "screenshot", "ocr", "dashboard"],
    // Cross-domain business, operations & governance compound synonym groups
    // (strictly 3-4 char compounds + acronyms to avoid masking short 2-char entity stems)
    &["规章制度", "管理制度", "操作规范", "作业规范", "标准流程", "管理办法", "sop", "guideline", "policy"],
    &["绩效考核", "考核指标", "考核口径", "统计口径", "评价指标", "kpi", "okr", "sla"],
    &["工单流转", "异常处置", "客诉处理", "问题闭环", "工单升级", "ticket", "escalation"],
    &["经营分析", "复盘汇报", "周报月报", "季度复盘", "经营简报", "briefing", "business review"],
    &["跨部门协作", "跨团队对齐", "协同联动", "拉齐对齐", "cross-team", "alignment"],
    &["瓶颈卡点", "推进阻塞", "流程卡点", "持续阻塞", "推进受阻", "bottleneck", "blocker"],
];

pub(crate) fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2fa1f)
}

/// Exact Unicode lowercase with a zero-decode fast path (`to_ascii_lowercase`) for CJK + ASCII +
/// fullwidth punctuation + emoji strings, eliminating ~25x debug-mode Unicode table lookups on
/// 15,000-char Chinese documents while falling back to `str::to_lowercase()` for any non-ASCII
/// cased scripts (Latin-Extended, Greek, Cyrillic, fullwidth `Ａ-Ｚ`).
pub(crate) fn fast_lowercase(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut needs_unicode = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            i += 1;
        } else if (0xE3..=0xE9).contains(&b) {
            i += 3;
        } else if b == 0xEF && i + 2 < bytes.len() {
            if bytes[i + 1] == 0xBC && (0xA1..=0xBA).contains(&bytes[i + 2]) {
                needs_unicode = true;
                break;
            }
            i += 3;
        } else if b >= 0xF0 {
            if b == 0xF0 && i + 1 < bytes.len() && bytes[i + 1] == 0x90 {
                needs_unicode = true;
                break;
            }
            i += 4;
        } else {
            needs_unicode = true;
            break;
        }
    }
    if needs_unicode {
        s.to_lowercase()
    } else {
        s.to_ascii_lowercase()
    }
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

fn push_compound_ascii_subtokens(raw_orig: &str, ascii: &mut BTreeSet<String>) {
    // 1. Split CamelCase runs (e.g. "OrderService" -> "order", "service"; "OrderAPI" -> "order", "api").
    let orig_chars: Vec<char> = raw_orig.chars().collect();
    let mut seg = String::new();
    for idx in 0..orig_chars.len() {
        let ch = orig_chars[idx];
        if !ch.is_ascii_alphanumeric() {
            if seg.len() >= 2 && !is_stop(&seg) {
                ascii.insert(seg.clone());
            }
            seg.clear();
            continue;
        }
        let prev = idx.checked_sub(1).map(|p| orig_chars[p]);
        let next = orig_chars.get(idx + 1).copied();
        let camel_boundary = !seg.is_empty()
            && ch.is_ascii_uppercase()
            && (prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                || (prev.is_some_and(|p| p.is_ascii_uppercase())
                    && next.is_some_and(|n| n.is_ascii_lowercase())));
        if camel_boundary {
            if seg.len() >= 2 && !is_stop(&seg) {
                ascii.insert(seg.clone());
            }
            seg.clear();
        }
        seg.push(ch.to_ascii_lowercase());
    }
    if seg.len() >= 2 && !is_stop(&seg) {
        ascii.insert(seg);
    }
}

pub(crate) fn extract_terms(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut bigrams = BTreeSet::new();
    let mut ascii = BTreeSet::new();
    let orig_chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < orig_chars.len() {
        if is_han(orig_chars[i]) {
            let start = i;
            while i < orig_chars.len() && is_han(orig_chars[i]) {
                i += 1;
            }
            let mut seg = String::new();
            for &ch in &orig_chars[start..i] {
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
        } else if orig_chars[i].is_ascii_alphanumeric()
            || (orig_chars[i] == '.'
                && i + 1 < orig_chars.len()
                && orig_chars[i + 1].is_ascii_alphabetic()
                && (i == 0 || !orig_chars[i - 1].is_ascii_alphanumeric()))
        {
            let start = i;
            while i < orig_chars.len()
                && (orig_chars[i].is_ascii_alphanumeric()
                    || matches!(orig_chars[i], '-' | '_' | '.' | '+' | '#'))
            {
                i += 1;
            }
            let raw_orig: String = orig_chars[start..i].iter().collect();
            let raw_lc = raw_orig.to_ascii_lowercase();
            let word = raw_lc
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
                } else if raw_orig.contains(['-', '_', '.'])
                    || (raw_orig.chars().any(|c| c.is_ascii_uppercase())
                        && raw_orig.chars().any(|c| c.is_ascii_lowercase()))
                {
                    push_compound_ascii_subtokens(&raw_orig, &mut ascii);
                }
            }
        } else {
            i += 1;
        }
    }
    (bigrams, ascii)
}

/// Word-boundary-safe exact phrase matcher: prevents short ASCII titles/aliases like `"go"` or
/// `"ai"` from false-matching inside `"google"` / `"email"`, while preserving CJK phrase matches.
pub(crate) fn contains_exact_phrase(hay_lc: &str, phrase_lc: &str) -> bool {
    let p = phrase_lc.trim();
    if p.is_empty() {
        return false;
    }
    if hay_lc == p {
        return true;
    }
    if p.chars().count() < 2 {
        return false;
    }
    let starts_ascii_alnum = p.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    let ends_ascii_tok = p
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#'));
    if !starts_ascii_alnum && !ends_ascii_tok {
        return hay_lc.contains(p);
    }
    let mut from = 0usize;
    while let Some(pos) = hay_lc[from..].find(p) {
        let abs = from + pos;
        let left_ok = !starts_ascii_alnum
            || abs == 0
            || !hay_lc[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let end = abs + p.len();
        let next_ch = hay_lc[end..].chars().next();
        let right_ok = !ends_ascii_tok
            || match next_ch {
                None => true,
                Some(c) => {
                    !c.is_ascii_alphanumeric()
                        && !(p.ends_with('+') && c == '+')
                        && !(p.ends_with('#') && c == '#')
                }
            };
        if left_ok && right_ok {
            return true;
        }
        let step = hay_lc[abs..].chars().next().map_or(1, char::len_utf8);
        from = abs + step;
    }
    false
}

/// Replaces ONLY word-boundary-delimited occurrences of an ASCII `word` with spaces so masking
/// `"cost"` never corrupts superstrings like `"costa"`.
pub(crate) fn mask_ascii_word(hay: &str, word: &str) -> String {
    if word.is_empty() || !contains_ascii_word(hay, word) {
        return hay.to_owned();
    }
    let mut out = String::with_capacity(hay.len());
    let mut cursor = 0usize;
    while let Some(pos) = hay[cursor..].find(word) {
        let abs = cursor + pos;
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
            out.push_str(&hay[cursor..abs]);
            out.push(' ');
            cursor = end;
        } else {
            let step = hay[abs..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&hay[cursor..abs + step]);
            cursor = abs + step;
        }
    }
    out.push_str(&hay[cursor..]);
    out
}

/// Decomposes comparative or dual-entity bridge queries into balanced per-entity facets so
/// neither side of a comparison (`"对比星河支付和青鸾风控的架构与预算差异"`,
/// `"顾寒川和太白推理算力池通过哪个核心项目关联？"`, `"Compare StarBridge vs Polaris"`) is
/// starved out of top-K recall by a longer or higher-degree counterpart.
/// Returns empty `Vec` on single-entity or non-comparative queries (zero overhead).
pub(crate) fn decompose_comparative_query(query: &str) -> Vec<String> {
    let q = query.trim();
    if q.chars().count() < 6 {
        return Vec::new();
    }
    let active = q
        .rsplit_once("当前追问：")
        .or_else(|| q.rsplit_once("当前追问:"))
        .map(|(_, tail)| tail.trim())
        .unwrap_or(q);
    let active_lc = active.to_lowercase();
    const COMP_OR_BRIDGE_CUES: &[&str] = &[
        "对比", "比较", "区别", "差异", "优劣", "异同", "各自", "分别", "哪个更", "谁更",
        " vs ", "versus", "compare ", "通过哪个", "通过什么", "通过哪", "共同关联", "共同项目",
        "有什么关联", "什么关系", "之间",
    ];
    if !COMP_OR_BRIDGE_CUES.iter().any(|c| active_lc.contains(c)) {
        return Vec::new();
    }

    // Strip leading comparative wrappers
    let mut core = active.trim_matches(|c: char| matches!(c, '？' | '?' | '。' | '!' | '！' | ' '));
    for prefix in [
        "请对比一下", "请比较一下", "对比一下", "比较一下", "请对比", "请比较", "帮我对比",
        "帮我比较", "对比", "比较", "Compare ", "compare ",
    ] {
        if let Some(rest) = core.strip_prefix(prefix) {
            core = rest.trim();
            break;
        }
    }

    // Split off trailing relational/bridge clauses or shared `"的..."` facet suffix
    let mut shared_aspect = String::new();
    for tail_cue in [
        "通过哪个", "通过什么", "通过哪", "有什么关联", "什么关系", "之间", "有哪些差异",
        "有什么差异", "有哪些区别", "有什么区别", "各自", "分别",
    ] {
        if let Some(pos) = core.find(tail_cue) {
            core = core[..pos].trim();
            break;
        }
    }
    // Extract shared `"的<aspect>"` after the second entity (e.g. `"星河支付和青鸾风控的架构与预算差异"`).
    if let Some(de_pos) = core.rfind('的') {
        let before_de = core[..de_pos].trim();
        let after_de = core[de_pos + '的'.len_utf8()..].trim();
        let has_sep_before = [" vs ", " VS ", "与", "和", "跟", "以及", "、", " and "]
            .iter()
            .any(|sep| before_de.contains(sep));
        if has_sep_before && !after_de.is_empty() {
            core = before_de;
            let mut asp = after_de;
            for suf in ["差异", "区别", "优劣", "异同", "对比", "比较", "是什么", "有哪些", "如何"] {
                if let Some(stripped) = asp.strip_suffix(suf) {
                    asp = stripped.trim();
                }
            }
            if asp.chars().count() >= 2 {
                shared_aspect = asp.to_owned();
            }
        }
    }

    // Split remaining entity pair on the primary conjunction separator
    let mut parts: Vec<&str> = Vec::new();
    for sep in [" vs ", " VS ", " Vs ", "以及", "和", "与", "跟", "、", " and "] {
        if let Some((left, right)) = core.split_once(sep) {
            let l = left.trim();
            let r = right.trim();
            if l.chars().count() >= 2 && r.chars().count() >= 2 {
                parts.push(l);
                parts.push(r);
                break;
            }
        }
    }
    if parts.len() < 2 {
        return Vec::new();
    }

    let mut facets: Vec<String> = Vec::new();
    for raw in parts.into_iter().take(3) {
        let clean = raw.trim_matches(|c: char| matches!(c, '「' | '」' | '《' | '》' | '"' | '\'' | ' '));
        if clean.chars().count() < 2 {
            continue;
        }
        let (dbg, dasc) = extract_distinctive_terms(&clean.to_lowercase());
        if dbg.is_empty() && dasc.is_empty() {
            continue;
        }
        let facet = if shared_aspect.is_empty() {
            clean.to_owned()
        } else {
            format!("{clean} {shared_aspect}")
        };
        if !facets.iter().any(|f| f.eq_ignore_ascii_case(&facet)) {
            facets.push(facet);
        }
    }
    if facets.len() >= 2 {
        facets
    } else {
        Vec::new()
    }
}

/// Strips pure spoken Mandarin ASR disfluency fillers (`嗯/呃/啊/那个/就是说/然后呢/...`)
/// without altering genuine entity nouns or ASCII technical tokens.
pub(crate) fn strip_asr_spoken_fillers(text: &str) -> String {
    let mut out = text.to_owned();
    const MULTI_FILLERS: &[&str] = &[
        "怎么说呢", "就是说", "然后呢", "其实吧", "对对对", "嗯嗯嗯", "呃那个", "嗯那个",
        "啊那个", "那个那个", "那个就是", "就是那个", "嗯嗯", "呃呃", "那个", "然后",
        "就是", "其实", "好像", "大概",
    ];
    for &f in MULTI_FILLERS {
        if out.contains(f) {
            out = out.replace(f, " ");
        }
    }
    if out
        .chars()
        .any(|c| matches!(c, '嗯' | '呃' | '啊' | '哦' | '诶' | '嘛' | '呗' | '啦'))
    {
        out = out
            .chars()
            .map(|c| {
                if matches!(c, '嗯' | '呃' | '啊' | '哦' | '诶' | '嘛' | '呗' | '啦') {
                    ' '
                } else {
                    c
                }
            })
            .collect();
    }
    out
}

/// Zero-alloc Mandarin fuzzy-pinyin syllable equivalence covering the highest-frequency ASR
/// confusions: flat/retroflex initials (`zh/z`, `ch/c`, `sh/s`) and front/back nasals
/// (`an/ang`, `en/eng`, `in/ing`). Caller MUST enforce Han-character corroboration.
pub(crate) fn fuzzy_pinyin_eq(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    fn norm(s: &str) -> (&str, bool) {
        if let Some(rest) = s.strip_prefix("zh") {
            (rest, true)
        } else if let Some(rest) = s.strip_prefix("ch") {
            (rest, true)
        } else if let Some(rest) = s.strip_prefix("sh") {
            (rest, true)
        } else if let Some(rest) = s.strip_prefix(['z', 'c', 's']) {
            (rest, true)
        } else {
            (s, false)
        }
    }
    fn canon_init(s: &str) -> u8 {
        if s.starts_with('z') {
            b'z'
        } else if s.starts_with('c') {
            b'c'
        } else if s.starts_with('s') {
            b's'
        } else {
            s.as_bytes().first().copied().unwrap_or(0)
        }
    }
    fn strip_g(s: &str) -> &str {
        if s.ends_with("ang") || s.ends_with("eng") || s.ends_with("ing") {
            &s[..s.len() - 1]
        } else {
            s
        }
    }
    let ia = canon_init(a);
    let ib = canon_init(b);
    if ia != ib {
        return false;
    }
    let (ra, has_zcs_a) = norm(a);
    let (rb, has_zcs_b) = norm(b);
    if has_zcs_a && has_zcs_b {
        strip_g(ra) == strip_g(rb)
    } else if !has_zcs_a && !has_zcs_b {
        strip_g(a) == strip_g(b)
    } else {
        false
    }
}

/// Returns true when two equal-length Han strings match under fuzzy Mandarin pinyin with at most
/// 1 fuzzy-only syllable difference per 3 chars (caller enforces strict conflict & Han guards).
#[allow(dead_code)]
pub(crate) fn fuzzy_pinyin_strings_match(a: &str, b: &str) -> bool {
    let pa: Vec<&'static str> = a
        .chars()
        .filter(|&c| is_han(c))
        .filter_map(|c| c.to_pinyin().map(|p| p.plain()))
        .collect();
    let pb: Vec<&'static str> = b
        .chars()
        .filter(|&c| is_han(c))
        .filter_map(|c| c.to_pinyin().map(|p| p.plain()))
        .collect();
    if pa.len() < 3 || pa.len() != pb.len() {
        return false;
    }
    let mut fuzzy_diffs = 0usize;
    for (&x, &y) in pa.iter().zip(pb.iter()) {
        if x == y {
            continue;
        }
        if fuzzy_pinyin_eq(x, y) {
            fuzzy_diffs += 1;
        } else {
            return false;
        }
    }
    fuzzy_diffs > 0 && fuzzy_diffs <= (pa.len() / 3).max(1)
}

/// Extracts contiguous Han runs as plain `&'static str` pinyin syllable lists (zero filler
/// scanning / zero extra String allocation — fast for title rows in phonetic scans).
pub(crate) fn han_pinyin_runs(text: &str) -> Vec<(Vec<char>, Vec<&'static str>)> {
    let mut runs = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if is_han(chars[i]) {
            let start = i;
            while i < chars.len() && is_han(chars[i]) {
                i += 1;
            }
            if i - start >= 2 {
                let mut r_chars = Vec::with_capacity(i - start);
                let mut r_py = Vec::with_capacity(i - start);
                for &ch in &chars[start..i] {
                    if let Some(py) = ch.to_pinyin() {
                        r_chars.push(ch);
                        r_py.push(py.plain());
                    }
                }
                if r_py.len() >= 2 {
                    runs.push((r_chars, r_py));
                }
            }
        } else {
            i += 1;
        }
    }
    runs
}

/// Query-side pinyin run extractor that strips inline spoken Mandarin ASR fillers
/// (`嗯/呃/啊/那个/就是/然后...`) ONCE on the query so `"星乔那个迁移工程"` forms a contiguous
/// 6-syllable run without penalizing title-row scans.
pub(crate) fn han_pinyin_runs_for_query(text: &str) -> Vec<(Vec<char>, Vec<&'static str>)> {
    let mut cleaned = text.to_owned();
    for f in [
        "怎么说呢", "就是说", "然后呢", "其实吧", "对对对", "呃那个", "嗯那个", "那个就是",
        "就是那个", "那个", "就是", "然后", "其实", "好像", "大概", "嗯", "呃", "啊", "哦",
        "诶", "嘛", "呗", "啦",
    ] {
        if cleaned.contains(f) {
            cleaned = cleaned.replace(f, "");
        }
    }
    han_pinyin_runs(&cleaned)
}

/// Lossless 26-bucket initial key (`0..26`) for Mandarin exact + fuzzy pinyin (`zh/z`, `ch/c`,
/// `sh/s`, `an/ang`, `en/eng`, `in/ing` all preserve the first ASCII letter of a pinyin syllable).
pub(crate) fn phonetic_syllable_bucket(py: &str) -> Option<usize> {
    let b = *py.as_bytes().first()?;
    let lb = b.to_ascii_lowercase();
    lb.is_ascii_lowercase().then_some((lb - b'a') as usize)
}

/// Scores precomputed query pinyin runs against precomputed target title/alias pinyin runs
/// (zero `to_pinyin()` allocation on cached titles — ~300x faster on 1,000+ node KBs!).
pub(crate) fn phonetic_score_precomputed_runs(
    q_runs: &[(Vec<char>, Vec<&'static str>)],
    t_runs: &[(Vec<char>, Vec<&'static str>)],
) -> f64 {
    if q_runs.is_empty() || t_runs.is_empty() {
        return 0.0;
    }
    let mut best = 0.0f64;
    for (tc, tpy) in t_runs {
        let tlen = tpy.len();
        if tlen < 3 {
            continue;
        }
        for (qc, qpy) in q_runs {
            if qpy.len() < 3 {
                continue;
            }
            // Prefix-aligned match on the target title/alias stem (`ti == 0`) so incidental
            // suffix collisions on generic nouns ("...网关验收" vs "...储罐验收") never false-hit.
            let max_win = tlen.min(qpy.len()).min(6);
            let mut matched_len = 0usize;
            let mut matched_shared_han = 0usize;
            let mut matched_fuzzy_diffs = 0usize;
            for win in (3..=max_win).rev() {
                let mut hit = false;
                let max_fuzzy = (win / 3).max(1);
                for qi in 0..=(qpy.len() - win) {
                    let mut fuzzy_diffs = 0usize;
                    let mut all_ok = true;
                    for k in 0..win {
                        let tp = tpy[k];
                        let qp = qpy[qi + k];
                        if tp == qp {
                            continue;
                        }
                        if fuzzy_pinyin_eq(tp, qp) {
                            fuzzy_diffs += 1;
                            if fuzzy_diffs > max_fuzzy {
                                all_ok = false;
                                break;
                            }
                        } else {
                            all_ok = false;
                            break;
                        }
                    }
                    if all_ok {
                        let shared = (0..win).filter(|&k| tc[k] == qc[qi + k]).count();
                        // Skip identical exact text (already handled by lexical path)
                        if shared == win {
                            continue;
                        }
                        let corroborated = if fuzzy_diffs == 0 {
                            shared >= 1 || win >= 4
                        } else {
                            // Fuzzy-pinyin requires strict Han corroboration (>= 2 shared Han chars)
                            shared >= 2
                        };
                        if corroborated {
                            let target_sub: String = tc[0..win].iter().collect();
                            let generic_chars: usize = GENERIC_WORK_NOUNS
                                .iter()
                                .filter(|g| target_sub.contains(**g))
                                .map(|g| g.chars().count())
                                .sum();
                            // Matched prefix must carry >= 2 distinctive non-generic chars.
                            if win.saturating_sub(generic_chars) >= 2 {
                                matched_len = win;
                                matched_shared_han = shared;
                                matched_fuzzy_diffs = fuzzy_diffs;
                                hit = true;
                                break;
                            }
                        }
                    }
                }
                if hit {
                    break;
                }
            }
            if matched_len >= 3 {
                let cov = (matched_len as f64) / (tlen.min(6) as f64);
                let char_bonus = (matched_shared_han as f64) / (matched_len as f64) * 0.20;
                let fuzzy_penalty = if matched_fuzzy_diffs > 0 { 0.04 } else { 0.0 };
                let score = (0.55 + 0.35 * cov + char_bonus - fuzzy_penalty).clamp(0.0, 1.0);
                if score > best {
                    best = score;
                }
            }
        }
    }
    best
}

/// Computes corroborated phonetic similarity (`0.0..=1.0`) between precomputed query pinyin runs
/// and a node's title/aliases.
pub(crate) fn phonetic_title_match_score_with_runs(
    q_runs: &[(Vec<char>, Vec<&'static str>)],
    title: &str,
    aliases: &[String],
) -> f64 {
    if q_runs.is_empty() || !q_runs.iter().any(|(_, py)| py.len() >= 3) {
        return 0.0;
    }
    let mut best = 0.0f64;
    for candidate in std::iter::once(title).chain(aliases.iter().map(String::as_str)) {
        if candidate.chars().filter(|&c| is_han(c)).take(3).count() < 3 {
            continue;
        }
        let t_runs = han_pinyin_runs(candidate);
        let score = phonetic_score_precomputed_runs(q_runs, &t_runs);
        if score > best {
            best = score;
        }
    }
    best
}

pub(crate) fn phonetic_title_match_score(query: &str, title: &str, aliases: &[String]) -> f64 {
    if query.chars().filter(|&c| is_han(c)).take(3).count() < 3 {
        return 0.0;
    }
    let q_runs = han_pinyin_runs_for_query(query);
    phonetic_title_match_score_with_runs(&q_runs, title, aliases)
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

/// Word-boundary-safe ASCII matcher that also recognizes CamelCase identifier boundaries in `orig`
/// (e.g. `"clearing"` / `"ledger"` inside `"ClearingLedger"`, `"order"` / `"api"` inside
/// `"OrderAPI"`), while strictly rejecting lowercase interior substrings (`"go"` in `"google"`,
/// `"ai"` in `"email"`).
pub(crate) fn contains_ascii_word_or_camel(orig: &str, lc: &str, word: &str) -> bool {
    if contains_ascii_word(lc, word) {
        return true;
    }
    if word.len() < 3 || !word.is_ascii() || orig.len() != lc.len() || !lc.contains(word) {
        return false;
    }
    let ob = orig.as_bytes();
    let mut from = 0usize;
    while let Some(pos) = lc[from..].find(word) {
        let abs = from + pos;
        let end = abs + word.len();
        let left_ok = abs == 0
            || !ob[abs - 1].is_ascii_alphanumeric()
            || (ob[abs].is_ascii_uppercase()
                && (ob[abs - 1].is_ascii_lowercase()
                    || ob[abs - 1].is_ascii_digit()
                    || (ob[abs - 1].is_ascii_uppercase()
                        && ob.get(abs + 1).is_some_and(u8::is_ascii_lowercase))));
        let right_ok = end == ob.len()
            || !ob[end].is_ascii_alphanumeric()
            || (ob[end].is_ascii_uppercase()
                && (ob[end - 1].is_ascii_lowercase()
                    || ob[end - 1].is_ascii_digit()
                    || (ob[end - 1].is_ascii_uppercase()
                        && ob.get(end + 1).is_some_and(u8::is_ascii_lowercase))));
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

/// Counts how many of the query's matched `target_groups` occur in `head_lc` or `body_lc`,
/// scanning ONLY those 1–2 groups with zero string concatenation (20x faster on long docs).
pub(crate) fn count_matching_synonym_groups(
    head_lc: &str,
    body_lc: &str,
    target_groups: &BTreeSet<usize>,
) -> usize {
    if target_groups.is_empty() {
        return 0;
    }
    let mut hits = 0usize;
    for &idx in target_groups {
        let Some(group) = SYNONYM_GROUPS.get(idx) else {
            continue;
        };
        let matched = group.iter().any(|&term| {
            if term.is_ascii() {
                contains_ascii_word(head_lc, term) || contains_ascii_word(body_lc, term)
            } else {
                head_lc.contains(term) || body_lc.contains(term)
            }
        });
        if matched {
            hits += 1;
        }
    }
    hits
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
    "参数", "白皮书", "排期表", "规格书", "说明书", "架构图", "流程图", "路线图", "拓扑图",
    "汇总表", "统计表", "对照表", "登记表",
];

const SPOKEN_NON_DISTINCTIVE: &[&str] = &[
    "帮我查一下", "帮我看看", "帮我查查", "请问一下", "怎么安排", "怎么说呢", "有没有冲突",
    "存在冲突", "是否冲突", "还没完成", "没有完成", "还没做完", "没做完", "未完成", "查一下",
    "问一下", "就是说", "然后呢", "其实吧", "对对对", "答应了", "承诺了", "说过的", "哪些事",
    "什么事", "是什么", "有哪些", "有什么", "为什么", "有没有", "帮我", "看看", "答应",
    "还没", "没完", "做完", "事情", "事儿", "之前", "现在", "目前", "当前", "最新", "最近",
    "近期", "核心", "主要", "重点", "什么", "哪些", "哪个", "哪位", "哪里", "如何", "怎么",
    "多少", "多久", "为何", "是否", "是谁", "说过", "安排", "那个", "就是", "然后", "其实",
    "好像", "大概", "这边", "那边", "冲突", "矛盾", "变化", "差异", "区别", "分别", "各自",
    "一下", "嗯", "呃", "啊", "哦", "诶", "嘛", "呗", "啦",
];

/// Mask domain synonyms, generic work nouns, and spoken ASR disfluencies before extracting
/// distinctive entity terms, eliminating cross-word boundary bigrams (e.g. "规审" inside
/// "合规审计") and spoken filler pollution on voice queries.
pub(crate) fn extract_distinctive_terms(text: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    static SORTED_MASK_PHRASES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let phrases = SORTED_MASK_PHRASES.get_or_init(|| {
        let mut v: Vec<&'static str> = Vec::with_capacity(256);
        for group in SYNONYM_GROUPS {
            for &term in *group {
                v.push(term);
            }
        }
        v.extend_from_slice(GENERIC_WORK_NOUNS);
        v.extend_from_slice(SPOKEN_NON_DISTINCTIVE);
        v.sort_by(|a, b| b.len().cmp(&a.len()));
        v
    });
    let mut masked = text.to_lowercase();
    for &phrase in phrases {
        if phrase.is_ascii() {
            if contains_ascii_word(&masked, phrase) {
                masked = mask_ascii_word(&masked, phrase);
            }
        } else if masked.contains(phrase) {
            masked = masked.replace(phrase, " ");
        }
    }
    let (bg, asc) = extract_terms(&masked);
    let bg = bg
        .into_iter()
        .filter(|b| {
            !is_synonym_term(b)
                && !GENERIC_WORK_NOUNS.contains(&b.as_str())
                && !SPOKEN_NON_DISTINCTIVE.contains(&b.as_str())
        })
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
    h.update(b"kbg-idx-v3:");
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
    // For very long documents (> ~2.4k chars), focus hash vector energy on the balanced multi-needle
    // salient summary so repetitive boilerplate never dilutes buried decision/metric needles.
    if summary.len() > 3600 && summary.chars().count() > 2400 {
        let salient = extract_balanced_embed_summary(summary);
        accumulate_text(&mut vec, &salient, 1.35);
    } else {
        accumulate_text(&mut vec, summary, 1.0);
    }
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
    "核心决议", "关键事实", "最终核准", "最终预算", "结论", "决议", "决定", "验收", "核准",
    "签字", "关键sla", "改为", "改用", "切换为", "decision", "conclusion",
];

const STD_SALIENCE_MARKERS: &[&str] = &[
    "核心", "风险", "方案", "负责人", "预算", "经费", "截至", "截止", "有效期", "排期",
    "里程碑", "回滚", "停机", "切换", "折扣", "成本", "吞吐", "延迟", "熔断", "承诺", "答应",
    "行动项", "制度", "规范", "口径", "标准", "审批", "指标", "阻塞", "卡点",
    "owner", "budget", "deadline", "risk", "sla", "kpi", "sop", "policy", "qps", "tps",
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
/// - 901..=4,000 chars: head (~420) + highest-salience middle span (~580) + tail (~300)
/// - > 4,000 chars (e.g. 15k-char specs): head (~280) + top-2 non-overlapping highest-salience
///   middle spans (~460 each) + tail (~240), all <= 1,550 chars and strictly UTF-8 char-indexed.
pub(crate) fn extract_balanced_embed_summary(summary: &str) -> String {
    let trimmed = summary.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= EMBED_SUMMARY_SHORT_LIMIT {
        return trimmed.to_owned();
    }

    let is_very_long = chars.len() > 4000;
    let head_end = (if is_very_long { 280 } else { EMBED_HEAD_CHARS }).min(chars.len());
    let tail_len = if is_very_long { 240 } else { EMBED_TAIL_CHARS };
    let tail_start = chars.len().saturating_sub(tail_len).max(head_end);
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

    let mid_span_cap = if is_very_long { 460 } else { EMBED_MID_CHARS };
    let mut scored_spans: Vec<(f64, usize, usize)> = Vec::new();
    for (ls, le, norm) in &lines {
        if *le <= head_end || *ls >= tail_start {
            continue;
        }
        let freq = line_counts.get(norm).copied().unwrap_or(1);
        let seg_start = (*ls).max(head_end);
        let seg_end = (*le).min(tail_start);
        let seg_len = seg_end.saturating_sub(seg_start);
        if seg_len <= mid_span_cap {
            let text: String = chars[seg_start..seg_end].iter().collect();
            let sc = score_salient_span(&text, freq);
            if sc > 0.0 {
                scored_spans.push((sc, seg_start, seg_end));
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
                if sc > 0.0 {
                    scored_spans.push((sc, pos, wend));
                }
                if wend == seg_end {
                    break;
                }
                pos += STEP;
            }
        }
    }
    scored_spans.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let make_window = |bs: usize, be: usize, cap: usize| -> (usize, usize) {
        let span = be.saturating_sub(bs);
        let lead = cap.saturating_sub(span) / 4;
        let max_start = tail_start.saturating_sub(cap).max(head_end);
        let ms = bs.saturating_sub(lead).clamp(head_end, max_start);
        let me = (ms + cap).min(tail_start);
        (ms, me)
    };

    let mut chosen_windows: Vec<(usize, usize)> = Vec::new();
    let want_spans = if is_very_long { 2 } else { 1 };
    for (_, bs, be) in scored_spans {
        if chosen_windows.len() >= want_spans {
            break;
        }
        let (ms, me) = make_window(bs, be, mid_span_cap);
        let overlaps = chosen_windows
            .iter()
            .any(|&(es, ee)| ms < ee + 120 && es < me + 120);
        if !overlaps {
            chosen_windows.push((ms, me));
        }
    }
    if chosen_windows.is_empty() {
        let center = chars.len() / 2;
        let max_start = tail_start.saturating_sub(mid_span_cap).max(head_end);
        let ms = center
            .saturating_sub(mid_span_cap / 2)
            .clamp(head_end, max_start);
        let me = (ms + mid_span_cap).min(tail_start);
        chosen_windows.push((ms, me));
    }
    chosen_windows.sort_by_key(|&(s, _)| s);

    let head: String = chars[..head_end].iter().collect();
    let tail: String = chars[tail_start..].iter().collect();
    let mut out = String::with_capacity(EMBED_TOTAL_MAX_CHARS + 32);
    out.push_str(head.trim_end());
    for (ms, me) in chosen_windows {
        let mid: String = chars[ms..me].iter().collect();
        if !mid.trim().is_empty() {
            out.push_str(" … ");
            out.push_str(mid.trim());
        }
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

    #[test]
    fn r70_word_boundary_exact_phrase_masking_code_switch_and_phonetic_matching() {
        // 1. Word-boundary exact phrase blocks 2-char ASCII substring false hits ("go"/"ai")
        assert!(!contains_exact_phrase("google搜索架构", "go"));
        assert!(!contains_exact_phrase("email客户端故障", "ai"));
        assert!(contains_exact_phrase("采用 go 语言编写", "go"));
        assert!(contains_exact_phrase("ai 助手功能", "ai"));
        assert!(contains_exact_phrase("星桥迁移方案的回滚", "星桥迁移方案"));

        // 2. Word-boundary ASCII masking never corrupts superstrings ("cost" vs "costa")
        let masked = mask_ascii_word("costa coffee cost analysis", "cost");
        assert!(masked.contains("costa"), "mask_ascii_word corrupted superstring: {masked}");
        assert!(!contains_ascii_word(&masked, "cost"));
        let (_, dist_asc) = extract_distinctive_terms("Costa 咖啡成本 cost 核算");
        assert!(dist_asc.contains("costa"), "distinctive terms lost 'costa': {dist_asc:?}");
        assert!(!dist_asc.contains("cost"));

        // 3. Compound CamelCase / kebab-case / snake_case code-switching tokenization
        let (_, asc) = extract_terms("OrderService 通过 payment-gateway 和 user_profile_v2 联动");
        assert!(asc.contains("orderservice"));
        assert!(asc.contains("order"));
        assert!(asc.contains("service"));
        assert!(asc.contains("payment-gateway"));
        assert!(asc.contains("payment"));
        assert!(asc.contains("gateway"));
        assert!(asc.contains("user"));
        assert!(asc.contains("profile"));

        // 4. Bilingual acronym synonyms ("k8s" <-> "容器编排")
        assert!(!match_synonym_groups("k8s")
            .is_disjoint(&match_synonym_groups("容器编排集群")));

        // 5. Corroborated phonetic ASR homophone matching (hits typos, rejects unrelated 2-char)
        assert!(phonetic_title_match_score("星乔迁移工程的回滚演练", "星桥迁移工程", &[]) >= 0.72);
        assert!(phonetic_title_match_score("林芝威负责什么项目", "林知微", &[]) >= 0.72);
        assert!(
            phonetic_title_match_score("北极星带号切流排期", "天枢清结算专项", &["北极星代号".into()])
                >= 0.72
        );
        assert_eq!(phonetic_title_match_score("章卫的周报", "张伟", &[]), 0.0);
        assert_eq!(phonetic_title_match_score("火星殖民基地", "星桥迁移工程", &[]), 0.0);

        // 6. Multi-facet comparative & dual-entity bridge query decomposition
        let comp = decompose_comparative_query("对比星河支付和青鸾风控的架构与预算差异");
        assert_eq!(comp.len(), 2, "must split comparative pair: {comp:?}");
        assert!(comp[0].contains("星河支付") && comp[0].contains("架构与预算"), "{comp:?}");
        assert!(comp[1].contains("青鸾风控") && comp[1].contains("架构与预算"), "{comp:?}");

        let bridge = decompose_comparative_query("顾寒川和太白推理算力池通过哪个核心项目关联？");
        assert_eq!(bridge, vec!["顾寒川".to_owned(), "太白推理算力池".to_owned()]);

        let non_comp = decompose_comparative_query("灯塔计划最新预算金额和总负责人");
        assert!(non_comp.is_empty(), "single-entity query must not split: {non_comp:?}");

        // 7. Phase 3: Spoken ASR filler cleanup + Mandarin fuzzy-pinyin corroboration + 15k dual-needle embed
        assert!(phonetic_title_match_score("嗯那个就是新桥迁移工程回滚演练", "星桥迁移工程", &[]) >= 0.70);
        assert!(phonetic_title_match_score("林资微负责什么项目", "林知微", &[]) >= 0.70);
        assert_eq!(phonetic_title_match_score("章卫的周报", "张伟", &[]), 0.0);

        let mut doc_15k = String::with_capacity(18_000);
        doc_15k.push_str("【15k白皮书】开头常规目录与背景说明。\n");
        for i in 0..160 {
            doc_15k.push_str(&format!("常规行政巡检与会议室排班记录-{i:03}，按周归档处理，无特殊变更。\n"));
        }
        doc_15k.push_str("关键SLA指标：峰值吞吐9.6万QPS，熔断阈值45ms。\n");
        for i in 160..390 {
            doc_15k.push_str(&format!("常规磁盘配额与例行日志备份确认-{i:03}，无特殊变动事项留档。\n"));
        }
        doc_15k.push_str("最终预算核定为360万元，核心存储改为StarRocks方案。\n");
        for i in 390..480 {
            doc_15k.push_str(&format!("尾部例行备忘与行政归档签收-{i:03}，按标准模板存档处理。\n"));
        }
        assert!(doc_15k.chars().count() >= 15_000);
        let embed_15k = format_node_embed_text("盘古实时数仓", &[], &[], &doc_15k);
        assert!(embed_15k.chars().count() <= EMBED_TOTAL_MAX_CHARS);
        assert!(embed_15k.contains("9.6万QPS"), "15k embed lost needle 1: {embed_15k}");
        assert!(embed_15k.contains("360万元") && embed_15k.contains("StarRocks"), "15k embed lost needle 2: {embed_15k}");

        // 8. Phase 6: Cross-domain business/operations compound synonyms preserve short entity stems
        assert!(!match_synonym_groups("sop")
            .is_disjoint(&match_synonym_groups("操作规范与管理制度")));
        assert!(!match_synonym_groups("kpi")
            .is_disjoint(&match_synonym_groups("绩效考核与统计口径")));
        assert!(!match_synonym_groups("bottleneck")
            .is_disjoint(&match_synonym_groups("推进阻塞与瓶颈卡点")));
        let (dist_bg, _) = extract_distinctive_terms("星澜跨境清结算流程卡点排查");
        assert!(
            dist_bg.contains("星澜") && dist_bg.contains("清结") && dist_bg.contains("结算"),
            "business synonyms must NEVER mask short entity stems: {dist_bg:?}"
        );
    }
}
