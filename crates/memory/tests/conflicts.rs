mod common;
use common::*;
use memoweave_domain::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[test]
fn independent_conflict_replay_resolution_and_history_do_not_move_or_downgrade_confirmed_head() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_, sources, repo) = setup(temp.path(), allowed.clone());
    let scope = UseScope::LongTerm;
    let text = "确认截止2026-11-20";
    let ev = source(&sources, text, 10, scope.clone());
    let first = repo
        .confirm_user(proposal(ev, text, "2026-11-20", 10, scope.clone()), at(10))
        .unwrap();
    let text = "另有材料记载截止2026-11-25";
    let ev = source(&sources, text, 11, scope.clone());
    let mut conflict = proposal(ev, text, "2026-11-25", 11, scope.clone());
    conflict.kind = ProposalKind::Conflict;
    conflict.expected_revision = Some(first.revision.clone());
    let recorded = repo.record_conflict(conflict.clone(), at(11)).unwrap();
    assert!(!recorded.body.confirmed_by_user);
    assert_ne!(recorded.revision.entity_id, first.revision.entity_id);
    assert_eq!(
        repo.head_revision(first.revision.entity_id, &scope)
            .unwrap(),
        first.revision
    );
    for _ in 0..10 {
        assert_eq!(
            repo.record_conflict(conflict.clone(), at(12))
                .unwrap()
                .revision,
            recorded.revision
        );
    }
    assert_eq!(deadline(&repo, 12, 12), "2026-11-20");
    let groups = repo.snapshot_claims(&query(12, 12, scope.clone())).unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].primary, first.revision);
    assert_eq!(groups[0].conflicts, vec![recorded.revision.clone()]);
    let confirmation = source(
        &sources,
        &MemoryRepository::conflict_resolution_confirmation(&recorded.revision),
        13,
        scope.clone(),
    );
    repo.resolve_conflict(
        &recorded.revision,
        &confirmation,
        &scope,
        at(13),
        Epochs {
            policy: 1,
            deletion: 1,
        },
    )
    .unwrap();
    assert_eq!(
        repo.snapshot_claims(&query(12, 12, scope.clone())).unwrap()[0]
            .conflicts
            .len(),
        1
    );
    assert!(
        repo.snapshot_claims(&query(14, 14, scope.clone())).unwrap()[0]
            .conflicts
            .is_empty()
    );
    assert_eq!(deadline(&repo, 14, 14), "2026-11-20");
    allowed.store(false, Ordering::SeqCst);
    assert!(repo.read_fact(&recorded.revision, &scope, true).is_err());
}
#[test]
fn validated_model_conflict_cannot_gain_user_confirmation_or_override_protected_fields() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let scope = UseScope::LongTerm;
    let text = "确认截止2026-11-20";
    let ev = source(&sources, text, 10, scope.clone());
    let first = repo
        .confirm_user(proposal(ev, text, "2026-11-20", 10, scope.clone()), at(10))
        .unwrap();
    let text = "另一材料截止2026-11-25";
    let ev = source(&sources, text, 11, scope.clone());
    let mut p = proposal(ev, text, "2026-11-25", 11, scope.clone());
    p.candidate.origin = AssertionOrigin::ModelSuggestion;
    p.candidate.confirmed_by_user = false;
    p.producer_identity = "controlled-model-port-not-real-inference".into();
    p.expected_revision = Some(first.revision.clone());
    p.kind = ProposalKind::Conflict;
    let c = repo
        .submit_model(
            p.clone(),
            "controlled-model-port-not-real-inference",
            at(12),
        )
        .unwrap();
    assert_eq!(deadline(&repo, 12, 12), "2026-11-20");
    assert!(!c.field_states["deadline"].confirmed_by_user);
    assert!(repo.record_conflict(p, at(12)).is_err());
}
