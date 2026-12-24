//! Track 15B: Actionable post-meeting summary closure (materialize to Timeline/Graph & AI/local refine).
use super::extract_deterministic_action_items;
use crate::{
    desktop_root::{DesktopRoot, kb_grooming::extract_json_object},
    kb_store::{StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms},
};
use memoweave_desktop::{DesktopView, KbArchiveMode, KbGraphQuery, PostMeetingSummary, UiError, error};
use memoweave_domain::{EntityId, RunId};
use std::collections::BTreeSet;

fn format_duration_zh(duration_sec: u64) -> String {
    let mins = duration_sec / 60;
    let secs = duration_sec % 60;
    if mins == 0 {
        format!("{secs} 秒")
    } else if secs == 0 {
        format!("{mins} 分钟")
    } else {
        format!("{mins} 分 {secs} 秒")
    }
}

fn format_meeting_body(s: &PostMeetingSummary) -> String {
    let mut out = format!("会议应用：{}（时长 {}，共 {} 条转写片段）", s.meeting_app, format_duration_zh(s.duration_sec), s.segment_count);
    if !s.speakers.is_empty() {
        out.push_str("\n参会人员：");
        out.push_str(&s.speakers.join("、"));
    }
    if !s.key_points.is_empty() {
        out.push_str("\n\n会议要点：");
        for (i, pt) in s.key_points.iter().enumerate() {
            out.push_str(&format!("\n{}. {}", i + 1, pt.trim()));
        }
    }
    if !s.action_items.is_empty() {
        out.push_str("\n\n行动项 / 待办：");
        for item in &s.action_items {
            out.push_str(&format!("\n- [ ] {}", item.trim()));
        }
    }
    out
}

fn clean_string_list(val: Option<&serde_json::Value>, max_items: usize) -> Vec<String> {
    let Some(arr) = val.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for v in arr {
        if let Some(s) = v.as_str() {
            let trimmed: String = s.trim().chars().take(180).collect();
            if !trimmed.is_empty() && seen.insert(trimmed.to_lowercase()) {
                out.push(trimmed);
                if out.len() >= max_items {
                    break;
                }
            }
        }
    }
    out
}

fn parse_refined_json(raw: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let obj = extract_json_object(raw).ok_or_else(|| "模型未返回有效 JSON 对象".to_owned())?;
    let kp = clean_string_list(obj.get("key_points"), 8);
    let ai = clean_string_list(obj.get("action_items"), 10);
    if kp.is_empty() && ai.is_empty() {
        return Err("模型返回的要点与行动项均为空".into());
    }
    Ok((kp, ai))
}

impl DesktopRoot {
    fn resolve_or_create_speaker_node(&self, speaker: &str, ts: i64) -> Option<String> {
        let clean = speaker.trim();
        if clean.is_empty() {
            return None;
        }
        let low = clean.to_lowercase();
        if let Ok(snap) = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        }) {
            if let Some(existing) = snap.nodes.iter().find(|n| {
                n.kind == "person"
                    && (n.label.trim().to_lowercase() == low
                        || n.aliases.iter().any(|a| a.trim().to_lowercase() == low))
            }) {
                return Some(existing.id.clone());
            }
        }
        let pid = format!("kb-node:{}", RunId::new());
        let person = StoredKbNode {
            id: pid.clone(),
            kind: "person".into(),
            title: clean.chars().take(120).collect(),
            summary: "来自会议纪要参会发言人".into(),
            tags: vec!["参会人员".into()],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        };
        self.kb_store_ref().upsert_node(&person).ok()?;
        Some(pid)
    }

    pub(crate) fn materialize_post_meeting_summary_impl(
        &self,
        id: &str,
        create_graph_node: bool,
    ) -> Result<DesktopView, UiError> {
        let clean_id = id.trim();
        let kb = self.kb_store_ref();
        let mut summary = kb
            .get_post_meeting_summary(clean_id)?
            .ok_or_else(|| error("not_found", "未找到指定的会后摘要卡片。"))?;
        let app_name = if summary.meeting_app.trim().is_empty() {
            "会议"
        } else {
            summary.meeting_app.trim()
        };
        let title = format!("{app_name} 会议纪要");
        let ts = now_ms();
        let local_dt = chrono::DateTime::from_timestamp_millis(summary.started_at_ms)
            .unwrap_or_else(chrono::Utc::now)
            .with_timezone(&chrono_tz::Asia::Shanghai);
        let occurred_date = local_dt.format("%Y-%m-%d").to_string();
        let occurred_time = local_dt.format("%H:%M").to_string();
        let already_had_entry = summary.materialized_entry_id.is_some();
        let mut person_ids = Vec::new();
        let mut graph_node_id = summary.materialized_node_id.clone();
        if create_graph_node && graph_node_id.is_none() {
            let nid = format!("kb-node:{}", RunId::new());
            let node = StoredKbNode {
                id: nid.clone(),
                kind: "event".into(),
                title: format!("{title}（{occurred_date}）"),
                summary: format_meeting_body(&summary).chars().take(3800).collect(),
                tags: vec!["会议纪要".into(), app_name.to_owned()],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                verified: true,
                origin: "manual".into(),
                evidence_ids: vec![],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            };
            kb.upsert_node(&node)?;
            for spk in &summary.speakers {
                if let Some(pid) = self.resolve_or_create_speaker_node(spk, ts) {
                    if !person_ids.contains(&pid) {
                        person_ids.push(pid.clone());
                    }
                    let edge = StoredKbEdge {
                        id: format!("kb-edge:{}", RunId::new()),
                        from_id: pid,
                        to_id: nid.clone(),
                        relation: "participant".into(),
                        relation_label: "参与".into(),
                        note: Some(title.clone()),
                        origin: "manual".into(),
                        evidence_ids: vec![],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    };
                    let _ = kb.upsert_edge(&edge);
                }
            }
            graph_node_id = Some(nid);
        }
        let timeline_entry_id = if let Some(existing) = summary.materialized_entry_id.clone() {
            existing
        } else {
            let eid = EntityId::new();
            let entry = StoredTimelineEntry {
                id: eid,
                entry_type: "meeting_summary".into(),
                source_type: "meeting".into(),
                title: title.clone(),
                body: format_meeting_body(&summary),
                occurred_date,
                occurred_time,
                occurred_ms: summary.started_at_ms,
                tags: vec!["会议纪要".into(), app_name.to_owned()],
                project_id: None,
                person_ids,
                todo_status: None,
                source_ref: None,
                extra_source_refs: vec![],
                source_label: Some(app_name.to_owned()),
                dedupe_key: Some(format!("pms:{}", summary.id)),
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            };
            kb.upsert_timeline_entry(&entry)?;
            eid.to_string()
        };
        let created_node_now = summary.materialized_node_id != graph_node_id;
        if !already_had_entry || created_node_now {
            kb.update_post_meeting_summary_materialized(
                &summary.id,
                &timeline_entry_id,
                graph_node_id.as_deref(),
            )?;
            summary.materialized_entry_id = Some(timeline_entry_id.clone());
            summary.materialized_node_id = graph_node_id.clone();
            self.notify_topics_changed(&["data", "notifications"]);
        }
        let message = if already_had_entry && !created_node_now {
            "该会后摘要已沉淀至知识库，未重复创建。".into()
        } else if graph_node_id.is_some() {
            format!("已将「{title}」存入时间轴并同步创建知识图谱节点与参会关系。")
        } else {
            format!("已将「{title}」存入时间轴知识库。")
        };
        Ok(DesktopView::PostMeetingSummaryMaterialized {
            summary,
            timeline_entry_id,
            graph_node_id,
            message,
        })
    }
}

