//! Comprehensive tests for Part 16A Knowledge Base CRUD, Smart Curation, Smart Archiving,
//! Data-Integrity Bug Fixes, and Cross-Device Mobile KB Sync Provider.
use super::*;
use crate::desktop_root::kb_curation::{detect_duplicate_groups, extract_doc_business_meta};
use crate::native_batch::FrozenBatch;
use memoweave_ingestion::batch_jobs::{BatchItemResult, BatchItemState, BatchJobs};
use memoweave_lifecycle::retention::{RetentionClass, RetentionRegistration};
use memoweave_memory_graph::{NodeKind, Relation};
use sha2::{Digest, Sha256};

fn ask(root: &DesktopRoot, action: DesktopAction) -> DesktopView {
    let label = format!("{action:?}");
    root.handle(&IpcRequest {
        schema_version: 1,
        request_id: RunId::new(),
        action,
    })
    .unwrap_or_else(|e| panic!("{label} failed: {e:?}"))
}

fn enable_memory(root: &DesktopRoot) -> u64 {
    let DesktopView::MemorySettings { settings } =
        ask(root, DesktopAction::GetMemorySettings {})
    else {
        panic!("expected memory settings");
    };
    let DesktopView::MemorySettings { settings } = ask(
        root,
        DesktopAction::SetMemorySettings {
            enabled: true,
            expected_policy: settings.policy_revision,
        },
    ) else {
        panic!("expected updated memory settings");
    };
    settings.policy_revision
}

fn seed_batch_markdown(root: &DesktopRoot, files: &[(&str, &str)]) -> (RunId, Vec<SourceRef>) {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for (rel_name, body) in files {
        let full = dir.path().join(rel_name);
        if let Some(p) = full.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(&full, body.as_bytes()).unwrap();
        paths.push(full);
    }
    let selection = root
        .stage_selected_batch(FrozenBatch::from_files(&paths).unwrap())
        .unwrap();
    let producer = SourceStore::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let mut snapshot = root.profile.policy().snapshot().unwrap();
    let mut sources = Vec::new();
    let mut resources = Vec::new();
    for _ in 0..files.len() {
        let source = SourceRef {
            device_id: root.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let resource = Resource {
            channel: Channel::File,
            id: format!("root-import-{}", source.stream_id),
        };
        snapshot.grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [resource.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        sources.push(source);
        resources.push(resource);
    }
    root.profile
        .policy()
        .replace_grants(snapshot.epochs.policy, snapshot.grants, "kb-test-batch")
        .unwrap();
    let epochs = root.profile.policy().cache_stamp().unwrap().epochs;
    let at = now();
    let anchor = at.utc.timestamp_millis();
    let unavailable = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let mut parsed_revs = Vec::new();
    for (idx, ((_, body), (source, resource))) in files
        .iter()
        .zip(sources.iter().zip(resources.into_iter()))
        .enumerate()
    {
        let raw = body.as_bytes();
        let record = SourceRecord {
            schema_version: 1,
            source: source.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::ImportedDocument,
            resource,
            display_name: selection.files[idx].name.clone(),
            mime_type: "text/markdown".into(),
            content_sha256: format!("{:x}", Sha256::digest(raw)),
            content_bytes: raw.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Unknown {
                    reason: UnknownTimeReason::NotProvided,
                },
                captured_at: at.clone(),
                received_at: at.clone(),
                recorded_at: at.clone(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                excerpt: unavailable.clone(),
                transcript: unavailable.clone(),
                image: unavailable.clone(),
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        root.profile
            .retention()
            .register_batch(
                vec![
                    RetentionRegistration {
                        key: text_retention_key(source),
                        owner: "ING".into(),
                        class: RetentionClass::WorkText,
                        anchor_ms: anchor,
                        explicit_until_ms: None,
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                    RetentionRegistration {
                        key: binary_retention_key(source),
                        owner: "ING".into(),
                        class: RetentionClass::FixedOriginal,
                        anchor_ms: anchor,
                        explicit_until_ms: Some(anchor + 86_400_000),
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                ],
                epochs.clone(),
            )
            .unwrap();
        let accepted = producer.accept(record, raw).unwrap();
        let parsed = producer
            .publish_representation(
                source,
                &accepted.revision,
                RepresentationView {
                    source: source.clone(),
                    revision: accepted.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: (*body).into(),
                        audio_range: None,
                    }],
                    gaps: vec![],
                    audio_layout: None,
                    image_layout: None,
                    extensions: vec![],
                },
                false,
            )
            .unwrap();
        parsed_revs.push(parsed.revision);
    }
    let q = BatchJobs::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(|_| true),
    );
    let mut batch = q
        .begin(&selection, &sources, ImportPurpose::Background, epochs, anchor)
        .unwrap();
    let item_ids: Vec<_> = batch.items.iter().map(|i| i.id).collect();
    for (item, rev) in item_ids.into_iter().zip(parsed_revs) {
        for (from, to, result) in [
            (BatchItemState::AwaitingBytes, BatchItemState::Queued, None),
            (BatchItemState::Queued, BatchItemState::Running, None),
            (
                BatchItemState::Running,
                BatchItemState::Parsed,
                Some(BatchItemResult {
                    revision: rev,
                    units: 1,
                    gaps: 0,
                    processing_ms: 1,
                    gap_reasons: vec![],
                }),
            ),
        ] {
            q.transition(&batch, item, from, to, result).unwrap();
            batch = q.get(batch.id).unwrap();
        }
    }
    (batch.id, sources)
}

#[test]
fn kb_graph_and_timeline_crud_survive_cold_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (proj_id, person_id, edge_id, entry_id) = {
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        enable_memory(&root);

        // Create Project & Person nodes
        let DesktopView::KbNodeSaved { node: proj } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "project".into(),
                    title: "阿波罗重构".into(),
                    summary: "核心存储与检索重构".into(),
                    tags: vec!["架构".into(), "Q4".into()],
                    aliases: vec!["Apollo".into()],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!("expected created project node");
        };
        let DesktopView::KbNodeSaved { node: person } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "person".into(),
                    title: "林知微".into(),
                    summary: "产品负责人".into(),
                    tags: vec!["核心团队".into()],
                    aliases: vec!["知微".into()],
                    project_id: Some(proj.id.clone()),
                    role: Some("产品负责人".into()),
                    identity: Some("产品经理".into()),
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!("expected created person node");
        };

        // Update node
        let DesktopView::KbNodeSaved { node: updated } = ask(
            &root,
            DesktopAction::KbUpdateNode {
                input: KbUpdateNodeInput {
                    node_id: proj.id.clone(),
                    kind: None,
                    title: Some("阿波罗重构 v2".into()),
                    summary: Some("已升级为 SQLite 知识库架构".into()),
                    tags: Some(vec!["架构".into(), "SQLite".into()]),
                    aliases: None,
                    project_id: None,
                    role: None,
                    identity: None,
                    verified: Some(true),
                },
            },
        ) else {
            panic!("expected updated node");
        };
        assert_eq!(updated.label, "阿波罗重构 v2");

        // Create explicit typed edge + update it
        let DesktopView::KbEdgeSaved { edge } = ask(
            &root,
            DesktopAction::KbCreateEdge {
                input: KbCreateEdgeInput {
                    source_id: person.id.clone(),
                    target_id: proj.id.clone(),
                    relation: Some("participant".into()),
                    relation_label: "主导推进".into(),
                    note: Some("每周二例会同步".into()),
                },
            },
        ) else {
            panic!("expected created edge");
        };

        // Delete & Restore node test
        let DesktopView::KbNodeSaved { node: temp_node } = ask(
            &root,
            DesktopAction::KbCreateNode {
                input: KbCreateNodeInput {
                    kind: "note".into(),
                    title: "临时备忘".into(),
                    summary: "测试删除恢复".into(),
                    tags: vec![],
                    aliases: vec![],
                    project_id: None,
                    role: None,
                    identity: None,
                    evidence_ids: vec![],
                },
            },
        ) else {
            panic!("expected temp node");
        };
        let DesktopView::KbNodeDeleted { result: del_res } = ask(
            &root,
            DesktopAction::KbDeleteNode {
                node_id: temp_node.id.clone(),
            },
        ) else {
            panic!("expected delete result");
        };
        assert!(!del_res.restore_token.is_empty());
        let DesktopView::KbGraph { snapshot: after_del } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!("expected graph");
        };
        assert!(!after_del.nodes.iter().any(|n| n.id == temp_node.id));
        ask(
            &root,
            DesktopAction::KbRestoreNode {
                restore_token: del_res.restore_token,
            },
        );
        let DesktopView::KbGraph { snapshot: after_res } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!("expected graph");
        };
        assert!(after_res.nodes.iter().any(|n| n.id == temp_node.id));

        // Graph search preserves 1-hop connected edges! (GTFUNC-R16-08)
        let DesktopView::KbGraph { snapshot: searched } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery {
                    query: Some("SQLite".into()),
                    ..Default::default()
                },
            },
        ) else {
            panic!("expected search graph");
        };
        assert!(searched.matched_ids.contains(&proj.id));
        assert!(searched.nodes.iter().any(|n| n.id == person.id), "1-hop neighbor preserved");
        assert!(!searched.edges.is_empty(), "1-hop edges must NOT be stripped on search");

        // Timeline CRUD (create, edit, delete, restore, active_dates)
        let DesktopView::KbTimelineEntrySaved { entry } = ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "decision".into(),
                    title: "评审通过知识库 SQLite 方案".into(),
                    body: "全员同意落地增删改查、智能梳理与智能归档。".into(),
                    occurred_date: "2026-12-14".into(),
                    occurred_time: "15:00".into(),
                    tags: vec!["评审".into(), "阿波罗".into()],
                    project_id: Some(proj.id.clone()),
                    person_ids: vec![person.id.clone()],
                    todo_status: None,
                },
            },
        ) else {
            panic!("expected timeline entry");
        };
        let DesktopView::KbTimelineEntryDeleted { result: tl_del } = ask(
            &root,
            DesktopAction::KbDeleteTimelineEntry { entry_id: entry.id },
        ) else {
            panic!("expected timeline deleted");
        };
        ask(
            &root,
            DesktopAction::KbRestoreTimelineEntry {
                restore_token: tl_del.restore_token,
            },
        );
        (proj.id, person.id, edge.id, entry.id)
    };

    // Cold Restart Verification!
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::KbGraph { snapshot } = ask(
        &reopened,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    ) else {
        panic!("expected graph after cold restart");
    };
    assert!(snapshot.nodes.iter().any(|n| n.id == proj_id && n.label == "阿波罗重构 v2"));
    assert!(snapshot.nodes.iter().any(|n| n.id == person_id));
    assert!(snapshot.edges.iter().any(|e| e.id == edge_id || (e.from == person_id && e.to == proj_id)));

    let DesktopView::KbTimeline { snapshot: tl } = ask(
        &reopened,
        DesktopAction::KbQueryTimeline {
            query: KbTimelineQuery {
                month: Some("2026-12".into()),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected timeline after cold restart");
    };
    assert!(tl.items.iter().any(|i| i.id == entry_id));
    assert!(tl.active_dates.contains(&"2026-12-14".to_owned()));
}

#[test]
fn smart_curation_duplicate_merge_archive_and_export_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);

    let doc1 = "---\ndate: 2026-12-10\n---\n# 阿波罗重构架构评审\n所属项目：阿波罗重构\n参会人：林知微、陈星河\n\n## 核心架构\n- **决策 A-01**：采用 SQLite 持久化知识图谱与时间线。\n- [ ] 林知微：本周五前完成知识库原型评审\n";
    let doc2 = "# 旧版迁移2025 结项报告\n日期：2025-11-20\n所属项目：旧版迁移2025\n状态：已结项，建议归档。\n结论：全部旧数据已于 2025 年 11 月迁移完成。\n";
    let meta1 = extract_doc_business_meta("01_阿波罗重构_架构评审.md", doc1);
    assert_eq!(meta1.occurred_date.as_deref(), Some("2026-12-10"));
    assert!(meta1.projects.iter().any(|p| p.contains("阿波罗重构")));
    assert!(!meta1.decisions.is_empty());
    assert!(!meta1.todos.is_empty());

    let meta2 = extract_doc_business_meta("05_旧版迁移2025_结项报告.md", doc2);
    assert_eq!(meta2.occurred_date.as_deref(), Some("2025-11-20"));

    seed_batch_markdown(
        &root,
        &[
            ("fixtures/01_阿波罗重构_架构评审.md", doc1),
            ("fixtures/05_旧版迁移2025_结项报告.md", doc2),
        ],
    );

    // Smart Curate Graph extracts Projects, Decisions, Topics, Todos!
    let DesktopView::KbGraphCurated { result: curated } =
        ask(&root, DesktopAction::KbSmartCurateGraph {})
    else {
        panic!("expected curated graph result");
    };
    assert!(
        curated.created_nodes.iter().any(|n| n.kind == "project" && n.label.contains("阿波罗重构")),
        "must extract project 阿波罗重构"
    );
    assert!(
        curated.created_nodes.iter().any(|n| n.kind == "project" && n.label.contains("旧版迁移2025")),
        "must extract project 旧版迁移2025"
    );
    assert!(
        curated.created_nodes.iter().any(|n| n.kind == "decision"),
        "must extract decision nodes"
    );

    // Duplicate detection & atomic merge (`知微 主持人` + `知微 即林知微` + `林知微`)
    let DesktopView::KbNodeSaved { node: n_main } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(),
                title: "林知微".into(),
                summary: "产品负责人".into(),
                tags: vec!["产品".into()],
                aliases: vec![],
                project_id: None,
                role: Some("负责人".into()),
                identity: None,
                evidence_ids: vec![],
            },
        },
    ) else {
        panic!();
    };
    let DesktopView::KbNodeSaved { node: n_dup1 } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(),
                title: "知微 主持人".into(),
                summary: "周会主持人".into(),
                tags: vec!["周会".into()],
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
    let DesktopView::KbNodeSaved { node: n_dup2 } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "person".into(),
                title: "知微 即林知微".into(),
                summary: "别名记录".into(),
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
    let DesktopView::KbGraph { snapshot: pre_merge } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    ) else {
        panic!();
    };
    let dup_groups = detect_duplicate_groups(&pre_merge.nodes);
    let lin_group = dup_groups
        .iter()
        .find(|g| g.member_ids.contains(&n_main.id))
        .expect("should detect duplicate group for 林知微 / 知微");
    assert_eq!(lin_group.suggested_keep_id, n_main.id);
    assert!(lin_group.member_ids.contains(&n_dup1.id));
    assert!(lin_group.member_ids.contains(&n_dup2.id));

    let DesktopView::KbNodesMerged { result: merged } = ask(
        &root,
        DesktopAction::KbMergeNodes {
            keep_id: n_main.id.clone(),
            merge_ids: vec![n_dup1.id.clone(), n_dup2.id.clone()],
        },
    ) else {
        panic!();
    };
    assert_eq!(merged.kept_node.id, n_main.id);
    assert!(merged.kept_node.aliases.iter().any(|a| a.contains("知微")));

    // Smart Curate Timeline
    let DesktopView::KbTimelineCurated { result: tl_curated } = ask(
        &root,
        DesktopAction::KbSmartCurateTimeline {
            date: Some("2026-12-10".into()),
        },
    ) else {
        panic!();
    };
    assert_eq!(tl_curated.digest_entry.entry_type, "curated_digest");

    // Smart Archiving suggests `旧版迁移2025` & archives/unarchives cleanly!
    let DesktopView::KbArchiveSuggestions { suggestions } =
        ask(&root, DesktopAction::KbSuggestSmartArchive {})
    else {
        panic!();
    };
    let old_proj = suggestions
        .iter()
        .find(|s| s.target_kind == "node" && s.title.contains("旧版迁移2025"))
        .expect("must recommend archiving 旧版迁移2025");
    ask(
        &root,
        DesktopAction::KbApplySmartArchive {
            targets: vec![KbArchiveTarget {
                target_kind: old_proj.target_kind.clone(),
                target_id: old_proj.target_id.clone(),
            }],
            archive_bucket: None,
            archive_reason: None,
        },
    );
    let DesktopView::KbGraph { snapshot: active_g } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery {
                archive_mode: KbArchiveMode::Active,
                ..Default::default()
            },
        },
    ) else {
        panic!();
    };
    assert!(!active_g.nodes.iter().any(|n| n.id == old_proj.target_id));
    let DesktopView::KbGraph { snapshot: archived_g } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery {
                archive_mode: KbArchiveMode::Archived,
                ..Default::default()
            },
        },
    ) else {
        panic!();
    };
    assert!(archived_g.nodes.iter().any(|n| n.id == old_proj.target_id));
    ask(
        &root,
        DesktopAction::KbUnarchiveItems {
            targets: vec![KbArchiveTarget {
                target_kind: old_proj.target_kind.clone(),
                target_id: old_proj.target_id.clone(),
            }],
        },
    );
    let DesktopView::KbGraph { snapshot: restored_g } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery {
                archive_mode: KbArchiveMode::Active,
                ..Default::default()
            },
        },
    ) else {
        panic!();
    };
    assert!(restored_g.nodes.iter().any(|n| n.id == old_proj.target_id));

    // Knowledge Export (Markdown + JSON)
    let export_dir = tempfile::tempdir().unwrap();
    let DesktopView::KbExported { result: md_exp } = ask(
        &root,
        DesktopAction::KbExportKnowledge {
            scope: "all".into(),
            format: "markdown".into(),
            archive_mode: KbArchiveMode::All,
            project_id: None,
            target_path: Some(export_dir.path().to_string_lossy().into_owned()),
        },
    ) else {
        panic!();
    };
    assert!(md_exp.content.contains("织记知识库导出简报"));
    assert!(md_exp.saved_path.as_deref().is_some_and(|p| std::path::Path::new(p).exists()));
    let DesktopView::KbExported { result: json_exp } = ask(
        &root,
        DesktopAction::KbExportKnowledge {
            scope: "all".into(),
            format: "json".into(),
            archive_mode: KbArchiveMode::All,
            project_id: None,
            target_path: None,
        },
    ) else {
        panic!();
    };
    let parsed: serde_json::Value = serde_json::from_str(&json_exp.content).unwrap();
    assert_eq!(parsed["schema_version"], 1);
}

