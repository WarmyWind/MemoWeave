//! Retrieval-port latency for a repeated four-document corpus at vector scale.
use super::*;
use memoweave_model_gateway::{
    BoundModelInput, Capability, InferenceError, InferenceInput, InferenceOutput, InferenceRequest,
    InferenceResult, JobBoundLocalProvider, LocalProvider, ModelJobPermit, ModelProvider,
    config_for_install,
};
use memoweave_retrieval::{
    index_generation::{
        CHUNKER_ID, GenerationDocument, GenerationPlan, VectorSpace, generation_manifest,
    },
    semantic::{SemanticIndex, SemanticIndexRequest},
};

struct ScaleVector(String);
impl ModelProvider for ScaleVector {
    fn capability(&self) -> Capability {
        Capability::Embedding
    }

    fn model_identity(&self) -> &str {
        &self.0
    }

    fn infer(
        &self,
        request: &InferenceRequest,
    ) -> std::result::Result<InferenceResult, InferenceError> {
        let InferenceInput::TextBatch { texts, .. } = &request.input else {
            panic!("expected embedding query")
        };
        let mut vector = vec![0.; 512];
        vector[0] = 1.;
        Ok(InferenceResult {
            request_id: request.request_id,
            model_identity: self.0.clone(),
            input_revision: request.input_revision.clone(),
            epochs: request.epochs.clone(),
            use_scope: request.use_scope.clone(),
            output: InferenceOutput::Embedding {
                vectors: vec![vector; texts.len()],
                dimension: 512,
                token_counts: texts
                    .iter()
                    .map(|text| text.chars().count() as u32 + 2)
                    .collect(),
            },
            processing_ms: 0,
            warnings: vec![],
        })
    }
}

fn bound_bge(
    local: &Arc<LocalProvider>,
    job: JobId,
    reference: &EvidenceRef,
    sources: &Arc<SourceStore>,
) -> JobBoundLocalProvider {
    let sources = sources.clone();
    JobBoundLocalProvider::new(
        local.clone(),
        ModelJobPermit {
            job,
            epochs: epochs(),
            use_scope: UseScope::LongTerm,
            inputs: vec![BoundModelInput {
                source: reference.source.clone(),
                revision: reference.source_revision.clone(),
            }],
        },
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |permit| {
            permit.inputs.iter().all(|input| {
                sources
                    .current(&input.source, &permit.use_scope)
                    .is_ok_and(|current| current.revision == input.revision)
            })
        }),
    )
    .unwrap()
}

