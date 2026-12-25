//! Folder plan persistence, batched idempotent KG construction, and priority-ordered batch ingestion.
use super::{rules::*, temporal::*, *};
use crate::{
    desktop_imports::DesktopImports,
    kb_store::{ActiveKbNodeLookup, KbStore, StoredKbEdge, StoredKbNode, StoredTimelineEntry, now_ms},
    native_batch::{BatchStaging, FrozenBatch, verbatim_fs_path},
    profile::LocalProfile,
};
use memoweave_desktop::{
    FolderGroupOverride, FolderHierarchyNodePreview, FolderImportExecutionResult,
    FolderImportPlan, ImportUse, UiError, error,
};
use memoweave_domain::EntityId;
use memoweave_policy::Stage;
use memoweave_storage::rusqlite;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Arc,
};

pub(crate) fn persist_folder_plan(kb: &KbStore, stored: &StoredFolderPlan) {
    if !kb.is_readable() {
        return;
    }
    let ts = now_ms();
    let plan_json = match serde_json::to_string(&stored.plan) {
        Ok(s) => s,
        Err(_) => return,
    };
    let files_json = match serde_json::to_string(&stored.files) {
        Ok(s) => s,
        Err(_) => return,
    };
    let _ = kb.commit_kbg("folder_plan_save", &stored.plan.plan_id, |tx| {
        tx.execute(
            "INSERT INTO kbg_folder_import_plans(plan_id,root_path,root_name,plan_json,files_json,status,created_at_ms,updated_at_ms)
             VALUES(?1,?2,?3,?4,?5,'analyzed',?6,?6)
             ON CONFLICT(plan_id) DO UPDATE SET plan_json=excluded.plan_json,files_json=excluded.files_json,updated_at_ms=excluded.updated_at_ms",
            rusqlite::params![
                stored.plan.plan_id,
                stored.plan.root_path,
                stored.plan.root_name,
                plan_json,
                files_json,
                ts,
            ],
        )?;
        Ok(serde_json::json!({"plan_id": stored.plan.plan_id}))
    });
}

