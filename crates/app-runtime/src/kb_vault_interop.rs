//! Track 24A: Multi-file Obsidian / Markdown Vault export & incremental wikilink import.
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{StoredKbEdge, StoredKbNode, StoredNodeOverride, now_ms},
};
use memoweave_desktop::{DesktopView, KbArchiveMode, KbGraphNode, KbGraphQuery, UiError, error};
use memoweave_domain::RunId;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};

const MAX_IMPORT_FILES: usize = 1_000;
const MAX_IMPORT_FILE_BYTES: u64 = 256 * 1024;

fn valid_kind(kind: &str) -> bool {
    matches!(
        kind,
        "project" | "person" | "topic" | "decision" | "note" | "event" | "document" | "task" | "fact"
    )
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

fn yaml_unquote(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => out.push(other),
                    None => break,
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].replace("''", "'")
    } else {
        s.to_owned()
    }
}

fn strip_trailing_md_ext(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_end_matches(|c: char| c == ' ' || c == '.' || c == '_');
        let bytes = trimmed.as_bytes();
        if bytes.len() >= 3 && bytes[bytes.len() - 3..].eq_ignore_ascii_case(b".md") {
            s = &trimmed[..bytes.len() - 3];
        } else {
            return trimmed;
        }
    }
}

fn safe_filename_stem(title: &str) -> String {
    let cleaned_title = strip_trailing_md_ext(title.trim());
    let mut out = String::new();
    for ch in cleaned_title.chars() {
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
            out.push('_');
        } else {
            out.push(ch);
        }
        if out.chars().count() >= 80 {
            break;
        }
    }
    let trimmed = strip_trailing_md_ext(&out).trim_matches(|c: char| c == ' ' || c == '.' || c == '_');
    if trimmed.is_empty() {
        "node".into()
    } else {
        trimmed.to_owned()
    }
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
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

