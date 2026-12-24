use super::*;
fn change(s: &Setup, id: EntityId, action: TaskUserAction) -> TaskCommandReceipt {
    let scope = UseScope::LongTerm;
    let intent = TaskUserIntent {
        operation: RunId::new(),
        actor: s.user,
        task: s.repo.task(id, &scope).unwrap().task.revision.clone(),
        use_scope: scope.clone(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        action,
    };
    let confirmation = common::source(&s.sources, &task_command_confirmation(&intent), 14, scope);
    s.repo
        .command(
            TaskUserCommand {
                intent,
                confirmation,
            },
            Arc::new(|_| true),
        )
        .unwrap()
}
#[test]
fn actual_task_provider_selects_then_pending_then_started_and_current_cancelled() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = s
        .repo
        .adopt(s.batch(
            "请你核对灯塔预算。",
            "",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    let first = s.repo.task(id, &scope).unwrap();
    assert_eq!(first.recorded_at, Some(common::at(13)));
    assert!(
        s.repo
            .snapshot_revisions(&scope, Some(&common::at(12)))
            .unwrap()
            .revisions
            .is_empty()
    );
    *s.clock.lock().unwrap() = common::at(14);
    let started = change(&s, id, TaskUserAction::Start);
    *s.clock.lock().unwrap() = common::at(15);
    change(&s, id, TaskUserAction::Cancel);
    for (known, expected) in [
        (13, TaskState::Pending),
        (14, TaskState::InProgress),
        (15, TaskState::Cancelled),
    ] {
        let snapshot = s
            .repo
            .snapshot_revisions(&scope, Some(&common::at(known)))
            .unwrap();
        assert_eq!(snapshot.revisions.len(), 1);
        assert!(snapshot.unknown_knowledge_time.is_empty());
        assert_eq!(
            s.repo
                .read_snapshot_revision(&snapshot.revisions[0], &scope, true)
                .unwrap()
                .task
                .state,
            expected
        );
    }
    assert_eq!(
        s.repo
            .read_snapshot_revision(&started.task, &scope, true)
            .unwrap()
            .task
            .state,
        TaskState::InProgress
    );
    let current = s.repo.snapshot_revisions(&scope, None).unwrap();
    assert_eq!(
        s.repo
            .read_snapshot_revision(&current.revisions[0], &scope, false)
            .unwrap()
            .task
            .state,
        TaskState::Cancelled
    );
    // Actual RET consumes TSK's public port, no queries of TSK-owned tables.
    let fts = Arc::new(memoweave_retrieval::FulltextIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let ret = memoweave_retrieval::hybrid::HybridSearch::new(
        s.sources.clone(),
        s.memory.clone(),
        s.repo.clone(),
        s.outcomes.clone(),
        fts,
        None,
        Arc::new(|_| true),
    );
    let query = memoweave_retrieval::hybrid::HybridQuery {
        operation_use_scope: None,
        input_use_scope: None,
        lexical: memoweave_retrieval::FulltextQuery {
            query: memoweave_retrieval::QuerySpec {
                schema_version: 1,
                query_id: RunId::new(),
                revision: 1,
                text: "当时灯塔预算".into(),
                event_refs: vec![],
                project_hint: Some(s.project),
                period: None,
                known_at: Some(common::at(13)),
                use_scope: scope.clone(),
            },
            processing_epochs: Epochs {
                policy: 1,
                deletion: 1,
            },
            limit: 10,
        },
        valid_at: common::at(13),
        known_at: common::at(13),
        task_ids: vec![id],
        object_ids: vec![],
        work_events: vec![],
        relation_hops: 0,
        query_source: None,
        ephemeral_query: false,
    };
    let result = ret.search(&query, None).unwrap();
    assert_eq!(result.tasks.len(), 1);
    assert_eq!(result.tasks[0].task.state, TaskState::Pending);
    s.sources
        .set_lifecycle(&first.task.sources[0].source, SourceLifecycle::Excluded)
        .unwrap();
    assert!(ret.check_result(&query, &result).is_err());
    assert!(
        s.repo
            .read_snapshot_revision(&first.task.revision, &scope, true)
            .is_err()
    );
}

#[test]
fn legacy_task_without_knowledge_timestamp_is_reported_as_unknown_not_current_history() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = s
        .repo
        .adopt(s.batch(
            "请你核对灯塔预算。",
            "",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    let mut legacy = serde_json::to_value(s.repo.task(id, &scope).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("recorded_at");
    let raw = legacy.to_string();
    s.db.module_writer("TSK")
        .unwrap()
        .command(
            &CommandSpec {
                idempotency_key: "test:legacy-task-knowledge".into(),
                input_hash: "a".repeat(64),
                epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                compare_and_swap: vec![],
            },
            || Ok(()),
            |tx| {
                tx.execute(
                    "UPDATE tsk_tasks SET current_json=?1 WHERE task_id=?2",
                    rusqlite::params![raw, id.to_string()],
                )?;
                tx.execute(
                    "UPDATE tsk_task_history SET record_json=?1 WHERE task_id=?2",
                    rusqlite::params![raw, id.to_string()],
                )?;
                Ok(serde_json::json!({}))
            },
        )
        .unwrap();
    let old = s
        .repo
        .snapshot_revisions(&scope, Some(&common::at(20)))
        .unwrap();
    assert!(old.revisions.is_empty());
    assert_eq!(old.unknown_knowledge_time, vec![id]);
    assert_eq!(
        s.repo
            .snapshot_revisions(&scope, None)
            .unwrap()
            .revisions
            .len(),
        1
    );
}
#[test]
fn real_context_package_tracks_task_revision_changes_inside_its_lifetime() {
    use memoweave_model_gateway::{InferenceError, ModelJobPermit, TextTokenCounter, TokenCount};
    use memoweave_retrieval::{context_builder::*, *};
    use memoweave_understanding::context::*;
    struct Counter;
    impl TextTokenCounter for Counter {
        fn count(
            &self,
            text: &str,
            _: ModelJobPermit,
        ) -> std::result::Result<TokenCount, InferenceError> {
            Ok(TokenCount {
                tokens: 1,
                utf8_bytes: text.len() as u32,
                tokenizer_identity: "fixture-not-real-meter".into(),
                text_sha256: "a".repeat(64),
            })
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path(), Arc::new(|_| true));
    let scope = UseScope::LongTerm;
    let id = s
        .repo
        .adopt(s.batch(
            "请你核对灯塔预算。",
            "",
            ExtractionIntent::Assignment,
            scope.clone(),
        ))
        .unwrap()
        .items[0]
        .task_id
        .unwrap();
    let state = Arc::new(std::sync::Mutex::new(ContextState {
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        foreground_generation: 1,
        memory_seq: s.db.memory_seq().unwrap(),
        now: common::at(13),
    }));
    let state_clock = state.clone();
    let boot = BootId::new();
    let tracker = Arc::new(ContextTracker::new(
        s.sources.clone(),
        s.memory.clone(),
        Arc::new(move || ContextInstant {
            boot,
            monotonic_ms: 1000,
            wall: state_clock.lock().unwrap().now.clone(),
        }),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let fts = Arc::new(FulltextIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let hybrid = Arc::new(memoweave_retrieval::hybrid::HybridSearch::new(
        s.sources.clone(),
        s.memory.clone(),
        s.repo.clone(),
        s.outcomes.clone(),
        fts,
        None,
        Arc::new(|_| true),
    ));
    let authority = state.clone();
    let builder = ContextBuilder::new(
        s.sources.clone(),
        s.memory.clone(),
        hybrid,
        tracker,
        Arc::new(move || authority.lock().unwrap().clone()),
        Arc::new(|_| true),
    );
    let text = "核对灯塔预算";
    let question = common::source(&s.sources, text, 13, scope.clone());
    let request = BuildRequest {
        selected_inputs: vec![],
        query: memoweave_retrieval::hybrid::HybridQuery {
            operation_use_scope: None,
            input_use_scope: None,
            lexical: FulltextQuery {
                query: QuerySpec {
                    schema_version: 1,
                    query_id: RunId::new(),
                    revision: 1,
                    text: text.into(),
                    event_refs: vec![],
                    project_hint: Some(s.project),
                    period: None,
                    known_at: None,
                    use_scope: scope.clone(),
                },
                processing_epochs: Epochs {
                    policy: 1,
                    deletion: 1,
                },
                limit: 10,
            },
            valid_at: common::at(13),
            known_at: common::at(13),
            task_ids: vec![id],
            object_ids: vec![],
            work_events: vec![],
            relation_hops: 0,
            query_source: None,
            ephemeral_query: false,
        },
        question,
        question_scope: scope.clone(),
        operation_scope: scope.clone(),
        current_context: None,
        rule_context: memoweave_memory::RuleContext::default(),
        token_budget: 10000,
    };
    let BuildOutcome::Ready(handle) = builder.build(request, &Counter, None).unwrap() else {
        panic!("ready task context");
    };
    let package = builder.materialize(&handle).unwrap();
    assert!(package.facts.iter().any(|f| f.revision.entity_id == id));
    let mut now = common::at(13);
    now.utc += chrono::Duration::seconds(5);
    *s.clock.lock().unwrap() = now.clone();
    state.lock().unwrap().now = now;
    let intent = TaskUserIntent {
        operation: RunId::new(),
        actor: s.user,
        task: s.repo.task(id, &scope).unwrap().task.revision.clone(),
        use_scope: scope.clone(),
        processing_epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        action: TaskUserAction::Start,
    };
    let confirmation = common::source(
        &s.sources,
        &task_command_confirmation(&intent),
        13,
        scope.clone(),
    );
    s.repo
        .command(
            TaskUserCommand {
                intent,
                confirmation,
            },
            Arc::new(|_| true),
        )
        .unwrap();
    assert!(state.lock().unwrap().now.utc < package.expires_at.utc);
    assert!(
        package
            .evidence
            .iter()
            .all(|e| s.sources.resolve(&e.reference, &scope).is_ok())
    );
    assert!(builder.check(&handle).is_err());
}
