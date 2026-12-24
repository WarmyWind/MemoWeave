//! Enhanced Project / Subgraph Knowledge Export (`markdown | json | obsidian_vault`).
//! Supports fuzzy matching against KG nodes, ambiguity disambiguation, 1..=2 hop subgraph
//! traversal, linked timeline collection, and safe default output under `<profile_root>/exports/`.
use crate::{
    desktop_root::DesktopRoot,
    kb_index::extract_terms,
    kb_store::now_ms,
};
use memoweave_desktop::{
    KbArchiveMode, KbGraphEdge, KbGraphNode, KbGraphQuery, KbTimelineEntry, KbTimelineQuery,
    UiError, error,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScopedExportRequest {
    #[serde(default)]
    pub query_or_project: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub hops: Option<u8>,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub archive_mode: Option<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportMatchCandidate {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopedExportResult {
    /// `"exported" | "ambiguous" | "not_found"`
    pub status: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    pub format: String,
    pub scope_label: String,
    pub node_count: u32,
    pub edge_count: u32,
    pub timeline_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_node_title: Option<String>,
    #[serde(default)]
    pub candidates: Vec<ExportMatchCandidate>,
}

fn norm_match_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c: char| {
        matches!(
            c,
            '「' | '」' | '『' | '』' | '《' | '》' | '"' | '\'' | '“' | '”' | '[' | ']' | ' ' | '　'
        )
    });
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if matches!(ch, ' ' | '　' | '\t' | '\r' | '\n' | '-' | '_' | '·' | '•') {
            continue;
        }
        for lc in ch.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn sanitize_export_stem(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
            out.push('_');
        } else if ch.is_whitespace() {
            out.push('_');
        } else {
            out.push(ch);
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let cleaned = out.trim_matches(|c: char| c == '.' || c == '_' || c == ' ');
    if cleaned.is_empty() {
        "knowledge".into()
    } else {
        cleaned.to_owned()
    }
}

fn yaml_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.into_owned()
    }
}

fn is_symlink_or_reparse_point(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn is_pure_relative(path: &Path) -> bool {
    let mut has_any = false;
    for comp in path.components() {
        has_any = true;
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                #[cfg(windows)]
                if seg.to_string_lossy().contains(':') {
                    return false;
                }
                #[cfg(not(windows))]
                let _ = seg;
            }
            // Rejects Component::RootDir (\Users\..., /Windows/Temp),
            // Component::Prefix (D:escape, C:bar, UNC), and Component::ParentDir (..).
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => return false,
        }
    }
    has_any
}

fn has_path_traversal(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty()
        || s.starts_with(r"\\")
        || s.starts_with("//")
        || s.starts_with(r"\/")
        || s.starts_with(r"/\")
        || s.chars().any(char::is_control)
    {
        return true;
    }
    let path = Path::new(s);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return true;
    }
    if path.is_absolute() {
        #[cfg(windows)]
        {
            let mut comps = path.components();
            let valid_disk = matches!(
                (comps.next(), comps.next()),
                (Some(Component::Prefix(p)), Some(Component::RootDir))
                    if matches!(p.kind(), std::path::Prefix::Disk(_))
            );
            if !valid_disk {
                return true;
            }
            if comps.any(|c| match c {
                Component::Normal(seg) => seg.to_string_lossy().contains(':'),
                Component::CurDir => false,
                _ => true,
            }) {
                return true;
            }
        }
        false
    } else {
        !is_pure_relative(path)
    }
}

fn relative_target_has_reparse_in_managed(managed: &Path, rel: &Path) -> bool {
    if let Ok(meta) = fs::symlink_metadata(managed)
        && is_symlink_or_reparse_point(&meta)
    {
        return true;
    }
    let mut cur = managed.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::CurDir => continue,
            Component::Normal(seg) => {
                cur.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&cur)
                    && is_symlink_or_reparse_point(&meta)
                {
                    return true;
                }
            }
            _ => return true,
        }
    }
    false
}

fn absolute_target_has_reparse_in_managed(
    managed: &Path,
    managed_canon: &Path,
    candidate: &Path,
) -> bool {
    if let Ok(meta) = fs::symlink_metadata(managed)
        && is_symlink_or_reparse_point(&meta)
    {
        return true;
    }
    let mut cur = Some(candidate);
    while let Some(p) = cur {
        if let Ok(meta) = fs::symlink_metadata(p) {
            if is_symlink_or_reparse_point(&meta) {
                return true;
            }
            if let Ok(canon) = p.canonicalize() {
                if canon == managed_canon || !canon.starts_with(managed_canon) {
                    break;
                }
            } else {
                break;
            }
        }
        cur = p.parent();
    }
    false
}

