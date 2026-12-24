//! Actual SQLCipher queue/proposal state, with authored protocol controls.
#![cfg(windows)]
use memoweave_app_runtime::schema;
use memoweave_domain::*;
use memoweave_ingestion::{DocumentUnit, EvidenceLocator, EvidenceRef};
use memoweave_memory::{import_jobs::*, imported::*};
use memoweave_policy::UseScope;
use memoweave_storage::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn open(path: &std::path::Path, allowed: Arc<AtomicBool>) -> (Storage, ImportMemoryQueue) {
    let db = Storage::open(
        path.join("memory.db"),
        DatabaseKey::from_bytes([83; 32]),
        &schema::registry().unwrap(),
    )
    .unwrap();
    let queue = ImportMemoryQueue::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        Arc::new(move |_, _| allowed.load(Ordering::Acquire)),
    );
    (db, queue)
}
fn input() -> ImportedInput {
    ImportedInput {
        reference: EvidenceRef {
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            source_revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            locator: EvidenceLocator::Text {
                unit: DocumentUnit::Text,
                start_char: 0,
                end_char: 9,
            },
        },
        text: "预算200.00元".into(),
        use_scope: UseScope::LongTerm,
        epochs: epochs(),
    }
}
fn proposal() -> ImportedExtraction {
    ImportedExtraction {
        schema_version: 1,
        items: vec![ImportedItem::Fact {
            predicate: "budget".into(),
            project_name: None,
            fields: vec![LiteralField {
                field: "amount".into(),
                value: "200.00".into(),
                quote: "预算200.00元".into(),
            }],
        }],
    }
}
fn binding(revision: u64) -> ImportModelBinding {
    ImportModelBinding {
        configuration_revision: revision,
        identity: format!("explicit-test-model:{revision}"),
    }
}
fn running(
    q: &ImportMemoryQueue,
    batch: RunId,
    item: RunId,
    input: &ImportedInput,
) -> ImportMemoryJob {
    let row = q
        .enqueue(
            batch,
            item,
            input.reference.source.clone(),
            input.reference.source_revision.clone(),
            &epochs(),
        )
        .unwrap();
    q.transition(
        &row,
        MemoryJobUpdate {
            state: MemoryJobState::Running,
            binding: Some(binding(1)),
            result: None,
            failure: None,
        },
        &epochs(),
    )
    .unwrap()
}
fn count(db: &Storage, table: &str) -> u32 {
    db.read_view()
        .query(|c| c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}
fn completed() -> MemoryJobUpdate {
    MemoryJobUpdate {
        state: MemoryJobState::Completed,
        binding: None,
        failure: None,
        result: Some(MemoryJobResult {
            model: "explicit-authored-control".into(),
            provider: "test-only".into(),
            configuration_revision: 1,
            input_chunks: 1,
            processed_chunks: 1,
            reused_chunks: 0,
            facts: 1,
            entity_mentions: 0,
            conflicts: 0,
            already_present: 0,
            model_admissions: 2,
            complete: true,
            elapsed_ms: 1,
        }),
    }
}
#[test]
fn cold_interruption_reuses_immutable_proposal_and_completion_atomically_releases_cache() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let batch = RunId::new();
    let item = RunId::new();
    let input = input();
    let (db, q) = open(temp.path(), allowed.clone());
    let row = running(&q, batch, item, &input);
    q.cache_proposal(&row, &input, &proposal(), &|| true)
        .unwrap();
    assert_eq!(count(&db, "mem_import_chunks"), 1);
    drop(q);
    drop(db);
    let (db, q) = open(temp.path(), allowed.clone());
    let row = q.batch(batch).unwrap().remove(0);
    assert_eq!(row.state, MemoryJobState::Running);
    let row = q
        .transition(
            &row,
            MemoryJobUpdate::state(MemoryJobState::Queued),
            &epochs(),
        )
        .unwrap();
    assert_eq!(row.attempt, 2);
    let row = q
        .transition(
            &row,
            MemoryJobUpdate {
                state: MemoryJobState::Running,
                binding: Some(binding(1)),
                result: None,
                failure: None,
            },
            &epochs(),
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(q.cached_proposal(&row, &input, &|| true).unwrap().unwrap()).unwrap(),
        serde_json::to_value(proposal()).unwrap()
    );
    assert!(
        q.cache_proposal(
            &row,
            &input,
            &ImportedExtraction {
                schema_version: 1,
                items: vec![]
            },
            &|| true
        )
        .is_err()
    );
    let done = q.transition(&row, completed(), &epochs()).unwrap();
    assert_eq!(count(&db, "mem_import_chunks"), 0);
    assert!(q.transition(&row, completed(), &epochs()).is_err());
    drop(q);
    drop(db);
    let (_db, q) = open(temp.path(), allowed);
    assert_eq!(
        q.enqueue(
            batch,
            item,
            input.reference.source.clone(),
            input.reference.source_revision.clone(),
            &epochs()
        )
        .unwrap(),
        done
    );
    assert!(
        q.transition(
            &done,
            MemoryJobUpdate::state(MemoryJobState::Queued),
            &epochs()
        )
        .is_err()
    );
}
#[test]
fn revoked_or_cancelled_work_cannot_read_or_recreate_proposal_cache() {
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let (db, q) = open(temp.path(), allowed.clone());
    let input = input();
    let row = running(&q, RunId::new(), RunId::new(), &input);
    q.cache_proposal(&row, &input, &proposal(), &|| true)
        .unwrap();
    allowed.store(false, Ordering::Release);
    assert!(q.batch(row.batch).unwrap().is_empty());
    assert!(q.cached_proposal(&row, &input, &|| true).is_err());
    assert!(q.transition(&row, completed(), &epochs()).is_err());
    let cancelled = q
        .transition(
            &row,
            MemoryJobUpdate::state(MemoryJobState::Cancelled),
            &epochs(),
        )
        .unwrap();
    assert_eq!(count(&db, "mem_import_chunks"), 0);
    allowed.store(true, Ordering::Release);
    assert!(
        q.cache_proposal(&row, &input, &proposal(), &|| true)
            .is_err()
    );
    assert!(q.cached_proposal(&row, &input, &|| true).is_err());
    assert!(
        q.transition(
            &cancelled,
            MemoryJobUpdate::state(MemoryJobState::Queued),
            &epochs()
        )
        .is_err()
    );
    assert_eq!(count(&db, "mem_import_chunks"), 0);
}
#[test]
fn new_source_or_model_binding_cannot_inherit_old_proposals_or_success() {
    let temp = tempfile::tempdir().unwrap();
    let (db, q) = open(temp.path(), Arc::new(AtomicBool::new(true)));
    let mut input = input();
    let row = running(&q, RunId::new(), RunId::new(), &input);
    q.cache_proposal(&row, &input, &proposal(), &|| true)
        .unwrap();
    let pending = q
        .transition(
            &row,
            MemoryJobUpdate::state(MemoryJobState::Queued),
            &epochs(),
        )
        .unwrap();
    let newer = q
        .transition(
            &pending,
            MemoryJobUpdate {
                state: MemoryJobState::Running,
                binding: Some(binding(2)),
                result: None,
                failure: None,
            },
            &epochs(),
        )
        .unwrap();
    assert!(
        q.cached_proposal(&newer, &input, &|| true)
            .unwrap()
            .is_none()
    );
    input.reference.source_revision.number += 1;
    input.reference.source_revision.revision_id = RevisionId::new();
    let fresh = q
        .enqueue(
            row.batch,
            row.item,
            input.reference.source.clone(),
            input.reference.source_revision.clone(),
            &epochs(),
        )
        .unwrap();
    assert_eq!(fresh.state, MemoryJobState::Queued);
    assert!(fresh.result.is_none());
    assert_eq!(count(&db, "mem_import_chunks"), 0);
    assert!(q.transition(&newer, completed(), &epochs()).is_err());
}
#[test]
fn waiting_is_read_only_when_unchanged_and_retry_or_result_must_obey_state_machine() {
    let temp = tempfile::tempdir().unwrap();
    let (db, q) = open(temp.path(), Arc::new(AtomicBool::new(true)));
    let input = input();
    let row = q
        .enqueue(
            RunId::new(),
            RunId::new(),
            input.reference.source.clone(),
            input.reference.source_revision.clone(),
            &epochs(),
        )
        .unwrap();
    let waiting = q
        .transition(
            &row,
            MemoryJobUpdate::state(MemoryJobState::WaitingPermission),
            &epochs(),
        )
        .unwrap();
    let seq = db.memory_seq().unwrap();
    assert_eq!(
        q.transition(
            &waiting,
            MemoryJobUpdate::state(MemoryJobState::WaitingPermission),
            &epochs()
        )
        .unwrap(),
        waiting
    );
    assert_eq!(db.memory_seq().unwrap(), seq);
    assert_eq!(waiting.attempt, 1);
    assert!(q.transition(&waiting, completed(), &epochs()).is_err());
    assert!(
        q.transition(
            &waiting,
            MemoryJobUpdate::state(MemoryJobState::Running),
            &epochs()
        )
        .is_err()
    );
    let row = q
        .transition(
            &waiting,
            MemoryJobUpdate {
                state: MemoryJobState::Running,
                binding: Some(binding(1)),
                result: None,
                failure: None,
            },
            &epochs(),
        )
        .unwrap();
    let mut bad = completed();
    bad.result.as_mut().unwrap().complete = false;
    assert!(q.transition(&row, bad, &epochs()).is_err());
    let failed = q
        .transition(
            &row,
            MemoryJobUpdate {
                state: MemoryJobState::Failed,
                binding: None,
                result: None,
                failure: Some(MemoryJobFailure::ModelUnavailable),
            },
            &epochs(),
        )
        .unwrap();
    let retry = q
        .transition(
            &failed,
            MemoryJobUpdate::state(MemoryJobState::Queued),
            &epochs(),
        )
        .unwrap();
    assert_eq!(retry.attempt, 2);
}
#[test]
fn r1_and_foreign_item_sources_never_enter_durable_chunk_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let (db, q) = open(temp.path(), Arc::new(AtomicBool::new(true)));
    let mut input = input();
    let row = running(&q, RunId::new(), RunId::new(), &input);
    input.use_scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    assert!(
        q.cache_proposal(&row, &input, &proposal(), &|| true)
            .is_err()
    );
    input.use_scope = UseScope::LongTerm;
    input.reference.source.sequence += 1;
    assert!(
        q.cache_proposal(&row, &input, &proposal(), &|| true)
            .is_err()
    );
    assert_eq!(count(&db, "mem_import_chunks"), 0);
}

