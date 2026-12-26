//! Domain-agnostic open-schema Chinese JSON prompts and strict anti-hallucination
//! grounding parsers for the 4-stage Knowledge Weaving pipeline.
//!
//! ZERO hardcoded domain templates (no budget/procurement examples or rigid 5-field schemas).

use super::{estimator::EligibleWeaveItem, sha256_hex};
use crate::{
    desktop_root::kb_grooming::extract_json_object,
    kb_index::extract_terms,
    kb_store::{StoredKbNode, StoredWeaveInsight, StoredWorkstream},
};
use memoweave_desktop::KbWorkstreamMilestone;
use memoweave_memory_graph::weaving_topology::CrossDocCandidatePack;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub(crate) struct CandidateNodeSnippet {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) summary: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct DistilledEntity {
    pub(crate) label: String,
    pub(crate) kind: String,
    pub(crate) aliases: Vec<String>,
    pub(crate) role: Option<String>,
    pub(crate) summary: String,
    pub(crate) matched_existing_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct DistilledRelation {
    pub(crate) from_ref: String,
    pub(crate) to_ref: String,
    pub(crate) relation: String,
    pub(crate) relation_label: String,
    pub(crate) note: Option<String>,
    pub(crate) evidence_quote: String,
    pub(crate) evidence_ref: Option<String>,
    pub(crate) confidence: f64,
    pub(crate) valid_from_ms: Option<i64>,
    pub(crate) valid_until_ms: Option<i64>,
    pub(crate) supersedes_edge_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct DistilledClaim {
    pub(crate) subject: String,
    pub(crate) attribute: String,
    pub(crate) value: String,
    pub(crate) valid_from: Option<String>,
    pub(crate) valid_until: Option<String>,
    pub(crate) evidence_quote: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Stage1Parsed {
    pub(crate) entities: Vec<DistilledEntity>,
    pub(crate) claims: Vec<DistilledClaim>,
    pub(crate) relations: Vec<DistilledRelation>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Stage2Parsed {
    pub(crate) relations: Vec<DistilledRelation>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedWorkstream {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) workstream_kind: String,
    pub(crate) cadence: String,
    pub(crate) health_status: String,
    pub(crate) summary_md: String,
    pub(crate) current_state: String,
    pub(crate) milestones: Vec<KbWorkstreamMilestone>,
    pub(crate) member_node_ids: Vec<String>,
    pub(crate) key_people_ids: Vec<String>,
    pub(crate) evidence_refs: Vec<String>,
    pub(crate) valid_from_ms: Option<i64>,
    pub(crate) valid_until_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedInsight {
    pub(crate) fingerprint: String,
    pub(crate) kind: String,
    pub(crate) severity: String,
    pub(crate) confidence: f64,
    pub(crate) title: String,
    pub(crate) summary: String,
    pub(crate) action_suggestion: String,
    pub(crate) workstream_ids: Vec<String>,
    pub(crate) related_node_ids: Vec<String>,
    pub(crate) evidence_refs: Vec<String>,
}

pub(crate) fn normalize_node_kind(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "project" | "workstream" => "project".into(),
        "person" | "people" => "person".into(),
        "decision" => "decision".into(),
        "task" | "todo" | "action" => "task".into(),
        "document" | "doc" | "policy" => "document".into(),
        "event" | "meeting" => "event".into(),
        "fact" | "metric" | "risk" => "fact".into(),
        "note" => "note".into(),
        _ => "topic".into(),
    }
}

pub(crate) fn normalize_semantic_relation(raw: &str, custom_label: Option<&str>) -> (&'static str, String) {
    let (canonical, default_zh) = match raw.trim().to_ascii_lowercase().as_str() {
        "depends_on" | "dependency" => ("depends_on", "依赖于"),
        "blocks" | "blocked_by" => ("blocks", "阻塞"),
        "causes" | "triggers" => ("causes", "引发"),
        "mitigates" | "resolves" => ("mitigates", "缓解"),
        "supersedes" | "replaces" => ("supersedes", "替代"),
        "contradicts" | "conflicts_with" => ("contradicts", "冲突于"),
        "governs" | "regulates" => ("governs", "规范约束"),
        "follows_up" | "followup" => ("follows_up", "跟进"),
        "feeds_into" | "produces" => ("feeds_into", "输出供给"),
        "owned_by" | "owner" => ("owned_by", "负责人为"),
        "participates_in" | "collaborates" => ("participates_in", "参与协同"),
        "part_of_workstream" | "belongs_to" => ("part_of_workstream", "归属脉络"),
        "escalates_to" => ("escalates_to", "升级至"),
        _ => ("relates_to", "关联"),
    };
    let label = custom_label
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 24)
        .map(str::to_owned)
        .unwrap_or_else(|| default_zh.to_owned());
    (canonical, label)
}

pub(crate) fn parse_iso_date_to_ms(date: Option<&str>) -> Option<i64> {
    let clean = date?.trim();
    if clean.len() < 10 {
        return None;
    }
    crate::kb_store::parse_occurred_ms(&clean[..10], "09:00").ok()
}

/// Anti-hallucination verbatim quote verifier: requires either exact normalized substring
/// presence OR >= 60% distinctive CJK-bigram / ASCII-token overlap with the source text.
pub(crate) fn is_quote_grounded(quote: &str, haystack: &str) -> bool {
    let q_clean: String = quote
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '，' | '。' | '、' | ',' | '.' | ':' | '：' | '“' | '”' | '"' | '\'' | '（' | '）' | '(' | ')'))
        .collect();
    if q_clean.chars().count() < 3 {
        return false;
    }
    let h_clean: String = haystack
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '，' | '。' | '、' | ',' | '.' | ':' | '：' | '“' | '”' | '"' | '\'' | '（' | '）' | '(' | ')'))
        .collect();
    if h_clean.contains(&q_clean) {
        return true;
    }
    let (q_bg, q_asc) = extract_terms(quote);
    let (h_bg, h_asc) = extract_terms(haystack);
    let total = q_bg.len() + q_asc.len();
    if total == 0 {
        return false;
    }
    let hits = q_bg.intersection(&h_bg).count() + q_asc.intersection(&h_asc).count();
    hits * 10 >= total * 6
}

