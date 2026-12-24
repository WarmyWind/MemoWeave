//! Knowledge Base Query (ReadOnly) & Knowledge Base Management (ReversibleLocal + kb_undo) tools.
use crate::{
    app_control_registry::{RiskTier, ToolSpec},
    desktop_root::DesktopRoot,
    kb_retrieval_bridge,
};
use memoweave_desktop::{
    DesktopView, KbArchiveTarget, KbCreateEdgeInput, KbCreateNodeInput,
    KbCreateTimelineEntryInput, KbUpdateNodeInput, KbUpdateTimelineEntryInput, UiError, error,
};
use memoweave_domain::EntityId;
use memoweave_policy::Stage;
use serde_json::{Value, json};

fn risk_always_read_only(_args: &Value) -> RiskTier {
    RiskTier::ReadOnly
}

fn topics_empty(_args: &Value) -> &'static [&'static str] {
    &[]
}

fn exec_kb_query(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if !root.profile().memory_allowed(Stage::QueryDisplay) {
        return Err(error(
            "memory_disabled",
            "本机工作记忆当前未开启，无法查询知识库与历史记录。",
        ));
    }
    match action {
        "search_memory" => {
            let cfg = root.build_app_control_retrieval_config();
            let body = serde_json::to_vec(&json!({
                "query": args.get("query").and_then(Value::as_str).unwrap_or(""),
                "limit": args.get("limit").and_then(Value::as_u64),
                "source_kind": args.get("source_kind").and_then(Value::as_str),
            }))
            .map_err(|_| error("invalid_arguments", "查询参数序列化失败。"))?;
            let (status, _, val) = kb_retrieval_bridge::run_search_memory(&cfg, &body, 999);
            if status >= 400 {
                return Err(error(
                    val["error"].as_str().unwrap_or("search_failed"),
                    "记忆检索失败，请检查查询关键词。",
                ));
            }
            Ok(val)
        }
        "query_kg" => {
            let cfg = root.build_app_control_retrieval_config();
            let body = serde_json::to_vec(&json!({
                "query": args.get("query").and_then(Value::as_str).unwrap_or(""),
                "hops": args.get("hops").and_then(Value::as_u64),
                "limit": args.get("limit").and_then(Value::as_u64),
            }))
            .map_err(|_| error("invalid_arguments", "图谱查询参数序列化失败。"))?;
            let (status, _, val) = kb_retrieval_bridge::run_query_kg(&cfg, &body, 999);
            if status >= 400 {
                return Err(error(
                    val["error"].as_str().unwrap_or("query_kg_failed"),
                    "知识图谱查询失败，请提供有效的关键词。",
                ));
            }
            Ok(val)
        }
        "filter_timeline" => {
            let cfg = root.build_app_control_retrieval_config();
            let body = serde_json::to_vec(&json!({
                "date_from": args.get("date_from").and_then(Value::as_str),
                "date_to": args.get("date_to").and_then(Value::as_str),
                "query": args.get("query").and_then(Value::as_str),
                "source_kind": args.get("source_kind").and_then(Value::as_str),
                "limit": args.get("limit").and_then(Value::as_u64),
            }))
            .map_err(|_| error("invalid_arguments", "时间线筛选参数序列化失败。"))?;
            let (status, _, val) = kb_retrieval_bridge::run_filter_timeline(&cfg, &body, 999);
            if status >= 400 {
                return Err(error(
                    val["error"].as_str().unwrap_or("filter_timeline_failed"),
                    "时间线筛选失败。",
                ));
            }
            Ok(val)
        }
        "get_source_slice" => {
            let cfg = root.build_app_control_retrieval_config();
            let body = serde_json::to_vec(&json!({
                "source_id": args.get("source_id").and_then(Value::as_str).unwrap_or(""),
                "offset_chars": args.get("offset_chars").and_then(Value::as_u64),
                "max_chars": args.get("max_chars").and_then(Value::as_u64),
            }))
            .map_err(|_| error("invalid_arguments", "原文读取参数序列化失败。"))?;
            let (status, _, val) = kb_retrieval_bridge::run_get_source_slice(&cfg, &body, 999);
            if status >= 400 {
                return Err(error(
                    val["error"].as_str().unwrap_or("source_slice_failed"),
                    "无法读取指定来源的原文片段。",
                ));
            }
            Ok(val)
        }
        "list_visual_sources" => {
            let cfg = root.build_app_control_retrieval_config();
            let body = serde_json::to_vec(&json!({
                "query": args.get("query").and_then(Value::as_str),
                "limit": args.get("limit").and_then(Value::as_u64),
            }))
            .map_err(|_| error("invalid_arguments", "视觉来源参数序列化失败。"))?;
            let (_, _, val) = kb_retrieval_bridge::run_list_visual_sources(&cfg, &body, 999);
            Ok(val)
        }
        "build_nodes_chat_context" => {
            let node_ids: Vec<String> = args
                .get("node_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if node_ids.is_empty() {
                return Err(error(
                    "invalid_arguments",
                    "build_nodes_chat_context 需要提供至少 1 个 node_ids。",
                ));
            }
            let view = root.kb_build_nodes_chat_context_impl(&node_ids)?;
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        "backlinks" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "backlinks 需要提供 node_id。"))?;
            let view = root.kb_get_node_backlinks_impl(node_id)?;
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        "health_report" => {
            let view = root.kb_get_health_report_impl()?;
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        "list_watched_folders" => {
            let view = root.list_watched_folders_impl()?;
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        "list_voice_bookmarks" => {
            let source_id = args.get("source_id").and_then(Value::as_str);
            let timeline_entry_id = args.get("timeline_entry_id").and_then(Value::as_str);
            let view = root.list_voice_bookmarks_impl(source_id, timeline_entry_id)?;
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_kb_query 仅支持 search_memory、query_kg、filter_timeline、get_source_slice、list_visual_sources、build_nodes_chat_context、backlinks、health_report、list_watched_folders 或 list_voice_bookmarks。",
        )),
    }
}

