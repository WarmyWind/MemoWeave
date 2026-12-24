//! Track 23C: Scheduled proactive Daily / Weekly Work Briefings (`KBG/8`).
use crate::{
    desktop_root::{DesktopRoot, kb_grooming::extract_json_object},
    kb_store::{KbStore, now_ms},
    perception_policy::parse_hm,
};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, NaiveDate, Utc};
use memoweave_desktop::{
    BriefingSettings, DesktopView, KbArchiveMode, KbTimelineEntry, KbTimelineQuery, UiError,
    WorkBriefing, error,
};
use memoweave_domain::{EntityId, RunId};
use memoweave_storage::rusqlite;
use std::{
    collections::BTreeSet,
    sync::{Arc, Condvar, Mutex, Weak},
    thread::{self, JoinHandle},
    time::Duration,
};

fn briefing_err() -> UiError {
    error("work_briefing_unavailable", "工作简报服务暂时不可用，请稍后重试。")
}

pub(crate) fn period_label_for(kind: &str, now: DateTime<Utc>) -> String {
    let local = now.with_timezone(&chrono_tz::Asia::Shanghai);
    if kind == "weekly" {
        let iw = local.iso_week();
        format!("{}-W{:02}", iw.year(), iw.week())
    } else {
        local.format("%Y-%m-%d").to_string()
    }
}

pub(crate) fn extract_upcoming_dates(
    text: &str,
    today: NaiveDate,
    horizon_days: i64,
) -> Vec<NaiveDate> {
    let bytes = text.as_bytes();
    let max_day = today + ChronoDuration::days(horizon_days.max(0));
    let mut found = BTreeSet::new();
    let mut i = 0usize;
    while i + 10 <= bytes.len() {
        let ok = bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && bytes[i + 4] == b'-'
            && bytes[i + 5..i + 7].iter().all(u8::is_ascii_digit)
            && bytes[i + 7] == b'-'
            && bytes[i + 8..i + 10].iter().all(u8::is_ascii_digit)
            && (i == 0 || !bytes[i - 1].is_ascii_digit())
            && (i + 10 == bytes.len() || !bytes[i + 10].is_ascii_digit());
        if ok {
            if let Ok(s) = std::str::from_utf8(&bytes[i..i + 10])
                && let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d")
                && d >= today
                && d <= max_day
            {
                found.insert(d);
            }
            i += 10;
        } else {
            i += 1;
        }
    }
    found.into_iter().collect()
}

fn validate_briefing_settings(mut s: BriefingSettings) -> Result<BriefingSettings, UiError> {
    if parse_hm(&s.daily_hm).is_none() || parse_hm(&s.weekly_hm).is_none() {
        return Err(error("invalid_request", "请使用 HH:mm 格式设置简报生成时间。"));
    }
    if !(1..=7).contains(&s.weekly_weekday) {
        return Err(error("invalid_request", "周报星期必须在 1（周一）至 7（周日）之间。"));
    }
    s.updated_at_ms = now_ms();
    Ok(s)
}

fn decode_briefing_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<WorkBriefing> {
    Ok(WorkBriefing {
        id: r.get(0)?,
        kind: r.get(1)?,
        period_label: r.get(2)?,
        title: r.get(3)?,
        summary_md: r.get(4)?,
        progress_items: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
        open_todos: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
        conflicts: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
        deadlines: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
        refined_by_ai: r.get::<_, i32>(9)? != 0,
        dismissed: r.get::<_, i32>(10)? != 0,
        created_at_ms: r.get(11)?,
    })
}

const BRIEFING_COLS: &str = "id,kind,period_label,title,summary_md,progress_items_json,open_todos_json,conflicts_json,deadlines_json,refined_by_ai,dismissed,created_at_ms";