const MAX_WEAVE_PROMPT_UTF8_BYTES: usize = 28_000;

/// Safely clamps a prompt to `max_bytes` UTF-8 bytes on a valid char boundary so
/// built-in Pi (`32,768`-byte protocol cap) never rejects dense multi-item CJK batches.
pub(crate) fn clamp_prompt_utf8_bytes(prompt: String, max_bytes: usize) -> String {
    if prompt.len() <= max_bytes {
        return prompt;
    }
    let mut end = max_bytes.min(prompt.len());
    while end > 0 && !prompt.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = prompt[..end].to_owned();
    truncated.push_str("\n…（后续文本已按模型上下文上限截断，请仅依据上方内容输出 JSON）");
    truncated
}

/// Stage 1 Map prompt: open-schema semantic extraction grounded against Top-12 candidate nodes.
pub(crate) fn build_stage1_distill_prompt(
    batch: &[EligibleWeaveItem],
    candidates: &[CandidateNodeSnippet],
) -> String {
    let cand_lines: Vec<String> = candidates
        .iter()
        .take(12)
        .map(|c| {
            let sum: String = c.summary.trim().chars().take(120).collect();
            format!("- id={} kind={} 标题={} | {}", c.id, c.kind, c.title, sum)
        })
        .collect();
    let item_lines: Vec<String> = batch
        .iter()
        .map(|it| {
            let body: String = it.body.trim().chars().take(1_400).collect();
            format!(
                "### [{}] ({}, date={}) {}\n{}",
                it.item_key, it.kind, it.occurred_date, it.title, body
            )
        })
        .collect();
    clamp_prompt_utf8_bytes(format!(
        "你是织记（MemoWeave）知识编织引擎（只读结构化提炼阶段）。禁止调用任何工具，禁止虚构原文不存在的事实或 ID。\n\
         请完全依据原文自身的领域语言（不套用固定行业模板），提炼关键实体、开放属性事实（保留真实指标口径/时间有效期）及跨条目语义关系。\n\
         要求：\n\
         1. 若实体与下方【已有候选节点】指代同一事物，必须填写 matched_existing_id（严格使用下方提供的 id，不得编造）；\n\
         2. 每条 claim 与 relation 必须附带来自原文的 verbatim evidence_quote（<=80字，不得改写杜撰）；\n\
         3. relation 从 depends_on / blocks / causes / mitigates / supersedes / contradicts / governs / follows_up / feeds_into / owned_by / participates_in / part_of_workstream / escalates_to / relates_to 中选择最准确的一种，并用自然中文填写 relation_label。\n\
         必须严格只输出一个 JSON 对象：\n\
         {{\"entities\":[{{\"label\":\"...\",\"kind\":\"project|person|topic|decision|task|document|event|fact\",\"aliases\":[],\"role\":null,\"summary\":\"<=140字\",\"matched_existing_id\":null}}],\
         \"claims\":[{{\"subject\":\"...\",\"attribute\":\"自然中文属性名\",\"value\":\"...\",\"valid_from\":\"YYYY-MM-DD或null\",\"valid_until\":\"YYYY-MM-DD或null\",\"evidence_quote\":\"原文片段\"}}],\
         \"relations\":[{{\"from\":\"节点id或实体label\",\"to\":\"节点id或实体label\",\"relation\":\"...\",\"relation_label\":\"中文关系\",\"note\":\"简短说明\",\"evidence_quote\":\"原文片段\",\"evidence_ref\":\"条目key\",\"confidence\":0.85,\"valid_from\":null,\"valid_until\":null}}]}}\n\n\
         【已有候选节点】\n{}\n\n\
         【待提炼资料（共 {} 条）】\n{}",
        if cand_lines.is_empty() {
            "（暂无已有候选节点）".to_owned()
        } else {
            cand_lines.join("\n")
        },
        batch.len(),
        item_lines.join("\n\n")
    ), MAX_WEAVE_PROMPT_UTF8_BYTES)
}

