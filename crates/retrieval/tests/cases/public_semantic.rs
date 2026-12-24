use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn stats(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    json!({"n":samples.len(),"p50_ms":samples[samples.len()/2],"p95_ms":samples[(samples.len()*95).div_ceil(100)-1],"max_ms":samples.last()})
}
fn bound(
    local: Arc<LocalProvider>,
    job: JobId,
    reference: &EvidenceRef,
    sources: Arc<SourceStore>,
) -> JobBoundLocalProvider {
    JobBoundLocalProvider::new(
        local,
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
                    .is_ok_and(|r| r.revision == input.revision)
            })
        }),
    )
    .unwrap()
}
#[test]
#[ignore = "requires acquired Chinese public documents and actual local AppContainer BGE"]
fn actual_public_chinese_documents() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/retrieval/semantic-public-input.json")).unwrap(),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let config = std::fs::read_to_string(root.join(".venv/pyvenv.cfg")).unwrap();
    let python = std::env::var_os("MEMOWEAVE_BASE_PYTHON")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(
                config
                    .lines()
                    .find_map(|l| l.strip_prefix("home = "))
                    .unwrap(),
            )
            .join("python.exe")
        });
    let local =
        Arc::new(LocalProvider::open(config_for_install(root, python, "embedding")).unwrap());
    let vector_space = VectorSpace::from_manifest(local.manifest()).unwrap();
    let mut documents = vec![];
    let mut source_chars = 0;
    let mut original_documents = vec![];
    for item in manifest["documents"].as_array().unwrap() {
        let bytes = std::fs::read(root.join(item["relative_path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            item["sha256"].as_str().unwrap()
        );
        let text = std::str::from_utf8(&bytes).unwrap();
        source_chars += text.chars().count();
        let record: SourceRecord = serde_json::from_value(item["source_record"].clone()).unwrap();
        assert!(matches!(
            record.provenance.as_ref().unwrap().original_time,
            OccurrenceTime::Unknown { .. }
        ));
        let imported = s.sources.accept(record, &bytes).unwrap();
        let parsed = s
            .sources
            .publish_representation(
                &imported.source,
                &imported.revision,
                RepresentationView {
                    source: imported.source.clone(),
                    revision: imported.revision.clone(),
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
        let document = GenerationDocument {
            key: item["id"].as_str().unwrap().into(),
            reference: EvidenceRef {
                source: parsed.source,
                source_revision: parsed.revision,
                locator: EvidenceLocator::Text {
                    unit: DocumentUnit::Text,
                    start_char: 0,
                    end_char: text.chars().count() as u32,
                },
            },
            project: Some(s.projects[item["project"].as_u64().unwrap() as usize]),
        };
        original_documents.push((
            item["query"].as_str().unwrap().to_owned(),
            document.key.clone(),
            item["project"].as_u64().unwrap() as usize,
        ));
        documents.push(document);
    }
    let plan = s.plan(&documents, UseScope::LongTerm, vector_space.clone());
    s.index.begin(plan.clone()).unwrap();
    let mut index_ms = vec![];
    let mut vector_count = 0;
    for (i, document) in documents.iter().enumerate() {
        let job = JobId::new();
        let provider = bound(local.clone(), job, &document.reference, s.sources.clone());
        let begin = Instant::now();
        vector_count += s
            .index
            .upsert(
                &SemanticIndexRequest {
                    operation: job,
                    generation: plan.generation,
                    document: document.clone(),
                    use_scope: UseScope::LongTerm,
                    processing_epochs: epochs(),
                },
                &provider,
            )
            .unwrap();
        index_ms.push(begin.elapsed().as_secs_f64() * 1000.);
        println!(
            "SEMANTIC_LOCAL_INDEX document={}/{} vectors_so_far={vector_count}",
            i + 1,
            documents.len()
        );
    }
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let mut latencies = vec![];
    let mut correct = 0;
    let mut rows = vec![];
    for repetition in 0..manifest["repetitions"].as_u64().unwrap() {
        for (text, expected, project) in &original_documents {
            let query = s.query(text, Some(*project), UseScope::LongTerm);
            let job: JobId = query.query.query_id.as_uuid().try_into().unwrap();
            let provider = bound(local.clone(), job, &query.query_source, s.sources.clone());
            let started = Instant::now();
            let serialized = s.index.serialized_search(&query, &provider).unwrap();
            let result: SemanticResult = serde_json::from_slice(&serialized).unwrap();
            let elapsed = started.elapsed().as_secs_f64() * 1000.;
            latencies.push(elapsed);
            let found = result.hits.iter().any(|h| h.document_key == *expected);
            if repetition == 0 && found {
                correct += 1;
            }
            rows.push(json!({"query":text,"expected":expected,"recalled_at_20":found,"compared_vectors":result.compared_vectors,"hits":result.hits.len(),"elapsed_ms":elapsed,"repetition":repetition}));
        }
    }
    let denied_query = s.query("历史预算", None, UseScope::LongTerm);
    s.allowed.store(false, Ordering::SeqCst);
    let denied = s.index.search(&denied_query, local.as_ref());
    assert!(denied.is_err());
    let result = json!({"schema_version":1,"documents":documents.len(),"source_chars":source_chars,"vectors":vector_count,"model_identity":vector_space.model_identity,"dimension":512,"correct_at_20":correct,"queries":original_documents.len(),"index":stats(index_ms),"serialized_query":stats(latencies),"rows":rows,"limits":manifest["limits"],"build":"debug; actual CPU4 AppContainer BGE, true source and SQLCipher path; small corpus, not 100k-vector scale"});
    std::fs::write(
        root.join("artifacts/retrieval/semantic-public-results.json"),
        serde_json::to_vec_pretty(&result).unwrap(),
    )
    .unwrap();
    assert!(
        correct >= 27,
        "Chinese known-document Recall@20={correct}/30; inspect saved report"
    );
}