/// Validates and creates a safe local absolute export directory for Markdown Vault export.
/// Rejects empty, UNC/device, relative/partial, `..`, and symlink/reparse paths before creating or writing files.
fn prepare_vault_export_dir(raw: &str) -> Result<(PathBuf, PathBuf), UiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_control)
        || trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
        || trimmed.starts_with(r"\/")
        || trimmed.starts_with(r"/\")
    {
        return Err(error(
            "invalid_request",
            "请提供有效的本机绝对 Markdown 导出目录（不支持网络共享路径或设备路径）。",
        ));
    }
    let out_path = Path::new(trimmed);
    if !out_path.is_absolute() {
        return Err(error(
            "invalid_request",
            "Markdown 导出目录必须是本机绝对路径，不支持相对路径、根相对或盘符相对路径。",
        ));
    }
    if out_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(error(
            "invalid_request",
            "Markdown 导出目录不允许包含路径穿越（..）。",
        ));
    }
    #[cfg(windows)]
    {
        let mut comps = out_path.components();
        let valid_disk = matches!(
            (comps.next(), comps.next()),
            (Some(Component::Prefix(p)), Some(Component::RootDir))
                if matches!(p.kind(), std::path::Prefix::Disk(_))
        );
        if !valid_disk
            || comps.any(|c| match c {
                Component::Normal(seg) => seg.to_string_lossy().contains(':'),
                Component::CurDir => false,
                _ => true,
            })
        {
            return Err(error(
                "invalid_request",
                "请提供有效的本机磁盘绝对路径作为 Markdown 导出目录。",
            ));
        }
    }

    // Reject symlinks/reparse points on the target directory and any existing ancestor component.
    let mut deepest_checked = false;
    let mut cur = Some(out_path);
    while let Some(p) = cur {
        if let Ok(meta) = fs::symlink_metadata(p) {
            if meta.file_type().is_symlink() || (!deepest_checked && is_symlink_or_reparse(&meta)) {
                return Err(error(
                    "invalid_request",
                    "Markdown 导出目录不允许指向或经过符号链接 / 重解析点。",
                ));
            }
            if !deepest_checked {
                if !meta.is_dir() {
                    return Err(error(
                        "invalid_request",
                        "Markdown 导出目标路径必须是目录，不能是文件。",
                    ));
                }
                let canon_ancestor = p
                    .canonicalize()
                    .map_err(|_| error("invalid_request", "无法验证导出目录所在的本机路径。"))?;
                if canon_ancestor.to_string_lossy().starts_with(r"\\?\UNC\") {
                    return Err(error(
                        "invalid_request",
                        "不支持导出 Markdown 知识库到网络共享路径。",
                    ));
                }
                deepest_checked = true;
            }
        }
        cur = p.parent();
    }
    if !deepest_checked {
        return Err(error(
            "invalid_request",
            "请提供位于有效本机磁盘上的 Markdown 导出目录。",
        ));
    }

    let nodes_dir = out_path.join("nodes");
    if let Ok(meta) = fs::symlink_metadata(&nodes_dir) {
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            return Err(error(
                "invalid_request",
                "导出目录下的 nodes 子目录不能是符号链接或非目录文件。",
            ));
        }
    }

    fs::create_dir_all(&nodes_dir)
        .map_err(|_| error("vault_write_failed", "无法创建 Markdown 导出目录。"))?;

    for dir_to_check in [out_path, nodes_dir.as_path()] {
        let meta = fs::symlink_metadata(dir_to_check)
            .map_err(|_| error("vault_write_failed", "无法校验导出目录元数据。"))?;
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            return Err(error(
                "invalid_request",
                "Markdown 导出目录不能是符号链接或重解析点。",
            ));
        }
    }
    let out_canon = out_path
        .canonicalize()
        .map_err(|_| error("vault_write_failed", "无法校验导出目录规范路径。"))?;
    let nodes_canon = nodes_dir
        .canonicalize()
        .map_err(|_| error("vault_write_failed", "无法校验导出 nodes 目录规范路径。"))?;
    if out_canon.to_string_lossy().starts_with(r"\\?\UNC\")
        || nodes_canon.to_string_lossy().starts_with(r"\\?\UNC\")
        || !nodes_canon.starts_with(&out_canon)
    {
        return Err(error(
            "invalid_request",
            "导出目录校验未通过，不支持网络共享路径或目录重定向。",
        ));
    }
    Ok((out_path.to_path_buf(), nodes_dir))
}

fn write_if_changed(path: &Path, content: &str) -> Result<bool, UiError> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && (is_symlink_or_reparse(&meta) || !meta.is_file())
    {
        return Err(error(
            "invalid_request",
            "拒绝向符号链接或非普通文件写入 Markdown 导出内容。",
        ));
    }
    let bytes = content.as_bytes();
    if let Ok(existing) = fs::read(path)
        && existing == bytes
    {
        return Ok(false);
    }
    fs::write(path, bytes)
        .map_err(|_| error("vault_write_failed", "写入 Markdown 知识库文件失败，请检查目录权限。"))?;
    Ok(true)
}

#[derive(Debug, Default)]
struct ParsedVaultDoc {
    id: Option<String>,
    title: String,
    kind: String,
    tags: Vec<String>,
    aliases: Vec<String>,
    summary: String,
    links: Vec<(String, String, Option<String>)>, // (target_title, relation_label, note)
}

fn extract_wikilinks(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else { break; };
        let raw = after[..end].trim();
        let target = raw
            .split('|')
            .next()
            .unwrap_or("")
            .split('#')
            .next()
            .unwrap_or("")
            .trim();
        if !target.is_empty() && target.chars().count() <= 160 {
            out.push(target.to_owned());
        }
        rest = &after[end + 2..];
    }
    out
}