#[test]
fn data_integrity_fixes_edge_evidence_owner_merge_report_pollution_and_mobile_memo() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let _ = enable_memory(&root);

    let doc_a = "日期：2026-12-15\n姓名：林知微；身份：产品负责人；项目角色：项目发起人\n姓名：陈星河；身份：架构师\n阿波罗重构架构评审，决策 A-01：采用本地 SQLite。";
    let doc_b = "日期：2026-12-15\n姓名：林知微；项目角色：评审人\n补充说明：与陈星河确认 SQLite 方案。";
    let (batch_id, _sources) = seed_batch_markdown(
        &root,
        &[
            ("fixtures/01_阿波罗重构.md", doc_a),
            ("fixtures/02_补充记录.md", doc_b),
        ],
    );
    let policy_rev = root.profile.policy().cache_stamp().unwrap().epochs.policy;

    // 0. GTUI-R16-03 & GTUI-R16-08: Import batch has discriminative title & accurate completion status!
    let batch_event_id = EntityId::try_from(batch_id.as_uuid()).unwrap();
    let DesktopView::EventDetail { detail: batch_detail } = ask(
        &root,
        DesktopAction::EventDetail {
            event_id: batch_event_id,
        },
    ) else {
        panic!("expected batch event detail");
    };
    assert!(
        !batch_detail.extent.contains("处理中 2 份"),
        "GTUI-R16-08: completed batch must NOT claim 处理中 2 份: {}",
        batch_detail.extent
    );
    let today_now = chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d")
        .to_string();
    let DesktopView::Timeline { items: initial_tl, .. } = ask(
        &root,
        DesktopAction::TimelinePage {
            date: today_now,
            cursor: None,
        },
    ) else {
        panic!("expected timeline");
    };
    let batch_tl_item = initial_tl
        .iter()
        .find(|i| i.id == batch_event_id)
        .expect("batch event should appear in timeline");
    assert_ne!(
        batch_tl_item.title, "发起资料导入",
        "GTUI-R16-03: batch title must be discriminative"
    );

    // 1. Confirm person `林知微` (GTFUNC-R16-11) & verify ReadGraphNode preserves 来源依据 AND ReadGraphEdge works! (GTFUNC-R16-06)
    ask(
        &root,
        DesktopAction::ConfirmPersonCandidate {
            name: "林知微".into(),
            identity: Some("产品负责人".into()),
            project_role: Some("主导人".into()),
            aliases: vec!["知微".into()],
            expected_policy: Some(policy_rev),
        },
    );
    let DesktopView::MemoryGraph { graph } = ask(
        &root,
        DesktopAction::GetMemoryGraph {
            event: None,
            after: None,
        },
    ) else {
        panic!();
    };
    let lin_node = graph
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Person && n.label == "林知微")
        .expect("confirmed person 林知微 must be in graph");
    let DesktopView::GraphNodeDetail { detail: node_detail } = ask(
        &root,
        DesktopAction::ReadGraphNode {
            event: None,
            after: None,
            node: lin_node.id.clone(),
            focus: None,
        },
    ) else {
        panic!();
    };
    assert!(
        !node_detail.sources.is_empty(),
        "GTFUNC-R16-11: verified person MUST preserve 来源依据!"
    );

    // Click `依据` on BOTH confirmed person's event edge AND document edge (GTFUNC-R16-06)
    let lin_edges: Vec<_> = graph
        .edges
        .iter()
        .filter(|e| e.from == lin_node.id && e.relation == Relation::MentionedIn)
        .collect();
    assert!(!lin_edges.is_empty());
    // Also verify deduplication: at most 1 MentionedIn edge per (from, to)!
    let unique_targets: std::collections::BTreeSet<_> = lin_edges.iter().map(|e| &e.to).collect();
    assert_eq!(unique_targets.len(), lin_edges.len(), "GTFUNC-R16-11: no duplicate direct relations");
    for edge in lin_edges {
        let DesktopView::GraphEdgeDetail { detail } = ask(
            &root,
            DesktopAction::ReadGraphEdge {
                event: None,
                after: None,
                focus: None,
                edge: edge.clone(),
            },
        ) else {
            panic!("GTFUNC-R16-06: ReadGraphEdge must succeed for confirmed person edge {edge:?}");
        };
        assert!(!detail.sources.is_empty(), "edge evidence must return genuine sources");
    }

    // 2. Set owner profile to `林知微` -> MUST NOT create duplicate `林知微 (本人档案)`! (GTFUNC-R16-02)
    let DesktopView::OwnerProfile { profile } = ask(&root, DesktopAction::GetOwnerProfile {}) else {
        panic!();
    };
    ask(
        &root,
        DesktopAction::SetOwnerProfile {
            display_name: "林知微".into(),
            expected_revision: profile.revision,
            expected_policy: profile.policy_revision,
        },
    );
    let DesktopView::PersonDirectory { items: people, .. } = ask(
        &root,
        DesktopAction::ListPeople {
            event: None,
            after: None,
            query: "林知微".into(),
        },
    ) else {
        panic!();
    };
    let lin_count = people.iter().filter(|p| p.name == "林知微").count();
    assert_eq!(lin_count, 1, "GTFUNC-R16-02: owner nickname must bind existing person without duplicate!");

    // 3. Report generation MUST NOT pollute Graph with fake `观察 原话与窗口观察` or duplicate `事件` nodes (GTFUNC-R16-07)
    // AND header candidate_count matches total verified records + Delete/Archive report works (GTFUNC-R16-14)!
    let before_graph_count = graph.nodes.len();
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d")
        .to_string();
    let month_start = format!("{}-01", &today[..7]);
    let report_policy_rev = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::WorkReport { report } = ask(
        &root,
        DesktopAction::CreateScopedWorkReport {
            start: month_start,
            end: today.clone(),
            project: None,
            expected_policy: report_policy_rev,
        },
    ) else {
        panic!("expected work report");
    };
    if let Some(cov) = &report.coverage {
        assert!(
            cov.candidate_count >= cov.unknown_occurrence_count,
            "GTFUNC-R16-14: header verified count must include unknown_occurrence records matching body"
        );
    }
    let DesktopView::MemoryGraph { graph: post_report_graph } = ask(
        &root,
        DesktopAction::GetMemoryGraph {
            event: None,
            after: None,
        },
    ) else {
        panic!();
    };
    assert!(
        !post_report_graph
            .nodes
            .iter()
            .any(|n| n.kind == NodeKind::Observation && n.label == "原话与窗口观察"),
        "GTFUNC-R16-07: report generation must NEVER inject fake 观察 原话与窗口观察 nodes!"
    );
    assert_eq!(
        post_report_graph.nodes.len(),
        before_graph_count,
        "GTFUNC-R16-07: report generation must NOT inflate graph node count!"
    );
    // Archive & Delete report
    let report_id = report.body.entity_id;
    ask(
        &root,
        DesktopAction::ArchiveWorkReport {
            report: report_id,
            archived: true,
        },
    );
    let DesktopView::WorkReports { reports, .. } =
        ask(&root, DesktopAction::ListWorkReports { after: None })
    else {
        panic!();
    };
    assert!(reports.iter().any(|r| r.id == report_id && r.archived));
    ask(&root, DesktopAction::DeleteWorkReport { report: report_id });
    let DesktopView::WorkReports { reports: after_del, .. } =
        ask(&root, DesktopAction::ListWorkReports { after: None })
    else {
        panic!();
    };
    assert!(!after_del.iter().any(|r| r.id == report_id));

    // 4. Mobile synced memo appears on Desktop Timeline AND Ctrl+K LocateEvent + EventDetail succeed! (GTFUNC-R16-09)
    let memo_id = root
        .kb
        .upsert_mobile_memo(
            "mobile-test-r16",
            "[手机] R16_Mobile_Note_Apollo_Sync_Check",
            "R16_Mobile_Note_Apollo_Sync_Check 同步验证内容",
            Some(&today),
            chrono::Utc::now().timestamp_millis(),
        )
        .unwrap();
    let DesktopView::Timeline { items: tl_items, .. } = ask(
        &root,
        DesktopAction::TimelinePage {
            date: today.clone(),
            cursor: None,
        },
    ) else {
        panic!();
    };
    assert!(
        tl_items.iter().any(|it| it.id == memo_id),
        "GTFUNC-R16-09: mobile synced memo must be visible on Desktop Timeline!"
    );
    let DesktopView::QuickSearchResults { results: qs } = ask(
        &root,
        DesktopAction::QuickSearch {
            query: "R16_Mobile_Note".into(),
            limit: Some(10),
        },
    ) else {
        panic!();
    };
    let hit = qs
        .events
        .iter()
        .find(|e| e.id == memo_id)
        .expect("mobile memo must be returned with its REAL persisted EntityId in Ctrl+K!");
    let DesktopView::Located { date: loc_date, .. } = ask(
        &root,
        DesktopAction::LocateEvent { event_id: hit.id },
    ) else {
        panic!("GTFUNC-R16-09: LocateEvent on mobile memo must succeed!");
    };
    assert_eq!(loc_date, today);
    let DesktopView::EventDetail { detail: memo_detail } = ask(
        &root,
        DesktopAction::EventDetail { event_id: hit.id },
    ) else {
        panic!("GTFUNC-R16-09: EventDetail on mobile memo must succeed!");
    };
    assert!(memo_detail.extent.contains("R16_Mobile_Note"));

    // 5. Ctrl+K returns Graph Entities (`entities`)! (GTFUNC-R16-13)
    let DesktopView::QuickSearchResults { results: entity_qs } = ask(
        &root,
        DesktopAction::QuickSearch {
            query: "林知微".into(),
            limit: Some(10),
        },
    ) else {
        panic!();
    };
    assert!(
        entity_qs
            .entities
            .iter()
            .any(|e| e.label == "林知微" && e.target_view == "graph"),
        "GTFUNC-R16-13: Ctrl+K must include Knowledge Graph entities!"
    );

    // 6. Mobile Companion Provider `kb_query` / `kb_mutate` / `profile_id`!
    let companion = mobile_companion::provider(Arc::downgrade(&root));
    let prof_id = companion.profile_id().expect("profile_id must be present");
    assert!(!prof_id.is_empty());
    let (ok, new_id, _, snap) = companion
        .kb_mutate(
            DeviceId::new(),
            "create_timeline_entry",
            &serde_json::json!({
                "entry_type": "note",
                "title": "来自手机端的新增笔记",
                "body": "局域网同步写入桌面端知识库",
                "occurred_date": today,
                "occurred_time": "17:00"
            })
            .to_string(),
        )
        .unwrap();
    assert!(ok);
    assert!(new_id.is_some());
    let snap = snap.unwrap();
    assert_eq!(snap.profile_id, prof_id);
    assert!(snap.timeline_entries.iter().any(|t| t.title.contains("来自手机端的新增笔记")));
}