fn deepest_existing_canonical(path: &Path) -> Option<PathBuf> {
    let mut cur = Some(path);
    while let Some(p) = cur {
        if let Ok(meta) = fs::symlink_metadata(p) {
            if is_symlink_or_reparse_point(&meta) {
                return None;
            }
            return p.canonicalize().ok();
        }
        cur = p.parent();
    }
    None
}

pub(crate) fn managed_exports_dir(profile_dir: &Path) -> PathBuf {
    profile_dir.join("exports")
}

/// Returns true iff `output_dir` is omitted/empty OR safely resolves inside `<profile_dir>/exports/`.
pub(crate) fn is_within_managed_exports(profile_dir: &Path, output_dir: Option<&str>) -> bool {
    let managed = managed_exports_dir(profile_dir);
    if let Ok(meta) = fs::symlink_metadata(&managed)
        && is_symlink_or_reparse_point(&meta)
    {
        return false;
    }
    let Some(raw) = output_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if has_path_traversal(raw) {
        return false;
    }
    let _ = fs::create_dir_all(&managed);
    let Ok(managed_canon) = managed.canonicalize() else {
        return false;
    };
    let candidate = PathBuf::from(raw);
    if !candidate.is_absolute() {
        if !is_pure_relative(&candidate) {
            return false;
        }
        if relative_target_has_reparse_in_managed(&managed, &candidate) {
            return false;
        }
        let target = managed.join(&candidate);
        return deepest_existing_canonical(&target)
            .is_some_and(|canon| canon.starts_with(&managed_canon));
    }
    if absolute_target_has_reparse_in_managed(&managed, &managed_canon, &candidate) {
        return false;
    }
    deepest_existing_canonical(&candidate)
        .is_some_and(|canon| canon.starts_with(&managed_canon))
}

fn resolve_export_dir(profile_dir: &Path, output_dir: Option<&str>) -> Result<PathBuf, UiError> {
    let managed = managed_exports_dir(profile_dir);
    if let Ok(meta) = fs::symlink_metadata(&managed)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(error(
            "invalid_export_path",
            "默认导出目录不能是符号链接或重解析点。",
        ));
    }
    fs::create_dir_all(&managed)
        .map_err(|_| error("export_write_failed", "无法创建默认导出目录。"))?;
    if let Ok(meta) = fs::symlink_metadata(&managed)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(error(
            "invalid_export_path",
            "默认导出目录不能是符号链接或重解析点。",
        ));
    }
    let managed_canon = managed
        .canonicalize()
        .map_err(|_| error("export_write_failed", "无法验证默认导出目录位置。"))?;
    let Some(raw) = output_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(managed);
    };
    if has_path_traversal(raw) {
        return Err(error(
            "invalid_export_path",
            "导出路径不允许包含路径穿越（..）、根相对/盘符相对路径、网络共享路径或控制字符。",
        ));
    }
    let candidate = PathBuf::from(raw);
    let is_relative_managed = !candidate.is_absolute();
    let target = if is_relative_managed {
        if !is_pure_relative(&candidate) {
            return Err(error(
                "invalid_export_path",
                "相对导出路径仅允许普通子目录名，不支持根相对或盘符相对路径。",
            ));
        }
        if relative_target_has_reparse_in_managed(&managed, &candidate) {
            return Err(error(
                "invalid_export_path",
                "导出路径不允许经过符号链接或重解析点。",
            ));
        }
        managed.join(&candidate)
    } else {
        if absolute_target_has_reparse_in_managed(&managed, &managed_canon, &candidate) {
            return Err(error(
                "invalid_export_path",
                "导出路径不允许经过符号链接或重解析点。",
            ));
        }
        if let Ok(meta) = fs::symlink_metadata(&candidate)
            && is_symlink_or_reparse_point(&meta)
        {
            return Err(error(
                "invalid_export_path",
                "导出目标目录不能是符号链接或重解析点。",
            ));
        }
        candidate
    };
    fs::create_dir_all(&target)
        .map_err(|_| error("export_write_failed", "无法创建指定的导出目录。"))?;
    if let Ok(meta) = fs::symlink_metadata(&target)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(error(
            "invalid_export_path",
            "导出目标目录不能是符号链接或重解析点。",
        ));
    }
    let canon = target
        .canonicalize()
        .map_err(|_| error("export_write_failed", "无法验证导出目录位置。"))?;
    if canon.to_string_lossy().starts_with(r"\\?\UNC\") {
        return Err(error("invalid_export_path", "不支持导出到网络共享路径。"));
    }
    if is_relative_managed && !canon.starts_with(&managed_canon) {
        return Err(error(
            "invalid_export_path",
            "相对导出路径必须严格位于织记托管 exports/ 目录内。",
        ));
    }
    Ok(target)
}