/// Stage 2 Cross-Document Semantic Relation Discovery prompt driven by `weaving_topology`.
pub(crate) fn build_stage2_link_prompt(
    pack: &CrossDocCandidatePack,
    node_map: &BTreeMap<String, StoredKbNode>,
    existing_edge_ids_hint: &[String],
) -> String {
    let mut node_lines: Vec<String> = Vec::new();
    for nid in &pack.node_ids {
        if let Some(n) = node_map.get(nid) {
            let sum: String = n.summary.trim().chars().take(260).collect();
            let iso_mark = if pack.isolated_node_ids.iter().any(|x| x == nid) {
                " [当前孤立/浅连]"
            } else {
                ""
            };
            node_lines.push(format!(
                "- id={} kind={}{} 标题={} | {}",
                n.id, n.kind, iso_mark, n.title, sum
            ));
        }
    }
    let pair_lines: Vec<String> = pack
        .candidate_pairs
        .iter()
        .take(10)
        .map(|p| {
            format!(
                "- {} <-> {} (sim={:.2}, cross_folder={}, cross_modal={}, signals=[{}])",
                p.from_id,
                p.to_id,
                p.similarity,
                p.cross_folder,
                p.cross_modal,
                p.shared_signals.join(",")
            )
        })
        .collect();
    let edge_hint = if existing_edge_ids_hint.is_empty() {
        "（无）".to_owned()
    } else {
        existing_edge_ids_hint.join(", ")
    };
    clamp_prompt_utf8_bytes(format!(
        "你是织记（MemoWeave）跨文档语义关联发现引擎（只读）。禁止调用工具，严禁编造不在列表中的节点 ID。\n\
         下方是一组跨目录/跨模态候选节点（含当前孤立或仅有目录挂接的节点）。请识别它们之间真实存在的深层语义关系（如依赖、阻塞、因果、制度约束、口径冲突、方案替代、后续跟进、归属同一工作脉络等），忽略牵强附会。\n\
         若发现新关系实质替代了已有旧关系，可在 supersedes_edge_id 中填写对应旧边 ID。\n\
         严格只输出一个 JSON 对象：\n\
         {{\"relations\":[{{\"from_id\":\"列表中真实id\",\"to_id\":\"列表中真实id\",\"relation\":\"depends_on|blocks|causes|mitigates|supersedes|contradicts|governs|follows_up|feeds_into|owned_by|participates_in|part_of_workstream|escalates_to\",\"relation_label\":\"中文关系\",\"note\":\"具体依据(<=120字)\",\"evidence_quote\":\"来自节点摘要的原文短语\",\"confidence\":0.85,\"valid_from\":null,\"valid_until\":null,\"supersedes_edge_id\":null}}]}}\n\n\
         【候选节点（{}）】\n{}\n\n\
         【候选高亲和节点对】\n{}\n\n\
         【关联已有边参考 ID】\n{}",
        pack.pack_id,
        node_lines.join("\n"),
        pair_lines.join("\n"),
        edge_hint
    ), MAX_WEAVE_PROMPT_UTF8_BYTES)
}