#[test]
fn round17_ghost_people_curation_archive_precision_uuid_resolution_and_mobile_memo_dedupe() {
    let dir = tempfile::tempdir().unwrap();
    let lin_node_id = {
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        let _ = enable_memory(&root);

        let active_doc = "---\ndate: 2026-12-14\n---\n# 织记知识库产品需求\n所属项目：Q4商业化 & 织记知识库\n姓名：林知微；身份：产品负责人；项目角色：产品负责人\n姓名：苏婉清；项目角色：商业化负责人\n姓名：知微；项目角色：主持人\n姓名：知微；项目角色：即林知微\n\n## 项目摘要\n我们计划对已完成项目提供一键建议归档功能，保持活跃视图清爽。\n\n## 背景与目标\n提升跨端体验。\n\n## 核心功能规划\n- 知识图谱与时间线双向同步。\n\n## 历史遗留结论\n- 已完成前期调研，2026年Q4持续推进中。\n";
        let old_doc = "# 旧版迁移2025 结项报告\n日期：2025-11-20\n所属项目：旧版迁移2025\n状态：已结项，建议归档。\n结论：2025年旧系统数据已完成迁移。\n";

        // 1. GTFUNC-R17-08: Curation metadata rejects boilerplate headings & splits compound projects!
        let meta = extract_doc_business_meta("02_织记知识库_产品需求.md", active_doc);
        assert!(meta.projects.iter().any(|p| p == "Q4商业化"), "must split Q4商业化: {:?}", meta.projects);
        assert!(meta.projects.iter().any(|p| p == "织记知识库"), "must split 织记知识库: {:?}", meta.projects);
        assert!(
            !meta.projects.iter().any(|p| p.contains('&') || p == "项目摘要"),
            "must NOT emit compound project or 项目摘要: {:?}",
            meta.projects
        );
        for bad in ["项目摘要", "背景与目标", "核心功能规划", "历史遗留结论"] {
            assert!(
                !meta.topics.iter().any(|t| t == bad),
                "must NOT extract boilerplate heading {bad} as topic: {:?}",
                meta.topics
            );
        }

        seed_batch_markdown(
            &root,
            &[
                ("fixtures/02_织记知识库_产品需求.md", active_doc),
                ("fixtures/05_旧版迁移2025_结项报告.md", old_doc),
            ],
        );
        let policy_rev = root.profile.policy().cache_stamp().unwrap().epochs.policy;

        // Confirm 林知微, curate graph, and merge 苏婉清 & 知微 -> 林知微
        ask(
            &root,
            DesktopAction::ConfirmPersonCandidate {
                name: "林知微".into(),
                identity: Some("产品负责人".into()),
                project_role: Some("知识库产品负责人".into()),
                aliases: vec![],
                expected_policy: Some(policy_rev),
            },
        );
        ask(&root, DesktopAction::KbSmartCurateGraph {});

        let DesktopView::KbGraph { snapshot: g_before } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        let lin_node = g_before
            .nodes
            .iter()
            .find(|n| n.kind == "person" && n.label == "林知微")
            .expect("林知微 must exist");
        let merge_targets: Vec<String> = g_before
            .nodes
            .iter()
            .filter(|n| n.kind == "person" && (n.label.contains("苏婉清") || n.label.contains("知微")) && n.id != lin_node.id)
            .map(|n| n.id.clone())
            .collect();
        assert!(!merge_targets.is_empty(), "should find 苏婉清/知微 to merge");
        ask(
            &root,
            DesktopAction::KbMergeNodes {
                keep_id: lin_node.id.clone(),
                merge_ids: merge_targets,
            },
        );

        // 2. GTFUNC-R17-02: Merged ghost people excluded from BOTH PersonDirectory AND Graph, aliases preserved!
        let DesktopView::PersonDirectory { items: people, .. } = ask(
            &root,
            DesktopAction::ListPeople {
                event: None,
                after: None,
                query: String::new(),
            },
        ) else {
            panic!();
        };
        assert!(
            !people.iter().any(|p| p.name == "苏婉清" || p.name == "知微"),
            "merged ghosts must NOT remain in PersonDirectory: {:?}",
            people.iter().map(|p| &p.name).collect::<Vec<_>>()
        );
        let lin_dir = people
            .iter()
            .find(|p| p.name == "林知微")
            .expect("林知微 must be in PersonDirectory");
        assert!(
            lin_dir.addresses.iter().any(|a| a.contains("苏婉清"))
                && lin_dir.addresses.iter().any(|a| a.contains("知微")),
            "林知微 称呼 must display merged aliases: {:?}",
            lin_dir.addresses
        );
        let DesktopView::KbGraph { snapshot: g_after } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        assert!(
            !g_after.nodes.iter().any(|n| n.kind == "person" && (n.label == "苏婉清" || n.label.starts_with("知微"))),
            "merged ghosts must NOT resurrect in KbListGraph!"
        );

        // 3. GTFUNC-R17-03: Timeline person_labels & facet dropdown NEVER leak raw entity:/person-mention: UUIDs!
        let today = chrono::Utc::now()
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d")
            .to_string();
        ask(
            &root,
            DesktopAction::KbCreateTimelineEntry {
                input: KbCreateTimelineEntryInput {
                    entry_type: "decision".into(),
                    title: "R17_架构评审结论".into(),
                    body: "验证人物名称解析".into(),
                    occurred_date: today.clone(),
                    occurred_time: "11:00".into(),
                    tags: vec!["R17".into()],
                    project_id: None,
                    person_ids: vec![lin_node.id.clone()],
                    todo_status: None,
                },
            },
        );
        let DesktopView::KbTimeline { snapshot: tl_snap } = ask(
            &root,
            DesktopAction::KbQueryTimeline {
                query: KbTimelineQuery::default(),
            },
        ) else {
            panic!();
        };
        let created_tl = tl_snap
            .items
            .iter()
            .find(|e| e.title == "R17_架构评审结论")
            .expect("created timeline entry");
        assert_eq!(created_tl.person_labels, vec!["林知微".to_owned()]);
        assert!(
            tl_snap.people.iter().any(|p| p.label == "林知微"),
            "timeline people facet must resolve 林知微: {:?}",
            tl_snap.people
        );
        assert!(
            tl_snap
                .people
                .iter()
                .all(|p| !p.label.starts_with("entity:") && !p.label.starts_with("person-mention:")),
            "timeline people dropdown must NEVER leak raw UUIDs: {:?}",
            tl_snap.people
        );

        // 4. GTFUNC-R17-06: Smart Archive precision + Mobile read-only preview & selective apply!
        let DesktopView::KbArchiveSuggestions { suggestions } =
            ask(&root, DesktopAction::KbSuggestSmartArchive {})
        else {
            panic!();
        };
        assert!(
            suggestions.iter().any(|s| s.title.contains("旧版迁移2025")),
            "2025 historical project/doc MUST be suggested: {:?}",
            suggestions
        );
        assert!(
            !suggestions.iter().any(|s| s.title.contains("产品需求") || s.title.contains("织记知识库")),
            "active 2026 doc mentioning 已完成/建议归档 in prose MUST NOT be falsely suggested: {:?}",
            suggestions
        );
        let companion = mobile_companion::provider(Arc::downgrade(&root));
        let (ok, cand_json, _, preview_snap) = companion
            .kb_mutate(DeviceId::new(), "suggest_smart_archive", "{}")
            .unwrap();
        assert!(ok);
        assert!(preview_snap.is_none(), "suggest_smart_archive must be read-only with snapshot=None");
        let parsed_cands: Vec<serde_json::Value> =
            serde_json::from_str(&cand_json.expect("candidates json")).unwrap();
        assert!(!parsed_cands.is_empty());
        let first_id = parsed_cands[0]["id"].as_str().unwrap().to_owned();
        // Verify ZERO rows were mutated by preview!
        let DesktopView::KbGraph { snapshot: g_pre_apply } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery {
                    archive_mode: KbArchiveMode::Archived,
                    ..Default::default()
                },
            },
        ) else {
            panic!();
        };
        assert_eq!(g_pre_apply.total_archived_nodes, 0, "preview op must mutate ZERO rows");
        // Apply selective ID
        let (ok_apply, _, _, applied_snap) = companion
            .kb_mutate(
                DeviceId::new(),
                "apply_smart_archive",
                &serde_json::json!({ "ids": [first_id] }).to_string(),
            )
            .unwrap();
        assert!(ok_apply);
        assert!(applied_snap.is_some());

        // 5. GTFUNC-R17-04: 1 Mobile memo produces STRICTLY 1 untruncated Timeline card even after Ctrl+K!
        let _ = companion
            .chat(
                DeviceId::new(),
                "r17-mobile-sess",
                "R17_Mobile_Memo_Apollo_Check",
                None,
            )
            .unwrap();
        // Trigger Ctrl+K QuickSearch which previously backfilled a 2nd truncated duplicate!
        ask(
            &root,
            DesktopAction::QuickSearch {
                query: "R17_Mobile_Memo_Apollo_Check".into(),
                limit: Some(10),
            },
        );
        let DesktopView::KbTimeline { snapshot: tl_mobile } = ask(
            &root,
            DesktopAction::KbQueryTimeline {
                query: KbTimelineQuery::default(),
            },
        ) else {
            panic!();
        };
        let mobile_matches: Vec<_> = tl_mobile
            .items
            .iter()
            .filter(|i| i.title.contains("R17_Mobile_Memo_Apollo") || i.body.contains("R17_Mobile_Memo_Apollo_Check"))
            .collect();
        assert_eq!(
            mobile_matches.len(),
            1,
            "1 mobile memo MUST produce strictly 1 Desktop timeline card (found {}): {:?}",
            mobile_matches.len(),
            mobile_matches.iter().map(|m| &m.title).collect::<Vec<_>>()
        );
        assert!(mobile_matches[0].title.contains("R17_Mobile_Memo_Apollo_Check"));
        let mobile_snap = companion
            .kb_query(DeviceId::new(), None, None, None, None)
            .unwrap();
        let snap_mobile_matches: Vec<_> = mobile_snap
            .timeline_entries
            .iter()
            .filter(|i| i.title.contains("R17_Mobile_Memo_Apollo") || i.body.contains("R17_Mobile_Memo_Apollo_Check"))
            .collect();
        assert_eq!(snap_mobile_matches.len(), 1, "MobileKbSnapshot must ALSO contain strictly 1 memo card");

        lin_node.id.clone()
    };

    // Cold Restart Verification for Ghost People Suppression!
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::PersonDirectory { items: people_cold, .. } = ask(
        &reopened,
        DesktopAction::ListPeople {
            event: None,
            after: None,
            query: String::new(),
        },
    ) else {
        panic!();
    };
    assert!(!people_cold.iter().any(|p| p.name == "苏婉清" || p.name == "知微"));
    let lin_cold = people_cold.iter().find(|p| p.node == lin_node_id).expect("林知微 survives cold restart");
    assert!(lin_cold.addresses.iter().any(|a| a.contains("知微")));
}

#[test]
fn gtfunc_r17_02_merged_source_before_keep_id_never_overwrites_canonical_label() {
    use std::collections::BTreeMap;

    // 1. Direct deterministic regression test: merged-away sources (`苏婉清`, `知微`) arrive BEFORE surviving `keep_id` (`林知微`)
    let keep_id = "entity:11111111-1111-1111-1111-111111111111";
    let mut nodes_map: BTreeMap<String, KbGraphNode> = BTreeMap::new();
    crate::desktop_root::kb_graph_ops::fold_system_graph_node(
        &mut nodes_map,
        keep_id.into(),
        "person-mention:苏婉清",
        "person",
        "苏婉清".into(),
        vec!["婉清".into()],
        None,
        None,
        false,
        None,
        None,
        None,
        "unconfirmed".into(),
    );
    crate::desktop_root::kb_graph_ops::fold_system_graph_node(
        &mut nodes_map,
        keep_id.into(),
        "person-mention:知微",
        "person",
        "知微".into(),
        vec![],
        None,
        None,
        false,
        None,
        None,
        None,
        "unconfirmed".into(),
    );
    // Surviving canonical node arrives LAST in graph.nodes iteration
    crate::desktop_root::kb_graph_ops::fold_system_graph_node(
        &mut nodes_map,
        keep_id.into(),
        keep_id,
        "person",
        "林知微".into(),
        vec![],
        Some("架构师".into()),
        Some("核心研发".into()),
        true,
        None,
        None,
        None,
        "user_confirmed".into(),
    );
    let kept = nodes_map.get(keep_id).expect("canonical keep node must exist");
    assert_eq!(
        kept.label, "林知微",
        "surviving keep_id MUST restore its canonical label when merged sources iterated first"
    );
    assert!(
        kept.aliases.iter().any(|a| a == "苏婉清")
            && kept.aliases.iter().any(|a| a == "知微")
            && kept.aliases.iter().any(|a| a == "婉清"),
        "merged source names & aliases MUST be preserved in aliases: {:?}",
        kept.aliases
    );
    assert!(
        !kept.aliases.iter().any(|a| a == "林知微"),
        "canonical label must NOT be duplicated in aliases: {:?}",
        kept.aliases
    );
    assert_eq!(kept.role.as_deref(), Some("架构师"));
    assert_eq!(kept.identity.as_deref(), Some("核心研发"));
    assert!(kept.verified);

    // 2. End-to-end DesktopRoot sequential merges (`知微 -> 林知微` then `苏婉清 -> 林知微`) + cold restart
    let dir = tempfile::tempdir().unwrap();
    let keep_node_id = {
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        enable_memory(&root);
        seed_batch_markdown(
            &root,
            &[(
                "r18_merge_order.md",
                "# 项目：阿波罗重构\n日期：2026-12-16\n所属项目：阿波罗重构\n姓名：林知微；身份：产品负责人；项目角色：产品负责人\n姓名：苏婉清；项目角色：商业化负责人\n姓名：知微；项目角色：主持人\n姓名：知微；项目角色：即林知微\n",
            )],
        );
        let policy_rev = root.profile.policy().cache_stamp().unwrap().epochs.policy;
        ask(
            &root,
            DesktopAction::ConfirmPersonCandidate {
                name: "林知微".into(),
                identity: Some("产品负责人".into()),
                project_role: Some("知识库产品负责人".into()),
                aliases: vec![],
                expected_policy: Some(policy_rev),
            },
        );
        ask(&root, DesktopAction::KbSmartCurateGraph {});
        let DesktopView::KbGraph { snapshot: g0 } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        let lin_id = g0
            .nodes
            .iter()
            .find(|n| n.kind == "person" && n.label == "林知微")
            .expect("林知微 node")
            .id
            .clone();
        let zhiwei_ids: Vec<String> = g0
            .nodes
            .iter()
            .filter(|n| n.kind == "person" && n.id != lin_id && n.label.starts_with("知微"))
            .map(|n| n.id.clone())
            .collect();
        assert!(!zhiwei_ids.is_empty(), "should find 知微 mention");
        let DesktopView::KbNodesMerged { result: res1 } = ask(
            &root,
            DesktopAction::KbMergeNodes {
                keep_id: lin_id.clone(),
                merge_ids: zhiwei_ids,
            },
        ) else {
            panic!();
        };
        assert_eq!(res1.kept_node.label, "林知微");

        // Second sequential merge: 苏婉清 -> 林知微
        let DesktopView::KbGraph { snapshot: g1 } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        let su_id = g1
            .nodes
            .iter()
            .find(|n| n.kind == "person" && n.label.starts_with("苏婉清"))
            .expect("苏婉清 node")
            .id
            .clone();
        let DesktopView::KbNodesMerged { result: res2 } = ask(
            &root,
            DesktopAction::KbMergeNodes {
                keep_id: lin_id.clone(),
                merge_ids: vec![su_id],
            },
        ) else {
            panic!();
        };
        assert_eq!(res2.kept_node.label, "林知微");

        // Verify persisted override explicitly locks canonical title `林知微`
        let overrides = root.kb.list_overrides().unwrap();
        assert_eq!(
            overrides.get(&lin_id).and_then(|o| o.title.as_deref()),
            Some("林知微"),
            "kb_merge_nodes_impl MUST lock canonical title in override"
        );

        let DesktopView::KbGraph { snapshot: g2 } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        let surviving = g2.nodes.iter().find(|n| n.id == lin_id).expect("surviving 林知微");
        assert_eq!(surviving.label, "林知微");
        assert!(surviving.aliases.iter().any(|a| a.contains("知微")));
        assert!(surviving.aliases.iter().any(|a| a.contains("苏婉清")));
        assert!(!g2.nodes.iter().any(|n| n.kind == "person" && (n.label == "苏婉清" || n.label == "知微")));
        lin_id
    };

    // Cold restart check across Graph & PersonDirectory
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    let DesktopView::KbGraph { snapshot: g_cold } = ask(
        &reopened,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    ) else {
        panic!();
    };
    let surviving_cold = g_cold
        .nodes
        .iter()
        .find(|n| n.id == keep_node_id)
        .expect("林知微 survives cold restart in graph");
    assert_eq!(surviving_cold.label, "林知微");
    assert!(surviving_cold.aliases.iter().any(|a| a.contains("苏婉清")));
    assert!(surviving_cold.aliases.iter().any(|a| a.contains("知微")));
}

