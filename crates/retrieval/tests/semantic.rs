#[path = "../../memory/tests/common/mod.rs"]
mod common;
#[path = "cases/public_semantic.rs"]
mod public_semantic;
#[path = "cases/semantic_scale.rs"]
mod semantic_scale;
#[path = "cases/semantic_scope.rs"]
mod semantic_scope;
#[path = "cases/vector_scale_fixture.rs"]
mod vector_scale_fixture;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::*;
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use memoweave_retrieval::{index_generation::*, semantic::*, *};
use memoweave_storage::*;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

struct FixtureEmbedding {
    identity: String,
    calls: AtomicUsize,
    maximum_chars: usize,
}
impl FixtureEmbedding {
    fn new(identity: &str, maximum_chars: usize) -> Self {
        Self {
            identity: identity.into(),
            calls: AtomicUsize::new(0),
            maximum_chars,
        }
    }
}
impl ModelProvider for FixtureEmbedding {
    fn capability(&self) -> Capability {
        Capability::Embedding
    }
    fn model_identity(&self) -> &str {
        &self.identity
    }
    fn infer(&self, r: &InferenceRequest) -> std::result::Result<InferenceResult, InferenceError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let InferenceInput::TextBatch { texts, .. } = &r.input else {
            panic!("text contract");
        };
        let truncates = texts.iter().any(|t| t.chars().count() > self.maximum_chars);
        let vectors = texts
            .iter()
            .map(|text| {
                let mut vector = vec![0.; 512];
                vector[if text.contains("预算") {
                    0
                } else if text.contains("打印") {
                    1
                } else {
                    2
                }] = 1.;
                vector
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
                token_counts: texts
                    .iter()
                    .map(|t| (t.chars().count() + 2).min(512) as u32)
                    .collect(),
            },
            processing_ms: 0,
            warnings: if truncates {
                vec!["input_truncated_512_tokens".into()]
            } else {
                vec![]
            },
        })
    }
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn space() -> VectorSpace {
    VectorSpace {
        model_identity: "a".repeat(64),
        tokenizer_identity: "fixture-tokenizer-not-real-inference".into(),
        dimension: 512,
        max_tokens: 512,
        chunker: CHUNKER_ID.into(),
    }
}
struct Setup {
    db: Storage,
    sources: Arc<SourceStore>,
    index: SemanticIndex,
    projects: Vec<EntityId>,
    allowed: Arc<AtomicBool>,
    query_allowed: Arc<AtomicBool>,
    denied_sources: Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
}
impl Setup {
    fn new(path: &Path) -> Self {
        let mut registry = MigrationRegistry::default();
        for registration in [
            memoweave_ingestion::migration(),
            memoweave_ingestion::binary_retention_migration(),
            memoweave_ingestion::canonical_links::canonical_links_migration(),
            memoweave_ingestion::lifecycle_migration(),
            memoweave_memory::migration(),
            memoweave_memory::lifecycle::lifecycle_migration(),
            memoweave_memory::proposal_migration(),
            memoweave_retrieval::migration(),
            semantic_migration(),
            memoweave_retrieval::lifecycle::lifecycle_migration(),
            memoweave_retrieval::exact_term_document_migration(),
            memoweave_retrieval::lifecycle::text_expiry_migration(),
        ] {
            registry.register(registration).unwrap();
        }
        let key = ProfileKey::from_bytes(uuid::Uuid::from_bytes([83; 16]), [84; 32]);
        let db =
            Storage::open(path.join("main.db"), key.database_key().unwrap(), &registry).unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let a = allowed.clone();
        let denied_sources = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
        let denied = denied_sources.clone();
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(path.join("blobs"), &key).unwrap()),
            Arc::new(move |record, _| {
                a.load(Ordering::SeqCst)
                    && !denied
                        .lock()
                        .unwrap()
                        .contains(&record.source.idempotency_key())
            }),
        ));
        let memory = Arc::new(
            MemoryRepository::new(
                db.module_writer("MEM").unwrap(),
                db.read_view(),
                sources.clone(),
                Arc::new(|_| true),
            )
            .unwrap(),
        );
        let mut projects = vec![];
        for name in ["灯塔", "青禾"] {
            let id = EntityId::new();
            memory
                .create_entity(
                    Entity {
                        id,
                        kind: EntityKind::Project,
                        name: name.into(),
                        scope_project: None,
                        aliases: vec![],
                        redirected_to: None,
                    },
                    epochs(),
                )
                .unwrap();
            projects.push(id);
        }
        let query_allowed = Arc::new(AtomicBool::new(true));
        let q = query_allowed.clone();
        let index = SemanticIndex::new(
            db.module_writer("RET").unwrap(),
            db.read_view(),
            sources.clone(),
            memory,
            Arc::new(|_| true),
            Arc::new(|_| true),
            Arc::new(move |_| q.load(Ordering::SeqCst)),
        );
        Self {
            db,
            sources,
            index,
            projects,
            allowed,
            query_allowed,
            denied_sources,
        }
    }
    fn document(
        &self,
        key: &str,
        text: &str,
        project: usize,
        scope: UseScope,
    ) -> GenerationDocument {
        GenerationDocument {
            key: key.into(),
            reference: common::source(&self.sources, text, 13, scope),
            project: Some(self.projects[project]),
        }
    }
    fn plan(
        &self,
        documents: &[GenerationDocument],
        scope: UseScope,
        space: VectorSpace,
    ) -> GenerationPlan {
        GenerationPlan {
            generation: RunId::new(),
            space,
            expected_documents: documents.len() as u64,
            expected_manifest_sha256: generation_manifest(documents).unwrap(),
            use_scope: scope,
            processing_epochs: epochs(),
        }
    }
    fn insert(
        &self,
        plan: &GenerationPlan,
        document: &GenerationDocument,
        provider: &dyn ModelProvider,
    ) -> usize {
        self.index
            .upsert(
                &SemanticIndexRequest {
                    operation: JobId::new(),
                    generation: plan.generation,
                    document: document.clone(),
                    use_scope: plan.use_scope.clone(),
                    processing_epochs: epochs(),
                },
                provider,
            )
            .unwrap()
    }
    fn query(&self, text: &str, project: Option<usize>, scope: UseScope) -> SemanticQuery {
        SemanticQuery {
            operation_use_scope: None,
            input_use_scope: None,
            query: QuerySpec {
                schema_version: 1,
                query_id: RunId::new(),
                revision: 1,
                text: text.into(),
                event_refs: vec![],
                project_hint: project.map(|p| self.projects[p]),
                period: None,
                known_at: None,
                use_scope: scope.clone(),
            },
            query_source: common::source(&self.sources, text, 13, scope),
            processing_epochs: epochs(),
            limit: 20,
            ephemeral_query: false,
        }
    }
}