fn health_status_zh(status: &str) -> &str {
    match status.trim() {
        "on_track" => "正常推进",
        "at_risk" => "存在风险",
        "stalled" => "推进受阻",
        "completed" => "已完成",
        other => other,
    }
}

/// Stage 3 Bi-Temporal Workstream Reconstruction prompt.
pub(crate) fn build_stage3_workstream_prompt(
    nodes: &[StoredKbNode],
    semantic_edges: &[(String, String, String, String)],
    existing_workstreams: &[StoredWorkstream],
) -> String {
    let existing_lines: Vec<String> = existing_workstreams
        .iter()
        .take(16)
        .map(|w| {
            format!(
                "- id={} 标题={} 类别={} 状态={}",
                w.id,
                w.title,
                w.workstream_kind,
                health_status_zh(&w.health_status)
            )
        })
        .collect();
    let node_lines: Vec<String> = nodes
        .iter()
        .take(40)
        .map(|n| {
            let sum: String = n.summary.trim().chars().take(160).collect();
            let date = crate::kb_context::format_work_date(n.updated_ms).unwrap_or_default();
            format!("- id={} kind={} date={} 标题={} | {}", n.id, n.kind, date, n.title, sum)
        })
        .collect();
    let edge_lines: Vec<String> = semantic_edges
        .iter()
        .take(40)
        .map(|(f, r, t, note)| format!("- {f} --[{r}]--> {t} ({note})"))
        .collect();
    clamp_prompt_utf8_bytes(format!(
        "你是织记（MemoWeave）工作脉络重构引擎（只读）。禁止调用工具，严禁编造不存在的节点 ID。\n\
         请将下方活跃节点与跨文档语义关系，按真实工作推进脉络（而非死板文件夹）自然聚合成 1~8 条清晰的工作脉络（Workstreams），可涵盖周期例行、专项推进、制度治理、问题排障、跨团队协同等任意形态。\n\
         若与【已有工作脉络】对应，请复用其 id。\n\
         严格只输出一个 JSON 对象：\n\
         {{\"workstreams\":[{{\"id\":\"已有id或新建ws:短标识\",\"title\":\"脉络标题(<=40字)\",\"workstream_kind\":\"自然中文形态(如周期例行/专项推进/跨部门协同/制度治理)\",\"cadence\":\"weekly|monthly|quarterly|ad_hoc\",\"health_status\":\"on_track|at_risk|stalled|completed\",\"summary_md\":\"2~3句精炼中文概述\",\"current_state\":\"当前最新客观进展(<=160字)\",\"milestones\":[{{\"date\":\"YYYY-MM-DD\",\"title\":\"关键节点\",\"status\":\"done|open|superseded|blocked\",\"evidence_ref\":\"node:...或timeline:...\"}}],\"member_node_ids\":[\"真实节点id\"],\"key_people_ids\":[\"真实人物id\"],\"evidence_refs\":[\"node:...或timeline:...\"]}}]}}\n\n\
         【已有工作脉络】\n{}\n\n\
         【活跃知识节点】\n{}\n\n\
         【已发现语义关系】\n{}",
        if existing_lines.is_empty() {
            "（无）".to_owned()
        } else {
            existing_lines.join("\n")
        },
        node_lines.join("\n"),
        if edge_lines.is_empty() {
            "（暂无语义边）".to_owned()
        } else {
            edge_lines.join("\n")
        }
    ), MAX_WEAVE_PROMPT_UTF8_BYTES)
}

