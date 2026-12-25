use memoweave_domain::Epochs;
use memoweave_memory_graph::{
    EvidenceEdge, GraphNode, NodeKind, Relation,
    hub_ranking::{
        DEFAULT_MAX_CORE_HUBS, HubEdgeInput, HubNodeInput, HubRankingConfig, rank_core_hubs,
        rank_graph_slice,
    },
    project, project_neighborhood,
};
use std::collections::BTreeSet;
use std::time::Instant;

const REF_NOW_MS: i64 = 1_798_000_000_000; // ~2026-12-23
const DAY_MS: i64 = 86_400_000;

fn mk_node(
    id: &str,
    kind: &str,
    label: &str,
    age_days: i64,
    is_historical: bool,
    tags: &[&str],
) -> HubNodeInput {
    HubNodeInput {
        id: id.into(),
        kind: kind.into(),
        label: label.into(),
        archived: false,
        verified: true,
        evidence_count: 2,
        updated_ms: REF_NOW_MS - age_days * DAY_MS,
        is_historical,
        tags: tags.iter().map(|s| (*s).to_owned()).collect(),
        ..Default::default()
    }
}

fn mk_edge(from: &str, to: &str, relation: &str, age_days: i64) -> HubEdgeInput {
    HubEdgeInput {
        from: from.into(),
        to: to.into(),
        relation: relation.into(),
        updated_ms: REF_NOW_MS - age_days * DAY_MS,
        evidence_count: 1,
        ..Default::default()
    }
}