#[test]
fn gtfunc_r18_02_mutate_mobile_kb_returns_all_including_archived_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);
    seed_batch_markdown(
        &root,
        &[
            (
                "01_old_migration_2025.md",
                "# 项目：旧版迁移2025\n日期：2025-11-20\n\n已归档结项报告，2025年历史迁移全部完成。\n",
            ),
            (
                "02_active_apollo_2026.md",
                "# 项目：阿波罗重构\n日期：2026-12-16\n\n当前核心研发架构正在推进中。\n",
            ),
        ],
    );
    let _ = ask(&root, DesktopAction::KbSmartCurateGraph {});

    // Create a manual node and a manual timeline entry to archive via mobile companion
    let DesktopView::KbNodeSaved { node: manual_node } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "topic".into(),
                title: "R18_手动归档节点".into(),
                summary: "测试手机端归档回包保留已归档项".into(),
                tags: vec!["R18".into()],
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
    let DesktopView::KbTimelineEntrySaved { entry: manual_tl } = ask(
        &root,
        DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "todo".into(),
                title: "R18_已完成待办".into(),
                body: "测试智能归档回包保留已归档条目".into(),
                occurred_date: "2026-12-16".into(),
                occurred_time: "10:00".into(),
                tags: vec![],
                project_id: None,
                person_ids: vec![],
                todo_status: Some("done".into()),
            },
        },
    ) else {
        panic!();
    };

    let companion = mobile_companion::provider(Arc::downgrade(&root));

    // 1. Archive node via `archive_items` -> snapshot MUST contain BOTH active & archived nodes!
    let (ok_arch, _, _, arch_snap) = companion
        .kb_mutate(
            DeviceId::new(),
            "archive_items",
            &serde_json::json!({
                "targets": [{ "target_kind": "node", "target_id": manual_node.id }]
            })
            .to_string(),
        )
        .unwrap();
    assert!(ok_arch);
    let arch_snap = arch_snap.expect("archive_items must return snapshot");
    assert!(
        arch_snap.nodes.iter().any(|n| n.id == manual_node.id && n.archived),
        "mutate_mobile_kb(archive_items) snapshot MUST include newly archived node with archived==true!"
    );
    assert!(
        arch_snap.nodes.iter().any(|n| !n.archived),
        "mutate_mobile_kb(archive_items) snapshot MUST ALSO include active nodes!"
    );

    // 2. Apply smart archive -> snapshot MUST include newly smart-archived items AND retain previously archived items!
    let (ok_smart, _, _, smart_snap) = companion
        .kb_mutate(DeviceId::new(), "apply_smart_archive", "{}")
        .unwrap();
    assert!(ok_smart);
    let smart_snap = smart_snap.expect("apply_smart_archive must return snapshot");
    assert!(
        smart_snap.nodes.iter().any(|n| n.id == manual_node.id && n.archived),
        "apply_smart_archive snapshot MUST NOT wipe previously archived nodes!"
    );
    assert!(
        smart_snap.nodes.iter().filter(|n| n.archived).count() >= 2,
        "apply_smart_archive snapshot MUST include both previously and newly archived nodes (found {})",
        smart_snap.nodes.iter().filter(|n| n.archived).count()
    );
    assert!(
        smart_snap
            .timeline_entries
            .iter()
            .any(|e| e.id == manual_tl.id.to_string() && e.archived),
        "apply_smart_archive snapshot MUST include archived completed todo timeline entry!"
    );
    assert!(
        smart_snap.nodes.iter().any(|n| !n.archived),
        "apply_smart_archive snapshot MUST still include active nodes!"
    );
}

#[test]
fn gtfunc_r19_01_delete_single_source_preserves_merged_person_and_aliases() {
    // Part A: Exact Round 19 repro — merge `知微` & `苏婉清` into unconfirmed `林知微`,
    // then delete a single source doc (`08_阿波罗重构_压测结论.md`) via `delete_source` + cold restart!
    let dir = tempfile::tempdir().unwrap();
    {
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        enable_memory(&root);

        let doc1 = "# 阿波罗重构架构评审\n日期：2026-12-10\n所属项目：阿波罗重构\n- 参会人：林知微（产品负责人）、陈星河（后端架构师）\n- 主持人：知微\n";
        let doc2 = "# 织记知识库产品需求\n日期：2026-12-12\n所属项目：织记知识库\n- 参会人：苏婉清（商业化负责人）、陈星河\n- 备注：知微（即林知微）已确认方案\n";
        let doc3 = "# Q4商业化定价策略\n日期：2026-12-13\n所属项目：Q4商业化\n- 参会人：林知微、陈星河\n";
        let doc8 = "# 阿波罗重构压测结论\n日期：2026-12-16\n所属项目：阿波罗重构\n- 参会人：林知微（产品负责人）、陈星河\n- 结论：压测 P95 达标。\n";

        let (_, sources_b1) = seed_batch_markdown(
            &root,
            &[
                ("fixtures/01_阿波罗重构_架构评审.md", doc1),
                ("fixtures/02_织记知识库_产品需求.md", doc2),
                ("fixtures/03_Q4商业化_定价策略.md", doc3),
            ],
        );
        let (_, sources_b2) = seed_batch_markdown(
            &root,
            &[("fixtures/08_阿波罗重构_压测结论.md", doc8)],
        );
        let doc1_source = sources_b1[0].clone();
        let doc8_source = sources_b2[0].clone();

        ask(&root, DesktopAction::KbSmartCurateGraph {});

        // Merge `知微` -> unconfirmed `林知微`
        let DesktopView::KbGraph { snapshot: g0 } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        let lin_node = g0
            .nodes
            .iter()
            .find(|n| n.kind == "person" && n.label == "林知微")
            .expect("林知微 must exist before merge");
        let lin_id = lin_node.id.clone();
        let zhiwei_ids: Vec<String> = g0
            .nodes
            .iter()
            .filter(|n| n.kind == "person" && n.id != lin_id && n.label.contains("知微"))
            .map(|n| n.id.clone())
            .collect();
        assert!(!zhiwei_ids.is_empty(), "must find 知微 mention to merge");
        ask(
            &root,
            DesktopAction::KbMergeNodes {
                keep_id: lin_id.clone(),
                merge_ids: zhiwei_ids,
            },
        );

        // Merge `苏婉清` -> `林知微`
        let DesktopView::KbGraph { snapshot: g1 } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        let su_id = g1
            .nodes
            .iter()
            .find(|n| n.kind == "person" && n.label.contains("苏婉清"))
            .expect("苏婉清 must exist before 2nd merge")
            .id
            .clone();
        ask(
            &root,
            DesktopAction::KbMergeNodes {
                keep_id: lin_id.clone(),
                merge_ids: vec![su_id],
            },
        );

        // Delete single source `08_阿波罗重构_压测结论.md` via real 按来源清理 path!
        let del_progress = root.delete_source(&doc8_source).unwrap();
        assert!(del_progress.local_complete, "delete_source must complete locally");

        // Also delete `01_阿波罗重构_架构评审.md` (which may have been first in BTreeMap order)
        // while `03_Q4商业化_定价策略.md` & `02_织记知识库_产品需求.md` remain!
        let del_progress2 = root.delete_source(&doc1_source).unwrap();
        assert!(del_progress2.local_complete, "second single-source delete must complete locally");

        let assert_invariants = |r: &DesktopRoot, phase: &str| {
            let DesktopView::KbGraph { snapshot: g } = ask(
                r,
                DesktopAction::KbListGraph {
                    query: KbGraphQuery::default(),
                },
            ) else {
                panic!();
            };
            let lin_nodes: Vec<_> = g
                .nodes
                .iter()
                .filter(|n| n.kind == "person" && n.label == "林知微")
                .collect();
            assert_eq!(
                lin_nodes.len(),
                1,
                "[{phase}] MUST have strictly 1 林知微 node in graph, found {}: {:?}",
                lin_nodes.len(),
                lin_nodes.iter().map(|n| (&n.id, &n.label, n.verified)).collect::<Vec<_>>()
            );
            assert!(
                !g.nodes
                    .iter()
                    .any(|n| n.kind == "person" && (n.label == "知微" || n.label == "苏婉清")),
                "[{phase}] merged aliases 知微/苏婉清 must NOT resurface as separate nodes"
            );
            assert!(
                lin_nodes[0].aliases.iter().any(|a| a.contains("知微"))
                    && lin_nodes[0].aliases.iter().any(|a| a.contains("苏婉清")),
                "[{phase}] graph 林知微 node must keep 知微 & 苏婉清 aliases: {:?}",
                lin_nodes[0].aliases
            );

            let DesktopView::KbGraphCurated { result: curated } =
                ask(r, DesktopAction::KbSmartCurateGraph {})
            else {
                panic!();
            };
            assert!(
                !curated.duplicate_groups.iter().any(|grp| {
                    grp.suggested_keep_label.contains("林知微")
                        || grp.member_labels.iter().any(|l| l.contains("林知微"))
                }),
                "[{phase}] kb_smart_curate_graph MUST report 0 duplicate 林知微 groups: {:?}",
                curated.duplicate_groups
            );

            let DesktopView::PersonDirectory { items: people, .. } = ask(
                r,
                DesktopAction::ListPeople {
                    event: None,
                    after: None,
                    query: String::new(),
                },
            ) else {
                panic!();
            };
            let lin_people: Vec<_> = people.iter().filter(|p| p.name == "林知微").collect();
            assert_eq!(
                lin_people.len(),
                1,
                "[{phase}] PersonDirectory MUST have strictly 1 林知微 entry: {:?}",
                people.iter().map(|p| (&p.node, &p.name)).collect::<Vec<_>>()
            );
            assert!(
                lin_people[0].addresses.iter().any(|a| a.contains("知微"))
                    && lin_people[0].addresses.iter().any(|a| a.contains("苏婉清")),
                "[{phase}] PersonDirectory 林知微 称呼 MUST keep BOTH 知微 and 苏婉清 (NOT empty!): {:?}",
                lin_people[0].addresses
            );
            assert!(
                lin_people[0]
                    .links
                    .iter()
                    .any(|l| l.label.contains("02_织记知识库_产品需求")),
                "[{phase}] PersonDirectory 林知微 MUST preserve merged cross-doc link to 02_织记知识库_产品需求.md: {:?}",
                lin_people[0].links.iter().map(|l| &l.label).collect::<Vec<_>>()
            );
        };

        assert_invariants(&root, "after_single_file_delete");
    }

    // Reopen DB (cold restart) and re-verify ALL invariants!
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    {
        let DesktopView::KbGraph { snapshot: g_cold } = ask(
            &reopened,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!();
        };
        assert_eq!(
            g_cold
                .nodes
                .iter()
                .filter(|n| n.kind == "person" && n.label == "林知微")
                .count(),
            1,
            "[cold_restart] strictly 1 林知微 node in graph"
        );
        let DesktopView::KbGraphCurated { result: curated_cold } =
            ask(&reopened, DesktopAction::KbSmartCurateGraph {})
        else {
            panic!();
        };
        assert!(
            !curated_cold
                .duplicate_groups
                .iter()
                .any(|grp| grp.member_labels.iter().any(|l| l.contains("林知微"))),
            "[cold_restart] 0 duplicate 林知微 groups"
        );
        let DesktopView::PersonDirectory { items: people_cold, .. } = ask(
            &reopened,
            DesktopAction::ListPeople {
                event: None,
                after: None,
                query: String::new(),
            },
        ) else {
            panic!();
        };
        let lin_cold = people_cold
            .iter()
            .find(|p| p.name == "林知微")
            .expect("[cold_restart] 林知微 must exist in PersonDirectory");
        assert!(
            lin_cold.addresses.iter().any(|a| a.contains("知微"))
                && lin_cold.addresses.iter().any(|a| a.contains("苏婉清")),
            "[cold_restart] PersonDirectory 林知微 称呼 MUST survive cold restart: {:?}",
            lin_cold.addresses
        );
    }

    // Part B: Legacy ID-drift resilience (pre-0.1.27 profile with stale revision-bound merge target)
    // AND confirmed `entity:` + unconfirmed `person-mention:` canonical core-name folding!
    let dir_legacy = tempfile::tempdir().unwrap();
    let root_legacy = DesktopRoot::open(dir_legacy.path(), None).unwrap();
    enable_memory(&root_legacy);
    seed_batch_markdown(
        &root_legacy,
        &[
            (
                "fixtures/doc_a.md",
                "# 会议纪要\n日期：2026-12-15\n- 参会人：林知微（产品负责人）、陈星河\n",
            ),
            (
                "fixtures/doc_b.md",
                "# 需求评审\n日期：2026-12-16\n- 参会人：苏婉清、知微\n",
            ),
        ],
    );
    // Simulate legacy 0.1.26 DB where `kb_merges` + `kb_overrides` targeted an old revision-hashed ID
    // whose anchor doc was already deleted (`person-mention:legacy-r19-deleted-anchor`).
    let legacy_target = "person-mention:legacy-r19-deleted-anchor";
    root_legacy
        .kb
        .record_merges(
            legacy_target,
            &[
                ("person-mention:legacy-zhiwei".into(), "知微".into()),
                ("person-mention:legacy-suwanqing".into(), "苏婉清".into()),
            ],
        )
        .unwrap();
    root_legacy
        .kb
        .upsert_override(&crate::kb_store::StoredNodeOverride {
            node_id: legacy_target.into(),
            kind: Some("person".into()),
            title: Some("林知微".into()),
            aliases: Some(vec!["知微".into(), "苏婉清".into()]),
            verified: Some(true),
            updated_ms: crate::kb_store::now_ms(),
            ..Default::default()
        })
        .unwrap();

    let DesktopView::KbGraph { snapshot: g_leg } = ask(
        &root_legacy,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    ) else {
        panic!();
    };
    let leg_lin: Vec<_> = g_leg
        .nodes
        .iter()
        .filter(|n| n.kind == "person" && n.label == "林知微")
        .collect();
    assert_eq!(
        leg_lin.len(),
        1,
        "[legacy_id_drift] new stable 林知微 MUST fold into legacy merge target with strictly 1 node: {:?}",
        leg_lin.iter().map(|n| (&n.id, &n.label)).collect::<Vec<_>>()
    );
    assert!(
        leg_lin[0].aliases.iter().any(|a| a.contains("知微"))
            && leg_lin[0].aliases.iter().any(|a| a.contains("苏婉清")),
        "[legacy_id_drift] folded 林知微 MUST keep 知微 & 苏婉清 aliases: {:?}",
        leg_lin[0].aliases
    );
    let DesktopView::PersonDirectory { items: people_leg, .. } = ask(
        &root_legacy,
        DesktopAction::ListPeople {
            event: None,
            after: None,
            query: String::new(),
        },
    ) else {
        panic!();
    };
    let leg_lin_person = people_leg
        .iter()
        .find(|p| p.name == "林知微")
        .expect("[legacy_id_drift] 林知微 must exist in PersonDirectory");
    assert!(
        leg_lin_person.addresses.iter().any(|a| a.contains("知微"))
            && leg_lin_person.addresses.iter().any(|a| a.contains("苏婉清")),
        "[legacy_id_drift] PersonDirectory MUST recover 知微 & 苏婉清 aliases via core-name fallback: {:?}",
        leg_lin_person.addresses
    );
    assert!(
        leg_lin_person.links.iter().any(|l| l.label.contains("doc_b")),
        "[legacy_id_drift] PersonDirectory MUST recover merged cross-doc link to doc_b: {:?}",
        leg_lin_person.links.iter().map(|l| &l.label).collect::<Vec<_>>()
    );

    // Confirming `林知微` later creates `entity:<uuid>` — MUST fold legacy target + mentions into strictly 1 node!
    let policy_rev = root_legacy
        .profile
        .policy()
        .cache_stamp()
        .unwrap()
        .epochs
        .policy;
    ask(
        &root_legacy,
        DesktopAction::ConfirmPersonCandidate {
            name: "林知微".into(),
            identity: Some("产品负责人".into()),
            project_role: None,
            aliases: vec![],
            expected_policy: Some(policy_rev),
        },
    );
    let DesktopView::KbGraph { snapshot: g_conf } = ask(
        &root_legacy,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    ) else {
        panic!();
    };
    let conf_lin: Vec<_> = g_conf
        .nodes
        .iter()
        .filter(|n| n.kind == "person" && n.label == "林知微")
        .collect();
    assert_eq!(
        conf_lin.len(),
        1,
        "[confirmed_plus_legacy] MUST fold into strictly 1 confirmed entity node: {:?}",
        conf_lin.iter().map(|n| (&n.id, &n.label)).collect::<Vec<_>>()
    );
    assert!(
        conf_lin[0].id.starts_with("entity:"),
        "[confirmed_plus_legacy] surviving node MUST prefer confirmed entity: ID, got {}",
        conf_lin[0].id
    );
    assert!(
        conf_lin[0].aliases.iter().any(|a| a.contains("知微"))
            && conf_lin[0].aliases.iter().any(|a| a.contains("苏婉清")),
        "[confirmed_plus_legacy] confirmed entity MUST inherit merged aliases: {:?}",
        conf_lin[0].aliases
    );
    let DesktopView::PersonDirectory { items: people_conf, .. } = ask(
        &root_legacy,
        DesktopAction::ListPeople {
            event: None,
            after: None,
            query: String::new(),
        },
    ) else {
        panic!();
    };
    let conf_lin_people: Vec<_> = people_conf.iter().filter(|p| p.name == "林知微").collect();
    assert_eq!(conf_lin_people.len(), 1);
    assert!(
        conf_lin_people[0].addresses.iter().any(|a| a.contains("知微"))
            && conf_lin_people[0].addresses.iter().any(|a| a.contains("苏婉清")),
        "[confirmed_plus_legacy] PersonDirectory confirmed entity MUST keep 知微 & 苏婉清: {:?}",
        conf_lin_people[0].addresses
    );
}