/// Stage 4 Reduce: Beyond-Human Strategic Insight Synthesis prompt.
pub(crate) fn build_stage4_insight_prompt(
    workstreams: &[StoredWorkstream],
    semantic_edges: &[(String, String, String, String)],
    open_todos: &[(String, String, String)],
    existing_insights: &[StoredWeaveInsight],
) -> String {
    let ws_lines: Vec<String> = workstreams
        .iter()
        .take(16)
        .map(|w| {
            format!(
                "- id={} [{} | {}] {} | 现状: {} | 成员节点: [{}] | 证据: [{}]",
                w.id,
                w.workstream_kind,
                health_status_zh(&w.health_status),
                w.title,
                w.current_state.chars().take(140).collect::<String>(),
                w.member_node_ids.iter().take(8).cloned().collect::<Vec<_>>().join(","),
                w.evidence_refs.iter().take(6).cloned().collect::<Vec<_>>().join(","),
            )
        })
        .collect();
    let edge_lines: Vec<String> = semantic_edges
        .iter()
        .take(36)
        .map(|(f, r, t, note)| format!("- {f} --[{r}]--> {t} ({note})"))
        .collect();
    let todo_lines: Vec<String> = open_todos
        .iter()
        .take(24)
        .map(|(tid, date, title)| format!("- timeline:{tid} ({date}) {title}"))
        .collect();
    let dismissed_titles: Vec<String> = existing_insights
        .iter()
        .filter(|i| i.status != "active")
        .take(16)
        .map(|i| format!("- [{}] {}", i.status, i.title))
        .collect();
    clamp_prompt_utf8_bytes(format!(
        "你是织记（MemoWeave）战略洞察引擎（只读）。禁止调用工具，严禁编造事实或不存在的 evidence_refs。\n\
         请跨越多条工作脉络、语义冲突与待跟进事项，提炼「超越单文档直觉、真正值得用户马上采取行动」的 1~8 条高价值洞察，严格归入以下 5 类之一：\n\
         - hidden_dependency：隐性跨脉络依赖（脉络A的关键节点受脉络B隐性阻塞或前置依赖）\n\
         - contradiction_or_supersession：跨文档口径冲突或决议更替未对齐\n\
         - recurring_bottleneck：跨周期反复出现、久拖未决的系统性卡点\n\
         - orphan_commitment_or_drift：有承诺无跟进、或推进方向偏离既定目标\n\
         - prioritized_next_action：综合全局风险与收益后最值得优先推进的下一步行动\n\
         每条洞察必须附带至少 1 条来自下方资料的真实 evidence_refs（格式 node:<id> 或 timeline:<uuid> 或 source:<key>），并给出具体可执行的 action_suggestion。所有标题、摘要与建议均使用自然中文表述，勿直接输出英文状态枚举。\n\
         严格只输出一个 JSON 对象：\n\
         {{\"insights\":[{{\"kind\":\"hidden_dependency|contradiction_or_supersession|recurring_bottleneck|orphan_commitment_or_drift|prioritized_next_action\",\"severity\":\"high|medium|low\",\"confidence\":0.88,\"title\":\"精炼洞察标题(<=48字)\",\"summary\":\"跨文档依据与影响分析(<=220字)\",\"action_suggestion\":\"具体可执行下一步(<=140字)\",\"workstream_ids\":[\"真实ws_id\"],\"related_node_ids\":[\"真实node_id\"],\"evidence_refs\":[\"真实证据引用\"]}}]}}\n\n\
         【工作脉络档案】\n{}\n\n\
         【跨文档关键语义关系】\n{}\n\n\
         【未关闭承诺与待办】\n{}\n\n\
         【用户已处理/忽略的历史洞察（勿重复提出）】\n{}",
        if ws_lines.is_empty() { "（无）".to_owned() } else { ws_lines.join("\n") },
        if edge_lines.is_empty() { "（无）".to_owned() } else { edge_lines.join("\n") },
        if todo_lines.is_empty() { "（无）".to_owned() } else { todo_lines.join("\n") },
        if dismissed_titles.is_empty() { "（无）".to_owned() } else { dismissed_titles.join("\n") },
    ), MAX_WEAVE_PROMPT_UTF8_BYTES)
}

