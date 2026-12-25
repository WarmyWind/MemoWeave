//! Deterministic 0-API-cost incremental KG grooming & conflict governance (`kbg_groom_proposals`).
#[path = "kb_grooming_parse.rs"]
mod parse;
#[path = "kb_grooming_deep.rs"]
mod deep;
pub(crate) use self::deep::extract_json_object;

use self::parse::{
    CorpusSection, FieldClaim, SubjectIndex, extract_claims_from_text, normalize_subject,
    split_corpus_sections,
};
use crate::{
    desktop_root::DesktopRoot,
    kb_index::extract_terms,
    kb_store::{
        KbStore, StoredArchive, StoredKbEdge, StoredNodeOverride, StoredTimelineEntry, now_ms,
    },
};
use memoweave_desktop::{
    KbArchiveMode, KbArchiveTarget, KbGraphNode, KbGraphQuery, KbGroomProposal, KbGroomRunResult,
    KbGroomSnapshot, UiError, error,
};
use memoweave_domain::{OccurrenceTime, RunId};
use memoweave_policy::{Stage, UseScope};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn fp(seed: &str) -> String {
    format!("{:x}", Sha256::digest(seed.as_bytes()))
}

fn format_ms_date(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono_tz::Asia::Shanghai).format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

struct DraftProposal {
    kind: &'static str,
    title: String,
    summary: String,
    payload: Value,
    fingerprint: String,
}

fn detect_value_conflicts(
    nodes: &[KbGraphNode],
    updated_ms_map: &BTreeMap<String, i64>,
    timeline: &[StoredTimelineEntry],
    sections: &[CorpusSection],
    scanned_source_keys: &BTreeSet<String>,
) -> Vec<DraftProposal> {
    let subjects = SubjectIndex::build(nodes, sections);
    let mut claims = Vec::new();
    for n in nodes {
        if !matches!(n.kind.as_str(), "project" | "topic" | "decision" | "note") || n.archived {
            continue;
        }
        let upd = updated_ms_map.get(&n.id).copied().unwrap_or(0);
        let date = if upd > 0 { format_ms_date(upd) } else { String::new() };
        let (subj, _) = subjects.resolve_subject(&n.label);
        let combined = format!("{}\n{}", n.label, n.summary);
        extract_claims_from_text(&combined, &subj, Some(&n.id), &date, upd, &n.id, &subjects, &mut claims);
    }
    for e in timeline {
        if e.entry_type == "import_doc"
            && e.source_ref.as_ref().is_some_and(|s| scanned_source_keys.contains(&s.idempotency_key()))
        {
            continue;
        }
        let combined = format!("{}\n{}", e.title, e.body);
        let (subj, target_id) = if let Some(pid) = e.project_id.as_deref()
            && let Some(n) = nodes.iter().find(|n| n.id == pid)
        {
            let (canon, _) = subjects.resolve_subject(&n.label);
            (canon, Some(n.id.clone()))
        } else if let Some(hit) = subjects.find_in(&combined) {
            hit
        } else {
            subjects.resolve_subject(&e.title)
        };
        let sid = format!("timeline:{}", e.id);
        extract_claims_from_text(
            &combined, &subj, target_id.as_deref(), &e.occurred_date, e.occurred_ms, &sid, &subjects, &mut claims,
        );
    }
    for sec in sections {
        let (subj, target_id) = subjects.resolve_subject(&sec.title);
        extract_claims_from_text(
            &sec.body, &subj, target_id.as_deref(), &sec.date_label, sec.ts_order, &sec.source_label, &subjects, &mut claims,
        );
    }
    build_value_conflict_proposals(claims)
}

