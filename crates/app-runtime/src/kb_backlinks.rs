//! Bidirectional Backlinks & Unlinked Mentions scanner and undoable mention linking.
use crate::{
    desktop_root::{DesktopRoot, kb_graph_ops::relation_to_label},
    kb_store::{KbStore, StoredKbEdge, now_ms},
    kb_undo::KbUndoOp,
};
use memoweave_desktop::{
    DesktopView, KbArchiveMode, KbBacklinkItem, KbGraphQuery, KbUnlinkedMentionItem, UiError, error,
};
use memoweave_domain::{EntityId, RunId};
use memoweave_policy::Stage;
use std::collections::{BTreeMap, BTreeSet};

const MAX_UNLINKED_MENTIONS: usize = 25;

const STOP_TERMS: &[&str] = &[
    "项目", "会议", "工作", "记录", "文档", "报告", "方案", "计划", "总结", "笔记", "通知", "资料",
    "问题", "任务", "进度", "今天", "明天", "昨天", "本周", "本月", "今年", "大家", "我们", "他们",
    "公司", "部门", "团队", "系统", "功能", "数据", "需求", "测试", "开发", "设计", "时间", "内容",
    "信息", "情况", "结果", "原因", "建议", "处理", "分析", "整理", "同步", "确认", "待办", "归档",
    "其他", "其他项", "未知", "默认", "示例", "附件", "语音", "录音", "截图", "窗口", "备注",
    "the", "and", "for", "with", "this", "that", "from", "have", "will", "note", "todo", "test",
    "doc", "file", "task", "work", "item", "user", "plan", "data", "info", "none", "null", "true",
    "false", "meeting", "project", "report", "update", "review", "status", "summary",
];

fn is_stop_term(term_lc: &str) -> bool {
    STOP_TERMS.contains(&term_lc)
}

/// Collects deduplicated candidate search terms (`(display_term, lower_term)`) from node title and aliases.
/// Requires `>= 2` chars and excludes generic stop-terms; sorted longest-first for best match precision.
pub(crate) fn collect_search_terms(title: &str, aliases: &[String]) -> Vec<(String, String)> {
    let mut seen = BTreeSet::new();
    let mut terms: Vec<(String, String)> = Vec::new();
    for raw in std::iter::once(title).chain(aliases.iter().map(String::as_str)) {
        let clean = raw.trim();
        let char_len = clean.chars().count();
        if char_len < 2 {
            continue;
        }
        if clean.chars().all(|c| c.is_ascii_digit() || c.is_ascii_punctuation() || c.is_whitespace())
        {
            continue;
        }
        let lower = clean.to_lowercase();
        if is_stop_term(&lower) {
            continue;
        }
        if seen.insert(lower.clone()) {
            terms.push((clean.to_owned(), lower));
        }
    }
    terms.sort_by(|a, b| {
        b.1.chars()
            .count()
            .cmp(&a.1.chars().count())
            .then_with(|| a.1.cmp(&b.1))
    });
    terms
}

