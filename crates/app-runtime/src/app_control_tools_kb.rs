//! Knowledge Base Query (ReadOnly) & Knowledge Base Management (ReversibleLocal + kb_undo) tools.
use crate::{
    app_control_registry::{RiskTier, ToolSpec},
    desktop_root::DesktopRoot,
    kb_context::{compute_recency_status, current_shanghai_date, format_work_date},
    kb_retrieval_bridge::{self, RetrievalBridgeConfig},
    kb_store::{KbStore, StoredKbNode, StoredNodeOverride, StoredTimelineEntry, now_ms},
};
use chrono::NaiveDate;
use memoweave_desktop::{
    DesktopAction, DesktopCore, DesktopView, IpcRequest, KbArchiveTarget, KbCreateEdgeInput,
    KbCreateNodeInput, KbCreateTimelineEntryInput, KbUpdateNodeInput, KbUpdateTimelineEntryInput,
    UiError, error,
};
use memoweave_domain::{DeviceId, EntityId, RunId, SourceRef, StreamId};
use memoweave_policy::{Stage, UseScope};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn risk_always_read_only(_args: &Value) -> RiskTier {
    RiskTier::ReadOnly
}

fn topics_empty(_args: &Value) -> &'static [&'static str] {
    &[]
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
        count += 1;
    }
    out
}

fn apply_node_override(mut node: StoredKbNode, ov: Option<&StoredNodeOverride>) -> Option<StoredKbNode> {
    if node.deleted {
        return None;
    }
    if let Some(o) = ov {
        if o.deleted {
            return None;
        }
        if let Some(ref k) = o.kind {
            node.kind = k.clone();
        }
        if let Some(ref t) = o.title {
            node.title = t.clone();
        }
        if let Some(ref s) = o.summary {
            node.summary = s.clone();
        }
        if let Some(ref tags) = o.tags {
            node.tags = tags.clone();
        }
        if let Some(ref aliases) = o.aliases {
            node.aliases = aliases.clone();
        }
        if let Some(ref pid) = o.project_id {
            node.project_id = Some(pid.clone());
        }
        if let Some(ref role) = o.role {
            node.role = Some(role.clone());
        }
        if let Some(ref ident) = o.identity {
            node.identity = Some(ident.clone());
        }
        if let Some(v) = o.verified {
            node.verified = v;
        }
        if let Some(ref ev) = o.evidence_ids {
            node.evidence_ids = ev.clone();
        }
    }
    Some(node)
}

fn parse_source_ref_key(sid: &str) -> Option<SourceRef> {
    let mut parts = sid.split(':');
    let dev = parts.next()?.parse::<uuid::Uuid>().ok()?;
    let stream = parts.next()?.parse::<uuid::Uuid>().ok()?;
    let seq = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SourceRef {
        device_id: DeviceId::try_from(dev).ok()?,
        stream_id: StreamId::try_from(stream).ok()?,
        sequence: seq,
    })
}

fn source_ref_permitted(cfg: &RetrievalBridgeConfig, sr: &SourceRef) -> bool {
    let key = sr.idempotency_key();
    if let Some(allowed) = cfg.allowed_source_ids.as_ref()
        && !allowed.contains(&key)
    {
        return false;
    }
    let Ok(record) = cfg.sources.current(sr, &UseScope::LongTerm) else {
        return false;
    };
    record.use_scope == UseScope::LongTerm && (cfg.permit_source)(&record)
}

fn source_allowed_by_cfg(
    entry: &StoredTimelineEntry,
    cfg: &RetrievalBridgeConfig,
) -> bool {
    let refs = entry.all_source_refs();
    if refs.is_empty() {
        return cfg
            .allowed_source_ids
            .as_ref()
            .is_none_or(|allow| allow.contains(&format!("timeline:{}", entry.id)));
    }
    refs.iter().all(|sr| source_ref_permitted(cfg, sr))
}

fn bookmark_allowed_by_cfg(
    bm: &memoweave_desktop::VoiceBookmarkItem,
    cfg: &RetrievalBridgeConfig,
    allowed_timeline_ids: &BTreeSet<String>,
) -> bool {
    let bm_tid = bm
        .timeline_entry_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let bm_sid = bm
        .source_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(tid) = bm_tid
        && !allowed_timeline_ids.contains(tid)
    {
        return false;
    }
    if let Some(sid) = bm_sid {
        if let Some(sr) = parse_source_ref_key(sid) {
            if !source_ref_permitted(cfg, &sr) {
                return false;
            }
        } else if let Some(allowed) = cfg.allowed_source_ids.as_ref()
            && !allowed.contains(sid)
        {
            return false;
        }
    } else if bm_tid.is_none() && cfg.allowed_source_ids.is_some() {
        return false;
    }
    true
}

