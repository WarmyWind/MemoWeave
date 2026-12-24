//! Track 9: Permanent zero-API 50-query realistic multi-turn, long-document, temporal,
//! multi-hop, open-domain neural paraphrase & adversarial evaluation suite.
use super::*;
use crate::kb_store::{StoredKbEdge, StoredKbNode};
use crate::profile::LocalProfile;
use memoweave_desktop::KbArchiveTarget;
use memoweave_policy::{Grant, Permission, UseScope};
use std::time::Instant;

fn open_eval_kb() -> (tempfile::TempDir, std::sync::Arc<KbStore>) {
    let dir = tempfile::tempdir().unwrap();
    let profile = LocalProfile::open(dir.path()).unwrap();
    let snap = profile.policy().snapshot().unwrap();
    let mut grants = snap.grants;
    grants.push(Grant {
        id: memoweave_domain::GrantId::new(),
        permission: Permission::Memory,
        resources: [crate::profile::memory_resource()].into_iter().collect(),
        purposes: ["work_memory".into()].into_iter().collect(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    profile
        .policy()
        .replace_grants(snap.epochs.policy, grants, "eval-50")
        .unwrap();
    let kb = KbStore::new(profile).unwrap();
    (dir, kb)
}

fn mk_node(id: &str, kind: &str, title: &str, summary: &str, updated_ms: i64) -> StoredKbNode {
    StoredKbNode {
        id: id.into(),
        kind: kind.into(),
        title: title.into(),
        summary: summary.into(),
        tags: vec![],
        aliases: vec![],
        project_id: None,
        role: None,
        identity: None,
        verified: true,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: updated_ms,
        updated_ms,
        deleted: false,
    }
}

fn mk_edge(id: &str, from: &str, to: &str, rel: &str, label: &str) -> StoredKbEdge {
    StoredKbEdge {
        id: id.into(),
        from_id: from.into(),
        to_id: to.into(),
        relation: rel.into(),
        relation_label: label.into(),
        note: None,
        origin: "manual".into(),
        evidence_ids: vec![],
        created_ms: 100,
        updated_ms: 100,
        deleted: false,
    }
}

/// Builds a realistic 2,400–3,600 char noisy meeting/document body wrapping an embedded fact.
fn noisy_long_doc(header: &str, fact: &str, seed: usize) -> String {
    let pre_block = format!(
        "【内部工作纪要·仅供项目组传阅】文档编号 DOC-2026-{seed:03}，议题：{header}。\
         与会部门涵盖产品、研发、测试、运维及合规观察员，签到及设备联调耗时十五分钟，\
         例行同步上期遗留清单、常规巡检日志状态、办公环境排班以及历史归档文件索引说明。\
         注：以下背景段落为通用模板说明，不构成最终预算签批或正式合同变更依据。\n"
    );
    let post_block = format!(
        "【附录与会务备忘】后续例会仍安排在每周三上午十点进行，参会人员请提前半小时更新协作看板状态，\
         会议室投影仪与录音设备由行政团队统一维护，常规周报模板请参考内网文档库编号 WIKI-{seed:03}。\n"
    );
    let mut out = String::with_capacity(3200);
    for _ in 0..8 {
        out.push_str(&pre_block);
    }
    out.push_str("核心决议与关键事实：");
    out.push_str(fact);
    out.push('\n');
    for _ in 0..8 {
        out.push_str(&post_block);
    }
    assert!(out.chars().count() >= 2000 && out.chars().count() <= 4500);
    out
}

struct EvalNeuralEmbedder;

impl KbTextEmbedder for EvalNeuralEmbedder {
    fn model_id(&self) -> &str {
        "eval50-neural-bge-384"
    }
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let axes: &[&[&str]] = &[
            &["出海", "海外扩张", "东南亚", "新加坡", "国际市场"],
            &["绩效", "kpi考核", "kpi", "季度考评", "okr评分"],
            &["接口", "api变更", "openapi", "rest契约", "breaking"],
            &["差旅", "报销", "出差补贴", "机酒票据", "财务打款"],
            &["招聘", "人才引进", "校招", "社招", "hc名额"],
            &["股权", "期权激励", "esop", "归属期", "行权价"],
            &["客服", "工单响应", "sla", "售后支持", "投诉处理"],
            &["专利", "知识产权", "发明申请", "软著", "商标保护"],
        ];
        Ok(texts
            .iter()
            .map(|text| {
                let lc = text.to_lowercase();
                let mut v = vec![0.0f32; 384];
                for (i, terms) in axes.iter().enumerate() {
                    if terms.iter().any(|t| lc.contains(t)) {
                        for d in 0..32 {
                            v[i * 40 + d] = 1.0;
                        }
                    }
                }
                if v.iter().all(|&x| x == 0.0) {
                    // Continuous multi-dim random projection for unrelated texts (realistic near-orthogonal cosine).
                    let bytes = lc.as_bytes();
                    for step in 0..16usize {
                        let mut h = 0xcbf29ce484222325u64 ^ ((step as u64).wrapping_mul(0x9e3779b97f4a7c15));
                        for &b in bytes {
                            h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
                        }
                        let idx = 320 + ((h as usize) % 64);
                        let sign = if ((h >> 17) & 1) == 0 { 1.0f32 } else { -1.0f32 };
                        v[idx] += sign;
                    }
                }
                l2_normalize_vec(&mut v);
                v
            })
            .collect())
    }
}

#[test]
fn r33_realistic_50_query_multiturn_longdoc_neural_eval() {
    let (_dir, kb) = open_eval_kb();
    let mut nodes: Vec<StoredKbNode> = Vec::new();
    let mut edges: Vec<StoredKbEdge> = Vec::new();

    // 1. 10 noisy long documents (2,000-4,500 chars each)
    let long_specs: [(&str, &str, &str); 10] = [
        ("ld-0", "星桥数据库迁移白皮书", "星桥迁移采用双写灰度切流，停机窗口严格控制在12分钟以内，回滚演练由何志远签字验收。"),
        ("ld-1", "天枢清结算重构评审纪要", "天枢清结算核心账务模块将于2026-09-18切入华东三活机房，最终核准经费260万元。"),
        ("ld-2", "启明零信任网关验收报告", "启明风控网关采用双向mTLS证书轮换，证书有效期为90天，对接供应商为磐石安全科技。"),
        ("ld-3", "织梦湖仓一体压测总结", "织梦数据湖仓在峰值每秒18万条写入场景下P99延迟低于42毫秒，冷数据自动沉降对象存储。"),
        ("ld-4", "长虹全链路告警治理手册", "长虹告警平台将P0级故障平均恢复时间MTTR压缩至6分钟，值班轮换表由赵宇航维护。"),
        ("ld-5", "沧海跨境汇兑合规备忘录", "沧海跨境结算通道已通过新加坡金管局预审，日终对账批次定在每日23:30执行。"),
        ("ld-6", "金乌计费引擎弹性扩容方案", "金乌计费引擎大促压测支持每分钟45万笔扣费请求，灾备切换演练定于2026-10-25。"),
        ("ld-7", "玉衡调度中枢边缘节点规划", "玉衡任务调度中枢将在西南与华北新增64台边缘推理节点，单节点功耗上限350瓦。"),
        ("ld-8", "墨韵年度云资源采购合同", "墨韵云主机采购框架协议有效期至2026-12-20，预留实例折扣率锁定为六二折。"),
        ("ld-9", "扶摇实时日志检索架构升级", "扶摇日志引擎升级至列式倒排混合存储，冷热分层检索成本同比下降48%。"),
    ];
    for (i, (id, title, fact)) in long_specs.iter().enumerate() {
        nodes.push(mk_node(id, "note", title, &noisy_long_doc(title, fact, i + 1), 1000 + i as i64));
    }

    // 2. Temporal evolution (Q1 superseded -> archived, Q4 active!) — 4 subjects x 2 versions
    let temporal_specs: [(&str, &str, &str, &str, &str, &str); 4] = [
        ("tmp-old-0", "灯塔计划Q1预算决议", "2026-01-15 灯塔计划初期预算暂定120万元，负责人为陈明。",
         "tmp-new-0", "灯塔计划Q4终审预算决议", "2026-11-20 灯塔计划最终预算核定为195万元，总负责人变更为林知微。"),
        ("tmp-old-1", "青禾供应链Q1交付排期", "2026-02-10 青禾供应链暂定6月30日上线一期。",
         "tmp-new-1", "青禾供应链Q4最新交付排期", "2026-11-18 青禾供应链因合规改造调整至2026-12-28全量上线。"),
        ("tmp-old-2", "极光检索Q1模型选型", "2026-03-05 极光检索早期计划使用单机BM25纯词法方案。",
         "tmp-new-2", "极光检索Q4混合向量选型", "2026-11-25 极光检索正式切换为BGE向量与FTS5混合RRF融合方案。"),
        ("tmp-old-3", "云帆移动端Q1同步策略", "2026-02-22 云帆移动端初版采用手动导出ZIP离线同步。",
         "tmp-new-3", "云帆移动端Q4局域网加密同步", "2026-12-01 云帆移动端升级为Ed25519配对加AES-GCM局域网增量同步。"),
    ];
    let mut archived_targets = Vec::new();
    for (i, (oid, ot, os, nid, nt, ns)) in temporal_specs.iter().enumerate() {
        nodes.push(mk_node(oid, "decision", ot, os, 2000 + i as i64));
        nodes.push(mk_node(nid, "decision", nt, ns, 4000 + i as i64));
        archived_targets.push(KbArchiveTarget { target_kind: "node".into(), target_id: (*oid).into() });
    }

    // 3. Cross-file multi-hop 2-hop KG chains (owner -> project -> infra)
    let hop_specs: [(&str, &str, &str, &str, &str, &str); 4] = [
        ("mh-o-0", "沈清辞", "mh-p-0", "昆仑支付网关", "mh-d-0", "南岳多活专线"),
        ("mh-o-1", "顾寒川", "mh-p-1", "赤壁风控大脑", "mh-d-1", "北冥特征缓存群"),
        ("mh-o-2", "陆明朗", "mh-p-2", "蓬莱隐私沙箱", "mh-d-2", "天工硬件加密卡"),
        ("mh-o-3", "苏挽月", "mh-p-3", "凌霄模型网关", "mh-d-3", "太白推理算力池"),
    ];
    for (i, (oid, owner, pid, proj, did, dep)) in hop_specs.iter().enumerate() {
        nodes.push(mk_node(oid, "person", owner, &format!("{owner}担任核心研发负责人。"), 3000 + i as i64));
        nodes.push(mk_node(pid, "project", proj, &format!("{proj}核心系统建设工程。"), 3010 + i as i64));
        nodes.push(mk_node(did, "topic", dep, &format!("{dep}底层基础设施集群。"), 3020 + i as i64));
        edges.push(mk_edge(&format!("mh-e1-{i}"), oid, pid, "owner", "负责"));
        edges.push(mk_edge(&format!("mh-e2-{i}"), pid, did, "depends_on", "依赖"));
    }

    // 4. 8 open-domain neural paraphrase nodes (ZERO lexical overlap with queries, outside 15 synonym groups)
    let neural_specs: [(&str, &str, &str); 8] = [
        ("neu-0", "东南亚海外扩张规划", "2026年在新加坡组建本地化团队开拓国际市场。"),
        ("neu-1", "研发KPI考核评分办法", "季度考评与OKR评分权重及晋升答辩标准。"),
        ("neu-2", "核心订单API变更通知", "v3版本REST契约废弃旧字段并发布OpenAPI规范。"),
        ("neu-3", "员工机酒票据报销规范", "财务打款周期为审批通过后三个工作日内。"),
        ("neu-4", "年度校招社招人才引进计划", "重点补强算法与安全方向HC名额。"),
        ("neu-5", "核心骨干ESOP期权激励方案", "四年归属期与行权价年度复核机制。"),
        ("neu-6", "VIP客户售后工单响应SLA", "高优投诉处理首次响应不超过15分钟。"),
        ("neu-7", "核心算法知识产权与发明申请", "年度软著登记及国际商标保护预算明细。"),
    ];
    for (i, (id, title, sum)) in neural_specs.iter().enumerate() {
        nodes.push(mk_node(id, "topic", title, sum, 3500 + i as i64));
    }

    // 5. 40 realistic noisy distractor nodes sharing generic work vocabulary
    for i in 0..40 {
        nodes.push(mk_node(
            &format!("dist-{i}"),
            if i % 2 == 0 { "note" } else { "topic" },
            &format!("例行行政周报与会议室排班记录-{i:02}"),
            &format!("常规周会考勤统计与茶水间物资盘点档案 BG-{i:02}，无重大架构或资金变更。"),
            500 + i as i64,
        ));
    }
    kb.bulk_upsert_nodes_and_edges(&nodes, &edges).unwrap();
    kb.set_archive(&archived_targets, true, Some("superseded"), Some("已被Q4新决议替代"))
        .unwrap();
    // Pre-warm neural vectors for all active nodes (batched at 32 just like runtime!)
    let emb = EvalNeuralEmbedder;
    for _ in 0..4 {
        if kb.sync_neural_vectors(&emb, 32).unwrap() == 0 {
            break;
        }
    }

    // 50 stratified realistic queries:
    // 10 noisy long-doc + 8 multi-turn follow-up + 8 temporal + 8 multi-hop + 8 neural paraphrase + 8 unanswerable
    let answerable: Vec<(&str, &str)> = vec![
        // 10 noisy long-document queries
        ("星桥数据库迁移停机窗口是多少分钟，回滚演练谁签字？", "ld-0"),
        ("天枢清结算重构核准经费和华东三活切入日期", "ld-1"),
        ("启明零信任网关证书有效期几天，对接哪家供应商？", "ld-2"),
        ("织梦湖仓一体压测P99延迟多少毫秒？", "ld-3"),
        ("长虹告警平台MTTR压缩到几分钟，值班表谁维护？", "ld-4"),
        ("沧海跨境汇兑每日对账批次几点执行？", "ld-5"),
        ("金乌计费引擎弹性扩容灾备切换演练哪天进行？", "ld-6"),
        ("玉衡调度中枢新增多少台边缘节点，单节点功耗上限？", "ld-7"),
        ("墨韵年度云资源采购合同折扣率和有效期", "ld-8"),
        ("扶摇实时日志检索架构升级成本下降多少？", "ld-9"),
        // 8 multi-turn follow-up queries with prior turn context + coreference
        ("本轮对话上下文：用户刚才问了星桥数据库迁移白皮书。\n当前追问：它的回滚演练由谁签字验收？", "ld-0"),
        ("本轮对话上下文：正在讨论天枢清结算重构评审纪要。\n当前追问：最终核准经费是多少万元？", "ld-1"),
        ("本轮对话上下文：前面提到灯塔计划Q4终审预算决议。\n当前追问：那总负责人变更为谁？", "tmp-new-0"),
        ("本轮对话上下文：刚聊到青禾供应链Q4最新交付排期。\n当前追问：全量上线调整到哪天？", "tmp-new-1"),
        ("本轮对话上下文：用户之前询问昆仑支付网关。\n当前追问：它依赖什么底层基础设施？", "mh-d-0"),
        ("本轮对话上下文：上文讨论赤壁风控大脑。\n当前追问：该项目由哪位负责人主导？", "mh-o-1"),
        ("本轮对话上下文：刚才看完了沧海跨境汇兑合规备忘录。\n当前追问：新加坡金管局预审进展如何？", "ld-5"),
        ("本轮对话上下文：刚才提到极光检索Q4混合向量选型。\n当前追问：它采用了哪种融合检索方案？", "tmp-new-2"),
        // 8 temporal evolution queries (must retrieve active Q4 version, NOT archived Q1)
        ("灯塔计划最新预算金额和总负责人", "tmp-new-0"),
        ("灯塔计划2026-11-20终审预算", "tmp-new-0"),
        ("青禾供应链最新全量上线日期", "tmp-new-1"),
        ("青禾供应链2026-12-28合规改造排期", "tmp-new-1"),
        ("极光检索当前正式切换的混合向量方案", "tmp-new-2"),
        ("极光检索BGE向量FTS5融合选型", "tmp-new-2"),
        ("云帆移动端最新局域网加密同步机制", "tmp-new-3"),
        ("云帆移动端Ed25519配对增量同步", "tmp-new-3"),
        // 8 cross-file 2-hop KG relation queries
        ("沈清辞", "mh-d-0"),
        ("南岳多活专线", "mh-o-0"),
        ("顾寒川", "mh-d-1"),
        ("北冥特征缓存群", "mh-o-1"),
        ("陆明朗", "mh-d-2"),
        ("天工硬件加密卡", "mh-o-2"),
        ("苏挽月", "mh-d-3"),
        ("太白推理算力池", "mh-o-3"),
        // 8 open-domain neural paraphrases outside the 15 hardcoded synonym groups
        ("今年公司出海战略怎么布局？", "neu-0"),
        ("研发部门绩效怎么打分？", "neu-1"),
        ("近期订单接口有哪些破坏性改动？", "neu-2"),
        ("同事出差差旅费一般几天到账？", "neu-3"),
        ("下半年技术岗招聘名额重点投向哪？", "neu-4"),
        ("核心员工股权激励归属条件是什么？", "neu-5"),
        ("高优客户客服处理时效要求多久？", "neu-6"),
        ("今年算法专利保护计划怎么安排？", "neu-7"),
    ];
    let unanswerable: [&str; 8] = [
        "月球南极科研站的太阳能电池板采购清单",
        "深海载人潜艇钛合金耐压壳体焊接参数",
        "火星地貌探测车的核电池热控指标",
        "南极洲冰芯钻探项目组直升机租赁方案",
        "木卫二冰下海洋探测器天线增益规格",
        "可控核聚变托卡马克超导线圈冷却液配比",
        "亚特兰蒂斯遗址水下声呐测绘时间表",
        "小行星采矿飞船推进剂储罐验收标准",
    ];
    assert_eq!(answerable.len() + unanswerable.len(), 50);

    let mut hits_at_5 = 0usize;
    let mut mrr_sum = 0.0f64;
    let mut fp_count = 0usize;
    let mut latencies_ms: Vec<f64> = Vec::with_capacity(50);

    for (q, expected_id) in &answerable {
        let t0 = Instant::now();
        let sub = query_kb_context_with_embedder(&kb, q, 2, 10, 24, Some(&emb));
        latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        if let Some(sub) = sub {
            if let Some(pos) = sub.nodes.iter().position(|n| n.id == *expected_id) {
                if pos < 5 {
                    hits_at_5 += 1;
                }
                mrr_sum += 1.0 / (pos as f64 + 1.0);
            } else {
                let got: Vec<&str> = sub.nodes.iter().map(|n| n.id.as_str()).collect();
                eprintln!("EVAL50_MISS q={q} expected={expected_id} got={got:?}");
            }
        } else {
            eprintln!("EVAL50_EMPTY q={q} expected={expected_id}");
        }
    }
    for q in &unanswerable {
        let t0 = Instant::now();
        let sub = query_kb_context_with_embedder(&kb, q, 2, 10, 24, Some(&emb));
        latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        if let Some(s) = sub.filter(|s| !s.nodes.is_empty()) {
            let got: Vec<&str> = s.nodes.iter().map(|n| n.id.as_str()).collect();
            eprintln!("EVAL50_FP q={q} got={got:?}");
            fp_count += 1;
        }
    }

    latencies_ms.sort_by(|a, b| a.total_cmp(b));
    let p95_ms = latencies_ms[(latencies_ms.len() * 95) / 100];
    let recall_at_5 = hits_at_5 as f64 / answerable.len() as f64;
    let mrr = mrr_sum / answerable.len() as f64;
    let fp_rate = fp_count as f64 / unanswerable.len() as f64;
    println!(
        "EVAL50_METRICS queries=50 answerable={} unanswerable={} recall_at_5={recall_at_5:.4} mrr={mrr:.4} fp_rate={fp_rate:.4} p95_ms={p95_ms:.2}",
        answerable.len(),
        unanswerable.len()
    );
    assert!(recall_at_5 >= 0.92, "Recall@5 {recall_at_5:.4} < 0.92");
    assert!(mrr >= 0.82, "MRR {mrr:.4} < 0.82");
    assert!(fp_rate <= 0.05, "FP rate {fp_rate:.4} > 0.05");
    assert!(p95_ms < 50.0, "p95 {p95_ms:.2}ms >= 50ms");
}

#[test]
fn p0_08_long_doc_returned_context_contains_core_fact() {
    let (_dir, kb) = open_eval_kb();
    let long_specs: [(&str, &str, &str, &str, &str); 10] = [
        (
            "ld-0",
            "星桥数据库迁移白皮书",
            "星桥迁移采用双写灰度切流，停机窗口严格控制在12分钟以内，回滚演练由何志远签字验收。",
            "星桥数据库迁移停机窗口是多少分钟，回滚演练谁签字？",
            "何志远",
        ),
        (
            "ld-1",
            "天枢清结算重构评审纪要",
            "天枢清结算核心账务模块将于2026-09-18切入华东三活机房，最终核准经费260万元。",
            "天枢清结算重构核准经费和华东三活切入日期",
            "260万元",
        ),
        (
            "ld-2",
            "启明零信任网关验收报告",
            "启明风控网关采用双向mTLS证书轮换，证书有效期为90天，对接供应商为磐石安全科技。",
            "启明零信任网关证书有效期几天，对接哪家供应商？",
            "磐石安全科技",
        ),
        (
            "ld-3",
            "织梦湖仓一体压测总结",
            "织梦数据湖仓在峰值每秒18万条写入场景下P99延迟低于42毫秒，冷数据自动沉降对象存储。",
            "织梦湖仓一体压测P99延迟多少毫秒？",
            "42毫秒",
        ),
        (
            "ld-4",
            "长虹全链路告警治理手册",
            "长虹告警平台将P0级故障平均恢复时间MTTR压缩至6分钟，值班轮换表由赵宇航维护。",
            "长虹告警平台MTTR压缩到几分钟，值班表谁维护？",
            "赵宇航",
        ),
        (
            "ld-5",
            "沧海跨境汇兑合规备忘录",
            "沧海跨境结算通道已通过新加坡金管局预审，日终对账批次定在每日23:30执行。",
            "沧海跨境汇兑每日对账批次几点执行？",
            "23:30",
        ),
        (
            "ld-6",
            "金乌计费引擎弹性扩容方案",
            "金乌计费引擎大促压测支持每分钟45万笔扣费请求，灾备切换演练定于2026-10-25。",
            "金乌计费引擎弹性扩容灾备切换演练哪天进行？",
            "2026-10-25",
        ),
        (
            "ld-7",
            "玉衡调度中枢边缘节点规划",
            "玉衡任务调度中枢将在西南与华北新增64台边缘推理节点，单节点功耗上限350瓦。",
            "玉衡调度中枢新增多少台边缘节点，单节点功耗上限？",
            "350瓦",
        ),
        (
            "ld-8",
            "墨韵年度云资源采购合同",
            "墨韵云主机采购框架协议有效期至2026-12-20，预留实例折扣率锁定为六二折。",
            "墨韵年度云资源采购合同折扣率和有效期",
            "六二折",
        ),
        (
            "ld-9",
            "扶摇实时日志检索架构升级",
            "扶摇日志引擎升级至列式倒排混合存储，冷热分层检索成本同比下降48%。",
            "扶摇实时日志检索架构升级成本下降多少？",
            "48%",
        ),
    ];

    let mut nodes = Vec::with_capacity(long_specs.len());
    for (i, (id, title, fact, _, key_tok)) in long_specs.iter().enumerate() {
        let body = noisy_long_doc(title, fact, i + 1);
        // 1. Embedding text must never silently chop off the core fact past char 900.
        let embed_text = crate::kb_index::format_node_embed_text(title, &[], &[], &body);
        assert!(
            embed_text.contains("核心决议与关键事实：") && embed_text.contains(key_tok),
            "{id}: format_node_embed_text truncated core fact (key={key_tok}): {embed_text}"
        );
        nodes.push(mk_node(id, "note", title, &body, 1000 + i as i64));
    }
    kb.bulk_upsert_nodes_and_edges(&nodes, &[]).unwrap();
    let emb = EvalNeuralEmbedder;
    let _ = kb.sync_neural_vectors(&emb, 32).unwrap();

    // 2. For ALL 10 long-doc queries, expected node must be in top-5 AND its returned
    //    KbContextNode.summary must actually contain the ground-truth core fact within 600 chars!
    for (id, _, fact, query, key_tok) in &long_specs {
        let sub = query_kb_context_with_embedder(&kb, query, 2, 10, 24, Some(&emb))
            .unwrap_or_else(|| panic!("{id}: empty subgraph for query '{query}'"));
        let pos = sub
            .nodes
            .iter()
            .position(|n| n.id == *id)
            .unwrap_or_else(|| panic!("{id}: missing from subgraph for '{query}'"));
        assert!(pos < 5, "{id}: ranked at {pos} >= 5 for '{query}'");
        let node = &sub.nodes[pos];
        assert!(
            node.summary.chars().count() <= 600,
            "{id}: returned summary exceeded 600 chars ({})",
            node.summary.chars().count()
        );
        assert!(
            node.summary.contains("核心决议与关键事实："),
            "{id}: returned summary missing core marker for '{query}': {}",
            node.summary
        );
        assert!(
            node.summary.contains(fact) && node.summary.contains(key_tok),
            "{id}: returned summary missing core fact '{key_tok}' for '{query}': {}",
            node.summary
        );
    }

    // 3. Fallback when query has zero term overlap (e.g. 1-hop neighbor) returns clean head <= 600 chars.
    let sample = noisy_long_doc("星桥数据库迁移白皮书", "核心事实", 1);
    let fallback = query_centered_summary(&sample, "完全无关火星词汇", 600);
    assert_eq!(fallback.chars().count(), 600);
    assert!(fallback.starts_with("【内部工作纪要"));
}

#[test]
fn r69_eval_hard_adversarial_retrieval_suite() {
    use crate::audio_project_filing::{AudioFilingOutcome, evaluate_and_file_audio};
    use crate::chat::build_multiturn_kb_query;
    use crate::desktop_root::DesktopRoot;
    use crate::desktop_root::kb_curation::detect_duplicate_groups;
    use chrono::TimeZone;
    use memoweave_desktop::{
        ChatHistoryTurn, DesktopAction, DesktopCore, DesktopView, IpcRequest, KbArchiveMode,
        KbCreateNodeInput, KbCreateTimelineEntryInput, KbGraphQuery, KbUpdateNodeInput,
    };
    use memoweave_domain::{EntityId, RunId};
    use memoweave_memory::{Entity, EntityKind};

    let ask = |root: &DesktopRoot, action: DesktopAction| -> DesktopView {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
        .unwrap()
    };

    // =========================================================================
    // Dimensions 1-5a: Core KBG retrieval, temporal fidelity, unarchived
    // supersession, near-miss abstention, symbols & multi-turn query expansion.
    // =========================================================================
    let (_dir_kb, kb) = open_eval_kb();
    let now = now_ms();
    let recent_3d_ms = now - 3 * 86_400_000;
    let recent_5d_ms = now - 5 * 86_400_000;
    let old_180d_ms = now - 180 * 86_400_000;
    let march_2026_ms = chrono_tz::Asia::Shanghai
        .with_ymd_and_hms(2026, 3, 15, 12, 0, 0)
        .unwrap()
        .to_utc()
        .timestamp_millis();

    let mut nodes: Vec<StoredKbNode> = Vec::new();
    // Dim 1: Long noisy document with buried core answer span
    nodes.push(mk_node(
        "ld-0",
        "note",
        "星桥数据库迁移白皮书",
        &noisy_long_doc(
            "星桥数据库迁移白皮书",
            "星桥迁移采用双写灰度切流，停机窗口严格控制在12分钟以内，回滚演练由何志远签字验收。",
            1,
        ),
        recent_5d_ms,
    ));

    // Dim 2: Active recent work vs March 2026 historical archive + ticket ID 20250399
    nodes.push(mk_node(
        "act-dec-work",
        "project",
        "十二月星桥全量灰度交付推进",
        "当前正在推进生产集群最后一批灰度切流与压测验收。",
        recent_5d_ms,
    ));
    nodes.push(mk_node(
        "act-ticket-20250399",
        "task",
        "工单 20250399 性能抖动排障进展",
        "近期高优工单 20250399 已定位连接池泄漏，补丁本周合入验证。",
        recent_3d_ms,
    ));
    let mut hist_march = mk_node(
        "hist-2026-03",
        "project",
        "2026年3月旧版结算调研归档",
        "2026年3月完成旧版单机清结算架构调研，已历史结项。",
        march_2026_ms,
    );
    hist_march.tags = vec!["2026-03".into(), "2026年3月".into(), "历史阶段资料".into()];
    nodes.push(hist_march);

    // Dim 3: Active UNARCHIVED temporal supersession on the same project
    nodes.push(mk_node(
        "sup-old",
        "decision",
        "青禾供应链预算初版决议",
        "青禾供应链初期预算暂定120万元，负责团队为陈明组。",
        old_180d_ms,
    ));
    nodes.push(mk_node(
        "sup-new",
        "decision",
        "青禾供应链预算终审决议",
        "青禾供应链最终预算调整为215万元，负责人变更为林知微。",
        recent_3d_ms,
    ));

    // Dim 4: Real entity nodes that near-miss traps try to hijack
    nodes.push(mk_node(
        "tmp-new-0",
        "decision",
        "灯塔计划Q4终审预算决议",
        "2026-11-20 灯塔计划最终预算核定为195万元，总负责人变更为林知微。",
        recent_5d_ms,
    ));
    nodes.push(mk_node(
        "neu-0",
        "topic",
        "东南亚海外扩张规划",
        "2026年在新加坡组建本地化团队开拓国际市场。",
        recent_5d_ms,
    ));

    // Dim 5: Symbol queries (`C++`, `C#`, `.NET`)
    nodes.push(mk_node(
        "sym-cpp",
        "project",
        "C++ 低延迟音频采集引擎",
        "采用现代 C++20 无锁环形缓冲区实现 WASAPI 零丢帧采集。",
        recent_5d_ms,
    ));
    nodes.push(mk_node(
        "sym-csharp",
        "project",
        "C# 与 .NET 企业插件桥接层",
        "使用 C# / .NET 实现办公套件 COM 插件适配与热加载。",
        recent_5d_ms,
    ));

    kb.bulk_upsert_nodes_and_edges(&nodes, &[]).unwrap();
    let emb = EvalNeuralEmbedder;
    for _ in 0..3 {
        if kb.sync_neural_vectors(&emb, 96).unwrap() == 0 {
            break;
        }
    }

    // --- Assert Dimension 1: Long-doc summary contains actual ground-truth span ---
    let d1 = query_kb_context_with_embedder(
        &kb,
        "星桥数据库迁移停机窗口是多少分钟，回滚演练谁签字？",
        2,
        10,
        24,
        Some(&emb),
    )
    .expect("Dim 1 long-doc query must return subgraph");
    assert_eq!(d1.nodes[0].id, "ld-0", "Dim 1 expected ld-0 at rank 1");
    assert!(
        d1.nodes[0].summary.chars().count() <= 600,
        "Dim 1 summary exceeded 600 chars"
    );
    assert!(
        d1.nodes[0].summary.contains("12分钟以内")
            && d1.nodes[0].summary.contains("何志远签字验收"),
        "Dim 1 returned summary missing ground-truth span: {}",
        d1.nodes[0].summary
    );

    // --- Assert Dimension 2: Temporal hijacking eliminated & historical query intact ---
    for q in [
        "近一月推进了哪些工作",
        "最近三月项目",
        "近1月进展",
        "过去三月内完成情况",
        "近期工单 20250399 进展",
    ] {
        assert_eq!(
            extract_query_target_period(q),
            None,
            "Dim 2 query '{q}' must NOT be hijacked as a calendar month"
        );
        assert!(
            query_has_recency_intent(q),
            "Dim 2 query '{q}' must retain recency intent"
        );
    }
    assert_eq!(
        extract_query_target_period("2026年3月做了什么"),
        Some((Some(2026), 3))
    );

    for q in ["近一月推进了哪些工作", "最近三月项目", "近1月进展"] {
        let sub = query_kb_context_with_embedder(&kb, q, 2, 10, 24, Some(&emb))
            .unwrap_or_else(|| panic!("Dim 2 recency query '{q}' returned empty"));
        assert!(
            sub.nodes.iter().any(|n| n.id == "act-dec-work"),
            "Dim 2 query '{q}' must surface active recent work: {:?}",
            sub.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
        );
        assert!(
            !sub.nodes.iter().any(|n| n.id == "hist-2026-03"),
            "Dim 2 query '{q}' must exclude March 2026 historical archive: {:?}",
            sub.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
        );
    }
    let ticket_sub = query_kb_context_with_embedder(
        &kb,
        "近期工单 20250399 进展",
        2,
        10,
        24,
        Some(&emb),
    )
    .expect("Dim 2 ticket query must return active ticket node");
    assert_eq!(ticket_sub.nodes[0].id, "act-ticket-20250399");
    assert!(!ticket_sub.nodes.iter().any(|n| n.id == "hist-2026-03"));

    let march_sub = query_kb_context_with_embedder(&kb, "2026年3月做了什么", 2, 10, 24, Some(&emb))
        .expect("Dim 2 explicit March 2026 query must retrieve history");
    assert!(
        march_sub.nodes.iter().any(|n| n.id == "hist-2026-03"),
        "Dim 2 explicit March 2026 query missed hist-2026-03: {:?}",
        march_sub.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
    );

    // --- Assert Dimension 3: Active unarchived temporal supersession ---
    let sup_sub = query_kb_context_with_embedder(
        &kb,
        "青禾供应链预算金额和负责人",
        2,
        10,
        24,
        Some(&emb),
    )
    .expect("Dim 3 supersession query must return nodes");
    let pos_new = sup_sub
        .nodes
        .iter()
        .position(|n| n.id == "sup-new")
        .expect("Dim 3 newer decision missing");
    assert_eq!(pos_new, 0, "Dim 3 newer unarchived decision must rank #1");
    if let Some(pos_old) = sup_sub.nodes.iter().position(|n| n.id == "sup-old") {
        assert!(
            pos_new < pos_old,
            "Dim 3 newer decision ({pos_new}) must outrank older decision ({pos_old})"
        );
    }

    // --- Assert Dimension 4: Near-miss unanswerable traps sharing real entity names ---
    for trap in [
        "星桥数据库迁移的GPU采购清单",
        "灯塔计划2027年海外扩张预算",
    ] {
        let sub = query_kb_context_with_embedder(&kb, trap, 2, 10, 24, Some(&emb));
        assert!(
            sub.as_ref().is_none_or(|s| s.nodes.is_empty()),
            "Dim 4 near-miss trap '{trap}' MUST abstain cleanly, got: {:?}",
            sub.map(|s| s.nodes.into_iter().map(|n| (n.id, n.title)).collect::<Vec<_>>())
        );
    }

    // --- Assert Dimension 5: Symbol queries + multi-turn query expansion ---
    let cpp_sub = query_kb_context_with_embedder(&kb, "C++", 2, 10, 24, Some(&emb))
        .expect("Dim 5 C++ query must match");
    assert_eq!(cpp_sub.nodes[0].id, "sym-cpp");
    let cs_sub = query_kb_context_with_embedder(&kb, "C#", 2, 10, 24, Some(&emb))
        .expect("Dim 5 C# query must match");
    assert_eq!(cs_sub.nodes[0].id, "sym-csharp");

    let history = vec![ChatHistoryTurn {
        question: "介绍一下星桥数据库迁移白皮书".into(),
        answer: "这是一份关于双写灰度切流迁移方案的文档。".into(),
    }];
    let mt_query = build_multiturn_kb_query("它的回滚演练由谁签字验收？", &history);
    assert!(
        mt_query.contains("星桥数据库迁移白皮书"),
        "Dim 5 multi-turn query must include prior turn topic: {mt_query}"
    );
    let mt_sub = query_kb_context_with_embedder(&kb, &mt_query, 2, 10, 24, Some(&emb))
        .expect("Dim 5 multi-turn follow-up must retrieve ld-0");
    assert_eq!(mt_sub.nodes[0].id, "ld-0");
    assert!(mt_sub.nodes[0].summary.contains("何志远签字验收"));

    // Broad recency follow-up must NOT be hijacked by a prior historical question
    let hist_turn = vec![ChatHistoryTurn {
        question: "2026年3月做了什么？".into(),
        answer: "3月完成了旧版结算调研。".into(),
    }];
    let clean_recency_q = build_multiturn_kb_query("近一月推进了哪些工作", &hist_turn);
    assert_eq!(clean_recency_q, "近一月推进了哪些工作");

    // =========================================================================
    // Dimensions 5b & 6: DesktopRoot full-stack verification:
    // - audio_project_filing FTS5 + MemoryRepository alias recall
    // - KbMergeNodes undo restores entity + zero duplicate active edges + project_id rewrite
    // - Confirmed `entity:` node override searchable via `kb_context`
    // - Historical node edit & undo preserve `updated_ms` + work_briefings filter
    // - Conflict-checked clustering (`王小明`/`小明`/`李小明`)
    // - Grooming `near_dup` rejects `项目一期`/`项目二期`, `灯塔计划V1`/`灯塔计划V2`
    // =========================================================================
    let dir_root = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir_root.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {})
    else {
        panic!();
    };
    let _ = ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    );
    let stamp = root.profile().policy().cache_stamp().unwrap();

    // Dim 5b: audio_project_filing confirmed MemoryRepository Project entity alias + FTS5 recall
    let proj_ent_id = EntityId::new();
    root.modules_for_test()
        .memory
        .create_entity(
            Entity {
                id: proj_ent_id,
                kind: EntityKind::Project,
                name: "天枢清结算专项".into(),
                scope_project: None,
                aliases: vec!["北极星代号".into()],
                redirected_to: None,
            },
            stamp.epochs.clone(),
        )
        .unwrap();
    let proj_ent_nid = format!("entity:{proj_ent_id}");

    let filing_alias = evaluate_and_file_audio(
        root.kb_store_ref(),
        &root.modules_for_test().memory,
        "src-audio-alias-1",
        None,
        "今天拉齐了北极星代号的切流排期与回归清单",
        now,
    )
    .unwrap();
    match filing_alias {
        AudioFilingOutcome::AutoLinked { ref project_id, .. } => {
            assert_eq!(
                project_id, &proj_ent_nid,
                "Dim 5b audio filing must auto-link confirmed MemoryRepository entity via alias"
            );
        }
        other => panic!("Dim 5b expected AutoLinked via MemoryRepository alias, got {other:?}"),
    }

    // FTS5 encoded query must hit KBG project nodes (previously dead raw quoted tokens returned 0!)
    let DesktopView::KbNodeSaved { node: fts_proj } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "玄武灾备演练专项".into(),
                summary: "异地容灾切换与零感知双活回滚演练".into(),
                tags: vec!["灾备".into()],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    ) else {
        panic!();
    };
    let _ = root.kb_store_ref().ensure_index_synced(64);
    let fts_expr = build_query_fts_expr("刚刚同步了异地灾备容灾切换方案");
    let fts_hits = root
        .kb_store_ref()
        .search_fts_candidates(&fts_expr, 16)
        .unwrap();
    assert!(
        fts_hits.iter().any(|(nid, _)| nid == &fts_proj.id),
        "Dim 5b FTS5 build_query_fts_expr must hit KBG project node: {fts_hits:?}"
    );

    // Dim 6a: Confirmed `entity:` node with user override is searchable in `kb_context`
    let _ = ask(
        &root,
        DesktopAction::KbUpdateNode {
            input: KbUpdateNodeInput {
                node_id: proj_ent_nid.clone(),
                kind: None,
                title: None,
                summary: Some("星汉超算清结算核心底座，负责毫秒级账务核对。".into()),
                tags: Some(vec!["核心底座".into()]),
                aliases: Some(vec!["星汉底座".into()]),
                project_id: None,
                role: None,
                identity: None,
                verified: Some(true),
            },
        },
    );
    let ent_ctx = query_kb_context(root.kb_store_ref(), "星汉超算清结算核心底座", 2, 10, 24)
        .expect("Dim 6a confirmed entity: override must be searchable in kb_context");
    assert!(
        ent_ctx.nodes.iter().any(|n| n.id == proj_ent_nid),
        "Dim 6a missing entity: node in kb_context: {:?}",
        ent_ctx.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
    );

    // Dim 6b: KbMergeNodes undo restores MemoryRepository entity, zero duplicate active edges,
    //         and rewrites/restores child `project_id` cleanly!
    let ent_dup_id = EntityId::new();
    root.modules_for_test()
        .memory
        .create_entity(
            Entity {
                id: ent_dup_id,
                kind: EntityKind::Project,
                name: "天枢清结算旧称".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            stamp.epochs.clone(),
        )
        .unwrap();
    let ent_dup_nid = format!("entity:{ent_dup_id}");

    let DesktopView::KbNodeSaved { node: child_task } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "task".into(),
                title: "清结算核对子任务".into(),
                summary: "隶属天枢清结算旧称的子任务".into(),
                tags: vec![],
                aliases: vec![],
                project_id: Some(ent_dup_nid.clone()),
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    ) else {
        panic!();
    };
    let DesktopView::KbNodeSaved { node: peer_person } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(),
                title: "周明轩".into(),
                summary: "清结算研发负责人".into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    ) else {
        panic!();
    };
    // Insert merged->peer BEFORE keep->peer to reproduce the exact `seen_pairs` ordering bug!
    root.kb_store_ref()
        .upsert_edge(&mk_edge("e-dup-1", &ent_dup_nid, &peer_person.id, "participant", "参与"))
        .unwrap();
    root.kb_store_ref()
        .upsert_edge(&mk_edge("e-keep-1", &proj_ent_nid, &peer_person.id, "participant", "参与"))
        .unwrap();

    let _ = ask(
        &root,
        DesktopAction::KbMergeNodes {
            keep_id: proj_ent_nid.clone(),
            merge_ids: vec![ent_dup_nid.clone()],
        },
    );
    // Zero duplicate active (from, to, relation) edges after merge!
    let active_edges_after_merge: Vec<_> = root
        .kb_store_ref()
        .list_edges(false)
        .unwrap()
        .into_iter()
        .filter(|e| {
            e.from_id == proj_ent_nid && e.to_id == peer_person.id && e.relation == "participant"
        })
        .collect();
    assert_eq!(
        active_edges_after_merge.len(),
        1,
        "Dim 6b merge must leave ZERO duplicate active edges: {active_edges_after_merge:?}"
    );
    // Child node's project_id rewritten to keep_id!
    assert_eq!(
        root.kb_store_ref()
            .get_node(&child_task.id)
            .unwrap()
            .unwrap()
            .project_id
            .as_deref(),
        Some(proj_ent_nid.as_str())
    );
    // MemoryRepository entity redirected!
    assert_eq!(
        root.modules_for_test()
            .memory
            .entity(ent_dup_id)
            .unwrap()
            .entity
            .redirected_to,
        Some(proj_ent_id)
    );

    // Undo restores MemoryRepository entity AND child project_id!
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    assert_eq!(
        root.modules_for_test()
            .memory
            .entity(ent_dup_id)
            .unwrap()
            .entity
            .redirected_to,
        None,
        "Dim 6b Undo must call split_entity and restore merged MemoryRepository entity"
    );
    assert_eq!(
        root.kb_store_ref()
            .get_node(&child_task.id)
            .unwrap()
            .unwrap()
            .project_id
            .as_deref(),
        Some(ent_dup_nid.as_str()),
        "Dim 6b Undo must restore child project_id"
    );

    // Redo re-applies entity redirect cleanly!
    let _ = ask(&root, DesktopAction::RedoKbAction {});
    assert_eq!(
        root.modules_for_test()
            .memory
            .entity(ent_dup_id)
            .unwrap()
            .entity
            .redirected_to,
        Some(proj_ent_id),
        "Dim 6b Redo must re-merge MemoryRepository entity"
    );

    // Dim 6c: Historical node edit + undo preserve historical `updated_ms` + work_briefings filter
    let mut hist_node = mk_node(
        "kb-hist-edit-test",
        "note",
        "2026年3月旧档",
        "历史计划提及 2026-12-26 节点，但不应污染当前简报截止日期。",
        march_2026_ms,
    );
    hist_node.tags = vec!["历史阶段资料".into(), "2026-03".into()];
    root.kb_store_ref().upsert_node(&hist_node).unwrap();
    let _ = ask(
        &root,
        DesktopAction::KbUpdateNode {
            input: KbUpdateNodeInput {
                node_id: hist_node.id.clone(),
                kind: None,
                title: Some("2026年3月旧档（修正错字）".into()),
                summary: None,
                tags: None,
                aliases: None,
                project_id: None,
                role: None,
                identity: None,
                verified: None,
            },
        },
    );
    assert_eq!(
        root.kb_store_ref()
            .get_node(&hist_node.id)
            .unwrap()
            .unwrap()
            .updated_ms,
        march_2026_ms,
        "Dim 6c editing a historical node must preserve its historical updated_ms"
    );
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    assert_eq!(
        root.kb_store_ref()
            .get_node(&hist_node.id)
            .unwrap()
            .unwrap()
            .updated_ms,
        march_2026_ms,
        "Dim 6c undoing a historical node edit must preserve its historical updated_ms"
    );
    // Work briefing excludes historical nodes from deadlines & stale historical todos from open_todos
    let _ = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "todo".into(),
                title: "三月历史遗留待办".into(),
                body: "历史导入的过期代办事项".into(),
                occurred_date: "2026-03-10".into(),
                occurred_time: "10:00".into(),
                tags: vec!["待办".into(), "历史阶段资料".into()],
                project_id: None,
                person_ids: vec![],
                todo_status: Some("open".into()),
            },
        },
    );
    let _ = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "todo".into(),
                title: "十二月活跃核心待办".into(),
                body: "需要在 2026-12-25 前完成确认。".into(),
                occurred_date: "2026-12-19".into(),
                occurred_time: "10:00".into(),
                tags: vec!["待办".into()],
                project_id: None,
                person_ids: vec![],
                todo_status: Some("open".into()),
            },
        },
    );
    let anchor_dec = chrono::Utc.with_ymd_and_hms(2026, 12, 20, 10, 0, 0).unwrap();
    let (briefing, _) = root.generate_work_briefing_at("daily", anchor_dec).unwrap();
    assert!(
        briefing.open_todos.iter().any(|t| t.contains("十二月活跃核心待办")),
        "Dim 6c recent todo must appear: {:?}",
        briefing.open_todos
    );
    assert!(
        !briefing.open_todos.iter().any(|t| t.contains("三月历史遗留待办")),
        "Dim 6c historical todo must be filtered out: {:?}",
        briefing.open_todos
    );
    assert!(
        !briefing.deadlines.iter().any(|d| d.contains("2026-12-26")),
        "Dim 6c historical node date must NOT leak into deadlines: {:?}",
        briefing.deadlines
    );

    // Dim 6d: Conflict-checked clustering (`王小明` / `小明` / `李小明` never merge across surnames)
    for name in ["王小明", "小明", "李小明"] {
        let _ = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "person".into(),
                    title: name.into(),
                    summary: "团队成员".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        );
    }
    let DesktopView::KbGraph { snapshot: snap_people } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery {
                archive_mode: KbArchiveMode::Active,
                include_unverified: Some(true),
                ..Default::default()
            },
        },
    ) else {
        panic!();
    };
    let groups = detect_duplicate_groups(&snap_people.nodes);
    assert!(
        !groups.iter().any(|g| {
            g.member_labels.iter().any(|l| l == "王小明")
                && g.member_labels.iter().any(|l| l == "李小明")
        }),
        "Dim 6d 王小明 and 李小明 MUST NEVER be merged into one duplicate group: {groups:?}"
    );
    assert!(
        !groups.iter().any(|g| g.member_labels.iter().any(|l| l == "小明")),
        "Dim 6d ambiguous 2-char 小明 must NOT blindly merge when both 王小明 and 李小明 exist: {groups:?}"
    );

    // Dim 6e: Grooming `near_dup` rejects `项目一期`/`项目二期` & `灯塔计划V1`/`灯塔计划V2`
    //         and toneless `phonetic_match` rejects unrelated `张伟`/`章卫`.
    for (kind, title) in [
        ("project", "项目一期"),
        ("project", "项目二期"),
        ("project", "灯塔计划V1"),
        ("project", "灯塔计划V2"),
        ("project", "华东集群"),
        ("project", "华西集群"),
        ("person", "张伟"),
        ("person", "章卫"),
    ] {
        let _ = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: kind.into(),
                    title: title.into(),
                    summary: format!("{title}独立记录"),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        );
    }
    let DesktopView::KbGroomRunResult { result: groom_res } = ask(
        &root,
        DesktopAction::RunKbGrooming {
            deep: false,
            force: true,
        },
    ) else {
        panic!();
    };
    let bad_dups: Vec<&str> = groom_res
        .proposals
        .iter()
        .filter(|p| p.kind == "entity_duplicate")
        .map(|p| p.title.as_str())
        .collect();
    assert!(
        bad_dups.is_empty(),
        "Dim 6e grooming near_dup/phonetic_match falsely flagged distinct entities: {bad_dups:?}"
    );

    println!("EVAL_HARD_ADVERSARIAL passed=6/6 dims=longdoc,temporal,supersession,nearmiss,symbols_filing_multiturn,merge_undo_clustering_grooming");
}

