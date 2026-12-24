use super::*;
use memoweave_domain::*;
use memoweave_ingestion::{
    DocumentUnit, ParsedUnit, RepresentationExtension, RepresentationView, TextArtifact,
};

fn cfg(explicit: &[&str], kb: &[&str], fuzzy: bool) -> HotwordCorrectorConfig {
    let raw: Vec<String> = explicit.iter().map(|s| (*s).to_owned()).collect();
    let kb_vec: Vec<String> = kb.iter().map(|s| (*s).to_owned()).collect();
    build_config(&raw, kb_vec, true, fuzzy)
}

#[test]
fn parses_aliases_and_registers_targets_as_explicit_hotwords() {
    let raw: Vec<String> = vec![
        " PU4 => Q4 ".into(),
        "林芝威->林知微".into(),
        "灯塔计划".into(),
        "q4".into(),
        " =>空".into(),
    ];
    let (terms, aliases) = parse_hotword_entries(&raw);
    assert_eq!(terms, vec!["Q4", "林知微", "灯塔计划"]);
    assert_eq!(
        aliases,
        vec![
            HotwordAlias { wrong: "PU4".into(), correct: "Q4".into() },
            HotwordAlias { wrong: "林芝威".into(), correct: "林知微".into() },
        ]
    );
}

#[test]
fn corrects_exact_pinyin_homophones_and_polyphonic_chars() {
    let c = cfg(&["林知微", "灯塔计划", "重庆"], &[], false);
    for wrong in ["林芝威", "林芝危", "林芝微"] {
        let input = format!("请{wrong}下午确认一下");
        let res = correct_hotwords(&input, &c);
        assert!(res.changed, "expected change for {wrong}");
        assert_eq!(res.text, "请林知微下午确认一下");
        assert_eq!(res.replacements[0].reason, "exact_pinyin");
        assert_eq!((res.replacements[0].start_char, res.replacements[0].end_char), (1, 4));
    }
    let proj = correct_hotwords("今天评审灯他计划进度", &c);
    assert_eq!(proj.text, "今天评审灯塔计划进度");
    let poly = correct_hotwords("下周去虫情出差", &c);
    assert_eq!(poly.text, "下周去重庆出差");
    let already = correct_hotwords("林知微负责灯塔计划", &c);
    assert!(!already.changed);
    assert!(already.replacements.is_empty());
}

#[test]
fn alias_and_ascii_casing_respect_alphanumeric_boundaries() {
    let c = cfg(&["PU4=>Q4", "MemoWeave", "K8s", "API"], &[], true);
    let r1 = correct_hotwords("把PU4预算发给我，不要动CPU4", &c);
    assert_eq!(r1.text, "把Q4预算发给我，不要动CPU4");
    assert_eq!(r1.replacements.len(), 1);
    assert_eq!(r1.replacements[0].reason, "alias");

    let r2 = correct_hotwords("把q4预算和Q 4目标同步到memoweave与k8s", &c);
    assert_eq!(r2.text, "把Q4预算和Q4目标同步到MemoWeave与K8s");
    assert!(r2.replacements.iter().all(|r| r.reason == "ascii_case"));

    let r3 = correct_hotwords("rapid api development", &c);
    assert_eq!(r3.text, "rapid API development");
}

#[test]
fn fuzzy_pinyin_respects_toggle_and_requires_exact_syllable() {
    let fuzzy_on = cfg(&["张明", "常林"], &[], true);
    let r = correct_hotwords("请张敏跟进", &fuzzy_on);
    assert_eq!(r.text, "请张明跟进");
    assert_eq!(r.replacements[0].reason, "fuzzy_pinyin");

    // Two totally fuzzy syllables (cang/chang + ning/lin) must NOT match for L=2.
    let no_double = correct_hotwords("去仓宁看看", &fuzzy_on);
    assert!(!no_double.changed);

    let fuzzy_off = cfg(&["张明"], &[], false);
    assert!(!correct_hotwords("请张敏跟进", &fuzzy_off).changed);
}