impl KbStore {
    pub(crate) fn get_briefing_settings(&self) -> Result<BriefingSettings, UiError> {
        let row = self
            .storage_reader()
            .query(|db| {
                Ok(db
                    .query_row(
                        "SELECT daily_enabled,daily_hm,weekly_enabled,weekly_weekday,weekly_hm,updated_at_ms FROM kbg_briefing_settings WHERE id=1",
                        [],
                        |r| {
                            Ok(BriefingSettings {
                                daily_enabled: r.get::<_, i32>(0)? != 0,
                                daily_hm: r.get(1)?,
                                weekly_enabled: r.get::<_, i32>(2)? != 0,
                                weekly_weekday: r.get::<_, i64>(3)?.clamp(1, 7) as u8,
                                weekly_hm: r.get(4)?,
                                updated_at_ms: r.get(5)?,
                            })
                        },
                    )
                    .ok())
            })
            .map_err(|_| briefing_err())?;
        Ok(row.unwrap_or_default())
    }

    pub(crate) fn save_briefing_settings(
        &self,
        input: BriefingSettings,
    ) -> Result<BriefingSettings, UiError> {
        let s = validate_briefing_settings(input)?;
        self.commit_kbg("save_briefing_settings", &s, |tx| {
            tx.execute(
                "INSERT INTO kbg_briefing_settings(id,daily_enabled,daily_hm,weekly_enabled,weekly_weekday,weekly_hm,updated_at_ms)
                 VALUES(1,?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET daily_enabled=excluded.daily_enabled,daily_hm=excluded.daily_hm,weekly_enabled=excluded.weekly_enabled,weekly_weekday=excluded.weekly_weekday,weekly_hm=excluded.weekly_hm,updated_at_ms=excluded.updated_at_ms",
                rusqlite::params![
                    i32::from(s.daily_enabled),
                    s.daily_hm,
                    i32::from(s.weekly_enabled),
                    i64::from(s.weekly_weekday),
                    s.weekly_hm,
                    s.updated_at_ms,
                ],
            )?;
            Ok(serde_json::json!({"updated_at_ms": s.updated_at_ms}))
        })?;
        Ok(s)
    }

    pub(crate) fn list_work_briefings(
        &self,
        include_dismissed: bool,
    ) -> Result<Vec<WorkBriefing>, UiError> {
        let sql = if include_dismissed {
            format!("SELECT {BRIEFING_COLS} FROM kbg_work_briefings ORDER BY created_at_ms DESC LIMIT 64")
        } else {
            format!("SELECT {BRIEFING_COLS} FROM kbg_work_briefings WHERE dismissed=0 ORDER BY created_at_ms DESC LIMIT 64")
        };
        self.storage_reader()
            .query(|db| db.query_map(&sql, [], decode_briefing_row))
            .map_err(|_| briefing_err())
    }

    pub(crate) fn get_work_briefing(&self, id: &str) -> Result<Option<WorkBriefing>, UiError> {
        let sql = format!("SELECT {BRIEFING_COLS} FROM kbg_work_briefings WHERE id=?1");
        self.storage_reader()
            .query(|db| Ok(db.query_row(&sql, [id], decode_briefing_row).ok()))
            .map_err(|_| briefing_err())
    }

    pub(crate) fn get_work_briefing_by_period(
        &self,
        kind: &str,
        period_label: &str,
    ) -> Result<Option<WorkBriefing>, UiError> {
        let sql = format!(
            "SELECT {BRIEFING_COLS} FROM kbg_work_briefings WHERE kind=?1 AND period_label=?2"
        );
        self.storage_reader()
            .query(|db| {
                Ok(db
                    .query_row(&sql, rusqlite::params![kind, period_label], decode_briefing_row)
                    .ok())
            })
            .map_err(|_| briefing_err())
    }

    pub(crate) fn insert_work_briefing_if_absent(
        &self,
        b: &WorkBriefing,
    ) -> Result<(WorkBriefing, bool), UiError> {
        if let Some(existing) = self.get_work_briefing_by_period(&b.kind, &b.period_label)? {
            return Ok((existing, false));
        }
        let pj = serde_json::to_string(&b.progress_items).unwrap_or_else(|_| "[]".into());
        let tj = serde_json::to_string(&b.open_todos).unwrap_or_else(|_| "[]".into());
        let cj = serde_json::to_string(&b.conflicts).unwrap_or_else(|_| "[]".into());
        let dj = serde_json::to_string(&b.deadlines).unwrap_or_else(|_| "[]".into());
        self.commit_kbg("insert_work_briefing", &(&b.id, &b.kind, &b.period_label), |tx| {
            tx.execute(
                "INSERT OR IGNORE INTO kbg_work_briefings(id,kind,period_label,title,summary_md,progress_items_json,open_todos_json,conflicts_json,deadlines_json,refined_by_ai,dismissed,created_at_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                rusqlite::params![
                    b.id, b.kind, b.period_label, b.title, b.summary_md,
                    pj, tj, cj, dj, i32::from(b.refined_by_ai), i32::from(b.dismissed), b.created_at_ms,
                ],
            )?;
            Ok(serde_json::json!({"id": b.id}))
        })?;
        if let Some(saved) = self.get_work_briefing_by_period(&b.kind, &b.period_label)? {
            let created = saved.id == b.id;
            return Ok((saved, created));
        }
        Ok((b.clone(), true))
    }

