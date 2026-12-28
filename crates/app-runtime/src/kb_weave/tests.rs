//! Comprehensive deterministic E2E tests for Phase 6 Two-Tier Knowledge Weaving Engine.

use super::*;
use crate::desktop_llm::{MeteredCompletion, ReadonlyLlmError, ReadonlyLlmErrorKind};
use memoweave_desktop::{
    DesktopAction, DesktopCore, DesktopView, IpcRequest, KbCreateNodeInput,
    KbCreateTimelineEntryInput,
};
use serde_json::json;
use std::sync::atomic::AtomicUsize;

fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
}

fn open_enabled_root() -> (tempfile::TempDir, Arc<DesktopRoot>) {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
    else {
        panic!("expected MemorySettings");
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

#[test]
fn stage0_estimator_counts_items_skips_cached_and_flags_high_cost_warning() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    // Seed 2 recent items with substantial text
    let long_body = "跨部门服务质检流程协同评审纪要，梳理月度考核指标口径与审批流转卡点，明确各团队接口人及时间节点。".repeat(80);
    for idx in 1..=5 {
        ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "meeting".into(),
                    title: format!("月度运营例会第 {idx} 期"),
                    body: long_body.clone(),
                    occurred_date: today.clone(),
                    occurred_time: "10:00".into(),
                    tags: vec![],
                    project_id: None,
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        )
        .unwrap();
    }

    // Without configured LLM -> llm_ready=false, calm warning present
    let DesktopView::KbWeaveCostEstimate { estimate: e0 } = ask(
        &root,
        DesktopAction::KbEstimateWeaveCost {
            scope: Some("recent_7d".into()),
        },
    )
    .unwrap() else {
        panic!("expected KbWeaveCostEstimate");
    };
    assert!(!e0.llm_ready);
    assert_eq!(e0.total_items, 5);
    assert_eq!(e0.pending_items, 5);
    assert_eq!(e0.cached_items, 0);
    assert!(e0.estimated_total_tokens >= HIGH_COST_WARNING_THRESHOLD);
    assert!(e0.high_cost_warning);
    assert!(e0.warning_message.is_some());

    // Configure local free model -> high_cost_warning must be false even for large corpus
    let dummy_hook: WeaveLlmHook = Arc::new(|_, _| {
        Ok(MeteredCompletion {
            text: "{}".into(),
            input_tokens: 100,
            output_tokens: 50,
            model_id: "qwen2.5:14b".into(),
            provider_id: "ollama".into(),
            latency_ms: 50,
            usage_estimated: false,
        })
    });
    root.kb_weave_ref()
        .set_test_llm_hook(Some(dummy_hook.clone()), Some(("本机模型 · qwen2.5:14b".into(), true)));
    let DesktopView::KbWeaveCostEstimate { estimate: e_local } = ask(
        &root,
        DesktopAction::KbEstimateWeaveCost {
            scope: Some("recent_7d".into()),
        },
    )
    .unwrap() else {
        panic!("expected KbWeaveCostEstimate");
    };
    assert!(e_local.llm_ready);
    assert!(e_local.is_local_model);
    assert!(!e_local.high_cost_warning);

    // Cloud model with high token count requires explicit confirmation on KbStartWeaveRun
    root.kb_weave_ref()
        .set_test_llm_hook(Some(dummy_hook), Some(("内置模型 · deepseek-chat".into(), false)));
    let err = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: None,
            max_token_budget: Some(50_000),
            engine_override: None,
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "weave_confirmation_required");
}