#[test]
fn core_hub_ranking_prevents_mega_hub_hairball_and_achieves_full_community_coverage() {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();

    // 1. One noisy mega-hub community: 1 workspace root + 1 noisy folder project + 50 raw observed_in docs!
    nodes.push(mk_node("ws-root", "topic", "本地资料库根目录", 10, false, &["工作区"]));
    nodes.push(mk_node("proj-noisy-dump", "project", "杂项归档资料包", 20, false, &[]));
    edges.push(mk_edge("ws-root", "proj-noisy-dump", "observed_in", 20));
    for i in 0..50 {
        let did = format!("noisy-doc-{i:02}");
        nodes.push(mk_node(&did, "document", &format!("例行截图-{i:02}"), 25, false, &[]));
        edges.push(mk_edge(&did, "proj-noisy-dump", "observed_in", 25));
        if i % 3 == 0 {
            edges.push(mk_edge(&did, "ws-root", "evidence", 25));
        }
    }

    // 2. Five distinct active real-work project communities (each with project + owner + decision + topic + 2 tasks)
    let active_domains = [
        ("starbridge", "星桥迁移工程", "林知微", "多活切流决议", "玄武冷备集群"),
        ("lighthouse", "灯塔计划二期", "陈明轩", "压测熔断标准", "灰度放量管线"),
        ("qingluan", "青鸾风控中台", "周明远", "特征库选型决议", "实时反欺诈引擎"),
        ("pangu", "盘古实时数仓", "何志远", "StarRocks迁移决议", "宽表增量物化"),
        ("cangqiong", "苍穹消息总线", "沈清岚", "分区副本策略", "跨机房双活队列"),
    ];
    for (slug, pname, owner, dec, topic) in active_domains {
        let pid = format!("proj-{slug}");
        let oid = format!("person-{slug}");
        let did = format!("dec-{slug}");
        let tid = format!("topic-{slug}");
        let task1 = format!("task-{slug}-1");
        let task2 = format!("task-{slug}-2");
        nodes.push(mk_node(&pid, "project", pname, 2, false, &["推进项目"]));
        nodes.push(mk_node(&oid, "person", owner, 2, false, &[]));
        nodes.push(mk_node(&did, "decision", dec, 3, false, &[]));
        nodes.push(mk_node(&tid, "topic", topic, 4, false, &[]));
        nodes.push(mk_node(&task1, "task", &format!("{pname}联调"), 1, false, &[]));
        nodes.push(mk_node(&task2, "task", &format!("{pname}压测"), 1, false, &[]));

        edges.push(mk_edge(&oid, &pid, "owner", 2));
        edges.push(mk_edge(&did, &pid, "decision", 3));
        edges.push(mk_edge(&pid, &tid, "depends_on", 4));
        edges.push(mk_edge(&oid, &task1, "assigned_to", 1));
        edges.push(mk_edge(&task1, &pid, "belongs_to", 1));
        edges.push(mk_edge(&task2, &pid, "belongs_to", 1));
        edges.push(mk_edge(&did, &tid, "depends_on", 3));
    }

    // Cross-domain architectural bridge: 林知微 also advises 灯塔计划二期 & 青鸾风控中台
    edges.push(mk_edge("person-starbridge", "proj-lighthouse", "participant", 2));
    edges.push(mk_edge("person-starbridge", "proj-qingluan", "participant", 2));

    let cfg = HubRankingConfig {
        ref_now_ms: REF_NOW_MS,
        ..Default::default()
    };
    let report = rank_core_hubs(&nodes, &edges, &cfg);

    assert!(
        report.core_hubs.len() <= DEFAULT_MAX_CORE_HUBS,
        "ADR-004 hard cap: {} > 14",
        report.core_hubs.len()
    );
    assert_eq!(report.core_hubs.len(), DEFAULT_MAX_CORE_HUBS);

    let chosen_ids: BTreeSet<&str> = report.core_hubs.iter().map(|h| h.id.as_str()).collect();
    // ALL 5 active project domains MUST appear in the <= 14 Core Hub view (zero mega-hub starvation!)
    for (slug, _, _, _, _) in active_domains {
        let pid = format!("proj-{slug}");
        assert!(
            chosen_ids.contains(pid.as_str()),
            "active domain project {pid} was starved out of Core Hubs: {chosen_ids:?}"
        );
    }
    // Workspace root and raw noisy screenshots MUST NOT crowd out real hubs
    assert!(!chosen_ids.contains("ws-root"), "workspace root must be damped");
    let noisy_doc_count = chosen_ids.iter().filter(|id| id.starts_with("noisy-doc-")).count();
    assert_eq!(noisy_doc_count, 0, "noisy observed_in docs must not pollute Core Hubs");

    assert!(
        report.community_coverage >= 0.99,
        "expected full active community coverage, got {:.3}",
        report.community_coverage
    );
    assert!(
        report.modularity_q >= 0.35,
        "multi-domain graph must have strong modularity Q >= 0.35, got {:.3}",
        report.modularity_q
    );
    assert!(
        report.mean_community_cohesion >= 0.70,
        "communities should have high cohesion, got {:.3}",
        report.mean_community_cohesion
    );
    assert!(
        report.kind_entropy >= 0.45,
        "Core Hubs should balance projects/people/decisions, kind_entropy={:.3}",
        report.kind_entropy
    );
    // Bridge detection: 林知微 spans 3 domains
    assert!(
        report
            .core_hubs
            .iter()
            .any(|h| h.id == "person-starbridge" && h.is_bridge),
        "cross-domain architect person-starbridge should be flagged as bridge hub"
    );
}

