use super::*;
#[path = "../../../execution/tests/common/mod.rs"]
mod execution_common;
use memoweave_ingestion::duplicates::CaptureOrigin;
use memoweave_model_gateway::*;
use memoweave_retrieval::{cache::ContextHandle, context_builder::*};
use memoweave_understanding::context::*;
use std::sync::atomic::AtomicUsize;
struct FixtureCounter {
    calls: AtomicUsize,
}
impl FixtureCounter {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }
}
impl TextTokenCounter for FixtureCounter {
    fn count(
        &self,
        text: &str,
        permit: ModelJobPermit,
    ) -> std::result::Result<TokenCount, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(!permit.inputs.is_empty());
        Ok(TokenCount {
            tokens: 1,
            utf8_bytes: text.len() as u32,
            tokenizer_identity: "fixture-for-packing-not-real-tokenizer".into(),
            text_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        })
    }
}
struct Harness {
    state: Arc<Mutex<ContextState>>,
    tracker: Arc<ContextTracker>,
    builder: Arc<ContextBuilder>,
    boot: BootId,
    session: RunId,
}
impl Harness {
    fn new(s: &Setup) -> Self {
        let state = Arc::new(Mutex::new(ContextState {
            epochs: epochs(),
            foreground_generation: 1,
            memory_seq: s.db.memory_seq().unwrap(),
            now: at(20),
        }));
        let clock_state = state.clone();
        let boot = BootId::new();
        let tracker = Arc::new(ContextTracker::new(
            s.sources.clone(),
            s.memory.clone(),
            Arc::new(move || ContextInstant {
                boot,
                monotonic_ms: 1000,
                wall: clock_state.lock().unwrap().now.clone(),
            }),
            Arc::new(|_| true),
            Arc::new(|_| true),
        ));
        let authority_state = state.clone();
        let reader = s.db.read_view();
        let allowed = s.allowed.clone();
        let builder = ContextBuilder::new(
            s.sources.clone(),
            s.memory.clone(),
            Arc::new(s.hybrid()),
            tracker.clone(),
            Arc::new(move || {
                let mut result = authority_state.lock().unwrap().clone();
                result.memory_seq = reader
                    .query(|c| {
                        c.query_row(
                            "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
                            [],
                            |r| r.get::<_, i64>(0),
                        )
                    })
                    .unwrap() as u64;
                result
            }),
            Arc::new(move |_| allowed.load(Ordering::SeqCst)),
        );
        Self {
            state,
            tracker,
            builder: Arc::new(builder),
            boot,
            session: RunId::new(),
        }
    }
    fn current(&self, s: &Setup, project: EntityId) -> ContextRead {
        let scope = UseScope::LongTerm;
        let proof = common::source(
            &s.sources,
            "用户明确当前在核对该项目预算，未确认已经交付。",
            20,
            scope.clone(),
        );
        self.tracker
            .replace(ContextUpdate {
                operation: RunId::new(),
                session: self.session,
                expected: None,
                foreground_generation: 1,
                captured: ContextInstant {
                    boot: self.boot,
                    monotonic_ms: 1000,
                    wall: at(20),
                },
                project: Some(project),
                task: None,
                object: None,
                goal: Some("核对预算".into()),
                evidence: vec![proof],
                unknowns: vec!["是否已交付未知".into()],
                origin: CaptureOrigin::Original,
                use_scope: scope.clone(),
                epochs: epochs(),
            })
            .unwrap();
        ContextRead {
            session: self.session,
            foreground_generation: 1,
            use_scope: scope,
            epochs: epochs(),
        }
    }
    fn request(&self, s: &Setup, text: &str, operation_scope: UseScope) -> BuildRequest {
        let question = common::source(&s.sources, text, 20, operation_scope.clone());
        let mut query = s.hybrid_query(UseScope::LongTerm);
        query.lexical.query.text = text.into();
        BuildRequest {
            selected_inputs: vec![],
            query,
            question,
            question_scope: operation_scope.clone(),
            operation_scope,
            current_context: None,
            rule_context: RuleContext::default(),
            token_budget: 10000,
        }
    }
}
fn ready(outcome: BuildOutcome) -> ContextHandle {
    match outcome {
        BuildOutcome::Ready(h) => h,
        BuildOutcome::Clarification { message, .. } => panic!("unexpected clarification {message}"),
        BuildOutcome::StagedRetrieval { reason, .. } => {
            panic!("unexpected staged retrieval {reason}")
        }
    }
}
#[test]
fn search_display_snippet_expands_to_complete_short_context_unit_without_dropping_a_late_constraint()
 {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let text = format!(
        "PowerToys overview. {} PR_FEEDBACK_REQUIRED; move to Wiki after approval. 尚未提交、尚未验收。",
        "source detail ".repeat(35)
    );
    let reference = common::source(&s.sources, &text, 12, UseScope::LongTerm);
    s.lexical
        .upsert(IndexRequest {
            operation: RunId::new(),
            document_key: "short-source-context".into(),
            reference: reference.clone(),
            project: Some(s.project),
            catalog_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: epochs(),
        })
        .unwrap();
    let request = h.request(&s, "PowerToys", UseScope::LongTerm);
    let display = s.lexical.search(&request.query.lexical).unwrap();
    assert!(!display.hits.is_empty());
    assert!(
        display
            .hits
            .iter()
            .all(|e| !e.exact_text.contains("PR_FEEDBACK_REQUIRED"))
    );
    let package = ready(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
    );
    let package = h.builder.materialize(&package).unwrap();
    let selected = package
        .evidence
        .iter()
        .find(|e| e.reference.source == reference.source)
        .unwrap();
    assert_eq!(selected.exact_text.as_deref(), Some(text.as_str()));
    assert!(
        selected
            .exact_text
            .as_ref()
            .unwrap()
            .contains("尚未提交、尚未验收")
    );
    assert_eq!(selected.reference.locator, reference.locator);
}
#[test]
fn expanded_long_source_context_is_bounded_and_never_pretends_to_be_the_complete_document() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let text = format!(
        "PowerToys {} END_NOT_READ",
        "long original text ".repeat(150)
    );
    let mut reference = common::source(&s.sources, &text, 12, UseScope::LongTerm);
    reference.locator = EvidenceLocator::Text {
        unit: DocumentUnit::UserStatement,
        start_char: 0,
        end_char: 300,
    };
    s.lexical
        .upsert(IndexRequest {
            operation: RunId::new(),
            document_key: "long-source-context".into(),
            reference: reference.clone(),
            project: Some(s.project),
            catalog_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: epochs(),
        })
        .unwrap();
    let request = h.request(&s, "PowerToys", UseScope::LongTerm);
    let handle = ready(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
    );
    let package = h.builder.materialize(&handle).unwrap();
    let selected = package
        .evidence
        .iter()
        .find(|e| e.reference.source == reference.source)
        .unwrap();
    assert_eq!(selected.exact_text.as_ref().unwrap().chars().count(), 1200);
    assert!(
        !selected
            .exact_text
            .as_ref()
            .unwrap()
            .contains("END_NOT_READ")
    );
    assert!(
        selected
            .uncertainty
            .as_ref()
            .unwrap()
            .contains("未读取完整资料")
    );
}
#[test]
fn explicit_nonmatching_inputs_are_mandatory_and_cannot_be_swapped_under_a_query_revision() {
    use memoweave_retrieval::cache::ContextInput;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let original = common::source(
        &s.sources,
        "附件原文：验收尚未通过，费用732元。",
        20,
        UseScope::LongTerm,
    );
    let other = common::source(&s.sources, "另一份未选择的资料", 20, UseScope::LongTerm);
    let mut request = h.request(&s, "说明核对结果", UseScope::LongTerm);
    request.selected_inputs = vec![ContextInput {
        reference: original.clone(),
        stored_scope: UseScope::LongTerm,
    }];
    let handle = ready(
        h.builder
            .build(request.clone(), &FixtureCounter::new(), None)
            .unwrap(),
    );
    let package = h.builder.materialize(&handle).unwrap();
    assert!(package.evidence.iter().any(|e| e.reference == original
        && e.exact_text.as_deref() == Some("附件原文：验收尚未通过，费用732元。")));
    assert!(!package.evidence.iter().any(|e| e.reference == other));
    request.selected_inputs[0].reference = other;
    assert!(matches!(
        h.builder.build(request, &FixtureCounter::new(), None),
        Err(RetrievalError::Stale)
    ));
    let mut revised = h
        .builder
        .override_project_scope(package.query_id, package.query_revision, Some(s.project))
        .unwrap();
    assert_eq!(revised.selected_inputs[0].reference, original);
    revised.token_budget = 10000;
    let revised = ready(
        h.builder
            .build(revised, &FixtureCounter::new(), None)
            .unwrap(),
    );
    assert!(
        h.builder
            .materialize(&revised)
            .unwrap()
            .evidence
            .iter()
            .any(|e| e.reference == original)
    );
}
#[test]
fn selected_run_only_input_rejects_cross_run_promotion_duplicates_and_closed_sources() {
    use memoweave_retrieval::cache::ContextInput;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let reference = common::source(&s.sources, "仅本次附件原文", 20, scope.clone());
    for operation in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let mut request = h.request(&s, "核对材料", operation);
        request.selected_inputs = vec![ContextInput {
            reference: reference.clone(),
            stored_scope: scope.clone(),
        }];
        assert!(
            h.builder
                .build(request, &FixtureCounter::new(), None)
                .is_err()
        );
    }
    let mut request = h.request(&s, "核对材料", scope.clone());
    let input = ContextInput {
        reference: reference.clone(),
        stored_scope: scope.clone(),
    };
    request.selected_inputs = vec![input.clone(), input.clone()];
    assert!(
        h.builder
            .build(request.clone(), &FixtureCounter::new(), None)
            .is_err()
    );
    request.selected_inputs = vec![input];
    let watermark = s.db.memory_seq().unwrap();
    let handle = ready(
        h.builder
            .build(request.clone(), &FixtureCounter::new(), None)
            .unwrap(),
    );
    assert!(
        h.builder
            .materialize(&handle)
            .unwrap()
            .evidence
            .iter()
            .any(|e| e.reference == reference)
    );
    assert_eq!(s.db.memory_seq().unwrap(), watermark);
    s.sources.end_run(run).unwrap();
    assert!(h.builder.materialize(&handle).is_err());
    assert!(h.builder.serialized(&handle).is_err());
    assert!(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .is_err()
    );
}
#[test]
fn oversized_selected_input_requires_staging_without_silent_omission_or_tokenizer_call() {
    use memoweave_retrieval::cache::ContextInput;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let reference = common::source(
        &s.sources,
        &"需要完整保留的附件原文。".repeat(1200),
        20,
        UseScope::LongTerm,
    );
    let mut request = h.request(&s, "核对材料", UseScope::LongTerm);
    request.selected_inputs = vec![ContextInput {
        reference,
        stored_scope: UseScope::LongTerm,
    }];
    let counter = FixtureCounter::new();
    assert!(matches!(
        h.builder.build(request, &counter, None).unwrap(),
        BuildOutcome::StagedRetrieval { .. }
    ));
    assert_eq!(counter.calls.load(Ordering::SeqCst), 0);
}
fn deadline_fact(s: &Setup, project: EntityId, deadline: &str, text: &str) -> ClaimRevision {
    let scope = UseScope::LongTerm;
    let reference = common::source(&s.sources, text, 12, scope.clone());
    let mut p = common::proposal(reference, text, deadline, 12, scope);
    p.candidate.project = Some(project);
    s.memory.confirm_user(p, at(12)).unwrap()
}
#[test]
fn free_goal_without_event_or_attachments_uses_fresh_context_and_reuses_live_cache() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    deadline_fact(
        &s,
        s.project,
        "2026-11-20",
        "预算120000元，尚未提交，截止2026-11-20。",
    );
    let h = Harness::new(&s);
    let read = h.current(&s, s.project);
    let mut request = h.request(&s, "帮我处理刚才的活", UseScope::LongTerm);
    request.query.lexical.query.project_hint = None;
    request.current_context = Some(read);
    let counter = FixtureCounter::new();
    let context = ready(h.builder.build(request.clone(), &counter, None).unwrap());
    let package = h.builder.materialize(&context).unwrap();
    assert_eq!(package.project, Some(s.project));
    assert!(request.query.lexical.query.event_refs.is_empty());
    let body = String::from_utf8(h.builder.serialized(&context).unwrap().to_vec()).unwrap();
    assert!(body.contains("2026-11-20") && body.contains("120000") && body.contains("尚未提交"));
    assert!(!package.facts.is_empty());
    let cached = ready(h.builder.build(request, &counter, None).unwrap());
    assert_eq!(
        h.builder.materialize(&cached).unwrap().package_id,
        package.package_id
    );
    assert_eq!(counter.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn actual_context_handle_expires_when_the_selected_event_project_is_explicitly_corrected() {
    use memoweave_understanding::project_reviews::*;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    let source = s.source(
        "该项目原始计划尚未提交",
        OccurrenceTime::Known { at: at(10) },
        scope.clone(),
    );
    let event = s.event(source, scope.clone(), vec![]);
    let h = Harness::new(&s);
    let mut request = h.request(&s, "准备该项目材料", scope.clone());
    request.query.work_events = vec![event.id];
    let handle = ready(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
    );
    assert!(
        h.builder
            .materialize(&handle)
            .unwrap()
            .work_events
            .iter()
            .any(|e| e.id == event.id)
    );
    let intent = ProjectReviewIntent {
        operation: RunId::new(),
        event: event.id,
        expected_fingerprint: event.fingerprint.clone(),
        expected_review: None,
        project: None,
        use_scope: scope.clone(),
        epochs: epochs(),
        known_at: at(20),
    };
    let confirmation = common::source(&s.sources, &project_review_confirmation(&intent), 20, scope);
    s.outcomes
        .correct_project(
            ProjectReviewCommand {
                intent,
                confirmation,
            },
            &|| true,
        )
        .unwrap();
    assert!(h.builder.materialize(&handle).is_err());
    assert!(h.builder.serialized(&handle).is_err());
    println!("PROJECT_CONTEXT actual_context_builder=true stale_package_not_materialized=true");
}
#[test]
fn missing_or_expired_current_context_asks_only_for_the_work_reference() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let mut request = h.request(&s, "帮我处理刚才的活", UseScope::LongTerm);
    request.query.lexical.query.project_hint = None;
    assert!(matches!(
        h.builder
            .build(request.clone(), &FixtureCounter::new(), None)
            .unwrap(),
        BuildOutcome::Clarification { .. }
    ));
    request.current_context = Some(h.current(&s, s.project));
    h.state.lock().unwrap().now.utc += chrono::Duration::seconds(31);
    assert!(matches!(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
        BuildOutcome::Clarification { .. }
    ));
}
fn budget_request(s: &Setup, h: &Harness) -> BuildRequest {
    let first = deadline_fact(
        s,
        s.project,
        "2026-11-20",
        "预算120000元，尚未提交；截止2026-11-20，不能自动算作完成。",
    );
    let text = "另一来源记载截止2026-11-25，仍未验收。";
    let ev = common::source(&s.sources, text, 12, UseScope::LongTerm);
    let mut conflict = common::proposal(ev, text, "2026-11-25", 12, UseScope::LongTerm);
    conflict.kind = ProposalKind::Conflict;
    conflict.expected_revision = Some(first.revision);
    conflict.candidate.project = Some(s.project);
    s.memory.record_conflict(conflict, at(13)).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lock: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("evals/fixtures/public/retrieval-docs.lock.json")).unwrap(),
    )
    .unwrap();
    let asset = &lock["assets"][0];
    let public_path = root.join(asset["relative_path"].as_str().unwrap());
    let noise = if public_path.exists() {
        let bytes = std::fs::read(public_path).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            asset["sha256"].as_str().unwrap()
        );
        String::from_utf8(bytes)
            .unwrap()
            .chars()
            .take(3400)
            .collect::<String>()
    } else {
        "灯塔预算：无关部署参考资料；需要保留关键事实。".repeat(140)
    };
    for i in 0..20 {
        let reference = s.source(
            &format!("灯塔预算，参考文档{i}。{noise}"),
            OccurrenceTime::Known { at: at(12) },
            UseScope::LongTerm,
        );
        s.lexical
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: format!("over-budget-noise-{i}"),
                reference,
                project: Some(s.project),
                catalog_ids: vec![s.project],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            })
            .unwrap();
    }
    h.request(s, "灯塔预算", UseScope::LongTerm)
}
#[test]
fn whole_conflict_pairs_dates_amounts_and_negation_survive_optional_noise_budget() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let request = budget_request(&s, &h);
    let handle = ready(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
    );
    let p = h.builder.materialize(&handle).unwrap();
    let bytes = h.builder.serialized(&handle).unwrap();
    assert!(bytes.len() <= 10000);
    let body = String::from_utf8(bytes.to_vec()).unwrap();
    for key in ["2026-11-20", "2026-11-25", "120000", "尚未提交", "未验收"] {
        assert!(body.contains(key), "{key}");
    }
    assert_eq!(p.conflicts.len(), 1);
    assert_eq!(p.conflicts[0].len(), 2);
    assert!(
        p.gaps
            .iter()
            .any(|g| g.code == "additional_material_requires_staged_retrieval")
    );
    assert!(
        matches!(p.token_measure,TokenMeasure::ConservativeByteBound{maximum_tokens} if maximum_tokens as usize>=bytes.len()&&maximum_tokens<=10000)
    );
}
#[test]
fn oversized_mandatory_evidence_returns_staged_plan_without_tokenizer_or_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    deadline_fact(
        &s,
        s.project,
        "2026-11-20",
        &format!(
            "截止2026-11-20，尚未提交。{}",
            "需要分阶段读取的关键原文。".repeat(1000)
        ),
    );
    let request = h.request(&s, "核对灯塔预算", UseScope::LongTerm);
    let counter = FixtureCounter::new();
    assert!(matches!(
        h.builder.build(request, &counter, None).unwrap(),
        BuildOutcome::StagedRetrieval { .. }
    ));
    assert_eq!(counter.calls.load(Ordering::SeqCst), 0);
}
#[test]
fn run_only_history_projection_keeps_original_storage_scope_and_does_not_persist() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let fact = deadline_fact(&s, s.project, "2026-11-20", "截止2026-11-20，未提交。");
    let h = Harness::new(&s);
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let request = h.request(&s, "核对灯塔预算", scope.clone());
    let watermark = s.db.memory_seq().unwrap();
    let handle = ready(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
    );
    let p = h.builder.materialize(&handle).unwrap();
    assert_eq!(p.use_scope, scope);
    let inputs = h.builder.inputs(&handle).unwrap();
    assert!(inputs.iter().any(|i| i.stored_scope == UseScope::LongTerm));
    assert!(inputs.iter().any(|i| i.stored_scope == scope));
    assert_eq!(
        s.sources
            .current(&fact.body.evidence[0].source, &UseScope::LongTerm)
            .unwrap()
            .use_scope,
        UseScope::LongTerm
    );
    assert_eq!(s.db.memory_seq().unwrap(), watermark);
    h.builder.end_run(run).unwrap();
    assert!(h.builder.check(&handle).is_err());
    s.sources.end_run(run).unwrap();
}
#[test]
fn source_head_permission_epoch_and_foreground_changes_invalidate_old_package() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let original = deadline_fact(&s, s.project, "2026-11-20", "截止2026-11-20，未提交。");
    let h = Harness::new(&s);
    let request = h.request(&s, "核对灯塔预算", UseScope::LongTerm);
    let first = ready(
        h.builder
            .build(request.clone(), &FixtureCounter::new(), None)
            .unwrap(),
    );
    let text = "13日改期为2026-11-23截止";
    let ev = common::source(&s.sources, text, 13, UseScope::LongTerm);
    let mut change = common::proposal(ev, text, "2026-11-23", 13, UseScope::LongTerm);
    change.expected_revision = Some(original.revision);
    change.kind = ProposalKind::BusinessChange;
    change.candidate.project = Some(s.project);
    s.memory.confirm_user(change, at(13)).unwrap();
    assert!(h.builder.serialized(&first).is_err());
    let second = ready(
        h.builder
            .build(request.clone(), &FixtureCounter::new(), None)
            .unwrap(),
    );
    h.state.lock().unwrap().foreground_generation = 2;
    assert!(h.builder.check(&second).is_err());
    h.state.lock().unwrap().foreground_generation = 1;
    let third = ready(
        h.builder
            .build(request.clone(), &FixtureCounter::new(), None)
            .unwrap(),
    );
    h.state.lock().unwrap().epochs.deletion = 2;
    assert!(h.builder.check(&third).is_err());
    h.state.lock().unwrap().epochs.deletion = 1;
    let fourth = ready(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
    );
    s.allowed.store(false, Ordering::SeqCst);
    assert!(h.builder.serialized(&fourth).is_err());
}
#[test]
fn only_this_query_project_override_keeps_question_id_and_historical_attribution() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let b = EntityId::new();
    s.memory
        .create_entity(
            Entity {
                id: b,
                kind: EntityKind::Project,
                name: "另一个同名项目".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let a_fact = deadline_fact(&s, s.project, "2026-11-20", "灯塔截止2026-11-20。");
    let b_fact = deadline_fact(&s, b, "2026-11-25", "另项目截止2026-11-25。");
    let h = Harness::new(&s);
    let mut request = h.request(&s, "帮我处理刚才的活", UseScope::LongTerm);
    let qid = request.query.lexical.query.query_id;
    request.query.lexical.query.project_hint = None;
    request.current_context = Some(h.current(&s, b));
    let first = ready(
        h.builder
            .build(request, &FixtureCounter::new(), None)
            .unwrap(),
    );
    assert_eq!(h.builder.materialize(&first).unwrap().project, Some(b));
    let updated = h.builder.override_project(qid, 1, s.project).unwrap();
    assert_eq!(updated.query.lexical.query.query_id, qid);
    assert_eq!(updated.query.lexical.query.revision, 2);
    assert!(h.builder.check(&first).is_err());
    let second = ready(
        h.builder
            .build(updated, &FixtureCounter::new(), None)
            .unwrap(),
    );
    let p = h.builder.materialize(&second).unwrap();
    assert_eq!(p.project, Some(s.project));
    assert!(p.facts.iter().any(|f| f.revision == a_fact.revision));
    assert!(!p.facts.iter().any(|f| f.revision == b_fact.revision));
    assert_eq!(
        s.memory
            .read_fact(&b_fact.revision, &UseScope::LongTerm, false)
            .unwrap()
            .claim
            .body
            .project,
        Some(b)
    );
}
#[test]
#[ignore = "requires prepared actual local Qwen vocabulary AppContainer token meter"]
fn actual_local_meter_on_budgeted_context_package() {
    let corpus_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let corpus: serde_json::Value = serde_json::from_slice(
        &std::fs::read(corpus_root.join("evals/fixtures/public/retrieval-docs.lock.json")).unwrap(),
    )
    .unwrap();
    assert!(
        corpus_root
            .join(corpus["assets"][0]["relative_path"].as_str().unwrap())
            .is_file(),
        "real run requires acquired pinned public corpus"
    );
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let h = Harness::new(&s);
    let request = budget_request(&s, &h);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cfg = std::fs::read_to_string(root.join(".venv/pyvenv.cfg")).unwrap();
    let python =
        std::path::PathBuf::from(cfg.lines().find_map(|l| l.strip_prefix("home = ")).unwrap())
            .join("python.exe");
    let opened = Instant::now();
    let local = Arc::new(LocalProvider::open(token_meter_config(&root, python)).unwrap());
    let startup_ms = opened.elapsed().as_secs_f64() * 1000.;
    let counter =
        LocalTokenCounter::new(local, Arc::new(AtomicBool::new(false)), Arc::new(|_| true))
            .unwrap();
    let start = Instant::now();
    let handle = ready(h.builder.build(request.clone(), &counter, None).unwrap());
    let count = h.builder.token_count(&handle).unwrap();
    let bytes = h.builder.serialized(&handle).unwrap();
    let body = std::str::from_utf8(&bytes).unwrap();
    for key in ["2026-11-20", "2026-11-25", "120000", "尚未提交", "未验收"] {
        assert!(body.contains(key));
    }
    assert!(count.tokens > 100 && count.tokens <= 10000);
    assert_eq!(count.utf8_bytes as usize, bytes.len());
    let elapsed = start.elapsed().as_secs_f64() * 1000.;
    let mut timings = vec![elapsed];
    let mut token_counts = vec![count.tokens];
    for _ in 1..12 {
        let mut next = request.clone();
        next.query.lexical.query.query_id = RunId::new();
        let start = Instant::now();
        let next_handle = ready(h.builder.build(next, &counter, None).unwrap());
        let serialized = h.builder.serialized(&next_handle).unwrap();
        let metered = h.builder.token_count(&next_handle).unwrap();
        assert!(serialized.len() <= 10000 && metered.tokens <= 10000);
        for key in ["2026-11-20", "2026-11-25", "120000", "尚未提交", "未验收"] {
            assert!(std::str::from_utf8(&serialized).unwrap().contains(key));
        }
        token_counts.push(metered.tokens);
        timings.push(start.elapsed().as_secs_f64() * 1000.);
    }
    timings.sort_by(f64::total_cmp);
    let p50 = timings[timings.len() / 2];
    let p95 = timings[(timings.len() * 95).div_ceil(100) - 1];
    std::fs::create_dir_all(root.join("artifacts/retrieval")).unwrap();
    std::fs::write(root.join("artifacts/retrieval/context-meter-results.json"),serde_json::to_vec_pretty(&json!({"schema_version":1,"tokenizer_identity":count.tokenizer_identity,"actual_meter_tokens":count.tokens,"actual_meter_token_range":[token_counts.iter().min(),token_counts.iter().max()],"utf8_wire_bytes":count.utf8_bytes,"budget":10000,"first_build_ms":elapsed,"n":timings.len(),"p50_ms":p50,"p95_ms":p95,"samples_ms":timings,"model_manifest_verify_startup_ms":startup_ms,"critical_values_preserved_per_package":5,"remote_calls":0,"profile":if cfg!(debug_assertions){"debug"}else{"release"},"scope":"pinned-public-Kubernetes-fragments-with-authored-prefix-and-critical-truth-not-model-quality"})).unwrap()).unwrap();
    println!(
        "CONTEXT_REAL_METER tokens={} bytes={} build_ms={elapsed:.3}",
        count.tokens, count.utf8_bytes
    );
}
#[test]
fn actual_execution_runtime_rechecks_opaque_context_before_dispatching() {
    use memoweave_execution::*;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let fact = deadline_fact(&s, s.project, "2026-11-20", "截止2026-11-20，尚未提交。");
    let h = Harness::new(&s);
    let built = ready(
        h.builder
            .build(
                h.request(&s, "核对灯塔预算", UseScope::LongTerm),
                &FixtureCounter::new(),
                None,
            )
            .unwrap(),
    );
    let package = h.builder.materialize(&built).unwrap();
    let builder = h.builder.clone();
    let handle = built.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let dispatched = calls.clone();
    let runtime = ExecutionRuntime::new(
        BackendProbe {
            schema_version: 1,
            status: ProbeStatus::Ready,
            backend: Some(execution_common::descriptor()),
            gap_codes: vec![],
            fixture_artifact_sha256: Some("b".repeat(64)),
        },
        s.db.module_writer("EXE").unwrap(),
        s.db.read_view(),
        Arc::new(move |request, _| {
            builder.serialized(&handle).is_ok_and(|bytes| {
                serde_json::to_vec(&request.context).is_ok_and(|proposed| *bytes == proposed)
            })
        }),
        Arc::new(|_, _| true),
        Arc::new(|| at(20)),
        Arc::new(move |_, _, _, _| {
            dispatched.fetch_add(1, Ordering::SeqCst);
            DispatchOutcome::NotSent("contract_test_no_external_send".into())
        }),
        Arc::new(|_| {}),
    )
    .unwrap();
    let mut request = execution_common::request();
    request.context = package.clone();
    request.scope.use_scope = package.use_scope.clone();
    request.scope.epochs = package.epochs.clone();
    request.scope.expires_at = package.expires_at.clone();
    runtime.prepare(request.clone()).unwrap();
    let run = request.run;
    request.run = RunId::new();
    request.context.goal.push_str("注入未经绑定内容");
    assert!(runtime.prepare(request).is_err());
    s.sources
        .set_lifecycle(&fact.body.evidence[0].source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(runtime.start(run).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    println!("CONTEXT_TO_EXE_RECHECK actual_runtime=1 backend_dispatches=0 source_deleted=1");
}
fn scoped_rule(
    s: &Setup,
    value: RuleValue,
    intent: LearningIntent,
    use_scope: UseScope,
    scope: MeaningScope,
) -> ScopedRuleView {
    let c = RuleWrite {
        operation: RunId::new(),
        expected_revision: None,
        update: RuleUpdate::Set,
        scope,
        value,
        intent,
        enabled: true,
        valid: BusinessValidity::Known {
            from: at(1),
            until: None,
        },
        known_at: at(12),
        use_scope: use_scope.clone(),
        epochs: epochs(),
    };
    let proof = common::source(&s.sources, &c.confirmation().unwrap(), 12, use_scope);
    s.memory.write_rule(c, proof).unwrap()
}
#[test]
fn temporary_rule_overrides_history_for_this_run_without_stale_r1_cache_or_promotion() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    scoped_rule(
        &s,
        RuleValue::Term {
            expression: "灰度包".into(),
            meaning: "通用软件包".into(),
        },
        LearningIntent::RememberDefinition,
        UseScope::LongTerm,
        MeaningScope::General,
    );
    let h = Harness::new(&s);
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let request = h.request(&s, "解释灰度包", scope.clone());
    let counter = FixtureCounter::new();
    let first = ready(h.builder.build(request.clone(), &counter, None).unwrap());
    assert!(
        h.builder
            .materialize(&first)
            .unwrap()
            .facts
            .iter()
            .any(|f| f.text.contains("通用软件包"))
    );
    let seq = s.db.memory_seq().unwrap();
    scoped_rule(
        &s,
        RuleValue::Term {
            expression: "灰度包".into(),
            meaning: "本次评审材料".into(),
        },
        LearningIntent::ThisRun,
        scope.clone(),
        MeaningScope::General,
    );
    let second = ready(h.builder.build(request, &counter, None).unwrap());
    let p = h.builder.materialize(&second).unwrap();
    assert!(p.facts.iter().any(|f| f.text.contains("本次评审材料")));
    assert!(!p.facts.iter().any(|f| f.text.contains("通用软件包")));
    assert_eq!(counter.calls.load(Ordering::SeqCst), 2);
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(meaning_for_scope(&s), "通用软件包");
    h.builder.end_run(run).unwrap();
    s.memory.end_run(run).unwrap();
    s.sources.end_run(run).unwrap();
    assert!(h.builder.check(&second).is_err());
}
fn meaning_for_scope(s: &Setup) -> String {
    let lookup = s
        .memory
        .lookup_term(
            "灰度包",
            &RuleContext::default(),
            at(20),
            at(20),
            &UseScope::LongTerm,
        )
        .unwrap();
    let RuleValue::Term { meaning, .. } = &lookup.meanings[0].command.value else {
        panic!("term");
    };
    meaning.clone()
}
#[test]
fn unrelated_recipient_or_task_type_does_not_leak_preference_and_selected_rule_edit_invalidates() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let person = EntityId::new();
    s.memory
        .create_entity(
            Entity {
                id: person,
                kind: EntityKind::Person,
                name: "王主任".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let rule = scoped_rule(
        &s,
        RuleValue::Preference {
            key: "报告结构".into(),
            instruction: "成果—风险—下一步".into(),
            condition: "以后给王主任的工作报告".into(),
            task_type: Some("work_report".into()),
        },
        LearningIntent::ExplicitFuturePreference,
        UseScope::LongTerm,
        MeaningScope::Scoped {
            project: Some(s.project),
            organization: None,
            person: Some(person),
            audience: None,
        },
    );
    let h = Harness::new(&s);
    let mut r = h.request(&s, "按要求准备草稿", UseScope::LongTerm);
    r.rule_context.person = Some(person);
    r.rule_context.task_type = Some("email".into());
    let email = ready(h.builder.build(r, &FixtureCounter::new(), None).unwrap());
    assert!(h.builder.materialize(&email).unwrap().facts.is_empty());
    let mut r = h.request(&s, "按要求准备工作报告草稿", UseScope::LongTerm);
    r.rule_context.person = Some(person);
    r.rule_context.task_type = Some("work_report".into());
    let report = ready(h.builder.build(r, &FixtureCounter::new(), None).unwrap());
    assert!(
        h.builder
            .materialize(&report)
            .unwrap()
            .facts
            .iter()
            .any(|f| f.text.contains("成果—风险—下一步"))
    );
    let mut c = rule.command;
    c.operation = RunId::new();
    c.expected_revision = Some(rule.fact.claim.revision);
    c.update = RuleUpdate::Correct;
    c.known_at = at(13);
    c.enabled = false;
    let proof = common::source(
        &s.sources,
        &c.confirmation().unwrap(),
        13,
        UseScope::LongTerm,
    );
    s.memory.write_rule(c, proof).unwrap();
    assert!(h.builder.check(&report).is_err());
    assert!(h.builder.check(&email).is_ok());
}
#[test]
fn scoped_term_ambiguity_clarifies_before_metering_and_work_events_keep_actor_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    for meaning in ["评审材料", "安装程序"] {
        scoped_rule(
            &s,
            RuleValue::Term {
                expression: "灰度包".into(),
                meaning: meaning.into(),
            },
            LearningIntent::RememberDefinition,
            UseScope::LongTerm,
            MeaningScope::Scoped {
                project: Some(s.project),
                organization: None,
                person: None,
                audience: None,
            },
        );
    }
    let h = Harness::new(&s);
    let counter = FixtureCounter::new();
    assert!(matches!(
        h.builder
            .build(
                h.request(&s, "解释灰度包", UseScope::LongTerm),
                &counter,
                None
            )
            .unwrap(),
        BuildOutcome::Clarification { .. }
    ));
    assert_eq!(counter.calls.load(Ordering::SeqCst), 0);
    let r = s.source(
        "别人计划提交，尚未发送。",
        OccurrenceTime::Known { at: at(12) },
        UseScope::LongTerm,
    );
    let event = s.event(r, UseScope::LongTerm, vec![]);
    let mut request = h.request(&s, "查看这条工作记录", UseScope::LongTerm);
    request.query.work_events = vec![event.id];
    let work = ready(h.builder.build(request, &counter, None).unwrap());
    let p = h.builder.materialize(&work).unwrap();
    assert_eq!(p.work_events.len(), 1);
    assert_eq!(p.work_events[0].stage, "planned");
    assert_eq!(p.work_events[0].evidence_level, "reported");
    assert_eq!(p.work_events[0].actor, None);
    assert_eq!(p.work_events[0].verification_scope, None);
}
#[test]
fn explicit_as_known_cutoff_cannot_receive_later_unversioned_fts_text() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    deadline_fact(&s, s.project, "2026-11-20", "当时确认截止2026-11-20。");
    let future = s.source(
        "后来才收到的灯塔预算解释",
        OccurrenceTime::Known { at: at(17) },
        UseScope::LongTerm,
    );
    s.lexical
        .upsert(IndexRequest {
            operation: RunId::new(),
            document_key: "later-context".into(),
            reference: future.clone(),
            project: Some(s.project),
            catalog_ids: vec![s.project],
            use_scope: UseScope::LongTerm,
            processing_epochs: epochs(),
        })
        .unwrap();
    let h = Harness::new(&s);
    let mut r = h.request(&s, "当时的灯塔预算", UseScope::LongTerm);
    r.query.lexical.query.known_at = Some(at(12));
    r.query.known_at = at(12);
    let handle = ready(h.builder.build(r, &FixtureCounter::new(), None).unwrap());
    let p = h.builder.materialize(&handle).unwrap();
    assert_eq!(p.temporal_basis.as_ref().unwrap().known_at, at(12));
    assert!(
        p.evidence
            .iter()
            .all(|e| e.reference.source != future.source)
    );
    assert!(
        p.gaps
            .iter()
            .any(|g| g.code == "historical_unversioned_text_omitted")
    );
}