fn parse_archive_mode(raw: Option<&str>) -> Result<KbArchiveMode, UiError> {
    match raw
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
        .unwrap_or("active")
    {
        "" | "active" => Ok(KbArchiveMode::Active),
        "all" => Ok(KbArchiveMode::All),
        "archived" => Ok(KbArchiveMode::Archived),
        _ => Err(error(
            "invalid_archive_mode",
            "archive_mode 仅支持 active、all 或 archived。",
        )),
    }
}

fn parse_format(raw: Option<&str>) -> Result<&'static str, UiError> {
    match raw
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
        .unwrap_or("markdown")
    {
        "" | "markdown" | "md" => Ok("markdown"),
        "json" => Ok("json"),
        "obsidian_vault" | "obsidian" | "vault" => Ok("obsidian_vault"),
        _ => Err(error(
            "invalid_export_format",
            "format 仅支持 markdown、json 或 obsidian_vault。",
        )),
    }
}

fn score_node_match(query_raw: &str, norm_q: &str, prefer_project: bool, node: &KbGraphNode) -> (u8, i32) {
    let trimmed = query_raw.trim();
    let norm_label = norm_match_key(&node.label);
    let project_bonus = if prefer_project && node.kind == "project" { 3 } else { 0 };
    if node.id == trimmed || (!norm_q.is_empty() && norm_label == norm_q) {
        return (2, 100 + project_bonus);
    }
    if node.aliases.iter().any(|a| norm_match_key(a) == norm_q) && !norm_q.is_empty() {
        return (2, 98 + project_bonus);
    }
    if !norm_q.is_empty() && norm_q.chars().count() >= 2 {
        if norm_label.contains(norm_q) {
            let ratio_bonus = ((norm_q.chars().count() * 20) / norm_label.chars().count().max(1)) as i32;
            return (1, 70 + ratio_bonus.min(20) + project_bonus);
        }
        if norm_label.chars().count() >= 2 && norm_q.contains(&norm_label) {
            return (1, 65 + project_bonus);
        }
        for alias in &node.aliases {
            let na = norm_match_key(alias);
            if !na.is_empty() && (na.contains(norm_q) || (na.chars().count() >= 2 && norm_q.contains(&na))) {
                return (1, 68 + project_bonus);
            }
        }
    }
    // Term-based fuzzy match
    let q_lc = trimmed.to_lowercase();
    let (bigrams, ascii) = extract_terms(&q_lc);
    if bigrams.is_empty() && ascii.is_empty() {
        return (0, 0);
    }
    let hay = format!(
        "{} {} {}",
        node.label.to_lowercase(),
        node.aliases.join(" ").to_lowercase(),
        node.tags.join(" ").to_lowercase()
    );
    let mut hits = 0i32;
    for bg in &bigrams {
        if hay.contains(bg.as_str()) {
            hits += 1;
        }
    }
    for w in &ascii {
        if hay.contains(w.as_str()) {
            hits += 2;
        }
    }
    let total_terms = (bigrams.len() + ascii.len() * 2).max(1) as i32;
    if hits > 0 {
        let pct = (hits * 50) / total_terms;
        if pct >= 20 {
            return (1, 20 + pct.min(40) + project_bonus);
        }
    }
    (0, 0)
}

fn to_candidate(n: &KbGraphNode) -> ExportMatchCandidate {
    ExportMatchCandidate {
        id: n.id.clone(),
        title: n.label.clone(),
        kind: n.kind.clone(),
        summary: n.summary.chars().take(160).collect(),
        aliases: n.aliases.clone(),
    }
}

