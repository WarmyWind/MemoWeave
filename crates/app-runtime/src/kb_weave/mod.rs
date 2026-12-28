//! Phase 6 Two-Tier LLM-Native Knowledge Weaving Engine (`KBG/12`).
//!
//! - **Stage 0 (Preflight Estimator)**: Deterministic 0-API-cost token/duration estimator with
//!   content-addressed caching (`kbg_weave_items`) and calm high-token confirmation warnings.
//! - **Tier 1 (Incremental Semantic Weaving)**: Fast single-item candidate-retrieved open-schema
//!   extraction with a daily soft token cap and zero-hallucination offline structural fallback.
//! - **Tier 2 (Deep Knowledge Weaving)**: Resumable 4-stage Map-Reduce pipeline (`distill` ->
//!   `link` -> `workstream` -> `insight` -> `done`) combining LazyGraphRAG candidate packs
//!   (`memoweave_memory_graph::weaving_topology`), bi-temporal edges, organic workstream dossiers,
//!   and 5-class strategic insights grounded to verified evidence refs.
//! - **Iron-Rule Safety**: Obeys `controls.blocked()` (Emergency Stop), `memory_allowed(Stage::Persist)`,
//!   cloud egress consent, hard `max_token_budget` ceilings, and `< 2s` clean shutdown.

pub(crate) mod estimator;
pub(crate) mod pipeline;
pub(crate) mod prompts;

#[cfg(test)]
mod tests;

#[cfg(test)]
use crate::desktop_llm::{MeteredCompletion, ReadonlyLlmError};
use crate::{
    desktop_root::DesktopRoot,
    kb_context::current_shanghai_date,
    kb_retrieval_bridge::RetrievalBridgeConfig,
    kb_store::{
        KbStore, StoredBiTemporalEdge, StoredKbEdge, StoredKbNode, StoredWeaveInsight,
        StoredWeaveItem, StoredWeaveRun, StoredWorkstream, now_ms,
    },
};
use memoweave_desktop::{
    KbWeaveCostEstimate, KbWeaveInsightItem, KbWeaveInsightsView, KbWeaveRunStatusView,
    KbWorkstreamItem, KbWorkstreamMilestone, KbWorkstreamsView, UiError, error,
};
use memoweave_domain::{RunId, SourceRef};
use memoweave_policy::{Stage, UseScope};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub(crate) const PAUSE_REASON_NONE: u8 = 0;
pub(crate) const PAUSE_REASON_USER: u8 = 1;
pub(crate) const PAUSE_REASON_EMERGENCY_STOP: u8 = 2;
pub(crate) const PAUSE_REASON_EXIT_RESTART: u8 = 3;

pub(crate) const WEAVE_SCHEMA_VERSION: i32 = 1;
pub(crate) const DEFAULT_WEAVE_TOKEN_BUDGET: u64 = 150_000;
pub(crate) const MAX_FINITE_WEAVE_TOKEN_BUDGET: u64 = 10_000_000;
pub(crate) const HIGH_COST_WARNING_THRESHOLD: u64 = 20_000;
pub(crate) const TIER1_DAILY_SOFT_CAP_TOKENS: u64 = 50_000;

#[cfg(test)]
pub(crate) type WeaveLlmHook = Arc<
    dyn Fn(&str, &AtomicBool) -> Result<MeteredCompletion, ReadonlyLlmError> + Send + Sync,
>;

pub(crate) struct ActiveWeaveWorker {
    pub(crate) run_id: String,
    pub(crate) pause: Arc<AtomicBool>,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) abort_in_flight: Arc<AtomicBool>,
    pub(crate) backend_switched: Arc<AtomicBool>,
    pub(crate) pause_reason_code: Arc<AtomicU8>,
    pub(crate) handle: Option<JoinHandle<()>>,
}

pub(crate) struct KbWeaveManager {
    pub(crate) worker: Mutex<Option<ActiveWeaveWorker>>,
    pub(crate) running: Arc<AtomicBool>,
    pub(crate) progress_cb: Mutex<Option<Arc<dyn Fn(Value) + Send + Sync>>>,
    pub(crate) last_emit: Mutex<Option<(String, Instant)>>,
    pub(crate) tier1_daily_tokens: Mutex<(String, u64)>,
    #[cfg(test)]
    pub(crate) test_llm_hook: Mutex<Option<WeaveLlmHook>>,
    #[cfg(test)]
    pub(crate) test_backend_meta: Mutex<Option<(String, bool)>>,
}

impl Default for KbWeaveManager {
    fn default() -> Self {
        Self::new()
    }
}

impl KbWeaveManager {
    pub(crate) fn new() -> Self {
        Self {
            worker: Mutex::new(None),
            running: Arc::new(AtomicBool::new(false)),
            progress_cb: Mutex::new(None),
            last_emit: Mutex::new(None),
            tier1_daily_tokens: Mutex::new((String::new(), 0)),
            #[cfg(test)]
            test_llm_hook: Mutex::new(None),
            #[cfg(test)]
            test_backend_meta: Mutex::new(None),
        }
    }

    pub(crate) fn set_progress_callback(&self, cb: Arc<dyn Fn(Value) + Send + Sync>) {
        if let Ok(mut slot) = self.progress_cb.lock() {
            *slot = Some(cb);
        }
    }

    pub(crate) fn emit_progress(&self, view: &KbWeaveRunStatusView, force: bool) {
        let should_emit = if force {
            true
        } else if let Ok(mut last) = self.last_emit.lock() {
            let key = format!("{}:{}:{}", view.run_id, view.status, view.stage);
            match last.as_ref() {
                Some((prev_key, at)) if *prev_key == key && at.elapsed() < Duration::from_millis(200) => false,
                _ => {
                    *last = Some((key, Instant::now()));
                    true
                }
            }
        } else {
            true
        };
        if !should_emit {
            return;
        }
        if force
            && let Ok(mut last) = self.last_emit.lock()
        {
            *last = Some((
                format!("{}:{}:{}", view.run_id, view.status, view.stage),
                Instant::now(),
            ));
        }
        if let Ok(slot) = self.progress_cb.lock()
            && let Some(cb) = slot.as_ref()
            && let Ok(val) = serde_json::to_value(view)
        {
            cb(val);
        }
    }