#[test]
fn elapsed_text_deadline_removes_only_matching_search_projections_and_replays() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let documents = [
        s.document("expired-budget", "预算甲无效。", 0, UseScope::LongTerm),
        s.document("retained-print", "打印乙完成。", 0, UseScope::LongTerm),
    ];
    let plan = s.plan(&documents, UseScope::LongTerm, space());
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 480);
    s.index.begin(plan.clone()).unwrap();
    let memory = Arc::new(
        MemoryRepository::new(
            s.db.module_writer("MEM").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let lexical = Arc::new(FulltextIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        memory,
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    for document in &documents {
        s.insert(&plan, document, &provider);
        lexical
            .upsert(IndexRequest {
                operation: RunId::new(),
                document_key: document.key.clone(),
                reference: document.reference.clone(),
                project: document.project,
                catalog_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            })
            .unwrap();
    }
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let semantic = Arc::new(s.index);
    let port = memoweave_retrieval::lifecycle::RetrievalLifecycle::new(lexical, semantic.clone());
    let target = &documents[0].reference.source;
    let rows = |sql: &str, key: &str| -> i64 {
        s.db.read_view()
            .query(|c| c.query_row(sql, [key], |r| r.get(0)))
            .unwrap()
    };
    let terms = "SELECT count(*) FROM ret_exact_terms WHERE document_key=?1";
    let vectors = "SELECT count(*) FROM ret_embeddings WHERE document_key=?1";
    let table_docs = "SELECT count(*) FROM ret_search_documents WHERE document_key=?1";
    assert!(rows(terms, &documents[0].key) > 0);
    assert!(rows(vectors, &documents[0].key) > 0);
    assert!(
        port.expire_text_if_due(target, 1, epochs(), || false)
            .is_err()
    );
    assert_eq!(rows(table_docs, &documents[0].key), 1);
    let start = std::time::Instant::now();
    let result = port
        .expire_text_if_due(target, 1, epochs(), || true)
        .unwrap();
    let elapsed = start.elapsed().as_micros();
    assert_eq!(
        (
            result.lexical_documents,
            result.semantic_documents,
            result.affected_generations
        ),
        (1, 1, 1)
    );
    assert!(semantic.active(&UseScope::LongTerm).is_err());
    assert_eq!(rows(terms, &documents[0].key), 0);
    assert_eq!(rows(vectors, &documents[0].key), 0);
    assert_eq!(rows(table_docs, &documents[0].key), 0);
    assert_eq!(rows(table_docs, &documents[1].key), 1);
    assert!(rows(terms, &documents[1].key) > 0 && rows(vectors, &documents[1].key) > 0);
    assert_eq!(
        s.sources.raw_bytes(target, &UseScope::LongTerm).unwrap(),
        "预算甲无效。".as_bytes()
    );
    let seq = s.db.memory_seq().unwrap();
    let replay = port
        .expire_text_if_due(target, 1, epochs(), || true)
        .unwrap();
    assert_eq!(replay.semantic_documents, 1);
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    println!(
        "RET_TEXT_EXPIRY lexical=1 semantic=1 affected_generations=1 retained_unrelated=true raw_retained=true replay_seq_unchanged=true duration_us={elapsed}"
    );
}

#[test]
fn dependent_text_expiry_preserves_other_text_kinds_and_newer_generations() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let scope = UseScope::LongTerm;
    let parent = s.document("parent", "到期依据。", 0, scope.clone());
    let original = s.document("original", "独立原件。", 0, scope.clone());
    let latest = s
        .sources
        .current(&original.reference.source, &scope)
        .unwrap();
    let publish = |current: &SourceRecord, units: Vec<(DocumentUnit, &str)>| {
        s.sources
            .publish_representation(
                &current.source,
                &current.revision,
                RepresentationView {
                    source: current.source.clone(),
                    revision: current.revision.clone(),
                    units: units
                        .into_iter()
                        .map(|(unit, text)| ParsedUnit {
                            unit,
                            text: text.into(),
                            audio_range: None,
                        })
                        .collect(),
                    gaps: vec![],
                    image_layout: None,
                    audio_layout: Some(AudioLayout {
                        samples_per_channel: 16000,
                        sample_rate: 16000,
                        channels: 1,
                    }),
                    extensions: vec![],
                },
                false,
            )
            .unwrap()
    };
    let transcript = DocumentUnit::TranscriptSegment {
        segment_zero_based: 0,
    };
    let mixed = publish(
        &latest,
        vec![
            (DocumentUnit::Text, "旧预算摘要"),
            (transcript.clone(), "独立打印转录"),
        ],
    );
    let document =
        |key: &str, record: &SourceRecord, unit: DocumentUnit, text: &str| GenerationDocument {
            key: key.into(),
            project: original.project,
            reference: EvidenceRef {
                source: record.source.clone(),
                source_revision: record.revision.clone(),
                locator: EvidenceLocator::Text {
                    unit,
                    start_char: 0,
                    end_char: text.chars().count() as u32,
                },
            },
        };
    let expired = document(
        "dependent-excerpt",
        &mixed,
        DocumentUnit::Text,
        "旧预算摘要",
    );
    let speech = document("independent-transcript", &mixed, transcript, "独立打印转录");
    let memory = Arc::new(
        MemoryRepository::new(
            s.db.module_writer("MEM").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let lexical = Arc::new(FulltextIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        memory,
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let provider = FixtureEmbedding::new(&space().model_identity, 480);
    let index = |documents: &[GenerationDocument]| {
        let plan = s.plan(documents, scope.clone(), space());
        s.index.begin(plan.clone()).unwrap();
        for item in documents {
            s.insert(&plan, item, &provider);
            lexical
                .upsert(IndexRequest {
                    operation: RunId::new(),
                    document_key: item.key.clone(),
                    reference: item.reference.clone(),
                    project: item.project,
                    catalog_ids: vec![],
                    use_scope: scope.clone(),
                    processing_epochs: epochs(),
                })
                .unwrap();
        }
        s.index.activate(plan.generation, &scope).unwrap();
        plan
    };
    let old_generation = index(&[expired.clone(), speech.clone()]);
    let revised = publish(&mixed, vec![(DocumentUnit::Text, "较新独立纠正")]);
    let retained = document(
        "new-independent-excerpt",
        &revised,
        DocumentUnit::Text,
        "较新独立纠正",
    );
    let active_generation = index(std::slice::from_ref(&retained));
    let semantic = Arc::new(s.index);
    let port = memoweave_retrieval::lifecycle::RetrievalLifecycle::new(lexical, semantic.clone());
    let targets = [DependentTextImpact {
        source: mixed.source.clone(),
        revision: mixed.revision,
        transcript: false,
        excerpt: true,
    }];
    let parent = &parent.reference.source;
    let counts = |key: &str| -> (i64, i64, i64, i64) {
        s.db.read_view()
            .query(|c| {
                c.query_row(
                    "SELECT (SELECT count(*) FROM ret_search_documents WHERE document_key=?1),
                    (SELECT count(*) FROM ret_exact_terms WHERE document_key=?1),
                    (SELECT count(*) FROM ret_semantic_documents WHERE document_key=?1),
                    (SELECT count(*) FROM ret_embeddings WHERE document_key=?1)",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
            })
            .unwrap()
    };
    let before = provider.calls.load(Ordering::SeqCst);
    for item in [&expired, &retained, &speech] {
        let count = counts(&item.key);
        assert!(count.0 == 1 && count.1 > 0 && count.2 == 1 && count.3 > 0);
    }
    let expired_rowid: i64 =
        s.db.read_view()
            .query(|db| {
                db.query_row(
                    "SELECT rowid FROM ret_search_documents WHERE document_key=?1",
                    [&expired.key],
                    |row| row.get(0),
                )
            })
            .unwrap();
    let fulltext_rows = || -> i64 {
        s.db.read_view()
            .query(|db| {
                db.query_row(
                    "SELECT count(*) FROM ret_fulltext WHERE rowid=?1",
                    [expired_rowid],
                    |row| row.get(0),
                )
            })
            .unwrap()
    };
    assert_eq!(fulltext_rows(), 1);
    let calls = std::cell::Cell::new(0);
    assert!(
        port.expire_dependent_text_if_due(parent, 1, &targets, epochs(), || {
            calls.set(calls.get() + 1);
            calls.get() < 4
        })
        .is_err()
    );
    assert_eq!(calls.get(), 4);
    let partial = counts(&expired.key);
    assert!(partial.0 == 0 && partial.1 == 0 && partial.2 == 1 && partial.3 > 0);
    assert_eq!(fulltext_rows(), 0);
    let started = std::time::Instant::now();
    let result = port
        .expire_dependent_text_if_due(parent, 1, &targets, epochs(), || true)
        .unwrap();
    let cleanup_ms = started.elapsed().as_secs_f64() * 1_000.;
    assert_eq!(
        (
            result.lexical_documents,
            result.semantic_documents,
            result.affected_generations
        ),
        (1, 1, 1)
    );
    assert_eq!(counts(&expired.key), (0, 0, 0, 0));
    for control in [&retained, &speech] {
        let count = counts(&control.key);
        assert!(count.0 == 1 && count.1 > 0 && count.2 == 1 && count.3 > 0);
    }
    assert_ne!(old_generation.generation, active_generation.generation);
    assert_eq!(
        semantic.active(&scope).unwrap().plan.generation,
        active_generation.generation
    );
    let seq = s.db.memory_seq().unwrap();
    assert_eq!(
        port.expire_dependent_text_if_due(parent, 1, &targets, epochs(), || true)
            .unwrap()
            .semantic_documents,
        1
    );
    let mut wrong = targets.clone();
    wrong[0].transcript = true;
    assert!(
        port.expire_dependent_text_if_due(parent, 1, &wrong, epochs(), || true)
            .is_err()
    );
    assert_eq!(s.db.memory_seq().unwrap(), seq);
    assert_eq!(provider.calls.load(Ordering::SeqCst), before);
    println!(
        "RET_DEPENDENT_TEXT_EXPIRY lexical=1 semantic=1 affected_generation=1 retained_transcript=true newer_index_active=true resumed_after_lexical_commit=true changed_scope_rejected=true replay_writes=0 new_model_calls=0 resume_ms={cleanup_ms:.3}"
    );
}

#[test]
fn long_unicode_documents_cover_every_source_scalar_and_discard_truncated_vectors() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let text = "😀预算汉字\n".repeat(400);
    let doc = s.document("long", &text, 0, UseScope::LongTerm);
    let plan = s.plan(std::slice::from_ref(&doc), UseScope::LongTerm, space());
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 200);
    s.index.begin(plan.clone()).unwrap();
    let n = s.insert(&plan, &doc, &provider);
    assert!(n > 10);
    assert!(provider.calls.load(Ordering::SeqCst) >= 3);
    let rows =
        s.db.read_view()
            .query(|c| {
                c.query_map(
                    "SELECT metadata_json FROM ret_embeddings ORDER BY chunk_number",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .unwrap();
    let mut coverage = vec![false; text.chars().count()];
    for raw in rows {
        let meta: VectorMetadata = serde_json::from_str(&raw).unwrap();
        assert!(meta.token_count <= 202);
        let EvidenceLocator::Text {
            start_char,
            end_char,
            ..
        } = meta.reference.locator
        else {
            panic!("text");
        };
        for i in start_char..end_char {
            coverage[i as usize] = true;
        }
    }
    assert!(coverage.into_iter().all(|v| v));
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let calls = provider.calls.load(Ordering::SeqCst);
    s.insert(&plan, &doc, &provider);
    assert_eq!(provider.calls.load(Ordering::SeqCst), calls);
}

#[test]
fn only_complete_generations_activate_and_vectors_from_different_models_are_not_mixed() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let docs = vec![
        s.document("budget", "预算核对尚未完成。", 0, UseScope::LongTerm),
        s.document("print", "打印设备已检修。", 0, UseScope::LongTerm),
    ];
    let first = s.plan(&docs, UseScope::LongTerm, space());
    let provider = FixtureEmbedding::new(&first.space.model_identity, 480);
    s.index.begin(first.clone()).unwrap();
    s.insert(&first, &docs[0], &provider);
    assert!(
        s.index
            .activate(first.generation, &UseScope::LongTerm)
            .is_err()
    );
    assert!(s.index.active(&UseScope::LongTerm).is_err());
    assert!(s.index.has_vectors(&UseScope::LongTerm).is_err());
    s.insert(&first, &docs[1], &provider);
    s.index
        .activate(first.generation, &UseScope::LongTerm)
        .unwrap();
    let mut next_space = space();
    assert!(s.index.has_vectors(&UseScope::LongTerm).unwrap());
    next_space.model_identity = "b".repeat(64);
    let next = s.plan(&docs, UseScope::LongTerm, next_space);
    let changed = FixtureEmbedding::new(&next.space.model_identity, 480);
    s.index.begin(next.clone()).unwrap();
    s.insert(&next, &docs[0], &changed);
    let query = s.query("预算现在怎样？", Some(0), UseScope::LongTerm);
    let result = s.index.search(&query, &provider).unwrap();
    assert_eq!(result.generation, first.generation);
    assert_eq!(result.hits[0].document_key, "budget");
    assert!(s.index.search(&query, &changed).is_err());
    assert!(
        s.index
            .activate(next.generation, &UseScope::LongTerm)
            .is_err()
    );
    s.insert(&next, &docs[1], &changed);
    s.index
        .activate(next.generation, &UseScope::LongTerm)
        .unwrap();
    assert!(s.index.search(&query, &provider).is_err());
    assert_eq!(
        s.index.search(&query, &changed).unwrap().generation,
        next.generation
    );
    let pending = s.plan(&docs, UseScope::LongTerm, next.space.clone());
    s.index.begin(pending.clone()).unwrap();
    for doc in &docs {
        s.insert(&pending, doc, &changed);
    }
    s.sources
        .set_lifecycle(&docs[0].reference.source, SourceLifecycle::Deleted)
        .unwrap();
    assert!(
        s.index
            .activate(pending.generation, &UseScope::LongTerm)
            .is_err()
    );
    assert_eq!(
        s.index.active(&UseScope::LongTerm).unwrap().plan.generation,
        next.generation
    );
    let surviving = s.index.search(&query, &changed).unwrap();
    assert_eq!(surviving.compared_vectors, 1);
    assert!(surviving.hits.iter().all(|h| h.document_key != "budget"));
}

#[test]
fn project_and_current_source_permissions_filter_candidates_before_comparison() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let docs = vec![
        s.document("permitted", "预算核对。", 0, UseScope::LongTerm),
        s.document("other-project", "预算机密。", 1, UseScope::LongTerm),
    ];
    let plan = s.plan(&docs, UseScope::LongTerm, space());
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 480);
    s.index.begin(plan.clone()).unwrap();
    for d in &docs {
        s.insert(&plan, d, &provider);
    }
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let mut query = s.query("预算", Some(0), UseScope::LongTerm);
    let result = s.index.search(&query, &provider).unwrap();
    assert_eq!(result.compared_vectors, 1);
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].document_key, "permitted");
    s.denied_sources
        .lock()
        .unwrap()
        .insert(docs[0].reference.source.idempotency_key());
    s.index.invalidate_vector_cache().unwrap();
    assert_eq!(
        s.index.search(&query, &provider).unwrap().compared_vectors,
        0
    );
    s.denied_sources.lock().unwrap().clear();
    query.processing_epochs = Epochs {
        policy: 2,
        deletion: 1,
    };
    assert_eq!(
        s.index.search(&query, &provider).unwrap().compared_vectors,
        1
    );
    s.allowed.store(false, Ordering::SeqCst);
    assert!(s.index.serialized_search(&query, &provider).is_err());
    s.allowed.store(true, Ordering::SeqCst);
    s.query_allowed.store(false, Ordering::SeqCst);
    assert!(s.index.search(&query, &provider).is_err());
}

#[test]
fn record_actual_sqlcipher_semantic_page_query_plan() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let details=s.db.read_view().query(|c|c.query_map("EXPLAIN QUERY PLAN SELECT row_id,metadata_json,vector FROM ret_embeddings INDEXED BY ret_embeddings_generation_row WHERE generation_id=?1 AND row_id>?2 AND COALESCE(project_id,'') IN (SELECT value FROM json_each(?3)) ORDER BY row_id LIMIT 512",rusqlite::params![RunId::new().to_string(),0i64,"[\"selected\"]"],|r|r.get::<_,String>(3))).unwrap();
    println!(
        "SEMANTIC_SQL_PLAN {}",
        serde_json::to_string(&details).unwrap()
    );
    assert!(
        details
            .iter()
            .any(|s| s.contains("generation_id=? AND row_id>?"))
    );
    assert!(details.iter().all(|s| !s.contains("TEMP B-TREE")));
}

