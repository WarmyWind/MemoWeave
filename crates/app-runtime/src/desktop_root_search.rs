//! Quick search, excerpt centering, and work-stage labels.
use super::*;

/// Center an excerpt window around the first matched query occurrence, snapping to sentence/line boundaries.
fn centered_excerpt(text: &str, query: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.trim().to_owned();
    }
    let needle: String = query.trim().chars().flat_map(char::to_lowercase).collect();
    let hit_char = if !needle.is_empty() {
        let mut lower_text = String::with_capacity(text.len());
        let mut lower_byte_to_orig_char: Vec<(usize, usize)> = Vec::with_capacity(chars.len());
        for (orig_idx, &ch) in chars.iter().enumerate() {
            let start_byte = lower_text.len();
            for lc in ch.to_lowercase() {
                lower_text.push(lc);
            }
            lower_byte_to_orig_char.push((start_byte, orig_idx));
        }
        let map_lower_byte = |byte_idx: usize| -> usize {
            match lower_byte_to_orig_char.binary_search_by_key(&byte_idx, |&(b, _)| b) {
                Ok(i) => lower_byte_to_orig_char[i].1,
                Err(i) => i
                    .saturating_sub(1)
                    .min(chars.len().saturating_sub(1)),
            }
        };
        lower_text
            .find(&needle)
            .map(&map_lower_byte)
            .or_else(|| {
                needle
                    .split_whitespace()
                    .filter(|tok| tok.chars().count() >= 2)
                    .find_map(|tok| lower_text.find(tok).map(&map_lower_byte))
            })
    } else {
        None
    };
    let start = if let Some(pos) = hit_char {
        let pos = pos.min(chars.len());
        let raw_start = pos.saturating_sub(max_chars / 3).min(chars.len());
        if raw_start == 0 {
            0
        } else {
            let search_end = raw_start.saturating_add(36).min(pos).min(chars.len());
            (raw_start..search_end)
                .find(|&idx| {
                    matches!(
                        chars[idx],
                        '\n' | '。' | '！' | '？' | '；' | '.' | '!' | '?' | ';' | ' '
                    )
                })
                .map(|idx| (idx + 1).min(chars.len()))
                .unwrap_or(raw_start)
        }
    } else {
        0
    };
    let end = start.saturating_add(max_chars).min(chars.len());
    let start = start.min(end);
    let slice: String = chars[start..end].iter().collect();
    let trimmed = slice.trim();
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < chars.len() { "…" } else { "" };
    format!("{prefix}{trimmed}{suffix}")
}