fn parse_inline_yaml_list(val: &str) -> Vec<String> {
    let inner = val.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(yaml_unquote)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_vault_markdown(raw: &str, file_stem: &str) -> ParsedVaultDoc {
    let normalized = raw.replace("\r\n", "\n");
    let mut doc = ParsedVaultDoc {
        kind: "note".into(),
        ..Default::default()
    };
    let mut body = normalized.as_str();
    if let Some(after_open) = normalized.strip_prefix("---\n")
        && let Some(end_idx) = after_open.find("\n---")
    {
        let fm = &after_open[..end_idx];
        body = after_open[end_idx + 4..].trim_start_matches('\n');
        let mut active_list: Option<&str> = None;
        for line in fm.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(item) = trimmed.strip_prefix("- ") {
                let val = yaml_unquote(item).trim().to_owned();
                if !val.is_empty() {
                    match active_list {
                        Some("tags") => doc.tags.push(val),
                        Some("aliases") => doc.aliases.push(val),
                        _ => {}
                    }
                }
                continue;
            }
            active_list = None;
            let Some((k, v)) = trimmed.split_once(':') else { continue; };
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "id" => {
                    let s = yaml_unquote(val);
                    if !s.trim().is_empty() { doc.id = Some(s.trim().to_owned()); }
                }
                "title" => {
                    let s = yaml_unquote(val);
                    if !s.trim().is_empty() { doc.title = s.trim().chars().take(160).collect(); }
                }
                "kind" | "type" => {
                    let s = yaml_unquote(val).trim().to_lowercase();
                    if valid_kind(&s) { doc.kind = s; }
                }
                "tags" => {
                    if val.is_empty() { active_list = Some("tags"); }
                    else if val.starts_with('[') { doc.tags = parse_inline_yaml_list(val); }
                }
                "aliases" => {
                    if val.is_empty() { active_list = Some("aliases"); }
                    else if val.starts_with('[') { doc.aliases = parse_inline_yaml_list(val); }
                }
                _ => {}
            }
        }
    }
    let mut summary_lines = Vec::new();
    let mut in_relations = false;
    let mut first_h1_consumed = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed == "## 关联关系" || trimmed.eq_ignore_ascii_case("## Relations") {
            in_relations = true;
            continue;
        }
        if in_relations {
            if trimmed.starts_with("## ") {
                in_relations = false;
            } else if let Some(bullet) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
                let targets = extract_wikilinks(bullet);
                if let Some(first_pos) = bullet.find("[[") {
                    let rel_raw = bullet[..first_pos].trim().trim_end_matches([':', '：']);
                    let rel_label = if rel_raw.is_empty() { "关联" } else { rel_raw };
                    let note = bullet.split("]]").nth(1).and_then(|tail| {
                        let clean = tail.trim().trim_start_matches(['—', '-', '·', '（', '(']).trim_end_matches(['）', ')']).trim();
                        (!clean.is_empty()).then(|| clean.chars().take(200).collect())
                    });
                    for t in targets {
                        doc.links.push((t, rel_label.chars().take(64).collect(), note.clone()));
                    }
                }
                continue;
            }
        }
        if !first_h1_consumed && summary_lines.is_empty() && let Some(h1) = trimmed.strip_prefix("# ") {
            let h1_clean = h1.trim();
            if doc.title.is_empty() {
                doc.title = h1_clean.chars().take(160).collect();
            }
            first_h1_consumed = true;
            continue;
        }
        for t in extract_wikilinks(line) {
            doc.links.push((t, "关联".into(), None));
        }
        summary_lines.push(line);
    }
    if doc.title.is_empty() {
        doc.title = file_stem.trim().chars().take(160).collect();
    }
    doc.summary = summary_lines.join("\n").trim().chars().take(4000).collect();
    doc
}

fn format_node_markdown(
    node: &KbGraphNode,
    updated_at: &str,
    outgoing: &[(String, String, Option<String>)],
) -> String {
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
    out.push_str(&format!("updated_at: {}\n", yaml_quote(updated_at)));
    out.push_str("---\n\n");
    out.push_str(&format!("# {}\n", node.label.trim()));
    if !node.summary.trim().is_empty() {
        out.push('\n');
        out.push_str(node.summary.trim());
        out.push('\n');
    }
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
    out
}

