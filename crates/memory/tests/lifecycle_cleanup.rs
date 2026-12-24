#[path = "common/mod.rs"]
mod common;
#[path = "cases/reassessment.rs"]
mod reassessment;
use common::*;
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_policy::UseScope;
use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
use std::cell::Cell;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
fn setup_all(path: &std::path::Path) -> (Storage, Arc<SourceStore>, MemoryRepository) {
    setup_with_text_gate(path, Arc::new(|_| true))
}
fn setup_with_text_gate(
    path: &std::path::Path,
    gate: SourceTextRetentionGate,
) -> (Storage, Arc<SourceStore>, MemoryRepository) {
    let mut r = MigrationRegistry::default();
    for m in [
        memoweave_ingestion::migration(),
        binary_retention_migration(),
        canonical_links::canonical_links_migration(),
        lifecycle_migration(),
        memoweave_memory::migration(),
        memoweave_memory::lifecycle::lifecycle_migration(),
        proposal_migration(),
        memoweave_memory::lifecycle::cleanup_migration(),
        memoweave_memory::lifecycle::reassessment_migration(),
    ] {
        r.register(m).unwrap();
    }
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([103; 16]), [104; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &r).unwrap();
    let s = Arc::new(
        SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
            Arc::new(|_, _| true),
        )
        .with_text_retention_gate(gate),
    );
    let m = MemoryRepository::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        s.clone(),
        Arc::new(|_| true),
    )
    .unwrap();
    (db, s, m)
}

