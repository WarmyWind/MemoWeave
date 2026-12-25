use memoweave_domain::Epochs;
use memoweave_memory_graph::{
    EvidenceEdge, GraphNode, NodeKind, Relation,
    hub_ranking::{
        DEFAULT_MAX_CORE_HUBS, HubEdgeInput, HubNodeInput, HubRankingConfig,
        edge_bitemporal_multiplier, edge_salience_weight, is_edge_expired_or_superseded,
        rank_core_hubs,
    },
    project,
    weaving_topology::{
        CandidatePackConfig, WeaveNodeInput, build_cross_doc_candidate_packs,
        is_flat_structural_relation,
    },
};
use std::collections::BTreeSet;
use std::time::Instant;

const REF_NOW_MS: i64 = 1_798_000_000_000;
const DAY_MS: i64 = 86_400_000;

#[test]
fn bitemporal_salience_decays_expired_and_superseded_edges_and_ranks_workstreams_cleanly() {
    // 1. Verify exact salience hierarchy & bi-temporal multipliers
    assert!(edge_salience_weight("blocks") >= 1.55);
    assert!(edge_salience_weight("causes") >= 1.50);
    assert!(edge_salience_weight("depends_on") >= 1.40);
    assert!(edge_salience_weight("governs") >= 1.40);
    assert!(edge_salience_weight("part_of") <= 0.46);
    assert!(edge_salience_weight("mentioned_in") <= 0.45);
    assert!(edge_salience_weight("blocks") > edge_salience_weight("part_of") * 3.0);

    let active_e = HubEdgeInput {
        from: "a".into(),
        to: "b".into(),
        relation: "blocks".into(),
        valid_from_ms: Some(REF_NOW_MS - 10 * DAY_MS),
        valid_until_ms: Some(REF_NOW_MS + 30 * DAY_MS),
        ..Default::default()
    };
    let expired_e = HubEdgeInput {
        from: "a".into(),
        to: "b".into(),
        relation: "blocks".into(),
        valid_until_ms: Some(REF_NOW_MS - 5 * DAY_MS),
        ..Default::default()
    };
    let superseded_e = HubEdgeInput {
        from: "a".into(),
        to: "b".into(),
        relation: "contradicts".into(),
        superseded_by_edge_id: Some("edge-new-1".into()),
        ..Default::default()
    };
    assert!(!is_edge_expired_or_superseded(&active_e, REF_NOW_MS));
    assert!(is_edge_expired_or_superseded(&expired_e, REF_NOW_MS));
    assert!(is_edge_expired_or_superseded(&superseded_e, REF_NOW_MS));
    assert!((edge_bitemporal_multiplier(&active_e, REF_NOW_MS) - 1.0).abs() < 1e-9);
    assert!((edge_bitemporal_multiplier(&expired_e, REF_NOW_MS) - 0.20).abs() < 1e-9);
    assert!((edge_bitemporal_multiplier(&superseded_e, REF_NOW_MS) - 0.20).abs() < 1e-9);

    // 2. Graph with 1 noisy flat directory star (30 docs via `part_of`), 1 expired/superseded
    //    contradiction pair, and 6 active semantic workstreams -> ALL 6 active workstreams must
    //    surface inside ADR-004 `<= 14` Core Hubs and resolved contradiction must NOT show active!
    let mut nodes = Vec::new();
    let mut edges = Vec::new();

    nodes.push(HubNodeInput {
        id: "folder-star".into(),
        kind: "topic".into(),
        label: "杂项历史文档汇总".into(),
        updated_ms: REF_NOW_MS - 30 * DAY_MS,
        verified: true,
        ..Default::default()
    });
    for i in 0..30 {
        let did = format!("star-doc-{i:02}");
        nodes.push(HubNodeInput {
            id: did.clone(),
            kind: "document".into(),
            label: format!("附件文档-{i:02}"),
            updated_ms: REF_NOW_MS - 30 * DAY_MS,
            ..Default::default()
        });
        edges.push(HubEdgeInput {
            from: did,
            to: "folder-star".into(),
            relation: "part_of".into(),
            updated_ms: REF_NOW_MS - 30 * DAY_MS,
            ..Default::default()
        });
    }

    // Expired contradiction pair (must NOT appear in active contradiction_pairs!)
    nodes.push(HubNodeInput {
        id: "old-conflict-a".into(),
        kind: "decision".into(),
        label: "旧版口径A".into(),
        updated_ms: REF_NOW_MS - 80 * DAY_MS,
        ..Default::default()
    });
    nodes.push(HubNodeInput {
        id: "old-conflict-b".into(),
        kind: "decision".into(),
        label: "旧版口径B".into(),
        updated_ms: REF_NOW_MS - 80 * DAY_MS,
        ..Default::default()
    });
    edges.push(HubEdgeInput {
        from: "old-conflict-a".into(),
        to: "old-conflict-b".into(),
        relation: "contradicts".into(),
        updated_ms: REF_NOW_MS - 80 * DAY_MS,
        valid_until_ms: Some(REF_NOW_MS - 20 * DAY_MS),
        ..Default::default()
    });

    for w in 0..6 {
        let ws_id = format!("ws-{w}");
        let anchor_id = format!("ws-anchor-{w}");
        let peer_id = format!("ws-peer-{w}");
        let blocker_id = format!("ws-blocker-{w}");
        nodes.push(HubNodeInput {
            id: anchor_id.clone(),
            kind: "workstream".into(),
            label: format!("核心工作脉络-{w}"),
            verified: true,
            updated_ms: REF_NOW_MS - 2 * DAY_MS,
            workstream_id: Some(ws_id.clone()),
            is_workstream_anchor: true,
            ..Default::default()
        });
        nodes.push(HubNodeInput {
            id: peer_id.clone(),
            kind: "project".into(),
            label: format!("子项目-{w}"),
            verified: true,
            updated_ms: REF_NOW_MS - 3 * DAY_MS,
            workstream_id: Some(ws_id.clone()),
            ..Default::default()
        });
        nodes.push(HubNodeInput {
            id: blocker_id.clone(),
            kind: "decision".into(),
            label: format!("关键治理决议-{w}"),
            verified: true,
            updated_ms: REF_NOW_MS - 1 * DAY_MS,
            workstream_id: Some(ws_id),
            ..Default::default()
        });
        edges.push(HubEdgeInput {
            from: peer_id.clone(),
            to: anchor_id.clone(),
            relation: "part_of_workstream".into(),
            updated_ms: REF_NOW_MS - 2 * DAY_MS,
            confidence: Some(0.95),
            ..Default::default()
        });
        edges.push(HubEdgeInput {
            from: blocker_id.clone(),
            to: peer_id,
            relation: "governs".into(),
            updated_ms: REF_NOW_MS - 1 * DAY_MS,
            confidence: Some(0.92),
            ..Default::default()
        });
        edges.push(HubEdgeInput {
            from: blocker_id,
            to: anchor_id,
            relation: "blocks".into(),
            updated_ms: REF_NOW_MS - 1 * DAY_MS,
            confidence: Some(0.90),
            ..Default::default()
        });
    }

    let report = rank_core_hubs(
        &nodes,
        &edges,
        &HubRankingConfig {
            ref_now_ms: REF_NOW_MS,
            ..Default::default()
        },
    );
    assert!(report.core_hubs.len() <= DEFAULT_MAX_CORE_HUBS);
    assert!(
        report.contradiction_pairs.is_empty(),
        "expired contradiction edge must NOT be reported as active: {:?}",
        report.contradiction_pairs
    );
    let chosen: BTreeSet<&str> = report.core_hubs.iter().map(|h| h.id.as_str()).collect();
    for w in 0..6 {
        let aid = format!("ws-anchor-{w}");
        assert!(
            chosen.contains(aid.as_str()),
            "active workstream anchor {aid} must appear in Core Hubs: {chosen:?}"
        );
    }
    assert!(
        !chosen.iter().any(|id| id.starts_with("star-doc-")),
        "flat part_of star docs must not crowd Core Hubs"
    );
}

