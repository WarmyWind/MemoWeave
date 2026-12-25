//! Cross-Modal Evidence Fusion: correlates voice transcripts, screen OCR episodes,
//! imported documents, and audio bookmarks sharing entities, projects, or temporal windows.
use crate::{
    kb_context::{
        MIN_VALID_WORK_MS, format_work_date, node_is_historical, query_centered_summary,
    },
    kb_index::{
        compute_node_vector, compute_query_vector, contains_ascii_word, contains_exact_phrase,
        cosine_similarity, count_matching_synonym_groups, extract_distinctive_terms, extract_terms,
        match_synonym_groups,
    },
    kb_store::{KbStore, StoredTimelineEntry},
    perception_policy::PerceptionStore,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Co-occurrence temporal window (+/- 45 minutes) linking cross-modal evidence from the same
/// work episode (e.g. a voice meeting paired with a screen capture of slides/dashboard).
pub(crate) const CROSS_MODAL_WINDOW_MS: i64 = 45 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossModalEvidenceItem {
    pub id: String,
    /// `"document" | "voice" | "screen" | "bookmark"`
    pub modality: String,
    pub title: String,
    pub excerpt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurred_ms: Option<i64>,
    pub source_label: String,
    pub citation_tag: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_node_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub correlation_reasons: Vec<String>,
    pub relevance_score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrossModalLink {
    pub modality_a: String,
    pub item_a_id: String,
    pub modality_b: String,
    pub item_b_id: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_delta_minutes: Option<i64>,
}

#[derive(Debug, Clone)]
pub(crate) struct CrossModalIntelMeta {
    pub kind: String,
    pub full_body: String,
    pub tags: Vec<String>,
    pub todo_status: Option<String>,
}

/// Caller-supplied privacy/scope guard applied during cross-modal evidence fusion so restricted
/// bridge queries (`allowed_source_ids`, `permit_source`, `perception: None`) never leak denied
/// timeline entries, audio bookmarks, or SQLite `pcp_event_visuals` rows.
pub(crate) struct CrossModalScope<'a> {
    pub allow_screen_visuals: bool,
    pub allow_sqlite_screen_fallback: bool,
    pub allow_timeline: Option<&'a dyn Fn(&StoredTimelineEntry) -> bool>,
    pub allow_bookmark: Option<&'a dyn Fn(Option<&str>, Option<&str>, &BTreeSet<String>) -> bool>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CrossModalFusionResult {
    pub items: Vec<CrossModalEvidenceItem>,
    pub links: Vec<CrossModalLink>,
    pub raw_intel_meta: BTreeMap<String, CrossModalIntelMeta>,
}

/// Lightweight node anchor supplied by `kb_context` for cross-modal correlation.
#[derive(Debug, Clone)]
pub(crate) struct SubgraphAnchor<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub title: &'a str,
    pub aliases: &'a [String],
}

/// Modality classifier unifying timeline entries across voice, screen OCR, and document records.
pub(crate) fn classify_timeline_modality(entry_type: &str, source_type: &str) -> &'static str {
    let et = entry_type.trim().to_ascii_lowercase();
    let st = source_type.trim().to_ascii_lowercase();
    if matches!(
        et.as_str(),
        "voice" | "meeting" | "meeting_summary" | "mobile_memo" | "audio"
    ) || matches!(st.as_str(), "audio" | "mobile" | "voice")
    {
        "voice"
    } else if matches!(et.as_str(), "screen" | "screen_ocr" | "visual" | "keyframe")
        || matches!(st.as_str(), "screen" | "visual" | "ocr")
    {
        "screen"
    } else {
        "document"
    }
}

pub(crate) fn format_citation_tag(
    modality: &str,
    occurred_date: Option<&str>,
    occurred_time: Option<&str>,
) -> String {
    let label = match modality {
        "voice" => "语音",
        "screen" => "屏幕",
        "bookmark" => "语音书签",
        _ => "文档",
    };
    match (
        occurred_date.filter(|s| !s.trim().is_empty()),
        occurred_time.filter(|s| !s.trim().is_empty()),
    ) {
        (Some(d), Some(t)) => format!("[{label} · {d} {t}]"),
        (Some(d), None) => format!("[{label} · {d}]"),
        _ => format!("[{label}]"),
    }
}

