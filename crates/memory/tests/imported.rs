//! Authored model-output contract inputs, not a model-quality benchmark.
#[path = "common/mod.rs"]
mod common;
use common::at;
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::*;
use memoweave_memory::{imported::*, *};
use memoweave_policy::{Channel, Resource, UseScope};
use memoweave_storage::*;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const MODEL: &str = "explicit-contract-provider/configured-model";
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn setup(
    path: &std::path::Path,
    allowed: Arc<AtomicBool>,
) -> (Storage, Arc<SourceStore>, MemoryRepository) {
    let mut registry = MigrationRegistry::default();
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
        registry.register(m).unwrap();
    }
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([113; 16]), [114; 32]);
    let db = Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
    let access = allowed.clone();
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
        Arc::new(move |_, _| access.load(Ordering::Acquire)),
    ));
    let memory = MemoryRepository::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        sources.clone(),
        Arc::new(move |_| allowed.load(Ordering::Acquire)),
    )
    .unwrap();
    (db, sources, memory)
}
fn input(sources: &SourceStore, text: &str, scope: UseScope) -> ImportedInput {
    let pending = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let record = SourceRecord {
        schema_version: 1,
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 1,
        },
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind: SourceKind::ImportedDocument,
        resource: Resource {
            channel: Channel::File,
            id: "explicit-import-contract".into(),
        },
        display_name: "authored-import.txt".into(),
        mime_type: "text/plain".into(),
        content_sha256: format!("{:x}", Sha256::digest(text.as_bytes())),
        content_bytes: text.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            captured_at: at(10),
            received_at: at(10),
            recorded_at: at(10),
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: if matches!(scope, UseScope::RunOnly { .. }) {
            ImportPurpose::ThisRun
        } else {
            ImportPurpose::Background
        },
        use_scope: scope.clone(),
        availability: SourceAvailability {
            raw: Availability::Available,
            excerpt: pending.clone(),
            transcript: pending.clone(),
            image: pending,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: epochs(),
    };
    let record = sources.accept(record, text.as_bytes()).unwrap();
    let parsed = sources
        .publish_representation(
            &record.source,
            &record.revision,
            RepresentationView {
                source: record.source.clone(),
                revision: record.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
                    text: text.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    ImportedInput {
        reference: EvidenceRef {
            source: parsed.source,
            source_revision: parsed.revision,
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: text.chars().count() as u32,
            },
        },
        text: text.into(),
        use_scope: scope,
        epochs: epochs(),
    }
}
fn extraction(quote: &str, value: &str, project: Option<&str>) -> ImportedExtraction {
    ImportedExtraction {
        schema_version: 1,
        items: vec![ImportedItem::Fact {
            predicate: "budget".into(),
            project_name: project.map(str::to_owned),
            fields: vec![LiteralField {
                field: "budget".into(),
                value: value.into(),
                quote: quote.into(),
            }],
        }],
    }
}
fn count(db: &Storage, table: &str) -> i64 {
    db.read_view()
        .query(|c| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}

#[test]
fn exact_unicode_quotes_become_unconfirmed_claims_and_mentions_without_creating_people() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let source = input(
        &sources,
        "背景：灯塔项目拟定预算200.00元，联系人李明。\n其他内容。",
        UseScope::LongTerm,
    );
    let quote = "灯塔项目拟定预算200.00元，联系人李明。";
    let mut response = extraction(quote, "200.00", Some("灯塔项目"));
    response.items.push(ImportedItem::EntityMention {
        entity_kind: EntityKind::Person,
        name: "李明".into(),
        quote: quote.into(),
    });
    let result = memory
        .adopt_imported(&source, &response, MODEL, at(12), &|| true)
        .unwrap();
    assert_eq!(
        (result.facts, result.entity_mentions, result.conflicts),
        (1, 1, 0)
    );
    assert_eq!(count(&db, "mem_entities"), 0);
    for revision in result.revisions {
        let fact = memory
            .read_fact(&revision, &UseScope::LongTerm, false)
            .unwrap()
            .claim;
        assert!(!fact.body.confirmed_by_user);
        assert_eq!(fact.body.origin, AssertionOrigin::ModelSuggestion);
        assert!(fact.body.subject.is_none());
        assert!(fact.body.project.is_none());
        assert!(matches!(fact.body.valid, BusinessValidity::Unknown { .. }));
        assert!(fact.body.verifications.is_empty());
        let ref_ = fact.body.evidence.first().unwrap();
        assert_eq!(
            sources
                .resolve(ref_, &UseScope::LongTerm)
                .unwrap()
                .exact_text
                .as_deref(),
            Some(quote)
        );
        assert!(matches!(
            ref_.locator,
            EvidenceLocator::Text { start_char: 3, .. }
        ));
    }
}

#[test]
fn field_order_retry_epoch_changes_and_cold_reopen_do_not_duplicate_candidates() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources, memory) = setup(temp.path(), allowed.clone());
    let mut source = input(
        &sources,
        "灯塔项目预算200.00元，币种元。",
        UseScope::LongTerm,
    );
    let mut response = extraction(&source.text, "200.00", Some("灯塔项目"));
    if let ImportedItem::Fact { fields, .. } = &mut response.items[0] {
        fields.push(LiteralField {
            field: "currency".into(),
            value: "元".into(),
            quote: source.text.clone(),
        });
    }
    let first = memory
        .adopt_imported(&source, &response, MODEL, at(12), &|| true)
        .unwrap();
    source.epochs.policy = 2;
    if let ImportedItem::Fact { fields, .. } = &mut response.items[0] {
        fields.reverse();
    }
    let second = memory
        .adopt_imported(&source, &response, MODEL, at(13), &|| true)
        .unwrap();
    assert_eq!(first.revisions, second.revisions);
    assert_eq!(second.already_present, 1);
    assert_eq!(count(&db, "mem_claim_heads"), 1);
    drop(memory);
    drop(sources);
    drop(db);
    let (db, _, memory) = setup(temp.path(), allowed);
    let cold = memory
        .adopt_imported(&source, &response, MODEL, at(14), &|| true)
        .unwrap();
    assert_eq!(cold.revisions, first.revisions);
    assert_eq!(cold.already_present, 1);
    assert_eq!(count(&db, "mem_proposal_commits"), 1);
}