    pub(crate) fn update_work_briefing_refinement(
        &self,
        id: &str,
        title: &str,
        summary_md: &str,
        refined_by_ai: bool,
    ) -> Result<(), UiError> {
        self.commit_kbg("refine_work_briefing", &(id, refined_by_ai), |tx| {
            tx.execute(
                "UPDATE kbg_work_briefings SET title=?2, summary_md=?3, refined_by_ai=?4 WHERE id=?1",
                rusqlite::params![id, title, summary_md, i32::from(refined_by_ai)],
            )?;
            Ok(serde_json::json!({"id": id}))
        })?;
        Ok(())
    }

    pub(crate) fn dismiss_work_briefing(&self, id: &str) -> Result<u32, UiError> {
        self.commit_kbg("dismiss_work_briefing", &id, |tx| {
            tx.execute(
                "UPDATE kbg_work_briefings SET dismissed=1 WHERE id=?1",
                [id],
            )?;
            Ok(serde_json::json!({"id": id}))
        })?;
        let pending = self
            .storage_reader()
            .query(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM kbg_work_briefings WHERE dismissed=0",
                    [],
                    |r| r.get::<_, i64>(0),
                )
            })
            .unwrap_or(0);
        Ok(pending.max(0) as u32)
    }
}

fn build_briefing_markdown(
    title: &str,
    progress: &[String],
    todos: &[String],
    conflicts: &[String],
    deadlines: &[String],
) -> String {
    let mut md = format!("# {title}\n");
    let push_sec = |out: &mut String, heading: &str, items: &[String], empty_hint: &str| {
        out.push_str(&format!("\n## {heading}\n"));
        if items.is_empty() {
            out.push_str(&format!("- {empty_hint}\n"));
        } else {
            for it in items {
                out.push_str(&format!("- {it}\n"));
            }
        }
    };
    push_sec(&mut md, "近期工作进展", progress, "本周期暂无新增进展记录。");
    push_sec(&mut md, "未完成待办", todos, "当前无未完成待办。");
    push_sec(&mut md, "待核对冲突与治理建议", conflicts, "暂无待处理的知识冲突。");
    push_sec(&mut md, "未来 30 天重要节点 / 截止日期", deadlines, "未来 30 天内暂无显式日期节点。");
    md
}

impl DesktopRoot {
    pub(crate) fn get_briefing_settings_impl(&self) -> Result<BriefingSettings, UiError> {
        self.kb_store_ref().get_briefing_settings()
    }

    pub(crate) fn save_briefing_settings_impl(
        &self,
        settings: BriefingSettings,
    ) -> Result<BriefingSettings, UiError> {
        self.kb_store_ref().save_briefing_settings(settings)
    }

    pub(crate) fn list_work_briefings_impl(
        &self,
        include_dismissed: bool,
    ) -> Result<Vec<WorkBriefing>, UiError> {
        self.kb_store_ref().list_work_briefings(include_dismissed)
    }

