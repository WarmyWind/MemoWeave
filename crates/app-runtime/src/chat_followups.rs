//! Zero-extra-call LLM-native contextual follow-up extraction and UTF-8-safe streaming filter.
//!
//! Prompts instruct External Agent Chat and Built-in Pi Chat to append an optional hidden footer:
//! `<!-- memoweave-followups: ["具体追问1", "具体追问2", "具体追问3"] -->`
//!
//! `FollowupStreamFilter` holds back any trailing prefix of the opening marker during live token
//! streaming so raw HTML comments never flash in the UI bubble, while `extract_and_strip_followups`
//! cleanly strips all markers (including truncated unclosed ones) and validates 0..=3 concise
//! follow-ups anchored to the current turn.

use std::collections::BTreeSet;

pub(crate) const FOLLOWUPS_PROMPT_INSTRUCTION: &str = "\n若本轮回答包含实质内容（非简单寒暄、纯确认或无法回答），请在全部正文结束后的最后另起一行追加一个隐藏 HTML 注释，给出 2～3 条严格紧扣本轮实际提问与回答内容的后续深挖追问（自然简短中文，每条 6～36 字，禁止套用泛化模板或虚构未提及的文件名/待办）：\n<!-- memoweave-followups: [\"具体追问1\", \"具体追问2\", \"具体追问3\"] -->\n若无需追问则省略该注释，切勿在正文中提及此格式。";

const MAX_FOLLOWUPS: usize = 3;
const MIN_FOLLOWUP_CHARS: usize = 4;
const MAX_FOLLOWUP_CHARS: usize = 48;
const MAX_HELD_COMMENT_BYTES: usize = 4096;
const MARKER_KEYWORD: &[u8] = b"memoweave-followups";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagPrefixMatch {
    /// Starts with `<!--` + optional ASCII spaces + `memoweave-followups` + optional spaces + `:`.
    /// Payload begins at `payload_offset` (guaranteed ASCII char boundary).
    Full { payload_offset: usize },
    /// Could still become a full marker when more bytes arrive.
    PossiblePrefix,
    /// Definitely not our followups marker.
    Mismatch,
}

fn classify_marker_at_start(slice: &str) -> TagPrefixMatch {
    let bytes = slice.as_bytes();
    let open = b"<!--";
    let cmp_open = bytes.len().min(open.len());
    if &bytes[..cmp_open] != &open[..cmp_open] {
        return TagPrefixMatch::Mismatch;
    }
    if bytes.len() < open.len() {
        return TagPrefixMatch::PossiblePrefix;
    }
    let mut i = open.len();
    // Allow up to 8 ASCII whitespace bytes between `<!--` and `memoweave-followups`.
    let ws_limit = (i + 8).min(bytes.len());
    while i < ws_limit && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    if i == bytes.len() {
        return TagPrefixMatch::PossiblePrefix;
    }
    // Match `memoweave-followups` ASCII case-insensitively.
    let kw_rem = bytes.len() - i;
    let kw_cmp = kw_rem.min(MARKER_KEYWORD.len());
    for k in 0..kw_cmp {
        if bytes[i + k].to_ascii_lowercase() != MARKER_KEYWORD[k] {
            return TagPrefixMatch::Mismatch;
        }
    }
    if kw_rem < MARKER_KEYWORD.len() {
        return TagPrefixMatch::PossiblePrefix;
    }
    i += MARKER_KEYWORD.len();
    let ws2_limit = (i + 8).min(bytes.len());
    while i < ws2_limit && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    if i == bytes.len() {
        return TagPrefixMatch::PossiblePrefix;
    }
    if bytes[i] == b':' {
        TagPrefixMatch::Full {
            payload_offset: i + 1,
        }
    } else {
        TagPrefixMatch::Mismatch
    }
}

/// Stateful UTF-8-safe streaming filter that withholds potential `<!-- memoweave-followups:...`
/// prefixes and swallows complete (or truncated) follow-up comment blocks before emitting deltas.
#[derive(Debug, Default)]
pub(crate) struct FollowupStreamFilter {
    pending: String,
    in_followup_block: bool,
}