#[test]
fn core_hub_ranking_respects_recency_supersedes_and_contradicts_evolution() {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();

    // Historical 240-day-old project with 12 old edges vs active 3-day-old project with 5 salient edges
    nodes.push(mk_node("proj-old-archive", "project", "2025年Q4历史归档工程", 240, true, &["历史阶段项目"]));
    for i in 0..12 {
        let id = format!("old-doc-{i}");
        nodes.push(mk_node(&id, "document", &format!("历史文档-{i}"), 240, true, &["历史阶段资料"]));
        edges.push(mk_edge(&id, "proj-old-archive", "observed_in", 240));
    }

    nodes.push(mk_node("proj-active", "project", "2026核心智算专项", 2, false, &["推进项目"]));
    nodes.push(mk_node("person-lead", "person", "林知微", 2, false, &[]));
    nodes.push(mk_node("dec-old", "decision", "旧单机存储方案", 90, false, &[]));
    nodes.push(mk_node("dec-new", "decision", "新版分布式TiDB方案", 1, false, &[]));
    nodes.push(mk_node("dec-conflict-a", "decision", "预算180万决议A", 2, false, &[]));
    nodes.push(mk_node("dec-conflict-b", "decision", "预算260万决议B", 2, false, &[]));
    nodes.push(mk_node("topic-infra", "topic", "多活存储底座", 2, false, &[]));

    edges.push(mk_edge("person-lead", "proj-active", "owner", 2));
    edges.push(mk_edge("proj-active", "topic-infra", "depends_on", 2));
    edges.push(mk_edge("dec-old", "proj-active", "decision", 90));
    edges.push(mk_edge("dec-new", "proj-active", "decision", 1));
    edges.push(mk_edge("dec-new", "dec-old", "supersedes", 1));
    edges.push(mk_edge("dec-conflict-a", "proj-active", "decision", 2));
    edges.push(mk_edge("dec-conflict-b", "proj-active", "decision", 2));
    edges.push(mk_edge("dec-conflict-a", "dec-conflict-b", "contradicts", 2));

    let cfg = HubRankingConfig {
        ref_now_ms: REF_NOW_MS,
        ..Default::default()
    };
    let report = rank_core_hubs(&nodes, &edges, &cfg);

    let rank_of = |id: &str| report.core_hubs.iter().position(|h| h.id == id);
    let score_of = |id: &str| report.core_hubs.iter().find(|h| h.id == id).map(|h| h.score);

    // Active project MUST outrank stale 240-day historical archive even though archive has 12 raw edges!
    assert!(
        rank_of("proj-active").unwrap() < rank_of("proj-old-archive").unwrap_or(usize::MAX),
        "active project must outrank historical archive: {:?}",
        report.core_hubs.iter().map(|h| (&h.id, h.score)).collect::<Vec<_>>()
    );
    // Superseded decision is explicitly annotated and outranked by superseding decision
    assert_eq!(report.superseded_node_ids, vec!["dec-old".to_owned()]);
    assert!(
        score_of("dec-new").unwrap() > score_of("dec-old").unwrap_or(0.0),
        "superseding decision dec-new must decisively outrank superseded dec-old"
    );
    // Contradiction pair is explicitly surfaced
    assert_eq!(
        report.contradiction_pairs,
        vec![("dec-conflict-a".to_owned(), "dec-conflict-b".to_owned())]
    );
    assert!(
        report
            .core_hubs
            .iter()
            .any(|h| h.id == "dec-conflict-a" && h.has_contradiction)
    );
}