pub(crate) fn load_folder_plan(
    state: &FolderOrganizerState,
    kb: &KbStore,
    plan_id: &str,
) -> Result<StoredFolderPlan, UiError> {
    if let Some(cached) = state.get(plan_id) {
        return Ok(cached);
    }
    let row = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT plan_json, files_json FROM kbg_folder_import_plans WHERE plan_id=?1",
                [plan_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
        })
        .map_err(|_| error("folder_plan_unavailable", "暂时无法读取目录整理方案。"))?
        .into_iter()
        .next()
        .ok_or_else(|| {
            error(
                "folder_plan_not_found",
                "未找到对应的目录分析方案，请重新选择目录进行分析。",
            )
        })?;
    let plan: FolderImportPlan = serde_json::from_str(&row.0)
        .map_err(|_| error("folder_plan_invalid", "目录分析方案数据损坏，请重新分析。"))?;
    let files: Vec<ScannedFileRecord> = serde_json::from_str(&row.1)
        .map_err(|_| error("folder_plan_invalid", "目录文件列表数据损坏，请重新分析。"))?;
    let stored = StoredFolderPlan {
        plan,
        files,
        scan_truncated: false,
        skipped_noise_dirs: 0,
        skipped_unreadable: 0,
    };
    state.insert(stored.clone());
    Ok(stored)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_folder_plan(
    state: &FolderOrganizerState,
    profile: &Arc<LocalProfile>,
    kb: &Arc<KbStore>,
    batch_staging: &BatchStaging,
    imports: &Arc<DesktopImports>,
    plan_id: &str,
    answers: &BTreeMap<String, String>,
    group_overrides: Option<&[FolderGroupOverride]>,
    _session_id: Option<&str>,
) -> Result<FolderImportExecutionResult, UiError> {
    if !profile.memory_allowed(Stage::Persist) {
        return Err(error(
            "memory_disabled",
            "请先开启本机工作记忆，再执行目录整理与入库。",
        ));
    }
    let stored = load_folder_plan(state, kb, plan_id)?;
    let plan = &stored.plan;
    let ts = now_ms();

    let ans_large = answers
        .get("q_large_files")
        .map(String::as_str)
        .unwrap_or("skip_large");
    let ans_noise = answers
        .get("q_noise_unrelated")
        .map(String::as_str)
        .unwrap_or("exclude_all_noise");
    let ans_merge = answers
        .get("q_merge_duplicates")
        .map(String::as_str)
        .unwrap_or("merge_related");
    let ans_ambig = answers
        .get("q_ambiguous_items")
        .map(String::as_str)
        .unwrap_or("route_to_knowledge");
    let ans_scope = answers
        .get("q_parse_scope")
        .map(String::as_str)
        .unwrap_or("priority_high_medium");

    let overrides_map: BTreeMap<&str, &FolderGroupOverride> = group_overrides
        .unwrap_or(&[])
        .iter()
        .map(|o| (o.group_id.as_str(), o))
        .collect();

    // Effective group specifications (supports un-merging when `keep_separate` is chosen).
    struct EffectiveGroup {
        key: String,
        title: String,
        category: String,
        importance: String,
        merged_from: Vec<String>,
        sub_topics: Vec<String>,
        files: Vec<ScannedFileRecord>,
    }

    let mut files_by_group: BTreeMap<String, Vec<ScannedFileRecord>> = BTreeMap::new();
    for f in &stored.files {
        files_by_group
            .entry(f.group_id.clone())
            .or_default()
            .push(f.clone());
    }

    let mut effective_groups: Vec<EffectiveGroup> = Vec::new();
    let mut skipped_files = 0u32;

    for g in &plan.groups {
        let g_files = files_by_group.remove(&g.id).unwrap_or_default();
        let ov = overrides_map.get(g.id.as_str()).copied();
        let mut category = ov
            .and_then(|o| o.category.clone())
            .unwrap_or_else(|| g.category.clone());

        // Apply question answers to default inclusion & category routing.
        let mut include = match category.as_str() {
            "noise" => ans_noise == "import_all",
            "unrelated" => matches!(ans_noise, "keep_unrelated_as_archive" | "import_all"),
            "ambiguous" => match ans_ambig {
                "skip_ambiguous" => false,
                "route_to_knowledge" => {
                    category = "knowledge".into();
                    true
                }
                "create_umbrella_project" => {
                    category = "umbrella_project".into();
                    true
                }
                _ => true,
            },
            _ => true,
        };
        if let Some(explicit_inc) = ov.and_then(|o| o.include) {
            include = explicit_inc;
        }
        if !include {
            skipped_files = skipped_files.saturating_add(g_files.len() as u32);
            continue;
        }

        if ans_merge == "keep_separate" && g.merged_from.len() > 1 {
            let mut by_raw: BTreeMap<String, Vec<ScannedFileRecord>> = BTreeMap::new();
            for f in g_files {
                by_raw.entry(f.raw_topic_path.clone()).or_default().push(f);
            }
            for (raw_path, sub_files) in by_raw {
                effective_groups.push(EffectiveGroup {
                    key: format!("sep:{}::{}", plan.root_path, raw_path),
                    title: raw_path.replace('\\', " / "),
                    category: category.clone(),
                    importance: g.importance.clone(),
                    merged_from: Vec::new(),
                    sub_topics: Vec::new(),
                    files: sub_files,
                });
            }
        } else {
            effective_groups.push(EffectiveGroup {
                key: format!("{}::{}", plan.root_path, g.canonical_name),
                title: g.canonical_name.clone(),
                category,
                importance: g.importance.clone(),
                merged_from: g.merged_from.clone(),
                sub_topics: g.sub_topics.clone(),
                files: g_files,
            });
        }
    }

    // Consolidate any `umbrella_project` groups into one unified umbrella project node.
    let mut umbrella_files = Vec::new();
    let mut umbrella_sources = Vec::new();
    effective_groups.retain(|g| {
        if g.category == "umbrella_project" {
            umbrella_sources.push(g.title.clone());
            umbrella_files.extend(g.files.clone());
            false
        } else {
            true
        }
    });
    if !umbrella_files.is_empty() {
        effective_groups.push(EffectiveGroup {
            key: format!("{}::__umbrella_project__", plan.root_path),
            title: "综合管理/根文档".into(),
            category: "project".into(),
            importance: "medium".into(),
            merged_from: umbrella_sources,
            sub_topics: Vec::new(),
            files: umbrella_files,
        });
    }

    // Build idempotent Hierarchical Knowledge Graph directly in KbStore using
    // preloaded active-node lookup and bounded batched SQLite transactions!
    let root_node_id = format!("kb-folder-root:{}", short_hash(&plan.root_path));
    let mut projects_created = 0u32;
    let mut knowledge_created = 0u32;
    let mut documents_linked = 0u32;
    let mut edges_created = 0u32;
    let mut indexed_large_files = 0u32;
    let mut hierarchy_preview: Vec<FolderHierarchyNodePreview> = Vec::new();
    let mut parse_candidates: Vec<ScannedFileRecord> = Vec::new();

    let mut active_lookup = ActiveKbNodeLookup::load(kb);
    let mut planned_nodes: BTreeMap<String, StoredKbNode> = BTreeMap::new();
    let mut planned_edges: BTreeMap<String, StoredKbEdge> = BTreeMap::new();
    let mut planned_timeline: BTreeMap<String, StoredTimelineEntry> = BTreeMap::new();

    let stage_node = |map: &mut BTreeMap<String, StoredKbNode>, node: StoredKbNode| {
        let id = node.id.clone();
        let merged = merge_idempotent_node(map.remove(&id), node);
        map.insert(id, merged);
    };
    let stage_edge = |map: &mut BTreeMap<String, StoredKbEdge>, edge: StoredKbEdge| {
        map.insert(edge.id.clone(), edge);
    };

    let proj_total = effective_groups
        .iter()
        .filter(|g| g.category == "project")
        .count();
    let know_total = effective_groups
        .iter()
        .filter(|g| g.category == "knowledge")
        .count();
    let all_included_ts: Vec<i64> = effective_groups
        .iter()
        .flat_map(|g| g.files.iter())
        .filter(|f| (!f.is_noise || ans_noise == "import_all") && (!f.is_large || ans_large != "skip_large"))
        .filter_map(|f| effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts))
        .collect();
    let root_temporal = compute_group_temporal_stats(&all_included_ts, ts);
    let root_work_ms = root_temporal.anchor_work_ms.unwrap_or(ts).min(ts);
    let root_created_ms = root_temporal
        .earliest_modified_ms
        .unwrap_or(root_work_ms)
        .min(root_work_ms);
    let mut root_tags = vec!["工作区".to_owned(), "目录导入".to_owned()];
    if root_temporal.is_historical {
        root_tags.push("历史阶段资料".to_owned());
    }
    if let Some(ref ym) = root_temporal.dominant_ym_tag {
        root_tags.push(ym.clone());
    }
    if let Some(ref zh) = root_temporal.dominant_zh_tag
        && !root_tags.contains(zh)
    {
        root_tags.push(zh.clone());
    }
    let root_period_note = match &root_temporal.dominant_period {
        Some(p) if root_temporal.is_historical => format!("主要工作时段：{p}（历史阶段）。"),
        Some(p) => format!("主要工作时段：{p}。"),
        None => String::new(),
    };
    stage_node(
        &mut planned_nodes,
        StoredKbNode {
            id: root_node_id.clone(),
            kind: "topic".into(),
            title: plan.root_name.clone(),
            summary: format!(
                "工作区目录导入（{}）：涵盖 {} 个项目、{} 个知识资料集，总计 {} 份文件。{}",
                plan.root_path, proj_total, know_total, plan.total_files, root_period_note
            ),
            tags: root_tags,
            aliases: vec![plan.root_path.clone()],
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "curated".into(),
            evidence_ids: Vec::new(),
            created_ms: root_created_ms,
            updated_ms: root_work_ms,
            deleted: false,
        },
    );
    active_lookup.remember("topic", &plan.root_name, &root_node_id, "curated");

    let mut archive_hub_id: Option<String> = None;

    for eg in effective_groups {
        let is_archive = eg.category == "unrelated" || eg.category == "noise";
        let group_node_id_prefix = match eg.category.as_str() {
            "project" => "kb-folder-proj:",
            "knowledge" => "kb-folder-know:",
            _ => "kb-folder-misc:",
        };
        let default_group_node_id = format!("{group_node_id_prefix}{}", short_hash(&eg.key));
        let mut active_files = Vec::new();
        for f in eg.files {
            if f.is_noise && ans_noise != "import_all" {
                skipped_files += 1;
                continue;
            }
            if f.is_large && ans_large == "skip_large" {
                skipped_files += 1;
                continue;
            }
            active_files.push(f);
        }
        if active_files.is_empty() {
            continue;
        }

        // Compute real temporal footprint for this group from its active files.
        let mut group_ts: Vec<i64> = active_files
            .iter()
            .filter(|f| f.is_parseable)
            .filter_map(|f| effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts))
            .collect();
        if group_ts.is_empty() {
            group_ts = active_files
                .iter()
                .filter_map(|f| effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts))
                .collect();
        }
        let group_temporal = compute_group_temporal_stats(&group_ts, ts);
        let group_work_ms = group_temporal.anchor_work_ms.unwrap_or(ts).min(ts);
        let group_created_ms = group_temporal
            .earliest_modified_ms
            .unwrap_or(group_work_ms)
            .min(group_work_ms);

        let (node_kind, mut base_tags, parent_id, edge_rel, edge_label) = match eg.category.as_str() {
            "project" => {
                let mut tags = if group_temporal.is_historical {
                    vec![
                        "历史阶段项目".to_owned(),
                        "项目".to_owned(),
                        "历史阶段资料".to_owned(),
                    ]
                } else {
                    vec!["推进项目".to_owned(), "项目".to_owned()]
                };
                tags.push(format!("重要度:{}", importance_label_zh(&eg.importance)));
                tags.push("目录导入".to_owned());
                (
                    "project",
                    tags,
                    root_node_id.clone(),
                    "part_of",
                    "隶属于",
                )
            }
            "knowledge" => {
                let mut tags = vec![
                    "知识资料".to_owned(),
                    "参考规范".to_owned(),
                    format!("重要度:{}", importance_label_zh(&eg.importance)),
                    "目录导入".to_owned(),
                ];
                if group_temporal.is_historical {
                    tags.push("历史阶段资料".to_owned());
                }
                (
                    "topic",
                    tags,
                    root_node_id.clone(),
                    "part_of",
                    "隶属于",
                )
            }
            _ => {
                let hub = match &archive_hub_id {
                    Some(id) => id.clone(),
                    None => {
                        let hid = format!("kb-folder-arch:{}", short_hash(&plan.root_path));
                        stage_node(
                            &mut planned_nodes,
                            StoredKbNode {
                                id: hid.clone(),
                                kind: "topic".into(),
                                title: format!("{} · 独立存档", plan.root_name),
                                summary: "用户选择保留存档的非核心杂项资料集合".into(),
                                tags: vec!["独立存档".into(), "目录导入".into()],
                                aliases: Vec::new(),
                                project_id: None,
                                role: None,
                                identity: None,
                                verified: true,
                                origin: "curated".into(),
                                evidence_ids: Vec::new(),
                                created_ms: root_created_ms,
                                updated_ms: root_work_ms,
                                deleted: false,
                            },
                        );
                        stage_edge(
                            &mut planned_edges,
                            build_folder_edge(
                                &hid,
                                &root_node_id,
                                "archived_under",
                                "归档于",
                                root_work_ms,
                            ),
                        );
                        edges_created += 1;
                        archive_hub_id = Some(hid.clone());
                        hid
                    }
                };
                let mut tags = vec!["独立存档".to_owned(), "目录导入".to_owned()];
                if group_temporal.is_historical {
                    tags.push("历史阶段资料".to_owned());
                }
                ("topic", tags, hub, "archived_under", "归档于")
            }
        };

        let group_node_id = if matches!(node_kind, "project" | "topic") {
            active_lookup
                .find(node_kind, &eg.title)
                .filter(|id| id != &root_node_id && id != &parent_id)
                .unwrap_or(default_group_node_id)
        } else {
            default_group_node_id
        };

        if let Some(ref ym) = group_temporal.dominant_ym_tag
            && !base_tags.contains(ym)
        {
            base_tags.push(ym.clone());
        }
        if let Some(ref zh) = group_temporal.dominant_zh_tag
            && !base_tags.contains(zh)
        {
            base_tags.push(zh.clone());
        }
        if let Some(ref p) = group_temporal.dominant_period
            && !base_tags.contains(p)
        {
            base_tags.push(p.clone());
        }

        let parseable_in_group = active_files.iter().filter(|f| f.is_parseable).count();
        let mut summary_parts = vec![format!(
            "包含 {} 份文件（其中可解析业务文档 {} 份）",
            active_files.len(),
            parseable_in_group
        )];
        if let Some((_, _, _, ref anchor_date, _)) = shanghai_ymd_hm(group_work_ms)
            && group_temporal.anchor_work_ms.is_some()
        {
            let period_display = group_temporal
                .dominant_period
                .as_deref()
                .unwrap_or(anchor_date.as_str());
            if group_temporal.is_historical {
                summary_parts.push(format!(
                    "主要工作时间：{period_display}（最近修改 {anchor_date}，历史阶段）"
                ));
            } else {
                summary_parts.push(format!(
                    "主要工作时间：{period_display}（最近修改 {anchor_date}，近期活跃）"
                ));
            }
        }
        if !eg.merged_from.is_empty() {
            summary_parts.push(format!("跨目录合并来源：{}", eg.merged_from.join("、")));
        }
        if !eg.sub_topics.is_empty() {
            summary_parts.push(format!(
                "核心子目录：{}",
                eg.sub_topics.iter().take(6).cloned().collect::<Vec<_>>().join("、")
            ));
        }

        let group_summary = summary_parts.join("；");
        stage_node(
            &mut planned_nodes,
            StoredKbNode {
                id: group_node_id.clone(),
                kind: node_kind.into(),
                title: eg.title.clone(),
                summary: group_summary.clone(),
                tags: base_tags.clone(),
                aliases: eg.merged_from.clone(),
                project_id: if node_kind == "project" {
                    Some(group_node_id.clone())
                } else {
                    None
                },
                role: None,
                identity: None,
                verified: true,
                origin: "curated".into(),
                evidence_ids: Vec::new(),
                created_ms: group_created_ms,
                updated_ms: group_work_ms,
                deleted: false,
            },
        );
        active_lookup.remember(node_kind, &eg.title, &group_node_id, "curated");
        if node_kind == "project" {
            projects_created += 1;
        } else if !is_archive {
            knowledge_created += 1;
        }

        stage_edge(
            &mut planned_edges,
            build_folder_edge(&group_node_id, &parent_id, edge_rel, edge_label, group_work_ms),
        );
        edges_created += 1;

        // Sort files inside this group: high -> medium -> low, parseable first, non-large first.
        active_files.sort_by(|a, b| {
            importance_rank(&a.importance)
                .cmp(&importance_rank(&b.importance))
                .then_with(|| b.is_parseable.cmp(&a.is_parseable))
                .then_with(|| a.is_large.cmp(&b.is_large))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });

        // Create representative child nodes (core docs/meetings + index-only large files).
        let mut child_titles = Vec::new();
        let mut normal_children = 0usize;
        for f in &active_files {
            let is_index_only_large = f.is_large && ans_large == "index_only_large";
            let create_child = is_index_only_large
                || (normal_children < MAX_REPRESENTATIVE_CHILDREN_PER_GROUP && f.is_parseable);
            if create_child {
                let doc_node_id = format!(
                    "kb-folder-doc:{}",
                    short_hash(&format!("{}::{}", plan.root_path, f.rel_path))
                );
                let doc_work_ms = effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, ts)
                    .unwrap_or(group_work_ms)
                    .min(ts);
                let doc_is_historical =
                    group_temporal.is_historical || ts.saturating_sub(doc_work_ms) > HISTORICAL_AGE_MS;
                let (child_kind, child_rel, child_rel_label) = if f.is_meeting {
                    ("event", "meeting_of", "项目会议")
                } else if eg.category == "knowledge" {
                    ("document", "reference_for", "参考资料")
                } else {
                    ("document", "belongs_to", "归属项目")
                };
                let mut tags = vec![
                    format!("重要度:{}", importance_label_zh(&f.importance)),
                    "目录导入".to_owned(),
                ];
                if doc_is_historical {
                    tags.push("历史阶段资料".into());
                }
                let doc_date_note = if let Some((dy, dm, _, ref ddate, _)) = shanghai_ymd_hm(doc_work_ms) {
                    let ym = format!("{dy:04}-{dm:02}");
                    let zh = format!("{dy}年{dm}月");
                    if !tags.contains(&ym) {
                        tags.push(ym);
                    }
                    if !tags.contains(&zh) {
                        tags.push(zh);
                    }
                    if doc_is_historical {
                        format!("；修改于 {ddate}，历史阶段")
                    } else {
                        format!("；修改于 {ddate}")
                    }
                } else {
                    String::new()
                };
                if is_index_only_large {
                    tags.push("仅索引".into());
                    tags.push("超大文件".into());
                    indexed_large_files += 1;
                } else {
                    normal_children += 1;
                }
                let doc_summary = if is_index_only_large {
                    format!(
                        "超大文件元数据索引卡（{}，{}）：{}{}",
                        format_size_mb(f.size_bytes),
                        f.ext,
                        f.rel_path,
                        doc_date_note
                    )
                } else {
                    format!(
                        "路径：{}（{}）{}",
                        f.rel_path,
                        format_size_mb(f.size_bytes),
                        doc_date_note
                    )
                };
                stage_node(
                    &mut planned_nodes,
                    StoredKbNode {
                        id: doc_node_id.clone(),
                        kind: child_kind.into(),
                        title: f.file_name.clone(),
                        summary: doc_summary,
                        tags,
                        aliases: vec![f.rel_path.clone()],
                        project_id: if node_kind == "project" {
                            Some(group_node_id.clone())
                        } else {
                            None
                        },
                        role: None,
                        identity: None,
                        verified: true,
                        origin: "curated".into(),
                        evidence_ids: Vec::new(),
                        created_ms: doc_work_ms,
                        updated_ms: doc_work_ms,
                        deleted: false,
                    },
                );
                stage_edge(
                    &mut planned_edges,
                    build_folder_edge(
                        &doc_node_id,
                        &group_node_id,
                        child_rel,
                        child_rel_label,
                        doc_work_ms,
                    ),
                );
                documents_linked += 1;
                edges_created += 1;
                if child_titles.len() < 6 {
                    child_titles.push(f.file_name.clone());
                }
            }

            // Collect parse queue candidates according to `q_parse_scope` and `q_large_files`.
            let eligible_for_parse = ans_scope != "structure_index_only"
                && f.is_parseable
                && is_native_batch_ext(&f.ext)
                && (!f.is_large || ans_large == "force_parse_large")
                && (ans_scope == "parse_all_docs"
                    || matches!(f.importance.as_str(), "high" | "medium"));
            if eligible_for_parse {
                parse_candidates.push(f.clone());
            }
        }

        // Create an idempotent Timeline entry anchored to the group's REAL work date
        // so March 2026 imported folders sit accurately on March 2026 and never pollute Today.
        if !is_archive
            && let Some((_, _, _, occurred_date, occurred_time)) = shanghai_ymd_hm(group_work_ms)
        {
            let dedupe_key = format!("folder-import:{group_node_id}");
            let existing = kb.find_timeline_by_dedupe(&dedupe_key).ok().flatten();
            let entry_id = existing.as_ref().map(|e| e.id).unwrap_or_else(EntityId::new);
            let tl_title = if let Some(ref period) = group_temporal.dominant_period {
                format!("{}（{}）", eg.title, period)
            } else {
                eg.title.clone()
            };
            let mut tl_body = group_summary.clone();
            if !child_titles.is_empty() {
                tl_body.push_str(&format!("\n代表文档：{}", child_titles.join("、")));
            }
            planned_timeline.insert(
                dedupe_key.clone(),
                StoredTimelineEntry {
                    id: entry_id,
                    entry_type: if node_kind == "project" {
                        "work_event".into()
                    } else {
                        "import_doc".into()
                    },
                    source_type: "import".into(),
                    title: tl_title,
                    body: tl_body,
                    occurred_date,
                    occurred_time,
                    occurred_ms: group_work_ms,
                    tags: base_tags,
                    project_id: if node_kind == "project" {
                        Some(group_node_id.clone())
                    } else {
                        None
                    },
                    person_ids: Vec::new(),
                    todo_status: None,
                    source_ref: None,
                    extra_source_refs: Vec::new(),
                    source_label: Some(format!("目录导入 · {}", plan.root_name)),
                    dedupe_key: Some(dedupe_key),
                    created_ms: existing
                        .as_ref()
                        .map(|e| e.created_ms.min(group_created_ms))
                        .unwrap_or(group_created_ms),
                    updated_ms: group_work_ms,
                    deleted: false,
                },
            );
        }

        hierarchy_preview.push(FolderHierarchyNodePreview {
            id: group_node_id,
            title: eg.title,
            kind: node_kind.into(),
            importance: eg.importance,
            file_count: active_files.len() as u32,
            merged_from: eg.merged_from,
            children: child_titles,
        });
    }

    // Batch-merge with existing active KB nodes in ONE indexed read, then persist
    // all nodes, edges, and timeline entries in bounded chunked SQLite transactions.
    let planned_ids: Vec<String> = planned_nodes.keys().cloned().collect();
    let mut existing_by_id: BTreeMap<String, StoredKbNode> = kb
        .get_nodes_by_ids(&planned_ids)
        .unwrap_or_default()
        .into_iter()
        .map(|n| (n.id.clone(), n))
        .collect();
    let final_nodes: Vec<StoredKbNode> = planned_nodes
        .into_values()
        .map(|node| {
            let existing = existing_by_id.remove(&node.id);
            merge_idempotent_node(existing, node)
        })
        .collect();
    let final_edges: Vec<StoredKbEdge> = planned_edges.into_values().collect();
    kb.upsert_nodes_and_edges_batch(&final_nodes, &final_edges, "folder_organizer_kg", true)?;
    if !planned_timeline.is_empty() {
        let final_tl: Vec<StoredTimelineEntry> = planned_timeline.into_values().collect();
        let _ = kb.upsert_timeline_entries_batch(&final_tl, "folder_organizer_timeline", true);
    }

    // Order parse queue strictly: high -> medium -> low, then smaller docs first for fast initial recall!
    parse_candidates.sort_by(|a, b| {
        importance_rank(&a.importance)
            .cmp(&importance_rank(&b.importance))
            .then_with(|| a.size_bytes.cmp(&b.size_bytes))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });

    let (max_files, max_bytes) = if ans_scope == "parse_all_docs" {
        (ALL_DOCS_BATCH_MAX_FILES, ALL_DOCS_BATCH_MAX_BYTES)
    } else {
        (PRIORITY_BATCH_MAX_FILES, PRIORITY_BATCH_MAX_BYTES)
    };
    let mut selected_paths: Vec<PathBuf> = Vec::new();
    let mut queued_bytes = 0u64;
    let mut queue_capped = false;
    for cand in &parse_candidates {
        // Respect individual native import size safety limits (~32 MiB per file unless forced).
        let per_file_cap = if ans_large == "force_parse_large" {
            max_bytes
        } else {
            32 * 1024 * 1024
        };
        if cand.size_bytes == 0 || cand.size_bytes > per_file_cap {
            continue;
        }
        if selected_paths.len() >= max_files || queued_bytes.saturating_add(cand.size_bytes) > max_bytes {
            queue_capped = true;
            break;
        }
        let pb = PathBuf::from(&cand.abs_path);
        if verbatim_fs_path(&pb).is_file() {
            queued_bytes = queued_bytes.saturating_add(cand.size_bytes);
            selected_paths.push(pb);
        }
    }

    let mut batch_id = None;
    let mut queued_for_parse = 0u32;
    if !selected_paths.is_empty() && imports.ready() {
        match FrozenBatch::from_files(&selected_paths) {
            Ok(frozen) if !frozen.preview.files.is_empty() => match batch_staging.stage(frozen) {
                Ok(staged) => {
                    let policy_epoch = profile
                        .policy()
                        .cache_stamp()
                        .map(|s| s.epochs.policy)
                        .unwrap_or(1);
                    match imports.adopt_batch(
                        batch_staging,
                        staged.id,
                        ImportUse::Background,
                        policy_epoch,
                    ) {
                        Ok(batch) => {
                            queued_for_parse = batch.items.len() as u32;
                            batch_id = Some(batch.id);
                        }
                        Err(err) => {
                            eprintln!(
                                "folder_organizer: adopt_batch failed (plan={}, staged={}): [{}] {}",
                                plan.plan_id, staged.id, err.code, err.message
                            );
                            let _ = batch_staging.discard(staged.id);
                        }
                    }
                }
                Err(err) => {
                    eprintln!(
                        "folder_organizer: batch_staging.stage failed (plan={}, files={}): [{}] {}",
                        plan.plan_id,
                        selected_paths.len(),
                        err.code,
                        err.message
                    );
                }
            },
            Ok(_) => {}
            Err(err) => {
                eprintln!(
                    "folder_organizer: FrozenBatch::from_files failed (plan={}, files={}): [{}] {}",
                    plan.plan_id,
                    selected_paths.len(),
                    err.code,
                    err.message
                );
            }
        }
    }

    // Mark plan executed in SQLite.
    let _ = kb.commit_kbg("folder_plan_executed", &plan.plan_id, |tx| {
        tx.execute(
            "UPDATE kbg_folder_import_plans SET status='executed', updated_at_ms=?2 WHERE plan_id=?1",
            rusqlite::params![plan.plan_id, ts],
        )?;
        Ok(serde_json::json!({"plan_id": plan.plan_id, "status": "executed"}))
    });

    let summary = format!(
        "目录「{}」整理完成：已构建 {} 个推进项目、{} 个知识资料集、关联 {} 个核心文档/索引卡与 {} 条层级边，跳过 {} 份无关或超大文件{}。",
        plan.root_name,
        projects_created,
        knowledge_created,
        documents_linked,
        edges_created,
        skipped_files,
        if queued_for_parse > 0 {
            format!("，已提交 {} 份高优先级文档进入后台解析队列", queued_for_parse)
        } else {
            String::new()
        }
    );

    Ok(FolderImportExecutionResult {
        plan_id: plan.plan_id.clone(),
        root_node_id,
        batch_id,
        projects_created,
        knowledge_created,
        documents_linked,
        edges_created,
        indexed_large_files,
        skipped_files,
        queued_for_parse,
        queue_capped,
        hierarchy_preview,
        summary,
    })
}

