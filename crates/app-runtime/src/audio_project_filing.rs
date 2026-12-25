//! Track 2d: Project-aware voice recording filing, proactive disambiguation,
//! and short-noise audio cleanup.
use crate::{
    kb_index,
    kb_store::{KbStore, StoredKbEdge, StoredKbNode, now_ms},
    perception_coalescer::{CLEANUP_SHORT_NOISE_MAX_MS, is_short_noise_transcript},
};
use memoweave_desktop::{
    AudioAttributionOption, AudioAttributionResolution, PendingAudioAttribution, UiError, error,
};
use memoweave_domain::{EntityId, RunId};
use memoweave_ingestion::SourceStore;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_policy::UseScope;
use memoweave_storage::rusqlite;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const AUTO_LINK_MIN_CONFIDENCE: f32 = 0.62;
pub const AUTO_LINK_MIN_MARGIN: f32 = 0.12;
pub const UNRELATED_MAX_CONFIDENCE: f32 = 0.25;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredCandidate {
    project_id: String,
    project_title: String,
    confidence: f32,
}

#[derive(Debug, Clone)]
struct ActiveProject {
    id: String,
    title: String,
    aliases: Vec<String>,
    terms: BTreeSet<String>,
    synonym_groups: BTreeSet<usize>,
    vector: [f32; kb_index::HASH_VEC_DIMS],
}

#[derive(Debug, Clone, PartialEq)]
pub enum AudioFilingOutcome {
    AutoLinked {
        attribution_id: String,
        project_id: String,
        project_title: String,
        confidence: f32,
    },
    StandaloneArchived {
        attribution_id: String,
        confidence: f32,
    },
    PendingConfirm {
        attribution_id: String,
        top_confidence: f32,
        candidate_count: usize,
    },
}

fn short_hash(s: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(s.as_bytes()));
    hex.chars().take(16).collect()
}

