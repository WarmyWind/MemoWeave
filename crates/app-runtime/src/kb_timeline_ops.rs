//! Timeline Knowledge Base CRUD, Multi-dimensional Query & EventDetail projection.
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{KbStore, StoredArchive, StoredTimelineEntry, now_ms, parse_occurred_ms},
};
use memoweave_desktop::*;
use memoweave_domain::{EntityId, RunId};
use memoweave_policy::{Stage, UseScope};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

fn valid_entry_type(t: &str) -> bool {
    matches!(
        t,
        "note"
            | "decision"
            | "milestone"
            | "meeting"
            | "meeting_summary"
            | "todo"
            | "curated_digest"
            | "import_doc"
            | "import_batch"
            | "work_event"
            | "voice"
            | "mobile_memo"
    )
}

fn looks_like_internal_id(s: &str) -> bool {
    let t = s.trim();
    t.is_empty()
        || t.starts_with("entity:")
        || t.starts_with("person-mention:")
        || t.starts_with("kb-node:")
        || t.starts_with("kb-project:")
        || t.starts_with("kb-topic:")
        || t.starts_with("kb-decision:")
        || t.starts_with("source:")
        || t.starts_with("event:")
}

fn mobile_memo_core_text(title: &str, body: &str) -> String {
    let stripped_body = body
        .trim()
        .strip_prefix("手机记录：")
        .or_else(|| body.trim().strip_prefix("手机记录:"))
        .unwrap_or(body.trim());
    let first_line = stripped_body
        .split("\n\n")
        .next()
        .unwrap_or(stripped_body)
        .split(" 回复：")
        .next()
        .unwrap_or(stripped_body)
        .split(" 回复:")
        .next()
        .unwrap_or(stripped_body)
        .trim();
    if !first_line.is_empty() {
        first_line.to_lowercase()
    } else {
        title
            .trim()
            .strip_prefix("[手机]")
            .unwrap_or(title.trim())
            .trim()
            .to_lowercase()
    }
}

impl DesktopRoot {
    fn resolve_single_label(&self, id: &str, node_labels: &BTreeMap<String, String>) -> Option<String> {
        if let Some(lbl) = node_labels.get(id)
            && !looks_like_internal_id(lbl)
        {
            return Some(lbl.clone());
        }
        if let Some(raw_eid) = id.strip_prefix("entity:")
            && let Ok(uuid) = uuid::Uuid::parse_str(raw_eid)
            && let Ok(eid) = EntityId::try_from(uuid)
            && let Ok(ent) = self.modules.memory.resolve_entity(eid)
            && !ent.entity.name.trim().is_empty()
        {
            return Some(ent.entity.name);
        }
        None
    }

    pub(crate) fn kb_stored_to_timeline_entry(
        &self,
        entry: &StoredTimelineEntry,
        node_labels: &BTreeMap<String, String>,
        archives: &BTreeMap<(String, String), StoredArchive>,
    ) -> KbTimelineEntry {
        let merges = self.kb.list_merges().unwrap_or_default();
        let arch = archives.get(&("timeline".into(), entry.id.to_string()));
        let archived = arch.is_some_and(|a| a.archived);
        let project_id = entry
            .project_id
            .as_ref()
            .map(|pid| KbStore::resolve_merge_target(&merges, pid));
        let project_label = project_id
            .as_deref()
            .and_then(|pid| self.resolve_single_label(pid, node_labels));
        let mut person_ids = Vec::with_capacity(entry.person_ids.len());
        let mut person_labels = Vec::with_capacity(entry.person_ids.len());
        for raw_pid in &entry.person_ids {
            let pid = KbStore::resolve_merge_target(&merges, raw_pid);
            if person_ids.contains(&pid) {
                continue;
            }
            if let Some(lbl) = self.resolve_single_label(&pid, node_labels) {
                person_ids.push(pid);
                person_labels.push(lbl);
            }
        }
        let visual = self
            .perception
            .get_event_visual(&entry.id.to_string())
            .ok()
            .flatten();
        let clean_body = if visual
            .as_ref()
            .and_then(|v| v.visual_summary.as_deref())
            .is_some_and(|s| !s.trim().is_empty())
        {
            crate::perception_coalescer::strip_legacy_visual_summary(&entry.body)
        } else {
            entry.body.clone()
        };
        KbTimelineEntry {
            id: entry.id,
            entry_type: entry.entry_type.clone(),
            source_type: entry.source_type.clone(),
            title: entry.title.clone(),
            body: clean_body,
            occurred_date: entry.occurred_date.clone(),
            occurred_time: entry.occurred_time.clone(),
            tags: entry.tags.clone(),
            project_id,
            project_label,
            person_ids,
            person_labels,
            todo_status: entry.todo_status.clone(),
            archived,
            archived_at: arch.and_then(|a| a.archived_at.clone()),
            archive_bucket: arch.and_then(|a| a.archive_bucket.clone()),
            archive_reason: arch.and_then(|a| a.archive_reason.clone()),
            source_ref: entry.source_ref.clone(),
            source_label: entry.source_label.clone(),
            editable: true,
            deletable: true,
            keyframe_path: visual.as_ref().and_then(|v| v.keyframe_rel.clone()),
            visual_summary: visual.as_ref().and_then(|v| v.visual_summary.clone()),
            visual_status: visual.as_ref().map(|v| v.visual_status.clone()),
            visual_model: visual.and_then(|v| v.visual_model),
        }
    }