#[test]
fn projection_edge_cases_and_scale_hub_ranking_latency_budget() {
    // 1. Verify parallel-edge dedup + denied-node bridging + exact limit boundary on project_neighborhood
    let ep = Epochs {
        policy: 5,
        deletion: 4,
    };
    let mk_gn = |id: &str| GraphNode {
        id: id.into(),
        kind: NodeKind::Event,
        label: id.into(),
        entity: None,
        source: None,
        revision: None,
        time_label: None,
        availability: "available".into(),
    };
    let mk_ge = |from: &str, to: &str, key: &str| EvidenceEdge {
        from: from.into(),
        to: to.into(),
        relation: Relation::Evidence,
        evidence_key: key.into(),
        status: "observed".into(),
    };
    let nodes = vec![mk_gn("c"), mk_gn("a"), mk_gn("b"), mk_gn("d"), mk_gn("denied"), mk_gn("z")];
    let edges = vec![
        // Parallel edges with distinct proof keys between c and a
        mk_ge("c", "a", "k1"),
        mk_ge("c", "a", "k2"),
        mk_ge("c", "b", "k3"),
        mk_ge("a", "d", "k4"),
        mk_ge("c", "denied", "k5"),
        mk_ge("denied", "z", "k6"),
    ];
    let slice = project_neighborhood(
        ep.clone(),
        nodes.clone(),
        edges.clone(),
        Some("c"),
        3,
        2,
        |n| n.id != "denied",
        || Some(ep.clone()),
    )
    .unwrap();
    assert_eq!(
        slice.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        vec!["c", "a", "b"]
    );
    assert!(slice.truncated);
    assert_eq!(slice.edges.len(), 3); // k1, k2, k3 preserved, denied->z never bridged

    // Convenience adapter rank_graph_slice works cleanly
    let slice_report = rank_graph_slice(&slice, &HubRankingConfig::default());
    assert_eq!(slice_report.core_hubs.len(), 3);
    assert_eq!(slice_report.core_hubs[0].id, "c");

    // Verify strict `<= cfg.max_hubs` contract even on small graphs (`n <= small_graph_threshold`)
    let small_nodes: Vec<HubNodeInput> = (0..10)
        .map(|i| mk_node(&format!("small-{i:02}"), "project", &format!("小项目-{i}"), i as i64, false, &[]))
        .collect();
    let small_capped = rank_core_hubs(
        &small_nodes,
        &[],
        &HubRankingConfig {
            max_hubs: 5,
            small_graph_threshold: 12,
            ref_now_ms: REF_NOW_MS,
            ..Default::default()
        },
    );
    assert_eq!(
        small_capped.core_hubs.len(),
        5,
        "small graph must still strictly obey cfg.max_hubs=5"
    );
    let small_default = rank_core_hubs(
        &small_nodes,
        &[],
        &HubRankingConfig {
            ref_now_ms: REF_NOW_MS,
            ..Default::default()
        },
    );
    assert_eq!(
        small_default.core_hubs.len(),
        10,
        "default max_hubs=14 preserves all 10 active nodes on small graph"
    );

    // 2. Scale & latency benchmark: 1,500 nodes / 4,200 edges across 15 communities
    let mut s_nodes = Vec::with_capacity(1500);
    let mut s_edges = Vec::with_capacity(4200);
    for comm in 0..15 {
        let proj_id = format!("p-{comm:02}");
        s_nodes.push(mk_node(&proj_id, "project", &format!("项目-{comm:02}"), (comm as i64) * 3, false, &[]));
        for m in 0..99 {
            let nid = format!("n-{comm:02}-{m:02}");
            let kind = match m % 5 {
                0 => "person",
                1 => "decision",
                2 => "topic",
                3 => "task",
                _ => "document",
            };
            s_nodes.push(mk_node(&nid, kind, &format!("节点-{comm}-{m}"), (comm as i64) * 2 + (m as i64 % 10), false, &[]));
            let rel = if m % 5 == 0 {
                "owner"
            } else if m % 5 == 1 {
                "decision"
            } else {
                "observed_in"
            };
            s_edges.push(mk_edge(&nid, &proj_id, rel, 5));
            if m > 0 {
                s_edges.push(mk_edge(&nid, &format!("n-{comm:02}-{:02}", m - 1), "related_work", 6));
            }
        }
        // Cross-community bridge edge
        s_edges.push(mk_edge(&format!("n-{comm:02}-00"), &format!("p-{:02}", (comm + 1) % 15), "depends_on", 4));
    }

    let cfg = HubRankingConfig {
        ref_now_ms: REF_NOW_MS,
        ..Default::default()
    };
    let mut lat_ms = Vec::with_capacity(15);
    let mut last_report = None;
    for _ in 0..15 {
        let t0 = Instant::now();
        let rep = rank_core_hubs(&s_nodes, &s_edges, &cfg);
        lat_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        last_report = Some(rep);
    }
    lat_ms.sort_by(f64::total_cmp);
    let p50 = lat_ms[lat_ms.len() / 2];
    let p95 = lat_ms[(lat_ms.len() * 95) / 100];
    let rep = last_report.unwrap();
    println!(
        "HUB_RANK_SCALE nodes={} edges={} hubs={} comms={} coverage={:.3} modularity_q={:.3} cohesion={:.3} p50_ms={:.2} p95_ms={:.2}",
        s_nodes.len(),
        s_edges.len(),
        rep.core_hubs.len(),
        rep.communities.len(),
        rep.community_coverage,
        rep.modularity_q,
        rep.mean_community_cohesion,
        p50,
        p95
    );
    assert_eq!(rep.core_hubs.len(), DEFAULT_MAX_CORE_HUBS);
    assert!(rep.community_coverage >= 0.85, "scale community coverage {:.3} < 0.85", rep.community_coverage);
    assert!(rep.modularity_q >= 0.60, "scale modularity Q {:.3} < 0.60", rep.modularity_q);
    assert!(p95 < 120.0, "hub ranking p95 {:.2}ms exceeded 120ms debug budget", p95);

    // Ensure non-centered projection also obeys limit & exact lexicographic order
    let uncentered = project(ep.clone(), nodes, edges, None, 2, |n| n.id != "denied", || Some(ep.clone())).unwrap();
    assert_eq!(
        uncentered.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert!(uncentered.truncated);
}
