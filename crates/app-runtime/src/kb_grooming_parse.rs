//! Subject normalization, markdown section splitting, and claim/transition extractors for KG grooming.
use crate::kb_store::parse_occurred_ms;
use memoweave_desktop::KbGraphNode;
use std::collections::BTreeSet;

#[derive(Clone)]
pub(super) struct FieldClaim {
    pub subject: String,
    pub subject_lc: String,
    pub field: &'static str,
    pub raw_value: String,
    pub norm_value: String,
    pub inline_old: Option<(String, String)>,
    pub date_label: String,
    pub ts_order: i64,
    pub source_id: String,
    pub excerpt: String,
    pub target_node_id: Option<String>,
}

#[derive(Clone)]
pub(super) struct CorpusSection {
    pub id: String,
    pub source_label: String,
    pub title: String,
    pub body: String,
    pub date_label: String,
    pub ts_order: i64,
}

pub(super) fn strip_leading_date(raw: &str) -> &str {
    let mut s = raw.trim();
    loop {
        let b = s.as_bytes();
        let next = if b.len() >= 10
            && b[0..4].iter().all(u8::is_ascii_digit)
            && matches!(b[4], b'-' | b'/' | b'.')
            && b[5..7].iter().all(u8::is_ascii_digit)
            && matches!(b[7], b'-' | b'/' | b'.')
            && b[8..10].iter().all(u8::is_ascii_digit)
        {
            Some(&s[10..])
        } else if b.len() >= 4 && b[0..4].iter().all(u8::is_ascii_digit) && s[4..].starts_with('年') {
            let mut rest = &s[4 + '年'.len_utf8()..];
            let m_dig = rest.bytes().take_while(u8::is_ascii_digit).count();
            if m_dig > 0 && rest[m_dig..].starts_with('月') {
                rest = &rest[m_dig + '月'.len_utf8()..];
                let d_dig = rest.bytes().take_while(u8::is_ascii_digit).count();
                if d_dig > 0 && (rest[d_dig..].starts_with('日') || rest[d_dig..].starts_with('号')) {
                    let ch_len = rest[d_dig..].chars().next().map_or(0, char::len_utf8);
                    rest = &rest[d_dig + ch_len..];
                }
            }
            Some(rest)
        } else {
            None
        };
        match next {
            Some(rest) => s = rest.trim_start_matches(|c: char| matches!(c, ' ' | '-' | '_' | '·' | ':' | '：' | '、')),
            None => break,
        }
    }
    s
}

pub(super) fn extract_paren_codes(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (open, close) in [('（', '）'), ('(', ')')] {
        let mut rest = raw;
        while let Some((_, after)) = rest.split_once(open) {
            let Some((inner, tail)) = after.split_once(close) else { break };
            for tok in inner.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_')) {
                if tok.len() >= 3
                    && tok.chars().any(|c| c.is_ascii_alphabetic())
                    && tok.chars().any(|c| c.is_ascii_digit())
                {
                    out.push(tok.to_owned());
                }
            }
            rest = tail;
        }
    }
    out
}