fn exec_get_node_neighborhood(
    root: &DesktopRoot,
    args: &Value,
    cfg: &RetrievalBridgeConfig,
) -> Result<Value, UiError> {
    let kb = root.kb_store_ref();
    let raw_node_id = args
        .get("node_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if raw_node_id.is_none() && raw_query.is_none() {
        return Err(error(
            "invalid_arguments",
            "get_node_neighborhood 需要提供 node_id 或 query。",
        ));
    }
    let hops = args
        .get("hops")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 2) as usize;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 40) as usize;
    let include_timeline = args
        .get("include_timeline")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let include_archived = args
        .get("include_archived")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let merges = kb.list_merges()?;
    let overrides = kb.list_overrides()?;
    let archives = kb.list_archives()?;
    let raw_nodes = kb.list_nodes(false)?;
    let mut nodes_by_id: BTreeMap<String, StoredKbNode> = BTreeMap::new();
    for raw in raw_nodes {
        let resolved_id = KbStore::resolve_merge_target(&merges, &raw.id);
        if resolved_id != raw.id {
            continue;
        }
        let is_arch = archives
            .get(&("node".into(), raw.id.clone()))
            .is_some_and(|a| a.archived);
        if is_arch && !include_archived {
            continue;
        }
        if let Some(n) = apply_node_override(raw.clone(), overrides.get(&raw.id)) {
            nodes_by_id.insert(n.id.clone(), n);
        }
    }

    let ref_now = now_ms();
    let focal_id = if let Some(nid) = raw_node_id {
        let resolved = KbStore::resolve_merge_target(&merges, nid);
        if !nodes_by_id.contains_key(&resolved) {
            return Err(error(
                "node_not_found",
                &format!("未找到知识图谱节点：{nid}"),
            ));
        }
        resolved
    } else {
        let q_lc = raw_query.unwrap_or("").to_lowercase();
        let mut exact: Vec<&StoredKbNode> = Vec::new();
        let mut fuzzy: Vec<&StoredKbNode> = Vec::new();
        for n in nodes_by_id.values() {
            let t_lc = n.title.to_lowercase();
            let alias_exact = n.aliases.iter().any(|a| a.to_lowercase() == q_lc);
            if t_lc == q_lc || alias_exact {
                exact.push(n);
            } else if t_lc.contains(&q_lc)
                || n.aliases.iter().any(|a| a.to_lowercase().contains(&q_lc))
            {
                fuzzy.push(n);
            }
        }
        if exact.len() == 1 {
            exact[0].id.clone()
        } else if exact.len() > 1 {
            let candidates: Vec<Value> = exact
                .iter()
                .take(8)
                .map(|n| {
                    json!({
                        "id": n.id,
                        "kind": n.kind,
                        "title": n.title,
                        "work_date": format_work_date(n.updated_ms),
                    })
                })
                .collect();
            return Ok(json!({
                "status": "ambiguous",
                "query": raw_query,
                "candidates": candidates,
                "message": "存在多个同名节点，请指定具体 node_id。",
            }));
        } else if fuzzy.len() == 1 {
            fuzzy[0].id.clone()
        } else if fuzzy.len() > 1 {
            fuzzy.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
            let candidates: Vec<Value> = fuzzy
                .iter()
                .take(8)
                .map(|n| {
                    json!({
                        "id": n.id,
                        "kind": n.kind,
                        "title": n.title,
                        "work_date": format_work_date(n.updated_ms),
                    })
                })
                .collect();
            return Ok(json!({
                "status": "ambiguous",
                "query": raw_query,
                "candidates": candidates,
                "message": "匹配到多个候选节点，请提供具体 node_id 或更精确的关键词。",
            }));
        } else {
            return Err(error("node_not_found", "未找到匹配的知识图谱节点。"));
        }
    };

    let raw_edges = kb.list_edges(false)?;
    let mut adj: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    let mut active_edges = Vec::new();
    for mut e in raw_edges {
        if e.deleted {
            continue;
        }
        e.from_id = KbStore::resolve_merge_target(&merges, &e.from_id);
        e.to_id = KbStore::resolve_merge_target(&merges, &e.to_id);
        if e.from_id == e.to_id
            || !nodes_by_id.contains_key(&e.from_id)
            || !nodes_by_id.contains_key(&e.to_id)
        {
            continue;
        }
        let idx = active_edges.len();
        adj.entry(e.from_id.clone())
            .or_default()
            .push((e.to_id.clone(), idx));
        adj.entry(e.to_id.clone())
            .or_default()
            .push((e.from_id.clone(), idx));
        active_edges.push(e);
    }

    // Include project_id implicit links as 1-hop virtual adjacency when present.
    let mut visited_hops: BTreeMap<String, usize> = BTreeMap::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    visited_hops.insert(focal_id.clone(), 0);
    queue.push_back((focal_id.clone(), 0));
    while let Some((cur, depth)) = queue.pop_front() {
        if depth >= hops || visited_hops.len() >= limit + 1 {
            continue;
        }
        if let Some(neighbors) = adj.get(&cur) {
            for (next, _) in neighbors {
                if !visited_hops.contains_key(next) && visited_hops.len() < limit + 1 {
                    visited_hops.insert(next.clone(), depth + 1);
                    queue.push_back((next.clone(), depth + 1));
                }
            }
        }
        if let Some(cur_node) = nodes_by_id.get(&cur)
            && let Some(ref pid) = cur_node.project_id
        {
            let resolved_pid = KbStore::resolve_merge_target(&merges, pid);
            if nodes_by_id.contains_key(&resolved_pid)
                && !visited_hops.contains_key(&resolved_pid)
                && visited_hops.len() < limit + 1
            {
                visited_hops.insert(resolved_pid.clone(), depth + 1);
                queue.push_back((resolved_pid, depth + 1));
            }
        }
        // Children whose project_id == cur
        for n in nodes_by_id.values() {
            if visited_hops.len() >= limit + 1 {
                break;
            }
            if n.project_id
                .as_deref()
                .is_some_and(|p| KbStore::resolve_merge_target(&merges, p) == cur)
                && !visited_hops.contains_key(&n.id)
            {
                visited_hops.insert(n.id.clone(), depth + 1);
                queue.push_back((n.id.clone(), depth + 1));
            }
        }
    }

    let serialize_node = |n: &StoredKbNode, hop: usize| -> Value {
        json!({
            "id": n.id,
            "kind": n.kind,
            "title": n.title,
            "summary": truncate_chars(&n.summary, 320),
            "tags": n.tags,
            "aliases": n.aliases,
            "project_id": n.project_id,
            "role": n.role,
            "identity": n.identity,
            "verified": n.verified,
            "origin": n.origin,
            "evidence_ids": n.evidence_ids,
            "hop": hop,
            "work_date": format_work_date(n.updated_ms),
            "recency_status": compute_recency_status(&n.tags, n.updated_ms, ref_now),
        })
    };

    let focal_node = nodes_by_id
        .get(&focal_id)
        .ok_or_else(|| error("node_not_found", "目标节点不可用。"))?;
    let mut neighbors: Vec<Value> = Vec::new();
    let mut citations: Vec<Value> = Vec::new();
    let mut seen_ev: BTreeSet<String> = BTreeSet::new();
    for ev in &focal_node.evidence_ids {
        if seen_ev.insert(ev.clone()) {
            citations.push(json!({
                "evidence_id": ev,
                "node_id": focal_node.id,
                "title": focal_node.title,
                "work_date": format_work_date(focal_node.updated_ms),
                "recency_status": compute_recency_status(&focal_node.tags, focal_node.updated_ms, ref_now),
            }));
        }
    }
    let mut neighbor_pairs: Vec<(usize, i64, &StoredKbNode)> = visited_hops
        .iter()
        .filter(|(id, _)| id.as_str() != focal_id.as_str())
        .filter_map(|(id, hop)| nodes_by_id.get(id).map(|n| (*hop, n.updated_ms, n)))
        .collect();
    neighbor_pairs.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    for (hop, _, n) in neighbor_pairs.into_iter().take(limit) {
        for ev in &n.evidence_ids {
            if seen_ev.len() < 32 && seen_ev.insert(ev.clone()) {
                citations.push(json!({
                    "evidence_id": ev,
                    "node_id": n.id,
                    "title": n.title,
                    "work_date": format_work_date(n.updated_ms),
                    "recency_status": compute_recency_status(&n.tags, n.updated_ms, ref_now),
                }));
            }
        }
        neighbors.push(serialize_node(n, hop));
    }

    let edges_json: Vec<Value> = active_edges
        .iter()
        .filter(|e| visited_hops.contains_key(&e.from_id) && visited_hops.contains_key(&e.to_id))
        .take(limit * 3)
        .map(|e| {
            json!({
                "id": e.id,
                "from_id": e.from_id,
                "to_id": e.to_id,
                "from_title": nodes_by_id.get(&e.from_id).map(|n| n.title.as_str()).unwrap_or(""),
                "to_title": nodes_by_id.get(&e.to_id).map(|n| n.title.as_str()).unwrap_or(""),
                "relation": e.relation,
                "relation_label": e.relation_label,
                "note": e.note,
            })
        })
        .collect();

    let mut linked_timeline: Vec<Value> = Vec::new();
    if include_timeline {
        let focal_title_lc = focal_node.title.to_lowercase();
        let entries = kb.list_timeline_entries(false)?;
        for entry in entries {
            if !source_allowed_by_cfg(&entry, cfg) {
                continue;
            }
            let is_arch = archives
                .get(&("timeline".into(), entry.id.to_string()))
                .is_some_and(|a| a.archived);
            if is_arch && !include_archived {
                continue;
            }
            let pid_match = entry
                .project_id
                .as_deref()
                .is_some_and(|p| KbStore::resolve_merge_target(&merges, p) == focal_id);
            let person_match = entry
                .person_ids
                .iter()
                .any(|p| KbStore::resolve_merge_target(&merges, p) == focal_id);
            let mention_match = !focal_title_lc.is_empty()
                && (crate::kb_index::contains_exact_phrase(
                    &entry.title.to_lowercase(),
                    &focal_title_lc,
                ) || crate::kb_index::contains_exact_phrase(
                    &entry.body.to_lowercase(),
                    &focal_title_lc,
                ));
            if pid_match || person_match || mention_match {
                linked_timeline.push(json!({
                    "id": entry.id,
                    "entry_type": entry.entry_type,
                    "title": entry.title,
                    "body_preview": truncate_chars(&entry.body, 220),
                    "occurred_date": entry.occurred_date,
                    "occurred_time": entry.occurred_time,
                    "todo_status": entry.todo_status,
                    "tags": entry.tags,
                    "source_label": entry.source_label,
                    "work_date": format_work_date(entry.occurred_ms).unwrap_or_else(|| entry.occurred_date.clone()),
                    "recency_status": compute_recency_status(&entry.tags, entry.occurred_ms, ref_now),
                }));
                if linked_timeline.len() >= limit {
                    break;
                }
            }
        }
    }

    Ok(json!({
        "status": "ok",
        "current_date": current_shanghai_date(),
        "hops": hops,
        "focal_node": serialize_node(focal_node, 0),
        "neighbors": neighbors,
        "edges": edges_json,
        "linked_timeline": linked_timeline,
        "citations": citations,
    }))
}

