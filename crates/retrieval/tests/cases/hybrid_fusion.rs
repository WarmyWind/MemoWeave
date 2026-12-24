//! Deterministic provider tests combination logic, not embedding quality.
use super::*;
use memoweave_model_gateway::*;
use memoweave_retrieval::{index_generation::*, semantic::*};
struct FixtureVectors;
impl ModelProvider for FixtureVectors {
    fn capability(&self) -> Capability {
        Capability::Embedding
    }
    fn model_identity(&self) -> &str {
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    }
    fn infer(&self, r: &InferenceRequest) -> std::result::Result<InferenceResult, InferenceError> {
        let InferenceInput::TextBatch { texts, .. } = &r.input else {
            panic!("text batch");
        };
        Ok(InferenceResult {
            request_id: r.request_id,
            model_identity: r.model_identity.clone(),
            input_revision: r.input_revision.clone(),
            epochs: r.epochs.clone(),
            use_scope: r.use_scope.clone(),
            output: InferenceOutput::Embedding {
                vectors: texts
                    .iter()
                    .map(|_| {
                        let mut v = vec![0.; 512];
                        v[0] = 1.;
                        v
                    })
                    .collect(),
                dimension: 512,
                token_counts: texts.iter().map(|t| t.chars().count() as u32 + 2).collect(),
            },
            processing_ms: 0,
            warnings: vec![],
        })
    }
}
#[test]
fn actual_indexes_rrf_combine_two_ports_and_duplicate_document_key_adds_no_support() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    let provider = FixtureVectors;
    let r = s.source(
        "灯塔预算核对",
        OccurrenceTime::Known { at: at(12) },
        scope.clone(),
    );
    let other = s.source(
        "另外一份工作方法资料",
        OccurrenceTime::Known { at: at(12) },
        scope.clone(),
    );
    for key in ["same-a", "same-b"] {
        s.lexical
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: key.into(),
                reference: r.clone(),
                project: Some(s.project),
                catalog_ids: vec![s.project],
                use_scope: scope.clone(),
                processing_epochs: epochs(),
            })
            .unwrap();
    }
    let docs = vec![
        GenerationDocument {
            key: "same-a".into(),
            reference: r.clone(),
            project: Some(s.project),
        },
        GenerationDocument {
            key: "same-b".into(),
            reference: r.clone(),
            project: Some(s.project),
        },
        GenerationDocument {
            key: "other".into(),
            reference: other,
            project: Some(s.project),
        },
    ];
    let index = Arc::new(SemanticIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        s.memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let plan = GenerationPlan {
        generation: RunId::new(),
        space: VectorSpace {
            model_identity: provider.model_identity().into(),
            tokenizer_identity: "fixture-contract-not-real-model".into(),
            dimension: 512,
            max_tokens: 512,
            chunker: CHUNKER_ID.into(),
        },
        expected_documents: docs.len() as u64,
        expected_manifest_sha256: generation_manifest(&docs).unwrap(),
        use_scope: scope.clone(),
        processing_epochs: epochs(),
    };
    index.begin(plan.clone()).unwrap();
    for doc in docs {
        index
            .upsert(
                &SemanticIndexRequest {
                    operation: JobId::new(),
                    generation: plan.generation,
                    document: doc,
                    use_scope: scope.clone(),
                    processing_epochs: epochs(),
                },
                &provider,
            )
            .unwrap();
    }
    index.activate(plan.generation, &scope).unwrap();
    let hybrid = HybridSearch::new(
        s.sources.clone(),
        s.memory.clone(),
        s.tasks.clone(),
        s.outcomes.clone(),
        s.lexical.clone(),
        Some(index),
        Arc::new(|_| true),
    );
    let mut q = s.hybrid_query(scope.clone());
    q.lexical.query.text = "灯塔预算".into();
    q.query_source = Some(s.source(
        &q.lexical.query.text,
        OccurrenceTime::Known { at: at(12) },
        scope,
    ));
    let result = hybrid.search(&q, Some(&provider)).unwrap();
    assert_eq!(result.evidence.len(), 2);
    assert_eq!(result.evidence[0].reference, r);
    assert_eq!(
        result.evidence[0].retrievers,
        BTreeSet::from(["fulltext".into(), "semantic".into()])
    );
    assert!(result.evidence[0].reciprocal_rank > result.evidence[1].reciprocal_rank);
    assert_eq!(result.independent_source_groups, 2);
    assert!(
        !result
            .gaps
            .iter()
            .any(|g| g.code.contains("semantic_search_not"))
    );
}

#[test]
fn deleting_an_earlier_page_source_keeps_enumeration_complete_but_evidence_incomplete() {
    let dir = tempfile::tempdir().unwrap();
    let s = Setup::new(dir.path());
    let scope = UseScope::LongTerm;
    for i in 0..4 {
        let r = s.source(
            &format!("期间工作{i}"),
            OccurrenceTime::Known { at: at(11) },
            scope.clone(),
        );
        s.event(r, scope.clone(), vec![]);
    }
    let scanner = s.scanner();
    let start = scanner.begin(s.scan_request(scope.clone())).unwrap();
    let first = scanner
        .next(start.scan_id, &start.cursor, &scope, &epochs(), 2)
        .unwrap();
    s.sources
        .set_lifecycle(
            &first.events[0].event.event.evidence[0].reference.source,
            SourceLifecycle::Deleted,
        )
        .unwrap();
    let last = scanner
        .next(
            start.scan_id,
            first.next_cursor.as_ref().unwrap(),
            &scope,
            &epochs(),
            2,
        )
        .unwrap();
    assert!(last.enumeration_complete);
    assert!(!last.evidence_complete);
    assert!(
        last.gaps
            .iter()
            .any(|g| g.code == "earlier_page_event_currently_unavailable")
    );
    assert!(scanner.serialized_batch(&first).is_err());
}