    pub(crate) fn generate_work_briefing_impl(
        &self,
        kind: &str,
    ) -> Result<(WorkBriefing, bool), UiError> {
        self.generate_work_briefing_at(kind, Utc::now())
    }

    pub(crate) fn generate_work_briefing_at(
        &self,
        kind: &str,
        now: DateTime<Utc>,
    ) -> Result<(WorkBriefing, bool), UiError> {
        let kind = match kind.trim() {
            "daily" => "daily",
            "weekly" => "weekly",
            _ => return Err(error("invalid_request", "仅支持 daily 或 weekly 简报类型。")),
        };
        let period_label = period_label_for(kind, now);
        let kb = self.kb_store_ref();
        if let Some(existing) = kb.get_work_briefing_by_period(kind, &period_label)? {
            return Ok((existing, false));
        }
        let local = now.with_timezone(&chrono_tz::Asia::Shanghai);
        let today = local.date_naive();
        let window_start = if kind == "weekly" {
            today - ChronoDuration::days(6)
        } else {
            today
        };
        let start_str = window_start.format("%Y-%m-%d").to_string();
        let end_str = today.format("%Y-%m-%d").to_string();
        let archives = kb.list_archives().unwrap_or_default();
        self.sync_imported_doc_timeline_entries();
        let all_stored = kb.list_timeline_entries(true).unwrap_or_default();
        let deleted_ids: BTreeSet<EntityId> = all_stored
            .iter()
            .filter(|e| e.deleted || e.entry_type == "tombstone")
            .map(|e| e.id)
            .collect();
        let active_entries: Vec<KbTimelineEntry> = match self.kb_query_timeline_impl(&KbTimelineQuery {
            archive_mode: KbArchiveMode::Active,
            ..Default::default()
        }) {
            Ok(snap) => snap.items,
            Err(_) => all_stored
                .iter()
                .filter(|e| {
                    !e.deleted
                        && e.entry_type != "tombstone"
                        && !archives
                            .get(&("timeline".into(), e.id.to_string()))
                            .is_some_and(|a| a.archived)
                })
                .map(|e| KbTimelineEntry {
                    id: e.id,
                    entry_type: e.entry_type.clone(),
                    source_type: e.source_type.clone(),
                    title: e.title.clone(),
                    body: e.body.clone(),
                    occurred_date: e.occurred_date.clone(),
                    occurred_time: e.occurred_time.clone(),
                    tags: e.tags.clone(),
                    project_id: e.project_id.clone(),
                    project_label: None,
                    person_ids: e.person_ids.clone(),
                    person_labels: Vec::new(),
                    todo_status: e.todo_status.clone(),
                    archived: false,
                    archived_at: None,
                    archive_bucket: None,
                    archive_reason: None,
                    source_ref: e.source_ref.clone(),
                    source_label: e.source_label.clone(),
                    editable: true,
                    deletable: true,
                    keyframe_path: None,
                    visual_summary: None,
                    visual_status: None,
                    visual_model: None,
                })
                .collect(),
        };

        let in_window_doc_sources: BTreeSet<String> = active_entries
            .iter()
            .filter(|e| {
                e.entry_type == "import_doc"
                    && e.occurred_date.as_str() >= start_str.as_str()
                    && e.occurred_date.as_str() <= end_str.as_str()
            })
            .filter_map(|e| e.source_ref.as_ref().map(|sr| sr.idempotency_key()))
            .collect();

        let mut progress_items = Vec::new();
        let mut seen_entry_ids: BTreeSet<EntityId> = BTreeSet::new();
        let mut seen_progress: BTreeSet<(String, String)> = BTreeSet::new();
        let mut recent_todos: Vec<(String, String)> = Vec::new();
        let mut aging_todos: Vec<(String, String)> = Vec::new();
        let mut seen_todos = BTreeSet::new();
        let mut deadline_rows: Vec<(NaiveDate, String)> = Vec::new();
        let mut seen_deadlines = BTreeSet::new();

        for e in &active_entries {
            if e.archived || e.entry_type == "tombstone" || deleted_ids.contains(&e.id) {
                continue;
            }
            seen_entry_ids.insert(e.id);
            let entry_is_hist_tag = e.tags.iter().any(|t| crate::kb_context::is_historical_tag(t));
            let entry_age_days = NaiveDate::parse_from_str(e.occurred_date.trim(), "%Y-%m-%d")
                .ok()
                .map(|d| (today - d).num_days());
            let is_open_todo = (e.entry_type == "todo" || e.todo_status.as_deref() == Some("open"))
                && e.todo_status.as_deref() != Some("done");
            if is_open_todo {
                // Filter out historical-stage todos (>60d stale or explicitly tagged historical)
                // and prioritize recent active todos (<=45d) ahead of older aging todos.
                let is_stale_historical =
                    entry_is_hist_tag || entry_age_days.is_some_and(|days| days > 60);
                if !is_stale_historical {
                    let item: String = format!("{}（{}）", e.title.trim(), e.occurred_date)
                        .chars()
                        .take(160)
                        .collect();
                    if seen_todos.insert(item.to_lowercase()) {
                        if entry_age_days.is_some_and(|days| days > 45) {
                            aging_todos.push((e.occurred_date.clone(), item));
                        } else {
                            recent_todos.push((e.occurred_date.clone(), item));
                        }
                    }
                }
            } else {
                let in_window = e.occurred_date.as_str() >= start_str.as_str()
                    && e.occurred_date.as_str() <= end_str.as_str();
                if in_window && progress_items.len() < 12 {
                    // Avoid double-counting an import_batch when all of its visible docs already
                    // have richer business-dated import_doc entries inside the same briefing window.
                    let covered_by_import_docs = if e.entry_type == "import_batch" {
                        let batch_keys = self.import_batch_source_keys(e.id);
                        !batch_keys.is_empty()
                            && batch_keys.iter().all(|k| in_window_doc_sources.contains(k))
                    } else {
                        false
                    };
                    let dedupe_key = (e.occurred_date.clone(), e.title.trim().to_lowercase());
                    if !covered_by_import_docs && seen_progress.insert(dedupe_key) {
                        let snippet: String = e.body.trim().replace('\n', " ").chars().take(80).collect();
                        let line = if snippet.is_empty() {
                            format!("[{}] {}", e.occurred_date, e.title.trim())
                        } else {
                            format!("[{}] {} — {}", e.occurred_date, e.title.trim(), snippet)
                        };
                        progress_items.push(line);
                    }
                }
            }
            if !entry_is_hist_tag && !entry_age_days.is_some_and(|days| days > 60) {
                for d in extract_upcoming_dates(&format!("{} {}", e.title, e.body), today, 30) {
                    let lbl = format!("{} · {}", d.format("%Y-%m-%d"), e.title.trim().chars().take(80).collect::<String>());
                    if seen_deadlines.insert(lbl.to_lowercase()) {
                        deadline_rows.push((d, lbl));
                    }
                }
            }
        }
        recent_todos.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        aging_todos.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let open_todos: Vec<String> = recent_todos
            .into_iter()
            .chain(aging_todos)
            .take(12)
            .map(|(_, s)| s)
            .collect();

        // Also merge active memory/outcome work-timeline events within the briefing date range.
        let mut seen_outcome_actions: BTreeSet<RunId> = BTreeSet::new();
        for (ev_id, logical_action, occ_date, ev_title, ev_body) in
            self.outcome_timeline_items_in_window(window_start, today, now)
        {
            if deleted_ids.contains(&ev_id)
                || seen_entry_ids.contains(&ev_id)
                || !seen_outcome_actions.insert(logical_action)
                || archives
                    .get(&("timeline".into(), ev_id.to_string()))
                    .is_some_and(|a| a.archived)
            {
                continue;
            }
            let dedupe_key = (occ_date.clone(), ev_title.trim().to_lowercase());
            if progress_items.len() < 12 && seen_progress.insert(dedupe_key) {
                let snippet: String = ev_body.trim().replace('\n', " ").chars().take(80).collect();
                let line = if snippet.is_empty() {
                    format!("[{}] {}", occ_date, ev_title.trim())
                } else {
                    format!("[{}] {} — {}", occ_date, ev_title.trim(), snippet)
                };
                progress_items.push(line);
            }
            for d in extract_upcoming_dates(&format!("{ev_title} {ev_body}"), today, 30) {
                let lbl = format!("{} · {}", d.format("%Y-%m-%d"), ev_title.trim().chars().take(80).collect::<String>());
                if seen_deadlines.insert(lbl.to_lowercase()) {
                    deadline_rows.push((d, lbl));
                }
            }
        }

        if let Ok(nodes) = kb.list_nodes(false) {
            let overrides = kb.list_overrides().unwrap_or_default();
            let now_ms_val = now.timestamp_millis();
            for n in &nodes {
                let ov = overrides.get(&n.id);
                if n.deleted
                    || ov.is_some_and(|o| o.deleted)
                    || archives.get(&("node".into(), n.id.clone())).is_some_and(|a| a.archived)
                {
                    continue;
                }
                let eff_tags = ov.and_then(|o| o.tags.as_deref()).unwrap_or(&n.tags);
                if crate::kb_context::node_is_historical(eff_tags, n.updated_ms, now_ms_val) {
                    continue;
                }
                let eff_title = ov.and_then(|o| o.title.as_deref()).unwrap_or(&n.title);
                let eff_summary = ov.and_then(|o| o.summary.as_deref()).unwrap_or(&n.summary);
                for d in extract_upcoming_dates(&format!("{eff_title} {eff_summary}"), today, 30) {
                    let lbl = format!("{} · {}", d.format("%Y-%m-%d"), eff_title.trim().chars().take(80).collect::<String>());
                    if seen_deadlines.insert(lbl.to_lowercase()) {
                        deadline_rows.push((d, lbl));
                    }
                }
            }
        }
        deadline_rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        let deadlines: Vec<String> = deadline_rows.into_iter().take(10).map(|(_, s)| s).collect();

        let conflicts: Vec<String> = self
            .list_kb_groom_proposals_impl(false)
            .map(|s| s.proposals)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.status == "pending")
            .take(10)
            .map(|p| {
                let s: String = format!("{}：{}", p.title.trim(), p.summary.trim())
                    .chars()
                    .take(180)
                    .collect();
                s
            })
            .collect();