    fn kb_node_label_map(&self) -> BTreeMap<String, String> {
        let mut labels = BTreeMap::new();
        // Pull ALL resolved graph nodes (entity:*, person-mention:*, kb-project:*, kb-node:*, etc.)
        if let Ok(snap) = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        }) {
            for n in snap.nodes {
                if !looks_like_internal_id(&n.label) {
                    labels.insert(n.id, n.label);
                }
            }
        }
        if let Ok(nodes) = self.kb.list_nodes(false) {
            for n in nodes {
                if !looks_like_internal_id(&n.title) {
                    labels.entry(n.id).or_insert(n.title);
                }
            }
        }
        if let Ok(overrides) = self.kb.list_overrides() {
            for (id, ov) in overrides {
                if !ov.deleted
                    && let Some(t) = ov.title
                    && !looks_like_internal_id(&t)
                {
                    labels.insert(id, t);
                }
            }
        }
        labels
    }

    pub(crate) fn kb_query_timeline_impl(
        &self,
        query: &KbTimelineQuery,
    ) -> Result<KbTimelineSnapshot, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "请先在「设置 → 记忆与资料 → 工作记忆与备份清理」开启本机工作记忆。",
            ));
        }
        self.sync_imported_doc_timeline_entries();

        let archives = self.kb.list_archives()?;
        let node_labels = self.kb_node_label_map();
        let all_stored = self.kb.list_timeline_entries(true)?;
        let deleted_ids: BTreeSet<EntityId> = all_stored
            .iter()
            .filter(|e| e.deleted)
            .map(|e| e.id)
            .collect();
        let stored_ids: BTreeSet<EntityId> = all_stored.iter().map(|e| e.id).collect();

        let mut all_items: Vec<KbTimelineEntry> = all_stored
            .iter()
            .filter(|e| !e.deleted && e.entry_type != "tombstone")
            .map(|e| self.kb_stored_to_timeline_entry(e, &node_labels, &archives))
            .collect();

        // Defensive dedupe for mobile_memo entries (GTFUNC-R17-04): if a legacy truncated
        // `[手机]` row and full `[手机]` row coexist for the same synced message, keep ONLY the full entry!
        let mut mobile_best: BTreeMap<(String, String, String), usize> = BTreeMap::new();
        let mut drop_indices: BTreeSet<usize> = BTreeSet::new();
        for (idx, item) in all_items.iter().enumerate() {
            if item.entry_type == "voice"
                || (item.entry_type != "mobile_memo" && item.source_type != "mobile")
            {
                continue;
            }
            let core = mobile_memo_core_text(&item.title, &item.body);
            let key = (item.occurred_date.clone(), item.occurred_time.clone(), core);
            if let Some(&prev_idx) = mobile_best.get(&key) {
                // Keep the entry with the longer untruncated title (or longer body as tie-breaker)
                let prev = &all_items[prev_idx];
                let cur_score = (item.title.chars().count(), item.body.chars().count());
                let prev_score = (prev.title.chars().count(), prev.body.chars().count());
                if cur_score > prev_score {
                    drop_indices.insert(prev_idx);
                    mobile_best.insert(key, idx);
                } else {
                    drop_indices.insert(idx);
                }
            } else {
                mobile_best.insert(key, idx);
            }
        }
        if !drop_indices.is_empty() {
            let mut idx = 0usize;
            all_items.retain(|_| {
                let keep = !drop_indices.contains(&idx);
                idx += 1;
                keep
            });
        }

        // Also merge live native import batch summaries (for batches not edited/tombstoned in kbg_timeline_entries)
        if let Ok(overviews) = self.imports.batches() {
            for ov in overviews {
                let Ok(eid) = EntityId::try_from(ov.id.as_uuid()) else {
                    continue;
                };
                if deleted_ids.contains(&eid) || stored_ids.contains(&eid) {
                    continue;
                }
                let Ok(batch) = self.imports.display_batch(ov.id) else {
                    continue;
                };
                let visible_count = batch.items.iter().filter(|i| i.metadata.is_some()).count();
                if visible_count == 0 {
                    continue;
                }
                let anchor =
                    crate::desktop_import_activity::ImportActivities::batch_display_anchor(&batch);
                let local_dt = chrono::DateTime::from_timestamp_millis(anchor.display_ms)
                    .unwrap_or_else(chrono::Utc::now)
                    .with_timezone(&chrono_tz::Asia::Shanghai);
                let occurred_date = local_dt.format("%Y-%m-%d").to_string();
                let occurred_time = local_dt.format("%H:%M").to_string();
                let title = crate::desktop_import_activity::ImportActivities::batch_display_title(&batch);
                let status_summary =
                    crate::desktop_import_activity::ImportActivities::batch_status_summary(&batch);
                let body = match anchor.anchor_note {
                    Some(note) if !status_summary.is_empty() => format!("{note} {status_summary}"),
                    Some(note) => note,
                    None => status_summary,
                };
                let arch = archives.get(&("timeline".into(), eid.to_string()));
                all_items.push(KbTimelineEntry {
                    id: eid,
                    entry_type: "import_batch".into(),
                    source_type: "import".into(),
                    title,
                    body,
                    occurred_date,
                    occurred_time,
                    tags: vec!["资料导入".into()],
                    project_id: None,
                    project_label: None,
                    person_ids: vec![],
                    person_labels: vec![],
                    todo_status: None,
                    archived: arch.is_some_and(|a| a.archived),
                    archived_at: arch.and_then(|a| a.archived_at.clone()),
                    archive_bucket: arch.and_then(|a| a.archive_bucket.clone()),
                    archive_reason: arch.and_then(|a| a.archive_reason.clone()),
                    source_ref: None,
                    source_label: Some("资料导入批次".into()),
                    editable: true,
                    deletable: true,
                    keyframe_path: None,
                    visual_summary: None,
                    visual_status: None,
                    visual_model: None,
                });
            }
        }

        // Compute counts, active_dates (for requested month or all active items), and facets
        let mut total_active = 0u32;
        let mut total_archived = 0u32;
        let mut active_dates_set = BTreeSet::new();
        let mut proj_counts: BTreeMap<(String, String), u32> = BTreeMap::new();
        let mut people_counts: BTreeMap<(String, String), u32> = BTreeMap::new();
        let mut tag_counts: BTreeMap<String, u32> = BTreeMap::new();
        let month_prefix = query.month.as_deref().map(str::trim).filter(|m| m.len() == 7);

        for item in &all_items {
            if item.archived {
                total_archived += 1;
            } else {
                total_active += 1;
                if month_prefix.is_none_or(|mp| item.occurred_date.starts_with(mp)) {
                    active_dates_set.insert(item.occurred_date.clone());
                }
            }
            if let Some(pid) = &item.project_id {
                if let Some(lbl) = item
                    .project_label
                    .as_ref()
                    .filter(|l| !looks_like_internal_id(l))
                {
                    *proj_counts.entry((pid.clone(), lbl.clone())).or_default() += 1;
                }
            }
            for (idx, pid) in item.person_ids.iter().enumerate() {
                if let Some(lbl) = item
                    .person_labels
                    .get(idx)
                    .filter(|l| !looks_like_internal_id(l))
                {
                    *people_counts.entry((pid.clone(), lbl.clone())).or_default() += 1;
                }
            }
            for tag in &item.tags {
                *tag_counts.entry(tag.clone()).or_default() += 1;
            }
        }

        // Apply filters
        let source_filter: BTreeSet<String> = query
            .source_types
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let entry_filter: BTreeSet<String> = query
            .entry_types
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let text_needle = query
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);

        let scoped_items: Vec<KbTimelineEntry> = all_items
            .into_iter()
            .filter(|item| {
                query
                    .date
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .is_none_or(|d| item.occurred_date == d)
            })
            .filter(|item| {
                query
                    .date_start
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .is_none_or(|ds| item.occurred_date.as_str() >= ds)
            })
            .filter(|item| {
                query
                    .date_end
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .is_none_or(|de| item.occurred_date.as_str() <= de)
            })
            .filter(|item| {
                source_filter.is_empty()
                    || source_filter.contains(&item.source_type.to_lowercase())
                    || (source_filter.contains("audio") && item.entry_type == "voice")
            })
            .filter(|item| {
                entry_filter.is_empty() || entry_filter.contains(&item.entry_type.to_lowercase())
            })
            .filter(|item| {
                query
                    .project_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .is_none_or(|pid| item.project_id.as_deref() == Some(pid))
            })
            .filter(|item| {
                query
                    .person_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .is_none_or(|pid| item.person_ids.iter().any(|p| p == pid))
            })
            .filter(|item| {
                query
                    .tag
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none_or(|tag| {
                        let t = tag.to_lowercase();
                        item.tags.iter().any(|x| x.to_lowercase().contains(&t))
                    })
            })
            .filter(|item| {
                text_needle.as_deref().is_none_or(|needle| {
                    item.title.to_lowercase().contains(needle)
                        || item.body.to_lowercase().contains(needle)
                        || item.tags.iter().any(|t| t.to_lowercase().contains(needle))
                        || item
                            .project_label
                            .as_deref()
                            .is_some_and(|p| p.to_lowercase().contains(needle))
                        || item
                            .source_label
                            .as_deref()
                            .is_some_and(|s| s.to_lowercase().contains(needle))
                        || item
                            .visual_summary
                            .as_deref()
                            .is_some_and(|v| v.to_lowercase().contains(needle))
                })
            })
            .collect();

        let scoped_active = scoped_items.iter().filter(|i| !i.archived).count() as u32;
        let scoped_archived = scoped_items.iter().filter(|i| i.archived).count() as u32;
        let mut items: Vec<KbTimelineEntry> = scoped_items
            .into_iter()
            .filter(|item| match query.archive_mode {
                KbArchiveMode::Active => !item.archived,
                KbArchiveMode::Archived => item.archived,
                KbArchiveMode::All => true,
            })
            .collect();

        items.sort_by(|a, b| {
            b.occurred_date
                .cmp(&a.occurred_date)
                .then_with(|| b.occurred_time.cmp(&a.occurred_time))
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok(KbTimelineSnapshot {
            items,
            active_dates: active_dates_set.into_iter().collect(),
            projects: proj_counts
                .into_iter()
                .map(|((id, label), count)| KbFacetOption { id, label, count })
                .collect(),
            people: people_counts
                .into_iter()
                .map(|((id, label), count)| KbFacetOption { id, label, count })
                .collect(),
            tags: tag_counts
                .into_iter()
                .map(|(tag, count)| KbFacetOption {
                    id: tag.clone(),
                    label: tag,
                    count,
                })
                .collect(),
            total_active,
            total_archived,
            scoped_active: Some(scoped_active),
            scoped_archived: Some(scoped_archived),
        })
    }

    pub(crate) fn kb_create_timeline_entry_impl(
        &self,
        input: &KbCreateTimelineEntryInput,
    ) -> Result<KbTimelineEntry, UiError> {
        let entry_type = input.entry_type.trim().to_lowercase();
        if !valid_entry_type(&entry_type) {
            return Err(error("invalid_entry_type", "不支持的时间线记录类型。"));
        }
        let title = input.title.trim();
        if title.is_empty() || title.chars().count() > 200 {
            return Err(error("invalid_title", "记录标题不能为空且不超过 200 字。"));
        }
        let time = if input.occurred_time.trim().is_empty() {
            chrono::Utc::now()
                .with_timezone(&chrono_tz::Asia::Shanghai)
                .format("%H:%M")
                .to_string()
        } else {
            input.occurred_time.trim().to_owned()
        };
        let occurred_ms = parse_occurred_ms(&input.occurred_date, &time)?;
        let ts = now_ms();
        let id = EntityId::new();
        let todo_status = if entry_type == "todo" {
            Some(
                input
                    .todo_status
                    .as_deref()
                    .filter(|s| matches!(*s, "open" | "done"))
                    .unwrap_or("open")
                    .to_owned(),
            )
        } else {
            input.todo_status.clone().filter(|s| !s.trim().is_empty())
        };
        let stored = StoredTimelineEntry {
            id,
            entry_type,
            source_type: "manual".into(),
            title: title.to_owned(),
            body: input.body.trim().chars().take(16_000).collect(),
            occurred_date: input.occurred_date.trim().to_owned(),
            occurred_time: time,
            occurred_ms,
            tags: input
                .tags
                .iter()
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect(),
            project_id: input.project_id.clone().filter(|s| !s.trim().is_empty()),
            person_ids: input
                .person_ids
                .iter()
                .map(|p| p.trim().to_owned())
                .filter(|p| !p.is_empty())
                .collect(),
            todo_status,
            source_ref: None,
            extra_source_refs: Vec::new(),
            source_label: Some("手动记录".into()),
            dedupe_key: None,
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        };
        self.kb.upsert_timeline_entry(&stored)?;
        // If project & people are linked, persist relationship into Graph too!
        if let Some(pid) = &stored.project_id {
            for person_id in &stored.person_ids {
                let _ = self.kb_create_edge_impl(&KbCreateEdgeInput {
                    source_id: person_id.clone(),
                    target_id: pid.clone(),
                    relation: Some("participant".into()),
                    relation_label: "参与项目".into(),
                    note: Some(stored.title.clone()),
                });
            }
        }
        let labels = self.kb_node_label_map();
        let archives = self.kb.list_archives()?;
        Ok(self.kb_stored_to_timeline_entry(&stored, &labels, &archives))
    }

    pub(crate) fn kb_update_timeline_entry_impl(
        &self,
        input: &KbUpdateTimelineEntryInput,
    ) -> Result<KbTimelineEntry, UiError> {
        let ts = now_ms();
        let mut stored = if let Some(existing) = self.kb.get_timeline_entry(input.entry_id)? {
            existing
        } else {
            // Promote a native import batch or event into an editable kbg_timeline_entries row!
            let base = self
                .kb_query_timeline_impl(&KbTimelineQuery {
                    archive_mode: KbArchiveMode::All,
                    ..Default::default()
                })?
                .items
                .into_iter()
                .find(|i| i.id == input.entry_id)
                .ok_or_else(|| error("entry_not_found", "未找到要编辑的时间线记录。"))?;
            let occurred_ms = parse_occurred_ms(&base.occurred_date, &base.occurred_time).unwrap_or(ts);
            StoredTimelineEntry {
                id: base.id,
                entry_type: base.entry_type,
                source_type: base.source_type,
                title: base.title,
                body: base.body,
                occurred_date: base.occurred_date,
                occurred_time: base.occurred_time,
                occurred_ms,
                tags: base.tags,
                project_id: base.project_id,
                person_ids: base.person_ids,
                todo_status: base.todo_status,
                source_ref: base.source_ref,
                extra_source_refs: Vec::new(),
                source_label: base.source_label,
                dedupe_key: None,
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            }
        };
        let before_title = stored.title.clone();
        let before_body = stored.body.clone();
        if let Some(et) = &input.entry_type {
            let et = et.trim().to_lowercase();
            if valid_entry_type(&et) {
                stored.entry_type = et;
            }
        }
        if let Some(t) = &input.title
            && !t.trim().is_empty()
        {
            stored.title = t.trim().chars().take(200).collect();
        }
        if let Some(b) = &input.body {
            stored.body = b.trim().chars().take(16_000).collect();
        }
        if let Some(d) = &input.occurred_date {
            stored.occurred_date = d.trim().to_owned();
        }
        if let Some(tm) = &input.occurred_time {
            stored.occurred_time = tm.trim().to_owned();
        }
        stored.occurred_ms = parse_occurred_ms(&stored.occurred_date, &stored.occurred_time)?;
        if let Some(tags) = &input.tags {
            stored.tags = tags.iter().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect();
        }
        if let Some(pid) = &input.project_id {
            stored.project_id = pid.clone().filter(|s| !s.trim().is_empty());
        }
        if let Some(pids) = &input.person_ids {
            stored.person_ids = pids.iter().map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect();
        }
        if let Some(status) = &input.todo_status {
            stored.todo_status = status.clone().filter(|s| !s.trim().is_empty());
        }
        stored.deleted = false;
        stored.updated_ms = ts;
        self.kb.upsert_timeline_entry(&stored)?;
        self.enqueue_edit_hotword_suggestions(
            &before_title,
            &stored.title,
            &before_body,
            &stored.body,
            Some(&stored.title),
        );
        let labels = self.kb_node_label_map();
        let archives = self.kb.list_archives()?;
        Ok(self.kb_stored_to_timeline_entry(&stored, &labels, &archives))
    }

    pub(crate) fn kb_delete_timeline_entry_impl(&self, entry_id: EntityId) -> Result<KbDeleteResult, UiError> {
        let restore_token = self.kb.soft_delete_timeline_entry(entry_id)?;
        Ok(KbDeleteResult {
            deleted_id: entry_id.to_string(),
            restore_token,
            cascaded_edges: 0,
        })
    }

    pub(crate) fn kb_restore_timeline_entry_impl(
        &self,
        restore_token: &str,
    ) -> Result<KbTimelineEntry, UiError> {
        let id = self.kb.restore_timeline_entry(restore_token)?;
        let snap = self.kb_query_timeline_impl(&KbTimelineQuery {
            archive_mode: KbArchiveMode::All,
            ..Default::default()
        })?;
        snap.items
            .into_iter()
            .find(|i| i.id == id)
            .ok_or_else(|| error("entry_not_found", "已恢复时间线记录但当前视图不可见。"))
    }

    /// Build a full readable EventDetail for any SQLite KB timeline entry (mobile memo, manual note,
    /// curated digest, or business-dated imported doc) so `Ctrl+K` jump & EventReader always succeed!
    pub(crate) fn kb_event_detail(&self, id: EntityId) -> Result<Option<EventDetail>, UiError> {
        let Some(entry) = self.kb.get_timeline_entry(id)? else {
            return Ok(None);
        };
        if entry.deleted || entry.entry_type == "tombstone" {
            return Ok(None);
        }
        let mut sources = Vec::new();
        for src_ref in entry.all_source_refs() {
            if let Ok(record) = self.modules.sources.current(&src_ref, &UseScope::LongTerm) {
                let view = self.modules.sources.view(&src_ref, &UseScope::LongTerm).ok();
                let (raw_asr_text, hotword_replacements) =
                    crate::hotword_corrector::extract_hotword_provenance(view.as_ref());
                let track_ctx = crate::meeting_dual_track::extract_track_metadata(view.as_ref());
                let source_key = src_ref.idempotency_key();
                let is_audio = matches!(
                    record.kind,
                    memoweave_domain::SourceKind::Microphone
                        | memoweave_domain::SourceKind::SystemAudio
                        | memoweave_domain::SourceKind::ImportedAudio
                );
                let identities = self.modules.identities.for_source(&src_ref, &UseScope::LongTerm).ok();
                let (units, truncated) = if let Some(ref view) = view {
                    let list: Vec<DetailUnit> = view
                        .units
                        .iter()
                        .enumerate()
                        .take(32)
                        .map(|(u_idx, u)| {
                            let (start_ms, end_ms) = match &u.audio_range {
                                Some(memoweave_ingestion::EvidenceLocator::Audio {
                                    start_sample,
                                    end_sample,
                                    sample_rate,
                                    ..
                                }) if *sample_rate > 0 => (
                                    Some(start_sample.saturating_mul(1000) / u64::from(*sample_rate)),
                                    Some(end_sample.saturating_mul(1000) / u64::from(*sample_rate)),
                                ),
                                _ => (None, None),
                            };
                            let id_rec = identities
                                .as_ref()
                                .and_then(|rows| rows.iter().find(|i| Some(&i.segment.locator) == u.audio_range.as_ref()));
                            let id_status = id_rec.and_then(|i| serde_json::to_value(&i.decision.status).ok().and_then(|v| v.as_str().map(str::to_owned)));
                            let matched_person = id_rec
                                .and_then(|i| i.decision.person)
                                .and_then(|p| self.modules.memory.resolve_entity(p.entity_id).ok())
                                .map(|r| DetailPerson {
                                    id: r.entity.id,
                                    name: r.entity.name,
                                    status: id_status.clone().unwrap_or_else(|| "auto_matched".into()),
                                });
                            let resolved = crate::speaker_voice::cluster::resolve_unit_speaker(
                                Some(&self.kb),
                                &source_key,
                                u_idx as u32,
                                is_audio,
                                matched_person.as_ref().map(|p| p.name.as_str()),
                                id_status.as_deref() == Some("user_confirmed"),
                                &track_ctx,
                            );
                            let speaker = if let Some((ref pid, ref pname)) = resolved.claimed_person {
                                let eid = crate::desktop_root::people::parse_entity_node_id(pid)
                                    .unwrap_or_else(EntityId::new);
                                Some(DetailPerson { id: eid, name: pname.clone(), status: "user_claimed".into() })
                            } else {
                                matched_person
                            };
                            DetailUnit {
                                id: RunId::new(),
                                label: crate::event_details::unit_label(&u.unit),
                                text: u.text.chars().take(4000).collect(),
                                start_ms,
                                end_ms,
                                speaker,
                                identity_status: id_status,
                                speaker_review_key: None,
                                unit_index: Some(u_idx as u32),
                                speaker_label: resolved.speaker_label,
                                speaker_cluster_id: resolved.speaker_cluster_id,
                                speaker_claimed: resolved.speaker_claimed,
                                track_role: resolved.track_role,
                            }
                        })
                        .collect();
                    (list, view.units.len() > 32)
                } else {
                    (vec![], false)
                };
                let source_kind = serde_json::to_value(&record.kind)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "imported_document".into());
                let original_time = match &record.time.occurred {
                    memoweave_domain::OccurrenceTime::Known { at } => at.utc.to_rfc3339(),
                    memoweave_domain::OccurrenceTime::Interval { range } => format!(
                        "{} — {}",
                        range.start.utc.to_rfc3339(),
                        range.end.utc.to_rfc3339()
                    ),
                    memoweave_domain::OccurrenceTime::Unknown { .. } => {
                        if let Some(m_at) = self.modules.sources.imported_modified_at(&src_ref)
                            && m_at.utc.timestamp_millis() >= crate::folder_organizer::MIN_VALID_WORK_MS
                        {
                            format!(
                                "{}（文件修改时间）",
                                m_at.utc
                                    .with_timezone(&chrono_tz::Asia::Shanghai)
                                    .format("%Y-%m-%d %H:%M")
                            )
                        } else {
                            record.time.captured_at.utc.to_rfc3339()
                        }
                    }
                };
                let av = BTreeMap::from([
                    ("raw".into(), crate::event_details::availability(&record.availability.raw)),
                    ("transcript".into(), crate::event_details::availability(&record.availability.transcript)),
                    ("excerpt".into(), crate::event_details::availability(&record.availability.excerpt)),
                    ("image".into(), crate::event_details::availability(&record.availability.image)),
                ]);
                let (media_handle, media_kind) = match self
                    .event_details
                    .issue_source_media_handle(&src_ref, &record)
                {
                    Some((h, k)) => (Some(h), Some(k)),
                    None => (None, None),
                };
                sources.push(DetailSource {
                    id: RunId::new(),
                    label: record.display_name,
                    source_kind,
                    source_revision: record.revision.revision_id.to_string(),
                    original_time,
                    availability: av,
                    units,
                    truncated,
                    media_handle,
                    media_kind,
                    raw_asr_text,
                    hotword_replacements,
                    source_key: Some(source_key),
                    track_role: track_ctx.track_role,
                    meeting_app: track_ctx.meeting_app,
                });
            }
        }
        if sources.is_empty() {
            let clean_body = if self
                .perception
                .get_event_visual(&entry.id.to_string())
                .ok()
                .flatten()
                .and_then(|v| v.visual_summary)
                .is_some_and(|s| !s.trim().is_empty())
            {
                crate::perception_coalescer::strip_legacy_visual_summary(&entry.body)
            } else {
                entry.body.clone()
            };
            sources.push(DetailSource {
                id: RunId::new(),
                label: entry
                    .source_label
                    .clone()
                    .unwrap_or_else(|| "知识库记录".into()),
                source_kind: entry.source_type.clone(),
                source_revision: entry.updated_ms.to_string(),
                original_time: format!("{} {}", entry.occurred_date, entry.occurred_time),
                availability: BTreeMap::from([(
                    "excerpt".into(),
                    DetailAvailability {
                        state: "available".into(),
                        reason: None,
                    },
                )]),
                units: vec![DetailUnit {
                    id: RunId::new(),
                    label: entry.title.clone(),
                    text: if clean_body.trim().is_empty() {
                        entry.title.clone()
                    } else {
                        clean_body
                    },
                    start_ms: None,
                    end_ms: None,
                    speaker: None,
                    identity_status: None,
                    speaker_review_key: None,
                    unit_index: Some(0),
                    speaker_label: None,
                    speaker_cluster_id: None,
                    speaker_claimed: None,
                    track_role: None,
                }],
                truncated: false,
                media_handle: None,
                media_kind: None,
                raw_asr_text: None,
                hotword_replacements: vec![],
                source_key: None,
                track_role: None,
                meeting_app: None,
            });
        }
        let source_keys: Vec<String> = entry
            .all_source_refs()
            .iter()
            .map(|sr| sr.idempotency_key())
            .collect();
        let actor = crate::speaker_voice::cluster::resolve_claimed_actor(
            Some(&self.kb),
            &source_keys,
            &sources,
        );
        let actor_sig = actor.as_ref().map(|a| a.name.as_str()).unwrap_or("");
        let version = format!(
            "{:x}",
            Sha256::digest(format!("kb:{}:{}:{}", entry.id, entry.updated_ms, actor_sig).as_bytes())
        );
        Ok(Some(EventDetail {
            id: entry.id,
            version,
            stage: entry.entry_type.clone(),
            level: entry.source_type.clone(),
            extent: entry.title.clone(),
            project: entry.project_id.as_ref().map(|pid| {
                let lbl = self.kb_node_label_map().remove(pid).unwrap_or_else(|| pid.clone());
                DetailPerson {
                    id: EntityId::new(),
                    name: lbl,
                    status: "confirmed".into(),
                }
            }),
            actor,
            contribution: "user_authored".into(),
            summary: Some(if entry.body.trim().is_empty() {
                entry.title.clone()
            } else {
                entry.body.clone()
            }),
            sources,
            tasks: vec![],
            tasks_available: false,
            missing_sources: 0,
            review_available: false,
            keyframe_path: None,
            visual_summary: None,
            visual_status: None,
            visual_model: None,
        }))
    }
}