#[test]
fn expired_text_blocks_old_citations_and_leaves_only_independently_supported_facts() {
    let dir = tempfile::tempdir().unwrap();
    let target = Arc::new(OnceLock::new());
    let elapsed = Arc::new(AtomicBool::new(false));
    let (db, sources, memory) = setup_with_text_gate(dir.path(), {
        let (target, elapsed) = (target.clone(), elapsed.clone());
        Arc::new(move |record| {
            !elapsed.load(Ordering::SeqCst) || target.get() != Some(&record.source)
        })
    });
    let expired_text = "EXPIRED_TEXT_2011 截止2026-11-20";
    let retained_text = "独立记录截止2026-11-20";
    let old_source = source(&sources, expired_text, 10, UseScope::LongTerm);
    target.set(old_source.source.clone()).unwrap();
    let retained = source(&sources, retained_text, 10, UseScope::LongTerm);
    let expired_proposal = proposal(
        old_source.clone(),
        expired_text,
        "2026-11-20",
        10,
        UseScope::LongTerm,
    );
    let control_proposal = proposal(
        retained.clone(),
        retained_text,
        "2026-11-20",
        10,
        UseScope::LongTerm,
    );
    let mut shared = expired_proposal.clone();
    shared.proposal_id = RunId::new();
    shared.candidate.evidence.push(retained.clone());
    shared.witnesses.extend(control_proposal.witnesses.clone());
    shared
        .input_revisions
        .push(retained.source_revision.clone());
    let only_expired = memory.confirm_user(expired_proposal, at(10)).unwrap();
    let shared_fact = memory.confirm_user(shared.clone(), at(10)).unwrap();
    let unaffected = memory.confirm_user(control_proposal, at(10)).unwrap();
    let mut q = query(20, 20, UseScope::LongTerm);
    assert_eq!(memory.query(&q).unwrap().len(), 3);

    let stamp = Epochs {
        policy: 1,
        deletion: 1,
    };
    let deadline = at(20).utc.timestamp_millis();
    let reference = &old_source.source;
    assert_eq!(
        memory
            .expire_text_if_due(reference, deadline, stamp.clone(), || false)
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized
    );
    elapsed.store(true, Ordering::SeqCst);
    assert_eq!(
        memory.query(&q).unwrap()[0].claim.revision,
        unaffected.revision
    );
    assert!(
        memory
            .read_fact(&shared_fact.revision, &UseScope::LongTerm, true)
            .is_err()
    );
    assert!(memory.confirm_user(shared, at(10)).is_err());
    sources
        .expire_text_if_due(reference, deadline, stamp.clone(), |_, _| {
            elapsed.load(Ordering::SeqCst)
        })
        .unwrap();
    let before = db.memory_seq().unwrap();
    let checks = Cell::new(0);
    assert!(
        memory
            .expire_text_if_due(reference, deadline, stamp.clone(), || {
                checks.set(checks.get() + 1);
                checks.get() < 5
            })
            .is_err()
    );
    assert_eq!(checks.get(), 5);
    assert_eq!(db.memory_seq().unwrap(), before);
    assert_eq!(
        memory
            .head_revision(shared_fact.revision.entity_id, &UseScope::LongTerm)
            .unwrap(),
        shared_fact.revision
    );

    let start = std::time::Instant::now();
    assert_eq!(
        memory
            .expire_text_if_due(reference, deadline, stamp.clone(), || true)
            .unwrap(),
        2
    );
    let cleanup_ms = start.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(
        sources
            .display_raw_bytes(reference, &UseScope::LongTerm)
            .unwrap(),
        expired_text.as_bytes()
    );
    assert!(
        memory
            .head_revision(only_expired.revision.entity_id, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        memory
            .read_fact(&shared_fact.revision, &UseScope::LongTerm, true)
            .is_err()
    );
    q.known_at.utc = q.known_at.utc.max(chrono::Utc::now());
    let after = db.memory_seq().unwrap();
    assert_eq!(
        memory
            .expire_text_if_due(reference, deadline, stamp, || true)
            .unwrap(),
        0
    );
    assert_eq!(db.memory_seq().unwrap(), after);
    let expired_copies = db
        .read_view()
        .query(|db| {
            db.query_row(
        "SELECT count(*) FROM mem_claim_revisions WHERE witnesses_json LIKE '%EXPIRED_TEXT_2011%'",
        [], |row| row.get::<_, i64>(0),
    )
        })
        .unwrap();
    assert_eq!(expired_copies, 0);
    drop(memory);
    drop(sources);
    drop(db);

    let (_, _, reopened) = setup_all(dir.path());
    let facts = reopened.query(&q).unwrap();
    assert_eq!(facts.len(), 2);
    let fact = &facts
        .iter()
        .find(|f| f.claim.revision.entity_id == shared_fact.revision.entity_id)
        .unwrap()
        .claim;
    assert_eq!(fact.revision.number, shared_fact.revision.number + 1);
    assert_eq!(fact.body.evidence, vec![retained]);
    assert_eq!(fact.body.fields["deadline"], "2026-11-20");
    assert!(!fact.body.confirmed_by_user);
    assert_eq!(fact.body.origin, AssertionOrigin::ModelSuggestion);
    assert!(matches!(fact.body.valid, BusinessValidity::Unknown { .. }));
    assert!(
        facts
            .iter()
            .any(|f| f.claim.revision == unaffected.revision && f.claim.body.confirmed_by_user)
    );
    println!(
        "MEM_TEXT_EXPIRY removed=2 replaced=1 unaffected=1 raw_preserved=true pre_sweep_refused=true rollback=true cold_reopen=true cleanup_ms={cleanup_ms:.3}"
    );
}

#[test]
fn expired_parsed_excerpt_reassesses_facts_with_independent_transcript_support() {
    let dir = tempfile::tempdir().unwrap();
    let target = Arc::new(OnceLock::new());
    let elapsed = Arc::new(AtomicBool::new(false));
    let (db, sources, memory) = setup_with_text_gate(dir.path(), {
        let (target, elapsed) = (target.clone(), elapsed.clone());
        Arc::new(move |record| {
            !elapsed.load(Ordering::SeqCst) || target.get() != Some(&record.source)
        })
    });
    let scope = UseScope::LongTerm;
    let original = source(&sources, "保存的独立原件。", 10, scope.clone());
    let parent = source(&sources, "到期的工作依据截止2026-11-20", 10, scope.clone());
    target.set(parent.source.clone()).unwrap();
    let transcript = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let old_text = "DERIVED_MEMORY_DEADLINE_4362 截止2026-11-20";
    let retained_text = "独立转录确认截止2026-11-20";
    let mixed = sources
        .publish_representation(
            &original.source,
            &original.source_revision,
            RepresentationView {
                source: original.source.clone(),
                revision: original.source_revision.clone(),
                units: vec![
                    ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: old_text.into(),
                        audio_range: None,
                    },
                    ParsedUnit {
                        unit: transcript.clone(),
                        text: retained_text.into(),
                        audio_range: None,
                    },
                ],
                gaps: vec![],
                image_layout: None,
                audio_layout: Some(AudioLayout {
                    samples_per_channel: 16000,
                    sample_rate: 16000,
                    channels: 1,
                }),
                extensions: vec![RepresentationExtension {
                    namespace: "memory_retention_test".into(),
                    schema_version: 1,
                    artifact: TextArtifact::Excerpt,
                    payload: serde_json::json!({"copy":old_text}),
                    dependencies: vec![parent.clone()],
                }],
            },
            false,
        )
        .unwrap();
    let evidence = |unit, text: &str| EvidenceRef {
        source: mixed.source.clone(),
        source_revision: mixed.revision.clone(),
        locator: EvidenceLocator::Text {
            unit,
            start_char: 0,
            end_char: text.chars().count() as u32,
        },
    };
    let excerpt = evidence(DocumentUnit::Text, old_text);
    let speech = evidence(transcript, retained_text);
    let only_excerpt = proposal(excerpt.clone(), old_text, "2026-11-20", 10, scope.clone());
    let speech_only = proposal(
        speech.clone(),
        retained_text,
        "2026-11-20",
        10,
        scope.clone(),
    );
    let mut joint = only_excerpt.clone();
    joint.proposal_id = RunId::new();
    joint.candidate.evidence.push(speech.clone());
    joint.witnesses.extend(speech_only.witnesses.clone());
    let removed = memory.confirm_user(only_excerpt, at(10)).unwrap();
    let amended = memory.confirm_user(joint, at(10)).unwrap();
    let retained = memory.confirm_user(speech_only, at(10)).unwrap();
    let mut request = query(20, 20, scope.clone());
    assert_eq!(memory.query(&request).unwrap().len(), 3);
    elapsed.store(true, Ordering::SeqCst);
    assert!(memory.read_fact(&amended.revision, &scope, true).is_err());
    let deadline = at(20).utc.timestamp_millis();
    let stamp = Epochs {
        policy: 1,
        deletion: 1,
    };
    let due = |source: &SourceRef, at| {
        *source == parent.source && at == deadline && elapsed.load(Ordering::SeqCst)
    };
    sources
        .expire_text_if_due(&parent.source, deadline, stamp.clone(), due)
        .unwrap();
    let receipt = sources
        .expire_dependent_text_if_due(&parent.source, deadline, stamp.clone(), due)
        .unwrap();
    assert_eq!(receipt.affected.len(), 1);
    assert!(receipt.affected[0].matches_reference(&excerpt));
    assert!(!receipt.affected[0].matches_reference(&speech));
    let checks = Cell::new(0);
    let seq = db.memory_seq().unwrap();
    assert!(
        memory
            .expire_dependent_text_if_due(
                &parent.source,
                deadline,
                &receipt.affected,
                stamp.clone(),
                || {
                    checks.set(checks.get() + 1);
                    checks.get() < 5
                }
            )
            .is_err()
    );
    assert_eq!(checks.get(), 5);
    assert_eq!(db.memory_seq().unwrap(), seq);
    let started = std::time::Instant::now();
    assert_eq!(
        memory
            .expire_dependent_text_if_due(
                &parent.source,
                deadline,
                &receipt.affected,
                stamp.clone(),
                || true
            )
            .unwrap(),
        2
    );
    let cleanup_ms = started.elapsed().as_secs_f64() * 1_000.;
    let seq = db.memory_seq().unwrap();
    assert_eq!(
        memory
            .expire_dependent_text_if_due(
                &parent.source,
                deadline,
                &receipt.affected,
                stamp,
                || true
            )
            .unwrap(),
        0
    );
    assert_eq!(db.memory_seq().unwrap(), seq);
    let copies: i64 = db.read_view().query(|c| c.query_row(
        "SELECT count(*) FROM mem_claim_revisions WHERE witnesses_json LIKE '%DERIVED_MEMORY_DEADLINE_4362%'",
        [], |row| row.get(0),
    )).unwrap();
    assert_eq!(copies, 0);
    assert_eq!(
        sources.display_raw_bytes(&mixed.source, &scope).unwrap(),
        "保存的独立原件。".as_bytes()
    );
    drop(memory);
    drop(sources);
    drop(db);
    let (_, _, cold) = setup_all(dir.path());
    request.known_at.utc = chrono::Utc::now().max(request.known_at.utc);
    let result = cold.query(&request).unwrap();
    assert_eq!(result.len(), 2);
    assert!(
        cold.head_revision(removed.revision.entity_id, &scope)
            .is_err()
    );
    assert!(
        result
            .iter()
            .any(|item| item.claim.revision == retained.revision
                && item.claim.body.confirmed_by_user)
    );
    let replacement = result
        .iter()
        .find(|item| item.claim.revision.entity_id == amended.revision.entity_id)
        .unwrap();
    assert_eq!(
        replacement.claim.revision.number,
        amended.revision.number + 1
    );
    assert_eq!(replacement.claim.body.evidence, vec![speech]);
    assert!(!replacement.claim.body.confirmed_by_user);
    println!(
        "MEM_DEPENDENT_TEXT_EXPIRY removed_revisions=2 independently_reassessed=1 unchanged_fact=1 raw_kept=true final_authority_rollback=true cold_verified=true replay_writes=0 cleanup_ms={cleanup_ms:.3}"
    );
}