#[test]
fn cache_capacity_is_bounded_and_cancellation_releases_the_reserved_recovery_space() {
    let temp = tempfile::tempdir().unwrap();
    let (db, q) = open(temp.path(), Arc::new(AtomicBool::new(true)));
    let input = input();
    let row = running(&q, RunId::new(), RunId::new(), &input);
    let spec = CommandSpec {
        idempotency_key: "authored-capacity-control".into(),
        input_hash: "a".repeat(64),
        epochs: epochs(),
        compare_and_swap: vec![],
    };
    db.module_writer("MEM").unwrap().command(&spec,||Ok(()),|tx|{
        tx.execute("WITH RECURSIVE n(v) AS (SELECT 1 UNION ALL SELECT v+1 FROM n WHERE v<8192) INSERT INTO mem_import_chunks SELECT 'capacity-'||v,?1,?2,?3,'{}' FROM n",[row.item.to_string(),row.source.idempotency_key(),row.source_revision.revision_id.to_string()])?;Ok(serde_json::json!(true))
    }).unwrap();
    assert_eq!(count(&db, "mem_import_chunks"), 8192);
    assert!(
        q.cache_proposal(&row, &input, &proposal(), &|| true)
            .is_err()
    );
    q.transition(
        &row,
        MemoryJobUpdate::state(MemoryJobState::Cancelled),
        &epochs(),
    )
    .unwrap();
    assert_eq!(count(&db, "mem_import_chunks"), 0);
}

