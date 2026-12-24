use memoweave_domain::ports::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
mod common;
use common::*;
#[test]
fn temporal_selection_captures_current_head_and_refuses_a_change_before_materialization() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let text = "原定截止2026-11-20";
        let ev = source(&sources, text, 10, scope.clone());
        let first = repo
            .confirm_user(proposal(ev, text, "2026-11-20", 10, scope.clone()), at(10))
            .unwrap();
        let selected = repo.snapshot_claims(&query(12, 12, scope.clone())).unwrap();
        assert_eq!(selected[0].head_revision, first.revision);
        let text = "13日改期为2026-11-23截止";
        let ev = source(&sources, text, 13, scope.clone());
        let mut change = proposal(ev, text, "2026-11-23", 13, scope.clone());
        change.expected_revision = Some(first.revision.clone());
        change.kind = ProposalKind::BusinessChange;
        repo.confirm_user(change, at(13)).unwrap();
        assert!(matches!(
            repo.read_selected_fact(
                &selected[0].primary,
                &selected[0].head_revision,
                &scope,
                true
            ),
            Err(MemoryError::Conflict)
        ));
        let historical = repo.snapshot_claims(&query(12, 12, scope.clone())).unwrap();
        assert_eq!(historical[0].primary, first.revision);
        assert_eq!(
            repo.read_selected_fact(
                &historical[0].primary,
                &historical[0].head_revision,
                &scope,
                true
            )
            .unwrap()
            .claim
            .body
            .fields["deadline"],
            "2026-11-20"
        );
    }
}

#[test]
fn business_change_correction_and_as_known_queries_have_distinct_projections() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let text = "最初确认截止2026-11-20";
    let evidence = source(&sources, text, 10, UseScope::LongTerm);
    let first = repo
        .confirm_user(
            proposal(evidence.clone(), text, "2026-11-20", 10, UseScope::LongTerm),
            at(10),
        )
        .unwrap();
    let text = "13日真实改期为2026-11-23";
    let second_source = source(&sources, text, 13, UseScope::LongTerm);
    let mut change = proposal(
        second_source.clone(),
        text,
        "2026-11-23",
        13,
        UseScope::LongTerm,
    );
    change.kind = ProposalKind::BusinessChange;
    change.expected_revision = Some(first.revision.clone());
    let second = repo.confirm_user(change, at(13)).unwrap();
    assert_eq!(deadline(&repo, 11, 14), "2026-11-20");
    assert_eq!(deadline(&repo, 14, 14), "2026-11-23");
    assert_eq!(deadline(&repo, 14, 12), "2026-11-20");
    let text = "15日纠正10日的误听：原来是2026-11-21";
    let correction_source = source(&sources, text, 15, UseScope::LongTerm);
    let mut correction = proposal(
        correction_source,
        text,
        "2026-11-21",
        10,
        UseScope::LongTerm,
    );
    correction.kind = ProposalKind::CorrectObservation;
    correction.expected_revision = Some(second.revision.clone());
    correction.corrects = Some(first.revision.clone());
    let corrected = repo.confirm_user(correction.clone(), at(15)).unwrap();
    assert_eq!(deadline(&repo, 11, 14), "2026-11-20");
    assert_eq!(deadline(&repo, 11, 15), "2026-11-21");
    assert_eq!(deadline(&repo, 14, 16), "2026-11-23");
    assert_eq!(
        repo.query(&query(14, 16, UseScope::LongTerm)).unwrap()[0].head_revision,
        corrected.revision
    );
    assert_eq!(
        repo.confirm_user(correction, at(15)).unwrap().revision,
        corrected.revision
    );
    assert_eq!(
        repo.dependent_claims(&evidence.source).unwrap(),
        vec![first.revision.entity_id]
    );
    // Losing the active revision's source must not resurrect the old deadline.
    sources
        .set_lifecycle(&second_source.source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(
        repo.query(&query(14, 16, UseScope::LongTerm))
            .unwrap()
            .is_empty()
    );
    assert_eq!(deadline(&repo, 11, 16), "2026-11-21");
    let receipts = db
        .read_view()
        .query(|c| {
            c.query_map(
                "SELECT result_json FROM sto_commands WHERE owner='MEM'",
                [],
                |r| r.get::<_, String>(0),
            )
        })
        .unwrap();
    assert!(
        receipts
            .iter()
            .all(|raw| !raw.contains("2026-11-20") && !raw.contains("deadline"))
    );
}