#[test]
fn run_only_generations_and_vectors_remain_volatile_and_cannot_be_read_after_end_run() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let run = RunId::new();
    let scope = UseScope::RunOnly { run_id: run };
    let doc = s.document("private", "预算临时核对。", 0, scope.clone());
    let plan = s.plan(std::slice::from_ref(&doc), scope.clone(), space());
    let query = s.query("预算", Some(0), scope.clone());
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 480);
    let before = s.db.memory_seq().unwrap();
    s.index.begin(plan.clone()).unwrap();
    s.insert(&plan, &doc, &provider);
    s.index.activate(plan.generation, &scope).unwrap();
    assert!(s.index.has_vectors(&scope).unwrap());
    assert_eq!(s.index.search(&query, &provider).unwrap().hits.len(), 1);
    assert_eq!(s.db.memory_seq().unwrap(), before);
    let count: i64 =
        s.db.read_view()
            .query(|c| c.query_row("SELECT count(*) FROM ret_embeddings", [], |r| r.get(0)))
            .unwrap();
    assert_eq!(count, 0);
    s.index.end_run(run).unwrap();
    assert!(s.index.has_vectors(&scope).is_err());
    assert!(s.index.search(&query, &provider).is_err());
}

#[cfg(feature = "fault-injection")]
#[test]
fn semantic_crash_child() {
    let Ok(path) = std::env::var("MEMOWEAVE_SEMANTIC_CRASH_ROOT") else {
        return;
    };
    let s = Setup::new(Path::new(&path));
    let docs = vec![
        s.document("budget", "预算核对。", 0, UseScope::LongTerm),
        s.document("print", "打印检查。", 0, UseScope::LongTerm),
    ];
    let plan = s.plan(&docs, UseScope::LongTerm, space());
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 480);
    s.index.begin(plan.clone()).unwrap();
    s.insert(&plan, &docs[0], &provider);
    std::fs::write(
        Path::new(&path).join("resume.json"),
        serde_json::to_vec(&(plan, docs)).unwrap(),
    )
    .unwrap();
    std::process::exit(77);
}