fn is_open_todo_status(entry_type: &str, todo_status: Option<&str>) -> bool {
    match todo_status.map(|s| s.trim().to_ascii_lowercase()) {
        Some(ref s) if matches!(s.as_str(), "done" | "completed" | "cancelled" | "canceled" | "dismissed") => false,
        Some(ref s) if !s.is_empty() => true,
        _ => entry_type.eq_ignore_ascii_case("todo"),
    }
}

fn exec_list_open_commitments(
    root: &DesktopRoot,
    args: &Value,
    cfg: &RetrievalBridgeConfig,
) -> Result<Value, UiError> {
    let kb = root.kb_store_ref();
    let status_filter = args
        .get("status")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "open".into());
    let query_lc = args
        .get("query")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let project_filter = args
        .get("project_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let date_from = args
        .get("date_from")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let date_to = args
        .get("date_to")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 50) as usize;

    let today = current_shanghai_date();
    let ref_now = now_ms();
    let merges = kb.list_merges()?;
    let resolved_project_filter =
        project_filter.map(|pid| KbStore::resolve_merge_target(&merges, pid));
    let archives = kb.list_archives()?;
    let entries = kb.list_timeline_entries(false)?;

    let mut items: Vec<Value> = Vec::new();
    let mut overdue_count = 0usize;

    for entry in entries {
        if !source_allowed_by_cfg(&entry, cfg) {
            continue;
        }
        let is_arch = archives
            .get(&("timeline".into(), entry.id.to_string()))
            .is_some_and(|a| a.archived);
        if is_arch {
            continue;
        }
        let is_todo_item = entry.entry_type.eq_ignore_ascii_case("todo")
            || entry
                .todo_status
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
        if !is_todo_item {
            continue;
        }
        let is_open = is_open_todo_status(&entry.entry_type, entry.todo_status.as_deref());
        match status_filter.as_str() {
            "open" if !is_open => continue,
            "done" if is_open => continue,
            _ => {}
        }
        if let Some(ref target_pid) = resolved_project_filter {
            let entry_pid = entry
                .project_id
                .as_deref()
                .map(|p| KbStore::resolve_merge_target(&merges, p));
            if entry_pid.as_deref() != Some(target_pid.as_str()) {
                continue;
            }
        }
        if let Some(df) = date_from
            && entry.occurred_date.as_str() < df
        {
            continue;
        }
        if let Some(dt) = date_to
            && entry.occurred_date.as_str() > dt
        {
            continue;
        }
        if let Some(ref q) = query_lc
            && !entry.title.to_lowercase().contains(q)
            && !entry.body.to_lowercase().contains(q)
            && !entry.tags.iter().any(|t| t.to_lowercase().contains(q))
        {
            continue;
        }
        let overdue = is_open && !entry.occurred_date.is_empty() && entry.occurred_date < today;
        if overdue {
            overdue_count += 1;
        }
        items.push(json!({
            "id": entry.id,
            "source": "timeline_todo",
            "title": entry.title,
            "body_preview": truncate_chars(&entry.body, 220),
            "occurred_date": entry.occurred_date,
            "occurred_time": entry.occurred_time,
            "project_id": entry.project_id,
            "person_ids": entry.person_ids,
            "tags": entry.tags,
            "todo_status": entry.todo_status.clone().unwrap_or_else(|| if is_open { "open".into() } else { "done".into() }),
            "overdue": overdue,
            "work_date": format_work_date(entry.occurred_ms).unwrap_or_else(|| entry.occurred_date.clone()),
            "recency_status": compute_recency_status(&entry.tags, entry.occurred_ms, ref_now),
        }));
    }

    // Also incorporate active confirmed work tasks from WorkQueue when no strict project/source filter excludes them.
    if project_filter.is_none()
        && cfg.allowed_source_ids.is_none()
        && let Ok(DesktopView::WorkQueue { tasks, .. }) = root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::GetWorkQueue {
                task_after: None,
                candidate_after: None,
            },
        })
    {
        for task in tasks {
            let state_lc = task.state.to_ascii_lowercase();
            let is_open = !matches!(
                state_lc.as_str(),
                "done" | "completed" | "cancelled" | "canceled" | "dismissed" | "archived"
            );
            match status_filter.as_str() {
                "open" if !is_open => continue,
                "done" if is_open => continue,
                _ => {}
            }
            if let Some(ref q) = query_lc
                && !task.title.to_lowercase().contains(q)
                && !task.requirements.iter().any(|r| r.to_lowercase().contains(q))
            {
                continue;
            }
            items.push(json!({
                "id": task.id,
                "source": "work_task",
                "title": task.title,
                "body_preview": truncate_chars(&task.requirements.join("；"), 220),
                "due_display": task.due_display,
                "due_original": task.due_original,
                "todo_status": task.state,
                "overdue": false,
                "read_only": task.read_only,
            }));
        }
    }

    let total_matched = items.len();
    items.truncate(limit);
    Ok(json!({
        "current_date": today,
        "status_filter": status_filter,
        "total_matched": total_matched,
        "overdue_count": overdue_count,
        "commitments": items,
    }))
}