fn scan_markdown_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    if out.len() >= MAX_IMPORT_FILES {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return; };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if out.len() >= MAX_IMPORT_FILES {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if meta.is_dir() {
            if !name.starts_with('.') {
                scan_markdown_files(root, &path, out);
            }
            continue;
        }
        if !meta.is_file() || meta.len() > MAX_IMPORT_FILE_BYTES {
            continue;
        }
        let is_md = path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md"));
        if !is_md {
            continue;
        }
        if dir == root && name.eq_ignore_ascii_case("README.md") {
            continue;
        }
        out.push(path);
    }
}

fn relation_from_label(label: &str) -> String {
    match label.trim() {
        "负责" => "owner",
        "依赖" => "depends_on",
        "属于项目" => "project",
        "参与" => "participant",
        "决策" => "decision",
        _ => "related_work",
    }
    .to_owned()
}

impl DesktopRoot {
    pub(crate) fn export_kb_markdown_vault_impl(
        &self,
        output_dir: &str,
        include_archived: bool,
    ) -> Result<DesktopView, UiError> {
        let (out_path, nodes_dir) = prepare_vault_export_dir(output_dir)?;
        let snap = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: if include_archived { KbArchiveMode::All } else { KbArchiveMode::Active },
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let kb = self.kb_store_ref();
        let mut updated_map: BTreeMap<String, i64> = BTreeMap::new();
        if let Ok(nodes) = kb.list_nodes(true) {
            for n in nodes {
                updated_map.insert(n.id, n.updated_ms);
            }
        }
        if let Ok(ovs) = kb.list_overrides() {
            for (id, ov) in ovs {
                updated_map.entry(id).and_modify(|v| *v = (*v).max(ov.updated_ms)).or_insert(ov.updated_ms);
            }
        }
        let titles_by_id: BTreeMap<&str, &str> =
            snap.nodes.iter().map(|n| (n.id.as_str(), n.label.as_str())).collect();
        let mut outgoing_map: BTreeMap<&str, Vec<(String, String, Option<String>)>> = BTreeMap::new();
        for e in &snap.edges {
            if let Some(&target_title) = titles_by_id.get(e.to.as_str()) {
                outgoing_map.entry(e.from.as_str()).or_default().push((
                    e.relation_label.clone(),
                    target_title.to_owned(),
                    e.note.clone(),
                ));
            }
        }
        let mut sorted_nodes = snap.nodes.clone();
        sorted_nodes.sort_by(|a, b| a.id.cmp(&b.id));
        let mut used_stems: BTreeSet<String> = BTreeSet::new();
        let mut written_files = 0u32;
        let mut skipped_unchanged = 0u32;
        let mut index_by_kind: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        let default_ts = now_ms();

        for node in &sorted_nodes {
            let base = safe_filename_stem(&node.label);
            let stem = if used_stems.insert(base.to_lowercase()) {
                base
            } else {
                let h = format!("{:x}", Sha256::digest(node.id.as_bytes()));
                let cand = format!("{base}-{}", &h[..6]);
                used_stems.insert(cand.to_lowercase());
                cand
            };
            let upd_ms = updated_map.get(&node.id).copied().unwrap_or(default_ts);
            let updated_at = chrono::DateTime::from_timestamp_millis(upd_ms)
                .unwrap_or_else(chrono::Utc::now)
                .with_timezone(&chrono_tz::Asia::Shanghai)
                .to_rfc3339();
            let mut outgoing = outgoing_map.remove(node.id.as_str()).unwrap_or_default();
            outgoing.sort();
            let md = format_node_markdown(node, &updated_at, &outgoing);
            let file_path = nodes_dir.join(format!("{stem}.md"));
            if write_if_changed(&file_path, &md)? {
                written_files += 1;
            } else {
                skipped_unchanged += 1;
            }
            index_by_kind
                .entry(node.kind.clone())
                .or_default()
                .push((node.label.clone(), format!("nodes/{stem}.md")));
        }
        let mut readme = format!(
            "# 织记（MemoWeave）知识库索引\n\n共导出 {} 个知识节点、{} 条关联关系。\n",
            sorted_nodes.len(),
            snap.edges.len()
        );
        for (kind, mut rows) in index_by_kind {
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            readme.push_str(&format!("\n## {kind}\n\n"));
            for (title, _rel) in rows {
                readme.push_str(&format!("- [[{title}]]\n"));
            }
        }
        if write_if_changed(&out_path.join("README.md"), &readme)? {
            written_files += 1;
        } else {
            skipped_unchanged += 1;
        }
        let exported_nodes = sorted_nodes.len() as u32;
        let exported_edges = snap.edges.len() as u32;
        let summary = format!(
            "已导出 {exported_nodes} 个知识节点与 {exported_edges} 条关联（写入 {written_files} 个文件，跳过 {skipped_unchanged} 个未变更文件）。"
        );
        Ok(DesktopView::KbVaultExported {
            output_dir: out_path.to_string_lossy().into_owned(),
            exported_nodes,
            exported_edges,
            written_files,
            skipped_unchanged,
            summary,
        })
    }