    pub(crate) fn quiescent(&self) -> bool {
        !self.running.load(Ordering::Acquire)
    }

    /// Signals any active background deep-weaving worker to pause cleanly (NEVER permanently
    /// cancelling resumable progress) and aborts any in-flight LLM call immediately before joining
    /// its thread without holding the worker mutex. Called during app exit (`restrict_local_before_exit`).
    pub(crate) fn request_stop(&self) {
        let handle = if let Ok(mut slot) = self.worker.lock() {
            if let Some(w) = slot.as_mut() {
                let _ = w.pause_reason_code.compare_exchange(
                    PAUSE_REASON_NONE,
                    PAUSE_REASON_EXIT_RESTART,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                w.pause.store(true, Ordering::Release);
                w.abort_in_flight.store(true, Ordering::Release);
                w.handle.take()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(h) = handle {
            let _ = h.join();
        }
        if let Ok(mut slot) = self.worker.lock()
            && slot.as_ref().is_some_and(|w| w.handle.is_none())
        {
            *slot = None;
        }
    }

    /// Non-blocking exit stop signal for `restrict_local_before_exit`: sets `PAUSE_REASON_EXIT_RESTART`
    /// (preserving an earlier emergency stop reason), pauses the worker, and aborts any in-flight
    /// LLM call immediately so exit teardown can stop all subsystems in parallel before joining threads.
    pub(crate) fn signal_exit_stop_nonblocking(&self) {
        if let Ok(slot) = self.worker.lock()
            && let Some(w) = slot.as_ref()
        {
            let _ = w.pause_reason_code.compare_exchange(
                PAUSE_REASON_NONE,
                PAUSE_REASON_EXIT_RESTART,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            w.pause.store(true, Ordering::Release);
            w.abort_in_flight.store(true, Ordering::Release);
        }
    }

    /// Non-blocking stop signal for Emergency Stop: aborts any in-flight LLM call immediately and
    /// checkpoints the run as resumable `paused` (`emergency_stop`) instead of permanently cancelling.
    pub(crate) fn signal_stop_nonblocking(&self) {
        if let Ok(slot) = self.worker.lock()
            && let Some(w) = slot.as_ref()
        {
            w.pause_reason_code
                .store(PAUSE_REASON_EMERGENCY_STOP, Ordering::Release);
            w.pause.store(true, Ordering::Release);
            w.abort_in_flight.store(true, Ordering::Release);
        }
    }

    /// Non-blocking signal when the user switches active external/builtin agents or updates
    /// agent permissions mid-weave: interrupts any blocking call on the old backend WITHOUT
    /// pausing or cancelling the run, so the worker seamlessly hands off the current batch onto
    /// the newly selected backend (or auto-pauses cleanly with an accurate reason if unauthorized).
    pub(crate) fn signal_backend_switched(&self) {
        if let Ok(slot) = self.worker.lock()
            && let Some(w) = slot.as_ref()
        {
            w.backend_switched.store(true, Ordering::Release);
            w.abort_in_flight.store(true, Ordering::Release);
        }
    }

    pub(crate) fn check_and_add_tier1_tokens(&self, add_tokens: u64) -> bool {
        let today = current_shanghai_date();
        let Ok(mut guard) = self.tier1_daily_tokens.lock() else {
            return false;
        };
        if guard.0 != today {
            *guard = (today, 0);
        }
        if guard.1 >= TIER1_DAILY_SOFT_CAP_TOKENS {
            return false;
        }
        guard.1 = guard.1.saturating_add(add_tokens);
        true
    }

    #[cfg(test)]
    pub(crate) fn set_test_llm_hook(
        &self,
        hook: Option<WeaveLlmHook>,
        backend_label: Option<(String, bool)>,
    ) {
        if let Ok(mut slot) = self.test_llm_hook.lock() {
            *slot = hook;
        }
        if let Ok(mut meta) = self.test_backend_meta.lock() {
            *meta = backend_label;
        }
    }

    #[cfg(test)]
    pub(crate) fn wait_for_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while self.running.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let handle = self
            .worker
            .lock()
            .ok()
            .and_then(|mut s| s.as_mut().and_then(|w| w.handle.take()));
        if let Some(h) = handle {
            let _ = h.join();
        }
        if let Ok(mut slot) = self.worker.lock()
            && slot.as_ref().is_some_and(|w| w.handle.is_none())
        {
            *slot = None;
        }
        true
    }
}

pub(crate) fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub(crate) fn stored_run_to_view(run: &StoredWeaveRun) -> KbWeaveRunStatusView {
    KbWeaveRunStatusView {
        run_id: run.run_id.clone(),
        mode: run.mode.clone(),
        status: run.status.clone(),
        stage: run.stage.clone(),
        backend_label: run.backend_label.clone(),
        estimated_tokens: run.estimated_tokens,
        max_token_budget: run.max_token_budget,
        tokens_in: run.tokens_in,
        tokens_out: run.tokens_out,
        llm_calls: run.llm_calls,
        total_items: run.total_items,
        completed_items: run.completed_items,
        nodes_upserted: run.nodes_upserted,
        edges_upserted: run.edges_upserted,
        workstreams_upserted: run.workstreams_upserted,
        insights_created: run.insights_created,
        pause_reason: run.pause_reason.clone(),
        error_message: run.error_message.clone(),
        started_ms: run.started_ms,
        updated_ms: run.updated_ms,
        finished_ms: run.finished_ms,
    }
}

pub(crate) fn stored_workstream_to_item(ws: &StoredWorkstream) -> KbWorkstreamItem {
    let milestones: Vec<KbWorkstreamMilestone> =
        serde_json::from_str(&ws.milestones_json).unwrap_or_default();
    let cadence = if ws.cadence.trim().is_empty() {
        None
    } else {
        Some(ws.cadence.clone())
    };
    KbWorkstreamItem {
        id: ws.id.clone(),
        title: ws.title.clone(),
        workstream_kind: ws.workstream_kind.clone(),
        cadence,
        health_status: ws.health_status.clone(),
        summary_md: ws.summary_md.clone(),
        current_state: ws.current_state.clone(),
        milestones,
        member_node_ids: ws.member_node_ids.clone(),
        key_people_ids: ws.key_people_ids.clone(),
        evidence_refs: ws.evidence_refs.clone(),
        valid_from_ms: ws.valid_from_ms,
        valid_until_ms: ws.valid_until_ms,
        last_activity_ms: ws.last_activity_ms,
        origin: ws.origin.clone(),
        user_pinned: ws.user_pinned,
        archived: ws.archived,
        updated_ms: ws.updated_ms,
    }
}

pub(crate) fn stored_insight_to_item(ins: &StoredWeaveInsight) -> KbWeaveInsightItem {
    KbWeaveInsightItem {
        id: ins.id.clone(),
        kind: ins.kind.clone(),
        severity: ins.severity.clone(),
        confidence: ins.confidence,
        title: ins.title.clone(),
        summary: ins.summary.clone(),
        action_suggestion: ins.action_suggestion.clone(),
        workstream_ids: ins.workstream_ids.clone(),
        related_node_ids: ins.related_node_ids.clone(),
        evidence_refs: ins.evidence_refs.clone(),
        status: ins.status.clone(),
        valid_from_ms: ins.valid_from_ms,
        valid_until_ms: ins.valid_until_ms,
        created_ms: ins.created_ms,
        updated_ms: ins.updated_ms,
        resolved_ms: ins.resolved_ms,
    }
}

fn parse_source_ref_key(key: &str) -> Option<SourceRef> {
    let clean = key.strip_prefix("source:").unwrap_or(key);
    let mut parts = clean.split(':');
    let dev = parts.next()?.parse::<uuid::Uuid>().ok()?;
    let stream = parts.next()?.parse::<uuid::Uuid>().ok()?;
    let seq = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(SourceRef {
        device_id: memoweave_domain::DeviceId::try_from(dev).ok()?,
        stream_id: memoweave_domain::StreamId::try_from(stream).ok()?,
        sequence: seq,
    })
}

fn source_ref_permitted(cfg: &RetrievalBridgeConfig, sr: &SourceRef) -> bool {
    let key = sr.idempotency_key();
    if let Some(allowed) = cfg.allowed_source_ids.as_ref()
        && !allowed.contains(&key)
    {
        return false;
    }
    let Ok(record) = cfg.sources.current(sr, &UseScope::LongTerm) else {
        return false;
    };
    record.use_scope == UseScope::LongTerm && (cfg.permit_source)(&record)
}

/// Fail-closed scoped evidence checker constructed ONCE per query (O(N+M) instead of O(N*M))
/// for `kb_list_workstreams_scoped` and `kb_list_weave_insights_scoped`.
/// Enforces `permit_source`, `allowed_source_ids`, archived exclusion, `timeline:`/`event:`
/// parity, and `allow_visual_chat_context` gating on `visual:`/`screen:` refs.
pub(crate) struct ScopedEvidenceChecker {
    allowed_timelines: BTreeSet<String>,
    denied_timelines: BTreeSet<String>,
    allowed_nodes: BTreeSet<String>,
    denied_nodes: BTreeSet<String>,
    merges: BTreeMap<String, String>,
    allow_visual: bool,
}

impl ScopedEvidenceChecker {
    pub(crate) fn new(root: &DesktopRoot, cfg: &RetrievalBridgeConfig) -> Self {
        let kb = root.kb_store_ref();
        let archives = kb.list_archives().unwrap_or_default();
        let overrides = kb.list_overrides().unwrap_or_default();
        let merges = kb.list_merges().unwrap_or_default();
        let entries = kb.list_timeline_entries(false).unwrap_or_default();
        let mut allowed_timelines: BTreeSet<String> = BTreeSet::new();
        let mut denied_timelines: BTreeSet<String> = BTreeSet::new();
        for entry in &entries {
            let id_str = entry.id.to_string();
            let is_arch = archives
                .get(&("timeline".into(), id_str.clone()))
                .is_some_and(|a| a.archived);
            let refs = entry.all_source_refs();
            let permitted = if is_arch {
                false
            } else if refs.is_empty() {
                cfg.allowed_source_ids
                    .as_ref()
                    .is_none_or(|allow| allow.contains(&format!("timeline:{id_str}")))
            } else {
                refs.iter().all(|sr| source_ref_permitted(cfg, sr))
            };
            if permitted {
                allowed_timelines.insert(id_str);
            } else {
                denied_timelines.insert(id_str);
            }
        }

        let nodes = kb.list_nodes(false).unwrap_or_default();
        let mut denied_nodes: BTreeSet<String> = BTreeSet::new();
        let mut allowed_nodes: BTreeSet<String> = BTreeSet::new();
        for node in &nodes {
            let is_arch = archives
                .get(&("node".into(), node.id.clone()))
                .is_some_and(|a| a.archived);
            let is_override_deleted = overrides.get(&node.id).is_some_and(|o| o.deleted);
            let mut node_ok = !is_arch && !is_override_deleted;
            let ev_ids = overrides
                .get(&node.id)
                .and_then(|o| o.evidence_ids.as_ref())
                .unwrap_or(&node.evidence_ids);
            if node_ok && !ev_ids.is_empty() {
                for ev in ev_ids {
                    let clean_ev = ev.trim();
                    if clean_ev.starts_with("visual:") || clean_ev.starts_with("screen:") {
                        if !cfg.allow_visual_chat_context {
                            node_ok = false;
                            break;
                        }
                        if let Some(allow) = cfg.allowed_source_ids.as_ref()
                            && !allow.contains(clean_ev)
                        {
                            node_ok = false;
                            break;
                        }
                    } else if let Some(sr) = parse_source_ref_key(clean_ev) {
                        if !source_ref_permitted(cfg, &sr) {
                            node_ok = false;
                            break;
                        }
                    } else if let Some(tid) = clean_ev
                        .strip_prefix("timeline:")
                        .or_else(|| clean_ev.strip_prefix("event:"))
                        && !allowed_timelines.contains(tid)
                    {
                        node_ok = false;
                        break;
                    }
                }
            } else if node_ok
                && let Some(allow) = cfg.allowed_source_ids.as_ref()
                && !allow.contains(&format!("node:{}", node.id))
                && !allow.contains(&node.id)
            {
                node_ok = false;
            }
            if node_ok {
                allowed_nodes.insert(node.id.clone());
            } else {
                denied_nodes.insert(node.id.clone());
            }
        }

        Self {
            allowed_timelines,
            denied_timelines,
            allowed_nodes,
            denied_nodes,
            merges,
            allow_visual: cfg.allow_visual_chat_context,
        }
    }

    pub(crate) fn allows(
        &self,
        evidence_refs: &[String],
        related_node_ids: &[String],
        cfg: &RetrievalBridgeConfig,
    ) -> bool {
        let mut permitted_ref_count = 0usize;
        for r in evidence_refs {
            let clean = r.trim();
            if clean.is_empty() {
                continue;
            }
            if clean.starts_with("visual:") || clean.starts_with("screen:") {
                if !self.allow_visual {
                    return false;
                }
                if let Some(allow) = cfg.allowed_source_ids.as_ref()
                    && !allow.contains(clean)
                {
                    return false;
                }
                permitted_ref_count += 1;
            } else if let Some(sr) = parse_source_ref_key(clean) {
                if !source_ref_permitted(cfg, &sr) {
                    return false;
                }
                permitted_ref_count += 1;
            } else if let Some(tid) = clean
                .strip_prefix("timeline:")
                .or_else(|| clean.strip_prefix("event:"))
            {
                if self.denied_timelines.contains(tid) || !self.allowed_timelines.contains(tid) {
                    return false;
                }
                permitted_ref_count += 1;
            } else if let Some(raw_nid) = clean.strip_prefix("node:") {
                let nid = KbStore::resolve_merge_target(&self.merges, raw_nid);
                if self.denied_nodes.contains(&nid) || !self.allowed_nodes.contains(&nid) {
                    return false;
                }
                permitted_ref_count += 1;
            } else if let Some(allow) = cfg.allowed_source_ids.as_ref() {
                if !allow.contains(clean) {
                    return false;
                }
                permitted_ref_count += 1;
            } else {
                let nid = KbStore::resolve_merge_target(&self.merges, clean);
                if self.denied_nodes.contains(&nid) || !self.allowed_nodes.contains(&nid) {
                    return false;
                }
                permitted_ref_count += 1;
            }
        }

        for nid in related_node_ids {
            let raw = nid.trim().strip_prefix("node:").unwrap_or(nid.trim());
            if raw.is_empty() {
                continue;
            }
            let resolved = KbStore::resolve_merge_target(&self.merges, raw);
            if self.denied_nodes.contains(&resolved) {
                return false;
            }
        }

        if cfg.allowed_source_ids.is_some() && permitted_ref_count == 0 {
            return false;
        }
        true
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct Tier1WeaveOutcome {
    pub(crate) used_llm: bool,
    pub(crate) nodes_upserted: u32,
    pub(crate) edges_upserted: u32,
    pub(crate) tokens_in: u64,
    pub(crate) tokens_out: u64,
    pub(crate) skipped_reason: Option<String>,
}

impl DesktopRoot {
    pub(crate) fn kb_estimate_weave_cost_impl(
        &self,
        scope: Option<&str>,
    ) -> Result<KbWeaveCostEstimate, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "本机工作记忆当前未开启，无法估算深度梳理额度。",
            ));
        }
        estimator::estimate_weave_cost(self, scope)
    }

    pub(crate) fn kb_get_weave_status_impl(
        &self,
        run_id: Option<&str>,
    ) -> Result<Option<KbWeaveRunStatusView>, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "本机工作记忆当前未开启，无法读取深度梳理状态。",
            ));
        }
        let kb = self.kb_store_ref();
        let row = match run_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => kb.get_weave_run(id)?,
            None => kb.latest_weave_run()?,
        };
        Ok(row.map(|r| stored_run_to_view(&r)))
    }

    pub(crate) fn kb_start_weave_run_impl(
        &self,
        scope: Option<&str>,
        confirmed_token_estimate: Option<u64>,
        max_token_budget: Option<u64>,
        engine_override: Option<&str>,
    ) -> Result<KbWeaveRunStatusView, UiError> {
        if self.is_globally_stopped() {
            return Err(error(
                "global_work_stopped",
                "新工作已暂停。请先核对停止状态并恢复工作。",
            ));
        }
        if !self.profile().memory_allowed(Stage::Persist)
            || !self.profile().memory_allowed(Stage::QueryDisplay)
        {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再启动 AI 深度梳理。",
            ));
        }
        if max_token_budget.is_some_and(|b| b > MAX_FINITE_WEAVE_TOKEN_BUDGET) {
            return Err(error(
                "invalid_request",
                "单次深度梳理 Token 上限不可超过 10,000,000。",
            ));
        }
        let norm_scope = estimator::normalize_scope(scope);
        let backend = estimator::detect_active_weave_backend(self, engine_override);
        if !backend.llm_ready {
            return Err(error(
                "weave_llm_unavailable",
                &backend
                    .unavailable_reason
                    .unwrap_or_else(|| "尚未配置可用于深度梳理的模型或未开启记忆读取授权。".into()),
            ));
        }
        let estimate = estimator::estimate_weave_cost(self, Some(norm_scope))?;
        if estimate.high_cost_warning && confirmed_token_estimate.unwrap_or(0) == 0 {
            return Err(error(
                "weave_confirmation_required",
                &format!(
                    "本次深度梳理预计消耗约 {} Tokens，请先核对预估额度并显式确认后再启动。",
                    estimate.estimated_total_tokens
                ),
            ));
        }

        let mgr = self.kb_weave_ref();
        let mut worker_slot = mgr
            .worker
            .lock()
            .map_err(|_| error("weave_busy", "深度梳理服务忙，请稍后重试。"))?;
        if mgr.running.load(Ordering::Acquire) {
            return Err(error(
                "weave_already_running",
                "已有正在运行的 AI 深度梳理任务，请先暂停或等待其完成。",
            ));
        }
        if let Some(mut stale) = worker_slot.take()
            && let Some(h) = stale.handle.take()
        {
            let _ = h.join();
        }

        let ts = now_ms();
        let run_id = format!("weave-{}", RunId::new());
        // `Some(0)` explicitly means unlimited (`0`, no hard token cap);
        // `Some(n)` enforces a hard ceiling of `n`; `None` (omitted) falls back to the safe default.
        let budget = match max_token_budget {
            Some(0) => 0,
            Some(n) => n,
            None => DEFAULT_WEAVE_TOKEN_BUDGET,
        };
        let scope_json = serde_json::json!({
            "scope": norm_scope,
            "engine_override": engine_override.map(str::trim).filter(|s| !s.is_empty()),
        })
        .to_string();
        let initial_run = StoredWeaveRun {
            run_id: run_id.clone(),
            mode: "tier2_deep".into(),
            scope_json,
            schema_version: WEAVE_SCHEMA_VERSION,
            status: "running".into(),
            stage: "distill".into(),
            backend_label: backend.label.clone(),
            estimated_tokens: estimate.estimated_total_tokens,
            max_token_budget: budget,
            tokens_in: 0,
            tokens_out: 0,
            llm_calls: 0,
            total_items: estimate.total_items,
            completed_items: estimate.cached_items,
            nodes_upserted: 0,
            edges_upserted: 0,
            workstreams_upserted: 0,
            insights_created: 0,
            cursor_json: "{}".into(),
            pause_reason: None,
            error_message: None,
            started_ms: ts,
            updated_ms: ts,
            finished_ms: None,
        };
        self.kb_store_ref().upsert_weave_run(&initial_run, false)?;
        let initial_view = stored_run_to_view(&initial_run);
        mgr.emit_progress(&initial_view, true);

        let pause = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let abort_in_flight = Arc::new(AtomicBool::new(false));
        let backend_switched = Arc::new(AtomicBool::new(false));
        let pause_reason_code = Arc::new(AtomicU8::new(PAUSE_REASON_NONE));
        mgr.running.store(true, Ordering::Release);
        let weak_root = self.self_weak_arc();
        let p_clone = pause.clone();
        let c_clone = cancel.clone();
        let a_clone = abort_in_flight.clone();
        let s_clone = backend_switched.clone();
        let r_clone = pause_reason_code.clone();
        let run_clone = initial_run.clone();
        let handle = std::thread::Builder::new()
            .name("kb-deep-weave".into())
            .spawn(move || {
                pipeline::run_deep_weave_worker(
                    weak_root,
                    run_clone,
                    p_clone,
                    c_clone,
                    a_clone,
                    s_clone,
                    r_clone,
                );
            })
            .map_err(|_| {
                mgr.running.store(false, Ordering::Release);
                error("weave_spawn_failed", "无法启动后台深度梳理线程。")
            })?;
        *worker_slot = Some(ActiveWeaveWorker {
            run_id,
            pause,
            cancel,
            abort_in_flight,
            backend_switched,
            pause_reason_code,
            handle: Some(handle),
        });
        Ok(initial_view)
    }

    pub(crate) fn kb_resume_weave_run_impl(
        &self,
        run_id: &str,
        max_token_budget: Option<u64>,
    ) -> Result<KbWeaveRunStatusView, UiError> {
        if self.is_globally_stopped() {
            return Err(error(
                "global_work_stopped",
                "新工作已暂停。请先核对停止状态并恢复工作。",
            ));
        }
        if !self.profile().memory_allowed(Stage::Persist)
            || !self.profile().memory_allowed(Stage::QueryDisplay)
        {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再恢复 AI 深度梳理。",
            ));
        }
        if max_token_budget.is_some_and(|b| b > MAX_FINITE_WEAVE_TOKEN_BUDGET) {
            return Err(error(
                "invalid_request",
                "单次深度梳理 Token 上限不可超过 10,000,000。",
            ));
        }
        let mut run = self
            .kb_store_ref()
            .get_weave_run(run_id.trim())?
            .ok_or_else(|| error("not_found", "未找到指定的深度梳理任务。"))?;
        if !matches!(run.status.as_str(), "paused" | "failed") {
            return Err(error(
                "invalid_weave_state",
                "仅支持恢复处于暂停或异常中断状态的深度梳理任务。",
            ));
        }
        let engine_override = serde_json::from_str::<Value>(&run.scope_json)
            .ok()
            .and_then(|v| {
                v.get("engine_override")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        let backend = estimator::detect_active_weave_backend(self, engine_override.as_deref());
        if !backend.llm_ready {
            return Err(error(
                "weave_llm_unavailable",
                &backend
                    .unavailable_reason
                    .unwrap_or_else(|| "尚未配置可用于恢复梳理的模型或未开启记忆读取授权。".into()),
            ));
        }

        let mgr = self.kb_weave_ref();
        let mut worker_slot = mgr
            .worker
            .lock()
            .map_err(|_| error("weave_busy", "深度梳理服务忙，请稍后重试。"))?;
        if mgr.running.load(Ordering::Acquire) {
            return Err(error(
                "weave_already_running",
                "已有正在运行的 AI 深度梳理任务。",
            ));
        }
        if let Some(mut stale) = worker_slot.take()
            && let Some(h) = stale.handle.take()
        {
            let _ = h.join();
        }

        // `Some(0)` explicitly clears any previous finite cap so the resumed run is unlimited.
        if let Some(new_budget) = max_token_budget {
            run.max_token_budget = new_budget;
        }
        let spent_tokens = run.tokens_in.saturating_add(run.tokens_out);
        if run.max_token_budget > 0 && spent_tokens >= run.max_token_budget {
            return Err(error(
                "weave_budget_already_reached",
                &format!(
                    "当前任务已消耗 {spent_tokens} Tokens，已达到所设上限 {} Tokens；请调高上限或切换为「不设上限」后再继续。",
                    run.max_token_budget
                ),
            ));
        }
        run.status = "running".into();
        run.pause_reason = None;
        run.error_message = None;
        run.finished_ms = None;
        run.backend_label = backend.label;
        run.updated_ms = now_ms();
        self.kb_store_ref().upsert_weave_run(&run, false)?;
        let view = stored_run_to_view(&run);
        mgr.emit_progress(&view, true);

        let pause = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let abort_in_flight = Arc::new(AtomicBool::new(false));
        let backend_switched = Arc::new(AtomicBool::new(false));
        let pause_reason_code = Arc::new(AtomicU8::new(PAUSE_REASON_NONE));
        mgr.running.store(true, Ordering::Release);
        let weak_root = self.self_weak_arc();
        let p_clone = pause.clone();
        let c_clone = cancel.clone();
        let a_clone = abort_in_flight.clone();
        let s_clone = backend_switched.clone();
        let r_clone = pause_reason_code.clone();
        let run_clone = run.clone();
        let handle = std::thread::Builder::new()
            .name("kb-deep-weave-resume".into())
            .spawn(move || {
                pipeline::run_deep_weave_worker(
                    weak_root,
                    run_clone,
                    p_clone,
                    c_clone,
                    a_clone,
                    s_clone,
                    r_clone,
                );
            })
            .map_err(|_| {
                mgr.running.store(false, Ordering::Release);
                error("weave_spawn_failed", "无法恢复后台深度梳理线程。")
            })?;
        *worker_slot = Some(ActiveWeaveWorker {
            run_id: run.run_id,
            pause,
            cancel,
            abort_in_flight,
            backend_switched,
            pause_reason_code,
            handle: Some(handle),
        });
        Ok(view)
    }

    pub(crate) fn kb_pause_or_cancel_weave_run_impl(
        &self,
        run_id: &str,
        cancel_run: bool,
    ) -> Result<Option<KbWeaveRunStatusView>, UiError> {
        let id = run_id.trim();
        let mgr = self.kb_weave_ref();
        let mut signaled_active = false;
        if let Ok(slot) = mgr.worker.lock()
            && let Some(w) = slot.as_ref()
            && w.run_id == id
        {
            if cancel_run {
                w.cancel.store(true, Ordering::Release);
            } else {
                w.pause_reason_code
                    .store(PAUSE_REASON_USER, Ordering::Release);
                w.pause.store(true, Ordering::Release);
            }
            w.abort_in_flight.store(true, Ordering::Release);
            signaled_active = true;
        }
        let kb = self.kb_store_ref();
        let Some(mut run) = kb.get_weave_run(id)? else {
            return Ok(None);
        };
        let target_status = if cancel_run { "cancelled" } else { "paused" };
        if !signaled_active || run.status == "paused" || run.status == "running" {
            let ts = now_ms();
            run.status = target_status.into();
            run.pause_reason = Some(
                if cancel_run {
                    "user_cancelled"
                } else {
                    "user_paused"
                }
                .into(),
            );
            run.updated_ms = ts;
            if cancel_run {
                run.finished_ms = Some(ts);
            }
            // Write status immediately if memory persistence is available; if called during
            // memory-off or Emergency Stop, the atomic signal already stops the worker cleanly.
            let _ = kb.upsert_weave_run(&run, false);
        }
        let view = stored_run_to_view(&run);
        mgr.emit_progress(&view, true);
        Ok(Some(view))
    }

    pub(crate) fn kb_list_workstreams_impl(
        &self,
        include_archived: bool,
        limit: usize,
    ) -> Result<KbWorkstreamsView, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "本机工作记忆当前未开启，无法读取工作脉络列表。",
            ));
        }
        let lim = limit.clamp(1, 100);
        let rows = self.kb_store_ref().list_workstreams(include_archived, lim)?;
        let items: Vec<KbWorkstreamItem> = rows.iter().map(stored_workstream_to_item).collect();
        let total = items.len();
        Ok(KbWorkstreamsView {
            workstreams: items,
            total,
        })
    }

    pub(crate) fn kb_list_workstreams_scoped(
        &self,
        include_archived: bool,
        limit: usize,
        cfg: &RetrievalBridgeConfig,
    ) -> Result<KbWorkstreamsView, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "本机工作记忆当前未开启，无法读取工作脉络列表。",
            ));
        }
        let lim = limit.clamp(1, 100);
        let checker = ScopedEvidenceChecker::new(self, cfg);
        let rows = self
            .kb_store_ref()
            .list_workstreams(include_archived, lim.saturating_mul(3).min(200))?;
        let mut items: Vec<KbWorkstreamItem> = Vec::new();
        for ws in &rows {
            if !checker.allows(&ws.evidence_refs, &ws.member_node_ids, cfg) {
                continue;
            }
            items.push(stored_workstream_to_item(ws));
            if items.len() >= lim {
                break;
            }
        }
        let total = items.len();
        Ok(KbWorkstreamsView {
            workstreams: items,
            total,
        })
    }

    pub(crate) fn kb_list_weave_insights_impl(
        &self,
        status: Option<&str>,
        kind_filter: Option<&str>,
        workstream_id: Option<&str>,
        limit: usize,
    ) -> Result<KbWeaveInsightsView, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "本机工作记忆当前未开启，无法读取脉络洞察列表。",
            ));
        }
        let lim = limit.clamp(1, 100);
        let kb = self.kb_store_ref();
        let rows = kb.list_weave_insights(status, kind_filter, workstream_id, lim)?;
        let all_active = kb.list_weave_insights(Some("active"), None, None, 500)?;
        let active_count = all_active.len();
        let high_severity_count = all_active
            .iter()
            .filter(|i| matches!(i.severity.as_str(), "high" | "critical"))
            .count();
        let items: Vec<KbWeaveInsightItem> = rows.iter().map(stored_insight_to_item).collect();
        let total = items.len();
        Ok(KbWeaveInsightsView {
            insights: items,
            total,
            active_count,
            high_severity_count,
        })
    }

    pub(crate) fn kb_list_weave_insights_scoped(
        &self,
        status: Option<&str>,
        kind_filter: Option<&str>,
        workstream_id: Option<&str>,
        limit: usize,
        cfg: &RetrievalBridgeConfig,
    ) -> Result<KbWeaveInsightsView, UiError> {
        if !self.profile().memory_allowed(Stage::QueryDisplay) {
            return Err(error(
                "memory_disabled",
                "本机工作记忆当前未开启，无法读取脉络洞察列表。",
            ));
        }
        let lim = limit.clamp(1, 100);
        let checker = ScopedEvidenceChecker::new(self, cfg);
        let kb = self.kb_store_ref();
        let rows = kb.list_weave_insights(
            status,
            kind_filter,
            workstream_id,
            lim.saturating_mul(3).min(200),
        )?;
        let mut items: Vec<KbWeaveInsightItem> = Vec::new();
        for ins in &rows {
            if !checker.allows(&ins.evidence_refs, &ins.related_node_ids, cfg) {
                continue;
            }
            items.push(stored_insight_to_item(ins));
            if items.len() >= lim {
                break;
            }
        }
        let all_active = kb.list_weave_insights(Some("active"), None, None, 500)?;
        let filtered_active: Vec<&StoredWeaveInsight> = all_active
            .iter()
            .filter(|ins| checker.allows(&ins.evidence_refs, &ins.related_node_ids, cfg))
            .collect();
        let active_count = filtered_active.len();
        let high_severity_count = filtered_active
            .iter()
            .filter(|i| matches!(i.severity.as_str(), "high" | "critical"))
            .count();
        let total = items.len();
        Ok(KbWeaveInsightsView {
            insights: items,
            total,
            active_count,
            high_severity_count,
        })
    }

    pub(crate) fn kb_resolve_weave_insight_impl(
        &self,
        insight_id: &str,
        status: &str,
        note: Option<&str>,
    ) -> Result<(KbWeaveInsightItem, u32), UiError> {
        if self.is_globally_stopped() {
            return Err(error(
                "global_work_stopped",
                "新工作已暂停。请先核对停止状态并恢复工作。",
            ));
        }
        if !self.profile().memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_disabled",
                "请先开启本机工作记忆后再处理工作脉络洞察。",
            ));
        }
        let kb = self.kb_store_ref();
        let updated = kb
            .resolve_weave_insight(insight_id.trim(), status, note)?
            .ok_or_else(|| error("not_found", "未找到指定的工作脉络洞察。"))?;
        let active_count = kb
            .list_weave_insights(Some("active"), None, None, 500)?
            .len() as u32;
        self.notify_topics_changed(&["data"]);
        Ok((stored_insight_to_item(&updated), active_count))
    }

    /// Tier 1 fast incremental weaving for a single new/updated item.
    /// Uses candidate-retrieved open-schema LLM extraction when configured and within the
    /// daily soft token cap; falls back gracefully to zero-hallucination offline structural
    /// metadata without ever emitting rigid template false positives.
    #[allow(dead_code)]
    pub(crate) fn run_tier1_incremental_weave_item(
        &self,
        item_key: &str,
        title: &str,
        body: &str,
        occurred_ms: i64,
    ) -> Result<Tier1WeaveOutcome, UiError> {
        if self.is_globally_stopped()
            || !self.profile().memory_allowed(Stage::Persist)
            || !self.profile().memory_allowed(Stage::QueryDisplay)
        {
            return Ok(Tier1WeaveOutcome {
                used_llm: false,
                nodes_upserted: 0,
                edges_upserted: 0,
                tokens_in: 0,
                tokens_out: 0,
                skipped_reason: Some("blocked_or_memory_off".into()),
            });
        }
        let clean_title = title.trim();
        let clean_body = body.trim();
        if clean_title.is_empty() && clean_body.is_empty() {
            return Ok(Tier1WeaveOutcome {
                used_llm: false,
                nodes_upserted: 0,
                edges_upserted: 0,
                tokens_in: 0,
                tokens_out: 0,
                skipped_reason: Some("empty_content".into()),
            });
        }
        let hash = sha256_hex(&format!("{clean_title}\n{clean_body}"));
        let kb = self.kb_store_ref();
        if let Some(prev) = kb.get_weave_item(item_key, WEAVE_SCHEMA_VERSION)?
            && prev.status == "completed"
            && prev.content_sha256 == hash
        {
            return Ok(Tier1WeaveOutcome {
                used_llm: false,
                nodes_upserted: 0,
                edges_upserted: 0,
                tokens_in: 0,
                tokens_out: 0,
                skipped_reason: Some("cached_unchanged".into()),
            });
        }

        let backend = estimator::detect_active_weave_backend(self, None);
        if !backend.llm_ready {
            return Ok(Tier1WeaveOutcome {
                used_llm: false,
                nodes_upserted: 0,
                edges_upserted: 0,
                tokens_in: 0,
                tokens_out: 0,
                skipped_reason: Some("offline_structural_fallback".into()),
            });
        }
        if !self.kb_weave_ref().check_and_add_tier1_tokens(0) {
            return Ok(Tier1WeaveOutcome {
                used_llm: false,
                nodes_upserted: 0,
                edges_upserted: 0,
                tokens_in: 0,
                tokens_out: 0,
                skipped_reason: Some("tier1_daily_soft_cap_reached".into()),
            });
        }

        let occurred_date = crate::kb_context::format_work_date(occurred_ms)
            .unwrap_or_else(current_shanghai_date);
        let item = estimator::EligibleWeaveItem {
            item_key: item_key.to_owned(),
            kind: "incremental".into(),
            title: clean_title.to_owned(),
            body: clean_body.to_owned(),
            occurred_ms,
            occurred_date,
            content_sha256: hash,
            est_tokens: crate::desktop_llm::estimate_bilingual_tokens(&format!(
                "{clean_title}\n{clean_body}"
            )),
            source_label: None,
            project_id: None,
        };
        let candidates = pipeline::retrieve_candidate_nodes(self, &[item.clone()], 12);
        let prompt = prompts::build_stage1_distill_prompt(&[item.clone()], &candidates);
        let cancel = self.controls_signal();
        let tier1_switched = AtomicBool::new(false);
        let completion = match pipeline::invoke_metered_with_retry(
            self,
            &prompt,
            None,
            Duration::from_secs(45),
            &cancel,
            &AtomicBool::new(false),
            &cancel,
            &tier1_switched,
            || {},
        ) {
            Ok(c) => c,
            Err(_) => {
                return Ok(Tier1WeaveOutcome {
                    used_llm: false,
                    nodes_upserted: 0,
                    edges_upserted: 0,
                    tokens_in: 0,
                    tokens_out: 0,
                    skipped_reason: Some("llm_error_offline_fallback".into()),
                });
            }
        };
        let _ = self
            .kb_weave_ref()
            .check_and_add_tier1_tokens(completion.input_tokens + completion.output_tokens);
        let batch_haystack = format!("{}\n{}", item.title, item.body);
        let candidate_ids: BTreeSet<String> = candidates.iter().map(|c| c.id.clone()).collect();
        let parsed = prompts::parse_stage1_output(&completion.text, &batch_haystack, &candidate_ids);
        let ts = now_ms();
        let (nodes_up, edges_up) =
            apply_distilled_graph_updates(kb, &parsed, &[item.item_key.clone()], ts);
        let receipt = StoredWeaveItem {
            item_key: item.item_key,
            schema_version: WEAVE_SCHEMA_VERSION,
            content_sha256: item.content_sha256,
            run_id: format!("tier1-{ts}"),
            status: "completed".into(),
            distilled_json: serde_json::to_string(&parsed).unwrap_or_else(|_| "{}".into()),
            tokens_in: completion.input_tokens,
            tokens_out: completion.output_tokens,
            updated_ms: ts,
        };
        let _ = kb.upsert_weave_item(&receipt, true);
        if nodes_up > 0 || edges_up > 0 {
            self.notify_topics_changed(&["data"]);
        }
        Ok(Tier1WeaveOutcome {
            used_llm: true,
            nodes_upserted: nodes_up,
            edges_upserted: edges_up,
            tokens_in: completion.input_tokens,
            tokens_out: completion.output_tokens,
            skipped_reason: None,
        })
    }
}

