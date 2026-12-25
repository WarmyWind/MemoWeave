//! SQLite schema migrations and stored record types for the Knowledge Base (KBG).
use memoweave_domain::{EntityId, SourceRef};
use memoweave_storage::Migration;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub fn migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 1,
        tables: &[
            "kbg_nodes",
            "kbg_node_overrides",
            "kbg_edges",
            "kbg_deleted_edges",
            "kbg_node_merges",
            "kbg_timeline_entries",
            "kbg_archives",
            "kbg_reports_meta",
            "kbg_undo_tokens",
        ],
        sql: "CREATE TABLE IF NOT EXISTS kbg_nodes(id TEXT PRIMARY KEY, kind TEXT NOT NULL, title TEXT NOT NULL, summary TEXT NOT NULL, tags_json TEXT NOT NULL, aliases_json TEXT NOT NULL, project_id TEXT, role TEXT, identity TEXT, verified INTEGER NOT NULL, origin TEXT NOT NULL, evidence_json TEXT NOT NULL, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, deleted INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS kbg_node_overrides(node_id TEXT PRIMARY KEY, kind TEXT, title TEXT, summary TEXT, tags_json TEXT, aliases_json TEXT, project_id TEXT, role TEXT, identity TEXT, verified INTEGER, evidence_json TEXT, deleted INTEGER NOT NULL DEFAULT 0, updated_ms INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS kbg_edges(id TEXT PRIMARY KEY, from_id TEXT NOT NULL, to_id TEXT NOT NULL, relation TEXT NOT NULL, relation_label TEXT NOT NULL, note TEXT, origin TEXT NOT NULL, evidence_json TEXT NOT NULL, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, deleted INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS kbg_deleted_edges(edge_key TEXT PRIMARY KEY, deleted_ms INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS kbg_node_merges(merged_id TEXT PRIMARY KEY, target_id TEXT NOT NULL, merged_label TEXT NOT NULL, merged_ms INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS kbg_timeline_entries(id TEXT PRIMARY KEY, entry_type TEXT NOT NULL, source_type TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL, occurred_date TEXT NOT NULL, occurred_time TEXT NOT NULL, occurred_ms INTEGER NOT NULL, tags_json TEXT NOT NULL, project_id TEXT, person_ids_json TEXT NOT NULL, todo_status TEXT, source_ref_json TEXT, source_label TEXT, dedupe_key TEXT, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, deleted INTEGER NOT NULL DEFAULT 0);
        CREATE INDEX IF NOT EXISTS kbg_timeline_date_idx ON kbg_timeline_entries(occurred_date, deleted);
        CREATE UNIQUE INDEX IF NOT EXISTS kbg_timeline_dedupe_idx ON kbg_timeline_entries(dedupe_key) WHERE dedupe_key IS NOT NULL;
        CREATE TABLE IF NOT EXISTS kbg_archives(target_kind TEXT NOT NULL, target_id TEXT NOT NULL, archived INTEGER NOT NULL, archived_at TEXT, archive_bucket TEXT, archive_reason TEXT, updated_ms INTEGER NOT NULL, PRIMARY KEY(target_kind, target_id));
        CREATE TABLE IF NOT EXISTS kbg_reports_meta(report_id TEXT PRIMARY KEY, archived INTEGER NOT NULL DEFAULT 0, archived_at TEXT, deleted INTEGER NOT NULL DEFAULT 0, updated_ms INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS kbg_undo_tokens(token TEXT PRIMARY KEY, target_kind TEXT NOT NULL, target_id TEXT NOT NULL, payload_json TEXT NOT NULL, created_ms INTEGER NOT NULL);",
    }
}