#[test]
fn cross_doc_candidate_packs_bridge_star_folders_meetings_and_reduce_isolation() {
    // Anonymized synthetic operations-management workspace with 3 disconnected directory stars
    // + 2 isolated voice meetings sharing real workstream signals.
    let nodes = vec![
        // Folder A: Policy circulars
        WeaveNodeInput {
            id: "grp-policy".into(),
            kind: "topic".into(),
            label: "制度规范通知".into(),
            folder_group: Some("folder-a".into()),
            modality: Some("document".into()),
            updated_ms: REF_NOW_MS - 10 * DAY_MS,
            ..Default::default()
        },
        WeaveNodeInput {
            id: "doc-policy-sla".into(),
            kind: "document".into(),
            label: "跨区履约时效分级治理规范".into(),
            summary: "规定华东仓配异常工单须在24小时内闭环复核并触发预警升级。".into(),
            folder_group: Some("folder-a".into()),
            modality: Some("document".into()),
            updated_ms: REF_NOW_MS - 9 * DAY_MS,
            tags: vec!["履约时效".into(), "异常工单".into()],
            ..Default::default()
        },
        // Folder B: Monthly operational review
        WeaveNodeInput {
            id: "grp-review".into(),
            kind: "project".into(),
            label: "月度经营复盘".into(),
            folder_group: Some("folder-b".into()),
            modality: Some("document".into()),
            updated_ms: REF_NOW_MS - 3 * DAY_MS,
            ..Default::default()
        },
        WeaveNodeInput {
            id: "doc-review-dec".into(),
            kind: "document".into(),
            label: "12月华东仓配履约时效复盘报告".into(),
            summary: "12月华东仓配异常工单超时率上升，主因为二级审批节点积压。".into(),
            folder_group: Some("folder-b".into()),
            modality: Some("document".into()),
            updated_ms: REF_NOW_MS - 3 * DAY_MS,
            tags: vec!["华东仓配".into(), "履约时效".into()],
            ..Default::default()
        },
        // Folder C: Exception case tracker
        WeaveNodeInput {
            id: "grp-cases".into(),
            kind: "project".into(),
            label: "异常处理台账".into(),
            folder_group: Some("folder-c".into()),
            modality: Some("document".into()),
            updated_ms: REF_NOW_MS - 2 * DAY_MS,
            ..Default::default()
        },
        WeaveNodeInput {
            id: "doc-case-backlog".into(),
            kind: "document".into(),
            label: "华东仓配异常工单二级审批积压清单".into(),
            summary: "累计42笔异常工单卡在二级审批超过24小时，影响履约时效达标。".into(),
            folder_group: Some("folder-c".into()),
            modality: Some("document".into()),
            updated_ms: REF_NOW_MS - 2 * DAY_MS,
            tags: vec!["异常工单".into(), "二级审批".into()],
            ..Default::default()
        },
        // Isolated voice meeting (degree 0!)
        WeaveNodeInput {
            id: "voice-weekly-sync".into(),
            kind: "event".into(),
            label: "周例会讨论华东仓配二级审批阻塞".into(),
            summary: "决定简化华东仓配异常工单二级审批流程以恢复24小时履约时效闭环。".into(),
            folder_group: None,
            modality: Some("voice".into()),
            updated_ms: REF_NOW_MS - 1 * DAY_MS,
            tags: vec!["华东仓配".into(), "二级审批".into()],
            ..Default::default()
        },
        // Unrelated isolated node (should NOT falsely bridge into 华东仓配)
        WeaveNodeInput {
            id: "doc-unrelated-gym".into(),
            kind: "document".into(),
            label: "园区健身房开放时间调整公告".into(),
            summary: "周末羽毛球馆灯光检修暂停预约两天。".into(),
            folder_group: Some("folder-d".into()),
            modality: Some("document".into()),
            updated_ms: REF_NOW_MS - 5 * DAY_MS,
            ..Default::default()
        },
    ];

    // Before weaving: ONLY flat directory-star `belongs_to` edges (0 semantic edges!).
    let mut edges = vec![
        HubEdgeInput {
            from: "doc-policy-sla".into(),
            to: "grp-policy".into(),
            relation: "belongs_to".into(),
            ..Default::default()
        },
        HubEdgeInput {
            from: "doc-review-dec".into(),
            to: "grp-review".into(),
            relation: "belongs_to".into(),
            ..Default::default()
        },
        HubEdgeInput {
            from: "doc-case-backlog".into(),
            to: "grp-cases".into(),
            relation: "belongs_to".into(),
            ..Default::default()
        },
    ];
    assert!(is_flat_structural_relation("belongs_to"));
    assert!(!is_flat_structural_relation("governs"));

    let cfg = CandidatePackConfig {
        ref_now_ms: REF_NOW_MS,
        ..Default::default()
    };
    let before = build_cross_doc_candidate_packs(&nodes, &edges, &cfg);
    assert_eq!(before.diagnostics.semantic_edge_count, 0);
    assert!(
        before.diagnostics.effective_isolation_ratio >= 0.60,
        "star-only corpus should report high effective isolation before weaving: {:.2}",
        before.diagnostics.effective_isolation_ratio
    );
    assert!(
        !before.packs.is_empty(),
        "expected cross-folder/cross-modal candidate packs"
    );

    // Candidate packs MUST connect policy <-> review <-> backlog <-> voice meeting, and NEVER pull in gym!
    let top_pack = &before.packs[0];
    let pack_nodes: BTreeSet<&str> = top_pack.node_ids.iter().map(String::as_str).collect();
    assert!(pack_nodes.contains("doc-policy-sla"), "missing policy doc: {pack_nodes:?}");
    assert!(pack_nodes.contains("doc-review-dec"), "missing review doc: {pack_nodes:?}");
    assert!(pack_nodes.contains("doc-case-backlog"), "missing backlog doc: {pack_nodes:?}");
    assert!(pack_nodes.contains("voice-weekly-sync"), "missing voice meeting: {pack_nodes:?}");
    assert!(!pack_nodes.contains("doc-unrelated-gym"), "unrelated gym doc leaked into pack!");
    assert!(
        top_pack.candidate_pairs.iter().any(|p| p.cross_folder && !p.shared_signals.is_empty()),
        "expected cross-folder bridge with shared_signals"
    );
    assert!(
        top_pack.candidate_pairs.iter().any(|p| p.cross_modal),
        "expected cross-modal (voice <-> document) bridge"
    );

    // Simulate Stage 2 LLM weaving materializing semantic edges on proposed candidate pairs:
    for pair in &top_pack.candidate_pairs {
        edges.push(HubEdgeInput {
            from: pair.from_id.clone(),
            to: pair.to_id.clone(),
            relation: if pair.from_id == "doc-policy-sla" || pair.to_id == "doc-policy-sla" {
                "governs".into()
            } else {
                "causes".into()
            },
            updated_ms: REF_NOW_MS,
            confidence: Some(0.92),
            ..Default::default()
        });
    }
    let after = build_cross_doc_candidate_packs(&nodes, &edges, &cfg);
    assert!(after.diagnostics.semantic_edge_count >= 3);
    assert!(
        after.diagnostics.effective_isolation_ratio < before.diagnostics.effective_isolation_ratio * 0.6,
        "weaving must sharply cut effective isolation ratio: before={:.2} after={:.2}",
        before.diagnostics.effective_isolation_ratio,
        after.diagnostics.effective_isolation_ratio
    );
    // Already-woven pairs must NOT be re-proposed!
    let already_linked: BTreeSet<(&str, &str)> = top_pack
        .candidate_pairs
        .iter()
        .map(|p| (p.from_id.as_str(), p.to_id.as_str()))
        .collect();
    for p in after.packs.iter().flat_map(|pk| pk.candidate_pairs.iter()) {
        assert!(
            !already_linked.contains(&(p.from_id.as_str(), p.to_id.as_str()))
                && !already_linked.contains(&(p.to_id.as_str(), p.from_id.as_str())),
            "already-woven semantic pair must not be re-proposed: {} <-> {}",
            p.from_id,
            p.to_id
        );
    }
}