        let title = if kind == "weekly" {
            format!("工作周报 · {period_label}")
        } else {
            format!("工作日报 · {period_label}")
        };
        let summary_md = build_briefing_markdown(&title, &progress_items, &open_todos, &conflicts, &deadlines);
        let draft = WorkBriefing {
            id: format!("wb-{}", RunId::new()),
            kind: kind.into(),
            period_label,
            title,
            summary_md,
            progress_items,
            open_todos,
            conflicts,
            deadlines,
            refined_by_ai: false,
            dismissed: false,
            created_at_ms: now.timestamp_millis(),
        };
        let (briefing, created) = kb.insert_work_briefing_if_absent(&draft)?;
        if created {
            self.notify_topics_changed(&["data", "notifications"]);
        }
        Ok((briefing, created))
    }

    pub(crate) fn refine_work_briefing_impl(&self, id: &str) -> Result<DesktopView, UiError> {
        self.refine_work_briefing_with_invoker(id, None)
    }

    pub(crate) fn refine_work_briefing_with_invoker(
        &self,
        id: &str,
        invoker: Option<&(dyn Fn(&str) -> Result<String, String> + '_)>,
    ) -> Result<DesktopView, UiError> {
        let kb = self.kb_store_ref();
        let mut briefing = kb
            .get_work_briefing(id.trim())?
            .ok_or_else(|| error("not_found", "未找到指定的工作简报。"))?;
        let prompt = format!(
            "你是织记（MemoWeave）只读工作简报润色助手。禁止调用任何工具或虚构事实。\n\
             请将下方工作简报整理为结构清晰、重点突出的中文 Markdown（保留全部真实数字、日期与待办）。\n\
             必须严格只输出一个 JSON 对象：{{\"title\": \"...\", \"summary_md\": \"...\"}}\n\n{}",
            briefing.summary_md
        );
        let model_res = match invoker {
            Some(f) => f(&prompt).map(|raw| (raw, "内置模型".to_owned())),
            None => self
                .complete_readonly_json_via_active_model(&prompt, Duration::from_secs(45))
                .map(|(raw, label, _)| (raw, label)),
        };
        let (used_ai, note) = match model_res.and_then(|(raw, label)| {
            let obj = extract_json_object(&raw).ok_or_else(|| "模型未返回有效 JSON".to_owned())?;
            let md = obj
                .get("summary_md")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "summary_md 为空".to_owned())?
                .chars()
                .take(8000)
                .collect::<String>();
            let t = obj
                .get("title")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(120).collect::<String>());
            Ok((t, md, label))
        }) {
            Ok((t, md, label)) => {
                if let Some(nt) = t {
                    briefing.title = nt;
                }
                briefing.summary_md = md;
                briefing.refined_by_ai = true;
                kb.update_work_briefing_refinement(&briefing.id, &briefing.title, &briefing.summary_md, true)?;
                self.notify_topics_changed(&["data"]);
                (true, format!("已通过 {label} 完成工作简报润色。"))
            }
            Err(reason) => (
                false,
                format!("已保留本机规则生成的结构化简报（AI 润色未启用或已自动回退：{reason}）。"),
            ),
        };
        Ok(DesktopView::WorkBriefingRefined { briefing, used_ai, note })
    }

    pub(crate) fn dismiss_work_briefing_impl(&self, id: &str) -> Result<u32, UiError> {
        let pending = self.kb_store_ref().dismiss_work_briefing(id.trim())?;
        self.notify_topics_changed(&["data", "notifications"]);
        Ok(pending)
    }
}