#[cfg(feature = "fault-injection")]
#[test]
fn actual_process_death_leaves_partial_generation_invisible_and_resume_does_not_reembed_committed_documents()
 {
    let temp = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "semantic_crash_child", "--nocapture"])
        .env("MEMOWEAVE_SEMANTIC_CRASH_ROOT", temp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(77));
    let (plan, docs): (GenerationPlan, Vec<GenerationDocument>) =
        serde_json::from_slice(&std::fs::read(temp.path().join("resume.json")).unwrap()).unwrap();
    let s = Setup::new(temp.path());
    assert!(s.index.active(&UseScope::LongTerm).is_err());
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 480);
    s.index.begin(plan.clone()).unwrap();
    s.insert(&plan, &docs[0], &provider);
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    s.insert(&plan, &docs[1], &provider);
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let mut query = s.query("预算", None, UseScope::LongTerm);
    query.query.project_hint = docs[0].project;
    assert_eq!(
        s.index.search(&query, &provider).unwrap().hits[0].document_key,
        "budget"
    );
}

#[test]
fn flat_vector_cache_search_and_upsert_with_reuse_skip_unchanged_documents() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let doc1 = s.document("d1", "预算审核已经确认完成。", 0, UseScope::LongTerm);
    let plan1 = s.plan(std::slice::from_ref(&doc1), UseScope::LongTerm, space());
    let provider1 = FixtureEmbedding::new(&plan1.space.model_identity, 480);
    s.index.begin(plan1.clone()).unwrap();
    s.index
        .upsert_with_reuse(
            &SemanticIndexRequest {
                operation: JobId::new(),
                generation: plan1.generation,
                document: doc1.clone(),
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            },
            &provider1,
            true,
        )
        .unwrap();
    s.index
        .activate(plan1.generation, &UseScope::LongTerm)
        .unwrap();
    assert_eq!(provider1.calls.load(Ordering::SeqCst), 1);

    // Second generation keeps doc1 and adds doc2: only doc2 invokes provider.infer!
    let doc2 = s.document("d2", "打印设备维护通知。", 0, UseScope::LongTerm);
    let docs2 = vec![doc1.clone(), doc2.clone()];
    let plan2 = s.plan(&docs2, UseScope::LongTerm, space());
    let provider2 = FixtureEmbedding::new(&plan2.space.model_identity, 480);
    s.index.begin(plan2.clone()).unwrap();
    s.index
        .upsert_with_reuse(
            &SemanticIndexRequest {
                operation: JobId::new(),
                generation: plan2.generation,
                document: doc1,
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            },
            &provider2,
            true,
        )
        .unwrap();
    assert_eq!(provider2.calls.load(Ordering::SeqCst), 0);
    s.index
        .upsert_with_reuse(
            &SemanticIndexRequest {
                operation: JobId::new(),
                generation: plan2.generation,
                document: doc2,
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            },
            &provider2,
            true,
        )
        .unwrap();
    assert_eq!(provider2.calls.load(Ordering::SeqCst), 1);
    s.index
        .activate(plan2.generation, &UseScope::LongTerm)
        .unwrap();

    let hits = s
        .index
        .search(&s.query("预算", None, UseScope::LongTerm), &provider2)
        .unwrap();
    assert_eq!(hits.hits[0].document_key, "d1");
    // Repeated query uses cached FlatVectorCache cleanly
    let hits2 = s
        .index
        .search(&s.query("打印", None, UseScope::LongTerm), &provider2)
        .unwrap();
    assert_eq!(hits2.hits[0].document_key, "d2");
}