impl DesktopRoot {
    pub(super) fn work_stage_label(stage: &memoweave_understanding::WorkStage) -> &'static str {
        use memoweave_understanding::WorkStage;
        match stage {
            WorkStage::Mentioned => "工作提及",
            WorkStage::Assigned => "任务交办",
            WorkStage::Planned => "工作计划",
            WorkStage::Viewed => "查看记录",
            WorkStage::Editing => "正在编辑",
            WorkStage::ContentsChanged => "内容更新",
            WorkStage::ArtifactAvailable => "产物就绪",
            WorkStage::DraftCreated => "已建草稿",
            WorkStage::SavedCopy => "草稿已保存",
            WorkStage::SubmissionAttempted => "尝试提交",
            WorkStage::SubmissionFailed => "提交未成功",
            WorkStage::Delivered => "已有交付回执",
            WorkStage::Accepted => "已验收",
            WorkStage::UnknownResult => "待核对结果",
            WorkStage::Cancelled => "已取消",
        }
    }

    pub(super) fn quick_search(&self, query: &str, limit: u32) -> Result<DesktopView, UiError> {
        let started = std::time::Instant::now();
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "请先在「设置 → 记忆与资料 → 工作记忆与备份清理」中开启工作记忆。",
            ));
        }
        let stamp = self.profile.policy().cache_stamp().map_err(|_| unavailable())?;
        if stamp.epochs.deletion != self.lifecycle.deletion_epoch() {
            return Err(unavailable());
        }
        let limit = limit.clamp(1, 30);
        let mark = now();
        let hybrid_query = memoweave_retrieval::hybrid::HybridQuery {
            operation_use_scope: None,
            input_use_scope: None,
            lexical: memoweave_retrieval::fulltext::FulltextQuery {
                query: memoweave_retrieval::QuerySpec {
                    schema_version: 1,
                    query_id: RunId::new(),
                    revision: 1,
                    text: query.trim().into(),
                    event_refs: vec![],
                    project_hint: None,
                    period: None,
                    known_at: None,
                    use_scope: UseScope::LongTerm,
                },
                processing_epochs: stamp.epochs.clone(),
                limit,
            },
            valid_at: mark.clone(),
            known_at: mark,
            task_ids: vec![],
            object_ids: vec![],
            work_events: vec![],
            relation_hops: 1,
            query_source: None,
            ephemeral_query: false,
        };
        let profile = self.profile.clone();
        let expected = stamp.clone();
        let authority: crate::work_registry::WorkGate = Arc::new(move || {
            profile.memory_allowed(Stage::QueryDisplay)
                && profile.policy().cache_is_current(&expected)
        });
        let trimmed_query = query.trim();
        let lower_q = trimmed_query.to_ascii_lowercase();
        let looks_like_injection_or_gibberish = {
            let has_xss = lower_q.contains("<script") || lower_q.contains("</script");
            let has_sqli = lower_q.contains("' or 1=1")
                || lower_q.contains("\" or 1=1")
                || lower_q.contains("' or '1'='1")
                || lower_q.contains("or 1=1--")
                || lower_q.contains("1=1--")
                || lower_q.contains("';")
                || lower_q.contains("\";")
                || (lower_q.contains("drop table")
                    && (lower_q.contains(';') || lower_q.contains("--")))
                || (lower_q.contains("union select")
                    && (lower_q.contains('\'') || lower_q.contains("--")));
            let has_cjk = trimmed_query.chars().any(|c| (c as u32) >= 0x3400);
            let is_url_or_path = lower_q.contains("http://")
                || lower_q.contains("https://")
                || trimmed_query.contains(":\\")
                || trimmed_query.contains("\\\\")
                || trimmed_query.starts_with('/');
            let has_tech_symbol = lower_q.contains("c++")
                || lower_q.contains("c#")
                || lower_q.contains("f#")
                || lower_q.contains(".net")
                || lower_q.contains("g++");
            let total_chars = trimmed_query.chars().count().max(1);
            let symbol_chars = trimmed_query
                .chars()
                .filter(|c| {
                    c.is_ascii_punctuation()
                        || matches!(c, '<' | '>' | '=' | '+' | '%' | '^' | '&' | '*')
                })
                .count();
            let alnum_chars = trimmed_query
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .count();
            let pure_symbol_gibberish = !has_cjk
                && !is_url_or_path
                && !has_tech_symbol
                && total_chars >= 10
                && symbol_chars * 100 / total_chars >= 65
                && alnum_chars < 3;
            has_xss || has_sqli || pure_symbol_gibberish
        };
        let result = if looks_like_injection_or_gibberish {
            self.hybrid
                .search(&hybrid_query, None)
                .map_err(|_| unavailable())?
        } else {
            self.semantic
                .search_for_agent(&self.hybrid, &hybrid_query, stamp, authority)?
        };
        let semantic_available = self.semantic.is_indexed();
        let semantic_used = !looks_like_injection_or_gibberish
            && (semantic_available
                || result
                    .evidence
                    .iter()
                    .any(|e| e.retrievers.contains("semantic")));
        let mut source_events: std::collections::HashMap<SourceRef, EntityId> =
            std::collections::HashMap::new();
        for event in &result.events {
            for ev in &event.event.evidence {
                source_events
                    .entry(ev.reference.source.clone())
                    .or_insert(event.id);
            }
        }
        let missing_sources: std::collections::HashSet<SourceRef> = result
            .evidence
            .iter()
            .take(limit as usize)
            .map(|hit| hit.reference.source.clone())
            .filter(|src| !source_events.contains_key(src))
            .collect();
        for (src, event_id) in self.import_activities.event_map_for_sources(&missing_sources) {
            source_events.entry(src).or_insert(event_id);
        }
        let mut seen_sources = std::collections::HashSet::<SourceRef>::new();
        let mut seen_content = std::collections::HashSet::<(String, String)>::new();
        let mut evidence = Vec::new();
        let has_fulltext_hit = result
            .evidence
            .iter()
            .any(|h| h.retrievers.contains("fulltext"));
        for hit in result.evidence {
            if evidence.len() >= limit as usize {
                break;
            }
            let is_lexical = hit.retrievers.contains("fulltext")
                || hit.retrievers.contains("occurrence_text");
            if !is_lexical {
                // Enforce strict semantic relevance threshold & skip ultra-short ASR noise
                let min_score = if has_fulltext_hit { 0.56 } else { 0.54 };
                if hit.semantic_score.unwrap_or(0.0) < min_score {
                    continue;
                }
                let meaningful_chars = hit
                    .exact_text
                    .chars()
                    .filter(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !"。，、；：？！「」『』（）".contains(*c))
                    .count();
                if meaningful_chars < 8 {
                    continue;
                }
            }
            if !seen_sources.insert(hit.reference.source.clone()) {
                continue;
            }
            let source_info = self
                .modules
                .sources
                .current(&hit.reference.source, &UseScope::LongTerm)
                .ok();
            let source_label = source_info
                .as_ref()
                .map(|s| s.display_name.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "工作记录".into());
            if let Some(info) = &source_info
                && !seen_content.insert((source_label.clone(), info.content_sha256.clone()))
            {
                continue;
            }
            let occurred_at = source_info.map(|s| s.time.captured_at.utc.to_rfc3339());
            let excerpt = centered_excerpt(&hit.exact_text, trimmed_query, 360);
            let event_id = source_events.get(&hit.reference.source).copied();
            evidence.push(QuickSearchEvidence {
                source: hit.reference.source.clone(),
                source_label,
                exact_text: excerpt,
                retrievers: hit.retrievers.iter().cloned().collect(),
                score: hit.reciprocal_rank,
                event_id,
                occurred_at,
            });
        }
        let tasks = result
            .tasks
            .into_iter()
            .take(8)
            .map(|t| {
                let due_original = match &t.task.due {
                    memoweave_domain::calendar::CalendarResolution::Date { date, .. } => {
                        Some(date.to_string())
                    }
                    memoweave_domain::calendar::CalendarResolution::Range { start, end, .. } => {
                        Some(format!("{start} ~ {end}"))
                    }
                    memoweave_domain::calendar::CalendarResolution::Month {
                        year, month, ..
                    } => Some(format!("{year}-{month:02}")),
                    memoweave_domain::calendar::CalendarResolution::Unknown { .. } => None,
                };
                QuickSearchTask {
                    id: t.task.task_id,
                    title: t.task.title.clone(),
                    state: format!("{:?}", t.task.state).to_lowercase(),
                    due_original,
                }
            })
            .collect();
        let format_predicate = |pred: &str| -> String {
            match pred {
                "mention.organization" => "提及机构".into(),
                "mention.person" => "提及人物".into(),
                "mention.project" => "提及项目".into(),
                "mention.artifact" => "提及资料".into(),
                "budget" => "预算信息".into(),
                "constraint" => "条款与周期".into(),
                "definition" => "项目定义".into(),
                "statement" => "关键说明".into(),
                other => other.to_owned(),
            }
        };
        let format_field = |k: &str, v: &serde_json::Value| -> String {
            let s = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
            match k {
                "name" => s,
                "amount" | "budget" | "cost" => format!("金额：{s}"),
                "currency" => format!("币种：{s}"),
                "terms" => format!("约定：{s}"),
                "project_name" => format!("项目：{s}"),
                other => format!("{other}：{s}"),
            }
        };
        let facts = result
            .facts
            .into_iter()
            .filter_map(|group| {
                let fact = group.primary.as_ref()?;
                let summary = fact
                    .claim
                    .body
                    .fields
                    .iter()
                    .map(|(k, v)| format_field(k, v))
                    .collect::<Vec<_>>()
                    .join(" · ");
                Some(QuickSearchFact {
                    id: fact.claim.revision.entity_id,
                    predicate: format_predicate(&fact.claim.body.predicate),
                    summary,
                    state: if !group.conflicts.is_empty() {
                        "conflict"
                    } else if fact.claim.body.confirmed_by_user {
                        "user_confirmed"
                    } else {
                        "unconfirmed"
                    }
                    .into(),
                })
            })
            .take(8)
            .collect();
        let mut events: Vec<QuickSearchEvent> = result
            .events
            .into_iter()
            .take(8)
            .map(|e| QuickSearchEvent {
                id: e.id,
                title: Self::work_stage_label(&e.event.stage).into(),
                detail: e
                    .event
                    .evidence
                    .iter()
                    .filter_map(|ev| ev.exact_quote.clone())
                    .next()
                    .unwrap_or_default(),
                occurred_at: match &e.occurred {
                    OccurrenceTime::Known { at } => Some(at.utc.to_rfc3339()),
                    OccurrenceTime::Interval { range } => Some(range.start.utc.to_rfc3339()),
                    OccurrenceTime::Unknown { .. } => None,
                },
            })
            .collect();
        if !lower_q.is_empty() {
            let mut seen_event_ids: std::collections::BTreeSet<EntityId> =
                events.iter().map(|e| e.id).collect();
            // 1. Search persisted KB timeline entries (manual notes, curated digests, business-dated docs, mobile memos)
            if let Ok(kb_entries) = self.kb.list_timeline_entries(false) {
                let visuals = self.perception.list_event_visuals().unwrap_or_default();
                for entry in kb_entries {
                    if events.len() >= 14 {
                        break;
                    }
                    if entry.entry_type == "tombstone" || seen_event_ids.contains(&entry.id) {
                        continue;
                    }
                    let vis_summary = visuals
                        .get(&entry.id.to_string())
                        .and_then(|v| v.visual_summary.as_deref());
                    let title_hit = entry.title.to_ascii_lowercase().contains(&lower_q);
                    let body_hit = entry.body.to_ascii_lowercase().contains(&lower_q);
                    let tag_hit = entry
                        .tags
                        .iter()
                        .any(|t| t.to_ascii_lowercase().contains(&lower_q));
                    let vis_hit = vis_summary
                        .is_some_and(|s| s.to_lowercase().contains(&lower_q));
                    if title_hit || body_hit || tag_hit || vis_hit {
                        seen_event_ids.insert(entry.id);
                        let occurred_at =
                            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(entry.occurred_ms)
                                .map(|dt| dt.to_rfc3339());
                        let prefix = match entry.entry_type.as_str() {
                            "mobile_memo" => "手机同步备忘 · ",
                            "decision" => "决策 · ",
                            "milestone" => "里程碑 · ",
                            "todo" => "待办 · ",
                            "curated_digest" => "智能梳理 · ",
                            "import_doc" => "资料文档 · ",
                            _ => "",
                        };
                        let excerpt_src = if !body_hit && vis_hit {
                            vis_summary.unwrap_or(&entry.body)
                        } else {
                            &entry.body
                        };
                        events.push(QuickSearchEvent {
                            id: entry.id,
                            title: format!("{prefix}{}", entry.title),
                            detail: centered_excerpt(excerpt_src, trimmed_query, 240),
                            occurred_at,
                        });
                    }
                }
            }
            // 2. Backfill any legacy synced mobile chat turns into real persisted KB memos so Ctrl+K jump NEVER fails,
            // strictly deduplicating against all canonical & legacy dedupe keys so 1 mobile memo NEVER duplicates!
            let existing_mobile_memos: Vec<crate::kb_store::StoredTimelineEntry> = self
                .kb
                .list_timeline_entries(true)
                .unwrap_or_default()
                .into_iter()
                .filter(|e| e.entry_type == "mobile_memo" || e.source_type == "mobile")
                .collect();
            if let Ok(saved_sessions) = self.load_saved_chat_sessions() {
                for session in saved_sessions {
                    if events.len() >= 16 {
                        break;
                    }
                    let is_mobile =
                        session.source.as_deref() == Some("mobile") || session.backend == "mobile";
                    if !is_mobile {
                        continue;
                    }
                    for turn in session.turns.iter().rev() {
                        if events.len() >= 16 {
                            break;
                        }
                        let q_match = turn.question.to_ascii_lowercase().contains(&lower_q);
                        let a_match = turn.answer.to_ascii_lowercase().contains(&lower_q);
                        if q_match || a_match {
                            let dedupe = format!("mobile-session-turn:{}:{}", session.id, turn.id);
                            let legacy_turn_key =
                                format!("mobile-turn:{}:{}", session.id, turn.created_at_ms);
                            let legacy_draft_key = turn
                                .id
                                .strip_prefix("mobile-draft-")
                                .map(|d| format!("mobile-draft:{d}"));
                            let clean_q = turn.question.trim();
                            let existing_match = existing_mobile_memos.iter().find(|e| {
                                e.dedupe_key.as_deref() == Some(dedupe.as_str())
                                    || e.dedupe_key.as_deref() == Some(legacy_turn_key.as_str())
                                    || legacy_draft_key
                                        .as_deref()
                                        .is_some_and(|dk| e.dedupe_key.as_deref() == Some(dk))
                                    || (!clean_q.is_empty()
                                        && e.body.contains(clean_q)
                                        && (e.created_ms - turn.created_at_ms as i64).abs() < 60_000)
                            });
                            let memo_title = format!(
                                "[手机] {}",
                                turn.question.chars().take(48).collect::<String>()
                            );
                            let memo_body =
                                format!("手机记录：{}\n\n回复：{}", turn.question, turn.answer);
                            let real_id = if let Some(found) = existing_match {
                                (!found.deleted).then_some(found.id)
                            } else {
                                self.kb
                                    .upsert_mobile_memo(
                                        &dedupe,
                                        &memo_title,
                                        &memo_body,
                                        None,
                                        turn.created_at_ms as i64,
                                    )
                                    .ok()
                            };
                            if let Some(id) = real_id
                                && seen_event_ids.insert(id)
                            {
                                let snippet = if q_match {
                                    centered_excerpt(&turn.question, trimmed_query, 240)
                                } else {
                                    centered_excerpt(&turn.answer, trimmed_query, 240)
                                };
                                let occurred_at =
                                    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
                                        turn.created_at_ms as i64,
                                    )
                                    .map(|dt| dt.to_rfc3339());
                                events.push(QuickSearchEvent {
                                    id,
                                    title: format!("手机同步备忘 · {memo_title}"),
                                    detail: snippet,
                                    occurred_at,
                                });
                            }
                        }
                    }
                }
            }
        }
        // 3. Include Knowledge Graph entities (Projects, People, Topics, Decisions, Notes) in Ctrl+K!
        let mut entities = Vec::new();
        if !lower_q.is_empty()
            && let Ok(kb_graph) = self.kb_list_graph_impl(&KbGraphQuery {
                query: Some(trimmed_query.to_owned()),
                archive_mode: KbArchiveMode::All,
                include_unverified: Some(true),
                ..Default::default()
            })
        {
            for node in kb_graph.nodes {
                if !node.matched {
                    continue;
                }
                if !matches!(
                    node.kind.as_str(),
                    "project" | "person" | "topic" | "decision" | "note"
                ) {
                    continue;
                }
                entities.push(QuickSearchEntity {
                    id: node.id.clone(),
                    node_id: node.id,
                    kind: node.kind,
                    label: node.label,
                    summary: node.summary.chars().take(200).collect(),
                    aliases: node.aliases,
                    tags: node.tags,
                    archived: node.archived,
                    target_view: "graph".into(),
                });
                if entities.len() >= 10 {
                    break;
                }
            }
        }
        Ok(DesktopView::QuickSearchResults {
            results: QuickSearchResults {
                query: query.trim().into(),
                semantic_used,
                semantic_available,
                elapsed_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                evidence,
                tasks,
                facts,
                events,
                entities,
            },
        })
    }
}