pub fn index_and_grooming_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 2,
        tables: &[
            "kbg_nodes_fts",
            "kbg_node_vectors",
            "kbg_node_index_state",
            "kbg_groom_proposals",
            "kbg_groom_state",
        ],
        sql: "CREATE VIRTUAL TABLE IF NOT EXISTS kbg_nodes_fts USING fts5(head_tokens, body_tokens, tokenize='unicode61');
        CREATE TABLE IF NOT EXISTS kbg_node_index_state(fts_rowid INTEGER PRIMARY KEY AUTOINCREMENT, node_id TEXT NOT NULL UNIQUE, content_hash TEXT NOT NULL, updated_ms INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS kbg_node_vectors(node_id TEXT PRIMARY KEY, content_hash TEXT NOT NULL, dims INTEGER NOT NULL, vector BLOB NOT NULL, updated_ms INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_edges_from_idx ON kbg_edges(from_id, deleted);
        CREATE INDEX IF NOT EXISTS kbg_edges_to_idx ON kbg_edges(to_id, deleted);
        CREATE TABLE IF NOT EXISTS kbg_groom_proposals(id TEXT PRIMARY KEY, kind TEXT NOT NULL, status TEXT NOT NULL, title TEXT NOT NULL, summary TEXT NOT NULL, payload_json TEXT NOT NULL, fingerprint TEXT NOT NULL UNIQUE, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, resolved_ms INTEGER);
        CREATE INDEX IF NOT EXISTS kbg_groom_status_idx ON kbg_groom_proposals(status, updated_ms DESC);
        CREATE TABLE IF NOT EXISTS kbg_groom_state(key TEXT PRIMARY KEY, value TEXT NOT NULL, updated_ms INTEGER NOT NULL);",
    }
}

pub fn perception_depth_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 3,
        tables: &[
            "kbg_speaker_clusters",
            "kbg_speaker_segments",
            "kbg_speaker_claims",
            "kbg_hotword_suggestions",
        ],
        sql: "CREATE TABLE IF NOT EXISTS kbg_speaker_clusters(cluster_id TEXT PRIMARY KEY, session_key TEXT NOT NULL, ordinal INTEGER NOT NULL, label TEXT NOT NULL, dims INTEGER NOT NULL, centroid BLOB NOT NULL, sample_count INTEGER NOT NULL, claimed_person_id TEXT, claimed_person_name TEXT, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_speaker_clusters_session_idx ON kbg_speaker_clusters(session_key, updated_ms DESC);
        CREATE TABLE IF NOT EXISTS kbg_speaker_segments(source_id TEXT NOT NULL, unit_index INTEGER NOT NULL, speaker_cluster_id TEXT NOT NULL, cluster_label TEXT NOT NULL, track_role TEXT, meeting_app TEXT, updated_ms INTEGER NOT NULL, PRIMARY KEY(source_id, unit_index));
        CREATE INDEX IF NOT EXISTS kbg_speaker_segments_cluster_idx ON kbg_speaker_segments(speaker_cluster_id);
        CREATE TABLE IF NOT EXISTS kbg_speaker_claims(claim_key TEXT PRIMARY KEY, source_id TEXT NOT NULL, unit_index INTEGER, speaker_cluster_id TEXT, person_name TEXT NOT NULL, person_id TEXT NOT NULL, enrolled_voiceprint INTEGER NOT NULL DEFAULT 0, updated_ms INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_speaker_claims_source_idx ON kbg_speaker_claims(source_id, unit_index);
        CREATE INDEX IF NOT EXISTS kbg_speaker_claims_cluster_idx ON kbg_speaker_claims(speaker_cluster_id);
        CREATE TABLE IF NOT EXISTS kbg_hotword_suggestions(id TEXT PRIMARY KEY, entry TEXT NOT NULL, term TEXT NOT NULL, wrong_form TEXT, reason TEXT NOT NULL, source_title TEXT, status TEXT NOT NULL, fingerprint TEXT NOT NULL UNIQUE, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_hotword_suggestions_status_idx ON kbg_hotword_suggestions(status, created_ms DESC);",
    }
}