#[test]
fn per_batch_overflow_split_preserves_previously_embedded_batches() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    // Create > 64 chunks where chunk #0..#63 are short (<=200 chars), and the final chunk exceeds 250 chars
    // so only batch #2 overflows while batch #1 must NOT be re-invoked!
    let mut parts = Vec::new();
    for i in 0..64 {
        parts.push(format!("第{i:02}段预算正常记录；"));
        while parts.last().unwrap().chars().count() < 120 {
            parts.last_mut().unwrap().push_str("标准条目内容补充；");
        }
    }
    let long_tail = "X".repeat(320);
    let mut full = parts.join("");
    full.push_str(&long_tail);
    let doc = s.document("overflow-batch", &full, 0, UseScope::LongTerm);
    let plan = s.plan(std::slice::from_ref(&doc), UseScope::LongTerm, space());
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 250);
    s.index.begin(plan.clone()).unwrap();
    s.index
        .upsert(
            &SemanticIndexRequest {
                operation: JobId::new(),
                generation: plan.generation,
                document: doc,
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            },
            &provider,
        )
        .unwrap();
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let hits = s
        .index
        .search(&s.query("预算", None, UseScope::LongTerm), &provider)
        .unwrap();
    assert_eq!(hits.hits[0].document_key, "overflow-batch");
    assert!(provider.calls.load(Ordering::SeqCst) >= 3);
}