fn render_markdown(
    scope_label: &str,
    anchor: Option<&KbGraphNode>,
    hops: u8,
    nodes: &[KbGraphNode],
    edges: &[KbGraphEdge],
    timeline: &[KbTimelineEntry],
) -> String {
    let mut md = String::new();
    let heading = match anchor {
        Some(a) => format!("# 织记知识导出：{}", a.label),
        None => format!("# 织记知识库导出（{scope_label}）"),
    };
    md.push_str(&heading);
    md.push_str("\n\n");
    md.push_str(&format!(
        "- 导出时间：{}\n- 导出范围：{}\n- 节点数：{} · 关系数：{} · 时间线记录数：{}\n",
        chrono::Utc::now()
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d %H:%M"),
        scope_label,
        nodes.len(),
        edges.len(),
        timeline.len()
    ));
    if let Some(a) = anchor {
        md.push_str(&format!("- 锚点节点：{}（{}，{} 跳邻域）\n", a.label, a.kind, hops));
        if !a.summary.trim().is_empty() {
            md.push_str(&format!("\n## 核心概览\n\n{}\n", a.summary.trim()));
        }
    }
    md.push('\n');

    if !nodes.is_empty() {
        let grouped_kinds = [
            ("项目", "project"),
            ("人物", "person"),
            ("关键决策", "decision"),
            ("任务与待办", "task"),
            ("主题与事实", "topic"),
            ("手动笔记", "note"),
            ("关联资料文档", "document"),
            ("事件", "event"),
            ("事实", "fact"),
        ];
        let mut rendered_ids = BTreeSet::new();
        for (title, kind) in grouped_kinds {
            let group: Vec<&KbGraphNode> = nodes.iter().filter(|n| n.kind == kind).collect();
            if group.is_empty() {
                continue;
            }
            md.push_str(&format!("## {title}（{}）\n\n", group.len()));
            for n in group {
                rendered_ids.insert(n.id.as_str());
                let arch = if n.archived { " [已归档]" } else { "" };
                let tags = if n.tags.is_empty() {
                    String::new()
                } else {
                    format!(" `{}`", n.tags.join("` `"))
                };
                md.push_str(&format!("- **{}**{}{}\n", n.label, arch, tags));
                if !n.summary.trim().is_empty() {
                    md.push_str(&format!("  - 摘要：{}\n", n.summary.trim()));
                }
                if !n.aliases.is_empty() {
                    md.push_str(&format!("  - 别名：{}\n", n.aliases.join("、")));
                }
            }
            md.push('\n');
        }
        let others: Vec<&KbGraphNode> = nodes
            .iter()
            .filter(|n| !rendered_ids.contains(n.id.as_str()))
            .collect();
        if !others.is_empty() {
            md.push_str(&format!("## 其他节点（{}）\n\n", others.len()));
            for n in others {
                md.push_str(&format!("- **{}**（{}）\n", n.label, n.kind));
                if !n.summary.trim().is_empty() {
                    md.push_str(&format!("  - 摘要：{}\n", n.summary.trim()));
                }
            }
            md.push('\n');
        }
    }

    if !edges.is_empty() {
        let labels: BTreeMap<&str, &str> = nodes
            .iter()
            .map(|n| (n.id.as_str(), n.label.as_str()))
            .collect();
        md.push_str(&format!("## 知识关系（{}）\n\n", edges.len()));
        for e in edges.iter().take(400) {
            let f = labels.get(e.from.as_str()).copied().unwrap_or(&e.from);
            let t = labels.get(e.to.as_str()).copied().unwrap_or(&e.to);
            if let Some(note) = e.note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                md.push_str(&format!("- {f} —[{}]→ {t}（{note}）\n", e.relation_label));
            } else {
                md.push_str(&format!("- {f} —[{}]→ {t}\n", e.relation_label));
            }
        }
        md.push('\n');
    }

    if !timeline.is_empty() {
        md.push_str(&format!("## 关联时间线记录（{}）\n\n", timeline.len()));
        for item in timeline {
            let arch = if item.archived { " [已归档]" } else { "" };
            let proj = item
                .project_label
                .as_deref()
                .map(|p| format!(" · 项目：{p}"))
                .unwrap_or_default();
            md.push_str(&format!(
                "### {} {} · {}{}{}\n\n",
                item.occurred_date, item.occurred_time, item.title, proj, arch
            ));
            if !item.body.trim().is_empty() {
                md.push_str(item.body.trim());
                md.push_str("\n\n");
            }
        }
    }
    md
}