fn exec_get_daily_digest(
    root: &DesktopRoot,
    args: &Value,
    cfg: &RetrievalBridgeConfig,
) -> Result<Value, UiError> {
    let kb = root.kb_store_ref();
    let today = current_shanghai_date();
    let target_date_str = args
        .get("date")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| today.clone());
    let target_date = NaiveDate::parse_from_str(&target_date_str, "%Y-%m-%d")
        .map_err(|_| error("invalid_date", "date 必须是有效的 YYYY-MM-DD 格式。"))?;
    let days = args
        .get("days")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 14) as i64;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(25)
        .clamp(1, 50) as usize;

    let start_date = target_date - chrono::Duration::days(days - 1);
    let date_from = start_date.format("%Y-%m-%d").to_string();
    let date_to = target_date.format("%Y-%m-%d").to_string();
    let ref_now = now_ms();
    let archives = kb.list_archives()?;
    let merges = kb.list_merges()?;
    let overrides = kb.list_overrides()?;

    let mut active_nodes: Vec<Value> = Vec::new();
    let mut node_titles: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_resolved_nodes: BTreeSet<String> = BTreeSet::new();
    let mut all_nodes = kb.list_nodes(false)?;
    all_nodes.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    for raw in all_nodes {
        let resolved_id = KbStore::resolve_merge_target(&merges, &raw.id);
        if resolved_id != raw.id || !seen_resolved_nodes.insert(resolved_id) {
            continue;
        }
        let is_arch = archives
            .get(&("node".into(), raw.id.clone()))
            .is_some_and(|a| a.archived);
        let Some(node) = apply_node_override(raw.clone(), overrides.get(&raw.id)) else {
            continue;
        };
        node_titles.insert(node.id.clone(), node.title.clone());
        if is_arch {
            continue;
        }
        let Some(wd) = format_work_date(node.updated_ms) else {
            continue;
        };
        if wd >= date_from && wd <= date_to && active_nodes.len() < limit {
            active_nodes.push(json!({
                "id": node.id,
                "kind": node.kind,
                "title": node.title,
                "summary": truncate_chars(&node.summary, 200),
                "tags": node.tags,
                "work_date": wd,
                "recency_status": compute_recency_status(&node.tags, node.updated_ms, ref_now),
            }));
        }
    }

    #[derive(Default)]
    struct ProjectRollupAcc {
        timeline_count: usize,
        open_commitment_count: usize,
        overdue_commitment_count: usize,
        voice_bookmark_count: usize,
        recent_titles: Vec<String>,
    }

    let mut project_acc: BTreeMap<Option<String>, ProjectRollupAcc> = BTreeMap::new();
    let mut timeline_project_map: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut timeline_items: Vec<Value> = Vec::new();
    let mut by_entry_type: BTreeMap<String, usize> = BTreeMap::new();
    let mut open_commitments: Vec<Value> = Vec::new();
    let mut allowed_timeline_ids: BTreeSet<String> = BTreeSet::new();
    for entry in kb.list_timeline_entries(false)? {
        if !source_allowed_by_cfg(&entry, cfg) {
            continue;
        }
        let is_arch = archives
            .get(&("timeline".into(), entry.id.to_string()))
            .is_some_and(|a| a.archived);
        if is_arch {
            continue;
        }
        let canonical_pid = entry
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| KbStore::resolve_merge_target(&merges, p));
        let eid_str = entry.id.to_string();
        allowed_timeline_ids.insert(eid_str.clone());
        timeline_project_map.insert(eid_str, canonical_pid.clone());
        if is_open_todo_status(&entry.entry_type, entry.todo_status.as_deref()) {
            let overdue = !entry.occurred_date.is_empty() && entry.occurred_date < today;
            let acc = project_acc.entry(canonical_pid.clone()).or_default();
            acc.open_commitment_count += 1;
            if overdue {
                acc.overdue_commitment_count += 1;
            }
            if open_commitments.len() < 20 {
                open_commitments.push(json!({
                    "id": entry.id,
                    "title": entry.title,
                    "occurred_date": entry.occurred_date,
                    "project_id": canonical_pid,
                    "todo_status": entry.todo_status.clone().unwrap_or_else(|| "open".into()),
                    "overdue": overdue,
                }));
            }
        }
        if entry.occurred_date >= date_from && entry.occurred_date <= date_to {
            *by_entry_type.entry(entry.entry_type.clone()).or_insert(0) += 1;
            let acc = project_acc.entry(canonical_pid.clone()).or_default();
            acc.timeline_count += 1;
            let clean_title = entry.title.trim();
            if !clean_title.is_empty()
                && acc.recent_titles.len() < 4
                && !acc.recent_titles.iter().any(|t| t == clean_title)
            {
                acc.recent_titles.push(truncate_chars(clean_title, 96));
            }
            if timeline_items.len() < limit {
                timeline_items.push(json!({
                    "id": entry.id,
                    "entry_type": entry.entry_type,
                    "title": entry.title,
                    "body_preview": truncate_chars(&entry.body, 220),
                    "occurred_date": entry.occurred_date,
                    "occurred_time": entry.occurred_time,
                    "project_id": canonical_pid,
                    "todo_status": entry.todo_status,
                    "tags": entry.tags,
                    "source_label": entry.source_label,
                    "work_date": format_work_date(entry.occurred_ms).unwrap_or_else(|| entry.occurred_date.clone()),
                    "recency_status": compute_recency_status(&entry.tags, entry.occurred_ms, ref_now),
                }));
            }
        }
    }

    let mut voice_bookmark_rollup: BTreeMap<String, usize> = BTreeMap::new();
    let mut voice_bookmarks: Vec<Value> = Vec::new();
    if let Ok(DesktopView::VoiceBookmarks { bookmarks }) = root.list_voice_bookmarks_impl(None, None) {
        for bm in bookmarks {
            if !format_work_date(bm.created_at)
                .is_some_and(|d| d >= date_from && d <= date_to)
                || !bookmark_allowed_by_cfg(&bm, cfg, &allowed_timeline_ids)
            {
                continue;
            }
            let cat = if bm.category.trim().is_empty() {
                "highlight".to_owned()
            } else {
                bm.category.trim().to_ascii_lowercase()
            };
            *voice_bookmark_rollup.entry(cat).or_insert(0) += 1;
            let bm_pid = bm
                .timeline_entry_id
                .as_deref()
                .and_then(|tid| timeline_project_map.get(tid))
                .cloned()
                .flatten();
            project_acc.entry(bm_pid).or_default().voice_bookmark_count += 1;
            if voice_bookmarks.len() < limit
                && let Ok(v) = serde_json::to_value(&bm)
            {
                voice_bookmarks.push(v);
            }
        }
    }

    let mut rollup_rows: Vec<(Option<String>, String, ProjectRollupAcc)> = project_acc
        .into_iter()
        .filter(|(_, a)| {
            a.timeline_count > 0 || a.open_commitment_count > 0 || a.voice_bookmark_count > 0
        })
        .map(|(pid, acc)| {
            let title = match pid.as_deref() {
                Some(id) => node_titles
                    .get(id)
                    .cloned()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| id.to_owned()),
                None => "未归属项目".to_owned(),
            };
            (pid, title, acc)
        })
        .collect();
    rollup_rows.sort_by(|(pa, ta, aa), (pb, tb, ab)| {
        let a_grouped = pa.is_some();
        let b_grouped = pb.is_some();
        let a_activity = aa.timeline_count + aa.open_commitment_count + aa.voice_bookmark_count;
        let b_activity = ab.timeline_count + ab.open_commitment_count + ab.voice_bookmark_count;
        b_grouped
            .cmp(&a_grouped)
            .then_with(|| b_activity.cmp(&a_activity))
            .then_with(|| ab.overdue_commitment_count.cmp(&aa.overdue_commitment_count))
            .then_with(|| ta.cmp(tb))
    });
    let project_rollups: Vec<Value> = rollup_rows
        .into_iter()
        .take(16)
        .map(|(pid, title, acc)| {
            json!({
                "project_id": pid,
                "project_title": title,
                "timeline_count": acc.timeline_count,
                "open_commitment_count": acc.open_commitment_count,
                "overdue_commitment_count": acc.overdue_commitment_count,
                "voice_bookmark_count": acc.voice_bookmark_count,
                "recent_titles": acc.recent_titles,
            })
        })
        .collect();

    Ok(json!({
        "current_date": today,
        "date_from": date_from,
        "date_to": date_to,
        "days": days,
        "stats": {
            "timeline_count": timeline_items.len(),
            "active_node_count": active_nodes.len(),
            "open_commitment_count": open_commitments.len(),
            "voice_bookmark_count": voice_bookmarks.len(),
            "by_entry_type": by_entry_type,
        },
        "timeline_entries": timeline_items,
        "active_nodes": active_nodes,
        "open_commitments": open_commitments,
        "voice_bookmarks": voice_bookmarks,
        "project_rollups": project_rollups,
        "voice_bookmark_rollup": voice_bookmark_rollup,
    }))
}

