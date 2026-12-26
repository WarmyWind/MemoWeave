//! Stage 0 Preflight & Exact Upfront Token / Duration Estimator (0 API calls, < 50ms).

use super::{HIGH_COST_WARNING_THRESHOLD, WEAVE_SCHEMA_VERSION, sha256_hex};
use crate::{
    desktop_llm::estimate_bilingual_tokens,
    desktop_root::DesktopRoot,
    kb_context::format_work_date,
    kb_store::now_ms,
};
use memoweave_desktop::{KbWeaveCostEstimate, UiError};
use std::collections::BTreeSet;

const DAY_MS: i64 = 86_400_000;
const STAGE1_BATCH_INPUT_TOKEN_CAP: u64 = 3_200;
const STAGE1_BATCH_MAX_ITEMS: usize = 6;
const STAGE1_SYSTEM_PROMPT_TOKENS: u64 = 480;
const STAGE1_CANDIDATE_TOKENS: u64 = 420;
const STAGE1_OUTPUT_TOKENS_PER_BATCH: u64 = 480;
const STAGE2_INPUT_TOKENS_PER_PACK: u64 = 1_450;
const STAGE2_OUTPUT_TOKENS_PER_PACK: u64 = 520;
const STAGE3_INPUT_TOKENS: u64 = 2_600;
const STAGE3_OUTPUT_TOKENS: u64 = 900;
const STAGE4_INPUT_TOKENS: u64 = 2_400;
const STAGE4_OUTPUT_TOKENS: u64 = 1_250;

#[derive(Debug, Clone)]
pub(crate) struct EligibleWeaveItem {
    pub(crate) item_key: String,
    pub(crate) kind: String,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) occurred_ms: i64,
    pub(crate) occurred_date: String,
    pub(crate) content_sha256: String,
    pub(crate) est_tokens: u64,
    #[allow(dead_code)]
    pub(crate) source_label: Option<String>,
    #[allow(dead_code)]
    pub(crate) project_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct WeaveBackendProbe {
    pub(crate) label: String,
    pub(crate) is_local_model: bool,
    pub(crate) llm_ready: bool,
    pub(crate) unavailable_reason: Option<String>,
}

pub(crate) fn normalize_scope(scope: Option<&str>) -> &'static str {
    match scope
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "recent_30d" => "recent_30d",
        "all" | "incremental" => "all",
        _ => "recent_7d",
    }
}

pub(crate) fn is_local_choice(choice: &memoweave_model_gateway::llm_settings::LlmChoice) -> bool {
    let prov = choice.provider.as_str().to_ascii_lowercase();
    if prov.contains("ollama") || prov.contains("lmstudio") || prov == "local" {
        return true;
    }
    let is_loopback_url = |u: &str| {
        let l = u.trim().to_ascii_lowercase();
        l.starts_with("http://127.0.0.1")
            || l.starts_with("http://localhost")
            || l.starts_with("http://[::1]")
            || l.starts_with("https://127.0.0.1")
            || l.starts_with("https://localhost")
            || l.starts_with("https://[::1]")
    };
    is_loopback_url(&choice.endpoint) || choice.base_url.as_deref().is_some_and(is_loopback_url)
}

pub(crate) fn select_weave_backend_probe(
    engine_override: Option<&str>,
    prefers_external: bool,
    builtin_probe: Option<WeaveBackendProbe>,
    external_probe: Option<WeaveBackendProbe>,
) -> WeaveBackendProbe {
    let norm_override = engine_override
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let explicit_external = norm_override == "external";
    let explicit_builtin = norm_override == "builtin";
    let prefer_external = explicit_external || (!explicit_builtin && prefers_external);

    if prefer_external {
        if let Some(ext) = external_probe.as_ref().filter(|p| p.llm_ready) {
            return ext.clone();
        }
        if !explicit_external
            && let Some(bi) = builtin_probe.as_ref().filter(|p| p.llm_ready)
        {
            return bi.clone();
        }
        if let Some(ext) = external_probe {
            return ext;
        }
        if !explicit_external
            && let Some(bi) = builtin_probe
        {
            return bi;
        }
    } else {
        if let Some(bi) = builtin_probe.as_ref().filter(|p| p.llm_ready) {
            return bi.clone();
        }
        if !explicit_builtin
            && let Some(ext) = external_probe.as_ref().filter(|p| p.llm_ready)
        {
            return ext.clone();
        }
        if let Some(bi) = builtin_probe {
            return bi;
        }
        if !explicit_builtin
            && let Some(ext) = external_probe
        {
            return ext;
        }
    }

    WeaveBackendProbe {
        label: "未配置模型".into(),
        is_local_model: false,
        llm_ready: false,
        unavailable_reason: Some(
            "尚未配置可用的大语言模型或已授权外部代理，可先前往「设置 → 模型与对话」连接模型，或使用底部「0 Token 本地去重」。".into(),
        ),
    }
}