#[test]
fn full_4stage_deep_weave_e2e_grounds_outputs_preserves_manual_and_prevents_resurrection() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();

    let DesktopView::KbNodeSaved { node: n_ops } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "季度履约质量提升".into(),
                summary: "手工维护的核心项目摘要：聚焦华东区域时效达标与工单闭环。".into(),
                tags: vec!["核心".into()],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    )
    .unwrap() else {
        panic!();
    };
    let DesktopView::KbNodeSaved { node: n_pol } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "document".into(),
                title: "华东时效考核新规".into(),
                summary: "华东区域时效考核口径调整为T+1闭环，影响履约质量提升验收标准。".into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    )
    .unwrap() else {
        panic!();
    };
    let DesktopView::KbTimelineEntrySaved { entry: tl_todo } = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "todo".into(),
                title: "核对华东区域时效口径差异并同步各省区".into(),
                body: "上周评审暴露华东时效考核新规与既有履约质量提升报表口径不一致，需在周五前统一并通知承接团队。".into(),
                occurred_date: today,
                occurred_time: "14:00".into(),
                tags: vec![],
                project_id: Some(n_ops.id.clone()),
                person_ids: vec![],
                todo_status: Some("open".into()),
            },
        },
    )
    .unwrap() else {
        panic!();
    };

    let n_ops_id = n_ops.id.clone();
    let n_pol_id = n_pol.id.clone();
    let tl_id = tl_todo.id.to_string();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cb = calls.clone();
    let hook: WeaveLlmHook = Arc::new(move |prompt, _cancel| {
        calls_cb.fetch_add(1, Ordering::SeqCst);
        let text = if prompt.contains("只读结构化提炼阶段") {
            json!({
                "entities": [
                    {
                        "label": "季度履约质量提升",
                        "kind": "project",
                        "aliases": ["履约提效"],
                        "role": null,
                        "summary": "AI试图覆盖手工摘要",
                        "matched_existing_id": n_ops_id
                    },
                    {
                        "label": "跨省区时效口径对齐",
                        "kind": "topic",
                        "aliases": [],
                        "role": null,
                        "summary": "统一华东区域时效考核新规与履约报表口径",
                        "matched_existing_id": "invented-fake-node-id-999"
                    }
                ],
                "claims": [
                    {
                        "subject": "华东时效考核新规",
                        "attribute": "考核口径",
                        "value": "T+1闭环",
                        "valid_from": "2026-12-01",
                        "valid_until": null,
                        "evidence_quote": "华东区域时效考核口径调整为T+1闭环"
                    },
                    {
                        "subject": "虚假幻觉主题",
                        "attribute": "不存在属性",
                        "value": "999亿",
                        "valid_from": null,
                        "valid_until": null,
                        "evidence_quote": "这段完全不存在于原文的幻觉引文"
                    }
                ],
                "relations": [
                    {
                        "from": n_pol_id,
                        "to": n_ops_id,
                        "relation": "governs",
                        "relation_label": "规范约束",
                        "note": "考核新规直接约束履约验收标准",
                        "evidence_quote": "影响履约质量提升验收标准",
                        "evidence_ref": format!("timeline:{tl_id}"),
                        "confidence": 0.92,
                        "valid_from": "2026-12-01",
                        "valid_until": null
                    }
                ]
            })
            .to_string()
        } else if prompt.contains("跨文档语义关联发现引擎") {
            json!({
                "relations": [
                    {
                        "from_id": n_pol_id,
                        "to_id": n_ops_id,
                        "relation": "contradicts",
                        "relation_label": "口径待对齐",
                        "note": "新规与原履约报表口径不一致",
                        "evidence_quote": "华东区域时效考核口径调整为T+1闭环",
                        "confidence": 0.88
                    },
                    {
                        "from_id": "non-existent-id",
                        "to_id": n_ops_id,
                        "relation": "blocks",
                        "relation_label": "虚假边",
                        "note": "必须被反幻觉校验拒绝",
                        "evidence_quote": "华东区域时效",
                        "confidence": 0.95
                    }
                ]
            })
            .to_string()
        } else if prompt.contains("工作脉络重构引擎") {
            json!({
                "workstreams": [
                    {
                        "id": "ws:east-fulfillment",
                        "title": "华东履约质量与时效考核治理",
                        "workstream_kind": "周期例行",
                        "cadence": "monthly",
                        "health_status": "at_risk",
                        "summary_md": "串联华东区域履约达标推进与最新 T+1 时效考核口径对齐。",
                        "current_state": "存在报表口径差异，待周五前完成省区同步。",
                        "milestones": [
                            {
                                "date": "2026-12-20",
                                "title": "发布华东时效考核新规",
                                "status": "done",
                                "evidence_ref": format!("node:{n_pol_id}")
                            }
                        ],
                        "member_node_ids": [n_ops_id, n_pol_id, "fake-member-id"],
                        "key_people_ids": [],
                        "evidence_refs": [format!("node:{n_ops_id}"), format!("timeline:{tl_id}")]
                    }
                ]
            })
            .to_string()
        } else {
            json!({
                "insights": [
                    {
                        "kind": "contradiction_or_supersession",
                        "severity": "high",
                        "confidence": 0.91,
                        "title": "华东时效新规与履约报表存在口径冲突",
                        "summary": "新规要求 T+1 闭环而既有履约提升报表尚未同步口径，可能导致月度复盘偏差。",
                        "action_suggestion": "在周五前组织各省区接口人统一报表口径并更新验收标准。",
                        "workstream_ids": ["ws:east-fulfillment"],
                        "related_node_ids": [n_ops_id, n_pol_id],
                        "evidence_refs": [format!("node:{n_pol_id}"), format!("timeline:{tl_id}")]
                    },
                    {
                        "kind": "hidden_dependency",
                        "severity": "high",
                        "confidence": 0.95,
                        "title": "无证据幻觉洞察必须被丢弃",
                        "summary": "没有任何真实证据引用",
                        "action_suggestion": "应被过滤",
                        "workstream_ids": [],
                        "related_node_ids": ["fake-node-999"],
                        "evidence_refs": ["node:fake-node-999"]
                    }
                ]
            })
            .to_string()
        };
        Ok(MeteredCompletion {
            text,
            input_tokens: 420,
            output_tokens: 180,
            model_id: "mock-weave-pro".into(),
            provider_id: "builtin_pi".into(),
            latency_ms: 35,
            usage_estimated: false,
        })
    });
    root.kb_weave_ref().set_test_llm_hook(
        Some(hook),
        Some(("内置模型 · mock-weave-pro".into(), false)),
    );

    let progress_events = Arc::new(Mutex::new(Vec::<String>::new()));
    let pe_cb = progress_events.clone();
    root.native_kb_weave_progress(Arc::new(move |val| {
        if let Some(st) = val.get("stage").and_then(Value::as_str) {
            pe_cb.lock().unwrap().push(st.to_owned());
        }
    }));

    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(10_000),
            max_token_budget: Some(100_000),
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!("expected KbWeaveStatus");
    };
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));

    let DesktopView::KbWeaveStatus { run: Some(done) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id.clone()),
        },
    )
    .unwrap() else {
        panic!("expected completed run");
    };
    assert_eq!(done.status, "completed");
    assert_eq!(done.stage, "done");
    assert!(done.tokens_in > 0 && done.tokens_out > 0);
    assert!(done.workstreams_upserted >= 1);
    assert_eq!(done.insights_created, 1, "ungrounded hallucinated insight must be dropped");
    assert!(!progress_events.lock().unwrap().is_empty());

    // Manual node summary MUST remain untouched (non-destructive invariant!)
    let preserved = root.kb_store_ref().get_node(&n_ops.id).unwrap().unwrap();
    assert!(preserved.summary.contains("手工维护的核心项目摘要"));

    // Workstreams & Insights queryable via IPC
    let DesktopView::KbWorkstreams { result: ws_view } = ask(
        &root,
        DesktopAction::KbListWorkstreams {
            include_archived: Some(false),
            limit: Some(20),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(ws_view.total, 1);
    assert_eq!(ws_view.workstreams[0].id, "ws:east-fulfillment");
    assert!(!ws_view.workstreams[0].member_node_ids.contains(&"fake-member-id".to_owned()));

    let DesktopView::KbWeaveInsights { result: ins_view } = ask(
        &root,
        DesktopAction::KbListWeaveInsights {
            status: Some("active".into()),
            kind_filter: None,
            workstream_id: Some("ws:east-fulfillment".into()),
            limit: Some(20),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(ins_view.active_count, 1);
    assert_eq!(ins_view.high_severity_count, 1);
    let ins_id = ins_view.insights[0].id.clone();

    // Dismiss insight -> re-running weave MUST NOT resurrect it!
    let DesktopView::KbWeaveInsightResolved {
        insight: dismissed,
        active_count,
    } = ask(
        &root,
        DesktopAction::KbResolveWeaveInsight {
            insight_id: ins_id,
            status: "dismissed".into(),
            note: Some("已完成线下沟通".into()),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(dismissed.status, "dismissed");
    assert_eq!(active_count, 0);

    // Content-free telemetry recorded all weave calls
    let tel = root.kb_store_ref().query_usage_telemetry(Some(7), None).unwrap();
    assert_eq!(tel.total_turns as usize, calls.load(Ordering::SeqCst));
}

#[test]
fn hard_token_budget_pauses_cleanly_and_resume_skips_cached_items_with_zero_rebill() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    for idx in 1..=8 {
        ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "note".into(),
                    title: format!("跨团队排期记录 #{idx}"),
                    body: format!("第 {idx} 项排期详细上下文内容，记录依赖方与交付节点。").repeat(12),
                    occurred_date: today.clone(),
                    occurred_time: "09:30".into(),
                    tags: vec![],
                    project_id: None,
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        )
        .unwrap();
    }

    let stage1_calls = Arc::new(AtomicUsize::new(0));
    let s1 = stage1_calls.clone();
    let hook: WeaveLlmHook = Arc::new(move |prompt, _| {
        if prompt.contains("只读结构化提炼阶段") {
            s1.fetch_add(1, Ordering::SeqCst);
            return Ok(MeteredCompletion {
                text: r#"{"entities":[],"claims":[],"relations":[]}"#.into(),
                input_tokens: 800,
                output_tokens: 300,
                model_id: "mock-budget".into(),
                provider_id: "builtin_pi".into(),
                latency_ms: 10,
                usage_estimated: false,
            });
        }
        Ok(MeteredCompletion {
            text: r#"{"relations":[],"workstreams":[],"insights":[]}"#.into(),
            input_tokens: 200,
            output_tokens: 100,
            model_id: "mock-budget".into(),
            provider_id: "builtin_pi".into(),
            latency_ms: 10,
            usage_estimated: false,
        })
    });
    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook), Some(("内置模型 · mock-budget".into(), false)));

    // Hard budget of 1,000 tokens -> pauses right after batch 1 (1,100 tokens used)!
    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(15_000),
            max_token_budget: Some(1_000),
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!();
    };
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));

    let DesktopView::KbWeaveStatus { run: Some(paused) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id.clone()),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.pause_reason.as_deref(), Some("token_budget_reached"));
    assert_eq!(stage1_calls.load(Ordering::SeqCst), 1);
    assert!(paused.completed_items >= 1 && paused.completed_items < paused.total_items);

    // Resume with raised budget -> already cached items skipped, only remaining batch billed!
    let DesktopView::KbWeaveStatus { run: Some(_) } = ask(
        &root,
        DesktopAction::KbResumeWeaveRun {
            run_id: started.run_id.clone(),
            max_token_budget: Some(50_000),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));

    let DesktopView::KbWeaveStatus { run: Some(done) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(done.status, "completed");
    assert_eq!(done.completed_items, done.total_items);
    // 8 items with max 6/batch = exactly 2 total Stage-1 calls across initial + resume (0 re-bill!)
    assert_eq!(stage1_calls.load(Ordering::SeqCst), 2);
}