/// Shared Desktop IPC adapter for `DesktopAction::KbGetDailyDigest` (Single Source of Truth
/// with `AppControlRegistry`'s `memoweave_kb_query::get_daily_digest`).
pub(crate) fn kb_get_daily_digest_ipc(
    root: &DesktopRoot,
    date: Option<&str>,
    days: Option<u8>,
    limit: Option<u32>,
) -> Result<DesktopView, UiError> {
    if !root.profile().memory_allowed(Stage::QueryDisplay) {
        return Err(error(
            "memory_disabled",
            "本机工作记忆当前未开启，无法生成工作日报。",
        ));
    }
    let cfg = root.build_app_control_retrieval_config();
    let val = exec_get_daily_digest(
        root,
        &json!({
            "date": date,
            "days": days,
            "limit": limit,
        }),
        &cfg,
    )?;
    let digest: memoweave_desktop::KbDailyDigestView = serde_json::from_value(val)
        .map_err(|_| error("serialize_failed", "序列化工作日报结果失败。"))?;
    Ok(DesktopView::KbDailyDigest { digest })
}

/// Shared Desktop IPC adapter for `DesktopAction::KbListOpenCommitments` (Single Source of Truth
/// with `AppControlRegistry`'s `memoweave_kb_query::list_open_commitments`).
pub(crate) fn kb_list_open_commitments_ipc(
    root: &DesktopRoot,
    status: Option<&str>,
    query: Option<&str>,
    project_id: Option<&str>,
    date_from: Option<&str>,
    date_to: Option<&str>,
    limit: Option<u32>,
) -> Result<DesktopView, UiError> {
    if !root.profile().memory_allowed(Stage::QueryDisplay) {
        return Err(error(
            "memory_disabled",
            "本机工作记忆当前未开启，无法读取待办与承诺清单。",
        ));
    }
    let cfg = root.build_app_control_retrieval_config();
    let val = exec_list_open_commitments(
        root,
        &json!({
            "status": status,
            "query": query,
            "project_id": project_id,
            "date_from": date_from,
            "date_to": date_to,
            "limit": limit,
        }),
        &cfg,
    )?;
    let result: memoweave_desktop::KbOpenCommitmentsView = serde_json::from_value(val)
        .map_err(|_| error("serialize_failed", "序列化待办清单结果失败。"))?;
    Ok(DesktopView::KbOpenCommitments { result })
}

