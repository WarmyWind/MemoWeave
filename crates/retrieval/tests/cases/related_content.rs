//! Real encrypted stores and public native records; not model-quality or OS acceptance.
use super::*;
use memoweave_retrieval::related_content::{
    ProcessingEvidence, ProcessingKey, ProcessingState as RelatedState, RelatedContentReader,
    SupplementalSource,
};

fn reader(s: &Setup) -> Arc<RelatedContentReader> {
    RelatedContentReader::new(s.sources.clone(), s.memory.clone(), s.tasks.clone())
}

#[test]
fn related_task_scope_uses_actual_adopted_task_sources_without_falling_back_to_other_project_facts()
{
    use memoweave_understanding::{association::CatalogSnapshot, extraction::*};
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let user = EntityId::new();
    let speaker = EntityId::new();
    for (id, name) in [(user, "测试执行人"), (speaker, "测试指派人")] {
        s.memory
            .create_entity(
                Entity {
                    id,
                    kind: EntityKind::Person,
                    name: name.into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                epochs(),
            )
            .unwrap();
    }
    let scope = UseScope::LongTerm;
    let text = "你负责核对灯塔预算，11月20日前完成。";
    let primary = common::source(&s.sources, text, 13, scope.clone());
    let proof = common::source(
        &s.sources,
        "当前项目为灯塔；说话人与听者均为明确的测试角色，不是实际用户任务。",
        13,
        scope.clone(),
    );
    let request = ExtractionRequest {
        operation_id: JobId::new(),
        primary: primary.clone(),
        use_scope: scope.clone(),
        context: ExtractionContext {
            current_user: user,
            speaker: Some(speaker),
            listener: Some(user),
            current_project: Some(s.project),
            catalog_ids: vec![user, speaker, s.project],
            context_evidence: vec![proof],
            existing_tasks: vec![],
        },
    };
    let catalog = CatalogSnapshot::read(&s.memory, &request.context.catalog_ids).unwrap();
    let source = s.sources.current(&primary.source, &scope).unwrap();
    let raw = RawExtraction {
        intent: ExtractionIntent::Assignment,
        tasks: vec![RawTaskMention {
            quote: text.into(),
            goal_quote: "核对灯塔预算".into(),
            assignee_quote: "你".into(),
            due_quote: "11月20日前".into(),
            condition_quote: String::new(),
            recipient_quote: String::new(),
            project_quote: "灯塔".into(),
            requirements_quote: String::new(),
        }],
    };
    let proposals = validate_extraction(&request, &source, text, raw, &catalog).unwrap();
    let adopted = s
        .tasks
        .adopt(memoweave_tasks::assignment::AssignmentBatch {
            operation: RunId::new(),
            current_user: user,
            change_binding: None,
            extraction: ExtractionResult {
                operation_id: request.operation_id,
                model_identity: "controlled-extraction-contract-not-LLM-quality".into(),
                input: primary.clone(),
                proposals,
                catalog_revisions: catalog.revisions(),
                processing_epochs: epochs(),
                use_scope: scope,
            },
        })
        .unwrap();
    let task = adopted.items[0].task_id.unwrap();
    let r = reader(&s);
    let mut query = s.query(UseScope::LongTerm);
    query.known_at = Some(at(20));
    let (bound, truncated) = r.sources_in_scope(&query, Some(task)).unwrap();
    assert!(!truncated);
    assert!(bound.contains(&primary.source));
    query.project_hint = Some(EntityId::new());
    assert!(r.sources_in_scope(&query, Some(task)).unwrap().0.is_empty());
}
fn processing(e: &EvidenceRef, state: RelatedState) -> ProcessingEvidence {
    ProcessingEvidence {
        key: ProcessingKey {
            batch: RunId::new(),
            item: RunId::new(),
        },
        source: e.source.clone(),
        source_revision: Some(e.source_revision.clone()),
        state,
        phase: "reading".into(),
    }
}

#[test]
fn related_context_separates_actual_sources_from_processing_and_terminal_gaps_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    let evidence = s.source(
        "明确的提供方测试原话，不表示真实工作已完成。",
        OccurrenceTime::Known { at: at(10) },
        scope.clone(),
    );
    let r = reader(&s);
    let mut query = s.query(scope.clone());
    query.project_hint = None;
    let input = SupplementalSource {
        source: evidence.source.clone(),
        revision: evidence.source_revision.clone(),
        use_scope: scope,
    };
    let items = [
        RelatedState::Completed,
        RelatedState::Running,
        RelatedState::WaitingModel,
        RelatedState::Failed,
        RelatedState::Cancelled,
        RelatedState::TimedOut,
    ]
    .map(|state| processing(&evidence, state));
    let before = s.db.memory_seq().unwrap();
    let snapshot = r
        .snapshot(
            &query,
            std::slice::from_ref(&evidence),
            &[input],
            &items,
            true,
        )
        .unwrap();
    assert_eq!(snapshot.used.len(), 1);
    assert_eq!(snapshot.supplemental.len(), 1);
    assert_eq!(snapshot.ready.len(), 1);
    assert_eq!(snapshot.processing.len(), 2);
    assert_eq!(snapshot.unavailable.len(), 3);
    assert!(!snapshot.automatic_wait);
    for code in [
        "related_processing_not_ready",
        "related_model_unavailable",
        "related_processing_failed",
        "related_processing_cancelled",
        "related_wait_timed_out",
        "related_coverage_incomplete",
    ] {
        assert!(snapshot.gaps.iter().any(|g| g.code == code), "{code}")
    }
    assert_eq!(s.db.memory_seq().unwrap(), before);
    // A terminal source can still leave independently checked existing material usable.
    assert!(
        snapshot
            .used
            .iter()
            .all(|e| s.sources.resolve(e, &UseScope::LongTerm).is_ok())
    );
}