impl FollowupStreamFilter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Feeds the next streaming text delta and returns only the safe visible portion ready to
    /// emit to the frontend.
    pub(crate) fn push(&mut self, delta: &str) -> String {
        if delta.is_empty() {
            return String::new();
        }
        self.pending.push_str(delta);
        let mut out = String::new();

        loop {
            if self.in_followup_block {
                if let Some(end_idx) = self.pending.find("-->") {
                    self.pending.drain(..end_idx + 3);
                    self.in_followup_block = false;
                    continue;
                }
                if self.pending.len() > MAX_HELD_COMMENT_BYTES {
                    // Keep only the last 2 bytes (`--`) so a future `-->` can still close it
                    // without unbounded buffer growth.
                    let mut keep_from = self.pending.len().saturating_sub(2);
                    while keep_from < self.pending.len() && !self.pending.is_char_boundary(keep_from)
                    {
                        keep_from += 1;
                    }
                    self.pending.drain(..keep_from);
                }
                break;
            }

            let Some(lt_pos) = self.pending.find('<') else {
                out.push_str(&self.pending);
                self.pending.clear();
                break;
            };
            if lt_pos > 0 {
                out.push_str(&self.pending[..lt_pos]);
                self.pending.drain(..lt_pos);
            }

            match classify_marker_at_start(&self.pending) {
                TagPrefixMatch::Full { .. } => {
                    self.in_followup_block = true;
                }
                TagPrefixMatch::PossiblePrefix => {
                    break;
                }
                TagPrefixMatch::Mismatch => {
                    // `'<'` is 1 ASCII byte; flush it and keep scanning the rest of `pending`.
                    out.push('<');
                    self.pending.drain(..1);
                }
            }
        }
        out
    }

    /// Flushes any non-marker trailing bytes at end-of-stream. Discards unclosed
    /// `<!-- memoweave-followups:` fragments so raw comment markup never flashes.
    pub(crate) fn finish(&mut self) -> String {
        if self.in_followup_block {
            self.pending.clear();
            self.in_followup_block = false;
            return String::new();
        }
        let leftover = std::mem::take(&mut self.pending);
        if leftover.starts_with("<!--")
            && matches!(
                classify_marker_at_start(&leftover),
                TagPrefixMatch::Full { .. } | TagPrefixMatch::PossiblePrefix
            )
            && leftover.len() >= 5
        {
            return String::new();
        }
        leftover
    }
}

fn looks_like_uuid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 36 {
        return false;
    }
    for win in bytes.windows(36) {
        if win[8] == b'-'
            && win[13] == b'-'
            && win[18] == b'-'
            && win[23] == b'-'
            && win
                .iter()
                .enumerate()
                .all(|(i, b)| matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit())
        {
            return true;
        }
    }
    false
}

fn strip_leading_list_prefix(s: &str) -> &str {
    let trimmed = s.trim();
    for prefix in ["- ", "• ", "* ", "· "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    // Strip leading `1. ` / `1、` / `1) `
    let mut chars = trimmed.char_indices();
    if let Some((_, first)) = chars.next()
        && first.is_ascii_digit()
        && let Some((sep_idx, sep)) = chars.next()
        && matches!(sep, '.' | '、' | ')' | '）')
    {
        return trimmed[sep_idx + sep.len_utf8()..].trim();
    }
    trimmed
}

fn is_placeholder_followup(s: &str) -> bool {
    matches!(
        s,
        "具体追问1" | "具体追问2" | "具体追问3" | "追问1" | "追问2" | "追问3"
    )
}

pub(crate) fn sanitize_followups<I, S>(raw_items: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::with_capacity(MAX_FOLLOWUPS);
    let mut seen = BTreeSet::new();
    for item in raw_items {
        let mut clean = strip_leading_list_prefix(item.as_ref())
            .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '“' | '”'))
            .trim()
            .to_owned();
        if clean.is_empty()
            || clean.chars().any(char::is_control)
            || clean.contains("<!--")
            || clean.contains("-->")
            || clean.contains('{')
            || clean.contains('}')
            || clean.contains(":\\")
            || clean.contains("\\\\")
            || looks_like_uuid(&clean)
            || is_placeholder_followup(&clean)
        {
            continue;
        }
        let char_len = clean.chars().count();
        if !(MIN_FOLLOWUP_CHARS..=MAX_FOLLOWUP_CHARS).contains(&char_len) {
            continue;
        }
        // Reject punctuation/whitespace-only strings.
        if !clean
            .chars()
            .any(|c| c.is_alphanumeric() || ('\u{4E00}'..='\u{9FFF}').contains(&c))
        {
            continue;
        }
        let dedup_key = clean.to_ascii_lowercase();
        if seen.insert(dedup_key) {
            clean.shrink_to_fit();
            out.push(clean);
            if out.len() >= MAX_FOLLOWUPS {
                break;
            }
        }
    }
    out
}

fn parse_followup_payload(payload: &str) -> Vec<String> {
    let trimmed = payload.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(items) = serde_json::from_str::<Vec<String>>(trimmed) {
        return sanitize_followups(items);
    }
    // Tolerate a JSON array embedded with minor trailing prose inside the comment.
    if let (Some(start), Some(end)) = (trimmed.find('['), trimmed.rfind(']'))
        && start < end
        && let Ok(items) = serde_json::from_str::<Vec<String>>(&trimmed[start..=end])
    {
        return sanitize_followups(items);
    }
    Vec::new()
}

