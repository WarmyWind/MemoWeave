//! Cross-Modal Evidence Fusion: correlates voice transcripts, screen OCR episodes,
//! imported documents, and audio bookmarks sharing entities, projects, or temporal windows.
use crate::{
    kb_context::{
        MIN_VALID_WORK_MS, format_work_date, node_is_historical, query_centered_summary,
    },
    kb_index::{
        compute_node_vector, compute_query_vector, contains_ascii_word,
        contains_ascii_word_or_camel, contains_exact_phrase, cosine_similarity,
        count_matching_synonym_groups, extract_distinctive_terms, extract_terms, fast_lowercase,
        match_synonym_groups,
    },
    kb_store::{KbStore, StoredTimelineEntry},
    perception_policy::PerceptionStore,
};
use memoweave_domain::{EntityId, SourceRef};
use memoweave_storage::rusqlite;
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
    pub person_ids: Vec<String>,
}

/// Allowed anchor-linked closure record that fell outside top-K `items` (reused for zero-cost
/// commitment closure reconciliation without extra SQLite scans).
#[derive(Debug, Clone)]
pub(crate) struct CrossModalClosureRecord {
    pub id: String,
    pub title: String,
    pub body: String,
    pub occurred_date: Option<String>,
    pub occurred_ms: i64,
    pub person_ids: Vec<String>,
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
    pub extra_closures: Vec<CrossModalClosureRecord>,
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

#[allow(clippy::too_many_arguments)]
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
    title_lc: &str,
    body_lc: &str,
    is_linked: bool,
) -> (f64, usize) {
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
        if contains_ascii_word_or_camel(title, title_lc, w) {
            score += if is_dist { 0.36 } else { 0.16 };
            total_hits += 1;
            if is_dist {
                dist_hits += 1;
            }
        } else if contains_ascii_word_or_camel(body, body_lc, w) {
            score += if is_dist { 0.24 } else { 0.10 };
            total_hits += 1;
            if is_dist {
                dist_hits += 1;
            }
        }
    }
    if !q_syns.is_empty() {
        let sh = count_matching_synonym_groups(title_lc, body_lc, q_syns);
        score += (sh as f64) * 0.14;
    }
    let _ = query;
    if total_hits > 0 && score < 0.90 && (is_linked || dist_hits > 0) {
        let truncated_body: String = body.chars().take(600).collect();
        let dv = compute_node_vector(title, &[], &[], &truncated_body);
        let cos = cosine_similarity(q_vec, &dv).max(0.0) as f64;
        score += cos * 0.22;
    }
    (score.min(1.6), dist_hits)
}

