//! Unit and end-to-end integration tests for folder organization, temporal fidelity, and batched KG execution.
use super::{scanner::*, temporal::*};
use crate::{
    desktop_root::DesktopRoot,
    kb_store::{StoredKbNode, now_ms},
    native_batch::verbatim_fs_path,
};
use chrono::Datelike;
use memoweave_desktop::{DesktopAction, DesktopCore, DesktopView, IpcRequest, UiError};
use memoweave_domain::RunId;
use std::collections::BTreeMap;
use std::path::Path;

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    #[test]
    fn synthetic_folder_organizer_end_to_end_builds_idempotent_hierarchical_kg_and_filters_noise() {
        let workspace_dir = tempfile::tempdir().unwrap();
        let root_folder = workspace_dir.path().join("部门资料测试");
        std::fs::create_dir_all(root_folder.join("调账专项")).unwrap();
        std::fs::create_dir_all(root_folder.join("会议\\20251120P1调账专项会议")).unwrap();
        std::fs::create_dir_all(root_folder.join("业务运营数据经营分析\\公客新装小于1折分析")).unwrap();
        std::fs::create_dir_all(root_folder.join("业务运营数据经营分析\\月度经营PPT工作流\\__pycache__")).unwrap();
        std::fs::create_dir_all(root_folder.join("公客新装小于1折分析")).unwrap();
        std::fs::create_dir_all(root_folder.join("公务通知")).unwrap();
        std::fs::create_dir_all(root_folder.join("团建活动方案")).unwrap();
        std::fs::create_dir_all(root_folder.join("打标")).unwrap();

        // Real docs
        std::fs::write(root_folder.join("想法汇总.md"), "部门年度规划思路").unwrap();
        std::fs::write(root_folder.join("账务服务专区操作手册.md"), "标准操作流程指南").unwrap();
        std::fs::write(root_folder.join("调账专项\\调账优化方案.md"), "核心调账优化方案").unwrap();
        std::fs::write(root_folder.join("会议\\20251120P1调账专项会议\\会议纪要.md"), "P1调账专项会议纪要").unwrap();
        std::fs::write(root_folder.join("公客新装小于1折分析\\分析报告.md"), "公客新装小于1折分析报告").unwrap();
        std::fs::write(root_folder.join("业务运营数据经营分析\\公客新装小于1折分析\\复盘.md"), "嵌套重复目录复盘").unwrap();
        std::fs::write(root_folder.join("业务运营数据经营分析\\分析报告.md"), "月度经营分析总览").unwrap();
        std::fs::write(root_folder.join("公务通知\\管理办法通知.md"), "公司通信费管理办法").unwrap();
        std::fs::write(root_folder.join("团建活动方案\\团建路线.md"), "周末郊游团建安排").unwrap();
        std::fs::write(root_folder.join("打标\\说明.txt"), "临时打标说明").unwrap();

        // Noise / code workflow subtree (> 10 files, > 60% .py/.pyc)
        for i in 0..12 {
            std::fs::write(
                root_folder.join(format!("业务运营数据经营分析\\月度经营PPT工作流\\mod_{i}.py")),
                "print('hello')",
            )
            .unwrap();
            std::fs::write(
                root_folder.join(format!(
                    "业务运营数据经营分析\\月度经营PPT工作流\\__pycache__\\mod_{i}.cpython-312.pyc"
                )),
                b"\x00\x01\x02\x03",
            )
            .unwrap();
        }
        // Oversized file (> 1 MiB threshold in test)
        std::fs::write(
            root_folder.join("调账专项\\全量明细表.xlsx"),
            vec![b'X'; 1_200_000],
        )
        .unwrap();

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!()
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        // 1. Analyze folder
        let DesktopView::FolderImportPlan { plan } = ask(
            &root,
            DesktopAction::AnalyzeFolderForImport {
                path: root_folder.to_string_lossy().into_owned(),
                large_file_threshold_mb: Some(1),
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportPlan")
        };

        assert_eq!(plan.large_files.len(), 1);
        // 12 `.py` noise files + 1 skipped `__pycache__` noise directory (not recursed into!)
        assert!(plan.noise_files >= 13);
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "noise" && g.canonical_name.contains("已跳过依赖与缓存目录")),
            "expected concise skipped-noise-dir summary group"
        );
        assert!(plan.merged_group_count >= 2);
        assert!(!plan.questions.is_empty());
        for q in &plan.questions {
            assert!(
                q.options.len() >= 2,
                "every clarification question MUST have >= 2 clickable options: {}",
                q.id
            );
        }
        assert!(plan.groups.iter().any(|g| g.category == "project" && g.merged_from.len() >= 2));
        assert!(plan.groups.iter().any(|g| g.category == "knowledge" && g.canonical_name.contains("公务通知")));
        assert!(plan.groups.iter().any(|g| g.category == "unrelated" && g.canonical_name.contains("团建")));
        assert!(plan.groups.iter().any(|g| g.category == "ambiguous"));

        // 2. Execute plan with user choices (index-only large file, exclude noise/unrelated, merge related, route ambiguous to knowledge)
        let mut answers = BTreeMap::new();
        answers.insert("q_large_files".into(), "index_only_large".into());
        answers.insert("q_noise_unrelated".into(), "exclude_all_noise".into());
        answers.insert("q_merge_duplicates".into(), "merge_related".into());
        answers.insert("q_ambiguous_items".into(), "route_to_knowledge".into());
        answers.insert("q_parse_scope".into(), "structure_index_only".into());

        let DesktopView::FolderImportExecuted { result: exec1 } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers: answers.clone(),
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportExecuted")
        };

        assert!(exec1.projects_created >= 3);
        assert!(exec1.knowledge_created >= 2);
        assert!(exec1.documents_linked >= 5);
        assert!(exec1.edges_created >= 8);
        assert_eq!(exec1.indexed_large_files, 1);
        assert!(exec1.skipped_files >= 12);

        let kb = root.kb_store_for_test();
        let nodes1 = kb.list_nodes(false).unwrap();
        let edges1 = kb.list_edges(false).unwrap();
        assert!(nodes1.iter().any(|n| n.kind == "project" && n.title.contains("调账")));
        assert!(nodes1.iter().any(|n| n.kind == "document" && n.tags.iter().any(|t| t == "仅索引")));
        assert!(
            !nodes1.iter().any(|n| n.title.ends_with(".pyc")),
            "zero .pyc files may enter KG"
        );
        assert!(edges1.iter().any(|e| e.relation == "part_of"));
        assert!(edges1.iter().any(|e| e.relation == "belongs_to"));
        assert!(edges1.iter().any(|e| e.relation == "meeting_of"));

        // 3. Idempotency check: re-executing the exact same plan must NOT duplicate nodes or edges!
        let DesktopView::FolderImportExecuted { .. } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportExecuted on re-run")
        };
        let nodes2 = kb.list_nodes(false).unwrap();
        let edges2 = kb.list_edges(false).unwrap();
        assert_eq!(nodes1.len(), nodes2.len(), "re-import must be idempotent for nodes");
        assert_eq!(edges1.len(), edges2.len(), "re-import must be idempotent for edges");
    }

    #[test]
    fn external_work_folder_readonly_triage_benchmark() {
        let Some(raw) = std::env::var_os("MEMOWEAVE_BENCH_FOLDER") else {
            return;
        };
        let real_path = Path::new(&raw);
        if !real_path.is_dir() {
            return;
        }
        let stored = analyze_folder_readonly(real_path, Some(100)).unwrap();
        let plan = &stored.plan;

        println!(
            "FOLDER_BENCH_REAL elapsed_ms={} dirs={} files={} total_gb={:.2} parseable={} noise={} large_100mb={} groups={} merged={} questions={}",
            plan.scan_elapsed_ms,
            plan.total_dirs,
            plan.total_files,
            plan.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
            plan.parseable_files,
            plan.noise_files,
            plan.large_files.len(),
            plan.groups.len(),
            plan.merged_group_count,
            plan.questions.len(),
        );
        for g in &plan.groups {
            if !g.merged_from.is_empty() {
                println!(
                    "  MERGED [{}|{}] {} <- {:?}",
                    g.category, g.importance, g.canonical_name, g.merged_from
                );
            }
        }

        assert!(
            plan.scan_elapsed_ms < 5_000,
            "triage must finish in < 5s, took {} ms",
            plan.scan_elapsed_ms
        );
        assert!(
            plan.large_files.len() >= 6,
            "expected >= 6 >100MB files, got {}",
            plan.large_files.len()
        );
        assert!(
            plan.noise_files >= 1_500,
            "expected >= 1,500 noise/code/data-dump files filtered, got {}",
            plan.noise_files
        );

        let has_merge = |needle: &str| {
            plan.groups.iter().any(|g| {
                !g.merged_from.is_empty()
                    && (g.canonical_name.contains(needle)
                        || g.merged_from.iter().any(|p| p.contains(needle)))
            })
        };
        assert!(has_merge("公客新装小于1折"), "expected merge for 公客新装小于1折分析");
        assert!(has_merge("特殊复机"), "expected merge for 特殊复机");
        assert!(has_merge("调账专项"), "expected merge for 调账专项");
        assert!(has_merge("AI工具分享"), "expected merge for AI工具分享");

        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "knowledge" && g.canonical_name.contains("公务通知")),
            "expected 公务通知 classified as knowledge"
        );
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "knowledge" && g.canonical_name.contains("知识库录入")),
            "expected 知识库录入 classified as knowledge"
        );
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "unrelated" && g.canonical_name.contains("团建")),
            "expected 团建活动方案 classified as unrelated"
        );
        assert!(
            plan.groups
                .iter()
                .any(|g| g.category == "unrelated" && g.canonical_name.eq_ignore_ascii_case("figures")),
            "expected figures classified as unrelated"
        );
        assert!(
            plan.groups.iter().any(|g| g.category == "project"),
            "expected project groups"
        );
        assert!(plan.questions.len() >= 4);
        for q in &plan.questions {
            assert!(
                q.options.len() >= 2,
                "question {} must have >= 2 clickable options",
                q.id
            );
        }
    }

    fn set_file_mtime(path: &Path, year: i32, month: u32, day: u32, hour: u32) {
        let ms = shanghai_date_to_ms(year, month, day, hour).expect("valid shanghai date");
        let st = std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms as u64);
        let f = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        f.set_modified(st).unwrap();
    }

    #[test]
    fn r53_folder_temporal_mtime_march_2026_anchors_kg_timeline_and_recency_retrieval() {
        let workspace_dir = tempfile::tempdir().unwrap();
        let root_folder = workspace_dir.path().join("运营工作归档");
        let mar_dir = root_folder.join("历史专项_调账清理");
        let p90_dir = root_folder.join("历史专项_退费稽核");
        let dec_dir = root_folder.join("活跃专项_织记V2发布");
        std::fs::create_dir_all(&mar_dir).unwrap();
        std::fs::create_dir_all(&p90_dir).unwrap();
        std::fs::create_dir_all(&dec_dir).unwrap();

        // 1. March 2026 project (5 files all modified in March 2026)
        let mar_dates = [(2026, 3, 8), (2026, 3, 14), (2026, 3, 19), (2026, 3, 25), (2026, 3, 28)];
        for (idx, (y, m, d)) in mar_dates.iter().enumerate() {
            let p = mar_dir.join(format!("调账清理方案_{idx}.md"));
            std::fs::write(&p, format!("2026年3月调账清理工作记录 {idx}")).unwrap();
            set_file_mtime(&p, *y, *m, *d, 14);
        }

        // 2. March 2026 project with 1 accidental touch today (4 files in March + 1 today -> still historical via p90!)
        for (idx, d) in [5u32, 11, 18, 24].iter().enumerate() {
            let p = p90_dir.join(format!("退费稽核报告_{idx}.md"));
            std::fs::write(&p, format!("3月退费稽核记录 {idx}")).unwrap();
            set_file_mtime(&p, 2026, 3, *d, 10);
        }
        let touched = p90_dir.join("退费稽核备注.md");
        std::fs::write(&touched, "偶发打开保存的备注").unwrap();

        // 3. Active recent project (3 files modified within last 5 days of current clock)
        let now_local = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
        let recent_dt = now_local - chrono::Duration::days(3);
        for idx in 0..3 {
            let p = dec_dir.join(format!("织记V2发布清单_{idx}.md"));
            std::fs::write(&p, format!("近期织记V2发布冲刺方案 {idx}")).unwrap();
            set_file_mtime(&p, recent_dt.year(), recent_dt.month(), recent_dt.day(), 15);
        }

        // Verify filename explicit-date fallback when copied today
        let now_ts = now_ms();
        let copied_eff = effective_file_work_ms(
            Some(now_ts - 60_000),
            "归档\\2026年3月经营复盘.md",
            "2026年3月经营复盘.md",
            now_ts,
        )
        .expect("explicit filename period must resolve");
        let (cy, cm, _, _, _) = shanghai_ymd_hm(copied_eff).unwrap();
        assert_eq!((cy, cm), (2026, 3));

        // Analyze folder readonly
        let stored = analyze_folder_readonly(&root_folder, Some(100)).unwrap();
        let mar_grp = stored
            .plan
            .groups
            .iter()
            .find(|g| g.canonical_name == "历史专项_调账清理")
            .expect("march group present");
        assert_eq!(mar_grp.dominant_period.as_deref(), Some("2026年3月"));
        assert!(mar_grp.is_historical, "March 2026 folder must be historical");
        let mar_earliest = mar_grp.earliest_modified_ms.expect("earliest_modified_ms");
        let mar_latest = mar_grp.latest_modified_ms.expect("latest_modified_ms");
        assert_eq!(shanghai_ymd_hm(mar_earliest).unwrap().3, "2026-03-08");
        assert_eq!(shanghai_ymd_hm(mar_latest).unwrap().3, "2026-03-28");

        let p90_grp = stored
            .plan
            .groups
            .iter()
            .find(|g| g.canonical_name == "历史专项_退费稽核")
            .expect("p90 march group present");
        assert_eq!(p90_grp.dominant_period.as_deref(), Some("2026年3月"));
        assert!(
            p90_grp.is_historical,
            "1 accidental touch among 5 files must NOT make a March 2026 archive active"
        );

        let dec_grp = stored
            .plan
            .groups
            .iter()
            .find(|g| g.canonical_name == "活跃专项_织记V2发布")
            .expect("recent active group present");
        assert!(!dec_grp.is_historical, "recent folder must be active");
        assert!(
            stored.plan.summary.contains("主要工作时段")
                || stored.plan.summary.contains("历史阶段"),
            "plan summary must describe detected temporal period: {}",
            stored.plan.summary
        );

        // Execute folder import plan via DesktopRoot
        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!()
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        let DesktopView::FolderImportPlan { plan } = ask(
            &root,
            DesktopAction::AnalyzeFolderForImport {
                path: root_folder.to_string_lossy().into_owned(),
                large_file_threshold_mb: Some(100),
            },
        )
        .unwrap()
        else {
            panic!()
        };

        let mut answers = BTreeMap::new();
        answers.insert("q_parse_scope".into(), "structure_index_only".into());
        let DesktopView::FolderImportExecuted { .. } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers: answers.clone(),
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!()
        };

        let kb = root.kb_store_for_test();
        let nodes = kb.list_nodes(false).unwrap();
        let mar_node = nodes
            .iter()
            .find(|n| n.title == "历史专项_调账清理")
            .expect("march project node created");
        assert_eq!(
            shanghai_ymd_hm(mar_node.updated_ms).unwrap().3,
            "2026-03-28",
            "march project updated_ms must anchor to March 2026"
        );
        assert!(mar_node.tags.iter().any(|t| t == "2026-03"));
        assert!(mar_node.tags.iter().any(|t| t == "历史阶段资料"));
        assert!(mar_node.tags.iter().any(|t| t == "历史阶段项目"));
        assert!(!mar_node.tags.iter().any(|t| t == "推进项目"));
        assert!(mar_node.summary.contains("2026年3月") && mar_node.summary.contains("历史阶段"));

        let dec_node = nodes
            .iter()
            .find(|n| n.title == "活跃专项_织记V2发布")
            .expect("recent active project node created");
        assert!(dec_node.tags.iter().any(|t| t == "推进项目"));
        assert!(!dec_node.tags.iter().any(|t| t == "历史阶段资料"));

        // Verify Timeline entries anchored to March 2026 (NOT today!) and idempotent on re-run
        let tl1 = kb.list_timeline_entries(false).unwrap();
        let mar_tl = tl1
            .iter()
            .find(|e| e.title.contains("历史专项_调账清理"))
            .expect("march folder timeline entry must exist");
        assert!(
            mar_tl.occurred_date.starts_with("2026-03-"),
            "march timeline entry must sit on March 2026, got {}",
            mar_tl.occurred_date
        );
        let today_str = crate::kb_context::current_shanghai_date();
        assert_ne!(mar_tl.occurred_date, today_str, "March folder must never pollute Today");

        // Re-execute plan to verify timeline entry idempotency
        let DesktopView::FolderImportExecuted { .. } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!()
        };
        let tl2 = kb.list_timeline_entries(false).unwrap();
        assert_eq!(tl1.len(), tl2.len(), "timeline entries must be idempotent on re-import");

        // Recency query: "近期正在推进哪些工作" MUST return recent active project AND EXCLUDE March 2026 projects!
        let rec_sub = crate::kb_context::query_kb_context(kb, "近期正在推进哪些工作", 2, 10, 24)
            .expect("recency query should return active recent project");
        assert!(
            rec_sub.nodes.iter().any(|n| n.title == "活跃专项_织记V2发布" && n.recency_status.as_deref() == Some("近期活跃")),
            "recent active project missing: {:?}",
            rec_sub.nodes.iter().map(|n| (&n.title, &n.work_date, &n.recency_status)).collect::<Vec<_>>()
        );
        assert!(
            !rec_sub.nodes.iter().any(|n| n.title == "历史专项_调账清理" || n.title == "历史专项_退费稽核"),
            "March 2026 historical projects MUST be excluded from recency query: {:?}",
            rec_sub.nodes.iter().map(|n| (&n.title, &n.work_date, &n.recency_status)).collect::<Vec<_>>()
        );

        // Explicit historical queries MUST still find March 2026 projects!
        for hist_q in ["2026年3月做了什么工作", "3月项目"] {
            let hist_sub = crate::kb_context::query_kb_context(kb, hist_q, 2, 10, 24)
                .unwrap_or_else(|| panic!("historical query '{hist_q}' should return March 2026 projects"));
            assert!(
                hist_sub.nodes.iter().any(|n| {
                    n.title == "历史专项_调账清理"
                        && n.work_date.as_deref().is_some_and(|d| d.starts_with("2026-03-"))
                        && n.recency_status.as_deref() == Some("历史阶段（2026年3月）")
                }),
                "historical query '{hist_q}' missed March 2026 project: {:?}",
                hist_sub.nodes.iter().map(|n| (&n.title, &n.work_date, &n.recency_status)).collect::<Vec<_>>()
            );
        }

        // Verify Retrieval Bridge `/v1/query_kg` and `/v1/search_memory` temporal grounding
        let bridge_cfg = root.build_app_control_retrieval_config();
        let (st_kg, _, kg_rec) = crate::kb_retrieval_bridge::run_query_kg(
            &bridge_cfg,
            r#"{"query":"近期正在推进哪些工作","hops":2,"limit":10}"#.as_bytes(),
            99,
        );
        assert_eq!(st_kg, 200);
        assert_eq!(kg_rec["current_date"].as_str(), Some(today_str.as_str()));
        assert!(
            kg_rec["temporal_guidance"]
                .as_str()
                .is_some_and(|g| g.contains(&today_str) && g.contains("历史导入资料"))
        );
        let kg_nodes = kg_rec["nodes"].as_array().unwrap();
        assert!(kg_nodes.iter().any(|n| n["title"] == "活跃专项_织记V2发布" && n["recency_status"] == "近期活跃"));
        assert!(!kg_nodes.iter().any(|n| n["title"] == "历史专项_调账清理"));

        let (st_mem, _, mem_rec) = crate::kb_retrieval_bridge::run_search_memory(
            &bridge_cfg,
            r#"{"query":"近期正在推进哪些工作","limit":8}"#.as_bytes(),
            99,
        );
        assert_eq!(st_mem, 200);
        assert_eq!(mem_rec["current_date"].as_str(), Some(today_str.as_str()));
        let mem_items = mem_rec["items"].as_array().unwrap();
        assert!(mem_items.iter().any(|i| i["label"].as_str().is_some_and(|l| l.contains("活跃专项_织记V2发布")) && i["recency_status"] == "近期活跃"));
        assert!(!mem_items.iter().any(|i| i["label"].as_str().is_some_and(|l| l.contains("历史专项_调账清理"))));

        // Verify ITEM-1 calm `待整理` backend copy has zero anxiety-inducing wording
        let detail = crate::desktop_audio_processing::AUDIO_PENDING_ORGANIZE_DETAIL;
        assert!(detail.contains("待整理"), "detail must use calm 待整理 wording: {detail}");
        assert!(detail.contains("空闲时自动完成转写与知识归档"), "detail must explain automatic trigger: {detail}");
        assert!(detail.contains("智能梳理"), "detail must mention manual trigger: {detail}");
        assert!(!detail.contains("整理未完成") && !detail.contains("处理未完成"));
    }

    #[test]
    fn r53_recency_query_with_only_historical_nodes_marks_historical_and_warns_guidance() {
        let workspace_dir = tempfile::tempdir().unwrap();
        let root_folder = workspace_dir.path().join("纯历史三月归档");
        let mar_dir = root_folder.join("三月专项_账务核对");
        std::fs::create_dir_all(&mar_dir).unwrap();
        for (idx, d) in [4u32, 12, 20].iter().enumerate() {
            let p = mar_dir.join(format!("核对报告_{idx}.md"));
            std::fs::write(&p, format!("2026年3月账务核对内容 {idx}")).unwrap();
            set_file_mtime(&p, 2026, 3, *d, 11);
        }

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!()
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();
        let DesktopView::FolderImportPlan { plan } = ask(
            &root,
            DesktopAction::AnalyzeFolderForImport {
                path: root_folder.to_string_lossy().into_owned(),
                large_file_threshold_mb: Some(100),
            },
        )
        .unwrap()
        else {
            panic!()
        };
        let mut answers = BTreeMap::new();
        answers.insert("q_parse_scope".into(), "structure_index_only".into());
        let _ = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id,
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap();

        let bridge_cfg = root.build_app_control_retrieval_config();
        let (st, _, resp) = crate::kb_retrieval_bridge::run_query_kg(
            &bridge_cfg,
            r#"{"query":"近期正在推进哪些工作","hops":2,"limit":10}"#.as_bytes(),
            99,
        );
        assert_eq!(st, 200);
        let guidance = resp["temporal_guidance"].as_str().unwrap_or("");
        assert!(
            guidance.contains("未检索到近 35 天内的活跃工作记录") && guidance.contains("切勿将历史导入资料"),
            "historical-only KB must explicitly warn model not to report historical work as recent: {guidance}"
        );
        let nodes = resp["nodes"].as_array().unwrap();
        assert!(!nodes.is_empty());
        assert!(
            nodes
                .iter()
                .all(|n| n["recency_status"].as_str().is_some_and(|s| s.contains("历史阶段"))),
            "all fallback nodes must be explicitly labeled 历史阶段: {nodes:?}"
        );
    }

    #[test]
    fn walk_readonly_skips_noise_dirs_without_recursing_and_enforces_file_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("工程工作区");
        std::fs::create_dir_all(root.join("业务专项")).unwrap();
        std::fs::write(root.join("业务专项\\方案.md"), "核心业务方案").unwrap();

        // Populate multiple known noise directories with nested subdirs and many files.
        for noise_dir in [
            ".venv\\Lib\\site-packages\\pkg",
            "node_modules\\react\\cjs",
            ".git\\objects\\ab",
            "target\\debug\\deps",
            ".cache\\pip\\http",
        ] {
            let full = root.join(noise_dir);
            std::fs::create_dir_all(&full).unwrap();
            for i in 0..20 {
                std::fs::write(full.join(format!("junk_{i}.md")), "noise content").unwrap();
            }
        }

        let stored = analyze_folder_readonly(&root, Some(100)).unwrap();
        assert_eq!(
            stored.files.len(),
            1,
            "noise directories MUST NOT be recursed into: {:?}",
            stored.files.iter().map(|f| &f.rel_path).collect::<Vec<_>>()
        );
        assert_eq!(stored.skipped_noise_dirs, 5);
        assert_eq!(stored.plan.total_files, 1);
        assert_eq!(stored.plan.noise_files, 5);
        assert!(
            stored.plan.summary.contains("直接跳过 5 个工程依赖/缓存目录"),
            "summary should report skipped noise dirs cleanly: {}",
            stored.plan.summary
        );
        assert!(
            stored
                .plan
                .groups
                .iter()
                .any(|g| g.category == "noise" && g.file_count == 5)
        );

        // Enforce hard scanned-file ceiling cleanly without OOM or unbounded growth.
        let cap_root = tmp.path().join("大目录上限测试");
        let sub = cap_root.join("资料集");
        std::fs::create_dir_all(&sub).unwrap();
        for i in 0..40 {
            std::fs::write(sub.join(format!("doc_{i:03}.md")), format!("doc {i}")).unwrap();
        }
        let capped = analyze_folder_readonly_with_cap(&cap_root, Some(100), 15).unwrap();
        assert_eq!(capped.files.len(), 15);
        assert_eq!(capped.plan.total_files, 15);
        assert!(capped.scan_truncated);
        assert!(
            capped.plan.summary.contains("单次扫描上限"),
            "truncated summary should mention cap: {}",
            capped.plan.summary
        );
    }

    #[test]
    fn analyze_folder_readonly_handles_long_windows_paths_without_leaking_verbatim_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("长路径归档");
        let mut deep = root.join("核心专项");
        for i in 0..6 {
            deep.push(format!("层级目录_{i:02}_{}", "x".repeat(38)));
        }
        let deep_file = deep.join("超长路径会议纪要.md");
        assert!(
            deep_file.to_string_lossy().len() > 260,
            "expected >260 char path, got {}",
            deep_file.to_string_lossy().len()
        );
        std::fs::create_dir_all(verbatim_fs_path(&deep)).unwrap();
        std::fs::write(verbatim_fs_path(&deep_file), "超长路径正文内容").unwrap();

        let stored = analyze_folder_readonly(&root, Some(100)).unwrap();
        assert_eq!(stored.files.len(), 1, "deep >260-char file must be discovered");
        assert_eq!(stored.files[0].file_name, "超长路径会议纪要.md");
        assert!(
            !stored.plan.root_path.starts_with(r"\\?\"),
            "root_path must not leak verbatim prefix: {}",
            stored.plan.root_path
        );
        assert!(
            !stored.files[0].abs_path.starts_with(r"\\?\"),
            "abs_path must not leak verbatim prefix: {}",
            stored.files[0].abs_path
        );
    }

    #[test]
    fn extract_explicit_period_ms_rejects_version_suffixes_and_id_numbers_while_keeping_real_periods() {
        let now = shanghai_date_to_ms(2026, 12, 24, 12).unwrap();

        // Version/sequence suffixes with 1-digit numbers after `_` or `.` MUST NOT be treated as dates!
        for non_period in [
            "v2024_1.docx",
            "img_2025_2.png",
            "draft_2024.1.pdf",
            "report_2025_9.md",
            "工单202401.docx",
            "工单_202401.md",
            "单号202503.pdf",
            "单号:202503.pdf",
            "订单-202401.xlsx",
            "发票202503.pdf",
            "编号 202401.docx",
            "单202401.txt",
            "号202503.txt",
            "id202401.md",
            "ID_202401.docx",
            "no.202503.pdf",
            "SN-202503.xlsx",
            "#202401.md",
            "2024-12-99.md",
            "SN-2024-12-001.md",
        ] {
            assert_eq!(
                extract_explicit_period_ms(non_period, now),
                None,
                "expected no historical period for {non_period:?}"
            );
        }

        // Valid periods MUST still resolve accurately!
        for (name, expected_ym) in [
            ("2026年3月经营复盘.md", (2026, 3)),
            ("report_2024_03.docx", (2024, 3)),
            ("report_2024.03.docx", (2024, 3)),
            ("report_2024_03_18.docx", (2024, 3)),
            ("2025-11-20会议纪要.md", (2025, 11)),
            ("2024-3-8纪要.md", (2024, 3)),
            ("202403_月报.xlsx", (2024, 3)),
            ("valid_202401.md", (2024, 1)),
        ] {
            let ms = extract_explicit_period_ms(name, now)
                .unwrap_or_else(|| panic!("expected valid period for {name:?}"));
            let (y, m, _, _, _) = shanghai_ymd_hm(ms).unwrap();
            assert_eq!((y, m), expected_ym, "wrong period for {name:?}");
        }
    }

    #[test]
    fn batched_folder_execution_handles_15_projects_120_docs_idempotently_and_preserves_manual_nodes() {
        let workspace_dir = tempfile::tempdir().unwrap();
        let root_folder = workspace_dir.path().join("大规模项目归档库");
        for p in 0..15usize {
            let pdir = root_folder.join(format!("专项{p:02}交付方案"));
            std::fs::create_dir_all(&pdir).unwrap();
            for d in 0..8usize {
                std::fs::write(
                    pdir.join(format!("文档_{p:02}_{d:02}_分析报告.md")),
                    format!("第 {p} 个项目第 {d} 份核心方案与评审纪要"),
                )
                .unwrap();
            }
        }

        let profile_dir = tempfile::tempdir().unwrap();
        let root = DesktopRoot::open(profile_dir.path(), None).unwrap();
        let DesktopView::MemorySettings { settings } =
            ask(&root, DesktopAction::GetMemorySettings {}).unwrap()
        else {
            panic!();
        };
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: settings.policy_revision,
            },
        )
        .unwrap();

        // Pre-seed a manual project node matching 专项00交付方案 so batched lookup must reuse & preserve it!
        let kb = root.kb_store_for_test();
        let manual_ts = now_ms() - 86_400_000;
        kb.upsert_node(&StoredKbNode {
            id: "manual-proj-00".into(),
            kind: "project".into(),
            title: "专项00交付方案".into(),
            summary: "用户手工维护的核心项目背景".into(),
            tags: vec!["核心重点".into()],
            aliases: vec!["P00".into()],
            project_id: Some("manual-proj-00".into()),
            role: None,
            identity: None,
            verified: true,
            origin: "manual".into(),
            evidence_ids: vec!["ev-manual-1".into()],
            created_ms: manual_ts,
            updated_ms: manual_ts,
            deleted: false,
        })
        .unwrap();

        let DesktopView::FolderImportPlan { plan } = ask(
            &root,
            DesktopAction::AnalyzeFolderForImport {
                path: root_folder.to_string_lossy().into_owned(),
                large_file_threshold_mb: Some(10),
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportPlan");
        };

        let mut answers = BTreeMap::new();
        answers.insert("q_parse_scope".into(), "structure_index_only".into());
        answers.insert("q_large_files".into(), "skip_large".into());
        answers.insert("q_noise_unrelated".into(), "exclude_all_noise".into());
        answers.insert("q_merge_duplicates".into(), "merge_related".into());

        let started = std::time::Instant::now();
        let DesktopView::FolderImportExecuted { result: r1 } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id.clone(),
                answers: answers.clone(),
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!("expected FolderImportExecuted");
        };
        let elapsed_ms = started.elapsed().as_millis();
        assert_eq!(r1.projects_created, 15);
        assert_eq!(r1.documents_linked, 120);
        assert!(r1.edges_created >= 135);

        // Verify manual node was reused (no duplicate project node created!) and preserved manual origin/tags/aliases.
        let manual_after = kb.get_node("manual-proj-00").unwrap().unwrap();
        assert_eq!(manual_after.origin, "manual");
        assert!(manual_after.summary.contains("用户手工维护的核心项目背景"));
        assert!(manual_after.tags.iter().any(|t| t == "核心重点"));
        assert!(manual_after.aliases.iter().any(|a| a == "P00"));
        assert!(manual_after.evidence_ids.iter().any(|e| e == "ev-manual-1"));

        // Re-running execute is strictly idempotent: node count stays identical!
        let node_count_before = kb.list_nodes(false).unwrap().len();
        let edge_count_before = kb.list_edges(false).unwrap().len();
        let DesktopView::FolderImportExecuted { .. } = ask(
            &root,
            DesktopAction::ExecuteFolderImportPlan {
                plan_id: plan.plan_id,
                answers,
                group_overrides: None,
                session_id: None,
            },
        )
        .unwrap()
        else {
            panic!();
        };
        assert_eq!(kb.list_nodes(false).unwrap().len(), node_count_before);
        assert_eq!(kb.list_edges(false).unwrap().len(), edge_count_before);

        // ADR-002 read-only source folder guarantee: all 120 files untouched on disk!
        for p in 0..15usize {
            for d in 0..8usize {
                assert!(
                    root_folder
                        .join(format!("专项{p:02}交付方案\\文档_{p:02}_{d:02}_分析报告.md"))
                        .is_file()
                );
            }
        }
        println!(
            "FOLDER_BATCH_BENCH projects=15 docs=120 nodes={} edges={} elapsed_ms={}",
            node_count_before, edge_count_before, elapsed_ms
        );
    }