impl DesktopRoot {
    pub(crate) fn refine_post_meeting_summary_impl(&self, id: &str) -> Result<DesktopView, UiError> {
        self.refine_post_meeting_summary_with_invoker(id, None)
    }

    pub(crate) fn refine_post_meeting_summary_with_invoker(
        &self,
        id: &str,
        invoker: Option<&(dyn Fn(&str) -> Result<String, String> + '_)>,
    ) -> Result<DesktopView, UiError> {
        let clean_id = id.trim();
        let kb = self.kb_store_ref();
        let mut summary = kb
            .get_post_meeting_summary(clean_id)?
            .ok_or_else(|| error("not_found", "未找到指定的会后摘要卡片。"))?;
        let prompt = format!(
            "你是织记（MemoWeave）只读会议纪要整理助手。禁止调用任何工具，禁止修改数据。\n\
             请将下方会议要点精炼为清晰、无重复的关键结论（key_points，最多6条），并提取具体可执行的待办行动项（action_items，含负责人与截止时间如有）。\n\
             必须严格只输出一个 JSON 对象，不得包含额外解释：\n\
             {{\"key_points\": [\"...\"], \"action_items\": [\"...\"]}}\n\n\
             会议应用：{}（时长 {}）\n参会人员：{}\n原始要点：\n{}",
            summary.meeting_app,
            format_duration_zh(summary.duration_sec),
            summary.speakers.join("、"),
            summary.key_points.iter().map(|p| format!("- {p}")).collect::<Vec<_>>().join("\n")
        );
        let model_res = match invoker {
            Some(f) => f(&prompt).map(|raw| (raw, "内置模型".to_owned())),
            None => self
                .complete_readonly_json_via_active_model(&prompt, std::time::Duration::from_secs(45))
                .map(|(raw, label, _)| (raw, label)),
        };
        let (used_ai, note) = match model_res.and_then(|(raw, lbl)| parse_refined_json(&raw).map(|p| (p, lbl))) {
            Ok(((kp, ai), label)) => {
                if !kp.is_empty() {
                    summary.key_points = kp;
                }
                summary.action_items = if ai.is_empty() {
                    extract_deterministic_action_items(&summary.key_points)
                } else {
                    ai
                };
                summary.refined_by_ai = true;
                (
                    true,
                    format!("已通过 {label} 精炼 {} 条会议要点并提取 {} 条行动项。", summary.key_points.len(), summary.action_items.len()),
                )
            }
            Err(reason) => {
                let mut merged = summary.action_items.clone();
                let mut seen: BTreeSet<String> = merged.iter().map(|s| s.to_lowercase()).collect();
                for item in extract_deterministic_action_items(&summary.key_points) {
                    if seen.insert(item.to_lowercase()) && merged.len() < 8 {
                        merged.push(item);
                    }
                }
                summary.action_items = merged;
                (
                    false,
                    format!("已通过本地规则提取 {} 条行动项（AI 精炼未启用或已自动回退：{reason}）。", summary.action_items.len()),
                )
            }
        };
        kb.update_post_meeting_summary_refinement(
            &summary.id,
            &summary.key_points,
            &summary.action_items,
            summary.refined_by_ai,
        )?;
        self.notify_topics_changed(&["data"]);
        Ok(DesktopView::PostMeetingSummaryRefined { summary, used_ai, note })
    }
}