    pub(crate) fn import_kb_markdown_vault_impl(
        &self,
        input_dir: &str,
    ) -> Result<DesktopView, UiError> {
        let dir_path = crate::native_batch::validate_local_directory(Path::new(input_dir.trim()))?;
        let mut files = Vec::new();
        scan_markdown_files(&dir_path, &dir_path, &mut files);
        let kb = self.kb_store_ref();
        let graph_before = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::All,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let mut by_id: BTreeMap<String, KbGraphNode> = graph_before
            .nodes
            .iter()
            .map(|n| (n.id.clone(), n.clone()))
            .collect();
        let mut by_title: BTreeMap<String, String> = BTreeMap::new();
        for n in &graph_before.nodes {
            by_title.entry(n.label.trim().to_lowercase()).or_insert_with(|| n.id.clone());
            for al in &n.aliases {
                by_title.entry(al.trim().to_lowercase()).or_insert_with(|| n.id.clone());
            }
        }
        let mut scanned_files = 0u32;
        let mut created_nodes = 0u32;
        let mut updated_nodes = 0u32;
        let mut skipped_unchanged = 0u32;
        let mut pending_links: Vec<(String, Vec<(String, String, Option<String>)>)> = Vec::new();
        let ts = now_ms();

        for path in &files {
            let Ok(raw) = fs::read_to_string(path) else { continue; };
            scanned_files += 1;
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("node");
            let doc = parse_vault_markdown(&raw, stem);
            if doc.title.trim().is_empty() {
                skipped_unchanged += 1;
                continue;
            }
            let matched_id = doc
                .id
                .as_deref()
                .filter(|id| by_id.contains_key(*id))
                .map(str::to_owned)
                .or_else(|| by_title.get(&doc.title.trim().to_lowercase()).cloned());

            let node_id = if let Some(existing_id) = matched_id {
                if let Some(mut stored) = kb.get_node(&existing_id)? {
                    let unchanged = !stored.deleted
                        && stored.kind == doc.kind
                        && stored.title == doc.title
                        && stored.summary == doc.summary
                        && stored.tags == doc.tags
                        && stored.aliases == doc.aliases;
                    if unchanged {
                        skipped_unchanged += 1;
                    } else {
                        stored.kind = doc.kind.clone();
                        stored.title = doc.title.clone();
                        stored.summary = doc.summary.clone();
                        stored.tags = doc.tags.clone();
                        stored.aliases = doc.aliases.clone();
                        stored.deleted = false;
                        stored.updated_ms = ts;
                        kb.upsert_node(&stored)?;
                        updated_nodes += 1;
                    }
                } else if let Some(sys) = by_id.get(&existing_id) {
                    let unchanged = sys.kind == doc.kind
                        && sys.label == doc.title
                        && sys.summary == doc.summary
                        && sys.tags == doc.tags
                        && sys.aliases == doc.aliases;
                    if unchanged {
                        skipped_unchanged += 1;
                    } else {
                        let mut ov = kb.list_overrides()?.remove(&existing_id).unwrap_or_else(|| {
                            StoredNodeOverride { node_id: existing_id.clone(), ..Default::default() }
                        });
                        ov.kind = Some(doc.kind.clone());
                        ov.title = Some(doc.title.clone());
                        ov.summary = Some(doc.summary.clone());
                        ov.tags = Some(doc.tags.clone());
                        ov.aliases = Some(doc.aliases.clone());
                        ov.deleted = false;
                        ov.updated_ms = ts;
                        kb.upsert_override(&ov)?;
                        updated_nodes += 1;
                    }
                }
                existing_id
            } else {
                let new_id = doc
                    .id
                    .as_deref()
                    .filter(|id| id.starts_with("kb-node:") && id.len() <= 96 && !id.chars().any(char::is_control))
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("kb-node:{}", RunId::new()));
                let stored = StoredKbNode {
                    id: new_id.clone(),
                    kind: doc.kind.clone(),
                    title: doc.title.clone(),
                    summary: doc.summary.clone(),
                    tags: doc.tags.clone(),
                    aliases: doc.aliases.clone(),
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
                kb.upsert_node(&stored)?;
                created_nodes += 1;
                by_id.insert(
                    new_id.clone(),
                    KbGraphNode {
                        id: new_id.clone(), kind: doc.kind.clone(), label: doc.title.clone(),
                        summary: doc.summary.clone(), tags: doc.tags.clone(), aliases: doc.aliases.clone(),
                        project_id: None, role: None, identity: None, verified: true, archived: false,
                        archived_at: None, archive_bucket: None, archive_reason: None,
                        origin: "manual".into(), source: None, entity: None, time_label: None,
                        availability: "available".into(), evidence_count: 0, matched: false,
                    },
                );
                new_id
            };
            by_title.insert(doc.title.trim().to_lowercase(), node_id.clone());
            for al in &doc.aliases {
                by_title.entry(al.trim().to_lowercase()).or_insert_with(|| node_id.clone());
            }
            if !doc.links.is_empty() {
                pending_links.push((node_id, doc.links));
            }
        }
        let mut existing_edges: BTreeSet<(String, String, String)> = graph_before
            .edges
            .iter()
            .map(|e| (e.from.clone(), e.to.clone(), e.relation_label.trim().to_lowercase()))
            .collect();
        let mut created_edges = 0u32;
        for (from_id, links) in pending_links {
            for (target_name, rel_label, note) in links {
                let Some(to_id) = by_title.get(&target_name.trim().to_lowercase()).cloned() else {
                    continue;
                };
                if to_id == from_id {
                    continue;
                }
                let key = (from_id.clone(), to_id.clone(), rel_label.trim().to_lowercase());
                if !existing_edges.insert(key) {
                    continue;
                }
                let edge = StoredKbEdge {
                    id: format!("kb-edge:{}", RunId::new()),
                    from_id: from_id.clone(),
                    to_id,
                    relation: relation_from_label(&rel_label),
                    relation_label: rel_label,
                    note,
                    origin: "manual".into(),
                    evidence_ids: vec![],
                    created_ms: ts,
                    updated_ms: ts,
                    deleted: false,
                };
                kb.upsert_edge(&edge)?;
                created_edges += 1;
            }
        }
        let summary = format!(
            "已扫描 {scanned_files} 个 Markdown 文件：新建 {created_nodes} 个节点，更新 {updated_nodes} 个节点，重建 {created_edges} 条双链关系，跳过 {skipped_unchanged} 个未变更文件。"
        );
        Ok(DesktopView::KbVaultImported {
            input_dir: dir_path.to_string_lossy().into_owned(),
            scanned_files,
            created_nodes,
            updated_nodes,
            created_edges,
            skipped_unchanged,
            summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};

    #[test]
    fn vault_export_rejects_empty_unc_relative_traversal_and_symlink_paths() {
        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::GetMemorySettings {},
            })
            .unwrap()
        else {
            panic!("expected MemorySettings");
        };
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action: DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        })
        .unwrap();

        let bad_paths = [
            "",
            "   ",
            r"\\attacker\share\vault",
            "//attacker/share/vault",
            r"\\?\UNC\attacker\share\vault",
            r"\\.\C:\vault",
            "relative_vault",
            "./relative_vault",
            r"\Users\Public\vault",
            "/Windows/Temp/vault",
            "C:drive_relative_vault",
            "D:drive_relative_vault",
            r"C:\Temp\a\..\b",
        ];
        for raw in bad_paths {
            let err = root
                .export_kb_markdown_vault_impl(raw, false)
                .expect_err(&format!("vault export MUST reject {raw:?}"));
            assert_eq!(err.code, "invalid_request", "unexpected error for {raw:?}");
        }

        // Valid new local subdirectory inside temp dir succeeds cleanly
        let ok_parent = tempfile::tempdir().unwrap();
        let ok_target = ok_parent.path().join("my_obsidian_vault");
        let DesktopView::KbVaultExported { output_dir, .. } = root
            .handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action: DesktopAction::ExportKbMarkdownVault {
                    output_dir: ok_target.to_string_lossy().into_owned(),
                    include_archived: Some(false),
                },
            })
            .expect("valid local absolute vault dir should succeed")
        else {
            panic!("expected KbVaultExported");
        };
        assert!(Path::new(&output_dir).join("README.md").is_file());
        assert!(Path::new(&output_dir).join("nodes").is_dir());

        #[cfg(windows)]
        {
            let target_dir = tempfile::tempdir().unwrap();
            let link_parent = tempfile::tempdir().unwrap();
            let junction = link_parent.path().join("vault_junction");
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction.to_string_lossy(),
                    &target_dir.path().to_string_lossy(),
                ])
                .status()
                .expect("invoke mklink /J");
            assert!(status.success(), "mklink /J must succeed");

            // Junction directly as target
            let err_direct = root
                .export_kb_markdown_vault_impl(&junction.to_string_lossy(), false)
                .expect_err("junction target must be rejected");
            assert_eq!(err_direct.code, "invalid_request");

            // Subdirectory under junction
            let err_sub = root
                .export_kb_markdown_vault_impl(&junction.join("sub").to_string_lossy(), false)
                .expect_err("path traversing a junction must be rejected");
            assert_eq!(err_sub.code, "invalid_request");

            // Normal vault dir whose `nodes` child is a junction
            let trapped_vault = link_parent.path().join("trapped_vault");
            fs::create_dir_all(&trapped_vault).unwrap();
            let trapped_nodes = trapped_vault.join("nodes");
            let status2 = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &trapped_nodes.to_string_lossy(),
                    &target_dir.path().to_string_lossy(),
                ])
                .status()
                .expect("invoke mklink /J for nodes");
            assert!(status2.success());
            let err_nodes = root
                .export_kb_markdown_vault_impl(&trapped_vault.to_string_lossy(), false)
                .expect_err("vault with junctioned nodes/ subdir must be rejected");
            assert_eq!(err_nodes.code, "invalid_request");

            // Ensure nothing was written into target_dir
            assert!(!target_dir.path().join("README.md").exists());
            let _ = fs::remove_dir(&trapped_nodes);
            let _ = fs::remove_dir(&junction);
        }
    }
}