pub(super) fn normalize_subject(raw: &str) -> (String, Vec<String>) {
    let codes = extract_paren_codes(raw);
    let cleaned = raw
        .trim()
        .trim_start_matches(['#', '-', '*', '•', ' '])
        .trim_matches(|c: char| matches!(c, '《' | '》' | '「' | '」' | '"' | '\'' | ' '));
    let mut s = strip_leading_date(cleaned).to_owned();
    for (open, close) in [('（', '）'), ('(', ')')] {
        while let Some(a) = s.find(open) {
            if let Some(rel_b) = s[a..].find(close) {
                let end = a + rel_b + close.len_utf8();
                s.replace_range(a..end, "");
            } else {
                break;
            }
        }
    }
    const LEADING_PARTICLES: &[char] = &['的', '在', '与', '和', '把', '将', '对'];
    s = s.trim().trim_start_matches(LEADING_PARTICLES).trim().to_owned();
    const SUFFIXES: &[&str] = &[
        "存储选型最新决议", "存储选型初版", "架构选型最新决议", "架构选型初版",
        "预算调整决策", "变更纪要", "变更记录", "变更说明", "对接变更", "架构档案", "调整决策",
        "初版决议", "终审决议", "最新决议", "最新方案", "初版方案", "旧版方案", "新版方案",
        "存储选型", "架构选型", "模型选型", "方案评审", "第一期", "第二期", "第三期",
        "一期", "二期", "三期", "修订版", "更新版", "初版", "终版", "旧版", "新版",
        "变更", "纪要", "更新", "记录", "汇报", "会议", "文档", "决策", "决议", "评审",
        "调整", "档案", "说明", "通告", "通知",
    ];
    for _ in 0..3 {
        let mut stripped = false;
        for suf in SUFFIXES {
            if let Some(stem) = s.strip_suffix(suf) {
                let stem = stem.trim();
                if stem.chars().count() >= 2 {
                    s = stem.to_owned();
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            break;
        }
    }
    (s, codes)
}

fn is_generic_subject(s: &str) -> bool {
    let t = s.trim();
    t.chars().count() < 2
        || matches!(
            t,
            "项目" | "方案" | "变更" | "摘要" | "总结" | "背景" | "概述" | "备注" | "附录"
                | "目录" | "同名人员" | "人员" | "供应商" | "供应商对接" | "对接" | "语音"
                | "待办" | "进展" | "计划" | "会议" | "纪要" | "记录" | "档案" | "工作"
        )
        || t.starts_with("语音记录")
}

pub(super) struct SubjectIndex {
    entries: Vec<(String, String, Option<String>)>,
}

impl SubjectIndex {
    pub(super) fn build(nodes: &[KbGraphNode], sections: &[CorpusSection]) -> Self {
        let mut entries: Vec<(String, String, Option<String>)> = Vec::new();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        fn add_entry(
            entries: &mut Vec<(String, String, Option<String>)>,
            seen: &mut BTreeSet<(String, String)>,
            key: &str,
            canon: &str,
            node_id: Option<String>,
        ) {
            let kl = key.trim().to_lowercase();
            let ct = canon.trim();
            if kl.chars().count() < 2 || is_generic_subject(ct) {
                return;
            }
            if seen.insert((kl.clone(), ct.to_lowercase())) {
                entries.push((kl, ct.to_owned(), node_id));
            }
        }
        // Prioritize canonical primary entities (`project` > `topic` > `decision`, active > archived,
        // exact label > stripped suffix) so subsidiary decision nodes (`kb-decision:...`) NEVER
        // hijack a project's canonical subject target_node_id!
        let mut prioritized_nodes: Vec<&KbGraphNode> = nodes
            .iter()
            .filter(|n| matches!(n.kind.as_str(), "project" | "topic" | "decision"))
            .collect();
        prioritized_nodes.sort_by(|a, b| {
            let kind_rank = |k: &str| match k {
                "project" => 0u8,
                "topic" => 1u8,
                _ => 2u8,
            };
            kind_rank(&a.kind)
                .cmp(&kind_rank(&b.kind))
                .then(a.archived.cmp(&b.archived))
                .then(a.label.chars().count().cmp(&b.label.chars().count()))
                .then(a.id.cmp(&b.id))
        });
        for n in prioritized_nodes {
            let (norm, codes) = normalize_subject(&n.label);
            let canon = if !is_generic_subject(&norm) { norm.as_str() } else { n.label.trim() };
            add_entry(&mut entries, &mut seen, canon, canon, Some(n.id.clone()));
            if !n.label.trim().eq_ignore_ascii_case(canon) {
                add_entry(&mut entries, &mut seen, &n.label, canon, Some(n.id.clone()));
            }
            for c in codes {
                add_entry(&mut entries, &mut seen, &c, canon, Some(n.id.clone()));
            }
            for a in &n.aliases {
                add_entry(&mut entries, &mut seen, a, canon, Some(n.id.clone()));
            }
        }
        for sec in sections {
            let (norm, codes) = normalize_subject(&sec.title);
            if !is_generic_subject(&norm) {
                let target = entries
                    .iter()
                    .find(|(k, _, id)| k == &norm.to_lowercase() && id.is_some())
                    .and_then(|(_, _, id)| id.clone());
                add_entry(&mut entries, &mut seen, &norm, &norm, target.clone());
                for c in codes {
                    add_entry(&mut entries, &mut seen, &c, &norm, target.clone());
                }
            }
        }
        entries.sort_by(|a, b| {
            b.0.chars().count()
                .cmp(&a.0.chars().count())
                .then(b.2.is_some().cmp(&a.2.is_some()))
        });
        Self { entries }
    }

    pub(super) fn find_in(&self, text: &str) -> Option<(String, Option<String>)> {
        let low = text.to_lowercase();
        for (key, canon, nid) in &self.entries {
            let hit = if key.is_ascii() {
                crate::kb_index::contains_ascii_word(&low, key)
            } else {
                low.contains(key.as_str())
            };
            if hit {
                return Some((canon.clone(), nid.clone()));
            }
        }
        None
    }

    pub(super) fn resolve_subject(&self, raw: &str) -> (String, Option<String>) {
        let (norm, _) = normalize_subject(raw);
        let key = norm.to_lowercase();
        if let Some((_, canon, nid)) = self.entries.iter().find(|(k, _, _)| k == &key) {
            return (canon.clone(), nid.clone());
        }
        if let Some(hit) = self.find_in(raw) {
            return hit;
        }
        let fallback = if norm.chars().count() >= 2 { norm } else { raw.trim().to_owned() };
        (fallback, None)
    }
}

fn find_iso_date_at(s: &str, skip_deadline_ctx: bool) -> Option<String> {
    let b = s.as_bytes();
    if b.len() < 10 {
        return None;
    }
    for i in 0..=b.len() - 10 {
        let c = &b[i..i + 10];
        if c[0..4].iter().all(u8::is_ascii_digit)
            && matches!(c[4], b'-' | b'/')
            && c[5..7].iter().all(u8::is_ascii_digit)
            && matches!(c[7], b'-' | b'/')
            && c[8..10].iter().all(u8::is_ascii_digit)
        {
            if skip_deadline_ctx {
                let after = s[i + 10..].trim_start();
                let before = s[..i].trim_end();
                if after.starts_with("到期")
                    || after.starts_with("截止")
                    || after.starts_with("前完成")
                    || before.ends_with("原定")
                    || before.ends_with("延期至")
                    || before.ends_with("推迟至")
                {
                    continue;
                }
            }
            return Some(format!(
                "{}-{}-{}",
                std::str::from_utf8(&c[0..4]).ok()?,
                std::str::from_utf8(&c[5..7]).ok()?,
                std::str::from_utf8(&c[8..10]).ok()?
            ));
        }
    }
    None
}

pub(super) fn split_corpus_sections(
    source_key: &str,
    display_name: &str,
    body: &str,
    fallback_date: &str,
    fallback_ms: i64,
) -> Vec<CorpusSection> {
    let doc_date = body.lines().take(8).find_map(|l| find_iso_date_at(l, true));
    let mut raw_secs: Vec<(String, Vec<&str>)> = Vec::new();
    let mut cur_title: Option<String> = None;
    let mut cur_lines: Vec<&str> = Vec::new();
    for line in body.lines() {
        let t = line.trim();
        if t.starts_with("## ") || t.starts_with("### ") {
            if let Some(prev) = cur_title.take()
                && !cur_lines.is_empty()
            {
                raw_secs.push((prev, std::mem::take(&mut cur_lines)));
            }
            cur_title = Some(t.trim_start_matches('#').trim().to_owned());
        } else if cur_title.is_some() {
            cur_lines.push(line);
        }
    }
    if let Some(prev) = cur_title
        && !cur_lines.is_empty()
    {
        raw_secs.push((prev, cur_lines));
    }
    if raw_secs.is_empty() {
        let d = doc_date.unwrap_or_else(|| fallback_date.to_owned());
        let ts = parse_occurred_ms(&d, "12:00").unwrap_or(fallback_ms);
        return vec![CorpusSection {
            id: format!("source:{source_key}"),
            source_label: display_name.to_owned(),
            title: display_name.to_owned(),
            body: body.to_owned(),
            date_label: d,
            ts_order: ts,
        }];
    }
    raw_secs
        .into_iter()
        .enumerate()
        .map(|(idx, (heading, lines))| {
            let sec_body = lines.join("\n");
            let d = find_iso_date_at(&heading, false)
                .or_else(|| find_iso_date_at(&sec_body, true))
                .or_else(|| doc_date.clone())
                .unwrap_or_else(|| fallback_date.to_owned());
            let ts = parse_occurred_ms(&d, "12:00").unwrap_or(fallback_ms);
            CorpusSection {
                id: format!("section:{source_key}:{idx}"),
                source_label: display_name.to_owned(),
                title: heading,
                body: sec_body,
                date_label: d,
                ts_order: ts,
            }
        })
        .collect()
}

/// Operational / transactional monetary compounds that are NOT project/procurement budgets
/// and must never trigger `"预算金额"` value-conflict proposals.
const OPERATIONAL_AMOUNT_COMPOUNDS: &[&str] = &[
    "调账金额", "退费金额", "开票金额", "账单金额", "赔付金额", "减免金额", "回现费用",
    "结算金额", "交易金额", "扣款金额", "违约金", "滞纳金", "营收金额", "流水金额",
    "订单金额", "实收金额", "应收金额", "调账费用", "退费费用", "开票费用", "账单费用",
    "赔付费用", "减免费用", "结算费用", "交易费用", "扣款费用", "订单费用", "营收成本",
    "交易成本", "回现金额", "回款金额", "收款金额", "付款金额", "退款金额", "补偿金额",
    "核销金额", "冲正金额", "欠费金额", "欠费费用",
];

fn is_clause_boundary(c: char) -> bool {
    matches!(
        c,
        '，' | ',' | '；' | ';' | '。' | '！' | '!' | '？' | '?' | '\n' | '\r'
    )
}

fn has_operational_amount_context(line: &str, kw_pos: usize, kw_len: usize) -> bool {
    let prefix_chars: String = line[..kw_pos.min(line.len())]
        .chars()
        .rev()
        .take_while(|&c| !is_clause_boundary(c))
        .take(8)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    let suffix_chars: String = line[(kw_pos + kw_len).min(line.len())..]
        .chars()
        .take_while(|&c| !is_clause_boundary(c))
        .take(18)
        .collect();
    let window = format!(
        "{prefix_chars}{}{suffix_chars}",
        &line[kw_pos..(kw_pos + kw_len).min(line.len())]
    );
    OPERATIONAL_AMOUNT_COMPOUNDS
        .iter()
        .any(|c| window.contains(c))
}

fn has_leading_currency_marker(chars: &[char], num_start: usize) -> Option<&'static str> {
    let mut k = num_start;
    while k > 0 && chars[k - 1].is_whitespace() {
        k -= 1;
    }
    if k == 0 {
        return None;
    }
    if matches!(chars[k - 1], '¥' | '￥') {
        return Some("元");
    }
    if chars[k - 1] == '$' {
        return Some("$");
    }
    let pre: String = chars[k.saturating_sub(4)..k].iter().collect();
    let pre_lc = pre.to_ascii_lowercase();
    if pre_lc.ends_with("cny") || pre_lc.ends_with("rmb") {
        Some("元")
    } else if pre_lc.ends_with("usd") {
        Some("usd")
    } else {
        None
    }
}

/// Non-currency Chinese compound words beginning with `'元'` (`元旦`, `元件`, `元素`, ...)
/// so calendar holidays / technical nouns immediately following an ID/count NEVER parse as CNY.
const NON_CURRENCY_YUAN_WORDS: &[&str] = &[
    "元旦", "元件", "元素", "元年", "元月", "元宵", "元老", "元音", "元数据", "元宇宙",
];

/// Identifier/code prefixes immediately preceding digits (`预算单号 1024`, `编号：2048`, `ID: 1024`, `#1024`)
/// that identify a ticket/batch/document ID rather than a monetary budget amount.
fn has_identifier_prefix(chars: &[char], num_start: usize) -> bool {
    let mut k = num_start;
    while k > 0 && chars[k - 1].is_whitespace() {
        k -= 1;
    }
    if k == 0 {
        return false;
    }
    if matches!(chars[k - 1], '#' | '№') {
        return true;
    }
    while k > 0 && matches!(chars[k - 1], ':' | '：' | '-' | '_' | '—' | '/' | '（' | '(' | ' ') {
        k -= 1;
    }
    if k == 0 {
        return false;
    }
    let pre: String = chars[k.saturating_sub(6)..k].iter().collect();
    const ZH_ID_SUFFIXES: &[&str] = &[
        "工单号", "订单号", "流水号", "审批号", "凭证号", "合同号", "批次号", "单号", "编号",
        "工单", "批次", "序号", "案号", "代码", "代号", "编码",
    ];
    if ZH_ID_SUFFIXES.iter().any(|suf| pre.ends_with(suf)) {
        return true;
    }
    let pre_lc = pre.to_ascii_lowercase();
    for suf in ["no.", "no", "id", "code"] {
        if let Some(head) = pre_lc.strip_suffix(suf)
            && !head
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            return true;
        }
    }
    false
}

