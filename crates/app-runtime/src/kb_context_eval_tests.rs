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

#[test]
fn r70_eval_hard_20dim_flagship_adversarial_suite() {
    use crate::audio_project_filing::{AudioFilingOutcome, evaluate_and_file_audio};
    use crate::chat::build_multiturn_kb_query;
    use crate::desktop_root::DesktopRoot;
    use crate::kb_context::dedup_resolver::resolve_entity_clusters;
    use crate::kb_store::StoredTimelineEntry;
    use chrono::TimeZone;
    use memoweave_desktop::{
        ChatHistoryTurn, DesktopAction, DesktopCore, DesktopView, IpcRequest, KbCreateNodeInput,
        KbGraphEdge, KbGraphNode,
    };
    use memoweave_domain::{EntityId, RunId};

    let ask = |root: &DesktopRoot, action: DesktopAction| -> DesktopView {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
        .unwrap()
    };

    let (_dir, kb) = open_eval_kb();
    let now = now_ms();
    let recent_2d = now - 2 * 86_400_000;
    let recent_4d = now - 4 * 86_400_000;
    let old_160d = now - 160 * 86_400_000;
    let march_2026_ms = chrono_tz::Asia::Shanghai
        .with_ymd_and_hms(2026, 3, 15, 12, 0, 0)
        .unwrap()
        .to_utc()
        .timestamp_millis();
    let dec_meeting_ms = now - 2 * 3_600_000; // 2 hours ago
    let dec_screen_ms = dec_meeting_ms + 7 * 60_000; // 7 minutes after voice meeting!
    let dec_bookmark_ms = dec_meeting_ms + 3 * 60_000;

    let mut nodes: Vec<StoredKbNode> = Vec::new();
    let mut edges: Vec<StoredKbEdge> = Vec::new();

    // --- Dim 1: Long-doc needle in haystack (3,200+ chars) ---
    nodes.push(mk_node(
        "d1-long",
        "note",
        "星桥数据库迁移白皮书",
        &noisy_long_doc(
            "星桥数据库迁移白皮书",
            "星桥迁移采用双写灰度切流，停机窗口严格控制在12分钟以内，回滚演练由何志远签字验收。",
            11,
        ),
        recent_4d,
    ));

    // --- Dim 2 & 19: Historical vs Recent + Evolution Comparison ---
    let mut hist_mar = mk_node(
        "d2-hist-mar",
        "decision",
        "星桥架构初版决议",
        "2026年3月星桥架构初版采用单机冷备方案，预算暂定120万元，负责人陈明。",
        march_2026_ms,
    );
    hist_mar.tags = vec!["2026-03".into(), "2026年3月".into(), "历史阶段资料".into()];
    nodes.push(hist_mar);
    nodes.push(mk_node(
        "d2-recent-dec",
        "decision",
        "星桥架构终审决议",
        "星桥架构之前定单机冷备方案，最新会议改为异地双活方案，预算调整为195万元，负责人变更为林知微。",
        recent_2d,
    ));

    // --- Dim 3: Unarchived active temporal supersession ---
    nodes.push(mk_node(
        "d3-old",
        "decision",
        "青禾供应链预算初版决议",
        "青禾供应链初期预算暂定120万元，负责团队为陈明组。",
        old_160d,
    ));
    nodes.push(mk_node(
        "d3-new",
        "decision",
        "青禾供应链预算终审决议",
        "青禾供应链最终预算调整为215万元，负责人变更为林知微。",
        recent_2d,
    ));

    // --- Dim 7: Dense hub 2-hop Spreading Activation (18 noisy neighbors inserted BEFORE target!) ---
    nodes.push(mk_node("d7-owner", "person", "沈清辞", "担任昆仑支付网关研发负责人。", recent_4d));
    nodes.push(mk_node("d7-proj", "project", "昆仑支付网关", "高并发核心支付路由系统。", recent_4d));
    edges.push(mk_edge("d7-e-op", "d7-owner", "d7-proj", "owner", "负责"));
    for i in 0..18 {
        let nid = format!("d7-noise-{i:02}");
        nodes.push(mk_node(
            &nid,
            "note",
            &format!("例行行政排班与周会签到记录-{i:02}"),
            "常规周会签到与茶水间物资盘点说明。",
            recent_4d - (i as i64) * 1000,
        ));
        edges.push(mk_edge(
            &format!("d7-en-{i:02}"),
            "d7-proj",
            &nid,
            "mentioned_in",
            "提及",
        ));
    }
    nodes.push(mk_node(
        "d7-target-infra",
        "topic",
        "南岳多活专线",
        "昆仑支付网关底层异地多活专线与灾备容灾链路。",
        recent_2d,
    ));
    edges.push(mk_edge(
        "d7-e-pd",
        "d7-proj",
        "d7-target-infra",
        "depends_on",
        "依赖",
    ));

    // --- Dim 8: Multi-Seed Entity Bridge Amplification ---
    nodes.push(mk_node("d8-person", "person", "顾寒川", "资深推理架构师。", recent_4d));
    nodes.push(mk_node("d8-infra", "topic", "太白推理算力池", "多机房GPU推理算力底座。", recent_4d));
    nodes.push(mk_node(
        "d8-bridge-proj",
        "project",
        "凌霄推理平台",
        "统一模型路由与弹性调度核心平台。",
        recent_2d,
    ));
    for i in 0..6 {
        let dec_a = format!("d8-decoy-a-{i}");
        let dec_b = format!("d8-decoy-b-{i}");
        nodes.push(mk_node(&dec_a, "note", &format!("普通备忘A-{i}"), "例行记录。", recent_4d));
        nodes.push(mk_node(&dec_b, "note", &format!("普通备忘B-{i}"), "例行记录。", recent_4d));
        edges.push(mk_edge(&format!("d8-ea-{i}"), "d8-person", &dec_a, "related_work", "关联"));
        edges.push(mk_edge(&format!("d8-eb-{i}"), "d8-infra", &dec_b, "related_work", "关联"));
    }
    edges.push(mk_edge("d8-e1", "d8-person", "d8-bridge-proj", "owner", "负责"));
    edges.push(mk_edge("d8-e2", "d8-bridge-proj", "d8-infra", "depends_on", "依赖"));

    // --- Dim 9: Cross-Modal Evidence Fusion Anchor Project ---
    nodes.push(mk_node(
        "d9-polaris",
        "project",
        "极星边缘网关",
        "边缘代理架构规格：目标转发延迟低于20ms。",
        recent_4d,
    ));

    // --- Dim 10: Plan Reversal & Retraction ---
    nodes.push(mk_node(
        "d10-old",
        "decision",
        "风行数据总线存储选型初版",
        "风行数据总线采用MySQL主从方案，原计划先上线新加坡节点。",
        old_160d,
    ));
    nodes.push(mk_node(
        "d10-new",
        "decision",
        "风行数据总线存储选型最新决议",
        "最新评审会决定：风行数据总线之前定MySQL主从方案，最新会议改为PostgreSQL分区方案，并取消原定新加坡首发计划。",
        recent_2d,
    ));

    // --- Dim 11: Same-day Unresolved Contradiction ---
    nodes.push(mk_node(
        "d11-a",
        "decision",
        "星云网关报价方案甲",
        "星云网关报价150万元，含标准运维支持。",
        recent_2d,
    ));
    nodes.push(mk_node(
        "d11-b",
        "decision",
        "星云网关报价方案乙",
        "星云网关报价210万元，含全天候驻场支持。",
        recent_2d,
    ));

    // --- Dim 13: Chinese/English Code-Switching & Cross-Lingual Acronyms ---
    nodes.push(mk_node(
        "d13-order",
        "project",
        "OrderService API Gateway",
        "核心订单微服务接口网关，支持 OpenAPI v3 契约校验。",
        recent_4d,
    ));
    nodes.push(mk_node(
        "d13-pay",
        "project",
        "payment-gateway 微服务",
        "高可用支付网关服务，负责清结算路由。",
        recent_4d,
    ));
    nodes.push(mk_node(
        "d13-k8s",
        "topic",
        "容器编排集群基础设施",
        "生产环境多地域容器编排调度与自动扩缩容平台。",
        recent_4d,
    ));

    // --- Dim 14: Noisy ASR Homophone Targets ---
    let mut d14_proj = mk_node(
        "d14-starbridge",
        "project",
        "星桥迁移工程",
        "核心业务异地容灾切换与回滚演练专项。",
        recent_2d,
    );
    d14_proj.aliases = vec!["北极星代号".into(), "StarBridge".into()];
    nodes.push(d14_proj);
    nodes.push(mk_node(
        "d14-lin",
        "person",
        "林知微 (Alice Lin)",
        "负责灯塔计划与星桥迁移工程核心架构治理。",
        recent_2d,
    ));

    // --- Dim 15: Short 2-char ASCII Title Trap Nodes ("Go", "AI") + "Costa" ---
    nodes.push(mk_node("d15-go", "topic", "Go", "Go语言高并发服务端开发规范。", recent_4d));
    nodes.push(mk_node("d15-ai", "topic", "AI", "企业AI助手落地规范。", recent_4d));
    nodes.push(mk_node("d15-costa", "project", "Costa咖啡成本核算", "季度供应商采购成本核对。", recent_4d));

    // --- Dim 5: Symbol + Topic-Switch Target ---
    nodes.push(mk_node(
        "d5-qiming",
        "project",
        "启明零信任网关",
        "采用双向mTLS证书轮换，对接供应商为磐石安全科技。",
        recent_4d,
    ));

    // --- Dim 21: Multi-Facet Comparative Balance (verbose dominant entity vs concise entity) ---
    nodes.push(mk_node(
        "d21-xinghe-main",
        "project",
        "星河支付架构总览",
        &noisy_long_doc(
            "星河支付架构总览",
            "星河支付采用分布式账本双活架构，年度架构与预算核定为420万元，峰值吞吐8万TPS。",
            8,
        ),
        recent_2d,
    ));
    nodes.push(mk_node(
        "d21-xinghe-gw",
        "topic",
        "星河支付网关路由规范",
        "星河支付网关架构支持多活熔断与预算告警策略，隶属星河支付核心体系。",
        recent_2d,
    ));
    nodes.push(mk_node(
        "d21-xinghe-budget",
        "decision",
        "星河支付年度预算明细",
        "星河支付架构与预算拆解涵盖算力扩容、审计合规与清结算演练。",
        recent_2d,
    ));
    nodes.push(mk_node(
        "d21-qingluan",
        "project",
        "青鸾风控",
        "青鸾风控采用流式图引擎架构，年度预算120万元，端到端延迟8ms。",
        recent_2d,
    ));

    // --- Dim 23: 3-Stage Decision Evolution Chain (v1 Kafka -> v2 Pulsar -> v3 NATS JetStream) ---
    nodes.push(mk_node(
        "d23-mq-v1",
        "decision",
        "天穹消息总线架构方案",
        "初期决议采用 Kafka 集群作为天穹消息总线底层队列。",
        march_2026_ms,
    ));
    nodes.push(mk_node(
        "d23-mq-v2",
        "decision",
        "天穹消息总线架构方案二期",
        "二期评审调整为改用 Pulsar 存算分离方案替代 Kafka。",
        recent_4d,
    ));
    nodes.push(mk_node(
        "d23-mq-v3",
        "decision",
        "天穹消息总线架构方案终版",
        "最新会议拍板确定改用 NATS JetStream，全面替代 Pulsar 方案。",
        recent_2d,
    ));

    // --- Dim 26: 15,000-Char Multi-Needle Architecture Spec & Deep-Offset Decision Evolution ---
    let mut d26_v1_body = String::with_capacity(18_000);
    d26_v1_body.push_str("【盘古实时数仓技术白皮书初版】文档编号 PG-ARCH-001，汇总常规运维排班与巡检说明。\n");
    for i in 0..115 {
        d26_v1_body.push_str(&format!(
            "【常规巡检附录-{i:03}】机房温度湿度例行巡查正常，会议室预约与行政物资登记按周归档处理，无特殊事项。\n"
        ));
    }
    d26_v1_body.push_str("关键SLA指标：盘古实时数仓峰值吞吐9.6万QPS，熔断阈值严格控制在45ms以内。\n");
    for i in 115..285 {
        d26_v1_body.push_str(&format!(
            "【常规日志流水-{i:03}】例行磁盘配额检查与常规备份窗口确认，按标准行政审批模板留档处理。\n"
        ));
    }
    d26_v1_body.push_str("最终预算核定为310万元，盘古实时数仓数据层采用ClickHouse分片集群方案。\n");
    for i in 285..355 {
        d26_v1_body.push_str(&format!(
            "【尾部备忘-{i:03}】每周二下午同步例行巡检清单，投影设备与工牌权限由行政统一维护留档。\n"
        ));
    }
    assert!(d26_v1_body.chars().count() >= 15_000);

    let mut d26_v2_body = String::with_capacity(18_000);
    d26_v2_body.push_str("【盘古实时数仓技术白皮书修订版】文档编号 PG-ARCH-002，汇总最新架构评审说明。\n");
    for i in 0..115 {
        d26_v2_body.push_str(&format!(
            "【常规巡检附录-{i:03}】例行办公区资产盘点与常规文档编号核对，无变更审批事项按周归档。\n"
        ));
    }
    d26_v2_body.push_str("关键SLA指标：盘古实时数仓峰值吞吐提升至12.8万QPS，熔断阈值收紧至30ms。\n");
    for i in 115..285 {
        d26_v2_body.push_str(&format!(
            "【常规日志流水-{i:03}】日常权限巡检与常规归档检查，按内部运营手册标准流程留档执行。\n"
        ));
    }
    d26_v2_body.push_str("最终决议：盘古实时数仓预算调整为360万元，架构改为StarRocks存算分离方案。\n");
    for i in 285..355 {
        d26_v2_body.push_str(&format!(
            "【尾部备忘-{i:03}】例行文档分发与归档签收编号 PG-END-2026，常规行政资料留存归档。\n"
        ));
    }
    assert!(d26_v2_body.chars().count() >= 15_000);
    nodes.push(mk_node(
        "d26-spec-v1",
        "decision",
        "盘古实时数仓架构白皮书初版",
        &d26_v1_body,
        old_160d,
    ));
    nodes.push(mk_node(
        "d26-spec-v2",
        "decision",
        "盘古实时数仓架构白皮书终版",
        &d26_v2_body,
        recent_2d,
    ));

    // --- Dim 27: Person -> Open-Commitment Multi-Hop (`"张伟答应了哪些还没完成的事"`) ---
    nodes.push(mk_node("d27-zhangwei", "person", "张伟", "安全架构工程师，负责苍穹安全加固专项。", recent_4d));
    nodes.push(mk_node("d27-liming", "person", "李明", "前端研发工程师，参与苍穹安全加固。", recent_4d));
    nodes.push(mk_node("d27-proj", "project", "苍穹安全加固", "核心生产安全基线与密钥治理专项。", recent_4d));
    nodes.push(mk_node(
        "d27-task-open",
        "task",
        "补齐密钥轮换方案",
        "张伟负责下周五前补齐苍穹安全加固密钥轮换方案并评审。",
        recent_2d,
    ));
    edges.push(mk_edge("d27-e1", "d27-zhangwei", "d27-proj", "owner", "负责"));
    edges.push(mk_edge("d27-e2", "d27-zhangwei", "d27-task-open", "assigned_to", "指派"));
    edges.push(mk_edge("d27-e3", "d27-liming", "d27-proj", "participant", "参与"));

    // --- Dim 28: 3-Modality Voice + Screen OCR Slide + Document Contradiction ---
    nodes.push(mk_node(
        "d28-xuanniao",
        "project",
        "玄鸟结算平台",
        "玄鸟结算平台初版规格：核心数据库采用PostgreSQL，目标预算180万元。",
        recent_4d,
    ));

    // --- Dim 30: Weekly Executive Synthesis & Broad Office Recall (this week vs 3-week-old) ---
    let recent_1d = now - 1 * 86_400_000;
    let older_22d = now - 22 * 86_400_000;
    nodes.push(mk_node(
        "d30-proj-week",
        "project",
        "神舟风控大脑",
        "本周核心推进的实时反欺诈推理中枢项目，已完成灰度接入。",
        recent_1d,
    ));
    nodes.push(mk_node(
        "d30-dec-week",
        "decision",
        "神舟风控大脑模型切换决议",
        "本周拍板关键决策：神舟风控大脑特征推理引擎改用ONNX量化模型。",
        recent_1d + 3_600_000,
    ));
    nodes.push(mk_node(
        "d30-proj-3w",
        "project",
        "旧季度报表迁移",
        "三周前推进的例行报表迁移归档任务。",
        older_22d,
    ));

    // --- Dim 31: Recurring Multi-Day Blockers & Resolved-Blocker Suppression ---
    nodes.push(mk_node(
        "d31-proj",
        "project",
        "星澜跨境清结算",
        "东南亚跨境清结算通道灰度上线专项。",
        recent_2d,
    ));

    // --- Dim 32: Multi-Speaker Decision Attribution & Proposal-vs-Resolution Precedence ---
    nodes.push(mk_node(
        "d32-proj",
        "project",
        "灵犀账务引擎",
        "灵犀账务引擎核心分布式账务底座。",
        recent_4d,
    ));
    nodes.push(mk_node(
        "d32-dec-old",
        "decision",
        "灵犀账务引擎初版选型",
        "[张伟] 灵犀账务引擎初版采用MySQL分库分表，预算180万元。",
        now - 10 * 86_400_000,
    ));

    kb.bulk_upsert_nodes_and_edges(&nodes, &edges).unwrap();

    // Seed Dim 31 Multi-Day Recurring Blocker Timeline (Day 1, Day 3, Day 5 + resolved Redis blocker)
    let d31_day1_ms = now - 5 * 86_400_000;
    let d31_day3_ms = now - 3 * 86_400_000;
    let d31_day5_ms = now - 1 * 86_400_000;
    let (_, _, _, d31_d1, _) = crate::folder_organizer::shanghai_ymd_hm(d31_day1_ms).unwrap();
    let (_, _, _, d31_d3, _) = crate::folder_organizer::shanghai_ymd_hm(d31_day3_ms).unwrap();
    let (_, _, _, d31_d5, _) = crate::folder_organizer::shanghai_ymd_hm(d31_day5_ms).unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "星澜跨境晨会 Day1".into(),
        body: "张伟反馈：跨境合规资质审批仍被法务卡住，阻塞星澜跨境清结算灰度上线。\nRedis连接池超时告警阻塞联调测试。".into(),
        occurred_date: d31_d1,
        occurred_time: "09:30".into(),
        occurred_ms: d31_day1_ms,
        tags: vec!["语音".into()],
        project_id: Some("d31-proj".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("晨会录音".into()),
        dedupe_key: Some("eval-d31-day1".into()),
        created_ms: d31_day1_ms,
        updated_ms: d31_day1_ms,
        deleted: false,
    })
    .unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "screen".into(),
        source_type: "screen".into(),
        title: "星澜风险看板 Day3".into(),
        body: "风险同步：跨境合规资质审批阻塞尚未解除，继续影响星澜跨境清结算发布。\nRedis连接池超时告警已解决，联调测试恢复正常。".into(),
        occurred_date: d31_d3,
        occurred_time: "14:00".into(),
        occurred_ms: d31_day3_ms,
        tags: vec!["屏幕OCR".into()],
        project_id: Some("d31-proj".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("屏幕感知 · 风险看板".into()),
        dedupe_key: Some("eval-d31-day3".into()),
        created_ms: d31_day3_ms,
        updated_ms: d31_day3_ms,
        deleted: false,
    })
    .unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "manual_note".into(),
        source_type: "manual".into(),
        title: "星澜周会跟进 Day5".into(),
        body: "周会进展：跨境合规资质审批仍在卡点等待法务批复，星澜跨境清结算上线持续阻塞。".into(),
        occurred_date: d31_d5.clone(),
        occurred_time: "16:30".into(),
        occurred_ms: d31_day5_ms,
        tags: vec![],
        project_id: Some("d31-proj".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("手动记录".into()),
        dedupe_key: Some("eval-d31-day5".into()),
        created_ms: d31_day5_ms,
        updated_ms: d31_day5_ms,
        deleted: false,
    })
    .unwrap();

    // Seed Dim 32 Multi-Speaker Meeting Transcript (Tentative Line-1 proposal vs Binding Line-3 decision!)
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "灵犀账务引擎架构评审会录音".into(),
        body: "[张伟] 我建议先采用MySQL分库分表，预算控制在190万元以内。\n\
               [李明] 但跨境账务需要强一致事务，MySQL分库分表难以支撑。\n\
               [王总] 最终拍板：灵犀账务引擎核心存储改为TiDB分布式集群，预算核定为260万元。".into(),
        occurred_date: d31_d5,
        occurred_time: "15:00".into(),
        occurred_ms: d31_day5_ms + 1_800_000,
        tags: vec!["语音".into(), "会议".into()],
        project_id: Some("d32-proj".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("会议录音".into()),
        dedupe_key: Some("eval-d32-voice".into()),
        created_ms: d31_day5_ms + 1_800_000,
        updated_ms: d31_day5_ms + 1_800_000,
        deleted: false,
    })
    .unwrap();

    // Seed Dim 27 Timeline Entries (ASR speaker prefix + mixed open/closed clause + cross-record
    // closure + different-owner decoy closure)
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "苍穹安全加固周会录音".into(),
        body: "[张伟] 我答应下周三前把渗透测试报告发给法务，另外安全扫描脚本我已经发完了。\n\
               周会上张伟答应下周五前补齐密钥轮换方案。\n\
               李明负责本周五前提交前端埋点清单。".into(),
        occurred_date: "2026-12-10".into(),
        occurred_time: "10:00".into(),
        occurred_ms: recent_4d - 86_400_000,
        tags: vec!["语音".into(), "会议".into()],
        project_id: Some("d27-proj".into()),
        person_ids: vec!["d27-zhangwei".into(), "d27-liming".into()],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("会议录音".into()),
        dedupe_key: Some("eval-d27-voice".into()),
        created_ms: recent_4d - 86_400_000,
        updated_ms: recent_4d - 86_400_000,
        deleted: false,
    })
    .unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "manual_note".into(),
        source_type: "manual".into(),
        title: "苍穹安全回执更新".into(),
        body: "张伟已经完成并提交渗透测试报告给法务。\n李明已完成密钥轮换方案初稿整理。".into(),
        occurred_date: "2026-12-12".into(),
        occurred_time: "18:00".into(),
        occurred_ms: recent_2d,
        tags: vec![],
        project_id: Some("d27-proj".into()),
        person_ids: vec!["d27-zhangwei".into()],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("手动记录".into()),
        dedupe_key: Some("eval-d27-closure".into()),
        created_ms: recent_2d,
        updated_ms: recent_2d,
        deleted: false,
    })
    .unwrap();

    // Seed Dim 28 Cross-Modal Voice + Screen OCR Slide Contradiction (5 min apart in same meeting)
    let d28_screen_ms = recent_2d + 5 * 60_000;
    let d28_voice_ms = d28_screen_ms + 5 * 60_000;
    let (_, _, _, d28_date, d28_scr_time) =
        crate::folder_organizer::shanghai_ymd_hm(d28_screen_ms).unwrap();
    let (_, _, _, _, d28_voc_time) =
        crate::folder_organizer::shanghai_ymd_hm(d28_voice_ms).unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "screen".into(),
        source_type: "screen".into(),
        title: "飞书会议 - 架构评审PPT".into(),
        body: "PPT第5页 玄鸟结算评审：目标预算240万元，核心存储：TiDB".into(),
        occurred_date: d28_date.clone(),
        occurred_time: d28_scr_time,
        occurred_ms: d28_screen_ms,
        tags: vec!["屏幕OCR".into()],
        project_id: None,
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("屏幕感知 · 飞书会议".into()),
        dedupe_key: Some("eval-d28-screen".into()),
        created_ms: d28_screen_ms,
        updated_ms: d28_screen_ms,
        deleted: false,
    })
    .unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "玄鸟结算评审会录音".into(),
        body: "最新进展同步一下。\n主持人说预算还是先按200万元报批，但存储大家一致同意切换到TiDB。".into(),
        occurred_date: d28_date,
        occurred_time: d28_voc_time,
        occurred_ms: d28_voice_ms,
        tags: vec!["语音".into(), "会议".into()],
        project_id: Some("d28-xuanniao".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("飞书会议录音".into()),
        dedupe_key: Some("eval-d28-voice".into()),
        created_ms: d28_voice_ms,
        updated_ms: d28_voice_ms,
        deleted: false,
    })
    .unwrap();

    // Seed Dim 9 Cross-Modal Timeline Entries (Document + Voice + Screen OCR + Audio Bookmark)
    let voice_tl_id = EntityId::new();
    let (_, _, _, dec_date, dec_time) =
        crate::folder_organizer::shanghai_ymd_hm(dec_meeting_ms).unwrap();
    let (_, _, _, scr_date, scr_time) =
        crate::folder_organizer::shanghai_ymd_hm(dec_screen_ms).unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "import_doc".into(),
        source_type: "import".into(),
        title: "极星边缘网关架构规格书.md".into(),
        body: "极星边缘网关首版规格文档，要求转发延迟低于20ms。".into(),
        occurred_date: dec_date.clone(),
        occurred_time: "09:30".into(),
        occurred_ms: recent_4d,
        tags: vec!["资料文档".into()],
        project_id: Some("d9-polaris".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("极星边缘网关架构规格书.md".into()),
        dedupe_key: Some("eval-d9-doc".into()),
        created_ms: recent_4d,
        updated_ms: recent_4d,
        deleted: false,
    })
    .unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: voice_tl_id,
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "极星边缘网关技术评审会录音".into(),
        body: "会议决议：极星边缘网关确认采用Rust重写数据面。\n\
               何志远负责下周五前完成极星压测报告。\n\
               如果下个月有空也许考虑升级？\n\
               不需要准备旧版PPT了。\n\
               已完成初版需求评审。".into(),
        occurred_date: dec_date.clone(),
        occurred_time: dec_time.clone(),
        occurred_ms: dec_meeting_ms,
        tags: vec!["语音".into(), "会议".into()],
        project_id: Some("d9-polaris".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("飞书会议录音".into()),
        dedupe_key: Some("eval-d9-voice".into()),
        created_ms: dec_meeting_ms,
        updated_ms: dec_meeting_ms,
        deleted: false,
    })
    .unwrap();
    // Screen OCR episode 7 min later — intentionally does NOT repeat full project name "极星边缘网关"!
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "screen".into(),
        source_type: "screen".into(),
        title: "性能看板与报价页 · Chrome".into(),
        body: "屏幕OCR指标：实测转发延迟 14.2ms / 报价 280万元 / SLA 99.95%".into(),
        occurred_date: scr_date,
        occurred_time: scr_time,
        occurred_ms: dec_screen_ms,
        tags: vec!["屏幕OCR".into()],
        project_id: None,
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("屏幕感知 · Chrome".into()),
        dedupe_key: Some("eval-d9-screen".into()),
        created_ms: dec_screen_ms,
        updated_ms: dec_screen_ms,
        deleted: false,
    })
    .unwrap();
    // Audio bookmark attached to the voice meeting
    kb.commit_kbg("eval_seed_bm", &"eval-d9-bm", |tx| {
        tx.execute(
            "INSERT INTO kbg_audio_bookmarks(id,source_id,timeline_entry_id,offset_ms,label,category,note,created_at)
             VALUES('eval-d9-bm',NULL,?1,180000,'关键拍板：Rust数据面','decision','极星边缘网关拍板确认Rust实现',?2)",
            memoweave_storage::rusqlite::params![voice_tl_id.to_string(), dec_bookmark_ms],
        )?;
        Ok(serde_json::json!({"ok": true}))
    })
    .unwrap();

    // Dim 12: Closed commitment reconciliation (earlier commitment + later completion!)
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "meeting".into(),
        source_type: "audio".into(),
        title: "极星联调同步会(早)".into(),
        body: "陈明承诺周三前发送接口契约文档给测试组。".into(),
        occurred_date: "2026-12-10".into(),
        occurred_time: "10:00".into(),
        occurred_ms: recent_4d - 86_400_000,
        tags: vec!["语音".into()],
        project_id: Some("d9-polaris".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("会议录音".into()),
        dedupe_key: Some("eval-d12-open".into()),
        created_ms: recent_4d - 86_400_000,
        updated_ms: recent_4d - 86_400_000,
        deleted: false,
    })
    .unwrap();
    kb.upsert_timeline_entry(&StoredTimelineEntry {
        id: EntityId::new(),
        entry_type: "manual_note".into(),
        source_type: "manual".into(),
        title: "极星联调回执(晚)".into(),
        body: "陈明已经发送接口契约文档给测试组，已完成联调验收。".into(),
        occurred_date: dec_date,
        occurred_time: "17:00".into(),
        occurred_ms: dec_meeting_ms + 3_600_000,
        tags: vec![],
        project_id: Some("d9-polaris".into()),
        person_ids: vec![],
        todo_status: None,
        source_ref: None,
        extra_source_refs: vec![],
        source_label: Some("手动记录".into()),
        dedupe_key: Some("eval-d12-closed".into()),
        created_ms: dec_meeting_ms + 3_600_000,
        updated_ms: dec_meeting_ms + 3_600_000,
        deleted: false,
    })
    .unwrap();

    let _ = kb.ensure_index_synced(256);
    let emb = EvalNeuralEmbedder;
    for _ in 0..4 {
        if kb.sync_neural_vectors(&emb, 96).unwrap() == 0 {
            break;
        }
    }

    // =========================================================================
    // Measure Quantitative Retrieval Metrics across 18 Hard Answerable Queries
    // + 12 Hard Adversarial Unanswerable Traps!
    // =========================================================================
    let hard_answerable: Vec<(&str, &str, &str)> = vec![
        ("Dim1-LongDoc", "星桥数据库迁移停机窗口是多少分钟，回滚演练谁签字？", "d1-long"),
        ("Dim2-HistMarch", "2026年3月星桥架构初版方案是什么？", "d2-hist-mar"),
        ("Dim2-Recency", "近期星桥架构最新决议是什么？", "d2-recent-dec"),
        ("Dim3-Supersede", "青禾供应链预算金额和负责人", "d3-new"),
        ("Dim7-PPR-DenseHub", "沈清辞负责的昆仑项目依赖什么多活专线基础设施？", "d7-target-infra"),
        ("Dim7-PPR-2HopOwner", "南岳多活专线关联哪位负责人？", "d7-owner"),
        ("Dim8-EntityBridge", "顾寒川和太白推理算力池通过哪个核心项目关联？", "d8-bridge-proj"),
        ("Dim9-CrossModal", "极星边缘网关的会议结论、屏幕指标和方案细节是什么？", "d9-polaris"),
        ("Dim10-PlanReversal", "风行数据总线现在采用什么数据库方案？之前有什么变化？", "d10-new"),
        ("Dim11-Contradiction", "星云网关的报价方案是多少？", "d11-a"),
        ("Dim13-CamelCase", "order service 接口网关契约校验", "d13-order"),
        ("Dim13-KebabCase", "payment 网关清结算路由", "d13-pay"),
        ("Dim13-CrossLingualK8s", "K8s 集群容器编排基础设施", "d13-k8s"),
        ("Dim14-ASR-Proj", "星乔迁移工程的回滚演练", "d14-starbridge"),
        ("Dim14-ASR-Person", "林芝威负责什么核心架构治理？", "d14-lin"),
        ("Dim14-BilingualAlias", "StarBridge 的切流与容灾方案", "d14-starbridge"),
        ("Dim15-MaskSafeCosta", "Costa咖啡成本核算", "d15-costa"),
        ("Dim19-EvolutionComp", "星桥架构之前和现在有哪些变化？", "d2-recent-dec"),
        ("Dim21-CompConcise", "对比星河支付和青鸾风控的架构与预算差异", "d21-qingluan"),
        ("Dim23-3StageEvo", "天穹消息总线架构方案现在采用什么方案？", "d23-mq-v3"),
        ("Dim25-ASRFillerFuzzyProj", "嗯那个就是新桥迁移工程好像之前说过的回滚演练怎么安排的", "d14-starbridge"),
        ("Dim25-ASRFuzzyPersonDistract", "呃那个林资微负责的预算与核心架构治理", "d14-lin"),
        ("Dim26-15kDualNeedle", "盘古实时数仓峰值吞吐熔断阈值和最终预算架构方案是什么？", "d26-spec-v2"),
        ("Dim27-PersonOpenCommit", "张伟答应了哪些还没完成的事", "d27-task-open"),
        ("Dim28-CrossModalContra", "玄鸟结算平台的预算和存储选型是否存在冲突？", "d28-xuanniao"),
        ("Dim30-WeeklyExecProj", "本周我推进了哪些核心项目和关键决策", "d30-proj-week"),
        ("Dim31-MultiDayBlocker", "星澜跨境清结算本周有哪些持续阻塞的风险卡点？", "d31-proj"),
        ("Dim32-MultiSpeakerDec", "灵犀账务引擎的最新存储选型和预算由谁拍板？之前有什么变化？", "d32-proj"),
    ];
    let hard_traps: [&str; 14] = [
        "星桥数据库迁移的GPU采购清单",
        "灯塔计划2027年海外扩张预算",
        "星桥迁移的量子加密芯片价格",
        "青禾供应链2028年并购方案",
        "Google搜索架构优化白皮书",
        "Email客户端故障排查手册",
        "月球南极科研站的太阳能电池板采购清单",
        "深海载人潜艇钛合金耐压壳体焊接参数",
        "火星地貌探测车的核电池热控指标",
        "南极洲冰芯钻探项目组直升机租赁方案",
        "木卫二冰下海洋探测器天线增益规格",
        "可控核聚变托卡马克超导线圈冷却液配比",
        "对比月球南极科研站和深海载人潜艇的预算差异",
        "对比星河支付和青鸾风控的GPU采购清单",
    ];

    let mut hits_at_5 = 0usize;
    let mut mrr_sum = 0.0f64;
    let mut fp_count = 0usize;
    let mut latencies_ms: Vec<f64> = Vec::with_capacity(hard_answerable.len() + hard_traps.len());

    for (tag, q, expected_id) in &hard_answerable {
        let t0 = Instant::now();
        let sub = query_kb_context_with_embedder(&kb, q, 2, 10, 24, Some(&emb));
        latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        let sub = sub.unwrap_or_else(|| panic!("{tag}: empty subgraph for '{q}'"));
        let pos = sub.nodes.iter().position(|n| n.id == *expected_id);
        match pos {
            Some(p) => {
                if p < 5 {
                    hits_at_5 += 1;
                } else {
                    eprintln!("EVAL_HARD_V2_RANK_MISS [{tag}] q={q} expected={expected_id} pos={p}");
                }
                mrr_sum += 1.0 / (p as f64 + 1.0);
            }
            None => {
                let got: Vec<&str> = sub.nodes.iter().map(|n| n.id.as_str()).collect();
                panic!("EVAL_HARD_V2_MISS [{tag}] q={q} expected={expected_id} got={got:?}");
            }
        }
    }

    for trap in &hard_traps {
        let t0 = Instant::now();
        let sub = query_kb_context_with_embedder(&kb, trap, 2, 10, 24, Some(&emb));
        latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        if let Some(s) = sub.filter(|s| !s.nodes.is_empty() || !s.cross_modal_evidence.is_empty()) {
            let got: Vec<&str> = s.nodes.iter().map(|n| n.id.as_str()).collect();
            eprintln!("EVAL_HARD_V2_FP trap={trap} got_nodes={got:?} got_cm={}", s.cross_modal_evidence.len());
            fp_count += 1;
        }
    }

    // --- Deep Structural Assertions on Algorithmic Leaps ---
    // 1. Dim 7 & Dim 22: Spreading Activation + Typed Relational-Target Rank-1 Precision!
    let d7_sub = query_kb_context_with_embedder(
        &kb,
        "沈清辞负责的昆仑项目依赖什么多活专线基础设施？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let d7_pos = d7_sub
        .nodes
        .iter()
        .position(|n| n.id == "d7-target-infra")
        .expect("Dim 7 target infra evicted by noisy hub!");
    assert_eq!(d7_pos, 0, "Dim 22 typed depends_on target infra must rank #1, got {d7_pos}");

    let d7_owner_sub = query_kb_context_with_embedder(
        &kb,
        "南岳多活专线关联哪位负责人？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert_eq!(
        d7_owner_sub.nodes.first().map(|n| n.id.as_str()),
        Some("d7-owner"),
        "Dim 22 typed owner-hop query must rank 沈清辞 #1, got {:?}",
        d7_owner_sub.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
    );
    // Bare entity lookup must NOT mis-promote a neighbor ahead of the queried entity itself!
    let bare_owner_sub = query_kb_context_with_embedder(&kb, "沈清辞", 2, 10, 24, Some(&emb)).unwrap();
    assert_eq!(
        bare_owner_sub.nodes.first().map(|n| n.id.as_str()),
        Some("d7-owner"),
        "Dim 22 bare entity lookup must keep queried entity 沈清辞 at #1"
    );

    // 2. Dim 8 & Dim 22: Multi-seed bridge node marked `graph_bridge = Some(true)` AND ranked #1!
    let d8_sub = query_kb_context_with_embedder(
        &kb,
        "顾寒川和太白推理算力池通过哪个核心项目关联？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let bridge = d8_sub
        .nodes
        .iter()
        .find(|n| n.id == "d8-bridge-proj")
        .expect("Dim 8 bridge project missing");
    assert_eq!(bridge.graph_bridge, Some(true), "Dim 8 bridge project must be marked graph_bridge=true");
    assert_eq!(
        d8_sub.nodes.first().map(|n| n.id.as_str()),
        Some("d8-bridge-proj"),
        "Dim 22 bridge-intent query must rank bridge project #1, got {:?}",
        d8_sub.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
    );

    // 2b. Dim 21: Multi-Facet Comparative Balance (BOTH verbose 星河支付 AND concise 青鸾风控 in Top-3!)
    let d21_sub = query_kb_context_with_embedder(
        &kb,
        "对比星河支付和青鸾风控的架构与预算差异",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let d21_top3: Vec<&str> = d21_sub.nodes.iter().take(3).map(|n| n.id.as_str()).collect();
    assert!(
        d21_top3.iter().any(|id| id.starts_with("d21-xinghe")) && d21_top3.contains(&"d21-qingluan"),
        "Dim 21 comparative query must surface BOTH 星河支付 and concise 青鸾风控 in Top-3, got {d21_top3:?}"
    );

    // 2c. Dim 23: 3-Stage Decision Evolution Chain (Kafka -> Pulsar -> NATS JetStream)
    let d23_sub = query_kb_context_with_embedder(
        &kb,
        "天穹消息总线架构方案之前和现在有哪些变化？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert!(
        d23_sub.decision_evolutions.iter().any(|e| {
            e.status == "superseded"
                && e.latest.value.to_lowercase().contains("nats")
                && e.previous.value.to_lowercase().contains("pulsar")
        }),
        "Dim 23 3-stage evolution must track latest Pulsar -> NATS JetStream transition: {:?}",
        d23_sub.decision_evolutions
    );
    assert_eq!(
        d23_sub.nodes.first().map(|n| n.id.as_str()),
        Some("d23-mq-v3"),
        "Dim 23 latest authoritative v3 decision must rank #1"
    );

    // 2d. Dim 24: Direct `query_kb_context_scoped` CrossModalScope Privacy Isolation
    let deny_all_tl = |_: &StoredTimelineEntry| false;
    let deny_all_bm = |_: Option<&str>, _: Option<&str>, _: &BTreeSet<String>| false;
    let strict_scope = cross_modal::CrossModalScope {
        allow_screen_visuals: false,
        allow_sqlite_screen_fallback: false,
        allow_timeline: Some(&deny_all_tl),
        allow_bookmark: Some(&deny_all_bm),
    };
    let d24_sub = query_kb_context_scoped(
        &kb,
        None,
        Some(&strict_scope),
        "极星边缘网关的会议结论、屏幕指标和待办承诺是什么？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert!(
        d24_sub.cross_modal_evidence.is_empty(),
        "Dim 24 strict CrossModalScope must block all denied timeline/screen/bookmark evidence: {:?}",
        d24_sub.cross_modal_evidence
    );

    // 3. Dim 9 & Dim 12: Cross-Modal Fusion (doc + voice + screen OCR + bookmark) + Temporal Link + Commitment Reconciliation
    let d9_sub = query_kb_context_with_embedder(
        &kb,
        "极星边缘网关的会议结论、屏幕指标和待办承诺是什么？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let cm_mods: BTreeSet<&str> = d9_sub
        .cross_modal_evidence
        .iter()
        .map(|c| c.modality.as_str())
        .collect();
    assert!(
        cm_mods.contains("voice") && cm_mods.contains("screen") && cm_mods.contains("document"),
        "Dim 9 must fuse voice + screen + document modalities, got: {cm_mods:?} items={:?}",
        d9_sub.cross_modal_evidence
    );
    assert!(
        d9_sub.cross_modal_evidence.iter().any(|c| c.modality == "screen" && c.excerpt.contains("14.2ms")),
        "Dim 9 screen OCR episode correlated via 7-min temporal window must contain 14.2ms"
    );
    assert!(
        !d9_sub.cross_modal_links.is_empty(),
        "Dim 9 must emit CrossModalLink correlating voice <-> screen within 7 min"
    );
    assert!(
        d9_sub.open_commitments.iter().any(|c| {
            c.text.contains("极星压测报告")
                && c.owner.as_deref() == Some("何志远")
                && c.due_hint.as_deref() == Some("下周五前")
        }),
        "Dim 12 open commitment missing expected owner/due_hint: {:?}",
        d9_sub.open_commitments
    );
    // Zero hallucination: hypothetical / negated / already-done / reconciled-closed items MUST NOT appear!
    for bad in ["也许考虑升级", "旧版PPT", "初版需求评审", "接口契约文档"] {
        assert!(
            !d9_sub.open_commitments.iter().any(|c| c.text.contains(bad)),
            "Dim 12 leaked non-open/closed commitment '{bad}': {:?}",
            d9_sub.open_commitments
        );
    }

    // 4. Dim 10: Decision Evolution ("MySQL主从" -> "PostgreSQL分区") + Rank #1 latest
    let d10_sub = query_kb_context_with_embedder(
        &kb,
        "风行数据总线现在采用什么数据库方案？之前有什么变化？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert_eq!(d10_sub.nodes[0].id, "d10-new", "Dim 10 latest decision must rank #1");
    assert!(
        d10_sub.decision_evolutions.iter().any(|ev| {
            ev.dimension == "方案选型"
                && (ev.status == "superseded" || ev.status == "retracted")
                && ev.latest.value.contains("PostgreSQL")
        }),
        "Dim 10 missing structured DecisionEvolution: {:?}",
        d10_sub.decision_evolutions
    );

    // 5. Dim 11: Same-day contradiction flagged as `status = "contradiction"`
    let d11_sub = query_kb_context_with_embedder(
        &kb,
        "星云网关的报价方案是多少？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert!(
        d11_sub
            .decision_evolutions
            .iter()
            .any(|ev| ev.dimension == "预算金额" && ev.status == "contradiction"),
        "Dim 11 same-day conflicting budgets must emit status='contradiction': {:?}",
        d11_sub.decision_evolutions
    );

    // 6. Dim 5: Multi-turn assistant-answer coreference + topic-switch isolation
    let h_coref = vec![ChatHistoryTurn {
        question: "星桥项目谁负责？".into(),
        answer: "星桥迁移方案由何志远负责回滚演练。".into(),
    }];
    let q_coref = build_multiturn_kb_query("他还有什么工作？", &h_coref);
    assert!(
        q_coref.contains("何志远"),
        "Dim 5 assistant-turn coreference must resolve 何志远: {q_coref}"
    );
    let h_switch = vec![ChatHistoryTurn {
        question: "2026年3月旧版结算调研归档做了什么？".into(),
        answer: "完成了旧版单机清结算架构调研。".into(),
    }];
    let q_switch = build_multiturn_kb_query("启明零信任网关的供应商是谁？", &h_switch);
    assert_eq!(
        q_switch, "启明零信任网关的供应商是谁？",
        "Dim 5 self-contained topic switch must NOT be polluted by previous turn's March 2026 date"
    );

    // --- Dim 25: Noisy ASR Fillers + Mandarin Fuzzy-Pinyin Rescue under Distractor Collision ---
    let d25_proj = query_kb_context_with_embedder(
        &kb,
        "嗯那个就是新桥迁移工程好像之前说过的回滚演练怎么安排的",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert_eq!(
        d25_proj.nodes.first().map(|n| n.id.as_str()),
        Some("d14-starbridge"),
        "Dim 25 noisy filler + fuzzy-pinyin (新桥/星桥) must rank #1, got {:?}",
        d25_proj.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
    );
    let d25_person = query_kb_context_with_embedder(
        &kb,
        "呃那个林资微负责的预算与核心架构治理",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert_eq!(
        d25_person.nodes.first().map(|n| n.id.as_str()),
        Some("d14-lin"),
        "Dim 25 fuzzy-pinyin person (林资微/林知微) must rank #1 even with budget distractors, got {:?}",
        d25_person.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
    );

    // --- Dim 26: 15,000-Char Multi-Needle Summary + Deep-Offset Decision Evolution (> char 8000) ---
    let d26_sub = query_kb_context_with_embedder(
        &kb,
        "盘古实时数仓峰值吞吐熔断阈值和最终预算架构方案之前和现在有哪些变化？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let d26_v2 = d26_sub
        .nodes
        .iter()
        .find(|n| n.id == "d26-spec-v2")
        .expect("Dim 26 15k-char v2 spec missing");
    assert!(
        d26_v2.summary.contains("12.8万QPS") && d26_v2.summary.contains("StarRocks"),
        "Dim 26 dual-needle query_centered_summary must preserve BOTH distant needles (~4.5k and ~10.5k), got: {}",
        d26_v2.summary
    );
    assert!(
        d26_sub.decision_evolutions.iter().any(|e| {
            e.dimension == "预算金额"
                && e.previous.value.contains("310")
                && e.latest.value.contains("360")
        }),
        "Dim 26 must detect deep-offset budget evolution (310万 -> 360万) past char 8,000: {:?}",
        d26_sub.decision_evolutions
    );
    assert!(
        d26_sub.decision_evolutions.iter().any(|e| {
            e.dimension == "方案选型"
                && e.previous.value.contains("ClickHouse")
                && e.latest.value.contains("StarRocks")
        }),
        "Dim 26 must detect deep-offset choice evolution (ClickHouse -> StarRocks) past char 8,000: {:?}",
        d26_sub.decision_evolutions
    );

    // --- Dim 27: Person -> Open-Commitment Multi-Hop (`"张伟答应了哪些还没完成的事"`) ---
    let d27_sub = query_kb_context_with_embedder(
        &kb,
        "张伟答应了哪些还没完成的事",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let d27_top2: Vec<&str> = d27_sub.nodes.iter().take(2).map(|n| n.id.as_str()).collect();
    assert!(
        d27_top2.contains(&"d27-task-open") && d27_top2.contains(&"d27-zhangwei"),
        "Dim 27 person->open-commitment query must surface open task & 张伟 in Top-2, got {d27_top2:?}"
    );
    assert!(
        d27_sub.open_commitments.iter().any(|c| {
            c.text.contains("密钥轮换方案")
                && c.owner.as_deref() == Some("张伟")
                && c.due_hint.as_deref() == Some("下周五前")
        }),
        "Dim 27 must surface 张伟's open 密钥轮换方案 commitment (immune to 李明's decoy closure!): {:?}",
        d27_sub.open_commitments
    );
    for forbidden in ["渗透测试报告", "安全扫描脚本", "前端埋点清单"] {
        assert!(
            !d27_sub.open_commitments.iter().any(|c| c.text.contains(forbidden)),
            "Dim 27 leaked closed/other-person item '{forbidden}': {:?}",
            d27_sub.open_commitments
        );
    }

    // --- Dim 28: 3-Modality Voice + Screen OCR Slide + Document Contradiction ---
    let d28_sub = query_kb_context_with_embedder(
        &kb,
        "玄鸟结算平台的预算和存储选型是否存在冲突？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let d28_mods: BTreeSet<&str> = d28_sub
        .cross_modal_evidence
        .iter()
        .map(|c| c.modality.as_str())
        .collect();
    assert!(
        d28_mods.contains("voice") && d28_mods.contains("screen"),
        "Dim 28 must fuse voice + screen OCR slide, got {d28_mods:?}"
    );
    assert!(
        !d28_sub.cross_modal_links.is_empty(),
        "Dim 28 must emit CrossModalLink correlating voice <-> screen 5 min apart"
    );
    assert!(
        d28_sub.decision_evolutions.iter().any(|e| {
            e.dimension == "预算金额"
                && e.status == "contradiction"
                && e.previous.modality != e.latest.modality
                && ((e.previous.value.contains("240") && e.latest.value.contains("200"))
                    || (e.previous.value.contains("200") && e.latest.value.contains("240")))
        }),
        "Dim 28 must detect live Voice-vs-Screen budget contradiction (240万 vs 200万) even with '最新进展' on line 1: {:?}",
        d28_sub.decision_evolutions
    );
    assert!(
        d28_sub.decision_evolutions.iter().any(|e| {
            e.dimension == "方案选型"
                && e.status == "superseded"
                && e.previous.value.contains("PostgreSQL")
                && e.latest.value.contains("TiDB")
        }),
        "Dim 28 must detect Doc(PostgreSQL) -> Screen/Voice(TiDB) cross-modal choice evolution: {:?}",
        d28_sub.decision_evolutions
    );

    // --- Dim 30: Weekly Executive Synthesis & Broad Office Recall ---
    assert!(
        is_broad_recency_work_query("本周我推进了哪些核心项目和关键决策"),
        "Dim 30 weekly executive query must be recognized as broad recency work query"
    );
    assert!(
        query_has_weekly_scope("本周我推进了哪些核心项目和关键决策"),
        "Dim 30 query must carry weekly scope"
    );
    let d30_sub = query_kb_context_with_embedder(
        &kb,
        "本周我推进了哪些核心项目和关键决策",
        1,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let d30_ids: Vec<&str> = d30_sub.nodes.iter().map(|n| n.id.as_str()).collect();
    let pos_week_proj = d30_ids
        .iter()
        .position(|&id| id == "d30-proj-week")
        .expect("Dim 30 must include this week's project 神舟风控大脑");
    let pos_week_dec = d30_ids
        .iter()
        .position(|&id| id == "d30-dec-week")
        .expect("Dim 30 must include this week's key decision 神舟风控大脑模型切换决议");
    assert!(
        pos_week_proj < 4 && pos_week_dec < 4,
        "Dim 30 weekly executive query must surface BOTH this week's project & key decision in Top-4, got {d30_ids:?}"
    );
    assert!(
        !d30_ids.contains(&"d2-hist-mar") && !d30_ids.contains(&"d30-proj-3w"),
        "Dim 30 weekly executive query must prioritize this week ahead of 22d-old / historical nodes, got {d30_ids:?}"
    );

    // --- Dim 31: Recurring Multi-Day Blockers & Resolved-Blocker Suppression ---
    let d31_sub = query_kb_context_with_embedder(
        &kb,
        "星澜跨境清结算本周有哪些持续阻塞的风险卡点？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    let d31_blockers: Vec<&OpenCommitment> = d31_sub
        .open_commitments
        .iter()
        .filter(|c| c.text.contains("跨境合规资质审批"))
        .collect();
    assert_eq!(
        d31_blockers.len(),
        1,
        "Dim 31 must deduplicate 3 multi-day mentions of 跨境合规资质审批 into 1 escalated blocker: {:?}",
        d31_sub.open_commitments
    );
    assert!(
        d31_blockers[0].confidence >= 0.93
            && d31_blockers[0].text.contains("持续卡点")
            && d31_blockers[0].text.contains("跨3天"),
        "Dim 31 recurring blocker must carry multi-day escalation metadata: {:?}",
        d31_blockers[0]
    );
    assert!(
        !d31_sub
            .open_commitments
            .iter()
            .any(|c| c.text.contains("Redis连接池")),
        "Dim 31 resolved Redis blocker MUST NOT leak into open_commitments: {:?}",
        d31_sub.open_commitments
    );

    // --- Dim 32: Multi-Speaker Decision Attribution & Proposal-vs-Resolution Precedence ---
    let d32_sub = query_kb_context_with_embedder(
        &kb,
        "灵犀账务引擎的最新存储选型和预算由谁拍板？之前有什么变化？",
        2,
        10,
        24,
        Some(&emb),
    )
    .unwrap();
    assert!(
        d32_sub.decision_evolutions.iter().any(|e| {
            e.dimension == "方案选型"
                && e.latest.value.contains("TiDB")
                && e.previous.value.contains("MySQL")
                && e.summary.contains("王总")
        }),
        "Dim 32 must choose 王总's binding TiDB resolution over 张伟's Line-1 MySQL proposal and attribute 王总: evos={:?} nodes={:?} cm={:?}",
        d32_sub.decision_evolutions,
        d32_sub.nodes.iter().map(|n| (&n.id, &n.title, &n.work_date)).collect::<Vec<_>>(),
        d32_sub.cross_modal_evidence.iter().map(|c| (&c.id, &c.title, &c.linked_node_ids, &c.occurred_date)).collect::<Vec<_>>()
    );
    assert!(
        d32_sub.decision_evolutions.iter().any(|e| {
            e.dimension == "预算金额"
                && e.latest.value.contains("260")
                && e.previous.value.contains("180")
                && e.summary.contains("王总")
        }),
        "Dim 32 must choose 王总's binding 260万元 budget over 张伟's Line-1 190万元 suggestion and attribute 王总: {:?}",
        d32_sub.decision_evolutions
    );

    // 7. Dim 16, 17 & 29: Bilingual & Co-Occurrence Entity Resolution + Zero Transitive/Env False Merges
    let mk_gnode = |id: &str, kind: &str, label: &str, aliases: &[&str], identity: Option<&str>| KbGraphNode {
        id: id.into(),
        kind: kind.into(),
        label: label.into(),
        summary: String::new(),
        tags: vec![],
        aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
        project_id: None,
        role: None,
        identity: identity.map(str::to_owned),
        verified: true,
        archived: false,
        archived_at: None,
        archive_bucket: None,
        archive_reason: None,
        origin: "manual".into(),
        source: None,
        entity: None,
        time_label: None,
        availability: "available".into(),
        evidence_count: 1,
        matched: false,
    };
    let mk_gedge = |id: &str, from: &str, to: &str| KbGraphEdge {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        relation: "related_work".into(),
        relation_label: "关联".into(),
        note: None,
        origin: "manual".into(),
        status: "active".into(),
        evidence_key: format!("ev:{id}"),
        count: 1,
    };
    let er_nodes = vec![
        // Positive 1: Bilingual parenthetical alias
        mk_gnode("er-lin-1", "person", "林知微 (Alice Lin)", &[], None),
        mk_gnode("er-lin-2", "person", "Alice Lin", &[], None),
        // Positive 2: Co-occurrence (>=2 shared neighbors) + name containment
        mk_gnode("er-sb-1", "project", "星桥迁移", &[], None),
        mk_gnode("er-sb-2", "project", "星桥数据库迁移", &[], None),
        mk_gnode("er-nbr-1", "person", "何志远", &[], None),
        mk_gnode("er-nbr-2", "topic", "玄武冷备集群", &[], None),
        // Positive 3 (Dim 29): Corroborated same-surname & project fuzzy-pinyin typos
        mk_gnode("er-fz-p1", "person", "陈明轩", &[], None),
        mk_gnode("er-fz-p2", "person", "陈民轩", &[], None),
        mk_gnode("er-fz-pr1", "project", "玄武清结算中心", &[], None),
        mk_gnode("er-fz-pr2", "project", "玄武清结散中心", &[], None),
        // Negative 1: Chinese ambiguous bridge trap
        mk_gnode("er-xm-1", "person", "王小明", &[], None),
        mk_gnode("er-xm-2", "person", "小明", &[], None),
        mk_gnode("er-xm-3", "person", "李小明", &[], None),
        // Negative 2: English ambiguous bridge trap (Alice Lin already exists + Alice Wang + bare Alice)
        mk_gnode("er-al-w", "person", "王晓红 (Alice Wang)", &[], None),
        mk_gnode("er-al-short", "person", "Alice", &[], None),
        // Negative 3: Transitive department/ID conflict chain via shared bridge aliases
        mk_gnode("er-ch-fin", "person", "陈总监（财务部 FIN-101）", &["陈总监"], Some("财务部 FIN-101")),
        mk_gnode("er-ch-mid", "person", "陈总监", &["陈总监（财务部 FIN-101）", "陈总监（研发部 RD-202）"], None),
        mk_gnode("er-ch-rd", "person", "陈总监（研发部 RD-202）", &["陈总监"], Some("研发部 RD-202")),
        // Negative 4: Version/phase/region/environment variants (even with >=2 shared neighbors!)
        mk_gnode("er-v1", "project", "平台v1.0", &[], None),
        mk_gnode("er-v2", "project", "平台v2.0", &[], None),
        mk_gnode("er-p0", "project", "极光检索", &[], None),
        mk_gnode("er-p2", "project", "极光检索二期", &[], None),
        mk_gnode("er-env-prod", "topic", "星桥生产集群", &[], None),
        mk_gnode("er-env-test", "topic", "星桥测试集群", &[], None),
        mk_gnode("er-env-base", "topic", "星桥集群", &[], None),
        // Negative 5 (Dim 29): Differing surnames (林知微 vs 凌知微) MUST NEVER merge
        mk_gnode("er-ling", "person", "凌知微", &[], None),
    ];
    let er_edges = vec![
        mk_gedge("ee-1", "er-sb-1", "er-nbr-1"),
        mk_gedge("ee-2", "er-sb-1", "er-nbr-2"),
        mk_gedge("ee-3", "er-sb-2", "er-nbr-1"),
        mk_gedge("ee-4", "er-sb-2", "er-nbr-2"),
        mk_gedge("ee-5", "er-env-prod", "er-nbr-1"),
        mk_gedge("ee-6", "er-env-prod", "er-nbr-2"),
        mk_gedge("ee-7", "er-env-test", "er-nbr-1"),
        mk_gedge("ee-8", "er-env-test", "er-nbr-2"),
        mk_gedge("ee-9", "er-env-base", "er-nbr-1"),
        mk_gedge("ee-10", "er-env-base", "er-nbr-2"),
    ];
    let clusters = resolve_entity_clusters(&er_nodes, &er_edges, &BTreeMap::new());
    let in_same_cluster = |a: &str, b: &str| -> bool {
        clusters.iter().any(|c| {
            let mut all = vec![c.keep_id.as_str()];
            all.extend(c.merge_ids.iter().map(String::as_str));
            all.contains(&a) && all.contains(&b)
        })
    };
    assert!(in_same_cluster("er-lin-1", "er-lin-2"), "Dim 16 bilingual Alice Lin must merge: {clusters:?}");
    assert!(in_same_cluster("er-sb-1", "er-sb-2"), "Dim 16 co-occurring 星桥迁移/星桥数据库迁移 must merge: {clusters:?}");
    assert!(in_same_cluster("er-fz-p1", "er-fz-p2"), "Dim 29 same-surname fuzzy-pinyin 陈明轩/陈民轩 must merge: {clusters:?}");
    assert!(!in_same_cluster("er-lin-1", "er-ling"), "Dim 29 differing surnames 林知微/凌知微 MUST NOT merge");
    assert!(!in_same_cluster("er-xm-1", "er-xm-3"), "Dim 17 王小明/李小明 MUST NOT merge");
    assert!(!in_same_cluster("er-xm-1", "er-xm-2") && !in_same_cluster("er-xm-3", "er-xm-2"), "Dim 17 ambiguous 小明 MUST NOT merge");
    assert!(!in_same_cluster("er-lin-1", "er-al-w"), "Dim 17 Alice Lin vs Alice Wang MUST NOT merge");
    assert!(!in_same_cluster("er-lin-1", "er-al-short") && !in_same_cluster("er-al-w", "er-al-short"), "Dim 17 ambiguous Alice MUST NOT merge");
    assert!(!in_same_cluster("er-ch-fin", "er-ch-rd"), "Dim 17 transitive FIN-101/RD-202 conflict chain MUST NOT merge");
    assert!(
        !in_same_cluster("er-ch-fin", "er-ch-mid") && !in_same_cluster("er-ch-rd", "er-ch-mid"),
        "Dim 17 ambiguous bare 陈总监 bridge MUST NOT arbitrarily attach to FIN-101 or RD-202"
    );
    assert!(!in_same_cluster("er-v1", "er-v2"), "Dim 17 平台v1.0/v2.0 MUST NOT merge");
    assert!(!in_same_cluster("er-p0", "er-p2"), "Dim 17 极光检索/极光检索二期 MUST NOT merge");
    assert!(
        !in_same_cluster("er-env-prod", "er-env-test")
            && !in_same_cluster("er-env-prod", "er-env-base")
            && !in_same_cluster("er-env-test", "er-env-base"),
        "Dim 29 environment variants 生产/测试/基础集群 MUST NOT false-merge even with 2 shared neighbors"
    );

    // 8. Dim 14b & Dim 29: Audio filing ASR homophone, specificity bonus & unambiguous person_ids linking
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
    let DesktopView::KbNodeSaved { node: sb_node } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "星桥迁移工程（StarBridge）".into(),
                summary: "异地容灾切换与回滚演练".into(),
                tags: vec!["推进项目".into()],
                aliases: vec!["北极星代号".into()],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    ) else {
        panic!();
    };
    let DesktopView::KbNodeSaved { node: _lh_base } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "灯塔计划".into(),
                summary: "灯塔计划基础工程".into(),
                tags: vec!["推进项目".into()],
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
    let DesktopView::KbNodeSaved { node: lh_p2 } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "灯塔计划二期".into(),
                summary: "灯塔计划二期压测与上线专项".into(),
                tags: vec!["推进项目".into()],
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
    let DesktopView::KbNodeSaved { node: p_lin } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(),
                title: "林知微".into(),
                summary: "核心架构师".into(),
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
    let _ = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(),
                title: "王主任".into(),
                summary: "财务审批".into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: Some("财务部 FIN-101".into()),
                evidence_ids: vec![],
            },
        },
    );
    let _ = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(),
                title: "王主任".into(),
                summary: "研发评审".into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: Some("研发部 RD-202".into()),
                evidence_ids: vec![],
            },
        },
    );
    let res_homophone = evaluate_and_file_audio(
        root.kb_store_ref(),
        &root.modules_for_test().memory,
        "src-asr-homo",
        None,
        "嗯那个就是今天同步了新桥迁移工程和北极星带号的演练安排",
        now,
    )
    .unwrap();
    assert!(
        matches!(res_homophone, AudioFilingOutcome::AutoLinked { ref project_id, .. } if project_id == &sb_node.id),
        "Dim 14b/25 noisy ASR fuzzy-pinyin voice must auto-link to 星桥迁移工程, got {res_homophone:?}"
    );
    let res_bilingual = evaluate_and_file_audio(
        root.kb_store_ref(),
        &root.modules_for_test().memory,
        "src-asr-en",
        None,
        "今天评审了 StarBridge 的切流排期与回滚清单",
        now,
    )
    .unwrap();
    assert!(
        matches!(res_bilingual, AudioFilingOutcome::AutoLinked { ref project_id, .. } if project_id == &sb_node.id),
        "Dim 14b bilingual English alias must auto-link to 星桥迁移工程, got {res_bilingual:?}"
    );
    // Dim 29: Longest-specific project title `"灯塔计划二期"` auto-links cleanly over `"灯塔计划"`
    // AND populates `entry.person_ids` with unambiguous `"林知微"` while skipping ambiguous `"王主任"`!
    let d29_tl_id = EntityId::new();
    root.kb_store_ref()
        .upsert_timeline_entry(&StoredTimelineEntry {
            id: d29_tl_id,
            entry_type: "meeting".into(),
            source_type: "audio".into(),
            title: "灯塔二期语音同步".into(),
            body: "今天和林知微、王主任对齐了灯塔计划二期的压测排期。".into(),
            occurred_date: "2026-12-15".into(),
            occurred_time: "14:00".into(),
            occurred_ms: now,
            tags: vec!["语音".into()],
            project_id: None,
            person_ids: vec![],
            todo_status: None,
            source_ref: None,
            extra_source_refs: vec![],
            source_label: Some("语音同步".into()),
            dedupe_key: Some("eval-d29-audio".into()),
            created_ms: now,
            updated_ms: now,
            deleted: false,
        })
        .unwrap();
    let res_specific = evaluate_and_file_audio(
        root.kb_store_ref(),
        &root.modules_for_test().memory,
        "src-d29-specific",
        Some(d29_tl_id),
        "今天和林知微、王主任对齐了灯塔计划二期的压测排期。",
        now,
    )
    .unwrap();
    assert!(
        matches!(res_specific, AudioFilingOutcome::AutoLinked { ref project_id, .. } if project_id == &lh_p2.id),
        "Dim 29 specific project 灯塔计划二期 must auto-link cleanly over 灯塔计划, got {res_specific:?}"
    );
    let filed_entry = root
        .kb_store_ref()
        .get_timeline_entry(d29_tl_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        filed_entry.person_ids,
        vec![p_lin.id.clone()],
        "Dim 29 audio filing must link unambiguous 林知微 and skip ambiguous homonym 王主任"
    );

    latencies_ms.sort_by(|a, b| a.total_cmp(b));
    let p95_ms = latencies_ms[(latencies_ms.len() * 95) / 100];
    let recall_at_5 = hits_at_5 as f64 / hard_answerable.len() as f64;
    let mrr = mrr_sum / hard_answerable.len() as f64;
    let fp_rate = fp_count as f64 / hard_traps.len() as f64;
    println!(
        "EVAL_HARD_V2_METRICS dims=32 answerable={} traps={} recall_at_5={recall_at_5:.4} mrr={mrr:.4} fp_rate={fp_rate:.4} p95_ms={p95_ms:.2}",
        hard_answerable.len(),
        hard_traps.len()
    );
    assert!(recall_at_5 >= 0.99, "EVAL-Hard v2 Recall@5 {recall_at_5:.4} < 0.99");
    assert!(mrr >= 0.98, "EVAL-Hard v2 MRR {mrr:.4} < 0.98");
    assert_eq!(fp_count, 0, "EVAL-Hard v2 FP count {fp_count} != 0");
    assert!(p95_ms < 50.0, "EVAL-Hard v2 p95 {p95_ms:.2}ms >= 50ms");
}

#[test]
fn phase6_bitemporal_spreading_workstreams_and_weave_insights_e2e() {
    use crate::kb_store::{StoredBiTemporalEdge, StoredWeaveInsight, StoredWorkstream};

    let (_dir, kb) = open_eval_kb();
    let now = now_ms();
    let recent_2d = now - 2 * 86_400_000;
    let old_90d = now - 90 * 86_400_000;
    // Anchor an explicit historical timestamp in January 2026 (Asia/Shanghai)
    let jan_2026_ms = 1_768_435_200_000i64; // 2026-01-15 UTC

    let nodes = vec![
        mk_node(
            "p6-proj",
            "project",
            "银河风控引擎",
            "银河风控引擎承接华东区实时风控校验，含本月调账金额 12500元 与退费金额 3200元 的日常核销统计。",
            recent_2d,
        ),
        mk_node(
            "p6-proj-jan",
            "project",
            "银河风控引擎2026年1月立项档案",
            "2026年1月启动银河风控引擎一期筹备。",
            jan_2026_ms,
        ),
        mk_node(
            "p6-old-owner",
            "person",
            "赵明轩",
            "原一期对接工程师，已转岗其他业务线。",
            jan_2026_ms,
        ),
        mk_node(
            "p6-new-owner",
            "person",
            "林知微",
            "现任风控架构负责人，主导当前版本交付。",
            recent_2d,
        ),
        mk_node(
            "p6-blocker-node",
            "topic",
            "华东核心合规审批队列",
            "风控上线前必经的合规审批节点，目前排期阻塞。",
            recent_2d,
        ),
        mk_node(
            "p6-ops-doc",
            "document",
            "华东运营月度对账摘要",
            "本月开票金额 85000元，账单金额 85000元，回现费用 4800元，结算金额 26万元，考核口径：按月度实收计算。",
            old_90d,
        ),
        mk_node(
            "p6-ops-new",
            "decision",
            "华东运营考核口径最新决议",
            "王总拍板：正式施行新规，考核口径由月度实收调整为季度净回款。",
            recent_2d,
        ),
    ];
    kb.bulk_upsert_nodes_and_edges(&nodes, &[]).unwrap();

    // 1. Seed bi-temporal edges: superseded/expired old owner vs active current owner + active blocker
    let old_owner_edge = StoredBiTemporalEdge {
        edge: mk_edge("p6-e-old-owner", "p6-old-owner", "p6-proj", "owned_by", "原负责"),
        valid_from_ms: Some(jan_2026_ms),
        valid_until_ms: Some(old_90d),
        confidence: Some(0.95),
        superseded_by_edge_id: Some("p6-e-new-owner".into()),
    };
    let new_owner_edge = StoredBiTemporalEdge {
        edge: mk_edge("p6-e-new-owner", "p6-new-owner", "p6-proj", "owned_by", "现任负责"),
        valid_from_ms: Some(old_90d),
        valid_until_ms: None,
        confidence: Some(0.98),
        superseded_by_edge_id: None,
    };
    let blocker_edge = StoredBiTemporalEdge {
        edge: mk_edge("p6-e-blocks", "p6-blocker-node", "p6-proj", "blocks", "阻塞"),
        valid_from_ms: Some(recent_2d),
        valid_until_ms: None,
        confidence: Some(0.92),
        superseded_by_edge_id: None,
    };
    kb.upsert_bitemporal_edges_batch(&[old_owner_edge, new_owner_edge, blocker_edge], false)
        .unwrap();

    // 2. Seed active + archived workstreams and active + dismissed + expired weave insights
    let ws_active = StoredWorkstream {
        id: "ws-galaxy-risk".into(),
        title: "银河风控引擎上线推进主线".into(),
        workstream_kind: "project".into(),
        cadence: "weekly".into(),
        health_status: "at_risk".into(),
        summary_md: "银河风控引擎核心灰度验证完成，目前卡在华东核心合规审批队列。".into(),
        current_state: "等待合规终审签批".into(),
        milestones_json: "[]".into(),
        member_node_ids: vec!["p6-proj".into(), "p6-blocker-node".into()],
        key_people_ids: vec!["p6-new-owner".into()],
        evidence_refs: vec!["p6-proj".into()],
        valid_from_ms: Some(old_90d),
        valid_until_ms: None,
        last_activity_ms: recent_2d,
        origin: "deep_weave".into(),
        user_pinned: true,
        archived: false,
        run_id: Some("run-p6-1".into()),
        created_ms: old_90d,
        updated_ms: recent_2d,
    };
    let ws_archived = StoredWorkstream {
        id: "ws-archived-old".into(),
        title: "已归档旧版迁移主线".into(),
        workstream_kind: "project".into(),
        cadence: "ad_hoc".into(),
        health_status: "completed".into(),
        summary_md: "已归档历史记录，不应出现在活跃推荐中。".into(),
        current_state: "已归档".into(),
        milestones_json: "[]".into(),
        member_node_ids: vec!["p6-proj".into()],
        key_people_ids: vec![],
        evidence_refs: vec!["p6-proj".into()],
        valid_from_ms: Some(jan_2026_ms),
        valid_until_ms: None,
        last_activity_ms: jan_2026_ms,
        origin: "deep_weave".into(),
        user_pinned: false,
        archived: true,
        run_id: Some("run-p6-1".into()),
        created_ms: jan_2026_ms,
        updated_ms: jan_2026_ms,
    };
    kb.upsert_workstreams_batch(&[ws_active, ws_archived], false)
        .unwrap();

    let ins_active = StoredWeaveInsight {
        id: "ins-galaxy-blocker".into(),
        fingerprint: "fp-galaxy-blocker".into(),
        kind: "recurring_bottleneck".into(),
        severity: "high".into(),
        confidence: 0.94,
        title: "银河风控引擎存在隐性合规审批卡点".into(),
        summary: "华东核心合规审批队列已持续阻塞银河风控引擎全量切流，需下周优先协调签批。".into(),
        action_suggestion: "下周一由林知微发起合规联合评审会，确认放行清单。".into(),
        workstream_ids: vec!["ws-galaxy-risk".into()],
        related_node_ids: vec!["p6-proj".into(), "p6-blocker-node".into()],
        evidence_refs: vec!["p6-proj".into(), "p6-blocker-node".into()],
        status: "active".into(),
        resolution_note: None,
        valid_from_ms: Some(recent_2d),
        valid_until_ms: None,
        run_id: Some("run-p6-1".into()),
        created_ms: recent_2d,
        updated_ms: recent_2d,
        resolved_ms: None,
    };
    let ins_dismissed = StoredWeaveInsight {
        id: "ins-dismissed".into(),
        fingerprint: "fp-dismissed".into(),
        kind: "risk".into(),
        severity: "high".into(),
        confidence: 0.90,
        title: "已忽略的误报风险".into(),
        summary: "用户已手动忽略的风险提示，不得再召回。".into(),
        action_suggestion: String::new(),
        workstream_ids: vec!["ws-galaxy-risk".into()],
        related_node_ids: vec!["p6-proj".into()],
        evidence_refs: vec!["p6-proj".into()],
        status: "dismissed".into(),
        resolution_note: Some("not applicable".into()),
        valid_from_ms: Some(recent_2d),
        valid_until_ms: None,
        run_id: Some("run-p6-1".into()),
        created_ms: recent_2d,
        updated_ms: recent_2d,
        resolved_ms: Some(recent_2d),
    };
    let ins_expired = StoredWeaveInsight {
        id: "ins-expired".into(),
        fingerprint: "fp-expired".into(),
        kind: "blocker".into(),
        severity: "high".into(),
        confidence: 0.91,
        title: "已过期的旧阶段预警".into(),
        summary: "valid_until_ms 在过去，当前态查询应自动衰减过滤。".into(),
        action_suggestion: String::new(),
        workstream_ids: vec!["ws-galaxy-risk".into()],
        related_node_ids: vec!["p6-proj".into()],
        evidence_refs: vec!["p6-proj".into()],
        status: "active".into(),
        resolution_note: None,
        valid_from_ms: Some(jan_2026_ms),
        valid_until_ms: Some(old_90d),
        run_id: Some("run-p6-1".into()),
        created_ms: jan_2026_ms,
        updated_ms: old_90d,
        resolved_ms: None,
    };
    kb.upsert_weave_insights_batch(&[ins_active, ins_dismissed, ins_expired], false)
        .unwrap();

    // A. Current-state relational owner query: active owner 林知微 MUST outrank superseded 赵明轩!
    let sub_owner = query_kb_context(&kb, "银河风控引擎现在由谁负责？", 2, 10, 24)
        .expect("current owner query must return subgraph");
    let pos_new = sub_owner
        .nodes
        .iter()
        .position(|n| n.id == "p6-new-owner")
        .expect("active owner 林知微 must be present");
    let pos_old = sub_owner.nodes.iter().position(|n| n.id == "p6-old-owner");
    assert!(
        pos_old.is_none_or(|o| pos_new < o),
        "Active owner 林知微 (pos={pos_new}) must decisively outrank superseded 赵明轩 (pos={pos_old:?}), got {:?}",
        sub_owner.nodes.iter().map(|n| (&n.id, &n.title)).collect::<Vec<_>>()
    );
    assert_eq!(sub_owner.nodes[0].id, "p6-new-owner", "Active owner 林知微 must rank #1");

    // A2. Point-in-time historical bi-temporal relational query recovers superseded 2026年1月 owner at Rank #1,
    //     while a wrong-year relational trap (`2021年`) abstains cleanly (`FP = 0`)!
    let sub_hist = query_kb_context(&kb, "2026年1月银河风控引擎由谁负责？", 2, 10, 24)
        .expect("point-in-time 2026年1月 owner query must return historical owner");
    assert_eq!(
        sub_hist.nodes[0].id, "p6-old-owner",
        "2026年1月 point-in-time query must promote historically valid 赵明轩 to Rank #1, got {:?}",
        sub_hist.nodes.iter().map(|n| (&n.id, &n.title)).collect::<Vec<_>>()
    );
    assert!(
        query_kb_context(&kb, "2021年银河风控引擎由谁负责？", 2, 10, 24).is_none(),
        "wrong-year relational query (2021年) with zero matching nodes/edges must abstain (FP = 0)"
    );

    // B. Active `blocks` relational query surfaces the blocking node at Rank #1
    let sub_blk = query_kb_context(&kb, "银河风控引擎被什么阻塞？", 2, 10, 24)
        .expect("blocks relational query must return subgraph");
    assert_eq!(
        sub_blk.nodes[0].id, "p6-blocker-node",
        "Active blocks source 华东核心合规审批队列 must rank #1, got {:?}",
        sub_blk.nodes.iter().map(|n| (&n.id, &n.title)).collect::<Vec<_>>()
    );

    // C. Entity query surfaces overlapping active workstream & active insight ONLY (never archived/dismissed/expired)
    assert!(
        sub_owner.workstreams.iter().any(|w| w.id == "ws-galaxy-risk"),
        "overlapping active workstream must surface: {:?}",
        sub_owner.workstreams
    );
    assert!(
        !sub_owner.workstreams.iter().any(|w| w.id == "ws-archived-old"),
        "archived workstream must be excluded: {:?}",
        sub_owner.workstreams
    );
    assert!(
        sub_owner.weave_insights.iter().any(|i| i.id == "ins-galaxy-blocker"),
        "overlapping active insight must surface: {:?}",
        sub_owner.weave_insights
    );
    assert!(
        !sub_owner
            .weave_insights
            .iter()
            .any(|i| i.id == "ins-dismissed" || i.id == "ins-expired"),
        "dismissed & expired insights must be excluded: {:?}",
        sub_owner.weave_insights
    );

    // D. Broad strategic executive query surfaces workstreams & weave insights even with zero named entities
    let sub_strat = query_kb_context(&kb, "最近有哪些卡点、隐性依赖，下周最该优先做什么？", 2, 10, 24)
        .expect("broad strategic query must surface workstreams and active insights");
    assert!(
        sub_strat.workstreams.iter().any(|w| w.id == "ws-galaxy-risk"),
        "broad strategic query must surface at_risk workstream: {:?}",
        sub_strat.workstreams
    );
    assert!(
        sub_strat.weave_insights.iter().any(|i| i.id == "ins-galaxy-blocker"),
        "broad strategic query must surface active high-severity insight: {:?}",
        sub_strat.weave_insights
    );

    // E. Zero FP on unrelated entity strategic trap even when workstreams/insights are populated
    assert!(
        query_kb_context(&kb, "火星殖民基地有哪些卡点？", 2, 10, 24).is_none(),
        "unrelated entity strategic query MUST still abstain (FP = 0)"
    );

    // F. Operational transaction amounts NEVER emit false "预算金额" evolution, while real governance rule evolution DOES
    let sub_ops = query_kb_context(&kb, "华东运营考核口径最新变化是什么？", 2, 10, 24)
        .expect("governance query must match");
    assert!(
        !sub_ops.decision_evolutions.iter().any(|e| e.dimension == "预算金额"),
        "operational transaction amounts MUST NOT misfire as 预算金额: {:?}",
        sub_ops.decision_evolutions
    );
    assert!(
        sub_ops
            .decision_evolutions
            .iter()
            .any(|e| e.dimension == "规则与标准" && e.latest.value.contains("季度净回款")),
        "governance policy rule evolution must be detected: {:?}",
        sub_ops.decision_evolutions
    );
}
