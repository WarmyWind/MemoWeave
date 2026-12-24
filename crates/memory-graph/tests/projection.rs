use memoweave_domain::Epochs;
use memoweave_memory_graph::*;
use std::{cell::Cell, time::Instant};

fn stamp() -> Epochs {
    Epochs {
        policy: 3,
        deletion: 2,
    }
}
fn node(id: &str, kind: NodeKind) -> GraphNode {
    GraphNode {
        id: id.into(),
        kind,
        label: id.into(),
        entity: None,
        source: None,
        revision: None,
        time_label: None,
        availability: "available".into(),
    }
}
fn edge(a: &str, b: &str) -> EvidenceEdge {
    EvidenceEdge {
        from: a.into(),
        to: b.into(),
        relation: Relation::Evidence,
        evidence_key: "source-revision-proof".into(),
        status: "observed".into(),
    }
}

#[test]
fn real_object_categories_and_exact_links_survive_wire_round_trip() {
    let nodes = vec![
        node("event", NodeKind::Event),
        node("person", NodeKind::Person),
        node("document", NodeKind::Document),
        node("audio", NodeKind::Audio),
        node("transcript", NodeKind::Transcript),
        node("image", NodeKind::Image),
    ];
    let edges = nodes[1..].iter().map(|n| edge("event", &n.id)).collect();
    let graph = project(
        stamp(),
        nodes,
        edges,
        Some("event"),
        100,
        |_| true,
        || Some(stamp()),
    )
    .unwrap();
    assert_eq!((graph.nodes.len(), graph.edges.len()), (6, 5));
    let encoded = serde_json::to_vec(&graph).unwrap();
    serde_json::from_slice::<GraphSlice>(&encoded)
        .unwrap()
        .validate()
        .unwrap();
}

#[test]
fn denied_person_cannot_leak_or_bridge_two_readable_events() {
    let graph = project(
        stamp(),
        vec![
            node("a", NodeKind::Event),
            node("private", NodeKind::Person),
            node("b", NodeKind::Event),
        ],
        vec![edge("a", "private"), edge("private", "b")],
        Some("a"),
        100,
        |n| n.id != "private",
        || Some(stamp()),
    )
    .unwrap();
    assert_eq!(
        graph
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a"]
    );
    assert!(graph.edges.is_empty());
}

#[test]
fn multiple_work_relations_keep_the_same_direction_and_distinct_proof() {
    let nodes = vec![node("new", NodeKind::Event), node("old", NodeKind::Event)];
    let mut product = edge("new", "old");
    product.relation = Relation::WorkProduct;
    let mut feedback = product.clone();
    feedback.relation = Relation::WorkFeedback;
    let graph = project(stamp(), nodes, vec![product.clone(), feedback.clone()],
        Some("new"), 10, |_| true, || Some(stamp())).unwrap();
    assert_eq!(graph.edges, [product, feedback]);
}

#[test]
fn people_relations_preserve_direction_evidence_and_access() {
    let nodes = vec![
        node("author", NodeKind::Person),
        node("recipient", NodeKind::Person),
        node("meeting", NodeKind::Event),
        node("minutes", NodeKind::Document),
    ];
    let mut relations = vec![
        EvidenceEdge { relation: Relation::Speaker, ..edge("author", "meeting") },
        EvidenceEdge { relation: Relation::MentionedIn, status: "candidate_scope".into(), ..edge("recipient", "minutes") },
        EvidenceEdge { relation: Relation::AssignedBy, ..edge("author", "meeting") },
        EvidenceEdge { relation: Relation::AssignedTo, ..edge("recipient", "meeting") },
        EvidenceEdge { relation: Relation::CoParticipant, ..edge("author", "recipient") },
    ];
    let graph = project_neighborhood(stamp(), nodes.clone(), relations.clone(), Some("author"), 10, 1,
        |_| true, || Some(stamp())).unwrap();
    assert!(graph.edges.iter().any(|edge| edge.relation == Relation::CoParticipant && edge.from == "author"));
    assert!(graph.edges.iter().all(|edge| !edge.evidence_key.is_empty()));
    assert!(!graph.edges.iter().any(|edge| edge.relation == Relation::MentionedIn));
    let revoked = project(stamp(), nodes.clone(), relations.clone(), Some("author"), 10,
        |node| node.id != "recipient", || Some(stamp())).unwrap();
    assert!(revoked.edges.iter().all(|edge| edge.from != "recipient" && edge.to != "recipient"));
    relations[0].from = "minutes".into();
    assert_eq!(project(stamp(), nodes, relations, None, 10, |_| true, || Some(stamp())).unwrap_err(), GraphError::Invalid);
}