#[test]
fn ambiguity_guard_explicit_priority_stoplist_and_longest_first() {
    let tied = cfg(&["李明", "李铭"], &[], false);
    let r_tie = correct_hotwords("请里名汇报", &tied);
    assert!(!r_tie.changed, "tied exact candidates must stay unchanged");
    assert_eq!(correct_hotwords("请李名汇报", &tied).text, "请李名汇报");
    // Exact identical hotword is never mutated even when homophone exists.
    assert_eq!(correct_hotwords("请李明汇报", &tied).text, "请李明汇报");

    // Explicit beats KB on identical exact-pinyin + exact-char score.
    let exp_wins = cfg(&["李明"], &["李铭"], false);
    assert_eq!(correct_hotwords("请里名汇报", &exp_wins).text, "请李明汇报");

    // Stoplist common words untouched (neither as candidate nor as source window).
    let stop = cfg(&["知到", "知道", "微"], &[], true);
    assert!(!correct_hotwords("我知道这件事，微调一下", &stop).changed);

    // 1-char CJK skipped, longest-match-first beats shorter prefix.
    let lmf = cfg(&["林知", "林知微", "林"], &[], false);
    let r_long = correct_hotwords("联系林芝威处理", &lmf);
    assert_eq!(r_long.text, "联系林知微处理");
    assert_eq!(r_long.replacements.len(), 1);
    assert!(!correct_hotwords("淋雨", &lmf).changed);

    // Disabled config is a strict no-op; SenseVoice tags stay untouched.
    let mut off = cfg(&["林知微", "PU4=>Q4"], &[], true);
    off.enabled = false;
    assert!(!correct_hotwords("林芝威PU4", &off).changed);

    let tagged = cfg(&["ZH", "NEUTRAL", "林知微"], &[], false);
    let r_tag = correct_hotwords("<|zh|><|NEUTRAL|>请林芝威确认", &tagged);
    assert_eq!(r_tag.text, "<|zh|><|NEUTRAL|>请林知微确认");
}