struct RawCandidate {
    id: String,
    modality: &'static str,
    entry_type: String,
    title: String,
    body: String,
    occurred_date: Option<String>,
    occurred_time: Option<String>,
    occurred_ms: i64,
    source_label: String,
    tags: Vec<String>,
    todo_status: Option<String>,
    project_id: Option<String>,
    person_ids: Vec<String>,
    linked_timeline_id: Option<String>,
}

fn entry_matches_period(e_date: &str, e_ms: i64, year: Option<i32>, month: u32) -> bool {
    if let Some((ny, nm, _, _, _)) = crate::folder_organizer::shanghai_ymd_hm(e_ms)
        && nm == month
        && year.is_none_or(|y| y == ny)
    {
        return true;
    }
    if let Some(y) = year {
        e_date.starts_with(&format!("{y:04}-{month:02}"))
    } else {
        e_date.is_ascii() && e_date.len() >= 7 && &e_date[5..7] == format!("{month:02}")
    }
}

fn score_query_text_affinity(
    query: &str,
    q_bg: &BTreeSet<String>,
    q_asc: &BTreeSet<String>,
    dist_bg: &BTreeSet<String>,
    dist_asc: &BTreeSet<String>,
    q_syns: &BTreeSet<usize>,
    q_vec: &[f32],
    title: &str,
    body: &str,
) -> (f64, usize) {
    let title_lc = title.to_lowercase();
    let body_lc = body.to_lowercase();
    let mut score = 0.0f64;
    let mut dist_hits = 0usize;
    let mut total_hits = 0usize;

    for bg in q_bg {
        let is_dist = dist_bg.contains(bg);
        if title_lc.contains(bg.as_str()) {
            score += if is_dist { 0.30 } else { 0.14 };
            total_hits += 1;
            if is_dist {
                dist_hits += 1;
            }
        } else if body_lc.contains(bg.as_str()) {
            score += if is_dist { 0.20 } else { 0.09 };
            total_hits += 1;
            if is_dist {
                dist_hits += 1;
            }
        }
    }
    for w in q_asc {
        let is_dist = dist_asc.contains(w);
        if contains_ascii_word(&title_lc, w) {
            score += if is_dist { 0.36 } else { 0.16 };
            total_hits += 1;
            if is_dist {
                dist_hits += 1;
            }
        } else if contains_ascii_word(&body_lc, w) {
            score += if is_dist { 0.24 } else { 0.10 };
            total_hits += 1;
            if is_dist {
                dist_hits += 1;
            }
        }
    }
    if !q_syns.is_empty() {
        let sh = count_matching_synonym_groups(&title_lc, &body_lc, q_syns);
        score += (sh as f64) * 0.14;
    }
    let _ = query;
    if total_hits > 0 {
        let truncated_body: String = body.chars().take(1200).collect();
        let dv = compute_node_vector(title, &[], &[], &truncated_body);
        let cos = cosine_similarity(q_vec, &dv).max(0.0) as f64;
        score += cos * 0.22;
    }
    (score.min(1.6), dist_hits)
}

struct LoadedBookmark {
    source_id: Option<String>,
    raw_timeline_entry_id: Option<String>,
    cand: RawCandidate,
}