pub fn neural_vectors_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 4,
        tables: &["kbg_node_neural_vectors"],
        sql: "CREATE TABLE IF NOT EXISTS kbg_node_neural_vectors(node_id TEXT NOT NULL, model_id TEXT NOT NULL, content_hash TEXT NOT NULL, dims INTEGER NOT NULL, vector BLOB NOT NULL, updated_ms INTEGER NOT NULL, PRIMARY KEY(node_id, model_id));
        CREATE INDEX IF NOT EXISTS kbg_node_neural_model_idx ON kbg_node_neural_vectors(model_id);",
    }
}

pub fn meeting_summaries_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 5,
        tables: &["kbg_meeting_summaries"],
        sql: "CREATE TABLE IF NOT EXISTS kbg_meeting_summaries(id TEXT PRIMARY KEY, meeting_app TEXT NOT NULL, started_at_ms INTEGER NOT NULL, ended_at_ms INTEGER NOT NULL, duration_sec INTEGER NOT NULL, segment_count INTEGER NOT NULL, speakers_json TEXT NOT NULL, key_points_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL, dismissed INTEGER NOT NULL DEFAULT 0);
        CREATE INDEX IF NOT EXISTS kbg_meeting_summaries_active_idx ON kbg_meeting_summaries(dismissed, created_at_ms DESC);",
    }
}

pub fn meeting_summaries_closure_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 6,
        tables: &[],
        sql: "ALTER TABLE kbg_meeting_summaries ADD COLUMN action_items_json TEXT NOT NULL DEFAULT '[]';
        ALTER TABLE kbg_meeting_summaries ADD COLUMN refined_by_ai INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE kbg_meeting_summaries ADD COLUMN materialized_entry_id TEXT;
        ALTER TABLE kbg_meeting_summaries ADD COLUMN materialized_node_id TEXT;",
    }
}

pub fn turn_telemetry_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 7,
        tables: &["kbg_turn_telemetry"],
        sql: "CREATE TABLE IF NOT EXISTS kbg_turn_telemetry(id TEXT PRIMARY KEY, occurred_date TEXT NOT NULL, occurred_ms INTEGER NOT NULL, harness TEXT NOT NULL, model TEXT NOT NULL, reasoning TEXT NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, latency_ms INTEGER NOT NULL, succeeded INTEGER NOT NULL, warm_reused INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_turn_telemetry_date_idx ON kbg_turn_telemetry(occurred_date, occurred_ms DESC);",
    }
}

pub fn user_profile_and_briefings_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 8,
        tables: &[
            "kbg_user_profile",
            "kbg_briefing_settings",
            "kbg_work_briefings",
        ],
        sql: "CREATE TABLE IF NOT EXISTS kbg_user_profile(id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL DEFAULT 1, display_role TEXT NOT NULL DEFAULT '', reporting_style TEXT NOT NULL DEFAULT '', focus_projects_json TEXT NOT NULL DEFAULT '[]', domain_glossary_json TEXT NOT NULL DEFAULT '[]', custom_preferences TEXT NOT NULL DEFAULT '', updated_at_ms INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS kbg_briefing_settings(id INTEGER PRIMARY KEY CHECK(id=1), daily_enabled INTEGER NOT NULL DEFAULT 0, daily_hm TEXT NOT NULL DEFAULT '18:30', weekly_enabled INTEGER NOT NULL DEFAULT 0, weekly_weekday INTEGER NOT NULL DEFAULT 1, weekly_hm TEXT NOT NULL DEFAULT '09:00', updated_at_ms INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS kbg_work_briefings(id TEXT PRIMARY KEY, kind TEXT NOT NULL, period_label TEXT NOT NULL, title TEXT NOT NULL, summary_md TEXT NOT NULL, progress_items_json TEXT NOT NULL DEFAULT '[]', open_todos_json TEXT NOT NULL DEFAULT '[]', conflicts_json TEXT NOT NULL DEFAULT '[]', deadlines_json TEXT NOT NULL DEFAULT '[]', refined_by_ai INTEGER NOT NULL DEFAULT 0, dismissed INTEGER NOT NULL DEFAULT 0, created_at_ms INTEGER NOT NULL, UNIQUE(kind, period_label));
        CREATE INDEX IF NOT EXISTS kbg_work_briefings_list_idx ON kbg_work_briefings(dismissed, created_at_ms DESC);",
    }
}