pub(crate) struct WorkBriefingScheduler {
    stop: Arc<(Mutex<bool>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl WorkBriefingScheduler {
    pub(crate) fn start(root: Weak<DesktopRoot>) -> Self {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let s = stop.clone();
        let worker = thread::Builder::new()
            .name("memoweave-briefing-scheduler".into())
            .spawn(move || {
                let tick = Duration::from_secs(60);
                loop {
                    {
                        let guard = s.0.lock().unwrap_or_else(|e| e.into_inner());
                        if *guard {
                            break;
                        }
                        let (g, _) = s.1.wait_timeout(guard, tick).unwrap_or_else(|e| e.into_inner());
                        if *g {
                            break;
                        }
                    }
                    let Some(owner) = root.upgrade() else {
                        break;
                    };
                    if owner.is_globally_stopped() {
                        continue;
                    }
                    let Ok(settings) = owner.get_briefing_settings_impl() else {
                        continue;
                    };
                    if !settings.daily_enabled && !settings.weekly_enabled {
                        continue;
                    }
                    let now_utc = Utc::now();
                    let local = now_utc.with_timezone(&chrono_tz::Asia::Shanghai);
                    let cur_time = local.time();
                    if settings.daily_enabled
                        && let Some(due) = parse_hm(&settings.daily_hm)
                        && cur_time >= due
                    {
                        let _ = owner.generate_work_briefing_at("daily", now_utc);
                    }
                    if settings.weekly_enabled
                        && local.weekday().number_from_monday() as u8 == settings.weekly_weekday
                        && let Some(due) = parse_hm(&settings.weekly_hm)
                        && cur_time >= due
                    {
                        let _ = owner.generate_work_briefing_at("weekly", now_utc);
                    }
                }
            })
            .ok();
        Self { stop, worker }
    }
}

impl Drop for WorkBriefingScheduler {
    fn drop(&mut self) {
        if let Ok(mut stopped) = self.stop.0.lock() {
            *stopped = true;
        }
        self.stop.1.notify_all();
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}