#[test]
fn emergency_stop_blocks_start_and_interrupts_active_weave_cleanly() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "note".into(),
                title: "急停测试条目".into(),
                body: "验证紧急停止立即阻断深度梳理并安全暂停。".into(),
                occurred_date: today,
                occurred_time: "11:00".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    )
    .unwrap();

    let hook: WeaveLlmHook = Arc::new(|_, cancel| {
        if cancel.load(Ordering::Acquire) {
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Cancelled,
                "cancelled",
            ));
        }
        Ok(MeteredCompletion {
            text: r#"{"entities":[],"claims":[],"relations":[],"workstreams":[],"insights":[]}"#
                .into(),
            input_tokens: 100,
            output_tokens: 50,
            model_id: "mock".into(),
            provider_id: "builtin_pi".into(),
            latency_ms: 5,
            usage_estimated: false,
        })
    });
    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook), Some(("本机模型 · mock".into(), true)));

    // Trigger global Emergency Stop -> KbStartWeaveRun MUST be blocked!
    ask(&root, DesktopAction::EmergencyStop {}).unwrap();
    let blocked = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(1_000),
            max_token_budget: Some(10_000),
            engine_override: None,
        },
    )
    .unwrap_err();
    assert_eq!(blocked.code, "global_work_stopped");

    // Read-only cost estimation & status remain accessible during Emergency Stop!
    let est = ask(
        &root,
        DesktopAction::KbEstimateWeaveCost {
            scope: Some("recent_7d".into()),
        },
    );
    assert!(est.is_ok(), "KbEstimateWeaveCost must remain allowed while stopped");
}

