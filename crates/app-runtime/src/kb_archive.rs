//! Smart Archiving (`智能归档`) lifecycle & structured Knowledge Export (Markdown / JSON).
use crate::desktop_root::{DesktopRoot, kb_curation::extract_doc_business_meta};
use chrono::{Datelike, NaiveDate};
use memoweave_desktop::{
    KbArchiveMode, KbArchiveMutationResult, KbArchiveSuggestion, KbArchiveTarget, KbExportResult,
    KbGraphQuery, KbTimelineQuery, UiError, error,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn parse_naive_date(hint: Option<&str>) -> Option<NaiveDate> {
    let raw = hint?.trim();
    if let Some(prefix) = raw.get(..10) {
        if let Ok(d) = NaiveDate::parse_from_str(prefix, "%Y-%m-%d") {
            return Some(d);
        }
    }
    None
}

fn has_explicit_completed_status_line(text: &str) -> bool {
    for raw_line in text.lines().take(24) {
        let line = raw_line
            .trim()
            .trim_start_matches(['-', '*', '•', ' '])
            .trim_start_matches("**")
            .trim();
        let lower = line.to_ascii_lowercase();
        let status_val = line
            .strip_prefix("状态：")
            .or_else(|| line.strip_prefix("状态:"))
            .or_else(|| line.strip_prefix("当前状态："))
            .or_else(|| line.strip_prefix("当前状态:"))
            .or_else(|| line.strip_prefix("项目状态："))
            .or_else(|| line.strip_prefix("项目状态:"))
            .or_else(|| lower.strip_prefix("status:"));
        if let Some(val) = status_val {
            let v = val.trim().to_ascii_lowercase();
            if ["已结项", "已完成", "已归档", "已废弃", "已下线", "completed", "done", "archived"]
                .iter()
                .any(|kw| v.contains(kw))
            {
                return true;
            }
        }
    }
    false
}

fn find_prior_year_in_title(title: &str, current_year: i32) -> Option<i32> {
    let chars: Vec<char> = title.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    while i < len {
        if !chars[i].is_ascii_digit() || (i > 0 && chars[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        let mut run_end = i;
        while run_end < len && chars[run_end].is_ascii_digit() {
            run_end += 1;
        }
        if run_end - i == 4 {
            let mut val = 0i32;
            for &ch in &chars[i..run_end] {
                val = val * 10 + (ch as i32 - '0' as i32);
            }
            if (2020..current_year).contains(&val) {
                let mut pre = i;
                while pre > 0 && chars[pre - 1].is_whitespace() {
                    pre -= 1;
                }
                let mut suf = run_end;
                while suf < len && chars[suf].is_whitespace() {
                    suf += 1;
                }
                let preceded_by_id_or_money = pre > 0
                    && matches!(chars[pre - 1], '#' | '№' | '¥' | '￥' | '$');
                let followed_by_currency =
                    suf < len && matches!(chars[suf], '元' | '块' | '万');
                if !preceded_by_id_or_money && !followed_by_currency {
                    return Some(val);
                }
            }
        }
        i = run_end;
    }
    None
}

/// Precision Smart Archive detector (`GTFUNC-R17-06`):
/// NEVER triggers false positives on active recent documents merely discussing words like
/// `"已完成"` or `"建议归档"` in prose! Only suggests genuinely historical, explicitly legacy,
/// explicitly completed (todo/status line), or >60-day stale items.
fn detect_archive_signal(
    title: &str,
    text: &str,
    date_hint: Option<&str>,
    todo_done: bool,
    today: NaiveDate,
) -> Option<(String, String)> {
    let current_year = today.year();
    if todo_done {
        return Some((
            "已完成待办".into(),
            "该待办已标记完成，建议归档收纳以保持活跃清单清爽".into(),
        ));
    }

    let parsed_date = parse_naive_date(date_hint);
    let mut prior_year: Option<i32> = parsed_date
        .map(|d| d.year())
        .filter(|&y| (2000..current_year).contains(&y));

    if prior_year.is_none() && !parsed_date.is_some_and(|d| d.year() >= current_year) {
        prior_year = find_prior_year_in_title(title, current_year);
    }

    let has_legacy_title_marker = [
        "旧版",
        "历史归档",
        "已废弃",
        "已结项",
        "结项报告",
        "已下线",
        "已归档",
    ]
    .iter()
    .any(|kw| title.contains(kw));

    let has_completed_status = has_explicit_completed_status_line(text);

    match (prior_year, has_legacy_title_marker || has_completed_status) {
        (Some(y), true) => Some((
            format!("{y} 历史项目"),
            format!("标注为 {y} 年已结项/旧版内容，建议归档保存"),
        )),
        (Some(y), false) => Some((
            format!("{y} 历史记录"),
            format!("发生于历史年度（{y} 年），建议归档以聚焦当前工作"),
        )),
        (None, true) => Some((
            if has_legacy_title_marker {
                "历史归档/已结项".into()
            } else {
                "已结项/已完成".into()
            },
            if has_legacy_title_marker {
                "标题明确标注为旧版或已结项内容，建议归档收纳".into()
            } else {
                "状态字段明确标注为「已结项 / 已完成」，建议归档收纳".into()
            },
        )),
        (None, false) => {
            if let Some(d) = parsed_date
                && (today - d).num_days() > 60
            {
                return Some((
                    "历史沉淀 (>60天)".into(),
                    format!("发生于 {}（已超过 60 天），建议归档收纳以保持活跃工作区清爽", d.format("%Y-%m-%d")),
                ));
            }
            None
        }
    }
}

impl DesktopRoot {
    pub(crate) fn kb_archive_items_impl(
        &self,
        targets: &[KbArchiveTarget],
        bucket: Option<&str>,
        reason: Option<&str>,
    ) -> Result<KbArchiveMutationResult, UiError> {
        let bucket_label = bucket
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("手动归档");
        let reason_label = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("用户主动归档");
        let before_map = self.kb.list_archives().unwrap_or_default();
        let before: Vec<_> = targets
            .iter()
            .map(|t| (t.clone(), before_map.get(&(t.target_kind.clone(), t.target_id.clone())).cloned()))
            .collect();
        let affected = self
            .kb
            .set_archive(targets, true, Some(bucket_label), Some(reason_label))?;
        if affected > 0 {
            let after_map = self.kb.list_archives().unwrap_or_default();
            let after: Vec<_> = targets
                .iter()
                .filter_map(|t| after_map.get(&(t.target_kind.clone(), t.target_id.clone())).cloned().map(|a| (t.clone(), a)))
                .collect();
            self.record_kb_undo(
                format!("归档 {affected} 项内容"),
                crate::kb_undo::KbUndoOp::SetArchive { before, after },
            );
        }
        Ok(KbArchiveMutationResult {
            archived: true,
            affected,
            archive_bucket: Some(bucket_label.to_owned()),
        })
    }

    pub(crate) fn kb_unarchive_items_impl(
        &self,
        targets: &[KbArchiveTarget],
    ) -> Result<KbArchiveMutationResult, UiError> {
        let before_map = self.kb.list_archives().unwrap_or_default();
        let before: Vec<_> = targets
            .iter()
            .map(|t| (t.clone(), before_map.get(&(t.target_kind.clone(), t.target_id.clone())).cloned()))
            .collect();
        let affected = self.kb.set_archive(targets, false, None, None)?;
        if affected > 0 {
            let after_map = self.kb.list_archives().unwrap_or_default();
            let after: Vec<_> = targets
                .iter()
                .filter_map(|t| after_map.get(&(t.target_kind.clone(), t.target_id.clone())).cloned().map(|a| (t.clone(), a)))
                .collect();
            self.record_kb_undo(
                format!("取消归档 {affected} 项内容"),
                crate::kb_undo::KbUndoOp::SetArchive { before, after },
            );
        }
        Ok(KbArchiveMutationResult {
            archived: false,
            affected,
            archive_bucket: None,
        })
    }

    pub(crate) fn kb_suggest_smart_archive_impl(&self) -> Result<Vec<KbArchiveSuggestion>, UiError> {
        self.sync_imported_doc_timeline_entries();
        let today = chrono::Utc::now()
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .date_naive();
        let graph = self.kb_list_graph_impl(&KbGraphQuery {
            archive_mode: KbArchiveMode::Active,
            include_unverified: Some(true),
            ..Default::default()
        })?;
        let timeline = self.kb_query_timeline_impl(&KbTimelineQuery {
            archive_mode: KbArchiveMode::Active,
            ..Default::default()
        })?;
        let doc_info: BTreeMap<String, (Option<String>, String)> = self
            .readable_imported_docs()
            .into_iter()
            .map(|(src, name, body)| {
                let meta = extract_doc_business_meta(&name, &body);
                (
                    format!("source:{}", src.idempotency_key()),
                    (meta.occurred_date, body),
                )
            })
            .collect();

        let mut suggestions = Vec::new();
        let mut seen = BTreeSet::new();

        for node in &graph.nodes {
            if node.archived || matches!(node.kind.as_str(), "person") {
                continue;
            }
            let (doc_date, doc_body) = doc_info
                .get(&node.id)
                .map(|(d, b)| (d.as_deref(), b.as_str()))
                .unwrap_or((None, ""));
            let effective_date = doc_date.or(node.time_label.as_deref());
            let combined_summary = if doc_body.is_empty() {
                node.summary.as_str()
            } else {
                doc_body
            };
            if let Some((bucket, reason)) = detect_archive_signal(
                &node.label,
                combined_summary,
                effective_date,
                false,
                today,
            ) {
                if seen.insert(("node".to_owned(), node.id.clone())) {
                    suggestions.push(KbArchiveSuggestion {
                        target_kind: "node".into(),
                        target_id: node.id.clone(),
                        title: node.label.clone(),
                        occurred_date: effective_date.map(str::to_owned),
                        reason,
                        archive_bucket: bucket,
                    });
                }
            }
        }

        for entry in &timeline.items {
            if entry.archived {
                continue;
            }
            let todo_done = entry.todo_status.as_deref() == Some("done");
            if let Some((bucket, reason)) = detect_archive_signal(
                &entry.title,
                &entry.body,
                Some(&entry.occurred_date),
                todo_done,
                today,
            ) {
                let id_str = entry.id.to_string();
                if seen.insert(("timeline".to_owned(), id_str.clone())) {
                    suggestions.push(KbArchiveSuggestion {
                        target_kind: "timeline".into(),
                        target_id: id_str,
                        title: entry.title.clone(),
                        occurred_date: Some(entry.occurred_date.clone()),
                        reason,
                        archive_bucket: bucket,
                    });
                }
            }
        }
        Ok(suggestions)
    }

    pub(crate) fn kb_apply_smart_archive_impl(
        &self,
        targets: &[KbArchiveTarget],
        bucket: Option<&str>,
        reason: Option<&str>,
    ) -> Result<KbArchiveMutationResult, UiError> {
        let suggestions = self.kb_suggest_smart_archive_impl().unwrap_or_default();
        let by_key: BTreeMap<(String, String), KbArchiveSuggestion> = suggestions
            .into_iter()
            .map(|s| ((s.target_kind.clone(), s.target_id.clone()), s))
            .collect();
        let before_map = self.kb.list_archives().unwrap_or_default();
        let before: Vec<_> = targets
            .iter()
            .map(|t| (t.clone(), before_map.get(&(t.target_kind.clone(), t.target_id.clone())).cloned()))
            .collect();
        let mut total = 0u32;
        let mut chosen_bucket = bucket.map(str::to_owned);
        for t in targets {
            let sug = by_key.get(&(t.target_kind.clone(), t.target_id.clone()));
            let b = bucket
                .or_else(|| sug.map(|s| s.archive_bucket.as_str()))
                .unwrap_or("智能归档");
            let r = reason
                .or_else(|| sug.map(|s| s.reason.as_str()))
                .unwrap_or("智能归档推荐");
            if chosen_bucket.is_none() {
                chosen_bucket = Some(b.to_owned());
            }
            total += self
                .kb
                .set_archive(std::slice::from_ref(t), true, Some(b), Some(r))?;
        }
        if total > 0 {
            let after_map = self.kb.list_archives().unwrap_or_default();
            let after: Vec<_> = targets
                .iter()
                .filter_map(|t| after_map.get(&(t.target_kind.clone(), t.target_id.clone())).cloned().map(|a| (t.clone(), a)))
                .collect();
            self.record_kb_undo(
                format!("智能归档 {total} 项内容"),
                crate::kb_undo::KbUndoOp::SetArchive { before, after },
            );
        }
        Ok(KbArchiveMutationResult {
            archived: true,
            affected: total,
            archive_bucket: chosen_bucket,
        })
    }

    pub(crate) fn kb_export_knowledge_impl(
        &self,
        scope: &str,
        format: &str,
        archive_mode: KbArchiveMode,
        project_id: Option<&str>,
        target_path: Option<&str>,
    ) -> Result<KbExportResult, UiError> {
        let fmt = format.trim().to_ascii_lowercase();
        if !matches!(fmt.as_str(), "markdown" | "md" | "json") {
            return Err(error("invalid_export_format", "仅支持导出 Markdown 或 JSON 格式。"));
        }
        let include_graph = matches!(scope, "all" | "graph" | "project");
        let include_timeline = matches!(scope, "all" | "timeline" | "project");

        let graph = if include_graph {
            Some(self.kb_list_graph_impl(&KbGraphQuery {
                archive_mode,
                project_id: project_id.map(str::to_owned),
                include_unverified: Some(true),
                ..Default::default()
            })?)
        } else {
            None
        };
        let timeline = if include_timeline {
            Some(self.kb_query_timeline_impl(&KbTimelineQuery {
                archive_mode,
                project_id: project_id.map(str::to_owned),
                ..Default::default()
            })?)
        } else {
            None
        };

        let node_count = graph.as_ref().map_or(0, |g| g.nodes.len() as u32);
        let timeline_count = timeline.as_ref().map_or(0, |t| t.items.len() as u32);
        let date_stamp = chrono::Utc::now()
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y%m%d-%H%M")
            .to_string();

        let (norm_fmt, ext, content) = if fmt == "json" {
            let bundle = serde_json::json!({
                "schema_version": 1,
                "exported_at": chrono::Utc::now().to_rfc3339(),
                "scope": scope,
                "archive_mode": archive_mode,
                "project_id": project_id,
                "graph": graph,
                "timeline": timeline,
            });
            let json_str = serde_json::to_string_pretty(&bundle)
                .map_err(|_| error("export_failed", "序列化知识库 JSON 失败。"))?;
            ("json".to_owned(), "json", json_str)
        } else {
            let scope_label = match scope {
                "all" => "全部知识库（图谱 + 时间线）",
                "graph" => "仅知识图谱（节点与关系）",
                "timeline" => "仅时间线记录",
                "project" => "按单个项目导出",
                _ => scope,
            };
            let mut md = String::new();
            md.push_str("# 织记知识库导出简报\n\n");
            md.push_str(&format!(
                "- 导出时间：{}\n- 导出范围：{}\n- 节点数：{} · 时间线记录数：{}\n\n",
                chrono::Utc::now()
                    .with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d %H:%M"),
                scope_label,
                node_count,
                timeline_count
            ));
            if let Some(g) = &graph {
                let by_kind = |k: &str| {
                    g.nodes
                        .iter()
                        .filter(|n| n.kind == k)
                        .collect::<Vec<_>>()
                };
                for (heading, kind) in [
                    ("项目", "project"),
                    ("人物", "person"),
                    ("关键决策", "decision"),
                    ("主题与备忘", "topic"),
                    ("手动笔记", "note"),
                    ("关联资料文档", "document"),
                ] {
                    let group = by_kind(kind);
                    if group.is_empty() {
                        continue;
                    }
                    md.push_str(&format!("## {heading}（{}）\n\n", group.len()));
                    for n in group {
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
                if !g.edges.is_empty() {
                    let labels: BTreeMap<&str, &str> = g
                        .nodes
                        .iter()
                        .map(|n| (n.id.as_str(), n.label.as_str()))
                        .collect();
                    md.push_str(&format!("## 知识关系（{}）\n\n", g.edges.len()));
                    for e in g.edges.iter().take(200) {
                        let f = labels.get(e.from.as_str()).copied().unwrap_or(&e.from);
                        let t = labels.get(e.to.as_str()).copied().unwrap_or(&e.to);
                        md.push_str(&format!("- {} —[{}]→ {}\n", f, e.relation_label, t));
                    }
                    md.push('\n');
                }
            }
            if let Some(t) = &timeline
                && !t.items.is_empty()
            {
                md.push_str(&format!("## 时间线工作记录（{}）\n\n", t.items.len()));
                for item in &t.items {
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
            ("markdown".to_owned(), "md", md)
        };

        let filename = format!("memoweave-kb-{scope}-{date_stamp}.{ext}");
        let saved_path = if let Some(raw_path) = target_path.map(str::trim).filter(|s| !s.is_empty()) {
            let p = Path::new(raw_path);
            let final_path = if p.is_dir() {
                p.join(&filename)
            } else {
                p.to_path_buf()
            };
            if let Some(parent) = final_path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|_| error("export_write_failed", "无法创建导出目标目录。"))?;
            }
            std::fs::write(&final_path, content.as_bytes())
                .map_err(|_| error("export_write_failed", "写入导出文件失败。"))?;
            Some(final_path.to_string_lossy().into_owned())
        } else {
            None
        };

        Ok(KbExportResult {
            format: norm_fmt,
            filename,
            content,
            saved_path,
            node_count,
            timeline_count,
        })
    }
}

#[cfg(test)]
mod r44_02_utf8_date_tests {
    use super::*;

    #[test]
    fn r44_02_parse_naive_date_handles_multibyte_chinese_without_panic() {
        // Multi-byte UTF-8 Chinese strings where byte index 10 splits a 3-byte char!
        assert_eq!(parse_naive_date(Some("旧版项目状态说明")), None);
        assert_eq!(parse_naive_date(Some("第三季度专项计划")), None);
        assert_eq!(parse_naive_date(Some("今年重点跟进事项")), None);
        assert_eq!(parse_naive_date(Some("")), None);
        assert_eq!(parse_naive_date(None), None);
        // Valid ISO dates (both bare and with trailing Chinese text) still parse cleanly
        assert_eq!(
            parse_naive_date(Some("2025-11-08")),
            NaiveDate::from_ymd_opt(2025, 11, 8)
        );
        assert_eq!(
            parse_naive_date(Some("  2025-11-08 项目复盘会")),
            NaiveDate::from_ymd_opt(2025, 11, 8)
        );
        // detect_archive_signal must also handle multi-byte non-date hints safely
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let sig = detect_archive_signal(
            "旧版项目状态说明",
            "正文内容",
            Some("旧版项目状态说明"),
            false,
            today,
        );
        assert!(sig.is_some());
        let active_sig = detect_archive_signal(
            "第三季度专项计划",
            "正在推进中",
            Some("第三季度专项计划"),
            false,
            today,
        );
        assert!(active_sig.is_none());
    }

    #[test]
    fn p1_22_detect_archive_signal_guards_current_year_dates_and_non_year_digit_runs() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        // Current-year dated doc referencing prior year in title must NOT be flagged as 2024 history.
        assert_eq!(
            detect_archive_signal(
                "2024与2026年度对比分析",
                "本季度推进中",
                Some("2026-12-18"),
                false,
                today,
            ),
            None
        );
        // Longer digit runs containing 2024/2025 must NOT be falsely flagged!
        assert_eq!(
            detect_archive_signal("订单 #202488 异常排查", "跟进中", None, false, today),
            None
        );
        assert_eq!(
            detect_archive_signal("金额 20250 元报销单", "审批中", None, false, today),
            None
        );
        // Genuine prior-year undated doc IS still detected cleanly.
        let sig = detect_archive_signal("2024年预算复盘", "历史总结", None, false, today);
        assert_eq!(sig.map(|(b, _)| b), Some("2024 历史记录".into()));
    }

    #[test]
    fn kb_export_markdown_localizes_scope_and_preserves_json_enum() {
        use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};
        use memoweave_domain::RunId;

        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let ask = |action: DesktopAction| {
            root.handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action,
            })
        };
        let DesktopView::MemorySettings { settings } =
            ask(DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!("memory settings")
        };
        ask(DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        })
        .unwrap();

        for (scope, expected_zh) in [
            ("all", "全部知识库（图谱 + 时间线）"),
            ("graph", "仅知识图谱（节点与关系）"),
            ("timeline", "仅时间线记录"),
            ("project", "按单个项目导出"),
        ] {
            let md_res = root
                .kb_export_knowledge_impl(scope, "markdown", KbArchiveMode::Active, None, None)
                .expect("markdown export should succeed");
            assert!(
                md_res.content.contains(&format!("- 导出范围：{expected_zh}")),
                "Expected localized scope label `{expected_zh}` for `{scope}`, got:\n{}",
                md_res.content
            );
            assert!(
                !md_res.content.contains(&format!("- 导出范围：{scope}\n")),
                "Raw scope enum `{scope}` must not appear in Markdown header"
            );
        }

        let json_res = root
            .kb_export_knowledge_impl("all", "json", KbArchiveMode::Active, None, None)
            .expect("json export should succeed");
        let parsed: serde_json::Value = serde_json::from_str(&json_res.content).unwrap();
        assert_eq!(parsed["scope"], "all");
    }
}