fn risk_kb_manage(args: &Value) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "suggest_grooming" => RiskTier::ReadOnly,
        _ => RiskTier::ReversibleLocal,
    }
}

fn topics_kb_manage(args: &Value) -> &'static [&'static str] {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "suggest_grooming" => &[],
        "reassign_audio_project" => &["data", "notifications"],
        _ => &["data"],
    }
}

fn req_str_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn exec_kb_manage(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match action {
        "create_node" => {
            let input = KbCreateNodeInput {
                kind: args
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("note")
                    .to_owned(),
                title: args
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                summary: args
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                tags: req_str_array(args, "tags"),
                aliases: req_str_array(args, "aliases"),
                project_id: args
                    .get("project_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                role: args.get("role").and_then(Value::as_str).map(str::to_owned),
                identity: args
                    .get("identity")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                evidence_ids: req_str_array(args, "evidence_ids"),
            };
            let node = root.kb_create_node_impl(&input)?;
            Ok(json!({ "node": node, "undo_available": true }))
        }
        "update_node" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "update_node 需要提供 node_id。"))?;
            let input = KbUpdateNodeInput {
                node_id: node_id.to_owned(),
                kind: args.get("kind").and_then(Value::as_str).map(str::to_owned),
                title: args.get("title").and_then(Value::as_str).map(str::to_owned),
                summary: args
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                tags: args.get("tags").and_then(Value::as_array).map(|_| req_str_array(args, "tags")),
                aliases: args
                    .get("aliases")
                    .and_then(Value::as_array)
                    .map(|_| req_str_array(args, "aliases")),
                project_id: args
                    .get("project_id")
                    .map(|v| v.as_str().map(str::to_owned)),
                role: args.get("role").map(|v| v.as_str().map(str::to_owned)),
                identity: args.get("identity").map(|v| v.as_str().map(str::to_owned)),
                verified: args.get("verified").and_then(Value::as_bool),
            };
            let node = root.kb_update_node_impl(&input)?;
            Ok(json!({ "node": node, "undo_available": true }))
        }
        "delete_node" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "delete_node 需要提供 node_id。"))?;
            let res = root.kb_delete_node_impl(node_id)?;
            Ok(json!({ "deleted": res, "undo_available": true }))
        }
        "batch_delete_nodes" => {
            let ids = req_str_array(args, "node_ids");
            let view = root.kb_batch_delete_nodes_impl(&ids)?;
            Ok(json!({ "result": view, "undo_available": true }))
        }
        "create_edge" => {
            let input = KbCreateEdgeInput {
                source_id: args
                    .get("source_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                target_id: args
                    .get("target_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                relation: args
                    .get("relation")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                relation_label: args
                    .get("relation_label")
                    .and_then(Value::as_str)
                    .unwrap_or("关联")
                    .to_owned(),
                note: args.get("note").and_then(Value::as_str).map(str::to_owned),
            };
            let edge = root.kb_create_edge_impl(&input)?;
            Ok(json!({ "edge": edge, "undo_available": true }))
        }
        "delete_edge" => {
            let edge_id = args
                .get("edge_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "delete_edge 需要提供 edge_id。"))?;
            let deleted_id = root.kb_delete_edge_impl(edge_id)?;
            Ok(json!({ "deleted_edge_id": deleted_id, "undo_available": true }))
        }
        "merge_nodes" => {
            let keep_id = args
                .get("keep_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "merge_nodes 需要提供 keep_id。"))?;
            let merge_ids = req_str_array(args, "merge_ids");
            let res = root.kb_merge_nodes_impl(keep_id, &merge_ids)?;
            Ok(json!({ "merged": res, "undo_available": true }))
        }
        "batch_group_project" => {
            let node_ids = req_str_array(args, "node_ids");
            let project_id = args.get("project_id").and_then(Value::as_str);
            let new_project_title = args.get("new_project_title").and_then(Value::as_str);
            let view = root.kb_batch_group_project_impl(&node_ids, project_id, new_project_title)?;
            Ok(json!({ "result": view, "undo_available": true }))
        }
        "reorganize_selection" => {
            let node_ids = req_str_array(args, "node_ids");
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("auto_organize");
            let target_kind = args.get("target_kind").and_then(Value::as_str);
            let target_project_id = args.get("target_project_id").and_then(Value::as_str);
            let new_project_title = args.get("new_project_title").and_then(Value::as_str);
            let view = root.kb_reorganize_selection_impl(
                &node_ids,
                mode,
                target_kind,
                target_project_id,
                new_project_title,
            )?;
            Ok(json!({ "result": view, "undo_available": true }))
        }
        "create_timeline_entry" => {
            let today = chrono::Utc::now()
                .with_timezone(&chrono_tz::Asia::Shanghai)
                .format("%Y-%m-%d")
                .to_string();
            let input = KbCreateTimelineEntryInput {
                entry_type: args
                    .get("entry_type")
                    .and_then(Value::as_str)
                    .unwrap_or("note")
                    .to_owned(),
                title: args
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                body: args
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                occurred_date: args
                    .get("occurred_date")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or(today),
                occurred_time: args
                    .get("occurred_time")
                    .and_then(Value::as_str)
                    .unwrap_or("09:00")
                    .to_owned(),
                tags: req_str_array(args, "tags"),
                project_id: args
                    .get("project_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                person_ids: req_str_array(args, "person_ids"),
                todo_status: args
                    .get("todo_status")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
            let entry = root.kb_create_timeline_entry_impl(&input)?;
            Ok(json!({ "entry": entry }))
        }
        "update_timeline_entry" => {
            let raw_id = args
                .get("entry_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "update_timeline_entry 需要提供 entry_id。"))?;
            let entry_id: EntityId = serde_json::from_value(json!(raw_id))
                .map_err(|_| error("invalid_arguments", "entry_id 不是有效的 UUID。"))?;
            let input = KbUpdateTimelineEntryInput {
                entry_id,
                entry_type: args
                    .get("entry_type")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                title: args.get("title").and_then(Value::as_str).map(str::to_owned),
                body: args.get("body").and_then(Value::as_str).map(str::to_owned),
                occurred_date: args
                    .get("occurred_date")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                occurred_time: args
                    .get("occurred_time")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                tags: args
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|_| req_str_array(args, "tags")),
                project_id: args
                    .get("project_id")
                    .map(|v| v.as_str().map(str::to_owned)),
                person_ids: args
                    .get("person_ids")
                    .and_then(Value::as_array)
                    .map(|_| req_str_array(args, "person_ids")),
                todo_status: args
                    .get("todo_status")
                    .map(|v| v.as_str().map(str::to_owned)),
            };
            let entry = root.kb_update_timeline_entry_impl(&input)?;
            Ok(json!({ "entry": entry }))
        }
        "archive_items" => {
            let targets: Vec<KbArchiveTarget> = serde_json::from_value(
                args.get("targets").cloned().unwrap_or_else(|| json!([])),
            )
            .map_err(|_| error("invalid_arguments", "targets 格式无效，需包含 target_kind 与 target_id。"))?;
            let bucket = args.get("archive_bucket").and_then(Value::as_str);
            let reason = args.get("archive_reason").and_then(Value::as_str);
            let res = root.kb_archive_items_impl(&targets, bucket, reason)?;
            Ok(json!({ "result": res, "undo_available": true }))
        }
        "unarchive_items" => {
            let targets: Vec<KbArchiveTarget> = serde_json::from_value(
                args.get("targets").cloned().unwrap_or_else(|| json!([])),
            )
            .map_err(|_| error("invalid_arguments", "targets 格式无效，需包含 target_kind 与 target_id。"))?;
            let res = root.kb_unarchive_items_impl(&targets)?;
            Ok(json!({ "result": res, "undo_available": true }))
        }
        "suggest_grooming" => {
            let include_resolved = args
                .get("include_resolved")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let run_scan = args
                .get("run_scan")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if run_scan {
                let res = root.run_kb_grooming_impl(false, true)?;
                return Ok(json!({ "run_result": res }));
            }
            let snap = root.list_kb_groom_proposals_impl(include_resolved)?;
            Ok(json!({ "snapshot": snap }))
        }
        "apply_grooming" => {
            let proposal_id = args
                .get("proposal_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "apply_grooming 需要提供 proposal_id。"))?;
            let raw_decision = args
                .get("decision")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("accept");
            let decision = if raw_decision.eq_ignore_ascii_case("reject") {
                "dismiss"
            } else {
                raw_decision
            };
            let (proposal, pending_count) =
                root.resolve_kb_groom_proposal_impl(proposal_id, decision)?;
            Ok(json!({
                "proposal": proposal,
                "pending_count": pending_count,
                "undo_available": true,
            }))
        }
        "undo" => {
            let view = root.undo_kb_action_impl()?;
            let DesktopView::KbUndoApplied {
                direction,
                label,
                state,
            } = view
            else {
                return Err(error("undo_failed", "撤销知识图谱操作失败。"));
            };
            Ok(json!({ "direction": direction, "label": label, "state": state }))
        }
        "redo" => {
            let view = root.redo_kb_action_impl()?;
            let DesktopView::KbUndoApplied {
                direction,
                label,
                state,
            } = view
            else {
                return Err(error("redo_failed", "重做知识图谱操作失败。"));
            };
            Ok(json!({ "direction": direction, "label": label, "state": state }))
        }
        "link_mention" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "link_mention 需要提供 node_id。"))?;
            let target_kind = args
                .get("target_kind")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "link_mention 需要提供 target_kind。"))?;
            let target_id = args
                .get("target_id")
                .and_then(Value::as_str)
                .ok_or_else(|| error("invalid_arguments", "link_mention 需要提供 target_id。"))?;
            let relation = args.get("relation").and_then(Value::as_str);
            let view = root.kb_link_mention_impl(node_id, target_kind, target_id, relation)?;
            Ok(json!({ "result": view, "undo_available": true }))
        }
        "reassign_audio_project" => {
            let timeline_entry_id = args
                .get("timeline_entry_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    error(
                        "invalid_arguments",
                        "reassign_audio_project 需要提供 timeline_entry_id。",
                    )
                })?;
            let project_id = args.get("project_id").and_then(Value::as_str);
            let new_project_title = args.get("new_project_title").and_then(Value::as_str);
            let view =
                root.reassign_audio_project_impl(timeline_entry_id, project_id, new_project_title)?;
            Ok(json!({ "result": view }))
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_kb_manage 不支持该 action。",
        )),
    }
}