fn write_obsidian_vault_dir(
    vault_dir: &Path,
    scope_label: &str,
    nodes: &[KbGraphNode],
    edges: &[KbGraphEdge],
    timeline: &[KbTimelineEntry],
) -> Result<(), UiError> {
    let nodes_dir = vault_dir.join("nodes");
    fs::create_dir_all(&nodes_dir)
        .map_err(|_| error("export_write_failed", "无法创建 Obsidian Vault 导出目录。"))?;
    let titles_by_id: BTreeMap<&str, &str> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.label.as_str()))
        .collect();
    let mut outgoing_map: BTreeMap<&str, Vec<(String, String, Option<String>)>> = BTreeMap::new();
    for e in edges {
        if let Some(&target_title) = titles_by_id.get(e.to.as_str()) {
            outgoing_map.entry(e.from.as_str()).or_default().push((
                e.relation_label.clone(),
                target_title.to_owned(),
                e.note.clone(),
            ));
        }
    }
    let updated_at = chrono::DateTime::from_timestamp_millis(now_ms())
        .unwrap_or_else(chrono::Utc::now)
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .to_rfc3339();
    let mut sorted_nodes = nodes.to_vec();
    sorted_nodes.sort_by(|a, b| a.id.cmp(&b.id));
    let mut used_stems = BTreeSet::new();
    let mut index_by_kind: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in &sorted_nodes {
        let base = sanitize_export_stem(&node.label);
        let stem = if used_stems.insert(base.to_lowercase()) {
            base
        } else {
            let h = format!("{:x}", Sha256::digest(node.id.as_bytes()));
            let cand = format!("{base}-{}", &h[..6]);
            used_stems.insert(cand.to_lowercase());
            cand
        };
        let mut out = String::from("---\n");
        out.push_str(&format!("id: {}\n", yaml_quote(&node.id)));
        out.push_str(&format!("title: {}\n", yaml_quote(&node.label)));
        out.push_str(&format!("kind: {}\n", yaml_quote(&node.kind)));
        if node.tags.is_empty() {
            out.push_str("tags: []\n");
        } else {
            out.push_str("tags:\n");
            for t in &node.tags {
                out.push_str(&format!("  - {}\n", yaml_quote(t)));
            }
        }
        if node.aliases.is_empty() {
            out.push_str("aliases: []\n");
        } else {
            out.push_str("aliases:\n");
            for a in &node.aliases {
                out.push_str(&format!("  - {}\n", yaml_quote(a)));
            }
        }
        out.push_str(&format!("origin: {}\n", yaml_quote(&node.origin)));
        out.push_str(&format!("updated_at: {}\n", yaml_quote(&updated_at)));
        out.push_str("---\n\n");
        out.push_str(&format!("# {}\n", node.label.trim()));
        if !node.summary.trim().is_empty() {
            out.push('\n');
            out.push_str(node.summary.trim());
            out.push('\n');
        }
        if let Some(mut outgoing) = outgoing_map.remove(node.id.as_str()) {
            outgoing.sort();
            if !outgoing.is_empty() {
                out.push_str("\n## 关联关系\n\n");
                for (rel_label, target_title, note) in outgoing {
                    if let Some(n) = note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        out.push_str(&format!("- {rel_label} [[{target_title}]] — {n}\n"));
                    } else {
                        out.push_str(&format!("- {rel_label} [[{target_title}]]\n"));
                    }
                }
            }
        }
        fs::write(nodes_dir.join(format!("{stem}.md")), out.as_bytes())
            .map_err(|_| error("export_write_failed", "写入 Vault 节点文件失败。"))?;
        index_by_kind
            .entry(node.kind.clone())
            .or_default()
            .push(node.label.clone());
    }
    let mut readme = format!(
        "# 织记（MemoWeave）知识库索引（{scope_label}）\n\n共导出 {} 个知识节点、{} 条关联关系、{} 条时间线记录。\n",
        sorted_nodes.len(),
        edges.len(),
        timeline.len()
    );
    if !timeline.is_empty() {
        readme.push_str("\n- 关联时间线见 [[timeline]]\n");
    }
    for (kind, mut titles) in index_by_kind {
        titles.sort();
        readme.push_str(&format!("\n## {kind}\n\n"));
        for title in titles {
            readme.push_str(&format!("- [[{title}]]\n"));
        }
    }
    fs::write(vault_dir.join("README.md"), readme.as_bytes())
        .map_err(|_| error("export_write_failed", "写入 Vault README.md 失败。"))?;
    if !timeline.is_empty() {
        let mut tl = format!("# 关联时间线记录（{scope_label}）\n\n");
        for item in timeline {
            tl.push_str(&format!(
                "## {} {} · {}\n\n",
                item.occurred_date, item.occurred_time, item.title
            ));
            if !item.body.trim().is_empty() {
                tl.push_str(item.body.trim());
                tl.push_str("\n\n");
            }
        }
        fs::write(vault_dir.join("timeline.md"), tl.as_bytes())
            .map_err(|_| error("export_write_failed", "写入 Vault timeline.md 失败。"))?;
    }
    Ok(())
}

impl DesktopRoot {
    pub(crate) fn export_scoped_knowledge(
        &self,
        req: &ScopedExportRequest,
    ) -> Result<ScopedExportResult, UiError> {
        let format = parse_format(req.format.as_deref())?;
        let archive_mode = parse_archive_mode(req.archive_mode.as_deref())?;
        let hops = req.hops.unwrap_or(1).clamp(1, 2);
        let query = req
            .query_or_project
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let scope = match req
            .scope
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("all") => "all",
            Some("graph") => "graph",
            Some("timeline") => "timeline",
            Some("project") => "project",
            Some("subgraph") => "subgraph",
            Some("") | None => {
                if query.is_some() {
                    "subgraph"
                } else {
                    "all"
                }
            }
            Some(_) => {
                return Err(error(
                    "invalid_export_scope",
                    "scope 仅支持 all、graph、timeline、project 或 subgraph。",
                ));
            }
        };