fn parse_first_budget(s: &str) -> Option<(String, String)> {
    let chars: Vec<char> = s.chars().take(36).collect();
    let mut i = 0;
    while i < chars.len() && !chars[i].is_ascii_digit() {
        i += 1;
    }
    if i >= chars.len() {
        return None;
    }
    let start = i;
    while i < chars.len() && (chars[i].is_ascii_digit() || matches!(chars[i], '.' | ',')) {
        i += 1;
    }
    let num: String = chars[start..i].iter().filter(|&&c| c != ',').collect();
    if num.is_empty() || num.starts_with('.') || num.ends_with('.') {
        return None;
    }
    let leading_currency = has_leading_currency_marker(&chars, start);
    if leading_currency.is_none() && has_identifier_prefix(&chars, start) {
        return None;
    }
    // Skip optional spaces between digits and unit (`380000 元`, `180 万元`).
    let mut unit_i = i;
    while unit_i < chars.len() && matches!(chars[unit_i], ' ' | '\t') {
        unit_i += 1;
    }
    let rest: String = chars[unit_i..].iter().take(6).collect();
    // Reject dates, percentages, non-currency `元*` compounds (`元旦`/`元件`/`元年`), and operational counts.
    if rest.starts_with('-')
        || rest.starts_with('/')
        || rest.starts_with('%')
        || rest.starts_with('％')
        || rest.starts_with('‰')
        || rest.starts_with("小时")
        || rest.starts_with("分钟")
        || NON_CURRENCY_YUAN_WORDS.iter().any(|w| rest.starts_with(w))
        || matches!(
            rest.chars().next(),
            Some(
                '年' | '月' | '日' | '号' | '人' | '次' | '天' | '个' | '条' | '份' | '单'
                    | '笔' | '家' | '台' | '小' | '倍' | '折' | '点' | '名' | '例' | '位'
                    | '套' | '项' | '级' | '档' | '秒'
            )
        )
    {
        return None;
    }
    // Canonicalize trailing fractional zeros (`180.0` -> `180`) so equivalent budgets never false-conflict.
    let clean_num = if num.contains('.') {
        num.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        num
    };
    let rest_lc = rest.to_ascii_lowercase();
    let ascii_boundary = |n: usize| -> bool {
        !rest_lc
            .chars()
            .nth(n)
            .is_some_and(|c| c.is_ascii_alphanumeric())
    };
    let (unit, norm) = if rest.starts_with("百万元") {
        let scaled = clean_num
            .parse::<f64>()
            .ok()
            .map(|v| format!("{}万", (v * 100.0).round() as i64))
            .unwrap_or_else(|| format!("{clean_num}百万"));
        ("百万元", scaled)
    } else if rest.starts_with("百万") {
        let scaled = clean_num
            .parse::<f64>()
            .ok()
            .map(|v| format!("{}万", (v * 100.0).round() as i64))
            .unwrap_or_else(|| format!("{clean_num}百万"));
        ("百万", scaled)
    } else if rest.starts_with("万元") {
        ("万元", format!("{clean_num}万"))
    } else if rest.starts_with('万') {
        ("万", format!("{clean_num}万"))
    } else if rest.starts_with("亿元") {
        ("亿元", format!("{clean_num}亿"))
    } else if rest.starts_with('亿') {
        ("亿", format!("{clean_num}亿"))
    } else if rest.starts_with("千元") {
        ("千元", format!("{clean_num}千"))
    } else if rest.starts_with('元') {
        ("元", clean_num.clone())
    } else if (rest_lc.starts_with("cny") || rest_lc.starts_with("rmb")) && ascii_boundary(3) {
        ("元", clean_num.clone())
    } else if rest_lc.starts_with("usd") && ascii_boundary(3) {
        ("USD", format!("{clean_num}usd"))
    } else if rest_lc.starts_with('k') && ascii_boundary(1) {
        ("k", format!("{clean_num}k"))
    } else if rest_lc.starts_with('m') && ascii_boundary(1) {
        ("m", format!("{clean_num}m"))
    } else if let Some(lead_unit) = leading_currency {
        (lead_unit, format!("{clean_num}{lead_unit}"))
    } else {
        // Mandatory currency/magnitude unit: never capture bare unitless counts/IDs/KPIs as budget!
        return None;
    };
    let raw = format!("{clean_num}{unit}");
    Some((raw, norm.to_ascii_lowercase()))
}