/// Regression for GTUI-R20-01 & GTFUNC-R20-01:
/// 1) Same-core-name `林知微` duplicate merge onto unconfirmed `person-mention:` -> edit/confirm into `entity:<uuid>`
///    must NOT mutually suppress `林知微` in `list_people`, must redirect `kbg_node_merges` (no self-merge),
///    must keep alias `知微` (no self-alias `林知微`), and must survive `delete_source` + DB reopen.
/// 2) Pre-confirm merged `person-mention:` stays `verified=false` / `availability="unconfirmed"`.
/// 3) Legacy un-migrated 0.1.27 deadlock DB (`kb_merges` still targeting `person-mention:`) still shows confirmed `林知微`.
#[test]
fn gtui_r20_01_same_name_merge_then_confirm_preserves_person_and_badge() {
    let dir = tempfile::tempdir().unwrap();
    let (confirmed_id, confirmed_uuid) = {
        let root = DesktopRoot::open(dir.path(), None).unwrap();
        enable_memory(&root);
        seed_batch_markdown(
            &root,
            &[
                ("r20/doc_a.md", "# 评审会\n日期：2026-12-15\n- 参会人：林知微（产品负责人）、陈星河\n"),
                ("r20/doc_b.md", "# 同步会\n日期：2026-12-15\n- 参会人：知微（主持人）\n"),
            ],
        );
        let (_, sources_c) = seed_batch_markdown(
            &root,
            &[("r20/doc_c.md", "# 压测结论\n日期：2026-12-16\n- 参会人：林知微（压测负责人）\n")],
        );
        let doc_c_source = sources_c[0].clone();

        let DesktopView::KbGraph { snapshot: g0 } = ask(
            &root,
            DesktopAction::KbListGraph { query: KbGraphQuery::default() },
        ) else { panic!(); };
        let lin_id = g0.nodes.iter()
            .find(|n| n.kind == "person" && n.id.starts_with("person-mention:") && n.label == "林知微")
            .expect("unconfirmed 林知微").id.clone();
        let dup_ids: Vec<String> = g0.nodes.iter()
            .filter(|n| n.kind == "person" && n.id != lin_id && (n.label == "知微" || n.label == "林知微"))
            .map(|n| n.id.clone())
            .collect();
        if !dup_ids.is_empty() {
            ask(&root, DesktopAction::KbMergeNodes { keep_id: lin_id.clone(), merge_ids: dup_ids });
        }
        // Guarantee exact `同名实体重复（林知微）` merge row (`merged_label = "林知微"`) + `知微`
        root.kb.record_merges(
            &lin_id,
            &[
                ("person-mention:r20-same-name-lin".into(), "林知微".into()),
                ("person-mention:r20-alias-zhiwei".into(), "知微".into()),
            ],
        ).unwrap();

        // Pre-confirm merged `person-mention:` MUST remain unconfirmed in graph (matches PersonDirectory `待核对`)
        let DesktopView::KbGraph { snapshot: g_pre } = ask(
            &root,
            DesktopAction::KbListGraph { query: KbGraphQuery::default() },
        ) else { panic!(); };
        let pre_lin = g_pre.nodes.iter().find(|n| n.kind == "person" && n.label == "林知微").expect("pre 林知微");
        assert!(!pre_lin.verified, "pre-confirm merged person-mention must remain verified=false");
        assert_eq!(pre_lin.availability, "unconfirmed");
        // Simulate `编辑资料 -> 保存` (KbUpdateNode + ConfirmPersonCandidate)
        ask(
            &root,
            DesktopAction::KbUpdateNode {
                input: KbUpdateNodeInput {
                    node_id: lin_id.clone(),
                    kind: Some("person".into()),
                    title: Some("林知微".into()),
                    summary: None,
                    tags: None,
                    aliases: Some(vec!["知微".into()]),
                    project_id: None,
                    role: Some(Some("主持人".into())),
                    identity: Some(Some("产品总监".into())),
                    verified: Some(false),
                },
            },
        );
        let policy_rev = root.profile.policy().cache_stamp().unwrap().epochs.policy;
        let DesktopView::PersonConfirmed { person: uid, .. } = ask(
            &root,
            DesktopAction::ConfirmPersonCandidate {
                name: "林知微".into(),
                identity: Some("产品总监".into()),
                project_role: Some("主持人".into()),
                aliases: vec![],
                expected_policy: Some(policy_rev),
            },
        ) else { panic!("expected PersonConfirmed"); };
        let ent_id = format!("entity:{uid}");

        // Persisted merges must be redirected onto `entity:<uuid>` with zero self-merges
        let merges_after = root.kb.list_merges().unwrap();
        assert!(merges_after.iter().all(|(m, t)| m != t && t != &lin_id), "merges must redirect cleanly: {merges_after:?}");
        assert_eq!(merges_after.get("person-mention:r20-same-name-lin").map(String::as_str), Some(ent_id.as_str()));
        assert_eq!(merges_after.get("person-mention:r20-alias-zhiwei").map(String::as_str), Some(ent_id.as_str()));

        let check = |r: &DesktopRoot, phase: &str| {
            let DesktopView::PersonDirectory { items, .. } = ask(
                r,
                DesktopAction::ListPeople { event: None, after: None, query: String::new() },
            ) else { panic!(); };
            let hits: Vec<_> = items.iter().filter(|p| p.name == "林知微").collect();
            assert_eq!(hits.len(), 1, "[{phase}] list_people must contain strictly 1 林知微, got {hits:?}");
            assert_eq!(hits[0].person, Some(uid), "[{phase}] 林知微 must be confirmed");
            assert_eq!(hits[0].node, ent_id);
            assert_eq!(hits[0].identity.as_deref(), Some("产品总监"));
            assert!(hits[0].addresses.iter().any(|a| a == "知微"), "[{phase}] keep alias 知微: {:?}", hits[0].addresses);
            assert!(!hits[0].addresses.iter().any(|a| a == "林知微"), "[{phase}] no self-alias: {:?}", hits[0].addresses);

            let DesktopView::PersonDirectory { items: q_alias, .. } = ask(
                r,
                DesktopAction::ListPeople { event: None, after: None, query: "知微".into() },
            ) else { panic!(); };
            assert!(q_alias.iter().any(|p| p.node == ent_id), "[{phase}] alias query must find 林知微");

            let DesktopView::KbGraph { snapshot: g } = ask(
                r,
                DesktopAction::KbListGraph { query: KbGraphQuery::default() },
            ) else { panic!(); };
            let g_hits: Vec<_> = g.nodes.iter().filter(|n| n.kind == "person" && n.label == "林知微").collect();
            assert_eq!(g_hits.len(), 1, "[{phase}] graph must have strictly 1 林知微");
            assert_eq!(g_hits[0].id, ent_id);
            assert!(g_hits[0].verified && g_hits[0].availability == "user_confirmed");
            assert!(g_hits[0].aliases.iter().any(|a| a == "知微") && !g_hits[0].aliases.iter().any(|a| a == "林知微"));
        };

        check(&root, "after_confirm");
        assert!(root.delete_source(&doc_c_source).unwrap().local_complete);
        check(&root, "after_delete_source");
        (ent_id, uid)
    };

    // Cold reopen + legacy un-migrated 0.1.27 deadlock DB row check
    let reopened = DesktopRoot::open(dir.path(), None).unwrap();
    reopened.kb.record_merges(
        "person-mention:legacy-stale-lin-target",
        &[("person-mention:legacy-stale-dup".into(), "林知微".into())],
    ).unwrap();
    let DesktopView::PersonDirectory { items: people_cold, .. } = ask(
        &reopened,
        DesktopAction::ListPeople { event: None, after: None, query: String::new() },
    ) else { panic!(); };
    let cold_hits: Vec<_> = people_cold.iter().filter(|p| p.name == "林知微").collect();
    assert_eq!(cold_hits.len(), 1, "[reopen+legacy_deadlock] 林知微 must NOT vanish: {cold_hits:?}");
    assert_eq!(cold_hits[0].person, Some(confirmed_uuid));
    assert_eq!(cold_hits[0].node, confirmed_id);
    assert!(cold_hits[0].addresses.iter().any(|a| a == "知微") && !cold_hits[0].addresses.iter().any(|a| a == "林知微"));

    let DesktopView::KbGraph { snapshot: g_cold } = ask(
        &reopened,
        DesktopAction::KbListGraph { query: KbGraphQuery::default() },
    ) else { panic!(); };
    let g_cold_hits: Vec<_> = g_cold.nodes.iter().filter(|n| n.kind == "person" && n.label == "林知微").collect();
    assert_eq!(g_cold_hits.len(), 1);
    assert_eq!(g_cold_hits[0].id, confirmed_id);
}


#[test]
fn round29_edges_manual_evidence_count_kb_context_and_scoped_counts() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    let _ = enable_memory(&root);
    let DesktopView::KbNodeSaved { node: n1 } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "project".into(), title: "星桥迁移方案".into(),
            summary: "停机窗口目标不超过15分钟。".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!(); };
    let DesktopView::KbNodeSaved { node: n2 } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "person".into(), title: "何志远".into(), summary: "负责回滚演练。".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!(); };
    let DesktopView::KbNodeSaved { node: n3 } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "topic".into(), title: "玄武冷备集群".into(), summary: "异地冷备。".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!(); };
    // R28-03: 负责 -> owner + two distinct custom labels between the same pair must both persist!
    let DesktopView::KbEdgeSaved { edge: e1 } = ask(&root, DesktopAction::KbCreateEdge {
        input: KbCreateEdgeInput { source_id: n2.id.clone(), target_id: n1.id.clone(), relation: None, relation_label: "负责".into(), note: None },
    }) else { panic!(); };
    assert_eq!(e1.relation, "owner");
    assert_eq!(e1.relation_label, "负责");
    let _ = ask(&root, DesktopAction::KbCreateEdge {
        input: KbCreateEdgeInput { source_id: n2.id.clone(), target_id: n1.id.clone(), relation: None, relation_label: "  审批复核  ".into(), note: None },
    });
    let _ = ask(&root, DesktopAction::KbCreateEdge {
        input: KbCreateEdgeInput { source_id: n1.id.clone(), target_id: n3.id.clone(), relation: Some("depends_on".into()), relation_label: "依赖".into(), note: None },
    });
    let DesktopView::KbGraph { snapshot } = ask(&root, DesktopAction::KbListGraph { query: KbGraphQuery::default() }) else { panic!(); };
    assert!(snapshot.edges.iter().any(|e| e.relation_label == "负责"));
    assert!(snapshot.edges.iter().any(|e| e.relation_label == "审批复核"));
    // R28-07e: manual edges must NOT inflate manual node evidence_count from 0 to 1
    let star = snapshot.nodes.iter().find(|n| n.id == n1.id).unwrap();
    assert_eq!(star.evidence_count, 0);
    // R28-01: real SQLite KbStore subgraph query
    let sub = crate::kb_context::query_kb_context(&root.kb, "星桥迁移方案的回滚演练由谁负责？", 2, 10, 24).unwrap();
    assert_eq!(sub.nodes.len(), 3);
    assert!(crate::kb_context::query_kb_context(&root.kb, "星云检索引擎的 GPU 显卡型号", 2, 10, 24).is_none());
    // R28-07a: scoped_active vs total_active
    for (d, t) in [("2026-12-18", "旧记录"), ("2026-12-19", "今日一"), ("2026-12-19", "今日二")] {
        let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
            input: KbCreateTimelineEntryInput {
                entry_type: "note".into(), title: t.into(), body: "内容".into(),
                occurred_date: d.into(), occurred_time: "10:00".into(),
                tags: vec![], project_id: None, person_ids: vec![], todo_status: None,
            },
        });
    }
    let DesktopView::KbTimeline { snapshot: tl } = ask(&root, DesktopAction::KbQueryTimeline {
        query: KbTimelineQuery { date: Some("2026-12-19".into()), ..Default::default() },
    }) else { panic!(); };
    assert_eq!(tl.total_active, 3);
    assert_eq!(tl.scoped_active, Some(2));
    assert_eq!(tl.items.len(), 2);
}

#[test]
fn r30_grooming_seed_corpus_conflicts_memory_person_dup_and_wang_disambiguation() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);
    let doc_alpha = "# 灯塔计划与青禾项目架构档案\n\n\
## 灯塔计划（代号 LH-2026）\n\
- 负责人：林知微\n\
- 初期预算：80万元（2026-10-05 审批）\n\
- 核心子模块：星云检索引擎，由陈远航负责开发\n\
- 依赖服务：星云检索引擎依赖青松云提供的向量加速节点，合同编号 QS-904，2026-11-30 到期，青松云对接人为周明哲。\n\n\
## 同名人员说明（重要：两人为同名不同人）\n\
- 王主任（财务部，工号 FIN-102）：负责灯塔计划的资金拨付审批。\n\
- 王主任（研发部，工号 RD-208）：负责青禾项目的技术架构评审。\n\n\
## 青禾项目\n\
- 负责人：赵思齐\n\
- 数据库：采用极光数据库\n\
- 安全审计：极光数据库的安全审计由苏婉清负责，2026-11-12 审计结论为“未通过”，原因是缺少字段级脱敏日志。\n";
    let doc_nov = "# 2026年11月项目变更纪要\n\n\
## 2026-11-18 灯塔计划变更\n\
- 因新增多模态识图需求，灯塔计划预算已由 80万元 上调至 120万元（原 80万元预算作废）。\n\
- 原定 2026-11-25 的上线评审延期至 2026-12-04。\n\
- 已取消原计划的线下发布会，改为线上直播。\n\n\
## 2026-11-20 供应商对接变更\n\
- 青松云对接人周明哲已于 2026-11-19 休假，暂由许嘉宁代为处理合同 QS-904 续签事宜。\n";
    seed_batch_markdown(&root, &[("doc_project_alpha.md", doc_alpha), ("doc_updates_nov.md", doc_nov)]);
    let _ = ask(&root, DesktopAction::KbCreateTimelineEntry {
        input: KbCreateTimelineEntryInput {
            entry_type: "voice".into(),
            title: "语音记录 · 请把Q4预算控制在120万元以内。负责人林知微周五前确认。".into(),
            body: "请把Q4预算控制在120万元以内。负责人林知微周五前确认。".into(),
            occurred_date: "2026-12-19".into(), occurred_time: "12:32".into(),
            tags: vec!["语音".into()], project_id: None, person_ids: vec![], todo_status: None,
        },
    });
    // R30-05: Smart curate & graph snapshot must NOT suggest merging disambiguated 王主任 (FIN-102 vs RD-208)
    let DesktopView::KbGraphCurated { result: cur } = ask(&root, DesktopAction::KbSmartCurateGraph {}) else { panic!() };
    assert!(
        cur.duplicate_groups.iter().all(|g| !g.suggested_keep_label.contains("王主任")),
        "disambiguated 王主任 must not be flagged in kb_curation: {:?}", cur.duplicate_groups
    );
    // R30-03: Deterministic 0-API-cost grooming finds real value_conflict + outdated_decision on seed corpus!
    let DesktopView::KbGroomRunResult { result: r1 } =
        ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true }) else { panic!() };
    assert!(!r1.used_deep_model);
    let has_budget = r1.proposals.iter().any(|p| p.kind == "value_conflict"
        && p.payload["old_value"] == "80万元" && p.payload["new_value"] == "120万元");
    let has_liaison = r1.proposals.iter().any(|p| p.kind == "value_conflict"
        && p.payload["old_value"] == "周明哲" && p.payload["new_value"] == "许嘉宁");
    let has_outdated = r1.proposals.iter().any(|p| p.kind == "outdated_decision");
    assert!(has_budget, "expected 80万元 -> 120万元 conflict in {:?}", r1.proposals);
    assert!(has_liaison, "expected 周明哲 -> 许嘉宁 conflict in {:?}", r1.proposals);
    assert!(has_outdated, "expected outdated_decision in {:?}", r1.proposals);
    assert!(
        r1.proposals.iter().all(|p| !(p.kind == "entity_duplicate" && p.title.contains("王主任"))),
        "disambiguated 王主任 must not be flagged in kb_grooming: {:?}", r1.proposals
    );
    // R30-02: Manual typo node 林芝威 vs memory-derived 林知微 MUST be flagged, keeping 林知微!
    let DesktopView::KbNodeSaved { node: typo } = ask(&root, DesktopAction::KbCreateNode {
        input: KbCreateNodeInput {
            kind: "person".into(), title: "林芝威".into(), summary: "负责 Q4 预算确认".into(),
            tags: vec![], aliases: vec![], project_id: None, role: None, identity: None, evidence_ids: vec![],
        },
    }) else { panic!() };
    let DesktopView::KbGroomRunResult { result: r2 } =
        ask(&root, DesktopAction::RunKbGrooming { deep: false, force: true }) else { panic!() };
    let dup = r2.proposals.iter().find(|p| p.kind == "entity_duplicate" && p.title.contains("林芝威")).cloned()
        .unwrap_or_else(|| panic!("expected 林知微 vs 林芝威 duplicate in {:?}", r2.proposals));
    assert_eq!(dup.payload["keep_label"], "林知微");
    assert_eq!(dup.payload["merge_ids"], serde_json::json!([typo.id]));
    let DesktopView::KbGroomProposalResolved { proposal: merged, .. } = ask(&root, DesktopAction::ResolveKbGroomProposal {
        proposal_id: dup.id, action: "merge".into(),
    }) else { panic!() };
    assert_eq!(merged.status, "merged");
    let DesktopView::KbGraph { snapshot: after } = ask(&root, DesktopAction::KbListGraph { query: KbGraphQuery::default() }) else { panic!() };
    assert!(after.nodes.iter().all(|n| n.label != "林芝威"), "merged manual typo node must disappear");
    let lin = after.nodes.iter().find(|n| n.label == "林知微").expect("林知微 must remain");
    assert!(lin.aliases.iter().any(|a| a == "林芝威"), "林知微 must retain 林芝威 alias: {:?}", lin.aliases);
}