#[test]
fn cancelling_partial_or_failed_work_also_releases_its_recovery_proposal(){
    for state in [MemoryJobState::Partial,MemoryJobState::Failed]{
        let temp=tempfile::tempdir().unwrap();let(db,q)=open(temp.path(),Arc::new(AtomicBool::new(true)));let input=input();let row=running(&q,RunId::new(),RunId::new(),&input);q.cache_proposal(&row,&input,&proposal(),&||true).unwrap();
        let update=if state==MemoryJobState::Partial{let mut u=completed();u.state=state;let result=u.result.as_mut().unwrap();result.complete=false;result.input_chunks=2;u}else{MemoryJobUpdate{state,binding:None,result:None,failure:Some(MemoryJobFailure::ModelUnavailable)}};
        let row=q.transition(&row,update,&epochs()).unwrap();assert_eq!(count(&db,"mem_import_chunks"),1);let cancelled=q.transition(&row,MemoryJobUpdate::state(MemoryJobState::Cancelled),&epochs()).unwrap();assert_eq!(count(&db,"mem_import_chunks"),0);assert!(cancelled.result.is_none());assert!(q.transition(&cancelled,MemoryJobUpdate::state(MemoryJobState::Queued),&epochs()).is_err());
    }
}

#[path = "../../memory/tests/common/mod.rs"]
mod common;
#[test]
fn actual_source_deletion_purges_queue_and_cached_quotes_through_the_mem_lifecycle_owner() {
    use memoweave_domain::ports::*;
    use memoweave_ingestion::*;
    use memoweave_memory::MemoryRepository;
    let temp = tempfile::tempdir().unwrap();
    let (db, _) = open(temp.path(), Arc::new(AtomicBool::new(true)));
    let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([88; 16]), [87; 32]);
    let sources = Arc::new(SourceStore::new(
        db.module_writer("ING").unwrap(),
        db.read_view(),
        Arc::new(BlobStore::new(temp.path().join("blobs"), &key).unwrap()),
        Arc::new(|_, _| true),
    ));
    let reference = common::source(&sources, "预算200.00元", 16, UseScope::LongTerm);
    let mut input = input();
    input.reference = reference;
    let gate = sources.clone();
    let q = ImportMemoryQueue::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        Arc::new(move |s, r| {
            gate.current(s, &UseScope::LongTerm)
                .is_ok_and(|v| v.revision == *r)
        }),
    );
    let row = running(&q, RunId::new(), RunId::new(), &input);
    q.cache_proposal(&row, &input, &proposal(), &|| true)
        .unwrap();
    assert_eq!(count(&db, "mem_import_chunks"), 1);
    let memory = MemoryRepository::new(
        db.module_writer("MEM").unwrap(),
        db.read_view(),
        sources.clone(),
        Arc::new(|_| true),
    )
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
            allowed_sources: vec![input.reference.source.clone()],
            purpose: "authored-import-recovery-deletion".into(),
        },
        targets: vec![input.reference.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    };
    sources.apply(&command).unwrap();
    assert!(memory.apply(&command).unwrap().complete);
    assert_eq!(count(&db, "mem_import_jobs"), 0);
    assert_eq!(count(&db, "mem_import_chunks"), 0);
    assert!(
        q.cache_proposal(&row, &input, &proposal(), &|| true)
            .is_err()
    );
    assert!(
        q.enqueue(
            row.batch,
            row.item,
            row.source,
            row.source_revision,
            &epochs()
        )
        .is_err()
    );
}