fn format_recorded_at(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_else(chrono::Utc::now)
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

fn truncate_excerpt(text: &str, max_chars: usize) -> String {
    let clean = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let count = clean.chars().count();
    if count <= max_chars {
        clean
    } else {
        format!(
            "{}…",
            clean.chars().take(max_chars.saturating_sub(1)).collect::<String>()
        )
    }
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom <= 1e-6 {
        0.0
    } else {
        (dot / denom).clamp(0.0, 1.0)
    }
}

fn collect_active_projects(kb: &KbStore, memory: &MemoryRepository) -> Vec<ActiveProject> {
    let archives = kb.list_archives().unwrap_or_default();
    let merges = kb.list_merges().unwrap_or_default();
    let overrides = kb.list_overrides().unwrap_or_default();
    let is_archived = |id: &str| {
        archives
            .get(&("node".into(), id.to_owned()))
            .is_some_and(|a| a.archived)
    };
    let is_merged_away = |id: &str| {
        merges
            .get(id)
            .is_some_and(|t| KbStore::resolve_merge_target(&merges, t) != id)
    };

    let mut by_id: BTreeMap<String, ActiveProject> = BTreeMap::new();
    let mut insert_project = |id: String,
                              title: String,
                              aliases: Vec<String>,
                              tags: Vec<String>,
                              summary: String| {
        if by_id.contains_key(&id) {
            return;
        }
        let clean_title = title.trim().to_owned();
        if clean_title.is_empty() {
            return;
        }
        let combined = format!(
            "{} {} {} {}",
            clean_title,
            aliases.join(" "),
            tags.join(" "),
            summary
        );
        let (bg, ascii) = kb_index::extract_terms(&combined);
        let mut terms = bg;
        terms.extend(ascii);
        let synonym_groups = kb_index::match_synonym_groups(&combined.to_lowercase());
        let vector = kb_index::compute_node_vector(&clean_title, &aliases, &tags, &summary);
        by_id.insert(
            id.clone(),
            ActiveProject {
                id,
                title: clean_title,
                aliases,
                terms,
                synonym_groups,
                vector,
            },
        );
    };

    for node in kb.list_nodes(false).unwrap_or_default() {
        if is_archived(&node.id) || is_merged_away(&node.id) {
            continue;
        }
        let ov = overrides.get(&node.id);
        if ov.is_some_and(|o| o.deleted) {
            continue;
        }
        let kind = ov.and_then(|o| o.kind.as_deref()).unwrap_or(&node.kind);
        let tags = ov.and_then(|o| o.tags.clone()).unwrap_or(node.tags);
        let is_project = kind == "project" || tags.iter().any(|t| t == "推进项目");
        if !is_project {
            continue;
        }
        let title = ov.and_then(|o| o.title.clone()).unwrap_or(node.title);
        let aliases = ov.and_then(|o| o.aliases.clone()).unwrap_or(node.aliases);
        let summary = ov.and_then(|o| o.summary.clone()).unwrap_or(node.summary);
        insert_project(node.id, title, aliases, tags, summary);
    }

    for entry in memory.list_entities(1000).unwrap_or_default() {
        if entry.entity.kind != EntityKind::Project || entry.entity.redirected_to.is_some() {
            continue;
        }
        let nid = format!("entity:{}", entry.entity.id);
        if is_archived(&nid) || is_merged_away(&nid) {
            continue;
        }
        let ov = overrides.get(&nid);
        if ov.is_some_and(|o| o.deleted) {
            continue;
        }
        let title = ov
            .and_then(|o| o.title.clone())
            .unwrap_or_else(|| entry.entity.name.clone());
        let mut aliases = entry.entity.aliases.clone();
        if let Some(ov_aliases) = ov.and_then(|o| o.aliases.as_ref()) {
            for a in ov_aliases {
                let clean = a.trim();
                if !clean.is_empty()
                    && !aliases.iter().any(|x| x.trim().eq_ignore_ascii_case(clean))
                {
                    aliases.push(clean.to_owned());
                }
            }
        }
        let tags = ov.and_then(|o| o.tags.clone()).unwrap_or_default();
        let summary = ov.and_then(|o| o.summary.clone()).unwrap_or_default();
        insert_project(nid, title, aliases, tags, summary);
    }

    by_id.into_values().collect()
}

fn score_project_against_transcript(
    project: &ActiveProject,
    transcript: &str,
    transcript_lc: &str,
    t_terms: &BTreeSet<String>,
    t_syns: &BTreeSet<usize>,
    t_vec: &[f32],
    fts_boost: f32,
) -> (f32, Option<String>) {
    let mut best: f32 = 0.0;
    let mut exact_phrase_hit: Option<String> = None;

    // 1. Exact / word-boundary substring match on project title, bilingual parenthetical aliases, or explicit aliases.
    let title_lc = project.title.to_lowercase();
    let title_chars = title_lc.chars().count();
    if title_chars >= 2 && kb_index::contains_exact_phrase(transcript_lc, &title_lc) {
        best = best.max(if title_chars >= 4 { 0.90 } else { 0.80 });
        exact_phrase_hit = Some(title_lc.clone());
    }
    let all_aliases =
        crate::kb_context::dedup_resolver::extract_bilingual_aliases(&project.title, &project.aliases);
    for alias in &all_aliases {
        let al = alias.trim().to_lowercase();
        let ac = al.chars().count();
        if ac >= 2 && al != title_lc && kb_index::contains_exact_phrase(transcript_lc, &al) {
            best = best.max(if ac >= 4 { 0.86 } else { 0.76 });
            if exact_phrase_hit
                .as_ref()
                .is_none_or(|prev| ac > prev.chars().count())
            {
                exact_phrase_hit = Some(al);
            }
        }
    }

    // 1b. Corroborated ASR phonetic / Mandarin fuzzy-pinyin match (e.g. "星乔迁移工程" / "新桥迁移工程" -> "星桥迁移工程").
    if best < 0.72 {
        let ph = kb_index::phonetic_title_match_score(transcript, &project.title, &all_aliases);
        if ph >= 0.70 {
            best = best.max((0.68 + (ph as f32 - 0.70) * 0.45).min(0.82));
        }
    }

    // 1c. Same-family version / phase / environment variant-token alignment guard:
    //     boost when the project's variant slot is explicitly spoken, and penalize ONLY when the
    //     transcript explicitly names a DIFFERENT token from the SAME variant family (e.g. spoken
    //     "二期" vs project "一期"), never penalizing unrelated cross-family words ("2026"/"压测").
    if let Some((_, proj_var)) =
        crate::kb_context::dedup_resolver::strip_variant_suffix_or_prefix(&title_lc)
    {
        if crate::kb_context::dedup_resolver::transcript_matches_variant_slot(
            transcript_lc,
            &proj_var,
        ) {
            if best >= 0.40 {
                best = (best + 0.08).clamp(0.0, 0.99);
            }
        } else if crate::kb_context::dedup_resolver::has_conflicting_same_family_variant(
            transcript_lc,
            &proj_var,
        ) {
            best = (best - 0.18).max(0.0);
        }
    }

    // Also match core stripped title (e.g. "账单压降专项" -> "账单压降").
    let core_title = title_lc
        .trim_end_matches("专项")
        .trim_end_matches("项目")
        .trim_end_matches("计划")
        .trim_end_matches("分析")
        .trim();
    if core_title.chars().count() >= 3
        && core_title != title_lc
        && transcript_lc.contains(core_title)
    {
        best = best.max(0.76);
    }

    // 2. Keyword / CJK bigram overlap between project terms and transcript.
    if !project.terms.is_empty() && !t_terms.is_empty() {
        let overlap = project.terms.intersection(t_terms).count();
        if overlap > 0 {
            let proj_cov = overlap as f32 / (project.terms.len().min(12) as f32);
            let trans_cov = overlap as f32 / (t_terms.len().min(16) as f32);
            let lexical = (0.65 * proj_cov + 0.35 * trans_cov).clamp(0.0, 1.0);
            // Weight lexical coverage conservatively so a single incidental bigram lands in ambiguous band.
            let lex_score = if overlap == 1 && title_chars >= 4 {
                (lexical * 0.48).min(0.46)
            } else {
                (lexical * 0.82).min(0.78)
            };
            best = best.max(lex_score);
        }
    }

    // 3. Domain synonym overlap + hashed vector cosine + FTS5 boost.
    let syn_overlap = project.synonym_groups.intersection(t_syns).count();
    let syn_bonus = if syn_overlap > 0 {
        (syn_overlap as f32 * 0.14).min(0.28)
    } else {
        0.0
    };
    let vec_sim = cosine(&project.vector, t_vec);
    let semantic_blend = (vec_sim * 0.55 + fts_boost * 0.35 + syn_bonus).clamp(0.0, 0.72);
    if best > 0.0 {
        best = (best + (fts_boost * 0.08 + vec_sim * 0.06)).clamp(0.0, 0.99);
    } else if !transcript.trim().is_empty() {
        best = semantic_blend;
    }

    (best.clamp(0.0, 1.0), exact_phrase_hit)
}

/// Finds active, strictly unambiguous `person` nodes explicitly mentioned in `transcript`.
/// Refuses to link any person core shared by >= 2 active homonyms (e.g. two `"王主任"`s) or
/// ambiguous 2-char Chinese suffixes (`"小明"` when both `"王小明"` & `"李小明"` exist),
/// guaranteeing zero false merges or homonym mis-attributions.
fn find_unambiguous_mentioned_person_ids(kb: &KbStore, transcript: &str) -> Vec<String> {
    let t_lc = transcript.trim().to_lowercase();
    if t_lc.chars().count() < 2 {
        return Vec::new();
    }
    let archives = kb.list_archives().unwrap_or_default();
    let merges = kb.list_merges().unwrap_or_default();
    let overrides = kb.list_overrides().unwrap_or_default();
    let active_persons = kb
        .list_active_nodes_by_kind(&["person"], 256)
        .unwrap_or_default();

    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    let mut alias_owner_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut zh_suffix_owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for p in active_persons {
        if KbStore::resolve_merge_target(&merges, &p.id) != p.id
            || archives
                .get(&("node".into(), p.id.clone()))
                .is_some_and(|a| a.archived)
            || overrides.get(&p.id).is_some_and(|o| o.deleted)
        {
            continue;
        }
        let title = overrides
            .get(&p.id)
            .and_then(|o| o.title.as_deref())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&p.title);
        let raw_aliases = overrides
            .get(&p.id)
            .and_then(|o| o.aliases.as_deref())
            .unwrap_or(&p.aliases);
        let aliases =
            crate::kb_context::dedup_resolver::extract_bilingual_aliases(title, raw_aliases);
        for al in &aliases {
            let al_lc = al.to_lowercase();
            *alias_owner_counts.entry(al_lc).or_default() += 1;
            let chars: Vec<char> = al.chars().collect();
            if chars.len() == 3 && chars.iter().all(|&c| kb_index::is_han(c)) {
                let suf: String = chars[1..].iter().collect();
                zh_suffix_owners.entry(suf).or_default().insert(al.clone());
            }
        }
        entries.push((p.id, aliases));
    }

    let mut matched = Vec::new();
    let q_py_runs = if transcript.chars().filter(|&c| kb_index::is_han(c)).take(3).count() >= 3 {
        kb_index::han_pinyin_runs_for_query(transcript)
    } else {
        Vec::new()
    };
    for (id, aliases) in entries {
        let exact_hit = aliases.iter().any(|al| {
            let al_lc = al.to_lowercase();
            if al_lc.chars().count() < 2 {
                return false;
            }
            if alias_owner_counts.get(&al_lc).copied().unwrap_or(0) > 1 {
                return false;
            }
            let chars: Vec<char> = al.chars().collect();
            if chars.len() == 2
                && chars.iter().all(|&c| kb_index::is_han(c))
                && zh_suffix_owners
                    .get(al)
                    .is_some_and(|owners| owners.len() > 1)
            {
                return false;
            }
            kb_index::contains_exact_phrase(&t_lc, &al_lc)
        });
        // Strictly unambiguous 3+ char ASR phonetic person hit (same surname, zero homonyms)
        let phonetic_hit = !exact_hit
            && !q_py_runs.is_empty()
            && aliases.iter().any(|al| {
                let chars: Vec<char> = al.chars().collect();
                let al_lc = al.to_lowercase();
                chars.len() >= 3
                    && chars.iter().all(|&c| kb_index::is_han(c))
                    && alias_owner_counts.get(&al_lc).copied().unwrap_or(0) == 1
                    && q_py_runs.iter().any(|(qc, _)| qc.contains(&chars[0]))
                    && kb_index::phonetic_title_match_score_with_runs(&q_py_runs, al, &[]) >= 0.74
            });
        if (exact_hit || phonetic_hit) && !matched.contains(&id) {
            matched.push(id);
            if matched.len() >= 8 {
                break;
            }
        }
    }
    matched
}