/// Shared Desktop IPC adapter for `DesktopAction::KbCompleteCommitment` (Single Source of Truth
/// with `AppControlRegistry`'s `memoweave_kb_manage::complete_commitment`).
pub(crate) fn kb_complete_commitment_ipc(
    root: &DesktopRoot,
    entry_id: EntityId,
    todo_status: &str,
    note: Option<&str>,
) -> Result<DesktopView, UiError> {
    if root.is_globally_stopped() {
        return Err(error(
            "global_work_stopped",
            "已处于全局紧急停止状态，当前禁止修改待办与承诺状态。",
        ));
    }
    if !root.profile().memory_allowed(Stage::QueryDisplay) {
        return Err(error(
            "memory_disabled",
            "本机工作记忆当前未开启，无法修改待办状态。",
        ));
    }
    let val = exec_kb_manage(
        root,
        &json!({
            "action": "complete_commitment",
            "entry_id": entry_id.to_string(),
            "todo_status": todo_status,
            "note": note,
        }),
    )?;
    let result: memoweave_desktop::KbCommitmentCompletedView = serde_json::from_value(val)
        .map_err(|_| error("serialize_failed", "序列化待办更新结果失败。"))?;
    Ok(DesktopView::KbCommitmentCompleted { result })
}

fn exec_kb_query(root: &DesktopRoot, args: &Value) -> Result<Value, UiError> {
    exec_kb_query_with_cfg(root, args, None)
}