#[test]
fn confirmed_project_budget_remains_primary_and_imported_alternative_is_a_conflict() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let project = memory
        .create_entity(
            Entity {
                id: EntityId::new(),
                kind: EntityKind::Project,
                name: "灯塔项目".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let raw = "灯塔项目预算100.00元";
    let witness = common::source(&sources, raw, 10, UseScope::LongTerm);
    let manual = memory
        .confirm_user(
            MemoryProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                kind: ProposalKind::Add,
                expected_revision: None,
                corrects: None,
                candidate: ClaimBody {
                    subject: None,
                    project: Some(project.entity.id),
                    predicate: "budget".into(),
                    fields: BTreeMap::from([("budget".into(), json!("100.00"))]),
                    valid: BusinessValidity::Unknown {
                        reason: "explicit manual fact".into(),
                    },
                    origin: AssertionOrigin::UserStatement,
                    confirmed_by_user: true,
                    confidence: None,
                    verifications: vec![],
                    evidence: vec![witness.clone()],
                    use_scope: UseScope::LongTerm,
                },
                witnesses: vec![FieldWitness {
                    field: "budget".into(),
                    evidence: witness.clone(),
                    exact_quote: raw.into(),
                    literal_value: Some("100.00".into()),
                }],
                input_revisions: vec![witness.source_revision],
                epochs: epochs(),
                producer_identity: "user-interface".into(),
            },
            at(10),
        )
        .unwrap();
    let source = input(&sources, "灯塔项目拟定预算200.00元。", UseScope::LongTerm);
    let response = extraction(&source.text, "200.00", Some("灯塔项目"));
    let receipt = memory
        .adopt_imported(&source, &response, MODEL, at(12), &|| true)
        .unwrap();
    assert_eq!(receipt.conflicts, 1);
    assert_eq!(
        memory
            .head_revision(manual.revision.entity_id, &UseScope::LongTerm)
            .unwrap(),
        manual.revision
    );
    assert_eq!(
        memory
            .read_fact(&manual.revision, &UseScope::LongTerm, false)
            .unwrap()
            .claim
            .body
            .fields["budget"],
        "100.00"
    );
    let candidate = memory
        .read_fact(&receipt.revisions[0], &UseScope::LongTerm, false)
        .unwrap()
        .claim;
    assert_eq!(candidate.change, ProposalKind::Conflict);
    assert_eq!(candidate.supersedes, Some(manual.revision));
    assert!(!candidate.body.confirmed_by_user);
    assert_eq!(count(&db, "mem_entities"), 1);
}