/// Computes cross-modal person->project KG co-occurrence signals for strictly unambiguous persons
/// mentioned in the voice transcript (`owner`/`assigned_to` stronger than `participant`/`belongs_to`).
fn compute_person_project_cooccurrence_boosts(
    kb: &KbStore,
    mentioned_person_ids: &[String],
    project_ids: &BTreeSet<&str>,
) -> BTreeMap<String, f32> {
    let mut boosts: BTreeMap<String, f32> = BTreeMap::new();
    if mentioned_person_ids.is_empty() || project_ids.is_empty() {
        return boosts;
    }
    let merges = kb.list_merges().unwrap_or_default();
    let person_set: BTreeSet<&str> = mentioned_person_ids.iter().map(String::as_str).collect();
    let mut person_to_projects: BTreeMap<String, Vec<(String, f32)>> = BTreeMap::new();

    for edge in kb.list_edges(false).unwrap_or_default() {
        if edge.deleted {
            continue;
        }
        let u = KbStore::resolve_merge_target(&merges, &edge.from_id);
        let v = KbStore::resolve_merge_target(&merges, &edge.to_id);
        let rel = edge.relation.trim().to_ascii_lowercase();
        let weight = match rel.as_str() {
            "owner" | "assigned_to" | "lead" => 0.20f32,
            "participant" | "belongs_to" | "project" | "related_work" => 0.12f32,
            _ => continue,
        };
        if person_set.contains(u.as_str()) && project_ids.contains(v.as_str()) {
            person_to_projects.entry(u).or_default().push((v, weight));
        } else if person_set.contains(v.as_str()) && project_ids.contains(u.as_str()) {
            person_to_projects.entry(v).or_default().push((u, weight));
        }
    }

    for (_, links) in person_to_projects {
        // Unique project link for a mentioned person carries full disambiguation clarity;
        // multi-project owners distribute damped weight so ties never false-link.
        let unique_projects: BTreeSet<&str> = links.iter().map(|(pid, _)| pid.as_str()).collect();
        let scale = if unique_projects.len() == 1 {
            1.0f32
        } else {
            1.0 / (unique_projects.len() as f32).sqrt()
        };
        for (pid, w) in links {
            boosts
                .entry(pid)
                .and_modify(|cur| *cur = (*cur + w * scale).min(0.24))
                .or_insert((w * scale).min(0.24));
        }
    }
    boosts
}

fn attach_audio_to_project(
    kb: &KbStore,
    source_id: &str,
    timeline_entry_id: Option<EntityId>,
    project_id: &str,
    mentioned_person_ids: &[String],
    ts: i64,
) {
    let from_id = if let Some(eid) = timeline_entry_id {
        format!("timeline:{eid}")
    } else {
        format!("source:{source_id}")
    };
    let edge_id = format!(
        "kb-edge:audio-project:{}:{}",
        short_hash(&from_id),
        short_hash(project_id)
    );
    let ev_ids = timeline_entry_id
        .map(|id| vec![id.to_string()])
        .unwrap_or_default();
    let _ = kb.upsert_edge(&StoredKbEdge {
        id: edge_id,
        from_id,
        to_id: project_id.to_owned(),
        relation: "belongs_to".into(),
        relation_label: "归属项目".into(),
        note: Some("语音归属关联".into()),
        origin: "curated".into(),
        evidence_ids: ev_ids.clone(),
        created_ms: ts,
        updated_ms: ts,
        deleted: false,
    });
    if let Some(eid) = timeline_entry_id
        && let Ok(Some(mut entry)) = kb.get_timeline_entry(eid)
        && !entry.deleted
    {
        entry.project_id = Some(project_id.to_owned());
        entry.tags.retain(|t| t != "独立存档");
        for pid in mentioned_person_ids {
            if !entry.person_ids.contains(pid) {
                entry.person_ids.push(pid.clone());
            }
        }
        entry.updated_ms = ts;
        let _ = kb.upsert_timeline_entry(&entry);
    }
    if let Ok(Some(mut proj)) = kb.get_node(project_id)
        && !proj.deleted
    {
        for ev in ev_ids {
            if !proj.evidence_ids.contains(&ev) {
                proj.evidence_ids.push(ev);
            }
        }
        proj.updated_ms = ts;
        let _ = kb.upsert_node(&proj);
    }
}

fn mark_timeline_standalone(kb: &KbStore, timeline_entry_id: Option<EntityId>, ts: i64) {
    if let Some(eid) = timeline_entry_id
        && let Ok(Some(mut entry)) = kb.get_timeline_entry(eid)
        && !entry.deleted
    {
        entry.project_id = None;
        if !entry.tags.iter().any(|t| t == "独立存档") {
            entry.tags.push("独立存档".into());
        }
        entry.updated_ms = ts;
        let _ = kb.upsert_timeline_entry(&entry);
    }
}

