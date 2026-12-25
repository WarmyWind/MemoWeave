//! Rigorous 68-Pair Entity-Resolution, KG Grooming Evolution & Core Hub Quality Benchmark.
//!
//! Exercises the real SQLite + `DesktopRoot` + `RunKbGrooming` + `ResolveKbGroomProposal`
//! production pipeline end-to-end, plus `memoweave_memory_graph::hub_ranking`, reporting exact:
//! - Precision, Recall, F1, False-Merge Rate (`== 0.0000` iron invariant)
//! - Grooming evolution accuracy (`supersedes`, bilingual `owner`, budget canonicalization)
//! - Core Hub diversity (`<= 14` hubs, community coverage, modularity `Q`, p95 latency)

use memoweave_app_runtime::desktop_root::DesktopRoot;
use memoweave_desktop::{
    DesktopAction, DesktopCore, DesktopView, IpcRequest, KbArchiveMode, KbCreateEdgeInput,
    KbCreateNodeInput, KbCreateTimelineEntryInput, KbGraphQuery,
};
use memoweave_domain::RunId;
use memoweave_memory_graph::hub_ranking::{
    DEFAULT_MAX_CORE_HUBS, HubEdgeInput, HubNodeInput, HubRankingConfig, rank_core_hubs,
};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .unwrap()
}

fn open_root() -> (tempfile::TempDir, std::sync::Arc<DesktopRoot>) {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::MemorySettings { settings } =
        ask(&root, DesktopAction::GetMemorySettings {})
    else {
        panic!("expected MemorySettings");
    };
    let _ = ask(
        &root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    );
    (dir, root)
}

#[allow(clippy::too_many_arguments)]
fn add_node(
    root: &DesktopRoot,
    kind: &str,
    title: &str,
    summary: &str,
    aliases: &[&str],
    role: Option<&str>,
    identity: Option<&str>,
    project_id: Option<&str>,
) -> String {
    let DesktopView::KbNodeSaved { node } = ask(
        root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: kind.into(),
                title: title.into(),
                summary: summary.into(),
                tags: vec![],
                aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
                project_id: project_id.map(str::to_owned),
                role: role.map(str::to_owned),
                identity: identity.map(str::to_owned),
                evidence_ids: vec![],
            },
        },
    ) else {
        panic!("expected KbNodeSaved for {title}");
    };
    node.id
}

fn add_edge(root: &DesktopRoot, from: &str, to: &str, relation: &str) {
    let _ = ask(
        root,
        DesktopAction::KbCreateEdge {
            input: KbCreateEdgeInput {
                source_id: from.into(),
                target_id: to.into(),
                relation: Some(relation.into()),
                relation_label: relation.into(),
                note: None,
            },
        },
    );
}

