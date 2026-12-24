use memoweave_domain::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, atomic::AtomicBool};
mod common;
use common::*;

fn model(mut proposal: MemoryProposal) -> MemoryProposal {
    proposal.candidate.origin = AssertionOrigin::ModelSuggestion;
    proposal.candidate.confirmed_by_user = false;
    proposal.producer_identity = "test-local-model".into();
    proposal
}

#[test]
fn ten_old_extractions_cannot_overwrite_an_explicit_confirmation_but_a_new_change_can() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let text = "确认截止2026-11-20";
    let ev = source(&sources, text, 10, UseScope::LongTerm);
    let original = repo
        .confirm_user(
            proposal(ev, text, "2026-11-20", 10, UseScope::LongTerm),
            at(10),
        )
        .unwrap();
    let text = "截止2026-11-21";
    let ev = source(&sources, text, 10, UseScope::LongTerm);
    let mut old = model(proposal(ev, text, "2026-11-21", 10, UseScope::LongTerm));
    old.kind = ProposalKind::CorrectObservation;
    old.expected_revision = Some(original.revision.clone());
    for _ in 0..10 {
        old.proposal_id = RunId::new();
        assert!(matches!(
            repo.submit_model(old.clone(), "test-local-model", at(12)),
            Err(MemoryError::ReviewRequired)
        ));
    }
    assert_eq!(deadline(&repo, 12, 12), "2026-11-20");
    let text = "要求在13日改为2026-11-23截止";
    let ev = source(&sources, text, 13, UseScope::LongTerm);
    let mut changed = model(proposal(ev, text, "2026-11-23", 13, UseScope::LongTerm));
    changed.kind = ProposalKind::BusinessChange;
    changed.expected_revision = Some(original.revision.clone());
    let accepted = repo
        .submit_model(changed.clone(), "test-local-model", at(13))
        .unwrap();
    assert_eq!(
        repo.submit_model(changed.clone(), "test-local-model", at(14))
            .unwrap()
            .revision,
        accepted.revision
    );
    assert_eq!(deadline(&repo, 14, 14), "2026-11-23");
    assert!(!accepted.field_states["deadline"].confirmed_by_user);
    let mut concurrent = changed;
    concurrent.proposal_id = RunId::new();
    assert!(matches!(
        repo.submit_model(concurrent, "test-local-model", at(13)),
        Err(MemoryError::Conflict)
    ));
    assert_eq!(deadline(&repo, 11, 14), "2026-11-20");
}

#[test]
fn adding_the_same_model_proposal_twice_commits_one_revision() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let text = "明确截止2026-11-20";
    let ev = source(&sources, text, 10, UseScope::LongTerm);
    let p = model(proposal(ev, text, "2026-11-20", 10, UseScope::LongTerm));
    let first = repo
        .submit_model(p.clone(), "test-local-model", at(10))
        .unwrap();
    let sequence = db.memory_seq().unwrap();
    let second = repo
        .submit_model(p.clone(), "test-local-model", at(11))
        .unwrap();
    assert_eq!(first.revision, second.revision);
    assert_eq!(db.memory_seq().unwrap(), sequence);
    let mut changed = p;
    changed
        .candidate
        .fields
        .insert("deadline".into(), json!("2026-11-21"));
    assert!(matches!(
        repo.submit_model(changed, "test-local-model", at(11)),
        Err(MemoryError::Conflict)
    ));
}

#[test]
fn existing_but_unrelated_spans_and_negated_or_draft_completion_are_not_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    for text in [
        "这份文档讨论预算核对，没有写出具体金额。",
        "日期2026-11-20只是文档版本日期。",
        "已生成草稿，尚未提交。",
        "计划明天完成核对。",
        "不是让你负责，只是举例。",
    ] {
        let ev = source(&sources, text, 10, UseScope::LongTerm);
        let mut p = model(proposal(ev, text, "2026-11-20", 10, UseScope::LongTerm));
        let (field, value, raw) = if text.contains("金额") {
            ("amount", json!(120000), "120000")
        } else if text.contains("版本") {
            ("deadline", json!("2026-11-20"), "2026-11-20")
        } else if text.contains("举例") {
            ("is_assignment", json!(true), "负责")
        } else {
            ("completed", json!(true), "完成")
        };
        p.candidate.fields = BTreeMap::from([(field.into(), value)]);
        p.witnesses[0].field = field.into();
        p.witnesses[0].literal_value = Some(raw.into());
        assert!(
            matches!(
                repo.submit_model(p, "test-local-model", at(10)),
                Err(MemoryError::Unsupported(_))
            ),
            "{text}"
        );
    }
    assert!(
        repo.query(&query(10, 10, UseScope::LongTerm))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn relative_deadline_uses_original_time_and_stale_representations_or_forged_authority_fail() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, repo) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let text = "请在明天提交核对结果。";
    let ev = source(&sources, text, 10, UseScope::LongTerm);
    let mut p = model(proposal(
        ev.clone(),
        text,
        "2026-11-11",
        10,
        UseScope::LongTerm,
    ));
    p.witnesses[0].literal_value = Some("明天".into());
    let saved = repo
        .submit_model(p.clone(), "test-local-model", at(20))
        .unwrap();
    assert_eq!(saved.body.fields["deadline"], "2026-11-11");
    assert_eq!(saved.known_from, at(20));
    let mut forged = p.clone();
    forged.proposal_id = RunId::new();
    forged.candidate.confirmed_by_user = true;
    assert!(matches!(
        repo.submit_model(forged, "test-local-model", at(20)),
        Err(MemoryError::Invalid)
    ));
    let mut wrong_model = p.clone();
    wrong_model.proposal_id = RunId::new();
    assert!(matches!(
        repo.submit_model(wrong_model, "other-model", at(20)),
        Err(MemoryError::Invalid)
    ));
    let current = sources.current(&ev.source, &UseScope::LongTerm).unwrap();
    let mut view = sources.view(&ev.source, &UseScope::LongTerm).unwrap();
    view.units[0].text = "这句话已被人工校订，原时间待核对。".into();
    sources
        .publish_representation(&ev.source, &current.revision, view, false)
        .unwrap();
    p.proposal_id = RunId::new();
    assert!(repo.submit_model(p, "test-local-model", at(20)).is_err());
}