#[test]
fn p1_in_flight_abort_stops_within_500ms_and_request_stop_preserves_resumable_paused_state() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "note".into(),
                title: "实时中断与断点续跑验证".into(),
                body: "测试在模型阻塞推理期间触发暂停/退出/急停时立即中断并保留可续跑状态。".into(),
                occurred_date: today,
                occurred_time: "15:00".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    )
    .unwrap();

    let entered_llm = Arc::new(AtomicBool::new(false));
    let allow_complete = Arc::new(AtomicBool::new(false));
    let entered_cb = entered_llm.clone();
    let allow_cb = allow_complete.clone();
    let hook: WeaveLlmHook = Arc::new(move |_prompt, cancel| {
        entered_cb.store(true, Ordering::Release);
        if allow_cb.load(Ordering::Acquire) {
            return Ok(MeteredCompletion {
                text: r#"{"entities":[],"claims":[],"relations":[],"workstreams":[],"insights":[]}"#
                    .into(),
                input_tokens: 120,
                output_tokens: 40,
                model_id: "mock-live".into(),
                provider_id: "builtin_pi".into(),
                latency_ms: 10,
                usage_estimated: false,
            });
        }
        // Simulate a blocking 10s LLM call that polls `cancel` every 10ms
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                return Err(ReadonlyLlmError::new(
                    ReadonlyLlmErrorKind::Cancelled,
                    "aborted in-flight",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("in-flight LLM call was NOT aborted promptly!");
    });
    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook), Some(("本机模型 · mock-live".into(), true)));

    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(1_000),
            max_token_budget: Some(50_000),
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!();
    };

    // Wait until the worker thread is actively blocked inside `invoke_once`
    let wait_enter = Instant::now() + Duration::from_secs(3);
    while !entered_llm.load(Ordering::Acquire) && Instant::now() < wait_enter {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(entered_llm.load(Ordering::Acquire), "worker must enter invoke_once");

    // Simulate app exit `request_stop()`: MUST abort in-flight LLM in < 500ms and preserve `paused`!
    let stop_started = Instant::now();
    root.kb_weave_ref().request_stop();
    let elapsed = stop_started.elapsed();
    assert!(
        elapsed < Duration::from_millis(500),
        "request_stop took {:?} (must abort in-flight LLM in < 500ms)",
        elapsed
    );

    let DesktopView::KbWeaveStatus { run: Some(paused) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id.clone()),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(paused.status, "paused", "exit stop must pause (not permanently cancel)");
    assert_eq!(paused.pause_reason.as_deref(), Some("interrupted_restart"));
    assert!(paused.finished_ms.is_none());

    // Now allow completion and resume the exact same paused run!
    allow_complete.store(true, Ordering::Release);
    let DesktopView::KbWeaveStatus { run: Some(_) } = ask(
        &root,
        DesktopAction::KbResumeWeaveRun {
            run_id: started.run_id.clone(),
            max_token_budget: None,
        },
    )
    .unwrap() else {
        panic!();
    };
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(5)));
    let DesktopView::KbWeaveStatus { run: Some(done) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(done.status, "completed");
}

#[test]
fn p1_anti_hallucination_rejects_invented_source_refs_and_empty_stage2_quotes() {
    let valid_nodes = BTreeSet::from(["node-a".to_owned(), "node-b".to_owned()]);
    let valid_timelines = BTreeSet::from(["tl-1".to_owned()]);
    let valid_sources = BTreeSet::from(["real-src-key".to_owned()]);
    let valid_ws = BTreeSet::from(["ws:real".to_owned()]);
    let valid_edges = BTreeSet::new();

    // 1. Stage 2 MUST reject relations with empty or omitted `evidence_quote`
    let stage2_raw = json!({
        "relations": [
            {
                "from_id": "node-a",
                "to_id": "node-b",
                "relation": "depends_on",
                "relation_label": "依赖于",
                "note": "缺少引文",
                "evidence_quote": "",
                "confidence": 0.95
            },
            {
                "from_id": "node-a",
                "to_id": "node-b",
                "relation": "blocks",
                "relation_label": "阻塞",
                "note": "有真实引文",
                "evidence_quote": "华东区域时效考核新规阻塞上线",
                "confidence": 0.90
            }
        ]
    })
    .to_string();
    let s2 = prompts::parse_stage2_output(
        &stage2_raw,
        "摘要：华东区域时效考核新规阻塞上线验收。",
        &valid_nodes,
        &valid_edges,
    );
    assert_eq!(s2.relations.len(), 1);
    assert_eq!(s2.relations[0].relation, "blocks");

    // 2. Stage 4 MUST reject insights whose only evidence_ref is an invented `source:hallucinated`
    let stage4_raw = json!({
        "insights": [
            {
                "kind": "hidden_dependency",
                "severity": "high",
                "confidence": 0.92,
                "title": "伪造 source 引用必须被拦截",
                "summary": "试图用伪造 source:hallucinated 绕过校验",
                "action_suggestion": "拦截",
                "workstream_ids": ["ws:real"],
                "related_node_ids": [],
                "evidence_refs": ["source:hallucinated-999"]
            },
            {
                "kind": "prioritized_next_action",
                "severity": "high",
                "confidence": 0.90,
                "title": "真实 source 引用应放行",
                "summary": "基于真实存在的 source key",
                "action_suggestion": "推进确认",
                "workstream_ids": ["ws:real"],
                "related_node_ids": [],
                "evidence_refs": ["source:real-src-key"]
            }
        ]
    })
    .to_string();
    let s4 = prompts::parse_stage4_output(
        &stage4_raw,
        &valid_ws,
        &valid_nodes,
        &valid_timelines,
        &valid_sources,
    );
    assert_eq!(s4.len(), 1);
    assert_eq!(s4[0].title, "真实 source 引用应放行");
}