#[cfg(test)]
mod excerpt_tests {
    use super::centered_excerpt;

    #[test]
    fn centered_excerpt_handles_case_expanding_unicode_without_panic() {
        // '\u{0130}' ('İ') expands to 2 Unicode scalar values ("i\u{307}") when lowercased,
        // so lower_text.chars().count() >> text.chars().count().
        let prefix = "\u{0130}".repeat(500);
        let text = format!("{prefix}。这是结尾处的目标关键词 LighthouseTarget 段落。");
        let excerpt = centered_excerpt(&text, "lighthousetarget", 120);
        assert!(
            excerpt.contains("LighthouseTarget"),
            "excerpt should include the matched tail query, got: {excerpt}"
        );
        assert!(excerpt.starts_with('…'));

        // Multi-token fallback with case-expanding prefix must also never panic.
        let fallback = centered_excerpt(&text, "不存在的前缀 lighthousetarget", 80);
        assert!(fallback.contains("LighthouseTarget"));

        // Matching the dotted-I character itself near the tail must map cleanly.
        let dotted_tail = format!("{}尾部\u{0130}标记", "\u{0130}".repeat(450));
        let excerpt_dotted = centered_excerpt(&dotted_tail, "尾部\u{0130}标记", 60);
        assert!(excerpt_dotted.contains("尾部\u{0130}标记"));

        // Zero max_chars edge case must never panic.
        let _ = centered_excerpt(&text, "lighthousetarget", 0);
    }
}