fn build_attribution_options(candidates: &[StoredCandidate]) -> Vec<AudioAttributionOption> {
    let mut options = Vec::with_capacity(candidates.len() + 2);
    for (idx, c) in candidates.iter().take(3).enumerate() {
        options.push(AudioAttributionOption {
            id: format!("opt_link_{idx}"),
            label: format!("归入项目「{}」", c.project_title),
            decision: "link_project".into(),
            project_id: Some(c.project_id.clone()),
            confidence: Some((c.confidence * 100.0).round() / 100.0),
            recommended: idx == 0 && c.confidence >= 0.35,
        });
    }
    options.push(AudioAttributionOption {
        id: "opt_standalone".into(),
        label: "单独存档（与项目无关）".into(),
        decision: "standalone".into(),
        project_id: None,
        confidence: None,
        recommended: candidates.first().is_none_or(|c| c.confidence < 0.35),
    });
    options.push(AudioAttributionOption {
        id: "opt_create_project".into(),
        label: "新建独立项目".into(),
        decision: "create_project".into(),
        project_id: None,
        confidence: None,
        recommended: false,
    });
    options
}

/// Evaluates a newly transcribed voice segment against active KG projects,
/// automatically linking high-confidence matches, archiving unrelated speech
/// standalone, and queueing uncertain/ambiguous recordings for proactive user confirmation.
pub(crate) fn evaluate_and_file_audio(
    kb: &KbStore,
    memory: &MemoryRepository,
    source_id: &str,
    timeline_entry_id: Option<EntityId>,
    transcript: &str,
    recorded_at_ms: i64,
) -> Result<AudioFilingOutcome, UiError> {
    let clean = transcript.trim();
    let ts = now_ms();
    let attr_id = format!("aud-attr-{}", RunId::new());
    let excerpt = truncate_excerpt(clean, 140);
    let recorded_at = format_recorded_at(recorded_at_ms);

    let projects = collect_active_projects(kb, memory);
    if projects.is_empty() || clean.is_empty() {
        mark_timeline_standalone(kb, timeline_entry_id, ts);
        persist_attribution(
            kb,
            &attr_id,
            source_id,
            timeline_entry_id,
            &excerpt,
            &recorded_at,
            "standalone_archived",
            None,
            None,
            0.0,
            &[],
            ts,
        )?;
        return Ok(AudioFilingOutcome::StandaloneArchived {
            attribution_id: attr_id,
            confidence: 0.0,
        });
    }

    let _ = kb.ensure_index_synced(64);
    let cleaned_asr = kb_index::strip_asr_spoken_fillers(clean);
    let scoring_text = if cleaned_asr.trim().chars().count() >= 2 {
        cleaned_asr.as_str()
    } else {
        clean
    };
    let transcript_lc = clean.to_lowercase();
    let (bg, ascii) = kb_index::extract_terms(scoring_text);
    let mut t_terms = bg;
    t_terms.extend(ascii);
    let t_syns = kb_index::match_synonym_groups(&transcript_lc);
    let t_vec = kb_index::compute_node_vector(scoring_text, &[], &[], "");

    // Optional FTS5 boost map using encoded KBG FTS5 tokens (`a_`/`h<hex>`/`s_`).
    let mut fts_scores: BTreeMap<String, f32> = BTreeMap::new();
    let fts_query = kb_index::build_query_fts_expr(scoring_text);
    if !fts_query.is_empty()
        && let Ok(hits) = kb.search_fts_candidates(&fts_query, 16)
    {
        for (rank, (nid, _bm25)) in hits.into_iter().enumerate() {
            let boost = (1.0 / (1.0 + rank as f32 * 0.45)).clamp(0.0, 1.0);
            fts_scores.insert(nid, boost);
        }
    }

    let mentioned_persons = find_unambiguous_mentioned_person_ids(kb, clean);
    let active_proj_ids: BTreeSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
    let cooccur_boosts =
        compute_person_project_cooccurrence_boosts(kb, &mentioned_persons, &active_proj_ids);

    let mut raw_scored: Vec<(StoredCandidate, Option<String>)> = projects
        .iter()
        .map(|p| {
            let boost = fts_scores.get(&p.id).copied().unwrap_or(0.0);
            let (mut confidence, exact_hit) = score_project_against_transcript(
                p,
                clean,
                &transcript_lc,
                &t_terms,
                &t_syns,
                &t_vec,
                boost,
            );
            // Cross-modal person->project co-occurrence boost applies ONLY when transcript
            // already shows genuine topical relevance (`>= 0.22`), so casual non-work speech
            // mentioning a colleague NEVER false-links to their project!
            if confidence >= 0.22
                && let Some(&co_boost) = cooccur_boosts.get(&p.id)
            {
                confidence = (confidence + co_boost).clamp(0.0, 0.99);
            }
            (
                StoredCandidate {
                    project_id: p.id.clone(),
                    project_title: p.title.clone(),
                    confidence,
                },
                exact_hit,
            )
        })
        .collect();
    // Longest-specific-match disambiguation: when a strictly longer exact project title
    // (e.g. `"灯塔计划二期"`) subsumes a shorter exact project title (`"灯塔计划"`) inside the
    // transcript, boost the more specific match cleanly above AUTO_LINK_MIN_MARGIN while keeping
    // sibling ties (`"灯塔计划一期"` vs `"灯塔计划二期"` on bare `"灯塔计划"`) in PendingConfirm.
    let exact_hits: Vec<String> = raw_scored
        .iter()
        .filter_map(|(_, h)| h.clone())
        .collect();
    for (cand, hit_opt) in &mut raw_scored {
        if let Some(hit) = hit_opt.as_deref() {
            let hlen = hit.chars().count();
            let strictly_subsumed = exact_hits
                .iter()
                .any(|other| other.chars().count() > hlen && other.contains(hit));
            let subsumes_another = exact_hits
                .iter()
                .any(|other| other.chars().count() < hlen && hit.contains(other.as_str()));
            if strictly_subsumed && !subsumes_another {
                cand.confidence = (cand.confidence - 0.08).clamp(0.0, 0.84);
            } else if subsumes_another && !strictly_subsumed {
                cand.confidence = (cand.confidence + 0.06).clamp(0.0, 0.99);
            }
        }
    }
    let mut scored: Vec<StoredCandidate> = raw_scored.into_iter().map(|(c, _)| c).collect();
    scored.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| a.project_id.cmp(&b.project_id))
    });

    let best = scored[0].confidence;
    let second = scored.get(1).map_or(0.0, |c| c.confidence);
    let margin = best - second;

    if best >= AUTO_LINK_MIN_CONFIDENCE && margin >= AUTO_LINK_MIN_MARGIN {
        let winner = &scored[0];
        attach_audio_to_project(
            kb,
            source_id,
            timeline_entry_id,
            &winner.project_id,
            &mentioned_persons,
            ts,
        );
        let top_cands: Vec<StoredCandidate> = scored.into_iter().take(3).collect();
        persist_attribution(
            kb,
            &attr_id,
            source_id,
            timeline_entry_id,
            &excerpt,
            &recorded_at,
            "auto_linked",
            Some(&top_cands[0].project_id),
            Some(&top_cands[0].project_title),
            top_cands[0].confidence,
            &top_cands,
            ts,
        )?;
        Ok(AudioFilingOutcome::AutoLinked {
            attribution_id: attr_id,
            project_id: top_cands[0].project_id.clone(),
            project_title: top_cands[0].project_title.clone(),
            confidence: top_cands[0].confidence,
        })
    } else if best < UNRELATED_MAX_CONFIDENCE {
        mark_timeline_standalone(kb, timeline_entry_id, ts);
        persist_attribution(
            kb,
            &attr_id,
            source_id,
            timeline_entry_id,
            &excerpt,
            &recorded_at,
            "standalone_archived",
            None,
            None,
            best,
            &[],
            ts,
        )?;
        Ok(AudioFilingOutcome::StandaloneArchived {
            attribution_id: attr_id,
            confidence: best,
        })
    } else {
        let top_cands: Vec<StoredCandidate> = scored
            .into_iter()
            .filter(|c| c.confidence >= 0.15)
            .take(3)
            .collect();
        let top_cands = if top_cands.is_empty() {
            projects
                .into_iter()
                .take(2)
                .map(|p| StoredCandidate {
                    project_id: p.id,
                    project_title: p.title,
                    confidence: best,
                })
                .collect()
        } else {
            top_cands
        };
        let count = top_cands.len();
        persist_attribution(
            kb,
            &attr_id,
            source_id,
            timeline_entry_id,
            &excerpt,
            &recorded_at,
            "pending_confirm",
            top_cands.first().map(|c| c.project_id.as_str()),
            top_cands.first().map(|c| c.project_title.as_str()),
            best,
            &top_cands,
            ts,
        )?;
        Ok(AudioFilingOutcome::PendingConfirm {
            attribution_id: attr_id,
            top_confidence: best,
            candidate_count: count,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn persist_attribution(
    kb: &KbStore,
    id: &str,
    source_id: &str,
    timeline_entry_id: Option<EntityId>,
    excerpt: &str,
    recorded_at: &str,
    status: &str,
    matched_project_id: Option<&str>,
    matched_project_title: Option<&str>,
    confidence: f32,
    candidates: &[StoredCandidate],
    ts: i64,
) -> Result<(), UiError> {
    let tid = timeline_entry_id.map(|e| e.to_string());
    let cands_json = serde_json::to_string(candidates).unwrap_or_else(|_| "[]".into());
    kb.commit_kbg("audio_attr_upsert", &(id, status, matched_project_id), |tx| {
        tx.execute(
            "INSERT INTO kbg_audio_attributions(id,source_id,timeline_entry_id,transcript_excerpt,recorded_at,status,matched_project_id,matched_project_title,confidence,candidates_json,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(id) DO UPDATE SET status=excluded.status,matched_project_id=excluded.matched_project_id,matched_project_title=excluded.matched_project_title,confidence=excluded.confidence,candidates_json=excluded.candidates_json,updated_at=excluded.updated_at",
            rusqlite::params![
                id,
                source_id,
                tid,
                excerpt,
                recorded_at,
                status,
                matched_project_id,
                matched_project_title,
                f64::from(confidence),
                cands_json,
                ts,
            ],
        )?;
        Ok(serde_json::json!({"id": id, "status": status}))
    })?;
    Ok(())
}

pub(crate) fn list_pending_attributions(
    kb: &KbStore,
) -> Result<Vec<PendingAudioAttribution>, UiError> {
    if !kb.is_readable() {
        return Ok(Vec::new());
    }
    let rows = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT id,source_id,timeline_entry_id,transcript_excerpt,recorded_at,status,matched_project_id,matched_project_title,confidence,candidates_json,updated_at
                 FROM kbg_audio_attributions
                 WHERE status='pending_confirm'
                 ORDER BY updated_at DESC
                 LIMIT 50",
                [],
                |r| {
                    let cands_raw: String = r.get(9)?;
                    let cands: Vec<StoredCandidate> =
                        serde_json::from_str(&cands_raw).unwrap_or_default();
                    let options = build_attribution_options(&cands);
                    Ok(PendingAudioAttribution {
                        id: r.get(0)?,
                        source_id: r.get(1)?,
                        timeline_entry_id: r.get(2)?,
                        transcript_excerpt: r.get(3)?,
                        recorded_at: r.get(4)?,
                        status: r.get(5)?,
                        matched_project_id: r.get(6)?,
                        matched_project_title: r.get(7)?,
                        confidence: r.get::<_, f64>(8)? as f32,
                        options,
                        updated_at: r.get(10)?,
                    })
                },
            )
        })
        .map_err(|_| error("audio_attribution_unavailable", "暂时无法读取待确认的音频归属记录。"))?;
    Ok(rows)
}