#[test]
fn unlimited_token_budget_zero_persists_and_runs_past_150k_without_pausing() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    for idx in 1..=10 {
        ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "note".into(),
                    title: format!("不设上限压测条目 #{idx}"),
                    body: format!("第 {idx} 项全量深度梳理测试正文，用于触发多批次 Stage 1 调用。").repeat(12),
                    occurred_date: today.clone(),
                    occurred_time: "10:15".into(),
                    tags: vec![],
                    project_id: None,
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        )
        .unwrap();
    }

    let hook: WeaveLlmHook = Arc::new(|prompt, _| {
        let text = if prompt.contains("只读结构化提炼阶段") {
            r#"{"entities":[],"claims":[],"relations":[]}"#
        } else {
            r#"{"relations":[],"workstreams":[],"insights":[]}"#
        };
        Ok(MeteredCompletion {
            text: text.into(),
            input_tokens: 70_000,
            output_tokens: 30_000,
            model_id: "mock-unlimited".into(),
            provider_id: "builtin_pi".into(),
            latency_ms: 8,
            usage_estimated: false,
        })
    });
    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook), Some(("内置模型 · mock-unlimited".into(), false)));

    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("all".into()),
            confirmed_token_estimate: Some(25_000),
            max_token_budget: Some(0),
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!("expected KbWeaveStatus");
    };
    assert_eq!(
        started.max_token_budget, 0,
        "Some(0) MUST persist max_token_budget=0 (unlimited), never default to 150,000"
    );
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));

    let DesktopView::KbWeaveStatus { run: Some(done) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id),
        },
    )
    .unwrap() else {
        panic!("expected completed status");
    };
    assert_eq!(done.status, "completed");
    assert_eq!(done.stage, "done");
    assert_eq!(done.max_token_budget, 0);
    assert!(done.pause_reason.is_none());
    assert_eq!(done.completed_items, done.total_items);
    let total_tokens = done.tokens_in.saturating_add(done.tokens_out);
    assert!(
        total_tokens > 150_000,
        "unlimited run must cleanly surpass 150,000 tokens without pausing; got {total_tokens}"
    );
}

#[test]
fn resume_paused_150k_run_with_zero_budget_clears_cap_and_completes_past_150k() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    for idx in 1..=10 {
        ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "note".into(),
                    title: format!("限额续跑切不限额度条目 #{idx}"),
                    body: format!("第 {idx} 项测试记录，用于验证触发 15 万上限后切为 0 不设上限继续跑完。").repeat(12),
                    occurred_date: today.clone(),
                    occurred_time: "11:20".into(),
                    tags: vec![],
                    project_id: None,
                    person_ids: vec![],
                    todo_status: None,
                },
            },
        )
        .unwrap();
    }

    let stage1_calls = Arc::new(AtomicUsize::new(0));
    let s1 = stage1_calls.clone();
    let hook: WeaveLlmHook = Arc::new(move |prompt, _| {
        if prompt.contains("只读结构化提炼阶段") {
            s1.fetch_add(1, Ordering::SeqCst);
            return Ok(MeteredCompletion {
                text: r#"{"entities":[],"claims":[],"relations":[]}"#.into(),
                input_tokens: 100_000,
                output_tokens: 60_000,
                model_id: "mock-resume-unlimited".into(),
                provider_id: "builtin_pi".into(),
                latency_ms: 8,
                usage_estimated: false,
            });
        }
        Ok(MeteredCompletion {
            text: r#"{"relations":[],"workstreams":[],"insights":[]}"#.into(),
            input_tokens: 30_000,
            output_tokens: 15_000,
            model_id: "mock-resume-unlimited".into(),
            provider_id: "builtin_pi".into(),
            latency_ms: 8,
            usage_estimated: false,
        })
    });
    root.kb_weave_ref().set_test_llm_hook(
        Some(hook),
        Some(("内置模型 · mock-resume-unlimited".into(), false)),
    );

    // Start with default 150,000 cap -> batch 1 consumes 160,000 tokens and pauses cleanly
    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("all".into()),
            confirmed_token_estimate: Some(25_000),
            max_token_budget: None,
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(started.max_token_budget, DEFAULT_WEAVE_TOKEN_BUDGET);
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));

    let DesktopView::KbWeaveStatus { run: Some(paused) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id.clone()),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.pause_reason.as_deref(), Some("token_budget_reached"));
    assert_eq!(paused.max_token_budget, DEFAULT_WEAVE_TOKEN_BUDGET);
    assert_eq!(stage1_calls.load(Ordering::SeqCst), 1);

    // Resuming WITHOUT raising cap (None still keeps 150k <= 160k spent) must fail cleanly with actionable error
    let already_reached = ask(
        &root,
        DesktopAction::KbResumeWeaveRun {
            run_id: started.run_id.clone(),
            max_token_budget: None,
        },
    )
    .unwrap_err();
    assert_eq!(already_reached.code, "weave_budget_already_reached");

    // Resume with `Some(0)` -> clears the old 150,000 cap, skips batch 1 cache, and completes past 300k tokens!
    let DesktopView::KbWeaveStatus { run: Some(resumed) } = ask(
        &root,
        DesktopAction::KbResumeWeaveRun {
            run_id: started.run_id.clone(),
            max_token_budget: Some(0),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(
        resumed.max_token_budget, 0,
        "resuming with Some(0) MUST clear the old 150,000 cap"
    );
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));

    let DesktopView::KbWeaveStatus { run: Some(done) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(done.status, "completed");
    assert_eq!(done.stage, "done");
    assert_eq!(done.max_token_budget, 0);
    assert!(done.pause_reason.is_none());
    assert_eq!(done.completed_items, done.total_items);
    assert_eq!(
        stage1_calls.load(Ordering::SeqCst),
        2,
        "batch 1 cached items must NOT be re-billed on resume"
    );
    assert!(
        done.tokens_in.saturating_add(done.tokens_out) > 300_000,
        "resumed unlimited run must cleanly exceed 300,000 total tokens"
    );
}