fn deletion(s: &EvidenceRef) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![s.source.clone()],
            purpose: "actual-sqlcipher-lifecycle-test".into(),
        },
        targets: vec![s.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}
#[test]
fn unique_claim_is_physically_removed_and_independent_remaining_source_produces_a_new_unconfirmed_revision()
 {
    let dir = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup_all(dir.path());
    let a_text = "PRIVATE_CONTEXT_A_8142 截止2026-11-20";
    let c_text = "独立复核依据C：截止2026-11-20";
    let a = source(&sources, a_text, 10, UseScope::LongTerm);
    let c = source(&sources, c_text, 10, UseScope::LongTerm);
    let mut both = proposal(a.clone(), a_text, "2026-11-20", 10, UseScope::LongTerm);
    both.candidate.evidence.push(c.clone());
    both.witnesses.push(FieldWitness {
        field: "deadline".into(),
        evidence: c.clone(),
        exact_quote: c_text.into(),
        literal_value: Some("2026-11-20".into()),
    });
    both.input_revisions.push(c.source_revision.clone());
    let original = memory.confirm_user(both, at(10)).unwrap();
    let unique = memory
        .confirm_user(
            proposal(a.clone(), a_text, "2026-11-20", 10, UseScope::LongTerm),
            at(10),
        )
        .unwrap();
    let command = deletion(&a);
    sources.apply(&command).unwrap();
    let result = memory.apply(&command).unwrap();
    assert!(result.complete);
    assert!(
        memory
            .head_revision(unique.revision.entity_id, &UseScope::LongTerm)
            .is_err()
    );
    let head = memory
        .head_revision(original.revision.entity_id, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(head.number, original.revision.number + 1);
    assert_ne!(head.revision_id, original.revision.revision_id);
    let mut q = query(20, 20, UseScope::LongTerm);
    q.include_unknown = true;
    q.known_at.utc = q.known_at.utc.max(chrono::Utc::now()) + chrono::Duration::seconds(1);
    let facts = memory.query(&q).unwrap();
    assert_eq!(facts.len(), 1);
    let fact = &facts[0].claim;
    assert_eq!(fact.body.fields["deadline"], "2026-11-20");
    assert!(!fact.body.confirmed_by_user);
    assert_eq!(fact.body.origin, AssertionOrigin::ModelSuggestion);
    assert!(matches!(fact.body.valid, BusinessValidity::Unknown { .. }));
    assert_eq!(fact.body.evidence, vec![c]);
    let marker_rows=db.read_view().query(|c|c.query_row("SELECT (SELECT count(*) FROM mem_claim_revisions WHERE revision_json LIKE '%PRIVATE_CONTEXT_A_8142%' OR witnesses_json LIKE '%PRIVATE_CONTEXT_A_8142%')+(SELECT count(*) FROM mem_proposal_commits WHERE revision_json LIKE '%PRIVATE_CONTEXT_A_8142%')",[],|r|r.get::<_,i64>(0))).unwrap();
    assert_eq!(marker_rows, 0);
    let before = db.memory_seq().unwrap();
    memory.apply(&command).unwrap();
    assert_eq!(db.memory_seq().unwrap(), before);
    drop(memory);
    drop(sources);
    drop(db);
    let (_, _, memory) = setup_all(dir.path());
    assert_eq!(
        memory
            .head_revision(original.revision.entity_id, &UseScope::LongTerm)
            .unwrap(),
        head
    );
    assert_eq!(memory.query(&q).unwrap().len(), 1);
    println!(
        "MEM_PHYSICAL removed_marker_rows=0 unique_withdrawn=true independently_reassessed=true inherited_confirmation=false reopened=true"
    );
}
#[test]
fn a_different_remaining_value_cannot_retain_the_removed_claim_or_its_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let (_, sources, memory) = setup_all(dir.path());
    let a_text = "截止2026-11-20";
    let c_text = "另一份资料仅计划2026-11-25评审";
    let a = source(&sources, a_text, 10, UseScope::LongTerm);
    let c = source(&sources, c_text, 10, UseScope::LongTerm);
    let mut p = proposal(a.clone(), a_text, "2026-11-20", 10, UseScope::LongTerm);
    p.candidate.evidence.push(c.clone());
    p.witnesses.push(FieldWitness {
        field: "deadline".into(),
        evidence: c.clone(),
        exact_quote: c_text.into(),
        literal_value: Some("2026-11-20".into()),
    });
    p.input_revisions.push(c.source_revision);
    let old = memory.confirm_user(p, at(10)).unwrap();
    let command = deletion(&a);
    sources.apply(&command).unwrap();
    memory.apply(&command).unwrap();
    assert!(
        memory
            .head_revision(old.revision.entity_id, &UseScope::LongTerm)
            .is_err()
    );
    assert!(
        memory
            .query(&query(20, 20, UseScope::LongTerm))
            .unwrap()
            .is_empty()
    );
}