#[test]
fn kg_evo_68_pair_entity_resolution_precision_recall_f1_zero_fmr_benchmark() {
    let (_dir, root) = open_root();

    // Shared neutral context anchors for co-occurrence tests
    let ctx_anchor_1 = add_node(&root, "topic", "基础架构演进域", "共享图谱锚点A", &[], None, None, None);
    let ctx_anchor_2 = add_node(&root, "topic", "季度评审总控域", "共享图谱锚点B", &[], None, None, None);
    let ctx_proj_co = add_node(&root, "project", "跨团队联合共现母项目", "用于共现验证的共享母项目", &[], None, None, None);

    let mut pos_pairs: Vec<(&'static str, String, String)> = Vec::new();
    let mut neg_pairs: Vec<(&'static str, String, String)> = Vec::new();

    // =========================================================================
    // PART A: 32 TRUE POSITIVE PAIRS (7 realistic messy categories)
    // =========================================================================

    // Cat 1: Bilingual parenthetical / bracketed / slash / pipe / explicit-hint aliases (6)
    pos_pairs.push((
        "bilingual_paren_person",
        add_node(&root, "person", "林知微 (Alice Lin)", "架构负责人", &[], None, None, None),
        add_node(&root, "person", "Alice Lin", "英文纪要提及", &[], None, None, None),
    ));
    pos_pairs.push((
        "bilingual_pipe_person",
        add_node(&root, "person", "陈思远 | Ryan Chen", "核心开发", &[], None, None, None),
        add_node(&root, "person", "Ryan Chen", "评审记录提及", &[], None, None, None),
    ));
    pos_pairs.push((
        "bilingual_bracket_project",
        add_node(&root, "project", "极光检索【AuroraSearch】", "混合检索工程", &[], None, None, None),
        add_node(&root, "project", "AuroraSearch", "英文白皮书项目名", &[], None, None, None),
    ));
    pos_pairs.push((
        "bilingual_slash_project",
        add_node(&root, "project", "玄武路由 / XuanwuRouter", "多活路由网关", &[], None, None, None),
        add_node(&root, "project", "XuanwuRouter", "压测报告项目名", &[], None, None, None),
    ));
    pos_pairs.push((
        "explicit_hint_alias",
        add_node(&root, "person", "周明远（即明远）", "交付总监", &[], None, None, None),
        add_node(&root, "person", "明远", "语音转写简称", &[], None, None, None),
    ));
    pos_pairs.push((
        "bilingual_explicit_alias_list",
        add_node(&root, "project", "天枢清结算专项", "清结算升级", &["PolarisSettle"], None, None, None),
        add_node(&root, "project", "PolarisSettle", "海外对接代号", &[], None, None, None),
    ));

    // Cat 2: Separator / punctuation / hyphen / underscore normalization (4)
    pos_pairs.push((
        "sep_hyphen_project",
        add_node(&root, "project", "Star-Bridge", "容灾切换框架", &[], None, None, None),
        add_node(&root, "project", "StarBridge", "连写项目名", &[], None, None, None),
    ));
    pos_pairs.push((
        "sep_underscore_topic",
        add_node(&root, "topic", "Order_Service", "核心订单服务", &[], None, None, None),
        add_node(&root, "topic", "OrderService", "驼峰服务名", &[], None, None, None),
    ));
    pos_pairs.push((
        "sep_multi_hyphen_topic",
        add_node(&root, "topic", "Data-Sync-Hub", "数据同步中心", &[], None, None, None),
        add_node(&root, "topic", "DataSyncHub", "无连字符写法", &[], None, None, None),
    ));
    pos_pairs.push((
        "sep_middot_zh_project",
        add_node(&root, "project", "星汉·核心网", "核心网改造", &[], None, None, None),
        add_node(&root, "project", "星汉核心网", "无中点写法", &[], None, None, None),
    ));

    // Cat 3: ASR phonetic homophones & multi-char Mandarin fuzzy-pinyin typos (8)
    pos_pairs.push((
        "asr_homophone_person_1",
        add_node(&root, "person", "徐知行", "系统架构师", &[], None, None, None),
        add_node(&root, "person", "徐智行", "会议转写同音错字", &[], None, None, None),
    ));
    pos_pairs.push((
        "asr_fuzzy_person_1",
        add_node(&root, "person", "陈明轩", "后端主管", &[], None, None, None),
        add_node(&root, "person", "陈民轩", "前后鼻音模糊错字", &[], None, None, None),
    ));
    pos_pairs.push((
        "asr_multichar_person_cooccur",
        add_node(&root, "person", "沈清岚", "数据科学家", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "沈青兰", "共现多字同音模糊错字", &[], None, None, Some(&ctx_proj_co)),
    ));
    pos_pairs.push((
        "asr_homophone_person_2",
        add_node(&root, "person", "何志远", "稳定性负责人", &[], None, None, None),
        add_node(&root, "person", "何致远", "语音纪要同音人名", &[], None, None, None),
    ));
    pos_pairs.push((
        "asr_multichar_project_1",
        add_node(&root, "project", "星桥迁移工程", "数据库平滑迁移", &[], None, None, None),
        add_node(&root, "project", "新乔迁移工程", "双字模糊+同音ASR错字", &[], None, None, None),
    ));
    pos_pairs.push((
        "asr_fuzzy_project_2",
        add_node(&root, "project", "玄武清结算中心", "实时清结算改造", &[], None, None, None),
        add_node(&root, "project", "玄武清结散中心", "平翘舌/鼻音错字", &[], None, None, None),
    ));
    pos_pairs.push((
        "asr_fuzzy_project_3",
        add_node(&root, "project", "青鸾风控平台", "反欺诈模型平台", &[], None, None, None),
        add_node(&root, "project", "清鸾风控平台", "首字同音ASR错字", &[], None, None, None),
    ));
    pos_pairs.push((
        "asr_homophone_topic",
        add_node(&root, "topic", "苍穹消息总线", "异步事件总线", &[], None, None, None),
        add_node(&root, "topic", "苍穹肖息总线", "语音听写错字", &[], None, None, None),
    ));

    // Cat 4: Co-occurrence-corroborated unique 3+ letter initialisms (4)
    for (tag, full, acr) in [
        ("acronym_pgs", "Payment Gateway Service", "PGS"),
        ("acronym_kbg", "Knowledge Base Graph", "KBG"),
        ("acronym_dse", "Data Sync Engine", "DSE"),
        ("acronym_cnm", "Cloud Native Mesh", "CNM"),
    ] {
        let a = add_node(&root, "topic", full, "英文全称模块", &[], None, None, Some(&ctx_proj_co));
        let b = add_node(&root, "topic", acr, "缩写简称模块", &[], None, None, Some(&ctx_proj_co));
        pos_pairs.push((tag, a, b));
    }

    // Cat 5: Unambiguous short English first-name & 2-char Chinese given-name with co-occurrence (4)
    pos_pairs.push((
        "short_en_first_1",
        add_node(&root, "person", "顾寒川 (Kevin Gu)", "基础设施负责人", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "Kevin", "会议口头简称", &[], None, None, Some(&ctx_proj_co)),
    ));
    pos_pairs.push((
        "short_en_first_2",
        add_node(&root, "person", "陆景明 (Lucas Lu)", "算法工程师", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "Lucas", "站会简称", &[], None, None, Some(&ctx_proj_co)),
    ));
    pos_pairs.push((
        "short_zh_given_1",
        add_node(&root, "person", "韩若曦", "产品经理", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "若曦", "共现简称", &[], None, None, Some(&ctx_proj_co)),
    ));
    pos_pairs.push((
        "short_zh_given_2",
        add_node(&root, "person", "苏明哲", "安全专家", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "明哲", "共现简称", &[], None, None, Some(&ctx_proj_co)),
    ));

    // Cat 6: Generic project suffix alignment & graph-neighbor containment (4)
    pos_pairs.push((
        "suffix_proj_1",
        add_node(&root, "project", "账单压降", "成本优化", &[], None, None, None),
        add_node(&root, "project", "账单压降专项", "月度成本压降", &[], None, None, None),
    ));
    pos_pairs.push((
        "suffix_proj_2",
        add_node(&root, "project", "权限穿测", "门户安全校验", &[], None, None, None),
        add_node(&root, "project", "权限穿测工程", "角色权限穿测", &[], None, None, None),
    ));
    {
        let a = add_node(&root, "project", "星河交付", "核心交付工作流", &[], None, None, None);
        let b = add_node(&root, "project", "星河核心交付", "交付专项全称", &[], None, None, None);
        add_edge(&root, &a, &ctx_anchor_1, "depends_on");
        add_edge(&root, &a, &ctx_anchor_2, "related_work");
        add_edge(&root, &b, &ctx_anchor_1, "depends_on");
        add_edge(&root, &b, &ctx_anchor_2, "related_work");
        pos_pairs.push(("cooccur_contain_1", a, b));
    }
    {
        let a = add_node(&root, "project", "盘古数仓", "实时数仓", &[], None, None, None);
        let b = add_node(&root, "project", "盘古实时数仓", "宽表实时计算数仓", &[], None, None, None);
        add_edge(&root, &a, &ctx_anchor_1, "depends_on");
        add_edge(&root, &a, &ctx_anchor_2, "related_work");
        add_edge(&root, &b, &ctx_anchor_1, "depends_on");
        add_edge(&root, &b, &ctx_anchor_2, "related_work");
        pos_pairs.push(("cooccur_contain_2", a, b));
    }

    // Cat 7: Long co-occurring 2-edit English typo resilience (2)
    pos_pairs.push((
        "long_2edit_1",
        add_node(&root, "topic", "Prometheus Cluster", "指标监控集群", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "topic", "Promethues Clustr", "笔误监控集群", &[], None, None, Some(&ctx_proj_co)),
    ));
    pos_pairs.push((
        "long_2edit_2",
        add_node(&root, "topic", "Elasticsearch Gateway", "检索接入网关", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "topic", "Elastcsearch Gatewy", "拼写偏差网关", &[], None, None, Some(&ctx_proj_co)),
    ));

    assert_eq!(pos_pairs.len(), 32, "expected 32 positive test pairs");

    // =========================================================================
    // PART B: 36 HARD ADVERSARIAL NEGATIVE PAIRS (MUST HAVE 0 FALSE MERGES!)
    // =========================================================================

    // Neg Cat 1: Homonyms across incompatible roles / departments / employee IDs (5)
    neg_pairs.push((
        "neg_emp_id_dept",
        add_node(&root, "person", "王主任", "资金审批", &[], Some("资金审批"), Some("财务部 FIN-101"), None),
        add_node(&root, "person", "王主任", "架构评审", &[], Some("架构评审"), Some("研发部 RD-202"), None),
    ));
    neg_pairs.push((
        "neg_role_fin_vs_eng",
        add_node(&root, "person", "王伟", "预算核准人", &[], Some("财务审批"), None, None),
        add_node(&root, "person", "王伟", "服务端开发", &[], Some("后端研发"), None, None),
    ));
    neg_pairs.push((
        "neg_en_dept_paren",
        add_node(&root, "person", "Alex Chen (Finance)", "Financial Controller", &[], None, None, None),
        add_node(&root, "person", "Alex Chen (Engineering)", "Staff Engineer", &[], None, None, None),
    ));
    neg_pairs.push((
        "neg_role_legal_vs_sales",
        add_node(&root, "person", "张敏", "合同审核", &[], Some("法务合规"), None, None),
        add_node(&root, "person", "张敏", "渠道拓展", &[], Some("市场销售"), None, None),
    ));
    neg_pairs.push((
        "neg_role_sec_vs_proc",
        add_node(&root, "person", "赵刚", "渗透评估", &[], Some("安全风控"), None, None),
        add_node(&root, "person", "赵刚", "招投标管理", &[], Some("采购供应链"), None, None),
    ));

    // Neg Cat 2: Homonyms across incompatible locations / parties / orgs (5)
    neg_pairs.push((
        "neg_loc_bj_vs_sh",
        add_node(&root, "person", "李工（北京）", "华北交付", &[], None, None, None),
        add_node(&root, "person", "李工（上海）", "华东交付", &[], None, None, None),
    ));
    neg_pairs.push((
        "neg_party_a_vs_b",
        add_node(&root, "person", "张经理（甲方）", "需求方代表", &[], None, None, None),
        add_node(&root, "person", "张经理（乙方）", "承建方代表", &[], None, None, None),
    ));
    neg_pairs.push((
        "neg_org_diff",
        add_node(&root, "person", "刘总（星云科技）", "合作方高管", &[], None, None, None),
        add_node(&root, "person", "刘总（天枢科技）", "上游厂商高管", &[], None, None, None),
    ));
    neg_pairs.push((
        "neg_loc_sg_vs_sz",
        add_node(&root, "person", "孙经理（新加坡）", "出海交付", &[], None, None, None),
        add_node(&root, "person", "孙经理（深圳）", "国内交付", &[], None, None, None),
    ));
    neg_pairs.push((
        "neg_party_ext_vs_client",
        add_node(&root, "person", "马顾问（外部）", "独立审计顾问", &[], None, None, None),
        add_node(&root, "person", "马顾问（客户方）", "客户内部顾问", &[], None, None, None),
    ));

    // Neg Cat 3: Differing Chinese & English surnames EVEN WITH co-occurrence (6)
    neg_pairs.push((
        "neg_2char_surname_cooccur_1",
        add_node(&root, "person", "张伟", "同项目同音异姓A", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "章伟", "同项目同音异姓B", &[], None, None, Some(&ctx_proj_co)),
    ));
    neg_pairs.push((
        "neg_3char_surname_fuzzy",
        add_node(&root, "person", "林启明", "架构组成员", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "凌启明", "同音异姓成员", &[], None, None, Some(&ctx_proj_co)),
    ));
    neg_pairs.push((
        "neg_2char_surname_cooccur_2",
        add_node(&root, "person", "李敏", "运维值班", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "黎敏", "测试值班", &[], None, None, Some(&ctx_proj_co)),
    ));
    neg_pairs.push((
        "neg_2char_surname_cooccur_3",
        add_node(&root, "person", "陈明", "后端架构", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "程明", "前端架构", &[], None, None, Some(&ctx_proj_co)),
    ));
    neg_pairs.push((
        "neg_en_first_diff",
        add_node(&root, "person", "Grace Zhang", "Design Lead", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "Henry Zhang", "Backend Lead", &[], None, None, Some(&ctx_proj_co)),
    ));
    neg_pairs.push((
        "neg_en_last_diff",
        add_node(&root, "person", "David Li", "Platform Lead", &[], None, None, Some(&ctx_proj_co)),
        add_node(&root, "person", "David Wang", "Data Lead", &[], None, None, Some(&ctx_proj_co)),
    ));

    // Neg Cat 4: Versioned projects, semantic minor versions, phases & periods (7)
    for (tag, a_lbl, b_lbl) in [
        ("neg_ver_major", "智算平台v1.0", "智算平台v2.0"),
        ("neg_ver_minor", "统一网关v1.2", "统一网关v1.3"),
        ("neg_phase_base_vs_p2", "极光索引", "极光索引二期"),
        ("neg_phase_1_vs_2", "灯塔工程一期", "灯塔工程二期"),
        ("neg_numeric_index", "边缘机房01", "边缘机房02"),
        ("neg_year_diff", "年度规划2025", "年度规划2026"),
        ("neg_quarter_diff", "商业化复盘Q1", "商业化复盘Q2"),
    ] {
        let a = add_node(&root, "project", a_lbl, "版本A", &[], None, None, Some(&ctx_proj_co));
        let b = add_node(&root, "project", b_lbl, "版本B", &[], None, None, Some(&ctx_proj_co));
        neg_pairs.push((tag, a, b));
    }

    // Neg Cat 5: Environment, tier & direction variants EVEN WITH >=2 shared neighbors (7)
    {
        let prod = add_node(&root, "topic", "星桥生产集群", "线上生产集群", &[], None, None, None);
        let test = add_node(&root, "topic", "星桥测试集群", "QA测试集群", &[], None, None, None);
        let base = add_node(&root, "topic", "星桥集群", "集群总称", &[], None, None, None);
        for id in [&prod, &test, &base] {
            add_edge(&root, id, &ctx_anchor_1, "depends_on");
            add_edge(&root, id, &ctx_anchor_2, "related_work");
        }
        neg_pairs.push(("neg_env_prod_vs_test", prod.clone(), test.clone()));
        neg_pairs.push(("neg_env_prod_vs_base", prod, base.clone()));
        neg_pairs.push(("neg_env_test_vs_base", test, base));
    }
    for (tag, a_lbl, b_lbl) in [
        ("neg_env_en_prod_stg", "Billing Gateway Prod", "Billing Gateway Staging"),
        ("neg_env_en_uat_dev", "Identity Auth UAT", "Identity Auth Dev"),
        ("neg_dir_east_west", "华东灾备节点", "华西灾备节点"),
        ("neg_tier_primary_replica", "交易订单主库", "交易订单从库"),
    ] {
        let a = add_node(&root, "topic", a_lbl, "环境A", &[], None, None, None);
        let b = add_node(&root, "topic", b_lbl, "环境B", &[], None, None, None);
        add_edge(&root, &a, &ctx_anchor_1, "depends_on");
        add_edge(&root, &a, &ctx_anchor_2, "related_work");
        add_edge(&root, &b, &ctx_anchor_1, "depends_on");
        add_edge(&root, &b, &ctx_anchor_2, "related_work");
        neg_pairs.push((tag, a, b));
    }

    // Neg Cat 6: Transitive poison chains & ambiguous bare bridges (6)
    {
        let fin = add_node(
            &root,
            "person",
            "陈总监（财务部 FIN-301）",
            "财务总监",
            &["陈总监"],
            Some("财务审批"),
            Some("财务部 FIN-301"),
            None,
        );
        let mid = add_node(
            &root,
            "person",
            "陈总监",
            "未标注部门的歧义记录",
            &["陈总监（财务部 FIN-301）", "陈总监（研发部 RD-402）"],
            None,
            None,
            None,
        );
        let rd = add_node(
            &root,
            "person",
            "陈总监（研发部 RD-402）",
            "研发总监",
            &["陈总监"],
            Some("研发架构"),
            Some("研发部 RD-402"),
            None,
        );
        neg_pairs.push(("neg_poison_fin_rd", fin.clone(), rd.clone()));
        neg_pairs.push(("neg_poison_fin_mid", fin, mid.clone()));
        neg_pairs.push(("neg_poison_rd_mid", rd, mid));
    }
    {
        let wxm = add_node(&root, "person", "王小明", "研发工程师", &[], None, None, Some(&ctx_proj_co));
        let xm = add_node(&root, "person", "小明", "歧义简称", &[], None, None, Some(&ctx_proj_co));
        let lxm = add_node(&root, "person", "李小明", "测试工程师", &[], None, None, Some(&ctx_proj_co));
        neg_pairs.push(("neg_ambig_wxm_lxm", wxm.clone(), lxm.clone()));
        neg_pairs.push(("neg_ambig_wxm_xm", wxm, xm.clone()));
        neg_pairs.push(("neg_ambig_lxm_xm", lxm, xm));
    }

    assert_eq!(neg_pairs.len(), 36, "expected 36 hard negative test pairs");
    let total_pairs = pos_pairs.len() + neg_pairs.len();
    assert_eq!(total_pairs, 68);

    // Measure end-to-end grooming entity-resolution latency across 5 forced runs
    let mut latencies_ms = Vec::with_capacity(5);
    let mut proposals = Vec::new();
    for _ in 0..5 {
        let t0 = Instant::now();
        let DesktopView::KbGroomRunResult { result } = ask(
            &root,
            DesktopAction::RunKbGrooming {
                deep: false,
                force: true,
            },
        ) else {
            panic!("expected KbGroomRunResult");
        };
        latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        proposals = result.proposals;
    }
    latencies_ms.sort_by(f64::total_cmp);
    let p50_ms = latencies_ms[latencies_ms.len() / 2];
    let p95_ms = latencies_ms[(latencies_ms.len() * 95) / 100];

    let clusters: Vec<BTreeSet<String>> = proposals
        .iter()
        .filter(|p| p.kind == "entity_duplicate")
        .map(|p| {
            let mut set = BTreeSet::new();
            if let Some(k) = p.payload["keep_id"].as_str() {
                set.insert(k.to_owned());
            }
            if let Some(arr) = p.payload["merge_ids"].as_array() {
                for v in arr {
                    if let Some(s) = v.as_str() {
                        set.insert(s.to_owned());
                    }
                }
            }
            set
        })
        .collect();

    let merged_together = |a: &str, b: &str| -> bool {
        clusters.iter().any(|c| c.contains(a) && c.contains(b))
    };

    let mut tp = 0usize;
    let mut fn_tags = Vec::new();
    for (tag, a, b) in &pos_pairs {
        if merged_together(a, b) {
            tp += 1;
        } else {
            fn_tags.push(*tag);
        }
    }
    let fn_cnt = pos_pairs.len() - tp;

    let mut fp = 0usize;
    let mut fp_tags = Vec::new();
    for (tag, a, b) in &neg_pairs {
        if merged_together(a, b) {
            fp += 1;
            fp_tags.push(*tag);
        }
    }

    let precision = if tp + fp == 0 {
        0.0
    } else {
        tp as f64 / (tp + fp) as f64
    };
    let recall = tp as f64 / pos_pairs.len() as f64;
    let f1 = if precision + recall == 0.0 {
        0.0
    } else {
        2.0 * precision * recall / (precision + recall)
    };
    let fmr = fp as f64 / neg_pairs.len() as f64;

    println!(
        "KG_EVO_ER_BENCH pairs={total_pairs} pos={} neg={} tp={tp} fp={fp} fn={fn_cnt} precision={precision:.4} recall={recall:.4} f1={f1:.4} false_merge_rate={fmr:.4} p50_ms={p50_ms:.2} p95_ms={p95_ms:.2}",
        pos_pairs.len(),
        neg_pairs.len()
    );

    assert_eq!(
        fp, 0,
        "IRON INVARIANT VIOLATED: False-Merge Rate must be 0.0000! False merges: {fp_tags:?}"
    );
    assert!(
        fn_tags.is_empty(),
        "Missed positive entity pairs ({fn_cnt}): {fn_tags:?}"
    );
    assert!((precision - 1.0).abs() < 1e-9);
    assert!(recall >= 0.96, "Recall {recall:.4} < 0.96");
    assert!(f1 >= 0.98, "F1 {f1:.4} < 0.98");
}

#[test]
fn kg_evo_grooming_evolution_and_core_hub_diversity_end_to_end() {
    let (_dir, root) = open_root();
    let tomorrow_date = (chrono::Utc::now() + chrono::Duration::days(1))
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d")
        .to_string();

    // 1. Budget canonicalization: 180.0万 vs 180万 -> ZERO false conflict; 1.8百万 -> 240万 -> REAL conflict!
    let proj_no_conflict = add_node(
        &root,
        "project",
        "北极星合规专项",
        "北极星合规专项初始预算180.0万，负责人周明远。",
        &[],
        None,
        None,
        None,
    );
    let _ = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "meeting".into(),
                title: "北极星合规专项复核".into(),
                body: "经复核，北极星合规专项预算为180万元，维持不变。".into(),
                occurred_date: tomorrow_date.clone(),
                occurred_time: "11:00".into(),
                tags: vec![],
                project_id: Some(proj_no_conflict.clone()),
                person_ids: vec![],
                todo_status: None,
            },
        },
    );

    // 2. Bilingual owner evolution (`Alice Lin`) + budget escalation (`1.8百万` -> `240万`)
    let proj_evo = add_node(
        &root,
        "project",
        "星桥全球化专线",
        "星桥全球化专线初始预算1.8百万，负责人陈明。",
        &[],
        None,
        None,
        None,
    );
    let person_alice = add_node(
        &root,
        "person",
        "林知微 (Alice Lin)",
        "专线架构负责人",
        &[],
        Some("架构师"),
        None,
        None,
    );
    let _ = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "decision".into(),
                title: "星桥全球化专线调整决议".into(),
                body: "经评审确认，星桥全球化专线预算上调至240万元，负责人变更为 Alice Lin。".into(),
                occurred_date: tomorrow_date,
                occurred_time: "16:00".into(),
                tags: vec![],
                project_id: Some(proj_evo.clone()),
                person_ids: vec![],
                todo_status: None,
            },
        },
    );

    // 3. Same-day explicit decision supersession on dedicated project (same-day `废止/改为` ordering!)
    let proj_storage = add_node(
        &root,
        "project",
        "苍穹存储引擎专项",
        "高可用分布式存储底座",
        &[],
        None,
        None,
        None,
    );
    let dec_old = add_node(
        &root,
        "decision",
        "苍穹存储引擎存储选型初版",
        "苍穹存储引擎先采用单机存储方案。",
        &[],
        None,
        None,
        Some(&proj_storage),
    );
    let dec_new = add_node(
        &root,
        "decision",
        "苍穹存储引擎存储选型最新决议",
        "苍穹存储引擎存储方案改为多活TiDB集群，废止原单机方案。",
        &[],
        None,
        None,
        Some(&proj_storage),
    );
    add_edge(&root, &dec_old, &proj_storage, "decision");
    add_edge(&root, &dec_new, &proj_storage, "decision");

    // 4. Add 3 additional active domains + 1 noisy 18-doc dump to validate Core Hub diversity on live KbListGraph!
    let noisy_proj = add_node(&root, "project", "临时截图汇总包", "杂项", &[], None, None, None);
    for i in 0..18 {
        let d = add_node(&root, "document", &format!("杂项截图_{i:02}"), "自动归档", &[], None, None, Some(&noisy_proj));
        add_edge(&root, &d, &noisy_proj, "observed_in");
    }
    let mut active_domain_pids = vec![proj_no_conflict.clone(), proj_evo.clone(), proj_storage.clone()];
    for (pname, owner_name, topic_name) in [
        ("青鸾反欺诈升级", "沈清岚", "实时规则引擎"),
        ("盘古指标中台", "何志远", "宽表增量物化"),
        ("苍穹可观测体系", "顾寒川", "链路采样探针"),
    ] {
        let pid = add_node(&root, "project", pname, "活跃核心项目", &[], None, None, None);
        let oid = add_node(&root, "person", owner_name, "项目负责人", &[], None, None, None);
        let tid = add_node(&root, "topic", topic_name, "核心依赖底座", &[], None, None, None);
        add_edge(&root, &oid, &pid, "owner");
        add_edge(&root, &pid, &tid, "depends_on");
        active_domain_pids.push(pid);
    }

    // Run grooming
    let DesktopView::KbGroomRunResult { result: gr } = ask(
        &root,
        DesktopAction::RunKbGrooming {
            deep: false,
            force: true,
        },
    ) else {
        panic!("expected KbGroomRunResult");
    };

    // 180.0万 vs 180万元 MUST NOT trigger a false budget conflict on 北极星合规专项!
    assert!(
        !gr.proposals.iter().any(|p| {
            p.kind == "value_conflict"
                && p.payload["field"] == "budget"
                && p.payload["subject"].as_str().is_some_and(|s| s.contains("北极星"))
        }),
        "180.0万 vs 180万元 must normalize identically without false conflict: {:?}",
        gr.proposals
    );

    // Bilingual owner `Alice Lin` conflict MUST be detected & create `owner` edge upon `accept`!
    let owner_prop = gr
        .proposals
        .iter()
        .find(|p| {
            p.kind == "value_conflict"
                && p.payload["field"] == "owner"
                && p.payload["new_value"].as_str() == Some("Alice Lin")
        })
        .expect("missing bilingual owner conflict for Alice Lin");
    let _ = ask(
        &root,
        DesktopAction::ResolveKbGroomProposal {
            proposal_id: owner_prop.id.clone(),
            action: "accept".into(),
        },
    );

    // Budget escalation `1.8百万` -> `240万元` MUST be detected!
    assert!(
        gr.proposals.iter().any(|p| {
            p.kind == "value_conflict"
                && p.payload["field"] == "budget"
                && p.payload["subject"].as_str().is_some_and(|s| s.contains("星桥全球化专线"))
        }),
        "expected budget conflict 1.8百万 -> 240万元"
    );

    // Same-day explicit supersession MUST be detected (newer_id == dec_new) & create `supersedes` edge!
    let out_prop = gr
        .proposals
        .iter()
        .find(|p| {
            p.kind == "outdated_decision"
                && p.payload["older_id"] == dec_old
                && p.payload["newer_id"] == dec_new
        })
        .expect("missing same-day outdated_decision proposal linking dec_new -> dec_old");
    let _ = ask(
        &root,
        DesktopAction::ResolveKbGroomProposal {
            proposal_id: out_prop.id.clone(),
            action: "supersede".into(),
        },
    );

    // Pull full graph (including archived to confirm `supersedes` & `owner` edges) and rank Core Hubs!
    let DesktopView::KbGraph { snapshot: full_snap } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery {
                archive_mode: KbArchiveMode::All,
                include_unverified: Some(true),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected KbGraph");
    };
    assert!(
        full_snap
            .edges
            .iter()
            .any(|e| e.relation == "owner" && e.from == person_alice && e.to == proj_evo),
        "bilingual owner accept must create owner edge Alice Lin -> 星桥全球化专线"
    );
    assert!(
        full_snap
            .edges
            .iter()
            .any(|e| e.relation == "supersedes" && e.from == dec_new && e.to == dec_old),
        "same-day supersede must create supersedes edge dec_new -> dec_old"
    );

    // Feed live active graph into `rank_core_hubs` and verify ADR-004 diversity & quality!
    let DesktopView::KbGraph { snapshot: active_snap } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery {
                archive_mode: KbArchiveMode::Active,
                include_unverified: Some(true),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected active KbGraph");
    };
    let hub_nodes: Vec<HubNodeInput> = active_snap
        .nodes
        .iter()
        .map(|n| HubNodeInput {
            id: n.id.clone(),
            kind: n.kind.clone(),
            label: n.label.clone(),
            archived: n.archived,
            verified: n.verified,
            evidence_count: n.evidence_count,
            updated_ms: 0,
            is_historical: false,
            tags: n.tags.clone(),
            ..Default::default()
        })
        .collect();
    let hub_edges: Vec<HubEdgeInput> = active_snap
        .edges
        .iter()
        .map(|e| HubEdgeInput {
            from: e.from.clone(),
            to: e.to.clone(),
            relation: e.relation.clone(),
            updated_ms: 0,
            evidence_count: e.count,
            ..Default::default()
        })
        .collect();

    let t0 = Instant::now();
    let intel = rank_core_hubs(&hub_nodes, &hub_edges, &HubRankingConfig::default());
    let hub_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let hub_ids: BTreeSet<&str> = intel.core_hubs.iter().map(|h| h.id.as_str()).collect();
    let active_domain_hits = active_domain_pids
        .iter()
        .filter(|pid| hub_ids.contains(pid.as_str()))
        .count();

    println!(
        "KG_EVO_HUB_BENCH nodes={} edges={} hubs={} active_domains={}/{} coverage={:.3} modularity_q={:.3} cohesion={:.3} latency_ms={:.2}",
        hub_nodes.len(),
        hub_edges.len(),
        intel.core_hubs.len(),
        active_domain_hits,
        active_domain_pids.len(),
        intel.community_coverage,
        intel.modularity_q,
        intel.mean_community_cohesion,
        hub_ms
    );

    assert!(intel.core_hubs.len() <= DEFAULT_MAX_CORE_HUBS);
    assert_eq!(
        active_domain_hits,
        active_domain_pids.len(),
        "every active project domain must survive Core Hub selection without noisy dump starvation"
    );
    assert!(intel.community_coverage >= 0.90);
    assert!(intel.modularity_q >= 0.45);
    assert!(hub_ms < 50.0);
    // Keep unused map import clean by verifying deterministic community map
    let comm_sizes: BTreeMap<usize, usize> = intel
        .communities
        .iter()
        .map(|c| (c.community_id, c.size))
        .collect();
    assert!(comm_sizes.len() >= 4);
}