#[test]
fn same_names_scopes_redirects_and_split_history_preserve_entity_ids() {
    let temp = tempfile::tempdir().unwrap();
    let (_, _, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let a = EntityId::new();
    let b = EntityId::new();
    let epochs = Epochs {
        policy: 1,
        deletion: 1,
    };
    let person = |project| Entity {
        id: EntityId::new(),
        kind: EntityKind::Person,
        name: "王主任".into(),
        scope_project: Some(project),
        aliases: vec!["老王".into()],
        redirected_to: None,
    };
    let one = repo.create_entity(person(a), epochs.clone()).unwrap();
    let two = repo.create_entity(person(a), epochs.clone()).unwrap();
    let other = repo.create_entity(person(b), epochs.clone()).unwrap();
    assert_eq!(repo.find_entities("王主任", Some(a)).unwrap().len(), 2);
    assert_eq!(
        repo.find_entities("老王", Some(b)).unwrap()[0].entity.id,
        other.entity.id
    );
    let merged = repo
        .merge_entities(&one.revision, two.entity.id, epochs.clone())
        .unwrap();
    assert_eq!(
        repo.resolve_entity(one.entity.id).unwrap().entity.id,
        two.entity.id
    );
    assert_eq!(repo.find_entities("王主任", Some(a)).unwrap().len(), 1);
    assert!(
        repo.merge_entities(&two.revision, one.entity.id, epochs.clone())
            .is_err()
    );
    assert!(repo.split_entity(&one.revision, epochs.clone()).is_err());
    let split = repo.split_entity(&merged.revision, epochs).unwrap();
    assert_eq!(split.entity.id, one.entity.id);
    assert_eq!(repo.find_entities("老王", Some(a)).unwrap().len(), 2);
}

#[test]
fn historical_views_keep_current_permissions_and_run_only_facts_do_not_persist() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources, repo) = setup(temp.path(), allowed.clone());
    let text = "截止2026-11-20";
    let ev = source(&sources, text, 10, UseScope::LongTerm);
    repo.confirm_user(
        proposal(ev, text, "2026-11-20", 10, UseScope::LongTerm),
        at(10),
    )
    .unwrap();
    allowed.store(false, Ordering::SeqCst);
    assert!(
        repo.query(&query(11, 11, UseScope::LongTerm))
            .unwrap()
            .is_empty()
    );
    allowed.store(true, Ordering::SeqCst);
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let ev = source(&sources, text, 12, scope.clone());
    repo.confirm_user(proposal(ev, text, "2026-11-20", 12, scope.clone()), at(12))
        .unwrap();
    assert_eq!(repo.query(&query(13, 13, scope.clone())).unwrap().len(), 1);
    assert_eq!(
        db.read_view()
            .query(
                |c| c.query_row("SELECT count(*) FROM mem_claim_revisions", [], |r| r
                    .get::<_, u32>(0))
            )
            .unwrap(),
        1
    );
    assert_eq!(repo.end_run(run).unwrap(), 1);
    sources.end_run(run).unwrap();
    assert!(repo.query(&query(13, 13, scope)).unwrap().is_empty());
}

#[test]
fn lifecycle_port_invalidates_immediately_and_keeps_unfinished_delete_pending() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources, repo) = setup(temp.path(), allowed.clone());
    let text = "截止2026-11-20";
    let ev = source(&sources, text, 10, UseScope::LongTerm);
    repo.confirm_user(
        proposal(ev.clone(), text, "2026-11-20", 10, UseScope::LongTerm),
        at(10),
    )
    .unwrap();
    let request = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        artifacts: LifecycleArtifacts::AllArtifacts,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![ev.source.clone()],
            purpose: "user-delete".into(),
        },
        targets: vec![ev.source.clone()],
    };
    let mut binary = request.clone();
    binary.artifacts = LifecycleArtifacts::BinaryOnly;
    let before = db.memory_seq().unwrap();
    assert_eq!(
        repo.apply(&binary).unwrap_err().code,
        ErrorCode::Unsupported
    );
    assert_eq!(db.memory_seq().unwrap(), before);
    assert_eq!(
        repo.query(&query(11, 11, UseScope::LongTerm))
            .unwrap()
            .len(),
        1
    );
    assert!(!repo.capabilities().cleanup);
    let receipt = repo.apply(&request).unwrap();
    assert!(!receipt.complete);
    assert_eq!(receipt.remaining, 1);
    assert!(
        repo.query(&query(11, 11, UseScope::LongTerm))
            .unwrap()
            .is_empty()
    );
    let seq = db.memory_seq().unwrap();
    repo.apply(&request).unwrap();
    assert_eq!(db.memory_seq().unwrap(), seq);
    let mut outside = request.clone();
    outside.operation_id = RunId::new();
    outside.scope.allowed_sources.clear();
    assert!(repo.apply(&outside).is_err());
    drop(repo);
    drop(sources);
    drop(db);
    let (_, _, repo) = setup(temp.path(), allowed);
    assert!(
        repo.query(&query(11, 11, UseScope::LongTerm))
            .unwrap()
            .is_empty()
    );
}
