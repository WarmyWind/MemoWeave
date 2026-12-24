use super::*;
use std::sync::atomic::AtomicUsize;

fn command(root: &Root, source: &EvidenceRef) -> LifecycleCommand {
    LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Reindex,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(&root.slot),
            allowed_sources: vec![source.source.clone()],
            purpose: "actual-ret-reassessment".into(),
        },
        targets: vec![source.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
    }
}
fn rows(root: &Root, table: &str) -> i64 {
    root.db
        .read_view()
        .query(|db| db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)))
        .unwrap()
}
#[test]
#[ignore = "independent debug storage measurement; controlled inputs, no model inference"]
fn retrieval_reassessment_debug_storage_cost() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::new(dir.path());
    let start = Instant::now();
    let mut sources = vec![];
    for i in 0..100 {
        let source = root.source(&format!("受控性能材料{i}：财务预算尚待核对。"), i);
        root.lexical
            .upsert(root.index_request(&source, &format!("perf-{i}")))
            .unwrap();
        sources.push(source);
    }
    let seed_ms = start.elapsed().as_secs_f64() * 1000.;
    let mut c = command(&root, &sources[0]);
    c.targets = sources.iter().map(|s| s.source.clone()).collect();
    c.scope.allowed_sources = c.targets.clone();
    let port = RetrievalLifecycle::new(root.lexical.clone(), root.semantic.clone())
        .with_authority(Arc::new(|_| true));
    let mut timings = vec![];
    for _ in 0..30 {
        let start = Instant::now();
        assert_eq!(port.inspect(&c).unwrap().len(), 100);
        timings.push(start.elapsed().as_secs_f64() * 1000.);
    }
    timings.sort_by(f64::total_cmp);
    let start = Instant::now();
    port.apply(&c).unwrap();
    let cleanup_ms = start.elapsed().as_secs_f64() * 1000.;
    assert_eq!(rows(&root, "ret_search_documents"), 0);
    println!(
        "RET_REASSESS_PERF {}",
        serde_json::json!({"sources":100,"lexical_documents":100,"semantic_documents":0,"inspect_samples":30,"inspect_p50_ms":timings[14],"inspect_p95_ms":timings[28],"cleanup_ms":cleanup_ms,"seed_ms":seed_ms,"profile":"debug","model_inference":false})
    );
}
struct ControlledEmbedding;
impl ModelProvider for ControlledEmbedding {
    fn capability(&self) -> Capability {
        Capability::Embedding
    }
    fn model_identity(&self) -> &str {
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    }
    fn infer(&self, r: &InferenceRequest) -> Result<InferenceResult, InferenceError> {
        let InferenceInput::TextBatch { texts, .. } = &r.input else {
            panic!("text only")
        };
        let vectors = texts
            .iter()
            .map(|_| {
                let mut v = vec![0.; 512];
                v[0] = 1.;
                v
            })
            .collect();
        Ok(InferenceResult {
            request_id: r.request_id,
            model_identity: r.model_identity.clone(),
            input_revision: r.input_revision.clone(),
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output: InferenceOutput::Embedding {
                vectors,
                dimension: 512,
                token_counts: texts.iter().map(|s| s.chars().count() as u32 + 2).collect(),
            },
            processing_ms: 0,
            warnings: vec![],
        })
    }
}
fn generation(root: &Root, documents: Vec<GenerationDocument>) {
    let plan = GenerationPlan {
        generation: RunId::new(),
        space: VectorSpace {
            model_identity: ControlledEmbedding.model_identity().into(),
            tokenizer_identity: "controlled-lifecycle-only".into(),
            dimension: 512,
            max_tokens: 512,
            chunker: CHUNKER_ID.into(),
        },
        expected_documents: documents.len() as u64,
        expected_manifest_sha256: generation_manifest(&documents).unwrap(),
        use_scope: UseScope::LongTerm,
        processing_epochs: epochs(&root.slot),
    };
    root.semantic.begin(plan.clone()).unwrap();
    for document in documents {
        root.semantic
            .upsert(
                &SemanticIndexRequest {
                    operation: JobId::new(),
                    generation: plan.generation,
                    document,
                    use_scope: UseScope::LongTerm,
                    processing_epochs: epochs(&root.slot),
                },
                &ControlledEmbedding,
            )
            .unwrap();
    }
    root.semantic
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
}
#[test]
fn actual_reindex_withdraws_indexes_then_allows_fresh_build_without_touching_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::new(dir.path());
    let a = root.source("来源A 财务预算重新处理", 1);
    let b = root.source("独立来源B 财务预算", 2);
    root.lexical
        .upsert(root.index_request(&a, "reindex-a"))
        .unwrap();
    root.lexical
        .upsert(root.index_request(&b, "reindex-b"))
        .unwrap();
    let docs = vec![
        GenerationDocument {
            key: "reindex-a".into(),
            reference: a.clone(),
            project: None,
        },
        GenerationDocument {
            key: "reindex-b".into(),
            reference: b.clone(),
            project: None,
        },
    ];
    generation(&root, docs.clone());
    let port = RetrievalLifecycle::new(root.lexical.clone(), root.semantic.clone())
        .with_authority(Arc::new(|_| true));
    assert!(port.capabilities().reassess);
    let c = command(&root, &a);
    assert!(port.apply(&c).unwrap().complete);
    assert_eq!(rows(&root, "ret_search_documents"), 1);
    assert_eq!(rows(&root, "ret_embeddings"), 1);
    assert!(root.semantic.active(&UseScope::LongTerm).is_err());
    assert!(root.sources.resolve(&a, &UseScope::LongTerm).is_ok());
    assert!(
        root.sources
            .raw_bytes(&a.source, &UseScope::LongTerm)
            .is_ok()
    );
    root.lexical
        .upsert(root.index_request(&a, "reindex-a"))
        .unwrap();
    generation(&root, docs);
    let seq = root.db.memory_seq().unwrap();
    assert!(port.apply(&c).unwrap().complete);
    assert_eq!(root.db.memory_seq().unwrap(), seq);
    assert_eq!(rows(&root, "ret_search_documents"), 2);
    assert_eq!(rows(&root, "ret_embeddings"), 3);
    assert!(root.semantic.active(&UseScope::LongTerm).is_ok());
    let mut conflict = c.clone();
    conflict.action = LifecycleAction::Delete;
    conflict.targets = vec![b.source.clone()];
    conflict.scope.allowed_sources = conflict.targets.clone();
    assert!(port.apply(&conflict).is_err());
    assert_eq!(root.db.memory_seq().unwrap(), seq);
    assert_eq!(rows(&root, "ret_search_documents"), 2);
    println!(
        "RET_REASSESS actual_sqlcipher=true controlled_embedding=true fresh_generation=true source_preserved=true exact_replay_writes=0 conflicting_replay_mutations=0 shared_generation_retired=true"
    );
}
#[test]
fn final_authority_loss_rolls_back_index_mutation_and_requires_fresh_grant() {
    let dir = tempfile::tempdir().unwrap();
    let root = Root::new(dir.path());
    let a = root.source("最终提交授权检查", 1);
    root.lexical
        .upsert(root.index_request(&a, "gate-a"))
        .unwrap();
    let c = command(&root, &a);
    let calls = Arc::new(AtomicUsize::new(0));
    let gate_calls = calls.clone();
    let port = RetrievalLifecycle::new(root.lexical.clone(), root.semantic.clone()).with_authority(
        Arc::new(move |_| gate_calls.fetch_add(1, Ordering::SeqCst) < 5),
    );
    assert!(port.apply(&c).is_err());
    assert!(calls.load(Ordering::SeqCst) >= 6);
    assert_eq!(rows(&root, "ret_search_documents"), 1);
    let complete: bool = root
        .db
        .read_view()
        .query(|db| {
            db.query_row(
                "SELECT complete FROM ret_lifecycle_operations WHERE operation_id=?1",
                [c.operation_id.to_string()],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert!(!complete);
    let current = RetrievalLifecycle::new(root.lexical.clone(), root.semantic.clone())
        .with_authority(Arc::new(|_| true));
    assert!(current.apply(&c).unwrap().complete);
    assert_eq!(rows(&root, "ret_search_documents"), 0);
    let legacy = RetrievalLifecycle::new(root.lexical.clone(), root.semantic.clone());
    assert!(!legacy.capabilities().reassess);
    assert!(legacy.apply(&command(&root, &a)).is_err());
    let mut empty = command(&root, &a);
    empty.targets.clear();
    assert!(current.apply(&empty).is_err());
}