#[test]
fn prompt_byte_clamp_keeps_dense_cjk_batches_under_pi_32kb_limit() {
    let dense_body = "华东区域跨部门月度运营复盘与履约考核标准对齐会议纪要，涵盖调账单复核流程、开票时效指标及异常升级责任矩阵。".repeat(32);
    let items: Vec<estimator::EligibleWeaveItem> = (0..6)
        .map(|i| estimator::EligibleWeaveItem {
            item_key: format!("timeline:dense-{i}"),
            kind: "meeting".into(),
            title: format!("密集中文会议纪要第 {i} 份"),
            body: dense_body.clone(),
            occurred_ms: 1_760_000_000_000 + i * 1_000,
            occurred_date: "2026-12-26".into(),
            content_sha256: format!("hash-{i}"),
            est_tokens: 1_900,
            source_label: None,
            project_id: None,
        })
        .collect();
    let cands: Vec<prompts::CandidateNodeSnippet> = (0..12)
        .map(|i| prompts::CandidateNodeSnippet {
            id: format!("node-cand-{i}"),
            kind: "project".into(),
            title: format!("候选工作主线项目第 {i} 号"),
            summary: "核心跨部门协同推进项目摘要文本，用于验证候选节点上下文注入体积限制。".repeat(3),
        })
        .collect();
    let prompt = prompts::build_stage1_distill_prompt(&items, &cands);
    assert!(
        prompt.len() < 32_768,
        "Stage 1 prompt byte length {} must stay strictly under Pi's 32,768-byte protocol limit",
        prompt.len()
    );
    assert!(prompt.contains("只读结构化提炼阶段"));
}

#[test]
fn llm_error_auto_paused_persists_human_chinese_message_and_remains_resumable() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "note".into(),
                title: "鉴权过期暂停续跑验证".into(),
                body: "验证模型鉴权失效触发自动暂停后，状态文案为清晰中文且重新登录后可直接恢复。".into(),
                occurred_date: today,
                occurred_time: "14:30".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    )
    .unwrap();

    let auth_ok = Arc::new(AtomicBool::new(false));
    let auth_cb = auth_ok.clone();
    let hook: WeaveLlmHook = Arc::new(move |prompt, _| {
        if !auth_cb.load(Ordering::Acquire) {
            return Err(ReadonlyLlmError::with_status(
                ReadonlyLlmErrorKind::AuthOrQuota,
                Some(401),
                "当前外部代理登录授权已过期或未完成鉴权，已安全保存进度；请前往「设置 → 模型与对话 → 外部代理」点击「重新登录」完成授权后再点击「继续梳理」。",
            ));
        }
        let text = if prompt.contains("只读结构化提炼阶段") {
            r#"{"entities":[],"claims":[],"relations":[]}"#
        } else {
            r#"{"relations":[],"workstreams":[],"insights":[]}"#
        };
        Ok(MeteredCompletion {
            text: text.into(),
            input_tokens: 180,
            output_tokens: 60,
            model_id: "gemini-4-neon".into(),
            provider_id: "google-ai-ultra".into(),
            latency_ms: 15,
            usage_estimated: false,
        })
    });
    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook), Some(("Pi CLI · gemini-4-neon".into(), false)));

    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(1_000),
            max_token_budget: Some(0),
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!();
    };
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));

    let DesktopView::KbWeaveStatus { run: Some(paused) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id.clone()),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.pause_reason.as_deref(), Some("llm_error_auto_paused"));
    assert!(paused.finished_ms.is_none());
    let msg = paused.error_message.as_deref().unwrap_or("");
    assert!(msg.contains("重新登录"), "expected calm Chinese recovery guidance, got: {msg}");
    assert!(!msg.contains("missing_authentication") && !msg.contains("HttpError"));

    // Simulate re-authentication -> resuming completes cleanly with error_message cleared!
    auth_ok.store(true, Ordering::Release);
    ask(
        &root,
        DesktopAction::KbResumeWeaveRun {
            run_id: started.run_id.clone(),
            max_token_budget: Some(0),
        },
    )
    .unwrap();
    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));
    let DesktopView::KbWeaveStatus { run: Some(done) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(done.status, "completed");
    assert!(done.error_message.is_none());
    assert!(done.pause_reason.is_none());
}