#[test]
fn related_same_display_name_in_other_native_project_and_unknown_task_cannot_widen_scope() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let other = EntityId::new();
    s.memory
        .create_entity(
            Entity {
                id: other,
                kind: EntityKind::Project,
                name: "另一个明确软件测试项目".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let mut files = vec![];
    for (project, date) in [(s.project, "2026-11-20"), (other, "2026-11-23")] {
        let original = format!("测试来源到期日 {date}；不是实际工作记录。");
        let file = s.source(
            &original,
            OccurrenceTime::Known { at: at(10) },
            UseScope::LongTerm,
        );
        let statement = format!("用户明确确认本测试项目引用该资料，测试截止 {date}。");
        let confirmation = common::source(&s.sources, &statement, 10, UseScope::LongTerm);
        let mut p = common::proposal(confirmation, &statement, date, 10, UseScope::LongTerm);
        p.candidate.project = Some(project);
        p.candidate.evidence.push(file.clone());
        p.input_revisions.push(file.source_revision.clone());
        s.memory.confirm_user(p, at(10)).unwrap();
        files.push(file);
    }
    assert_eq!(
        s.sources
            .current(&files[0].source, &UseScope::LongTerm)
            .unwrap()
            .display_name,
        s.sources
            .current(&files[1].source, &UseScope::LongTerm)
            .unwrap()
            .display_name
    );
    let r = reader(&s);
    let mut q = s.query(UseScope::LongTerm);
    q.known_at = Some(at(20));
    let (first, truncated) = r.sources_in_scope(&q, None).unwrap();
    assert!(!truncated);
    assert!(first.contains(&files[0].source));
    assert!(!first.contains(&files[1].source));
    q.project_hint = Some(other);
    let (second, _) = r.sources_in_scope(&q, None).unwrap();
    assert!(second.contains(&files[1].source));
    assert!(!second.contains(&files[0].source));
    let (unknown_task, _) = r.sources_in_scope(&q, Some(EntityId::new())).unwrap();
    assert!(unknown_task.is_empty());
    s.allowed.store(false, Ordering::SeqCst);
    let (denied, _) = r.sources_in_scope(&q, None).unwrap();
    assert!(denied.is_empty());
}

#[test]
fn related_revision_and_actual_source_revocation_fail_closed_and_partial_cannot_become_complete() {
    use memoweave_ingestion::batch_jobs::BatchItemState;
    use memoweave_memory::import_jobs::MemoryJobState;
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let evidence = s.source(
        "实际保存的测试原话",
        OccurrenceTime::Known { at: at(10) },
        UseScope::LongTerm,
    );
    let r = reader(&s);
    let query = s.query(UseScope::LongTerm);
    let mut forged = processing(&evidence, RelatedState::Completed);
    forged.source_revision.as_mut().unwrap().number += 1;
    let changed = r.snapshot(&query, &[], &[], &[forged], false).unwrap();
    assert!(changed.ready.is_empty());
    assert_eq!(changed.unavailable[0].state, RelatedState::Unavailable);
    let (partial, phase) = RelatedState::from_native(
        BatchItemState::Partial,
        false,
        true,
        Some(MemoryJobState::Completed),
    );
    assert_eq!(partial, RelatedState::Partial);
    assert_eq!(phase, "memory");
    assert!(!partial.ready() && !partial.can_wait());
    let (cancelled, _) = RelatedState::from_native(
        BatchItemState::Parsed,
        true,
        true,
        Some(MemoryJobState::Completed),
    );
    assert_eq!(cancelled, RelatedState::Cancelled);
    s.allowed.store(false, Ordering::SeqCst);
    assert!(r.snapshot(&query, &[evidence], &[], &[], false).is_err());
}