#[test]
fn malformed_graph_and_stale_authority_fail_closed() {
    let n = node("a", NodeKind::Event);
    assert_eq!(
        project(
            stamp(),
            vec![n.clone(), n.clone()],
            vec![],
            None,
            100,
            |_| true,
            || Some(stamp())
        )
        .unwrap_err(),
        GraphError::Invalid
    );
    assert_eq!(
        project(
            stamp(),
            vec![n.clone()],
            vec![edge("a", "missing")],
            None,
            100,
            |_| true,
            || Some(stamp())
        )
        .unwrap_err(),
        GraphError::Invalid
    );
    let calls = Cell::new(0);
    assert_eq!(
        project(
            stamp(),
            vec![n],
            vec![],
            None,
            100,
            |_| true,
            || {
                calls.set(calls.get() + 1);
                (calls.get() == 1).then(stamp)
            }
        )
        .unwrap_err(),
        GraphError::Unavailable
    );
    let mut wire = serde_json::to_value(GraphSlice {
        epochs: stamp(),
        center: None,
        nodes: vec![],
        edges: vec![],
        truncated: false,
        next: None,
        gaps: vec![],
        anchors: vec![],
    })
    .unwrap();
    wire["grant_all"] = true.into();
    assert!(serde_json::from_value::<GraphSlice>(wire).is_err());
}

#[test]
fn unknown_identity_has_no_invented_person_and_limits_are_explicit() {
    let nodes = (0..301)
        .map(|i| node(&format!("observation:{i:04}"), NodeKind::Observation))
        .collect();
    let graph = project(
        stamp(),
        nodes,
        vec![],
        None,
        300,
        |_| true,
        || Some(stamp()),
    )
    .unwrap();
    assert_eq!(graph.nodes.len(), 300);
    assert!(graph.truncated);
    assert!(graph.nodes.iter().all(|n| n.kind != NodeKind::Person));
    assert!(
        project(
            stamp(),
            vec![],
            vec![],
            None,
            301,
            |_| true,
            || Some(stamp())
        )
        .is_err()
    );
}

#[test]
fn expanding_a_second_hop_queries_real_relations_and_collapse_does_not_bridge_denied_nodes() {
    let nodes = vec![
        node("a", NodeKind::Event),
        node("b", NodeKind::Document),
        node("c", NodeKind::Fact),
        node("private", NodeKind::Person),
        node("hidden-branch", NodeKind::Event),
    ];
    let edges = vec![
        edge("a", "b"),
        edge("b", "c"),
        edge("a", "private"),
        edge("private", "hidden-branch"),
    ];
    let run = |depth| {
        project_neighborhood(
            stamp(),
            nodes.clone(),
            edges.clone(),
            Some("a"),
            100,
            depth,
            |n| n.id != "private",
            || Some(stamp()),
        )
        .unwrap()
    };
    let collapsed = run(1);
    let expanded = run(2);
    assert_eq!(
        collapsed
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(
        expanded
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
    assert_eq!(run(1).edges, collapsed.edges);
    for depth in [0, 3, 255] {
        assert!(
            project_neighborhood(
                stamp(),
                nodes.clone(),
                edges.clone(),
                Some("a"),
                100,
                depth,
                |_| true,
                || Some(stamp())
            )
            .is_err()
        );
    }
}

#[test]
fn ten_thousand_node_read_projection_is_bounded_and_measured() {
    let nodes: Vec<_> = (0..10000)
        .map(|i| node(&format!("event:{i:05}"), NodeKind::Event))
        .collect();
    let edges: Vec<_> = (1..10000)
        .flat_map(|i| {
            [
                edge("event:00000", &format!("event:{i:05}")),
                edge(
                    &format!("event:{i:05}"),
                    &format!("event:{:05}", (i + 1) % 10000),
                ),
            ]
        })
        .collect();
    let mut ms = vec![];
    for _ in 0..30 {
        let at = Instant::now();
        let result = project(
            stamp(),
            nodes.clone(),
            edges.clone(),
            Some("event:00000"),
            100,
            |_| true,
            || Some(stamp()),
        )
        .unwrap();
        ms.push(at.elapsed().as_secs_f64() * 1000.);
        assert_eq!(result.nodes.len(), 100);
        assert!(result.edges.len() <= 600 && result.truncated);
    }
    ms.sort_by(f64::total_cmp);
    println!(
        "GRAPH_PERF nodes=10000 edges={} runs=30 debug=true p50_ms={:.3} p95_ms={:.3}",
        edges.len(),
        ms[14],
        ms[28]
    );
    // A regression guard, not a production SLA claim. Debug build on this host.
    assert!(
        ms[28] < 300.0,
        "bounded hot projection exceeded initial 300ms target"
    );
}
