//! Explicit authored topology; real GRA projection, not business/model quality.
use memoweave_domain::Epochs;
use memoweave_memory_graph::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::Path, time::Instant};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    schema_version: u32,
    topology_authored: bool,
    nodes: Vec<GraphNode>,
    edges: Vec<EvidenceEdge>,
}
fn epochs() -> Epochs {
    Epochs {
        policy: 11,
        deletion: 7,
    }
}
fn id(i: usize) -> String {
    format!("scale:{i:05}")
}
fn fixture() -> Fixture {
    let nodes = (0..10_000)
        .map(|i| GraphNode {
            id: id(i),
            kind: match i % 5 {
                0 => NodeKind::Event,
                1 => NodeKind::Document,
                2 => NodeKind::Fact,
                3 => NodeKind::Person,
                _ => NodeKind::Audio,
            },
            label: format!("Authored topology record {i}"),
            entity: None,
            source: None,
            revision: None,
            time_label: None,
            availability: "authored_control".into(),
        })
        .collect();
    let mut edges = Vec::with_capacity(30_000);
    let mut edge = |a: usize, b: usize| {
        edges.push(EvidenceEdge {
            from: id(a),
            to: id(b),
            relation: Relation::Evidence,
            evidence_key: format!("authored-support:{a}:{b}"),
            status: "fixture".into(),
        })
    };
    for i in 0..10_000 {
        edge(i, (i + 1) % 10_000);
        edge(i, (i + 2) % 10_000);
    }
    for i in 3..10_000 {
        edge(0, i);
    }
    for i in 5..8 {
        edge(1, i);
    }
    Fixture {
        schema_version: 1,
        topology_authored: true,
        nodes,
        edges,
    }
}
#[cfg(windows)]
fn memory() -> serde_json::Value {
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
    json!({"rss_bytes": counters.WorkingSetSize, "peak_rss_bytes": counters.PeakWorkingSetSize})
}
#[cfg(not(windows))]
fn memory() -> serde_json::Value {
    json!({"rss_bytes":null,"peak_rss_bytes":null})
}
fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(args.len(), 2, "graph_scale make|hot|cold fixture.json");
    let file = Path::new(&args[1]);
    if args[0] == "make" {
        let f = fixture();
        assert_eq!((f.nodes.len(), f.edges.len()), (10_000, 30_000));
        std::fs::write(file, serde_json::to_vec(&f).unwrap()).unwrap();
        println!(
            "{}",
            json!({"authored_topology":true,"nodes":f.nodes.len(),"edges":f.edges.len()})
        );
        return;
    }
    assert!(args[0] == "hot" || args[0] == "cold");
    let started = Instant::now();
    let bytes = std::fs::read(file).unwrap();
    let f: Fixture = serde_json::from_slice(&bytes).unwrap();
    assert!(f.topology_authored && f.schema_version == 1);
    assert_eq!((f.nodes.len(), f.edges.len()), (10_000, 30_000));
    let read_parse_ms = started.elapsed().as_secs_f64() * 1000.;
    drop(bytes);
    let query = || {
        project(
            epochs(),
            f.nodes.clone(),
            f.edges.clone(),
            Some("scale:00000"),
            100,
            |_| true,
            || Some(epochs()),
        )
        .unwrap()
    };
    let runs = if args[0] == "hot" { 30 } else { 1 };
    let warmups = if args[0] == "hot" {
        query().validate().unwrap();
        1
    } else {
        0
    };
    let mut samples = vec![];
    for i in 0..runs {
        let at = Instant::now();
        let graph = query();
        let projection_ms = at.elapsed().as_secs_f64() * 1000.;
        assert_eq!(graph.nodes.len(), 100);
        assert!(graph.truncated && graph.edges.len() <= MAX_EDGES);
        // Exact expected selected IDs and no missing edge among this window.
        let expected = (0..100).map(id).collect::<Vec<_>>();
        assert_eq!(
            graph.nodes.iter().map(|n| n.id.clone()).collect::<Vec<_>>(),
            expected
        );
        let selected = expected.iter().collect::<std::collections::BTreeSet<_>>();
        let expected_edges = f
            .edges
            .iter()
            .filter(|e| selected.contains(&e.from) && selected.contains(&e.to))
            .count();
        assert_eq!(graph.edges.len(), expected_edges.min(MAX_EDGES));
        graph.validate().unwrap();
        samples.push(json!({"sample":i,"projection_ms":projection_ms,"nodes":graph.nodes.len(),"edges":graph.edges.len(),"truncated":graph.truncated,"memory":memory()}));
    }
    println!(
        "{}",
        json!({"mode":args[0],"authored_topology":true,"input_nodes":f.nodes.len(),"input_edges":f.edges.len(),"read_parse_ms":read_parse_ms,"warmups":warmups,"samples":samples,"total_ms":started.elapsed().as_secs_f64()*1000.,"final_memory":memory(),"source_gate":"constant-positive module contract; not Root authorization"})
    );
}