pub fn audio_attribution_and_folder_organizer_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 9,
        tables: &["kbg_audio_attributions", "kbg_folder_import_plans"],
        sql: "CREATE TABLE IF NOT EXISTS kbg_audio_attributions(id TEXT PRIMARY KEY, source_id TEXT NOT NULL, timeline_entry_id TEXT, transcript_excerpt TEXT NOT NULL, recorded_at TEXT NOT NULL, status TEXT NOT NULL, matched_project_id TEXT, matched_project_title TEXT, confidence REAL NOT NULL, candidates_json TEXT NOT NULL DEFAULT '[]', updated_at INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_audio_attributions_status_idx ON kbg_audio_attributions(status, updated_at DESC);
        CREATE TABLE IF NOT EXISTS kbg_folder_import_plans(plan_id TEXT PRIMARY KEY, root_path TEXT NOT NULL, root_name TEXT NOT NULL, plan_json TEXT NOT NULL, files_json TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'analyzed', created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_folder_import_plans_updated_idx ON kbg_folder_import_plans(updated_at_ms DESC);",
    }
}

pub fn watched_folders_and_audio_bookmarks_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 10,
        tables: &[
            "kbg_watched_folders",
            "kbg_watched_folder_files",
            "kbg_audio_bookmarks",
        ],
        sql: "CREATE TABLE IF NOT EXISTS kbg_watched_folders(id TEXT PRIMARY KEY, path TEXT NOT NULL UNIQUE, name TEXT NOT NULL, auto_parse_new INTEGER NOT NULL DEFAULT 0, large_file_threshold_mb INTEGER NOT NULL DEFAULT 100, last_scan_ms INTEGER NOT NULL DEFAULT 0, last_added INTEGER NOT NULL DEFAULT 0, last_modified INTEGER NOT NULL DEFAULT 0, last_removed INTEGER NOT NULL DEFAULT 0, total_tracked_files INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS kbg_watched_folder_files(folder_id TEXT NOT NULL, rel_path TEXT NOT NULL, size_bytes INTEGER NOT NULL, mtime_ms INTEGER NOT NULL, category TEXT NOT NULL, project_title TEXT NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(folder_id, rel_path));
        CREATE INDEX IF NOT EXISTS kbg_watched_folder_files_folder_idx ON kbg_watched_folder_files(folder_id);
        CREATE TABLE IF NOT EXISTS kbg_audio_bookmarks(id TEXT PRIMARY KEY, source_id TEXT, timeline_entry_id TEXT, offset_ms INTEGER NOT NULL DEFAULT 0, label TEXT NOT NULL, category TEXT NOT NULL DEFAULT 'highlight', note TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS kbg_audio_bookmarks_source_idx ON kbg_audio_bookmarks(source_id, created_at DESC);
        CREATE INDEX IF NOT EXISTS kbg_audio_bookmarks_timeline_idx ON kbg_audio_bookmarks(timeline_entry_id, created_at DESC);",
    }
}