fn extract_budget_claim(tail: &str) -> Option<((String, String), Option<(String, String)>)> {
    let clause = tail
        .split(['（', '(', '。', '；', ';', '，', ',', '\n', '\r'])
        .next()
        .unwrap_or(tail);
    const CUES: &[&str] = &[
        "上调至", "下调至", "调整至", "调整为", "变更为", "变更至", "增至", "增加至",
        "降至", "减少至", "提高至", "提升至", "缩减至", "改为", "更新为", "控制在", "至",
    ];
    for &cue in CUES {
        if let Some(pos) = clause.rfind(cue) {
            let after = &clause[pos + cue.len()..];
            if let Some(new_val) = parse_first_budget(after) {
                let before = &clause[..pos];
                let old_val = parse_first_budget(before).filter(|o| o.1 != new_val.1);
                return Some((new_val, old_val));
            }
        }
    }
    parse_first_budget(clause).map(|v| (v, None))
}

fn parse_person_name_at(tail: &str) -> Option<(String, String)> {
    let mut trimmed = tail.trim_start_matches(|c: char| matches!(c, ':' | '：' | '为' | '是' | '由' | ' '));
    for pref in ["变更为", "调整为", "更换为", "替换为", "改为", "暂由", "改由", "交由", "由"] {
        if let Some(rest) = trimmed.strip_prefix(pref) {
            trimmed = rest.trim_start();
            break;
        }
    }
    const STOP_TWO: &[&str] = &[
        "已于", "休假", "离职", "代为", "负责", "担任", "接手", "处理", "确认", "跟进",
        "周一", "周二", "周三", "周四", "周五", "周六", "周日", "本周", "下周", "暂由",
        "改由", "改为", "交由", "审批", "评审", "开发", "主导", "牵头",
    ];
    let chars: Vec<char> = trimmed.chars().take(28).collect();
    let starts_ascii = chars.first().is_some_and(|c| c.is_ascii_alphabetic());
    let mut tok = String::new();
    let mut ascii_spaces = 0usize;
    for i in 0..chars.len() {
        let ch = chars[i];
        if matches!(ch, '，' | ',' | '。' | ';' | '；' | '、' | '\n' | '\r' | '（' | '(' | '负' | '担' | '接') {
            break;
        }
        if ch == ' ' {
            // Preserve two-word English person names (`Alice Lin`, `David Chen`) while breaking on Chinese prose.
            let next_ascii = chars.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic());
            if starts_ascii && ascii_spaces == 0 && next_ascii && tok.len() >= 2 {
                ascii_spaces += 1;
                tok.push(' ');
                continue;
            }
            break;
        }
        if starts_ascii && !ch.is_ascii_alphabetic() {
            break;
        }
        if !starts_ascii && tok.chars().count() >= 2 && i + 1 < chars.len() {
            let pair: String = [chars[i], chars[i + 1]].iter().collect();
            if STOP_TWO.contains(&pair.as_str()) {
                break;
            }
        }
        tok.push(ch);
    }
    let clean = tok.trim();
    let len = clean.chars().count();
    let valid_len = if starts_ascii {
        (2..=24).contains(&len)
    } else {
        (2..=5).contains(&len)
    };
    if valid_len
        && !matches!(clean, "待定" | "未知" | "暂无" | "确认" | "项目" | "方案" | "负责人" | "对接人")
    {
        Some((clean.to_owned(), clean.to_lowercase()))
    } else {
        None
    }
}