#[test]
fn ambiguous_projects_are_not_bound_and_an_unrelated_project_never_replaces_existing_facts() {
    let temp = tempfile::tempdir().unwrap();
    let (_, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    for _ in 0..2 {
        memory
            .create_entity(
                Entity {
                    id: EntityId::new(),
                    kind: EntityKind::Project,
                    name: "同名项目".into(),
                    scope_project: None,
                    aliases: vec![],
                    redirected_to: None,
                },
                epochs(),
            )
            .unwrap();
    }
    let source = input(&sources, "同名项目预算200.00元。", UseScope::LongTerm);
    let receipt = memory
        .adopt_imported(
            &source,
            &extraction(&source.text, "200.00", Some("同名项目")),
            MODEL,
            at(12),
            &|| true,
        )
        .unwrap();
    assert_eq!(receipt.ambiguous_projects, 1);
    assert!(
        memory
            .read_fact(&receipt.revisions[0], &UseScope::LongTerm, false)
            .unwrap()
            .claim
            .body
            .project
            .is_none()
    );
}

#[test]
fn unsupported_amounts_ambiguous_quotes_and_invalid_packets_write_no_partial_claims() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let source = input(&sources, "预算100.00元。", UseScope::LongTerm);
    for response in [
        extraction(&source.text, "100", None),
        extraction("不存在的预算200.00元", "200.00", None),
        ImportedExtraction {
            schema_version: 1,
            items: vec![
                extraction(&source.text, "100.00", None).items.remove(0),
                ImportedItem::EntityMention {
                    entity_kind: EntityKind::Person,
                    name: "未出现的人".into(),
                    quote: source.text.clone(),
                },
            ],
        },
    ] {
        assert!(
            memory
                .adopt_imported(&source, &response, MODEL, at(12), &|| true)
                .is_err()
        );
        assert_eq!(count(&db, "mem_claim_heads"), 0);
    }
    let repeated = input(&sources, "预算100.00元。预算100.00元。", UseScope::LongTerm);
    assert!(
        memory
            .adopt_imported(
                &repeated,
                &extraction("预算100.00元。", "100.00", None),
                MODEL,
                at(12),
                &|| true
            )
            .is_err()
    );
    assert!(
        serde_json::from_value::<ImportedExtraction>(
            json!({"schema_version":1,"items":[],"confirmed_by_user":true})
        )
        .is_err()
    );
    assert!(serde_json::from_value::<ImportedExtraction>(json!({"schema_version":1,"items":[{"kind":"fact","predicate":"budget","project_name":null,"fields":[],"source":"forged"}]})).is_err());
}

#[test]
fn r1_candidates_never_touch_sql_and_end_run_erases_their_claims() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let source = input(&sources, "仅本次预算200.00元。", scope.clone());
    let before = db.memory_seq().unwrap();
    let receipt = memory
        .adopt_imported(
            &source,
            &extraction(&source.text, "200.00", None),
            MODEL,
            at(12),
            &|| true,
        )
        .unwrap();
    assert_eq!(db.memory_seq().unwrap(), before);
    assert_eq!(count(&db, "mem_claim_revisions"), 0);
    assert_eq!(count(&db, "mem_proposal_commits"), 0);
    assert!(
        memory
            .read_fact(&receipt.revisions[0], &scope, false)
            .is_ok()
    );
    memory.end_run(run).unwrap();
    assert!(
        memory
            .read_fact(&receipt.revisions[0], &scope, false)
            .is_err()
    );
    assert_eq!(count(&db, "mem_entities"), 0);
}

