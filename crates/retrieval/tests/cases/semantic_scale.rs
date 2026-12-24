//! Synthetic vector-scale fixture. It measures the real storage/filter/ranker,
//! not 100,000 new inferences or 100,000 independent source permissions.
use super::*;
use serde_json::json;
use std::time::Instant;
#[cfg(windows)]
fn memory() -> (u64, u64) {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    assert_ne!(
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) },
        0
    );
    (
        counters.WorkingSetSize as u64,
        counters.PeakWorkingSetSize as u64,
    )
}
#[cfg(not(windows))]
fn memory() -> (u64, u64) {
    (0, 0)
}
#[test]
#[ignore = "explicit 100k-vector real SQLCipher/filter/ranker performance probe"]
fn hundred_thousand_vector_filtered_scale() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let base = [
        s.document("base-budget-a", "预算项目甲的范围。", 0, UseScope::LongTerm),
        s.document("base-print-a", "打印项目甲的范围。", 0, UseScope::LongTerm),
        s.document("base-budget-b", "预算项目乙的范围。", 1, UseScope::LongTerm),
        s.document("base-print-b", "打印项目乙的范围。", 1, UseScope::LongTerm),
    ];
    let documents = (0..100_000)
        .map(|i| GenerationDocument {
            key: format!("scale-{i:06}"),
            reference: base[i % 4].reference.clone(),
            project: base[i % 4].project,
        })
        .collect::<Vec<_>>();
    let plan = s.plan(&documents, UseScope::LongTerm, space());
    s.index.begin(plan.clone()).unwrap();
    let before = memory();
    let started = Instant::now();
    vector_scale_fixture::populate(&s.db, &plan, &documents, &[]);
    let construction_ms = started.elapsed().as_secs_f64() * 1000.;
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    drop(documents);
    let after_fixture = memory();
    let provider = FixtureEmbedding::new(&plan.space.model_identity, 480);
    let query = s.query("预算", Some(0), UseScope::LongTerm);
    let mut timings = vec![];
    let mut cold_query_ms = 0.;
    for repetition in 0..13 {
        let started = Instant::now();
        let result = s.index.search(&query, &provider).unwrap();
        let elapsed = started.elapsed().as_secs_f64() * 1000.;
        if repetition == 0 {
            cold_query_ms = elapsed;
        } else {
            timings.push(elapsed);
        }
        assert_eq!(result.compared_vectors, 50_000);
        assert!(result.hits.iter().all(|h| h.project == Some(s.projects[0])));
    }
    let all = s.query("预算", None, UseScope::LongTerm);
    let mut all_timings = vec![];
    let mut cold_all_query_ms = 0.;
    for repetition in 0..13 {
        let start = Instant::now();
        let result = s.index.search(&all, &provider).unwrap();
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        assert_eq!(result.compared_vectors, 100_000);
        if repetition == 0 {
            cold_all_query_ms = elapsed;
        } else {
            all_timings.push(elapsed);
        }
    }
    all_timings.sort_by(f64::total_cmp);
    s.denied_sources
        .lock()
        .unwrap()
        .insert(base[0].reference.source.idempotency_key());
    let started = Instant::now();
    let filtered = s.index.search(&query, &provider).unwrap();
    let denial_ms = started.elapsed().as_secs_f64() * 1000.;
    assert_eq!(filtered.compared_vectors, 25_000);
    assert!(
        filtered
            .hits
            .iter()
            .all(|h| h.reference.source != base[0].reference.source)
    );
    s.index.invalidate_vector_cache().unwrap();
    let cold_filtered = s.index.search(&query, &provider).unwrap();
    assert_eq!(cold_filtered.compared_vectors, 25_000);
    assert_eq!(
        serde_json::to_value(&cold_filtered.hits).unwrap(),
        serde_json::to_value(&filtered.hits).unwrap()
    );
    let after_queries = memory();
    timings.sort_by(f64::total_cmp);
    let report = json!({"schema_version":2,"vectors":100_000,"dimension":512,"distinct_sources":4,"selected_project_vectors_compared":50_000,"after_source_denial_compared":filtered.compared_vectors,"cold_after_source_denial_compared":cold_filtered.compared_vectors,"same_authorized_hits_after_source_denial":true,"cold_query_ms":cold_query_ms,"unrestricted_cold_query_ms":cold_all_query_ms,"unrestricted_warm_p50_ms":all_timings[6],"unrestricted_warm_p95_ms":all_timings[11],
        "samples":timings.len(),"p50_ms":timings[6],"p95_ms":timings[11],"max_ms":timings.last(),"source_denial_query_ms":denial_ms,"fixture_write_ms":construction_ms,
        "process_memory_bytes":{"before_fixture_rss":before.0,"after_fixture_rss":after_fixture.0,"after_queries_rss":after_queries.0,"peak_rss":after_queries.1},
        "limits":"Synthetic normalized one-hot vectors, four synthetic source records and two project partitions. Real SQLCipher/filter/ranker. Warm statistics exclude the separately reported cold load for each scope. No inference in timings; no 100k distinct-source or semantic-quality claim. Release/debug is recorded by invocation log."});
    std::fs::write(
        root.join("artifacts/retrieval/semantic-scale-results.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    println!(
        "SEMANTIC_SCALE vectors=100000 compared=50000 after_denial=25000 p95_ms={:.3} peak_rss_bytes={}",
        timings[11], after_queries.1
    );
}