fn is_ascii_word_term(term: &str) -> bool {
    term.is_ascii() && term.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn find_bounded_match(hay_lc: &str, needle_lc: &str, ascii_word: bool) -> Option<usize> {
    if needle_lc.is_empty() || hay_lc.is_empty() {
        return None;
    }
    let mut search_from = 0usize;
    while search_from <= hay_lc.len() {
        let rel = hay_lc[search_from..].find(needle_lc)?;
        let pos = search_from + rel;
        if !ascii_word {
            return Some(pos);
        }
        let before_ok = hay_lc[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let after_pos = pos + needle_lc.len();
        let after_ok = hay_lc[after_pos..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return Some(pos);
        }
        let next_step = hay_lc[pos..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(1);
        search_from = pos.saturating_add(next_step);
    }
    None
}

fn clean_single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_excerpt(text: &str, max_chars: usize) -> String {
    let clean = clean_single_line(text);
    let count = clean.chars().count();
    if count <= max_chars {
        clean
    } else {
        format!(
            "{}…",
            clean
                .chars()
                .take(max_chars.saturating_sub(1))
                .collect::<String>()
        )
    }
}

fn extract_match_excerpt(haystack: &str, match_byte_in_lc: usize, needle_lc_len: usize) -> String {
    let hay_lc = haystack.to_lowercase();
    let prefix_chars = hay_lc[..match_byte_in_lc.min(hay_lc.len())].chars().count();
    let needle_chars = hay_lc
        [match_byte_in_lc.min(hay_lc.len())..(match_byte_in_lc + needle_lc_len).min(hay_lc.len())]
        .chars()
        .count()
        .max(1);
    let orig_chars: Vec<char> = haystack.chars().collect();
    if orig_chars.is_empty() {
        return String::new();
    }
    let start = prefix_chars.saturating_sub(42);
    let end = (prefix_chars + needle_chars + 64).min(orig_chars.len());
    let slice: String = orig_chars[start.min(orig_chars.len())..end]
        .iter()
        .collect();
    let cleaned = clean_single_line(&slice);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&cleaned);
    if end < orig_chars.len() {
        out.push('…');
    }
    out
}

/// Returns `(matched_display_term, excerpt)` if any search term appears in `haystack`.
pub(crate) fn find_unlinked_mention_term(
    haystack: &str,
    terms: &[(String, String)],
) -> Option<(String, String)> {
    if haystack.trim().is_empty() || terms.is_empty() {
        return None;
    }
    let hay_lc = haystack.to_lowercase();
    for (display, lower) in terms {
        let ascii_word = is_ascii_word_term(lower);
        if let Some(pos) = find_bounded_match(&hay_lc, lower, ascii_word) {
            let excerpt = extract_match_excerpt(haystack, pos, lower.len());
            return Some((display.clone(), excerpt));
        }
    }
    None
}

impl DesktopRoot {
    /// Returns bidirectional backlinks (already-linked nodes & timeline entries) and
    /// unlinked mentions (fast local scan across timeline entries, voice transcripts,
    /// and other active KG nodes mentioning the node title/aliases without an existing link).
    pub(crate) fn kb_get_node_backlinks_impl(
        &self,
        raw_node_id: &str,
    ) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "请先在「设置 → 记忆与资料 → 工作记忆与备份清理」开启本机工作记忆。",
            ));
        }
        let requested_id = raw_node_id.trim();
        if requested_id.is_empty() {
            return Err(error("invalid_node_id", "请指定有效的知识节点 ID。"));
        }
        let kb = self.kb_store_ref();
        let merges = kb.list_merges()?;
        let canon_id = KbStore::resolve_merge_target(&merges, requested_id);

        let snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let target_node = snap
            .nodes
            .iter()
            .find(|n| n.id == canon_id || n.id == requested_id)
            .cloned()
            .ok_or_else(|| error("node_not_found", "未找到指定的知识节点。"))?;
        let effective_id = target_node.id.clone();

        let node_by_id: BTreeMap<&str, &memoweave_desktop::KbGraphNode> = snap
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n))
            .collect();

        // Map stored node updated_ms for recency ordering of unlinked node mentions.
        let stored_updated_ms: BTreeMap<String, i64> = kb
            .list_nodes(false)
            .unwrap_or_default()
            .into_iter()
            .map(|n| (n.id, n.updated_ms))
            .collect();

        let mut backlinks: Vec<KbBacklinkItem> = Vec::new();
        let mut linked_node_ids: BTreeSet<String> = BTreeSet::from([effective_id.clone()]);
        let mut backlink_node_seen: BTreeSet<(String, String)> = BTreeSet::new();

        // 1. Linked KG nodes from resolved graph edges (bidirectional: incoming + outgoing).
        for edge in &snap.edges {
            let (other_id, rel_lbl) = if edge.to == effective_id {
                (&edge.from, edge.relation_label.clone())
            } else if edge.from == effective_id {
                (&edge.to, edge.relation_label.clone())
            } else {
                continue;
            };
            linked_node_ids.insert(other_id.clone());
            if !backlink_node_seen.insert((other_id.clone(), rel_lbl.clone())) {
                continue;
            }
            if let Some(other) = node_by_id.get(other_id.as_str()) {
                let excerpt = if !other.summary.trim().is_empty() {
                    truncate_excerpt(&other.summary, 140)
                } else if !other.tags.is_empty() {
                    other.tags.join(" · ")
                } else {
                    String::new()
                };
                backlinks.push(KbBacklinkItem {
                    source_kind: "node".into(),
                    id: other.id.clone(),
                    title: other.label.clone(),
                    relation_label: rel_lbl,
                    excerpt,
                    date_hint: other.time_label.clone(),
                });
            }
        }
        // Also capture nodes with explicit `project_id == effective_id` even if no explicit edge exists.
        for other in &snap.nodes {
            if other.id == effective_id || other.archived {
                continue;
            }
            let proj_match = other
                .project_id
                .as_deref()
                .map(|p| KbStore::resolve_merge_target(&merges, p))
                .is_some_and(|p| p == effective_id);
            if proj_match && linked_node_ids.insert(other.id.clone()) {
                backlinks.push(KbBacklinkItem {
                    source_kind: "node".into(),
                    id: other.id.clone(),
                    title: other.label.clone(),
                    relation_label: "归属项目".into(),
                    excerpt: truncate_excerpt(&other.summary, 140),
                    date_hint: other.time_label.clone(),
                });
            }
        }

        // 2. Explicit `timeline:<id>` <-> `effective_id` edges stored in `kbg_edges`.
        let mut timeline_edge_labels: BTreeMap<String, String> = BTreeMap::new();
        for se in kb.list_edges(false).unwrap_or_default() {
            let from_canon = KbStore::resolve_merge_target(&merges, &se.from_id);
            let to_canon = KbStore::resolve_merge_target(&merges, &se.to_id);
            if to_canon == effective_id
                && let Some(tid) = se.from_id.strip_prefix("timeline:")
            {
                timeline_edge_labels
                    .entry(tid.to_owned())
                    .or_insert_with(|| se.relation_label.clone());
            } else if from_canon == effective_id
                && let Some(tid) = se.to_id.strip_prefix("timeline:")
            {
                timeline_edge_labels
                    .entry(tid.to_owned())
                    .or_insert_with(|| se.relation_label.clone());
            }
        }

        let archives = kb.list_archives().unwrap_or_default();
        let timeline_entries = kb.list_timeline_entries(false).unwrap_or_default();
        let mut linked_timeline_ids: BTreeSet<String> = BTreeSet::new();

        for entry in &timeline_entries {
            if entry.deleted || entry.entry_type == "tombstone" {
                continue;
            }
            let eid_str = entry.id.to_string();
            let linked_by_project = entry
                .project_id
                .as_deref()
                .map(|p| KbStore::resolve_merge_target(&merges, p))
                .is_some_and(|p| p == effective_id);
            let linked_by_person = entry
                .person_ids
                .iter()
                .any(|p| KbStore::resolve_merge_target(&merges, p) == effective_id);
            let edge_label = timeline_edge_labels.get(&eid_str).cloned();

            if linked_by_project || linked_by_person || edge_label.is_some() {
                linked_timeline_ids.insert(eid_str.clone());
                let rel_label = edge_label.unwrap_or_else(|| {
                    if linked_by_project {
                        "归属项目".into()
                    } else {
                        "涉及人物".into()
                    }
                });
                let date_hint = format!("{} {}", entry.occurred_date, entry.occurred_time)
                    .trim()
                    .to_owned();
                backlinks.push(KbBacklinkItem {
                    source_kind: "timeline".into(),
                    id: eid_str,
                    title: entry.title.clone(),
                    relation_label: rel_label,
                    excerpt: truncate_excerpt(&entry.body, 140),
                    date_hint: (!date_hint.is_empty()).then_some(date_hint),
                });
            }
        }

        // Sort backlinks cleanly: timeline items (newest first), then KG nodes by title.
        backlinks.sort_by(|a, b| {
            let a_tl = a.source_kind == "timeline";
            let b_tl = b.source_kind == "timeline";
            b_tl.cmp(&a_tl)
                .then_with(|| b.date_hint.cmp(&a.date_hint))
                .then_with(|| a.title.cmp(&b.title))
        });

        // 3. Fast local scan for unlinked mentions (timeline entries, voice transcripts, active KG nodes).
        let search_terms = collect_search_terms(&target_node.label, &target_node.aliases);
        let mut mention_candidates: Vec<(i64, KbUnlinkedMentionItem)> = Vec::new();

        if !search_terms.is_empty() {
            // 3a. Active non-deleted timeline entries (including voice transcripts) without an existing link.
            for entry in &timeline_entries {
                if entry.deleted || entry.entry_type == "tombstone" {
                    continue;
                }
                let eid_str = entry.id.to_string();
                if linked_timeline_ids.contains(&eid_str) {
                    continue;
                }
                if archives
                    .get(&("timeline".into(), eid_str.clone()))
                    .is_some_and(|a| a.archived)
                {
                    continue;
                }
                let haystack = format!("{}\n{}", entry.title, entry.body);
                if let Some((matched_term, excerpt)) =
                    find_unlinked_mention_term(&haystack, &search_terms)
                {
                    let date_hint = format!("{} {}", entry.occurred_date, entry.occurred_time)
                        .trim()
                        .to_owned();
                    mention_candidates.push((
                        entry.occurred_ms,
                        KbUnlinkedMentionItem {
                            target_kind: "timeline".into(),
                            target_id: eid_str,
                            title: entry.title.clone(),
                            matched_term,
                            excerpt,
                            date_hint: (!date_hint.is_empty()).then_some(date_hint),
                        },
                    ));
                }
            }

            // 3b. Other active KG nodes without an existing edge to `effective_id`.
            for other in &snap.nodes {
                if other.archived || linked_node_ids.contains(&other.id) {
                    continue;
                }
                let haystack = format!(
                    "{}\n{}\n{}",
                    other.label,
                    other.summary,
                    other.tags.join(" ")
                );
                if let Some((matched_term, excerpt)) =
                    find_unlinked_mention_term(&haystack, &search_terms)
                {
                    let recency = stored_updated_ms.get(&other.id).copied().unwrap_or(0);
                    mention_candidates.push((
                        recency,
                        KbUnlinkedMentionItem {
                            target_kind: "node".into(),
                            target_id: other.id.clone(),
                            title: other.label.clone(),
                            matched_term,
                            excerpt,
                            date_hint: other.time_label.clone(),
                        },
                    ));
                }
            }
        }

        mention_candidates.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.target_kind.cmp(&b.1.target_kind))
                .then_with(|| a.1.target_id.cmp(&b.1.target_id))
        });
        let unlinked_mentions: Vec<KbUnlinkedMentionItem> = mention_candidates
            .into_iter()
            .take(MAX_UNLINKED_MENTIONS)
            .map(|(_, item)| item)
            .collect();

        Ok(DesktopView::KbNodeBacklinks {
            node_id: effective_id,
            backlinks,
            unlinked_mentions,
        })
    }

    /// Converts an unlinked mention (another KG node or a timeline entry) into an explicit
    /// KG edge / timeline-node association, recorded as an undoable step in `kb_undo`.
    pub(crate) fn kb_link_mention_impl(
        &self,
        raw_node_id: &str,
        raw_target_kind: &str,
        raw_target_id: &str,
        relation: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再关联知识提及。",
            ));
        }
        let node_id_trim = raw_node_id.trim();
        let target_kind = raw_target_kind.trim().to_ascii_lowercase();
        let target_id_trim = raw_target_id.trim();
        if node_id_trim.is_empty() || target_id_trim.is_empty() {
            return Err(error("invalid_request", "请指定有效的知识节点与待关联目标。"));
        }
        if !matches!(target_kind.as_str(), "node" | "timeline") {
            return Err(error(
                "invalid_request",
                "target_kind 仅支持 node 或 timeline。",
            ));
        }

        let rel = relation
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("mentioned_in");
        if rel.chars().count() > 64 || rel.chars().any(char::is_control) {
            return Err(error("invalid_edge", "关系类型格式无效。"));
        }
        let rel_label = relation_to_label(rel);

        let kb = self.kb_store_ref();
        let merges = kb.list_merges()?;
        let canon_node_id = KbStore::resolve_merge_target(&merges, node_id_trim);

        let snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let anchor_node = snap
            .nodes
            .iter()
            .find(|n| n.id == canon_node_id || n.id == node_id_trim)
            .cloned()
            .ok_or_else(|| error("node_not_found", "未找到要关联的知识节点。"))?;
        let effective_node_id = anchor_node.id.clone();
        let ts = now_ms();

        if target_kind == "node" {
            let target_canon = KbStore::resolve_merge_target(&merges, target_id_trim);
            if target_canon == effective_node_id {
                return Err(error("invalid_edge", "不能将节点与自身建立提及关联。"));
            }
            let target_node = snap
                .nodes
                .iter()
                .find(|n| n.id == target_canon || n.id == target_id_trim)
                .cloned()
                .ok_or_else(|| error("node_not_found", "未找到待关联的目标知识节点。"))?;

            let edge = StoredKbEdge {
                id: format!("kb-edge:{}", RunId::new()),
                from_id: target_node.id.clone(),
                to_id: effective_node_id.clone(),
                relation: rel.to_owned(),
                relation_label: rel_label.clone(),
                note: Some("双向提及链接".into()),
                origin: "manual".into(),
                evidence_ids: Vec::new(),
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            };
            kb.upsert_edge(&edge)?;
            self.record_kb_undo(
                format!("关联提及「{}」→「{}」", target_node.label, anchor_node.label),
                KbUndoOp::CreateEdge { edge },
            );

            let (proj_id, proj_title) = if anchor_node.kind == "project" {
                (Some(effective_node_id), Some(anchor_node.label.clone()))
            } else {
                (None, None)
            };
            return Ok(DesktopView::KbBatchMutation {
                affected_nodes: 2,
                affected_edges: 1,
                message: format!(
                    "已将「{}」与「{}」建立「{}」关联。",
                    target_node.label, anchor_node.label, rel_label
                ),
                project_id: proj_id,
                project_title: proj_title,
            });
        }

        // target_kind == "timeline"
        let uuid = uuid::Uuid::parse_str(target_id_trim)
            .map_err(|_| error("invalid_request", "目标时间线记录 ID 不是有效的 UUID。"))?;
        let entry_id = EntityId::try_from(uuid)
            .map_err(|_| error("invalid_request", "目标时间线记录 ID 无效。"))?;
        let mut entry = kb
            .get_timeline_entry(entry_id)?
            .filter(|e| !e.deleted && e.entry_type != "tombstone")
            .ok_or_else(|| error("timeline_entry_not_found", "未找到对应的时间线记录。"))?;

        let edge = StoredKbEdge {
            id: format!("kb-edge:{}", RunId::new()),
            from_id: format!("timeline:{entry_id}"),
            to_id: effective_node_id.clone(),
            relation: rel.to_owned(),
            relation_label: rel_label.clone(),
            note: Some("时间线提及链接".into()),
            origin: "manual".into(),
            evidence_ids: vec![entry_id.to_string()],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        };
        kb.upsert_edge(&edge)?;

        let mut undo_ops = vec![KbUndoOp::CreateEdge { edge }];

        let before_project_id = entry.project_id.clone();
        let before_person_ids = entry.person_ids.clone();
        let mut timeline_changed = false;
        if anchor_node.kind == "project" && entry.project_id.is_none() {
            entry.project_id = Some(effective_node_id.clone());
            timeline_changed = true;
        } else if anchor_node.kind == "person" && !entry.person_ids.contains(&effective_node_id) {
            entry.person_ids.push(effective_node_id.clone());
            timeline_changed = true;
        }
        if timeline_changed {
            entry.updated_ms = ts;
            kb.upsert_timeline_entry(&entry)?;
            undo_ops.push(KbUndoOp::UpdateTimelineLink {
                entry_id,
                before_project_id,
                after_project_id: entry.project_id.clone(),
                before_person_ids,
                after_person_ids: entry.person_ids.clone(),
            });
        }

        let undo_op = if undo_ops.len() == 1 {
            undo_ops.pop().unwrap()
        } else {
            KbUndoOp::Compound { ops: undo_ops }
        };
        self.record_kb_undo(
            format!("关联时间线「{}」→「{}」", entry.title, anchor_node.label),
            undo_op,
        );

        let (proj_id, proj_title) = if anchor_node.kind == "project" {
            (Some(effective_node_id), Some(anchor_node.label.clone()))
        } else {
            (None, None)
        };
        Ok(DesktopView::KbBatchMutation {
            affected_nodes: 1,
            affected_edges: 1,
            message: format!(
                "已将时间线「{}」关联至「{}」（{}）。",
                entry.title, anchor_node.label, rel_label
            ),
            project_id: proj_id,
            project_title: proj_title,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kb_store::{StoredKbNode, StoredTimelineEntry};
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    fn open_enabled_root() -> (tempfile::TempDir, std::sync::Arc<DesktopRoot>) {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!("expected MemorySettings");
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();
        (dir, root)
    }

    #[test]
    fn backlinks_and_unlinked_mentions_detect_link_and_undo_cleanly() {
        let (_dir, root) = open_enabled_root();
        let kb = root.kb_store_for_test();
        let ts = now_ms();

        kb.upsert_node(&StoredKbNode {
            id: "proj-kunlun".into(),
            kind: "project".into(),
            title: "昆仑数据平台".into(),
            summary: "统一指标口径与数仓治理项目".into(),
            tags: vec!["数据治理".into()],
            aliases: vec!["昆仑平台".into()],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
        kb.upsert_node(&StoredKbNode {
            id: "person-lin".into(),
            kind: "person".into(),
            title: "林知微".into(),
            summary: "负责昆仑数据平台架构评审".into(),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: Some("架构师".into()),
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
        kb.upsert_node(&StoredKbNode {
            id: "doc-unlinked".into(),
            kind: "document".into(),
            title: "Q4 数仓迁移评审".into(),
            summary: "本次会议明确采用昆仑平台作为核心指标来源。".into(),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts + 10,
            updated_ms: ts + 10,
            deleted: false,
        })
        .unwrap();
        kb.upsert_edge(&StoredKbEdge {
            id: "edge-lin-kunlun".into(),
            from_id: "person-lin".into(),
            to_id: "proj-kunlun".into(),
            relation: "owner".into(),
            relation_label: "负责".into(),
            note: None,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        let tl_linked = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: tl_linked,
            entry_type: "meeting".into(),
            source_type: "manual".into(),
            title: "昆仑数据平台启动会".into(),
            body: "确认一期目标".into(),
            occurred_date: "2026-12-18".into(),
            occurred_time: "10:00".into(),
            occurred_ms: ts,
            tags: vec![],
            project_id: Some("proj-kunlun".into()),
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: None,
            dedupe_key: None,
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();

        let tl_unlinked = EntityId::new();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id: tl_unlinked,
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: "午后语音纪要".into(),
            body: "刚才讨论了昆仑平台的接口限流阈值，需要下周落地。".into(),
            occurred_date: "2026-12-19".into(),
            occurred_time: "14:30".into(),
            occurred_ms: ts + 1000,
            tags: vec!["语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: Some("麦克风".into()),
            dedupe_key: None,
            created_ms: ts + 1000,
            updated_ms: ts + 1000,
            deleted: false,
        })
        .unwrap();

        // 1. Inspect backlinks & unlinked mentions
        let DesktopView::KbNodeBacklinks {
            node_id,
            backlinks,
            unlinked_mentions,
        } = ask(
            &root,
            DesktopAction::KbGetNodeBacklinks {
                node_id: "proj-kunlun".into(),
            },
        )
        .unwrap()
        else {
            panic!("expected KbNodeBacklinks");
        };
        assert_eq!(node_id, "proj-kunlun");
        assert!(backlinks.iter().any(|b| b.source_kind == "node" && b.id == "person-lin"));
        assert!(backlinks.iter().any(|b| b.source_kind == "timeline" && b.id == tl_linked.to_string()));
        assert_eq!(unlinked_mentions.len(), 2);
        // Most recent (tl_unlinked) sorted first!
        assert_eq!(unlinked_mentions[0].target_kind, "timeline");
        assert_eq!(unlinked_mentions[0].target_id, tl_unlinked.to_string());
        assert_eq!(unlinked_mentions[0].matched_term, "昆仑平台");
        assert!(unlinked_mentions.iter().any(|m| m.target_kind == "node" && m.target_id == "doc-unlinked"));

        // 2. Link the unlinked timeline mention -> becomes a backlink + sets project_id
        let DesktopView::KbBatchMutation { affected_edges, .. } = ask(
            &root,
            DesktopAction::KbLinkMention {
                node_id: "proj-kunlun".into(),
                target_kind: "timeline".into(),
                target_id: tl_unlinked.to_string(),
                relation: Some("mentioned_in".into()),
            },
        )
        .unwrap()
        else {
            panic!("expected KbBatchMutation");
        };
        assert_eq!(affected_edges, 1);

        let DesktopView::KbNodeBacklinks {
            backlinks: bl2,
            unlinked_mentions: um2,
            ..
        } = ask(
            &root,
            DesktopAction::KbGetNodeBacklinks {
                node_id: "proj-kunlun".into(),
            },
        )
        .unwrap()
        else {
            panic!("expected KbNodeBacklinks");
        };
        assert!(bl2.iter().any(|b| b.source_kind == "timeline" && b.id == tl_unlinked.to_string()));
        assert!(!um2.iter().any(|m| m.target_id == tl_unlinked.to_string()));

        // 3. Undo reverses BOTH the edge and the timeline project link!
        let DesktopView::KbUndoApplied { direction, .. } =
            ask(&root, DesktopAction::UndoKbAction {}).unwrap()
        else {
            panic!("expected KbUndoApplied");
        };
        assert_eq!(direction, "undo");

        let DesktopView::KbNodeBacklinks {
            backlinks: bl3,
            unlinked_mentions: um3,
            ..
        } = ask(
            &root,
            DesktopAction::KbGetNodeBacklinks {
                node_id: "proj-kunlun".into(),
            },
        )
        .unwrap()
        else {
            panic!("expected KbNodeBacklinks");
        };
        assert!(!bl3.iter().any(|b| b.id == tl_unlinked.to_string()));
        assert!(um3.iter().any(|m| m.target_id == tl_unlinked.to_string()));

        // 4. Link unlinked KG node mention & verify undo
        ask(
            &root,
            DesktopAction::KbLinkMention {
                node_id: "proj-kunlun".into(),
                target_kind: "node".into(),
                target_id: "doc-unlinked".into(),
                relation: Some("related_to".into()),
            },
        )
        .unwrap();
        let DesktopView::KbNodeBacklinks { backlinks: bl4, .. } = ask(
            &root,
            DesktopAction::KbGetNodeBacklinks {
                node_id: "proj-kunlun".into(),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert!(bl4.iter().any(|b| b.source_kind == "node" && b.id == "doc-unlinked"));
        ask(&root, DesktopAction::UndoKbAction {}).unwrap();
        let DesktopView::KbNodeBacklinks { backlinks: bl5, .. } = ask(
            &root,
            DesktopAction::KbGetNodeBacklinks {
                node_id: "proj-kunlun".into(),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert!(!bl5.iter().any(|b| b.id == "doc-unlinked"));
    }
}