#[test]
fn ten_thousand_node_weaving_topology_and_projection_meet_latency_budgets() {
    // 10,000 nodes + 24,000 edges across 80 folders + 500 isolated voice/doc nodes!
    let n_nodes = 10_000usize;
    let domains = [
        "星桥迁移", "灯塔压测", "青鸾风控", "盘古数仓", "苍穹总线", "华东仓配", "华南履约", "账务清分",
        "合规审计", "供应商续签", "智算调度", "冷备容灾", "零信任网关", "日志检索", "指标看板", "审批提效",
    ];
    let mut w_nodes = Vec::with_capacity(n_nodes);
    let mut w_edges = Vec::with_capacity(24_000);
    let mut g_nodes = Vec::with_capacity(n_nodes);
    let mut g_edges = Vec::with_capacity(24_000);

    for i in 0..n_nodes {
        let dom = domains[i % domains.len()];
        let sub = (i / domains.len()) % 25;
        let folder = format!("folder-{:02}", i % 80);
        let id = format!("n-{i:05}");
        let modality = match i % 10 {
            0 => "voice",
            1 => "screen",
            _ => "document",
        };
        w_nodes.push(WeaveNodeInput {
            id: id.clone(),
            kind: if i % 40 == 0 { "project" } else { "document" }.into(),
            label: format!("{dom}专题{sub:02}-条目{i:05}"),
            summary: format!("围绕{dom}专题{sub:02}开展跨阶段协同校验与里程碑追踪。"),
            folder_group: if i >= 9_500 { None } else { Some(folder) },
            modality: Some(modality.into()),
            updated_ms: REF_NOW_MS - ((i % 90) as i64) * DAY_MS,
            ..Default::default()
        });
        g_nodes.push(GraphNode {
            id,
            kind: if i % 40 == 0 {
                NodeKind::Project
            } else {
                NodeKind::Document
            },
            label: format!("{dom}-{i}"),
            entity: None,
            source: None,
            revision: None,
            time_label: None,
            availability: "available".into(),
        });
    }

    // Wire 9,500 nodes into folder stars + sparse semantic links; keep last 500 isolated!
    for i in 0..9_500 {
        let hub = (i / 40) * 40;
        if i != hub {
            w_edges.push(HubEdgeInput {
                from: format!("n-{i:05}"),
                to: format!("n-{hub:05}"),
                relation: if i % 7 == 0 { "depends_on" } else { "part_of" }.into(),
                updated_ms: REF_NOW_MS - 5 * DAY_MS,
                ..Default::default()
            });
            g_edges.push(EvidenceEdge {
                from: format!("n-{i:05}"),
                to: format!("n-{hub:05}"),
                relation: Relation::Evidence,
                evidence_key: format!("ek-{i}"),
                status: "observed".into(),
            });
        }
        if i + 40 < 9_500 && i % 2 == 0 {
            w_edges.push(HubEdgeInput {
                from: format!("n-{i:05}"),
                to: format!("n-{:05}", i + 40),
                relation: "related_work".into(),
                updated_ms: REF_NOW_MS - 8 * DAY_MS,
                ..Default::default()
            });
            g_edges.push(EvidenceEdge {
                from: format!("n-{i:05}"),
                to: format!("n-{:05}", i + 40),
                relation: Relation::Project,
                evidence_key: format!("ek2-{i}"),
                status: "observed".into(),
            });
        }
    }

    let cfg = CandidatePackConfig {
        ref_now_ms: REF_NOW_MS,
        ..Default::default()
    };
    let mut weave_ms = Vec::with_capacity(5);
    let mut last_plan = None;
    for _ in 0..5 {
        let t0 = Instant::now();
        let plan = build_cross_doc_candidate_packs(&w_nodes, &w_edges, &cfg);
        weave_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        last_plan = Some(plan);
    }
    weave_ms.sort_by(f64::total_cmp);
    let weave_p50 = weave_ms[weave_ms.len() / 2];
    let weave_p95 = weave_ms[(weave_ms.len() * 95) / 100];
    let plan = last_plan.unwrap();

    // Also measure 10k-node `project` latency to guarantee zero regression!
    let ep = Epochs {
        policy: 1,
        deletion: 1,
    };
    let mut proj_ms = Vec::with_capacity(7);
    for _ in 0..7 {
        let t0 = Instant::now();
        let _ = project(
            ep.clone(),
            g_nodes.clone(),
            g_edges.clone(),
            Some("n-00000"),
            100,
            |_| true,
            || Some(ep.clone()),
        )
        .unwrap();
        proj_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    proj_ms.sort_by(f64::total_cmp);
    let proj_p50 = proj_ms[proj_ms.len() / 2];
    let proj_p95 = proj_ms[(proj_ms.len() * 95) / 100];

    println!(
        "WEAVE_TOPOLOGY_10K nodes={} edges={} packs={} isolated={} star_only={} weave_p50_ms={:.2} weave_p95_ms={:.2} proj_p50_ms={:.2} proj_p95_ms={:.2}",
        plan.diagnostics.active_node_count,
        w_edges.len(),
        plan.packs.len(),
        plan.diagnostics.isolated_node_count,
        plan.diagnostics.star_only_node_count,
        weave_p50,
        weave_p95,
        proj_p50,
        proj_p95
    );

    assert_eq!(plan.diagnostics.active_node_count, n_nodes);
    assert_eq!(plan.diagnostics.isolated_node_count, 500);
    assert!(!plan.packs.is_empty());
    assert!(plan.packs.len() <= cfg.max_packs);
    assert!(
        plan.packs.iter().all(|p| p.node_ids.len() <= cfg.max_nodes_per_pack),
        "every candidate pack must stay bounded <= max_nodes_per_pack"
    );
    // In release mode `<15ms` target (hard gate `<50ms`); allow headroom for unoptimized debug under parallel builds.
    let weave_budget = if cfg!(debug_assertions) { 500.0 } else { 50.0 };
    let proj_budget = if cfg!(debug_assertions) { 150.0 } else { 50.0 };
    assert!(
        weave_p95 < weave_budget,
        "10k weaving topology p95 {:.2}ms >= {:.0}ms",
        weave_p95,
        weave_budget
    );
    assert!(
        proj_p95 < proj_budget,
        "10k projection p95 {:.2}ms >= {:.0}ms",
        proj_p95,
        proj_budget
    );
}
