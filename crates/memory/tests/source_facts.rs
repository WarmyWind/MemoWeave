//! Source-backed current selection contracts, not model-quality fixtures.
#[path = "common/mod.rs"]
mod common;
use common::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
fn body(evidence: EvidenceRef, value: &str, scope: UseScope) -> MemoryProposal {
    MemoryProposal {
        schema_version: 1,
        proposal_id: RunId::new(),
        kind: ProposalKind::Add,
        expected_revision: None,
        corrects: None,
        candidate: ClaimBody {
            subject: None,
            project: None,
            predicate: "note".into(),
            fields: BTreeMap::from([("value".into(), json!(value))]),
            valid: BusinessValidity::Unknown {
                reason: "explicit authored control".into(),
            },
            origin: AssertionOrigin::UserStatement,
            confirmed_by_user: true,
            confidence: None,
            verifications: vec![],
            evidence: vec![evidence.clone()],
            use_scope: scope,
        },
        witnesses: vec![FieldWitness {
            field: "value".into(),
            evidence: evidence.clone(),
            exact_quote: value.into(),
            literal_value: Some(value.into()),
        }],
        input_revisions: vec![evidence.source_revision],
        epochs: Epochs {
            policy: 1,
            deletion: 1,
        },
        producer_identity: "explicit-native-contract".into(),
    }
}
#[test]
fn only_matching_authorized_current_sources_are_selected_and_r1_never_leaks() {
    let dir = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (_db, sources, memory) = setup(dir.path(), allowed.clone());
    let a = source(&sources, "Alpha", 10, UseScope::LongTerm);
    let b = source(&sources, "Beta", 10, UseScope::LongTerm);
    let first = memory
        .confirm_user(body(a.clone(), "Alpha", UseScope::LongTerm), at(10))
        .unwrap();
    memory
        .confirm_user(body(b.clone(), "Beta", UseScope::LongTerm), at(10))
        .unwrap();
    let page = memory
        .source_facts(std::slice::from_ref(&a.source), &at(15), 64)
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].claim.revision, first.revision);
    assert!(!page.truncated);
    let run = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let temp = source(&sources, "R1", 10, run.clone());
    let r1 = memory
        .confirm_user(body(temp.clone(), "R1", run), at(10))
        .unwrap();
    assert!(
        memory
            .source_facts(&[temp.source], &at(15), 64)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(memory.current_source_fact(&r1.revision, &at(15)).is_err());
    allowed.store(false, Ordering::Release);
    assert!(
        memory
            .source_facts(&[a.source], &at(15), 64)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        memory
            .current_source_fact(&first.revision, &at(15))
            .is_err()
    );
}
#[test]
fn correction_closes_old_source_and_business_change_does_not_revive_old_values() {
    for kind in [
        ProposalKind::CorrectObservation,
        ProposalKind::BusinessChange,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (_db, sources, memory) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
        let a = source(&sources, "Alpha", 10, UseScope::LongTerm);
        let b = source(&sources, "Beta", 12, UseScope::LongTerm);
        let mut original = body(a.clone(), "Alpha", UseScope::LongTerm);
        original.candidate.valid = BusinessValidity::Known {
            from: at(10),
            until: None,
        };
        let old = memory.confirm_user(original, at(10)).unwrap();
        let mut change = body(b.clone(), "Beta", UseScope::LongTerm);
        change.kind = kind.clone();
        change.expected_revision = Some(old.revision.clone());
        change.corrects = (kind == ProposalKind::CorrectObservation).then(|| old.revision.clone());
        change.candidate.valid = BusinessValidity::Known {
            from: if kind == ProposalKind::BusinessChange {
                at(12)
            } else {
                at(10)
            },
            until: None,
        };
        let new = memory.confirm_user(change, at(12)).unwrap();
        assert!(
            memory
                .source_facts(&[a.source], &at(15), 64)
                .unwrap()
                .items
                .is_empty()
        );
        assert_eq!(
            memory.source_facts(&[b.source], &at(15), 64).unwrap().items[0]
                .claim
                .revision,
            new.revision
        );
        assert!(memory.current_source_fact(&old.revision, &at(15)).is_err());
    }
}
#[test]
fn a_future_business_revision_preserves_the_actual_current_version_until_its_effective_time() {
    let dir = tempfile::tempdir().unwrap();
    let (_db, sources, memory) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
    let a = source(&sources, "Alpha", 10, UseScope::LongTerm);
    let b = source(&sources, "Beta", 12, UseScope::LongTerm);
    let mut p = body(a.clone(), "Alpha", UseScope::LongTerm);
    p.candidate.valid = BusinessValidity::Known {
        from: at(10),
        until: None,
    };
    let old = memory.confirm_user(p, at(10)).unwrap();
    let mut p = body(b.clone(), "Beta", UseScope::LongTerm);
    p.kind = ProposalKind::BusinessChange;
    p.expected_revision = Some(old.revision.clone());
    p.candidate.valid = BusinessValidity::Known {
        from: at(25),
        until: None,
    };
    let new = memory.confirm_user(p, at(12)).unwrap();
    let page = memory
        .source_facts(std::slice::from_ref(&a.source), &at(15), 64)
        .unwrap();
    assert_eq!(page.items[0].claim.revision, old.revision);
    assert_eq!(page.items[0].head_revision, new.revision);
    assert!(memory.current_source_fact(&old.revision, &at(15)).is_ok());
    assert!(memory.current_source_fact(&new.revision, &at(15)).is_err());
    assert!(
        memory
            .source_facts(&[a.source], &at(26), 64)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(memory.current_source_fact(&new.revision, &at(26)).is_ok());
}
#[test]
fn conflicts_never_overwrite_primary_and_obsolete_targets_do_not_bridge_the_graph() {
    let dir = tempfile::tempdir().unwrap();
    let (_db, sources, memory) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
    let a = source(&sources, "Alpha", 10, UseScope::LongTerm);
    let b = source(&sources, "Beta", 12, UseScope::LongTerm);
    let c = source(&sources, "Gamma", 14, UseScope::LongTerm);
    let old = memory
        .confirm_user(body(a.clone(), "Alpha", UseScope::LongTerm), at(10))
        .unwrap();
    let mut p = body(b.clone(), "Beta", UseScope::LongTerm);
    p.kind = ProposalKind::Conflict;
    p.expected_revision = Some(old.revision.clone());
    p.candidate.confirmed_by_user = false;
    let conflict = memory.record_conflict(p, at(12)).unwrap();
    assert_eq!(
        memory
            .source_facts(std::slice::from_ref(&b.source), &at(13), 64)
            .unwrap()
            .items[0]
            .claim
            .revision,
        conflict.revision
    );
    assert_eq!(
        memory
            .head_revision(old.revision.entity_id, &UseScope::LongTerm)
            .unwrap(),
        old.revision
    );
    let mut p = body(c, "Gamma", UseScope::LongTerm);
    p.kind = ProposalKind::CorrectObservation;
    p.expected_revision = Some(old.revision.clone());
    p.corrects = Some(old.revision);
    memory.confirm_user(p, at(14)).unwrap();
    assert!(
        memory
            .source_facts(&[b.source], &at(15), 64)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        memory
            .current_source_fact(&conflict.revision, &at(15))
            .is_err()
    );
}
#[test]
fn invalid_limits_are_closed_and_a_bounded_page_is_explicitly_partial() {
    let dir = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(dir.path(), Arc::new(AtomicBool::new(true)));
    let a = source(&sources, "Alpha", 10, UseScope::LongTerm);
    for _ in 0..3 {
        memory
            .confirm_user(body(a.clone(), "Alpha", UseScope::LongTerm), at(10))
            .unwrap();
    }
    let seq = db.memory_seq().unwrap();
    let page = memory
        .source_facts(std::slice::from_ref(&a.source), &at(15), 2)
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.truncated);
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert!(memory.source_facts(&[], &at(15), 2).is_err());
    assert!(
        memory
            .source_facts(std::slice::from_ref(&a.source), &at(15), 0)
            .is_err()
    );
    assert!(
        memory
            .source_facts(std::slice::from_ref(&a.source), &at(15), 129)
            .is_err()
    );
    assert!(
        memory
            .source_facts(&vec![a.source; 101], &at(15), 64)
            .is_err()
    );
}