pub(crate) fn parse_stage1_output(
    raw: &str,
    batch_haystack: &str,
    valid_candidate_ids: &BTreeSet<String>,
) -> Stage1Parsed {
    let Some(obj) = extract_json_object(raw) else {
        return Stage1Parsed::default();
    };
    let mut out = Stage1Parsed::default();

    if let Some(arr) = obj.get("entities").and_then(Value::as_array) {
        for item in arr.iter().take(24) {
            let Some(m) = item.as_object() else { continue };
            let label = m
                .get("label")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if label.is_empty() || label.chars().count() > 80 {
                continue;
            }
            let matched = m
                .get("matched_existing_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty() && valid_candidate_ids.contains(*id))
                .map(str::to_owned);
            let aliases: Vec<String> = m
                .get("aliases")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && *s != label)
                        .take(8)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let role = m
                .get("role")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(64).collect());
            let summary: String = m
                .get("summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .chars()
                .take(280)
                .collect();
            let kind = normalize_node_kind(
                m.get("kind").and_then(Value::as_str).unwrap_or("topic"),
            );
            out.entities.push(DistilledEntity {
                label: label.to_owned(),
                kind,
                aliases,
                role,
                summary,
                matched_existing_id: matched,
            });
        }
    }

    if let Some(arr) = obj.get("claims").and_then(Value::as_array) {
        for item in arr.iter().take(24) {
            let Some(m) = item.as_object() else { continue };
            let subject = m.get("subject").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let attribute = m.get("attribute").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let value = m.get("value").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let quote = m.get("evidence_quote").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if subject.is_empty() || attribute.is_empty() || value.is_empty() {
                continue;
            }
            if !is_quote_grounded(quote, batch_haystack) {
                continue;
            }
            out.claims.push(DistilledClaim {
                subject: subject.chars().take(80).collect(),
                attribute: attribute.chars().take(64).collect(),
                value: value.chars().take(160).collect(),
                valid_from: m.get("valid_from").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
                valid_until: m.get("valid_until").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
                evidence_quote: quote.chars().take(120).collect(),
            });
        }
    }

    if let Some(arr) = obj.get("relations").and_then(Value::as_array) {
        for item in arr.iter().take(24) {
            let Some(m) = item.as_object() else { continue };
            let from_ref = m
                .get("from")
                .or_else(|| m.get("from_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let to_ref = m
                .get("to")
                .or_else(|| m.get("to_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let quote = m
                .get("evidence_quote")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if from_ref.is_empty() || to_ref.is_empty() || from_ref == to_ref {
                continue;
            }
            if !is_quote_grounded(quote, batch_haystack) {
                continue;
            }
            let (rel, label) = normalize_semantic_relation(
                m.get("relation").and_then(Value::as_str).unwrap_or("relates_to"),
                m.get("relation_label").and_then(Value::as_str),
            );
            let conf = m
                .get("confidence")
                .and_then(Value::as_f64)
                .unwrap_or(0.8)
                .clamp(0.1, 1.0);
            if conf < 0.45 {
                continue;
            }
            out.relations.push(DistilledRelation {
                from_ref: from_ref.to_owned(),
                to_ref: to_ref.to_owned(),
                relation: rel.to_owned(),
                relation_label: label,
                note: m
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(200).collect()),
                evidence_quote: quote.chars().take(120).collect(),
                evidence_ref: m
                    .get("evidence_ref")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                confidence: conf,
                valid_from_ms: parse_iso_date_to_ms(m.get("valid_from").and_then(Value::as_str)),
                valid_until_ms: parse_iso_date_to_ms(m.get("valid_until").and_then(Value::as_str)),
                supersedes_edge_id: None,
            });
        }
    }

    out
}

pub(crate) fn parse_stage2_output(
    raw: &str,
    pack_haystack: &str,
    valid_pack_node_ids: &BTreeSet<String>,
    valid_edge_ids: &BTreeSet<String>,
) -> Stage2Parsed {
    let Some(obj) = extract_json_object(raw) else {
        return Stage2Parsed::default();
    };
    let mut out = Stage2Parsed::default();
    if let Some(arr) = obj.get("relations").and_then(Value::as_array) {
        for item in arr.iter().take(20) {
            let Some(m) = item.as_object() else { continue };
            let from_id = m
                .get("from_id")
                .or_else(|| m.get("from"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let to_id = m
                .get("to_id")
                .or_else(|| m.get("to"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if !valid_pack_node_ids.contains(from_id)
                || !valid_pack_node_ids.contains(to_id)
                || from_id == to_id
            {
                continue;
            }
            let quote = m
                .get("evidence_quote")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if !is_quote_grounded(quote, pack_haystack) {
                continue;
            }
            let (rel, label) = normalize_semantic_relation(
                m.get("relation").and_then(Value::as_str).unwrap_or("relates_to"),
                m.get("relation_label").and_then(Value::as_str),
            );
            let conf = m
                .get("confidence")
                .and_then(Value::as_f64)
                .unwrap_or(0.8)
                .clamp(0.1, 1.0);
            if conf < 0.50 {
                continue;
            }
            let sup = m
                .get("supersedes_edge_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty() && valid_edge_ids.contains(*id))
                .map(str::to_owned);
            out.relations.push(DistilledRelation {
                from_ref: from_id.to_owned(),
                to_ref: to_id.to_owned(),
                relation: rel.to_owned(),
                relation_label: label,
                note: m
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(200).collect()),
                evidence_quote: quote.chars().take(120).collect(),
                evidence_ref: None,
                confidence: conf,
                valid_from_ms: parse_iso_date_to_ms(m.get("valid_from").and_then(Value::as_str)),
                valid_until_ms: parse_iso_date_to_ms(m.get("valid_until").and_then(Value::as_str)),
                supersedes_edge_id: sup,
            });
        }
    }
    out
}

pub(crate) fn parse_stage3_output(
    raw: &str,
    valid_node_ids: &BTreeSet<String>,
    valid_timeline_ids: &BTreeSet<String>,
    valid_source_keys: &BTreeSet<String>,
) -> Vec<ParsedWorkstream> {
    let Some(obj) = extract_json_object(raw) else {
        return Vec::new();
    };
    let Some(arr) = obj.get("workstreams").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_ids = BTreeSet::new();
    for item in arr.iter().take(12) {
        let Some(m) = item.as_object() else { continue };
        let title = m
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if title.is_empty() {
            continue;
        }
        let clean_title: String = title.chars().take(80).collect();
        let raw_id = m
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 80 && !s.chars().any(char::is_control));
        let id = match raw_id {
            Some(s) if s.starts_with("ws:") => s.to_owned(),
            _ => format!("ws:{}", &sha256_hex(&clean_title.to_lowercase())[..14]),
        };
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        let member_node_ids: Vec<String> = m
            .get("member_node_ids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|nid| valid_node_ids.contains(*nid))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let key_people_ids: Vec<String> = m
            .get("key_people_ids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|nid| valid_node_ids.contains(*nid))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let mut evidence_refs: Vec<String> = m
            .get("evidence_refs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .filter_map(|r| {
                        validate_evidence_ref(
                            r,
                            valid_node_ids,
                            valid_timeline_ids,
                            valid_source_keys,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if evidence_refs.is_empty() {
            for nid in member_node_ids.iter().take(4) {
                evidence_refs.push(format!("node:{nid}"));
            }
        }
        if member_node_ids.is_empty() && evidence_refs.is_empty() {
            continue;
        }
        let milestones: Vec<KbWorkstreamMilestone> = m
            .get("milestones")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(12)
                    .filter_map(|v| {
                        let mo = v.as_object()?;
                        let mt = mo.get("title").and_then(Value::as_str)?.trim();
                        if mt.is_empty() {
                            return None;
                        }
                        Some(KbWorkstreamMilestone {
                            date: mo
                                .get("date")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned),
                            title: mt.chars().take(120).collect(),
                            status: mo
                                .get("status")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned),
                            evidence_ref: mo
                                .get("evidence_ref")
                                .and_then(Value::as_str)
                                .and_then(|r| {
                                    validate_evidence_ref(
                                        r,
                                        valid_node_ids,
                                        valid_timeline_ids,
                                        valid_source_keys,
                                    )
                                }),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let health_status = match m
            .get("health_status")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("on_track")
            .to_ascii_lowercase()
            .as_str()
        {
            "at_risk" => "at_risk",
            "stalled" => "stalled",
            "completed" => "completed",
            _ => "on_track",
        }
        .to_owned();
        let cadence = match m
            .get("cadence")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("ad_hoc")
            .to_ascii_lowercase()
            .as_str()
        {
            "weekly" => "weekly",
            "monthly" => "monthly",
            "quarterly" => "quarterly",
            _ => "ad_hoc",
        }
        .to_owned();
        let workstream_kind: String = m
            .get("workstream_kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("专项推进")
            .chars()
            .take(32)
            .collect();
        let summary_md: String = m
            .get("summary_md")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .chars()
            .take(1_200)
            .collect();
        let current_state: String = m
            .get("current_state")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or(&summary_md)
            .chars()
            .take(400)
            .collect();
        out.push(ParsedWorkstream {
            id,
            title: clean_title,
            workstream_kind,
            cadence,
            health_status,
            summary_md,
            current_state,
            milestones,
            member_node_ids,
            key_people_ids,
            evidence_refs,
            valid_from_ms: parse_iso_date_to_ms(m.get("valid_from").and_then(Value::as_str)),
            valid_until_ms: parse_iso_date_to_ms(m.get("valid_until").and_then(Value::as_str)),
        });
    }
    out
}

pub(crate) fn parse_stage4_output(
    raw: &str,
    valid_ws_ids: &BTreeSet<String>,
    valid_node_ids: &BTreeSet<String>,
    valid_timeline_ids: &BTreeSet<String>,
    valid_source_keys: &BTreeSet<String>,
) -> Vec<ParsedInsight> {
    let Some(obj) = extract_json_object(raw) else {
        return Vec::new();
    };
    let Some(arr) = obj.get("insights").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_fp = BTreeSet::new();
    for item in arr.iter().take(12) {
        let Some(m) = item.as_object() else { continue };
        let kind = match m
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
        {
            "hidden_dependency" => "hidden_dependency",
            "contradiction_or_supersession" => "contradiction_or_supersession",
            "recurring_bottleneck" => "recurring_bottleneck",
            "orphan_commitment_or_drift" => "orphan_commitment_or_drift",
            "prioritized_next_action" => "prioritized_next_action",
            _ => continue,
        };
        let title = m.get("title").and_then(Value::as_str).map(str::trim).unwrap_or("");
        let summary = m.get("summary").and_then(Value::as_str).map(str::trim).unwrap_or("");
        let action_suggestion = m
            .get("action_suggestion")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if title.is_empty() || summary.is_empty() || action_suggestion.is_empty() {
            continue;
        }
        let workstream_ids: Vec<String> = m
            .get("workstream_ids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|w| valid_ws_ids.contains(*w))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let related_node_ids: Vec<String> = m
            .get("related_node_ids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .map(|s| s.strip_prefix("node:").unwrap_or(s))
                    .filter(|n| valid_node_ids.contains(*n))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let mut evidence_refs: Vec<String> = m
            .get("evidence_refs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .filter_map(|r| {
                        validate_evidence_ref(
                            r,
                            valid_node_ids,
                            valid_timeline_ids,
                            valid_source_keys,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if evidence_refs.is_empty() {
            for nid in related_node_ids.iter().take(3) {
                evidence_refs.push(format!("node:{nid}"));
            }
        }
        // Strict anti-hallucination gate: discard ungrounded insights with zero real evidence refs.
        if evidence_refs.is_empty() {
            continue;
        }
        let severity = match m
            .get("severity")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("medium")
            .to_ascii_lowercase()
            .as_str()
        {
            "critical" => "high",
            "high" => "high",
            "low" => "low",
            _ => "medium",
        };
        let confidence = m
            .get("confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.8)
            .clamp(0.1, 1.0);
        if confidence < 0.45 {
            continue;
        }
        let clean_title: String = title.chars().take(120).collect();
        let mut sorted_ev = evidence_refs.clone();
        sorted_ev.sort();
        let norm_t: String = clean_title
            .to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let fingerprint = sha256_hex(&format!(
            "weave-insight:v1:{kind}:{norm_t}:{}",
            sorted_ev.join("|")
        ));
        if !seen_fp.insert(fingerprint.clone()) {
            continue;
        }
        out.push(ParsedInsight {
            fingerprint,
            kind: kind.into(),
            severity: severity.into(),
            confidence,
            title: clean_title,
            summary: summary.chars().take(600).collect(),
            action_suggestion: action_suggestion.chars().take(360).collect(),
            workstream_ids,
            related_node_ids,
            evidence_refs,
        });
    }
    out
}

fn validate_evidence_ref(
    raw: &str,
    valid_node_ids: &BTreeSet<String>,
    valid_timeline_ids: &BTreeSet<String>,
    valid_source_keys: &BTreeSet<String>,
) -> Option<String> {
    let clean = raw.trim();
    if clean.is_empty() || clean.len() > 200 || clean.chars().any(char::is_control) {
        return None;
    }
    if let Some(nid) = clean.strip_prefix("node:") {
        return valid_node_ids.contains(nid).then(|| format!("node:{nid}"));
    }
    if let Some(tid) = clean
        .strip_prefix("timeline:")
        .or_else(|| clean.strip_prefix("event:"))
    {
        return valid_timeline_ids
            .contains(tid)
            .then(|| format!("timeline:{tid}"));
    }
    if let Some(skey) = clean.strip_prefix("source:") {
        return valid_source_keys
            .contains(skey)
            .then(|| format!("source:{skey}"));
    }
    if valid_node_ids.contains(clean) {
        return Some(format!("node:{clean}"));
    }
    if valid_timeline_ids.contains(clean) {
        return Some(format!("timeline:{clean}"));
    }
    if valid_source_keys.contains(clean) {
        return Some(format!("source:{clean}"));
    }
    None
}