pub(crate) fn detect_active_weave_backend(
    root: &DesktopRoot,
    engine_override: Option<&str>,
) -> WeaveBackendProbe {
    #[cfg(test)]
    if let Ok(slot) = root.kb_weave_ref().test_llm_hook.lock()
        && slot.is_some()
    {
        let (label, is_local) = root
            .kb_weave_ref()
            .test_backend_meta
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| ("内置模型 · mock-weave-llm".into(), false));
        return WeaveBackendProbe {
            label,
            is_local_model: is_local,
            llm_ready: true,
            unavailable_reason: None,
        };
    }

    let builtin_probe = root
        .llm_ref()
        .snapshot()
        .ok()
        .and_then(|(settings, runtime_ready, _)| {
            let choice = settings.choice?;
            let local = is_local_choice(&choice);
            let label = if local {
                format!("本机模型 · {}", choice.model)
            } else {
                format!("内置模型 · {}", choice.model)
            };
            if !runtime_ready {
                return Some(WeaveBackendProbe {
                    label,
                    is_local_model: local,
                    llm_ready: false,
                    unavailable_reason: Some(
                        "内置模型运行时尚未就绪，请先前往「设置 → 模型与对话 → 内置模型」核对本地组件。".into(),
                    ),
                });
            }
            if !local && !crate::desktop_pi::memory_access(root.profile(), root.llm_ref()) {
                return Some(WeaveBackendProbe {
                    label,
                    is_local_model: false,
                    llm_ready: false,
                    unavailable_reason: Some(
                        "尚未开启内置模型记忆读取授权，请在「设置 → 模型与对话 → 内置模型」开启后再运行深度梳理。".into(),
                    ),
                });
            }
            Some(WeaveBackendProbe {
                label,
                is_local_model: local,
                llm_ready: true,
                unavailable_reason: None,
            })
        });

    let external_probe = root.weave_external_backend_status().map(|(display_label, allowed)| {
        if !allowed {
            WeaveBackendProbe {
                label: display_label.clone(),
                is_local_model: false,
                llm_ready: false,
                unavailable_reason: Some(format!(
                    "当前已连接「{display_label}」，但尚未开启「允许外部代理读取相关长期记忆」授权；请前往「设置 → 模型与对话 → 外部代理」开启记忆授权，或切换已授权的内置模型。"
                )),
            }
        } else {
            WeaveBackendProbe {
                label: display_label,
                is_local_model: false,
                llm_ready: true,
                unavailable_reason: None,
            }
        }
    });

    select_weave_backend_probe(
        engine_override,
        root.weave_prefers_external_agent(),
        builtin_probe,
        external_probe,
    )
}