fn extract_owner_claim(tail: &str) -> Option<((String, String), Option<(String, String)>)> {
    let sent = tail.split(['。', ';', '；', '\n', '\r']).next().unwrap_or(tail);
    let sent: String = sent.chars().take(80).collect();
    let first = parse_person_name_at(&sent);
    const HANDOVER: &[&str] = &[
        "暂由", "改由", "改为由", "交由", "变更为", "调整为", "替换为", "更换为", "改为", "转交", "移交",
    ];
    for &cue in HANDOVER {
        if let Some(pos) = sent.find(cue) {
            let after = &sent[pos + cue.len()..];
            if let Some(new_p) = parse_person_name_at(after) {
                let old_p = first.clone().filter(|o| o.1 != new_p.1);
                return Some((new_p, old_p));
            }
        }
    }
    first.map(|v| (v, None))
}

pub(super) fn parse_any_date(s: &str) -> Option<(String, String)> {
    if let Some(d) = find_iso_date_at(s, false) {
        return Some((d.clone(), d));
    }
    for (m_pos, _) in s.match_indices('月') {
        let m: String = s[..m_pos]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let after = &s[m_pos + '月'.len_utf8()..];
        let d: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !m.is_empty()
            && !d.is_empty()
            && d.len() <= 2
            && after[d.len()..].starts_with(['日', '号'])
            && m.parse::<u32>().is_ok_and(|mv| (1..=12).contains(&mv))
            && d.parse::<u32>().is_ok_and(|dv| (1..=31).contains(&dv))
        {
            let raw = format!("{m}月{d}日");
            return Some((raw.clone(), raw));
        }
    }
    None
}