fn load_audio_bookmarks(kb: &KbStore) -> Vec<LoadedBookmark> {
    let rows = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT id, source_id, timeline_entry_id, offset_ms, label, category, note, created_at
                 FROM kbg_audio_bookmarks
                 ORDER BY created_at DESC
                 LIMIT 128",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, i64>(7)?,
                    ))
                },
            )
        })
        .unwrap_or_default();

    rows.into_iter()
        .filter_map(|(id, src_id, tl_id, offset_ms, label, category, note, created_at)| {
            let clean_label = label.trim().to_owned();
            let clean_note = note.trim().to_owned();
            if clean_label.is_empty() && clean_note.is_empty() {
                return None;
            }
            let secs = (offset_ms.max(0)) / 1000;
            let body = if clean_note.is_empty() {
                format!("语音书签（{category}，偏移 {:02}:{:02}）：{clean_label}", secs / 60, secs % 60)
            } else {
                format!("{clean_label} — {clean_note}")
            };
            let date = format_work_date(created_at);
            let time = crate::folder_organizer::shanghai_ymd_hm(created_at).map(|(_, _, _, _, hm)| hm);
            let raw_tl = tl_id.clone();
            Some(LoadedBookmark {
                source_id: src_id,
                raw_timeline_entry_id: raw_tl,
                cand: RawCandidate {
                    id: format!("bookmark:{id}"),
                    modality: "bookmark",
                    entry_type: "bookmark".into(),
                    title: if clean_label.is_empty() {
                        "语音书签".into()
                    } else {
                        clean_label
                    },
                    body,
                    occurred_date: date,
                    occurred_time: time,
                    occurred_ms: created_at,
                    source_label: "语音书签".into(),
                    tags: vec![category],
                    todo_status: None,
                    project_id: None,
                    person_ids: Vec::new(),
                    linked_timeline_id: tl_id.map(|t| format!("timeline:{t}")),
                },
            })
        })
        .collect()
}

fn load_screen_visuals(
    kb: &KbStore,
    perception: Option<&PerceptionStore>,
    allow_sqlite_fallback: bool,
) -> Vec<RawCandidate> {
    let mut out = Vec::new();
    if let Some(pcp) = perception
        && let Ok(visuals) = pcp.list_event_visuals()
    {
        for (_, v) in visuals {
            let summary = v.visual_summary.unwrap_or_default();
            let label = v.window_label.unwrap_or_else(|| "屏幕画面".into());
            if summary.trim().is_empty() && label.trim().is_empty() {
                continue;
            }
            let date = format_work_date(v.updated_ms);
            let time = crate::folder_organizer::shanghai_ymd_hm(v.updated_ms).map(|(_, _, _, _, hm)| hm);
            out.push(RawCandidate {
                id: format!("screen:{}", v.event_id),
                modality: "screen",
                entry_type: "screen".into(),
                title: label.clone(),
                body: summary,
                occurred_date: date,
                occurred_time: time,
                occurred_ms: v.updated_ms,
                source_label: format!("屏幕感知 · {label}"),
                tags: vec!["屏幕OCR".into()],
                todo_status: None,
                project_id: None,
                person_ids: Vec::new(),
                linked_timeline_id: Some(format!("timeline:{}", v.event_id)),
            });
        }
        return out;
    }

    if !allow_sqlite_fallback {
        return out;
    }

    // Fallback: read `pcp_event_visuals` directly from the shared SQLite profile if present.
    let rows = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT event_id, window_label, visual_summary, updated_ms
                 FROM pcp_event_visuals
                 WHERE visual_summary IS NOT NULL AND TRIM(visual_summary) != ''
                 ORDER BY updated_ms DESC
                 LIMIT 96",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
        })
        .unwrap_or_default();

    for (event_id, window_label, visual_summary, updated_ms) in rows {
        let summary = visual_summary.unwrap_or_default();
        if summary.trim().is_empty() {
            continue;
        }
        let label = window_label
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "屏幕画面".into());
        let date = format_work_date(updated_ms);
        let time = crate::folder_organizer::shanghai_ymd_hm(updated_ms).map(|(_, _, _, _, hm)| hm);
        out.push(RawCandidate {
            id: format!("screen:{event_id}"),
            modality: "screen",
            entry_type: "screen".into(),
            title: label.clone(),
            body: summary,
            occurred_date: date,
            occurred_time: time,
            occurred_ms: updated_ms,
            source_label: format!("屏幕感知 · {label}"),
            tags: vec!["屏幕OCR".into()],
            todo_status: None,
            project_id: None,
            person_ids: Vec::new(),
            linked_timeline_id: Some(format!("timeline:{event_id}")),
        });
    }
    out
}

