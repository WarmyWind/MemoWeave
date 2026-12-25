//! Pure read-only directory walker, directory-topology clustering, and HITL clarification questions.
use super::{rules::*, temporal::*, *};
use crate::{
    kb_store::now_ms,
    native_batch::{
        clean_display_path, strip_verbatim_prefix, validate_local_directory_verbatim,
    },
};
use memoweave_desktop::{
    FolderClusterGroup, FolderImportOption, FolderImportPlan, FolderLargeFileItem,
    ImportClarificationQuestion, UiError,
};
use memoweave_domain::RunId;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Instant,
};

struct WalkItem {
    abs_path: PathBuf,
    rel_components: Vec<String>,
    file_name: String,
    ext: String,
    size_bytes: u64,
    modified_ms: Option<i64>,
    in_noise_dir: bool,
}

struct WalkState {
    total_dirs: u32,
    skipped_noise_dirs: u32,
    skipped_noise_dir_paths: Vec<String>,
    skipped_unreadable: u32,
    truncated: bool,
    max_files: usize,
    items: Vec<WalkItem>,
}

fn walk_readonly(
    root: &Path,
    dir: &Path,
    rel_prefix: &[String],
    depth: usize,
    scan_now_ms: i64,
    state: &mut WalkState,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    if state.items.len() >= state.max_files {
        state.truncated = true;
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => {
            state.skipped_unreadable = state.skipped_unreadable.saturating_add(1);
            return;
        }
    };
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries {
        match entry {
            Ok(x) => children.push(x.path()),
            Err(_) => {
                state.skipped_unreadable = state.skipped_unreadable.saturating_add(1);
            }
        }
    }
    children.sort();
    for child in children {
        if state.items.len() >= state.max_files {
            state.truncated = true;
            break;
        }
        let meta = match std::fs::symlink_metadata(&child) {
            Ok(meta) => meta,
            Err(_) => {
                state.skipped_unreadable = state.skipped_unreadable.saturating_add(1);
                continue;
            }
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        if meta.is_dir() {
            state.total_dirs = state.total_dirs.saturating_add(1);
            let mut next_rel = rel_prefix.to_vec();
            next_rel.push(name.clone());
            // Never recurse into known engineering dependency / cache / VCS noise directories
            // (.venv, node_modules, .git, target, site-packages, __pycache__, .cache, etc.).
            if is_noise_dir_name(&name) {
                state.skipped_noise_dirs = state.skipped_noise_dirs.saturating_add(1);
                if state.skipped_noise_dir_paths.len() < MAX_SKIPPED_NOISE_DIR_SAMPLES {
                    state.skipped_noise_dir_paths.push(next_rel.join("\\"));
                }
                continue;
            }
            walk_readonly(root, &child, &next_rel, depth + 1, scan_now_ms, state);
        } else if meta.is_file() {
            let ext = child
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let modified_ms = meta
                .modified()
                .ok()
                .map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp_millis())
                .and_then(|ms| sanitize_file_mtime_ms(ms, scan_now_ms));
            let mut rel = rel_prefix.to_vec();
            rel.push(name.clone());
            state.items.push(WalkItem {
                abs_path: child,
                rel_components: rel,
                file_name: name,
                ext,
                size_bytes: meta.len(),
                modified_ms,
                in_noise_dir: false,
            });
        }
    }
}

/// Pure READ-ONLY recursive triage engine (`< 3s` on 5,000+ files / 9+ GB).
/// Never reads file bytes and never writes/modifies anything inside `folder_path`.
pub(crate) fn analyze_folder_readonly(
    folder_path: &Path,
    large_file_threshold_mb: Option<u64>,
) -> Result<StoredFolderPlan, UiError> {
    analyze_folder_readonly_with_cap(folder_path, large_file_threshold_mb, MAX_SCAN_FILES)
}

