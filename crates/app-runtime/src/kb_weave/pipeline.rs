//! Resumable 4-Stage Map-Reduce Deep Knowledge Weaving Worker (`distill` -> `link` ->
//! `workstream` -> `insight` -> `done`).
//!
//! Enforces Emergency Stop (`controls.signal`), Pause/Cancel, hard `max_token_budget` ceiling,
//! transient 429/5xx retry with 100ms cancel polling, content-free telemetry recording, and
//! background-priority SQLite checkpoints.

use super::{
    PAUSE_REASON_EMERGENCY_STOP, PAUSE_REASON_EXIT_RESTART, WEAVE_SCHEMA_VERSION,
    apply_distilled_graph_updates,
    estimator::{self, EligibleWeaveItem},
    prompts::{self, CandidateNodeSnippet},
    sha256_hex, stored_run_to_view,
};
use crate::{
    desktop_llm::{MeteredCompletion, ReadonlyLlmError, ReadonlyLlmErrorKind},
    desktop_root::DesktopRoot,
    kb_index::extract_terms,
    kb_store::{
        StoredBiTemporalEdge, StoredKbEdge, StoredKbNode, StoredWeaveInsight, StoredWeaveItem,
        StoredWeaveRun, StoredWorkstream, now_ms,
    },
    usage_telemetry::TurnTelemetryRecord,
};
use memoweave_domain::RunId;
use memoweave_memory_graph::{
    hub_ranking::HubEdgeInput,
    weaving_topology::{CandidatePackConfig, WeaveNodeInput, build_cross_doc_candidate_packs},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct WeaveCursor {
    #[serde(default)]
    stage2_completed_packs: Vec<String>,
    #[serde(default)]
    stage3_done: bool,
    #[serde(default)]
    stage4_done: bool,
}

enum ControlStop {
    Paused(&'static str),
    Cancelled(&'static str),
}

fn resolve_pause_reason(root: &DesktopRoot, pause_reason_code: &AtomicU8) -> &'static str {
    if root.is_globally_stopped() {
        return "emergency_stop";
    }
    match pause_reason_code.load(Ordering::Acquire) {
        PAUSE_REASON_EMERGENCY_STOP => "emergency_stop",
        PAUSE_REASON_EXIT_RESTART => "interrupted_restart",
        _ => "user_paused",
    }
}

fn check_control_stop(
    root: &DesktopRoot,
    run: &StoredWeaveRun,
    pause: &AtomicBool,
    cancel: &AtomicBool,
    pause_reason_code: &AtomicU8,
) -> Option<ControlStop> {
    if root.is_globally_stopped() {
        return Some(ControlStop::Paused("emergency_stop"));
    }
    if cancel.load(Ordering::Acquire) {
        return Some(ControlStop::Cancelled("user_cancelled"));
    }
    if pause.load(Ordering::Acquire) {
        return Some(ControlStop::Paused(resolve_pause_reason(
            root,
            pause_reason_code,
        )));
    }
    if run.max_token_budget > 0 && run.tokens_in.saturating_add(run.tokens_out) >= run.max_token_budget {
        return Some(ControlStop::Paused("token_budget_reached"));
    }
    None
}

fn sleep_with_cancel(
    total: Duration,
    root: &DesktopRoot,
    pause: &AtomicBool,
    cancel: &AtomicBool,
    abort_in_flight: &AtomicBool,
) -> bool {
    let deadline = std::time::Instant::now() + total;
    while std::time::Instant::now() < deadline {
        if root.is_globally_stopped()
            || pause.load(Ordering::Acquire)
            || cancel.load(Ordering::Acquire)
            || abort_in_flight.load(Ordering::Acquire)
        {
            return false;
        }
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        std::thread::sleep(rem.min(Duration::from_millis(100)));
    }
    true
}

const MAX_BACKEND_SWITCHES_PER_CALL: usize = 6;

fn is_real_stop(root: &DesktopRoot, pause: &AtomicBool, cancel: &AtomicBool) -> bool {
    root.is_globally_stopped()
        || cancel.load(Ordering::Acquire)
        || pause.load(Ordering::Acquire)
}

/// Safely clears `abort_in_flight` after a backend switch handoff only if no real Pause,
/// Cancel, or Emergency Stop raced concurrently. Returns `false` if a real stop occurred.
fn clear_abort_for_backend_switch(
    root: &DesktopRoot,
    pause: &AtomicBool,
    cancel: &AtomicBool,
    abort_in_flight: &AtomicBool,
) -> bool {
    if is_real_stop(root, pause, cancel) {
        return false;
    }
    abort_in_flight.store(false, Ordering::Release);
    if is_real_stop(root, pause, cancel) {
        abort_in_flight.store(true, Ordering::Release);
        return false;
    }
    true
}

/// Waits briefly for an active `select_agent` lock or immediate frontend follow-up
/// `set_agent_settings(true)` IPC tick to settle after a backend switch, exiting immediately
/// once the new backend becomes ready or a real stop arrives.
fn wait_for_backend_switch_settle(
    root: &DesktopRoot,
    engine_override: Option<&str>,
    pause: &AtomicBool,
    cancel: &AtomicBool,
) -> bool {
    let switch_deadline = std::time::Instant::now() + Duration::from_secs(3);
    while root.is_agent_switch_in_progress() && std::time::Instant::now() < switch_deadline {
        if is_real_stop(root, pause, cancel) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if is_real_stop(root, pause, cancel) {
        return false;
    }
    // Frontend switcher flows send `select_agent` followed ~10-50ms later by `set_agent_settings(true)`
    // (which also restores remembered background consent). Give a brief bounded grace window so we
    // don't race ahead and fail with AuthOrQuota milliseconds before the permission call lands.
    let probe = estimator::detect_active_weave_backend(root, engine_override);
    if !probe.llm_ready {
        let auth_deadline = std::time::Instant::now() + Duration::from_millis(800);
        while std::time::Instant::now() < auth_deadline {
            if is_real_stop(root, pause, cancel) {
                return false;
            }
            if estimator::detect_active_weave_backend(root, engine_override).llm_ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    !is_real_stop(root, pause, cancel)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn invoke_metered_with_retry(
    root: &DesktopRoot,
    prompt: &str,
    engine_override: Option<&str>,
    timeout: Duration,
    cancel: &AtomicBool,
    pause: &AtomicBool,
    abort_in_flight: &AtomicBool,
    backend_switched: &AtomicBool,
    mut on_backend_refresh: impl FnMut(),
) -> Result<MeteredCompletion, ReadonlyLlmError> {
    let backoff_secs = [2u64, 6u64];
    let mut attempt = 0usize;
    let mut switch_handoffs = 0usize;
    loop {
        if is_real_stop(root, pause, cancel) {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Cancelled,
                "深度梳理已暂停或取消",
            ));
        }
        if backend_switched.swap(false, Ordering::AcqRel) {
            if !wait_for_backend_switch_settle(root, engine_override, pause, cancel)
                || !clear_abort_for_backend_switch(root, pause, cancel, abort_in_flight)
            {
                return Err(ReadonlyLlmError::new(
                    ReadonlyLlmErrorKind::Cancelled,
                    "深度梳理已暂停或取消",
                ));
            }
            on_backend_refresh();
        } else if abort_in_flight.load(Ordering::Acquire) {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Cancelled,
                "深度梳理已暂停或取消",
            ));
        }

        // Pass the live shared `abort_in_flight` atomic directly so Pause/Cancel/Emergency Stop/Exit
        // OR mid-weave agent switch immediately interrupts any blocking in-flight request!
        let res = invoke_once(root, prompt, engine_override, timeout, abort_in_flight);
        match res {
            Ok(comp) => {
                let _ = root.kb_store_ref().record_turn_telemetry(&TurnTelemetryRecord {
                    harness: format!("kb_weave:{}", comp.provider_id),
                    model: comp.model_id.clone(),
                    reasoning: "weave".into(),
                    input_tokens: comp.input_tokens,
                    output_tokens: comp.output_tokens,
                    latency_ms: comp.latency_ms,
                    succeeded: true,
                    warm_reused: false,
                    occurred_ms: None,
                });
                return Ok(comp);
            }
            Err(err) => {
                if is_real_stop(root, pause, cancel) {
                    return Err(ReadonlyLlmError::new(
                        ReadonlyLlmErrorKind::Cancelled,
                        "深度梳理已暂停或取消",
                    ));
                }
                // Seamless mid-weave handoff: if the user switched external/builtin agents while
                // the previous call was in flight, immediately retry the same batch on the new
                // backend without burning normal error retry attempts.
                if backend_switched.swap(false, Ordering::AcqRel)
                    && switch_handoffs < MAX_BACKEND_SWITCHES_PER_CALL
                {
                    switch_handoffs += 1;
                    if !wait_for_backend_switch_settle(root, engine_override, pause, cancel)
                        || !clear_abort_for_backend_switch(root, pause, cancel, abort_in_flight)
                    {
                        return Err(ReadonlyLlmError::new(
                            ReadonlyLlmErrorKind::Cancelled,
                            "深度梳理已暂停或取消",
                        ));
                    }
                    on_backend_refresh();
                    continue;
                }
                if attempt < backoff_secs.len()
                    && (err.is_retryable()
                        || (attempt == 0 && err.kind == ReadonlyLlmErrorKind::InvalidOutput))
                {
                    let slept = sleep_with_cancel(
                        Duration::from_secs(backoff_secs[attempt]),
                        root,
                        pause,
                        cancel,
                        abort_in_flight,
                    );
                    if !slept {
                        if !is_real_stop(root, pause, cancel)
                            && backend_switched.swap(false, Ordering::AcqRel)
                            && switch_handoffs < MAX_BACKEND_SWITCHES_PER_CALL
                        {
                            switch_handoffs += 1;
                            if !wait_for_backend_switch_settle(root, engine_override, pause, cancel)
                                || !clear_abort_for_backend_switch(
                                    root,
                                    pause,
                                    cancel,
                                    abort_in_flight,
                                )
                            {
                                return Err(ReadonlyLlmError::new(
                                    ReadonlyLlmErrorKind::Cancelled,
                                    "深度梳理已暂停或取消",
                                ));
                            }
                            on_backend_refresh();
                            continue;
                        }
                        return Err(ReadonlyLlmError::new(
                            ReadonlyLlmErrorKind::Cancelled,
                            "深度梳理已暂停或取消",
                        ));
                    }
                    attempt += 1;
                    continue;
                }
                on_backend_refresh();
                return Err(err);
            }
        }
    }
}

fn invoke_once(
    root: &DesktopRoot,
    prompt: &str,
    engine_override: Option<&str>,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<MeteredCompletion, ReadonlyLlmError> {
    #[cfg(test)]
    if let Some(hook) = root
        .kb_weave_ref()
        .test_llm_hook
        .lock()
        .ok()
        .and_then(|g| g.clone())
    {
        return hook(prompt, cancel);
    }

    let norm_override = engine_override
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let explicit_external = norm_override == "external";
    let explicit_builtin = norm_override == "builtin";
    let prefer_external =
        explicit_external || (!explicit_builtin && root.weave_prefers_external_agent());

    let builtin_state = root
        .llm_ref()
        .snapshot()
        .ok()
        .and_then(|(settings, runtime_ready, _)| {
            let choice = settings.choice?;
            let local = estimator::is_local_choice(&choice);
            let consented =
                local || crate::desktop_pi::memory_access(root.profile(), root.llm_ref());
            Some((runtime_ready, consented))
        });
    let external_state = root.weave_external_backend_transport();

    let call_builtin = || -> Result<MeteredCompletion, ReadonlyLlmError> {
        root.llm_ref()
            .complete_text_readonly_metered(prompt, timeout, cancel)
    };
    let call_external =
        |harness_id: &'static str,
         transport: Arc<crate::codex_dispatch::CodexTransport>|
         -> Result<MeteredCompletion, ReadonlyLlmError> {
            let res = transport.invoke_readonly_json_metered(prompt, timeout, cancel);
            match &res {
                Ok(_) => root.report_external_weave_auth_result(harness_id, true, None, None),
                Err(err) if err.kind == ReadonlyLlmErrorKind::AuthOrQuota => {
                    root.report_external_weave_auth_result(
                        harness_id,
                        false,
                        err.raw_code.as_deref(),
                        err.raw_detail.as_deref(),
                    );
                }
                Err(_) => {}
            }
            res
        };

    if prefer_external {
        if let Some((harness_id, transport, true)) = external_state {
            return call_external(harness_id, transport);
        }
        if !explicit_external && matches!(builtin_state, Some((true, true))) {
            return call_builtin();
        }
        if external_state.is_some() {
            let msg = match root.weave_external_backend_auth_detail() {
                Some((label, false, _)) => format!(
                    "当前外部代理「{label}」尚未开启对话与记忆访问权限，已安全保存进度；请前往「设置 → 模型与对话 → 外部代理」开启对话与长期记忆授权后点击「继续梳理」。"
                ),
                Some((label, true, false)) => format!(
                    "当前外部代理「{label}」尚未开启「允许读取相关长期记忆」授权，已安全保存进度；请前往「设置 → 模型与对话 → 外部代理」开启记忆授权后点击「继续梳理」。"
                ),
                _ => "外部代理尚未开启「允许读取相关长期记忆」授权，已安全保存进度；请前往「设置 → 模型与对话 → 外部代理」开启记忆授权后点击「继续梳理」。".into(),
            };
            return Err(ReadonlyLlmError::new(ReadonlyLlmErrorKind::AuthOrQuota, msg));
        }
        if !explicit_external && let Some((runtime_ready, consented)) = builtin_state {
            if !runtime_ready {
                return Err(ReadonlyLlmError::new(
                    ReadonlyLlmErrorKind::Unavailable,
                    "内置模型运行时尚未就绪，已安全保存进度；请前往「设置 → 模型与对话 → 内置模型」核对组件后重试。",
                ));
            }
            if !consented {
                return Err(ReadonlyLlmError::new(
                    ReadonlyLlmErrorKind::AuthOrQuota,
                    "内置模型尚未开启记忆读取授权，已安全保存进度；请前往「设置 → 模型与对话 → 内置模型」开启授权后点击「继续梳理」。",
                ));
            }
        }
    } else {
        if matches!(builtin_state, Some((true, true))) {
            return call_builtin();
        }
        if !explicit_builtin && let Some((harness_id, transport, true)) = external_state {
            return call_external(harness_id, transport);
        }
        if let Some((runtime_ready, consented)) = builtin_state {
            if !runtime_ready {
                return Err(ReadonlyLlmError::new(
                    ReadonlyLlmErrorKind::Unavailable,
                    "内置模型运行时尚未就绪，已安全保存进度；请前往「设置 → 模型与对话 → 内置模型」核对组件后重试。",
                ));
            }
            if !consented {
                return Err(ReadonlyLlmError::new(
                    ReadonlyLlmErrorKind::AuthOrQuota,
                    "内置模型尚未开启记忆读取授权，已安全保存进度；请前往「设置 → 模型与对话 → 内置模型」开启授权后点击「继续梳理」。",
                ));
            }
        }
        if !explicit_builtin && external_state.is_some() {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::AuthOrQuota,
                "外部代理尚未开启「允许读取相关长期记忆」授权，已安全保存进度；请前往「设置 → 模型与对话 → 外部代理」开启记忆授权后点击「继续梳理」。",
            ));
        }
    }

    Err(ReadonlyLlmError::new(
        ReadonlyLlmErrorKind::Unavailable,
        "尚未配置可用的深度梳理模型，已安全保存进度；请前往「设置 → 模型与对话」连接模型后再继续。",
    ))
}

pub(crate) fn retrieve_candidate_nodes(
    root: &DesktopRoot,
    batch: &[EligibleWeaveItem],
    limit: usize,
) -> Vec<CandidateNodeSnippet> {
    let kb = root.kb_store_ref();
    let Ok(nodes) = kb.list_nodes(false) else {
        return Vec::new();
    };
    let archives = kb.list_archives().unwrap_or_default();
    let merges = kb.list_merges().unwrap_or_default();
    let mut query_text = String::new();
    for it in batch {
        query_text.push_str(&it.title);
        query_text.push(' ');
        query_text.extend(it.body.chars().take(240));
        query_text.push('\n');
    }
    let (q_bg, q_asc) = extract_terms(&query_text);
    let mut scored: Vec<(usize, i64, CandidateNodeSnippet)> = Vec::new();
    for n in nodes {
        if n.deleted
            || crate::kb_store::KbStore::resolve_merge_target(&merges, &n.id) != n.id
            || archives
                .get(&("node".into(), n.id.clone()))
                .is_some_and(|a| a.archived)
        {
            continue;
        }
        let hay = format!("{} {} {}", n.title, n.aliases.join(" "), n.summary);
        let (n_bg, n_asc) = extract_terms(&hay);
        let overlap = q_bg.intersection(&n_bg).count() + q_asc.intersection(&n_asc).count();
        let kind_bonus = usize::from(matches!(n.kind.as_str(), "project" | "person" | "decision"));
        if overlap > 0 || scored.len() < limit {
            scored.push((
                overlap * 4 + kind_bonus,
                n.updated_ms,
                CandidateNodeSnippet {
                    id: n.id,
                    kind: n.kind,
                    title: n.title,
                    summary: n.summary,
                },
            ));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    scored.into_iter().take(limit).map(|(_, _, c)| c).collect()
}

pub(crate) fn run_deep_weave_worker(
    weak_root: Weak<DesktopRoot>,
    mut run: StoredWeaveRun,
    pause: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    abort_in_flight: Arc<AtomicBool>,
    backend_switched: Arc<AtomicBool>,
    pause_reason_code: Arc<AtomicU8>,
) {
    struct RunningGuard(Weak<DesktopRoot>);
    impl Drop for RunningGuard {
        fn drop(&mut self) {
            if let Some(r) = self.0.upgrade() {
                r.kb_weave_ref().running.store(false, Ordering::Release);
            }
        }
    }
    let _guard = RunningGuard(weak_root.clone());

    let Some(root) = weak_root.upgrade() else {
        return;
    };
    let kb = root.kb_store_ref();
    let mgr = root.kb_weave_ref();

    let scope_val: Value = serde_json::from_str(&run.scope_json).unwrap_or_default();
    let scope = estimator::normalize_scope(scope_val.get("scope").and_then(Value::as_str));
    let engine_override = scope_val
        .get("engine_override")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut cursor: WeaveCursor =
        serde_json::from_str(&run.cursor_json).unwrap_or_default();

    let save_progress = |run: &mut StoredWeaveRun, cursor: &WeaveCursor, force_emit: bool| {
        run.cursor_json = serde_json::to_string(cursor).unwrap_or_else(|_| "{}".into());
        run.updated_ms = now_ms();
        let _ = kb.upsert_weave_run(run, true);
        let view = stored_run_to_view(run);
        mgr.emit_progress(&view, force_emit);
    };

    let sync_backend_label = |run: &mut StoredWeaveRun, cursor: &WeaveCursor| {
        let probe = estimator::detect_active_weave_backend(&root, engine_override.as_deref());
        if !probe.label.is_empty() && probe.label != run.backend_label {
            run.backend_label = probe.label;
            save_progress(run, cursor, true);
        }
    };

    let finish_with_stop = |run: &mut StoredWeaveRun, cursor: &WeaveCursor, stop: ControlStop| {
        let ts = now_ms();
        match stop {
            ControlStop::Paused(reason) => {
                run.status = "paused".into();
                run.pause_reason = Some(reason.into());
                run.finished_ms = None;
            }
            ControlStop::Cancelled(reason) => {
                run.status = "cancelled".into();
                run.pause_reason = Some(reason.into());
                run.finished_ms = Some(ts);
            }
        }
        save_progress(run, cursor, true);
        root.notify_topics_changed(&["data"]);
    };

    let handle_llm_err = |run: &mut StoredWeaveRun, cursor: &WeaveCursor, err: ReadonlyLlmError| {
        let ts = now_ms();
        if err.kind == ReadonlyLlmErrorKind::Cancelled {
            let stop = if cancel.load(Ordering::Acquire) {
                ControlStop::Cancelled("user_cancelled")
            } else {
                ControlStop::Paused(resolve_pause_reason(&root, &pause_reason_code))
            };
            finish_with_stop(run, cursor, stop);
            return;
        }
        if err.should_auto_pause() {
            run.status = "paused".into();
            run.pause_reason = Some("llm_error_auto_paused".into());
            run.error_message = Some(err.message);
            run.finished_ms = None;
        } else {
            run.status = "failed".into();
            run.error_message = Some(err.message);
            run.finished_ms = Some(ts);
        }
        save_progress(run, cursor, true);
        root.notify_topics_changed(&["data"]);
    };

    // ==================== STAGE 1: MAP DISTILLATION ====================
    let all_items = match estimator::collect_eligible_items(&root, scope) {
        Ok(v) => v,
        Err(e) => {
            run.status = "failed".into();
            run.error_message = Some(e.message);
            run.finished_ms = Some(now_ms());
            save_progress(&mut run, &cursor, true);
            return;
        }
    };
    let cached_hashes = kb
        .list_cached_weave_item_hashes(WEAVE_SCHEMA_VERSION)
        .unwrap_or_default();
    let mut cached_count = 0u32;
    let mut pending_items: Vec<EligibleWeaveItem> = Vec::new();
    for it in all_items {
        if cached_hashes
            .get(&it.item_key)
            .is_some_and(|h| h == &it.content_sha256)
        {
            cached_count += 1;
        } else {
            pending_items.push(it);
        }
    }
    run.total_items = cached_count + pending_items.len() as u32;
    run.completed_items = cached_count;
    if run.stage == "distill" || !pending_items.is_empty() {
        run.stage = "distill".into();
        save_progress(&mut run, &cursor, true);
        let batches = estimator::partition_into_batches(&pending_items);
        for batch in batches {
            if let Some(stop) = check_control_stop(&root, &run, &pause, &cancel, &pause_reason_code) {
                finish_with_stop(&mut run, &cursor, stop);
                return;
            }
            sync_backend_label(&mut run, &cursor);
            let candidates = retrieve_candidate_nodes(&root, &batch, 12);
            let prompt = prompts::build_stage1_distill_prompt(&batch, &candidates);
            let comp = match invoke_metered_with_retry(
                &root,
                &prompt,
                engine_override.as_deref(),
                Duration::from_secs(150),
                &cancel,
                &pause,
                &abort_in_flight,
                &backend_switched,
                || sync_backend_label(&mut run, &cursor),
            ) {
                Ok(c) => c,
                Err(err) => {
                    handle_llm_err(&mut run, &cursor, err);
                    return;
                }
            };
            run.tokens_in = run.tokens_in.saturating_add(comp.input_tokens);
            run.tokens_out = run.tokens_out.saturating_add(comp.output_tokens);
            run.llm_calls = run.llm_calls.saturating_add(1);

            let mut haystack = String::new();
            let mut batch_keys: Vec<String> = Vec::with_capacity(batch.len());
            for it in &batch {
                haystack.push_str(&it.title);
                haystack.push('\n');
                haystack.push_str(&it.body);
                haystack.push('\n');
                batch_keys.push(it.item_key.clone());
            }
            let cand_ids: BTreeSet<String> = candidates.iter().map(|c| c.id.clone()).collect();
            let parsed = prompts::parse_stage1_output(&comp.text, &haystack, &cand_ids);
            let ts = now_ms();
            let (nodes_up, edges_up) = apply_distilled_graph_updates(kb, &parsed, &batch_keys, ts);
            run.nodes_upserted = run.nodes_upserted.saturating_add(nodes_up);
            run.edges_upserted = run.edges_upserted.saturating_add(edges_up);

            let per_item_in = comp.input_tokens / (batch.len().max(1) as u64);
            let per_item_out = comp.output_tokens / (batch.len().max(1) as u64);
            let distilled_str = serde_json::to_string(&parsed).unwrap_or_else(|_| "{}".into());
            let stored_items: Vec<StoredWeaveItem> = batch
                .iter()
                .map(|it| StoredWeaveItem {
                    item_key: it.item_key.clone(),
                    schema_version: WEAVE_SCHEMA_VERSION,
                    content_sha256: it.content_sha256.clone(),
                    run_id: run.run_id.clone(),
                    status: "completed".into(),
                    distilled_json: distilled_str.clone(),
                    tokens_in: per_item_in,
                    tokens_out: per_item_out,
                    updated_ms: ts,
                })
                .collect();
            let _ = kb.upsert_weave_items_batch(&stored_items, true);
            run.completed_items = run.completed_items.saturating_add(batch.len() as u32);
            save_progress(&mut run, &cursor, false);
        }
        run.stage = "link".into();
        save_progress(&mut run, &cursor, true);
    }

    // ==================== STAGE 2: CROSS-DOC SEMANTIC LINKING ====================
    if run.stage == "link" {
        if let Some(stop) = check_control_stop(&root, &run, &pause, &cancel, &pause_reason_code) {
            finish_with_stop(&mut run, &cursor, stop);
            return;
        }
        let active_nodes = kb.list_nodes(false).unwrap_or_default();
        let archives = kb.list_archives().unwrap_or_default();
        let merges = kb.list_merges().unwrap_or_default();
        let node_map: BTreeMap<String, StoredKbNode> = active_nodes
            .into_iter()
            .filter(|n| {
                !n.deleted
                    && crate::kb_store::KbStore::resolve_merge_target(&merges, &n.id) == n.id
                    && !archives
                        .get(&("node".into(), n.id.clone()))
                        .is_some_and(|a| a.archived)
            })
            .map(|n| (n.id.clone(), n))
            .collect();

        let bitemporal_edges = kb.list_bitemporal_edges(false).unwrap_or_default();
        let valid_edge_ids: BTreeSet<String> = bitemporal_edges
            .iter()
            .map(|e| e.edge.id.clone())
            .collect();
        let weave_inputs: Vec<WeaveNodeInput> = node_map
            .values()
            .map(|n| WeaveNodeInput {
                id: n.id.clone(),
                kind: n.kind.clone(),
                label: n.title.clone(),
                summary: n.summary.clone(),
                folder_group: n.project_id.clone(),
                modality: Some(n.origin.clone()),
                workstream_id: None,
                updated_ms: n.updated_ms,
                archived: false,
                is_historical: crate::kb_context::node_is_historical(&n.tags, n.updated_ms, now_ms()),
                tags: n.tags.clone(),
                aliases: n.aliases.clone(),
                embedding: None,
            })
            .collect();
        let hub_edges: Vec<HubEdgeInput> = bitemporal_edges
            .iter()
            .map(|e| HubEdgeInput {
                from: e.edge.from_id.clone(),
                to: e.edge.to_id.clone(),
                relation: e.edge.relation.clone(),
                updated_ms: e.edge.updated_ms,
                evidence_count: e.edge.evidence_ids.len() as u32,
                valid_from_ms: e.valid_from_ms,
                valid_until_ms: e.valid_until_ms,
                confidence: e.confidence,
                superseded_by_edge_id: e.superseded_by_edge_id.clone(),
            })
            .collect();
        let pack_cfg = CandidatePackConfig {
            max_packs: 8,
            max_nodes_per_pack: 12,
            ref_now_ms: now_ms(),
            ..Default::default()
        };
        let topo = build_cross_doc_candidate_packs(&weave_inputs, &hub_edges, &pack_cfg);
        for pack in &topo.packs {
            if cursor.stage2_completed_packs.contains(&pack.pack_id) {
                continue;
            }
            if let Some(stop) = check_control_stop(&root, &run, &pause, &cancel, &pause_reason_code) {
                finish_with_stop(&mut run, &cursor, stop);
                return;
            }
            let pack_node_set: BTreeSet<String> = pack.node_ids.iter().cloned().collect();
            let related_edge_ids: Vec<String> = bitemporal_edges
                .iter()
                .filter(|e| {
                    pack_node_set.contains(&e.edge.from_id) || pack_node_set.contains(&e.edge.to_id)
                })
                .take(16)
                .map(|e| e.edge.id.clone())
                .collect();
            sync_backend_label(&mut run, &cursor);
            let prompt = prompts::build_stage2_link_prompt(pack, &node_map, &related_edge_ids);
            let comp = match invoke_metered_with_retry(
                &root,
                &prompt,
                engine_override.as_deref(),
                Duration::from_secs(150),
                &cancel,
                &pause,
                &abort_in_flight,
                &backend_switched,
                || sync_backend_label(&mut run, &cursor),
            ) {
                Ok(c) => c,
                Err(err) => {
                    handle_llm_err(&mut run, &cursor, err);
                    return;
                }
            };
            run.tokens_in = run.tokens_in.saturating_add(comp.input_tokens);
            run.tokens_out = run.tokens_out.saturating_add(comp.output_tokens);
            run.llm_calls = run.llm_calls.saturating_add(1);

            let mut pack_haystack = String::new();
            for nid in &pack.node_ids {
                if let Some(n) = node_map.get(nid) {
                    pack_haystack.push_str(&n.title);
                    pack_haystack.push('\n');
                    pack_haystack.push_str(&n.summary);
                    pack_haystack.push('\n');
                }
            }
            let parsed =
                prompts::parse_stage2_output(&comp.text, &pack_haystack, &pack_node_set, &valid_edge_ids);
            let ts = now_ms();
            let mut new_edges: Vec<StoredBiTemporalEdge> = Vec::new();
            let mut supersessions: Vec<(String, String)> = Vec::new();
            for rel in parsed.relations {
                let edge_id = format!(
                    "kb-edge:weave-link:{}",
                    &sha256_hex(&format!("{}->{}:{}", rel.from_ref, rel.to_ref, rel.relation))[..16]
                );
                if let Some(old_eid) = rel.supersedes_edge_id.clone() {
                    supersessions.push((old_eid, edge_id.clone()));
                }
                new_edges.push(StoredBiTemporalEdge {
                    edge: StoredKbEdge {
                        id: edge_id,
                        from_id: rel.from_ref,
                        to_id: rel.to_ref,
                        relation: rel.relation,
                        relation_label: rel.relation_label,
                        note: rel.note,
                        origin: "llm_woven".into(),
                        evidence_ids: vec![],
                        created_ms: ts,
                        updated_ms: ts,
                        deleted: false,
                    },
                    valid_from_ms: rel.valid_from_ms,
                    valid_until_ms: rel.valid_until_ms,
                    confidence: Some(rel.confidence),
                    superseded_by_edge_id: None,
                });
            }
            let added = kb.upsert_bitemporal_edges_batch(&new_edges, true).unwrap_or(0);
            for (old_eid, new_eid) in supersessions {
                let _ = kb.mark_edge_superseded(&old_eid, &new_eid, Some(ts), true);
            }
            run.edges_upserted = run.edges_upserted.saturating_add(added);
            cursor.stage2_completed_packs.push(pack.pack_id.clone());
            save_progress(&mut run, &cursor, false);
        }
        run.stage = "workstream".into();
        save_progress(&mut run, &cursor, true);
    }

    // ==================== STAGE 3: WORKSTREAM RECONSTRUCTION ====================
    let active_nodes = kb.list_nodes(false).unwrap_or_default();
    let archives = kb.list_archives().unwrap_or_default();
    let merges = kb.list_merges().unwrap_or_default();
    let filtered_nodes: Vec<StoredKbNode> = active_nodes
        .into_iter()
        .filter(|n| {
            !n.deleted
                && crate::kb_store::KbStore::resolve_merge_target(&merges, &n.id) == n.id
                && !archives
                    .get(&("node".into(), n.id.clone()))
                    .is_some_and(|a| a.archived)
        })
        .collect();
    let valid_node_ids: BTreeSet<String> = filtered_nodes.iter().map(|n| n.id.clone()).collect();
    let timeline_entries = kb.list_timeline_entries(false).unwrap_or_default();
    let valid_timeline_ids: BTreeSet<String> = timeline_entries
        .iter()
        .filter(|e| {
            !e.deleted
                && !archives
                    .get(&("timeline".into(), e.id.to_string()))
                    .is_some_and(|a| a.archived)
        })
        .map(|e| e.id.to_string())
        .collect();
    let mut valid_source_keys: BTreeSet<String> = BTreeSet::new();
    for e in &timeline_entries {
        if valid_timeline_ids.contains(&e.id.to_string()) {
            for sr in e.all_source_refs() {
                valid_source_keys.insert(sr.idempotency_key());
            }
        }
    }
    for n in &filtered_nodes {
        for ev in &n.evidence_ids {
            if let Some(skey) = ev.trim().strip_prefix("source:")
                && !skey.is_empty()
            {
                valid_source_keys.insert(skey.to_owned());
            }
        }
    }
    let semantic_edges: Vec<(String, String, String, String)> = kb
        .list_bitemporal_edges(false)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.superseded_by_edge_id.is_none())
        .map(|e| {
            (
                e.edge.from_id,
                e.edge.relation,
                e.edge.to_id,
                e.edge.note.unwrap_or_default(),
            )
        })
        .collect();

    if run.stage == "workstream" && !cursor.stage3_done {
        if let Some(stop) = check_control_stop(&root, &run, &pause, &cancel, &pause_reason_code) {
            finish_with_stop(&mut run, &cursor, stop);
            return;
        }
        if !filtered_nodes.is_empty() {
            sync_backend_label(&mut run, &cursor);
            let existing_ws = kb.list_workstreams(false, 24).unwrap_or_default();
            let prompt = prompts::build_stage3_workstream_prompt(
                &filtered_nodes,
                &semantic_edges,
                &existing_ws,
            );
            let comp = match invoke_metered_with_retry(
                &root,
                &prompt,
                engine_override.as_deref(),
                Duration::from_secs(150),
                &cancel,
                &pause,
                &abort_in_flight,
                &backend_switched,
                || sync_backend_label(&mut run, &cursor),
            ) {
                Ok(c) => c,
                Err(err) => {
                    handle_llm_err(&mut run, &cursor, err);
                    return;
                }
            };
            run.tokens_in = run.tokens_in.saturating_add(comp.input_tokens);
            run.tokens_out = run.tokens_out.saturating_add(comp.output_tokens);
            run.llm_calls = run.llm_calls.saturating_add(1);

            let parsed_ws = prompts::parse_stage3_output(
                &comp.text,
                &valid_node_ids,
                &valid_timeline_ids,
                &valid_source_keys,
            );
            let ts = now_ms();
            let stored_ws: Vec<StoredWorkstream> = parsed_ws
                .into_iter()
                .map(|w| StoredWorkstream {
                    id: w.id,
                    title: w.title,
                    workstream_kind: w.workstream_kind,
                    cadence: w.cadence,
                    health_status: w.health_status,
                    summary_md: w.summary_md,
                    current_state: w.current_state,
                    milestones_json: serde_json::to_string(&w.milestones)
                        .unwrap_or_else(|_| "[]".into()),
                    member_node_ids: w.member_node_ids,
                    key_people_ids: w.key_people_ids,
                    evidence_refs: w.evidence_refs,
                    valid_from_ms: w.valid_from_ms,
                    valid_until_ms: w.valid_until_ms,
                    last_activity_ms: ts,
                    origin: "llm_woven".into(),
                    user_pinned: false,
                    archived: false,
                    run_id: Some(run.run_id.clone()),
                    created_ms: ts,
                    updated_ms: ts,
                })
                .collect();
            let up = kb.upsert_workstreams_batch(&stored_ws, true).unwrap_or(0);
            run.workstreams_upserted = run.workstreams_upserted.saturating_add(up);
        }
        cursor.stage3_done = true;
        run.stage = "insight".into();
        save_progress(&mut run, &cursor, true);
    }

    // ==================== STAGE 4: STRATEGIC INSIGHT SYNTHESIS ====================
    if run.stage == "insight" && !cursor.stage4_done {
        if let Some(stop) = check_control_stop(&root, &run, &pause, &cancel, &pause_reason_code) {
            finish_with_stop(&mut run, &cursor, stop);
            return;
        }
        let workstreams = kb.list_workstreams(false, 24).unwrap_or_default();
        let valid_ws_ids: BTreeSet<String> = workstreams.iter().map(|w| w.id.clone()).collect();
        let open_todos: Vec<(String, String, String)> = timeline_entries
            .iter()
            .filter(|e| {
                !e.deleted
                    && valid_timeline_ids.contains(&e.id.to_string())
                    && (e.entry_type == "todo"
                        || e.todo_status.as_deref() == Some("open"))
                    && !matches!(e.todo_status.as_deref(), Some("done" | "cancelled"))
            })
            .take(24)
            .map(|e| (e.id.to_string(), e.occurred_date.clone(), e.title.clone()))
            .collect();
        if !workstreams.is_empty() || !filtered_nodes.is_empty() {
            sync_backend_label(&mut run, &cursor);
            let existing_insights = kb.list_weave_insights(None, None, None, 100).unwrap_or_default();
            let prompt = prompts::build_stage4_insight_prompt(
                &workstreams,
                &semantic_edges,
                &open_todos,
                &existing_insights,
            );
            let comp = match invoke_metered_with_retry(
                &root,
                &prompt,
                engine_override.as_deref(),
                Duration::from_secs(150),
                &cancel,
                &pause,
                &abort_in_flight,
                &backend_switched,
                || sync_backend_label(&mut run, &cursor),
            ) {
                Ok(c) => c,
                Err(err) => {
                    handle_llm_err(&mut run, &cursor, err);
                    return;
                }
            };
            run.tokens_in = run.tokens_in.saturating_add(comp.input_tokens);
            run.tokens_out = run.tokens_out.saturating_add(comp.output_tokens);
            run.llm_calls = run.llm_calls.saturating_add(1);

            let parsed_ins = prompts::parse_stage4_output(
                &comp.text,
                &valid_ws_ids,
                &valid_node_ids,
                &valid_timeline_ids,
                &valid_source_keys,
            );
            let ts = now_ms();
            let stored_ins: Vec<StoredWeaveInsight> = parsed_ins
                .into_iter()
                .map(|ins| StoredWeaveInsight {
                    id: format!("ins-{}", RunId::new()),
                    fingerprint: ins.fingerprint,
                    kind: ins.kind,
                    severity: ins.severity,
                    confidence: ins.confidence,
                    title: ins.title,
                    summary: ins.summary,
                    action_suggestion: ins.action_suggestion,
                    workstream_ids: ins.workstream_ids,
                    related_node_ids: ins.related_node_ids,
                    evidence_refs: ins.evidence_refs,
                    status: "active".into(),
                    resolution_note: None,
                    valid_from_ms: Some(ts),
                    valid_until_ms: None,
                    run_id: Some(run.run_id.clone()),
                    created_ms: ts,
                    updated_ms: ts,
                    resolved_ms: None,
                })
                .collect();
            let created = kb.upsert_weave_insights_batch(&stored_ins, true).unwrap_or(0);
            run.insights_created = run.insights_created.saturating_add(created);
        }
        cursor.stage4_done = true;
    }

    let ts = now_ms();
    run.status = "completed".into();
    run.stage = "done".into();
    run.pause_reason = None;
    run.error_message = None;
    run.finished_ms = Some(ts);
    save_progress(&mut run, &cursor, true);
    root.notify_topics_changed(&["data"]);
}