fn extract_deadline_claim(sent: &str, kw_pos: usize, kw_len: usize) -> Option<((String, String), Option<(String, String)>)> {
    const CUES: &[&str] = &["延期至", "推迟至", "顺延至", "提前至", "调整至", "变更为", "改为", "更新为"];
    for &cue in CUES {
        if let Some(pos) = sent.find(cue) {
            let after = &sent[pos + cue.len()..];
            if let Some(new_d) = parse_any_date(after) {
                let old_d = parse_any_date(&sent[..pos]).filter(|o| o.1 != new_d.1);
                return Some((new_d, old_d));
            }
        }
    }
    let after = &sent[(kw_pos + kw_len).min(sent.len())..];
    if let Some(d) = parse_any_date(&after.chars().take(36).collect::<String>()) {
        return Some((d, None));
    }
    let before = &sent[..kw_pos.min(sent.len())];
    let tail_before: String = before.chars().rev().take(24).collect::<String>().chars().rev().collect();
    parse_any_date(&tail_before).map(|d| (d, None))
}

fn extract_status_val(tail: &str) -> Option<(String, String)> {
    let head: String = tail.chars().take(24).collect();
    for &(pat, canon) in &[
        ("已取消", "已取消"), ("已中止", "已取消"), ("已暂停", "已暂停"), ("暂缓", "已暂停"),
        ("已完成", "已完成"), ("已结项", "已完成"), ("已延期", "已延期"), ("延期", "已延期"),
        ("进行中", "进行中"), ("推进中", "进行中"), ("待审批", "待审批"),
    ] {
        if head.contains(pat) {
            return Some((pat.into(), canon.into()));
        }
    }
    None
}