pub(super) fn analyze_folder_readonly_with_cap(
    folder_path: &Path,
    large_file_threshold_mb: Option<u64>,
    max_files: usize,
) -> Result<StoredFolderPlan, UiError> {
    let started = Instant::now();
    let scan_now_ms = now_ms();
    // Preserve `\\?\` verbatim path during Win32 traversal so nested >260-char paths work cleanly,
    // while stripping `\\?\` when formatting user-facing display strings and stored metadata.
    let verbatim_root = validate_local_directory_verbatim(folder_path)?;
    let display_root = strip_verbatim_prefix(&verbatim_root);
    let root_path_display = clean_display_path(&verbatim_root);
    let root_name = display_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| root_path_display.clone());
    let threshold_mb = large_file_threshold_mb
        .unwrap_or(DEFAULT_LARGE_FILE_THRESHOLD_MB)
        .clamp(1, 102_400);
    let threshold_bytes = threshold_mb * 1024 * 1024;

    let mut walk = WalkState {
        total_dirs: 0,
        skipped_noise_dirs: 0,
        skipped_noise_dir_paths: Vec::new(),
        skipped_unreadable: 0,
        truncated: false,
        max_files: max_files.max(1),
        items: Vec::new(),
    };
    walk_readonly(
        &verbatim_root,
        &verbatim_root,
        &[],
        0,
        scan_now_ms,
        &mut walk,
    );
    let total_dirs = walk.total_dirs;
    let skipped_noise_dirs = walk.skipped_noise_dirs;
    let skipped_noise_dir_paths = walk.skipped_noise_dir_paths;
    let skipped_unreadable = walk.skipped_unreadable;
    let scan_truncated = walk.truncated;
    let raw_items = walk.items;
    if skipped_unreadable > 0 || scan_truncated {
        eprintln!(
            "folder_organizer: scan '{}' finished (files={}, skipped_noise_dirs={}, skipped_unreadable={}, truncated={})",
            root_path_display,
            raw_items.len(),
            skipped_noise_dirs,
            skipped_unreadable,
            scan_truncated
        );
    }

    // Phase 1: Bottom-up detection of code/workflow-script subtrees.
    // First detect depth-2 subtrees (e.g. `业务运营数据经营分析\月度经营PPT工作流`),
    // then evaluate depth-1 directories EXCLUDING already-quarantined depth-2 subtrees
    // so a Python workflow subfolder never poisons its parent business project!
    let mut d2_counts: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new(); // (total, code_like, pure_docs)
    for item in &raw_items {
        let dir_depth = item.rel_components.len().saturating_sub(1);
        if dir_depth < 2 || is_transient_temp_file_name(&item.file_name, &item.ext) {
            continue;
        }
        let is_code_like = item.in_noise_dir
            || CODE_OR_DUMP_EXTS.contains(&item.ext.as_str())
            || is_noise_file_name(&item.file_name, &item.ext);
        let is_doc = !item.in_noise_dir
            && !is_noise_file_name(&item.file_name, &item.ext)
            && matches!(
                item.ext.as_str(),
                "md" | "markdown" | "txt" | "docx" | "doc" | "pptx" | "ppt" | "pdf" | "xlsx" | "xls"
            );
        let prefix = item.rel_components[..2].join("\\");
        let entry = d2_counts.entry(prefix).or_insert((0, 0, 0));
        entry.0 += 1;
        if is_code_like {
            entry.1 += 1;
        }
        if is_doc {
            entry.2 += 1;
        }
    }
    let mut noise_subtrees: BTreeSet<String> = d2_counts
        .into_iter()
        .filter(|(_, (total, code, docs))| {
            *total >= 10
                && ((*code as u64 * 100) > (*total as u64 * 80)
                    || ((*code as u64 * 100) > (*total as u64 * 60) && *docs < 10))
        })
        .map(|(prefix, _)| prefix)
        .collect();

    let mut d1_counts: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
    for item in &raw_items {
        let dir_depth = item.rel_components.len().saturating_sub(1);
        if dir_depth < 1 || is_transient_temp_file_name(&item.file_name, &item.ext) {
            continue;
        }
        if dir_depth >= 2 && noise_subtrees.contains(&item.rel_components[..2].join("\\")) {
            continue;
        }
        let is_code_like = item.in_noise_dir
            || CODE_OR_DUMP_EXTS.contains(&item.ext.as_str())
            || is_noise_file_name(&item.file_name, &item.ext);
        let is_doc = !item.in_noise_dir
            && !is_noise_file_name(&item.file_name, &item.ext)
            && matches!(
                item.ext.as_str(),
                "md" | "markdown" | "txt" | "docx" | "doc" | "pptx" | "ppt" | "pdf" | "xlsx" | "xls"
            );
        let prefix = item.rel_components[0].clone();
        let entry = d1_counts.entry(prefix).or_insert((0, 0, 0));
        entry.0 += 1;
        if is_code_like {
            entry.1 += 1;
        }
        if is_doc {
            entry.2 += 1;
        }
    }
    for (prefix, (total, code, docs)) in d1_counts {
        if total >= 10
            && ((code as u64 * 100) > (total as u64 * 80)
                || ((code as u64 * 100) > (total as u64 * 60) && docs < 10))
        {
            noise_subtrees.insert(prefix);
        }
    }

    // Collect depth-1 non-container normalized keys so nested duplicate subdirs
    // (like `业务运营数据经营分析\公客新装小于1折分析`) peel out and merge cleanly!
    let mut depth1_keys: BTreeSet<String> = BTreeSet::new();
    for item in &raw_items {
        if item.rel_components.len() >= 2 {
            let d1 = &item.rel_components[0];
            if !is_noise_dir_name(d1) && !is_container_dir(d1) && !noise_subtrees.contains(d1) {
                let k = normalize_topic_key(d1);
                if k.chars().count() >= 2 {
                    depth1_keys.insert(k);
                }
            }
        }
    }

    // Phase 2: Classify each file and assign its raw topic path + canonical cluster key.
    struct GroupAccum {
        canonical_key: String,
        raw_paths: BTreeSet<String>,
        raw_labels: Vec<(String, bool)>, // (label, from_container)
        sub_topics: BTreeSet<String>,
        file_indices: Vec<usize>,
        parseable_count: u32,
        total_bytes: u64,
        large_file_count: u32,
        high_files: u32,
        low_files: u32,
        is_noise_group: bool,
        forced_category: Option<&'static str>,
    }

    let mut total_bytes = 0u64;
    let mut noise_files = 0u32;
    let mut noise_bytes = 0u64;
    let mut parseable_files = 0u32;
    let mut large_files: Vec<FolderLargeFileItem> = Vec::new();
    let mut scanned_files: Vec<ScannedFileRecord> = Vec::with_capacity(raw_items.len());
    let mut groups_map: BTreeMap<String, GroupAccum> = BTreeMap::new();

    for item in raw_items {
        total_bytes = total_bytes.saturating_add(item.size_bytes);
        let rel_path = item.rel_components.join("\\");
        let dir_depth = item.rel_components.len().saturating_sub(1);
        let d1_prefix = (dir_depth >= 1).then(|| item.rel_components[0].clone());
        let d2_prefix = (dir_depth >= 2).then(|| item.rel_components[..2].join("\\"));

        let in_code_subtree = d1_prefix
            .as_ref()
            .is_some_and(|p| noise_subtrees.contains(p))
            || d2_prefix
                .as_ref()
                .is_some_and(|p| noise_subtrees.contains(p));
        let is_data_dump = DATA_DUMP_EXTS.contains(&item.ext.as_str());
        let is_noise = item.in_noise_dir
            || in_code_subtree
            || is_noise_file_name(&item.file_name, &item.ext);
        let is_large = item.size_bytes >= threshold_bytes;
        let is_parseable = !is_noise
            && (is_parseable_ext(&item.ext)
                || (item.ext == "json" && item.size_bytes <= 10 * 1024 * 1024));

        if is_noise {
            noise_files += 1;
            noise_bytes = noise_bytes.saturating_add(item.size_bytes);
        }
        if is_parseable {
            parseable_files += 1;
        }

        // Determine raw topic path, display label, and canonical merge key.
        let (raw_topic_path, raw_topic_label, canonical_key, from_container, forced_category) =
            if is_noise {
                let path = d2_prefix
                    .filter(|p| noise_subtrees.contains(p))
                    .or_else(|| d1_prefix.clone())
                    .unwrap_or_else(|| "根目录缓存".into());
                let key = format!("__noise__:{path}");
                (path.clone(), path, key, false, Some("noise"))
            } else if dir_depth == 0 {
                // Loose root-level file!
                let low = item.file_name.to_lowercase();
                if contains_any(&low, UNRELATED_KEYWORDS) {
                    (
                        "根目录杂项".into(),
                        "根目录 · 辅助与杂项".into(),
                        "__root_unrelated__".into(),
                        false,
                        Some("unrelated"),
                    )
                } else if contains_any(&low, KNOWLEDGE_KEYWORDS) {
                    (
                        "根目录知识资料".into(),
                        "根目录 · 知识参考与模板".into(),
                        "__root_knowledge__".into(),
                        false,
                        Some("knowledge"),
                    )
                } else {
                    (
                        "根目录综合文档".into(),
                        "根目录 · 综合文档".into(),
                        "__root_ambiguous__".into(),
                        false,
                        Some("ambiguous"),
                    )
                }
            } else {
                let d1 = &item.rel_components[0];
                if dir_depth >= 2 && is_container_dir(d1) {
                    let d2 = &item.rel_components[1];
                    let raw_p = format!("{d1}\\{d2}");
                    let key = normalize_topic_key(d2);
                    let key = if key.is_empty() { d2.to_lowercase() } else { key };
                    (raw_p, d2.clone(), key, true, None)
                } else if dir_depth >= 2 {
                    let d2 = &item.rel_components[1];
                    let d1_lc = d1.to_lowercase();
                    let d1_is_knowledge = contains_any(&d1_lc, KNOWLEDGE_KEYWORDS);
                    let d1_key = normalize_topic_key(d1);
                    let d2_key = normalize_topic_key(d2);
                    if !d1_is_knowledge
                        && d2_key.chars().count() >= 2
                        && d2_key != d1_key
                        && depth1_keys.contains(&d2_key)
                    {
                        let raw_p = format!("{d1}\\{d2}");
                        (raw_p, d2.clone(), d2_key, true, None)
                    } else {
                        let key = if d1_key.is_empty() {
                            d1.to_lowercase()
                        } else {
                            d1_key
                        };
                        (d1.clone(), d1.clone(), key, false, None)
                    }
                } else {
                    let key = normalize_topic_key(d1);
                    let key = if key.is_empty() { d1.to_lowercase() } else { key };
                    (d1.clone(), d1.clone(), key, false, None)
                }
            };

        let group_id = format!("grp-{}", short_hash(&canonical_key));
        let importance = classify_file_importance(
            &item.file_name,
            &rel_path,
            &item.ext,
            is_large,
            is_noise,
        );
        let rel_lc = rel_path.to_lowercase();
        let is_meeting = rel_lc.contains("会议")
            || rel_lc.contains("例会")
            || rel_lc.contains("纪要")
            || rel_lc.contains("讨论会")
            || rel_lc.contains("通气会");

        if is_large {
            large_files.push(FolderLargeFileItem {
                rel_path: rel_path.clone(),
                file_name: item.file_name.clone(),
                size_bytes: item.size_bytes,
                ext: item.ext.clone(),
                parent_group: raw_topic_label.clone(),
                is_data_dump,
            });
        }

        let file_idx = scanned_files.len();
        scanned_files.push(ScannedFileRecord {
            abs_path: clean_display_path(&item.abs_path),
            rel_path,
            file_name: item.file_name,
            ext: item.ext,
            size_bytes: item.size_bytes,
            modified_ms: item.modified_ms,
            raw_topic_path: raw_topic_path.clone(),
            raw_topic_label: raw_topic_label.clone(),
            group_id: group_id.clone(),
            importance: importance.into(),
            is_noise,
            is_parseable,
            is_large,
            is_data_dump,
            is_meeting,
        });

        let acc = groups_map
            .entry(canonical_key.clone())
            .or_insert_with(|| GroupAccum {
                canonical_key: canonical_key.clone(),
                raw_paths: BTreeSet::new(),
                raw_labels: Vec::new(),
                sub_topics: BTreeSet::new(),
                file_indices: Vec::new(),
                parseable_count: 0,
                total_bytes: 0,
                large_file_count: 0,
                high_files: 0,
                low_files: 0,
                is_noise_group: is_noise,
                forced_category,
            });
        acc.raw_paths.insert(raw_topic_path);
        if !acc.raw_labels.iter().any(|(l, _)| l == &raw_topic_label) {
            acc.raw_labels.push((raw_topic_label, from_container));
        }
        if dir_depth >= 2 && !is_noise {
            let sub = &item.rel_components[1];
            if !is_noise_dir_name(sub) && acc.sub_topics.len() < 12 {
                acc.sub_topics.insert(sub.clone());
            }
        }
        acc.file_indices.push(file_idx);
        if is_parseable {
            acc.parseable_count += 1;
        }
        acc.total_bytes = acc.total_bytes.saturating_add(item.size_bytes);
        if is_large {
            acc.large_file_count += 1;
        }
        match importance {
            "high" => acc.high_files += 1,
            "low" => acc.low_files += 1,
            _ => {}
        }
    }

    large_files.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

    // Phase 3: Materialize FolderClusterGroup records with PARA classification & importance.
    let mut groups: Vec<FolderClusterGroup> = Vec::with_capacity(groups_map.len());
    let mut merged_group_count = 0u32;
    let mut all_non_noise_ts: Vec<i64> = Vec::new();

    for acc in groups_map.into_values() {
        let group_id = format!("grp-{}", short_hash(&acc.canonical_key));
        let canonical_name = pick_canonical_group_name(&acc.raw_labels);
        let merged_from: Vec<String> = if acc.raw_paths.len() > 1 {
            acc.raw_paths.into_iter().collect()
        } else {
            Vec::new()
        };
        if !merged_from.is_empty() && !acc.is_noise_group {
            merged_group_count += 1;
        }

        let name_lc = canonical_name.to_lowercase();
        let file_count = acc.file_indices.len() as u32;
        let (category, rationale) = if let Some(forced) = acc.forced_category {
            let reason = match forced {
                "noise" => "识别为工程代码/脚本/缓存或原始数据转储目录，自动隔离避免污染知识图谱".into(),
                "unrelated" => "识别为通讯录/示例/团建等非核心杂项资料".into(),
                "knowledge" => "根目录通用规范、手册或模板资料，归类为知识资料".into(),
                "ambiguous" => "根目录独立综合文档，建议确认归入知识库或挂入综合项目".into(),
                _ => "目录归类".into(),
            };
            (forced, reason)
        } else if contains_any(&name_lc, UNRELATED_KEYWORDS) {
            (
                "unrelated",
                "目录名称属于团建/素材/通讯录/临时杂项，默认排除出推进项目".into(),
            )
        } else if contains_any(&name_lc, KNOWLEDGE_KEYWORDS) {
            (
                "knowledge",
                "识别为通知、手册、知识库、培训或经验分享类参考资料".into(),
            )
        } else if file_count <= 3
            && merged_from.is_empty()
            && !contains_any(&name_lc, PROJECT_KEYWORDS)
        {
            (
                "ambiguous",
                "文件较少且目录命名未体现明确专项属性，交由用户确认归属".into(),
            )
        } else {
            let reason = if !merged_from.is_empty() {
                format!(
                    "识别为推进中专项/项目，并自动合并 {} 处跨目录同名或关联子目录",
                    merged_from.len()
                )
            } else {
                "识别为独立工作专项或业务推进主题".into()
            };
            ("project", reason)
        };

        let importance = if category == "noise" || category == "unrelated" {
            "low"
        } else if acc.high_files >= 2
            || contains_any(&name_lc, HIGH_IMPORTANCE_KEYWORDS)
            || (category == "project" && (acc.parseable_count >= 15 || !merged_from.is_empty()))
        {
            "high"
        } else if acc.parseable_count == 0
            || (acc.low_files * 100 >= file_count.max(1) * 75 && acc.high_files == 0)
        {
            "low"
        } else {
            "medium"
        };

        // Compute temporal footprint of this cluster from parseable files (fallback to all files).
        let mut group_work_ts: Vec<i64> = if acc.is_noise_group {
            Vec::new()
        } else {
            acc.file_indices
                .iter()
                .map(|&i| &scanned_files[i])
                .filter(|f| f.is_parseable)
                .filter_map(|f| {
                    effective_file_work_ms(f.modified_ms, &f.rel_path, &f.file_name, scan_now_ms)
                })
                .collect()
        };
        if !acc.is_noise_group {
            all_non_noise_ts.extend_from_slice(&group_work_ts);
            if group_work_ts.is_empty() {
                group_work_ts = acc
                    .file_indices
                    .iter()
                    .map(|&i| &scanned_files[i])
                    .filter_map(|f| {
                        effective_file_work_ms(
                            f.modified_ms,
                            &f.rel_path,
                            &f.file_name,
                            scan_now_ms,
                        )
                    })
                    .collect();
            }
        }
        let temporal = compute_group_temporal_stats(&group_work_ts, scan_now_ms);
        let rationale = if temporal.is_historical
            && let Some(ref period) = temporal.dominant_period
        {
            format!("{rationale}（主要工作时段：{period}，历史阶段资料）")
        } else {
            rationale
        };

        // Pick top sample files (prioritizing high -> medium -> low, readable names).
        let mut sorted_idx = acc.file_indices.clone();
        sorted_idx.sort_by(|&a, &b| {
            let fa = &scanned_files[a];
            let fb = &scanned_files[b];
            importance_rank(&fa.importance)
                .cmp(&importance_rank(&fb.importance))
                .then_with(|| fb.is_parseable.cmp(&fa.is_parseable))
                .then_with(|| fa.is_large.cmp(&fb.is_large))
                .then_with(|| fa.rel_path.cmp(&fb.rel_path))
        });
        let sample_files: Vec<String> = sorted_idx
            .iter()
            .take(5)
            .map(|&i| scanned_files[i].file_name.clone())
            .collect();

        let default_include = matches!(category, "project" | "knowledge" | "ambiguous");
        groups.push(FolderClusterGroup {
            id: group_id,
            canonical_name,
            category: category.into(),
            importance: importance.into(),
            file_count,
            parseable_count: acc.parseable_count,
            total_bytes: acc.total_bytes,
            large_file_count: acc.large_file_count,
            merged_from,
            sub_topics: acc.sub_topics.into_iter().take(10).collect(),
            sample_files,
            rationale,
            default_include,
            earliest_modified_ms: temporal.earliest_modified_ms,
            latest_modified_ms: temporal.latest_modified_ms,
            dominant_period: temporal.dominant_period,
            is_historical: temporal.is_historical,
        });
    }

    if skipped_noise_dirs > 0 {
        groups.push(FolderClusterGroup {
            id: format!("grp-{}", short_hash("__skipped_noise_dirs__")),
            canonical_name: format!("已跳过依赖与缓存目录（{} 处）", skipped_noise_dirs),
            category: "noise".into(),
            importance: "low".into(),
            file_count: skipped_noise_dirs,
            parseable_count: 0,
            total_bytes: 0,
            large_file_count: 0,
            merged_from: Vec::new(),
            sub_topics: Vec::new(),
            sample_files: skipped_noise_dir_paths.iter().take(5).cloned().collect(),
            rationale: "识别为 .venv / node_modules / .git / __pycache__ / target 等工程依赖与缓存目录，已直接跳过未递归扫描".into(),
            default_include: false,
            earliest_modified_ms: None,
            latest_modified_ms: None,
            dominant_period: None,
            is_historical: false,
        });
    }

    // Sort groups cleanly: project (high -> medium -> low) -> knowledge -> ambiguous -> unrelated -> noise.
    let cat_rank = |c: &str| match c {
        "project" => 0u8,
        "knowledge" => 1,
        "ambiguous" => 2,
        "unrelated" => 3,
        _ => 4,
    };
    groups.sort_by(|a, b| {
        cat_rank(&a.category)
            .cmp(&cat_rank(&b.category))
            .then_with(|| importance_rank(&a.importance).cmp(&importance_rank(&b.importance)))
            .then_with(|| b.parseable_count.cmp(&a.parseable_count))
            .then_with(|| a.canonical_name.cmp(&b.canonical_name))
    });

    // Phase 4: Build mandatory >= 2-option interactive clarification questions!
    let questions = build_clarification_questions(
        &groups,
        &large_files,
        threshold_mb,
        noise_files,
        noise_bytes,
        skipped_noise_dirs,
        &skipped_noise_dir_paths,
        parseable_files,
        merged_group_count,
    );

    let project_cnt = groups.iter().filter(|g| g.category == "project").count();
    let knowledge_cnt = groups.iter().filter(|g| g.category == "knowledge").count();
    let historical_group_cnt = groups
        .iter()
        .filter(|g| g.category != "noise" && g.is_historical)
        .count();
    let overall_temporal = compute_group_temporal_stats(&all_non_noise_ts, scan_now_ms);
    let period_suffix = match (&overall_temporal.dominant_period, historical_group_cnt) {
        (Some(period), h) if h > 0 => {
            format!("主要工作时段：{period}（含 {h} 个历史阶段分组，已自动建立时间关联）。")
        }
        (Some(period), _) => format!("主要工作时段：{period}。"),
        (None, h) if h > 0 => {
            format!("识别到 {h} 个历史阶段分组，将按文件实际修改时间建立时间关联。")
        }
        _ => String::new(),
    };
    let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let noise_dir_note = if skipped_noise_dirs > 0 {
        format!("、直接跳过 {} 个工程依赖/缓存目录", skipped_noise_dirs)
    } else {
        String::new()
    };
    let mut extra_notes = String::new();
    if skipped_unreadable > 0 {
        extra_notes.push_str(&format!("另有 {} 处不可读条目已跳过。", skipped_unreadable));
    }
    if scan_truncated {
        extra_notes.push_str(&format!(
            "文件总数已达到单次扫描上限（{} 份），其余条目已自动截断以保障响应速度。",
            max_files
        ));
    }
    let reported_noise_files = noise_files.saturating_add(skipped_noise_dirs);

    let summary = format!(
        "目录「{}」体检完成（耗时 {} ms）：共扫描 {} 个目录、{} 个文件（{}），识别出 {} 个推进项目、{} 个知识资料集（跨目录归并 {} 组），自动隔离 {} 个程序/缓存/数据文件{}，发现 {} 个超 {} MB 大文件。{}{}",
        root_name,
        elapsed_ms,
        total_dirs,
        scanned_files.len(),
        format_size_mb(total_bytes),
        project_cnt,
        knowledge_cnt,
        merged_group_count,
        noise_files,
        noise_dir_note,
        large_files.len(),
        threshold_mb,
        period_suffix,
        extra_notes,
    );

    let plan = FolderImportPlan {
        plan_id: format!("fplan-{}", RunId::new()),
        root_path: root_path_display,
        root_name,
        large_file_threshold_mb: threshold_mb,
        scan_elapsed_ms: elapsed_ms,
        total_dirs,
        total_files: scanned_files.len() as u32,
        total_bytes,
        parseable_files,
        noise_files: reported_noise_files,
        noise_bytes,
        large_files,
        groups,
        merged_group_count,
        questions,
        summary,
    };

    Ok(StoredFolderPlan {
        plan,
        files: scanned_files,
        scan_truncated,
        skipped_noise_dirs,
        skipped_unreadable,
    })
}