/// Collects active, non-archived items eligible for knowledge weaving within `scope`.
/// Respects ADR-003 real document/event dates (`occurred_ms` / `updated_ms`).
pub(crate) fn collect_eligible_items(
    root: &DesktopRoot,
    scope: &str,
) -> Result<Vec<EligibleWeaveItem>, UiError> {
    let kb = root.kb_store_ref();
    let archives = kb.list_archives()?;
    let overrides = kb.list_overrides()?;
    let merges = kb.list_merges()?;
    let now = now_ms();
    let cutoff_ms: Option<i64> = match scope {
        "recent_7d" => Some(now - 7 * DAY_MS),
        "recent_30d" => Some(now - 30 * DAY_MS),
        _ => None,
    };

    let mut items: Vec<EligibleWeaveItem> = Vec::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();

    for entry in kb.list_timeline_entries(false)? {
        if entry.deleted || entry.entry_type == "tombstone" {
            continue;
        }
        let id_str = entry.id.to_string();
        if archives
            .get(&("timeline".into(), id_str.clone()))
            .is_some_and(|a| a.archived)
        {
            continue;
        }
        let eff_ms = if entry.occurred_ms > 0 {
            entry.occurred_ms
        } else {
            entry.updated_ms
        };
        if let Some(cut) = cutoff_ms
            && eff_ms < cut
        {
            continue;
        }
        let title = entry.title.trim().to_owned();
        let body: String = entry.body.trim().chars().take(4_000).collect();
        if title.is_empty() && body.is_empty() {
            continue;
        }
        let item_key = format!("timeline:{id_str}");
        if !seen_keys.insert(item_key.clone()) {
            continue;
        }
        let hash = sha256_hex(&format!("{title}\n{body}"));
        let est_tokens = estimate_bilingual_tokens(&format!("{title}\n{body}"));
        items.push(EligibleWeaveItem {
            item_key,
            kind: entry.entry_type.clone(),
            title,
            body,
            occurred_ms: eff_ms,
            occurred_date: if entry.occurred_date.trim().is_empty() {
                format_work_date(eff_ms).unwrap_or_default()
            } else {
                entry.occurred_date.clone()
            },
            content_sha256: hash,
            est_tokens,
            source_label: entry.source_label.clone(),
            project_id: entry.project_id.clone(),
        });
    }

    for node in kb.list_nodes(false)? {
        if node.deleted {
            continue;
        }
        if crate::kb_store::KbStore::resolve_merge_target(&merges, &node.id) != node.id {
            continue;
        }
        if archives
            .get(&("node".into(), node.id.clone()))
            .is_some_and(|a| a.archived)
        {
            continue;
        }
        let ov = overrides.get(&node.id);
        if ov.is_some_and(|o| o.deleted) {
            continue;
        }
        let eff_ms = ov.map(|o| o.updated_ms).unwrap_or(node.updated_ms).max(node.updated_ms);
        if let Some(cut) = cutoff_ms
            && eff_ms < cut
        {
            continue;
        }
        let title = ov
            .and_then(|o| o.title.as_deref())
            .unwrap_or(&node.title)
            .trim()
            .to_owned();
        let summary: String = ov
            .and_then(|o| o.summary.as_deref())
            .unwrap_or(&node.summary)
            .trim()
            .chars()
            .take(3_000)
            .collect();
        if title.is_empty() || summary.chars().count() < 12 {
            continue;
        }
        let item_key = format!("node:{}", node.id);
        if !seen_keys.insert(item_key.clone()) {
            continue;
        }
        let hash = sha256_hex(&format!("{title}\n{summary}"));
        let est_tokens = estimate_bilingual_tokens(&format!("{title}\n{summary}"));
        items.push(EligibleWeaveItem {
            item_key,
            kind: node.kind.clone(),
            title,
            body: summary,
            occurred_ms: eff_ms,
            occurred_date: format_work_date(eff_ms).unwrap_or_default(),
            content_sha256: hash,
            est_tokens,
            source_label: Some(node.origin.clone()),
            project_id: node.project_id.clone(),
        });
    }

    items.sort_by(|a, b| {
        b.occurred_ms
            .cmp(&a.occurred_ms)
            .then_with(|| a.item_key.cmp(&b.item_key))
    });
    Ok(items)
}

pub(crate) fn partition_into_batches(items: &[EligibleWeaveItem]) -> Vec<Vec<EligibleWeaveItem>> {
    let mut batches: Vec<Vec<EligibleWeaveItem>> = Vec::new();
    let mut cur: Vec<EligibleWeaveItem> = Vec::new();
    let mut cur_tokens = 0u64;
    for item in items {
        let item_tok = item.est_tokens.min(STAGE1_BATCH_INPUT_TOKEN_CAP);
        if !cur.is_empty()
            && (cur.len() >= STAGE1_BATCH_MAX_ITEMS
                || cur_tokens + item_tok > STAGE1_BATCH_INPUT_TOKEN_CAP)
        {
            batches.push(std::mem::take(&mut cur));
            cur_tokens = 0;
        }
        cur_tokens += item_tok;
        cur.push(item.clone());
    }
    if !cur.is_empty() {
        batches.push(cur);
    }
    batches
}

