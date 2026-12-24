//! Opt-In Watched Project Folders Incremental Sync Engine (strictly READ-ONLY on user disk).
use crate::{
    desktop_imports::DesktopImports,
    desktop_root::DesktopRoot,
    folder_organizer::{
        DEFAULT_LARGE_FILE_THRESHOLD_MB, HISTORICAL_AGE_MS, ScannedFileRecord,
        analyze_folder_readonly, compute_group_temporal_stats, effective_file_work_ms,
        format_size_mb, importance_label_zh, is_native_batch_ext, shanghai_ymd_hm, short_hash,
        upsert_idempotent_edge, upsert_idempotent_node,
    },
    kb_store::{KbStore, StoredKbNode, now_ms},
    native_batch::{BatchStaging, FrozenBatch, validate_local_directory},
    profile::LocalProfile,
};
use memoweave_desktop::{
    DesktopView, ImportUse, UiError, WatchedFolderItem, WatchedFolderScanSummary, error,
};
use memoweave_domain::RunId;
use memoweave_policy::Stage;
use memoweave_storage::rusqlite;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

const WATCHED_PARSE_MAX_FILES: usize = 64;
const WATCHED_PARSE_MAX_BYTES: u64 = 64 * 1024 * 1024;
const WATCHED_PER_FILE_MAX_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
struct TrackedFileSnapshot {
    rel_path: String,
    abs_path: String,
    file_name: String,
    ext: String,
    size_bytes: u64,
    mtime_ms: i64,
    category: String,
    group_key: String,
    project_title: String,
    importance: String,
    is_parseable: bool,
    is_large: bool,
    is_meeting: bool,
}

#[derive(Debug, Clone)]
struct StoredTrackedFile {
    size_bytes: u64,
    mtime_ms: i64,
}

fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{stripped}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_owned()
    } else {
        raw.into_owned()
    }
}

fn read_mtime_ms(path: &Path) -> i64 {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64)
}

fn watched_err() -> UiError {
    error("watched_folder_storage_error", "监听文件夹记录读写失败，请稍后重试。")
}

pub(crate) fn count_watched_folders(kb: &KbStore) -> Result<usize, UiError> {
    if !kb.is_readable() {
        return Ok(0);
    }
    let count = kb
        .storage_reader()
        .query(|db| {
            db.query_row("SELECT COUNT(*) FROM kbg_watched_folders", [], |r| {
                r.get::<_, i64>(0)
            })
        })
        .map_err(|_| watched_err())?;
    Ok(count.max(0) as usize)
}

pub(crate) fn list_watched_folders_from_kb(kb: &KbStore) -> Result<Vec<WatchedFolderItem>, UiError> {
    if !kb.is_readable() {
        return Ok(Vec::new());
    }
    kb.storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT id,path,name,auto_parse_new,large_file_threshold_mb,last_scan_ms,last_added,last_modified,last_removed,total_tracked_files,created_at
                 FROM kbg_watched_folders
                 ORDER BY created_at DESC",
                [],
                |r| {
                    Ok(WatchedFolderItem {
                        id: r.get(0)?,
                        path: r.get(1)?,
                        name: r.get(2)?,
                        auto_parse_new: r.get::<_, i32>(3)? != 0,
                        large_file_threshold_mb: r.get::<_, i64>(4)?.max(1) as u64,
                        last_scan_ms: r.get(5)?,
                        last_added: r.get::<_, i64>(6)?.max(0) as u32,
                        last_modified: r.get::<_, i64>(7)?.max(0) as u32,
                        last_removed: r.get::<_, i64>(8)?.max(0) as u32,
                        total_tracked_files: r.get::<_, i64>(9)?.max(0) as u32,
                        created_at: r.get(10)?,
                    })
                },
            )
        })
        .map_err(|_| watched_err())
}

fn load_tracked_files(
    kb: &KbStore,
    folder_id: &str,
) -> Result<BTreeMap<String, StoredTrackedFile>, UiError> {
    let rows = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT rel_path,size_bytes,mtime_ms FROM kbg_watched_folder_files WHERE folder_id=?1",
                [folder_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        StoredTrackedFile {
                            size_bytes: r.get::<_, i64>(1)?.max(0) as u64,
                            mtime_ms: r.get(2)?,
                        },
                    ))
                },
            )
        })
        .map_err(|_| watched_err())?;
    Ok(rows.into_iter().collect())
}

