use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn stats(mut values: Vec<f64>) -> Value {
    values.sort_by(f64::total_cmp);
    json!({"n":values.len(),"p50_ms":values[values.len()/2],"p95_ms":values[(values.len()*95).div_ceil(100)-1],"max_ms":values.last()})
}

#[test]
#[ignore = "requires acquired public source documents; run evals/modules/RET/fulltext_public.py"]
fn actual_public_documents() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(root.join("artifacts/retrieval/fulltext-public-input.json")).unwrap(),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let allowed = Arc::new(AtomicBool::new(true));
    let s = Setup::new(
        temp.path(),
        allowed.clone(),
        Arc::new(|_| true),
        Arc::new(|_| true),
    );
    let mut imports = vec![];
    let mut indexing = vec![];
    let mut chunks = 0;
    let mut source_chars = 0;
    for item in manifest["documents"].as_array().unwrap() {
        let bytes = std::fs::read(root.join(item["path"].as_str().unwrap())).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&bytes)),
            item["sha256"].as_str().unwrap()
        );
        let text = std::str::from_utf8(&bytes).unwrap();
        let started = Instant::now();
        let record: SourceRecord = serde_json::from_value(item["source_record"].clone()).unwrap();
        assert!(matches!(
            record.provenance.as_ref().unwrap().original_time,
            OccurrenceTime::Unknown { .. }
        ));
        let saved = s.sources.accept(record, &bytes).unwrap();
        let parsed = s
            .sources
            .publish_representation(
                &saved.source,
                &saved.revision,
                RepresentationView {
                    source: saved.source.clone(),
                    revision: saved.revision.clone(),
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
        imports.push(started.elapsed().as_secs_f64() * 1000.0);
        let count = text.chars().count();
        source_chars += count;
        for start in (0..count).step_by(1800) {
            let started = Instant::now();
            s.index
                .upsert(IndexRequest {
                    operation: RunId::new(),
                    document_key: format!("{}:{start}", item["id"].as_str().unwrap()),
                    reference: EvidenceRef {
                        source: parsed.source.clone(),
                        source_revision: parsed.revision.clone(),
                        locator: EvidenceLocator::Text {
                            unit: DocumentUnit::Text,
                            start_char: start as u32,
                            end_char: (start + 2000).min(count) as u32,
                        },
                    },
                    project: Some(s.projects[item["project"].as_u64().unwrap() as usize]),
                    catalog_ids: vec![],
                    use_scope: UseScope::LongTerm,
                    processing_epochs: Epochs {
                        policy: 1,
                        deletion: 1,
                    },
                })
                .unwrap();
            indexing.push(started.elapsed().as_secs_f64() * 1000.0);
            chunks += 1;
        }
    }
    let mut lookup = vec![];
    let mut rows = vec![];
    let mut correct = 0;
    for repetition in 0..manifest["repetitions"].as_u64().unwrap() {
        for case in manifest["queries"].as_array().unwrap() {
            let q = s.query(
                case["text"].as_str().unwrap(),
                Some(case["project"].as_u64().unwrap() as usize),
                UseScope::LongTerm,
            );
            let started = Instant::now();
            let bytes = s.index.serialized_search(&q).unwrap();
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            lookup.push(elapsed);
            let result: FulltextResult = serde_json::from_slice(&bytes).unwrap();
            let expected = format!("{}:", case["expected"].as_str().unwrap());
            let found = result
                .hits
                .iter()
                .any(|h| h.document_key.starts_with(&expected));
            if repetition == 0 {
                correct += usize::from(found);
            }
            for hit in &result.hits {
                assert_eq!(
                    s.sources
                        .resolve(&hit.reference, &UseScope::LongTerm)
                        .unwrap()
                        .exact_text
                        .as_deref(),
                    Some(hit.exact_text.as_str())
                );
                assert_eq!(
                    hit.project,
                    Some(s.projects[case["project"].as_u64().unwrap() as usize])
                );
            }
            rows.push(json!({"query":case["text"],"expected":case["expected"],"found_at_20":found,"hits":result.hits.len(),"gaps":result.gaps,"elapsed_ms":elapsed,"repetition":repetition}));
        }
    }
    allowed.store(false, Ordering::SeqCst);
    let blocked = s
        .index
        .search(&s.query("settings", None, UseScope::LongTerm))
        .unwrap();
    assert!(blocked.hits.is_empty());
    assert_eq!(s.rows("ret_search_documents"), chunks);
    let report = json!({"schema_version":1,"documents":manifest["documents"].as_array().unwrap().len(),"source_chars":source_chars,
        "chunks":chunks,"correct_at_20":correct,"queries":manifest["queries"].as_array().unwrap().len(),
        "import":stats(imports),"index":stats(indexing),"serialized_query":stats(lookup),"revoked_leaks":blocked.hits.len(),
        "build":"Rust debug, hot local SQLCipher, model inference excluded","limits":manifest["limits"],"rows":rows});
    std::fs::write(
        root.join("artifacts/retrieval/fulltext-public-results.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    assert!(
        correct >= 27,
        "known-document Recall@20={correct}/30; inspect saved report"
    );
}