/// Discovers and correlates cross-modal evidence (documents, voice transcripts, screen OCR
/// episodes, and audio bookmarks) grounded to the retrieved KG subgraph and query, enforcing an
/// optional caller privacy `scope` (`allowed_source_ids`, `permit_source`, screen-visual gates).
#[allow(clippy::too_many_arguments)]
pub(crate) fn fuse_cross_modal_evidence_scoped(
    kb: &KbStore,
    perception: Option<&PerceptionStore>,
    scope: Option<&CrossModalScope<'_>>,
    query: &str,
    anchors: &[SubgraphAnchor<'_>],
    merges: &BTreeMap<String, String>,
    exclude_historical: bool,
    target_period: Option<(Option<i32>, u32)>,
    ref_now_ms: i64,
    max_items: usize,
) -> CrossModalFusionResult {
    if max_items == 0 || (anchors.is_empty() && query.trim().is_empty()) {
        return CrossModalFusionResult::default();
    }

    let allow_screen = scope.is_none_or(|s| s.allow_screen_visuals);
    let allow_sqlite_screen =
        allow_screen && scope.is_none_or(|s| s.allow_sqlite_screen_fallback);

    // Single-query fast existence pre-check (1 SQLite round-trip instead of 4 when empty).
    let (has_timeline, has_bookmarks, has_pcp_table) = kb
        .storage_reader()
        .query(|db| {
            db.query_row(
                "SELECT
                    EXISTS(SELECT 1 FROM kbg_timeline_entries WHERE deleted=0 LIMIT 1),
                    EXISTS(SELECT 1 FROM kbg_audio_bookmarks LIMIT 1),
                    EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='pcp_event_visuals')",
                [],
                |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)? != 0, r.get::<_, i64>(2)? != 0)),
            )
        })
        .unwrap_or((false, false, false));
    let has_pcp_visuals =
        allow_screen && (perception.is_some() || (allow_sqlite_screen && has_pcp_table));

    if !has_timeline && !has_bookmarks && !has_pcp_visuals {
        return CrossModalFusionResult::default();
    }

    let archives = if has_timeline {
        kb.list_archives().unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let allow_tl_pred = scope.and_then(|s| s.allow_timeline);
    let mut allowed_timeline_ids: BTreeSet<String> = BTreeSet::new();
    let mut denied_timeline_ids: BTreeSet<String> = BTreeSet::new();
    let mut timeline: Vec<StoredTimelineEntry> = Vec::new();
    if has_timeline {
        for e in kb.list_timeline_entries(false).unwrap_or_default() {
            if e.deleted
                || e.entry_type == "tombstone"
                || archives
                    .get(&("timeline".into(), e.id.to_string()))
                    .is_some_and(|a| a.archived)
            {
                continue;
            }
            if let Some(pred) = allow_tl_pred
                && !pred(&e)
            {
                denied_timeline_ids.insert(e.id.to_string());
                continue;
            }
            allowed_timeline_ids.insert(e.id.to_string());
            if timeline.len() < 256 {
                timeline.push(e);
            }
        }
    }

    let mut raw_cands: Vec<RawCandidate> = Vec::with_capacity(timeline.len() + 32);
    for e in timeline {
        if exclude_historical && node_is_historical(&e.tags, e.occurred_ms, ref_now_ms) {
            continue;
        }
        let modality = classify_timeline_modality(&e.entry_type, &e.source_type);
        let source_label = e
            .source_label
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| match modality {
                "voice" => "语音会议记录".into(),
                "screen" => "屏幕OCR记录".into(),
                _ => "工作文档记录".into(),
            });
        raw_cands.push(RawCandidate {
            id: format!("timeline:{}", e.id),
            modality,
            entry_type: e.entry_type,
            title: e.title,
            body: e.body,
            occurred_date: (!e.occurred_date.trim().is_empty()).then_some(e.occurred_date),
            occurred_time: (!e.occurred_time.trim().is_empty()).then_some(e.occurred_time),
            occurred_ms: e.occurred_ms,
            source_label,
            tags: e.tags,
            todo_status: e.todo_status,
            project_id: e.project_id,
            person_ids: e.person_ids,
            linked_timeline_id: None,
        });
    }

    if has_bookmarks {
        let allow_bm_pred = scope.and_then(|s| s.allow_bookmark);
        for bm in load_audio_bookmarks(kb) {
            if bm
                .raw_timeline_entry_id
                .as_deref()
                .is_some_and(|tid| denied_timeline_ids.contains(tid))
            {
                continue;
            }
            if let Some(pred) = allow_bm_pred
                && !pred(
                    bm.source_id.as_deref(),
                    bm.raw_timeline_entry_id.as_deref(),
                    &allowed_timeline_ids,
                )
            {
                continue;
            }
            if exclude_historical && node_is_historical(&bm.cand.tags, bm.cand.occurred_ms, ref_now_ms) {
                continue;
            }
            raw_cands.push(bm.cand);
        }
    }
    if has_pcp_visuals {
        for vis in load_screen_visuals(kb, perception, allow_sqlite_screen) {
            if exclude_historical && node_is_historical(&vis.tags, vis.occurred_ms, ref_now_ms) {
                continue;
            }
            raw_cands.push(vis);
        }
    }

    if raw_cands.is_empty() {
        return CrossModalFusionResult::default();
    }

    let q_lc = query.trim().to_lowercase();
    let (q_bg, q_asc) = extract_terms(&q_lc);
    let (dist_bg, dist_asc) = extract_distinctive_terms(&q_lc);
    let q_syns = match_synonym_groups(&q_lc);
    let q_vec = compute_query_vector(&q_lc);

    let anchor_ids: BTreeSet<&str> = anchors.iter().map(|a| a.id).collect();
    let anchor_phrases: Vec<(&str, &str, &str, String)> = anchors
        .iter()
        .flat_map(|a| {
            let mut list = Vec::new();
            let t = a.title.trim();
            if t.chars().count() >= 2 {
                list.push((a.id, a.kind, t, t.to_lowercase()));
            }
            for al in a.aliases {
                let al_t = al.trim();
                if al_t.chars().count() >= 2 {
                    list.push((a.id, a.kind, t, al_t.to_lowercase()));
                }
            }
            list
        })
        .collect();

    // Pass 1: Direct entity / project / query scoring.
    struct ScoredRaw {
        cand: RawCandidate,
        score: f64,
        direct_grounded: bool,
        linked_nodes: Vec<String>,
        reasons: Vec<String>,
    }

    let mut scored: Vec<ScoredRaw> = Vec::with_capacity(raw_cands.len());
    for cand in raw_cands {
        let mut score = 0.0f64;
        let mut linked_nodes: Vec<String> = Vec::new();
        let mut reasons: Vec<String> = Vec::new();

        // Signal A: Explicit project_id link
        if let Some(ref pid) = cand.project_id {
            let resolved_pid = KbStore::resolve_merge_target(merges, pid);
            if anchor_ids.contains(resolved_pid.as_str()) {
                score += 0.52;
                linked_nodes.push(resolved_pid);
                reasons.push("同项目关联".into());
            }
        }

        // Signal B: Explicit person_ids or entity/alias mention
        for pid in &cand.person_ids {
            let resolved = KbStore::resolve_merge_target(merges, pid);
            if anchor_ids.contains(resolved.as_str()) && !linked_nodes.contains(&resolved) {
                score += 0.38;
                linked_nodes.push(resolved);
                reasons.push("关联人物共现".into());
            }
        }
        let hay_lc = format!("{} {}", cand.title.to_lowercase(), cand.body.to_lowercase());
        let mut entity_hits = 0usize;
        for (aid, akind, title, phrase_lc) in &anchor_phrases {
            if contains_exact_phrase(&hay_lc, phrase_lc) {
                if !linked_nodes.iter().any(|x| x == aid) {
                    linked_nodes.push((*aid).to_owned());
                    reasons.push(format!("实体关联:{title}"));
                    entity_hits += 1;
                    let kind_bonus = if matches!(*akind, "project" | "decision") {
                        0.04
                    } else {
                        0.0
                    };
                    if entity_hits <= 2 {
                        score += 0.36 + kind_bonus;
                    } else {
                        score += 0.10;
                    }
                }
            }
        }

        // Signal C: Direct query match
        let (q_aff, dist_hits) = score_query_text_affinity(
            query,
            &q_bg,
            &q_asc,
            &dist_bg,
            &dist_asc,
            &q_syns,
            &q_vec,
            &cand.title,
            &cand.body,
        );
        score += q_aff * 0.48;
        if let Some((y_opt, m)) = target_period
            && entry_matches_period(
                cand.occurred_date.as_deref().unwrap_or(""),
                cand.occurred_ms,
                y_opt,
                m,
            )
        {
            score += 0.18;
            reasons.push("目标时段匹配".into());
        }

        let total_dist = dist_bg.len() + dist_asc.len();
        let unmatched_concrete_ascii = !dist_asc.is_empty()
            && !dist_asc
                .iter()
                .any(|w| contains_ascii_word(&hay_lc, w));
        let direct_grounded = if !linked_nodes.is_empty() {
            !unmatched_concrete_ascii
        } else if unmatched_concrete_ascii {
            false
        } else if total_dist >= 2 {
            dist_hits >= 2 && q_aff >= 0.42
        } else if total_dist == 1 {
            dist_hits == 1 && q_aff >= 0.42
        } else {
            !anchors.is_empty() && q_aff >= 0.45
        };

        scored.push(ScoredRaw {
            cand,
            score,
            direct_grounded,
            linked_nodes,
            reasons,
        });
    }

    // Pass 2: Temporal Episode Co-Occurrence & Bookmark-to-Timeline Cross-Modal Fusion.
    // A voice recording and a screen OCR episode within +/-45 min (or a bookmark linked to a
    // grounded voice entry) reinforce each other and form explicit `CrossModalLink`s.
    let mut links: Vec<CrossModalLink> = Vec::new();
    let mut seen_link_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    let mut temporal_boosts: Vec<(usize, f64, String, Vec<String>)> = Vec::new();

    for i in 0..scored.len() {
        if !scored[i].direct_grounded {
            continue;
        }
        let mi = scored[i].cand.modality;
        let ti = scored[i].cand.occurred_ms;
        let id_i = scored[i].cand.id.clone();

        for j in 0..scored.len() {
            if i == j {
                continue;
            }
            let mj = scored[j].cand.modality;
            if mi == mj {
                continue;
            }
            let tj = scored[j].cand.occurred_ms;

            // Direct bookmark -> timeline or screen visual -> timeline linkage
            let explicit_parent = scored[j]
                .cand
                .linked_timeline_id
                .as_deref()
                .is_some_and(|lt| lt == id_i)
                || scored[i]
                    .cand
                    .linked_timeline_id
                    .as_deref()
                    .is_some_and(|lt| lt == scored[j].cand.id);

            let delta_ms = if ti >= MIN_VALID_WORK_MS && tj >= MIN_VALID_WORK_MS {
                Some((ti - tj).abs())
            } else {
                None
            };
            let within_episode = delta_ms.is_some_and(|d| d <= CROSS_MODAL_WINDOW_MS);

            let shared_nodes: Vec<String> = scored[i]
                .linked_nodes
                .iter()
                .filter(|nid| scored[j].linked_nodes.contains(nid))
                .cloned()
                .collect();

            if explicit_parent || within_episode || !shared_nodes.is_empty() {
                let pair = if id_i < scored[j].cand.id {
                    (id_i.clone(), scored[j].cand.id.clone())
                } else {
                    (scored[j].cand.id.clone(), id_i.clone())
                };
                if seen_link_pairs.insert(pair) {
                    let delta_min = delta_ms.map(|d| d / 60_000);
                    let reason = if explicit_parent {
                        "同事件跨模态绑定".to_owned()
                    } else if !shared_nodes.is_empty() && within_episode {
                        format!(
                            "同实体且同时间窗口关联（相差{}分钟）",
                            delta_min.unwrap_or(0)
                        )
                    } else if within_episode {
                        format!("同工作时段跨模态关联（相差{}分钟）", delta_min.unwrap_or(0))
                    } else {
                        "跨模态同实体共现".to_owned()
                    };
                    links.push(CrossModalLink {
                        modality_a: mi.to_owned(),
                        item_a_id: id_i.clone(),
                        modality_b: mj.to_owned(),
                        item_b_id: scored[j].cand.id.clone(),
                        reason: reason.clone(),
                        time_delta_minutes: delta_min,
                    });
                    if !scored[j].direct_grounded && (explicit_parent || within_episode) {
                        let decay = delta_min
                            .map(|m| (-(m as f64) / 30.0).exp())
                            .unwrap_or(1.0);
                        let boost = if explicit_parent { 0.42 } else { 0.30 * decay };
                        temporal_boosts.push((j, boost, reason, scored[i].linked_nodes.clone()));
                    } else if scored[j].direct_grounded {
                        // Cross-modal corroboration bonus when two grounded modalities agree!
                        temporal_boosts.push((j, 0.14, "跨模态相互印证".into(), Vec::new()));
                    }
                }
            }
        }
    }

    for (idx, boost, reason, inherited_nodes) in temporal_boosts {
        scored[idx].score += boost;
        scored[idx].direct_grounded = true;
        if !scored[idx].reasons.contains(&reason) {
            scored[idx].reasons.push(reason);
        }
        for nid in inherited_nodes {
            if !scored[idx].linked_nodes.contains(&nid) {
                scored[idx].linked_nodes.push(nid);
            }
        }
    }

    // Keep only grounded items with positive score.
    let mut grounded: Vec<ScoredRaw> = scored
        .into_iter()
        .filter(|s| s.direct_grounded && s.score >= 0.20)
        .collect();
    if grounded.is_empty() {
        return CrossModalFusionResult::default();
    }

    grounded.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.cand.occurred_ms.cmp(&a.cand.occurred_ms))
            .then_with(|| a.cand.id.cmp(&b.cand.id))
    });

    // Pass 3: Modality-diverse selection (top-1 from each present modality first, then by score).
    let mut chosen_indices: Vec<usize> = Vec::with_capacity(max_items);
    let mut seen_modalities: BTreeSet<&'static str> = BTreeSet::new();
    for (idx, item) in grounded.iter().enumerate() {
        if chosen_indices.len() >= max_items {
            break;
        }
        if seen_modalities.insert(item.cand.modality) {
            chosen_indices.push(idx);
        }
    }
    for idx in 0..grounded.len() {
        if chosen_indices.len() >= max_items {
            break;
        }
        if !chosen_indices.contains(&idx) {
            chosen_indices.push(idx);
        }
    }
    chosen_indices.sort_by(|&a, &b| {
        grounded[b]
            .score
            .total_cmp(&grounded[a].score)
            .then_with(|| grounded[b].cand.occurred_ms.cmp(&grounded[a].cand.occurred_ms))
    });

    let mut chosen_ids: BTreeSet<String> = BTreeSet::new();
    let mut items: Vec<CrossModalEvidenceItem> = Vec::with_capacity(chosen_indices.len());
    let mut raw_intel_meta: BTreeMap<String, CrossModalIntelMeta> = BTreeMap::new();
    for idx in chosen_indices {
        let s = &grounded[idx];
        chosen_ids.insert(s.cand.id.clone());
        raw_intel_meta.insert(
            s.cand.id.clone(),
            CrossModalIntelMeta {
                kind: s.cand.entry_type.clone(),
                full_body: s.cand.body.clone(),
                tags: s.cand.tags.clone(),
                todo_status: s.cand.todo_status.clone(),
            },
        );
        let citation_tag = format_citation_tag(
            s.cand.modality,
            s.cand.occurred_date.as_deref(),
            s.cand.occurred_time.as_deref(),
        );
        let excerpt = query_centered_summary(&s.cand.body, query, 260);
        items.push(CrossModalEvidenceItem {
            id: s.cand.id.clone(),
            modality: s.cand.modality.to_owned(),
            title: s.cand.title.clone(),
            excerpt,
            occurred_date: s.cand.occurred_date.clone(),
            occurred_time: s.cand.occurred_time.clone(),
            occurred_ms: (s.cand.occurred_ms >= MIN_VALID_WORK_MS).then_some(s.cand.occurred_ms),
            source_label: s.cand.source_label.clone(),
            citation_tag,
            linked_node_ids: s.linked_nodes.clone(),
            correlation_reasons: s.reasons.clone(),
            relevance_score: (s.score * 1000.0).round() / 1000.0,
        });
    }

    links.retain(|l| chosen_ids.contains(&l.item_a_id) && chosen_ids.contains(&l.item_b_id));
    links.truncate(8);

    CrossModalFusionResult {
        items,
        links,
        raw_intel_meta,
    }
}