/// Runs pure read-only structural triage using `folder_organizer.rs` rules
/// (noise exclusion, 100MB large file threshold, PARA classification, cross-folder merge).
fn collect_folder_snapshot(
    folder_path: &Path,
    threshold_mb: u64,
) -> Result<(String, String, Vec<TrackedFileSnapshot>), UiError> {
    let stored = analyze_folder_readonly(folder_path, Some(threshold_mb))?;
    let root_path_key = stored.plan.root_path.clone();
    let root_name = stored.plan.root_name.clone();

    let group_meta: BTreeMap<&str, (&str, &str, &str)> = stored
        .plan
        .groups
        .iter()
        .map(|g| {
            (
                g.id.as_str(),
                (
                    g.category.as_str(),
                    g.canonical_name.as_str(),
                    g.importance.as_str(),
                ),
            )
        })
        .collect();

    let mut out = Vec::new();
    for f in &stored.files {
        if f.is_noise {
            continue;
        }
        let (raw_cat, canonical_name, group_imp) = group_meta
            .get(f.group_id.as_str())
            .copied()
            .unwrap_or(("knowledge", f.raw_topic_label.as_str(), f.importance.as_str()));
        if matches!(raw_cat, "noise" | "unrelated") {
            continue;
        }
        let effective_cat = if raw_cat == "project" {
            "project"
        } else {
            "knowledge"
        };
        let mtime_ms = read_mtime_ms(Path::new(&f.abs_path));
        out.push(TrackedFileSnapshot {
            rel_path: f.rel_path.clone(),
            abs_path: f.abs_path.clone(),
            file_name: f.file_name.clone(),
            ext: f.ext.clone(),
            size_bytes: f.size_bytes,
            mtime_ms,
            category: effective_cat.to_owned(),
            group_key: format!("{root_path_key}::{canonical_name}"),
            project_title: canonical_name.to_owned(),
            importance: if f.importance.is_empty() {
                group_imp.to_owned()
            } else {
                f.importance.clone()
            },
            is_parseable: f.is_parseable,
            is_large: f.is_large,
            is_meeting: f.is_meeting,
        });
    }
    Ok((root_path_key, root_name, out))
}