pub(crate) fn estimate_weave_cost(
    root: &DesktopRoot,
    scope: Option<&str>,
) -> Result<KbWeaveCostEstimate, UiError> {
    let norm_scope = normalize_scope(scope);
    let backend = detect_active_weave_backend(root, None);
    let all_items = collect_eligible_items(root, norm_scope)?;
    let cached_hashes = root
        .kb_store_ref()
        .list_cached_weave_item_hashes(WEAVE_SCHEMA_VERSION)?;

    let mut cached_count = 0u32;
    let mut pending_items: Vec<EligibleWeaveItem> = Vec::new();
    for item in all_items {
        if cached_hashes
            .get(&item.item_key)
            .is_some_and(|h| h == &item.content_sha256)
        {
            cached_count += 1;
        } else {
            pending_items.push(item);
        }
    }
    let pending_count = pending_items.len() as u32;
    let total_items = cached_count + pending_count;

    let stage1_batches = partition_into_batches(&pending_items);
    let stage1_calls = stage1_batches.len() as u32;
    let stage1_in: u64 = stage1_batches
        .iter()
        .map(|b| {
            let body_tok: u64 = b.iter().map(|it| it.est_tokens).sum();
            STAGE1_SYSTEM_PROMPT_TOKENS + STAGE1_CANDIDATE_TOKENS + body_tok
        })
        .sum();
    let stage1_out = u64::from(stage1_calls) * STAGE1_OUTPUT_TOKENS_PER_BATCH;

    let stage2_packs: u32 = if total_items == 0 {
        0
    } else {
        ((total_items as usize / 8).clamp(1, 8)) as u32
    };
    let stage2_in = u64::from(stage2_packs) * STAGE2_INPUT_TOKENS_PER_PACK;
    let stage2_out = u64::from(stage2_packs) * STAGE2_OUTPUT_TOKENS_PER_PACK;

    let (stage3_calls, stage3_in, stage3_out, stage4_calls, stage4_in, stage4_out) =
        if total_items > 0 {
            (
                1u32,
                STAGE3_INPUT_TOKENS,
                STAGE3_OUTPUT_TOKENS,
                1u32,
                STAGE4_INPUT_TOKENS,
                STAGE4_OUTPUT_TOKENS,
            )
        } else {
            (0, 0, 0, 0, 0, 0)
        };

    let estimated_input_tokens = stage1_in + stage2_in + stage3_in + stage4_in;
    let estimated_output_tokens = stage1_out + stage2_out + stage3_out + stage4_out;
    let estimated_total_tokens = estimated_input_tokens + estimated_output_tokens;
    let estimated_llm_calls = stage1_calls + stage2_packs + stage3_calls + stage4_calls;
    let secs_per_call: u64 = if backend.is_local_model { 8 } else { 5 };
    let estimated_duration_secs = u64::from(estimated_llm_calls) * secs_per_call;

    let high_cost_warning = !backend.is_local_model
        && estimated_total_tokens >= HIGH_COST_WARNING_THRESHOLD;
    let warning_message = if !backend.llm_ready {
        backend.unavailable_reason.clone()
    } else if total_items == 0 {
        Some("当前所选时间范围内暂无可梳理的活跃文档或时间线记录。".into())
    } else if high_cost_warning {
        Some(format!(
            "本次深度梳理预计消耗约 {} Tokens（约 {} 次模型调用），已自动跳过 {} 条未变更缓存项。支持随时暂停与断点续跑，建议确认额度上限后再启动。",
            estimated_total_tokens, estimated_llm_calls, cached_count
        ))
    } else if backend.is_local_model {
        Some("当前使用本机模型，零云端 API 费用；支持随时暂停与断点续跑。".into())
    } else {
        None
    };

    Ok(KbWeaveCostEstimate {
        scope: norm_scope.into(),
        total_items,
        cached_items: cached_count,
        pending_items: pending_count,
        estimated_input_tokens,
        estimated_output_tokens,
        estimated_total_tokens,
        estimated_llm_calls,
        estimated_duration_secs,
        backend_label: backend.label,
        is_local_model: backend.is_local_model,
        llm_ready: backend.llm_ready,
        high_cost_warning,
        warning_message,
    })
}