fn extract_inline_prefix_subject(prefix: &str) -> Option<String> {
    const LEADING_PARTICLES: &[char] = &['的', '在', '与', '和', '把', '将', '对'];
    let mut seg = prefix
        .rsplit(['，', ',', '。', '；', ';', '：', ':', '、', ' ', '\t'])
        .next()
        .unwrap_or("")
        .trim_start_matches(['-', '*', '•', ' '])
        .trim()
        .trim_start_matches(LEADING_PARTICLES)
        .trim();
    for tail_mod in ["初始", "初期", "当前", "最新", "原定", "整体", "最终"] {
        if let Some(stem) = seg.strip_suffix(tail_mod)
            && stem.chars().count() >= 2
        {
            seg = stem;
            break;
        }
    }
    let chars: Vec<char> = seg.chars().collect();
    if !(2..=6).contains(&chars.len()) || !chars.iter().all(|&c| crate::kb_index::is_han(c)) {
        return None;
    }
    const STOP: &[&str] = &[
        "初期", "初始", "最终", "当前", "最新", "原定", "整体", "年度", "季度", "月度",
        "项目", "方案", "计划", "系统", "平台", "模块", "服务", "合同", "供应商", "客户",
        "上线", "交付", "开发", "审计", "技术", "财务", "研发", "安全", "核心", "依赖",
        "新增", "相关", "对应", "预计", "目标", "总计", "合计", "主要", "重要", "外部",
        "内部", "本地", "本轮", "本次", "本期", "一期", "二期", "三期", "全部", "总体",
    ];
    if STOP.contains(&seg) || seg.ends_with('的') || seg.starts_with('由') || seg.starts_with('把') {
        return None;
    }
    Some(seg.to_owned())
}