#[test]
fn thousand_item_cold_database_reopen_and_thirty_progress_queries_do_not_write() {
    use std::time::Instant;
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let batch = RunId::new();
    let (db, q) = open(temp.path(), allowed.clone());
    for _ in 0..1000 {
        let input = input();
        q.enqueue(
            batch,
            RunId::new(),
            input.reference.source,
            input.reference.source_revision,
            &epochs(),
        )
        .unwrap();
    }
    drop(q);
    drop(db);
    let at = Instant::now();
    let (db, q) = open(temp.path(), allowed);
    let reopened_ms = at.elapsed().as_secs_f64() * 1000.0;
    let before = db.memory_seq().unwrap();
    let at = Instant::now();
    assert_eq!(q.batch(batch).unwrap().len(), 1000);
    let first_query_ms = at.elapsed().as_secs_f64() * 1000.0;
    let mut samples = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        let rows = q.batch(batch).unwrap();
        assert_eq!(rows.len(), 1000);
        assert_eq!(
            rows.iter()
                .map(|r| r.item)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            1000
        );
        samples.push(at.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    assert_eq!(db.memory_seq().unwrap(), before);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::create_dir_all(root.join("artifacts/memory")).unwrap();
    let output = serde_json::json!({"authored_metadata_rows":1000,"actual_sqlcipher":true,"database_reopen_ms":reopened_ms,"first_query_ms":first_query_ms,"warm_samples":30,"warm_p50_ms":samples[14],"warm_p95_ms":samples[28],"warm_max_ms":samples[29],"extra_writes":0,"model_invoked":false,"OS_caches_cleared":false,"whole_card_accepted":false});
    std::fs::write(
        root.join("artifacts/memory/import-queue-performance.json"),
        serde_json::to_vec_pretty(&output).unwrap(),
    )
    .unwrap();
    println!("IMPORT_QUEUE_PERF {output}");
}