fn pick_canonical_group_name(raw_labels: &[(String, bool)]) -> String {
    if raw_labels.is_empty() {
        return "未命名主题".into();
    }
    // Prefer non-container labels without leading date digits, then cleanest readable name.
    let mut ranked: Vec<(&str, u8, usize)> = raw_labels
        .iter()
        .map(|(label, from_container)| {
            let starts_digit = label.chars().next().is_some_and(|c| c.is_ascii_digit());
            let score = u8::from(*from_container) * 2 + u8::from(starts_digit);
            (label.as_str(), score, label.chars().count())
        })
        .collect();
    ranked.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| b.2.cmp(&a.2)));
    let best = ranked[0].0;
    let stripped = strip_leading_dates_and_prefixes(best);
    if stripped.chars().count() >= 2 && best.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        stripped
    } else {
        best.to_owned()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_clarification_questions(
    groups: &[FolderClusterGroup],
    large_files: &[FolderLargeFileItem],
    threshold_mb: u64,
    noise_files: u32,
    noise_bytes: u64,
    skipped_noise_dirs: u32,
    skipped_noise_dir_paths: &[String],
    parseable_files: u32,
    merged_group_count: u32,
) -> Vec<ImportClarificationQuestion> {
    let mut questions = Vec::new();

    if !large_files.is_empty() {
        let examples: Vec<String> = large_files
            .iter()
            .take(5)
            .map(|f| format!("{}（{}）", f.rel_path, format_size_mb(f.size_bytes)))
            .collect();
        questions.push(ImportClarificationQuestion {
            id: "q_large_files".into(),
            kind: "large_files".into(),
            title: format!("发现 {} 个超过 {} MB 的超大文件，如何处理？", large_files.len(), threshold_mb),
            detail: "超大明细表、数据库或录音文件全文解析耗时且易占用空间，建议跳过或仅建立元数据索引卡片。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "skip_large".into(),
                    label: "跳过全部超大文件".into(),
                    description: "不导入也不建索引，保持主库轻量极速".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "index_only_large".into(),
                    label: "仅建元数据索引卡，不全文解析".into(),
                    description: "在所属项目图谱下保留文件索引卡与路径，随时可查".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "force_parse_large".into(),
                    label: "强制尝试导入解析".into(),
                    description: "将支持格式的大文件纳入后台解析队列（耗时较长）".into(),
                    recommended: false,
                },
            ],
        });
    }

    let unrelated_groups: Vec<&FolderClusterGroup> =
        groups.iter().filter(|g| g.category == "unrelated").collect();
    if noise_files > 0 || skipped_noise_dirs > 0 || !unrelated_groups.is_empty() {
        let mut examples: Vec<String> = unrelated_groups
            .iter()
            .take(3)
            .map(|g| format!("杂项目录：{}（{} 个文件）", g.canonical_name, g.file_count))
            .collect();
        if skipped_noise_dirs > 0 {
            let sample = skipped_noise_dir_paths
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("、");
            examples.insert(
                0,
                format!("已直接跳过依赖/缓存目录：{} 处（{}）", skipped_noise_dirs, sample),
            );
        }
        if noise_files > 0 {
            examples.insert(
                0,
                format!(
                    "程序脚本/缓存/数据转储：{} 个文件（{}）",
                    noise_files,
                    format_size_mb(noise_bytes)
                ),
            );
        }
        questions.push(ImportClarificationQuestion {
            id: "q_noise_unrelated".into(),
            kind: "noise_unrelated".into(),
            title: "检测到程序缓存与非项目杂项资料，如何筛选？".into(),
            detail: "自动隔离 .py/.pyc/.duckdb/.parquet/.zip 等工程文件以及团建、通讯录、示例等杂项，防止污染工作知识图谱。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "exclude_all_noise".into(),
                    label: "自动排除程序缓存与无关杂项".into(),
                    description: "仅保留有价值的业务项目与知识资料（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "keep_unrelated_as_archive".into(),
                    label: "仅排除程序缓存，将团建/杂项单独存档".into(),
                    description: "工程缓存仍排除，杂项挂入独立存档分组不干扰主项目".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "import_all".into(),
                    label: "全部保留导入".into(),
                    description: "将杂项与可解析文件全部纳入图谱与队列".into(),
                    recommended: false,
                },
            ],
        });
    }

    if merged_group_count > 0 {
        let examples: Vec<String> = groups
            .iter()
            .filter(|g| !g.merged_from.is_empty() && g.category != "noise")
            .take(5)
            .map(|g| format!("「{}」← 合并 {}", g.canonical_name, g.merged_from.join(" + ")))
            .collect();
        questions.push(ImportClarificationQuestion {
            id: "q_merge_duplicates".into(),
            kind: "merge_duplicates".into(),
            title: format!("发现 {} 组跨目录重复或关联专项，是否合并建模？", merged_group_count),
            detail: "将散落在根目录、会议/、分享/ 或嵌套子目录下的同一专项合并为统一项目主节点，子会议作为子节点挂载。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "merge_related".into(),
                    label: "自动合并重复/关联目录并挂载子会议".into(),
                    description: "消除重复项目节点，形成清晰的父子层级图谱（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "keep_separate".into(),
                    label: "按原目录各自独立建项".into(),
                    description: "严格保留原有目录结构，不做跨目录归并".into(),
                    recommended: false,
                },
            ],
        });
    }

    let ambiguous_groups: Vec<&FolderClusterGroup> =
        groups.iter().filter(|g| g.category == "ambiguous").collect();
    if !ambiguous_groups.is_empty() {
        let examples: Vec<String> = ambiguous_groups
            .iter()
            .take(5)
            .map(|g| {
                let sample = g.sample_files.iter().take(2).cloned().collect::<Vec<_>>().join("、");
                format!("{}（{} 个文件：{}）", g.canonical_name, g.file_count, sample)
            })
            .collect();
        questions.push(ImportClarificationQuestion {
            id: "q_ambiguous_items".into(),
            kind: "ambiguous_items".into(),
            title: format!("有 {} 处根目录综合文档或归属模糊项，如何归类？", ambiguous_groups.len()),
            detail: "这些文档或小型目录暂未明确归属某一业务专项，请选择统一归类方式。".into(),
            examples,
            options: vec![
                FolderImportOption {
                    id: "route_to_knowledge".into(),
                    label: "归入公共知识资料库".into(),
                    description: "作为团队参考资料挂在知识资料库节点下（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "create_umbrella_project".into(),
                    label: "新建「综合管理/根文档」项目统一挂载".into(),
                    description: "创建一个综合项目主节点集中管理这些综合材料".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "skip_ambiguous".into(),
                    label: "暂不导入模糊项".into(),
                    description: "本次先跳过，后续可随时按需单独导入".into(),
                    recommended: false,
                },
            ],
        });
    }

    if parseable_files > 80 || questions.is_empty() {
        questions.push(ImportClarificationQuestion {
            id: "q_parse_scope".into(),
            kind: "parse_scope".into(),
            title: format!("共识别出 {} 份可解析业务文档，选择本次导入深度：", parseable_files),
            detail: "先按重要度优先解析核心方案、报告与纪要，可第一时间启用高质量问答与分层知识图谱。".into(),
            examples: vec![
                "高重要度：年度总结、分析报告、核心方案、管理办法、穿测/压降主文档".into(),
                "中重要度：会议纪要、汇报 PPT、工单与检查材料".into(),
            ],
            options: vec![
                FolderImportOption {
                    id: "priority_high_medium".into(),
                    label: "优先全文解析高/中重要度核心文档，其余建索引卡".into(),
                    description: "速度与完整度最佳平衡，高价值文档优先入库（推荐）".into(),
                    recommended: true,
                },
                FolderImportOption {
                    id: "parse_all_docs".into(),
                    label: "后台全量解析全部支持文档".into(),
                    description: "按高→中→低顺序排队解析全部入选文档".into(),
                    recommended: false,
                },
                FolderImportOption {
                    id: "structure_index_only".into(),
                    label: "先仅建立分层项目图谱与文件索引，按需再解析".into(),
                    description: "秒级完成项目分层图谱搭建，零后台解析开销".into(),
                    recommended: false,
                },
            ],
        });
    }

    questions
}