#[test]
fn representation_view_preserves_raw_asr_text_and_is_idempotent() {
    let source = SourceRef {
        device_id: DeviceId::new(),
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let mut view = RepresentationView {
        source: source.clone(),
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        units: vec![ParsedUnit {
            unit: DocumentUnit::TranscriptSegment {
                segment_zero_based: 0,
            },
            text: "请林芝威确认PU4的灯他计划".into(),
            audio_range: None,
        }],
        gaps: vec![],
        audio_layout: None,
        image_layout: None,
        extensions: vec![RepresentationExtension {
            namespace: "WAC.capture".into(),
            schema_version: 1,
            artifact: TextArtifact::Transcript,
            payload: serde_json::json!({"metadata": {"speech": {"status": "complete"}}}),
            dependencies: vec![],
        }],
    };
    let c = cfg(&["林知微", "灯塔计划", "PU4=>Q4"], &[], true);
    assert!(apply_to_representation_view(&mut view, "WAC.capture", &c));
    assert_eq!(view.units[0].text, "请林知微确认Q4的灯塔计划");
    let meta = &view.extensions[0].payload["metadata"];
    assert_eq!(meta["raw_asr_text"], "请林芝威确认PU4的灯他计划");
    assert_eq!(meta["speech"]["status"], "complete");
    let reps = meta["hotword_replacements"].as_array().unwrap();
    assert_eq!(reps.len(), 3);
    assert_eq!(reps[0]["from"], "林芝威");
    assert_eq!(reps[1]["from"], "PU4");
    assert_eq!(reps[2]["from"], "灯他计划");

    // Second application must be a strict no-op (never overwrites raw_asr_text).
    assert!(!apply_to_representation_view(&mut view, "WAC.capture", &c));
    assert_eq!(
        view.extensions[0].payload["metadata"]["raw_asr_text"],
        "请林芝威确认PU4的灯他计划"
    );
    let (raw, extracted) = extract_hotword_provenance(Some(&view));
    assert_eq!(raw.as_deref(), Some("请林芝威确认PU4的灯他计划"));
    assert_eq!(extracted.len(), 3);
    assert_eq!(extracted[0].from, "林芝威");
    assert_eq!(extracted[0].to, "林知微");
}


#[test]
fn edit_hotword_candidates_detect_aliases_extensions_and_skip_noise() {
    let c1 = extract_edit_hotword_candidates("林芝威", "林知微", &[]);
    assert_eq!(c1.len(), 1);
    assert_eq!(c1[0].entry, "林芝威 => 林知微");
    assert_eq!(c1[0].term, "林知微");
    assert_eq!(c1[0].wrong_form.as_deref(), Some("林芝威"));

    let c2 = extract_edit_hotword_candidates("请林芝威负责评审", "请林知微负责评审", &[]);
    assert_eq!(c2.len(), 1);
    assert_eq!(c2[0].entry, "林芝威 => 林知微");

    let c3 = extract_edit_hotword_candidates("星云检索", "星云检索引擎", &[]);
    assert_eq!(c3.len(), 1);
    assert_eq!(c3[0].entry, "星云检索引擎");
    assert_eq!(c3[0].term, "星云检索引擎");
    assert_eq!(c3[0].wrong_form, None);

    // Already in existing hotwords -> skipped
    assert!(extract_edit_hotword_candidates("林芝威", "林知微", &["林芝威 => 林知微".into()]).is_empty());
    assert!(extract_edit_hotword_candidates("星云检索", "星云检索引擎", &["星云检索引擎".into()]).is_empty());

    // Punctuation-only, 1-char, stopword, and numeric edits -> skipped
    assert!(extract_edit_hotword_candidates("林知微，你好", "林知微。你好", &[]).is_empty());
    assert!(extract_edit_hotword_candidates("a", "b", &[]).is_empty());
    assert!(extract_edit_hotword_candidates("的", "得", &[]).is_empty());
    assert!(extract_edit_hotword_candidates("我们", "你们", &[]).is_empty());
    assert!(extract_edit_hotword_candidates("预算180万", "预算200万", &[]).is_empty());
}


#[test]
fn golden_hotword_precision_32_true_positives_and_24_adversarial_false_positive_guards() {
    let explicit = [
        "林知微", "何志远", "陈启航", "周明轩", "苏婉清", "赵子墨",
        "灯塔计划", "星桥项目", "玄武引擎", "星云检索", "青鸾助手", "织记",
        "重庆", "深圳", "杭州", "苏州", "张明", "常林",
        "PU4=>Q4", "P0极->P0级", "卖默=>MemoWeave", "酷伯=>K8s",
        "MemoWeave", "K8s", "API", "SQLCipher", "WebDAV", "MCP", "RAG", "OKR", "OAuth", "Tauri",
    ];
    let kb = ["天枢架构", "凌霄网关", "沈清秋", "陆景深"];
    let c = cfg(&explicit, &kb, true);

    // 32 True-Positive golden cases (exact pinyin, polyphonic, fuzzy pinyin, KB names, aliases, ASCII casing)
    let true_positives: &[(&str, &str)] = &[
        ("请林芝威下午两点参会", "请林知微下午两点参会"),
        ("请林芝危复核方案", "请林知微复核方案"),
        ("通知和志愿更新排期", "通知何志远更新排期"),
        ("让陈起航整理会议纪要", "让陈启航整理会议纪要"),
        ("请周明宣确认预算", "请周明轩确认预算"),
        ("联系苏晚清对接法务", "联系苏婉清对接法务"),
        ("由赵紫墨负责测试验收", "由赵子墨负责测试验收"),
        ("今天评审灯他计划里程碑", "今天评审灯塔计划里程碑"),
        ("同步星巧项目风险清单", "同步星桥项目风险清单"),
        ("压测宣武引擎并发性能", "压测玄武引擎并发性能"),
        ("优化星云捡所召回率", "优化星云检索召回率"),
        ("启动清峦助手回归脚本", "启动青鸾助手回归脚本"),
        ("打开芝记查看今天时间线", "打开织记查看今天时间线"),
        ("下周前往虫情客户现场", "下周前往重庆客户现场"),
        ("本周五飞往深振参加峰会", "本周五飞往深圳参加峰会"),
        ("联系行州研发中心", "联系杭州研发中心"),
        ("走访素州供应链团队", "走访苏州供应链团队"),
        ("请张敏跟进部署细节", "请张明跟进部署细节"),
        ("评审天书架构设计文档", "评审天枢架构设计文档"),
        ("排查灵霄网关超时问题", "排查凌霄网关超时问题"),
        ("请沈青秋审阅季度报告", "请沈清秋审阅季度报告"),
        ("安排陆景申主讲复盘会", "安排陆景深主讲复盘会"),
        ("汇总PU4财务目标", "汇总Q4财务目标"),
        ("标记为P0极紧急缺陷", "标记为P0级紧急缺陷"),
        ("用卖默记录本次纪要", "用MemoWeave记录本次纪要"),
        ("部署到酷伯生产集群", "部署到K8s生产集群"),
        ("将memoweave升级到新版", "将MemoWeave升级到新版"),
        ("检查k8s节点健康状态", "检查K8s节点健康状态"),
        ("发布新的api接口规范", "发布新的API接口规范"),
        ("启用sqlcipher全库加密", "启用SQLCipher全库加密"),
        ("配置webdav与mcp和rag链路", "配置WebDAV与MCP和RAG链路"),
        ("对齐okr与oauth及tauri构建", "对齐OKR与OAuth及Tauri构建"),
    ];
    assert!(true_positives.len() >= 30);
    for (idx, (input, expected)) in true_positives.iter().enumerate() {
        let res = correct_hotwords(input, &c);
        assert!(res.changed, "TP #{idx} expected change for {input:?}");
        assert_eq!(res.text, *expected, "TP #{idx} mismatch for {input:?}");
    }

    // 24 Adversarial False-Positive guards: MUST achieve 100% precision (0 over-corrections!)
    let false_positive_guards: &[&str] = &[
        "今天天气很好，大家按计划推进日常工作",
        "请把CPU4温度监控曲线导出到报表",
        "rapidly changing requirements need careful review",
        "我们已经在本地完成了全部回归检查",
        "我知道这个需求下周二截止，不用急",
        "微调界面间距并保持现有配色不变",
        "去仓宁路买杯咖啡再回办公室",
        "<|zh|><|NEUTRAL|>今天会议到此结束",
        "预算从180万调整到200万元",
        "使用capillary架构分析流量趋势",
        "林知微与何志远已经确认灯塔计划",
        "MemoWeave已通过SQLCipher与WebDAV校验",
        "请检查ragtime音乐播放是否正常",
        "这套okr_backup目录需要保留原样",
        "请确认mcpx工具链版本号",
        "不要修改k8s2测试环境配置",
        "昨天下午讨论了商品定价策略与渠道合作",
        "请帮我预订明天上午十点的会议室",
        "这份合同条款需要法务团队二次核对",
        "系统运行稳定，内存占用处于正常水位",
        "周一早会同步了本周迭代目标与排期",
        "客户端启动耗时明显下降，体验更流畅",
        "用户反馈导出功能清晰直观且无报错",
        "请把原始记录归档到年度资料库中",
    ];
    assert!(false_positive_guards.len() >= 20);
    for (idx, input) in false_positive_guards.iter().enumerate() {
        let res = correct_hotwords(input, &c);
        assert!(
            !res.changed && res.text == *input && res.replacements.is_empty(),
            "FP guard #{idx} over-corrected {input:?} -> {:?} ({:?})",
            res.text,
            res.replacements
        );
    }
}