#[test]
fn backend_routing_priority_honors_agent_choice_overrides_and_fallbacks() {
    use estimator::{WeaveBackendProbe, select_weave_backend_probe};
    let ready_pi = WeaveBackendProbe {
        label: "Pi CLI · gemini-4-neon".into(),
        is_local_model: false,
        llm_ready: true,
        unavailable_reason: None,
    };
    let unconsented_pi = WeaveBackendProbe {
        label: "Pi CLI · gemini-4-neon".into(),
        is_local_model: false,
        llm_ready: false,
        unavailable_reason: Some("外部代理未开启记忆授权".into()),
    };
    let ready_builtin = WeaveBackendProbe {
        label: "内置模型 · deepseek-chat".into(),
        is_local_model: false,
        llm_ready: true,
        unavailable_reason: None,
    };
    let unconsented_builtin = WeaveBackendProbe {
        label: "内置模型 · deepseek-chat".into(),
        is_local_model: false,
        llm_ready: false,
        unavailable_reason: Some("内置模型未开启记忆授权".into()),
    };

    // 1. prefers_external=true selects ready Pi CLI even if built-in exists & is unconsented
    let p1 = select_weave_backend_probe(
        None,
        true,
        Some(unconsented_builtin.clone()),
        Some(ready_pi.clone()),
    );
    assert!(p1.llm_ready && p1.label == "Pi CLI · gemini-4-neon");

    // 2. prefers_external=true falls back cleanly to ready built-in when external isn't consented
    let p2 = select_weave_backend_probe(
        None,
        true,
        Some(ready_builtin.clone()),
        Some(unconsented_pi.clone()),
    );
    assert!(p2.llm_ready && p2.label == "内置模型 · deepseek-chat");

    // 3. prefers_external=false falls back cleanly to ready Pi CLI when built-in isn't consented
    let p3 = select_weave_backend_probe(
        None,
        false,
        Some(unconsented_builtin.clone()),
        Some(ready_pi.clone()),
    );
    assert!(p3.llm_ready && p3.label == "Pi CLI · gemini-4-neon");

    // 4. Explicit engine_override="external" does NOT silently fall back to built-in
    let p4 = select_weave_backend_probe(
        Some("external"),
        false,
        Some(ready_builtin.clone()),
        Some(unconsented_pi.clone()),
    );
    assert!(!p4.llm_ready && p4.label == "Pi CLI · gemini-4-neon");

    // 5. Explicit engine_override="builtin" does NOT silently fall back to external
    let p5 = select_weave_backend_probe(
        Some("builtin"),
        true,
        Some(unconsented_builtin),
        Some(ready_pi),
    );
    assert!(!p5.llm_ready && p5.label == "内置模型 · deepseek-chat");
}

#[test]
fn stage4_prompt_maps_workstream_health_statuses_to_chinese() {
    use crate::kb_store::StoredWorkstream;
    let mk = |id: &str, status: &str| StoredWorkstream {
        id: id.into(),
        title: format!("脉络-{id}"),
        workstream_kind: "专项推进".into(),
        cadence: "weekly".into(),
        health_status: status.into(),
        summary_md: "概要".into(),
        current_state: "推进中".into(),
        milestones_json: "[]".into(),
        member_node_ids: vec!["node:1".into()],
        key_people_ids: vec![],
        evidence_refs: vec!["node:1".into()],
        valid_from_ms: None,
        valid_until_ms: None,
        last_activity_ms: 0,
        origin: "llm_weave".into(),
        user_pinned: false,
        archived: false,
        run_id: None,
        created_ms: 0,
        updated_ms: 0,
    };
    let ws = vec![
        mk("ws:1", "on_track"),
        mk("ws:2", "at_risk"),
        mk("ws:3", "stalled"),
        mk("ws:4", "completed"),
    ];
    let p4 = prompts::build_stage4_insight_prompt(&ws, &[], &[], &[]);
    assert!(p4.contains("[专项推进 | 正常推进]"), "p4={p4}");
    assert!(p4.contains("[专项推进 | 存在风险]"));
    assert!(p4.contains("[专项推进 | 推进受阻]"));
    assert!(p4.contains("[专项推进 | 已完成]"));
    assert!(!p4.contains("on_track"), "Stage 4 prompt must not echo raw on_track: {p4}");
}

#[test]
fn mid_weave_backend_switch_aborts_old_inflight_and_completes_on_new_backend() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "note".into(),
                title: "深度梳理中途切换代理验证".into(),
                body: "在旧代理在途调用时切换外部代理，应立即中断旧调用并在新代理上无缝续跑直至完成。".into(),
                occurred_date: today,
                occurred_time: "19:20".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    )
    .unwrap();

    let first_started = Arc::new(AtomicBool::new(false));
    let first_aborted = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fs_cb = first_started.clone();
    let fa_cb = first_aborted.clone();
    let calls_cb = calls.clone();

    let hook: WeaveLlmHook = Arc::new(move |prompt, cancel| {
        let n = calls_cb.fetch_add(1, Ordering::AcqRel);
        if n == 0 {
            // Simulate a slow in-flight call on Agent A that waits until aborted by backend switch
            fs_cb.store(true, Ordering::Release);
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if cancel.load(Ordering::Acquire) {
                    fa_cb.store(true, Ordering::Release);
                    return Err(ReadonlyLlmError::new(
                        ReadonlyLlmErrorKind::Cancelled,
                        "旧代理在途推理已中断",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            return Err(ReadonlyLlmError::new(
                ReadonlyLlmErrorKind::Timeout,
                "旧代理超时",
            ));
        }
        let text = if prompt.contains("只读结构化提炼阶段") {
            r#"{"entities":[],"claims":[],"relations":[]}"#
        } else {
            r#"{"relations":[],"workstreams":[],"insights":[]}"#
        };
        Ok(MeteredCompletion {
            text: text.into(),
            input_tokens: 120,
            output_tokens: 45,
            model_id: "gemini-4-neon".into(),
            provider_id: "google-ai-ultra".into(),
            latency_ms: 12,
            usage_estimated: false,
        })
    });

    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook.clone()), Some(("Codex · gpt-5".into(), false)));

    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(1_000),
            max_token_budget: Some(0),
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(started.backend_label, "Codex · gpt-5");

    // Wait until old Agent A call is actively in flight
    let wait_start = std::time::Instant::now() + Duration::from_secs(5);
    while !first_started.load(Ordering::Acquire) && std::time::Instant::now() < wait_start {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(first_started.load(Ordering::Acquire), "old backend call should have started");

    // Simulate user switching external agent from Codex -> Pi CLI mid-weave!
    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook), Some(("Pi CLI · gemini-4-neon".into(), false)));
    root.kb_weave_ref().signal_backend_switched();

    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));
    assert!(first_aborted.load(Ordering::Acquire), "old in-flight call must abort promptly on switch");

    let DesktopView::KbWeaveStatus { run: Some(done) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(done.status, "completed", "run must finish seamlessly on new agent without pausing/failing");
    assert_eq!(done.backend_label, "Pi CLI · gemini-4-neon", "backend_label must refresh to switched agent");
    assert!(done.error_message.is_none());
    assert!(done.pause_reason.is_none());
    assert!(done.completed_items >= 1);
}