fn map_timeline_row_local(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredTimelineEntry> {
    let raw_id: String = r.get(0)?;
    let id = uuid::Uuid::parse_str(&raw_id)
        .ok()
        .and_then(|u| EntityId::try_from(u).ok())
        .unwrap_or_else(EntityId::new);
    let raw_sr: Option<String> = r.get(12)?;
    let (source_ref, extra_source_refs) = match raw_sr
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
    {
        Some(serde_json::Value::Array(arr)) => {
            let mut parsed: Vec<SourceRef> = arr
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .take(64)
                .collect();
            if parsed.is_empty() {
                (None, Vec::new())
            } else {
                let primary = parsed.remove(0);
                (Some(primary), parsed)
            }
        }
        Some(val) => (serde_json::from_value(val).ok(), Vec::new()),
        None => (None, Vec::new()),
    };
    Ok(StoredTimelineEntry {
        id,
        entry_type: r.get(1)?,
        source_type: r.get(2)?,
        title: r.get(3)?,
        body: r.get(4)?,
        occurred_date: r.get(5)?,
        occurred_time: r.get(6)?,
        occurred_ms: r.get(7)?,
        tags: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
        project_id: r.get(9)?,
        person_ids: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
        todo_status: r.get(11)?,
        source_ref,
        extra_source_refs,
        source_label: r.get(13)?,
        dedupe_key: r.get(14)?,
        created_ms: r.get(15)?,
        updated_ms: r.get(16)?,
        deleted: r.get::<_, i32>(17)? != 0,
    })
}

/// Anchor-scoped SQLite prefilter for `kbg_timeline_entries`: fetches ALL anchor-project/person
/// linked rows (eliminating the 256-row cutoff on Q1–Q3 meetings), plus keyword/period matches,
/// paired `±45 min` episode neighbors of older anchor rows, and the newest 64 active entries.
#[allow(clippy::too_many_arguments)]
fn load_scoped_timeline_entries(
    kb: &KbStore,
    anchors: &[SubgraphAnchor<'_>],
    merges: &BTreeMap<String, String>,
    target_period: Option<(Option<i32>, u32)>,
    dist_asc: &BTreeSet<String>,
    empty_anchor_needles: &[String],
    broad_recency: bool,
    has_cm_cue: bool,
) -> Vec<StoredTimelineEntry> {
    const TL_COLS: &str = "id,entry_type,source_type,title,body,occurred_date,occurred_time,occurred_ms,tags_json,project_id,person_ids_json,todo_status,source_ref_json,source_label,dedupe_key,created_ms,updated_ms,deleted";
    // Empty-anchor negative/standalone fast path: prefilter directly in SQLite via distinctive
    // query tokens instead of loading & scoring 64 unrelated recent rows on every negative trap!
    if anchors.is_empty() && !empty_anchor_needles.is_empty() {
        let mut clauses = Vec::new();
        let mut pats: Vec<String> = Vec::new();
        for (idx, needle) in empty_anchor_needles.iter().take(4).enumerate() {
            let p = idx + 1;
            clauses.push(format!("(title LIKE ?{p} OR body LIKE ?{p})"));
            pats.push(format!("%{needle}%"));
        }
        let sql = format!(
            "SELECT {TL_COLS} FROM kbg_timeline_entries
             WHERE deleted=0 AND entry_type!='tombstone' AND ({})
             ORDER BY occurred_ms DESC LIMIT 24",
            clauses.join(" OR ")
        );
        let params: Vec<&dyn rusqlite::ToSql> =
            pats.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        return kb
            .storage_reader()
            .query(|db| db.query_map(&sql, params.as_slice(), map_timeline_row_local))
            .unwrap_or_default();
    }
    let mut expanded_ids: BTreeSet<String> = anchors.iter().map(|a| a.id.to_owned()).collect();
    for (src, dst) in merges {
        if expanded_ids.contains(dst) {
            expanded_ids.insert(src.clone());
        }
    }
    let anchor_id_list: Vec<String> = expanded_ids.into_iter().take(40).collect();
    let person_ids: Vec<String> = anchors
        .iter()
        .filter(|a| a.kind == "person")
        .map(|a| a.id.to_owned())
        .take(4)
        .collect();
    let mut title_needles: Vec<String> = Vec::new();
    for a in anchors.iter().take(3) {
        let primary = a
            .title
            .split(['(', '（'])
            .next()
            .unwrap_or(a.title)
            .trim();
        if primary.chars().count() >= 2 && !title_needles.iter().any(|x| x == primary) {
            title_needles.push(primary.to_owned());
        }
    }
    for w in dist_asc.iter().take(2) {
        if w.len() >= 3 && !title_needles.iter().any(|x| x.eq_ignore_ascii_case(w)) {
            title_needles.push(w.clone());
        }
    }

    let mut out: Vec<StoredTimelineEntry> = Vec::new();
    let mut seen: BTreeSet<EntityId> = BTreeSet::new();
    let mut anchor_linked_times: Vec<i64> = Vec::new();

    let _ = kb.storage_reader().query(|db| {
        // 1. Combined anchor project_id + person_ids query (1 SQL round-trip; zero 256-row cutoff!)
        if !anchor_id_list.is_empty() || !person_ids.is_empty() {
            let mut clauses: Vec<String> = Vec::new();
            let mut owned_params: Vec<String> = Vec::new();
            if !anchor_id_list.is_empty() {
                let start = owned_params.len() + 1;
                owned_params.extend(anchor_id_list.iter().cloned());
                let ph = (start..=owned_params.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                clauses.push(format!("project_id IN ({ph})"));
            }
            for pid in &person_ids {
                let idx = owned_params.len() + 1;
                owned_params.push(format!("%\"{pid}\"%"));
                clauses.push(format!("person_ids_json LIKE ?{idx}"));
            }
            let sql = format!(
                "SELECT {TL_COLS} FROM kbg_timeline_entries
                 WHERE deleted=0 AND entry_type!='tombstone' AND ({})
                 ORDER BY occurred_ms DESC LIMIT 80",
                clauses.join(" OR ")
            );
            let params: Vec<&dyn rusqlite::ToSql> = owned_params
                .iter()
                .map(|s| s as &dyn rusqlite::ToSql)
                .collect();
            if let Ok(rows) = db.query_map(&sql, params.as_slice(), map_timeline_row_local) {
                for e in rows {
                    if seen.insert(e.id) {
                        if e.occurred_ms >= MIN_VALID_WORK_MS && anchor_linked_times.len() < 16 {
                            anchor_linked_times.push(e.occurred_ms);
                        }
                        out.push(e);
                    }
                }
            }
        }
        // 2. Anchor-title / concrete-ASCII text mentions ONLY when Query 1 returned 0 rows OR
        //    query explicitly requests cross-modal / ASCII evidence (avoids unnecessary LIKE scans!)
        if !title_needles.is_empty() && (out.is_empty() || has_cm_cue || !dist_asc.is_empty()) {
            let mut clauses = Vec::new();
            let mut pats: Vec<String> = Vec::new();
            for (idx, needle) in title_needles.iter().take(4).enumerate() {
                let p = idx + 1;
                clauses.push(format!("(title LIKE ?{p} OR body LIKE ?{p})"));
                pats.push(format!("%{needle}%"));
            }
            let sql = format!(
                "SELECT {TL_COLS} FROM kbg_timeline_entries
                 WHERE deleted=0 AND entry_type!='tombstone' AND ({})
                 ORDER BY occurred_ms DESC LIMIT 32",
                clauses.join(" OR ")
            );
            let params: Vec<&dyn rusqlite::ToSql> =
                pats.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            if let Ok(rows) = db.query_map(&sql, params.as_slice(), map_timeline_row_local) {
                for e in rows {
                    if seen.insert(e.id) {
                        if e.occurred_ms >= MIN_VALID_WORK_MS && anchor_linked_times.len() < 16 {
                            anchor_linked_times.push(e.occurred_ms);
                        }
                        out.push(e);
                    }
                }
            }
        }
        // 3. Target period slice (when query specifies e.g. "2026年3月")
        if let Some((y_opt, m)) = target_period {
            let pat = match y_opt {
                Some(y) => format!("{y:04}-{m:02}-%"),
                None => format!("%-{m:02}-%"),
            };
            let sql = format!(
                "SELECT {TL_COLS} FROM kbg_timeline_entries
                 WHERE deleted=0 AND entry_type!='tombstone' AND occurred_date LIKE ?1
                 ORDER BY occurred_ms DESC LIMIT 32"
            );
            if let Ok(rows) = db.query_map(&sql, [pat], map_timeline_row_local) {
                for e in rows {
                    if seen.insert(e.id) {
                        out.push(e);
                    }
                }
            }
        }
        // 4. Compact recent window (16 rows when anchors are present & non-broad, 64 otherwise)
        let recent_limit = if anchors.is_empty() || broad_recency {
            64
        } else {
            16
        };
        let sql_recent = format!(
            "SELECT {TL_COLS} FROM kbg_timeline_entries
             WHERE deleted=0 AND entry_type!='tombstone'
             ORDER BY occurred_ms DESC LIMIT {recent_limit}"
        );
        let mut oldest_recent_ms = i64::MAX;
        if let Ok(rows) = db.query_map(&sql_recent, [], map_timeline_row_local) {
            for e in rows {
                if e.occurred_ms < oldest_recent_ms {
                    oldest_recent_ms = e.occurred_ms;
                }
                if seen.insert(e.id) {
                    out.push(e);
                }
            }
        }
        // 5. Paired `±45 min` temporal neighbors for older anchor episodes (captures unlinked
        //    Q1-Q3 Screen OCR slides paired with a project-linked voice meeting!)
        let older_times: Vec<i64> = anchor_linked_times
            .into_iter()
            .filter(|&t| t < oldest_recent_ms)
            .take(10)
            .collect();
        if !older_times.is_empty() {
            let mut clauses = Vec::new();
            let mut bounds: Vec<i64> = Vec::with_capacity(older_times.len() * 2);
            for (idx, t) in older_times.into_iter().enumerate() {
                let p1 = idx * 2 + 1;
                let p2 = p1 + 1;
                clauses.push(format!("(occurred_ms BETWEEN ?{p1} AND ?{p2})"));
                bounds.push(t.saturating_sub(CROSS_MODAL_WINDOW_MS));
                bounds.push(t.saturating_add(CROSS_MODAL_WINDOW_MS));
            }
            let sql = format!(
                "SELECT {TL_COLS} FROM kbg_timeline_entries
                 WHERE deleted=0 AND entry_type!='tombstone' AND ({})
                 ORDER BY occurred_ms DESC LIMIT 24",
                clauses.join(" OR ")
            );
            let params: Vec<&dyn rusqlite::ToSql> =
                bounds.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
            if let Ok(rows) = db.query_map(&sql, params.as_slice(), map_timeline_row_local) {
                for e in rows {
                    if seen.insert(e.id) {
                        out.push(e);
                    }
                }
            }
        }
        Ok(())
    });

    out.sort_by(|a, b| b.occurred_ms.cmp(&a.occurred_ms).then_with(|| a.id.cmp(&b.id)));
    out
}

struct LoadedBookmark {
    source_id: Option<String>,
    raw_timeline_entry_id: Option<String>,
    cand: RawCandidate,
}

fn load_audio_bookmarks_scoped(
    kb: &KbStore,
    loaded_tl_ids: &[String],
    episode_times: &[i64],
    empty_anchor_needles: &[String],
    include_recent_fallback: bool,
) -> Vec<LoadedBookmark> {
    let mut rows: Vec<(
        String,
        Option<String>,
        Option<String>,
        i64,
        String,
        String,
        String,
        i64,
    )> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let map_bm = |r: &rusqlite::Row<'_>| {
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
    };
    let _ = kb.storage_reader().query(|db| {
        if !empty_anchor_needles.is_empty() {
            let mut clauses: Vec<String> = Vec::new();
            let mut str_params: Vec<String> = Vec::new();
            if !loaded_tl_ids.is_empty() {
                let cap_ids: Vec<&String> = loaded_tl_ids.iter().take(24).collect();
                let ph = (1..=cap_ids.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                clauses.push(format!("timeline_entry_id IN ({ph})"));
                str_params.extend(cap_ids.into_iter().cloned());
            }
            for needle in empty_anchor_needles.iter().take(4) {
                let p = str_params.len() + 1;
                str_params.push(format!("%{needle}%"));
                clauses.push(format!("(label LIKE ?{p} OR note LIKE ?{p})"));
            }
            let sql = format!(
                "SELECT id, source_id, timeline_entry_id, offset_ms, label, category, note, created_at
                 FROM kbg_audio_bookmarks
                 WHERE {}
                 ORDER BY created_at DESC LIMIT 16",
                clauses.join(" OR ")
            );
            let params: Vec<&dyn rusqlite::ToSql> =
                str_params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            if let Ok(found) = db.query_map(&sql, params.as_slice(), map_bm) {
                for row in found {
                    if seen.insert(row.0.clone()) {
                        rows.push(row);
                    }
                }
            }
            return Ok(());
        }
        if !loaded_tl_ids.is_empty() || !episode_times.is_empty() {
            let mut clauses: Vec<String> = Vec::new();
            let mut str_params: Vec<String> = Vec::new();
            let mut int_params: Vec<i64> = Vec::new();
            if !loaded_tl_ids.is_empty() {
                let cap_ids: Vec<&String> = loaded_tl_ids.iter().take(40).collect();
                let ph = (1..=cap_ids.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                clauses.push(format!("timeline_entry_id IN ({ph})"));
                str_params.extend(cap_ids.into_iter().cloned());
            }
            let base = str_params.len();
            for (idx, &t) in episode_times.iter().take(10).enumerate() {
                let p1 = base + idx * 2 + 1;
                let p2 = p1 + 1;
                clauses.push(format!("(created_at BETWEEN ?{p1} AND ?{p2})"));
                int_params.push(t.saturating_sub(CROSS_MODAL_WINDOW_MS));
                int_params.push(t.saturating_add(CROSS_MODAL_WINDOW_MS));
            }
            let sql = format!(
                "SELECT id, source_id, timeline_entry_id, offset_ms, label, category, note, created_at
                 FROM kbg_audio_bookmarks
                 WHERE {}
                 ORDER BY created_at DESC LIMIT 32",
                clauses.join(" OR ")
            );
            let mut params: Vec<&dyn rusqlite::ToSql> =
                Vec::with_capacity(str_params.len() + int_params.len());
            for s in &str_params {
                params.push(s as &dyn rusqlite::ToSql);
            }
            for v in &int_params {
                params.push(v as &dyn rusqlite::ToSql);
            }
            if let Ok(found) = db.query_map(&sql, params.as_slice(), map_bm) {
                for row in found {
                    if seen.insert(row.0.clone()) {
                        rows.push(row);
                    }
                }
            }
        }
        if include_recent_fallback || rows.is_empty() {
            let cap = if include_recent_fallback { 32 } else { 12 };
            let sql = format!(
                "SELECT id, source_id, timeline_entry_id, offset_ms, label, category, note, created_at
                 FROM kbg_audio_bookmarks
                 ORDER BY created_at DESC
                 LIMIT {cap}"
            );
            if let Ok(found) = db.query_map(&sql, [], map_bm) {
                for row in found {
                    if seen.insert(row.0.clone()) {
                        rows.push(row);
                    }
                }
            }
        }
        Ok(())
    });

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

#[allow(clippy::too_many_arguments)]
fn load_screen_visuals_scoped(
    kb: &KbStore,
    perception: Option<&PerceptionStore>,
    use_sqlite_scoped: bool,
    loaded_tl_ids: &BTreeSet<String>,
    episode_times: &[i64],
    anchor_needles: &[String],
    dist_asc: &BTreeSet<String>,
    empty_anchor_needles: &[String],
    include_kw_and_recent: bool,
) -> Vec<RawCandidate> {
    let mut out = Vec::new();
    // Prefer the fast scoped SQLite `WHERE` query on `pcp_event_visuals` whenever the shared
    // profile DB holds `pcp_event_visuals` rows (avoiding loading all 100+ visuals into a fresh
    // `BTreeMap` via `pcp.list_event_visuals()` on every query); fall back to `PerceptionStore`
    // only when `pcp` resides in a separate DB without rows in `kb`.
    if !use_sqlite_scoped {
        let matches_time_or_text =
            |ev_id: &str, updated_ms: i64, label: &str, summary: &str| -> bool {
                if loaded_tl_ids.contains(ev_id) {
                    return true;
                }
                if updated_ms >= MIN_VALID_WORK_MS
                    && episode_times
                        .iter()
                        .any(|&t| (t - updated_ms).abs() <= CROSS_MODAL_WINDOW_MS)
                {
                    return true;
                }
                if anchor_needles.is_empty() && dist_asc.is_empty() {
                    return true;
                }
                let hay_lc = format!("{} {}", fast_lowercase(label), fast_lowercase(summary));
                anchor_needles
                    .iter()
                    .any(|n| hay_lc.contains(&fast_lowercase(n)))
                    || dist_asc.iter().any(|w| contains_ascii_word(&hay_lc, w))
            };
        if let Some(pcp) = perception
            && let Ok(visuals) = pcp.list_event_visuals()
        {
            for (_, v) in visuals {
                let summary = v.visual_summary.unwrap_or_default();
                let label = v.window_label.unwrap_or_else(|| "屏幕画面".into());
                if summary.trim().is_empty() && label.trim().is_empty() {
                    continue;
                }
                if !matches_time_or_text(&v.event_id, v.updated_ms, &label, &summary) {
                    continue;
                }
                let date = format_work_date(v.updated_ms);
                let time =
                    crate::folder_organizer::shanghai_ymd_hm(v.updated_ms).map(|(_, _, _, _, hm)| hm);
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
        }
        return out;
    }

    // Fallback: single combined anchor-scoped SQLite query on `pcp_event_visuals` (linked
    // event_ids + paired ±45m windows + optional keyword/ASCII matches) so Q1-Q3 slides never
    // drop past a row cap AND per-query overhead stays <1ms!
    let mut rows: Vec<(String, Option<String>, Option<String>, i64)> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let map_vis = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, i64>(3)?,
        ))
    };
    let _ = kb.storage_reader().query(|db| {
        if !empty_anchor_needles.is_empty() {
            let mut clauses: Vec<String> = Vec::new();
            let mut str_params: Vec<String> = Vec::new();
            if !loaded_tl_ids.is_empty() {
                let cap_ids: Vec<&String> = loaded_tl_ids.iter().take(24).collect();
                let ph = (1..=cap_ids.len())
                    .map(|i| format!("?{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                clauses.push(format!("event_id IN ({ph})"));
                str_params.extend(cap_ids.into_iter().cloned());
            }
            for needle in empty_anchor_needles.iter().take(4) {
                let p = str_params.len() + 1;
                str_params.push(format!("%{needle}%"));
                clauses.push(format!("(window_label LIKE ?{p} OR visual_summary LIKE ?{p})"));
            }
            let sql = format!(
                "SELECT event_id, window_label, visual_summary, updated_ms
                 FROM pcp_event_visuals
                 WHERE visual_summary IS NOT NULL AND TRIM(visual_summary) != ''
                   AND ({})
                 ORDER BY updated_ms DESC LIMIT 16",
                clauses.join(" OR ")
            );
            let params: Vec<&dyn rusqlite::ToSql> =
                str_params.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            if let Ok(found) = db.query_map(&sql, params.as_slice(), map_vis) {
                for row in found {
                    if seen.insert(row.0.clone()) {
                        rows.push(row);
                    }
                }
            }
            return Ok(());
        }
        let mut clauses: Vec<String> = Vec::new();
        let mut str_params: Vec<String> = Vec::new();
        let mut int_params: Vec<i64> = Vec::new();
        if !loaded_tl_ids.is_empty() {
            let cap_ids: Vec<&String> = loaded_tl_ids.iter().take(40).collect();
            let ph = (1..=cap_ids.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(",");
            clauses.push(format!("event_id IN ({ph})"));
            str_params.extend(cap_ids.into_iter().cloned());
        }
        if include_kw_and_recent || !dist_asc.is_empty() {
            for n in anchor_needles.iter().take(2) {
                let p = str_params.len() + 1;
                str_params.push(format!("%{n}%"));
                clauses.push(format!("(window_label LIKE ?{p} OR visual_summary LIKE ?{p})"));
            }
            for w in dist_asc.iter().take(2) {
                if w.len() >= 3 {
                    let p = str_params.len() + 1;
                    str_params.push(format!("%{w}%"));
                    clauses.push(format!("(window_label LIKE ?{p} OR visual_summary LIKE ?{p})"));
                }
            }
        }
        let base = str_params.len();
        for (idx, &t) in episode_times.iter().take(10).enumerate() {
            let p1 = base + idx * 2 + 1;
            let p2 = p1 + 1;
            clauses.push(format!("(updated_ms BETWEEN ?{p1} AND ?{p2})"));
            int_params.push(t.saturating_sub(CROSS_MODAL_WINDOW_MS));
            int_params.push(t.saturating_add(CROSS_MODAL_WINDOW_MS));
        }
        if !clauses.is_empty() {
            let sql = format!(
                "SELECT event_id, window_label, visual_summary, updated_ms
                 FROM pcp_event_visuals
                 WHERE visual_summary IS NOT NULL AND TRIM(visual_summary) != ''
                   AND ({})
                 ORDER BY updated_ms DESC LIMIT 32",
                clauses.join(" OR ")
            );
            let mut params: Vec<&dyn rusqlite::ToSql> =
                Vec::with_capacity(str_params.len() + int_params.len());
            for s in &str_params {
                params.push(s as &dyn rusqlite::ToSql);
            }
            for v in &int_params {
                params.push(v as &dyn rusqlite::ToSql);
            }
            if let Ok(found) = db.query_map(&sql, params.as_slice(), map_vis) {
                for row in found {
                    if seen.insert(row.0.clone()) {
                        rows.push(row);
                    }
                }
            }
        }
        if include_kw_and_recent || rows.is_empty() {
            let cap = if include_kw_and_recent { 24 } else { 12 };
            let sql = format!(
                "SELECT event_id, window_label, visual_summary, updated_ms
                 FROM pcp_event_visuals
                 WHERE visual_summary IS NOT NULL AND TRIM(visual_summary) != ''
                 ORDER BY updated_ms DESC
                 LIMIT {cap}"
            );
            if let Ok(found) = db.query_map(&sql, [], map_vis) {
                for row in found {
                    if seen.insert(row.0.clone()) {
                        rows.push(row);
                    }
                }
            }
        }
        Ok(())
    });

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
    let (has_timeline, has_bookmarks, has_pcp_table, has_tl_archives) = kb
        .storage_reader()
        .query(|db| {
            db.query_row(
                "SELECT
                    EXISTS(SELECT 1 FROM kbg_timeline_entries WHERE deleted=0 LIMIT 1),
                    EXISTS(SELECT 1 FROM kbg_audio_bookmarks LIMIT 1),
                    EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='pcp_event_visuals'),
                    EXISTS(SELECT 1 FROM kbg_archives WHERE target_kind='timeline' AND archived=1 LIMIT 1)",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? != 0,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, i64>(2)? != 0,
                        r.get::<_, i64>(3)? != 0,
                    ))
                },
            )
        })
        .unwrap_or((false, false, false, false));
    let has_kb_pcp_rows = has_pcp_table
        && allow_screen
        && (allow_sqlite_screen || perception.is_some())
        && kb
            .storage_reader()
            .query(|db| {
                db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pcp_event_visuals WHERE visual_summary IS NOT NULL AND TRIM(visual_summary) != '' LIMIT 1)",
                    [],
                    |r| Ok(r.get::<_, i64>(0)? != 0),
                )
            })
            .unwrap_or(false);
    let has_pcp_visuals = allow_screen && (has_kb_pcp_rows || perception.is_some());

    if !has_timeline && !has_bookmarks && !has_pcp_visuals {
        return CrossModalFusionResult::default();
    }

    let q_lc = query.trim().to_lowercase();
    let weekly_scope = crate::kb_context::query_has_weekly_scope(query);
    let broad_recency = crate::kb_context::is_broad_recency_work_query(query);
    let has_cm_cue = crate::kb_context::query_has_cross_modal_cue(query);
    let (q_bg, q_asc) = extract_terms(&q_lc);
    let (dist_bg, dist_asc) = extract_distinctive_terms(&q_lc);
    let empty_anchor_needles: Vec<String> = if anchors.is_empty()
        && !broad_recency
        && target_period.is_none()
    {
        let mut ns: Vec<String> = Vec::with_capacity(4);
        for w in dist_asc.iter().take(2) {
            if w.len() >= 2 {
                ns.push(w.clone());
            }
        }
        for bg in dist_bg.iter() {
            if ns.len() >= 4 {
                break;
            }
            if !ns.iter().any(|x| x == bg) {
                ns.push(bg.clone());
            }
        }
        if ns.is_empty() {
            for bg in q_bg.iter().take(3) {
                ns.push(bg.clone());
            }
        }
        ns
    } else {
        Vec::new()
    };

    let archives = if has_timeline && has_tl_archives {
        kb.list_archives().unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let allow_tl_pred = scope.and_then(|s| s.allow_timeline);
    let mut allowed_timeline_ids: BTreeSet<String> = BTreeSet::new();
    let mut denied_timeline_ids: BTreeSet<String> = BTreeSet::new();
    let mut timeline: Vec<StoredTimelineEntry> = Vec::new();
    let mut anchor_episode_times: Vec<i64> = Vec::new();
    if has_timeline {
        let raw_tls = load_scoped_timeline_entries(
            kb,
            anchors,
            merges,
            target_period,
            &dist_asc,
            &empty_anchor_needles,
            broad_recency,
            has_cm_cue,
        );
        let anchor_id_set: BTreeSet<&str> = anchors.iter().map(|a| a.id).collect();
        for e in raw_tls {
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
            let tid_str = e.id.to_string();
            allowed_timeline_ids.insert(tid_str);
            if e.occurred_ms >= MIN_VALID_WORK_MS
                && anchor_episode_times.len() < 24
                && e.project_id
                    .as_deref()
                    .is_some_and(|p| anchor_id_set.contains(KbStore::resolve_merge_target(merges, p).as_str()))
            {
                anchor_episode_times.push(e.occurred_ms);
            }
            if timeline.len() < 160 {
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

    let loaded_tl_vec: Vec<String> = allowed_timeline_ids.iter().cloned().collect();
    let need_recent_fallback = anchors.is_empty() || broad_recency;
    if has_bookmarks {
        let allow_bm_pred = scope.and_then(|s| s.allow_bookmark);
        for bm in load_audio_bookmarks_scoped(
            kb,
            &loaded_tl_vec,
            &anchor_episode_times,
            &empty_anchor_needles,
            need_recent_fallback,
        ) {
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
        let anchor_needles: Vec<String> = anchors
            .iter()
            .take(4)
            .filter_map(|a| {
                let p = a.title.split(['(', '（']).next().unwrap_or(a.title).trim();
                (p.chars().count() >= 2).then(|| p.to_owned())
            })
            .collect();
        for vis in load_screen_visuals_scoped(
            kb,
            perception,
            has_kb_pcp_rows,
            &allowed_timeline_ids,
            &anchor_episode_times,
            &anchor_needles,
            &dist_asc,
            &empty_anchor_needles,
            need_recent_fallback || has_cm_cue,
        ) {
            if exclude_historical && node_is_historical(&vis.tags, vis.occurred_ms, ref_now_ms) {
                continue;
            }
            raw_cands.push(vis);
        }
    }

    if raw_cands.is_empty() {
        return CrossModalFusionResult::default();
    }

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
        let title_lc = fast_lowercase(&cand.title);
        let body_lc = fast_lowercase(&cand.body);
        let hay_orig = format!("{} {}", cand.title, cand.body);
        let hay_lc = format!("{title_lc} {body_lc}");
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

        // Signal C: Direct query match (reusing pre-lowercased title/body; skips vectorization
        // on unlinked candidates with 0 distinctive hits)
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
            &title_lc,
            &body_lc,
            !linked_nodes.is_empty(),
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
        } else if weekly_scope && cand.occurred_ms >= MIN_VALID_WORK_MS {
            if ref_now_ms.saturating_sub(cand.occurred_ms) <= crate::kb_context::WEEKLY_WINDOW_MS {
                score += 0.18;
                reasons.push("本周动态".into());
            } else {
                score = (score - 0.08).max(0.0);
            }
        }

        let total_dist = dist_bg.len() + dist_asc.len();
        let unmatched_concrete_ascii = !dist_asc.is_empty()
            && !dist_asc
                .iter()
                .any(|w| contains_ascii_word_or_camel(&hay_orig, &hay_lc, w));
        let direct_grounded = if !linked_nodes.is_empty() {
            !unmatched_concrete_ascii || has_cm_cue
        } else if unmatched_concrete_ascii {
            false
        } else if anchors.is_empty() && total_dist >= 5 {
            dist_hits >= 2
                && (dist_hits as f64 / total_dist as f64) >= 0.28
                && q_aff >= 0.42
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
            let proj_i = scored[i]
                .cand
                .project_id
                .as_deref()
                .map(|p| KbStore::resolve_merge_target(merges, p));
            let proj_j = scored[j]
                .cand
                .project_id
                .as_deref()
                .map(|p| KbStore::resolve_merge_target(merges, p));
            let conflicting_projects =
                matches!((proj_i.as_deref(), proj_j.as_deref()), (Some(a), Some(b)) if a != b);
            let within_episode =
                !conflicting_projects && delta_ms.is_some_and(|d| d <= CROSS_MODAL_WINDOW_MS);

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
                        let boost = if explicit_parent {
                            0.42
                        } else if delta_min.is_some_and(|m| m <= 30) {
                            (0.36 * decay).max(0.24)
                        } else {
                            0.30 * decay
                        };
                        temporal_boosts.push((j, boost, reason, scored[i].linked_nodes.clone()));
                    } else if scored[j].direct_grounded {
                        // Cross-modal corroboration bonus when two grounded modalities agree!
                        // If a paired modality (e.g. a Screen OCR slide within +/-45 min of a
                        // project-linked voice meeting) has no explicit node links yet, inherit
                        // the paired episode's node anchors so cross-modal contradiction detection
                        // groups Document + Screen + Voice under the same canonical project.
                        let inherited = if (explicit_parent || within_episode)
                            && scored[j].linked_nodes.is_empty()
                        {
                            scored[i].linked_nodes.clone()
                        } else {
                            Vec::new()
                        };
                        temporal_boosts.push((j, 0.14, "跨模态相互印证".into(), inherited));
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
    for idx in &chosen_indices {
        let s = &grounded[*idx];
        chosen_ids.insert(s.cand.id.clone());
        raw_intel_meta.insert(
            s.cand.id.clone(),
            CrossModalIntelMeta {
                kind: s.cand.entry_type.clone(),
                full_body: s.cand.body.clone(),
                tags: s.cand.tags.clone(),
                todo_status: s.cand.todo_status.clone(),
                person_ids: s.cand.person_ids.clone(),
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

    // Collect up to 16 allowed, anchor-linked closure records outside top-K `items` so completed
    // commitments stay accurately reconciled even when >= 6 other timeline items outrank them.
    let mut extra_closures: Vec<CrossModalClosureRecord> = Vec::new();
    for (idx, s) in grounded.iter().enumerate() {
        if extra_closures.len() >= 16 {
            break;
        }
        if chosen_indices.contains(&idx) || s.linked_nodes.is_empty() {
            continue;
        }
        if crate::kb_context::intel::is_completion_or_cancel_statement(&s.cand.body)
            || crate::kb_context::intel::is_completion_or_cancel_statement(&s.cand.title)
        {
            extra_closures.push(CrossModalClosureRecord {
                id: s.cand.id.clone(),
                title: s.cand.title.clone(),
                body: s.cand.body.clone(),
                occurred_date: s.cand.occurred_date.clone(),
                occurred_ms: s.cand.occurred_ms,
                person_ids: s.cand.person_ids.clone(),
            });
        }
    }

    links.retain(|l| chosen_ids.contains(&l.item_a_id) && chosen_ids.contains(&l.item_b_id));
    links.truncate(8);

    CrossModalFusionResult {
        items,
        links,
        raw_intel_meta,
        extra_closures,
    }
}