pub(crate) fn resolve_attribution(
    kb: &KbStore,
    attribution_id: &str,
    decision: &str,
    project_id: Option<&str>,
    new_project_title: Option<&str>,
) -> Result<AudioAttributionResolution, UiError> {
    let row = kb
        .storage_reader()
        .query(|db| {
            db.query_map(
                "SELECT id,source_id,timeline_entry_id,transcript_excerpt,candidates_json FROM kbg_audio_attributions WHERE id=?1",
                [attribution_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                },
            )
        })
        .map_err(|_| error("audio_attribution_unavailable", "暂时无法读取音频归属记录。"))?
        .into_iter()
        .next()
        .ok_or_else(|| error("audio_attribution_not_found", "未找到对应的音频归属记录。"))?;

    let (id, source_id, timeline_entry_str, excerpt, candidates_raw) = row;
    let timeline_entry_id: Option<EntityId> = timeline_entry_str
        .as_deref()
        .and_then(|s| serde_json::from_value(serde_json::Value::String(s.to_owned())).ok());
    let candidates: Vec<StoredCandidate> =
        serde_json::from_str(&candidates_raw).unwrap_or_default();
    let ts = now_ms();

    let (resolved_project_id, resolved_project_title): (Option<String>, Option<String>) =
        match decision {
            "link_project" => {
                let target_id = project_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| candidates.first().map(|c| c.project_id.clone()))
                    .ok_or_else(|| error("invalid_request", "请指定要关联的项目节点。"))?;
                let title = kb
                    .get_node(&target_id)
                    .ok()
                    .flatten()
                    .map(|n| n.title)
                    .or_else(|| {
                        candidates
                            .iter()
                            .find(|c| c.project_id == target_id)
                            .map(|c| c.project_title.clone())
                    })
                    .unwrap_or_else(|| target_id.clone());
                let mentioned_persons = find_unambiguous_mentioned_person_ids(kb, &excerpt);
                attach_audio_to_project(
                    kb,
                    &source_id,
                    timeline_entry_id,
                    &target_id,
                    &mentioned_persons,
                    ts,
                );
                (Some(target_id), Some(title))
            }
            "create_project" => {
                let raw_title = new_project_title
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("语音专项 · {}", truncate_excerpt(&excerpt, 18)));
                let new_id = format!("kb-project:{}", RunId::new());
                kb.upsert_node(&StoredKbNode {
                    id: new_id.clone(),
                    kind: "project".into(),
                    title: raw_title.clone(),
                    summary: format!("由语音记录新建的项目：{}", truncate_excerpt(&excerpt, 120)),
                    tags: vec!["推进项目".into(), "语音新建".into()],
                    aliases: Vec::new(),
                    project_id: None,
                    role: None,
                    identity: None,
                    verified: true,
                    origin: "manual".into(),
                    evidence_ids: timeline_entry_id
                        .map(|e| vec![e.to_string()])
                        .unwrap_or_default(),
                    created_ms: ts,
                    updated_ms: ts,
                    deleted: false,
                })?;
                let mentioned_persons = find_unambiguous_mentioned_person_ids(kb, &excerpt);
                attach_audio_to_project(
                    kb,
                    &source_id,
                    timeline_entry_id,
                    &new_id,
                    &mentioned_persons,
                    ts,
                );
                (Some(new_id), Some(raw_title))
            }
            "standalone" | "dismiss" => {
                mark_timeline_standalone(kb, timeline_entry_id, ts);
                (None, None)
            }
            _ => {
                return Err(error("invalid_request", "不支持的音频归属确认动作。"));
            }
        };

    kb.commit_kbg("audio_attr_resolve", &(&id, decision, &resolved_project_id), |tx| {
        tx.execute(
            "UPDATE kbg_audio_attributions SET status='user_confirmed', matched_project_id=?2, matched_project_title=?3, updated_at=?4 WHERE id=?1",
            rusqlite::params![id, resolved_project_id, resolved_project_title, ts],
        )?;
        Ok(serde_json::json!({"id": id, "status": "user_confirmed"}))
    })?;

    let pending_count = list_pending_attributions(kb)?.len() as u32;
    Ok(AudioAttributionResolution {
        id,
        status: "user_confirmed".into(),
        matched_project_id: resolved_project_id,
        matched_project_title: resolved_project_title,
        pending_count,
    })
}