pub(crate) fn apply_distilled_graph_updates(
    kb: &crate::kb_store::KbStore,
    parsed: &prompts::Stage1Parsed,
    batch_item_keys: &[String],
    ts: i64,
) -> (u32, u32) {
    let existing_nodes = kb.list_nodes(false).unwrap_or_default();
    let existing_overrides = kb.list_overrides().unwrap_or_default();
    let mut existing_by_id: std::collections::BTreeMap<String, StoredKbNode> =
        existing_nodes.into_iter().map(|n| (n.id.clone(), n)).collect();
    let mut label_to_id: std::collections::BTreeMap<String, String> = existing_by_id
        .values()
        .map(|n| (n.title.trim().to_lowercase(), n.id.clone()))
        .collect();

    let mut nodes_up = 0u32;
    let mut created_or_matched_ids: BTreeSet<String> = existing_by_id.keys().cloned().collect();
    for ent in &parsed.entities {
        let label_lc = ent.label.trim().to_lowercase();
        let target_id = ent
            .matched_existing_id
            .as_ref()
            .filter(|id| existing_by_id.contains_key(*id))
            .cloned()
            .or_else(|| label_to_id.get(&label_lc).cloned());
        if let Some(eid) = target_id {
            // Non-destructive: never overwrite user-curated or manual nodes.
            if let Some(prev) = existing_by_id.get(&eid)
                && !matches!(prev.origin.as_str(), "manual" | "curated")
                && existing_overrides.get(&eid).is_none()
            {
                let mut updated = prev.clone();
                if updated.summary.trim().is_empty() && !ent.summary.trim().is_empty() {
                    updated.summary = ent.summary.clone();
                }
                for al in &ent.aliases {
                    if !updated.aliases.iter().any(|x| x.eq_ignore_ascii_case(al)) {
                        updated.aliases.push(al.clone());
                    }
                }
                for ev in batch_item_keys {
                    if !updated.evidence_ids.contains(ev) && updated.evidence_ids.len() < 32 {
                        updated.evidence_ids.push(ev.clone());
                    }
                }
                updated.updated_ms = ts;
                if kb
                    .upsert_nodes_and_edges_batch(
                        std::slice::from_ref(&updated),
                        &[],
                        "weave_upsert_node",
                        true,
                    )
                    .is_ok()
                {
                    existing_by_id.insert(eid.clone(), updated);
                    nodes_up += 1;
                }
            }
            label_to_id.insert(label_lc, eid.clone());
            created_or_matched_ids.insert(eid);
        } else {
            let slug = &sha256_hex(&format!("weave-node:{}:{}", ent.kind, label_lc))[..16];
            let new_id = format!("weave:{slug}");
            let node = StoredKbNode {
                id: new_id.clone(),
                kind: ent.kind.clone(),
                title: ent.label.clone(),
                summary: ent.summary.clone(),
                tags: vec!["AI织网".into()],
                aliases: ent.aliases.clone(),
                project_id: None,
                role: ent.role.clone(),
                identity: None,
                verified: false,
                origin: "llm_woven".into(),
                evidence_ids: batch_item_keys.iter().take(16).cloned().collect(),
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            };
            if kb
                .upsert_nodes_and_edges_batch(
                    std::slice::from_ref(&node),
                    &[],
                    "weave_upsert_node",
                    true,
                )
                .is_ok()
            {
                existing_by_id.insert(new_id.clone(), node);
                label_to_id.insert(label_lc, new_id.clone());
                created_or_matched_ids.insert(new_id);
                nodes_up += 1;
            }
        }
    }

    let mut edges_to_upsert: Vec<StoredBiTemporalEdge> = Vec::new();
    for rel in &parsed.relations {
        let resolve = |raw: &str| -> Option<String> {
            let trimmed = raw.trim();
            if created_or_matched_ids.contains(trimmed) {
                return Some(trimmed.to_owned());
            }
            label_to_id.get(&trimmed.to_lowercase()).cloned()
        };
        let (Some(from_id), Some(to_id)) = (resolve(&rel.from_ref), resolve(&rel.to_ref)) else {
            continue;
        };
        if from_id == to_id {
            continue;
        }
        let edge_id = format!(
            "kb-edge:weave:{}",
            &sha256_hex(&format!("{from_id}->{to_id}:{}", rel.relation))[..16]
        );
        let mut evidence_ids: Vec<String> = batch_item_keys.iter().take(8).cloned().collect();
        if let Some(ev) = &rel.evidence_ref
            && !evidence_ids.contains(ev)
        {
            evidence_ids.push(ev.clone());
        }
        edges_to_upsert.push(StoredBiTemporalEdge {
            edge: StoredKbEdge {
                id: edge_id,
                from_id,
                to_id,
                relation: rel.relation.clone(),
                relation_label: rel.relation_label.clone(),
                note: rel.note.clone(),
                origin: "llm_woven".into(),
                evidence_ids,
                created_ms: ts,
                updated_ms: ts,
                deleted: false,
            },
            valid_from_ms: rel.valid_from_ms,
            valid_until_ms: rel.valid_until_ms,
            confidence: Some(rel.confidence.clamp(0.0, 1.0)),
            superseded_by_edge_id: None,
        });
    }
    let edges_up = kb
        .upsert_bitemporal_edges_batch(&edges_to_upsert, true)
        .unwrap_or(0);
    (nodes_up, edges_up)
}