pub(crate) fn exec_kb_query_with_cfg(
    root: &DesktopRoot,
    args: &Value,
    bridge_cfg: Option<&RetrievalBridgeConfig>,
) -> Result<Value, UiError> {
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
    if bridge_cfg.is_some_and(|cfg| cfg.retrieval_scope != UseScope::LongTerm) {
        return Err(error(
            "memory_scope_not_authorized",
            "当前对话未授权读取长期工作记忆。",
        ));
    }
    let resolve_cfg = || -> std::borrow::Cow<'_, RetrievalBridgeConfig> {
        if let Some(cfg) = bridge_cfg {
            std::borrow::Cow::Borrowed(cfg)
        } else {
            std::borrow::Cow::Owned(root.build_app_control_retrieval_config())
        }
    };
    match action {
        "search_memory" => {
            let cfg = resolve_cfg();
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
            let cfg = resolve_cfg();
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
            let cfg = resolve_cfg();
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
            let cfg = resolve_cfg();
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
            let cfg = resolve_cfg();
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
            let cfg = resolve_cfg();
            let source_id = args.get("source_id").and_then(Value::as_str);
            let timeline_entry_id = args.get("timeline_entry_id").and_then(Value::as_str);
            let kb = root.kb_store_ref();
            let archives = kb.list_archives()?;
            let mut allowed_timeline_ids: BTreeSet<String> = BTreeSet::new();
            for entry in kb.list_timeline_entries(false)? {
                if !source_allowed_by_cfg(&entry, &cfg) {
                    continue;
                }
                let is_arch = archives
                    .get(&("timeline".into(), entry.id.to_string()))
                    .is_some_and(|a| a.archived);
                if is_arch {
                    continue;
                }
                allowed_timeline_ids.insert(entry.id.to_string());
            }
            let view = match root.list_voice_bookmarks_impl(source_id, timeline_entry_id)? {
                DesktopView::VoiceBookmarks { bookmarks } => {
                    let filtered = bookmarks
                        .into_iter()
                        .filter(|bm| bookmark_allowed_by_cfg(bm, &cfg, &allowed_timeline_ids))
                        .collect();
                    DesktopView::VoiceBookmarks {
                        bookmarks: filtered,
                    }
                }
                other => other,
            };
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        "get_node_neighborhood" => {
            let cfg = resolve_cfg();
            exec_get_node_neighborhood(root, args, &cfg)
        }
        "list_open_commitments" => {
            let cfg = resolve_cfg();
            exec_list_open_commitments(root, args, &cfg)
        }
        "get_daily_digest" => {
            let cfg = resolve_cfg();
            exec_get_daily_digest(root, args, &cfg)
        }
        "estimate_weave_cost" => {
            let scope = args.get("scope").and_then(Value::as_str);
            let estimate = root.kb_estimate_weave_cost_impl(scope)?;
            serde_json::to_value(estimate)
                .map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        "get_weave_status" => {
            let run_id = args.get("run_id").and_then(Value::as_str);
            let run = root.kb_get_weave_status_impl(run_id)?;
            Ok(json!({ "run": run }))
        }
        "list_workstreams" => {
            let cfg = resolve_cfg();
            let include_archived = args
                .get("include_archived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(24)
                .clamp(1, 50) as usize;
            let view = root.kb_list_workstreams_scoped(include_archived, limit, &cfg)?;
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        "list_weave_insights" => {
            let cfg = resolve_cfg();
            let status = args.get("status").and_then(Value::as_str);
            let kind_filter = args.get("kind_filter").and_then(Value::as_str);
            let workstream_id = args.get("workstream_id").and_then(Value::as_str);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(40)
                .clamp(1, 50) as usize;
            let view = root.kb_list_weave_insights_scoped(
                status,
                kind_filter,
                workstream_id,
                limit,
                &cfg,
            )?;
            serde_json::to_value(view).map_err(|_| error("serialize_failed", "序列化结果失败。"))
        }
        _ => Err(error(
            "invalid_action",
            "memoweave_kb_query 仅支持 search_memory、query_kg、filter_timeline、get_source_slice、list_visual_sources、build_nodes_chat_context、backlinks、health_report、list_watched_folders、list_voice_bookmarks、get_node_neighborhood、list_open_commitments、get_daily_digest、estimate_weave_cost、get_weave_status、list_workstreams 或 list_weave_insights。",
        )),
    }
}

fn risk_kb_manage(args: &Value) -> RiskTier {
    match args.get("action").and_then(Value::as_str).unwrap_or("") {
        "suggest_grooming" => RiskTier::ReadOnly,
        "start_deep_weave" | "resume_deep_weave" => RiskTier::ApprovalRequired,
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
    if !root.profile().memory_allowed(Stage::QueryDisplay) {
        return Err(error(
            "memory_disabled",
            "本机工作记忆当前未开启，无法管理或修改知识库。",
        ));
    }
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
        "complete_commitment" => {
            let raw_id = args
                .get("entry_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    error("invalid_arguments", "complete_commitment 需要提供 entry_id。")
                })?;
            let normalized_id = raw_id.strip_prefix("timeline:").unwrap_or(raw_id);
            let entry_id: EntityId = serde_json::from_value(json!(normalized_id))
                .map_err(|_| error("invalid_arguments", "entry_id 不是有效的 UUID。"))?;
            let target_status = args
                .get("todo_status")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "done".into());
            if !matches!(target_status.as_str(), "done" | "open" | "cancelled") {
                return Err(error(
                    "invalid_arguments",
                    "complete_commitment 的 todo_status 仅支持 done、open 或 cancelled。",
                ));
            }
            let existing = root
                .kb_store_ref()
                .get_timeline_entry(entry_id)?
                .ok_or_else(|| error("entry_not_found", "未找到对应的待办记录。"))?;
            let previous_status = existing.todo_status.clone();
            let updated_body = args
                .get("note")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|n| {
                    if existing.body.trim().is_empty() {
                        n.to_owned()
                    } else {
                        format!("{}\n{}", existing.body.trim_end(), n)
                    }
                });
            let input = KbUpdateTimelineEntryInput {
                entry_id,
                entry_type: None,
                title: None,
                body: updated_body,
                occurred_date: None,
                occurred_time: None,
                tags: None,
                project_id: None,
                person_ids: None,
                todo_status: Some(Some(target_status.clone())),
            };
            let entry = root.kb_update_timeline_entry_impl(&input)?;
            Ok(json!({
                "entry": entry,
                "previous_status": previous_status,
                "current_status": target_status,
                "undo_available": true,
            }))
        }
        "quick_capture_note" => {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| error("invalid_arguments", "quick_capture_note 需要提供非空 title。"))?
                .to_owned();
            let body = args
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            let entry_type = args
                .get("entry_type")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "note".into());
            if !matches!(entry_type.as_str(), "note" | "todo" | "decision" | "meeting") {
                return Err(error(
                    "invalid_arguments",
                    "quick_capture_note 的 entry_type 仅支持 note、todo、decision 或 meeting。",
                ));
            }
            let now_local = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
            let occurred_date = args
                .get("occurred_date")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| now_local.format("%Y-%m-%d").to_string());
            let occurred_time = args
                .get("occurred_time")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| now_local.format("%H:%M").to_string());
            let tags = req_str_array(args, "tags");
            let project_id = args
                .get("project_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let person_ids = req_str_array(args, "person_ids");
            let todo_status = args
                .get("todo_status")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| (entry_type == "todo").then(|| "open".to_owned()));
            let entry = root.kb_create_timeline_entry_impl(&KbCreateTimelineEntryInput {
                entry_type: entry_type.clone(),
                title: title.clone(),
                body: body.clone(),
                occurred_date,
                occurred_time,
                tags: tags.clone(),
                project_id: project_id.clone(),
                person_ids,
                todo_status,
            })?;
            let create_node = args
                .get("create_kg_node")
                .and_then(Value::as_bool)
                .unwrap_or(entry_type == "decision");
            let node = if create_node {
                let node_kind = if entry_type == "decision" {
                    "decision"
                } else if entry_type == "todo" {
                    "task"
                } else {
                    "note"
                };
                Some(root.kb_create_node_impl(&KbCreateNodeInput {
                    kind: node_kind.to_owned(),
                    title,
                    summary: body,
                    tags,
                    aliases: vec![],
                    project_id,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                })?)
            } else {
                None
            };
            Ok(json!({
                "entry": entry,
                "node": node,
                "undo_available": true,
            }))
        }
        "start_deep_weave" => {
            let scope = args.get("scope").and_then(Value::as_str);
            let confirmed_token_estimate = args
                .get("confirmed_token_estimate")
                .and_then(Value::as_u64);
            let max_token_budget = args.get("max_token_budget").and_then(Value::as_u64);
            let engine_override = args.get("engine_override").and_then(Value::as_str);
            let run = root.kb_start_weave_run_impl(
                scope,
                confirmed_token_estimate,
                max_token_budget,
                engine_override,
            )?;
            Ok(json!({ "run": run }))
        }
        "resume_deep_weave" => {
            let run_id = args
                .get("run_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    error("invalid_arguments", "resume_deep_weave 需要提供 run_id。")
                })?;
            let max_token_budget = args.get("max_token_budget").and_then(Value::as_u64);
            let run = root.kb_resume_weave_run_impl(run_id, max_token_budget)?;
            Ok(json!({ "run": run }))
        }
        "pause_or_cancel_deep_weave" => {
            let run_id = args
                .get("run_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    error(
                        "invalid_arguments",
                        "pause_or_cancel_deep_weave 需要提供 run_id。",
                    )
                })?;
            let cancel = args
                .get("cancel")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let run = root.kb_pause_or_cancel_weave_run_impl(run_id, cancel)?;
            Ok(json!({ "run": run }))
        }
        "resolve_weave_insight" => {
            let insight_id = args
                .get("insight_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    error(
                        "invalid_arguments",
                        "resolve_weave_insight 需要提供 insight_id。",
                    )
                })?;
            let status = args
                .get("status")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    error(
                        "invalid_arguments",
                        "resolve_weave_insight 需要提供 status（active/accepted/dismissed/resolved）。",
                    )
                })?;
            let note = args.get("note").and_then(Value::as_str);
            let (insight, active_count) =
                root.kb_resolve_weave_insight_impl(insight_id, status, note)?;
            Ok(json!({
                "insight": insight,
                "active_count": active_count,
                "undo_available": true,
            }))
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
            description: "Read-only queries across MemoWeave memory sources, knowledge graph (up to 2 hops & ego-centered node neighborhood with evidence citations), timeline records, open commitments/todos, daily/recent work digests, bounded source text slices, opt-in visual sources, multi-node chat context summaries, bidirectional node backlinks/unlinked mentions, KB health report, watched project folders, and voice highlight bookmarks. Results include work_date & recency_status (and current_date + temporal_guidance on recency queries) so historical imported archives are never confused with active recent work.",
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
                            "list_voice_bookmarks",
                            "get_node_neighborhood",
                            "list_open_commitments",
                            "get_daily_digest",
                            "estimate_weave_cost",
                            "get_weave_status",
                            "list_workstreams",
                            "list_weave_insights"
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
                        "description": "Graph traversal depth for query_kg or get_node_neighborhood (1 or 2)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "Maximum number of items to return."
                    },
                    "source_kind": {
                        "type": "string",
                        "description": "Optional source kind filter."
                    },
                    "date_from": {
                        "type": "string",
                        "description": "Inclusive start date YYYY-MM-DD for filter_timeline or list_open_commitments."
                    },
                    "date_to": {
                        "type": "string",
                        "description": "Inclusive end date YYYY-MM-DD for filter_timeline or list_open_commitments."
                    },
                    "date": {
                        "type": "string",
                        "description": "Anchor date YYYY-MM-DD for get_daily_digest (defaults to today in Asia/Shanghai)."
                    },
                    "days": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 14,
                        "description": "Number of days ending on date for get_daily_digest (1-14, default 1). Includes per-project rollups, open commitments, and voice bookmark rollups."
                    },
                    "project_id": {
                        "type": "string",
                        "description": "Optional project node ID filter for list_open_commitments."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["open", "done", "all", "active", "accepted", "resolved", "dismissed"],
                        "description": "Status filter for list_open_commitments (open/done/all) or list_weave_insights (active/accepted/resolved/dismissed/all)."
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["recent_7d", "recent_30d", "all", "incremental"],
                        "description": "Weave scope for estimate_weave_cost."
                    },
                    "run_id": {
                        "type": "string",
                        "description": "Optional weave run ID for get_weave_status."
                    },
                    "kind_filter": {
                        "type": "string",
                        "description": "Optional insight kind filter for list_weave_insights (hidden_dependency, contradiction_or_supersession, recurring_bottleneck, orphan_commitment_or_drift, prioritized_next_action)."
                    },
                    "workstream_id": {
                        "type": "string",
                        "description": "Optional workstream ID filter for list_weave_insights."
                    },
                    "include_timeline": {
                        "type": "boolean",
                        "description": "For get_node_neighborhood: include linked timeline entries (default true)."
                    },
                    "include_archived": {
                        "type": "boolean",
                        "description": "For get_node_neighborhood: include archived items (default false)."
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
                        "description": "Knowledge graph node ID for backlinks or get_node_neighborhood."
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
            description: "Manage MemoWeave knowledge graph nodes, edges, unlinked mention links, audio project re-assignment, timeline entries, quick note/decision/todo capture, commitment status completion, archiving, grooming proposals, and undo/redo. Graph mutations are reversible via action='undo'.",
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
                            "reassign_audio_project",
                            "complete_commitment",
                            "quick_capture_note",
                            "start_deep_weave",
                            "resume_deep_weave",
                            "pause_or_cancel_deep_weave",
                            "resolve_weave_insight"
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
                    "create_kg_node": { "type": "boolean", "description": "For quick_capture_note: also create a linked KG node (defaults true for decision)." },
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
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["recent_7d", "recent_30d", "all", "incremental"],
                        "description": "Scope for start_deep_weave."
                    },
                    "confirmed_token_estimate": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Confirmed upfront token estimate from estimate_weave_cost for start_deep_weave."
                    },
                    "max_token_budget": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 10000000,
                        "description": "Optional hard token ceiling for start_deep_weave or resume_deep_weave. Pass 0 for unlimited (no cap); omit to default to 150000 on start or keep existing ceiling on resume."
                    },
                    "engine_override": {
                        "type": "string",
                        "description": "Optional engine selector ('builtin' or 'external') for start_deep_weave."
                    },
                    "run_id": {
                        "type": "string",
                        "description": "Target deep-weave run ID for resume_deep_weave or pause_or_cancel_deep_weave."
                    },
                    "cancel": {
                        "type": "boolean",
                        "description": "For pause_or_cancel_deep_weave: true to cancel, false to pause."
                    },
                    "insight_id": {
                        "type": "string",
                        "description": "Target insight ID for resolve_weave_insight."
                    },
                    "status": {
                        "type": "string",
                        "enum": ["active", "accepted", "dismissed", "resolved"],
                        "description": "Target status for resolve_weave_insight."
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