fn extract_spoken_body_text(body: &str) -> String {
    let mut parts = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("来源依据：") {
            continue;
        }
        let cleaned = if trimmed.starts_with('[')
            && let Some(pos) = trimmed.find(']')
            && pos <= 12
        {
            trimmed[pos + 1..].trim()
        } else {
            trimmed
        };
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    parts.join(" ")
}

/// Scans existing voice/audio timeline entries in the current profile and safely
/// removes short (<= 1.8s) empty or noise-filler clips.
pub(crate) fn cleanup_short_noise_audio(
    kb: &KbStore,
    sources: &SourceStore,
) -> Result<(u32, u32), UiError> {
    let entries = kb.list_timeline_entries(false)?;
    let ts = now_ms();
    let mut scanned = 0u32;
    let mut removed = 0u32;

    for mut entry in entries {
        let is_voice = entry.entry_type == "voice"
            || matches!(entry.source_type.as_str(), "audio" | "mobile");
        if !is_voice {
            continue;
        }
        scanned += 1;

        let duration_ms: Option<u64> = entry.source_ref.as_ref().and_then(|sr| {
            sources
                .view(sr, &UseScope::LongTerm)
                .ok()
                .and_then(|v| v.audio_layout)
                .map(|a| (a.samples_per_channel * 1000) / u64::from(a.sample_rate.max(1)))
        });
        let spoken = extract_spoken_body_text(&entry.body);
        let should_remove = match duration_ms {
            Some(dur) => dur <= CLEANUP_SHORT_NOISE_MAX_MS && is_short_noise_transcript(&spoken, dur),
            None => {
                entry.extra_source_refs.is_empty()
                    && is_short_noise_transcript(&spoken, CLEANUP_SHORT_NOISE_MAX_MS)
            }
        };

        if should_remove {
            let entry_id_str = entry.id.to_string();
            entry.deleted = true;
            entry.updated_ms = ts;
            kb.upsert_timeline_entry(&entry)?;
            let _ = kb.commit_kbg("audio_attr_cleanup", &entry_id_str, |tx| {
                tx.execute(
                    "DELETE FROM kbg_audio_attributions WHERE timeline_entry_id=?1",
                    [&entry_id_str],
                )?;
                Ok(serde_json::json!({"deleted_entry": entry_id_str}))
            });
            removed += 1;
        }
    }

    Ok((removed, scanned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        desktop_root::DesktopRoot,
        kb_store::StoredTimelineEntry,
        perception_coalescer::{
            PROACTIVE_MIN_CLIP_MS, PROACTIVE_MIN_RMS, is_short_noise_transcript,
            should_reject_proactive_clip,
        },
    };
    use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest};

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    fn setup_root_with_memory() -> (tempfile::TempDir, std::sync::Arc<DesktopRoot>) {
        let dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!("memory settings")
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();
        (dir, root)
    }

    fn seed_project(kb: &KbStore, id: &str, title: &str, aliases: &[&str], summary: &str) {
        let ts = now_ms();
        kb.upsert_node(&StoredKbNode {
            id: id.into(),
            kind: "project".into(),
            title: title.into(),
            summary: summary.into(),
            tags: vec!["推进项目".into()],
            aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
            project_id: None,
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: Vec::new(),
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
    }

    fn seed_voice_entry(kb: &KbStore, text: &str) -> EntityId {
        let id = EntityId::new();
        let ts = now_ms();
        kb.upsert_timeline_entry(&StoredTimelineEntry {
            id,
            entry_type: "voice".into(),
            source_type: "audio".into(),
            title: format!("语音记录 · {text}"),
            body: format!("来源依据：麦克风 · 2026-12-21 10:00\n\n[10:00:01] {text}"),
            occurred_date: "2026-12-21".into(),
            occurred_time: "10:00".into(),
            occurred_ms: ts,
            tags: vec!["自动感知".into(), "语音".into()],
            project_id: None,
            person_ids: Vec::new(),
            todo_status: None,
            source_ref: None,
            extra_source_refs: Vec::new(),
            source_label: Some("麦克风".into()),
            dedupe_key: Some(format!("test:voice:{id}")),
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
        id
    }

    #[test]
    fn short_noise_filter_rejects_one_second_cough_and_cleanup_sweeps_polluted_entries() {
        // 1. Proactive VAD pre-ASR duration & RMS energy gate.
        assert!(should_reject_proactive_clip(1_000, 0.05)); // < 1400ms
        assert!(should_reject_proactive_clip(PROACTIVE_MIN_CLIP_MS, 0.005)); // < 0.012 RMS
        assert!(!should_reject_proactive_clip(2_400, PROACTIVE_MIN_RMS + 0.02));

        // 2. Post-ASR short noise filler rejection.
        for noise in ["", "   ", "。，", "嗯", "咳", "喂", "啧", "嘶", "嗯啊", "咳咳", "uh"] {
            assert!(
                is_short_noise_transcript(noise, 1_100),
                "expected short noise filter to suppress {noise:?}"
            );
        }
        assert!(!is_short_noise_transcript("请确认账单压降方案明天提交", 3_500));

        // 3. CleanupShortNoiseAudio removes legacy polluted 1s noise clips while preserving real voice notes.
        let (_dir, root) = setup_root_with_memory();
        let kb = root.kb_store_for_test();
        let bad1 = seed_voice_entry(kb, "咳");
        let bad2 = seed_voice_entry(kb, "嗯。");
        let good = seed_voice_entry(kb, "明天下午三点评审账单压降方案");

        let DesktopView::ShortNoiseAudioCleaned {
            removed_count,
            scanned_count,
        } = ask(&root, DesktopAction::CleanupShortNoiseAudio {}).unwrap()
        else {
            panic!("expected ShortNoiseAudioCleaned")
        };
        assert_eq!(scanned_count, 3);
        assert_eq!(removed_count, 2);
        assert!(kb.get_timeline_entry(bad1).unwrap().unwrap().deleted);
        assert!(kb.get_timeline_entry(bad2).unwrap().unwrap().deleted);
        assert!(!kb.get_timeline_entry(good).unwrap().unwrap().deleted);
    }

    #[test]
    fn project_aware_audio_filing_handles_auto_link_standalone_and_proactive_disambiguation() {
        let (_dir, root) = setup_root_with_memory();
        let kb = root.kb_store_for_test();
        let mem = &root.modules_for_test().memory;

        seed_project(
            kb,
            "proj-billing",
            "账单压降专项",
            &["账单压降"],
            "推进账单压降方案、稽核分析与月度复盘",
        );
        seed_project(
            kb,
            "proj-perm",
            "权限梳理和穿测",
            &["销售门户权限穿测"],
            "负责角色权限梳理、测试用例和穿测验收",
        );

        // 1. High confidence speech auto-links to matching Project node with `belongs_to` edge.
        let e1 = seed_voice_entry(kb, "今天账单压降专项的月度复盘材料已经发给领导确认了");
        let out1 = evaluate_and_file_audio(
            kb,
            mem,
            "src-high-1",
            Some(e1),
            "今天账单压降专项的月度复盘材料已经发给领导确认了",
            now_ms(),
        )
        .unwrap();
        match out1 {
            AudioFilingOutcome::AutoLinked {
                project_id,
                confidence,
                ..
            } => {
                assert_eq!(project_id, "proj-billing");
                assert!(confidence >= AUTO_LINK_MIN_CONFIDENCE);
            }
            other => panic!("expected AutoLinked, got {other:?}"),
        }
        assert_eq!(
            kb.get_timeline_entry(e1).unwrap().unwrap().project_id.as_deref(),
            Some("proj-billing")
        );
        assert!(kb.list_edges(false).unwrap().iter().any(|e| {
            e.from_id == format!("timeline:{e1}")
                && e.to_id == "proj-billing"
                && e.relation == "belongs_to"
        }));

        // 2. Clearly unrelated casual speech archives cleanly as standalone without touching projects.
        let e2 = seed_voice_entry(kb, "中午楼下咖啡厅买一杯拿铁顺便拿快递");
        let out2 = evaluate_and_file_audio(
            kb,
            mem,
            "src-unrelated-2",
            Some(e2),
            "中午楼下咖啡厅买一杯拿铁顺便拿快递",
            now_ms(),
        )
        .unwrap();
        assert!(
            matches!(out2, AudioFilingOutcome::StandaloneArchived { .. }),
            "expected StandaloneArchived, got {out2:?}"
        );
        let entry2 = kb.get_timeline_entry(e2).unwrap().unwrap();
        assert!(entry2.project_id.is_none());
        assert!(entry2.tags.iter().any(|t| t == "独立存档"));

        // 3. Ambiguous / tied speech produces `pending_confirm` with >= 2 clickable options.
        let e3 = seed_voice_entry(kb, "账单压降专项和权限梳理和穿测下周都要同步一下进展");
        let out3 = evaluate_and_file_audio(
            kb,
            mem,
            "src-ambig-3",
            Some(e3),
            "账单压降专项和权限梳理和穿测下周都要同步一下进展",
            now_ms(),
        )
        .unwrap();
        let attr_id = match out3 {
            AudioFilingOutcome::PendingConfirm { attribution_id, .. } => attribution_id,
            other => panic!("expected PendingConfirm for tied projects, got {other:?}"),
        };

        let DesktopView::PendingAudioAttributions {
            items,
            pending_count,
        } = ask(&root, DesktopAction::GetPendingAudioAttributions {}).unwrap()
        else {
            panic!("expected PendingAudioAttributions")
        };
        assert_eq!(pending_count, 1);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, attr_id);
        assert!(items[0].options.len() >= 2);
        assert!(items[0].options.iter().any(|o| o.decision == "link_project"));
        assert!(items[0].options.iter().any(|o| o.decision == "standalone"));
        assert!(items[0].options.iter().any(|o| o.decision == "create_project"));

        // 4. ResolveAudioAttribution links exact KG edge and clears pending queue.
        let DesktopView::AudioAttributionResolved { result } = ask(
            &root,
            DesktopAction::ResolveAudioAttribution {
                attribution_id: attr_id.clone(),
                decision: "link_project".into(),
                project_id: Some("proj-perm".into()),
                new_project_title: None,
            },
        )
        .unwrap()
        else {
            panic!("expected AudioAttributionResolved")
        };
        assert_eq!(result.status, "user_confirmed");
        assert_eq!(result.matched_project_id.as_deref(), Some("proj-perm"));
        assert_eq!(result.pending_count, 0);
        assert!(kb.list_edges(false).unwrap().iter().any(|e| {
            e.from_id == format!("timeline:{e3}")
                && e.to_id == "proj-perm"
                && e.relation == "belongs_to"
        }));
    }

    #[test]
    fn kg_evo_audio_filing_uses_person_cooccurrence_asr_phonetic_and_variant_guards() {
        let (_dir, root) = setup_root_with_memory();
        let kb = root.kb_store_ref();
        let mem = &root.modules_for_test().memory;
        let ts = now_ms();

        seed_project(kb, "proj-sb", "星桥迁移一期", &[], "负责容灾压测报告与灰度验证");
        seed_project(kb, "proj-sb-v2", "星桥迁移二期", &[], "负责容灾压测报告与灰度验证");
        seed_project(kb, "proj-other", "青鸾风控工程", &[], "负责容灾压测报告与灰度验证");

        // Unambiguous owner `林知微` -> `proj-other`, plus two ambiguous homonyms `王主任`
        kb.upsert_node(&StoredKbNode {
            id: "person-lin".into(),
            kind: "person".into(),
            title: "林知微".into(),
            summary: "风控架构师".into(),
            tags: vec![],
            aliases: vec![],
            project_id: None,
            role: Some("架构师".into()),
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
        kb.upsert_edge(&StoredKbEdge {
            id: "edge-lin-owner".into(),
            from_id: "person-lin".into(),
            to_id: "proj-other".into(),
            relation: "owner".into(),
            relation_label: "负责".into(),
            note: None,
            origin: "manual".into(),
            evidence_ids: vec![],
            created_ms: ts,
            updated_ms: ts,
            deleted: false,
        })
        .unwrap();
        for (pid, ident) in [("person-w1", "财务部 FIN-101"), ("person-w2", "研发部 RD-202")] {
            kb.upsert_node(&StoredKbNode {
                id: pid.into(),
                kind: "person".into(),
                title: "王主任".into(),
                summary: ident.into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: Some(ident.into()),
                verified: true,
                origin: "manual".into(),
                evidence_ids: vec![],
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            })
            .unwrap();
        }

        // 1. Cross-modal owner co-occurrence + ASR homophone person ("林芝威" -> "林知微") breaks tie!
        let e_co = seed_voice_entry(kb, "刚才和林芝威评审了容灾压测报告与灰度验证指标");
        let out_co = evaluate_and_file_audio(
            kb,
            mem,
            "src-cooccur-1",
            Some(e_co),
            "刚才和林芝威评审了容灾压测报告与灰度验证指标",
            ts,
        )
        .unwrap();
        match out_co {
            AudioFilingOutcome::AutoLinked { project_id, .. } => {
                assert_eq!(project_id, "proj-other", "owner co-occurrence should break lexical tie");
            }
            other => panic!("expected AutoLinked via owner co-occurrence, got {other:?}"),
        }
        let saved_co = kb.get_timeline_entry(e_co).unwrap().unwrap();
        assert_eq!(
            saved_co.person_ids,
            vec!["person-lin".to_owned()],
            "unambiguous ASR phonetic person 林芝威 should link to person-lin"
        );

        // 2. Casual non-work speech mentioning `林知微` MUST STILL archive standalone (zero false auto-link!)
        let e_casual = seed_voice_entry(kb, "中午和林知微在楼下咖啡厅喝拿铁聊天");
        let out_casual = evaluate_and_file_audio(
            kb,
            mem,
            "src-casual-lin",
            Some(e_casual),
            "中午和林知微在楼下咖啡厅喝拿铁聊天",
            ts,
        )
        .unwrap();
        assert!(
            matches!(out_casual, AudioFilingOutcome::StandaloneArchived { .. }),
            "casual speech mentioning owner MUST NOT false-link, got {out_casual:?}"
        );

        // 3. Variant-token alignment guard: spoken "二期" auto-links to "星桥迁移二期" and penalizes "星桥迁移一期"
        let e_v2 = seed_voice_entry(kb, "今天和王主任核对了星桥迁移二期的灰度验证结论");
        let out_v2 = evaluate_and_file_audio(
            kb,
            mem,
            "src-variant-v2",
            Some(e_v2),
            "今天和王主任核对了星桥迁移二期的灰度验证结论",
            ts,
        )
        .unwrap();
        match out_v2 {
            AudioFilingOutcome::AutoLinked { project_id, .. } => {
                assert_eq!(project_id, "proj-sb-v2");
            }
            other => panic!("expected AutoLinked to proj-sb-v2, got {other:?}"),
        }
        // Ambiguous homonym 王主任 MUST NOT be linked into person_ids!
        assert!(
            kb.get_timeline_entry(e_v2).unwrap().unwrap().person_ids.is_empty(),
            "ambiguous homonym 王主任 must not populate person_ids"
        );

        // 4. Cross-family non-conflict regression: mentioning "2026" and "压测" against a single
        //    phase-1 project ("北极星交付一期") MUST NOT suffer a cross-family variant penalty
        //    (without our fix, 0.75 - 0.18 = 0.57 < AUTO_LINK_MIN_CONFIDENCE would miss AutoLinked!).
        assert!(
            !crate::kb_context::dedup_resolver::has_conflicting_same_family_variant(
                "2026年同步了北极星交付的核心交付清单与压测验收进展",
                "一期"
            )
        );
        assert!(
            crate::kb_context::dedup_resolver::has_conflicting_same_family_variant(
                "今天核对了星桥迁移二期的灰度验证结论",
                "一期"
            )
        );
        assert!(
            crate::kb_context::dedup_resolver::transcript_matches_variant_slot(
                "今天核对了星桥迁移第一期的灰度验证结论",
                "一期"
            )
        );
        seed_project(kb, "proj-polaris-p1", "北极星交付一期", &[], "核心交付清单与压测验收");
        let e_cross_fam = seed_voice_entry(kb, "2026年同步了北极星交付的核心交付清单与压测验收进展");
        let out_cross_fam = evaluate_and_file_audio(
            kb,
            mem,
            "src-cross-fam-no-penalty",
            Some(e_cross_fam),
            "2026年同步了北极星交付的核心交付清单与压测验收进展",
            ts,
        )
        .unwrap();
        match out_cross_fam {
            AudioFilingOutcome::AutoLinked {
                project_id,
                confidence,
                ..
            } => {
                assert_eq!(project_id, "proj-polaris-p1");
                assert!(
                    confidence >= AUTO_LINK_MIN_CONFIDENCE,
                    "cross-family tokens 2026/压测 must not falsely penalize phase-1 project"
                );
            }
            other => panic!(
                "expected AutoLinked without cross-family variant penalty, got {other:?}"
            ),
        }
    }
}