#[test]
fn single_file_deletion_retirement_reuses_surviving_vectors_and_keeps_semantic_online() {
    use memoweave_domain::ports::{
        AccessScope, LifecycleAction, LifecycleArtifacts, LifecycleCommand, LifecycleParticipant,
    };
    use memoweave_retrieval::{fulltext::FulltextIndex, lifecycle::RetrievalLifecycle};
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let doc1 = s.document("keep-apollo", "预算阿波罗重构采用 SQLite 持久化知识库。", 0, UseScope::LongTerm);
    let doc2 = s.document("del-temp", "打印临时删除测试文件。", 0, UseScope::LongTerm);
    let plan1 = s.plan(&[doc1.clone(), doc2.clone()], UseScope::LongTerm, space());
    let provider1 = FixtureEmbedding::new(&plan1.space.model_identity, 480);
    s.index.begin(plan1.clone()).unwrap();
    s.insert(&plan1, &doc1, &provider1);
    s.insert(&plan1, &doc2, &provider1);
    s.index
        .activate(plan1.generation, &UseScope::LongTerm)
        .unwrap();
    assert!(s.index.has_vectors(&UseScope::LongTerm).unwrap());

    // Simulate single-file deletion via real RetrievalLifecycle::apply(Delete), retiring the active generation:
    let mem = Arc::new(
        MemoryRepository::new(
            s.db.module_writer("MEM").unwrap(),
            s.db.read_view(),
            s.sources.clone(),
            Arc::new(|_| true),
        )
        .unwrap(),
    );
    let lexical = Arc::new(FulltextIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        mem.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let semantic_for_lc = Arc::new(SemanticIndex::new(
        s.db.module_writer("RET").unwrap(),
        s.db.read_view(),
        s.sources.clone(),
        mem,
        Arc::new(|_| true),
        Arc::new(|_| true),
        Arc::new(|_| true),
    ));
    let lc = RetrievalLifecycle::new(lexical, semantic_for_lc);
    lc.apply(&LifecycleCommand {
        operation_id: RunId::new(),
        action: LifecycleAction::Delete,
        targets: vec![doc2.reference.source.clone()],
        artifacts: LifecycleArtifacts::AllArtifacts,
        scope: AccessScope {
            grant_id: GrantId::new(),
            epochs: epochs(),
            allowed_sources: vec![doc2.reference.source.clone()],
            purpose: "delete".into(),
        },
    })
    .unwrap();
    assert!(s.index.active(&UseScope::LongTerm).is_err());

    // Rebuilding the new generation with only surviving `doc1` reuses its vector from the
    // retired generation with ZERO new embedding inferences and brings semantic search back online!
    let plan2 = s.plan(std::slice::from_ref(&doc1), UseScope::LongTerm, space());
    let provider2 = FixtureEmbedding::new(&plan2.space.model_identity, 480);
    s.index.begin(plan2.clone()).unwrap();
    s.index
        .upsert_with_reuse(
            &SemanticIndexRequest {
                operation: JobId::new(),
                generation: plan2.generation,
                document: doc1,
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs(),
            },
            &provider2,
            true,
        )
        .unwrap();
    assert_eq!(
        provider2.calls.load(Ordering::SeqCst),
        0,
        "GTFUNC-R16-13: surviving document vector must be reused without re-embedding!"
    );
    s.index
        .activate(plan2.generation, &UseScope::LongTerm)
        .unwrap();
    assert!(s.index.has_vectors(&UseScope::LongTerm).unwrap());
    let hits = s
        .index
        .search(&s.query("预算", None, UseScope::LongTerm), &provider2)
        .unwrap();
    assert_eq!(hits.hits.len(), 1);
    assert_eq!(hits.hits[0].document_key, "keep-apollo");
}