/// Strips every `<!-- memoweave-followups: [...] -->` comment (including any unclosed trailing
/// marker) from `raw` and returns `(clean_visible_text, validated_followups)`.
pub(crate) fn extract_and_strip_followups(raw: &str) -> (String, Vec<String>) {
    if !raw.contains('<') {
        return (raw.to_owned(), Vec::new());
    }
    let mut visible = String::with_capacity(raw.len());
    let mut collected = Vec::new();
    let mut cursor = 0usize;

    while cursor < raw.len() {
        let rest = &raw[cursor..];
        let Some(rel_lt) = rest.find('<') else {
            visible.push_str(rest);
            break;
        };
        let lt_idx = cursor + rel_lt;
        visible.push_str(&raw[cursor..lt_idx]);

        let candidate = &raw[lt_idx..];
        match classify_marker_at_start(candidate) {
            TagPrefixMatch::Full { payload_offset } => {
                let after_colon = &candidate[payload_offset..];
                if let Some(rel_end) = after_colon.find("-->") {
                    let payload = &after_colon[..rel_end];
                    let parsed = parse_followup_payload(payload);
                    if !parsed.is_empty() {
                        collected.extend(parsed);
                    }
                    cursor = lt_idx + payload_offset + rel_end + 3;
                } else {
                    // Unclosed trailing follow-up comment (e.g. max-tokens cutoff): strip cleanly.
                    break;
                }
            }
            TagPrefixMatch::PossiblePrefix
                if candidate.starts_with("<!--") && candidate.len() >= 5 =>
            {
                // Truncated opening marker right at EOF: strip cleanly.
                break;
            }
            _ => {
                visible.push('<');
                cursor = lt_idx + 1;
            }
        }
    }

    let cleaned = if visible.len() != raw.len() {
        visible.trim_end().to_owned()
    } else {
        visible
    };
    (cleaned, sanitize_followups(collected))
}

/// Strips hidden follow-up comments from every `Paragraph` block in a `ReportAst` and returns
/// any extracted contextual follow-ups.
pub(crate) fn strip_followups_from_report_ast(
    ast: &mut memoweave_reporting::ReportAst,
) -> Vec<String> {
    let mut all = Vec::new();
    for block in &mut ast.blocks {
        if let memoweave_reporting::ReportBlock::Paragraph { text, .. } = block {
            let (cleaned, items) = extract_and_strip_followups(text);
            if !items.is_empty() || cleaned.len() != text.len() {
                *text = cleaned;
                all.extend(items);
            }
        }
    }
    sanitize_followups(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_and_strip_parses_contextual_chinese_followups_and_hides_footer() {
        let raw = "极星网关本周已完成灰度放量，目前剩余 2 项回滚演练待确认。\n\n<!-- memoweave-followups: [\"具体哪 2 项回滚演练尚未确认？\", \"极星网关灰度放量期间的延迟指标如何？\", \"下周全量上线前还需要谁审批？\"] -->\n";
        let (clean, followups) = extract_and_strip_followups(raw);
        assert_eq!(
            clean,
            "极星网关本周已完成灰度放量，目前剩余 2 项回滚演练待确认。"
        );
        assert_eq!(
            followups,
            vec![
                "具体哪 2 项回滚演练尚未确认？",
                "极星网关灰度放量期间的延迟指标如何？",
                "下周全量上线前还需要谁审批？",
            ]
        );
    }

    #[test]
    fn extract_strips_unclosed_truncated_comment_and_rejects_bad_items() {
        let truncated = "结论已整理完成。\n<!-- memoweave-followups: [\"下一步";
        let (clean, followups) = extract_and_strip_followups(truncated);
        assert_eq!(clean, "结论已整理完成。");
        assert!(followups.is_empty());

        let dirty = "正常回复正文。\n<!-- MEMOWEAVE-FOLLOWUPS: [\"1. 具体追问1\", \"短\", \"包含路径 C:\\\\Users\\\\a\", \"550e8400-e29b-41d4-a716-446655440000\", \"1. 核对风行总线最新负责人\", \"核对风行总线最新负责人\", \"确认回滚演练截止时间\", \"第三条有效追问项\", \"第四条应被截断\"] -->";
        let (clean2, items) = extract_and_strip_followups(dirty);
        assert_eq!(clean2, "正常回复正文。");
        assert_eq!(
            items,
            vec![
                "核对风行总线最新负责人",
                "确认回滚演练截止时间",
                "第三条有效追问项",
            ]
        );
    }

    #[test]
    fn stream_filter_withholds_split_marker_across_1_byte_and_cjk_chunks() {
        let full = "这是一段包含中文和 <100ms 与 <!-- 普通注释 --> 的正文。\n<!-- memoweave-followups: [\"核对延迟分位指标\", \"检查上线风险清单\"] -->";
        // Stream 1 char at a time (worst-case fragmentation!)
        let mut filter = FollowupStreamFilter::new();
        let mut streamed = String::new();
        for ch in full.chars() {
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf);
            let emitted = filter.push(s);
            assert!(
                !emitted.contains("memoweave-followups"),
                "must never leak marker during streaming: {emitted}"
            );
            streamed.push_str(&emitted);
        }
        streamed.push_str(&filter.finish());
        assert_eq!(
            streamed.trim_end(),
            "这是一段包含中文和 <100ms 与 <!-- 普通注释 --> 的正文。"
        );
        assert!(!streamed.contains("memoweave-followups"));

        // Truncated opening tag right at EOF never flashes either
        let mut f2 = FollowupStreamFilter::new();
        let mut out2 = String::new();
        out2.push_str(&f2.push("完整正文。"));
        out2.push_str(&f2.push("<!-- memoweave-fol"));
        out2.push_str(&f2.finish());
        assert_eq!(out2, "完整正文。");
    }
}