/// Additive covering indexes eliminating full-table scans on KB graph listing,
/// timeline range queries, recency retrieval, merge target lookup, and pending bookmarks.
pub fn hot_path_indexes_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 11,
        tables: &[],
        sql: "CREATE INDEX IF NOT EXISTS kbg_nodes_active_created_idx ON kbg_nodes(deleted, created_ms DESC);
        CREATE INDEX IF NOT EXISTS kbg_nodes_active_updated_idx ON kbg_nodes(deleted, updated_ms DESC);
        CREATE INDEX IF NOT EXISTS kbg_nodes_kind_active_idx ON kbg_nodes(kind, updated_ms DESC) WHERE deleted=0;
        CREATE INDEX IF NOT EXISTS kbg_nodes_project_active_idx ON kbg_nodes(project_id, deleted);
        CREATE INDEX IF NOT EXISTS kbg_timeline_active_occurred_idx ON kbg_timeline_entries(deleted, occurred_ms DESC);
        CREATE INDEX IF NOT EXISTS kbg_timeline_source_active_idx ON kbg_timeline_entries(source_type, occurred_ms DESC) WHERE deleted=0;
        CREATE INDEX IF NOT EXISTS kbg_edges_active_updated_idx ON kbg_edges(deleted, updated_ms DESC);
        CREATE INDEX IF NOT EXISTS kbg_node_merges_target_idx ON kbg_node_merges(target_id);
        CREATE INDEX IF NOT EXISTS kbg_node_index_state_hash_idx ON kbg_node_index_state(node_id, content_hash);
        CREATE INDEX IF NOT EXISTS kbg_audio_bookmarks_pending_idx ON kbg_audio_bookmarks(created_at DESC) WHERE timeline_entry_id IS NULL;",
    }
}