fn sync_incremental_kg(
    kb: &KbStore,
    root_path_key: &str,
    root_name: &str,
    changed_files: &[&TrackedFileSnapshot],
    removed_rel_paths: &[String],
    ts: i64,
) -> Result<(u32, u32), UiError> {
    let mut nodes_updated = 0u32;
    let mut edges_updated = 0u32;

    // Soft-delete stale doc nodes for removed files (never touches user files or unrelated KG nodes).
    for rel in removed_rel_paths {
        let doc_node_id = format!(
            "kb-folder-doc:{}",
            short_hash(&format!("{root_path_key}::{rel}"))
        );
        if let Ok(Some(mut existing)) = kb.get_node(&doc_node_id)
            && !existing.deleted
        {
            existing.deleted = true;
            existing.updated_ms = ts;
            let _ = kb.upsert_node(&existing);
            nodes_updated += 1;
        }
    }

    let supported_changed: Vec<&TrackedFileSnapshot> = changed_files
        .iter()
        .copied()
        .filter(|f| f.is_parseable && !f.is_large)
        .collect();
    if supported_changed.is_empty() {
        return Ok((nodes_updated, edges_updated));
    }

    let all_ts: Vec<i64> = supported_changed
        .iter()
        .filter_map(|f| {
            effective_file_work_ms((f.mtime_ms > 0).then_some(f.mtime_ms), &f.rel_path, &f.file_name, ts)
        })
        .collect();
    let root_temporal = compute_group_temporal_stats(&all_ts, ts);
    let root_work_ms = root_temporal.anchor_work_ms.unwrap_or(ts).min(ts);
    let root_created_ms = root_temporal
        .earliest_modified_ms
        .unwrap_or(root_work_ms)
        .min(root_work_ms);
    let mut root_tags = vec!["工作区".into(), "监听目录".into()];
    if root_temporal.is_historical {
        root_tags.push("历史阶段资料".into());
    }
    if let Some(ref ym) = root_temporal.dominant_ym_tag {
        root_tags.push(ym.clone());
    }
    let root_node_id = format!("kb-folder-root:{}", short_hash(root_path_key));
    upsert_idempotent_node(
        kb,
        StoredKbNode {
            id: root_node_id.clone(),
            kind: "topic".into(),
            title: root_name.to_owned(),
            summary: format!("监听同步工作区目录（{root_path_key}）"),
            tags: root_tags,
            aliases: vec![root_path_key.to_owned()],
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
    )?;
    nodes_updated += 1;

    let mut group_ts_map: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for f in &supported_changed {
        if let Some(wms) =
            effective_file_work_ms((f.mtime_ms > 0).then_some(f.mtime_ms), &f.rel_path, &f.file_name, ts)
        {
            group_ts_map.entry(f.group_key.clone()).or_default().push(wms);
        }
    }

    let mut ensured_groups: BTreeSet<String> = BTreeSet::new();
    for f in supported_changed {
        let g_stats = group_ts_map
            .get(&f.group_key)
            .map(|v| compute_group_temporal_stats(v, ts))
            .unwrap_or_default();
        let g_work_ms = g_stats.anchor_work_ms.unwrap_or(ts).min(ts);
        let g_created_ms = g_stats.earliest_modified_ms.unwrap_or(g_work_ms).min(g_work_ms);

        let (node_prefix, node_kind, mut base_tags) = if f.category == "project" {
            let mut tags = if g_stats.is_historical {
                vec![
                    "历史阶段项目".to_owned(),
                    "项目".to_owned(),
                    "历史阶段资料".to_owned(),
                ]
            } else {
                vec!["推进项目".to_owned(), "项目".to_owned()]
            };
            tags.push(format!("重要度:{}", importance_label_zh(&f.importance)));
            tags.push("监听目录".to_owned());
            ("kb-folder-proj:", "project", tags)
        } else {
            let mut tags = vec![
                "知识资料".to_owned(),
                "参考规范".to_owned(),
                "监听目录".to_owned(),
            ];
            if g_stats.is_historical {
                tags.push("历史阶段资料".to_owned());
            }
            ("kb-folder-know:", "topic", tags)
        };
        if let Some(ref ym) = g_stats.dominant_ym_tag
            && !base_tags.contains(ym)
        {
            base_tags.push(ym.clone());
        }
        if let Some(ref zh) = g_stats.dominant_zh_tag
            && !base_tags.contains(zh)
        {
            base_tags.push(zh.clone());
        }
        let default_group_node_id = format!("{node_prefix}{}", short_hash(&f.group_key));
        let group_node_id =
            crate::folder_organizer::find_existing_active_kb_node_id(kb, node_kind, &f.project_title)
                .filter(|id| id != &root_node_id)
                .unwrap_or(default_group_node_id);
        if ensured_groups.insert(group_node_id.clone()) {
            let period_note = match &g_stats.dominant_period {
                Some(p) if g_stats.is_historical => format!("；主要工作时间：{p}（历史阶段）"),
                Some(p) => format!("；主要工作时间：{p}"),
                None => String::new(),
            };
            upsert_idempotent_node(
                kb,
                StoredKbNode {
                    id: group_node_id.clone(),
                    kind: node_kind.into(),
                    title: f.project_title.clone(),
                    summary: format!("监听目录「{root_name}」下的增量同步专题{period_note}"),
                    tags: base_tags,
                    aliases: Vec::new(),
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
                    created_ms: g_created_ms,
                    updated_ms: g_work_ms,
                    deleted: false,
                },
            )?;
            upsert_idempotent_edge(kb, &group_node_id, &root_node_id, "part_of", "隶属于", g_work_ms)?;
            nodes_updated += 1;
            edges_updated += 1;
        }

        let doc_node_id = format!(
            "kb-folder-doc:{}",
            short_hash(&format!("{root_path_key}::{}", f.rel_path))
        );
        let doc_work_ms =
            effective_file_work_ms((f.mtime_ms > 0).then_some(f.mtime_ms), &f.rel_path, &f.file_name, ts)
                .unwrap_or(g_work_ms)
                .min(ts);
        let doc_is_historical =
            g_stats.is_historical || ts.saturating_sub(doc_work_ms) > HISTORICAL_AGE_MS;
        let (child_kind, child_rel, child_rel_label) = if f.is_meeting {
            ("event", "meeting_of", "项目会议")
        } else if f.category == "knowledge" {
            ("document", "reference_for", "参考资料")
        } else {
            ("document", "belongs_to", "归属项目")
        };
        let mut doc_tags = vec![
            format!("重要度:{}", importance_label_zh(&f.importance)),
            "监听目录".to_owned(),
        ];
        if doc_is_historical {
            doc_tags.push("历史阶段资料".to_owned());
        }
        let doc_date_note = if let Some((dy, dm, _, ref ddate, _)) = shanghai_ymd_hm(doc_work_ms) {
            let ym = format!("{dy:04}-{dm:02}");
            if !doc_tags.contains(&ym) {
                doc_tags.push(ym);
            }
            if doc_is_historical {
                format!("；修改于 {ddate}，历史阶段")
            } else {
                format!("；修改于 {ddate}")
            }
        } else {
            String::new()
        };
        upsert_idempotent_node(
            kb,
            StoredKbNode {
                id: doc_node_id.clone(),
                kind: child_kind.into(),
                title: f.file_name.clone(),
                summary: format!("路径：{}（{}）{}", f.rel_path, format_size_mb(f.size_bytes), doc_date_note),
                tags: doc_tags,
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
        )?;
        upsert_idempotent_edge(
            kb,
            &doc_node_id,
            &group_node_id,
            child_rel,
            child_rel_label,
            doc_work_ms,
        )?;
        nodes_updated += 1;
        edges_updated += 1;
    }

    Ok((nodes_updated, edges_updated))
}

fn enqueue_new_parseable_docs(
    profile: &Arc<LocalProfile>,
    batch_staging: &BatchStaging,
    imports: &Arc<DesktopImports>,
    candidates: &[&TrackedFileSnapshot],
) -> u32 {
    if candidates.is_empty() || !imports.ready() {
        return 0;
    }
    let mut selected_paths: Vec<PathBuf> = Vec::new();
    let mut queued_bytes = 0u64;
    for f in candidates {
        if !f.is_parseable || f.is_large || !is_native_batch_ext(&f.ext) {
            continue;
        }
        if f.size_bytes == 0 || f.size_bytes > WATCHED_PER_FILE_MAX_BYTES {
            continue;
        }
        if selected_paths.len() >= WATCHED_PARSE_MAX_FILES
            || queued_bytes.saturating_add(f.size_bytes) > WATCHED_PARSE_MAX_BYTES
        {
            break;
        }
        let pb = PathBuf::from(&f.abs_path);
        if pb.is_file() {
            queued_bytes = queued_bytes.saturating_add(f.size_bytes);
            selected_paths.push(pb);
        }
    }
    if selected_paths.is_empty() {
        return 0;
    }
    let Ok(frozen) = FrozenBatch::from_files(&selected_paths) else {
        return 0;
    };
    if frozen.preview.files.is_empty() {
        return 0;
    }
    let Ok(staged) = batch_staging.stage(frozen) else {
        return 0;
    };
    let policy_epoch = profile
        .policy()
        .cache_stamp()
        .map(|s| s.epochs.policy)
        .unwrap_or(1);
    match imports.adopt_batch(batch_staging, staged.id, ImportUse::Background, policy_epoch) {
        Ok(batch) => batch.items.len() as u32,
        Err(_) => {
            let _ = batch_staging.discard(staged.id);
            0
        }
    }
}

/// Ensures `ScannedFileRecord` stays referenced cleanly (no unused import).
fn _assert_scanned_type(_: Option<&ScannedFileRecord>) {}

impl DesktopRoot {
    pub(crate) fn list_watched_folders_impl(&self) -> Result<DesktopView, UiError> {
        let folders = list_watched_folders_from_kb(self.kb_store_ref())?;
        Ok(DesktopView::WatchedFolders { folders })
    }

    pub(crate) fn add_watched_folder_impl(
        &self,
        raw_path: &str,
        auto_parse_new: Option<bool>,
        large_file_threshold_mb: Option<u64>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再添加监听文件夹。",
            ));
        }
        let canonical = validate_local_directory(Path::new(raw_path.trim()))?;
        let display_path = clean_display_path(&canonical);
        let threshold_mb = large_file_threshold_mb
            .unwrap_or(DEFAULT_LARGE_FILE_THRESHOLD_MB)
            .clamp(1, 102_400);
        let auto_parse = auto_parse_new.unwrap_or(false);
        let ts = now_ms();

        let (root_path_key, root_name, snapshot) =
            collect_folder_snapshot(&canonical, threshold_mb)?;
        let kb = self.kb_store_ref();

        // Reuse existing folder ID if the same canonical directory is already registered.
        let existing_id = list_watched_folders_from_kb(kb)?
            .into_iter()
            .find(|f| f.path.eq_ignore_ascii_case(&display_path))
            .map(|f| f.id);
        let folder_id = existing_id.unwrap_or_else(|| format!("wf-{}", RunId::new()));
        let total_tracked = snapshot.len() as u32;

        // Build initial idempotent KG structure (READ-ONLY on user disk).
        let snap_refs: Vec<&TrackedFileSnapshot> = snapshot.iter().collect();
        let _ = sync_incremental_kg(kb, &root_path_key, &root_name, &snap_refs, &[], ts)?;

        kb.commit_kbg("watched_folder_add", &(&folder_id, &display_path), |tx| {
            tx.execute(
                "INSERT INTO kbg_watched_folders(id,path,name,auto_parse_new,large_file_threshold_mb,last_scan_ms,last_added,last_modified,last_removed,total_tracked_files,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,0,0,?7,?6)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name,auto_parse_new=excluded.auto_parse_new,large_file_threshold_mb=excluded.large_file_threshold_mb,last_scan_ms=excluded.last_scan_ms,last_added=excluded.last_added,last_modified=0,last_removed=0,total_tracked_files=excluded.total_tracked_files",
                rusqlite::params![
                    folder_id,
                    display_path,
                    root_name,
                    i32::from(auto_parse),
                    threshold_mb as i64,
                    ts,
                    i64::from(total_tracked),
                ],
            )?;
            tx.execute(
                "DELETE FROM kbg_watched_folder_files WHERE folder_id=?1",
                [&folder_id],
            )?;
            for f in &snapshot {
                tx.execute(
                    "INSERT INTO kbg_watched_folder_files(folder_id,rel_path,size_bytes,mtime_ms,category,project_title,updated_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    rusqlite::params![
                        folder_id,
                        f.rel_path,
                        f.size_bytes as i64,
                        f.mtime_ms,
                        f.category,
                        f.project_title,
                        ts,
                    ],
                )?;
            }
            Ok(serde_json::json!({"folder_id": folder_id, "tracked": total_tracked}))
        })?;

        let folders = list_watched_folders_from_kb(kb)?;
        Ok(DesktopView::WatchedFolders { folders })
    }

    pub(crate) fn remove_watched_folder_impl(&self, raw_id: &str) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再管理监听文件夹。",
            ));
        }
        let id = raw_id.trim();
        if id.is_empty() {
            return Err(error("invalid_request", "请指定要移除的监听文件夹 ID。"));
        }
        let kb = self.kb_store_ref();
        kb.commit_kbg("watched_folder_remove", &id, |tx| {
            tx.execute(
                "DELETE FROM kbg_watched_folder_files WHERE folder_id=?1",
                [id],
            )?;
            tx.execute("DELETE FROM kbg_watched_folders WHERE id=?1", [id])?;
            Ok(serde_json::json!({"removed_id": id}))
        })?;
        let folders = list_watched_folders_from_kb(kb)?;
        Ok(DesktopView::WatchedFolders { folders })
    }

    pub(crate) fn scan_watched_folder_impl(
        &self,
        target_id: Option<&str>,
    ) -> Result<DesktopView, UiError> {
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再扫描监听文件夹。",
            ));
        }
        let kb = self.kb_store_ref();
        let all_folders = list_watched_folders_from_kb(kb)?;
        let targets: Vec<WatchedFolderItem> = match target_id.map(str::trim).filter(|s| !s.is_empty())
        {
            Some(want) => {
                let found: Vec<_> = all_folders.into_iter().filter(|f| f.id == want).collect();
                if found.is_empty() {
                    return Err(error("watched_folder_not_found", "未找到指定的监听文件夹。"));
                }
                found
            }
            None => all_folders,
        };

        let mut results = Vec::with_capacity(targets.len());
        for folder in targets {
            let ts = now_ms();
            let folder_path = Path::new(&folder.path);
            let canonical = validate_local_directory(folder_path)?;
            let (root_path_key, root_name, current_files) =
                collect_folder_snapshot(&canonical, folder.large_file_threshold_mb)?;
            let prev_files = load_tracked_files(kb, &folder.id)?;

            let mut curr_rel_set: BTreeSet<String> = BTreeSet::new();
            let mut added_files: Vec<&TrackedFileSnapshot> = Vec::new();
            let mut modified_files: Vec<&TrackedFileSnapshot> = Vec::new();
            let mut unchanged_count = 0u32;

            for f in &current_files {
                curr_rel_set.insert(f.rel_path.clone());
                match prev_files.get(&f.rel_path) {
                    None => added_files.push(f),
                    Some(prev)
                        if prev.size_bytes != f.size_bytes || prev.mtime_ms != f.mtime_ms =>
                    {
                        modified_files.push(f);
                    }
                    Some(_) => {
                        unchanged_count += 1;
                    }
                }
            }
            let removed_paths: Vec<String> = prev_files
                .keys()
                .filter(|rel| !curr_rel_set.contains(*rel))
                .cloned()
                .collect();

            let mut changed_refs: Vec<&TrackedFileSnapshot> =
                Vec::with_capacity(added_files.len() + modified_files.len());
            changed_refs.extend(added_files.iter().copied());
            changed_refs.extend(modified_files.iter().copied());

            let (kg_nodes_updated, kg_edges_updated) = sync_incremental_kg(
                kb,
                &root_path_key,
                &root_name,
                &changed_refs,
                &removed_paths,
                ts,
            )?;

            let queued_for_parse = if folder.auto_parse_new && !changed_refs.is_empty() {
                enqueue_new_parseable_docs(
                    self.profile(),
                    self.batch_staging_ref(),
                    self.imports_ref(),
                    &changed_refs,
                )
            } else {
                0
            };

            let added_count = added_files.len() as u32;
            let modified_count = modified_files.len() as u32;
            let removed_count = removed_paths.len() as u32;
            let total_tracked = current_files.len() as u32;

            kb.commit_kbg(
                "watched_folder_scan",
                &(&folder.id, added_count, modified_count, removed_count),
                |tx| {
                    for rel in &removed_paths {
                        tx.execute(
                            "DELETE FROM kbg_watched_folder_files WHERE folder_id=?1 AND rel_path=?2",
                            rusqlite::params![folder.id, rel],
                        )?;
                    }
                    for f in &changed_refs {
                        tx.execute(
                            "INSERT INTO kbg_watched_folder_files(folder_id,rel_path,size_bytes,mtime_ms,category,project_title,updated_at)
                             VALUES(?1,?2,?3,?4,?5,?6,?7)
                             ON CONFLICT(folder_id,rel_path) DO UPDATE SET size_bytes=excluded.size_bytes,mtime_ms=excluded.mtime_ms,category=excluded.category,project_title=excluded.project_title,updated_at=excluded.updated_at",
                            rusqlite::params![
                                folder.id,
                                f.rel_path,
                                f.size_bytes as i64,
                                f.mtime_ms,
                                f.category,
                                f.project_title,
                                ts,
                            ],
                        )?;
                    }
                    tx.execute(
                        "UPDATE kbg_watched_folders SET name=?2,last_scan_ms=?3,last_added=?4,last_modified=?5,last_removed=?6,total_tracked_files=?7 WHERE id=?1",
                        rusqlite::params![
                            folder.id,
                            root_name,
                            ts,
                            i64::from(added_count),
                            i64::from(modified_count),
                            i64::from(removed_count),
                            i64::from(total_tracked),
                        ],
                    )?;
                    Ok(serde_json::json!({
                        "folder_id": folder.id,
                        "added": added_count,
                        "modified": modified_count,
                        "removed": removed_count,
                    }))
                },
            )?;

            let summary = if added_count == 0 && modified_count == 0 && removed_count == 0 {
                format!(
                    "目录「{}」无变更（已追踪 {} 份文件）。",
                    root_name, total_tracked
                )
            } else {
                format!(
                    "目录「{}」增量同步完成：新增 {}、修改 {}、移除 {}，更新 {} 个知识节点与 {} 条边{}。",
                    root_name,
                    added_count,
                    modified_count,
                    removed_count,
                    kg_nodes_updated,
                    kg_edges_updated,
                    if queued_for_parse > 0 {
                        format!("，已入队解析 {} 份文档", queued_for_parse)
                    } else {
                        String::new()
                    }
                )
            };

            results.push(WatchedFolderScanSummary {
                folder_id: folder.id,
                name: root_name,
                path: folder.path,
                added: added_count,
                modified: modified_count,
                removed: removed_count,
                unchanged: unchanged_count,
                total_tracked_files: total_tracked,
                kg_nodes_updated,
                kg_edges_updated,
                queued_for_parse,
                scanned_at_ms: ts,
                added_paths: added_files
                    .iter()
                    .take(25)
                    .map(|f| f.rel_path.clone())
                    .collect(),
                modified_paths: modified_files
                    .iter()
                    .take(25)
                    .map(|f| f.rel_path.clone())
                    .collect(),
                removed_paths: removed_paths.iter().take(25).cloned().collect(),
                summary,
            });
        }

        Ok(DesktopView::WatchedFolderScanResult { results })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    #[test]
    fn watched_folders_lifecycle_add_scan_unchanged_added_modified_removed_and_remove() {
        let _ = _assert_scanned_type(None);
        let watch_tmp = tempfile::tempdir().unwrap();
        let watch_root = watch_tmp.path().join("运营专项库");
        std::fs::create_dir_all(watch_root.join("调账专项")).unwrap();
        std::fs::create_dir_all(watch_root.join("__pycache__")).unwrap();
        std::fs::write(watch_root.join("调账专项\\初版方案.md"), "初版调账方案内容").unwrap();
        std::fs::write(watch_root.join("__pycache__\\junk.pyc"), b"\x00\x01").unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        // 1. Add watched folder
        let DesktopView::WatchedFolders { folders } = ask(
            &root,
            DesktopAction::AddWatchedFolder {
                path: watch_root.to_string_lossy().into_owned(),
                auto_parse_new: Some(false),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap()
        else {
            panic!("expected WatchedFolders");
        };
        assert_eq!(folders.len(), 1);
        let fid = folders[0].id.clone();
        assert_eq!(folders[0].total_tracked_files, 1);

        // 2. Scan immediately -> unchanged!
        let DesktopView::WatchedFolderScanResult { results: r1 } = ask(
            &root,
            DesktopAction::ScanWatchedFolder {
                id: Some(fid.clone()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0].added, 0);
        assert_eq!(r1[0].modified, 0);
        assert_eq!(r1[0].removed, 0);
        assert_eq!(r1[0].unchanged, 1);

        // 3. Add a new file + modify existing file
        std::fs::write(watch_root.join("调账专项\\二期评审.md"), "二期评审纪要").unwrap();
        std::fs::write(
            watch_root.join("调账专项\\初版方案.md"),
            "初版调账方案内容——已补充详细口径与数据验证",
        )
        .unwrap();
        let DesktopView::WatchedFolderScanResult { results: r2 } = ask(
            &root,
            DesktopAction::ScanWatchedFolder { id: None },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(r2[0].added, 1);
        assert_eq!(r2[0].modified, 1);
        assert_eq!(r2[0].removed, 0);
        assert_eq!(r2[0].total_tracked_files, 2);
        assert!(r2[0].kg_nodes_updated >= 2);
        assert!(r2[0].kg_edges_updated >= 2);

        let kb = root.kb_store_for_test();
        let nodes = kb.list_nodes(false).unwrap();
        assert!(nodes.iter().any(|n| n.title == "二期评审.md"));
        assert!(!nodes.iter().any(|n| n.title.ends_with(".pyc")));

        // 4. Delete one file on disk -> detected as removed
        std::fs::remove_file(watch_root.join("调账专项\\二期评审.md")).unwrap();
        let DesktopView::WatchedFolderScanResult { results: r3 } = ask(
            &root,
            DesktopAction::ScanWatchedFolder {
                id: Some(fid.clone()),
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(r3[0].removed, 1);
        assert_eq!(r3[0].total_tracked_files, 1);

        // 5. Remove watched folder -> tracking cleared, user file untouched!
        let DesktopView::WatchedFolders { folders: after } =
            ask(&root, DesktopAction::RemoveWatchedFolder { id: fid }).unwrap()
        else {
            panic!();
        };
        assert!(after.is_empty());
        assert!(
            watch_root.join("调账专项\\初版方案.md").is_file(),
            "removing a watched folder MUST NEVER delete user files"
        );
    }
}