        if matches!(scope, "project" | "subgraph") && query.is_none() {
            return Err(error(
                "missing_export_target",
                "导出指定项目或子图时，请提供 query_or_project（项目名或节点关键词）。",
            ));
        }

        let include_graph = matches!(scope, "all" | "graph" | "project" | "subgraph");
        let include_timeline = matches!(scope, "all" | "timeline" | "project" | "subgraph");

        let full_graph = if include_graph {
            Some(self.kb_list_graph_impl(&KbGraphQuery {
                archive_mode,
                include_unverified: Some(true),
                ..Default::default()
            })?)
        } else {
            None
        };
        let full_timeline = if include_timeline {
            Some(self.kb_query_timeline_impl(&KbTimelineQuery {
                archive_mode,
                ..Default::default()
            })?)
        } else {
            None
        };

        let mut matched_anchor: Option<KbGraphNode> = None;
        let (nodes, edges, timeline, scope_label, stem_label) = if let Some(q) = query {
            let graph = full_graph.as_ref().ok_or_else(|| {
                error("invalid_export_scope", "按项目或节点查询导出需要包含图谱范围。")
            })?;
            let norm_q = norm_match_key(q);
            let prefer_project = scope == "project";
            let mut scored: Vec<(u8, i32, &KbGraphNode)> = graph
                .nodes
                .iter()
                .filter_map(|n| {
                    let (tier, sc) = score_node_match(q, &norm_q, prefer_project, n);
                    (tier > 0 && sc > 0).then_some((tier, sc, n))
                })
                .collect();
            scored.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| a.2.label.cmp(&b.2.label))
            });

            if scored.is_empty() {
                return Ok(ScopedExportResult {
                    status: "not_found".into(),
                    message: format!(
                        "未在知识图谱中找到与「{q}」匹配的项目或节点，请确认名称或换个关键词后重试。"
                    ),
                    output_path: None,
                    format: format.into(),
                    scope_label: format!("查询：{q}"),
                    node_count: 0,
                    edge_count: 0,
                    timeline_count: 0,
                    matched_node_id: None,
                    matched_node_title: None,
                    candidates: vec![],
                });
            }

            let exact: Vec<&KbGraphNode> = scored
                .iter()
                .filter(|(tier, _, _)| *tier == 2)
                .map(|(_, _, n)| *n)
                .collect();
            let chosen: Option<&KbGraphNode> = if exact.len() == 1 {
                Some(exact[0])
            } else if exact.len() >= 2 {
                // If scope == "project" and exactly one exact match is a project, prefer it
                let exact_projects: Vec<&KbGraphNode> = exact
                    .iter()
                    .copied()
                    .filter(|n| n.kind == "project")
                    .collect();
                if prefer_project && exact_projects.len() == 1 {
                    Some(exact_projects[0])
                } else {
                    None
                }
            } else if scored.len() == 1 {
                Some(scored[0].2)
            } else {
                let top_score = scored[0].1;
                let second_score = scored[1].1;
                if top_score >= 85 && top_score - second_score >= 25 {
                    Some(scored[0].2)
                } else {
                    None
                }
            };

            let Some(anchor) = chosen else {
                let candidates: Vec<ExportMatchCandidate> = if exact.len() >= 2 {
                    exact.into_iter().take(8).map(to_candidate).collect()
                } else {
                    scored.into_iter().take(8).map(|(_, _, n)| to_candidate(n)).collect()
                };
                return Ok(ScopedExportResult {
                    status: "ambiguous".into(),
                    message: format!(
                        "找到 {} 个与「{q}」相近的知识节点，请向用户确认具体要导出哪一个：",
                        candidates.len()
                    ),
                    output_path: None,
                    format: format.into(),
                    scope_label: format!("待确认：{q}"),
                    node_count: 0,
                    edge_count: 0,
                    timeline_count: 0,
                    matched_node_id: None,
                    matched_node_title: None,
                    candidates,
                });
            };

            matched_anchor = Some(anchor.clone());
            // Build undirected adjacency and run N-hop BFS
            let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for e in &graph.edges {
                adj.entry(e.from.as_str()).or_default().push(e.to.as_str());
                adj.entry(e.to.as_str()).or_default().push(e.from.as_str());
            }
            let mut selected_ids: BTreeSet<String> = BTreeSet::new();
            let mut queue: VecDeque<(String, u8)> = VecDeque::new();
            selected_ids.insert(anchor.id.clone());
            queue.push_back((anchor.id.clone(), 0));
            // Also seed direct project members at hop 1 when anchor is a project
            for n in &graph.nodes {
                if n.project_id.as_deref() == Some(anchor.id.as_str())
                    && selected_ids.insert(n.id.clone())
                    && hops > 1
                {
                    queue.push_back((n.id.clone(), 1));
                }
            }
            while let Some((cur, depth)) = queue.pop_front() {
                if depth >= hops {
                    continue;
                }
                if let Some(neighbors) = adj.get(cur.as_str()) {
                    for &nbr in neighbors {
                        if selected_ids.insert(nbr.to_owned()) {
                            queue.push_back((nbr.to_owned(), depth + 1));
                        }
                    }
                }
            }

            let sub_nodes: Vec<KbGraphNode> = graph
                .nodes
                .iter()
                .filter(|n| selected_ids.contains(&n.id))
                .cloned()
                .collect();
            let sub_edges: Vec<KbGraphEdge> = graph
                .edges
                .iter()
                .filter(|e| selected_ids.contains(&e.from) && selected_ids.contains(&e.to))
                .cloned()
                .collect();
            let node_source_keys: BTreeSet<String> = sub_nodes
                .iter()
                .filter_map(|n| n.source.as_ref().map(|s| s.idempotency_key()))
                .collect();
            let anchor_lc = anchor.label.trim().to_lowercase();
            let anchor_mention_ok = anchor_lc.chars().count() >= 2;
            let sub_timeline: Vec<KbTimelineEntry> = full_timeline
                .map(|tl| {
                    tl.items
                        .into_iter()
                        .filter(|entry| {
                            entry
                                .project_id
                                .as_deref()
                                .is_some_and(|pid| selected_ids.contains(pid))
                                || entry
                                    .person_ids
                                    .iter()
                                    .any(|pid| selected_ids.contains(pid))
                                || entry
                                    .source_ref
                                    .as_ref()
                                    .is_some_and(|sr| node_source_keys.contains(&sr.idempotency_key()))
                                || (anchor_mention_ok
                                    && (entry.title.to_lowercase().contains(&anchor_lc)
                                        || entry.body.to_lowercase().contains(&anchor_lc)))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let label = format!("{}（{} 跳子图）", anchor.label, hops);
            let stem = sanitize_export_stem(&anchor.label);
            (sub_nodes, sub_edges, sub_timeline, label, stem)
        } else {
            let nodes = full_graph.as_ref().map(|g| g.nodes.clone()).unwrap_or_default();
            let edges = full_graph.as_ref().map(|g| g.edges.clone()).unwrap_or_default();
            let timeline = full_timeline.map(|t| t.items).unwrap_or_default();
            let label = match scope {
                "graph" => "全部知识图谱",
                "timeline" => "全部时间线记录",
                _ => "全部知识库",
            }
            .to_owned();
            let stem = match scope {
                "graph" => "知识图谱",
                "timeline" => "时间线",
                _ => "全部知识库",
            }
            .to_owned();
            (nodes, edges, timeline, label, stem)
        };

        let export_dir = resolve_export_dir(self.profile().directory(), req.output_dir.as_deref())?;
        let stamp = chrono::Utc::now()
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y%m%d_%H%M%S")
            .to_string();

        let output_path = match format {
            "obsidian_vault" => {
                let vault_dir = export_dir.join(format!("vault_{stem_label}_{stamp}"));
                write_obsidian_vault_dir(&vault_dir, &scope_label, &nodes, &edges, &timeline)?;
                vault_dir
            }
            "json" => {
                let file_path = export_dir.join(format!("图谱导出_{stem_label}_{stamp}.json"));
                let payload = serde_json::json!({
                    "schema_version": 1,
                    "exported_at": chrono::Utc::now().to_rfc3339(),
                    "scope": scope,
                    "scope_label": scope_label,
                    "archive_mode": archive_mode,
                    "hops": hops,
                    "matched_node_id": matched_anchor.as_ref().map(|a| &a.id),
                    "matched_node_title": matched_anchor.as_ref().map(|a| &a.label),
                    "nodes": nodes,
                    "edges": edges,
                    "timeline": timeline,
                });
                let json_str = serde_json::to_string_pretty(&payload)
                    .map_err(|_| error("export_failed", "序列化导出 JSON 失败。"))?;
                fs::write(&file_path, json_str.as_bytes())
                    .map_err(|_| error("export_write_failed", "写入导出 JSON 文件失败。"))?;
                file_path
            }
            _ => {
                let file_path = export_dir.join(format!("图谱导出_{stem_label}_{stamp}.md"));
                let md = render_markdown(
                    &scope_label,
                    matched_anchor.as_ref(),
                    hops,
                    &nodes,
                    &edges,
                    &timeline,
                );
                fs::write(&file_path, md.as_bytes())
                    .map_err(|_| error("export_write_failed", "写入导出 Markdown 文件失败。"))?;
                file_path
            }
        };

        let canonical_output = output_path.canonicalize().unwrap_or(output_path);
        let out_str = clean_display_path(&canonical_output);
        let node_count = nodes.len() as u32;
        let edge_count = edges.len() as u32;
        let timeline_count = timeline.len() as u32;
        let message = format!(
            "已导出「{scope_label}」为 {format}（{node_count} 个节点、{edge_count} 条关系、{timeline_count} 条时间线记录），保存至：{out_str}"
        );
        Ok(ScopedExportResult {
            status: "exported".into(),
            message,
            output_path: Some(out_str),
            format: format.into(),
            scope_label,
            node_count,
            edge_count,
            timeline_count,
            matched_node_id: matched_anchor.as_ref().map(|a| a.id.clone()),
            matched_node_title: matched_anchor.as_ref().map(|a| a.label.clone()),
            candidates: vec![],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_windows_root_relative_drive_relative_unc_and_traversal_paths() {
        let profile = tempfile::tempdir().unwrap();
        let malicious = [
            r"\Users\Public",
            "/Windows/Temp",
            "D:escape",
            "C:escape",
            r"\\server\share",
            "//server/share",
            r"\\?\UNC\server\share",
            r"\\.\C:\Temp",
            "../outside",
            r"nested\..\..\outside",
            "sub/ads:stream",
        ];
        for raw in malicious {
            assert!(
                has_path_traversal(raw),
                "has_path_traversal MUST reject {raw:?}"
            );
            assert!(
                !is_within_managed_exports(profile.path(), Some(raw)),
                "is_within_managed_exports MUST return false for {raw:?}"
            );
            let err = resolve_export_dir(profile.path(), Some(raw))
                .expect_err(&format!("resolve_export_dir MUST fail for {raw:?}"));
            assert_eq!(err.code, "invalid_export_path", "unexpected error for {raw:?}");
        }
    }

    #[test]
    fn allows_pure_relative_and_managed_absolute_subdirs_and_gates_outside_absolute() {
        let profile = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let managed = managed_exports_dir(profile.path());
        fs::create_dir_all(&managed).unwrap();
        let managed_canon = managed.canonicalize().unwrap();

        assert!(is_within_managed_exports(profile.path(), None));
        assert!(is_within_managed_exports(profile.path(), Some("q4_report")));
        assert!(is_within_managed_exports(profile.path(), Some("./nested/sub")));

        let resolved_rel = resolve_export_dir(profile.path(), Some("nested/sub")).unwrap();
        assert!(resolved_rel.canonicalize().unwrap().starts_with(&managed_canon));

        let managed_abs = managed.join("abs_sub");
        assert!(is_within_managed_exports(
            profile.path(),
            Some(&managed_abs.to_string_lossy())
        ));

        // Outside absolute path is NOT traversal (allowed after explicit ApprovalRequired),
        // but MUST return is_within_managed_exports == false so the ApprovalRequired gate fires!
        let outside_str = outside.path().to_string_lossy().into_owned();
        assert!(!has_path_traversal(&outside_str));
        assert!(!is_within_managed_exports(
            profile.path(),
            Some(&outside_str)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn rejects_directory_junction_inside_managed_exports() {
        let profile = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let managed = managed_exports_dir(profile.path());
        fs::create_dir_all(&managed).unwrap();

        let junction = managed.join("escape_link");
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &outside.path().to_string_lossy(),
            ])
            .status()
            .expect("invoke mklink /J");
        assert!(status.success(), "mklink /J must succeed in temp dir");

        assert!(
            !is_within_managed_exports(profile.path(), Some("escape_link")),
            "junction directly under exports/ must NOT pass is_within_managed_exports"
        );
        assert!(
            !is_within_managed_exports(profile.path(), Some("escape_link/sub")),
            "subdir under junction must NOT pass is_within_managed_exports"
        );
        assert!(
            !is_within_managed_exports(
                profile.path(),
                Some(&junction.join("sub").to_string_lossy())
            ),
            "absolute path through junction inside exports/ must NOT pass is_within_managed_exports"
        );

        let err = resolve_export_dir(profile.path(), Some("escape_link/sub"))
            .expect_err("resolve_export_dir MUST reject junction inside managed exports/");
        assert_eq!(err.code, "invalid_export_path");

        let err_abs = resolve_export_dir(
            profile.path(),
            Some(&junction.join("sub").to_string_lossy()),
        )
        .expect_err("resolve_export_dir MUST reject absolute path through junction inside exports/");
        assert_eq!(err_abs.code, "invalid_export_path");

        // Clean up junction cleanly before tempdir drops
        let _ = fs::remove_dir(&junction);
    }
}