fn seed_batch_markdown_with_mtimes(
    root: &DesktopRoot,
    files: &[(&str, &str, Option<std::time::SystemTime>)],
) -> (RunId, Vec<SourceRef>) {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for (rel_name, body, mtime) in files {
        let full = dir.path().join(rel_name);
        if let Some(p) = full.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(&full, body.as_bytes()).unwrap();
        if let Some(ts) = mtime {
            std::fs::File::options()
                .write(true)
                .open(&full)
                .unwrap()
                .set_modified(*ts)
                .unwrap();
        }
        paths.push(full);
    }
    let selection = root
        .stage_selected_batch(FrozenBatch::from_files(&paths).unwrap())
        .unwrap();
    let producer = SourceStore::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let mut snapshot = root.profile.policy().snapshot().unwrap();
    let mut sources = Vec::new();
    let mut resources = Vec::new();
    for _ in 0..files.len() {
        let source = SourceRef {
            device_id: root.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let resource = Resource {
            channel: Channel::File,
            id: format!("root-import-{}", source.stream_id),
        };
        snapshot.grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: [resource.clone()].into_iter().collect(),
            purposes: ["work_memory".into()].into_iter().collect(),
            use_scope: UseScope::LongTerm,
            external_providers: Default::default(),
            expires_at: None,
            revoked: false,
        });
        sources.push(source);
        resources.push(resource);
    }
    root.profile
        .policy()
        .replace_grants(snapshot.epochs.policy, snapshot.grants, "p2-3-batch")
        .unwrap();
    let epochs = root.profile.policy().cache_stamp().unwrap().epochs;
    let at = now();
    let anchor = at.utc.timestamp_millis();
    let unavailable = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let mut parsed_revs = Vec::new();
    for (idx, ((_, body, _), (source, resource))) in files
        .iter()
        .zip(sources.iter().zip(resources.into_iter()))
        .enumerate()
    {
        let raw = body.as_bytes();
        let record = SourceRecord {
            schema_version: 1,
            source: source.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: SourceKind::ImportedDocument,
            resource,
            display_name: selection.files[idx].name.clone(),
            mime_type: "text/markdown".into(),
            content_sha256: format!("{:x}", Sha256::digest(raw)),
            content_bytes: raw.len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Unknown {
                    reason: UnknownTimeReason::NotProvided,
                },
                captured_at: at.clone(),
                received_at: at.clone(),
                recorded_at: at.clone(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::Background,
            use_scope: UseScope::LongTerm,
            availability: SourceAvailability {
                raw: Availability::Available,
                excerpt: unavailable.clone(),
                transcript: unavailable.clone(),
                image: unavailable.clone(),
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: epochs.clone(),
        };
        root.profile
            .retention()
            .register_batch(
                vec![
                    RetentionRegistration {
                        key: text_retention_key(source),
                        owner: "ING".into(),
                        class: RetentionClass::WorkText,
                        anchor_ms: anchor,
                        explicit_until_ms: None,
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                    RetentionRegistration {
                        key: binary_retention_key(source),
                        owner: "ING".into(),
                        class: RetentionClass::FixedOriginal,
                        anchor_ms: anchor,
                        explicit_until_ms: Some(anchor + 86_400_000),
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                ],
                epochs.clone(),
            )
            .unwrap();
        let accepted = producer.accept(record, raw).unwrap();
        let parsed = producer
            .publish_representation(
                source,
                &accepted.revision,
                RepresentationView {
                    source: source.clone(),
                    revision: accepted.revision.clone(),
                    units: vec![ParsedUnit {
                        unit: DocumentUnit::Text,
                        text: (*body).into(),
                        audio_range: None,
                    }],
                    gaps: vec![],
                    audio_layout: None,
                    image_layout: None,
                    extensions: vec![],
                },
                false,
            )
            .unwrap();
        parsed_revs.push(parsed.revision);
    }
    let q = BatchJobs::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(|_| true),
    );
    let mut batch = q
        .begin(&selection, &sources, ImportPurpose::Background, epochs, anchor)
        .unwrap();
    let item_ids: Vec<_> = batch.items.iter().map(|i| i.id).collect();
    for (item, rev) in item_ids.into_iter().zip(parsed_revs) {
        for (from, to, result) in [
            (BatchItemState::AwaitingBytes, BatchItemState::Queued, None),
            (BatchItemState::Queued, BatchItemState::Running, None),
            (
                BatchItemState::Running,
                BatchItemState::Parsed,
                Some(BatchItemResult {
                    revision: rev,
                    units: 1,
                    gaps: 0,
                    processing_ms: 1,
                    gap_reasons: vec![],
                }),
            ),
        ] {
            q.transition(&batch, item, from, to, result).unwrap();
            batch = q.get(batch.id).unwrap();
        }
    }
    (batch.id, sources)
}

#[test]
fn p2_3_historical_import_batch_anchors_to_mtime_and_observations_resolve_mtime() {
    use chrono::TimeZone;
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);

    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .date_naive()
        .to_string();
    // 2026-03-18 14:30:00 Asia/Shanghai == 2026-03-18T06:30:00Z
    let mar18_utc = chrono::Utc.with_ymd_and_hms(2026, 3, 18, 6, 30, 0).unwrap();
    let mar18_sys = std::time::UNIX_EPOCH
        + std::time::Duration::from_secs(mar18_utc.timestamp() as u64);

    let (batch_id, sources) = seed_batch_markdown_with_mtimes(
        &root,
        &[
            ("实施方案.md", "# 实施方案\n核心模块拆分与灰度切流步骤说明。\n", Some(mar18_sys)),
            ("接口说明.md", "# 接口说明\n内部鉴权与回调错误码定义。\n", Some(mar18_sys)),
            ("验收清单.md", "# 验收清单\n压测指标与回滚演练核对项。\n", Some(mar18_sys)),
        ],
    );
    let batch_eid = EntityId::try_from(batch_id.as_uuid()).unwrap();

    // 1. Ingestion invariant preserved: underlying SourceRecord.time.occurred stays Unknown!
    for src in &sources {
        let rec = root.modules.sources.current(src, &UseScope::LongTerm).unwrap();
        assert!(
            matches!(rec.time.occurred, OccurrenceTime::Unknown { .. }),
            "OccurrenceTime::Unknown ingestion invariant must be preserved"
        );
    }

    // 2. Today's KbQueryTimeline MUST have ZERO March 2026 batch/doc cards!
    let DesktopView::KbTimeline { snapshot: today_kb } = ask(
        &root,
        DesktopAction::KbQueryTimeline {
            query: KbTimelineQuery {
                date: Some(today.clone()),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected kb timeline");
    };
    assert!(
        today_kb.items.is_empty(),
        "Today ({today}) must NOT contain historical March 2026 batch/doc cards: {:?}",
        today_kb.items
    );

    // 3. Today's native TimelinePage & CalendarOverview MUST also be clean!
    let DesktopView::Timeline { items: today_native, .. } = ask(
        &root,
        DesktopAction::TimelinePage {
            date: today.clone(),
            cursor: None,
        },
    ) else {
        panic!("expected native timeline");
    };
    assert!(
        today_native.is_empty(),
        "Today ({today}) native TimelinePage must NOT show historical March 2026 batch: {:?}",
        today_native
    );
    let today_dt = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
    let DesktopView::Calendar { days: today_month_days, .. } = ask(
        &root,
        DesktopAction::CalendarOverview {
            year: chrono::Datelike::year(&today_dt),
            month: Some(chrono::Datelike::month(&today_dt) as u8),
        },
    ) else {
        panic!("expected calendar");
    };
    assert_eq!(
        today_month_days.iter().find(|d| d.date == today).unwrap().records,
        0,
        "Today calendar badge must be 0 for historical March 2026 import"
    );

    // 4. Navigating to 2026-03-18 shows the batch card anchored to 2026-03-18 14:30 with provenance note!
    let DesktopView::KbTimeline { snapshot: mar18_kb } = ask(
        &root,
        DesktopAction::KbQueryTimeline {
            query: KbTimelineQuery {
                date: Some("2026-03-18".into()),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected 2026-03-18 kb timeline");
    };
    let batch_entry = mar18_kb
        .items
        .iter()
        .find(|i| i.id == batch_eid && i.entry_type == "import_batch")
        .unwrap_or_else(|| {
            panic!(
                "expected 2026-03-18 import_batch entry, got: {:?}",
                mar18_kb.items
            )
        });
    assert_eq!(batch_entry.occurred_date, "2026-03-18");
    assert_eq!(batch_entry.occurred_time, "14:30");
    assert!(
        batch_entry
            .body
            .contains(&format!("按文件最后修改时间（2026-03-18）归位；导入于 {today}")),
        "expected provenance anchor note in body, got: {}",
        batch_entry.body
    );

    // Native TimelinePage, CalendarOverview, and LocateEvent also agree on 2026-03-18!
    let DesktopView::Timeline { items: mar18_native, .. } = ask(
        &root,
        DesktopAction::TimelinePage {
            date: "2026-03-18".into(),
            cursor: None,
        },
    ) else {
        panic!("expected 2026-03-18 native timeline");
    };
    assert!(
        mar18_native.iter().any(|i| i.id == batch_eid),
        "2026-03-18 native timeline must include anchored import batch"
    );
    let DesktopView::Located { date: located_date, .. } =
        ask(&root, DesktopAction::LocateEvent { event_id: batch_eid })
    else {
        panic!("expected located event");
    };
    assert_eq!(located_date, "2026-03-18");

    // 5. Observations (原话观察): imported March 2026 file resolves real file mtime,
    //    while synthetic source without ing_import_batch_items metadata stays `原始时间未知`!
    let epochs = root.profile.policy().cache_stamp().unwrap().epochs;
    let first_src = &sources[0];
    let first_rec = root.modules.sources.current(first_src, &UseScope::LongTerm).unwrap();
    let first_view = root.modules.sources.view(first_src, &UseScope::LongTerm).unwrap();
    let first_unit = &first_view.units[0];
    let mar18_ep = root
        .observation_admission_for_test()
        .ingest_observation(
            &root.modules.episodes,
            memoweave_understanding::episodes::ObservationInput {
                operation_id: JobId::new(),
                producer_item: "p2-3-mar18-obs".into(),
                evidence: EvidenceRef {
                    source: first_src.clone(),
                    source_revision: first_rec.revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: first_unit.unit.clone(),
                        start_char: 0,
                        end_char: first_unit.text.chars().count() as u32,
                    },
                },
                origin: memoweave_understanding::ObservationOrigin::ImportedMaterial,
                lane: "p2-3-mar18".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs.clone(),
            },
            Arc::new(|| true),
        )
        .unwrap();

    // Synthetic source with OccurrenceTime::Unknown and NO ing_import_batch_items row
    let synth_src = SourceRef {
        device_id: root.profile.identity().device,
        stream_id: StreamId::new(),
        sequence: 1,
    };
    let synth_res = Resource {
        channel: Channel::File,
        id: format!("root-import-{}", synth_src.stream_id),
    };
    let mut snap = root.profile.policy().snapshot().unwrap();
    snap.grants.push(Grant {
        id: GrantId::new(),
        permission: Permission::Memory,
        resources: [synth_res.clone()].into_iter().collect(),
        purposes: ["work_memory".into()].into_iter().collect(),
        use_scope: UseScope::LongTerm,
        external_providers: Default::default(),
        expires_at: None,
        revoked: false,
    });
    root.profile
        .policy()
        .replace_grants(snap.epochs.policy, snap.grants, "p2-3-synth")
        .unwrap();
    let epochs2 = root.profile.policy().cache_stamp().unwrap().epochs;
    let synth_body = "无批次元数据的合成原话测试文本";
    let synth_raw = synth_body.as_bytes();
    let at_now = now();
    let producer = SourceStore::new(
        root.profile.storage().module_writer("ING").unwrap(),
        root.profile.storage().read_view(),
        Arc::new(root.profile.blobs().unwrap()),
        Arc::new(|_, _| true),
    );
    let unavailable = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let synth_rec = SourceRecord {
        schema_version: 1,
        source: synth_src.clone(),
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind: SourceKind::ImportedDocument,
        resource: synth_res,
        display_name: "合成测试文档.txt".into(),
        mime_type: "text/plain".into(),
        content_sha256: format!("{:x}", Sha256::digest(synth_raw)),
        content_bytes: synth_raw.len() as u64,
        time: TemporalContext {
            occurred: OccurrenceTime::Unknown {
                reason: UnknownTimeReason::NotProvided,
            },
            captured_at: at_now.clone(),
            received_at: at_now.clone(),
            recorded_at: at_now.clone(),
            valid: None,
            monotonic: None,
        },
        provenance: None,
        purpose: ImportPurpose::Background,
        use_scope: UseScope::LongTerm,
        availability: SourceAvailability {
            raw: Availability::Available,
            excerpt: unavailable.clone(),
            transcript: unavailable.clone(),
            image: unavailable,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: epochs2.clone(),
    };
    root.profile
        .retention()
        .register_batch(
            vec![RetentionRegistration {
                key: text_retention_key(&synth_src),
                owner: "ING".into(),
                class: RetentionClass::WorkText,
                anchor_ms: at_now.utc.timestamp_millis(),
                explicit_until_ms: None,
                sources: vec![synth_src.clone()],
                derived_keys: vec![],
            }],
            epochs2.clone(),
        )
        .unwrap();
    let synth_acc = producer.accept(synth_rec, synth_raw).unwrap();
    let synth_pub = producer
        .publish_representation(
            &synth_src,
            &synth_acc.revision,
            RepresentationView {
                source: synth_src.clone(),
                revision: synth_acc.revision.clone(),
                units: vec![ParsedUnit {
                    unit: DocumentUnit::Text,
                    text: synth_body.into(),
                    audio_range: None,
                }],
                gaps: vec![],
                audio_layout: None,
                image_layout: None,
                extensions: vec![],
            },
            false,
        )
        .unwrap();
    let synth_ep = root
        .observation_admission_for_test()
        .ingest_observation(
            &root.modules.episodes,
            memoweave_understanding::episodes::ObservationInput {
                operation_id: JobId::new(),
                producer_item: "p2-3-synth-obs".into(),
                evidence: EvidenceRef {
                    source: synth_src,
                    source_revision: synth_pub.revision,
                    locator: EvidenceLocator::Text {
                        unit: DocumentUnit::Text,
                        start_char: 0,
                        end_char: synth_body.chars().count() as u32,
                    },
                },
                origin: memoweave_understanding::ObservationOrigin::ImportedMaterial,
                lane: "p2-3-synth".into(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs2,
            },
            Arc::new(|| true),
        )
        .unwrap();

    let DesktopView::WorkObservations { items: obs_items, .. } =
        ask(&root, DesktopAction::ListWorkObservations { after: None })
    else {
        panic!("expected work observations");
    };
    let mar18_obs_item = obs_items
        .iter()
        .find(|i| i.id == mar18_ep)
        .expect("March 2026 observation must appear");
    assert_eq!(
        mar18_obs_item.time_label,
        "2026-03-18 14:30（文件修改时间）",
        "March 2026 observation must display real file mtime instead of 原始时间未知"
    );
    let synth_obs_item = obs_items
        .iter()
        .find(|i| i.id == synth_ep)
        .expect("synthetic observation must appear");
    assert_eq!(
        synth_obs_item.time_label,
        "原始时间未知",
        "synthetic source without ing_import_batch_items metadata must retain 原始时间未知"
    );

    let DesktopView::WorkObservationDetail { units: mar18_units, .. } =
        ask(&root, DesktopAction::ReadWorkObservation { episode: mar18_ep })
    else {
        panic!("expected observation detail");
    };
    assert_eq!(mar18_units[0].time_label, "2026-03-18 14:30（文件修改时间）");

    let DesktopView::EventDetail { detail: mar18_obs_sources } =
        ask(&root, DesktopAction::ReadObservationSources { episode: mar18_ep })
    else {
        panic!("expected observation sources detail");
    };
    assert_eq!(
        mar18_obs_sources.sources[0].original_time,
        "2026-03-18 14:30（文件修改时间）"
    );

    let DesktopView::EventDetail { detail: synth_obs_sources } =
        ask(&root, DesktopAction::ReadObservationSources { episode: synth_ep })
    else {
        panic!("expected synthetic observation sources detail");
    };
    assert_eq!(synth_obs_sources.sources[0].original_time, "原始发生时间未知");
}

#[test]
fn p2_3_recent_and_thirty_day_mixed_import_batches_stay_anchored_on_today() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);
    let today = chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .date_naive()
        .to_string();

    // 1. Freshly created files (mtime == now) stay anchored on Today with no backdating note.
    let (fresh_batch, _) = seed_batch_markdown_with_mtimes(
        &root,
        &[
            ("今日工作记录.md", "# 今日进展\n刚写完的新方案。\n", None),
            ("今日待办.md", "# 待办\n晚上复盘。\n", None),
        ],
    );
    let fresh_eid = EntityId::try_from(fresh_batch.as_uuid()).unwrap();

    // 2. Mixed 30-day span batch (30 files 1..=30 days old + 1 fresh file now, like thirty_day_import_activity)
    //    has p90 <= 7 days -> stays anchored on Today!
    let base = std::time::SystemTime::now();
    let mut mixed_owned: Vec<(String, String, Option<std::time::SystemTime>)> = Vec::new();
    for i in 0..30 {
        mixed_owned.push((
            format!("hist-{i:02}.md"),
            format!("# Fixture {i}\nNo explicit date.\n"),
            Some(base - std::time::Duration::from_secs(((i + 1) * 86400) as u64)),
        ));
    }
    mixed_owned.push((
        "today-fresh.md".into(),
        "# Today Fresh\nCreated right now.\n".into(),
        Some(base),
    ));
    let mixed_refs: Vec<(&str, &str, Option<std::time::SystemTime>)> = mixed_owned
        .iter()
        .map(|(n, b, t)| (n.as_str(), b.as_str(), *t))
        .collect();
    let (mixed_batch, _) = seed_batch_markdown_with_mtimes(&root, &mixed_refs);
    let mixed_eid = EntityId::try_from(mixed_batch.as_uuid()).unwrap();

    let DesktopView::KbTimeline { snapshot: today_kb } = ask(
        &root,
        DesktopAction::KbQueryTimeline {
            query: KbTimelineQuery {
                date: Some(today.clone()),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected today kb timeline");
    };
    let fresh_entry = today_kb
        .items
        .iter()
        .find(|i| i.id == fresh_eid)
        .expect("fresh batch must appear on Today in KbQueryTimeline");
    assert!(!fresh_entry.body.contains("按文件最后修改时间"));
    assert!(
        today_kb.items.iter().any(|i| i.id == mixed_eid),
        "30-day mixed batch (p90 <= 7d) must stay anchored on Today in KbQueryTimeline"
    );

    let DesktopView::Timeline { items: today_native, .. } = ask(
        &root,
        DesktopAction::TimelinePage {
            date: today,
            cursor: None,
        },
    ) else {
        panic!("expected today native timeline");
    };
    assert!(today_native.iter().any(|i| i.id == fresh_eid));
    assert!(today_native.iter().any(|i| i.id == mixed_eid));

    // Detail for non-historical batch displays real file modification time in SourceDrawer/EventDetail
    // while keeping the underlying ingestion SourceRecord.time.occurred strictly OccurrenceTime::Unknown!
    let DesktopView::EventDetail { detail: mixed_detail } =
        ask(&root, DesktopAction::EventDetail { event_id: mixed_eid })
    else {
        panic!("expected mixed batch detail");
    };
    assert!(
        mixed_detail
            .sources
            .iter()
            .all(|s| s.original_time.ends_with("（文件修改时间）")),
        "FN P1-6: EventDetail/SourceDrawer must display file modification time when available: {:?}",
        mixed_detail
            .sources
            .iter()
            .map(|s| &s.original_time)
            .collect::<Vec<_>>()
    );
}

#[test]
fn fn_p1_6_and_p2_3_mixed_folder_batch_anchor_source_drawer_observations_sort_and_weekly_report_filter() {
    use chrono::TimeZone;

    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);

    let today_naive = chrono::Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .date_naive();
    let today_str = today_naive.to_string();
    let yesterday_naive = today_naive - chrono::Duration::days(1);
    let yesterday_str = yesterday_naive.to_string();
    let week_start_str = (today_naive - chrono::Duration::days(2)).to_string();

    let mar18_dt = chrono_tz::Asia::Shanghai
        .with_ymd_and_hms(2026, 3, 18, 14, 30, 0)
        .unwrap()
        .to_utc();
    let mar18_sys =
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(mar18_dt.timestamp() as u64);

    let yest_dt = chrono_tz::Asia::Shanghai
        .from_local_datetime(&yesterday_naive.and_hms_opt(10, 0, 0).unwrap())
        .earliest()
        .unwrap()
        .to_utc();
    let yest_sys =
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(yest_dt.timestamp() as u64);

    // Seed mixed-date folder batch: 2 files from 2026-03-18 + 2 files from yesterday (e.g. 2026-12-22), imported Today!
    let (batch_id, sources) = seed_batch_markdown_with_mtimes(
        &root,
        &[
            (
                "春季历史方案A.md",
                "# 春季历史方案A\n这是三月十八日归档的历史专项材料。\n",
                Some(mar18_sys),
            ),
            (
                "春季历史复盘B.md",
                "# 春季历史复盘B\n三月十八日专项复盘与旧版指标。\n",
                Some(mar18_sys),
            ),
            (
                "昨日推进纪要C.md",
                "# 昨日推进纪要C\n昨日确认本周灰度上线检查项与值班表。\n",
                Some(yest_sys),
            ),
            (
                "昨日上线清单D.md",
                "# 昨日上线清单D\n昨日汇总本期上线前验收核对项。\n",
                Some(yest_sys),
            ),
        ],
    );
    let batch_eid = EntityId::try_from(batch_id.as_uuid()).unwrap();

    // 1. Ingestion invariant preserved: OccurrenceTime::Unknown for all 4 files!
    for src in &sources {
        let rec = root.modules.sources.current(src, &UseScope::LongTerm).unwrap();
        assert!(matches!(rec.time.occurred, OccurrenceTime::Unknown { .. }));
    }

    // 2. Mixed-date batch (all dated files earlier than Today by >= 1h) MUST NOT pollute Today!
    let DesktopView::KbTimeline { snapshot: today_kb } = ask(
        &root,
        DesktopAction::KbQueryTimeline {
            query: KbTimelineQuery {
                date: Some(today_str.clone()),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected today kb timeline");
    };
    assert!(
        !today_kb.items.iter().any(|i| i.id == batch_eid),
        "FN P1-6: mixed-date batch (latest mtime {yesterday_str} < {today_str}) must NOT pollute Today: {:?}",
        today_kb.items
    );

    let DesktopView::KbTimeline { snapshot: yest_kb } = ask(
        &root,
        DesktopAction::KbQueryTimeline {
            query: KbTimelineQuery {
                date: Some(yesterday_str.clone()),
                ..Default::default()
            },
        },
    ) else {
        panic!("expected yesterday kb timeline");
    };
    let batch_card = yest_kb
        .items
        .iter()
        .find(|i| i.id == batch_eid && i.entry_type == "import_batch")
        .expect("mixed-date batch must anchor on latest mtime date (yesterday)");
    assert!(
        batch_card.body.contains(&format!(
            "按文件最后修改时间（{yesterday_str}）归位；导入于 {today_str}"
        )),
        "expected provenance note in anchored batch card, got: {}",
        batch_card.body
    );

    // 3. SourceDrawer / EventDetail AND ReadGraphNode show exact YYYY-MM-DD HH:MM（文件修改时间）!
    let DesktopView::EventDetail { detail: batch_detail } =
        ask(&root, DesktopAction::EventDetail { event_id: batch_eid })
    else {
        panic!("expected batch detail");
    };
    assert_eq!(batch_detail.sources.len(), 4);
    for src_view in &batch_detail.sources {
        assert!(
            src_view.original_time.ends_with("（文件修改时间）"),
            "EventDetail/SourceDrawer must not show 原始发生时间未知: {:?}",
            src_view
        );
        if src_view.label.contains("春季历史") {
            assert_eq!(src_view.original_time, "2026-03-18 14:30（文件修改时间）");
        } else {
            assert_eq!(
                src_view.original_time,
                format!("{yesterday_str} 10:00（文件修改时间）")
            );
        }
    }
    let mar18_node_id = format!("source:{}", sources[0].idempotency_key());
    let DesktopView::GraphNodeDetail { detail: node_detail } = ask(
        &root,
        DesktopAction::ReadGraphNode {
            event: Some(batch_eid),
            after: None,
            node: mar18_node_id,
            focus: None,
        },
    ) else {
        panic!("expected GraphNodeDetail for March 18 file");
    };
    assert_eq!(
        node_detail.sources[0].original_time,
        "2026-03-18 14:30（文件修改时间）",
        "FN P1-6: ReadGraphNode SourceDrawer must show file modification time"
    );

    // 4. Batch-imported documents observed via observe_imported appear in 原话观察 sorted strictly DESC!
    let epochs = root.profile.policy().cache_stamp().unwrap().epochs;
    let obs_svc = root
        .imports
        .observations_for_test()
        .expect("DesktopImports must have NativeObservations wired");
    let mut observed_ep_by_idx = Vec::new();
    for src in &sources {
        let rec = root.modules.sources.current(src, &UseScope::LongTerm).unwrap();
        let view = root.modules.sources.view(src, &UseScope::LongTerm).unwrap();
        let receipt = obs_svc
            .observe_imported(&rec, &view, epochs.clone(), Arc::new(|| true))
            .unwrap();
        observed_ep_by_idx.push(receipt.episodes[0]);
    }
    let DesktopView::WorkObservations { items: obs_items, .. } =
        ask(&root, DesktopAction::ListWorkObservations { after: None })
    else {
        panic!("expected WorkObservations");
    };
    assert_eq!(obs_items.len(), 4, "all 4 batch-imported docs must appear in 原话观察");
    // Newest first: both yesterday 10:00 entries MUST appear BEFORE both 2026-03-18 14:30 entries!
    assert_eq!(
        obs_items[0].time_label,
        format!("{yesterday_str} 10:00（文件修改时间）")
    );
    assert_eq!(
        obs_items[1].time_label,
        format!("{yesterday_str} 10:00（文件修改时间）")
    );
    assert_eq!(obs_items[2].time_label, "2026-03-18 14:30（文件修改时间）");
    assert_eq!(obs_items[3].time_label, "2026-03-18 14:30（文件修改时间）");

    // 5. Weekly Report [week_start..=today] MUST include yesterday's files properly dated AND
    //    EXCLUDE March 18 files completely (even if a Reported event already existed for March 18!).
    // Pre-adopt a Reported event for March 18 file 0 (simulating background import memory)!
    let mar18_rec = root
        .modules
        .sources
        .current(&sources[0], &UseScope::LongTerm)
        .unwrap();
    let mar18_view = root
        .modules
        .sources
        .view(&sources[0], &UseScope::LongTerm)
        .unwrap();
    let mar18_unit = &mar18_view.units[0];
    let mar18_trimmed_start = mar18_unit.text.len() - mar18_unit.text.trim_start().len();
    let mar18_start_char = mar18_unit.text[..mar18_trimmed_start].chars().count() as u32;
    let mar18_snippet: String = mar18_unit.text.trim().chars().take(160).collect();
    let mar18_end_char = mar18_start_char.saturating_add(mar18_snippet.chars().count() as u32);
    let mar18_ev_ref = EvidenceRef {
        source: mar18_rec.source.clone(),
        source_revision: mar18_rec.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: mar18_unit.unit.clone(),
            start_char: mar18_start_char,
            end_char: mar18_end_char,
        },
    };
    let mar18_ep_id = observed_ep_by_idx[0];
    let mar18_action = RunId::new();
    root.proof_for_test()
        .register_reported(mar18_action, None, "资料记录：春季历史方案A.md".into());
    root.modules
        .outcomes
        .adopt(memoweave_understanding::outcomes::OutcomeCommand {
            operation: JobId::new(),
            logical_action: mar18_action,
            proposal: memoweave_understanding::WorkEventProposal {
                schema_version: 1,
                proposal_id: mar18_action,
                episode_id: mar18_ep_id,
                thread_id: None,
                project: None,
                actor: None,
                stage: memoweave_understanding::WorkStage::Mentioned,
                level: memoweave_understanding::EvidenceLevel::Reported,
                origin: memoweave_understanding::ObservationOrigin::ImportedMaterial,
                model_generated: true,
                contribution: memoweave_understanding::Contribution::Unknown,
                evidence: vec![memoweave_understanding::FieldEvidence {
                    field: "summary".into(),
                    reference: mar18_ev_ref,
                    exact_quote: Some(mar18_snippet),
                }],
                claimed_receipt: None,
                use_scope: UseScope::LongTerm,
            },
            object: None,
            links: vec![],
            epochs: epochs.clone(),
        })
        .unwrap();

    let report_pol = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::WorkReport { report } = ask(
        &root,
        DesktopAction::CreateScopedWorkReport {
            start: week_start_str,
            end: today_str,
            project: None,
            expected_policy: report_pol,
        },
    ) else {
        panic!("expected WorkReport");
    };
    let all_block_text: String = report
        .blocks
        .iter()
        .map(|b| match b {
            ReportBodyBlock::Heading { text, .. } => text.clone(),
            ReportBodyBlock::Paragraph { text, .. } => text.clone(),
            ReportBodyBlock::List { items, .. } => items.join("\n"),
            ReportBodyBlock::Table { headers, rows, .. } => format!(
                "{}\n{}",
                headers.join(" "),
                rows.iter().map(|r| r.join(" ")).collect::<Vec<_>>().join("\n")
            ),
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        all_block_text.contains("昨日推进纪要C") && all_block_text.contains("昨日上线清单D"),
        "weekly report must include yesterday's in-period imported files:\n{all_block_text}"
    );
    assert!(
        all_block_text.contains(&format!("{yesterday_str} 10:00")),
        "weekly report must date yesterday's imported files cleanly:\n{all_block_text}"
    );
    assert!(
        !all_block_text.contains("春季历史方案A") && !all_block_text.contains("春季历史复盘B"),
        "FN P1-6: weekly report must EXCLUDE March 2026 imported files completely:\n{all_block_text}"
    );
    assert!(
        !all_block_text.contains("待确认发生时间的本期资料"),
        "FN P1-6: weekly report must NOT create 待确认发生时间的本期资料 when all files have valid mtime:\n{all_block_text}"
    );
    if let Some(cov) = &report.coverage {
        assert_eq!(cov.unknown_occurrence_count, 0);
    }
}

#[test]
fn fn_p3_4_delete_node_undo_redo_uses_human_readable_title_and_override_title() {
    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);

    // 1. Delete stored node -> undo/redo toast label uses human-readable title, NOT raw kb-node:<uuid>!
    let DesktopView::KbNodeSaved { node } = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "北极星发布计划".into(),
                summary: "Q4核心发布".into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    ) else {
        panic!("expected created node");
    };
    assert!(node.id.starts_with("kb-node:"));

    let _ = ask(
        &root,
        DesktopAction::KbDeleteNode {
            node_id: node.id.clone(),
        },
    );
    let DesktopView::KbUndoState { state } = ask(&root, DesktopAction::GetKbUndoState {}) else {
        panic!("expected undo state");
    };
    assert_eq!(
        state.undo_label.as_deref(),
        Some("删除节点「北极星发布计划」")
    );
    assert!(!state.undo_label.as_deref().unwrap().contains("kb-node:"));

    let DesktopView::KbUndoApplied { label: undo_lbl, .. } =
        ask(&root, DesktopAction::UndoKbAction {})
    else {
        panic!("expected undo applied");
    };
    assert_eq!(undo_lbl, "删除节点「北极星发布计划」");

    let DesktopView::KbUndoApplied { label: redo_lbl, .. } =
        ask(&root, DesktopAction::RedoKbAction {})
    else {
        panic!("expected redo applied");
    };
    assert_eq!(redo_lbl, "删除节点「北极星发布计划」");

    // Undo again so node is restored, then attach an override title and delete via single-node batch delete!
    let _ = ask(&root, DesktopAction::UndoKbAction {});
    root.kb
        .upsert_override(&crate::kb_store::StoredNodeOverride {
            node_id: node.id.clone(),
            title: Some("北极星二期重命名".into()),
            deleted: false,
            updated_ms: crate::kb_store::now_ms(),
            ..Default::default()
        })
        .unwrap();

    let _ = ask(
        &root,
        DesktopAction::KbBatchDeleteNodes {
            ids: vec![node.id.clone()],
        },
    );
    let DesktopView::KbUndoState { state: batch_state } =
        ask(&root, DesktopAction::GetKbUndoState {})
    else {
        panic!("expected undo state");
    };
    assert_eq!(
        batch_state.undo_label.as_deref(),
        Some("删除节点「北极星二期重命名」"),
        "override title must take precedence in single-node delete undo label"
    );
}

#[test]
fn fn_r57_folder_import_deep_parse_and_smart_curate_produce_zero_duplicate_nodes() {
    use memoweave_memory::{
        AssertionOrigin, BusinessValidity, ClaimBody, Entity, EntityKind, FieldWitness,
        MemoryProposal, ProposalKind,
    };

    let dir = tempfile::tempdir().unwrap();
    let root = DesktopRoot::open(dir.path(), None).unwrap();
    enable_memory(&root);

    let doc_body = "\
# 春雷预算审批表
日期：2026-12-20
所属项目：春雷专项
姓名：林知微；身份：财务总监；项目角色：预算审批负责人

## 预算审批结论
- 决策：春雷专项年度总预算批准为 180 万元。
- [ ] 林知微：本周五前下发春雷专项预算执行细则
";

    // 1. Folder import creates `kb-folder-proj:<hash>` ("春雷专项") + `kb-folder-doc:<hash>` ("春雷预算审批表.txt")
    let workspace = tempfile::tempdir().unwrap();
    let import_root = workspace.path().join("部门工作资料");
    let proj_dir = import_root.join("春雷专项");
    std::fs::create_dir_all(&proj_dir).unwrap();
    std::fs::write(proj_dir.join("春雷预算审批表.txt"), doc_body).unwrap();

    let DesktopView::FolderImportPlan { plan } = ask(
        &root,
        DesktopAction::AnalyzeFolderForImport {
            path: import_root.to_string_lossy().into_owned(),
            large_file_threshold_mb: Some(100),
        },
    ) else {
        panic!("expected FolderImportPlan");
    };
    let mut answers = std::collections::BTreeMap::new();
    answers.insert("q_parse_scope".into(), "structure_index_only".into());
    let DesktopView::FolderImportExecuted { result: exec } = ask(
        &root,
        DesktopAction::ExecuteFolderImportPlan {
            plan_id: plan.plan_id.clone(),
            answers: answers.clone(),
            group_overrides: None,
            session_id: None,
        },
    ) else {
        panic!("expected FolderImportExecuted");
    };
    assert!(exec.projects_created >= 1);
    assert!(exec.documents_linked >= 1);

    // 2. Deep-parse / imported-memory pipeline creates `source:<source_key>` ("春雷预算审批表.txt"),
    //    `entity:<proj_uuid>` ("春雷专项") via `mention.project` fact, AND `entity:<person_uuid>` ("林知微"),
    //    plus a legacy/curated duplicate `kb-person:` to exercise all duplicate/triplicate paths!
    let (_batch_id, sources) = seed_batch_markdown(&root, &[("春雷专项/春雷预算审批表.txt", doc_body)]);
    let doc_src = &sources[0];
    let doc_rec = root
        .modules
        .sources
        .current(doc_src, &UseScope::LongTerm)
        .unwrap();
    let doc_view = root
        .modules
        .sources
        .view(doc_src, &UseScope::LongTerm)
        .unwrap();
    let epochs = root.profile.policy().cache_stamp().unwrap().epochs;

    // Create canonical MemoryRepository project entity `春雷专项` and link it to the parsed source via a fact
    let proj_ent = root
        .modules
        .memory
        .create_entity(
            Entity {
                id: EntityId::new(),
                kind: EntityKind::Project,
                name: "春雷专项".into(),
                scope_project: None,
                aliases: vec![],
                redirected_to: None,
            },
            epochs.clone(),
        )
        .unwrap();
    let quote_text = "春雷专项";
    let start_char = doc_view.units[0]
        .text
        .find(quote_text)
        .map(|b| doc_view.units[0].text[..b].chars().count() as u32)
        .unwrap_or(0);
    let end_char = start_char + quote_text.chars().count() as u32;
    let ev = EvidenceRef {
        source: doc_src.clone(),
        source_revision: doc_rec.revision.clone(),
        locator: EvidenceLocator::Text {
            unit: doc_view.units[0].unit.clone(),
            start_char,
            end_char,
        },
    };
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("name".into(), serde_json::json!(quote_text));
    let _ = root
        .modules
        .memory
        .submit_model(
            MemoryProposal {
                schema_version: 1,
                proposal_id: RunId::new(),
                kind: ProposalKind::Add,
                expected_revision: None,
                corrects: None,
                candidate: ClaimBody {
                    subject: None,
                    project: Some(proj_ent.entity.id),
                    predicate: "mention.project".into(),
                    fields,
                    valid: BusinessValidity::Unknown {
                        reason: "fn-r57-test".into(),
                    },
                    origin: AssertionOrigin::ModelSuggestion,
                    confirmed_by_user: false,
                    confidence: None,
                    verifications: vec![],
                    evidence: vec![ev.clone()],
                    use_scope: UseScope::LongTerm,
                },
                witnesses: vec![FieldWitness {
                    field: "name".into(),
                    evidence: ev,
                    exact_quote: quote_text.into(),
                    literal_value: Some(quote_text.into()),
                }],
                input_revisions: vec![doc_rec.revision.clone()],
                epochs: epochs.clone(),
                producer_identity: "fn-r57-deep-parse-test".into(),
            },
            "fn-r57-deep-parse-test",
            now(),
        )
        .unwrap();

    // Confirm person `林知微` (creates canonical `entity:<person_uuid>`) AND simulate an extra curated person row
    let policy_rev = root.profile.policy().cache_stamp().unwrap().epochs.policy;
    let DesktopView::PersonConfirmed { person: lin_uid, .. } = ask(
        &root,
        DesktopAction::ConfirmPersonCandidate {
            name: "林知微".into(),
            identity: Some("财务总监".into()),
            project_role: Some("预算审批负责人".into()),
            aliases: vec![],
            expected_policy: Some(policy_rev),
        },
    ) else {
        panic!("expected PersonConfirmed");
    };
    let ts_now = crate::kb_store::now_ms();
    root.kb
        .upsert_node(&crate::kb_store::StoredKbNode {
            id: "kb-person:curated-dup-lin".into(),
            kind: "person".into(),
            title: "林知微".into(),
            summary: "自动梳理人物记录".into(),
            tags: vec!["自动提取".into()],
            aliases: vec![],
            project_id: None,
            role: None,
            identity: None,
            verified: false,
            origin: "curated".into(),
            evidence_ids: vec![],
            created_ms: ts_now,
            updated_ms: ts_now,
            deleted: false,
        })
        .unwrap();

    // 3. Run Smart Curate Graph -> MUST reuse existing canonical nodes (NO 3rd `kb-project:` minted!)
    let DesktopView::KbGraphCurated { result: curated } =
        ask(&root, DesktopAction::KbSmartCurateGraph {})
    else {
        panic!("expected KbGraphCurated");
    };
    assert!(
        !curated
            .created_nodes
            .iter()
            .any(|n| n.kind == "project" && n.label == "春雷专项"),
        "kb_smart_curate_graph must reuse existing 春雷专项 instead of minting a duplicate: {:?}",
        curated.created_nodes
    );
    let stored_chunlei_projs: Vec<_> = root
        .kb
        .list_nodes(false)
        .unwrap()
        .into_iter()
        .filter(|n| n.kind == "project" && n.title == "春雷专项")
        .collect();
    assert_eq!(
        stored_chunlei_projs.len(),
        1,
        "kbg_nodes must NOT gain an extra curated kb-project: duplicate for 春雷专项: {stored_chunlei_projs:?}"
    );

    // 4. List Graph -> assert EXACTLY 1× 春雷专项, 1× 春雷预算审批表.txt, 1× 林知微, zero self-loops & clean edges!
    let assert_clean_graph = |phase: &str| {
        let DesktopView::KbGraph { snapshot } = ask(
            &root,
            DesktopAction::KbListGraph {
                query: KbGraphQuery::default(),
            },
        ) else {
            panic!("expected KbGraph");
        };
        let projs: Vec<_> = snapshot
            .nodes
            .iter()
            .filter(|n| n.kind == "project" && n.label == "春雷专项")
            .collect();
        assert_eq!(
            projs.len(),
            1,
            "[{phase}] expected EXACTLY 1× 春雷专项, got: {projs:?}"
        );

        let docs: Vec<_> = snapshot
            .nodes
            .iter()
            .filter(|n| n.kind == "document" && n.label == "春雷预算审批表.txt")
            .collect();
        assert_eq!(
            docs.len(),
            1,
            "[{phase}] expected EXACTLY 1× 春雷预算审批表.txt, got: {docs:?}"
        );
        assert!(
            docs[0].source.is_some(),
            "[{phase}] coalesced document must preserve SourceRef backing: {:?}",
            docs[0]
        );

        let persons: Vec<_> = snapshot
            .nodes
            .iter()
            .filter(|n| n.kind == "person" && n.label == "林知微")
            .collect();
        assert_eq!(
            persons.len(),
            1,
            "[{phase}] expected EXACTLY 1× 林知微, got: {persons:?}"
        );
        assert_eq!(persons[0].id, format!("entity:{lin_uid}"));
        assert!(persons[0].verified);

        let node_ids: std::collections::BTreeSet<&str> =
            snapshot.nodes.iter().map(|n| n.id.as_str()).collect();
        for edge in &snapshot.edges {
            assert_ne!(
                edge.from, edge.to,
                "[{phase}] self-loop edge must not exist: {edge:?}"
            );
            assert!(
                node_ids.contains(edge.from.as_str()) && node_ids.contains(edge.to.as_str()),
                "[{phase}] dangling edge endpoint: {edge:?}"
            );
        }

        // Document -> Project edge must be deduplicated to strictly 1 project membership edge!
        let doc_proj_edges: Vec<_> = snapshot
            .edges
            .iter()
            .filter(|e| {
                e.from == docs[0].id
                    && e.to == projs[0].id
                    && matches!(e.relation.as_str(), "belongs_to" | "project")
            })
            .collect();
        assert_eq!(
            doc_proj_edges.len(),
            1,
            "[{phase}] expected strictly 1 document->project edge without parallel duplicates: {doc_proj_edges:?}"
        );
        assert!(
            snapshot.edges.iter().any(|e| {
                (e.from == persons[0].id && e.to == projs[0].id)
                    || (e.from == projs[0].id && e.to == persons[0].id)
            }),
            "[{phase}] 林知微 must remain linked to canonical 春雷专项"
        );
    };

    assert_clean_graph("after_first_curate");

    // 5. Re-running folder import + smart curate remains strictly idempotent (zero duplicates!)
    let _ = ask(
        &root,
        DesktopAction::ExecuteFolderImportPlan {
            plan_id: plan.plan_id,
            answers,
            group_overrides: None,
            session_id: None,
        },
    );
    let _ = ask(&root, DesktopAction::KbSmartCurateGraph {});
    assert_clean_graph("after_reimport_and_recurate");

    // 6. Explicit manual duplicate nodes (`origin == "manual"`) stay distinguishable for manual merge!
    let _ = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "手工测试专项".into(),
                summary: "手工节点一".into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    );
    let _ = ask(
        &root,
        DesktopAction::KbCreateNode {
            input: KbCreateNodeInput {
                kind: "project".into(),
                title: "手工测试专项".into(),
                summary: "手工节点二".into(),
                tags: vec![],
                aliases: vec![],
                project_id: None,
                role: None,
                identity: None,
                evidence_ids: vec![],
            },
        },
    );
    let DesktopView::KbGraph { snapshot: manual_snap } = ask(
        &root,
        DesktopAction::KbListGraph {
            query: KbGraphQuery::default(),
        },
    ) else {
        panic!("expected KbGraph");
    };
    let manual_dups: Vec<_> = manual_snap
        .nodes
        .iter()
        .filter(|n| n.kind == "project" && n.label == "手工测试专项")
        .collect();
    assert_eq!(
        manual_dups.len(),
        2,
        "explicitly created manual duplicate nodes must stay distinguishable for manual merge"
    );
    assert!(manual_snap.duplicate_groups_count >= 1);
}
