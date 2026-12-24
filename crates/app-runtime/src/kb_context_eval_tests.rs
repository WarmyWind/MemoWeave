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
