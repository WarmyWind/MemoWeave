//! Track 7B: Safe, quota-capped LLM-assisted deep semantic grooming (`deep: true` only).
use super::{DraftProposal, fp};
use crate::kb_store::StoredTimelineEntry;
use memoweave_desktop::KbGraphNode;
use serde_json::{Map, Value, json};

const MAX_DIGEST_ITEMS: usize = 35;
const MAX_DIGEST_CHARS: usize = 10_000;
const MAX_DEEP_PROPOSALS: usize = 12;

pub(super) type DeepGroomInvoker<'a> = dyn Fn(&str) -> Result<String, String> + 'a;

/// Builds a hard-capped digest (<= 35 items, <= 10,000 chars) + strict Chinese JSON prompt
/// asking the model to find implicit cross-doc contradictions, subtle entity duplicates, and
/// superseded plans NOT caught by deterministic rules.
pub(super) fn build_deep_groom_prompt(
    nodes: &[KbGraphNode],
    timeline: &[StoredTimelineEntry],
) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut count = 0usize;
    let mut chars_used = 0usize;
    let body_budget = MAX_DIGEST_CHARS.saturating_sub(1_200);
    for n in nodes.iter().filter(|n| !n.archived) {
        if count >= MAX_DIGEST_ITEMS {
            break;
        }
        let aliases = if n.aliases.is_empty() {
            String::new()
        } else {
            format!(" 别名:[{}]", n.aliases.join(","))
        };
        let role = n
            .role
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|r| format!(" 角色:{r}"))
            .unwrap_or_default();
        let ident = n
            .identity
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|i| format!(" 身份:{i}"))
            .unwrap_or_default();
        let sum: String = n.summary.trim().chars().take(180).collect();
        let line = format!(
            "- [节点 id={} kind={}] {}{}{}{} | {}",
            n.id, n.kind, n.label, aliases, role, ident, sum
        );
        let len = line.chars().count() + 1;
        if chars_used + len > body_budget {
            break;
        }
        chars_used += len;
        count += 1;
        lines.push(line);
    }
    for e in timeline.iter().filter(|e| !e.deleted && e.entry_type != "tombstone") {
        if count >= MAX_DIGEST_ITEMS {
            break;
        }
        let body: String = e.body.trim().chars().take(180).collect();
        let line = format!(
            "- [记录 id={} type={} date={}] {} | {}",
            e.id, e.entry_type, e.occurred_date, e.title, body
        );
        let len = line.chars().count() + 1;
        if chars_used + len > body_budget {
            break;
        }
        chars_used += len;
        count += 1;
        lines.push(line);
    }
    if lines.is_empty() {
        return None;
    }
    let prompt = format!(
        "你是织记（MemoWeave）知识库只读治理审查助手。禁止调用任何工具，禁止直接修改数据。\n\
         请仅针对下方知识库摘要中**隐含的跨文档语义矛盾、隐蔽实体重复/歧义、已被新方案实质替代但措辞不同的过时决策**给出待人工确认的治理建议。\n\
         忽略已有明确区分身份的同名人物，忽略无根据的猜测。\n\
         必须严格只输出一个 JSON 对象，不得包含额外解释：\n\
         {{\"proposals\": [{{\"kind\": \"value_conflict\"|\"entity_duplicate\"|\"outdated_decision\", \"title\": \"简短标题(<=80字)\", \"summary\": \"具体依据与差异说明(<=300字)\", \"payload\": {{...}}}}]}}\n\
         若无新发现，请输出 {{\"proposals\": []}}。\n\n\
         【知识库摘要（共 {count} 条）】\n{}",
        lines.join("\n")
    );
    Some(prompt.chars().take(MAX_DIGEST_CHARS).collect())
}

pub(crate) fn extract_json_object(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed)
        && v.is_object()
    {
        return Some(v);
    }
    if let Some(fence_start) = trimmed.find("```") {
        let rest = &trimmed[fence_start + 3..];
        let body = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        if let Some(fence_end) = body.find("```")
            && let Ok(v) = serde_json::from_str::<Value>(body[..fence_end].trim())
            && v.is_object()
        {
            return Some(v);
        }
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&trimmed[start..=end])
        .ok()
        .filter(Value::is_object)
}

fn canonical_payload_seed(kind: &str, title: &str, payload: &Map<String, Value>) -> String {
    let norm_title: String = title
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let key_part = match kind {
        "entity_duplicate" => {
            let keep = payload.get("keep_id").and_then(Value::as_str).unwrap_or("");
            let mut merges: Vec<&str> = payload
                .get("merge_ids")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            merges.sort();
            format!("keep={keep}|merge={}", merges.join(","))
        }
        "outdated_decision" => {
            let older = payload.get("older_id").and_then(Value::as_str).unwrap_or("");
            let newer = payload.get("newer_id").and_then(Value::as_str).unwrap_or("");
            format!("older={older}|newer={newer}")
        }
        _ => {
            let target = payload
                .get("target_node_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let old_v = payload.get("old_value").and_then(Value::as_str).unwrap_or("");
            let new_v = payload.get("new_value").and_then(Value::as_str).unwrap_or("");
            format!("target={target}|old={old_v}|new={new_v}")
        }
    };
    format!("deep:v1:{kind}:{norm_title}:{key_part}")
}

/// Strictly validates LLM JSON output into deduplicated `DraftProposal`s. Never mutates KB.
pub(super) fn parse_deep_groom_proposals(raw: &str) -> Result<Vec<DraftProposal>, String> {
    let val = extract_json_object(raw).ok_or_else(|| "模型未返回有效 JSON 对象".to_owned())?;
    let arr = val
        .get("proposals")
        .and_then(Value::as_array)
        .ok_or_else(|| "模型 JSON 缺少 proposals 数组".to_owned())?;
    let mut out = Vec::new();
    let mut seen_fp = std::collections::BTreeSet::new();
    for item in arr.iter().take(MAX_DEEP_PROPOSALS) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let kind: &'static str = match obj.get("kind").and_then(Value::as_str).unwrap_or("").trim() {
            "value_conflict" => "value_conflict",
            "entity_duplicate" => "entity_duplicate",
            "outdated_decision" => "outdated_decision",
            _ => continue,
        };
        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let summary = obj
            .get("summary")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if title.is_empty() || summary.is_empty() {
            continue;
        }
        let clean_title: String = title.chars().take(160).collect();
        let clean_summary: String = summary.chars().take(600).collect();
        let mut payload_map = obj
            .get("payload")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        payload_map.insert("source".into(), json!("deep_model"));
        let seed = canonical_payload_seed(kind, &clean_title, &payload_map);
        let fingerprint = fp(&seed);
        if !seen_fp.insert(fingerprint.clone()) {
            continue;
        }
        out.push(DraftProposal {
            kind,
            title: clean_title,
            summary: clean_summary,
            payload: Value::Object(payload_map),
            fingerprint,
        });
    }
    Ok(out)
}