#[test]
#[ignore = "actual 100k-vector hybrid retrieval with hash-pinned public excerpts"]
fn hundred_thousand_vectors_current_object_and_hybrid_latency() {
    let workspace = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let local = std::env::var_os("MEMOWEAVE_HYBRID_BGE_PYTHON").map(|python| {
        let start = Instant::now();
        let worker =
            LocalProvider::open(config_for_install(&workspace, python.into(), "embedding"))
                .unwrap();
        (Arc::new(worker), start.elapsed().as_secs_f64() * 1000.)
    });
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(workspace.join("evals/fixtures/public/retrieval-docs.lock.json")).unwrap(),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let bank = Setup::new(temp.path());
    let alternate = EntityId::new();
    bank.memory
        .create_entity(
            Entity {
                id: alternate,
                kind: EntityKind::Project,
                name: "独立检索范围".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs(),
        )
        .unwrap();
    let marker = "公开工作资料核对";
    let sources = manifest["assets"]
        .as_array()
        .unwrap()
        .iter()
        .take(4)
        .enumerate()
        .map(|(index, asset)| {
            let bytes =
                std::fs::read(workspace.join(asset["relative_path"].as_str().unwrap())).unwrap();
            assert_eq!(asset["sha256"], format!("{:x}", Sha256::digest(&bytes)));
            let excerpt: String = std::str::from_utf8(&bytes)
                .unwrap()
                .chars()
                .take(if local.is_some() { 160 } else { 640 })
                .collect();
            let reference = bank.source(
                &format!("{marker} 文档{index}\n{excerpt}"),
                OccurrenceTime::Known {
                    at: at(10 + index as u32),
                },
                UseScope::LongTerm,
            );
            let project = if index < 2 { bank.project } else { alternate };
            bank.lexical
                .upsert(IndexRequest {
                    operation: RunId::new(),
                    document_key: format!("hybrid-lexical-{index}"),
                    reference: reference.clone(),
                    project: Some(project),
                    catalog_ids: vec![bank.object.entity_id],
                    use_scope: UseScope::LongTerm,
                    processing_epochs: epochs(),
                })
                .unwrap();
            (reference, project)
        })
        .collect::<Vec<_>>();
    assert_eq!(sources.len(), 4);
    let event = bank.event(sources[0].0.clone(), UseScope::LongTerm, vec![]);
    let documents = (0..100_000)
        .map(|index| {
            let (reference, project) = &sources[index % sources.len()];
            GenerationDocument {
                key: format!("hybrid-scale-{index:06}"),
                reference: reference.clone(),
                project: Some(*project),
            }
        })
        .collect::<Vec<_>>();
    let semantic = Arc::new(SemanticIndex::new(
        bank.db.module_writer("RET").unwrap(),
        bank.db.read_view(),
        bank.sources.clone(),
        bank.memory.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let space = local.as_ref().map_or_else(
        || VectorSpace {
            model_identity: "c".repeat(64),
            tokenizer_identity: "hybrid-scale-fixture".into(),
            dimension: 512,
            max_tokens: 512,
            chunker: CHUNKER_ID.into(),
        },
        |(worker, _)| VectorSpace::from_manifest(worker.manifest()).unwrap(),
    );
    let plan = GenerationPlan {
        generation: RunId::new(),
        space,
        expected_documents: documents.len() as u64,
        expected_manifest_sha256: generation_manifest(&documents).unwrap(),
        use_scope: UseScope::LongTerm,
        processing_epochs: epochs(),
    };
    semantic.begin(plan.clone()).unwrap();
    let seed_count = if local.is_some() { sources.len() } else { 0 };
    let building = Instant::now();
    if let Some((worker, _)) = &local {
        for document in &documents[..seed_count] {
            let job = JobId::new();
            assert_eq!(
                semantic
                    .upsert(
                        &SemanticIndexRequest {
                            operation: job,
                            generation: plan.generation,
                            document: document.clone(),
                            use_scope: UseScope::LongTerm,
                            processing_epochs: epochs(),
                        },
                        &bound_bge(worker, job, &document.reference, &bank.sources)
                    )
                    .unwrap(),
                1
            );
        }
    }
    let seeds = bank
        .db
        .read_view()
        .query(|db| {
            db.query_map(
                "SELECT vector FROM ret_embeddings WHERE generation_id=?1 ORDER BY document_key",
                [plan.generation.to_string()],
                |row| row.get::<_, Vec<u8>>(0),
            )
        })
        .unwrap();
    assert_eq!(seeds.len(), seed_count);
    vector_scale_fixture::populate(&bank.db, &plan, &documents[seed_count..], &seeds);
    semantic
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let fixture_build_ms = building.elapsed().as_secs_f64() * 1000.;
    drop(documents);
    let provider = ScaleVector(plan.space.model_identity.clone());
    let hybrid = HybridSearch::new(
        bank.sources.clone(),
        bank.memory.clone(),
        bank.tasks.clone(),
        bank.outcomes.clone(),
        bank.lexical.clone(),
        Some(semantic.clone()),
        Arc::new(|_| true),
    );
    let query_reference = bank.source(
        marker,
        OccurrenceTime::Known { at: at(15) },
        UseScope::LongTerm,
    );
    let mut general = bank.hybrid_query(UseScope::LongTerm);
    general.lexical.query.text = marker.into();
    general.lexical.query.project_hint = None;
    general.query_source = Some(query_reference);
    let mut selected = general.clone();
    selected.lexical.query.project_hint = Some(bank.project);
    selected.object_ids = vec![bank.object.entity_id];
    selected.work_events = vec![event.id];
    let seq = bank.db.memory_seq().unwrap();
    let acquire = |query: &HybridQuery| {
        let mut request = query.clone();
        request.lexical.query.query_id = RunId::new();
        let start = Instant::now();
        let embedded = local.as_ref().map(|(worker, _)| {
            let job = request.lexical.query.query_id.as_uuid().try_into().unwrap();
            bound_bge(
                worker,
                job,
                request.query_source.as_ref().unwrap(),
                &bank.sources,
            )
        });
        let query_provider: &dyn ModelProvider = if let Some(embedded) = &embedded {
            embedded
        } else {
            &provider
        };
        let result = hybrid.search(&request, Some(query_provider)).unwrap();
        let bytes = serde_json::to_vec(&result).unwrap().len();
        (start.elapsed().as_secs_f64() * 1000., bytes, result)
    };
    let (cold_ms, cold_bytes, cold) = acquire(&general);
    // Full-text returns a short quote around the match. Semantic retrieval
    // returns the larger indexed span, so prove both paths on the same source.
    for retriever in ["fulltext", "semantic"] {
        assert!(
            cold.evidence.iter().any(|row| {
                row.reference.source == sources[0].0.source && row.retrievers.contains(retriever)
            }),
            "{retriever} did not return the selected public source"
        );
    }
    assert!(
        cold.evidence
            .iter()
            .any(|row| row.project == Some(alternate))
    );
    let mut application_cold = vec![cold_ms];
    for _ in 1..5 {
        semantic.invalidate_vector_cache().unwrap();
        let (ms, _, result) = acquire(&general);
        assert_eq!(result.evidence.len(), cold.evidence.len());
        assert!(
            result
                .evidence
                .iter()
                .zip(&cold.evidence)
                .all(|(current, first)| {
                    current.reference == first.reference && current.retrievers == first.retrievers
                })
        );
        application_cold.push(ms);
    }
    let mut mixed = Vec::new();
    let mut object = Vec::new();
    let check_current_object = |result: &HybridResult| {
        assert_eq!(result.events.iter().map(|row| row.id).collect::<Vec<_>>(), vec![event.id]);
        assert!(!result.evidence.is_empty());
        assert!(result.evidence.iter().all(|row| row.project == Some(bank.project)));
        assert!(result.evidence.iter().any(|row| row.retrievers.contains("semantic")));
    };
    let mut application_cold_object = Vec::new();
    for _ in 0..5 {
        semantic.invalidate_vector_cache().unwrap();
        let (ms, _, result) = acquire(&selected);
        check_current_object(&result);
        application_cold_object.push(ms);
    }
    let (_, _, reopened_general) = acquire(&general);
    assert_eq!(reopened_general.evidence.len(), cold.evidence.len());
    assert!(reopened_general.evidence.iter().zip(&cold.evidence).all(|(after, before)| {
        after.reference == before.reference && after.retrievers == before.retrievers
    }));
    for _ in 0..24 {
        let (ms, _, result) = acquire(&selected);
        check_current_object(&result);
        object.push(ms);
        let (ms, _, result) = acquire(&general);
        assert!(
            result
                .evidence
                .iter()
                .any(|row| row.reference == sources[0].0)
        );
        mixed.push(ms);
    }
    assert_eq!(bank.db.memory_seq().unwrap(), seq);
    let stats = |mut samples: Vec<f64>| {
        samples.sort_by(f64::total_cmp);
        json!({"n":samples.len(),"p50_ms":samples[(samples.len() * 50).div_ceil(100) - 1],"p95_ms":samples[(samples.len() * 95).div_ceil(100) - 1],"max_ms":samples.last().unwrap()})
    };
    let report = json!({
        "actual_hybrid_sqlcipher":true,"public_excerpts":4,"projects":2,"vectors":100_000,"dimension":512,
        "fixture_build_ms":fixture_build_ms,"first_hybrid_ms":cold_ms,"first_serialized_response_bytes":cold_bytes,
        "application_cache_cold":stats(application_cold),"current_object_cache_cold":stats(application_cold_object),"current_object":stats(object),"hybrid":stats(mixed),"same_known_event":true,"other_project_citations_in_object_scope":0,
        "extra_database_writes":0,"actual_embedding_inference":local.is_some(),"device_is_frozen_acceptance_host":false,
        "actual_distinct_embedding_passages":seed_count,
        "model_identity":local.as_ref().map(|_| plan.space.model_identity.as_str()),
        "local_provider_setup_ms":local.as_ref().map(|(_, ms)| ms),
        "scope":"Native storage, rank fusion and exact source verification. Current object is explicitly selected. Four public excerpts repeated to vector scale. Five cold queries per mode begin with an empty application cache with OS pages retained. The following unrestricted query must still find evidence in both projects.",
    });
    let name = if local.is_some() {
        "hybrid-scale-real-bge.json"
    } else {
        "hybrid-scale.json"
    };
    let output = workspace.join("artifacts/retrieval").join(name);
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    std::fs::write(output, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    println!("HYBRID_SCALE {report}");
}