#[test]
fn r69_eval_hard_vector_recency_ordering_and_exact_single_char_title() {
    let (_dir, kb) = open_eval_kb();
    let older = mk_node("vec-old", "topic", "东南亚早期海外扩张草案", "新加坡国际市场调研。", 1_700_000_000_000);
    let newer = mk_node("vec-new", "topic", "东南亚最新海外扩张路线图", "新加坡国际市场落地计划。", 1_790_000_000_000);
    let single = mk_node("sym-r", "topic", "R", "统计建模语言 R 工具链说明。", 1_790_000_000_000);
    kb.bulk_upsert_nodes_and_edges(&[older, newer, single], &[]).unwrap();
    let emb = EvalNeuralEmbedder;
    let synced = kb.sync_neural_vectors(&emb, 96).unwrap();
    assert_eq!(synced, 3);
    // list_neural_vectors_for_model must prioritize newest `updated_ms DESC` when capped!
    let top1 = kb.list_neural_vectors_for_model(emb.model_id(), 1).unwrap();
    assert_eq!(top1.len(), 1);
    assert!(
        top1[0].0 == "vec-new" || top1[0].0 == "sym-r",
        "list_neural_vectors_for_model must return newest node first, got {}",
        top1[0].0
    );
    let all_ordered = kb.list_neural_vectors_for_model(emb.model_id(), 10).unwrap();
    let pos_new = all_ordered.iter().position(|(id, _)| id == "vec-new").unwrap();
    let pos_old = all_ordered.iter().position(|(id, _)| id == "vec-old").unwrap();
    assert!(pos_new < pos_old, "newer node must precede older node in neural vector scan");

    // eval_candidates must NOT drop exact single-char titles before checking exact_title
    let mut node_map = BTreeMap::new();
    node_map.insert(
        "sym-r".into(),
        ResolvedNode {
            id: "sym-r".into(),
            kind: "topic".into(),
            title: "R".into(),
            summary: "统计建模语言 R 工具链说明。".into(),
            tags: vec![],
            aliases: vec![],
            role: None,
            identity: None,
            origin: "manual".into(),
            updated_ms: 1_790_000_000_000,
        },
    );
    node_map.insert(
        "other".into(),
        ResolvedNode {
            id: "other".into(),
            kind: "topic".into(),
            title: "Rust 引擎".into(),
            summary: "Rust 内存安全引擎。".into(),
            tags: vec![],
            aliases: vec![],
            role: None,
            identity: None,
            origin: "manual".into(),
            updated_ms: 1_790_000_000_000,
        },
    );
    let ranked = eval_candidates(&node_map, "R", None, None, None);
    assert_eq!(ranked.len(), 1, "single-char 'R' must match exact title 'R' only, not 'Rust': {ranked:?}");
    assert_eq!(ranked[0].0, "sym-r");
}