/// Finds an existing active, non-deleted, non-merged-away KB node matching
/// `(kind, normalize_canonical_title(title))`.
pub(crate) fn find_existing_active_kb_node_id(
    kb: &KbStore,
    kind: &str,
    title: &str,
) -> Option<String> {
    let target_norm = crate::desktop_root::kb_curation::normalize_canonical_title(title);
    if target_norm.is_empty() {
        return None;
    }
    let merges = kb.list_merges().unwrap_or_default();
    let overrides = kb.list_overrides().unwrap_or_default();
    let nodes = kb.list_nodes(false).ok()?;
    let mut best: Option<(u8, String)> = None;
    for node in nodes {
        if node.deleted {
            continue;
        }
        if KbStore::resolve_merge_target(&merges, &node.id) != node.id {
            continue;
        }
        let ov = overrides.get(&node.id);
        if ov.is_some_and(|o| o.deleted) {
            continue;
        }
        let effective_kind = ov.and_then(|o| o.kind.as_deref()).unwrap_or(&node.kind);
        if effective_kind != kind {
            continue;
        }
        let effective_title = ov
            .and_then(|o| o.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&node.title);
        if crate::desktop_root::kb_curation::normalize_canonical_title(effective_title)
            != target_norm
        {
            continue;
        }
        let rank: u8 = if node.origin == "manual" {
            0
        } else if node.id.starts_with("kb-folder-") {
            1
        } else if node.id.starts_with("kb-project:") || node.id.starts_with("kb-topic:") {
            2
        } else {
            3
        };
        if best
            .as_ref()
            .is_none_or(|(best_rank, best_id)| (rank, &node.id) < (*best_rank, best_id))
        {
            best = Some((rank, node.id));
        }
    }
    best.map(|(_, id)| id)
}

