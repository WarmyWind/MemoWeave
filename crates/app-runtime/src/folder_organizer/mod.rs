//! Track 2a (P0): SOTA File Knowledge Organizer & Conversational Folder Import Engine.
//!
//! Combines:
//! - L0/L1 zero-heavy-parse recursive triage (< 3s on 5,000+ files / 9+ GB)
//! - Smart noise, build artifact, code-workflow & raw data-dump quarantine
//! - Directory-topology clustering + cross-folder duplicate/related merging
//! - PARA classification (project / knowledge / unrelated / mbiguous) + importance tiers
//! - Mandatory >= 2-option interactive clarification questions (HITL)
//! - Idempotent Hierarchical Knowledge Graph builder (Graph Union) + priority-ordered batch ingestion.
use memoweave_desktop::FolderImportPlan;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Mutex};

mod executor;
mod rules;
mod scanner;
mod temporal;
#[cfg(test)]
mod tests;

pub use rules::DEFAULT_LARGE_FILE_THRESHOLD_MB;
#[allow(unused_imports)]
pub(crate) use executor::{
    build_folder_edge, execute_folder_plan, find_existing_active_kb_node_id, load_folder_plan,
    merge_idempotent_node, persist_folder_plan, upsert_idempotent_edge, upsert_idempotent_node,
};
#[allow(unused_imports)]
pub(crate) use rules::{
    HISTORICAL_AGE_DAYS, HISTORICAL_AGE_MS, MIN_VALID_WORK_MS, format_size_mb, importance_label_zh,
    is_native_batch_ext, normalize_topic_key, short_hash,
};
pub(crate) use scanner::analyze_folder_readonly;
#[allow(unused_imports)]
pub(crate) use temporal::{
    GroupTemporalStats, compute_group_temporal_stats, effective_file_work_ms,
    extract_explicit_period_ms, sanitize_file_mtime_ms, shanghai_ymd_hm,
};

use rules::MAX_PLAN_CACHE;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ScannedFileRecord {
    pub abs_path: String,
    pub rel_path: String,
    pub file_name: String,
    pub ext: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub modified_ms: Option<i64>,
    pub raw_topic_path: String,
    pub raw_topic_label: String,
    pub group_id: String,
    pub importance: String,
    pub is_noise: bool,
    pub is_parseable: bool,
    pub is_large: bool,
    pub is_data_dump: bool,
    pub is_meeting: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredFolderPlan {
    pub plan: FolderImportPlan,
    pub files: Vec<ScannedFileRecord>,
    #[serde(default)]
    pub scan_truncated: bool,
    #[serde(default)]
    pub skipped_noise_dirs: u32,
    #[serde(default)]
    pub skipped_unreadable: u32,
}

#[derive(Default)]
pub(crate) struct FolderOrganizerState {
    plans: Mutex<BTreeMap<String, StoredFolderPlan>>,
}

impl FolderOrganizerState {
    pub(crate) fn insert(&self, stored: StoredFolderPlan) {
        if let Ok(mut guard) = self.plans.lock() {
            if guard.len() >= MAX_PLAN_CACHE
                && let Some(oldest_key) = guard.keys().next().cloned()
            {
                guard.remove(&oldest_key);
            }
            guard.insert(stored.plan.plan_id.clone(), stored);
        }
    }

    pub(crate) fn get(&self, plan_id: &str) -> Option<StoredFolderPlan> {
        self.plans
            .lock()
            .ok()
            .and_then(|guard| guard.get(plan_id).cloned())
    }
}