/// Phase 6 LLM-native knowledge weaving schema (`KBG/12`):
/// resumable weave runs, content-addressed item distillation cache,
/// organic bi-temporal workstreams, actionable cross-thread insights,
/// and additive nullable bi-temporal columns on `kbg_edges`.
pub fn knowledge_weaving_migration() -> Migration {
    Migration {
        owner: "KBG",
        version: 12,
        tables: &[
            "kbg_weave_runs",
            "kbg_weave_items",
            "kbg_workstreams",
            "kbg_weave_insights",
        ],
        sql: "CREATE TABLE IF NOT EXISTS kbg_weave_runs(
            run_id TEXT PRIMARY KEY,
            mode TEXT NOT NULL,
            scope_json TEXT NOT NULL,
            schema_version INTEGER NOT NULL DEFAULT 1,
            status TEXT NOT NULL,
            stage TEXT NOT NULL,
            backend_label TEXT NOT NULL DEFAULT '',
            estimated_tokens INTEGER NOT NULL DEFAULT 0,
            max_token_budget INTEGER NOT NULL DEFAULT 0,
            tokens_in INTEGER NOT NULL DEFAULT 0,
            tokens_out INTEGER NOT NULL DEFAULT 0,
            llm_calls INTEGER NOT NULL DEFAULT 0,
            total_items INTEGER NOT NULL DEFAULT 0,
            completed_items INTEGER NOT NULL DEFAULT 0,
            nodes_upserted INTEGER NOT NULL DEFAULT 0,
            edges_upserted INTEGER NOT NULL DEFAULT 0,
            workstreams_upserted INTEGER NOT NULL DEFAULT 0,
            insights_created INTEGER NOT NULL DEFAULT 0,
            cursor_json TEXT NOT NULL DEFAULT '{}',
            pause_reason TEXT,
            error_message TEXT,
            started_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            finished_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS kbg_weave_runs_status_idx ON kbg_weave_runs(status, updated_ms DESC);
        CREATE TABLE IF NOT EXISTS kbg_weave_items(
            item_key TEXT NOT NULL,
            schema_version INTEGER NOT NULL DEFAULT 1,
            content_sha256 TEXT NOT NULL,
            run_id TEXT NOT NULL,
            status TEXT NOT NULL,
            distilled_json TEXT NOT NULL DEFAULT '{}',
            tokens_in INTEGER NOT NULL DEFAULT 0,
            tokens_out INTEGER NOT NULL DEFAULT 0,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY(item_key, schema_version)
        );
        CREATE INDEX IF NOT EXISTS kbg_weave_items_run_idx ON kbg_weave_items(run_id, status);
        CREATE INDEX IF NOT EXISTS kbg_weave_items_hash_idx ON kbg_weave_items(item_key, schema_version, content_sha256);
        CREATE TABLE IF NOT EXISTS kbg_workstreams(
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            workstream_kind TEXT NOT NULL DEFAULT 'project',
            cadence TEXT NOT NULL DEFAULT 'ad_hoc',
            health_status TEXT NOT NULL DEFAULT 'on_track',
            summary_md TEXT NOT NULL DEFAULT '',
            current_state TEXT NOT NULL DEFAULT '',
            milestones_json TEXT NOT NULL DEFAULT '[]',
            member_node_ids_json TEXT NOT NULL DEFAULT '[]',
            key_people_ids_json TEXT NOT NULL DEFAULT '[]',
            evidence_refs_json TEXT NOT NULL DEFAULT '[]',
            valid_from_ms INTEGER,
            valid_until_ms INTEGER,
            last_activity_ms INTEGER NOT NULL DEFAULT 0,
            origin TEXT NOT NULL DEFAULT 'llm_woven',
            user_pinned INTEGER NOT NULL DEFAULT 0,
            archived INTEGER NOT NULL DEFAULT 0,
            run_id TEXT,
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS kbg_workstreams_active_idx ON kbg_workstreams(archived, user_pinned DESC, last_activity_ms DESC);
        CREATE TABLE IF NOT EXISTS kbg_weave_insights(
            id TEXT PRIMARY KEY,
            fingerprint TEXT NOT NULL UNIQUE,
            kind TEXT NOT NULL,
            severity TEXT NOT NULL DEFAULT 'medium',
            confidence REAL NOT NULL DEFAULT 0.7,
            title TEXT NOT NULL,
            summary TEXT NOT NULL,
            action_suggestion TEXT NOT NULL DEFAULT '',
            workstream_ids_json TEXT NOT NULL DEFAULT '[]',
            related_node_ids_json TEXT NOT NULL DEFAULT '[]',
            evidence_refs_json TEXT NOT NULL DEFAULT '[]',
            status TEXT NOT NULL DEFAULT 'active',
            resolution_note TEXT,
            valid_from_ms INTEGER,
            valid_until_ms INTEGER,
            run_id TEXT,
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            resolved_ms INTEGER
        );
        CREATE INDEX IF NOT EXISTS kbg_weave_insights_status_idx ON kbg_weave_insights(status, updated_ms DESC);
        CREATE INDEX IF NOT EXISTS kbg_weave_insights_kind_idx ON kbg_weave_insights(kind, status, updated_ms DESC);
        ALTER TABLE kbg_edges ADD COLUMN valid_from_ms INTEGER;
        ALTER TABLE kbg_edges ADD COLUMN valid_until_ms INTEGER;
        ALTER TABLE kbg_edges ADD COLUMN confidence REAL;
        ALTER TABLE kbg_edges ADD COLUMN superseded_by_edge_id TEXT;
        CREATE INDEX IF NOT EXISTS kbg_edges_bitemporal_active_idx ON kbg_edges(deleted, superseded_by_edge_id, valid_until_ms);",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredKbNode {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub tags: Vec<String>,
    pub aliases: Vec<String>,
    pub project_id: Option<String>,
    pub role: Option<String>,
    pub identity: Option<String>,
    pub verified: bool,
    pub origin: String,
    pub evidence_ids: Vec<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoredNodeOverride {
    pub node_id: String,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
    pub aliases: Option<Vec<String>>,
    pub project_id: Option<String>,
    pub role: Option<String>,
    pub identity: Option<String>,
    pub verified: Option<bool>,
    pub evidence_ids: Option<Vec<String>>,
    pub deleted: bool,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredKbEdge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub relation: String,
    pub relation_label: String,
    pub note: Option<String>,
    pub origin: String,
    pub evidence_ids: Vec<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTimelineEntry {
    pub id: EntityId,
    pub entry_type: String,
    pub source_type: String,
    pub title: String,
    pub body: String,
    pub occurred_date: String,
    pub occurred_time: String,
    pub occurred_ms: i64,
    pub tags: Vec<String>,
    pub project_id: Option<String>,
    pub person_ids: Vec<String>,
    pub todo_status: Option<String>,
    pub source_ref: Option<SourceRef>,
    #[serde(default)]
    pub extra_source_refs: Vec<SourceRef>,
    pub source_label: Option<String>,
    pub dedupe_key: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub deleted: bool,
}

impl StoredTimelineEntry {
    pub fn all_source_refs(&self) -> Vec<SourceRef> {
        let mut out = Vec::with_capacity(1 + self.extra_source_refs.len());
        let mut seen = BTreeSet::new();
        if let Some(sr) = &self.source_ref
            && seen.insert(sr.idempotency_key())
        {
            out.push(sr.clone());
        }
        for sr in &self.extra_source_refs {
            if seen.insert(sr.idempotency_key()) {
                out.push(sr.clone());
            }
        }
        out
    }

    pub fn push_source_ref(&mut self, sr: SourceRef) {
        let key = sr.idempotency_key();
        if self
            .source_ref
            .as_ref()
            .is_some_and(|p| p.idempotency_key() == key)
        {
            return;
        }
        if self.source_ref.is_none() {
            self.source_ref = Some(sr);
            return;
        }
        if self.extra_source_refs.len() < 63
            && !self
                .extra_source_refs
                .iter()
                .any(|e| e.idempotency_key() == key)
        {
            self.extra_source_refs.push(sr);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredArchive {
    pub target_kind: String,
    pub target_id: String,
    pub archived: bool,
    pub archived_at: Option<String>,
    pub archive_bucket: Option<String>,
    pub archive_reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoredReportMeta {
    pub report_id: String,
    pub archived: bool,
    pub archived_at: Option<String>,
    pub deleted: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BiTemporalEdgeMeta {
    pub valid_from_ms: Option<i64>,
    pub valid_until_ms: Option<i64>,
    pub confidence: Option<f64>,
    pub superseded_by_edge_id: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredBiTemporalEdge {
    pub edge: StoredKbEdge,
    pub valid_from_ms: Option<i64>,
    pub valid_until_ms: Option<i64>,
    pub confidence: Option<f64>,
    pub superseded_by_edge_id: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredWeaveRun {
    pub run_id: String,
    pub mode: String,
    pub scope_json: String,
    pub schema_version: i32,
    pub status: String,
    pub stage: String,
    pub backend_label: String,
    pub estimated_tokens: u64,
    pub max_token_budget: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub llm_calls: u32,
    pub total_items: u32,
    pub completed_items: u32,
    pub nodes_upserted: u32,
    pub edges_upserted: u32,
    pub workstreams_upserted: u32,
    pub insights_created: u32,
    pub cursor_json: String,
    pub pause_reason: Option<String>,
    pub error_message: Option<String>,
    pub started_ms: i64,
    pub updated_ms: i64,
    pub finished_ms: Option<i64>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredWeaveItem {
    pub item_key: String,
    pub schema_version: i32,
    pub content_sha256: String,
    pub run_id: String,
    pub status: String,
    pub distilled_json: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub updated_ms: i64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredWorkstream {
    pub id: String,
    pub title: String,
    pub workstream_kind: String,
    pub cadence: String,
    pub health_status: String,
    pub summary_md: String,
    pub current_state: String,
    pub milestones_json: String,
    pub member_node_ids: Vec<String>,
    pub key_people_ids: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub valid_from_ms: Option<i64>,
    pub valid_until_ms: Option<i64>,
    pub last_activity_ms: i64,
    pub origin: String,
    pub user_pinned: bool,
    pub archived: bool,
    pub run_id: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredWeaveInsight {
    pub id: String,
    pub fingerprint: String,
    pub kind: String,
    pub severity: String,
    pub confidence: f64,
    pub title: String,
    pub summary: String,
    pub action_suggestion: String,
    pub workstream_ids: Vec<String>,
    pub related_node_ids: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub status: String,
    pub resolution_note: Option<String>,
    pub valid_from_ms: Option<i64>,
    pub valid_until_ms: Option<i64>,
    pub run_id: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub resolved_ms: Option<i64>,
}