pub(crate) fn merge_idempotent_node(
    existing: Option<StoredKbNode>,
    mut node: StoredKbNode,
) -> StoredKbNode {
    if let Some(existing) = existing
        && !existing.deleted
    {
        if existing.created_ms >= MIN_VALID_WORK_MS && node.created_ms >= MIN_VALID_WORK_MS {
            node.created_ms = existing.created_ms.min(node.created_ms);
        } else {
            node.created_ms = existing.created_ms;
        }
        if existing.origin == "manual" {
            node.origin = existing.origin;
            if !existing.summary.trim().is_empty() {
                if node.summary.trim().is_empty()
                    || existing.summary.contains(node.summary.trim())
                {
                    node.summary = existing.summary;
                } else {
                    node.summary = format!("{}\n{}", existing.summary.trim(), node.summary.trim());
                }
            }
        } else if node.summary.trim().is_empty() && !existing.summary.trim().is_empty() {
            node.summary = existing.summary;
        }
        for t in existing.tags {
            if !node.tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                node.tags.push(t);
            }
        }
        // Preserve any extra user aliases / evidence already attached.
        for a in existing.aliases {
            if !node.aliases.iter().any(|x| x.eq_ignore_ascii_case(&a)) {
                node.aliases.push(a);
            }
        }
        for ev in existing.evidence_ids {
            if !node.evidence_ids.contains(&ev) {
                node.evidence_ids.push(ev);
            }
        }
        if node.role.is_none() {
            node.role = existing.role;
        }
        if node.identity.is_none() {
            node.identity = existing.identity;
        }
        node.verified |= existing.verified;
    }
    node
}