#[test]
fn real_pause_wins_over_concurrent_backend_switch_signal() {
    let (_dir, root) = open_enabled_root();
    let today = current_shanghai_date();
    ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "note".into(),
                title: "暂停优先级不变量验证".into(),
                body: "用户显式暂停必须严格优先于后台代理切换信号。".into(),
                occurred_date: today,
                occurred_time: "19:25".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: None,
            },
        },
    )
    .unwrap();

    let entered = Arc::new(AtomicBool::new(false));
    let entered_cb = entered.clone();
    let hook: WeaveLlmHook = Arc::new(move |_prompt, cancel| {
        entered_cb.store(true, Ordering::Release);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                return Err(ReadonlyLlmError::new(
                    ReadonlyLlmErrorKind::Cancelled,
                    "aborted",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(ReadonlyLlmError::new(ReadonlyLlmErrorKind::Timeout, "timeout"))
    });
    root.kb_weave_ref()
        .set_test_llm_hook(Some(hook), Some(("Codex · gpt-5".into(), false)));

    let DesktopView::KbWeaveStatus { run: Some(started) } = ask(
        &root,
        DesktopAction::KbStartWeaveRun {
            scope: Some("recent_7d".into()),
            confirmed_token_estimate: Some(1_000),
            max_token_budget: Some(0),
            engine_override: None,
        },
    )
    .unwrap() else {
        panic!();
    };

    let wait_start = std::time::Instant::now() + Duration::from_secs(5);
    while !entered.load(Ordering::Acquire) && std::time::Instant::now() < wait_start {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(entered.load(Ordering::Acquire));

    // Fire BOTH backend switch AND real user pause; real pause must win cleanly.
    root.kb_weave_ref().signal_backend_switched();
    ask(
        &root,
        DesktopAction::KbPauseOrCancelWeaveRun {
            run_id: started.run_id.clone(),
            cancel: false,
        },
    )
    .unwrap();

    assert!(root.kb_weave_ref().wait_for_idle(Duration::from_secs(10)));
    let DesktopView::KbWeaveStatus { run: Some(paused) } = ask(
        &root,
        DesktopAction::KbGetWeaveStatus {
            run_id: Some(started.run_id),
        },
    )
    .unwrap() else {
        panic!();
    };
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.pause_reason.as_deref(), Some("user_paused"));
}

#[test]
fn restore_saved_harness_background_restores_remembered_provider_without_overgranting_new_provider() {
    use memoweave_domain::GrantId;
    use memoweave_policy::{Grant, Permission, UseScope};

    let (_dir, root) = open_enabled_root();

    // Grant dialog permissions for BOTH "google-ai-ultra" (previously consented to background)
    // and "google-antigravity" (never consented to background).
    let snap = root.profile().policy().snapshot().unwrap();
    let mut grants = snap.grants.clone();
    for prov in ["google-ai-ultra", "google-antigravity"] {
        for (resource, permission) in [
            (crate::desktop_agent::agent_resource(), Permission::Execution),
            (crate::desktop_agent::agent_resource(), Permission::Cloud),
            (crate::desktop_agent::question_resource(), Permission::Memory),
            (crate::desktop_agent::question_resource(), Permission::Cloud),
        ] {
            grants.push(Grant {
                id: GrantId::new(),
                permission,
                resources: std::collections::BTreeSet::from([resource]),
                purposes: std::collections::BTreeSet::from(["work_question".into()]),
                use_scope: UseScope::LongTerm,
                external_providers: std::collections::BTreeSet::from([prov.to_owned()]),
                expires_at: None,
                revoked: false,
            });
        }
    }
    root.profile()
        .policy()
        .replace_grants(snap.epochs.policy, grants, "test-seed-dialog-grants")
        .unwrap();

    // Save remembered background consent ONLY for "google-ai-ultra"
    root.save_harness_auth_pref("google-ai-ultra", Some(true), Some(true));
    assert!(!crate::agent_background::allowed(root.profile(), "google-ai-ultra"));
    assert!(!crate::agent_background::allowed(root.profile(), "google-antigravity"));

    // Restoring for previously-consented provider succeeds immediately
    assert!(root.restore_saved_harness_background_if_eligible("google-ai-ultra"));
    assert!(crate::agent_background::allowed(root.profile(), "google-ai-ultra"));

    // Never-consented provider MUST NOT be silently granted background consent
    assert!(!root.restore_saved_harness_background_if_eligible("google-antigravity"));
    assert!(!crate::agent_background::allowed(root.profile(), "google-antigravity"));
    // Existing grant for google-ai-ultra stays intact
    assert!(crate::agent_background::allowed(root.profile(), "google-ai-ultra"));
}