#[test]
fn cancellation_memory_off_and_source_deletion_cannot_release_candidates() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, sources, memory) = setup(temp.path(), allowed.clone());
    let source = input(&sources, "预算200.00元。", UseScope::LongTerm);
    let response = extraction(&source.text, "200.00", None);
    assert!(
        memory
            .adopt_imported(&source, &response, MODEL, at(12), &|| false)
            .is_err()
    );
    assert_eq!(count(&db, "mem_claim_heads"), 0);
    allowed.store(false, Ordering::Release);
    assert!(
        memory
            .adopt_imported(&source, &response, MODEL, at(12), &|| true)
            .is_err()
    );
    allowed.store(true, Ordering::Release);
    let receipt = memory
        .adopt_imported(&source, &response, MODEL, at(12), &|| true)
        .unwrap();
    let command = LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: Epochs {
                policy: 1,
                deletion: 2,
            },
            allowed_sources: vec![source.reference.source.clone()],
            purpose: "explicit-import-lifecycle-test".into(),
        },
        targets: vec![source.reference.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    sources.apply(&command).unwrap();
    assert!(memory.apply(&command).unwrap().complete);
    assert!(
        memory
            .read_fact(&receipt.revisions[0], &UseScope::LongTerm, false)
            .is_err()
    );
    assert!(
        memory
            .adopt_imported(&source, &response, MODEL, at(13), &|| true)
            .is_err()
    );
    assert_eq!(count(&db, "mem_claim_revisions"), 0);
    assert_eq!(count(&db, "mem_proposal_commits"), 0);
}

#[test]
fn read_only_model_repair_preflight_and_new_source_revision_never_save_stale_candidates() {
    let temp = tempfile::tempdir().unwrap();
    let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
    let source = input(&sources, "预算200.00元。", UseScope::LongTerm);
    let response = extraction(&source.text, "200.00", None);
    let before = db.memory_seq().unwrap();
    memory
        .validate_imported(&source, &response, MODEL, &|| true)
        .unwrap();
    assert!(
        memory
            .validate_imported(
                &source,
                &extraction("改写的引文", "200.00", None),
                MODEL,
                &|| true
            )
            .is_err()
    );
    assert_eq!(db.memory_seq().unwrap(), before);
    assert_eq!(count(&db, "mem_claim_heads"), 0);
    sources
        .publish_representation(
            &source.reference.source,
            &source.reference.source_revision,
            RepresentationView {
                source: source.reference.source.clone(),
                revision: source.reference.source_revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
                    text: "修订预算300.00元。".into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    assert!(
        memory
            .validate_imported(&source, &response, MODEL, &|| true)
            .is_err()
    );
    assert!(
        memory
            .adopt_imported(&source, &response, MODEL, at(12), &|| true)
            .is_err()
    );
    assert_eq!(count(&db, "mem_claim_revisions"), 0);
}

#[test]
fn native_guard_revoked_at_sql_or_ram_commit_leaves_no_candidate() {
    use std::sync::atomic::AtomicU32;
    for scope in [
        UseScope::LongTerm,
        UseScope::RunOnly {
            run_id: RunId::new(),
        },
    ] {
        let temp = tempfile::tempdir().unwrap();
        let (db, sources, memory) = setup(temp.path(), Arc::new(AtomicBool::new(true)));
        let source = input(&sources, "预算200.00元。", scope.clone());
        let response = extraction(&source.text, "200.00", None);
        let calls = AtomicU32::new(0);
        // Planning and proposal checks succeed; revoke at the final owner gate.
        let gate = || calls.fetch_add(1, Ordering::AcqRel) < 5;
        assert!(
            memory
                .adopt_imported(&source, &response, MODEL, at(12), &gate)
                .is_err()
        );
        assert!(calls.load(Ordering::Acquire) >= 6);
        assert_eq!(count(&db, "mem_claim_revisions"), 0);
        assert_eq!(count(&db, "mem_proposal_commits"), 0);
        assert!(
            memory
                .query(&MemoryQuery {
                    project: None,
                    subject: None,
                    predicate: Some("budget".into()),
                    valid_at: at(12),
                    known_at: at(12),
                    include_unknown: true,
                    use_scope: scope,
                    limit: 10
                })
                .unwrap()
                .is_empty()
        );
    }
}