pub(crate) fn build_folder_edge(
    from_id: &str,
    to_id: &str,
    relation: &str,
    relation_label: &str,
    ts: i64,
) -> StoredKbEdge {
    let edge_id = format!(
        "kb-edge:folder:{}:{}:{}",
        short_hash(from_id),
        short_hash(to_id),
        relation
    );
    StoredKbEdge {
        id: edge_id,
        from_id: from_id.to_owned(),
        to_id: to_id.to_owned(),
        relation: relation.to_owned(),
        relation_label: relation_label.to_owned(),
        note: Some("目录结构层级关系".into()),
        origin: "curated".into(),
        evidence_ids: Vec::new(),
        created_ms: ts,
        updated_ms: ts,
        deleted: false,
    }
}

#[allow(dead_code)]
pub(crate) fn upsert_idempotent_node(kb: &KbStore, node: StoredKbNode) -> Result<(), UiError> {
    let existing = kb.get_node(&node.id).ok().flatten();
    let merged = merge_idempotent_node(existing, node);
    kb.upsert_node(&merged)
}

#[allow(dead_code)]
pub(crate) fn upsert_idempotent_edge(
    kb: &KbStore,
    from_id: &str,
    to_id: &str,
    relation: &str,
    relation_label: &str,
    ts: i64,
) -> Result<(), UiError> {
    kb.upsert_edge(&build_folder_edge(from_id, to_id, relation, relation_label, ts))
}