pub(crate) fn kb_domain_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "memoweave_kb_query",
            description: "Read-only queries across MemoWeave memory sources, knowledge graph (up to 2 hops), timeline records, bounded source text slices, opt-in visual sources, multi-node chat context summaries, bidirectional node backlinks/unlinked mentions, KB health report, watched project folders, and voice highlight bookmarks. Results include work_date & recency_status (and current_date + temporal_guidance on recency queries) so historical imported archives are never confused with active recent work.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "search_memory",
                            "query_kg",
                            "filter_timeline",
                            "get_source_slice",
                            "list_visual_sources",
                            "build_nodes_chat_context",
                            "backlinks",
                            "health_report",
                            "list_watched_folders",
                            "list_voice_bookmarks"
                        ],
                        "description": "Read-only query operation to perform."
                    },
                    "query": {
                        "type": "string",
                        "description": "Search keyword, entity, project, or topic query."
                    },
                    "hops": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 2,
                        "description": "Graph traversal depth for query_kg (1 or 2)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 20,
                        "description": "Maximum number of items to return."
                    },
                    "source_kind": {
                        "type": "string",
                        "description": "Optional source kind filter."
                    },
                    "date_from": {
                        "type": "string",
                        "description": "Inclusive start date YYYY-MM-DD for filter_timeline."
                    },
                    "date_to": {
                        "type": "string",
                        "description": "Inclusive end date YYYY-MM-DD for filter_timeline."
                    },
                    "source_id": {
                        "type": "string",
                        "description": "Authorized source_id for get_source_slice or list_voice_bookmarks."
                    },
                    "timeline_entry_id": {
                        "type": "string",
                        "description": "Optional timeline entry UUID filter for list_voice_bookmarks."
                    },
                    "offset_chars": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Character offset for get_source_slice."
                    },
                    "max_chars": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 3000,
                        "description": "Maximum characters to read for get_source_slice."
                    },
                    "node_id": {
                        "type": "string",
                        "description": "Knowledge graph node ID for backlinks."
                    },
                    "node_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "maxItems": 200,
                        "description": "Knowledge graph node IDs for build_nodes_chat_context."
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
            default_risk_tier: RiskTier::ReadOnly,
            risk_classifier: risk_always_read_only,
            topics_classifier: topics_empty,
            execute: exec_kb_query,
        },
        ToolSpec {
            name: "memoweave_kb_manage",
            description: "Manage MemoWeave knowledge graph nodes, edges, unlinked mention links, audio project re-assignment, timeline entries, archiving, grooming proposals, and undo/redo. Graph mutations are reversible via action='undo'.",
            input_schema: serde_json::from_str(r#"{
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "create_node",
                            "update_node",
                            "delete_node",
                            "batch_delete_nodes",
                            "create_edge",
                            "delete_edge",
                            "merge_nodes",
                            "batch_group_project",
                            "reorganize_selection",
                            "create_timeline_entry",
                            "update_timeline_entry",
                            "archive_items",
                            "unarchive_items",
                            "suggest_grooming",
                            "apply_grooming",
                            "undo",
                            "redo",
                            "link_mention",
                            "reassign_audio_project"
                        ],
                        "description": "Knowledge base management operation."
                    },
                    "node_id": { "type": "string" },
                    "node_ids": { "type": "array", "items": { "type": "string" } },
                    "kind": { "type": "string", "description": "Node kind (project, person, topic, decision, note, document, event, task, fact)." },
                    "title": { "type": "string" },
                    "summary": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "aliases": { "type": "array", "items": { "type": "string" } },
                    "project_id": { "type": ["string", "null"] },
                    "role": { "type": ["string", "null"] },
                    "identity": { "type": ["string", "null"] },
                    "verified": { "type": "boolean" },
                    "evidence_ids": { "type": "array", "items": { "type": "string" } },
                    "source_id": { "type": "string" },
                    "target_kind": { "type": "string", "description": "Target kind: 'node' or 'timeline' for link_mention, or node kind for reorganize_selection." },
                    "target_id": { "type": "string" },
                    "timeline_entry_id": { "type": "string" },
                    "relation": { "type": "string" },
                    "relation_label": { "type": "string" },
                    "note": { "type": "string" },
                    "edge_id": { "type": "string" },
                    "keep_id": { "type": "string" },
                    "merge_ids": { "type": "array", "items": { "type": "string" } },
                    "new_project_title": { "type": "string" },
                    "mode": { "type": "string", "enum": ["auto_organize", "reclassify", "group_project"] },
                    "target_project_id": { "type": "string" },
                    "entry_id": { "type": "string" },
                    "entry_type": { "type": "string" },
                    "body": { "type": "string" },
                    "occurred_date": { "type": "string" },
                    "occurred_time": { "type": "string" },
                    "person_ids": { "type": "array", "items": { "type": "string" } },
                    "todo_status": { "type": ["string", "null"] },
                    "targets": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "target_kind": { "type": "string", "enum": ["node", "timeline"] },
                                "target_id": { "type": "string" }
                            },
                            "required": ["target_kind", "target_id"],
                            "additionalProperties": false
                        }
                    },
                    "archive_bucket": { "type": "string" },
                    "archive_reason": { "type": "string" },
                    "include_resolved": { "type": "boolean" },
                    "run_scan": { "type": "boolean" },
                    "proposal_id": { "type": "string" },
                    "decision": {
                        "type": "string",
                        "enum": ["accept", "dismiss", "merge", "supersede"],
                        "description": "Resolution decision for apply_grooming."
                    }
                },
                "required": ["action"],
                "additionalProperties": false
            }"#).expect("valid memoweave_kb_manage schema"),
            default_risk_tier: RiskTier::ReversibleLocal,
            risk_classifier: risk_kb_manage,
            topics_classifier: topics_kb_manage,
            execute: exec_kb_manage,
        },
    ]
}