fn find_line_vendor_subject(line: &str) -> Option<String> {
    for marker in ["对接人", "供应商", "联络人"] {
        if let Some(pos) = line.find(marker)
            && let Some(subj) = extract_inline_prefix_subject(&line[..pos])
        {
            return Some(subj);
        }
    }
    None
}

pub(super) fn extract_claims_from_text(
    text: &str,
    default_subject: &str,
    default_target_id: Option<&str>,
    date_label: &str,
    ts_order: i64,
    source_id: &str,
    subjects: &SubjectIndex,
    out: &mut Vec<FieldClaim>,
) {
    let specs: [(&'static str, &[&str]); 5] = [
        // Strict explicit budget/quotation cues ONLY: never match bare "金额"/"费用"/"成本"
        // which cause massive false positives on operational billing/refund/invoice figures!
        ("budget", &["预算", "经费", "报价", "核定费用", "项目费用", "预算成本", "采购成本", "budget"]),
        ("owner", &["对接人", "负责人", "牵头人", "主责人", "联络人", "owner"]),
        ("deadline", &["延期至", "推迟至", "顺延至", "上线评审", "上线日期", "交付时间", "交付日期", "截止", "到期", "有效期"]),
        ("status", &["状态", "当前进展"]),
        (
            "decision_choice",
            &[
                "调整为改用", "调整为采用", "改为采用", "改为使用", "改用", "切换为", "选型为",
                "方案定为", "核心存储：", "核心存储:", "数据库：", "数据库:", "消息队列：",
                "消息队列:", "技术选型：", "技术选型:", "采用", "改为",
            ],
        ),
    ];
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_lc = line.to_lowercase();
        let excerpt: String = line.chars().take(180).collect();
        for (field, keys) in specs {
            for &kw in keys {
                let Some(pos) = line_lc.find(kw) else { continue };
                if !line.is_char_boundary(pos) {
                    continue;
                }
                let start = (pos + kw.len()).min(line.len());
                if !line.is_char_boundary(start) {
                    continue;
                }
                let tail = &line[start..];
                let parsed = match field {
                    "budget" => {
                        if has_operational_amount_context(line, pos, kw.len()) {
                            None
                        } else {
                            extract_budget_claim(tail)
                        }
                    }
                    "owner" => extract_owner_claim(tail),
                    "deadline" => extract_deadline_claim(line, pos, kw.len()),
                    "status" => extract_status_val(tail).map(|v| (v, None)),
                    "decision_choice" => {
                        // Avoid duplicating budget/owner/deadline transitions into decision_choice
                        if ["预算", "经费", "报价", "负责人", "对接人", "延期至", "截止", "202"]
                            .iter()
                            .any(|k| line.contains(k))
                            && !line.contains("方案")
                            && !line.contains("选型")
                            && !line.contains("架构")
                            && !line.contains("数据库")
                        {
                            None
                        } else {
                            crate::kb_context::intel::extract_decision_choice_claim(line)
                        }
                    }
                    _ => None,
                };
                let Some(((raw_value, norm_value), inline_old)) = parsed else {
                    continue;
                };
                let (subj, target_id) = if let Some(pref) = extract_inline_prefix_subject(&line[..pos]) {
                    let (canon, nid) = subjects.resolve_subject(&pref);
                    (canon, nid)
                } else if field == "deadline" && kw == "到期"
                    && let Some(vendor) = find_line_vendor_subject(line)
                {
                    let (canon, nid) = subjects.resolve_subject(&vendor);
                    (canon, nid)
                } else if let Some((canon, nid)) = subjects.find_in(line) {
                    (canon, nid)
                } else {
                    (default_subject.to_owned(), default_target_id.map(str::to_owned))
                };
                const LEADING_PARTICLES: &[char] = &['的', '在', '与', '和', '把', '将', '对'];
                let subj_clean = subj.trim().trim_start_matches(LEADING_PARTICLES).trim();
                if subj_clean.chars().count() < 2 || is_generic_subject(subj_clean) {
                    break;
                }
                out.push(FieldClaim {
                    subject: subj_clean.to_owned(),
                    subject_lc: subj_clean.to_lowercase(),
                    field,
                    raw_value,
                    norm_value,
                    inline_old,
                    date_label: date_label.to_owned(),
                    ts_order,
                    source_id: source_id.to_owned(),
                    excerpt: excerpt.clone(),
                    target_node_id: target_id,
                });
                break;
            }
        }
    }
}