fn build_value_conflict_proposals(claims: Vec<FieldClaim>) -> Vec<DraftProposal> {
    let mut groups: BTreeMap<(String, &'static str), Vec<FieldClaim>> = BTreeMap::new();
    for c in claims {
        groups.entry((c.subject_lc.clone(), c.field)).or_default().push(c);
    }
    let mut out = Vec::new();
    for ((subj_lc, field), mut list) in groups {
        list.sort_by(|a, b| {
            a.date_label.cmp(&b.date_label)
                .then(a.ts_order.cmp(&b.ts_order))
                .then(a.inline_old.is_some().cmp(&b.inline_old.is_some()))
        });
        let field_zh = match field {
            "budget" => "预算金额",
            "owner" => "负责人",
            "deadline" => "截止日期",
            "status" => "当前状态",
            "decision_choice" => "方案选型",
            _ => field,
        };
        let newest = list.last().unwrap();
        let distinct: BTreeSet<&str> = list.iter().map(|c| c.norm_value.as_str()).collect();
        let (old_val, old_norm, old_date, old_src, old_ex, old_target) = if distinct.len() >= 2 {
            let Some(oldest) = list.iter().find(|c| c.norm_value != newest.norm_value) else {
                continue;
            };
            (
                oldest.raw_value.clone(), oldest.norm_value.clone(), oldest.date_label.clone(),
                oldest.source_id.clone(), oldest.excerpt.clone(), oldest.target_node_id.clone(),
            )
        } else if let Some((oraw, onorm)) = newest.inline_old.clone()
            && onorm != newest.norm_value
        {
            (oraw, onorm, "原记录".into(), newest.source_id.clone(), newest.excerpt.clone(), None)
        } else {
            continue;
        };
        let target_node_id = newest.target_node_id.clone().or(old_target.clone());
        let old_node_id = old_target.filter(|oid| target_node_id.as_deref() != Some(oid.as_str()));
        let same_day_contradiction =
            old_node_id.is_some() && !old_date.is_empty() && old_date == newest.date_label;
        let seed = format!("value_conflict:{subj_lc}:{field}:{old_norm}:{}", newest.norm_value);
        out.push(DraftProposal {
            kind: "value_conflict",
            title: format!("{}「{}」变更冲突", newest.subject, field_zh),
            summary: format!(
                "{old_date}（{old_src}）记录为「{old_val}」，而 {}（{}）更新为「{}」，请确认是否采纳最新值。",
                newest.date_label, newest.source_id, newest.raw_value,
            ),
            payload: json!({
                "subject": newest.subject, "field": field, "field_label": field_zh,
                "old_value": old_val, "new_value": newest.raw_value,
                "old_date": old_date, "new_date": newest.date_label,
                "old_source_id": old_src, "new_source_id": newest.source_id,
                "old_excerpt": old_ex, "new_excerpt": newest.excerpt,
                "target_node_id": target_node_id,
                "old_node_id": old_node_id,
                "same_day_contradiction": same_day_contradiction,
            }),
            fingerprint: fp(&seed),
        });
    }
    out
}

fn detect_entity_duplicates(
    nodes: &[KbGraphNode],
    edges: &[memoweave_desktop::KbGraphEdge],
    created_ms_map: &BTreeMap<String, i64>,
) -> Vec<DraftProposal> {
    let clusters =
        crate::kb_context::dedup_resolver::resolve_entity_clusters(nodes, edges, created_ms_map);
    let mut out = Vec::with_capacity(clusters.len());
    for c in clusters {
        let mut sorted_ids = vec![c.keep_id.clone()];
        sorted_ids.extend(c.merge_ids.iter().cloned());
        sorted_ids.sort();
        let seed = format!("entity_duplicate:{}", sorted_ids.join(":"));
        let merged_preview = c.merge_labels.join("」、「");
        out.push(DraftProposal {
            kind: "entity_duplicate",
            title: format!("疑似重复实体：「{}」与「{}」", c.keep_label, merged_preview),
            summary: format!(
                "{}；建议保留「{}」并合并「{}」为别名。",
                c.match_reason, c.keep_label, merged_preview
            ),
            payload: json!({
                "keep_id": c.keep_id,
                "keep_label": c.keep_label,
                "merge_ids": c.merge_ids,
                "merge_labels": c.merge_labels,
                "match_reason": c.match_reason,
                "confidence": c.confidence,
            }),
            fingerprint: fp(&seed),
        });
    }
    out
}

struct DecisionItem {
    kind: &'static str,
    id: String,
    title: String,
    body: String,
    date_label: String,
    ts_order: i64,
    subject_key: String,
}

fn has_supersede_cue(text: &str) -> bool {
    [
        "改为", "调整为", "变更为", "替换", "废止", "作废", "已取消", "取消原计划",
        "新版", "更新为", "最终确定", "修订", "不再采用", "取代", "延期至", "上调至", "下调至",
    ]
    .iter()
    .any(|k| text.contains(k))
}

fn detect_outdated_decisions(
    nodes: &[KbGraphNode],
    updated_ms_map: &BTreeMap<String, i64>,
    timeline: &[StoredTimelineEntry],
    sections: &[CorpusSection],
    archives: &BTreeMap<(String, String), StoredArchive>,
    scanned_source_keys: &BTreeSet<String>,
) -> Vec<DraftProposal> {
    let subjects = SubjectIndex::build(nodes, sections);
    let mut items = Vec::new();
    for n in nodes {
        if n.archived {
            continue;
        }
        let is_dec = n.kind == "decision" || n.label.contains("决策") || n.label.contains("方案") || n.label.contains("选型");
        if !is_dec {
            continue;
        }
        let upd = updated_ms_map.get(&n.id).copied().unwrap_or(0);
        let combined = format!("{} {}", n.label, n.summary);
        let subj = n
            .project_id
            .as_deref()
            .and_then(|pid| nodes.iter().find(|x| x.id == pid))
            .map(|p| normalize_subject(&p.label).0.to_lowercase())
            .or_else(|| subjects.find_in(&combined).map(|(s, _)| s.to_lowercase()))
            .unwrap_or_else(|| normalize_subject(&n.label).0.to_lowercase());
        items.push(DecisionItem {
            kind: "node",
            id: n.id.clone(),
            title: n.label.clone(),
            body: n.summary.clone(),
            date_label: format_ms_date(upd),
            ts_order: upd,
            subject_key: subj,
        });
    }
    for e in timeline {
        if e.entry_type == "import_doc"
            && e.source_ref.as_ref().is_some_and(|s| scanned_source_keys.contains(&s.idempotency_key()))
        {
            continue;
        }
        let is_dec = e.entry_type == "decision" || e.title.contains("决策") || e.title.contains("定案") || e.title.contains("方案") || has_supersede_cue(&e.body);
        if !is_dec {
            continue;
        }
        let combined = format!("{} {}", e.title, e.body);
        let subj = e
            .project_id
            .as_deref()
            .and_then(|pid| nodes.iter().find(|x| x.id == pid))
            .map(|p| normalize_subject(&p.label).0.to_lowercase())
            .or_else(|| subjects.find_in(&combined).map(|(s, _)| s.to_lowercase()))
            .unwrap_or_else(|| normalize_subject(&e.title).0.to_lowercase());
        items.push(DecisionItem {
            kind: "timeline",
            id: e.id.to_string(),
            title: e.title.clone(),
            body: e.body.clone(),
            date_label: e.occurred_date.clone(),
            ts_order: e.occurred_ms,
            subject_key: subj,
        });
    }
    for sec in sections {
        if archives.get(&("section".into(), sec.id.clone())).is_some_and(|a| a.archived) {
            continue;
        }
        let combined = format!("{} {}", sec.title, sec.body);
        let is_plan = has_supersede_cue(&combined)
            || ["决策", "定案", "方案", "选型", "审批", "计划", "变更", "评审"].iter().any(|k| combined.contains(k));
        if !is_plan {
            continue;
        }
        let (subj, _) = subjects.resolve_subject(&sec.title);
        if subj.chars().count() < 2 {
            continue;
        }
        items.push(DecisionItem {
            kind: "section",
            id: sec.id.clone(),
            title: sec.title.clone(),
            body: sec.body.clone(),
            date_label: sec.date_label.clone(),
            ts_order: sec.ts_order,
            subject_key: subj.to_lowercase(),
        });
    }
    build_outdated_proposals(items)
}

fn build_outdated_proposals(items: Vec<DecisionItem>) -> Vec<DraftProposal> {
    let mut by_subj: BTreeMap<String, Vec<DecisionItem>> = BTreeMap::new();
    for it in items {
        by_subj.entry(it.subject_key.clone()).or_default().push(it);
    }
    let mut out = Vec::new();
    for (subj, mut group) in by_subj {
        if group.len() < 2 {
            continue;
        }
        group.sort_by(|a, b| {
            let a_cue = has_supersede_cue(&format!("{} {}", a.title, a.body));
            let b_cue = has_supersede_cue(&format!("{} {}", b.title, b.body));
            a.date_label
                .cmp(&b.date_label)
                .then(a_cue.cmp(&b_cue))
                .then(a.ts_order.cmp(&b.ts_order))
        });
        let newest = group.last().unwrap();
        let newest_text = format!("{} {}", newest.title, newest.body);
        let (nbg, nasc) = extract_terms(&newest_text);
        let cue = has_supersede_cue(&newest_text);
        for older in &group[..group.len() - 1] {
            let older_has_cue = has_supersede_cue(&format!("{} {}", older.title, older.body));
            let same_day_explicit =
                cue && !older_has_cue && !older.date_label.is_empty() && older.date_label == newest.date_label;
            if older.id == newest.id || (older.ts_order >= newest.ts_order && !same_day_explicit) {
                continue;
            }
            if (older.kind == "section" || newest.kind == "section") && !cue {
                continue;
            }
            let (obg, oasc) = extract_terms(&format!("{} {}", older.title, older.body));
            let overlap = nbg.intersection(&obg).count() + nasc.intersection(&oasc).count();
            if !cue && overlap == 0 {
                continue;
            }
            let reason = if cue {
                "较新决策明确包含变更/替代措辞，旧决策可能已过期"
            } else {
                "同一主题存在更新日期的后续决策，旧方案建议标记为已替代"
            };
            let seed = format!("outdated_decision:{}:{}", older.id, newest.id);
            out.push(DraftProposal {
                kind: "outdated_decision",
                title: format!("疑似过时决策：「{}」", older.title),
                summary: format!(
                    "{} 的「{}」可能已被 {} 的「{}」替代，建议归档或标记为已替代。",
                    older.date_label, older.title, newest.date_label, newest.title,
                ),
                payload: json!({
                    "subject": subj, "older_kind": older.kind, "older_id": older.id,
                    "older_title": older.title, "older_date": older.date_label,
                    "newer_kind": newest.kind, "newer_id": newest.id,
                    "newer_title": newest.title, "newer_date": newest.date_label,
                    "reason": reason,
                }),
                fingerprint: fp(&seed),
            });
        }
    }
    out
}

fn compute_watermark(kb: &KbStore) -> Result<String, UiError> {
    let raw = kb
        .storage_reader()
        .query(|db| {
            let n: (i64, i64) = db.query_row("SELECT COUNT(*), COALESCE(MAX(updated_ms),0) FROM kbg_nodes", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let o: (i64, i64) = db.query_row("SELECT COUNT(*), COALESCE(MAX(updated_ms),0) FROM kbg_node_overrides", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let t: (i64, i64) = db.query_row("SELECT COUNT(*), COALESCE(MAX(updated_ms),0) FROM kbg_timeline_entries", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let a: (i64, i64) = db.query_row("SELECT COUNT(*), COALESCE(MAX(updated_ms),0) FROM kbg_archives", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let m: (i64, i64) = db.query_row("SELECT COUNT(*), COALESCE(MAX(merged_ms),0) FROM kbg_node_merges", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0));
            let s: (i64, i64) = db.query_row("SELECT COUNT(*), COALESCE(MAX(recorded_ms),0) FROM ing_sources", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0));
            Ok(format!("v2:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}", n.0, n.1, o.0, o.1, t.0, t.1, a.0, a.1, m.0, m.1, s.0, s.1))
        })
        .map_err(|_| error("kb_storage_error", "读取知识库梳理水位失败。"))?;
    Ok(fp(&raw))
}

fn read_groom_state(kb: &KbStore, key: &str) -> Option<(String, i64)> {
    kb.storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT value, updated_ms FROM kbg_groom_state WHERE key=?1",
                [key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
        })
        .ok()
        .and_then(|rows| rows.into_iter().next())
}

fn query_proposals(kb: &KbStore, include_resolved: bool) -> Result<Vec<KbGroomProposal>, UiError> {
    let sql = if include_resolved {
        "SELECT id,kind,status,title,summary,payload_json,created_ms,updated_ms,resolved_ms FROM kbg_groom_proposals ORDER BY CASE WHEN status='pending' THEN 0 ELSE 1 END, updated_ms DESC LIMIT 128"
    } else {
        "SELECT id,kind,status,title,summary,payload_json,created_ms,updated_ms,resolved_ms FROM kbg_groom_proposals WHERE status='pending' ORDER BY updated_ms DESC LIMIT 128"
    };
    kb.storage_reader()
        .query(|db| {
            db.query_map(sql, [], |r| {
                let raw_payload: String = r.get(5)?;
                Ok(KbGroomProposal {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    status: r.get(2)?,
                    title: r.get(3)?,
                    summary: r.get(4)?,
                    payload: serde_json::from_str(&raw_payload).unwrap_or(Value::Null),
                    created_ms: r.get(6)?,
                    updated_ms: r.get(7)?,
                    resolved_ms: r.get(8)?,
                })
            })
        })
        .map_err(|_| error("kb_storage_error", "读取知识库治理建议失败。"))
}

fn count_proposals(kb: &KbStore) -> (u32, u32) {
    kb.storage_reader()
        .query(|db| {
            let pending: i64 = db.query_row("SELECT COUNT(*) FROM kbg_groom_proposals WHERE status='pending'", [], |r| r.get(0))?;
            let total: i64 = db.query_row("SELECT COUNT(*) FROM kbg_groom_proposals", [], |r| r.get(0))?;
            Ok((pending as u32, total as u32))
        })
        .unwrap_or((0, 0))
}

fn harness_display_name(harness_id: &str) -> &'static str {
    match harness_id {
        "pi" => "Pi CLI",
        "hermes" => "Hermes",
        "codex" => "Codex",
        "agy" => "AGY",
        _ => "外部代理",
    }
}

impl DesktopRoot {
    pub(crate) fn list_kb_groom_proposals_impl(
        &self,
        include_resolved: bool,
    ) -> Result<KbGroomSnapshot, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error("memory_disabled", "请先开启本机工作记忆后再查看知识库治理建议。"));
        }
        let proposals = query_proposals(&self.kb, include_resolved)?;
        let (pending_count, total_count) = count_proposals(&self.kb);
        let last_run_ms = read_groom_state(&self.kb, "watermark").map(|(_, ts)| ts);
        let deep_model_hint = self.detect_deep_model_hint();
        Ok(KbGroomSnapshot {
            pending_count,
            total_count,
            last_run_ms,
            deep_model_hint,
            proposals,
        })
    }

    pub(crate) fn run_kb_grooming_impl(
        &self,
        deep: bool,
        force: bool,
    ) -> Result<KbGroomRunResult, UiError> {
        self.run_kb_grooming_with_deep_invoker(deep, force, None)
    }

    fn external_harness_memory_allowed(&self, model_provider: &str) -> bool {
        !self.controls.blocked()
            && self.profile.memory_allowed(Stage::QueryDisplay)
            && crate::desktop_agent::allowed(&self.profile, model_provider)
            && crate::agent_background::allowed(&self.profile, model_provider)
    }

    pub(crate) fn detect_deep_model_hint(&self) -> Option<String> {
        if let Ok((settings, _, _)) = self.llm.snapshot()
            && let Some(choice) = settings.choice
            && self.llm.runtime().is_ok()
            && crate::desktop_pi::memory_access(&self.profile, &self.llm)
        {
            let m = choice.model.trim();
            return Some(if m.is_empty() {
                "内置模型".into()
            } else {
                format!("内置模型 ({m})")
            });
        }
        if let Ok(guard) = self.agent.lock()
            && let Some(rt) = guard.as_ref()
            && self.external_harness_memory_allowed(&rt.backend.model_provider)
        {
            let name = harness_display_name(rt.harness_id);
            let m = rt.backend.model.trim();
            return Some(if m.is_empty() {
                name.into()
            } else {
                format!("{name} ({m})")
            });
        }
        #[cfg(test)]
        if let Ok(guard) = self.test_external_readonly.lock()
            && let Some(mock) = guard.as_ref()
            && self.external_harness_memory_allowed(&mock.model_provider)
        {
            let name = harness_display_name(mock.harness_id);
            let m = mock.model.trim();
            return Some(if m.is_empty() {
                name.into()
            } else {
                format!("{name} ({m})")
            });
        }
        None
    }

    pub(crate) fn complete_readonly_json_via_active_model(
        &self,
        prompt: &str,
        timeout: std::time::Duration,
    ) -> Result<(String, String, bool), String> {
        if self.controls.blocked() {
            return Err("系统已暂停，已取消深度模型调用".into());
        }
        let direct_ready = self
            .llm
            .snapshot()
            .ok()
            .is_some_and(|(s, _, _)| s.choice.is_some())
            && self.llm.runtime().is_ok();
        if direct_ready {
            if !crate::desktop_pi::memory_access(&self.profile, &self.llm) {
                return Err("未开启外发记忆授权，已自动回退为本地规则梳理".into());
            }
            let cap = timeout.min(std::time::Duration::from_secs(45));
            let raw = self.llm.complete_text_readonly(prompt, cap, &self.controls.signal)?;
            return Ok((raw, "内置模型".into(), false));
        }
        let ext = self.agent.lock().ok().and_then(|g| {
            g.as_ref()
                .map(|r| (r.harness_id, r.backend.model_provider.clone(), r.transport.clone()))
        });
        if let Some((harness_id, provider, transport)) = ext {
            let name = harness_display_name(harness_id);
            if !self.external_harness_memory_allowed(&provider) {
                return Err(format!("当前外部代理（{name}）未开启记忆读取授权，已自动回退为本地规则梳理"));
            }
            let cap = timeout.min(std::time::Duration::from_secs(60));
            let raw = transport.invoke_readonly_json(prompt, cap, &self.controls.signal)?;
            return Ok((raw, name.into(), true));
        }
        #[cfg(test)]
        {
            let mock = self.test_external_readonly.lock().ok().and_then(|g| {
                g.as_ref().map(|m| (m.harness_id, m.model_provider.clone(), m.invoker.clone()))
            });
            if let Some((harness_id, provider, invoker)) = mock {
                let name = harness_display_name(harness_id);
                if !self.external_harness_memory_allowed(&provider) {
                    return Err(format!("当前外部代理（{name}）未开启记忆读取授权，已自动回退为本地规则梳理"));
                }
                if self.controls.blocked() {
                    return Err("系统已暂停，已取消深度模型调用".into());
                }
                let raw = invoker(prompt)?;
                return Ok((raw, name.into(), true));
            }
        }
        Err("尚未配置深度模型或已授权的外部代理".into())
    }

    pub(crate) fn run_kb_grooming_with_deep_invoker(
        &self,
        deep: bool,
        force: bool,
        invoker: Option<&deep::DeepGroomInvoker<'_>>,
    ) -> Result<KbGroomRunResult, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) || !self.profile.memory_allowed(Stage::Persist) {
            return Err(error("memory_disabled", "请先开启本机工作记忆后再运行知识库增量梳理。"));
        }
        let wm = compute_watermark(&self.kb)?;
        let prev_wm = read_groom_state(&self.kb, "watermark").map(|(v, _)| v);
        if !force && !deep && prev_wm.as_deref() == Some(wm.as_str()) {
            let proposals = query_proposals(&self.kb, false)?;
            let (pending_count, _) = count_proposals(&self.kb);
            return Ok(KbGroomRunResult {
                created_count: 0,
                pending_count,
                skipped_by_watermark: true,
                used_deep_model: false,
                deep_note: None,
                summary: format!("知识库自上次梳理后无新增变更，当前有 {pending_count} 条待确认建议。"),
                proposals,
            });
        }
        let overrides = self.kb.list_overrides()?;
        let archives = self.kb.list_archives()?;
        let raw_nodes = self.kb.list_nodes(false)?;
        let mut created_ms_map: BTreeMap<String, i64> = BTreeMap::new();
        let mut updated_ms_map: BTreeMap<String, i64> = BTreeMap::new();
        for n in &raw_nodes {
            created_ms_map.insert(n.id.clone(), n.created_ms);
            updated_ms_map.insert(n.id.clone(), n.updated_ms);
        }
        let graph_snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::Active,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let active_nodes = graph_snap.nodes;
        let active_edges = graph_snap.edges;
        let active_tl: Vec<StoredTimelineEntry> = self
            .kb
            .list_timeline_entries(false)?
            .into_iter()
            .filter(|e| !e.deleted && e.entry_type != "tombstone" && !archives.get(&("timeline".into(), e.id.to_string())).is_some_and(|a| a.archived))
            .collect();
        let (corpus_sections, scanned_source_keys) = self.collect_groom_corpus(&archives, &overrides);
        let mut drafts = detect_value_conflicts(&active_nodes, &updated_ms_map, &active_tl, &corpus_sections, &scanned_source_keys);
        drafts.extend(detect_entity_duplicates(&active_nodes, &active_edges, &created_ms_map));
        drafts.extend(detect_outdated_decisions(&active_nodes, &updated_ms_map, &active_tl, &corpus_sections, &archives, &scanned_source_keys));
        let ts = now_ms();
        let mut created = 0u32;
        self.kb.commit_kbg("run_kb_grooming", &(&wm, drafts.len()), |tx| {
            for d in &drafts {
                let id = format!("groom-{}", RunId::new());
                let payload_json = serde_json::to_string(&d.payload).unwrap_or_else(|_| "{}".into());
                let changed = tx.execute(
                    "INSERT OR IGNORE INTO kbg_groom_proposals(id,kind,status,title,summary,payload_json,fingerprint,created_ms,updated_ms,resolved_ms)
                     VALUES(?1,?2,'pending',?3,?4,?5,?6,?7,?7,NULL)",
                    memoweave_storage::rusqlite::params![id, d.kind, d.title, d.summary, payload_json, d.fingerprint, ts],
                )?;
                created += changed as u32;
            }
            tx.execute(
                "INSERT INTO kbg_groom_state(key,value,updated_ms) VALUES('watermark',?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_ms=excluded.updated_ms",
                memoweave_storage::rusqlite::params![wm, ts],
            )?;
            Ok(json!({"created": created}))
        })?;
        let (used_deep_model, deep_note, deep_created) = if deep {
            if let Some(prompt) = deep::build_deep_groom_prompt(&active_nodes, &active_tl) {
                let raw_res = match invoker {
                    Some(f) => f(&prompt).map(|raw| (raw, "内置模型".to_owned(), false)),
                    None => self.complete_readonly_json_via_active_model(
                        &prompt,
                        std::time::Duration::from_secs(60),
                    ),
                };
                match raw_res.and_then(|(raw, label, via_ext)| {
                    deep::parse_deep_groom_proposals(&raw).map(|d| (d, label, via_ext))
                }) {
                    Ok((deep_drafts, label, via_ext)) => {
                        let mut dc = 0u32;
                        if !deep_drafts.is_empty() {
                            let _ = self.kb.commit_kbg(
                                "run_kb_grooming_deep",
                                &(&wm, deep_drafts.len()),
                                |tx| {
                                    for d in &deep_drafts {
                                        let id = format!("groom-{}", RunId::new());
                                        let payload_json = serde_json::to_string(&d.payload)
                                            .unwrap_or_else(|_| "{}".into());
                                        let changed = tx.execute(
                                            "INSERT OR IGNORE INTO kbg_groom_proposals(id,kind,status,title,summary,payload_json,fingerprint,created_ms,updated_ms,resolved_ms)
                                             VALUES(?1,?2,'pending',?3,?4,?5,?6,?7,?7,NULL)",
                                            memoweave_storage::rusqlite::params![id, d.kind, d.title, d.summary, payload_json, d.fingerprint, ts],
                                        )?;
                                        dc += changed as u32;
                                    }
                                    Ok(json!({"deep_created": dc}))
                                },
                            );
                        }
                        let note = if via_ext {
                            format!("已通过当前外部代理（{label}）完成深度语义梳理，新发现 {dc} 条建议。")
                        } else {
                            format!("已结合当前模型完成深度语义梳理，新发现 {dc} 条建议。")
                        };
                        (true, Some(note), dc)
                    }
                    Err(reason) => (
                        false,
                        Some(format!("已完成确定性本地规则梳理（深度模型未启用或已自动回退：{reason}）。")),
                        0u32,
                    ),
                }
            } else {
                (
                    false,
                    Some("当前知识库无可梳理的活跃条目，已跳过深度模型调用。".into()),
                    0u32,
                )
            }
        } else {
            (false, None, 0u32)
        };
        let total_created = created + deep_created;
        let proposals = query_proposals(&self.kb, false)?;
        let (pending_count, _) = count_proposals(&self.kb);
        Ok(KbGroomRunResult {
            created_count: total_created,
            pending_count,
            skipped_by_watermark: false,
            used_deep_model,
            deep_note,
            summary: format!("增量梳理完成：新发现 {total_created} 条建议，当前共 {pending_count} 条待确认。"),
            proposals,
        })
    }

    pub(crate) fn resolve_kb_groom_proposal_impl(
        &self,
        proposal_id: &str,
        action: &str,
    ) -> Result<(KbGroomProposal, u32), UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error("memory_disabled", "请先开启本机工作记忆后再处理知识库建议。"));
        }
        let act = action.trim().to_ascii_lowercase();
        if !matches!(act.as_str(), "accept" | "dismiss" | "merge" | "supersede") {
            return Err(error("invalid_request", "不支持的治理处理动作（仅支持 accept / merge / supersede / dismiss）。"));
        }
        let mut proposal = query_proposals(&self.kb, true)?
            .into_iter()
            .find(|p| p.id == proposal_id)
            .ok_or_else(|| error("not_found", "未找到对应的知识库治理建议。"))?;
        let new_status = match act.as_str() {
            "dismiss" => "dismissed",
            "merge" => {
                self.apply_groom_merge(&proposal.payload)?;
                self.attach_groom_proposal_to_undo(&proposal.id);
                "merged"
            }
            "supersede" => {
                self.apply_groom_supersede(&proposal.payload)?;
                "superseded"
            }
            "accept" => {
                match proposal.kind.as_str() {
                    "entity_duplicate" => {
                        self.apply_groom_merge(&proposal.payload)?;
                        self.attach_groom_proposal_to_undo(&proposal.id);
                    }
                    "outdated_decision" => self.apply_groom_supersede(&proposal.payload)?,
                    "value_conflict" => self.apply_groom_value_accept(&proposal.payload)?,
                    _ => {}
                }
                "accepted"
            }
            _ => unreachable!(),
        };
        let ts = now_ms();
        self.kb.commit_kbg("resolve_groom_proposal", &(proposal_id, new_status), |tx| {
            tx.execute(
                "UPDATE kbg_groom_proposals SET status=?2, updated_ms=?3, resolved_ms=?3 WHERE id=?1",
                memoweave_storage::rusqlite::params![proposal_id, new_status, ts],
            )?;
            Ok(json!({"id": proposal_id, "status": new_status}))
        })?;
        proposal.status = new_status.into();
        proposal.updated_ms = ts;
        proposal.resolved_ms = Some(ts);
        let (pending_count, _) = count_proposals(&self.kb);
        Ok((proposal, pending_count))
    }

    fn collect_groom_corpus(
        &self,
        archives: &BTreeMap<(String, String), StoredArchive>,
        overrides: &BTreeMap<String, StoredNodeOverride>,
    ) -> (Vec<CorpusSection>, BTreeSet<String>) {
        let mut sections = Vec::new();
        let mut seen_keys = BTreeSet::new();
        let is_active_source = |key: &str| {
            let nid = format!("source:{key}");
            !archives.get(&("node".into(), nid.clone())).is_some_and(|a| a.archived)
                && !overrides.get(&nid).is_some_and(|o| o.deleted)
        };
        let source_ts = |src: &memoweave_domain::SourceRef| -> (String, i64) {
            self.modules
                .sources
                .current(src, &UseScope::LongTerm)
                .ok()
                .map(|rec| {
                    let ms = match &rec.time.occurred {
                        OccurrenceTime::Known { at } => at.utc.timestamp_millis(),
                        OccurrenceTime::Interval { range } => range.start.utc.timestamp_millis(),
                        OccurrenceTime::Unknown { .. } => {
                            let now = now_ms();
                            let mtime_raw = self
                                .modules
                                .sources
                                .imported_modified_at(&rec.source)
                                .map(|m| m.utc.timestamp_millis());
                            crate::folder_organizer::effective_file_work_ms(
                                mtime_raw,
                                &rec.display_name,
                                &rec.display_name,
                                now,
                            )
                            .unwrap_or_else(|| rec.time.captured_at.utc.timestamp_millis())
                        }
                    };
                    (format_ms_date(ms), ms)
                })
                .unwrap_or_else(|| (format_ms_date(now_ms()), now_ms()))
        };
        for (src, display_name, body) in self.readable_imported_docs().into_iter().take(64) {
            let key = src.idempotency_key();
            if !is_active_source(&key) || !seen_keys.insert(key.clone()) {
                continue;
            }
            let (d, ms) = source_ts(&src);
            let clipped: String = body.chars().take(16_000).collect();
            sections.extend(split_corpus_sections(&key, &display_name, &clipped, &d, ms));
        }
        if let Ok(cat) = self.modules.sources.long_term_text_catalog(96, 1024, 4 << 20, || true) {
            for r in cat.references {
                let key = r.source.idempotency_key();
                if !is_active_source(&key) || !seen_keys.insert(key.clone()) {
                    continue;
                }
                let Ok(rec) = self.modules.sources.current(&r.source, &UseScope::LongTerm) else {
                    continue;
                };
                if rec.use_scope != UseScope::LongTerm {
                    continue;
                }
                let Ok(view) = self.modules.sources.view(&r.source, &UseScope::LongTerm) else {
                    continue;
                };
                let body: String = view.units.iter().map(|u| u.text.as_str()).collect::<Vec<_>>().join("\n");
                if body.trim().is_empty() {
                    continue;
                }
                let (d, ms) = source_ts(&r.source);
                let clipped: String = body.chars().take(16_000).collect();
                sections.extend(split_corpus_sections(&key, &rec.display_name, &clipped, &d, ms));
            }
        }
        (sections, seen_keys)
    }

    fn apply_groom_merge(&self, payload: &Value) -> Result<(), UiError> {
        let keep_id = payload.get("keep_id").and_then(Value::as_str).unwrap_or("").trim();
        let merge_ids: Vec<String> = payload
            .get("merge_ids")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default();
        if !keep_id.is_empty() && !merge_ids.is_empty() {
            let _ = self.kb_merge_nodes_impl(keep_id, &merge_ids)?;
        }
        Ok(())
    }

    fn apply_groom_supersede(&self, payload: &Value) -> Result<(), UiError> {
        let older_kind = payload.get("older_kind").and_then(Value::as_str).unwrap_or("node");
        let older_id = payload.get("older_id").and_then(Value::as_str).unwrap_or("").trim();
        let newer_kind = payload.get("newer_kind").and_then(Value::as_str).unwrap_or("");
        let newer_id = payload.get("newer_id").and_then(Value::as_str).unwrap_or("").trim();
        if !older_id.is_empty() {
            let target = KbArchiveTarget { target_kind: older_kind.to_owned(), target_id: older_id.to_owned() };
            self.kb.set_archive(&[target], true, Some("superseded"), Some("已被更新决策替代"))?;
            // Evolve KG decision lineage cleanly when both older and newer decisions are KG nodes.
            if older_kind == "node"
                && newer_kind == "node"
                && !newer_id.is_empty()
                && newer_id != older_id
            {
                let ts = now_ms();
                let eid = format!(
                    "kb-edge:groom-supersedes:{}",
                    &fp(&format!("{newer_id}->{older_id}"))[..16]
                );
                let _ = self.kb.upsert_edge(&StoredKbEdge {
                    id: eid,
                    from_id: newer_id.to_owned(),
                    to_id: older_id.to_owned(),
                    relation: "supersedes".into(),
                    relation_label: "替代".into(),
                    note: Some("治理确认新决策替代旧决策".into()),
                    origin: "curated".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts,
                    deleted: false,
                });
            }
        }
        Ok(())
    }

    fn apply_groom_value_accept(&self, payload: &Value) -> Result<(), UiError> {
        let Some(node_id) = payload.get("target_node_id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            return Ok(());
        };
        let field = payload.get("field").and_then(Value::as_str).unwrap_or("");
        let field_lbl = payload.get("field_label").and_then(Value::as_str).unwrap_or("属性");
        let new_val = payload.get("new_value").and_then(Value::as_str).unwrap_or("");
        let old_val = payload.get("old_value").and_then(Value::as_str).unwrap_or("");
        let note = format!("已确认最新{field_lbl}：{new_val}（原记录：{old_val}）。");
        let ts = now_ms();
        if let Some(mut node) = self.kb.get_node(node_id)? {
            if !node.summary.contains(&note) {
                if !node.summary.trim().is_empty() {
                    node.summary.push(' ');
                }
                node.summary.push_str(&note);
            }
            node.updated_ms = ts;
            self.kb.upsert_node(&node)?;
        } else {
            let mut ov = self.kb.list_overrides()?.remove(node_id).unwrap_or_else(|| StoredNodeOverride {
                node_id: node_id.to_owned(),
                ..Default::default()
            });
            let mut sum = ov.summary.unwrap_or_default();
            if !sum.contains(&note) {
                if !sum.trim().is_empty() { sum.push(' '); }
                sum.push_str(&note);
            }
            ov.summary = Some(sum);
            ov.updated_ms = ts;
            self.kb.upsert_override(&ov)?;
        }
        // Safe automatic KG evolution: when two distinct active nodes disagreed and user accepts
        // the newer value, link `supersedes` (`target_node_id -> old_node_id`) for lineage auditability.
        if let Some(old_nid) = payload
            .get("old_node_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != node_id)
        {
            let eid = format!(
                "kb-edge:groom-supersedes:{}",
                &fp(&format!("{node_id}->{old_nid}"))[..16]
            );
            let _ = self.kb.upsert_edge(&StoredKbEdge {
                id: eid,
                from_id: node_id.to_owned(),
                to_id: old_nid.to_owned(),
                relation: "supersedes".into(),
                relation_label: "替代".into(),
                note: Some(format!("治理确认最新{field_lbl}：{new_val}")),
                origin: "curated".into(),
                evidence_ids: vec![],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            });
        }
        // Safe automatic KG evolution: on accepted `owner` update, link ONLY when there is a
        // strictly unique, unambiguous active `person` node matching `new_val` (zero homonym risk).
        let clean_owner = new_val.trim();
        if field == "owner" && clean_owner.chars().count() >= 2 {
            let archives = self.kb.list_archives().unwrap_or_default();
            let merges = self.kb.list_merges().unwrap_or_default();
            let overrides = self.kb.list_overrides().unwrap_or_default();
            let person_nodes = self
                .kb
                .list_active_nodes_by_kind(&["person"], 256)
                .unwrap_or_default();
            let mut matched_ids: Vec<String> = Vec::new();
            for p in person_nodes {
                let canon_id = KbStore::resolve_merge_target(&merges, &p.id);
                if canon_id != p.id
                    || archives
                        .get(&("node".into(), p.id.clone()))
                        .is_some_and(|a| a.archived)
                    || overrides.get(&p.id).is_some_and(|o| o.deleted)
                {
                    continue;
                }
                let eff_title = overrides
                    .get(&p.id)
                    .and_then(|o| o.title.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&p.title);
                let eff_aliases = overrides
                    .get(&p.id)
                    .and_then(|o| o.aliases.as_deref())
                    .unwrap_or(&p.aliases);
                let aliases = crate::kb_context::dedup_resolver::extract_bilingual_aliases(
                    eff_title,
                    eff_aliases,
                );
                if aliases.iter().any(|a| a.eq_ignore_ascii_case(clean_owner))
                    && !matched_ids.contains(&p.id)
                {
                    matched_ids.push(p.id);
                }
            }
            if matched_ids.len() == 1 {
                let pid = &matched_ids[0];
                if pid != node_id {
                    let eid = format!(
                        "kb-edge:groom-owner:{}",
                        &fp(&format!("{pid}->{node_id}"))[..16]
                    );
                    let _ = self.kb.upsert_edge(&StoredKbEdge {
                        id: eid,
                        from_id: pid.clone(),
                        to_id: node_id.to_owned(),
                        relation: "owner".into(),
                        relation_label: "负责".into(),
                        note: Some(format!("治理确认最新负责人：{clean_owner}")),
                        origin: "curated".into(),
                        evidence_ids: vec![],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest, KbCreateNodeInput, KbCreateTimelineEntryInput};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
        root.handle(&IpcRequest { schema_version: 1, request_id: RunId::new(), action }).unwrap()
    }

    fn open_root() -> (tempfile::TempDir, std::sync::Arc<DesktopRoot>) {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = ask(&root, DesktopAction::GetMemorySettings {}) else { panic!() };
        let _ = ask(&root, DesktopAction::SetMemorySettings { enabled: true, expected_policy: settings.policy_revision });
        (dir, root)
    }

    #[test]
    fn grooming_detects_all_three_classes_debounces_and_persists_resolutions() {
        let (_dir, root) = open_root();
        // 1. Project node with old budget 120万 + newer timeline entry updating budget to 180万 (value_conflict)
        let DesktopView::KbNodeSaved { node: proj } = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(), title: "灯塔计划".into(),
                summary: "灯塔计划初始预算120万，负责人陈明。".into(),
                tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
            },
        }) else { panic!() };
        let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "decision".into(), title: "灯塔计划预算调整决策".into(),
                body: "经财务核准，灯塔计划预算调整为180万元，负责人变更为林知微。".into(),
                occurred_date: "2026-12-10".into(), occurred_time: "15:00".into(),
                tags: vec![], project_id: Some(proj.id.clone()), person_ids: vec![], todo_status: None,
            },
        });
        // 2. Phonetic duplicate person nodes: 林知微 vs 林芝威 (entity_duplicate)
        let _ = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(), title: "林知微".into(), summary: "灯塔计划架构负责人".into(),
                tags: vec![], aliases: vec![], project_id: None, role: Some("架构师".into()), identity: None, evidence_ids: vec![],
            },
        });
        let _ = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(), title: "林芝威".into(), summary: "会议记录语音转写同音人名".into(),
                tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
            },
        });
        // 3. Earlier vs newer dated decision on same project (outdated_decision)
        let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "decision".into(), title: "灯塔计划一期存储选型决策".into(),
                body: "灯塔计划先采用单机存储方案。".into(),
                occurred_date: "2026-10-05".into(), occurred_time: "10:00".into(),
                tags: vec![], project_id: Some(proj.id.clone()), person_ids: vec![], todo_status: None,
            },
        });
        let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "decision".into(), title: "灯塔计划新版存储选型决策".into(),
                body: "灯塔计划存储方案改为分布式多活架构，废止原单机方案。".into(),
                occurred_date: "2026-12-12".into(), occurred_time: "16:00".into(),
                tags: vec![], project_id: Some(proj.id.clone()), person_ids: vec![], todo_status: None,
            },
        });

        // Run deterministic 0-API-cost grooming
        let DesktopView::KbGroomRunResult { result: r1 } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: false }) else { panic!() };
        assert!(!r1.skipped_by_watermark);
        assert!(!r1.used_deep_model);
        let kinds: BTreeSet<&str> = r1.proposals.iter().map(|p| p.kind.as_str()).collect();
        assert!(kinds.contains("value_conflict"), "missing value_conflict in {kinds:?}");
        assert!(kinds.contains("entity_duplicate"), "missing entity_duplicate in {kinds:?}");
        assert!(kinds.contains("outdated_decision"), "missing outdated_decision in {kinds:?}");

        // Second run without KB changes is debounced by watermark!
        let DesktopView::KbGroomRunResult { result: r2 } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: false }) else { panic!() };
        assert!(r2.skipped_by_watermark);
        assert_eq!(r2.created_count, 0);

        // Optional deep=true gracefully falls back to deterministic without error
        let DesktopView::KbGroomRunResult { result: r_deep } =
            ask(&root, DesktopAction::RunKbGrooming { deep: true, force: false }) else { panic!() };
        assert!(!r_deep.used_deep_model);
        assert!(r_deep.deep_note.is_some());

        // Resolve each class: accept value_conflict, merge entity_duplicate, supersede outdated_decision
        let vc = r1.proposals.iter().find(|p| p.kind == "value_conflict").unwrap().clone();
        let dup = r1.proposals.iter().find(|p| p.kind == "entity_duplicate").unwrap().clone();
        let out = r1.proposals.iter().find(|p| p.kind == "outdated_decision").unwrap().clone();

        let DesktopView::KbGroomProposalResolved { proposal: p_vc, .. } = ask(&root, DesktopAction::ResolveKbGroomProposal {
            proposal_id: vc.id.clone(), action: "accept".into(),
        }) else { panic!() };
        assert_eq!(p_vc.status, "accepted");
        let updated_proj = root.kb.get_node(&proj.id).unwrap().unwrap();
        assert!(updated_proj.summary.contains("已确认最新"));

        let DesktopView::KbGroomProposalResolved { proposal: p_dup, .. } = ask(&root, DesktopAction::ResolveKbGroomProposal {
            proposal_id: dup.id.clone(), action: "merge".into(),
        }) else { panic!() };
        assert_eq!(p_dup.status, "merged");

        let DesktopView::KbGroomProposalResolved { proposal: p_out, .. } = ask(&root, DesktopAction::ResolveKbGroomProposal {
            proposal_id: out.id.clone(), action: "supersede".into(),
        }) else { panic!() };
        assert_eq!(p_out.status, "superseded");
        let older_id = out.payload["older_id"].as_str().unwrap();
        let older_kind = out.payload["older_kind"].as_str().unwrap();
        let arch = root.kb.list_archives().unwrap();
        assert!(arch.get(&(older_kind.into(), older_id.into())).is_some_and(|a| a.archived));

        // Dismiss any remaining pending proposal and verify force-rerunning NEVER resurrects resolved proposals
        let DesktopView::KbGroomProposals { snapshot: before_dismiss } =
            ask(&root, DesktopAction::ListKbGroomProposals { include_resolved: false }) else { panic!() };
        for rem in before_dismiss.proposals {
            let DesktopView::KbGroomProposalResolved { proposal: pd, .. } = ask(&root, DesktopAction::ResolveKbGroomProposal {
                proposal_id: rem.id, action: "dismiss".into(),
            }) else { panic!() };
            assert_eq!(pd.status, "dismissed");
        }
        let DesktopView::KbGroomRunResult { result: r3 } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true }) else { panic!() };
        assert_eq!(r3.pending_count, 0);
        let DesktopView::KbGroomProposals { snapshot: all_snap } =
            ask(&root, DesktopAction::ListKbGroomProposals { include_resolved: true }) else { panic!() };
        assert!(all_snap.total_count >= 3);
        assert_eq!(all_snap.pending_count, 0);
    }

    #[test]
    fn r30_disambiguated_homonyms_never_flagged_in_curation_or_grooming() {
        let (_dir, root) = open_root();
        let _ = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(), title: "王主任".into(), summary: "负责灯塔计划资金审批".into(),
                tags: vec![], aliases: vec![], project_id: None, role: Some("资金审批".into()),
                identity: Some("财务部，工号 FIN-102".into()), evidence_ids: vec![],
            },
        });
        let _ = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(), title: "王主任".into(), summary: "负责青禾项目架构评审".into(),
                tags: vec![], aliases: vec![], project_id: None, role: Some("架构评审".into()),
                identity: Some("研发部，工号 RD-208".into()), evidence_ids: vec![],
            },
        });
        let DesktopView::KbGraph { snapshot } = ask(&root, DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        }) else { panic!() };
        assert_eq!(crate::desktop_root::kb_curation::detect_duplicate_groups(&snapshot.nodes).len(), 0);
        let DesktopView::KbGroomRunResult { result } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true }) else { panic!() };
        assert!(result.proposals.iter().all(|p| p.kind != "entity_duplicate"), "{:?}", result.proposals);
    }

    #[test]
    fn r31_conflict_subjects_strip_leading_chinese_particles() {
        let (_dir, root) = open_root();
        let _ = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(), title: "灯塔计划".into(),
                summary: "灯塔计划原定 2026-05-10 的上线截止，后改为 2026-05-20 截止。".into(),
                tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
            },
        });
        let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "meeting".into(), title: "的上线评审更新".into(),
                body: "经讨论，的上线评审延期至 2026-06-01；将灯塔计划截止日期调整至 2026-06-05。".into(),
                occurred_date: "2026-05-15".into(), occurred_time: "10:00".into(),
                tags: vec![], project_id: None, person_ids: vec![], todo_status: None,
            },
        });
        let DesktopView::KbGroomRunResult { result } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true }) else { panic!() };
        let bad_starts = ['的', '在', '与', '和', '把', '将', '对'];
        for p in &result.proposals {
            assert!(
                !p.title.starts_with(bad_starts),
                "proposal title must not start with leading Chinese particle: {}",
                p.title
            );
        }
    }

    #[test]
    fn r33_deep_grooming_persists_dedupes_mock_llm_proposals_and_falls_back_gracefully() {
        let (_dir, root) = open_root();
        let DesktopView::KbNodeSaved { node: proj } = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "星汉出海战略".into(),
                summary: "市场团队纪要指出将全员进军欧洲市场并暂停东南亚投入。".into(),
                tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
            },
        }) else { panic!() };
        let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "meeting".into(),
                title: "产品研发季度对齐会".into(),
                body: "研发团队已把下季度全部人力优先排期至新加坡本地化版本。".into(),
                occurred_date: "2026-12-15".into(), occurred_time: "14:00".into(),
                tags: vec![], project_id: Some(proj.id.clone()), person_ids: vec![], todo_status: None,
            },
        });
        let mock_resp = format!(
            "```json\n{{\"proposals\": [{{\"kind\": \"value_conflict\", \"title\": \"星汉出海战略区域优先级存在跨文档隐含矛盾\", \"summary\": \"市场纪要称暂停东南亚投入并转战欧洲，而研发对齐会已将全部人力排期至新加坡本地化。\", \"payload\": {{\"target_node_id\": \"{}\", \"field_label\": \"目标区域\", \"old_value\": \"欧洲市场\", \"new_value\": \"新加坡本地化\"}}}}, {{\"kind\": \"invalid_kind\", \"title\": \"应被忽略\", \"summary\": \"非法类型\"}}]}}\n```",
            proj.id
        );
        let prompt_seen = std::sync::Mutex::new(String::new());
        let ok_invoker = |prompt: &str| -> Result<String, String> {
            *prompt_seen.lock().unwrap() = prompt.to_owned();
            Ok(mock_resp.clone())
        };
        let r1 = root
            .run_kb_grooming_with_deep_invoker(true, true, Some(&ok_invoker))
            .unwrap();
        assert!(r1.used_deep_model);
        assert!(r1.deep_note.as_deref().unwrap().contains("新发现 1 条建议"));
        assert!(prompt_seen.lock().unwrap().chars().count() <= 10_000);
        assert!(r1.proposals.iter().any(|p| p.title.contains("跨文档隐含矛盾") && p.payload["source"] == "deep_model"));
        // Confirmed node was NOT auto-mutated!
        let untouched = root.kb.get_node(&proj.id).unwrap().unwrap();
        assert!(!untouched.summary.contains("已确认最新"));

        // Second identical deep run MUST deduplicate (0 new proposals created)!
        let r2 = root
            .run_kb_grooming_with_deep_invoker(true, true, Some(&ok_invoker))
            .unwrap();
        assert!(r2.used_deep_model);
        assert_eq!(r2.created_count, 0);
        assert!(r2.deep_note.as_deref().unwrap().contains("新发现 0 条建议"));

        // Invalid JSON / model error gracefully falls back with used_deep_model=false
        let bad_invoker = |_: &str| -> Result<String, String> { Ok("not valid json".into()) };
        let r_bad = root
            .run_kb_grooming_with_deep_invoker(true, true, Some(&bad_invoker))
            .unwrap();
        assert!(!r_bad.used_deep_model);
        assert!(r_bad.deep_note.is_some());

        // Default unconfigured runtime gracefully falls back without error
        let r_unconf = root.run_kb_grooming_impl(true, true).unwrap();
        assert!(!r_unconf.used_deep_model);
        assert!(r_unconf.deep_note.is_some());
    }

    fn grant_external_harness(root: &DesktopRoot, provider: &str, with_memory_read: bool) {
        use memoweave_policy::{Grant, Permission};
        let snap = root.profile.policy().snapshot().unwrap();
        let mut grants = snap.grants;
        grants.retain(|g| !g.external_providers.contains(provider));
        for (res, perm) in [
            (crate::desktop_agent::agent_resource(), Permission::Execution),
            (crate::desktop_agent::agent_resource(), Permission::Cloud),
            (crate::desktop_agent::question_resource(), Permission::Memory),
            (crate::desktop_agent::question_resource(), Permission::Cloud),
        ] {
            grants.push(Grant {
                id: memoweave_domain::GrantId::new(),
                permission: perm,
                resources: BTreeSet::from([res]),
                purposes: BTreeSet::from(["work_question".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: BTreeSet::from([provider.into()]),
                expires_at: None,
                revoked: false,
            });
        }
        root.profile.policy().replace_grants(snap.epochs.policy, grants, "test-ext").unwrap();
        let snap2 = root.profile.policy().snapshot().unwrap();
        let g2 = crate::agent_background::grants(snap2, with_memory_read.then_some(provider)).unwrap();
        let ep = root.profile.policy().cache_stamp().unwrap().epochs.policy;
        root.profile.policy().replace_grants(ep, g2, "test-ext-bg").unwrap();
    }

    #[test]
    fn r35_deep_grooming_uses_external_harness_readonly_fallback_and_respects_consent() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let (_dir, root) = open_root();
        let DesktopView::KbNodeSaved { node: proj } = ask(&root, DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(), title: "星云网关升级".into(),
                summary: "计划第三季度切换至新集群。".into(),
                tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
            },
        }) else { panic!() };
        let prov = "pi:google-antigravity";
        let calls = Arc::new(AtomicUsize::new(0));
        let c1 = calls.clone();
        let pid = proj.id.clone();
        *root.test_external_readonly.lock().unwrap() = Some(crate::desktop_root::TestExternalReadonly {
            harness_id: "pi", model_provider: prov.into(), model: "gemini-4-neon".into(),
            invoker: Arc::new(move |_| {
                c1.fetch_add(1, Ordering::AcqRel);
                Ok(format!(r#"{{"proposals":[{{"kind":"value_conflict","title":"星云网关排期隐含冲突","summary":"测试外部代理发现冲突","payload":{{"target_node_id":"{pid}","field_label":"排期","old_value":"Q3","new_value":"Q4"}}}}]}}"#))
            }),
        });
        // 1. Revoked memory_access -> hint None, fallback, 0 transport calls!
        grant_external_harness(&root, prov, false);
        let DesktopView::KbGroomProposals { snapshot: s0 } = ask(&root, DesktopAction::ListKbGroomProposals { include_resolved: false }) else { panic!() };
        assert_eq!(s0.deep_model_hint, None);
        let r0 = root.run_kb_grooming_impl(true, true).unwrap();
        assert!(!r0.used_deep_model);
        assert_eq!(calls.load(Ordering::Acquire), 0);
        // 2. Enabled memory_access -> hint names Pi CLI, deep succeeds!
        grant_external_harness(&root, prov, true);
        let DesktopView::KbGroomProposals { snapshot: s1 } = ask(&root, DesktopAction::ListKbGroomProposals { include_resolved: false }) else { panic!() };
        assert_eq!(s1.deep_model_hint.as_deref(), Some("Pi CLI (gemini-4-neon)"));
        let r1 = root.run_kb_grooming_impl(true, true).unwrap();
        assert!(r1.used_deep_model);
        assert!(r1.deep_note.as_deref().unwrap().contains("Pi CLI"));
        assert_eq!(calls.load(Ordering::Acquire), 1);
        // 3. Transport error -> graceful fallback (used_deep_model = false)
        *root.test_external_readonly.lock().unwrap() = Some(crate::desktop_root::TestExternalReadonly {
            harness_id: "pi", model_provider: prov.into(), model: "gemini-4-neon".into(),
            invoker: Arc::new(|_| Err("turn_timeout".into())),
        });
        let r_err = root.run_kb_grooming_impl(true, true).unwrap();
        assert!(!r_err.used_deep_model);
        assert!(r_err.deep_note.as_deref().unwrap().contains("turn_timeout"));
    }

    #[test]
    fn r72_grooming_validates_date_bounds_and_evolves_supersedes_and_unambiguous_owner_edges() {
        // 1. parse_any_date rejects non-adjacent year digits & out-of-range dates, skips "上个月"
        assert!(parse::parse_any_date("交付日期：3月2026年5日").is_none());
        assert!(parse::parse_any_date("交付日期：13月10日").is_none());
        assert!(parse::parse_any_date("交付日期：5月32日").is_none());
        assert_eq!(
            parse::parse_any_date("上个月评审过，5月18号上线").map(|(r, _)| r),
            Some("5月18日".to_owned())
        );

        let (_dir, root) = open_root();
        // 2. Node-to-node outdated_decision -> `supersede` creates `supersedes` edge in KG!
        let DesktopView::KbNodeSaved { node: dec_old } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "decision".into(),
                    title: "苍穹总线存储选型初版".into(),
                    summary: "苍穹总线采用单机MySQL方案。".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };
        std::thread::sleep(std::time::Duration::from_millis(5));
        let DesktopView::KbNodeSaved { node: dec_new } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "decision".into(),
                    title: "苍穹总线存储选型最新决议".into(),
                    summary: "苍穹总线存储方案改为TiDB集群，废止原单机方案。".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };

        // 3. Project owner value_conflict -> `accept` creates `owner` edge ONLY when person is unique!
        let DesktopView::KbNodeSaved { node: proj } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "玄鸟治理专项".into(),
                    summary: "玄鸟治理专项负责人陈明，当前负责推进。".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };
        let DesktopView::KbNodeSaved { node: p_lin } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "person".into(),
                    title: "林知微".into(),
                    summary: "治理负责人".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };
        let tomorrow_date = format_ms_date(now_ms() + 86_400_000);
        let _ = ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "decision".into(),
                    title: "玄鸟治理专项负责人变更".into(),
                    body: "经管理会确认，玄鸟治理专项负责人变更为林知微。".into(),
                    occurred_date: tomorrow_date.clone(),
                    occurred_time: "15:00".into(),
                    tags: vec![],
                    project_id: Some(proj.id.clone()),
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        );
        // Ambiguous homonym owner case: two 王主任 -> MUST NOT create owner edge!
        let DesktopView::KbNodeSaved { node: proj_hom } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "青禾审计专项".into(),
                    summary: "青禾审计专项负责人陈明。".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };
        let _ = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "person".into(),
                    title: "王主任".into(),
                    summary: "财务部".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: Some("财务部 FIN-101".into()),
                    evidence_ids: vec![],
                },
            },
        );
        let _ = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "person".into(),
                    title: "王主任".into(),
                    summary: "研发部".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: Some("研发部 RD-202".into()),
                    evidence_ids: vec![],
                },
            },
        );
        let _ = ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "decision".into(),
                    title: "青禾审计专项负责人变更".into(),
                    body: "青禾审计专项负责人变更为王主任。".into(),
                    occurred_date: tomorrow_date,
                    occurred_time: "15:00".into(),
                    tags: vec![],
                    project_id: Some(proj_hom.id.clone()),
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        );

        let DesktopView::KbGroomRunResult { result } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true })
        else {
            panic!()
        };
        let out_prop = result
            .proposals
            .iter()
            .find(|p| p.kind == "outdated_decision" && p.payload["older_id"] == dec_old.id)
            .expect("missing node-to-node outdated_decision proposal");
        let _ = ask(
            &root,
            DesktopAction::ResolveKbGroomProposal {
                proposal_id: out_prop.id.clone(),
                action: "supersede".into(),
            },
        );
        let edges_after_sup = root.kb.list_edges(false).unwrap();
        assert!(
            edges_after_sup.iter().any(|e| {
                e.relation == "supersedes" && e.from_id == dec_new.id && e.to_id == dec_old.id
            }),
            "supersede must create supersedes edge newer -> older: {edges_after_sup:?}"
        );

        let own_prop = result
            .proposals
            .iter()
            .find(|p| {
                p.kind == "value_conflict"
                    && p.payload["field"] == "owner"
                    && p.payload["new_value"] == "林知微"
            })
            .expect("missing unique owner conflict proposal");
        let _ = ask(
            &root,
            DesktopAction::ResolveKbGroomProposal {
                proposal_id: own_prop.id.clone(),
                action: "accept".into(),
            },
        );
        let hom_prop = result
            .proposals
            .iter()
            .find(|p| {
                p.kind == "value_conflict"
                    && p.payload["field"] == "owner"
                    && p.payload["new_value"] == "王主任"
            })
            .expect("missing homonym owner conflict proposal");
        let _ = ask(
            &root,
            DesktopAction::ResolveKbGroomProposal {
                proposal_id: hom_prop.id.clone(),
                action: "accept".into(),
            },
        );
        let edges_after_own = root.kb.list_edges(false).unwrap();
        assert!(
            edges_after_own.iter().any(|e| {
                e.relation == "owner" && e.from_id == p_lin.id && e.to_id == proj.id
            }),
            "accepting unique owner change must create owner edge 林知微 -> 玄鸟治理专项"
        );
        assert!(
            !edges_after_own
                .iter()
                .any(|e| e.relation == "owner" && e.to_id == proj_hom.id),
            "accepting ambiguous homonym 王主任 MUST NOT create an arbitrary owner edge"
        );
    }

    #[test]
    fn phase6_zero_budget_template_misfires_on_operational_amounts_and_obeys_emergency_stop() {
        let (_dir, root) = open_root();
        let DesktopView::KbNodeSaved { node: ops_proj } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "月度运营核算专项".into(),
                    summary: "月度运营核算专项记录：预算：调账金额 12500 元，退费金额 3400 元，开票金额 88 万元，账单金额 45000 元，赔付金额 1200 元，减免金额 960 元，回现费用 2.8 万元，结算金额 63 万元，交易金额 190 万元，扣款金额 480 元，违约金 1500 元，滞纳金 260 元，营收金额 520 万元，流水金额 780 万元，订单金额 6400 元，实收金额 490 万元，应收金额 510 万元。".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };
        let _ = ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "note".into(),
                    title: "月度运营核算专项下月对比".into(),
                    body: "月度运营核算专项：预算：调账金额 9800 元，退费金额 1100 元，开票金额 92 万元，账单金额 51000 元，赔付金额 600 元，减免金额 500 元，回现费用 1.9 万元，结算金额 71 万元，交易金额 210 万元，扣款金额 220 元，违约金 800 元，滞纳金 120 元，营收金额 560 万元，流水金额 830 万元，订单金额 7200 元，实收金额 540 万元，应收金额 555 万元；无单位阈值预算：300；占比预算：15%；人数预算：20人。".into(),
                    occurred_date: "2026-12-18".into(),
                    occurred_time: "10:00".into(),
                    tags: vec![],
                    project_id: Some(ops_proj.id.clone()),
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        );
        // Also add a TRUE budget change in a compound sentence containing an operational amount in a
        // separate clause (`，本月退费金额 3400 元`) to verify clause-bounded guard preserves real budgets!
        let DesktopView::KbNodeSaved { node: real_proj } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "星汉平台升级".into(),
                    summary: "星汉平台升级预算 120 万元，本月退费金额 3400 元。".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };
        let tomorrow_date = format_ms_date(now_ms() + 86_400_000);
        let _ = ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "decision".into(),
                    title: "星汉平台升级预算核准".into(),
                    body: "经评审，星汉平台升级核定费用调整为 165 万元，同期调账金额 9800 元。".into(),
                    occurred_date: tomorrow_date,
                    occurred_time: "14:00".into(),
                    tags: vec![],
                    project_id: Some(real_proj.id.clone()),
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        );

        let DesktopView::KbGroomRunResult { result } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true })
        else {
            panic!()
        };
        let false_ops_budgets: Vec<_> = result
            .proposals
            .iter()
            .filter(|p| {
                p.kind == "value_conflict"
                    && p.payload["field"] == "budget"
                    && p.title.contains("月度运营核算")
            })
            .collect();
        assert!(
            false_ops_budgets.is_empty(),
            "operational transaction amounts & unitless values MUST produce 0 budget conflicts: {false_ops_budgets:?}"
        );
        assert!(
            result.proposals.iter().any(|p| {
                p.kind == "value_conflict"
                    && p.payload["field"] == "budget"
                    && p.title.contains("星汉平台升级")
                    && p.payload["old_value"] == "120万元"
                    && p.payload["new_value"] == "165万元"
            }),
            "genuine explicit budget change must still be detected: {:?}",
            result.proposals
        );

        // Emergency Stop iron rule: when globally blocked, readonly deep model invocation aborts immediately!
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c1 = calls.clone();
        let prov = "pi:google-antigravity";
        *root.test_external_readonly.lock().unwrap() = Some(crate::desktop_root::TestExternalReadonly {
            harness_id: "pi",
            model_provider: prov.into(),
            model: "test-model".into(),
            invoker: std::sync::Arc::new(move |_| {
                c1.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                Ok(r#"{"proposals":[]}"#.into())
            }),
        });
        grant_external_harness(&root, prov, true);
        root.controls
            .signal
            .store(true, std::sync::atomic::Ordering::Release);
        let stopped_res =
            root.complete_readonly_json_via_active_model("test", std::time::Duration::from_secs(5));
        assert!(
            stopped_res.is_err(),
            "Emergency Stop must block deep grooming model call"
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::Acquire),
            0,
            "blocked Emergency Stop must execute 0 model calls"
        );
    }

    #[test]
    fn phase6_regression_yuan_compounds_id_prefixes_and_distinct_zh_person_names() {
        let (_dir, root) = open_root();
        // 1. Non-currency `元*` compounds (`元旦`/`元件`/`元年`) & ID prefixes (`单号`/`编号`) MUST NOT
        // trigger false `"预算金额"` value-conflict proposals.
        let DesktopView::KbNodeSaved { node: memo_proj } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "年度单号与元旦节点备忘".into(),
                    summary: "年度单号与元旦节点备忘：预算单号 1024 元旦前提交审批；预算：120元件，2026元年规划。".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!()
        };
        let _ = ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "meeting".into(),
                    title: "年度单号与元旦节点备忘复盘".into(),
                    body: "年度单号与元旦节点备忘：预算单号 2048 元旦前提交审批；预算：240元件，2027元年规划。".into(),
                    occurred_date: "2026-12-20".into(),
                    occurred_time: "14:00".into(),
                    tags: vec![],
                    project_id: Some(memo_proj.id.clone()),
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        );

        // 2. Distinct 3-char Han person names sharing surname + 1 given-name char MUST NEVER false-merge,
        // while true ASR homophones (`林知微` <-> `林芝威`) MUST still merge!
        for name in ["陈明远", "陈明峰", "周嘉宁", "周嘉航", "赵启明", "赵启华", "林志远", "林志峰"] {
            let _ = ask(
                &root,
                DesktopAction::KbCreateNode {
                    input: KbCreateNodeInput {
                        kind: "person".into(),
                        title: name.into(),
                        summary: format!("独立人员：{name}"),
                        tags: vec![],
                        aliases: vec![],
                        project_id: None,
                        role: None,
                        identity: None,
                        evidence_ids: vec![],
                    },
                },
            );
        }
        let _ = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "person".into(),
                    title: "林知微".into(),
                    summary: "系统架构师".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        );
        let _ = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "person".into(),
                    title: "林芝威".into(),
                    summary: "语音转写同音人名".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        );

        let DesktopView::KbGroomRunResult { result } =
            ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true })
        else {
            panic!()
        };
        let bad_budgets: Vec<_> = result
            .proposals
            .iter()
            .filter(|p| p.kind == "value_conflict" && p.payload["field"] == "budget")
            .collect();
        assert!(
            bad_budgets.is_empty(),
            "non-currency 元* compounds & ID prefixes MUST produce 0 budget proposals: {bad_budgets:?}"
        );
        let dup_proposals: Vec<_> = result
            .proposals
            .iter()
            .filter(|p| p.kind == "entity_duplicate")
            .collect();
        assert_eq!(
            dup_proposals.len(),
            1,
            "ONLY true homophone 林知微/林芝威 should merge; distinct 3-char Han person names MUST NOT merge: {dup_proposals:?}"
        );
        assert!(
            dup_proposals[0].title.contains("林知微") || dup_proposals[0].title.contains("林芝威"),
            "unexpected duplicate proposal: {:?}",
            dup_proposals[0]
        );
    }
}
